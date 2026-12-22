"""Hosted timing probe for one training update, not for merging.

Runs the real trainer on made-up inputs, one run after another on the same
machine, and splits elapsed and processor time by the parts of an update. The
trainer prints a `phase-mark` line whenever its driving thread enters another
part. Those marks give elapsed and processor time for every run. In a sampled
run they also give each call stack its part, by the time of the sample.
"""

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import time
from bisect import bisect_right
from collections import Counter, defaultdict
from pathlib import Path

# Marks printed by the trainer, by the group they are reported in.
GROUPS = {
    "collect": ["collect"],
    "read back and check": ["check-games", "read-games", "recheck"],
    "prepare": ["prepare"],
    "learning step": ["learn-forward", "learn-backward", "learn-backward-shared"],
    "optimizer": ["optimizer"],
    "checkpoint and receipts": ["checkpoint", "receipts"],
    "archive": ["archive"],
    "everything else": ["schedule", "load-learner", "drop-batch", "commit"],
}
GROUP = {phase: group for group, phases in GROUPS.items() for phase in phases}
OUTSIDE = {"startup", "finish"}
ONE, WORKERS = "one thread", "workers"
PERIOD_NS = 5_000_000
# Receipts that hold times, so their own hashes differ from run to run too.
TIMED = {"collection.json", "update.json", "update-input.json", "complete.json", "completion.json"}
WORKER_LISTS = {"worker_timings", "collection_worker_timings"}
HEADER = re.compile(r"^(.*?)\s+(\d+)/(\d+)\s+(\d+)\.(\d{9}):\s*$")
FRAME = re.compile(r"^\s*[\da-fA-F]+\s+(.+)\s+\(([^()]+)\)\s*$")


def owner(phase, on_driver):
    """The driving thread shares the parallel backward, which is worker time."""
    return ONE if on_driver and phase != "learn-backward-shared" else WORKERS


def parse_marks(lines):
    process = driver = None
    marks = []
    for line in lines:
        word, _, rest = line.partition(" ")
        if word == "phase-thread":
            pid, path = rest.split()
            process, driver = int(pid), int(path.rsplit("/", 1)[-1])
        elif word == "phase-mark":
            phase, wall, cpu, own = rest.split()
            if phase not in GROUP and phase not in OUTSIDE:
                raise ValueError(f"unknown part {phase}")
            marks.append((phase, int(wall), int(cpu), int(own)))
    if process is None or not marks or marks[-1][0] != "finish":
        raise ValueError("the trainer's marks are incomplete")
    if any(later[1] < earlier[1] for earlier, later in zip(marks, marks[1:])):
        raise ValueError("the trainer's marks are out of order")
    return process, driver, marks


def split_updates(marks):
    """Per update and part: elapsed, one-thread and worker nanoseconds."""
    updates = []
    for start, end in zip(marks, marks[1:]):
        phase = start[0]
        if phase == "schedule":
            updates.append(defaultdict(lambda: [0, 0, 0]))
        if phase in OUTSIDE:
            continue
        wall, cpu, own = (end[i] - start[i] for i in (1, 2, 3))
        if owner(phase, True) == WORKERS:
            own = 0
        for index, value in enumerate((wall, own, max(cpu - own, 0))):
            updates[-1][phase][index] += value
    # A run that stops early still looks at the update it does not start.
    return [update for update in updates if "collect" in update]


def grouped(updates):
    """Mean seconds per update: group to elapsed, one thread, workers."""
    table = {group: [0.0, 0.0, 0.0] for group in GROUPS}
    for update in updates:
        for phase, values in update.items():
            for index, value in enumerate(values):
                table[GROUP[phase]][index] += value / 1e9 / len(updates)
    return table


def timing_table(name, updates):
    rows = [f"{name}: seconds per update, mean of {len(updates)} updates"]
    rows.append(f"  {'part':<26}{'elapsed':>10}{'one thread':>12}{'workers':>10}{'elapsed %':>11}")
    table = grouped(updates)
    whole = sum(values[0] for values in table.values())
    for group, values in table.items():
        rows.append(f"  {group:<26}{values[0]:>10.3f}{values[1]:>12.3f}{values[2]:>10.3f}"
                    f"{100 * values[0] / whole:>11.1f}")
    sums = [sum(values[index] for values in table.values()) for index in range(3)]
    rows.append(f"  {'whole update':<26}{sums[0]:>10.3f}{sums[1]:>12.3f}{sums[2]:>10.3f}{100.0:>11.1f}")
    rows.append("  finer parts (elapsed, one thread, workers):")
    for phase in GROUP:
        values = [sum(update[phase][i] for update in updates if phase in update)
                  / 1e9 / len(updates) for i in range(3)]
        rows.append(f"    {phase:<24}{values[0]:>10.3f}{values[1]:>12.3f}{values[2]:>10.3f}")
    rows.append("  elapsed per update: " + ", ".join(GROUPS))
    for index, update in enumerate(updates):
        parts = grouped([update])
        rows.append(f"    {index:>3} {sum(v[0] for v in parts.values()):>9.3f} |"
                    + "".join(f"{v[0]:>9.3f}" for v in parts.values()))
    return rows


def parse_stacks(lines):
    """Yields name, process, thread, time in ns and frames, leaf first."""
    head, frames = None, []
    for line in lines:
        if match := FRAME.match(line):
            symbol = re.sub(r"\+0x[0-9a-fA-F]+$", "", match[1])
            frames.append(sys.intern(f"{symbol} ({match[2].rsplit('/', 1)[-1]})"))
        elif match := HEADER.match(line):
            if head:
                yield *head, tuple(frames)
            head = (match[1].strip(), int(match[2]), int(match[3]), int(match[4]) * 10**9 + int(match[5]))
            frames = []
        elif line.strip():
            raise ValueError(f"unknown stack line: {line!r}")
    if head:
        yield *head, tuple(frames)


def attribute(samples, process, driver, marks):
    """Counts stacks per part and kind of thread. Every sample lands once."""
    times = [mark[1] for mark in marks]
    stacks = defaultdict(Counter)
    threads = Counter()
    left_out = Counter()
    for name, pid, tid, when, frames in samples:
        index = bisect_right(times, when) - 1
        phase = marks[index][0] if index >= 0 else "startup"
        if pid != process:
            left_out["other processes"] += 1
        elif phase in OUTSIDE:
            left_out[phase] += 1
        else:
            stacks[phase, owner(phase, tid == driver)][frames] += 1
            threads[phase, name, tid == driver] += 1
    return stacks, threads, left_out


def is_kernel(frame):
    return frame.endswith(("([kernel.kallsyms])", "([kernel])")) or ".ko)" in frame


def stack_report(name, stacks, threads, left_out):
    parts = defaultdict(Counter)
    for (phase, kind), counted in stacks.items():
        parts[GROUP[phase], kind].update(counted)
    total = sum(counted.total() for counted in parts.values())
    if not total or not any("mtg_kernel" in frame for counted in parts.values()
                            for frames in counted for frame in frames):
        raise ValueError("no named engine stacks inside the updates")
    rows = [f"{name}: {total} samples inside updates, one per {PERIOD_NS / 1e6:g} ms of processor time",
            f"  left out: {dict(left_out)}", "  processor time by part, percent of all updates:"]
    ordered = [(group, kind) for group in GROUPS for kind in (ONE, WORKERS)]
    check = 0
    for group, kind in ordered:
        hits = parts[group, kind].total()
        check += hits
        kernel = sum(n for frames, n in parts[group, kind].items() if frames and is_kernel(frames[0]))
        rows.append(f"    {group:<26}{kind:<12}{100 * hits / total:>7.2f}   kernel {100 * kernel / total:>6.2f}")
    if check != total:
        raise ValueError("the parts do not add up to all samples")
    rows.append(f"    {'sum':<38}{100 * check / total:>7.2f}")
    for group, kind in ordered:
        counted = parts[group, kind]
        hits = counted.total()
        if not hits:
            continue
        own, inclusive = Counter(), Counter()
        for frames, n in counted.items():
            own[frames[0] if frames else "(no stack)"] += n
            for frame in set(frames):
                inclusive[frame] += n
        rows.append(f"  {group}, {kind}: {100 * hits / total:.2f} percent, {len(counted)} stacks")
        for title, counts in (("itself", own), ("with callees", inclusive)):
            rows.append(f"    ten largest functions, {title}, percent of this part:")
            rows.extend(f"      {100 * n / hits:>6.2f}  {frame[:220]}" for frame, n in counts.most_common(10))
    rows.append("  threads (part, name, driving thread, samples):")
    rows.extend(f"    {phase:<24}{thread:<18}{driving!s:<7}{n}"
                for (phase, thread, driving), n in sorted(threads.items(), key=lambda item: -item[1]))
    return rows


def strip_times(value):
    """Drops time fields and names a timed receipt by its path, not its hash."""
    if isinstance(value, dict):
        out = {}
        for key, child in value.items():
            if key in WORKER_LISTS:
                continue
            if key.endswith(("_seconds", "_ns", "_nanos")) and isinstance(child, (int, float)):
                continue
            out[key] = strip_times(child)
        if set(out) == {"path", "sha256"} and Path(out["path"]).name in TIMED:
            out["sha256"] = "timed receipt"
        return out
    if isinstance(value, list):
        return [strip_times(child) for child in value]
    return value


def fingerprint(root):
    """Every result file: timed receipts without times, all others by hash."""
    files = {}
    for path in sorted(root.rglob("*")):
        if not path.is_file() or path.name == "run.lock":
            continue
        name = path.relative_to(root).as_posix()
        data = path.read_bytes()
        if path.name in TIMED or name == "run.json":
            files[name] = strip_times(json.loads(data))
        else:
            files[name] = hashlib.sha256(data).hexdigest()
    return files


def without_read_mode(files):
    """The resident run's settings differ in one field, so does their hash."""
    files = json.loads(json.dumps(files))
    digest = files["run.json"].get("run_config_sha256")
    files["run.json"]["config"].pop("verified_reads", None)

    def walk(value):
        if isinstance(value, dict):
            return {key: walk(child) for key, child in value.items()}
        if isinstance(value, list):
            return [walk(child) for child in value]
        return "settings hash" if digest is not None and value == digest else value

    return walk(files)


def differences(left, right, where=""):
    if isinstance(left, dict) and isinstance(right, dict):
        for key in sorted(set(left) | set(right)):
            if key not in left or key not in right:
                yield f"{where}/{key}: only in one run"
            else:
                yield from differences(left[key], right[key], f"{where}/{key}")
    elif isinstance(left, list) and isinstance(right, list) and len(left) == len(right):
        for index, pair in enumerate(zip(left, right)):
            yield from differences(*pair, f"{where}[{index}]")
    elif left != right:
        yield f"{where}: {str(left)[:120]} != {str(right)[:120]}"


class Probe:
    def __init__(self, trainer, inputs, results, work):
        self.trainer, self.inputs, self.results, self.work = trainer, inputs, results, work
        self.files, self.errors = {}, []
        self.summary = (results / "summary.txt").open("a", encoding="utf-8")

    def say(self, *rows):
        for row in rows:
            print(row, flush=True)
            print(row, file=self.summary, flush=True)

    def run(self, name, case, updates, sampled=False):
        output = self.inputs / "run"
        shutil.rmtree(output, ignore_errors=True)
        clock = self.results / f"{name}-time.txt"
        data = self.work / "perf.data"
        command = ["time", "-o", clock, "-f", "%e %U %S %M", self.trainer,
                   self.inputs / f"{case}.json", "--max-new-iterations", updates]
        if sampled:
            command = ["perf", "record", "-k", "mono", "-e", "cpu-clock", "-c", PERIOD_NS,
                       "--call-graph", "fp", "-o", data, "--", *command]
        errors = self.results / f"{name}-stderr.txt"
        with (self.results / f"{name}-stdout.txt").open("w") as out, errors.open("w") as err:
            status = subprocess.run([str(part) for part in command], stdout=out, stderr=err).returncode
        lines = errors.read_text(errors="replace").splitlines()
        if status:
            other = [line for line in lines if not line.startswith(("phase-", "game-bytes", "checkpoint-bytes"))]
            raise RuntimeError(f"{name} ended with {status}: " + "\n".join(other[-20:]))
        wall, user, system, peak = map(float, clock.read_text().split())
        process, driver, marks = parse_marks(lines)
        parts = split_updates(marks)
        if len(parts) != updates:
            raise RuntimeError(f"{name} ran {len(parts)} of {updates} updates")
        self.say("", f"{name}: wall {wall:.1f} s, user {user:.1f} s, system {system:.1f} s, "
                     f"peak memory {peak / 1024:.0f} MiB, {updates} updates")
        self.say(*timing_table(name, parts))
        for kind, unit in (("game-bytes", "game"), ("checkpoint-bytes", "checkpoint")):
            sizes = [tuple(map(int, line.split()[1:])) for line in lines if line.startswith(kind + " ")]
            before, after = (sum(size[i] for size in sizes) / len(sizes) for i in (0, 1))
            self.say(f"  bytes per {unit}: {before:.0f} before, {after:.0f} after compression, "
                     f"{len(sizes)} written")
        self.receipts(name, output)
        if sampled:
            lost = [line for line in lines if "lost" in line.lower()]
            self.say(*(f"  sampler: {line}" for line in lost))
            self.stacks(name, data, process, driver, marks)
        self.files[name] = fingerprint(output)
        shutil.rmtree(output)
        return sum(values[0] for part in parts for values in part.values()) / 1e9 / updates

    def receipts(self, name, output):
        rows = []
        for path in sorted(output.glob("iterations/*/attempt-*/update/update.json")):
            update = json.loads(path.read_text())
            rows.append(update)
        with (self.results / f"{name}-updates.jsonl").open("w") as out:
            for update in rows:
                print(json.dumps(update), file=out)
        for index, update in enumerate(rows):
            self.say(f"  update {index}: {update['physical_decisions']} decisions, "
                     f"{update['policy_substeps']} policy steps, state {update['after_state_sha256']}")

    def stacks(self, name, data, process, driver, marks):
        command = ["perf", "script", "--ns", "--no-inline", "-F", "comm,pid,tid,time,ip,sym,dso", "-i", str(data)]
        with (self.results / f"{name}-script-errors.txt").open("w") as err:
            with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=err, text=True, errors="replace") as script:
                found = attribute(parse_stacks(script.stdout), process, driver, marks)
        if script.returncode:
            raise RuntimeError(f"reading the samples of {name} ended with {script.returncode}")
        data.unlink()
        with (self.results / f"{name}-stacks.jsonl").open("w") as out:
            for (phase, kind), counted in found[0].items():
                for frames, n in counted.most_common():
                    print(json.dumps({"part": phase, "kind": kind, "count": n, "leaf_first": frames}), file=out)
        self.say(*stack_report(name, *found))

    def compare(self, left, right, read_mode=False):
        files = [self.files[left], self.files[right]]
        if read_mode:
            files = [without_read_mode(item) for item in files]
        found = list(differences(*files))
        self.say("", f"{left} and {right}: {len(files[0])} and {len(files[1])} result files, "
                     + (f"{len(found)} differences" if found else "the same except time fields"
                        + (" and the read mode" if read_mode else "")))
        self.say(*(f"  {row}" for row in found[:40]))
        if found:
            self.errors.append(f"{left} and {right} differ")


def measure(arguments):
    arguments.results.mkdir(parents=True, exist_ok=True)
    probe = Probe(arguments.trainer.resolve(), arguments.inputs.resolve(),
                  arguments.results.resolve(), arguments.work.resolve())
    started = time.monotonic()

    def updates_for(seconds):
        return max(3, min(64, round(arguments.seconds / seconds)))

    # Short runs first: they show that every setting works and set the length.
    plain = updates_for(probe.run("warmup-plain", "plain", 2))
    table = updates_for(probe.run("warmup-table", "table", 2))
    probe.run("warmup-resident", "resident", 1)
    probe.say("", f"updates per run: {plain} plain, {table} with the card table")

    probe.run("plain-1", "plain", plain)
    probe.run("plain-sampled", "plain", plain, sampled=True)
    probe.compare("plain-1", "plain-sampled")
    probe.run("table-1", "table", table)
    probe.run("table-sampled", "table", table, sampled=True)
    probe.compare("table-1", "table-sampled")
    probe.run("resident-1", "resident", plain)
    probe.compare("plain-1", "resident-1", read_mode=True)
    probe.run("plain-2", "plain", plain)
    probe.compare("plain-1", "plain-2")
    probe.run("resident-2", "resident", plain)
    probe.compare("plain-1", "resident-2", read_mode=True)
    probe.run("plain-3", "plain", plain)
    probe.compare("plain-1", "plain-3")
    # For information only: this setting changes the saved results.
    probe.run("partition4-1", "partition4", plain)
    probe.say("", f"all runs took {(time.monotonic() - started) / 60:.1f} minutes")
    if probe.errors:
        sys.exit("; ".join(probe.errors))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", type=Path, required=True)
    parser.add_argument("--inputs", type=Path, required=True)
    parser.add_argument("--results", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--seconds", type=float, default=150.0, help="target length of a run")
    measure(parser.parse_args())
