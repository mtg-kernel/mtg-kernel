"""PR4 round A3 item 3: the one M5 conformance suite, run by the Python validators. Every case of
mtg-kernel/tests/fixtures/cube_v1/m5_conformance_cases.json (built by m5_conformance_build.py) is a JSON tree
with an expected verdict; the Rust validators run the same cases (examples/cube_training_launcher/
a3_tests.rs), so both give every case the same verdict: execution states and standing, acceptance (regular
files and the typed firing), M5 prep receipts in history, bindings and restarts, and calibration identities
compared as admitted values."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
REPO = CUBE_V1_DIR.parent.parent
sys.path.insert(0, str(CUBE_V1_DIR))

import deal  # noqa: E402
import deck_signal_summary as dss  # noqa: E402
import pod_record  # noqa: E402
import read_plans  # noqa: E402
import read_sets  # noqa: E402

CASES = REPO / "mtg-kernel" / "tests" / "fixtures" / "cube_v1" / "m5_conformance_cases.json"
REFUSALS = (read_sets.SetError, read_plans.PlanError, pod_record.RecordError, ValueError, KeyError, TypeError,
            IndexError, OSError)


def materialize(root: Path, doc: dict, case: dict) -> bool:
    """Writes `case`'s tree under `root`: its layers in order (a file is its text or a stored blob), then its
    edits; False when a link edit cannot be made here (PR4 round B4: a Windows desktop without the link
    privilege), and the case is skipped, as the Rust runner skips it."""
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
        elif edit["op"] == "rename":
            path.rename(root / edit["to"])
        elif edit["op"] == "symlink":
            path.parent.mkdir(parents=True, exist_ok=True)
            try:
                os.symlink(edit["target"], path, target_is_directory=True)
            except (OSError, NotImplementedError):
                return False
        else:
            raise AssertionError(edit["op"])
    return True


def python_verdict(root: Path, case: dict) -> object:
    """The Python validators' verdict on a materialized case; any refusal is "refused"."""
    args = case["args"]
    check = case["check"]
    try:
        # PR4 round A4 item A: a set manifest is read as the Rust readers read it (read_set_manifest), whole
        # and validated, never as bare JSON.
        if check == "plan_standing":
            set_dir = root / args["set"]
            man = read_sets.load_manifest(set_dir)
            states = [read_sets.m5_execution_state(set_dir, man, e) for e in (0, 1)]
            return {"states": states, "standing": read_sets.m5_read_status(set_dir, man),
                    "history": read_sets.m5_history_status(set_dir, man)}
        if check == "acceptance":
            set_dir = root / args["set"]
            man = read_sets.load_manifest(set_dir)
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
        if check == "prep_accept":
            # PR4 round A4 item A: a prep set's accepted execution, its results checked against their
            # requests (the Rust accept_prep_execution).
            accepted = read_sets.accept_prep_set(root / args["set"])
            return {"execution": accepted["execution"],
                    "outputs": {str(unit): sha for unit, (_, sha) in sorted(accepted["outputs"].items())}}
        if check == "d8_started":
            # PR4 round B4: the units started in any execution of a set (the Rust d8_started_units_of).
            set_dir = root / args["set"]
            return {"started": sorted(read_sets.d8_started_units(set_dir, read_sets.load_manifest(set_dir)))}
        if check == "panel_draft":
            # PR4 round A4 item B: one unit's dose panel entry from its accepted prep result and the dealer's
            # documents, compared by the digest of its canonical bytes (the Rust dose_panel_draft_entry).
            set_dir = root / args["set"]
            man = read_sets.load_manifest(set_dir)
            accepted = read_sets.accept_prep_set(set_dir, man)
            unit = args["unit"]
            pools = accepted["outputs"][unit][0]["draft"]["pools"]
            pool_state = deal.validate_pool(read_sets._load(root / args["pool"]))
            constants = read_plans.deal_constants(read_sets._load(root / args["constants"]))
            ns, run = man["namespace"], man["run"]
            dealt = read_plans.dealt_decks("dose", ns, unit, pools, None, pool_state, constants, run=run)
            games, _ = read_plans.dealer_games("dose", ns, unit, run=run)
            entry = {"unit": unit, "seeds": read_plans.plan_seeds("dose", ns, unit, run=run),
                     "pools": [list(p) for p in pools], "opponents": [dealt[k] for k in sorted(dealt)],
                     "games": games, "built": None}
            return {"sha256": hashlib.sha256(read_plans.serialize(entry).encode("utf-8")).hexdigest()}
    except REFUSALS:
        return "refused"
    raise AssertionError(check)


class M5ConformanceTest(unittest.TestCase):
    def test_every_case_gets_its_verdict_from_the_python_validators(self):
        doc = json.loads(CASES.read_text(encoding="utf-8"))
        self.assertEqual(doc["schema"], "mtg-kernel-m5-conformance/v1")
        self.assertEqual({case["check"] for case in doc["cases"]},
                         {"plan_standing", "acceptance", "prep_history", "binding", "calibration",
                          "prep_accept", "panel_draft", "d8_started"})
        for case in doc["cases"]:
            with self.subTest(case["id"], about=case["about"]):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    if not materialize(root, doc, case):
                        self.skipTest(f"{case['id']}: no link can be made here")
                    self.assertEqual(python_verdict(root, case), case["expect"])


if __name__ == "__main__":
    unittest.main()
