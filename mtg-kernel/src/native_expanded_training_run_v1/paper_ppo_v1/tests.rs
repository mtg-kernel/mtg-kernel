use super::*;
use crate::policy_surface_v5::CombatDecisionsV1::{Legacy, Xmage};
use schedule::{Arm, Role, GAMES, SCHEMA};

const FIRST: u64 = 6278848755936677;
const FIRST_ENTITIES: &str = "ae7182a245e1f4cbde03c00aff88084a5c8a90d5ea81abd61d544448b780bceb";
const FIRST_NET8: &str = "039e4607883ce1f88daa6bd7c8cd7d3981fdfa8132b93f414e063c0a65d869f5";

fn first() -> Config {
    Config {
        schema: SCHEMA.into(),
        width: 2,
        arm: Arm::Entities,
        job: Job::Training {
            training_seed: FIRST,
            block: 1,
        },
        schedule_sha256: FIRST_ENTITIES.into(),
    }
}

#[test]
fn python_schedule_and_native_seats_agree_across_the_old_cap() {
    let mut config = first();
    let entries = config.checked().unwrap();
    assert_eq!(entries.len(), 1620);
    for (role, count) in [
        (Role::Current, 486),
        (Role::Previous, 810),
        (Role::G115, 324),
    ] {
        assert_eq!(entries.iter().filter(|e| e.opponent == role).count(), count);
    }
    for pair in entries.chunks_exact(2) {
        assert_eq!(pair[0].episode.seed, pair[1].episode.seed);
        for (seat, entry) in pair.iter().enumerate() {
            assert_eq!(entry.role(seat as u8), Role::Current);
            assert_eq!(entry.combat[seat], Xmage);
            assert_eq!(
                entry.combat[1 - seat],
                if entry.opponent == Role::G115 {
                    Legacy
                } else {
                    Xmage
                }
            );
        }
    }
    config.arm = Arm::Net8;
    assert!(config.checked().is_err());
    config.schedule_sha256 = FIRST_NET8.into();
    assert!(config
        .checked()
        .unwrap()
        .iter()
        .all(|e| e.combat == [Legacy; 2]));
    config.arm = Arm::Entities;
    config.job = Job::Training {
        training_seed: 7080581805029584,
        block: 50,
    };
    config.schedule_sha256 =
        "90a0434ff6f0aa3354466bcebe2089faaebb60b3a1206bb3487006aea2f061ac".into();
    assert_eq!(config.checked().unwrap().len(), GAMES);
    config.job = Job::Development {
        opponent: Role::Basilisk2,
        seat: 1,
    };
    config.schedule_sha256 =
        "6a4bf9adea8685e07a911f4c47bc93c1c19c417329840ca7e5cd6e19d81d02cf".into();
    let dev = config.checked().unwrap();
    assert_eq!(dev.len(), 972);
    assert!(dev.iter().all(|e| e.combat == [Legacy, Xmage]));
}

fn packet(message: serde_json::Value) -> Vec<u8> {
    let data = serde_json::to_vec(&message).unwrap();
    let mut bytes = (data.len() as u32).to_le_bytes().to_vec();
    bytes.extend(data);
    bytes
}

#[test]
fn first_views_have_complete_live_rows_and_stale_replies_stop_the_block() {
    for (arm, digest) in [("entities", FIRST_ENTITIES), ("net8", FIRST_NET8)] {
        let mut request = packet(serde_json::json!({
            "schema":SCHEMA,"arm":arm,"width":4,"schedule_sha256":digest,
            "job":{"kind":"training","training_seed":FIRST,"block":1}
        }));
        let mut output = Vec::new();
        serve(&request[..], &mut output, true).unwrap();
        let mut rest = &output[..];
        let header: serde_json::Value = wire::read(&mut rest).unwrap();
        assert_eq!(header["round"], 0);
        assert_eq!(header["bytes"], rest.len());
        let rows = header["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r["actions"].as_u64().unwrap() > 0));
        request.extend(packet(
            serde_json::json!({"request_sha256":"stale","scores":[]}),
        ));
        let mut retry = Vec::new();
        assert!(serve(&request[..], &mut retry, false)
            .unwrap_err()
            .contains("stale"));
        assert_eq!(retry, output);
    }
}

fn results(n: usize) -> Vec<Option<ResultRow>> {
    (0..n)
        .map(|i| {
            Some(ResultRow {
                receipt: GameReceipt {
                    opening: OpeningReceiptV1 {
                        episode_sha256: String::new(),
                        deal_seed: i as u64,
                        starting_player: 0,
                        learner_seat: (i % 2) as u8,
                        deal_sha256: String::new(),
                    },
                    steps: [1; 2],
                    decisions: [1; 2],
                    reward: if i < 1024 { 1 } else { -1 },
                },
                values: vec![0.0],
            })
        })
        .collect()
}

#[test]
fn synthetic_empty_library_binds_terminal_to_each_learner_seat() {
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;
    for actor in [PlayerId::P0, PlayerId::P1] {
        for learner in 0..=1 {
            let mut state = ready_state_for(actor);
            put(&mut state, actor, "Forest", Zone::Hand);
            let mut session = FastActorSessionV1::from_v3_fixture_state(state);
            session.enable_hand_knowledge_by_name_v2().unwrap();
            let mut modes = [Legacy; 2];
            modes[usize::from(learner)] = Xmage;
            session.set_combat_decisions_by_player_v1(modes).unwrap();
            let mut game = Game {
                ordinal: 0,
                session,
                rng: paired_policy_seeds_v1(1).map(SplitMix64::seed),
                receipt: GameReceipt {
                    opening: OpeningReceiptV1 {
                        episode_sha256: String::new(),
                        deal_seed: 1,
                        starting_player: actor.0,
                        learner_seat: learner,
                        deal_sha256: String::new(),
                    },
                    steps: [0; 2],
                    decisions: [0; 2],
                    reward: 0,
                },
                values: Vec::new(),
            };
            let mut sampler = WideCategoricalScratchV1::default();
            let first = game.decision().unwrap();
            assert_eq!(seat(first), actor.0);
            assert!(game
                .answer(
                    Score {
                        logits: vec![],
                        value: 0.25
                    },
                    &mut sampler
                )
                .is_err());
            assert_eq!(game.receipt.steps, [0; 2]);
            for _ in 0..16 {
                let current = game.decision().unwrap();
                let score = Score {
                    logits: vec![0.; current.legal_action_count as usize],
                    value: 0.25,
                };
                if game.answer(score, &mut sampler).unwrap().1 {
                    break;
                }
            }
            // The other player loses on their first draw.
            assert!(matches!(
                game.session.current_response(),
                FastActorResponseV1::Terminal(_)
            ));
            assert_eq!(game.receipt.reward, if learner == actor.0 { 1 } else { -1 });
            assert!(game.receipt.steps[actor.index()] > 0);
            assert_eq!(
                game.receipt.decisions[usize::from(learner)],
                game.values.len() as u64
            );
        }
    }
}

#[test]
fn one_normalization_across_1620_and_none_on_development_or_failure() {
    let job = first().job;
    assert!(finish(job, results(1024)).is_err());
    let mut missing = results(GAMES);
    missing[1024] = None;
    assert!(finish(job, missing).is_err());
    let mut incomplete = results(GAMES);
    incomplete[0].as_mut().unwrap().values.clear();
    assert!(finish(job, incomplete).is_err());
    let (games, targets) = finish(job, results(GAMES)).unwrap();
    assert_eq!(games.len(), GAMES);
    assert_eq!(targets.len(), GAMES);
    assert_eq!(targets[1023][1], 1.0);
    assert_eq!(targets[1024][1], -1.0);
    assert!(targets[1023][0] > 0.0 && targets[1024][0] < 0.0);
    assert!(targets.iter().map(|t| f64::from(t[0])).sum::<f64>().abs() < 0.01);
    let dev = Job::Development {
        opponent: Role::Basilisk2,
        seat: 0,
    };
    assert!(finish(dev, results(972)).unwrap().1.is_empty());
}
