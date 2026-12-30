//! `x_kernel_flat_v4`: the acting seat's V4 model input for the current
//! decision of a flat-action V3 `FastActorSessionV1`, built with the same
//! encoder and tensorizer calls as `FrozenPlayPolicyV1::score_owned`, plus
//! the row to candidate-id map and the feature identities.

use crate::agent_bridge_v1::seat_str_v1;
use crate::card_def::KERNEL_CARDDB_HASH;
use crate::flat_policy_v2::{
    FlatCompletedDungeonV2, FlatContextPathElementV2, FlatEffectSubtypeChangeV2,
    FlatObjectAbilityUseV2, FlatObjectCoreV2, FlatObjectGoadV2, FlatObjectSubtypeV2,
    FlatRelationV2, FlatScorerActionCoreV2, FlatScorerActionRefV2, FlatScoringDecisionViewV2,
    FlatScoringOwnedBuffersV2,
};
use crate::flat_policy_v4::{FlatDecisionEncoderV4, FlatScoringDecisionViewV4};
use crate::native_flat_tensorizer_v4::{
    NativeFlatDecisionTensorV4, NativeFlatTensorizerV4, FEATURE_CONTRACT_DIGEST_V4,
    FEATURE_ENCODING_DIGEST_V4,
};
use crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1;
use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
use crate::xmage_observed_inference_v1::ObservedTensorBitsV1;
use serde_json::{json, Value};

pub const SPELLBENCH_EXTENSION_KERNEL_FLAT_V4: &str = "x_kernel_flat_v4";
pub const FLAT_V4_EXTENSION_SCHEMA_V1: &str = "mtg-kernel-spellbench-flat-v4/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FlatV4EncodeErrorV1 {
    NotADecision,
    Encode(String),
    Tensorize(String),
    RowCount { rows: usize, tensor_actions: usize },
}

impl FlatV4EncodeErrorV1 {
    pub(crate) fn halt_reason(&self) -> String {
        let detail = match self {
            Self::NotADecision => "not_a_decision".to_string(),
            Self::Encode(message) => format!("encode:{message}"),
            Self::Tensorize(message) => format!("tensorize:{message}"),
            Self::RowCount {
                rows,
                tensor_actions,
            } => format!("row_count:{rows}:{tensor_actions}"),
        };
        format!("engine_contract_failure:flat_v4_encode:{detail}")
    }
}

/// Reused encoder cache and owned tables (the layout of the
/// `flat_policy_v4.rs` test helper `OwnedScoringV4`).
#[derive(Default)]
pub(crate) struct FlatV4EncodeScratchV1 {
    encoder: FlatDecisionEncoderV4,
    objects: Vec<FlatObjectCoreV2>,
    relations: Vec<FlatRelationV2>,
    object_subtypes: Vec<FlatObjectSubtypeV2>,
    ability_uses: Vec<FlatObjectAbilityUseV2>,
    goads: Vec<FlatObjectGoadV2>,
    completed_dungeons: Vec<FlatCompletedDungeonV2>,
    effect_subtype_changes: Vec<FlatEffectSubtypeChangeV2>,
    context_path_elements: Vec<FlatContextPathElementV2>,
    actions: Vec<FlatScorerActionCoreV2>,
    action_refs: Vec<FlatScorerActionRefV2>,
}

/// One encoded decision: the V4 model input and the header of the decision
/// it was computed for. Only `encode_flat_v4_tensor_v1` builds one (the
/// fields are private), so a payload always names the decision it encodes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EncodedFlatV4V1 {
    tensor: NativeFlatDecisionTensorV4,
    /// The encoded decision's `step`.
    step: u64,
    /// The encoded decision's actor in protocol spelling, "p0" or "p1".
    acting_seat: &'static str,
    /// The canonical observation JSON the tensorizer wrote for it (the input
    /// of the tensor's 96 state-digest values).
    canonical_observation: Vec<u8>,
}

/// Encodes the current decision of `fast` with the evaluation encoder and
/// tensorizer and keeps that decision's `step` and seat with the tensor, so
/// the payload is always labeled with the decision it encodes.
pub(crate) fn encode_flat_v4_tensor_v1(
    fast: &FastActorSessionV1,
    scratch: &mut FlatV4EncodeScratchV1,
) -> Result<EncodedFlatV4V1, FlatV4EncodeErrorV1> {
    let FastActorResponseV1::Decision(expected) = fast.current_response() else {
        return Err(FlatV4EncodeErrorV1::NotADecision);
    };
    let FlatV4EncodeScratchV1 {
        encoder,
        objects,
        relations,
        object_subtypes,
        ability_uses,
        goads,
        completed_dungeons,
        effect_subtype_changes,
        context_path_elements,
        actions,
        action_refs,
    } = scratch;
    let decision = fast
        .encode_current_flat_scoring_decision_owned_v4(
            expected,
            encoder,
            &mut FlatScoringOwnedBuffersV2 {
                objects,
                relations,
                object_subtypes,
                ability_uses,
                goads,
                completed_dungeons,
                effect_subtype_changes,
                context_path_elements,
                actions,
                action_refs,
            },
        )
        .map_err(|error| FlatV4EncodeErrorV1::Encode(format!("{error:?}")))?;
    let view = FlatScoringDecisionViewV4::new(
        FlatScoringDecisionViewV2::new(
            &decision.globals,
            objects,
            relations,
            object_subtypes,
            ability_uses,
            goads,
            completed_dungeons,
            effect_subtype_changes,
            context_path_elements,
            actions,
            action_refs,
        ),
        &decision.extensions,
    );
    let mut tensor = NativeFlatDecisionTensorV4::default();
    let mut tensorizer = NativeFlatTensorizerV4::default();
    tensorizer
        .fill(view, &mut tensor)
        .map_err(|error| FlatV4EncodeErrorV1::Tensorize(format!("{error:?}")))?;
    Ok(EncodedFlatV4V1 {
        tensor,
        step: expected.step,
        acting_seat: seat_str_v1(expected.acting_player),
        canonical_observation: tensorizer.canonical_observation_v1().to_vec(),
    })
}

/// The `x_kernel_flat_v4` member that carries
/// [`known_hand_masked_observation_sha256_v1`] (amendment 43.9 (a)).
pub(crate) const KNOWN_HAND_MASKED_OBSERVATION_FIELD_V1: &str =
    "known_hand_masked_observation_sha256";

/// Amendment 43.9 (a): the sha256 of the decision's canonical observation
/// (the JSON whose digest fills the tensor's 96 state-digest values) with
/// the opponent's known hand removed: `known_hand_cards[1]`, the acting
/// seat's known cards of the opponent's hand, becomes empty; every other
/// member, the own known-hand row and the hand counts included, stays.
/// Spellbench's G6 accepts a walked point whose full tensor digest differs
/// from the committed one only when this digest and the tensor digest
/// without the known opponent hand both agree and the known hands differ.
pub(crate) fn known_hand_masked_observation_sha256_v1(
    encoded: &EncodedFlatV4V1,
) -> Result<String, FlatV4EncodeErrorV1> {
    use sha2::{Digest, Sha256};
    let bad = |what: &str| FlatV4EncodeErrorV1::Encode(format!("masked observation: {what}"));
    let mut observation: Value =
        serde_json::from_slice(&encoded.canonical_observation).map_err(|_| bad("json"))?;
    let rows = observation
        .get_mut("known_hand_cards")
        .and_then(Value::as_array_mut)
        .filter(|rows| rows.len() == 2 && rows.iter().all(Value::is_array))
        .ok_or_else(|| bad("known_hand_cards"))?;
    rows[1] = Value::Array(Vec::new());
    let bytes = serde_json::to_vec(&observation).map_err(|_| bad("serialize"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Adds [`known_hand_masked_observation_sha256_v1`] to an `x_kernel_flat_v4`
/// value built from the same `encoded` decision.
pub(crate) fn with_known_hand_masked_observation_v1(
    mut value: Value,
    encoded: &EncodedFlatV4V1,
) -> Result<Value, FlatV4EncodeErrorV1> {
    let digest = known_hand_masked_observation_sha256_v1(encoded)?;
    if let Value::Object(m) = &mut value {
        m.insert(
            KNOWN_HAND_MASKED_OBSERVATION_FIELD_V1.into(),
            Value::String(digest),
        );
    }
    Ok(value)
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

pub(crate) fn tensor_bits_v1(tensor: &NativeFlatDecisionTensorV4) -> ObservedTensorBitsV1 {
    let t = &tensor.common;
    ObservedTensorBitsV1 {
        state: bits(&t.state),
        object_features: bits(&t.object_features),
        object_card_ids: t.object_card_ids.clone(),
        object_groups: t.object_groups.clone(),
        object_node_ids: t.object_node_ids.clone(),
        edge_features: bits(&t.edge_features),
        edge_source_indices: t.edge_source_indices.clone(),
        edge_target_indices: t.edge_target_indices.clone(),
        action_features: bits(&t.action_features),
        action_ref_features: bits(&t.action_ref_features),
        action_ref_card_ids: t.action_ref_card_ids.clone(),
        action_ref_action_indices: t.action_ref_action_indices.clone(),
        action_ref_node_indices: t.action_ref_node_indices.clone(),
    }
}

/// The `x_kernel_flat_v4` payload for the decision `encoded` holds.
///
/// `acting_seat` is the protocol seat string and `step` is the protocol
/// decision's `step`, both taken from the decision `encode_flat_v4_tensor_v1`
/// encoded (the lockstep check requires that decision's header to equal the
/// protocol decision's). `rows[r]` is the raw candidate id that tensor row
/// `r` executes: the row map from
/// `agent_bridge_flat_v4::map_rows_to_candidates_v1`. It must have one entry
/// per tensor row.
pub(crate) fn flat_v4_extension_value_v1(
    encoded: &EncodedFlatV4V1,
    rows: &[u32],
) -> Result<Value, FlatV4EncodeErrorV1> {
    let action_dim = NativePolicyValueModelConfigV1::contract_v1().action_feature_dim;
    let features = encoded.tensor.common.action_features.len();
    let tensor_actions = features / action_dim;
    if tensor_actions * action_dim != features || tensor_actions != rows.len() {
        return Err(FlatV4EncodeErrorV1::RowCount {
            rows: rows.len(),
            tensor_actions,
        });
    }
    Ok(json!({
        "schema": FLAT_V4_EXTENSION_SCHEMA_V1,
        "feature_contract_digest": FEATURE_CONTRACT_DIGEST_V4,
        "feature_encoding_digest": FEATURE_ENCODING_DIGEST_V4,
        "card_db_hash": format!("{KERNEL_CARDDB_HASH:016x}"),
        "acting_seat": encoded.acting_seat,
        "step": encoded.step,
        "row_candidate_ids": rows,
        "tensor": serde_json::to_value(tensor_bits_v1(&encoded.tensor))
            .expect("tensor bits serialize"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rl::PlayerSeatV1;
    use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1;
    use serde_json::json;

    const DECKS: [&str; 8] = [
        "Wildfire", "Rally", "Affinity", "Elves", "Spy", "Burn", "CawGates", "Faeries",
    ];

    fn bits_value(tensor: &NativeFlatDecisionTensorV4) -> Value {
        serde_json::to_value(tensor_bits_v1(tensor)).unwrap()
    }

    #[test]
    fn extension_tensor_equals_the_harness_tensor_on_live_decisions() {
        let mut harness = FrozenPlayPolicyV1::training_fixture_v4();
        let mut scratch = FlatV4EncodeScratchV1::default();
        let mut checked = 0;
        let mut decisions_per_seat = [0_u32; 2];
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        let mut first_rod_refusal = None;
        for (index, deck) in DECKS.iter().enumerate() {
            let mut session = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
                900 + index as u64,
                31 + index as u64,
                400,
                40_000,
                [deck.to_string(), deck.to_string()],
            )
            .unwrap();
            for turn in 0..120_u64 {
                let FastActorResponseV1::Decision(decision) = session.current_response() else {
                    break;
                };
                let row = (turn % u64::from(decision.legal_action_count)) as u32;
                // Only Foundations publishes the Rod's equipment damage source.
                // That receipt survives resolution. Keep playing the same rows
                // and check both legacy scorers at every unsupported decision.
                #[cfg(all(
                    feature = "limited-fdn-fixtures",
                    not(feature = "standard-magezero-fixtures")
                ))]
                if *deck == "Affinity"
                    && crate::equipment_damage_source_v4::requires_successor(session.game_state())
                {
                    let state = session.game_state();
                    if first_rod_refusal.is_none() {
                        first_rod_refusal = Some((31 + index, turn, state.turn, state.step));
                        assert!(state.engine.event_history.iter().any(|event| matches!(
                            event,
                            crate::event::CommittedEvent::EquipmentDamagePublishedV4 { publication }
                                if publication.item.v4.granted_by.is_some_and(|source|
                                    crate::card_def::CARD_DEFS[usize::from(source.card_def)].name
                                        == "Black Mage's Rod")
                        )));
                    }
                    session.assert_crystal_observation_refusal_v4();
                    let reason = "Action(CorruptCurrentBinding)";
                    assert_eq!(
                        encode_flat_v4_tensor_v1(&session, &mut scratch).err(),
                        Some(FlatV4EncodeErrorV1::Encode(reason.into()))
                    );
                    assert_eq!(
                        harness.score_fast_session_v1(&session).err(),
                        Some(format!(
                            "V4 actor-visible encoding: {reason}; decision={decision:?}"
                        ))
                    );
                    session
                        .step(decision.episode_id, decision.step, row)
                        .unwrap();
                    continue;
                }
                let ours: EncodedFlatV4V1 = encode_flat_v4_tensor_v1(&session, &mut scratch)
                    .unwrap_or_else(|error| {
                        panic!(
                            "{deck} seed {} decision {turn} {:?} failed with {error:?}. {}",
                            31 + index,
                            decision.decision_kind,
                            session.diagnose_current_decision_input_v4(decision)
                        )
                    });
                harness.score_fast_session_v1(&session).unwrap();
                let theirs = harness.last_scored_training_tensor_v4().unwrap();
                assert_eq!(
                    bits_value(&ours.tensor),
                    bits_value(theirs),
                    "{deck} decision {turn}"
                );
                // The payload names the decision it encodes, in protocol
                // spelling: the Spellbench wire calls the seats "p0" and "p1".
                let (seat, seat_index) = match decision.acting_player {
                    PlayerSeatV1::P0 => ("p0", 0),
                    PlayerSeatV1::P1 => ("p1", 1),
                };
                let rows: Vec<u32> = (0..decision.legal_action_count).collect();
                let value = flat_v4_extension_value_v1(&ours, &rows).unwrap();
                assert_eq!(value["step"], decision.step, "{deck} decision {turn}");
                assert_eq!(value["acting_seat"], seat, "{deck} decision {turn}");
                assert!(
                    max_integer(&value) <= 1_u64 << 53,
                    "{deck} decision {turn}: a payload number is not an integer in [0, 2^53]"
                );
                decisions_per_seat[seat_index] += 1;
                checked += 1;
                session
                    .step(decision.episode_id, decision.step, row)
                    .unwrap();
            }
        }
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        assert_eq!(
            first_rod_refusal,
            Some((33, 83, 8, crate::state::Step::Main1))
        );
        assert!(checked >= 400, "only {checked} decisions checked");
        assert!(
            decisions_per_seat.iter().all(|&count| count > 0),
            "decisions per seat (p0, p1): {decisions_per_seat:?}"
        );
    }

    /// Amendment 43.9 (a): the masked observation digest ignores the
    /// opponent's known hand and nothing else. At live decisions of every
    /// deck: adding or changing a known opponent hand card keeps it; a
    /// flipped subtype id, a change to the own known-hand row, a hand count
    /// or a life total changes it; the field is the bridge's member.
    #[test]
    fn masked_observation_digest_ignores_only_the_known_opponent_hand() {
        fn first_subtypes(v: &mut Value) -> Option<&mut Vec<Value>> {
            match v {
                Value::Object(m) => {
                    if m.get("effective_subtype_ids")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
                    {
                        return m
                            .get_mut("effective_subtype_ids")
                            .and_then(Value::as_array_mut);
                    }
                    m.values_mut().find_map(first_subtypes)
                }
                Value::Array(a) => a.iter_mut().find_map(first_subtypes),
                _ => None,
            }
        }
        let digest = |encoded: &EncodedFlatV4V1, o: &Value| {
            let mut e = encoded.clone();
            e.canonical_observation = serde_json::to_vec(o).unwrap();
            known_hand_masked_observation_sha256_v1(&e).unwrap()
        };
        let mut scratch = FlatV4EncodeScratchV1::default();
        let (mut checked, mut flipped) = (0, 0);
        for (index, deck) in DECKS.iter().enumerate() {
            let mut session = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
                700 + index as u64,
                17 + index as u64,
                400,
                40_000,
                [deck.to_string(), deck.to_string()],
            )
            .unwrap();
            for turn in 0..60_u64 {
                let FastActorResponseV1::Decision(decision) = session.current_response() else {
                    break;
                };
                let encoded = encode_flat_v4_tensor_v1(&session, &mut scratch).unwrap();
                let base = known_hand_masked_observation_sha256_v1(&encoded).unwrap();
                let rows: Vec<u32> = (0..decision.legal_action_count).collect();
                let value = with_known_hand_masked_observation_v1(
                    flat_v4_extension_value_v1(&encoded, &rows).unwrap(),
                    &encoded,
                )
                .unwrap();
                assert_eq!(value[KNOWN_HAND_MASKED_OBSERVATION_FIELD_V1], json!(base));
                let observation: Value =
                    serde_json::from_slice(&encoded.canonical_observation).unwrap();
                assert_eq!(digest(&encoded, &observation), base, "{deck} {turn}");
                let card = json!({"stable": {"card_db_id": 7, "controller": "opponent",
                                             "owner": "opponent", "zone": "hand"}});
                let mut known = observation.clone();
                known["known_hand_cards"][1] = json!([card.clone(), card.clone()]);
                assert_eq!(digest(&encoded, &known), base, "{deck} {turn}: known hand");
                let mut own = observation.clone();
                own["known_hand_cards"][0]
                    .as_array_mut()
                    .unwrap()
                    .push(card.clone());
                assert_ne!(digest(&encoded, &own), base, "{deck} {turn}: own row");
                let mut life = observation.clone();
                let total = life["projection"]["life_totals"][1].as_i64().unwrap();
                life["projection"]["life_totals"][1] = json!(total + 1);
                assert_ne!(digest(&encoded, &life), base, "{deck} {turn}: life");
                let mut count = observation.clone();
                let n = count["projection"]["hand_counts"][1].as_u64().unwrap();
                count["projection"]["hand_counts"][1] = json!(n + 1);
                assert_ne!(digest(&encoded, &count), base, "{deck} {turn}: hand count");
                let mut subtype = observation.clone();
                if let Some(ids) = first_subtypes(&mut subtype) {
                    let id = ids[0].as_u64().unwrap();
                    ids[0] = json!(id + 1);
                    assert_ne!(digest(&encoded, &subtype), base, "{deck} {turn}: subtype");
                    flipped += 1;
                }
                checked += 1;
                let row = (turn % u64::from(decision.legal_action_count)) as u32;
                session
                    .step(decision.episode_id, decision.step, row)
                    .unwrap();
            }
        }
        assert!(
            checked >= 200 && flipped >= 50,
            "checked {checked}, flipped {flipped}"
        );
    }

    fn max_integer(value: &Value) -> u64 {
        match value {
            Value::Number(number) => number.as_u64().unwrap_or(u64::MAX),
            Value::Array(items) => items.iter().map(max_integer).max().unwrap_or(0),
            Value::Object(map) => map.values().map(max_integer).max().unwrap_or(0),
            _ => 0,
        }
    }

    #[test]
    fn extension_value_carries_identity_and_row_map() {
        let session = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
            77,
            5,
            400,
            40_000,
            ["Burn".to_string(), "Burn".to_string()],
        )
        .unwrap();
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            panic!("decision")
        };
        let encoded =
            encode_flat_v4_tensor_v1(&session, &mut FlatV4EncodeScratchV1::default()).unwrap();
        let rows: Vec<u32> = (0..decision.legal_action_count).rev().collect();
        let value = flat_v4_extension_value_v1(&encoded, &rows).unwrap();
        assert_eq!(value["schema"], "mtg-kernel-spellbench-flat-v4/v1");
        assert_eq!(
            value["feature_contract_digest"],
            "c4af415a3b0cf1e9c9960dbe2bc2d134c63e9f08206a9a364e113121fea5538b"
        );
        assert_eq!(
            value["feature_encoding_digest"],
            "271c0e5a0fdce75663c897e89a9d7280ab1a3bbb6679bd10ecb5f524991952de"
        );
        // Keep the frozen Pauper identity and check the selected catalog on other builds.
        #[cfg(not(feature = "limited-fdn-fixtures"))]
        assert_eq!(value["card_db_hash"], "0777a48028de38d7");
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        assert_eq!(value["card_db_hash"], "748d36e25484c9f3");
        #[cfg(feature = "standard-magezero-fixtures")]
        assert_eq!(value["card_db_hash"], format!("{KERNEL_CARDDB_HASH:016x}"));
        assert_eq!(value["row_candidate_ids"], json!(rows));
        assert_eq!(value["tensor"].as_object().unwrap().len(), 13);
    }

    #[test]
    fn a_row_map_of_the_wrong_length_is_refused() {
        let session = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
            78,
            6,
            400,
            40_000,
            ["Burn".to_string(), "Burn".to_string()],
        )
        .unwrap();
        let encoded =
            encode_flat_v4_tensor_v1(&session, &mut FlatV4EncodeScratchV1::default()).unwrap();
        let actions = encoded.tensor.common.action_features.len() / 195;
        let rows: Vec<u32> = (0..actions as u32 + 1).collect();
        assert_eq!(
            flat_v4_extension_value_v1(&encoded, &rows),
            Err(FlatV4EncodeErrorV1::RowCount {
                rows: actions + 1,
                tensor_actions: actions
            })
        );
    }

    #[test]
    fn halt_reasons_name_each_encode_failure() {
        for (error, reason) in [
            (
                FlatV4EncodeErrorV1::NotADecision,
                "engine_contract_failure:flat_v4_encode:not_a_decision",
            ),
            (
                FlatV4EncodeErrorV1::Encode("ObservationContract".to_string()),
                "engine_contract_failure:flat_v4_encode:encode:ObservationContract",
            ),
            (
                FlatV4EncodeErrorV1::Tensorize("ObjectOrder".to_string()),
                "engine_contract_failure:flat_v4_encode:tensorize:ObjectOrder",
            ),
            (
                FlatV4EncodeErrorV1::RowCount {
                    rows: 3,
                    tensor_actions: 2,
                },
                "engine_contract_failure:flat_v4_encode:row_count:3:2",
            ),
        ] {
            assert_eq!(error.halt_reason(), reason, "{error:?}");
        }
    }
}
