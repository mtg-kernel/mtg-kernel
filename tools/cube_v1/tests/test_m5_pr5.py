"""M5 PR5 part A fixtures-only tests: the PR4 round B5 carry-over (receipt keys refused as SetError), D14's
A6.18 precedence (PR5 rulings, 2026-12-09 Q10), and the pilot-path rollups (D11.7 item 3)."""

from __future__ import annotations

from fractions import Fraction
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
TESTS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(CUBE_V1_DIR))
sys.path.insert(0, str(TESTS_DIR))

import cube_synth as synth  # noqa: E402
import pilot_path  # noqa: E402
import pod_record  # noqa: E402
import read_plans  # noqa: E402
import read_sets  # noqa: E402
import readers  # noqa: E402
from test_readers import DECL, DECL_SHA  # noqa: E402

F = Fraction
P1_INFO = {"kind": "checkpoint", "pin": "c" * 64, "decoding": "sample-temp1-wide-v1"}
GATE_INFO = {"kind": "checkpoint", "pin": "9" * 64, "decoding": "sample-temp1-wide-v1"}


def canonical(doc: dict) -> bytes:
    """A record's canonical bytes (the Rust to_canonical_pretty_json)."""
    return (json.dumps(doc, indent=2) + "\n").encode("utf-8")


def sidecar(**edits: object) -> dict:
    side = {"schema": "mtg-kernel-cube-pilot-path/v1", "namespace": "dose-m5", "run": "v1", "segment": None,
            "update": None, "pilot": P1_INFO, "sample_denom": 16, "total_games": 4, "sampled_games": 1,
            "sampled_attempts": 1, "sampled_decisions": 5, "sampled_refused_decisions": 1,
            "offered_decisions_null": 1, "offered_actions_null": 2, "chosen_null": 1,
            "offered_decisions_by_card": {"12": 3, "7": 1}, "offered_actions_by_card": {"12": 9, "7": 2},
            "chosen_by_card": {"12": 3, "7": 1}}
    side.update(edits)
    return side


class ReceiptKeysAreSetErrorsTest(unittest.TestCase):
    """PR4 round B5 advisory (RULINGS-r3.md:531): _plan_receipt_strict and the other receipt-level readers refuse
    malformed keys as SetError, as _load_prep_receipt does, never as pod_record's RecordError."""

    GOOD = {"execution": 0, "plan_set_sha256": "a" * 64, "binary": "b" * 64, "ended": "complete",
            "records": [{"pod_index": 0, "sha256": "c" * 64, "status": "complete"}]}

    def test_the_strict_receipt_refuses_bad_keys_as_set_errors(self):
        self.assertEqual(read_sets._plan_receipt_strict(json.dumps(self.GOOD).encode(), "r")["execution"], 0)
        bad_record = dict(self.GOOD, records=[{"pod_index": 0, "sha256": "c" * 64}])
        for raw in (b"[]", b"{}", json.dumps({"execution": 0}).encode(), json.dumps(bad_record).encode(),
                    json.dumps(dict(self.GOOD, extra=1)).encode()):
            with self.subTest(raw=raw):
                with self.assertRaises(read_sets.SetError):
                    read_sets._plan_receipt_strict(raw, "r")

    def test_tripwire_and_interruption_records_refuse_bad_keys_as_set_errors(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "tripwire.json"
            path.write_bytes(canonical({"schema": read_sets.READ_TRIPWIRE_SCHEMA}))
            with self.assertRaises(read_sets.SetError):
                read_sets._read_tripwire_record(path, "tripwire.json")
            with self.assertRaises(read_sets.SetError):
                read_sets._read_interruption_record(path, "interruption.json")


class SizingPrecedenceTest(unittest.TestCase):
    """D14 under signed A6.18 (PR5 rulings Q10): no count, with its reason, for an incomplete plan, a technical
    stop or fewer than two defined units; the cap for zero spread or some undefined units with at least two
    defined; otherwise the clamped exact rational. A non-rational unit statistic is a probe error."""

    SIZING = DECL["reads"]["c"]["sizing"]

    def size(self, values, completed=True):
        return readers.size_from_probe(values, self.SIZING, completed=completed)

    def test_the_tiers(self):
        incomplete = self.size([F(1, 10), F(-1, 10), F(3, 10)], completed=False)
        self.assertEqual((incomplete["n"], incomplete["flag"]), (None, readers.SIZING_VOID_INCOMPLETE))
        for values in ([], [None, None], [F(1, 5), None, None]):
            out = self.size(values)
            self.assertEqual((out["n"], out["flag"]), (None, readers.SIZING_VOID_FEW_UNITS))
        self.assertEqual((self.size([F(1, 5)] * 3)["n"], self.size([F(1, 5)] * 3)["flag"]),
                         (512, "zero spread: the cap"))
        some = self.size([F(1, 10), None, F(-1, 10)])
        self.assertEqual((some["n"], some["flag"]), (512, "some units undefined: the cap"))
        self.assertEqual(self.size([F(1, 10), F(-1, 10)])["n"], 392)
        with self.assertRaisesRegex(readers.ReadError, "probe error"):
            self.size([0.1, -0.1, 0.3])
        with self.assertRaisesRegex(readers.ReadError, "probe error"):
            self.size([F(1, 10), float("nan"), F(3, 10)])

    def _size_c(self, root: Path, outcome, *, stopped_last: bool = False, ended: str = "complete"):
        _, outs = synth.write_prep_set(root, "size_c", "size_c", "fx-size_c-edge-sizing-d0-prep-0-3", range(0, 3),
                                       DECL_SHA)
        plans = [synth.plan("size_c", u, prep=outs[u]) for u in range(3)]
        records = {}
        for p in plans:
            if stopped_last and p["pod_index"] == plans[-1]["pod_index"]:
                records[p["pod_index"]] = synth.record(p, outcome, games=2, status="stopped")
            else:
                records[p["pod_index"]] = synth.record(p, outcome)
        set_dir = synth.write_plan_set(root, "size_c", "fx-size_c-edge-sizing-d0-fixed", plans, DECL_SHA,
                                       executions=[{"records": records, "ended": ended}], units=[0, 3],
                                       prep_set="test/v1/fx-size_c-edge-sizing-d0-prep-0-3/exec-0")
        opened = read_sets.open_plan_set(set_dir, DECL_SHA, pool=synth.POOL, constants=synth.CONST)
        return readers.run_read(DECL, DECL_SHA, "size_c", 1, [opened])

    def test_a_void_probe_records_its_reason_and_no_count(self):
        """Witness: main's report of a void probe carries no count at all, so Gate 7 has no reason to read."""
        def outcome(p, g, pos):
            return "win" if g["game"] % 2 == 0 else "draw"
        with tempfile.TemporaryDirectory() as tmp:
            report = self._size_c(Path(tmp), outcome, stopped_last=True, ended="interrupted")
        self.assertEqual(report["verdict"], "void")
        # PR5 round 3 (item 4): the void's own reason, and no count.
        self.assertIsNone(report["count"]["n"])
        self.assertTrue(report["count"]["flag"].startswith("void probe (execution 0 was interrupted"))

    def test_a_completed_probe_whose_games_all_halted_supplies_no_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = self._size_c(Path(tmp), lambda p, g, pos: "halt")
        self.assertEqual((report["count"]["n"], report["count"]["flag"]), (None, readers.SIZING_VOID_FEW_UNITS))
        self.assertEqual(report["verdict"], "void")
        self.assertIn(readers.SIZING_VOID_FEW_UNITS, report["void"])

    def test_a_completed_probe_with_a_defined_spread_is_sized(self):
        def outcome(p, g, pos):
            return "win" if (g["game"] % 2 == 0 and synth.unit_draw("sz", p["unit"], g["game"]) < 0.6) else "draw"
        with tempfile.TemporaryDirectory() as tmp:
            report = self._size_c(Path(tmp), outcome)
        self.assertEqual(report["verdict"], None)
        self.assertIsNotNone(report["count"]["n"])
        self.assertEqual(report["count"]["units_defined"], 3)


def size_a_plans(picker: dict | None = None) -> list[dict]:
    """A size_a probe of DECL's 3 pairs (two mirrored pods a pair), every learning chair on `picker` (synth's
    plans give them the uniform picker of the fixture chairs)."""
    plans = []
    for u in range(3):
        for m in (0, 1):
            p = synth.plan("size_a", u, mirror=m)
            if picker is not None:
                p = read_plans.build_plan("size_a", p["namespace"], u, pins=p["pins"], pilot=p["pilot"],
                                          picker=picker, builders={"candidate": dict(synth.UNIFORM)}, mirror=m,
                                          run=p["run"])
            plans.append(p)
    return plans


class InvalidProbeTest(unittest.TestCase):
    """PR5 rulings Q10-a: a probe whose every unit is identical by construction in a required contrast supplies no
    count. It is refused at admission (no game is spent on it) and voided by the reader with its reason."""

    LEARNED = {"kind": "learned", "pin": "4" * 64}

    def outcome(self, p, g, pos):
        return "win" if synth.unit_draw("sa", p["unit"], g["game"], pos) < 0.55 else "loss"

    def write(self, root: Path, plans: list[dict]) -> Path:
        records = {p["pod_index"]: synth.record(p, self.outcome) for p in plans}
        return synth.write_plan_set(root, "size_a", "fx-size_a-edge-sizing-d0-fixed", plans, DECL_SHA,
                                    executions=[{"records": records}], units=[0, 3])

    def test_admission_refuses_a_probe_whose_learned_chairs_play_the_uniform_picker(self):
        """Witness: main's writer publishes it."""
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(read_plans.PlanError, "identical by construction"):
                self.write(Path(tmp), size_a_plans())

    def test_the_reader_voids_an_invalid_probe_with_its_reason(self):
        """Witness: main sizes a probe that main's writer published although it is invalid."""
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.object(read_plans, "invalid_probe", return_value=False):
                set_dir = self.write(Path(tmp), size_a_plans())
            report = readers.run_read(DECL, DECL_SHA, "size_a", 1, [read_sets.open_plan_set(set_dir, DECL_SHA)])
        self.assertEqual((report["count"]["n"], report["count"]["flag"]), (None, read_plans.INVALID_PROBE_REASON))
        self.assertEqual((report["verdict"], report["void"]), ("void", read_plans.INVALID_PROBE_REASON))

    def test_a_learned_picker_makes_a_valid_probe(self):
        with tempfile.TemporaryDirectory() as tmp:
            set_dir = self.write(Path(tmp), size_a_plans(self.LEARNED))
            report = readers.run_read(DECL, DECL_SHA, "size_a", 1, [read_sets.open_plan_set(set_dir, DECL_SHA)])
        self.assertNotEqual(report["count"]["flag"], read_plans.INVALID_PROBE_REASON)
        self.assertIsNotNone(report["count"]["n"])

    def test_size_c_identity_is_the_deck_bytes_in_engine_order(self):
        def doc(x: list[int], y: list[int]) -> dict:
            return {"decks": [{"deck": 0, "cards": x}, {"deck": 1, "cards": y}],
                    "paired_builds": [{"deck_x": 0, "deck_y": 1}], "chairs": []}
        self.assertTrue(read_plans.invalid_probe("size_c", [doc([1, 2, 3], [1, 2, 3])] * 3))
        # The same multiset in another order shuffles differently: not identical.
        self.assertFalse(read_plans.invalid_probe("size_c", [doc([1, 2, 3], [3, 2, 1])] * 3))
        # Every unit must be identical; one differing unit keeps the probe valid.
        self.assertFalse(read_plans.invalid_probe("size_c", [doc([1, 2, 3], [1, 2, 3])] * 2 + [doc([1], [2])]))
        # size_b has no two-arm contrast.
        self.assertFalse(read_plans.invalid_probe("size_b", [doc([1, 2, 3], [1, 2, 3])] * 3))
        self.assertFalse(read_plans.invalid_probe("size_c", []))


class RollupTest(unittest.TestCase):
    """D11.7 item 3: sidecars summed in u64 under one pilot and denominator, with the mandatory disclosure."""

    def test_sums_and_disclosure(self):
        out = pilot_path.rollup([("a", sidecar()), ("b", sidecar(total_games=2, offered_decisions_by_card={"3": 1},
                                                                  offered_actions_by_card={"3": 1},
                                                                  chosen_by_card={"3": 4}, chosen_null=1))],
                                {"kind": "test"})
        self.assertEqual((out["sources"], out["total_games"], out["sampled_decisions"]), (2, 6, 10))
        self.assertEqual(out["chosen_by_card"], {"12": 3, "3": 4, "7": 1})
        self.assertEqual(list(out["chosen_by_card"]), sorted(out["chosen_by_card"]))
        self.assertEqual(out["disclosure"], pilot_path.DISCLOSURE)
        self.assertIn("unestablished", out["disclosure"])

    def test_refusals(self):
        with self.assertRaisesRegex(pilot_path.RollupError, "pilot"):
            pilot_path.rollup([("a", sidecar()), ("b", sidecar(pilot=GATE_INFO))], {"kind": "test"})
        # PR5 round 2 (finding 7): each sidecar's own denominator is D11.7's 16.
        with self.assertRaisesRegex(pilot_path.RollupError, "denominator is 8"):
            pilot_path.rollup([("a", sidecar()), ("b", sidecar(sample_denom=8))], {"kind": "test"})
        with self.assertRaisesRegex(pilot_path.RollupError, "at least one"):
            pilot_path.rollup([], {"kind": "test"})
        big = (1 << 64) - 1
        with self.assertRaisesRegex(pilot_path.RollupError, "overflows u64"):
            pilot_path.rollup([("a", sidecar(total_games=big)), ("b", sidecar())], {"kind": "test"})
        with self.assertRaisesRegex(pilot_path.RollupError, "not conserved"):
            pilot_path.rollup([("a", sidecar(sampled_decisions=4))], {"kind": "test"})


class ExecutionRollupTest(unittest.TestCase):
    """A read set's rollup reads each receipt pod's sidecar strictly and typed; a stopped pod's prefix counts."""

    def test_pods_are_summed_and_a_bad_sidecar_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            exec_dir = Path(tmp) / "exec-0"
            (exec_dir / "pilot_path").mkdir(parents=True)
            (exec_dir / "pilot_path" / "pod-000000.json").write_bytes(canonical(sidecar()))
            prefix = sidecar(total_games=0, sampled_games=0, sampled_attempts=0, sampled_decisions=0,
                             sampled_refused_decisions=0, offered_decisions_null=0, offered_actions_null=0,
                             chosen_null=0, offered_decisions_by_card={}, offered_actions_by_card={},
                             chosen_by_card={})
            (exec_dir / "pilot_path" / "pod-000001.json").write_bytes(canonical(prefix))
            out = pilot_path.execution_rollup(exec_dir, [0, 1], {"kind": "read_set"})
            self.assertEqual((out["sources"], out["total_games"]), (2, 4))
            (exec_dir / "pilot_path" / "pod-000001.json").write_bytes(canonical(sidecar(total_games=-1)))
            with self.assertRaises(pilot_path.RollupError):
                pilot_path.execution_rollup(exec_dir, [0, 1], {"kind": "read_set"})
            (exec_dir / "pilot_path" / "pod-000001.json").write_bytes(
                b'{"schema": 1, "schema": 2}')
            with self.assertRaises(pilot_path.RollupError):
                pilot_path.execution_rollup(exec_dir, [0, 1], {"kind": "read_set"})
            (exec_dir / "pilot_path" / "pod-000001.json").unlink()
            with self.assertRaises(read_sets.SetError):
                pilot_path.execution_rollup(exec_dir, [0, 1], {"kind": "read_set"})

    def test_m5_read_reports_carry_the_rollup_and_disclosure(self):
        opened = [{"manifest": {"namespace": "dose-m5"}, "execution": 0, "set_dir": Path("x")},
                  {"manifest": {"namespace": "test"}, "execution": 0, "set_dir": Path("y")}]
        report: dict = {}
        with mock.patch.object(pilot_path, "read_set_rollup", return_value={"total_games": 7}) as called:
            readers._add_m5_pilot_path(report, opened)
        called.assert_called_once()
        self.assertEqual(report["pilot_path"], [{"total_games": 7}])
        self.assertEqual(report["pilot_path_disclosure"], pilot_path.DISCLOSURE)
        report = {}
        readers._add_m5_pilot_path(report, opened[1:])
        self.assertNotIn("pilot_path", report)


def write_update(run_dir: Path, run: str, update: int, segment: str, pilot: dict = P1_INFO, *,
                 commit_side: bool = True, side_edits: dict | None = None) -> Path:
    folder = run_dir / "updates" / f"update-{update:04d}"
    folder.mkdir(parents=True)
    side = sidecar(namespace="m5-train", run=run, segment=segment, update=update, pilot=pilot,
                   **(side_edits or {}))
    raw = canonical(side)
    (folder / "pilot_path.json").write_bytes(raw)
    files = {"checkpoint.json": "0" * 64, "pods.json": "1" * 64, "update.json": "2" * 64}
    if commit_side:
        files["pilot_path.json"] = hashlib.sha256(raw).hexdigest()
    (folder / "commit.json").write_bytes(json.dumps({"batch_index": update, "files": files}).encode())
    return folder


class TrainingRollupTest(unittest.TestCase):
    """Committed training sidecars: each checked against its commit and its run, summed by run and by D11.7's
    pilot segments (P1 across B1 and K1, gate across K2)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_segments(self):
        for run, segment, pilot, n in (("b1", "builder_only", P1_INFO, 2), ("k1", "pick_phase", P1_INFO, 3),
                                       ("k2", "pick_phase", GATE_INFO, 1)):
            for u in range(n):
                write_update(self.root / run, run, u, segment, pilot)
        out = pilot_path.pilot_segment_rollups({run: self.root / run for run in ("b1", "k1", "k2")})
        self.assertEqual((out["p1"]["sources"], out["p1"]["scope"]["runs"]), (5, ["b1", "k1"]))
        self.assertEqual((out["gate"]["sources"], out["gate"]["pilot"]), (1, GATE_INFO))
        self.assertEqual(out["p1"]["total_games"], 20)
        only_b = pilot_path.pilot_segment_rollups({"b1": self.root / "b1"})
        self.assertEqual(list(only_b), ["p1"])
        # A K1 of the same lineage that played another pilot than B1 is no P1 segment (PR5 round 5, advisory 3:
        # the specific pilot diagnostic, never the lineage refusal).
        write_update(self.root / "other" / "k1", "k1", 0, "pick_phase", GATE_INFO)
        with self.assertRaisesRegex(pilot_path.RollupError, "its pilot or sample denominator differs from the rollup's"):
            pilot_path.pilot_segment_rollups({"b1": self.root / "b1", "k1": self.root / "other" / "k1"})

    def test_commit_and_listing_refusals(self):
        write_update(self.root / "b1", "b1", 0, "builder_only")
        write_update(self.root / "b1", "b1", 2, "builder_only")
        with self.assertRaisesRegex(pilot_path.RollupError, "lacks update-0001"):
            pilot_path.training_run_rollup(self.root / "b1", "b1")
        write_update(self.root / "b2", "b2", 0, "builder_only", commit_side=False)
        with self.assertRaisesRegex(pilot_path.RollupError, "commits no pilot_path"):
            pilot_path.training_run_rollup(self.root / "b2", "b2")
        folder = write_update(self.root / "b3", "b3", 0, "builder_only")
        (folder / "pilot_path.json").write_bytes(canonical(sidecar(namespace="m5-train", run="b3",
                                                                   segment="builder_only", update=0,
                                                                   total_games=5)))
        with self.assertRaisesRegex(pilot_path.RollupError, "differs from its commit"):
            pilot_path.training_run_rollup(self.root / "b3", "b3")
        write_update(self.root / "b4", "b4", 0, "pick_phase")
        with self.assertRaisesRegex(pilot_path.RollupError, "does not belong"):
            pilot_path.training_run_rollup(self.root / "b4", "b4")
        write_update(self.root / "b5", "b5", 0, "builder_only")
        (self.root / "b5" / "updates" / "pending").mkdir()
        with self.assertRaisesRegex(pilot_path.RollupError, "names no committed update"):
            pilot_path.training_run_rollup(self.root / "b5", "b5")
        with self.assertRaisesRegex(pilot_path.RollupError, "not an M5 training run"):
            pilot_path.training_run_rollup(self.root / "b5", "k2r1")
        # PR5 round 3: a requested run without its run directory is refused as such.
        with self.assertRaisesRegex(pilot_path.RollupError, "b6 has no run directory"):
            pilot_path.training_run_rollup(self.root / "b5" / "missing", "b6")

    def test_dose_segments_follow_the_mark_phase(self):
        rollups = {"dose-0": pilot_path.rollup([("a", sidecar())], {"kind": "read_set", "run": "v1"}),
                   "dose-11": pilot_path.rollup([("b", sidecar(pilot=GATE_INFO))], {"kind": "read_set", "run": "v1"})}
        out = pilot_path.dose_segment_rollups(rollups, {"dose-0": {"phase": "b1"}, "dose-11": {"phase": "k2"}})
        self.assertEqual((out["p1"]["scope"]["sets"], out["gate"]["scope"]["sets"]), (["dose-0"], ["dose-11"]))
        self.assertEqual(out["gate"]["pilot"], GATE_INFO)


if __name__ == "__main__":
    unittest.main()
