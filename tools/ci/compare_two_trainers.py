"""Hosted comparison of two trainer programs, not for merging.

`plan` reads the list of programs (`two_trainers.json`) and prints the jobs
that build them. An entry has a name, the commit to check out ("head" or a
commit that prints the same `phase-mark` lines), the compiler flags, link-time
optimization on (the repository's release settings) or off, and optionally how
many separate copies to build. Entries whose flags use a recorded profile are
built after the recording.

`compare` only knows two programs. It runs them in turns on the same made-up
training, prints the time of each part of an update and requires the same
result files.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import time
from collections import defaultdict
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
# Receipts that hold times, so their own hashes differ from run to run too.
TIMED = {"collection.json", "update.json", "update-input.json", "complete.json", "completion.json"}
WORKER_LISTS = {"worker_timings", "collection_worker_timings"}


def parse_marks(lines):
    marks = []
    for line in lines:
        word, _, rest = line.partition(" ")
        if word == "phase-mark":
            phase, wall, cpu, own = rest.split()
            if phase not in GROUP and phase not in OUTSIDE:
                raise ValueError(f"unknown part {phase}")
            marks.append((phase, int(wall), int(cpu), int(own)))
    if not marks or marks[-1][0] != "finish":
        raise ValueError("the trainer's marks are incomplete")
    if any(later[1] < earlier[1] for earlier, later in zip(marks, marks[1:])):
        raise ValueError("the trainer's marks are out of order")
    return marks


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
        if phase == "learn-backward-shared":
            # The driving thread shares this work, so all of it is worker time.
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


# Fields that name the program which wrote a file, not a result.
PROGRAM = {"executable_sha256", "git_commit", "implementation_sha256", "tracked_tree_sha256"}
# A is the first program, B the second. Neighbours form a pair.
ORDER = {"plain": "ABBAAB", "table": "ABBA"}
RATIOS = {"whole update": list(GROUPS), "games": ["collect"], "learning step": ["learning step"]}


def normalize(value, name, excepted, where=""):
    """Drops times, blanks the program's name, and notes every such field."""
    if isinstance(value, dict):
        out = {}
        for key, child in value.items():
            field = f"{where}.{key}" if where else key
            if key in WORKER_LISTS or (
                key.endswith(("_seconds", "_ns", "_nanos")) and isinstance(child, (int, float))
            ):
                excepted[name, field, "time"].add("")
            elif key in PROGRAM and isinstance(child, str):
                excepted[name, field, "program"].add(child)
                out[key] = "program"
            else:
                out[key] = normalize(child, name, excepted, field)
        if set(out) == {"path", "sha256"} and Path(out["path"]).name in TIMED:
            excepted[name, f"{where}.sha256", "hash of a receipt that holds times"].add("")
            out["sha256"] = "timed receipt"
        return out
    if isinstance(value, list):
        return [normalize(child, name, excepted, f"{where}[]") for child in value]
    return value


def fingerprint(root):
    """Every result file: receipts field by field, all others by their hash."""
    files, excepted = {}, defaultdict(set)
    for path in sorted(root.rglob("*")):
        # The lock file is empty and only shows that a run is active.
        if not path.is_file() or path.name == "run.lock":
            continue
        name = path.relative_to(root).as_posix()
        data = path.read_bytes()
        if path.name in TIMED or name == "run.json":
            files[name] = normalize(json.loads(data), path.name, excepted)
        else:
            files[name] = hashlib.sha256(data).hexdigest()
    return files, excepted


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


def plan(listing, head):
    """The build jobs of a list, in the form a workflow matrix takes."""
    programs = {}
    for entry in listing["programs"]:
        unknown = set(entry) - {"name", "commit", "flags", "lto", "copies"}
        name, commit = entry["name"], entry["commit"]
        if unknown or name in programs or not re.fullmatch(r"[a-z0-9]+", name):
            raise ValueError(f"bad or repeated program entry: {entry}")
        if commit != "head" and not re.fullmatch(r"[0-9a-f]{40}", commit):
            raise ValueError(f"{name}: name a full commit or \"head\"")
        if entry["lto"] not in ("on", "off"):
            raise ValueError(f"{name}: lto is \"on\" or \"off\"")
        programs[name] = dict(entry, commit=head if commit == "head" else commit)
    pair = listing["compare"]
    if len(pair) != 2 or pair[0] == pair[1] or not set(pair) <= set(programs):
        raise ValueError("compare two different programs of the list")
    recording = [name for name, entry in programs.items() if "profile-generate=" in entry["flags"]]
    stages = {"first": [], "guided": []}
    for entry in programs.values():
        copies = entry.pop("copies", 1)
        stage = "guided" if "profile-use=" in entry["flags"] else "first"
        stages[stage].extend(dict(entry, copy=copy) for copy in range(1, copies + 1))
    if len(recording) != bool(stages["guided"]):
        raise ValueError("a recorded profile needs one recording program, and the other way round")
    return {
        "first": json.dumps(stages["first"]),
        "guided": json.dumps(stages["guided"]),
        "recording": recording[0] if recording else "",
        "pair": " ".join(pair),
    }


class Comparison:
    def __init__(self, programs, inputs, results):
        self.programs, self.inputs, self.results = programs, inputs, results
        self.runs, self.first, self.errors = defaultdict(list), {}, []
        self.excepted = defaultdict(set)
        self.summary = (results / "summary.txt").open("a", encoding="utf-8")

    def say(self, *rows):
        for row in rows:
            print(row, flush=True)
            print(row, file=self.summary, flush=True)

    def bytes_of_copies(self, folder):
        """Copies of one program were built apart from the same inputs."""
        found = defaultdict(list)
        for path in sorted(folder.glob("program-*-*/trainer")):
            name = path.parent.name.split("-")[1]
            data = path.read_bytes()
            found[name].append(data)
            self.say(f"{path.parent.name}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}")
        for name, copies in found.items():
            if len(copies) < 2:
                continue
            same = all(copy == copies[0] for copy in copies)
            self.say(f"separate builds of {name}: {'the same bytes' if same else 'DIFFERENT BYTES'}")
            if not same:
                print(f"::warning::separate builds of {name} differ", flush=True)

    def environment(self, program):
        folder = self.results.parent / f"tanh-{program}"
        folder.mkdir(exist_ok=True)
        return dict(os.environ, MTG_KERNEL_VECTOR_TANH_DIR=str(folder))

    def settle(self, program):
        """The activation proof runs once per program, before any timing."""
        subprocess.run([str(self.programs[program]), "--settle-vector-tanh"],
                       env=self.environment(program), check=True)
        records = sorted(path.name for path in (self.results.parent / f"tanh-{program}").iterdir())
        self.say(f"{program}: activation proof settled, records {records}")
        if not records:
            raise RuntimeError(f"{program} kept no activation proof, so every run would repeat it")

    def run(self, program, case, updates, label):
        name = f"{case}-{label}-{program}"
        output = self.inputs / "run"
        shutil.rmtree(output, ignore_errors=True)
        clock, errors = (self.results / f"{name}-{kind}.txt" for kind in ("time", "stderr"))
        command = ["time", "-o", clock, "-f", "%e %U %S %M", self.programs[program],
                   self.inputs / f"{case}.json", "--max-new-iterations", updates]
        with (self.results / f"{name}-stdout.txt").open("w") as out, errors.open("w") as err:
            status = subprocess.run([str(part) for part in command], stdout=out, stderr=err,
                                    env=self.environment(program)).returncode
        lines = errors.read_text(errors="replace").splitlines()
        if status:
            other = [line for line in lines if not line.startswith(("phase-", "game-bytes", "checkpoint-bytes"))]
            raise RuntimeError(f"{name} ended with {status}: " + "\n".join(other[-20:]))
        wall, user, system, peak = map(float, clock.read_text().split())
        parts = split_updates(parse_marks(lines))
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
        files, excepted = fingerprint(output)
        for field, values in excepted.items():
            self.excepted[field] |= values
        shutil.rmtree(output)
        table = grouped(parts)
        whole = {
            measure: (sum(table[group][0] for group in groups),
                      sum(table[group][1] + table[group][2] for group in groups))
            for measure, groups in RATIOS.items()
        }
        return name, whole, files

    def check(self, case, name, files):
        """Every run of a case must leave the files of the case's first run."""
        if case not in self.first:
            states = [value["after_state_sha256"] for path, value in files.items()
                      if path.endswith("/update.json")]
            self.first[case] = name, files
            self.say(f"  {len(files)} result files, state after the last update {states[-1]}")
            return
        first, expected = self.first[case]
        found = list(differences(expected, files))
        self.say(f"  result files against {first}: {len(expected)} and {len(files)}, "
                 + (f"{len(found)} DIFFERENCES" if found else "the same except the listed fields"))
        self.say(*(f"    {row}" for row in found[:40]))
        if found:
            self.errors.append(f"{name} differs from {first}")

    def ratios(self, case, names):
        first, second = names
        runs = self.runs[case]
        pairs = [dict(runs[index:index + 2]) for index in range(0, len(runs), 2)]
        self.say("", f"{case}: {second} to {first}, by pairs of neighbouring runs (below 1 is faster)")
        self.say(f"  {'seconds per update':<16}{'':<12}{first:>10}{second:>10}{'median':>9}{'pairs':>9}")
        for measure in RATIOS:
            for index, kind in enumerate(("elapsed", "processor")):
                middle = [statistics.median(pair[name][measure][index] for pair in pairs) for name in names]
                ratio = [pair[second][measure][index] / pair[first][measure][index] for pair in pairs]
                self.say(f"  {measure:<16}{kind:<14}{middle[0]:>10.3f}{middle[1]:>10.3f}"
                         f"{statistics.median(ratio):>9.4f}   " + " ".join(f"{value:.4f}" for value in ratio))

    def exceptions(self):
        self.say("", "fields left out of the comparison (file, field, reason):")
        for (name, field, reason), values in sorted(self.excepted.items()):
            note = (", differs" if len(values) > 1 else ", the same in all runs") if reason == "program" else ""
            self.say(f"  {name}: {field} ({reason}{note})")
        self.say("  run.lock: the whole file (empty lock)")


def compare(arguments):
    results = arguments.results.resolve()
    results.mkdir(parents=True, exist_ok=True)
    names = arguments.pair.split()
    programs = {name: (arguments.programs / f"program-{name}-1/trainer").resolve() for name in names}
    comparison = Comparison(programs, arguments.inputs.resolve(), results)
    started = time.monotonic()
    comparison.bytes_of_copies(arguments.programs)
    for name in names:
        comparison.settle(name)
    for case, order in ORDER.items():
        # A short run of each program shows that it works and sets the length.
        warm = [comparison.run(name, case, 2, "warmup")[1]["whole update"][0] for name in names]
        most = len(json.loads((comparison.inputs / f"{case}.json").read_text())["iterations"])
        updates = max(3, min(most, round(arguments.seconds / statistics.mean(warm))))
        comparison.say("", f"{case}: {updates} updates per run")
        for index, letter in enumerate(order, 1):
            program = names["AB".index(letter)]
            name, whole, files = comparison.run(program, case, updates, str(index))
            comparison.runs[case].append((program, whole))
            comparison.check(case, name, files)
    for case in ORDER:
        comparison.ratios(case, names)
    comparison.exceptions()
    comparison.say("", f"all runs took {(time.monotonic() - started) / 60:.1f} minutes")
    if comparison.errors:
        sys.exit("; ".join(comparison.errors))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    planned = commands.add_parser("plan")
    planned.add_argument("--list", type=Path, default=Path(__file__).with_name("two_trainers.json"))
    planned.add_argument("--head", required=True, help="commit that \"head\" stands for")
    compared = commands.add_parser("compare")
    compared.add_argument("--pair", required=True, help="the two program names, first and second")
    compared.add_argument("--programs", type=Path, required=True, help="folder with program-NAME-COPY/trainer")
    compared.add_argument("--inputs", type=Path, required=True)
    compared.add_argument("--results", type=Path, required=True)
    compared.add_argument("--seconds", type=float, default=120.0, help="target length of a run")
    arguments = parser.parse_args()
    if arguments.command == "plan":
        for key, value in plan(json.loads(arguments.list.read_text()), arguments.head).items():
            print(f"{key}={value}")
    else:
        compare(arguments)


if __name__ == "__main__":
    main()
