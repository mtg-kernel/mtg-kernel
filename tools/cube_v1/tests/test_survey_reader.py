import copy
import json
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
        self.assertFalse(self.check_runs(runs, mode="survey")["eligible"])

    def test_applied_names_and_repeat_exclusion(self):
        runs = self.batch(kinds=("terminal_halted",), steps=1)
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
                    run.rules["classes"][kind] = "stop"
                    codes = ["last_unknown"]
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
            ("ledger", lambda r: r.ledger[0].update(source=None)),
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
        run = synth.Run(self.root, kinds=("terminal_limit",))
        run.deal["max_physical_decisions"] = 1
        run.decks[0]["episode"]["max_physical_decisions"] = 1
        for i, row in enumerate(run.ledger):
            row["decision"].update(substep=i, substeps=2, physical_decision=0, kind="attacker_inclusion")
            row["after"]["physical_decisions"] = i
        run.games[0]["counters"]["physical_decisions"] = 1
        reason = "physical_decision_cap_reached:1"
        run.games[0]["ending"]["reason"] = run.stops[0]["error"] = reason
        self.check_runs([run])
        run.ledger[1]["decision"].update(substep=0, substeps=1)
        self.check_runs([run], ["ledger"])

    def test_multiple_failures_and_bad_types(self):
        run = synth.Run(self.root, kinds=("natural", "natural"))
        run.ledger[0]["decision"]["step"] = 1
        run.ledger[2]["policy_word"] = 0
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
