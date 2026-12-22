"""Temporary: memory and time of the FEB view pin test, new against old. Not for merging."""

import os
import re
import subprocess
import sys
import threading
import time

import psutil

TEST = "feb_jsonl_mirror_view_sequence_matches_its_pin_both_starting_seats"
LIMIT = 45 * 60


def held(process):
    """Bytes the process holds, in memory or paged out."""
    info = process.memory_full_info()
    return info.private if sys.platform == "win32" else info.rss + info.swap


def run(executable, module):
    started, peak, low = time.time(), {}, [psutil.virtual_memory().available]
    child = psutil.Popen([executable, "--exact", f"{module}::{TEST}"], cwd="mtg-kernel")
    done = threading.Event()

    def sample():
        while not done.wait(0.5):
            low[0] = min(low[0], psutil.virtual_memory().available)
            for name, processes in (("test", [child]), ("server", child.children())):
                try:
                    peak[name] = max(peak.get(name, 0), sum(held(process) for process in processes))
                except psutil.Error:
                    pass

    watcher = threading.Thread(target=sample)
    watcher.start()
    try:
        code = child.wait(LIMIT)
    except psutil.TimeoutExpired:
        code = "stopped at the limit"
        for process in [*child.children(), child]:
            process.kill()
    done.set()
    watcher.join()
    print(f"PROBE {module}: {code}, {(time.time() - started) / 60:.1f} min, "
          + ", ".join(f"{name} held up to {value / 1e9:.2f} GB" for name, value in peak.items())
          + f", least free memory {low[0] / 1e9:.2f} GB", flush=True)


started = time.time()
build = subprocess.run(["cargo", "test", "--release", "--locked", "-p", "mtg-kernel", "--features", "eternal-fixtures",
                        "--test", "eternal_integration", "--no-run"], stderr=subprocess.PIPE, text=True,
                       encoding="utf-8", errors="replace", check=False)
print(build.stderr[-1500:])
print(f"PROBE build: exit {build.returncode} after {(time.time() - started) / 60:.1f} min, "
      f"memory {psutil.virtual_memory().total / 1e9:.1f} GB", flush=True)
program = re.search(r"Executable .*\((target\S+)\)", build.stderr)[1]
for name in ("premodern_feb_jsonl_v1", "feb_old_probe"):
    run(os.path.abspath(program), name)
