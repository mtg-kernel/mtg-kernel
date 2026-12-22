//! Dress Down and face-down permanents. Any difference between two hidden
//! cards would tell the opponent something about them (#1506).
use super::painter_order::main_phase;
use super::*;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use ManaColor::{R, U};

/// `player`'s Abhorrent Oculus manifests the card `name` from their library.
/// Stops in the opponent's first main phase.
fn manifested(player: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut state = main_phase(player);
    // `opponent_sees` can show shroud only under this contract.
    state.public_shroud_v1 = true;
    entered(&mut state, player, "Abhorrent Oculus");
    let hidden = put(&mut state, player, name, Zone::Library);
    run_until(
        &mut state,
        |s| s.active_player == player.opponent() && s.step == Step::Main1,
        |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(hidden)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(hidden)))
            }
            _ => None,
        },
    );
    assert!(state.objects.get(hidden).v4.face_down_v1.is_some());
    (state, hidden)
}

/// `player`'s first main phase with a face-down permanent, once for each of
/// the two cards it may hide. The two games have the same object ids.
fn face_down_games(player: PlayerId, names: [&str; 2]) -> ([GameState; 2], ObjectId) {
    let [(first, hidden), (second, other)] = names.map(|name| {
        let (mut state, hidden) = manifested(player, name);
        pass_until(&mut state, |s| {
            s.active_player == player && s.step == Step::Main1
        });
        assert_eq!(state.objects.get(hidden).card_def, id(name));
        (state, hidden)
    });
    assert_eq!(hidden, other);
    ([first, second], hidden)
}

/// The active player casts Dress Down.
fn dress_down(state: &mut GameState) -> ObjectId {
    let player = state.active_player;
    let dress = put(state, player, "Dress Down", Zone::Hand);
    pool(state, player, &[U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    dress
}

/// The active player's Liquimetal Coating and Oko make `dress` an Elk, which
/// has no abilities.
fn make_elk(state: &mut GameState, dress: ObjectId) {
    let player = state.active_player;
    let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
    activate(state, coating, 0, &[Target::Object(dress)]);
    settled(state);
    let oko = entered(state, player, "Oko, Thief of Crowns");
    activate(state, oko, 1, &[Target::Object(dress)]);
    settled(state);
    assert!(has_type(state, dress, CardType::Creature));
    assert!(!has_type(state, dress, CardType::Enchantment));
}

/// What the player who isn't active sees: the game, their choices with
/// priority and the targets of their Lightning Bolt.
fn opponent_sees(state: &GameState) -> (serde_json::Value, [Decision; 2]) {
    let viewer = state.active_player.opponent();
    let surface = PolicySurfaceV5::new();
    let view = mtg_kernel::rl::observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
    let mut game = state.clone();
    let bolt = put(&mut game, viewer, "Lightning Bolt", Zone::Hand);
    pool(&mut game, viewer, &[R], 0);
    act(&mut game, Action::Pass);
    let choices = next(&mut game);
    act(&mut game, Action::CastSpell(bolt));
    let targets = next(&mut game);
    (serde_json::to_value(&view).unwrap(), [choices, targets])
}

/// The opponent sees the same in both games, live and after a reload.
fn check_same_view(games: &[GameState; 2], what: &str) {
    let seen = opponent_sees(&games[0]);
    for game in [&games[1], &restored(&games[0]), &restored(&games[1])] {
        assert_eq!(opponent_sees(game), seen, "{what}");
    }
}

/// Dress Down applies to every face-up land that is a creature. It must not
/// treat a face-down Forest differently from a face-down Brainstorm: whether
/// Lightning Bolt can target it depends on the shroud of Lightning Greaves. The
/// same goes for a Dress Down that is Oko's Elk, which leaves face-up lands alone.
#[test]
fn issue1540_dress_down_does_not_tell_a_face_down_land_from_another_card() {
    for player in [P0, P1] {
        for (greaves_first, elk) in [(true, false), (false, false), (true, true), (false, true)] {
            let what = format!("Lightning Greaves first: {greaves_first}, an Elk: {elk}");
            let dress_down = |state: &mut GameState| {
                let dress = dress_down(state);
                if elk {
                    make_elk(state, dress);
                }
            };
            let (mut games, hidden) = face_down_games(player, ["Forest", "Brainstorm"]);
            check_same_view(&games, "face down");
            for state in &mut games {
                if !greaves_first {
                    dress_down(state);
                }
                let greaves = put(state, player, "Lightning Greaves", Zone::Battlefield);
                activate(state, greaves, 0, &[Target::Object(hidden)]);
                settled(state);
                assert_eq!(state.objects.get(hidden).attachments, [greaves]);
                if greaves_first {
                    dress_down(state);
                }
            }
            check_same_view(&games, &what);
        }
    }
}
