"""M5 PR5 round 4 (Astra on ee5224403, findings 5 and 6 and the relative-path advisory; RULINGS-PR5.md round 4),
fixtures only: a D14 probe reads one declared attempt before any void or count is computed; an (a) unit's
contrasts are available separately; and the manifest command publishes the same set through a short relative
--set-dir as through its absolute form. The fixtures follow the lead's reproduction
(pr5a-r4-lead-witness-ee5224403.py): three size_a pairs, with candidate edges -1, 0 and 1."""

from __future__ import annotations

import contextlib
import json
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
import read_plans  # noqa: E402
import read_sets  # noqa: E402
import readers  # noqa: E402
import test_m5_pr5  # noqa: E402
from test_readers import DECL, DECL_SHA  # noqa: E402


def result(plan, game, pos):
    """Stated games draw; candidate games lose, draw and win on units 0, 1 and 2 (mod 3)."""
    if game["game"] % 2:
        return "draw"
    return ["loss", "draw", "win"][plan["unit"] % 3]


def create(root: Path, family: str, start: int, last: int, previous: str | None = None
           ) -> tuple[Path, dict]:
    """Three (a) pairs from `start`; the second mirror of the final pair recorded through `last` of its 32 games
    (stopped there) when `last` < 32. The first attempt is interrupted; a restart (naming `previous`) completes."""
    plans = []
    for unit in range(start, start + 3):
        for mirror in (0, 1):
            x = synth.plan(family, unit, mirror=mirror)
            plans.append(read_plans.build_plan(
                family, x["namespace"], unit, pins=x["pins"], pilot=x["pilot"],
                picker=test_m5_pr5.InvalidProbeTest.LEARNED, builders={"candidate": dict(synth.UNIFORM)},
                mirror=mirror, run=x["run"]))
    rows = {}
    for p in plans:
        partial = p is plans[-1] and last < 32
        rows[p["pod_index"]] = synth.record(p, result, **({"games": last, "status": "stopped"} if partial else {}))
    name = f"fx-{family}-edge-sizing-d0-fixed" if previous is None else previous + "-restart-1"
    folder = synth.write_plan_set(
        root, family, name, plans, DECL_SHA, units=[start, start + 3], replaces=previous,
        executions=[{"records": rows, "ended": "interrupted" if previous is None else "complete"}])
    return folder, read_sets.open_plan_set(folder, DECL_SHA)


class OneDeclaredAttemptTest(unittest.TestCase):
    """Finding 5: one set of the declared units, checked before any void is computed."""

    def test_an_attempt_and_its_restart_are_never_pooled(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _, first = create(root, "size_a", 0, 31)
            _, restart = create(root, "size_a", 3, 32, first["manifest"]["set"])
            read_sets.check_restart(first["manifest"], restart["manifest"])
            # Each attempt alone is read: the interrupted one is void, the restart at its new origin is not.
            self.assertEqual(readers.run_read(DECL, DECL_SHA, "size_a", 1, [first])["verdict"], "void")
            alone = readers.run_read(DECL, DECL_SHA, "size_a", 1, [restart])
            self.assertIsNone(alone["verdict"])
            self.assertEqual(alone["units"], {"kind": "pair", "first": 3, "end": 6})
            for what, sets in [("attempt and restart", [first, restart]), ("restart and attempt", [restart, first]),
                               ("duplicate", [first, first]), ("empty", [])]:
                with self.assertRaisesRegex(readers.ReadError, "one declared attempt in one set", msg=what):
                    readers.run_read(DECL, DECL_SHA, "size_a", 1, sets)

    def test_a_probe_of_another_size_is_refused_before_its_void(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            plans = []
            for unit in range(2):
                for mirror in (0, 1):
                    x = synth.plan("size_a", unit, mirror=mirror)
                    plans.append(read_plans.build_plan(
                        "size_a", x["namespace"], unit, pins=x["pins"], pilot=x["pilot"],
                        picker=test_m5_pr5.InvalidProbeTest.LEARNED, builders={"candidate": dict(synth.UNIFORM)},
                        mirror=mirror, run=x["run"]))
            rows = {p["pod_index"]: synth.record(p, result) for p in plans[:-1]}
            folder = synth.write_plan_set(root, "size_a", "fx-size_a-edge-sizing-d0-fixed", plans, DECL_SHA,
                                          units=[0, 2], executions=[{"records": rows, "ended": "interrupted"}])
            opened = read_sets.open_plan_set(folder, DECL_SHA)
            self.assertTrue(opened["void"])
            with self.assertRaisesRegex(readers.ReadError, "the probe has 3 units in one set"):
                readers.run_read(DECL, DECL_SHA, "size_a", 1, [opened])

    def test_the_other_probes_read_one_attempt_too(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = test_m5_pr5.SizingPrecedenceTest._size_c(
                test_m5_pr5.SizingPrecedenceTest(), Path(tmp), test_m5_pr5_r3_outcome, ended="interrupted")
            self.assertEqual(report["verdict"], "void")
            opened = read_sets.open_plan_set(Path(tmp) / "test" / "v1" / "fx-size_c-edge-sizing-d0-fixed",
                                             DECL_SHA, pool=synth.POOL, constants=synth.CONST)
            with self.assertRaisesRegex(readers.ReadError, "one declared attempt in one set"):
                readers.run_read(DECL, DECL_SHA, "size_c", 1, [opened, opened])


def test_m5_pr5_r3_outcome(p, g, pos):
    """test_m5_pr5_r3's (c) outcome: stated builds draw; candidate builds lose, win and draw on units 0 to 2."""
    if p["decks"][g["decks"][pos]]["builder"]["kind"] == "stated":
        return "draw"
    return ["loss", "win", "draw"][p["unit"]]


class ContrastAvailabilityTest(unittest.TestCase):
    """Finding 6: each (a) contrast's evidence is the units whose rows it needs are complete, by exact planned
    membership in both mirrors; nothing unplayed is filled, and every void suppresses n, n_raw and power."""

    def report(self, family: str, last: int, mutate=None) -> dict:
        with tempfile.TemporaryDirectory() as tmp:
            _, first = create(Path(tmp), family, 0, last)
            if mutate is not None:
                mutate(first)
            return readers.run_read(DECL, DECL_SHA, family, 1, [first])

    def check(self, report: dict, candidate: list[Fraction], stated: int) -> None:
        self.assertEqual(report["verdict"], "void")
        expected = Fraction(sum((v - sum(candidate) / len(candidate)) ** 2 for v in candidate), len(candidate) - 1)
        for sc in readers.SCORINGS:
            row = report["sizing"][sc]
            self.assertEqual((row["n"], row["n_raw"]), (None, None), sc)
            self.assertNotIn("disclosure", row, sc)
            self.assertEqual((row["units_planned"], row["units_complete"], row["units_defined"]),
                             (3, len(candidate), len(candidate)), sc)
            self.assertEqual(Fraction(row["s_squared"]["exact"]), expected, sc)
            contrasts = row["contrasts"]
            self.assertEqual(contrasts["candidate_edge"]["units_complete"], len(candidate), sc)
            self.assertEqual(contrasts["stated_edge"]["units_complete"], stated, sc)
            self.assertEqual(contrasts["interaction"]["units_complete"], min(stated, len(candidate)), sc)
            self.assertEqual(contrasts["stated_edge"]["units_unavailable"], 3 - stated, sc)

    def test_the_candidate_row_stands_when_only_a_stated_game_is_missing(self):
        for family in ("size_a", "size_a_early"):
            # 32 + 31: the final pair's candidate row is complete (every even game); its stated row lacks one.
            self.check(self.report(family, 31), [Fraction(-1), Fraction(0), Fraction(1)], stated=2)
            # 32 + 30: the final candidate game is missing too, so neither row of that pair is complete.
            self.check(self.report(family, 30), [Fraction(-1), Fraction(0)], stated=2)
            # 32 + 32 (interrupted after the last game): every row is complete.
            self.check(self.report(family, 32), [Fraction(-1), Fraction(0), Fraction(1)], stated=3)

    def test_membership_is_exact_in_both_mirrors(self):
        def final_pod(opened: dict) -> list:
            return opened["records"][max(opened["records"])]["games"]

        def drop_candidate(opened: dict) -> None:
            games = final_pod(opened)
            games[:] = [g for g in games if g["game"] != 30]

        def repeat_candidate(opened: dict) -> None:
            games = final_pod(opened)
            games.append(dict(games[0]))

        # A missing candidate game, or a candidate game recorded twice, leaves that pair's candidate row
        # unavailable; it is never filled or counted twice.
        self.check(self.report("size_a", 31, drop_candidate), [Fraction(-1), Fraction(0)], stated=2)
        self.check(self.report("size_a", 32, repeat_candidate), [Fraction(-1), Fraction(0)], stated=3)


class RelativeManifestPathTest(unittest.TestCase):
    """The advisory: the manifest command publishes the same bytes through a short relative --set-dir and its
    absolute form, with the construction check on both."""

    def test_relative_and_absolute_set_directories_publish_alike(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            folder, first = create(root / "source", "size_a", 0, 32)
            man = first["manifest"]
            spec = root / "spec.json"
            spec.write_text(json.dumps({k: man[k] for k in ("kind", "family", "namespace", "set",
                                                            "declaration_sha256", "units")}), encoding="utf-8")
            published = {}
            for label in ("relative", "absolute"):
                short = root / label / "test" / "v1" / man["set"]
                short.mkdir(parents=True)
                for plan in (folder / "plans").iterdir():
                    (short / "plans").mkdir(exist_ok=True)
                    (short / "plans" / plan.name).write_bytes(plan.read_bytes())
                with contextlib.chdir(short.parent):
                    dest = short.name if label == "relative" else str(short)
                    self.assertEqual(read_plans.main(["manifest", "--spec", str(spec), "--set-dir", dest]), 0)
                published[label] = (short / "manifest.json").read_bytes()
            self.assertEqual(published["relative"], published["absolute"])
            self.assertEqual(json.loads(published["relative"])["units"], [0, 3])

    def test_the_relative_form_keeps_the_construction_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            set_dir = Path(tmp) / "test" / "v1" / "fx-size_a-edge-sizing-d0-fixed"
            (set_dir / "plans").mkdir(parents=True)
            for plan in _size_a_plans():
                (set_dir / "plans" / f"pod-{plan['pod_index']}.json").write_text(read_plans.serialize(plan),
                                                                                  encoding="utf-8", newline="")
            spec = Path(tmp) / "spec.json"
            spec.write_text(json.dumps({"kind": "plans", "family": "size_a", "namespace": "test",
                                        "set": "fx-size_a-edge-sizing-d0-fixed", "declaration_sha256": DECL_SHA,
                                        "units": [0, 3]}), encoding="utf-8")
            with contextlib.chdir(set_dir.parent):
                with self.assertRaisesRegex(read_plans.PlanError, "identical by construction"):
                    read_plans.main(["manifest", "--spec", str(spec), "--set-dir", set_dir.name])
            self.assertFalse((set_dir / "manifest.json").exists())

    def test_a_restart_namespace_needs_its_root(self):
        doc = {"kind": "plans", "family": "dose", "namespace": read_plans.RESTART_NAMESPACES[0], "plans": []}
        with self.assertRaisesRegex(read_plans.PlanError, "lies in <root>/<namespace>/<run>/<set>"):
            read_plans.check_publication(None, doc, {})


def _size_a_plans() -> list[dict]:
    import test_m5_pr5_r2
    return test_m5_pr5_r2.size_a_plans()


if __name__ == "__main__":
    unittest.main()
