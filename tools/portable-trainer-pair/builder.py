"""Provision once, then build a single hard-coded arm in a fresh container."""

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from urllib.request import urlopen

if __name__ == "__main__":
    sys.path.insert(0, "/pair")
import contract as c

WORK = Path("/work")
RUST = Path("/opt/rust")
PACKAGES = Path("/opt/packages.tsv")
EXIT = {name: code for code, name in c.BUILD_EXITS.items()}
DETAILS = {
    "wrong report path or attributes": "source_attributes", "wrong raw report bytes or blob": "source_attributes",
    "local attributes or filter override": "source_attributes", "unexpected effective report attributes": "source_attributes",
    "wrong fixture EOL": "source_eol", "non-LF checkout": "source_eol", "non-LF build input": "source_eol",
    "dirty source or EOL override": "source_dirty", "worktree differs from committed bytes": "source_dirty",
    "missing, duplicate or unknown ELF dependency": "elf_provider", "unexpected version provider": "elf_provider",
    "wrong runtime SONAME": "elf_provider", "runtime provider changed": "elf_provider",
    "incomplete version requirements": "elf_versions", "unavailable library version": "elf_versions",
    "unknown symbol version": "elf_versions", "glibc requirement above 2.36": "elf_versions",
    "Cargo config override": "cargo_config",
}
BASE_ENV = {
    "PATH": "/opt/rust/bin:/usr/local/bin:/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TZ": "UTC",
    "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_ATTR_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0",
    "GIT_NO_REPLACE_OBJECTS": "1", "GIT_ALLOW_PROTOCOL": "https", "GIT_OPTIONAL_LOCKS": "0",
}


def command(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, env=BASE_ENV, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def text(*args, cwd=None):
    return command(*args, cwd=cwd).decode().strip()


def provision():
    c.require(os.geteuid() == 0 and not RUST.exists(), "need fresh base image")
    env = dict(BASE_ENV, DEBIAN_FRONTEND="noninteractive")
    for args in (["update"], ["install", "--yes", "--no-install-recommends", "gcc", "binutils",
                              "libc6-dev", "git", "xz-utils", "ca-certificates", "zstd"]):
        subprocess.run(["apt-get", *args], env=env, check=True, stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    command("apt-get", "clean")
    PACKAGES.write_bytes(command("dpkg-query", "-W"))
    for name, (size, sha) in c.COMPONENTS.items():
        stem = f"{name}-1.94.1-{c.TRIPLE}"
        url = f"https://static.rust-lang.org/dist/2026-03-26/{stem}.tar.xz"
        with tempfile.TemporaryDirectory() as stage:
            archive = Path(stage) / (stem + ".tar.xz")
            with urlopen(url, timeout=45) as response, archive.open("xb") as output:
                while chunk := response.read(1024**2):
                    c.require(output.tell() + len(chunk) <= size, "oversized toolchain component")
                    output.write(chunk)
            c.require(c.pin(archive) == {"bytes": size, "sha256": sha}, "component pin mismatch")
            command("tar", "-xJf", archive, "-C", stage)
            command(Path(stage) / stem / "install.sh", f"--prefix={RUST}", "--disable-ldconfig",
                    cwd=Path(stage) / stem)
    c.write_json(Path("/opt/tools.json"), observe_tools())


def provider_path(key):
    return (Path("/lib/x86_64-linux-gnu") / key).resolve(strict=True)


def observe_tools():
    release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    c.require(text("gcc", "-dumpmachine") == "x86_64-linux-gnu", "wrong GCC target")
    march, = re.findall(r"^\s*-march=\s+(\S+)", text("gcc", "-Q", "--help=target"), re.MULTILINE)
    c.require(PACKAGES.read_bytes() == command("dpkg-query", "-W"), "package inventory changed")
    paths = {"rustc": RUST / "bin/rustc", "cargo": RUST / "bin/cargo", "gcc": Path("/usr/bin/gcc"),
             "ld": Path("/usr/bin/ld"), "packages": PACKAGES,
             **{key: provider_path(key) for key in c.PROVIDERS.values()}}
    tools = {
        "os": release["VERSION_CODENAME"], "architecture": platform.machine(), "components": c.COMPONENTS,
        "rustc": text("rustc", "-vV"), "cargo": text("cargo", "--version"),
        "cfg": sorted(text("rustc", "--print", "cfg").splitlines()),
        "glibc": text("getconf", "GNU_LIBC_VERSION"), "gcc": text("gcc", "-dumpfullversion"),
        "gcc_march": march, "linker_driver": "/usr/bin/gcc", "ld": text("ld", "--version").splitlines()[0],
        "files": {name: c.pin(path.resolve(strict=True)) for name, path in paths.items()},
    }
    c.check_toolchain(tools)
    return tools


def inspect_eol(raw, row):
    # Deck fixtures have explicit CRLF attributes. Captured -text receipts
    # are opaque. Neither exception permits rewriting compiled inputs.
    index, work, attr = row.split(maxsplit=2)
    if attr == b"attr/text eol=crlf":
        c.require(index in (b"i/lf", b"i/none") and work in (b"w/crlf", b"w/none"), "wrong fixture EOL")
        return raw.replace(b"\r\n", b"\n")
    if attr != b"attr/-text":
        c.require(index == work.replace(b"w/", b"i/", 1)
                  and work in (b"w/lf", b"w/none", b"w/-text"), "non-LF checkout")
    return raw


def check_report(path, oid, raw, style):
    c.require(path in c.REPORTS and style.split(maxsplit=2) == [b"i/crlf", b"w/crlf", b"attr/-text"],
              "wrong report path or attributes")
    observed = {"blob": c.git_blob(raw), "bytes": len(raw), "sha256": c.digest(raw)}
    c.require(oid == observed["blob"] and observed == c.REPORTS[path], "wrong raw report bytes or blob")
    return observed


def verify_attributes(repo, reports):
    keys = command("git", "config", "--name-only", "--list", "-z", cwd=repo).lower().split(b"\0")
    c.require(not os.path.lexists(repo / ".git/info/attributes")
              and not os.path.lexists(WORK / "home/.config/git/attributes")
              and not any(k == b"core.attributesfile" or k.startswith(b"filter.") for k in keys),
              "local attributes or filter override")
    actual = command("git", "check-attr", "-z", *c.REPORT_ATTRS, "--", *c.REPORTS, cwd=repo)
    expected = b"".join(
        f"{name}\0{key}\0{value}\0".encode("ascii")
        for name in c.REPORTS
        for key, value in c.REPORT_ATTRS.items()
    )
    c.require(actual == expected, "unexpected effective report attributes")
    return c.attribute_evidence(reports)


def projection(repo):
    # Reconstruct committed blobs from actual bytes. Match build.rs framing.
    listing = command("git", "ls-tree", "-r", "-z", "--full-tree", "HEAD", cwd=repo)
    eol = command("git", "ls-files", "--eol", "-z", cwd=repo)
    rows = listing.removesuffix(b"\0").split(b"\0")
    styles = {path: style.rstrip() for style, path in
              (row.split(b"\t", 1) for row in eol.removesuffix(b"\0").split(b"\0"))}
    c.require(len(rows) == len(styles) > 0, "checkout inventory mismatch")
    committed = hashlib.sha256(c.TREE_CONTRACT.encode() + b"\0" + len(rows).to_bytes(8, "big"))
    materialized = hashlib.sha256()
    files, blobs, reports = {}, {}, {}
    for row in rows:
        header, name = row.split(b"\t", 1)
        mode, kind, oid = header.split()
        path = repo / os.fsdecode(name)
        c.require(kind == b"blob" and mode in (b"100644", b"100755") and not path.is_symlink()
                  and path.is_file() and (mode == b"100755") == bool(path.stat().st_mode & 0o111),
                  "unexpected source mode")
        raw = path.read_bytes()
        style = styles.pop(name)
        if name.decode() in c.REPORTS:
            reports[name.decode()] = check_report(name.decode(), oid.decode(), raw, style)
        blob = inspect_eol(raw, style)
        c.require(c.git_blob(blob) == oid.decode(), "worktree differs from committed bytes")
        if path.suffix in {".rs", ".toml", ".lock"} or name.decode() in c.INPUTS:
            c.require(raw == blob and b"\r" not in raw, "non-LF build input")
        if name.decode() in c.INPUTS:
            files[name.decode()] = c.pin(path)
            blobs[name.decode()] = oid.decode()
        for hasher, data in ((committed, blob), (materialized, raw)):
            for field in (name, mode, kind, data):
                hasher.update(len(field).to_bytes(8, "big"))
                hasher.update(field)
    c.require(not styles and blobs == c.INPUTS, "wrong tracked inputs")
    return {"files": files, "blobs": blobs, "eol_sha256": c.digest(eol),
            "attributes": verify_attributes(repo, reports),
            "tracked_tree_sha256": committed.hexdigest(), "checkout_sha256": materialized.hexdigest()}


def source_evidence(repo, arm):
    def git(*args):
        return text("git", *args, cwd=repo)

    # cat-file includes parents even in a depth-one detached checkout.
    header = git("cat-file", "commit", "HEAD").split("\n\n", 1)[0].splitlines()
    identity = {"commit": git("rev-parse", "--verify", "HEAD^{commit}"),
                "tree": git("rev-parse", "--verify", "HEAD^{tree}"),
                "first_parent": next(row[7:] for row in header if row.startswith("parent ")),
                "epoch": int(git("show", "-s", "--format=%ct", "HEAD"))}
    c.require(identity == c.ARMS[arm] and git("remote", "get-url", "origin") == c.ORIGIN,
              "wrong revision, tree, parent or origin")
    c.require(git("config", "--get", "core.autocrlf") == "false" and git("config", "--get", "core.eol") == "lf"
              and not git("status", "--porcelain=v1", "--untracked-files=all", "--ignored=matching"),
              "dirty source or EOL override")
    c.require(tomllib.loads((repo / "rust-toolchain.toml").read_text())["toolchain"]["channel"] == "1.94.1"
              and tomllib.loads((repo / "Cargo.toml").read_text())["profile"]["release"] == c.PROFILE,
              "release contract changed")
    return dict(projection(repo), identity=identity, origin=c.ORIGIN, clean=True, eol="lf-with-tracked-attributes")


def checkout(repo, arm):
    command("git", "init", "--template=", "-q", repo)
    command("git", "config", "core.autocrlf", "false", cwd=repo)
    command("git", "config", "core.eol", "lf", cwd=repo)
    command("git", "remote", "add", "origin", c.ORIGIN, cwd=repo)
    commit = c.ARMS[arm]["commit"]
    command("git", "fetch", "--depth=1", "--no-tags", "--no-recurse-submodules", "origin", commit, cwd=repo)
    for name, expected in c.REPORTS.items():
        data = command("git", "cat-file", "blob", f"{commit}:{name}", cwd=repo)
        c.require(c.git_blob(data) == expected["blob"] and len(data) == expected["bytes"]
                  and c.digest(data) == expected["sha256"], "unexpected report in source tree")
    command("git", "checkout", "--quiet", "--detach", commit, cwd=repo)


def compiler_evidence(messages, repo, target, arm, tree_hash):
    artifacts = [m for m in messages if m["reason"] == "compiler-artifact"]
    c.require(all(m["fresh"] is False for m in artifacts), "reused compiler artifact")
    executable, = [m for m in artifacts if m["executable"] is not None]
    profile = executable["profile"]
    c.require(executable["target"]["name"] == c.BIN and executable["target"]["kind"] == ["bin"]
              and executable["target"]["src_path"] == str(repo / "mtg-kernel/src/bin" / (c.BIN + ".rs"))
              and executable["executable"] == str(target / "release" / c.BIN) and executable["features"] == []
              and profile["opt_level"] == "3" and profile["test"] is False and profile["debug_assertions"] is False
              and messages[-1]["reason"] == "build-finished" and messages[-1]["success"] is True
              and sum(m["reason"] == "build-finished" for m in messages) == 1,
              "wrong Cargo release artifact")
    script, = [m for m in messages if m["reason"] == "build-script-executed"
               and m["package_id"] == executable["package_id"]]
    c.require(isinstance(script["env"], list) and all(
        isinstance(pair, list) and len(pair) == 2 and all(isinstance(value, str) for value in pair)
        for pair in script["env"]), "invalid Cargo build script environment")
    env = dict(script["env"])
    expected = c.expected_env(arm, tree_hash)
    c.require(len(env) == len(script["env"]) and all(env.get(k) == v for k, v in expected.items()),
              "ambiguous build script identity or effective flags")
    return {key: env[key] for key in expected}


def elf_dump(path):
    result = subprocess.run(["readelf", "-W", "-h", "-l", "-d", "-V", "-n", path], env=BASE_ENV,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    c.require(not result.stderr, "ambiguous readelf result")
    return result.stdout


def inspect_elf(binary, report, tools):
    # Only inspect the sealed bytes. Never invoke the trainer or its loader.
    raw = elf_dump(binary)
    with report.open("xb") as stream:
        stream.write(raw)
    abi = c.elf_fields(raw.decode("ascii"))
    abi.update(readelf=c.pin(report), providers={})
    for name in abi["needed"]:
        key = c.PROVIDERS[name]
        path = provider_path(key)
        before = c.pin(path)
        table = elf_dump(path).decode("ascii")
        c.require(before == c.pin(path) == tools["files"][key], "runtime provider changed")
        abi["providers"][name] = {"file": before, "readelf": table}
    c.check_abi(abi, tools)
    return abi


def checked(reason, action, *args, **options):
    try:
        return action(*args, **options)
    except Exception as exc:
        # No exception strings, subprocess output or command lines cross this boundary.
        if isinstance(exc, ValueError) and len(exc.args) == 1 and isinstance(exc.args[0], str):
            reason = DETAILS.get(exc.args[0], reason)
        raise SystemExit(EXIT[reason]) from None


def cargo_messages(result):
    if result.returncode < 0:
        raise SystemExit(EXIT["cargo_signal"])
    try:
        messages = [json.loads(row, object_pairs_hook=c.unique_fields) for row in result.stdout.splitlines()]
    except ValueError:
        raise SystemExit(EXIT["cargo_failed" if result.returncode else "cargo_evidence"]) from None
    if any(isinstance(m, dict) and m.get("reason") == "compiler-message" and isinstance(m.get("message"), dict)
           and m["message"].get("level") == "error" for m in messages):
        raise SystemExit(EXIT["compiler_error"])
    if result.returncode:
        raise SystemExit(EXIT["cargo_failed"])
    return messages


def verify_tools():
    tools = json.loads(Path("/opt/tools.json").read_bytes(), object_pairs_hook=c.unique_fields)
    c.require(observe_tools() == tools, "prepared toolchain changed")
    return tools


def after_build(repo, arm, before, tools):
    c.require(before == source_evidence(repo, arm) and observe_tools() == tools, "inputs changed during build")


def copy_artifact(artifact, trainer):
    c.require(artifact.is_file() and not artifact.is_symlink() and os.access(artifact, os.X_OK),
              "missing release executable")
    with artifact.open("rb") as src, trainer.open("xb") as dest:
        shutil.copyfileobj(src, dest)
    trainer.chmod(0o644)
    # Cargo can hardlink its target to deps. Seal a separate non-executable copy.
    with artifact.open("rb") as src:
        c.require(c.pin(trainer)["sha256"] == hashlib.file_digest(src, "sha256").hexdigest(), "copy changed")


def build(arm, run):
    c.check_run(run)
    c.require(all(c.pin(Path("/pair") / name) == run["helpers"][name] for name in c.CONTROL),
              "controller inputs changed")
    c.require(os.geteuid() == 65534 and not any(WORK.iterdir()), "workspace must be pristine")
    repo, target, out = WORK / "src", WORK / "target", WORK / "out"
    for folder in (WORK / "home", WORK / "tmp", WORK / "cargo", target, out):
        folder.mkdir()
    BASE_ENV.update(HOME=str(WORK / "home"), TMPDIR=str(WORK / "tmp"))
    tools = checked("toolchain", verify_tools)
    checked("checkout", checkout, repo, arm)
    before = checked("source_before", source_evidence, repo, arm)
    # Do not inherit any host variables, Cargo profiles, flags, wrappers or cache.
    for path in [WORK / "cargo", *(p / ".cargo" for p in (repo, *repo.parents))]:
        for name in ("config.toml", "config"):
            c.require(not os.path.lexists(path / name), "Cargo config override")
    env = dict(BASE_ENV, CARGO_HOME=str(WORK / "cargo"), CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="/usr/bin/gcc",
               SOURCE_DATE_EPOCH=str(before["identity"]["epoch"]))
    c.require(not any(target.iterdir()) and not any(out.iterdir()), "stale artifacts")
    result = checked("cargo_spawn", subprocess.run, c.COMMAND, cwd=repo, env=env, check=False,
                     stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    messages = checked("cargo_evidence", cargo_messages, result)
    evidence = checked("cargo_evidence", compiler_evidence, messages, repo, target, arm, before["tracked_tree_sha256"])
    checked("source_after", after_build, repo, arm, before, tools)
    artifact, trainer = target / "release" / c.BIN, out / c.BIN
    checked("artifact", copy_artifact, artifact, trainer)
    record = {"schema": c.ARM_SCHEMA, "arm": arm, "run": run, "source": before,
              "tools": tools, "command": c.COMMAND, "release": c.PROFILE, "fresh": False,
              "features": [], "build_env": evidence, "trainer": c.pin(trainer),
              "abi": checked("elf_evidence", inspect_elf, trainer, out / "readelf.txt", tools)}
    checked("manifest", c.check_arm, arm, record, run, tools)
    checked("manifest", c.write_json, out / c.MANIFEST, record)


def main():
    os.umask(0o022)
    c.require(Path(__file__).resolve() == Path("/pair/builder.py") and sys.flags.isolated
              and sys.dont_write_bytecode and Path("/.dockerenv").is_file(), "container entry only")
    c.require(platform.machine() == "x86_64" and platform.system() == "Linux"
              and "VERSION_CODENAME=bookworm" in Path("/etc/os-release").read_text().splitlines(),
              "wrong Linux image")
    if sys.argv[1:] == ["prepare"]:
        checked("provision", provision)
    else:
        arm, identity = sys.argv[1:]
        c.require(arm in c.ARMS, "unknown build arm")
        build(arm, json.loads(identity))


if __name__ == "__main__":
    checked("builder_setup", main)
