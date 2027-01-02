//! The printed Mox uses the same discard menu and operation replay as a
//! copy. No permanent, zone change or trigger exists at the checkpoint.
use super::*;
use crate::copy_entry_v1::{mox_options, EntryAnswer, Requirement};
use crate::ids::ObjectId;
use crate::state::{AbilitySourceContractV4, ObjectLinkV4};

pub(super) fn definition(id: u16) -> bool {
    crate::card_def::CARD_DEFS
        .get(usize::from(id))
        .is_some_and(|def| def.name == crate::eternal_legacy_e7a_v1::MOX_DIAMOND)
}

pub(super) fn waiting(state: &GameState) -> bool {
    if !cfg!(feature = "eternal-fixtures") {
        return false;
    }
    use crate::effect::{EffectFrame, EffectOp, LibrarySearchDestinationV1, PendingEffectChoice};
    use crate::eternal_cards_v1::EternalOpV1;
    use crate::eternal_legacy_e5b_v1::E5bOpV1;
    use crate::eternal_legacy_e8a_v1::E8aOpV1;
    use crate::standard_cards_v1::StandardOpV1;

    // A linked exile ends when its source leaves, even without a spell
    // on the stack. The outer operation must own that entire departure.
    if state.engine.linked_exile_records.iter().any(|link| {
        definition(link.exiled_card_def)
            && usize::from(link.source.card_def) < crate::card_def::CARD_DEFS.len()
            && crate::effect::battlefield_exile_until_source_leaves(link.source.card_def)
    }) {
        return true;
    }
    let mox = |id| {
        state
            .objects
            .try_get(id)
            .is_some_and(|card| definition(card.card_def))
    };
    let target = |t: &Target| matches!(t, Target::Object(id) if mox(*id));
    if let Some(row) = state.stack.last() {
        // Kitten targets a permanent. Delayed returns carry the exiled
        // incarnations on the trigger instead.
        if mox(row.source) || row.targets.iter().any(target) {
            return true;
        }
        if let Some(EffectOp::StandardV1(StandardOpV1::EternalV1(op))) = &row.inline_effect {
            match op {
                EternalOpV1::E5bV1(E5bOpV1::PheliaReturnV1 { card }) => return mox(card.object),
                EternalOpV1::E8aV1(E8aOpV1::ReturnExiledV1 { cards }) => {
                    return cards.iter().any(|link| mox(link.object));
                }
                _ => {}
            }
        }
    }
    let Some(pending) = state.engine.pending_effect.as_ref() else {
        return false;
    };
    // The last pick clears the choice. On the next advance Tinker and
    // Urza's Saga move the selected card from the saved search frame.
    matches!(
        pending.frames.last(),
        Some(EffectFrame::SearchLibraryCardsToDestination {
            destination: LibrarySearchDestinationV1::Battlefield { .. },
            selected,
            ..
        }) if selected.iter().any(|card| mox(card.object))
    ) || matches!(
        pending.choice.as_ref(),
        Some(PendingEffectChoice::SelectTargets { selected, legal, .. })
            if selected.iter().chain(legal).any(|candidate| target(&candidate.target))
    )
}

pub(super) fn ask(
    state: &mut GameState,
    physical: AbilitySourceContractV4,
    player: PlayerId,
) -> Result<bool, String> {
    if entry_checkpoint_in_flight_v1(state) {
        return Ok(false);
    }
    let menu = Requirement {
        physical,
        copied: physical,
        player,
        options: mox_options(state, player),
    };
    Ok(request_copy_option(state, menu)?.is_some())
}

/// Only a consumed answer in this replay, for this exact incarnation.
fn answer(state: &GameState, object: ObjectId, generation: u32) -> Option<EntryAnswer> {
    let runner = state.engine.linked_aura_operation_v1.runtime.as_ref()?;
    runner
        .answers
        .get(..runner.cursor)?
        .iter()
        .rev()
        .find_map(|answer| {
            let GeneralAnswerV36::CopyEntryOptionV1 { choice, index } = answer else {
                return None;
            };
            if choice.physical.source != object
                || choice.physical.zone_change_count != generation
                || choice.physical != choice.copied
            {
                return None;
            }
            choice.options.get(usize::from(*index)).copied()
        })
}

fn current(state: &GameState, object: ObjectId) -> Option<EntryAnswer> {
    answer(
        state,
        object,
        state.objects.try_get(object)?.zone_change_count,
    )
}

pub(super) fn declined(state: &GameState, object: ObjectId) -> bool {
    current(state, object) == Some(EntryAnswer::Discard(None))
}

pub(crate) fn paid(state: &GameState, link: ObjectLinkV4) -> bool {
    link.zone_change_count.checked_sub(1).is_some_and(|before| {
        matches!(
            answer(state, link.object, before),
            Some(EntryAnswer::Discard(Some(_)))
        )
    })
}

pub(super) fn prepare(state: &mut GameState, events: &mut [ProposedEvent]) -> bool {
    if !cfg!(feature = "eternal-fixtures")
        || state.engine.linked_aura_operation_v1.runtime.is_none()
    {
        return true;
    }
    // Only a held Meddling Mage gives this step an owner (#1945).
    let runner = state.engine.linked_aura_operation_v1.runtime.as_ref();
    if runner.is_some_and(|runner| runner.mox_after_entry) {
        return true;
    }
    for event in events {
        let ProposedEvent::ZoneChange(change) = event else {
            continue;
        };
        if change.to_zone != Zone::Battlefield || change.battlefield_manifested_v1 {
            continue;
        }
        let id = change.object;
        let Some(card) = state.objects.try_get(id) else {
            continue;
        };
        if card.zone == Zone::Battlefield || !definition(card.card_def) {
            continue;
        }
        let physical = AbilitySourceContractV4::capture(state, id);
        let player = change
            .battlefield_controller
            .unwrap_or(if card.zone == Zone::Stack {
                card.controller
            } else {
                card.owner
            });
        // Show and Tell already asked while all the hands were intact.
        if current(state, id).is_none() {
            match ask(state, physical, player) {
                Ok(true) => {}
                Ok(false) => return false,
                Err(error) => {
                    let _ = crate::step_bound_v1::crossing_from_error_v1(&error, state);
                    if !crate::step_bound_v1::work_exceeded_v1(state) {
                        state.engine.halted = Some((
                            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                            id,
                        ));
                    }
                    return false;
                }
            }
        }
        match current(state, id) {
            // Show and Tell has already collected both choices. For
            // multiple returns to the same player (Yorion), spend the
            // chosen land before building that player's next menu.
            Some(EntryAnswer::Discard(Some(land))) => {
                if AbilitySourceContractV4::capture(state, land.source) != land {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        land.source,
                    ));
                    return false;
                }
                crate::engine::commit_discarded_card(state, land.source);
                if crate::step_bound_v1::work_exceeded_v1(state)
                    || entry_checkpoint_in_flight_v1(state)
                    || state.engine.halted.is_some()
                {
                    return false;
                }
            }
            Some(EntryAnswer::Discard(None)) => {
                *event = ProposedEvent::zone_change(id, Zone::Graveyard)
            }
            _ => return false,
        }
    }
    true
}
