#!/usr/bin/env python3
"""
Assemble a clean, deployable static bundle for the mtg-kernel live homepage.

Uses the Python standard library only (run with `python -I`).

Copies runtime files from `site/` (excluding `dev/`, `scripts/`, `engine/`,
and dotfiles) plus the built WebAssembly assets from `web/engine/dist/` into
`engine/`, validates all hygiene and size gates inside a staging directory
before replacing the destination, and optionally writes a zip archive with
`index.html` at the archive root.

With `--play-dist`, also includes `site/play/` and the built Play assets and
adds a link to Play on the homepage.

Supports `--engine-base <absolute-url>` for a demotape-compatible text-only
bundle that omits `engine.wasm.gz` and `basilisk-3.bin`, keeps `engine.js`,
`worker.js`, and `basilisk-3.manifest.json` same-origin, and records the
remote engine base URL in `<meta name="mtgk-engine-base">`.
"""

from __future__ import annotations

import argparse
import hashlib
import html
import os
import re
import shutil
import sys
import tempfile
import urllib.parse
import zipfile
import zlib
from pathlib import Path

MAX_TOTAL_BYTES = 25_000_000

EXCLUDED_SITE_DIRS = {"dev", "scripts", "engine", "__pycache__"}
EXCLUDED_SITE_FILES = {".gitignore", ".DS_Store", "Thumbs.db"}

REQUIRED_ENGINE_FILES = (
    "engine.wasm.gz",
    "basilisk-3.bin",
    "basilisk-3.manifest.json",
    "engine.js",
    "worker.js",
)

DEMOTAPE_REQUIRED_ENGINE_FILES = (
    "basilisk-3.manifest.json",
    "engine.js",
    "worker.js",
)

OPTIONAL_ENGINE_FILES = (
    "receipt.json",
)

REQUIRED_PLAY_FILES = (
    "index.html", "app.js", "worker.js", "runtime.js", "store.js", "ui.js", "board.js",
    "controller.js", "match.js", "priority.js", "spellbench-license.txt",
    "manifest.webmanifest", "sw.js", "play.css", "basilisk.webp", "eye.svg",
    "icon-192.png", "icon-512.png",
)
REQUIRED_PLAY_ASSETS = ("play.wasm.gz", "basilisk-4.bin", "assets.json", "cards.json")
PLAY_LINK_MARKER = b"<!-- PLAY_LINK -->"
PLAY_LINK = b'<a class="play-link" href="./play/">Play against Basilisk</a>'

DEMOTAPE_ALLOWED_EXTENSIONS = {".html", ".css", ".js", ".json", ".png"}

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

# Hard-failure user/home path patterns: never allowlisted anywhere (text, JSON,
# raw binaries, gzip header fields, or decompressed gzip payloads).
# Allowing a preceding '/' catches file:///Users/... and file:///home/... while
# rejecting web URLs like https://example.com/Users/... (preceded by a domain char).
HARD_USER_PATH_PATTERNS: list[tuple[str, re.Pattern[bytes]]] = [
    (
        "Windows user directory path",
        re.compile(rb"(?<![A-Za-z0-9_])[A-Za-z]:(?:/|\\+)users(?:/|\\+|\b)", re.IGNORECASE),
    ),
    (
        "file:// user/home URI",
        re.compile(rb"file://+(?:localhost)?/(?:users|home)(?:/|\b)", re.IGNORECASE),
    ),
    (
        "file:// Windows drive URI",
        re.compile(rb"file://+[A-Za-z]:(?:/|\\+)", re.IGNORECASE),
    ),
    (
        "macOS /Users/ path",
        re.compile(rb"(?<![A-Za-z0-9_.:-])/Users/"),
    ),
    (
        "lowercase /users/<name> path",
        re.compile(rb"(?<![A-Za-z0-9_.:-])/users/[A-Za-z0-9_.-]+"),
    ),
    (
        "Linux /home/ path",
        re.compile(rb"(?<![A-Za-z0-9_.:-])/home/"),
    ),
]

# General drive-rooted path check (e.g. C:/work/build/output, D:\foo,
# JSON-escaped C:\\work\\out, or bare drive roots in comments).
# Non-user drive-rooted hits are checked against ALLOWED_PUBLIC_DRIVE_STRINGS.
DRIVE_ROOTED_PATTERN = re.compile(
    rb"(?<![A-Za-z0-9_])[A-Za-z]:(?:/|\\+)(?:[A-Za-z0-9_.$~-]| )"
)

# Explicit allowlist of exact known public strings embedded intentionally by
# the upstream mtg-kernel crate (never user/home paths).
ALLOWED_PUBLIC_DRIVE_STRINGS: tuple[bytes, ...] = (
    # Public CI test-skip comment embedded intentionally in mtg-kernel source
    # inside engine.wasm.gz:
    # "...artifacts under absolute\n// D:\ / C:\ paths) so they skip cleanly on hosted CI runners..."
    b"// D:\\ / C:\\ paths) so they skip cleanly on hosted CI runners",
)


# The published Basilisk 4 tensors contain two incidental four-byte matches
# across float boundaries. Bind these to the exact file, digest, offset and
# bytes. All user/home patterns remain unconditional failures.
ALLOWED_WEIGHT_MATCHES = {
    ("play/basilisk-4.bin", "9afbb26ba74bf1c4ec61e9fd215b75ee236c33faaad27bd39cb6f34f13ab3387"):
        {(371102, bytes.fromhex("543a5c54")), (406834, bytes.fromhex("423a5c6c"))},
}


def _norm_path(path: Path) -> Path:
    return Path(os.path.normcase(str(path.resolve())))


def paths_overlap(a: Path, b: Path) -> bool:
    """Return True if a and b are equal or either is an ancestor of the other."""
    na = _norm_path(a)
    nb = _norm_path(b)
    return na == nb or na in nb.parents or nb in na.parents


def validate_output_paths(
    *,
    out_dir: Path,
    site_dir: Path,
    engine_dist: Path,
    script_path: Path,
    zip_path: Path | None,
    play_dist: Path | None = None,
) -> list[str]:
    """Reject dangerous output destinations before deleting or writing anything."""
    errors: list[str] = []
    nout = _norm_path(out_dir)

    if nout.parent == nout:
        errors.append(f"--out cannot be a filesystem root: {out_dir}")

    protected = [
        ("site directory", site_dir),
        ("engine dist directory", engine_dist),
        ("assemble script directory", script_path.parent),
    ]
    if play_dist is not None:
        protected.append(("play dist directory", play_dist))
    for label, prot in protected:
        if paths_overlap(out_dir, prot):
            errors.append(
                f"--out ({out_dir}) overlaps with {label} ({prot}); refusing to touch inputs"
            )

    if zip_path is not None:
        nzip = _norm_path(zip_path)
        for label, prot in protected:
            nprot = _norm_path(prot)
            if nzip == nprot or nprot in nzip.parents:
                errors.append(
                    f"--zip-out ({zip_path}) lies inside {label} ({prot}); refusing to write into inputs"
                )
        if nzip == nout or nout in nzip.parents:
            errors.append(
                f"--zip-out ({zip_path}) overlaps with --out ({out_dir})"
            )

    return errors


def normalize_engine_base(raw_url: str) -> str:
    """Validate and normalize an absolute http(s) base URL with a trailing slash."""
    cleaned = raw_url.strip()
    parsed = urllib.parse.urlparse(cleaned)
    if parsed.scheme not in {"http", "https"} or not parsed.netloc:
        raise ValueError(
            f"--engine-base must be an absolute http:// or https:// URL, got: {raw_url!r}"
        )
    if parsed.query or parsed.fragment:
        raise ValueError(
            f"--engine-base must not contain a query string or fragment, got: {raw_url!r}"
        )
    return cleaned if cleaned.endswith("/") else cleaned + "/"


def inject_engine_base_meta(index_html_path: Path, engine_base: str) -> None:
    """Record the remote engine base URL in a <meta name="mtgk-engine-base"> tag."""
    text = index_html_path.read_text(encoding="utf-8")
    meta_tag = f'  <meta name="mtgk-engine-base" content="{html.escape(engine_base, quote=True)}">\n'
    if re.search(r'<meta\s+name=["\']mtgk-engine-base["\']', text, re.IGNORECASE):
        updated = re.sub(
            r'<meta\s+name=["\']mtgk-engine-base["\'][^>]*>\s*',
            meta_tag,
            text,
            count=1,
            flags=re.IGNORECASE,
        )
    else:
        head_close = re.search(r"</head>", text, re.IGNORECASE)
        if not head_close:
            raise RuntimeError("index.html is missing a </head> tag")
        updated = text[: head_close.start()] + meta_tag + text[head_close.start() :]
    index_html_path.write_text(updated, encoding="utf-8")


def collect_site_files(site_dir: Path, *, include_play: bool = False) -> list[tuple[Path, str]]:
    """Return sorted (source_path, posix_rel_path) pairs for shipped site files."""
    collected: list[tuple[Path, str]] = []
    excluded_root_dirs = EXCLUDED_SITE_DIRS if include_play else EXCLUDED_SITE_DIRS | {"play"}
    for root, dirs, files in os.walk(site_dir):
        root_path = Path(root)
        rel_root = root_path.relative_to(site_dir)

        pruned_dirs = []
        for d in sorted(dirs):
            if d.startswith("."):
                continue
            if rel_root == Path(".") and d in excluded_root_dirs:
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


def collect_engine_files(
    engine_dist_dir: Path, *, demotape_mode: bool
) -> list[tuple[Path, str]]:
    """Validate and collect an explicit allowlist of built engine files under `engine/`."""
    if not engine_dist_dir.is_dir():
        raise FileNotFoundError(
            f"Engine dist directory not found: {engine_dist_dir}"
        )

    required = DEMOTAPE_REQUIRED_ENGINE_FILES if demotape_mode else REQUIRED_ENGINE_FILES
    missing = [
        name for name in required if not (engine_dist_dir / name).is_file()
    ]
    if missing:
        raise FileNotFoundError(
            f"Missing required engine files in {engine_dist_dir}: {', '.join(missing)}"
        )

    # Copy ONLY the explicit release/runtime engine files plus optional receipt.json,
    # never arbitrary extra or debug files left in web/engine/dist/.
    collected: list[tuple[Path, str]] = []
    for name in required:
        collected.append((engine_dist_dir / name, f"engine/{name}"))
    for name in OPTIONAL_ENGINE_FILES:
        opt_path = engine_dist_dir / name
        if opt_path.is_file():
            collected.append((opt_path, f"engine/{name}"))
    collected.sort(key=lambda item: item[1])
    return collected


def collect_play_assets(play_dist: Path) -> list[tuple[Path, str]]:
    """Collect only the public build outputs needed by the Play app."""
    entries = []
    for name in REQUIRED_PLAY_ASSETS:
        path = play_dist / name
        if not path.is_file() or path.is_symlink():
            raise FileNotFoundError(f"Expected a regular Play asset: {path}")
        entries.append((path, f"play/{name}"))
    return entries


def read_gzip_members(raw_bytes: bytes) -> tuple[list[tuple[str, bytes]], bytes]:
    """
    Parse every RFC 1952 gzip member in `raw_bytes`, returning
    (header_fields, decompressed_payload) so FEXTRA, FNAME, FCOMMENT, and
    the full decompressed payload are all inspected.
    """
    fields: list[tuple[str, bytes]] = []
    chunks: list[bytes] = []
    remaining = raw_bytes
    member_idx = 0

    while remaining:
        if (
            len(remaining) < 10
            or remaining[0] != 0x1F
            or remaining[1] != 0x8B
            or remaining[2] != 0x08
        ):
            raise OSError(f"Invalid gzip header at member {member_idx}")

        flg = remaining[3]
        pos = 10
        prefix = "" if member_idx == 0 else f"member {member_idx} "

        # FEXTRA (bit 2)
        if flg & 0x04:
            if pos + 2 > len(remaining):
                raise OSError("Truncated gzip FEXTRA length")
            xlen = remaining[pos] | (remaining[pos + 1] << 8)
            pos += 2
            if pos + xlen > len(remaining):
                raise OSError("Truncated gzip FEXTRA data")
            fields.append((f"{prefix}FEXTRA", remaining[pos : pos + xlen]))
            pos += xlen

        # FNAME (bit 3): NUL-terminated original filename
        if flg & 0x08:
            nul = remaining.find(b"\x00", pos)
            if nul == -1:
                raise OSError("Unterminated gzip FNAME field")
            fields.append((f"{prefix}FNAME", remaining[pos:nul]))
            pos = nul + 1

        # FCOMMENT (bit 4): NUL-terminated comment string
        if flg & 0x10:
            nul = remaining.find(b"\x00", pos)
            if nul == -1:
                raise OSError("Unterminated gzip FCOMMENT field")
            fields.append((f"{prefix}FCOMMENT", remaining[pos:nul]))
            pos = nul + 1

        decomp = zlib.decompressobj(16 + zlib.MAX_WBITS)
        try:
            chunks.append(decomp.decompress(remaining))
            chunks.append(decomp.flush())
        except zlib.error as exc:
            raise OSError(str(exc)) from exc
        if not decomp.eof:
            raise OSError("Truncated gzip stream")

        remaining = decomp.unused_data
        member_idx += 1

    return fields, b"".join(chunks)


def _scan_buffer(
    scan_bytes: bytes, scan_label: str, *, allow_public_allowlist: bool
) -> tuple[list[str], list[str]]:
    """Scan a byte buffer for forbidden user/home paths and drive-rooted paths."""
    errors: list[str] = []
    allowlisted: list[str] = []

    # 1. Hard-fail user and home paths everywhere (no allowlist).
    for pat_name, rx in HARD_USER_PATH_PATTERNS:
        m = rx.search(scan_bytes)
        if m:
            ctx = _format_context(scan_bytes, m.start(), m.end())
            errors.append(
                f"{scan_label}: matched forbidden {pat_name} near {ctx!r}"
            )

    # 2. Check all other drive-rooted paths with ~40 bytes of context, allowing
    #    only exact known public strings or reviewed, pinned tensor bytes.
    binary_matches = ()
    if allow_public_allowlist and scan_label == "play/basilisk-4.bin":
        binary_matches = ALLOWED_WEIGHT_MATCHES.get((scan_label, hashlib.sha256(scan_bytes).hexdigest()), ())
    for m in DRIVE_ROOTED_PATTERN.finditer(scan_bytes):
        if (m.start(), m.group()) in binary_matches:
            allowlisted.append(f"{scan_label} @{m.start()}: exact public tensor match")
            continue
        if allow_public_allowlist and _is_inside_allowlisted_public_string(
            scan_bytes, m.start(), m.end()
        ):
            ctx = _format_context(scan_bytes, m.start(), m.end())
            allowlisted.append(
                f"{scan_label} @{m.start()}: allowlisted public string near {ctx!r}"
            )
            continue
        ctx = _format_context(scan_bytes, m.start(), m.end())
        errors.append(
            f"{scan_label} @{m.start()}: matched drive-rooted path near {ctx!r}"
        )

    return errors, allowlisted


def _is_inside_allowlisted_public_string(buf: bytes, start: int, end: int) -> bool:
    """True only when buf[start:end] lies strictly within an allowlisted exact string."""
    for allowed in ALLOWED_PUBLIC_DRIVE_STRINGS:
        span_len = len(allowed)
        search_from = max(0, end - span_len)
        search_to = min(len(buf), start + span_len)
        idx = buf.find(allowed, search_from, search_to)
        while idx != -1:
            if idx <= start and end <= idx + span_len:
                return True
            idx = buf.find(allowed, idx + 1, search_to)
    return False


def _format_context(buf: bytes, start: int, end: int, radius: int = 40) -> str:
    snippet = buf[max(0, start - radius) : min(len(buf), end + radius)]
    return snippet.decode("latin1", errors="replace").replace("\r", "\\r").replace("\n", "\\n")


def scan_file(path: Path, rel_posix: str) -> tuple[list[str], list[str]]:
    """
    Validate one assembled file.
    Returns (errors, allowlisted_notes).
    """
    errors: list[str] = []
    allowlisted: list[str] = []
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
            header_fields, decompressed = read_gzip_members(raw_bytes)
        except OSError as exc:
            errors.append(f"{rel_posix}: failed to read gzip ({exc})")
            return errors, allowlisted

        for field_name, field_bytes in header_fields:
            f_err, f_allow = _scan_buffer(
                field_bytes,
                f"{rel_posix} (gzip header {field_name})",
                allow_public_allowlist=False,
            )
            errors.extend(f_err)
            allowlisted.extend(f_allow)

        p_err, p_allow = _scan_buffer(
            decompressed,
            f"{rel_posix} (decompressed)",
            allow_public_allowlist=True,
        )
        errors.extend(p_err)
        allowlisted.extend(p_allow)
        return errors, allowlisted

    b_err, b_allow = _scan_buffer(
        raw_bytes,
        rel_posix,
        allow_public_allowlist=True,
    )
    errors.extend(b_err)
    allowlisted.extend(b_allow)
    return errors, allowlisted


def replace_directory_atomically(staging_dir: Path, out_dir: Path) -> None:
    """Replace out_dir with staging_dir safely, restoring backup on failure."""
    backup_dir: Path | None = None
    try:
        if out_dir.exists():
            backup_dir = out_dir.parent / f".{out_dir.name}.backup-{os.getpid()}"
            if backup_dir.exists():
                shutil.rmtree(backup_dir)
            out_dir.rename(backup_dir)
        staging_dir.rename(out_dir)
    except Exception:
        if backup_dir is not None and backup_dir.exists() and not out_dir.exists():
            backup_dir.rename(out_dir)
        raise
    else:
        if backup_dir is not None and backup_dir.exists():
            shutil.rmtree(backup_dir)


def write_zip(
    out_dir: Path,
    rel_paths: list[str],
    zip_path: Path,
    *,
    allowed_extensions: set[str] | None = None,
) -> int:
    """Write a zip archive with `index.html` at the archive root."""
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = zip_path.with_suffix(zip_path.suffix + ".tmp")
    try:
        with zipfile.ZipFile(tmp_zip, "w") as zf:
            for rel_posix in rel_paths:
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
        names = zf.namelist()
        if "index.html" not in names:
            raise RuntimeError(f"Zip archive missing root index.html: {zip_path}")
        if allowed_extensions is not None:
            bad = [
                n for n in names if Path(n).suffix.lower() not in allowed_extensions
            ]
            if bad:
                raise RuntimeError(
                    f"Demotape zip contains disallowed file types: {', '.join(bad)}"
                )
    return zip_path.stat().st_size


def main(argv: list[str] | None = None) -> int:
    script_path = Path(__file__).resolve()
    default_site_dir = script_path.parents[1]
    default_wt_root = script_path.parents[2]
    default_engine_dist = default_wt_root / "web" / "engine" / "dist"
    default_out_root = default_wt_root.parent / "out"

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
    engine_mode = parser.add_mutually_exclusive_group()
    engine_mode.add_argument(
        "--engine-base",
        type=str,
        default=None,
        help=(
            "Absolute http(s) base URL for remote engine.wasm.gz and basilisk-3.bin "
            "(demotape mode: omits binary/archive engine files and injects meta tag)."
        ),
    )
    engine_mode.add_argument(
        "--play-dist",
        type=Path,
        help="Directory containing the built Play assets to ship with site/play/.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=None,
        help=(
            "Output deployable directory (default: ../out/site-dist, or "
            "../out/site-dist-demotape when --engine-base is set)."
        ),
    )
    parser.add_argument(
        "--zip",
        action="store_true",
        help="Also write a zip archive with index.html at the zip root.",
    )
    parser.add_argument(
        "--zip-out",
        type=Path,
        default=None,
        help=(
            "Path for the zip archive when --zip is passed (default: "
            "../out/live-basilisk.zip or ../out/live-basilisk-demotape.zip)."
        ),
    )
    args = parser.parse_args(argv)

    engine_base: str | None = None
    if args.engine_base is not None:
        try:
            engine_base = normalize_engine_base(args.engine_base)
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1

    demotape_mode = engine_base is not None
    out_dir = (
        args.out
        if args.out is not None
        else default_out_root / ("site-dist-demotape" if demotape_mode else "site-dist")
    ).resolve()
    zip_path = (
        (
            args.zip_out
            if args.zip_out is not None
            else default_out_root
            / ("live-basilisk-demotape.zip" if demotape_mode else "live-basilisk.zip")
        ).resolve()
        if args.zip
        else None
    )

    site_dir = args.site_dir.resolve()
    engine_dist = args.engine_dist.resolve()
    play_dist = args.play_dist.resolve() if args.play_dist is not None else None

    path_errors = validate_output_paths(
        out_dir=out_dir,
        site_dir=site_dir,
        engine_dist=engine_dist,
        script_path=script_path,
        zip_path=zip_path,
        play_dist=play_dist,
    )
    if path_errors:
        print("ERROR: unsafe output path:", file=sys.stderr)
        for err in path_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    try:
        site_files = collect_site_files(site_dir, include_play=play_dist is not None)
        engine_files = collect_engine_files(engine_dist, demotape_mode=demotape_mode)
        play_assets = collect_play_assets(play_dist) if play_dist is not None else []
    except FileNotFoundError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    all_entries = site_files + engine_files + play_assets
    all_entries.sort(key=lambda item: item[1])

    seen_rels: set[str] = set()
    for _, rel_posix in all_entries:
        if rel_posix in seen_rels:
            print(f"ERROR: duplicate output path: {rel_posix}", file=sys.stderr)
            return 1
        seen_rels.add(rel_posix)

    if "index.html" not in seen_rels:
        print("ERROR: index.html missing from assembled site root", file=sys.stderr)
        return 1
    if play_dist is not None:
        missing = [name for name in REQUIRED_PLAY_FILES if f"play/{name}" not in seen_rels]
        if missing:
            print("ERROR: missing Play site files: " + ", ".join(missing), file=sys.stderr)
            return 1

    # Stage everything into a sibling temp directory; never remove out_dir
    # until the entire staging tree passes every validation check.
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    staging_dir = Path(
        tempfile.mkdtemp(prefix=f".{out_dir.name}.staging-", dir=out_dir.parent)
    )

    try:
        for src, rel_posix in all_entries:
            dst = staging_dir / rel_posix
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)

        if engine_base is not None:
            inject_engine_base_meta(staging_dir / "index.html", engine_base)
        if play_dist is not None:
            index_path = staging_dir / "index.html"
            index = index_path.read_bytes()
            if index.count(PLAY_LINK_MARKER) != 1:
                print("ERROR: index.html must contain exactly one Play link marker", file=sys.stderr)
                return 1
            index_path.write_bytes(index.replace(PLAY_LINK_MARKER, PLAY_LINK))
            # The browser checks sw.js for updates. Include changes to every
            # cached dependency, even when only the shared loader changed.
            version = hashlib.sha256()
            for rel in sorted(seen_rels):
                if rel.startswith("play/") or rel == "engine/engine.js":
                    version.update(rel.encode() + b"\0")
                    version.update(hashlib.sha256((staging_dir / rel).read_bytes()).digest())
            worker = staging_dir / "play/sw.js"
            script = worker.read_bytes()
            if script.count(b"PLAY_CACHE_VERSION") != 1:
                print("ERROR: missing Play cache version marker", file=sys.stderr)
                return 1
            worker.write_bytes(script.replace(b"PLAY_CACHE_VERSION", version.hexdigest().encode()))

        violations: list[str] = []
        allowlisted_notes: list[str] = []
        total_bytes = 0
        file_rows: list[tuple[str, int]] = []

        for _, rel_posix in all_entries:
            dst = staging_dir / rel_posix
            size = dst.stat().st_size
            total_bytes += size
            file_rows.append((rel_posix, size))

            if demotape_mode and dst.suffix.lower() not in DEMOTAPE_ALLOWED_EXTENSIONS:
                violations.append(
                    f"{rel_posix}: disallowed extension {dst.suffix!r} in demotape bundle "
                    f"(allowed: {sorted(DEMOTAPE_ALLOWED_EXTENSIONS)})"
                )

            file_errors, file_allowed = scan_file(dst, rel_posix)
            violations.extend(file_errors)
            allowlisted_notes.extend(file_allowed)

        name_width = max(len(r[0]) for r in file_rows)
        for rel_posix, size in file_rows:
            print(f"{rel_posix:<{name_width}}  {size:>12,} bytes")
        print("-" * (name_width + 20))
        print(
            f"{'TOTAL':<{name_width}}  {total_bytes:>12,} bytes ({total_bytes / 1_000_000:.2f} MB)"
        )

        if allowlisted_notes:
            print(f"Allowlisted public drive-string matches ({len(allowlisted_notes)}):")
            for note in allowlisted_notes:
                print(f"  * {note}")

        if total_bytes > MAX_TOTAL_BYTES:
            violations.append(
                f"Bundle total {total_bytes:,} bytes exceeds limit of {MAX_TOTAL_BYTES:,} bytes"
            )

        if violations:
            print("\nASSEMBLY FAILED (destination untouched):", file=sys.stderr)
            for v in violations:
                print(f"  - {v}", file=sys.stderr)
            return 1

        replace_directory_atomically(staging_dir, out_dir)
    finally:
        if staging_dir.exists():
            shutil.rmtree(staging_dir, ignore_errors=True)

    if zip_path is not None:
        zip_size = write_zip(
            out_dir,
            [rel for _, rel in all_entries],
            zip_path,
            allowed_extensions=DEMOTAPE_ALLOWED_EXTENSIONS if demotape_mode else None,
        )
        print(f"ZIP: {zip_path} ({zip_size:,} bytes, root: index.html)")

    if engine_base is not None:
        print(f"ENGINE_BASE: {engine_base}")
    print(f"OK: assembled {len(all_entries)} files into {out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
