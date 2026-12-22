"""Temporary: name the file that makes Cargo compile the Store tests again. Not for merging."""

import datetime
import glob
import os
import re
import shlex
import subprocess
import sys
import time

FEATURES = "limited-fdn-fixtures native-training-store-v2-production"
BUILD = ["cargo", "test", "--release", "--locked", "-p", "mtg-kernel", "--features", FEATURES, "--lib", "--no-run"]
WORKFLOW = ".github/workflows/ci.yml"


def stamp(seconds):
    return datetime.datetime.fromtimestamp(seconds, datetime.timezone.utc).strftime("%H:%M:%S.%f")


def newer(label):
    """Print each watched file that is missing or newer than the build that watches it."""
    print(f"PROBE {label}: files newer than the build", flush=True)
    for output in glob.glob("target/release/build/mtg-kernel-*/output"):
        reference = os.stat(output).st_mtime
        print(f"PROBE   build script ran at {stamp(reference)} ({output})")
        text = open(output, encoding="utf-8", errors="replace").read()
        paths = re.findall(r"^cargo:{1,2}rerun-if-changed=(.*)$", text, re.M)
        report([os.path.join("mtg-kernel", path.strip()) for path in paths], reference)
    for listing in glob.glob("target/release/deps/mtg_kernel-*.d"):
        started = glob.glob("target/release/.fingerprint/mtg-kernel-*/invoked.timestamp")
        reference = max(os.stat(path).st_mtime for path in started)
        print(f"PROBE   compiler started at {stamp(reference)} ({listing})")
        text = open(listing, encoding="utf-8", errors="replace").read()
        first = next(line for line in text.splitlines() if ": " in line)
        paths = [path.replace("\\ ", " ") for path in re.split(r"(?<!\\) ", first.split(": ", 1)[1])]
        report([os.path.join(".", path) for path in paths if path], reference)


def report(paths, reference):
    found = []
    for path in sorted(set(paths)):
        try:
            changed = os.stat(path).st_mtime
        except OSError as error:
            print(f"PROBE     MISSING {path}: {error}")
            continue
        if changed > reference:
            found.append((changed, path))
    print(f"PROBE     {len(set(paths))} watched, {len(found)} newer")
    for changed, path in sorted(found, reverse=True)[:15]:
        print(f"PROBE     NEWER {stamp(changed)} {path}", flush=True)


def ask(label, limit=150):
    """Run the same build again and print Cargo's own reason, if it wants to compile."""
    print(f"PROBE {label}: the same build again", flush=True)
    started = time.time()
    child = subprocess.Popen([*BUILD, "-v"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                             encoding="utf-8", errors="replace")
    fresh = True
    for line in child.stdout:
        if "mtg-kernel" in line and re.search(r"\b(Dirty|Fresh|Compiling)\b", line):
            print(f"PROBE     {time.time() - started:5.1f} s {line.strip()[:400]}", flush=True)
            if re.search(r"\b(Dirty|Compiling)\b", line):
                fresh = False
        if "Running `" in line and "crate-name mtg_kernel" in line:
            break
        if time.time() - started > limit:
            break
    subprocess.run(["taskkill", "/T", "/F", "/PID", str(child.pid)], capture_output=True, check=False)
    child.wait()
    print(f"PROBE     {'fresh' if fresh else 'COMPILES AGAIN'}", flush=True)
    return fresh


def command(name):
    """The one-line command of a workflow step, here or on main."""
    text = open(WORKFLOW, encoding="utf-8").read()
    step = text[text.index(f"- name: {name}"):]
    return re.search(r"^          (python python/tools/run_rust_lib_filters\.py .*)$", step, re.M)[1].strip()


def timed(label, line):
    started = time.time()
    code = subprocess.run([sys.executable, *shlex.split(line)[1:]], check=False).returncode
    print(f"PROBE {label}: exit {code} after {(time.time() - started) / 60:.1f} min", flush=True)
    return code


if __name__ == "__main__":
    merged = command("Validate FDN profiles and ordinary departures under the native Store feature")
    if sys.argv[1] == "merged":
        raise SystemExit(timed("the group's one call", merged))
    first = merged.replace(" ordinary_departure_retains_color_proof actual_grant_source_still_requires_successor", "")
    assert first != merged
    print(f"PROBE build: exit {subprocess.run(BUILD, check=False).returncode}", flush=True)
    newer("after the build")
    if ask("after the build"):
        timed("the first step's tests", first)
        newer("after the tests")
        ask("after the tests")
    status = subprocess.run(["git", "--no-optional-locks", "status", "--porcelain"], capture_output=True, text=True,
                            check=False)
    print(f"PROBE git status: {status.stdout[:600]!r}")
