"""Exercise the reducer with archived counters and synthetic pass combinations."""

import hashlib
import importlib.util
import json
import shutil
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parents[1] / "tools" / "engine_ir_report.py"
SPEC = importlib.util.spec_from_file_location("engine_ir_report", TOOL)
engine_ir_report = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(engine_ir_report)

RECEIPTS = Path(__file__).resolve().parents[2] / "docs" / "receipts"


class EngineIrReportTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.original = json.loads((RECEIPTS / "engine_ir_pauper_windows.json").read_text())
        typed = json.loads((RECEIPTS / "engine_ir_pauper_v4_windows.json").read_text())
        self.make_passes(typed)

    def make_passes(self, source):
        for mode in ("raw", "collector"):
            key = "audit" if mode == "raw" else "trajectory_sha256"
            for games in (1, 4):
                row = source[mode][str(games)]
                for binary in ("clean", "meter"):
                    for audit in (0, 1):
                        path = self.directory / f"{binary}-{mode}-{games}-{audit}.json"
                        trace = self.original["audit"][mode][:games] if audit else []
                        result = {**row["result"], key: trace}
                        metrics = row["metrics"] if binary == "meter" else None
                        path.write_text(json.dumps({**row, "result": result, "metrics": metrics}))

    def edit(self, filename, change):
        path = self.directory / filename
        row = json.loads(path.read_text())
        change(row)
        path.write_text(json.dumps(row))

    def test_typed_and_original_coverage(self):
        typed = engine_ir_report.reduce(self.directory, require_v4_observations=True)
        self.assertEqual(typed["collector"]["regions"]["observation"][4], 457)
        self.make_passes(self.original["raw_counts_and_scopes"])
        old = engine_ir_report.reduce(self.directory)
        self.assertEqual(old["raw"]["work"], typed["raw"]["work"])
        self.assertEqual(old["collector"]["audit"], typed["collector"]["audit"])
        with self.assertRaisesRegex(ValueError, "observation"):
            engine_ir_report.reduce(self.directory, require_v4_observations=True)

    def test_clean_audit_cannot_stand_in_for_meter(self):
        shutil.copyfile(self.directory / "clean-raw-4-1.json", self.directory / "meter-raw-4-1.json")
        with self.assertRaisesRegex(ValueError, "allocation"):
            engine_ir_report.reduce(self.directory)

    def test_meter_cannot_stand_in_for_clean(self):
        shutil.copyfile(self.directory / "meter-collector-1-0.json", self.directory / "clean-collector-1-0.json")
        with self.assertRaisesRegex(ValueError, "instrumentation"):
            engine_ir_report.reduce(self.directory)

    def test_cost_pass_must_have_empty_trace(self):
        shutil.copyfile(self.directory / "meter-raw-1-1.json", self.directory / "meter-raw-1-0.json")
        with self.assertRaisesRegex(ValueError, "audit pass"):
            engine_ir_report.reduce(self.directory)

    def test_equal_observation_deficits_do_not_cancel(self):
        def miss_one(row):
            row["metrics"]["attribution"]["collector_regions"][4][4] -= 1

        for games in (1, 4):
            self.edit(f"meter-collector-{games}-0.json", miss_one)
        with self.assertRaisesRegex(ValueError, "observation"):
            engine_ir_report.reduce(self.directory, require_v4_observations=True)

    def test_each_meter_audit_needs_coverage(self):
        def miss_step(row):
            row["metrics"]["attribution"]["collector_regions"][1][4] -= 1

        self.edit("meter-collector-4-1.json", miss_step)
        with self.assertRaisesRegex(ValueError, "step"):
            engine_ir_report.reduce(self.directory)

    def test_two_empty_audits_cannot_agree(self):
        def empty(row):
            row["result"]["audit"] = [None] * row["result"]["games"]

        for binary in ("clean", "meter"):
            for games in (1, 4):
                self.edit(f"{binary}-raw-{games}-1.json", empty)
        with self.assertRaisesRegex(ValueError, "raw trace"):
            engine_ir_report.reduce(self.directory)

    def test_collector_digests_must_be_present_and_match(self):
        def replace(row):
            row["result"]["trajectory_sha256"][-1] = "0" * 64

        self.edit("meter-collector-4-1.json", replace)
        with self.assertRaisesRegex(ValueError, "parity"):
            engine_ir_report.reduce(self.directory)

        def clear(row):
            row["result"]["trajectory_sha256"] = [""] * row["result"]["games"]

        for binary in ("clean", "meter"):
            self.edit(f"{binary}-collector-1-1.json", clear)
        with self.assertRaisesRegex(ValueError, "collector trace"):
            engine_ir_report.reduce(self.directory)

    def test_forced_suffix_cannot_exceed_posed_suffix(self):
        for binary in ("clean", "meter"):
            for audit in (0, 1):
                self.edit(f"{binary}-raw-1-{audit}.json",
                          lambda row: row["result"].update(forced=0))
                self.edit(f"{binary}-raw-4-{audit}.json",
                          lambda row: row["result"].update(forced=row["result"]["posed"]))
        with self.assertRaisesRegex(ValueError, "incremental raw"):
            engine_ir_report.reduce(self.directory)

    def test_collector_suffix_cannot_be_negative(self):
        def reduce_work(row):
            row["result"]["substeps"] = 1
            if row["metrics"]:
                for region in row["metrics"]["attribution"]["collector_regions"]:
                    region[4] = 1

        for binary in ("clean", "meter"):
            for audit in (0, 1):
                self.edit(f"{binary}-collector-4-{audit}.json", reduce_work)
        with self.assertRaisesRegex(ValueError, "incremental collector"):
            engine_ir_report.reduce(self.directory)

    def callgrind_fixture(self):
        clean = self.directory / "clean"
        clean.write_bytes(b"fixture")
        files = [clean]
        for games in (1, 4):
            profile = self.directory / f"callgrind.raw.{games}"
            profile.write_text(f"events: Ir\nsummary: {games * 123}\n")
            stdout = self.directory / f"callgrind.raw.{games}.json"
            shutil.copyfile(self.directory / f"clean-raw-{games}-0.json", stdout)
            files.extend([profile, stdout])

        def pin():
            (self.directory / "callgrind.sha256").write_text("".join(
                f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n"
                for path in files
            ))

        pin()
        return pin

    def test_callgrind_must_use_clean_cost_pass_even_with_matching_pins(self):
        pin = self.callgrind_fixture()
        self.assertEqual(engine_ir_report.reduce(self.directory)["raw"]["Ir"]["per_game"], 123)
        shutil.copyfile(self.directory / "meter-raw-4-0.json", self.directory / "callgrind.raw.4.json")
        pin()
        with self.assertRaisesRegex(ValueError, "instrumentation"):
            engine_ir_report.reduce(self.directory)

    def test_callgrind_requires_positive_increasing_counts_after_repinning(self):
        pin = self.callgrind_fixture()
        profile = self.directory / "callgrind.raw.1"
        for value, message in [("0", "positive"), ("-1", "positive"),
                               ("492", "more instructions"), ("493", "more instructions")]:
            with self.subTest(summary=value):
                profile.write_text(f"events: Ir\nsummary: {value}\n")
                pin()
                with self.assertRaisesRegex(ValueError, message):
                    engine_ir_report.reduce(self.directory)

    def test_callgrind_ir_must_have_one_unambiguous_column(self):
        pin = self.callgrind_fixture()
        profile = self.directory / "callgrind.raw.1"
        profile.write_text("events: Dr Ir\nsummary: 0 123\n")
        pin()
        self.assertEqual(engine_ir_report.reduce(self.directory)["raw"]["Ir"]["N"], 123)
        for events in ("Ir Ir", "Ir"):
            with self.subTest(events=events):
                profile.write_text(f"events: {events}\nsummary: 123 456\n")
                pin()
                with self.assertRaisesRegex(ValueError, "ambiguous"):
                    engine_ir_report.reduce(self.directory)
