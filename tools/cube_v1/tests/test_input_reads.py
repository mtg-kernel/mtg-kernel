"""PR4 round B3 (ruling 2): every input of the readers is read through the one read path.

A source scan of the Python twins of the M5 launcher, read-plan and calibration readers (read_sets.py,
deck_signal_summary.py, read_plans.py, pod_record.py): a raw read (`.read_bytes()`, `.read_text(`, `open(`)
or listing (`os.listdir(`, `.iterdir()`, `.glob(`) fails the test unless it is one of the allowed lines below,
each with its reason: the read path's own internals, and listings that read names only. Every input file is read
through pod_record.read_regular or read_sets._read_regular (_load and _sha_file included), which open it only
once its own metadata shows a regular file. The Rust scan is the launcher's b3_tests::b3_no_raw_input_read.
"""

from __future__ import annotations

from pathlib import Path
import re
import unittest

CUBE_V1 = Path(__file__).resolve().parent.parent
FILES = ("read_sets.py", "deck_signal_summary.py", "read_plans.py", "pod_record.py")
RAW = re.compile(r"\.read_bytes\(\)|\.read_text\(|(?<![\w.])open\(|os\.listdir\(|\.iterdir\(\)|\.glob\(")

# (file, a fragment naming exactly one line, reason)
ALLOWED = (
    ("pod_record.py", "    return Path(path).read_bytes()",
     "read_regular itself: the bytes, after require_regular"),
    ("read_sets.py", "    return Path(path).read_bytes()",
     "_read_regular itself: the bytes, after _regular"),
    ("deck_signal_summary.py", 'with open(path, encoding="utf-8") as handle:',
     "read_lines' text-mode read of the census games file, after pod_record.require_regular"),
    ("read_sets.py", "os.listdir(set_dir / folder)",
     "names only: plans/ or requests/ compared with the manifest's files, each read by _load and _sha_file"),
    ("read_sets.py", 'os.listdir(exec_dir / "prep")',
     "names only: prep/ compared with the receipt's outputs, each read by _sha_file and _load"),
    ("read_sets.py", "    for path in exec_dir.iterdir():",
     "names and own types: an execution's entries against its allowed names, each by lstat"),
    ("read_sets.py", "entries = list((exec_dir / folder).iterdir())",
     "names and own types: a record folder's entries, each refused unless a regular file and no link"),
    ("read_sets.py", "        names = os.listdir(set_dir)",
     "names only: _attempted_by_name, the attempts by name whatever their type"),
    ("read_sets.py", '(exec_dir / "records").glob("*")',
     "names only: records/ compared with the receipt's pods, each read by _load"),
    ("read_sets.py", "sorted(peer_run_dir.iterdir())",
     "names only: a run's sets, each opened through load_manifest"),
    ("read_sets.py", "        for p in set_dir.iterdir():",
     "names only: the D8 attempts (the Rust d8_exec_indices), each slot probed by _exec_receipt_present"),
    ("read_sets.py", "                    for p in sub.iterdir():",
     "names only: the pods a D8 attempt's records/ and timing/ hold"),
    ("read_sets.py", "            for p in sup_dir.iterdir():",
     "names only: the pods a D8 supervisor journal folder holds"),
    ("read_sets.py", "sorted(ns_dir.iterdir())",
     "names only: a namespace's runs"),
    ("read_sets.py", "sorted(run_dir.iterdir())",
     "names only: a run's sets, each opened through load_manifest"),
    ("read_sets.py", "sorted(prep_dir.parent.iterdir())",
     "names only: a run's prep-panel sets, each opened through load_manifest"),
    ("deck_signal_summary.py", "entries = list(exec_dir.iterdir())",
     "names and own types: a ring execution's entries, each refused unless a regular file and no link, "
     "after the execution slot itself is checked by lstat"),
    ("read_plans.py", "paths = sorted((args.set_dir / folder).glob(",
     "names only: the manifest builder's own plan or request files, each read by read_regular"),
)


def raw_lines() -> list[tuple[str, int, str]]:
    out = []
    for name in FILES:
        for number, line in enumerate((CUBE_V1 / name).read_text(encoding="utf-8").splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            if RAW.search(line):
                out.append((name, number, line))
    return out


class InputReadTest(unittest.TestCase):
    def test_every_raw_read_is_an_allowed_line(self):
        found = raw_lines()
        unexplained = [f"{name}:{number}: {line.strip()}" for name, number, line in found
                       if not any(name == f and fragment in line for f, fragment, _ in ALLOWED)]
        self.assertEqual(unexplained, [], "a raw read outside the one read path")

    def test_every_allowed_line_names_exactly_one_raw_read(self):
        found = raw_lines()
        for name, fragment, reason in ALLOWED:
            with self.subTest(file=name, fragment=fragment):
                self.assertTrue(reason)
                matches = [number for f, number, line in found if f == name and fragment in line]
                self.assertEqual(len(matches), 1, f"{name}: {fragment!r} names {matches}")


if __name__ == "__main__":
    unittest.main()
