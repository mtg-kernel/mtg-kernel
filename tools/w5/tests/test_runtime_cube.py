"""Cube M2 T12: the runtime parity and receipt tools accept a correctly pinned Cube segment dealt by the T11 dealer,
reject incompatible deck, schedule and receipt identities, and leave the Pauper mode as it was.

Fixtures (tools/w5/tests/fixtures/cube): the census-r2 fence_v3 pool, A1.3 constants with T9's planning
`pairs_per_update` 8, the smallest Cube base config with the M3.5 recipe, and pins whose `gate1` block marks every
identity that only Gate 1 can fix as a fixture."""
import contextlib
import copy
import hashlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
import runtime_parity as rp  # noqa: E402
import runtime_receipt as rr  # noqa: E402

FIXTURES = Path(__file__).resolve().parent / "fixtures" / "cube"
NAMES = {"pins": "pins.json", "pool": "pool-v3.json", "constants": "constants.json", "base": "base.json"}
DEALER = rp.load_dealer()


def load(name):
    return json.loads((FIXTURES / NAMES[name]).read_text(encoding="utf-8"))


def dump(doc) -> bytes:
    return (json.dumps(doc, indent=2) + "\n").encode("utf-8")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def segment(pins=None, **overrides):
    """The segment the pins declare (optionally for another segment block), as the chain would write it."""
    pins = copy.deepcopy(pins or load("pins"))
    pins["segment"].update(overrides)
    return rp.cube_segment_config(DEALER, load("pool"), load("constants"), load("base"), pins)


class CubeCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.docs = {name: load(name) for name in NAMES}

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, configs, docs=None, repin=("pool", "constants", "base")):
        """Write the configs and inputs; the pins name the written hashes of the inputs in `repin` (and the gate1
        values follow them), so only the change under test differs."""
        docs = copy.deepcopy(docs or self.docs)
        blobs = {name: dump(docs[name]) for name in ("pool", "constants", "base")}
        pins = docs["pins"]
        for name in repin:
            pins[name]["sha256"] = sha(blobs[name])
        pins["gate1"]["pool_sha256"]["value"] = pins["pool"]["sha256"]
        pins["gate1"]["constants_sha256"]["value"] = pins["constants"]["sha256"]
        blobs["pins"] = dump(docs["pins"])
        paths = {}
        for name, blob in blobs.items():
            paths[name] = self.dir / NAMES[name]
            paths[name].write_bytes(blob)
        args = []
        for i, config in enumerate(configs):
            path = self.dir / f"segment-{i}.json"
            path.write_bytes(dump(config))
            args += ["--training-config", str(path)]
        for name in NAMES:
            args += [f"--cube-{name}", str(paths[name])]
        return args

    def parity(self, args):
        out = self.dir / "parity.json"
        out.unlink(missing_ok=True)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            code = rp.main([*args, "--out", str(out)])
        return code, (json.loads(out.read_text(encoding="utf-8")) if out.exists() else None)

    def receipt(self, args, *extra):
        out = self.dir / "receipt.json"
        out.unlink(missing_ok=True)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            code = rr.main([*args, *extra, "--out", str(out)])
        return code, (json.loads(out.read_text(encoding="utf-8")) if out.exists() else None)

    def failed(self, receipt):
        return sorted(k for k, v in receipt["checks"].items() if not v)


class AcceptTests(CubeCase):
    def test_committed_pins_name_the_committed_fixtures_and_the_signed_dealer(self):
        pins = self.docs["pins"]
        for name in ("pool", "constants", "base"):
            self.assertEqual(pins[name]["sha256"], sha((FIXTURES / NAMES[name]).read_bytes()), name)
        self.assertEqual(pins["dealer"]["sha256"], rr.M3_DEALER_SHA256)
        self.assertEqual(sha(rp.CUBE_DEALER.read_bytes()), rr.M3_DEALER_SHA256)

    def test_cli_accepts_the_pinned_segment_and_lists_what_gate_1_fills(self):
        path = self.dir / "segment.json"
        path.write_bytes(dump(segment()))
        args = ["--training-config", str(path)] + [x for name in NAMES for x in (f"--cube-{name}",
                                                                                 str(FIXTURES / NAMES[name]))]
        for tool, extra, code in (("runtime_parity.py", [], 0), ("runtime_receipt.py", [], 0),
                                  ("runtime_receipt.py", ["--production"], 1)):
            out = self.dir / f"{tool}.{len(extra)}.json"
            done = subprocess.run([sys.executable, str(HERE / tool), *args, *extra, "--out", str(out)],
                                  capture_output=True, text=True)
            self.assertEqual(done.returncode, code, (tool, extra, done.stderr))
            receipt = json.loads(out.read_text(encoding="utf-8"))
            if tool == "runtime_parity.py":
                self.assertEqual(receipt["schema"], rp.CUBE_SCHEMA)
                self.assertTrue(all(receipt["checks"].values()), receipt["checks"])
                self.assertEqual(receipt["decks"]["episodes"], 32)
                self.assertIsNone(receipt["schedule"]["first_difference"])
            else:
                self.assertEqual(receipt["schema"], rr.CUBE_SCHEMA)
                expected = ["gate1.external_pins_sha256", "gate1.non_placeholder_play_import",
                            "gate1.segment_checkpoints", "gate1.model_transfer",
                            "recipe.episode_profile", "recipe.prepared_update"] if extra else []
                self.assertEqual(receipt["failing_requirements"], expected)
                self.assertFalse(receipt["production"])
                self.assertEqual(receipt["gate1_to_fill"], [f"gate1.{item}" for item in rr.GATE1_ITEMS])
                self.assertEqual(receipt["pass"], not extra)

    def test_every_dealt_deck_is_a_forty_card_disjoint_flat_v9_cube_deck(self):
        config = segment()
        episodes = list(rp.episodes(config))
        self.assertEqual(len(episodes), 2 * 2 * 8)
        for ep in episodes:
            self.assertEqual((ep["deck_format"], ep["cube_flat_action_contract"], ep["flat_v9"]),
                             ("limited40-v1", True, True))
            self.assertEqual([len(d["mainboard"]) for d in ep["registered"]], [40, 40])
        self.assertEqual(rp.cube_decks([config], self.docs["pool"], 40)["violating_episodes"], 0)

    def test_a_segment_split_across_configs_and_per_segment_fields_are_accepted(self):
        whole = segment()
        first, second = copy.deepcopy(whole), copy.deepcopy(whole)
        first["iterations"], second["iterations"] = whole["iterations"][:1], whole["iterations"][1:]
        second["output_directory"] = "segment-1"
        second["initial_source"]["play_import"]["path"] = "staged-import.json"
        second["initial_source"]["checkpoint"] = {"path": "prior-update.json", "sha256": "1" * 64}
        code, receipt = self.parity(self.write([first, second]))
        self.assertEqual(code, 0, receipt and self.failed(receipt))
        self.assertEqual(receipt["per_segment_fields"][1]["output_directory"], "segment-1")

    def production_inputs(self):
        docs = copy.deepcopy(self.docs)
        source = docs["base"]["initial_source"]
        source["play_import"]["sha256"] = "3" * 64
        source["feature_transfer"] = {"expected_feature_contract_digest": "6" * 64,
                                      "expected_feature_encoding_digest": "7" * 64}
        path = self.dir / "native-genesis.json"
        tensors = [{"name": f"fixture-{index}", "shape": [1], "values": [0]} for index in range(37)]
        path.write_bytes(dump({"schema": "mtg-kernel-expanded-deck-fresh-checkpoint/v1",
                               "training_math": "portable-math-v1", "adam_step": 0,
                               "card_db_hash": docs["pool"]["kernel_carddb_hash"],
                               "feature_contract_digest": "6" * 64, "feature_encoding_digest": "7" * 64,
                               "parameters": tensors, "first_moments": tensors, "second_moments": tensors}))
        digest = sha(path.read_bytes())
        source["checkpoint"] = {"path": str(path), "sha256": digest}
        docs["pins"]["config_segments"] = [
            {"update_start": 0, "update_end": 2, "checkpoint_sha256": digest},
        ]
        docs["base"]["collection_workers"] = 2
        docs["base"]["preparation_workers"] = 2
        docs["base"]["max_prepared_tensor_mebibytes"] = 4096
        docs["base"]["card_semantics"] = {"table_path": "t.json", "table_sha256": "2" * 64}
        docs["base"]["iterations"] = [{"episodes": [{"episode": {
            "opening": "london-v1", "mulligan_modes": ["learned", "learned"],
            "max_physical_decisions": 16384, "max_policy_steps": 32768,
        }}]}]
        for entry in docs["pins"]["gate1"].values():
            entry["fixture"] = False
        for item, value in (
            ("card_semantics", docs["base"]["card_semantics"]),
            ("flatv9_play_import_sha256", source["play_import"]["sha256"]),
            ("flatv9_feature_transfer", source["feature_transfer"]),
        ):
            docs["pins"]["gate1"][item]["value"] = value
        docs["pins"]["episode"].update(priority_windows=["engine-windows-v1"] * 2, max_stack_objects=128)
        return docs

    def test_production_requires_native_admission_of_the_pinned_segment(self):
        docs = self.production_inputs()
        config = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
        args = self.write([config], docs)
        trusted_digest = sha((self.dir / NAMES["pins"]).read_bytes())
        code, receipt = self.receipt(args, "--production", "--cube-pins-sha256", trusted_digest)
        self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.native_config_admission"]))
        config["initial_source"]["checkpoint"] = {"path": "other.json", "sha256": "4" * 64}
        code, receipt = self.receipt(self.write([config], docs), "--production", "--cube-pins-sha256", trusted_digest)
        self.assertEqual(code, 1)
        self.assertIn("raw_cube_parity", receipt["failing_requirements"])
        self.assertIn("gate1.segment_checkpoints", receipt["failing_requirements"])

    def test_production_binds_a_checkpoint_to_its_absolute_update_split(self):
        docs = self.production_inputs()
        docs["pins"]["segment"]["update_end"] = 3
        docs["pins"]["config_segments"] = [
            {"update_start": 0, "update_end": 1,
             "checkpoint_sha256": docs["base"]["initial_source"]["checkpoint"]["sha256"]},
            {"update_start": 1, "update_end": 3, "checkpoint_sha256": "9" * 64},
        ]
        proof = self.dir / "previous-complete.json"
        proof.write_bytes(dump({"schema": "mtg-kernel-native-expanded-iteration/v1",
                               "iteration": 0,
                               "output_identity": {"adam_step": 1, "checkpoint_sha256": "9" * 64}}))
        docs["pins"]["previous_update_receipts"] = {"1": {"path": str(proof), "sha256": sha(proof.read_bytes())}}
        whole = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
        first, second = copy.deepcopy(whole), copy.deepcopy(whole)
        second["output_directory"] = "segment-1"
        second["initial_source"]["checkpoint"] = {"path": "update-0.json", "sha256": "9" * 64}
        for split in (1, 2):
            first["iterations"], second["iterations"] = whole["iterations"][:split], whole["iterations"][split:]
            args = self.write([first, second], docs)
            trusted = sha((self.dir / NAMES["pins"]).read_bytes())
            with patch.object(rr, "validate_cube_native_configs", return_value=[]) as validate:
                code, receipt = self.receipt(args, "--production", "--cube-pins-sha256", trusted)
            self.assertEqual(receipt["raw_failures"], [])
            if split == 1:
                self.assertEqual(code, 0)
                validate.assert_called_once()
            else:
                self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.segment_checkpoints"]))
                validate.assert_not_called()

        first["iterations"], second["iterations"] = whole["iterations"][:1], whole["iterations"][1:]
        counterfeit = {"schema": "mtg-kernel-native-expanded-iteration/v1", "iteration": 0,
                       "output_identity": {"adam_step": 2, "checkpoint_sha256": "9" * 64}}
        proof.write_bytes(dump(counterfeit))
        docs["pins"]["previous_update_receipts"]["1"]["sha256"] = sha(proof.read_bytes())
        args = self.write([first, second], docs)
        trusted = sha((self.dir / NAMES["pins"]).read_bytes())
        code, receipt = self.receipt(args, "--production", "--cube-pins-sha256", trusted)
        self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.segment_checkpoints"]))

    def test_production_binds_native_encoder_retry_resume_to_the_same_completion(self):
        docs = self.production_inputs()
        policy = {"eligible_kinds": ["Action(UnsupportedLegalAction)", "UnsupportedVisibleObservation"],
                  "max_voided_slots_per_update": 1, "max_retry_affected_slots_per_update": 2,
                  "max_run_void_fraction": 0.005, "min_run_slots_for_fraction": 2000}
        docs["base"]["encoder_refusal_voids"] = policy
        docs["pins"]["config_segments"] = [
            {"update_start": 0, "update_end": 1,
             "checkpoint_sha256": docs["base"]["initial_source"]["checkpoint"]["sha256"]},
            {"update_start": 1, "update_end": 2, "checkpoint_sha256": "9" * 64},
        ]
        proof_path = self.dir / "previous-complete.json"
        proof = {"schema": "mtg-kernel-native-expanded-iteration/v1", "iteration": 0,
                 "output_identity": {"adam_step": 1, "checkpoint_sha256": "9" * 64},
                 "encoder_refusal_voids": {"config": dict(policy)}}
        whole = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
        first, second = copy.deepcopy(whole), copy.deepcopy(whole)
        first["iterations"], second["iterations"] = whole["iterations"][:1], whole["iterations"][1:]
        second["output_directory"] = "segment-1"
        second["initial_source"]["checkpoint"] = {"path": "update-0.json", "sha256": "9" * 64}

        for case in ("match", "missing_native_pin", "other_native_pin", "genesis_pin", "other_policy"):
            with self.subTest(case=case):
                saved = copy.deepcopy(proof)
                if case == "other_policy":
                    saved["encoder_refusal_voids"]["config"]["max_run_void_fraction"] = 0.01
                proof_path.write_bytes(dump(saved))
                pin = {"path": str(proof_path), "sha256": sha(proof_path.read_bytes())}
                docs["pins"]["previous_update_receipts"] = {"1": pin}
                first.pop("encoder_refusal_previous_iteration", None)
                second["encoder_refusal_previous_iteration"] = pin
                if case == "missing_native_pin":
                    second.pop("encoder_refusal_previous_iteration")
                elif case == "other_native_pin":
                    second["encoder_refusal_previous_iteration"] = dict(pin, sha256="8" * 64)
                elif case == "genesis_pin":
                    first["encoder_refusal_previous_iteration"] = pin
                args = self.write([first, second], docs)
                trusted = sha((self.dir / NAMES["pins"]).read_bytes())
                with patch.object(rr, "validate_cube_native_configs", return_value=[]) as validate:
                    code, receipt = self.receipt(args, "--production", "--cube-pins-sha256", trusted)
                self.assertEqual(receipt["raw_failures"], [])
                if case == "match":
                    self.assertEqual((code, receipt["failing_requirements"]), (0, []))
                    validate.assert_called_once()
                else:
                    self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.segment_checkpoints"]))
                    validate.assert_not_called()

    def test_missing_flat_v9_refuses_even_with_the_exact_dealer_schedule(self):
        config = segment()
        del config["iterations"][0]["episodes"][0]["episode"]["flat_v9"]
        code, receipt = self.parity(self.write([config]))
        self.assertEqual((code, self.failed(receipt)),
                         (1, ["episodes_carry_the_pinned_opt_ins", "schedule_equals_the_dealer"]))
        self.assertEqual(receipt["schedule"]["first_difference"]["fields"], ["episode.flat_v9"])

    def test_update_zero_rejects_a_consistently_repinned_trained_checkpoint(self):
        docs = self.production_inputs()
        genesis = docs["base"]["initial_source"]["checkpoint"]
        path = Path(genesis["path"])
        trained = json.loads(path.read_bytes())
        trained["adam_step"] = 3
        path.write_bytes(dump(trained))
        genesis["sha256"] = sha(path.read_bytes())
        docs["pins"]["config_segments"][0]["checkpoint_sha256"] = genesis["sha256"]
        config = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
        args = self.write([config], docs)
        trusted = sha((self.dir / NAMES["pins"]).read_bytes())
        with patch.object(rr, "validate_cube_native_configs") as validate:
            code, receipt = self.receipt(args, "--production", "--cube-pins-sha256", trusted)
        self.assertEqual(receipt["raw_failures"], [])
        self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.segment_checkpoints"]))
        validate.assert_not_called()

    def test_update_zero_rejects_nonzero_moments_and_the_wrong_feature_pair(self):
        for field in ("first_moments", "feature_contract_digest"):
            with self.subTest(field=field):
                docs = self.production_inputs()
                genesis = docs["base"]["initial_source"]["checkpoint"]
                path = Path(genesis["path"])
                checkpoint = json.loads(path.read_bytes())
                if field == "first_moments":
                    checkpoint[field][0]["values"][0] = 1
                else:
                    checkpoint[field] = "f" * 64
                path.write_bytes(dump(checkpoint))
                genesis["sha256"] = sha(path.read_bytes())
                docs["pins"]["config_segments"][0]["checkpoint_sha256"] = genesis["sha256"]
                config = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
                args = self.write([config], docs)
                trusted = sha((self.dir / NAMES["pins"]).read_bytes())
                with patch.object(rr, "validate_cube_native_configs") as validate:
                    code, receipt = self.receipt(args, "--production", "--cube-pins-sha256", trusted)
                self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.segment_checkpoints"]))
                validate.assert_not_called()

    def test_native_validation_must_bind_exact_config_bytes_and_carddb(self):
        trainer = self.dir / "pinned-trainer"
        trainer.write_bytes(b"trainer fixture")
        docs = self.production_inputs()
        docs["pins"]["trainer_sha256"] = sha(trainer.read_bytes())
        config = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
        args = self.write([config], docs)
        config_path = self.dir / "segment-0.json"
        validation = {
            "schema": "phase1-native-expanded-config-validation/v1",
            "config_sha256": sha(config_path.read_bytes()),
            "validation_scope": "config-shape-and-registered-cards-only",
            "native_execution": False, "model_loaded": False,
            "runtime": {"card_db_hash": docs["pool"]["kernel_carddb_hash"]},
        }
        production_args = ("--production", "--cube-pins-sha256", sha((self.dir / NAMES["pins"]).read_bytes()),
                           "--cube-trainer", str(trainer))
        command = [str(trainer.resolve()), "--validate-config", str(config_path.resolve())]
        with patch.object(rr.subprocess, "run") as run:
            run.return_value = subprocess.CompletedProcess(command, 0, json.dumps(validation), "")
            code, receipt = self.receipt(args, *production_args)
            self.assertEqual((code, receipt["native_config_validation"]), (0, [validation]))
            run.assert_called_once_with(command, capture_output=True, text=True, timeout=60)

            validation["config_sha256"] = "5" * 64
            run.return_value.stdout = json.dumps(validation)
            code, receipt = self.receipt(args, *production_args)
            self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.native_config_admission"]))

    def test_empty_colliding_and_nonresuming_splits_refuse(self):
        whole = segment()
        first, second = copy.deepcopy(whole), copy.deepcopy(whole)
        first["iterations"], second["iterations"] = whole["iterations"][:1], whole["iterations"][1:]
        second["initial_source"]["checkpoint"] = {"path": "prior.json", "sha256": "1" * 64}
        for configs in ([dict(first, iterations=[]), whole], [first, second],
                        [first, dict(second, output_directory="other", initial_source=first["initial_source"])]):
            code, receipt = self.parity(self.write(configs))
            self.assertEqual((code, self.failed(receipt)), (1, ["run_fields_equal_the_base"]))

    def test_production_checks_actual_episode_profile_and_preparation_recipe(self):
        cases = (
            ("recipe.episode_profile", lambda docs: docs["pins"]["episode"].pop("priority_windows")),
            ("recipe.episode_profile", lambda docs: docs["base"]["iterations"][0]["episodes"][0]["episode"].update(
                runtime_rules="resolution-boundary-v1")),
            ("recipe.prepared_update", lambda docs: docs["base"].update(update_backward_execution="fixed_partition_4")),
            ("recipe.prepared_update", lambda docs: docs["base"].update(preparation_workers=1)),
            ("recipe.prepared_update", lambda docs: docs["base"].pop("max_prepared_tensor_mebibytes")),
            ("recipe.prepared_update", lambda docs: docs["base"].update(max_prepared_tensor_mebibytes=256)),
        )
        for check, mutate in cases:
            docs = self.production_inputs()
            mutate(docs)
            config = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
            args = self.write([config], docs)
            code, receipt = self.receipt(args, "--production", "--cube-pins-sha256",
                                         sha((self.dir / NAMES["pins"]).read_bytes()))
            self.assertEqual((code, receipt["failing_requirements"]), (1, [check]))

    def test_relabelled_fixtures_cannot_make_a_production_receipt(self):
        docs = copy.deepcopy(self.docs)
        for entry in docs["pins"]["gate1"].values():
            entry["fixture"] = False
        args = self.write([segment()], docs)
        code, receipt = self.receipt(args, "--production")
        self.assertEqual(code, 1)
        self.assertFalse(receipt["production"])
        self.assertIn("gate1.external_pins_sha256", receipt["failing_requirements"])
        self.assertIn("gate1.non_placeholder_play_import", receipt["failing_requirements"])

    def test_different_initial_source_refuses_before_receipting_the_segment(self):
        mutations = (
            {"unrelated": True},
            {"play_import": {"path": "other.json", "sha256": "1" * 64}, "checkpoint": None},
        )
        for source in mutations:
            config = segment()
            config["initial_source"] = source
            code, receipt = self.parity(self.write([config]))
            self.assertEqual((code, self.failed(receipt)), (1, ["run_fields_equal_the_base"]))


class DeckIdentityTests(CubeCase):
    def edited(self, edit):
        config = segment()
        ep = config["iterations"][0]["episodes"][2]["episode"]
        edit(ep)
        code, receipt = self.parity(self.write([config]))
        self.assertEqual(code, 1)
        self.assertIn("decks_are_dealt_cube_decks", self.failed(receipt))
        self.assertIn("schedule_equals_the_dealer", self.failed(receipt))
        return receipt["decks"]["violations"][0]["problems"]

    def test_a_card_outside_the_pinned_pool_is_refused(self):
        pool = load("pool")
        outside = 1 + max(c["card_id"] for key in ("spells", "nonbasic_lands", "basics") for c in pool[key])

        def swap(ep):  # a card the fence_v3 pool does not hold (fenced, gapped or from another format)
            for deck in ep["registered"] + ep["selected"]:
                deck["mainboard"][0] = outside
        self.assertIn("outside the pinned pool", " ".join(self.edited(swap)))

    def test_a_nonbasic_card_in_both_decks_is_refused(self):
        def share(ep):
            card = next(i for i in ep["registered"][0]["mainboard"] if i not in {b["card_id"] for b in
                                                                                  load("pool")["basics"]})
            for side in ("registered", "selected"):
                ep[side][1]["mainboard"][-1] = card
        self.assertIn("nonbasic cards in both decks", " ".join(self.edited(share)))

    def test_a_sixty_card_deck_or_a_sideboard_is_refused(self):
        def grow(ep):
            for side in ("registered", "selected"):
                ep[side][0]["mainboard"] += ep[side][0]["mainboard"][:20]
                ep[side][1]["sideboard"] = [ep[side][1]["mainboard"][0]]
        problems = " ".join(self.edited(grow))
        self.assertIn("holds 60 cards, not 40", problems)
        self.assertIn("has a sideboard", problems)


class ScheduleIdentityTests(CubeCase):
    def test_another_segment_of_valid_decks_is_refused_with_its_first_difference(self):
        for overrides in ({"run": "seg1"}, {"update_start": 1, "update_end": 3}, {"namespace": "m2-t12-heldout"}):
            code, receipt = self.parity(self.write([segment(**overrides)]))
            self.assertEqual(code, 1, overrides)
            self.assertEqual(self.failed(receipt), ["schedule_equals_the_dealer"], overrides)
            self.assertEqual(receipt["schedule"]["first_difference"]["slot"], 0)

    def test_corrupt_range_refuses_before_dealer_replay(self):
        docs = copy.deepcopy(self.docs)
        docs["pins"]["segment"]["update_end"] = 10**12
        args = self.write([segment()], docs)
        with patch.object(rp, "cube_segment_config") as build:
            code, receipt = self.parity(args)
        self.assertEqual((code, self.failed(receipt)), (1, ["schedule_equals_the_dealer"]))
        self.assertEqual(receipt["schedule"]["first_difference"],
                         {"iterations": 2, "expected_iterations": 10**12})
        build.assert_not_called()

    def test_cube_parity_refuses_missing_source_path_and_duplicate_json_members(self):
        config = segment()
        del config["initial_source"]["play_import"]["path"]
        code, receipt = self.parity(self.write([config]))
        self.assertEqual((code, self.failed(receipt)), (1, ["run_fields_equal_the_base"]))

        args = self.write([segment()])
        payload = Path(args[1])
        encoded = payload.read_bytes()
        payload.write_bytes(b'{"schema":"wrong-schema",' + encoded[1:])
        code, receipt = self.parity(args)
        self.assertEqual((code, receipt), (1, None))

    def test_a_changed_seed_seat_or_opponent_is_located(self):
        cases = {"episode.seed": lambda e: e["episode"].update(seed=e["episode"]["seed"] + 1),
                 "episode.learner_seat": lambda e: e["episode"].update(learner_seat=1 - e["episode"]["learner_seat"]),
                 "opponent": lambda e: e.update(opponent={"kind": "initial"})}
        for field, edit in cases.items():
            config = segment()
            edit(config["iterations"][1]["episodes"][5])
            code, receipt = self.parity(self.write([config]))
            self.assertEqual(code, 1, field)
            self.assertEqual(receipt["schedule"]["first_difference"],
                             {"iteration": 1, "slot": 5, "fields": [field],
                              "expected_id": segment()["iterations"][1]["episodes"][5]["episode"]["id"]})

    def test_missing_opt_ins_and_a_changed_run_field_are_refused(self):
        config = segment()
        for item in config["iterations"]:
            for entry in item["episodes"]:
                del entry["episode"]["deck_format"]
        code, receipt = self.parity(self.write([config]))
        self.assertEqual(self.failed(receipt), ["episodes_carry_the_pinned_opt_ins", "schedule_equals_the_dealer"])
        config = segment()
        config["learning_rate"] = 0.001
        code, receipt = self.parity(self.write([config]))
        self.assertEqual((code, self.failed(receipt)), (1, ["run_fields_equal_the_base"]))

    def test_the_pins_must_declare_both_opt_ins_and_stamp_only_known_fields(self):
        for episode in ({"deck_format": "limited40-v1"}, {"deck_format": "limited40-v1",
                                                          "cube_flat_action_contract": 1},
                        dict(rp.CUBE_OPT_INS, london_keep_offset=0.0)):
            docs = copy.deepcopy(self.docs)
            docs["pins"]["episode"] = episode
            code, receipt = self.parity(self.write([segment()], docs))
            self.assertEqual((code, receipt), (1, None), episode)


class ReceiptIdentityTests(CubeCase):
    def test_unpinned_inputs_fail_their_identity_checks(self):
        docs = copy.deepcopy(self.docs)
        docs["pins"]["dealer"]["sha256"] = "4" * 64
        docs["pins"]["pool"]["kernel_carddb_hash"] = "0123456789abcdef"
        code, receipt = self.parity(self.write([segment()], docs))
        self.assertEqual((code, self.failed(receipt)), (1, ["dealer_is_pinned", "pool_is_pinned"]))
        checks = {"pool": "pool_is_pinned", "constants": "constants_are_pinned", "base": "base_is_pinned"}
        for name, check in checks.items():  # an input whose bytes are not the pinned ones
            docs = copy.deepcopy(self.docs)
            docs["pins"][name]["sha256"] = "6" * 64
            code, receipt = self.parity(self.write([segment()], docs,
                                                   repin=[n for n in NAMES if n not in ("pins", name)]))
            self.assertEqual((code, self.failed(receipt)), (1, [check]), name)

    def test_signed_identities_fail_the_receipt_even_when_consistently_repinned(self):
        cases = {
            "recipe.training_math": lambda d: d["base"].pop("training_math"),
            "recipe.loss_selection": lambda d: d["base"]["loss_selection"].update(pregame_advantage="terminal_v1"),
            "recipe.learning_rate": lambda d: d["base"].update(learning_rate=0.0002),
            "recipe.absent_paths": lambda d: d["base"].update(update_backend="gpu"),
            "max_non_natural_episode_fraction": lambda d: d["base"].update(max_non_natural_episode_fraction=0.01),
            "pool_input.fence": lambda d: d["pool"]["input_sha256"].update(fence="5" * 64)
            or d["pins"]["pool"]["input_sha256"].update(fence="5" * 64),
            "pool_counts": lambda d: d["pool"]["fenced"].pop(),
        }
        for rid, edit in cases.items():
            docs = copy.deepcopy(self.docs)
            edit(docs)
            code, receipt = self.receipt(self.write([rp.cube_segment_config(DEALER, docs["pool"], docs["constants"],
                                                                            docs["base"], docs["pins"])], docs))
            self.assertEqual(code, 1, rid)
            self.assertEqual(receipt["failing_requirements"], [rid], rid)
            self.assertEqual(receipt["raw_failures"], [], rid)

    def test_t9_batch_layout_binds_the_non_natural_fraction_and_the_gate1_value(self):
        self.assertEqual(rr.non_natural_fraction(8), 0.0625)
        self.assertEqual(rr.non_natural_fraction(12), 1 / 24)
        docs = copy.deepcopy(self.docs)
        docs["constants"]["pairs_per_update"] = 12
        docs["base"]["max_non_natural_episode_fraction"] = 1 / 24
        config = rp.cube_segment_config(DEALER, docs["pool"], docs["constants"], docs["base"], docs["pins"])
        code, receipt = self.receipt(self.write([config], docs))
        self.assertEqual((code, receipt["failing_requirements"]), (1, ["gate1.pairs_per_update"]))
        docs["pins"]["gate1"]["pairs_per_update"]["value"] = 12
        code, receipt = self.receipt(self.write([config], docs))
        self.assertEqual((code, receipt["failing_requirements"]), (0, []))
        docs["constants"]["pairs_per_update"] = 7  # odd: the dealer refuses it, so no receipt
        self.assertEqual(self.receipt(self.write([config], docs)), (1, None))

    def test_a_gate1_block_must_name_every_item(self):
        docs = copy.deepcopy(self.docs)
        del docs["pins"]["gate1"]["card_semantics"]
        self.assertEqual(self.receipt(self.write([segment()], docs)), (1, None))


class PauperUnchangedTests(unittest.TestCase):
    def run_main(self, main, argv):
        err = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err), \
                self.assertRaises(SystemExit) as stop:
            main(argv)
        return stop.exception.code, err.getvalue()

    def test_without_cube_pins_the_board_arguments_stay_required(self):
        code, err = self.run_main(rp.main, ["--training-config", "t.json"])
        self.assertEqual(code, 2)
        self.assertIn("the following arguments are required: --board-run, --repo", err)
        code, err = self.run_main(rr.main, ["--training-config", "t.json"])
        self.assertEqual(code, 2)
        self.assertIn("required: --board-run, --board-snapshot, --repo, --amendment", err)

    def test_modes_do_not_mix(self):
        cube = ["--cube-pins", "p", "--cube-pool", "q", "--cube-constants", "c", "--cube-base", "b"]
        code, err = self.run_main(rp.main, ["--training-config", "t", *cube, "--repo", "r"])
        self.assertEqual(code, 2)
        self.assertIn("--repo not allowed with --cube-pins", err)
        code, err = self.run_main(rp.main, ["--training-config", "t", "--board-run", "b", "--repo", "r",
                                            "--cube-pool", "q"])
        self.assertIn("need --cube-pins", err)
        code, err = self.run_main(rp.main, ["--training-config", "t", "--cube-pins", "p"])
        self.assertIn("--cube-pins requires --cube-pool, --cube-constants, --cube-base", err)
        code, err = self.run_main(rr.main, ["--training-config", "t", *cube, "--census", "c"])
        self.assertIn("--census not allowed with --cube-pins", err)


class HandProfileTests(CubeCase):
    """Small synthetic chains only. The CLI subprocess stand-in never opens a model."""

    def pin(self, path, doc):
        path.parent.mkdir(parents=True, exist_ok=True)
        data = dump(doc)
        path.write_bytes(data)
        return {"path": str(path), "sha256": sha(data)}

    def setUp(self):
        super().setUp()
        self.docs = AcceptTests.production_inputs(self)
        self.pins = pins = self.docs["pins"]
        self.base = base = self.docs["base"]
        pool = self.docs["pool"]
        self.assertEqual(pins["segment"]["namespace"], "m2-t12-fixture")
        pins.pop("note")
        pins["dealer"].pop("path")
        pins.update(schema=rp.HAND_PINS, profile=copy.deepcopy(rp.HAND_PROFILE),
                    episode=copy.deepcopy(rp.HAND_EPISODE), previous_update_receipts={})
        self.trainer = self.dir / "trainer"
        self.trainer.write_bytes(b"synthetic validation only")
        pins["trainer_sha256"] = sha(self.trainer.read_bytes())
        cards = [dict(c, has_definition=True) for k in ("spells", "nonbasic_lands", "basics") for c in pool[k]]
        cards.extend(dict(name=c["name"], card_id=None, colors=[], is_land=False, has_definition=False)
                     for c in pool["fenced"])
        self.docs["id_export"] = {"schema": "cube_card_ids/v1", "cards": cards,
                                  "kernel_carddb_hash": pool["kernel_carddb_hash"]}
        self.runtime = {"engine_commit": "a" * 40, "tracked_tree_sha256": "b" * 64,
                        "card_registry_sha256": "c" * 64, "feature_identity_source_sha256": "d" * 64,
                        "card_db_hash": pool["kernel_carddb_hash"]}
        self.data = HERE.parents[1] / "data"
        active = (self.data / "flat_policy_v9/feature_contract_v9.json").read_bytes()
        imported = (self.data / "flat_policy_v4/feature_contract_v4.json").read_bytes()
        desc, fresh = rp.read_cube_json(active), rp.read_cube_json(imported)
        pair = ("feature_contract_digest", "feature_encoding_digest")
        self.features = {k: desc[k] for k in pair}
        self.import_features = {k: fresh[k] for k in pair}
        self.import_source = {"features_source_sha256": fresh["features_source_sha256"],
                              "feature_descriptor_sha256": sha(imported)}
        self.active = {k: desc[k] for k in ("feature_schema_version", "feature_registry_version",
                                            "features_source_sha256")}
        self.active["feature_descriptor_sha256"] = sha(active)
        base.pop("card_semantics")
        base.update(schema=rp.HAND_RUN, output_directory=str(self.dir / "run0"), **rp.HAND_PROFILE)
        base["encoder_refusal_voids"] = {
            "eligible_kinds": ["Action(UnsupportedLegalAction)", "UnsupportedVisibleObservation"],
            "max_voided_slots_per_update": 1, "max_retry_affected_slots_per_update": 2,
            "max_run_void_fraction": 0.005, "min_run_slots_for_fraction": 2000}
        source = base["initial_source"]
        source["feature_transfer"] = {f"expected_{k}": v for k, v in self.features.items()}
        play = {"schema": "mtg-kernel-fresh-initialization-source/v1",
                "initialization": self.pin(self.dir / "initial.json", {"synthetic": True}),
                "parameters": self.pin(self.dir / "parameters", [0])}
        source["play_import"] = self.pin(self.dir / "import.json", play)
        self.genesis = rp.read_cube_json(Path(source["checkpoint"]["path"]).read_bytes())
        self.genesis.update(**self.features, trajectories=[], loss_identity="gae_advantage_value/v1",
                            gamma_bits=rr.f32_bits(1), gae_lambda_bits=rr.f32_bits(0.9), entropy_coefficient_bits=0,
                            learning_rate_bits=rr.f32_bits(0.0001), value_coefficient_bits=rr.f32_bits(0.5),
                            source_import={**self.import_features, **self.import_source,
                                           "schema": "mtg-kernel-fresh-play-initialization/v1",
                                           "initialization_manifest_sha256": play["initialization"]["sha256"],
                                           "initial_weights_sha256": play["parameters"]["sha256"],
                                           "destination_card_db_hash": pool["kernel_carddb_hash"]})
        self.sync_genesis()
        self.change_validation = lambda _record: None

    def sync_genesis(self):
        checkpoint = self.pin(self.dir / "native-genesis.json", self.genesis)
        self.base["initial_source"]["checkpoint"] = checkpoint
        self.pins["config_segments"] = [{"update_start": 0, "update_end": 2, "checkpoint": dict(checkpoint),
                                         "output_directory": self.base["output_directory"]}]

    def inputs(self):
        blobs = {k: dump(self.docs[k]) for k in ("id_export", "base", "constants")}
        pins = self.pins
        for obj in (self.docs["pool"], pins["pool"]):
            obj["input_sha256"]["id_export"] = sha(blobs["id_export"])
        blobs["pool"] = dump(self.docs["pool"])
        for key in ("pool", "constants", "base"):
            pins[key]["sha256"] = sha(blobs[key])
        observed = rr.gate1_observed({"inputs": {k + "_sha256": sha(v) for k, v in blobs.items()}},
                                     self.docs["pool"], self.docs["constants"], self.base)
        for key, value in observed.items():
            pins["gate1"][key].update(value=value, fixture=True)
        blobs["pins"] = dump(pins)
        return blobs, sha(blobs["pins"])

    def write_hand(self):
        blobs, stamp = self.inputs()
        args = ["--cube-pins-sha256", stamp]
        for key, data in blobs.items():
            path = self.dir / f"{key}.json"
            path.write_bytes(data)
            args.extend(["--cube-" + key.replace("_", "-"), str(path)])
        self.configs = []
        for i, raw in enumerate(rp.cube_hand_configs_v2(blobs, stamp)):
            path = self.dir / f"config{i}.json"
            path.write_bytes(raw)
            self.configs.append(path)
            args.extend(["--training-config", str(path)])
        return args

    @staticmethod
    def typed(path):
        # Stand-in for the trainer's independent typed hash. Deliberately differs from the raw file pin.
        return sha(b"typed\0" + path.read_bytes())

    def validation(self, args, **_kwargs):
        path = Path(args[2])
        self.assertEqual(args, [str(self.trainer.resolve()), "--validate-config", str(path)])
        self.assertIn(path, [p.resolve() for p in self.configs])
        config = rp.read_cube_json(path.read_bytes())
        record = {"schema": rp.HAND_VALIDATION, "config_sha256": sha(path.read_bytes()),
                  "runtime": dict(self.runtime), "iterations": len(config["iterations"]),
                  "cube_hand": {**rp.HAND_PROFILE, "run_config_sha256": self.typed(path), "eternal_fixtures": True,
                                "card_semantics": self.semantics if "card_semantics" in config else None},
                  "episode_count": 16 * len(config["iterations"]), "collection_workers": 2, "preparation_workers": 2,
                  "native_execution": False, "model_loaded": False,
                  "validation_scope": "config-shape-and-registered-cards-only"}
        self.change_validation(record)
        return subprocess.CompletedProcess(args, 0, json.dumps(record), "")

    def checked(self, args, ok, *, calls=None):
        with patch.object(rr.subprocess, "run", side_effect=self.validation) as run:
            code, receipt = self.receipt(args, "--cube-trainer", str(self.trainer))
        self.assertEqual(code, 0 if ok else 1, receipt)
        if calls is not None:
            self.assertEqual(run.call_count, calls)
        if not ok:
            self.assertIsNone(receipt)
            return
        self.assertEqual(receipt["schema"], rr.HAND_RECEIPT)
        self.assertIs(receipt["pass"], True)
        for k in ("signed", "production", "model_loaded", "native_execution"):
            self.assertIs(receipt[k], False)
        self.assertEqual(receipt["raw"]["schema"], rp.HAND_PARITY)
        self.assertEqual(receipt["raw"]["episode_runtime_profiles"], [{**rr.M3_EPISODE_PROFILE, rp.HAND: True}])
        self.assertEqual(run.call_count, len(self.configs))
        self.assertTrue(all(not Path(s["output_directory"]).exists() for s in self.pins["config_segments"][-1:]))

    def test_writer_replays_dealer_with_strict_hand_stamps_and_pins(self):
        paths = sys.path[:]
        args = self.write_hand()
        self.assertEqual(sys.path, paths)
        original = DEALER.build_schedule(self.docs["pool"], self.docs["constants"], "m2-t12-fixture", "seg0",
                                         0, 2, base_config=self.base)
        config = rp.read_cube_json(self.configs[0].read_bytes())
        self.assertEqual(len(list(rp.episodes(config))), 32)
        for ep, expected in zip(rp.episodes(config), rp.episodes(original), strict=True):
            self.assertNotIn(rp.HAND, expected)
            self.assertTrue(rp.same_json(ep, {**expected, **rp.HAND_EPISODE}))
        code, raw = self.parity(args)
        self.assertEqual(code, 0)
        self.assertIs(raw["signed"], False)
        self.assertEqual(raw["decks"]["violating_episodes"], 0)
        self.checked(args, True)
        self.checked([*args, "--production"], False, calls=0)
        self.checked(args[2:], False, calls=0)
        self.checked([args[0], "f" * 64, *args[2:]], False, calls=0)
        self.trainer.write_bytes(b"other")
        self.checked(args, False, calls=0)

    def test_legacy_reproduction_and_cross_schema_refusal(self):
        self.assertEqual(sha(dump(segment())), "b696c0ef15174a57c5313af3d62349a8bebb5e71fbe6e5646d37b68a0e451c1f")
        docs = {k: load(k) for k in NAMES}
        legacy = segment()
        for place in (docs["base"], next(rp.episodes(legacy)), docs["pins"]):
            with self.subTest(keys=list(place)):
                place[rp.HAND] = True
                args = self.write([legacy], docs)
                self.assertEqual(self.parity(args)[0], 1)
                self.assertEqual(self.receipt(args)[0], 1)
                del place[rp.HAND]
        prior = self.write_hand()
        v1_args = [item for flag, value in zip(prior[::2], prior[1::2], strict=True)
                   if flag not in ("--cube-id-export", "--cube-pins-sha256") for item in (flag, value)]
        self.assertEqual(self.parity(v1_args)[0], 1)
        self.assertEqual(self.receipt(v1_args)[0], 1)
        for blob in (b'{"hand_knowledge_by_name_v2":true,"hand_knowledge_by_name_v2":true}', b'{"x":1e999}'):
            with self.assertRaises(rp.ParityError):
                rp.read_cube_json(blob)

    def test_schedules_compare_exact_order_and_types(self):
        args = self.write_hand()
        path = self.configs[0]
        clean = rp.read_cube_json(path.read_bytes())
        for change in ("reverse", "shift", "remove", "number", "other seat", "current", "card", "cap", "blank"):
            with self.subTest(change=change):
                config = copy.deepcopy(clean)
                entries = config["iterations"][-1]["episodes"]
                episode = entries[-1]["episode"]
                if change == "reverse":
                    entries.reverse()
                elif change == "shift":
                    config["iterations"].reverse()
                elif change == "remove":
                    del episode[rp.HAND]
                elif change == "number":
                    episode[rp.HAND] = 1
                elif change == "other seat":
                    episode["learner_seat"] ^= 1
                elif change == "current":
                    entries[-1]["opponent"]["kind"] = "initial"
                elif change == "card":
                    episode["selected"][1]["mainboard"][0] += 1
                elif change == "cap":
                    episode["max_policy_steps"] += 1
                elif change == "blank":
                    config[rp.HAND] = False
                path.write_bytes(rp.hand_json_bytes(config))
                self.checked(args, False, calls=0)
        data = rp.hand_json_bytes(clean)
        path.write_bytes(data.replace(b'"schema":', b'"schema":"ignored","schema":', 1))
        self.checked(args, False, calls=0)
        path.write_bytes(dump(clean))
        self.checked(args, False, calls=0)
        with patch.object(rp, "CONFIG_LIMIT", len(data) - 1), self.assertRaisesRegex(rp.ParityError, "update boundary"):
            rp.cube_hand_configs_v2(*self.inputs())

    def test_repinning_an_invalid_base_or_pool_cannot_make_it_valid(self):
        pins, base = self.pins, self.base
        template = base["iterations"][0]["episodes"][0]["episode"]
        for block, key, value in (
            (pins, "schema", rp.CUBE_PINS_SCHEMA), (pins["profile"], rp.HAND, 1),
            (pins, "extra", False), (pins["episode"], "starting_player", 0), (base, "schema", "v1"),
            (base, "cube_hand_profile", None), (base, "opponents", [1]), (template, rp.HAND, True),
            (base, "ex1", None), (base, "encoder_refusal_previous_iteration", None),
            (base["encoder_refusal_voids"], "max_voided_slots_per_update", True),
            (pins["config_segments"][0], "update_start", False), (pins["config_segments"][0], "update_end", 1),
            (self.docs["pool"]["spells"][0], "card_id", 999999),
            (self.docs["pool"]["fenced"][0], "reason", "changed"),
            (self.docs["constants"], "pairs_per_update", 3),
        ):
            with self.subTest(key=key), patch.dict(block, {key: value}), self.assertRaises(rp.ParityError):
                rp.cube_hand_configs_v2(*self.inputs())

    def test_writer_rejects_invalid_gate_items_before_dealing(self):
        blobs, _ = self.inputs()
        pins = rp.read_cube_json(blobs["pins"])
        gate = pins["gate1"]
        for block, key, value in (
            (pins, "gate1", {}), (gate, "unknown", {}),
            (gate["pool_sha256"], "value", "1" * 64), (gate["pool_sha256"], "alias", False),
            (gate["pairs_per_update"], "value", 8.0), (gate["id_export_sha256"], "fixture", 1),
            (gate["card_semantics"], "owner", " "), (gate["card_semantics"], "section", 1),
        ):
            with self.subTest(key=key), patch.dict(block, {key: value}), patch.object(rp, "load_dealer") as load:
                blobs["pins"] = dump(pins)
                with self.assertRaises(rp.ParityError):
                    rp.cube_hand_configs_v2(blobs, sha(blobs["pins"]))
                load.assert_not_called()
        transfer = self.base["initial_source"]["feature_transfer"]
        with patch.dict(transfer, {"expected_feature_contract_digest": "d" * 64}), self.assertRaises(rp.ParityError):
            rp.cube_hand_configs_v2(*self.inputs())

    def test_typed_digest_required_and_validator_is_not_interchangeable_with_v1(self):
        args = self.write_hand()
        for key, value in (("schema", "phase1-native-expanded-config-validation/v1"), ("model_loaded", 0),
                           ("iterations", 2.0), ("episode_count", 31), ("config_sha256", "f" * 64),
                           ("cube_hand", {}), ("extra", True)):
            with self.subTest(key=key):
                self.change_validation = lambda r: r.update({key: value})
                self.checked(args, False, calls=1)
        for key, value in (("run_config_sha256", "x"), ("run_config_sha256", "0" * 64),
                           ("cube_hand_profile", "v1"), (rp.HAND, 1), ("eternal_fixtures", False),
                           ("card_semantics", {})):
            with self.subTest(key=key):
                self.change_validation = lambda r: r["cube_hand"].update({key: value})
                self.checked(args, False, calls=1)
        malformed = subprocess.CompletedProcess([], 0, '{"schema":"v1","schema":"v2"}', "")
        with patch.object(rr.subprocess, "run", return_value=malformed):
            self.assertEqual(self.receipt(args, "--cube-trainer", str(self.trainer))[0], 1)
        self.change_validation = lambda r: r.update(schema="phase1-native-expanded-config-validation/v1")
        raw = self.parity(args)[1]
        with patch.object(rr.subprocess, "run", side_effect=self.validation), self.assertRaises(rp.ParityError):
            rr.validate_cube_native_configs(self.trainer, self.pins["trainer_sha256"], raw, self.configs)

    def test_genesis_matches_the_arm_admitted_by_the_trainer(self):
        self.semantics = {"binding": "b" * 64, "parameters": 16, "table_sha256": "c" * 64}
        zeros = [0] * self.semantics["parameters"]
        section = {"schema": "card_semantics_e1", "binding": self.semantics["binding"], "p_step": 0,
                   "weight": zeros, "first_moments": zeros, "second_moments": zeros}
        self.genesis.update(card_semantics=section, model_architecture_version="kernel-policy-value-net-8-v9-cube+cse1")
        self.sync_genesis()
        self.checked(self.write_hand(), False, calls=0)
        self.base["card_semantics"] = {"table_path": str(self.dir / "never-read"),
                                       "table_sha256": self.semantics["table_sha256"]}
        self.checked(self.write_hand(), True)
        for key, value in (("binding", "f" * 64), ("table_sha256", "d" * 64), ("parameters", 15)):
            with self.subTest(key=key), patch.dict(self.semantics, {key: value}):
                self.checked(self.write_hand(), False, calls=1)
        for key, value in (("binding", None), ("p_step", False), ("second_moments", [1, *zeros[1:]]),
                           ("weight", zeros[:-1]), ("schema", "wrong")):
            with self.subTest(key=key), patch.dict(section, {key: value}):
                self.sync_genesis()
                self.checked(self.write_hand(), False, calls=0)
        del self.genesis["card_semantics"]
        self.sync_genesis()
        self.checked(self.write_hand(), False, calls=0)

    def continue_through(self, stop, prior_total):
        self.write_hand()
        pins = self.pins
        span = pins["config_segments"][-1]
        start, end = span["update_start"], span["update_end"]
        index = end - start - 1
        digest = self.typed(self.configs[-1])
        checkpoint = self.pin(self.dir / f"checkpoint{end}", {"synthetic": end})
        record = {"schema": rp.HAND_ITERATION, **rp.HAND_PROFILE, "run_config_sha256": digest, "iteration": index,
                  "engine": {"git_commit": self.runtime["engine_commit"],
                             "tracked_tree_sha256": self.runtime["tracked_tree_sha256"]},
                  "output_identity": {"schema": "mtg-kernel-expanded-deck-inference/v2", "adam_step": end,
                                      "checkpoint_sha256": checkpoint["sha256"],
                                      "source_import": self.genesis["source_import"],
                                      **self.active, "state_sha256": "6" * 64,
                                      "model": {**self.import_features, "schema": "mtg-kernel-actual-play-model/v1",
                                                "card_db_hash": self.runtime["card_db_hash"],
                                                "weights_sha256": "1" * 64, "model_parameter_sha256": "2" * 64,
                                                "embedding_table_sha256": "3" * 64}},
                  "encoder_refusal_voids": {"config": self.base["encoder_refusal_voids"],
                                            "context": {"run_config_sha256": digest, "iteration": end - 1,
                                                        "prior_voided_slots": prior_total,
                                                        "prior_scheduled_slots": 16 * (end - 1)}},
                  "encoder_refusal_void_summary": {"scheduled_slots": 16, "voided_slots": [3], "non_natural_slots": [3],
                      "retry_affected_union_slots": [3],
                      "cumulative": {"prior_scheduled_slots": 16 * (end - 1), "scheduled_slots": 16 * end,
                                     "prior_voided_slots": prior_total, "voided_slots": prior_total + 1}}}
        path = Path(span["output_directory"]) / "iterations" / f"{index:06}" / "complete.json"
        pins["previous_update_receipts"][str(end)] = self.pin(path, record)
        pins["segment"]["update_end"] = stop
        pins["config_segments"].append({"update_start": end, "update_end": stop, "checkpoint": checkpoint,
                                       "output_directory": str(self.dir / f"run{end}")})
        return path, record

    def test_fresh_v4_source_and_effective_v9_features_stay_distinct(self):
        origin = self.genesis["source_import"]
        for key in (*self.import_features, *self.import_source):
            with self.subTest(field=key), patch.dict(origin, {key: {**self.features, **self.active}[key]}):
                self.sync_genesis()
                self.checked(self.write_hand(), False, calls=0)
        self.sync_genesis()
        path, record = self.continue_through(4, 0)
        self.checked(self.write_hand(), True)
        output = record["output_identity"]
        for obj, key, value in (
            *((output["model"], k, v) for k, v in self.features.items()),
            *((output, k, v) for k, v in self.import_source.items()),
            (output, "feature_schema_version", "actor-relative-v7-python-1"),
            (output, "feature_registry_version", "rust-observation-v7-action-v5-registry-1"),
            (output, "state_sha256", "0" * 64),
            (output["model"], "weights_sha256", None),
            (output["model"], "model_parameter_sha256", "missing"),
            (output["model"], "embedding_table_sha256", "0" * 64),
        ):
            with self.subTest(field=key), patch.dict(obj, {key: value}):
                self.pins["previous_update_receipts"]["2"] = self.pin(path, record)
                self.checked(self.write_hand(), False, calls=2)

    def test_unequal_segments_bind_the_previous_config_and_global_step(self):
        self.continue_through(5, 0)
        path, record = self.continue_through(6, 1)
        self.checked(self.write_hand(), True)
        self.assertEqual([len(rp.read_cube_json(p.read_bytes())["iterations"]) for p in self.configs], [2, 3, 1])
        command = record["encoder_refusal_voids"]
        summary = record["encoder_refusal_void_summary"]
        for obj, key, value in (
            (record, "schema", "mtg-kernel-native-expanded-iteration/v1"), (record, rp.HAND, 1),
            (record, "iteration", 4), (record["engine"], "git_commit", "f" * 40),
            (record, "run_config_sha256", self.typed(self.configs[0])),
            (record, "run_config_sha256", sha(self.configs[1].read_bytes())),
            (record["output_identity"], "adam_step", 3),
            (record["output_identity"], "checkpoint_sha256", "5" * 64),
            (record["output_identity"]["model"], "card_db_hash", "f" * 16),
            (command["context"], "iteration", 2), (command["context"], "run_config_sha256", "3" * 64),
            (command["context"], "prior_scheduled_slots", 48),
            (summary, "voided_slots", [True]), (summary, "non_natural_slots", [3, 3]),
            (summary, "retry_affected_union_slots", []), (summary["cumulative"], "voided_slots", 0),
        ):
            with self.subTest(key=key), patch.dict(obj, {key: value}):
                self.pins["previous_update_receipts"]["5"] = self.pin(path, record)
                self.checked(self.write_hand(), False, calls=3)
        self.pins["previous_update_receipts"]["5"] = self.pin(path, record)
        args = self.write_hand()
        path.write_bytes(path.read_bytes() + b" ")
        self.checked(args, False, calls=3)


if __name__ == "__main__":
    unittest.main()
