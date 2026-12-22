"""Package one Eternal test binary, run the remaining cases and check the parts."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shlex
import sys
import tarfile

from run_rust_integration_tests import MAX_COMMAND, TEST_LINE, command_length
from run_rust_lib_filters import (
    DEFAULT_FILTER_TIMEOUT_SECONDS, REPO_ROOT, compiled_names, listed_names,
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


def selection(runnable: set[str], other: set[str], filters: set[str], known: dict) -> list[str]:
    remaining = {name for name in runnable - other if not any(f in name for f in filters)}
    if not isinstance(known, dict) or not all(name and isinstance(reason, str) and reason.strip()
                                              for name, reason in known.items()):
        raise ValueError("Each known Eternal failure needs a name and reason")
    stale = sorted(set(known) - remaining)
    if stale:
        raise ValueError(f"Stale Eternal failures, remove these lines from {KNOWN.name}: {stale}")
    selected = sorted(remaining - known.keys())
    if not selected:
        raise ValueError("Empty Eternal-only selection")
    return selected


def check_known_failures(known: dict) -> None:
    # Keep exercising each failure. A crash, timeout, empty run or unexpected
    # failure cannot stand in for libtest reporting this one failed case.
    passed = []
    for name, reason in known.items():
        print(f"Checking known failure {name}: {reason}", flush=True)
        result = run_recorded_filter([str(BINARY), "--exact", name], DEFAULT_FILTER_TIMEOUT_SECONDS)
        lines = result.stdout.decode("utf-8", "replace").splitlines()
        outcomes = [match.groups() for line in lines if (match := TEST_LINE.match(line))]
        if result.returncode == 0 and outcomes == [(name, "ok")]:
            passed.append(name)
        elif result.returncode != 101 or outcomes != [(name, "FAILED")] or not any(
                line.startswith("test result: FAILED. 0 passed; 1 failed; 0 ignored;") for line in lines):
            raise ValueError(f"Expected one reported test failure for {name}, got exit {result.returncode}")
    if passed:
        raise ValueError(f"These tests pass now. Remove their lines from {KNOWN.name}: {passed}")


def run_remaining(default: Path, limited: Path) -> None:
    limited_names = listed_names(limited.read_text(encoding="utf-8"))
    if not limited_names:
        raise ValueError("Empty Limited library list")
    other = set(read_default_library_list(default)) | set(limited_names)
    names, ignored = (compiled_names(str(BINARY), DEFAULT_FILTER_TIMEOUT_SECONDS, ignored=value)
                      for value in (False, True))
    runnable = set(names) - set(ignored)
    known = json.loads(KNOWN.read_text(encoding="utf-8"))
    selected = selection(runnable, other, workflow_filters(WORKFLOW, os.environ["RUNNER_OS"]), known)
    print(f"Eternal-only: {len(selected)} selected, {len(known)} known failures", flush=True)
    # Keep each libtest command within the Windows limit, including quoting.
    prefix = [str(BINARY), "--exact"]
    command = prefix.copy()
    for name in selected:
        if command_length([*prefix, name]) > MAX_COMMAND:
            raise ValueError(f"Test name too long: {name}")
        if command_length([*command, name]) > MAX_COMMAND:
            run_recorded_filter(command, DEFAULT_FILTER_TIMEOUT_SECONDS).check_returncode()
            command = prefix.copy()
        command.append(name)
    run_recorded_filter(command, DEFAULT_FILTER_TIMEOUT_SECONDS).check_returncode()
    check_known_failures(known)
    Path("other.json").write_text(json.dumps(sorted(other & runnable)))


def check(listed: dict, other: set[str], named: set[str], extra: list[str], known: dict, system: str) -> None:
    runnable = set(listed["listed"]) - set(listed["ignored"])
    filters = workflow_filters(WORKFLOW, system)
    expected = selection(runnable, other, filters, known)
    missing = runnable - other - named - set(extra) - known.keys()
    if missing:
        raise ValueError(f"{len(missing)} Eternal tests ran nowhere: {sorted(missing)[:20]}")
    expected_named = {name for name in runnable if any(f in name for f in filters)}
    if sorted(extra) != expected or named != expected_named:
        raise ValueError("Duplicate, unexpected or missing Eternal tests in the parts")
    print(f"Eternal library: {len(runnable)} runnable, {len(named)} named, {len(extra)} additional, "
          f"{len(known)} known failures, {len(listed['ignored'])} ignored")


def latest(root: Path, group: str) -> Path:
    # Artifact directories keep earlier attempts on partial reruns.
    return max(root.glob(f"*-{group}-[0-9]*"), key=lambda path: int(path.name.rsplit("-", 1)[1]))


def inventory(root: Path, system: str) -> None:
    listed = json.loads((latest(root, "build") / "listed.json").read_text())
    rest = latest(root, "eternal-rest")
    groups = ["eternal", "eternal-infoset"] if system == "Linux" else ["eternal"]
    named = {name for group in groups
             for name in (latest(root, group) / "executed.txt").read_text(encoding="utf-8").splitlines()}
    check(listed, set(json.loads((rest / "other.json").read_text())), named,
          (rest / "executed.txt").read_text(encoding="utf-8").splitlines(),
          json.loads(KNOWN.read_text(encoding="utf-8")), system)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--package", type=Path)
    mode.add_argument("--remaining", nargs=2, type=Path, metavar=("DEFAULT", "LIMITED"))
    mode.add_argument("--inventory", choices=("Linux", "Windows"))
    args = parser.parse_args()
    if args.package:
        package(args.package)
    elif args.remaining:
        run_remaining(*args.remaining)
    else:
        inventory(Path("records"), args.inventory)
