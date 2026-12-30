"""M5 PR5 round 3 (Astra on ba9e803a6, blocker 4 and the rollup objection; the lead's round 3 items 4 and the
rollup disposition), fixtures only: a void D14 probe supplies no count but keeps what its recorded
observations show, and a requested training run has its run directory. Gate 3 for gate reads (item 3) is in
the shared conformance cases K13 and K14."""

from __future__ import annotations

from fractions import Fraction
from pathlib import Path
import sys
import tempfile
import unittest

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
TESTS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(CUBE_V1_DIR))
sys.path.insert(0, str(TESTS_DIR))

import cube_synth as synth  # noqa: E402
import pilot_path  # noqa: E402
import read_sets  # noqa: E402
import readers  # noqa: E402
import test_m5_pr4 as pr4  # noqa: E402
import test_m5_pr5  # noqa: E402
from test_m5_pr5 import write_update  # noqa: E402
from test_readers import DECL, DECL_SHA  # noqa: E402


def outcome(p, g, pos):
    """Stated builds draw; candidate builds lose, win and draw on units 0, 1 and 2: unit differences -1/2, 1/2
    and 0, an exact sample variance of 1/4 over the three units."""
    if p["decks"][g["decks"][pos]]["builder"]["kind"] == "stated":
        return "draw"
    return ["loss", "win", "draw"][p["unit"]]


class VoidProbeEvidenceTest(unittest.TestCase):
    """Item 4: every void suppresses n, n_raw and power under drop, lower and upper, and reports the planned,
    complete and defined units and the available spread, from recorded observations only."""

    def check_void(self, report, complete: int, s_squared: Fraction | None):
        self.assertEqual(report["verdict"], "void")
        for sc in readers.SCORINGS:
            row = report["sizing"][sc]
            self.assertEqual((row["n"], row["n_raw"]), (None, None), sc)
            self.assertNotIn("disclosure", row, sc)
            self.assertEqual((row["units_planned"], row["units_complete"], row["units_unavailable"]),
                             (3, complete, 3 - complete), sc)
            self.assertTrue(row["flag"].startswith("void probe ("), sc)
            if s_squared is None:
                self.assertNotIn("s_squared", row, sc)
                self.assertEqual(row["spread"], readers.SIZING_NO_SPREAD, sc)
            else:
                self.assertEqual(Fraction(row["s_squared"]["exact"]), s_squared, sc)
        self.assertIs(report["count"], report["sizing"]["drop"])

    def test_a_partial_final_pod_leaves_its_unit_unavailable(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = test_m5_pr5.SizingPrecedenceTest._size_c(test_m5_pr5.SizingPrecedenceTest(), Path(tmp), outcome, stopped_last=True,
                                                  ended="interrupted")
        self.assertEqual(report["games"]["played"], 130)
        # Units 0 and 1 are complete (-1/2 and 1/2): sample variance 1/2; unit 2 is never filled.
        self.assertEqual(report["count"]["units_defined"], 2)
        self.check_void(report, complete=2, s_squared=Fraction(1, 2))

    def test_an_interrupted_execution_with_every_game_recorded_keeps_its_spread(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = test_m5_pr5.SizingPrecedenceTest._size_c(test_m5_pr5.SizingPrecedenceTest(), Path(tmp), outcome, ended="interrupted")
        self.assertEqual(report["games"]["played"], 192)
        self.check_void(report, complete=3, s_squared=Fraction(1, 4))
        self.assertIn("diagnostics", report)

    def test_a_tripwire_after_the_final_game_keeps_the_spread(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _, outs = synth.write_prep_set(root, "size_c", "size_c", "fx-size_c-edge-sizing-d0-prep-0-3", range(3),
                                           DECL_SHA)
            plans = [synth.plan("size_c", u, prep=outs[u]) for u in range(3)]
            rows = {p["pod_index"]: synth.record(p, outcome) for p in plans}
            folder = synth.write_plan_set(root, "size_c", "fx-size_c-edge-sizing-d0-fixed", plans, DECL_SHA,
                                          executions=[{"records": rows, "ended": "interrupted"}], units=[0, 3],
                                          prep_set="test/v1/fx-size_c-edge-sizing-d0-prep-0-3/exec-0")
            man = read_sets.load_manifest(folder)
            trip = {"schema": read_sets.READ_TRIPWIRE_SCHEMA, **{k: man[k] for k in ("namespace", "run", "set")},
                    "execution": 0, "planned_games": 192, "observed_games": 192, "game": 191, "pod_index": 2,
                    "pod_game": 63, "firing": pr4.TYPED_FIRING}
            (folder / "exec-0" / "tripwire.json").write_bytes(pr4_canonical(trip))
            opened = read_sets.open_plan_set(folder, DECL_SHA, pool=synth.POOL, constants=synth.CONST)
            report = readers.run_read(DECL, DECL_SHA, "size_c", 1, [opened])
        self.assertIn("A2.5 firing", report["void"])
        self.check_void(report, complete=3, s_squared=Fraction(1, 4))

    def test_zero_spread_and_fewer_than_two_units_in_a_void(self):
        def flat(p, g, pos):
            return "draw"
        with tempfile.TemporaryDirectory() as tmp:
            report = test_m5_pr5.SizingPrecedenceTest._size_c(test_m5_pr5.SizingPrecedenceTest(), Path(tmp), flat, ended="interrupted")
        self.check_void(report, complete=3, s_squared=Fraction(0))
        with tempfile.TemporaryDirectory() as tmp:
            # Only unit 0 complete (its pod recorded), units 1 and 2 never played.
            root = Path(tmp)
            _, outs = synth.write_prep_set(root, "size_c", "size_c", "fx-size_c-edge-sizing-d0-prep-0-3", range(3),
                                           DECL_SHA)
            plans = [synth.plan("size_c", u, prep=outs[u]) for u in range(3)]
            rows = {plans[0]["pod_index"]: synth.record(plans[0], outcome),
                    plans[1]["pod_index"]: synth.record(plans[1], outcome, games=2, status="stopped")}
            folder = synth.write_plan_set(root, "size_c", "fx-size_c-edge-sizing-d0-fixed", plans, DECL_SHA,
                                          executions=[{"records": rows, "ended": "interrupted"}], units=[0, 3],
                                          prep_set="test/v1/fx-size_c-edge-sizing-d0-prep-0-3/exec-0")
            opened = read_sets.open_plan_set(folder, DECL_SHA, pool=synth.POOL, constants=synth.CONST)
            report = readers.run_read(DECL, DECL_SHA, "size_c", 1, [opened])
        self.check_void(report, complete=1, s_squared=None)

    def test_an_incomplete_probe_keeps_its_spread_in_size_from_probe(self):
        sizing = DECL["reads"]["c"]["sizing"]
        out = readers.size_from_probe([Fraction(1, 10), Fraction(-1, 10), Fraction(3, 10)], sizing, completed=False)
        self.assertEqual((out["n"], out["n_raw"], out["flag"]), (None, None, readers.SIZING_VOID_INCOMPLETE))
        self.assertEqual(Fraction(out["s_squared"]["exact"]), Fraction(1, 25))


def pr4_canonical(doc: dict) -> bytes:
    import json
    return (json.dumps(doc, indent=2) + "\n").encode("utf-8")


class RequestedRunTest(unittest.TestCase):
    """The rollup disposition: an explicitly requested run has its run directory; an existing run with no
    committed update keeps contributing nothing."""

    def test_a_missing_run_is_refused_and_an_empty_one_kept(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write_update(root / "b1", "b1", 0, "builder_only")
            with self.assertRaisesRegex(pilot_path.RollupError, "k1 has no run directory"):
                pilot_path.pilot_segment_rollups({"b1": root / "b1", "k1": root / "k1"})
            (root / "k1" / "updates").mkdir(parents=True)
            out = pilot_path.pilot_segment_rollups({"b1": root / "b1", "k1": root / "k1"})
            self.assertEqual(out["p1"]["sources"], 1)
            (root / "k2").write_bytes(b"")
            with self.assertRaisesRegex(pilot_path.RollupError, "k2 has no run directory"):
                pilot_path.training_run_rollup(root / "k2", "k2")


if __name__ == "__main__":
    unittest.main()
