"""Player-visible links that must survive encoding, independent of the policy."""
from __future__ import annotations

import copy
import json
import unittest
from pathlib import Path

import torch

from mtg_kernel_rl import features_v11 as flat_v8
from mtg_kernel_rl import features_v12 as flat_v9
from test_features_v6 import ward_decision
from test_features_v10 import TENSORS, in_game
from test_features_v12 import encode, with_extension


ROOT = Path(__file__).resolve().parents[2]


def changed(left, right):
    return {key for key in (*TENSORS, "pairing_node_indices")
            if not torch.equal(getattr(left, key), getattr(right, key))}


class PlayerVisibleInputsTests(unittest.TestCase):
    def test_ward_and_grants_bind_to_a_stack_occurrence_not_just_its_source(self):
        for queued in (False, True):
            with self.subTest(queued=queued):
                raw, actions = ward_decision(abilities=True, queued=queued)
                obs = with_extension(raw)
                stack = obs["projection"]["stack"]
                host = stack[0]["source"]
                self.assertEqual(host, stack[1]["source"])
                donor = obs["projection"]["exile"][0]["stable"]
                self.assertNotEqual(host, donor)
                ext = obs["extensions"]
                payment = (ext["queued_ward_payments"][0]["payment"] if queued
                           else ext["pending_ward_payment"])

                def score_inputs():
                    return flat_v9.encode_decision(copy.deepcopy(obs), copy.deepcopy(actions))

                first = score_inputs()
                payment["targeting_stack_index"] = 1
                second = score_inputs()
                self.assertEqual(changed(first, second), {"state", "edge_features"})
                granted = []
                for slot in (0, 1):
                    record = {"stack_index": slot, "host": host, "donor": donor,
                              "printed_ability_ordinal": 0}
                    stack[slot]["granted_ability"] = [donor, 0]
                    ext["flat_v9"]["granted_abilities_v1"] = [record]
                    granted.append(score_inputs())
                    self.assertEqual(changed(second, granted[-1]), {"state"})
                    record["printed_ability_ordinal"] = 1
                    with self.assertRaisesRegex(flat_v9.FeatureSchemaError, "differ from the public context"):
                        score_inputs()
                    stack[slot]["granted_ability"][1] = 1
                    self.assertEqual(changed(granted[-1], score_inputs()), {"state"})
                    del stack[slot]["granted_ability"]
                self.assertEqual(changed(*granted), {"state"})

    def test_end_of_turn_haste_changes_the_effect_edge_without_a_source(self):
        obs = with_extension(in_game())
        effect = obs["projection"]["continuous_effects"][0]
        self.assertEqual(effect["duration"], "end_of_turn")
        self.assertFalse(effect["grants_haste"])
        self.assertIsNone(effect["source"])
        original = encode(obs)
        effect["grants_haste"] = True
        granted = encode(obs)
        self.assertEqual(changed(original, granted), {"state", "edge_features"})
        effect["grants_haste"] = False
        self.assertFalse(changed(original, encode(obs)))

    def test_partial_block_pairs_survive_the_flat_v9_extension_in_both_seats(self):
        fixture = json.loads((ROOT / "data/flat_policy_v8/blocker_parity_fixture_v1.json").read_bytes())
        self.assertEqual(fixture["feature_contract_digest"], flat_v8.feature_contract_fingerprint())
        self.assertEqual({c["observation"]["acting_player"] for c in fixture["cases"]}, {"p0", "p1"})
        for case in fixture["cases"]:
            obs, actions = case["observation"], case["legal_actions"]
            with self.subTest(kind=case["kind"], actor=obs["acting_player"]):
                # Reuse the Rust V8 reference pairs. Only the extra V9 fields
                # are synthetic here, not the blocker picks or their legal order.
                old = flat_v8.encode_decision(obs, actions)
                new = flat_v9.encode_decision(with_extension(obs), actions)
                pairs = case["tensor"]["pairing_node_indices"]
                self.assertTrue(pairs)
                self.assertEqual(new.pairing_node_indices.flatten().tolist(), pairs)
                self.assertTrue(torch.equal(old.state, new.state[:old.state.numel()]))
                old_width = old.object_features.size(1)
                self.assertTrue(torch.equal(old.object_features, new.object_features[:, :old_width]))
                self.assertEqual(changed(old, new), {"state", "object_features"})
