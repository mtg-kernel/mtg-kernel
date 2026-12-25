//! The stored hashes of stack rows in an export (#1691).
//!
//! Five cards keep a SHA-256 of a stack row in the history, object numbers
//! included. An export renumbers the objects, so the hash of a row that still
//! waits no longer fits, and any hash of an original row would let a reader
//! find the original numbers.
use super::{bonder, denial, knowledge, portent, standstill, JournalV1};
use crate::event::CommittedEvent;
use crate::ids::StackItemId;
use crate::state::{GameState, StackItem};

/// The original game and its export, with the same history positions and the
/// same rows on the stack.
pub(super) struct WorldsV1<'a> {
    pub native: &'a GameState,
    pub out: &'a GameState,
}

impl<'a> WorldsV1<'a> {
    /// The row `item` of the original game, if it still waits or resolves, and
    /// the same row in the export.
    pub(super) fn waiting(&self, item: StackItemId) -> Option<[&'a StackItem; 2]> {
        let resolving = |state: &'a GameState| {
            let pending = state.engine.pending_effect.as_ref();
            pending.map(|pending| &pending.resolving_item)
        };
        resolving(self.native)
            .into_iter()
            .zip(resolving(self.out))
            .chain(self.native.stack.iter().zip(&self.out.stack))
            .find(|(row, _)| row.v4.stack_item_id == item)
            .map(|(native, out)| [native, out])
    }
}

/// The hash of the exported row, if the original row fits `stored`. A broken
/// game must stay broken.
pub(super) fn rebuilt(
    stored: [u8; 32],
    [native, out]: [Option<[u8; 32]>; 2],
) -> Result<[u8; 32], String> {
    if native != Some(stored) {
        return Err("a waiting stack row no longer fits its stored hash".into());
    }
    out.ok_or_else(|| "an exported stack row has no hash".into())
}

/// Hashes every row that still waits anew in `out`, the renumbered `native`,
/// and sets all other stored row hashes to zeros. No check reads those: each
/// looks up its row by the stack item, which is gone, or by a later change of
/// the same row.
pub(crate) fn rebuild_v1(native: &GameState, out: &mut GameState) -> Result<(), String> {
    if !cfg!(feature = "eternal-fixtures") {
        return Ok(());
    }
    let mut rebuilt = Vec::new();
    let worlds = WorldsV1 { native, out: &*out };
    for (at, event) in native.engine.event_history.iter().enumerate() {
        let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
            continue;
        };
        let Some(CommittedEvent::EternalOwnedDrawV1 { journal: exported }) =
            worlds.out.engine.event_history.get(at)
        else {
            return Err("an export moved a stored row hash".into());
        };
        let mut exported = exported.clone();
        match (&**journal, &mut *exported) {
            (JournalV1::KnowledgeV1(row), JournalV1::KnowledgeV1(new)) => {
                knowledge::rebuild_hash(&worlds, row, new)?;
            }
            (JournalV1::PortentV1(row), JournalV1::PortentV1(new)) => {
                portent::rebuild_hash(&worlds, at, row, new)?;
            }
            (JournalV1::DenialV1(row), JournalV1::DenialV1(new)) => {
                denial::rebuild_hash(&worlds, at, row, new)?;
            }
            (JournalV1::StandstillV1(row), JournalV1::StandstillV1(new)) => {
                standstill::rebuild_hash(&worlds, row, new)?;
            }
            (JournalV1::BonderPaidV1(row), JournalV1::BonderPaidV1(new)) => {
                bonder::rebuild_hashes(&worlds, row, new)?;
            }
            _ => continue,
        }
        rebuilt.push((at, exported));
    }
    for (at, journal) in rebuilt {
        out.engine.event_history[at] = CommittedEvent::EternalOwnedDrawV1 { journal };
    }
    Ok(())
}
