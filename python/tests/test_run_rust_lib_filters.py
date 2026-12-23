"""A named filter must run a test in this build before the job can claim coverage."""
import io
import sys
import tempfile
import unittest
from pathlib import Path
from subprocess import CompletedProcess
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import run_rust_lib_filters as runner  # noqa: E402


class FilterTests(unittest.TestCase):
    def invoke(self, *arguments, codes=()):
        self.commands = []
        self.listings = []
        results = iter(codes)

        def run(command, **kwargs):
            if "--list" in command:
                self.listings.append(command)
                names = ["abc::manual"]
                if "--ignored" not in command:
                    names += ["abc::one", "xyz::two"]
                if command[1] != "--list":
                    names = [name for name in names if command[1] in name]
                output = "".join(f"{name}: test\n" for name in names) + f"\n{len(names)} tests, 0 benchmarks\n"
                return CompletedProcess(command, 0, output)
            self.commands.append(command)
            return CompletedProcess(command, next(results, 0))

        with patch.object(sys, "argv", ["runner", "--features", "fixtures", *arguments]), \
                patch.object(runner.subprocess, "run") as cargo:
            cargo.return_value.returncode = 0
            self.assertEqual(runner.main(), 0)
        self.cargo = cargo.call_args.args[0]
        with patch.dict(runner.os.environ, cargo.call_args.kwargs["env"], clear=True), \
                patch.object(sys, "argv", ["runner", "--run", "program"]), \
                patch.object(runner.subprocess, "run", run), patch("sys.stdout", new_callable=io.StringIO) as output:
            code = runner.main()
        self.output = output.getvalue()
        return code

    def test_one_missing_filter_stops_even_the_first_valid_filter(self):
        self.assertNotEqual(self.invoke("one", "absent"), 0)
        self.assertEqual(self.commands, [])
        self.assertIn("absent", self.output)
        self.assertIn("fixtures", self.output)

    def test_all_missing_filters_in_one_message(self):
        self.assertNotEqual(self.invoke("lost", "one", "gone"), 0)
        self.assertEqual(self.commands, [])
        self.assertRegex(self.output, r"fixtures.*lost.*gone")

    def test_shard_checks_each_filter_before_partitioning(self):
        self.assertNotEqual(self.invoke("--shard-index", "0", "--shard-count", "1", "one", "gone"), 0)
        self.assertEqual(self.commands, [])
        self.assertIn("gone", self.output)

    def test_substrings_full_names_order_and_first_failure(self):
        self.assertEqual(self.invoke("--nocapture", "yz::t", "abc::one", "abc::", codes=[7, 0, 9]), 7)
        self.assertEqual(self.commands, [["program", f, "--nocapture"] for f in ["yz::t", "abc::one", "abc::"]])
        self.assertEqual(len(self.listings), 2)
        self.assertEqual(sum("--ignored" in command for command in self.listings), 1)

    def test_ignored_only_filter_is_not_coverage(self):
        for args in ([], ["--shard-index", "0", "--shard-count", "1", "--skip-ignored"]):
            with self.subTest(args=args):
                self.assertNotEqual(self.invoke(*args, "one", "manual"), 0)
                self.assertEqual(self.commands, [])
                self.assertRegex(self.output, "ignored.*manual")

    def test_shard_deduplicates_the_union_and_skips_ignored(self):
        self.assertEqual(self.invoke("--shard-index", "0", "--shard-count", "1", "--skip-ignored",
                                     "one", "abc::", "two"), 0)
        self.assertEqual(self.commands, [["program", "--exact", "abc::one", "xyz::two"]])
        self.assertEqual(len(self.listings), 2)

    def test_example_uses_the_same_guard_on_its_own_binary(self):
        self.assertNotEqual(self.invoke("--example", "sample", "absent"), 0)
        self.assertEqual(self.cargo[-2:], ["--example", "sample"])
        self.assertNotIn("--lib", self.cargo)
        self.assertEqual(self.commands, [])

    def test_integration_filters_use_the_suite_binary_and_reject_missing_or_ignored_names(self):
        for name in ("absent", "manual"):
            with self.subTest(name=name):
                self.assertNotEqual(self.invoke("--test", "eternal_integration", "one", name), 0)
                self.assertEqual(self.cargo[-2:], ["--test", "eternal_integration"])
                self.assertNotIn("--lib", self.cargo)
                self.assertEqual(self.commands, [])
        self.assertEqual(self.invoke("--test", "eternal_integration", "one", "two"), 0)
        self.assertEqual(self.commands, [["program", "one"], ["program", "two"]])

    def test_windows_only_filters_join_the_same_call_on_windows(self):
        for platform in ("win32", "linux"):
            with self.subTest(platform=platform), patch.object(sys, "platform", platform):
                self.assertEqual(self.invoke("--lib", "one", "--windows-only", "two"), 0)
                self.assertEqual(self.commands, [["program", "one"]] + [["program", "two"]] * (platform == "win32"))

    def test_limited_shards_subtract_only_filters_run_on_this_platform(self):
        with tempfile.TemporaryDirectory() as directory:
            workflow = Path(directory) / "ci.yml"
            workflow.write_text(
                "run_rust_lib_filters.py --features limited-fdn-fixtures common --windows-only win\n"
                "run_rust_lib_filters.py --features limited-fdn-fixtures --example sample other\n"
                "run_rust_lib_filters.py --features limited-fdn-fixtures --test suite integration\n"
            )
            for platform, expected in (("linux", ["common"]), ("win32", ["common", "win"])):
                with self.subTest(platform=platform), patch.object(sys, "platform", platform):
                    self.assertEqual(runner.workflow_limited_filters(workflow), expected)
