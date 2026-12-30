"""Local storage, physical memory, commit, device and stop checks."""

import ctypes as ct
import os
from pathlib import Path
import shutil
import subprocess
import time

from paper_paired_ppo_v1 import canonical, require

GIB = 1 << 30


def resources():
    """Host headroom and cumulative CPU ticks, including time spent idle."""
    if os.name == "nt":
        dll = ct.WinDLL("kernel32", use_last_error=True)
        memory = (ct.c_uint64 * 8)()
        memory[0] = ct.sizeof(memory)  # MEMORYSTATUSEX, length then memory load
        idle, system, user = (ct.c_uint64() for _ in range(3))
        if (not dll.GlobalMemoryStatusEx(ct.byref(memory))
                or not dll.GetSystemTimes(ct.byref(idle), ct.byref(system), ct.byref(user))):
            raise ct.WinError(ct.get_last_error())
        return memory[2], memory[4], idle.value, system.value + user.value
    mem = {k.rstrip(":"): int(v) * 1024 for k, v, *_ in
           (line.split() for line in Path("/proc/meminfo").read_text().splitlines())}
    ticks = list(map(int, Path("/proc/stat").read_text().splitlines()[0].split()[1:9]))
    # Linux overcommit accounting is not equivalent to available swap.
    return mem["MemAvailable"], mem["MemAvailable"] + mem["SwapFree"], ticks[3], sum(ticks)


def affinity():
    if os.name == "nt":
        mask, system = ct.c_size_t(), ct.c_size_t()
        dll = ct.WinDLL("kernel32", use_last_error=True)
        if not dll.GetProcessAffinityMask(ct.c_void_p(-1), ct.byref(mask), ct.byref(system)):
            raise ct.WinError(ct.get_last_error())
        return [i for i in range(mask.value.bit_length()) if mask.value & (1 << i)]
    return sorted(os.sched_getaffinity(0))


def gpu(device):
    fields = "uuid,name,driver_version,memory.total,memory.free,utilization.gpu"
    data = subprocess.check_output(["nvidia-smi", "-i", device.split(":")[1], "--query-gpu=" + fields,
                                    "--format=csv,noheader,nounits"], text=True, timeout=8)
    uid, name, driver, total, free, busy = map(str.strip, data.strip().split(","))
    return dict(uuid=uid, name=name, driver=driver, mib=int(total)), int(free), int(busy)


class Guard:
    def __init__(self, manifest, directory):
        self.manifest, self.root = manifest, directory
        self.stops = [Path(name) for name in manifest["stops"]]
        self.stops.extend(p / name for p in (directory, *directory.parents) for name in ("STOP", "PAUSE", "HOLD"))
        self.last = 0
        self.identity = None
        self.ticks = None
        self.peak_bytes = 0
        self.min_memory = None

    def __call__(self, *, force=False):
        require(not any(os.path.lexists(p) for p in self.stops), "stop file present")
        disk = shutil.disk_usage(self.root).free
        ram, commit, idle, total = resources()
        require(disk > self.manifest["disk_floor_bytes"], "disk reserve")
        require(min(ram, commit) > self.manifest["memory_floor_bytes"], "memory or commit reserve")
        self.min_memory = min(self.min_memory or ram, ram, commit)
        used = 0
        for path in self.root.rglob("*"):
            try:
                if path.is_file():
                    used += path.stat().st_size
            except FileNotFoundError:
                # The trainer unlinks its temporary name after publication.
                continue
        require(used <= self.manifest["max_output_bytes"], "output limit")
        self.peak_bytes = max(self.peak_bytes, used)
        now = time.monotonic()
        if not force and self.last and now - self.last < 30:
            return
        device, free, utilization = gpu(self.manifest["device"])
        identity = dict(gpu=device, cores=affinity())
        require(self.identity is None or identity == self.identity, "device or affinity changed")
        if self.identity is None:
            require(free >= self.manifest["min_gpu_free_mib"], "insufficient GPU memory")
        self.identity = identity
        cpu = None
        if self.ticks is not None and total > self.ticks[1]:
            cpu = round(100 * (1 - (idle - self.ticks[0]) / (total - self.ticks[1])), 2)
        row = dict(unix_ns=time.time_ns(), free_bytes=disk, output_bytes=used, ram_bytes=ram,
                   commit_bytes=commit, gpu_free_mib=free, gpu_percent=utilization, host_cpu_percent=cpu)
        with (self.root / "resources.jsonl").open("ab") as f:
            f.write((canonical(row) + "\n").encode())
        self.last, self.ticks = now, (idle, total)
