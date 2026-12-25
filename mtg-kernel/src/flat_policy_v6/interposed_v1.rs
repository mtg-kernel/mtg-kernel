//! FlatV9 interposed effect authority (design `FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md`
//! B23-B25).
//!
//! The engine asks every as-enters and Miracle choice before it drains a
//! suspended effect (`engine.rs` advance loop; the chain
//! `eternal_cards_v1::e3::entry_choice_issuer_v1`). Such a menu belongs to
//! its own live source, not to the suspended effect. FlatV9 admits it, with
//! no new rows, only when the engine's own chain proves the authority: the
//! issuer recomputed from the same state issues exactly this decision, the
//! issuer is one the pool reaches, and the rows are exactly its generic
//! numbered options. A Miracle menu is admitted only for its owner.
//!
//! In a build with the Eternal cards the same proof also opens the menus of a
//! few cards outside the pool (`UNMARKED_QUESTIONS_V1`), without a marker.

use crate::eternal_cards_v1::e3::{entry_choice_issuer_v1, EntryChoiceIssuerV1};
#[cfg(any(test, feature = "limited-fdn-fixtures"))]
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::ids::ObjectId;
use crate::mana::ManaColor;
use crate::policy_surface_v5::{PolicyActionV5, PolicyDecisionV5};
use crate::rl::{ActionSemanticV1, CardStableRefV1, CorePolicyActionCandidateV1};
use crate::state::GameState;
use crate::surface::{SurfaceAction, SurfaceDecision};
use serde::{Deserialize, Serialize};

/// The issuers FlatV9 admits (design v8 B25): every pool issuer of the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InterposedIssuerV1 {
    Miracle,
    Painter,
    MultiversalPassageType,
    EntryLifePayment,
    MoxDiamond,
    PhantasmalImageCopy,
    SuperiorSpiderManCopy,
    ViviOrnitier,
}

/// One Vivi Ornitier mana combination: option `k` adds `first_count` of the
/// first color and `second_count` of the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ManaCombinationV1 {
    pub(crate) first_count: u16,
    pub(crate) second_count: u16,
}

/// The issuer's visible evidence (B25), which the Python reference checks
/// against the observation and binds the option count to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InterposedEvidenceV1 {
    /// As-enters life payment: the life fee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fee: Option<u8>,
    /// Mox Diamond: the actor's hand lands, in option order. A copy menu: the
    /// candidates, in option order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cards: Vec<CardStableRefV1>,
    /// Vivi Ornitier: the two colors and the combinations, in option order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) colors: Option<[ManaColor; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) combinations: Vec<ManaCombinationV1>,
}

/// `extensions.flat_v9.interposed_effect_choice` (B24): present only when the
/// FlatV9 rule admits the decision's menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InterposedEffectChoiceV1 {
    pub(crate) issuer: InterposedIssuerV1,
    pub(crate) source: CardStableRefV1,
    pub(crate) option_count: u16,
    pub(crate) evidence: InterposedEvidenceV1,
}

fn admitted_issuer_v1(issuer: EntryChoiceIssuerV1) -> Option<InterposedIssuerV1> {
    use EntryChoiceIssuerV1 as E;
    use InterposedIssuerV1 as I;
    Some(match issuer {
        E::Miracle => I::Miracle,
        E::Painter => I::Painter,
        E::MultiversalPassageType => I::MultiversalPassageType,
        E::EntryLifePayment { .. } => I::EntryLifePayment,
        E::MoxDiamond => I::MoxDiamond,
        E::PhantasmalImageCopy => I::PhantasmalImageCopy,
        E::SuperiorSpiderManCopy => I::SuperiorSpiderManCopy,
        E::ViviOrnitier => I::ViviOrnitier,
        E::Other => return None,
    })
}

/// Cards outside the pool whose as-enters question can open while another
/// effect is suspended: Flash puts such a creature onto the battlefield, or
/// one that enters as a copy of such a permanent, and still has to ask for
/// its payment. FlatV9 reads these menus as the numbered options they are.
/// They carry no B24 marker, so the exported contract doesn't name them.
#[cfg(feature = "eternal-fixtures")]
const UNMARKED_QUESTIONS_V1: [&str; 4] = [
    "Serra's Emissary",
    "Pithing Needle",
    "Phyrexian Revoker",
    "Phyrexian Processor",
];

/// Whether `source`, as it is on the battlefield now (a copy has the copied
/// card's definition), asks one of the unmarked questions.
#[cfg(feature = "eternal-fixtures")]
fn asks_unmarked_question_v1(state: &GameState, source: ObjectId) -> bool {
    state
        .objects
        .try_get(source)
        .and_then(|live| crate::card_def::CARD_DEFS.get(usize::from(live.card_def)))
        .is_some_and(|def| UNMARKED_QUESTIONS_V1.contains(&def.name))
}

/// The proven issuer and source of an interposed menu (B23), or None: the
/// origin is a `ChooseEffectOption` decision that the chain, recomputed from
/// this state, issues itself; a Miracle's actor owns the card; an effect is
/// suspended with another source; and the rows are exactly the generic
/// numbered options of the decision, each paired with its own option. The
/// callers check whether FlatV9 admits the issuer.
pub(crate) fn interposed_issuer_v1(
    state: &GameState,
    origin: &PolicyDecisionV5,
    candidates: &[CorePolicyActionCandidateV1],
) -> Option<(EntryChoiceIssuerV1, ObjectId)> {
    let PolicyDecisionV5::Surface(SurfaceDecision::Decision(
        decision @ crate::engine::Decision::ChooseEffectOption {
            player,
            source,
            option_count,
        },
    )) = origin
    else {
        return None;
    };
    let (issuer, issued) = entry_choice_issuer_v1(state)?;
    if issued != *decision {
        return None;
    }
    let live = state.objects.try_get(*source)?;
    if issuer == EntryChoiceIssuerV1::Miracle && live.owner != *player {
        return None;
    }
    let pending = state.engine.pending_effect.as_ref()?;
    if pending.resolving_item.source == *source {
        return None;
    }
    if candidates.len() != usize::from(*option_count) {
        return None;
    }
    let seat = crate::rl::PlayerSeatV1::from(*player);
    for (index, candidate) in candidates.iter().enumerate() {
        let index = u16::try_from(index).ok()?;
        let generic = matches!(
            (&candidate.semantic, &candidate.policy_action),
            (
                ActionSemanticV1::ChooseEffectOption {
                    actor,
                    source: row_source,
                    option_index,
                    option_count: row_count,
                },
                PolicyActionV5::Surface(SurfaceAction::Action(
                    crate::engine::Action::ChooseEffectOption(action_index),
                )),
            ) if *actor == seat
                && row_source.arena_id == source.0
                && *option_index == index
                && row_count == option_count
                && *action_index == index
        );
        if !generic {
            return None;
        }
    }
    Some((issuer, *source))
}

/// The proven source of an interposed menu (B23), for the canonical effect
/// rows: an admitted issuer's, or the card that asks an unmarked question.
pub(crate) fn interposed_source_v1(
    state: &GameState,
    origin: &PolicyDecisionV5,
    candidates: &[CorePolicyActionCandidateV1],
) -> Option<ObjectId> {
    let (issuer, source) = interposed_issuer_v1(state, origin, candidates)?;
    #[cfg(feature = "eternal-fixtures")]
    if issuer == EntryChoiceIssuerV1::Other {
        return asks_unmarked_question_v1(state, source).then_some(source);
    }
    admitted_issuer_v1(issuer).map(|_| source)
}

/// The B24 marker of the session's live decision, or None when the FlatV9
/// rule does not admit an interposed menu there. Only the exporter reads it.
#[cfg(any(test, feature = "limited-fdn-fixtures"))]
pub(crate) fn interposed_marker_v1(
    session: &crate::rl_session::FastActorSessionV1,
) -> Result<Option<InterposedEffectChoiceV1>, FlatDecisionErrorV2> {
    if !session.is_cube_v1() {
        return Ok(None);
    }
    let Some((origin, candidates)) = session.current_origin_and_candidates_v9() else {
        return Ok(None);
    };
    let state = session.game_state();
    let Some((issuer, source)) = interposed_issuer_v1(state, origin, candidates) else {
        return Ok(None);
    };
    let Some(admitted) = admitted_issuer_v1(issuer) else {
        return Ok(None);
    };
    let card = |id: ObjectId| {
        crate::rl::card_ref(state, id).map_err(|_| FlatDecisionErrorV2::InvalidReference)
    };
    let mut evidence = InterposedEvidenceV1::default();
    match issuer {
        EntryChoiceIssuerV1::EntryLifePayment { fee } => evidence.fee = Some(fee),
        EntryChoiceIssuerV1::MoxDiamond => {
            let controller = state.objects.get(source).controller;
            evidence.cards = crate::eternal_legacy_e7a_v1::hand_land_cards(state, controller)
                .into_iter()
                .map(card)
                .collect::<Result<_, _>>()?;
        }
        EntryChoiceIssuerV1::PhantasmalImageCopy | EntryChoiceIssuerV1::SuperiorSpiderManCopy => {
            let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            evidence.cards = candidates.into_iter().map(card).collect::<Result<_, _>>()?;
        }
        EntryChoiceIssuerV1::ViviOrnitier => {
            let pending = crate::eternal_cube_c7b_v1::pending_combo_mana_v1(state)
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            evidence.colors = Some([pending.first, pending.second]);
            evidence.combinations = (pending.min_second..=pending.max_second)
                .map(|second| {
                    pending
                        .amount
                        .checked_sub(second)
                        .map(|first| ManaCombinationV1 {
                            first_count: first,
                            second_count: second,
                        })
                        .ok_or(FlatDecisionErrorV2::ObservationContract)
                })
                .collect::<Result<_, _>>()?;
        }
        EntryChoiceIssuerV1::Miracle
        | EntryChoiceIssuerV1::Painter
        | EntryChoiceIssuerV1::MultiversalPassageType
        | EntryChoiceIssuerV1::Other => {}
    }
    let crate::policy_surface_v5::PolicyDecisionV5::Surface(SurfaceDecision::Decision(
        crate::engine::Decision::ChooseEffectOption { option_count, .. },
    )) = origin
    else {
        return Err(FlatDecisionErrorV2::ObservationContract);
    };
    Ok(Some(InterposedEffectChoiceV1 {
        issuer: admitted,
        source: card(source)?,
        option_count: *option_count,
        evidence,
    }))
}
