"""Time Rust extraction and the first 14 diagnostics and metrics in the hosted logs.

These timings exclude alert queries. Equal input counts cannot establish alert parity.
"""

import argparse
import hashlib
import heapq
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import zipfile


VERSION = "2.27.7"
PACK = "0.1.48"
ARCHIVE = "codeql-bundle-rust-linux64.tar.zst"
DIGEST = "dd26c2b3ac35582b6001b67a55165fc335f9678ca01634bf050688d3f4ed5ed9"
VARIANTS = ("base", "defaults", "no-test-cfg", "paths", "combined")
# Keep build scripts and data. Some of the latter is included in Rust modules.
# This slice deliberately measures less than all shipped and optional code.
IGNORE = [
    "mtg-kernel/tests",     # Cargo integration tests
    "mtg-kernel/benches",   # Cargo benchmarks
    "mtg-kernel/examples",  # Standalone examples, measurements and utilities
    "qualification",        # Includes a patched dependency for optional GPU builds
    "web/engine",           # Separate WebAssembly library and its shims
]
QUERIES = {
    "diagnostics": (
        "ExtractionWarnings", "ExtractionErrors", "UnextractedElements",
        "ExtractedFiles", "UnresolvedMacroCalls", "AstConsistencyCounts",
        "CfgConsistencyCounts", "SsaConsistencyCounts", "TypeInferenceConsistencyCounts",
    ),
    "summary": (
        "NumberOfFilesExtractedWithErrors", "NumberOfSuccessfullyExtractedFiles",
        "LinesOfCode", "LinesOfUserCode", "NodesWithTypeAtLengthLimit",
    ),
}


def bundle(work):
    cached = Path(os.environ["RUNNER_TOOL_CACHE"]) / "CodeQL" / VERSION / "x64/codeql"
    if (cached / "codeql").is_file() and (cached / "qlpacks/codeql/rust-queries" / PACK).is_dir():
        return cached
    archive = work / ARCHIVE
    url = f"https://github.com/github/codeql-action/releases/download/codeql-bundle-v{VERSION}/{ARCHIVE}"
    subprocess.run(["curl", "-fsSL", "--retry", "2", "--max-time", "240", "-o", archive, url], check=True)
    with archive.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != DIGEST:
            raise ValueError("Wrong CodeQL archive digest")
    subprocess.run(["tar", "--zstd", "-xf", archive, "-C", work], check=True)
    return work / "codeql"


def fixture(root):
    crate = root / "mtg-kernel"
    (crate / "src").mkdir(parents=True)
    (crate / "tests").mkdir()
    (root / "Cargo.toml").write_text('[workspace]\nmembers = ["mtg-kernel"]\nresolver = "2"\n')
    (crate / "Cargo.toml").write_text(
        '[package]\nname = "tiny"\nversion = "0.1.0"\nedition = "2021"\n[features]\noptional = []\n'
    )
    (crate / "src/lib.rs").write_text(
        'pub fn id(x: u32) -> u32 { x }\n#[cfg(test)] pub fn check() {}\n'
        '#[cfg(feature = "optional")] pub fn extra() {}\n'
    )
    (crate / "tests/check.rs").write_text("#[test] fn check() { assert_eq!(tiny::id(1), 1); }\n")
    return root


def coverage(db, root):
    # Only count repository sources in the archive, excluding toolchain and registry copies.
    prefix = root.as_posix().replace(":", "_").strip("/") + "/"
    files = {}
    with zipfile.ZipFile(db / "src.zip") as archive:
        for info in archive.infolist():
            path = info.filename.lstrip("/")
            if path.startswith(prefix) and path.endswith(".rs"):
                files[path[len(prefix):]] = len(archive.read(info).splitlines())
    if not files:
        raise ValueError("No Rust files from the checkout in the source archive")
    return files


def peak_rss():
    if sys.platform.startswith("linux"):
        import resource
        return round(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 1024, 1)
    return None


def measure(args, work):
    variant = args.variant
    root = fixture(work / "tiny") if args.tiny else Path.cwd()
    out = args.output / f"{variant}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    report = {
        "variant": variant, "tiny": args.tiny, "version": VERSION, "pack": PACK,
        "commit": "tiny" if args.tiny else subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
        "minutes": {}, "complete": False,
    }

    def save():
        temp = out.with_suffix(".tmp")
        temp.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        temp.replace(out)

    def run(phase, *command):
        print("Starting", phase, *map(str, command), flush=True)
        report["phase"] = phase
        save()
        start = time.monotonic()
        with subprocess.Popen(command, cwd=root) as child:
            while True:
                try:
                    rc = child.wait(timeout=60)
                except subprocess.TimeoutExpired:
                    rc = None
                elapsed = (time.monotonic() - start) / 60
                report["minutes"][phase] = round(elapsed, 4)
                report["max_child_rss_mib"] = peak_rss()
                save()
                print(f"{phase} {elapsed:.2f} min, exit {rc}, peak child RSS MiB {peak_rss()}", flush=True)
                if rc is not None:
                    if rc:
                        raise subprocess.CalledProcessError(rc, command)
                    break

    save()
    home = args.bundle or bundle(work)
    cli = home / ("codeql.exe" if os.name == "nt" else "codeql")
    pack = home / "qlpacks/codeql/rust-queries" / PACK / "queries"
    queries = [pack / folder / (name + ".ql") for folder, names in QUERIES.items() for name in names]
    if not all(path.is_file() for path in queries):
        raise RuntimeError(f"Incomplete Rust query pack {PACK}")
    version = subprocess.check_output([cli, "version", "--format=terse"], text=True).strip()
    if version != VERSION:
        raise ValueError(f"Unexpected CLI version {version}")
    db = work / "cluster/rust"
    limits = ["--threads=4", "--ram=14569"]
    config = work / "config.yml"
    ignore = IGNORE if variant in ("paths", "combined") else []
    config.write_text("paths-ignore: " + json.dumps(ignore) + "\n")
    options = []
    if variant in ("defaults", "combined"):
        options.append("--extractor-option=rust.cargo_features=default")
    if variant in ("no-test-cfg", "combined"):
        options.append("--extractor-option=rust.cargo_cfg_overrides=-test")
    report.update(options=options, ignored=ignore)
    print("Ignored directories", ignore, flush=True)
    run("init", cli, "database", "init", "--db-cluster", db.parent, f"--source-root={root}",
        "--no-calculate-baseline", "--extractor-include-aliases", "--language=rust",
        f"--codescanning-config={config}", "--build-mode=none")
    run("extract", cli, "database", "trace-command", "--use-build-mode", "--working-dir", root, *options, db)
    run("finalize", cli, "database", "finalize", "--finalize-dataset", *limits, db)
    files = coverage(db, root)
    report.update(files=files, rust_files=len(files), physical_lines=sum(files.values()))
    print("Archived Rust files", len(files), "physical lines", sum(files.values()), flush=True)
    save()
    if args.tiny and len(files) != (1 if ignore else 2):
        raise ValueError("Tiny crate path selection failed")
    log = work / "events.json"
    run("diagnostics", cli, "database", "run-queries", *limits, "--expect-discarded-cache",
        "--min-disk-free=1024", "-v", "--tuple-counting", f"--evaluator-log={log}", "--evaluator-log-minify",
        db, *queries)
    summary = work / "predicates.jsonl"
    run("summarize", cli, "generate", "log-summary", "--minify-output", log, summary)
    report["slowest"] = slowest(summary)
    report["complete"] = True
    report["phase"] = "done"
    save()
    print(json.dumps(report["slowest"], indent=2))


def slowest(summary):
    def rows():
        with summary.open(encoding="utf-8") as stream:
            for line in stream:
                row = json.loads(line)
                if "millis" in row and "predicateName" in row:
                    yield {"predicate": row["predicateName"], "ms": row["millis"],
                           "tuples": row.get("resultSize")}

    top = heapq.nlargest(30, rows(), key=lambda row: row["ms"])
    if not top or all(row["tuples"] is None for row in top):
        raise ValueError("Missing predicate statistics")
    return top


def compare(output):
    results = {}
    for variant in VARIANTS:
        path = output / f"{variant}.json"
        row = json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}
        if not row.get("complete"):
            print(variant, "incomplete", row.get("phase", "missing"), row.get("minutes", {}))
            continue
        if row["variant"] != variant:
            raise ValueError("Mismatched variant")
        results[variant] = row
    if "base" not in results:
        raise ValueError("No completed base")
    base = results["base"]

    def minutes(row):
        return sum(row["minutes"][p] for p in ("init", "extract", "finalize", "diagnostics"))

    print("Extraction through diagnostics only. Alert parity was not measured.")
    print("Variant | minutes | saved | Rust files | lines | removed files | added files | peak child MiB")
    for variant, row in results.items():
        if any(row[key] != base[key] for key in ("commit", "version", "pack", "tiny")):
            raise ValueError("Incompatible results")
        removed = base["files"].keys() - row["files"].keys()
        added = row["files"].keys() - base["files"].keys()
        print(f"{variant} | {minutes(row):.2f} | {minutes(base) - minutes(row):+.2f} | "
              f"{row['rust_files']} | {row['physical_lines']} | {len(removed)} | "
              f"{len(added)} | {row['max_child_rss_mib']}")
    if len(results) != len(VARIANTS):
        raise SystemExit("Incomplete matrix")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    job = commands.add_parser("measure")
    job.add_argument("variant", choices=VARIANTS)
    job.add_argument("output", type=Path)
    job.add_argument("--tiny", action="store_true")
    job.add_argument("--bundle", type=Path)
    commands.add_parser("compare").add_argument("output", type=Path)
    args = parser.parse_args()
    if args.command == "compare":
        compare(args.output)
    else:
        if args.bundle:
            args.bundle = args.bundle.resolve()
        with tempfile.TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP")) as folder:
            measure(args, Path(folder).resolve())


if __name__ == "__main__":
    main()
