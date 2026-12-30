"""Simulated time, in-memory publications and invented worker results only."""

from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_paired_ppo_v1 as study
from paper_supervisor_v1.study import EnvironmentalVoid, run_study
from test_paper_paired_ppo_v1 import digest, opening_hashes, published


class Study(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        schedule = study.schedule()
        cls.starts = []
        cls.blocks = []
        for seed, arm in schedule["serial_order"]:
            parameters = digest("start", arm, seed)
            row = dict(arm=arm, training_seed=seed, initialization_seed=seed,
                       initial_parameters_sha256=parameters, regenerated_parameters_sha256=parameters)
            if arm == "entities":
                row["entity_embedding_seed"] = seed
            cls.starts.append(row)
            cls.blocks.append(published(seed, arm))
        deals = opening_hashes()
        cls.halves = [[], []]
        for a, b, seed, seat, first in study.panel(schedule["decks"]):
            cls.halves[int(seat[1])].append(dict(
                learner_deck=a, opponent_deck=b, deal_seed=seed, seat=seat, starting_player=first,
                deal_sha256=deals[a, b, seed, seat], ending="natural", outcome="draw"))

    def setUp(self):
        self.plan = dict(manifest_sha256=digest("manifest"), allocation_sha256=digest("allocation"),
                         opponent_sha256={k: digest(k) for k in study.OPPONENTS},
                         preflight_ms=1_000, max_total_ms=study.TOTAL_MS,
                         reserve_tail_ms=13 * study.HOUR_MS)
        self.now = 0
        self.calls = []
        self.files = {}

    def publish(self, name, record):
        self.assertNotIn(name, self.files)
        self.files[name] = record
        return digest(name)

    def execute(self, job, timeout):
        self.assertGreater(timeout, 0)
        self.calls.append((job, timeout))
        ordinal, block = job["ordinal"], job["block"]
        rows = self.blocks[ordinal]
        if job["op"] != "block":
            self.assertEqual(job["checkpoint"], rows[block - 1]["checkpoint"])
        if job["op"] == "development":
            self.now += 8_000
            opponent = job["opponent"]
            return dict(games=[dict(g, checkpoint_sha256=job["checkpoint"],
                                    opponent_sha256=digest(opponent),
                                    opponent_checkpoint_sha256=study.REBOUND[opponent])
                               for g in self.halves[job["seat"]]])
        self.assertEqual(job["current"], rows[block - 2]["checkpoint"] if block > 1 else None)
        self.assertEqual(job["previous"], rows[block - 3]["checkpoint"] if block > 2 else None)
        self.now += 60_000 * (6 if self.starts[ordinal]["arm"] == "net8" else 9)
        result = rows[block - 1].copy()
        del result["elapsed_ms"]
        return result

    def supervise(self, execute=None, **kwargs):
        return run_study(self.plan, kwargs.get("starts", self.starts), execute or self.execute,
                         self.publish, monotonic_ns=lambda: self.now * 1_000_000)

    def test_all_training_precedes_replay_and_six_frozen_exports(self):
        def interrupt_once(job, timeout):
            result = self.execute(job, timeout)
            if len(self.calls) == 3:
                raise EnvironmentalVoid("power interruption, record 5")
            return result

        result = self.supervise(interrupt_once)
        self.assertEqual(list(self.files)[-1], "study-complete.json")
        self.assertEqual(result, self.files["study-complete.json"])
        self.assertEqual([j["op"] for j, _ in self.calls],
                         ["block"] * 903 + ["replay"] * 100 + ["development"] * 216)
        self.assertEqual([j["ordinal"] for j, _ in self.calls[3:903:50]], list(range(18)))
        self.assertEqual(self.calls[3][0], dict(self.calls[0][0], attempt=1))
        self.assertEqual(self.calls[3][1], study.LIMIT_MS)
        self.assertEqual(self.calls[4][1], study.LIMIT_MS - 360_000)
        self.assertEqual(self.files["study-attempt-0-0.json"]["incident"], "power interruption, record 5")
        self.assertEqual(self.calls[903][0]["attempt"], 1)
        self.assertEqual(result["costs"], dict(preflight_ms=1_000, replay_ms=45_000_000, evaluation_ms=216 * 8_000))
        self.assertEqual(result["total_ms"], self.now + 1_000)
        reports = []
        for name, pin in result["exports"].items():
            self.assertEqual(pin, digest(name))
            report = study.analyze(self.files[name])
            self.assertEqual(report["device_ms"]["total_ms"], result["total_ms"])
            reports.append(report)
        summary = study.reconcile(reports)
        self.assertEqual(summary["status"], "complete")
        for panel in summary["panels"]:
            expected = [50, 50] if panel["budget"] == "games" else [40, 26]
            self.assertEqual([panel["pairs"][0]["selected"][a]["block"] for a in study.ARMS], expected)

    def test_wrong_start_order_or_ceiling_never_launches(self):
        with self.assertRaisesRegex(ValueError, "order"):
            self.supervise(starts=self.starts[::-1])
        self.assertEqual(self.files["study-stopped.json"]["phase"], "preflight")
        self.plan["max_total_ms"] += 1
        with self.assertRaisesRegex(ValueError, "ceiling"):
            self.supervise()
        self.assertFalse(self.calls)

    def test_failure_is_not_a_void_and_second_void_stops(self):
        for error, attempts in ((OSError, 1), (EnvironmentalVoid, 2)):
            with self.subTest(error=error):
                self.setUp()

                def interrupt(job, timeout):
                    self.execute(job, timeout)
                    raise error("recorded incident")

                with self.assertRaises(error):
                    self.supervise(interrupt)
                self.assertEqual(len(self.calls), attempts)
                self.assertEqual(self.files["study-stopped.json"]["total_ms"], 1_000 + 360_000 * attempts)
                self.assertNotIn("study-complete.json", self.files)

    def test_deadline_enforced_even_if_worker_returns_success(self):
        self.plan.update(max_total_ms=1_012, reserve_tail_ms=1)
        with self.assertRaises(study.Stopped):
            self.supervise()
        self.assertEqual([t for _, t in self.calls], [12])
        self.assertEqual(self.files["study-attempt-0-0.json"]["status"], "failed")
        self.assertEqual(self.files["study-stopped.json"]["phase"], "training")

    def test_invalid_optimizer_or_missing_time_endpoint_stops_immediately(self):
        for reason in ("minibatch", "time budget"):
            with self.subTest(reason=reason):
                self.setUp()

                def invalid(job, timeout):
                    result = self.execute(job, timeout)
                    if reason == "minibatch":
                        result["optimizer"] = dict(result["optimizer"], adam_step=1)
                    else:
                        self.now = study.TIME_MS + 1
                    return result

                with self.assertRaisesRegex(ValueError, reason):
                    self.supervise(invalid)
                self.assertEqual(len(self.calls), 1)
                self.assertEqual(self.files["study-stopped.json"]["phase"], "training")

    def test_identical_endpoints_are_evaluated_once(self):
        def fast(job, timeout):
            result = self.execute(job, timeout)
            if job["op"] == "block":
                self.now -= 60_000 * (2 if self.starts[job["ordinal"]]["arm"] == "net8" else 5)
            return result

        result = self.supervise(fast)
        self.assertEqual(result["costs"]["evaluation_ms"], 108 * 8_000)
        for opponent in study.OPPONENTS:
            self.assertEqual(self.files[f"study-games-{opponent}.json"]["runs"],
                             self.files[f"study-time-{opponent}.json"]["runs"])

    def test_reserve_short_by_one_millisecond_prevents_all_evaluation(self):
        self.plan["max_total_ms"] = 1_000 + 405_000_000 + self.plan["reserve_tail_ms"] - 1
        with self.assertRaisesRegex(study.Stopped, "insufficient time"):
            self.supervise()
        self.assertEqual(len(self.calls), 900)
        self.assertFalse(any("games-" in name for name in self.files))

    def test_replay_mismatch_and_wrong_seat_stop_before_publication(self):
        for op, count, reason in (("replay", 901, "replay"), ("development", 1001, "case")):
            with self.subTest(op=op):
                self.setUp()

                def corrupt(job, timeout):
                    result = self.execute(job, timeout)
                    if job["op"] == op:
                        if op == "replay":
                            result["checkpoint"] = digest("drift")
                        else:
                            result["games"][0]["seat"] = "p1"
                    return result

                with self.assertRaisesRegex(ValueError, reason):
                    self.supervise(corrupt)
                self.assertEqual(len(self.calls), count)
                self.assertEqual(self.files["study-stopped.json"]["phase"], op)
                self.assertNotIn("study-complete.json", self.files)
