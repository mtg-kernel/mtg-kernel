"""Every job that can compile on Windows gives the compiler the faster heap first (.github/actions/windows-compiler-heap)."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"
ACTION = ROOT / ".github" / "actions" / "windows-compiler-heap" / "action.yml"


def windows_jobs():
    """{job id: [its steps]} of the jobs that name a Windows runner. A job that takes over another job's steps
    (steps: *name) is left out: it runs what that job lists."""
    text = WORKFLOW.read_text(encoding="utf-8")
    parts = re.split(r"^  ([a-z][a-z0-9-]*):\n", text[text.index("\njobs:\n"):], flags=re.MULTILINE)
    found = {}
    for name, body in zip(parts[1::2], parts[2::2]):
        own = re.split(r"\n    steps:(?: &\S+)?\n", body, maxsplit=1)
        if "windows-2025" in body and len(own) == 2:
            found[name] = ("\n" + own[1]).split("\n      - name: ")[1:]
    return found


class WindowsCompilerHeapTests(unittest.TestCase):
    def test_every_job_that_can_compile_on_windows_uses_it_before_it_installs_rust(self):
        found = 0
        for name, steps in windows_jobs().items():
            rust = [at for at, step in enumerate(steps) if step.startswith("Install pinned Rust")]
            heap = [at for at, step in enumerate(steps) if "uses: ./.github/actions/windows-compiler-heap\n" in step]
            with self.subTest(job=name):
                self.assertEqual(len(heap), len(rust))
                for at in heap:
                    self.assertLess(at, rust[0])
                    self.assertTrue(any("uses: actions/checkout@" in step for step in steps[:at]))
                    self.assertNotIn("\n        if: ", steps[at])
            found += len(heap)
        self.assertGreaterEqual(found, 11)

    def test_a_self_hosted_machine_keeps_its_registry(self):
        action = ACTION.read_text(encoding="utf-8")
        self.assertEqual(action.count("\n    - name: "), 1)
        self.assertIn("\n      if: runner.environment == 'github-hosted' && runner.os == 'Windows'\n", action)


if __name__ == "__main__":
    unittest.main()
