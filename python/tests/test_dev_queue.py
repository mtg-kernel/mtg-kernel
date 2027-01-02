"""Ordinary development queue. Never use a live registry, compiler lock or checkout."""
from __future__ import annotations

import atexit
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import unittest
import uuid
from contextlib import contextmanager
from dataclasses import asdict, replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

TOOLS = Path(__file__).resolve().parents[1] / "tools"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import dev_queue as queue
import dev_queue_cargo as cargo
import dev_queue_resources as resources
import host_slots_v1 as slots
from dev_queue_resources import Busy, Demand, MIB, Policy

# A Windows venv redirector has its own PID and keeps the initial directory
# open. Use the interpreter directly where the test depends on either property.
DIRECT_PYTHON = sys._base_executable if os.name == "nt" else sys.executable


def evidence(line):
    # Keep these platform-specific results in the tail of long CI shard logs.
    if os.environ.get("GITHUB_ACTIONS") == "true":
        atexit.register(print, line)
    else:
        print(line)


class QueueCase(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        env = patch.dict(os.environ, {slots.ROOT_ENV: str(self.root), slots.HOST_ENV: "DEVTEST",
                                      slots.POLL_ENV: "0.03"})
        env.start()
        self.addCleanup(env.stop)
        # Only the nested fixture's private namespace. The outer test runner
        # remains pinned to its real host claim throughout.
        for key in (slots.CLAIM_ENV, slots.CORES_ENV, "CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR",
                    "CARGO_BUILD_BUILD_DIR"):
            os.environ.pop(key, None)
        self.folder = self.root / "DEVTEST.slots"
        self.folder.mkdir()
        self.cpus = slots.current_affinity()
        slots.write_json(self.folder / "config.json", {"cores": slots.format_cores(self.cpus[:2])})
        self.lock = self.root / "compile.lock"
        self.cache = self.root / "cache"
        self.cache.mkdir()
        self.settings = {
            "version": 1, "ram_reserve_mib": 0, "commit_reserve_mib": 0, "build_jobs": 4,
            "volumes": {"work": {"path": str(self.root), "reserve_mib": 0}},
            "compiler_locks": [str(self.lock)], "cargo_cache": str(self.cache),
        }
        self.save_policy()
        self.job = Demand(128, 128, {"work": 16}, 0)

    def save_policy(self):
        slots.write_json(self.folder / "dev-queue.json", self.settings)

    def add(self, db, key, demand, active=False, lane="tools", born=None, digest=None):
        pid, birth = slots.self_identity()
        db.execute("INSERT INTO requests VALUES (?,?,?,?,?,?,?,?)",
                   (key, pid, birth if born is None else born, lane, "work", digest or queue.policy()[1],
                    json.dumps(asdict(demand)), active))

    def cpu(self, key, lane="tools", **kw):
        pid, creation = slots.self_identity()
        record = dict(schema=slots.SCHEMA, id=key, lane=lane, work_id="work", pid=pid, creation_time=creation,
                      cores=self.cpus[:1], deadline_mono=time.monotonic() + 60)
        record.update(kw)
        slots.write_json(self.folder / f"claim-{key}.json", record)

    def cli(self, *args, script="pass"):
        return [sys.executable, "-I", "-B", str(TOOLS / "dev_queue.py"),
                "--lane", "tools", "--work-id", "work", "--cores", "1",
                "--ram-mib", "128", "--commit-mib", "128", "--write-mib", "work=16",
                "--max-seconds", "15", *args, "--", sys.executable, "-I", "-B", "-c", script]

    def rows(self):
        with queue.transaction() as db:
            return [dict(row) for row in db.execute("SELECT * FROM requests")]


class ResourceTests(QueueCase):
    def test_reserves_and_cap_edges(self):
        self.settings.update(ram_reserve_mib=25, commit_reserve_mib=80)
        self.settings["volumes"]["work"]["reserve_mib"] = 50
        limits = Policy.load(self.settings)
        with patch.object(resources, "available_memory", return_value=(281, 336)), \
                patch.object(resources.shutil, "disk_usage", return_value=SimpleNamespace(free=82 * MIB)):
            limits.check(self.job, [self.job])
            for field, reason in (("ram_mib", "RAM"), ("commit_mib", "commit"), ("writes_mib", "disk work")):
                with self.subTest(field=field), self.assertRaisesRegex(Busy, reason):
                    limits.check(replace(self.job, **{field: {"work": 17} if field == "writes_mib" else 129}),
                                 [self.job])

    def test_disjoint_writes_and_zero_reserve(self):
        limits = Policy.load(self.settings)
        limits.volumes["cold"] = (self.root / "other", 1024)
        with patch.object(resources, "available_memory", return_value=(500, 500)), \
                patch.object(resources.shutil, "disk_usage", return_value=SimpleNamespace(free=16 * MIB)) as read:
            limits.check(self.job, [replace(self.job, writes_mib={"cold": 4})])
            read.assert_called_once_with(self.root)

    def test_malformed_missing_or_aliased_volumes_and_unknown_legacy(self):
        for data in ({"version": 2}, {"build_jobs": True}, {"ram_reserve_mib": -1}, {"legacy": {"tools": {}}},
                     {"extra": 1}, {"commit_reserve_mib": 1.1}, {"windows_rustc_memory": 1},
                     {"volumes": dict.fromkeys(("a", "b"), self.settings["volumes"]["work"])}):
            with self.subTest(data=data), self.assertRaises(ValueError):
                Policy.load({**self.settings, **data})
        with self.assertRaisesRegex(ValueError, "duplicate"):
            resources.decode('{"ram_mib": 1, "ram_mib": 2}')
        for job in (replace(self.job, writes_mib={}), replace(self.job, writes_mib={"missing": 0}),
                    replace(self.job, commit_mib=0), replace(self.job, ram_mib=False),
                    replace(self.job, build_jobs=5), replace(self.job, writes_mib={"work": -1})):
            with self.subTest(job=job), self.assertRaises(ValueError):
                job.validate(self.settings["volumes"])

    def test_compilers_targets_and_markers(self):
        limits = Policy.load(self.settings)
        build = replace(self.job, build_jobs=2, target="checkout1")
        other = replace(build, target="checkout2")
        with patch.object(resources, "available_memory", return_value=(1000, 1000)):
            limits.check(build, [other])
            with self.assertRaisesRegex(Busy, "target"):
                limits.check(build, [build])
            with self.assertRaisesRegex(Busy, "compiler"):
                limits.check(build, [replace(other, build_jobs=3)])
            self.lock.mkdir()
            limits.check(self.job, [build])
            with self.assertRaisesRegex(Busy, "external"):
                limits.check(build, [])
            self.assertTrue(self.lock.is_dir())
            with self.assertRaises(OSError):
                replace(limits, compiler_locks=(self.root / "missing" / "lock",)).check(build, [])

    def test_local_memory_probe(self):
        ram, commit = resources.available_memory()
        self.assertGreater(ram, 0)
        self.assertGreaterEqual(commit, 0)

    @unittest.skipUnless(os.name == "nt" and sys.maxsize > 2**32, "native Windows counters")
    def test_windows_private_bytes_from_live_worker(self):
        # Exercise real process handles, ancestry and private counters without
        # compiling anything. Only the idle helper's image name is simulated.
        command = [DIRECT_PYTHON, "-I", "-B", "-c",
                   "import sys; buf=bytearray(b'x')*(8*1024*1024); print('ready', flush=True); sys.stdin.buffer.read(1)"]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            try:
                self.assertEqual(child.stdout.readline().strip(), b"ready")
                pid, birth = slots.self_identity()
                claim = dict(pid=pid, creation_time=birth, state="running", cores=self.cpus,
                             background=False, deadline_mono=time.monotonic() + 10)
                original = slots.process_table

                def table():
                    procs = original()
                    self.assertEqual(procs[child.pid][0], pid)
                    procs[child.pid] = (pid, "rustc.exe")
                    return procs

                samples = []
                read_private = resources._private_memory

                def record(native, handle):
                    sample = read_private(native, handle)
                    samples.append(sample)
                    return sample

                # The ready line precedes the blocking read, which can still
                # fault pages. Allow the same worker to settle only after an
                # unstable sample or a probe spanning the 100 ms freshness limit.
                build = replace(self.job, build_jobs=1)
                with patch.object(slots, "process_table", side_effect=table), \
                        patch.object(resources, "_private_memory", record):
                    for attempt in range(1, 9):
                        if attempt > 1:
                            time.sleep(0.02)
                        samples.clear()
                        start = time.monotonic()
                        result = resources._with_compiler(claim, (pid,), build, (0, 0))
                        elapsed = time.monotonic() - start
                        if len(samples) != 3:
                            break
                        if len(set(samples)) != 1:
                            self.assertEqual(result, (0, 0), samples)
                        elif result != (0, 0) or elapsed < 0.1:
                            break
                if result == (0, 0):
                    # Older systems do not implement PROCESS_MEMORY_COUNTERS_EX2.
                    try:
                        resources._private_memory(slots, slots._GetCurrentProcess())
                    except OSError:
                        self.skipTest("no private working set counter")
                self.assertGreaterEqual(min(result), 4, f"{attempt=} {elapsed=} {samples=}")
                self.assertEqual(len(samples), 3)
                evidence(f"Windows private worker RAM and commit MiB {result}")
            finally:
                child.stdin.close()
                child.wait(timeout=10)


class CompilerMemoryTests(QueueCase):
    def setUp(self):
        super().setUp()
        self.build = Demand(24576, 24576, {"work": 64}, 1)
        self.peer = Demand(8192, 8192, {"work": 8}, 0)
        self.job = Demand(512, 768, {"work": 16}, 0)
        self.free = (75283, 82014)
        settings = dict(self.settings, ram_reserve_mib=57344, commit_reserve_mib=57344,
                        windows_rustc_memory=True)
        self.policy = Policy.load(settings)
        self.claim = dict(pid=10, creation_time=100, cores=[3], state="running",
                          background=False, deadline_mono=time.monotonic() + 60)
        self.owners = (10, 40)
        self.table = {10: (0, "python.exe"), 20: (10, "cargo.exe"), 30: (20, "rustc.exe")}
        self.usage = (19256 * MIB + 7, 20544 * MIB + 8, 1000)

        def affinity(handle, actual, system):
            actual._obj.value = 8
            return True

        self.native = SimpleNamespace(
            PROCESS_QUERY_LIMITED_INFORMATION=1, SYNCHRONIZE=2, WAIT_TIMEOUT=258,
            process_table=Mock(return_value=self.table), _OpenProcess=lambda mode, inherit, pid: pid,
            _CloseHandle=Mock(), _creation_of=lambda h: h * 10, _GetProcessAffinityMask=affinity,
            _WaitForSingleObject=lambda h, timeout: 258)
        self.memory = self.enterContext(patch.object(resources, "available_memory", return_value=self.free))
        self.sample = self.enterContext(patch.object(resources, "_private_memory", return_value=self.usage))

    def probe(self, claim=None, owners=None, build=None, free=None):
        return resources._sample_compiler(self.native, claim or self.claim, owners or self.owners,
                                          build or self.build, free or self.free)

    def check(self, **overrides):
        params = dict(job=self.job, active=[self.peer, self.build], build_claim=self.claim, owners=self.owners)
        self.policy.check(**{**params, **overrides})

    def test_opt_in_only_on_shortfall_with_one_active_build(self):
        with patch.object(resources, "_with_compiler", side_effect=self.probe) as adjust:
            self.memory.return_value = (100000, 100000)
            self.check()
            self.memory.return_value = self.free
            with self.assertRaisesRegex(Busy, "RAM"):
                replace(self.policy, windows_rustc_memory=False).check(
                    self.job, [self.peer, self.build], build_claim=self.claim, owners=self.owners)
            with self.assertRaisesRegex(Busy, "RAM"):
                self.check(build_claim=None)
            with self.assertRaisesRegex(Busy, "RAM"):
                self.check(active=[self.build, self.build])
            adjust.assert_not_called()
            self.check()
            adjust.assert_called_once_with(self.claim, self.owners, self.build, self.free)
            self.assertEqual(self.native._CloseHandle.call_count, 3)
            with patch.object(resources.shutil, "disk_usage", return_value=SimpleNamespace(free=87 * MIB)), \
                    self.assertRaisesRegex(Busy, "disk"):
                self.check()
            self.lock.mkdir()
            with self.assertRaisesRegex(Busy, "external compiler lock"):
                self.check(job=replace(self.job, build_jobs=1))

    def test_independent_ram_and_commit_use_lower_free_and_round_down(self):
        with patch.object(resources, "_with_compiler", side_effect=self.probe):
            self.sample.return_value = (15341 * MIB, 20544 * MIB, 1000)
            self.check()
            self.sample.return_value = (15341 * MIB - 1, 20544 * MIB, 1000)
            with self.assertRaisesRegex(Busy, "RAM"):
                self.check()
            self.sample.return_value = self.usage
            self.memory.side_effect = [self.free, (75283 - 3916, 82014), self.free]
            with self.assertRaisesRegex(Busy, "RAM"):
                self.check()
            self.memory.side_effect = [self.free, self.free, (75283, 82014 - 10391)]
            with self.assertRaisesRegex(Busy, "commit"):
                self.check()

    def test_untouched_commit_can_disappear_and_return_between_identical_samples(self):
        # A compiler holds 8 GiB privately resident. Another 1 GiB is untapped
        # commit during each process read, decommitted during both OS reads.
        # Recommit without touching a page leaves the fault count unchanged.
        gib = 1024
        self.memory.return_value = (100 * gib, 72 * gib)
        self.sample.return_value = (8 * gib * MIB, 9 * gib * MIB, 1000)
        newcomer = replace(self.job, ram_mib=gib, commit_mib=gib)
        with patch.object(resources, "_with_compiler", side_effect=self.probe):
            with self.assertRaisesRegex(Busy, "commit"):
                self.check(job=newcomer, active=[self.build])
            self.memory.return_value = (100 * gib, 73 * gib)
            self.check(job=newcomer, active=[self.build])

    def test_unusable_owners_and_paths_get_no_credit(self):
        for delta in (dict(background=True), dict(shared=True), dict(state="suspended"),
                      dict(draining=True), dict(deadline_mono=0), dict(deadline_mono=float("nan")),
                      dict(creation_time=101), dict(cores=[4])):
            with self.subTest(delta=delta):
                self.assertEqual(self.probe(claim=dict(self.claim, **delta)), self.free)
        for roots in ((10, 10), (10, 20), (10, 30), (40,)):
            self.assertEqual(self.probe(owners=roots), self.free)
        for table in ({}, {**self.table, 31: (20, "rustc.exe")}, {**self.table, 10: (20, "python.exe")},
                      {**self.table, 20: (40, "cargo.exe")}, {**self.table, 30: (20, "other.exe")}):
            with patch.object(self.native, "process_table", return_value=table):
                self.assertEqual(self.probe(), self.free)
        with patch.object(self.native, "process_table", side_effect=[self.table, {**self.table, 30: (10, "rustc.exe")}]):
            self.assertEqual(self.probe(), self.free)
        with patch.object(self.native, "_creation_of", side_effect=[100, 400, 300]):
            self.assertEqual(self.probe(), self.free)
        with patch.object(self.native, "_OpenProcess", side_effect=[10, None]):
            self.assertEqual(self.probe(), self.free)
        self.sample.assert_not_called()

    def test_exit_staleness_shrink_regrowth_and_overrun(self):
        ram, commit, faults = self.usage
        sibling = {**self.table, 31: (20, "rustc.exe")}
        with patch.object(self.native, "process_table", side_effect=[self.table, self.table, sibling]):
            self.assertEqual(self.probe(), self.free)
        self.assertEqual(self.sample.call_count, 3)
        for change in ((ram - 1, commit, faults), (ram, commit - 1, faults), (ram, commit, faults + 1)):
            self.sample.side_effect = [self.usage, change, self.usage]
            self.assertEqual(self.probe(), self.free)
        self.sample.side_effect = None
        for usage in ((24576 * MIB + 1, commit, faults), (ram, 24576 * MIB + 1, faults),
                      (ram, ram - 1, faults), (0, commit, faults)):
            self.sample.return_value = usage
            self.assertEqual(self.probe(), self.free)
        self.sample.return_value = self.usage
        with patch.object(self.native, "_WaitForSingleObject", side_effect=[258, 0]):
            self.assertEqual(self.probe(), self.free)
        with patch.object(resources.time, "monotonic", side_effect=[1, 2, 3]):
            self.assertEqual(self.probe(), self.free)
        with patch.object(resources.time, "monotonic", side_effect=[1, 2, 2.01]):
            self.assertEqual(self.probe(claim=dict(self.claim, deadline_mono=2.005)), self.free)

    def test_unsupported_or_denied_probe_falls_back(self):
        with patch.object(resources, "_sample_compiler", side_effect=OSError("denied")):
            self.assertEqual(resources._with_compiler(self.claim, self.owners, self.build, self.free), self.free)


class AdmissionTests(QueueCase):
    def setUp(self):
        super().setUp()
        # In-process tests model one CPU and intercept slots.run. The real
        # supervisor and actual affinity are exercised by ProcessTests.
        self.enterContext(patch.object(slots, "current_affinity", return_value=self.cpus[:1]))
        self.enterContext(patch.object(queue, "needs_supervisor", return_value=False))

    def test_dispatch_refuses_incompatible_inherited_affinity(self):
        key = uuid.uuid4().hex
        self.cpu(key)
        with queue.transaction() as db:
            self.add(db, key, self.job, active=True)
        with patch.dict(os.environ, {slots.CLAIM_ENV: key}), \
                patch.object(slots, "current_affinity", return_value=[self.cpus[0] + 1]), \
                patch.object(queue.subprocess, "Popen") as start, self.assertRaisesRegex(slots.Refused, "affinity"):
            queue.dispatch(key, queue.policy()[1], [], ["command"], False)
        start.assert_not_called()

    def test_simultaneous_cpu_grants_cannot_double_book(self):
        # Both CPU grants can exist before either on_claim callback runs.
        keys = [uuid.uuid4().hex for _ in range(2)]
        digest = queue.policy()[1]
        with queue.transaction() as db:
            for key in keys:
                self.add(db, key, self.job)
                self.cpu(key)
        claims = queue.cpu_claims()
        barrier = threading.Barrier(2, timeout=10)
        results = []

        def compete(key):
            barrier.wait()
            try:
                with queue.transaction() as db:
                    queue.check(db, key, digest, claims.copy(), claimed=True)
                    db.execute("UPDATE requests SET active=1 WHERE id=?", (key,))
            except Busy as error:
                results.append(str(error))
            else:
                results.append("admitted")

        with patch.object(resources, "available_memory", return_value=(200, 512)):
            callers = [threading.Thread(target=compete, args=(key,)) for key in keys]
            for caller in callers:
                caller.start()
            for caller in callers:
                caller.join(15)
        self.assertCountEqual(results, ["admitted", "RAM"])
        self.assertEqual(sum(r["active"] for r in queue.status()["requests"]), 1)

    def test_inspection_never_creates_or_cleans_a_request(self):
        self.assertFalse(queue.status()["requests"])
        self.assertFalse((self.folder / "dev-queue.sqlite3").exists())
        with queue.transaction() as db:
            self.add(db, uuid.uuid4().hex, self.job, active=True, born=1)
        self.assertEqual(queue.status()["requests"][0]["owner"], "absent")
        self.assertEqual(1, len(self.rows()))

    def test_dispatch_checks_and_starts_under_one_mutex_without_holding_sqlite(self):
        key, old = uuid.uuid4().hex, uuid.uuid4().hex
        self.cpu(key)
        with queue.transaction() as db:
            self.add(db, key, replace(self.job, build_jobs=1), active=True)
            self.add(db, old, self.job, active=True)
        mutex = self.folder / ".mutex"

        def probe():
            # Model a dispatch pausing during resource checks. Another job
            # which has already drained must still be able to commit release.
            self.assertTrue(mutex.is_dir())
            with queue.transaction(timeout=0) as db:
                self.assertEqual(db.execute("DELETE FROM requests WHERE id=?", (old,)).rowcount, 1)
            return 1024, 1024

        def wait():
            self.assertFalse(mutex.exists())
            return 19

        def start(command, env):
            self.assertTrue(mutex.is_dir())
            self.assertEqual(env["CARGO_BUILD_JOBS"], "1")
            return SimpleNamespace(wait=wait)

        with patch.dict(os.environ, {slots.CLAIM_ENV: key}), \
                patch.object(resources, "available_memory", side_effect=probe), \
                patch.object(queue.subprocess, "Popen", side_effect=start):
            self.assertEqual(queue.dispatch(key, queue.policy()[1], [], ["command"], False), 19)
        self.assertEqual([row["id"] for row in self.rows()], [key])

    def test_dispatch_cannot_use_an_old_snapshot_after_a_locked_ledger(self):
        key = uuid.uuid4().hex
        self.cpu(key)
        with queue.transaction() as db:
            self.add(db, key, self.job, active=True)
        digest = queue.policy()[1]
        with patch.dict(os.environ, {slots.CLAIM_ENV: key}), patch.object(queue.subprocess, "Popen") as start:
            writer = sqlite3.connect(self.folder / "dev-queue.sqlite3", timeout=0)
            try:
                writer.execute("BEGIN EXCLUSIVE")
                with self.assertRaisesRegex(Busy, "ledger busy"):
                    queue.dispatch(key, digest, [], ["command"], False)
                self.assertFalse((self.folder / ".mutex").exists())
            finally:
                writer.close()
            self.cpu(uuid.uuid4().hex, lane="legacy")
            with self.assertRaisesRegex(Busy, "no resource declaration"):
                queue.dispatch(key, digest, [], ["command"], False)
            slots.write_json(self.root / "DEVTEST.lock",
                             {"schema": slots.LOCK_SCHEMA, "token": "reserve", "cores": [self.cpus[0] + 1]})
            with self.assertRaisesRegex(Busy, "timed reservation"):
                queue.dispatch(key, digest, [], ["command"], False)
            start.assert_not_called()

    def test_external_reservation_can_arrive_during_resource_probes(self):
        key = uuid.uuid4().hex
        self.cpu(key)
        with queue.transaction() as db:
            self.add(db, key, replace(self.job, build_jobs=1), active=True)
        for marker, reason in ((self.lock, "compiler lock"), (self.root / "DEVTEST.lock", "timed reservation")):
            def probe():
                marker.touch()
                return 1024, 1024

            with self.subTest(marker=marker), patch.dict(os.environ, {slots.CLAIM_ENV: key}), \
                    patch.object(resources, "available_memory", side_effect=probe), \
                    patch.object(queue.subprocess, "Popen") as start:
                with self.assertRaisesRegex(Busy, reason):
                    queue.dispatch(key, queue.policy()[1], [], ["command"], False)
                start.assert_not_called()
                marker.unlink()

    def test_marker_at_cargo_start_requeues_only_the_unstarted_attempt(self):
        attempts = []
        command = self.cli("--wait-timeout", "5", "--build-jobs", "1", "--cargo-cache")
        command[command.index("--") + 1:] = ["cargo", "test", "--locked"]

        def enter(lane, work, cores, wrapped, *, claim_id, on_claim, **kwargs):
            self.cpu(claim_id)
            attempts.append(claim_id)
            try:
                on_claim({"id": claim_id, "cores": self.cpus[:1]})
                with patch.dict(os.environ, {slots.CLAIM_ENV: claim_id}):
                    return queue.main(wrapped[4:])
            finally:
                (self.folder / f"claim-{claim_id}.json").unlink()
                if len(attempts) == 1:
                    self.assertFalse(list(self.cache.iterdir()))
                    self.lock.rmdir()

        def prepare(args):
            if len(attempts) == 1:
                self.lock.mkdir()
            return "a" * 64

        with patch.object(slots, "run", side_effect=enter), \
                patch.object(cargo, "inputs", side_effect=prepare), \
                patch.object(resources, "available_memory", return_value=(1024, 1024)), \
                patch.object(queue.subprocess, "Popen") as start:
            # Even if the real command returns the same status as a temporary
            # capacity refusal, a started command must execute exactly once.
            start.return_value.wait.return_value = slots.EXIT_HELD
            self.assertEqual(queue.main(command[4:]), slots.EXIT_HELD)
            start.assert_called_once()
        self.assertEqual(len(set(attempts)), 2)
        self.assertFalse(list(self.folder.glob("*.retry")))
        self.assertFalse(self.rows())

    def lose_capacity(self, lane, work, cores, wrapped, *, claim_id, on_claim, **kwargs):
        self.cpu(claim_id)
        try:
            on_claim({"id": claim_id, "cores": self.cpus[:1]})
            self.lock.mkdir()
            with patch.dict(os.environ, {slots.CLAIM_ENV: claim_id}):
                return queue.main(wrapped[4:])
        finally:
            (self.folder / f"claim-{claim_id}.json").unlink()

    def test_immediate_capacity_loss_after_grant_reports_no_launch_without_retry(self):
        token = uuid.uuid4().hex
        with patch.object(slots, "run", side_effect=self.lose_capacity) as run, \
                patch.object(queue, "report") as events, \
                patch.object(queue.subprocess, "Popen") as start:
            cmd = self.cli("--no-room-token", token, "--build-jobs", "1")
            self.assertEqual(queue.main(cmd[4:]), slots.EXIT_HELD)
            run.assert_called_once()
            start.assert_not_called()
            events.assert_called_with(no_room="external compiler lock", not_started=token)
        self.assertFalse(list(self.folder.glob("*.retry")))
        self.assertFalse(self.rows())

    def test_retry_lookup_failure_never_replaces_a_real_child_exit_three(self):
        original_present, original_read = queue.present, slots.read_shared
        marker = self.root / "launched"

        def enter(lane, work, cores, wrapped, *, claim_id, on_claim, **kwargs):
            self.cpu(claim_id)
            try:
                on_claim({"id": claim_id, "cores": self.cpus[:1]})
                with patch.dict(os.environ, {slots.CLAIM_ENV: claim_id}):
                    return queue.main(wrapped[4:])
            finally:
                (self.folder / f"claim-{claim_id}.json").unlink()

        def lookup(path):
            if path.suffix == ".retry" and failure == "supervisor":
                raise PermissionError("receipt lookup failed")
            return original_present(path)

        def read(path):
            if path.suffix == ".returned" and failure == "caller":
                raise PermissionError("receipt read failed")
            return original_read(path)

        for failure in ("supervisor", "caller"):
            with self.subTest(failure=failure), patch.object(slots, "run", side_effect=enter) as run, \
                    patch.object(queue, "report") as events, patch.object(queue, "present", lookup), \
                    patch.object(slots, "read_shared", read):
                script = f"with open({str(marker)!r}, 'ab') as f: f.write(b'x')\nraise SystemExit(3)"
                cmd = self.cli("--no-room-token", uuid.uuid4().hex, script=script)
                self.assertEqual(queue.main(cmd[4:]), 3)
                run.assert_called_once()
                key = run.call_args.kwargs["claim_id"]
                self.assertEqual(marker.read_bytes(), b"x")
                marker.unlink()
                records = [call.kwargs for call in events.call_args_list]
                self.assertEqual([r["exit_code"] for r in records if r.get("retry_error") == key], [3])
                self.assertEqual([r["exit_code"] for r in records if r.get("released") == key], [3])
                self.assertFalse(any("not_started" in r or "retry" in r for r in records))
                self.assertFalse(self.rows())

    def test_unconfirmed_prelaunch_receipt_cannot_authorize_another_attempt(self):
        present = queue.present

        def deny(path):
            if path.suffix == ".retry":
                raise PermissionError("temporary failure")
            return present(path)

        with patch.object(slots, "run", side_effect=self.lose_capacity) as run, patch.object(queue, "present", deny), \
                patch.object(queue, "report") as events:
            cmd = self.cli("--wait-timeout", "3", "--build-jobs", "1")
            self.assertEqual(queue.main(cmd[4:]), slots.EXIT_HELD)
        run.assert_called_once()
        self.assertEqual(len(list(self.folder.glob("*.retry"))), 1)
        self.assertFalse(list(self.folder.glob("*.returned")))
        self.assertTrue(any("retry_error" in call.kwargs for call in events.call_args_list))
        self.assertFalse(any("not_started" in call.kwargs or "retry" in call.kwargs for call in events.call_args_list))
        self.assertFalse(self.rows())

    def test_expired_cpu_grant_and_stop_after_admission(self):
        key = uuid.uuid4().hex
        self.cpu(key, deadline_mono=time.monotonic() - 1)
        with queue.transaction() as db, patch.object(resources, "available_memory", return_value=(512, 512)):
            self.add(db, key, self.job)
            with self.assertRaisesRegex(slots.Refused, "expired"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims(), claimed=True)
            db.execute("UPDATE requests SET active=1")
        self.cpu(key)
        stop = self.root / "STOP"
        stop.touch()
        with patch.dict(os.environ, {slots.CLAIM_ENV: key}), \
                patch.object(resources, "available_memory", return_value=(512, 512)), \
                self.assertRaisesRegex(slots.Refused, "STOP"):
            queue.dispatch(key, queue.policy()[1], [str(stop)], ["never-start"], False)

    def test_queue_is_not_usage_and_distinct_owners_share_a_lane(self):
        # A queued replay, a small practice job, a status check and the build.
        # No lane-wide exemption, case-folded deduplication or peer name list.
        key, replay, practice, status = [uuid.uuid4().hex for _ in range(4)]
        self.cpu(practice, "Play")
        self.cpu(status, "play")
        slots.write_json(self.folder / "queue-01.json", {"id": replay, "cores_wanted": 8})
        with queue.transaction() as db, patch.object(resources, "available_memory", return_value=(384, 384)):
            self.add(db, key, self.job)
            self.add(db, replay, replace(self.job, ram_mib=32768), lane="Play")
            self.add(db, practice, self.job, True, "Play")
            self.add(db, status, self.job, True, "play")
            queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            with patch.object(resources, "available_memory", return_value=(383, 384)), \
                    self.assertRaisesRegex(Busy, "RAM"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            db.execute("DELETE FROM requests WHERE id=?", (status,))
            with self.assertRaisesRegex(Busy, "no resource"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())

    def test_only_enrolled_active_build_can_reduce_its_own_charge(self):
        job, peer = uuid.uuid4().hex, uuid.uuid4().hex
        build = replace(self.job, build_jobs=1)
        self.settings["windows_rustc_memory"] = True
        self.save_policy()
        self.cpu(peer, background=False, state="running")
        claim = queue.cpu_claims()[peer]
        with queue.transaction() as db, patch.object(resources, "available_memory", return_value=(255, 255)), \
                patch.object(resources, "_with_compiler", return_value=(256, 256)) as adjust:
            self.add(db, job, self.job)
            self.add(db, peer, build, active=True)
            digest = queue.policy()[1]
            queue.check(db, job, digest, queue.cpu_claims())
            adjust.assert_called_once_with(claim, (claim["pid"],), build, (255, 255))
            adjust.reset_mock()
            with self.assertRaisesRegex(Busy, "RAM"):  # CPU returned, reservation still draining.
                queue.check(db, job, digest, {})
            db.execute("UPDATE requests SET active=0 WHERE id=?", (peer,))
            queue.check(db, job, digest, {})  # A waiter needs no credit or reservation.
            adjust.assert_not_called()
            db.execute("DELETE FROM requests WHERE id=?", (peer,))
            with self.assertRaisesRegex(Busy, "no resource"):
                queue.check(db, job, digest, queue.cpu_claims())
            self.settings["legacy"] = {peer: dict(pid=claim["pid"], creation_time=claim["creation_time"],
                                                   lane="tools", work_id="work",
                                                   demand=dict(ram_mib=128, commit_mib=128,
                                                               writes_mib={"work": 16}, build_jobs=1))}
            self.save_policy()
            digest = queue.policy()[1]
            db.execute("UPDATE requests SET policy=?", (digest,))
            # The same known build on a pinned launcher keeps its full
            # reservation even when the operator enabled measurement.
            with self.assertRaisesRegex(Busy, "RAM"):
                queue.check(db, job, digest, queue.cpu_claims())
            adjust.assert_not_called()
            with patch.object(resources, "available_memory", return_value=(256, 256)):
                queue.check(db, job, digest, queue.cpu_claims())

    def test_legacy_is_charged_by_exact_claim_only(self):
        legacy, key = uuid.uuid4().hex, uuid.uuid4().hex
        self.cpu(legacy)
        pid, birth = slots.self_identity()
        self.settings["legacy"] = {legacy: {"pid": pid, "creation_time": birth, "lane": "tools",
                                            "work_id": "work", "demand": asdict(self.job)}}
        del self.settings["legacy"][legacy]["demand"]["target"]
        self.save_policy()
        with queue.transaction() as db, patch.object(resources, "available_memory", return_value=(256, 256)):
            self.add(db, key, self.job)
            queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            with patch.object(resources, "available_memory", return_value=(255, 256)), \
                    self.assertRaisesRegex(Busy, "RAM"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            self.cpu(legacy, work_id="different")
            with self.assertRaisesRegex(Busy, "no resource"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            self.cpu(legacy)
            self.cpu(uuid.uuid4().hex)
            with self.assertRaisesRegex(Busy, "no resource"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())

    def test_live_declarations_follow_exact_incumbent_without_resetting_waiters(self):
        directory = self.root / "legacy"
        directory.mkdir()
        self.settings["legacy_dir"] = str(directory)
        self.save_policy()
        limits, digest = queue.policy()
        peer, key = uuid.uuid4().hex, uuid.uuid4().hex
        path = directory / f"{peer}.json"
        self.cpu(peer)
        pid, birth = slots.self_identity()
        row = dict(pid=pid, creation_time=birth, lane="tools", work_id="work",
                   demand=dict(ram_mib=128, commit_mib=128, writes_mib={"work": 16}, build_jobs=0))
        with queue.transaction() as db, patch.object(resources, "available_memory", return_value=(256, 256)):
            self.add(db, key, self.job)

            def check():
                queue.check(db, key, digest, queue.cpu_claims())

            with self.assertRaisesRegex(Busy, "no resource"):
                check()
            slots.write_json(path, row)
            check()
            with patch.object(resources, "available_memory", return_value=(256, 255)), \
                    self.assertRaisesRegex(Busy, "commit"):
                check()
            duplicate = replace(limits, legacy={peer: limits.declaration(peer)})
            with self.assertRaisesRegex(ValueError, "ambiguous"):
                duplicate.declaration(peer)
            self.cpu(peer, creation_time=birth, work_id="different")
            with self.assertRaisesRegex(Busy, "no resource"):
                check()
            self.cpu(peer)
            path.write_text('{"pid": 1, "pid": 2}', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "duplicate"):
                check()
            (self.folder / f"claim-{peer}.json").unlink()
            check()  # Neither historical files nor queue tickets consume capacity.

    def test_ambiguous_or_orphaned_claim_and_policy_change(self):
        key, peer = uuid.uuid4().hex, uuid.uuid4().hex
        with queue.transaction() as db:
            self.add(db, key, self.job)
            self.add(db, peer, self.job, True, born=1)
            with self.assertRaisesRegex(slots.Refused, "interrupted"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            self.cpu(peer)
            with self.assertRaisesRegex(slots.Refused, "identities"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            self.cpu(peer, work_id="")
            with self.assertRaisesRegex(slots.Refused, "uncertain"):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            (self.folder / f"claim-{peer}.json").write_text("{", encoding="utf-8")
            with self.assertRaises(ValueError):
                queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            with self.assertRaisesRegex(slots.Refused, "policy changed"):
                queue.check(db, key, "different", {})

    def test_dead_waiter_does_not_poison_new_policy(self):
        key, old = uuid.uuid4().hex, uuid.uuid4().hex
        with queue.transaction() as db, patch.object(resources, "available_memory", return_value=(1024, 1024)):
            self.add(db, key, self.job)
            self.add(db, old, self.job, born=1, digest="old")
            queue.check(db, key, queue.policy()[1], queue.cpu_claims())
            self.assertEqual([r[0] for r in db.execute("SELECT id FROM requests")], [key])

    def test_timed_and_unreadable_locks_precede_cpu_entry(self):
        for lock in ("{", json.dumps({"schema": slots.LOCK_SCHEMA, "token": "reserved", "cores": [0]})):
            (self.root / "DEVTEST.lock").write_text(lock, encoding="utf-8")
            with patch.object(slots, "run") as run:
                self.assertEqual(slots.EXIT_HELD, queue.main(self.cli()[4:]))
                run.assert_not_called()
            self.assertEqual([], self.rows())

    def test_lost_admission_race_does_not_start_or_leave_a_reservation(self):
        def compete(*a, claim_id, on_claim, **kw):
            self.cpu(claim_id)
            self.cpu(uuid.uuid4().hex, lane="another")
            on_claim({"id": claim_id, "cores": self.cpus[:1]})
            self.fail("an unknown concurrent job passed admission")
        with patch.object(slots, "run", side_effect=compete), \
                patch.object(resources, "available_memory", return_value=(2048, 2048)):
            self.assertEqual(slots.EXIT_HELD, queue.main(self.cli()[4:]))
        self.assertEqual([], self.rows())

    def test_final_ledger_lock_preserves_status_and_leaves_hold(self):
        transaction = queue.transaction
        completed = []

        def finish(*args, claim_id, on_claim, **kwargs):
            self.cpu(claim_id)
            on_claim(dict(id=claim_id, cores=self.cpus[:1]))
            (self.folder / f"claim-{claim_id}.json").unlink()
            completed.append(claim_id)
            return 19

        def locked(*, timeout=5, existing=None):
            if completed:
                self.assertEqual(timeout, 30)
                raise sqlite3.OperationalError("database is locked")
            return transaction(timeout=timeout, existing=existing)

        with patch.object(slots, "run", side_effect=finish), patch.object(queue, "report") as events, \
                patch.object(queue, "transaction", side_effect=locked):
            self.assertEqual(queue.main(self.cli()[4:]), 19)
        key, = completed
        self.assertEqual([(row["id"], row["active"]) for row in self.rows()], [(key, 1)])
        last = events.call_args.kwargs
        self.assertEqual((last["cleanup_failed"], last["exit_code"]), (key, 19))
        self.assertNotIn("released", last)

    def assert_cleanup_failure(self, disrupt, result):
        def finish(*args, claim_id, on_claim, **kwargs):
            self.cpu(claim_id)
            on_claim(dict(id=claim_id, cores=self.cpus[:1]))
            (self.folder / f"claim-{claim_id}.json").unlink()
            disrupt()
            return result

        with patch.object(slots, "run", side_effect=finish) as run, patch.object(queue, "report") as events:
            self.assertEqual(queue.main(self.cli("--no-room-token", uuid.uuid4().hex)[4:]), result)
        run.assert_called_once()
        key = run.call_args.kwargs["claim_id"]
        last = events.call_args.kwargs
        self.assertEqual((last["cleanup_failed"], last["exit_code"]), (key, result))
        self.assertFalse(any("released" in call.kwargs or "not_started" in call.kwargs
                             for call in events.call_args_list))
        return key

    def test_binding_conflict_preserves_child_exit_three_and_holds(self):
        state = self.root / "state"
        state.mkdir()
        site = self.root / "site.json"
        slots.write_json(site, dict(version=queue.version(), cpu=resources.directory_identity(self.folder),
                                    state=resources.directory_identity(state)))
        (self.folder / "dev-queue.json").rename(state / "dev-queue.json")
        with patch.object(queue, "SITE", site):
            key = self.assert_cleanup_failure(self.save_policy, slots.EXIT_HELD)
            (self.folder / "dev-queue.json").unlink()
            self.assertEqual([(r["id"], r["active"]) for r in self.rows()], [(key, 1)])

    def test_removed_ledger_is_not_recreated_at_release(self):
        path = self.folder / "dev-queue.sqlite3"
        old = self.folder / "old"
        key = self.assert_cleanup_failure(lambda: path.rename(old), 19)
        self.assertFalse(path.exists())
        old.rename(path)
        self.assertEqual([(r["id"], r["active"]) for r in self.rows()], [(key, 1)])

    def test_final_cpu_registry_refusal_keeps_command_result_and_hold(self):
        refused = slots.Refused("cannot verify the host slots root")
        with patch.object(slots, "slots_dir", wraps=slots.slots_dir) as directory:
            def lose_registry():
                directory.side_effect = refused

            key = self.assert_cleanup_failure(lose_registry, 19)
        self.assertEqual([(r["id"], r["active"]) for r in self.rows()], [(key, 1)])

    def test_replaced_ledger_with_identical_rows_cannot_attest_release(self):
        path = self.folder / "dev-queue.sqlite3"
        old = self.folder / "old"

        def replace_ledger():
            path.rename(old)
            shutil.copyfile(old, path)

        key = self.assert_cleanup_failure(replace_ledger, 0)
        self.assertEqual([(r["id"], r["active"]) for r in self.rows()], [(key, 1)])

    def test_changed_active_row_does_not_count_as_release(self):
        def replace_owner():
            with queue.transaction() as db:
                db.execute("UPDATE requests SET born=1")

        key = self.assert_cleanup_failure(replace_owner, 0)
        self.assertEqual([(r["id"], r["born"]) for r in self.rows()], [(key, 1)])

    def test_no_retry_if_prelaunch_grant_could_not_be_released(self):
        transaction = queue.transaction
        token = uuid.uuid4().hex

        def locked(*, timeout=5, existing=None):
            if any(self.folder.glob("*.retry")):
                raise sqlite3.OperationalError("database is locked")
            return transaction(timeout=timeout, existing=existing)

        with patch.object(slots, "run", side_effect=self.lose_capacity) as run, \
                patch.object(queue, "report") as events, \
                patch.object(queue, "transaction", side_effect=locked):
            cmd = self.cli("--no-room-token", token, "--build-jobs", "1")
            self.assertEqual(queue.main(cmd[4:]), slots.EXIT_REFUSED)
        run.assert_called_once()
        self.assertEqual(self.rows()[0]["active"], 1)
        self.assertEqual(len(list(self.folder.glob("*.retry"))), 1)
        self.assertIn("refused", events.call_args.kwargs)
        self.assertFalse(any("not_started" in call.kwargs for call in events.call_args_list))

    def test_missing_active_row_blocks_prelaunch_retry(self):
        def lose_row(*args, **kwargs):
            code = self.lose_capacity(*args, **kwargs)
            with queue.transaction() as db:
                db.execute("DELETE FROM requests")
            return code

        with patch.object(slots, "run", side_effect=lose_row) as run, patch.object(queue, "report") as events:
            cmd = self.cli("--wait-timeout", "3", "--build-jobs", "1")
            self.assertEqual(queue.main(cmd[4:]), slots.EXIT_REFUSED)
        run.assert_called_once()
        self.assertIn("missing or changed", events.call_args.kwargs["refused"])
        self.assertEqual(len(list(self.folder.glob("*.retry"))), 1)

    def test_interrupted_owner_leaves_hold(self):
        def interrupt(*a, claim_id, on_claim, **kw):
            self.cpu(claim_id)
            on_claim({"id": claim_id, "cores": self.cpus[:1]})
            raise KeyboardInterrupt
        with patch.object(slots, "run", side_effect=interrupt), \
                patch.object(resources, "available_memory", return_value=(2048, 2048)), \
                self.assertRaises(KeyboardInterrupt):
            queue.main(self.cli()[4:])
        self.assertEqual(1, self.rows()[0]["active"])

    def test_stop_timeout_and_bad_input_never_start(self):
        stop = self.root / "STOP"
        stop.touch()
        with patch.object(slots, "run") as run, patch.object(resources, "available_memory", return_value=(0, 0)):
            self.assertEqual(slots.EXIT_REFUSED, queue.main(self.cli("--stop-file", str(stop))[4:]))
            self.assertEqual(slots.EXIT_REFUSED, queue.main(self.cli("--wait-timeout", "nan")[4:]))
            self.assertEqual(slots.EXIT_REFUSED, queue.main(self.cli("--write-mib", "work=1")[4:]))
            self.assertEqual(slots.EXIT_HELD, queue.main(self.cli("--wait-timeout", "0.03")[4:]))
            run.assert_not_called()
        self.assertEqual([], self.rows())


class ProcessTests(QueueCase):
    """Use the same adapter from unrelated working directories in a private registry."""

    def test_independent_installation_pins_one_cpu_registry_and_resource_directory(self):
        package, state = self.root / "installed", self.root / "state"
        package.mkdir()
        state.mkdir()
        for module in (queue, cargo, resources, slots):
            shutil.copyfile(module.__file__, package / Path(module.__file__).name)
        site = package / "dev-queue-site.json"
        binding = dict(version=queue.version(), cpu=resources.directory_identity(self.folder),
                       state=resources.directory_identity(state))
        slots.write_json(site, binding)
        (self.folder / "dev-queue.json").rename(state / "dev-queue.json")
        command = self.cli("--wait-timeout", "8", script="raise SystemExit(17)")
        command[3] = str(package / "dev_queue.py")

        def run(expected, *, host="DEVTEST"):
            result = subprocess.run(command, cwd=self.root, capture_output=True, text=True, timeout=20,
                                    env=dict(os.environ, **{slots.HOST_ENV: host}))
            self.assertEqual(result.returncode, expected, result.stderr)
            self.assertFalse((self.folder / "dev-queue.sqlite3").exists())

        run(17)
        self.assertTrue((state / "dev-queue.sqlite3").is_file())
        self.assertTrue(list((self.root / "DEVTEST.util").glob("events-*.jsonl")))
        run(slots.EXIT_REFUSED, host="OTHER")
        self.save_policy()
        run(slots.EXIT_REFUSED)
        (self.folder / "dev-queue.json").unlink()
        old = self.root / "old"
        state.rename(old)
        run(slots.EXIT_REFUSED)
        state.mkdir()
        shutil.copyfile(old / "dev-queue.json", state / "dev-queue.json")
        run(slots.EXIT_REFUSED)
        self.assertFalse((state / "dev-queue.sqlite3").exists())
        binding["state"] = resources.directory_identity(state)
        slots.write_json(site, binding)
        with (package / "dev_queue_resources.py").open("ab") as stream:
            stream.write(b"\n# changed\n")
        run(slots.EXIT_REFUSED)
        self.assertFalse((state / "dev-queue.sqlite3").exists())

    def test_restricted_pool_relative_directory_and_actual_command_receipt(self):
        work, receipts = self.root / "sub dir", self.root / "receipts"
        work.mkdir()
        receipts.mkdir()
        self.settings["receipts_dir"] = str(receipts)
        self.save_policy()
        chosen = self.cpus[:2][-1]
        command = self.cli("--cwd", work.name, "--wait", "--wait-timeout", "10", "--priority", "below_normal",
                           "--on-overdue", "kill", "--core-pool", str(chosen), "--pool-reason", "isolation",
                           "--stop-file", "STOP", script="import os; print(os.getpid()); "
                           "open('private-argument', 'w').close(); raise SystemExit(3)")
        command[command.index("--") + 1] = DIRECT_PYTHON
        stop = work / "STOP"
        stop.touch()
        result = subprocess.run(command, cwd=self.root, text=True, capture_output=True, timeout=30)
        self.assertEqual(result.returncode, slots.EXIT_REFUSED, result.stderr)
        self.assertFalse(list(receipts.iterdir()))
        stop.unlink()
        result = subprocess.run(command, cwd=self.root, text=True, capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 3, result.stderr)
        self.assertTrue((work / "private-argument").exists())
        release = json.loads(result.stderr.splitlines()[-1])
        path, = receipts.iterdir()
        self.assertEqual(path.name, release["released"] + ".json")
        record = json.loads(path.read_text(encoding="ascii"))
        self.assertEqual(record, dict(id=release["released"], pid=int(result.stdout), t=record["t"],
                                     lane="tools", work_id="work", cores=[chosen], version=queue.version(),
                                     policy=queue.status()["policy"]))
        self.assertFalse(self.rows())

    def test_failed_launch_is_unrecorded_and_existing_receipt_never_overwritten(self):
        self.settings["receipts_dir"] = str(self.root)
        self.save_policy()
        cmd = self.cli()
        cmd[cmd.index("--") + 1:] = [str(self.root / "no-such-program")]
        result = subprocess.run(cmd, cwd=self.root, text=True, capture_output=True, timeout=30)
        self.assertEqual(result.returncode, slots.EXIT_REFUSED, result.stderr)
        self.assertFalse(list(self.root.glob("*.json")))
        key = uuid.uuid4().hex
        path = self.root / f"{key}.json"
        path.write_bytes(b"old")
        # Direct dispatch inherits the test runner's entire CPU affinity.
        self.cpu(key, cores=self.cpus)
        with queue.transaction() as db:
            self.add(db, key, self.job, active=True)
        with patch.dict(os.environ, {slots.CLAIM_ENV: key}), patch.object(queue, "report") as report:
            self.assertEqual(queue.dispatch(key, queue.policy()[1], [],
                                            [sys.executable, "-I", "-B", "-c", "raise SystemExit(19)"], False), 19)
        self.assertEqual(report.call_args.kwargs["unrecorded"], key)
        self.assertEqual(path.read_bytes(), b"old")

    def test_removed_submitting_directory_cannot_replace_command_outcome(self):
        for index, flags in enumerate(((), ("--wait-timeout", "10"))):
            with self.subTest(flags=flags):
                submit = self.root / f"temporary submission {index}"
                submit.mkdir()
                cmd = self.cli("--cwd", "..", *flags,
                               script=f"import os; os.rmdir({submit.name!r}); raise SystemExit(19)")
                cmd[0] = DIRECT_PYTHON
                result = subprocess.run(cmd, cwd=submit, text=True, capture_output=True, timeout=30)
                self.assertFalse(submit.exists(), result.stderr)
                self.assertEqual(result.returncode, 19, result.stderr)
                self.assertIn('"exit_code": 19', result.stderr)
                self.assertIn('"cwd_restore_failed"', result.stderr)
                self.assertFalse(self.rows())

    def test_placement_and_wait_options_cannot_weaken_bounds(self):
        with patch.object(slots, "run") as run:
            for flags in (("--core-pool", "0"), ("--pool-reason", "isolation"), ("--wait",),
                          ("--no-room-token", ""), ("--no-room-token", uuid.uuid4().hex, "--wait-timeout", "1")):
                self.assertEqual(queue.main(self.cli(*flags)[4:]), slots.EXIT_REFUSED)
            run.assert_not_called()

    def test_only_a_real_prelaunch_capacity_refusal_returns_the_callers_token(self):
        token = uuid.uuid4().hex
        cmd = self.cli("--no-room-token", token, "--build-jobs", "1",
                       script="open('ran', 'a').write('X'); raise SystemExit(3)")
        self.lock.mkdir()
        held = subprocess.run(cmd, cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertEqual(held.returncode, 3, held.stderr)
        self.assertEqual(json.loads(held.stderr)["not_started"], token)
        self.assertFalse((self.root / "ran").exists())
        self.lock.rmdir()
        cmd[cmd.index("--no-room-token") + 1] = uuid.uuid4().hex
        ran = subprocess.run(cmd, cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertEqual(ran.returncode, 3, ran.stderr)
        self.assertNotIn("not_started", ran.stderr)
        self.assertEqual((self.root / "ran").read_bytes(), b"X")
        self.assertFalse(self.rows())

    def test_broken_progress_pipe_cannot_change_process_exit(self):
        for options in ((), ("--wait-timeout", "10")):
            with self.subTest(options=options):
                read, write = os.pipe()
                os.close(read)
                try:
                    result = subprocess.run(self.cli(*options, script="raise SystemExit(19)"),
                                            cwd=self.root, stderr=write, timeout=30)
                finally:
                    os.close(write)
                self.assertFalse(self.rows())
                self.assertFalse(list(self.folder.glob("claim-*.json")))
                self.assertEqual(result.returncode, 19)

    @unittest.skipUnless(sys.platform == "linux", "POSIX parent traversal through a symlink")
    def test_stop_beyond_symlink_parent_blocks_both_paths(self):
        repo = self.root / "repo"
        repo.mkdir()
        work = self.root / "build" / "work"
        work.mkdir(parents=True)
        (repo / "link").symlink_to(work, target_is_directory=True)
        (work.parent / "STOP").touch()
        for path in ("link/../STOP", str(repo / "link" / ".." / "STOP")):
            self.assertTrue((repo / path).samefile(work.parent / "STOP"))
            command = self.cli("--stop-file", path, script="from pathlib import Path; Path('ran').touch()")
            result = subprocess.run(command, cwd=repo, capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, slots.EXIT_REFUSED, result.stderr)
            self.assertIn("STOP present", result.stderr)
            self.assertFalse((repo / "ran").exists())
            self.assertFalse(self.rows())
        evidence("dev queue linux STOP after symlink traversal, both paths blocked")

    @unittest.skipUnless(os.name == "nt", "Windows native process status")
    def test_native_windows_status_through_each_supervisor(self):
        # Return a high-bit DWORD normally, without causing an actual exception.
        code = 0xC0000005
        script = f"import ctypes; ctypes.windll.kernel32.ExitProcess(ctypes.c_ulong({code}))"
        for options in ((), ("--wait-timeout", "10")):
            with self.subTest(options=options):
                result = subprocess.run(self.cli(*options, script=script), cwd=self.root,
                                        capture_output=True, text=True, timeout=30)
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertEqual(json.loads(result.stderr.splitlines()[-1])["exit_code"], code)
                self.assertFalse(self.rows())

    def test_real_retry_uses_new_placement_and_actual_affinity(self):
        # Inject a marker precisely between the first grant and dispatch.
        # Force the retry to another CPU when available, after physical return.
        # The test shim changes only the reporting callback and the private
        # fixture. Both attempts use the real scheduler and OS containment.
        first, last = self.cpus[0], self.cpus[min(1, len(self.cpus) - 1)]
        slots.write_json(self.folder / "config.json", {"cores": str(first)})
        shim = self.root / "turnover.py"
        shim.write_text(f"""import sys
from pathlib import Path
sys.path.insert(0, {str(TOOLS)!r})
import dev_queue as queue
queue.__file__ = __file__
slots = queue.slots
report = queue.report
lock = Path("compile.lock")
def turnover(**event):
    if "admitted" in event:
        event["supervisor"] = slots.self_identity()
        if not Path("retried").exists():
            lock.touch()
    if event.get("started") is False:
        assert not queue.status()["requests"]
        assert not list(slots.slots_dir().glob("claim-*.json"))
        slots.write_json(slots.slots_dir() / "config.json", {{"cores": str({last})}})
        Path("retried").touch()
        lock.unlink()
    report(**event)
queue.report = turnover
queue.finish(queue.main())
""", encoding="utf-8")
        command = self.cli("--wait-timeout", "20", "--build-jobs", "1",
                           script=f"import sys; sys.path.insert(0, {str(TOOLS)!r}); "
                                  "import host_slots_v1 as slots; print(slots.current_affinity())")
        command[3] = str(shim)
        result = subprocess.run(command, cwd=self.root, capture_output=True, text=True, timeout=45)
        self.assertEqual(result.returncode, 0, result.stderr)
        grants = [json.loads(line) for line in result.stderr.splitlines() if '"admitted"' in line]
        self.assertEqual([event["cores"] for event in grants], [[first], [last]], result.stderr)
        if os.name == "nt":
            self.assertNotEqual(grants[0]["supervisor"], grants[1]["supervisor"])
        self.assertEqual(json.loads(result.stdout), [last])
        self.assertFalse(self.rows())
        evidence(f"dev queue {sys.platform} CPU retry {first} to {last}, actual {result.stdout.strip()}")

    @unittest.skipUnless(sys.platform == "linux", "POSIX signal exit semantics")
    def test_signal_and_normal_exit_stay_distinct(self):
        for script, expected in (("import os, signal; os.kill(os.getpid(), signal.SIGTERM)", -signal.SIGTERM),
                                 ("raise SystemExit(241)", 241)):
            result = subprocess.run(self.cli(script=script), cwd=self.root, timeout=30,
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, expected, result.stderr)
            self.assertEqual(json.loads(result.stderr.splitlines()[-1])["exit_code"], expected)
            self.assertFalse(self.rows())
        evidence("dev queue linux SIGTERM and normal exit 241 preserved")

    def test_cross_checkout_and_child_status(self):
        for code in (0, slots.EXIT_HELD, 19):
            directory = self.root / f"repo {code}"
            directory.mkdir()
            result = subprocess.run(self.cli("--wait-timeout", "6",
                                             script="import os, sys; print(os.environ['HOST_SLOTS_CLAIM']); "
                                             f"sys.exit({code})"), cwd=directory, capture_output=True,
                                    text=True, timeout=30)
            self.assertEqual(result.returncode, code, result.stderr)
            first, last = [json.loads(line) for line in result.stderr.splitlines()]
            self.assertEqual(first["admitted"], result.stdout.strip())
            self.assertEqual(first["admitted"], last["released"])
            self.assertEqual(last["exit_code"], code)
            self.assertGreaterEqual(last["total_seconds"], last["run_seconds"])
            self.assertEqual(self.rows(), [])

    def test_compatible_peer_can_start_during_a_build(self):
        if len(self.cpus) < 2:
            self.skipTest("real concurrency needs two allowed CPUs")
        # The incumbent has its own grant, a second owner has the same lane
        # and a third job wants more memory than the host can ever supply.
        with queue.transaction() as db:
            key = uuid.uuid4().hex
            self.add(db, key, replace(self.job, build_jobs=4), active=True)
            self.cpu(key, cores=[self.cpus[0]], state="running", priority="below_normal")
            self.add(db, uuid.uuid4().hex, replace(self.job, ram_mib=2**40))
        command = self.cli(script="print('ready')")
        command[command.index("--work-id") + 1] = "independent"
        run = subprocess.run(command, cwd=self.root, text=True, capture_output=True, timeout=30)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout.strip(), "ready")
        self.assertEqual(len(self.rows()), 2)
        self.assertTrue((self.folder / f"claim-{key}.json").is_file())

    def test_runtime_bound_releases_only_after_stop(self):
        command = self.cli(script="import time; time.sleep(60)")
        command[command.index("--max-seconds") + 1] = "1"
        result = subprocess.run(command, cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('"released"', result.stderr)
        self.assertFalse(self.rows())
        self.assertFalse(list(self.folder.glob("claim-*.json")))

    def test_descendant_holds_resources_after_command_exit(self):
        child = ("from pathlib import Path; import time; Path('started').touch(); "
                 "end=time.monotonic()+10\nwhile not Path('release').exists() and time.monotonic()<end: "
                 "time.sleep(.03)\nPath('done').touch()")
        parent = ("import sys, subprocess; "
                  f"subprocess.Popen([sys.executable, '-I', '-B', '-c', {child!r}])")
        with subprocess.Popen(self.cli("--build-jobs", "1", script=parent), cwd=self.root,
                              stderr=subprocess.PIPE, text=True) as process:
            try:
                until = time.monotonic() + 12
                while (not (self.root / "started").exists() and process.poll() is None
                       and time.monotonic() < until):
                    time.sleep(0.03)
                self.assertTrue((self.root / "started").exists())
                self.assertIsNone(process.poll())
                self.assertEqual([r["active"] for r in self.rows()], [1])
                self.assertFalse((self.root / "done").exists())
            finally:
                (self.root / "release").touch()
                _, log = process.communicate(timeout=20)
        self.assertEqual(process.returncode, 0, log)
        self.assertTrue((self.root / "done").exists())
        self.assertEqual(self.rows(), [])

    def test_competition_waits_for_capacity_and_preserves_owner(self):
        self.settings["build_jobs"] = 1
        self.save_policy()
        script = ("from pathlib import Path; import time; Path('first').touch(); "
                  "end=time.monotonic()+15\nwhile not Path('release').exists() and time.monotonic()<end: "
                  "time.sleep(.03)\nPath('first-done').touch()")
        with subprocess.Popen(self.cli("--build-jobs", "1", script=script), cwd=self.root,
                              text=True, stderr=subprocess.PIPE) as first:
            try:
                until = time.monotonic() + 10
                while not (self.root / "first").exists() and first.poll() is None and time.monotonic() < until:
                    time.sleep(0.03)
                self.assertTrue((self.root / "first").exists())
                contender = self.cli("--build-jobs", "1", "--wait-timeout", "10",
                                     script="from pathlib import Path; assert Path('first-done').is_file()")
                with subprocess.Popen(contender, cwd=self.root, text=True, stderr=subprocess.PIPE) as second:
                    try:
                        until = time.monotonic() + 6
                        while len(self.rows()) < 2 and second.poll() is None and time.monotonic() < until:
                            time.sleep(0.03)
                        self.assertEqual(sorted(row["active"] for row in self.rows()), [0, 1])
                        self.assertIsNone(first.poll())
                        self.assertEqual(len(list(self.folder.glob("claim-*.json"))), 1)
                    finally:
                        (self.root / "release").touch()
                        _, log = second.communicate(timeout=20)
                    self.assertEqual(second.returncode, 0, log)
            finally:
                (self.root / "release").touch()
                _, log = first.communicate(timeout=20)
        self.assertEqual(first.returncode, 0, log)
        self.assertFalse(self.rows())


class CargoTests(QueueCase):
    def test_reject_undeclared_builds_and_overrides(self):
        for argv, jobs, cache in [(["cargo", "build"], 0, False), (["cargo", "test", "-j4"], 2, False),
                                  (["cargo", "test", "--jobs=4"], 2, False),
                                  (["cargo", "test", "--locked", "--target-dir", "tmp"], 1, True),
                                  (["cargo", "test"], 2, True), (["python"], 1, True)]:
            with self.subTest(args=argv), self.assertRaises(ValueError):
                cargo.validate(argv, jobs, cache)
        cargo.validate(["cargo", "test", "--locked", "--", "-j"], 2, True)
        for arg in ("-Fjson", "-pjson-utils", "-vFjson", "-vpjson-utils"):
            cargo.validate(["cargo", "test", "--locked", arg], 1, False)
        for arg in ("-j4", "-vj2", "-qj", "-vjFjson"):
            with self.subTest(arg=arg), self.assertRaisesRegex(ValueError, "--build-jobs"):
                cargo.validate(["cargo", "test", "--locked", arg], 1, False)

    def test_cache_publication_io_error_does_not_replace_success(self):
        def finish(*args, claim_id, on_claim, **kwargs):
            self.cpu(claim_id)
            on_claim(dict(id=claim_id, cores=self.cpus[:1]))
            (self.folder / f"claim-{claim_id}.json").unlink()
            return 0

        cmd = self.cli("--build-jobs", "1", "--cargo-cache")
        cmd[cmd.index("--") + 1:] = ["cargo", "test", "--locked"]
        with patch.object(slots, "run", side_effect=finish) as run, patch.object(queue, "report") as events, \
                patch.object(cargo, "publish", side_effect=PermissionError("hard link denied")):
            self.assertEqual(queue.main(cmd[4:]), 0)
        run.assert_called_once()
        key = run.call_args.kwargs["claim_id"]
        events.assert_any_call(cache_error=key, reason="hard link denied")
        self.assertEqual(events.call_args.kwargs["released"], key)
        self.assertEqual(events.call_args.kwargs["exit_code"], 0)
        self.assertEqual(self.rows(), [])

    def test_reuse_reexecutes_and_a_failed_run_invalidates(self):
        paths = []

        def build(*, env, prepare):
            prepare()
            path = Path(env["CARGO_TARGET_DIR"])
            paths.append(path)
            (path / "artifact").write_bytes(b"program")
            return SimpleNamespace(wait=lambda: 1 if len(paths) == 2 else 0)

        with patch.object(cargo, "inputs", return_value="a" * 64):
            for result in (0, 1, 0):
                key = uuid.uuid4().hex
                self.assertEqual(cargo.run(self.cache, ["cargo", "test"], build, queue.report,
                                           reuse=True, request=key), result)
                self.assertFalse(list(self.cache.glob("*.json")))
                if result == 0:
                    cargo.publish(self.cache, key)
            self.assertEqual(paths[0], paths[1])
            self.assertNotEqual(paths[1], paths[2])
            (paths[-1] / "artifact").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "changed"):
                cargo.run(self.cache, ["cargo", "test"], build, queue.report, reuse=True, request=key)
            self.assertEqual(len(paths), 3)

    def test_failed_receipt_write_or_close_never_publishes(self):
        original = Path.open

        def build(*, env, prepare):
            prepare()
            return SimpleNamespace(wait=lambda: 0)

        for fault in ("write", "close"):
            @contextmanager
            def unreliable(path, *args, **kwargs):
                with original(path, *args, **kwargs) as stream:
                    if fault == "write":
                        stream.write("{")
                        raise OSError("full volume")
                    yield stream
                raise OSError("late flush failure")

            with self.subTest(fault=fault), patch.object(cargo, "inputs", return_value="a" * 64), \
                    patch.object(Path, "open", unreliable):
                report = Mock()
                key = uuid.uuid4().hex
                self.assertEqual(cargo.run(self.cache, ["cargo", "test"], build, report,
                                           reuse=True, request=key), 0)
                self.assertEqual(report.call_args.kwargs["cache_error"], key)
            self.assertFalse((self.cache / f"{key}.pending").exists())
            cargo.publish(self.cache, key)
            self.assertFalse(list(self.cache.glob("*.json")))

    def test_unexpected_pending_receipt_prevents_launch(self):
        key = uuid.uuid4().hex
        pending = self.cache / f"{key}.pending"
        pending.write_bytes(b"old")
        start = Mock()
        with patch.object(cargo, "inputs", return_value="a" * 64), self.assertRaisesRegex(ValueError, "existing"):
            cargo.run(self.cache, ["cargo", "test"], start, queue.report, reuse=True, request=key)
        start.assert_not_called()
        self.assertEqual(pending.read_bytes(), b"old")

    def test_preparation_loses_permission_and_dirty_postflight(self):
        def stop(**kwargs):
            raise slots.Refused("STOP")

        with patch.object(cargo, "inputs", side_effect=["a", "b", "c"]):
            with self.assertRaises(slots.Refused):
                cargo.run(self.cache, ["cargo", "test"], stop, queue.report, reuse=True, request="stopped")
            self.assertFalse(list(self.cache.iterdir()))
            with self.assertRaisesRegex(ValueError, "inputs changed"):
                cargo.run(self.cache, ["cargo", "test"], lambda **kw: SimpleNamespace(wait=lambda: 0),
                          queue.report, reuse=True, request="dirty")
        self.assertFalse(list(self.cache.glob("*.json")))

    def test_identity_covers_tracked_bytes_flags_and_configuration(self):
        def output(*args):
            if args[:2] == ("git", "ls-files"):
                return b"Cargo.toml\0Cargo.lock\0lib.rs\0"
            return b""

        source = self.root / "lib.rs"
        source.write_bytes(b"old")
        (self.root / "Cargo.toml").touch()
        (self.root / "Cargo.lock").touch()
        (self.root / ".cargo").mkdir()
        args = ["cargo", "test", "--lib", "--locked"]
        with patch.object(Path, "cwd", return_value=self.root), patch.object(cargo, "_output", output), \
                patch.object(cargo.shutil, "which", return_value="/toolchain/cargo"):
            original = cargo.inputs(args)
            before = source.stat()
            source.write_bytes(b"new")
            os.utime(source, ns=(before.st_atime_ns, before.st_mtime_ns))
            self.assertNotEqual(original, cargo.inputs(args))
            source.write_bytes(b"old")
            self.assertEqual(original, cargo.inputs(args + ["--", "--exact", "another_test"]))
            self.assertNotEqual(original, cargo.inputs(args + ["--release"]))
            with patch.dict(os.environ, RUSTFLAGS="--cfg changed"):
                self.assertNotEqual(original, cargo.inputs(args))
            (self.root / ".cargo" / "config.toml").write_bytes(b"[build]\n")
            self.assertNotEqual(original, cargo.inputs(args))

    @unittest.skipUnless(os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
                         or os.environ.get("MTG_DEV_QUEUE_CARGO_SMOKE") == "1",
                         "requires a hosted runner or a separately placed compiler job")
    def test_real_offline_cargo_cold_warm_and_changed_source(self):
        repo = self.root / "crate"
        repo.mkdir()
        (repo / "Cargo.toml").write_text(
            '[package]\nname = "queue_smoke"\nversion = "0.1.0"\nedition = "2021"\n[lib]\npath = "lib.rs"\n',
            encoding="utf-8")
        (repo / "Cargo.lock").write_text(
            'version = 4\n\n[[package]]\nname = "queue_smoke"\nversion = "0.1.0"\n', encoding="utf-8")
        cases = self.root / "executions"
        source = repo / "lib.rs"
        program = ('#[test] fn count() { use std::io::Write; '
                   'std::fs::OpenOptions::new().create(true).append(true)'
                   '.open(std::env::var_os("EXECUTION_LOG").unwrap()).unwrap().write_all(b"A").unwrap(); '
                   'assert!(std::env::var_os("FAIL_SMOKE").is_none()); }\n')
        source.write_text(program, encoding="utf-8")
        rust = tomllib.loads((TOOLS.parents[1] / "rust-toolchain.toml").read_text(encoding="utf-8"))
        env = dict(os.environ, RUSTUP_TOOLCHAIN=rust["toolchain"]["channel"], CARGO_NET_OFFLINE="true",
                   EXECUTION_LOG=str(cases))

        def git(*args):
            subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@localhost.invalid",
                            "-c", "commit.gpgsign=false", *args], cwd=repo, check=True, capture_output=True)

        git("init", "-q")
        git("add", ".")
        git("commit", "-qm", "fixture")
        command = self.cli("--build-jobs", "1", "--cargo-cache")
        command[command.index("--max-seconds") + 1] = "90"
        command[command.index("--") + 1:] = [
            "cargo", "test", "--lib", "--offline", "--locked", "--message-format=json", "--", "--exact", "count"]
        command[command.index("--ram-mib") + 1] = "1024"
        command[command.index("--commit-mib") + 1] = "1024"
        command[command.index("--write-mib") + 1] = "work=128"
        receipts = []
        for index, expected in enumerate([b"A", b"AA", b"AAA", b"AAAA", b"AAAAB"]):
            if index == 4:
                source.write_text(program.replace('b"A"', 'b"B"'), encoding="utf-8")
                git("commit", "-qam", "changed input")
            fail = index == 2
            run = subprocess.run(command, cwd=repo, env=dict(env, FAIL_SMOKE="1") if fail else env,
                                 capture_output=True, text=True, timeout=120)
            self.assertEqual(run.returncode, 101 if fail else 0, run.stderr)
            self.assertIn("1 failed" if fail else "1 passed", run.stdout)
            self.assertEqual(cases.read_bytes(), expected)
            events = [json.loads(line) for line in run.stderr.splitlines() if line.startswith('{"')]
            target, = (event for event in events if "cargo_target" in event)
            self.assertEqual(target["verified_reuse"], index in (1, 2))
            # CI forces terminal colors. Read Cargo's artifact decision
            # directly instead of parsing a localized, colored progress line.
            messages = [json.loads(line) for line in run.stdout.splitlines() if line.startswith('{"')]
            fresh = [m["fresh"] for m in messages if m.get("reason") == "compiler-artifact"
                     and m["target"]["name"] == "queue_smoke" and m["profile"]["test"]]
            self.assertEqual(fresh, [index in (1, 2)], run.stdout)
            self.assertEqual(events[-1]["exit_code"], run.returncode)
            receipts.append(f"dev queue offline Cargo {index + 1}: {expected!r}, exit {run.returncode}, "
                            f"reuse {target['verified_reuse']}, fresh {fresh[0]}, {events[-1]['total_seconds']}s")
            self.assertFalse(self.rows())
        evidence("\n".join(receipts))
