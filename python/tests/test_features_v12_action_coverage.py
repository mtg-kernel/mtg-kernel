"""FlatV9 action coverage (Cube lead design ``FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md``,
families I, L, S, W and P): the Python reference against Rust, bit for bit.

Reads the cases ``flat_v9_coverage_cases_for_python`` (in
``mtg-kernel/src/flat_v9_action_coverage_tests.rs``) writes to
``MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT``:

- ``encoded``: every decision Rust encodes, the family P parity cases and
  every decision the family scenarios visit, with every tensor. The
  reference must encode each one bit for bit.
- ``refused``: the observation and menu of each decision Rust refuses. The
  reference must refuse each one whose observation Rust can build.
"""
from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import unittest

import torch

from mtg_kernel_rl import features_v12 as v12


SEATS = ("p0", "p1")
FAMILY_P = ("p-attack-target", "p-damage-range", "p-force-of-will-pitch", "p-lone-mox-diamond",
            "p-doomsday-pile", "p-doomsday-mixed-picks", "p-staged-trigger-order")
# Ruling B-F: no Cube session enables foundations combat, so the damage
# range is unreachable in M3. Its rows stay refused by the reference.
UNREACHABLE = ("p-damage-range",)


def outcome(case: dict) -> str:
    """``refuses: <message>``, ``raises <type>: <message>``, ``differs: <tensors>``,
    ``encodes`` (a case with no Rust tensors) or ``matches``."""
    try:
        encoded = v12.encode_decision(case["observation"], case["legal_actions"])
    except v12.FeatureSchemaError as error:
        return f"refuses: {error}"
    except Exception as error:  # noqa: BLE001: any other failure is reported as is
        return f"raises {type(error).__name__}: {error}"
    if "tensor" not in case:
        return "encodes"
    differs = []
    for name, expected in case["tensor"].items():
        actual = getattr(encoded, name)
        want = torch.tensor(expected, dtype=actual.dtype)
        if want.numel() != actual.numel():
            differs.append(f"{name} {tuple(actual.shape)} vs {want.numel()} values")
            continue
        want = want.reshape(actual.shape)
        same = (torch.equal(actual.view(torch.int32), want.view(torch.int32))
                if actual.dtype == torch.float32 else torch.equal(actual, want))
        if not same:
            differs.append(name)
    return f"differs: {', '.join(differs)}" if differs else "matches"


class ActionCoverageParityTests(unittest.TestCase):
    fixture: dict

    @classmethod
    def setUpClass(cls) -> None:
        path = os.environ.get("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT")
        if not path:
            raise unittest.SkipTest("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT is not set")
        cls.fixture = json.loads(Path(path).read_text())

    def test_the_export_is_for_this_contract(self):
        self.assertEqual(self.fixture["schema"], "flat-policy-v9-cube-coverage-cases-2")
        self.assertEqual(self.fixture["feature_contract_digest"], v12.feature_contract_fingerprint())

    def test_the_reference_matches_every_encoded_case(self):
        labels = [case["label"] for case in self.fixture["encoded"]]
        for name in FAMILY_P:
            for seat in SEATS:
                self.assertIn(f"{name}-{seat}", labels)
        failures = []
        kept_refusals = 0
        for case in self.fixture["encoded"]:
            result = outcome(case)
            if result != "matches":
                print(f"{case['label']}: {result}")
            name = case["label"].rsplit("-", 1)[0]
            if name in UNREACHABLE:
                continue
            # A base success outside v8's family P may keep the frozen
            # chain's refusal (for example a pending effect while triggers
            # wait); it must never encode differently.
            if case.get("admitted") is False and result.startswith("refuses"):
                kept_refusals += 1
                continue
            if result != "matches":
                failures.append((case["label"], result))
        print(f"{kept_refusals} base successes keep the frozen reference's refusal")
        self.assertEqual(failures, [])

    def marked_cases(self) -> list[dict]:
        return [case for case in self.fixture["encoded"]
                if "interposed_effect_choice" in case["observation"]["extensions"]["flat_v9"]]

    def test_pending_trigger_records_reach_the_reference(self):
        """B6, B21: the ordinary export carries V7 history; without its
        PendingTrigger records the reference no longer matches Rust."""
        cases = [case for case in self.fixture["encoded"]
                 if any(record["context"]["kind"] == "pending_trigger"
                        for record in case["observation"]["extensions"]["historical_public_sources"])]
        self.assertTrue(cases)
        for case in cases:
            stripped = copy.deepcopy(case)
            records = stripped["observation"]["extensions"]["historical_public_sources"]
            records[:] = [record for record in records if record["context"]["kind"] != "pending_trigger"]
            with self.subTest(case=case["label"]):
                self.assertEqual(outcome(case), "matches")
                self.assertNotEqual(outcome(stripped), "matches")

    def test_interposed_markers_bind_their_issuers(self):
        issuers = {case["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]["issuer"]
                   for case in self.marked_cases()}
        self.assertTrue({"painter", "phantasmal_image_copy", "superior_spider_man_copy", "miracle"} <= issuers,
                        issuers)

    def test_inconsistent_interposed_markers_refuse(self):
        """B25: an inconsistent count for each issuer, a mismatched source and a
        ChooseEffectTarget menu carrying a marker each refuse."""
        marked = self.marked_cases()
        self.assertTrue(marked)
        base = marked[0]
        for issuer in v12.INTERPOSED_ISSUERS:
            for case in marked + [base]:
                marker = case["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]
                if marker["issuer"] == issuer or case is base:
                    break
            altered = copy.deepcopy(case)
            marker = altered["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]
            marker["issuer"] = issuer
            marker["option_count"] += 1
            with self.subTest(issuer=issuer, variant="count"):
                self.assertTrue(outcome(altered).startswith("refuses"), outcome(altered))
        for case in marked:
            altered = copy.deepcopy(case)
            marker = altered["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]
            pending = altered["observation"]["projection"]["engine_context"]["pending_effect"]
            marker["source"] = copy.deepcopy(pending["source"])
            with self.subTest(case=case["label"], variant="source"):
                self.assertTrue(outcome(altered).startswith("refuses"), outcome(altered))
        targets = [case for case in self.fixture["encoded"]
                   if case["legal_actions"] and all(action["semantic"]["action_kind"] in (
                       "choose_effect_target", "finish_effect_selection") for action in case["legal_actions"])]
        self.assertTrue(targets)
        altered = copy.deepcopy(targets[0])
        altered["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"] = copy.deepcopy(
            base["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"])
        self.assertTrue(outcome(altered).startswith("refuses"), outcome(altered))

    def test_the_reference_refuses_every_rust_refusal_it_can_read(self):
        unreadable = []
        for case in self.fixture["refused"]:
            if case["observation"] is None:
                unreadable.append(case["label"])
                continue
            result = outcome(case)
            with self.subTest(case=case["label"]):
                self.assertTrue(result.startswith(("refuses", "raises")), result)
        print(f"{len(unreadable)} refusals without an observation")


if __name__ == "__main__":
    unittest.main()
