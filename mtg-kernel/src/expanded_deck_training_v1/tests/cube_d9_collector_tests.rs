//! D9 on M2's native collector (`cube_d9_collector_v1`, M5 PR3): a D9 attempt
//! is an M2 collection episode with the pod runner's seat attribution, driver
//! decision cap, typed refusals and sampled pilot path. Games are bounded
//! Pauper 40-card deals on the FlatV9 fixture policy, except the certified
//! export tests, which load a real on-disk M2 FlatV9 genesis.

use super::*;
use crate::cube_draft_v1::{GameCaps, GameEnd};
use crate::cube_pilot_adapter_v1::{
    load_certified_pilot, ByNameFastSessionCollector, D9AdapterError, D9DecodingMode, D9GamePilot,
    D9PilotConfig, D9PilotRegistry, FastSessionCollector, FastSessionOutcome, FastSessionRequest,
    FastSessionResetProof, M3_SAMPLE_TEMP1_WIDE_V1,
};
use crate::cube_seat_v1::{
    AttemptOutcome, AttemptSpec, ByNamePilot, ByNameReset, GamePilot, PilotSampleCounts,
};
use crate::cube_training_driver_v1::{PilotPin, PilotProvider};
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::sideboard::DeckFormatV1::Limited40V1;
use cube_d9_collector_v1::{
    write_fixture_export_v1, D9ExportV1, M2FastSessionCollectorV1, D9_COLLECTOR_ERROR_CODE,
    D9_REQUEST_REFUSED_CODE,
};
use std::sync::atomic::{AtomicU64, Ordering};

const SOURCE_BINARY: &str = "5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e";

/// Runs a test body on the engine's stack, as the pod runner's threads and the
/// attempt workers do.
fn on_engine_stack(body: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn_scoped(scope, body)
            .unwrap();
        if let Err(payload) = handle.join() {
            std::panic::resume_unwind(payload);
        }
    });
}

fn deck(id: &str) -> Vec<u16> {
    let registered = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
    let cards = registered.registered_configuration().mainboard();
    (0..40).map(|i| cards[i * cards.len() / 40]).collect()
}

/// The FlatV9 fixture policy with live new columns.
fn flat_v9_policy() -> FrozenPlayPolicyV1 {
    let hidden = crate::native_policy_value_net_v1::HIDDEN_DIM_V1;
    let object: Vec<f32> = (0..hidden * crate::flat_policy_v6::FLAT_V9_OBJECT_EXTRA_DIM_V1)
        .map(|i| 0.05 * ((i % 7) as f32 - 3.0))
        .collect();
    let state: Vec<f32> = (0..hidden * crate::flat_policy_v6::FLAT_V9_STATE_EXTRA_DIM_V1)
        .map(|i| 0.05 * ((i % 5) as f32 - 2.0))
        .collect();
    FrozenPlayPolicyV1::training_fixture_v4()
        .into_flat_v8_v1()
        .unwrap()
        .into_flat_v9_v1(&object, &state)
        .unwrap()
}

fn fixture_pin() -> PilotPin {
    PilotPin {
        checkpoint_sha256: "11".repeat(32),
        after_state_sha256: "22".repeat(32),
        card_database_sha256: format!("{KERNEL_CARDDB_HASH:016x}"),
        table_sha256: "33".repeat(32),
        training_math: "portable-math-v1".to_owned(),
        source_binary_sha256: SOURCE_BINARY.to_owned(),
        decoding: M3_SAMPLE_TEMP1_WIDE_V1.to_owned(),
    }
}

fn collector() -> M2FastSessionCollectorV1 {
    M2FastSessionCollectorV1::from_parts_for_test_v1(
        fixture_pin(),
        test_behavior(&FrozenPlayPolicyV1::training_fixture_v4(), false),
        flat_v9_policy(),
    )
}

fn caps(max_decisions: u64) -> GameCaps {
    GameCaps {
        max_decisions,
        max_physical_decisions: 16_384,
        max_policy_steps: 32_768,
        max_stack_objects: Some(128),
    }
}

fn request(seed: u64, seats: [usize; 2], caps: GameCaps, sampled: bool) -> FastSessionRequest {
    FastSessionRequest {
        decks: [deck("Burn"), deck("Elves")],
        seats,
        episode: seed,
        env_seed: seed,
        action_seed: seed.rotate_left(17) ^ 0x5eed,
        caps,
        decoding_mode: D9DecodingMode::SampleTemp1Wide,
        london_keep_offset_bits: 0,
        decision_counter: Arc::new(AtomicU64::new(0)),
        sample_pilot_path: sampled,
    }
}

/// The submitted decisions and sampled pilot path of an outcome.
fn submitted_and_sample(outcome: &FastSessionOutcome) -> (u64, Option<PilotSampleCounts>) {
    match outcome {
        FastSessionOutcome::Finished {
            decisions,
            pilot_sample,
            ..
        } => (*decisions, pilot_sample.clone()),
        FastSessionOutcome::EncoderRefusal(refusal) => {
            (refusal.decisions, refusal.pilot_sample.clone())
        }
    }
}

fn assert_conserved(sample: &PilotSampleCounts, submitted: u64) {
    assert_eq!(sample.decisions, submitted, "{sample:?}");
    assert_eq!(
        sample.chosen_by_card.values().sum::<u64>() + sample.chosen_null,
        sample.decisions,
        "{sample:?}"
    );
    assert!(sample.offered_decisions_null <= sample.decisions);
    for (card, offered) in &sample.offered_decisions_by_card {
        assert!(*offered <= sample.decisions, "{card}: {sample:?}");
        assert!(sample.offered_actions_by_card[card] >= *offered, "{card}");
    }
    for (card, chosen) in &sample.chosen_by_card {
        assert!(sample.offered_actions_by_card[card] >= *chosen, "{card}");
    }
    assert!(sample.offered_actions_null >= sample.offered_decisions_null);
}

/// M4 section 2: the starter comes from the initialized game state, in pod
/// seat coordinates, for either starting side; the last actor is a pod seat;
/// the live counter and the submitted count agree; and the driver cap ends
/// the game as the pod runner's driver would (no terminal counts).
#[test]
fn d9_reports_the_authoritative_starter_in_pod_seats_for_both_starters() {
    on_engine_stack(|| {
        let collector = collector();
        let seats = [3, 6];
        for starting in [0u8, 1] {
            let request = request(0x0d9_0001 + u64::from(starting), seats, caps(40), false);
            let outcome = collector.play_v1(&request, starting);
            let FastSessionOutcome::Finished {
                decisions,
                physical_decisions,
                policy_steps,
                end,
                first_player_seat,
                last_acting_seat,
                pilot_sample,
                ..
            } = outcome
            else {
                panic!("starter {starting}: unexpected refusal {outcome:?}");
            };
            assert_eq!(end, GameEnd::DecisionCap, "starter {starting}");
            assert_eq!(decisions, 40);
            assert_eq!((physical_decisions, policy_steps), (None, None));
            assert_eq!(
                first_player_seat,
                Some(seats[usize::from(starting)]),
                "starter {starting}"
            );
            assert!(matches!(last_acting_seat, Some(3 | 6)));
            assert_eq!(pilot_sample, None);
            assert_eq!(request.decision_counter.load(Ordering::Relaxed), 40);
        }
    });
}

/// The D9 accounting never changes M2's play: under the session's own
/// physical-decision cap, the collector with and without the account reaches
/// the same terminal, and the account's submitted actions are its policy steps.
#[test]
fn d9_accounting_is_observational_on_m2_play() {
    on_engine_stack(|| {
        let seed = 0x0d9_0002;
        let mut capped = caps(16_384);
        capped.max_physical_decisions = 30;
        let mut request = request(seed, [0, 1], capped, true);
        // The native collector draws both seats' streams from the episode seed.
        request.action_seed = request.env_seed;
        let episode = cube_d9_collector_v1::episode_for_test_v1(&request, 0);
        let learner = test_behavior(&FrozenPlayPolicyV1::training_fixture_v4(), false);
        let mut native_policy = flat_v9_policy();
        let native = collect_episode_hooked_with_options_v1(
            &mut native_policy,
            &learner,
            None,
            &episode,
            None,
            CollectionEpisodeOptionsV1 {
                typed_refusals: true,
                ..Default::default()
            },
        );
        let Err(CollectEpisodeErrorV1::NonNatural(native_terminal)) = native else {
            panic!("expected the session cap to end the native game");
        };
        let outcome = collector().play_v1(&request, 0);
        let FastSessionOutcome::Finished {
            decisions,
            physical_decisions,
            policy_steps,
            end,
            pilot_sample,
            ..
        } = outcome
        else {
            panic!("unexpected refusal {outcome:?}");
        };
        assert_eq!(
            physical_decisions,
            Some(native_terminal.physical_decision_count)
        );
        assert_eq!(policy_steps, Some(native_terminal.policy_step_count));
        assert_eq!(decisions, native_terminal.policy_step_count);
        let GameEnd::Terminal {
            code,
            classification,
            reason,
        } = end
        else {
            panic!("expected a terminal halt, got {end:?}");
        };
        assert_eq!(
            serde_json::to_value(native_terminal.terminal_code).unwrap(),
            code.as_str()
        );
        assert_eq!(
            serde_json::to_value(native_terminal.terminal_classification).unwrap(),
            classification.as_str()
        );
        assert_eq!(reason, native_terminal.terminal_reason);
        assert_conserved(&pilot_sample.unwrap(), decisions);
    });
}

/// Drive the same deal directly, with a separate scorer and one wide draw
/// per acting seat. Nothing here uses the collector or its record validator.
fn expected_forest_game(
    template: &FrozenPlayPolicyV1,
    episode: &ExpandedEpisodeV1,
    seeds: [u64; 2],
) -> (RlSessionTerminalV1, Vec<(u8, u32)>, Option<u16>) {
    use crate::rl::ActionSemanticV1;

    let mut session = episode_session_for_test_v1(episode).unwrap();
    let mut policy = template.duplicate_loaded_v1().unwrap();
    let mut streams = seeds.map(SplitMix64::seed);
    let mut sampler = WideCategoricalScratchV1::default();
    let mut choices = Vec::new();
    loop {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            panic!("expected a live decision");
        };
        assert_eq!(d.step, choices.len() as u64);
        if d.step < 2 {
            let menu = session.diagnostic_current_action_semantics().unwrap();
            assert_eq!(menu.len(), 2);
            let offers = [0usize, 1].map(|i| match &menu[i] {
                ActionSemanticV1::ChooseLondonMulligan {
                    actor,
                    mulligan_count: 0,
                    mulligan,
                } if *actor == d.acting_player => *mulligan,
                other => panic!("expected a first London announcement, got {other:?}"),
            });
            assert_ne!(offers[0], offers[1]);
        }
        let actor = seat(d.acting_player);
        let scores = policy.score_fast_session_v1(&session).unwrap();
        let draw = streams[usize::from(actor)].next_u64();
        let selected = sampler.sample(&scores.logits, draw).unwrap() as u32;
        let source = session.current_action_source_card_v1(selected);
        choices.push((actor, selected));
        if let FastActorResponseV1::Terminal(t) =
            session.step(d.episode_id, d.step, selected).unwrap()
        {
            assert_eq!(t.terminal_classification, TerminalClassificationV1::Natural);
            assert_eq!(t.terminal_code, TerminalSafeCodeV2::NaturalGameOver);
            assert_eq!(t.terminal_reason, "game_over");
            assert_eq!(t.policy_step_count, choices.len() as u64);
            assert_eq!(t.physical_decision_count, d.physical_decision_id + 1);
            return (t, choices, source);
        }
    }
}

#[test]
fn d9_natural_validation_replays_both_action_streams_and_rejects_changed_choices() {
    on_engine_stack(|| {
        // Fixed roots give opposite first London indices on both physical seats.
        const ENV: u64 = 0x3189_cf14_d0fa_cfda;
        const SPLIT: u64 = 0x93d0_45df_5124_4be7;
        const MISMATCH: &str = "stored action differs from recorded behavior sampler";
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut template = flat_v9_policy();
        template.set_training_math_v1(TrainingMathV1::PortableV1);
        let collector = M2FastSessionCollectorV1::from_parts_for_test_v1(
            fixture_pin(),
            test_behavior(&FrozenPlayPolicyV1::training_fixture_v4(), false),
            template.duplicate_loaded_v1().unwrap(),
        );
        for (action_seed, first) in [(ENV, [1, 0]), (SPLIT, [0, 1])] {
            let request = FastSessionRequest {
                decks: [vec![forest; 40], vec![forest; 40]],
                seats: [3, 6],
                episode: 1460,
                env_seed: ENV,
                action_seed,
                caps: caps(16_384),
                decoding_mode: D9DecodingMode::SampleTemp1Wide,
                london_keep_offset_bits: 0,
                decision_counter: Arc::new(AtomicU64::new(0)),
                sample_pilot_path: false,
            };
            let episode = cube_d9_collector_v1::episode_for_test_v1(&request, 0);
            assert_eq!(episode.seed, ENV);
            let seeds = paired_policy_seeds_v1(action_seed);
            let (terminal, choices, last_action_source) =
                expected_forest_game(&template, &episode, seeds);
            assert_eq!(choices[..2], [(0, first[0]), (1, first[1])]);
            let decisions = choices.len() as u64;
            let winner = terminal.winner.expect("Forest deckout has a winner");
            let last = choices.last().unwrap().0;
            let (send, receive) = std::sync::mpsc::channel();
            cube_d9_collector_v1::NEXT_TRAJECTORY_FOR_TEST_V1.set(Some(send));
            LAST_REPLAYED_SEEDS_V1.set(None);
            assert_eq!(
                collector.play_attempt(&request),
                FastSessionOutcome::Finished {
                    decisions,
                    physical_decisions: Some(terminal.physical_decision_count),
                    policy_steps: Some(terminal.policy_step_count),
                    end: GameEnd::Natural {
                        winner_seat: Some(request.seats[usize::from(seat(winner))]),
                        reason: terminal.terminal_reason.clone(),
                    },
                    last_action_source,
                    first_player_seat: Some(request.seats[0]),
                    last_acting_seat: Some(request.seats[usize::from(last)]),
                    pilot_sample: None,
                }
            );
            assert_eq!(request.decision_counter.load(Ordering::Relaxed), decisions);
            assert_eq!(LAST_REPLAYED_SEEDS_V1.take(), Some(seeds));
            let mut game = receive.try_recv().expect("stock D9 trajectory");
            assert_eq!(game.episode, episode);
            assert_eq!(game.terminal, terminal);
            assert_eq!(game.decisions.len(), choices.len());
            for (row, expected) in game.decisions.iter().zip(choices) {
                assert_eq!((row.actor, row.selected), expected, "step {}", row.step);
            }

            // Only live D9 has the action roots. A saved reader still uses ENV.
            validate_trajectory_with_play_seeds_v1(&game, Some(seeds)).unwrap();
            if action_seed == ENV {
                validate_trajectory(&game).unwrap();
            } else {
                assert_eq!(validate_trajectory(&game).unwrap_err(), MISMATCH);
            }
            for i in 0..2 {
                game.decisions[i].selected ^= 1;
                assert_eq!(
                    validate_trajectory_with_play_seeds_v1(&game, Some(seeds)).unwrap_err(),
                    MISMATCH
                );
                game.decisions[i].selected ^= 1;
            }
        }
    });
}

/// M4 section 4: sampling is observational, and the sample conserves chosen
/// counts and bounds every offered count.
#[test]
fn d9_sampled_path_is_observational_and_conserves_counts() {
    on_engine_stack(|| {
        let collector = collector();
        let plain = collector.play_v1(&request(0x0d9_0003, [1, 4], caps(60), false), 0);
        let sampled = collector.play_v1(&request(0x0d9_0003, [1, 4], caps(60), true), 0);
        assert_eq!(submitted_and_sample(&plain).1, None);
        let (submitted, sample) = submitted_and_sample(&sampled);
        let sample = sample.unwrap();
        assert_conserved(&sample, submitted);
        assert_eq!(sample.refused_decisions, 0);
        let strip = |outcome: FastSessionOutcome| match outcome {
            FastSessionOutcome::Finished {
                decisions,
                physical_decisions,
                policy_steps,
                end,
                last_action_source,
                first_player_seat,
                last_acting_seat,
                ..
            } => (
                decisions,
                physical_decisions,
                policy_steps,
                end,
                last_action_source,
                first_player_seat,
                last_acting_seat,
            ),
            other => panic!("unexpected refusal {other:?}"),
        };
        assert_eq!(strip(plain), strip(sampled));
        // The same request replays exactly.
        let again = collector.play_v1(&request(0x0d9_0003, [1, 4], caps(60), true), 0);
        assert_eq!(submitted_and_sample(&again), (submitted, Some(sample)));
    });
}

/// D11.3 item 3 and M4 section 5: a typed encoder refusal halts with its exact
/// T15 kind, the submitted prefix, the authoritative starter, and a sampled
/// refused decision; a decision-0 refusal has no actor and no charged card.
#[test]
fn d9_typed_refusals_keep_the_kind_prefix_and_attribution() {
    on_engine_stack(|| {
        let collector = collector();
        for (seed, refused_step) in [(0x0d9_0004_u64, 0_u64), (0x0d9_0005, 7)] {
            encoder_refusal_voids_v1::inject_refusal_for_test_v1(
                seed,
                refused_step,
                FlatDecisionErrorV2::UnsupportedVisibleObservation,
            );
            let request = request(seed, [2, 5], caps(16_384), true);
            let outcome = collector.play_v1(&request, 0);
            let FastSessionOutcome::EncoderRefusal(refusal) = &outcome else {
                panic!("expected a typed refusal at step {refused_step}, got {outcome:?}");
            };
            assert_eq!(refusal.kind, "UnsupportedVisibleObservation");
            assert_eq!(refusal.decisions, refused_step);
            assert_eq!(refusal.first_player_seat, Some(2));
            let sample = refusal.pilot_sample.clone().unwrap();
            assert_eq!(sample.refused_decisions, 1);
            assert_conserved(&sample, refused_step);
            if refused_step == 0 {
                assert_eq!(refusal.last_acting_seat, None);
                assert_eq!(refusal.last_action_source, None);
            } else {
                assert!(matches!(refusal.last_acting_seat, Some(2 | 5)));
            }
        }
        assert_adapter_halt(
            0x0d9_0006,
            collector,
            crate::rl_session::FlatActionDecisionSliceErrorV1::UnsupportedLegalAction,
            "terminal:encoder_refusal:Action(UnsupportedLegalAction)",
        );
    });
}

#[test]
fn d9_phasing_halts_the_game_at_the_refused_step() {
    on_engine_stack(|| {
        assert_adapter_halt(
            0x0d9_0946,
            collector(),
            crate::rl_session::FlatActionDecisionSliceErrorV1::UnsupportedPhasing,
            "terminal:encoder_refusal:Action(UnsupportedPhasing)",
        );
    });
}

fn assert_adapter_halt(
    seed: u64,
    collector: M2FastSessionCollectorV1,
    reason: crate::rl_session::FlatActionDecisionSliceErrorV1,
    kind: &str,
) {
    // Through the D9 adapter, the refusal is the pod runner's typed halt.
    encoder_refusal_voids_v1::inject_refusal_for_test_v1(
        seed,
        3,
        FlatDecisionErrorV2::Action(reason),
    );
    let config =
        D9PilotConfig::for_compiled_kernel(fixture_pin(), D9DecodingMode::SampleTemp1Wide, 0.0);
    let pilot = D9GamePilot::new(config, collector).unwrap();
    let decks = [
        crate::cube_seat_v1::canonical_deck(&deck("Burn")),
        crate::cube_seat_v1::canonical_deck(&deck("Elves")),
    ];
    let spec = AttemptSpec {
        decks: [&decks[0], &decks[1]],
        seats: [0, 1],
        episode: seed,
        env_seed: seed,
        action_seed: 9,
    };
    let outcome = pilot.play_sampled(&spec, &caps(16_384));
    assert_eq!(outcome.decisions, 3);
    assert_eq!(
        crate::cube_pod_runner_v1::stop_kind(&outcome.end).as_deref(),
        Some(kind)
    );
    assert_eq!(outcome.pilot_sample.unwrap().refused_decisions, 1);
}

/// M3.5: D9 plays only the release decoding with M3's positive-zero offset
/// and two distinct seats; anything else halts before a game starts.
#[test]
fn d9_requests_outside_the_m3_release_are_refused() {
    let collector = collector();
    for (bits, seats) in [
        (0x8000_0000_u32, [0, 1]),
        (0.25_f32.to_bits(), [0, 1]),
        (0, [2, 2]),
    ] {
        let mut request = request(0x0d9_0007, seats, caps(16_384), false);
        request.london_keep_offset_bits = bits;
        let outcome = collector.play_v1(&request, 0);
        let FastSessionOutcome::Finished {
            decisions,
            end: GameEnd::SessionError { code, .. },
            first_player_seat,
            ..
        } = outcome
        else {
            panic!("expected a refused request, got {outcome:?}");
        };
        assert_eq!(code, D9_REQUEST_REFUSED_CODE);
        assert_eq!((decisions, first_player_seat), (0, None));
    }
    assert_ne!(D9_REQUEST_REFUSED_CODE, D9_COLLECTOR_ERROR_CODE);
}

/// M3.6 item 5 and ruling 2: a certified export loads through M2's FlatV9
/// loader to the pin computed from what was loaded, binds only under a config
/// equal to that pin on every field with the exact positive-zero offset, and
/// plays; a corrupted export or config fails closed.
#[test]
fn d9_certified_export_loads_its_pin_and_fails_closed_on_corruption() {
    on_engine_stack(|| {
        let dir = crate::test_temp_dir_v1::TempTestDir::new_v1("d9-certified-export");
        let export = write_fixture_export_v1(dir.path(), SOURCE_BINARY).unwrap();
        let collector = M2FastSessionCollectorV1::load_v1(&export).unwrap();
        let pin = collector.pin().clone();
        let checkpoint = export.source.checkpoint.as_ref().unwrap();
        assert_eq!(pin.checkpoint_sha256, checkpoint.sha256);
        assert_eq!(pin.after_state_sha256.len(), 64);
        assert_eq!(
            pin.card_database_sha256,
            format!("{KERNEL_CARDDB_HASH:016x}")
        );
        assert_eq!(
            pin.table_sha256,
            crate::native_flat_tensorizer_v9::FEATURE_DESCRIPTOR_SHA256_V9
        );
        assert_eq!(pin.training_math, "portable-math-v1");
        assert_eq!(pin.source_binary_sha256, SOURCE_BINARY);
        assert_eq!(pin.decoding, M3_SAMPLE_TEMP1_WIDE_V1);

        // Corrupted exports.
        let refused = |mutate: &dyn Fn(&mut D9ExportV1)| {
            let mut export = export.clone();
            mutate(&mut export);
            M2FastSessionCollectorV1::load_v1(&export).err()
        };
        assert!(refused(&|e| e.schema = "mtg-kernel-d9-export/v0".into()).is_some());
        assert!(refused(&|e| e.source_binary_sha256 = "5E".repeat(32)).is_some());
        assert!(refused(&|e| {
            e.source.checkpoint.as_mut().unwrap().sha256 = "00".repeat(32);
        })
        .is_some());
        assert!(refused(&|e| e.source.checkpoint = None).is_some());
        assert!(refused(&|e| {
            e.source.feature_transfer.expected_feature_contract_digest =
                crate::native_flat_tensorizer_v4::FEATURE_CONTRACT_DIGEST_V4.into();
            e.source.feature_transfer.expected_feature_encoding_digest =
                crate::native_flat_tensorizer_v4::FEATURE_ENCODING_DIGEST_V4.into();
        })
        .is_some());
        let table = dir.path().join("table.json");
        fs::write(&table, b"{}").unwrap();
        let arm_e = refused(&|e| {
            e.card_semantics = Some(CardSemanticsConfigV1 {
                table_path: table.clone(),
                table_sha256: crate::cube_read_plan_v1::sha256_hex(b"{}"),
            });
        })
        .unwrap();
        assert!(arm_e.contains("ID-only"), "{arm_e}");
        // A checkpoint whose bytes changed, re-pinned to the changed bytes.
        let mut tampered = export.clone();
        let original = fs::read(&checkpoint.path).unwrap();
        let text = String::from_utf8(original).unwrap();
        let state = pin.after_state_sha256.as_str();
        assert!(text.contains(state));
        let changed = text.replacen(state, &"0".repeat(64), 1);
        let path = dir.path().join("tampered-checkpoint.json");
        fs::write(&path, &changed).unwrap();
        tampered.source.checkpoint = Some(PinnedFileV1 {
            path,
            sha256: crate::cube_read_plan_v1::sha256_hex(changed.as_bytes()),
        });
        assert!(M2FastSessionCollectorV1::load_v1(&tampered).is_err());

        // Config binding: every pin field, and the exact keep offset.
        let config =
            D9PilotConfig::for_compiled_kernel(pin.clone(), D9DecodingMode::SampleTemp1Wide, 0.0);
        assert!(load_certified_pilot(config.clone(), &export).is_ok());
        type PinEdit = fn(&mut PilotPin);
        let fields: [(&str, PinEdit); 7] = [
            ("checkpoint_sha256", |p| {
                p.checkpoint_sha256 = "ab".repeat(32)
            }),
            ("after_state_sha256", |p| {
                p.after_state_sha256 = "ab".repeat(32)
            }),
            ("card_database_sha256", |p| {
                p.card_database_sha256 = "0".repeat(16)
            }),
            ("table_sha256", |p| p.table_sha256 = "ab".repeat(32)),
            ("training_math", |p| {
                p.training_math = "platform-libm".into()
            }),
            ("source_binary_sha256", |p| {
                p.source_binary_sha256 = "ab".repeat(32)
            }),
            ("decoding", |p| {
                p.decoding = "uniform-index-splitmix64-v1".into()
            }),
        ];
        for (field, mutate) in fields {
            let mut wrong = config.clone();
            mutate(&mut wrong.pin);
            if field == "card_database_sha256" {
                wrong.expected_card_database_sha256 = wrong.pin.card_database_sha256.clone();
            }
            assert!(
                load_certified_pilot(wrong, &export).is_err(),
                "{field} must fail closed"
            );
        }
        for bits in [0x8000_0000_u32, 1, 0.5_f32.to_bits()] {
            let mut offset = config.clone();
            offset.london_keep_offset_bits = bits;
            assert!(matches!(
                load_certified_pilot(offset, &export),
                Err(D9AdapterError::PinMismatch {
                    field: "london_keep_offset_bits",
                    ..
                })
            ));
        }

        // Registered, the load sees the config; the pilot plays bounded games.
        let mut registry = D9PilotRegistry::new();
        registry
            .register_certified_export(config.clone(), &export)
            .unwrap();
        let pilot = registry.load_checkpoint(&pin, &config).unwrap();
        let mut negative_zero = config.clone();
        negative_zero.london_keep_offset_bits = 0x8000_0000;
        assert!(registry.load_checkpoint(&pin, &negative_zero).is_err());
        let decks = [
            crate::cube_seat_v1::canonical_deck(&deck("Burn")),
            crate::cube_seat_v1::canonical_deck(&deck("Elves")),
        ];
        for seats in [[0, 7], [7, 0]] {
            let spec = AttemptSpec {
                decks: [&decks[0], &decks[1]],
                seats,
                episode: 1,
                env_seed: 0x0d9_0008,
                action_seed: 0x0d9_0009,
            };
            let outcome = pilot.play_sampled(&spec, &caps(25));
            assert_eq!(outcome.end, GameEnd::DecisionCap);
            assert_eq!(outcome.first_player_seat, Some(seats[0]));
            assert_conserved(&outcome.pilot_sample.unwrap(), 25);
        }
    });
}

/// The FlatV9 episode a D9 attempt plays is M3's Cube contract.
#[test]
fn d9_episode_is_m3s_cube_contract() {
    let request = request(0x0d9_000a, [0, 1], caps(16_384), false);
    let episode = cube_d9_collector_v1::episode_for_test_v1(&request, 0);
    assert!(episode.flat_v9 && episode.cube_flat_action_contract);
    assert_eq!(episode.deck_format, Some(Limited40V1));
    assert_eq!(episode.opening, Some(PauperOpeningV1::LondonV1));
    assert_eq!(
        episode.mulligan_modes,
        Some([PauperMulliganModeV1::Learned; 2])
    );
    assert_eq!(
        episode.priority_windows,
        Some([crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1; 2])
    );
    assert_eq!(episode.london_keep_offset, None);
    assert_eq!(episode.seed, request.env_seed);
    assert_eq!(
        (episode.max_physical_decisions, episode.max_policy_steps),
        (16_384, 32_768)
    );
    assert_eq!(episode.max_stack_objects, Some(128));
    assert!(episode.opponent.is_none() && episode.reset.is_none() && !episode.postboard);
    episode.configurations().unwrap();
}

/// What a reset with `starter` on the play proves under either hand rule.
fn proved(starter: usize, by_name: bool) -> FastSessionResetProof {
    FastSessionResetProof {
        first_player_seat: starter,
        hand_knowledge_by_name_v2: by_name,
        hand_departures_by_name_v1: false,
    }
}

/// Two Forest decks. They reveal nothing, so both hand rules play them alike.
fn forest_request(
    seed: u64,
    seats: [usize; 2],
    caps: GameCaps,
    sampled: bool,
) -> FastSessionRequest {
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    FastSessionRequest {
        decks: [vec![forest; 40], vec![forest; 40]],
        ..request(seed, seats, caps, sampled)
    }
}

fn pilot() -> D9GamePilot<M2FastSessionCollectorV1> {
    let config =
        D9PilotConfig::for_compiled_kernel(fixture_pin(), D9DecodingMode::SampleTemp1Wide, 0.0);
    D9GamePilot::new(config, collector()).unwrap()
}

/// Gives `play` the attempt that `request` describes.
fn attempt<T>(request: &FastSessionRequest, play: impl FnOnce(&AttemptSpec<'_>) -> T) -> T {
    let decks = [0, 1].map(|i| crate::cube_seat_v1::canonical_deck(&request.decks[i]));
    play(&AttemptSpec {
        decks: [&decks[0], &decks[1]],
        seats: request.seats,
        episode: request.episode,
        env_seed: request.env_seed,
        action_seed: request.action_seed,
    })
}

/// Plays `request` by name through the D9 adapter.
fn play_by_name(
    pilot: &D9GamePilot<M2FastSessionCollectorV1>,
    request: &FastSessionRequest,
) -> (AttemptOutcome, Option<FastSessionResetProof>) {
    attempt(request, |spec| {
        pilot.play_by_name_with_proof(spec, &request.caps, request.sample_pilot_path)
    })
}

/// The by-name result of `request`, whose status must fit its outcome.
fn by_name_result<C: ByNameFastSessionCollector>(
    pilot: &D9GamePilot<C>,
    request: &FastSessionRequest,
) -> Result<(AttemptOutcome, ByNameReset), String> {
    let (outcome, status) = attempt(request, |spec| {
        pilot.play_by_name(spec, &request.caps, request.sample_pilot_path)
    })?;
    status.check(&outcome, request.seats)?;
    Ok((outcome, status))
}

/// By-name play changes one field of the episode. The caller holds its proof
/// from the reset on, so even a panic after the last decision keeps it.
#[test]
fn issue1342_d9_by_name_changes_one_field_and_a_late_panic_keeps_its_proof() {
    on_engine_stack(|| {
        let pilot = pilot();
        let request = forest_request(0x0d9_1342, [3, 6], caps(16_384), false);
        let legacy = cube_d9_collector_v1::episode_for_test_v1(&request, 0);
        assert!(!legacy.hand_knowledge_by_name_v2);
        let (send, receive) = std::sync::mpsc::channel();
        cube_d9_collector_v1::NEXT_TRAJECTORY_FOR_TEST_V1.set(Some(send));
        let (played, proof) = play_by_name(&pilot, &request);
        assert!(matches!(played.end, GameEnd::Natural { .. }), "{played:?}");
        assert_eq!(proof, Some(proved(3, true)));
        let game = receive.try_recv().expect("by-name D9 trajectory");
        let by_name = ExpandedEpisodeV1 {
            hand_knowledge_by_name_v2: true,
            ..legacy
        };
        assert_eq!(game.episode, by_name);

        // The same game, whose trajectory nobody takes: the collector panics.
        let (send, receive) = std::sync::mpsc::channel();
        drop(receive);
        cube_d9_collector_v1::NEXT_TRAJECTORY_FOR_TEST_V1.set(Some(send));
        let (panicked, proof) = play_by_name(&pilot, &request);
        assert!(
            matches!(panicked.end, GameEnd::Panic { .. }),
            "{panicked:?}"
        );
        assert_eq!(panicked.decisions, played.decisions);
        assert_eq!(panicked.first_player_seat, Some(3));
        assert_eq!(proof, Some(proved(3, true)));
    });
}

/// Real attempts under either rule prove the session's own starter and hand
/// rules, and the same request plays the same game.
#[test]
fn issue1342_d9_attempts_prove_their_own_reset_for_both_starters() {
    on_engine_stack(|| {
        let collector = collector();
        let seats = [3, 6];
        for (starting, sampled) in [(0u8, false), (0, true), (1, false), (1, true)] {
            let request = forest_request(0x0d9_1343, seats, caps(40), sampled);
            let episode = cube_d9_collector_v1::episode_for_test_v1(&request, starting);
            let session = episode_session_for_test_v1(&episode).unwrap();
            let starter = seats[session.game_state().starting_player.index()];
            assert_eq!(starter, seats[usize::from(starting)]);
            let play = |by_name| {
                let mut proof = None;
                let outcome = collector.play_hand_rule_v1(&request, starting, by_name, &mut proof);
                assert_eq!(proof, Some(proved(starter, by_name)));
                outcome
            };
            let by_name = play(true);
            let FastSessionOutcome::Finished {
                decisions,
                end,
                first_player_seat,
                pilot_sample,
                ..
            } = &by_name
            else {
                panic!("starter {starting}: unexpected refusal {by_name:?}");
            };
            assert_eq!((*decisions, end), (40, &GameEnd::DecisionCap));
            assert_eq!(*first_player_seat, Some(starter));
            assert_eq!(pilot_sample.is_some(), sampled);
            assert_eq!(play(true), by_name);
            // Nothing is revealed here, so legacy play reports the same.
            assert_eq!(play(false), by_name);
            assert_eq!(collector.play_v1(&request, starting), by_name);
        }
    });
}

/// A stop after the reset keeps the proof and the starter, even before the
/// first decision. An attempt without a reset has neither.
#[test]
fn issue1342_d9_stops_after_the_reset_keep_its_proof() {
    on_engine_stack(|| {
        const REFUSED: u64 = 0x0d9_1344;
        const SEED: u64 = 0x0d9_1345;
        encoder_refusal_voids_v1::inject_refusal_for_test_v1(
            REFUSED,
            3,
            FlatDecisionErrorV2::UnsupportedVisibleObservation,
        );
        let pilot = pilot();
        for sampled in [false, true] {
            let mut short = request(SEED, [2, 5], caps(16_384), sampled);
            short.decks[0].pop();
            for (request, decisions, starter, stop) in [
                (
                    request(REFUSED, [2, 5], caps(16_384), sampled),
                    3,
                    Some(2),
                    "terminal:encoder_refusal:UnsupportedVisibleObservation",
                ),
                (
                    request(SEED, [5, 2], caps(0), sampled),
                    0,
                    Some(5),
                    "decision_cap",
                ),
                (
                    request(SEED, [2, 2], caps(16_384), sampled),
                    0,
                    None,
                    "session_error:d9_request_refused",
                ),
                (short, 0, None, "session_error:d9_collector_error"),
            ] {
                let (outcome, proof) = play_by_name(&pilot, &request);
                assert_eq!(
                    crate::cube_pod_runner_v1::stop_kind(&outcome.end).as_deref(),
                    Some(stop)
                );
                assert_eq!(
                    (outcome.decisions, outcome.first_player_seat),
                    (decisions, starter),
                    "{stop}"
                );
                assert_eq!(proof, starter.map(|seat| proved(seat, true)), "{stop}");
            }
        }
    });
}

/// Every fact of the proof is read from the session that the reset returned,
/// never from what was requested.
#[test]
fn issue1342_d9_proof_reports_the_session_not_the_request() {
    on_engine_stack(|| {
        let request = forest_request(0x0d9_1346, [3, 6], caps(40), false);
        let episode = cube_d9_collector_v1::episode_for_test_v1(&request, 0);
        let mut session = episode_session_for_test_v1(&episode).unwrap();
        for (starting, knowledge, departures) in
            [(1, true, false), (1, false, true), (0, true, true)]
        {
            let state = session.kernel_search_state_mut_for_test_v1();
            state.starting_player = PlayerId(starting);
            state.hand_knowledge_by_name_v2 = knowledge;
            state.hand_departures_by_name_v1 = departures;
            assert_eq!(
                cube_d9_collector_v1::reset_proof_for_test_v1(&request, &session),
                Some(FastSessionResetProof {
                    first_player_seat: request.seats[usize::from(starting)],
                    hand_knowledge_by_name_v2: knowledge,
                    hand_departures_by_name_v1: departures,
                })
            );
        }
    });
}

/// A real by-name attempt is confirmed for either seat order once its reset
/// returned a game. That holds with or without a winner, before the first
/// decision and for a panic after the last. Without a game it is unconfirmed.
#[test]
fn issue1342_d9_by_name_status_follows_the_real_reset() {
    use ByNameReset::{ConfirmedByNameV2, Unconfirmed};
    on_engine_stack(|| {
        const SEED: u64 = 0x0d9_1342;
        let pilot = pilot();
        let cut = |max_physical_decisions| GameCaps {
            max_physical_decisions,
            ..caps(16_384)
        };
        for (seats, sampled) in [
            ([3, 6], false),
            ([3, 6], true),
            ([6, 3], false),
            ([6, 3], true),
        ] {
            let forests = |seats, caps| forest_request(SEED, seats, caps, sampled);
            let mut short = forests(seats, caps(40));
            short.decks[1].pop();
            for (request, stop, expected) in [
                (forests(seats, caps(16_384)), None, ConfirmedByNameV2),
                (
                    forests(seats, caps(40)),
                    Some("decision_cap"),
                    ConfirmedByNameV2,
                ),
                (
                    forests(seats, cut(30)),
                    Some("terminal:decision_cap"),
                    ConfirmedByNameV2,
                ),
                (
                    forests(seats, caps(0)),
                    Some("decision_cap"),
                    ConfirmedByNameV2,
                ),
                (
                    forests([seats[0]; 2], caps(40)),
                    Some("session_error:d9_request_refused"),
                    Unconfirmed,
                ),
                // A limit of zero is refused before the deal.
                (
                    forests(seats, cut(0)),
                    Some("session_error:d9_collector_error"),
                    Unconfirmed,
                ),
                (short, Some("session_error:d9_collector_error"), Unconfirmed),
            ] {
                let (outcome, status) = by_name_result(&pilot, &request).unwrap();
                assert_eq!(status, expected, "{outcome:?}");
                assert_eq!(
                    crate::cube_pod_runner_v1::stop_kind(&outcome.end).as_deref(),
                    stop
                );
                let started = expected == ConfirmedByNameV2;
                assert_eq!(outcome.first_player_seat, started.then_some(seats[0]));
                assert_eq!(
                    outcome.decisions > 0,
                    started && request.caps.max_decisions > 0,
                    "{outcome:?}"
                );
                if started {
                    assert_eq!(outcome.pilot_sample.is_some(), sampled);
                }
                if let GameEnd::Natural { winner_seat, .. } = outcome.end {
                    assert!(winner_seat.is_some(), "a Forest deckout has a winner");
                }
            }
        }

        // Nobody takes this trajectory, so the collector panics after the last
        // decision.
        let (send, receive) = std::sync::mpsc::channel();
        drop(receive);
        cube_d9_collector_v1::NEXT_TRAJECTORY_FOR_TEST_V1.set(Some(send));
        let request = forest_request(SEED, [3, 6], caps(16_384), true);
        let (outcome, status) = by_name_result(&pilot, &request).unwrap();
        assert!(matches!(outcome.end, GameEnd::Panic { .. }), "{outcome:?}");
        assert_eq!(status, ConfirmedByNameV2);
        assert!(outcome.decisions > 0);
        assert_eq!(
            (outcome.first_player_seat, outcome.last_acting_seat),
            (Some(3), None)
        );
    });
}

/// A deal over the work bound gives no game. A game that crosses the bound
/// after its deal, before its first decision, is proven, so it is confirmed,
/// although its outcome alone would also fit a deal over the bound.
#[test]
fn issue1342_d9_work_bound_before_the_first_decision_is_confirmed() {
    use crate::step_bound_v1::{steps_since_decision_v1, with_bound_v1};
    on_engine_stack(|| {
        const SEED: u64 = 0x0d9_1347;
        let pilot = pilot();
        for sampled in [false, true] {
            let request = forest_request(SEED, [2, 5], caps(16_384), sampled);
            let deal = crate::rl::build_deck_pair_state_with_starting_player_v1(
                SEED,
                &request.decks[0],
                &request.decks[1],
                PlayerId::P0,
            )
            .unwrap();
            let dealt = steps_since_decision_v1(&deal);
            let play = |bound| with_bound_v1(bound, || by_name_result(&pilot, &request).unwrap());

            let (outcome, status) = play(dealt - 1);
            assert!(
                matches!(&outcome.end, GameEnd::SessionError { code, .. }
                    if code == D9_COLLECTOR_ERROR_CODE),
                "{outcome:?}"
            );
            assert_eq!(status, ByNameReset::Unconfirmed);

            let (outcome, status) = play(dealt);
            assert_eq!(status, ByNameReset::ConfirmedByNameV2, "{outcome:?}");
            assert_eq!((outcome.decisions, outcome.first_player_seat), (0, Some(2)));
            ByNameReset::OpeningWorkBound
                .check(&outcome, request.seats)
                .unwrap();
        }
    });
}

/// Answers by-name requests with play by copy.
struct ByCopy(M2FastSessionCollectorV1);

impl FastSessionCollector for ByCopy {
    fn pin(&self) -> &PilotPin {
        self.0.pin()
    }

    fn play_attempt(&self, request: &FastSessionRequest) -> FastSessionOutcome {
        self.0.play_attempt(request)
    }
}

impl ByNameFastSessionCollector for ByCopy {
    fn play_attempt_by_name(
        &self,
        request: &FastSessionRequest,
        proof: &mut Option<FastSessionResetProof>,
    ) -> FastSessionOutcome {
        self.0.play_hand_rule_v1(request, 0, false, proof)
    }
}

/// Duress shows P0 a hand of Islands, and later P1 plays or discards an Island
/// that P0 never saw. By copy P0 still knows every Island it saw, by name one
/// fewer. Only the game that was played by name has a status.
#[test]
fn issue1342_d9_by_name_status_tells_the_hand_rules_apart() {
    on_engine_stack(|| {
        let id = |name| crate::card_def::card_id_by_name(name).unwrap();
        let mut duress = vec![id("Swamp"); 36];
        duress.extend([id("Duress"); 4]);
        let islands = vec![id("Island"); 40];
        let by_name = pilot();
        let by_copy = D9GamePilot::new(by_name.config().clone(), ByCopy(collector())).unwrap();
        // The deal and the choices decide when P0 sees the hand, so try a few.
        let parted = (0..8).any(|deal| {
            let request = FastSessionRequest {
                decks: [duress.clone(), islands.clone()],
                ..request(0x0d9_1348 + deal, [3, 6], caps(16_384), false)
            };
            let play = |by_name_play: bool| {
                let (send, receive) = std::sync::mpsc::channel();
                cube_d9_collector_v1::NEXT_TRAJECTORY_FOR_TEST_V1.set(Some(send));
                let result = if by_name_play {
                    by_name_result(&by_name, &request)
                } else {
                    by_name_result(&by_copy, &request)
                };
                let game = receive.try_recv().expect("the game ends naturally");
                assert_eq!(game.episode.hand_knowledge_by_name_v2, by_name_play);
                (result, game.decisions)
            };
            let (result, name) = play(true);
            assert_eq!(result.unwrap().1, ByNameReset::ConfirmedByNameV2);
            let (result, copy) = play(false);
            assert_eq!(
                result.unwrap_err(),
                format!(
                    "the reset selected another hand rule: {:?}",
                    proved(3, false)
                )
            );
            // Up to here both games are the same, so only P0's knowledge can
            // differ.
            let Some((name, copy)) = name.iter().zip(&copy).find(|(name, copy)| name != copy)
            else {
                return false;
            };
            assert_eq!((name.actor, copy.actor), (0, 0));
            assert!(copy.tensor.object_card_ids.len() > name.tensor.object_card_ids.len());
            true
        });
        assert!(parted, "no unseen Island left a hand that P0 had seen");
    });
}
