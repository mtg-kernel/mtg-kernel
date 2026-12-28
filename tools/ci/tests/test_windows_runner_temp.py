"""Windows workflow jobs route TEMP and TMP into runner.temp so per-job cleanup removes leftovers."""
import re
import unittest
from pathlib import Path

WORKFLOWS_DIR = Path(__file__).resolve().parents[3] / ".github" / "workflows"
JOB_HEADER_RE = re.compile(r"^  ([a-zA-Z0-9_-]+):\s*$")


def iter_workflow_jobs(workflow_path: Path):
    lines = workflow_path.read_text(encoding="utf-8").splitlines()
    # A job can reuse another job's whole steps sequence. Expand that sequence
    # before checking each Windows job, including the job using the alias.
    anchors = {}
    expanded = []
    for line in lines:
        if match := re.fullmatch(r"    steps: &([\w-]+)", line):
            anchors[match[1]] = len(expanded) + 1
            line = "    steps:"
        elif match := re.fullmatch(r"    steps: \*([\w-]+)", line):
            start = anchors[match[1]]
            end = next(i for i in range(start, len(expanded)) if JOB_HEADER_RE.match(expanded[i]))
            expanded += ["    steps:", *expanded[start:end]]
            continue
        expanded.append(line)
    lines = expanded
    in_jobs = False
    current_job = None
    current_lines = []
    for line in lines:
        if re.match(r"^jobs:\s*$", line):
            in_jobs = True
            continue
        if not in_jobs:
            continue
        if line and not line.startswith(" ") and not line.startswith("#"):
            break
        match = JOB_HEADER_RE.match(line)
        if match:
            if current_job is not None:
                yield current_job, "\n".join(current_lines)
            current_job = match.group(1)
            current_lines = [line]
        elif current_job is not None:
            current_lines.append(line)
    if current_job is not None:
        yield current_job, "\n".join(current_lines)


def job_can_run_on_windows(job_block: str) -> bool:
    header = job_block.split("\n    steps:\n", 1)[0]
    non_comment = [
        line for line in header.splitlines() if not line.lstrip().startswith("#")
    ]
    runs_on = next(
        (line.split("runs-on:", 1)[1].strip() for line in non_comment if line.startswith("    runs-on:")),
        "",
    )
    if "windows" in runs_on.lower():
        return True
    if "matrix." in runs_on:
        return "windows" in "\n".join(non_comment).lower()
    return False


STEP_RE = re.compile(r"^      - name: (.+)$", re.M)
RUNNER_TEMP_STEP = "Point Windows TEMP and TMP at runner.temp"
HOSTED_TEMP_STEP = "Point hosted Windows TEMP and TMP at a local fixed NTFS folder"
HOSTED_TEMP_JOBS = {
    ("ci.yml", "rust-test-groups"),
    ("ci.yml", "rust-eternal-lib-parts"),
    ("ci.yml", "rust-eternal-lib-rest"),
    ("ci.yml", "rust-limited-groups"),
    ("ci.yml", "rust-workspace-lib-parts"),
    ("ci.yml", "rust-workspace-lib-parts-linux"),  # Same steps, Windows condition always false.
}


def iter_steps(steps: str):
    """Each step's name, start offset and own text, comment lines dropped, up to the next step."""
    starts = list(STEP_RE.finditer(steps))
    for index, match in enumerate(starts):
        end = starts[index + 1].start() if index + 1 < len(starts) else len(steps)
        body = "\n".join(
            line for line in steps[match.start():end].splitlines() if not line.lstrip().startswith("#")
        )
        yield match.group(1).strip(), match.start(), body


def named_steps(steps: str):
    found = {}
    for name, start, body in iter_steps(steps):
        found.setdefault(name, []).append((start, body))
    return found


class WindowsRunnerTempTests(unittest.TestCase):
    def test_windows_jobs_point_temp_and_tmp_at_runner_temp_before_checkout(self):
        discovered_windows_jobs = set()
        workflow_files = sorted(WORKFLOWS_DIR.glob("*.yml"))
        self.assertGreaterEqual(len(workflow_files), 3)

        for workflow in workflow_files:
            for job_name, job_block in iter_workflow_jobs(workflow):
                # A reusable workflow call has job-level uses instead of local steps.
                header, separator, steps = job_block.partition("\n    steps:\n")
                if not separator:
                    self.assertRegex(header, r"(?m)^    uses: +\S+", f"{workflow.name}:{job_name}")
                non_comment_header = "\n".join(
                    line for line in header.splitlines() if not line.lstrip().startswith("#")
                )
                self.assertNotIn(
                    "runner.temp",
                    non_comment_header,
                    f"{workflow.name}:{job_name} must not reference runner.temp in job-level headers/env",
                )
                if not job_can_run_on_windows(job_block):
                    continue
                discovered_windows_jobs.add((workflow.name, job_name))
                by_name = named_steps(steps)
                self.assertIn(
                    RUNNER_TEMP_STEP,
                    by_name,
                    f"{workflow.name}:{job_name} must point Windows TEMP and TMP at runner.temp",
                )
                self.assertEqual(len(by_name[RUNNER_TEMP_STEP]), 1, f"{workflow.name}:{job_name}")
                git_bash_pos = steps.index("- name: Use Git Bash for bash steps on Windows")
                temp_step_pos, step_slice = by_name[RUNNER_TEMP_STEP][0]
                checkout_pos = steps.index("uses: actions/checkout@")
                self.assertLess(
                    git_bash_pos,
                    temp_step_pos,
                    f"{workflow.name}:{job_name} must put Git Bash on PATH before running bash/cygpath",
                )
                self.assertLess(
                    temp_step_pos,
                    checkout_pos,
                    f"{workflow.name}:{job_name} must set TEMP/TMP/TMPDIR before checkout and test steps",
                )
                # Checked on the step's own text, so a later step cannot stand in for it (#1119).
                self.assertIn("        if: runner.os == 'Windows'\n", step_slice)
                self.assertIn("        shell: bash\n", step_slice)
                self.assertIn("WINDOWS_RUNNER_TEMP: ${{ runner.temp }}", step_slice)
                self.assertIn('runner_temp="$(cygpath -w "$WINDOWS_RUNNER_TEMP")"', step_slice)
                self.assertIn(
                    'printf \'TEMP=%s\\nTMP=%s\\nTMPDIR=%s\\n\' "$runner_temp" "$runner_temp" "$runner_temp" >> "$GITHUB_ENV"',
                    step_slice,
                )

        expected = {
            ("ci.yml", "rust-test-groups"),
            ("ci.yml", "limited-build"),
            ("ci.yml", "eternal-lib-build"),
            ("ci.yml", "rust-eternal-lib-parts"),
            ("ci.yml", "rust-eternal-lib-rest"),
            ("ci.yml", "rust-limited-groups"),
            ("ci.yml", "eternal-integration-build"),
            ("ci.yml", "rust-eternal-integration-parts"),
            ("ci.yml", "workspace-lib-build"),
            ("ci.yml", "rust-workspace-lib-parts"),
            ("ci.yml", "python-env-build"),
            ("ci.yml", "python-tests"),
            ("s-transformer-v1.yml", "receipts"),
            ("w5-tools.yml", "unit"),
        }
        self.assertTrue(expected.issubset(discovered_windows_jobs))

    def test_hosted_windows_temp_override_is_pinned_in_each_job(self):
        # #1119: each job that opens Store roots on hosted Windows moves TEMP, TMP and TMPDIR to a checked folder
        # on C:, after the runner.temp export and before checkout, and only on hosted runners.
        found = set()
        for workflow in sorted(WORKFLOWS_DIR.glob("*.yml")):
            for job_name, job_block in iter_workflow_jobs(workflow):
                steps = job_block.partition("\n    steps:\n")[2]
                by_name = named_steps(steps)
                if HOSTED_TEMP_STEP not in by_name:
                    continue
                found.add((workflow.name, job_name))
                where = f"{workflow.name}:{job_name}"
                with self.subTest(job=where):
                    self.assertEqual(len(by_name[HOSTED_TEMP_STEP]), 1, where)
                    self.assertEqual(len(by_name[RUNNER_TEMP_STEP]), 1, where)
                    (override_pos, override), = by_name[HOSTED_TEMP_STEP]
                    (runner_temp_pos, _), = by_name[RUNNER_TEMP_STEP]
                    checkout_pos = next(
                        start for _, start, body in iter_steps(steps) if "uses: actions/checkout@" in body
                    )
                    self.assertLess(runner_temp_pos, override_pos, f"{where}: the override must follow runner.temp")
                    self.assertLess(override_pos, checkout_pos, f"{where}: the override must precede checkout")
                    # Hosted only: self-hosted Windows keeps runner.temp.
                    self.assertIn(
                        "        if: runner.os == 'Windows' && runner.environment == 'github-hosted'\n", override, where
                    )
                    self.assertIn("        shell: pwsh\n", override, where)
                    self.assertIn("$folder = 'C:\\mtg-ci-temp'", override, where)
                    self.assertIn("$item = New-Item -ItemType Directory -Force -Path $folder", override, where)
                    self.assertIn("$drive = [System.IO.DriveInfo]::new($folder)", override, where)
                    # A plain folder on a local fixed NTFS volume, or the step fails before any export.
                    check = (
                        "if ($reparse -or $drive.DriveFormat -cne 'NTFS' -or "
                        "$drive.DriveType -ne [System.IO.DriveType]::Fixed) {"
                    )
                    self.assertIn(
                        "$reparse = ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0",
                        override,
                        where,
                    )
                    self.assertIn(check, override, where)
                    failure = override.index(check)
                    self.assertIn("exit 1", override[failure:override.index("}", failure)], where)
                    export = (
                        '"TEMP=$folder", "TMP=$folder", "TMPDIR=$folder" | '
                        "Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append"
                    )
                    self.assertEqual(override.count(export), 1, where)
                    self.assertLess(failure, override.index(export), f"{where}: check before export")
                    self.assertEqual(override.count("GITHUB_ENV"), 1, f"{where}: one export line")
        self.assertEqual(found, HOSTED_TEMP_JOBS)


if __name__ == "__main__":
    unittest.main()
