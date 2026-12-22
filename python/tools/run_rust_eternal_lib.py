"""Package one Eternal test binary, run the remaining cases and check the parts."""

from __future__ import annotations

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tarfile

from run_rust_integration_tests import MAX_COMMAND, TEST_LINE, command_length
from run_rust_lib_filters import (
    DEFAULT_FILTER_TIMEOUT_SECONDS, KNOWN_FAILURES_PATH, REPO_ROOT, compiled_names, listed_names,
    read_default_library_list, run_recorded_filter,
)

KNOWN = Path(__file__).with_name("rust_eternal_only_known_failures.json")
WORKFLOW = REPO_ROOT / ".github/workflows/ci.yml"
BINARY = REPO_ROOT / ("eternal-tests.exe" if sys.platform == "win32" else "eternal-tests")


def package(messages: Path) -> None:
    # Cargo names the executable, even on a cache hit. Never glob target/ for
    # a possibly stale binary. Parts have no Cargo build or fallback.
    artifacts = [json.loads(line) for line in messages.read_text(encoding="utf-8").splitlines()]
    executable, = [row["executable"] for row in artifacts
                   if row["reason"] == "compiler-artifact" and row.get("executable")
                   and row["target"]["kind"] == ["lib"] and row["profile"]["test"]]
    names, ignored = (compiled_names(executable, DEFAULT_FILTER_TIMEOUT_SECONDS, ignored=value)
                      for value in (False, True))
    if not names or not set(ignored) <= set(names):
        raise ValueError("Empty or inconsistent Eternal library list")
    Path("listed.json").write_text(json.dumps({"listed": names, "ignored": ignored}))
    Path("commit").write_text(os.environ["GITHUB_SHA"])
    with tarfile.open("eternal-lib.tar", "w") as archive:
        archive.add(executable, arcname=BINARY.name)
        archive.add("commit")
    print(f"Eternal library: {len(names)} tests, {len(ignored)} ignored")


def workflow_filters(workflow: Path, system: str) -> set[str]:
    """Read the actual multiline Eternal library calls for this system."""
    filters = set()
    text = workflow.read_text(encoding="utf-8").replace("\\\n", " ")
    other_system = "Windows" if system == "Linux" else "Linux"
    for step in text.split("\n      - name: "):
        if f"runner.os == '{other_system}'" in step:
            continue
        for line in step.splitlines():
            _, marker, args = line.partition("run_rust_lib_filters.py --features eternal-fixtures ")
            if not marker or line.lstrip().startswith("#"):
                continue
            words = shlex.split(args)
            if "--test" in words or "--example" in words:
                continue
            # The four event producers run again under full_text_v1::tests::.
            # Their shell variable and tee arguments are not filters.
            if any("$producer" in word for word in words):
                continue
            filters.update(word for word in words if word not in ("--lib", "--nocapture"))
    if not filters or any(word.startswith("-") for word in filters):
        raise ValueError("Missing or unsupported Eternal library filters")
    return filters


def selection(runnable: set[str], other: set[str], filters: set[str], known: dict) -> tuple[list[str], set[str]]:
    remaining = {name for name in runnable - other if not any(f in name for f in filters)}
    if not isinstance(known, dict) or not all(name and isinstance(reason, str) and reason.strip()
                                              for name, reason in known.items()):
        raise ValueError("Each known Eternal failure needs a name and reason")
    return sorted(remaining - known.keys()), known.keys() - remaining


def selection_errors(selected: list[str], stale: set[str]) -> list[str]:
    errors = []
    if not selected:
        errors.append("Empty Eternal-only selection")
    if stale:
        errors.append(f"Stale Eternal failures, remove these lines from {KNOWN.name}: {sorted(stale)}")
    return errors


def batches(selected: list[str]):
    """Keep each libtest command within the Windows limit, including quoting."""
    prefix = [str(BINARY), "--exact"]
    command = prefix.copy()
    for name in selected:
        if command_length([*prefix, name]) > MAX_COMMAND:
            raise ValueError(f"Test name too long: {name}")
        if command_length([*command, name]) > MAX_COMMAND:
            yield command
            command = prefix.copy()
        command.append(name)
    if len(command) > len(prefix):
        yield command


def run_selected(selected: list[str], known: dict, stale: set[str]) -> None:
    # Every batch and every expected failure gets its own deadline. Never
    # print a CalledProcessError containing the full command line.
    failures = selection_errors(selected, stale)

    def attempt(command, label):
        try:
            return run_recorded_filter(command, DEFAULT_FILTER_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired:
            failures.append(f"{label} timed out after {DEFAULT_FILTER_TIMEOUT_SECONDS}s")
        except OSError as error:
            failures.append(f"{label} could not run: {error}")

    for index, command in enumerate(batches(selected), 1):
        label = f"batch {index} (starts with {command[2]})"
        result = attempt(command, label)
        if result is not None and result.returncode:
            failed = [match[1] for line in result.stdout.decode("utf-8", "replace").splitlines()
                      if (match := TEST_LINE.match(line)) and match[2] == "FAILED"]
            failures.append(f"{label} exited {result.returncode}, failed tests ({len(failed)}): {failed[:20]}")

    # Only an explicit single-case libtest failure can satisfy an exception.
    passed = []
    for name, reason in known.items():
        if name in stale:
            continue
        print(f"Checking known failure {name}: {reason}", flush=True)
        result = attempt([str(BINARY), "--exact", name], name)
        if result is None:
            continue
        lines = result.stdout.decode("utf-8", "replace").splitlines()
        outcomes = [match.groups() for line in lines if (match := TEST_LINE.match(line))]
        if result.returncode == 0 and outcomes == [(name, "ok")]:
            passed.append(name)
        elif result.returncode != 101 or outcomes != [(name, "FAILED")] or not any(
                line.startswith("test result: FAILED. 0 passed; 1 failed; 0 ignored;") for line in lines):
            failures.append(f"Expected one reported test failure for {name}, got exit {result.returncode}")
    if passed:
        failures.append(f"These tests pass now. Remove their lines from {KNOWN.name}: {passed}")
    if failures:
        raise ValueError("Eternal library failures:\n" + "\n".join(failures))


def covered_elsewhere(default: Path, limited: Path) -> set[str]:
    limited_names = listed_names(limited.read_text(encoding="utf-8"))
    if not limited_names:
        raise ValueError("Empty Limited library list")
    skipped = json.loads(KNOWN_FAILURES_PATH.read_text(encoding="utf-8"))
    prefixes = tuple(skipped.get("excluded_prefixes", {}))
    covered = {name for name in limited_names if not name.startswith(prefixes)}
    return set(read_default_library_list(default)) | (covered - set(skipped["cases"]))


def run_remaining(default: Path, limited: Path) -> None:
    other = covered_elsewhere(default, limited)
    names, ignored = (compiled_names(str(BINARY), DEFAULT_FILTER_TIMEOUT_SECONDS, ignored=value)
                      for value in (False, True))
    runnable = set(names) - set(ignored)
    known = json.loads(KNOWN.read_text(encoding="utf-8"))
    selected, stale = selection(runnable, other, workflow_filters(WORKFLOW, os.environ["RUNNER_OS"]), known)
    print(f"Eternal-only: {len(selected)} selected, {len(known) - len(stale)} known failures", flush=True)
    run_selected(selected, known, stale)
    Path("other.json").write_text(json.dumps(sorted(other & runnable)))


def check(listed: dict, other: set[str], named: set[str], extra: list[str], known: dict, system: str) -> None:
    runnable = set(listed["listed"]) - set(listed["ignored"])
    filters = workflow_filters(WORKFLOW, system)
    selected, stale = selection(runnable, other, filters, known)
    errors = selection_errors(selected, stale)
    expected = set(selected)
    expected_named = {name for name in runnable if any(f in name for f in filters)}
    counts = Counter(extra)
    actual = set(counts)
    # Original named filters intentionally overlap. The extra cases must
    # run exactly once and never duplicate a named check.
    problems = {
        "ran nowhere": runnable - other - named - actual - known.keys(),
        "missing named": expected_named - named,
        "unexpected named": named - expected_named,
        "missing extra": expected - actual,
        "unexpected extra": actual - expected,
        "duplicate": (actual & named) | {name for name, count in counts.items() if count > 1},
    }
    errors.extend(f"{label} ({len(names)}): {sorted(names)[:20]}"
                  for label, names in problems.items() if names)
    if errors:
        raise ValueError("\n".join(errors))
    print(f"Eternal library: {len(runnable)} runnable, {len(named)} named, {len(extra)} additional, "
          f"{len(known)} known failures, {len(listed['ignored'])} ignored")


def latest(root: Path, group: str) -> Path:
    # Artifact directories keep earlier attempts on partial reruns.
    newest = max(root.glob(f"*-{group}-[0-9]*"), key=lambda path: int(path.name.rsplit("-", 1)[1]), default=None)
    if newest is None:
        raise ValueError(f"The {group} record is missing or expired. Re-run all jobs.")
    return newest


def inventory(root: Path, system: str) -> None:
    try:
        listed = json.loads((latest(root, "build") / "listed.json").read_text())
        rest = latest(root, "eternal-rest")
        named = [name for group in ("eternal", "eternal-cube")
                 for name in (latest(root, group) / "executed.txt").read_text(encoding="utf-8").splitlines()]
        other = json.loads((rest / "other.json").read_text())
        extra = (rest / "extra.txt").read_text(encoding="utf-8").splitlines()
        if system == "Linux":
            # The full infoset filter intentionally overlaps some catalog checks.
            named.extend((rest / "executed.txt").read_text(encoding="utf-8").splitlines())
    except FileNotFoundError as error:
        raise ValueError(f"Missing Eternal library record {error.filename}. Re-run all jobs.") from error
    check(listed, set(other), set(named), extra, json.loads(KNOWN.read_text(encoding="utf-8")), system)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--package", type=Path)
    mode.add_argument("--remaining", nargs=2, type=Path, metavar=("DEFAULT", "LIMITED"))
    mode.add_argument("--inventory", choices=("Linux", "Windows"))
    args = parser.parse_args()
    try:
        if args.package:
            package(args.package)
        elif args.remaining:
            run_remaining(*args.remaining)
        else:
            inventory(Path("records"), args.inventory)
    except ValueError as error:
        sys.exit(str(error))
