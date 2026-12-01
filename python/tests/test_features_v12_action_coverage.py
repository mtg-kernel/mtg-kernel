"""FlatV9 action coverage (Cube lead design ``FLAT-V9-ACTION-COVERAGE-DESIGN.md``,
families I, L, S, W and P): the Python reference's fail-before-fix baseline.

Reads the cases ``flat_v9_coverage_cases_for_python`` (in
``mtg-kernel/src/flat_v9_action_coverage_tests.rs``) writes to
``MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT``:

- ``encoded``: family P decisions Rust encodes through the Cube parity
  exporter. The current reference refuses or disagrees with each one.
- ``refused``: the observation and menu of each decision Rust refuses. The
  current reference refuses each one whose observation Rust can build.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import unittest

import torch

from mtg_kernel_rl import features_v12 as v12


SEATS = ("p0", "p1")
FAMILY_P = ("p-attack-target", "p-damage-range", "p-force-of-will-pitch", "p-lone-mox-diamond",
            "p-doomsday-pile", "p-doomsday-mixed-picks", "p-staged-trigger-order")

# Today's outcome of each family P case, by label without the seat: the
# leading text of ``outcome``. The damage range fails on its observation's
# ``foundations_combat`` before its rows, and Doomsday's pile on the
# decision-local library check.
EXPECTED_P: dict[str, str] = {
    "p-attack-target": "refuses: legal_action.semantic.action_kind has unsupported variant 'choose_attack_target'",
    "p-damage-range": "refuses: observation.projection fields mismatch: missing=[] extra=['foundations_combat']",
    "p-force-of-will-pitch": "refuses: legal_action.semantic.cost_kind must be one of",
    "p-lone-mox-diamond": "refuses: choose_effect_option.option_count must be at least two",
    "p-doomsday-pile": "refuses: decision-local library must exist exactly for an active search-result choice",
    "p-doomsday-mixed-picks": "refuses: decision-local library must exist exactly for an active search-result choice",
    "p-staged-trigger-order": (
        "refuses: legal_action.semantic.action_kind has unsupported variant 'choose_trigger_order_next'"),
}


def outcome(case: dict) -> str:
    """``refuses: <message>``, ``raises <type>: <message>``, ``differs: <tensors>``,
    ``encodes`` (a case with no Rust tensors) or ``matches``."""
    try:
        encoded = v12.encode_decision(case["observation"], case["legal_actions"])
    except v12.FeatureSchemaError as error:
        return f"refuses: {error}"
    except Exception as error:  # noqa: BLE001: any other failure is the baseline too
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


class ActionCoverageBaselineTests(unittest.TestCase):
    fixture: dict

    @classmethod
    def setUpClass(cls) -> None:
        path = os.environ.get("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT")
        if not path:
            raise unittest.SkipTest("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT is not set")
        cls.fixture = json.loads(Path(path).read_text())

    def test_the_export_is_for_this_contract(self):
        self.assertEqual(self.fixture["schema"], "flat-policy-v9-cube-coverage-cases-1")
        self.assertEqual(self.fixture["feature_contract_digest"], v12.feature_contract_fingerprint())

    def test_the_reference_fails_every_family_p_case(self):
        labels = [case["label"] for case in self.fixture["encoded"]]
        self.assertEqual(labels, [f"{name}-{seat}" for seat in SEATS for name in FAMILY_P])
        observed = {}
        for case in self.fixture["encoded"]:
            result = outcome(case)
            print(f"{case['label']}: {result}")
            observed[case["label"]] = result
        for label, result in observed.items():
            with self.subTest(case=label):
                self.assertNotEqual(result, "matches", "the reference already encodes this Cube row")
                name = label.rsplit("-", 1)[0]
                self.assertIn(name, EXPECTED_P, f"unpinned outcome {result!r}")
                self.assertTrue(result.startswith(EXPECTED_P[name]), result)

    def test_the_reference_refuses_every_rust_refusal_it_can_read(self):
        self.assertTrue(self.fixture["refused"])
        unreadable = []
        for case in self.fixture["refused"]:
            if case["observation"] is None:
                unreadable.append(case["label"])
                print(f"{case['label']}: Rust {case['rust']}, no observation")
                continue
            result = outcome(case)
            print(f"{case['label']}: Rust {case['rust']} at {case['menu']}; reference {result}")
            with self.subTest(case=case["label"]):
                self.assertTrue(result.startswith(("refuses", "raises")), result)
        print(f"{len(unreadable)} refusals without an observation")


if __name__ == "__main__":
    unittest.main()
