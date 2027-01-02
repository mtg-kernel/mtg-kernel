//! Two synthetic prefixes only. Neither reaching the witness nor replaying it
//! establishes a terminal outcome.

mod pool_binding;
mod stop_sources;

use super::super::super::uniform_selector_tests::flat_v9_policy;
use super::*;
use crate::inference_cache_v1::{observation_digest_v1, ForwardPathV1};
use crate::native_flat_tensorizer_v9::encoded_decision_view_v9;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
use crate::rl_session::{RlSessionError, RlSessionErrorCode};
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V9;

// Invented group assignments. Both seats must use UR, with no free plays
// before the first land. The last four rows are the only nonbasic lands.
const NAMES: [&str; 50] = [
    "Lightning Bolt",
    "Chain Lightning",
    "Firebolt",
    "Flame Slash",
    "Monastery Swiftspear",
    "Burst Lightning",
    "Fiery Temper",
    "Fireblast",
    "Lava Dart",
    "Guttersnipe",
    "Masked Meower",
    "Voldaren Epicure",
    "Highway Robbery",
    "Red Elemental Blast",
    "Grab the Prize",
    "Faithless Looting",
    "Cast into the Fire",
    "Goblin Bushwhacker",
    "Goblin Tomb Raider",
    "Clockwork Percussionist",
    "Experimental Synthesizer",
    "Galvanic Blast",
    "End the Festivities",
    "Reckless Impulse",
    "Rally at the Hornburg",
    "Hydroblast",
    "Deep Analysis",
    "Delver of Secrets",
    "The Modern Age",
    "Cryptic Serpent",
    "Myr Enforcer",
    "Thoughtcast",
    "Tolarian Terror",
    "Preordain",
    "Annul",
    "Envelop",
    "Force Spike",
    "Spell Pierce",
    "Steel Sabotage",
    "Relic of Progenitus",
    "Blue Elemental Blast",
    "Pyroblast",
    "Counterspell",
    "Brainstorm",
    "Sol Ring",
    "Expedition Map",
    "Great Furnace",
    "Twisted Landscape",
    "Urza's Tower",
    "Urza's Mine",
];

fn fixture_pool() -> CubePoolV1 {
    let cards = NAMES.map(|name| json!({"name": name, "group": "Izzet"}));
    let pool = cube_pool_v1(
        &json!({"schema": "cube_list/v1", "cards": cards.as_slice()}),
        &empty_gaps(),
        &BTreeSet::new(),
        &build_lookup,
    )
    .unwrap();
    let id = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let basics = ["Plains", "Island", "Swamp", "Mountain", "Forest"].map(id);
    assert_eq!(pool.basics, basics);
    let mut seen = BTreeSet::from(pool.basics);
    assert_eq!(seen.len(), 5);
    assert_eq!(pool.cards.len(), NAMES.len());
    for (i, card) in pool.cards.iter().enumerate() {
        assert_eq!(card.name, NAMES[i]);
        assert_eq!(
            (card.id, card.colours, card.land),
            (id(NAMES[i]), 0b01010, i >= 46)
        );
        assert!(seen.insert(card.id));
    }
    pool
}

fn deal(pool: &CubePoolV1, seed: AdmittedSeed) -> [ExpandedDeckListV1; 2] {
    let pair = deal_pair_v1(pool, seed).unwrap();
    let seed = seed.get();
    check_deal_v1(pool, &pair).unwrap();
    [0_usize, 1].map(|seat| {
        let deck = &pair[seat];
        assert_eq!((deck.spells.len(), deck.lands.len()), (23, 2));
        assert_eq!(deck.basics, [0, 8, 0, 7, 0]);
        let list = deck_list(deck, pool, seed, seat);
        assert_eq!(list.label, format!("cube-{seed:016x}-s{seat}-UR"));
        assert_eq!(list.mainboard.len(), 40);
        assert!(list.sideboard.is_empty());
        list
    })
}

fn predeal(pool: &CubePoolV1) -> [Value; 2] {
    [0_u64, 1].map(|index| {
        let seed = u64::MAX.wrapping_add(index);
        let lists = deal(pool, open_seed_v1(seed));
        json!({"profile": "cube-hand/v2", "index": index, "episode": {
            "id": format!("cube-census-{seed:016x}"),
            "seed": seed, "starting_player": seed & 1, "learner_seat": 0,
            "registered": lists, "selected": lists, "postboard": false,
            "max_physical_decisions": MAX_PHYSICAL_DECISIONS,
            "max_policy_steps": MAX_POLICY_STEPS,
            "opening": "london-v1", "mulligan_modes": ["learned", "learned"],
            "deck_format": "limited40-v1",
            "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
            "cube_flat_action_contract": true, "flat_v9": true,
            "hand_knowledge_by_name_v2": true
        }})
    })
}

// Finish validating both inputs before either reset can advance to London.
fn prepare(
    pool: &CubePoolV1,
    cases: &[Value; 2],
    policy: &FrozenPlayPolicyV1,
) -> Result<Vec<(u64, FastActorSessionV1)>, String> {
    prepare_counted(pool, cases, policy, &mut 0)
}

fn prepare_counted(
    pool: &CubePoolV1,
    cases: &[Value; 2],
    policy: &FrozenPlayPolicyV1,
    reset_attempts: &mut usize,
) -> Result<Vec<(u64, FastActorSessionV1)>, String> {
    let mut checked = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let seed = [u64::MAX, 0][i];
        let e: ExpandedEpisodeV1 = serde_json::from_value(case["episode"].clone()).map_err(err)?;
        ensure(
            case["profile"] == "cube-hand/v2"
                && e.hand_knowledge_by_name_v2
                && e.cube_flat_action_contract
                && e.flat_v9
                && e.deck_format == Some(Limited40V1)
                && e.priority_windows == Some([EngineWindowsV1; 2])
                && e.opening == Some(PauperOpeningV1::LondonV1)
                && e.mulligan_modes == Some([PauperMulliganModeV1::Learned; 2])
                && e.max_physical_decisions == 100_000
                && e.max_policy_steps == 200_000
                && e.max_stack_objects.is_none()
                && e.runtime_rules.is_none()
                && e.opponent.is_none()
                && e.london_keep_offset.is_none()
                && policy.feature_identity_v1() == FRESH_FEATURE_IDENTITY_V9,
            "profile",
        )?;
        let expected = deal(pool, open_seed_v1(seed));
        ensure(
            case["index"].as_u64() == Some(i as u64)
                && e.id == format!("cube-census-{seed:016x}")
                && e.seed == seed
                && e.starting_player == (seed & 1) as u8
                && e.learner_seat == 0
                && !e.postboard
                && e.registered == expected
                && e.selected == expected,
            "deal",
        )?;
        require_opening_feature_identity_v1(&e, &[Some(policy)])?;
        let configs = e.configurations()?;
        checked.push((e, configs));
    }
    checked
        .into_iter()
        .map(|(e, configs)| {
            *reset_attempts += 1;
            let session = episode_session_v1(&e, &configs)?;
            let state = session.game_state();
            assert!(session.is_cube_v1() && session.pauper_london_pending_v1());
            assert_eq!(session.pauper_london_modes_v1(), e.mulligan_modes);
            assert_eq!(state.starting_player, PlayerId(e.starting_player));
            assert!(state.hand_knowledge_by_name_v2 && !state.hand_departures_by_name_v1);
            assert_eq!(state.flat_v9_history_v1.as_ref().unwrap().turn_sequence, 0);
            // The engine-window reset shuffles the sorted lists in seat order.
            let mut shuffle = SplitMix64::seed(e.seed);
            for (player, list) in state.players.iter().zip(&e.selected) {
                assert_eq!(player.hand.len(), 7);
                let ids: Vec<_> = player
                    .hand
                    .iter()
                    .chain(&player.library)
                    .map(|&object| state.objects.get(object).card_def)
                    .collect();
                assert_eq!(ids, crate::rl::shuffled(&list.mainboard, &mut shuffle));
            }
            Ok((e.seed, session))
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
struct Pick {
    decision: FastActorDecisionV1,
    observation_digest: String,
    pairs: Vec<i64>,
    logit_bits: Vec<u32>,
    value_bits: u32,
    word: u64,
    ordinal: u32,
}

#[derive(Debug)]
struct Prefix {
    selected: Vec<Pick>,
    stepped: u64,
    step_error: Option<RlSessionError>,
}

// Stop after the first real choice following a forced engine window.
// The negative replay presents a stale step at that choice, after scoring.
fn prefix(
    base: &FrozenPlayPolicyV1,
    seed: u64,
    mut session: FastActorSessionV1,
    stale: bool,
) -> Prefix {
    let mut policy = base.fork_for_collection_v3().unwrap();
    policy.reset_sampling_v1(paired_policy_seeds_v1(seed));
    assert_eq!(policy.feature_identity_v1(), FRESH_FEATURE_IDENTITY_V9);
    assert!(policy.uniform_selection_counts_v1().is_none());
    let mut paired = SplitMix64::seed(seed ^ 0x5041_4952_504f_4c31);
    let mut actors = [paired.next_u64(), paired.next_u64()].map(SplitMix64::seed);
    let mut uniform = SplitMix64::seed(seed ^ UNIFORM_STREAM);
    let mut selected = Vec::new();
    let mut scored = [0_u32; 2];
    let mut forced = false;
    for _ in 0..64 {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            panic!("unexpected terminal before witness, seed {seed}, prefix {selected:?}");
        };
        assert_eq!(d.step, selected.len() as u64);
        let observation = session.flat_policy_observation_raw_v4(d).unwrap();
        let surface = &observation.projection.surface.surface_context;
        assert_eq!(surface.engine_priority_version, Some(1));
        if !forced && !session.pauper_london_pending_v1() {
            let opening = session.pauper_opening_record_v1().unwrap();
            let counts = opening
                .seats
                .each_ref()
                .map(|s| s.exposed_pregame_decisions);
            assert!(counts.iter().all(|&count| count > 0));
            assert_eq!(counts, scored);
            let history = session.game_state().flat_v9_history_v1.as_ref().unwrap();
            assert_eq!(history.turn_sequence, 1);
            assert_eq!(
                history.current_active,
                Some(session.game_state().starting_player)
            );
            assert_eq!(d.legal_action_count, 1);
            forced = true;
        }

        let (_, scores, tensor) = policy
            .select_with_training_tensor_offset_typed_v4(&session, None)
            .unwrap_or_else(|error| panic!("{error:?} at {d:?}, seed {seed}, prefix {selected:?}"));
        assert_eq!(scores.logits.len(), d.legal_action_count as usize);
        let actor = usize::from(d.acting_player == PlayerSeatV1::P1);
        scored[actor] += 1;
        actors[actor].next_u64();
        assert_eq!(
            policy.sampling_stream_snapshot_for_test_v1(),
            serde_json::to_vec(&actors).unwrap()
        );
        let pairs = policy.last_scored_pairing_v8().unwrap().to_vec();
        let digest = policy.last_observation_digest_v1().unwrap();
        let (_, expected, expected_pairs) =
            crate::flat_policy_v6::tests::v9_tensors_v1(&session).unwrap();
        assert_eq!(tensor.common, expected);
        assert_eq!(pairs, expected_pairs);
        let view = encoded_decision_view_v9(&expected, &expected_pairs);
        assert_eq!(
            digest,
            observation_digest_v1(ForwardPathV1::TransferV9, &view)
        );

        let word = uniform.next_u64();
        let ordinal = (word % u64::from(d.legal_action_count)) as u32;
        selected.push(Pick {
            decision: d,
            observation_digest: digest,
            pairs,
            logit_bits: scores.logits.into_iter().map(f32::to_bits).collect(),
            value_bits: scores.value.to_bits(),
            word,
            ordinal,
        });
        let choice = forced && d.legal_action_count > 1;
        let step = d.step - u64::from(stale && choice);
        let result = session.step(d.episode_id, step, ordinal);
        assert!(!matches!(result, Ok(FastActorResponseV1::Terminal(_))));
        if choice || result.is_err() {
            return Prefix {
                selected,
                stepped: session.policy_step_count(),
                step_error: result.err(),
            };
        }
    }
    panic!("no forced window followed by a choice, seed {seed}, prefix {selected:?}");
}

#[test]
fn issue1342_by_name_uniform_scored_prefix() {
    let pool = fixture_pool();
    let policy = flat_v9_policy();
    assert!(policy.training_model_v3().is_v9_cube_v1());
    let cases = predeal(&pool);
    let rejection = |input: &[Value; 2]| prepare(&pool, input, &policy).err();
    // Swap both physical lists while keeping every label and count intact.
    let mut altered = cases.clone();
    for field in ["registered", "selected"] {
        for seat in [0_usize, 1] {
            altered[1]["episode"][field][seat]["mainboard"] =
                cases[1]["episode"][field][1 - seat]["mainboard"].clone();
        }
    }
    assert_eq!(rejection(&altered).as_deref(), Some("deal"));
    let mut altered = cases.clone();
    altered[1]["profile"] = json!("cube-hand/v1");
    assert_eq!(rejection(&altered).as_deref(), Some("profile"));
    let last = altered[1].as_object_mut().unwrap();
    last.remove("profile").unwrap();
    assert_eq!(rejection(&altered).as_deref(), Some("profile"));
    let mut altered = cases.clone();
    let key = "hand_knowledge_by_name_v2";
    let episode = altered[1]["episode"].as_object_mut().unwrap();
    episode.remove(key).unwrap();
    assert_eq!(rejection(&altered).as_deref(), Some("profile"));
    for invalid in [json!(false), json!(1), json!("true"), Value::Null] {
        altered[1]["episode"][key] = invalid;
        // A local profile check must not hide a permissive native deserializer.
        let decoded = serde_json::from_value::<ExpandedEpisodeV1>(altered[1]["episode"].clone());
        let error = decoded.expect_err("invalid by-name flag decoded");
        assert_eq!(rejection(&altered), Some(error.to_string()));
    }
    for field in ["flat_v9", "cube_flat_action_contract", "priority_windows"] {
        let mut altered = cases.clone();
        let episode = altered[1]["episode"].as_object_mut().unwrap();
        episode.remove(field).unwrap();
        assert_eq!(rejection(&altered).as_deref(), Some("profile"));
    }

    let games = prepare(&pool, &cases, &policy).unwrap();
    assert!(games.iter().map(|(seed, _)| *seed).eq([u64::MAX, 0]));
    for (seed, session) in games {
        let clean = prefix(&policy, seed, session.clone(), false);
        assert_eq!(clean.step_error, None);
        assert!(clean.selected.last().unwrap().decision.legal_action_count > 1);
        assert_eq!(clean.stepped, clean.selected.len() as u64);
        let mut oracle = SplitMix64::seed(seed ^ 0x756e_6966_6f72_6d00);
        for pick in &clean.selected {
            let word = oracle.next_u64();
            assert_eq!(pick.word, word);
            let width = u64::from(pick.decision.legal_action_count);
            assert_eq!(u64::from(pick.ordinal), word % width);
        }
        let failed = prefix(&policy, seed, session, true);
        assert_eq!(
            failed.step_error.unwrap().code,
            RlSessionErrorCode::ExpectedStepMismatch
        );
        assert_eq!(failed.selected, clean.selected);
        assert_eq!(failed.stepped + 1, clean.stepped);
    }
}
