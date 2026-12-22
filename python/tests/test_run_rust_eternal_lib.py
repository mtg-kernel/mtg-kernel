"""The Eternal library inventory is independent of the named filters' coverage claims."""

import io
import json
from pathlib import Path
from subprocess import CompletedProcess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import run_rust_eternal_lib as eternal  # noqa: E402
import run_rust_lib_filters as runner  # noqa: E402


class EternalLibraryTests(unittest.TestCase):
    def setUp(self):
        self.names = {"common", "limited", "card_def::named", "new::case", "broken"}
        self.other = {"common", "limited"}
        self.known = {"broken": "The assertion fails in this catalog."}
        self.filters = eternal.workflow_filters(eternal.WORKFLOW, "Linux")
        self.listed = {"listed": sorted(self.names | {"manual"}), "ignored": ["manual"]}

    def test_unknown_case_runs_once_outside_other_builds_and_overlapping_filters(self):
        self.assertEqual(eternal.selection(self.names, self.other, self.filters | {"named"}, self.known),
                         ["new::case"])

    def test_stale_even_if_now_covered_elsewhere(self):
        for stale in ("removed", "common", "card_def::named"):
            with self.subTest(name=stale), self.assertRaisesRegex(ValueError, "Stale"):
                eternal.selection(self.names, self.other, self.filters, {stale: "was broken"})

    def test_no_blank_reasons_or_empty_selection(self):
        with self.assertRaisesRegex(ValueError, "reason"):
            eternal.selection(self.names, self.other, self.filters, {"broken": "  "})
        with self.assertRaisesRegex(ValueError, "Empty"):
            eternal.selection(self.names - {"new::case"}, self.other, self.filters, self.known)

    def test_workflow_respects_system_and_multiline_calls(self):
        windows = eternal.workflow_filters(eternal.WORKFLOW, "Windows")
        self.assertEqual(self.filters - windows, {"infoset_v1::", "flat_v9_reads_cube_shroud_and_the_extra_turn_schedule"})
        self.assertIn("infoset_v1::fixtures::l8_bound_copies_", windows - self.filters)
        self.assertIn("engine::t17_r15_c2_tests::eternal::", self.filters & windows)
        self.assertNotIn("issue1342_by_name", self.filters)
        self.assertFalse(any("$" in word or word.startswith("-") for word in self.filters | windows))

    def test_inventory_requires_actual_results_in_both_parts(self):
        named = {"card_def::named"}
        extra = ["new::case"]
        eternal.check(self.listed, self.other, named, extra, self.known, "Linux")
        for old, new in [(set(), extra), (named, []), (named, extra * 2), (named | set(extra), extra),
                         (named, extra + ["manual"]), (named, extra + ["common"])]:
            with self.subTest(named=old, extra=new), self.assertRaises(ValueError):
                eternal.check(self.listed, self.other, old, new, self.known, "Linux")

    def test_inventory_rejects_a_new_test_that_ran_nowhere(self):
        self.listed["listed"].append("unplanned::test")
        with self.assertRaisesRegex(ValueError, "ran nowhere.*unplanned"):
            eternal.check(self.listed, self.other, {"card_def::named"}, ["new::case"], self.known, "Linux")

    def test_shared_binary_runs_in_the_package_without_calling_cargo(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / "executable"
            binary.touch()
            with patch.dict(runner.os.environ, {"MTG_CI_ETERNAL_BINARY": str(binary)}), \
                    patch.object(sys, "argv", ["runner", "--features", "eternal-fixtures", "named"]), \
                    patch.object(runner.subprocess, "run", return_value=CompletedProcess([], 0)) as run:
                self.assertEqual(runner.main(), 0)
                self.assertEqual(run.call_count, 1)
                self.assertEqual(run.call_args.args[0][-2:], ["--run", str(binary.resolve())])
                self.assertEqual(run.call_args.kwargs["cwd"], runner.REPO_ROOT / "mtg-kernel")

    def test_receipt_uses_libtest_results_and_preserves_output_and_timeout(self):
        data = b"test good ... ok\ntest manual ... ignored\ntest expected - should panic ... ok\n"
        with tempfile.TemporaryDirectory() as directory, patch.object(runner, "REPO_ROOT", Path(directory)), \
                patch.object(runner.subprocess, "run", return_value=CompletedProcess([], 0, data)) as run, \
                patch.object(sys, "stdout", io.TextIOWrapper(io.BytesIO())) as out:
            runner.run_recorded_filter(["binary", "test"], 37)
            self.assertEqual(run.call_args.kwargs["timeout"], 37)
            self.assertEqual(out.buffer.getvalue(), data)
            self.assertEqual((Path(directory) / "executed.txt").read_text().splitlines(), ["good", "expected"])

    def test_existing_named_checks_remain_required_even_when_the_default_job_runs_them(self):
        with self.assertRaisesRegex(ValueError, "missing"):
            eternal.check(self.listed, self.other | {"card_def::named"}, set(), ["new::case"], self.known, "Linux")

    def test_known_failure_must_actually_fail_not_crash_or_disappear(self):
        failed = b"test broken ... FAILED\n" + b"test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured"
        with patch.object(eternal, "run_recorded_filter", return_value=CompletedProcess([], 101, failed)) as run:
            eternal.check_known_failures(self.known)
            run.assert_called_once_with([str(eternal.BINARY), "--exact", "broken"], 1800)
        for code, output in [(101, b""), (1, failed), (0, b"running 0 tests"), (101, failed.replace(b"broken", b"x"))]:
            with self.subTest(code=code), patch.object(eternal, "run_recorded_filter",
                                                       return_value=CompletedProcess([], code, output)), \
                    self.assertRaisesRegex(ValueError, "one reported test failure"):
                eternal.check_known_failures(self.known)

    def test_passing_known_failure_requests_removal(self):
        result = CompletedProcess([], 0, b"test broken ... ok\n")
        with patch.object(eternal, "run_recorded_filter", return_value=result), \
                self.assertRaisesRegex(ValueError, r"pass now.*Remove.*rust_eternal_only_known_failures.json.*broken"):
            eternal.check_known_failures(self.known)

    def test_partial_retry_takes_each_parts_latest_attempt(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(eternal, "KNOWN", Path(directory) / "known"):
            root = Path(directory)
            eternal.KNOWN.write_text(json.dumps(self.known))
            for name, contents in {
                "build-1": {"listed.json": json.dumps(self.listed)},
                "eternal-1": {"executed.txt": "card_def::named\n"},
                "eternal-infoset-2": {"executed.txt": "stale\n"},
                "eternal-infoset-10": {"executed.txt": "card_def::named\n"},
                "eternal-rest-3": {"executed.txt": "new::case\n", "other.json": json.dumps(sorted(self.other))},
            }.items():
                part = root / ("record-" + name)
                part.mkdir()
                for file, data in contents.items():
                    (part / file).write_text(data)
            eternal.inventory(root, "Linux")
            (root / "record-eternal-rest-3" / "executed.txt").write_text("")
            with self.assertRaisesRegex(ValueError, "ran nowhere"):
                eternal.inventory(root, "Linux")
