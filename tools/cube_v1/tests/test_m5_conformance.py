"""PR4 round A3 item 3: the one M5 conformance suite, run by the Python validators. Every case of
mtg-kernel/tests/fixtures/cube_v1/m5_conformance_cases.json (built by m5_conformance_build.py) is a JSON tree
with an expected verdict; the Rust validators run the same cases (examples/cube_training_launcher/
a3_tests.rs), so both give every case the same verdict: execution states and standing, acceptance (regular
files and the typed firing), M5 prep receipts in history, bindings and restarts, and calibration identities
compared as admitted values."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
REPO = CUBE_V1_DIR.parent.parent
sys.path.insert(0, str(CUBE_V1_DIR))

import deck_signal_summary as dss  # noqa: E402
import pod_record  # noqa: E402
import read_plans  # noqa: E402
import read_sets  # noqa: E402

CASES = REPO / "mtg-kernel" / "tests" / "fixtures" / "cube_v1" / "m5_conformance_cases.json"
REFUSALS = (read_sets.SetError, read_plans.PlanError, pod_record.RecordError, ValueError, KeyError, TypeError,
            IndexError, OSError)


def materialize(root: Path, doc: dict, case: dict) -> None:
    """Writes `case`'s tree under `root`: its layers in order (a file is its text or a stored blob), then its
    edits."""
    for layer in case["trees"]:
        tree = doc["trees"][layer]
        for folder in tree["dirs"]:
            (root / folder).mkdir(parents=True, exist_ok=True)
        for path, text in tree["files"].items():
            if isinstance(text, dict):
                text = doc["blobs"][text["blob"]]
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_bytes(text.encode("utf-8"))
    for edit in case["edits"]:
        path = root / edit["path"]
        if edit["op"] == "write":
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(edit["text"].encode("utf-8"))
        elif edit["op"] == "mkdir":
            path.mkdir(parents=True, exist_ok=True)
        elif edit["op"] == "remove":
            shutil.rmtree(path) if path.is_dir() else path.unlink()
        else:
            raise AssertionError(edit["op"])


def python_verdict(root: Path, case: dict) -> object:
    """The Python validators' verdict on a materialized case; any refusal is "refused"."""
    args = case["args"]
    check = case["check"]
    try:
        if check == "plan_standing":
            set_dir = root / args["set"]
            man = read_sets._load(set_dir / "manifest.json")
            states = [read_sets.m5_execution_state(set_dir, man, e) for e in (0, 1)]
            return {"states": states, "standing": read_sets.m5_read_status(set_dir, man),
                    "history": read_sets.m5_history_status(set_dir, man)}
        if check == "acceptance":
            set_dir = root / args["set"]
            man = read_sets._load(set_dir / "manifest.json")
            e = args["execution"]
            read_sets._plan_receipt(set_dir / f"exec-{e}", man, e, m5_rules=True)
            return "accepted"
        if check == "prep_history":
            set_dir = root / args["set"]
            man = read_sets.load_manifest(set_dir)
            states = [read_sets.m5_prep_execution_state(set_dir, man, e) for e in (0, 1)]
            return {"states": states, "history": read_sets.m5_history_status(set_dir, man)}
        if check == "binding":
            path = root / args["manifest"]
            spec = read_sets.M5ManifestSpec(path, hashlib.sha256(path.read_bytes()).hexdigest())
            read_sets.verify_m5_read_binding(spec, read_sets.load_manifest(root / args["set"]))
            return "bound"
        if check == "calibration":
            dss.calibration_summary(root / args["run"] / f"exec-{args['execution']}", resamples=10,
                                    admitted=args["admitted"])
            return "accepted"
    except REFUSALS:
        return "refused"
    raise AssertionError(check)


class M5ConformanceTest(unittest.TestCase):
    def test_every_case_gets_its_verdict_from_the_python_validators(self):
        doc = json.loads(CASES.read_text(encoding="utf-8"))
        self.assertEqual(doc["schema"], "mtg-kernel-m5-conformance/v1")
        self.assertEqual({case["check"] for case in doc["cases"]},
                         {"plan_standing", "acceptance", "prep_history", "binding", "calibration"})
        for case in doc["cases"]:
            with self.subTest(case["id"], about=case["about"]):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    materialize(root, doc, case)
                    self.assertEqual(python_verdict(root, case), case["expect"])


if __name__ == "__main__":
    unittest.main()
