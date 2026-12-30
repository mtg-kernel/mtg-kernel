//! A common player-visible position, not a cross-engine reset or a full-game replay.

use crate::ids::PlayerId;
use crate::mana::ManaColor;
use crate::policy_observation_v6::{tests::put, ObservationV6};
use crate::rl::{
    card_name, ActionSemanticV1 as Action, CardStableRefV1, PlayerSeatV1 as Seat,
    ZoneIndependentStepV1,
};
use crate::rl_session::{FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1 as Session};
use crate::runtime_decks::RUNTIME_DECKS;
use crate::state::{GameState, Step, Zone};
use serde::Deserialize;

#[derive(Deserialize)]
struct Witness {
    positions: [Position; 3],
    forced_before_main: [[String; 2]; 4],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    hand: Vec<String>,
    board: Vec<(String, bool, bool)>,
    life: [i32; 2],
    mana: [[u8; 6]; 2],
    hand_counts: [usize; 2],
    libraries: [usize; 2],
    land_plays: u8,
    menu: Vec<String>,
    selected: String,
}

fn witness() -> Witness {
    serde_json::from_str(include_str!(
        "../../../data/paper_v1/gorge_burn_prefix_v1.json"
    ))
    .unwrap()
}

fn session(hand: &[String], alternate: bool) -> Session {
    let burn = RUNTIME_DECKS.iter().find(|d| d.id == "Burn").unwrap();
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &[],
        &[],
        card_name,
        60_001,
        PlayerId::P0,
    );
    let mut cards: Vec<_> = burn.card_ids.iter().copied().map(card_name).collect();
    assert_eq!(cards.len(), 60);
    // Two private fillings consistent with the public counts. There is no
    // opponent hand or library order in the witness.
    let mut opponent = cards.clone();
    for card in hand {
        cards.remove(cards.iter().position(|c| c == card).unwrap());
        put(&mut state, PlayerId::P0, card, Zone::Hand);
    }
    if alternate {
        opponent.reverse();
        cards.reverse();
    }
    for name in cards {
        put(&mut state, PlayerId::P0, &name, Zone::Library);
    }
    for (i, name) in opponent.iter().enumerate() {
        let zone = if i < 6 { Zone::Hand } else { Zone::Library };
        put(&mut state, PlayerId::P1, name, zone);
    }
    Session::from_v3_fixture_state(state)
}

fn current(s: &Session) -> (FastActorDecisionV1, ObservationV6, Vec<Action>) {
    let FastActorResponseV1::Decision(d) = s.current_response() else {
        panic!("expected a decision");
    };
    let (view, menu) = s.actor_visible_decision_v4(d).unwrap();
    (d, view, menu)
}

fn compare_view(view: &ObservationV6, expected: &Position) {
    let p = &view.projection.surface;
    assert_eq!(
        (view.acting_player, p.active_player, p.priority_player),
        (Seat::P0, Seat::P0, Seat::P0)
    );
    assert_eq!((p.turn, p.phase), (1, ZoneIndependentStepV1::Main1));
    assert_eq!(p.life_totals, expected.life);
    assert_eq!(p.hand_counts, expected.hand_counts);
    assert_eq!(p.library_counts, expected.libraries);
    assert_eq!(p.mana_pools, expected.mana);
    assert_eq!(
        p.player_status[0].lands_played_this_turn,
        expected.land_plays
    );
    assert_eq!(p.player_status[1].lands_played_this_turn, 0);
    assert!(view.known_library_cards.iter().all(Vec::is_empty));
    assert!(view.known_hand_cards.iter().all(Vec::is_empty));
    assert!(p.battlefield[1].is_empty() && p.graveyards.iter().all(Vec::is_empty));
    assert!(
        p.exile.is_empty() && p.stack.is_empty() && p.engine_context.pending_triggers.is_empty()
    );
    let hand: Vec<_> = view
        .own_hand
        .iter()
        .map(|c| card_name(c.stable.card_db_id))
        .collect();
    let board: Vec<_> = p.battlefield[0]
        .iter()
        .map(|c| (card_name(c.stable.card_db_id), c.tapped, c.summoning_sick))
        .collect();
    assert_eq!(hand, expected.hand);
    assert_eq!(board, expected.board);
}

// Keep each occurrence distinct. Raw menu order and object numbers are local.
fn describe(view: &ObservationV6, action: &Action) -> String {
    let hand = |r: &CardStableRefV1| view.own_hand.iter().position(|c| &c.stable == r).unwrap();
    match action {
        Action::Pass { actor: Seat::P0 } => "pass".into(),
        Action::PlayLand {
            actor: Seat::P0,
            source,
        } => format!("play_hand_{}", hand(source)),
        Action::CastSpell {
            actor: Seat::P0,
            source,
        } => format!("cast_hand_{}", hand(source)),
        Action::ActivateManaAbility {
            actor: Seat::P0,
            source,
            mana_choice: Some(ManaColor::R),
            cost_target: None,
        } => {
            let index = view.projection.surface.battlefield[0]
                .iter()
                .position(|c| &c.stable == source)
                .unwrap();
            format!("tap_board_{index}")
        }
        other => panic!("unmapped action {other:?}"),
    }
}

fn play(s: &mut Session, label: &str) {
    let (d, view, actions) = current(s);
    let row = actions
        .iter()
        .position(|a| describe(&view, a) == label)
        .unwrap();
    s.step(d.episode_id, d.step, row as u32).unwrap();
}

fn follow(s: &mut Session, w: &Witness) -> Vec<(ObservationV6, Vec<Action>)> {
    let mut result = Vec::new();
    for (i, expected) in w.positions.iter().enumerate() {
        let (d, view, actions) = current(s);
        assert_eq!(d.step, i as u64);
        compare_view(&view, expected);
        let mut got: Vec<_> = actions.iter().map(|a| describe(&view, a)).collect();
        let mut want = expected.menu.clone();
        if i == 1 {
            // Before the tap, only Kernel offers a direct cast using its payer.
            assert_eq!(expected.hand[2], "Faithless Looting");
            assert!(!want.iter().any(|a| a == "cast_hand_2"));
            want.push("cast_hand_2".into());
        }
        got.sort();
        want.sort();
        assert_eq!(got, want, "gorge step {}", 10 + i);
        result.push((view, actions));
        if i < 2 {
            play(s, &expected.selected);
        }
    }
    assert_eq!(w.positions[2].selected, "pass");
    result
}

#[test]
fn gorge_burn_prefix_replays_by_occurrence_in_two_hidden_worlds() {
    let w = witness();
    let mut s = session(&w.positions[0].hand, false);
    let mut other = session(&w.positions[0].hand, true);
    assert_ne!(s.diagnostic_state_hash(), other.diagnostic_state_hash());
    // Starting at Untap, our first policy step is Main1. The separately
    // recorded gorge prefix includes both seats at upkeep and draw.
    assert_eq!(
        w.forced_before_main,
        [
            ["upkeep", "p0"],
            ["upkeep", "p1"],
            ["draw", "p0"],
            ["draw", "p1"]
        ]
    );
    let saved = s.snapshot_v1();
    let first = follow(&mut s, &w);
    let at_tap = s.diagnostic_state_hash();
    assert_eq!(first, follow(&mut other, &w));
    s.restore_v1(&saved);
    assert_eq!(first, follow(&mut s, &w));
    assert_eq!(at_tap, s.diagnostic_state_hash());
}

#[test]
fn gorge_burn_direct_cast_and_explicit_tap_spend_the_same_red_in_main() {
    let w = witness();
    let mut s = session(&w.positions[0].hand, false);
    play(&mut s, &w.positions[0].selected);
    let prior = s.snapshot_v1();
    for tap in [false, true] {
        s.restore_v1(&prior);
        if tap {
            play(&mut s, &w.positions[1].selected);
        }
        // An alternative Kernel continuation. Gorge's recorded answer was Pass.
        play(&mut s, "cast_hand_2");
        assert!(matches!(
            s.current_response(),
            FastActorResponseV1::Decision(_)
        ));
        let state = s.game_state();
        assert_eq!(
            state.step,
            Step::Main1,
            "mana could have emptied across a step"
        );
        let p = &state.players[0];
        assert_eq!(p.mana_pool, [0; 6]);
        assert_eq!(p.battlefield.len(), 1);
        assert!(state.objects.get(p.battlefield[0]).tapped);
        assert!(
            p.graveyard
                .iter()
                .any(|&id| state.objects.get(id).name == "Faithless Looting")
                || state
                    .stack
                    .iter()
                    .any(|item| state.objects.get(item.source).name == "Faithless Looting")
        );
    }
}
