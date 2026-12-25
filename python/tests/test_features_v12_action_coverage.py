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

from flat_v9_exports import native_tensors, tensor_bits
from mtg_kernel_rl import features_v12 as v12


SEATS = ("p0", "p1")
COVERAGE_SCHEMA = "flat-policy-v9-cube-coverage-cases-2"
RECORDED_SCHEMA = "flat-policy-v9-b21-recorded-cases-1"
FAMILY_P = ("p-attack-target", "p-damage-range", "p-force-of-will-pitch", "p-lone-mox-diamond",
            "p-staged-hidden-stack-target", "p-staged-granted-manifest-source",
            "p-doomsday-pile", "p-doomsday-mixed-picks", "p-staged-trigger-order",
            "p-land-type-mana",
            # Issue 1606 (flat_v9_former_refusals_tests.rs).
            "p-toxic-keyword", "p-oil-counters", "p-return-permanent", "p-return-permanent-stolen",
            "p-return-permanent-killed", "p-return-permanent-returned", "p-loyalty-x", "p-loyalty-x-up-to-two",
            "p-loyalty-x-second-target", "p-craft-material", "p-creature-choice-green", "p-creature-choice-counter",
            "p-creature-choice-life", "p-creature-choice-copy")
# B21's departed hidden-source target session (round 3), exported with its
# transformations.
B21_SESSIONS = ("s-departed-hidden-target",)
# Issue 1400 (flat_v9_hand_rule_tests.rs): each session above again in a game
# that keeps hands by name, moments with a card from the opponent's hand under
# both rules, and the order of the known hand cards.
HAND_MOMENTS = ("ninjutsu-seen", "ninjutsu-unseen", "ninjutsu-twice", "channel", "channel-choice",
                "channel-target-menu", "channel-targeted", "ward-mana", "ward-life", "landcycling",
                "force-of-will-seen", "force-of-will-unseen", "revealed-cost-seen", "revealed-cost-unseen")
HAND_RULE_SESSIONS = (
    *(f"{name}-by-name" for name in FAMILY_P + B21_SESSIONS),
    *(f"p-hand-{moment}{rule}" for moment in HAND_MOMENTS for rule in ("", "-by-name")),
    "p-hand-order-by-name",
)
# Of these, the sessions by name whose graph differs from the one of a game
# that keeps the same hands card by card.
HAND_RULE_CHANGES = ("p-hand-ninjutsu-seen-by-name", "p-hand-ninjutsu-unseen-by-name",
                     "p-hand-ninjutsu-twice-by-name", "p-hand-channel-choice-by-name",
                     "p-hand-revealed-cost-seen-by-name", "p-hand-revealed-cost-unseen-by-name",
                     "p-hand-order-by-name")
# The runs in coverage_cases_v1 and cr_runs_v1, with the scenario named
# before its seat suffix. Each must export original decisions for both seats.
RUN_FAMILIES = {
    "I": (
        "flash-painter-pay", "flash-image-painter", "brainstorm-miracle-hidden",
        "brainstorm-miracle-cast", "brainstorm-miracle-decline", "flash-image-both",
        "flash-spider-man-both", "echo-miracle-cast", "echo-miracle-decline",
        "tinker-mox-diamond-without-lands",
    ),
    "L": (
        "image-legend-keep-copy", "two-images-legend", "show-and-tell-legends",
        "seven-legends", "two-groups-one-controller", "legend-waiting-trigger", "interleaved-legend",
    ),
    "S": (
        "tidebinder-key", "tidebinder-monolith", "tidebinder-departed", "production-tidebinder-departed",
        "tidebinder-reverted-copy", "tidebinder-hidden-trigger", "tidebinder-hidden-trigger-control",
        "tidebinder-fetchland", "tidebinder-hidden-source-menu",
    ),
    "W": (
        "witch-bolt-pay", "witch-bolt-decline", "witch-image-covenant", "witch-kappa-covenant",
        "witch-tutor", "witch-brainstorm",
    ),
    "rule H": (
        "rule-h-m-x", "rule-h-m-y", "rule-h-c-x", "rule-h-c-pending-x", "rule-h-known-basic",
        "rule-h-f-x", "rule-h-f-y", "rule-h-search-tie",
        "rule-h-m-x-production", "rule-h-m-y-production", "rule-h-c-x-production", "rule-h-c-y-production",
        "rule-h-c-pending-x-production", "rule-h-c-pending-y-production",
        "rule-h-f-x-production", "rule-h-f-y-production",
    ),
    "P runs": (
        "menace-include-first", "menace-exclude-first",
        *(f"draw-miracle-{answer}-{drawer}" for answer in ("cast", "decline", "departed")
          for drawer in ("self", "other")),
    ),
    # Beside the encoded values of issue 1606: what both sides still refuse.
    "P refusals": ("p-refused-skrelv-grant", "p-refused-skrelv-grant-beside-toxic", "p-refused-katilda",
                   "p-refused-net-beside-oil"),
    "C": (
        *(f"cr-c-{route}-{answer}"
          for route in ("reanimate", "animate-dead", "exhume", "shallow-grave", "corpse-dance",
                        "recurring-nightmare", "goblin-welder", "flash", "through-the-breach")
          for answer in ("copy", "decline")),
        "cr-c-show-and-tell-llanowar-elves-copy", "cr-c-show-and-tell-none-decline",
        "cr-c-tinker-depth-0-copy", "cr-c-oath-copy", "cr-c-reanimate-painter-s-servant",
        "cr-c-reanimate-mox-diamond", "cr-c-flash-metamorph-manifest-lightning-bolt",
    ),
    "R": (
        "cr-r1-shelldock-departed", "cr-r1-shelldock-stays", "cr-r1-shelldock-departed-with-ability",
        "cr-r1-shelldock-fetch-tie", "cr-r1-shelldock-waiting-trigger", "cr-r1-sculler-countered",
        "cr-r2-firebolt-manifest", "cr-r3-manifest-attacker", "cr-r-face-down-record",
        "cr-r-swift-crew-lightning-bolt", "cr-r-swift-crew-removed-lightning-bolt",
        "cr-r-swift-crew-tidebinder-lightning-bolt", "cr-r-swift-crew-looker-tidebinder-lightning-bolt",
        "cr-r-cauldron-grant-lightning-bolt", "cr-r-cauldron-grant-mother-of-runes",
        "cr-r-cauldron-choice-lightning-bolt",
    ),
    "C/R family I": (
        "cr-i-flash-image-manifest-lightning-bolt", "cr-ir-dack-chain-myr-enforcer-pay",
        "cr-ir-dack-chain-myr-enforcer-decline", "cr-ir-dack-chain-gingerbrute-token-pay",
        "cr-ir-dack-chain-gingerbrute-token-decline", "cr-ir-dack-oculus-pay",
        "cr-ir-dack-oculus-fetch-tie", "cr-ir-chain-plain", "cr-ir-outstanding-old-controller",
    ),
    "C/R family P": ("cr-p-shelldock-taken", "cr-p-memory-jar", "cr-p-scarlett", "cr-damage-range-multi-blocker"),
}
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
# Tensor differences are pinned as (flat index, Rust value, Python value),
# using the bit patterns as signed integers for float32. Each case must also
# match after its stated correction. The entries apply to both seats.
RELATION_ERROR = "object relation endpoints must resolve to observed object nodes"
BASE_DIFFERENCES = {
    f"{name}-{seat}/{role}/step-{step}": (kind, expected)
    for seat in SEATS
    for name, role, step, kind, expected in (
        # Round 8: the C/R fixtures start from the production Cube reset, so
        # each run's steps begin after the two London keeps (+2), and the seven
        # opening Forests in each hand shift the node and feature indices. The
        # differences are the same: the same card tokens, the same values.
        ("cr-r1-shelldock-departed", "actor", 7, "relation", "refuses: " + RELATION_ERROR),
        ("cr-r1-sculler-countered", "actor", 21, "relation", "refuses: " + RELATION_ERROR),
        # The revealed hand rotates three node references and hand edges, swapping two card tokens.
        ("cr-r1-sculler-countered", "actor", 8, "known hand order",
         "differs: action_ref_node_indices [(1, 15, 14), (3, 16, 15), (5, 14, 16)], "
         "edge_source_indices [(11, 15, 14), (12, 16, 15), (13, 14, 16)], "
         "edge_target_indices [(11, 15, 14), (12, 16, 15), (13, 14, 16)], "
         "object_card_ids [(14, 440, 67), (16, 67, 440)]"),
        # Once Sculler has chosen a card, only the two remaining card tokens swap.
        ("cr-r1-sculler-countered", "actor", 9, "known hand order",
         "differs: object_card_ids [(14, 440, 67), (15, 67, 440)]"),
        # Boseiju's departed Isle target above the Isle's ability: 1024.0 vs 0.0.
        ("cr-r1-shelldock-departed-with-ability", "actor", 8, "target ordinal",
         "differs: object_features [(1407, 1149239296, 0)]"),
        # Boseiju's departed Aura target above its granted Crew ability: 1024.0 vs 0.0.
        ("cr-r-swift-crew-removed-lightning-bolt", "opponent", 16, "target ordinal",
         "differs: object_features [(2455, 1149239296, 0)]"),
    )
}
# The actor's trigger-ordering decision of the waiting-trigger control, after
# the production Cube reset's two London keeps.
SHELLDOCK_WAITING_TRIGGER_STEPS = {"p0": 2, "p1": 2}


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
    if kind == "relation":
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

    try:
        native = native_tensors(case, encoded)
    except AssertionError as error:
        return f"differs: {error}"
    differs = []
    for name, want in native.items():
        actual = getattr(encoded, name)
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


def numbered_options(actor: str, source: dict, count: int) -> list[dict]:
    return [
        {"schema_version": 5, "selected_index": index, "stable_id": f"legal-action-v5:test-option-{index}",
         "display_text": None, "semantic": {"action_kind": "choose_effect_option", "actor": actor,
                                           "source": source, "option_index": index, "option_count": count}}
        for index in range(count)
    ]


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

    def test_the_export_contains_every_scenario_for_both_seats(self):
        self.fixture_only()
        encoded = [case["label"] for case in self.fixture["encoded"]]
        labels = encoded + [case["label"] for case in self.fixture["refused"]]
        self.assertCountEqual(labels, set(labels), "each decision label must occur once")

        # The one-decision sessions have bare labels. For runs, only an
        # original visit (run/role/step) can establish that a run is present.
        sessions = {label for label in encoded if "/" not in label}
        visits = {label.split("/", 1)[0] for label in labels if label.count("/") == 2}
        expected = set()
        families = [("P sessions", FAMILY_P, sessions), ("B21 sessions", B21_SESSIONS, sessions),
                    ("hand rule", HAND_RULE_SESSIONS, sessions)]
        families.extend((family, names, visits) for family, names in RUN_FAMILIES.items())
        for family, names, exported in families:
            wanted = {f"{name}-{seat}" for name in names for seat in SEATS}
            expected.update(wanted)
            with self.subTest(family=family):
                self.assertEqual({label for label in exported if label.rsplit("-", 1)[0] in names}, wanted)
        self.assertEqual({label.split("/", 1)[0] for label in labels} - expected, set(),
                         "unexpected scenarios in the fixture export")

    def test_the_reference_matches_every_encoded_case(self):
        self.assertTrue(self.fixture["encoded"])
        failures = []
        base_differences = []
        for case in self.fixture["encoded"]:
            label = case["label"]
            pinned = label in BASE_DIFFERENCES
            result = outcome(case, detail_differences=pinned)
            if result != "matches":
                print(f"{label}: {result}")
            if pinned:
                self.assertEqual(case.get("admitted"), False, label)
                self.assertTrue(explained_base_difference(case, result), (label, result))
                base_differences.append(label)
                continue
            if result != "matches":
                failures.append((label, result))
        self.assertEqual(failures, [])
        if not self.recorded:
            self.assertCountEqual(base_differences, BASE_DIFFERENCES.keys())

    def test_the_export_names_the_hand_rule_of_a_game_by_name(self):
        """Issue 1400: ``hand_rule`` is there exactly in a game by name.
        Without it the reference gives the graph of a game that keeps hands
        card by card, another one exactly in the sessions listed above. An
        unknown rule refuses."""
        self.fixture_only()

        def under(case: dict, rule: str | None) -> str:
            observation = copy.deepcopy(case["observation"])
            extension = observation["extensions"]["flat_v9"]
            del extension["hand_rule"]
            if rule is not None:
                extension["hand_rule"] = rule
            return outcome({**case, "observation": observation})

        changes = []
        for case in self.fixture["encoded"] + self.fixture["refused"] + self.fixture["frozen_reference"]:
            if case["observation"] is None:
                continue
            session = case["label"].split("/", 1)[0].rsplit("-", 1)[0]
            by_name = session in HAND_RULE_SESSIONS and session.endswith("-by-name")
            rule = case["observation"]["extensions"]["flat_v9"].get("hand_rule")
            self.assertEqual(rule, v12.HAND_RULE_BY_NAME if by_name else None, case["label"])
            if by_name and "/" not in case["label"]:
                self.assertTrue(under(case, "hand_knowledge_by_name_v3").startswith("refuses: "), case["label"])
                if under(case, None) != "matches":
                    changes.append(case["label"])
        self.assertCountEqual(changes, [f"{session}-{seat}" for session in HAND_RULE_CHANGES for seat in SEATS])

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
        payments = [by_label[f"{run}/step-2"] for run in runs]
        passes = [by_label[f"{run}/step-3"] for run in runs]

        def encode_payment(case: dict):
            return v12.encode_decision(case["observation"], case["legal_actions"])

        def encode_pass(case: dict):
            raw, _ = v12.split_extension(case["observation"])
            base = v12.predecessor._base_observation(v12.sanitize_observation(raw))
            return frozen.encode_decision(base, case["legal_actions"])

        def tensor_bytes(encoded, names):
            return [tensor_bits(getattr(encoded, name)) for name in names]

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

    def test_interposed_counts_agree_with_issuer_evidence(self):
        """B25: extra rows can agree with the marker's count and still refuse
        at the check that binds the count to the issuer's evidence."""
        self.fixture_only()
        errors = {
            "miracle": "a Miracle reveal is two options of a card in the actor's own hand",
            "painter": "Painter's color is five options of its own unchosen battlefield permanent",
            "multiversal_passage_type": "Multiversal Passage's type is five options",
            "entry_life_payment": "an entry life payment is its own land's fee, payable or not",
            "mox_diamond": "Mox Diamond's options are its controller's hand lands",
            "phantasmal_image_copy": "Phantasmal Image's options are the other creature permanents, P0's first",
            "superior_spider_man_copy": "Superior Spider-Man's options are the nontoken creature cards in graveyards",
            "vivi_ornitier": "Vivi Ornitier's options are consecutive splits of one amount",
        }
        self.assertEqual(set(errors), set(v12.INTERPOSED_ISSUERS))
        examples = {}
        for case in self.marked_cases():
            observation = case["observation"]
            marker = observation["extensions"]["flat_v9"]["interposed_effect_choice"]
            examples.setdefault(marker["issuer"], observation)

        # Use the suspended Flash from the Painter example for issuers
        # without an exported interposed menu, with their own valid evidence.
        synthetic = {
            "multiversal_passage_type": (5, {}),
            "entry_life_payment": (2, {"fee": 2}),
            "mox_diamond": (1, {}),
            "vivi_ornitier": (2, {"colors": ["U", "R"], "combinations": [
                {"first_count": 1, "second_count": 0}, {"first_count": 0, "second_count": 1},
            ]}),
        }
        for issuer, error in errors.items():
            with self.subTest(issuer=issuer):
                observation = copy.deepcopy(examples.get(issuer, examples["painter"]))
                marker = observation["extensions"]["flat_v9"]["interposed_effect_choice"]
                actor, source = observation["acting_player"], marker["source"]
                if issuer not in examples:
                    count, evidence = synthetic[issuer]
                    marker.update(issuer=issuer, option_count=count, evidence=evidence)
                    if issuer == "entry_life_payment":
                        # Its source is a land, and its controller can pay the fee.
                        projection = observation["projection"]
                        seat = SEATS.index(actor)
                        land = next(card for card in projection["battlefield"][seat] if card["stable"] == source)
                        land["characteristics"]["type_flags"]["land"] = True
                        projection["life_totals"][seat] = 20

                count = marker["option_count"]
                actions = numbered_options(actor, source, count)
                v12._validate_marker_shape(marker)
                v12._validate_legal_actions_v12(actions, actor)
                v12._validate_interposed_menu(observation, actions, marker)

                marker["option_count"] = count + 1
                actions = numbered_options(actor, source, count + 1)
                v12._validate_marker_shape(marker)
                v12._validate_legal_actions_v12(actions, actor)
                with self.assertRaises(v12.FeatureSchemaError) as caught:
                    v12._validate_interposed_menu(observation, actions, marker)
                self.assertEqual(str(caught.exception), error)

    def test_inconsistent_interposed_markers_refuse(self):
        """B25: a mismatched source and a ChooseEffectTarget menu carrying a
        marker each refuse."""
        self.fixture_only()
        marked = self.marked_cases()
        self.assertTrue(marked)
        base = marked[0]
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
        one = numbered_options(observation["acting_player"], marker["source"], 1)
        two = numbered_options(observation["acting_player"], marker["source"], 2)

        v12._validate_interposed_menu(observation, one, marker)
        v12._validate_interposed_menu(observation, one, {**marker, "evidence": {"cards": []}})
        with self.assertRaises(v12.FeatureSchemaError):
            v12._validate_interposed_menu(observation, two, {**marker, "option_count": 2})
        not_in_hand = next(card["stable"] for cards in observation["projection"]["battlefield"] for card in cards)
        with self.assertRaises(v12.FeatureSchemaError):
            v12._validate_interposed_menu(observation, two, {**marker, "option_count": 2,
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
                    if case["label"] == "cr-r-swift-crew-lightning-bolt-p0/opponent/step-11")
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
            case = by_label[f"cr-r-swift-crew-removed-lightning-bolt-{seat}/opponent/step-15"]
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
                 ("cr-c-reanimate-copy-p0/actor/step-6", "copy_entry_choice", 1))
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
                    self.assertEqual(tensor_bits(getattr(encoded, name)),
                                     tensor_bits(getattr(expected, name)), name)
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
        for case in self.fixture["refused"]:
            if case["observation"] is None:
                unreadable.append(case["label"])
                continue
            result = outcome(case)
            with self.subTest(case=case["label"]):
                self.assertTrue(result.startswith(("refuses", "raises")), result)
        print(f"{len(unreadable)} refusals without an observation")

    def looker_menus(self, run: str, wanted) -> list[dict]:
        """The looker's one menu of ``run`` that ``wanted`` accepts, for each
        seat: Rust and the reference agree on it, and each action reference
        carries the card of its row."""
        cases = [case for case in self.fixture["encoded"]
                 if case["label"].startswith(f"{run}-p") and "/opponent/" in case["label"]
                 and case["label"].count("/") == 2 and any(map(wanted, case["legal_actions"]))]
        self.assertEqual([case["label"].split("/")[0] for case in cases], [f"{run}-{seat}" for seat in SEATS])
        for case in cases:
            with self.subTest(case=case["label"]):
                self.assertTrue(case["admitted"])
                self.assertEqual(outcome(case), "matches")
                encoded = v12.encode_decision(case["observation"], case["legal_actions"])
                self.assertTrue(torch.equal(encoded.action_ref_card_ids,
                                            encoded.object_card_ids[encoded.action_ref_node_indices]))
        return cases

    def test_a_looker_choosing_for_its_face_down_pending_source_matches(self):
        """Mother of Runes' five options name the public source of the pending
        record, and the looker reads the card it looked at there, as on the
        record's row. Until the freeze of FlatV9 both encoders refused the menu
        (#1121). A real game reaches it, and a refusal ends the game."""
        self.fixture_only()
        for run in ("cr-r-face-down-record", "cr-r-cauldron-choice-lightning-bolt"):
            for case in self.looker_menus(run, lambda a: a["semantic"]["action_kind"] == "choose_effect_option"):
                with self.subTest(case=case["label"]):
                    observation = copy.deepcopy(case["observation"])
                    source = observation["projection"]["engine_context"]["pending_effect"]["source"]
                    grant, = observation.pop("known_face_down_cards")
                    self.assertEqual(source, grant["object"])
                    actions = case["legal_actions"]
                    self.assertEqual([a["semantic"]["source"] for a in actions], [source] * 5)
                    self.assertEqual(case["tensor"]["action_ref_card_ids"], [grant["card_db_id"] + 1] * 5)

                    # Without the grant both sides carry the public card.
                    encoded = v12.encode_decision(observation, actions)
                    self.assertEqual(encoded.action_ref_card_ids.tolist(), [source["card_db_id"] + 1] * 5)
                    self.assertTrue(torch.equal(encoded.action_ref_card_ids,
                                                encoded.object_card_ids[encoded.action_ref_node_indices]))

    def test_a_looker_targeting_its_known_face_down_source_matches(self):
        """Round 7, finding 1 (the looker's side): the looker answers its own
        crew ability with Tishana's Tidebinder. Its target menu's StackItem
        row names the crew record's public source, and the looker reads the
        card it knows there, as on its row of that source. Until the freeze of
        FlatV9 both encoders refused the menu."""
        self.fixture_only()
        for case in self.looker_menus("cr-r-swift-crew-looker-tidebinder-lightning-bolt",
                                      v12._is_stack_target_row):
            with self.subTest(case=case["label"]):
                grant, = case["observation"]["known_face_down_cards"]
                self.assertIn(grant["card_db_id"] + 1, case["tensor"]["action_ref_card_ids"])
                self.assertNotIn(grant["object"]["card_db_id"] + 1, case["tensor"]["action_ref_card_ids"])

    def test_a_waiting_hideaway_trigger_keeps_the_departed_link_refused(self):
        """A waiting trigger still names the departed exiler, so its link
        cannot be dropped at the actor's trigger-ordering decision: Rust
        refuses the unresolved reference and exports no dropped link, and the
        reference keeps the ExiledBy relation, whose departed endpoint no
        observed object node resolves."""
        self.fixture_only()
        run = "cr-r1-shelldock-waiting-trigger"
        cases = [case for case in self.fixture["refused"]
                 if case["label"].startswith(f"{run}-")
                 and case["menu"].partition(" ")[0] in ("order_triggers", v12.STAGED_NEXT)]
        self.assertCountEqual([case["label"] for case in cases],
                              [f"{run}-{seat}/actor/step-{SHELLDOCK_WAITING_TRIGGER_STEPS[seat]}"
                               for seat in SEATS])
        for case in cases:
            with self.subTest(case=case["label"]):
                self.assertTrue(case["rust"].startswith(("Refuses(", "TensorRefuses(")), case["rust"])
                self.assertEqual(outcome(case), "refuses: " + RELATION_ERROR)

    def test_admitted_fetches_require_known_island_first(self):
        """Reverse the two equally classified Islands throughout each menu.
        Only the tie rule distinguishes this from a valid search order."""
        self.fixture_only()
        for run in ("cr-r1-shelldock-fetch-tie", "cr-ir-dack-oculus-fetch-tie"):
            for seat in SEATS:
                prefix = f"{run}-{seat}/actor/"
                with self.subTest(run=run, seat=seat):
                    cases = [case for case in self.fixture["encoded"]
                             if case["label"].startswith(prefix) and case["label"].count("/") == 2
                             and case["observation"]["extensions"]["decision_local_library"] is not None]
                    self.assertEqual(len(cases), 1)
                    case = cases[0]
                    self.assertTrue(case["admitted"])
                    self.assertEqual(outcome(case), "matches")
                    observation, actions = copy.deepcopy((case["observation"], case["legal_actions"]))
                    cards = observation["extensions"]["decision_local_library"]["cards"]
                    choice = observation["projection"]["engine_context"]["pending_effect"]["choice"]
                    legal = choice["legal_targets"]
                    self.assertEqual(len(cards), 2)
                    self.assertEqual(len(legal), 2)
                    self.assertEqual([row["semantic"]["target"] for row in actions[:2]], legal)
                    cards.reverse()
                    legal.reverse()
                    actions[:2] = actions[:2][::-1]
                    for index, row in enumerate(actions[:2]):
                        row["selected_index"] = index
                    with self.assertRaisesRegex(v12.FeatureSchemaError,
                                                "a tied visible class lists the chooser's known library cards first"):
                        v12.encode_decision(observation, actions)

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

    def test_a_menu_reads_the_card_of_its_own_source(self):
        """The options of an effect from a known face-down source read the card
        the looker knows. A Miracle choice can interrupt that effect, and its
        own Source reference uses the hand card."""
        from test_features_v10 import in_game
        from test_features_v12 import with_extension

        obs = in_game()
        actor = obs["acting_player"]
        source = obs["projection"]["battlefield"][0][0]["stable"]
        known = source["card_db_id"]
        obs["known_face_down_cards"] = [{"object": source, "card_db_id": known, "card_name": ""}]
        source["card_db_id"] = 417
        engine = obs["projection"]["engine_context"]
        engine["current_stage"] = "pending_effect"
        engine["pending_effect"] = {"source": source, "controller": actor,
                                    "choice": {"choice_kind": "options", "player": actor,
                                               "structural_path": [0], "option_count": 2}}
        obs["extensions"]["historical_public_sources"] = [
            {"context": {"kind": "pending_effect"}, "source": source, "stack_item_kind": "activated_ability"}]
        obs = with_extension(obs)
        encoded = v12.encode_decision(obs, numbered_options(actor, source, 2))
        self.assertEqual(encoded.action_ref_card_ids.tolist(), [known + 1] * 2)

        # A record made under another controller has a row of its own. Rust
        # still refuses the looker's menu there.
        moved = copy.deepcopy(obs)
        captured = {**source, "controller": next(seat for seat in SEATS if seat != source["controller"])}
        moved["projection"]["engine_context"]["pending_effect"].update(
            source=captured, controller=captured["controller"])
        moved["extensions"]["historical_public_sources"][0]["source"] = captured
        with self.assertRaisesRegex(v12.FeatureSchemaError, "pending effect.*InvalidReference"):
            v12.encode_decision(moved, numbered_options(actor, captured, 2))

        miracle = obs["own_hand"][0]["stable"]
        obs["extensions"]["flat_v9"]["interposed_effect_choice"] = {
            "issuer": "miracle", "source": miracle, "option_count": 2, "evidence": {}}
        encoded = v12.encode_decision(obs, numbered_options(actor, miracle, 2))
        self.assertEqual(encoded.action_ref_card_ids.tolist(), [miracle["card_db_id"] + 1] * 2)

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
