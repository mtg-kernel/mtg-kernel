"""Submit ordinary, untimed builds and tests to the host CPU and resource queues."""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import signal
import sqlite3
import subprocess
import sys
import time
import uuid
from contextlib import closing, contextmanager
from dataclasses import asdict
from pathlib import Path

# Also support an absolute invocation under python -I from a different checkout.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
import host_slots_v1 as slots
import dev_queue_cargo as cargo
from dev_queue_resources import Busy, Demand, ID, Policy, decode, present


def report(**fields):
    # A failed buffered stderr flush can be retried during Python shutdown,
    # replacing the child's actual exit code with 120. Keep events unbuffered.
    try:
        if sys.stderr is not None:
            os.write(sys.stderr.fileno(), (json.dumps(fields) + "\n").encode("ascii"))
    except (OSError, ValueError):
        pass  # A closed progress pipe cannot change admission or the command's result.


def policy() -> tuple[Policy, str]:
    folder = slots.slots_dir()
    if not folder.is_absolute():
        raise ValueError("use an absolute host slots root")
    raw = slots.read_shared(folder / "dev-queue.json")
    return Policy.load(decode(raw)), hashlib.sha256(raw).hexdigest()


@contextmanager
def transaction(*, timeout=5.0):
    """Serialize only queue bookkeeping. Never await CPUs or a child with a transaction open."""
    path = slots.slots_dir() / "dev-queue.sqlite3"
    with closing(sqlite3.connect(path, timeout=timeout, isolation_level=None)) as db:
        db.row_factory = sqlite3.Row
        db.execute("BEGIN IMMEDIATE")
        db.execute("""CREATE TABLE IF NOT EXISTS requests(
            id TEXT PRIMARY KEY, pid INTEGER NOT NULL, born INTEGER NOT NULL, lane TEXT NOT NULL,
            work TEXT NOT NULL, policy TEXT NOT NULL, demand TEXT NOT NULL, active INTEGER NOT NULL)""")
        yield db
        db.commit()


def read_ledger():
    # A managed dispatch can be suspended. It must never take a writer
    # reservation or retain a reader across resource probes or process start.
    path = slots.slots_dir() / "dev-queue.sqlite3"
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
        db.row_factory = sqlite3.Row
        return db.execute("SELECT * FROM requests ORDER BY rowid").fetchall()


def status():
    """Read the resource ledger without creating a registry or reaping any owner."""
    _, digest = policy()
    path = slots.slots_dir() / "dev-queue.sqlite3"
    requests = []
    if present(path):
        for row in read_ledger():
            item = dict(row)
            item["owner"] = slots.process_state(row["pid"], row["born"])
            item["demand"] = decode(row["demand"])
            item["policy_matches"] = item.pop("policy") == digest
            requests.append(item)
    return {"policy": digest, "requests": requests}


def cpu_claims():
    """Read only. A CPU queue ticket is never a reservation of memory or disk."""
    result = {}
    with os.scandir(slots.slots_dir()) as entries:
        for entry in entries:
            if not entry.name.startswith("claim-") or not entry.name.endswith(".json"):
                continue
            try:
                row = decode(slots.read_shared(Path(entry.path)))
            except FileNotFoundError as exc:
                raise Busy("CPU claim changed during admission") from exc
            key = entry.name[6:-5]
            cores = row.get("cores")
            if (not ID.fullmatch(key) or row.get("id") != key or row.get("schema") != slots.SCHEMA
                    or not all(isinstance(row.get(f), str) and row[f].strip() for f in ("lane", "work_id"))
                    or not isinstance(cores, list) or not cores or any(type(n) is not int or n < 0 for n in cores)
                    or len(set(cores)) != len(cores)
                    or slots.process_state(row.get("pid"), row.get("creation_time")) != "alive"):
                raise slots.Refused(f"uncertain CPU claim {entry.name}")
            result[key] = row
    return result


def check_stops(stops):
    for path in stops:
        if present(Path(path)):
            raise slots.Refused(f"STOP present at {path}")


@contextmanager
def admission():
    """Hold the CPU decision through grant or spawn. Never wait for SQLite here."""
    with slots.Mutex():
        if slots.timed_state()["held"]:
            raise Busy("timed reservation")
        try:
            yield cpu_claims()
        except sqlite3.OperationalError as exc:
            if (getattr(exc, "sqlite_errorcode", 0) & 255) in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
                raise Busy("resource ledger busy") from exc
            raise


def check(db, key, digest, claims, *, claimed=False, running=False):
    # Re-open policy on every decision, including after CPU contention. A changed
    # reserve, path or allowance must not silently change an outstanding contract.
    limits, now = policy()
    if now != digest:
        raise slots.Refused("dev queue policy changed")
    active = []
    job = own = None
    rows = read_ledger() if db is None else db.execute("SELECT * FROM requests").fetchall()
    for row in rows:
        peer = claims.pop(row["id"], None)
        if row["id"] != key and not row["active"] and peer is None:
            # An unclaimed waiter has no reservation. Dispose of a dead
            # waiter's metadata only when the process identity is gone.
            if db is not None and slots.process_state(row["pid"], row["born"]) == "absent":
                db.execute("DELETE FROM requests WHERE id=? AND active=0", (row["id"],))
            continue
        if row["active"] not in (0, 1) or row["policy"] != digest:
            raise slots.Refused("inconsistent resource record")
        if peer is not None and (peer["pid"], peer["creation_time"], peer["lane"], peer["work_id"]) != (
                row["pid"], row["born"], row["lane"], row["work"]):
            raise slots.Refused("resource and CPU identities differ")
        demand = Demand(**decode(row["demand"]))
        demand.validate(limits.volumes)
        if row["id"] == key:
            own, job = peer, demand
            if bool(row["active"]) != running or (peer is not None) != claimed:
                raise slots.Refused("own resource and CPU states disagree")
        elif row["active"]:
            # The reservation outlives the CPU claim during normal teardown.
            # A crashed runner may have left descendants. Never reap by age or PID.
            if slots.process_state(row["pid"], row["born"]) != "alive":
                raise slots.Refused(f"inspect interrupted reservation {row['id']}")
            active.append(demand)
    if job is None:
        raise slots.Refused("missing resource request")
    for other, peer in claims.items():
        allowance = limits.legacy.get(other)
        if allowance is None or not allowance.matches(peer):
            raise Busy(f"no resource declaration for CPU claim {other}")
        active.append(allowance.demand)
    limits.check(job, active)
    if claimed:
        # Whole-host locks can be published without the CPU admission mutex.
        # Recheck after the potentially slower memory and volume probes.
        if slots.timed_state()["held"]:
            raise Busy("timed reservation")
        deadline = own["deadline_mono"]
        if not math.isfinite(deadline) or time.monotonic() >= deadline:
            raise slots.Refused("claim expired before command start")
    return limits, job


def retry_path(token):
    if not ID.fullmatch(token):
        raise ValueError("invalid dispatch token")
    return slots.slots_dir() / f".dev-queue-{token}.retry"


def dispatch(key, digest, stops, command, reuse, token=None):
    """Runs inside the CPU job, after any wait for lenders or a timed reservation."""
    if os.environ.get(slots.CLAIM_ENV) != key:
        raise slots.Refused("command must start inside its CPU claim")

    started = False

    def ready(claims):
        if key not in claims or sorted(claims[key]["cores"]) != sorted(slots.current_affinity()):
            raise slots.Refused("actual affinity differs from CPU grant")
        result = check(None, key, digest, claims, claimed=True, running=True)
        check_stops(stops)
        return result

    def start(*, env=None, prepare=None):
        nonlocal started
        with admission() as claims:
            _, demand = ready(claims)
            if env is None and demand.build_jobs:
                env = dict(os.environ, CARGO_BUILD_JOBS=str(demand.build_jobs))
            if prepare:
                prepare()
            started = True
            return subprocess.Popen(command, env=env)

    try:
        if cargo.is_cargo(command):
            # Hashing can take time. Recheck again in start() under the CPU
            # mutex, then consume the receipt and spawn before releasing it.
            with admission() as claims:
                limits, demand = ready(claims)
            os.environ["CARGO_BUILD_JOBS"] = str(demand.build_jobs)
            return cargo.run(limits.cargo_cache, command, start, report, reuse=reuse, request=key)
        return start().wait()
    except Busy as exc:
        # Only a positive, per-attempt acknowledgement of no launch permits
        # another try. A real command is free to return EXIT_HELD itself.
        if token and not started:
            slots.write_json(retry_path(token), {"id": key, "reason": str(exc)})
        raise


def needs_supervisor():
    # Windows job membership lasts until process exit. A second placement
    # must never inherit the affinity or priority of a previous claim.
    return os.name == "nt"


def schedule(args, demand, command, argv, attempt=None):
    limits, digest = policy()
    demand.validate(limits.volumes)
    if not 0 <= demand.build_jobs <= args.cores:
        raise ValueError("build jobs must fit the requested CPU count")
    if not args.lane.strip() or not args.work_id.strip() or not command:
        raise ValueError("need a lane, a work ID and a command after --")
    cargo.validate(command, demand.build_jobs, args.cargo_cache)
    if not math.isfinite(args.wait_timeout) or args.wait_timeout < 0:
        raise ValueError("wait timeout must be finite and nonnegative")
    if not 0 < args.max_seconds <= slots.BACKFILL_MAX_SECONDS:
        raise ValueError("invalid runtime limit")
    if os.environ.get(slots.CLAIM_ENV):
        raise slots.Refused("cannot nest host slot requests")
    check_stops(args.stop_file)
    if attempt is not None:
        if attempt["digest"] != digest:
            raise slots.Refused("dev queue policy changed before placement")
        return supervise(args, demand, command, limits, **attempt)

    started = time.monotonic()
    deadline = started + args.wait_timeout if args.wait_timeout else None
    key = uuid.uuid4().hex
    while True:
        token = uuid.uuid4().hex if deadline is not None else ""
        context = dict(digest=digest, started=started, key=key, token=token)
        if token and needs_supervisor():
            context["parent"] = slots.self_identity()
            worker = [sys.executable, "-I", "-B", str(Path(__file__).resolve()),
                      "_supervise", json.dumps(context), *argv]
            # Keep this caller outside the job. Never terminate a supervising
            # process on Ctrl+C while it is still draining its own tree.
            with subprocess.Popen(worker) as proc:
                code = proc.wait()
        else:
            code = supervise(args, demand, command, limits, **context)
        if code != slots.EXIT_HELD or not token or not present(retry_path(token)):
            return code
        path = retry_path(token)
        receipt = decode(slots.read_shared(path))
        if receipt.get("id") != key or not isinstance(receipt.get("reason"), str):
            raise slots.Refused("invalid prelaunch receipt")
        path.unlink()
        # The supervisor has returned the full tree and its resources.
        # Requeue with a new ID without resetting the original deadline.
        previous, key = key, uuid.uuid4().hex
        report(released=previous, started=False, retry=key, reason=receipt["reason"])
        check_stops(args.stop_file)
        if time.monotonic() >= deadline:
            raise slots.NoRoom(f"wait expired: {receipt['reason']}")
        time.sleep(min(slots.poll_seconds(), max(0.0, deadline - time.monotonic())))


def supervise(args, demand, command, limits, *, digest, started, key, token, parent=None):
    """Own one physical placement, including any waits before its grant."""
    deadline = started + args.wait_timeout if args.wait_timeout else None
    pid, born = slots.self_identity()
    acquired = expires = None
    returned = False
    reason = None

    def check_wait():
        if parent and slots.process_state(*parent) != "alive":
            raise slots.Refused("submitting process is gone")
        check_stops(args.stop_file)
        if deadline is not None and time.monotonic() >= deadline:
            raise slots.NoRoom(f"wait expired: {reason or 'CPU admission'}")

    def admit(claim):
        nonlocal acquired, expires
        if claim["id"] != key:
            raise slots.Refused("unexpected CPU claim")
        with admission() as claims, transaction(timeout=0) as db:
            expires = claims[key]["deadline_mono"]
            check(db, key, digest, claims, claimed=True)
            check_wait()
            db.execute("UPDATE requests SET active=1 WHERE id=?", (key,))
        acquired = time.monotonic()
        report(admitted=key, cores=claim["cores"], queued_seconds=round(acquired - started, 3))

    with transaction() as db:
        db.execute("INSERT INTO requests VALUES (?,?,?,?,?,?,?,0)",
                   (key, pid, born, args.lane, args.work_id, digest, json.dumps(asdict(demand))))
    try:
        while True:
            check_wait()
            try:
                # Do not publish a CPU ticket just to wait for RAM or a compiler.
                # Recheck in on_claim. Losing a race returns the CPUs before waiting.
                with admission() as claims, transaction(timeout=0) as db:
                    check(db, key, digest, claims)
                wrapped = [sys.executable, "-I", "-B", str(Path(__file__).resolve()), "_dispatch",
                           key, digest, json.dumps(args.stop_file), str(int(args.cargo_cache)), token, *command]
                check_wait()
                code = slots.run(args.lane, args.work_id, args.cores, wrapped,
                                 claim_id=key, priority="below_normal", on_claim=admit,
                                 wait=deadline is not None,
                                 wait_timeout=deadline - time.monotonic() if deadline is not None else None,
                                 max_seconds=args.max_seconds, on_overdue="kill")
                returned = True
                if code == slots.EXIT_HELD and token and present(retry_path(token)):
                    return code
                if args.cargo_cache and code == 0 and time.monotonic() < expires:
                    cargo.publish(limits.cargo_cache, key)
                break
            except Busy as exc:
                if acquired is not None:
                    raise
                if deadline is None:
                    raise slots.NoRoom(str(exc)) from exc
                if reason != str(exc):
                    reason = str(exc)
                    report(waiting=key, reason=reason)
                check_wait()
                time.sleep(min(slots.poll_seconds(), max(0.0, deadline - time.monotonic())))
    finally:
        # A CPU supervisor that did not return cannot prove its entire tree
        # is gone. Keep any active reservation for explicit inspection.
        with transaction() as db:
            db.execute("DELETE FROM requests WHERE id=? AND (active=0 OR ?)", (key, returned))
    report(released=key, exit_code=code, run_seconds=round(time.monotonic() - acquired, 3),
           total_seconds=round(time.monotonic() - started, 3))
    return code


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    try:
        if argv[:1] == ["_dispatch"]:
            return dispatch(argv[1], argv[2], json.loads(argv[3]), argv[6:], argv[4] == "1", argv[5])
        attempt = None
        if argv[:1] == ["_supervise"]:
            attempt, argv = decode(argv[1]), argv[2:]
        if argv == ["--status"]:
            print(json.dumps(status(), indent=2))
            return 0
        parser = argparse.ArgumentParser(description=__doc__, epilog="Use --status alone to inspect reservations.")
        parser.add_argument("--lane", required=True)
        parser.add_argument("--work-id", required=True)
        parser.add_argument("--cores", required=True, type=int)
        parser.add_argument("--ram-mib", required=True, type=int)
        parser.add_argument("--commit-mib", required=True, type=int)
        parser.add_argument("--write-mib", required=True, action="append", metavar="VOLUME=MIB")
        parser.add_argument("--build-jobs", default=0, type=int)
        parser.add_argument("--max-seconds", required=True, type=float)
        parser.add_argument("--wait-timeout", default=0, type=float, help="queue seconds, default no wait")
        # Every stage inherits the submitting directory. Preserve the kernel's
        # path traversal, including '..' following a symlink and later retargets.
        parser.add_argument("--stop-file", action="append", default=[])
        parser.add_argument("--cargo-cache", action="store_true", help="use verified, isolated Cargo targets")
        if "--" not in argv:
            parser.error("expected -- COMMAND ...")
        sep = argv.index("--")
        args = parser.parse_args(argv[:sep])
        command = slots.child_command(argv[sep + 1:])
        writes = {}
        for pair in args.write_mib:
            label, amount = pair.split("=", 1)
            if label in writes:
                raise ValueError(f"duplicate volume {label}")
            writes[label] = int(amount)
        target = os.path.normcase(str(Path.cwd().resolve())) if cargo.is_cargo(command) else None
        demand = Demand(args.ram_mib, args.commit_mib, writes, args.build_jobs, target)
        return schedule(args, demand, command, argv, attempt)
    except (Busy, slots.NoRoom) as exc:
        report(no_room=str(exc))
        return slots.EXIT_HELD
    except (slots.Refused, OSError, sqlite3.Error, subprocess.CalledProcessError,
            ValueError, TypeError, KeyError, RecursionError) as exc:
        report(refused=str(exc))
        return slots.EXIT_REFUSED


def finish(code):
    # On Windows CPython 3.11 converts sys.exit's argument through a signed
    # C long. Keep all DWORD bits instead of overflowing to the error sentinel.
    if os.name == "nt" and code >= 1 << 31:
        code -= 1 << 32
    # Preserve a signal exit across both process boundaries. Passing -N to
    # sys.exit would instead report a normal exit with code 256-N.
    if os.name == "posix" and code < 0:
        sig = -code
        if sig not in (signal.SIGKILL, signal.SIGSTOP):
            signal.signal(sig, signal.SIG_DFL)
        signal.pthread_sigmask(signal.SIG_UNBLOCK, {sig})
        os.kill(os.getpid(), sig)
    sys.exit(code)


if __name__ == "__main__":
    finish(main())
