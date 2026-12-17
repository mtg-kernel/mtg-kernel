"""The native fixture benchmark driver, against a fake native run binary: the
A-B-B-A plan, the comparison rule, parity accounting (timing, build
provenance, pins), cold resume, refusals and the generator wrapper."""
import hashlib
import json
import os
import shutil
import stat
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import bench  # noqa: E402

# A stand-in for native_expanded_training_run_v1 with the same layout: run.json
# (with build provenance), per-iteration collection/update receipts carrying
# fresh timings, a checkpoint, complete.json pins, completion.json, the
# per-iteration stdout line and the diagnostics line. It resumes completed
# iterations and honours --max-new-iterations. FAKE_RULES_VERSION=N makes it a
# build that records its engine identity (with that rules version) in
# complete.json and completion.json, as builds after mtg-kernel#921 do; unset,
# it is a build from before.
FAKE_BINARY = r'''
import hashlib, json, os, random, sys
from pathlib import Path

args = sys.argv[1:]
limit = int(args[args.index("--max-new-iterations") + 1]) if "--max-new-iterations" in args else None
config = json.loads(Path(args[0]).read_text())
root = Path(config["output_directory"])
root.mkdir(parents=True, exist_ok=True)
(root / "run.lock").touch()
shift = int(os.environ.get("FAKE_STATE_SHIFT", "0"))
exit_at = os.environ.get("FAKE_EXIT_AT")
diagnostics = os.environ.get("MTG_KERNEL_CACHE_DIAGNOSTICS_V1")
commit = os.environ.get("FAKE_GIT_COMMIT", "aaaa")
rules = os.environ.get("FAKE_RULES_VERSION")
engine = None if rules is None else {
    "schema": "mtg-kernel-engine-identity/v1", "git_commit": commit,
    "tracked_tree_sha256": commit * 2, "git_clean": True, "rules_version": int(rules)}

def publish(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    data = json.dumps(value, sort_keys=True).encode()
    path.write_bytes(data)
    return {"path": str(path), "sha256": hashlib.sha256(data).hexdigest()}

manifest = {"schema": "mtg-kernel-native-expanded-training-run/v1", "config": config,
            "git_commit": commit, "tracked_tree_sha256": commit * 2, "implementation_sha256": "i"}
if (root / "run.json").exists():
    if json.loads((root / "run.json").read_text()) != manifest:
        sys.exit("resume plan or implementation differs")
else:
    publish(root / "run.json", manifest)
state, step = config["start_state"], config["start_step"]
receipts, new, lookups = [], 0, 0
for index, iteration in enumerate(config["iterations"]):
    directory = root / "iterations" / f"{index:06d}"
    complete = directory / "complete.json"
    if complete.exists():
        receipt = json.loads(complete.read_text())
        receipts.append({"path": str(complete),
                         "sha256": hashlib.sha256(complete.read_bytes()).hexdigest()})
        state, step = receipt["output_identity"]["state"], receipt["output_identity"]["adam_step"]
        continue
    if limit is not None and new == limit:
        break
    if exit_at is not None and int(exit_at) == index:
        sys.exit(3)
    attempt = directory / "attempt-000000"
    trajectories = [
        publish(attempt / "collect" / f"trajectory-{game:06d}.json",
                {"seed": iteration["seed"], "game": game, "decisions": [state % 7, iteration["seed"]]})
        for game in range(2 + index)
    ]
    collection = publish(attempt / "collect" / "collection.json",
                         {"schema": "mtg-kernel-expanded-deck-collection/v1", "complete": True,
                          "trajectories": trajectories, "collection_elapsed_seconds": random.random(),
                          "collection_initialization_seconds": random.random()})
    state, step = (state * 31 + iteration["seed"] + shift) % 1000003, step + 1
    checkpoint = publish(attempt / "update" / "checkpoint.json",
                         {"state": state, "adam_step": step, "moments": [state, state + 1]})
    identity = {"adam_step": step, "state": state,
                "state_sha256": hashlib.sha256(str(state).encode()).hexdigest(),
                "checkpoint_sha256": checkpoint["sha256"]}
    update = publish(attempt / "update" / "update.json",
                     {"schema": "mtg-kernel-expanded-deck-update/v1", "complete": True,
                      "trajectories": trajectories, "adam_step": step,
                      "after_state_sha256": identity["state_sha256"],
                      "physical_decisions": 2 * len(trajectories), "policy_substeps": 7 + 4 * index,
                      "checkpoint": checkpoint, "learner_update_seconds": random.random(),
                      "checkpoint_io_seconds": random.random(),
                      "update_preparation": {"preparation_elapsed_seconds": random.random()}})
    receipt = {"iteration": index, "collection": collection, "update": update,
               "output_identity": identity}
    if engine is not None:
        receipt["engine"] = engine
    receipts.append(publish(complete, receipt))
    new, lookups = new + 1, lookups + 3
    if diagnostics:
        with open(diagnostics, "a") as handle:
            handle.write(json.dumps({"schema": "mtg-kernel-cache-diagnostics/v1",
                                     "completed_iteration": index, "newly_completed": True,
                                     "process_id": os.getpid(),
                                     "loaded_source": {"total": {"cache_lookups": lookups,
                                                                 "scoped_nanos": random.randrange(1, 10**6)}}})
                         + "\n")
    print(json.dumps({"completed_iteration": index, "adam_step": step,
                      "checkpoint": checkpoint, "scheduler_timing": {
        "iteration_wall_seconds": 0.01, "collection_execution_seconds": 0.004,
        "update_execution_seconds": 0.005, "collection_validation_seconds": 0.0005,
        "update_validation_seconds": 0.0005}}), flush=True)
finished = len(receipts) == len(config["iterations"])
result = {"schema": "mtg-kernel-native-expanded-training-run/v1", "complete": finished,
          "completed_iterations": len(receipts), "planned_iterations": len(config["iterations"]),
          "iterations": receipts}
if engine is not None:
    result["engine"] = engine
if finished:
    publish(root / "completion.json", result)
result.update(globals().get("stdout_only", {}))
print(json.dumps(result))
'''

# A stand-in for the lib test binary's ignored generator entry point.
FAKE_GENERATOR = r'''
import hashlib, json, os, sys
from pathlib import Path
assert "--ignored" in sys.argv and "--exact" in sys.argv
root = Path(os.environ["MTG_NATIVE_FIXTURE_ROOT"])
root.mkdir(parents=True, exist_ok=True)
config = root / "cases" / "fresh" / "config.json"
config.parent.mkdir(parents=True)
output = str(root.resolve() / "work/fresh/run")
data = json.dumps({"output_directory": output, "iterations": [
    {"seed": int(os.environ["MTG_NATIVE_FIXTURE_SEED"])}]}).encode()
config.write_bytes(data)
manifest = {"schema": "mtg-kernel-native-fixture/v1", "root": str(root.resolve()),
            "options": {"seed": int(os.environ["MTG_NATIVE_FIXTURE_SEED"])},
            "cases": [{"name": "fresh", "output_directory": output, "iterations": 1,
                       "config": {"path": str(config), "sha256": hashlib.sha256(data).hexdigest()}}]}
(root / "fixture.json").write_text(json.dumps(manifest, indent=2))
print("NATIVE_FIXTURE_V1 " + json.dumps(manifest))
'''


def fake_process(command, env, stdout, report):
    extra = {} if report is None else {"fixture_flat_v4": report}
    with (patch.object(sys, "argv", command), patch.dict(os.environ, env, clear=True),
          stdout.open("w", encoding="utf-8") as output, redirect_stdout(output)):
        exec(FAKE_BINARY, {"__name__": "__main__", "stdout_only": extra})
    return {"timed_out": False, "exit_code": 0,
            "wall_seconds": 100 if "--max-new-iterations" in command else 2,
            "max_rss_mib": 1.0, "user_seconds": 0.01, "sys_seconds": 0.01}


def executable(directory: Path, name: str, source: str) -> Path:
    if os.name == "nt":
        # Windows runs no shebang script, so a batch file starts the interpreter.
        script = directory / f"{name}.py"
        script.write_text(source, encoding="utf-8")
        path = directory / f"{name}.cmd"
        path.write_text(f'@"{sys.executable}" "{script}" %*\n@exit /b %ERRORLEVEL%\n')
        return path
    path = directory / name
    path.write_text(f"#!{sys.executable}\n{source}")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def make_fixture(root: Path, iterations: int = 2) -> None:
    root.mkdir(parents=True)
    cases = []
    for offset, name in enumerate(("fresh", "warm")):
        config = {"output_directory": str(root / "work" / name / "run"), "start_state": 5 + offset,
                  "start_step": 2 * offset, "iterations": [{"seed": 100 * offset + i}
                                                          for i in range(iterations)]}
        path = root / "cases" / name / "config.json"
        path.parent.mkdir(parents=True)
        data = json.dumps(config).encode()
        path.write_bytes(data)
        cases.append({"name": name, "output_directory": config["output_directory"],
                      "iterations": iterations, "first_iteration": 2 * offset,
                      "config": {"path": str(path), "sha256": hashlib.sha256(data).hexdigest()}})
    fixture = {"schema": bench.FIXTURE_SCHEMA, "root": str(root), "cases": cases,
               "generator": {"git_commit": "test"}, "options": {}, "workload": {}}
    (root / "fixture.json").write_text(json.dumps(fixture))


class FixtureValidationTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(dir=Path.cwd())
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / "fixture"
        make_fixture(self.root)
        self.fixture = bench.read_json(self.root / "fixture.json")
        self.case = self.fixture["cases"][0]

    def test_fixture_must_bind_case_count_and_config_output(self):
        configs = bench.validate_fixture(self.fixture, self.root)
        self.assertEqual(list(configs), ["fresh", "warm"])
        with self.assertRaisesRegex(bench.BenchError, "at least one case"):
            bench.validate_fixture({**self.fixture, "cases": []}, self.root)
        self.case["iterations"] = 1
        with self.assertRaisesRegex(bench.BenchError, "iteration counts differ"):
            bench.validate_fixture(self.fixture, self.root)
        self.case["iterations"] = 2
        config_path = Path(self.case["config"]["path"])
        config = {**configs["fresh"], "output_directory": str(self.root / "elsewhere")}
        config_path.write_text(json.dumps(config), encoding="utf-8")
        self.case["config"]["sha256"] = bench.sha256_file(config_path)
        with self.assertRaisesRegex(bench.BenchError, "manifest and config must write"):
            bench.validate_fixture(self.fixture, self.root)

    def fake_sample(self, kind="timed", *, mode=None, witnesses=(), ok=True):
        reports = iter(witnesses)

        def run_fake(command, env, stdout, stderr, timeout):
            return fake_process(command, env, stdout, next(reports, None))

        out = Path(tempfile.mkdtemp(dir=self.root.parent))
        letter, name = ("B", "candidate") if mode == "json" else ("A", "baseline")
        entry = {"ordinal": 0, "kind": kind, "position": letter + "1", "case": "fresh",
                 "arm_letter": letter}
        arm = {"letter": letter, "name": name, "binary": "fake", "sha256": "test", "env": {}}
        if mode is not None:
            arm["fixture_flat_v4"] = mode
        with (patch.object(bench, "run_process", side_effect=run_fake) as process,
              patch.dict(os.environ, {bench.DIAGNOSTICS_ENV: "inherited.jsonl"})):
            sample = bench.run_sample(entry, arm, self.case, out, {}, None, cache_diagnostics=False)
        self.assertIs(sample["ok"], ok, sample.get("error"))
        self.assertNotIn(bench.DIAGNOSTICS_ENV, process.call_args.args[1])
        if ok:
            command = ["fake", self.case["config"]["path"]]
            flags = ["--fixture-flat-v4", mode] if mode else []
            commands = [call.args[0] for call in process.call_args_list]
            if kind == "cold_resume":
                limit = ["--max-new-iterations", "1"]
                self.assertIn(commands.pop(0), (command + flags + limit, command + limit + flags))
            self.assertEqual(commands, [command + flags])
            if mode is None:
                self.assertNotIn("fixture_flat_v4", sample)
            else:
                self.assertEqual(sample["fixture_flat_v4"], witnesses)
                self.assertTrue(sample["metrics"])
        else:
            self.assertTrue(sample["error"])
            self.assertFalse(sample.get("metrics"))
        return sample, out / sample["run_directory"]

    def test_flat_v4_reports_each_process_in_order(self):
        for mode in ("direct", "json"):
            with self.subTest(mode=mode):
                reports = [{"schema": "mtg-kernel-fixture-flat-v4/v1", "mode": mode,
                            "recorded": n, "scored": n, "round_trips": n if mode == "json" else 0}
                           for n in (4, 6)]
                self.fake_sample(mode=mode, witnesses=reports[:1])
                self.fake_sample("cold_resume", mode=mode, witnesses=reports)

    def test_flat_v4_rejects_missing_or_inconsistent_process_evidence(self):
        good = {"schema": "mtg-kernel-fixture-flat-v4/v1", "mode": "json",
                "recorded": 1, "scored": 1, "round_trips": 1}
        direct = dict(good, mode="direct", round_trips=0)
        for bad in (None, direct, dict(good, schema="unknown"),
                    dict(good, recorded=0, scored=0, round_trips=0),
                    dict(good, recorded=True), dict(good, scored=1.0),
                    dict(good, round_trips=True), dict(good, recorded=2, round_trips=2),
                    dict(good, recorded=2, scored=2),
                    dict(good, scored=2), dict(good, round_trips=0),
                    dict(good, round_trips=2), {k: v for k, v in good.items() if k != "scored"}):
            with self.subTest(bad=bad):
                self.fake_sample(mode="json", witnesses=[bad], ok=False)
        for bad in (good, dict(direct, round_trips=1), dict(direct, round_trips=False)):
            with self.subTest(direct=bad):
                self.fake_sample(mode="direct", witnesses=[bad], ok=False)
        for reports in ([None, good], [good, None], [dict(good, round_trips=0), good],
                        [good, dict(good, scored=0)]):
            with self.subTest(reports=reports):
                self.fake_sample("cold_resume", mode="json", witnesses=reports, ok=False)

    def test_report_off_and_durable_result_check_use_the_actual_sample(self):
        sample, tree = self.fake_sample()
        self.assertFalse(sample["cache_diagnostics"])
        self.assertIsNone(sample["diagnostics"])
        result = bench.read_json(tree / "completion.json")
        prefix = self.case["output_directory"]
        with self.assertRaisesRegex(bench.BenchError, "planned iterations"):
            bench.require_completed_sample(result, sample["boundaries"], tree, prefix, 3)
        with self.assertRaisesRegex(bench.BenchError, "durable iteration boundaries"):
            bench.require_completed_sample(result, sample["boundaries"][:1], tree, prefix, 2)
        boundary = tree / "iterations/000001/complete.json"
        boundary.write_text("{}", encoding="utf-8")
        with self.assertRaisesRegex(bench.BenchError, "durable completion does not match"):
            bench.require_completed_sample(result, sample["boundaries"], tree, prefix, 2)

    def test_rates_require_each_count_in_the_timed_interval(self):
        sample, _ = self.fake_sample()
        expected = {"games_per_second": 2.5, "learner_physical_decisions_per_second": 5,
                    "learner_policy_substeps_per_second": 9}
        self.assertEqual(bench.work_rates(sample), expected)
        first = sample["iteration_receipts"][0]
        for field, rate in bench.WORK_RATES.items():
            other = {key: value for key, value in expected.items() if key != rate}
            with patch.dict(first):
                del first[field]
                self.assertEqual(bench.work_rates(sample), other)
                for bad in (None, 0, -1, True, 1.0, "7", [], {}, 2**64):
                    with self.subTest(field=field, bad=bad):
                        first[field] = bad
                        self.assertEqual(bench.work_rates(sample), other)
        first["policy_substeps"] = 1  # Fewer than the four physical decisions.
        self.assertEqual(bench.work_rates(sample), {"games_per_second": 2.5})

    def test_cold_resume_requires_exactly_the_new_stdout_suffix(self):
        sample, _ = self.fake_sample("cold_resume")
        rows, lines = sample["iteration_receipts"], sample["iterations_stdout"]
        rows[0].pop("games")  # The first process's work and 100 s are both out of scope.
        self.assertEqual(bench.work_rates(sample), {
            "games_per_second": 1.5, "learner_physical_decisions_per_second": 3,
            "learner_policy_substeps_per_second": 5.5})
        for changed in ({"completed_iteration": 0}, {"completed_iteration": True},
                        {"adam_step": 1}, {"checkpoint": rows[0]["checkpoint"]}):
            with self.subTest(changed=changed), patch.dict(lines[0], changed):
                self.assertEqual(bench.work_rates(sample), {})
        for changed in ({"iterations_stdout": []}, {"iterations_stdout": lines * 2},
                        {"iteration_receipts": rows[:1]}, {"iteration_receipts": rows[::-1]},
                        {"iteration_receipts": [rows[1], rows[1]]}, {"first_process_completed": True},
                        {"newly_completed_iterations": 2}, {"durable_completed_iterations": 1},
                        {"process": sample["processes"][0]}, {"complete": False}, {"ok": False}):
            with self.subTest(field=next(iter(changed))):
                self.assertEqual(bench.work_rates({**sample, **changed}), {})
        for wall in (0, -1, True, float("inf"), float("nan")):
            with self.subTest(wall=wall), patch.dict(sample["process"], wall_seconds=wall):
                self.assertEqual(bench.work_rates(sample), {})

    def test_cold_phase_totals_use_only_the_verified_suffix_even_after_pruning(self):
        longer = self.root / "three"
        make_fixture(longer, iterations=3)
        self.case = bench.read_json(longer / "fixture.json")["cases"][0]
        sample, tree = self.fake_sample("cold_resume")
        fields = ("collection_elapsed_seconds", "update_elapsed_seconds",
                  "update_preparation.preparation_elapsed_seconds")
        rows = sample["iteration_receipts"]
        for row, seconds in zip(rows, (100.0, 0.25, 0.5), strict=True):
            row.update(dict.fromkeys(fields, seconds))
        metrics = bench.sample_metrics(sample)
        for field in fields:
            self.assertEqual(metrics["receipts." + field], 0.75)
        self.assertEqual(metrics["wall_seconds"], 2)
        self.assertEqual(metrics["scheduler.iteration_wall_seconds"], 0.02)

        # Emulate stored full-tree totals. A v1 row without a checkpoint
        # cannot establish the suffix, even if its timings look plausible.
        sample["metrics"].update({"receipts." + field: 100.75 for field in fields})
        path = self.root / "samples.jsonl"
        bench.append_jsonl(path, sample)
        rows[2]["update_elapsed_seconds"] = None
        bench.append_jsonl(path, sample)
        rows[1].pop("checkpoint")
        bench.append_jsonl(path, sample)
        before = path.read_bytes()
        shutil.rmtree(tree)
        valid, partial, legacy = [s["metrics"] for s in bench.read_samples(self.root)]
        self.assertEqual(path.read_bytes(), before)
        for field in fields:
            self.assertEqual(valid["receipts." + field], 0.75)
        self.assertNotIn("receipts.update_elapsed_seconds", partial)
        self.assertEqual(partial["receipts.collection_elapsed_seconds"], 0.75)
        self.assertFalse(any(k.startswith("receipts.") for k in legacy))
        self.assertEqual(legacy["wall_seconds"], 2)

    def test_unpinned_or_crossed_receipts_supply_no_work(self):
        sample, tree = self.fake_sample()
        prefix = self.case["output_directory"]
        complete = tree / "iterations/000000/complete.json"
        receipt = bench.read_json(complete)
        update = tree / bench.map_pin(receipt["update"]["path"], prefix)
        original = bench.read_json(update)

        def rates():
            return bench.work_rates({**sample, "iteration_receipts": bench.iteration_receipts(tree, prefix)})

        bench.write_json(update, {**original, "policy_substeps": 99})
        self.assertEqual(rates(), {})  # Correct JSON, wrong digest.
        for change in ({"complete": False}, {"after_state_sha256": "0" * 64},
                       {"trajectories": original["trajectories"][::-1]}):
            with self.subTest(field=next(iter(change))):
                bench.write_json(update, {**original, **change})
                receipt["update"]["sha256"] = bench.sha256_file(update)
                bench.write_json(complete, receipt)
                self.assertEqual(rates(), {})

        collection = tree / bench.map_pin(receipt["collection"]["path"], prefix)
        collected = bench.read_json(collection)
        pin = original["trajectories"][0]
        for bad in (None, [], [pin, pin], [dict(pin, sha256="broken")]):
            with self.subTest(trajectories=bad):
                bench.write_json(collection, {**collected, "trajectories": bad})
                bench.write_json(update, {**original, "trajectories": bad})
                receipt["collection"]["sha256"] = bench.sha256_file(collection)
                receipt["update"]["sha256"] = bench.sha256_file(update)
                bench.write_json(complete, receipt)
                self.assertEqual(rates(), {})

    def test_pool_cases_bind_the_member_bytes_and_each_draw(self):
        def publish(path, data):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(data), encoding="utf-8")
            return {"path": str(path), "sha256": bench.sha256_file(path)}

        descriptor = publish(self.root / "descriptor.json", {"synthetic": "fixture"})
        member_pins = [publish(self.root / f"pool/member-{index:02d}/checkpoint.json",
                               {"member": index}) for index in range(2)]
        members = [{"id": f"member-{index:02d}", "checkpoint": pin}
                   for index, pin in enumerate(member_pins)]
        source = {"play_import": descriptor, "checkpoint": None}
        self.fixture.update(options={"pool_members": [2], "seed": 2026091601,
                                     "games": 3, "updates": 1},
                            descriptor=descriptor,
                            pool={"directory": str(self.root / "pool"), "members": members,
                                  "draw": {"tag": "mtg-kernel-pool-fixture-draw/v1",
                                           "seed_root": "2026091601"}})
        episodes = [{"episode": {"id": f"fixture-0000-{slot:02d}", "seed": 2026091601 + slot,
                                 "starting_player": slot % 2, "learner_seat": 0},
                     "opponent": {"kind": "current"}} for slot in range(3)]
        fresh = {"output_directory": self.case["output_directory"], "initial_source": source,
                 "iterations": [{"episodes": episodes}]}
        self.case["iterations"] = 1
        self.case["config"] = publish(Path(self.case["config"]["path"]), fresh)

        # Published draw rule for seed 2026091601, iteration 0 and slots 0..2.
        draws = ["member-00", "member-01", "member-01"]
        pool = {**fresh, "output_directory": str(self.root / "work/pool2/run"),
                "opponents": [{"id": member["id"],
                               "source": {**source, "checkpoint": member["checkpoint"]}}
                              for member in members],
                "iterations": [{"episodes": [
                    {**row, "opponent": {"kind": "fixed", "id": drawn}}
                    for row, drawn in zip(episodes, draws, strict=True)]}]}
        config_path = self.root / "cases/pool2/config.json"
        case = {"name": "pool2", "iterations": 1, "first_iteration": 0,
                "output_directory": pool["output_directory"], "config": publish(config_path, pool),
                "pool": {"members": 2, "draws": [draws.copy()]}}
        self.fixture["cases"].append(case)
        bench.validate_fixture(self.fixture, self.root)
        case["pool"]["draws"][0][0] = "member-01"
        with self.assertRaisesRegex(bench.BenchError, "differs from the pinned roster and draws"):
            bench.validate_fixture(self.fixture, self.root)
        case["pool"]["draws"][0][0] = draws[0]
        pool["iterations"][0]["episodes"][0]["episode"]["seed"] += 1
        case["config"] = publish(config_path, pool)
        with self.assertRaisesRegex(bench.BenchError, "differs from the pinned roster and draws"):
            bench.validate_fixture(self.fixture, self.root)
        Path(member_pins[0]["path"]).write_text("{}", encoding="utf-8")
        with self.assertRaisesRegex(bench.BenchError, "pool fixture pin changed"):
            bench.validate_fixture(self.fixture, self.root)


class PlanAndRuleTest(unittest.TestCase):
    def test_the_plan_runs_warm_ups_then_balanced_blocks_then_cold_resumes(self):
        plan = bench.plan_samples(["fresh", "warm"], blocks=2, warmup_runs=1, cold_resume=True)
        fresh = [(p["kind"], p["arm_letter"], p["position"]) for p in plan if p["case"] == "fresh"]
        self.assertEqual(fresh, [
            ("warmup", "A", "warmup1"), ("warmup", "B", "warmup1"),
            ("timed", "A", "A1"), ("timed", "B", "B1"), ("timed", "B", "B2"), ("timed", "A", "A2"),
            ("timed", "A", "A1"), ("timed", "B", "B1"), ("timed", "B", "B2"), ("timed", "A", "A2"),
            ("cold_resume", "A", "cold"), ("cold_resume", "B", "cold")])
        self.assertEqual([p["ordinal"] for p in plan], list(range(len(plan))))
        self.assertEqual(plan[len(fresh)]["case"], "warm")

    def test_the_rule_reports_inconclusive_unless_the_effect_exceeds_the_spread(self):
        base, fast = [10.0, 10.2, 10.1, 10.3], [8.0, 8.1, 8.05, 8.2]
        blocks = [([10.0, 10.3], [8.0, 8.1]), ([10.2, 10.1], [8.05, 8.2])]
        self.assertEqual(bench.verdict(base, fast, blocks, True)["verdict"], "improvement")
        swapped = [(b, a) for a, b in blocks]
        self.assertEqual(bench.verdict(fast, base, swapped, True)["verdict"], "regression")
        self.assertEqual(bench.verdict(base, fast, blocks, False)["verdict"], "regression")
        noisy = [9.0, 11.0, 10.0, 10.5]
        noisy_blocks = [([10.0, 10.3], [9.0, 11.0]), ([10.2, 10.1], [10.0, 10.5])]
        result = bench.verdict(base, noisy, noisy_blocks, True)
        self.assertEqual(result["verdict"], "inconclusive")
        self.assertIn("spread", result["reason"])
        # One block cannot show that the direction repeats: an A/A probe with
        # a concurrent build once measured a 12% "effect" this way.
        self.assertEqual(bench.verdict(base[:2], fast[:2], blocks[:1], True)["reason"],
                         "fewer than two complete A-B-B-A blocks")
        disagree = [([10.0, 10.0], [9.0, 9.0]), ([9.0, 9.0], [10.0, 10.0])]
        self.assertEqual(bench.verdict([10.0] * 4, [9.0] * 4, disagree, True)["reason"],
                         "A-B-B-A blocks disagree in direction")
        self.assertEqual(bench.verdict([10.0], [9.0], [], True)["reason"],
                         "fewer than two samples per arm")

    def test_peak_rss_units_follow_the_platform(self):
        self.assertEqual(bench.max_rss_mib(2048, "linux"), 2.0)
        self.assertEqual(bench.max_rss_mib(2 << 20, "darwin"), 2.0)

    def test_a_windows_verbatim_path_compares_as_its_ordinary_form(self):
        # Rust's canonicalize returns \\?\C:\... on Windows; the driver builds C:\....
        self.assertEqual(bench.plain_path("\\\\?\\C:\\f\\work", windows=True), "C:\\f\\work")
        self.assertEqual(bench.plain_path("\\\\?\\UNC\\host\\share\\f", windows=True),
                         "\\\\host\\share\\f")
        self.assertEqual(bench.plain_path("\\\\?\\C:\\f", windows=False), "\\\\?\\C:\\f")
        self.assertEqual(bench.plain_path("/tmp/f", windows=True), "/tmp/f")
        if os.name == "nt":
            root = Path(tempfile.gettempdir()).resolve()
            verbatim = "\\\\?\\" + str(root)
            self.assertTrue(bench.matches_fixture_path(verbatim + "\\work", root / "work"))
            self.assertEqual(bench.map_pin(verbatim + "\\run\\a.json", str(root / "run")), "a.json")


class RunProcessTest(unittest.TestCase):
    """The process timer: wait4 on Linux and macOS, a job object on Windows."""

    def setUp(self):
        self.temp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.temp, ignore_errors=True)

    def run_python(self, source: str, timeout=None) -> dict:
        # A virtual environment's python.exe on Windows is a launcher that runs the
        # base interpreter as its child, and the peak working set is the started
        # process's own, so start the base interpreter itself there.
        python = getattr(sys, "_base_executable", None) if os.name == "nt" else None
        return bench.run_process([python or sys.executable, "-c", source], dict(os.environ),
                                 self.temp / "stdout.txt", self.temp / "stderr.txt", timeout)

    def test_a_run_reports_its_exit_code_cpu_time_and_peak_memory(self):
        result = self.run_python(
            "import sys, time\n"
            "data = b'x' * (96 << 20)\n"
            "end = time.process_time() + 0.3\n"
            "while time.process_time() < end:\n"
            "    pass\n"
            "sys.stdout.write('done')\n"
            "sys.exit(7)")
        self.assertEqual(result["exit_code"], 7)
        self.assertFalse(result["timed_out"])
        self.assertGreater(result["user_seconds"] + result["sys_seconds"], 0.2)
        self.assertGreater(result["wall_seconds"], 0.2)
        self.assertGreater(result["max_rss_mib"], 90, result)
        if os.name == "nt":
            self.assertGreaterEqual(result["peak_commit_mib"], 90, result)
            self.assertGreaterEqual(result["job_processes"], 1, result)
        self.assertEqual((self.temp / "stdout.txt").read_text(), "done")

    def test_a_timeout_ends_the_whole_process_tree(self):
        started, survived = self.temp / "started", self.temp / "survived"
        child = (f"import pathlib, time; pathlib.Path({str(started)!r}).touch(); "
                 f"time.sleep(3); pathlib.Path({str(survived)!r}).touch()")
        result = self.run_python(
            "import pathlib, subprocess, sys, time\n"
            f"subprocess.Popen([sys.executable, '-c', {child!r}])\n"
            f"while not pathlib.Path({str(started)!r}).exists():\n"
            "    time.sleep(0.05)\n"
            "time.sleep(60)", timeout=2.0)
        self.assertTrue(result["timed_out"])
        self.assertNotEqual(result["exit_code"], 0)
        self.assertLess(result["wall_seconds"], 30)
        self.assertTrue(started.exists(), "the child started before the timeout")
        time.sleep(3.5)
        self.assertFalse(survived.exists(), "the timeout also ended the child")


class TreeComparisonTest(unittest.TestCase):
    def compare_timing_prefix(self, left_semantic, right_semantic):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            left, right = root / "reference", root / "sample"
            for tree, time_value, semantic in ((left, 1, left_semantic), (right, 2, right_semantic)):
                tree.mkdir()
                fields = {f"phase_{i:05d}_seconds": time_value for i in range(bench.COLLECTED_DIFFERENCES)}
                fields["zzz_semantic"] = semantic
                (tree / "receipt.json").write_text(json.dumps(fields), encoding="utf-8")
            comparison = bench.TreeComparison(left, right, prefix="run", across_builds=False)
            return comparison.file("receipt.json"), comparison.summary()

    def test_timing_prefix_cannot_hide_later_semantic_difference(self):
        file_result, summary = self.compare_timing_prefix("before", "after")
        self.assertEqual(file_result["status"], "mismatch")
        self.assertTrue(file_result["truncated"])
        self.assertIn("JSON difference limit exceeded", file_result["differences"])
        self.assertEqual(file_result["classes"], {"timing": bench.COLLECTED_DIFFERENCES})
        self.assertEqual(summary["status"], "mismatch")
        self.assertEqual(summary["accounted_files"], [])

    def test_exactly_the_limit_of_fully_classified_differences_is_accounted(self):
        file_result, summary = self.compare_timing_prefix("same", "same")
        self.assertEqual(file_result, {"status": "accounted", "classes": {"timing": bench.COLLECTED_DIFFERENCES}})
        self.assertEqual(summary["status"], "equal_up_to_accounted_fields")

    ENGINE = {"schema": "mtg-kernel-engine-identity/v1", "git_commit": "bbbb",
              "tracked_tree_sha256": "bbbbbbbb", "git_clean": True, "rules_version": 1}

    def compare_file(self, relative, left_value, right_value, across_builds=True):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for tree, value in ((root / "reference", left_value), (root / "sample", right_value)):
                (tree / relative).parent.mkdir(parents=True)
                (tree / relative).write_text(json.dumps(value), encoding="utf-8")
            comparison = bench.TreeComparison(root / "reference", root / "sample", prefix="run",
                                              across_builds=across_builds)
            return comparison.file(relative)

    def test_an_engine_identity_only_one_build_records_is_provenance(self):
        # mtg-kernel#921: a build from before engine identities were recorded
        # against one from after, in both completion records, either way round.
        before = {"iteration": 0, "output_identity": {"state_sha256": "s"}}
        after = {**before, "engine": self.ENGINE}
        for relative in ("iterations/000000/complete.json", "completion.json"):
            for left, right in ((before, after), (after, before)):
                self.assertEqual(self.compare_file(relative, left, right),
                                 {"status": "accounted", "classes": {"provenance": 1}}, relative)
        # Two builds that both record one compare it field by field: build
        # provenance is accepted, a rules version is not.
        other = {**after, "engine": {**self.ENGINE, "git_commit": "cccc", "git_clean": False}}
        self.assertEqual(self.compare_file("completion.json", after, other),
                         {"status": "accounted", "classes": {"provenance": 2}})
        rules = {**after, "engine": {**self.ENGINE, "rules_version": 2}}
        result = self.compare_file("completion.json", after, rules)
        self.assertEqual(result["status"], "mismatch")
        self.assertEqual(result["differences"], ["engine/rules_version (value)"])

    def test_an_engine_member_is_provenance_only_where_the_trainer_records_it(self):
        before = {"iteration": 0}
        after = {**before, "engine": self.ENGINE}
        mismatch = lambda *args, **kwargs: self.assertEqual(
            self.compare_file(*args, **kwargs)["status"], "mismatch", args)
        # Within one build, an engine member present on one side only.
        mismatch("completion.json", before, after, across_builds=False)
        # In any other run file, or nested below the top level.
        mismatch("iterations/000000/attempt-000000/update/update.json", before, after)
        mismatch("run.json", before, after)
        mismatch("completion.json", {"output_identity": {}},
                 {"output_identity": {"engine": self.ENGINE}})
        # Something else under that name.
        mismatch("completion.json", before, {**before, "engine": "bbbb"})
        mismatch("completion.json", before, {**before, "engine": {**self.ENGINE, "schema": "x"}})


@unittest.skipUnless(hasattr(os, "wait4") or os.name == "nt", "the driver times runs with wait4 or a job object")
class DriverTest(unittest.TestCase):
    def setUp(self):
        self.temp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.temp, ignore_errors=True)
        self.binary = executable(self.temp, "native_run", FAKE_BINARY)
        self.fixture = self.temp / "fixture"
        make_fixture(self.fixture)
        self.out = self.temp / "out"

    def bench(self, *extra, baseline=None, candidate=None):
        argv = ["run", "--fixture", str(self.fixture), "--out", str(self.out),
                "--baseline", baseline or f"main={self.binary}",
                "--candidate", candidate or f"branch={self.binary}",
                "--arm-env", "branch:FAKE_GIT_COMMIT=bbbb", *extra]
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()) as errors:
            code = bench.main(argv)
        self.errors = errors.getvalue()
        return code

    def samples(self):
        return [json.loads(line) for line in (self.out / "samples.jsonl").read_text().splitlines()]

    def test_two_builds_of_the_same_run_match_up_to_timing_and_provenance(self):
        code = self.bench("--warmup-runs", "1", "--cold-resume", "--label", "unit")
        self.assertEqual(code, 0, self.errors)
        samples = self.samples()
        self.assertEqual(len(samples), 2 * (2 + 4 + 2))
        self.assertTrue(all(s["ok"] for s in samples))
        self.assertFalse((self.fixture / "work" / "fresh" / "run").exists(), "runs are moved out")
        by_case = {case: [s for s in samples if s["case"] == case] for case in ("fresh", "warm")}
        for case, rows in by_case.items():
            self.assertNotIn("parity", rows[0], "the first sample is the reference")
            for sample in rows[1:]:
                parity = sample["parity"]
                self.assertEqual(parity["status"], "equal_up_to_accounted_fields", (case, parity))
                self.assertTrue(parity["boundaries_equal"])
                self.assertEqual(parity["boundaries"], 2)
                classes = {f["file"]: f["classes"] for f in parity["accounted_files"]}
                self.assertEqual(classes["iterations/000000/attempt-000000/update/update.json"],
                                 {"timing": 3})
                self.assertEqual(classes["iterations/000000/complete.json"], {"pin": 2})
                self.assertIn("pin", classes["completion.json"])
                across = sample["arm"] != rows[0]["arm"]
                self.assertEqual(parity["across_builds"], across)
                self.assertEqual("run.json" in classes, across)
                if across:
                    self.assertEqual(classes["run.json"], {"provenance": 2})
        cold = [s for s in samples if s["kind"] == "cold_resume"]
        self.assertEqual([s["first_process_completed"] for s in cold], [1] * 4)
        self.assertTrue(all(len(s["processes"]) == 2 for s in cold))
        self.assertTrue(all(s["newly_completed_iterations"] == 1 for s in cold))
        timed = [s for s in samples if s["kind"] == "timed"]
        self.assertEqual([s["position"] for s in timed[:4]], ["A1", "B1", "B2", "A2"])
        self.assertTrue(all(s["durable_completed_iterations"] == 2 for s in timed))
        self.assertTrue(all(s["diagnostics"]["lines"] == 2 for s in timed))
        self.assertAlmostEqual(timed[0]["metrics"]["scheduler.iteration_wall_seconds"], 0.02)
        self.assertIn("receipts.checkpoint_io_seconds", timed[0]["metrics"])
        rates = ("games_per_second", "learner_physical_decisions_per_second",
                 "learner_policy_substeps_per_second")
        for sample in samples:
            # The first process of a cold resume already completed iteration 0.
            counts = (3, 6, 11) if sample["kind"] == "cold_resume" else (5, 10, 18)
            start = 1 if sample["kind"] == "cold_resume" else 0
            self.assertEqual(sample["metrics"]["receipts.checkpoint_io_seconds"], sum(
                r["checkpoint_io_seconds"] for r in sample["iteration_receipts"][start:]))
            wall = sample["processes"][-1]["wall_seconds"]
            for name, count in zip(rates, counts):
                self.assertAlmostEqual(sample["metrics"][name] * wall, count, msg=name)
        comparison = json.loads((self.out / "comparison.json").read_text())
        self.assertTrue(comparison["ok"])
        self.assertEqual(comparison["compared_by"]["sha256"], bench.sha256_file(Path(bench.__file__)))
        for case, result in comparison["cases"].items():
            for name in rates:
                metric = result["metrics"][name]
                self.assertIs(metric["lower_is_better"], False)
                for letter, arm in (("A", "baseline"), ("B", "candidate")):
                    expected = [s["metrics"][name] for s in timed
                                if s["case"] == case and s["arm_letter"] == letter]
                    self.assertEqual(metric[arm]["samples"], expected)
        fresh = comparison["cases"]["fresh"]
        self.assertEqual(fresh["timed_samples"], {"main": 2, "branch": 2})
        self.assertIn(fresh["metrics"]["wall_seconds"]["verdict"],
                      ("inconclusive", "improvement", "regression"))
        self.assertEqual(fresh["metrics"]["wall_seconds"]["baseline"]["n"], 2)
        self.assertEqual(len(fresh["metrics"]["wall_seconds"]["block_ratios"]), 1)
        counters = fresh["counters"]["branch"]
        self.assertEqual(counters["counts"], {"loaded_source": {"total": {"cache_lookups": 6}}})
        self.assertTrue(counters["equal_across_samples"], "timing leaves are not compared")
        self.assertIn("loaded_source/total/scoped_nanos", counters["timing_medians"])
        self.assertEqual([c["status"] for c in fresh["cold_resume"]],
                         ["equal_up_to_accounted_fields"] * 2)
        manifest = json.loads((self.out / "bench.json").read_text())
        self.assertEqual(manifest["status"], "complete")
        self.assertEqual(manifest["arms"]["candidate"]["env"], {"FAKE_GIT_COMMIT": "bbbb"})
        self.assertEqual(manifest["arms"]["baseline"]["sha256"], bench.sha256_file(self.binary))
        self.assertEqual(manifest["outputs"]["samples.jsonl"],
                         bench.sha256_file(self.out / "samples.jsonl"))
        self.assertEqual(len(manifest["plan"]), len(samples))
        self.assertTrue(manifest["binaries_unchanged"])
        # compare recomputes the same comparison from the retained samples.
        before = comparison["cases"]
        with redirect_stdout(StringIO()):
            self.assertEqual(bench.main(["compare", "--out", str(self.out)]), 0)
        self.assertEqual(json.loads((self.out / "comparison.json").read_text())["cases"], before)
        # receipt keeps every sample as one row, with the outputs' pins and the verdicts.
        receipt = self.temp / "receipt.json"
        with redirect_stdout(StringIO()):
            self.assertEqual(bench.main(["receipt", "--run", f"smoke={self.out}",
                                         "--write", str(receipt)]), 0)
        smoke = json.loads(receipt.read_text())["runs"]["smoke"]
        self.assertEqual(len(smoke["samples"]), len(samples))
        for sample, values in zip(samples, smoke["samples"]):
            compact = dict(zip(smoke["sample_columns"], values))
            for name in (*rates, "receipts.checkpoint_io_seconds"):
                self.assertEqual(compact[name], bench.compact(sample["metrics"][name]))
        row = dict(zip(smoke["sample_columns"], smoke["samples"][2]))
        self.assertEqual((row["kind"], row["position"]), ("timed", "A1"))
        self.assertEqual(row["parity"], "equal_up_to_accounted_fields")
        self.assertIn("timing", row["accounted"])
        self.assertEqual(smoke["outputs_sha256"]["samples.jsonl"],
                         bench.sha256_file(self.out / "samples.jsonl"))
        self.assertEqual(smoke["cases"]["fresh"]["counters"]["branch"]["counts"],
                         counters["counts"])
        self.assertIn("wall_seconds", [r[0] for r in smoke["cases"]["fresh"]["verdicts"]])
        with open(self.out / "samples.jsonl", "a") as handle:
            handle.write("{}\n")
        with redirect_stderr(StringIO()):
            self.assertEqual(bench.main(["compare", "--out", str(self.out)]), 2)
            self.assertEqual(bench.main(["receipt", "--run", f"smoke={self.out}",
                                         "--write", str(receipt)]), 2)

    def test_a_build_from_before_engine_identities_matches_one_from_after(self):
        # mtg-kernel#921 added `engine` to complete.json and completion.json,
        # which changes complete.json's pin inside completion.json. A baseline
        # built before it and a candidate built after it, with identical
        # training outputs, still pass parity; both records and the pins are
        # accounted for, not listed as mismatches.
        code = self.bench("--warmup-runs", "0", "--cold-resume",
                          "--arm-env", "branch:FAKE_RULES_VERSION=1")
        self.assertEqual(code, 0, self.errors)
        samples = self.samples()
        for case in ("fresh", "warm"):
            rows = [s for s in samples if s["case"] == case]
            self.assertEqual(rows[0]["arm"], "main", "the reference records no engine")
            across = [s for s in rows[1:] if s["arm"] == "branch"]
            self.assertEqual(len(across), 3)
            for sample in across:
                parity = sample["parity"]
                self.assertEqual(parity["status"], "equal_up_to_accounted_fields", (case, parity))
                self.assertTrue(parity["boundaries_equal"])
                classes = {f["file"]: f["classes"] for f in parity["accounted_files"]}
                for index in range(2):
                    self.assertEqual(classes[f"iterations/{index:06d}/complete.json"],
                                     {"pin": 2, "provenance": 1})
                self.assertEqual(classes["completion.json"], {"pin": 2, "provenance": 1})
        comparison = json.loads((self.out / "comparison.json").read_text())
        self.assertTrue(comparison["ok"])
        self.assertTrue(all(c["parity_ok"] for c in comparison["cases"].values()))

        # Identical training outputs are still required, and two builds that
        # both record engines with different rules versions do not match.
        for extra in (("--arm-env", "branch:FAKE_STATE_SHIFT=1"),
                      ("--arm-env", "main:FAKE_RULES_VERSION=1",
                       "--arm-env", "branch:FAKE_RULES_VERSION=2")):
            shutil.rmtree(self.out)
            code = self.bench("--warmup-runs", "0", "--cases", "fresh",
                              "--arm-env", "branch:FAKE_RULES_VERSION=1", *extra)
            self.assertEqual(code, 1, extra)
            branch = [s for s in self.samples() if s["arm"] == "branch"]
            self.assertTrue(all(s["parity"]["status"] == "mismatch" for s in branch), extra)

    def test_a_changed_state_or_a_failed_sample_fails_the_comparison(self):
        code = self.bench("--warmup-runs", "0", "--cases", "fresh",
                          "--keep-runs", "reference", "--arm-env", "branch:FAKE_STATE_SHIFT=1")
        self.assertEqual(code, 1)
        samples = self.samples()
        branch = [s for s in samples if s["arm"] == "branch"]
        for sample in branch:
            parity = sample["parity"]
            self.assertEqual(parity["status"], "mismatch")
            self.assertTrue(set(bench.WORK_RATES.values()).isdisjoint(sample["metrics"]))
            self.assertFalse(parity["boundaries_equal"])
            mismatched = {f["file"] for f in parity["mismatched_files"]}
            checkpoint = "iterations/000000/attempt-000000/update/checkpoint.json"
            self.assertIn(checkpoint, mismatched)
            self.assertTrue((self.out / sample["run_directory"] / checkpoint).is_file())
            self.assertFalse(sample.get("run_pruned", False))
        main = [s for s in samples if s["arm"] == "main"]
        self.assertEqual(main[1]["parity"]["status"], "equal_up_to_accounted_fields")
        self.assertTrue(main[1]["run_pruned"])
        self.assertFalse((self.out / main[1]["run_directory"]).exists())
        comparison = json.loads((self.out / "comparison.json").read_text())
        self.assertFalse(comparison["cases"]["fresh"]["parity_ok"])

        shutil.rmtree(self.out)
        code = self.bench("--warmup-runs", "0", "--cases", "fresh", "--arm-env", "branch:FAKE_EXIT_AT=1")
        self.assertEqual(code, 1)
        failed = [s for s in self.samples() if not s["ok"]]
        self.assertEqual([s["arm"] for s in failed], ["branch", "branch"])
        self.assertEqual(failed[0]["error"], "exit code 3")
        self.assertEqual(failed[0]["metrics"], {})
        self.assertEqual(failed[0]["durable_completed_iterations"], 1, "the published prefix is kept")
        comparison = json.loads((self.out / "comparison.json").read_text())
        self.assertEqual(len(comparison["cases"]["fresh"]["failures"]), 2)
        self.assertEqual(comparison["cases"]["fresh"]["metrics"]["wall_seconds"]["verdict"],
                         "inconclusive")

    def test_reference_retention_prunes_every_other_run_tree(self):
        self.assertEqual(self.bench("--warmup-runs", "0", "--cases", "fresh",
                                    "--keep-runs", "reference"), 0, self.errors)
        samples = self.samples()
        kept = [s for s in samples if (self.out / s["run_directory"]).exists()]
        self.assertEqual([s["ordinal"] for s in kept], [0])
        self.assertTrue(all(s.get("run_pruned") for s in samples[1:]))
        self.assertTrue(all(s["parity"]["status"] == "equal_up_to_accounted_fields"
                            for s in samples[1:]))

        # Emulate an older v1 sample with timings alone, plus a pruned sample
        # with a stale derived metric. Neither may borrow the reference tree.
        for row in samples[0]["iteration_receipts"]:
            for field in (*bench.WORK_RATES, "checkpoint"):
                row.pop(field)
        for name in bench.WORK_RATES.values():
            samples[0]["metrics"].pop(name)
        expected = samples[1]["metrics"]["games_per_second"]
        samples[1]["metrics"]["games_per_second"] = 1e9
        path = self.out / "samples.jsonl"
        path.write_text("".join(json.dumps(s) + "\n" for s in samples), encoding="utf-8")
        manifest = bench.read_json(self.out / "bench.json")
        manifest["outputs"]["samples.jsonl"] = digest = bench.sha256_file(path)
        bench.write_json(self.out / "bench.json", manifest)
        with redirect_stdout(StringIO()):
            self.assertEqual(bench.main(["compare", "--out", str(self.out)]), 0)
        self.assertEqual(bench.sha256_file(path), digest)
        comparison = bench.read_json(self.out / "comparison.json")["cases"]["fresh"]
        self.assertEqual(comparison["metrics"]["games_per_second"]["baseline"]["n"], 1)
        self.assertEqual(comparison["metrics"]["wall_seconds"]["baseline"]["n"], 2)
        result = bench.receipt_run(self.out)
        col = result["sample_columns"].index("games_per_second")
        self.assertIsNone(result["samples"][0][col])
        self.assertEqual(result["samples"][1][col], bench.compact(expected))

    def test_flat_v4_plan_requires_one_binary_and_shared_environment(self):
        other = self.temp / ("other" + self.binary.suffix)
        shutil.copy2(self.binary, other)
        alias = self.fixture / ".." / self.binary.name
        args = ["run", "--fixture", str(self.fixture), "--out", str(self.out),
                "--flat-v4-json", "--plan-only", "--env", "COMMON=1",
                "--baseline", f"main={self.binary}", "--candidate"]
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            self.assertEqual(bench.main([*args, f"branch={alias}"]), 0)
            for invalid in ([f"branch={other}"], [f"main={alias}"],
                            [f"branch={alias}", "--arm-env", "main:EXTRA=1"],
                            [f"branch={alias}", "--arm-env", "branch:EXTRA=1"]):
                with self.subTest(invalid=invalid):
                    self.assertEqual(bench.main([*args, *invalid]), 2)

    def test_flat_v4_driver_keeps_witnesses_and_refuses_arm_drift(self):
        def execute(command, env, stdout, stderr, timeout):
            mode = command[command.index("--fixture-flat-v4") + 1]
            if "--max-new-iterations" in command:
                n = 12
            elif (stdout.parent / "stdout-first.jsonl").exists():
                n = 18
            else:
                n = 30
            if mode == "json" and drift == "count":
                n += 1
            if mode == "json" and drift == "provenance":
                env = dict(env, FAKE_GIT_COMMIT="different")
            return fake_process(command, env, stdout, {
                "schema": "mtg-kernel-fixture-flat-v4/v1", "mode": mode,
                "recorded": n, "scored": n, "round_trips": n if mode == "json" else 0})

        for drift in ("none", "count", "provenance"):
            out = self.out / drift
            with (self.subTest(drift=drift), patch.object(bench, "run_process", side_effect=execute),
                  redirect_stdout(StringIO())):
                code = bench.main(["run", "--fixture", str(self.fixture), "--out", str(out),
                                   "--baseline", f"a={self.binary}", "--candidate", f"b={self.binary}",
                                   "--cases", "fresh", "--warmup-runs", "0", "--cold-resume",
                                   "--keep-runs", "reference", "--flat-v4-json"])
                self.assertEqual(code, 0 if drift == "none" else 1)
                self.assertEqual(bench.main(["compare", "--out", str(out)]), code)
                receipt = bench.receipt_run(out)
                self.assertEqual(receipt["ok"], drift == "none")
                col = receipt["sample_columns"].index("fixture_flat_v4")
                witnesses = [row[col] for row in receipt["samples"]]
                self.assertEqual([row[0]["mode"] for row in witnesses],
                                 ["direct", "json", "json", "direct", "direct", "json"])
                if drift == "none":
                    self.assertEqual([w["round_trips"] for w in witnesses[-1]], [12, 18])

    def test_the_driver_refuses_unsafe_or_ambiguous_requests(self):
        self.out.mkdir()
        (self.out / "stale").write_text("x")
        self.assertEqual(self.bench(), 2)
        self.assertIn("absent or an empty directory", self.errors)
        shutil.rmtree(self.out)
        leftover = self.fixture / "work" / "fresh" / "run"
        leftover.mkdir(parents=True)
        self.assertEqual(self.bench(), 2)
        self.assertIn("interrupted", self.errors)
        shutil.rmtree(leftover)
        self.assertEqual(self.bench("--cases", "pool"), 2)
        self.assertIn("unknown case", self.errors)
        self.assertEqual(self.bench("--env", f"{bench.DIAGNOSTICS_ENV}=/x"), 2)
        self.assertEqual(self.bench(candidate=f"main={self.binary}"), 2)
        config = self.fixture / "cases" / "fresh" / "config.json"
        config.write_text(config.read_text() + " ")
        self.assertEqual(self.bench(), 2)
        self.assertIn("changed since generation", self.errors)

    def test_generate_runs_the_ignored_entry_point_and_records_it(self):
        generator = executable(self.temp, "mtg_kernel_lib_tests", FAKE_GENERATOR)
        root = self.temp / "generated"
        with redirect_stdout(StringIO()):
            code = bench.main(["generate", "--root", str(root), "--seed", "7",
                               "--pool-members", "2,18", "--test-binary", str(generator)])
        self.assertEqual(code, 0)
        record = json.loads((root / "generate" / "generate.json").read_text())
        self.assertEqual(record["settings"]["MTG_NATIVE_FIXTURE_SEED"], "7")
        self.assertEqual(record["settings"]["MTG_NATIVE_FIXTURE_WARMUP_UPDATES"], "2")
        self.assertEqual(record["settings"]["MTG_NATIVE_FIXTURE_POOL_MEMBERS"], "2,18")
        self.assertEqual(record["fixture_sha256"], bench.sha256_file(root / "fixture.json"))
        self.assertEqual(record["test_binary"]["sha256"], bench.sha256_file(generator))
        self.assertIn(bench.GENERATOR_TEST, record["command"])
        with redirect_stderr(StringIO()):
            self.assertEqual(bench.main(["generate", "--root", str(root),
                                         "--test-binary", str(generator)]), 2, "nonempty root")


if __name__ == "__main__":
    unittest.main()
