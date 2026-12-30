//! London mulligans before the first gameplay advance of a native human game.
//!
//! The human may repeatedly return seven cards, shuffle and draw seven, then
//! keep and bottom one card per mulligan in a chosen order. The other seat
//! explicitly keeps seven because no mulligan model has been trained here.
//! Human mulligans consume only that physical owner's checked environment-v2
//! library-shuffle ordinal. No seed, library order or other hand is projected.
//! Initial and replacement opening draws are pregame events. The Ready handoff
//! removes their turn counters and pending event log before gameplay begins.

use crate::event::{self, LibraryInsertVisibility, LibraryPlacement, ProposedEvent};
use crate::ids::PlayerId;
use crate::rl::PlayerSeatV1;
use crate::rl_session::{FastActorSessionV1, SessionDeckHashesV1, SessionDeckIdsV1};
use crate::sideboard::DeckFormatV1;
use crate::state::{GameState, Step, Zone};
use crate::step_bound_v1::{carry_staged_work_v1, crossed_native_v1, StopV1};
use serde::Serialize;
use std::collections::BTreeSet;

pub const HUMAN_OPENING_SCHEMA_V1: &str = "mtg-kernel-human-london-opening/v1";
pub const MODEL_MULLIGAN_POLICY_V1: &str = "keep-seven-untrained-mulligan-policy";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanOpeningPhaseV1 {
    Mulligan,
    Bottom,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HumanOpeningCardV1 {
    pub index: u32,
    pub card_id: u16,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HumanOpeningViewV1 {
    pub schema: &'static str,
    pub human_seat: PlayerSeatV1,
    pub starting_player: PlayerSeatV1,
    pub phase: HumanOpeningPhaseV1,
    pub mulligans_taken: u8,
    pub required_bottom: u8,
    pub hand: Vec<HumanOpeningCardV1>,
    pub can_mulligan: bool,
    pub can_keep: bool,
    pub opponent_hand_count: usize,
    pub opponent_has_kept: bool,
    pub model_mulligan_policy: &'static str,
}

/// The private state cannot be constructed from a user-provided game snapshot.
/// `view` is the only human projection; session construction consumes a Ready
/// opening and is the first operation permitted to advance gameplay.
pub struct HumanOpeningV1 {
    state: GameState,
    human_seat: PlayerId,
    phase: HumanOpeningPhaseV1,
    mulligans_taken: u8,
    episode_id: u64,
    max_physical_decisions: u64,
    max_policy_steps: u64,
    deck_ids: SessionDeckIdsV1,
    deck_hashes: SessionDeckHashesV1,
    deck_format: Option<DeckFormatV1>,
    cube: bool,
    max_stack_objects: Option<u32>,
}

pub(crate) struct ReadyHumanOpeningPartsV1 {
    pub(crate) state: GameState,
    pub(crate) episode_id: u64,
    pub(crate) max_physical_decisions: u64,
    pub(crate) max_policy_steps: u64,
    pub(crate) deck_ids: SessionDeckIdsV1,
    pub(crate) deck_hashes: SessionDeckHashesV1,
    pub(crate) deck_format: Option<DeckFormatV1>,
    pub(crate) cube: bool,
    pub(crate) max_stack_objects: Option<u32>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HumanOpeningErrorV1 {
    InvalidChoice(&'static str),
    Engine(String),
}

impl HumanOpeningErrorV1 {
    fn into_message(self) -> String {
        match self {
            Self::InvalidChoice(message) => message.to_owned(),
            Self::Engine(message) => message,
        }
    }
}

impl HumanOpeningV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        episode_id: u64,
        pair_environment_seed: u64,
        max_physical_decisions: u64,
        max_policy_steps: u64,
        deck_ids: SessionDeckIdsV1,
        mainboards: [Vec<u16>; 2],
        starting_player: PlayerId,
        human_seat: PlayerId,
    ) -> Result<Self, String> {
        Self::new_with_format(
            episode_id,
            pair_environment_seed,
            max_physical_decisions,
            max_policy_steps,
            deck_ids,
            mainboards,
            starting_player,
            human_seat,
            None,
            None,
        )
    }

    #[cfg(feature = "eternal-fixtures")]
    pub fn new_cube_limited(
        episode_id: u64,
        pair_environment_seed: u64,
        caps: crate::cube_draft_v1::GameCaps,
        mainboards: [Vec<u16>; 2],
        human_seat: PlayerId,
    ) -> Result<Self, String> {
        Self::cube_limited_with_hand_knowledge(
            episode_id,
            pair_environment_seed,
            caps,
            mainboards,
            human_seat,
            true,
        )
    }

    #[cfg(feature = "eternal-fixtures")]
    pub(crate) fn cube_limited_with_hand_knowledge(
        episode_id: u64,
        pair_environment_seed: u64,
        caps: crate::cube_draft_v1::GameCaps,
        mainboards: [Vec<u16>; 2],
        human_seat: PlayerId,
        hand_knowledge_by_name_v2: bool,
    ) -> Result<Self, String> {
        if mainboards
            .iter()
            .any(|deck| deck.len() != crate::cube_draft_v1::DECK_CARDS as usize)
            || caps.max_stack_objects.is_none()
        {
            return Err("Cube human games require two 40-card mainboards and a stack cap.".into());
        }
        let mut opening = Self::new_with_format(
            episode_id,
            pair_environment_seed,
            caps.max_physical_decisions,
            caps.max_policy_steps,
            ["cube-play".to_owned(), "cube-draw".to_owned()],
            mainboards,
            PlayerId::P0,
            human_seat,
            Some(DeckFormatV1::Limited40V1),
            caps.max_stack_objects,
        )?;
        // Limited40 controls deck size. Only this client opts into Cube actions.
        opening.cube = true;
        if hand_knowledge_by_name_v2 {
            opening.state.enable_hand_knowledge_by_name_v2();
        }
        Ok(opening)
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_format(
        episode_id: u64,
        pair_environment_seed: u64,
        max_physical_decisions: u64,
        max_policy_steps: u64,
        deck_ids: SessionDeckIdsV1,
        mainboards: [Vec<u16>; 2],
        starting_player: PlayerId,
        human_seat: PlayerId,
        deck_format: Option<DeckFormatV1>,
        max_stack_objects: Option<u32>,
    ) -> Result<Self, String> {
        if human_seat.0 > 1 || starting_player.0 > 1 {
            return Err("invalid opening seat".into());
        }
        if max_physical_decisions == 0 || max_policy_steps == 0 {
            return Err("positive gameplay limits required".into());
        }
        let (deck_hashes, state) = crate::rl_session::human_opening_v1::build_opening_state_v1(
            &mainboards,
            pair_environment_seed,
            starting_player,
            deck_format,
        )?;
        validate_opening_state(&state, deck_format)?;
        Ok(Self {
            state,
            human_seat,
            phase: HumanOpeningPhaseV1::Mulligan,
            mulligans_taken: 0,
            episode_id,
            max_physical_decisions,
            max_policy_steps,
            deck_ids,
            deck_hashes,
            deck_format,
            cube: false,
            max_stack_objects,
        })
    }

    pub fn view(&self) -> HumanOpeningViewV1 {
        HumanOpeningViewV1 {
            schema: HUMAN_OPENING_SCHEMA_V1,
            human_seat: self.human_seat.into(),
            starting_player: self.state.starting_player.into(),
            phase: self.phase,
            mulligans_taken: self.mulligans_taken,
            required_bottom: if self.phase == HumanOpeningPhaseV1::Bottom {
                self.mulligans_taken
            } else {
                0
            },
            hand: self.state.players[self.human_seat.index()]
                .hand
                .iter()
                .enumerate()
                .map(|(index, id)| {
                    let card = self.state.objects.get(*id);
                    HumanOpeningCardV1 {
                        index: index as u32,
                        card_id: card.card_def,
                        name: card.name.clone(),
                    }
                })
                .collect(),
            can_mulligan: self.phase == HumanOpeningPhaseV1::Mulligan && self.mulligans_taken < 7,
            can_keep: self.phase == HumanOpeningPhaseV1::Mulligan,
            opponent_hand_count: self.state.players[self.human_seat.opponent().index()]
                .hand
                .len(),
            opponent_has_kept: true,
            model_mulligan_policy: MODEL_MULLIGAN_POLICY_V1,
        }
    }

    /// Coordinator-only projection of the automatic other-seat keep. It is
    /// captured from this opening's actual hand, before the explicit seat
    /// keeps. It must never be passed to the explicit seat's policy.
    pub(crate) fn automatic_keep_seven_view_v1(&self) -> Result<HumanOpeningViewV1, String> {
        if self.phase != HumanOpeningPhaseV1::Mulligan || self.mulligans_taken != 0 {
            return Err("automatic keep capture requires the untouched keep-seven opening".into());
        }
        let actor = self.human_seat.opponent();
        let mut view = self.view();
        view.human_seat = actor.into();
        view.hand = self.state.players[actor.index()]
            .hand
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let card = self.state.objects.get(*id);
                HumanOpeningCardV1 {
                    index: index as u32,
                    card_id: card.card_def,
                    name: card.name.clone(),
                }
            })
            .collect();
        view.opponent_hand_count = self.state.players[self.human_seat.index()].hand.len();
        view.opponent_has_kept = false;
        Ok(view)
    }

    pub fn mulligan(&mut self) -> Result<(), String> {
        self.mulligan_checked()
            .map_err(HumanOpeningErrorV1::into_message)
    }

    pub(crate) fn mulligan_checked(&mut self) -> Result<(), HumanOpeningErrorV1> {
        crossed_native_v1(&self.state).map_err(HumanOpeningErrorV1::Engine)?;
        if self.phase != HumanOpeningPhaseV1::Mulligan || self.mulligans_taken >= 7 {
            return Err(HumanOpeningErrorV1::InvalidChoice(
                "mulligan is not available",
            ));
        }
        let player = self.human_seat;
        self.update_opening_hand(7, "mulligan did not redraw seven cards", |candidate| {
            let hand = candidate.players[player.index()].hand.clone();
            if hand.len() != 7 {
                return Err("opening hand is not seven cards".into());
            }
            for object in hand {
                event::try_propose_and_commit(
                    candidate,
                    ProposedEvent::zone_change(object, Zone::Library),
                )?;
            }
            candidate
                .shuffle_library(player)
                .map_err(|error| format!("opening shuffle: {error:?}"))?;
            for _ in 0..7 {
                event::try_propose_and_commit(candidate, ProposedEvent::draw(player))?;
            }
            Ok(())
        })?;
        self.mulligans_taken += 1;
        if self.mulligans_taken == 7 {
            self.phase = HumanOpeningPhaseV1::Bottom;
        }
        Ok(())
    }

    pub fn keep(&mut self) -> Result<(), String> {
        self.keep_checked()
            .map_err(HumanOpeningErrorV1::into_message)
    }

    pub(crate) fn keep_checked(&mut self) -> Result<(), HumanOpeningErrorV1> {
        crossed_native_v1(&self.state).map_err(HumanOpeningErrorV1::Engine)?;
        if self.phase != HumanOpeningPhaseV1::Mulligan {
            return Err(HumanOpeningErrorV1::InvalidChoice("keep is not available"));
        }
        self.phase = if self.mulligans_taken == 0 {
            HumanOpeningPhaseV1::Ready
        } else {
            HumanOpeningPhaseV1::Bottom
        };
        Ok(())
    }

    /// Indexes address the unchanged seven-card kept hand. The supplied order
    /// becomes the final library tail from its top toward its very bottom.
    /// All selections validate before any mutation; duplicate physical cards
    /// are distinguished by hand index even when names/card ids match.
    pub fn bottom(&mut self, ordered_hand_indices: &[u32]) -> Result<(), String> {
        self.bottom_checked(ordered_hand_indices)
            .map_err(HumanOpeningErrorV1::into_message)
    }

    pub(crate) fn bottom_checked(
        &mut self,
        ordered_hand_indices: &[u32],
    ) -> Result<(), HumanOpeningErrorV1> {
        crossed_native_v1(&self.state).map_err(HumanOpeningErrorV1::Engine)?;
        if self.phase != HumanOpeningPhaseV1::Bottom {
            return Err(HumanOpeningErrorV1::InvalidChoice(
                "bottom selection is not available",
            ));
        }
        if ordered_hand_indices.len() != usize::from(self.mulligans_taken) {
            return Err(HumanOpeningErrorV1::InvalidChoice(
                "bottom exactly one card per mulligan",
            ));
        }
        let hand = &self.state.players[self.human_seat.index()].hand;
        let mut unique = BTreeSet::new();
        if ordered_hand_indices
            .iter()
            .any(|index| *index as usize >= hand.len() || !unique.insert(*index))
        {
            return Err(HumanOpeningErrorV1::InvalidChoice(
                "bottom indexes must be unique cards in the kept hand",
            ));
        }
        let selected: Vec<_> = ordered_hand_indices
            .iter()
            .map(|index| hand[*index as usize])
            .collect();
        self.update_opening_hand(
            7 - usize::from(self.mulligans_taken),
            "bottoming did not produce the kept hand size",
            |candidate| {
                for object in selected {
                    let mut proposal = ProposedEvent::zone_change(object, Zone::Library);
                    let ProposedEvent::ZoneChange(change) = &mut proposal else {
                        unreachable!()
                    };
                    change.library_placement = LibraryPlacement::Bottom;
                    change.library_insert_visibility = LibraryInsertVisibility::Owner;
                    event::try_propose_and_commit(candidate, proposal)?;
                }
                Ok(())
            },
        )?;
        self.phase = HumanOpeningPhaseV1::Ready;
        Ok(())
    }

    fn update_opening_hand(
        &mut self,
        expected_size: usize,
        size_error: &'static str,
        update: impl FnOnce(&mut GameState) -> Result<(), StopV1>,
    ) -> Result<(), HumanOpeningErrorV1> {
        let mut candidate = self.state.clone();
        match update(&mut candidate) {
            Ok(()) => {}
            Err(StopV1::Crossed(crossed)) => {
                carry_staged_work_v1(&mut self.state, &mut candidate);
                return Err(HumanOpeningErrorV1::Engine(crossed.into_native_v1()));
            }
            Err(StopV1::Refused(reason)) => return Err(HumanOpeningErrorV1::Engine(reason)),
        }
        validate_opening_state(&candidate, self.deck_format)
            .map_err(HumanOpeningErrorV1::Engine)?;
        if candidate.players[self.human_seat.index()].hand.len() != expected_size {
            return Err(HumanOpeningErrorV1::Engine(size_error.into()));
        }
        self.state = candidate;
        Ok(())
    }

    pub fn into_session(self) -> Result<FastActorSessionV1, String> {
        FastActorSessionV1::from_human_opening_v1(self)
    }

    /// Trusted summary extraction only. This does not advance opening or expose
    /// a state through the human transport. The episode id binds its provenance.
    pub(crate) fn summary_state_v2(&self) -> Result<(&GameState, u64), String> {
        validate_opening_state(&self.state, self.deck_format)?;
        Ok((&self.state, self.episode_id))
    }

    pub(crate) fn into_ready_parts(mut self) -> Result<ReadyHumanOpeningPartsV1, String> {
        if self.phase != HumanOpeningPhaseV1::Ready {
            return Err("complete London opening before gameplay".into());
        }
        validate_opening_state(&self.state, self.deck_format)?;
        // The engine starts at Untap but its first advance enters Upkeep,
        // bypassing Untap's normal turn-counter reset. Opening hands and London
        // redraws are not draws during turn one. Clear the setup event batch at
        // the same boundary: trigger collection reconstructs draw counts by
        // subtracting pending Draw events from these counters.
        for player in &mut self.state.players {
            player.draws_this_turn = 0;
        }
        self.state.engine.event_log.clear();
        Ok(ReadyHumanOpeningPartsV1 {
            state: self.state,
            episode_id: self.episode_id,
            max_physical_decisions: self.max_physical_decisions,
            max_policy_steps: self.max_policy_steps,
            deck_ids: self.deck_ids,
            deck_hashes: self.deck_hashes,
            deck_format: self.deck_format,
            cube: self.cube,
            max_stack_objects: self.max_stack_objects,
        })
    }
}

fn validate_opening_state(
    state: &GameState,
    deck_format: Option<DeckFormatV1>,
) -> Result<(), String> {
    crossed_native_v1(state)?;
    let mainboard_size = match deck_format {
        None => 60,
        Some(DeckFormatV1::Limited40V1) => 40,
    };
    if state.turn != 1
        || state.step != Step::Untap
        || state.active_player != state.starting_player
        || state.priority_player != state.starting_player
        || !state.stack.is_empty()
        || !state.exile.is_empty()
        || !state.command.is_empty()
        || state.objects.len() != mainboard_size * 2
    {
        return Err("opening state advanced or card conservation changed".into());
    }
    let mut all = BTreeSet::new();
    for seat in [PlayerId::P0, PlayerId::P1] {
        let player = &state.players[seat.index()];
        if player.hand.len() + player.library.len() != mainboard_size
            || !player.battlefield.is_empty()
            || !player.graveyard.is_empty()
        {
            return Err("opening zone conservation differs".into());
        }
        for (zone, cards) in [(Zone::Hand, &player.hand), (Zone::Library, &player.library)] {
            for id in cards {
                let card = state.objects.get(*id);
                if !all.insert(*id) || card.owner != seat || card.zone != zone {
                    return Err("opening card binding differs".into());
                }
            }
        }
    }
    if all.len() != mainboard_size * 2 {
        return Err("opening physical card count differs".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_def::card_id_by_name;

    fn opening(human: PlayerId, starting: PlayerId, seed: u64) -> HumanOpeningV1 {
        let mountain = card_id_by_name("Mountain").unwrap();
        let island = card_id_by_name("Island").unwrap();
        HumanOpeningV1::new(
            1,
            seed,
            256,
            8192,
            ["Human".into(), "Model".into()],
            [vec![mountain; 60], vec![island; 60]],
            starting,
            human,
        )
        .unwrap()
    }

    #[test]
    fn human_opening_ready_handoff_removes_only_pregame_draw_bookkeeping() {
        for human in [PlayerId::P0, PlayerId::P1] {
            for count in [0u8, 2, 7] {
                let mut opening = opening(human, human.opponent(), 92);
                for _ in 0..count {
                    opening.mulligan().unwrap();
                }
                if count < 7 {
                    opening.keep().unwrap();
                }
                if count > 0 {
                    opening
                        .bottom(&(0..u32::from(count)).collect::<Vec<_>>())
                        .unwrap();
                }
                assert_eq!(
                    opening.state.players[human.index()].draws_this_turn,
                    7 * (u32::from(count) + 1)
                );
                assert_eq!(
                    opening.state.players[human.opponent().index()].draws_this_turn,
                    7
                );
                assert!(!opening.state.engine.event_log.is_empty());
                let mut expected = opening.state.clone();
                expected.players[0].draws_this_turn = 0;
                expected.players[1].draws_this_turn = 0;
                expected.engine.event_log.clear();
                let parts = opening.into_ready_parts().unwrap();
                assert_eq!(
                    serde_json::to_vec(&parts.state).unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
                assert!(parts.state.engine.event_log.is_empty());
            }
        }
    }

    #[test]
    fn human_opening_london_counts_and_forced_zero_keep() {
        let mut opening = opening(PlayerId::P0, PlayerId::P0, 91);
        for count in 1..=7 {
            opening.mulligan().unwrap();
            assert_eq!(opening.view().hand.len(), 7);
            assert_eq!(opening.view().mulligans_taken, count);
            validate_opening_state(&opening.state, None).unwrap();
        }
        assert_eq!(opening.view().phase, HumanOpeningPhaseV1::Bottom);
        assert!(opening.mulligan().is_err());
        assert!(opening.keep().is_err());
        opening.bottom(&[6, 5, 4, 3, 2, 1, 0]).unwrap();
        assert!(opening.view().hand.is_empty());
        assert_eq!(opening.view().phase, HumanOpeningPhaseV1::Ready);
        assert_eq!(opening.state.players[0].library.len(), 60);
        assert!(opening.into_session().is_ok());
    }

    #[test]
    fn opening_choices_distinguish_bad_requests_from_engine_failures() {
        let mut mulligan = opening(PlayerId::P0, PlayerId::P0, 23);
        assert!(matches!(
            mulligan.bottom_checked(&[]),
            Err(HumanOpeningErrorV1::InvalidChoice(_))
        ));
        mulligan.state.players[0].hand.pop().unwrap();
        assert!(matches!(
            mulligan.mulligan_checked(),
            Err(HumanOpeningErrorV1::Engine(_))
        ));

        let mut bottom = opening(PlayerId::P0, PlayerId::P0, 23);
        bottom.mulligan_checked().unwrap();
        bottom.keep_checked().unwrap();
        assert!(matches!(
            bottom.bottom_checked(&[7]),
            Err(HumanOpeningErrorV1::InvalidChoice(_))
        ));
        bottom.state.players[0].library.pop().unwrap();
        assert!(matches!(
            bottom.bottom_checked(&[0]),
            Err(HumanOpeningErrorV1::Engine(_))
        ));
    }

    #[test]
    fn human_opening_bottom_order_is_private_and_errors_do_not_mutate() {
        let mut opening = opening(PlayerId::P0, PlayerId::P1, 92);
        opening.mulligan().unwrap();
        opening.mulligan().unwrap();
        opening.keep().unwrap();
        let hand = opening.state.players[0].hand.clone();
        let before = serde_json::to_vec(&opening.state).unwrap();
        for bad in [&[1, 1][..], &[7, 0][..], &[0][..]] {
            assert!(opening.bottom(bad).is_err());
            assert_eq!(serde_json::to_vec(&opening.state).unwrap(), before);
        }
        opening.bottom(&[5, 2]).unwrap();
        let library = &opening.state.players[0].library;
        assert_eq!(&library[library.len() - 2..], &[hand[5], hand[2]]);
        assert_eq!(opening.state.players[0].hand.len(), 5);
        assert_eq!(
            opening
                .state
                .known_library_cards(PlayerId::P0, PlayerId::P0)
                .len(),
            2
        );
        assert!(opening
            .state
            .known_library_cards(PlayerId::P1, PlayerId::P0)
            .is_empty());
        validate_opening_state(&opening.state, None).unwrap();
    }

    #[test]
    fn human_opening_seed_replay_keeps_other_seat_private_and_unchanged() {
        for human in [PlayerId::P0, PlayerId::P1] {
            let mut a = opening(human, PlayerId::P1, 93);
            let mut b = opening(human, PlayerId::P1, 93);
            let other = human.opponent().index();
            let other_hand = a.state.players[other].hand.clone();
            let other_library = a.state.players[other].library.clone();
            for _ in 0..3 {
                a.mulligan().unwrap();
                b.mulligan().unwrap();
            }
            a.keep().unwrap();
            b.keep().unwrap();
            a.bottom(&[4, 1, 6]).unwrap();
            b.bottom(&[4, 1, 6]).unwrap();
            assert_eq!(
                serde_json::to_vec(&a.state).unwrap(),
                serde_json::to_vec(&b.state).unwrap()
            );
            assert_eq!(a.state.players[other].hand, other_hand);
            assert_eq!(a.state.players[other].library, other_library);
            let owner = if human == PlayerId::P0 {
                crate::environment_randomization_v2::PhysicalOwnerV2::P0
            } else {
                crate::environment_randomization_v2::PhysicalOwnerV2::P1
            };
            let other_owner = if human == PlayerId::P0 {
                crate::environment_randomization_v2::PhysicalOwnerV2::P1
            } else {
                crate::environment_randomization_v2::PhysicalOwnerV2::P0
            };
            let randomness = a.state.environment_randomization_v2().unwrap();
            assert_eq!(randomness.next_live_shuffle_ordinal(owner), 3);
            assert_eq!(randomness.next_live_shuffle_ordinal(other_owner), 0);
            let visible = serde_json::to_value(a.view()).unwrap();
            assert_eq!(visible["opponent_hand_count"], 7);
            assert!(visible.get("seed").is_none() && visible.get("library").is_none());
            let own_name = if human == PlayerId::P0 {
                "Mountain"
            } else {
                "Island"
            };
            assert!(a.view().hand.iter().all(|card| card.name == own_name));
        }
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
#[path = "human_opening_bound_tests.rs"]
mod opening_bound_tests;
