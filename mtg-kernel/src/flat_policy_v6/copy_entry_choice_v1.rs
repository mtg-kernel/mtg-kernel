//! FlatV9 copy entry (C/R addendum v3, design
//! `FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md` A2 C, B38, B39).
//!
//! A Phyrexian Metamorph put onto the battlefield without being cast asks its
//! copy choice from the shared entry checkpoint (`pending_meddling_mage_v1`),
//! and, after copying Painter's Servant or Mox Diamond, that permanent's own
//! entry option. The frozen Cube guard refuses every such checkpoint. Inside
//! the V9 scope this module admits it as an entry choice of its live source,
//! the entering Metamorph, only when the checkpoint world proves the
//! authority:
//!
//! - the entrant is a physical Phyrexian Metamorph at its recorded pre-entry
//!   zone;
//! - a registered producer (`copy_entry_v1::registered_route`) is on the
//!   checkpoint world's stack and takes its entrant from that zone: the copy
//!   step's own recorded producer item, or, for the option step, whose
//!   checkpoint stores no producer, the item the checkpoint world carries
//!   back on top of the stack (B-A3);
//! - an option step copies Painter's Servant or Mox Diamond, the pool's only
//!   such donors, with exactly their options;
//! - the session's decision is exactly the one recomputed here from the
//!   checkpoint's choice ([`copy_entry_binds_v1`]).
//!
//! Nothing here reads the checkpoint's saved world or its earlier answers, so
//! Show and Tell's private hand answers stay private.

use crate::copy_entry_v1::EntryAnswer;
use crate::eternal_sideboard_s1b_v1::meddling_mage_entry as mage;
use crate::ids::PlayerId;
use crate::linked_aura_operation_v1::GeneralChoiceV36;
use crate::mana::ManaColor;
use crate::policy_surface_v5::PolicyDecisionV5;
use crate::rl::{CardStableRefV1, PlayerSeatV1};
use crate::state::{AbilitySourceContractV4, GameState, StackItem, Target, Zone};
use crate::surface::SurfaceDecision;
use serde::{Deserialize, Serialize};

/// The step an admitted checkpoint asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CopyEntryStepV1 {
    /// The copy choice: one candidate, or finish without one.
    Copy,
    /// The copied permanent's own entry option.
    Option,
}

/// What an option step's options mean (B39).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CopyEntryMeaningV1 {
    /// Painter's Servant: the five colors, in `COLORS` order.
    PainterColor,
    /// Mox Diamond: decline, then the chooser's hand lands in option order.
    MoxDiamondDiscard,
}

/// The authority of an admitted checkpoint (B38), recomputed from the
/// checkpoint's choice and the checkpoint world alone. The step and the
/// options are read by the marker, which only the exporters build.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(any(test, feature = "limited-fdn-fixtures")), allow(dead_code))]
pub(crate) struct CopyEntryAuthorityV1 {
    pub(crate) step: CopyEntryStepV1,
    /// The registered producer's position in the checkpoint world's stack.
    pub(crate) producer_index: usize,
    pub(crate) entrant: AbilitySourceContractV4,
    pub(crate) chooser: PlayerId,
    /// The copy step's candidates, in menu order.
    pub(crate) candidates: Vec<AbilitySourceContractV4>,
    /// The option step's copied permanent, its meaning and its options.
    pub(crate) donor: Option<(AbilitySourceContractV4, CopyEntryMeaningV1)>,
    pub(crate) options: Vec<EntryAnswer>,
    /// The decision the checkpoint issues.
    pub(crate) decision: crate::engine::Decision,
}

/// The pre-entry zone a stack item's registered copy-entry route takes its
/// entrant from: Show and Tell's hand, or a registered resolving spell or
/// ability's zone.
fn producer_zone_v1(item: &StackItem) -> Option<Zone> {
    if mage::show_and_tell::printed(item) {
        return Some(Zone::Hand);
    }
    mage::resolving_copy_route(item).map(|(from, _)| from)
}

/// Whether a spell's stack contract names the recorded producer's
/// incarnation.
fn names_producer_v1(
    stack: &crate::state::StackSourceContractV4,
    producer: &AbilitySourceContractV4,
) -> bool {
    stack.source == producer.source
        && stack.card_def == producer.card_def
        && stack.owner == producer.owner
        && stack.controller == producer.controller
        && stack.zone == producer.zone
        && stack.zone_change_count == producer.zone_change_count
}

/// The entrant is a physical Phyrexian Metamorph at its recorded pre-entry
/// zone and incarnation.
fn physical_entrant_v1(state: &GameState, entrant: &AbilitySourceContractV4) -> bool {
    Some(entrant.card_def) == crate::card_def::card_id_by_name("Phyrexian Metamorph")
        && mage::physical_copy_entrant(state, entrant.source, entrant.zone)
        && state.objects.try_get(entrant.source).is_some_and(|live| {
            live.card_def == entrant.card_def
                && live.owner == entrant.owner
                && live.zone_change_count == entrant.zone_change_count
        })
}

/// The donor's meaning, when its options are exactly what the donor offers:
/// Painter's Servant's five colors in `COLORS` order, or Mox Diamond's
/// decline followed by at least zero distinct discards.
fn donor_meaning_v1(
    donor: &AbilitySourceContractV4,
    options: &[EntryAnswer],
) -> Option<CopyEntryMeaningV1> {
    let name = crate::card_def::CARD_DEFS
        .get(usize::from(donor.card_def))?
        .name;
    match name {
        "Painter's Servant" => {
            let colors: Vec<_> = crate::eternal_legacy_e9a_v1::statics::COLORS
                .into_iter()
                .map(EntryAnswer::Color)
                .collect();
            (options == colors.as_slice()).then_some(CopyEntryMeaningV1::PainterColor)
        }
        "Mox Diamond" => {
            let (first, lands) = options.split_first()?;
            let distinct = lands.iter().enumerate().all(|(index, land)| {
                matches!(land, EntryAnswer::Discard(Some(_))) && !lands[..index].contains(land)
            });
            (*first == EntryAnswer::Discard(None) && distinct)
                .then_some(CopyEntryMeaningV1::MoxDiamondDiscard)
        }
        _ => None,
    }
}

/// The admitted copy-entry checkpoint's authority, or None when the pending
/// checkpoint is not one B38 admits (or none is pending). Reads only the
/// checkpoint's choice and the checkpoint world's live objects and stack.
pub(crate) fn copy_entry_authority_v1(state: &GameState) -> Option<CopyEntryAuthorityV1> {
    let checkpoint = state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_ref()?;
    let copy_menu = |player: PlayerId,
                     entrant: AbilitySourceContractV4,
                     candidates: &[AbilitySourceContractV4]| {
        crate::engine::Decision::ChooseEffectTargets {
            player,
            source: entrant.source,
            selected_count: 0,
            min_targets: 0,
            max_targets: 1,
            can_finish: true,
            legal_targets: candidates
                .iter()
                .map(|candidate| Target::Object(candidate.source))
                .collect(),
        }
    };
    let authority = match &checkpoint.choice {
        GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. } => {
            // A Vial entry's menu names its producer, not the entrant.
            if choice.decision_source() != choice.physical.source {
                return None;
            }
            let producer_index = state
                .stack
                .iter()
                .position(|item| item.v4.stack_item_id == choice.stack_item)?;
            let item = &state.stack[producer_index];
            let recorded = match crate::copy_entry_v1::ability_route(item) {
                Some((_, _, source)) => source == choice.producer,
                None => item
                    .v4
                    .source_contract
                    .as_ref()
                    .is_some_and(|stack| names_producer_v1(stack, &choice.producer)),
            };
            if !recorded {
                return None;
            }
            let chooser = choice.chooser();
            CopyEntryAuthorityV1 {
                step: CopyEntryStepV1::Copy,
                producer_index,
                entrant: choice.physical,
                chooser,
                candidates: choice.candidates.clone(),
                donor: None,
                options: Vec::new(),
                decision: copy_menu(chooser, choice.physical, &choice.candidates),
            }
        }
        GeneralChoiceV36::ShowAndTellV1 { choice, .. } => {
            // Show and Tell's hand stage stays refused: its answers are
            // private.
            let entrant = choice.physical?;
            let producer_index = state.stack.iter().position(|item| {
                mage::show_and_tell::printed(item)
                    && item
                        .v4
                        .source_contract
                        .as_ref()
                        .is_some_and(|stack| names_producer_v1(stack, &choice.producer))
            })?;
            CopyEntryAuthorityV1 {
                step: CopyEntryStepV1::Copy,
                producer_index,
                entrant,
                chooser: choice.player,
                candidates: choice.candidates.clone(),
                donor: None,
                options: Vec::new(),
                decision: copy_menu(choice.player, entrant, &choice.candidates),
            }
        }
        GeneralChoiceV36::CopyEntryOptionV1 { choice, .. } => {
            // B-A3: the option checkpoint stores no producer. The checkpoint
            // world carries the resolving producer back on top of the stack
            // (`linked_aura_operation_v1::mage_checkpoint_world`).
            let producer_index = state.stack.len().checked_sub(1)?;
            let meaning = donor_meaning_v1(&choice.copied, &choice.options)?;
            let donor = state.objects.try_get(choice.copied.source)?;
            if donor.zone != Zone::Battlefield
                || donor.zone != choice.copied.zone
                || donor.zone_change_count != choice.copied.zone_change_count
                || donor.card_def != choice.copied.card_def
            {
                return None;
            }
            CopyEntryAuthorityV1 {
                step: CopyEntryStepV1::Option,
                producer_index,
                entrant: choice.physical,
                chooser: choice.player,
                candidates: Vec::new(),
                donor: Some((choice.copied, meaning)),
                options: choice.options.clone(),
                decision: crate::engine::Decision::ChooseEffectOption {
                    player: choice.player,
                    source: choice.physical.source,
                    option_count: u16::try_from(choice.options.len()).ok()?,
                },
            }
        }
        _ => return None,
    };
    let producer = &state.stack[authority.producer_index];
    (producer_zone_v1(producer) == Some(authority.entrant.zone)
        && physical_entrant_v1(state, &authority.entrant)
        && authority.candidates.iter().all(|candidate| {
            state.objects.try_get(candidate.source).is_some_and(|live| {
                live.zone == Zone::Battlefield
                    && live.zone == candidate.zone
                    && live.zone_change_count == candidate.zone_change_count
            })
        }))
    .then_some(authority)
}

/// Whether the pending checkpoint is a copy entry B38 admits.
pub(crate) fn copy_entry_admitted_v1(state: &GameState) -> bool {
    copy_entry_authority_v1(state).is_some()
}

/// B38's binding: the session's decision is exactly the one the admitted
/// checkpoint issues, and its actor is the checkpoint's chooser.
pub(crate) fn copy_entry_binds_v1(
    authority: &CopyEntryAuthorityV1,
    origin: &PolicyDecisionV5,
    actor: PlayerId,
) -> bool {
    authority.chooser == actor
        && matches!(origin, PolicyDecisionV5::Surface(SurfaceDecision::Decision(decision))
            if *decision == authority.decision)
}

/// The donor reference of an option step's rows (B39): the public
/// battlefield permanent the entering Metamorph copied, when `source` names
/// that Metamorph.
pub(crate) fn copy_entry_donor_v1(
    state: &GameState,
    source: &CardStableRefV1,
) -> Option<CardStableRefV1> {
    let authority = copy_entry_authority_v1(state)?;
    let (donor, _) = authority.donor?;
    let entrant = crate::rl::card_ref(state, authority.entrant.source).ok()?;
    if entrant != *source {
        return None;
    }
    crate::rl::card_ref(state, donor.source).ok()
}

/// `extensions.flat_v9.copy_entry_choice` (B39): the admitted checkpoint's
/// authority as public evidence for the Python reference, present only at
/// the chooser's decision while B38 admits the checkpoint. Built from the
/// checkpoint's choice and the checkpoint world's live objects alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CopyEntryChoiceV1 {
    pub(crate) step: CopyEntryStepV1,
    /// The registered producer's index in the public stack.
    pub(crate) producer_stack_index: u32,
    pub(crate) entrant: CardStableRefV1,
    pub(crate) actor: PlayerSeatV1,
    /// Copy step: the candidates in menu order. The bounds are 0 to 1
    /// targets with finish allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) candidates: Vec<CardStableRefV1>,
    /// Option step: the option count, the donor and its meaning's evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) option_count: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) donor: Option<CardStableRefV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) meaning: Option<CopyEntryMeaningV1>,
    /// Painter's Servant: the five colors, in option order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) colors: Vec<ManaColor>,
    /// Mox Diamond: the hand lands after the decline, in option order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cards: Vec<CardStableRefV1>,
}

/// The B39 marker for `actor`'s decision, or None when B38 admits no
/// checkpoint there. Only the exporters read it.
#[cfg(any(test, feature = "limited-fdn-fixtures"))]
pub(crate) fn copy_entry_marker_v1(
    state: &GameState,
    actor: PlayerId,
) -> Result<Option<CopyEntryChoiceV1>, crate::flat_policy_v2::FlatDecisionErrorV2> {
    use crate::flat_policy_v2::FlatDecisionErrorV2;
    let Some(authority) = copy_entry_authority_v1(state) else {
        return Ok(None);
    };
    if authority.chooser != actor {
        return Ok(None);
    }
    let card =
        |id| crate::rl::card_ref(state, id).map_err(|_| FlatDecisionErrorV2::InvalidReference);
    let mut marker = CopyEntryChoiceV1 {
        step: authority.step,
        producer_stack_index: u32::try_from(authority.producer_index)
            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        entrant: card(authority.entrant.source)?,
        actor: actor.into(),
        candidates: authority
            .candidates
            .iter()
            .map(|candidate| card(candidate.source))
            .collect::<Result<_, _>>()?,
        option_count: None,
        donor: None,
        meaning: None,
        colors: Vec::new(),
        cards: Vec::new(),
    };
    if let Some((donor, meaning)) = authority.donor {
        marker.option_count = Some(
            u16::try_from(authority.options.len())
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        marker.donor = Some(card(donor.source)?);
        marker.meaning = Some(meaning);
        for option in &authority.options {
            match option {
                EntryAnswer::Color(color) => marker.colors.push(*color),
                EntryAnswer::Discard(Some(land)) => marker.cards.push(card(land.source)?),
                EntryAnswer::Discard(None) => {}
                _ => return Err(FlatDecisionErrorV2::ObservationContract),
            }
        }
    }
    Ok(Some(marker))
}
