import copy
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import survey_synth as synth

TOOLS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(TOOLS))
import survey_common as c
import survey_reader as reader


class ReaderTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.verdict = self.root / "verdict.json"
        self.enterContext(patch.object(c, "BOUNDARY", 5000))
        self.enterContext(patch.object(c, "KNOWN", {5100}))

    def command(self, mode, specs):
        return [mode, "--out", str(self.verdict),
                *(v for pair in specs for v in ("--run", *pair))]

    def check_runs(self, runs, codes=(), mode="confirmation", edit=None):
        specs = [r.write(edit) for r in runs]
        return self.check_specs(specs, codes, mode)

    def check_specs(self, specs, codes=(), mode="confirmation"):
        self.verdict.unlink(missing_ok=True)
        rc = reader.main(self.command(mode, specs))
        raw = self.verdict.read_bytes()
        obj = json.loads(raw)
        self.assertEqual(raw, synth.dump(obj))
        self.assertEqual([r["code"] for r in obj["reasons"]], list(codes), obj["reasons"])
        expected = "clean" if not codes else "void" if codes[0] in reader.VOIDS else "refused"
        self.assertEqual(obj["result"], expected)
        self.assertEqual(rc, dict(clean=0, refused=2, void=3)[expected])
        if codes or obj["purpose"] == "rehearsal" or obj["rules"]["status"] == "draft":
            self.assertIs(obj["eligible"], False)
        if codes or mode != "survey":
            self.assertIsNone(obj["names"])
        if codes or mode != "confirmation":
            self.assertIsNone(obj["zero_stops"])
        return obj

    def batch(self, **kwargs):
        return [synth.Run(self.root, "two", "screen", 2, **kwargs),
                synth.Run(self.root, "one", "screen", 1, **kwargs),
                synth.Run(self.root, "rep", "repeat", 1, **kwargs),
                synth.Run(self.root, "end", "final", 1, offset=4, **kwargs)]

    def test_isolated_and_bad_command(self):
        run = synth.Run(self.root)
        args = self.command("confirmation", [run.write()])
        def call(*params):
            return subprocess.run([sys.executable, "-I", "-B", TOOLS / "survey_reader.py", *params],
                                  capture_output=True, cwd=self.root)
        for bad in (args[:-1], args[:-1] + ["abc"], ["bad", *args[1:]], [*args, "--out", "out"]):
            self.assertEqual(call(*bad).returncode, 2)
            self.assertFalse(self.verdict.exists())
        result = call(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        obj = json.loads(self.verdict.read_bytes())
        self.assertTrue(obj["zero_stops"])
        self.assertFalse(obj["eligible"])
        self.assertEqual(call(*args).returncode, 2)
        self.assertEqual(json.loads(self.verdict.read_bytes()), obj)

    def test_sets_eligibility_tie_and_names(self):
        c.BOUNDARY = 900
        runs = self.batch(kinds=("refusal_encoding", "terminal_halted"), purpose="survey", signed=True)
        for run in runs:
            run.rules["name_phases"] = ["screen", "final"]
        screen = self.check_runs(runs[:3], mode="screen")
        self.assertEqual(screen["width"], 1)
        self.assertTrue(screen["eligible"])
        self.assertEqual([r["games"] for r in screen["runs"]], [2, 2, 1])
        self.assertEqual(screen["runs"][0]["classes"],
                         dict(dict.fromkeys(["natural", *synth.STAGES], 0), terminal_halted=1, refusal_encoding=1))
        survey = self.check_runs(runs[::-1], mode="survey")
        self.assertTrue(survey["eligible"])
        self.assertEqual(survey["width"], 1)
        run = runs[0]
        expected = [dict(name=k, on_list=k in run.names.values(), games=[1000, 1004])
                    for k in sorted(["Live", "Shown", run.names[run.a], run.names[run.b]])]
        sourced = [dict(name=k, on_list=k != "Live", games=[1000, 1001, 1004, 1005])
                   for k in sorted(["Live", run.names[run.a]])]
        self.assertEqual(survey["names"], dict(cards=expected, last_applied=[], last_sourced=sourced))
        for run in runs:
            run.rules.update(name_fields=["last_applied"], name_phases=["final"])
        self.assertEqual(self.check_runs(runs, mode="survey")["names"], {"last_applied": []})
        for run in runs:
            run.rules.update(status="draft", approval_sha256=None)
        refused = self.check_runs(runs, ["mismatch"] * 4, "survey")
        self.assertEqual(refused["width"], 1)
        self.assertEqual(refused["rules"]["status"], "draft")

    def test_applied_names_and_repeat_exclusion(self):
        runs = self.batch(kinds=("terminal_halted",), steps=3)
        survey = self.check_runs(runs, mode="survey")
        expected = [dict(name=k, games=[1004], on_list=k != "Live")
                    for k in sorted(["Live", runs[0].names[runs[0].a]])]
        self.assertEqual(survey["names"]["last_applied"], expected)
        self.assertEqual(survey["names"]["last_sourced"], expected)

    def test_confirmation(self):
        c.BOUNDARY = 900
        for kind in ("natural", "terminal_halted"):
            run = synth.Run(self.root, kind, kinds=(kind,), purpose="confirmation", signed=True)
            result = self.check_runs([run])
            self.assertIs(result["eligible"], kind == "natural")
            self.assertIs(result["zero_stops"], kind == "natural")
            self.assertIsNone(result["width"])

    def test_all_classes_and_void_reasons(self):
        for kind in ("natural", *synth.STAGES):
            with self.subTest(kind=kind):
                run = synth.Run(self.root, kind, kinds=(kind,))
                codes = []
                if kind == "panic":
                    codes = ["void_class", "last_unknown"]
                elif kind in synth.NO_ROWS:
                    run.rules["classes"][kind] = "stop"
                    codes = ["cards_incomplete"]
                elif kind in ("refusal_other", "step_error", "broken_check"):
                    codes = ["void_class"]
                self.check_runs([run], codes)
        run = synth.Run(self.root, "token", kinds=("refusal_encoding",))
        stop = run.stops[0]
        stop["menu"][0]["source"] = synth.ref(500)
        stop["refs"][0] = synth.reference("menu", 0, "source", 500, None, None)
        stop["cards_complete"] = False
        self.check_runs([run], ["cards_incomplete"])
        stop["cards_complete"] = True
        self.check_runs([run], ["cards"])

    def test_all_voids_and_refusal_order(self):
        runs = self.batch(kinds=("panic",))
        runs[0].exit["exit_code"] = 3
        runs[1].exit["exit_code"] = 2
        runs[0].timing["elapsed_ns"] = 1
        expected = ["exit", "exit", "width"] + ["void_class", "last_unknown"] * 4
        obj = self.check_runs(runs, expected, "survey")
        self.assertEqual([r["run"] for r in obj["reasons"]], [0, 1, None, 0, 0, 1, 1, 2, 2, 3, 3])

    def test_cross_run_damage(self):
        runs = self.batch(kinds=("natural", "terminal_limit"))
        self.check_runs(runs[:2], ["count"], "screen")
        self.check_runs(runs + [runs[2]], ["mismatch", "count"], "survey")
        runs[1].games[0]["ending"]["reason"] = "oK"
        self.check_runs(runs, ["screen_differs"], "survey")
        runs[1].games[0]["ending"]["reason"] = "ok"
        runs[2].games[0]["ending"]["reason"] = "different"
        self.check_runs(runs, ["repeat_differs"], "survey")
        runs[2].games[0]["ending"]["reason"] = "ok"
        runs[0].timing["elapsed_ns"] = 1
        self.check_runs(runs, ["width"], "survey")
        runs[0].timing["elapsed_ns"] = 10
        runs[3].permit.update(source_commit="f" * 40)
        self.check_runs(runs, ["mismatch"], "survey")
        runs[3] = synth.Run(self.root, "overlap", offset=1, kinds=("natural", "terminal_limit"))
        self.check_runs(runs, ["mismatch"], "survey")

    def test_missing_digest_lock_and_exit(self):
        run = synth.Run(self.root)
        permit, digest = run.write()
        self.check_specs([(permit, "0" * 64)], ["digest"])
        (run.root / "run.log").write_bytes(b"extra")
        self.check_specs([(permit, digest)], ["digest"])
        run.exit["exit_code"] = 1
        self.check_runs([run], ["exit"])
        run.exit["exit_code"] = 0
        (run.folder / "parts").mkdir()
        self.check_runs([run], ["file_set"])
        (run.folder / "parts").rmdir()
        specs = [run.write()]
        (run.folder / "ledger.jsonl").unlink()
        self.check_specs(specs, ["file_set"])
        run.deal["first"] = 5000
        self.check_runs([run], ["lock"])

    def test_row_order(self):
        run = synth.Run(self.root, kinds=("natural", "natural", "natural"))
        for rows in (run.games[:2], run.games + [run.games[-1]], run.games[::-1],
                     [run.games[0], run.games[0], run.games[2]]):
            damaged = copy.deepcopy(run)
            damaged.games = rows
            self.check_runs([damaged], ["row_order"])
        for rows in (run.ledger[:-1], run.ledger + run.ledger[-1:]):
            damaged = copy.deepcopy(run)
            damaged.ledger = rows
            self.check_runs([damaged], ["row_order"])

    def test_bad_json_and_extra_separator(self):
        run = synth.Run(self.root)
        for mutation in (lambda b: b + b"\n", lambda b: b.replace(b"\n", b"\r\n"),
                         lambda b: b.replace(b'"extra":-1', b'"extra":1,"extra":-1'),
                         lambda b: b.replace(b'"step":0', b'"step":-0'),
                         lambda b: b.replace(b'"extra":-1', b'"extra":-1.0'),
                         lambda b: b.replace(b'"extra":-1', b'"extra":-9223372036854775809')):
            self.check_runs([run], ["format"], edit=lambda p: p.update({"ledger.jsonl": mutation(p["ledger.jsonl"])}))

    def test_single_damage(self):
        run = synth.Run(self.root, kinds=("refusal_encoding",))
        cases = [
            ("count", lambda r: r.timing.update(games=2)),
            ("count", lambda r: r.checks.update(games=2)),
            ("game", lambda r: r.games[0].update(seed=23)),
            ("game", lambda r: r.games[0]["opening"].update(library_sha256="b" * 64)),
            ("game", lambda r: r.games[0]["opening"].update(pregame_decisions=[2, 0])),
            ("game", lambda r: r.decks[0]["episode"].update(postboard=True)),
            ("game", lambda r: r.decks[0]["episode"].update(max_stack_objects=129)),
            ("game", lambda r: r.decks[0]["episode"].pop("max_stack_objects")),
            ("game", lambda r: r.checks.update(difference="decks")),
            ("format", lambda r: r.games[0].update(elapsed_ns=1)),
            ("format", lambda r: r.checks.update(workers=2)),
            ("format", lambda r: r.rules.update(name_fields=["last_sourced", "cards"])),
            ("format", lambda r: r.ledger[0]["decision"].update(step=False)),
            ("format", lambda r: r.ledger[0].update(pairs=[True, 1])),
            ("format", lambda r: r.ledger[0].update(value_bits=-1)),
            ("format", lambda r: r.ledger[0].update(input_digest="A" * 64)),
            ("ledger", lambda r: r.ledger[1]["decision"].update(step=2, revision=2)),
            ("ledger", lambda r: r.ledger[0]["menu"].pop()),
            ("ledger", lambda r: r.ledger[0].update(reply="terminal")),
            ("ledger", lambda r: r.ledger[0].update(logit_bits=[0, 0x7F800000])),
            ("ledger", lambda r: r.ledger[0].update(value_bits=0xFFC00000)),
            ("ledger", lambda r: r.ledger[0].update(policy_choice=2)),
            ("ledger", lambda r: r.ledger[2].update(source=None)),
            ("ledger", lambda r: r.ledger[0]["choices"].update(confirmed=3)),
            ("ledger", lambda r: r.ledger[0]["after"].update(policy_steps=2)),
            ("stream", lambda r: r.ledger[0].update(uniform_word=0)),
            ("stream", lambda r: r.ledger[1].update(policy_word=0)),
            ("stream", lambda r: r.games[0]["streams"]["policy"][0].update(end=2)),
            ("stream", lambda r: r.games[0]["streams"]["uniform"].update(draws=7)),
            ("class", lambda r: r.stops[0].update(stage="step")),
            ("class", lambda r: r.stops[0]["choices"].update(drawn=1)),
            ("class", lambda r: r.stops[0].update(refusal_kind=None)),
            ("cards", lambda r: r.stops[0]["refs"].pop()),
            ("cards", lambda r: r.stops[0]["refs"][0].update(name=None)),
            ("cards", lambda r: r.stops[0]["refs"][1].update(occurrence=2)),
            ("cards", lambda r: r.stops[0]["cards"].pop()),
            ("last_action", lambda r: r.stops[0].update(last_sourced=r.stops[0]["last_applied"])),
            ("last_action", lambda r: r.stops[0]["last_sourced"]["source"].update(name="wrong")),
        ]
        for code, edit in cases:
            with self.subTest(code=code, line=edit.__code__.co_firstlineno):
                damaged = copy.deepcopy(run)
                edit(damaged)
                self.check_runs([damaged], [code])

    def test_substep_group_and_physical_limit(self):
        run = synth.Run(self.root, kinds=("terminal_limit",), steps=2)
        run.deal["max_physical_decisions"] = 1
        run.decks[0]["episode"]["max_physical_decisions"] = 1
        for i, row in enumerate(run.ledger):
            row["decision"].update(substep=i, substeps=2, physical_decision=0, kind="attacker_inclusion")
            row["after"]["physical_decisions"] = i
        run.games[0]["counters"]["physical_decisions"] = 1
        reason = "physical_decision_cap_reached:1"
        run.games[0]["ending"]["reason"] = run.stops[0]["error"] = reason
        self.check_runs([run])
        run.ledger[1]["decision"].update(substep=0, substeps=3)
        self.check_runs([run], ["ledger"])

    def test_multiple_failures_and_bad_types(self):
        run = synth.Run(self.root, kinds=("natural", "natural"))
        run.ledger[0]["decision"]["step"] = 1
        run.ledger[4]["policy_word"] = 0
        run.timing["games"] = 1
        run.checks["difference"] = "decks"
        self.check_runs([run], ["game", "count", "ledger", "stream"])
        bad = synth.Run(self.root, "bad", kinds=("refusal_encoding",))
        bad.stops[0]["last_applied"] = None
        self.check_runs([bad], ["last_action"])
        bad.stops[0]["last_sourced"] = None
        bad.stops[0]["menu"][1]["cost_targets"][0]["zone_change_count"] = False
        self.check_runs([bad], ["format"])

    def test_terminal_and_open_decisions(self):
        run = synth.Run(self.root, kinds=("terminal_limit",))
        run.stops[0]["error"] = "policy_step_cap_reached:1"
        self.check_runs([run], ["class"])
        run.games[0]["ending"]["reason"] = run.stops[0]["error"]
        self.check_runs([run], ["class"])
        run = synth.Run(self.root, "step", kinds=("step_error",))
        run.stops[0]["choices"]["submitted"] = None
        self.check_runs([run], ["class"])
        run = synth.Run(self.root, "broken", kinds=("broken_check",))
        run.games[0]["opening"]["cube_actions"] = False
        synth.draw(run.games[0]["streams"]["policy"][0])
        self.check_runs([run], ["void_class"])
        run.stops[0]["last_applied"] = {"state": "unknown"}
        self.check_runs([run], ["last_action"])

    def test_opening_by_menu(self):
        for kind in ("natural", "terminal_halted", "refusal_other"):
            run = synth.Run(self.root, kind, kinds=(kind,))
            opening = run.games[0]["opening"]
            opening.update(pregame_decisions=None, first_turn=None)
            self.check_runs([run], ["game"])
            opening.update(pregame_decisions=[0, 0], first_turn="p0")
            self.check_runs([run], ["game"])
        run = synth.Run(self.root, "early", kinds=("refusal_encoding",), steps=1)
        self.check_runs([run])
        run.stops[0]["menu"][0]["action_kind"] = "Pass"
        self.check_runs([run], ["game"])
        run = synth.Run(self.root, "late", kinds=("refusal_encoding",))
        run.ledger[0]["menu"][0]["action_kind"] = "choose_london_bottom"
        self.check_runs([run])
        for action in run.stops[0]["menu"]:
            action["action_kind"] = "choose_london_bottom"
        self.check_runs([run], ["game"])

    def test_endings_and_optional_words(self):
        for kind in ("step_halted", "refusal_other", "other_scored"):
            run = synth.Run(self.root, kind, kinds=(kind,))
            run.rules["classes"][run.games[0]["class"]] = "stop"
            self.check_runs([run])
            synth.draw(run.games[0]["streams"]["uniform"])
            self.check_runs([run], ["stream"])
        run = synth.Run(self.root, "encoding", kinds=("refusal_encoding",))
        synth.draw(run.games[0]["streams"]["policy"][0])
        self.check_runs([run], ["stream"])
        run = synth.Run(self.root, "natural")
        for prefix in ("engine_halted:", "fail_closed:", "physical_decision_cap_reached:",
                       "policy_step_cap_reached:"):
            run.games[0]["ending"]["reason"] = prefix + "1"
            self.check_runs([run], ["class"])

    def test_after_terminal(self):
        for kind in ("panic", "broken_check"):
            run = synth.Run(self.root, kind, kinds=("terminal_halted",))
            game, stop = run.games[0], run.stops[0]
            game["class"] = stop["class"] = kind
            stop.update(stage="terminal" if kind == "panic" else "check", refs=[], cards=[],
                        cards_complete=False, choices=synth.NO_CHOICE.copy(), menu=None,
                        decision=None, shown=None, input_digest=None)
            if kind == "broken_check":
                self.check_runs([run], ["ledger"])
                continue
            self.check_runs([run], ["void_class", "cards_incomplete"])
            stop["decision"] = synth.decision(4, 1)
            self.check_runs([run], ["class"])

    def test_broken_values(self):
        run = synth.Run(self.root, kinds=("broken_width",))
        self.check_runs([run], ["void_class"])
        game, stop = run.games[0], run.stops[0]
        stop["decision"].update(width=0, substeps=0, actor="bad", kind="bad", revision=70)
        game["opening"].update(first_turn="bad", pregame_decisions=[0, 0], library_sha256="bad")
        game["ending"] = stop["ending"] = dict(classification="bad", outcome="bad", code="bad",
                                               winner="bad", reward=[2, -2], reason="bad")
        game["streams"]["uniform"].update(end=1, draws=55)
        self.check_runs([run], ["void_class"])
        stop["refs"][0]["role"] = "wrong"
        self.check_runs([run], ["cards"])
        stop.update(menu=[], shown=[], refs=[], cards=[])
        self.check_runs([run], ["void_class"])
        game["streams"]["uniform"]["end"] = False
        self.check_runs([run], ["format"])
        game["streams"]["uniform"].update(start=1, end=1)
        self.check_runs([run], ["stream"])

    def test_incomplete_prefix_and_source(self):
        run = synth.Run(self.root, kinds=("refusal_encoding",))
        stop = run.stops[0]
        src = stop["last_sourced"]["source"]
        for key, codes in (("live_name", []), ("name", ["cards_incomplete"])):
            saved, src[key] = src[key], None
            self.check_runs([run], codes)
            src[key] = saved
        stop["cards_complete"] = False
        self.check_runs([run], ["cards_incomplete"])
        stop["refs"].pop()
        stop["cards"] = sorted({r[k] for r in stop["refs"] for k in ("name", "live_name")})
        self.check_runs([run], ["cards_incomplete"])
        stop["refs"].pop(0)
        self.check_runs([run], ["cards"])

    def test_departed_objects_still_name_the_card(self):
        runs = self.batch(kinds=("terminal_halted",), steps=3)
        for run in runs:
            stop = run.stops[0]
            for ref in stop["refs"]:
                ref["live_name"] = None
            stop["cards"] = sorted({ref["name"] for ref in stop["refs"]})
            for field in ("last_applied", "last_sourced"):
                stop[field]["source"]["live_name"] = None
        names = self.check_runs(runs, mode="survey")["names"]
        final = runs[-1]
        source = dict(name=final.names[final.a], on_list=True, games=[1004])
        self.assertEqual(names["last_applied"], [source])
        self.assertEqual(names["last_sourced"], [source])
        self.assertEqual(names["cards"], [dict(name=name, on_list=True, games=[1004])
                                          for name in final.stops[0]["cards"]])

    def test_reused_permit_and_readable_summary(self):
        runs = self.batch()
        runs.insert(3, synth.Run(self.root, "copy", "repeat"))
        for r in runs:
            r.rules["repeats"] = 2
        self.assertEqual(self.check_runs(runs, ["mismatch"], "survey")["width"], 1)
        copy_run = runs[3]
        copy_run.permit["out_dir"] = "second"
        copy_run.folder = copy_run.folder.rename(copy_run.root / "second")
        self.check_runs(runs, mode="survey")
        runs[-1].ledger[0]["policy_word"] = 0
        obj = self.check_runs(runs, ["stream"], "survey")
        self.assertEqual(obj["width"], 1)
        summary = obj["runs"][-1]
        self.assertEqual((summary["phase"], summary["workers"], summary["games"]), ("final", 1, 1))
        self.assertEqual(summary["classes"]["natural"], 1)
        specs = [r.write() for r in runs]
        (runs[-1].folder / "ledger.jsonl").unlink()
        obj = self.check_specs(specs, ["file_set"], "survey")
        self.assertIsNone(obj["width"])
        self.assertEqual(obj["runs"][-1], summary)

    @staticmethod
    def damages():
        # Fixture, file and field path, replacement, exact refusal code.
        bad_sha = "b" * 64
        approval = dict(name="test", sha256=synth.DUMMY)
        halted = dict(classification="halted", outcome="halted", code="fail_closed",
                      winner=None, reward=[0, 0], reason="fail_closed:test")
        natural_end = dict(classification="natural", outcome="draw", code="natural_game_over",
                           winner=None, reward=[0, 0], reason="ok")

        def extra(obj):
            return dict(obj, extra=True)

        return [
            ("natural", "checks.decks_sha256", bad_sha, "digest"),
            ("natural", "checks.games", True, "format"),
            ("natural", "checks.pool_sha256", bad_sha, "digest"),
            ("natural", "checks.pool.rows", lambda rows: rows[:-1], "game"),
            ("natural", "deal.approvals", [approval | dict(extra=1)], "format"),
            ("natural", "deal.approvals", [approval | dict(name=1)], "format"),
            ("confirmation", "deal.approvals", [], "format"),
            ("natural", "deal.max_physical_decisions", 3, "ledger"),
            ("natural", "deal.max_policy_steps", 3, "ledger"),
            ("confirmation", "deal.purpose", "survey", "mismatch"),
            ("known", "deal.purpose", "confirmation", "lock"),
            ("draft", "deal.purpose", "confirmation", "mismatch"),
            ("natural", "exit.exit_code", False, "format"),
            ("natural", "exit.permit_sha256", bad_sha, "digest"),
            ("natural", "exit.schema", 1, "format"),
            ("natural", "finished.files", lambda rows: rows[::-1], "file_set"),
            ("natural", "finished.files.0.sha256", bad_sha, "digest"),
            ("natural", "finished.files.2", extra, "format"),
            ("natural", "finished.files.4.bytes", 1, "digest"),
            ("natural", "finished.files.4.bytes", None, "format"),
            ("natural", "finished.files.5.bytes", 0, "digest"),
            ("natural", "finished.files.5.sha256", bad_sha, "digest"),
            ("natural", "finished.schema", 1, "format"),
            ("empty", "games.0.class", "natural", "class"),
            ("natural", "games.0.counters.policy_steps", 3, "game"),
            ("refusal_other", "games.0.ending", halted, "class"),
            ("terminal_limit", "games.0.ending", natural_end, "class"),
            ("step_error", "games.0.ending", natural_end, "class"),
            ("terminal_halted", "games.0.ending.reason", "halted", "class"),
            ("broken_ending", "games.0.ending.reason", 1, "format"),
            ("natural", "games.0.ending.reward.0", 0, "class"),
            ("step_error", "games.0.episode", "", "game"),
            ("step_error", "games.0.index", False, "format"),
            ("step_error", "games.0.ledger_sha256", bad_sha, "digest"),
            ("narrow", "games.0.opening", None, "game"),
            ("step_error", "games.0.opening", extra, "format"),
            ("step_error", "games.0.opening.cube_actions", 1, "format"),
            ("step_error", "games.0.opening.cube_actions", False, "game"),
            ("step_error", "games.0.opening.first_turn", None, "game"),
            ("broken_check", "games.0.opening.first_turn", 1, "format"),
            ("broken_check", "games.0.opening.library_sha256", 1, "format"),
            ("broken_check", "games.0.opening.mulligan_modes", {"a": 1, "b": 2}, "format"),
            ("broken_check", "games.0.opening.mulligan_modes", [], "format"),
            ("broken_check", "games.0.opening.mulligan_modes.0", 1, "format"),
            ("step_error", "games.0.opening.mulligan_modes.0", "", "game"),
            ("broken_check", "games.0.opening.pregame_decisions", [], "format"),
            ("broken_check", "games.0.opening.pregame_decisions.1", -1, "format"),
            ("terminal_halted", "games.0.starting_player", False, "format"),
            ("natural", "gaps.partial", {}, "format"),
            ("natural", "gaps.schema", "bad", "format"),
            ("natural", "ids.cards.0.has_definition", 1, "format"),
            ("natural", "ids.cards.14.card_id", 100, "format"),
            ("natural", "ids.schema", "bad", "format"),
            ("step_error", "ledger.0", extra, "format"),
            ("step_error", "ledger.0.after", extra, "format"),
            ("natural", "ledger.0.after.physical_decisions", 0, "ledger"),
            ("step_error", "ledger.0.after.physical_decisions", True, "format"),
            ("step_error", "ledger.0.after.policy_steps", True, "format"),
            ("step_error", "ledger.0.choices.drawn", False, "format"),
            ("initial", "stops.0.decision.substep", 1, "ledger"),
            ("natural", "ledger.0.pairs", {}, "format"),
            ("natural", "ledger.0.pairs", [1], "ledger"),
            ("step_error", "ledger.0.policy_choice", -1, "format"),
            ("terminal_halted", "ledger.1.choices", lambda d: dict(drawn=0, confirmed=0), "format"),
            ("natural", "ledger.1.decision.physical_decision", True, "format"),
            ("group", "stops.0.decision.substep", 0, "ledger"),
            ("group", "stops.0.decision.substeps", 3, "ledger"),
            ("natural", "ledger.2.decision.actor", "p0x", "ledger"),
            ("natural", "ledger.2.decision.actor", "p1", "stream"),
            ("natural", "ledger.2.decision.kind", 1, "ledger"),
            ("natural", "ledger.2.menu.1.action_kind", "Pass", "ledger"),
            ("natural", "ledger.2.menu.1.cost_targets.0.card_db_id", -1, "format"),
            ("natural", "ledger.2.menu.1.source.arena_id", -1, "format"),
            ("natural", "ledger.2.menu.1.source.owner", [], "format"),
            ("natural", "ledger.2", lambda row: dict(row, shown=row["menu"]), "ledger"),
            ("natural", "ledger.3.logit_bits", {}, "format"),
            ("natural", "ledger.3.logit_bits", [], "ledger"),
            ("natural", "ledger.3.menu.0.action_kind", 1, "format"),
            ("natural", "list.cards.0.name", "Plains", "format"),
            ("natural", "list.cards.0.name", 8, "format"),
            ("natural", "list.cards.14.group", "Other", "format"),
            ("natural", "list.cards.14.name", "Survey Blue Land 02", "format"),
            ("natural", "list.schema", "bad", "format"),
            ("natural", "permit.approvals", {}, "format"),
            ("natural", "permit.executable_sha256", bad_sha, "digest"),
            ("natural", "permit.out_dir", "./run", "format"),
            ("natural", "permit.out_dir", "run\\sub", "format"),
            ("natural", "permit.phase", "other", "format"),
            ("natural", "permit.policy", extra, "format"),
            ("natural", "permit.policy.feature_contract_digest", 1, "format"),
            ("natural", "permit.policy.parameters_sha256", "bad", "format"),
            ("natural", "permit.schema", 1, "format"),
            ("natural", "permit.source_commit", 1, "format"),
            ("natural", "permit.workers", True, "format"),
            ("natural", "pool.schema", 1, "game"),
            ("natural", "removals", ["unknown"], "format"),
            ("natural", "rules.approval_sha256", 0, "format"),
            ("natural", "rules.classes", lambda d: {k: v for k, v in d.items() if k != "refusal_other"}, "format"),
            ("natural", "rules.classes.broken_check", "stop", "format"),
            ("natural", "rules.classes.step_error", 1, "format"),
            ("natural", "rules.final_count", 2, "count"),
            ("natural", "rules.name_phases", [], "format"),
            ("natural", "rules.repeats", -1, "format"),
            ("natural", "rules.schema", 1, "format"),
            ("natural", "rules.screen_count", 0, "format"),
            ("natural", "rules.screen_workers", [2, 2], "format"),
            ("natural", "rules.screen_workers", [], "format"),
            ("natural", "rules.screen_workers.0", 0, "format"),
            ("natural", "rules.status", "signed", "format"),
            ("confirmation", "rules.status", "unknown", "format"),
            ("unpinned", "started.executable_sha256", "bad", "format"),
            ("natural", "started.inputs.gaps", bad_sha, "digest"),
            ("natural", "started.kernel_carddb_hash", 1, "game"),
            ("natural", "started.permit_sha256", bad_sha, "digest"),
            ("natural", "started.policy.feature_contract_digest", 1, "game"),
            ("natural", "started.schema", 1, "format"),
            ("step_error", "stops.0", extra, "format"),
            ("step_error", "stops.0.choices", extra, "format"),
            ("step_error", "stops.0.choices.confirmed", "", "class"),
            ("step_error", "stops.0.choices.drawn", False, "format"),
            ("step_error", "stops.0.choices.submitted", False, "format"),
            ("refusal_other", "stops.0.choices.submitted", 0, "class"),
            ("refusal_other", "stops.0.decision", None, "class"),
            ("step_error", "stops.0.decision", extra, "format"),
            ("early", "stops.0.decision.revision", False, "format"),
            ("terminal_limit", "stops.0.decision.step", 0, "class"),
            ("step_error", "stops.0.decision.substep", False, "format"),
            ("step_error", "stops.0.decision.substeps", True, "format"),
            ("narrow", "stops.0.decision.width", True, "format"),
            ("step_error", "stops.0.error", 1, "format"),
            ("refusal_other", "stops.0.input_digest", 0, "format"),
            ("panic", "stops.0.last_applied", dict(state="none"), "last_action"),
            ("terminal_limit", "stops.0.last_applied.source", 0, "last_action"),
            ("sourced", "stops.0.last_sourced.source.live_name", "", "last_action"),
            ("step_error", "stops.0.last_applied.step", 2, "last_action"),
            ("terminal_limit", "stops.0.last_sourced.source", extra, "format"),
            ("terminal_limit", "stops.0.last_sourced.source.id", 0, "last_action"),
            ("no_refs", "stops.0.refs", {}, "format"),
            ("step_error", "stops.0.refs", lambda rows: rows + rows[:1], "cards"),
            ("token", "stops.0.refs.0.live_name", 1, "cards"),
            ("token", "stops.0.refs.0.name", 1, "cards"),
            ("refusal_other", "stops.0.refusal_kind", {}, "class"),
            ("broken_check", "stops.0.seed", 9, "class"),
            ("panic_draw", "stops.0.stage", 1, "class"),
            ("panic", "stops.0.choices.submitted", 3, "class"),
            ("panic_draw", "stops.0.choices.drawn", True, "format"),
            ("natural", "timing.elapsed_ns", -1, "format"),
            ("natural", "timing.games", True, "format"),
            ("natural", "timing.schema", 1, "format"),
            ("natural", "timing.workers", True, "format"),
            ("link", "deal.json", "symlink", "file_set"),
            ("link", "run", "symlink", "file_set"),
            ("folder", "run/extra", "add file", "file_set"),
            ("survey", "permit.json", "two finals", "count"),
            ("survey", "permit.json", "missing screen", "count"),
            ("survey", "repeat/deal.json", "different deal", "mismatch"),
            ("natural", "rules.classes.panic", "stop", "format"),
            ("natural", "rules.repeats", 65, "format"),
            ("panic_draw", "stops.0.input_digest", False, "format"),
            ("panic_draw", "stops.0.choices.confirmed", 0, "class"),
            ("refusal_other", "stops.0.menu", None, "ledger"),
        ]

    def test_damage_table(self):
        for fixture, target, change, code in self.damages():
            with self.subTest(fixture=fixture, target=target, change=change):
                if fixture in ("link", "folder"):
                    self.check_folder_damage(fixture, target, code)
                    continue
                if fixture == "survey":
                    self.check_set_damage(change, code)
                    continue
                with patch.object(c, "BOUNDARY", 900 if fixture in ("confirmation", "draft", "known") else 5000), \
                        patch.object(c, "KNOWN", {1000} if fixture == "known" else {5100}):
                    run = synth.damage_fixture(self.root, fixture)
                    result = self.check_specs([run.damaged(target, change)], [code])
                    if target in ("list.cards.0.name", "list.cards.14.name"):
                        expected = "expected text" if type(change) is int else "card names"
                        self.assertEqual(result["reasons"][0]["detail"], expected)

    def check_folder_damage(self, fixture, target, code):
        run = synth.Run(self.root)
        specs = [run.write()]
        path = run.root / target
        if fixture == "folder":
            path.touch()
            self.check_specs(specs, [code])
            path.unlink()
            return

        # Simulate metadata on machines without link privileges.
        original = Path.lstat

        def metadata(item):
            if item == path:
                return os.stat_result((stat.S_IFLNK,) + (0,) * 9)
            return original(item)

        with patch.object(Path, "lstat", metadata):
            self.check_specs(specs, [code])

    def check_set_damage(self, change, code):
        runs = self.batch()
        if change == "two finals":
            runs.append(synth.Run(self.root, "extra", offset=6))
        elif change == "missing screen":
            del runs[0]
        else:
            runs[2] = synth.Run(self.root, "different", phase="repeat", offset=1)
        self.check_runs(runs, [code], "survey")

    def test_panic_snapshot(self):
        run = synth.Run(self.root, kinds=("panic_draw",))
        self.check_runs([run], ["void_class"])
        game, stop = run.games[0], run.stops[0]
        game["opening"] = None
        game["ending"] = stop["ending"] = dict(classification="bad", code="bad", reason="bad",
                                               outcome="bad", winner=None, reward=[3, 2])
        game["streams"]["uniform"].update(draws=19, end=4)
        stop["decision"].update(width=0, actor="bad", substep=9)
        stop["input_digest"] = "unavailable"
        stop["choices"]["drawn"] = 99
        stop["stage"] = "step"
        self.check_runs([run], ["void_class"])
        stop["choices"]["submitted"] = 99
        stop["last_applied"] = stop["last_sourced"] = dict(state="unknown")
        self.check_runs([run], ["void_class", "last_unknown"])
        run.ledger[0]["policy_word"] = 1
        self.check_runs([run], ["stream"])

    def test_independent_approvals_and_repeat_bounds(self):
        c.BOUNDARY = 900
        run = synth.Run(self.root, purpose="confirmation", signed=True)
        run.permit["approvals"] = [*synth.hand_profile(), dict(name="permit", sha256="f" * 64)]
        for count in (0, 64):
            run.rules["repeats"] = count
            self.check_runs([run])

    def test_hand_profile(self):
        c.BOUNDARY = 900
        option = b'{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true}'
        self.assertEqual(reader.HAND_PROFILE["hand-option"], synth.sha(option))
        real = [synth.Run(self.root, "real", purpose="confirmation", signed=True)]
        survey = self.batch(purpose="survey", signed=True)
        self.check_runs(real)
        self.check_runs(survey, mode="survey")
        for index, row in enumerate(synth.hand_profile()):
            for runs, mode in ((real, "confirmation"), (survey, "survey")):
                rows = runs[-1].permit["approvals"]
                for wrong in (rows[:index] + rows[index+1:],
                              rows[:index] + [row | dict(sha256="b" * 64)] + rows[index+1:]):
                    with self.subTest(mode=mode, wrong=wrong):
                        runs[-1].permit["approvals"] = wrong
                        obj = self.check_runs(runs, ["format"], mode)
                        self.assertEqual(obj["reasons"][0]["detail"], f"approval {row['name']}")
                runs[-1].permit["approvals"] = rows

        c.BOUNDARY = 5000
        run = synth.Run(self.root, "rehearsal")
        for row in synth.hand_profile():
            run.permit["approvals"] = [row]
            self.check_runs([run])
            run.permit["approvals"] = [row | dict(sha256="b" * 64)]
            self.check_runs([run], ["format"])

    def test_crash_checks(self):
        for purpose in ("crash_check", "crash_check_rehearsal"):
            runs = self.batch(purpose=purpose)
            for mode, some in (("screen", runs[:3]), ("survey", runs), ("confirmation", runs[3:])):
                with self.subTest(purpose=purpose, mode=mode):
                    obj = self.check_runs(some, ["mismatch"] * len(some), mode)
                    self.assertEqual({r["detail"] for r in obj["reasons"]}, {"purpose of a crash check"})

    def test_terminal_source_names(self):
        for kind in ("terminal_limit", "terminal_halted"):
            run = synth.Run(self.root, kind, kinds=(kind,), steps=3)
            stop = run.stops[0]
            self.assertEqual(stop["last_applied"]["action"], 0)
            # The other action references the same card. Only the chosen source binds.
            stop["refs"][2]["live_name"] = "Other"
            stop["cards"] = sorted(stop["cards"] + ["Other"])
            self.check_runs([run])
            for key, value in (("live_name", "Other"), ("name", None)):
                wrong = copy.deepcopy(run)
                for field in ("last_applied", "last_sourced"):
                    wrong.stops[0][field]["source"][key] = value
                self.check_runs([wrong], ["last_action"])
            stop.update(refs=[], cards=[], cards_complete=False)
            self.check_runs([run], ["cards_incomplete"])

    def test_stop_evidence(self):
        def short_refs(run):
            stop = run.stops[0]
            stop["refs"].pop()
            stop["cards"] = sorted({ref[k] for ref in stop["refs"] for k in ("name", "live_name")})

        def complete_without_menu(run):
            run.rules["classes"]["refused_session"] = "stop"
            run.stops[0]["cards_complete"] = True

        def before_menu(run):
            run.rules["classes"]["terminal_before_menu"] = "stop"
            menu, _, _ = run.opening_menu(0)
            run.stops[0].update(menu=menu, decision=synth.decision(0, len(menu)), cards_complete=True)

        def physical_limit(run, cap, reason):
            run.deal["max_physical_decisions"] = run.decks[0]["episode"]["max_physical_decisions"] = cap
            text = f"physical_decision_cap_reached:{reason}"
            run.games[0]["ending"]["reason"] = text
            run.stops[0].update(ending=run.games[0]["ending"].copy(), error=text)

        def single_seat(run):
            game = run.games[0]
            game["opening"]["pregame_decisions"] = [0, 2]
            policy = game["streams"]["policy"]
            policy[:] = [synth.stream(s["start"]) for s in policy]
            for row in run.ledger:
                row["decision"]["actor"] = "p1"
                row["policy_word"] = synth.draw(policy[1])

        def null_known_name(run):
            stop = run.stops[0]
            stop["refs"][0]["name"] = None
            stop["cards_complete"] = False

        def panic_ending(run, **change):
            run.games[0]["ending"] = run.stops[0]["ending"] = dict(
                classification="natural", outcome="draw", code="natural_game_over",
                winner=None, reward=[0, 0], reason="ok") | change

        def refused_opening(run):
            reset = synth.Run(self.root, "reset", kinds=("terminal_before_menu",))
            run.games[0]["opening"] = reset.games[0]["opening"]

        def both_starts(run):
            for seat in run.games[0]["streams"]["policy"]:
                seat["start"] += 1
            run.stops[0]["streams"] = run.games[0]["streams"]

        # Changes to a stop alone must leave its matching ledger and game intact.
        for kind, steps, change, code in (
            ("refusal_encoding", 4, short_refs, "cards"),
            ("refused_session", 0, complete_without_menu, "cards"),
            ("refusal_encoding", 4, lambda r: r.stops[0].update(cards_complete="no"), "cards"),
            ("terminal_before_menu", 0, before_menu, "class"),
            ("step_error", 4, lambda r: r.stops[0]["choices"].update(drawn=1, submitted=1), "stream"),
            ("step_error", 4, lambda r: r.stops[0]["choices"].update(submitted=1), "class"),
            ("terminal_limit", 4, lambda r: physical_limit(r, 4, 5), "class"),
            ("terminal_limit", 4, lambda r: physical_limit(r, 5, 5), "class"),
            ("natural", 2, lambda r: r.games[0]["opening"].update(pregame_decisions=None, first_turn=None), "game"),
            ("natural", 2, single_seat, "game"),
            ("refusal_encoding", 4, lambda r: r.stops[0].update(input_digest="none"), "format"),
            ("refusal_encoding", 4, lambda r: r.stops[0].update({"class": "terminal_halted"}), "class"),
            ("refusal_encoding", 4, lambda r: r.stops[0].update(counters=synth.counters(3)), "class"),
            ("terminal_halted", 4, lambda r: r.stops[0].update(ending=None), "class"),
            ("refusal_encoding", 4, lambda r: r.stops[0]["streams"]["uniform"].update(end=0), "class"),
            ("terminal_halted", 3, lambda r: r.stops[0]["menu"][1].update(extra=1), "class"),
            ("terminal_halted", 3, lambda r: r.stops[0]["shown"][1].update(chosen="different"), "class"),
            ("terminal_halted", 3, lambda r: r.stops[0].update(input_digest="b" * 64), "class"),
            ("terminal_halted", 3, lambda r: r.stops[0]["choices"].update(drawn=1, submitted=1, confirmed=1), "class"),
            ("natural", 4, lambda r: r.ledger[1]["decision"].update(revision=0), "ledger"),
            ("natural", 4, lambda r: r.ledger[1]["decision"].update(physical_decision=0), "ledger"),
            ("natural", 4, lambda r: r.games[0].update(starting_player=1), "game"),
            ("natural", 4, lambda r: r.timing.update(workers=2), "count"),
            ("refusal_encoding", 4, null_known_name, "cards"),
            ("panic", 4, lambda r: panic_ending(r, code=1), "format"),
            ("panic", 4, lambda r: panic_ending(r, reward=[0, True]), "format"),
            ("panic", 4, lambda r: r.stops[0]["decision"].update(actor=1), "format"),
            ("refused_session", 0, refused_opening, "game"),
            ("panic", 4, lambda r: r.ledger[1].update(reply="terminal"), "ledger"),
            ("panic", 4, both_starts, "stream"),
        ):
            with self.subTest(kind=kind, line=change.__code__.co_firstlineno):
                run = synth.Run(self.root, kinds=(kind,), steps=steps)
                if kind == "step_error":
                    run.rules["classes"][kind] = "stop"
                run.stops = copy.deepcopy(run.stops)
                change(run)
                self.check_runs([run], [code])

    def test_rules_digest(self):
        run = synth.Run(self.root)
        spec = run.write()
        (run.root / "rules.json").write_bytes(synth.dump(run.rules | dict(repeats=0)))
        self.check_specs([spec], ["digest"])

    def test_survey_comparisons(self):
        def policy(run):
            run.permit["policy"]["parameters_sha256"] = "b" * 64
            run.started["policy"] = run.permit["policy"].copy()

        def executable(run):
            run.permit["executable_sha256"] = run.started["executable_sha256"] = "b" * 64

        def inputs(run):
            run.files["gaps.json"] += b" "

        def limits(run):
            run.deal["max_policy_steps"] = run.decks[0]["episode"]["max_policy_steps"] = 100

        def stop_only(run):
            run.stops[0]["error"] = "different"

        for index, change, code in (
            (1, stop_only, "screen_differs"),
            (2, stop_only, "repeat_differs"),
            (3, policy, "mismatch"),
            (3, executable, "mismatch"),
            (3, inputs, "mismatch"),
            (3, limits, "mismatch"),
        ):
            with self.subTest(index=index, change=change.__name__):
                runs = self.batch(kinds=("refusal_encoding",))
                change(runs[index])
                self.check_runs(runs, [code], "survey")

        runs = [synth.Run(self.root, "two", "screen", 2, offset=1),
                synth.Run(self.root, "one", "screen", 1, offset=1),
                synth.Run(self.root, "rep", "repeat", 1, offset=1),
                synth.Run(self.root, "end", "final")]
        self.check_runs(runs, mode="survey")

    def test_policy_limit_requires_finished_group(self):
        for total, codes in ((2, []), (3, ["class"])):
            with self.subTest(substeps=total):
                run = synth.Run(self.root, kinds=("terminal_limit",))
                # Both groups fit the cap, but only one is complete at step four.
                run.deal["max_policy_steps"] = run.decks[0]["episode"]["max_policy_steps"] = 5
                game = run.games[0]
                game["ending"]["reason"] = run.stops[0]["error"] = "policy_step_cap_reached:5"
                for substep, row in enumerate(run.ledger[2:]):
                    row["decision"].update(substep=substep, substeps=total, physical_decision=2)
                    row["after"]["physical_decisions"] = 2 + (substep + 1 == total)
                game["counters"]["physical_decisions"] = run.ledger[-1]["after"]["physical_decisions"]
                self.check_runs([run], codes)
