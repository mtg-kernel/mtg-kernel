"""tools/trainer-profile and its workflow, with made-up files and programs."""
import contextlib
import io
import json
import re
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools/trainer-profile"))
import trainer_profile as tool  # noqa: E402

WORKFLOW = ROOT / ".github/workflows/trainer-profile.yml"
ACTION = ROOT / ".github/actions/trainer-program/action.yml"
SOURCE = {"commit": "c" * 40, "tree": "d" * 40, "changed_files": 0}


def name(path, number, file=""):
    """A function's name as the compiler writes it."""
    return f"{file}_ZN10mtg_kernel{len(path)}{path}17h{number:016x}E"


class Case(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name).resolve()
        quiet = contextlib.redirect_stdout(io.StringIO())
        quiet.__enter__()
        self.addCleanup(quiet.__exit__, None, None, None)


class BuildTests(Case):
    INSIDE = {name("loops", 1), name("hot", 2)}

    def build(self, kind, target_cpu="x86-64-v3", profile=None, status=0, log="", more=(), comparison=None):
        """Runs `build` with a made-up Cargo, whose trainer contains the functions in INSIDE."""
        calls = []

        def cargo(command, cwd, env, stdout, stderr):
            calls.append((tuple(command), env))
            release = Path(env["CARGO_TARGET_DIR"]) / tool.TARGET / "release"
            (release / "examples").mkdir(parents=True)
            for option, one in zip(command, command[1:]):
                if option in ("--bin", "--example"):
                    (release / ("examples" if option == "--example" else ".") / one).write_text(f"{one} {kind}")
            stdout.write(log.encode())
            return SimpleNamespace(returncode=status)
        def functions_in(trainer):
            self.assertEqual(trainer.read_text(), f"{tool.TRAINER} {kind}")
            return self.INSIDE
        with patch.object(tool.subprocess, "run", cargo), patch.object(tool, "source_of", return_value=dict(SOURCE)), \
                patch.object(tool, "functions_in", functions_in), \
                patch.object(tool, "output_of", side_effect=lambda *command, **_: " ".join(map(str, command))), \
                patch.dict(tool.os.environ, {"RUSTFLAGS": "-Cdebuginfo=2"}):
            output = self.folder / f"out-{kind}-{target_cpu}-{status}"
            receipt = tool.build(kind, target_cpu, profile, comparison, more, self.folder,
                                 self.folder / f"target-{output.name}", output)
        (call,) = calls
        return call, receipt, output

    def profile(self, cpu="x86-64-v3"):
        folder = self.folder / "profile"
        folder.mkdir()
        (folder / "trainer.profdata").write_bytes(b"counts")
        tool.write_json(folder / "functions.json", {"left_out": [name("loops", 1)], "ran": [name("hot", 2)]})
        tool.write_json(folder / "manifest.json", {
            "source": SOURCE, "build": {"rustc": "rustc -vV", "flags": [f"-Ctarget-cpu={cpu}"] * bool(cpu) + ["-Cx"],
                                        "command": tool.COMMAND, "settings": tool.SETTINGS},
            "profile": {"file": "trainer.profdata", "sha256": tool.digest(folder / "trainer.profdata")},
            "function_lists": {"file": "functions.json", "sha256": tool.digest(folder / "functions.json")}})
        return folder

    FITS = f"warning: no profile data available for function {name('loops', 1)}\n"

    def test_all_builds_share_one_command_and_differ_only_in_the_compiler_flags(self):
        profile = self.profile()
        calls = {kind: self.build(kind, profile=profile if kind == "guided" else None, log=self.FITS)[0]
                 for kind in ("plain", "recording", "guided")}
        calls["portable"] = self.build("plain", target_cpu="")[0]
        self.assertEqual({command for command, _ in calls.values()}, {tool.COMMAND})
        flags = {kind: env.pop("CARGO_ENCODED_RUSTFLAGS").split("\x1f") for kind, (_, env) in calls.items()}
        self.assertEqual(flags, {
            "portable": [""], "plain": ["-Ctarget-cpu=x86-64-v3"],
            "recording": ["-Ctarget-cpu=x86-64-v3", "-Cprofile-generate=trainer-profile-raw"],
            "guided": ["-Ctarget-cpu=x86-64-v3", f"-Cprofile-use={profile / 'trainer.profdata'}",
                       "-Cllvm-args=-pgo-warn-missing-function"]})
        for _, env in calls.values():
            self.assertNotIn("RUSTFLAGS", env)
            env.pop("CARGO_TARGET_DIR")
            self.assertEqual(env, calls["plain"][1])
            self.assertLessEqual(tool.SETTINGS.items(), env.items())

    def test_the_command_and_the_release_settings_are_the_known_ones(self):
        self.assertEqual(" ".join(tool.COMMAND), "cargo build --release --locked -p mtg-kernel --target "
                         "x86_64-unknown-linux-gnu --features eternal-fixtures --bin native_expanded_training_run_v1 "
                         "--example cube_made_up_training_inputs_v1")
        cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        release = cargo.split("[profile.release]\n")[1].split("\n[")[0].strip().splitlines()
        self.assertEqual(release, ['lto = "thin"', "codegen-units = 1"])
        self.assertTrue((ROOT / f"mtg-kernel/examples/{tool.WRITER}.rs").is_file())

    def test_further_programs_join_the_command_the_output_and_the_receipt(self):
        more = ["--bin", "other", "--example", "panel"]
        (command, _), receipt, output = self.build("plain", more=more)
        self.assertEqual(command, (*tool.COMMAND, *more))
        self.assertEqual((output / "panel").read_text(), "panel plain")
        self.assertEqual(receipt["programs"], {one: tool.digest(output / one)
                                               for one in (tool.TRAINER, tool.WRITER, "other", "panel")})
        self.assertEqual(tool.read_program(output), receipt)
        with patch.object(tool, "build", return_value={}) as build:
            tool.main(["build", "--kind", "plain", "--target-dir", "t", "--output", "o", "--bin", "a", "--example", "b",
                       "--bin", "c", "--comparison", "file"])
        self.assertEqual(build.call_args.args[3:5], (Path("file"), ["--bin", "a", "--bin", "c", "--example", "b"]))

    def test_nothing_of_an_earlier_build_gets_in(self):
        for old in ("target-out-plain-x86-64-v3-0", "out-plain-x86-64-v3-0"):
            (self.folder / old).mkdir()
            with self.subTest(old=old), self.assertRaises(FileExistsError):
                self.build("plain")
            (self.folder / old).rmdir()

    def test_a_failed_build_stops_and_a_profile_belongs_to_a_guided_build_only(self):
        with self.assertRaisesRegex(RuntimeError, "failed with 101:\nerror: lost"):
            self.build("plain", status=101, log="error: lost\nno profile data available for function x\n")
        for kind, profile in (("guided", None), ("plain", "x"), ("recording", "x")):
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                tool.compiler_flags(kind, "", profile)

    def test_a_guided_build_whose_profile_does_not_fit_leaves_no_trainer(self):
        with self.assertRaisesRegex(ValueError, "left out on purpose"):
            self.build("guided", profile=self.profile())
        self.assertEqual([path.name for path in self.folder.glob("out-*/*")], ["build-log.txt"])

    def test_the_proof_uses_the_lists_that_the_manifest_names(self):
        profile = self.profile()
        manifest = tool.read_json(profile / "manifest.json")
        (profile / "functions.json").rename(profile / "lists.json")
        manifest["function_lists"]["file"] = "lists.json"
        tool.write_json(profile / "manifest.json", manifest)
        # Nobody has checked this file.
        tool.write_json(profile / "functions.json", {"left_out": [], "ran": []})
        _, receipt, _ = self.build("guided", profile=profile, log=self.FITS)
        self.assertEqual((receipt["fit"]["left_out_on_purpose"], receipt["fit"]["of_them_guided"]), (1, 1))

    def test_a_final_build_takes_only_a_profile_that_changed_no_result_file(self):
        profile, file = self.profile(), self.folder / "comparison.json"
        counts = tool.digest(profile / "trainer.profdata")
        good = {"source": SOURCE, "differences": {}, "result_files": {"basic": 40, "table": 40},
                "kinds": {"plain": "plain", "guided": "guided"}, "profile_sha256": {"plain": None, "guided": counts}}
        tool.write_json(file, good)
        _, receipt, _ = self.build("guided", profile=profile, log=self.FITS, comparison=file)
        self.assertEqual(receipt["comparison_sha256"], tool.digest(file))
        for message, bad in (("other result files", {"differences": {"basic-1-guided": ["x"]}}),
                             ("other result files", {"result_files": {"basic": 40}}),
                             ("other result files", {"result_files": {"basic": 40, "table": 0}}),
                             ("another profile", {"source": dict(SOURCE, commit="e" * 40)}),
                             ("another profile", {"profile_sha256": {"plain": None, "guided": "0" * 64}}),
                             ("another profile", {"profile_sha256": {"plain": counts, "guided": "0" * 64}}),
                             ("another profile", {"kinds": {"plain": "guided", "guided": "guided"},
                                                  "profile_sha256": {"plain": "0" * 64, "guided": counts}}),
                             ("another profile", {"kinds": {"plain": "guided", "guided": "guided"},
                                                  "profile_sha256": {"plain": counts, "guided": counts}})):
            tool.write_json(file, good | bad)
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, message):
                self.build("guided", target_cpu="x86-64-v3", profile=profile, log=self.FITS, comparison=file)
        tool.write_json(file, good)
        with self.assertRaisesRegex(ValueError, "another profile"):
            self.build("plain", comparison=file)

    def test_a_profile_of_another_source_compiler_or_file_is_refused(self):
        profile = self.profile(cpu="")
        tool.read_profile(profile, SOURCE, "rustc -vV", "")
        tool.read_profile(profile, dict(SOURCE, commit="e" * 40), "rustc -vV", "")
        for source, rustc in ((dict(SOURCE, tree="e" * 40), "rustc -vV"), (dict(SOURCE, changed_files=1), "rustc -vV"),
                              (SOURCE, "rustc 2")):
            with self.subTest(source=source, rustc=rustc), self.assertRaises(ValueError):
                tool.read_profile(profile, source, rustc, "")
        manifest = tool.read_json(profile / "manifest.json")
        for built in ({"command": [one for one in tool.COMMAND if one not in ("--target", tool.TARGET)]},
                      {"settings": dict(tool.SETTINGS, CARGO_PROFILE_RELEASE_LTO="fat")}):
            tool.write_json(profile / "manifest.json", manifest | {"build": manifest["build"] | built})
            with self.subTest(built=built), self.assertRaisesRegex(ValueError, "another Cargo command"):
                tool.read_profile(profile, SOURCE, "rustc -vV", "")
        tool.write_json(profile / "manifest.json", manifest)
        for file in ("trainer.profdata", "functions.json"):
            before = (profile / file).read_bytes()
            (profile / file).write_bytes(before + b" ")
            with self.subTest(file=file), self.assertRaisesRegex(ValueError, file):
                tool.read_profile(profile, SOURCE, "rustc -vV", "")
            (profile / file).write_bytes(before)

    def test_the_recording_and_the_guided_build_need_the_same_processor_type(self):
        for number, (recorded, built) in enumerate((("", "x86-64-v3"), ("x86-64-v3", ""), ("x86-64-v3", "x86-64-v4"))):
            self.folder /= str(number)
            self.folder.mkdir()
            with self.subTest(recorded=recorded, built=built), self.assertRaisesRegex(ValueError, "for processor type"):
                self.build("guided", target_cpu=built, profile=self.profile(cpu=recorded))

    def test_a_program_is_checked_against_its_receipt(self):
        _, _, output = self.build("plain")
        tool.read_program(output)
        receipt = tool.read_json(output / "build.json")
        for change in ({"command": ["cargo", "build"]}, {"settings": {}}, {"source": dict(SOURCE, changed_files=2)},
                       {"programs": receipt["programs"] | {tool.TRAINER: "0"}},
                       {"programs": receipt["programs"] | {tool.WRITER: "0"}}):
            tool.write_json(output / "build.json", receipt | change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                tool.read_program(output)


class FitTests(Case):
    LISTS = {"left_out": [name("loops", n) for n in range(20)],
             # A generic function: one path, two hashes.
             "ran": [name(f"part{n}", 100 + n, "mtg_kernel.1a2b-cgu.0;") for n in range(100)]
             + [name("generic", 1), name("generic", 2), "mtg_kernel.1a2b-cgu.0;_ZN4core3fmt17h0000000000000001E"]}

    def fit(self, without, inside=None, extra=""):
        """The proof for a build whose log names the functions in `without` and whose trainer contains `inside`."""
        tool.write_json(self.folder / "lists.json", self.LISTS)
        log = self.folder / "log.txt"
        log.write_text("".join(f"warning: x.rs: no profile data available for function {one}\n" for one in without) + extra)
        with patch.object(tool, "functions_in", return_value=set(self.INSIDE if inside is None else inside)):
            return tool.check_fit(log, self.folder / "lists.json", "trainer")

    # The compiler puts some functions into their callers, so the trainer lacks them.
    HOT = [name(f"part{n}", 100 + n) for n in range(80)]
    INSIDE = LISTS["left_out"][:10] + HOT + [name("generic", 1), name("new", 1)]

    def test_a_profile_fits_if_the_compiler_names_only_the_left_out_and_new_functions(self):
        report = self.fit(self.LISTS["left_out"] + [name("generic", 3), name("new", 1), "_ZN4core3fmt17h0000000000000009E"])
        self.assertEqual({key: report[key] for key in report if key != "not_guided"}, {
            "left_out_on_purpose": 10, "of_them_without_counts": 10, "ran_in_the_recording": 100,
            "of_them_in_the_trainer": 80, "of_them_guided": 80})

    def test_a_compiler_that_says_nothing_proves_nothing(self):
        with self.assertRaisesRegex(ValueError, "left out on purpose"):
            self.fit([])

    def test_the_names_of_another_cargo_command_do_not_fit(self):
        # Another command changes every hash.
        loops, hot = [name("loops", 500 + n) for n in range(20)], [name(f"part{n}", 900 + n) for n in range(80)]
        with self.assertRaisesRegex(ValueError, "left out on purpose"):
            self.fit(loops + hot, loops + hot)
        # A log can name the left out functions for another program of the same build.
        with self.assertRaisesRegex(ValueError, "left out on purpose"):
            self.fit(self.LISTS["left_out"] + loops + hot, loops + hot)
        for hot in (hot, [name(f"moved{n}", n) for n in range(80)]):
            for named in (hot, []):
                with self.subTest(hot=hot[0], named=len(named)), self.assertRaisesRegex(ValueError, "did not reach"):
                    self.fit(self.LISTS["left_out"] + named, self.LISTS["left_out"] + hot)

    def test_a_function_that_ran_and_has_no_counts_does_not_fit(self):
        self.fit(self.LISTS["left_out"] + self.HOT[:4])
        with self.assertRaisesRegex(ValueError, "did not reach"):
            self.fit(self.LISTS["left_out"] + self.HOT[:5])

    def test_a_program_with_only_a_part_of_the_functions_proves_nothing(self):
        self.fit(self.LISTS["left_out"], self.LISTS["left_out"] + self.HOT[:50])
        with self.assertRaisesRegex(ValueError, "did not reach"):
            self.fit(self.LISTS["left_out"], self.LISTS["left_out"] + self.HOT[:49])

    def test_a_changed_source_does_not_fit(self):
        with self.assertRaisesRegex(ValueError, "another version of the source"):
            self.fit(self.LISTS["left_out"], extra="warning: function control flow change detected (hash mismatch) f\n")

    def test_the_functions_of_a_program_come_from_its_symbols(self):
        listing = "_ZN1a17h1E T 1000 20\n_ZN1b17h2E t 1020 20\nweak W 1040 20\ndata D 2000 8\nend_mark B 3000\nzero r 0\n"
        with patch.object(tool, "output_of", return_value=listing) as call:
            self.assertEqual(tool.functions_in("trainer"), {"_ZN1a17h1E", "_ZN1b17h2E", "weak"})
        self.assertEqual(call.call_args.args[0], "nm")


class CardTests(Case):
    def test_the_halves_share_no_card_and_every_card_left_out_has_a_reason(self):
        halves = tool.read_cards()
        data = tool.read_json(tool.HERE / "cards.json")
        self.assertEqual(set(halves), {"recording", "timing"})
        self.assertFalse(set(halves["recording"]["cards"]) & set(halves["timing"]["cards"]))
        self.assertEqual(sum(len(half["cards"]) for half in halves.values()) + len(data["cannot_play_yet"]), 540)
        self.assertEqual([half["first_number"] for half in halves.values()], [2026122400001, 2026122500001])

    def test_no_card_is_on_the_real_cube_list(self):
        real = tool.read_json(tool.HERE.parents[1] / "data/cube_v1/mtgo_vintage_cube_20261007.json")["cards"]
        data = tool.read_json(tool.HERE / "cards.json")
        for half in ("recording", "timing"):
            self.assertFalse({card["name"] for card in real} & set(data[half]["cards"]), half)

    def test_a_bad_card_file_is_refused(self):
        def data(**change):
            return {"cannot_play_yet": {"B": "reason"}, "recording": {"first_number": 1, "cards": ["A", "B"]},
                    "timing": {"first_number": 9, "cards": ["C"]}} | change
        path = self.folder / "cards.json"
        tool.write_json(path, data())
        self.assertEqual(tool.read_cards(path)["recording"]["cards"], ["A"])
        for change in ({"cannot_play_yet": {"B": ""}}, {"cannot_play_yet": {"D": "reason"}}, {"more": {}},
                       {"timing": {"first_number": 9, "cards": ["A"]}}):
            tool.write_json(path, data(**change))
            with self.subTest(change=change), self.assertRaises(ValueError):
                tool.read_cards(path)


class PlayTests(Case):
    def script(self, text):
        path = self.folder / "script.py"
        path.write_text(text)
        return path

    def test_a_run_ends_stops_or_hangs(self):
        log, environment = self.folder / "log.txt", dict(tool.os.environ)
        for text, quiet, expected in (("print('x')", 60, True), ("raise SystemExit(1)", 60, False),
                                      ("import time\ntime.sleep(60)", 0.6, None)):
            with self.subTest(text=text):
                self.assertIs(tool.play(sys.executable, self.script(text), environment, log, quiet), expected)
        endless = "import sys, time\nwhile True:\n    print('x', file=sys.stderr, flush=True)\n    time.sleep(0.05)"
        with self.assertRaisesRegex(RuntimeError, "did not end within 1 s"):
            tool.play(sys.executable, self.script(endless), environment, log, 60, 1)

    def run_files(self, complete=1):
        """A run of two updates with four games each, `complete` of them done."""
        games = [[{"episode": {"seed": 10 * update + game, "id": f"u{update}-g{game}"}} for game in range(4)]
                 for update in range(2)]
        output = self.folder / "run"
        config = self.folder / "config.json"
        tool.write_json(config, {"output_directory": str(output), "iterations": [{"episodes": one} for one in games]})
        for update in range(complete):
            (output / f"iterations/{update:06}").mkdir(parents=True)
            (output / f"iterations/{update:06}/complete.json").write_text("{}")
        collect = output / "iterations/000001/attempt-000000/collect"
        collect.mkdir(parents=True, exist_ok=True)
        (collect / "episode-0001.json").write_text("")
        return config

    def test_the_refused_game_is_named(self):
        config, log = self.run_files(), self.folder / "log.txt"
        log.write_text("collect parallel episode 1/4 u0-g0\nnative expanded training: collector 2, episode 3: "
                       "V9 actor-visible encoding: ObservationContract; decision=Long { step: 1 }\n")
        self.assertEqual(tool.refused_games(config, log, False), {13: "V9 actor-visible encoding: ObservationContract"})
        not_ended = tool.REFUSALS[1]
        log.write_text(f"native expanded training: collector 0, episode 2: {not_ended}\n")
        self.assertEqual(tool.refused_games(config, log, False), {12: not_ended})
        source = ROOT / "mtg-kernel/src"
        self.assertIn(f'"{not_ended}"', (source / "expanded_deck_training_v1.rs").read_text(encoding="utf-8"))
        policy = (source / "sideboard_play_policy_v1.rs").read_text(encoding="utf-8")
        self.assertIn('format!("{generation} actor-visible encoding: {error:?}; decision={decision:?}")', policy)
        self.assertIn('SelectionErrorV1::encoding_v1(error, "V9", decision)', policy)

    def test_a_fault_during_a_game_is_not_a_refusal(self):
        config, log = self.run_files(), self.folder / "log.txt"
        refused = "collector 1, episode 2: V9 actor-visible encoding: ObservationContract; decision=Long"
        for fault in ("disk full", "collector 2, episode 3: No space left on device (os error 28)",
                      "collector 2, episode 3: worker panicked",
                      "collector 2, episode 3: V9 visible tensorization: Shape; decision=Long",
                      "collector 2, episode 3: invalid native output; decision=Long",
                      f"{refused}\ncollector 2, episode 3: worker panicked"):
            log.write_text(f"native expanded training: {fault}\n")
            with self.subTest(fault=fault), self.assertRaises(RuntimeError) as raised:
                tool.refused_games(config, log, False)
            self.assertIn("not because it refused a game:\n", str(raised.exception))
            self.assertIn(fault, str(raised.exception))

    def test_a_game_that_never_ends_is_a_fault_and_the_open_games_are_named(self):
        config, log = self.run_files(), self.folder / "log.txt"
        log.write_text("".join(f"collect parallel episode {game + 1}/4 u{update}-g{game}\n"
                               for update, game in ((0, 0), (0, 3), (1, 1), (1, 2), (1, 3))))
        with self.assertRaisesRegex(RuntimeError, r"these games are open: \[12, 13\]\. .*cannot_play_yet"):
            tool.refused_games(config, log, None)

    def test_every_program_has_a_time_limit(self):
        with patch.object(tool.subprocess, "run") as run:
            tool.write_inputs("writer", ".", {"cards": [], "first_number": 1}, 2, {}, self.folder / "try", {})
            with self.assertRaisesRegex(RuntimeError, "no proof of its vector code"):
                tool.settle("trainer", self.folder / "tanh", self.folder / "aside")
        self.assertEqual([call.kwargs["timeout"] for call in run.call_args_list], [tool.MOST_SECONDS] * 2)

    def test_a_failure_after_the_last_update_is_not_a_game(self):
        config, log = self.run_files(complete=2), self.folder / "log.txt"
        log.write_text("collector 0, episode 1: late\n")
        with self.assertRaisesRegex(RuntimeError, "after its last update"):
            tool.refused_games(config, log, False)

    def play_all(self, bad, most):
        """Every run stops at the first game of `bad` that is not left out yet."""
        asked = []

        def write_inputs(writer, repository, half, updates, left_out, folder, environment):
            asked.append(sorted(left_out))
            (folder / "inputs").mkdir(parents=True)
            return folder / "inputs"

        def play(trainer, config, environment, log):
            Path(environment["LLVM_PROFILE_FILE"]).write_text("counts")
            return not set(bad) - set(asked[-1])

        def refused(config, log, ended):
            return {min(set(bad) - set(asked[-1])): "refused"}
        with patch.object(tool, "write_inputs", write_inputs), patch.object(tool, "play", play), \
                patch.object(tool, "refused_games", refused), patch.object(tool, "MOST_LEFT_OUT", most):
            left_out, last = tool.play_all("trainer", "writer", ".", {"first_number": 1}, 2, self.folder / "work", {})
        return asked, left_out, sorted(path.name for path in last.glob("*.profraw")), last

    def test_refused_games_are_left_out_and_the_recording_starts_again(self):
        asked, left_out, raw, last = self.play_all([5, 8], 4)
        self.assertEqual(asked, [[], [5, 6], [5, 6, 7, 8]])
        other = "the other game of its pair was refused"
        self.assertEqual(left_out, {5: "refused", 6: other, 7: other, 8: "refused"})
        # Only the raw profiles of the last, complete try are left.
        self.assertEqual(raw, ["basic.profraw", "table.profraw"])
        self.assertEqual([path.name for path in last.parent.iterdir()], ["try-2"])

    def test_too_many_refused_games_are_an_error(self):
        with self.assertRaisesRegex(RuntimeError, "more than 3 games"):
            self.play_all([5, 8], 3)


class RecordTests(Case):
    ALL = ["file;hot", "cold", "native_policy_train_step_v1_loop"]

    def output_of(self, *command, **_):
        command = list(map(str, command))
        if command[1] == "--version":
            return "LLVM version 1"
        names = self.ALL if command[-1].endswith("recorded.profdata") else self.ALL[:2]
        if "--all-functions" in command:
            return "Counters:\n" + "".join(f"  {one}:\n    Hash: 0x1\n    Counters: 2\n" for one in names) + "Total functions: 9"
        if "--covered" in command:
            return "\n".join(one for one in names if one != "cold")
        return f"Instrumentation level: IR\nTotal functions: {len(names)}"

    def record(self, **change):
        built = {"kind": "recording", "source": SOURCE, "command": list(tool.COMMAND), "settings": tool.SETTINGS,
                 "flags": ["-Cx"], "rustc": "r", "cargo": "c", "programs": {tool.TRAINER: "t"}} | change
        commands = []

        def run(command, check):
            commands.append(command)
            Path(command[command.index("-o") + 1]).write_text(command[-1])
        with patch.object(tool, "read_program", return_value=built), patch.object(tool, "source_of", return_value=SOURCE), \
                patch.object(tool, "profile_tool", return_value="profdata"), patch.object(tool, "settle", return_value={}), \
                patch.object(tool, "play_all", return_value=({8: "refused"}, self.folder / "try-1")), \
                patch.object(tool, "output_of", self.output_of), patch.object(tool.subprocess, "run", run):
            manifest = tool.record(self.folder / "program", self.folder, self.folder / "work", self.folder / "out", 10)
        return commands, manifest

    def test_the_two_recordings_are_merged_and_the_number_loops_left_out(self):
        (first, second), _ = self.record()
        self.assertEqual(first[-2:], [str(self.folder / "try-1/basic.profraw"), str(self.folder / "try-1/table.profraw")])
        (option,) = [one for one in second if one.startswith("--no-function=")]
        self.assertEqual(option.partition("=")[2].split("|"), list(tool.LEFT_OUT))
        self.assertEqual(second[-1], str(self.folder / "out/recorded.profdata"))

    def test_the_manifest_describes_the_profile(self):
        _, manifest = self.record()
        out = self.folder / "out"
        self.assertEqual(manifest, tool.read_json(out / "manifest.json"))
        self.assertEqual(manifest["profile"], {"file": "trainer.profdata", "functions": 2, "ran": 1,
                                               "sha256": tool.digest(out / "trainer.profdata")})
        self.assertEqual((manifest["recorded"]["functions"], manifest["recorded"]["ran"]), (3, 2))
        self.assertEqual(manifest["games"]["left_out"], {"8": "refused"})
        self.assertEqual(manifest["source"], SOURCE)
        self.assertEqual(manifest["cards"]["sha256"], tool.digest(tool.HERE / "cards.json"))
        self.assertEqual(manifest["build"]["command"], list(tool.COMMAND))
        self.assertEqual(tool.read_json(out / "functions.json"),
                         {"left_out": ["native_policy_train_step_v1_loop"], "ran": ["file;hot"]})
        self.assertEqual(manifest["function_lists"]["sha256"], tool.digest(out / "functions.json"))

    def test_only_a_recording_trainer_of_this_checkout_records(self):
        for change in ({"kind": "plain"}, {"source": dict(SOURCE, tree="e" * 40)}):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "this checkout"):
                self.record(**change)

    def test_a_profile_without_a_left_out_function_is_refused(self):
        with patch.object(self, "ALL", ["file;hot", "cold"]), self.assertRaisesRegex(RuntimeError, "no number loop"):
            self.record()


class CompareTests(Case):
    def compare(self, change=None, programs=("portable", "plain", "guided"), receipts=None):
        """`change(name, files)` alters what a program writes. Returns the report and the order of the runs.

        The made-up hash of a trainer is the name of its folder."""
        order, clock = [], iter(range(1, 1000))

        def write_run(output, program):
            salt = next(clock)
            speed = {"portable": 10, "plain": 8, "guided": 6}[program]
            for update in range(3):
                base = f"iterations/{update:06}/"
                receipt = output / base / "attempt-000000/update/update.json"
                # The two workers share the four games in another way each time.
                games = [[number, salt + number] for number in range(4)]
                workers = [{"worker": one, "completed_episodes": len(own), "busy_seconds": salt, "episode_seconds": own}
                           for one, own in enumerate((games[:salt % 5], games[salt % 5:]))]
                files = {"run.json": {"executable_sha256": program, "git_commit": "c",
                                      "config": {"rate": 1, "postboard": False, "step": 0}},
                         "run.lock": "",
                         base + "attempt-000000/collect/collection.json": {"collection_worker_timings": workers},
                         base + "attempt-000000/update/update.json": {
                             "loss": 0.5, "input_read_seconds": salt,
                             "worker_timings": [{"worker": 0, "completed_groups": 7, "busy_wall_seconds": salt}]},
                         base + "attempt-000000/update/checkpoint.bin": "weights",
                         base + "complete.json": {"update": {"path": str(receipt), "sha256": ""}, "rules": 96}}
                if change:
                    change(program, files)
                for path, value in files.items():
                    (output / path).parent.mkdir(parents=True, exist_ok=True)
                    if path.endswith("complete.json"):
                        value["update"]["sha256"] = value["update"]["sha256"] or tool.digest(receipt)
                    (output / path).write_text(value if isinstance(value, str) else json.dumps(value))
                done = 1_000_000_000 * (1000 + speed * update)
                tool.os.utime(output / base / "complete.json", ns=(done, done))

        def play(trainer, config, environment, log, quiet=0):
            program = trainer.parent.name
            order.append((config.stem, program))
            log.write_text("")
            write_run(config.parent / "run", program)
            return True

        def play_all(trainer, writer, repository, half, updates, work, environment):
            (work / "last/inputs").mkdir(parents=True)
            return {7: "refused"}, work / "last"

        def read_program(folder):
            guided = folder.name == "guided"
            return {"kind": "guided" if guided else "plain", "source": SOURCE, "flags": [],
                    "profile_sha256": "counts" if guided else None,
                    "programs": {tool.TRAINER: folder.name}} | (receipts or {}).get(folder.name, {})
        with patch.object(tool, "play", play), patch.object(tool, "play_all", play_all), \
                patch.object(tool, "settle", return_value={}), patch.object(tool, "read_program", read_program):
            results = self.folder / f"results-{len(list(self.folder.iterdir()))}"
            report = tool.compare({one: self.folder / one for one in programs}, self.folder, results.with_name(results.name + "-work"),
                                  results, 3, 2)
        return report, order

    def test_programs_take_turns_and_only_times_and_program_names_may_differ(self):
        report, order = self.compare()
        turns = ["portable", "plain", "guided", "guided", "plain", "portable"]
        self.assertEqual(order, [(case, one) for case in tool.CASES for one in turns])
        self.assertEqual(report["differences"], {})
        self.assertEqual(report["result_files"], {"basic": 14, "table": 14})
        self.assertEqual(report["ratio_to_portable"]["basic"], {"plain": 0.8, "guided": 0.6})
        self.assertEqual(report["seconds_per_update"]["table"]["guided"], [6.0, 6.0])
        self.assertEqual(report["games_left_out"], {"7": "refused"})
        self.assertEqual(report["profile_sha256"], {"portable": None, "plain": None, "guided": "counts"})
        self.assertEqual(report["kinds"], {"portable": "plain", "plain": "plain", "guided": "guided"})
        self.assertEqual(report["fields_not_compared"], [
            "collection.json: collection_worker_timings (share of each worker)",
            "complete.json: update.sha256 (hash of a receipt that holds times)", "run.json: executable_sha256 (program)",
            "update.json: input_read_seconds (time)", "update.json: worker_timings (share of each worker)"])

    def altered(self, kind):
        """What a faulty guided trainer writes."""
        update = "attempt-000000/update/"

        def change(program, files):
            if program != "guided":
                return
            for path in list(files):
                if kind == "bytes" and path.endswith("checkpoint.bin"):
                    files[path] = "weights!"
                elif kind == "loss" and path.endswith(update + "update.json"):
                    files[path]["loss"] = 0.25
                elif kind == "no time" and path.endswith(update + "update.json"):
                    del files[path]["input_read_seconds"]
                elif kind == "fewer jobs" and path.endswith(update + "update.json"):
                    files[path]["worker_timings"][0]["completed_groups"] = 6
                elif kind == "fewer games" and path.endswith("collection.json"):
                    worker = max(files[path]["collection_worker_timings"], key=lambda one: one["completed_episodes"])
                    worker["completed_episodes"] -= 1
                    worker["episode_seconds"].pop()
                elif kind == "count of a worker" and path.endswith("collection.json"):
                    one, other = files[path]["collection_worker_timings"]
                    one["completed_episodes"] += 1
                    other["completed_episodes"] -= 1
                elif kind == "true as time of a game" and path.endswith("collection.json"):
                    max(files[path]["collection_worker_timings"],
                        key=lambda one: one["completed_episodes"])["episode_seconds"][0][1] = True
                elif kind == "same game twice" and path.endswith("collection.json"):
                    for worker in files[path]["collection_worker_timings"]:
                        worker["episode_seconds"] = [[max(1, number), 1] for number, _ in worker["episode_seconds"]]
                elif kind == "no time of a worker" and path.endswith("collection.json"):
                    del files[path]["collection_worker_timings"][1]["busy_seconds"]
                elif kind == "no number as time" and path.endswith(update + "update.json"):
                    files[path]["worker_timings"][0]["busy_wall_seconds"] = None
                elif kind == "true as time" and path.endswith(update + "update.json"):
                    files[path]["input_read_seconds"] = True
                elif kind == "0 for false" and path == "run.json":
                    files[path]["config"]["postboard"] = 0
                elif kind == "false for 0" and path == "run.json":
                    files[path]["config"]["step"] = False
                elif kind == "1.0 for 1" and path == "run.json":
                    files[path]["config"]["rate"] = 1.0
                elif kind == "setting" and path == "run.json":
                    files[path]["config"]["rate"] = 2
                elif kind == "commit" and path == "run.json":
                    files[path]["git_commit"] = "e"
                elif kind == "missing" and path.endswith("checkpoint.bin"):
                    del files[path]
                elif kind == "no lock" and path == "run.lock":
                    del files[path]
                elif kind == "second lock" and path == "run.lock":
                    files["iterations/run.lock"] = ""
                elif kind == "hash of a receipt" and path.endswith("complete.json"):
                    files[path]["update"]["sha256"] = "0" * 64
                elif kind == "hash of the program" and path == "run.json":
                    files[path]["executable_sha256"] = "plain"
        return change

    def test_a_real_difference_is_found(self):
        for kind in ("bytes", "loss", "no time", "fewer jobs", "fewer games", "same game twice", "no time of a worker",
                     "no number as time", "true as time", "true as time of a game", "0 for false", "false for 0", "1.0 for 1",
                     "setting", "commit",
                     "missing", "no lock", "second lock"):
            with self.subTest(kind=kind):
                report, _ = self.compare(self.altered(kind))
                self.assertEqual(sorted(report["differences"]),
                                 [f"{case}-{turn}-guided" for case in tool.CASES for turn in (1, 2)])

    def test_a_receipt_with_a_wrong_hash_or_count_is_a_fault(self):
        for kind, message in (("hash of a receipt", "update names another hash than the one of .*update.json"),
                              ("hash of the program", "run.json names another program"),
                              ("count of a worker", "worker 0 counts . games and lists .")):
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, message):
                self.compare(self.altered(kind))

    def test_a_difference_fails_the_command(self):
        for found, expected in (({}, None), ({"x": ["y"]}, "different results")):
            with patch.object(tool, "compare", return_value={"differences": found}):
                arguments = ["compare", "--program", "a=x", "--program", "b=y", "--work", "w", "--output", "o"]
                if expected is None:
                    tool.main(arguments)
                else:
                    with self.assertRaisesRegex(SystemExit, expected):
                        tool.main(arguments)

    def test_a_guided_trainer_is_compared_with_a_plain_one_of_the_same_source(self):
        for message, options in (
                ("a plain one", {"programs": ("plain",)}), ("a plain one", {"programs": ("portable", "plain")}),
                ("a plain one", {"programs": ("guided", "plain")}), ("a plain one", {"receipts": {"plain": {"kind": "recording"}}}),
                ("same source", {"receipts": {"guided": {"source": dict(SOURCE, tree="e" * 40)}}}),
                ("same file", {"receipts": {"guided": {"programs": {tool.TRAINER: "plain"}}}})):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, message):
                self.compare(**options)


class WorkflowTests(unittest.TestCase):
    def test_only_the_tool_calls_cargo(self):
        for path in (WORKFLOW, ACTION):
            code = "\n".join(line for line in path.read_text(encoding="utf-8").splitlines()
                             if not line.lstrip().startswith(("#", "name:", "description:")))
            self.assertNotRegex(code, r"\bcargo (?!registry)|RUSTFLAGS|CARGO_PROFILE", path.name)
        self.assertEqual(ACTION.read_text(encoding="utf-8").count("trainer_profile.py build"), 1)
        self.assertEqual(WORKFLOW.read_text(encoding="utf-8").count("uses: ./.github/actions/trainer-program\n"), 2)

    def test_the_workflow_reads_only_and_starts_by_hand(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        head, jobs = text.split("\njobs:\n")
        self.assertEqual(re.findall(r"^  (\w+):$", head.split("'on':\n")[1].split("\nrun-name:")[0], re.M), ["workflow_dispatch"])
        self.assertIn("\npermissions:\n  contents: read\n", head)
        self.assertIn("\ncache-mode: read\n", head)
        self.assertNotRegex(text + ACTION.read_text(encoding="utf-8"), r"actions/cache@|actions/cache/save|secrets\.")
        # Text from the inputs reaches a shell only through the environment.
        for script in re.findall(r"run: \|\n((?: {10,}.*\n|\n)+)", jobs):
            self.assertNotIn("${{", script)

    def test_the_default_is_no_processor_type_and_only_the_portable_trainer_ignores_it(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        choice = text.split("      target_cpu:\n")[1].split("      check:\n")[0]
        self.assertIn("          - none\n          - x86-64-v3\n        default: none\n", choice)
        self.assertEqual(re.findall(r"target-cpu: (.*)", text), [
            "${{ (matrix.program != 'portable' && inputs.target_cpu != 'none') && inputs.target_cpu || '' }}",
            "${{ inputs.target_cpu != 'none' && inputs.target_cpu || '' }}"])

    def test_the_comparison_names_its_trainers_so_that_none_can_be_missing(self):
        check = WORKFLOW.read_text(encoding="utf-8").split("\n  check:\n")[1]
        self.assertIn("PROGRAMS: ${{ (inputs.portable && inputs.target_cpu != 'none') && 'portable plain guided' || "
                      "'plain guided' }}\n", check)
        self.assertIn("          for name in $PROGRAMS; do\n"
                      '            programs+=(--program "$name=$RUNNER_TEMP/programs/trainer-$name")\n'
                      "          done\n", check)

    def test_every_job_builds_the_commit_that_was_looked_up(self):
        jobs = WORKFLOW.read_text(encoding="utf-8").split("\njobs:\n")[1]
        parts = re.split(r"^  ([a-z]+):\n", jobs, flags=re.M)
        found = dict(zip(parts[1::2], parts[2::2]))
        self.assertEqual(list(found), ["commit", "programs", "record", "guided", "check"])
        lookup = (ROOT / ".github/workflows/focused-tests.yml").read_text(encoding="utf-8")
        branch_only, script = found["commit"].split("        run: |\n")[1:]
        self.assertIn("exit 1", branch_only)
        self.assertIn("        if: github.ref_type != 'branch' || github.run_attempt != 1\n", found["commit"])
        self.assertIn(script.strip(), lookup)
        for job, body in found.items():
            if job != "commit":
                with self.subTest(job=job):
                    self.assertRegex(body, r"needs: (commit|\[commit, .*\])\n")
                    self.assertIn("    env:\n      COMMIT: ${{ needs.commit.outputs.sha }}\n", body)
                    # The first step gets the code, and the second one checks it before any of it runs.
                    first, second = re.split(r"^ {6}- name: ", body.split("    steps:\n")[1], flags=re.M)[1:3]
                    self.assertIn("uses: actions/checkout@", first)
                    self.assertIn("ref: ${{ env.COMMIT }}\n", first)
                    self.assertIn('run: |\n          [ "$(git rev-parse HEAD)" = "$COMMIT" ] || {', second)
                    self.assertIn("exit 1; }", second)
                    self.assertEqual(body.count("uses: actions/checkout@"), 1)
                    # A step that always runs would otherwise also run after a failed check.
                    for step in re.split(r"^ {6}- name: ", body, flags=re.M)[1:]:
                        if "if: always()" in step and "uses: actions/" not in step:
                            self.assertIn("        if: always() && steps.memory_guard.outcome == 'success'\n", step)
                            self.assertIn("        id: memory_guard\n        uses: ./.github/actions/memory-guard\n", body)


if __name__ == "__main__":
    unittest.main()
