//! FlatV9 wish cards: which card an option of an outside-the-game choice
//! takes (`docs/design/vintage_training_start_v1.md`).
//!
//! Karn, the Great Creator's wish, the sorcery wish, Learn and Extrapolate
//! the Impossible offer cards outside the game as numbered effect options
//! (`eternal_outside_game_v1.rs`). Those cards are in no zone and have no
//! object, so a policy saw only "option 3 of 7", and the numbers shift as
//! cards are taken. Inside the V9 scope a CubeV1 decision shows them to the
//! player who chooses, through rows FlatV9 already has:
//!
//! - the distinct cards are that player's decision-local library, as the
//!   cards of a library search are, in card id order;
//! - an option that stands for one card carries its Source and then one Card
//!   reference to it, as a copy entry's option step does. Every other option
//!   (decline, Karn's exile choice, Learn's discard) keeps its Source alone.
//!
//! Nothing here reads more than `decision_options` tells the chooser, and it
//! tells every other viewer nothing. Without a card outside the game there is
//! no such option, so every other decision keeps its exact rows.

use crate::eternal_outside_game_v1::{decision_options, OutsideGameOptionV1};
use crate::ids::PlayerId;
use crate::policy_observation_v6::{DecisionLocalLibraryV6, PolicyObservationExtensionsV6};
use crate::rl::{CardPrivateV1, CardStableRefV1};
use crate::state::{GameState, Zone};

/// The first arena id of a card outside the game: this base plus the card id.
/// Real objects count up from zero and never come near it, so no reference
/// here names one. The id depends on the card alone, so it says nothing about
/// the list the card comes from.
const OUTSIDE_ARENA_BASE_V1: u32 = 0xFFFF_0000;

/// The pending outside-the-game choice of `actor`: the cards' owner (the
/// effect's controller, who does not answer Extrapolate's last step) and, per
/// option in menu order, the card it takes. None outside the V9 scope, when
/// another choice is pending, for every player but the chooser, and when no
/// option stands for a card.
fn option_cards_v1(state: &GameState, actor: PlayerId) -> Option<(PlayerId, Vec<Option<u16>>)> {
    if !super::in_v9_scope_v1() || hidden_v1() {
        return None;
    }
    let options = decision_options(state, actor.into())?;
    // Extrapolate's second step pairs the card already chosen with each other
    // card. The option takes the other one. A single pair does not say which
    // is which, but it is the only option, so it keeps its Source alone.
    let in_every_pair = |card: &u16| {
        options.iter().all(|option| {
            matches!(option, OutsideGameOptionV1::RevealPair { card_defs } if card_defs.contains(card))
        })
    };
    let cards: Vec<Option<u16>> = options
        .iter()
        .map(|option| match option {
            OutsideGameOptionV1::Card { card_def } => Some(*card_def),
            OutsideGameOptionV1::RevealPair { card_defs } => {
                card_defs.iter().copied().find(|card| !in_every_pair(card))
            }
            _ => None,
        })
        .collect();
    let owner = state.engine.pending_effect.as_ref()?.ctx.controller;
    cards.iter().any(Option::is_some).then_some((owner, cards))
}

/// The stable reference of `owner`'s `card` outside the game. The zone is the
/// one a decision-local library requires; no real library holds the card.
fn outside_ref_v1(owner: PlayerId, card: u16) -> CardStableRefV1 {
    CardStableRefV1 {
        arena_id: OUTSIDE_ARENA_BASE_V1 + u32::from(card),
        card_db_id: card,
        owner: owner.into(),
        controller: owner.into(),
        zone: Zone::Library,
        zone_change_count: 0,
    }
}

/// Adds the cards of `actor`'s outside-the-game choice as its decision-local
/// library. A pending effect that offers options has no library search, so an
/// existing library is another decision's and stays.
pub(crate) fn show_wish_cards_v1(
    state: &GameState,
    actor: PlayerId,
    extensions: &mut PolicyObservationExtensionsV6,
) {
    if extensions.decision_local_library.is_some() {
        return;
    }
    let Some((owner, options)) = option_cards_v1(state, actor) else {
        return;
    };
    let mut cards: Vec<u16> = options.into_iter().flatten().collect();
    cards.sort_unstable();
    cards.dedup();
    extensions.decision_local_library = Some(DecisionLocalLibraryV6 {
        chooser: actor.into(),
        library_owner: owner.into(),
        cards: cards
            .into_iter()
            .map(|card| CardPrivateV1 {
                stable: outside_ref_v1(owner, card),
                // The flat text modes carry no card names.
                card_name: String::new(),
            })
            .collect(),
    });
}

/// `extensions` as the canonical effect rows read them: without the cards of
/// an outside-the-game choice, whose rows keep the engine's option order and
/// name no library card. None when they hold no such cards.
pub(crate) fn without_wish_cards_v1(
    extensions: &PolicyObservationExtensionsV6,
) -> Option<PolicyObservationExtensionsV6> {
    // One card tells: `show_wish_cards_v1` never adds an empty library and
    // never extends a real one.
    let first = extensions.decision_local_library.as_ref()?.cards.first()?;
    (first.stable.arena_id >= OUTSIDE_ARENA_BASE_V1).then(|| PolicyObservationExtensionsV6 {
        decision_local_library: None,
        ..extensions.clone()
    })
}

/// The Card reference of option `index` of `count` in `actor`'s menu, whose
/// rows name `source`: the card outside the game that the option takes, when
/// the pending choice is this menu.
pub(crate) fn wish_card_v1(
    state: &GameState,
    actor: PlayerId,
    source: &CardStableRefV1,
    index: u16,
    count: u16,
) -> Option<CardStableRefV1> {
    let (owner, cards) = option_cards_v1(state, actor)?;
    let pending = state.engine.pending_effect.as_ref()?;
    if pending.resolving_item.source.0 != source.arena_id || cards.len() != usize::from(count) {
        return None;
    }
    let card = *cards.get(usize::from(index))?;
    card.map(|card| outside_ref_v1(owner, card))
}

#[cfg(test)]
thread_local! {
    static HIDDEN_V1: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a test hides the cards, which gives the rows without this module.
fn hidden_v1() -> bool {
    #[cfg(test)]
    {
        HIDDEN_V1.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Runs `run` with the cards hidden from every encode of this thread.
#[cfg(test)]
pub(crate) fn with_wish_cards_hidden_v1<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            HIDDEN_V1.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(HIDDEN_V1.with(|cell| cell.replace(true)));
    run()
}
