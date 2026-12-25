//! Six kinds of public values and choices FlatV9 refused before its contract
//! was frozen (issue 1606). No card on the Cube list shows one; other cards a
//! FlatV9 model may meet do. No column and no width belongs to them:
//!
//! 1. **Toxic.** FlatV9's `keyword_toxic` column carries the keyword, so
//!    [`clear_v1`] removes `characteristics.legend_rules` when the keyword is
//!    all it says. Skrelv, Defector Mite's color grants and Katilda,
//!    Dawnhart Prime's protection have no column and stay refused.
//! 2. **Oil counters.** Evolving Adaptive, the only card with them, gets
//!    +1/+1 for each, so its power and toughness carry them.
//! 3. **Return a permanent** (Glint Hawk). The optional cost choice 4: its
//!    name in the semantic hash, no choice column.
//! 4. **The X of a loyalty ability's -X** (Chandra, Chill of Compliance;
//!    Chandra, Hope's Beacon). `number` of every row of the ability's target
//!    menu ([`loyalty_x_row_v1`]).
//! 5. **A craft material** (Spring-Loaded Sawblades). The cost kind 13: its
//!    name in the semantic hash, no cost column.
//! 6. **Creature choices** (`CreatureChoiceV1`). What the numbered option
//!    does ([`creature_choice_v1`]).
//!
//! Every earlier contract keeps refusing all six.

use crate::effect::{EffectOp, EffectOptionChoicePurpose, PendingEffectChoice};
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{
    ActionSemanticV1, CardPublicV2, CardStableRefV1, PendingEffectChoiceSemanticV4,
    PendingEffectSemanticV4, TargetRefV1,
};
use crate::standard_creature_choices_v1::CreatureChoiceV1;
use crate::standard_legends_v1::LegendCharacteristicsV1;
use crate::state::GameState;

/// What `legend_rules` says about a permanent that only has the keyword
/// toxic 1. Each of Skrelv's grants also names a color.
const TOXIC_KEYWORD_ONLY_V1: LegendCharacteristicsV1 = LegendCharacteristicsV1 {
    toxic: 1,
    hexproof_color_mask: 0,
    cant_be_blocked_by_color_mask: 0,
    protection_from_werewolves: false,
};

/// Clears the chosen X of a pending loyalty ability and the meanings of a
/// creature choice's options, which this module's rows carry.
pub(super) fn clear_v1(observation: &mut ObservationV6) {
    let engine = &mut observation.projection.surface.engine_context;
    if let Some(pending) = &mut engine.pending_activation {
        pending.loyalty_x = None;
    }
    if let Some(PendingEffectSemanticV4 {
        choice:
            Some(PendingEffectChoiceSemanticV4::Options {
                creature_options, ..
            }),
        ..
    }) = &mut engine.pending_effect
    {
        *creature_options = None;
    }
}

/// Clears a public card's oil counters and its toxic keyword.
pub(super) fn clear_card_v1(card: &mut CardPublicV2) {
    card.counters.oil = 0;
    if card.characteristics.legend_rules == Some(TOXIC_KEYWORD_ONLY_V1) {
        card.characteristics.legend_rules = None;
    }
}

/// The X already chosen for the pending activation's -X, which each row of
/// its target menu carries; None when no such X is pending. Errs on any other
/// row, which would lose the X that [`clear_v1`] takes from the observation.
pub(crate) fn loyalty_x_row_v1(
    state: &GameState,
    semantic: &ActionSemanticV1,
) -> Result<Option<u8>, ()> {
    let pending = state.engine.pending_activation.as_ref();
    let Some(x) = pending.and_then(|pending| pending.loyalty_x) else {
        return Ok(None);
    };
    match semantic {
        // The number of a stack item's row is its index.
        ActionSemanticV1::ChooseTarget {
            target: TargetRefV1::StackItem { .. },
            ..
        } => Err(()),
        ActionSemanticV1::ChooseTarget { .. }
        | ActionSemanticV1::ChooseEffectTarget { .. }
        | ActionSemanticV1::FinishEffectSelection { .. } => Ok(Some(x)),
        _ => Err(()),
    }
}

/// What one numbered option of a creature choice does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CreatureChoiceRowV1 {
    /// The engine's own answer, the row's `number`. 0 declines or stops.
    /// Tranquil Frillback: how many {G} are paid. Zoraline, Cosmos Caller: 1
    /// pays. Glissa Sunslayer: the removed counter's kind, as its position in
    /// `CounterKindV1::ALL` plus one.
    Answer(u8),
    /// Assimilation Aegis: the exiled card the equipped creature becomes a
    /// copy of, the row's `Card` reference.
    CopyOf(CardStableRefV1),
}

/// What option `option_index` of `source`'s menu does when that menu is the
/// resolving effect's creature choice; None for every other menu. Errs when
/// the engine's options do not say it.
pub(crate) fn creature_choice_v1(
    state: &GameState,
    source: &CardStableRefV1,
    option_index: u16,
) -> Result<Option<CreatureChoiceRowV1>, ()> {
    let Some(pending) = state.engine.pending_effect.as_ref() else {
        return Ok(None);
    };
    // A menu interposed before the suspended effect has its own source.
    if pending.resolving_item.source.0 != source.arena_id {
        return Ok(None);
    }
    let Some(PendingEffectChoice::ChooseOption {
        options,
        purpose: EffectOptionChoicePurpose::CreatureChoiceV1 { .. },
        ..
    }) = &pending.choice
    else {
        return Ok(None);
    };
    let Some(EffectOp::CreatureChoiceAnswerV1 { kind, answer }) =
        options.get(usize::from(option_index))
    else {
        return Err(());
    };
    let CreatureChoiceV1::AegisCopy {
        host,
        attachment_timestamp,
    } = *kind
    else {
        return Ok(Some(CreatureChoiceRowV1::Answer(*answer)));
    };
    let candidates = crate::standard_cards_v1::aegis_choice_candidates(
        state,
        &pending.ctx,
        host,
        attachment_timestamp,
    );
    let chosen = candidates.get(usize::from(*answer)).ok_or(())?;
    let card = crate::rl::card_ref(state, chosen.object).map_err(|_| ())?;
    Ok(Some(CreatureChoiceRowV1::CopyOf(card)))
}
