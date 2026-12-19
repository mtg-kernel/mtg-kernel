//! #1342. Exercise the actual expanded trainer reset and the first policy
//! input the observer gets after either of two indistinguishable land plays.
use super::deck_format_tests::episode;
use super::{episode_session_v1, ExpandedDeckListV1, ExpandedEpisodeV1};
use crate::card_def::card_id_by_name;
use crate::ids::{ObjectId, PlayerId};
use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
use crate::rl::{ActionSemanticV1 as Action, TargetRefV1};
use crate::rl_session::{FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1};
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::state::{SplitMix64, Step, Zone};

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

fn deal(observer: PlayerId) -> ExpandedEpisodeV1 {
    let lists = [PlayerId::P0, PlayerId::P1].map(|seat| {
        let mut cards = if seat == observer {
            vec![id("Swamp"); 39]
        } else {
            let mut cards = vec![id("Plains"); 32];
            cards.extend([id("Island"); 7]);
            cards
        };
        cards.push(id(if seat == observer {
            "Thoughtseize"
        } else {
            "Lightning Bolt"
        }));
        cards.sort_unstable();
        ExpandedDeckListV1 {
            label: format!("islands-{}", seat.index()),
            mainboard: cards,
            sideboard: vec![],
        }
    });
    let island = id("Island");
    let bolt = id("Lightning Bolt");
    let spell = id("Thoughtseize");
    // Look only at the shuffle. Seat zero always starts. If the observer
    // is on the draw the other chair passes its first turn without playing.
    let seed = (0..50_000)
        .find(|&seed| {
            let mut rng = SplitMix64::seed(seed);
            let hands = lists
                .each_ref()
                .map(|list| crate::rl::shuffled(&list.mainboard, &mut rng));
            let other = &hands[observer.opponent().index()];
            hands[observer.index()][..7].contains(&spell)
                && other[..7].contains(&bolt)
                && other[..7].iter().filter(|&&card| card == island).count() == 1
                && other[7] == island
        })
        .expect("a deterministic opening for the fixture");
    let mut spec = episode(lists, true, Some(Limited40V1));
    spec.starting_player = 0;
    spec.seed = seed;
    spec.cube_flat_action_contract = true;
    spec.priority_windows = Some([EngineWindowsV1; 2]);
    spec.flat_v9 = true;
    spec.max_physical_decisions = 16_384;
    spec.max_policy_steps = 32_768;
    spec.max_stack_objects = Some(128);
    spec
}

fn decision(game: &FastActorSessionV1) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        panic!("expected an active fixture decision");
    };
    assert!(d.step < 180);
    d
}

fn choose(game: &mut FastActorSessionV1, select: impl Fn(&Action) -> bool) {
    let d = decision(game);
    let menu = game.diagnostic_current_action_semantics().unwrap();
    let index = menu
        .iter()
        .position(select)
        .unwrap_or_else(|| panic!("unexpected menu {menu:?}"));
    game.step(d.episode_id, d.step, index as u32).unwrap();
}

fn pass(game: &mut FastActorSessionV1) {
    choose(game, |row| matches!(row, Action::Pass { .. }));
}

fn pass_until_main(game: &mut FastActorSessionV1, active: PlayerId) {
    while game.game_state().active_player != active || game.game_state().step != Step::Main1 {
        pass(game);
    }
}

fn islands(game: &FastActorSessionV1, player: PlayerId) -> Vec<ObjectId> {
    let state = game.game_state();
    state.players[player.index()]
        .hand
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).name == "Island")
        .collect()
}

fn known(game: &FastActorSessionV1, observer: PlayerId) -> usize {
    let state = game.game_state();
    state
        .known_hand_cards(observer, observer.opponent())
        .iter()
        .filter(|entry| state.objects.get(entry.object).name == "Island")
        .count()
}

#[derive(PartialEq)]
struct View {
    tensor: NativeFlatDecisionTensorV2,
    bits: Vec<u32>,
    pairs: Vec<i64>,
}

fn view(game: &FastActorSessionV1) -> View {
    let (_, tensor, pairs) = crate::flat_policy_v6::tests::v9_tensors_v1(game).unwrap();
    let bits = [
        &tensor.state,
        &tensor.object_features,
        &tensor.edge_features,
        &tensor.action_features,
        &tensor.action_ref_features,
    ]
    .into_iter()
    .flatten()
    .map(|x| x.to_bits())
    .collect();
    View {
        tensor,
        bits,
        pairs,
    }
}

fn forks(spec: &ExpandedEpisodeV1, observer: PlayerId) -> [View; 2] {
    let other = observer.opponent();
    let enabled = spec.hand_knowledge_by_name_v2;
    let mut game = episode_session_v1(spec, &spec.configurations().unwrap()).unwrap();
    assert_eq!(game.game_state().hand_knowledge_by_name_v2, enabled);
    assert!(!game.game_state().hand_departures_by_name_v1);
    for _ in 0..2 {
        choose(&mut game, |row| {
            matches!(
                row,
                Action::ChooseLondonMulligan {
                    mulligan: false,
                    ..
                }
            )
        });
    }
    pass_until_main(&mut game, observer);
    assert_eq!(decision(&game).acting_player, observer.into());
    choose(
        &mut game,
        |row| matches!(row, Action::PlayLand { source, .. } if source.card_db_id == id("Swamp")),
    );
    choose(
        &mut game,
        |row| matches!(row, Action::CastSpell { source, .. } if source.card_db_id == id("Thoughtseize")),
    );
    choose(
        &mut game,
        |row| matches!(row, Action::ChooseTarget { target: TargetRefV1::Player { player }, .. } if *player == other.into()),
    );
    pass(&mut game);
    pass(&mut game);
    choose(
        &mut game,
        |row| matches!(row, Action::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. } if object.card_db_id == id("Lightning Bolt")),
    );
    assert_eq!(known(&game, observer), 1);
    let original = islands(&game, other);
    assert_eq!(original.len(), 1);
    pass_until_main(&mut game, other);
    let both = islands(&game, other);
    assert_eq!(both.len(), 2);
    assert_eq!(known(&game, observer), 1);
    let drawn = *both.iter().find(|&&object| object != original[0]).unwrap();
    let snapshot = game.snapshot_v1();
    let saved = serde_json::to_vec(game.game_state()).unwrap();
    [original[0], drawn].map(|land| {
        let mut play = |reload| {
            game.restore_v1(&snapshot);
            if reload {
                *game.kernel_search_state_mut_for_test_v1() =
                    serde_json::from_slice(&saved).unwrap();
            }
            assert_eq!(game.game_state().hand_knowledge_by_name_v2, enabled);
            choose(
                &mut game,
                |row| matches!(row, Action::PlayLand { source, .. } if source.arena_id == land.0),
            );
            assert_eq!(game.game_state().objects.get(land).zone, Zone::Battlefield);
            pass(&mut game);
            assert_eq!(decision(&game).acting_player, observer.into());
            assert_eq!(
                known(&game, observer),
                usize::from(!enabled && land == drawn)
            );
            view(&game)
        };
        let observed = play(false);
        assert!(observed == play(true));
        observed
    })
}

#[test]
fn issue1342_trainer_hides_which_island_was_played_for_either_seat() {
    for observer in [PlayerId::P0, PlayerId::P1] {
        let mut spec = deal(observer);
        for learner in [0, 1] {
            spec.learner_seat = learner;
            spec.hand_knowledge_by_name_v2 = false;
            let [seen, drawn] = forks(&spec, observer);
            // The legacy observer still has a known Island node when the
            // unseen copy leaves. Equality on a blind encoder proves nothing.
            assert_eq!(
                drawn.tensor.object_card_ids.len(),
                seen.tensor.object_card_ids.len() + 1
            );
            assert!(drawn.tensor.object_features != seen.tensor.object_features);
            spec.hand_knowledge_by_name_v2 = true;
            let [seen, drawn] = forks(&spec, observer);
            assert!(seen == drawn, "observer {observer:?}, learner {learner}");
        }
    }
}

#[test]
fn issue1342_direct_cube_reset_and_legacy_t13_boundary() {
    let mut spec = deal(PlayerId::P0);
    super::super::cube_t13_panel_v1::check_episode(&spec).unwrap();
    spec.hand_knowledge_by_name_v2 = true;
    assert!(super::super::cube_t13_panel_v1::check_episode(&spec).is_err());
    spec.opening = None;
    spec.priority_windows = None;
    spec.mulligan_modes = None;
    let configs = spec.configurations().unwrap();
    let game = episode_session_v1(&spec, &configs).unwrap();
    assert!(game.game_state().hand_knowledge_by_name_v2);
    assert!(!game.game_state().hand_departures_by_name_v1);
    spec.cube_flat_action_contract = false;
    assert!(episode_session_v1(&spec, &configs).is_err());
    spec.cube_flat_action_contract = true;
    spec.deck_format = None;
    assert!(episode_session_v1(&spec, &configs).is_err());
}

#[test]
fn issue1342_reset_cut_replays_the_recorded_mode_only() {
    use super::super::{restore_reset_cut_v1, seat, ExpandedResetStartV1};
    let mut spec = deal(PlayerId::P0);
    spec.opening = None;
    spec.priority_windows = None;
    spec.mulligan_modes = None;
    for enabled in [false, true] {
        spec.hand_knowledge_by_name_v2 = enabled;
        spec.reset = None;
        let configs = spec.configurations().unwrap();
        let mut game = episode_session_v1(&spec, &configs).unwrap();
        let mut prefix = Vec::new();
        // Reach a real decision boundary without needing a model.
        let d = loop {
            let d = decision(&game);
            if !prefix.is_empty()
                && d.substep_index == 0
                && seat(d.acting_player) == spec.learner_seat
            {
                break d;
            }
            let menu = game.diagnostic_current_action_semantics().unwrap();
            let selected = menu
                .iter()
                .position(|row| matches!(row, Action::Pass { .. }))
                .unwrap_or(0) as u32;
            game.step(d.episode_id, d.step, selected).unwrap();
            prefix.push(selected);
        };
        let cut_physical_decision_id = d.physical_decision_id;
        let (cut_observation_sha256, cut_menu_sha256) =
            crate::regret_census_v1::decision_replay_key(&game, d).unwrap();
        spec.reset = Some(ExpandedResetStartV1 {
            guide: "cube-cut".into(),
            game_seed: spec.seed,
            prefix,
            cut_physical_decision_id,
            cut_observation_sha256,
            cut_menu_sha256,
            cut_state_hash: format!("{:016x}", game.diagnostic_state_hash()),
        });
        let replay = |episode: &ExpandedEpisodeV1| {
            let mut restored =
                episode_session_v1(episode, &episode.configurations().unwrap()).unwrap();
            restore_reset_cut_v1(&mut restored, episode)
        };
        replay(&spec).unwrap();
        spec.hand_knowledge_by_name_v2 = !enabled;
        assert!(replay(&spec)
            .unwrap_err()
            .contains("differs from the recorded starting history"));
    }
}

#[test]
fn issue1342_reset_rejects_the_option_without_limited_even_on_legal_sixty_card_lists() {
    use crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2;
    use crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned;
    let decks = [vec![id("Island"); 60], vec![id("Plains"); 60]];
    for enabled in [false, true] {
        let direct = FastActorSessionV1::reset_cube_flat_action_v1(
            1,
            42,
            16384,
            32768,
            ["islands".into(), "plains".into()],
            decks.clone(),
            PlayerId::P0,
            [HarnessV2; 2],
            None,
            enabled,
        );
        let london = FastActorSessionV1::reset_cube_pauper_london_windows_deck_format_v1(
            1,
            42,
            16384,
            32768,
            ["islands".into(), "plains".into()],
            decks.clone(),
            PlayerId::P0,
            [Learned; 2],
            [HarnessV2; 2],
            None,
            enabled,
        );
        for result in [direct, london] {
            if enabled {
                assert!(result.err().unwrap().message.contains("by-name Cube reset"));
            } else {
                assert!(!result.unwrap().game_state().hand_knowledge_by_name_v2);
            }
        }
    }
}
