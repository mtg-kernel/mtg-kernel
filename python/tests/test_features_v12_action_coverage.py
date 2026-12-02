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

The recorded-state export of ``flat_v9_b21_on_recorded_states``
(``MTG_KERNEL_FLAT_V9_B21_EXPORT_OUT``, schema
``flat-policy-v9-b21-recorded-cases-1``) is read the same way: every encoded
case must match, and the checks that need the fixtures' own cases skip.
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
COVERAGE_SCHEMA = "flat-policy-v9-cube-coverage-cases-2"
RECORDED_SCHEMA = "flat-policy-v9-b21-recorded-cases-1"
FAMILY_P = ("p-attack-target", "p-damage-range", "p-force-of-will-pitch", "p-lone-mox-diamond",
            "p-staged-hidden-stack-target",
            "p-doomsday-pile", "p-doomsday-mixed-picks", "p-staged-trigger-order")
# B21's departed hidden-source target session (round 3), exported with its
# transformations.
B21_SESSIONS = ("s-departed-hidden-target",)
# Ruling B-F: no Cube session enables foundations combat, so the damage
# range is unreachable in M3. Its rows stay refused by the reference.
UNREACHABLE = ("p-damage-range",)
# The base successes on which the reference keeps V7's refusal of a pending
# effect beside waiting pending triggers (features_v7.py:2717). B26 requires
# V12's validator copy to equal V7's apart from exceptions (a)-(f), so it
# refuses them as V7 does, while Rust encodes them: Brainstorm's own
# put-back while the drawn Fanatic's miracle trigger waits, and Flash's own
# choice while the entering creature's triggers wait. A reviewed validator
# extension is tracked in mtg-kernel/mtg-kernel#1111. Any other refusal fails.
V7_COEXISTENCE_ERROR = "engine pending contexts do not match a permitted Rust coexistence shape"
V7_COEXISTENCE_REFUSALS = frozenset(
    f"{name}-{seat}/actor/step-{step}"
    for seat in ("p0", "p1")
    for name, steps in (("brainstorm-miracle-cast", (4, 5)), ("brainstorm-miracle-decline", (4, 5)),
                        ("flash-image-both", (5,)), ("flash-spider-man-both", (5,)))
    for step in steps
)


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
        cls.recorded = cls.fixture["schema"] == RECORDED_SCHEMA

    def fixture_only(self) -> None:
        """Skip a check that needs the fixtures' own cases on a recorded-state
        export."""
        if self.recorded:
            self.skipTest("the recorded-state export holds no fixture cases")

    def test_the_export_is_for_this_contract(self):
        self.assertIn(self.fixture["schema"], (COVERAGE_SCHEMA, RECORDED_SCHEMA))
        self.assertEqual(self.fixture["feature_contract_digest"], v12.feature_contract_fingerprint())

    def test_the_reference_matches_every_encoded_case(self):
        labels = [case["label"] for case in self.fixture["encoded"]]
        self.assertTrue(labels)
        if not self.recorded:
            for name in FAMILY_P + B21_SESSIONS:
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
            if case["label"] in V7_COEXISTENCE_REFUSALS:
                # B26 keeps V7's coexistence refusal for exactly these base
                # successes (see V7_COEXISTENCE_REFUSALS); they must still
                # refuse, never encode differently.
                self.assertEqual(case.get("admitted"), False, case["label"])
                if result == "refuses: " + V7_COEXISTENCE_ERROR:
                    kept_refusals += 1
                    continue
            if result != "matches":
                failures.append((case["label"], result))
        print(f"{kept_refusals} base successes keep V7's coexistence refusal")
        self.assertEqual(failures, [])
        if not self.recorded:
            self.assertEqual(kept_refusals, len(V7_COEXISTENCE_REFUSALS))

    def marked_cases(self) -> list[dict]:
        return [case for case in self.fixture["encoded"]
                if "interposed_effect_choice" in case["observation"]["extensions"]["flat_v9"]]

    def test_pending_trigger_records_reach_the_reference(self):
        """B6, B21: the ordinary export carries V7 history; without its
        PendingTrigger records the reference no longer matches Rust."""
        self.fixture_only()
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
        self.fixture_only()
        issuers = {case["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]["issuer"]
                   for case in self.marked_cases()}
        self.assertTrue({"painter", "phantasmal_image_copy", "superior_spider_man_copy", "miracle"} <= issuers,
                        issuers)

    def test_inconsistent_interposed_markers_refuse(self):
        """B25: an inconsistent count for each issuer, a mismatched source and a
        ChooseEffectTarget menu carrying a marker each refuse."""
        self.fixture_only()
        marked = self.marked_cases()
        self.assertTrue(marked)
        base = marked[0]

        def issuer_of(case: dict) -> str:
            return case["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]["issuer"]

        for issuer in v12.INTERPOSED_ISSUERS:
            # The issuer's own fixture when the export has one, otherwise the
            # first marked case relabeled to that issuer.
            case = next((case for case in marked if issuer_of(case) == issuer), base)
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

    def test_a_mox_diamond_marker_without_a_hand_land_binds(self):
        """B25 with no land in hand: Rust offers Mox Diamond's single option
        and omits the empty hand-land list. The binding accepts the list
        omitted or empty, and refuses a count or a card the hand does not
        support. The Cube fixtures reach Mox Diamond's entry only after the
        effect that put it there has finished (Tinker's included), so a
        Painter menu's suspended Flash stands in for that effect."""
        self.fixture_only()
        case = next(case for case in self.marked_cases()
                    if case["observation"]["extensions"]["flat_v9"]["interposed_effect_choice"]["issuer"] == "painter")
        observation = copy.deepcopy(case["observation"])
        marker = observation["extensions"]["flat_v9"]["interposed_effect_choice"]
        marker.update(issuer="mox_diamond", option_count=1, evidence={})

        def rows(count: int) -> list[dict]:
            built = []
            for index in range(count):
                row = copy.deepcopy(case["legal_actions"][0])
                row["semantic"].update(option_index=index, option_count=count)
                built.append(row)
            return built

        v12._validate_interposed_menu(observation, rows(1), marker)
        v12._validate_interposed_menu(observation, rows(1), {**marker, "evidence": {"cards": []}})
        with self.assertRaises(v12.FeatureSchemaError):
            v12._validate_interposed_menu(observation, rows(2), {**marker, "option_count": 2})
        not_in_hand = next(card["stable"] for cards in observation["projection"]["battlefield"] for card in cards)
        with self.assertRaises(v12.FeatureSchemaError):
            v12._validate_interposed_menu(observation, rows(2), {**marker, "option_count": 2,
                                                                 "evidence": {"cards": [not_in_hand]}})

    def test_non_s_decisions_keep_the_frozen_rows(self):
        """Round 1's finding 3, directly: on ordinary non-S decisions, among
        them a stack entry at index 1 targeting a departed object, V12 keeps
        the frozen chain's tensors (features_v11.py) with FlatV9's columns
        appended, as base Python had them. The native difference on that
        case predates this change, so these cases are not parity cases."""
        self.fixture_only()
        from mtg_kernel_rl import features_v11 as v11
        from test_features_v10 import TENSORS
        cases = self.fixture["frozen_reference"]
        self.assertTrue(cases)
        departed = 0
        for case in cases:
            observation, actions = case["observation"], case["legal_actions"]
            new = v12.encode_decision(observation, actions)
            old = v11.encode_decision(v12.sanitize_observation(v12.split_extension(observation)[0]), actions)
            with self.subTest(case=case["label"]):
                for name in TENSORS:
                    if name in ("state", "object_features"):
                        continue
                    self.assertTrue(torch.equal(getattr(old, name), getattr(new, name)), name)
                self.assertTrue(torch.equal(new.object_features[:, :old.object_features.shape[1]],
                                            old.object_features))
                self.assertTrue(torch.equal(new.state[:old.state.shape[0]], old.state))
                self.assertTrue(torch.equal(new.pairing_node_indices, old.pairing_node_indices))
            stack = observation["projection"]["stack"]
            live = {(card["stable"]["arena_id"], card["stable"]["zone_change_count"])
                    for cards in observation["projection"]["battlefield"] for card in cards}
            if len(stack) == 2 and any(target["target_kind"] == "object"
                                       and (target["object"]["arena_id"], target["object"]["zone_change_count"])
                                       not in live for target in stack[1]["targets"]):
                departed += 1
        self.assertGreater(departed, 0, "the departed target at stack index 1 is among the cases")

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
