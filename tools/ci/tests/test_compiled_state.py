"""The compiled state the Windows workspace library build on main leaves for pull requests
(.github/actions/compiled-state): which run it may come from, which runs use it, and that the build and the parts that
run its tests agree on the settings Cargo compares (it compiles everything again when one differs)."""
import json
import os
import re
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "ci"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import shared_state  # noqa: E402
from test_runner_routing import evaluate  # noqa: E402

WORKFLOW = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
ACTION = (ROOT / ".github" / "actions" / "compiled-state" / "action.yml").read_text(encoding="utf-8")
OUTPUT = "needs.detect-changes.outputs.compiled_state"
USES = "uses: ./.github/actions/compiled-state\n"


def artifact(run=1, created="2026-12-22T10:00:00Z", **more):
    row = {"name": "state", "expired": False, "created_at": created,
           "workflow_run": {"id": run, "head_branch": "main", "repository_id": 7, "head_repository_id": 7}}
    row["workflow_run"].update(more.pop("workflow_run", {}))
    return {**row, **more}


def job(name):
    """The job's text without comment lines."""
    text = re.split(r"^  [a-z][a-z0-9-]*:\n", WORKFLOW.split(f"\n  {name}:\n", 1)[1], maxsplit=1, flags=re.MULTILINE)[0]
    return "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#")) + "\n"


def steps(name):
    """{step name: its text} of the job, in order."""
    return {step.split("\n", 1)[0]: step for step in job(name).split("\n      - name: ")[1:]}


def line(step, key):
    """The value of the step's or job's only line `key: value`, without its ${{ }}."""
    (found,) = re.findall(rf"^ +{re.escape(key)}: (.+)$", step, re.MULTILINE)
    return found[3:-2].strip() if found.startswith("${{") else found


class NewestRunTests(unittest.TestCase):
    def test_the_newest_state_of_main_wins(self):
        rows = [artifact(1, "2026-12-22T10:00:00Z"), artifact(3, "2026-12-22T12:00:00Z"),
                artifact(2, "2026-12-22T11:00:00Z")]
        self.assertEqual(shared_state.newest_main_run(rows), 3)

    def test_states_of_pull_requests_and_forks_and_expired_states_do_not_count(self):
        mine = artifact(1, "2026-12-22T01:00:00Z")
        for other in (artifact(2, workflow_run={"head_branch": "topic"}),
                      artifact(2, workflow_run={"head_repository_id": 8}),
                      artifact(2, workflow_run={"head_repository_id": None}),
                      artifact(2, workflow_run={"repository_id": None, "head_repository_id": None}),
                      artifact(2, workflow_run={"id": "2"}),
                      artifact(2, expired=True), artifact(2, expired=None), {**artifact(2), "workflow_run": None}):
            with self.subTest(other=other):
                self.assertEqual(shared_state.newest_main_run([other, mine]), 1)
                self.assertIsNone(shared_state.newest_main_run([other]))
        self.assertIsNone(shared_state.newest_main_run([]))

    def test_the_lookup_prints_one_line_and_ignores_other_names(self):
        asked = []

        class Answer:
            def __init__(self, rows):
                self.rows = rows

            def __enter__(self):
                return self

            def __exit__(self, *unused):
                return False

            def read(self, *unused):
                return json.dumps({"artifacts": self.rows}).encode()

        def ask(rows):
            def urlopen(request, timeout):
                asked.append((request.full_url, request.get_header("Authorization"), timeout))
                return Answer(rows)
            with mock.patch.object(shared_state.urllib.request, "urlopen", urlopen), \
                    mock.patch.dict(os.environ, {"GITHUB_REPOSITORY": "owner/project", "GH_TOKEN": "t",
                                                 "GITHUB_API_URL": "https://api.example"}), \
                    mock.patch.object(sys, "argv", ["shared_state.py", "state"]), mock.patch("builtins.print") as out:
                self.assertEqual(shared_state.main(), 0)
            return out.call_args_list

        self.assertEqual(ask([artifact(5), artifact(9, name="state-2", created="2026-12-23T00:00:00Z")]), [mock.call(5)])
        self.assertEqual(ask([]), [mock.call("")])
        self.assertEqual(asked[0], ("https://api.example/repos/owner/project/actions/artifacts?per_page=30&name=state",
                                    "Bearer t", 30))


class WorkflowTests(unittest.TestCase):
    def state(self, event, ref="refs/heads/topic", found="", switch=""):
        """The value the other jobs get in such a run."""
        value = evaluate(line(job("detect-changes"), "compiled_state"), **{
            "github.event_name": event, "github.ref": ref, "steps.state.outputs.run": found,
            "vars.MTG_CI_COMPILED_STATE": switch})
        return "" if value in (None, False) else value

    def test_only_main_leaves_a_state_and_only_a_pull_request_takes_one(self):
        self.assertEqual(self.state("push", "refs/heads/main"), "save")
        self.assertEqual(self.state("push", "refs/tags/v1"), "")
        self.assertEqual(self.state("workflow_dispatch", "refs/heads/main"), "")
        self.assertEqual(self.state("pull_request", "refs/pull/1/merge", "123"), "123")
        self.assertEqual(self.state("pull_request", "refs/pull/1/merge"), "")
        # The switch turns both off.
        self.assertEqual(self.state("push", "refs/heads/main", switch="off"), "")
        lookup = steps("detect-changes")["Find the compiled state main left"]
        self.assertEqual(line(lookup, "if"), "github.event_name == 'pull_request' && vars.MTG_CI_COMPILED_STATE != 'off'")
        self.assertEqual(line(lookup, "continue-on-error"), "true")

        build = steps("workspace-lib-build")
        take, leave = build["Start from the compiled state of main"], build["Leave the compiled state for pull requests"]
        for event, state, taken, left in (("push", "save", False, True), ("pull_request", "123", True, False),
                                          ("pull_request", "", False, False), ("workflow_dispatch", "", False, False)):
            for system in ("Windows", "Linux"):
                context = {"github.event_name": event, OUTPUT: state, "runner.os": system}
                with self.subTest(event=event, state=state, system=system):
                    self.assertEqual(evaluate(line(take, "if"), **context), taken and system == "Windows")
                    self.assertEqual(evaluate(line(leave, "if"), **context), left and system == "Windows")
        self.assertEqual(line(take, "run"), OUTPUT)
        self.assertNotIn(" mode: ", take)
        self.assertEqual(line(leave, "mode"), "save")
        self.assertEqual(line(take, "scope"), line(leave, "scope"))
        # The action checks again before it packs anything.
        self.assertIn("if: inputs.mode == 'save' && github.event_name == 'push' && github.ref == 'refs/heads/main'\n",
                      ACTION)

    def test_the_build_takes_the_state_first_and_leaves_it_after_the_uploads(self):
        names = ["Start from the compiled state of main", "Build the workspace library tests and list them",
                 "Upload the workspace library test list", "Leave the compiled state for pull requests"]
        self.assertEqual([name for name in steps("workspace-lib-build") if name in names], names)
        self.assertEqual(WORKFLOW.count(USES), 2)

    def test_the_build_and_its_parts_have_the_same_settings_and_small_pieces_only_with_a_state(self):
        usual = re.search(r'^  CARGO_PROFILE_RELEASE_CODEGEN_UNITS: "(\d+)"$', WORKFLOW, re.MULTILINE)[1]
        for state, expected in (("save", (True, "4096")), ("123", (True, "4096")), ("", (False, usual))):
            for name in ("workspace-lib-build", "rust-workspace-lib-parts"):
                settings = job(name).split("\n    steps:", 1)[0]
                with self.subTest(job=name, state=state):
                    self.assertEqual(tuple(evaluate(line(settings, f"CARGO_PROFILE_RELEASE_{key}"), **{OUTPUT: state})
                                           for key in ("INCREMENTAL", "CODEGEN_UNITS")), expected)
                    self.assertIn("detect-changes", line(settings, "needs"))
        self.assertEqual(*(line(job(name).split("\n    steps:", 1)[0], "CARGO_PROFILE_RELEASE_LTO")
                           for name in ("workspace-lib-build", "rust-workspace-lib-parts")))

    def test_the_build_may_download_from_another_run(self):
        self.assertIn("\n    permissions:\n      actions: read\n      contents: read\n", "\n" + job("workspace-lib-build"))
        self.assertIn("\n    permissions:\n      actions: read\n", "\n" + job("detect-changes"))

    def test_the_saved_compiler_output_never_holds_a_state(self):
        parts = steps("rust-workspace-lib-parts")
        order = list(parts)
        drop, save = parts["Keep the compiled state out of the saved output"], parts["Save compiled test output"]
        self.assertEqual(order.index("Save compiled test output"),
                         order.index("Keep the compiled state out of the saved output") + 1)
        self.assertEqual(line(drop, "if"), line(save, "if"))
        self.assertEqual(line(drop, "run"), "rm -rf target/release/incremental")
        # The package the parts unpack leaves it out too.
        self.assertIn(" --exclude=release/incremental ", steps("workspace-lib-build")["Package the shared workspace library build"])

    def test_the_lookup_asks_for_the_name_the_action_gives(self):
        (name,) = set(re.findall(r"^        name: (compiled-state-.+)$", ACTION, re.MULTILINE))
        scope = line(steps("workspace-lib-build")["Leave the compiled state for pull requests"], "scope")
        for key, value in (("inputs.scope", scope), ("runner.os", "Windows"), ("runner.arch", "X64")):
            name = name.replace("${{ %s }}" % key, value)
        self.assertEqual(re.findall(r"tools/ci/shared_state\.py (\S+)\)", WORKFLOW), [name])


if __name__ == "__main__":
    unittest.main()
