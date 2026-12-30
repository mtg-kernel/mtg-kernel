"""PR4 round A4 item A: the differential mutation harness, run by the Python validators.

mtg-kernel/tests/fixtures/cube_v1/m5_mutation_cases.json (built by m5_mutation_build.py) holds fixed,
deterministic mutations of every m5_conformance_cases.json case, each with the verdict the validators must
give; the Rust validators replay the same set (examples/cube_training_launcher/a4_tests.rs). A mutation is
applied byte for byte (its result's sha256 is checked first) or as a type swap. A symlink needs the platform's
permission and a FIFO a Unix host: where one cannot be made, that mutation is skipped on both sides alike. A
FIFO also has a writer waiting on it, so a validator that opens it instead of checking its type first is caught
(and never blocks).
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import threading
import unittest

TESTS = Path(__file__).resolve().parent
sys.path.insert(0, str(TESTS))
sys.path.insert(0, str(TESTS.parent))

import m5_mutation_build as build  # noqa: E402
import test_m5_conformance as conformance  # noqa: E402


class FifoGuard:
    """A writer blocked on the FIFO at `path` until a reader opens it: the validator (a failure) or, after the
    verdict, this guard itself."""

    def __init__(self, path: Path) -> None:
        self.path = path
        self.thread = threading.Thread(target=self._write, daemon=True)
        self.thread.start()

    def _write(self) -> None:
        os.close(os.open(self.path, os.O_WRONLY))

    def opened_by_validator(self) -> bool:
        self.thread.join(0.2)
        if not self.thread.is_alive():
            return True
        os.close(os.open(self.path, os.O_RDONLY))
        self.thread.join()
        return False


class M5MutationTest(unittest.TestCase):
    def test_the_generated_set_is_the_builders(self):
        fixture = json.loads(build.OUT.read_text(encoding="utf-8"))
        raw = build.BASE.read_bytes()
        self.assertEqual(fixture["schema"], build.SCHEMA)
        self.assertEqual(fixture["base_sha256"], build.sha(raw))
        stored = [{k: v for k, v in m.items() if k != "expect"} for m in fixture["mutations"]]
        self.assertEqual(stored, build.generate(json.loads(raw)))

    def test_every_mutation_gets_its_verdict_from_the_python_validators(self):
        fixture = json.loads(build.OUT.read_text(encoding="utf-8"))
        doc = json.loads(build.BASE.read_bytes())
        cases = {case["id"]: case for case in doc["cases"]}
        failures: list[str] = []
        skipped: dict[str, int] = {}
        with tempfile.TemporaryDirectory() as tmp:
            tree = Path(tmp) / "tree"
            targets = Path(tmp) / "targets"
            targets.mkdir()
            current = None
            for mutation in fixture["mutations"]:
                case = cases[mutation["case"]]
                if current != case["id"]:
                    if tree.exists():
                        shutil.rmtree(tree)
                    tree.mkdir()
                    conformance.materialize(tree, doc, case)
                    current = case["id"]
                original = (tree / mutation["path"]).read_bytes()
                if not build.apply(tree, targets, mutation, original):
                    skipped[mutation["op"]] = skipped.get(mutation["op"], 0) + 1
                    continue
                guard = FifoGuard(tree / mutation["path"]) if mutation["op"] == "fifo" else None
                verdict = conformance.python_verdict(tree, case)
                if guard is not None and guard.opened_by_validator():
                    failures.append(f"{mutation['id']} ({mutation['case']} {mutation['path']}: "
                                    f"{mutation['label']}): a validator opened the FIFO")
                build.revert(tree, mutation, original)
                if verdict != mutation["expect"]:
                    failures.append(f"{mutation['id']} ({mutation['case']} {mutation['path']}: "
                                    f"{mutation['label']}): got {json.dumps(verdict)}, "
                                    f"want {json.dumps(mutation['expect'])}")
        self.assertEqual(failures, [], f"{len(failures)} disagreements")
        for op in skipped:
            self.assertIn(op, ("symlink", "fifo"))


if __name__ == "__main__":
    unittest.main()
