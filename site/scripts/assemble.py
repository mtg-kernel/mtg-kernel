#!/usr/bin/env python3
"""
Assemble a clean, deployable static bundle for the mtg-kernel live homepage.

Uses the Python standard library only (run with `python -I`).

Copies runtime files from `site/` (excluding `dev/`, `scripts/`, `engine/`,
and dotfiles) plus the built WebAssembly assets from `web/engine/dist/` into
`engine/`, validates all hygiene and size gates, and optionally writes a zip
archive with `index.html` at the archive root.
"""

from __future__ import annotations

import argparse
import gzip
import os
import re
import shutil
import sys
import zipfile
from pathlib import Path

MAX_TOTAL_BYTES = 25_000_000

EXCLUDED_SITE_DIRS = {"dev", "scripts", "engine", "__pycache__"}
EXCLUDED_SITE_FILES = {".gitignore", ".DS_Store", "Thumbs.db"}

REQUIRED_ENGINE_FILES = (
    "engine.wasm.gz",
    "basilisk-3.bin",
    "engine.js",
    "worker.js",
)

TEXT_EXTENSIONS = {
    ".html",
    ".htm",
    ".css",
    ".js",
    ".mjs",
    ".json",
    ".svg",
    ".txt",
    ".md",
    ".xml",
    ".webmanifest",
}

EM_DASH = "\u2014"

LOCAL_PATH_PATTERNS: list[tuple[str, re.Pattern[bytes]]] = [
    ("C:/Users", re.compile(rb"c:/users", re.IGNORECASE)),
    ("C:\\Users", re.compile(rb"c:\\users", re.IGNORECASE)),
    ("N:/", re.compile(rb"n:/", re.IGNORECASE)),
    ("E:/", re.compile(rb"e:/", re.IGNORECASE)),
    ("D:/", re.compile(rb"d:/", re.IGNORECASE)),
    ("/home/", re.compile(rb"/home/", re.IGNORECASE)),
    (
        "Windows drive backslash path",
        re.compile(rb"(?<![A-Za-z0-9_])[ned]:\\[A-Za-z0-9_.-]{3,}", re.IGNORECASE),
    ),
]


def collect_site_files(site_dir: Path) -> list[tuple[Path, str]]:
    """Return sorted (source_path, posix_rel_path) pairs for shipped site files."""
    collected: list[tuple[Path, str]] = []
    for root, dirs, files in os.walk(site_dir):
        root_path = Path(root)
        rel_root = root_path.relative_to(site_dir)

        # Prune excluded or hidden directories in-place.
        pruned_dirs = []
        for d in sorted(dirs):
            if d.startswith("."):
                continue
            if rel_root == Path(".") and d in EXCLUDED_SITE_DIRS:
                continue
            if d == "__pycache__":
                continue
            pruned_dirs.append(d)
        dirs[:] = pruned_dirs

        for fname in sorted(files):
            if fname.startswith(".") or fname in EXCLUDED_SITE_FILES:
                continue
            src = root_path / fname
            rel_posix = src.relative_to(site_dir).as_posix()
            collected.append((src, rel_posix))

    collected.sort(key=lambda item: item[1])
    return collected


def collect_engine_files(engine_dist_dir: Path) -> list[tuple[Path, str]]:
    """Validate and collect built engine files to place under `engine/`."""
    if not engine_dist_dir.is_dir():
        raise FileNotFoundError(
            f"Engine dist directory not found: {engine_dist_dir}"
        )

    missing = [
        name for name in REQUIRED_ENGINE_FILES if not (engine_dist_dir / name).is_file()
    ]
    if missing:
        raise FileNotFoundError(
            f"Missing required engine files in {engine_dist_dir}: {', '.join(missing)}"
        )

    collected: list[tuple[Path, str]] = []
    for child in sorted(engine_dist_dir.iterdir(), key=lambda p: p.name):
        if not child.is_file() or child.name.startswith("."):
            continue
        collected.append((child, f"engine/{child.name}"))
    return collected


def scan_file(path: Path, rel_posix: str) -> list[str]:
    """Check one assembled file for em-dashes (text) and local path leaks (all)."""
    errors: list[str] = []
    raw_bytes = path.read_bytes()

    if path.suffix.lower() in TEXT_EXTENSIONS:
        try:
            text = raw_bytes.decode("utf-8")
        except UnicodeDecodeError as exc:
            errors.append(f"{rel_posix}: not valid UTF-8 ({exc})")
        else:
            if EM_DASH in text:
                count = text.count(EM_DASH)
                errors.append(
                    f"{rel_posix}: contains {count} em-dash character(s) (U+2014)"
                )

    if path.suffix.lower() == ".gz":
        try:
            scan_bytes = gzip.decompress(raw_bytes)
            scan_label = f"{rel_posix} (decompressed)"
        except OSError as exc:
            errors.append(f"{rel_posix}: failed to decompress gzip ({exc})")
            return errors
    else:
        scan_bytes = raw_bytes
        scan_label = rel_posix

    for pat_name, rx in LOCAL_PATH_PATTERNS:
        m = rx.search(scan_bytes)
        if m:
            snippet_bytes = scan_bytes[max(0, m.start() - 12) : m.end() + 28]
            snippet = snippet_bytes.decode("latin1", errors="replace").replace("\n", " ")
            errors.append(
                f"{scan_label}: matched forbidden local path pattern {pat_name!r} near {snippet!r}"
            )

    return errors


def write_zip(out_dir: Path, files: list[tuple[Path, str]], zip_path: Path) -> int:
    """Write a zip archive with `index.html` at the archive root."""
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = zip_path.with_suffix(zip_path.suffix + ".tmp")
    try:
        with zipfile.ZipFile(tmp_zip, "w") as zf:
            for _, rel_posix in files:
                src = out_dir / rel_posix
                compress_type = (
                    zipfile.ZIP_STORED
                    if src.suffix.lower() in {".gz", ".zip", ".png", ".jpg", ".webp"}
                    else zipfile.ZIP_DEFLATED
                )
                zf.write(src, arcname=rel_posix, compress_type=compress_type)
        tmp_zip.replace(zip_path)
    finally:
        if tmp_zip.exists():
            tmp_zip.unlink()

    with zipfile.ZipFile(zip_path, "r") as zf:
        names = set(zf.namelist())
        if "index.html" not in names:
            raise RuntimeError(f"Zip archive missing root index.html: {zip_path}")
    return zip_path.stat().st_size


def main(argv: list[str] | None = None) -> int:
    script_path = Path(__file__).resolve()
    default_site_dir = script_path.parents[1]
    default_wt_root = script_path.parents[2]
    default_engine_dist = default_wt_root / "web" / "engine" / "dist"
    default_out_dir = default_wt_root.parent / "out" / "site-dist"
    default_zip_path = default_wt_root.parent / "out" / "live-basilisk.zip"

    parser = argparse.ArgumentParser(
        description="Assemble deployable static site bundle with hygiene and size checks."
    )
    parser.add_argument(
        "--site-dir",
        type=Path,
        default=default_site_dir,
        help="Path to the site/ directory.",
    )
    parser.add_argument(
        "--engine-dist",
        type=Path,
        default=default_engine_dist,
        help="Path to web/engine/dist/.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=default_out_dir,
        help="Output deployable directory (default: ../out/site-dist).",
    )
    parser.add_argument(
        "--zip",
        action="store_true",
        help="Also write a zip archive with index.html at the zip root.",
    )
    parser.add_argument(
        "--zip-out",
        type=Path,
        default=default_zip_path,
        help="Path for the zip archive when --zip is passed.",
    )
    args = parser.parse_args(argv)

    site_dir = args.site_dir.resolve()
    engine_dist = args.engine_dist.resolve()
    out_dir = args.out.resolve()
    zip_path = args.zip_out.resolve()

    site_files = collect_site_files(site_dir)
    engine_files = collect_engine_files(engine_dist)
    all_entries = site_files + engine_files
    all_entries.sort(key=lambda item: item[1])

    # Guard against path collisions.
    seen_rels: set[str] = set()
    for _, rel_posix in all_entries:
        if rel_posix in seen_rels:
            print(f"ERROR: duplicate output path: {rel_posix}", file=sys.stderr)
            return 1
        seen_rels.add(rel_posix)

    if "index.html" not in seen_rels:
        print("ERROR: index.html missing from assembled site root", file=sys.stderr)
        return 1

    # Rebuild output directory cleanly.
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    violations: list[str] = []
    total_bytes = 0
    file_rows: list[tuple[str, int]] = []

    for src, rel_posix in all_entries:
        dst = out_dir / rel_posix
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
        size = dst.stat().st_size
        total_bytes += size
        file_rows.append((rel_posix, size))
        violations.extend(scan_file(dst, rel_posix))

    # Print every file with its size and the total.
    name_width = max(len(r[0]) for r in file_rows)
    for rel_posix, size in file_rows:
        print(f"{rel_posix:<{name_width}}  {size:>12,} bytes")
    print("-" * (name_width + 20))
    print(f"{'TOTAL':<{name_width}}  {total_bytes:>12,} bytes ({total_bytes / 1_000_000:.2f} MB)")

    if total_bytes > MAX_TOTAL_BYTES:
        violations.append(
            f"Bundle total {total_bytes:,} bytes exceeds limit of {MAX_TOTAL_BYTES:,} bytes"
        )

    if violations:
        print("\nASSEMBLY FAILED:", file=sys.stderr)
        for v in violations:
            print(f"  - {v}", file=sys.stderr)
        return 1

    if args.zip:
        zip_size = write_zip(out_dir, all_entries, zip_path)
        print(f"ZIP: {zip_path} ({zip_size:,} bytes, root: index.html)")

    print(f"OK: assembled {len(file_rows)} files into {out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
