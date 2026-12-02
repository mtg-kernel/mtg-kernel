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

import contextlib
import copy
import inspect
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Event
import unittest
from unittest.mock import patch

import torch

from mtg_kernel_rl import features_v12 as v12


SEATS = ("p0", "p1")
COVERAGE_SCHEMA = "flat-policy-v9-cube-coverage-cases-2"
RECORDED_SCHEMA = "flat-policy-v9-b21-recorded-cases-1"
FAMILY_P = ("p-attack-target", "p-damage-range", "p-force-of-will-pitch", "p-lone-mox-diamond",
            "p-staged-hidden-stack-target", "p-staged-granted-manifest-source",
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
# Base successes of the C/R addendum's runs on which Rust's base tensors and
# the frozen reference already differ. The addendum changes nothing at a
# base success (the B3 matrix holds their bytes), so V12 keeps the frozen
# rows or refusal there:
# - "relation": V7's validator refuses an ExiledBy relation whose exiler is
#   no observed node (features_v7.py), where Rust resolves the exiler
#   (flat_policy_v2.rs, resolve_reference): the departed Shelldock Isle
#   named by Boseiju's target while Boseiju resolves, and the departed
#   Tidehollow Sculler named only by its linked-exile record.
# - "known hand order": Rust orders a known hand canonically
#   (flat_policy_v2.rs, canonical_known_hand_cards), the frozen reference in
#   observation order, a FlatV4 difference
#   (rl_session/pauper_london_v1/flat_v8_tests.rs): the opponent's hand the
#   Sculler reveals, Lightning Bolts before Tishana's Tidebinder.
# - "target ordinal": a departed object target above stack index 0 takes
#   Rust's ordinal, 65536 times the stack index plus the slot, and the
#   frozen reference's running count (features_v12.py,
#   _historical_target_ordinals, applied only to S decisions): Boseiju's
#   target above the Isle's own ability, and Boseiju's target, Swift
#   Reconfiguration, above the crew ability it granted.
# - "object cost": V7's validator, which V12's copy equals here (B26), does
#   not know a pending activation's chosen object cost (`object_cost_chosen`,
#   a base field of rl.rs's pending-activation view), so the reference
#   refuses where Rust encodes: the crew activation's cost selection on
#   Swift Reconfiguration's lines (with and without Tishana's Tidebinder,
#   held by either seat) once Abhorrent Oculus is chosen to tap.
#   A reviewed validator extension is tracked in mtg-kernel/mtg-kernel#1122.
# Tensor differences are pinned as (flat index, Rust value, Python value),
# using the bit patterns as signed integers for float32. Each case must also
# match after its stated correction. The entries apply to both seats.
RELATION_ERROR = "object relation endpoints must resolve to observed object nodes"
OBJECT_COST_ERROR = ("observation.projection.engine_context.pending_activation fields mismatch: "
                     "missing=[] extra=['object_cost_chosen']")
BASE_DIFFERENCES = {
    f"{name}-{seat}/{role}/step-{step}": (kind, expected)
    for seat in SEATS
    for name, role, step, kind, expected in (
        ("cr-r1-shelldock-departed", "actor", 5, "relation", "refuses: " + RELATION_ERROR),
        ("cr-r1-sculler-countered", "actor", 19, "relation", "refuses: " + RELATION_ERROR),
        # The revealed hand rotates three node references and hand edges, swapping two card tokens.
        ("cr-r1-sculler-countered", "actor", 6, "known hand order",
         "differs: action_ref_node_indices [(1, 1, 0), (3, 2, 1), (5, 0, 2)], "
         "edge_source_indices [(4, 1, 0), (5, 2, 1), (6, 0, 2)], "
         "edge_target_indices [(4, 1, 0), (5, 2, 1), (6, 0, 2)], "
         "object_card_ids [(0, 440, 67), (2, 67, 440)]"),
        # Once Sculler has chosen a card, only the two remaining card tokens swap.
        ("cr-r1-sculler-countered", "actor", 7, "known hand order",
         "differs: object_card_ids [(0, 440, 67), (1, 67, 440)]"),
        # Boseiju's departed Isle target above the Isle's ability: 1024.0 vs 0.0.
        ("cr-r1-shelldock-departed-with-ability", "actor", 6, "target ordinal",
         "differs: object_features [(490, 1149239296, 0)]"),
        ("cr-r-swift-crew-lightning-bolt", "opponent", 8, "object cost", "refuses: " + OBJECT_COST_ERROR),
        ("cr-r-swift-crew-removed-lightning-bolt", "opponent", 8, "object cost", "refuses: " + OBJECT_COST_ERROR),
        ("cr-r-swift-crew-tidebinder-lightning-bolt", "opponent", 8, "object cost",
         "refuses: " + OBJECT_COST_ERROR),
        ("cr-r-swift-crew-looker-tidebinder-lightning-bolt", "opponent", 8, "object cost",
         "refuses: " + OBJECT_COST_ERROR),
        # Boseiju's departed Aura target above its granted Crew ability: 1024.0 vs 0.0.
        ("cr-r-swift-crew-removed-lightning-bolt", "opponent", 14, "target ordinal",
         "differs: object_features [(1538, 1149239296, 0)]"),
    )
}
# Rust refusals the reference encodes: the test-built face-down record (B41's
# control for a printed ability, which no pool line reaches). While Mother of
# Runes' ability resolves from its record, every Rust scorer refuses the
# looker's color choice at base with InvalidReference and this change keeps
# that refusal (the looker keeps base's outcome); the reference does not make
# that reference check and encodes it (mtg-kernel/mtg-kernel#1121). Any other
# encoded Rust refusal fails.
ENCODED_RUST_REFUSALS = frozenset(f"cr-r-face-down-record-{seat}/opponent/step-2" for seat in ("p0", "p1"))


def with_canonical_known_hands(case: dict) -> dict:
    """``case`` with each known hand in Rust's canonical order: the card id's
    decimal string, then controller and owner (the actor's opponent first),
    then zone, ties kept in place."""
    ordered = copy.deepcopy(case)
    observation = ordered["observation"]
    actor = observation["acting_player"]
    for cards in observation["known_hand_cards"]:
        cards.sort(key=lambda card: (str(card["stable"]["card_db_id"]), card["stable"]["controller"] == actor,
                                     card["stable"]["owner"] == actor, card["stable"]["zone"]))
    return ordered


@contextlib.contextmanager
def rust_target_ordinals():
    """The frozen object builder with Rust's historical stack-target
    ordinals (V12's S rule) applied to every decision."""
    frozen = v12.frozen_v4._objects

    def objects(observation: dict) -> tuple:
        built = frozen(observation)
        v12._historical_target_ordinals(observation, built[0], built[1], built[3])
        return built

    v12.frozen_v4._objects = objects
    try:
        yield
    finally:
        v12.frozen_v4._objects = frozen


def explained_base_difference(case: dict, result: str) -> bool:
    """Whether ``result`` is exactly the pinned base difference of ``case``."""
    kind, expected = BASE_DIFFERENCES[case["label"]]
    if result != expected:
        return False
    if kind in ("relation", "object cost"):
        return True
    if kind == "known hand order":
        return outcome(with_canonical_known_hands(case)) == "matches"
    with rust_target_ordinals():
        return outcome(case) == "matches"


def outcome(case: dict, *, detail_differences: bool = False) -> str:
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
    from test_features_v10 import TENSORS

    # Every tensor and the pairing, never only the names a case supplies
    # (round 7 pre-review, finding 3).
    names = set(case["tensor"])
    wanted = {*TENSORS, "pairing_node_indices"}
    if names != wanted:
        return f"differs: tensor names, missing {sorted(wanted - names)}, extra {sorted(names - wanted)}"
    differs = []
    for name, expected in case["tensor"].items():
        actual = getattr(encoded, name)
        want = torch.tensor(expected, dtype=actual.dtype)
        if want.numel() != actual.numel():
            differs.append(f"{name} {tuple(actual.shape)} vs {want.numel()} values")
            continue
        want = want.reshape(actual.shape)
        if actual.dtype == torch.float32:
            actual, want = actual.view(torch.int32), want.view(torch.int32)
        if not torch.equal(actual, want):
            if detail_differences:
                actual, want = actual.flatten(), want.flatten()
                positions = (actual != want).nonzero(as_tuple=True)[0]
                values = list(zip(positions.tolist(), want[positions].tolist(), actual[positions].tolist()))
                differs.append(f"{name} {values}")
            else:
                differs.append(name)
    if detail_differences:
        differs.sort()
    return f"differs: {', '.join(differs)}" if differs else "matches"


class ActionCoverageParityTests(unittest.TestCase):
    fixture: dict

    @classmethod
    def setUpClass(cls) -> None:
        from flat_v9_exports import export_path, exports_required

        cls.fixture = json.loads(Path(export_path("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT")).read_text())
        cls.recorded = cls.fixture["schema"] == RECORDED_SCHEMA
        if cls.recorded and exports_required():
            # Round 7 pre-review, finding 3: with every export required (CI),
            # the fixture checks must not skip on a recorded-state export.
            raise AssertionError("MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS=1 requires the fixture export, "
                                 "not a recorded-state export")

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
        base_differences = 0
        for case in self.fixture["encoded"]:
            label = case["label"]
            pinned = label in BASE_DIFFERENCES
            result = outcome(case, detail_differences=pinned)
            if result != "matches":
                print(f"{label}: {result}")
            name = label.rsplit("-", 1)[0]
            if name in UNREACHABLE:
                continue
            if pinned:
                self.assertEqual(case.get("admitted"), False, label)
                self.assertTrue(explained_base_difference(case, result), (label, result))
                base_differences += 1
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
        print(f"{base_differences} base successes keep a pinned base difference")
        self.assertEqual(failures, [])
        if not self.recorded:
            self.assertEqual(kept_refusals, len(V7_COEXISTENCE_REFUSALS))
            self.assertEqual(base_differences, len(BASE_DIFFERENCES))

    def marked_cases(self) -> list[dict]:
        return [case for case in self.fixture["encoded"]
                if "interposed_effect_choice" in case["observation"]["extensions"]["flat_v9"]]

    def test_inherited_target_resolution_is_local_to_each_encode(self):
        """Final review, finding 2: V12's inherited-target resolution is local
        to each encode. Both Wishclaw payments pause inside their object
        builder, at their registry's construction, while frozen V7 encodes run
        and must see V7's own resolver and give their serial bytes; the first
        payment then finishes before the second resumes, and both give their
        serial bytes. A patch of V7's registry class around the whole encode,
        or around the object builder alone (round 7), fails here."""
        self.fixture_only()
        from test_features_v10 import TENSORS

        frozen = v12.frozen_v4
        by_label = {case["label"]: case for case in self.fixture["encoded"]}
        runs = [f"cr-ir-outstanding-old-controller-{seat}/actor" for seat in SEATS]
        payments = [by_label[f"{run}/step-0"] for run in runs]
        passes = [by_label[f"{run}/step-1"] for run in runs]

        def encode_payment(case: dict):
            return v12.encode_decision(case["observation"], case["legal_actions"])

        def encode_pass(case: dict):
            raw, _ = v12.split_extension(case["observation"])
            base = v12.predecessor._base_observation(v12.sanitize_observation(raw))
            return frozen.encode_decision(base, case["legal_actions"])

        def tensor_bytes(encoded, names):
            tensors = [getattr(encoded, name) for name in names]
            return [(tensor.dtype, tensor.shape, tensor.numpy().tobytes()) for tensor in tensors]

        payment_names = (*TENSORS, "pairing_node_indices")
        serial_payment = [tensor_bytes(encode_payment(case), payment_names) for case in payments]
        serial_pass = [tensor_bytes(encode_pass(case), TENSORS) for case in passes]
        resolver = frozen._NodeRegistry.resolve_context_ref_node
        post_init = frozen._NodeRegistry.__post_init__
        local = threading.local()
        waiting = {seat: Event() for seat in SEATS}
        resume = {seat: Event() for seat in SEATS}
        seen_by_frozen = []

        def interleave(registry) -> None:
            # Every registry, V7's or V12's, runs this while its object
            # builder constructs it.
            seat = getattr(local, "seat", None)
            if seat is None:
                seen_by_frozen.append(frozen._NodeRegistry.resolve_context_ref_node)
            elif not local.paused:
                local.paused = True
                waiting[seat].set()
                if not resume[seat].wait(10):
                    raise TimeoutError(f"did not resume the {seat} Wishclaw encode")
            post_init(registry)

        def paused_payment(case: dict):
            local.seat, local.paused = case["observation"]["acting_player"], False
            try:
                return encode_payment(case)
            finally:
                local.seat = None

        with (patch.object(frozen._NodeRegistry, "__post_init__", interleave),
              ThreadPoolExecutor(max_workers=4) as pool):
            try:
                first = pool.submit(paused_payment, payments[0])
                self.assertTrue(waiting["p0"].wait(10))
                second = pool.submit(paused_payment, payments[1])
                self.assertTrue(waiting["p1"].wait(10))
                frozen_futures = [pool.submit(encode_pass, case) for case in passes]
                for future, expected in zip(frozen_futures, serial_pass):
                    self.assertEqual(tensor_bytes(future.result(timeout=10), TENSORS), expected)
                resume["p0"].set()
                self.assertEqual(tensor_bytes(first.result(timeout=10), payment_names), serial_payment[0])
            finally:
                for event in resume.values():
                    event.set()

        with self.subTest(encode="overlapping Wishclaw payment"):
            self.assertEqual(tensor_bytes(second.result(), payment_names), serial_payment[1])
        with self.subTest(encode="frozen V7 during and after V12"):
            self.assertTrue(seen_by_frozen)
            self.assertTrue(all(seen is resolver for seen in seen_by_frozen), seen_by_frozen)
            self.assertIs(frozen._NodeRegistry.resolve_context_ref_node, resolver)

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

    def linked_cases(self) -> list[dict]:
        return [case for case in self.fixture["encoded"]
                if case["observation"]["extensions"]["flat_v9"].get("departed_hideaway_links")]

    def test_departed_hideaway_links_bind_exactly(self):
        """C/R addendum v3 B40: Python drops an ExiledBy relation only when it
        equals one pair Rust exported. A dangling link whose object is not
        the face-down sentinel or whose exiler is not a hideaway land, a
        relation whose hidden card is replaced by another face-down sentinel
        (Memory Jar's), and an export naming no relation all refuse, and
        without the export V7's dangling-endpoint refusal stands."""
        self.fixture_only()
        cases = self.linked_cases()
        self.assertTrue(cases)
        for case in cases:
            self.assertEqual(outcome(case), "matches", case["label"])
            link = case["observation"]["extensions"]["flat_v9"]["departed_hideaway_links"][0]
            relations = case["observation"]["projection"]["object_relations"]
            index = relations.index({"relation_kind": "exiled_by", **link})
            variants = {}
            unexported = copy.deepcopy(case)
            del unexported["observation"]["extensions"]["flat_v9"]["departed_hideaway_links"]
            variants["no export"] = unexported
            not_sentinel = copy.deepcopy(case)
            for target in (not_sentinel["observation"]["extensions"]["flat_v9"]["departed_hideaway_links"][0],
                           not_sentinel["observation"]["projection"]["object_relations"][index]):
                target["object"]["card_db_id"] = 1
            variants["object not the sentinel"] = not_sentinel
            not_hideaway = copy.deepcopy(case)
            for target in (not_hideaway["observation"]["extensions"]["flat_v9"]["departed_hideaway_links"][0],
                           not_hideaway["observation"]["projection"]["object_relations"][index]):
                target["exiled_by"]["card_db_id"] = 1
            variants["exiler not a hideaway land"] = not_hideaway
            jar = copy.deepcopy(case)
            relation = jar["observation"]["projection"]["object_relations"][index]
            relation["object"] = {**relation["object"], "arena_id": relation["object"]["arena_id"] + 1000}
            variants["another face-down card in the relation"] = jar
            unmatched = copy.deepcopy(case)
            del unmatched["observation"]["projection"]["object_relations"][index]
            variants["no relation"] = unmatched
            for name, variant in variants.items():
                with self.subTest(case=case["label"], variant=name):
                    self.assertTrue(outcome(variant).startswith("refuses"), outcome(variant))

    def granted_cases(self) -> list[dict]:
        """The encoded cases that carry a face-down grant, apart from the
        pinned base differences (checked with every encoded case)."""
        return [case for case in self.fixture["encoded"]
                if case["observation"].get("known_face_down_cards") and case["label"] not in BASE_DIFFERENCES]

    def test_face_down_grant_requires_a_registered_card(self):
        self.fixture_only()
        case = next(case for case in self.granted_cases()
                    if case["label"] == "cr-r-swift-crew-lightning-bolt-p0/opponent/step-9")
        observation = copy.deepcopy(case["observation"])
        actions = case["legal_actions"]
        grant = observation["known_face_down_cards"][0]
        encoded = v12.encode_decision(observation, actions)
        self.assertIn(grant["card_db_id"] + 1, encoded.object_card_ids.tolist())
        self.assertEqual(outcome(case), "matches")
        grant["card_db_id"] = 65535
        with self.assertRaisesRegex(v12.FeatureSchemaError, "a face-down grant names its object and a real card"):
            v12.encode_decision(observation, actions)

    def test_stack_target_edges_bind_a_granted_manifest(self):
        self.fixture_only()
        frozen = v12.frozen_v4
        by_label = {case["label"]: case for case in self.granted_cases()}
        for seat in SEATS:
            case = by_label[f"cr-r-swift-crew-removed-lightning-bolt-{seat}/opponent/step-13"]
            for live in (True, False):
                with self.subTest(seat=seat, live=live):
                    observation = copy.deepcopy(case["observation"])
                    crew, targeter = observation["projection"]["stack"]
                    grant = observation["known_face_down_cards"][0]
                    self.assertEqual(crew["source"], grant["object"])
                    self.assertIn(crew["source"]["card_db_id"], v12.FACE_DOWN_SENTINEL_IDS)
                    capture = {"target_kind": "stack_item", "stack_item_id": 1000, "source": crew["source"],
                               "controller": crew["controller"], "kind": crew["stack_item_kind"]}
                    if live:
                        capture["stack_index"] = 0
                    slot = len(targeter["targets"])
                    targeter["targets"].append(capture)
                    encoded = v12.encode_decision(observation, case["legal_actions"])
                    edge = frozen._edge_row("stack_target", 1, slot, int(live),
                                            [1.0, float(live), 0.0, 1.0, 0.0, 1.0, 0.0, 0.0])
                    rows = encoded.edge_features.tolist()
                    self.assertEqual(rows[-1], edge)
                    crew_record = rows.index(frozen._edge_row("pending_context", 0, 35))
                    crew_node = encoded.edge_target_indices[crew_record].item()
                    self.assertEqual(encoded.edge_target_indices[-1].item(), crew_node)
                    self.assertEqual(encoded.object_card_ids[crew_node].item(), grant["card_db_id"] + 1)
                    self.assertNotIn(crew["source"]["card_db_id"] + 1, encoded.object_card_ids.tolist())

    def test_face_down_grants_bind_exactly(self):
        """C/R addendum v3 B42: every exported grant binds and matches Rust
        bit for bit; a grant naming no live face-down reference (another
        arena id, or another incarnation), one object granted twice, or a
        sentinel card instead of a real one refuses."""
        self.fixture_only()
        cases = self.granted_cases()
        self.assertTrue(cases)
        for case in cases:
            self.assertEqual(outcome(case), "matches", case["label"])
            grant = case["observation"]["known_face_down_cards"][0]
            variants = {}
            dangling = copy.deepcopy(case)
            dangling["observation"]["known_face_down_cards"][0]["object"]["arena_id"] += 1000
            variants["no live face-down object"] = dangling
            elsewhere = copy.deepcopy(case)
            elsewhere["observation"]["known_face_down_cards"][0]["object"]["zone_change_count"] += 7
            variants["another incarnation"] = elsewhere
            twice = copy.deepcopy(case)
            twice["observation"]["known_face_down_cards"].append(copy.deepcopy(grant))
            variants["granted twice"] = twice
            for sentinel_id in sorted(v12.FACE_DOWN_SENTINEL_IDS):
                sentinel = copy.deepcopy(case)
                sentinel["observation"]["known_face_down_cards"][0]["card_db_id"] = sentinel_id
                variants[f"the sentinel card {sentinel_id}"] = sentinel
            for name, variant in variants.items():
                with self.subTest(case=case["label"], variant=name):
                    self.assertTrue(outcome(variant).startswith("refuses"), outcome(variant))

    def copy_entry_cases(self, step: str) -> list[dict]:
        return [case for case in self.fixture["encoded"]
                if case["observation"]["extensions"]["flat_v9"].get("copy_entry_choice", {}).get("step") == step]

    def test_face_down_copy_candidates_match_public_evidence(self):
        self.fixture_only()
        from test_features_v10 import TENSORS

        def candidates(observation: dict, marker_key: str) -> list[dict]:
            marker = observation["extensions"]["flat_v9"][marker_key]
            if marker_key == "interposed_effect_choice":
                return marker["evidence"]["cards"]
            return marker["candidates"]

        by_label = {case["label"]: case for case in self.fixture["encoded"]}
        cases = (("flash-image-painter-p0/actor/step-8", "interposed_effect_choice", 0),
                 ("cr-c-reanimate-copy-p0/actor/step-4", "copy_entry_choice", 1))
        for label, marker_key, index in cases:
            with self.subTest(case=label):
                case = by_label[label]
                original, legal_actions = case["observation"], case["legal_actions"]
                candidate = candidates(original, marker_key)[index]
                # Give the candidate the public face-down reference everywhere.
                # With a grant the private tensor inputs are the original ones.
                sentinel = 417
                changes = [(candidate, sentinel)]
                observation = v12._with_granted_cards(original, changes)
                actions = v12._with_granted_cards(legal_actions, changes)
                observation["known_face_down_cards"] = [
                    {"object": {**candidate, "card_db_id": sentinel}, "card_db_id": candidate["card_db_id"],
                     "card_name": ""},
                ]
                encoded = v12.encode_decision(observation, actions)
                expected = v12.encode_decision(original, legal_actions)
                for name in (*TENSORS, "pairing_node_indices"):
                    self.assertEqual(getattr(encoded, name).numpy().tobytes(),
                                     getattr(expected, name).numpy().tobytes(), name)
                if marker_key == "copy_entry_choice":
                    bad_actions = copy.deepcopy(actions)
                    bad_actions[index]["semantic"]["target"]["object"] = candidate
                    with self.assertRaisesRegex(v12.FeatureSchemaError, "copy-entry rows are one target per candidate"):
                        v12.encode_decision(observation, bad_actions)
                candidates(observation, marker_key)[index] = candidate
                with self.assertRaises(v12.FeatureSchemaError):
                    v12.encode_decision(observation, actions)

    def test_copy_entry_markers_bind_their_menus(self):
        """B38, B39: every marked copy and option step matches Rust bit for
        bit, and both meanings are among the option steps."""
        self.fixture_only()
        copies, options = self.copy_entry_cases("copy"), self.copy_entry_cases("option")
        self.assertTrue(copies)
        self.assertTrue(options)
        self.assertEqual({case["observation"]["extensions"]["flat_v9"]["copy_entry_choice"]["meaning"]
                          for case in options}, {"painter_color", "mox_diamond_discard"})
        for case in copies + options:
            self.assertEqual(outcome(case), "matches", case["label"])

    def test_inconsistent_copy_entry_markers_refuse(self):
        """B39: a marker with a wrong donor, count, entrant, actor or bound
        refuses."""
        self.fixture_only()
        def altered(case: dict, change) -> dict:
            edited = copy.deepcopy(case)
            change(edited["observation"]["extensions"]["flat_v9"]["copy_entry_choice"], edited)
            return edited

        def other_permanent(case: dict, ref: dict) -> dict:
            battlefield = [card["stable"] for cards in case["observation"]["projection"]["battlefield"]
                           for card in cards]
            return next(card for card in battlefield if card != ref)

        def flip(seat: str) -> str:
            return "p1" if seat == "p0" else "p0"

        copy_case = self.copy_entry_cases("copy")[0]
        option_case = self.copy_entry_cases("option")[0]
        variants = {
            "copy step, a candidate dropped": altered(
                copy_case, lambda marker, _: marker["candidates"].pop()),
            "copy step, a candidate repeated": altered(
                copy_case, lambda marker, _: marker["candidates"].append(marker["candidates"][0])),
            "copy step, another entrant": altered(
                copy_case, lambda marker, case: marker.update(
                    entrant=other_permanent(case, marker["entrant"]))),
            "copy step, the other actor": altered(
                copy_case, lambda marker, _: marker.update(actor=flip(marker["actor"]))),
            "copy step, a bound of two targets": altered(
                copy_case, lambda _, case: [action["semantic"].update(max_targets=2)
                                            for action in case["legal_actions"]
                                            if action["semantic"]["action_kind"] == "choose_effect_target"]),
            "option step, another donor": altered(
                option_case, lambda marker, case: marker.update(donor=other_permanent(case, marker["donor"]))),
            "option step, one more option": altered(
                option_case, lambda marker, _: marker.update(option_count=marker["option_count"] + 1)),
            "option step, another entrant": altered(
                option_case, lambda marker, case: marker.update(
                    entrant=other_permanent(case, marker["entrant"]))),
            "option step, the other actor": altered(
                option_case, lambda marker, _: marker.update(actor=flip(marker["actor"]))),
            "option step, a producer off the stack": altered(
                option_case, lambda marker, case: marker.update(
                    producer_stack_index=len(case["observation"]["projection"]["stack"]))),
        }
        for name, variant in variants.items():
            self.assertTrue(outcome(variant).startswith("refuses: "), name)

    def test_a_grant_moved_to_the_other_seat_fails_parity(self):
        """B42: the non-looker's view edited to carry the looker's grant
        encodes the real card where Rust's native encoding of that view shows
        the sentinel, so it fails parity; natively no observation carries
        another seat's grant (Rust's fixtures check each seat's views)."""
        self.fixture_only()
        lookers: dict[str, dict] = {}
        for case in self.granted_cases():
            run = case["label"].split("/")[0]
            if run.startswith("cr-r3-manifest-attacker"):
                lookers.setdefault(run, case)
        self.assertTrue(lookers)
        moved = 0
        for case in self.fixture["encoded"]:
            run = case["label"].split("/")[0]
            if run not in lookers or case["observation"].get("known_face_down_cards"):
                continue
            grant = lookers[run]["observation"]["known_face_down_cards"][0]
            edited = copy.deepcopy(case)
            edited["observation"]["known_face_down_cards"] = [copy.deepcopy(grant)]
            result = outcome(edited)
            self.assertNotEqual(result, "matches", case["label"])
            moved += 1
        self.assertGreater(moved, 0)

    def test_the_reference_refuses_every_rust_refusal_it_can_read(self):
        unreadable = []
        encoded = 0
        for case in self.fixture["refused"]:
            if case["observation"] is None:
                unreadable.append(case["label"])
                continue
            result = outcome(case)
            with self.subTest(case=case["label"]):
                if case["label"] in ENCODED_RUST_REFUSALS:
                    # Pinned (see ENCODED_RUST_REFUSALS).
                    self.assertEqual((case["rust"], result), ("Refuses(InvalidReference)", "encodes"))
                    encoded += 1
                    continue
                self.assertTrue(result.startswith(("refuses", "raises")), result)
        print(f"{len(unreadable)} refusals without an observation")
        if not self.recorded:
            self.assertEqual(encoded, len(ENCODED_RUST_REFUSALS))

    def test_a_looker_targeting_its_known_face_down_source_refuses_as_rust_does(self):
        """Round 7, finding 1 (the looker's side): the looker answers its own
        crew ability with Tishana's Tidebinder. Its target menu's StackItem
        row names the crew record's public source, the face-down sentinel,
        while the looker's row of that source carries the card it knows, so
        Rust's scorer refuses with InvalidReference; the reference refuses the
        same mismatch, for both seats."""
        self.fixture_only()
        cases = [case for case in self.fixture["refused"]
                 if case["label"].startswith("cr-r-swift-crew-looker-tidebinder-")]
        self.assertEqual(sorted(case["label"].split("/", 1)[0] for case in cases),
                         [f"cr-r-swift-crew-looker-tidebinder-lightning-bolt-{seat}" for seat in SEATS])
        for case in cases:
            with self.subTest(case=case["label"]):
                self.assertEqual(case["rust"], "Refuses(InvalidReference)")
                self.assertTrue(case["observation"]["known_face_down_cards"])
                self.assertTrue(any(v12._is_stack_target_row(action) for action in case["legal_actions"]))
                self.assertEqual(outcome(case), "refuses: " + v12.STACK_TARGET_CARD_ERROR)


    def test_a_case_without_its_tensors_never_matches(self):
        """Round 7 pre-review, finding 3: a comparison checks the expected
        tensor names and the pairing first, so a case whose tensor map is
        empty or partial fails instead of matching vacuously, here and in the
        ordinary parity test."""
        self.fixture_only()
        from test_features_v12 import RustParityTests

        case = next(case for case in self.fixture["encoded"] if case.get("admitted"))
        partial = {name: values for name, values in case["tensor"].items() if name != "pairing_node_indices"}
        for tensors in ({}, partial):
            hollow = {**case, "tensor": tensors}
            with self.subTest(names=len(tensors)):
                self.assertTrue(outcome(hollow).startswith("differs: tensor names"), outcome(hollow))
                with self.assertRaises(AssertionError):
                    RustParityTests().assert_rust_matches(
                        {"feature_contract_digest": v12.feature_contract_fingerprint(), "cases": [hollow]})


class ExportRequirementTests(unittest.TestCase):
    """Round 7 pre-review, finding 3: with every export required (CI's
    parity step), the coverage path must hold the fixtures' export; a
    recorded-state export there fails instead of skipping the fixture
    checks, while it still replays standalone."""

    def test_required_exports_refuse_a_recorded_export(self):
        class Probe(ActionCoverageParityTests):
            pass

        recorded = {"schema": RECORDED_SCHEMA, "feature_contract_digest": v12.feature_contract_fingerprint(),
                    "encoded": [], "refused": []}
        with tempfile.TemporaryDirectory() as root:
            path = Path(root, "recorded.json")
            path.write_text(json.dumps(recorded), encoding="utf-8")
            with patch.dict(os.environ, {"MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT": str(path),
                                         "MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS": "1"}):
                with self.assertRaisesRegex(AssertionError, "requires the fixture export"):
                    Probe.setUpClass()
            with patch.dict(os.environ, {"MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT": str(path),
                                         "MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS": "0"}):
                Probe.setUpClass()
                self.assertTrue(Probe.recorded)


def face_down_grant(card_db_id: int) -> tuple[dict, list[dict]]:
    """A minimal observation with one face-down battlefield object, and a
    grant of ``card_db_id`` naming it."""
    ref = {"arena_id": 7, "card_db_id": 417, "owner": "p0", "controller": "p0", "zone": "Battlefield",
           "zone_change_count": 1}
    observation = {"projection": {"battlefield": [[{"stable": ref}], []], "graveyards": [[], []], "exile": []}}
    return observation, [{"object": ref, "card_db_id": card_db_id, "card_name": "granted"}]


class FaceDownGrantBoundTests(unittest.TestCase):
    """B42: a face-down grant names a card id of the Rust catalog, a bound
    the package carries (round 7, finding 3)."""

    def test_registered_card_count_matches_the_catalogs(self):
        data = Path(__file__).resolve().parents[2] / "data"
        catalogs = ("cards_v1.json", "standard/magezero_v1/cards_v1.json", "eternal_v1/cards_v1.json")
        count = sum(len(json.loads((data / path).read_text(encoding="utf-8"))["cards"]) for path in catalogs)
        self.assertEqual(v12.CUBE_CARD_COUNT, count)

    def test_the_bound_admits_the_last_card_and_refuses_the_count(self):
        last = v12.CUBE_CARD_COUNT - 1
        self.assertNotIn(last, v12.FACE_DOWN_SENTINEL_IDS)
        v12._validate_face_down_grants(*face_down_grant(last))
        for card in (v12.CUBE_CARD_COUNT, v12.CUBE_CARD_COUNT + 1, 65535, -1):
            with self.subTest(card=card), self.assertRaisesRegex(v12.FeatureSchemaError, "a real card"):
                v12._validate_face_down_grants(*face_down_grant(card))

    def test_an_installed_copy_reads_no_repository_data(self):
        """The package copied outside the repository, as a wheel installs it,
        validates a grant: nothing reads the repository's catalogs."""
        package = Path(v12.__file__).resolve().parent
        script = "\n".join([
            "import sys",
            "from mtg_kernel_rl import features_v12 as v12",
            "from test_grant import face_down_grant",
            "assert v12.__file__.startswith(sys.argv[1]), v12.__file__",
            "v12._validate_face_down_grants(*face_down_grant(5))",
            "print('validated outside the repository')",
        ])
        with tempfile.TemporaryDirectory() as root:
            shutil.copytree(package, Path(root) / "mtg_kernel_rl", ignore=shutil.ignore_patterns("__pycache__"))
            Path(root, "test_grant.py").write_text(inspect.getsource(face_down_grant), encoding="utf-8")
            env = {key: value for key, value in os.environ.items() if key != "PYTHONPATH"}
            result = subprocess.run([sys.executable, "-c", script, str(Path(root).resolve())], cwd=root, env=env,
                                    capture_output=True, text=True, timeout=600)
        self.assertEqual(result.returncode, 0, result.stderr[-2000:])
        self.assertIn("validated outside the repository", result.stdout)


if __name__ == "__main__":
    unittest.main()
