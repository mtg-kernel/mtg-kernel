//! Single-worker diagnostic counters. No owning or weak reference to an arena.
use serde::Serialize;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Calls and requested bytes, in alloc, realloc order. Zeroed allocations are allocs.
#[derive(Clone, Copy, Default)]
pub struct AllocationMeter;
thread_local! {
    static ALLOC: Cell<[u64; 4]> = const { Cell::new([0; 4]) };
    static SITES: RefCell<BTreeMap<SiteKey, Site>> = RefCell::default();
    static ACTIVE: RefCell<Vec<(u64, usize, SiteKey)>> = const { RefCell::new(Vec::new()) };
    static ENABLED: Cell<bool> = const {Cell::new(false)};
    static ARENA_CLONES: Cell<u64> = const {Cell::new(0)};
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static MUTE: Cell<bool> = const {Cell::new(false)};
    static REGIONS: Cell<[[u64; 6]; 5]> = const { Cell::new([[0; 6]; 5]) };
}
pub fn enable() {
    ENABLED.with(|e| e.set(true));
}
pub(crate) fn enabled() -> bool {
    ENABLED.with(Cell::get)
}
pub fn allocations() -> [u64; 4] {
    ALLOC.with(Cell::get)
}
fn charge(index: usize, size: usize) {
    if MUTE.with(Cell::get) {
        return;
    }
    ALLOC.with(|cell| {
        let mut a = cell.get();
        a[index] += 1;
        a[index + 1] += size as u64;
        cell.set(a);
    });
}
unsafe impl GlobalAlloc for AllocationMeter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        charge(0, l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        charge(0, l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        charge(2, size);
        unsafe { System.realloc(p, l, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}
#[derive(Default, Serialize)]
struct Site {
    clones: u64,
    objects_at_clone: u64,
    clone_ns: u128,
    first_detaches: u64,
    ambiguous_original_writes: u64,
    detaches: u64,
    copied: u64,
    detach_ns: u128,
}
type SiteKey = (&'static str, u32);
/// A live diagnostic identity. It owns no reference to game storage and contributes
/// no bytes to serialized states, equality or hashing. Only the one-worker probe
/// activates it. Vec::clone and other derived copies start with an unmarked handle.
#[derive(Debug, Default)]
pub(crate) struct Origin(u64);
impl Clone for Origin {
    fn clone(&self) -> Self {
        if enabled() {
            ARENA_CLONES.with(|c| c.set(c.get() + 1));
        }
        Self(0)
    }
}
impl PartialEq for Origin {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Origin {}
impl std::hash::Hash for Origin {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}
impl Origin {
    pub(crate) fn new(
        backing: usize,
        objects: usize,
        loc: &'static std::panic::Location<'static>,
        elapsed: Duration,
    ) -> Self {
        let id = NEXT.with(|n| {
            let id = n.get();
            n.set(id + 1);
            id
        });
        let key = (loc.file(), loc.line());
        MUTE.with(|m| m.set(true));
        SITES.with_borrow_mut(|sites| {
            let s = sites.entry(key).or_default();
            s.clones += 1;
            s.objects_at_clone += objects as u64;
            s.clone_ns += elapsed.as_nanos();
        });
        ACTIVE.with_borrow_mut(|v| v.push((id, backing, key)));
        MUTE.with(|m| m.set(false));
        Self(id)
    }
    pub(crate) fn detached(&mut self, backing: usize, objects: usize, elapsed: Duration) {
        // If the original is written while a backup is alive, charge the newest
        // outstanding share of that backing. Consume exactly one share per detach.
        let (key, ambiguous) = ACTIVE.with_borrow_mut(|shares| {
            let writer = shares
                .iter()
                .position(|entry| entry.0 == self.0 && entry.1 == backing);
            let mut others = shares
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, entry)| entry.1 == backing);
            let newest = others.next().map(|(index, _)| index);
            let ambiguous = writer.is_none() && others.next().is_some();
            let key = writer.or(newest).map(|index| shares.remove(index).2);
            (key, ambiguous)
        });
        MUTE.with(|m| m.set(true));
        SITES.with_borrow_mut(|sites| {
            let s = sites.entry(key.unwrap_or(("unattributed", 0))).or_default();
            s.first_detaches += u64::from(key.is_some());
            s.ambiguous_original_writes += u64::from(ambiguous);
            s.detaches += 1;
            s.copied += objects as u64;
            s.detach_ns += elapsed.as_nanos();
        });
        MUTE.with(|m| m.set(false));
    }
}
impl Drop for Origin {
    fn drop(&mut self) {
        if self.0 != 0 {
            ACTIVE.with_borrow_mut(|v| {
                if let Some(i) = v.iter().position(|entry| entry.0 == self.0) {
                    v.remove(i);
                }
            });
        }
    }
}
/// The first two regions are disjoint. The other three are inclusive child costs.
#[derive(Clone, Copy)]
pub(crate) enum Phase {
    SelectRecord,
    EngineStep,
    TensorCopy,
    PriorityMenu,
    Observation,
}
impl Phase {
    pub(crate) fn measure(self) -> Region {
        Region {
            index: self as usize,
            before: allocations(),
            start: Instant::now(),
        }
    }
}

pub(crate) struct Region {
    index: usize,
    before: [u64; 4],
    start: Instant,
}
impl Drop for Region {
    fn drop(&mut self) {
        let ns = self.start.elapsed().as_nanos() as u64;
        let after = allocations();
        REGIONS.with(|cell| {
            let mut rows = cell.get();
            let row = &mut rows[self.index];
            for i in 0..4 {
                row[i] += after[i] - self.before[i];
            }
            row[4] += 1;
            row[5] += ns;
            cell.set(rows);
        });
    }
}
pub fn report() -> serde_json::Value {
    let sites = SITES.with_borrow(|s| {
        s.iter()
            .map(|((file, line), value)| (format!("{file}:{line}"), value))
            .map(|(k, v)| (k, serde_json::json!(v)))
            .collect::<BTreeMap<_, _>>()
    });
    serde_json::json!({"sites":sites,"arena_handle_clones":ARENA_CLONES.with(Cell::get),"collector_regions": REGIONS.with(Cell::get)})
}
