"""Synthetic cases for the preregistration draft. No games or device code."""

from hashlib import sha256
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_paired_ppo_v1 as study


def digest(*parts):
    return sha256(study.canonical(parts).encode()).hexdigest()


def published(seed, arm):
    return [dict(block=i, games=1620*i, elapsed_ms=i*60_000*(6 if arm == "net8" else 9),
                 checkpoint=digest("ckpt", seed, arm, i)) for i in range(1, 51)]


def fixture(budget="games", opponent="basilisk2"):
    plan = study.schedule()
    identity = dict(panel_sha256=plan["panel_sha256"][opponent], protocol_sha256=digest("protocol"),
                    opponent_sha256=digest(opponent), allocation_sha256=digest("allocation"))
    examples = [
        dict(learner_deck=a, opponent_deck=b, deal_seed=d, seat=s, ending="natural",
             deal_sha256=digest(a, b, d))
        for a, b, d, s in study.panel(plan["decks"], opponent)
    ]
    runs = []
    for seed in plan["training_seeds"]:
        for arm in study.ARMS:
            pubs = published(seed, arm)
            block = 50 if budget == "games" else (40 if arm == "net8" else 26)
            games = [dict(g, outcome=("win" if g["seat"] == "p0" else "draw")
                          if arm == "entities" else "loss") for g in examples]
            runs.append(dict(**identity, training_seed=seed, arm=arm, status="complete",
                             training_schedule_sha256=digest("cases", seed), publications=pubs,
                             evaluated_checkpoint=pubs[block-1]["checkpoint"], games=games))
    return dict(**identity, budget=budget, opponent=opponent, runs=runs)


class DesignTests(unittest.TestCase):
    def test_development_schedule_is_frozen_and_disjoint(self):
        plan = study.schedule()
        self.assertFalse(plan["approved"])
        self.assertEqual(sha256(study.canonical(plan).encode()).hexdigest(),
                         "4bdf4f9b85a1771068a453258ed52a8a0b7f9d4479815a60464f2a9376f156b6")
        values = plan["training_seeds"] + plan["scaling_seeds"]
        for opponent in plan["opponents"]:
            panel = list(study.panel(plan["decks"], opponent))
            self.assertEqual(len(set(panel)), 1944)
            values.extend(row[2] for row in panel if row[3] == "p0")
        self.assertEqual(len(set(values)), 12 + 3*972)
        self.assertTrue(all(0 <= x < 2**53 for x in values))

    def test_exact_signs_ties_and_resampling_by_seed(self):
        s = study.summarize([2]*6, 1)
        self.assertEqual(s["two_sided_sign_p"], [1, 32])
        self.assertEqual(s["bootstrap95"], [[1, 1], [1, 1]])
        self.assertEqual(s["resamples"], 46656)
        s = study.summarize([2, 2, 2, 2, 0, -2], 1)
        self.assertEqual(s["mean_score_delta"], [1, 2])
        self.assertEqual(s["two_sided_sign_p"], [3, 8])
        self.assertEqual((s["better"], s["worse"], s["tied"]), (4, 1, 1))
        self.assertEqual(study.summarize([0]*6, 1)["two_sided_sign_p"], [1, 1])
        # Each two-point difference contributes 1/6. Quantiles of Bin(6, 1/2) are 1 and 5.
        self.assertEqual(study.summarize([2]*3 + [0]*3, 1)["bootstrap95"], [[1, 6], [5, 6]])
        with self.assertRaises(ValueError):
            study.summarize([0]*5, 1)

    def test_primary_report_includes_both_seats_and_replays_after_reordering(self):
        data = fixture()
        report = study.analyze(data)
        self.assertTrue(report["primary"])
        self.assertEqual(report["games_per_arm_per_seed"], 1944)
        self.assertEqual(report["summary"]["mean_score_delta"], [3, 4])
        self.assertEqual(len(report["pairs"]), 6)
        for row in report["pairs"]:
            self.assertEqual(row["selected"]["net8"]["games"], 81000)
            self.assertEqual(len(row["matchups"]), 81)
            self.assertEqual(row["matchups"][0]["by_seat"]["entities"]["p1"],
                             {"win": 0, "draw": 12, "loss": 0})
            self.assertEqual(row["delta_half_points"], 2916)
        data["runs"].reverse()
        for run in data["runs"]:
            run["games"].reverse()
        self.assertEqual(report, study.analyze(data))

    def test_time_endpoint_uses_last_recoverable_publication_at_or_before_cap(self):
        data = fixture("time", "g115")
        report = study.analyze(data)
        self.assertFalse(report["primary"])
        pair = report["pairs"][0]["selected"]
        self.assertEqual([pair[a]["block"] for a in study.ARMS], [40, 26])
        data["runs"][0]["publications"][39]["elapsed_ms"] += 1
        with self.assertRaisesRegex(ValueError, "evaluated checkpoint"):
            study.analyze(data)

    def test_incomplete_history_invalid_cost_and_wrong_budget_refuse(self):
        rows = published(7, "net8")
        for bad in (rows[:-1], rows[::-1], [dict(rows[0], games=True)] + rows[1:],
                    rows[:-1] + [dict(rows[-1], elapsed_ms=study.LIMIT_MS + 1)],
                    [dict(r, elapsed_ms=r["elapsed_ms"] + study.TIME_MS) for r in rows]):
            with self.assertRaises(ValueError):
                study.checkpoint(bad, "time")
        with self.assertRaises(ValueError):
            study.checkpoint(rows, "best")

    def test_run_and_training_bindings(self):
        data = fixture()
        first, second, third = data["runs"][:3]
        for key in study.IDENTITIES:
            data["runs"][0] = dict(first, **{key: digest("unmatched")})
            with self.assertRaisesRegex(ValueError, "run identity"):
                study.analyze(data)
        data["runs"][0] = first
        second["training_schedule_sha256"] = third["training_schedule_sha256"]
        with self.assertRaisesRegex(ValueError, "unpaired"):
            study.analyze(data)
        first["training_schedule_sha256"] = third["training_schedule_sha256"]
        with self.assertRaisesRegex(ValueError, "reused"):
            study.analyze(data)

    def test_failure_and_missing_run_have_no_aggregate(self):
        data = fixture()
        data["runs"].pop()
        data["runs"][0]["status"] = "stopped"
        report = study.analyze(data)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(len(report["missing"]), 1)
        self.assertEqual(report["failed"][0][2], "stopped")
        self.assertNotIn("summary", report)
        data["runs"].append(data["runs"][0])
        with self.assertRaisesRegex(ValueError, "duplicate training"):
            study.analyze(data)

    def test_swaps_endings_and_starting_deals_are_mandatory(self):
        data = fixture()
        run = data["runs"][1]
        cases = run["games"]
        for changed in (cases[:-1], cases + [cases[0]], [dict(cases[0], ending="forfeit")] + cases[1:],
                        [dict(cases[0], deal_seed=False)] + cases[1:],
                        [dict(cases[0], deal_sha256="")] + cases[1:],
                        [dict(cases[0], deal_sha256=digest("wrong"))] + cases[1:],
                        [dict(g, deal_sha256=digest("wrong")) for g in cases[:2]] + cases[2:]):
            run["games"] = changed
            with self.assertRaises(ValueError):
                study.analyze(data)
