"""The staged Cube encoder is additive over the frozen Python contracts."""
from __future__ import annotations

import copy
import hashlib
import json
import os
from pathlib import Path
import unittest

import torch

from fixtures import legal_actions
from mtg_kernel_rl import features_v10 as v10, features_v12 as v12, features_v13 as v13
from test_features_v10 import TENSORS, in_game, pregame
from test_features_v12 import with_extension
from test_features_v12_action_coverage import RECORDED_SCHEMA


ROOT = Path(__file__).resolve().parents[2]


def staged(count: int, prefix: list[int]) -> tuple[dict, list[dict]]:
    obs = with_extension(in_game())
    actor = obs["acting_player"]
    p = obs["projection"]
    source = p["battlefield"][0][0]["stable"]
    obs["substep_index"] = len(prefix)
    obs["substep_count"] = count
    p["engine_context"]["current_stage"] = "pending_triggers"
    p["engine_context"]["pending_triggers"] = [
        {"source": source, "controller": actor, "kicked": False, "trigger_kind": "triggered_ability"}
        for _ in range(count)
    ]
    candidates = [index for index in range(count) if index not in prefix]
    actions = [
        {"schema_version": 5, "selected_index": selected, "stable_id": f"legal-action-v5:{selected}",
         "display_text": None,
         "semantic": {"action_kind": v13.NEXT, "actor": actor, "source": source,
                      "pending_count": count, "ordered_prefix": prefix[:], "trigger_index": occurrence}}
        for selected, occurrence in enumerate(candidates)
    ]
    return obs, actions


def freeze_pending_sources(obs: dict, actions: list[dict], *sources: dict) -> list[dict]:
    pending = obs["projection"]["engine_context"]["pending_triggers"]
    history = obs["extensions"]["historical_public_sources"]
    for position, source in enumerate(sources):
        pending[position]["source"] = None
        actions[position]["semantic"]["source"] = source
        history.append({"context": {"kind": "pending_trigger", "position": position},
                        "source": source, "stack_item_kind": "triggered_ability"})
    return history


class SuccessorTests(unittest.TestCase):
    def test_frozen_v7_source_and_identity(self):
        descriptor = json.loads((ROOT / "data/flat_policy_v7/feature_contract_v7.json").read_text())
        self.assertEqual(v10.feature_contract_fingerprint(), descriptor["feature_contract_digest"])
        self.assertEqual(v10.encoding_contract_fingerprint(), descriptor["feature_encoding_digest"])
        self.assertEqual(hashlib.sha256((ROOT / descriptor["features_source_path"]).read_bytes()).hexdigest(),
                         descriptor["features_source_sha256"])

    def test_old_cube_observations_have_identical_tensor_bytes(self):
        london = [
            {"schema_version": 5, "selected_index": i, "stable_id": f"legal-action-v5:{i}",
             "display_text": None,
             "semantic": {"action_kind": "choose_london_mulligan", "actor": "p0",
                          "mulligan_count": 0, "mulligan": value}}
            for i, value in enumerate((False, True))
        ]
        for obs, actions in ((with_extension(in_game()), legal_actions()),
                             (with_extension(pregame()), london)):
            before = v12.encode_decision(obs, actions)
            after = v13.encode_decision(obs, actions)
            self.assertNotEqual(before.schema.contract_digest, after.schema.contract_digest)
            for name in (*TENSORS, "pairing_node_indices"):
                self.assertEqual(getattr(before, name).numpy().tobytes(),
                                 getattr(after, name).numpy().tobytes(), name)

    def test_staged_rows_encode_in_v12_as_in_v13_and_256_are_encodable(self):
        # Design v8 B33: V12 encodes staged rows with V13's rows, bit for bit;
        # the frozen FlatV7 encoder still refuses them.
        obs, actions = staged(256, [])
        with self.assertRaises(v13.FeatureSchemaError):
            v10.encode_decision(v12.split_extension(obs)[0], actions)
        encoded = v13.encode_decision(obs, actions)
        in_v12 = v12.encode_decision(obs, actions)
        for name in (*TENSORS, "pairing_node_indices"):
            self.assertEqual(getattr(in_v12, name).numpy().tobytes(),
                             getattr(encoded, name).numpy().tobytes(), name)
        self.assertEqual(encoded.action_features.shape[0], 256)
        self.assertTrue(torch.all(encoded.action_features[:, 26] == 1))
        self.assertEqual(encoded.action_features[255, 49].item(), 255 / 8)
        self.assertEqual(encoded.action_features[255, 52:54].tolist(), [255 / 16, 256 / 16])
        self.assertEqual(encoded.action_ref_action_indices.tolist(), list(range(256)))
        self.assertEqual(encoded.action_ref_features[-1, -2:].tolist(), [255 / 32, 0])

    def test_raw_production_flat_v9_staged_decisions_match_native_bit_for_bit(self):
        """The Limited producer's staged decisions
        (``the_native_scorer_accepts_a_group_of_256_occurrences``): 256 and 255
        remaining occurrences, hidden and known library sources, nonempty
        prefixes. CI's Limited group writes the export and requires it (round 7
        pre-review, finding 2)."""
        from flat_v9_exports import export_path

        cases = json.loads(Path(export_path("MTG_KERNEL_STAGED_TRIGGER_PARITY_OUT")).read_text())
        self.assertEqual([len(case["legal_actions"]) for case in cases], [256, 255, 8, 7, 8, 7])
        self.assertEqual([len(case["observation"]["extensions"][v13.KNOWN_SOURCES]) for case in cases],
                         [0, 0, 0, 0, 2, 2])
        for index, case in enumerate(cases):
            self.assertEqual(sorted(case["tensor"]), sorted((*TENSORS, "pairing_node_indices")),
                             f"case {index}: the exported tensors")
            encoded = v13.encode_decision(case["observation"], case["legal_actions"])
            for name, expected in case["tensor"].items():
                actual = getattr(encoded, name)
                expected = torch.tensor(expected, dtype=actual.dtype).reshape(actual.shape)
                self.assertEqual(actual.numpy().tobytes(), expected.numpy().tobytes(),
                                 f"case {index} {name}")
        known = cases[-1]
        observation, actions = known["observation"], known["legal_actions"]
        binding = observation["extensions"][v13.KNOWN_SOURCES][0]
        borrowed = next(card["card"]["stable"] for card in observation["known_library_cards"][0]
                        if card["card"]["stable"] != binding["source"])
        action = next(row for row in actions if row["semantic"]["trigger_index"] == binding["position"])
        action["semantic"]["source"] = borrowed
        with self.assertRaisesRegex(v13.FeatureSchemaError, "exact prefix or occurrence"):
            v13.encode_decision(observation, actions)

    def assert_staged_cases_match_native_and_v12(self, name: str) -> None:
        """Every exported case of the family P session ``name`` (both seats,
        with its renumbered and substituted cases): V13 equals Rust and V12
        on all 14 tensors and the pairing."""
        from flat_v9_exports import export_path, exports_required

        fixture = json.loads(Path(export_path("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT")).read_text())
        if fixture["schema"] == RECORDED_SCHEMA:
            if exports_required():
                self.fail("MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS=1 requires the fixture export, "
                          "not a recorded-state export")
            self.skipTest("the recorded-state export holds no fixture cases")
        for seat in ("p0", "p1"):
            run = f"{name}-{seat}"
            cases = [case for case in fixture["encoded"] if case["label"].split("/", 1)[0] == run]
            self.assertTrue(cases, run)
            for case in cases:
                observation, actions = case["observation"], case["legal_actions"]
                encoded = v13.encode_decision(observation, actions)
                in_v12 = v12.encode_decision(observation, actions)
                for tensor in (*TENSORS, "pairing_node_indices"):
                    with self.subTest(case=case["label"], tensor=tensor):
                        actual = getattr(encoded, tensor)
                        native = torch.tensor(case["tensor"][tensor], dtype=actual.dtype)
                        prior = getattr(in_v12, tensor)
                        self.assertEqual(actual.shape, prior.shape)
                        self.assertEqual(actual.dtype, prior.dtype)
                        self.assertEqual(actual.numpy().tobytes(), native.numpy().tobytes())
                        self.assertEqual(actual.numpy().tobytes(), prior.numpy().tobytes())

    def test_staged_hidden_sources_above_a_stack_target_match_native_and_v12(self):
        self.assert_staged_cases_match_native_and_v12("p-staged-hidden-stack-target")

    def test_staged_granted_face_down_source_matches_native_and_v12(self):
        """Round 7, finding 2: Nadu's trigger from the actor's own face-down
        manifest in a staged group. Its row carries the card the looker
        knows, as native's ordinary action object does."""
        self.assert_staged_cases_match_native_and_v12("p-staged-granted-manifest-source")

    def test_required_exports_never_skip_a_staged_comparison(self):
        """Round 7 pre-review, findings 2 and 3: with every export required
        (CI's parity steps), a missing raw staged export and a recorded-state
        export at the coverage path each fail the comparison instead of
        skipping it."""
        from unittest.mock import patch
        import tempfile

        def outcome(run) -> str:
            try:
                run()
            except unittest.SkipTest:
                return "skipped"
            except AssertionError as error:
                return f"failed: {error}"
            return "passed"

        recorded = {"schema": RECORDED_SCHEMA, "encoded": [], "refused": []}
        with tempfile.TemporaryDirectory() as root:
            path = Path(root, "recorded.json")
            path.write_text(json.dumps(recorded), encoding="utf-8")
            environment = {"MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS": "1", "MTG_KERNEL_STAGED_TRIGGER_PARITY_OUT": "",
                           "MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT": str(path)}
            with patch.dict(os.environ, environment):
                raw = outcome(self.test_raw_production_flat_v9_staged_decisions_match_native_bit_for_bit)
                staged = outcome(lambda: self.assert_staged_cases_match_native_and_v12(
                    "p-staged-hidden-stack-target"))
            with patch.dict(os.environ, {**environment, "MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS": "0"}):
                standalone = outcome(lambda: self.assert_staged_cases_match_native_and_v12(
                    "p-staged-hidden-stack-target"))
        self.assertIn("MTG_KERNEL_STAGED_TRIGGER_PARITY_OUT is not set", raw)
        self.assertTrue(raw.startswith("failed"), raw)
        self.assertTrue(staged.startswith("failed") and "requires the fixture export" in staged, staged)
        self.assertEqual(standalone, "skipped")

    def test_known_library_source_requires_exact_occurrence_and_live_known_row(self):
        obs, actions = staged(8, [])
        pending = obs["projection"]["engine_context"]["pending_triggers"]
        visible = pending[0]["source"]
        known = {**visible, "zone": "Library", "arena_id": 1000, "zone_change_count": 1}
        borrowed = {**known, "arena_id": 1001}
        obs["known_library_cards"][0] = [
            {"position": position, "card": {"stable": source, "card_name": "Forest"}}
            for position, source in enumerate((known, borrowed))
        ]
        obs["extensions"][v13.KNOWN_SOURCES] = bindings = [
            {"position": 0, "source": known}, {"position": 1, "source": known},
        ]
        for position in (0, 1):
            pending[position]["source"] = None
            actions[position]["semantic"]["source"] = known
        encoded = v13.encode_decision(obs, actions)
        first, second = encoded.action_ref_node_indices[:2].tolist()
        self.assertEqual(first, second)
        self.assertEqual(encoded.object_groups[first].item(), v13.base._group_id("known_library_self"))

        actions[0]["semantic"]["source"] = borrowed
        with self.assertRaisesRegex(v13.FeatureSchemaError, "exact prefix or occurrence"):
            v13.encode_decision(obs, actions)
        actions[0]["semantic"]["source"] = known
        bindings[0]["source"] = {**known, "zone_change_count": 2}
        with self.assertRaisesRegex(v13.FeatureSchemaError, "invalid known staged trigger source"):
            v13.encode_decision(obs, actions)

    def test_hidden_trigger_sources_are_authorized_by_position(self):
        obs, actions = staged(8, [])
        visible = actions[0]["semantic"]["source"]
        detached = {**visible, "arena_id": 1000}
        history = freeze_pending_sources(obs, actions, detached, detached)

        encoded = v13.encode_decision(obs, actions)
        first, second = encoded.action_ref_node_indices[:2].tolist()
        self.assertNotEqual(first, second)
        self.assertEqual([first, second], encoded.object_node_ids[-2:].tolist())
        self.assertEqual(encoded.object_card_ids[first], encoded.object_card_ids[second])
        self.assertEqual(encoded.edge_source_indices[-2:].tolist(), [first, second])

        bad = copy.deepcopy(actions)
        bad[0]["semantic"]["source"] = visible
        with self.assertRaisesRegex(v13.FeatureSchemaError, "exact prefix or occurrence"):
            v13.encode_decision(obs, bad)
        bad[0]["semantic"]["source"] = {**detached, "zone_change_count": detached["zone_change_count"] + 1}
        with self.assertRaisesRegex(v13.FeatureSchemaError, "exact prefix or occurrence"):
            v13.encode_decision(obs, bad)

        history[1]["context"]["position"] = 0
        with self.assertRaisesRegex(v13.FeatureSchemaError, "historical pending trigger source position"):
            v13.encode_decision(obs, actions)
        history.pop()
        with self.assertRaisesRegex(v13.FeatureSchemaError, "exact source record"):
            v13.encode_decision(obs, actions)

    def test_frozen_trigger_incarnation_rejects_conflicting_frozen_and_observed_identity(self):
        for field, changed in (("card_db_id", 0), ("owner", "p1"), ("zone", "Graveyard")):
            for against in ("frozen", "observed"):
                with self.subTest(field=field, against=against):
                    obs, actions = staged(8, [])
                    source = actions[0]["semantic"]["source"]
                    self.assertNotEqual(source[field], changed)
                    if against == "frozen":
                        detached = {**source, "arena_id": 1000}
                        freeze_pending_sources(obs, actions, detached, {**detached, field: changed})
                    else:
                        conflict = {**source, field: changed}
                        freeze_pending_sources(obs, actions, conflict, conflict)
                    with self.assertRaisesRegex(v13.FeatureSchemaError, "immutable facts of the same incarnation"):
                        v13.encode_decision(obs, actions)

    def test_frozen_trigger_incarnation_preserves_historical_controller_differences(self):
        obs, actions = staged(8, [])
        source = actions[0]["semantic"]["source"]
        freeze_pending_sources(obs, actions, source, {**source, "controller": "p1"})
        encoded = v13.encode_decision(obs, actions)
        frozen_first, frozen_second, live = encoded.action_ref_node_indices[:3].tolist()
        self.assertEqual(len({frozen_first, frozen_second, live}), 3)
        self.assertEqual(encoded.object_card_ids[[frozen_first, frozen_second, live]].tolist(),
                         [encoded.object_card_ids[live].item()] * 3)

    def test_frozen_trigger_incarnation_checks_observed_fields_before_sanitization(self):
        obs, actions = staged(8, [])
        source = {**actions[0]["semantic"]["source"], "arena_id": 1000}
        freeze_pending_sources(obs, actions, source)
        obs["projection"]["engine_context"]["planeswalkers"] = [
            {"permanent": {**source, "card_db_id": 0}, "loyalty": 1},
        ]
        with self.assertRaisesRegex(v13.FeatureSchemaError, "immutable facts of the same incarnation"):
            v13.encode_decision(obs, actions)

    def test_substep_metadata_must_use_integer_types(self):
        obs, actions = staged(8, [])
        for key, malformed in (("substep_index", False), ("substep_count", 8.0)):
            with self.subTest(key=key):
                with self.assertRaisesRegex(v13.FeatureSchemaError, "prefix does not match its decision"):
                    v13.encode_decision({**obs, key: malformed}, actions)

    def test_same_mask_cannot_mix_ordered_prefixes(self):
        obs, actions = staged(8, [5, 0])
        other_obs, other_actions = staged(8, [0, 5])
        first = v13.encode_decision(obs, actions)
        second = v13.encode_decision(other_obs, other_actions)
        self.assertTrue(torch.equal(first.action_features, second.action_features))
        bad = copy.deepcopy(actions)
        bad[0] = other_actions[0]
        with self.assertRaisesRegex(v13.FeatureSchemaError, "exact prefix"):
            v13.encode_decision(obs, bad)
