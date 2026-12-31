"""Start one run of the Cube survey program and record how it ended.

Usage:
  python -I -B tools/cube_v1/survey_launch.py BINARY PERMIT SHA256

BINARY is the library test binary of mtg-kernel, built with `eternal-fixtures`. SHA256 is the
digest that was recorded for the permit. Everything else is in the permit: this tool chooses no
permit, no game number and no worker count.

`SURVEY_FORMATS.md` fixes the two files that it writes beside the run folder: `<out_dir>.log`, all
that the program printed, and `<out_dir>.exit.json`. If one of them or the folder is there already,
nothing is started.

The program does not get the caller's `MTG_` variables. Some of them change how the kernel scores,
and no file of the run would show that one was set.

Exit codes: 0 if the program passed and finished its folder, 1 if it did not, 2 if nothing was
started.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
from typing import BinaryIO

ENTRY = "expanded_deck_training_v1::tests::field_coverage_probe_v1::cube_census_v1::survey_v2::run::cube_survey_v2_run"
# What the test binary gets, so that it starts the entry and nothing else.
ARGUMENTS = (ENTRY, "--exact", "--ignored", "--nocapture")


class Refused(Exception):
    """Nothing was started, and nothing was written."""


def canonical(value: object) -> bytes:
    text = json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    return text.encode("utf-8")


def file_sha256(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def read_regular(path: Path) -> bytes:
    """As in the other tools here, a link, a folder or a pipe is never opened as an input."""
    if not stat.S_ISREG(os.lstat(path).st_mode):
        raise ValueError(f"{path} is not a regular file")
    return path.read_bytes()


def check(binary: Path, permit_path: Path, sha256: str) -> Path:
    """The run folder of a recorded permit. The program itself checks the rest of the permit."""
    data = read_regular(permit_path)
    actual = hashlib.sha256(data).hexdigest()
    if actual != sha256:
        raise ValueError(f"the permit's digest is {actual}, not {sha256}")
    permit = json.loads(data)
    if not isinstance(permit, dict) or canonical(permit) != data:
        raise ValueError("the permit is not one object in canonical form")
    pinned = permit.get("executable_sha256")
    if pinned is not None and pinned != file_sha256(binary):
        raise ValueError(f"the permit is for another program, with the digest {pinned}")
    # The path rules of section 1.
    out_dir = permit.get("out_dir")
    if (
        not isinstance(out_dir, str)
        or "\\" in out_dir
        or ":" in out_dir
        or any(part in ("", ".", "..") for part in out_dir.split("/"))
    ):
        raise ValueError(f"out_dir is no path inside the permit's folder: {out_dir!r}")
    return permit_path.parent / out_dir


def open_run(binary: Path, permit_path: Path, sha256: str) -> tuple[Path, BinaryIO, dict[str, str]]:
    """The run folder, the new log and the environment of a run that may start."""
    permit_path = permit_path.absolute()
    try:
        folder = check(binary, permit_path, sha256)
        log_path, exit_path = Path(f"{folder}.log"), Path(f"{folder}.exit.json")
        for path in (folder, log_path, exit_path):
            if os.path.lexists(path):
                raise ValueError(f"{path} is there already")
        log = log_path.open("xb")
    except (OSError, ValueError) as error:
        raise Refused(str(error)) from error

    environment = {name: value for name, value in os.environ.items() if not name.startswith("MTG_")}
    environment["CUBE_SURVEY_V2_PERMIT"] = str(permit_path)
    environment["CUBE_SURVEY_V2_PERMIT_SHA256"] = sha256
    return folder, log, environment


def write_exit(folder: Path, sha256: str, code: int) -> int:
    """Record how the program ended. The log is complete. Returns the recorded exit code."""
    if code < 0:
        # Killed by the signal -code. This is the code that a shell gives.
        code = 128 - code
    record = {
        "schema": "cube_survey_exit/v1",
        "permit_sha256": sha256,
        "exit_code": code,
        "log_sha256": file_sha256(Path(f"{folder}.log")),
    }
    with Path(f"{folder}.exit.json").open("xb") as file:
        file.write(canonical(record))
    return code


def launch(program: list[str], permit_path: Path, sha256: str) -> tuple[int, Path]:
    """Run `program` on one permit. Returns its exit code and the run folder."""
    folder, log, environment = open_run(Path(program[0]), permit_path, sha256)
    with log:
        try:
            code = subprocess.run(
                [*program, *ARGUMENTS],
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=subprocess.STDOUT,
                env=environment,
                check=False,
            ).returncode
        except OSError as error:
            log.close()
            Path(log.name).unlink()
            raise Refused(f"the program did not start: {error}") from error
    return write_exit(folder, sha256, code), folder


def is_finished(folder: Path) -> bool:
    """Whether the program wrote its last file to the end. The reader checks what is in it."""
    try:
        # A full disk or a kill can cut the file, and no part of an object is JSON.
        finished = json.loads(read_regular(folder / "finished.json"))
    except (OSError, ValueError, RecursionError):
        # The last one comes from too many nested brackets.
        return False
    return isinstance(finished, dict) and finished.get("schema") == "cube_survey_finished/v1"


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Start one run of the Cube survey program.")
    parser.add_argument("binary", type=Path)
    parser.add_argument("permit", type=Path)
    parser.add_argument("sha256")
    options = parser.parse_args(arguments)
    try:
        code, folder = launch([str(options.binary.absolute())], options.permit, options.sha256)
    except Refused as error:
        print(f"refused: {error}", file=sys.stderr)
        return 2
    # A binary without this test runs nothing and passes. So the folder counts too.
    finished = is_finished(folder)
    print(f"{folder}: exit code {code}, {'finished' if finished else 'not finished'}")
    return 0 if code == 0 and finished else 1


if __name__ == "__main__":
    sys.exit(main())
