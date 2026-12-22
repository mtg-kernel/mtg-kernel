"""The compiled state the Windows workspace library build on main leaves for pull requests
(.github/actions/compiled-state): which run it may come from, which runs use it, that every failure and every other
compiler setting ends in an ordinary build, and that the build and the parts that run its tests agree on the settings
Cargo compares (it compiles everything again when one differs)."""
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "ci"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import shared_state  # noqa: E402
from test_runner_routing import STEP_TOOLS, evaluate  # noqa: E402

WORKFLOW = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
ACTION = (ROOT / ".github" / "actions" / "compiled-state" / "action.yml").read_text(encoding="utf-8")
OUTPUT = "needs.detect-changes.outputs.compiled_state"
RESTORED = "steps.state.outputs.restored"
SWITCH = "vars.MTG_CI_COMPILED_STATE"
SMALL_SET = "steps.pieces.outputs.small"
USES = "uses: ./.github/actions/compiled-state\n"
SMALL = "Compile in small pieces with a compiled state"
SMALL_IN_PARTS = "Compile in small pieces if the shared build did"
PIECES = ".github/actions/compiled-state/small-pieces.toml"
STATE = "incremental/mtg_kernel-1a/s-2b-3c-4d/dep-graph.bin"


def artifact(number=1, created="2026-12-22T10:00:00Z", **more):
    row = {"name": "state", "expired": False, "created_at": created,
           "workflow_run": {"id": number, "head_branch": "main", "repository_id": 7, "head_repository_id": 7}}
    row["workflow_run"].update(more.pop("workflow_run", {}))
    return {**row, **more}


def run(number=1, **more):
    """The API's answer about a run of ci.yml that a push to main started."""
    return {"id": number, "event": "push", "path": ".github/workflows/ci.yml", "head_branch": "main",
            "head_sha": f"commit{number}", "repository": {"id": 7}, "head_repository": {"id": 7}, **more}


def job(name):
    """The job's text without comment lines."""
    text = re.split(r"^  [a-z][a-z0-9-]*:\n", WORKFLOW.split(f"\n  {name}:\n", 1)[1], maxsplit=1, flags=re.MULTILINE)[0]
    return "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#")) + "\n"


def head(name):
    """The job's text above its steps."""
    return job(name).split("\n    steps:", 1)[0]


def steps(name):
    """{step name: its text} of the job, in order."""
    return {step.split("\n", 1)[0]: step for step in job(name).split("\n      - name: ")[1:]}


def script(step):
    """What the step runs."""
    one_line = re.search(r"^ +run: (?!\|)(.+)$", step, re.MULTILINE)
    if one_line:
        return one_line[1]
    indent, body = re.search(r"^( +)run: \|\n((?:\1  .*\n|\n)+)", step.rstrip() + "\n", re.MULTILINE).groups()
    return "\n".join(text[len(indent) + 2:] for text in body.splitlines())


def bash(text, cwd, **env):
    """Runs a step's script as GitHub does, without the settings of the machine that runs these tests."""
    usual = {name: value for name, value in os.environ.items() if not name.startswith(("CARGO", "RUSTFLAGS"))}
    return subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", text], cwd=cwd,
                          env={**usual, **env}, capture_output=True, text=True)


def line(step, key):
    """The value of the step's or job's only line `key: value`, without its ${{ }}."""
    (found,) = re.findall(rf"^ +{re.escape(key)}: (.+)$", step, re.MULTILINE)
    return found[3:-2].strip() if found.startswith("${{") else found


class NewestRunTests(unittest.TestCase):
    def test_the_newest_state_of_main_comes_first(self):
        rows = [artifact(1, "2026-12-22T10:00:00Z"), artifact(3, "2026-12-22T12:00:00Z"),
                artifact(2, "2026-12-22T11:00:00Z")]
        self.assertEqual(shared_state.candidates(rows, "state"), [3, 2, 1])

    def test_states_of_pull_requests_and_forks_and_expired_states_do_not_count(self):
        mine = artifact(1, "2026-12-22T01:00:00Z")
        for other in (artifact(2, workflow_run={"head_branch": "topic"}),
                      artifact(2, workflow_run={"head_repository_id": 8}),
                      artifact(2, workflow_run={"head_repository_id": None}),
                      artifact(2, workflow_run={"repository_id": None, "head_repository_id": None}),
                      artifact(2, workflow_run={"id": "2"}), artifact(2, name="state-2"),
                      artifact(2, expired=True), artifact(2, expired=None), {**artifact(2), "workflow_run": None}):
            with self.subTest(other=other):
                self.assertEqual(shared_state.candidates([other, mine], "state"), [1])
        self.assertEqual(shared_state.candidates([], "state"), [])

    def test_only_a_run_of_this_workflow_that_a_push_to_main_started_counts(self):
        self.assertTrue(shared_state.pushed_to_main(run()))
        # focused-tests.yml runs on main and builds the branch it is given.
        for more in ({"event": "workflow_dispatch"}, {"event": "pull_request"}, {"head_branch": "topic"},
                     {"path": ".github/workflows/focused-tests.yml"}, {"head_repository": {"id": 8}}):
            with self.subTest(more=more):
                self.assertFalse(shared_state.pushed_to_main(run(**more)))
        self.assertTrue((ROOT / shared_state.WORKFLOW).is_file())

    def test_only_a_commit_in_the_history_of_main_counts(self):
        # As main compares with it. A pushed tag called main has the event, the workflow and the name of the branch.
        for status, right in (("identical", True), ("ahead", True), ("behind", False), ("diverged", False)):
            self.assertIs(shared_state.in_history({"status": status}), right, status)

    def test_a_state_of_other_rules_does_not_count(self):
        others = [{"filename": f"mtg-kernel/src/{number}.rs"} for number in range(300)]
        for files, right in (([], True), (others[:299], True), ([*others[:9], {"filename": shared_state.RULES}], False),
                             # The API's list is cut off there.
                             (others, False)):
            self.assertIs(shared_state.same_rules({"files": files}), right, len(files))
        # Every change of the rules changes this file.
        self.assertRegex((ROOT / shared_state.RULES).read_text(encoding="utf-8"),
                         r"(?m)^pub const ENGINE_RULES_VERSION_V1: u32 = \d+;$")

    def lookup(self, artifacts, runs, elsewhere=(), older_rules=(), own_rules=False):
        """What the script prints, and the addresses it asked. The commits of the runs `elsewhere` are not in main, those
        of `older_rules` have other rules than main. `own_rules`: the pull request changes the rules itself."""
        asked = []

        def urlopen(request, timeout):
            self.assertEqual((request.get_header("Authorization"), timeout), ("Bearer t", 20))
            address = request.full_url.removeprefix("https://api.example/repos/owner/project/")
            asked.append(address)
            compared = re.fullmatch(r"compare/commit(\d+)\.\.\.refs/heads/main\?per_page=1", address)
            answer = mock.MagicMock()
            answer.__enter__.return_value.read.return_value = json.dumps(
                {"artifacts": artifacts} if address.startswith("actions/artifacts?")
                else {"status": "diverged" if int(compared[1]) in elsewhere else "ahead",
                      "files": [{"filename": shared_state.RULES}] * (int(compared[1]) in older_rules)} if compared
                else runs[int(address.removeprefix("actions/runs/"))]).encode()
            return answer

        with mock.patch.object(shared_state.urllib.request, "urlopen", urlopen), \
                mock.patch.dict(os.environ, {"GITHUB_REPOSITORY": "owner/project", "GH_TOKEN": "t",
                                             "GITHUB_API_URL": "https://api.example"}), \
                mock.patch.object(shared_state.subprocess, "run",
                                  return_value=mock.Mock(returncode=int(own_rules))) as compared_here, \
                mock.patch.object(sys, "argv", ["shared_state.py", "state"]), mock.patch("builtins.print") as out:
            self.assertEqual(shared_state.main(), 0)
        # HEAD is the merge commit of the pull request, its first parent main.
        compared_here.assert_called_once_with(["git", "diff", "--quiet", "HEAD^1", "HEAD", "--", shared_state.RULES])
        (printed,) = out.call_args_list
        return printed.args, asked

    def test_the_lookup_prints_the_newest_run_that_a_push_to_main_started(self):
        listing = "actions/artifacts?per_page=30&name=state"
        compared = "compare/commit{}...refs/heads/main?per_page=1".format
        rows = [artifact(5, "2026-12-22T10:00:00Z"), artifact(6, "2026-12-22T11:00:00Z"),
                artifact(4, "2026-12-22T09:00:00Z")]
        runs = {4: run(4), 5: run(5), 6: run(6, event="workflow_dispatch")}
        self.assertEqual(self.lookup(rows, runs), ((5,), [listing, "actions/runs/6", "actions/runs/5", compared(5)]))
        self.assertEqual(self.lookup(rows, runs, elsewhere=(5,)),
                         ((4,), [listing, "actions/runs/6", "actions/runs/5", compared(5), "actions/runs/4", compared(4)]))
        self.assertEqual(self.lookup(rows[1:2], runs), (("",), [listing, "actions/runs/6"]))
        self.assertEqual(self.lookup([], runs), (("",), [listing]))
        self.assertEqual(self.lookup(rows, runs, older_rules=(4, 5))[0], ("",))
        self.assertEqual(self.lookup(rows, runs, own_rules=True), (("",), []))
        # It gives up after a few.
        many = [artifact(number, f"2026-12-22T10:00:{number:02}Z") for number in range(20)]
        printed, asked = self.lookup(many, {number: run(number, event="workflow_dispatch") for number in range(20)})
        self.assertEqual((printed, len(asked)), (("",), 1 + shared_state.MOST_RUNS_ASKED))


def action_steps():
    """{step name: its text} of the action, in order."""
    return {step.split("\n", 1)[0]: step for step in ACTION.split("\n    - name: ")[1:]}


@unittest.skipUnless(STEP_TOOLS, "runs the step's own bash, tar and zstd")
class UnpackTests(unittest.TestCase):
    """The unpacking step's own script on good, damaged and missing archives."""

    def unpack(self, prepare, free=90_000, settings="LTO=off\n"):
        """(the step's outputs, the files under target/release) after `prepare(folder of the archive)`, with `free` MB."""
        with tempfile.TemporaryDirectory() as folder:
            here = Path(folder)
            (here / "work").mkdir()
            (here / "temp" / "compiled-state").mkdir(parents=True)
            (here / "temp" / "compiled-state-settings.txt").write_text(settings)
            (here / "outputs").touch()
            (here / "bin").mkdir()
            (here / "bin" / "df").write_text(f"#!/bin/sh\necho Filesystem\necho disk 150000 {150_000 - free} {free} 9% /\n")
            (here / "bin" / "df").chmod(0o755)
            prepare(here / "temp" / "compiled-state")
            done = bash(script(action_steps()["Unpack the state"]), here / "work", RUNNER_TEMP=str(here / "temp"),
                        RUNNER_OS="Linux", PATH=f"{here / 'bin'}{os.pathsep}{os.environ['PATH']}",
                        GITHUB_OUTPUT=str(here / "outputs"))
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertFalse((here / "temp" / "compiled-state").exists(), "the archive is gone afterwards")
            release = here / "work" / "target" / "release"
            return ((here / "outputs").read_text(),
                    sorted(str(path.relative_to(release)) for path in release.rglob("*") if path.is_file()))

    @staticmethod
    def archive(*names, cut=None):
        def prepare(folder):
            source = folder.parent / "source"
            for name in names:
                (source / name).parent.mkdir(parents=True, exist_ok=True)
                if name.endswith("/"):
                    (source / name).mkdir()
                else:
                    (source / name).write_bytes(os.urandom(200_000))
            tops = " ".join(sorted({name.split("/")[0] for name in names}))
            subprocess.run(f"tar -cf - -C '{source}' {tops} | zstd -q -o '{folder}/state.tar.zst'", shell=True, check=True)
            (folder / "settings.txt").write_text("LTO=off\n")
            if cut:
                (folder / "state.tar.zst").write_bytes((folder / "state.tar.zst").read_bytes()[:cut])
        return prepare

    def test_a_good_archive_is_put_in_place_and_nothing_else_it_holds(self):
        self.assertEqual(self.unpack(self.archive(STATE, "incremental/b/y.bin")),
                         ("restored=true\n", ["incremental/b/y.bin", STATE]))
        self.assertEqual(self.unpack(self.archive("deps/libother.rlib", STATE)), ("restored=true\n", [STATE]))

    def test_no_archive_a_cut_off_one_and_one_without_a_state_leave_nothing(self):
        for what, prepare in (("missing", lambda folder: None),
                              ("cut off", self.archive(STATE, "incremental/z/y.bin", cut=250_000)),
                              ("another archive", self.archive("deps/libother.rlib")),
                              ("empty", self.archive("incremental/")),
                              ("another crate", self.archive(STATE.replace("mtg_kernel-", "mtg_kernel_json-"))),
                              ("no index", self.archive(STATE.replace("dep-graph.bin", "a.o")))):
            with self.subTest(what=what):
                self.assertEqual(self.unpack(prepare), ("", []))
        # A build that runs out of space would fail.
        self.assertEqual(self.unpack(self.archive(STATE), free=19_999), ("", []))

    def test_what_main_packs_a_pull_request_unpacks(self):
        def packed(name, right):
            def prepare(folder):
                release = folder.parent / "main" / "target" / "release"
                (release / name).parent.mkdir(parents=True)
                (release / name).write_bytes(os.urandom(200_000))
                (release / "other").touch()
                done = bash(script(action_steps()["Pack the state"]), folder.parent / "main",
                            RUNNER_TEMP=str(folder.parent), RUNNER_OS="Linux")
                self.assertEqual(done.returncode == 0, right, done.stderr)
            return prepare
        self.assertEqual(self.unpack(packed(STATE, True)), ("restored=true\n", [STATE]))
        # A build that left no state of the crate packs nothing, so its run does not hide an older good one.
        self.assertEqual(self.unpack(packed("incremental/build_script_build-1/s-2/dep-graph.bin", False)), ("", []))

    def test_a_state_of_other_settings_or_of_unknown_ones_is_not_used(self):
        self.assertEqual(self.unpack(self.archive(STATE), settings="LTO=thin\n"), ("", []))

        def without_a_list(folder):
            self.archive(STATE)(folder)
            (folder / "settings.txt").unlink()
        self.assertEqual(self.unpack(without_a_list), ("", []))


@unittest.skipUnless(STEP_TOOLS, "runs the steps' own bash")
class SettingsTests(unittest.TestCase):
    """The scripts that say what a state depends on and that set the small pieces."""
    FILES = ("Cargo.lock", "Cargo.toml", "mtg-kernel/Cargo.toml", "mtg-kernel-json/Cargo.toml",
             "python/tools/run_rust_workspace_tests.py", PIECES)

    def listed(self, compiler="rustc 1", files=None, **env):
        """The list the step writes, or None if it fails. `files`: other contents, None for a missing file."""
        with tempfile.TemporaryDirectory() as folder:
            here = Path(folder)
            for name, text in {**dict.fromkeys(self.FILES, "as on main"), **(files or {})}.items():
                if text is not None:
                    (here / name).parent.mkdir(parents=True, exist_ok=True)
                    (here / name).write_text(text)
            (here / "bin").mkdir()
            (here / "bin" / "rustc").write_text(f"#!/bin/sh\n[ \"$1\" = -vV ] && echo '{compiler}'\n")
            (here / "bin" / "rustc").chmod(0o755)
            done = bash(script(action_steps()["List what a state depends on"]), here, RUNNER_TEMP=folder,
                        PATH=f"{here / 'bin'}{os.pathsep}{os.environ['PATH']}", HOME=f"{folder}/home",
                        **{"CARGO_PROFILE_RELEASE_LTO": "off", "CARGO_BUILD_JOBS": "4", **env})
            return (here / "compiled-state-settings.txt").read_text().replace(folder, "~") if done.returncode == 0 else None

    def test_every_setting_that_makes_a_state_useless_is_in_its_list(self):
        usual = self.listed()
        self.assertIn("\nCARGO_BUILD_JOBS=4\nCARGO_PROFILE_RELEASE_LTO=off\n", usual)
        self.assertEqual(self.listed(OTHER="1", files={"mtg-kernel/src/lib.rs": "changed"}), usual)
        for more in ({"CARGO_PROFILE_RELEASE_LTO": "thin"}, {"CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16"},
                     {"CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS": "-C target-cpu=haswell"}, {"RUSTFLAGS": "-g"},
                     {"RUSTC_WRAPPER": "other"}, {"CARGO_INCREMENTAL": "0"}, {"CARGO_BUILD_RUSTFLAGS": "-g"},
                     {"CARGO_ENCODED_RUSTFLAGS": "-g"}, {"compiler": "rustc 2"},
                     {"files": {"home/.cargo/config.toml": "[net]"}}, {"files": {".cargo/config.toml": "[build]"}},
                     *({"files": {name: "changed"}} for name in self.FILES)):
            with self.subTest(more=more):
                self.assertNotIn(self.listed(**more), (usual, None))
        # An incomplete list is none.
        self.assertIsNone(self.listed(files={"Cargo.lock": None}))
        crates = re.findall(r'path = "\.\./([a-z-]+)"', (ROOT / "mtg-kernel" / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertLessEqual({f"{crate}/Cargo.toml" for crate in crates}, set(self.FILES))
        for name in self.FILES:
            self.assertTrue((ROOT / name).is_file(), name)

    def test_the_build_and_its_parts_set_small_pieces_for_this_package_alone(self):
        ours = (ROOT / PIECES).read_text(encoding="utf-8")
        # With fewer, rustc merges the modules' pieces and compiles nearly everything again after most changes.
        self.assertEqual(tomllib.loads(ours), {
            "profile": {"release": {"package": {"mtg-kernel": {"incremental": True, "codegen-units": 4096}}}}})
        self.assertEqual(tomllib.loads((ROOT / "mtg-kernel" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["name"],
                         "mtg-kernel")
        for job_name, name in (("workspace-lib-build", SMALL), ("rust-workspace-lib-parts", SMALL_IN_PARTS)):
            with self.subTest(job=job_name), tempfile.TemporaryDirectory() as folder:
                # As on a hosted machine: the checkout in a folder of the job, the user's configuration elsewhere.
                checkout, home = Path(folder, "job", "checkout"), Path(folder, "home")
                (checkout / PIECES).parent.mkdir(parents=True)
                (checkout / PIECES).write_text(ours, encoding="utf-8")
                (home / ".cargo").mkdir(parents=True)
                # No line end, and the same table: neither may matter.
                users = "[profile.release.package.mtg-kernel]\nopt-level = 3"
                (home / ".cargo" / "config.toml").write_text(users)
                before = sorted(checkout.rglob("*"))
                done = bash(script(steps(job_name)[name]), checkout, HOME=str(home), GITHUB_OUTPUT=f"{folder}/outputs")
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertEqual((home / ".cargo" / "config.toml").read_text(), users)
                # Cargo reads every folder above the one it runs in, and the build looks at changes inside it.
                self.assertEqual((checkout.parent / ".cargo" / "config.toml").read_text(encoding="utf-8"), ours)
                self.assertEqual(sorted(checkout.rglob("*")), before)


class WorkflowTests(unittest.TestCase):
    def state(self, event, ref="refs/heads/topic", found="", switch=""):
        """The value the build gets from detect-changes in such a run."""
        value = evaluate(line(job("detect-changes"), "compiled_state"), **{
            "github.event_name": event, "github.ref": ref, "steps.state.outputs.run": found, SWITCH: switch})
        return "" if value in (None, False) else value

    def test_only_main_leaves_a_state_and_only_a_pull_request_takes_one(self):
        self.assertEqual(self.state("push", "refs/heads/main"), "save")
        # Also not a tag that is called main.
        self.assertEqual(self.state("push", "refs/tags/main"), "")
        self.assertEqual(self.state("workflow_dispatch", "refs/heads/main"), "")
        self.assertEqual(self.state("pull_request", "refs/pull/1/merge", "123"), "123")
        self.assertEqual(self.state("pull_request", "refs/pull/1/merge"), "")
        # The switch turns both off.
        self.assertEqual(self.state("push", "refs/heads/main", switch="off"), "")
        self.assertEqual(self.state("pull_request", "refs/pull/1/merge", "123", switch="off"), "")
        lookup = steps("detect-changes")["Find the compiled state main left"]
        self.assertEqual(line(lookup, "if"), "github.event_name == 'pull_request' && vars.MTG_CI_COMPILED_STATE != 'off'")
        self.assertEqual(line(lookup, "continue-on-error"), "true")

        build = steps("workspace-lib-build")
        take, leave = build["Start from the compiled state of main"], build["Leave the compiled state for pull requests"]
        for event, state, taken, left in (("push", "save", False, True), ("pull_request", "123", True, False),
                                          ("pull_request", "", False, False), ("workflow_dispatch", "", False, False)):
            for system in ("Windows", "Linux"):
                for switch in ("", "off"):
                    # A rerun keeps what detect-changes once found, but sees the switch as it is then.
                    context = {"github.event_name": event, OUTPUT: state, "runner.os": system, SWITCH: switch}
                    context[SMALL_SET] = "true" if evaluate(line(build[SMALL], "if"), **context) else ""
                    right = system == "Windows" and not switch
                    with self.subTest(event=event, state=state, system=system, switch=switch):
                        self.assertEqual(evaluate(line(take, "if"), **context), taken and right)
                        self.assertEqual(evaluate(line(leave, "if"), **context), left and right)
        self.assertEqual(line(take, "run"), OUTPUT)
        self.assertNotIn(" mode: ", take)
        self.assertEqual(line(leave, "mode"), "save")
        self.assertEqual(line(take, "scope"), line(leave, "scope"))
        # The action checks again before it packs anything.
        self.assertEqual(line(action_steps()["Pack the state"], "if"),
                         "inputs.mode == 'save' && github.event_name == 'push' && github.ref == 'refs/heads/main'"
                         " && steps.settings.outcome == 'success'")

    def test_no_step_of_the_action_can_fail_a_build(self):
        each = action_steps()
        self.assertEqual(len(each), 5)
        for name, step in each.items():
            with self.subTest(step=name):
                self.assertIn("\n      continue-on-error: true\n", step)

    def test_the_build_takes_the_state_first_and_leaves_it_after_the_uploads(self):
        names = ["Start from the compiled state of main", SMALL, "Cache compiled test output",
                 "Build the workspace library tests and list them", "Upload the workspace library test list",
                 "Leave the compiled state for pull requests"]
        self.assertEqual([name for name in steps("workspace-lib-build") if name in names], names)
        self.assertEqual(WORKFLOW.count(USES), 2)

    def test_a_build_compiles_in_small_pieces_only_with_a_state_in_place_or_to_leave_one(self):
        build = steps("workspace-lib-build")
        for state, restored, system, expected in (
                ("save", "", "Windows", True), ("123", "true", "Windows", True),
                # Expired, deleted or damaged, or turned off since: an ordinary build.
                ("123", "", "Windows", False), ("", "", "Windows", False), ("save", "", "Linux", False)):
            with self.subTest(state=state, restored=restored, system=system):
                self.assertEqual(expected, evaluate(line(build[SMALL], "if"), **{
                    OUTPUT: state, RESTORED: restored, "runner.os": system}))
        self.assertEqual(line(build["Start from the compiled state of main"], "id"), RESTORED.split(".")[1])

    def test_the_action_says_what_its_own_steps_did_with_the_run_it_was_given(self):
        self.assertIn("    value: ${{ steps.unpack.outputs.restored }}\n", ACTION)
        each = action_steps()
        self.assertEqual(line(each["List what a state depends on"], "id"), "settings")
        self.assertEqual(line(each["List what a state depends on"], "if"), "inputs.mode == 'save' || inputs.run != ''")
        self.assertEqual(line(each["Unpack the state"], "if"),
                         "inputs.mode == 'restore' && inputs.run != '' && steps.settings.outcome == 'success'")
        self.assertEqual(line(each["Unpack the state"], "id"), "unpack")
        self.assertIn(">> \"$GITHUB_OUTPUT\"\n", each["Unpack the state"])
        self.assertEqual(line(each["Download the state main left"], "run-id"), "inputs.run")
        self.assertEqual(line(each["Upload the state"], "if"), "inputs.mode == 'save' && steps.pack.outcome == 'success'")
        self.assertEqual(line(each["Pack the state"], "id"), "pack")
        # Up and down between the same folders, with the list beside the archive.
        for name in ("Download the state main left", "Upload the state"):
            self.assertIn("\n        path: ${{ runner.temp }}/compiled-state\n", each[name])
        for name in ("Unpack the state", "Pack the state"):
            self.assertIn('\n        state="$RUNNER_TEMP/compiled-state"\n', each[name])

    def test_the_parts_take_over_the_settings_of_the_build(self):
        small = steps("workspace-lib-build")[SMALL]
        build, parts = head("workspace-lib-build"), head("rust-workspace-lib-parts")
        *settings, output = script(small).splitlines()
        self.assertEqual(output, 'echo "small=true" >> "$GITHUB_OUTPUT"')
        self.assertEqual(line(small, "id"), "pieces")
        self.assertEqual(line(build, "small_pieces"), SMALL_SET)
        # An output has one value for all of a job's matrix, so the matrix has one system.
        self.assertEqual(line(build, "os"), "[windows-2025]")
        self.assertIn("workspace-lib-build", line(parts, "needs"))
        self.assertEqual(line(parts, "SHARED_BUILD_SMALL_PIECES"), "needs.workspace-lib-build.outputs.small_pieces")

        steps_of_parts = steps("rust-workspace-lib-parts")
        taken = steps_of_parts[SMALL_IN_PARTS]
        # A part whose build has expired compiles it itself, in the usual pieces.
        self.assertEqual(line(taken, "if"),
                         "steps.shared_build.outputs.in_place == 'true' && env.SHARED_BUILD_SMALL_PIECES == 'true'")
        unpack = steps_of_parts["Unpack the shared workspace library build as current output"]
        self.assertEqual(line(unpack, "id"), "shared_build")
        self.assertTrue(unpack.rstrip().endswith('echo "in_place=true" >> "$GITHUB_OUTPUT"'))
        self.assertEqual(script(taken).splitlines(), settings)
        order = list(steps_of_parts)
        self.assertEqual([order.index(name) - order.index(SMALL_IN_PARTS) for name in (
            "Unpack the shared workspace library build as current output", "Check that Cargo reuses the shared build")],
                         [-1, 1])
        for text in (build, parts):
            # Nothing else sets them for these jobs, so an ordinary build has the usual settings.
            self.assertNotIn("CARGO_PROFILE_RELEASE_INCREMENTAL", text)
            self.assertNotIn("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", text)
        self.assertEqual(line(build, "CARGO_PROFILE_RELEASE_LTO"), line(parts, "CARGO_PROFILE_RELEASE_LTO"))
        # The Linux parts run the same steps and never have such a build.
        self.assertNotIn("SHARED_BUILD_SMALL_PIECES", job("rust-workspace-lib-parts-linux"))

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
        self.assertEqual(name, "compiled-state-workspace-lib-Windows-X64")
        self.assertEqual(re.findall(r"tools/ci/shared_state\.py (.+)\)$", WORKFLOW, re.MULTILINE), [name])

    def test_an_ordinary_build_still_starts_from_the_output_main_kept(self):
        # Its key holds these variables, so main's small pieces must not be among them.
        kept = (ROOT / ".github" / "actions" / "cargo-build-cache" / "action.yml").read_text(encoding="utf-8")
        self.assertIn("${CARGO_PROFILE_RELEASE_INCREMENTAL:-}", kept)
        for step in (steps("workspace-lib-build")[SMALL], steps("rust-workspace-lib-parts")[SMALL_IN_PARTS]):
            self.assertNotIn("GITHUB_ENV", step)


if __name__ == "__main__":
    unittest.main()
