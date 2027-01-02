"""Core slots beside the v1 host reservation: claims, queue, suspension under timed work, declarations.

Ported from spellbench python/tests/test_host_slots.py (pytest) to unittest, which the kernel's shard runner
discovers. Test bodies keep spellbench's plain asserts so the two files compare line by line; spellbench's
usable_cpus() test is left out because it imports spellbench. Every test uses its own temporary root."""
import errno
import json
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from contextlib import ExitStack, contextmanager
from datetime import datetime, timedelta, timezone
from functools import partial
from io import StringIO
from itertools import product
from pathlib import Path
from queue import Queue
from unittest.mock import MagicMock, patch

TOOLS = Path(__file__).resolve().parents[1] / "tools"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
import host_slots_v1 as slots

TOKEN = "0123456789abcdef0123456789abcdef"
CPUS = slots.current_affinity()
needs_two = unittest.skipIf(len(CPUS) < 2, "needs at least two usable CPUs")
needs_three = unittest.skipIf(len(CPUS) < 3, "needs at least three usable CPUs")


def lock(root, token=TOKEN, cores=None):
    record = {"schema": slots.LOCK_SCHEMA, "token": token, "lane": "board", "work_id": "run-1",
              "acquired_at": "2026-10-07T00:00:00Z"}
    if cores is not None:
        record["cores"] = cores
    (root / "TESTHOST.lock").write_text(json.dumps(record), encoding="utf-8")


def declare(root, cores, token=TOKEN):
    pid, creation = slots.self_identity()
    digest = slots.token_hash(token)
    slots.write_json(root / f"TESTHOST.slots/share-{digest[:16]}.json", {
        "schema": slots.SCHEMA, "token_sha256": digest, "cores": cores, "pid": pid, "creation_time": creation})


def script(tmp_path, name, body):
    path = tmp_path / name
    path.write_text(f"import json, os, sys, time\nsys.path.insert(0, {str(TOOLS)!r})\nimport host_slots_v1 as h\n"
                    + body, encoding="utf-8")
    return str(path)


def cli(*args, **kwargs):
    return subprocess.Popen([sys.executable, str(TOOLS / "host_slots_v1.py"), *args], stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True, **kwargs)


def wait_for(predicate, timeout=20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.05)
    return False


def counter(path):
    try:
        return int(Path(path).read_text() or 0)
    except (OSError, ValueError):
        return 0


class SlotMutexDeletionTests(unittest.TestCase):
    def test_transient_windows_denial_waits_for_atomic_acquisition(self):
        denied = PermissionError("transient directory acquisition denial")
        denied.winerror = 5
        with tempfile.TemporaryDirectory() as temp, \
                patch.object(slots, "slots_dir", return_value=Path(temp)):
            mutex = slots.Mutex()
            mkdir = Path.mkdir
            attempts = []

            def acquire(path, *args, **kwargs):
                if path == mutex.path:
                    attempts.append(path)
                    self.assertFalse((path / "owner.json").exists())
                    if len(attempts) < 3:
                        raise denied
                return mkdir(path, *args, **kwargs)

            with patch.object(slots, "os", wraps=os) as platform, \
                    patch.object(slots, "self_identity", return_value=(os.getpid(), "creation")), \
                    patch.object(Path, "mkdir", acquire), \
                    patch.object(slots.time, "sleep") as sleep:
                platform.name = "nt"
                with mutex:
                    self.assertEqual(len(attempts), 3)
                    owner = slots.read_json(mutex.path / "owner.json")
                    self.assertEqual(owner["pid"], os.getpid())
                self.assertEqual(sleep.call_count, 2)
            self.assertFalse(mutex.path.exists())

    def test_live_holder_excludes_a_second_holder_until_release(self):
        import threading
        acquired, release, done = (threading.Event() for _ in range(3))
        failures = []
        with tempfile.TemporaryDirectory() as temp, \
                patch.object(slots, "slots_dir", return_value=Path(temp)), \
                patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 2):
            old = slots.Mutex().__enter__()
            thread = None
            try:
                def contender():
                    try:
                        with slots.Mutex():
                            acquired.set()
                            release.wait(2)
                    except BaseException as error:
                        failures.append(error)
                    finally:
                        done.set()

                thread = threading.Thread(target=contender, daemon=True)
                thread.start()
                self.assertFalse(acquired.wait(0.1), "a live holder must exclude the contender")
                self.assertFalse(done.is_set(), f"contender failed rather than waited: {failures}")
                old.__exit__()
                old = None
                self.assertTrue(acquired.wait(2), f"contender did not acquire after deletion: {failures}")
            finally:
                if old is not None:
                    old.__exit__()
                release.set()
                if thread is not None:
                    thread.join(3)
            self.assertFalse(thread.is_alive())
            self.assertEqual(failures, [])

    def test_persistent_windows_denial_expires_without_writing_an_owner(self):
        denied = PermissionError("persistent permission denial")
        denied.winerror = 5
        mutex = object.__new__(slots.Mutex)
        mutex.path = MagicMock()
        mutex.path.mkdir.side_effect = denied
        with patch.object(slots, "os") as platform, \
                patch.object(slots, "self_identity", return_value=(123, "creation")), \
                patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.01), \
                patch.object(slots.time, "monotonic", side_effect=[0, 0.02]), \
                patch.object(slots, "create_json") as write:
            platform.name = "nt"
            with self.assertRaises(PermissionError) as failure:
                mutex.__enter__()
            self.assertIs(failure.exception, denied)
            write.assert_not_called()

    def test_stale_directory_rename_denial_cannot_spin_past_deadline(self):
        for verdict, closed in (("unrecorded", True), ("recorded", False)):
            with self.subTest(verdict=verdict), tempfile.TemporaryDirectory() as temp:
                mutex = object.__new__(slots.Mutex)
                mutex.path = Path(temp) / ".mutex"
                mutex.path.mkdir()
                with patch.object(slots.os, "rename", side_effect=PermissionError("stale rename denied")) as rename, \
                        patch.object(slots, "self_identity", return_value=(123, "creation")), \
                        patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.01), \
                        patch.object(mutex, "_stale", return_value=verdict), \
                        patch.object(slots.time, "monotonic", side_effect=[0, 0, 0.02]), \
                        patch.object(slots.time, "sleep"), \
                        patch.object(slots, "create_json") as write:
                    with self.assertRaises(TimeoutError):
                        mutex.__enter__()
                    rename.assert_called_once()
                    self.assertEqual([call.args for call in write.call_args_list],
                                     [(mutex.path / "owner.json", slots.NO_PROCESS)] if closed else [])

    def test_other_permission_errors_do_not_retry_or_write_an_owner(self):
        for platform_name, winerror in [("posix", 5), ("nt", 87)]:
            with self.subTest(platform=platform_name, winerror=winerror):
                denied = PermissionError("different refusal")
                denied.winerror = winerror
                mutex = object.__new__(slots.Mutex)
                mutex.path = MagicMock()
                mutex.path.mkdir.side_effect = denied
                with patch.object(slots, "os") as platform, \
                        patch.object(slots, "self_identity", return_value=(123, "creation")), \
                        patch.object(slots, "create_json") as write, \
                        patch.object(slots.time, "sleep") as sleep:
                    platform.name = platform_name
                    with self.assertRaises(PermissionError):
                        mutex.__enter__()
                    write.assert_not_called()
                    sleep.assert_not_called()


class MutexSignalTests(unittest.TestCase):
    """SIGINT and SIGTERM raise wherever the program is. Inside the mutex, that would leave it with a live owner."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = patch.object(slots, "slots_dir", return_value=Path(self.temp.name))
        root.start()
        self.addCleanup(root.stop)
        self.path = slots.Mutex().path
        previous = signal.signal(signal.SIGINT, signal.default_int_handler)
        self.addCleanup(signal.signal, signal.SIGINT, previous)

    def interrupt_at(self, moment):
        """Patches under which one Ctrl+C arrives at this moment of taking or releasing the mutex."""
        write, unlink, sent = slots.create_json, Path.unlink, []

        def arrive(now):
            if now == moment and not sent:
                sent.append(now)
                signal.raise_signal(signal.SIGINT)

        def create_json(path, value):
            arrive("made")
            write(path, value)
            arrive("owned")

        def remove(path, *args, **kwargs):
            unlink(path, *args, **kwargs)
            if path.name == "owner.json":
                arrive("leaving")

        stack = ExitStack()
        stack.enter_context(patch.object(slots, "create_json", create_json))
        stack.enter_context(patch.object(Path, "unlink", remove))
        return stack, arrive

    def test_a_signal_waits_until_the_mutex_is_released(self):
        for moment in ("made", "owned", "held", "leaving"):
            with self.subTest(moment=moment):
                patches, arrive = self.interrupt_at(moment)
                done = []
                with patches, self.assertRaises(KeyboardInterrupt):
                    with slots.Mutex():
                        arrive("held")
                        done.append("the body went on")
                self.assertEqual(done, ["the body went on"])
                self.assertFalse(self.path.exists())
                self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)

    def test_waiting_for_another_holder_can_be_interrupted(self):
        pid, creation = slots.self_identity()
        self.path.mkdir()
        slots.write_json(self.path / "owner.json", {"pid": pid, "creation_time": creation})
        timer = threading.Timer(0.3, signal.raise_signal, [signal.SIGINT])
        started = time.monotonic()
        with self.assertRaises(KeyboardInterrupt):
            timer.start()
            with slots.Mutex():
                self.fail("another holder still had it")
        timer.join()
        self.assertLess(time.monotonic() - started, 10)
        self.assertTrue((self.path / "owner.json").exists())
        self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)

    def test_it_works_outside_the_main_thread_and_keeps_an_ignored_signal_ignored(self):
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        seen = []

        def use():
            with slots.Mutex():
                seen.append(signal.getsignal(signal.SIGINT))

        use()
        thread = threading.Thread(target=use)
        thread.start()
        thread.join(10)
        self.assertEqual(seen, [signal.SIG_IGN, signal.SIG_IGN])
        self.assertFalse(self.path.exists())

    def stop_handlers(self):
        """One handler for both signals, which ends the program like a runner's. Returns the signals it got."""
        got = []

        def stop(signum, _frame):
            got.append(signum)
            raise SystemExit(128 + signum)

        for sig in (signal.SIGINT, signal.SIGTERM):
            self.addCleanup(signal.signal, sig, signal.signal(sig, stop))
        return got, stop

    def test_two_different_signals_are_both_delivered_once(self):
        got, stop = self.stop_handlers()
        for first, second in ((signal.SIGINT, signal.SIGTERM), (signal.SIGTERM, signal.SIGINT)):
            with self.subTest(first=first):
                got.clear()
                with self.assertRaises(SystemExit), slots.Mutex():
                    for sig in (first, second, first):
                        signal.raise_signal(sig)
                self.assertEqual(got, [first, second])
                self.assertEqual([signal.getsignal(s) for s in (first, second)], [stop, stop])

    def test_a_signal_that_comes_while_the_handlers_are_changed_raises_and_later_ones_too(self):
        """It raises before every handler is replaced or put back. None may be left that swallows signals."""
        got, stop = self.stop_handlers()
        install = signal.signal
        for number in range(1, 5):                   # two are replaced, two are put back
            with self.subTest(change=number):
                changes = []
                got.clear()

                def change(sig, handler):
                    previous = install(sig, handler)
                    changes.append(sig)
                    if len(changes) == number:
                        signal.raise_signal(sig)
                    return previous

                with patch.object(signal, "signal", change), self.assertRaises(SystemExit), slots.Mutex():
                    pass
                self.assertEqual(got, [changes[-1]])
                self.assertFalse(self.path.exists())
                for sig in (signal.SIGINT, signal.SIGTERM):
                    with self.assertRaises(SystemExit):
                        signal.raise_signal(sig)
                self.assertEqual(got[1:], [signal.SIGINT, signal.SIGTERM])
                for sig in (signal.SIGINT, signal.SIGTERM):
                    install(sig, stop)

    def test_a_kept_signal_outlives_another_one_that_comes_while_the_handlers_are_put_back(self):
        got, stop = self.stop_handlers()
        install = signal.signal
        for kept, fresh in ((signal.SIGTERM, signal.SIGINT), (signal.SIGINT, signal.SIGTERM)):
            for number in (3, 4):                    # two are replaced, two are put back
                with self.subTest(kept=kept, change=number):
                    changes = []
                    got.clear()

                    def change(sig, handler):
                        previous = install(sig, handler)
                        changes.append(sig)
                        if len(changes) == number:
                            signal.raise_signal(fresh)
                        return previous

                    with patch.object(signal, "signal", change), self.assertRaises(SystemExit), slots.Mutex():
                        signal.raise_signal(kept)
                    self.assertEqual(got, [fresh, kept])
                    self.assertFalse(self.path.exists())
                    for sig in (signal.SIGINT, signal.SIGTERM):
                        install(sig, stop)

    @unittest.skipIf(os.name == "nt", "POSIX signals")
    def test_the_default_action_ends_the_process_after_the_release(self):
        body = ("import signal\n"
                "from pathlib import Path\n"
                "h.slots_dir = lambda: Path(sys.argv[1])\n"
                "with h.Mutex():\n"
                "    os.kill(os.getpid(), signal.SIGTERM)\n"
                "    print('still in the mutex', flush=True)\n"
                "print('not reached')\n")
        registry = Path(self.temp.name) / "registry"
        done = subprocess.run([sys.executable, script(Path(self.temp.name), "default.py", body), str(registry)],
                              stdout=subprocess.PIPE, text=True, timeout=30)
        self.assertEqual((done.returncode, done.stdout), (-signal.SIGTERM, "still in the mutex\n"))
        self.assertEqual(list(registry.iterdir()), [])

    def test_a_failed_owner_record_leaves_no_mutex(self):
        with patch.object(slots, "create_json", side_effect=OSError("disk full")), self.assertRaises(OSError):
            slots.Mutex().__enter__()
        self.assertFalse(self.path.exists())
        self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)

    def test_an_interrupt_during_admission_leaves_no_claim_and_no_ticket(self):
        events = []

        def event(kind, *_args, **_kwargs):
            events.append(kind)
            if kind == "admit":
                signal.raise_signal(signal.SIGINT)

        slots.write_json(slots.slots_dir() / "config.json", {"cores": str(min(CPUS))})
        with patch.object(slots, "_event", event), \
                patch.object(slots, "timed_state", return_value={"held": False, "cores": []}), \
                self.assertRaises(KeyboardInterrupt):
            slots.run("build", "job", 1, [sys.executable, "-c", "raise SystemExit('it must not start')"])
        self.assertEqual(events, ["admit", "end"])
        self.assertEqual([p.name for p in slots.slots_dir().iterdir() if p.name != "config.json"], [])

    @needs_two
    def test_an_interrupted_admission_of_a_lender_removes_its_marker(self):
        def event(kind, *_args, **_kwargs):
            if kind == "admit":
                markers.extend(slots.slots_dir().glob(f"{slots.LENDING_MARKER}*.json"))
                signal.raise_signal(signal.SIGINT)

        markers = []
        slots.write_json(slots.slots_dir() / "config.json",
                         {"cores": ",".join(map(str, sorted(CPUS)[:2])), "lending": True})
        with patch.object(slots, "_event", event), \
                patch.object(slots, "timed_state", return_value={"held": False, "cores": []}), \
                self.assertRaises(KeyboardInterrupt):
            slots.run("build", "job", 2, [sys.executable, "-c", "raise SystemExit('it must not start')"],
                      shared=True, min_cores=1)
        self.assertEqual(len(markers), 1)
        self.assertEqual([p.name for p in slots.slots_dir().iterdir() if p.name != "config.json"], [])

    def test_a_request_that_gives_up_keeps_the_claim_of_a_running_one_with_the_same_id(self):
        """It finds no room, or it finds room as a backfill when its wait limit has just passed."""
        folder, own, core = slots.slots_dir(), "a" * 32, min(CPUS)
        pid, creation = slots.self_identity()
        owner = {"schema": slots.SCHEMA, "pid": pid, "creation_time": creation, "background": False}
        slots.write_json(folder / "config.json", {"cores": str(core)})
        record = {**owner, "id": own, "lane": "build", "work_id": "job", "cores": [core], "state": "running"}
        slots.write_json(folder / f"claim-{own}.json", record)
        for backfill in (False, True):
            if backfill:
                slots.write_json(folder / f"queue-{1:020d}-{'b' * 32}.json",
                                 {**owner, "id": "b" * 32, "lane": "build", "work_id": "head", "cores_wanted": 1,
                                  "max_seconds": 3600.0, "on_overdue": "kill"})
            with self.subTest(backfill=backfill), patch.object(slots, "time", wraps=time) as clock, \
                    patch.object(slots, "timed_state", return_value={"held": False, "cores": []}), \
                    patch.object(slots, "backfill_admission") as decide, patch.object(slots, "_event") as event:
                clock.monotonic.return_value = 1000.0

                def late(*_args):
                    clock.monotonic.return_value = 1002.0
                    return [core], None

                decide.side_effect = late
                with self.assertRaises(slots.NoRoom):
                    slots.run("build", "job", 1, [sys.executable, "-c", "pass"], claim_id=own, max_seconds=60.0,
                              on_overdue="kill", wait=backfill, wait_timeout=1.0)
                self.assertEqual(decide.called, backfill)
                self.assertEqual(slots.read_json(folder / f"claim-{own}.json"), record)
                event.assert_not_called()
                self.assertEqual(list(folder.glob(f"queue-*-{own}.json")), [])


class StaleMutexTests(unittest.TestCase):
    """A runner that waits too long for the mutex ends its own command, so a mutex left behind must not cost that."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = patch.object(slots, "slots_dir", return_value=Path(self.temp.name))
        root.start()
        self.addCleanup(root.stop)
        self.path = slots.Mutex().path

    def test_waiters_outlast_a_mutex_without_an_owner(self):
        """Its holder was killed between the mkdir and its record. It counts as left behind after the stale limit, and
        somebody may have been waiting for it since the mkdir."""
        self.assertGreaterEqual(slots.MUTEX_TIMEOUT_SECONDS, slots.MUTEX_STALE_SECONDS + 10)

    def test_a_late_waiter_does_not_remove_the_mutex_of_a_new_holder(self):
        """Two waiters judge one mutex stale. The first removes it and a new holder takes it. The second is late."""
        self.path.mkdir()
        slots.write_json(self.path / "owner.json", {"pid": 2 ** 22 + 1, "creation_time": 1})
        pid, creation = slots.self_identity()
        judge, verdicts = slots.Mutex._stale, []

        def stale(mutex):
            verdicts.append(judge(mutex))
            if len(verdicts) == 1:      # right after the late waiter's look
                shutil.rmtree(self.path)
                self.path.mkdir()
                slots.write_json(self.path / "owner.json", {"pid": pid, "creation_time": creation})
            return verdicts[-1]

        with patch.object(slots.Mutex, "_stale", stale), \
                patch.object(slots, "process_state", side_effect=lambda p, _c: "alive" if p == pid else "absent"), \
                patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.5), self.assertRaises(TimeoutError):
            slots.Mutex().__enter__()
        self.assertTrue(verdicts[0])
        self.assertEqual(slots.read_json(self.path / "owner.json"), {"pid": pid, "creation_time": creation})

    def test_a_holder_that_stood_still_leaves_the_mutex_of_the_next_one_alone(self):
        """It has made the mutex and stands still before it records itself. A waiter removes the mutex in the meantime."""
        write, following = slots.create_json, {"pid": 1, "creation_time": 1}

        def create_json(path, value):
            shutil.rmtree(self.path)
            try:
                write(path, value)
            finally:
                self.path.mkdir()
                write(path, following)

        with patch.object(slots, "create_json", create_json), self.assertRaises(FileNotFoundError):
            slots.Mutex().__enter__()
        self.assertEqual(slots.read_json(self.path / "owner.json"), following)

    def test_one_process_at_a_time_removes_it_and_a_killed_one_does_not_block_the_others(self):
        self.path.mkdir()
        slots.write_json(self.path / "owner.json", {"pid": 2 ** 22 + 1, "creation_time": 1})
        remover = script(Path(self.temp.name), "remover.py", (
            "guard = os.open(sys.argv[1], os.O_RDONLY | os.O_CREAT, 0o666)\n"
            "h._lock_now(guard)\n"
            "print('locked', flush=True)\n"
            "time.sleep(600)\n"))
        proc = subprocess.Popen([sys.executable, remover, str(self.path.with_name(".mutex.breaking"))],
                                stdout=subprocess.PIPE, text=True)
        try:
            self.assertEqual(proc.stdout.readline().strip(), "locked")
            with patch.object(slots, "process_state", return_value="absent"):
                self.assertFalse(slots.Mutex()._break())
                self.assertTrue(self.path.exists())
                proc.kill()
                proc.wait()
                self.assertTrue(wait_for(slots.Mutex()._break))
                self.assertFalse(self.path.exists())
        finally:
            proc.kill()
            proc.wait()
            proc.stdout.close()


class SlotClock:
    """Stands in for the tool's `time`. Both of its times move together, and only when a test moves them or the tool
    sleeps, so a loaded machine never uses up a time limit. A test makes a directory old with os.utime."""

    def __init__(self):
        self.now, self.wall, self.lock = 1000.0, time.time(), threading.Lock()

    def monotonic(self):
        return self.now

    def time(self):
        return self.wall

    def advance(self, seconds):
        with self.lock:
            self.now += seconds
            self.wall += seconds

    def sleep(self, seconds):
        time.sleep(seconds)
        self.advance(seconds)


class StalledMutexCase(unittest.TestCase):
    """#1908: A makes the mutex directory and stands still before it records itself as the owner. Each test resumes it at
    a fixed moment. A is this thread, B runs in another one, and both identities are made up."""

    A, B = (2 ** 22 + 11, 101), (2 ** 22 + 12, 102)
    real_state = staticmethod(slots.process_state)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.folder, self.main, self.alive = Path(self.temp.name), threading.get_ident(), {self.A, self.B}
        self.clock = SlotClock()
        for name, value in (
                ("slots_dir", lambda: self.folder),
                ("self_identity", lambda: self.A if threading.get_ident() == self.main else self.B),
                ("process_state", lambda pid, creation: "alive" if (pid, creation) in self.alive else "absent"),
                ("time", self.clock)):
            patcher = patch.object(slots, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.path, self.write = slots.Mutex().path, slots.create_json
        for sig in (signal.SIGINT, signal.SIGTERM):      # a test can end while A holds the mutex, and its signals
            self.addCleanup(signal.signal, sig, signal.getsignal(sig))
        signal.signal(signal.SIGINT, signal.default_int_handler)

    def owner(self):
        record = slots.read_json(self.path / "owner.json")
        return record and (record["pid"], record["creation_time"])

    def expire(self):
        """The directory looks older than the stale limit."""
        old = self.clock.wall - slots.MUTEX_STALE_SECONDS - 60
        os.utime(self.path, (old, old))

    def refused_removal(self):
        """A patch under which the directory cannot be renamed, as while another process has a file in it open."""
        rename = os.rename

        def refused(source, target):
            if Path(source) == self.path:
                raise PermissionError("open elsewhere")
            rename(source, target)

        return patch.object(slots.os, "rename", refused)

    def almost_time_out(self):
        """Who is waiting now has half a second left."""
        self.clock.advance(slots.MUTEX_TIMEOUT_SECONDS - 0.5)

    def start(self, action):
        """Run it in B's thread. Returns the thread and the list that gets its result or its exception."""
        out = []

        def run():
            try:
                out.append(action())
            except BaseException as error:
                out.append(error)

        thread = threading.Thread(target=run, daemon=True)
        thread.start()
        return thread, out

    def finish(self, thread, out):
        thread.join(60)
        self.assertFalse(thread.is_alive())
        return out[0]

    def elsewhere(self, action):
        return self.finish(*self.start(action))

    def stall(self, meanwhile):
        """A patch under which `meanwhile` happens while A stands still, right before its first owner record."""
        pending = [meanwhile]

        def create_json(path, value):
            if threading.get_ident() == self.main and pending:
                pending.pop()()
            self.write(path, value)

        return patch.object(slots, "create_json", create_json)

    def replace(self):
        """B finds the directory abandoned and takes the mutex."""
        self.expire()
        self.holder = self.elsewhere(slots.Mutex().__enter__)
        self.assertIsInstance(self.holder, slots.Mutex)
        self.assertEqual(self.owner(), self.B)

    def assert_b_alone_until_it_releases(self):
        self.assertEqual(self.owner(), self.B)
        self.assertEqual([p.name for p in self.path.iterdir()], ["owner.json"])
        self.assertIsNone(self.elsewhere(self.holder.__exit__))
        self.assertFalse(self.path.exists())
        with slots.Mutex():
            self.assertEqual(self.owner(), self.A)
        self.assertFalse(self.path.exists())
        self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)


class StalledPublicationTests(StalledMutexCase):
    """Each of these fails without the correction."""

    def test_a_late_record_does_not_replace_the_next_holder(self):
        def meanwhile():
            self.replace()
            self.almost_time_out()

        started = self.clock.monotonic()
        with self.stall(meanwhile), self.assertRaises(TimeoutError):          # A waits for B like anybody else
            slots.Mutex().__enter__()
        self.assertLess(self.clock.monotonic() - started, slots.MUTEX_TIMEOUT_SECONDS + 1)
        self.assert_b_alone_until_it_releases()

    def test_a_late_record_that_fails_does_not_remove_the_next_holder(self):
        def meanwhile():
            self.replace()
            raise PermissionError("simulated")

        with self.stall(meanwhile), self.assertRaisesRegex(PermissionError, "simulated"):
            slots.Mutex().__enter__()
        self.assert_b_alone_until_it_releases()

    def test_a_signal_during_the_stall_arrives_and_leaves_the_next_holder_alone(self):
        def meanwhile():
            self.replace()
            signal.raise_signal(signal.SIGINT)

        with self.stall(meanwhile), self.assertRaises(KeyboardInterrupt):
            slots.Mutex().__enter__()
        self.assert_b_alone_until_it_releases()

    def test_a_late_record_in_a_directory_without_an_owner_wins_it(self):
        """B has made its own directory but not recorded itself when A resumes. A is the owner, and B has to wait."""
        made, resume = threading.Event(), threading.Event()
        write = self.write

        def paused(path, value):
            if threading.get_ident() != self.main:
                made.set()
                self.assertTrue(resume.wait(60))
            write(path, value)

        def meanwhile():
            self.expire()
            self.contender = self.start(slots.Mutex().__enter__)
            self.assertTrue(made.wait(60))

        self.write = paused
        self.addCleanup(resume.set)
        with self.stall(meanwhile), slots.Mutex():
            self.assertEqual(self.owner(), self.A)
            self.almost_time_out()
            resume.set()
            self.assertIsInstance(self.finish(*self.contender), TimeoutError)
            self.assertEqual(self.owner(), self.A)
        self.assertFalse(self.path.exists())

    def test_a_late_record_cannot_slip_in_while_the_directory_is_removed(self):
        """B has judged the directory abandoned and is about to rename it when A resumes."""
        rename, about_to, go_on = os.rename, threading.Event(), threading.Event()

        def paused(source, target):
            if Path(source) == self.path:
                about_to.set()
                self.assertTrue(go_on.wait(60))
            rename(source, target)

        def meanwhile():
            self.expire()
            self.remover = self.start(slots.Mutex()._break)
            self.assertTrue(about_to.wait(60))
            self.almost_time_out()

        with patch.object(slots.os, "rename", paused), self.stall(meanwhile):
            try:
                with self.assertRaises(TimeoutError, msg="A took a mutex that is being removed"):
                    slots.Mutex().__enter__()
            finally:
                go_on.set()
                self.assertIs(self.finish(*self.remover), True)
        self.assertFalse(self.path.exists())

    def test_a_release_leaves_an_owner_that_recorded_itself_in_between(self):
        """B has removed its record but not yet the directory when A resumes and records itself there."""
        unlink, late = Path.unlink, [{"pid": self.A[0], "creation_time": self.A[1]}]

        def remove(path, *args, **kwargs):
            unlink(path, *args, **kwargs)
            if path == self.path / "owner.json" and late:
                self.write(path, late.pop())

        holder = self.elsewhere(slots.Mutex().__enter__)
        with patch.object(Path, "unlink", remove):
            self.assertIsNone(self.elsewhere(holder.__exit__))
        self.assertEqual(self.owner(), self.A)

    def test_a_waiter_judges_and_removes_the_same_directory(self):
        """The record is there when B starts to look. Before B reads it, its holder leaves, and a third launcher makes the
        directory and stands still. That one resumes right before the removal."""
        read, rename, late = slots.read_shared, os.rename, []
        self.path.mkdir()
        self.write(self.path / "owner.json", {"pid": self.A[0], "creation_time": self.A[1]})

        def changed(path):
            if not late:
                late.append("made")
                (self.path / "owner.json").unlink()
                self.path.rmdir()
                self.path.mkdir()
                self.expire()
            return read(path)

        def resumed(source, target):
            if Path(source) == self.path:
                try:
                    self.write(self.path / "owner.json", {"pid": self.A[0], "creation_time": self.A[1]})
                    late.append("recorded itself in a directory that is being removed")
                except FileExistsError:
                    late.append("refused")
            rename(source, target)

        with patch.object(slots, "read_shared", changed), patch.object(slots.os, "rename", resumed):
            self.assertIs(self.elsewhere(slots.Mutex()._break), True)
        self.assertEqual(late, ["made", "refused"])
        self.assertFalse(self.path.exists())

    def test_a_holder_that_ends_while_it_is_judged_does_not_cost_the_next_one_the_mutex(self):
        """B has read A's record and stands still before it looks for A's process. A releases the mutex and ends, and a
        third launcher records itself."""
        third, state, judged = (2 ** 22 + 13, 103), slots.process_state, []
        slots.Mutex().__enter__()

        def process_state(pid, creation):
            if not judged:
                judged.append((pid, creation))
                (self.path / "owner.json").unlink()
                self.path.rmdir()
                self.alive.symmetric_difference_update({self.A, third})
                self.path.mkdir()
                self.write(self.path / "owner.json", {"pid": third[0], "creation_time": third[1]})
            return state(pid, creation)

        with patch.object(slots, "process_state", process_state):
            self.elsewhere(slots.Mutex()._break)
        self.assertEqual(judged, [self.A])
        self.assertEqual(self.owner(), third)

    def test_a_record_that_cannot_be_read_does_not_cost_its_holder_the_mutex(self):
        """B has held the mutex for longer than the stale limit."""
        for error in (OSError(errno.EIO, "simulated"), PermissionError(errno.EACCES, "simulated")):
            with self.subTest(error=type(error).__name__):
                self.holder = self.elsewhere(slots.Mutex().__enter__)
                self.expire()
                self.assertFalse(slots.Mutex()._stale())
                with patch.object(slots, "read_shared", side_effect=error), \
                        patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.5), self.assertRaises(TimeoutError):
                    slots.Mutex().__enter__()
                self.assert_b_alone_until_it_releases()

    def test_a_late_launcher_does_not_go_on_after_its_time_limit(self):
        def meanwhile():
            self.replace()
            self.clock.advance(slots.MUTEX_TIMEOUT_SECONDS + 1)

        create = self.write

        def refused(path, value):
            try:
                create(path, value)
            except FileExistsError:                   # B leaves right after A has found its record
                self.elsewhere(self.holder.__exit__)
                raise

        self.write = refused
        with self.stall(meanwhile), self.assertRaises(TimeoutError):
            slots.Mutex().__enter__()
        self.assertFalse(self.path.exists())

    def test_a_waiter_does_not_go_on_after_a_removal_that_passed_its_time_limit(self):
        self.path.mkdir()
        self.expire()
        remove = slots.Mutex._break

        def slow(mutex):
            self.clock.advance(slots.MUTEX_TIMEOUT_SECONDS + 1)
            return remove(mutex)

        with patch.object(slots.Mutex, "_break", slow), self.assertRaises(TimeoutError):
            slots.Mutex().__enter__()
        self.assertFalse(self.path.exists())

    @unittest.skipIf(os.name == "nt", "Windows creates the record with a rename")
    def test_a_refused_hard_link_is_reported_as_what_is_known_and_nothing_is_left(self):
        for code, error, text in (
                (errno.EOPNOTSUPP, slots.Refused, "no hard links"), (errno.ENOSYS, slots.Refused, "no hard links"),
                (errno.EPERM, OSError, "permission.*or.*hard link"), (errno.EACCES, OSError, "permission.*or.*hard link"),
                (errno.EXDEV, OSError, "mount.*or.*hard link")):
            with self.subTest(errno=errno.errorcode[code]), \
                    patch.object(slots.os, "link", side_effect=OSError(code, os.strerror(code))):
                with self.assertRaisesRegex(error, text) as failure:
                    slots.Mutex().__enter__()
                if error is OSError:
                    self.assertEqual(failure.exception.errno, code)
                    self.assertIn(str(self.path / "owner.json"), str(failure.exception))
            self.assertEqual(list(self.folder.iterdir()), [])
        self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)

    @contextmanager
    def pauses(self, meanwhile=None):
        """A pause only moves the clock, and the list gets its length. `meanwhile` happens during the first one."""
        pending, lengths = [meanwhile] if meanwhile else [], []

        def sleep(seconds):
            lengths.append(seconds)
            self.clock.advance(seconds)
            if pending:
                pending.pop()()

        with patch.object(self.clock, "sleep", sleep):
            yield lengths

    @contextmanager
    def refused(self, step, seconds):
        """One step of A's release is refused until the tool has paused for so long: reading the record or deleting it,
        as while a scanner has it open on Windows, or removing the directory."""
        target = self.path if step == "rmdir" else self.path / "owner.json"
        place = slots if step == "read_shared" else Path
        action, until = getattr(place, step), self.clock.now + seconds

        def refuse(path, *args, **kwargs):
            if path == target and threading.get_ident() == self.main and self.clock.now < until:
                raise PermissionError(errno.EACCES, "simulated")
            return action(path, *args, **kwargs)

        with patch.object(place, step, refuse):
            yield

    def held(self):
        """A has the mutex, whatever an earlier release left."""
        shutil.rmtree(self.path, ignore_errors=True)
        return slots.Mutex().__enter__()

    def test_a_release_that_is_refused_for_a_moment_is_tried_again(self):
        for step in ("read_shared", "unlink", "rmdir"):
            with self.subTest(step=step), patch.object(slots.sys, "stderr", StringIO()) as said:
                mutex = self.held()
                with self.pauses() as pauses, self.refused(step, 0.3):
                    mutex.__exit__()
                self.assertFalse(self.path.exists())
                self.assertGreater(sum(pauses), 0.299)
                self.assertEqual(said.getvalue(), "")

    def test_a_release_that_stays_refused_says_so_and_does_not_raise(self):
        for stderr in (StringIO(), None):
            with self.subTest(stderr=stderr), patch.object(slots.sys, "stderr", stderr), \
                    patch.object(slots.sys, "stdout", StringIO()) as stdout:
                mutex = self.held()
                with self.pauses() as pauses, self.refused("unlink", 10 ** 9):
                    mutex.__exit__()
                self.assertGreater(sum(pauses), slots.FILE_RETRY_SECONDS - 0.001)
                self.assertLess(sum(pauses), 2 * slots.FILE_RETRY_SECONDS)
                self.assertEqual(stdout.getvalue(), "")
                if stderr is not None:
                    self.assertEqual(stderr.getvalue().count("\n"), 1)
                    for part in (str(self.path), str(os.getpid()), "simulated", "Do not delete"):
                        self.assertIn(part, stderr.getvalue())
            self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)
            self.assertEqual(self.owner(), self.A)

    def test_a_directory_that_cannot_be_removed_at_a_release_is_left_after_about_a_second(self):
        with patch.object(slots.sys, "stderr", StringIO()) as said, self.pauses() as pauses, \
                self.refused("rmdir", 10 ** 9), slots.Mutex():
            pass
        self.assertEqual(list(self.path.iterdir()), [])
        self.assertGreater(sum(pauses), slots.FILE_RETRY_SECONDS - 0.001)
        self.assertLess(sum(pauses), 2 * slots.FILE_RETRY_SECONDS)
        self.assertEqual(said.getvalue(), "")                # the mutex has no holder: a waiter removes it later

    def taken_during_a_pause(self):
        """A person removes the mutex although A is still releasing it, and B takes it."""
        shutil.rmtree(self.path)
        self.holder = self.elsewhere(slots.Mutex().__enter__)
        self.assertIsInstance(self.holder, slots.Mutex)
        self.clock.advance(1)                                # nothing is refused any more

    def test_a_release_leaves_the_record_of_another_holder_alone(self):
        for step in ("read_shared", "unlink", "rmdir"):
            with self.subTest(step=step), patch.object(slots.sys, "stderr", StringIO()) as said:
                mutex = self.held()
                with self.pauses(self.taken_during_a_pause), self.refused(step, 0.5):
                    mutex.__exit__()
                self.assertEqual(said.getvalue(), "")
                self.assert_b_alone_until_it_releases()

    def test_a_release_deletes_only_one_record(self):
        """Another thread of the same process writes an equal one."""
        mutex = self.held()
        with patch.object(self, "B", self.A):
            with self.pauses(self.taken_during_a_pause), self.refused("rmdir", 0.5):
                mutex.__exit__()
            self.assert_b_alone_until_it_releases()

    def test_a_release_without_its_record_removes_only_an_empty_directory(self):
        for record in (None, b"", b"{}"):
            with self.subTest(record=record), self.pauses() as pauses:
                mutex = self.held()
                (self.path / "owner.json").unlink()
                if record is not None:
                    (self.path / "owner.json").write_bytes(record)
                mutex.__exit__()
                self.assertEqual(self.path.exists(), record is not None)
                self.assertEqual(pauses, [])


class StalledMutexRecoveryTests(StalledMutexCase):
    """Recovery worked before the correction of #1908, and it must go on working."""

    def test_a_late_holder_takes_over_from_a_replacement_that_is_gone(self):
        def meanwhile():
            self.replace()
            self.alive.remove(self.B)

        with self.stall(meanwhile), slots.Mutex():
            self.assertEqual(self.owner(), self.A)
        self.assertFalse(self.path.exists())

    def test_an_abandoned_directory_that_cannot_be_renamed_yet_is_removed_at_the_next_try(self):
        """Otherwise every refused rename would start the stale limit again, and waiters would give up."""
        self.path.mkdir()
        self.expire()
        with self.refused_removal():
            self.assertFalse(slots.Mutex()._break())
        self.assertTrue(self.path.exists())
        with slots.Mutex():
            self.assertEqual(self.owner(), self.A)
        self.assertFalse(self.path.exists())

    def test_every_user_can_remove_a_directory_whose_removal_was_refused(self):
        """Another user's process cannot be examined: its state is unknown while it lives."""
        self.path.mkdir()
        self.expire()
        with self.refused_removal():
            self.assertFalse(slots.Mutex()._break())
        with patch.object(slots, "process_state", side_effect=lambda pid, creation: (
                "unknown" if pid == os.getpid() else self.real_state(pid, creation))):
            self.assertTrue(slots.Mutex()._stale())
            self.assertTrue(slots.Mutex()._break())
        self.assertFalse(self.path.exists())

    def test_a_waiter_that_ends_before_the_removal_does_not_start_the_stale_limit_again(self):
        """It is killed when its temporary file exists, so nothing deletes that file either."""
        self.path.mkdir()
        self.expire()
        write, written = Path.write_text, []

        def killed(path, *args, **kwargs):
            write(path, *args, **kwargs)
            written.append(path)
            raise KeyboardInterrupt

        with patch.object(Path, "write_text", killed), \
                patch.object(slots.os, "remove", side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
            slots.Mutex()._break()
        self.assertEqual([path.exists() for path in written], [True])
        self.assertEqual(slots.Mutex()._stale(), "unrecorded")
        with slots.Mutex():
            self.assertEqual(self.owner(), self.A)
        self.assertFalse(self.path.exists())

    def test_a_late_launcher_leaves_nothing_in_the_directory_of_the_next_holder(self):
        """A has written its temporary file and stands still again. B releases the mutex in the meantime."""
        released = []

        def paused(place, source, target):
            if Path(target).name == "owner.json" and threading.get_ident() == self.main and not released:
                self.assertIsNone(self.elsewhere(self.holder.__exit__))
                released.append(not self.path.exists())
            place(source, target)

        with self.stall(self.replace), ExitStack() as patches:
            for name in ("rename", "link", "replace"):
                patches.enter_context(patch.object(slots.os, name, partial(paused, getattr(os, name))))
            try:
                slots.Mutex().__enter__().__exit__()
            except FileNotFoundError:                 # the directory is gone
                pass
        self.assertEqual(released, [True])
        self.assertEqual([p.name for p in self.folder.iterdir()], [".mutex.breaking"])

    def test_a_removal_also_deletes_old_temporary_files_of_killed_launchers(self):
        names = (".mutex.0a.tmp", ".mutex.0b.tmp", ".claim-1.json.0c.tmp")
        for name in names:
            (self.folder / name).write_text("{", encoding="utf-8")
        old = self.clock.wall - 2 * slots.MUTEX_TIMEOUT_SECONDS - 60
        for name in (names[0], names[2]):
            os.utime(self.folder / name, (old, old))
        self.path.mkdir()
        self.expire()
        with slots.Mutex():
            self.assertEqual(self.owner(), self.A)
        self.assertEqual([name for name in names if (self.folder / name).exists()], [names[1], names[2]])

    def test_a_damaged_owner_record_is_removed_after_the_stale_limit(self):
        self.path.mkdir()
        (self.path / "owner.json").write_bytes(b"")
        self.assertFalse(slots.Mutex()._stale())
        self.expire()
        with slots.Mutex():
            self.assertEqual(self.owner(), self.A)
        self.assertFalse(self.path.exists())


class StalledMutexLimitTests(StalledMutexCase):
    """Cases in which a waiter must wait and leave the directory: it cannot close one without a record, or it cannot tell
    whether the owner is gone."""

    def test_a_full_disk_leaves_the_directory_as_it_is_until_there_is_space(self):
        self.path.mkdir()
        self.expire()

        def full(path, *_args, **_kwargs):
            path.touch()                              # there was space for the name, not for the text
            raise OSError(errno.ENOSPC, "simulated")

        with patch.object(Path, "write_text", full):
            self.assertFalse(slots.Mutex()._break())
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), [".mutex", ".mutex.breaking"])
        self.assertEqual(list(self.path.iterdir()), [])
        self.assertTrue(slots.Mutex()._break())
        self.assertFalse(self.path.exists())

    @unittest.skipIf(os.name == "nt", "POSIX permissions")
    def test_a_directory_that_may_not_be_written_stays_and_the_waiter_gives_up(self):
        """As when another user made it. Nobody can close it, so nobody may remove it."""
        self.path.mkdir()
        self.expire()
        self.path.chmod(0o555)
        self.addCleanup(lambda: self.path.exists() and self.path.chmod(0o755))
        if os.access(self.path, os.W_OK):
            self.skipTest("this user may write everywhere")
        with patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.5), patch.object(slots, "create_json") as create, \
                self.assertRaises(TimeoutError):
            slots.Mutex().__enter__()
        create.assert_not_called()
        self.assertEqual(list(self.path.iterdir()), [])
        self.path.chmod(0o755)
        with slots.Mutex():
            self.assertEqual(self.owner(), self.A)

    def test_the_right_to_write_is_judged_for_the_user_the_process_acts_as(self):
        self.path.mkdir()
        self.expire()
        for known in (True, False):
            with self.subTest(known=known), patch.object(slots.os, "access", return_value=False) as access, \
                    patch.object(slots.os, "supports_effective_ids", {access} if known else set()):
                self.assertFalse(slots.Mutex()._break())
                access.assert_called_once_with(self.path, os.W_OK | os.X_OK, effective_ids=known)
        self.assertTrue(self.path.exists())

    def test_a_waiter_that_cannot_close_the_directory_waits(self):
        """The right to write can go between the look and the closing record. It is not the waiter's own failure."""
        for error in (PermissionError(errno.EACCES, "simulated"), OSError(errno.EXDEV, "simulated")):
            with self.subTest(error=type(error).__name__):
                self.path.mkdir(exist_ok=True)
                self.expire()
                with patch.object(slots, "create_json", side_effect=error) as create, \
                        patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.2), self.assertRaises(TimeoutError):
                    slots.Mutex().__enter__()
                self.assertGreater(create.call_count, 1)
                self.assertEqual({call.args[1]["pid"] for call in create.call_args_list}, {slots.NO_PROCESS["pid"]})
                with slots.Mutex():
                    self.assertEqual(self.owner(), self.A)

    def test_without_hard_links_a_waiter_stops_at_once_with_the_refusal(self):
        """It could not take the mutex afterwards either."""
        self.path.mkdir()
        self.expire()
        if os.name == "nt":
            refusal = patch.object(slots, "create_json", side_effect=slots.Refused("no hard links"))
        else:
            refusal = patch.object(slots.os, "link", side_effect=OSError(errno.EOPNOTSUPP, "simulated"))
        started = self.clock.monotonic()
        with refusal, patch.object(slots.sys, "stderr", StringIO()) as said, \
                patch.dict(os.environ, {slots.ROOT_ENV: self.temp.name, slots.HOST_ENV: "TESTHOST"}):
            self.assertEqual(slots.main(["status"]), slots.EXIT_REFUSED)
        self.assertEqual(self.clock.monotonic(), started)
        self.assertIn("no hard links", json.loads(said.getvalue())["refused"])
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), [".mutex", ".mutex.breaking"])
        self.assertIs(signal.getsignal(signal.SIGINT), signal.default_int_handler)
        self.assertTrue(slots.Mutex()._break())              # the lock for it is free again

    def test_an_owner_that_cannot_be_judged_keeps_the_mutex(self):
        """Its process cannot be examined, or the record is a JSON object that names none."""
        for record in ({"pid": self.B[0], "creation_time": self.B[1]}, {}):
            with self.subTest(record=record):
                self.path.mkdir()
                self.write(self.path / "owner.json", record)
                self.expire()
                unknown = (lambda *_: "unknown") if record else self.real_state
                with patch.object(slots, "process_state", unknown), \
                        patch.object(slots, "MUTEX_TIMEOUT_SECONDS", 0.2), self.assertRaises(TimeoutError):
                    slots.Mutex().__enter__()
                self.assertEqual(slots.read_json(self.path / "owner.json"), record)
                (self.path / "owner.json").unlink()
                self.path.rmdir()


@unittest.skipUnless(sys.platform == "linux", "a real SIGTERM reaches a handler only there")
class MutexSignalProcessTests(unittest.TestCase):
    def test_a_runner_stopped_while_it_takes_the_mutex_ends_at_once_and_releases_its_claim(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            env = {**os.environ, slots.ROOT_ENV: temp, slots.HOST_ENV: "TESTHOST", slots.POLL_ENV: "0.1"}
            registry, hit = root / "TESTHOST.slots", root / "hit"
            registry.mkdir()
            slots.write_json(registry / "config.json", {"cores": str(min(CPUS))})
            runner = script(root, "runner.py", (
                "import signal\n"
                "from pathlib import Path\n"
                "write, hit = h.create_json, Path(sys.argv[1])\n"
                "def create_json(path, value):\n"
                "    write(path, value)\n"
                "    if path.name == 'owner.json' and hit.exists():\n"
                "        hit.unlink()\n"
                "        os.kill(os.getpid(), signal.SIGTERM)\n"
                "h.create_json = create_json\n"
                "sys.exit(h.run('build', 'job', 1, ['/bin/sleep', '600']))\n"))
            proc = subprocess.Popen([sys.executable, runner, str(hit)], env=env)
            try:
                self.assertTrue(wait_for(lambda: any((slots.read_json(p) or {}).get("state") == "running"
                                                     for p in registry.glob("claim-*.json"))))
                hit.touch()
                self.assertEqual(proc.wait(timeout=10), 128 + signal.SIGTERM)
                self.assertFalse(hit.exists())
                self.assertEqual([p.name for p in registry.iterdir() if p.suffix == ".json"], ["config.json"])
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()


class RefusedReleaseProcessTests(unittest.TestCase):
    """The line about a release that failed for good, written by a real process."""

    def test_the_line_never_changes_the_exit_code(self):
        body = ("def refuse(*_, **__):\n    raise PermissionError(13, 'simulated')\n"
                "mutex = h.Mutex().__enter__()\nsys.stdin.read()\nh.Path.unlink = refuse\n"
                "mutex.__exit__()\nsys.exit(7)\n")
        for closed in (False, True):
            with self.subTest(closed=closed), tempfile.TemporaryDirectory() as temp:
                env = {**os.environ, slots.ROOT_ENV: temp, slots.HOST_ENV: "TESTHOST"}
                (Path(temp) / "TESTHOST.slots").mkdir()
                # A standard error that nobody reads: text left in Python's buffer would end the process with 120.
                with subprocess.Popen([sys.executable, "-B", script(Path(temp), "release.py", body)], env=env,
                                      stdin=subprocess.PIPE, stderr=subprocess.PIPE) as process:
                    if closed:
                        process.stderr.close()
                    process.stdin.close()
                    said = b"" if closed else process.stderr.read()
                    self.assertEqual(process.wait(timeout=60), 7, said)
                if not closed:
                    self.assertEqual(said.count(b"\n"), 1, said)
                    self.assertIn(b"cannot release", said)


class SuspensionHandshakeTests(unittest.TestCase):
    def test_failed_windows_suspend_never_acknowledges_vacated_cores(self):
        tree = object.__new__(slots.Tree)
        tree.job, tree.suspended = object(), {}
        tree.members = MagicMock(return_value=[11, 12])
        with patch.object(slots, "os", name="nt") as fake_os, \
                patch.object(slots, "_suspend_pid", side_effect=lambda _, pid, *_args: pid if pid == 11 else None):
            fake_os.name = "nt"
            self.assertFalse(tree.set_suspended(True))
            self.assertEqual(set(tree.suspended), {11})
        with patch.object(slots, "os") as fake_os, \
                patch.object(slots, "_suspend_pid", side_effect=lambda tree, pid, stop, handles: pid):
            fake_os.name = "nt"
            self.assertTrue(tree.set_suspended(True))
            self.assertEqual(set(tree.suspended), {11, 12})

    def test_failed_resume_remains_tracked_for_the_next_attempt(self):
        tree = object.__new__(slots.Tree)
        tree.job, tree.suspended = object(), {11: 11, 12: 12}
        tree.members = MagicMock(return_value=[11, 12])
        with patch.object(slots, "os") as fake_os, \
                patch.object(slots, "_suspend_pid", side_effect=lambda _, pid, *_args: pid if pid == 11 else None):
            fake_os.name = "nt"
            self.assertFalse(tree.set_suspended(False))
            self.assertEqual(set(tree.suspended), {12})
        with patch.object(slots, "os") as fake_os, \
                patch.object(slots, "_suspend_pid", return_value=12):
            fake_os.name = "nt"
            self.assertTrue(tree.set_suspended(False))
            self.assertFalse(tree.suspended)

    def test_start_resume_and_acknowledgement_share_the_admission_mutex(self):
        claim = Path("unused-claim.json")
        for suspend_succeeds in (False, True):
            with self.subTest(suspend_succeeds=suspend_succeeds):
                locked = [False]
                states = []
                class TestMutex:
                    def __enter__(inner):
                        self.assertFalse(locked[0])
                        locked[0] = True
                    def __exit__(inner, *_):
                        locked[0] = False
                child = MagicMock()
                child.wait.side_effect = [subprocess.TimeoutExpired("probe", 0), 0]
                tree = MagicMock()
                tree.cores, tree.suspended = [0], set()
                tree.members.side_effect = [[11], []]
                def start(*_, hold_group):
                    self.assertTrue(locked[0])
                    self.assertTrue(hold_group)
                    return child
                def transition(suspend):
                    self.assertTrue(locked[0])
                    tree.suspended = {11} if suspend and suspend_succeeds else set()
                    return not suspend or suspend_succeeds
                def publish(_claim, state):
                    self.assertTrue(locked[0])
                    states.append(state)
                    return True
                tree.start.side_effect = start
                tree.set_suspended.side_effect = transition
                with patch.object(slots, "Tree", return_value=tree), \
                        patch.object(slots, "Mutex", TestMutex), \
                        patch.object(slots, "conflicts", side_effect=[False, True, False]), \
                        patch.object(slots, "_set_state_locked", side_effect=publish), \
                        patch.object(slots, "background_busy", return_value=False), \
                        patch.object(slots, "_budget_wait", return_value=False), \
                        patch.object(slots, "_event"), \
                        patch.object(slots.time, "sleep"), \
                        patch.object(slots.signal, "signal"):
                    self.assertEqual(slots._run_claimed(claim, [0], "normal", ["probe"], None, "x"), 0)
                self.assertEqual(states, ["running", "suspended", "resuming", "running"] if suspend_succeeds
                                 else ["running", "running"])
                tree.kill.assert_not_called()


class ChildCommandTests(unittest.TestCase):
    GIT = os.path.normpath("C:/Program Files/Git/bin/bash.exe")

    def resolve(self, command, path, files):
        env = {"PATH": os.pathsep.join(path), "ProgramFiles": "C:/Program Files"}
        with patch.dict(os.environ, env, clear=True),                 patch.object(slots.os.path, "isfile", lambda name: os.path.normpath(name) in files):
            return slots.child_command(command, windows=True)

    def test_bare_bash_skips_wsl_and_runs_git_bash_from_path(self):
        wsl = os.path.normpath("C:/Windows/System32/bash.exe")
        got = self.resolve(["bash", "run.sh"], ["C:/Windows/System32", "C:/Program Files/Git/bin"], {wsl, self.GIT})
        self.assertEqual([os.path.normpath(got[0]), got[1]], [self.GIT, "run.sh"])

    def test_bare_bash_falls_back_to_the_default_git_install(self):
        got = self.resolve(["bash.exe", "-c", "true"], ["C:/Windows/System32"], {self.GIT})
        self.assertEqual(os.path.normpath(got[0]), self.GIT)
        self.assertEqual(got[1:], ["-c", "true"])

    def test_bare_bash_without_git_bash_is_refused(self):
        with self.assertRaisesRegex(slots.Refused, "WSL"):
            self.resolve(["bash", "run.sh"], ["C:/Windows/System32"], {os.path.normpath("C:/Windows/System32/bash.exe")})

    def test_explicit_wsl_bash_is_refused(self):
        for program in ("C:/Windows/System32/bash.exe", "c:\windows\sysnative\BASH",
                        "C:/Users/u/AppData/Local/Microsoft/WindowsApps/bash.exe"):
            with self.subTest(program=program), self.assertRaisesRegex(slots.Refused, "WSL"):
                self.resolve([program, "run.sh"], [], set())

    def test_other_commands_and_other_platforms_are_unchanged(self):
        self.assertEqual(self.resolve(["python", "x.py"], [], set()), ["python", "x.py"])
        self.assertEqual(self.resolve([self.GIT, "x.sh"], [], set()), [self.GIT, "x.sh"])
        self.assertEqual(slots.child_command(["bash", "x.sh"], windows=False), ["bash", "x.sh"])

    def test_cli_refuses_before_any_ticket(self):
        with tempfile.TemporaryDirectory() as root,                 patch.dict(os.environ, {"HOST_SLOTS_ROOT": root, "HOST_SLOTS_HOST": "TESTHOST"}),                 patch.object(slots, "child_command", side_effect=slots.Refused("WSL's bash")),                 patch.object(slots, "run") as run:
            code = slots.main(["run", "--lane", "l", "--work-id", "w", "--cores", "1", "--", "bash", "x.sh"])
            self.assertEqual(code, slots.EXIT_REFUSED)
            run.assert_not_called()
            self.assertEqual(list(Path(root).rglob("*")), [])


class CoreListTests(unittest.TestCase):
    def test_core_lists_round_trip(self):
        assert slots.parse_cores("0-3,8,11-10") == [0, 1, 2, 3, 8, 11, 10]
        assert slots.format_cores([8, 0, 1, 2, 5, 7]) == "0-2,5,7-8"
        with self.assertRaises(ValueError):
            slots.parse_cores("a-b")

    def test_available_respects_timed_declarations_claims_and_keep_free(self):
        config = {"cores": [7, 6, 5, 4, 3, 2, 1, 0], "keep_free": 2, "priority": "below_normal"}
        free = {"held": False, "cores": []}
        assert slots.available(config, free, []) == [7, 6, 5, 4, 3, 2]
        assert slots.available(config, {"held": True, "cores": None}, []) == []
        assert slots.available(config, {"held": True, "cores": [0, 1, 2, 3]}, []) == [7, 6, 5, 4]
        claims = [{"cores": [7, 6]}]
        assert slots.available(config, {"held": True, "cores": [0, 1, 2, 3]}, claims) == [5, 4]

    def test_topology_lists_every_cpu_once(self):
        rows = slots.topology()
        listed = [cpu for row in rows for cpu in slots.parse_cores(row["cpus"])]
        assert sorted(listed) == list(range(slots.cpu_total()))


class HostSlotsTests(unittest.TestCase):
    def setUp(self):
        tmp_path = Path(tempfile.mkdtemp(prefix="host-slots-"))
        self.addCleanup(shutil.rmtree, tmp_path, ignore_errors=True)
        root = tmp_path / "host-lock"
        root.mkdir()
        env = patch.dict(os.environ, {slots.ROOT_ENV: str(root), slots.HOST_ENV: "TESTHOST", slots.POLL_ENV: "0.1"})
        env.start()
        self.addCleanup(env.stop)
        os.environ.pop(slots.TOKEN_ENV, None)
        (root / "TESTHOST.slots").mkdir()
        slots.write_json(root / "TESTHOST.slots/config.json", {"cores": ",".join(map(str, reversed(CPUS))),
                                                                "lending": True})
        self.host, self.tmp_path = root, tmp_path

    def test_already_admitted_ordinary_claim_waits_past_startup_vacate_deadline(self):
        self.check_draining_admission(timed=False)

    def test_timed_release_lets_the_drainer_resume_ahead_of_the_ordinary_queue(self):
        self.check_draining_admission(timed=True)

    @unittest.skipUnless(sys.platform == "linux", "Linux process groups")
    def test_linux_drainer_resumes_ahead_of_queued_ordinary_work_after_timed_release(self):
        core = min(CPUS)
        claim_id = "a" * 32
        ordinary_id = "b" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        ordinary_claim = slots.slots_dir() / f"claim-{ordinary_id}.json"
        lock_path = self.host / "TESTHOST.lock"
        helper_pid_file, finish = self.tmp_path / "helper.pid", self.tmp_path / "finish"
        helper_done, ordinary_polled = self.tmp_path / "helper.done", self.tmp_path / "ordinary.polled"
        slots.write_json(slots.slots_dir() / "config.json", {"cores": str(core)})
        helper = script(self.tmp_path, "helper.py", (
            "from pathlib import Path\n"
            "Path(sys.argv[1]).write_text(str(os.getpid()))\n"
            "while not Path(sys.argv[2]).exists(): time.sleep(0.01)\n"
            "Path(sys.argv[3]).touch()\n"))
        parent = script(self.tmp_path, "parent.py", (
            "import subprocess\n"
            "subprocess.Popen([sys.executable, *sys.argv[1:]])\n"
            "sys.exit(23)\n"))
        runner = script(self.tmp_path, "runner.py", (
            "import ctypes\n"
            "from pathlib import Path\n"
            "# Reap the orphan locally even on test hosts whose PID 1 does not reap.\n"
            "assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0\n"
            f"code = h.run('linux', 'drain', 1, [sys.executable, *sys.argv[1:]], "
            f"background=True, claim_id={claim_id!r})\n"
            "# The runner owns the group leader until the last helper is dead.\n"
            "helper = int(Path(sys.argv[3]).read_text())\n"
            "reaped = os.waitpid(helper, 0)\n"
            "assert reaped == (helper, 0)\n"
            "sys.exit(code)\n"))
        ordinary_runner = script(self.tmp_path, "ordinary.py", (
            "from pathlib import Path\n"
            "helper_done, polled = map(Path, sys.argv[1:])\n"
            "timed_state = h.timed_state\n"
            "def observe_timed_state():\n"
            "    state = timed_state()\n"
            "    if not state['held']: polled.touch()\n"
            "    return state\n"
            "h.timed_state = observe_timed_state\n"
            "def admitted(_claim):\n"
            "    assert helper_done.exists(), 'ordinary work admitted while the helper was still draining'\n"
            f"sys.exit(h.run('linux', 'ordinary', 1, [sys.executable, '-c', 'pass'], wait=True, "
            f"wait_timeout=15, claim_id={ordinary_id!r}, on_claim=admitted))\n"))
        proc = subprocess.Popen([sys.executable, runner, parent, helper, str(helper_pid_file), str(finish),
                                 str(helper_done)])
        ordinary = None
        try:
            self.assertTrue(wait_for(lambda: counter(helper_pid_file) and
                                     (slots.read_json(claim) or {}).get("draining"), timeout=5))
            with slots.Mutex():
                lock(self.host, cores=[core])
            self.assertTrue(wait_for(lambda: (slots.read_json(claim) or {}).get("state") == "suspended", timeout=5))
            # The stop signal is out before the claim says suspended. A helper that waits for a CPU at that moment shows
            # R until it gets one, but it runs no more of its own code.
            stat = Path(f"/proc/{counter(helper_pid_file)}/stat")
            self.assertTrue(wait_for(lambda: stat.read_text().rsplit(")", 1)[1].split()[0] == "T", timeout=5))
            ordinary = subprocess.Popen([sys.executable, ordinary_runner, str(helper_done), str(ordinary_polled)],
                                        stderr=subprocess.PIPE, text=True)
            self.assertTrue(wait_for(lambda: list(slots.slots_dir().glob(f"queue-*-{ordinary_id}.json")), timeout=5))
            with slots.Mutex():
                lock_path.unlink()
            self.assertTrue(wait_for(lambda: ordinary_polled.exists() and
                                     (slots.read_json(claim) or {}).get("state") == "running", timeout=5))
            with slots.Mutex():
                self.assertFalse(ordinary_claim.exists())
                self.assertTrue(list(slots.slots_dir().glob(f"queue-*-{ordinary_id}.json")))
                self.assertFalse(helper_done.exists())
            finish.touch()
            self.assertEqual(proc.wait(timeout=5), 23)
            self.assertFalse(claim.exists())
            _, err = ordinary.communicate(timeout=5)
            self.assertEqual(ordinary.returncode, 0, err)
        finally:
            if ordinary is not None:
                if ordinary.poll() is None:
                    ordinary.terminate()
                ordinary.communicate(timeout=5)
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)

    def check_draining_admission(self, *, timed):
        core = max(CPUS)
        slots.write_json(slots.slots_dir() / "config.json", {"cores": str(core)})
        ids = {name: digit * 32 for name, digit in zip(("drain", "first", "second"), "abc")}
        lock_path = self.host / "TESTHOST.lock"
        polls, advances, trees = {}, {}, {}
        finished = threading.Event()
        helper_alive = True
        real_monotonic = time.monotonic
        now = real_monotonic()

        def record(name):
            return slots.read_json(slots.slots_dir() / f"claim-{ids[name]}.json")

        def pause():
            name = threading.current_thread().name
            polls[name].put("poll")
            advances[name].get(timeout=10)
            if finished.is_set():
                raise RuntimeError("test finished")

        def launch(name):
            polls[name], advances[name] = Queue(), Queue()
            tree = trees[name] = MagicMock()
            tree.cores, tree.suspended = [core], set()
            tree.members.side_effect = lambda: [120] if name == "drain" and helper_alive else []

            def suspend(stop):
                tree.suspended = {120} if stop else set()
                return True

            tree.set_suspended.side_effect = suspend
            if name == "drain":
                def wait_for_child(timeout):
                    pause()
                    return 23
                tree.start.return_value.wait.side_effect = wait_for_child
            else:
                tree.start.return_value.wait.return_value = 0

            def runner():
                try:
                    polls[name].put(slots.run("lane", name, 1, ["probe"], wait=True,
                                              claim_id=ids[name], background=name == "drain"))
                except BaseException as exc:
                    polls[name].put(exc)

            thread = threading.Thread(target=runner, name=name, daemon=True)
            thread.start()
            stack.callback(thread.join, 11)
            stack.callback(advances[name].put, None)
            stack.callback(finished.set)
            expect(name, "poll")

        def expect(name, expected, *, advance=False):
            if advance:
                advances[name].put(None)
            result = polls[name].get(timeout=10)
            if isinstance(result, BaseException):
                raise result
            self.assertEqual(result, expected, name)

        with ExitStack() as stack:
            stack.enter_context(patch.object(slots, "Tree", side_effect=lambda *_: trees[threading.current_thread().name]))
            stack.enter_context(patch.object(slots, "poll_seconds", return_value=0))
            stack.enter_context(patch.object(slots.signal, "signal"))
            clock = stack.enter_context(patch.object(slots, "time", wraps=time))
            clock.sleep.side_effect = lambda delay: pause() if delay == 0 else time.sleep(delay)
            clock.monotonic.side_effect = lambda: now
            launch("drain")
            if timed:
                lock(self.host, cores=[core])
            launch("first")
            if timed:
                launch("second")
                self.assertIsNone(record("first"))
            else:
                self.assertEqual(record("first")["state"], "suspended")
            expect("drain", "poll", advance=True)
            self.assertEqual(record("drain")["state"], "suspended" if timed else "running")
            self.assertEqual(bool(trees["drain"].suspended), timed)
            if timed:
                lock_path.unlink()
                for name in ("first", "second"):
                    expect(name, "poll", advance=True)
                    self.assertIsNone(record(name), "an ordinary claim took the drainer's acknowledged CPUs")
                expect("drain", "poll", advance=True)
                self.assertFalse(trees["drain"].suspended)
            else:
                now += slots.TIMED_VACATE_SECONDS + 1
                expect("first", "poll", advance=True)
                trees["first"].start.assert_not_called()
            self.assertTrue(record("drain")["draining"])
            helper_alive = False
            expect("drain", 23, advance=True)
            self.assertIsNone(record("drain"))
            expect("first", 0, advance=True)
            if timed:
                expect("second", 0, advance=True)

    def test_start_waits_for_busy_publication_before_launching(self):
        core = max(CPUS)
        claim_id = "a" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        tree = MagicMock()
        tree.cores = [core]
        tree.start.return_value.wait.return_value = 23
        tree.members.return_value = []
        write = slots.write_json
        polls = 0

        def publish(path, record):
            if path == claim and polls == 1 and record["state"] == "running":
                raise PermissionError("cannot replace the suspended record")
            return write(path, record)

        def pause(_delay):
            nonlocal polls
            self.assertEqual(slots.read_json(claim)["state"], "suspended")
            tree.start.assert_not_called()
            polls += 1
            self.assertLessEqual(polls, 2)
            if polls == 1:
                (self.host / "TESTHOST.lock").unlink()

        with patch.object(slots, "Tree", return_value=tree), patch.object(slots, "write_json", side_effect=publish), \
                patch.object(slots, "time", wraps=time) as clock:
            clock.sleep.side_effect = pause
            code = slots.run("lane", "probe", 1, ["probe"], wait=True, claim_id=claim_id,
                             on_claim=lambda _: lock(self.host, cores=[core]))
        self.assertEqual((code, polls), (23, 2))

    @unittest.skipUnless(os.name == "nt", "Windows job suspension")
    def test_drain_requires_complete_suspend_and_busy_publication_before_retrying_resume(self):
        core = max(CPUS)
        claim_id = "c" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        lock_path = self.host / "TESTHOST.lock"
        tree = slots.Tree.__new__(slots.Tree)
        tree.cores, tree.suspended, tree.job = [core], {}, object()
        tree.end_idle_helpers = MagicMock(return_value=[])
        tree.start, tree.kill = MagicMock(), MagicMock()
        group = {110, 120}
        write = slots.write_json
        phase = 0

        def wait_for_main(timeout):
            lock(self.host, cores=[core])
            return 23

        def suspend(tree, pid, stop, handles):
            if not stop:
                self.assertEqual(slots.read_json(claim)["state"], "resuming")
                self.assertGreaterEqual(phase, 3, "resumed without a confirmed busy record")
            return None if (phase == 0 and stop or phase == 3 and not stop) and pid == 120 else pid

        def publish(path, record):
            if path == claim and phase == 2 and record["state"] != "suspended":
                raise PermissionError("cannot replace the suspended record")
            return write(path, record)

        def pause(_delay):
            nonlocal phase
            states = ["running", "suspended", "suspended", "resuming", "running"]
            stopped = [{110}, group, group, {120}, set()]
            self.assertLess(phase, len(states))
            self.assertEqual(slots.read_json(claim)["state"], states[phase])
            self.assertEqual(set(tree.suspended), stopped[phase])
            if phase == 1:
                lock_path.unlink()
            if phase == 4:
                group.clear()
            phase += 1

        tree.start.return_value.wait.side_effect = wait_for_main
        with patch.object(slots, "Tree", return_value=tree), patch.object(slots, "write_json", side_effect=publish), \
                patch.object(slots, "_job_members", side_effect=lambda _: [os.getpid(), *group]), \
                patch.object(slots, "_suspend_pid", side_effect=suspend), patch.object(slots, "time", wraps=time) as clock:
            clock.sleep.side_effect = pause
            self.assertEqual(slots.run("lane", "probe", 1, ["probe"], claim_id=claim_id, background=True), 23)
        self.assertEqual(phase, 5)
        self.assertFalse(claim.exists())

    @unittest.skipUnless(os.name == "nt", "Windows worker adoption")
    def test_adopted_worker_exit_during_suspend_drains_its_helper_before_handoff(self):
        core = max(CPUS)
        slots.write_json(slots.slots_dir() / "config.json", {"cores": str(core)})
        claim_id = "d" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        ordinary = slots.slots_dir() / "claim-ordinary.json"
        ready = self.tmp_path / "worker-ready.json"
        worker = os.getpid() + 1
        tree = MagicMock()
        tree.cores, tree.suspended, tree.job = [core], {worker, 120}, None
        process_state = slots.process_state
        phase = -1
        worker_exited = False

        def suspend(stop):
            nonlocal worker_exited
            if stop:
                worker_exited = True
            tree.suspended = {120} if stop else set()
            return True

        def pause(_delay):
            nonlocal phase
            self.assertTrue(ready.exists())
            if phase == -1:
                # An unreadable first snapshot must leave the newly adopted tree suspended.
                self.assertEqual(slots.read_json(claim)["state"], "suspended")
                tree.set_suspended.assert_not_called()
                phase += 1
                return
            self.assertEqual(slots.read_json(claim)["state"], "running")
            self.assertFalse(tree.suspended)
            if phase == 0:
                pid, creation = slots.self_identity()
                slots.write_json(ordinary, {"id": "ordinary", "pid": pid, "creation_time": creation,
                                            "cores": [core], "state": "running"})
            else:
                self.assertEqual(phase, 1)
                self.assertTrue(slots.read_json(claim)["draining"])
            phase += 1

        tree.set_suspended.side_effect = suspend
        tree.members.side_effect = [OSError("job unavailable"), [120], [120], []]
        with patch.object(slots, "Tree", return_value=tree), patch.object(slots, "time", wraps=time) as clock, \
                patch.object(slots, "process_state", side_effect=lambda pid, creation: (
                    ("absent" if worker_exited else "alive") if pid == worker else process_state(pid, creation))):
            clock.sleep.side_effect = pause
            self.assertEqual(slots.run("lane", "adopt", 1, ["probe"], claim_id=claim_id, background=True,
                                       adopted={"pid": worker, "creation": 42, "ready": str(ready)}), 0)
        self.assertEqual(phase, 2)
        tree.kill.assert_not_called()
        self.assertFalse(claim.exists())
        self.assertFalse(ready.exists())

    @needs_two
    def test_exited_shared_child_drains_when_its_helper_cannot_narrow(self):
        guarantee, extra = sorted(CPUS, reverse=True)[:2]
        claim_id = "e" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        ordinary = slots.slots_dir() / "claim-ordinary.json"
        lock_path = self.host / "TESTHOST.lock"
        tree = MagicMock()
        tree.cores = tree.applied = sorted([guarantee, extra])
        tree.suspended = set()
        tree.set_cores.return_value = False
        phase = 0
        exited_in_suspend = False

        def wait_for_main(timeout):
            if exited_in_suspend:
                return 23
            pid, creation = slots.self_identity()
            slots.write_json(ordinary, {"id": "ordinary", "pid": pid, "creation_time": creation,
                                        "cores": [extra], "state": "suspended"})
            raise subprocess.TimeoutExpired("probe", timeout)

        def suspend(stop):
            nonlocal exited_in_suspend
            tree.suspended = {120} if stop else set()
            exited_in_suspend |= stop
            return True

        def pause(_delay):
            nonlocal phase
            record = slots.read_json(claim)
            self.assertTrue(record["draining"])
            self.assertEqual(slots.held(record), tree.cores)
            self.assertLess(phase, 4)
            must_yield = phase in (1, 2)
            self.assertEqual(record["state"], "suspended" if must_yield else "running")
            self.assertEqual(bool(tree.suspended), must_yield)
            if phase == 0:
                lock(self.host, cores=[extra])
            elif phase == 1:
                lock_path.unlink()
                slots.write_json(ordinary, {**slots.read_json(ordinary), "state": "running", "background": True,
                                            "draining": False})
                self.assertFalse(slots.claim_conflicts([extra], True), "the admitted borrower must be able to start")
            elif phase == 2:
                ordinary.unlink()
            phase += 1

        child = tree.start.return_value
        child.wait.side_effect = wait_for_main
        child.poll.side_effect = lambda: 23 if exited_in_suspend else None
        tree.set_suspended.side_effect = suspend
        tree.members.side_effect = lambda: [120] if phase < 4 else []
        with patch.object(slots, "Tree", return_value=tree), patch.object(slots, "time", wraps=time) as clock:
            clock.sleep.side_effect = pause
            self.assertEqual(slots.run("lane", "shared", 2, ["probe"], claim_id=claim_id, shared=True), 23)
        self.assertTrue(tree.set_cores.called)
        for call in tree.set_cores.call_args_list:
            self.assertEqual(call.args, ([guarantee],))
        self.assertEqual(phase, 4)
        self.assertFalse(claim.exists())

    def test_draining_shared_claim_preserves_the_keep_free_budget(self):
        guarantee, extra, other, spare = range(4)
        slots.write_json(slots.slots_dir() / "config.json", {"cores": "0-3", "keep_free": 1})
        claim, borrower = (slots.slots_dir() / f"claim-{name}.json" for name in ("shared", "borrower"))
        tree = MagicMock()
        tree.cores = sorted([guarantee, extra])
        pid, creation = slots.self_identity()
        identity = {"pid": pid, "creation_time": creation, "state": "running"}
        with slots.Mutex(), patch.object(slots, "cpu_total", return_value=4):
            slots.write_json(claim, {**identity, "id": "shared", "shared": True,
                                    "cores": tree.cores, "guaranteed": [guarantee]})
            slots.write_json(borrower, {**identity, "id": "borrower", "cores": [other, spare]})
            self.assertFalse(slots._drain_conflict(tree, claim, "shared", [guarantee], False, True, False))
            self.assertTrue(slots._budget_wait("borrower"))
            slots._set_state_locked(claim, "suspended")
            self.assertFalse(slots._budget_wait("borrower"))
            self.assertTrue(slots._drain_conflict(tree, claim, "shared", [guarantee], False, True, True))
            slots.write_json(borrower, {**slots.read_json(borrower), "state": "suspended",
                                        "shared": True, "guaranteed": [other], "draining": True})
            self.assertFalse(slots._drain_conflict(tree, claim, "shared", [guarantee], False, True, True))
            borrower.unlink()
            self.assertFalse(slots._drain_conflict(tree, claim, "shared", [guarantee], False, True, True))

    def test_admitted_ordinary_claim_waits_past_deadline_for_a_disjoint_draining_lender(self):
        slots.write_json(slots.slots_dir() / "config.json", {"cores": "3,2,1,0", "keep_free": 1})
        drainer, other, borrower = (slots.slots_dir() / f"claim-{name}.json"
                                   for name in ("drainer", "other", "a" * 32))
        pid, creation = slots.self_identity()
        shared = {"pid": pid, "creation_time": creation, "state": "running", "shared": True, "draining": False}
        slots.write_json(drainer, {**shared, "id": "drainer", "guaranteed": [1], "cores": [0, 1]})
        slots.write_json(other, {**shared, "id": "other", "guaranteed": [3], "cores": [3]})
        tree = MagicMock(cores=[2])
        tree.start.return_value.wait.return_value = 23
        tree.members.return_value = []
        now, polls = time.monotonic(), 0

        def after_admission(info):
            self.assertEqual(info["cores"], [2])
            with slots.Mutex():
                self.assertFalse(slots._drain_conflict(MagicMock(cores=[0, 1]), drainer, "drainer",
                                                       [1], False, True, False))

        def pause(_delay):
            nonlocal now, polls
            self.assertEqual(slots.read_json(borrower)["state"], "suspended")
            self.assertTrue(slots._budget_wait("a" * 32))
            self.assertFalse(slots.background_busy([2], "a" * 32))
            tree.start.assert_not_called()
            polls += 1
            now += slots.TIMED_VACATE_SECONDS + 1
            if polls == 2:
                drainer.unlink()

        with patch.object(slots, "cpu_total", return_value=4), patch.object(slots, "Tree", return_value=tree), \
                patch.object(slots, "time", wraps=time) as clock:
            clock.monotonic.side_effect = lambda: now
            clock.sleep.side_effect = pause
            code = slots.run("lane", "borrower", 1, ["probe"], wait=True, claim_id="a" * 32,
                             on_claim=after_admission)
        self.assertEqual((code, polls), (23, 2))
        tree.start.assert_called_once()

    @needs_two
    def test_exited_shared_child_narrows_a_live_helper_without_a_queued_request(self):
        guarantee, extra = sorted(CPUS, reverse=True)[:2]
        tree = MagicMock(cores=sorted([guarantee, extra]), suspended=set())
        tree.applied = tree.cores
        tree.start.return_value.wait.return_value = 23
        tree.members.side_effect = [[120], []]
        claim_id = "a" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"

        def narrow(cores):
            self.assertEqual(slots.read_json(claim)["cores"], sorted([guarantee, extra]))
            tree.cores = tree.applied = cores
            return True

        def pause(_delay):
            report = slots.status()
            self.assertFalse(report["queue"])
            self.assertTrue(report["claims"][0]["draining"])
            self.assertEqual(report["claims"][0]["cores"], [guarantee])
            self.assertIn(extra, slots.parse_cores(report["foreground_available"]))
            self.assertFalse(slots._marker_path(claim_id).exists())

        tree.set_cores.side_effect = narrow
        with patch.object(slots, "Tree", return_value=tree), patch.object(slots, "time", wraps=time) as clock:
            clock.sleep.side_effect = pause
            self.assertEqual(slots.run("lane", "shared", 2, ["probe"], claim_id=claim_id, shared=True), 23)
        tree.set_cores.assert_called_once_with([guarantee])
        self.assertNotIn(True, [call.args[0] for call in tree.set_suspended.call_args_list])

    def test_drainer_checks_timed_conflicts_on_published_and_tree_cores(self):
        claim = slots.slots_dir() / "claim-shared.json"
        slots.write_json(claim, {"cores": [0, 1], "guaranteed": [0], "shared": True})
        tree = MagicMock(cores=[0])
        lock(self.host, cores=[1])
        with slots.Mutex():
            self.assertTrue(slots._drain_conflict(tree, claim, "shared", [0], False, True, False))
        self.assertEqual(slots.read_json(claim)["cores"], [0, 1])

    def test_background_drainer_can_resume_on_a_suspended_shared_claims_lent_core(self):
        claim, shared = (slots.slots_dir() / f"claim-{name}.json" for name in ("background", "shared"))
        pid, creation = slots.self_identity()
        suspended = {"pid": pid, "creation_time": creation, "state": "suspended", "draining": True}
        slots.write_json(claim, {**suspended, "id": "background", "cores": [1], "background": True})
        slots.write_json(shared, {**suspended, "id": "shared", "cores": [0, 1], "shared": True, "guaranteed": [0]})
        with slots.Mutex():
            self.assertFalse(slots._drain_conflict(MagicMock(cores=[1]), claim, "background", [1],
                                                   True, False, True))

    def test_failed_draining_publish_keeps_a_vacated_tree_suspended_until_retry(self):
        claim = slots.slots_dir() / "claim-background.json"
        tree = MagicMock(cores=[0])
        pid, creation = slots.self_identity()
        slots.write_json(claim, {"id": "background", "pid": pid, "creation_time": creation, "cores": [0],
                                 "background": True, "draining": False, "state": "suspended"})
        with slots.Mutex():
            with patch.object(slots, "write_json", side_effect=PermissionError("cannot publish draining")):
                self.assertTrue(slots._drain_conflict(tree, claim, "background", [0], True, False, True))
            self.assertEqual(slots.read_json(claim)["state"], "suspended")
            self.assertFalse(slots.read_json(claim)["draining"])
            self.assertFalse(slots._drain_conflict(tree, claim, "background", [0], True, False, True))
            self.assertTrue(slots.read_json(claim)["draining"])

    def test_launchers_refuse_legacy_background_and_shared_claims(self):
        pid, creation = slots.self_identity()
        claim = slots.slots_dir() / "claim-legacy.json"
        core = max(CPUS)
        command = ("--", sys.executable, "-c", "raise SystemExit(99)")
        options = ("--lane", "test", "--work-id", "rollout", "--cores", "1")
        log = self.tmp_path / "submit.log"
        lock(self.host, cores=[core])
        with patch.dict(os.environ, {slots.TOKEN_ENV: TOKEN}):
            for kind, state in (("background", "running"), ("shared", "suspended")):
                slots.write_json(claim, {"pid": pid, "creation_time": creation, "id": "legacy",
                                         "cores": [core], "state": state, kind: True})
                for args in (("run", *options), ("submit", "--log", str(log), *options),
                             ("timed", "--cores", str(core))):
                    with self.subTest(kind=kind, op=args[0]), cli(*args, *command) as proc:
                        _, err = proc.communicate(timeout=10)
                        self.assertEqual(proc.returncode, slots.EXIT_REFUSED, err)
                        self.assertIn("legacy background or shared claim legacy lacks the draining field", err)
                self.assertTrue(claim.exists())
                self.assertFalse(log.exists())
                self.assertFalse(list(slots.slots_dir().glob("queue-*.json")))
                self.assertFalse(list(slots.slots_dir().glob("share-*.json")))

    @unittest.skipUnless(os.name == "nt", "Windows job suspension")
    def test_exited_background_child_drains_helpers_without_handing_off(self):
        for exit_during_suspend in (False, True):
            with self.subTest(exit_during_suspend=exit_during_suspend):
                self.check_background_helper(exit_during_suspend=exit_during_suspend)

    @unittest.skipUnless(os.name == "nt", "Windows job suspension")
    def test_exited_background_child_respects_prior_handoffs_and_timed_reservations(self):
        for timed in (False, True):
            with self.subTest(timed=timed):
                self.check_background_helper(timed=timed, handed_off=not timed)
        self.check_background_helper(handed_off=True, uncertain_ack=True)

    def check_background_helper(self, *, exit_during_suspend=False, timed=False, handed_off=False,
                                uncertain_ack=False):
        claim_id = "a" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        ordinary = slots.slots_dir() / "claim-ordinary.json"
        core = max(CPUS)
        slots.write_json(slots.slots_dir() / "config.json", {"cores": str(core)})
        child_pid, helper_pid = 110, 120
        child = MagicMock()
        tree = slots.Tree.__new__(slots.Tree)
        tree.cores, tree.suspended, tree.job = [core], {}, object()
        tree.end_idle_helpers = MagicMock(return_value=[])
        tree.start = MagicMock(return_value=child)
        tree.kill = MagicMock()
        main_exited, helper_ticks = False, 0
        must_yield = timed or handed_off
        released = False
        publish_state = slots._set_state_locked

        def publish(path, state):
            result = publish_state(path, state)
            return result and not (uncertain_ack and state == "suspended")

        def wait_for_main(timeout):
            nonlocal main_exited
            if child.wait.call_count == 1:
                if timed:
                    lock(self.host, cores=[core])
                else:
                    pid, creation = slots.self_identity()
                    slots.write_json(ordinary, {"id": "ordinary", "pid": pid, "creation_time": creation,
                                                "cores": [core], "state": "running"})
                if exit_during_suspend or handed_off:
                    raise subprocess.TimeoutExpired("probe", timeout)
            if handed_off and not released:
                self.assertEqual(slots.read_json(claim)["state"], "suspended")
                self.assertIn(helper_pid, tree.suspended)
            main_exited = True
            return 23

        def members(_job):
            pids = [os.getpid()]
            if not main_exited:
                pids.append(child_pid)
            if helper_ticks < 2:
                pids.append(helper_pid)
            return pids

        def suspend(tree, pid, suspend, handles):
            nonlocal main_exited
            if exit_during_suspend and pid == child_pid and suspend:
                main_exited = True
            return pid

        def tick(delay):
            nonlocal helper_ticks, released
            if delay:
                time.sleep(delay)
                return
            record = slots.read_json(claim)
            self.assertEqual(record["cores"], [core])
            self.assertTrue(slots.claim_conflicts([core], True) or released)
            if must_yield and not released:
                self.assertEqual(record["state"], "suspended")
                self.assertIn(helper_pid, tree.suspended)
                (self.host / "TESTHOST.lock" if timed else ordinary).unlink()
                released = True
                return
            self.assertNotIn(helper_pid, tree.suspended, "the exited child's helper is still suspended")
            self.assertEqual(record["state"], "running")
            self.assertEqual(released, must_yield)
            self.assertLess(helper_ticks, 2, "the empty job did not release its claim")
            helper_ticks += 1

        child.wait.side_effect = wait_for_main
        child.poll.side_effect = lambda: 23 if main_exited else None
        try:
            with patch.object(slots, "Tree", return_value=tree), \
                    patch.object(slots, "_job_members", side_effect=members), \
                    patch.object(slots, "_set_state_locked", side_effect=publish), \
                    patch.object(slots, "_suspend_pid", side_effect=suspend) as suspend_pid, \
                    patch.object(slots, "poll_seconds", return_value=0), patch.object(slots, "time", wraps=time) as clock:
                clock.sleep.side_effect = tick
                code = slots.run("lane", "probe", 1, ["probe"], wait=True, claim_id=claim_id, background=True)
            self.assertEqual(helper_ticks, 2)
            self.assertEqual(code, 23)
            self.assertFalse(claim.exists())
            tree.kill.assert_not_called()
            if not exit_during_suspend and not must_yield:
                suspend_pid.assert_not_called()
            events = [json.loads(line) for path in slots.util_dir().glob("events-*.jsonl")
                      for line in path.read_text(encoding="utf-8").splitlines()]
            self.assertTrue(any(event["event"] == "end" and event["id"] == claim_id
                                and event["exit_code"] == 23 for event in events))
        finally:
            ordinary.unlink(missing_ok=True)
            (self.host / "TESTHOST.lock").unlink(missing_ok=True)

    @unittest.skipUnless(os.name == "nt", "Windows job membership")
    def test_job_snapshot_cannot_release_while_a_grandchild_is_live(self):
        claim_id = "b" * 32
        claim = slots.slots_dir() / f"claim-{claim_id}.json"
        parent_pid, grandchild_pid = 110, 120
        tree = slots.Tree.__new__(slots.Tree)
        tree.cores, tree.suspended, tree.job = [max(CPUS)], set(), object()
        tree.end_idle_helpers = MagicMock(return_value=[])
        tree.start = MagicMock()
        tree.start.return_value.wait.return_value = 23
        tree.kill = MagicMock()
        parent_handle = object()
        open_process, wait, close = slots._OpenProcess, slots._WaitForSingleObject, slots._CloseHandle
        parent_exited = False
        ticks = 0

        def snapshot(_job):
            nonlocal parent_exited
            if not parent_exited:
                # The parent spawns its successor and exits just after this snapshot.
                parent_exited = True
                return [os.getpid(), parent_pid]
            return [os.getpid()] if ticks == 2 else [os.getpid(), grandchild_pid]

        def tick(delay):
            nonlocal ticks
            if delay:
                time.sleep(delay)
                return
            self.assertTrue(claim.exists())
            self.assertLess(ticks, 2)
            ticks += 1

        with patch.object(slots, "Tree", return_value=tree), \
                patch.object(slots, "_job_members", side_effect=snapshot), \
                patch.object(slots, "_OpenProcess", side_effect=lambda access, inherit, pid: (
                    parent_handle if pid == parent_pid else open_process(access, inherit, pid))), \
                patch.object(slots, "_WaitForSingleObject", side_effect=lambda handle, timeout: (
                    slots.WAIT_OBJECT_0 if handle is parent_handle else wait(handle, timeout))), \
                patch.object(slots, "_CloseHandle", side_effect=lambda handle: (
                    True if handle is parent_handle else close(handle))), \
                patch.object(slots, "poll_seconds", return_value=0), patch.object(slots, "time", wraps=time) as clock:
            clock.sleep.side_effect = tick
            self.assertEqual(slots.run("lane", "probe", 1, ["probe"], claim_id=claim_id), 23)
        self.assertEqual(ticks, 2, "the claim released while a grandchild was still live")
        self.assertFalse(claim.exists())
        tree.kill.assert_not_called()

    @needs_two
    def test_request_core_pool_is_contained_and_cannot_borrow_timed_cores(self):
        chosen = CPUS[0]
        slots.write_json(self.host / "TESTHOST.slots/config.json",
                         {"cores": ",".join(map(str, reversed(CPUS))), "keep_free": 1})
        probe = script(self.tmp_path, "pool.py", "print(json.dumps({'affinity': h.current_affinity()}))\n")
        arguments = ["run", "--lane", "pool", "--work-id", "bounded", "--cores", "1",
                     "--core-pool", str(chosen), "--pool-reason", "isolation", "--", sys.executable, probe]
        proc = cli(*arguments)
        out, err = proc.communicate(timeout=60)
        self.assertEqual(proc.returncode, 0, err)
        rows = [json.loads(line) for line in out.splitlines()]
        self.assertEqual(rows[0]["cores"], str(chosen))
        self.assertEqual(rows[1]["affinity"], [chosen])
        lock(self.host)
        declare(self.host, [chosen])
        proc = cli(*arguments)
        _, err = proc.communicate(timeout=20)
        self.assertEqual(proc.returncode, slots.EXIT_HELD, err)
        self.assertFalse(list((self.host / "TESTHOST.slots").glob("claim-*.json")))
        self.assertFalse(list((self.host / "TESTHOST.slots").glob("queue-*.json")))

    def test_timed_state_is_the_whole_host_unless_a_live_declaration_says_otherwise(self):
        host = self.host
        assert slots.timed_state()["held"] is False
        lock(host)
        state = slots.timed_state()
        assert state["held"] and state["cores"] is None and state["lane"] == "board"
        declare(host, [0])
        assert slots.timed_state()["cores"] == [0]
        declare(host, [0], token="f" * 32)  # a declaration for another reservation counts for nothing
        (host / f"TESTHOST.slots/share-{slots.token_hash(TOKEN)[:16]}.json").unlink()
        assert slots.timed_state()["cores"] is None
        (host / "TESTHOST.lock").write_text("not json")
        assert slots.timed_state() == {"held": True, "cores": None, "why": "lock record unreadable or incomplete"}

    def test_cores_recorded_at_acquire_count_before_and_after_the_timed_declaration(self):
        host = self.host
        lock(host, cores=[0, 1])
        state = slots.timed_state()
        assert state["held"] and state["cores"] == [0, 1] and "acquired" in state["why"]
        assert slots.conflicts([1]) and not slots.conflicts([2])
        config = {"cores": [3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        assert slots.available(config, state, []) == [3, 2]
        declare(host, [1])  # a live declaration by timed wins while it lasts
        assert slots.timed_state()["cores"] == [1]
        (host / f"TESTHOST.slots/share-{slots.token_hash(TOKEN)[:16]}.json").unlink()
        assert slots.timed_state()["cores"] == [0, 1]  # after timed ends: the recorded cores, not the whole host
        for bad in ([], [-1], [0, 0], ["0"], [True], "0-1"):
            lock(host, cores=bad)
            assert slots.timed_state()["cores"] is None, bad

    def test_declaration_whose_declarer_exited_reserves_the_whole_host(self):
        host = self.host
        lock(host)
        gone = subprocess.Popen([sys.executable, "-c", "pass"])
        gone.wait()
        digest = slots.token_hash(TOKEN)
        slots.write_json(host / f"TESTHOST.slots/share-{digest[:16]}.json", {
            "token_sha256": digest, "cores": [0], "pid": gone.pid, "creation_time": 1})
        assert slots.timed_state()["cores"] is None

    def test_run_pins_the_command_and_frees_its_claim(self):
        host = self.host
        tmp_path = self.tmp_path
        probe = script(tmp_path, "probe.py", "print(json.dumps({'affinity': h.current_affinity(), "
                                             "'claim': os.environ.get('HOST_SLOTS_CLAIM'), "
                                             "'cores': os.environ.get('HOST_SLOTS_CORES')}))\n")
        proc = cli("run", "--lane", "smoke", "--work-id", "w1", "--cores", "1", "--", sys.executable, probe)
        out, err = proc.communicate(timeout=60)
        assert proc.returncode == 0, err
        lines = [json.loads(line) for line in out.splitlines()]
        claimed, seen = lines[0], lines[1]
        assert seen["affinity"] == [int(claimed["cores"])] == [CPUS[-1]]  # highest-numbered first
        assert seen["claim"] == claimed["claimed"] and seen["cores"] == claimed["cores"]
        assert not list((host / "TESTHOST.slots").glob("claim-*.json"))

    @unittest.skipIf(os.name == "nt", "nice values are POSIX")
    def test_run_lowers_priority(self):
        tmp_path = self.tmp_path
        probe = script(tmp_path, "nice.py", "print(os.getpriority(os.PRIO_PROCESS, 0))\n")
        out = subprocess.run([sys.executable, str(TOOLS / "host_slots_v1.py"), "run", "--lane", "l", "--work-id", "w",
                              "--cores", "1", "--", sys.executable, probe], capture_output=True, text=True, timeout=60)
        assert int(out.stdout.splitlines()[1]) >= 10

    def test_no_room_without_wait_and_fifo_queue_with_wait(self):
        host = self.host
        tmp_path = self.tmp_path
        hold = script(tmp_path, "hold.py", "Path = __import__('pathlib').Path\nPath(sys.argv[1]).write_text('up')\n"
                                           "while not Path(sys.argv[2]).exists(): time.sleep(0.05)\n")
        up, release = tmp_path / "up", tmp_path / "release"
        first = cli("run", "--lane", "l", "--work-id", "first", "--cores", str(len(CPUS)), "--",
                    sys.executable, hold, str(up), str(release))
        try:
            assert wait_for(up.exists)
            refused = subprocess.run([sys.executable, str(TOOLS / "host_slots_v1.py"), "run", "--lane", "l",
                                      "--work-id", "second", "--cores", "1", "--", sys.executable, "-c", "pass"],
                                     capture_output=True, text=True, timeout=60)
            assert refused.returncode == slots.EXIT_HELD
            mark = script(tmp_path, "mark.py", "open(sys.argv[1], 'a').write(sys.argv[2] + '\\n')\n")
            order = tmp_path / "order"
            waiters = []
            # Full-capacity waiters make completion order an observable admission order.
            # One-core waiters can run together and finish in either order after FIFO admission.
            for name in ("a", "b"):
                waiters.append(cli("run", "--wait", "--lane", "l", "--work-id", name, "--cores", str(len(CPUS)), "--",
                                   sys.executable, mark, str(order), name))
                assert wait_for(lambda n=len(waiters): len(list((host / "TESTHOST.slots").glob("queue-*.json"))) == n)
            status = slots.status()
            assert [t["work_id"] for t in status["queue"]] == ["a", "b"] and status["free"] == ""
            release.write_text("go")
            for waiter in waiters:
                assert waiter.wait(timeout=60) == 0
            assert order.read_text().split() == ["a", "b"]
        finally:
            release.write_text("go")
            first.wait(timeout=60)

    def test_ordinary_admission_bypasses_background_and_preserves_ordinary_fifo(self):
        claim_id = "a" * 32
        background = {"id": "b" * 32, "background": True}
        earlier = {"id": "c" * 32}
        own = {"id": claim_id}
        with patch.object(slots, "_snapshot", side_effect=[
                snapshot_of([background, earlier, own]), snapshot_of([background, own])]), \
                patch.object(slots, "_run_claimed", return_value=0) as launch, \
                patch.object(slots.time, "sleep") as sleep:
            result = slots.run("probe", "ordinary", 1, ["unused"], wait=True, claim_id=claim_id)
        self.assertEqual(result, 0)
        self.assertEqual(sleep.call_count, 1, "the earlier ordinary request must enter first")
        launch.assert_called_once()
        self.assertEqual(launch.call_args.args[-1], claim_id)
        self.assertFalse(list((self.host / "TESTHOST.slots").glob("claim-*.json")))
        self.assertFalse(list((self.host / "TESTHOST.slots").glob("queue-*.json")))

    def test_background_queue_does_not_deadlock_a_legacy_fifo_launcher(self):
        host, tmp_path = self.host, self.tmp_path
        lock(host)
        mark = script(tmp_path, "mixed-mark.py", "open(sys.argv[1], 'a').write(sys.argv[2] + '\\n')\n")
        legacy = script(tmp_path, "legacy-fifo.py", "class FilenameFIFO(list):\n"
                        "    def sort(self, *args, **kwargs): pass\n"
                        "read_snapshot = h._snapshot\n"
                        "def legacy_snapshot(*args):\n"
                        "    snap = read_snapshot(*args)\n"
                        "    if snap is not None:\n"
                        "        snap['tickets'] = FilenameFIFO(snap['tickets'])\n"
                        "    return snap\n"
                        "h._snapshot = legacy_snapshot\n"
                        "raise SystemExit(h.main())\n")
        order = tmp_path / "mixed-order"
        ci = cli("run", "--wait", "--background", "--priority", "idle", "--lane", "ci",
                 "--work-id", "older-ci", "--cores", str(len(CPUS)), "--",
                 sys.executable, mark, str(order), "ci")
        foreground = None
        try:
            self.assertTrue(wait_for(lambda: len(slots.status()["queue"]) == 1))
            foreground = subprocess.Popen([sys.executable, legacy, "run", "--wait", "--lane", "build",
                          "--work-id", "legacy-build", "--cores", str(len(CPUS)), "--",
                          sys.executable, mark, str(order), "build"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            self.assertTrue(wait_for(lambda: len(slots.status()["queue"]) == 2))
            (host / "TESTHOST.lock").unlink()
            foreground.communicate(timeout=30)
            ci.communicate(timeout=30)
            self.assertEqual(foreground.returncode, 0)
            self.assertEqual(ci.returncode, 0)
            self.assertEqual(order.read_text().split(), ["build", "ci"])
        finally:
            (host / "TESTHOST.lock").unlink(missing_ok=True)
            for process in (foreground, ci):
                if process and process.poll() is None:
                    process.terminate()
                    process.communicate(timeout=30)

    def test_claims_suspend_while_timed_work_leaves_no_room(self):
        host = self.host
        tmp_path = self.tmp_path
        count = tmp_path / "count"
        ticker = script(tmp_path, "tick.py", "n = 0\nwhile True:\n    n += 1\n    open(sys.argv[1], 'w').write(str(n))\n"
                                             "    time.sleep(0.02)\n")
        runner = cli("run", "--lane", "l", "--work-id", "tick", "--cores", "1", "--", sys.executable, ticker, str(count))
        try:
            assert wait_for(lambda: counter(count) > 5)
            lock(host)  # no declaration: the whole host
            assert wait_for(lambda: slots.status()["claims"][0]["state"] == "suspended")
            time.sleep(0.5)
            frozen = counter(count)
            time.sleep(1.0)
            assert counter(count) == frozen
            claimed = slots.status()["claims"][0]["cores"]
            others = [cpu for cpu in CPUS if cpu not in claimed]
            if others:  # a declaration that leaves the claim's core free lets it resume
                declare(host, others[:1])
                assert wait_for(lambda: counter(count) > frozen + 5)
                declare(host, claimed)  # an overlapping one suspends it again
                assert wait_for(lambda: slots.status()["claims"][0]["state"] == "suspended")
                time.sleep(0.5)
                frozen = counter(count)
            (host / "TESTHOST.lock").unlink()
            assert wait_for(lambda: counter(count) > frozen + 5)
        finally:
            runner.terminate()
            runner.wait(timeout=60)
        assert wait_for(lambda: not list((host / "TESTHOST.slots").glob("claim-*.json")) or slots.status()["claims"] == [])
        settled = counter(count)
        time.sleep(0.5)
        assert counter(count) == settled  # stopping the runner ended its whole tree

    @needs_two
    def test_timed_declares_pins_and_waits_for_overlapping_claims(self):
        host = self.host
        tmp_path = self.tmp_path
        lock(host)
        probe = script(tmp_path, "probe.py", "print(json.dumps({'affinity': h.current_affinity(), "
                                             "'timed': h.timed_state()['cores']}))\n")
        env = dict(os.environ, **{slots.TOKEN_ENV: TOKEN})
        proc = cli("timed", "--cores", str(CPUS[0]), "--", sys.executable, probe, env=env)
        out, err = proc.communicate(timeout=60)
        assert proc.returncode == 0, err
        seen = json.loads(out)
        assert seen == {"affinity": [CPUS[0]], "timed": [CPUS[0]]}
        assert slots.timed_state()["cores"] is None  # the declaration ends with the command
        wrong = cli("timed", "--cores", str(CPUS[0]), "--", sys.executable, "-c", "pass",
                    env=dict(os.environ, **{slots.TOKEN_ENV: "f" * 32}))
        assert wrong.wait(timeout=60) == slots.EXIT_REFUSED

    def test_dead_claims_and_tickets_are_reaped(self):
        host = self.host
        gone = subprocess.Popen([sys.executable, "-c", "pass"])
        gone.wait()
        for name in ("claim-" + "a" * 32, "queue-00000000000000000001-" + "b" * 32):
            slots.write_json(host / f"TESTHOST.slots/{name}.json", {
                "id": name[-32:], "pid": gone.pid, "creation_time": 1, "cores": [CPUS[0]], "cores_wanted": 1})
        status = slots.status()
        assert status["claims"] == [] and status["queue"] == []
        assert len(slots.parse_cores(status["free"])) == len(CPUS)


class RegistryIsolationTests(unittest.TestCase):
    """All roots, including the simulated Windows store, are private fixtures."""

    def setUp(self):
        HostSlotsTests.setUp(self)
        canonical = patch.object(slots, "CANONICAL_ROOT", str(self.host))
        canonical.start()
        self.addCleanup(canonical.stop)

    def test_unsupported_process_namespace_refuses_before_access(self):
        # Do not use Linux PID cleanup on Darwin or another unsupported system.
        os.environ[slots.ROOT_ENV] = "/Volumes/host-lock"
        with (patch.object(os, "name", "posix"),
              patch.object(slots, "process_state", side_effect=AssertionError("inspected a PID")),
              patch.object(slots.Mutex, "__enter__", side_effect=AssertionError("took the mutex")),
              patch.object(Path, "resolve", side_effect=AssertionError("resolved a share"))):
            for platform in ("darwin", "freebsd14"):
                with (self.subTest(platform=platform), patch.object(sys, "platform", platform),
                      self.assertRaisesRegex(slots.Refused, "process accounting")):
                    slots.root_dir()

    @unittest.skipUnless(os.name == "nt", "native Windows registry")
    def test_windows_can_still_use_its_default(self):
        os.environ.pop(slots.ROOT_ENV)
        self.assertEqual(slots.status()["root"], str(self.host))

    @unittest.skipIf(os.name == "nt", "POSIX registry selection")
    def test_no_foreign_record_is_reaped_even_by_status(self):
        store = self.host / "TESTHOST.slots"
        lock(self.host)
        for name in ("claim-one.json", "queue-two.json", "delay-lending-one.json"):
            (store / name).write_bytes(b'{"id":"one","pid":123,"creation_time":134123456789012345}')

        def inventory():
            return {p: (p.stat().st_ino, p.stat().st_mtime_ns, p.read_bytes() if p.is_file() else None)
                    for p in self.host.rglob("*")}

        before = inventory()
        args = ["--lane", "test", "--work-id", "unit", "--cores", "1"]
        log = self.tmp_path / "new" / "submit.log"
        cmds = [["status"], ["watch", "--once"], ["watch-report"], ["timed", "--cores", "0", "--", "x"],
                ["run", *args, "--", "x"], ["submit", *args, "--log", str(log), "--", "x"]]
        os.environ[slots.TOKEN_ENV] = TOKEN
        with (patch.object(slots, "process_state", return_value="absent") as state,
              patch.object(slots.Mutex, "__enter__", side_effect=AssertionError("took the mutex")),
              patch.object(Path, "mkdir", side_effect=AssertionError("created a directory")),
              patch.object(subprocess, "Popen", side_effect=AssertionError("started a process")),
              patch.object(sys, "stderr", new_callable=StringIO) as err):
            for root in (None, "", str(self.host)):
                if root is None:
                    os.environ.pop(slots.ROOT_ENV)
                else:
                    os.environ[slots.ROOT_ENV] = root
                for cmd in cmds:
                    with self.subTest(root=root, command=cmd[0]):
                        err.seek(0)
                        err.truncate()
                        self.assertEqual(slots.main(cmd), slots.EXIT_REFUSED)
                        self.assertIn("Windows scheduler", json.loads(err.getvalue())["refused"])
                for read in (slots.live_claims, slots.live_tickets, slots._snapshot, slots.util_dir, slots.timed_state):
                    with self.assertRaisesRegex(slots.Refused, "Windows scheduler"):
                        read()
            state.assert_not_called()
        self.assertFalse(log.parent.exists())
        self.assertEqual(inventory(), before)

    @unittest.skipIf(os.name == "nt", "POSIX registry selection")
    def test_refuse_aliases_descendants_and_redirected_components(self):
        alias = self.tmp_path / "alias"
        alias.symlink_to(self.host, target_is_directory=True)
        (self.host / "out").symlink_to(self.tmp_path, target_is_directory=True)
        for root in (str(self.host).upper(), self.host / ".." / "host-lock", alias, alias / "new",
                     self.host / "out", str(self.host / "nested").upper(), "Z:/test", r"Z:\test"):
            with self.subTest(root=root), self.assertRaises(slots.Refused):
                os.environ[slots.ROOT_ENV] = str(root)
                slots._snapshot()
        private = self.tmp_path / "private"
        private.mkdir()
        os.environ[slots.ROOT_ENV] = str(private)
        for host in ("..", "../other", "/abs", "hidden\\path", "x\n"):
            with self.subTest(host=host), self.assertRaises(slots.Refused):
                os.environ[slots.HOST_ENV] = host
                slots.status()
        os.environ[slots.HOST_ENV] = "OTHER"
        for suffix in ("slots", "lock", "util"):
            link = private / f"OTHER.{suffix}"
            link.symlink_to(self.host / "TESTHOST.slots", target_is_directory=True)
            with self.subTest(suffix=suffix), self.assertRaises(slots.Refused):
                slots.status()
            link.unlink()

    @unittest.skipIf(os.name == "nt", "POSIX registry selection")
    def test_uncertain_or_identical_store_is_refused(self):
        os.environ[slots.ROOT_ENV] = str(self.tmp_path)
        for result in (True, PermissionError(), RuntimeError()):
            with patch.object(Path, "samefile", side_effect=[result]), self.assertRaises(slots.Refused):
                slots._snapshot()
        loop = self.tmp_path / "loop"
        loop.symlink_to(loop)
        os.environ[slots.ROOT_ENV] = str(loop)
        with self.assertRaises(slots.Refused):
            slots.status()

    @unittest.skipUnless(sys.platform == "linux", "Linux mount identity")
    def test_refuse_redirected_mounts_and_unknown_mount_ids(self):
        os.environ[slots.ROOT_ENV] = str(self.tmp_path)
        os.environ[slots.HOST_ENV] = "OTHER"
        # A bind from a different host label may have the same device ID.
        for suffix in ("slots", "util", "lock"):
            target = self.tmp_path / f"OTHER.{suffix}"
            with (self.subTest(suffix=suffix), self.assertRaises(slots.Refused),
                  patch.object(Path, "read_bytes", return_value=b"11 1 8:1 / /private rw - ext4 disk rw\n"),
                  patch.object(slots, "_linux_mount_id", side_effect=lambda p: 12 if p == target else 11)):
                slots._snapshot()
        for result in (FileNotFoundError(), PermissionError(), b"", b"mnt_id: ?\n",
                       b"mnt_id: 0\n", b"mnt_id: 1\nmnt_id: 2\n"):
            with patch.object(Path, "read_bytes", side_effect=[result]), self.assertRaises(slots.Refused):
                slots._snapshot()

    @unittest.skipUnless(sys.platform == "linux", "Linux mount information")
    def test_whole_registry_view_refuses_existing_and_new_roots(self):
        # A re-export can change the device and inode numbers while giving
        # the root and every host component the same new mount ID.
        view = self.tmp_path / "view"
        store = view / "TESTHOST.slots"
        store.mkdir(parents=True)
        claim = store / "claim-one.json"
        claim.write_bytes(b'{"id":"one","pid":123,"creation_time":134123456789012345}')
        before = (claim.stat().st_ino, claim.read_bytes())

        def identity(path):
            return 11 if path.exists() else None

        for root in (view, view / "new" / "registry"):
            os.environ[slots.ROOT_ENV] = str(root)
            for kind in (b"fuse.bindfs", b"fuse", b"fuseblk", b"drvfs", b"9p", b"virtiofs", b"cifs",
                         b"smb3", b"vboxsf", b"nfs", b"nfs4", b"unknown", b"ext4.other"):
                table = (b"110 1 8:1 / /other rw - ext4 disk rw\n"
                         b"11 1 0:98 / /view rw shared:2 - " + kind + b" source rw\n")
                with (self.subTest(root=root, kind=kind),
                      patch.object(slots, "_linux_mount_id", side_effect=identity),
                      patch.object(Path, "read_bytes", return_value=table),
                      patch.object(slots, "process_state") as state,
                      patch.object(slots.Mutex, "__enter__", side_effect=AssertionError("took the mutex"))):
                    for read in (slots.status, slots._snapshot):
                        with self.assertRaisesRegex(slots.Refused, "Windows scheduler"):
                            read()
                    state.assert_not_called()
        self.assertFalse((view / "new").exists())
        self.assertEqual((claim.stat().st_ino, claim.read_bytes()), before)

    @unittest.skipUnless(sys.platform == "linux", "Linux mount identity")
    def test_validate_original_lookup_even_if_resolve_points_elsewhere(self):
        # Model a magic link into another mount namespace with a target name
        # that can also be resolved in this process. Use only private fixtures.
        view = self.tmp_path / "view"
        other = self.tmp_path / "elsewhere"
        view.mkdir()
        other.mkdir()
        resolve = Path.resolve

        def spelled(path, *args, **kwargs):
            if path.is_relative_to(view):
                return other / path.relative_to(view)
            return resolve(path, *args, **kwargs)

        with (patch.object(Path, "resolve", spelled),
              patch.object(slots.Mutex, "__enter__", side_effect=AssertionError("took the mutex")),
              patch.object(slots, "process_state", side_effect=AssertionError("inspected a PID"))):
            for root in (view, view / "child" / "new"):
                os.environ[slots.ROOT_ENV] = str(root)
                with self.subTest(root=root), self.assertRaisesRegex(slots.Refused, "different registry"):
                    slots.status()
        self.assertEqual(list(view.iterdir()), [])
        self.assertEqual(list(other.iterdir()), [])

    @unittest.skipUnless(sys.platform == "linux", "Linux mount information")
    def test_mount_table_must_identify_one_independent_root(self):
        os.environ[slots.ROOT_ENV] = str(self.tmp_path)
        with patch.object(slots, "_linux_mount_id", return_value=11):
            for table in (PermissionError(), FileNotFoundError(), b"", b"11 malformed",
                          b"11 1 8:1 / / rw - ext4", b"11 1 8:1 / / rw - ext4 disk rw\n" * 2):
                with patch.object(Path, "read_bytes", side_effect=[table]), self.assertRaises(slots.Refused):
                    slots._snapshot()
            for kind in (b"ext4", b"tmpfs", b"overlay", b"xfs"):
                table = (b"110 1 0:98 / /elsewhere rw - fuse.bindfs other rw\n"
                         b"11 1 8:1 / /private rw - " + kind + b" disk rw\n")
                with self.subTest(kind=kind), patch.object(Path, "read_bytes", return_value=table):
                    self.assertEqual(slots.root_dir(), self.tmp_path)

    @unittest.skipIf(os.name == "nt", "POSIX registry selection")
    def test_independent_store_with_similar_prefix_still_reaps_stale_claim(self):
        root = self.tmp_path / "host-lock-other"
        store = root / "TESTHOST.slots"
        store.mkdir(parents=True)
        link = self.tmp_path / "alias"
        link.symlink_to(root, target_is_directory=True)
        os.environ[slots.ROOT_ENV] = str(link)
        stale = store / "claim-absent.json"
        stale.write_bytes(b'{"pid":123,"creation_time":123}')
        with patch.object(slots, "process_state", return_value="absent"):
            status = slots.status()
        self.assertEqual(status["root"], str(link))
        self.assertEqual(status["claims"], [])
        self.assertFalse(stale.exists())


@unittest.skipUnless(os.name == "nt", "Windows job helpers")
class IdleHelperTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def check_helper(self, *, outside=False, sibling=False, hold_command=False):
        folder = "Microsoft Visual Studio copy" if outside else "Microsoft Visual Studio"
        helper = self.tmp_path / folder / "2022/BuildTools/VC/Tools/MSVC/14.0/bin/Hostx64/x64/VCTIP.EXE"
        helper.parent.mkdir(parents=True)
        shutil.copyfile(Path(os.environ["SystemRoot"]) / "System32/ping.exe", helper)
        ready, finish = self.tmp_path / "ready", self.tmp_path / "finish"
        worker = script(self.tmp_path, "worker.py", "while not os.path.exists(sys.argv[1]): time.sleep(0.02)\n")
        command = script(self.tmp_path, "command.py", (
            "import subprocess\nfrom pathlib import Path\n"
            "p = subprocess.Popen([sys.argv[1], '-n', sys.argv[2], '127.0.0.1'], stdout=subprocess.DEVNULL)\n"
            "if sys.argv[3] == 'sibling':\n"
            "    subprocess.Popen([sys.executable, sys.argv[6], sys.argv[5]])\n"
            "h.write_json(Path(sys.argv[4]), {'helper': [p.pid, h.creation_time(p.pid)], 'command': h.self_identity()})\n"
            "if sys.argv[3] == 'hold':\n"
            "    while not Path(sys.argv[5]).exists(): time.sleep(0.02)\n"
            "sys.exit(23)\n"))
        mode = "hold" if hold_command else "sibling" if sibling else "alone"
        runner = script(self.tmp_path, "runner.py", (
            "os.environ['ProgramFiles'] = os.path.dirname(__file__)\n"
            "sys.exit(h.main(['run', '--cores', '1', '--lane', 'build', '--work-id', 'link', '--', *sys.argv[1:]]))\n"))
        proc = subprocess.Popen([sys.executable, runner, sys.executable, command, str(helper),
                                 "3" if outside else "30", mode, str(ready), str(finish), worker],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            self.assertTrue(wait_for(lambda: ready.exists() or proc.poll() is not None))
            ids = slots.read_json(ready)
            self.assertIsNotNone(ids)
            if not hold_command:
                self.assertTrue(wait_for(lambda: slots.process_state(*ids["command"]) == "absent"))
            if hold_command or sibling or outside:
                time.sleep(0.4)  # Several private runner polls.
                self.assertEqual(slots.process_state(*ids["helper"]), "alive")
                self.assertIsNone(proc.poll())
                self.assertTrue(list(slots.slots_dir().glob("claim-*.json")))
            finish.touch()
            _, err = proc.communicate(timeout=10)
            self.assertEqual(proc.returncode, 23, err)
            self.assertEqual(slots.process_state(*ids["helper"]), "absent")
            self.assertFalse(list(slots.slots_dir().glob("claim-*.json")))
            end, = [row for path in slots.util_dir().glob("events-*.jsonl")
                    for row in map(json.loads, path.read_text().splitlines()) if row["event"] == "end"]
            self.assertEqual(end.get("ended_helpers", []), [] if outside else ["vctip.exe"])
            self.assertEqual(end.get("ended_helper_count", 0), 0 if outside else 1)
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=10)

    def test_helper_alone_releases_claim(self):
        self.check_helper()

    def test_helper_waits_for_other_member(self):
        self.check_helper(sibling=True)

    def test_same_name_outside_installation_drains_normally(self):
        self.check_helper(outside=True)

    def test_helper_waits_for_command(self):
        self.check_helper(hold_command=True)

    def test_stale_pid_outside_job_cannot_be_ended(self):
        tree = slots.Tree([max(CPUS)], None, contain_self=False)
        self.addCleanup(slots._CloseHandle, tree.job)
        with patch.object(tree, "members", return_value=[os.getpid()]), \
                patch.object(slots, "_is_vctip", return_value=True), \
                patch.object(slots, "_TerminateProcess") as terminate:
            self.assertEqual(tree.end_idle_helpers(tree.members()), [])
            terminate.assert_not_called()


class BackgroundPolicyTests(unittest.TestCase):
    def test_ordinary_claims_can_reclaim_background_cores(self):
        config = {"cores": [0, 1, 2, 3], "keep_free": 0}
        timed = {"held": True, "cores": [0]}
        claims = [{"cores": [1, 2], "background": True}, {"cores": [3]}]
        self.assertEqual(slots.available(config, timed, claims), [])
        self.assertEqual(slots.available(config, timed, claims, background=False), [1, 2])

    def test_background_requests_take_cores_from_the_far_end_of_the_order(self):
        room = slots.available(config8(), FREE, [])
        self.assertEqual(slots.background_order(config8(), room), [0, 1, 2, 3, 4, 5, 6, 7])
        # the CI floor is still taken first; the other cores then come from the far end
        self.assertEqual(slots.background_order(FLOOR8, slots.available(FLOOR8, FREE, [])), [1, 0, 2, 3, 4, 5, 6, 7])
        claims = [{"cores": [7, 6]}, {"cores": [0], "background": True}]
        self.assertEqual(slots.background_order(config8(), slots.available(config8(), FREE, claims)), [1, 2, 3, 4, 5])

    def test_background_placement_preserves_the_reserve_with_an_ordinary_core_pool(self):
        room = slots.available(CONFIG4, FREE, [])
        background_cores = slots.background_order(CONFIG4, room)[:1]
        claims = [{"cores": background_cores, "background": True}]
        head = ticket("head", 3, None, core_pool=[0, 1, 3])
        self.assertEqual(slots._head_start(CONFIG4, FREE, claims, head), ({0, 1, 3}, {0}))

    def test_reserve_keeps_the_ci_floor_separate_and_allows_lender_handoffs(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 7], "ci_floor": 1}
        background = {"cores": [7, 0], "background": True, "state": "suspended"}
        claims = [background, shared("s", [1], [1, 2])]
        # Only one new core fits. The lender can narrow, but the background claim keeps both cores.
        self.assertIsNone(slots._head_start(config, FREE, claims, ticket("h", 2, core_pool=[2, 3, 7])))
        self.assertEqual(slots._head_start(config, FREE, claims, ticket("h", 2, core_pool=[0, 3, 7])),
                         ({0, 3}, {0, -1}))
        self.assertEqual(slots._head_start(config, FREE, claims, ticket("h", 2)), ({0, 2}, {0, 2}))
        background["draining"] = True
        self.assertIsNone(slots._head_start(config, FREE, claims, ticket("h", 2)))

    def test_partial_handoff_keeps_the_other_background_cores_in_the_budget(self):
        # A background job can resume when the borrower is demoted. Its other cores still count.
        for groups in ([[0, 1]], [[0], [1]]):
            with self.subTest(groups=groups):
                claims = [{"cores": cores, "background": True} for cores in groups]
                head = ticket("h", 3, core_pool=[1, 2, 3])
                self.assertIsNone(slots._head_start(CONFIG4, FREE, claims, head))
                self.assertEqual(slots._head_start(CONFIG4, FREE, claims, ticket("h", 3)), ({0, 1, 2}, {0, 1}))
                timed = {"held": True, "cores": [0]}
                self.assertEqual(slots.available(CONFIG4, timed, claims, background=False), [1, 2])
                # An earlier handoff on 1 must not charge it twice.
                self.assertEqual(slots.available(CONFIG4, FREE, claims + [{"cores": [1]}], background=False), [0, 2])

    def test_review_states_keep_mains_outcome_for_ordinary_requests_and_predictions(self):
        # review round 1, state 1: preference 0 to 4, ordinary C on 0, 1, 4, background G on 3, a three-core head
        config = {"cores": [0, 1, 2, 3, 4], "keep_free": 0, "priority": "below_normal"}
        claims = [{"cores": [0, 1, 4]}, {"cores": [3], "background": True}]
        head = ticket("head", 3, None)
        self.assertIsNone(admits(config, FREE, claims, [head, ticket("b", 1, core_pool=[2])], "b"))
        # State 2 assumed the owner of 2 would keep yielding through command
        # exit. A completed demotion gives that guarantee under the drain policy.
        config4 = {"cores": [0, 1, 2, 3], "keep_free": 0, "priority": "below_normal"}
        yielded = {"cores": [2], "background": True, "draining": False, "state": "running",
                   "on_overdue": "demote", "overdue": True, "overdue_action": "demote"}
        claims2 = [{"cores": [1, 3]}, yielded]
        self.assertEqual(admits(config4, FREE, claims2, [head, ticket("b", 1, core_pool=[0])], "b"), [0])
        flag = ticket("b", 1, core_pool=[0], on_overdue="flag", backfill_policy=0)
        self.assertEqual(admits(config4, FREE, claims2, [head, flag], "b"), [0])
        # The same handoff is needed with and without the backfill.
        for rest in ([yielded], [yielded, {"cores": [0], "backfill": True}]):
            chosen, handoffs = slots._head_start(config4, FREE, rest, head)
            actual = slots.available(config4, FREE, rest, background=False)[:3]   # run()'s ordinary choice
            self.assertEqual(chosen, set(actual))
            self.assertEqual(handoffs, {2})

    def test_matching_handoffs_now_do_not_rule_out_a_first_exclusive_drain(self):
        config = {**CONFIG4, "keep_free": 0}
        head = ticket("head", 3, None)
        small = ticket("b", 1, core_pool=[0])
        flag = dict(small, on_overdue="flag", backfill_policy=0)
        holder = {"cores": [1, 3]}
        legacy = {"cores": [2], "background": True}
        # The original placement fixture predates drains. The launcher rejects
        # legacy records before backfill. A missing field cannot prove demotion.
        with self.assertRaisesRegex(slots.Refused, "lacks the draining field"):
            slots._check_drain_rollout([dict(legacy, id="g", state="running")])
        owner = dict(legacy, id="g", state="running", draining=False)
        slots._check_drain_rollout([owner])
        backfill = {"cores": [0], "backfill": True}
        for peer in (legacy, owner, dict(owner, state="suspended"), dict(owner, on_overdue="demote")):
            with self.subTest(peer=peer):
                for rest, chosen in (([peer], {0, 1, 2}), ([peer, backfill], {1, 2, 3})):
                    self.assertEqual(slots._head_start(config, FREE, rest, head), (chosen, {2}))
                    self.assertEqual(set(slots.available(config, FREE, rest, background=False)[:3]), chosen)
                self.assertIsNone(admits(config, FREE, [holder, peer], [head, small], "b"))
                self.assertIsNone(admits(config, FREE, [holder, peer], [head, flag], "b"))
        # The leader can exit before the holder releases 1 and 3. Now the
        # helper owns 2 exclusively, so the head needs the backfill's core.
        drain = dict(owner, draining=True)
        self.assertIsNone(admits(config, FREE, [holder, drain], [head, flag], "b"))
        self.assertEqual(slots._head_start(config, FREE, [drain], head), ({0, 1, 3}, set()))
        self.assertIsNone(slots._head_start(config, FREE, [drain, backfill], head))
        self.assertEqual(slots.available(config, FREE, [drain, backfill], background=False), [1, 3])

    def test_a_first_drain_still_allows_backfill_when_the_head_has_a_spare_core(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4], "keep_free": 0}
        head = ticket("head", 3, None)
        owner = {"cores": [2], "background": True, "draining": False, "state": "running"}
        claims = [{"cores": [1, 3, 4]}, owner]
        small = ticket("b", 1, core_pool=[0], on_overdue="flag", backfill_policy=0)
        self.assertEqual(admits(config, FREE, claims, [head, small], "b"), [0])
        # After the holder exits and 2 starts draining, 4 can replace 0.
        rest = [dict(owner, draining=True), {"cores": [0], "backfill": True}]
        self.assertEqual(slots._head_start(config, FREE, rest, head), ({1, 3, 4}, set()))

    def test_old_and_new_copies_agree_whichever_placed_the_background_claims(self):
        """A background claim placed by an old copy (front of the order) or a new one (far end): every copy's
        prediction of an ordinary head is the cores that head's admission really takes, because both read the
        live claims and choose ordinary cores the same way; only where background work sits differs."""
        old_choice = lambda config, room: room                                    # noqa: E731  main's background choice
        new_choice = slots.background_order
        for config in (config8(), config8(1), FLOOR8):
            for background_cores, ordinary in ((1, [{"cores": [7]}]), (2, []), (3, [{"cores": [5, 4]}])):
                for place in (old_choice, new_choice):
                    room = slots.available(config, FREE, ordinary)
                    bg = {"cores": sorted(place(config, room)[:background_cores]), "background": True}
                    claims = ordinary + [bg]
                    for wanted in range(1, 8):
                        with self.subTest(config=config["cores"], bg=bg["cores"], wanted=wanted, new=place is new_choice):
                            head = ticket("head", wanted, None)
                            predicted = slots._head_start(config, FREE, claims, head)
                            room_o = slots.available(config, FREE, claims, background=False)
                            if len(room_o) < wanted:
                                self.assertIsNone(predicted)
                                continue
                            self.assertEqual(predicted[0], set(room_o[:wanted]))
                            self.assertEqual(predicted[1], set(room_o[:wanted]) & set(bg["cores"]))

    def test_a_lone_shared_request_starts_as_on_main(self):
        # review round 1, finding 2: preference 0 to 3, keep_free 1, background on 0, a lone shared request (1 to 3)
        claims = [{"cores": [0], "background": True}]
        room = slots.available(CONFIG4, FREE, claims, background=False)
        guarantee = sorted(room[:1])                                             # run()'s ordinary choice
        base = {"id": "s", "lane": "l", "work_id": "w", "shared": True, "max_cores": 3, "background": False}
        record = slots._claim_record(base, guarantee, "below_normal", "t", "t", 0.0, CONFIG4, FREE, claims, None, True)
        self.assertEqual((record["guaranteed"], record["cores"]), ([0], [0, 1, 2]))

    def test_background_placement_changes_only_where_background_work_sits(self):
        """For a table of states: an admitted background request gets the same number of cores from the same room,
        the CI floor first, and the cores latest in the preference order when no reserve applies. In that case an
        ordinary request admitted next that fits in the cores no claim holds does not meet it at that admission
        (later ones still can, once other claims end). Ordinary choices, shared expansion and every admit-or-wait
        outcome are computed by main's code (available(), _claim_record) on the same claims."""
        bg = lambda *c: {"cores": list(c), "background": True}                   # noqa: E731
        no_play = {"cores": [7, 6, 5, 4, 1, 0], "keep_free": 0, "priority": "below_normal"}   # 2 and 3 reserved
        states = [(config8(), FREE, []), (config8(1), FREE, [{"cores": [7]}]), (FLOOR8, FREE, []),
                  (FLOOR8, FREE, [bg(1)]), (no_play, FREE, [{"cores": [7, 6]}]),
                  (config8(), {"held": True, "cores": [0, 1]}, [{"cores": [7]}]),
                  (config8(), FREE, [shared("s", [7], [7, 6, 5])]), (CONFIG4, FREE, [])]
        for config, timed, claims in states:
            room = slots.available(config, timed, claims)
            floor = set(slots.ci_floor_cores(config))
            for wanted in range(1, 7):
                if len(room) < wanted:
                    continue
                with self.subTest(config=config["cores"], timed=timed, claims=claims, wanted=wanted):
                    chosen = slots.background_order(config, room)[:wanted]
                    self.assertEqual(len(chosen), wanted)
                    self.assertLessEqual(set(chosen), set(room))
                    self.assertLessEqual(set(chosen), set(config["cores"]) - set(timed["cores"] if timed["held"] else []))
                    taken_floor = [c for c in chosen if c in floor]
                    self.assertEqual(taken_floor, [c for c in room if c in floor][:len(taken_floor)])
                    order = config["cores"]
                    rest = [c for c in chosen if c not in floor]
                    skipped = [c for c in room if c not in floor and c not in rest]
                    if config["keep_free"]:
                        self.assertEqual(chosen, room[:wanted])
                    elif rest and skipped:
                        self.assertGreater(min(order.index(c) for c in rest), max(order.index(c) for c in skipped))
                    after = claims + [{"cores": sorted(chosen), "background": True}]
                    ordinary_room = slots.available(config, timed, after, background=False)
                    if not config["keep_free"] and not floor and not any(c.get("background") for c in claims):
                        # ordinary work fills the front first and reaches this claim only when nothing else is left
                        for size in range(1, len(ordinary_room) - wanted + 1):
                            self.assertFalse(set(ordinary_room[:size]) & set(chosen))
                    for shared_max in (2, 3):
                        base = {"id": "s", "lane": "l", "work_id": "w", "shared": True, "max_cores": shared_max,
                                "background": False}
                        guarantee = sorted(ordinary_room[:1])
                        record = slots._claim_record(base, guarantee, "below_normal", "t", "t", 0.0, config, timed,
                                                     after, None, True)
                        self.assertEqual(record["guaranteed"], guarantee)
                        self.assertLessEqual(len(record["cores"]), shared_max)
                        self.assertLessEqual(set(record["cores"]) - set(guarantee),
                                             set(slots.unclaimed(config, timed, after + [{"cores": guarantee}])))

    def test_background_conflicts_with_live_ordinary_claims_even_before_start(self):
        with patch.object(slots, "conflicts", return_value=False), \
                patch.object(slots, "_claims_or_none", return_value=[{"cores": [1], "state": "suspended"}]):
            self.assertTrue(slots.claim_conflicts([1], True))
            self.assertFalse(slots.claim_conflicts([2], True))
            self.assertFalse(slots.claim_conflicts([1], False))

    def test_partial_suspension_cannot_admit_foreground_work(self):
        with patch.object(slots, "_claims_or_none", return_value=[
                {"id": "ci", "cores": [1], "background": True, "state": "running"}]):
            self.assertTrue(slots.background_busy([1], "build"))
        with patch.object(slots, "_claims_or_none", return_value=[
                {"id": "ci", "cores": [1], "background": True, "state": "suspended"}]):
            self.assertFalse(slots.background_busy([1], "build"))


class BackgroundProcessTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp
    tearDown = HostSlotsTests.tearDown
    def test_ci_suspends_for_ordinary_work_and_resumes_after_release(self):
        count = self.tmp_path / "background-count"
        release = self.tmp_path / "foreground-release"
        active = self.tmp_path / "foreground-active"
        ticker = script(self.tmp_path, "background-tick.py", "n = 0\nwhile True:\n    n += 1\n"
                        "    open(sys.argv[1], 'w').write(str(n))\n    time.sleep(0.02)\n")
        hold = script(self.tmp_path, "foreground-hold.py", "from pathlib import Path\n"
                      "Path(sys.argv[1]).write_text('up')\n"
                      "while not Path(sys.argv[2]).exists(): time.sleep(0.02)\n")
        ci = cli("run", "--background", "--priority", "idle", "--lane", "ci", "--work-id", "ci",
                 "--cores", "1", "--", sys.executable, ticker, str(count))
        foreground = None
        try:
            self.assertTrue(wait_for(lambda: counter(count) > 5))
            foreground = cli("run", "--lane", "build", "--work-id", "build", "--cores", str(len(CPUS)),
                             "--", sys.executable, hold, str(active), str(release))
            self.assertTrue(wait_for(active.exists))
            ci_claim = next(c for c in slots.status()["claims"] if c["lane"] == "ci")
            self.assertEqual(ci_claim["state"], "suspended")
            frozen = counter(count)
            time.sleep(0.2)
            self.assertEqual(counter(count), frozen)
            release.write_text("go")
            self.assertEqual(foreground.wait(timeout=30), 0)
            self.assertTrue(wait_for(lambda: counter(count) > frozen + 5))
        finally:
            release.write_text("go")
            if foreground:
                foreground.wait(timeout=30)
            ci.terminate()
            ci.wait(timeout=30)

    @needs_two
    def test_background_work_sits_where_ordinary_work_comes_last(self):
        count = self.tmp_path / "background-count"
        release = self.tmp_path / "foreground-release"
        active = self.tmp_path / "foreground-active"
        ticker = script(self.tmp_path, "background-tick.py", "n = 0\nwhile True:\n    n += 1\n"
                        "    open(sys.argv[1], 'w').write(str(n))\n    time.sleep(0.02)\n")
        hold = script(self.tmp_path, "foreground-hold.py", "from pathlib import Path\n"
                      "Path(sys.argv[1]).write_text('up')\n"
                      "while not Path(sys.argv[2]).exists(): time.sleep(0.02)\n")
        ci = cli("run", "--background", "--priority", "idle", "--lane", "ci", "--work-id", "ci",
                 "--cores", "1", "--", sys.executable, ticker, str(count))
        foreground = None
        try:
            self.assertTrue(wait_for(lambda: counter(count) > 5))
            order = slots.load_config()["cores"]
            ci_cores = next(c for c in slots.status()["claims"] if c["lane"] == "ci")["cores"]
            self.assertEqual(ci_cores, [order[-1]])                  # the last core in the preference order
            foreground = cli("run", "--lane", "build", "--work-id", "build", "--cores", "1",
                             "--", sys.executable, hold, str(active), str(release))
            self.assertTrue(wait_for(active.exists))
            claims = {c["lane"]: c for c in slots.status()["claims"]}
            self.assertEqual(claims["build"]["cores"], [order[0]])  # ordinary work: the front, as on main
            self.assertEqual(claims["ci"]["state"], "running")
            moving = counter(count)
            self.assertTrue(wait_for(lambda: counter(count) > moving + 5))
            release.write_text("go")
            self.assertEqual(foreground.wait(timeout=30), 0)
        finally:
            release.write_text("go")
            if foreground:
                foreground.wait(timeout=30)
            ci.terminate()
            ci.wait(timeout=30)

    @unittest.skipUnless(os.name == "nt", "existing process adoption uses Windows jobs")
    def test_existing_worker_is_pinned_idle_and_claim_releases_at_exit(self):
        from ctypes import wintypes
        started, release, ready = (self.tmp_path / name for name in ("worker-started", "worker-release", "adopt-ready"))
        body = script(self.tmp_path, "existing-worker.py", "from pathlib import Path\n"
                      "Path(sys.argv[1]).write_text('up')\n"
                      "while not Path(sys.argv[2]).exists(): time.sleep(0.02)\n")
        # The fixture is an existing native worker, not the Windows venv
        # redirector and its separately contained interpreter descendant.
        worker_command = [getattr(sys, "_base_executable", sys.executable), body, str(started), str(release)]
        worker = None
        controller = None
        try:
            for _ in range(3):
                before = slots.process_table()
                worker = subprocess.Popen(worker_command)
                self.assertTrue(wait_for(lambda: started.exists() or worker.poll() is not None))
                self.assertTrue(started.exists(), "adoption fixture exited before signaling readiness")
                self.assertIsNone(worker.poll(), "adoption fixture exited before inspection")
                stamp = slots.creation_time(worker.pid)
                self.assertIsNotNone(stamp, "could not verify adoption fixture creation time")
                apparent_children = {pid: row for pid, row in slots.process_table().items()
                                     if row[0] == worker.pid}
                if not apparent_children:
                    break
                # The script is childless. Only replace a worker when every apparent
                # child was already linked to that PID and predates this worker.
                for pid, row in apparent_children.items():
                    self.assertEqual(before.get(pid), row, f"unexpected adoption fixture child {pid}")
                    child_stamp = slots.creation_time(pid)
                    self.assertIsNotNone(child_stamp, f"could not verify apparent child {pid}")
                    self.assertLess(child_stamp, stamp, f"unexpected adoption fixture child {pid}")
                release.write_text("go")
                self.assertEqual(worker.wait(timeout=30), 0)
                worker = None
                started.unlink()
                release.unlink()
            else:
                self.fail("could not start a childless adoption fixture in three attempts")

            identity = self.tmp_path / "worker.json"
            slots.write_json(identity, {"pid": worker.pid, "creation": stamp, "descendants": []})
            controller = cli("adopt", "--background", "--priority", "idle", "--lane", "ci", "--work-id", "adopt",
                             "--cores", "1", "--worker", str(identity), "--ready", str(ready))
            wait_for(lambda: ready.exists() or controller.poll() is not None)
            if not ready.exists():
                if controller.poll() is None:
                    controller.terminate()
                out, err = controller.communicate(timeout=30)
                self.fail(f"adoption did not become ready; exit={controller.returncode}; stdout={out}; stderr={err}")
            admitted = slots.read_json(ready)
            self.assertEqual(admitted["worker_creation"], stamp)
            handle = slots._OpenProcess(slots.PROCESS_QUERY_LIMITED_INFORMATION, False, worker.pid)
            try:
                affinity, system = slots.ctypes.c_size_t(0), slots.ctypes.c_size_t(0)
                self.assertTrue(slots._GetProcessAffinityMask(handle, slots.ctypes.byref(affinity), slots.ctypes.byref(system)))
                self.assertEqual(affinity.value, 1 << CPUS[0])   # background work: the last core in the order
                get_priority = slots._fn(slots._k32, "GetPriorityClass", wintypes.DWORD, wintypes.HANDLE)
                self.assertEqual(get_priority(handle), slots.PRIORITY_CLASS["idle"])
            finally:
                slots._CloseHandle(handle)
            release.write_text("go")
            self.assertEqual(worker.wait(timeout=30), 0)
            out, err = controller.communicate(timeout=30)
            self.assertEqual(controller.returncode, 0, f"stdout={out}; stderr={err}")
            self.assertEqual(slots.status()["claims"], [])
            self.assertFalse(ready.exists())
        finally:
            try:
                if worker is not None and worker.poll() is None:
                    release.write_text("go")
                    try:
                        worker.wait(timeout=30)
                    except subprocess.TimeoutExpired:
                        worker.kill()
                        worker.wait(timeout=30)
                        raise
            finally:
                if controller and controller.poll() is None:
                    controller.terminate()
                    controller.wait(timeout=30)


class OrdinaryAdmissionPathTests(unittest.TestCase):
    """review round 2 (P3): the real ordinary admission in run(), beside background claims placed by both the old
    rule (front of the order) and the new one (far end), publishes exactly the cores the backfill engine predicts
    for that head (_head_start), and a shared request's guarantee and expansion follow main's code. A change to
    run()'s ordinary core choice makes this fail."""
    setUp = HostSlotsTests.setUp
    tearDown = HostSlotsTests.tearDown

    def write(self, cid, cores, background):
        pid, creation = slots.self_identity()
        slots.write_json(self.host / f"TESTHOST.slots/claim-{cid}.json", {
            "schema": slots.SCHEMA, "id": cid, "pid": pid, "creation_time": creation, "lane": "l",
            "work_id": f"w-{cid[:4]}", "cores": cores, "background": background, "priority": "below_normal",
            "state": "running", "acquired_at": slots.now_utc(), **({"draining": False} if background else {})})

    def admit(self, wanted, **kwargs):
        seen = []
        with patch.object(slots, "_run_claimed",
                          side_effect=lambda claim, *a, **k: seen.append(slots.read_json(claim)) or 0):
            slots.run("l", "probe", wanted, ["unused"], **kwargs)
        self.assertEqual(len(seen), 1)
        return seen[0]

    def test_head_waits_for_an_unreadable_claim_unless_it_vanished(self):
        folder = slots.slots_dir()
        slots.write_json(folder / "config.json", {"cores": str(CPUS[0])})
        self.write("a" * 32, [CPUS[0]], False)
        owner = folder / f"claim-{'a' * 32}.json"
        with self.assertRaises(slots.NoRoom):  # readable owner
            self.admit(1)

        read = slots.read_shared
        for vanished in (False, True):
            def fail_read(path):
                if path == owner:
                    if vanished:
                        owner.unlink()
                    raise OSError("claim read failed")
                return read(path)

            with self.subTest(vanished=vanished), patch.object(slots, "read_shared", fail_read):
                if vanished:
                    self.assertEqual(self.admit(1)["cores"], [CPUS[0]])
                else:
                    with self.assertRaises(slots.NoRoom):
                        self.admit(1)
                    self.assertTrue(owner.exists())
                self.assertFalse(list(folder.glob("queue-*.json")))

    def test_unreadable_later_ticket_and_delay_do_not_block_the_head(self):
        folder = slots.slots_dir()
        (folder / f"queue-z-{1:020d}-{'a' * 32}.json").write_text("{ torn")
        (folder / f"delay-{'b' * 32}.json").write_text("{ torn")
        self.assertEqual(len(self.admit(1)["cores"]), 1)

    def test_reserve_counts_background_cores_outside_the_pool_in_admission_and_prediction(self):
        slots.write_json(slots.slots_dir() / "config.json", {"cores": "0-3", "keep_free": 1})
        self.write("a" * 32, [0], True)
        claims = slots.live_claims()
        with patch.object(slots, "cpu_total", return_value=4):
            with self.subTest("disjoint admission"), self.assertRaises(slots.NoRoom):
                self.admit(3, core_pool=[1, 2, 3], pool_reason="isolation")
            with self.subTest("disjoint prediction"):
                head = ticket("h", 3, core_pool=[1, 2, 3])
                self.assertIsNone(slots._head_start(CONFIG4, FREE, claims, head))
            self.assertEqual(self.admit(2, core_pool=[1, 2, 3], pool_reason="isolation")["cores"], [1, 2])
            for order in ("0-3", "1-3,0"):
                with self.subTest(order=order):
                    slots.write_json(slots.slots_dir() / "config.json", {"cores": order, "keep_free": 1})
                    head = ticket("h", 3, core_pool=[0, 1, 2, 3])
                    self.assertEqual(slots._head_start(slots.load_config(), FREE, claims, head), ({0, 1, 2}, {0}))
                    self.assertEqual(self.admit(3, core_pool=head["core_pool"], pool_reason="isolation")["cores"],
                                     [0, 1, 2])

    def test_wait_deadline_is_checked_after_a_successful_head_or_backfill_decision(self):
        folder = slots.slots_dir()
        slots.write_json(folder / "config.json", {"cores": "0-1", "lending": True})
        with patch.object(slots, "cpu_total", return_value=2):
            for backfill in (False, True):
                if backfill:
                    # A two-core head waits for the holder. One core can backfill with a delay debit.
                    self.write("c" * 32, [0], False)
                    pid, creation = slots.self_identity()
                    head = ticket("a" * 32, 2, 3600.0, pid=pid, creation_time=creation,
                                  config_sha256=slots.config_digest(slots.load_config()))
                    slots.write_json(folder / f"queue-{1:020d}-{head['id']}.json", head)
                for elapsed, timeout, expires in ((1.25, 1.0, True), (1.0, 1.0, False), (1.25, None, False),
                                                  (0.0, 0.0, False), (0.25, 0.0, True)):
                    with self.subTest(backfill=backfill, elapsed=elapsed, timeout=timeout):
                        self.check_wait_deadline(backfill, elapsed, timeout, expires)
                with self.subTest(backfill=backfill, wait=False):
                    self.check_wait_deadline(backfill, 1.25, 1.0, expires=False, wait=False)

    def check_wait_deadline(self, backfill, elapsed, timeout, expires, *, wait=True):
        folder, own = slots.slots_dir(), "b" * 32
        decision = "backfill_admission" if backfill else "available"
        decide = getattr(slots, decision)

        def finish(*args, **kwargs):
            result = decide(*args, **kwargs)
            self.assertTrue((folder / ".mutex").is_dir())
            clock.monotonic.return_value = 1000.0 + elapsed
            return result

        with patch.object(slots, "time", wraps=time) as clock, patch.object(slots, decision, finish), \
                patch.object(slots, "poll_seconds", side_effect=AssertionError("unexpected second poll")), \
                patch.object(slots, "write_json", wraps=slots.write_json) as write, \
                patch.object(slots, "_set_lending_marker", wraps=slots._set_lending_marker) as marker, \
                patch.object(slots, "_run_claimed", return_value=0) as worker:
            clock.monotonic.return_value = 1000.0
            options = dict(wait=wait, wait_timeout=timeout, claim_id=own, shared=not backfill,
                           max_seconds=60.0, on_overdue="demote")
            if expires:
                with self.assertRaises(slots.NoRoom):
                    slots.run("l", "probe", 1 if backfill else 2, ["unused"], **options)
                worker.assert_not_called()
                marker.assert_not_called()
                self.assertFalse(any(call.args[0].name.startswith(("claim-", "delay-"))
                                     for call in write.call_args_list))
            else:
                slots.run("l", "probe", 1 if backfill else 2, ["unused"], **options)
                worker.assert_called_once()
                deadline = 1060.0 if backfill else 1060.0 + elapsed
                self.assertEqual(worker.call_args.kwargs["overdue"], {"deadline_mono": deadline, "action": "demote"})
                if backfill:
                    self.assertTrue(slots._delay_window_path("a" * 32).exists())
                else:
                    marker.assert_any_call(own, True)
            self.assertFalse(list(folder.glob(f"queue-*-{own}.json")))

    def test_ordinary_admission_matches_the_prediction_beside_old_and_new_background_placements(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=8):
            config = slots.load_config()
            self.write("1" * 32, [7], False)                                   # an ordinary claim on the first core
            room = slots.available(config, FREE, slots.live_claims())
            old_placed = sorted(room[:1])                                        # main's background choice
            new_placed = sorted(slots.background_order(config, room)[:1])        # this change's choice
            self.assertEqual((old_placed, new_placed), ([6], [0]))
            self.write("2" * 32, old_placed, True)
            self.write("3" * 32, new_placed, True)
            claims = slots.live_claims()
            self.assertEqual(len(claims), 3)
            for wanted in (1, 3, 5):
                with self.subTest(wanted=wanted):
                    predicted, handoffs = slots._head_start(config, FREE, claims, {"id": "h", "cores_wanted": wanted})
                    record = self.admit(wanted)
                    self.assertEqual(record["cores"], sorted(predicted))
                    self.assertEqual(handoffs, set(record["cores"]) & {6, 0})
                    self.assertEqual(len(slots.live_claims()), 3)                # the probe's claim was released
            # main's order: the first free cores in preference order, the old-placed background core included
            self.assertEqual(sorted(slots._head_start(config, FREE, claims, {"id": "h", "cores_wanted": 3})[0]),
                             [4, 5, 6])
            # a shared request (1 to 3): its guarantee is the predicted ordinary choice, its expansion main's
            predicted, _ = slots._head_start(config, FREE, claims, {"id": "h", "cores_wanted": 1})
            record = self.admit(3, shared=True, min_cores=1)
            self.assertEqual(record["guaranteed"], sorted(predicted))
            self.assertEqual(record["guaranteed"], [6])
            extra = slots.unclaimed(config, FREE, claims + [{"id": "x", "cores": record["guaranteed"]}])[:2]
            self.assertEqual(record["cores"], sorted(record["guaranteed"] + extra))
            self.assertEqual(record["cores"], [4, 5, 6])


def snapshot_of(tickets, claims=()):
    """A `_snapshot` result with these live tickets and claims and nothing unreadable."""
    return {"tickets": list(tickets), "claims": list(claims), "unreadable": set(), "names": set(), "records": {}}


def config8(keep_free=0):
    return {"cores": [7, 6, 5, 4, 3, 2, 1, 0], "keep_free": keep_free, "priority": "below_normal"}


FREE = {"held": False, "cores": []}


def ticket(name, wanted, max_seconds=60.0, **extra):
    record = {"id": name, "cores_wanted": wanted, "background": False, **extra}
    if max_seconds is not None:
        record["max_seconds"] = max_seconds
    return record


def admits(config, timed, claims, tickets, claim_id):
    """backfill_admits with the head queued under this config, as run() records it."""
    tickets = [{**tickets[0], "config_sha256": slots.config_digest(config)}, *tickets[1:]]
    return slots.backfill_admits(config, timed, claims, tickets, claim_id)


class BackfillPolicyTests(unittest.TestCase):
    """Backfill: a request may start before the queue head only if no release order of the running claims
    lets the head start without backfills but not with them."""

    def test_head_with_room_is_never_backfilled_around(self):
        # the head fits now: a backfill that takes its room is refused (the empty release set)
        claims = [{"cores": [7, 6, 5, 4]}]
        assert admits(config8(), FREE, claims, [ticket("head", 4, None), ticket("t", 2)], "t") is None
        assert admits(config8(), FREE, [], [ticket("head", 4, None)], "head") is None

    def test_request_without_declared_limit_never_backfills(self):
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        tickets = [ticket("head", 4, None), ticket("t", 2, None)]
        assert admits(config8(), FREE, claims, tickets, "t") is None
        for bad in (0, -1, True, float("inf"), float("nan"), "60", 1e300, slots.BACKFILL_MAX_SECONDS + 1):
            assert slots._backfill_cores(config8(), FREE, claims, tickets[0], ticket("t", 2, bad)) is None

    def test_one_releasing_claim_admits_a_backfill_into_free_cores(self):
        # the 18:17 case scaled down: one large claim, two free cores, the head wants four
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        tickets = [ticket("head", 4, None), ticket("t", 2)]
        assert admits(config8(), FREE, claims, tickets, "t") == [0, 1]

    def test_a_release_subset_that_the_backfill_would_delay_refuses(self):
        # releasing either claim alone lets the head start (5 >= 4) without the backfill, not with it (3 < 4)
        claims = [{"cores": [7, 6, 5]}, {"cores": [4, 3, 2]}]
        tickets = [ticket("head", 4, None), ticket("t", 2)]
        assert admits(config8(), FREE, claims, tickets, "t") is None
        assert admits(config8(), FREE, claims, [tickets[0], ticket("t", 1)], "t") == [1]

    def test_existing_backfills_count_cumulatively(self):
        claims = [{"cores": [7, 6, 5, 4, 3]}, {"cores": [2], "backfill": True}]
        head = ticket("head", 6, None)
        assert admits(config8(), FREE, claims, [head, ticket("t", 2)], "t") is None
        assert admits(config8(), FREE, claims, [head, ticket("t", 1)], "t") == [1]

    def test_only_ordinary_requests_backfill_behind_an_ordinary_head(self):
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        head = ticket("head", 4, None)
        assert admits(config8(), FREE, claims, [head, ticket("t", 2)], "t") == [0, 1]
        assert admits(config8(), FREE, claims, [head, ticket("t", 2, background=True)], "t") is None
        # review r3: later ordinary requests overtake a background head, so it is never backfilled around
        background_head = ticket("head", 4, None, background=True)
        assert admits(config8(), FREE, claims, [background_head, ticket("t", 2, background=True)], "t") is None
        # an ordinary head ignores background claims, exactly as its own admission does, but a backfill
        # never takes their cores (it would suspend them)
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}, {"cores": [1], "background": True}]
        assert admits(config8(), FREE, claims, [head, ticket("t", 1)], "t") == [0]
        assert admits(config8(), FREE, claims, [head, ticket("t", 2)], "t") is None

    def test_no_backfill_while_a_timed_reservation_is_held(self):
        # review r1: the reservation may end before the claim does, and the head would then need core 1
        timed = {"held": True, "cores": [0]}
        config = {"cores": [3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        claims = [{"cores": [3, 2]}]
        assert admits(config, timed, claims, [ticket("head", 2, None), ticket("t", 1)], "t") is None
        assert admits(config, FREE, claims, [ticket("head", 2, None), ticket("t", 1)], "t") is None
        assert admits(config, FREE, [{"cores": [3, 2, 1]}], [ticket("head", 3, None),
                                                                           ticket("t", 1)], "t") == [0]

    def test_core_pools_count_exactly(self):
        # a head restricted to cores 0-3 never uses 7 and 6, so a backfill there cannot delay it
        claims = [{"cores": [3, 2]}, {"cores": [5, 4]}]
        head = ticket("head", 4, None, core_pool=[0, 1, 2, 3])
        assert admits(config8(), FREE, claims, [head, ticket("t", 2)], "t") == [6, 7]
        assert admits(config8(), FREE, claims, [head, ticket("t", 2, core_pool=[0, 1])], "t") is None

    def test_keep_free_counts_exactly(self):
        claims = [{"cores": [7, 6, 5, 4]}]
        # keep_free 2: two cores hand out now; releasing the claim leaves room for six, so 2 + 3 fit
        assert admits(config8(2), FREE, claims, [ticket("head", 3, None), ticket("t", 2)], "t") == [2, 3]
        assert admits(config8(2), FREE, claims, [ticket("head", 5, None), ticket("t", 2)], "t") is None

    def test_only_the_first_eligible_request_behind_the_head_starts(self):
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        tickets = [ticket("head", 4, None), ticket("big", 3), ticket("a", 1), ticket("b", 1)]
        assert admits(config8(), FREE, claims, tickets, "big") is None  # does not fit
        assert admits(config8(), FREE, claims, tickets, "a") == [1]
        assert admits(config8(), FREE, claims, tickets, "b") is None

    def test_more_live_claims_than_the_cap_refuses(self):
        claims = [{"cores": [7, 6, 5]}, {"cores": [4, 3, 2]}]
        tickets = [ticket("head", 2, None, core_pool=[7, 6, 5, 4, 3, 2]), ticket("t", 1)]
        assert admits(config8(), FREE, claims, tickets, "t") == [1]
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 1):
            assert admits(config8(), FREE, claims, tickets, "t") is None
        # every live claim counts toward the cap: backfills and background claims too
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 2):
            assert admits(config8(), FREE, claims, tickets, "t") == [1]
            for extra in ({"cores": [0], "backfill": True}, {"cores": [0], "background": True}):
                assert admits(config8(), FREE, claims + [extra], tickets, "t") is None

    def test_only_a_head_queued_under_the_current_config_is_backfilled_around(self):
        # review r2: the head admits with the config it read before queueing
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        head, small = ticket("head", 4, None), ticket("t", 2)
        assert slots.backfill_admits(config8(), FREE, claims, [{**head, "config_sha256": slots.config_digest(
            config8())}, small], "t") == [0, 1]
        assert slots.backfill_admits(config8(), FREE, claims, [{**head, "config_sha256": slots.config_digest(
            config8(1))}, small], "t") is None
        # review r1: a ticket from an older launcher (no background field, no config) is never jumped
        assert slots.backfill_admits(config8(), FREE, claims, [{"id": "head", "cores_wanted": 4}, small], "t") is None

    def test_a_backfill_never_takes_or_moves_the_head_onto_background_cores(self):
        # review r2: preference 0 to 4, ordinary C on 0, 1 and 4, background G on 3, a three-core head
        config = {"cores": [0, 1, 2, 3, 4], "keep_free": 0, "priority": "below_normal"}
        claims = [{"cores": [0, 1, 4]}, {"cores": [3], "background": True}]
        head = ticket("head", 3, None)
        assert admits(config, FREE, claims, [head, ticket("a", 1, core_pool=[3])], "a") is None  # G's core
        # after C ends the head takes 0 to 2 alone, but 0, 1 and 3 beside a backfill on 2: it would wait for G
        assert admits(config, FREE, claims, [head, ticket("b", 1, core_pool=[2])], "b") is None

    def test_a_backfill_never_moves_an_ordinary_head_onto_background_cores(self):
        # review r1: an ordinary head admitted onto a background claim's cores waits for it to suspend.
        # Without the backfill the head takes 3, 2 and 1 at once; with it, it would need core 0.
        config = {"cores": [3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        claims = [{"cores": [0], "background": True, "state": "running"}]
        assert admits(config, FREE, claims, [ticket("head", 3, None), ticket("t", 1)], "t") is None
        # after the ordinary claim ends, the head takes 5 to 1 alone but would need core 0 beside the
        # backfill; a four-core head fits on 5 to 2 either way
        config6 = {"cores": [5, 4, 3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        claims = [{"cores": [0], "background": True}, {"cores": [5, 4, 3, 2]}]
        assert admits(config6, FREE, claims, [ticket("head", 5, None), ticket("t", 1)], "t") is None
        assert admits(config6, FREE, claims, [ticket("head", 4, None), ticket("t", 1)], "t") == [1]


class BackfillAdmissionTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    @needs_three
    def test_run_records_the_backfill_and_the_head_it_jumped(self):
        own = "a" * 32
        head = {"id": "b" * 32, "cores_wanted": len(CPUS), "background": False,
                "config_sha256": slots.config_digest(slots.load_config())}
        tickets = [head, {"id": own, "cores_wanted": 1, "background": False, "max_seconds": 30.0}]
        holder = {"id": "c" * 32, "cores": CPUS[1:], "background": False}
        seen, announced = [], []
        with patch.object(slots, "_snapshot", side_effect=lambda: snapshot_of(tickets, [holder])), \
                patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                    slots.read_json(claim)) or 0):
            # the head wants every CPU: with the backfill still running it could never start, so no backfill
            with self.assertRaises(slots.NoRoom):
                slots.run("probe", "small", 1, ["unused"], claim_id=own, max_seconds=30.0)
            head["cores_wanted"] = len(CPUS) - 1
            self.assertEqual(slots.run("probe", "small", 1, ["unused"], claim_id=own, max_seconds=30.0,
                                       on_claim=announced.append), 0)
        record = seen[0]
        self.assertTrue(record["backfill"])
        self.assertEqual((record["head_id"], record["max_seconds"], record["cores"]), ("b" * 32, 30.0, [CPUS[0]]))
        self.assertTrue(announced[0]["backfill"])
        self.assertFalse(list((self.host / "TESTHOST.slots").glob("claim-*.json")))

    def test_an_invalid_limit_is_refused_before_queueing_or_launching(self):
        for bad in (0, -1, float("nan"), slots.BACKFILL_MAX_SECONDS * 2):
            with self.assertRaises(ValueError):
                slots.run("probe", "bad", 1, ["unused"], max_seconds=bad)
        self.assertFalse(list((self.host / "TESTHOST.slots").glob("queue-*.json")))
        log = self.tmp_path / "submit.log"
        out = subprocess.run([sys.executable, str(TOOLS / "host_slots_v1.py"), "submit", "--log", str(log),
                              "--max-seconds", "0", "--lane", "l", "--work-id", "w", "--cores", "1", "--",
                              sys.executable, "-c", "pass"], capture_output=True, text=True, timeout=60)
        self.assertEqual(out.returncode, slots.EXIT_USAGE, out.stderr)
        self.assertFalse(log.exists())

    def test_a_new_ticket_always_queues_after_every_published_ticket(self):
        # review r4: the name is chosen under the mutex at publication, never earlier
        ahead = f"queue-{time.time_ns() + 10**12:020d}-{'e' * 32}.json"
        gone = subprocess.Popen([sys.executable, "-c", "pass"])
        gone.wait()  # its ticket is reaped when read, so the new request can then enter
        slots.write_json(self.host / "TESTHOST.slots" / ahead, {"id": "e" * 32, "pid": gone.pid, "creation_time": 1,
                                                                "cores_wanted": 1})
        background = f"queue-z-{time.time_ns() + 2 * 10**12:020d}-{'d' * 32}.json"
        slots.write_json(self.host / "TESTHOST.slots" / background, {"id": "d" * 32, "pid": gone.pid,
                                                                     "creation_time": 1, "cores_wanted": 1})
        for queue_class in ("", "z-"):  # after every ticket, ordinary or background
            stamp = slots._ticket_path(queue_class, "f" * 32).name.removeprefix("queue-").removeprefix("z-")
            self.assertGreater(stamp, background.removeprefix("queue-z-"))
        seen = []
        real_path, real_write = slots._ticket_path, slots.write_json

        def named_under_the_mutex(*args):
            seen.append((self.host / "TESTHOST.slots" / ".mutex").is_dir())
            return real_path(*args)
        published = []
        with patch.object(slots, "_ticket_path", side_effect=named_under_the_mutex), \
                patch.object(slots, "write_json", side_effect=lambda path, value: (
                    published.append(Path(path).name), real_write(path, value))[1]), \
                patch.object(slots, "_run_claimed", return_value=0):
            slots.run("probe", "late", 1, ["unused"], claim_id="f" * 32, wait=True)
        self.assertEqual(seen, [True])
        ticket = [name for name in published if name.startswith("queue-")][0]
        self.assertGreater(ticket.removeprefix("queue-"), background.removeprefix("queue-z-"))

    def test_ordinary_claim_records_are_unchanged(self):
        seen = []
        with patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                slots.read_json(claim)) or 0):
            slots.run("probe", "plain", 1, ["unused"], claim_id="d" * 32)
        # Additive only: when it queued and how long (no backfill, shared or pool fields).
        self.assertEqual(set(seen[0]), {"schema", "id", "lane", "work_id", "pid", "creation_time", "background",
                                        "cores", "priority", "state", "acquired_at", "enqueued_at",
                                        "queued_seconds"})

    def test_run_records_the_bounded_terms_and_the_window(self):
        # review r1: through run(), not only the admission function
        pid, creation = slots.self_identity()
        head_id = "a" * 32
        config = slots.load_config()
        slots.write_json(self.host / f"TESTHOST.slots/queue-{1:020d}-{head_id}.json", {
            "schema": slots.SCHEMA, "id": head_id, "lane": "l", "work_id": "head", "pid": pid,
            "creation_time": creation, "background": False, "cores_wanted": 1, "max_seconds": 3600.0,
            "enqueued_at": slots.now_utc(), "config_sha256": slots.config_digest(config)})
        terms = {"delays_head": head_id, "delay_bound_seconds": 60.0, "delay_limit_seconds": 360.0,
                 "deadline_mono": 1060.0, "delay_window": {"head_id": head_id, "start_mono": 1000.0,
                                                           "end_mono": 1060.0}}
        seen, given = [], []

        def admission(*args):
            given.append(args)
            return [CPUS[-1]], terms
        with patch.object(slots, "backfill_admission", side_effect=admission), \
                patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                    slots.read_json(claim)) or 0):
            slots.run("probe", "bf", 1, ["unused"], claim_id="b" * 32, wait=True, max_seconds=60.0,
                      on_overdue="demote")   # a bounded delay needs an enforced limit
        claim = seen[0]
        self.assertEqual((claim["head_id"], claim["delays_head"], claim["delay_bound_seconds"],
                          claim["delay_limit_seconds"], claim["deadline_mono"]), (head_id, head_id, 60.0, 360.0, 1060.0))
        self.assertNotIn("delay_window", claim)
        self.assertEqual(slots.read_json(self.host / f"TESTHOST.slots/delay-{head_id}.json"), terms["delay_window"])
        self.assertIsNone(given[0][6])                       # no window was persisted before this admission
        own = [t for t in given[0][3] if t["id"] == "b" * 32][0]
        self.assertEqual(own["backfill_policy"], slots.BACKFILL_POLICY)

    def test_windows_of_heads_that_left_are_pruned(self):
        d = self.host / "TESTHOST.slots"
        slots.write_json(d / f"delay-{'c' * 32}.json", {"head_id": "c" * 32})
        slots.write_json(d / f"delay-{'d' * 32}.json", {"head_id": "d" * 32})
        (d / f"queue-{1:020d}-{'d' * 32}.json").write_text("{ unreadable")   # review r2: still present
        snap = slots._snapshot()
        self.assertEqual(snap["unreadable"], {f"queue-{1:020d}-{'d' * 32}.json"})
        slots._prune_delay_windows(snap)
        self.assertFalse((d / f"delay-{'c' * 32}.json").exists())
        self.assertTrue((d / f"delay-{'d' * 32}.json").exists())

    def test_a_failed_folder_scan_admits_nothing(self):
        # review r4: Path.glob returns nothing on a listing error; the scan must fail instead
        with patch.object(slots.os, "scandir", side_effect=PermissionError("denied")):
            self.assertIsNone(slots._snapshot())
            with self.assertRaises(slots.NoRoom):
                slots.run("probe", "head", 1, ["unused"], claim_id="b" * 32, wait=True, wait_timeout=0.3)

    def test_no_request_starts_behind_an_unreadable_queue_file(self):
        # review r4: an unreadable true head must not let the next request start as head
        (self.host / f"TESTHOST.slots/queue-{1:020d}-{'9' * 32}.json").write_text("{ torn")
        with patch.object(slots, "_run_claimed", return_value=0) as ran:
            with self.assertRaises(slots.NoRoom):
                slots.run("probe", "next", 1, ["unused"], claim_id="b" * 32, wait=True, wait_timeout=0.3)
        ran.assert_not_called()

    def test_nothing_backfills_while_a_claim_file_is_unreadable(self):
        # review r4: an unreadable delaying backfill's claim would escape the overdue guard
        (self.host / f"TESTHOST.slots/claim-{'8' * 32}.json").write_text("{ torn")
        self.write_head("a" * 32)
        with patch.object(slots, "backfill_admission") as admission, \
                patch.object(slots, "available", return_value=[]):
            with self.assertRaises(slots.NoRoom):
                slots.run("probe", "bf", 1, ["unused"], claim_id="b" * 32, wait=True, wait_timeout=0.3,
                          max_seconds=60.0)
        admission.assert_not_called()

    def test_an_unreadable_window_refuses_every_delaying_backfill(self):
        # review r2: a failed read must not start a fresh window
        d = self.host / "TESTHOST.slots"
        self.assertIsNone(slots._snapshot_window(slots._snapshot(), "e" * 32))
        (d / f"delay-{'e' * 32}.json").write_text("{ torn")
        window = slots._snapshot_window(slots._snapshot(), "e" * 32)
        self.assertEqual(window, {"unreadable": True})
        head = {**ticket("e" * 32, 4, 3600.0), "config_sha256": slots.config_digest(config8())}
        self.assertIsNone(slots.backfill_admission(config8(), FREE, BoundedDelayBackfillTests.CLAIMS,
                                                   [head, bounded("t", 2, 60.0)], "t", 1000.0, window))

    def test_a_window_whose_metadata_cannot_be_read_refuses(self):
        # review r3: Path.exists() is False on a permission error; only a confirmed absence is "no window"
        slots.write_json(self.host / f"TESTHOST.slots/delay-{'e' * 32}.json", {"head_id": "e" * 32})
        real_stat, real_read = slots.os.stat, slots.read_json

        def denied(path, *a, **k):
            if str(path).endswith(f"delay-{'e' * 32}.json"):
                raise PermissionError("denied")
            return real_stat(path, *a, **k)
        with patch.object(slots.os, "stat", side_effect=denied), \
                patch.object(slots, "read_json", side_effect=lambda path: None if str(path).endswith(
                    f"delay-{'e' * 32}.json") else real_read(path)):
            self.assertEqual(slots._snapshot_window(slots._snapshot(), "e" * 32), {"unreadable": True})

    def test_a_read_that_fails_once_never_drops_a_record_from_the_decision(self):
        # review r5: every file is read once per poll, so a transient failure is seen as unreadable, never as
        # an absent head ticket or an absent claim
        self.write_head("a" * 32, stamp=1)
        head_name = f"queue-{1:020d}-{'a' * 32}.json"
        real_read, failed = slots.read_json, []

        def once(path):
            if Path(path).name == head_name and not failed:
                failed.append(path)
                return None
            return real_read(path)
        with patch.object(slots, "read_json", side_effect=once):
            snap = slots._snapshot()
        self.assertIn(head_name, snap["unreadable"])
        self.assertEqual([t["id"] for t in snap["tickets"]], [])
        self.assertEqual(len(failed), 1)

    def write_head(self, head_id, stamp=2):
        pid, creation = slots.self_identity()
        slots.write_json(self.host / f"TESTHOST.slots/queue-{stamp:020d}-{head_id}.json", {
            "schema": slots.SCHEMA, "id": head_id, "lane": "l", "work_id": "head", "pid": pid,
            "creation_time": creation, "background": False, "cores_wanted": 1, "max_seconds": 3600.0,
            "enqueued_at": slots.now_utc(), "config_sha256": slots.config_digest(slots.load_config())})

    def test_nothing_backfills_while_a_queue_file_is_unreadable(self):
        # review r3: an unreadable head ticket would hand admission to the next ticket's fresh budget
        (self.host / f"TESTHOST.slots/queue-{1:020d}-{'9' * 32}.json").write_text("{ torn")
        self.write_head("a" * 32)
        with patch.object(slots, "backfill_admission") as admission, \
                patch.object(slots, "available", return_value=[]):
            with self.assertRaises(slots.NoRoom):
                slots.run("probe", "bf", 1, ["unused"], claim_id="b" * 32, wait=True, wait_timeout=0.3,
                          max_seconds=60.0)
        admission.assert_not_called()

    def test_even_an_unreadable_later_ticket_or_unrelated_delay_blocks_backfill(self):
        self.write_head("a" * 32)
        for name in (f"queue-z-{3:020d}-{'c' * 32}.json", f"delay-{'d' * 32}.json"):
            with self.subTest(name=name), patch.object(slots, "backfill_admission") as admission:
                path = slots.slots_dir() / name
                path.write_text("{ torn")
                with self.assertRaises(slots.NoRoom):
                    slots.run("probe", "bf", 1, ["unused"], max_seconds=60.0)
                admission.assert_not_called()
                path.unlink()

    def test_every_new_backfill_records_a_monotonic_deadline(self):
        # review r3: zero-delay backfills too, so status can flag them overdue after a wall-clock change
        self.write_head("a" * 32)
        seen = []
        before = slots.time.monotonic()
        with patch.object(slots, "backfill_admission", return_value=([CPUS[-1]], None)), \
                patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                    slots.read_json(claim)) or 0):
            slots.run("probe", "bf", 1, ["unused"], claim_id="b" * 32, wait=True, max_seconds=60.0)
        self.assertNotIn("delays_head", seen[0])
        self.assertGreaterEqual(seen[0]["deadline_mono"], before + 60.0)
        self.assertLessEqual(seen[0]["deadline_mono"], slots.time.monotonic() + 60.0)

    def test_status_uses_the_monotonic_deadline(self):
        # review r2: a wall-clock rollback must not hide an overdue backfill
        pid, creation = slots.self_identity()
        base = {"schema": slots.SCHEMA, "pid": pid, "creation_time": creation, "lane": "l", "work_id": "w",
                "background": False, "priority": "below_normal", "state": "running", "acquired_at": slots.now_utc(),
                "backfill": True, "max_seconds": 60.0, "head_id": "f" * 32,
                "deadline_at": "9999-01-01T00:00:00.000+00:00"}
        slots.write_json(self.host / f"TESTHOST.slots/claim-{'5' * 32}.json", {
            **base, "id": "5" * 32, "cores": [CPUS[-1]], "deadline_mono": slots.time.monotonic() - 1.0})
        rows = {b["id"]: b["overdue"] for b in slots.status()["backfill"]}
        self.assertEqual(rows, {"5" * 32: True})

    def test_status_shows_each_backfills_delay_bound(self):
        pid, creation = slots.self_identity()
        base = {"schema": slots.SCHEMA, "pid": pid, "creation_time": creation, "lane": "l", "work_id": "w",
                "background": False, "priority": "below_normal", "state": "running", "acquired_at": slots.now_utc(),
                "backfill": True, "max_seconds": 300.0, "head_id": "f" * 32,
                "deadline_at": "9999-01-01T00:00:00.000+00:00"}
        slots.write_json(self.host / f"TESTHOST.slots/claim-{'3' * 32}.json", {**base, "id": "3" * 32,
                         "cores": [CPUS[-1]], "delays_head": "f" * 32, "delay_bound_seconds": 300.0,
                         "delay_limit_seconds": 360.0})
        slots.write_json(self.host / f"TESTHOST.slots/claim-{'4' * 32}.json", {**base, "id": "4" * 32,
                         "cores": [CPUS[0]]})
        rows = {b["id"]: (b["delay_bound_seconds"], b["delay_limit_seconds"]) for b in slots.status()["backfill"]}
        self.assertEqual(rows, {"3" * 32: (300.0, 360.0), "4" * 32: (0.0, None)})

    def test_status_flags_an_overdue_backfill_and_keeps_it(self):
        pid, creation = slots.self_identity()
        base = {"schema": slots.SCHEMA, "pid": pid, "creation_time": creation, "lane": "l", "work_id": "w",
                "background": False, "priority": "below_normal", "state": "running", "acquired_at": slots.now_utc()}
        slots.write_json(self.host / f"TESTHOST.slots/claim-{'e' * 32}.json", {
            **base, "id": "e" * 32, "cores": [CPUS[-1]], "backfill": True, "max_seconds": 1.0,
            "head_id": "f" * 32, "deadline_at": "2026-01-01T00:00:00.000+00:00"})
        slots.write_json(self.host / f"TESTHOST.slots/claim-{'1' * 32}.json", {
            **base, "id": "1" * 32, "cores": [CPUS[0]]})  # a record from before backfill: not a backfill
        slots.write_json(self.host / f"TESTHOST.slots/claim-{'2' * 32}.json", {
            **base, "id": "2" * 32, "cores": [CPUS[0]], "backfill": True, "max_seconds": 600.0,
            "head_id": "f" * 32, "deadline_at": "9999-01-01T00:00:00.000+00:00"})
        status = slots.status()
        self.assertEqual(sorted((b["id"], b["overdue"], b["head_id"]) for b in status["backfill"]),
                         [("2" * 32, False, "f" * 32), ("e" * 32, True, "f" * 32)])
        self.assertEqual(len(status["claims"]), 3)  # flagged, never removed or stopped


def bounded(name, wanted, max_seconds=60.0, **extra):
    """A request from a launcher that applies the bounded-delay rule."""
    return ticket(name, wanted, max_seconds, backfill_policy=slots.BACKFILL_POLICY, **extra)


class BoundedDelayBackfillTests(unittest.TestCase):
    """A backfill that could delay the head starts only when every delaying backfill for that head fits in one
    persisted window, on the monotonic clock, of at most min(15 minutes, 10% of the head's declared limit)."""
    # Releasing either claim alone lets a 4-core head start without the backfill (5 free) but not with it.
    CLAIMS = [{"cores": [7, 6, 5]}, {"cores": [4, 3, 2]}]

    def admit(self, claims, head, small, now=1000.0, window=None, tickets=None):
        tickets = tickets or [head, small]
        tickets = [{**tickets[0], "config_sha256": slots.config_digest(config8())}, *tickets[1:]]
        return slots.backfill_admission(config8(), FREE, claims, tickets, small["id"], now, window)

    def test_a_delay_within_the_bound_is_admitted_with_its_terms(self):
        head = ticket("head", 4, 3600.0)                   # limit min(900, 360) = 360 s
        cores, terms = self.admit(self.CLAIMS, head, bounded("t", 2, 300.0))
        self.assertEqual(cores, [0, 1])
        self.assertEqual(terms, {"delays_head": "head", "delay_bound_seconds": 300.0, "delay_limit_seconds": 360.0,
                                 "deadline_mono": 1300.0,
                                 "delay_window": {"head_id": "head", "start_mono": 1000.0, "end_mono": 1300.0}})
        self.assertIsNone(self.admit(self.CLAIMS, head, bounded("t", 2, 361.0)))
        long_head = ticket("head", 4, 36000.0)             # limit min(900, 3600) = 900 s
        self.assertEqual(self.admit(self.CLAIMS, long_head, bounded("t", 2, 900.0))[1]["delay_limit_seconds"], 900.0)
        self.assertIsNone(self.admit(self.CLAIMS, long_head, bounded("t", 2, 901.0)))

    def test_the_window_persists_after_its_backfills_end(self):
        # review r1: windows rebuilt from live claims slid forward as backfills ended (the head waited 661 s
        # under a 360 s limit). A 2-core backfill here delays the head.
        head = ticket("head", 4, 3600.0)
        window = self.admit(self.CLAIMS, head, bounded("a", 2, 300.0), now=0.0)[1]["delay_window"]
        self.assertEqual((window["start_mono"], window["end_mono"]), (0.0, 300.0))
        # a has ended; the persisted window still starts at 0
        self.assertIsNone(self.admit(self.CLAIMS, head, bounded("b", 2, 60.0), now=301.0, window=window))
        terms = self.admit(self.CLAIMS, head, bounded("b", 2, 59.0), now=301.0, window=window)[1]
        self.assertEqual((terms["delay_bound_seconds"], terms["delay_window"]["start_mono"]), (360.0, 0.0))

    def test_a_window_from_before_a_restart_or_another_head_refuses(self):
        head = ticket("head", 4, 36000.0)
        for window in ({"head_id": "head", "start_mono": 5000.0, "end_mono": 5100.0},   # monotonic clock reset
                       {"head_id": "other", "start_mono": 900.0, "end_mono": 950.0},
                       {"head_id": "head", "start_mono": "x", "end_mono": 950.0},
                       {"head_id": "head", "start_mono": 990.0, "end_mono": 980.0}):
            with self.subTest(window=window):
                self.assertIsNone(self.admit(self.CLAIMS, head, bounded("t", 2, 60.0), window=window))
        # the same request with no persisted window starts under fresh terms
        self.assertIsNotNone(self.admit(self.CLAIMS, head, bounded("t", 2, 60.0))[1])

    def test_a_head_without_a_declared_limit_gets_no_delaying_backfill(self):
        self.assertIsNone(self.admit(self.CLAIMS, ticket("head", 4, None), bounded("t", 2, 60.0)))

    def test_a_backfill_that_cannot_delay_carries_no_terms(self):
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        self.assertEqual(self.admit(claims, ticket("head", 4, 3600.0), bounded("t", 2, 60.0)), ([0, 1], None))

    def test_running_claims_can_demote_and_still_use_budget_outside_the_heads_pool(self):
        # Each holder releases an in-pool core to the head on demotion, but keeps an outside
        # core. Only when all demote together does core 0 make the difference.
        for config, pool, held in ((CONFIG4, [1, 2], [[2, 3]]),
                                   ({**CONFIG4, "cores": [0, 1, 2, 3, 5, 6]}, [1, 2, 5], [[2, 3], [5, 6]])):
            head = ticket("head", len(pool), 3600.0, core_pool=pool)
            claims = [{"cores": cores, "on_overdue": "demote"} for cores in held]
            flag = ticket("t", 1, on_overdue="flag", backfill_policy=0)
            with self.subTest(held=held, action="flag"):
                self.assertIsNone(admits(config, FREE, claims, [head, flag], "t"))
                self.assertEqual(admits({**config, "keep_free": 0}, FREE, claims, [head, flag], "t"), [0])
            with self.subTest(held=held, action="demote"):
                small = bounded("t", 1, on_overdue="demote")
                self.assertIsNone(admits(config, FREE, claims, [head, small], "t"))
            with self.subTest(held=held, action="kill"):
                small = bounded("t", 1, on_overdue="kill")
                cores, terms = slots._backfill_cores(config, FREE, claims, head, small, now=1000.0)
                self.assertEqual(cores, [0])
                self.assertIsNotNone(terms)
                self.assertEqual(terms["delays_head"], "head")

    def test_a_draining_shared_claim_can_demote_and_keep_its_outside_core(self):
        head = ticket("head", 2, 3600.0, core_pool=[1, 2])
        holder = {"cores": [2, 3], "guaranteed": [2, 3], "shared": True, "draining": True,
                  "on_overdue": "demote"}
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0)
        demoted = {"cores": [2, 3], "background": True}
        self.assertIsNotNone(slots._head_start(CONFIG4, FREE, [demoted], head))
        self.assertIsNone(slots._head_start(CONFIG4, FREE, [demoted, {"cores": [0]}], head))
        self.assertIsNone(admits(CONFIG4, FREE, [holder], [head, flag], "t"))
        background = {"cores": [2, 3], "background": True, "draining": True, "on_overdue": "demote"}
        self.assertIsNone(admits(CONFIG4, FREE, [background], [head, flag], "t"))
        self.assertEqual(admits({**CONFIG4, "keep_free": 0}, FREE, [holder], [head, flag], "t"), [0])
        for action in ("flag", "kill"):
            self.assertEqual(admits(CONFIG4, FREE, [dict(holder, on_overdue=action)], [head, flag], "t"), [0])
        # A backfill with an enforced deadline needs the existing bounded-delay terms.
        kill = bounded("t", 1, on_overdue="kill")
        cores, terms = slots._backfill_cores(CONFIG4, FREE, [holder], head, kill, now=1000.0)
        self.assertEqual(cores, [0])
        self.assertEqual(terms["delays_head"], "head")

    def test_a_drain_can_narrow_to_an_outside_guarantee_and_still_consume_the_reserve(self):
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        kill = bounded("t", 1, on_overdue="kill")
        demoted = {"cores": [2], "background": True}
        # A failed narrowing left an extra core in the drain. Returning it can free
        # an in-pool core or just enough budget, even though the drain keeps 2.
        for config, pool, held in ((CONFIG4, [1, 3], [1, 2]),
                                   ({**CONFIG4, "cores": [0, 1, 2, 3, 5], "keep_free": 2}, [1, 5], [2, 3])):
            with self.subTest(pool=pool):
                head = ticket("head", 2, 3600.0, core_pool=pool)
                holder = {"cores": held, "guaranteed": [2], "shared": True, "draining": True,
                          "on_overdue": "demote"}
                self.assertEqual(slots._head_start(config, FREE, [demoted], head), (set(pool), set()))
                self.assertIsNone(slots._head_start(config, FREE, [demoted, {"cores": [0]}], head))
                self.assertIsNone(admits(config, FREE, [holder], [head, flag], "t"))
                cores, terms = slots._backfill_cores(config, FREE, [holder], head, kill, now=1000.0)
                self.assertEqual((cores, terms["delays_head"]), ([0], "head"))

    def test_a_new_background_drain_can_delay_the_head_even_when_backfill_is_outside_its_pool(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 6, 5]}
        head = ticket("head", 4, 3600.0, core_pool=[1, 2, 3, 5, 6])
        owner = {"cores": [1], "background": True, "draining": False}
        holder = {"cores": [2, 3, 6]}
        flag = ticket("t", 1, core_pool=[0], on_overdue="flag", backfill_policy=0)
        kill = bounded("t", 1, core_pool=[0], on_overdue="kill")
        # After the holder exits, the head can reclaim 1 unless the owner has
        # started draining. Then keeping one core free makes 0 matter too.
        drain = dict(owner, draining=True)
        backfill = {"cores": [0], "backfill": True}
        self.assertEqual(slots._head_start(config, FREE, [owner, backfill], head), ({1, 2, 3, 6}, {1}))
        self.assertEqual(slots._head_start(config, FREE, [drain], head), ({2, 3, 5, 6}, set()))
        self.assertIsNone(slots._head_start(config, FREE, [drain, backfill], head))
        terms = {"delays_head": "head", "delay_bound_seconds": 60.0, "delay_limit_seconds": 360.0,
                 "deadline_mono": 1060.0,
                 "delay_window": {"head_id": "head", "start_mono": 1000.0, "end_mono": 1060.0}}
        for peer in (owner, drain):
            claims = [peer, holder]
            with self.subTest(draining=peer["draining"], action="flag"):
                self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, flag, now=1000.0))
            with self.subTest(draining=peer["draining"], action="kill"):
                self.assertEqual(slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0), ([0], terms))
                window = {"head_id": "head", "start_mono": 699.0, "end_mono": 759.0}
                self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, kill, 1000.0, window))

    def test_backfill_needs_no_delay_after_normal_exit_or_with_an_irrelevant_background_core(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 6, 5]}
        head = ticket("head", 4, None, core_pool=[1, 2, 3, 5, 6])
        flag = ticket("t", 1, core_pool=[0], on_overdue="flag", backfill_policy=0)
        holder = {"cores": [2, 3, 6]}
        # The background command on 1 finished without leaving helpers.
        self.assertEqual(slots._backfill_cores(config, FREE, [holder], head, flag), ([0], None))
        # A job on an extra core outside the pool cannot cost the head room
        # here, whether that core is ordinary or reserved for CI.
        for floor in (0, 1):
            larger = dict(config, cores=[*config["cores"], 4], ci_floor=floor)
            for draining in (False, True):
                with self.subTest(floor=floor, draining=draining):
                    owner = {"cores": [4], "background": True, "draining": draining}
                    self.assertEqual(slots._backfill_cores(larger, FREE, [holder, owner], head, flag), ([0], None))

    def test_two_background_jobs_can_block_the_head_only_when_both_drain(self):
        config = {**CONFIG4, "cores": [0, 1, 4, 2, 3, 6, 5]}
        head = ticket("head", 4, 3600.0, core_pool=[1, 2, 3, 4, 5, 6])
        flag = ticket("t", 1, core_pool=[0], on_overdue="flag", backfill_policy=0)
        holder = {"cores": [2, 3, 6]}
        owners = [{"cores": [core], "background": True, "draining": False} for core in (1, 4)]
        for owner in owners:
            self.assertEqual(slots._backfill_cores(config, FREE, [holder, owner], head, flag), ([0], None))
        # Either owner can yield the fourth core. Both must drain to block the head.
        drains = [dict(owner, draining=True) for owner in owners]
        self.assertEqual(slots._head_start(config, FREE, drains, head), ({2, 3, 5, 6}, set()))
        self.assertIsNone(slots._head_start(config, FREE, [*drains, {"cores": [0]}], head))
        claims = [holder, *owners]
        self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, flag))
        kill = bounded("t", 1, on_overdue="kill", core_pool=[0])
        terms = {"delays_head": "head", "delay_bound_seconds": 60.0, "delay_limit_seconds": 360.0,
                 "deadline_mono": 1060.0,
                 "delay_window": {"head_id": "head", "start_mono": 1000.0, "end_mono": 1060.0}}
        self.assertEqual(slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0), ([0], terms))
        # The first backfill's start still counts after it exits.
        window = {"head_id": "head", "start_mono": 700.0, "end_mono": 760.0}
        extended = dict(terms, delay_bound_seconds=360.0, delay_window=dict(window, end_mono=1060.0))
        self.assertEqual(slots._backfill_cores(config, FREE, claims, head, kill, 1000.0, window), ([0], extended))
        earlier = {"head_id": "head", "start_mono": 699.0, "end_mono": 759.0}
        self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, kill, 1000.0, earlier))
        # Two choices for the holder and three per background owner exceed 16 outcomes.
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 4):
            self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0))

    def test_a_kill_deadline_cannot_justify_an_extra_handoff_after_two_ordinary_demotions(self):
        head = ticket("head", 2, 3600.0)
        kill = bounded("t", 1, on_overdue="kill")
        claims = [{"cores": cores, "on_overdue": "demote"} for cores in ([1], [2, 3])]
        later = [dict(owner, background=True, draining=False, overdue_action="demote") for owner in claims]
        for reserve in (0, 1):
            config = {**CONFIG4, "cores": list(range(4 + reserve)), "keep_free": reserve}
            with self.subTest(reserve=reserve):
                self.assertEqual(slots._head_start(config, FREE, later, head), ({0, 1}, {1}))
                self.assertEqual(slots._head_start(config, FREE, [*later, {"cores": [0]}], head), ({1, 2}, {1, 2}))
                self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0))

    def test_interrupted_background_kill_can_start_the_only_exclusive_drain(self):
        head = ticket("head", 3, 3600.0, core_pool=[0, 1, 2, 3])
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        kill = bounded("t", 1, on_overdue="kill", core_pool=[0])
        owner = {"id": "owner", "cores": [1], "background": True, "state": "running",
                 "draining": False, "on_overdue": "kill"}
        holder = {"id": "holder", "cores": [2, 3]}
        for reserve in (0, 1):
            config = {**CONFIG4, "cores": list(range(4 + reserve)), "keep_free": reserve}
            with self.subTest(reserve=reserve):
                # Before cleanup, either placement needs the same handoff on 1.
                self.assertEqual(slots._head_start(config, FREE, [owner], head), ({0, 1, 2}, {1}))
                self.assertEqual(slots._head_start(config, FREE, [owner, {"cores": [0]}], head), ({1, 2, 3}, {1}))
                # Interrupted cleanup can publish a drain while the leader is still alive.
                survivor = dict(owner, draining=True, overdue_action="kill", kill_failed=True)
                self.assertEqual(slots._head_start(config, FREE, [survivor], head), ({0, 2, 3}, set()))
                self.assertIsNone(slots._head_start(config, FREE, [survivor, {"cores": [0]}], head))
                self.assertIsNone(admits(config, FREE, [owner, holder], [head, flag], "t"))
                cores, terms = slots._backfill_cores(config, FREE, [owner, holder], head, kill, now=1000.0)
                self.assertEqual((cores, terms["delays_head"], terms["deadline_mono"]), ([0], "head", 1060.0))
                yielded = dict(owner, on_overdue="demote", overdue_action="demote")
                self.assertEqual(admits(config, FREE, [yielded, holder], [head, flag], "t"), [0])
                with patch.object(slots, "BACKFILL_MAX_RUNNING", 2):
                    self.assertIsNone(admits(config, FREE, [owner, holder], [head, kill], "t"))
                    self.assertEqual(admits(config, FREE, [yielded, holder], [head, flag], "t"), [0])

    def test_background_can_start_draining_before_another_drain_demotes(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4, 5]}
        head = ticket("head", 3, 3600.0, core_pool=[1, 2, 3, 4])
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        kill = bounded("t", 1, on_overdue="kill", core_pool=[0])
        drain = {"cores": [2, 3, 5], "background": True, "draining": True, "on_overdue": "demote"}
        owner = {"cores": [1], "background": True, "draining": False, "state": "running"}
        later = [dict(drain, draining=False, overdue_action="demote"), dict(owner, draining=True)]
        self.assertEqual(slots._head_start(config, FREE, later, head), ({2, 3, 4}, {2, 3}))
        self.assertEqual(slots.available(config, FREE, later + [{"cores": [0]}], background=False,
                                         core_pool=head["core_pool"]), [2, 3])
        for other in (owner, dict(owner, state="suspended"), dict(owner, overdue=True, overdue_action="flag"),
                      dict(owner, overdue=True, overdue_action="kill", kill_failed=True)):
            claims = [drain, other]
            with self.subTest(other=other, action="flag"):
                self.assertIsNone(admits(config, FREE, claims, [head, flag], "t"))
            with self.subTest(other=other, action="kill"):
                cores, terms = slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0)
                self.assertIsNotNone(terms)
                self.assertEqual((cores, terms["delays_head"], terms["deadline_mono"]), ([0], "head", 1060.0))
            with self.subTest(other=other, action="demote"):
                self.assertIsNone(admits(config, FREE, claims, [head, dict(kill, on_overdue="demote")], "t"))
        # A demoted owner keeps yielding after command exit, even when already suspended.
        for state in ("running", "suspended"):
            yielded = dict(owner, state=state, overdue=True, overdue_action="demote")
            self.assertEqual(admits(config, FREE, [drain, yielded], [head, flag], "t"), [0])
        self.assertEqual(admits({**config, "keep_free": 0}, FREE, [drain, owner], [head, flag], "t"), [0])
        # The active owner and the existing drain each have three possible outcomes.
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 3):
            self.assertIsNone(admits(config, FREE, [drain, owner], [head, kill], "t"))
            self.assertEqual(admits(config, FREE, [drain, yielded], [head, flag], "t"), [0])

    def test_a_borrower_can_exit_while_two_background_owners_drain(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4, 5]}
        head = ticket("head", 3, 3600.0, core_pool=[1, 2, 3, 4])
        flag = ticket("t", 1, on_overdue="flag", core_pool=[0])
        kill = bounded("t", 1, on_overdue="kill", core_pool=[0])
        owner = {"cores": [1], "background": True, "state": "suspended"}
        peer = {"cores": [2, 3, 5], "background": True, "state": "suspended",
                "draining": True, "on_overdue": "demote"}
        # The borrower can also be holding 2 and 3 before either owner
        # starts draining. Both leaders can then exit before the next poll.
        for borrowed, draining in (([1], True), ([1, 5], True), ([2, 3], False)):
            with self.subTest(borrowed=borrowed, draining=draining):
                claims = [owner, dict(peer, draining=draining), {"cores": borrowed, "state": "running"}]
                self.assertIsNone(admits(config, FREE, claims, [head, flag], "t"))
                chosen, terms = slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0)
                self.assertEqual((chosen, terms["delays_head"]), ([0], "head"))
                self.assertEqual(admits({**config, "keep_free": 0}, FREE, claims, [head, flag], "t"), [0])

    def test_an_earlier_shared_backfill_can_begin_draining_before_it_demotes(self):
        head = ticket("head", 3, 3600.0)
        small = bounded("t", 1, on_overdue="kill", core_pool=[3])
        owner = {"cores": [1], "background": True, "state": "running"}
        window = {"head_id": "head", "start_mono": 990.0, "end_mono": 1050.0}
        for reserve in (0, 1):
            config = {**CONFIG4, "cores": list(range(5 + reserve)), "keep_free": reserve}
            for draining in (False, True):
                with self.subTest(reserve=reserve, draining=draining):
                    prior = {"cores": [0, 2, 4], "shared": True, "guaranteed": [0, 2, 4], "draining": draining,
                             "backfill": True, "on_overdue": "demote", "delays_head": "other", "deadline_mono": 1050.0}
                    claims = [owner, prior]
                    # Once 1 is exclusive, taking 3 adds a handoff on 4. Only a
                    # still-bounded backfill for this head can owe that handoff.
                    self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, small, 1000.0, window))
                    prior["delays_head"] = "head"
                    cores, terms = slots._backfill_cores(config, FREE, claims, head, small, 1000.0, window)
                    self.assertEqual((cores, terms["delay_bound_seconds"]), ([3], 70.0))
                    # If the prior claim exits, its window cannot excuse a
                    # different suspended owner still owing the handoff on 4.
                    older = {"cores": [4], "background": True, "state": "suspended", "overdue_action": "demote"}
                    self.assertIsNone(slots._backfill_cores(config, FREE, claims + [older], head, small,
                                                            1000.0, window))
                    prior["deadline_mono"] = 999.0
                    self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, small, 1000.0, window))

    def test_a_new_drain_can_force_an_extra_handoff_without_a_reserve(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4], "keep_free": 0}
        head = ticket("head", 3, 3600.0)
        owner = {"cores": [1], "background": True, "draining": False}
        drain = {"cores": [0, 2, 4], "background": True, "draining": True, "on_overdue": "demote"}
        later = [dict(owner, draining=True), dict(drain, draining=False, overdue_action="demote")]
        self.assertEqual(slots._head_start(config, FREE, later, head), ({0, 2, 3}, {0, 2}))
        self.assertEqual(slots._head_start(config, FREE, later + [{"cores": [3]}], head), ({0, 2, 4}, {0, 2, 4}))
        for action in ("flag", "kill", "demote"):
            small = ticket("t", 1, on_overdue=action, core_pool=[3],
                           backfill_policy=0 if action == "flag" else slots.BACKFILL_POLICY)
            with self.subTest(action=action):
                self.assertIsNone(admits(config, FREE, [owner, drain], [head, small], "t"))
                # If the drain exits altogether it leaves no handoff on 4.
                self.assertEqual(admits(config, FREE, [owner, dict(drain, on_overdue="kill")], [head, small], "t"),
                                 [3])

    def test_an_exclusive_drain_can_narrow_while_another_drain_demotes(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4, 5]}
        head = ticket("head", 3, 3600.0, core_pool=[2, 3, 4])
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        kill = bounded("t", 1, on_overdue="kill", core_pool=[0])
        drain = {"cores": [1, 2], "guaranteed": [1], "shared": True, "draining": True, "on_overdue": "flag"}
        # A retry gives back 2, keeping 1 exclusive. The second drain may already
        # have borrowed 2, in which case the head must also wait for it on 2.
        for cores in ([3, 5], [2, 3, 5]):
            peer = {"cores": cores, "background": True, "draining": True, "on_overdue": "demote"}
            claims = [drain, peer]
            later = [dict(drain, cores=[1]), dict(peer, draining=False)]
            with self.subTest(cores=cores, action="flag"):
                self.assertEqual(slots._head_start(config, FREE, later, head), ({2, 3, 4}, set(cores) & {2, 3}))
                self.assertEqual(slots.available(config, FREE, later + [{"cores": [0]}], background=False,
                                                 core_pool=head["core_pool"]), [2, 3])
                self.assertIsNone(admits(config, FREE, claims, [head, flag], "t"))
            with self.subTest(cores=cores, action="kill"):
                chosen, terms = slots._backfill_cores(config, FREE, claims, head, kill, now=1000.0)
                self.assertEqual(chosen, [0])
                self.assertIsNotNone(terms)
                self.assertEqual(terms["delay_window"], {"head_id": "head", "start_mono": 1000.0, "end_mono": 1060.0})
            with self.subTest(cores=cores, action="demote"):
                # A demoting backfill would keep 0 after its limit, still costing budget.
                self.assertIsNone(admits(config, FREE, claims, [head, dict(kill, on_overdue="demote")], "t"))
            with self.subTest(cores=cores, reserve=0):
                self.assertEqual(admits({**config, "keep_free": 0}, FREE, claims, [head, flag], "t"), [0])
            # Three outcomes per claim require nine combinations, one over this cap.
            with self.subTest(cores=cores, cap=8), patch.object(slots, "BACKFILL_MAX_RUNNING", 3):
                self.assertIsNone(admits(config, FREE, claims, [head, kill], "t"))

    def test_a_drain_can_narrow_before_its_own_demotion_without_a_reserve(self):
        config = {**CONFIG4, "cores": [0, 1, 2], "keep_free": 0}
        head = ticket("head", 2, 3600.0)
        claims = [{"cores": [1, 2], "guaranteed": [1], "shared": True, "draining": True, "on_overdue": "demote"}]
        # The head can take 0 and 2 after narrowing. Only after demotion or exit can it also use 1.
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0)
        with self.subTest(action="flag"):
            self.assertIsNone(admits(config, FREE, claims, [head, flag], "t"))
        for action in ("kill", "demote"):
            with self.subTest(action=action):
                small = bounded("t", 1, on_overdue=action)
                chosen, terms = slots._backfill_cores(config, FREE, claims, head, small, now=1000.0)
                self.assertIsNotNone(terms)
                self.assertEqual((chosen, terms["delays_head"], terms["deadline_mono"]), ([0], "head", 1060.0))

    def test_a_narrowed_drain_can_move_the_head_onto_another_owner_without_a_reserve(self):
        config = {**CONFIG4, "keep_free": 0}
        head = ticket("head", 2, 3600.0)
        drain = {"cores": [1, 2], "guaranteed": [1], "shared": True, "draining": True, "on_overdue": "flag"}
        peer = {"cores": [3], "background": True, "draining": True, "on_overdue": "demote"}
        later = [dict(drain, cores=[1]), dict(peer, draining=False)]
        self.assertEqual(slots._head_start(config, FREE, later, head), ({0, 2}, set()))
        self.assertEqual(slots._head_start(config, FREE, later + [{"cores": [0]}], head), ({2, 3}, {3}))
        for action in ("kill", "demote"):
            small = bounded("t", 1, on_overdue=action)
            with self.subTest(action=action):
                self.assertIsNone(admits(config, FREE, [drain, peer], [head, small], "t"))
                # If the peer can only exit, the backfill's own delay is enforceable.
                claims = [drain, dict(peer, on_overdue="kill")]
                chosen, terms = slots._backfill_cores(config, FREE, claims, head, small, now=1000.0)
                self.assertEqual((chosen, terms["delays_head"]), ([0], "head"))

    def test_narrowing_does_not_end_an_earlier_backfills_delay_window(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 5]}
        head = ticket("head", 3, 3600.0, core_pool=[1, 2, 3])
        small = bounded("t", 1, on_overdue="demote", core_pool=[0])
        window = {"head_id": "head", "start_mono": 990.0, "end_mono": 1050.0}
        for action in ("kill", "demote"):
            with self.subTest(action=action):
                earlier = {"cores": [1, 2], "guaranteed": [2], "shared": True, "draining": True,
                           "backfill": True, "on_overdue": action, "deadline_mono": 1050.0}
                # Giving back 1 leaves 2 exclusive. Only this head's own window can cover that wait.
                self.assertIsNone(slots._backfill_cores(config, FREE, [earlier], head, small, 1000.0, window))
                earlier["delays_head"] = "head"
                chosen, terms = slots._backfill_cores(config, FREE, [earlier], head, small, 1000.0, window)
                self.assertEqual((chosen, terms["delay_bound_seconds"]), ([0], 70.0))

    def test_ordinary_helpers_can_demote_without_a_drain_and_add_a_handoff(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4], "keep_free": 0}
        head = ticket("head", 2, 3600.0)
        owner = {"cores": [2, 3], "state": "running", "on_overdue": "demote"}
        other = {"cores": [1, 4]}
        candidate = {"cores": [0]}
        # The ordinary leader has exited. Its helpers can demote before the
        # other owner exits, with no draining bit to warn the backfill proof.
        later = dict(owner, background=True, draining=False, overdue_action="demote")
        self.assertEqual(slots._head_start(config, FREE, [owner, candidate], head), ({1, 4}, set()))
        self.assertEqual(slots._head_start(config, FREE, [later], head), ({0, 1}, set()))
        self.assertEqual(slots._head_start(config, FREE, [later, candidate], head), ({1, 2}, {2}))
        for action in ("flag", "kill", "demote"):
            with self.subTest(action=action):
                small = bounded("t", 1, on_overdue=action, core_pool=[0])
                self.assertIsNone(admits(config, FREE, [owner, other], [head, small], "t"))

    def test_ordinary_demotion_keeps_safe_zero_reserve_backfill_when_placement_is_unchanged(self):
        config = {**CONFIG4, "cores": [1, 2, 3, 4, 0], "keep_free": 0}
        head = ticket("head", 2, None)
        small = bounded("t", 1, on_overdue="flag", core_pool=[0])
        owner = {"cores": [2, 3], "on_overdue": "demote"}
        other = {"cores": [1, 4]}
        later = dict(owner, background=True, draining=False, overdue_action="demote")
        for claims in ([later], [later, {"cores": [0]}]):
            self.assertEqual(slots._head_start(config, FREE, claims, head), ({1, 2}, {2}))
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 2):  # two stay/exit choices per claim
            self.assertEqual(admits(config, FREE, [owner, other], [head, small], "t"), [0])
            # A completed demotion already contributes its handoffs. The larger
            # head waits on the same two cores with or without the backfill.
            large = dict(head, cores_wanted=4)
            self.assertEqual(admits(config, FREE, [later, other], [large, small], "t"), [0])

    def test_zero_reserve_handoff_exemption_is_limited_to_the_heads_delay_window(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4], "keep_free": 0}
        head = ticket("head", 2, 3600.0, core_pool=[0, 1, 2])
        other = {"cores": [1, 4]}
        # While 0 is held, only 2 is available to the head. The first backfill
        # can take 2 and 3 together, opening a window for this head.
        first = bounded("a", 2, on_overdue="demote", core_pool=[2, 3])
        cores, terms = slots._backfill_cores(config, FREE, [other, {"cores": [0]}], head, first, 990.0)
        window = terms.pop("delay_window")
        earlier = {"cores": cores, "backfill": True, "on_overdue": "demote", **terms}
        claims = [earlier, other]
        small = bounded("t", 1, on_overdue="kill", core_pool=[0])
        cores, terms = slots._backfill_cores(config, FREE, claims, head, small, 1000.0, window)
        self.assertEqual((cores, terms["delay_bound_seconds"], terms["deadline_mono"]), ([0], 70.0, 1060.0))
        self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, small, 1051.0, window))
        earlier["delays_head"] = "other"
        self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, small, 1000.0, window))

    def test_zero_reserve_proof_matches_explicit_ordinary_demotion_outcomes(self):
        head = ticket("head", 2, None)
        small = bounded("t", 1, on_overdue="flag", core_pool=[0])

        def outcomes(claim):
            yield claim
            yield None
            if claim["on_overdue"] == "demote":
                yield dict(claim, background=True, draining=False, overdue_action="demote")

        def safe(config, claims):
            for future in product(*(outcomes(c) for c in claims)):
                remaining = [c for c in future if c is not None]
                before = slots._head_start(config, FREE, remaining, head)
                if before is None:
                    continue
                after = slots._head_start(config, FREE, remaining + [{"cores": [0]}], head)
                if after is None or after[1] - before[1]:
                    return False
            return True

        # Vary the candidate's preference and which ordinary owners can demote.
        for actions in product(("flag", "demote"), repeat=2):
            claims = [{"cores": [2, 3], "on_overdue": actions[0]}, {"cores": [1, 4], "on_overdue": actions[1]}]
            for rank in range(5):
                order = [1, 2, 3, 4]
                order.insert(rank, 0)
                config = {**CONFIG4, "cores": order, "keep_free": 0}
                with self.subTest(actions=actions, rank=rank):
                    expected = [0] if safe(config, claims) else None
                    self.assertEqual(admits(config, FREE, claims, [head, small], "t"), expected)

    def test_demoting_drainers_can_add_a_handoff_even_without_a_reserve(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 4], "keep_free": 0}
        head = ticket("head", 2, 3600.0)
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        claims = [{"cores": cores, "guaranteed": cores, "shared": True, "draining": True,
                   "on_overdue": "demote"} for cores in ([1, 3], [2, 4])]
        # Both demote before the head polls. Taking 0 would make it wait for a second owner.
        demoted = [{"cores": claim["cores"], "background": True} for claim in claims]
        self.assertEqual(slots._head_start(config, FREE, demoted, head), ({0, 1}, {1}))
        self.assertEqual(slots._head_start(config, FREE, demoted + [{"cores": [0]}], head), ({1, 2}, {1, 2}))
        for small in (flag, bounded("t", 1, on_overdue="kill"), bounded("t", 1, on_overdue="demote")):
            with self.subTest(action=small["on_overdue"]):
                self.assertIsNone(admits(config, FREE, claims, [head, small], "t"))
        # An initially background drainer also ends its exclusive drain on demotion.
        background = {"cores": [2, 4], "background": True, "draining": True, "on_overdue": "demote"}
        with self.subTest(background=True):
            self.assertIsNone(admits(config, FREE, [claims[0], background], [head, flag], "t"))

    def test_a_drainer_exit_can_expose_an_older_background_backfills_handoff(self):
        config = {**CONFIG4, "keep_free": 0}
        head = ticket("head", 1, core_pool=[1])
        small = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        older = {"cores": [1], "background": True, "backfill": True, "state": "suspended",
                 "delays_head": "earlier", "on_overdue": "demote", "overdue_action": "demote"}
        drainer = {"cores": [1], "shared": True, "guaranteed": [1], "draining": True, "on_overdue": "demote"}
        # Demotion alone hides the older handoff. On exit the head would take 1 without waiting.
        self.assertIsNone(admits(config, FREE, [older, drainer], [head, small], "t"))
        self.assertEqual(admits(config, FREE, [drainer], [head, small], "t"), [0])

    def test_zero_reserve_handoff_checks_preserve_order_pools_and_the_proof_cap(self):
        config = {**CONFIG4, "cores": [1, 2, 3, 4, 0], "keep_free": 0}
        head = ticket("head", 2, 3600.0)
        small = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        claims = [{"cores": cores, "draining": True, "background": True,
                   "on_overdue": "demote"} for cores in ([1, 3], [2, 4])]
        # With 0 last the head already takes 1 and 2 after both demotions.
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 2):  # four outcomes suffice without a reserve
            self.assertEqual(admits(config, FREE, claims, [head, small], "t"), [0])
            pooled = dict(head, core_pool=[1, 2, 3, 4])
            self.assertEqual(admits(config, FREE, claims, [pooled, small], "t"), [0])
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 1):
            self.assertIsNone(admits(config, FREE, claims, [head, small], "t"))
        for action in ("kill", "demote"):
            # When the head needs every core, an enforced limit can cover the backfill's own handoff.
            cores, terms = slots._backfill_cores(config, FREE, claims, dict(head, cores_wanted=5),
                                                bounded("t", 1, on_overdue=action), now=1000.0)
            self.assertEqual((cores, terms["delays_head"], terms["deadline_mono"]), ([0], "head", 1060.0))

    def test_demotion_can_add_a_background_handoff_even_when_the_head_still_fits(self):
        config = {**CONFIG4, "cores": [1, 2, 3, 6, 5, 0]}
        background = {"cores": [6], "background": True}
        holder = {"cores": [2, 3, 5], "on_overdue": "demote"}
        flag = ticket("t", 1, on_overdue="flag", backfill_policy=0, core_pool=[0])
        for pool in (None, [1, 2, 3, 6, 5]):
            with self.subTest(pool=pool):
                head = ticket("head", 3, None, core_pool=pool)
                # After demotion the head would take 1,2,3. Spending the last fresh core on
                # the backfill would force it onto 2,3,6 and make it wait for a second owner.
                self.assertIsNone(admits(config, FREE, [background, holder], [head, flag], "t"))
                self.assertEqual(admits(config, FREE, [holder], [head, flag], "t"), [0])

    def test_mixed_demotion_stays_within_the_backfill_proof_limit(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 5]}
        head = ticket("head", 2, core_pool=[1, 2])
        claims = [{"cores": [2, 3], "on_overdue": "demote"}]
        tickets = [head, ticket("t", 1, on_overdue="flag")]
        self.assertEqual(admits(config, FREE, claims, tickets, "t"), [0])
        with patch.object(slots, "BACKFILL_MAX_RUNNING", 1):  # two combinations, not three
            self.assertIsNone(admits(config, FREE, claims, tickets, "t"))
            self.assertEqual(admits({**config, "keep_free": 0}, FREE, claims, tickets, "t"), [0])

    def test_demoting_a_delaying_backfill_must_leave_the_pooled_head_enough_budget(self):
        head = ticket("head", 3, 3600.0, core_pool=[1, 2, 3])
        small = bounded("t", 1, on_overdue="demote", core_pool=[0])
        holder = {"cores": [1]}
        # Even after the holder leaves and the backfill demotes, core 0 still consumes budget.
        self.assertIsNone(admits(CONFIG4, FREE, [holder], [head, small], "t"))
        self.assertEqual(admits(CONFIG4, FREE, [holder], [head, {**small, "core_pool": [2]}], "t"), [2])
        self.assertEqual(admits(CONFIG4, FREE, [holder], [head, {**small, "on_overdue": "kill"}], "t"), [0])
        self.assertEqual(admits({**CONFIG4, "keep_free": 0}, FREE, [holder], [head, small], "t"), [0])

    def test_demoted_backfill_can_partly_overlap_when_the_rest_still_fits(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 7]}
        head = ticket("head", 3, 3600.0, core_pool=[1, 2, 3])
        holder = {"cores": [1]}
        small = bounded("t", 2, on_overdue="demote", core_pool=[0, 2])
        self.assertEqual(admits(config, FREE, [holder], [head, small], "t"), [0, 2])
        # A previous, non-delaying backfill may still be running when this one demotes.
        earlier = {"cores": [7], "backfill": True, "on_overdue": "flag"}
        self.assertIsNone(admits(config, FREE, [holder, earlier], [head, small], "t"))

    def test_a_delaying_backfill_may_yield_its_own_cores_but_not_force_another_handoff(self):
        config = {**CONFIG4, "cores": [1, 2, 3, 5, 6, 0]}
        claims = [{"cores": [6], "background": True}, {"cores": [2, 3]}]
        for pool in (None, [1, 2, 3, 5, 6]):
            with self.subTest(pool=pool):
                head = ticket("head", 4, 3600.0, core_pool=pool)
                # Once the holder exits and the backfill demotes, taking 0 instead of 5
                # would move the head onto 6, suspending a different owner.
                small = bounded("t", 2, on_overdue="demote", core_pool=[0, 1])
                self.assertIsNone(admits(config, FREE, claims, [head, small], "t"))
                self.assertEqual(admits(config, FREE, claims, [head, {**small, "core_pool": [1, 5]}], "t"), [1, 5])
                self.assertEqual(admits(config, FREE, claims, [head, {**small, "on_overdue": "kill"}], "t"), [0, 1])

    def test_an_earlier_backfill_can_demote_while_the_next_one_is_still_running(self):
        config = {**CONFIG4, "cores": [1, 2, 3, 5, 6, 7, 8, 9, 0]}
        claims = [{"cores": [8], "background": True}, {"cores": [2, 3, 5]}]
        head = ticket("head", 6, 3600.0)
        first = bounded("a", 3, on_overdue="demote", core_pool=[1, 6, 9])
        cores, terms = slots._backfill_cores(config, FREE, claims, head, first, now=1000.0)
        window = terms.pop("delay_window")
        claims.append({"cores": cores, "backfill": True, "on_overdue": "demote", **terms})
        # With the first backfill demoted, spending core 0 would force a handoff on 8.
        for action in ("kill", "demote"):
            with self.subTest(action=action):
                small = bounded("b", 1, on_overdue=action, core_pool=[0])
                self.assertIsNone(slots._backfill_cores(config, FREE, claims, head, small, 1001.0, window))

    def test_an_unrelated_demotion_the_head_already_needs_does_not_block_safe_backfill(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 5, 6]}
        earlier = {"cores": [0], "backfill": True, "on_overdue": "demote", "head_id": "old"}
        claims = [{"cores": [1, 2, 3]}, earlier]
        tickets = [ticket("head", 3, None), ticket("t", 1, on_overdue="flag", core_pool=[6])]
        # When the holder exits, core 6 changes neither placement nor handoffs, even if
        # the older backfill has demoted and the head now takes core 0.
        self.assertEqual(admits(config, FREE, claims, tickets, "t"), [6])

    def test_only_backfills_in_the_heads_delay_window_must_yield_by_its_end(self):
        config = {**CONFIG4, "cores": [0, 1, 2, 3, 7]}
        head = ticket("head", 3, 3600.0, core_pool=[1, 2, 3], config_sha256=slots.config_digest(config))
        small = bounded("t", 1, on_overdue="demote", core_pool=[0])
        window = {"head_id": "head", "start_mono": 990.0, "end_mono": 1050.0}
        for action in ("demote", "kill"):
            with self.subTest(action=action):
                earlier = {"cores": [2], "backfill": True, "on_overdue": action, "deadline_mono": 2000.0}
                claims = [{"cores": [1]}, earlier]
                self.assertIsNone(slots.backfill_admits(config, FREE, claims, [head, small], "t", 1000.0, window))
                earlier.update(delays_head="head", deadline_mono=1050.0)
                self.assertEqual(slots.backfill_admits(config, FREE, claims, [head, small], "t", 1000.0, window), [0])

    def test_a_live_delaying_backfill_that_is_overdue_or_unreadable_refuses(self):
        head = ticket("head", 4, 36000.0)
        window = {"head_id": "head", "start_mono": 900.0, "end_mono": 990.0}
        for deadline in (999.0, None, "soon", True):
            claims = [*self.CLAIMS, {"cores": [1], "backfill": True, "delays_head": "head", "deadline_mono": deadline}]
            with self.subTest(deadline=deadline):
                self.assertIsNone(self.admit(claims, head, bounded("t", 1, 60.0), window=window))
        claims = [*self.CLAIMS, {"cores": [1], "backfill": True, "delays_head": "head", "deadline_mono": 1050.0}]
        self.assertEqual(self.admit(claims, head, bounded("t", 1, 60.0), window=window)[1]["delay_bound_seconds"],
                         160.0)

    def test_a_head_that_can_start_now_is_never_jumped(self):
        # review r1: also by a backfill that would leave it room
        head = ticket("head", 4, 36000.0)
        self.assertIsNone(self.admit([{"cores": [7, 6, 5, 4]}], head, bounded("t", 2, 60.0)))
        self.assertIsNone(self.admit([], head, bounded("t", 2, 60.0)))

    def test_an_older_launchers_ticket_is_judged_by_its_own_rule(self):
        # review r1: eight cores, two 3-core claims, a 4-core head; the old launcher's delaying request must not
        # be treated as eligible, or the 1-core request behind it would wait too
        head, old, new = ticket("head", 4, 3600.0), ticket("old", 2, 300.0), bounded("new", 1, 60.0)
        self.assertIsNone(self.admit(self.CLAIMS, head, old, tickets=[head, old, new]))
        self.assertEqual(self.admit(self.CLAIMS, head, new, tickets=[head, old, new]), ([1], None))

    def test_timed_reservations_still_stop_every_backfill(self):
        head = {**ticket("head", 4, 36000.0), "config_sha256": slots.config_digest(config8())}
        self.assertIsNone(slots.backfill_admission(config8(), {"held": True, "cores": [0]}, self.CLAIMS,
                                                   [head, bounded("t", 2, 60.0)], "t", 1000.0))


class BackfillProcessTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    @needs_three
    def test_small_job_runs_while_the_head_waits_and_the_head_still_starts(self):
        host, tmp_path = self.host, self.tmp_path
        hold = script(tmp_path, "bf-hold.py", "Path = __import__('pathlib').Path\nPath(sys.argv[1]).write_text('up')\n"
                                              "while not Path(sys.argv[2]).exists(): time.sleep(0.05)\n")
        up, release = tmp_path / "up", tmp_path / "release"
        small_up, small_release = tmp_path / "small-up", tmp_path / "small-release"
        holder = cli("run", "--lane", "l", "--work-id", "holder", "--cores", str(len(CPUS) - 1), "--",
                     sys.executable, hold, str(up), str(release))
        waiters = []
        try:
            assert wait_for(up.exists)
            head = cli("run", "--wait", "--lane", "l", "--work-id", "head", "--cores", str(len(CPUS) - 1),
                       "--", sys.executable, "-c", "pass")
            waiters.append(head)
            assert wait_for(lambda: len(list((host / "TESTHOST.slots").glob("queue-*.json"))) == 1)
            plain = cli("run", "--wait", "--lane", "l", "--work-id", "plain", "--cores", "1", "--",
                        sys.executable, "-c", "pass")
            waiters.append(plain)
            assert wait_for(lambda: len(list((host / "TESTHOST.slots").glob("queue-*.json"))) == 2)
            small = cli("run", "--wait", "--max-seconds", "120", "--lane", "l", "--work-id", "small", "--cores", "1",
                        "--", sys.executable, hold, str(small_up), str(small_release))
            waiters.append(small)
            assert wait_for(small_up.exists)
            self.assertTrue(json.loads(small.stdout.readline())["backfill"])
            status = slots.status()
            self.assertEqual([b["work_id"] for b in status["backfill"]], ["small"])
            # the request without a declared limit is still queued behind the head
            self.assertEqual([t["work_id"] for t in status["queue"]], ["head", "plain"])
            # the holder ends while the backfill still runs: the head must start at once
            release.write_text("go")
            self.assertEqual(head.wait(timeout=60), 0)
            self.assertIsNone(small.poll())
            small_release.write_text("go")
            for waiter in waiters:
                self.assertEqual(waiter.wait(timeout=60), 0)
        finally:
            release.write_text("go")
            small_release.write_text("go")
            holder.wait(timeout=60)
            for waiter in waiters:
                if waiter.poll() is None:
                    waiter.kill()
                    waiter.wait(timeout=30)


# ---------------------------------------------------------------- shared claims, pool reasons, watcher


def shared(cid, guaranteed, cores, state="running", **extra):
    return {"id": cid, "shared": True, "guaranteed": guaranteed, "cores": cores, "state": state,
            "background": False, **extra}


CONFIG4 = {"cores": [0, 1, 2, 3], "keep_free": 1, "priority": "below_normal"}


class SharedPolicyTests(unittest.TestCase):
    """A shared claim holds its guarantee and lends the rest of its current cores."""

    def test_lent_cores_are_free_to_ordinary_and_background_requests(self):
        claim = shared("s", [7], [7, 6, 5, 4])
        assert slots.held(claim) == [7] and slots.lent(claim) == [6, 5, 4]
        assert slots.available(config8(), FREE, [claim], background=False) == [6, 5, 4, 3, 2, 1, 0]
        assert slots.available(config8(), FREE, [claim]) == [6, 5, 4, 3, 2, 1, 0]
        # growth sees only cores no claim runs on
        assert slots.unclaimed(config8(), FREE, [claim]) == [3, 2, 1, 0]

    def test_a_malformed_guarantee_holds_every_core(self):
        for bad in (None, [], [9], [7, 7], [True], "7"):
            claim = shared("s", bad, [7, 6])
            assert slots.held(claim) == [7, 6] and slots.lent(claim) == []
        assert slots.held({"cores": [3, 2], "guaranteed": [3]}) == [3, 2]  # only a shared record lends

    def test_give_back_covers_timed_work_and_every_other_claim(self):
        me = shared("s", [7], [7, 6, 5, 4])
        assert slots.give_back(me, {"held": True, "cores": [6]}, [me]) == [6]
        assert slots.give_back(me, {"held": True, "cores": None}, [me]) == [4, 5, 6]
        assert slots.give_back(me, FREE, [me, {"id": "o", "cores": [5]}]) == [5]
        assert slots.give_back(me, FREE, [me, {"id": "b", "cores": [4], "background": True}]) == [4]
        # another shared claim's guarantee takes a lent core; its own lent cores never overlap by construction
        assert slots.give_back(me, FREE, [me, shared("t", [5], [5, 3])]) == [5]
        assert slots.give_back(me, FREE, [me, shared("t", [3], [3, 2])]) == []

    def test_every_lent_core_goes_back_while_anything_is_queued(self):
        me = shared("s", [7], [7, 6, 5])
        assert slots.give_back(me, FREE, [me], config8(), queued=True) == [5, 6]
        assert slots.give_back(me, FREE, [me], config8(), queued=False) == []

    def test_keep_free_is_never_consumed_through_lending(self):
        # review v1 #1: four CPUs, keep_free 1, S guarantees 0 and lends 1 and 2, a request restricted to 3
        lender = shared("s", [0], [0, 1, 2])
        assert slots.available(CONFIG4, FREE, [lender], core_pool=[3]) == [3]
        claims = [lender, {"id": "o", "cores": [3], "state": "suspended"}]
        assert slots.over_budget(CONFIG4, claims) == 1
        assert slots.budget_pending(CONFIG4, claims, "o")      # the new claim waits
        assert slots.give_back(lender, FREE, claims, CONFIG4) == [2]  # least preferred lent core first
        claims[0] = shared("s", [0], [0, 1])
        assert slots.over_budget(CONFIG4, claims) == 0 and not slots.budget_pending(CONFIG4, claims, "o")
        # a lender that gave everything back no longer holds anyone up
        claims[0] = shared("s", [0], [0])
        claims.append({"id": "x", "cores": [1, 2]})
        assert slots.over_budget(CONFIG4, claims) == 1 and not slots.budget_pending(CONFIG4, claims, "o")

    def test_suspended_background_claims_count_against_the_budget(self):
        # review v2 #2: a suspended background claim resumes on its own, so growth leaves it room
        background = {"id": "b", "cores": [2], "background": True, "state": "suspended"}
        assert slots.unclaimed(CONFIG4, FREE, [background, shared("s", [0], [0])]) == [1]
        assert slots.over_budget(CONFIG4, [background, shared("s", [0], [0, 1, 3])]) == 1

    def test_no_backfill_is_proved_while_any_core_is_lent(self):
        # review v1 #2 and v2 #3: lender handoffs never enter a backfill proof
        config = {"cores": [4, 3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        head = ticket("head", 3, None, core_pool=[1, 2, 3, 4])
        claims = [{"id": "c", "cores": [4, 3]}, shared("s", [0], [0, 1])]
        assert admits(config, FREE, claims, [head, ticket("b", 1)], "b") is None
        claims[1] = {"id": "s", "cores": [0]}       # the same host without lending
        assert admits(config, FREE, claims, [head, ticket("b", 1)], "b") == [2]
        claims[1] = shared("s", [0], [0], state="suspended")
        assert admits(config, FREE, claims, [head, ticket("b", 1)], "b") == [2]

    def test_the_head_counts_lent_cores_and_budget_room_as_handoffs(self):
        config = {"cores": [3, 2, 1, 0], "keep_free": 1, "priority": "below_normal"}
        lender = shared("s", [0], [0, 1])
        assert slots._head_start(config, FREE, [lender], ticket("h", 2, None)) == ({3, 2}, {-1})
        assert slots._head_start(config, FREE, [lender], ticket("h", 3, None)) is None
        assert slots._head_start(config8(), FREE, [shared("s", [7], [7, 6])], ticket("h", 2, None)) == ({6, 5}, {6})

    def test_a_shared_request_starts_wide_only_when_nothing_else_is_queued(self):
        base = {"id": "x", "shared": True, "max_cores": 4, "background": False}
        record = slots._claim_record(base, [7], "below_normal", "a", "e", 0.0, config8(), FREE, [], None, True)
        assert record["guaranteed"] == [7] and record["cores"] == [4, 5, 6, 7]
        record = slots._claim_record(base, [7], "below_normal", "a", "e", 0.0, config8(), FREE, [], None, False)
        assert record["guaranteed"] == [7] and record["cores"] == [7]
        record = slots._claim_record({"id": "y", "background": False}, [5], "below_normal", "a", "e", 1.25,
                                     config8(), FREE, [shared("s", [7], [7, 6, 5])], None, True)
        assert record["took_lent"] == [5] and record["queued_seconds"] == 1.25 and "guaranteed" not in record

    def test_old_rules_room_holds_every_core_and_asks_for_the_shared_maximum(self):
        claims = [shared("s", [7], [7, 6, 5, 4, 3, 2])]
        plain = {"background": False}
        assert slots.old_rules_room(config8(), FREE, claims, plain, 2, None)
        assert not slots.old_rules_room(config8(), FREE, claims, plain, 3, None)
        assert not slots.old_rules_room(config8(), FREE, claims, {**plain, "shared": True, "max_cores": 4}, 1, None)



class SharedStepTests(unittest.TestCase):
    """The shared runner's give-back and growth step against real records."""
    setUp = HostSlotsTests.setUp

    class FakeTree:
        def __init__(self, cores, ok=True):
            self.cores, self.ok, self.calls = sorted(cores), ok, []

        def set_cores(self, cores):
            self.calls.append(sorted(cores))
            if self.ok:
                self.cores = sorted(cores)
            return self.ok

    def write(self, name, record):
        pid, creation = slots.self_identity()
        slots.write_json(self.host / f"TESTHOST.slots/{name}.json", {"pid": pid, "creation_time": creation, **record})

    def step(self, tree, grow):
        claim = self.host / "TESTHOST.slots" / f"claim-{'5' * 32}.json"
        with slots.Mutex():
            ok = slots._share_step(tree, claim, "5" * 32, {"guaranteed": [7], "max_cores": 4, "pool": None},
                                   grow=grow)
        return ok, slots.read_json(claim)

    def test_growth_waits_for_an_empty_queue_and_every_lent_core_goes_back_meanwhile(self):
        # review v1 #3: a queued head (of any launcher) never finds lent or newly grown cores
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=8):
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [7], [7, 6]))
            self.write(f"queue-00000000000000000001-{'6' * 32}", {"id": "6" * 32, "cores_wanted": 3})
            tree = self.FakeTree([7, 6])
            ok, record = self.step(tree, grow=True)
            assert ok and tree.cores == [7] and record["cores"] == [7]
            (self.host / f"TESTHOST.slots/queue-00000000000000000001-{'6' * 32}.json").unlink()
            ok, record = self.step(tree, grow=True)
            assert ok and tree.cores == [4, 5, 6, 7] and record["cores"] == [4, 5, 6, 7]
            ok, record = self.step(tree, grow=False)      # nothing taken, nothing given back
            assert tree.calls[-1] == [4, 5, 6, 7] and record["cores"] == [4, 5, 6, 7]

    def test_a_failed_narrowing_publishes_nothing_and_reports_failure(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=8):
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [7], [7, 6]))
            self.write(f"claim-{'7' * 32}", {"id": "7" * 32, "cores": [6], "state": "suspended"})
            tree = self.FakeTree([7, 6], ok=False)
            ok, record = self.step(tree, grow=False)
            assert not ok and record["cores"] == [7, 6]


class UnreadableRecordTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp
    write = SharedStepTests.write
    step = SharedStepTests.step

    def fail_read(self, target, *, vanish=False, when=lambda: True):
        read = slots.read_shared

        def fault(path):
            if path == target and when():
                if vanish:
                    target.unlink()
                raise OSError("failed read")
            return read(path)

        return patch.object(slots, "read_shared", fault)

    def test_shared_job_cannot_grow_past_an_unreadable_owner_and_still_gives_back(self):
        folder = slots.slots_dir()
        slots.write_json(folder / "config.json", {"cores": "7,6", "lending": True})
        me = "5" * 32
        self.write(f"claim-{me}", shared(me, [7], [7]))
        self.write("claim-owner", {"id": "owner", "cores": [6]})
        tree = SharedStepTests.FakeTree([7])
        with patch.object(slots, "cpu_total", return_value=8):
            self.assertEqual(self.step(tree, grow=True)[1]["cores"], [7])
            for lending in (False, True):
                with self.subTest(lending=lending), self.fail_read(folder / "claim-owner.json"):
                    if lending:
                        tree.cores = [6, 7]
                        self.write(f"claim-{me}", shared(me, [7], tree.cores))
                        slots._set_lending_marker(me, True)
                    ok, record = self.step(tree, grow=True)
                    self.assertTrue(ok)
                    self.assertEqual((tree.cores, record["cores"]), ([7], [7]))
                    self.assertFalse(slots._marker_path(me).exists())
            with self.fail_read(folder / "claim-owner.json", vanish=True):
                self.assertEqual(self.step(tree, grow=True)[1]["cores"], [6, 7])

    def test_retry_after_partial_give_back_does_not_widen_with_an_unreadable_owner(self):
        folder = slots.slots_dir()
        slots.write_json(folder / "config.json", {"cores": "7,6", "lending": True})
        me = "5" * 32
        self.write(f"claim-{me}", shared(me, [7], [6, 7]))
        self.write("claim-owner", {"id": "owner", "cores": [6]})
        tree = AppliedMaskTests.ScriptedTree([6, 7], [(True, False)])
        with patch.object(slots, "cpu_total", return_value=8):
            self.assertFalse(self.step(tree, grow=False)[0])
            self.assertEqual((tree.applied, tree.cores), ([7], [6, 7]))
            with self.fail_read(folder / "claim-owner.json"):
                ok, record = self.step(tree, grow=True)
        self.assertTrue(ok)
        self.assertEqual(tree.calls, [[7], [7]])
        self.assertEqual(record["cores"], [7])

    def test_unreadable_owners_block_handoffs_until_they_are_known_to_be_gone(self):
        owner = slots.slots_dir() / "claim-owner.json"
        with slots.Mutex():
            for background in (True, False):
                def busy():
                    return slots.background_busy([6], "other") if background else slots.claim_conflicts([6], True)

                with self.subTest(background=background):
                    self.write("claim-owner", {"id": "owner", "cores": [6], "background": background,
                                               "state": "running", "draining": False})
                    self.assertTrue(busy())
                    with self.fail_read(owner):
                        self.assertTrue(busy())
                    with self.fail_read(owner, vanish=True):
                        self.assertFalse(busy())
            self.write("claim-owner", {"id": "owner", "cores": [6], "background": True, "state": "suspended"})
            self.assertFalse(slots.background_busy([6], "other"))
            with patch.object(slots, "process_state", return_value="absent"):
                self.assertEqual(slots.live_claims(), [])
                self.assertFalse(owner.exists())

    def test_incomplete_claim_list_blocks_start_budget_and_drainer_resume(self):
        folder = slots.slots_dir()
        self.write("claim-me", {"id": "me", "cores": [6], "background": True, "state": "suspended"})
        owner = folder / "claim-owner.json"
        owner.write_text("{ torn")
        with slots.Mutex():
            for failure in ("torn", "scan"):
                with self.subTest(failure=failure), ExitStack() as stack:
                    if failure == "scan":
                        owner.unlink()
                        stack.enter_context(patch.object(slots.os, "scandir", side_effect=OSError("no listing")))
                    with self.subTest(check="public list"), self.assertRaisesRegex(slots.Refused, "slot claims"):
                        slots.live_claims()
                    with self.subTest(check="budget"):
                        self.assertTrue(slots._budget_wait("me"))
                    with self.subTest(check="drain"):
                        self.assertTrue(slots._drain_conflict(MagicMock(cores=[6]), folder / "claim-me.json",
                                                              "me", [6], True, False, True))
            self.assertFalse(slots._budget_wait("me"))
            self.assertFalse(slots._drain_conflict(MagicMock(cores=[6]), folder / "claim-me.json",
                                                   "me", [6], True, False, True))

    def test_invalid_live_footprint_is_not_a_free_core(self):
        with slots.Mutex():
            for cores in ([], ["6"], [[6]]):
                with self.subTest(cores=cores):
                    self.write("claim-owner", {"id": "owner", "cores": cores, "background": True})
                    self.assertTrue(slots.background_busy([6], "other"))
                    self.assertIn("claim-owner.json", slots._snapshot()["unreadable"])

    def test_admitted_worker_waits_for_a_complete_view_before_starting(self):
        folder = slots.slots_dir()
        self.write("claim-me", {"id": "me", "cores": [6]})
        self.write("claim-owner", {"id": "owner", "cores": [6], "background": True, "state": "running"})
        owner = folder / "claim-owner.json"
        tree = MagicMock(cores=[6])
        tree.members.return_value = []
        tree.start.return_value.wait.return_value = 0

        def release(_):
            tree.start.assert_not_called()
            owner.unlink()

        with self.fail_read(owner), patch.object(slots, "Tree", return_value=tree), \
                patch.object(slots.time, "sleep", side_effect=release) as pause, patch.object(slots.signal, "signal"):
            self.assertEqual(slots._run_claimed(folder / "claim-me.json", [6], "normal", ["probe"], None, "me"), 0)
            pause.assert_called_once()
            tree.start.assert_called_once()
            tree.kill.assert_not_called()

    def test_timed_handoff_refuses_unreadable_owner_before_and_after_declaration(self):
        folder = slots.slots_dir()
        lock(self.host)
        self.write("claim-owner", {"id": "owner", "cores": [6], "state": "running"})
        for after in (False, True):
            def fail_now():
                return not after or any(folder.glob("share-*.json"))

            with self.subTest(after=after), patch.dict(os.environ, {slots.TOKEN_ENV: TOKEN}), \
                    patch.object(slots, "cpu_total", return_value=8), patch.object(slots, "Tree") as factory, \
                    self.fail_read(folder / "claim-owner.json", when=fail_now):
                factory.return_value.members.return_value = []
                with self.assertRaises(slots.Refused):
                    slots.timed([6], ["unused"], vacate_seconds=0)
                factory.return_value.start.assert_not_called()
                self.assertFalse(list(folder.glob("share-*.json")))

    def test_timed_cannot_replace_an_unreadable_declaration_under_the_same_token(self):
        lock(self.host)
        share = slots.slots_dir() / f"share-{slots.token_hash(TOKEN)[:16]}.json"
        with patch.dict(os.environ, {slots.TOKEN_ENV: TOKEN}), patch.object(slots, "cpu_total", return_value=8), \
                patch.object(slots, "Tree") as factory:
            factory.return_value.members.return_value = []
            factory.return_value.start.return_value.wait.return_value = 0
            for failure in ("readable", "locked read", "torn"):
                declare(self.host, [6])
                with self.subTest(failure=failure), ExitStack() as stack:
                    if failure == "locked read":
                        reads = iter([False, True])
                        stack.enter_context(self.fail_read(share, when=lambda: next(reads, False)))
                    elif failure == "torn":
                        share.write_text("{ torn")
                    before = share.read_bytes()
                    with self.assertRaises(slots.Refused):
                        slots.timed([7], ["unused"])
                    factory.assert_not_called()
                    self.assertEqual(share.read_bytes(), before)
            declare(self.host, [6])
            with patch.object(slots, "process_state", return_value="absent"):
                self.assertEqual(slots.timed([7], ["unused"]), 0)
            self.assertFalse(share.exists())

    def test_an_uncertain_declaration_cannot_free_cores_outside_the_recorded_set(self):
        lock(self.host, cores=[0])
        share = slots.slots_dir() / f"share-{slots.token_hash(TOKEN)[:16]}.json"
        declare(self.host, [6])
        self.assertEqual(slots.timed_state()["cores"], [6])
        for failure in ("unreadable", "unknown owner", "damaged cores"):
            with self.subTest(failure=failure), ExitStack() as stack:
                if failure == "unreadable":
                    stack.enter_context(self.fail_read(share))
                elif failure == "unknown owner":
                    stack.enter_context(patch.object(slots, "process_state", return_value="unknown"))
                else:
                    declare(self.host, [])
                self.assertTrue(slots.claim_conflicts([6], False))
                self.assertIsNone(slots.timed_state()["cores"])
        with patch.object(slots, "process_state", return_value="absent"):
            self.assertEqual(slots.timed_state()["cores"], [0])
        with self.fail_read(share, vanish=True):
            self.assertEqual(slots.timed_state()["cores"], [0])

    def test_status_never_prunes_a_lending_marker_on_a_read_failure(self):
        self.write("claim-owner", shared("owner", [7], [6, 7]))
        slots._set_lending_marker("owner", True)
        with self.fail_read(slots.slots_dir() / "claim-owner.json"):
            with self.assertRaises(slots.Refused):
                slots.status()
        self.assertTrue(slots._marker_path("owner").exists())

    def test_config_defaults_require_confirmed_absence(self):
        folder = slots.slots_dir()
        config = folder / "config.json"
        slots.write_json(config, {"cores": "0-2", "keep_free": 1})
        stat = os.stat

        def uncertain(path, *args, **kwargs):
            if path == config:
                raise PermissionError("unknown file state")
            return stat(path, *args, **kwargs)

        with patch.object(slots, "cpu_total", return_value=4), patch.object(slots, "_run_claimed", return_value=0):
            for failure in ("readable", "unreadable", "uncertain", "torn", "non-object", "invalid UTF-8"):
                with ExitStack() as stack:
                    if failure in ("unreadable", "uncertain"):
                        stack.enter_context(self.fail_read(config))
                        if failure == "uncertain":
                            stack.enter_context(patch.object(slots.os, "stat", uncertain))
                    elif failure != "readable":
                        config.write_bytes({"torn": b"{", "non-object": b"[]", "invalid UTF-8": b"\xff"}[failure])
                    for wanted, options in ((1, {"core_pool": [3], "pool_reason": "isolation"}), (3, {})):
                        with self.subTest(failure=failure, wanted=wanted), patch.object(
                                slots, "write_json", wraps=slots.write_json) as write:
                            with self.assertRaises(ValueError):
                                slots.run("l", "test", wanted, ["unused"], **options)
                            write.assert_not_called()
            with self.fail_read(config, vanish=True):
                self.assertEqual(slots.load_config(), {"cores": [3, 2, 1, 0], "keep_free": 0,
                                                       "priority": "below_normal"})
            self.assertEqual(slots.run("l", "test", 3, ["unused"]), 0)

    def test_config_failure_after_queueing_blocks_claim_marker_and_delay_writes(self):
        folder = slots.slots_dir()
        config = folder / "config.json"
        slots.write_json(config, {"cores": "3-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=4):
            for backfill in (False, True):
                if backfill:
                    self.write("claim-owner", {"id": "owner", "cores": [0]})
                    self.write(f"queue-{1:020d}-{'a' * 32}", ticket("a" * 32, 4, 3600.,
                               config_sha256=slots.config_digest(slots.load_config())))
                own = "b" * 32
                with self.subTest(backfill=backfill), self.fail_read(
                        config, when=lambda: any(folder.glob(f"queue-*-{own}.json"))), \
                        patch.object(slots, "write_json", wraps=slots.write_json) as write, \
                        patch.object(slots, "_set_lending_marker") as marker, \
                        patch.object(slots, "_run_claimed", return_value=0) as worker:
                    with self.assertRaises((slots.NoRoom, ValueError)):
                        slots.run("l", "test", 1 if backfill else 2, ["unused"], shared=not backfill,
                                  claim_id=own, max_seconds=60., on_overdue="demote")
                    self.assertFalse(any(c.args[0].name.startswith(("claim-", "delay-")) for c in write.call_args_list))
                    self.assertFalse(list(folder.glob(f"queue-*-{own}.json")))
                    marker.assert_not_called()
                    worker.assert_not_called()

    def test_damaged_config_fields_refuse_instead_of_dropping_restrictions(self):
        with patch.object(slots, "cpu_total", return_value=4):
            for raw in ({"cores": None}, {"keep_free": None}, {"ci_floor": []}, {"keep_free": 0.5}):
                with self.subTest(raw=raw):
                    slots.write_json(slots.slots_dir() / "config.json", raw)
                    with self.assertRaises(ValueError):
                        slots.load_config()

    def test_failed_config_reread_closes_growth_and_blocks_budget_dependent_resume(self):
        folder = slots.slots_dir()
        config = folder / "config.json"
        slots.write_json(config, {"cores": "7,6,5", "lending": True})
        me = "5" * 32
        claim = folder / f"claim-{me}.json"
        self.write(f"claim-{me}", shared(me, [7], [6, 7]))
        self.write("claim-owner", {"id": "owner", "cores": [5]})
        tree = SharedStepTests.FakeTree([6, 7])
        with patch.object(slots, "cpu_total", return_value=8):
            failures = iter([True])
            with self.subTest(check="growth"), self.fail_read(config, when=lambda: next(failures, False)):
                ok, record = self.step(tree, grow=True)
                self.assertTrue(ok)
                self.assertEqual((tree.cores, record["cores"]), ([7], [7]))
            self.write(f"claim-{me}", shared(me, [7], [6, 7]))
            tree.cores = [6, 7]
            with slots.Mutex(), self.fail_read(config):
                with self.subTest(check="start"):
                    self.assertTrue(slots._budget_wait(me))
                with self.subTest(check="drain"):
                    self.assertTrue(slots._drain_conflict(tree, claim, me, [7], False, True, True))
            with slots.Mutex():
                self.assertFalse(slots._drain_conflict(tree, claim, me, [7], False, True, True))

    def test_submit_rejects_a_damaged_config_before_publishing_a_detached_request(self):
        (slots.slots_dir() / "config.json").write_text("{ torn")
        log = self.tmp_path / "submit.log"
        with patch.object(slots.subprocess, "Popen") as start:
            with self.assertRaises(ValueError):
                slots.submit(["--lane", "l", "--work-id", "test", "--cores", "1"], ["unused"], str(log))
            start.assert_not_called()
            self.assertFalse(log.exists())


class PlacementOptionTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def assert_usage(self, *args, needle):
        proc = cli(*args, "--", sys.executable, "-c", "pass")
        _, err = proc.communicate(timeout=60)
        assert proc.returncode == slots.EXIT_USAGE, err
        assert needle in err, err
        assert not list((self.host / "TESTHOST.slots").glob("queue-*.json"))
        assert not list((self.host / "TESTHOST.slots").glob("claim-*.json"))

    def test_options_that_could_leave_cores_idle_or_break_exclusivity_are_refused_before_any_ticket(self):
        base = ("--lane", "p", "--work-id", "w", "--cores", "1")
        # after the pool-reason transition (see PoolReasonTransitionTests for the window itself)
        late = patch.dict(os.environ, {"HOST_SLOTS_TODAY": "2026-12-01"})
        late.start()
        self.addCleanup(late.stop)
        self.assert_usage("run", *base, "--core-pool", str(CPUS[0]), needle="--pool-reason")
        self.assert_usage("submit", "--log", str(self.tmp_path / "s.log"), *base, "--core-pool", str(CPUS[0]),
                          needle="--pool-reason")
        self.assert_usage("run", *base, "--pool-reason", "timing", needle="only with --core-pool")
        self.assert_usage("run", *base, "--min-cores", "1", needle="only with --shared")
        self.assert_usage("run", *base, "--shared", "--background", needle="ordinary claims")
        assert not (self.tmp_path / "s.log").exists()
        with self.assertRaises(ValueError):
            slots.run("p", "w", 1, ["unused"], core_pool=[CPUS[0]])
        with self.assertRaises(ValueError):
            slots.run("p", "w", 1, ["unused"], shared=True, min_cores=2)
        with self.assertRaises(ValueError):
            slots.run("p", "w", 1, ["unused"], adopted={"pid": 1, "creation": 1})

    def test_the_reason_is_recorded(self):
        seen = []
        with patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                slots.read_json(claim)) or 0):
            slots.run("p", "w", 1, ["unused"], core_pool=[CPUS[0]], pool_reason="timing")
        assert seen[0]["core_pool"] == [CPUS[0]] and seen[0]["core_pool_reason"] == "timing"
        assert seen[0]["cores"] == [CPUS[0]] and "prefer_cores" not in seen[0]
        events = [json.loads(line) for path in (self.host / "TESTHOST.util").glob("events-*.jsonl")
                  for line in path.read_text().splitlines()]
        assert [e["event"] for e in events] == ["admit", "end"] and events[0]["old_rules_room"] is True


def affinity_probe(tmp_path):
    """A script that publishes its pid, then its affinity every 20 ms until its release file exists."""
    return script(tmp_path, "affinity-probe.py",
                  "from pathlib import Path\n"
                  "Path(sys.argv[1] + '.pid').write_text(str(os.getpid()))\n"
                  "while not Path(sys.argv[2]).exists():\n"
                  "    h.write_json(Path(sys.argv[1]), {'affinity': h.current_affinity()})\n"
                  "    time.sleep(0.02)\n")


def other_affinity(tmp_path):
    """A script that records another process's exact affinity at its own start, then holds until released."""
    return script(tmp_path, "other-affinity.py",
                  "from pathlib import Path\n"
                  "pid = int(Path(sys.argv[1]).read_text())\n"
                  "if os.name == 'nt':\n"
                  "    import ctypes\n"
                  "    k = ctypes.WinDLL('kernel32', use_last_error=True)\n"
                  "    k.OpenProcess.restype = ctypes.c_void_p\n"
                  "    hp = k.OpenProcess(0x1000, False, pid)\n"
                  "    a, s = ctypes.c_size_t(0), ctypes.c_size_t(0)\n"
                  "    k.GetProcessAffinityMask(ctypes.c_void_p(hp), ctypes.byref(a), ctypes.byref(s))\n"
                  "    seen = [i for i in range(64) if a.value >> i & 1]\n"
                  "else:\n"
                  "    seen = sorted(os.sched_getaffinity(pid))\n"
                  "h.write_json(Path(sys.argv[2]), {'other': seen, 'mine': h.current_affinity()})\n"
                  "while not Path(sys.argv[3]).exists(): time.sleep(0.02)\n")


class SharedProcessTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def affinity(self, path):
        record = slots.read_json(path)
        return None if record is None else record["affinity"]

    def shared_claim(self):
        return next(c for c in slots.status()["claims"] if c["lane"] == "s")

    @needs_two
    def test_a_shared_claim_lends_narrows_before_the_borrower_starts_and_grows_back(self):
        os.environ[slots.GROW_ENV] = "0.2"
        self.addCleanup(os.environ.pop, slots.GROW_ENV, None)
        seen, release = self.tmp_path / "shared-affinity.json", self.tmp_path / "shared-release"
        report, borrow_release = self.tmp_path / "borrower.json", self.tmp_path / "borrower-release"
        build = cli("run", "--shared", "--cores", str(len(CPUS)), "--lane", "s", "--work-id", "build", "--",
                    sys.executable, affinity_probe(self.tmp_path), str(seen), str(release))
        borrower = None
        try:
            assert wait_for(lambda: self.affinity(seen) == sorted(CPUS)), self.affinity(seen)
            claim = self.shared_claim()
            assert claim["guaranteed"] == [max(CPUS)] and claim["cores"] == sorted(CPUS)
            borrower = cli("run", "--lane", "o", "--work-id", "w", "--cores", str(len(CPUS) - 1), "--",
                           sys.executable, other_affinity(self.tmp_path), str(seen) + ".pid", str(report),
                           str(borrow_release))
            assert wait_for(report.exists, timeout=30)
            at_start = slots.read_json(report)
            # the lender's whole process had narrowed to its guarantee before the borrower's command started
            assert at_start["other"] == [max(CPUS)], at_start
            assert not set(at_start["other"]) & set(at_start["mine"])
            assert self.shared_claim()["cores"] == [max(CPUS)]
            borrow_release.write_text("go")
            assert borrower.wait(timeout=60) == 0
            assert wait_for(lambda: self.affinity(seen) == sorted(CPUS), timeout=30), self.affinity(seen)
        finally:
            borrow_release.write_text("go")
            release.write_text("go")
            if borrower is not None:
                borrower.wait(timeout=60)
            _, errors = build.communicate(timeout=60)
            assert build.returncode == 0, errors

    @needs_two
    def test_timed_work_proceeds_once_a_shared_claim_narrows_off_its_cores(self):
        seen, release = self.tmp_path / "shared-affinity.json", self.tmp_path / "shared-release"
        report, timed_release = self.tmp_path / "timed.json", self.tmp_path / "timed-release"
        build = cli("run", "--shared", "--cores", str(len(CPUS)), "--lane", "s", "--work-id", "build", "--",
                    sys.executable, affinity_probe(self.tmp_path), str(seen), str(release))
        try:
            assert wait_for(lambda: self.affinity(seen) == sorted(CPUS))
            lock(self.host)
            timed_release.write_text("go")
            proc = cli("timed", "--cores", str(min(CPUS)), "--", sys.executable, other_affinity(self.tmp_path),
                       str(seen) + ".pid", str(report), str(timed_release),
                       env=dict(os.environ, **{slots.TOKEN_ENV: TOKEN}))
            out, err = proc.communicate(timeout=60)
            assert proc.returncode == 0, err
            at_start = slots.read_json(report)
            assert min(CPUS) not in at_start["other"] and at_start["mine"] == [min(CPUS)], at_start
            # the held lock without a declaration reserves the whole host again
            assert wait_for(lambda: self.shared_claim()["state"] == "suspended")
            (self.host / "TESTHOST.lock").unlink()
            assert wait_for(lambda: self.shared_claim()["state"] == "running")
        finally:
            (self.host / "TESTHOST.lock").unlink(missing_ok=True)
            release.write_text("go")
            assert build.wait(timeout=60) == 0


def sample(state, i, busy, claims=(), tickets=(), config=None, timed=FREE, interval=30.0, mono=None):
    """Watcher sample i (every `interval` seconds) with each CPU busy at a steady fraction since time 0."""
    mono = (i + 1) * interval if mono is None else mono
    counters = {cpu: (int(b * mono * 1000), int(mono * 1000)) for cpu, b in busy.items()}
    wall = (datetime(2026, 10, 31, tzinfo=timezone.utc) + timedelta(seconds=mono)).isoformat(timespec="milliseconds")
    return slots.watch_tick(state, counters, mono, wall, config or config8(), timed, list(claims), list(tickets),
                            interval=interval)


class WatcherTests(unittest.TestCase):
    """The watcher's sample function on synthetic counters."""

    def tick(self, *args, **kwargs):
        return sample(*args, **kwargs)

    def test_a_build_with_one_busy_core_of_eight_is_flagged_once_after_ten_minutes(self):
        # review v1 #7: aggregate busy over the held cores, not every core under the threshold
        claim = {"id": "b", "lane": "L", "work_id": "build", "cores": list(range(8)), "state": "running"}
        busy = {cpu: (1.0 if cpu == 7 else 0.0) for cpu in range(8)}
        state, nudged_at = {}, []
        for i in range(25):
            state, lines, nudges = self.tick(state, i, busy, [claim])
            nudged_at += [i for n in nudges if n["kind"] == "low_use"]
        assert nudged_at == [20], nudged_at       # first measured at 60 s, its run starts at 30 s, 600 s later
        assert state["flags"][0]["busy_cores"] == 1.0 and "--shared" in state["flags"][0]["detail"]
        half = {cpu: 0.5 for cpu in range(8)}
        state = {}
        for i in range(25):
            state, _, nudges = self.tick(state, i, half, [claim])
            assert not nudges

    def test_shared_and_background_claims_are_judged_by_what_they_hold(self):
        lender = shared("s", [7], [7, 6, 5], lane="L", work_id="build")
        background = {"id": "c", "lane": "ci", "work_id": "ci", "cores": [0], "background": True, "state": "running"}
        busy = {cpu: (1.0 if cpu == 7 else 0.0) for cpu in range(8)}
        state = {}
        for i in range(25):
            state, _, nudges = self.tick(state, i, busy, [lender, background])
            assert not nudges   # the guarantee is busy; lent and background cores are never flagged

    def test_a_queued_ticket_beside_unclaimed_cores_is_flagged_with_its_cause(self):
        claims = [{"id": "x", "lane": "o", "work_id": "o", "cores": [0], "state": "running"}]
        pooled = {**ticket("t" * 32, 2, None, core_pool=[0, 1]), "lane": "bench", "work_id": "b",
                  "core_pool_reason": "timing"}
        busy = {cpu: 1.0 for cpu in range(8)}
        state, flagged = {}, []
        for i in range(4):
            state, lines, nudges = self.tick(state, i, busy, claims, [pooled])
            flagged += [(i, n["cause"]) for n in nudges if n["kind"] == "queued_idle"]
        assert flagged == [(2, "pool")], flagged
        assert lines[0]["queue"][0]["cause"] == "pool"
        assert "reason timing" in state["flags"][0]["detail"]

    def test_queue_causes_follow_the_admission_view(self):
        config = config8(keep_free=2)
        claims = [{"cores": [7, 6, 5, 4]}]
        head = ticket("h", 3, None)
        assert slots.queue_cause(config, FREE, claims, [head], head) == "keep_free"
        small, plain = ticket("s", 1), ticket("p", 1, None)
        assert slots.queue_cause(config, FREE, claims, [head, small, plain], small) == "head_of_line"
        assert slots.queue_cause(config, FREE, claims, [head, small, plain], plain) == "no_max_seconds"
        timed = {"held": True, "cores": [3, 2]}
        assert slots.queue_cause(config8(), timed, claims, [head], head) == "timed"
        assert slots.queue_cause(config8(), FREE, [{"cores": list(range(7))}], [head], head) == "too_few_free"
        assert slots.queue_cause(config8(), FREE, [], [head], head) == "starting"

    def test_gaps_and_reboots_measure_nothing_and_restart_low_use_runs(self):
        claim = {"id": "b", "lane": "L", "work_id": "build", "cores": list(range(8)), "state": "running"}
        idle = {cpu: 0.0 for cpu in range(8)}
        state = {}
        for i in range(10):
            state, lines, _ = self.tick(state, i, idle, [claim])
        assert lines[0]["dt"] == 30.0 and "b" in state["low"]
        state, lines, _ = self.tick(state, 0, idle, [claim], mono=10 * 30.0 + 91)   # more than 3 intervals
        assert lines[0]["dt"] is None and "capacity_cs" not in lines[0] and state["low"] == {}
        state, lines, _ = self.tick(state, 0, idle, [claim], mono=5.0)               # monotonic went back
        assert lines[0]["dt"] is None and state["low"] == {}

    def test_holder_kinds_take_the_first_match(self):
        config = {"cores": [3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        claims = [shared("s", [3], [3, 2, 1]), {"cores": [1], "background": True}, {"cores": [0]}]
        assert slots.holders(config, {"held": True, "cores": [0]}, claims) == {
            3: "guaranteed", 2: "lent", 1: "lent", 0: "timed"}
        assert slots.holders(config, FREE, [{"cores": [2]}, {"cores": [2, 1], "background": True}]) == {
            3: "unclaimed", 2: "held", 1: "background", 0: "unclaimed"}

    def test_capacity_and_eligible_idle_match_admission_and_conserve(self):
        # review v2 #7: four CPUs, keep_free 1, one timed CPU: available() hands out three
        config = CONFIG4
        idle = {cpu: 0.0 for cpu in range(4)}
        state, _, _ = self.tick({}, 0, idle, config=config, timed={"held": True, "cores": [3]})
        _, lines, _ = self.tick(state, 1, idle, config=config, timed={"held": True, "cores": [3]})
        assert lines[0]["capacity_cs"] == 90.0
        state, _, _ = self.tick({}, 0, idle, config=config, timed={"held": True, "cores": None})
        _, lines, _ = self.tick(state, 1, idle, config=config, timed={"held": True, "cores": None})
        assert lines[0]["capacity_cs"] == 0.0 and lines[0]["idle_cs"] == 0.0
        # two tickets: a pooled one on CPU 0 and an open one; idle is shared out without double counting
        config = {"cores": [3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}
        tickets = [ticket("a", 2, None, core_pool=[0]), ticket("b", 2, None)]
        claims = [{"id": "x", "cores": [3, 2, 1, 0], "state": "running"}]
        state, _, _ = self.tick({}, 0, idle, claims, tickets, config=config)
        _, lines, _ = self.tick(state, 1, idle, claims, tickets, config=config)
        line = lines[0]
        assert line["idle_cs"] == 120.0 and line["coincident_idle_cs"] == 120.0
        assert line["eligible_idle_cs"] == 90.0          # a may use CPU 0 only, b takes two more
        assert sum(line["eligible_idle_by_cause"].values()) == line["eligible_idle_cs"]

    def test_claim_ends_are_logged_with_their_busy_cores(self):
        claim = {"id": "b", "lane": "L", "work_id": "build", "cores": [7, 6], "state": "running"}
        busy = {7: 1.0, 6: 0.5, **{cpu: 0.0 for cpu in range(6)}}
        state = {}
        for i in range(3):
            state, _, _ = self.tick(state, i, busy, [claim])
        _, lines, _ = self.tick(state, 3, busy, [])
        end = [line for line in lines if line["event"] == "claim_end"][0]
        assert end["id"] == "b" and end["mean_busy_cores"] == 1.5 and end["mean_held_cores"] == 2.0


class WatcherProcessTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def test_a_bad_config_is_logged_and_never_stops_a_long_watch(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "999"})
        assert slots.watch(once=True) == slots.EXIT_REFUSED
        rows = [json.loads(line) for path in (self.host / "TESTHOST.util").glob("util-*.jsonl")
                for line in path.read_text().splitlines()]
        assert [row["event"] for row in rows] == ["error"] and "999" in rows[0]["error"]
        with patch.object(slots.time, "sleep", side_effect=[None, StopIteration]):
            with self.assertRaises(StopIteration):
                slots.watch(interval=1.0)

    def test_watch_status_events_and_report(self):
        proc = cli("run", "--shared", "--cores", "1", "--lane", "r", "--work-id", "w", "--",
                   sys.executable, "-c", "pass")
        assert proc.wait(timeout=60) == 0
        for _ in range(2):
            proc = cli("watch", "--once")
            out, err = proc.communicate(timeout=60)
            assert proc.returncode == 0, err
        watch = slots.status()["watch"]
        assert watch is not None and watch["stale"] is False and watch["flags"] == []
        folder = self.host / "TESTHOST.util"
        samples = [json.loads(line) for path in folder.glob("util-*.jsonl") for line in path.read_text().splitlines()]
        assert [s["dt"] is None for s in samples] == [True, False]
        proc = cli("watch-report")
        out, err = proc.communicate(timeout=60)
        assert proc.returncode == 0, err
        report = json.loads(out)
        assert report["admits"] == report["starts"] == report["ends"] == 1 and report["censored_admits"] == 0
        assert report["samples"] == 1 and report["events_are_lower_bounds"] is True
        assert report["handoff_seconds_max"] is not None and report["handoff_seconds_max"] >= 0


def e2657b8c_engine():
    """The deployed backfill engine before shared claims (mtg-kernel e2657b8c), loaded from git, or None when the
    checkout lacks that commit (a shallow CI clone)."""
    try:
        source = subprocess.run(["git", "-C", str(TOOLS), "show", "e2657b8c:python/tools/host_slots_v1.py"],
                                capture_output=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if source.returncode != 0:
        return None
    folder = Path(tempfile.mkdtemp(prefix="hs-e2657b8c-"))
    (folder / "host_slots_e2657b8c.py").write_bytes(source.stdout)
    import importlib.util
    spec = importlib.util.spec_from_file_location("host_slots_e2657b8c", folder / "host_slots_e2657b8c.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class LendingMarkerTests(unittest.TestCase):
    """While anything is lent, a deliberately unreadable delay file stops every backfill engine."""
    setUp = HostSlotsTests.setUp

    def write(self, name, record):
        pid, creation = slots.self_identity()
        slots.write_json(self.host / f"TESTHOST.slots/{name}.json", {"pid": pid, "creation_time": creation, **record})

    def test_the_marker_is_unreadable_to_older_engines_and_skipped_by_this_one(self):
        self.write(f"claim-{'5' * 32}", shared("5" * 32, [CPUS[-1]], [CPUS[-1]]))
        with slots.Mutex():
            slots._set_lending_marker("5" * 32, True)
            snap = slots._snapshot()
        assert slots.read_json(slots._marker_path("5" * 32)) is None and slots._marker_path("5" * 32).exists()
        assert snap["unreadable"] == set() and not any(n.startswith("delay-") for n in snap["names"])
        (self.host / f"TESTHOST.slots/claim-{'5' * 32}.json").unlink()
        with slots.Mutex():
            slots._snapshot()            # its claim is gone: the marker goes too
        assert not slots._marker_path("5" * 32).exists()

    def test_an_old_head_and_old_backfiller_never_pass_a_new_lender(self):
        # review v3 #1: four CPUs, S guarantees 0 and lends 1 and 2, an old three-core head, an old one-core backfill
        old = e2657b8c_engine()
        if old is None:
            self.skipTest("mtg-kernel e2657b8c is not in this checkout")
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "0-3", "lending": True})
        with patch.object(slots, "cpu_total", return_value=4), patch.object(old, "cpu_total", return_value=4):
            config = old.load_config()
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [0], [0, 1, 2]))
            with slots.Mutex():
                slots._set_lending_marker("5" * 32, True)
            self.write(f"queue-00000000000000000001-{'6' * 32}", {
                "schema": slots.SCHEMA, "id": "6" * 32, "lane": "l", "work_id": "head", "cores_wanted": 3,
                "background": False, "config_sha256": old.config_digest(config)})
            ran = []
            with patch.object(old, "_run_claimed", side_effect=lambda *a, **k: ran.append(a[1]) or 0):
                with self.assertRaises(old.NoRoom):
                    old.run("l", "small", 1, ["unused"], max_seconds=99999.0)
                assert ran == []
                # the same host without the marker: the old engine proves a zero-delay backfill on 3, which the
                # lender's later give-back would turn into a delay for the head
                slots._marker_path("5" * 32).unlink()
                assert old.run("l", "small", 1, ["unused"], max_seconds=99999.0) == 0
                assert ran == [[3]]

    def test_growth_creates_the_marker_first_and_narrowing_removes_it_last(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        events = []
        real_marker, real_update = slots._set_lending_marker, slots._update_claim_locked

        def marker(cid, on):
            events.append(("marker", on))
            real_marker(cid, on)

        def update(path, **fields):
            events.append(("publish", fields.get("cores")))
            return real_update(path, **fields)

        with patch.object(slots, "cpu_total", return_value=8), patch.object(slots, "_set_lending_marker", marker), \
                patch.object(slots, "_update_claim_locked", update):
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [7], [7]))
            tree = SharedStepTests.FakeTree([7])
            claim = self.host / "TESTHOST.slots" / f"claim-{'5' * 32}.json"
            share = {"guaranteed": [7], "max_cores": 2, "pool": None}
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=True)
            assert events == [("publish", [7]), ("marker", True), ("publish", [6, 7])] and slots._marker_path("5" * 32).exists()
            self.write(f"queue-00000000000000000001-{'6' * 32}", {"id": "6" * 32, "cores_wanted": 1})
            events.clear()
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=True)
            assert events == [("publish", [7]), ("marker", False)] and not slots._marker_path("5" * 32).exists()


class WatcherBoundTests(unittest.TestCase):
    """0 <= eligible idle <= idle <= capacity, whatever the reserve, timed holds and claims."""

    def test_a_fully_busy_reserved_host_reports_no_idle(self):
        # review v3 #3
        state, _, _ = sample({}, 0, {c: 1.0 for c in range(4)}, config=CONFIG4)
        _, lines, _ = sample(state, 1, {c: 1.0 for c in range(4)}, config=CONFIG4)
        assert lines[0]["idle_cs"] == 0.0 and lines[0]["capacity_cs"] == 90.0

    def test_the_bounds_hold_over_many_hosts(self):
        import random
        rng = random.Random(7)
        for _ in range(300):
            n = rng.randint(1, 8)
            config = {"cores": list(range(n)), "keep_free": rng.randint(0, n - 1), "priority": "below_normal"}
            timed = rng.choice([FREE, {"held": True, "cores": None},
                                {"held": True, "cores": rng.sample(range(n), rng.randint(1, n))}])
            claims = []
            for i in range(rng.randint(0, 3)):
                cores = rng.sample(range(n), rng.randint(1, n))
                claims.append(rng.choice([{"id": str(i), "cores": cores, "state": "running"},
                                          {"id": str(i), "cores": cores, "background": True, "state": "running"},
                                          shared(str(i), cores[:1], cores)]))
            tickets = [ticket(f"t{i}", rng.randint(1, n), None) for i in range(rng.randint(0, 2))]
            busy = {c: rng.random() for c in range(n)}
            state, _, _ = sample({}, 0, busy, claims, tickets, config=config, timed=timed)
            _, lines, _ = sample(state, 1, busy, claims, tickets, config=config, timed=timed)
            line = lines[0]
            eps = 1e-6 + 0.002 * n
            assert -eps <= line["eligible_idle_cs"] <= line["idle_cs"] + eps <= line["capacity_cs"] + 2 * eps, line
            assert abs(sum(line["eligible_idle_by_cause"].values()) - line["eligible_idle_cs"]) <= eps


FLOOR8 = {"cores": [7, 6, 5, 4, 3, 2, 1, 0], "keep_free": 0, "priority": "below_normal", "ci_floor": 2}


class CiFloorTests(unittest.TestCase):
    """The CI floor: the last ci_floor cores in preference order, for background (CI) claims only."""

    def test_only_ci_may_take_the_floor_and_ci_tries_it_first(self):
        assert slots.ci_floor_cores(FLOOR8) == [1, 0] and slots.ci_floor_cores(config8()) == []
        assert slots.available(FLOOR8, FREE, [], background=False) == [7, 6, 5, 4, 3, 2]
        assert slots.available(FLOOR8, FREE, [{"cores": [7, 6, 5, 4, 3, 2]}], background=False) == []
        assert slots.available(FLOOR8, FREE, []) == [1, 0, 7, 6, 5, 4, 3, 2]
        # CI may also use other free cores once the floor is taken
        assert slots.available(FLOOR8, FREE, [{"cores": [1, 0], "background": True}]) == [7, 6, 5, 4, 3, 2]
        # ordinary work still reclaims CI cores outside the floor, never inside it
        ci = [{"cores": [1, 0, 7], "background": True}]
        assert slots.available(FLOOR8, FREE, ci, background=False) == [7, 6, 5, 4, 3, 2]

    def test_backfills_and_shared_growth_never_take_the_floor(self):
        assert slots.available(FLOOR8, FREE, [], ci=False) == [7, 6, 5, 4, 3, 2]
        assert slots.unclaimed(FLOOR8, FREE, [{"cores": [7, 6]}]) == [5, 4, 3, 2]
        claims = [{"id": "c", "cores": [7, 6, 5, 4, 3]}]
        head = ticket("head", 3, None)
        assert admits(FLOOR8, FREE, claims, [head, ticket("t", 1)], "t") == [2]
        assert admits(FLOOR8, FREE, claims, [head, ticket("t", 2)], "t") is None

    def test_an_ordinary_request_larger_than_the_rest_is_refused(self):
        root = Path(tempfile.mkdtemp(prefix="hs-floor-"))
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        with patch.dict(os.environ, {slots.ROOT_ENV: str(root), slots.HOST_ENV: "T"}),                 patch.object(slots, "cpu_total", return_value=4):
            (root / "T.slots").mkdir()
            slots.write_json(root / "T.slots/config.json", {"cores": "3-0", "ci_floor": 1})
            with self.assertRaisesRegex(ValueError, "hands out 1 to 3 to work other than CI"):
                slots.run("p", "w", 4, ["unused"])
            with patch.object(slots, "_run_claimed", return_value=0), patch.object(slots, "_run_adopted",
                                                                                     return_value=0):
                assert slots.run("ci", "w", 4, ["unused"], background=True) == 0

    def test_keep_free_stays_separate_from_the_floor(self):
        config = {**FLOOR8, "keep_free": 1}
        assert slots.available(config, FREE, [], background=False) == [7, 6, 5, 4, 3]
        assert slots.available(config, FREE, []) == [1, 0, 7, 6, 5, 4, 3]

    def test_config_digest_is_unchanged_without_a_floor_and_bad_floors_are_refused(self):
        root = Path(tempfile.mkdtemp(prefix="hs-floor-"))
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        with patch.dict(os.environ, {slots.ROOT_ENV: str(root), slots.HOST_ENV: "T"}), \
                patch.object(slots, "cpu_total", return_value=4):
            (root / "T.slots").mkdir()
            for raw, expect in (({"cores": "3-0"}, {"cores": [3, 2, 1, 0], "keep_free": 0, "priority": "below_normal"}),
                                ({"cores": "3-0", "ci_floor": 0}, {"cores": [3, 2, 1, 0], "keep_free": 0,
                                                                   "priority": "below_normal"}),
                                ({"cores": "3-0", "ci_floor": 2}, {"cores": [3, 2, 1, 0], "keep_free": 0,
                                                                   "priority": "below_normal", "ci_floor": 2})):
                slots.write_json(root / "T.slots/config.json", raw)
                assert slots.load_config() == expect
            for bad in ({"ci_floor": 4}, {"ci_floor": 2, "keep_free": 2}, {"ci_floor": -1}):
                slots.write_json(root / "T.slots/config.json", {"cores": "3-0", **bad})
                with self.assertRaises(ValueError):
                    slots.load_config()

    def test_the_watcher_names_the_floor(self):
        assert slots.holders(FLOOR8, FREE, [{"cores": [1], "background": True}])[0] == "ci_floor"
        assert slots.holders(FLOOR8, FREE, [{"cores": [1], "background": True}])[1] == "background"
        claims = [{"cores": [7, 6, 5, 4, 3, 2]}]
        head = ticket("h", 1, None)
        assert slots.queue_cause(FLOOR8, FREE, claims, [head], head) == "ci_floor"
        assert slots.old_rules_room(FLOOR8, FREE, claims, {"background": False}, 2, None)


class OverdueTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def test_the_overdue_action_needs_a_limit_and_is_recorded(self):
        with self.assertRaises(ValueError):
            slots.run("p", "w", 1, ["unused"], on_overdue="kill")
        with self.assertRaises(ValueError):
            slots.run("p", "w", 1, ["unused"], max_seconds=5.0, on_overdue="later")
        proc = cli("run", "--lane", "p", "--work-id", "w", "--cores", "1", "--on-overdue", "flag", "--",
                   sys.executable, "-c", "pass")
        _, err = proc.communicate(timeout=60)
        assert proc.returncode == slots.EXIT_USAGE and "--max-seconds" in err, err
        seen = []
        with patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                (slots.read_json(claim), k["overdue"])) or 0):
            slots.run("p", "w", 1, ["unused"], max_seconds=30.0)
        record, limit = seen[0]
        assert record["on_overdue"] == "flag" and record["max_seconds"] == 30.0   # enforcement is opt-in
        assert limit == {"deadline_mono": record["deadline_mono"], "action": "flag"}

    def test_a_flagging_request_may_not_delay_a_head(self):
        window = None
        head = {**ticket("h" * 32, 4, 3600.0), "config_sha256": slots.config_digest(config8())}
        for action, admitted in (("demote", True), ("flag", False)):
            claims = [{"id": "c", "cores": [7, 6, 5, 4], "max_seconds": 60.0, "deadline_mono": 1e12},
                      {"id": "d", "cores": [3, 2, 1]}]
            small = {**ticket("s", 1, 120.0, backfill_policy=slots.BACKFILL_POLICY), "on_overdue": action}
            got = slots.backfill_admission(config8(), FREE, claims, [head, small], "s", 1000.0, window)
            assert (got is not None) == admitted, (action, got)

    def overdue_run(self, action, seconds="1"):
        count = self.tmp_path / f"count-{action}"
        ticker = script(self.tmp_path, f"tick-{action}.py", "n = 0\nwhile True:\n    n += 1\n"
                        "    open(sys.argv[1], 'w').write(str(n))\n    time.sleep(0.02)\n")
        args = ["run", "--lane", "o", "--work-id", action, "--cores", "1", "--max-seconds", seconds]
        if action != "flag":           # flag is the default
            args += ["--on-overdue", action]
        return cli(*args, "--", sys.executable, ticker, str(count)), count

    def claim(self, work_id):
        return next((c for c in slots.status()["claims"] if c["work_id"] == work_id), None)

    @needs_two
    def test_an_overdue_claim_demotes_itself_and_yields_like_ci(self):
        proc, count = self.overdue_run("demote")
        foreground = None
        release, active = self.tmp_path / "release", self.tmp_path / "active"
        hold = script(self.tmp_path, "hold.py", "from pathlib import Path\nPath(sys.argv[1]).write_text('up')\n"
                      "while not Path(sys.argv[2]).exists(): time.sleep(0.02)\n")
        try:
            assert wait_for(lambda: (self.claim("demote") or {}).get("overdue") is True, timeout=30)
            claim = self.claim("demote")
            assert claim["background"] is True and claim["overdue_action"] == "demote"
            assert wait_for(lambda: counter(count) > 0)
            foreground = cli("run", "--lane", "b", "--work-id", "b", "--cores", str(len(CPUS)), "--",
                             sys.executable, hold, str(active), str(release))
            assert wait_for(active.exists, timeout=30)
            assert self.claim("demote")["state"] == "suspended"
            frozen = counter(count)
            time.sleep(0.3)
            assert counter(count) == frozen
            release.write_text("go")
            assert foreground.wait(timeout=60) == 0
            assert wait_for(lambda: counter(count) > frozen + 3)
        finally:
            release.write_text("go")
            if foreground is not None:
                foreground.wait(timeout=60)
            proc.terminate()
            proc.wait(timeout=60)

    def test_kill_ends_only_its_own_tree_and_flag_only_marks(self):
        killed, _ = self.overdue_run("kill")
        out, err = killed.communicate(timeout=60)
        assert killed.returncode != 0 and json.loads(out.splitlines()[-1])["exit_code"] != 0, out + err
        events = [json.loads(line) for path in (self.host / "TESTHOST.util").glob("events-*.jsonl")
                  for line in path.read_text().splitlines()]
        assert [e["action"] for e in events if e["event"] == "overdue"] == ["kill"]
        flagged, count = self.overdue_run("flag")
        try:
            assert wait_for(lambda: (self.claim("flag") or {}).get("overdue") is True, timeout=30)
            claim = self.claim("flag")
            assert claim["background"] is False and claim["state"] == "running" and flagged.poll() is None
            before = counter(count)
            assert wait_for(lambda: counter(count) > before + 3)
        finally:
            flagged.terminate()
            flagged.wait(timeout=60)


def engine_at(commit, name):
    """A deployed backfill engine loaded from git, or None when the checkout lacks that commit."""
    try:
        source = subprocess.run(["git", "-C", str(TOOLS), "show", f"{commit}:python/tools/host_slots_v1.py"],
                                capture_output=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if source.returncode != 0:
        return None
    folder = Path(tempfile.mkdtemp(prefix=f"hs-{commit}-"))
    (folder / f"{name}.py").write_bytes(source.stdout)
    import importlib.util
    spec = importlib.util.spec_from_file_location(name, folder / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class LendingGateTests(unittest.TestCase):
    """review v4 (Fable) #1: the #407 engine ignores the lending marker, so lending is gated per host."""
    setUp = HostSlotsTests.setUp

    def write(self, name, record):
        pid, creation = slots.self_identity()
        slots.write_json(self.host / f"TESTHOST.slots/{name}.json", {"pid": pid, "creation_time": creation, **record})

    def test_the_407_engine_backfills_past_the_marker_so_shared_claims_need_the_host_gate(self):
        old = engine_at("05fd27807", "host_slots_05fd27807")
        if old is None:
            self.skipTest("mtg-kernel 05fd27807 is not in this checkout")
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "0-3"})
        with patch.object(slots, "cpu_total", return_value=4), patch.object(old, "cpu_total", return_value=4):
            # Without "lending": true, no shared claim can exist on this host, so S below could never be made.
            with self.assertRaisesRegex(ValueError, "shared claims are off"):
                slots.run("l", "build", 3, ["unused"], shared=True)
            proc = cli("run", "--shared", "--lane", "l", "--work-id", "b", "--cores", "2", "--",
                       sys.executable, "-c", "pass")
            _, err = proc.communicate(timeout=60)
            assert proc.returncode == slots.EXIT_USAGE and "lending" in err, err
            assert not list((self.host / "TESTHOST.slots").glob("queue-*.json"))
            # Had it existed: S guarantees 0 and lends 1 and 2 with its marker, an old head wants 3 cores.
            config = old.load_config()
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [0], [0, 1, 2]))
            with slots.Mutex():
                slots._set_lending_marker("5" * 32, True)
            self.write(f"queue-00000000000000000001-{'6' * 32}", {
                "schema": slots.SCHEMA, "id": "6" * 32, "lane": "l", "work_id": "head", "cores_wanted": 3,
                "background": False, "config_sha256": old.config_digest(config)})
            ran = []
            with patch.object(old, "_run_claimed", side_effect=lambda *a, **k: ran.append(a[1]) or 0):
                assert old.run("l", "small", 1, ["unused"], max_seconds=99999.0) == 0
            assert ran == [[3]]   # the #407 engine proves a backfill the lender's give-back turns into a delay

    def test_lenders_close_while_an_older_engine_shows_itself(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=8):
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [7], [7, 6]))
            claim = self.host / "TESTHOST.slots" / f"claim-{'5' * 32}.json"
            share = {"guaranteed": [7], "max_cores": 4, "pool": None}
            # a live #407 backfill (no deadline_mono): give everything back, do not grow, even with no queue
            self.write(f"claim-{'7' * 32}", {"id": "7" * 32, "cores": [0], "backfill": True, "max_seconds": 60.0,
                                             "deadline_at": "2026-10-31T00:00:00+00:00", "state": "running"})
            tree = SharedStepTests.FakeTree([7, 6])
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=True)
            assert tree.cores == [7] and slots.read_json(claim)["cores"] == [7]
            (self.host / f"TESTHOST.slots/claim-{'7' * 32}.json").unlink()
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=True)
            assert tree.cores == [4, 5, 6, 7]
            # lending switched off in the config: everything goes back again
            slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0"})
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=True)
            assert tree.cores == [7] and not slots._marker_path("5" * 32).exists()
        assert slots.legacy_backfill_engine([{"max_seconds": 5.0}], [])
        assert not slots.legacy_backfill_engine([{"max_seconds": 5.0, "backfill_policy": 2}, {"cores_wanted": 1}], [])


class PublishFailureTests(unittest.TestCase):
    """review v4 (Fable) #3: a publication that did not reach the disk never widens a job or drops a marker."""
    setUp = HostSlotsTests.setUp

    def write(self, name, record):
        pid, creation = slots.self_identity()
        slots.write_json(self.host / f"TESTHOST.slots/{name}.json", {"pid": pid, "creation_time": creation, **record})

    def test_growth_without_a_confirmed_publish_never_widens(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=8):
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [7], [7]))
            claim = self.host / "TESTHOST.slots" / f"claim-{'5' * 32}.json"
            tree = SharedStepTests.FakeTree([7])
            real_read = slots.read_json
            with slots.Mutex():
                with patch.object(slots, "read_json", side_effect=lambda path: None if path == claim else real_read(path)):
                    assert not slots._share_step(tree, claim, "5" * 32, {"guaranteed": [7], "max_cores": 4, "pool": None},
                                      grow=True)
            assert tree.cores == [7] and tree.calls == [] and real_read(claim)["cores"] == [7]

    def test_a_narrowing_whose_publish_fails_suspends_and_keeps_the_marker(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        with patch.object(slots, "cpu_total", return_value=8):
            self.write(f"claim-{'5' * 32}", shared("5" * 32, [7], [7, 6, 5]))
            self.write(f"queue-00000000000000000001-{'6' * 32}", {"id": "6" * 32, "cores_wanted": 1})
            claim = self.host / "TESTHOST.slots" / f"claim-{'5' * 32}.json"
            with slots.Mutex():
                slots._set_lending_marker("5" * 32, True)
            tree = SharedStepTests.FakeTree([7, 6, 5])
            with slots.Mutex():
                with patch.object(slots, "write_json", side_effect=OSError("disk full")):
                    ok = slots._share_step(tree, claim, "5" * 32, {"guaranteed": [7], "max_cores": 3, "pool": None},
                                           grow=False)
            assert ok is False                                   # the caller suspends the tree
            assert slots.read_json(claim)["cores"] == [7, 6, 5]  # the record still lends ...
            assert slots._marker_path("5" * 32).exists()         # ... so the marker stays
            with slots.Mutex():                                  # once the publish works, both settle
                assert slots._share_step(tree, claim, "5" * 32, {"guaranteed": [7], "max_cores": 3, "pool": None},
                                         grow=False)
            assert slots.read_json(claim)["cores"] == [7] and not slots._marker_path("5" * 32).exists()

    def test_update_reports_whether_the_fields_reached_the_disk(self):
        claim = self.host / "TESTHOST.slots" / "claim-x.json"
        assert slots._update_claim_locked(claim, cores=[1]) is False          # no record
        slots.write_json(claim, {"cores": [1, 2]})
        assert slots._update_claim_locked(claim, cores=[1]) is True and slots.read_json(claim)["cores"] == [1]
        with patch.object(slots, "write_json", side_effect=OSError("denied")):
            assert slots._update_claim_locked(claim, cores=[2]) is False


class BusyFileTests(unittest.TestCase):
    """On Windows a file that another process has open can be neither replaced nor read."""
    setUp = HostSlotsTests.setUp

    def held_open(self, busy):
        """A file whose other user has it open whenever busy(milliseconds) says so. Time passes only in sleep(),
        and the pauses are the same in every run."""
        path, clock, replace, read = self.tmp_path / "held.json", [0.0], os.replace, slots.read_shared

        def guarded(call):
            def tried(*args):
                if busy(round(clock[0] * 1000)):
                    raise PermissionError("open elsewhere")
                return call(*args)
            return tried

        def sleep(seconds):
            clock[0] += seconds
        for patcher in (patch.object(slots, "_PAUSES", random.Random(1)), patch.object(slots.time, "sleep", sleep),
                        patch.object(slots.os, "replace", guarded(replace)),
                        patch.object(slots, "read_shared", guarded(read))):
            patcher.start()
            self.addCleanup(patcher.stop)
        return path, clock

    def test_a_file_gets_through_while_another_process_polls_it_every_50_ms(self):
        # Tries exactly 50 ms apart would always meet the other process.
        path, clock = self.held_open(lambda now: now % 50 < 20)
        numbers = random.getstate()
        slots.write_json(path, {"cores": [1]})
        self.assertGreater(clock[0], 0)
        clock[0] = 10.0
        self.assertEqual(slots.read_json(path), {"cores": [1]})
        self.assertGreater(clock[0], 10.0)
        self.assertEqual(random.getstate(), numbers)  # a program that imports the tool keeps its random numbers

    def test_a_file_that_stays_open_elsewhere_ends_the_tries_after_a_second(self):
        path, clock = self.held_open(lambda now: True)
        with self.assertRaises(PermissionError):
            slots.write_json(path, {"cores": [1]})
        self.assertEqual(list(self.tmp_path.glob("*held.json*")), [])
        written = clock[0]
        self.assertIsNone(slots.read_json(path))
        for waited in (written, clock[0] - written):
            self.assertGreater(waited, 0.99)
            self.assertLess(waited, 1.06)


class SmallFixTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def test_a_shared_command_sees_only_its_guarantee_and_naive_report_times_are_utc(self):
        out = cli("run", "--shared", "--cores", str(len(CPUS)), "--lane", "s", "--work-id", "env", "--",
                  sys.executable, "-c", "import os; print(os.environ['HOST_SLOTS_CORES'])")
        stdout, err = out.communicate(timeout=60)
        assert out.returncode == 0, err
        assert stdout.splitlines()[1] == str(max(CPUS))
        assert slots.watch_report("2026-10-31T00:00:00")["since"] == "2026-10-31T00:00:00"

    def test_status_removes_a_killed_lenders_marker(self):
        with slots.Mutex():
            slots._set_lending_marker("9" * 32, True)
        slots.status()
        assert not slots._marker_path("9" * 32).exists()


class FlagTicketTests(unittest.TestCase):
    """review v6 (Fable) #6: a flag ticket carries backfill_policy 0, so the #427 engine and this one pick the
    same first eligible candidate."""

    def test_both_engines_agree_on_the_first_eligible_candidate(self):
        old = e2657b8c_engine()
        if old is None:
            self.skipTest("mtg-kernel e2657b8c is not in this checkout")
        config = config8()
        head = {**ticket("h" * 32, 4, 3600.0, backfill_policy=slots.BACKFILL_POLICY),
                "config_sha256": slots.config_digest(config)}
        claims = [{"id": "c", "cores": [7, 6, 5, 4]}, {"id": "d", "cores": [3, 2, 1]}]
        later = ticket("p", 1, 120.0, backfill_policy=slots.BACKFILL_POLICY, on_overdue="demote")
        for policy, agree in ((0, True), (slots.BACKFILL_POLICY, False)):
            flag = ticket("f", 1, 120.0, backfill_policy=policy, on_overdue="flag")
            tickets = [head, flag, later]
            new = slots.backfill_admission(config, FREE, claims, tickets, "p", 1000.0, None)
            before = old.backfill_admission(config, FREE, claims, tickets, "p", 1000.0, None)
            assert (new == before) is agree, (policy, new, before)
        assert new is not None   # with policy 0 both admit the later request; with 2 the old engine picks f

    def test_run_writes_policy_zero_for_flag_tickets(self):
        root = Path(tempfile.mkdtemp(prefix="hs-flag-"))
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        published = []
        real = slots.write_json

        def record(path, value):
            if Path(path).name.startswith("queue-"):
                published.append(value)
            real(path, value)

        with patch.dict(os.environ, {slots.ROOT_ENV: str(root), slots.HOST_ENV: "T"}), \
                patch.object(slots, "write_json", side_effect=record), \
                patch.object(slots, "_run_claimed", return_value=0):
            (root / "T.slots").mkdir()
            for action in ("flag", "demote"):
                slots.run("p", action, 1, ["unused"], max_seconds=60.0, on_overdue=action)
        assert [(t["on_overdue"], t["backfill_policy"]) for t in published] == [("flag", 0), ("demote", 2)]


class PoolReasonTransitionTests(unittest.TestCase):
    setUp = HostSlotsTests.setUp

    def test_a_missing_reason_is_accepted_as_unspecified_until_the_date_and_nudged(self):
        seen = []
        with patch.dict(os.environ, {"HOST_SLOTS_TODAY": "2026-11-16"}), \
                patch.object(slots, "_run_claimed", side_effect=lambda claim, *a, **k: seen.append(
                    slots.read_json(claim)) or 0):
            slots.run("p", "w", 1, ["unused"], core_pool=[CPUS[0]])
        assert seen[0]["core_pool_reason"] == "unspecified"
        with patch.dict(os.environ, {"HOST_SLOTS_TODAY": slots.POOL_REASON_REQUIRED_FROM}):
            with self.assertRaisesRegex(ValueError, "--pool-reason"):
                slots.run("p", "w", 1, ["unused"], core_pool=[CPUS[0]])
        claim = {"id": "u" * 32, "lane": "bignet", "work_id": "q", "cores": [0], "state": "running",
                 "core_pool": [0], "core_pool_reason": "unspecified"}
        _, _, nudges = sample({}, 0, {0: 1.0}, [claim], config={"cores": [0], "keep_free": 0,
                                                                "priority": "below_normal"})
        assert [n["kind"] for n in nudges] == ["pool_unspecified"] and slots.POOL_REASON_REQUIRED_FROM in nudges[0]["detail"]

    def test_the_cli_warns_during_the_window(self):
        with patch.dict(os.environ, {"HOST_SLOTS_TODAY": "2026-11-01"}):
            proc = cli("run", "--lane", "p", "--work-id", "w", "--cores", "1", "--core-pool", str(CPUS[0]), "--",
                       sys.executable, "-c", "pass")
            out, err = proc.communicate(timeout=60)
        assert proc.returncode == 0 and "unspecified" in err and slots.POOL_REASON_REQUIRED_FROM in err, err


class WindowsJob:
    """Mock handles keep the process opened, even if its PID changes owners."""

    def __init__(self):
        self.job = object()
        self.created = {120: 12, 130: 13}
        self.foreign, self.unknown = set(), set()
        self.handles, self.checked, self.actions = {}, set(), []
        with patch.object(slots, "os") as api, self.calls():
            api.name = "nt"
            self.tree = slots.Tree([7], None, contain_self=False)

    def open(self, access, inherit, pid):
        handle = object()
        self.handles[handle] = (pid, self.created[pid])
        return handle

    def in_job(self, handle, job, inside):
        pid, _ = self.handles[handle]
        if pid in self.unknown:
            return False
        inside.value = job is self.job and pid not in self.foreign
        if inside.value:
            self.checked.add(handle)
        return True

    def change(self, handle, action):
        self.actions.append((action, *self.handles[handle], handle in self.checked))
        return 0

    def calls(self):
        return patch.multiple(slots, create=True, PROCESS_QUERY_LIMITED_INFORMATION=1, PROCESS_SUSPEND_RESUME=2,
                              _CreateJobObjectW=lambda *_: self.job, _SetInformationJobObject=lambda *_: True,
                              JOBOBJECT_EXTENDED_LIMIT_INFORMATION=MagicMock(), JOB_OBJECT_EXTENDED_LIMIT_INFORMATION=9,
                              JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE=1, JOB_OBJECT_LIMIT_AFFINITY=2,
                              _OpenProcess=self.open, _CloseHandle=self.handles.pop, _IsProcessInJob=self.in_job,
                              _creation_of=lambda handle: self.handles[handle][1],
                              _NtSuspendProcess=lambda handle: self.change(handle, "stop"),
                              _NtResumeProcess=lambda handle: self.change(handle, "resume"),
                              wintypes=MagicMock(), ctypes=MagicMock(byref=lambda v: v))


class WindowsMemberTests(unittest.TestCase):
    def test_stop_pins_the_members_until_the_final_snapshot(self):
        job = WindowsJob()
        snapshots = iter([([120], set()), ([120, 130], {120}), ([120, 130], {120, 130})])

        def members():
            current, expected = next(snapshots)
            self.assertEqual({pid for pid, _ in job.handles.values()}, expected)
            return current

        job.tree.members = members
        with patch.object(slots, "os") as api, job.calls():
            api.name = "nt"
            self.assertTrue(job.tree.set_suspended(True))
        self.assertFalse(job.handles)
        self.assertEqual(job.actions, [("stop", 120, 12, True), ("stop", 130, 13, True)])

    def test_suspend_rechecks_the_open_handle_and_retries_unverified_members(self):
        job = WindowsJob()
        tree = job.tree
        tree.members = MagicMock(return_value=[120, 130])
        with patch.object(slots, "os") as api, job.calls():
            api.name = "nt"
            job.foreign.add(120)
            self.assertFalse(tree.set_suspended(True))
            self.assertEqual(set(tree.suspended), {130})
            job.foreign.clear()
            job.unknown.add(120)
            self.assertFalse(tree.set_suspended(True))
            job.unknown.clear()
            job.created[120] = None
            self.assertFalse(tree.set_suspended(True))
            job.created[120] = 12
            self.assertTrue(tree.set_suspended(True))
            job.unknown.add(130)
            self.assertFalse(tree.set_suspended(False))
            self.assertEqual(set(tree.suspended), {130})
            job.unknown.clear()
            self.assertTrue(tree.set_suspended(False))
        self.assertEqual(job.actions, [("stop", 130, 13, True), ("stop", 120, 12, True),
                                       ("resume", 120, 12, True), ("resume", 130, 13, True)])
        self.assertFalse(job.handles)

    def test_unverified_affinity_is_retried_before_the_new_mask_is_accepted(self):
        job = WindowsJob()
        tree = job.tree
        pinned = {120, 130}
        snapshots = iter([(OSError(), set()), ([130], set()), (OSError(), pinned),
                          ([130], set()), ([130, 140], pinned), ([130], set()), ([130], pinned)])

        def members():
            snapshot, expected = next(snapshots)
            self.assertEqual({pid for pid, _ in job.handles.values()}, expected)
            if isinstance(snapshot, OSError):
                raise snapshot
            return snapshot

        tree.members = members

        def affinity(handle, actual, system):
            actual.value = 1 << 5
            return True

        with patch.object(slots, "os") as api, job.calls(), \
                patch.object(slots, "_GetProcessAffinityMask", affinity, create=True):
            api.name = "nt"
            api.getpid.return_value = 120
            for _ in range(3):  # first query failed, last query failed, new unverified member
                self.assertFalse(tree.set_cores([5]))
                self.assertEqual(tree.cores, [7])
                self.assertIsNone(tree.applied)
                self.assertFalse(job.handles)
            self.assertTrue(tree.set_cores([5]))
            self.assertEqual(tree.cores, [5])
        self.assertFalse(job.handles)

    def test_a_reused_pid_in_the_same_job_is_a_new_process_even_during_a_retry(self):
        job = WindowsJob()
        tree = job.tree
        tree.members = MagicMock(return_value=[120])
        with patch.object(slots, "os") as api, job.calls():
            api.name = "nt"
            self.assertTrue(tree.set_suspended(True))
            job.created[120] = 22
            self.assertTrue(tree.set_suspended(True))
            job.created[120] = 32
            self.assertTrue(tree.set_suspended(False))
        self.assertEqual(job.actions, [("stop", 120, 12, True), ("stop", 120, 22, True)])
        self.assertFalse(tree.suspended)
        self.assertFalse(job.handles)

    def test_a_missing_snapshot_cannot_acknowledge_suspension_or_forget_a_stopped_member(self):
        job = WindowsJob()
        tree = job.tree
        tree.members = MagicMock(side_effect=[[120], [120], OSError(), OSError(), [120]])
        with patch.object(slots, "os") as api, job.calls():
            api.name = "nt"
            self.assertFalse(tree.set_suspended(True))
            self.assertFalse(tree.set_suspended(False))
            self.assertEqual(set(tree.suspended), {120})
            self.assertTrue(tree.set_suspended(False))
        self.assertEqual(job.actions, [("stop", 120, 12, True), ("resume", 120, 12, True)])

    def test_transient_snapshot_failures_during_kill_wait_for_confirmed_members_and_empty_job(self):
        job = WindowsJob()
        job.tree.members = MagicMock(side_effect=[OSError(), [120], OSError(), []])
        with patch.object(slots, "os") as api, job.calls(), patch.object(slots, "time") as clock, \
                patch.object(slots, "_TerminateProcess", lambda h, code: job.change(h, "kill") or True, create=True):
            api.name = "nt"
            clock.monotonic.return_value = 0.0
            self.assertTrue(job.tree.kill_members())
        self.assertEqual(job.actions, [("kill", 120, 12, True)])
        self.assertEqual([call.args for call in clock.sleep.call_args_list], [(0.05,)] * 3)
        self.assertFalse(job.handles)

    def test_adopted_members_keep_the_verified_identity_until_resume(self):
        job = WindowsJob()
        tree = job.tree
        tree.members = MagicMock(return_value=[120, 130])

        def affinity(handle, actual, system):
            actual.value = 1 << 7
            return True

        with patch.object(slots, "os") as api, job.calls(), \
                patch.multiple(slots, create=True, _WaitForSingleObject=lambda *_: 258, WAIT_TIMEOUT=258,
                               SYNCHRONIZE=4, _AssignProcessToJobObject=lambda *_: True,
                               _GetProcessAffinityMask=affinity):
            api.name = "nt"
            tree.adopt(120, 12, suspend=True)
            tree.adopt(130, 13, suspend=True)
            self.assertTrue(tree.set_suspended(True))
            job.created[120] = 42
            self.assertTrue(tree.set_suspended(False))
        self.assertEqual(job.actions, [("stop", 120, 12, False), ("stop", 130, 13, False),
                                       ("resume", 130, 13, True)])
        self.assertFalse(job.handles)


class DrainingDeadlineTests(unittest.TestCase):
    """Drive the runner with a completed command and a descendant that outlives it."""
    setUp = HostSlotsTests.setUp
    write = SharedStepTests.write

    def drain(self, action, *, shared, system, finish=2.5, kill_ok=True, late_exit=False, narrow_at=0.0, observe=None,
              background=False, events=None):
        folder = slots.slots_dir()
        cid = "a" * 32
        claim = folder / f"claim-{cid}.json"
        slots.write_json(folder / "config.json", {"cores": "7,5,9,13", "keep_free": 1, "lending": True})
        self.write("claim-peer", {"id": "peer", "cores": [9], "state": "running"})
        peer = (folder / "claim-peer.json").read_bytes()
        tree = MagicMock(cores=[5, 7] if shared else [7], suspended=set())
        tree.applied = tree.cores
        tree.end_idle_helpers.return_value = []
        child = tree.start.return_value
        samples = {}
        if events is None:
            events = []

        def wait(timeout):
            if late_exit and child.wait.call_count == 1:
                clock.monotonic.return_value = 1.5
                raise subprocess.TimeoutExpired("probe", timeout)
            return 23

        def narrow(cores):
            if clock.monotonic() < narrow_at:
                tree.applied = None
                return False
            tree.cores = tree.applied = sorted(cores)
            return True

        def suspend(stop):
            tree.suspended = {120} if stop else set()
            return True

        def kill():
            self.assertFalse((folder / ".mutex").exists())
            self.assertEqual(clock.monotonic(), 1.5, "kill must not wait another drain poll")
            self.assertEqual(slots.read_json(claim)["overdue_action"], "kill")
            if kill_ok:
                tree.members.side_effect = None
                tree.members.return_value = []
            return kill_ok

        def tick(delay):
            now = clock.monotonic()
            self.assertFalse((folder / ".mutex").exists())
            self.assertEqual(delay, 0.5)
            self.assertLess(now, finish)
            samples[now] = slots.read_json(claim)
            if observe is not None:
                observe(now, samples[now], tree)
            clock.monotonic.return_value = now + delay

        def event(kind, record, **extra):
            if kind == "overdue":
                self.assertTrue((folder / ".mutex").exists())
                self.assertEqual(record["id"], cid)
                events.append((clock.monotonic(), extra))

        child.wait.side_effect = wait
        child.poll.return_value = None  # still running at the locked check in the late_exit case
        tree.members.side_effect = lambda: [120] if clock.monotonic() < finish else []
        tree.set_cores.side_effect = narrow
        tree.set_suspended.side_effect = suspend
        tree.kill_members.side_effect = kill
        with patch.object(slots, "root_dir", return_value=self.host), patch.object(slots, "os", wraps=os) as api, \
                patch.object(slots, "time", wraps=time) as clock, patch.object(slots, "poll_seconds", return_value=0.5), \
                patch.object(slots, "cpu_total", return_value=16), patch.object(slots, "Tree", return_value=tree), \
                patch.object(slots, "_event", event), patch.object(slots.signal, "signal"):
            api.name, api.environ = system, os.environ
            clock.monotonic.return_value = 0.0
            clock.sleep.side_effect = tick
            code = slots.run("lane", "probe", 2 if shared else 1, ["probe"], claim_id=cid, shared=shared,
                             max_seconds=1.0, on_overdue=action, background=background)
        self.assertEqual(code, 23)
        self.assertEqual(child.wait.call_count, 2 if late_exit else 1)
        self.assertEqual(tree.end_idle_helpers.called, system == "nt")
        self.assertFalse(claim.exists())
        self.assertFalse(slots._marker_path(cid).exists())
        self.assertEqual((folder / "claim-peer.json").read_bytes(), peer)
        tree.kill.assert_not_called()
        return samples, events, tree

    def test_limits_apply_once_after_exit_but_not_at_the_exact_deadline(self):
        for system in ("nt", "posix"):
            for shared in (False, True):
                for action in ("flag", "demote", "kill"):
                    with self.subTest(system=system, shared=shared, action=action):
                        samples, events, tree = self.drain(action, shared=shared, system=system)
                        self.assertNotIn("overdue", samples[1.0])
                        self.assertEqual(samples[1.0]["cores"], [7])
                        self.assertEqual(bool(samples[1.0].get("draining")), shared)
                        expected = {"action": action}
                        if action == "kill":
                            expected["ended"] = True
                        self.assertEqual(events, [(1.5, expected)])
                        self.assertEqual(tree.kill_members.call_count, int(action == "kill"))
                        if action != "kill":
                            record = samples[2.0]
                            self.assertTrue(record["overdue"])
                            self.assertEqual(record["overdue_action"], action)
                            self.assertEqual(record["background"], action == "demote")
                            self.assertEqual(bool(record.get("draining")), shared and action == "flag")

    def test_an_initially_background_claim_with_helpers_still_applies_its_limit_once(self):
        for system in ("nt", "posix"):
            for action in ("flag", "kill", "demote"):
                with self.subTest(system=system, action=action):
                    samples, events, tree = self.drain(action, shared=False, system=system, background=True)
                    self.assertTrue(samples[1.0]["background"])
                    self.assertTrue(samples[1.0]["draining"])
                    self.assertNotIn("overdue", samples[1.0])
                    self.assertEqual(events, [(1.5, {"action": action, "ended": True}
                                               if action == "kill" else {"action": action})])
                    self.assertEqual(tree.kill_members.call_count, int(action == "kill"))
                    if action != "kill":
                        self.assertTrue(samples[2.0]["background"])
                        self.assertEqual(samples[2.0]["draining"], action == "flag")

    def test_an_early_drain_never_takes_an_overdue_action(self):
        for system in ("nt", "posix"):
            for shared in (False, True):
                for action in ("flag", "demote", "kill"):
                    with self.subTest(system=system, shared=shared, action=action):
                        samples, events, tree = self.drain(action, shared=shared, system=system, finish=0.5)
                        self.assertEqual(events, [])
                        self.assertNotIn("overdue", samples[0.0])
                        tree.kill_members.assert_not_called()

    def test_last_member_can_exit_before_the_limit_while_the_runner_waits_for_the_mutex(self):
        def finish_after_snapshot(now, record, tree):
            if now == 0.0:
                def last_snapshot():
                    # The next snapshot sees a helper at 0.5. It exits before 1.0,
                    # but the runner cannot act on that snapshot until 1.5.
                    tree.members.side_effect = None
                    tree.members.return_value = []
                    slots.time.monotonic.return_value = 1.5
                    return [120]
                tree.members.side_effect = last_snapshot

        for system in ("nt", "posix"):
            with self.subTest(system=system):
                _, events, tree = self.drain("kill", shared=False, system=system, observe=finish_after_snapshot)
                self.assertEqual(events, [])
                tree.kill_members.assert_not_called()

    def test_command_and_group_can_finish_while_the_runner_waits_for_the_mutex(self):
        for system in ("nt", "posix"):
            for action in ("flag", "demote", "kill"):
                with self.subTest(system=system, action=action), patch.object(slots, "os", wraps=os) as api, \
                        patch.object(slots, "time") as clock, patch.object(slots, "Tree") as factory, \
                        patch.object(slots, "Mutex") as mutex, patch.object(slots, "_event") as events, \
                        patch.object(slots, "_update_claim_locked", return_value=True) as publish, \
                        patch.object(slots, "claim_conflicts", return_value=False), \
                        patch.object(slots, "_budget_wait", return_value=False), \
                        patch.object(slots, "background_busy", return_value=False), \
                        patch.object(slots, "poll_seconds", return_value=0.5), patch.object(slots.signal, "signal"):
                    api.name, api.environ = system, os.environ
                    tree = factory.return_value
                    tree.cores, tree.suspended = [7], set()
                    tree.members.return_value = []
                    child = tree.start.return_value
                    clock.monotonic.return_value = 0.0

                    def time_out_wait(timeout):
                        self.assertEqual(timeout, 0.5)
                        clock.monotonic.return_value = 0.5
                        mutex.return_value.__enter__.side_effect = lambda _self=None: setattr(
                            clock.monotonic, "return_value", 1.5)
                        child.wait.side_effect = None
                        child.wait.return_value = 23
                        raise subprocess.TimeoutExpired("probe", timeout)

                    child.wait.side_effect = time_out_wait
                    child.poll.side_effect = lambda: 23 if clock.monotonic() >= 0.9 else None
                    self.assertEqual(slots._run_claimed(Path("unused"), [7], "normal", ["probe"], None, "mine",
                                                       overdue={"deadline_mono": 1.0, "action": action}), 23)
                    self.assertEqual([call.args[0] for call in events.call_args_list], ["start"])
                    self.assertFalse(any(call.kwargs.get("overdue") for call in publish.call_args_list))
                    tree.kill_members.assert_not_called()
                    child.poll.assert_called_once_with()
                    tree.members.assert_called_once_with()

    def test_failed_kill_keeps_the_claim_until_the_last_member_exits(self):
        for shared in (False, True):
            with self.subTest(shared=shared):
                samples, events, tree = self.drain("kill", shared=shared, system="nt", kill_ok=False)
                self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
                tree.kill_members.assert_called_once_with()
                self.assertTrue(samples[2.0]["kill_failed"])
                self.assertEqual(slots.held(samples[2.0]), [7])

    def test_windows_unreadable_drain_snapshots_wait_for_a_confirmed_decision(self):
        tree_type = slots.Tree
        mutex = slots.slots_dir() / ".mutex"

        def snapshot(job):
            now = slots.time.monotonic()
            if now in (1.5, 2.0) and mutex.exists() == locked:
                self.assertNotIn(now, failures, "snapshot retry did not wait for another poll")
                failures.append(now)
                raise OSError("cannot query the job")
            return [os.getpid() + 1] if now < 2.5 or (survives and not killed) else []

        def kill():
            self.assertFalse(mutex.exists())
            killed.append(slots.time.monotonic())
            return True

        def observe(now, record, tree):
            if now == 1.0:
                tree.members.side_effect = lambda: tree_type.members(tree)
                tree.kill_members.side_effect = kill

        for shared in (False, True):
            for locked in (False, True):
                for survives in (False, True):
                    with self.subTest(shared=shared, locked=locked, survives=survives), \
                            patch.object(slots, "_job_members", snapshot, create=True):
                        failures, killed = [], []
                        samples, events, _ = self.drain("kill", shared=shared, system="nt", finish=3.0, observe=observe)
                        self.assertEqual(failures, [1.5, 2.0])
                        self.assertNotIn("overdue", samples[2.0])
                        self.assertEqual(killed, [2.5] if survives else [])
                        self.assertEqual(events, [(2.5, {"action": "kill", "ended": True})] if survives else [])

    def test_other_errors_still_trigger_containment(self):
        def observe(now, record, tree):
            if now == 1.0:
                trees.append(tree)
                tree.members.side_effect = error("unexpected member failure")

        for system, error in (("nt", RuntimeError), ("posix", OSError)):
            with self.subTest(system=system):
                trees = []
                with self.assertRaisesRegex(error, "unexpected member failure"):
                    self.drain("kill", shared=False, system=system, observe=observe)
                trees[0].kill.assert_called_once_with()

    def test_windows_unreadable_kill_or_subsequent_snapshot_does_not_release_a_live_claim(self):
        tree_type = slots.Tree
        helper = os.getpid() + 1

        def kill():
            if failure == "after":
                return False
            snapshots = [[helper]] * (failure - 1) + [OSError("job unavailable during kill")] * 2
            with patch.object(slots, "_job_members", side_effect=snapshots, create=True), \
                    patch.object(slots, "PROCESS_QUERY_LIMITED_INFORMATION", 0x1000, create=True), \
                    patch.object(slots, "_OpenProcess", return_value=0, create=True) as opened, \
                    patch.object(slots, "time") as timer:
                timer.monotonic.side_effect = [0.0] * (failure + 1) + [1.0]
                ended = tree_type.kill_members(current, timeout=0.5)
                if failure == 2:
                    opened.assert_called_once_with(0x1001, False, helper)
                return ended

        def snapshot(job):
            now = slots.time.monotonic()
            if current.kill_members.called and now in (1.5, 2.0):
                self.assertNotIn(now, failures, "snapshot retry did not wait for another poll")
                failures.append(now)
                raise OSError("cannot confirm whether the last process exited")
            return [helper] if now < 3.0 else []

        def observe(now, record, tree):
            nonlocal current
            if now == 1.0:
                current = tree
                tree.members.side_effect = lambda: tree_type.members(tree)
                tree.kill_members.side_effect = kill

        for shared in (False, True):
            for failure in (1, 2, "after"):
                with self.subTest(shared=shared, failure=failure), \
                        patch.object(slots, "_job_members", snapshot, create=True):
                    current, failures = None, []
                    samples, events, tree = self.drain("kill", shared=shared, system="nt", finish=3.0, observe=observe)
                    self.assertEqual(failures, [1.5, 2.0])
                    self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
                    tree.kill_members.assert_called_once_with()
                    for now in (1.5, 2.0, 2.5):
                        self.assertTrue(samples[now]["kill_failed"])
                        self.assertEqual(slots.held(samples[now]), [7])

    def test_windows_partial_kill_resumes_only_the_survivor_when_the_timed_hold_ends(self):
        def terminate(handle, code):
            pid, _ = job.handles[handle]
            job.change(handle, "kill")
            if pid == 120:
                job.created[120] = 42
                job.foreign.add(120)
                return True
            return False

        def kill():
            with job.calls(), patch.object(slots, "_TerminateProcess", terminate, create=True), \
                    patch.object(slots, "time") as timer:
                timer.monotonic.side_effect = [0.0, 0.0, 1.0]
                return job.tree.kill_members(timeout=0.5)

        def transition(stop):
            with job.calls():
                return job.tree.set_suspended(stop)

        def observe(now, record, tree):
            if now == 0.5:
                lock(self.host, cores=[7])
                tree.suspended = job.tree.suspended
                tree.set_suspended.side_effect = transition
                tree.kill_members.side_effect = kill
                job.tree.members = lambda: [pid for pid in job.created if pid not in job.foreign]
            if now == 1.5:
                self.assertEqual(record["state"], "suspended")
                self.assertTrue(record["kill_failed"])
                (self.host / "TESTHOST.lock").unlink()

        for shared in (False, True):
            with self.subTest(shared=shared):
                job = WindowsJob()
                try:
                    samples, events, _ = self.drain("kill", shared=shared, system="nt", observe=observe)
                finally:
                    (self.host / "TESTHOST.lock").unlink(missing_ok=True)
                self.assertEqual(samples[2.0]["state"], "running")
                self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
                self.assertEqual(job.actions, [("stop", 120, 12, True), ("stop", 130, 13, True),
                                               ("kill", 120, 12, True), ("kill", 130, 13, True),
                                               ("resume", 130, 13, True)])
                self.assertFalse(job.handles)

    def test_windows_failed_kill_never_resumes_a_descendant_during_a_timed_handoff(self):
        tree_type = slots.Tree

        def suspend(tree, pid, stop, handles):
            (stopped.add if stop else stopped.discard)(pid)
            return pid

        def observe(now, record, tree):
            if now == 0.5:
                lock(self.host, cores=[7])
                tree.suspended = {}
                tree.set_suspended.side_effect = lambda stop: tree_type.set_suspended(tree, stop)

                def kill():
                    with patch.object(slots, "time") as timer, \
                            patch.multiple(slots, create=True, _OpenProcess=lambda access, inherit, pid: pid,
                                           _CloseHandle=MagicMock(), _IsProcessInJob=MagicMock(return_value=True),
                                           _NtResumeProcess=resume, _TerminateProcess=terminate,
                                           PROCESS_QUERY_LIMITED_INFORMATION=1, PROCESS_SUSPEND_RESUME=2,
                                           wintypes=MagicMock(), ctypes=MagicMock()):
                        timer.monotonic.side_effect = [0.0, 0.0, 1.0]
                        return tree_type.kill_members(tree, timeout=0.5)

                tree.kill_members.side_effect = kill
            if now >= 1.0:
                self.assertEqual(record["state"], "suspended")
                self.assertEqual(set(tree.suspended), {120})
                self.assertEqual(stopped, {120})

        for shared in (False, True):
            with self.subTest(shared=shared):
                stopped = set()
                resume = MagicMock(side_effect=stopped.discard)
                terminate = MagicMock(return_value=False)
                with patch.object(slots, "_suspend_pid", suspend, create=True):
                    try:
                        samples, events, _ = self.drain("kill", shared=shared, system="nt", observe=observe)
                    finally:
                        (self.host / "TESTHOST.lock").unlink(missing_ok=True)
                terminate.assert_called_once_with(120, 1)
                resume.assert_not_called()
                self.assertTrue(samples[2.0]["kill_failed"])
                self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])

    def test_posix_denied_kill_retains_the_claim_until_the_group_disappears(self):
        tree_type = slots.Tree

        def signal_group(group, sig):
            self.assertEqual(group, 120)
            if slots.time.monotonic() >= 2.5:
                raise ProcessLookupError
            if sig:
                sent.append(sig)
            if signals.SIGKILL in sent:
                # The group is still present but no signal, even a probe, is permitted.
                raise PermissionError("simulated denial")

        def observe(now, record, tree):
            if now == hold_at:
                lock(self.host, cores=[7])
            if now == 0.5:
                tree.child = tree.start.return_value
                tree.child.pid = 120
                tree.child.returncode = None
                slots.os.P_PID, slots.os.WEXITED, slots.os.WNOHANG, slots.os.WNOWAIT = 1, 2, 4, 8
                slots.os.CLD_EXITED = 1
                slots.os.waitid = MagicMock(return_value=MagicMock(si_code=1, si_status=23))
                slots.os.killpg = signal_group
                tree.members.side_effect = lambda: tree_type.members(tree)
                tree.set_suspended.side_effect = lambda stop: tree_type.set_suspended(tree, stop)
                tree.kill_members.side_effect = lambda: tree_type.kill_members(tree)

        for shared in (False, True):
            for hold_at in (None, 0.5, 1.5):
                with self.subTest(shared=shared, hold_at=hold_at), \
                        patch.object(slots, "_linux_tasks", return_value={(120, 120, 1): "T"}, create=True), \
                        patch.object(slots, "signal", wraps=slots.signal) as signals:
                    signals.SIGKILL, signals.SIGSTOP, signals.SIGCONT = 9, 19, 18
                    sent = []
                    try:
                        samples, events, _ = self.drain("kill", shared=shared, system="posix", observe=observe)
                    finally:
                        (self.host / "TESTHOST.lock").unlink(missing_ok=True)
                    self.assertEqual(sent.count(signals.SIGKILL), 1)
                    self.assertNotIn(signals.SIGCONT, sent)
                    self.assertEqual(signals.SIGSTOP in sent, hold_at is not None)
                    self.assertTrue(samples[2.0]["kill_failed"])
                    # Only a stop before the denial succeeded. A later handoff must keep waiting.
                    self.assertEqual(samples[2.0]["state"], "suspended" if hold_at == 0.5 else "running")
                    self.assertEqual(slots.held(samples[2.0]), [7])
                    self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])

    def test_a_shared_drainer_already_on_its_guarantee_can_demote_without_resetting_affinity(self):
        def refuse_further_changes(now, record, tree):
            if now == 1.0:
                self.assertEqual(tree.applied, record["guaranteed"])
                tree.set_cores.side_effect = None
                tree.set_cores.return_value = False

        samples, events, tree = self.drain("demote", shared=True, system="nt", observe=refuse_further_changes)
        self.assertEqual(events, [(1.5, {"action": "demote"})])
        self.assertTrue(samples[1.5]["background"])
        tree.set_cores.assert_called_once_with([7])

    def test_interrupted_backfill_demotes_and_hands_off_to_the_waiting_head(self):
        folder = slots.slots_dir()
        cid, head_id = "a" * 32, "b" * 32
        claim = folder / f"claim-{cid}.json"
        queued = folder / f"queue-{1:020d}-{head_id}.json"
        admitted = folder / f"claim-{head_id}.json"
        tree = MagicMock(cores=[0], suspended=set())
        tree.start.return_value.wait.return_value = 23
        tree.child = slots._PosixCommand(MagicMock(returncode=None))
        tree.child.process.wait.return_value = 23
        kill = slots.Tree.kill
        tree.kill.side_effect = lambda: kill(tree)
        tree.kill_members.return_value = False

        def suspend(stop):
            tree.suspended = {120} if stop else set()
            return True

        def tick(delay):
            now = clock.monotonic()
            self.assertEqual(delay, 0.5)
            self.assertLess(now, 12.0)
            self.assertFalse((folder / ".mutex").exists())
            record = slots.read_json(claim)
            self.assertIsNotNone(record)
            tree.child.process.wait.assert_not_called()
            if now == 0.0:
                self.assertEqual((record["delays_head"], record["deadline_mono"]), (head_id, 10.0))
                clock.monotonic.return_value = 9.5
                raise SystemExit(143)  # the leader exited, the helper survived
            tree.kill_members.assert_called_once_with()
            with slots.Mutex():
                if now == 9.5:
                    (folder / "claim-peer.json").unlink()
                if now <= 10.0:
                    self.assertNotIn("overdue", record)
                    self.assertIsNone(slots._head_start(config, FREE, slots.live_claims(), head))
                elif now == 10.5:
                    self.assertTrue(record["background"])
                    self.assertFalse(record["draining"])
                    self.assertEqual(slots._head_start(config, FREE, slots.live_claims(), head), ({0, 1}, {0}))
                    self.assertTrue(slots.background_busy([0, 1], head_id))
                    self.write(admitted.stem, {"id": head_id, "cores": [0, 1], "state": "running"})
                    queued.unlink()
                elif now == 11.0:
                    self.assertEqual(record["state"], "suspended")
                    self.assertTrue(tree.suspended)
                    self.assertFalse(slots.background_busy([0, 1], head_id))
                    admitted.unlink()
                else:
                    self.assertFalse(tree.suspended)
                    self.assertEqual(record["state"], "running")
            clock.monotonic.return_value += delay

        tree.set_suspended.side_effect = suspend
        with patch.object(slots, "root_dir", return_value=self.host), patch.object(slots, "os", wraps=os) as api, \
                patch.object(slots, "time", wraps=time) as clock, \
                patch.object(slots, "poll_seconds", return_value=0.5), \
                patch.object(slots, "cpu_total", return_value=2), patch.object(slots, "Tree", return_value=tree), \
                patch.object(slots, "_event") as events, patch.object(slots.signal, "signal"):
            api.name, api.environ = "posix", os.environ
            clock.monotonic.return_value = 0.0
            clock.sleep.side_effect = tick
            tree.members.side_effect = lambda: [120] if clock.monotonic() < 12.0 or tree.suspended else []
            slots.write_json(folder / "config.json", {"cores": "0,1"})
            config = slots.load_config()
            head = ticket(head_id, 2, 100.0, config_sha256=slots.config_digest(config))
            self.write(queued.stem, head)
            self.write("claim-peer", {"id": "peer", "cores": [1]})
            with self.assertRaises(SystemExit) as error:
                slots.run("lane", "small", 1, ["probe"], claim_id=cid, max_seconds=10.0, on_overdue="demote")
        self.assertEqual(error.exception.code, 143)
        self.assertEqual([c.kwargs for c in events.call_args_list if c.args[0] == "overdue"], [{"action": "demote"}])
        tree.kill_members.assert_called_once_with()
        tree.child.process.wait.assert_called_once_with()
        self.assertFalse(claim.exists())

    def test_interrupted_limits_retry_publication_and_use_the_confirmed_class(self):
        update = slots._update_claim_locked
        borrower = slots.slots_dir() / "claim-borrower.json"

        def unavailable():
            slots.root_dir.side_effect = None
            raise slots.Refused("registry unavailable")

        def publish(path, **fields):
            if fields.get("overdue_action") == action:
                attempts.append((slots.time.monotonic(), fields["overdue_at"]))
                if len(attempts) == 1:
                    if reached_disk:
                        self.assertTrue(update(path, **fields))
                    return False
            return update(path, **fields)

        def observe(now, record, tree):
            if not interrupted:
                tree.child = slots._PosixCommand(MagicMock(returncode=None))
                interrupted.append(tree)
                raise KeyboardInterrupt
            tree.kill.assert_called_once_with()
            tree.child.process.wait.assert_not_called()
            if now <= 1.5:
                self.assertNotIn("overdue", record)
                if shared:
                    self.assertTrue(record["shared"] and record["draining"])
                    self.assertEqual(record["cores"], [5, 7])
                if now == 1.0:
                    slots.root_dir.side_effect = unavailable
            if now == 2.0:
                self.assertEqual(record.get("overdue", False), reached_disk)
                self.assertEqual(record["background"], reached_disk and action == "demote")
                if record["background"]:
                    self.write(borrower.stem, {"id": "borrower", "cores": [7], "state": "running"})
            if now >= 2.5:
                self.assertEqual(record.get("overdue_action"), action)
                self.assertEqual(record["background"], action == "demote")
                self.assertEqual(bool(record.get("shared")), shared and action == "flag")
                self.assertEqual(bool(record.get("draining")), shared and action == "flag")
                self.assertEqual(record["cores"], [7])
                self.assertEqual(bool(tree.suspended), borrower.exists())
                self.assertEqual(record["state"], "suspended" if borrower.exists() else "running")
                self.assertFalse(slots._marker_path(record["id"]).exists())
                borrower.unlink(missing_ok=True)

        def stamp():
            return datetime.fromtimestamp(slots.time.monotonic(), timezone.utc).isoformat()

        for action, shared in (("flag", False), ("flag", True), ("demote", False), ("demote", True)):
            for reached_disk in (False, True):
                with self.subTest(action=action, shared=shared, reached_disk=reached_disk), \
                        patch.object(slots, "_update_claim_locked", publish), patch.object(slots, "now_utc", stamp):
                    interrupted, attempts, events = [], [], []
                    try:
                        with self.assertRaises(KeyboardInterrupt):
                            self.drain(action, shared=shared, system="posix", observe=observe, events=events,
                                       finish=3.5, narrow_at=2.0)
                        self.assertEqual([at for at, _ in attempts], [2.0, 2.5])
                        self.assertEqual(attempts[0][1], attempts[1][1])
                        self.assertEqual(events, [(2.5, {"action": action})])
                        interrupted[0].child.process.wait.assert_called_once_with()
                    finally:
                        borrower.unlink(missing_ok=True)

    def test_interrupted_deadline_rechecks_unknown_and_empty_membership_under_lock(self):
        mutex = slots.slots_dir() / ".mutex"

        def members():
            now = slots.time.monotonic()
            if mutex.exists():
                checks.append(now)
                if now == 1.5:
                    return None if unknown else []
            return [120] if now < 2.5 else []

        def observe(now, record, tree):
            if not interrupted:
                tree.child = slots._PosixCommand(MagicMock(returncode=None))
                tree.members.side_effect = members
                interrupted.append(tree)
                raise SystemExit(143)
            if now == 1.5:
                self.assertTrue(unknown)
                self.assertNotIn("overdue", record)

        for unknown in (False, True):
            with self.subTest(unknown=unknown):
                interrupted, events, checks = [], [], []
                with self.assertRaises(SystemExit) as error:
                    self.drain("demote", shared=False, system="posix", observe=observe, events=events)
                self.assertEqual(error.exception.code, 143)
                self.assertEqual(checks, [1.5, 2.0] if unknown else [1.5])
                self.assertEqual(events, [(2.0, {"action": "demote"})] if unknown else [])
                interrupted[0].kill.assert_called_once_with()
                interrupted[0].child.process.wait.assert_called_once_with()

    def test_interrupted_early_exit_or_emergency_kill_needs_no_deadline_receipt(self):
        def observe(now, record, tree):
            if not interrupted:
                tree.child = slots._PosixCommand(MagicMock(returncode=None))
                interrupted.append(tree)
                raise SystemExit(130)
            self.assertNotIn("overdue", record)

        for action, finish in (("flag", 0.5), ("demote", 1.0), ("kill", 2.5)):
            with self.subTest(action=action):
                interrupted, events = [], []
                with self.assertRaises(SystemExit) as error:
                    self.drain(action, shared=False, system="posix", finish=finish, observe=observe, events=events)
                self.assertEqual(error.exception.code, 130)
                self.assertEqual(events, [])
                interrupted[0].kill.assert_called_once_with()
                interrupted[0].kill_members.assert_not_called()
                interrupted[0].child.process.wait.assert_called_once_with()

    def check_kill_receipt_recovery(self, system, outcome, *, unwind=False, outages=1):
        folder = slots.slots_dir()
        claim = folder / f"claim-{'a' * 32}.json"
        timed = self.host / "TESTHOST.lock"
        ended = outcome == "ended"
        report_at = 2.5 if outages == 2 and outcome == "live" else 2.0
        events, failures, attempts, trees = [], [], [], []
        release, update = slots.Mutex.__exit__, slots._update_claim_locked

        def interrupt(mutex, *args):
            result = release(mutex, *args)
            if unwind and slots.time.monotonic() == 1.5 and not attempts:
                raise SystemExit(143)  # decision committed, dispatch during unwind
            return result

        def unavailable():
            attempts.append(slots.time.monotonic())
            if len(attempts) == outages:
                slots.root_dir.side_effect = None
            raise (OSError if system == "nt" else slots.Refused)("receipt mutex unavailable")

        def publish(path, **fields):
            if fields.get("kill_failed"):
                self.assertTrue((folder / ".mutex").exists())
                self.assertTrue(claim.exists())
                failures.append(slots.time.monotonic())
            return update(path, **fields)

        def observe(now, record, tree):
            self.assertIsNotNone(record)
            if now == 1.0:
                trees.append(tree)
                if unwind and system == "posix":
                    tree.child = slots._PosixCommand(MagicMock(returncode=None))
                dispatch = tree.kill_members.side_effect
                members = tree.members.side_effect

                def kill():
                    result = dispatch()
                    slots.root_dir.side_effect = unavailable
                    return result

                tree.kill_members.side_effect = kill
                if outcome == "unknown":
                    tree.members.side_effect = lambda: None if slots.time.monotonic() == 2.0 else members()
            if now == 1.5:
                self.assertEqual(events, [])
                if unwind and outcome == "live":
                    lock(self.host, cores=[7])
            if 1.5 <= now < report_at:
                self.assertFalse(record.get("kill_failed"))
            if now >= report_at:
                self.assertTrue(record.get("kill_failed"))
                self.assertEqual(bool(tree.suspended), timed.exists())
                timed.unlink(missing_ok=True)

        def run():
            self.drain("kill", shared=False, system=system, kill_ok=ended, events=events, observe=observe,
                       finish=2.0 if outcome == "gone" else 3.0)

        with patch.object(slots.Mutex, "__exit__", interrupt), patch.object(slots, "_update_claim_locked", publish):
            try:
                if unwind:
                    with self.assertRaises(SystemExit) as error:
                        run()
                    self.assertEqual(error.exception.code, 143)
                else:
                    run()  # drain checks that the command's status is still 23
            except (OSError, slots.Refused) as exc:
                self.fail(f"transient receipt failure escaped the runner: {exc}")
            finally:
                timed.unlink(missing_ok=True)
        self.assertEqual(attempts, [1.5, 2.0][:outages])
        self.assertEqual(events, [(report_at, {"action": "kill", "ended": ended})])
        self.assertEqual(failures, [] if ended else [report_at])
        tree, = trees
        tree.kill_members.assert_called_once_with()
        tree.kill.assert_not_called()
        if unwind and system == "posix":
            tree.child.process.wait.assert_called_once_with()
        self.assertFalse(claim.exists())

    def test_transient_receipt_failure_keeps_the_kill_result_and_command_status(self):
        for system in ("posix", "nt"):
            for outcome in ("live", "unknown", "gone", "ended"):
                with self.subTest(system=system, outcome=outcome):
                    self.check_kill_receipt_recovery(system, outcome)

    def test_interrupted_dispatch_retries_the_receipt_without_repeating_the_kill(self):
        for system in ("posix", "nt"):
            for outcome in ("live", "ended"):
                with self.subTest(system=system, outcome=outcome):
                    self.check_kill_receipt_recovery(system, outcome, unwind=True)

    def test_receipt_outage_across_two_polls_recovers_before_release(self):
        for system in ("posix", "nt"):
            for outcome in ("live", "gone", "ended"):
                with self.subTest(system=system, outcome=outcome):
                    self.check_kill_receipt_recovery(system, outcome, outages=2)

    def test_receipt_failure_while_the_command_is_live_preserves_its_status(self):
        claim = slots.slots_dir() / f"claim-{'a' * 32}.json"
        enter = slots.Mutex.__enter__
        failed = []

        def acquire(mutex):
            if not failed and (slots.read_json(claim) or {}).get("overdue_action") == "kill":
                failed.append(slots.time.monotonic())
                raise OSError("receipt mutex unavailable")
            return enter(mutex)

        with patch.object(slots.Mutex, "__enter__", acquire):
            try:
                samples, events, tree = self.drain("kill", shared=False, system="nt", kill_ok=False, late_exit=True)
            except OSError as exc:
                self.fail(f"transient receipt failure escaped the runner: {exc}")
        self.assertEqual(failed, [1.5])
        self.assertTrue(samples[1.5]["kill_failed"])
        self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
        tree.kill_members.assert_called_once_with()
        tree.start.return_value.poll.assert_called_once_with()

    def test_kill_receipt_retries_only_unconfirmed_fields_once_per_poll(self):
        update = slots._update_claim_locked

        def publish(path, **fields):
            if fields.get("kill_failed"):
                attempts.append(slots.time.monotonic())
                if len(attempts) < 3:
                    if lost_read:
                        self.assertTrue(update(path, **fields))
                    return False
            return update(path, **fields)

        for lost_read in (False, True):
            with self.subTest(lost_read=lost_read), patch.object(slots, "_update_claim_locked", publish):
                attempts = []
                samples, events, tree = self.drain("kill", shared=True, system="nt", kill_ok=False, finish=3.0)
                self.assertEqual(attempts, [1.5, 2.0, 2.5])
                self.assertTrue(samples[2.5]["kill_failed"])
                self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
                tree.kill_members.assert_called_once_with()

    def test_failed_decision_write_does_not_delay_termination_or_lose_its_fields(self):
        update = slots._update_claim_locked
        decisions = []

        def publish(path, **fields):
            if fields.get("overdue_action") == "kill":
                decisions.append(fields)
                if len(decisions) == 1:
                    return False
            return update(path, **fields)

        def observe(now, record, tree):
            if now == 1.0:
                def kill():
                    self.assertFalse((slots.slots_dir() / ".mutex").exists())
                    self.assertEqual(slots.time.monotonic(), 1.5)
                    return False
                tree.kill_members.side_effect = kill

        with patch.object(slots, "_update_claim_locked", publish):
            samples, events, tree = self.drain("kill", shared=False, system="nt", observe=observe)
        self.assertEqual(decisions[1:], [{**decisions[0], "kill_failed": True}])
        self.assertTrue(samples[1.5]["kill_failed"] and samples[1.5]["overdue"])
        self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
        tree.kill_members.assert_called_once_with()

    def check_interrupted_shared_give_back(self, system, *, mismatched=False):
        events, states, interrupted = [], [], []
        config = {**CONFIG4, "cores": [7, 5, 9, 13]}
        claim = slots.slots_dir() / f"claim-{'a' * 32}.json"

        def observe(now, record, tree):
            if now < 1.5:
                return
            self.assertTrue(record["shared"] and record["draining"] and record["kill_failed"])
            self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
            tree.kill_members.assert_called_once_with()
            tree.kill.assert_not_called()
            if not interrupted:
                self.assertEqual(record["cores"], [5, 7])
                if mismatched:
                    slots.write_json(claim, {**record, "guaranteed": [5]})
                if system == "posix":
                    tree.child = slots._PosixCommand(tree.start.return_value)
                    tree.child.process.returncode = None
                    tree.child.process.wait.side_effect = None
                    tree.child.process.wait.return_value = 23
                interrupted.append(tree)
                raise SystemExit(143)  # still waiting for the refused kill's survivor
            self.assertEqual(slots.held(record), tree.cores)
            if mismatched and now <= 2.0:
                self.assertEqual(record["state"], "suspended")
                self.assertTrue(tree.suspended)
                if now == 2.0:
                    slots.write_json(claim, {**record, "guaranteed": [7]})
            room = slots.available(config, FREE, [record, {"cores": [9]}], background=False, core_pool=[5])
            states.append((now, record["cores"], slots._marker_path(record["id"]).exists(), room))

        with self.assertRaises(SystemExit) as error:
            self.drain("kill", shared=True, system=system, kill_ok=False, narrow_at=2.0, finish=3.0,
                       observe=observe, events=events)
        self.assertEqual(error.exception.code, 143)
        at_recovery = (2.0, [5, 7], True, []) if mismatched else (2.0, [7], False, [5])
        self.assertEqual(states, [(1.5, [5, 7], True, []), at_recovery, (2.5, [7], False, [5])])
        self.assertEqual(events, [(1.5, {"action": "kill", "ended": False})])
        tree, = interrupted
        tree.kill_members.assert_called_once_with()
        tree.kill.assert_not_called()
        self.assertEqual(tree.applied, [7])
        self.assertFalse(claim.exists())

    def test_interrupted_linux_survivor_retries_shared_give_back_before_exit(self):
        self.check_interrupted_shared_give_back("posix")

    def test_interrupted_windows_survivor_retries_shared_give_back_before_exit(self):
        self.check_interrupted_shared_give_back("nt")

    def test_interrupted_survivor_waits_for_the_published_guarantee_to_match(self):
        self.check_interrupted_shared_give_back("posix", mismatched=True)

    def test_failed_narrowing_retains_the_full_drain_until_demotion_can_release_the_lent_core(self):
        markers = {}

        def observe(now, record, tree):
            markers[now] = slots._marker_path(record["id"]).exists()
            self.assertEqual(slots.held(record), tree.cores)

        samples, events, _ = self.drain("demote", shared=True, system="posix", narrow_at=2.0, observe=observe)
        before, after = samples[1.5], samples[2.0]
        self.assertTrue(before["shared"] and before["draining"] and markers[1.5])
        self.assertEqual(before["cores"], [5, 7])
        self.assertEqual(before["state"], "running")
        self.assertNotIn("overdue", before)
        self.assertTrue(after["background"])
        self.assertFalse(after["shared"] or after["draining"] or markers[2.0])
        self.assertEqual(after["cores"], [7])
        self.assertEqual(events, [(2.0, {"action": "demote"})])

    def test_failed_demotion_keeps_the_shared_drain_until_publication_succeeds(self):
        write = slots.write_json
        attempts = []

        def publish(path, record):
            if record.get("overdue_action") == "demote":
                attempts.append(record)
                if len(attempts) == 1:
                    raise OSError("demotion not published")
            write(path, record)

        with patch.object(slots, "write_json", publish):
            samples, events, _ = self.drain("demote", shared=True, system="posix")
        before, after = samples[1.5], samples[2.0]
        self.assertTrue(before["shared"] and before["draining"])
        self.assertFalse(before["background"])
        self.assertNotIn("overdue", before)
        self.assertEqual(slots.held(before), [7])
        self.assertTrue(after["background"])
        self.assertFalse(after["shared"] or after["draining"])
        self.assertEqual(events, [(2.0, {"action": "demote"})])

    def test_an_unconfirmed_demotion_cannot_resume_over_a_borrower(self):
        claim = slots.slots_dir() / f"claim-{'a' * 32}.json"
        borrower = slots.slots_dir() / "claim-borrower.json"
        read, write, update = slots.read_json, slots.write_json, slots._update_claim_locked

        def publish(path, record):
            nonlocal lose_read
            if path == claim and published and record.get("overdue_at") != published[0]["overdue_at"]:
                raise OSError("cannot replace the original demotion")
            write(path, record)
            if path == claim and record.get("overdue_action") == "demote" and not published:
                published.append(record)
                lose_read = True

        def read_back(path):
            nonlocal lose_read
            if path == claim and lose_read:
                lose_read = False
                return None
            return read(path)

        def retry(path, **fields):
            if fields.get("overdue_action") == "demote":
                attempts.append(slots.time.monotonic())
                if len(attempts) == 2:
                    return False  # State writes still succeed on this poll.
            return update(path, **fields)

        def timestamp():
            return datetime.fromtimestamp(slots.time.monotonic(), timezone.utc).isoformat()

        def observe(now, record, tree):
            if now == 1.0:
                lock(self.host, cores=[7])
            if now == 1.5:
                (self.host / "TESTHOST.lock").unlink()
                with slots.Mutex():
                    self.assertEqual(slots.available(slots.load_config(), FREE, slots.live_claims(),
                                                     background=False, core_pool=[7]), [7])
                    self.assertFalse(slots.background_busy([7], "borrower"))
                    self.write("claim-borrower", {"id": "borrower", "cores": [7], "state": "running"})
            if 1.5 <= now <= 2.5:
                self.assertTrue(record["background"])
                self.assertFalse(record["draining"])
                self.assertTrue(tree.suspended)
                self.assertEqual(record["state"], "suspended")
            if now == 2.5:
                borrower.unlink()
            if now == 3.0:
                self.assertFalse(tree.suspended)
                self.assertEqual(record["state"], "running")

        for shared in (False, True):
            with self.subTest(shared=shared), patch.object(slots, "read_json", read_back), \
                    patch.object(slots, "write_json", publish), patch.object(slots, "_update_claim_locked", retry), \
                    patch.object(slots, "now_utc", timestamp):
                published, attempts, lose_read = [], [], False
                try:
                    _, events, _ = self.drain("demote", shared=shared, system="nt", finish=3.5, observe=observe)
                finally:
                    borrower.unlink(missing_ok=True)
                    (self.host / "TESTHOST.lock").unlink(missing_ok=True)
                self.assertEqual(attempts, [1.5, 2.0, 2.5])
                self.assertEqual(events, [(2.5, {"action": "demote"})])

    def test_shutdown_after_an_uncertain_demotion_uses_the_published_class(self):
        folder = slots.slots_dir()
        claim = folder / f"claim-{'a' * 32}.json"
        borrower = folder / "claim-borrower.json"
        update = slots._update_claim_locked

        def publish(path, **fields):
            if fields.get("overdue_action") == "demote":
                if reached_disk:
                    self.assertTrue(update(path, **fields))
                return False
            return update(path, **fields)

        def observe(now, record, tree):
            if now < 1.5:
                return
            self.assertIsNotNone(record, "released a surviving helper's claim")
            self.assertEqual(record["background"], reached_disk)
            if not interrupted:
                self.assertEqual(record["state"], "suspended")
                if reached_disk:
                    self.write("claim-borrower", {"id": "borrower", "cores": [7], "state": "running"})
                # The wait for the command already returned 23 without reaping it.
                tree.child = slots._PosixCommand(tree.start.return_value)
                tree.child.process.returncode = None
                tree.child.process.wait.side_effect = None
                tree.child.process.wait.return_value = 23
                interrupted.append(tree)
                raise KeyboardInterrupt
            tree.kill.assert_called_once_with()
            self.assertEqual(record["state"], "suspended" if borrower.exists() else "running")
            self.assertEqual(bool(tree.suspended), borrower.exists())
            states.append(record["state"])
            if now == 2.0:
                borrower.unlink(missing_ok=True)

        for reached_disk in (False, True):
            with self.subTest(reached_disk=reached_disk), patch.object(slots, "_update_claim_locked", publish):
                interrupted, states = [], []
                with self.assertRaises(KeyboardInterrupt):
                    self.drain("demote", shared=False, system="posix", finish=3.0, observe=observe)
                self.assertEqual(states, (["suspended"] * 2 if reached_disk else ["running"] * 2) + ["running"])
                self.assertFalse(claim.exists())

    def test_shutdown_retains_a_partial_handoff_across_a_failed_registry_check(self):
        folder = slots.slots_dir()
        claim = folder / f"claim-{'a' * 32}.json"
        borrower = folder / "claim-borrower.json"

        def unavailable():
            slots.root_dir.side_effect = None
            raise failure("registry unavailable")

        def observe(now, record, tree):
            nonlocal process
            if now < 1.5:
                return
            self.assertIsNotNone(record, "released a surviving helper's claim")
            if now == 1.5:
                self.assertTrue(record["background"])
                self.write("claim-borrower", {"id": "borrower", "cores": [7], "state": "running"})
                tree.child = slots._PosixCommand(tree.start.return_value)
                process = tree.child.process
                process.returncode = process.wait.side_effect = None
                process.wait.reset_mock()
                process.wait.return_value = 23
                suspend = tree.set_suspended.side_effect

                def interrupt(stop):
                    self.assertTrue(stop)
                    tree.suspended = {120}  # interrupted before the stop was confirmed
                    tree.set_suspended.side_effect = suspend
                    raise KeyboardInterrupt

                def partial_kill():
                    slots.root_dir.side_effect = unavailable  # constructing the next mutex fails once

                tree.set_suspended.side_effect = interrupt
                tree.kill.side_effect = partial_kill
                return
            tree.kill.assert_called_once_with()
            tree.child.process.wait.assert_not_called()
            states.append((now, record["state"], bool(tree.suspended)))
            if now == 2.5:
                borrower.unlink()
                members = tree.members.side_effect
                tree.members.side_effect = lambda: None if slots.time.monotonic() == 3.0 else members()

        for failure in (OSError, slots.Refused):
            with self.subTest(failure=failure):
                states, process = [], None
                with self.assertRaises(KeyboardInterrupt):
                    self.drain("demote", shared=False, system="posix", finish=4.0, observe=observe)
                self.assertEqual(states, [(2.0, "running", True), (2.5, "suspended", True),
                                          (3.0, "suspended", True), (3.5, "running", False)])
                process.wait.assert_called_once_with()
                self.assertFalse(claim.exists())

    def test_demotion_preserves_an_existing_background_handoff_until_the_borrower_exits(self):
        lender_id, borrower_id = "0" * 32, "a" * 32
        lender_path = slots.slots_dir() / f"claim-{lender_id}.json"
        lender = MagicMock(cores=[7], suspended={100})
        timed = self.host / "TESTHOST.lock"

        def check(now, record, tree):
            if now < 1.5:
                return
            self.assertTrue(record["background"])
            self.assertEqual(record["state"], "suspended" if now == 2.0 else "running")
            if now == 2.0:
                timed.unlink()
            with slots.Mutex():
                # The lender must wait whether its own command is running or has exited.
                self.assertTrue(slots._drain_conflict(lender, lender_path, lender_id, [7], True, False, True))
                self.assertTrue(slots.claim_conflicts([7], True, lender_id))
                self.assertFalse(slots.claim_conflicts([7], True, borrower_id))
            if now == 1.5:
                lock(self.host, cores=[7])  # both are stopped when the timed hold ends

        for system in ("nt", "posix"):
            for shared in (False, True):
                with self.subTest(system=system, shared=shared):
                    self.write(lender_path.stem, {"id": lender_id, "cores": [7], "background": True,
                                                  "state": "suspended", "draining": False})
                    try:
                        _, events, _ = self.drain("demote", shared=shared, system=system, finish=3.0, observe=check)
                        self.assertEqual(events, [(1.5, {"action": "demote"})])
                        with slots.Mutex():
                            self.assertFalse(slots.claim_conflicts([7], True, lender_id))
                            self.assertFalse(slots._drain_conflict(lender, lender_path, lender_id, [7], True, False,
                                                                   True))
                            self.assertTrue(slots._resume_tree_locked(lender, lender_path))
                            self.assertEqual(slots.read_json(lender_path)["state"], "running")
                    finally:
                        lender_path.unlink(missing_ok=True)
                        timed.unlink(missing_ok=True)

    def test_interrupted_background_survivor_can_drain_with_a_live_leader(self):
        path = slots.slots_dir() / "claim-live.json"
        tree = MagicMock(cores=[1])
        tree.child.poll.return_value = None
        for action in ("kill", "demote"):
            self.write(path.stem, {"id": "live", "background": True, "state": "running", "cores": [1],
                                   "draining": False, "overdue_action": action, "kill_failed": action == "kill"})
            with self.subTest(action=action), slots.Mutex():
                self.assertFalse(slots._interrupted_conflict(tree, path, "live", [1]))
                self.assertEqual(slots.read_json(path)["draining"], action == "kill")

    def test_suspended_election_waits_for_an_unambiguous_claim_list(self):
        self.write("claim-mine", {"id": "mine", "cores": [1], "background": True, "state": "suspended"})
        for peer in ({"id": "bad", "cores": [True]}, {"id": "", "cores": [1]},
                     {"id": "mine", "cores": [1], "background": True},
                     {"id": "peer", "cores": [1], "background": True, "shared": True, "state": "suspended"},
                     {"id": "peer", "cores": [1], "background": "false", "state": "suspended"}):
            with self.subTest(peer=peer), slots.Mutex():
                self.write("claim-peer", peer)
                self.assertTrue(slots.claim_conflicts([1], True, "mine"))

    def test_a_blocked_demoted_owner_cannot_deadlock_a_shared_drain_and_its_borrower(self):
        self.check_blocked_demoted_owner(draining=True)

    def test_a_blocked_demoted_owner_cannot_deadlock_a_live_lender_and_its_borrower(self):
        self.check_blocked_demoted_owner(draining=False)

    def check_blocked_demoted_owner(self, *, draining):
        for order in (("b", "s", "d"), ("d", "s", "b")):
            original = {"id": "b", "cores": [0, 2], "state": "suspended", "background": True,
                        "overdue_action": "demote"}
            shared = {"id": "s", "cores": [0, 1], "state": "suspended", "shared": True,
                      "guaranteed": [0], "draining": draining}
            borrower = dict(original, id="d", cores=[1, 2])
            if not draining:
                borrower.update(took_lent=[1], draining=False)
            owners = {"b": original, "s": shared, "d": borrower}
            claims = [owners[key] for key in order]

            def blocked(owner):
                if owner is shared:
                    if not draining:
                        # While narrowing fails, S must stay stopped until it owes no cores.
                        return bool(slots.give_back(shared, FREE, claims))
                    return slots._drain_conflict(MagicMock(cores=[0, 1]), Path("unused"), "s", [0],
                                                 False, True, True)
                return slots.claim_conflicts(owner["cores"], True, owner["id"])

            with self.subTest(order=order), patch.object(slots, "_claims_or_none", return_value=claims), \
                    patch.object(slots, "read_json", return_value=shared), \
                    patch.object(slots, "_update_claim_locked", return_value=True), \
                    patch.object(slots, "conflicts", return_value=False), \
                    patch.object(slots, "load_config", return_value=CONFIG4):
                # The timed hold on 0 and the temporary borrower on 2 are gone.
                # S still needs 1, B needs S's guarantee, and only D can proceed.
                resumed = []
                for owner in claims:
                    if not blocked(owner):
                        owner["state"] = "running"
                        resumed.append(owner["id"])
                self.assertEqual(resumed, ["d"])
                self.assertTrue(blocked(shared))
                self.assertTrue(blocked(original))
                claims.remove(borrower)
                self.assertFalse(blocked(shared))
                self.assertTrue(blocked(original))
                claims.remove(shared)
                self.assertFalse(blocked(original))

    def test_demoted_helper_finishes_while_a_live_shared_lender_cannot_narrow(self):
        folder = slots.slots_dir()
        lender_id = "5" * 32
        path = folder / f"claim-{lender_id}.json"
        timed = self.host / "TESTHOST.lock"
        foreground = folder / "claim-foreground.json"
        share = {"guaranteed": [5], "max_cores": 2, "pool": None}

        def suspend_lender(stop):
            lender.suspended = {100} if stop else set()
            return True

        def observe(now, record, tree):
            self.assertEqual(record["took_lent"], [7])
            self.assertEqual(record["state"], "suspended" if now in (0.0, 2.0, 3.0) else "running")
            if now == 0.0:
                # Startup waits for the lender's acknowledgment. The helper
                # later needs a running poll to finish, even after demotion.
                tree.start.assert_not_called()
                members = tree.members.side_effect
                tree.members.side_effect = lambda: [120] if tree.suspended else members()
            else:
                self.assertEqual(bool(tree.suspended), now in (2.0, 3.0))
            if now >= 1.5:
                self.assertTrue(record["background"])
                self.assertFalse(record["draining"])
            if now == 2.0:
                timed.unlink()
            if now == 3.0:
                foreground.unlink()
            # Poll S before or after D's demotion and each subsequent resume.
            if now == 0.0 or now in ((1.0, 2.0, 3.0) if lender_first else (1.5, 2.5, 3.5)):
                with slots.Mutex():
                    self.assertFalse(slots._share_step(lender, path, lender_id, share, grow=False))
                    lender.set_cores.assert_called_with([5])
                    if now == 0.0:
                        self.assertTrue(slots._acknowledge_suspension_locked(path, lender.set_suspended(True), False))
                    current = slots.read_json(path)
                    self.assertEqual((current["state"], current["draining"], current["cores"]),
                                     ("suspended", False, [5, 7]))
            if now == 1.5:
                lock(self.host, cores=[7])
            if now == 2.5:
                self.write(foreground.stem, {"id": "foreground", "cores": [7], "state": "running"})

        for system in ("nt", "posix"):
            for lender_first in (False, True):
                with self.subTest(system=system, lender_first=lender_first):
                    self.write(path.stem, {"id": lender_id, "shared": True, "guaranteed": [5], "cores": [5, 7],
                                           "state": "running", "draining": False})
                    lender = MagicMock(cores=[5, 7], applied=[5, 7], suspended=set())
                    lender.set_cores.return_value = False
                    lender.set_suspended.side_effect = suspend_lender
                    try:
                        _, events, tree = self.drain("demote", shared=False, system=system, finish=4.0, observe=observe)
                        self.assertEqual(events, [(1.5, {"action": "demote"})])
                        tree.kill_members.assert_not_called()
                        with patch.object(slots, "cpu_total", return_value=16), slots.Mutex():
                            self.assertTrue(slots._share_step(lender, path, lender_id, share, grow=False))
                            self.assertTrue(slots._resume_tree_locked(lender, path))
                            self.assertFalse(lender.suspended)
                            self.assertEqual(slots.read_json(path)["state"], "running")
                    finally:
                        path.unlink(missing_ok=True)
                        timed.unlink(missing_ok=True)
                        foreground.unlink(missing_ok=True)

    def test_demoted_loan_eligibility_agrees_for_recovery_and_suspended_peers(self):
        lender = {"id": "s", "cores": [0, 1], "guaranteed": [0], "shared": True, "draining": False}
        borrower = {"id": "d", "cores": [1, 2], "background": True, "draining": False,
                    "overdue_action": "demote", "took_lent": [1]}
        peer = {"id": "z", "cores": [2], "background": True, "draining": False, "state": "suspended"}
        path = slots.slots_dir() / "claim-d.json"
        tree = MagicMock(cores=[1, 2])
        self.write("claim-z", peer)
        for s in ("running", "resuming", "suspended"):
            for d in ("running", "resuming", "suspended"):
                self.write("claim-s", dict(lender, state=s))
                self.write(path.stem, dict(borrower, state=d))
                with self.subTest(lender=s, borrower=d, check="recovery"), slots.Mutex():
                    self.assertEqual(slots._interrupted_conflict(tree, path, "d", [1, 2]), s != "suspended")
                with self.subTest(lender=s, borrower=d, check="peer"), slots.Mutex():
                    # Z on 2 yields to an active D, or to a suspended D that can resume on 1.
                    self.assertEqual(slots.claim_conflicts([2], True, "z"), d != "suspended" or s == "suspended")

    def test_demotion_preserves_only_verified_loans_from_suspended_lenders(self):
        lender = {"id": "s", "cores": [0, 1, 2], "guaranteed": [0], "shared": True,
                  "state": "suspended", "draining": False}
        borrower = {"id": "d", "cores": [1], "background": True, "state": "suspended", "draining": False,
                    "overdue_action": "demote", "took_lent": [1]}
        for claims in (
                [lender], [lender, borrower, borrower],
                [lender, dict(borrower, overdue_action="flag")],
                [lender, dict(borrower, took_lent=None)],
                [lender, dict(borrower, took_lent=[True])],
                [lender, dict(borrower, took_lent=[2])],
                [lender, dict(borrower, cores=[1, 2])],
                [dict(lender, guaranteed=[1]), borrower],
                [dict(lender, guaranteed=[9]), borrower],
                [dict(lender, shared=False), borrower],
                [dict(lender, draining=None), borrower],
                [lender, borrower, {"id": "f", "cores": [1], "state": "suspended"}],
                [lender, borrower, {"id": "b", "cores": [1], "background": True, "state": "resuming"}]):
            with self.subTest(claims=claims), patch.object(slots, "_claims_or_none", return_value=claims), \
                    patch.object(slots, "conflicts", return_value=False):
                owner = next((c for c in claims if c["id"] == "d"), borrower)
                self.assertTrue(slots.claim_conflicts(owner["cores"], True, "d"))
                self.assertTrue(slots.claim_conflicts([1], True))

    def test_only_eligible_suspended_peers_take_precedence(self):
        first = {"id": "a", "cores": [0, 2], "state": "suspended", "background": True,
                 "overdue_action": "demote"}
        second = dict(first, id="b", cores=[1, 2])
        active = {"id": "active", "cores": [0], "background": True, "state": "running"}
        shared = {"id": "s", "cores": [0, 1], "shared": True, "draining": True, "state": "suspended"}
        for claims, timed, blocked in (
                ([first, second], set(), True),
                ([first, second], {0}, False),
                ([first, second], {1}, True),
                ([first, second, active], set(), False),
                ([first, second, dict(active, cores=[2])], set(), True),
                ([first, second, dict(shared, guaranteed=[0])], set(), False),
                ([first, second, shared], set(), True),
                ([first, second, dict(shared, guaranteed=[9])], set(), True),
                ([first, second, dict(shared, guaranteed=[0], state="resuming")], set(), True),
                (None, set(), True)):
            with self.subTest(claims=claims, timed=timed), \
                    patch.object(slots, "_claims_or_none", return_value=claims), \
                    patch.object(slots, "conflicts", side_effect=lambda cores: not timed.isdisjoint(cores)):
                self.assertEqual(slots.claim_conflicts([1, 2], True, "b"), blocked)
                # A running or partially resumed peer always excludes a rival,
                # even when another claim requires that peer to yield.
                for state in ("running", "resuming", None):
                    first["state"] = state
                    self.assertTrue(slots.claim_conflicts([1, 2], True, "b"))
                first["state"] = "suspended"

    def test_repeated_demotions_break_a_suspended_tie_independently_of_poll_order(self):
        first = {"id": "a", "cores": [7], "background": True, "state": "suspended", "overdue_action": "demote"}
        second = dict(first, id="b")
        for order in ([first, second], [second, first]):
            with patch.object(slots, "_claims_or_none", return_value=order), \
                    patch.object(slots, "conflicts", return_value=False):
                self.assertTrue(slots.claim_conflicts([7], True, "b"))
                self.assertFalse(slots.claim_conflicts([7], True, "a"))
                self.assertFalse(slots.claim_conflicts([5], True, "b"))
                second["state"] = "resuming"
                self.assertTrue(slots.claim_conflicts([7], True, "a"))
                self.assertFalse(slots.claim_conflicts([7], True, "b"))
                second["state"] = "suspended"

    def test_demoted_descendants_yield_even_if_the_command_exits_after_demotion(self):
        borrower = slots.slots_dir() / "claim-borrower.json"

        def handoff(now, record, tree):
            if now < 1.5:
                return
            self.assertTrue(record["background"])
            self.assertFalse(record["draining"])
            self.assertFalse(record.get("shared"))
            self.assertEqual(record["cores"], [7])
            self.assertEqual(tree.cores, [7])
            self.assertFalse(slots._marker_path(record["id"]).exists())
            self.assertEqual(record["state"], "suspended" if now in (2.0, 2.5) else "running")
            self.assertEqual(bool(tree.suspended), record["state"] == "suspended")
            if now == 1.5:
                config = slots.load_config()
                with slots.Mutex():
                    claims = slots.live_claims()
                    self.assertEqual(slots.available(config, FREE, claims, background=False, core_pool=[7]), [7])
                    self.assertEqual(slots.available(config, FREE, claims, core_pool=[7]), [])
                    self.assertEqual(slots.available(config, FREE, claims, background=False, core_pool=[5, 13]), [5])
                    self.assertTrue(slots.background_busy([7], "borrower"))
                self.write("claim-borrower", {"id": "borrower", "cores": [7], "state": "running"})
            elif now == 2.0:
                with slots.Mutex():
                    self.assertFalse(slots.background_busy([7], "borrower"))
                borrower.unlink()
                lock(self.host, cores=[7])
            elif now == 2.5:
                (self.host / "TESTHOST.lock").unlink()

        for system in ("nt", "posix"):
            for shared in (False, True):
                for late_exit in (False, True):
                    with self.subTest(system=system, shared=shared, late_exit=late_exit):
                        samples, events, tree = self.drain("demote", shared=shared, system=system, finish=3.5,
                                                          late_exit=late_exit, observe=handoff)
                        self.assertEqual(events, [(1.5, {"action": "demote"})])
                        self.assertEqual(samples[3.0]["state"], "running")
                        tree.kill_members.assert_not_called()


class PosixLeaderTests(unittest.TestCase):
    """Exercise the real claim loop and Tree against a fake process group, waitid and procfs."""

    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.proc = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        self.tree = object.__new__(slots.Tree)
        self.tree.cores, self.tree.child, self.tree.suspended = [7], None, set()
        self.child = MagicMock(pid=110, returncode=None)
        self.now, self.status, self.actions = 0.0, 23, []
        self.helper, self.handoff = False, False
        self.api = stack.enter_context(patch.object(slots, "os"))
        self.api.name, self.api.environ = "posix", {}
        self.api.getpid.return_value = 100
        self.subreaper = stack.enter_context(patch.object(slots, "_set_child_subreaper", create=True,
                                                         return_value=False))
        self.api.P_PID, self.api.WEXITED, self.api.WNOHANG, self.api.WNOWAIT = 1, 2, 4, 8
        self.api.CLD_EXITED = 1
        self.api.waitid.side_effect = self.observe
        self.api.killpg.side_effect = self.signal
        self.groups = {}
        self.api.getpgid.side_effect = self.groups.__getitem__
        signals = stack.enter_context(patch.object(slots, "signal"))
        signals.SIGINT, signals.SIGTERM = 2, 15
        signals.SIGKILL, signals.SIGSTOP, signals.SIGCONT = 9, 19, 18
        signals.getsignal.return_value = signals.SIG_DFL
        clock = stack.enter_context(patch.object(slots, "time"))
        clock.monotonic.side_effect = lambda: self.now
        clock.sleep.side_effect = self.advance
        self.child.wait.side_effect = self.reap
        self.child.poll.side_effect = lambda: self.reap() if self.status is not None else None
        self.launch = stack.enter_context(patch.object(slots.subprocess, "Popen", return_value=self.child))
        stack.enter_context(patch.object(slots, "Path", side_effect=self.path))
        self.member(110, "Z")
        self.member(999, "R", group=999)

    def path(self, name):
        self.assertEqual(name, "/proc")
        return self.proc

    def member(self, pid, state, group=110, threads=1, *, sibling="S", start=1, parent=100):
        self.groups[pid] = group
        folder = self.proc / str(pid)
        folder.mkdir(exist_ok=True)
        stat = folder / "stat"

        def row(tid, status):
            return f"{tid} (helper ) name) {status} {parent} {group} {group} " + "0 " * 13 + f"{threads} 0 {start}"

        stat.write_text(row(pid, state))
        for index in range(threads):
            tid = pid + index
            task = folder / "task" / str(tid)
            task.mkdir(parents=True, exist_ok=True)
            (task / "stat").write_text(row(tid, state if index == 0 else sibling))
        return stat

    def advance(self, delay):
        self.assertGreater(delay, 0)
        self.now += delay
        self.assertLess(self.now, 3, "the claim must finish once only zombies remain")

    def observe(self, kind, pid, flags):
        self.assertEqual((kind, pid, flags), (1, 110, 2 | 4 | 8))
        if self.child.returncode is not None:
            raise ChildProcessError
        if self.status is None:
            return None
        return MagicMock(si_pid=pid, si_status=abs(self.status), si_code=1 if self.status >= 0 else 2)

    def reap(self, timeout=None):
        if self.status is None:
            self.advance(timeout)
            raise subprocess.TimeoutExpired("probe", timeout)
        self.actions.append(("reap", self.status))
        self.child.returncode = self.status
        return self.status

    def signal(self, group, sig):
        self.assertEqual(group, 110)
        if not sig:
            if not self.helper:
                raise ProcessLookupError
            return
        self.actions.append((sig, "owned" if self.child.returncode is None else "reused"))
        if sig == 19:
            self.status = 23  # command exits during suspension
        elif sig == 9 and self.status is None:
            self.status = -9
        if sig in (9, 18):
            self.helper = False
            self.member(120, "Z")

    def run_claim(self, *, publish=None, share=None):
        record = {"id": "mine", "cores": [7], "background": self.handoff, "shared": bool(share)}
        with patch.object(slots, "Tree", return_value=self.tree), patch.object(slots, "Mutex"), \
                patch.object(slots, "read_json", return_value=record), \
                patch.object(slots, "claim_conflicts", side_effect=lambda *_: self.handoff and self.now == 0.5), \
                patch.object(slots, "_drain_conflict", side_effect=lambda *_: self.now == 0.5), \
                patch.object(slots, "background_busy", return_value=False), \
                patch.object(slots, "_budget_wait", return_value=False), \
                patch.object(slots, "_update_claim_locked", side_effect=publish, return_value=True), \
                patch.object(slots, "_event") as events, patch.object(slots, "poll_seconds", return_value=0.5):
            self.events = events
            return slots._run_claimed(Path("unused"), [7], "normal", ["probe"], None, "mine",
                                      background=self.handoff, share=share,
                                      overdue={"action": "kill", "deadline_mono": 2.0 if self.handoff else 0.5})

    def test_zombies_and_foreign_groups_do_not_delay_normal_reaping(self):
        def group(pid):
            if pid == 999:
                self.member(1000, "S", group=999)
            return 110 if pid == 120 else 999

        self.api.getpgid.side_effect = group
        self.member(120, "Z")
        self.assertEqual(self.run_claim(), 23)
        self.assertTrue(self.api.waitid.called)
        self.assertEqual(self.actions, [("reap", 23)])
        self.assertEqual(self.now, 0.0)
        self.api.waitpid.assert_not_called()  # preserve an existing subreaper's own wait

    def test_successive_fork_and_exit_generations_cannot_prove_the_group_empty(self):
        self.member(120, "S")
        iterdir = type(self.proc).iterdir
        births = []

        def listing(path):
            entries = list(iterdir(path))
            if path == self.proc and len(births) < 2:
                pid = 120 + len(births)
                # After enumeration but before stat, the last live helper forks
                # and exits. Its replacement repeats the race in the next walk.
                self.member(pid + 1, "R")
                self.member(pid, "Z")
                births.append(pid + 1)
            return iter(entries)

        def finish(delay):
            self.assertIsNone(self.child.returncode)
            self.assertEqual(births, [121, 122])
            self.advance(delay)
            self.member(122, "Z")

        slots.time.sleep.side_effect = finish
        with patch.object(type(self.proc), "iterdir", listing):
            self.assertEqual(self.run_claim(), 23)
        self.assertEqual(self.now, 0.5)
        self.assertEqual(self.actions, [("reap", 23)])
        self.api.waitpid.assert_not_called()

    def test_only_the_runners_adopted_group_children_are_reaped(self):
        self.subreaper.return_value = True
        self.member(120, "Z")
        self.member(125, "Z", group=999)
        self.member(130, "S")
        self.member(131, "Z", parent=130)
        reaped = []

        def reap(pid, flags):
            self.assertEqual(flags, self.api.WNOHANG)
            self.assertIsNone(self.child.returncode)
            reaped.append(pid)
            self.groups[pid] = 999
            return pid, 0

        def finish(delay):
            self.assertEqual(reaped, [120])
            self.advance(delay)
            self.groups[131] = 999  # 130 reaps its own child before exiting
            self.member(130, "Z")

        slots.time.sleep.side_effect = finish
        self.api.waitpid.side_effect = reap
        self.assertEqual(self.run_claim(), 23)
        self.assertEqual(reaped, [120, 130])
        self.assertEqual([c.args for c in self.subreaper.call_args_list], [(True,), (False,)])
        self.child.wait.assert_called_once_with()

    def test_a_long_running_command_does_not_accumulate_adopted_zombies(self):
        self.status = None
        self.api.P_PGID = 2
        exited = [120, 130]

        def observe(kind, pid, flags):
            if kind == self.api.P_PID:
                return self.observe(kind, pid, flags)
            self.assertEqual((kind, pid, flags), (2, 110, 2 | 4 | 8))
            if exited:
                return MagicMock(si_pid=exited[0])
            # The command exits between the PID and process-group probes.
            self.status = 23
            return MagicMock(si_pid=110)

        def reap(pid, flags):
            self.assertEqual((pid, flags), (exited.pop(0), self.api.WNOHANG))
            return pid, 0

        self.api.waitid.side_effect = observe
        self.api.waitpid.side_effect = reap
        child = slots._PosixCommand(self.child, reap_orphans=True)
        self.assertEqual(child.wait(timeout=0.5), 23)
        self.assertFalse(exited)
        self.child.wait.assert_not_called()
        self.assertIsNone(self.child.returncode)

    def test_unavailable_or_failed_launch_cannot_leave_a_new_subreaper(self):
        self.subreaper.side_effect = OSError("subreaper unavailable")
        with self.assertRaisesRegex(OSError, "subreaper unavailable"):
            self.run_claim()
        self.launch.assert_not_called()
        self.subreaper.reset_mock(side_effect=True)
        self.subreaper.return_value = True
        self.launch.side_effect = OSError("launch failed")
        with self.assertRaisesRegex(OSError, "launch failed"):
            self.run_claim()
        self.assertEqual([c.args for c in self.subreaper.call_args_list], [(True,), (False,)])
        self.api.killpg.assert_not_called()

    def test_interrupted_final_wait_never_reopens_the_retired_group(self):
        def reap():
            # The kernel consumed the status before Popen could save it.
            self.api.waitid.side_effect = AssertionError("reopened group after final wait")
            raise KeyboardInterrupt

        self.child.wait.side_effect = reap
        with self.assertRaises(KeyboardInterrupt):
            self.run_claim()
        self.api.killpg.assert_not_called()
        self.child.wait.assert_called_once_with()

    def test_a_live_command_times_out_and_preserves_the_signal_exit(self):
        self.status = None
        self.assertEqual(self.run_claim(), -9)
        self.assertEqual(self.now, 1.0)
        self.assertEqual(self.actions, [(9, "owned"), ("reap", -9)])
        self.child.wait.assert_called_once_with()

    def test_only_dead_threads_can_be_ignored_after_command_exit(self):
        self.helper = True
        self.member(120, "Z", threads=2)
        self.assertEqual(self.run_claim(), 23)
        self.assertEqual(self.actions, [(9, "owned"), ("reap", 23)])
        self.assertEqual(self.now, 1.0)

    def test_an_incomplete_helper_snapshot_is_retried_before_reaping(self):
        stat = self.member(120, "S")
        stat.unlink()

        def recover(delay):
            self.advance(delay)
            if self.now == 0.5:
                stat.write_text("incomplete")
            else:
                self.member(120, "Z")

        slots.time.sleep.side_effect = recover
        self.assertEqual(self.run_claim(), 23)
        self.assertEqual(self.now, 1.0)
        self.assertEqual(self.actions, [("reap", 23)])

    def test_a_helper_forking_during_an_empty_scan_prevents_early_reap(self):
        def group(pid):
            if pid == 999 and not self.helper and not self.actions:
                self.member(120, "S")
                self.helper = True
            return 110 if pid == 120 else 999

        self.api.getpgid.side_effect = group
        self.assertEqual(self.run_claim(), 23)
        self.assertEqual(self.actions, [(9, "owned"), ("reap", 23)])

    def test_a_helper_reusing_a_foreign_pid_is_found_on_the_empty_recheck(self):
        self.member(120, "S")
        entries = [self.proc / name for name in ("110", "999", "120")]
        iterdir = type(self.proc).iterdir

        def group(pid):
            if pid == 120 and self.groups[999] == 999:
                # The walk already classified 999 as foreign. The last helper
                # forks its replacement under that number and exits.
                self.member(999, "S", start=2)
                self.member(120, "Z")
            return self.groups[pid]

        def finish(delay):
            self.assertIsNone(self.child.returncode)
            self.advance(delay)
            self.member(999, "Z", start=2)

        self.api.getpgid.side_effect = group
        slots.time.sleep.side_effect = finish
        with patch.object(type(self.proc), "iterdir", lambda p: iter(entries) if p == self.proc else iterdir(p)):
            self.assertEqual(self.run_claim(), 23)
        self.assertEqual(self.now, 0.5)
        self.assertEqual(self.actions, [("reap", 23)])

    def test_the_last_helper_can_disappear_between_decision_and_group_kill(self):
        self.helper = True
        stat = self.member(120, "T")

        def publish(path, **fields):
            if fields.get("overdue_action") == "kill":
                self.actions.append(("decision", self.now))
                stat.unlink()
                self.helper = False
            return True

        self.assertEqual(self.run_claim(publish=publish), 23)
        self.assertEqual(self.actions, [("decision", 1.0), (9, "owned"), ("reap", 23)])

    def test_a_denied_kill_waits_for_the_helper_before_reaping_the_leader(self):
        self.member(120, "S")

        def denied(group, sig):
            if self.now >= 1.5:
                raise ProcessLookupError
            raise PermissionError("simulated denial")

        def finish(delay):
            self.advance(delay)
            if self.now == 1.5:
                self.member(120, "Z")

        def publish(path, **fields):
            if fields.get("kill_failed"):
                self.actions.append(("failure", self.now))
            return True

        self.api.killpg.side_effect = denied
        slots.time.sleep.side_effect = finish
        self.assertEqual(self.run_claim(publish=publish), 23)
        self.api.killpg.assert_called_once_with(110, 9)
        self.assertEqual(self.actions, [("failure", 1.0), ("reap", 23)])
        self.assertEqual(self.now, 1.5)

    def test_a_partial_group_kill_times_out_once_and_keeps_the_survivor_claimed(self):
        self.member(120, "S")
        self.member(130, "S")  # the signal mock only ends 120
        kill = self.tree.kill_members
        self.tree.kill_members = MagicMock(side_effect=lambda: kill(timeout=0.125))

        def finish(delay):
            self.assertIsNone(self.child.returncode)
            self.advance(delay)
            if self.now >= 1.5:
                self.member(130, "Z")

        def publish(path, **fields):
            if fields.get("kill_failed"):
                self.actions.append(("failure", self.now))
            return True

        slots.time.sleep.side_effect = finish
        self.assertEqual(self.run_claim(publish=publish), 23)
        self.tree.kill_members.assert_called_once_with()
        self.api.killpg.assert_called_once_with(110, 9)
        self.events.assert_called_with("overdue", {"id": "mine", "cores": [7]}, action="kill", ended=False)
        self.assertEqual(self.actions, [(9, "owned"), ("failure", 1.125), ("reap", 23)])
        self.assertEqual(self.now, 1.625)

    def test_group_kill_waits_for_command_exit_and_a_readable_empty_group(self):
        self.tree.child = slots._PosixCommand(self.child)
        self.status = None
        self.member(110, "R")
        self.member(120, "S")
        self.api.killpg.side_effect = None

        def progress(delay):
            self.advance(delay)
            if self.now == 0.05:
                self.status = -9
                self.member(110, "Z")
                self.member(120, "S").unlink()
            else:
                self.member(120, "Z")

        slots.time.sleep.side_effect = progress
        self.assertTrue(self.tree.kill_members(timeout=0.25))
        self.api.killpg.assert_called_once_with(110, 9)
        self.assertEqual(self.now, 0.1)
        self.child.wait.assert_not_called()

    def test_partial_stop_keeps_the_claim_busy_and_resumes_on_release(self):
        self.handoff = True
        self.member(120, "T")
        self.member(130, "R")  # a successful group signal did not stop this helper
        states = []

        def publish(path, **fields):
            if "state" in fields:
                states.append(fields["state"])
            return True

        def deliver(group, sig):
            self.signal(group, sig)
            if sig == 18:
                self.member(130, "Z")

        self.api.killpg.side_effect = deliver
        self.assertEqual(self.run_claim(publish=publish), 23)
        self.assertNotIn("suspended", states)
        self.assertEqual(states[-2:], ["resuming", "running"])
        self.assertEqual(self.actions, [(19, "owned"), (18, "owned"), ("reap", 23)])
        self.assertFalse(self.tree.suspended)

    def check_interrupted_claim(self, *, signal):
        self.member(120, "S")
        self.member(130, "S")
        kill = self.tree.kill_members
        self.tree.kill_members = MagicMock(side_effect=lambda: kill(timeout=0.125))
        interrupts = []

        def interrupt(delay):
            self.assertIsNone(self.child.returncode)
            self.advance(delay)
            if not interrupts:
                interrupts.append(self.now)
                if signal:
                    handlers = {c.args[0]: c.args[1] for c in slots.signal.signal.call_args_list}
                    handlers[15](15, None)
                raise RuntimeError("interrupted poll")
            if self.now >= 1.0:
                self.member(130, "Z")

        slots.time.sleep.side_effect = interrupt
        if signal:
            with self.assertRaises(SystemExit) as error:
                self.run_claim()
            self.assertEqual(error.exception.code, 143)
        else:
            with self.assertRaisesRegex(RuntimeError, "interrupted poll"):
                self.run_claim()
        self.assertGreaterEqual(self.now, 1.0)
        self.assertEqual(self.actions, [(9, "owned"), ("reap", 23)])
        self.tree.kill_members.assert_called_once_with()
        self.api.killpg.assert_called_once_with(110, 9)

    def test_sigterm_owns_a_partial_kill_survivor_until_exit(self):
        self.check_interrupted_claim(signal=True)

    def test_poll_failure_owns_a_partial_kill_survivor_until_exit(self):
        self.check_interrupted_claim(signal=False)

    def test_interrupted_cleanup_keeps_a_stopped_survivor_off_borrowed_cores(self):
        self.handoff = True
        self.member(120, "S")
        states, interrupts = [], []

        def deliver(group, sig):
            self.assertEqual(group, 110)
            self.actions.append((sig, self.now))
            if sig == 9:
                raise PermissionError("survivor refused the kill")
            if sig == 19:
                self.member(120, "T")
            if sig == 18:
                self.assertGreaterEqual(self.now, 1.0)
                self.assertEqual(states[-1], "resuming")
                self.member(120, "Z")

        def tick(delay):
            self.assertIsNone(self.child.returncode)
            if self.now == 0.5:
                self.assertEqual(states[-1], "suspended")
                handlers = {c.args[0]: c.args[1] for c in slots.signal.signal.call_args_list}
                sig = 2 if interrupts else 15
                interrupts.append(sig)
                handlers[sig](sig, None)
            self.advance(delay)

        def publish(path, **fields):
            if "state" in fields:
                states.append(fields["state"])
            return True

        slots.time.sleep.side_effect = tick
        self.api.killpg.side_effect = deliver
        with self.assertRaises(SystemExit) as error:
            self.run_claim(publish=publish)
        self.assertEqual(error.exception.code, 143)
        self.assertEqual(interrupts, [15, 2])
        self.assertEqual([a for a in self.actions if a[0] != 19], [(9, 0.5), (18, 1.0), ("reap", 23)])

    def check_deadline_interrupt(self, when, signum, *, refused=False, windows=False):
        self.member(120, "R")
        handlers = {}
        failures = []
        if windows:
            # Use the same clock and signal boundary probes with a member-only
            # job kill. Terminating the whole job would also kill the runner.
            self.api.name, self.now = "nt", 1.0
            self.tree = MagicMock(cores=[7], suspended=set())
            self.tree.child = self.tree.start.return_value
            self.tree.child.wait.return_value = 23
            self.tree.end_idle_helpers.return_value = []
            self.tree.members.side_effect = lambda: (
                [120] if self.now < 1.5 and (refused or not self.tree.kill_members.called) else [])

        def replay(sig):
            mutex = slots.Mutex.return_value
            self.assertEqual(mutex.__enter__.call_count, mutex.__exit__.call_count)
            handlers[sig](sig, None)

        def publish(path, **fields):
            if fields.get("overdue_action") == "kill" and when in ("decision", "unwind"):
                # Reproduce Mutex delivering a signal saved during the decision,
                # or an exception unwinding the same committed decision.
                held = slots._HeldSignals()
                handlers[signum](signum, None)

                def release(*args):
                    slots.Mutex.return_value.__exit__.side_effect = None
                    held.deliver()
                    if when == "unwind":
                        raise OSError("decision release failed")
                    return False

                slots.Mutex.return_value.__exit__.side_effect = release
            if "kill_failed" in fields:
                mutex = slots.Mutex.return_value
                self.assertEqual(mutex.__enter__.call_count, mutex.__exit__.call_count + 1)
                self.assertIsNone(self.child.returncode)
                if when == "publication":
                    handlers[signum](signum, None)
                failures.append(fields)
            return True

        slots.signal.getsignal.side_effect = lambda sig: handlers.get(sig, slots.signal.SIG_DFL)
        slots.signal.signal.side_effect = handlers.__setitem__
        slots.signal.raise_signal.side_effect = replay
        kill = self.tree.kill_members

        def dispatch():
            mutex = slots.Mutex.return_value
            self.assertEqual(mutex.__enter__.call_count, mutex.__exit__.call_count)
            if when == "entry":
                handlers[signum](signum, None)
            if when == "cleanup":
                handlers[2](2, None)  # interrupted inside the emergency attempt
            if windows:
                if when == "receipt":
                    slots.Mutex.side_effect = receipt_mutex
                return not refused
            return kill(timeout=0.125)

        def peek(*args):
            if when == "ownership" and self.tree.kill_members.called:
                self.api.waitid.side_effect = self.observe
                handlers[signum](signum, None)
            return self.observe(*args)

        def receipt_mutex():
            slots.Mutex.side_effect = None
            handlers[signum](signum, None)
            return slots.Mutex.return_value

        def deliver(group, sig):
            self.assertIsNone(self.child.returncode)
            if not refused:
                self.signal(group, sig)
            if when == "return":
                handlers[signum](signum, None)
            if when == "receipt":
                slots.Mutex.side_effect = receipt_mutex
            if refused:
                raise PermissionError("signal refused")

        def tick(delay):
            self.assertIsNone(self.child.returncode)
            self.advance(delay)
            if self.now == 1.0 and when == "cleanup":
                handlers[signum](signum, None)  # before the runner decides the deadline
            if self.now == 1.5:
                if refused and when != "cleanup":
                    self.assertEqual(failures, [{"kill_failed": True}])
                    self.events.assert_any_call("overdue", {"id": "mine", "cores": [7]}, action="kill", ended=False)
                handlers[2](2, None)  # cleanup still owns the survivor
                self.member(120, "Z")

        self.tree.kill_members = MagicMock(side_effect=dispatch)
        self.api.waitid.side_effect = peek
        self.api.killpg.side_effect = deliver
        slots.time.sleep.side_effect = tick
        with self.assertRaises(SystemExit) as error:
            self.run_claim(publish=publish)
        self.assertEqual(error.exception.code, 128 + signum)
        self.tree.kill_members.assert_called_once_with()
        if windows:
            self.tree.kill.assert_not_called()
            self.api.killpg.assert_not_called()
            self.tree.child.wait.assert_called_once_with(timeout=0.5)
        else:
            self.api.killpg.assert_called_once_with(110, 9)
            self.child.wait.assert_called_once_with()
            self.assertEqual(self.actions, ([] if refused else [(9, "owned")]) + [("reap", 23)])
        self.assertEqual(self.now, 1.5 if refused else 1.0)
        results = [(call.args[1], call.kwargs) for call in self.events.call_args_list if call.args[0] == "overdue"]
        # An emergency kill before the deadline decision is not an overdue action.
        receipt = ({"id": "mine", "cores": [7]}, {"action": "kill", "ended": not refused})
        with self.subTest(receipt="overdue"):
            self.assertEqual(results, [] if when == "cleanup" else [receipt])
        with self.subTest(receipt="kill_failed"):
            self.assertEqual(failures, [{"kill_failed": True}] if refused and when != "cleanup" else [])

    def test_sigterm_on_decision_mutex_exit_records_the_completed_kill(self):
        self.check_deadline_interrupt("decision", 15)

    def test_sigterm_on_decision_mutex_exit_records_the_refused_kill(self):
        self.check_deadline_interrupt("decision", 15, refused=True)

    def test_a_committed_kill_gets_its_receipt_even_during_unwind(self):
        self.check_deadline_interrupt("unwind", 15, refused=True)

    def test_sigterm_while_acquiring_the_receipt_mutex_preserves_the_completed_kill(self):
        self.check_deadline_interrupt("receipt", 15)

    def test_sigint_during_failure_publication_keeps_the_receipt(self):
        self.check_deadline_interrupt("publication", 2, refused=True)

    def test_windows_interrupts_preserve_the_committed_kill_and_its_receipt(self):
        for when in ("decision", "entry", "receipt", "unwind"):
            for refused in (False, True):
                with self.subTest(when=when, refused=refused):
                    self.check_deadline_interrupt(when, 15, refused=refused, windows=True)
        with self.subTest(when="publication"):
            self.check_deadline_interrupt("publication", 2, refused=True, windows=True)

    def test_sigint_at_deadline_kill_entry_cannot_skip_the_attempt(self):
        self.check_deadline_interrupt("entry", 2)

    def test_sigterm_during_the_deadline_ownership_check_cannot_skip_the_attempt(self):
        self.check_deadline_interrupt("ownership", 15)

    def test_sigterm_after_deadline_signal_delivery_cannot_repeat_the_attempt(self):
        self.check_deadline_interrupt("return", 15)

    def test_sigint_during_the_ownership_check_keeps_a_refused_kill_survivor(self):
        self.check_deadline_interrupt("ownership", 2, refused=True)

    def test_sigterm_after_a_refused_deadline_signal_keeps_the_survivor(self):
        self.check_deadline_interrupt("return", 15, refused=True)

    def test_sigterm_while_acquiring_the_receipt_mutex_preserves_the_failed_kill(self):
        self.check_deadline_interrupt("receipt", 15, refused=True)

    def test_sigint_inside_shutdown_cannot_skip_the_emergency_kill(self):
        self.check_deadline_interrupt("cleanup", 15, refused=True)

    def test_interrupt_after_a_failed_deadline_kill_does_not_signal_the_group_twice(self):
        self.member(120, "R")
        self.api.killpg.side_effect = PermissionError("denied")

        def tick(delay):
            self.assertIsNone(self.child.returncode)
            if self.api.killpg.called:
                if not self.actions:
                    self.actions.append("interrupt")
                    raise KeyboardInterrupt
                self.member(120, "Z")
            self.advance(delay)

        slots.time.sleep.side_effect = tick
        with self.assertRaises(KeyboardInterrupt):
            self.run_claim()
        self.api.killpg.assert_called_once_with(110, 9)
        self.assertEqual(self.actions, ["interrupt", ("reap", 23)])

    def test_stop_and_resume_verify_the_live_leader_and_every_sibling(self):
        self.tree.child = slots._PosixCommand(self.child)
        self.status = None
        self.api.killpg.side_effect = None  # delivery and its effect are separate
        self.member(110, "R")
        self.member(120, "T", threads=2, sibling="T")
        self.assertFalse(self.tree.set_suspended(True))
        self.assertEqual(self.tree.suspended, {110})
        self.member(110, "T")
        self.member(120, "T", threads=2, sibling="R")
        self.assertFalse(self.tree.set_suspended(True))
        self.member(120, "T", threads=2, sibling="T")
        (self.proc / "120/task/121/stat").unlink()
        self.assertFalse(self.tree.set_suspended(True))
        self.member(120, "T", threads=2, sibling="T")
        self.assertTrue(self.tree.set_suspended(True))
        self.member(110, "S")
        self.member(120, "S", threads=2, sibling="T")
        self.assertFalse(self.tree.set_suspended(False))
        self.assertEqual(self.tree.suspended, {110})
        self.member(120, "S", threads=2, sibling="R")
        self.assertTrue(self.tree.set_suspended(False))
        self.assertFalse(self.tree.suspended)

    def affinity_group(self, threads):
        self.tree.child = slots._PosixCommand(self.child)
        self.tree.cores = self.tree.applied = [5, 7]
        self.tree.suspended.clear()
        self.member(120, "S", threads=threads)
        masks = {tid: {5, 7} for tid in (0, *range(120, 120 + threads))}

        def transition(group, sig):
            self.assertEqual(group, 110)
            self.assertIn(sig, (19, 18))
            state = "T" if sig == 19 else "S"
            self.member(120, state, threads=len(masks) - 1, sibling=state)

        def change(tid, mask):
            self.assertIn(tid, masks, "changed a zombie or foreign process")
            masks[tid] = set(mask)

        self.api.killpg.side_effect = transition
        self.api.sched_setaffinity.side_effect = change
        self.api.sched_getaffinity.side_effect = masks.__getitem__
        return masks

    def test_helper_affinity_waits_for_a_complete_stop_and_resumes_after_verification(self):
        masks = self.affinity_group(2)
        transition = self.api.killpg.side_effect
        self.api.killpg.side_effect = None
        self.assertFalse(self.tree.set_cores([7]))
        self.api.sched_setaffinity.assert_not_called()
        self.assertEqual(self.tree.suspended, {110})
        self.api.killpg.side_effect = transition
        self.assertTrue(self.tree.set_cores([7]))
        self.assertEqual(masks, {0: {7}, 120: {7}, 121: {7}})
        with patch.object(slots, "_set_state_locked", return_value=True) as publish:
            self.assertTrue(slots._resume_tree_locked(self.tree, Path("unused")))
        self.assertEqual([call.args[1] for call in publish.call_args_list], ["resuming", "running"])
        self.assertFalse(self.tree.suspended)

    def test_growth_resumes_a_group_stopped_for_affinity_in_the_same_poll(self):
        self.status = None
        self.tree.cores = self.tree.applied = [7]
        self.member(110, "R")
        self.member(120, "S")
        masks = {0: {7}, 110: {7}, 120: {7}}
        self.api.sched_setaffinity.side_effect = lambda tid, mask: masks.__setitem__(tid, set(mask))
        self.api.sched_getaffinity.side_effect = masks.__getitem__

        def transition(group, sig):
            self.assertEqual((group, self.now), (110, 0.5))
            self.actions.append(sig)
            if sig == 18:
                self.status = 23
            for pid in (110, 120):
                self.member(pid, "T" if sig == 19 else "Z")

        def share_step(tree, *args, grow):
            return not grow or tree.set_cores([5, 7])

        self.api.killpg.side_effect = transition
        with patch.object(slots, "_share_step", share_step), patch.object(slots, "grow_seconds", return_value=0.5):
            self.assertEqual(self.run_claim(share={"guaranteed": [7]}), 23)
        self.assertEqual(self.actions, [19, 18, ("reap", 23)])
        self.assertEqual(masks, {0: {5, 7}, 110: {5, 7}, 120: {5, 7}})

    def test_the_pinned_leader_alone_can_narrow_without_a_stop(self):
        self.status = None
        self.member(110, "R")
        self.tree.child = slots._PosixCommand(self.child)
        self.tree.cores = self.tree.applied = [5, 7]
        masks = {0: {5, 7}, 110: {5, 7}}
        self.api.sched_setaffinity.side_effect = lambda tid, mask: masks.__setitem__(tid, set(mask))
        self.api.sched_getaffinity.side_effect = masks.__getitem__
        self.assertTrue(self.tree.set_cores([7]))
        self.assertEqual(masks, {0: {7}, 110: {7}})
        self.api.killpg.assert_not_called()

    def test_a_thread_born_during_narrowing_blocks_demotion_until_verified(self):
        masks = self.affinity_group(1)
        change = self.api.sched_setaffinity.side_effect

        def clone(tid, mask):
            if tid == 120 and 121 not in masks:
                self.member(120, "S", threads=2)
                masks[121] = masks[120].copy()
            change(tid, mask)

        self.api.sched_setaffinity.side_effect = clone
        args = self.tree, Path("unused"), "mine", {"action": "demote"}, {"guaranteed": [7]}
        with patch.object(slots, "_update_claim_locked", return_value=True) as publish, \
                patch.object(slots, "_record_lends", return_value=False), \
                patch.object(slots, "_set_lending_marker") as marker, patch.object(slots, "_event") as event:
            self.assertIsNone(slots._overdue_step(*args))
            self.assertEqual(masks[121], {5, 7})
            self.assertEqual(self.tree.cores, [5, 7])
            self.assertIsNone(self.tree.applied)
            publish.assert_not_called()
            marker.assert_not_called()
            event.assert_not_called()
            self.assertEqual(slots._overdue_step(*args), "demote")
            self.assertEqual(masks, {0: {7}, 120: {7}, 121: {7}})
            self.assertEqual(self.tree.applied, [7])
            self.assertEqual(publish.call_args.kwargs["cores"], [7])
            marker.assert_called_once_with("mine", False)
            event.assert_called_once()

    def test_unreadable_or_incomplete_task_lists_never_verify_a_narrowing(self):
        for failure in ("member", "directory", "stat", "vanished", "runner", "final"):
            with self.subTest(failure=failure):
                masks = self.affinity_group(2)
                change = self.api.sched_setaffinity.side_effect
                task = self.proc / "120/task/121"
                if failure == "member":
                    (self.proc / "120/stat").write_text("unreadable")
                if failure == "directory":
                    (task / "stat").unlink()
                    task.rmdir()
                if failure == "stat":
                    (task / "stat").unlink()

                def apply(tid, mask):
                    if failure == "vanished" and tid == 121:
                        raise ProcessLookupError
                    if failure == "runner" and tid == 0:
                        return
                    change(tid, mask)
                    if failure == "final" and all(value == {7} for value in masks.values()):
                        (self.proc / "120/stat").write_text("unreadable")

                self.api.sched_setaffinity.side_effect = apply
                self.assertFalse(self.tree.set_cores([7]))
                self.assertIsNone(self.tree.applied)
                self.assertEqual(self.tree.cores, [5, 7])

    def test_affinity_rechecks_each_target_before_changing_it(self):
        for group, start in ((999, 1), (110, 2)):
            with self.subTest(group=group, start=start):
                self.affinity_group(2)
                change = self.api.sched_setaffinity.side_effect
                written = []

                def replace(tid, mask):
                    change(tid, mask)
                    if tid:
                        written.append(tid)
                        self.member(120, "T", group=group, threads=2, sibling="T", start=start)

                self.api.sched_setaffinity.side_effect = replace
                self.assertFalse(self.tree.set_cores([7]))
                self.assertEqual(len(written), 1)
                self.assertIsNone(self.tree.applied)

    def test_affinity_rechecks_earlier_masks_after_the_last_thread_changes(self):
        masks = self.affinity_group(2)
        change = self.api.sched_setaffinity.side_effect
        written = []

        def widen(tid, mask):
            change(tid, mask)
            if tid:
                written.append(tid)
                if len(written) == 2:
                    masks[written[0]] = {5, 7}

        self.api.sched_setaffinity.side_effect = widen
        self.assertFalse(self.tree.set_cores([7]))
        self.assertIsNone(self.tree.applied)
        self.assertEqual(self.tree.cores, [5, 7])

    def test_command_exit_during_suspend_keeps_the_group_pinned_through_resume(self):
        self.helper = self.handoff = True
        self.status = None
        self.member(120, "T")
        self.assertEqual(self.run_claim(), 23)
        self.assertEqual(self.actions, [(19, "owned"), (18, "owned"), ("reap", 23)])
        self.child.poll.assert_not_called()

    def test_reaped_or_lost_children_never_authorize_a_group_signal(self):
        self.tree.child = self.child
        for returncode in (23, None):
            with self.subTest(returncode=returncode):
                self.child.returncode = returncode
                self.api.waitid.side_effect = ChildProcessError
                self.assertFalse(self.tree.kill_members())
                self.assertFalse(self.tree.set_suspended(True))
                self.tree.suspended = {110}
                self.assertFalse(self.tree.set_suspended(False))
                self.tree.kill()
                self.api.killpg.assert_not_called()

    def test_an_auto_reaping_parent_is_refused_before_launch(self):
        slots.signal.getsignal.return_value = slots.signal.SIG_IGN
        with self.assertRaises(slots.Refused):
            self.run_claim()
        self.launch.assert_not_called()
        self.api.killpg.assert_not_called()


class KillOutsideMutexTests(unittest.TestCase):
    """review v6 (Fable) #2: a kill never holds the admission mutex, and a member that refuses to die is bounded."""

    def test_windows_kill_skips_the_runner_and_a_pid_reused_outside_its_job(self):
        tree = slots.Tree.__new__(slots.Tree)
        tree.job, tree.suspended = object(), {120}
        runner, helper, reused = 100, 120, 130
        snapshot = [runner, helper, reused]
        members = MagicMock(side_effect=[snapshot, [runner]])
        resume, terminate = MagicMock(), MagicMock()

        def in_job(handle, job, inside):
            self.assertIs(job, tree.job)
            inside.value = handle in (runner, helper)
            return True

        with patch.object(slots, "os") as api, patch.object(slots, "time") as clock, \
                patch.multiple(slots, create=True, _job_members=members, PROCESS_QUERY_LIMITED_INFORMATION=1,
                               PROCESS_SUSPEND_RESUME=2, _OpenProcess=lambda access, inherit, pid: pid,
                               _IsProcessInJob=in_job, _NtResumeProcess=resume, _TerminateProcess=terminate,
                               _CloseHandle=MagicMock(), wintypes=MagicMock(), ctypes=MagicMock(byref=lambda v: v)):
            api.name = "nt"
            api.getpid.return_value = runner
            clock.monotonic.return_value = 0.0
            self.assertTrue(tree.kill_members())
        resume.assert_not_called()
        terminate.assert_called_once_with(helper, 1)

    def test_posix_kill_targets_only_the_exited_commands_process_group(self):
        tree = slots.Tree.__new__(slots.Tree)
        tree.child = MagicMock(pid=110, returncode=None)
        tree.suspended = {110}
        tree.members = MagicMock(return_value=[])
        with patch.object(slots, "os") as api, patch.object(slots, "signal") as signals:
            api.name = "posix"
            api.waitid.return_value = MagicMock(si_code=api.CLD_EXITED, si_status=23)
            self.assertTrue(tree.kill_members())
        tree.members.assert_called_once_with()
        self.assertFalse(tree.suspended)
        api.waitid.assert_called_once_with(api.P_PID, 110, api.WEXITED | api.WNOHANG | api.WNOWAIT)
        api.killpg.assert_called_once_with(110, signals.SIGKILL)

    def test_posix_only_retries_resume_until_the_suspended_group_accepts_it(self):
        tree = slots.Tree.__new__(slots.Tree)
        tree.child, tree.suspended = MagicMock(pid=110, returncode=None), set()
        stopped, running = {(110, 110, 1): "T"}, {(110, 110, 1): "R"}
        with patch.object(slots, "os") as api, patch.object(slots, "signal") as signals, \
                patch.object(slots, "_linux_tasks", side_effect=[stopped, stopped, running, running]):
            api.name = "posix"
            api.killpg.side_effect = [None, PermissionError("simulated denial"), None]
            self.assertTrue(tree.set_suspended(True))
            self.assertFalse(tree.set_suspended(False))
            self.assertEqual(tree.suspended, {110})
            self.assertTrue(tree.set_suspended(False))
            self.assertFalse(tree.suspended)
            self.assertTrue(tree.set_suspended(False))
        self.assertEqual([call.args for call in api.killpg.call_args_list],
                         [(110, signals.SIGSTOP), (110, signals.SIGCONT), (110, signals.SIGCONT)])

    def test_the_kill_runs_with_the_mutex_released_and_a_survivor_is_recorded(self):
        locked = [False]
        events, updates = [], []

        class TestMutex:
            def __enter__(inner):
                assert not locked[0]
                locked[0] = True

            def __exit__(inner, *_):
                locked[0] = False

        child = MagicMock()
        child.wait.side_effect = [subprocess.TimeoutExpired("probe", 0), subprocess.TimeoutExpired("probe", 0), 1]
        child.poll.return_value = None
        tree = MagicMock()
        tree.cores = tree.applied = [0]
        tree.members.return_value = []
        tree.start.return_value = child
        tree.set_suspended.return_value = True

        def kill_members(timeout=30.0):
            assert not locked[0], "kill under the admission mutex"
            return False          # a member refused to die

        tree.kill_members.side_effect = kill_members
        with patch.object(slots, "Tree", return_value=tree), patch.object(slots, "Mutex", TestMutex), \
                patch.object(slots, "conflicts", return_value=False), \
                patch.object(slots, "background_busy", return_value=False), \
                patch.object(slots, "_budget_wait", return_value=False), \
                patch.object(slots, "_set_state_locked"), \
                patch.object(slots, "_update_claim_locked", side_effect=lambda c, **f: updates.append(f) or True), \
                patch.object(slots, "_event", side_effect=lambda kind, rec, **extra: events.append((kind, extra))), \
                patch.object(slots.time, "sleep"), patch.object(slots.signal, "signal"):
            code = slots._run_claimed(Path("unused.json"), [0], "normal", ["probe"], None, "x",
                                      overdue={"deadline_mono": 0.0, "action": "kill"})
        assert code == 1 and tree.kill_members.call_count == 1
        assert ("overdue", {"action": "kill", "ended": False}) in events
        assert {"kill_failed": True} in updates

    @unittest.skipUnless(os.name == "nt", "job members are Windows processes")
    def test_kill_members_gives_up_after_its_timeout(self):
        tree = slots.Tree.__new__(slots.Tree)
        tree.job, tree.suspended = None, set()
        with patch.object(slots.Tree, "members", return_value=[4321]), \
                patch.object(slots, "_OpenProcess", return_value=0):
            started = time.monotonic()
            assert tree.kill_members(timeout=0.3) is False
        assert time.monotonic() - started < 5


class AppliedMaskTests(unittest.TestCase):
    """review v6 (Fable) #5: after a failed growth restore the OS may hold a wider mask; it is re-applied before
    the claim may resume."""
    setUp = HostSlotsTests.setUp

    class ScriptedTree:
        def __init__(self, cores, script):
            self.cores = self.applied = sorted(cores)
            self.script, self.calls = list(script), []

        def set_cores(self, cores):
            cores = sorted(cores)
            self.calls.append(cores)
            accepted, ok = self.script.pop(0) if self.script else (True, True)
            if accepted:
                self.applied = cores
            if ok:
                self.cores = cores
            return ok

    def test_a_wider_mask_left_by_a_failed_restore_is_reapplied_before_resuming(self):
        slots.write_json(self.host / "TESTHOST.slots/config.json", {"cores": "7-0", "lending": True})
        pid, creation = slots.self_identity()
        claim = self.host / "TESTHOST.slots" / f"claim-{'5' * 32}.json"
        slots.write_json(claim, {"pid": pid, "creation_time": creation, **shared("5" * 32, [7], [7])})
        share = {"guaranteed": [7], "max_cores": 2, "pool": None}
        # widening: the OS takes the wider mask but a member disagrees; the restore then fails outright
        tree = self.ScriptedTree([7], [(True, False), (False, False)])
        with patch.object(slots, "cpu_total", return_value=8):
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=True) is False
            assert tree.applied == [6, 7] and tree.cores == [7]
            with slots.Mutex():
                assert slots._share_step(tree, claim, "5" * 32, share, grow=False) is True
        assert tree.calls[-1] == [7] and tree.applied == tree.cores == [7]
        assert slots.read_json(claim)["cores"] == [7] and not slots._marker_path("5" * 32).exists()

    def test_unverified_windows_restore_cannot_return_a_core_or_demote(self):
        cid = "5" * 32
        claim = slots.slots_dir() / f"claim-{cid}.json"
        share = {"guaranteed": [7], "max_cores": 2, "pool": [5, 7]}
        slots.write_json(slots.slots_dir() / "config.json", {"cores": "7,5", "lending": True})

        def affinity(handle, actual, system):
            helper = job.handles[handle][0] == 130
            actual.value = (1 << 7) | ((1 << 5) if helper and fault == "wide" else 0)
            return not (helper and fault == "query")

        def apply(cores):
            with patch.object(slots, "os") as api, job.calls(), \
                    patch.object(slots, "_GetProcessAffinityMask", affinity, create=True):
                api.name = "nt"
                api.getpid.return_value = 120
                if fault == "open":
                    slots._OpenProcess = lambda *args: None if args[-1] == 130 else job.open(*args)
                return verified_apply(cores)

        for fault in ("wide", "query", "open", "foreign"):
            with self.subTest(fault=fault), patch.object(slots, "cpu_total", return_value=8), \
                    patch.object(slots, "_event") as event, slots.Mutex():
                job = WindowsJob()
                if fault == "foreign":
                    job.foreign.add(130)
                tree = job.tree
                tree.members = MagicMock(return_value=[130])
                verified_apply, tree.set_cores = tree.set_cores, apply
                SharedStepTests.write(self, f"claim-{cid}", shared(cid, [7], [7]))
                overdue = {"action": "demote"}
                self.assertFalse(slots._share_step(tree, claim, cid, share, grow=True))
                self.assertIsNone(slots._overdue_step(tree, claim, cid, overdue, share))
                self.assertFalse(slots._share_step(tree, claim, cid, share, grow=False, draining=True))
                self.assertEqual(tree.cores, [7])
                self.assertIsNone(tree.applied)
                self.assertEqual(slots.read_json(claim)["cores"], [5, 7])
                self.assertTrue(slots._marker_path(cid).exists())
                self.assertFalse(job.handles)
                event.assert_not_called()
                fault = None
                job.foreign.clear()
                self.assertEqual(slots._overdue_step(tree, claim, cid, overdue, share), "demote")
                self.assertEqual(tree.applied, [7])
                self.assertEqual(slots.read_json(claim)["cores"], [7])
                self.assertFalse(slots._marker_path(cid).exists())
                self.assertFalse(job.handles)
                event.assert_called_once()


if __name__ == "__main__":
    unittest.main()
