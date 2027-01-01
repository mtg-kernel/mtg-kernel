//! "Azure Fleet Admiral can't be blocked by creatures the monarch controls", while it
//! is face down or has lost its abilities (#1761).

use super::*;

const ADMIRAL: &str = "Azure Fleet Admiral";

/// `player`'s first main phase with an Admiral that can attack. The opponent has
/// Llanowar Elves.
struct Scene {
    state: GameState,
    player: PlayerId,
    admiral: ObjectId,
    elves: ObjectId,
}

impl Scene {
    /// Abhorrent Oculus manifested the Admiral in the opponent's upkeep if `face_down`.
    fn new(player: PlayerId, face_down: bool) -> Self {
        let opponent = player.opponent();
        let library = [id("Island"); 20];
        let mut state = GameState::new_from_libraries_with_starting_player_v1(
            &library,
            &library,
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x5331_4500_1761,
            player,
        );
        state.step = Step::Main1;
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let admiral = if face_down {
            for _ in 0..2 {
                put(&mut state, player, ADMIRAL, Zone::Library);
            }
            put(&mut state, player, "Abhorrent Oculus", Zone::Battlefield);
            pass_until(&mut state, |state| state.active_player == opponent);
            pass_until(&mut state, |state| {
                state.active_player == player && state.step == Step::Main1
            });
            state.players[player.index()]
                .battlefield
                .iter()
                .copied()
                .find(|&object| state.objects.get(object).v4.face_down_v1.is_some())
                .expect("a manifested card")
        } else {
            put(&mut state, player, ADMIRAL, Zone::Battlefield)
        };
        assert_eq!(state.objects.get(admiral).card_def, id(ADMIRAL));
        Self {
            state,
            player,
            admiral,
            elves,
        }
    }

    /// The Admiral attacks while `monarch` is the monarch. The Elves may block it, or the
    /// menu doesn't offer that and the game refuses it. The same after a load.
    fn check(&self, monarch: PlayerId, may_block: bool) {
        let mut state = self.state.clone();
        state.monarch = Some(monarch);
        pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
        assert_eq!(state.active_player, self.player);
        act(&mut state, Action::DeclareAttackers(vec![self.admiral]));
        pass_until(&mut state, |state| state.step == Step::DeclareBlockers);
        let blockers = if may_block { vec![self.elves] } else { vec![] };
        for mut state in [state.clone(), restored(&state)] {
            assert_eq!(
                next(&mut state),
                Decision::DeclareBlockers {
                    player: self.player.opponent(),
                    attackers: vec![self.admiral],
                    legal_blockers: vec![(self.admiral, blockers.clone())],
                }
            );
            let block = Action::DeclareBlockers(vec![(self.elves, self.admiral)]);
            assert_eq!(engine::step(&mut state, block).is_ok(), may_block);
        }
    }
}

/// A face-down permanent has only the characteristics that the effect lists (CR 708.2).
/// So the monarch can block it, and the menu doesn't tell which card it is. Once it is
/// face up, the monarch can't block it.
#[test]
fn issue1761_the_monarch_can_block_a_manifested_admiral_until_it_is_face_up() {
    for player in [P0, P1] {
        let mut scene = Scene::new(player, true);
        scene.check(player.opponent(), true);
        scene.check(player, true);

        pool(&mut scene.state, player, &[ManaColor::U], 3);
        act(
            &mut scene.state,
            Action::ActivateAbility(scene.admiral, 255),
        );
        settled(&mut scene.state);
        let admiral = scene.state.objects.get(scene.admiral);
        assert!(admiral.v4.face_down_v1.is_none());
        scene.check(player.opponent(), false);
        scene.check(player, true);
    }
}

/// Without its abilities the Admiral can be blocked (CR 613.1f). Once Dress Down is gone,
/// it has its ability again.
#[test]
fn issue1761_the_monarch_can_block_an_admiral_that_lost_its_abilities() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut scene = Scene::new(player, false);
        let dress = put(&mut scene.state, opponent, "Dress Down", Zone::Hand);
        pool(&mut scene.state, opponent, &[ManaColor::U], 1);
        pass_until(&mut scene.state, |state| state.priority_player == opponent);
        cast(&mut scene.state, dress, &[]);
        settled(&mut scene.state);
        assert_eq!(zone(&scene.state, dress), Zone::Battlefield);
        assert_eq!(scene.state.step, Step::Main1);
        scene.check(opponent, true);
        let gone = ProposedEvent::zone_change(dress, Zone::Graveyard);
        event::propose_and_commit(&mut scene.state, gone);
        scene.check(opponent, false);

        let mut scene = Scene::new(player, false);
        let oko = put(&mut scene.state, player, "Oko, Thief of Crowns", Zone::Hand);
        pool(&mut scene.state, player, &[ManaColor::U, ManaColor::G], 1);
        cast(&mut scene.state, oko, &[]);
        settled(&mut scene.state);
        scene.check(opponent, false);
        act(&mut scene.state, Action::ActivateAbility(oko, 1));
        choose_target(&mut scene.state, Target::Object(scene.admiral));
        settled(&mut scene.state);
        assert_eq!(power_toughness(&scene.state, scene.admiral), (3, 3));
        scene.check(opponent, true);
    }
}

/// With its ability the Admiral can be blocked only if the defending player isn't the
/// monarch, as before.
#[test]
fn issue1761_the_monarch_cant_block_a_face_up_admiral_with_its_abilities() {
    for player in [P0, P1] {
        let scene = Scene::new(player, false);
        scene.check(player.opponent(), false);
        scene.check(player, true);
    }
}
