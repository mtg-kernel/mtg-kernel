"""Name filters belong in the guarded runner. Whole Cargo targets need no filter check."""
import re
import shlex
import unittest
from pathlib import Path

WORKFLOWS = Path(__file__).resolve().parents[3] / ".github" / "workflows"


def direct_tests(text):
    # Include continued shell commands and folded YAML run blocks.
    text = re.sub(r"\\\n\s*", " ", text)
    text = re.sub(r"(?m)run: >[-+]?\n((?: +.*\n)+?)(?= *- name:|\Z)",
                  lambda m: " ".join(m[1].split()) + "\n", text)
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            continue
        for match in re.finditer(r"\bcargo\s+(?:[^;&|]*?\s+)?test\b([^;&|]*)", line):
            yield re.sub(r"\s+2>$", "", match[1].strip())


def whole_target(arguments):
    # Only the two exact listing/build suffixes. A filter before either
    # suffix must still pass the same guard as any other Cargo command.
    arguments = arguments.removesuffix(" -- --list --format pretty --color never > limited-library-list.txt")
    arguments = arguments.removesuffix(" --message-format=json-render-diagnostics > build.jsonl")
    words = iter(shlex.split(arguments))
    for word in words:
        if word in ("-p", "--package", "--features", "--test", "--bin", "--example"):
            next(words, None)
        elif word not in ("--release", "--locked", "--lib", "--no-run", "--", "--nocapture"):
            return False
    return True


class WorkflowTests(unittest.TestCase):
    def test_name_filters_use_the_guarded_runner(self):
        for path in WORKFLOWS.glob("*.y*ml"):
            text = path.read_text(encoding="utf-8")
            calls = list(direct_tests(text))
            if path.name == "focused-tests.yml":
                # The interactive workflow checks each input against its list and the actual result.
                self.assertIn('grep -F -- "$filter" all-tests.txt', text)
                self.assertIn("if [ ! -s matched.txt ]; then", text)
                self.assertIn('exit "$refused"', text)
                self.assertIn("'^test result: .* [1-9][0-9]* passed;' focused.log", text)
                for suffix in ("--no-run", "-- --list --format terse", '-- "$filter"'):
                    calls.remove("$CARGO_ARGS $TARGET " + suffix)
            for call in calls:
                with self.subTest(path=path.name, call=call):
                    self.assertTrue(whole_target(call), "Use run_rust_lib_filters.py for named tests")

    def test_unguarded_names_are_detected_before_or_after_the_separator(self):
        for command in ("run: cargo test name", "cargo test --lib \\\n  lost::case",
                        "true && cargo test --example sample -- name", "run: >\n  cargo test --test suite\n  lost\n"):
            with self.subTest(command=command):
                (call,) = direct_tests(command)
                self.assertFalse(whole_target(call))
