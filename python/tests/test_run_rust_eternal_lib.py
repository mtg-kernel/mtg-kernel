"""The Eternal library inventory is independent of the named filters' coverage claims."""

import io
import json
from pathlib import Path
from subprocess import CompletedProcess, TimeoutExpired
import sys
import tempfile
import threading
import time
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
                         (["new::case"], set()))

    def test_stale_even_if_now_covered_elsewhere(self):
        for stale in ("removed", "common", "card_def::named"):
            with self.subTest(name=stale), self.assertRaisesRegex(ValueError, "Stale"):
                eternal.check(self.listed, self.other, {"card_def::named"}, ["new::case"],
                              {**self.known, stale: "was broken"}, "Linux")

    def test_no_blank_reasons_or_empty_selection(self):
        with self.assertRaisesRegex(ValueError, "reason"):
            eternal.selection(self.names, self.other, self.filters, {"broken": "  "})
        with self.assertRaisesRegex(ValueError, "Empty"):
            eternal.check({"listed": sorted(self.names - {"new::case"}), "ignored": []},
                          self.other, {"card_def::named"}, [], self.known, "Linux")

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

    def test_receipt_streams_each_line_and_records_only_passes(self):
        data = b"test good ... ok\nprogress\ntest manual ... ignored\ntest expected - should panic ... ok\n"

        def lines():
            seen = b""
            for raw in data.splitlines(keepends=True):
                yield raw
                seen += raw
                self.assertEqual(out.buffer.getvalue(), seen)

        with tempfile.TemporaryDirectory() as directory, patch.object(runner, "REPO_ROOT", Path(directory)), \
                patch.object(runner.subprocess, "Popen") as spawn, \
                patch.object(sys, "stdout", io.TextIOWrapper(io.BytesIO())) as out:
            child = spawn.return_value
            child.stdout.__enter__.return_value, child.returncode = lines(), 0
            runner.run_recorded_filter(["binary", "test"], 37)
            self.assertEqual(spawn.call_args.kwargs["cwd"], Path(directory) / "mtg-kernel")
            self.assertEqual((Path(directory) / "executed.txt").read_text().splitlines(), ["good", "expected"])

    def test_timeout_interrupts_a_silent_reader_and_never_publishes_a_partial_record(self):
        killed = threading.Event()

        def stalled():
            yield b"test one ... ok\n"
            self.assertTrue(killed.wait(2))

        with tempfile.TemporaryDirectory() as directory, patch.object(runner, "REPO_ROOT", Path(directory)), \
                patch.object(runner.subprocess, "Popen") as spawn, \
                patch.object(sys, "stdout", io.TextIOWrapper(io.BytesIO())) as out:
            child = spawn.return_value
            child.stdout.__enter__.return_value = stalled()
            child.kill.side_effect = killed.set
            child.wait.side_effect = [TimeoutExpired(["binary"], 0.01), 0]
            with self.assertRaises(TimeoutExpired):
                runner.run_recorded_filter(["binary"], 0.01)
            self.assertEqual(out.buffer.getvalue(), b"test one ... ok\n")
            child.kill.assert_called_once()
            self.assertEqual(child.wait.call_args_list[0].kwargs, {"timeout": 0.01})
            self.assertFalse((Path(directory) / "executed.txt").exists())

    def run_with_helper(self, hang):
        # Keep stdout open well beyond both the child deadline and the drain
        # grace period. The helper must not keep the temp directory in use.
        program = """
import subprocess, sys, time
print("test observed ... ok", flush=True)
subprocess.Popen([sys.executable, "-B", "-c", "import time; time.sleep(6)"],
                 cwd=sys.argv[1], stdout=sys.stdout, stderr=subprocess.DEVNULL)
if sys.argv[2] == "hang":
    time.sleep(7)
"""
        command = [sys.executable, "-B", "-c", program, str(Path.cwd()), "hang" if hang else "exit"]
        with tempfile.TemporaryDirectory() as directory, patch.object(runner, "REPO_ROOT", Path(directory)), \
                patch.object(runner, "OUTPUT_DRAIN_SECONDS", 0.25), \
                patch.object(sys, "stdout", io.TextIOWrapper(io.BytesIO())) as out:
            (Path(directory) / "mtg-kernel").mkdir()
            record = Path(directory) / "executed.txt"
            start = time.monotonic()
            if hang:
                with self.assertRaises(TimeoutExpired):
                    runner.run_recorded_filter(command, 2)
                self.assertFalse(record.exists())
            else:
                result = runner.run_recorded_filter(command, 2)
                self.assertEqual(result.returncode, 0)
                self.assertEqual(record.read_text().splitlines(), ["observed"])
            self.assertLess(time.monotonic() - start, 5)
            self.assertIn(b"test observed ... ok", out.buffer.getvalue())

    def test_hung_program_with_helper_holding_stdout_times_out(self):
        self.run_with_helper(hang=True)

    def test_finished_program_does_not_wait_for_helpers_stdout(self):
        self.run_with_helper(hang=False)

    def test_log_write_failure_kills_the_program_without_publishing(self):
        command = [sys.executable, "-B", "-c", "import time; print('test a ... ok', flush=True); time.sleep(7)"]
        with tempfile.TemporaryDirectory() as directory, patch.object(runner, "REPO_ROOT", Path(directory)), \
                patch.object(sys, "stdout") as log:
            (Path(directory) / "mtg-kernel").mkdir()
            log.buffer.write.side_effect = OSError("log unavailable")
            start = time.monotonic()
            with self.assertRaisesRegex(OSError, "log unavailable"):
                runner.run_recorded_filter(command, 2)
            self.assertLess(time.monotonic() - start, 5)
            self.assertFalse((Path(directory) / "executed.txt").exists())

    def test_limited_exceptions_must_run_under_eternal(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(eternal, "KNOWN_FAILURES_PATH", Path(directory) / "skips.json"), \
                patch.object(eternal, "read_default_library_list", return_value=["common"]):
            limited = Path(directory) / "list"
            limited.write_text("limited: test\nnew::case: test\ncommon: test\n\n3 tests, 0 benchmarks\n")
            eternal.KNOWN_FAILURES_PATH.write_text(json.dumps({"cases": ["new::case"]}))
            other = eternal.covered_elsewhere(Path(directory) / "default", limited)
            self.assertEqual(other, self.other)
            self.assertEqual(eternal.selection(self.names, other, self.filters, self.known), (["new::case"], set()))
            with self.assertRaisesRegex(ValueError, "ran nowhere.*new::case"):
                eternal.check(self.listed, other, {"card_def::named"}, [], self.known, "Linux")

    def test_all_batches_and_expected_failures_run_after_failure_and_timeout(self):
        results = [CompletedProcess([], 101, b"test first ... FAILED\n"), TimeoutExpired([], 1800),
                   CompletedProcess([], 0, b"test third ... ok\n"), CompletedProcess([], 1, b""),
                   CompletedProcess([], 0, b"test repaired ... ok\n")]
        limit = eternal.command_length([str(eternal.BINARY), "--exact", "second"])
        with patch.object(eternal, "MAX_COMMAND", limit), \
                patch.object(eternal, "run_recorded_filter", side_effect=results) as run, \
                self.assertRaises(ValueError) as error:
            eternal.run_selected(["first", "second", "third"], {**self.known, "repaired": "was broken"}, set())
        self.assertEqual([call.args[0][2:] for call in run.call_args_list],
                         [["first"], ["second"], ["third"], ["broken"], ["repaired"]])
        for marker in ("first", "second", "timed out", "broken", "repaired", "pass now"):
            self.assertIn(marker, str(error.exception))
        self.assertNotIn("third", str(error.exception))

    def test_stale_entry_does_not_hide_batch_failures_or_other_known_failures(self):
        known = {"removed": "old", **self.known}
        cases = {f"case{i:02}" for i in range(25)}
        failed = "".join(f"test {name} ... FAILED\n" for name in sorted(cases)).encode()
        results = [CompletedProcess([], 101, failed), CompletedProcess([], 0, b"test broken ... ok\n")]
        selected, stale = eternal.selection(cases | {"broken"}, set(), self.filters, known)
        with patch.object(eternal, "run_recorded_filter", side_effect=results) as run, \
                self.assertRaises(ValueError) as error:
            eternal.run_selected(selected, known, stale)
        self.assertEqual([call.args[0][2:] for call in run.call_args_list], [sorted(cases), ["broken"]])
        for marker in ("Stale", "removed", "failed tests (25)", "case19", "pass now", "broken"):
            self.assertIn(marker, str(error.exception))
        self.assertNotIn("case20", str(error.exception))

    def test_inventory_names_and_limits_each_discrepancy(self):
        extras = ["new::case"] * 2 + [f"wrong{i:02}" for i in range(25)]
        with self.assertRaises(ValueError) as error:
            eternal.check(self.listed, self.other, {"wrong_named"}, extras, self.known, "Linux")
        message = str(error.exception)
        for marker in ("missing named (1): ['card_def::named']", "unexpected named (1): ['wrong_named']",
                       "duplicate (1): ['new::case']", "unexpected extra (25)", "wrong19"):
            self.assertIn(marker, message)
        self.assertNotIn("wrong20", message)

    def test_expired_record_or_missing_file_requests_full_rerun(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with self.assertRaisesRegex(ValueError, "build record.*Re-run all jobs"):
                eternal.inventory(root, "Linux")
            (root / "record-build-1").mkdir()
            with self.assertRaisesRegex(ValueError, "listed.json.*Re-run all jobs"):
                eternal.inventory(root, "Linux")

    def test_existing_named_checks_remain_required_even_when_the_default_job_runs_them(self):
        with self.assertRaisesRegex(ValueError, "missing"):
            eternal.check(self.listed, self.other | {"card_def::named"}, set(), ["new::case"], self.known, "Linux")

    def test_known_failure_must_actually_fail_not_crash_or_disappear(self):
        failed = b"test broken ... FAILED\n" + b"test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured"
        regular = CompletedProcess([], 0, b"test regular ... ok\n")
        with patch.object(eternal, "run_recorded_filter", side_effect=[regular, CompletedProcess([], 101, failed)]) as run:
            eternal.run_selected(["regular"], self.known, set())
            run.assert_called_with([str(eternal.BINARY), "--exact", "broken"], 1800)
        for code, output in [(101, b""), (1, failed), (0, b"running 0 tests"), (101, failed.replace(b"broken", b"x"))]:
            with self.subTest(code=code), patch.object(eternal, "run_recorded_filter",
                                                       side_effect=[regular, CompletedProcess([], code, output)]), \
                    self.assertRaisesRegex(ValueError, "one reported test failure"):
                eternal.run_selected(["regular"], self.known, set())

    def test_passing_known_failure_requests_removal(self):
        result = CompletedProcess([], 0, b"test broken ... ok\n")
        with patch.object(eternal, "run_recorded_filter", side_effect=[CompletedProcess([], 0, b""), result]), \
                self.assertRaisesRegex(ValueError, r"pass now.*Remove.*rust_eternal_only_known_failures.json.*broken"):
            eternal.run_selected(["regular"], self.known, set())

    def test_partial_retry_takes_each_parts_latest_attempt(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(eternal, "KNOWN", Path(directory) / "known"):
            root = Path(directory)
            eternal.KNOWN.write_text(json.dumps(self.known))
            self.listed["listed"].append("cube_training_driver_v1::named")
            for name, contents in {
                "build-1": {"listed.json": json.dumps(self.listed)},
                "eternal-2": {"executed.txt": "stale\n"},
                "eternal-10": {"executed.txt": "card_def::named\n"},
                "eternal-cube-1": {"executed.txt": "cube_training_driver_v1::named\n"},
                "eternal-rest-3": {"extra.txt": "new::case\n", "other.json": json.dumps(sorted(self.other))},
            }.items():
                part = root / ("record-" + name)
                part.mkdir()
                for file, data in contents.items():
                    (part / file).write_text(data)
            eternal.inventory(root, "Windows")
            (root / "record-eternal-cube-1" / "executed.txt").write_text("")
            with self.assertRaisesRegex(ValueError, "missing named.*cube_training_driver_v1::named"):
                eternal.inventory(root, "Windows")
            (root / "record-eternal-rest-3" / "extra.txt").write_text("")
            with self.assertRaisesRegex(ValueError, "ran nowhere"):
                eternal.inventory(root, "Windows")

    def test_linux_infoset_record_is_named_and_may_overlap_catalog(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(eternal, "KNOWN", Path(directory) / "known"):
            root = Path(directory)
            eternal.KNOWN.write_text(json.dumps(self.known))
            build, catalog, cube, rest = [root / f"record-{group}-1"
                                          for group in ("build", "eternal", "eternal-cube", "eternal-rest")]
            for part in (build, catalog, cube, rest):
                part.mkdir()
            (cube / "executed.txt").write_text("")
            shared = "infoset_v1::tests::continuation_tests::overlap"
            self.listed["listed"].extend([shared, "infoset_v1::only"])
            (build / "listed.json").write_text(json.dumps(self.listed))
            (catalog / "executed.txt").write_text(f"card_def::named\n{shared}\n")
            (rest / "other.json").write_text(json.dumps(sorted(self.other)))
            (rest / "extra.txt").write_text("new::case\n")
            with self.assertRaisesRegex(ValueError, "executed.txt.*Re-run all jobs"):
                eternal.inventory(root, "Linux")
            (rest / "executed.txt").write_text(f"{shared}\n")
            with self.assertRaisesRegex(ValueError, "missing named.*infoset_v1::only"):
                eternal.inventory(root, "Linux")
            (rest / "executed.txt").write_text(f"{shared}\ninfoset_v1::only\n")
            eternal.inventory(root, "Linux")
            (rest / "extra.txt").write_text("new::case\ninfoset_v1::only\n")
            with self.assertRaisesRegex(ValueError, "duplicate.*infoset_v1::only"):
                eternal.inventory(root, "Linux")
