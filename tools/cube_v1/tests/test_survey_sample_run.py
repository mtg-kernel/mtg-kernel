"""The committed run of the Cube survey program, judged by the reader and the rebuild.

A test of the program makes the same run again. Together the two tests show that both checkers still
accept what the program writes.
"""

import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parent.parent
SAMPLE = TOOLS / "tests/fixtures/survey_run_v1"


def recorded(name):
    """A file of the sample and its digest, as the tools take them."""
    path = SAMPLE / name
    return str(path), hashlib.sha256(path.read_bytes()).hexdigest()


class SampleRunTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)

    def start(self, tool, *arguments):
        """Starts a tool as the runbook does. Returns its exit code and what it printed."""
        done = subprocess.run(
            [sys.executable, "-I", "-B", str(TOOLS / tool), *arguments],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        return done.returncode, done.stdout.decode("utf-8", "replace")

    def test_the_reader_finds_it_clean(self):
        out = self.folder / "verdict.json"
        code, printed = self.start(
            "survey_reader.py", "confirmation", "--out", str(out), "--run", *recorded("permit.json")
        )
        self.assertTrue(out.is_file(), printed)
        verdict = json.loads(out.read_bytes())
        self.assertEqual((code, verdict["reasons"]), (0, []))
        # It is a rehearsal, and some of its games stopped.
        self.assertEqual(
            [verdict[key] for key in ("result", "purpose", "eligible", "zero_stops")],
            ["clean", "rehearsal", False, False],
        )
        # Only a stopped game has a stop row to judge.
        [run] = verdict["runs"]
        for ending in ("natural", "terminal_limit"):
            self.assertGreater(run["classes"][ending], 0, ending)

    def test_the_rebuild_makes_the_same_pool_and_decks(self):
        out = self.folder / "rebuild"
        code, printed = self.start("survey_rebuild.py", *recorded("deal.json"), str(out))
        self.assertEqual(code, 0, printed)
        for name in ("pool.json", "decks.jsonl"):
            same = (out / name).read_bytes() == (SAMPLE / name).read_bytes()
            self.assertTrue(same, name)


if __name__ == "__main__":
    unittest.main()
