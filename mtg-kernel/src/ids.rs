//! Stable arena ids. Objects are never removed from the arena; a card that
//! changes zones keeps its `ObjectId` for the rest of the game (this is what
//! lets golden traces reference cards by a stable id across the whole log).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// Index into `GameState::objects`. Stable for the lifetime of the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
pub struct ObjectId(pub u32);

thread_local! {
    static OBJECT_ID_TAGGING_V1: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Prefix of a tagged object id (see [`ObjectIdTaggingV1`]).
pub(crate) const OBJECT_ID_TAG_PREFIX_V1: &str = "\u{1}obj:";

/// While alive on this thread, every [`ObjectId`] serializes as the string
/// `"\u{1}obj:<id>"` instead of its number, so the object references of a
/// serialized state can be found by value without a per-type registry (the
/// W1 information-set export, `infoset_v1`). Without a guard the
/// serialization is the derived one, byte for byte.
pub(crate) struct ObjectIdTaggingV1 {
    previous: bool,
}

impl ObjectIdTaggingV1 {
    pub(crate) fn begin() -> Self {
        let previous = OBJECT_ID_TAGGING_V1.with(|t| t.replace(true));
        Self { previous }
    }
}

impl Drop for ObjectIdTaggingV1 {
    fn drop(&mut self) {
        let previous = self.previous;
        OBJECT_ID_TAGGING_V1.with(|t| t.set(previous));
    }
}

impl Serialize for ObjectId {
    #[inline]
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if OBJECT_ID_TAGGING_V1.with(std::cell::Cell::get) {
            return serializer.serialize_str(&format!("{OBJECT_ID_TAG_PREFIX_V1}{}", self.0));
        }
        serializer.serialize_newtype_struct("ObjectId", &self.0)
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "obj#{}", self.0)
    }
}

/// Identity of one particular stack incarnation. Unlike [`ObjectId`], this
/// changes whenever the same physical source is cast or activated again.
/// Zero is reserved for legacy/default-constructed test state; engine-created
/// stack items always receive a positive, monotonically increasing value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct StackItemId(pub u64);

thread_local! {
    static STACK_ITEM_ID_HASH_BASE_V1: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Without a [`StackItemIdAgeHashV1`] guard this is exactly the derived
/// `Hash` (the bare `u64`), so every existing state hash is unchanged.
impl std::hash::Hash for StackItemId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match STACK_ITEM_ID_HASH_BASE_V1.with(std::cell::Cell::get) {
            None => self.0.hash(state),
            Some(_) if self.0 == 0 => None::<u64>.hash(state),
            Some(base) => Some(self.0.wrapping_sub(base)).hash(state),
        }
    }
}

/// While alive on this thread, every [`StackItemId`] hashes as its offset
/// from `base` (the stack-item allocator), not its absolute value, so two
/// positions whose stack incarnations differ only by when they were
/// allocated hash alike (the mandatory loop check, `mandatory_loop_v1`).
/// Equality is unaffected. Only state hashing may run under the guard: a
/// hashed collection keyed by `StackItemId` must not be used while it lives.
pub(crate) struct StackItemIdAgeHashV1 {
    previous: Option<u64>,
}

impl StackItemIdAgeHashV1 {
    pub(crate) fn begin(base: u64) -> Self {
        let previous = STACK_ITEM_ID_HASH_BASE_V1.with(|cell| cell.replace(Some(base)));
        Self { previous }
    }
}

impl Drop for StackItemIdAgeHashV1 {
    fn drop(&mut self) {
        STACK_ITEM_ID_HASH_BASE_V1.with(|cell| cell.set(self.previous));
    }
}

impl fmt::Display for StackItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "stack#{}", self.0)
    }
}

/// Either player. The kernel only ever simulates 1v1 games.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlayerId(pub u8);

impl PlayerId {
    pub const P0: PlayerId = PlayerId(0);
    pub const P1: PlayerId = PlayerId(1);

    /// The other player in a 1v1 game.
    pub fn opponent(self) -> PlayerId {
        PlayerId(1 - self.0)
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Vec-backed arena. Ids are indices; objects are appended once and never
/// removed (a card moving zones is a mutation of the object at its existing
/// id, not a relocation). This keeps ids stable across the whole game and
/// across snapshot/restore without a generation counter.
/// Clones share the backing vector until a mutation detaches it. Serialization
/// and hashing retain the original vector's values and order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Deserialize)]
pub struct Arena<T> {
    items: Arc<Vec<T>>,
    #[cfg(feature = "engine-ir-counters")]
    #[serde(skip)]
    pub(crate) origin: crate::engine_ir_counters::Origin,
}

thread_local! {
    /// The address of the one arena that [`Arena::omitted_v1`] writes as empty.
    static OMITTED_ARENA_V1: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The derived form: a struct `Arena` with its one field `items`.
impl<T: Serialize> Serialize for Arena<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut arena = serializer.serialize_struct("Arena", 1)?;
        if OMITTED_ARENA_V1.with(std::cell::Cell::get) == self as *const Self as usize {
            arena.serialize_field("items", &[] as &[T])?;
        } else {
            arena.serialize_field("items", &self.items)?;
        }
        arena.end()
    }
}

impl<T> Arena<T> {
    #[cfg(feature = "engine-ir-counters")]
    pub(crate) fn backing_id(&self) -> usize {
        Arc::as_ptr(&self.items) as usize
    }

    #[inline]
    fn mutable_items(&mut self) -> &mut Vec<T>
    where
        T: Clone,
    {
        #[cfg(feature = "engine-ir-counters")]
        if crate::engine_ir_counters::enabled() && Arc::strong_count(&self.items) > 1 {
            let id = self.backing_id();
            let objects = self.items.len();
            let start = std::time::Instant::now();
            let items = Arc::make_mut(&mut self.items);
            self.origin.detached(id, objects, start.elapsed());
            return items;
        }
        Arc::make_mut(&mut self.items)
    }

    pub fn new() -> Self {
        Arena {
            #[cfg(feature = "engine-ir-counters")]
            origin: Default::default(),
            items: Arc::new(Vec::new()),
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Arena {
            #[cfg(feature = "engine-ir-counters")]
            origin: Default::default(),
            items: Arc::new(Vec::with_capacity(cap)),
        }
    }

    /// Appends `value` and returns its newly assigned stable id.
    pub fn push(&mut self, value: T) -> ObjectId
    where
        T: Clone,
    {
        let id = ObjectId(self.items.len() as u32);
        self.mutable_items().push(value);
        id
    }

    #[inline]
    pub fn get(&self, id: ObjectId) -> &T {
        &self.items[id.0 as usize]
    }

    pub fn get_mut(&mut self, id: ObjectId) -> &mut T
    where
        T: Clone,
    {
        &mut self.mutable_items()[id.0 as usize]
    }

    #[inline]
    pub fn try_get(&self, id: ObjectId) -> Option<&T> {
        self.items.get(id.0 as usize)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Runs `write` with this arena, and no other, serializing as empty, for a
    /// checkpoint writer that attaches the shared vector itself.
    pub(crate) fn omitted_v1<R>(&self, write: impl FnOnce() -> R) -> R {
        struct Restore(usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                OMITTED_ARENA_V1.with(|omitted| omitted.set(self.0));
            }
        }
        let _restore =
            Restore(OMITTED_ARENA_V1.with(|omitted| omitted.replace(self as *const Self as usize)));
        write()
    }

    /// Ordered iteration by ascending id: deterministic, never a hash-map walk.
    pub fn iter(&self) -> impl Iterator<Item = (ObjectId, &T)> {
        self.items
            .iter()
            .enumerate()
            .map(|(i, v)| (ObjectId(i as u32), v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (ObjectId, &mut T)>
    where
        T: Clone,
    {
        self.mutable_items()
            .iter_mut()
            .enumerate()
            .map(|(i, v)| (ObjectId(i as u32), v))
    }
}

impl<T> std::ops::Index<ObjectId> for Arena<T> {
    type Output = T;
    fn index(&self, id: ObjectId) -> &T {
        self.get(id)
    }
}

impl<T: Clone> std::ops::IndexMut<ObjectId> for Arena<T> {
    fn index_mut(&mut self, id: ObjectId) -> &mut T {
        self.get_mut(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_reads_match_the_backing_vector_across_detachment() {
        fn check(arena: &Arena<u16>) {
            for (index, value) in arena.items.iter().enumerate() {
                let id = ObjectId(index as u32);
                assert!(std::ptr::eq(arena.get(id), value));
                assert!(std::ptr::eq(arena.try_get(id).unwrap(), value));
            }
            for index in [arena.items.len() as u32, u32::MAX] {
                let id = ObjectId(index);
                assert_eq!(arena.try_get(id), arena.items.get(index as usize));
                assert!(std::panic::catch_unwind(|| arena.get(id)).is_err());
            }
        }
        let mut arena = Arena::new();
        check(&arena);
        let first = arena.push(10);
        arena.push(20);
        let shared = arena.clone();
        check(&arena);
        arena[first] = 30;
        arena.push(40);
        check(&arena);
        check(&shared);
    }

    #[test]
    fn ids_assigned_in_push_order() {
        let mut arena: Arena<&str> = Arena::new();
        let a = arena.push("first");
        let b = arena.push("second");
        assert_eq!(a, ObjectId(0));
        assert_eq!(b, ObjectId(1));
        assert_eq!(*arena.get(a), "first");
        assert_eq!(*arena.get(b), "second");
    }

    #[test]
    fn opponent_flips_p0_p1() {
        assert_eq!(PlayerId::P0.opponent(), PlayerId::P1);
        assert_eq!(PlayerId::P1.opponent(), PlayerId::P0);
    }

    #[test]
    fn iter_is_id_ordered() {
        let mut arena: Arena<i32> = Arena::new();
        arena.push(10);
        arena.push(20);
        arena.push(30);
        let ids: Vec<ObjectId> = arena.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec![ObjectId(0), ObjectId(1), ObjectId(2)]);
    }

    #[test]
    fn arena_clones_detach_for_every_mutation_entry_point() {
        let mut original = Arena::new();
        let first = original.push(vec![10u16, 11]);
        let second = original.push(vec![20]);
        let original_bytes = serde_json::to_vec(&original).unwrap();

        let mut by_get = original.clone();
        by_get.get_mut(first).push(12);
        let mut by_index = original.clone();
        by_index[second].push(21);
        let mut by_iter = original.clone();
        for (id, value) in by_iter.iter_mut() {
            value.push(id.0 as u16);
        }
        let mut by_push = original.clone();
        assert_eq!(by_push.push(vec![30]), ObjectId(2));

        assert_eq!(by_get[first], vec![10, 11, 12]);
        assert_eq!(by_index[second], vec![20, 21]);
        assert_eq!(by_iter[first], vec![10, 11, 0]);
        assert_eq!(by_iter[second], vec![20, 1]);
        assert_eq!(by_push[ObjectId(2)], vec![30]);
        assert_eq!(serde_json::to_vec(&original).unwrap(), original_bytes);
        assert_eq!(original.len(), 2);
        assert_eq!(by_get[second], original[second]);
        assert_eq!(by_index[first], original[first]);
    }

    #[test]
    fn arena_legacy_serialization_and_hash_are_value_based() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let bytes = br#"{"items":[[10,11],[20]]}"#;
        let restored: Arena<Vec<u16>> = serde_json::from_slice(bytes).unwrap();
        let mut independently_built = Arena::new();
        independently_built.push(vec![10u16, 11]);
        independently_built.push(vec![20]);

        assert_eq!(serde_json::to_vec(&restored).unwrap().as_slice(), bytes);
        assert_eq!(restored, independently_built);
        let mut restored_hash = DefaultHasher::new();
        let mut independent_hash = DefaultHasher::new();
        restored.hash(&mut restored_hash);
        independently_built.hash(&mut independent_hash);
        assert_eq!(restored_hash.finish(), independent_hash.finish());
    }
}
