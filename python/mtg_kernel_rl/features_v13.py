"""Python FlatV9 successor admitting staged Cube trigger-order rows.

Previously admitted observations and actions delegate to the frozen encoder.
The staged feature rows match native OrderTriggers slots, while the complete
ordered occurrence prefix remains an operational binding.
"""
from __future__ import annotations

from dataclasses import replace
from typing import Any

import torch

from . import features_v7 as base
from . import features_v12 as predecessor

FeatureSchemaError = predecessor.FeatureSchemaError
EncodedDecision = predecessor.EncodedDecision
FEATURE_SCHEMA_VERSION = "actor-relative-v13-python-1"
FEATURE_REGISTRY_VERSION = "rust-observation-v10-action-v6-trigger-order-python-1"
ENCODING_CONTRACT_VERSION = "actor-relative-node-graph-22-trigger-order"
NEXT = "choose_trigger_order_next"
MAX_OCCURRENCES = 0xFFFF
PERMUTATION_CAP = 7

_STAGED_ROW = base.ObjectSpec({
    "schema_version": base.I(base.OPERATIONAL_ONLY, maximum=base.U32),
    "selected_index": base.I(base.OPERATIONAL_ONLY, maximum=base.U32),
    "stable_id": base.S(base.FORBIDDEN),
    "display_text": base.Opt(base.S(base.FORBIDDEN), base.FORBIDDEN),
    "semantic": base.ObjectSpec({
        "action_kind": base.E([NEXT]),
        "actor": base.Seat(),
        "source": base.CARD_STABLE_REF,
        "trigger_index": base.I(base.MODEL_INPUT, maximum=MAX_OCCURRENCES),
        "ordered_prefix": base.ListSpec(base.I(base.OPERATIONAL_ONLY, maximum=MAX_OCCURRENCES)),
        "pending_count": base.I(base.MODEL_INPUT, minimum=PERMUTATION_CAP + 1,
                                maximum=MAX_OCCURRENCES),
    }),
})


def feature_contract_fingerprint() -> str:
    return predecessor._digest({
        "registry_version": FEATURE_REGISTRY_VERSION,
        "predecessor": predecessor.feature_contract_fingerprint(),
        "staged_trigger_order": _STAGED_ROW.describe(),
        "operational": "each action binds the same exact ordered occurrence prefix",
    })


def encoding_contract_fingerprint() -> str:
    return predecessor._digest({
        "encoding_version": ENCODING_CONTRACT_VERSION,
        "predecessor": predecessor.encoding_contract_fingerprint(),
        "staged_trigger_order": {
            "kind": "order_triggers (26)",
            "reference": "one pending_sources row with occurrence index and prefix length",
            "remaining": "min(255, pending_count - prefix length)",
            "digest": "choose_trigger_order_next with source, trigger_index, ordered_count, pending_count",
        },
    })


def _staged_menu(observation: dict[str, Any], actions: list[dict[str, Any]]) -> tuple[str, int, list[int]]:
    for row in actions:
        _STAGED_ROW.validate(row, ("legal_action",))
    actor = observation["acting_player"]
    first = actions[0]["semantic"]
    count = first["pending_count"]
    prefix = first["ordered_prefix"]
    chosen = set(prefix)
    if (len(chosen) != len(prefix) or any(index >= count for index in prefix)
            or len(prefix) >= count):
        raise FeatureSchemaError("invalid staged trigger-order prefix")
    if (observation["substep_index"], observation["substep_count"]) != (len(prefix), count):
        raise FeatureSchemaError("staged trigger-order prefix does not match its decision")
    projection = observation["projection"]
    engine = projection["engine_context"]
    group = []
    for pending in engine["pending_triggers"]:
        if pending["controller"] != actor:
            break
        group.append(pending)
    if engine["current_stage"] != "pending_triggers" or len(group) != count:
        raise FeatureSchemaError("staged trigger order lost its pending occurrence group")
    unchosen = [index for index in range(count) if index not in chosen]
    if len(actions) != len(unchosen):
        raise FeatureSchemaError("staged trigger-order menu does not cover the remaining occurrences")
    ids = set()
    for selected, (action, occurrence) in enumerate(zip(actions, unchosen)):
        semantic = action["semantic"]
        stable_id = action["stable_id"]
        if (action["schema_version"] != 5 or action["selected_index"] != selected
                or not stable_id.startswith("legal-action-v5:") or stable_id in ids
                or semantic["actor"] != actor or semantic["pending_count"] != count
                or semantic["ordered_prefix"] != prefix or semantic["trigger_index"] != occurrence
                or (group[occurrence]["source"] is not None
                    and semantic["source"]["arena_id"] != group[occurrence]["source"]["arena_id"])):
            raise FeatureSchemaError("staged trigger-order action disagrees with its exact prefix or occurrence")
        ids.add(stable_id)
    return actor, count, prefix


def _encode_staged(observation: dict[str, Any], actions: list[dict[str, Any]]) -> EncodedDecision:
    actor, count, prefix = _staged_menu(observation, actions)
    length = len(prefix)
    # The predecessor's presentation check knows only one-step surface menus.
    # Substeps are operational fields. Use its unchanged state/object encoder
    # and the nonselectable pass prototype for the inherited action defaults.
    state_input = {**observation, "substep_index": 0, "substep_count": 1}
    proto = {"schema_version": 5, "selected_index": 0, "stable_id": "legal-action-v5:prototype",
             "display_text": None,
             "semantic": {"action_kind": "pass", "actor": actor}}
    encoded = predecessor.encode_decision(state_input, [proto])
    normalized = predecessor.sanitize_observation(predecessor.split_extension(state_input)[0])
    base_obs = predecessor.predecessor._base_observation(normalized)
    if base_obs is None:
        raise FeatureSchemaError("staged trigger order must be an in-game decision")
    registry = base._objects(base_obs)[0]
    features = encoded.action_features.repeat(len(actions), 1)
    features[:, 0] = 0.0
    features[:, 26] = 1.0
    features[:, 49] = min(255, count - length) / 8.0
    features[:, 53] = count / 16.0
    features[:, 61:63] = 1 / 16.0
    features[:, 63] = length / 16.0
    ref_rows, ref_tokens, ref_nodes = [], [], []
    for row, action in enumerate(actions):
        semantic = action["semantic"]
        source = semantic["source"]
        occurrence = semantic["trigger_index"]
        features[row, 52] = occurrence / 16.0
        canonical_source = {key: source[key] for key in ("card_db_id", "owner", "controller", "zone")}
        for seat in ("owner", "controller"):
            canonical_source[seat] = base._relative_seat(canonical_source[seat], actor)
        canonical = {"semantic": {"action_kind": NEXT, "actor": "self", "source": canonical_source,
                                  "trigger_index": occurrence, "ordered_count": length,
                                  "pending_count": count}}
        start = base.ACTION_FEATURE_DIM - base.ACTION_HASH_DIM
        features[row, start:base.ACTION_FEATURE_DIM] = torch.tensor(
            base._digest_features("legal-action", canonical, base.ACTION_HASH_DIM), dtype=torch.float32)
        ref, token = base._action_ref_row("pending_sources", occurrence, source, actor, length)
        ref_rows.append(ref)
        ref_tokens.append(token)
        ref_nodes.append(registry.resolve(source))
    return replace(encoded, action_features=features,
                   action_ref_features=torch.tensor(ref_rows, dtype=torch.float32),
                   action_ref_card_ids=torch.tensor(ref_tokens, dtype=torch.long),
                   action_ref_action_indices=torch.arange(len(actions), dtype=torch.long),
                   action_ref_node_indices=torch.tensor(ref_nodes, dtype=torch.long))


def encode_decision(observation: dict[str, Any], legal_actions: list[dict[str, Any]]) -> EncodedDecision:
    staged = any(isinstance(action, dict) and isinstance(action.get("semantic"), dict)
                 and action["semantic"].get("action_kind") == NEXT for action in legal_actions)
    if staged:
        encoded = _encode_staged(observation, legal_actions)
    else:
        encoded = predecessor.encode_decision(observation, legal_actions)
    schema = replace(encoded.schema, version=FEATURE_SCHEMA_VERSION,
                     registry_version=FEATURE_REGISTRY_VERSION,
                     contract_digest=feature_contract_fingerprint(),
                     encoding_digest=encoding_contract_fingerprint())
    return replace(encoded, schema=schema)
