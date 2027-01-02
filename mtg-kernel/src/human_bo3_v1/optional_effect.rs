//! What a player reads when a card asks about something optional: Delver of
//! Secrets' reveal, Cleansing Wildfire's search, miracle, exile plays,
//! Liliana's piles and The Irencrag. The question is
//! read from the game, because the observation doesn't say what it is about.
//! Every card reference must resolve through the player's visible inventory.

use super::{labels, visible::Handles, HumanDecisionErrorV1 as Error};
use crate::effect::{
    EffectBooleanChoicePurpose as Bool, EffectOp as Op, LibraryCardFilter,
    PendingEffectChoice as Choice,
};
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_legacy_e5b_v1::{live_miracle_offer, miracle_cost, E5bOpV1};
use crate::ids::ObjectId;
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{ActionSemanticV1 as Action, PlayerSeatV1};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::GameState;

/// The text of `action` if it answers one of these questions to `human`, and
/// `None` for any other.
pub(super) fn label(
    state: &GameState,
    action: &Action,
    observation: &ObservationV6,
    handles: &Handles,
    human: PlayerSeatV1,
) -> Result<Option<String>, Error> {
    if labels::actor(action) != Some(human) {
        return Ok(None);
    }
    let choice = state
        .engine
        .pending_effect
        .as_ref()
        .and_then(|effect| effect.choice.as_ref());
    match action {
        Action::ChooseEffectBoolean { source, value, .. } => {
            let Some(Choice::ChooseBoolean {
                player, purpose, ..
            }) = choice
            else {
                return Ok(None);
            };
            if PlayerSeatV1::from(*player) != human {
                return Ok(None);
            }
            match purpose {
                Bool::StandardSacrificePileV1 { .. }
                | Bool::ExilePlay { .. }
                | Bool::StandardMayBecomeEverflameV1 { .. } => {
                    labels::named_boolean(state, action, observation, handles, false)
                }
                Bool::LookAtTopMayRevealThen { top, .. } => {
                    // The player looks at this card, so their own view has it.
                    let card = observation.known_library_cards[player.index()]
                        .iter()
                        .map(|known| &known.card.stable)
                        .find(|card| card.arena_id == top.object.0)
                        .ok_or(Error::InvalidVisibleReference)?;
                    let verb = if *value { "Reveal" } else { "Do not reveal" };
                    let (card, source) = (handles.name(card)?, handles.name(source)?);
                    Ok(Some(format!("{verb} {card} for {source}")))
                }
                Bool::SearchLibraryToBattlefieldTapped {
                    filter: LibraryCardFilter::BasicLand,
                    ..
                } => {
                    let source = handles.name(source)?;
                    Ok(Some(if *value {
                        format!("Search your library for a basic land card for {source}")
                    } else {
                        format!("Do not search your library for {source}")
                    }))
                }
                _ => Ok(None),
            }
        }
        Action::ChooseEffectOption {
            source,
            option_index,
            option_count: 2,
            ..
        } => match choice {
            // The spell that drew the card may still be resolving. It has no
            // open question of its own then.
            None => {
                if live_miracle_offer(state).is_none_or(|offer| offer.object.0 != source.arena_id) {
                    return Ok(None);
                }
                let card = handles.name(source)?;
                match option_index {
                    0 => Ok(Some(format!("Keep {card} hidden in your hand"))),
                    1 => Ok(Some(format!("Reveal {card} for its miracle"))),
                    _ => Err(Error::UnsupportedPrompt),
                }
            }
            Some(Choice::ChooseOption {
                player, options, ..
            }) if PlayerSeatV1::from(*player) == human && is_miracle_payment(options) => {
                let card = handles.name(source)?;
                let (colors, generic) = miracle_cost(state, ObjectId(source.arena_id))
                    .ok_or(Error::UnsupportedPrompt)?;
                let mut cost = String::new();
                if generic != 0 {
                    cost.push_str(&format!("{{{generic}}}"));
                }
                for &color in colors {
                    cost.push_str(&format!("{{{}}}", labels::color(color)));
                }
                match option_index {
                    0 => Ok(Some(format!("Pay {cost} to cast {card}"))),
                    1 => Ok(Some(format!("Do not cast {card}"))),
                    _ => Err(Error::UnsupportedPrompt),
                }
            }
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

/// Whether `options` are exactly the two answers of a resolving miracle
/// trigger: cast the card for its miracle cost, or don't.
fn is_miracle_payment(options: &[Op]) -> bool {
    matches!(
        options,
        [
            Op::StandardV1(StandardOpV1::EternalV1(EternalOpV1::E5bV1(E5bOpV1::MiracleCastV1))),
            Op::Sequence(decline),
        ] if decline.is_empty()
    )
}
