"""One foreground controller for the draft. No branch, image, flags or budget inputs."""

import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import stat
import subprocess
import sys
import time
import tomllib

import contract as c
import hosted as h  # Only the content-verified public resource primitives, never its launcher.


GiB = 2**30
INVENTORY = ("ps", "-aq", "--no-trunc")
LIMITS = {"minimum_start_free_bytes": 163 * GiB // 2, "free_floor_bytes": 121 * GiB // 2,
          "owned_build_bytes": 5 * GiB, "owned_swap_bytes": 16 * GiB, "total_bytes": 21 * GiB,
          "minimum_host_available_ram_bytes": GiB, "wall_seconds": 6600, "cleanup_reserve_seconds": 120,
          "container_memory_bytes": 12 * GiB, "cpus": 4, "cargo_jobs": 4, "poll_seconds": 2}
OPERATIONS = {"setup", "cgroup_create", "swap_enable", "daemon_start", "image_pull", "image_freeze",
              "container_create", "container_start", "container_wait", "container_inspect", "container_retire",
              "workspace_create", "arm_verify", "workspace_retire", "daemon_retire", "cgroup_retire",
              "swap_retire", "scratch_retire", "cleanup", "pair_verify", "seal", "runtime_admission"}
RESOURCE_ERRORS = {
    "hosted build wall limit reached": "wall_limit", "wall limit reserved for cleanup": "build_deadline",
    "selected volume fell below 60.5 GiB free": "free_floor",
    "owned build growth exceeded 5 GiB excluding the swapfile": "build_growth",
    "selected volume growth exceeded 21 GiB including the swapfile": "total_growth",
    "host available RAM fell below 1 GiB": "ram_floor", "hosted build STOP present": "stop_present",
    "arm STOP present": "stop_present", "scratch STOP retained": "stop_present",
    "job cancelled": "cancelled", "private daemon exited": "daemon_exited",
    "swap identity changed": "swap_identity", "volume changed": "volume_identity",
    "live mount below scratch": "residual_mount", "owned command timed out": "command_timeout",
    "unexpected container in private daemon": "container_identity", "owned cgroup changed": "cgroup_identity",
    "private daemon changed": "daemon_identity", "cgroup did not drain": "cgroup_populated",
    "host runtime visible": "runtime_isolation", "unexpected runtime storage": "runtime_storage",
    "unverified managed runtime": "runtime_identity", "runtime still live": "runtime_survived",
    "unexpected engine helper": "engine_helper", "engine did not settle": "engine_busy",
    "ancestor controllers not delegated": "controller_scope",
}
REASONS = {*RESOURCE_ERRORS.values(), *c.BUILD_EXITS.values(), "command_failed", "container_exit",
           "container_oom", "container_state", "daemon_forced", "cleanup_timeout", "incomplete_cleanup",
           "io_error", "invalid_evidence"}


class Rejected(ValueError):
    pass


class ProcessExiting(ValueError):
    """A proc entry vanished or is empty. Only an already held handle can confirm exit."""


class ParentChanged(ValueError):
    """Reparenting is admissible only after the original dockerd has exited."""


class HelperTransition(ValueError):
    """Repeat the ownership check before any Docker use or daemon signal."""


def reason(exc):
    if isinstance(exc, Rejected) and exc.args and isinstance(exc.args[0], str) and exc.args[0] in REASONS:
        return exc.args[0]
    if isinstance(exc, OSError):
        return "io_error"
    if isinstance(exc, ValueError) and len(exc.args) == 1 and isinstance(exc.args[0], str):
        return RESOURCE_ERRORS.get(exc.args[0], "invalid_evidence")
    return "invalid_evidence"


def failure(arm, operation, code):
    # Only fixed identifiers can reach the log, even on malformed control output.
    return {"arm": arm if arm in ("host", "prepare", *c.ARMS) else "host",
            "operation": operation if operation in OPERATIONS else "setup",
            "reason": code if code in REASONS else "invalid_evidence"}


def choose(snapshot):
    volumes = snapshot["volumes"]
    c.require(volumes, "no eligible volume")
    best = max(volumes, key=lambda volume: volume["free"])
    c.require(best["free"] >= LIMITS["minimum_start_free_bytes"], "need 81.5 GiB free before staging")
    c.require(snapshot["ram"] >= h.RAM_FLOOR, "need 1 GiB available RAM")
    return best


class Budget(h.Resources):
    def __init__(self, root, started, samples):
        super().__init__(root, h.MAX_WALL)
        self.deadline = started + h.MAX_WALL
        first = choose(samples[0])
        self.device = first["device"]
        self.initial_free = first["free"]
        self.min_free = min(v["free"] for s in samples for v in s["volumes"] if v["path"] == first["path"])
        self.min_ram = min(s["ram"] for s in samples)
        self.cancelled = None
        self.failures = []
        self.closing = False
        self.releasing = False
        self.cleanup_end = self.deadline
        self.arm, self.operation = "host", "setup"
        self.swap_id = None
        self.daemon = None
        self.root_id = directory_id(root)
        c.require(root.parent == Path(first["path"]) and root.is_dir() and root.resolve() == root
                  and root.stat().st_dev == self.device, "wrong admission volume")

    def cancel(self, signum, _frame):
        # Never interrupt creation of an owned resource or a cleanup operation.
        self.cancelled = signum

    def at(self, operation, arm=None):
        self.operation = operation
        if arm is not None:
            self.arm = arm

    def fail(self, code):
        event = failure(self.arm, self.operation, code)
        if len(self.failures) < 12 and event not in self.failures:
            self.failures.append(event)

    def end(self, duration=None):
        limit = self.cleanup_end if self.closing or self.releasing else self.deadline - LIMITS["cleanup_reserve_seconds"]
        return limit if duration is None else min(limit, time.monotonic() + duration)

    def check_root(self):
        c.require(directory_id(self.root) == self.root_id and self.root_id[0] == self.device, "volume changed")
        refuse_mounts(self.root)

    def sample(self):
        try:
            self.check_root()
            swap = self.root / "swapfile"
            if self.swap_id is not None or os.path.lexists(swap):
                c.require(self.swap_id == inode(swap), "swap identity changed")
            super().check()
            c.require(not any(os.path.lexists(self.root / "work" / arm / "STOP") for arm in c.ARMS),
                      "arm STOP present")
            c.require(self.cancelled is None, "job cancelled")
            if self.closing:
                if time.monotonic() >= self.cleanup_end:
                    raise Rejected("cleanup_timeout")
            else:
                c.require(time.monotonic() < self.deadline - LIMITS["cleanup_reserve_seconds"],
                          "wall limit reserved for cleanup")
                c.require(self.daemon is None or self.daemon.poll() is None, "private daemon exited")
        except Exception as exc:
            self.fail(reason(exc))
        if not self.closing and not self.releasing and self.failures:
            raise Rejected(self.failures[0]["reason"])


def file_id(path):
    meta = path.stat()
    return meta.st_dev, meta.st_ino


def directory_id(path):
    c.require(path.resolve(strict=True) == path and path.is_dir(), "unsafe directory")
    return file_id(path)


def mounts(proc):
    rows = (proc / "mountinfo").read_text().splitlines()
    if not rows and proc != Path("/proc/self"):
        raise ProcessExiting("missing mount inventory")
    c.require(rows, "missing mount inventory")
    for row in rows:
        fields = row.split()
        point = Path(re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), fields[4]))
        c.require(point.is_absolute(), "invalid mount path")
        yield point, fields[6:fields.index("-")]


def refuse_mounts(path):
    for point, _ in mounts(Path("/proc/self")):
        c.require(not point.is_relative_to(path), "live mount below scratch")


def parent_controllers(root):
    # cgroupfs runtimes may request every available controller on the way
    # down. Require all of them already enabled outside the new subtree.
    available = frozenset((root / "cgroup.controllers").read_text().split())
    enabled = frozenset((root / "cgroup.subtree_control").read_text().split())
    c.require({"memory", "cpu"} <= available == enabled, "ancestor controllers not delegated")
    return directory_id(root), available


# Only the unshared launcher binds these paths. The controller always observes
# the shim sockets in /run and the opt plugin's /opt/containerd on the admitted device.
PRIVATE_ROOTS = {Path("/run"): "run", Path("/var/lib"): "lib", Path("/opt"): "opt"}
SYSTEM_SOCKET = Path("containerd/containerd.sock")


def check_private_mounts(scratch, entries):
    for point, flags in entries:
        if point.is_relative_to(scratch.parent):
            c.require(any(point.is_relative_to(scratch / name) for name in ("exec", "data")),
                      "live mount below scratch")
        if any(path.is_relative_to(point) for path in (scratch, *PRIVATE_ROOTS)):
            c.require(not any(flag.startswith(("shared:", "master:", "propagate_from:")) for flag in flags),
                      "private daemon changed")


def absent(path):
    try:
        path.lstat()
    except FileNotFoundError:
        return True
    return False


def runtime_roots(work, owned, view):
    for target, name in PRIVATE_ROOTS.items():
        source = work / name
        c.require(directory_id(source) == owned[source] == file_id(view / target.relative_to("/")),
                  "host runtime visible")
    # Inspect the process view as well as the backing directory. A nested
    # mount must not reintroduce the system listener under the private bind.
    for run in (work / "run", view / "run"):
        c.require(not (run / "containerd").is_symlink() and absent(run / SYSTEM_SOCKET),
                  "host runtime visible")


def preserve_resolver(run):
    # Ubuntu can point /etc/resolv.conf into /run. Carry only the regular
    # resolver files into scratch, never sockets, service directories or links.
    resolver = Path("/etc/resolv.conf").resolve(strict=True)
    if not resolver.is_relative_to("/run"):
        c.require(not any(resolver.is_relative_to(p) for p in PRIVATE_ROOTS), "host runtime visible")
        return
    allowed = (Path("/run/systemd/resolve/resolv.conf"), Path("/run/systemd/resolve/stub-resolv.conf"))
    c.require(resolver in allowed, "host runtime visible")
    for source in allowed:
        if absent(source):
            continue
        c.require(source.resolve(strict=True) == source and source.is_file() and source.stat().st_size <= 65536,
                  "host runtime visible")
        target = run / source.relative_to("/run")
        target.parent.mkdir(parents=True, exist_ok=True)
        with source.open("rb") as reader, target.open("xb") as writer:
            data = reader.read(65537)
            c.require(0 < len(data) <= 65536, "host runtime visible")
            writer.write(data)


def private_exec(work, proof, command):
    # Reached only after unshare --mount --propagation private, before
    # dockerd gets any opportunity to select the runner's containerd.
    proc = Path("/proc/self")
    c.require(file_id(proc / "ns/mnt") != tuple(proof["controller"]), "host runtime visible")
    check_private_mounts(work, mounts(proc))
    owned = {work / name: tuple(proof[name]) for name in PRIVATE_ROOTS.values()}
    for target, name in PRIVATE_ROOTS.items():
        source = work / name
        c.require(target.resolve(strict=True) == target and not work.is_relative_to(target)
                  and directory_id(source) == owned[source] and not any(source.iterdir()),
                  "host runtime visible")
    preserve_resolver(work / "run")
    for target, name in PRIVATE_ROOTS.items():
        subprocess.run([h.executable("mount"), "--no-mtab", "--bind", work / name, target],
                       check=True, timeout=5, stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    runtime_roots(work, owned, Path("/"))
    c.require(Path("/var/run").samefile("/run") and Path("/etc/resolv.conf").is_file()
              and absent(work / "exec/containerd") and absent(work / "data/containerd"),
              "host runtime visible")
    c.require(c.pin(work / "daemon.json") == proof["config"] and not any(
        arg.startswith("--containerd") for arg in command), "private daemon changed")
    os.execv(command[0], command)


def inode(path):
    c.require(not path.is_symlink() and path.is_file() and path.stat().st_nlink == 1, "unsafe owned path")
    meta = path.stat()
    return meta.st_dev, meta.st_ino


def runtime_paths(work, config):
    # Only accept the managed service's explicit roots, with no inherited
    # configuration, alternate gRPC service or cgroup reassignment.
    data, state = work / "data/containerd", work / "exec/containerd"
    known = {"version", "root", "state", "temp", "plugin_dir", "disabled_plugins", "required_plugins",
             "oom_score", "imports", "grpc", "ttrpc", "debug", "metrics", "plugins", "cgroup",
             "proxy_plugins", "timeouts", "stream_processors"}
    grpc = config["grpc"]
    c.require(config.keys() <= known and type(config["version"]) is int and config["version"] in (2, 3)
              and not config.get("temp") and not config.get("imports") and not config.get("plugin_dir")
              and not config.get("proxy_plugins") and not config.get("stream_processors")
              and not config.get("cgroup", {}).get("path") and not grpc.get("tcp_address")
              and not config.get("metrics", {}).get("address")
              and grpc["address"] == str(state / "containerd.sock"), "unexpected runtime storage")
    for name in ("debug", "ttrpc"):
        address = config.get(name, {}).get("address")
        c.require(not address or (Path(address).parent == state and Path(address).name not in (".", "..")),
                  "unexpected runtime storage")
    # A bare relative path is also an override. Do not let a plugin resolve
    # such a value against the daemon's working directory.
    path_keys = ("path", "root", "address", "dir", "directory", "file", "socket", "state", "cwd", "temp")
    pending = [("plugins", config.get("plugins", {}))]
    while pending:
        key, item = pending.pop()
        if isinstance(item, dict):
            pending.extend(item.items())
        elif isinstance(item, list):
            pending.extend((key, value) for value in item)
        elif isinstance(item, str) and item and ("/" in item or "\\" in item or key.lower().endswith(path_keys)):
            path = Path(item)
            c.require(path.is_absolute() and ".." not in path.parts and any(path.is_relative_to(p) for p in (data, state)),
                      "unexpected runtime storage")
    root, scratch = Path(config["root"]), Path(config["state"])
    c.require(root in (data, data / "daemon") and scratch in (state, state / "daemon"),
              "unexpected runtime storage")
    return root, scratch


def process_stamp(raw, pid, parent):
    # /proc/PID/stat field 22 is the start time. The command may contain ')'.
    prefix, _, tail = raw.rpartition(")")
    fields = tail.split()
    if not raw or (fields and fields[0] in ("Z", "X")):
        raise ProcessExiting("unverified managed runtime")
    c.require(prefix.startswith(f"{pid} (") and len(fields) >= 20 and int(fields[19]) > 0,
              "unverified managed runtime")
    if parent is not None and int(fields[1]) != parent:
        raise ParentChanged("unverified managed runtime")
    return int(fields[19])


def check_runtime_command(raw, config):
    # Only the private config can select state, storage, plugins or listeners.
    # A logging option cannot supply an alternate configuration or address.
    if not raw:
        raise ProcessExiting("unverified managed runtime")
    args = raw.split(b"\0")
    c.require(args[-1] == b"" and os.path.basename(args[0]) == b"containerd", "unverified managed runtime")
    args = iter(args[1:-1])
    flags = {}
    for arg in args:
        name, joined, value = arg.partition(b"=")
        c.require(name in (b"--config", b"--log-level", b"--log-format") and name not in flags,
                  "unverified managed runtime")
        flags[name] = value if joined else next(args, None)
    c.require(flags.get(b"--config") == os.fsencode(config)
              and flags.get(b"--log-level", b"info") in (b"trace", b"debug", b"info", b"warn", b"error")
              and flags.get(b"--log-format", b"text") in (b"text", b"json"), "unverified managed runtime")


def listener_id(proc, path):
    # The inode of the socket file is distinct from that of the open listener.
    # Match the unique listening stream by path and prove its fd belongs to PID.
    meta = path.lstat()
    c.require(stat.S_ISSOCK(meta.st_mode) and meta.st_uid == 0 and meta.st_nlink == 1,
              "unverified managed runtime")
    listeners = []
    for line in (proc / "net/unix").read_text(errors="surrogateescape").splitlines():
        fields = line.split(maxsplit=7)
        if len(fields) == 8 and fields[7] == str(path) and fields[3:6] == ["00010000", "0001", "01"]:
            listeners.append(int(fields[6]))
    c.require(len(listeners) == 1, "unverified managed runtime")
    for descriptor in (proc / "fd").iterdir():
        try:
            if os.readlink(descriptor) == f"socket:[{listeners[0]}]":
                return meta.st_dev, meta.st_ino, listeners[0]
        except FileNotFoundError:
            continue  # An unrelated short-lived fd closed during enumeration.
    raise Rejected("runtime_identity")


def proc_dir(pid):
    return Path("/proc") / str(pid)


def proc_loss(exc, pid):
    # A missing scratch or cgroup file must never turn into an exit wait.
    return isinstance(exc, ProcessExiting) or not exc.filename or Path(exc.filename).is_relative_to(proc_dir(pid))


def check_retiring_file(path, identity, contents=None):
    # Removal can race the read. A live replacement is never evidence of exit.
    try:
        meta = path.lstat()
        kind = stat.S_ISREG if contents is not None else stat.S_ISSOCK
        c.require(kind(meta.st_mode) and meta.st_nlink == 1 and (meta.st_dev, meta.st_ino) == identity,
                  "unverified managed runtime")
        if contents is not None:
            c.require(meta.st_size <= 131072 and contents(path.read_bytes()), "unverified managed runtime")
    except FileNotFoundError:
        c.require(absent(path), "unverified managed runtime")


def pidfd_alive(fd, wait=0):
    c.require(fd is not None, "unverified managed runtime")
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    events = poller.poll(max(0, int(wait * 1000)))
    c.require(not events or (len(events) == 1 and events[0][0] == fd
              and events[0][1] in (select.POLLIN, select.POLLIN | select.POLLHUP)),
              "unverified managed runtime")
    return not events


class ManagedContainerd:
    """Observe dockerd's own child. Never connect to or signal a system service."""

    def __init__(self, work, owned, engine, binary, parent, namespace, parent_exec):
        self.work, self.owned, self.engine = work, owned, engine
        self.binary, self.parent, self.namespace = binary, parent, namespace
        self.parent_exec = parent_exec
        state = work / "exec/containerd"
        self.pidfile = state / "containerd.pid"
        self.config = state / "containerd.toml"
        self.socket = state / "containerd.sock"
        self.seal = self.fd = None
        self.helpers = {}
        self.departed = set()
        self.helper_end = None

    def members(self):
        return {int(row) for row in (self.engine / "cgroup.procs").read_text().splitlines()}

    def process(self, pid, parent):
        c.require(pid > 1 and pid != self.parent, "unverified managed runtime")
        if pid not in self.members():
            raise ProcessExiting("unverified managed runtime")
        proc = proc_dir(pid)
        stamp = process_stamp((proc / "stat").read_text(), pid, parent)
        c.require(file_id(proc / "exe") == self.binary and file_id(proc / "ns/mnt") == self.namespace,
                  "unverified managed runtime")
        check_runtime_command((proc / "cmdline").read_bytes(), self.config)
        runtime_roots(self.work, self.owned, proc / "root")
        return stamp

    def observe(self):
        base = self.config.parent
        c.require(directory_id(base)[0] == self.owned[self.work][0], "unexpected runtime storage")
        pid_id, config_id = inode(self.pidfile), inode(self.config)
        c.require(self.pidfile.stat().st_size <= 11 and self.config.stat().st_size <= 131072,
                  "unexpected runtime storage")
        raw_pid = self.pidfile.read_bytes()
        c.require(re.fullmatch(rb"[1-9][0-9]{0,9}\n?", raw_pid), "unverified managed runtime")
        pid = int(raw_pid)
        stamp = self.process(pid, self.parent)
        raw = self.config.read_bytes()
        roots = runtime_paths(self.work, tomllib.loads(raw.decode("utf-8")))
        proc = proc_dir(pid)
        listener = listener_id(proc, self.socket)
        for path, expected in ((self.pidfile, pid_id), (self.config, config_id), (self.socket, listener[:2])):
            c.require(expected == file_id(proc / "root" / path.relative_to(path.anchor)),
                      "unexpected runtime storage")
        identities = []
        for path in (base, *roots):
            identity = directory_id(path)
            c.require(identity[0] == self.owned[self.work][0]
                      and identity == file_id(proc / "root" / path.relative_to(path.anchor)),
                      "unexpected runtime storage")
            identities.append((path, identity))
        c.require((pid_id, config_id) == (inode(self.pidfile), inode(self.config)), "unverified managed runtime")
        return pid, stamp, pid_id, config_id, c.digest(raw), listener, tuple(identities)

    def alive(self):
        return pidfd_alive(self.fd)

    def admit(self):
        c.require(self.seal is None and self.fd is None, "unverified managed runtime")
        self.seal = self.observe()
        self.fd = os.pidfd_open(self.seal[0])
        # The two listeners predate NewDaemon finishing its helper probes.
        self.check()

    def check(self, quiet=False):
        c.require(self.seal is not None and self.alive() and self.observe() == self.seal and self.alive(),
                  "unverified managed runtime")
        if quiet:
            c.require(not self.helpers, "unverified managed runtime")
            if self.extra_members():
                raise HelperTransition("engine did not settle")

    def extra_members(self):
        expected = {self.parent, self.seal[0]}
        members = self.members()
        c.require(expected <= members, "unverified managed runtime")
        c.require(not self.departed.intersection(members), "unexpected engine helper")
        return members - expected

    def confirm_absent(self, pid):
        c.require(pid not in self.extra_members(), "unexpected engine helper")
        self.departed.add(pid)

    def helper_identity(self, pid, previous):
        # Startup can ask the runtime or init binary for its version, or
        # load a generated profile. A name or a shared group alone proves neither.
        proc = proc_dir(pid)
        try:
            stamp = process_stamp((proc / "stat").read_text(), pid, self.parent)
            c.require(previous is None or previous[0] == stamp, "unexpected engine helper")
            c.require(file_id(proc / "ns/mnt") == self.namespace, "unexpected engine helper")
            raw = (proc / "cmdline").read_bytes()
            binary = file_id(proc / "exe")
        except (FileNotFoundError, ProcessLookupError) as exc:
            if not proc_loss(exc, pid):
                raise
            raise ProcessExiting("unexpected engine helper") from None
        if not raw and previous is not None and previous[1] is not None:
            raise ProcessExiting("unexpected engine helper")
        # During exec, cmdline can still show the inherited command or be
        # empty before the new argument range is ready. Neither proves a
        # helper. Keep the original handle, stamp and cutoff until identified
        # or confirmed gone. An identified helper cannot become pending again.
        if not raw or raw == self.parent_exec[1]:
            return stamp, None
        c.require(binary != self.parent_exec[0], "unexpected engine helper")
        argv = raw.split(b"\0")
        name = os.fsdecode(os.path.basename(argv[0]))
        c.require(name in ("runc", "docker-init", "apparmor_parser")
                  and binary == file_id(Path(h.executable(name))) and argv[-1] == b"",
                  "unexpected engine helper")
        profile = None
        if name == "apparmor_parser" and len(argv) == 4 and argv[1] == b"-Kr":
            path = Path(os.fsdecode(argv[2]))
            c.require(path.parent == self.work and path.name.startswith("docker-default"),
                      "unexpected engine helper")
            profile = inode(path)
        else:
            c.require(argv[1:] == [b"--version", b""], "unexpected engine helper")
        return stamp, (binary, tuple(argv), profile)

    def observe_helper(self, pid, fd, previous, present, end):
        # First and later observations use the same handle across proc and
        # group reads. Only an actual exit and a fresh absence clear a lost PID.
        if pidfd_alive(fd):
            try:
                if not present:
                    raise ProcessExiting("unexpected engine helper")
                identity = self.helper_identity(pid, previous)
                if previous is not None and previous[1] is not None:
                    c.require(identity == previous, "unexpected engine helper")
                wait = min(0.1, end - time.monotonic()) if identity[1] is None else 0
                if pidfd_alive(fd, wait):
                    if pid not in self.extra_members():
                        raise ProcessExiting("unexpected engine helper")
                    if pidfd_alive(fd):
                        return identity
            except ProcessExiting:
                if pidfd_alive(fd, min(0.1, end - time.monotonic())):
                    raise
        self.confirm_absent(pid)
        return None

    def busy(self, end):
        """Return only with a fully identified snapshot. Never signal a helper."""
        try:
            extra = self.extra_members()
            if extra and self.helper_end is None:
                self.helper_end = min(end, time.monotonic() + 5)
            if self.helper_end is not None:
                end = self.helper_end = min(end, self.helper_end)
            for pid in extra.union(self.helpers):
                c.require(time.monotonic() < end, "engine did not settle")
                c.require(pid > 1, "unexpected engine helper")
                if pid in self.helpers:
                    fd, previous = self.helpers[pid]
                else:
                    previous = None
                    try:
                        fd = os.pidfd_open(pid)
                    except ProcessLookupError:
                        self.confirm_absent(pid)
                        continue
                try:
                    identity = self.observe_helper(pid, fd, previous, pid in extra, end)
                    if identity is None:
                        self.helpers.pop(pid, None)
                    else:
                        self.helpers[pid] = fd, identity
                finally:
                    if pid not in self.helpers:
                        os.close(fd)
            current = self.extra_members()
            if self.helper_end is not None:
                c.require(time.monotonic() < end, "engine did not settle")
            if current != set(self.helpers) or any(
                    identity[1] is None for _, identity in self.helpers.values()):
                raise HelperTransition("engine did not settle")
            return bool(self.helpers)
        finally:
            if not self.helpers:
                self.helper_end = None

    def draining(self, parent_alive, end):
        # The pidfile and socket can disappear during normal shutdown. Their
        # replacements are never adopted, even if the numeric PID is reused.
        c.require(self.seal is not None and self.fd is not None and not self.helpers,
                  "unverified managed runtime")
        pid, stamp = self.seal[:2]
        c.require(self.members() <= ({self.parent, pid} if parent_alive else {pid}),
                  "unverified managed runtime")
        if self.alive():
            try:
                c.require(self.process(pid, self.parent if parent_alive else None) == stamp,
                          "unverified managed runtime")
            except (FileNotFoundError, ProcessLookupError, ProcessExiting) as exc:
                # exit_mm and exit_fs can precede pidfd readability. Only
                # the original handle can resolve this, never a fresh PID lookup.
                if not proc_loss(exc, pid) or pidfd_alive(self.fd, min(1, end - time.monotonic())):
                    raise
        if not self.alive():
            c.require(pid not in self.members(), "unverified managed runtime")
        self.check_storage()

    def check_storage(self):
        pid, _, pid_id, config_id, digest, listener, directories = self.seal
        for name in PRIVATE_ROOTS.values():
            path = self.work / name
            c.require(directory_id(path) == self.owned[path], "host runtime visible")
        run = self.work / "run"
        c.require(not (run / "containerd").is_symlink() and absent(run / SYSTEM_SOCKET), "host runtime visible")
        for path, identity in directories:
            try:
                c.require(directory_id(path) == identity, "unexpected runtime storage")
            except FileNotFoundError:
                c.require(absent(path), "unexpected runtime storage")
        check_retiring_file(self.pidfile, pid_id, lambda raw: raw in (str(pid).encode(), f"{pid}\n".encode()))
        check_retiring_file(self.config, config_id, lambda raw: c.digest(raw) == digest)
        check_retiring_file(self.socket, listener[:2])

    def close(self):
        for fd, _ in self.helpers.values():
            os.close(fd)
        self.helpers.clear()
        if self.fd is not None:
            os.close(self.fd)
            self.fd = None


def same_swaps(before, after):
    return before.keys() == after.keys() and all(
        before[key][field] == after[key][field] for key in before for field in ("type", "size_bytes", "priority")
    )


def image_id(info, base=None):
    c.require(info["Os"] == "linux" and info["Architecture"] == "amd64"
              and re.fullmatch(r"sha256:[0-9a-f]{64}", info["Id"]) and info["RootFS"]["Layers"],
              "invalid image identity")
    if base is None:
        c.require(c.IMAGE in info["RepoDigests"], "wrong base digest")
    else:
        c.require(info["Id"] != base["Id"] and info["RootFS"]["Layers"][:-1] == base["RootFS"]["Layers"],
                  "toolchain is not one layer on the pinned base")
    return info["Id"]


def stop(proc, deadline):
    # Only the unreaped direct CLI child. Container and engine have separate ownership checks.
    for action in (proc.terminate, proc.kill):
        if proc.poll() is not None:
            return
        action()
        try:
            proc.wait(timeout=max(0, min(2, deadline - time.monotonic())))
            return
        except subprocess.TimeoutExpired:
            continue
    c.require(proc.poll() is not None, "owned command survived termination")


class Job:
    def __init__(self, budget):
        self.b = budget
        self.root = budget.root
        self.scratch = self.root / "work"
        self.report = self.root / "report"
        self.out = self.report / "arms"
        self.scripts = self.root / "control"
        self.swap = self.root / "swapfile"
        self.original = None
        self.group = None
        self.controllers = None
        self.engine_id = None
        self.daemon_id = None
        self.endpoint_id = None
        self.runtime = None
        self.startup = "new"
        self.host_roots = None
        self.owned = {}
        self.swap_verified = False
        self.docker = None
        self.env = {"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "LC_ALL": "C",
                    "TMPDIR": str(self.scratch), "DOCKER_TMPDIR": str(self.scratch)}
        self.active = None
        self.container_group_id = None
        self.pending = None
        self.retiring = False
        self.states = {}
        self.boundaries = {}
        self.seals = {}
        self.counter = 0
        self.cleaned = False

    def create_owned(self, path):
        self.b.check_root()
        path.mkdir(mode=0o700)
        self.owned[path] = directory_id(path)

    def check_owned(self, path):
        self.b.check_root()
        c.require(path in self.owned and directory_id(path) == self.owned[path]
                  and self.owned[path][0] == self.b.device, "unsafe scratch path")

    def check_host_roots(self):
        if self.host_roots is not None:
            c.require({path: directory_id(path) for path in PRIVATE_ROOTS} == self.host_roots,
                      "host runtime visible")

    def engine_boundary(self, end, *, probing=False):
        # Only the initial read may proceed with proven startup helpers.
        # Before other idle operations, including TERM, require the exact pair.
        until = min(end, self.b.end(5))
        while True:
            refresh = False
            try:
                self.check_daemon()
                before = len(self.runtime.departed)
                busy = self.runtime.busy(until)
                refresh = len(self.runtime.departed) != before
                if not refresh and (probing or not busy):
                    if not probing:
                        self.runtime.check(quiet=True)
                    return busy
            except HelperTransition:
                # Pending exec or a change at the final membership read. The
                # same absolute cutoff and STOP checks apply even before ps.
                pass
            except Exception:
                if self.startup != "ready":
                    self.startup = "unsafe"
                raise
            self.b.sample()
            cutoff = until if self.runtime.helper_end is None else min(until, self.runtime.helper_end)
            remaining = cutoff - time.monotonic()
            c.require(remaining > 0, "engine did not settle")
            if refresh:
                # After a disappearance, sample STOP and reprove the group,
                # both daemons and the endpoint before permitting any action.
                continue
            time.sleep(min(0.1, remaining))
            self.b.sample()
            c.require(time.monotonic() < cutoff, "engine did not settle")

    def call(self, args, *, capture=False, timeout=None, engine=False, probe_end=None):
        probing = probe_end is not None
        if probing:
            c.require(engine and capture and self.startup == "new" and self.docker
                      and args == [*self.docker, *INVENTORY] and self.pending is None and self.active is None
                      and not self.b.closing and not self.b.releasing, "unverified managed runtime")
            self.startup = "probing"
        elif engine:
            c.require(self.startup == "ready", "unverified managed runtime")
        self.b.sample()
        self.check_owned(self.scratch)
        end = self.b.end(timeout)
        if probing:
            end = min(end, probe_end)
        c.require(time.monotonic() < end, "owned command timed out")
        if engine:
            # A created container already has an ID, but no shim is needed
            # before its start. Once running, require core identity throughout.
            if self.active is None or args == [*self.docker, "start", self.active]:
                self.engine_boundary(end, probing=probing)
            else:
                self.check_daemon()
        if probing:
            self.b.sample()
        self.counter += 1
        log = self.scratch / f"{self.counter}.log"
        c.require(time.monotonic() < end, "owned command timed out")
        with log.open("xb") as stdout:
            process = subprocess.Popen(args, env=self.env, stdin=subprocess.DEVNULL,
                                       stdout=stdout if capture else subprocess.DEVNULL,
                                       stderr=subprocess.DEVNULL, start_new_session=True)
            try:
                while process.poll() is None:
                    self.b.sample()
                    interval = LIMITS["poll_seconds"]
                    if probing:
                        if self.engine_boundary(end, probing=True):
                            interval = min(0.1, self.runtime.helper_end - time.monotonic())
                            c.require(interval > 0, "engine did not settle")
                    elif engine:
                        self.check_daemon()
                    remaining = end - time.monotonic()
                    c.require(remaining > 0, "owned command timed out")
                    try:
                        process.wait(timeout=min(remaining, interval))
                    except subprocess.TimeoutExpired:
                        continue
                c.require(time.monotonic() < end, "owned command timed out")
                if process.returncode != 0:
                    raise Rejected("command_failed")
            finally:
                try:
                    stop(process, self.b.cleanup_end)
                    if probing and os.fstat(stdout.fileno()).st_size:
                        raise Rejected("container_identity")
                except BaseException:
                    # A live CLI or a partial listing prevents retirement.
                    if probing:
                        self.startup = "unsafe"
                    raise
        self.b.sample()
        if engine:
            if self.active is None:
                self.engine_boundary(end)
            else:
                self.check_daemon()
            c.require(time.monotonic() < end, "owned command timed out")
        if probing:
            self.startup = "ready"
        if capture:
            c.require(log.stat().st_size <= 1024**2, "excess control output")
            return log.read_text().strip()

    def docker_call(self, *args, **options):
        return self.call([*self.docker, *args], engine=True, **options)

    def enable_swap(self):
        self.b.at("swap_enable")
        self.original = h.active_swaps()
        c.require(str(self.swap) not in self.original, "pre-existing swap")
        with self.swap.open("xb") as f:
            os.fchmod(f.fileno(), 0o600)
            self.b.swap_id = inode(self.swap)
        self.call([h.executable("fallocate"), "-l", str(h.SWAP), "--", self.swap], timeout=30)
        c.require(self.swap.stat().st_size == h.SWAP and h.file_blocks(self.swap) >= h.SWAP,
                  "swap allocation is incomplete")
        for name in ("mkswap", "swapon"):
            self.call([h.executable(name), "--", self.swap], timeout=30)
        entries = h.active_swaps()
        owned = entries.pop(str(self.swap))
        c.require(owned["type"] == "file" and h.SWAP - 2**20 <= owned["size_bytes"] <= h.SWAP
                  and same_swaps(self.original, entries), "wrong active swap inventory")

    def create_group(self):
        self.b.at("cgroup_create")
        self.b.sample()
        # The controller writes only under this new subtree. Reject a host
        # where the runtime would need to enable an ancestor controller.
        group = Path("/sys/fs/cgroup") / self.root.name
        self.controllers = parent_controllers(group.parent)
        group.mkdir()
        self.group = (group, directory_id(group))
        c.require((group / "cgroup.events").is_file()
                  and {"memory", "cpu"} <= set((group / "cgroup.controllers").read_text().split()),
                  "need isolated cgroup v2 accounting")
        (group / "cgroup.subtree_control").write_text("+memory +cpu")
        (group / "engine").mkdir()
        self.engine_id = directory_id(group / "engine")

    def check_group(self):
        group, identity = self.group
        if self.controllers is not None:
            c.require(parent_controllers(group.parent) == self.controllers, "ancestor controllers not delegated")
        c.require(directory_id(group) == identity and not (group / "cgroup.procs").read_text().strip(),
                  "owned cgroup changed")
        refuse_mounts(group)
        engine = group / "engine"
        if self.engine_id is not None:
            c.require(directory_id(engine) == self.engine_id and not any(
                p.is_dir() or p.is_symlink() for p in engine.iterdir()), "owned cgroup changed")
        for child in group.iterdir():
            c.require(not child.is_symlink(), "owned cgroup changed")
            if not child.is_dir() or (child == engine and self.engine_id is not None):
                continue
            c.require(child.name == self.active, "owned cgroup changed")
            try:
                identity = directory_id(child)
                c.require(self.container_group_id in (None, identity) and not any(
                    p.is_dir() or p.is_symlink() for p in child.iterdir()), "owned cgroup changed")
                self.container_group_id = identity
            except FileNotFoundError:
                # Docker can retire this exact leaf between list and stat.
                c.require(not os.path.lexists(child), "owned cgroup changed")
        return group

    def start_daemon(self):
        self.b.at("daemon_start")
        self.b.sample()
        work = self.scratch
        self.check_owned(work)
        c.require(self.controllers is not None and self.startup == "new" and self.b.daemon is None,
                  "unverified managed runtime")
        self.check_group()
        socket = work / "docker.sock"
        host = f"unix://{socket}"
        c.require(len(os.fsencode(work / "exec/containerd/containerd.sock")) < 100, "socket path too long")
        for name in ("data", "exec", "client", *PRIVATE_ROOTS.values()):
            self.create_owned(work / name)
        c.require(not os.path.lexists(socket) and not os.path.lexists(work / "dockerd.pid"),
                  "private daemon changed")
        config = work / "daemon.json"
        c.write_json(config, {})
        self.daemon_config = c.pin(config)
        self.docker = [h.executable("docker"), "--config", str(work / "client"), "--host", host]
        self.dockerd = Path(h.executable("dockerd"))
        binary = file_id(Path(h.executable("containerd")))
        self.controller_ns = file_id(Path("/proc/self/ns/mnt"))
        self.host_roots = {path: directory_id(path) for path in PRIVATE_ROOTS}
        proof = {"controller": self.controller_ns, "config": self.daemon_config,
                 **{name: self.owned[work / name] for name in PRIVATE_ROOTS.values()}}
        self.daemon_args = [
            str(self.dockerd), "--config-file", str(config), "--host", host,
            "--data-root", str(work / "data"), "--exec-root", str(work / "exec"),
            "--pidfile", str(work / "dockerd.pid"), "--exec-opt=native.cgroupdriver=cgroupfs",
            "--group=root", "--bridge=none", "--iptables=false",
            "--ip6tables=false", "--ip-forward=false", "--ip-masq=false", "--live-restore=false"]
        self.daemon_command = b"".join(os.fsencode(arg) + b"\0" for arg in self.daemon_args)
        # No alternate daemon address or version-dependent embedded feature.
        # Use the pinned controller itself after unshare and before exec.
        launch = ("import sys, json\nsys.path.insert(0, sys.argv[1])\nimport guard\n"
                  "guard.private_exec(guard.Path(sys.argv[2]), json.loads(sys.argv[3]), sys.argv[4:])")
        self.b.sample()
        end = self.b.end(45)
        self.b.daemon = subprocess.Popen(
            ["/bin/sh", "-ec", 'echo "$$" > "$1"\nshift\nexec "$@"', "engine",
             str(self.group[0] / "engine/cgroup.procs"),
             h.executable("unshare"), "--mount", "--propagation", "private", "--",
             sys.executable, "-I", "-B", "-c", launch, str(self.scripts), str(work), json.dumps(proof),
             *self.daemon_args],
            env=self.env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, start_new_session=True)
        self.b.at("runtime_admission")
        state = work / "exec/containerd"
        while not (socket.is_socket() and (work / "dockerd.pid").is_file()
                   and (state / "containerd.sock").is_socket() and (state / "containerd.pid").is_file()
                   and (state / "containerd.toml").is_file()):
            try:
                self.b.sample()
            except Rejected:
                # Only finish identifying an already launched child for safe
                # retirement. The latched refusal still precedes any Docker use.
                if any(e["reason"] not in ("cancelled", "stop_present") for e in self.b.failures):
                    raise
                end = min(end, time.monotonic() + 2)
            c.require(time.monotonic() < end, "owned command timed out")
            time.sleep(min(0.2, max(0, end - time.monotonic())))
        c.require(time.monotonic() < end, "owned command timed out")
        self.daemon_id = self.daemon_identity()
        self.endpoint_id = self.endpoint_identity()
        self.runtime = ManagedContainerd(work, self.owned, self.group[0] / "engine", binary,
                                         self.b.daemon.pid, self.daemon_id[2],
                                         (self.daemon_id[1], self.daemon_command))
        self.runtime.admit()
        self.call([*self.docker, *INVENTORY], capture=True, engine=True, probe_end=end)

    def daemon_identity(self):
        self.check_owned(self.scratch)
        self.check_host_roots()
        group = self.check_group()
        process = self.b.daemon
        proc = proc_dir(process.pid)
        namespace = file_id(proc / "ns/mnt")
        executable = file_id(proc / "exe")
        command = (proc / "cmdline").read_bytes()
        if process.poll() is not None or not command or str(process.pid) not in (
                group / "engine/cgroup.procs").read_text().split():
            raise ProcessExiting("private daemon changed")
        c.require(executable == file_id(self.dockerd)
                  and self.controller_ns == file_id(Path("/proc/self/ns/mnt")) != namespace,
                  "private daemon changed")
        c.require(c.pin(self.scratch / "daemon.json") == self.daemon_config and command == self.daemon_command,
                  "private daemon changed")
        check_private_mounts(self.scratch, mounts(proc))
        runtime_roots(self.scratch, self.owned, proc / "root")
        return process.pid, executable, namespace

    def endpoint_identity(self):
        pidfile, socket = self.scratch / "dockerd.pid", self.scratch / "docker.sock"
        pid_id = inode(pidfile)
        c.require(pidfile.read_text().strip() == str(self.b.daemon.pid)
                  and stat.S_ISSOCK(socket.lstat().st_mode), "private daemon changed")
        return pid_id, listener_id(proc_dir(self.b.daemon.pid), socket)

    def check_daemon(self):
        c.require(self.daemon_id == self.daemon_identity() and self.endpoint_id == self.endpoint_identity(),
                  "private daemon changed")
        c.require(self.runtime is not None, "unverified managed runtime")
        self.runtime.check()
        for path, identity in self.owned.items():
            c.require(directory_id(path) == identity, "unsafe scratch path")

    def confirm_parent_exit(self, end):
        # An unreaped Popen child cannot be replaced. Do not retry a proc
        # lookup, adopt a new PID, or escalate after losing an observation.
        process = self.b.daemon
        try:
            process.wait(timeout=max(0, min(1, end - time.monotonic())))
        except subprocess.TimeoutExpired:
            raise Rejected("daemon_identity") from None
        c.require(process.poll() is not None, "private daemon changed")
        self.runtime.draining(parent_alive=False, end=end)
        return True

    def wait_daemon(self, end):
        process = self.b.daemon
        while process.poll() is None:
            self.b.sample()
            try:
                # dockerd may already have removed its socket and pidfile.
                c.require(self.daemon_identity() == self.daemon_id, "private daemon changed")
            except (FileNotFoundError, ProcessLookupError, ProcessExiting) as exc:
                if not proc_loss(exc, process.pid):
                    raise
                return self.confirm_parent_exit(end)
            try:
                self.runtime.draining(parent_alive=True, end=end)
            except ParentChanged:
                return self.confirm_parent_exit(end)
            remaining = end - time.monotonic()
            if remaining <= 0:
                return False
            try:
                process.wait(timeout=min(remaining, LIMITS["poll_seconds"]))
            except subprocess.TimeoutExpired:
                continue
        return True

    def retire_daemon(self):
        process = self.b.daemon
        if process is None:
            return
        if process.poll() is not None:
            self.b.fail("daemon_exited")
            return
        # Never adopt an unverified service during cleanup. Only dockerd
        # retires its managed child, under the original absolute deadline.
        c.require(self.startup in ("probing", "ready") and self.active is None and self.pending is None
                  and self.runtime is not None and self.endpoint_id is not None, "unverified managed runtime")
        self.engine_boundary(self.b.end())
        c.require(time.monotonic() < self.b.end(), "owned command timed out")
        process.terminate()
        if not self.wait_daemon(self.b.end(35)):
            self.b.fail("daemon_forced")
            c.require(time.monotonic() < self.b.end() and self.daemon_identity() == self.daemon_id,
                      "private daemon changed")
            self.runtime.draining(parent_alive=True, end=self.b.end())
            c.require(time.monotonic() < self.b.end() and process.poll() is None, "private daemon changed")
            process.kill()
            c.require(self.wait_daemon(self.b.end(3)), "daemon shutdown unverified")
        c.require(process.poll() is not None, "daemon shutdown unverified")
        if process.returncode != 0:
            self.b.fail("daemon_exited")

    def populated(self):
        group = self.check_group()
        rows = (group / "cgroup.events").read_text().splitlines()
        events = c.unique_fields([line.split() for line in rows])
        c.require(events.get("populated") in ("0", "1"), "invalid cgroup status")
        return events["populated"] == "1"

    def retire_group(self):
        if self.group is None:
            return
        # containerd can exit just after dockerd. A transient populated=1 is
        # normal. Never kill a cgroup or recursively remove unrecognized children.
        end = self.b.end(10)
        while self.populated():
            if self.runtime is not None:
                self.runtime.draining(parent_alive=False, end=end)
            self.b.sample()
            remaining = end - time.monotonic()
            c.require(remaining > 0, "cgroup did not drain")
            time.sleep(min(0.25, remaining))
        group = self.check_group()
        c.require(time.monotonic() < end and not self.populated(), "cgroup did not drain")
        self.check_host_roots()
        if self.runtime is not None:
            self.runtime.draining(parent_alive=False, end=end)
            c.require(not self.runtime.alive(), "runtime still live")
        c.require(time.monotonic() < end, "cgroup did not drain")
        if self.engine_id is not None:
            engine = group / "engine"
            c.require(directory_id(engine) == self.engine_id and not (engine / "cgroup.procs").read_text().strip(),
                      "owned cgroup changed")
            engine.rmdir()
            self.engine_id = None
        c.require(not self.populated(), "cgroup did not drain")
        group.rmdir()
        c.require(not os.path.lexists(group), "cgroup cleanup unverified")
        if self.controllers is not None:
            c.require(parent_controllers(group.parent) == self.controllers, "ancestor controllers not delegated")
        self.group = None
        refuse_mounts(self.root)

    def inventory(self, expected, timeout=6):
        ids = self.docker_call(*INVENTORY, capture=True, timeout=timeout).splitlines()
        c.require(ids == ([expected] if expected else []), "unexpected container in private daemon")

    def container_identity(self):
        name, image, readonly, cidfile = self.pending
        c.regular(cidfile)
        cid = cidfile.read_text().strip()
        c.require(re.fullmatch("[0-9a-f]{64}", cid) and self.active in (None, cid),
                  "unexpected container in private daemon")
        return name, image, readonly, cid

    def inspect_container(self):
        name, image, readonly, cid = self.container_identity()
        info, = json.loads(self.docker_call("container", "inspect", cid, capture=True, timeout=6),
                           object_pairs_hook=c.unique_fields)
        host = info["HostConfig"]
        c.require(info["Id"] == cid and info["Image"] == image and info["Name"] == "/portable-" + name
                  and host["CgroupParent"] == "/" + self.group[0].name
                  and host["Memory"] == 12 * GiB and host["MemorySwap"] == 28 * GiB
                  and host["NanoCpus"] == 4_000_000_000 and host["ReadonlyRootfs"] is readonly
                  and host["NetworkMode"] == "host", "unexpected container in private daemon")
        return info["State"]

    @staticmethod
    def check_exit(state, waited):
        code = state["ExitCode"]
        if (state["Status"] != "exited" or state["Running"] is not False or type(code) is not int
                or str(code) != waited or type(state["OOMKilled"]) is not bool):
            raise Rejected("container_state")
        if state["OOMKilled"]:
            raise Rejected("container_oom")
        if code != 0:
            raise Rejected(c.BUILD_EXITS.get(code, "container_exit"))

    def container(self, name, image, workspace=None, run=None):
        self.b.at("container_create", name)
        c.require(self.pending is None and self.active is None and name in ("prepare", *c.ARMS),
                  "unexpected container in private daemon")
        self.inventory(None)
        cidfile = self.scratch / (name + ".cid")
        c.require(not os.path.lexists(cidfile), "stale container id")
        self.pending = name, image, workspace is not None, cidfile
        args = ["create", "--name", "portable-" + name, "--cidfile", str(cidfile),
                "--pull=never", "--network=host", "--platform=linux/amd64",
                "--cgroup-parent=/" + self.group[0].name,
                "--cpus=4", "--memory=12g", "--memory-swap=28g", "--log-driver=none",
                "--mount", f"type=bind,src={h.mount_path(self.scripts)},dst=/pair,readonly"]
        if workspace is not None:
            args += ["--read-only", "--user=65534:65534", "--cap-drop=ALL", "--security-opt=no-new-privileges",
                     "--mount", f"type=bind,src={h.mount_path(workspace)},dst=/work"]
        args += ["--entrypoint", "/usr/local/bin/python3.12", image, "-I", "-B", "/pair/builder.py", name]
        if run is not None:
            args.append(json.dumps(run, sort_keys=True))
        created = self.docker_call(*args, capture=True)
        self.active = self.container_identity()[-1]
        c.require(created == self.active, "unexpected container in private daemon")
        self.inventory(self.active)
        c.require(self.inspect_container()["Status"] == "created", "unexpected container in private daemon")
        self.b.at("container_start")
        self.docker_call("start", self.active)
        self.b.at("container_wait")
        waited = self.docker_call("wait", self.active, capture=True)
        self.b.at("container_inspect")
        state = self.inspect_container()
        self.check_exit(state, waited)
        self.states[name] = {"id": self.active, "image": image, "exit": state["ExitCode"]}

    def remove_container(self):
        self.b.at("container_retire")
        c.require(not self.retiring, "unverified previous container retirement")
        self.retiring = True
        # Finish only this bounded retirement on a cancellation or limit.
        # Do not reissue a failed stop or rm from the outer cleanup.
        self.b.releasing = True
        try:
            self.release_container()
        finally:
            self.b.releasing = False
        self.retiring = False
        self.b.sample()

    def release_container(self):
        if self.startup != "ready":
            # No create was possible. Never repeat a failed first inventory,
            # including during cleanup. Only a fully proven idle pair may retire.
            c.require(self.startup in ("new", "probing") and self.pending is None and self.active is None,
                      "unverified managed runtime")
            return
        if self.pending is not None:
            if self.active is not None or os.path.lexists(self.pending[-1]):
                self.active = self.container_identity()[-1]
                self.inventory(self.active)
                state = self.inspect_container()
                if state["Running"] is True:
                    c.require(self.b.closing and state["Status"] == "running", "unexpected running container")
                    self.docker_call("stop", "--time", "5", self.active, timeout=10)
                    state = self.inspect_container()
                c.require(state["Running"] is False and state["Status"] in ("created", "exited"),
                          "container survived cleanup")
                self.docker_call("rm", self.active, timeout=6)
                c.require(not os.path.lexists(self.group[0] / self.active), "owned cgroup changed")
            self.pending = self.active = None
            self.container_group_id = None
        if self.endpoint_id is not None:
            self.inventory(None)

    def prepare(self):
        self.b.at("image_pull", "prepare")
        self.docker_call("pull", "--platform=linux/amd64", c.IMAGE)
        base, = json.loads(self.docker_call("image", "inspect", c.IMAGE, capture=True))
        base_id = image_id(base)
        self.container("prepare", base_id)
        self.b.at("image_freeze")
        for name in ("tools.json", "packages.tsv"):
            self.docker_call("cp", f"{self.active}:/opt/{name}", str(self.report / name))
        tools = json.loads((self.report / "tools.json").read_bytes())
        c.check_toolchain(tools)
        c.require(c.pin(self.report / "packages.tsv") == tools["files"]["packages"], "wrong package inventory")
        # Apt is used once. Freeze the result locally by content ID before
        # fetching either source. Neither container can rewrite its root.
        frozen = self.docker_call("commit", self.active, capture=True)
        c.require(re.fullmatch(r"sha256:[0-9a-f]{64}", frozen), "missing local image id")
        prepared, = json.loads(self.docker_call("image", "inspect", frozen, capture=True))
        c.require(image_id(prepared, base) == frozen, "local image identity changed")
        self.remove_container()
        return {"base": c.IMAGE, "base_id": base_id, "prepared_id": frozen,
                "layers": prepared["RootFS"]["Layers"], "platform": "linux/amd64"}, tools

    def build_pair(self, run, tools):
        for arm in c.ARMS:
            self.b.at("workspace_create", arm)
            self.b.sample()
            workspace = self.scratch / arm
            self.check_owned(self.scratch)
            self.create_owned(workspace)
            os.chown(workspace, 65534, 65534)
            self.container(arm, run["image"]["prepared_id"], workspace, run)
            self.remove_container()
            self.b.at("arm_verify")
            self.b.sample()
            self.check_owned(workspace)
            self.check_daemon()
            # No mount in the other container can reach these retained bytes.
            destination = self.out / arm
            c.require(not os.path.lexists(destination), "stale arm destination")
            (workspace / "out").rename(destination)
            _, self.seals[arm] = c.verify_arm(destination, arm, run, tools)
            self.b.sample()
            self.boundaries[arm] = self.b.receipt()
            self.b.at("workspace_retire")
            self.discard(workspace)
            self.b.sample()

    def discard(self, path):
        # Never follow a link, traverse a live mount or discard a STOP.
        arms = [self.scratch / name for name in c.ARMS]
        c.require(path in (self.scratch, *arms) and shutil.rmtree.avoids_symlink_attacks,
                  "unsafe scratch path")
        self.check_owned(self.scratch)
        if path != self.scratch:
            self.check_daemon()
        else:
            c.require(self.group is None and (self.b.daemon is None or self.b.daemon.poll() is not None),
                      "unverified daemon retirement")
            self.check_host_roots()
            for directory, identity in self.owned.items():
                if os.path.lexists(directory):
                    c.require(directory_id(directory) == identity, "unsafe scratch path")
        for arm in arms:
            if arm in self.owned or os.path.lexists(arm):
                self.check_owned(arm)
        def unreadable(exc):
            raise exc
        for _, folders, files in os.walk(path, onerror=unreadable, followlinks=False):
            c.require("STOP" not in folders and "STOP" not in files, "scratch STOP retained")
        self.check_owned(path)
        if path == self.scratch and self.runtime is not None:
            c.require(not self.runtime.alive(), "runtime still live")
            self.runtime.check_storage()
        c.require(not any(os.path.lexists(p / "STOP") for p in (self.root, self.scratch, *arms)),
                  "scratch STOP retained")
        c.require(time.monotonic() < self.b.end(), "owned command timed out")
        shutil.rmtree(path)
        c.require(not os.path.lexists(path), "scratch removal failed")
        self.owned.pop(path)
        self.b.check_root()

    def retire_swap(self):
        if self.b.swap_id is not None:
            self.b.check_root()
            c.require(inode(self.swap) == self.b.swap_id, "swap identity changed before retirement")
            active = h.active_swaps()
            entry = active.pop(str(self.swap), None)
            c.require(self.original is not None and same_swaps(self.original, active), "swap inventory changed")
            if entry is not None:
                c.require(entry["type"] == "file" and h.SWAP - 2**20 <= entry["size_bytes"] <= h.SWAP,
                          "swap identity changed")
                self.call([h.executable("swapoff"), "--", self.swap], timeout=30)
            self.b.check_root()
            c.require(str(self.swap) not in h.active_swaps() and inode(self.swap) == self.b.swap_id,
                      "owned swap remains active or changed")
            self.swap.unlink()
            self.b.swap_id = None
        if self.original is not None:
            c.require(same_swaps(self.original, h.active_swaps()), "pre-existing swap inventory changed")
        self.swap_verified = True

    def cleanup(self):
        try:
            self.retire()
        finally:
            if self.runtime is not None:
                self.runtime.close()

    def retire(self):
        self.b.closing = True
        self.b.cleanup_end = min(self.b.deadline, time.monotonic() + LIMITS["cleanup_reserve_seconds"])

        def attempt(operation, action):
            self.b.at(operation)
            self.b.sample()
            try:
                if time.monotonic() >= self.b.end():
                    raise Rejected("cleanup_timeout")
                action()
                if time.monotonic() >= self.b.end():
                    raise Rejected("cleanup_timeout")
                return True
            except Exception as exc:
                self.b.fail(reason(exc))
                return False
            finally:
                self.b.sample()

        containers_gone = not self.retiring and attempt("container_retire", self.remove_container)
        idle = self.b.daemon is None or self.b.daemon.poll() is not None
        # A foreign occupant or lost endpoint forbids stopping a live engine.
        daemon_gone = (containers_gone or idle) and attempt("daemon_retire", self.retire_daemon)
        if daemon_gone and attempt("cgroup_retire", self.retire_group):
            swap_gone = attempt("swap_retire", self.retire_swap)
            if containers_gone and swap_gone:
                self.cleaned = attempt("scratch_retire", lambda: self.discard(self.scratch))
        if not self.cleaned:
            self.b.at("cleanup")
            self.b.fail("incomplete_cleanup")


def helper_pins(root):
    folder = root / "control"
    c.require({p.name for p in folder.iterdir()} == set(c.CONTROL), "unexpected control files")
    return {name: c.pin(folder / name) for name in c.CONTROL}


def run(root, started, samples, run_id, head):
    os.umask(0o022)
    c.require(os.geteuid() == 0 and sys.platform == "linux" and os.uname().machine == "x86_64",
              "requires Linux x86-64 host")
    c.require(re.fullmatch(r"[1-9][0-9]*", run_id) and re.fullmatch("[0-9a-f]{40}", head),
              "invalid run identity")
    c.require(h.IMAGE == c.IMAGE and h.FREE_FLOOR == LIMITS["free_floor_bytes"] and h.GROWTH == 5 * GiB
              and h.SWAP == 16 * GiB and h.TOTAL_GROWTH == 21 * GiB and h.RAM_FLOOR == GiB and h.MAX_WALL == 6600,
              "public resource contract changed")
    budget = Budget(root, started, samples)
    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(signum, budget.cancel)
    job = Job(budget)
    job.report.mkdir()
    job.out.mkdir()
    job.create_owned(job.scratch)
    identity = {"run_id": run_id, "attempt": 1, "control_commit": head, "helpers": helper_pins(root)}
    tools = pair = None
    try:
        budget.sample()
        job.create_group()
        job.enable_swap()
        job.start_daemon()
        identity["image"], tools = job.prepare()
        job.build_pair(identity, tools)
        budget.sample()
    except BaseException as exc:
        budget.fail(reason(exc))
    finally:
        job.cleanup()
    # Once all retirement attempts are complete, a late signal must abort
    # immediately, including between the last budget sample and the step output.
    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(signum, signal.SIG_DFL)
    budget.at("pair_verify", "host")
    budget.sample()
    if job.cleaned and not budget.failures:
        try:
            c.require(job.swap_verified and set(job.states) == {"prepare", *c.ARMS}
                      and len({state["id"] for state in job.states.values()}) == 3
                      and set(job.boundaries) == set(c.ARMS), "incomplete container or resource evidence")
            c.require({p.name for p in job.report.iterdir()} == {"arms", "packages.tsv", "tools.json"},
                      "unexpected retained files")
            c.require(helper_pins(root) == identity["helpers"], "control inputs changed")
            c.require(c.pin(job.report / "packages.tsv") == tools["files"]["packages"]
                      and json.loads((job.report / "tools.json").read_bytes()) == tools, "tool evidence changed")
            pair = c.verify_pair(job.out, identity, tools, job.seals)
        except Exception as exc:
            budget.fail(reason(exc))
    budget.at("seal")
    budget.sample()
    receipt = {"schema": "portable-trainer-pair/v1", "run": identity, "limits": LIMITS,
               "volumes": samples[0]["volumes"], "selected_device": budget.device,
               "resources": budget.receipt(), "elapsed_seconds": time.monotonic() - started,
               "cleanup_verified": job.cleaned, "swap_verified": job.swap_verified,
               "containers": job.states, "cumulative_usage_after_arm": job.boundaries, "errors": budget.failures,
               "arms": pair, "pass": pair is not None and not budget.failures and job.cleaned}
    pending = root / "pair.pending"
    if receipt["pass"]:
        c.write_json(pending, receipt)
    budget.sample()
    if budget.failures or not receipt["pass"] or budget.cancelled is not None:
        if budget.cancelled is not None:
            budget.fail("cancelled")
        if not budget.failures:
            budget.fail("invalid_evidence")
        failure_report = {"schema": "portable-trainer-failure/v1", "errors": budget.failures}
        print(json.dumps(failure_report), file=sys.stderr)
        budget.check_root()
        c.write_json(root / "failure.json", failure_report)
        raise SystemExit(1)
    # The workflow exposes only this report directory after successful cleanup.
    seal = c.pin(pending)["sha256"]
    pending.rename(job.report / "pair.json")
    return seal
