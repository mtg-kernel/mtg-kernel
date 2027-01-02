"""Opt-in private Cargo target reuse for repeat checks of an unchanged checkout.

Cargo still runs every time. Nothing here authorizes a release, provides test
evidence from an earlier invocation, or shares a target between worktrees.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import uuid
from pathlib import Path

from dev_queue_resources import decode, present


def is_cargo(command: list[str]) -> bool:
    return bool(command) and Path(command[0]).name.lower() in ("cargo", "cargo.exe")


def validate(command: list[str], jobs: int, cached: bool) -> None:
    if not is_cargo(command):
        if cached:
            raise ValueError("--cargo-cache requires a direct Cargo command")
        return
    args = command[1:command.index("--") if "--" in command else None]
    if not jobs or not args or args[0] not in ("build", "check", "test", "clippy"):
        raise ValueError("specify --build-jobs for a direct cargo build, check, test or clippy")
    for arg in args:
        # -F and -p consume the rest of a short option cluster as their
        # value. A j before the value still overrides the worker limit.
        short = re.split("[Fp]", arg, maxsplit=1)[0]
        if arg.split("=", 1)[0] in ("--jobs", "--config") or re.match(r"-[a-zA-Z]*j", short):
            raise ValueError("use --build-jobs instead of overriding Cargo jobs")
    if not {"--locked", "--frozen"}.intersection(args):
        raise ValueError("Cargo commands must use --locked or --frozen")
    if any(arg.split("=", 1)[0] in ("--target-dir", "--manifest-path", "--artifact-dir", "--out-dir")
           or arg.startswith("-Z") for arg in args):
        raise ValueError("use the checkout root and the queue's private target directory")
    if any(k in os.environ for k in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_BUILD_DIR")):
        raise ValueError("unset external Cargo target and build directories before cache use")


def _output(*args: str) -> bytes:
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL).stdout


def _regular(path: Path):
    mode = path.lstat()
    if (not stat.S_ISREG(mode.st_mode) or
            getattr(mode, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError("unsupported file in Cargo inputs or output")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").digest()


def inputs(command: list[str]) -> str:
    root = Path.cwd().resolve()
    if (not (root / "Cargo.toml").is_file() or not (root / "Cargo.lock").is_file()
            or _output("git", "rev-parse", "--show-prefix").strip()):
        raise ValueError("use --cargo-cache from the Git workspace root with Cargo.lock")
    if _output("git", "status", "--porcelain", "-z", "--untracked-files=all", "--ignored=matching",
               "--ignore-submodules=none"):
        raise ValueError("reuse requires a clean checkout without ignored inputs")
    binary = shutil.which(command[0])
    if not binary:
        raise ValueError("Cargo not found")
    # Do not let a restored mtime, a line-ending change or a different checkout
    # make a previous build look current. Hash the actual tracked files.
    digest = hashlib.sha256()
    digest.update(_output("git", "rev-parse", "--verify", "HEAD"))
    for name in _output("git", "ls-files", "-z").split(b"\0"):
        if name:
            digest.update(name + b"\0" + _regular(root / os.fsdecode(name)))
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    for directory in [cargo_home, *[p / ".cargo" for p in (root, *root.parents)]]:
        for name in ("config", "config.toml"):
            config = directory / name
            if present(config):
                digest.update(os.fsencode(config) + b"\0" + _regular(config))
    for tool in (binary, "rustc"):
        digest.update(_output(tool, "-vV"))
    # Include build options, compiler environment and checkout path. Test
    # harness arguments after -- do not affect the program Cargo builds.
    args = command[:command.index("--")] if command[1] == "test" and "--" in command else command
    env = {k: v for k, v in os.environ.items() if k.startswith(("RUST", "CARGO_", "CMAKE_", "CC_", "CXX_"))
           or k in ("PATH", "LIB", "INCLUDE", "CC", "CXX", "AR", "CFLAGS", "CXXFLAGS", "LDFLAGS")}
    digest.update(json.dumps([str(root), binary, args, env], sort_keys=True).encode())
    return digest.hexdigest()


def outputs(target: Path) -> str:
    """Detect external edits, including a changed binary under an old fingerprint."""
    digest = hashlib.sha256()

    def visit(folder):
        info = folder.lstat()
        if (not stat.S_ISDIR(info.st_mode) or
                getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
            raise ValueError("unexpected link in Cargo output")
        for path in sorted(folder.iterdir()):
            if stat.S_ISDIR(path.lstat().st_mode):
                visit(path)
            else:
                digest.update(os.fsencode(path.relative_to(target)) + b"\0" + _regular(path))

    visit(target)
    return digest.hexdigest()


def run(root: Path, command: list[str], start, report, *, reuse: bool, request: str) -> int:
    """Consume a previous success once. A failed or interrupted run leaves no reusable marker."""
    key = inputs(command) if reuse else None
    marker = root / f"{key}.json" if reuse else None
    pending = root / f"{request}.pending"
    if reuse and present(pending):
        raise ValueError("unexpected existing Cargo receipt")
    reused = marker is not None and present(marker)
    if reused:
        previous = decode(marker.read_bytes())
        generation = previous["generation"]
        if not isinstance(generation, str) or not re.fullmatch("[0-9a-f]{32}", generation):
            raise ValueError("invalid Cargo target generation")
        target = root / generation
        if previous.get("key") != key or outputs(target) != previous.get("outputs"):
            raise ValueError("Cargo target was changed, preserve it for inspection")
    else:
        target = root / uuid.uuid4().hex

    # Leave the prior receipt and disk intact until final admission succeeds.
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target))
    process = start(env=env, prepare=marker.unlink if reused else target.mkdir)
    report(cargo_target=target.name, verified_reuse=reused)
    result = process.wait()
    if result == 0 and marker is not None:
        if inputs(command) != key:
            raise ValueError("Cargo inputs changed during execution")
        record = {"key": key, "generation": target.name, "outputs": outputs(target)}
        # A successful Cargo process may still have live helpers. Only the
        # supervisor can publish this receipt once the whole tree is gone.
        # Even a failed close may leave valid-looking bytes. Only expose a
        # pending receipt after a complete, successfully closed write.
        staging = root / f"{request}.writing"
        try:
            with staging.open("x", encoding="utf-8") as stream:
                json.dump(record, stream)
            os.link(staging, pending)
            staging.unlink()
        except FileExistsError as exc:
            raise ValueError("unexpected existing Cargo receipt") from exc
        except OSError as exc:
            report(cache_error=request, reason=str(exc))
    return result


def publish(root: Path, request: str) -> None:
    pending = root / f"{request}.pending"
    if not present(pending):
        # The dispatch already reported a failed optional write.
        return
    key = decode(pending.read_bytes())["key"]
    if not isinstance(key, str) or not re.fullmatch("[0-9a-f]{64}", key):
        raise ValueError("invalid Cargo receipt")
    # Publish a complete file without replacing an unexpected prior marker.
    os.link(pending, root / f"{key}.json")
    pending.unlink()
