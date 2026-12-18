"""Check the pinned historical control and synthetic paired fixture clocks."""

import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_fixture_accounting_v1 as phases


def example():
    samples = []
    for slot, position in enumerate(("A1", "B1", "B2", "A2")):
        arm = position[0]
        json_arm = arm == "B"
        row = {
            "arm": arm, "case": "fresh", "kind": "timed", "position": position,
            "block": 0, "ok": True, "parity": "reference" if slot == 0 else "identical",
            "error": None, "wall_seconds": 20, "first_process_wall_seconds": None,
            "updates_per_hour": 360, "games_per_second": 0.2,
            "learner_policy_substeps_per_second": 2, "learner_physical_decisions_per_second": 1,
            "durable_completed_iterations": 2,
            "scheduler.iteration_wall_seconds": 19,
            "scheduler.collection_execution_seconds": 8, "scheduler.update_execution_seconds": 8,
            "scheduler.collection_validation_seconds": 1, "scheduler.update_validation_seconds": 1,
            "receipts.collection_initialization_seconds": 2, "receipts.collection_elapsed_seconds": 7,
            "receipts.input_read_seconds": 1, "receipts.behavior_replay_seconds": 2,
            "receipts.learner_update_seconds": 3, "receipts.checkpoint_io_seconds": 1,
            "receipts.update_elapsed_seconds": 7.5,
            "fixture_flat_v4": [{"recorded": 55, "scored": 55, "round_trips": 55 if json_arm else 0,
                                 "mode": "json" if json_arm else "direct",
                                 "schema": "mtg-kernel-fixture-flat-v4/v1"}],
        }
        samples.append(row)
    arms = {role: dict(letter=letter, name=letter, binary="test", sha256="b" * 64, env={},
                       fixture_flat_v4=mode)
            for role, letter, mode in (("baseline", "A", "direct"), ("candidate", "B", "json"))}
    return dict(ok=True, binaries_unchanged=True, policy={"cache_diagnostics": False},
                arms=arms, sample_columns=list(samples[0]),
                cases={"fresh": dict(parity_ok=True, failures=[], timed_samples={"A": 2, "B": 2})},
                samples=[list(row.values()) for row in samples])


def change(run, index, **fields):
    for name, value in fields.items():
        run["samples"][index][run["sample_columns"].index(name)] = value


class AccountingTest(unittest.TestCase):
    def test_historical_uses_only_the_timed_control(self):
        data = phases.HISTORICAL.read_bytes()
        cases = phases.read(data)["cases"]
        self.assertIs(phases.read(data)["cache_diagnostics"], False)
        self.assertEqual(set(cases), {"fresh", "warm", "pool2"})
        for name, total in (("fresh", 9.6274), ("warm", 10.08382), ("pool2", 12.24669)):
            self.assertEqual(set(cases[name]), {"historical_A"})
            row = cases[name]["historical_A"]
            self.assertEqual((row["samples"], row["recoverable_updates"]), (6, 12))
            self.assertAlmostEqual(row["wall_seconds"], total)
            self.assertAlmostEqual(sum(row["phase_seconds"].values()), total)
            self.assertAlmostEqual(sum(row["share_percent"].values()), 100)
            self.assertEqual(set(row["median_rates"]), {"updates_per_hour"})
        with self.assertRaisesRegex(ValueError, "changed"):
            phases.read(data + b" ")
        with self.assertRaisesRegex(ValueError, "same-build"):
            phases.read(data, "ab")

    def test_partitions_both_arms_without_counting_child_phases_twice(self):
        run = example()
        run["samples"].insert(0, run["samples"][0].copy())
        change(run, 0, kind="warmup", wall_seconds=600)
        run["samples"].append(run["samples"][0].copy())
        change(run, -1, kind="cold_resume", first_process_wall_seconds=500)
        doc = {"schema": "mtg-kernel-native-fixture-receipt/v1", "runs": {"match": run}}
        case = phases.read(json.dumps(doc).encode(), "match")["cases"]["fresh"]
        self.assertEqual(case["decisions_both_seats_per_process"], 55)
        self.assertEqual(case["direct"], case["json"])
        self.assertEqual(case["direct"]["phase_seconds"], {
            "collection_initialization": 4, "collection_after_initialization": 10,
            "collection_remainder": 2, "input_read": 2, "behavior_replay": 4,
            "learner_update": 6, "checkpoint_io": 2, "update_remainder": 2, "validation": 4,
            "outside_iterations": 2, "iteration_remainder": 2,
        })

    def test_missing_count_omits_only_its_rate(self):
        run = example()
        change(run, 2, games_per_second=None)
        case = phases.account(run, False)["fresh"]
        self.assertNotIn("games_per_second", case["json"]["median_rates"])
        self.assertIn("learner_policy_substeps_per_second", case["json"]["median_rates"])
        self.assertEqual(case["direct"]["median_rates"]["games_per_second"], 0.2)

    def test_diagnostics_cannot_silently_change_or_disappear(self):
        run = example()
        doc = {"schema": "mtg-kernel-native-fixture-receipt/v1", "runs": {"match": run}}
        run["policy"]["cache_diagnostics"] = True
        self.assertIs(phases.read(json.dumps(doc).encode(), "match")["cache_diagnostics"], True)
        doc["common"] = {"policy": run.pop("policy")}
        self.assertIs(phases.read(json.dumps(doc).encode(), "match")["cache_diagnostics"], True)
        run["policy"] = {"cache_diagnostics": False}
        with self.assertRaisesRegex(ValueError, "conflicting"):
            phases.read(json.dumps(doc).encode(), "match")
        del run["policy"]
        doc["common"]["policy"]["cache_diagnostics"] = 0
        with self.assertRaisesRegex(ValueError, "diagnostics"):
            phases.read(json.dumps(doc).encode(), "match")
        del doc["common"]
        with self.assertRaisesRegex(ValueError, "missing"):
            phases.read(json.dumps(doc).encode(), "match")

    def test_refuse_mixed_samples_and_overlapping_clocks(self):
        for field, value in (("parity", "mismatch"), ("ok", False), ("arm", "A"),
                             ("block", 2), ("position", "A2"), ("durable_completed_iterations", 1),
                             ("first_process_wall_seconds", 1), ("updates_per_hour", 180),
                             ("wall_seconds", float("nan")), ("receipts.input_read_seconds", True),
                             ("receipts.update_elapsed_seconds", 6),
                             ("receipts.collection_initialization_seconds", 7.2),
                             ("scheduler.collection_validation_seconds", 3),
                             ("scheduler.iteration_wall_seconds", 21)):
            run = example()
            change(run, 1, **{field: value})
            with self.subTest(field=field), self.assertRaises(ValueError):
                phases.account(run, False)
        run["samples"].pop()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            phases.account(run, False)

    def test_check_mode_counts_and_binary(self):
        for changes in ({"round_trips": 0}, {"scored": False}, {"mode": "direct"},
                        {"recorded": 56, "scored": 56, "round_trips": 56}):
            run = example()
            run["samples"][1][-1][0].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                phases.account(run, False)
        run = example()
        run["arms"]["candidate"]["sha256"] = "c" * 64
        with self.assertRaisesRegex(ValueError, "same-build"):
            phases.account(run, False)


if __name__ == "__main__":
    unittest.main()
