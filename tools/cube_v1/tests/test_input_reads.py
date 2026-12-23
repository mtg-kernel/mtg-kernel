"""PR4 round B4 (Neon's review of b6ca04b60): every input of the cube_v1 tools is read through the one read path.

A source scan of every non-test file under tools/cube_v1 (found by directory, so a new file is scanned with no
list to update), walked by `ast`, so neither a string, a comment, a receiver nor an alias hides a read: every
use of the name `open`, of an attribute `open`, `read_bytes`, `read_text`, `scandir`, `walk`, `glob`, `iglob`,
`rglob`, `iterdir`, `listdir` or `fdopen` (called or not, whatever its receiver: `Path.open`, `io.open`,
`os.open`, `codecs.open`, `os.walk`, `glob.glob`, an unbound `Path.read_bytes`), and every `from` import of one
of those names or of `*`, fails the test unless it is allowed for its file and function, with its count and a
reason. The read path itself: pod_record.read_regular and require_regular, read_sets._read_regular and
_names_if_present (the Rust read_regular and read_dir_if_present's twins). The Rust scan is the launcher's
b4_tests::b4_no_raw_input_read_outside_the_read_path.

PR4 round B5 (Neon's review of fcc5278b9, class B): also `io.FileIO`, `os.fwalk`, `os.stat` and `.stat()` (each
follows a link), any import of `fileinput` or `linecache`, and `shutil.copy*` through any name the module is
bound to (`import shutil as sh`; `from shutil import copyfile`). Limits, by construction: a name reached through
getattr or a string, and a read helper outside tools/cube_v1, are not seen.
"""

from __future__ import annotations

import ast
from collections import defaultdict
from pathlib import Path
import unittest

CUBE_V1 = Path(__file__).resolve().parent.parent
NAMES = {"open"}
ATTRIBUTES = {"open", "read_bytes", "read_text", "scandir", "walk", "glob", "iglob", "rglob", "iterdir", "listdir",
              "fdopen", "FileIO", "fwalk", "stat"}
# Modules whose every use reads a file by name.
READ_MODULES = {"fileinput", "linecache"}

# (file, function, call, count, reason)
ALLOWED = (
    ("survey_common.py", "input_stream", ".open", 1, "Binary survey inputs and streams after a regular-file lstat check"),
    ("survey_common.py", "output_stream", ".open", 1, "Exclusive binary creation of decks and verdict only"),
    ("survey_reader.py", "manifest", ".iterdir", 1, "List the run after directory lstat and require exactly seven regular files"),
    ("survey_launch.py", "read_regular", ".read_bytes", 1, "The permit and the program's finished.json, after a regular-file lstat check"),
    ("survey_launch.py", "file_sha256", ".open", 1, "Streamed digest of the pinned test binary and of the log that this tool wrote"),
    ("survey_launch.py", "open_run", ".open", 1, "Exclusive binary creation of the log only"),
    ("survey_launch.py", "write_exit", ".open", 1, "Exclusive binary creation of the exit record only"),
    ("crash_check.py", "sync", ".open", 1, "A file or a folder, opened only so that the disk gets it"),
    ("crash_check.py", "append", ".open", 1, "Adds rows to the plays and the errors; reads nothing"),
    ("crash_check.py", "open_round", ".open", 1, "The lock file, opened to add and never read"),
    # The read path itself.
    ("pod_record.py", "read_regular", ".read_bytes", 1,
     "read_regular itself: the bytes, after require_regular shows a regular file by its own metadata"),
    ("read_sets.py", "_read_regular", ".read_bytes", 1,
     "_read_regular itself: the bytes, after _regular shows a regular file by its own metadata"),
    ("read_sets.py", "_names_if_present", ".listdir", 1,
     "_names_if_present itself (the Rust read_dir_if_present): names only; an absent folder, a dangling link "
     "included, lists none; a folder or a link to one lists its names; anything else is refused, as listing it "
     "fails on every platform. A file named is read only through _read_regular, and an execution slot and a "
     "supervisor journal folder are checked by _exec_slot_present (their own metadata) before they are listed or "
     "probed"),
    # Text-mode streams, each after require_regular.
    ("deck_signal_summary.py", "read_lines", "open", 1,
     "the deck-signal games file streamed in text mode, after pod_record.require_regular shows a regular file"),
    ("b_census_summary.py", "read_lines", "open", 1,
     "a census games file streamed in text mode (too large to read whole), after pod_record.require_regular "
     "shows a regular file"),
    # A listing after its own directory check.
    ("deck_signal_summary.py", "_check_ring_execution", ".iterdir", 1,
     "a ring execution's names, after os.lstat shows exec-<e> a directory; any entry that is a link or no "
     "regular file is refused, and each file is read through pod_record.read_regular"),
    ("read_plans.py", "main", ".glob", 1,
     "the manifest builder's own plans/ or requests/ names, each read through pod_record.read_regular"),
    # Pinned bytes.
    ("deal.py", "_read_json_with_sha256", ".read_bytes", 1,
     "the dealer CLI's pool, constants and base inputs: deal.py stays byte-identical, since the W5 runtime parity "
     "check and its M3.3 receipt pin its sha256 (tools/w5/runtime_receipt.py M3_DEALER_SHA256, "
     "tools/w5/tests/fixtures/cube/pins.json); it reads no M5 store"),
)


def scanned_files() -> list[Path]:
    """Every .py file under tools/cube_v1, its tests/ folder (and caches) excepted."""
    return sorted(path for path in CUBE_V1.rglob("*.py")
                  if not {"tests", "__pycache__"} & set(path.relative_to(CUBE_V1).parts))


class _Scan(ast.NodeVisitor):
    def __init__(self, shutil_names: set[str]) -> None:
        self.where: list[str] = []
        self.hits: list[tuple[int, str, str]] = []
        self.shutil_names = shutil_names

    def _hit(self, node: ast.AST, call: str) -> None:
        self.hits.append((node.lineno, ".".join(self.where) or "(module)", call))

    def _scope(self, node: ast.AST) -> None:
        self.where.append(node.name)
        self.generic_visit(node)
        self.where.pop()

    visit_FunctionDef = visit_AsyncFunctionDef = visit_ClassDef = _scope

    def visit_Name(self, node: ast.Name) -> None:
        if node.id in NAMES and isinstance(node.ctx, ast.Load):
            self._hit(node, node.id)

    def visit_Attribute(self, node: ast.Attribute) -> None:
        if node.attr in ATTRIBUTES and isinstance(node.ctx, ast.Load):
            self._hit(node, "." + node.attr)
        elif (node.attr.startswith("copy") and isinstance(node.value, ast.Name)
              and node.value.id in self.shutil_names and isinstance(node.ctx, ast.Load)):
            self._hit(node, "shutil." + node.attr)
        self.generic_visit(node)

    def visit_Import(self, node: ast.Import) -> None:
        for alias in node.names:
            if alias.name.split(".")[0] in READ_MODULES:
                self._hit(node, f"import {alias.name}")

    def visit_ImportFrom(self, node: ast.ImportFrom) -> None:
        module = (node.module or "").split(".")[0]
        for alias in node.names:
            if (alias.name in NAMES | ATTRIBUTES or alias.name == "*" or module in READ_MODULES
                    or (module == "shutil" and alias.name.startswith("copy"))):
                self._hit(node, f"from {node.module} import {alias.name}")


def scan_source(text: str) -> list[tuple[int, str, str]]:
    tree = ast.parse(text)
    # Every name the shutil module is bound to, wherever it is imported.
    shutil_names = {alias.asname or alias.name for node in ast.walk(tree) if isinstance(node, ast.Import)
                    for alias in node.names if alias.name == "shutil"}
    scan = _Scan(shutil_names)
    scan.visit(tree)
    return scan.hits


def found_reads() -> dict[tuple[str, str, str], list[int]]:
    found: dict[tuple[str, str, str], list[int]] = defaultdict(list)
    for path in scanned_files():
        for line, where, call in scan_source(path.read_text(encoding="utf-8")):
            found[(path.relative_to(CUBE_V1).as_posix(), where, call)].append(line)
    return found


class InputReadTest(unittest.TestCase):
    def test_the_area_is_every_non_test_file(self):
        names = {path.relative_to(CUBE_V1).as_posix() for path in scanned_files()}
        # The files the B3 list named, and those it missed (readers.py among them).
        for expected in ("read_sets.py", "deck_signal_summary.py", "read_plans.py", "pod_record.py", "readers.py",
                         "pool.py", "deal.py", "b_census_summary.py", "b_census_summary_v2.py"):
            self.assertIn(expected, names)
        self.assertFalse(any(name.startswith("tests/") for name in names))

    def test_every_raw_read_is_allowed_with_its_count(self):
        found = found_reads()
        problems = []
        for (name, where, call), lines in sorted(found.items()):
            allowed = [entry for entry in ALLOWED if entry[:3] == (name, where, call)]
            if not allowed:
                problems.append(f"{name}: {where}: {call} at lines {lines}: a raw read outside the read path")
            elif allowed[0][3] != len(lines) or not allowed[0][4]:
                problems.append(f"{name}: {where}: {call} at lines {lines}: {len(lines)} found, "
                                f"{allowed[0][3]} allowed")
        for name, where, call, _, _ in ALLOWED:
            if (name, where, call) not in found:
                problems.append(f"{name}: {where}: {call}: allowed but not found (stale)")
        self.assertEqual(problems, [])

    def test_the_scan_reads_the_tree_not_the_text(self):
        source = '''
import io, os as operating_system
from os import listdir as names_of
from glob import *
from pathlib import Path
"open(p) and p.read_bytes() in a string"
# open(p) in a comment
def a(p):
    with Path(p).open() as handle:
        pass
    io.open(p)
    operating_system.open(p, 0)
    reader = Path.read_bytes
    operating_system.scandir(p)
    operating_system.walk(p)
    Path(p).rglob("*")
    names_of(p)
class B:
    def c(self, p):
        return list(map(open, [p]))
import shutil as sh
import fileinput
from linecache import getline
from shutil import copyfile
def d(p):
    io.FileIO(p)
    operating_system.fwalk(p)
    operating_system.stat(p)
    Path(p).stat()
    Path(p).lstat()
    sh.copy2(p, p)
    [1].copy()
'''
        self.assertEqual(scan_source(source), [
            (3, "(module)", "from os import listdir"),
            (4, "(module)", "from glob import *"),
            (9, "a", ".open"),
            (11, "a", ".open"),
            (12, "a", ".open"),
            (13, "a", ".read_bytes"),
            (14, "a", ".scandir"),
            (15, "a", ".walk"),
            (16, "a", ".rglob"),
            (20, "B.c", "open"),
            (22, "(module)", "import fileinput"),
            (23, "(module)", "from linecache import getline"),
            (24, "(module)", "from shutil import copyfile"),
            (26, "d", ".FileIO"),
            (27, "d", ".fwalk"),
            (28, "d", ".stat"),
            (29, "d", ".stat"),
            (31, "d", "shutil.copy2"),
        ])


if __name__ == "__main__":
    unittest.main()
