"""Every job that can compile on hosted Windows gives the compiler the faster heap first
(.github/actions/windows-compiler-heap)."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / ".github" / "workflows"
ACTION = ROOT / ".github" / "actions" / "windows-compiler-heap" / "action.yml"
HEAP = re.compile(r"^(?:        )?uses: \./\.github/actions/windows-compiler-heap$", re.MULTILINE)
# Installing the compiler, or any call of it that does more than show its version, format or read the manifest.
# A job that compiles only through our runner scripts installs it too.
COMPILES = re.compile(r"\brustup toolchain install\b|(?<![\w.-])(?:cargo|rustc)(?:\.exe)?[\"']?\s+(?:\+\S+\s+)?"
                      r"(?!--version\b|-v?V\b|fmt\b|metadata\b|fetch\b)[\w$\"'\\-]")
PROSE = re.compile(r"^(?:\s*#|(?:        )?name: ).*$", re.MULTILINE)
CONDITION = re.compile(r"^(?:        )?if: ", re.MULTILINE)


def windows_jobs(text):
    """{job id: [its steps]} of the jobs that name a Windows runner, also where the steps are another job's
    (steps: *name)."""
    parts = re.split(r"^  ([A-Za-z_][\w-]*):\n", text[text.index("\njobs:\n"):], flags=re.MULTILINE)
    found, shared = {}, {}
    for name, body in zip(parts[1::2], parts[2::2]):
        start = re.search(r"^    steps:(?: ([&*])(\S+))?$", body, re.MULTILINE)
        if start is None:
            continue
        steps = shared[start[2]] if start[1] == "*" else body[start.end():].split("\n      - ")[1:]
        if start[1] == "&":
            shared[start[2]] = steps
        if "windows-" in body:
            found[name] = steps
    return found


def missing_heap(steps):
    """What is wrong with the job's use of the action, or None."""
    compiles = [at for at, step in enumerate(steps) if COMPILES.search(PROSE.sub("", step))]
    heap = [at for at, step in enumerate(steps) if HEAP.search(step)]
    if not compiles:
        return "it never compiles" if heap else None
    if len(heap) != 1 or heap[0] > compiles[0]:
        return "no faster heap before the first step that compiles"
    if CONDITION.search(steps[heap[0]]):
        return "the faster heap has a condition"
    if not any("uses: actions/checkout@" in step for step in steps[:heap[0]]):
        return "the action is used before the checkout"
    return None


class WindowsCompilerHeapTests(unittest.TestCase):
    def test_every_job_that_can_compile_on_windows_uses_it_first(self):
        found = {}
        for path in sorted(WORKFLOWS.glob("*.y*ml")):
            for name, steps in windows_jobs(path.read_text(encoding="utf-8")).items():
                with self.subTest(workflow=path.name, job=name):
                    self.assertIsNone(missing_heap(steps))
                if any(map(HEAP.search, steps)):
                    found.setdefault(path.name, []).append(name)
        self.assertGreaterEqual(len(found["ci.yml"]), 11)
        self.assertEqual(found["s-transformer-v1.yml"], ["receipts"])

    def test_a_job_without_it_is_found(self):
        job = ("on: push\njobs:\n  new-job:\n    runs-on: windows-2025\n    steps:\n      - uses: actions/checkout@x\n"
               "{heap}      - name: Get the compiler\n        run: rustup toolchain install 1.0\n{late}"
               "      - name: Compile\n        run: cargo build --release\n")
        step = "      - name: Faster heap\n        uses: ./.github/actions/windows-compiler-heap\n"
        unnamed = "      - uses: ./.github/actions/windows-compiler-heap\n"
        for heap, late, right in ((step, "", True), (unnamed, "", True), ("", "", False), ("", step, False),
                                  (step + "        if: github.event_name == 'push'\n", "", False)):
            with self.subTest(heap=heap, late=late):
                (steps,) = windows_jobs(job.format(heap=heap, late=late)).values()
                self.assertEqual(missing_heap(steps) is None, right)

    def test_every_way_to_start_the_compiler_is_found(self):
        compiling = ("run: cargo build --release", "run: cargo +stable build --release", "run: cargo --locked test",
                     "run: |\n          cargo \\\n            build", "run: cargo.exe $what",
                     "run: '\"$HOME/bin/cargo\" bench'", "run: rustup run 1.0 rustc probe.rs",
                     "if: always()\n        run: cargo clippy")
        harmless = ("run: cargo --version && rustc -vV", "run: cargo +1.0 fmt --check", "run: command -v cargo >/dev/null",
                    "name: Keep the cargo registry\n        run: true", "run: |\n          # cargo build is later\n          true")
        job = "on: push\njobs:\n  new-job:\n    runs-on: windows-2025\n    steps:\n      - {}\n"
        taken_over = ("on: push\njobs:\n  a:\n    runs-on: ubuntu-24.04\n    steps: &both\n      - run: cargo build\n"
                      "  b:\n    runs-on: windows-2025\n    steps: *both\n")
        for text, right in ((taken_over, False), *((job.format(step), step in harmless) for step in compiling + harmless)):
            with self.subTest(text=text):
                (steps,) = windows_jobs(text).values()
                self.assertEqual(missing_heap(steps) is None, right)

    def test_a_self_hosted_machine_keeps_its_registry(self):
        action = ACTION.read_text(encoding="utf-8")
        self.assertEqual(action.count("\n    - name: "), 1)
        self.assertIn("\n      if: runner.environment == 'github-hosted' && runner.os == 'Windows'\n", action)


if __name__ == "__main__":
    unittest.main()
