//! A Miracle card as the first card of an opening hand tells both openings
//! apart. The census plays schema 7 like the trainer: no opening card counts
//! as drawn in turn one, so nothing is offered. Client matches and pilots stay
//! at schema 5, which offers the card in the first upkeep. Every game here
//! stops after its third accepted action.

use super::*;
use crate::cube_seat_v1::AttemptSpec;
use crate::limited_session_v1::LimitedReplyV1;
use crate::rl::{
    make_legal_action_v5, shuffled, ActionSemanticV1 as Action,
    PlayerSeatV1::{self, P0, P1},
    StackItemKindV2,
    ZoneIndependentStepV1::Upkeep,
};
use crate::rl_session::RlSessionDecisionV1;

const FANATIC: &str = "Metamorphosis Fanatic";
const EPISODE: usize = 1;
const CAPS: GameCaps = GameCaps {
    max_decisions: 3,
    ..crate::cube_b_census_v1::A2_CAPS
};

fn fixture(owner: usize) -> [Deck; 2] {
    let fanatic = card_id_by_name(FANATIC).unwrap();
    let mut black = Deck::default();
    black.push(fanatic, 1);
    black.push(card_id_by_name("Swamp").unwrap(), DECK_CARDS - 1);
    black.entries.sort_unstable_by_key(|row| row.id);
    black.validate(&[fanatic]).unwrap();
    let mut blue = Deck::default();
    blue.push(card_id_by_name("Island").unwrap(), DECK_CARDS);
    blue.validate(&[]).unwrap();
    let mut decks = [black, blue];
    decks.swap(0, owner);
    decks
}

// Select by the two setup shuffles and three uniform words alone. Never retry a game.
fn fixture_seed(decks: &[Deck; 2], owner: usize, slot: usize, third: usize) -> u64 {
    let ids = decks.each_ref().map(Deck::card_ids);
    let fanatic = card_id_by_name(FANATIC).unwrap();
    let base = u64::from_be_bytes(*b"London\0\0");
    let width = if slot == 0 { 2 } else { 1 };
    (base..base + 8192)
        .find(|&seed| {
            let mut picks = SplitMix64::seed(derive_seed(seed, SeedStream::GameActions, 0));
            if [2, 2, width].map(|n| uniform_index(&mut picks, n)) != [0, 0, third] {
                return false;
            }
            let mut rng = SplitMix64::seed(derive_seed(seed, SeedStream::GameEnv, 0));
            let libraries = ids.each_ref().map(|deck| shuffled(deck, &mut rng));
            libraries[owner][slot] == fanatic
        })
        .expect("no fixture seed for the requested opening slot and choices")
}

fn menu<const N: usize>(d: &RlSessionDecisionV1, actor: PlayerSeatV1, actions: [Action; N]) {
    assert_eq!(d.acting_player, actor);
    assert_eq!(d.observation.acting_player, actor);
    assert_eq!(d.legal_actions.len(), N, "step {}", d.step);
    for (index, action) in actions.into_iter().enumerate() {
        let row = make_legal_action_v5(index as u32, action, None).unwrap();
        assert_eq!(d.legal_actions[index], row, "step {}", d.step);
    }
}

/// Plays the three actions on the driver's own server for `setup`, and
/// returns the source card of the third one. Only schema 5 offers the card.
fn raw_prefix(setup: &GameSetup<'_>, owner: usize, slot: usize, third: usize) -> Option<u16> {
    let schema = setup.schema;
    let handoff = schema == LIMITED_LONDON_HANDOFF_SCHEMA_V1;
    let mut server = uniform_server(setup, true);
    let mut receive = |wire: &str, id: &str, step: u64| {
        let reply: LimitedReplyV1 = serde_json::from_str(&server.handle_line(wire)).unwrap();
        let d = match reply.body {
            LimitedReplyBodyV1::Decision { decision } => decision,
            other => panic!("env {} at {id} returned {other:?}", setup.env_seed),
        };
        assert_eq!(reply.schema_version, schema);
        assert_eq!(reply.request_id.as_deref(), Some(id));
        assert_eq!(reply.mulligan_rules.as_deref(), Some("london_v1"));
        assert_eq!(reply.observation_rules.as_deref(), Some("public_shroud_v1"));
        assert_eq!(reply.priority_mode.as_deref(), Some("engine_windows_v1"));
        let rows = handoff.then_some("canonical_v1");
        assert_eq!(reply.effect_rows.as_deref(), rows);
        let receipt = if step == 0 {
            CubeDealtResetV2::ConfirmedByNameV2
        } else {
            CubeDealtResetV2::Unconfirmed
        };
        assert_eq!(server.cube_dealt_reset_v2(), receipt);
        assert_eq!(d.episode_id, setup.episode);
        assert_eq!((d.step, d.physical_decision_id), (step, step));
        assert_eq!((d.substep_index, d.substep_count), (0, 1));
        assert_eq!(d.observation.step_index, step);
        assert_eq!(d.observation.physical_decision_id, step);
        let view = &d.observation.projection.surface;
        assert_eq!((view.turn, view.active_player), (1, P0));
        let draws = if handoff && step >= 2 { 0 } else { 7 };
        let counts = view.player_status.each_ref().map(|p| p.draws_this_turn);
        assert_eq!(counts, [draws; 2]);
        d
    };
    let d0 = receive(&reset_request(setup, &CAPS), "reset", 0);
    let mut rng = SplitMix64::seed(setup.action_seed);
    let mut choose = |d: &RlSessionDecisionV1, expected: usize| {
        let index = uniform_index(&mut rng, d.legal_actions.len());
        assert_eq!(index, expected, "step {}", d.step);
        let row = &d.legal_actions[index];
        let id = format!("step-{}", d.step + 1);
        let request = json!({
            "schema_version": schema, "request_type": "step", "request_id": id,
            "episode_id": d.episode_id, "expected_step": d.step,
            "selected_index": row.selected_index, "selected_action_id": row.stable_id
        });
        receive(&request.to_string(), &id, d.step + 1)
    };
    let london = |actor| {
        [false, true].map(|mulligan| Action::ChooseLondonMulligan {
            actor,
            mulligan_count: 0,
            mulligan,
        })
    };
    menu(&d0, P0, london(P0));
    let d1 = choose(&d0, 0);
    menu(&d1, P1, london(P1));
    let actor = [P0, P1][owner];
    let hand = &[&d0, &d1][owner].observation.own_hand;
    assert_eq!(hand.len(), 7);
    let source = &hand[slot].stable;
    assert_eq!(source.card_db_id, card_id_by_name(FANATIC).unwrap());
    assert_eq!((source.owner, source.zone), (actor, Zone::Hand));

    let d2 = choose(&d1, 0);
    let view = &d2.observation.projection.surface;
    assert_eq!(view.phase, Upkeep);
    assert!(view.stack.is_empty());
    let offer = slot == 0 && !handoff;
    if offer {
        let options = [0, 1].map(|option_index| Action::ChooseEffectOption {
            actor,
            source: source.clone(),
            option_index,
            option_count: 2,
        });
        menu(&d2, actor, options);
    } else {
        menu(&d2, P0, [Action::Pass { actor: P0 }]);
    }
    let d3 = choose(&d2, third);
    let next = if offer { P0 } else { P1 };
    menu(&d3, next, [Action::Pass { actor: next }]);
    let view = &d3.observation.projection.surface;
    assert_eq!(view.phase, Upkeep);
    if offer && third == 1 {
        assert_eq!(view.stack.len(), 1);
        let trigger = &view.stack[0];
        assert_eq!(trigger.stack_item_kind, StackItemKindV2::TriggeredAbility);
        assert_eq!(trigger.controller, actor);
        assert_eq!(&trigger.source, source);
    } else {
        assert!(view.stack.is_empty());
    }
    let chosen = action_source(&d2.legal_actions[third].semantic);
    assert_eq!(chosen, offer.then_some(source.card_db_id));
    chosen
}

/// Client matches and pilots, by both transports: the offer of schema 5.
fn check_other_drives(setup: &GameSetup<'_>, owner: usize, slot: usize, third: usize) {
    let source = raw_prefix(setup, owner, slot, third);
    assert_eq!(source.is_some(), slot == 0);
    let spec = AttemptSpec {
        decks: setup.decks,
        seats: setup.seats,
        episode: setup.episode,
        env_seed: setup.env_seed,
        action_seed: setup.action_seed,
    };
    for typed in [false, true] {
        let (outcome, receipt) = drive_by_name_attempt_v2(&spec, &CAPS, typed, false);
        assert_eq!(receipt, CubeDealtResetV2::ConfirmedByNameV2);
        assert_eq!(outcome.end, GameEnd::DecisionCap, "typed {typed}");
        assert_eq!(outcome.decisions, 3);
        assert_eq!(outcome.first_player_seat, Some(0));
        let last = if slot == 0 { owner } else { 0 };
        assert_eq!(outcome.last_acting_seat, Some(last));
        assert_eq!(outcome.last_action_source, source);
    }
}

fn check_owner(owner: usize) {
    assert_eq!(SESSION_SCHEMA_VERSION, 5);
    assert_eq!(LIMITED_LONDON_HANDOFF_SCHEMA_V1, 7);
    let decks = fixture(owner);
    for (slot, third) in [(0, 0), (0, 1), (1, 0)] {
        let seed = fixture_seed(&decks, owner, slot, third);
        let mut setup = GameSetup {
            decks: decks.each_ref(),
            seats: [0, 1],
            episode: EPISODE as u64,
            env_seed: derive_seed(seed, SeedStream::GameEnv, 0),
            action_seed: derive_seed(seed, SeedStream::GameActions, 0),
            schema: SESSION_SCHEMA_VERSION,
        };
        check_other_drives(&setup, owner, slot, third);

        // The same deal and picks in the census: the starter just passes.
        setup.schema = LIMITED_LONDON_HANDOFF_SCHEMA_V1;
        assert_eq!(raw_prefix(&setup, owner, slot, 0), None);
        let (record, tally, receipt) =
            play_strict_dealt_game_tallied_v2(setup.decks, seed, EPISODE, &CAPS);
        assert_eq!(record.end, GameEnd::DecisionCap, "seed {seed}");
        assert_eq!(receipt, CubeDealtResetV2::ConfirmedByNameV2);
        assert_eq!(record.game, EPISODE);
        assert_eq!(record.env_seed, setup.env_seed);
        assert_eq!(record.seats, setup.seats);
        assert_eq!(record.decisions, 3);
        assert_eq!(game_decision_counter().load(Ordering::Relaxed), 3);
        assert_eq!(tally.first_player_seat, Some(0));
        assert_eq!(tally.last_step, Some(3));
        assert_eq!(tally.last_physical_decision_id, Some(3));
        assert_eq!((tally.policy_steps, tally.physical_decisions), (None, None));
        assert_eq!(tally.last_acting_seat, Some(0));
        assert_eq!(tally.last_action_source, None);
        assert_eq!(tally.recent_action_source(), None);
        assert_eq!(tally.max_stack, 0);
    }
}

#[test]
fn issue1342_dealt_london_miracle_p0_owner() {
    check_owner(0);
}

#[test]
fn issue1342_dealt_london_miracle_p1_owner() {
    check_owner(1);
}
