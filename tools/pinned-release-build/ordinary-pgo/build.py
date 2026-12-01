#!/usr/bin/env python3
"""Build an ordinary Linux trainer from a pinned LLVM profile."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tomllib


RUST = "1.94.1"
RUST_COMMIT = "e408947bfd200af42db322daf0fadfe7e26d3bd1"
LLVM = "21.1.8"
TARGET = "x86_64-unknown-linux-gnu"
RUST_LLD_SHA256 = "c30db53247911b065bf8b279bbbcdf8f516702750233a6e6ef815c1826b7ee53"
BIN = "native_expanded_training_run_v1"


def need(condition, explanation):
    if not condition:
        raise ValueError(explanation)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def hex_pin(value, length=64):
    return isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value) is not None


def capture(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def verify_profile(manifest, guide):
    need(manifest["schema"] == "mtg-ordinary-pgo-profile/v1", "unsupported profile manifest")
    for key in ("source_commit", "source_tree"):
        need(hex_pin(manifest[key], 40), f"invalid {key}")
    need(manifest["llvm_version"] == LLVM, "profile LLVM version differs")
    need(hex_pin(manifest["profdata_sha256"]), "invalid profdata SHA-256")
    need(sha(guide) == manifest["profdata_sha256"], "profdata SHA-256 differs")
    cases = manifest["profile_workloads"]
    need(isinstance(cases, list) and cases, "profile workloads are required")
    configs = set()
    for case in cases:
        need(isinstance(case["id"], str) and case["id"], "profile workload needs an ID")
        for field in ("config_sha256", "exact_replay_receipt_sha256", "profraw_sha256"):
            need(hex_pin(case[field]), f"invalid profile workload {field}")
        need(case["config_sha256"] not in configs, "duplicate profile workload")
        configs.add(case["config_sha256"])


def verify_source(source, manifest):
    need(capture("git", "rev-parse", "HEAD", cwd=source) == manifest["source_commit"],
         "source commit differs")
    need(capture("git", "rev-parse", "HEAD^{tree}", cwd=source) == manifest["source_tree"],
         "source tree differs")
    need(not capture("git", "status", "--porcelain", "--untracked-files=all", cwd=source),
         "source checkout must be clean")
    with (source / "Cargo.toml").open("rb") as stream:
        release = tomllib.load(stream)["profile"]["release"]
    with (source / "rust-toolchain.toml").open("rb") as stream:
        toolchain = tomllib.load(stream)["toolchain"]
    need(release.get("lto") == "thin" and release.get("codegen-units") == 1
         and toolchain["channel"] == RUST, "source release profile or Rust pin differs")


def verify_tools():
    need(platform.system() == "Linux" and platform.machine() == "x86_64", "requires Linux x86-64")
    rustc = capture("rustc", f"+{RUST}", "-Vv")
    lines = rustc.splitlines()
    need(f"commit-hash: {RUST_COMMIT}" in lines and f"LLVM version: {LLVM}" in lines
         and f"host: {TARGET}" in lines, "Rust or LLVM pin differs")
    cargo = capture("cargo", f"+{RUST}", "--version")
    need(cargo.startswith(f"cargo {RUST} (29ea6fb6a "), "Cargo pin differs")
    gcc = capture("cc", "--version").splitlines()[0]
    need(capture("cc", "-dumpfullversion") == "11.4.0", "GCC driver version differs")
    sysroot = Path(capture("rustc", f"+{RUST}", "--print", "sysroot"))
    lld = sysroot / f"lib/rustlib/{TARGET}/bin/rust-lld"
    need(sha(lld) == RUST_LLD_SHA256, "bundled LLD SHA-256 differs")
    return {"rustc": rustc, "cargo": cargo, "compiler_driver": gcc, "rust_lld_sha256": RUST_LLD_SHA256}


def run(args):
    source = args.source.resolve(strict=True)
    guide = args.profdata.resolve(strict=True)
    target = args.target_dir.resolve()
    need(not target.is_relative_to(source), "target directory must be outside the source checkout")
    need(not any(character.isspace() for character in str(guide)), "profdata path must be whitespace-free")
    need(hex_pin(args.manifest_sha256), "invalid manifest SHA-256")
    raw = args.manifest.read_bytes()
    need(hashlib.sha256(raw).hexdigest() == args.manifest_sha256, "profile manifest SHA-256 differs")
    manifest = json.loads(raw)
    verify_profile(manifest, guide)
    verify_source(source, manifest)
    tools = verify_tools()
    if args.expected_elf_sha256 is not None:
        need(hex_pin(args.expected_elf_sha256), "invalid expected ELF SHA-256")
    if args.check:
        print(json.dumps({"profile_manifest_sha256": args.manifest_sha256, "toolchain": tools}))
        return

    target.mkdir()
    flags = f"-C target-cpu=x86-64-v3 -C profile-use={guide}"
    env = dict(os.environ, RUSTFLAGS=flags, CARGO_TARGET_DIR=str(target))
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    subprocess.run(
        ["cargo", f"+{RUST}", "build", "--release", "--locked", "--offline",
         "-p", "mtg-kernel", "--bin", BIN, "-j", "4"],
        cwd=source, env=env, check=True,
    )
    verify_source(source, manifest)
    verify_profile(manifest, guide)
    binary = target / "release" / BIN
    actual_sha256 = sha(binary)
    print(f"{actual_sha256}  {binary}", flush=True)
    linker = next((line.strip() for line in capture("readelf", "-p", ".comment", binary).splitlines()
                   if re.search(rf"Linker: LLD {re.escape(LLVM)}(?:\s|$)", line)), None)
    need(linker is not None, "ELF linker pin differs")
    need(args.expected_elf_sha256 is None or actual_sha256 == args.expected_elf_sha256,
         "reproduced ELF SHA-256 differs")
    receipt = {
        "schema": "mtg-ordinary-pgo-build/v1",
        "profile_manifest_sha256": args.manifest_sha256,
        "source_commit": manifest["source_commit"],
        "source_tree": manifest["source_tree"],
        "profdata_sha256": manifest["profdata_sha256"],
        "toolchain": tools,
        "elf_linker": linker,
        "source_dir": str(source),
        "target_dir": str(target),
        "rustflags": flags,
        "elf_sha256": actual_sha256,
        "expected_elf_sha256": args.expected_elf_sha256,
        "reproduced": args.expected_elf_sha256 is not None,
    }
    with (target / "pgo-build-receipt.json").open("x", encoding="utf-8") as stream:
        json.dump(receipt, stream, indent=2)
        stream.write("\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--target-dir", required=True, type=Path)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--profdata", required=True, type=Path)
    parser.add_argument("--expected-elf-sha256")
    parser.add_argument("--check", action="store_true", help="verify existing pins without building")
    args = parser.parse_args()
    try:
        run(args)
    except (KeyError, OSError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"PGO build refused: {error}\n")


if __name__ == "__main__":
    main()
