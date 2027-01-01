//! Synthetic T13 requests only. No panel, release checkpoint or table inputs.

use super::*;
use crate::expanded_deck_training_v1 as trainer;
use crate::expanded_deck_training_v1::cube_d9_collector_v1::write_fixture_export_v1;
use crate::expanded_deck_training_v1::encoder_refusal_voids_v1::EncoderRefusalV1;
use crate::expanded_deck_training_v1::tests::deck_format_tests::episode as deck_episode;
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::rl_session::FastActorResponseV1;
use crate::test_temp_dir_v1::TempTestDir;

mod parity_authority;
mod whole_game;

const FLAG: &str = "hand_knowledge_by_name_v2";
const PROFILE: &str = "cube_hand_profile";
const ARMS: [&str; 2] = ["initial-weights", "uniform"];

fn episode(seat: u8) -> Value {
    let lists = ["Island", "Plains"].map(|name| trainer::ExpandedDeckListV1 {
        label: name.to_owned(),
        mainboard: vec![crate::card_def::card_id_by_name(name).unwrap(); 40],
        sideboard: vec![],
    });
    let mut spec = deck_episode(lists, true, Some(DeckFormatV1::Limited40V1));
    spec.id = format!("t13-synthetic-{seat}");
    spec.seed = 0x1342_0013_0000 + u64::from(seat);
    spec.learner_seat = seat;
    spec.starting_player = 0;
    spec.priority_windows = Some([SeatPriorityWindowsV1::EngineWindowsV1; 2]);
    spec.max_stack_objects = Some(128);
    spec.max_physical_decisions = 16_384;
    spec.max_policy_steps = 32_768;
    spec.flat_v9 = true;
    spec.cube_flat_action_contract = true;
    spec.hand_knowledge_by_name_v2 = true;
    let mut value = json!(spec);
    value[PROFILE] = json!("cube-hand/v2");
    value
}

fn part(arm: &str) -> Value {
    let v9 = FRESH_FEATURE_IDENTITY_V9;
    json!({
        "schema": "cube-t13-part/v2", "first_key": 9998, "arm": arm,
        "cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": true,
        "expected_model": {
            "kind": "id-only", "checkpoint_sha256": "ab".repeat(32),
            "tensor_state_sha256": "cd".repeat(32),
        },
        "source": {
            "play_import": {"path": "synthetic-import", "sha256": "ef".repeat(32)},
            "feature_transfer": {
                "expected_feature_contract_digest": v9.feature_contract_digest,
                "expected_feature_encoding_digest": v9.feature_encoding_digest,
            },
            "checkpoint": {"path": "synthetic-checkpoint", "sha256": "ab".repeat(32)},
        },
        "episodes": [episode(0), episode(1)],
    })
}

fn legacy(mut value: Value) -> Value {
    value["schema"] = json!("cube-t13-part/v1");
    for key in [PROFILE, FLAG, "expected_model"] {
        value.as_object_mut().unwrap().remove(key);
    }
    for episode in value["episodes"].as_array_mut().unwrap() {
        let fields = episode.as_object_mut().unwrap();
        fields.remove(PROFILE);
        fields.remove(FLAG);
    }
    value
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

fn rejected(value: &Value) {
    // This boundary never opens a file. An absent fixture file cannot make
    // an invalid schedule appear to have been rejected.
    assert!(check_part(&bytes(value)).is_err(), "accepted {value}");
}

#[test]
fn issue1342_t13_named_true_only_whole_partition_and_legacy_boundary() {
    for arm in ARMS {
        let valid = part(arm);
        let (decoded, selection) = check_part(&bytes(&valid)).unwrap();
        let hashes = selection.unwrap().episode_sha256;
        for (index, spec) in decoded.episodes.iter().enumerate() {
            assert_eq!(hashes[index], sha(&bytes(&valid["episodes"][index])));
            assert!(check_episode(spec).is_err());
            let session = trainer::episode_session_for_test_v1(spec).unwrap();
            assert!(session.game_state().hand_knowledge_by_name_v2);
            assert!(!session.game_state().hand_departures_by_name_v1);
            let FastActorResponseV1::Decision(first) = session.current_response() else {
                panic!("expected a fresh London decision");
            };
            assert_eq!(first.step, 0);
        }
        for location in ["", "/episodes/0", "/episodes/1"] {
            for key in [FLAG, PROFILE] {
                let mut missing = valid.clone();
                missing
                    .pointer_mut(location)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(key);
                rejected(&missing);
                for invalid in [
                    Value::Null,
                    json!(false),
                    json!(0),
                    json!(1),
                    json!("true"),
                    json!("cube-hand/v1"),
                    json!([true]),
                ] {
                    let mut changed = valid.clone();
                    changed.pointer_mut(location).unwrap()[key] = invalid;
                    rejected(&changed);
                }
                // Repeat even the correct value. A Value-only parse would
                // erase the evidence before the typed reader sees it.
                let object = valid.pointer(location).unwrap();
                let original = object.to_string();
                let duplicate = format!(r#"{{"{key}":{},{}"#, object[key], &original[1..]);
                let raw = valid.to_string().replacen(&original, &duplicate, 1);
                assert!(check_part(raw.as_bytes()).is_err());
            }
        }
        let old = legacy(valid.clone());
        let (decoded, selection) = check_part(&bytes(&old)).unwrap();
        assert!(selection.is_none());
        for spec in &decoded.episodes {
            check_episode(spec).unwrap();
            let session = trainer::episode_session_for_test_v1(spec).unwrap();
            assert!(!session.game_state().hand_knowledge_by_name_v2);
        }
        let mut old_with_flag = old.clone();
        old_with_flag["episodes"][1][FLAG] = json!(true);
        rejected(&old_with_flag);
        for schema in ["cube-t13-part/v1", "cube-t13-part/v3"] {
            let mut downgrade = valid.clone();
            downgrade["schema"] = json!(schema);
            rejected(&downgrade);
        }
        let mut stripped = old;
        stripped["schema"] = json!(PART_V2);
        rejected(&stripped);
    }
}

#[test]
fn issue1342_t13_positional_legacy_stops_at_flat_v9() {
    let mut old = legacy(part("uniform"));
    let named = &old["episodes"][1];
    let mut fields: Vec<_> = [
        "id",
        "seed",
        "starting_player",
        "learner_seat",
        "opponent",
        "opponent_search",
        "opponent_kind",
        "registered",
        "selected",
        "postboard",
        "max_physical_decisions",
        "max_policy_steps",
        "runtime_rules",
        "reset",
        "opening",
        "mulligan_modes",
        "priority_windows",
        "london_keep_offset",
        "deck_format",
        "max_stack_objects",
        "cube_flat_action_contract",
        "flat_v9",
    ]
    .map(|key| named[key].clone())
    .into();
    old["episodes"][1] = json!(fields);
    let mut sequence = json!([
        old["schema"],
        old["first_key"],
        old["arm"],
        old["source"],
        old["episodes"],
    ]);
    assert!(check_part(&bytes(&sequence)).unwrap().1.is_none());
    fields.push(json!(true));
    old["episodes"][1] = json!(fields);
    rejected(&old);
    let mut v2 = part("uniform");
    v2["episodes"][1] = json!(fields);
    rejected(&v2);
    sequence[0] = json!(PART_V2);
    sequence[4] = part("uniform")["episodes"].clone();
    sequence.as_array_mut().unwrap().extend([
        json!(PROFILE_V2),
        json!(true),
        v2["expected_model"].clone(),
    ]);
    rejected(&sequence);
}

#[test]
fn issue1342_t13_named_decks_and_transfer_reject_equivalent_sequences() {
    for arm in ARMS {
        let valid = part(arm);
        for index in 0usize..2 {
            for list in ["registered", "selected"] {
                for seat in 0usize..2 {
                    let mut changed = valid.clone();
                    let deck = &valid["episodes"][index][list][seat];
                    changed["episodes"][index][list][seat] =
                        json!([deck["label"], deck["mainboard"], deck["sideboard"]]);
                    assert!(matches!(
                        read_part(&bytes(&changed)),
                        Err(message) if message.contains("two named decks")
                    ));
                    assert!(check_part(&bytes(&legacy(changed))).is_ok());
                }
            }
        }
        // Use the exact V9 pair so the later digest check cannot mask a
        // missing shape check. The legacy reader accepts the same values.
        let transfer = &valid["source"]["feature_transfer"];
        let mut changed = valid.clone();
        changed["source"]["feature_transfer"] = json!([
            transfer["expected_feature_contract_digest"],
            transfer["expected_feature_encoding_digest"],
        ]);
        assert!(matches!(
            read_part(&bytes(&changed)),
            Err(message) if message.contains("named source")
        ));
        assert!(check_part(&bytes(&legacy(changed))).is_ok());
    }
}

#[test]
fn issue1342_t13_checks_every_key_and_both_seats_before_loading() {
    for arm in ARMS {
        let valid = part(arm);
        let mut changed = valid.clone();
        changed["episodes"] = json!([]);
        rejected(&changed);
        for first in [9999, 10_000, u64::MAX] {
            let mut changed = valid.clone();
            changed["first_key"] = json!(first);
            rejected(&changed);
        }
        for (key, invalid) in [
            ("id", valid["episodes"][0]["id"].clone()),
            ("id", json!("")),
            ("id", json!("a".repeat(129))),
            ("learner_seat", json!(2)),
            ("starting_player", json!(1)),
            ("flat_v9", json!(false)),
            ("cube_flat_action_contract", json!(false)),
            ("deck_format", Value::Null),
            ("opening", Value::Null),
            ("mulligan_modes", json!(["keep_seven", "learned"])),
            (
                "priority_windows",
                json!(["engine-windows-v1", "harness-v2"]),
            ),
            ("max_stack_objects", json!(127)),
            ("max_physical_decisions", json!(16_385)),
            ("max_policy_steps", json!(32_767)),
            ("postboard", json!(true)),
            ("runtime_rules", json!("resolution-boundary-v1")),
            ("opponent", valid["source"].clone()),
            ("opponent_search", valid["source"]["checkpoint"].clone()),
            ("opponent_kind", json!({"kind": "current"})),
            ("london_keep_offset", json!(1.0)),
            ("arm", json!("uniform")),
            ("expected_model", valid["expected_model"].clone()),
        ] {
            let mut changed = valid.clone();
            changed["episodes"][1][key] = invalid;
            rejected(&changed);
        }
        let mut reset = valid.clone();
        reset["episodes"][1]["reset"] = json!({
            "guide": "fixture", "game_seed": 123, "prefix": [], "cut_physical_decision_id": 0,
            "cut_observation_sha256": "aa".repeat(32), "cut_menu_sha256": "bb".repeat(32),
            "cut_state_hash": "00".repeat(8),
        });
        rejected(&reset);
        for seat in 0usize..2 {
            for list in ["registered", "selected"] {
                let mut changed = valid.clone();
                changed["episodes"][1][list][seat]["mainboard"]
                    .as_array_mut()
                    .unwrap()
                    .pop();
                rejected(&changed);
            }
        }
    }
}

#[test]
fn issue1342_t13_requires_an_independent_named_model_selection() {
    for arm in ARMS {
        let valid = part(arm);
        for key in ["arm", "source", "expected_model"] {
            let mut absent = valid.clone();
            absent.as_object_mut().unwrap().remove(key);
            rejected(&absent);
        }
        for key in ["checkpoint_sha256", "tensor_state_sha256", "kind"] {
            let mut absent = valid.clone();
            absent["expected_model"]
                .as_object_mut()
                .unwrap()
                .remove(key);
            rejected(&absent);
        }
        let table = json!({"table_path": "other", "table_sha256": "ab".repeat(32)});
        for (key, value) in [
            ("kind", json!("arm-e")),
            ("kind", json!(arm)),
            ("binding", json!("aa".repeat(32))),
            ("card_semantics", Value::Null),
            ("card_semantics", table.clone()),
        ] {
            let mut changed = valid.clone();
            changed["expected_model"][key] = value;
            rejected(&changed);
        }
        for path in [
            "/source/play_import",
            "/source/checkpoint",
            "/expected_model",
        ] {
            let mut changed = valid.clone();
            *changed.pointer_mut(path).unwrap() = json!(["other", "ab".repeat(32)]);
            rejected(&changed);
        }
        let mut enabled = valid.clone();
        enabled["expected_model"]["kind"] = json!("arm-e");
        enabled["expected_model"]["card_semantics"] = table;
        enabled["expected_model"]["binding"] = json!("aa".repeat(32));
        assert!(check_part(&bytes(&enabled)).is_ok());
        for key in ["card_semantics", "binding"] {
            let mut changed = enabled.clone();
            changed["expected_model"]
                .as_object_mut()
                .unwrap()
                .remove(key);
            rejected(&changed);
            changed["expected_model"][key] = Value::Null;
            rejected(&changed);
            changed["expected_model"][key] = json!(["other", "ab".repeat(32)]);
            rejected(&changed);
        }
        for digest in [
            "expected_feature_contract_digest",
            "expected_feature_encoding_digest",
        ] {
            let mut changed = valid.clone();
            changed["source"]["feature_transfer"][digest] = json!("wrong");
            rejected(&changed);
        }
        let raw = valid
            .to_string()
            .replace(r#""kind":"id-only""#, r#""kind":"arm-e","kind":"id-only""#);
        assert!(check_part(raw.as_bytes()).is_err());
    }
}

/// The production worker uses a 16 MiB stack for the V4 to V9 conversion.
fn with_genesis(test: impl FnOnce(&Path, Value) + Send) {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn_scoped(scope, move || {
                let root = TempTestDir::new_v1("t13-hand");
                let export = write_fixture_export_v1(root.path(), &"55".repeat(32)).unwrap();
                let pin = export.source.checkpoint.as_ref().unwrap();
                let saved = trainer::read_checkpoint_v1(pin).unwrap();
                let mut input = part("initial-weights");
                input["source"] = json!(export.source);
                input["expected_model"]["checkpoint_sha256"] = json!(pin.sha256);
                input["expected_model"]["tensor_state_sha256"] = json!(saved.state_sha256);
                test(root.path(), input);
            })
            .unwrap();
        if let Err(payload) = worker.join() {
            std::panic::resume_unwind(payload);
        }
    });
}

fn no_event(root: &Path, mut request: Value, reason: &str) {
    for arm in ARMS {
        request["arm"] = json!(arm);
        let mut journal = Vec::new();
        let progress = root.join("no-progress");
        let error = play_part_v1(&bytes(&request), &progress, &mut journal).unwrap_err();
        assert!(
            error.contains(reason),
            "{arm} expected {reason}, got {error}"
        );
        assert!(journal.is_empty());
        assert!(!progress.with_added_extension("live").exists());
    }
}

#[test]
fn issue1342_t13_rejects_swapped_pins_state_and_installed_weights() {
    with_genesis(|root, input| {
        let mut late = input.clone();
        late["episodes"][1].as_object_mut().unwrap().remove(FLAG);
        no_event(root, late, "episode contract");
        for key in ["checkpoint_sha256", "tensor_state_sha256"] {
            let mut mismatch = input.clone();
            mismatch["expected_model"][key] = json!("00".repeat(32));
            no_event(root, mismatch, "differs from the selection");
        }
        let mut mismatch = input.clone();
        mismatch["source"]["checkpoint"]["sha256"] = json!("00".repeat(32));
        mismatch["expected_model"]["checkpoint_sha256"] = json!("00".repeat(32));
        no_event(root, mismatch, "input file SHA differs");

        let (part, selection) = check_part(&bytes(&input)).unwrap();
        let expected = selection.unwrap().expected;
        let (mut loaded, model) = load_v2(&part.source, &expected).unwrap();
        assert_eq!(model["kind"], "id-only");
        assert!(model.get("binding").is_none() && model.get("table_sha256").is_none());
        assert_eq!(
            model["import_feature_contract_digest"],
            FRESH_FEATURE_IDENTITY_V4.feature_contract_digest
        );
        assert_eq!(
            model["import_feature_encoding_digest"],
            FRESH_FEATURE_IDENTITY_V4.feature_encoding_digest
        );
        assert_eq!(
            model["feature_contract_digest"],
            FRESH_FEATURE_IDENTITY_V9.feature_contract_digest
        );
        assert_eq!(
            model["feature_encoding_digest"],
            FRESH_FEATURE_IDENTITY_V9.feature_encoding_digest
        );
        loaded.identity.model.feature_encoding_digest =
            FRESH_FEATURE_IDENTITY_V9.feature_encoding_digest.into();
        assert!(verify_loaded_v2(&part.source, &expected, &loaded).is_err());
        loaded.identity.model = loaded.policy.actual_model_identity_v1();
        let descriptor = loaded.identity.feature_descriptor_sha256.clone();
        loaded.identity.feature_descriptor_sha256 =
            FRESH_FEATURE_IDENTITY_V4.feature_descriptor_sha256.into();
        assert!(verify_loaded_v2(&part.source, &expected, &loaded).is_err());
        loaded.identity.feature_descriptor_sha256 = descriptor;
        let mut parameters = loaded.policy.training_parameters_v3();
        let bias = parameters
            .iter_mut()
            .find(|p| p.name == "value_head.2.bias")
            .unwrap();
        bias.values[0] += 1.0;
        loaded
            .policy
            .replace_training_parameters_v3(&parameters)
            .unwrap();
        assert!(verify_loaded_v2(&part.source, &expected, &loaded)
            .unwrap_err()
            .contains("installed model"));
        // Replacing the model receipt as well still disagrees with the
        // restored train state.
        loaded.identity.model = loaded.policy.actual_model_identity_v1();
        assert!(verify_loaded_v2(&part.source, &expected, &loaded)
            .unwrap_err()
            .contains("installed model"));
    });
}

#[test]
fn issue1342_t13_refuses_rehashed_non_genesis_adam_state() {
    with_genesis(|root, input| {
        let (part, selection) = check_part(&bytes(&input)).unwrap();
        let (loaded, _) = load_v2(&part.source, &selection.unwrap().expected).unwrap();
        let original = part.source.checkpoint.as_ref().unwrap();
        for (name, step) in [("updated.json", 1), ("stale-moment.json", 0)] {
            let mut saved = trainer::read_checkpoint_v1(original).unwrap();
            saved.adam_step = step;
            if step == 0 {
                saved.first_moments.last_mut().unwrap().values[0] = 1.0_f32.to_bits();
            }
            let digest = trainer::checkpoint_tensors_v1(&saved, loaded.state.model_v1())
                .unwrap()
                .state_sha256_v1()
                .unwrap();
            saved.state_sha256 = trainer::hex(&digest);
            let pin = trainer::publish_json(root, name, &saved).unwrap();
            let mut changed = input.clone();
            changed["source"]["checkpoint"] = json!(pin);
            changed["expected_model"]["checkpoint_sha256"] = json!(pin.sha256);
            changed["expected_model"]["tensor_state_sha256"] = json!(saved.state_sha256);
            no_event(root, changed, "pristine FlatV9 optimizer");
        }
    });
}

#[test]
fn issue1342_t13_arm_e_requires_both_declared_table_and_exact_restored_projection() {
    with_genesis(|root, input| {
        let (part, selection) = check_part(&bytes(&input)).unwrap();
        let (plain, _) = load_v2(&part.source, &selection.unwrap().expected).unwrap();
        let table = card_semantics_e1::fixture_table_v1(root);
        let projection = table.load_v1().unwrap();
        let original = part.source.checkpoint.as_ref().unwrap();
        let mut saved = trainer::read_checkpoint_v1(original).unwrap();
        saved.card_semantics = Some(projection.section_v1());
        saved.model_architecture_version =
            card_semantics_e1::model_architecture_version_v1(plain.state.model_v1(), true);
        saved.state_sha256 = trainer::checkpoint_hash_v1(
            &plain.state.state_sha256_v1().unwrap(),
            saved.card_semantics.as_ref(),
        )
        .unwrap();
        let pin = trainer::publish_json(root, "synthetic-e.json", &saved).unwrap();
        let mut attached = input.clone();
        attached["source"]["checkpoint"] = json!(pin);
        attached["expected_model"]["checkpoint_sha256"] = json!(pin.sha256);
        // Re-pinning an otherwise identical E genesis as ID-only must fail.
        no_event(root, attached.clone(), "card semantics binding");
        attached["expected_model"]["kind"] = json!("arm-e");
        attached["expected_model"]["card_semantics"] = json!(table);
        attached["expected_model"]["binding"] = json!(projection.binding_v1());
        let (part, selection) = check_part(&bytes(&attached)).unwrap();
        let expected = selection.unwrap().expected;

        // Prove that the synthetic checkpoint and table really do match
        // through the ordinary restore. Only the outer declaration gate
        // distinguishes this pair from a permitted table. Never weaken it.
        let import = read_pinned_shared_v1(&part.source.play_import).unwrap();
        let cache = CacheRememberV1::PolicyOnly;
        let mut loaded =
            load_learner_from_source_bytes_v1(&part.source, &import, None, cache).unwrap();
        assert_eq!(plain.identity.state_sha256, loaded.identity.state_sha256);
        assert_eq!(plain.identity.model, loaded.identity.model);
        let proof = verify_loaded_v2(&part.source, &expected, &loaded).unwrap();
        assert_eq!(proof["kind"], "arm-e");
        assert_eq!(proof["binding"], projection.binding_v1());
        assert_eq!(proof["table_sha256"], table.table_sha256);
        for sampler in [
            CollectionSamplerV1::Legacy,
            CollectionSamplerV1::EncoderCheckedUniformV1,
        ] {
            let mut policy = loaded.policy.duplicate_loaded_v1().unwrap();
            sampler.apply_to_learner_v1(&mut policy).unwrap();
            assert_eq!(
                policy.collection_sampler_identity_v1(),
                sampler.identity_v1()
            );
            assert_eq!(policy.actual_model_identity_v1(), loaded.identity.model);
        }
        no_event(root, attached.clone(), "declared cube table");
        let mut provisional = attached.clone();
        // The public provisional digest alone is sufficient for this negative
        // control. No provisional file is read.
        provisional["expected_model"]["card_semantics"]["table_sha256"] =
            json!("778c12a127071fdc2170730e4f0e932d296f47b6ac2805b3eee331e00f5c46c0");
        no_event(root, provisional, "declared cube table");

        let mut missing = input;
        missing["expected_model"]["kind"] = json!("arm-e");
        missing["expected_model"]["card_semantics"] = json!(table);
        missing["expected_model"]["binding"] = json!(projection.binding_v1());
        let (off, selection) = check_part(&bytes(&missing)).unwrap();
        let missing = selection.unwrap().expected;
        let error = verify_loaded_v2(&off.source, &missing, &plain).unwrap_err();
        assert!(error.contains("card semantics binding"));

        let mut wrong = attached.clone();
        wrong["expected_model"]["binding"] = json!("00".repeat(32));
        let (_, selection) = check_part(&bytes(&wrong)).unwrap();
        assert!(verify_loaded_v2(&part.source, &selection.unwrap().expected, &loaded).is_err());
        // The supplied binding and checkpoint agree with one another, but
        // must also agree with the reader's binding of the actual file.
        let other_root = TempTestDir::new_v1("t13-other");
        let other = card_semantics_e1::fixture_table_for_cards_v1(other_root.path(), [1, 2, 3, 4]);
        let mut wrong = attached;
        wrong["expected_model"]["card_semantics"] = json!(other);
        let (_, selection) = check_part(&bytes(&wrong)).unwrap();
        let mismatch = selection.unwrap().expected;
        let error = verify_loaded_v2(&part.source, &mismatch, &loaded).unwrap_err();
        assert!(error.contains("checkpoint binding differs"));
        for field in [
            "binding", "schema", "step", "weight", "first", "second", "width",
        ] {
            let mut altered = projection.section_v1();
            match field {
                "binding" => altered.binding = "00".repeat(32),
                "schema" => altered.schema = "other".into(),
                "step" => altered.p_step = 1,
                "weight" => altered.weight[0] = 1,
                "first" => altered.first_moments[0] = 1,
                "second" => altered.second_moments[0] = 1,
                "width" => altered.weight.clear(),
                _ => unreachable!(),
            }
            loaded.state.loaded_card_semantics = Some(altered);
            assert!(
                verify_loaded_v2(&part.source, &expected, &loaded).is_err(),
                "{field}"
            );
        }
    });
}

#[test]
fn issue1342_t13_bound_rows_both_samplers_stop_once_with_the_typed_refusal() {
    with_genesis(|root, input| {
        let (part, selection) = check_part(&bytes(&input)).unwrap();
        let (loaded, _) = load_v2(&part.source, &selection.unwrap().expected).unwrap();
        let model = json!({
            "kind": "id-only",
            "checkpoint_sha256": input["source"]["checkpoint"]["sha256"],
            "tensor_state_sha256": input["expected_model"]["tensor_state_sha256"],
            "weights_sha256": loaded.policy.actual_model_identity_v1().weights_sha256,
            "play_import_sha256": input["source"]["play_import"]["sha256"],
            "import_feature_contract_digest": FRESH_FEATURE_IDENTITY_V4.feature_contract_digest,
            "import_feature_encoding_digest": FRESH_FEATURE_IDENTITY_V4.feature_encoding_digest,
            "feature_contract_digest": FRESH_FEATURE_IDENTITY_V9.feature_contract_digest,
            "feature_encoding_digest": FRESH_FEATURE_IDENTITY_V9.feature_encoding_digest,
        });
        for arm in ARMS {
            let sampler = match arm {
                "uniform" => trainer::ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1,
                _ => trainer::WIDE_CATEGORICAL_SAMPLER_VERSION_V1,
            };
            for seat in 0..2 {
                let mut request = input.clone();
                request["arm"] = json!(arm);
                request["episodes"].as_array_mut().unwrap().swap(0, seat);
                let episode = &request["episodes"][0];
                // Both seats have made their London announcement. Even an
                // eligible refusal is final. Key 9999 must never start.
                trainer::inject_refusal_for_test_v1(
                    episode["seed"].as_u64().unwrap(),
                    2,
                    FlatDecisionErrorV2::UnsupportedVisibleObservation,
                );
                let raw = serde_json::to_vec_pretty(&request).unwrap();
                let mut journal = Vec::new();
                let error = play_part_v1(&raw, &root.join("progress"), &mut journal).unwrap_err();
                assert_eq!(error, "T13 key 9998: encoder_refusal");
                let rows: Vec<Value> = std::str::from_utf8(&journal)
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                assert_eq!(rows.len(), 2);
                let start = json!({
                    "event": "start", "schema": "cube-t13-row/v2", "key": 9998,
                    "id": episode["id"], "seed": episode["seed"], "learner_seat": seat,
                    "starting_player": 0, "arm": arm, "sampler": sampler, "model": model,
                    "cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": true,
                    "part_sha256": sha(&raw), "episode_sha256": sha(&bytes(episode)),
                });
                assert_eq!(rows[0], start);
                let refusal: EncoderRefusalV1 =
                    serde_json::from_value(rows[1]["outcome"].clone()).unwrap();
                assert_eq!(refusal.kind, "UnsupportedVisibleObservation");
                assert!(refusal.eligible && !refusal.text.is_empty());
                assert_eq!((refusal.step, refusal.submitted_actions), (2, 2));
                assert_eq!(refusal.last_acting_seat, Some(1));
                assert_eq!(
                    refusal.acting_is_learner,
                    usize::from(refusal.acting_seat) == seat
                );
                let mut result = start;
                result["event"] = json!("result");
                result["decisions"] = json!(2);
                result["status"] = json!("encoder_refusal");
                result["outcome"] = json!(refusal);
                result["uniform"] = if arm == "uniform" {
                    json!({"checked": [1, 1], "selected": [1, 1]})
                } else {
                    Value::Null
                };
                assert_eq!(rows[1], result);
                assert!(journal.ends_with(b"\n"));
            }
        }
    });
}

#[test]
fn issue1342_t13_v1_keeps_the_original_journal_bytes_at_first_refusal() {
    with_genesis(|root, input| {
        let mut request = legacy(input);
        let seed = 0x1342_0013_1000;
        request["episodes"][0]["seed"] = json!(seed);
        trainer::inject_refusal_for_test_v1(
            seed,
            0,
            FlatDecisionErrorV2::UnsupportedVisibleObservation,
        );
        let id = &request["episodes"][0]["id"];
        let start = json!({"event": "start", "key": 9998, "id": id});
        let mut journal = Vec::new();
        let progress = root.join("progress");
        let error = play_part_v1(&bytes(&request), &progress, &mut journal).unwrap_err();
        assert_eq!(error, "T13 key 9998: encoder_refusal");
        let text = std::str::from_utf8(&journal).unwrap();
        let line = text.lines().nth(1).unwrap();
        let row: Value = serde_json::from_str(line).unwrap();
        let refusal: EncoderRefusalV1 = serde_json::from_value(row["outcome"].clone()).unwrap();
        assert_eq!(refusal.submitted_actions, 0);
        assert_eq!(refusal.last_acting_seat, None);
        let result = json!({
            "event": "result", "key": 9998, "id": id, "seed": seed,
            "status": "encoder_refusal", "outcome": refusal, "decisions": 0, "uniform": null,
        });
        assert_eq!(journal, format!("{start}\n{result}\n").into_bytes());
    });
}

#[test]
fn issue1342_t13_technical_stop_keeps_the_cause_even_with_incomplete_counts() {
    let cause = "synthetic scorer stop after encoding";
    let (status, outcome) = failure_outcome(CollectEpisodeErrorV1::Other(cause.into()));
    for counts in [Ok(None), Err("pending selection".to_owned())] {
        let mut row = json!({"event": "result", "key": 42, "status": status, "outcome": outcome});
        record_uniform_counts(&mut row, counts.clone());
        assert_eq!(row["outcome"], cause);
        assert_eq!(row["uniform"], Value::Null);
        assert_eq!(row.get("uniform_counts_error").is_some(), counts.is_err());
        assert_eq!(
            check_result(42, &row).unwrap_err(),
            "T13 key 42: technical_stop"
        );
    }
    for status in ["ordinary_halt", "natural"] {
        let mut row = json!({"status": status});
        check_result(42, &row).unwrap();
        record_uniform_counts(&mut row, Err("pending selection".into()));
        assert!(check_result(42, &row).is_err());
    }
}
