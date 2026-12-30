use super::*;
use crate::expanded_deck_training_v1::{
    episode_session_for_test_v1, EpisodeRuntimeRulesV1, ExpandedDeckListV1, ExpandedOpponentKindV1,
    ExpandedResetStartV1, PinnedFileV1,
};
use crate::ids::PlayerId;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::{
    self, ActionWindowsEndStepV1, ActionWindowsV1, EngineWindowsV1, HarnessV2,
};
use crate::rl::{ActionSemanticV1 as Row, PlayerSeatV1, TargetRefV1};
use crate::rl_session::pauper_london_v1::{
    PauperMulliganModeV1::{KeepSeven, Learned},
    PauperOpeningV1::LondonV1,
};
use crate::rl_session::FastActorDecisionV1;
use crate::state::Step;
use crate::surface::SuppressionReason::{StackTopIsCastersOwn, StepGated};
use serde_json::json;

fn card(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap()
}

fn config(full_priority: [bool; 2]) -> PauperPriorityEpisodeV1 {
    let deck = ExpandedDeckListV1 {
        label: "Mountains".into(),
        mainboard: vec![card("Mountain"); 60],
        sideboard: vec![card("Forest"); 15],
    };
    let registered = [deck.clone(), deck];
    PauperPriorityEpisodeV1 {
        episode: ExpandedEpisodeV1 {
            id: "priority".into(),
            seed: 940_001,
            starting_player: 1,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            selected: registered.clone(),
            registered,
            postboard: false,
            max_physical_decisions: 32,
            max_policy_steps: 64,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            priority_windows: None,
            london_keep_offset: None,
            deck_format: None,
            max_stack_objects: Some(8),
            cube_flat_action_contract: false,
            hand_knowledge_by_name_v2: false,
            flat_v9: false,
        },
        full_priority,
    }
}

fn decision(session: &FastActorSessionV1) -> FastActorDecisionV1 {
    match session.current_response() {
        FastActorResponseV1::Decision(d) => d,
        other => panic!("expected a decision, got {other:?}"),
    }
}

fn menu(session: &FastActorSessionV1) -> Vec<Row> {
    session.diagnostic_current_action_semantics().unwrap()
}

fn answer(game: &mut PauperPrioritySessionV1, wanted: impl Fn(&Row) -> bool) -> (u64, u64, u32) {
    let d = decision(game.session());
    let rows = menu(game.session());
    let index = rows
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("unexpected menu {rows:?}")) as u32;
    game.step(game.profile_sha256(), d.episode_id, d.step, index)
        .unwrap();
    (d.episode_id, d.step, index)
}

fn pass(row: &Row) -> bool {
    matches!(row, Row::Pass { .. })
}

fn starting_seat(actor: PlayerId, london: bool) -> PauperPriorityEpisodeV1 {
    let mut input = config([false; 2]);
    input.full_priority[actor.index()] = true;
    input.episode.starting_player = actor.0;
    input.episode.learner_seat = actor.0;
    input.episode.opening = london.then_some(LondonV1);
    input.episode.mulligan_modes = london.then_some([Learned; 2]);
    input
}

fn keep_opening(game: &mut PauperPrioritySessionV1) -> Vec<(u64, u64, u32)> {
    let mut answers = Vec::new();
    if game.session().pauper_london_pending_v1() {
        for _ in 0..2 {
            answers.push(answer(game, |row| {
                matches!(
                    row,
                    Row::ChooseLondonMulligan {
                        mulligan: false,
                        ..
                    }
                )
            }));
        }
        assert!(game.session().pauper_opening_record_v1().is_some());
    }
    assert_eq!(game.submitted_extra_priority(), [0; 2]);
    answers
}

fn to_first_main(game: &mut PauperPrioritySessionV1) -> Vec<(u64, u64, u32)> {
    let mut answers = Vec::new();
    while game.session().game_state().step != Step::Main1 {
        assert!(matches!(
            game.session().game_state().step,
            Step::Upkeep | Step::Draw
        ));
        assert!(matches!(
            menu(game.session()).as_slice(),
            [Row::Pass { .. }]
        ));
        answers.push(answer(game, pass));
    }
    answers
}

#[test]
fn passes_rejoin_the_unflagged_starter_on_both_openings_and_seats() {
    for starter in [PlayerId::P0, PlayerId::P1] {
        for london in [false, true] {
            let flagged = starter.opponent();
            let mut input = config([false; 2]);
            input.full_priority[flagged.index()] = true;
            input.episode.starting_player = starter.0;
            input.episode.runtime_rules = Some(EpisodeRuntimeRulesV1::LossTerminalV1);
            input.episode.opening = london.then_some(LondonV1);
            input.episode.mulligan_modes = london.then_some([Learned; 2]);
            let mut plain = episode_session_for_test_v1(&input.episode).unwrap();
            let mut game = input.start().unwrap();
            if london {
                // The flagged seat takes one mulligan and bottoms its first card.
                while game.session().pauper_london_pending_v1() {
                    assert_eq!(game.session().current_response(), plain.current_response());
                    let (id, step, index) = answer(&mut game, |row| match row {
                        Row::ChooseLondonMulligan {
                            actor,
                            mulligan_count,
                            mulligan,
                        } => {
                            *mulligan
                                == (*actor == PlayerSeatV1::from(flagged) && *mulligan_count == 0)
                        }
                        Row::ChooseLondonBottom { .. } => true,
                        _ => false,
                    });
                    plain.step(id, step, index).unwrap();
                }
                let record = game.session().pauper_opening_record_v1().unwrap();
                assert_eq!(record.seats[flagged.index()].kept_hand_size, 6);
                assert_eq!(record, plain.pauper_opening_record_v1().unwrap());
            }

            assert_eq!(game.submitted_extra_priority(), [0; 2]);
            assert_eq!(game.session().game_state().step, Step::Upkeep);
            assert_eq!(
                game.session().added_priority_window_for_test_v1(),
                Some(StepGated)
            );
            assert_eq!(
                decision(game.session()).acting_player,
                PlayerSeatV1::from(flagged)
            );
            assert_eq!(plain.game_state().step, Step::Main1);
            let extra = to_first_main(&mut game).len() as u64;
            let live = game.session();
            assert_eq!(game.submitted_extra_priority()[flagged.index()], extra);
            assert_eq!(game.submitted_extra_priority()[starter.index()], 0);
            assert_eq!(live.game_state(), plain.game_state());
            assert_eq!(
                live.surface_context_v1().unwrap(),
                plain.surface_context_v1().unwrap()
            );
            assert_eq!(
                live.infoset_marks_v1(starter),
                plain.infoset_marks_v1(starter)
            );
            assert_eq!(decision(live).acting_player, PlayerSeatV1::from(starter));
            assert_eq!(menu(live), menu(&plain));
            assert_eq!(live.policy_step_count(), plain.policy_step_count() + extra);
            assert_eq!(
                live.physical_decision_count(),
                plain.physical_decision_count() + extra
            );
            assert_eq!(live.limits_v1(), (32, 64));
            assert_eq!(live.max_stack_objects(), Some(8));
        }
    }
}

#[test]
fn a_live_pass_only_upkeep_survives_template_import() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for london in [false, true] {
            let mut game = starting_seat(actor, london).start().unwrap();
            let _ = keep_opening(&mut game);
            let live = game.session();
            let mut imported =
                FastActorSessionV1::import_infoset_v1(live, live.game_state().clone(), 0);
            assert_eq!(
                imported.priority_windows_for_test_v1(),
                live.priority_windows_for_test_v1()
            );
            assert_eq!(menu(&imported), menu(live));
            assert_eq!(imported.game_state().step, Step::Upkeep);
            assert_eq!(imported.added_pauper_priority_seat_v1(), Some(actor));
            assert_eq!(
                menu(&imported),
                vec![Row::Pass {
                    actor: actor.into()
                }]
            );
            let d = decision(&imported);
            imported.step(d.episode_id, d.step, 0).unwrap();
            assert_ne!(imported.game_state().step, Step::Upkeep);
            assert_eq!(live.game_state().step, Step::Upkeep);
        }
    }
}

#[test]
fn mana_without_a_follow_up_is_counted_only_in_an_added_window() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for london in [false, true] {
            let input = starting_seat(actor, london);
            let mut game = input.start().unwrap();
            let _ = keep_opening(&mut game);
            let mut counts = [0; 2];
            counts[actor.index()] = to_first_main(&mut game).len() as u64;
            answer(&mut game, play_land);
            let mana = |row: &Row| matches!(row, Row::ActivateManaAbility { .. });
            // Harness already asks about the Mountain in main, then skips beginning of combat.
            assert_eq!(game.session().added_priority_window_for_test_v1(), None);
            assert!(menu(game.session()).iter().any(mana));
            answer(&mut game, pass);
            assert_eq!(game.submitted_extra_priority(), counts);
            assert_eq!(game.session().game_state().step, Step::BeginCombat);
            assert_eq!(
                game.session().added_priority_window_for_test_v1(),
                Some(StepGated)
            );
            let rows = menu(game.session());
            assert!(rows.iter().all(|row| pass(row) || mana(row)));
            assert!(rows.iter().any(pass));
            check_pass_through(&input, &game, &[play_land, pass]);
            answer(&mut game, mana);
            counts[actor.index()] += 1;
            assert_eq!(game.submitted_extra_priority(), counts);
            assert_eq!(
                game.session().game_state().players[actor.index()].mana_pool
                    [crate::mana::ManaColor::R.pool_index()],
                1
            );
            assert_eq!(
                menu(game.session()),
                vec![Row::Pass {
                    actor: actor.into()
                }]
            );
        }
    }
}

// Each seat's environment-v2 seed deals sorted slots 0 and 59 among
// the first seven. Boarding in Bolt and Petal puts one at each end.
fn spell_config(actor: PlayerId, london: bool) -> PauperPriorityEpisodeV1 {
    let mut input = starting_seat(actor, london);
    input.episode.seed = [940_097, 940_001][actor.index()];
    let deck = &mut input.episode.registered[actor.index()];
    deck.sideboard[..4].fill(card("Lightning Bolt"));
    deck.sideboard[4..8].fill(card("Lotus Petal"));
    let mut selected = deck.clone();
    selected.mainboard[..8].swap_with_slice(&mut selected.sideboard[..8]);
    input.episode.selected[actor.index()] = selected;
    input.episode.postboard = true;
    input
}

fn play_land(row: &Row) -> bool {
    matches!(row, Row::PlayLand { .. })
}

fn petal(row: &Row) -> bool {
    matches!(row, Row::CastSpell { source, .. } if source.card_db_id == card("Lotus Petal"))
}

// Replay the shared choices on the same deal without the seat mask.
// On a separate branch, explicitly pass every extra window until the
// ordinary session and the full session ask for the same next action.
fn check_pass_through(
    input: &PauperPriorityEpisodeV1,
    full: &PauperPrioritySessionV1,
    shared: &[fn(&Row) -> bool],
) {
    let mut plain_input = input.clone();
    plain_input.full_priority = [false; 2];
    let mut plain = plain_input.start().unwrap();
    let _ = keep_opening(&mut plain);
    for choose in shared {
        answer(&mut plain, choose);
    }
    let mut branch = full.session().clone();
    let actor = branch.added_pauper_priority_seat_v1().unwrap();
    let mut extra: u64 = full.submitted_extra_priority().iter().sum();
    while let Some(added) = branch.added_pauper_priority_seat_v1() {
        assert_eq!(added, actor);
        let d = decision(&branch);
        let index = menu(&branch).iter().position(pass).unwrap() as u32;
        branch.step(d.episode_id, d.step, index).unwrap();
        extra += 1;
    }
    let control = plain.session();
    assert_eq!(branch.game_state(), control.game_state());
    assert_eq!(
        branch.surface_context_v1().unwrap(),
        control.surface_context_v1().unwrap()
    );
    assert_eq!(
        branch.infoset_marks_v1(actor.opponent()),
        control.infoset_marks_v1(actor.opponent())
    );
    assert_eq!(menu(&branch), menu(control));
    assert_eq!(
        branch.policy_step_count(),
        control.policy_step_count() + extra
    );
    assert_eq!(
        branch.physical_decision_count(),
        control.physical_decision_count() + extra
    );
}

fn cast_petal(game: &mut PauperPrioritySessionV1) -> Vec<(u64, u64, u32)> {
    let mut answers = keep_opening(game);
    let actor = game.session().game_state().starting_player;
    answers.extend(to_first_main(game));
    answers.push(answer(game, play_land));
    answers.push(answer(game, petal));
    assert_eq!(game.session().stack_objects(), 1);
    assert_eq!(
        decision(game.session()).acting_player,
        PlayerSeatV1::from(actor)
    );
    assert_eq!(
        game.session().added_priority_window_for_test_v1(),
        Some(StackTopIsCastersOwn)
    );
    answers
}

#[test]
fn a_real_response_to_ones_own_spell_replays_only_under_the_recorded_profile() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for london in [false, true] {
            let input = spell_config(actor, london);
            let opponent = actor.opponent();
            let bytes = serde_json::to_vec(&input).unwrap();
            let mut game = input.start().unwrap();
            let digest = game.profile_sha256();
            let first = game.session().current_response();
            let mut answers = cast_petal(&mut game);
            check_pass_through(&input, &game, &[play_land, petal]);
            let mut expected = game.submitted_extra_priority();
            assert_eq!(expected[opponent.index()], 0);
            expected[actor.index()] += 1;
            let bolt = card("Lightning Bolt");
            answers.push(answer(
                &mut game,
                |row| matches!(row, Row::CastSpell { source, .. } if source.card_db_id == bolt),
            ));
            assert_eq!(game.submitted_extra_priority(), expected);
            answers.push(answer(&mut game, |row| {
                matches!(
                    row,
                    Row::ChooseTarget {
                        target: TargetRefV1::Player { player },
                        ..
                    } if *player == PlayerSeatV1::from(opponent)
                )
            }));
            assert_eq!(game.submitted_extra_priority(), expected);
            assert_eq!(game.session().stack_objects(), 2);
            answers.push(answer(&mut game, pass));
            assert_eq!(
                game.session().game_state().players[opponent.index()].life,
                17
            );
            assert_eq!(game.session().stack_objects(), 1);
            expected[actor.index()] += 1;
            assert_eq!(game.submitted_extra_priority(), expected);

            let saved: PauperPriorityEpisodeV1 = serde_json::from_slice(&bytes).unwrap();
            let mut replay = saved.start().unwrap();
            for &(id, step, index) in &answers {
                replay.step(digest, id, step, index).unwrap();
            }
            assert_eq!(replay.session().game_state(), game.session().game_state());
            assert_eq!(
                replay.session().current_response(),
                game.session().current_response()
            );
            assert_eq!(
                replay.submitted_extra_priority(),
                game.submitted_extra_priority()
            );

            let mut other_mask = input.clone();
            other_mask.full_priority[opponent.index()] = true;
            let mut other_episode = input;
            other_episode.episode.id.push('x');
            for changed in [other_mask, other_episode] {
                let mut wrong = changed.start().unwrap();
                assert_eq!(wrong.session().current_response(), first);
                let (id, step, index) = answers[0];
                let err = wrong.step(digest, id, step, index).unwrap_err();
                assert_eq!(err.code, RlSessionErrorCode::StaleEnvironmentBinding);
                assert_eq!(wrong.session().current_response(), first);
                assert_eq!(wrong.submitted_extra_priority(), [0; 2]);
            }
        }
    }
}

#[test]
fn an_unflagged_action_window_is_preserved_and_never_charged_to_full_priority() {
    let mut input = spell_config(PlayerId::P1, false);
    input.full_priority = [true, false];
    input.episode.priority_windows = Some([HarnessV2, ActionWindowsV1]);
    let mut game = input.start().unwrap();
    let _ = cast_petal(&mut game);
    assert_eq!(
        game.session().priority_windows_for_test_v1()[1],
        ActionWindowsV1
    );
    let before = game.submitted_extra_priority();
    assert!(before[0] > 0);
    assert_eq!(before[1], 0);
    assert_eq!(game.session().added_pauper_priority_seat_v1(), None);
    answer(&mut game, pass);
    assert_eq!(game.submitted_extra_priority(), before);
    assert_eq!(decision(game.session()).acting_player, PlayerSeatV1::P0);
}

#[test]
fn rejected_answers_and_pending_windows_do_not_count() {
    let mut input = config([true; 2]);
    input.episode.max_physical_decisions = 2;
    let mut game = input.start().unwrap();
    let digest = game.profile_sha256();
    let d = decision(game.session());
    for (id, step, index, code) in [
        (
            d.episode_id + 1,
            d.step,
            0,
            RlSessionErrorCode::EpisodeIdMismatch,
        ),
        (
            d.episode_id,
            d.step + 1,
            0,
            RlSessionErrorCode::ExpectedStepMismatch,
        ),
        (
            d.episode_id,
            d.step,
            d.legal_action_count,
            RlSessionErrorCode::SelectedIndexOutOfRange,
        ),
    ] {
        assert_eq!(game.step(digest, id, step, index).unwrap_err().code, code);
    }
    assert_eq!(game.submitted_extra_priority(), [0; 2]);
    answer(&mut game, pass);
    assert_eq!(game.submitted_extra_priority(), [0, 1]);
    answer(&mut game, pass);
    let FastActorResponseV1::Terminal(end) = game.session().current_response() else {
        panic!("expected the ordinary physical decision cap");
    };
    assert_eq!(end.terminal_reason, "physical_decision_cap_reached:2");
    assert!(game
        .step(digest, end.episode_id, end.policy_step_count, 0)
        .is_err());
    assert_eq!(game.submitted_extra_priority(), [1, 1]);
}

#[test]
fn the_strict_mask_is_separate_from_ordinary_episode_bytes() {
    let mut input = config([false; 2]);
    let bytes = serde_json::to_vec(&input.episode).unwrap();
    let plain = episode_session_for_test_v1(&input.episode).unwrap();
    let control = input.start().unwrap();
    assert_eq!(
        control.session().current_response(),
        plain.current_response()
    );
    assert_eq!(control.session().game_state(), plain.game_state());
    input.full_priority[0] = true;
    let full = input.start().unwrap();
    assert_ne!(full.profile_sha256(), control.profile_sha256());
    assert_eq!(serde_json::to_vec(&input.episode).unwrap(), bytes);
    let episode = serde_json::to_value(&input.episode).unwrap();
    assert!(episode.get("priority_windows").is_none());
    assert!(episode.get("full_priority").is_none());
    assert_eq!(
        serde_json::to_value(&input).unwrap(),
        json!({
            "episode": episode, "full_priority": [true, false]
        })
    );
    for bad in [
        json!({"episode": episode}),
        json!({"episode": episode, "full_priority": [true]}),
        json!({"episode": episode, "full_priority": [true, false], "extra": false}),
    ] {
        assert!(serde_json::from_value::<PauperPriorityEpisodeV1>(bad).is_err());
    }
    for bad in [json!("pauper-full-v1"), json!({"PauperFullV1": null})] {
        assert!(serde_json::from_value::<SeatPriorityWindowsV1>(bad).is_err());
    }
    assert_eq!(
        serde_json::to_value([
            HarnessV2,
            ActionWindowsV1,
            ActionWindowsEndStepV1,
            EngineWindowsV1
        ])
        .unwrap(),
        json!([
            "harness-v2",
            "action-windows-v1",
            "action-windows-end-step-v1",
            "engine-windows-v1"
        ])
    );
}

#[test]
fn unsupported_profiles_and_invalid_ordinary_episodes_fail_closed() {
    let refused = |edit: fn(&mut ExpandedEpisodeV1)| {
        for mask in [[false; 2], [true, false]] {
            let mut input = config(mask);
            edit(&mut input.episode);
            assert!(input.start().is_err(), "accepted {input:?}");
        }
    };
    refused(|e| e.deck_format = Some(crate::sideboard::DeckFormatV1::Limited40V1));
    refused(|e| e.cube_flat_action_contract = true);
    refused(|e| e.flat_v9 = true);
    refused(|e| {
        e.reset = Some(ExpandedResetStartV1 {
            guide: "guide".into(),
            game_seed: 1,
            prefix: vec![],
            cut_physical_decision_id: 0,
            cut_observation_sha256: String::new(),
            cut_menu_sha256: String::new(),
            cut_state_hash: String::new(),
        })
    });
    refused(|e| {
        e.opponent_search = Some(PinnedFileV1 {
            path: "search.json".into(),
            sha256: "ab".repeat(32),
        })
    });
    refused(|e| e.opponent_kind = Some(ExpandedOpponentKindV1::Current {}));
    refused(|e| e.priority_windows = Some([EngineWindowsV1; 2]));
    refused(|e| e.opening = Some(LondonV1));
    refused(|e| {
        e.opening = Some(LondonV1);
        e.mulligan_modes = Some([KeepSeven, Learned]);
    });
    refused(|e| e.starting_player = 2);
    refused(|e| e.max_policy_steps = 0);
    refused(|e| {
        e.registered[0].sideboard.pop();
    });
    refused(|e| e.selected[1].mainboard[0] = card("Forest"));
    for rule in [ActionWindowsV1, ActionWindowsEndStepV1] {
        let mut input = config([false, true]);
        input.episode.priority_windows = Some([HarnessV2, rule]);
        assert!(input.start().is_err());
        input.full_priority = [true, false];
        assert_eq!(
            input
                .start()
                .unwrap()
                .session()
                .priority_windows_for_test_v1()[1],
            rule
        );
    }
}
