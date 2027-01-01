"""Capacity checks for ordinary jobs. All quantities are integer MiB, except build jobs."""
from __future__ import annotations

import ctypes
import json
import math
import os
import re
import shutil
import stat
import sys
import time
from contextlib import ExitStack
from dataclasses import dataclass
from pathlib import Path


MIB = 1024 * 1024
ID = re.compile(r"[0-9a-f]{32}")


class Busy(Exception):
    """A new job cannot start yet. Existing jobs retain their reservations."""


def _unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate field {key!r}")
        result[key] = value
    return result


def decode(raw: str | bytes) -> dict:
    value = json.loads(raw, object_pairs_hook=_unique)
    if not isinstance(value, dict):
        raise ValueError("expected a JSON object")
    return value


def count(value, name, minimum=0, maximum=2**43 - 1):
    if type(value) is not int or not minimum <= value <= maximum:
        raise ValueError(f"invalid {name}, expected an integer from {minimum} to {maximum}")
    return value


def path_value(value):
    if not isinstance(value, str) or not Path(value).is_absolute():
        raise ValueError("host paths must be absolute")
    return Path(value)


def present(path: Path) -> bool:
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def directory_identity(path: Path) -> dict:
    """Bind a local directory by its absolute spelling and filesystem identity."""
    info = path.lstat()
    if (not path.is_absolute() or not stat.S_ISDIR(info.st_mode) or not info.st_ino
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or path.resolve(strict=True) != path):
        raise ValueError("uncertain dev queue directory")
    device = info.st_dev
    if os.name == "nt":
        if ctypes.windll.kernel32.GetDriveTypeW(path.anchor) != 3:  # DRIVE_FIXED
            raise ValueError("use a local fixed drive for the dev queue")
        # Python 3.11 reports the 32-bit volume serial, newer Windows
        # interpreters can also expose the upper half of the serial.
        device &= 0xFFFFFFFF
    return {"path": str(path), "device": device, "inode": info.st_ino}


def bound_directory(binding: dict) -> Path:
    path = path_value(binding["path"])
    if directory_identity(path) != binding:
        raise ValueError("dev queue directory identity changed")
    return path


def compiler_busy(path: Path) -> bool:
    # The marker itself can be a directory. Nobody other than the owner
    # clears it, even if its contents look stale or cannot be read.
    info = path.parent.lstat()
    if (not stat.S_ISDIR(info.st_mode)
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or path.parent.resolve(strict=True) != path.parent):
        raise ValueError("uncertain compiler marker directory")
    return present(path)


def available_memory() -> tuple[int, int]:
    """Free physical memory and available commit. Round down and never assume free swap."""
    if os.name == "nt":
        class MemoryStatus(ctypes.Structure):
            _fields_ = [("length", ctypes.c_uint32), ("load", ctypes.c_uint32),
                        ("total", ctypes.c_uint64), ("available", ctypes.c_uint64),
                        ("commit_limit", ctypes.c_uint64), ("commit_available", ctypes.c_uint64),
                        ("virtual", ctypes.c_uint64), ("free_virtual", ctypes.c_uint64),
                        ("extended", ctypes.c_uint64)]

        info = MemoryStatus()
        info.length = ctypes.sizeof(info)
        if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(info)):
            raise ctypes.WinError()
        return info.available // MIB, info.commit_available // MIB
    if sys.platform == "linux":
        fields = {}
        for line in Path("/proc/meminfo").read_text(encoding="ascii").splitlines():
            if m := re.fullmatch(r"(MemAvailable|CommitLimit|Committed_AS):\s+(\d+) kB", line):
                fields[m[1]] = int(m[2])
        if len(fields) != 3:
            raise ValueError("cannot read memory and commit from /proc/meminfo")
        commit = fields["CommitLimit"] - fields["Committed_AS"]
        return fields["MemAvailable"] // 1024, max(0, commit // 1024)
    raise ValueError("memory accounting needs Windows or Linux")


@dataclass(frozen=True)
class Demand:
    ram_mib: int
    commit_mib: int
    writes_mib: dict[str, int]
    build_jobs: int
    target: str | None = None

    def validate(self, volumes):
        count(self.ram_mib, "RAM", 1)
        count(self.commit_mib, "commit", 1)
        count(self.build_jobs, "build jobs", 0, 4)
        if not isinstance(self.writes_mib, dict) or not self.writes_mib:
            raise ValueError("declare writes on at least one configured volume")
        for label, amount in self.writes_mib.items():
            if label not in volumes:
                raise ValueError(f"unknown volume {label!r}")
            count(amount, f"writes to {label}")
        if self.target is not None and (not self.build_jobs or not isinstance(self.target, str)
                                        or not self.target):
            raise ValueError("a reusable target needs a build budget")


@dataclass(frozen=True)
class Legacy:
    pid: int
    creation_time: int
    lane: str
    work_id: str
    demand: Demand

    @classmethod
    def load(cls, row, volumes):
        if (not isinstance(row, dict) or row.keys() != {"pid", "creation_time", "lane", "work_id", "demand"}
                or not all(isinstance(row[f], str) and row[f].strip() for f in ("lane", "work_id"))
                or not isinstance(row["demand"], dict) or "target" in row["demand"]):
            raise ValueError("invalid legacy claim declaration")
        demand = Demand(**row["demand"])
        demand.validate(volumes)
        return cls(count(row["pid"], "pid", 1), count(row["creation_time"], "birth", 1, 2**63 - 1),
                   row["lane"], row["work_id"], demand)

    def matches(self, row):
        return (self.pid, self.creation_time, self.lane, self.work_id) == (
            row["pid"], row["creation_time"], row["lane"], row["work_id"])


@dataclass(frozen=True)
class Policy:
    ram_reserve_mib: int
    commit_reserve_mib: int
    build_jobs: int
    volumes: dict[str, tuple[Path, int]]
    compiler_locks: tuple[Path, ...]
    legacy: dict[str, Legacy]
    cargo_cache: Path | None
    legacy_dir: Path | None
    receipts_dir: Path | None
    windows_rustc_memory: bool = False

    @classmethod
    def load(cls, data: dict) -> Policy:
        required = {"version", "ram_reserve_mib", "commit_reserve_mib", "build_jobs", "volumes"}
        optional = {"compiler_locks", "legacy", "legacy_dir", "receipts_dir", "cargo_cache",
                    "windows_rustc_memory"}
        if not required <= data.keys() or data.keys() - required - optional:
            raise ValueError("missing or unexpected dev queue policy fields")
        if type(data.get("windows_rustc_memory", False)) is not bool:
            raise ValueError("windows_rustc_memory must be a boolean")
        count(data["version"], "policy version", 1, 1)
        if not isinstance(data["volumes"], dict) or not data["volumes"]:
            raise ValueError("configure at least one volume")
        volumes = {}
        devices = set()
        for label, row in data["volumes"].items():
            if (not re.fullmatch(r"[a-z][a-z0-9_-]*", label) or not isinstance(row, dict)
                    or row.keys() != {"path", "reserve_mib"}):
                raise ValueError(f"invalid volume {label!r}")
            path = path_value(row["path"]).resolve(strict=True)
            device = path.stat().st_dev
            if not path.is_dir() or device in devices:
                raise ValueError(f"not a distinct volume directory: {label}")
            devices.add(device)
            volumes[label] = path, count(row["reserve_mib"], f"reserve for {label}")
        locks = data.get("compiler_locks", [])
        legacy = data.get("legacy", {})
        if not isinstance(locks, list) or not isinstance(legacy, dict):
            raise ValueError("invalid compiler_locks or legacy records")
        allowances = {}
        for key, row in legacy.items():
            if not ID.fullmatch(key):
                raise ValueError("legacy budgets must name individual claim IDs")
            allowances[key] = Legacy.load(row, volumes)
        folders = {}
        for name in ("cargo_cache", "legacy_dir", "receipts_dir"):
            if name in data:
                path = path_value(data[name]).resolve(strict=True)
                if not path.is_dir() or path.stat().st_dev not in devices or path in folders.values():
                    raise ValueError(f"{name} must be a separate directory on a configured volume")
                folders[name] = path
        return cls(count(data["ram_reserve_mib"], "RAM reserve"),
                   count(data["commit_reserve_mib"], "commit reserve"),
                   count(data["build_jobs"], "host build jobs", 0, 4),
                   volumes, tuple(map(path_value, locks)), allowances,
                   folders.get("cargo_cache"), folders.get("legacy_dir"), folders.get("receipts_dir"),
                   data.get("windows_rustc_memory", False))

    def declaration(self, key: str) -> Legacy | None:
        """Look up one exact live ID, never a lane default or a waiting job."""
        fixed = self.legacy.get(key)
        if self.legacy_dir is not None:
            path = self.legacy_dir / f"{key}.json"
            if present(path):
                if fixed is not None or path.resolve(strict=True) != path:
                    raise ValueError(f"ambiguous legacy declaration {key}")
                return Legacy.load(decode(path.read_bytes()), self.volumes)
        return fixed

    def check(self, job: Demand, active: list[Demand], *, build_claim=None, owners=()) -> None:
        """Charge each admitted job once, even while suspended or draining.

        Always reserve full writes. Only a verified running compiler can
        reduce prospective memory growth. Queued jobs consume nothing.
        """
        job.validate(self.volumes)
        if job.build_jobs > self.build_jobs:
            raise ValueError("requested build jobs exceed host limit")
        if job.target is not None:
            if self.cargo_cache is None:
                raise ValueError("no cargo_cache configured")
            if not any(job.writes_mib.get(name) and path.stat().st_dev == self.cargo_cache.stat().st_dev
                       for name, (path, _) in self.volumes.items()):
                raise ValueError("declare writes to the Cargo cache volume")
            if any(other.target == job.target for other in active):
                raise Busy("Cargo target in use")
        if job.build_jobs:
            if sum(other.build_jobs for other in active) + job.build_jobs > self.build_jobs:
                raise Busy("compiler capacity")
        ram, commit = available_memory()
        demand = [job, *active]
        need_ram = sum(d.ram_mib for d in demand) + self.ram_reserve_mib
        need_commit = sum(d.commit_mib for d in demand) + self.commit_reserve_mib
        if (self.windows_rustc_memory and build_claim is not None
                and (need_ram > ram or need_commit > commit)):
            builds = [d for d in active if d.build_jobs]
            if len(builds) == 1:
                ram, commit = _with_compiler(build_claim, owners, builds[0], (ram, commit))
        if need_ram > ram:
            raise Busy("RAM")
        if need_commit > commit:
            raise Busy("commit")
        for label, (path, reserve) in self.volumes.items():
            if not job.writes_mib.get(label):
                continue
            needed = sum(d.writes_mib.get(label, 0) for d in demand)
            if (needed + reserve) * MIB > shutil.disk_usage(path).free:
                raise Busy(f"disk {label}")
        if job.build_jobs and any(compiler_busy(path) for path in self.compiler_locks):
            raise Busy("external compiler lock")


def _rustc_path(table, root, owners):
    """Return just one unambiguous path, supervisor first. PIDs alone are not proof."""
    if root not in table or root not in owners or len(set(owners)) != len(owners):
        return ()
    result = ()
    for pid, (_, name) in table.items():
        if name != "rustc.exe":
            continue
        path = []
        while pid and pid in table and pid not in path:
            path.append(pid)
            pid = table[pid][0]
        if root not in path:
            continue
        if result or pid in path or set(path).intersection(owners) != {root}:
            return ()
        result = tuple(reversed(path[:path.index(root) + 1]))
    return result if len(result) > 1 else ()


class _Counters(ctypes.Structure):
    # PROCESS_MEMORY_COUNTERS_EX2. Neither peak nor shared pages are private usage.
    _fields_ = [("cb", ctypes.c_uint32), ("faults", ctypes.c_uint32),
                ("peak", ctypes.c_size_t), ("working", ctypes.c_size_t),
                ("quotas", ctypes.c_size_t * 4), ("charge", ctypes.c_size_t),
                ("peak_charge", ctypes.c_size_t), ("private", ctypes.c_size_t),
                ("resident", ctypes.c_size_t), ("shared", ctypes.c_uint64)]


def _private_memory(slots, handle):
    query = slots._fn(slots._k32, "K32GetProcessMemoryInfo", ctypes.c_int, slots.HANDLE,
                      ctypes.POINTER(_Counters), ctypes.c_uint32)
    info = _Counters()
    info.cb = ctypes.sizeof(info)
    if (not query(handle, ctypes.byref(info), info.cb) or info.cb != ctypes.sizeof(info)
            or not 0 < info.resident <= info.working or not info.private):
        raise OSError("private compiler memory unavailable")
    return info.resident, info.private, info.faults


def _with_compiler(claim, owners, build, free):
    """Only try the shortfall path on an opted-in native Windows installation."""
    if os.name != "nt" or ctypes.sizeof(ctypes.c_void_p) != 8:
        return free
    import host_slots_v1 as slots
    try:
        return _sample_compiler(slots, claim, owners, build, free)
    except (OSError, AttributeError, OverflowError):
        # Access denied, unsupported counters, disappearing process, etc.
        return free


def _sample_compiler(slots, claim, owners, build, free):
    deadline = claim.get("deadline_mono")
    if (claim.get("state") != "running" or claim.get("background") is not False
            or claim.get("shared", False) is not False or claim.get("draining", False) is not False
            or type(deadline) not in (float, int) or not math.isfinite(deadline)
            or deadline <= time.monotonic() or max(claim["cores"]) >= 64):
        return free
    root = claim["pid"]
    path = _rustc_path(slots.process_table(), root, owners)
    if not path:
        return free
    mask = sum(1 << cpu for cpu in claim["cores"])
    with ExitStack() as stack:
        handles = []
        previous = 0
        for pid in path:
            h = slots._OpenProcess(slots.PROCESS_QUERY_LIMITED_INFORMATION | slots.SYNCHRONIZE, False, pid)
            if not h:
                return free
            stack.callback(slots._CloseHandle, h)
            birth = slots._creation_of(h)
            if not birth or birth <= previous or (pid == root and birth != claim["creation_time"]):
                return free
            previous = birth
            handles.append(h)
        # The first snapshot may describe a recycled PID. Check every edge
        # again while holding all the corresponding live process handles.
        if path != _rustc_path(slots.process_table(), root, owners):
            return free
        for h in handles:
            actual, system = ctypes.c_size_t(), ctypes.c_size_t()
            if (not slots._GetProcessAffinityMask(h, ctypes.byref(actual), ctypes.byref(system))
                    or actual.value != mask):
                return free

        # Never add across workers or take a measurement from an earlier
        # decision. Require stable private counters on both sides of two
        # fresh OS reads. A stale, shrinking or over-budget sample gives no relief.
        start = time.monotonic()
        worker = handles[-1]
        before = _private_memory(slots, worker)
        first = available_memory()
        middle = _private_memory(slots, worker)
        last = available_memory()
        after = _private_memory(slots, worker)
        resident, private, _ = before
        if (before != middle or before != after or not 0 < resident <= private
                or resident > build.ram_mib * MIB
                or private > build.commit_mib * MIB
                # Cargo may have started another compiler during sampling.
                or path != _rustc_path(slots.process_table(), root, owners)
                or any(slots._WaitForSingleObject(h, 0) != slots.WAIT_TIMEOUT for h in handles)):
            return free
        end = time.monotonic()
        if end >= deadline or end - start > 0.1:
            return free
        # Untouched commit can be released and recommitted between reads
        # without a page fault. Only use the resident subset of private
        # commit. Returning a removed page to the worker's working set
        # requires a fault, which invalidates this sample above.
        credit = resident // MIB
        return (min(free[0], first[0], last[0]) + credit,
                min(free[1], first[1], last[1]) + credit)
