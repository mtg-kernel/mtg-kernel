"""No native, GPU or training work. Exercise real files, containment and admission."""

from copy import deepcopy
import json
from pathlib import Path
from queue import Queue
import subprocess
import sys
import tempfile
from threading import Thread
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_paired_ppo_v1 as study
from paper_supervisor_v1 import control, guards, process, worker
from paper_supervisor_v1.common import WIDTHS, digest, endpoint, supervisor_digest
from paper_supervisor_v1.study import EnvironmentalVoid


def pair():
    seed = study.TRAINING_SEEDS[0]
    result = []
    for arm in study.ARMS:
        row = dict(training_seed=seed, initialization_seed=seed, arm=arm,
                   initial_parameters_sha256=digest(arm), regenerated_parameters_sha256=digest(arm))
        if arm == "entities":
            row["entity_embedding_seed"] = seed
        result.append(row)
    return result


def proof():
    rows = [dict(arm=arm, menus=256, collection_ns=50, learner_bytes=300,
                 packet_sha256=digest(arm), samples=[
                     dict(width=n, inference_ns=500 - n, update_ns=10, io_ns=1, max_abs_error=0,
                          update_sha256=digest([arm])) for n in WIDTHS]) for arm in study.ARMS]
    runtime = dict(supervisor=supervisor_digest(), deterministic=True, warn_only=False, tf32=False,
                   intra=1, inter=1, attention="math", precision="highest", workspace=":4096:8")
    return dict(manifest_sha256=digest(0), machine={"gpu": "X"}, measurements=[rows, deepcopy(rows)],
                runtime=runtime, starts=pair())


class Supervisor(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_two_cold_passes_all_widths_both_arms(self):
        def choose(data):
            return control.admit(data, digest(0), {"gpu": "X"}, False)

        self.assertEqual(choose(proof()), 256)
        for mutate in (
                lambda p: p["measurements"].pop(),
                lambda p: p["measurements"][0][1]["samples"].pop(),
                lambda p: p["measurements"][0][1]["samples"][2].update(update_sha256=digest(7)),
                lambda p: p["measurements"][1][0].update(packet_sha256=digest(2)),
                lambda p: p["runtime"].update(warn_only=True),
                lambda p: p["runtime"].update(supervisor=digest(8)),
                lambda p: p["machine"].update(gpu="Y"),
                lambda p: p["starts"][1].update(entity_embedding_seed=0),
                lambda p: p.update(manifest_sha256=digest(9))):
            data = proof()
            mutate(data)
            with self.assertRaises(ValueError):
                choose(data)

    def test_immutable_receipts_and_qualification_cost(self):
        path = self.root / "qualified.json"
        receipt = dict(status="qualified", games_per_arm=1620, checkpoints={k: digest(k) for k in study.ARMS},
                       machine={}, runtime={}, width=64, preflight_ms=1000)
        pin = control.publish(path, receipt)
        with self.assertRaises(FileExistsError):
            control.publish(path, {"status": "different"})
        plan = dict(qualification=path, qualification_sha256=pin, prior_preflight_ms=1000)
        self.assertEqual(control.checked_qualification(plan, {}, {}), 64)
        for delta, runtime in [({}, {"changed": True}), ({"prior_preflight_ms": 999}, {}),
                               ({"qualification_sha256": digest(0)}, {})]:
            with self.assertRaises(ValueError):
                control.checked_qualification(dict(plan, **delta), runtime, {})

    def test_allocator_limit_is_per_device_and_refuses_unknown_backends(self):
        cuda = unittest.mock.Mock()
        cuda.get_allocator_backend.return_value = "native"
        cuda.get_device_properties.return_value.total_memory = 8192 << 20
        self.assertEqual(worker.configure_allocator(cuda, "cuda:1", 3584)["limit_mib"], 3584)
        cuda.set_per_process_memory_fraction.assert_called_once_with(3584 / 8192, "cuda:1")
        for cap in (0, 8193):
            with self.assertRaisesRegex(ValueError, "budget"):
                worker.configure_allocator(cuda, "cuda:1", cap)
        cuda.get_allocator_backend.return_value = "other"
        with self.assertRaisesRegex(ValueError, "allocator"):
            worker.configure_allocator(cuda, "cuda:1", 3584)

    def test_recheck_preserves_original_qualification_width_inputs_and_charges(self):
        old = dict(scope="qualify", binary_sha256=digest(0), device="cuda:0", tensor_bytes=300,
                   disk_floor_bytes=20, memory_floor_bytes=20, min_gpu_free_mib=10,
                   max_output_bytes=400, max_job_ms=10000, max_total_ms=20000)
        pin = control.publish(self.root / "manifest.json", old)
        probe = dict(proof(), manifest_sha256=pin)
        prior = control.publish(self.root / "probe.json", probe)
        allocation = self.root / "allocation.json"
        source = control.publish(allocation, dict(probe_sha256=prior, manifest_sha256=pin,
                                                  machine=probe["machine"], width=256))
        control.publish(self.root / "charge-1.json", dict(mode="qualify", manifest_sha256=pin,
                                                         status="stopped", elapsed_ms=200))
        plan = dict(arm="entities", allocation=str(allocation), allocation_sha256=source, prior_preflight_ms=200)
        m = dict(old, recheck=plan, cuda_allocator_mib=3584)
        current = deepcopy(probe)
        current["runtime"].update(supervisor=digest("new"), allocator={"limit_mib": 3584})
        for batch in current["measurements"]:
            for row in batch:
                row["samples"][0]["inference_ns"] = 1
        self.assertEqual(control.width_choice(current["measurements"]), 1)
        self.assertEqual(control.recheck_width(m, current), 256)
        for mutate in (
                lambda r, p: r.update(scope="study"),
                lambda r, p: r["recheck"].update(prior_preflight_ms=199),
                lambda r, p: r.update(memory_floor_bytes=10),
                lambda r, p: r["recheck"].update(allocation_sha256=digest(4)),
                lambda r, p: p["starts"][1].update(training_seed=4),
                lambda r, p: p["machine"].update(gpu="Y"),
                lambda r, p: p["runtime"].update(trainer=digest(1)),
                lambda r, p: p["measurements"][0][1].update(packet_sha256=digest(8)),
                lambda r, p: p["measurements"][0][1]["samples"][0].update(update_sha256=digest(8))):
            damaged, receipt = deepcopy(m), deepcopy(current)
            mutate(damaged, receipt)
            with self.assertRaises(ValueError):
                control.recheck_width(damaged, receipt)
        control.publish(self.root / "entities-verified.json", {})
        with self.assertRaisesRegex(ValueError, "already verified"):
            control.recheck_width(m, current)

    def test_no_completion_if_replay_or_post_publication_check_fails(self):
        for failure in ("digest", "replay", "one-arm", "late", None):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory(dir=self.root) as root:
                c = object.__new__(control.Controller)
                c.root, c.starts = Path(root), pair()
                c.identity, c.width, c.probe_ms = digest(0), 256, 1
                c.manifest, c.runtime = {"max_job_ms": 10000}, {"binary": digest("trainer")}
                c.began = time.monotonic_ns()
                c.end = c.began + 10**10
                c.guard = unittest.mock.Mock(identity={}, min_memory=1, peak_bytes=100)
                jobs = []
                if failure in ("one-arm", "late"):
                    c.manifest["recheck"] = dict(arm="entities", allocation_sha256=digest(1))
                    c.earlier_ms = 200
                if failure == "late":
                    c.guard.side_effect = ValueError("resource reserve")

                def fake(label, timeout_ms, **request):
                    job = request["job"]
                    jobs.append((job["op"], job["ordinal"]))
                    index, seed = job["ordinal"], request["start"]["training_seed"]
                    path = endpoint(c.root, job, 1)
                    if job["op"] == "block":
                        pin = control.publish(path, job)
                    else:
                        pin = job["checkpoint"]
                    opt = dict(decisions=65, adam_step=4, shuffle_seeds=study.shuffle_seeds(seed, 1),
                               orders_sha256=digest(6))
                    if index:
                        opt.update(dropout_seed=study.dropout_seed(seed), rng_before_sha256=digest(7),
                                   rng_after_sha256=digest(8))
                        if failure == "digest":
                            path.write_bytes(b"torn")
                        if failure == "replay" and job["op"] == "replay":
                            opt["orders_sha256"] = digest(9)
                    return dict(runtime=c.runtime, result=dict(publication=dict(
                        block=1, games=1620, checkpoint=pin, optimizer=opt)))

                c.invoke = fake
                if failure == "one-arm":
                    result = c.qualify()
                    self.assertEqual(result["status"], "arm_verified")
                    self.assertEqual(set(result["checkpoints"]), {"entities"})
                    self.assertGreaterEqual(result["preflight_ms"], 201)
                    self.assertEqual(jobs, [("block", 1), ("replay", 1)])
                    self.assertFalse((c.root / "qualified.json").exists())
                    path = c.root / "recheck.json"
                    self.assertEqual(json.loads(path.read_bytes()), result)
                    with self.assertRaisesRegex(ValueError, "incomplete qualification"):
                        control.checked_qualification(dict(qualification=path,
                            qualification_sha256=control.sha256(path.read_bytes()).hexdigest()), c.runtime, {})
                elif failure:
                    with self.assertRaises(ValueError):
                        c.qualify()
                    self.assertFalse((c.root / "qualified.json").exists())
                    self.assertFalse((c.root / "recheck.json").exists())
                else:
                    self.assertEqual(c.qualify()["status"], "qualified")
                    self.assertEqual(jobs, [("block", 0), ("replay", 0), ("block", 1), ("replay", 1)])

    def test_guard_stops_on_commit_or_stop(self):
        stop = self.root / "pause.now"
        manifest = dict(stops=[str(stop)], memory_floor_bytes=100, disk_floor_bytes=0,
                        max_output_bytes=2048, device="cuda:0", min_gpu_free_mib=100)
        g = guards.Guard(manifest, self.root)
        with patch.object(guards, "resources", return_value=(1000, 100, 1, 2)):
            with self.assertRaisesRegex(ValueError, "memory or commit"):
                g()
        stop.touch()
        with self.assertRaisesRegex(ValueError, "stop"):
            g()

    def test_interruption_is_bound_to_one_active_study_job(self):
        job = dict(op="block", ordinal=0, attempt=0, block=4)
        request = dict(manifest=dict(scope="study", operator="op"), job=job, identity=digest(1))
        path = self.root / "incident.json"
        process.check_incident(path, request, self.root)
        control.publish(path, dict(operator="op", allocation_sha256=digest(1), incident="facility outage",
                                   job=[0, 0, 4]))
        with self.assertRaisesRegex(EnvironmentalVoid, "facility outage"):
            process.check_incident(path, request, self.root)
        for bad in (dict(request, identity=digest(2)), dict(request, job=dict(job, attempt=1)),
                    dict(request, manifest=dict(scope="qualify", operator="op"))):
            with self.assertRaises(ValueError):
                process.check_incident(path, bad, self.root)
        endpoint(self.root, job, 4).touch()
        with self.assertRaises(ValueError):
            process.check_incident(path, request, self.root)

    def test_tree_termination_includes_descendants(self):
        # The descendant holds the pipe until killed. EOF is the proof, with
        # no reliance on PID reuse or how long scheduling happened to take.
        script = ("import subprocess,sys;sys.stdin.buffer.read(1);"
                  f"sys.path.insert(0,{str(study.ROOT / 'python/tools')!r});"
                  "from paper_supervisor_v1.process import verify_containment;verify_containment();"
                  "subprocess.Popen([sys.executable,'-c','import time;print(42,flush=True);time.sleep(30)']);"
                  "import time;time.sleep(30)")
        messages = Queue()

        def read(pipe):
            with pipe:
                messages.put(pipe.readline().strip())
                messages.put(pipe.read(1))

        with process.contained([sys.executable, "-B", "-c", script], stdout=subprocess.PIPE) as proc:
            Thread(target=read, args=(proc.stdout,), daemon=True).start()
            proc.stdin.write(b"1")
            proc.stdin.close()
            self.assertEqual(messages.get(timeout=10), b"42")
        self.assertEqual(messages.get(timeout=5), b"")
        self.assertIsNotNone(proc.returncode)


if __name__ == "__main__":
    unittest.main()
