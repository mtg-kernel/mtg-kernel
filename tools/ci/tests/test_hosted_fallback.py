"""The hosted fallback reruns only jobs that a self-hosted runner could not admit, once."""
import http.client
import io
import json
import os
import sys
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
import hosted_fallback as fb  # noqa: E402
import job_pages  # noqa: E402

WORKFLOW = HERE.parents[1] / ".github" / "workflows" / "ci.yml"


def job(job_id, conclusion, labels, name="Rust tests (windows-2025, x)"):
    return {"id": job_id, "conclusion": conclusion, "labels": labels, "name": name, "runner_name": "ci-win-1"}


class FallbackTests(unittest.TestCase):
    def test_only_failed_self_hosted_jobs_with_the_marker_are_rerun(self):
        jobs = [job(1, "failure", ["self-hosted", "mtg-ci-windows"]),      # admission timeout
                job(2, "failure", ["self-hosted", "mtg-ci-windows"]),      # a real failure
                job(3, "failure", ["windows-2025"]),                       # hosted
                job(4, "success", ["self-hosted", "mtg-ci-windows"]),
                job(5, "failure", ["self-hosted", "mtg-ci-windows"])]      # log unreadable
        logs = {1: "hook ... " + fb.ADMISSION_MARKER + ": no CPU slots", 2: "test failed", 3: fb.ADMISSION_MARKER,
                4: fb.ADMISSION_MARKER, 5: None}
        assert [j["id"] for j in fb.admission_timeouts(jobs, logs.get)] == [1]

    def test_a_self_hosted_linux_job_is_never_a_reason_for_the_windows_rerun(self):
        marker = "hook ... " + fb.ADMISSION_MARKER + ": no CPU slots"
        jobs = [job(1, "failure", ["self-hosted", "mtg-ci-linux"], name="Rust tests (ubuntu-24.04, eternal-integration)"),
                job(2, "failure", ["self-hosted", "mtg-ci-windows"], name="Python tests (windows-2025, shard 1)")]
        assert [j["id"] for j in fb.admission_timeouts(jobs, {1: marker, 2: marker}.get)] == [2]

    def test_main_dispatches_one_hosted_rerun_or_nothing(self):
        calls = []

        def request(method, path, body=None):
            calls.append((method, path, body))
            if path.endswith("/jobs?per_page=30&page=1"):
                return json.dumps({"jobs": jobs}).encode()
            if path.endswith("/logs"):
                return (fb.ADMISSION_MARKER if path.split("/")[-2] == "1" else "ok").encode()
            return b""

        with tempfile.TemporaryDirectory() as directory:
            summary = Path(directory) / "summary.md"
            env = {"GITHUB_REPOSITORY": "o/r", "GITHUB_RUN_ID": "9", "FALLBACK_REF": "feature",
                   "GITHUB_STEP_SUMMARY": str(summary), "GH_TOKEN": "t", "SCOPE": "pr"}
            for jobs, dispatched in (([job(1, "failure", ["self-hosted"])], True),
                                     ([job(2, "failure", ["self-hosted"])], False)):
                calls.clear()
                with patch.dict(os.environ, env), patch.object(fb, "_request", side_effect=request):
                    assert fb.main() == 0
                posts = [c for c in calls if c[0] == "POST"]
                if dispatched:
                    assert posts == [("POST", "/repos/o/r/actions/workflows/ci.yml/dispatches",
                                      {"ref": "feature", "inputs": {"windows_runner": '"windows-2025"',
                                                                     "fallback_scope": "windows-pr"}})]
                else:
                    assert posts == []
            assert "dispatched ci.yml" in summary.read_text()

    def test_the_token_is_not_forwarded_to_the_log_redirect(self):
        # Job logs redirect to signed blob storage, which answers 401 to a request carrying the token,
        # so a forwarded token hid every admission timeout from the fallback.
        with patch.dict(os.environ, {"GH_TOKEN": "t"}):
            req = fb._build_request("GET", "/repos/o/r/actions/jobs/1/logs")
        assert req.unredirected_hdrs == {"Authorization": "Bearer t"}
        assert not any(k.lower() == "authorization" for k in req.headers)

    def test_a_scoped_run_reruns_only_its_checks(self):
        posts = []

        def request(method, path, body=None):
            if path.endswith("/jobs?per_page=30&page=1"):
                return json.dumps({"jobs": [job(1, "failure", ["self-hosted"])]}).encode()
            if path.endswith("/logs"):
                return fb.ADMISSION_MARKER.encode()
            if method == "POST":
                posts.append(body)
            return b""
        for checks, expected in (("python", {"scope": "python"}), ("all", {}), ("", {})):
            posts.clear()
            env = {"GITHUB_REPOSITORY": "o/r", "GITHUB_RUN_ID": "9", "FALLBACK_REF": "f", "GH_TOKEN": "t",
                   "SCOPE": "pr", "CHECKS": checks}
            with patch.dict(os.environ, env), patch.object(fb, "_request", side_effect=request), patch("sys.stdout"):
                assert fb.main() == 0
            assert posts[0]["inputs"] == {"windows_runner": '"windows-2025"', "fallback_scope": "windows-pr", **expected}

    def test_a_rerun_covers_only_the_windows_part_of_the_group_set(self):
        assert fb.fallback_scope("pr") == "windows-pr"
        assert fb.fallback_scope("windows-complement") == "windows-complement"
        assert fb.fallback_scope("full") == "windows-full"
        assert fb.fallback_scope(None) == "windows-full"
        assert fb.fallback_scope("something-new") == "windows-full"
        text = WORKFLOW.read_text(encoding="utf-8")
        # the workflow accepts every value the script sends, and the fallback job hands it the set
        step = text[text.index("      - name: Choose the group set"):text.index("      - name: Classify changed paths")]
        assert 'python3 tools/ci/pr_lookup.py pr-run "$GITHUB_SHA"' in step
        for value in set(fb.FALLBACK_SCOPES.values()):
            assert value in step
        block = text[text.index("  hosted-fallback:"):]
        assert "SCOPE: ${{ needs.detect-changes.outputs.scope }}" in block
        assert "detect-changes" in block.split("steps:")[0]

    def test_the_workflow_routes_by_the_input_and_never_falls_back_twice(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        assert "windows_runner:" in text
        # every place that chooses the self-hosted pool honors the dispatch input first
        choice = "vars.MTG_CI_WINDOWS_RUNNER || '\"windows-2025\"'"
        assert text.count(choice) == 3
        assert text.count("inputs.windows_runner || " + choice) == 2
        # the Rust groups first take the pull request slice's runner (groups chosen within its budget)
        pr_slice = ("inputs.windows_runner || (github.event_name == 'pull_request' && contains(fromJSON("
                    "needs.detect-changes.outputs.pr_windows_groups || '[]'), matrix.group) && "
                    "vars.MTG_CI_PR_WINDOWS_RUNNER) || " + choice)
        assert text.count(pr_slice) == 1
        block = text[text.index("  hosted-fallback:"):]
        assert "inputs.windows_runner == ''" in block.split("steps:")[0]
        assert "contains(vars.MTG_CI_WINDOWS_RUNNER || '', 'self-hosted')" in block.split("steps:")[0]
        assert "contains(vars.MTG_CI_PR_WINDOWS_RUNNER || '', 'self-hosted')" in block.split("steps:")[0]
        assert "actions: write" in block.split("steps:")[0]
        for needed in ("rust-test-groups", "rust-limited-groups", "python-tests"):
            assert needed in block.split("steps:")[0]

    def test_run_43458844883_ci_win_6_admission_timeout_is_detected(self):
        # Regression for #679: exact job record and PowerShell hook failure log from run 43458844883
        # (job 132000491403 on runner ci-win-6).
        ci_win_6_job = {
            "id": 132000491403,
            "run_id": 43458844883,
            "status": "completed",
            "conclusion": "failure",
            "name": "Rust tests (windows-2025, workspace-targets)",
            "labels": ["self-hosted", "mtg-ci-windows", "bn6"],
            "runner_name": "ci-win-6",
        }
        other_jobs = [
            job(132000491421, "success", ["ubuntu-24.04"], "Rust tests (ubuntu-24.04, workspace-targets)"),
            job(132000491400, "success", ["self-hosted", "mtg-ci-windows", "bn6"], "Rust tests (windows-2025, workspace-lib)"),
        ]
        ci_win_6_log = (
            "\ufeff2026-11-13T16:04:26.1682565Z Current runner version: '2.338.2'\n"
            "2026-11-13T16:04:26.1687619Z Runner name: 'ci-win-6'\n"
            "2026-11-13T16:04:29.1014371Z ##[group]Run 'D:\\mtg-ci\\tools\\host-slots\\job-started-slots.ps1'\n"
            "2026-11-13T16:19:30.1409164Z ##[error]MTG_CI_ADMISSION_TIMEOUT: no CPU slots within 900 s on ci-win-6; "
            "the hosted-fallback workflow job reruns this group on hosted runners\n"
            "2026-11-13T16:19:30.1417506Z MTG_CI_ADMISSION_TIMEOUT: no CPU slots within 900 s on ci-win-6; "
            "the hosted-fallback workflow job reruns this group on hosted runners\n"
            "2026-11-13T16:19:30.2142405Z CI CPU admission failed (1)\n"
        )
        matched = fb.admission_timeouts([ci_win_6_job, *other_jobs], {132000491403: ci_win_6_log}.get)
        assert [j["id"] for j in matched] == [132000491403]

    def test_job_log_retries_until_the_log_archive_is_ready(self):
        # A job that fails right before hosted-fallback starts can briefly return 404 or 503 while
        # GitHub finalizes its log blob; permanent auth errors (401) fail without sleeping and log
        # the HTTP status to stderr so redirect/token regressions are visible in the step log.
        def http_error(code: int) -> urllib.error.HTTPError:
            return urllib.error.HTTPError("https://example.invalid/logs", code, "err", {}, io.BytesIO(b""))

        responses = iter([http_error(404), http_error(503), b"", (fb.ADMISSION_MARKER + "\n").encode("utf-8")])
        sleeps = []

        def flaky_request(method, path, body=None):
            item = next(responses)
            if isinstance(item, Exception):
                raise item
            return item

        with patch.object(fb, "_request", side_effect=flaky_request):
            text = fb.job_log("o/r", 132000491403, attempts=4, delay=2.0, sleep=sleeps.append)
        assert text == fb.ADMISSION_MARKER + "\n"
        assert sleeps == [2.0, 4.0, 8.0]

        sleeps.clear()
        stderr = io.StringIO()
        with patch.object(fb, "_request", side_effect=http_error(401)), patch.object(sys, "stderr", stderr):
            assert fb.job_log("o/r", 132000491403, attempts=4, delay=2.0, sleep=sleeps.append) is None
        assert sleeps == []
        assert "132000491403 (HTTP 401)" in stderr.getvalue()


def failure(code):
    return urllib.error.HTTPError("https://example.invalid", code, "err", {}, io.BytesIO(b""))


class JobPagesTests(unittest.TestCase):
    """GitHub answered 502 to the request for all 85 jobs of one run at once, each time."""

    ENV = {"GITHUB_REPOSITORY": "o/r", "GITHUB_RUN_ID": "9", "FALLBACK_REF": "f", "GH_TOKEN": "t", "SCOPE": "pr"}

    def run_main(self, jobs, answers=(), left=1000):
        """Runs the script against a GitHub with these jobs. The first requests get `answers`. Returns all requests.

        `left`: seconds until no read is tried again. Only the waits use them up."""
        calls, answers = [], iter(answers)

        def request(method, path, body=None):
            calls.append((method, path))
            answer = next(answers, None)
            if isinstance(answer, Exception):
                raise answer
            if "/jobs?" in path:
                query = dict(part.split("=") for part in path.split("?")[1].split("&"))
                size, page = int(query["per_page"]), int(query["page"])
                return json.dumps({"jobs": jobs[size * (page - 1):size * page]}).encode()
            return fb.ADMISSION_MARKER.encode() if path.endswith("/logs") else b""
        clock = [0]

        def wait(seconds):
            clock[0] += seconds
        with patch.dict(os.environ, self.ENV), patch.object(fb, "_request", side_effect=request), \
                patch.object(job_pages, "LAST_TRY", left), patch.object(job_pages.time, "monotonic", lambda: clock[0]), \
                patch.object(job_pages.time, "sleep", side_effect=wait) as sleep, patch("sys.stdout"), patch("sys.stderr"):
            os.environ.pop("GITHUB_STEP_SUMMARY", None)
            try:
                fb.main()
                error = None
            except OSError as raised:
                error = raised
        return calls, error, [call.args[0] for call in sleep.call_args_list]

    def test_every_page_is_read_and_a_job_on_the_last_one_is_found(self):
        for others in (28, 29, 60, 84):
            with self.subTest(others=others):
                jobs = [job(100 + number, "success", ["ubuntu-24.04"]) for number in range(others)]
                calls, error, _ = self.run_main([*jobs, job(7, "failure", ["self-hosted"])])
                self.assertIsNone(error)
                pages = [path for _, path in calls if "/jobs?" in path]
                # A full page is followed by another one, even if that is empty.
                self.assertEqual(len(pages), (others + 1) // 30 + 1)
                self.assertTrue(all("per_page=30&" in path for path in pages))
                self.assertEqual([method for method, _ in calls].count("POST"), 1)

    def test_a_read_is_tried_again_while_github_fails(self):
        for answers, waits in (([failure(502)], [2]),
                               ([failure(503), urllib.error.URLError("lost"), TimeoutError()], [2, 4, 8]),
                               ([http.client.IncompleteRead(b"{", 900)], [2])):
            with self.subTest(answers=answers):
                calls, error, sleeps = self.run_main([job(7, "failure", ["self-hosted"])], answers)
                self.assertIsNone(error)
                self.assertEqual(sleeps, waits)
                self.assertEqual([method for method, _ in calls].count("POST"), 1)

    def test_a_failed_answer_is_closed_before_the_next_try(self):
        first = failure(502)
        self.run_main([job(7, "failure", ["self-hosted"])], [first])
        self.assertTrue(first.fp.closed)

    def test_the_tries_end_and_nothing_is_dispatched_then(self):
        calls, error, sleeps = self.run_main([job(7, "failure", ["self-hosted"])], [failure(502)] * 9)
        self.assertEqual(error.code, 502)
        self.assertEqual((len(calls), sleeps), (4, [2, 4, 8]))
        self.assertEqual({method for method, _ in calls}, {"GET"})

    def test_all_reads_share_one_time_limit_for_their_tries(self):
        # The job has ten minutes, and the logs and the dispatch need some of them.
        jobs = [job(number, "success", ["ubuntu-24.04"]) for number in range(45)]
        for left, waits in ((5, [2, 2]), (4, [2, 2]), (3, [2])):
            with self.subTest(left=left):
                calls, error, sleeps = self.run_main(jobs, [failure(502), None, failure(502), failure(502)], left)
                self.assertEqual((error.code, sleeps), (502, waits))
        self.assertTrue(200 < job_pages.LAST_TRY - job_pages.STARTED < 300)

    def test_a_refusal_is_not_tried_again(self):
        for code in (401, 403, 404):
            with self.subTest(code=code):
                calls, error, sleeps = self.run_main([], [failure(code)])
                self.assertEqual((error.code, len(calls), sleeps), (code, 1, []))

    def test_a_dispatch_is_sent_once_even_if_github_fails(self):
        # GitHub may have started the run although it answered 502.
        calls, error, sleeps = self.run_main([job(7, "failure", ["self-hosted"])], [None, None, failure(502)])
        self.assertEqual(error.code, 502)
        self.assertEqual(([method for method, _ in calls], sleeps), (["GET", "GET", "POST"], []))


if __name__ == "__main__":
    unittest.main()
