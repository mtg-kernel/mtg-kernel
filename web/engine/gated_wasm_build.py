"""One gated mtg-kernel WebAssembly build on the desktop for the demotape demo.

Usage: python gated_wasm_build.py <label> [cargo args...]

Follows the desktop host rule and the Cube lead's build etiquette
(Cube gated_build.py, 2026-12-03), and yields to Cube:
the gate passes on two ready readings 60 s apart when
- no timed reservation is held and no Cube PAUSE file exists;
- no Cube compile claim (cube-ac-*, fence-1065-*, fence-1070-*) is queued
  and the Cube compile lock under the configured Cube root is free;
- at most 1 mtg-kernel compile runs across all lanes (top-level cargo with a
  live compiler or build-script descendant, or a build-like cargo younger
  than 120 s; Windows plus the WSL guest, unreadable counts fail closed), so
  this one makes at most 2;
- Windows Available is at least 50 GiB and vmmemWSL holds at most 24 GiB.
Then the build runs through host_slots (4 cores, below normal) and
lockrun.py (copied from Cube with lane "demotape"), which takes the Cube
compile lock atomically just before cargo, stops this build by exact PID if
Available falls below 12 GiB (checked every 5 s), and deletes the lock when
cargo exits. A held lock (75) returns to the gate; a guard stop (99) returns
to the gate twice at most. Default cargo args build the web reactor for
wasm32-wasip1 with -j 4.
"""
import glob
import json
import os
import re
import subprocess
import sys
import time

ROOT = os.environ["DEMOTAPE_ROOT"]
CRATE = os.path.dirname(os.path.abspath(__file__))
HOST_SLOTS = os.environ["DEMOTAPE_HOST_SLOTS"]
LOCKRUN = f"{ROOT}/tools/lockrun.py"
CUBE_ROOT = os.environ["DEMOTAPE_CUBE_ROOT"]
LOCK = f"{CUBE_ROOT}/cube-lead-locks/compile.lock"
GIB = 1024 ** 3
LABEL = sys.argv[1]
CARGO_ARGS = sys.argv[2:] or ["build", "--release", "--target", "wasm32-wasip1", "--lib", "-j", "4"]
LOG = f"{ROOT}/logs/{LABEL}.log"
WORK_ID = f"demotape-wasm-{LABEL}"


def log(message):
    stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    with open(LOG, "a", encoding="utf-8") as out:
        out.write(f"{stamp} {message}\n")


def powershell(command):
    return subprocess.run(["powershell", "-NoProfile", "-Command", command],
                          capture_output=True, text=True, timeout=120).stdout.strip()


def memory():
    """(Available GiB, vmmemWSL working set GiB)."""
    out = powershell(
        "$a=(Get-Counter '\\Memory\\Available MBytes').CounterSamples[0].CookedValue;"
        "$w=(@(Get-Process vmmemWSL,vmmem -ErrorAction SilentlyContinue) | Measure-Object WorkingSet64 -Sum).Sum;"
        "if ($null -eq $w) { $w = 0 }; \"$a $w\"")
    available_mb, wsl_bytes = out.split()
    return float(available_mb) / 1024, float(wsl_bytes) / GIB


def processes():
    out = powershell(
        "$now=Get-Date; Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,CommandLine,"
        "@{n='Age';e={ if ($_.CreationDate) { [int]($now - $_.CreationDate).TotalSeconds } else { -1 } }}"
        " | ConvertTo-Json -Compress")
    rows = json.loads(out)
    if len(rows) < 10:
        raise RuntimeError(f"unexpected process listing: {len(rows)} rows")
    return {int(r["ProcessId"]): r for r in rows}


COMPILERS = ("rustc.exe", "rustdoc.exe", "link.exe", "lld.exe", "lld-link.exe", "ld.lld.exe", "rust-lld.exe",
             "cl.exe", "clang.exe", "clang-cl.exe", "gcc.exe", "cc.exe", "ld.exe", "sccache.exe",
             "clippy-driver.exe")
STARTUP_GRACE_S = 120
BUILD_LIKE = re.compile(r"\s(build|test|check|clippy|rustc|run|bench|doc|install|nextest|llvm-cov)(\s|$)")


def compiles(procs):
    children = {}
    for pid, row in procs.items():
        children.setdefault(int(row["ParentProcessId"] or 0), []).append(pid)
    count = 0
    for pid, row in procs.items():
        if (row["Name"] or "").lower() != "cargo.exe":
            continue
        parent = procs.get(int(row["ParentProcessId"] or 0))
        if parent and (parent["Name"] or "").lower() in ("cargo.exe", "cargo-clippy.exe"):
            continue
        stack, compiling = list(children.get(pid, [])), False
        while stack:
            child = stack.pop()
            name = (procs[child]["Name"] or "").lower()
            if name in COMPILERS or name.startswith("build-script-"):
                compiling = True
                break
            stack.extend(children.get(child, []))
        if not compiling:
            age = row.get("Age")
            if isinstance(age, int) and 0 <= age < STARTUP_GRACE_S and BUILD_LIKE.search(row.get("CommandLine") or ""):
                compiling = True
        count += int(compiling)
    return count


def wsl_compiles():
    try:
        out = subprocess.run(["wsl.exe", "-e", "sh", "-c", "pgrep -x cargo | wc -l"],
                             capture_output=True, text=True, timeout=60).stdout.strip()
        return int(out or "0")
    except Exception:
        return 99  # unreadable: fail closed


def slots():
    out = subprocess.run([sys.executable, HOST_SLOTS, "status"], capture_output=True, text=True, timeout=120).stdout
    return json.loads(out)


def ready():
    status = slots()
    cube_prefixes = ("cube-ac-", "fence-1065-", "fence-1070-")
    queued = [q for q in status.get("queue", []) if str(q.get("work_id", "")).startswith(cube_prefixes)]
    claims = status["claims"] + status.get("queue", [])
    mine = [c for c in claims if str(c.get("work_id", "")).startswith("demotape-wasm-")]
    timed = bool(status.get("timed", {}).get("held"))
    paused = bool(glob.glob(f"{CUBE_ROOT}/cube-impl-*/tools/PAUSE") + glob.glob(f"{CUBE_ROOT}/cube-impl-*-tools/PAUSE"))
    lock_held = os.path.exists(LOCK)
    running = compiles(processes()) + wsl_compiles()
    available, wsl = memory()
    facts = (f"timed={timed} paused={paused} cube_queued={len(queued)} lock_held={lock_held} mine={len(mine)} "
             f"compiles={running} available_gib={available:.1f} vmmem_gib={wsl:.1f}")
    ok = (not timed and not paused and not queued and not lock_held and not mine
          and running <= 1 and available >= 50 and wsl <= 24)
    return ok, facts


def gate():
    streak = 0
    while True:
        try:
            ok, facts = ready()
        except Exception as error:  # unreadable: not ready
            ok, facts = False, f"unreadable: {error!r}"
        streak = streak + 1 if ok else 0
        log(f"gate ok={ok} streak={streak} {facts}")
        if streak >= 2:
            return
        time.sleep(60)


def main():
    os.makedirs(os.path.dirname(LOG), exist_ok=True)
    env = dict(os.environ, CARGO_TARGET_DIR=f"{ROOT}/target", CARGO_INCREMENTAL="0",
               TMP=f"{ROOT}/tmp", TEMP=f"{ROOT}/tmp", TMPDIR=f"{ROOT}/tmp")
    command = [sys.executable, HOST_SLOTS, "run", "--lane", "demotape", "--work-id", WORK_ID, "--cores", "4",
               "--priority", "below_normal", "--max-seconds", "5400", "--on-overdue", "flag", "--wait",
               "--wait-timeout", "900", "--cwd", CRATE, "--",
               sys.executable, LOCKRUN, WORK_ID, LOG, "--", "cargo", *CARGO_ARGS]
    guard_stops = 0
    while True:
        gate()
        log(f"start: {' '.join(CARGO_ARGS)}")
        code = subprocess.run(command, env=env, cwd=CRATE).returncode
        log(f"claim exit {code}")
        if code == 75:
            log("the Cube compile lock is held: back to the gate")
            time.sleep(60)
            continue
        if code == 99 and guard_stops < 2:
            guard_stops += 1
            log(f"guard stop {guard_stops}: back to the gate")
            time.sleep(60)
            continue
        return code


if __name__ == "__main__":
    sys.exit(main())
