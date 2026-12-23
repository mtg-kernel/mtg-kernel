"""The crash check with made-up lists and low game numbers.

Whatever starts the program needs Linux, and `crash_check_stand_in.py` takes its place. No test here
makes a deck from the real list.
"""

import contextlib
import errno
import io
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import survey_synth as synth
import test_survey_reader

TESTS = Path(__file__).resolve().parent
TOOLS = TESTS.parent
sys.path.insert(0, str(TOOLS))
import crash_check
import survey_common as c
import survey_launch
import survey_reader as reader

INPUTS = dict(cube_list="list.json", gaps="gaps.json", removals="removals.json", card_ids="ids.json")
VOID = [kind for kind, what in crash_check.CLASSES.items() if what == "void"]
ALL_GAMES = "play_all(); finish()"
FULL = OSError(errno.ENOSPC, "No space left on device")
OWNER = "refused: owner: after this end of round {} only the owner can decide what is played\n"
on_linux = unittest.skipUnless((sys.platform, platform.machine()) == ("linux", "x86_64"), "needs Linux on x86-64")


def says(*states):
    """What `run` prints for round 1: a name, and one state of this run after another."""
    return "".join(f"round 1, {name}: {state}\n" for name, *held in states for state in held)


def lines_of(folder):
    """What the program would hand over for the games in a run folder, one after another."""
    held = {}
    for word, name in (("ledger", "ledger.jsonl"), ("stop", "stops.jsonl"), ("game", "games.jsonl")):
        for row in (folder / name).read_bytes().split(b"\n"):
            if row:
                held.setdefault(json.loads(row)["index"], []).append(word.encode() + b" " + row + b"\n")
    return [line for index in sorted(held) for line in (b"begin %d\n" % index, *held[index])]


class CheckerTests(unittest.TestCase):
    """The process at the end of a pipe finds what the survey's reader finds in the same rows."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def check(self, permit, sha256, lines, cut=False):
        said = []
        crash_check.check_worker(Path(permit), sha256, lines, lambda *message: said.append(message))
        self.assertEqual((said[0], said[-1]), (("ready",), ("done", cut)))
        return said[1:-1]

    def compare(self, spec, lines=None):
        """Gives one game to both. Returns the reader's codes and the checker's error row."""
        reasons = [(reason["code"], reason["detail"].removeprefix("game 0: "))
                   for reason in reader.verdict("confirmation", [spec])["reasons"]]
        begin, *errors, end = self.check(*spec, lines or lines_of(Path(spec[0]).parent / "run"))
        self.assertEqual((begin, end[:2]), (("begin", 0), ("end", 0)))
        if not reasons:
            self.assertEqual(errors, [])
            return [], None
        [(kind, error)] = errors
        self.assertEqual(kind, "error")
        found = [(reason["code"], reason["detail"]) for reason in error["reasons"]]
        if reasons[0] == ("format", "TypeError"):
            self.assertRegex(" ".join(found[0]), r"^check_failed TypeError at survey_reader\.py:\d+$")
        else:
            self.assertEqual(found, reasons)
        return [code for code, _ in reasons], error

    def test_the_committed_run(self):
        folder = TESTS / "fixtures/survey_run_v1"
        permit = folder / "permit.json"
        said = self.check(permit, synth.sha(permit.read_bytes()), lines_of(folder / "run"))
        games = [json.loads(row) for row in (folder / "run/games.jsonl").read_bytes().split(b"\n")]
        stops = {row["index"]: row for row in
                 map(json.loads, (folder / "run/stops.jsonl").read_bytes().split(b"\n"))}
        self.assertTrue(stops)
        due = []
        for index, game in enumerate(games):
            rows = [synth.dump(row) for row in (game, stops.get(index)) if row]
            due += [("begin", index), ("end", index, synth.sha(b"\n".join(rows)))]
        self.assertEqual(said, due)

    def test_every_class(self):
        self.assertEqual(sorted(VOID), ["broken_check", "panic", "refusal_other", "refused_configuration",
                                        "refused_session", "step_error", "terminal_before_menu"])
        for kind in ("natural", *synth.STAGES):
            with self.subTest(kind):
                run = synth.Run(self.root, kind, kinds=(kind,))
                spec = run.write()
                codes, error = self.compare(spec)
                self.assertEqual("void_class" in codes, kind in VOID)
                if kind in VOID:
                    self.assertEqual(error["stop"], run.stops[0])
                else:
                    self.assertIsNone(error)
                # The program ends in this game. Its stop row is out, but the game row is cut.
                *rows, last = lines_of(self.root / kind / "run")
                begin, *errors = self.check(*spec, [*rows, last[:-1]], cut=True)
                self.assertEqual((begin, errors), (("begin", 0), [("error", error)] if error else []))
                # And now without its stop row.
                rows = [row for row in rows if not row.startswith(b"stop ")]
                self.assertEqual(self.check(*spec, rows), [("begin", 0)])

    def test_every_damaged_row(self):
        """The table of the reader's own tests."""
        found = 0
        for fixture, target, change, code in test_survey_reader.ReaderTests.damages():
            if not target.startswith(("games.", "stops.", "ledger.")) or fixture == "confirmation":
                continue
            with self.subTest(fixture=fixture, target=target, change=change):
                run = synth.damage_fixture(self.root, fixture)
                codes, error = self.compare(run.damaged(target, change))
                self.assertEqual(codes, [code])
                stops = (run.folder / "stops.jsonl").read_bytes()
                stop = json.loads(stops) if stops else {}
                self.assertEqual(error["stop"], stop if stop.get("class") in VOID else None)
                found += 1
        self.assertGreater(found, 70)

    def test_checks_around_the_one_of_a_game(self):
        def wrong_index(run):
            run.stops[0]["index"] = 1

        def unknown_class(run):
            run.games[0]["class"] = run.stops[0]["class"] = "stopped"

        def one_more(kind):
            return lambda run: run.stops.extend(synth.Run(self.root, "other", kinds=(kind,)).stops)

        def lines_for(run):
            rows = [(b"ledger", run.ledger), (b"stop", run.stops), (b"game", run.games)]
            return [b"begin 0\n", *(word + b" " + synth.dump(row) + b"\n" for word, held in rows for row in held)]

        for kind, change, due in (
            ("terminal_halted", wrong_index, ("row_order", "stop index 0")),
            ("panic", wrong_index, ("row_order", "stop index 0")),
            ("natural", one_more("panic"), ("row_order", "extra row")),
            ("natural", one_more("terminal_halted"), ("row_order", "extra row")),
            ("terminal_halted", lambda run: run.stops.clear(), ("row_order", "missing stop 0")),
            ("terminal_halted", unknown_class, ("class", "unknown class")),
            ("panic", lambda run: run.stops[0].pop("class"),
             ("format", "expected keys index seed class stage error refusal_kind decision menu shown input_digest "
              "refs cards cards_complete last_applied last_sourced choices counters ending streams")),
            ("natural", lambda run: run.ledger.append(run.ledger[-1]), ("row_order", "extra ledger row")),
            ("natural", lambda run: run.ledger.pop(), ("row_order", "missing ledger 0")),
        ):
            with self.subTest(due, kind=kind):
                run = synth.Run(self.root, kinds=(kind,))
                change(run)
                codes, error = self.compare(run.write(), lines_for(run))
                self.assertEqual(codes, [due[0]])
                # A stop row with a void class stays, whatever else is wrong with the game.
                [stop] = run.stops or [{}]
                self.assertEqual(error, dict(index=0, reasons=[dict(code=due[0], detail=due[1])],
                                             stop=stop if stop.get("class") in VOID else None, nameless=None))
        # Nobody has checked the rows of a game that was broken off. So its stop row stays even without its references.
        run = synth.Run(self.root, kinds=("panic",))
        run.stops[0].update(cards_complete=False, refs=None)
        _, (_, error) = self.check(*run.write(), lines_for(run)[:-1])
        self.assertEqual([reason["code"] for reason in error["reasons"]],
                         ["void_class", "cards_incomplete", "last_unknown"])
        self.assertEqual((error["stop"], error["nameless"]), (run.stops[0], None))

    def test_a_check_that_breaks_off(self):
        """Its text could name a card, so only its kind and its line are kept."""
        run = synth.Run(self.root, kinds=("refusal_other",))
        run.games[0]["streams"] = run.stops[0]["streams"] = None
        codes, error = self.compare(run.write())
        self.assertEqual(codes, ["format"])
        self.assertIsNotNone(error["stop"])
        with patch.object(reader, "check_game", side_effect=KeyError("the name of a card")):
            _, (_, error), _ = self.check(*synth.Run(self.root, "raises").write(),
                                          lines_of(self.root / "raises/run"))
        [reason] = error["reasons"]
        self.assertEqual(reason["code"], "check_failed")
        self.assertRegex(reason["detail"], r"^KeyError at crash_check\.py:\d+$")

    def test_a_reference_without_a_name(self):
        """Its place and its card number, and nothing else of a game that stopped normally."""
        run = synth.Run(self.root, kinds=("refusal_encoding",))
        stop = run.stops[0]
        stop["menu"][1]["cost_targets"][0] = synth.ref(500)
        stop["refs"][1] = synth.reference("menu", 1, "cost_targets.0", 500, None, None)
        stop["cards_complete"] = False
        codes, error = self.compare(run.write())
        self.assertEqual(codes, ["cards_incomplete"])
        self.assertIsNone(error["stop"])
        self.assertEqual(error["nameless"],
                         {"in": "menu", "action": 1, "role": "cost_targets.0", "occurrence": 0, "id": 500})
        run = synth.Run(self.root, "source", kinds=("refusal_encoding",))
        run.stops[0]["last_sourced"]["source"]["name"] = None
        codes, error = self.compare(run.write())
        self.assertEqual(codes, ["cards_incomplete"])
        self.assertEqual((error["stop"], error["nameless"]), (None, {"in": "last_sourced", "id": run.a}))
        run.stops[0]["stage"] = "step"
        codes, error = self.compare(run.write())
        self.assertEqual((codes, error["nameless"]), (["class"], None))
        # A list that is only marked as incomplete.
        run = synth.Run(self.root, "marked", kinds=("refusal_encoding",))
        run.stops[0]["cards_complete"] = False
        self.assertIsNone(self.compare(run.write())[1]["nameless"])

    def test_lines_that_do_not_fit(self):
        spec = synth.Run(self.root, kinds=("natural", "natural")).write()
        whole = lines_of(self.root / "r/run")
        second = whole.index(b"begin 1\n")
        # A program that dies can cut its last line. That is no error, but the game has no end.
        for cut, begun in ((whole[:second] + [b"begi"], 1), (whole[:-1] + [whole[-1][:-1]], 2)):
            kinds = [message[0] for message in self.check(*spec, cut, cut=True)]
            self.assertEqual(kinds, ["begin", "end", "begin"][:begun + 1])
        # The first line that does not fit is an error at once. Nothing after it is read.
        unreadable = ("unreadable", "an unknown line, or one in the wrong place")
        for wrong, index, reason in (
            ([b"begin 2\n"], 2, ("foreign", "not a game of this deal")),
            ([b"done\n"], None, unreadable),
            ([b"begin x\n"], None, unreadable),
            (whole[1:2], None, unreadable),
            (whole[:second] + whole[second + 1:second + 2], None, unreadable),
            (whole[:2] + whole[:1], 0, unreadable),
            (whole[:2] + whole[second:second + 1], 0, unreadable),
        ):
            with self.subTest(wrong[-1], index=index):
                left = iter([*wrong, *whole])
                *_, last = self.check(*spec, left)
                self.assertEqual(last, ("error", crash_check.error_row(index, [reason])))
                self.assertEqual([*left], whole)
        # After a stop row only the game row fits. The stop row counts all the same.
        run = synth.Run(self.root, "open", kinds=("step_error",))
        spec = run.write()
        *rows, _ = lines_of(self.root / "open/run")
        for wrong in (b"begin 0\n", rows[1], rows[-1]):
            with self.subTest(after_a_stop_row=wrong.split()[0]):
                left = iter([*rows, wrong, *whole])
                _, (_, first), (_, second) = self.check(*spec, left)
                self.assertEqual(first, crash_check.error_row(0, [unreadable]))
                self.assertEqual(second,
                                 crash_check.error_row(0, [("void_class", "step_error at index 0")], run.stops[0]))
                self.assertEqual([*left], whole)

    def test_an_open_game_with_an_unknown_last_action(self):
        """Nobody has compared its two last actions, so each of them counts."""
        for field in ("last_applied", "last_sourced"):
            with self.subTest(field):
                run = synth.Run(self.root, kinds=("terminal_halted",))
                run.stops[0][field] = dict(state="unknown")
                _, *errors = self.check(*run.write(), lines_of(run.folder)[:-1])
                self.assertEqual(errors, [("error", crash_check.error_row(0, [("last_unknown", "index 0")]))])

    def test_another_table_of_classes(self):
        """The seven void classes are fixed. What the rules file says about a class changes nothing here."""
        for kind, other in (("terminal_halted", "void"), ("step_error", "stop")):
            with self.subTest(kind):
                run = synth.Run(self.root, kind, kinds=(kind,))
                due = self.check(*run.write(), lines_of(run.folder))
                self.assertNotEqual(run.rules["classes"][kind], other)
                run.rules["classes"][kind] = other
                self.assertEqual(self.check(*run.write(), lines_of(run.folder)), due)


class Rounds(unittest.TestCase):
    """A folder for rounds, and a plan with the made-up list of `survey_deal_v1`."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.folder = self.base / "rounds"
        self.folder.mkdir()
        self.program = self.base / "program"
        stand_in = TESTS / "crash_check_stand_in.py"
        self.program.write_text(f"#!{sys.executable} -B\nimport runpy, sys\nsys.path.insert(0, {str(TESTS)!r})\n"
                                f"runpy.run_path({str(stand_in)!r}, run_name='__main__')\n", encoding="utf-8")
        self.program.chmod(0o755)

    def plan(self, **changes):
        files = {name: (synth.SAMPLES / path).read_bytes() for name, path in INPUTS.items()}
        for name, data in files.items():
            (self.base / f"{name}.json").write_bytes(data)
        inputs = {name: dict(path=f"{name}.json", sha256=synth.sha(data)) for name, data in files.items()}
        return dict(
            schema="cube_survey_crash_plan/v1", purpose="crash_check_rehearsal", round=1, machine=platform.node(),
            workers=2, mains=1, again=[], source_commit="e" * 40,
            executable_sha256=survey_launch.file_sha256(self.program),
            policy=dict(feature_contract_digest="policy", parameters_sha256=synth.DUMMY),
            inputs=dict(inputs, reference_card_ids=None), approvals=[], approval_sha256=None,
            rehearsal=dict(first=1000, screen_count=3, final_count=4, max_physical_decisions=100,
                           max_policy_steps=200)) | changes

    def call(self, *arguments, does=None):
        """Runs a command. `does` is for the stand-in. Returns the exit code and what was printed."""
        out = io.StringIO()
        with patch.dict(os.environ, {"STAND_IN": does} if does else {}), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = crash_check.main([str(argument) for argument in arguments])
        return code, out.getvalue()

    def try_plan(self, **changes):
        path = self.base / "plan.json"
        path.write_text(json.dumps(self.plan(**changes)), encoding="utf-8")
        return self.call("prepare", self.folder, path)

    def prepare(self, **changes):
        code, said = self.try_plan(**changes)
        self.assertEqual(code, 0, said)
        return said.split()[-1]

    def read(self, name):
        return json.loads((self.folder / name).read_bytes())

    def judged(self, number, **receipt):
        """Puts a receipt into a round, as if it had failed on another build."""
        place = self.folder / f"round-{number}"
        place.mkdir(exist_ok=True)
        file = place / f"ROUND-{number}.json"
        (place / f"RECEIPT-{number}.json").write_bytes(synth.dump(dict(
            purpose="crash_check_rehearsal", round=number, result="failed", failed=[], due=[],
            round_sha256=synth.sha(file.read_bytes()) if file.exists() else None,
            source_commit="d" * 40, executable_sha256="d" * 64) | receipt))

    def held(self):
        """The names in the folder of all rounds."""
        return sorted(path.name for path in self.folder.iterdir())


class PrepareTests(Rounds):
    def test_the_files_of_a_round(self):
        sha256 = self.prepare(mains=2)
        place = self.folder / "round-1"
        round_ = self.read("round-1/ROUND-1.json")
        self.assertEqual(sha256, synth.sha((place / "ROUND-1.json").read_bytes()))
        plan = self.plan(mains=2)
        self.assertEqual({key: round_[key] for key in plan if key in round_ and key != "schema"},
                         {key: plan[key] for key in crash_check.FIXED.split()})
        self.assertEqual(round_["rules_sha256"], synth.sha((place / "rules.json").read_bytes()))
        second = 1000 + (1 << 17)
        self.assertEqual(
            [[run[key] for key in ("name", "deal", "phase", "first", "count", "workers")] for run in round_["runs"]],
            [["compare-one", "compare", "screen", 1000, 3, 1], ["compare-all", "compare", "screen", 1000, 3, 2],
             ["main-00", "main-00", "final", second, 4, 2], ["main-01", "main-01", "final", second + 4, 4, 2]])
        for run in round_["runs"]:
            path = place / f"{run['name']}.permit.json"
            permit = c.read(path, run["permit_sha256"])
            c.keys(permit, "deal pool decks rules phase workers source_commit executable_sha256 policy "
                   "approvals out_dir", "permit")
            self.assertEqual(permit["approvals"], synth.hand_profile())
            self.assertEqual(permit["out_dir"], f"{run['name']}/run")
            self.assertEqual(permit["deal"]["sha256"], run["deal_sha256"])
            for key in ("deal", "pool", "decks", "rules"):
                c.reference(place, permit[key])
                self.assertEqual(synth.sha((place / permit[key]["path"]).read_bytes()), permit[key]["sha256"])
            deal = c.inputs(place / permit["deal"]["path"], run["deal_sha256"], rebuild=True).deal
            self.assertEqual((deal["first"], deal["count"]), (run["first"], run["count"]))
        rules = self.read("round-1/rules.json")
        self.assertEqual([rules[key] for key in ("status", "screen_workers", "screen_count", "final_count", "repeats")],
                         ["draft", [1, 2], 3, 4, 0])
        self.assertEqual(rules["classes"], json.loads(synth.DRAFT.read_bytes())["classes"])
        self.assertEqual(self.try_plan(), (2, "refused: file_set: round-1 exists\n"))
        self.assertEqual(self.held(), ["LOCK", "round-1"])

    def test_a_round_that_was_changed(self):
        """Its runs follow from its other values. A new digest does not help a file whose runs do not."""
        place = self.folder / "round-1"
        round_ = c.read(place / "ROUND-1.json", self.prepare(mains=2))
        one, both, first, second = round_["runs"]
        sizes = round_["rehearsal"]
        runs, digests = "mismatch: these are not the runs of the round", "mismatch: not one digest for each deal"
        others = dict(name="main-02", deal="main-02", phase="screen", first=second["first"] + 1, count=3, workers=1,
                      games=4)
        for changes, due in (
            ({}, None),
            (dict(round=2), "mismatch: another round"),
            (dict(purpose="crash_check"), "format: a crash check has fixed sizes"),
            *((changes, runs) for changes in (
                dict(mains=1), dict(mains=3), dict(workers=3), dict(again=["r2-main-00"]),
                dict(rehearsal=sizes | dict(first=1001)), dict(rehearsal=sizes | dict(final_count=5)),
                dict(runs=[one, both, first]), dict(runs=[one, first, second]), dict(runs=[both, one, first, second]),
                dict(runs=[one, both, first, second, second]),
                # The same games once more, under another name.
                dict(runs=[one, both, first, first | dict(name="main-01", deal="main-01")]),
                *(dict(runs=[one, both, first, second | {key: value}]) for key, value in others.items()),
            )),
            (dict(runs=[one | dict(deal_sha256="d" * 64), both, first, second]), digests),
            (dict(runs=[one, both, first, second | dict(deal_sha256=first["deal_sha256"])]), digests),
        ):
            with self.subTest(changes=changes):
                raw = synth.dump(round_ | changes)
                (place / "ROUND-1.json").write_bytes(raw)
                if due is None:
                    self.assertEqual(crash_check.read_round(self.folder, 1, synth.sha(raw)), (place, round_))
                    continue
                with self.assertRaises(c.Refusal) as caught:
                    crash_check.read_round(self.folder, 1, synth.sha(raw))
                self.assertEqual(f"{caught.exception.code}: {caught.exception}", due)

    def test_a_permit_that_does_not_fit_the_round(self):
        round_ = c.read(self.folder / "round-1/ROUND-1.json", self.prepare())
        place, run = self.folder / "round-1", round_["runs"][2]
        crash_check.read_permit(place, round_, run)
        changes = dict(purpose="crash_check", source_commit="d" * 40, executable_sha256="d" * 64,
                       rules_sha256="d" * 64)
        for key, value in changes.items():
            with self.assertRaisesRegex(c.Refusal, f"^main-00 has another {key} in its permit$"):
                crash_check.read_permit(place, round_ | {key: value}, run)
        others = dict(phase="screen", first=run["first"] + 1, count=3, workers=1, deal_sha256="d" * 64)
        for key, value in others.items():
            with self.assertRaisesRegex(c.Refusal, f"^main-00 has another {key} in its permit$"):
                crash_check.read_permit(place, round_, run | {key: value})

    def real(self, **changes):
        approvals = [dict(name=name, sha256=sha256) for name, sha256 in crash_check.APPROVALS.items()]
        return dict(purpose="crash_check", approvals=approvals, approval_sha256=crash_check.SIGNATURE,
                    rehearsal=None) | changes

    def test_a_real_plan_with_made_up_values(self):
        """The list, the numbers and the size of the pool are made up here. Only the approvals are the real ones."""
        inputs = self.plan()["inputs"]
        sizes = self.plan()["rehearsal"]
        with patch.object(c, "PUBLIC_LIST", self.base / "cube_list.json"), \
                patch.object(c, "CRASH_CHECK", range(1000, 1000 + (1 << 18))), \
                patch.object(crash_check, "REAL", sizes), patch.object(crash_check, "CARDS", 109), \
                patch.object(crash_check, "LISTS", {name: inputs[name]["sha256"] for name in crash_check.LISTS}):
            for name in ("cube_list", "gaps", "removals"):
                with self.subTest(name), patch.dict(crash_check.LISTS, {name: "d" * 64}):
                    self.assertEqual(self.try_plan(**self.real()), (2, f"refused: digest: not the survey's {name}\n"))
            with patch.object(crash_check, "CARDS", 110):
                self.assertEqual(self.try_plan(**self.real()), (2, "refused: count: the pool has 109 cards, not 110\n"))
            self.assertEqual(self.held(), ["LOCK"])
            self.prepare(**self.real())
        rules, deal, permit = (self.read(f"round-1/{name}.json")
                               for name in ("rules", "main-00.deal", "main-00.permit"))
        self.assertEqual((rules["status"], rules["approval_sha256"]), ("signed", crash_check.SIGNATURE))
        self.assertEqual((deal["purpose"], deal["approvals"]), ("crash_check", self.real()["approvals"]))
        self.assertEqual([row["name"] for row in permit["approvals"]],
                         ["crash-check-review", "crash-check-rules", "hand-option", "hand-profile",
                          "hand-profile-signature", "owner-answer"])

    def test_plans_that_are_refused(self):
        sizes = self.plan()["rehearsal"]
        *others, last = self.real()["approvals"]
        for changes, says in (
            (dict(purpose="survey"), "mismatch: purpose"),
            (dict(round=0), "format: integer out of range"),
            (dict(round=11), "format: integer out of range"),
            (dict(workers=1), "format: integer out of range"),
            (dict(mains=0), "count: a round has 1 to 16 deals besides its comparison"),
            (dict(mains=17), "count: a round has 1 to 16 deals besides its comparison"),
            (dict(round=9, mains=37), "count: rounds 9 and 10 have 38 new deals"),
            (dict(executable_sha256=None), "format: expected text"),
            (dict(source_commit="e" * 39), "format: bad hex digits"),
            (dict(approval_sha256="b" * 64), "format: invalid value"),
            (dict(inputs=self.plan()["inputs"] | dict(gaps=dict(path="gaps.json", sha256="b" * 64))), "digest: gaps"),
            (dict(approvals=[dict(name="hand-option", sha256=synth.DUMMY)]), "format: approvals"),
            (dict(rehearsal=sizes | dict(final_count=(1 << 17) + 1)), "count: numbers of another round"),
            (dict(rehearsal=sizes | dict(screen_count=(1 << 17) + 1)), "count: numbers of another round"),
            # These two touch the real range, so nothing is dealt.
            (dict(rehearsal=sizes | dict(first=c.CRASH_CHECK.start - 2)), "lock: crash-check range"),
            (dict(rehearsal=sizes | dict(first=c.CRASH_CHECK.stop - 1)), "lock: crash-check range"),
            (self.real(rehearsal=sizes), "format: a crash check has fixed sizes"),
            (self.real(approvals=[]), "format: approvals"),
            (self.real(approvals=others), "digest: approvals"),
            (self.real(approvals=[*others, last | dict(sha256=synth.DUMMY)]), "digest: approvals"),
            (self.real(approval_sha256=synth.DUMMY), "digest: approval_sha256"),
            # Everything else is right, so the list alone stops it, before the first deck.
            (self.real(), "digest: not the survey's cube_list"),
        ):
            with self.subTest(says=says, changes=changes):
                self.assertEqual(self.try_plan(**changes), (2, f"refused: {says}\n"))
                self.assertEqual(self.held(), ["LOCK"])

    def test_the_numbers_of_the_real_rounds(self):
        """Only the numbers. No deck is made."""
        base = 0x4352415348000000
        self.assertEqual((c.CRASH_CHECK.start, len(c.CRASH_CHECK)), (base, 1 << 24))
        self.assertEqual(crash_check.REAL, dict(first=base, screen_count=500, final_count=2_500,
                                                max_physical_decisions=100_000, max_policy_steps=200_000))
        seen = []
        for number in range(1, 11):
            mains = 38 if number > 8 else 16
            runs = crash_check.runs_of(dict(purpose="crash_check", round=number, workers=2, mains=mains, again=[],
                                            rehearsal=None))
            start = base + (number - 1) * 262_144
            self.assertEqual(
                [[run[key] for key in ("name", "deal", "phase", "first", "count", "workers")] for run in runs],
                [*([f"compare-{crew}", "compare", "screen", start, 500, workers]
                   for crew, workers in (("one", 1), ("all", 2))),
                 *([f"main-{main:02}"] * 2 + ["final", start + 131_072 + main * 2_500, 2_500, 2]
                   for main in range(mains))])
            seen += [(run["first"], run["first"] + run["count"]) for run in runs[1:]]
        self.assertTrue(all(last <= first for (_, last), (first, _) in zip(seen, seen[1:])))
        self.assertLess(seen[-1][1], c.CRASH_CHECK.stop)
        # A deal that is played again keeps the numbers of its first round.
        for name, due in (("r1-compare", ("screen", base, 500)),
                          ("r9-main-03", ("final", base + 8 * 262_144 + 131_072 + 7_500, 2_500))):
            self.assertEqual(crash_check.deal_of(name, 5, crash_check.REAL), due)

    def test_deals_of_a_failed_round(self):
        self.prepare()
        plan, sizes = dict(round=2, again=["r1-compare", "r1-main-00"]), self.plan()["rehearsal"]
        for receipt in (dict(failed=[]), dict(failed=["compare", "main-00"], purpose="crash_check")):
            self.judged(1, **receipt)
            self.assertEqual(self.try_plan(**plan),
                             (2, "refused: mismatch: r1-compare did not fail in another round\n"))
        self.judged(1, failed=["compare", "main-00"])
        for changes, due in (
            (dict(again=["main-00"]), "mismatch: main-00 did not fail in another round"),
            (dict(again=["r1-main-01"]), "mismatch: r1-main-01 did not fail in another round"),
            (dict(again=["r1-main-00"] * 2), "mismatch: a deal was named twice"),
            (dict(mains=15), "count: a round has 1 to 16 deals besides its comparison"),
            (dict(round=9, mains=38), "count: rounds 9 and 10 have 38 new deals"),
            # Other numbers, or another limit for the same numbers, would be other games.
            (dict(rehearsal=sizes | dict(first=1001)), "mismatch: r1-compare had other sizes"),
            (dict(rehearsal=sizes | dict(max_policy_steps=201), again=["r1-main-00"]),
             "mismatch: r1-main-00 had other sizes"),
        ):
            self.assertEqual(self.try_plan(**plan | changes), (2, f"refused: {due}\n"))
        sha256 = self.prepare(**plan)
        old = self.read("round-1/ROUND-1.json")["runs"]
        new = crash_check.read_round(self.folder, 2, sha256)[1]["runs"]
        self.assertEqual([run["name"] for run in new],
                         ["compare-one", "compare-all", "main-00", "r1-compare-one", "r1-compare-all", "r1-main-00"])
        for before, after in zip(old, new[3:], strict=True):
            for key in ("phase", "first", "count", "workers", "deal_sha256"):
                self.assertEqual(before[key], after[key])
        self.assertEqual(new[0]["first"], old[0]["first"] + (1 << 18))
        # It fails once more, and keeps its name.
        self.judged(2, failed=["r1-main-00"])
        self.prepare(round=3, mains=0, again=["r1-main-00"])
        self.assertEqual(self.read("round-3/ROUND-3.json")["runs"][2]["name"], "r1-main-00")

    def test_round_10_needs_a_failed_round_9(self):
        tiny = self.plan()["rehearsal"] | dict(screen_count=1, final_count=1)
        ten = dict(round=10, mains=38, rehearsal=tiny)
        refused = (2, "refused: mismatch: round 9 did not fail\n")
        self.assertEqual(self.try_plan(**ten), refused)
        self.prepare(round=9, mains=38, rehearsal=tiny)
        same = self.plan()
        self.judged(9, purpose="crash_check")
        self.assertEqual(self.try_plan(**ten), refused)
        for key in ("source_commit", "executable_sha256"):
            self.judged(9, **{key: same[key]})
            self.assertEqual(self.try_plan(**ten), (2, f"refused: mismatch: round 9 had the same {key}\n"))
        # A round before the next build may take in what failed in round 9.
        self.judged(9, failed=["main-37"])
        self.prepare(round=2, again=["r9-main-37"], rehearsal=tiny)
        nine, two = (self.read(f"round-{number}/ROUND-{number}.json")["runs"][-1] for number in (9, 2))
        self.assertEqual((two["name"], two["first"]), ("r9-main-37", nine["first"]))
        self.judged(2)
        self.prepare(**ten)

    def test_one_open_round_at_a_time(self):
        """Not even its purpose matters. Only its receipt lets another round in."""
        (self.folder / "round-9").mkdir()
        self.assertEqual(self.try_plan(), (2, "refused: open: round-9 is not judged yet\n"))
        self.judged(9, purpose="crash_check")
        self.prepare()
        self.assertEqual(self.try_plan(round=2), (2, "refused: open: round-1 is not judged yet\n"))

    def test_a_round_gets_its_name_last(self):
        """The disk has every file by then. So a power failure leaves a whole round, or none.

        And it has the name before anybody reads the digest.
        """
        def files(place):
            return {path.relative_to(place): path.read_bytes() for path in place.rglob("*") if path.is_file()}

        def sync():
            [place] = self.folder.rglob("round-1")
            seen.append((place.parent == self.folder, files(place)))

        seen = []
        with patch.object(crash_check, "sync", sync):
            self.prepare()
        whole = files(self.folder / "round-1")
        self.assertEqual(seen, [(False, whole), (True, whole)])

    def test_ends_that_only_the_owner_can_change(self):
        for number, receipt in ((9, dict(due=["main-00"])), (9, dict(due=["main-00"], result="unfinished")),
                                (9, dict(result="passed")), (10, dict(result="passed")),
                                (10, dict(due=["main-00"], result="unfinished")), (10, {})):
            with self.subTest(number=number, receipt=receipt):
                self.judged(number, **receipt)
                self.assertEqual(self.try_plan(), (2, OWNER.format(number)))
                # The other purpose goes on.
                self.judged(number, purpose="crash_check", **receipt)
                self.prepare()
                shutil.rmtree(self.folder)
                self.folder.mkdir()
        self.judged(8, due=["main-00"])
        self.prepare()


class LogTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.own = Path(tmp.name) / "own"
        crash_check.make_start(self.own)

    def test_only_known_lines(self):
        entry = survey_launch.ENTRY
        panic = "\nthread 'cube-survey-3' (77) panicked at mtg-kernel/src/a.rs:80:13:\na card's name\n"
        for text, kept, codes in (
            (f"\nrunning 1 test\ntest {entry} ... ok\n", "running 1 test\n", []),
            (f"\nrunning 1 test\ntest {entry} ... a card's name\nok\n", "running 1 test\n", []),
            (f"test {entry} ... FAILED\n", "", []),
            (f"test {entry} ... a card's name\nFAILED\n", "", []),
            (f"test {entry} ... running 1 test\n", "running 1 test\n", []),
            (f"test {entry} has been running for over 60 seconds\n", "", []),
            (f"\nfailures:\n\nfailures:\n    {entry}\n", f"failures:\nfailures:\n    {entry}\n", []),
            ("test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4113 filtered out; finished in 9.10s\n",
             None, []),
            ("a card's name\n\n\nengine_halted: a card's name\nok a card's name\n\xe9\xff\n", "", []),
            ("a card's name, running 1 test\nrunning 1 test, a card's name\n", "", []),
            ("engine_halted: cube-crash-check: a card's name\n", "", []),
            ("a card's name, memory allocation of 64 bytes failed\n", "", []),
            (panic, "panicked at mtg-kernel/src/a.rs:80:13\n", ["panicked"]),
            ("a card's name" + panic[1:], "panicked at mtg-kernel/src/a.rs:80:13\n", ["panicked"]),
            (panic * 2, "panicked at mtg-kernel/src/a.rs:80:13\n" * 2, ["panicked"] * 2),
            ("a card's name panicked at will", "panicked at an unknown place\n", ["panicked"]),
            ("aborting due to panic at a.rs:1:2:\na card's name\n", "aborting due to panic at a.rs:1:2\n", ["abort"]),
            ("thread caused non-unwinding panic. aborting.\n", None, ["abort"]),
            ("\nthread 'cube-survey-0' (5) has overflowed its stack\nfatal runtime error: stack overflow, aborting\n",
             "thread 'cube-survey-0' (5) has overflowed its stack\nfatal runtime error: stack overflow, aborting\n",
             ["abort"] * 2),
            ("memory allocation of 64 bytes failed\n", None, ["abort"]),
            (f"test {entry} ... memory allocation of 64 bytes failed a card's name\n",
             "memory allocation of 64 bytes failed\n", ["abort"]),
            ("cube-crash-check: worker 0: a panic outside a game\n", None, []),
            (f"test {entry} ... cube-crash-check: no disk", "cube-crash-check: no disk\n", []),
            (f"test {entry} ... cube-crash-check: the given files differ: pool.set\n",
             "cube-crash-check: the given files differ: pool.set\n", ["difference"]),
            ("cube-crash-check: the given files differ\n", None, []),
        ):
            with self.subTest(text):
                shutil.rmtree(self.own)
                crash_check.make_start(self.own)
                log = io.BytesIO()
                watch = crash_check.Watch(self.own, log, {})
                for line in text.encode("latin-1").split(b"\n"):
                    watch.hear_program(line)
                self.assertEqual(log.getvalue().decode(), text if kept is None else kept)
                self.assertEqual(crash_check.codes_of(self.own), codes)
                for path in self.own.iterdir():
                    self.assertNotIn(b"card", path.read_bytes())

    def test_the_first_error_takes_the_mark_away(self):
        """Then the start has an error, also if its row was cut or never written."""
        def names():
            return sorted(path.name for path in self.own.iterdir())

        self.assertEqual((names(), crash_check.codes_of(self.own)), (["clean"], []))
        with patch.object(crash_check, "append", side_effect=FULL), self.assertRaises(OSError):
            crash_check.add_error(self.own, "first", "")
        self.assertEqual((names(), crash_check.codes_of(self.own)), ([], ["not_written"]))
        crash_check.make_start(self.own.with_name("other"))
        self.own = self.own.with_name("other")
        seen = []
        with patch.object(crash_check, "sync", lambda: seen.append(names())), \
                patch.object(os, "fsync", lambda _: seen.append(crash_check.codes_of(self.own))):
            crash_check.add_error(self.own, "second", "")
        self.assertEqual(seen, [[], ["second"]])
        with (self.own / "errors.jsonl").open("ab") as file:
            file.write(b'\n{"index":')
        crash_check.add_error(self.own, "last", "")
        self.assertEqual((names(), crash_check.codes_of(self.own)),
                         (["errors.jsonl"], ["second", "not_written", "last"]))

    def test_a_start_and_its_end_get_their_names_last(self):
        """The disk has everything by then, also what the program wrote, and it has each name right after."""
        def names():
            return sorted(path.relative_to(self.own.parent).as_posix() for path in self.own.parent.rglob("*"))

        seen = []
        shutil.rmtree(self.own)
        with patch.object(crash_check, "sync", lambda: seen.append(names())):
            crash_check.make_start(self.own)
            crash_check.write_end(self.own, "finished")
        self.assertEqual(seen, [[".own", ".own/clean"], ["own", "own/clean"],
                                ["own", "own/.end.json", "own/clean"], ["own", "own/clean", "own/end.json"]])

    @on_linux
    def test_a_sync_is_for_all_files(self):
        with patch.object(os, "sync") as sync:
            crash_check.sync()
        sync.assert_called_once_with()

    def test_only_a_begin_and_an_end_start_the_time_again(self):
        clock = SetClock()
        error = c.encode(["error", crash_check.error_row(0, [("code", "")])])
        with patch.object(crash_check, "time", clock):
            watch = crash_check.Watch(self.own, None, {})
            for message, again in ((b'["begin",0]', True), (error, False), (b'["end",0,""]', True),
                                   (b'["done",false]', False)):
                clock.now += 1
                watch.hear_checker(0, message)
                self.assertEqual(watch.last == clock.now, again, message)

    def test_an_event_after_a_time_limit(self):
        """A game begins or ends after 31 minutes, before the script has looked at the clock again."""
        for minutes, codes in (([30, 30], []), ([31], ["standstill"]), ([30, 31, 1], ["standstill"]),
                               ([30] * 6, []), ([30] * 6 + [1, 1], ["too_long"])):
            with self.subTest(minutes):
                shutil.rmtree(self.own)
                crash_check.make_start(self.own)
                clock = SetClock()
                with patch.object(crash_check, "time", clock):
                    watch = crash_check.Watch(self.own, None, {})
                    for event, more in enumerate(minutes):
                        clock.now += more * 60
                        message = ["end", event // 2, ""] if event % 2 else ["begin", event // 2]
                        watch.hear_checker(0, c.encode(message))
                self.assertEqual(crash_check.codes_of(self.own), codes)

    def test_an_event_has_one_time(self):
        """A second goes by with each look at the clock. The time between two events still counts in full."""
        for seconds, codes in ((crash_check.STANDSTILL, []), (crash_check.STANDSTILL + 1, ["standstill"])):
            with self.subTest(seconds):
                shutil.rmtree(self.own)
                crash_check.make_start(self.own)
                clock = SlowClock()
                with patch.object(crash_check, "time", clock):
                    watch = crash_check.Watch(self.own, None, {})
                    watch.hear_checker(0, b'["begin",0]')  # At 2.
                    clock.now = seconds + 1
                    watch.hear_checker(0, b'["end",0,""]')  # At 2 + `seconds`.
                self.assertEqual(crash_check.codes_of(self.own), codes)

    def test_messages_that_do_not_fit(self):
        """Such a process has a fault, so nobody can trust its checks."""
        begin, end, cut, done = b'["begin",0]', b'["end",0,""]', b'["done",true]', b'["done",false]'
        error = c.encode(["error", crash_check.error_row(0, [("code", "")])])
        for known, wrong in (
            ([], end), ([], b'["ready"]'), ([], b'["done"]'), ([], b'["done",false,0]'), ([], b'["stop",false]'),
            ([], b'"done"'), ([], b"{}"), ([], b""), ([], b"done"),
            ([begin], begin), ([begin], b'["begin",1]'), ([begin], b'["end",1,""]'), ([begin, end], end),
            ([cut], begin), ([cut], error), ([cut], done), ([cut], b""),
        ):
            with self.subTest(known=known, wrong=wrong):
                shutil.rmtree(self.own)
                crash_check.make_start(self.own)
                watch = crash_check.Watch(self.own, None, {})
                for message in known:
                    watch.hear_checker(0, message)
                self.assertEqual(crash_check.codes_of(self.own), [])
                watch.hear_checker(0, wrong)
                self.assertEqual(crash_check.rows_of(self.own / "errors.jsonl"), [crash_check.error_row(
                    None, [("check_failed", "an unknown message from a process that checks games")])])
                self.assertEqual(watch.done, {0: True} if cut in known else {})
                # The other process may still say it.
                watch.hear_checker(1, begin.replace(b"0", b"5"))
                self.assertEqual(crash_check.codes_of(self.own), ["check_failed"])


class SetClock:
    """Shows what a test sets, in seconds."""

    now = 0

    def monotonic(self):
        return self.now


class SlowClock(SetClock):
    """Goes on by one second with each look."""

    def monotonic(self):
        self.now += 1
        return self.now


class FastClock:
    """Runs ten thousand times as fast as soon as the stand-in has made a file with the name `later`."""

    def __init__(self, base):
        self.mark, self.since = base / "later", None

    def __getattr__(self, name):
        return getattr(time, name)

    def monotonic(self):
        now = time.monotonic()
        if self.since is None and self.mark.exists():
            self.since = now
        return now if self.since is None else now + 10_000 * (now - self.since)


@on_linux
class RunTests(Rounds):
    def run_round(self, sha256, *options, does=ALL_GAMES, number=1):
        return self.call("run", self.folder, number, sha256, self.program, *options, does=does)

    def judge(self, sha256, *options):
        return self.call("judge", self.folder, 1, sha256, *options)

    def errors(self, name):
        return crash_check.rows_of(self.folder / f"round-1/{name}/errors.jsonl")

    def names(self, name):
        path = self.folder / "round-1" / name
        return sorted(item.relative_to(path).as_posix() for item in path.rglob("*") if item.is_file())

    def test_a_round_from_the_plan_to_the_receipt(self):
        sha256 = self.prepare(mains=2)
        # Two workers bring the games in another order than one.
        does = ("begin_run(); [play(index) for index in range(count)[::-1 if permit['workers'] == 2 else 1]]; "
                "finish()")
        with patch.object(crash_check, "GROUP", 3):
            code, said = self.run_round(sha256, does=does)
        self.assertEqual(code, 0, said)
        names = ["compare-one", "compare-all", "main-00", "main-01"]
        self.assertEqual(said, says(*((name, "running", "finished") for name in names)))
        for name in names:
            self.assertEqual(self.names(name), [
                "clean", "digests.jsonl", "end.json", "run.exit.json", "run.log",
                "run/finished.json", "run/start_checks.json", "run/started.json", "run/timing.json"])
            end = self.read(f"round-1/{name}/end.json")
            self.assertEqual((end["end"], end["running"]), ("finished", []))
            self.assertEqual(sorted([*end["files"], "end.json"]), self.names(name))
        one, both, main = (crash_check.rows_of(self.folder / f"round-1/{name}/digests.jsonl") for name in names[:3])
        self.assertEqual(one, both)
        self.assertEqual([(row["index"], row["games"]) for row in one], [(0, 1), (1, 1), (2, 1)])
        self.assertEqual([(row["index"], row["games"]) for row in main], [(0, 3), (3, 1)])
        plays = crash_check.rows_of(self.folder / "PLAYS.jsonl")
        self.assertEqual([(row["run"], row["games"], row["round"]) for row in plays],
                         [(name, games, 1) for name, games in zip(names, (3, 3, 4, 4))])

        # Nothing is left to play.
        self.assertEqual(self.run_round(sha256), (0, says(*((name, "finished") for name in names))))
        for number, receipt in ((3, dict(result="passed")), (4, dict(purpose="crash_check")), (5, {}), (9, {})):
            self.judged(number, **receipt)
        code, said = self.judge(sha256)
        self.assertEqual(code, 0, said)
        raw = (self.folder / "round-1/RECEIPT-1.json").read_bytes()
        self.assertEqual(said, f"round 1: passed, {synth.sha(raw)}\n")
        receipt = json.loads(raw)
        self.assertEqual(raw, synth.dump(receipt))
        keys = ("result", "plays", "different_games", "errors", "failed", "due", "again", "failed_rounds")
        self.assertEqual([receipt[key] for key in keys], ["passed", 14, 11, {}, [], [], [], [5, 9]])
        self.assertEqual(sorted(receipt["ends"]), sorted(names))
        for again in (self.judge(sha256), self.run_round(sha256)):
            self.assertEqual(again, (2, "refused: file_set: the round is judged already\n"))

    def test_normal_stops_leave_no_trace(self):
        """Two runs differ only in their games, and the engine prints a line. Only the digests and the times differ."""
        stops = dict(enumerate(("terminal_halted", "refusal_encoding", "terminal_limit", "natural")))
        trees = []
        for kinds, line in (({}, ""), (stops, "say('engine_halted: ' + load(permit['pool'])['rows'][0]['name']); ")):
            shutil.rmtree(self.folder)
            self.folder.mkdir()
            sha256 = self.prepare()
            code, said = self.run_round(sha256, does=f"play_all({kinds}); {line}finish()")
            self.assertEqual(code, 0, said)
            code, judged = self.judge(sha256)
            self.assertEqual(code, 0, judged)
            tree = {path.relative_to(self.folder).as_posix(): path.read_bytes()
                    for path in self.folder.rglob("*") if path.is_file()}
            digests = {name: tree.pop(name) for name in [*tree] if name.endswith("digests.jsonl")}
            for name in tree:
                if name.endswith("end.json"):
                    end = json.loads(tree[name])
                    del end["files"]["digests.jsonl"], end["seconds"]
                    tree[name] = end
            receipt = tree["round-1/RECEIPT-1.json"] = json.loads(tree["round-1/RECEIPT-1.json"])
            del receipt["ends"], receipt["seconds"]
            self.assertEqual(tree["round-1/main-00/run.log"], b"running 1 test\ntest result: ok. 1 passed; 0 failed; "
                             b"0 ignored; 0 measured; 4113 filtered out; finished in 0.05s\n")
            plays = tree["PLAYS.jsonl"] = [json.loads(row) for row in tree["PLAYS.jsonl"].split(b"\n")]
            for row in plays:
                del row["utc"]
            trees.append((said, judged.split(",")[0], tree, digests))
        (*first, digests), (*second, others) = trees
        self.assertEqual(first, second)
        self.assertEqual(digests.keys(), others.keys())
        self.assertTrue(all(digests[name] != others[name] for name in digests))

    def checker(self, hears="pass", ends="pass", says="True"):
        """The true check at the end of each pipe, but with one fault: at a line, at its end, or in what it says."""
        path = self.base / "checker.py"
        path.write_text(f"""import os, sys, time
from pathlib import Path
sys.path.insert(0, {str(TOOLS)!r})
import crash_check, survey_common

def lines():
    for line in sys.stdin.buffer:
        {hears}
        yield line

def say(*message):
    if {says}:
        os.write(1, survey_common.encode(message) + b"\\n")

crash_check.check_worker(Path(sys.argv[2]), sys.argv[3], lines(), say)
{ends}
""", encoding="utf-8")
        return patch.object(crash_check, "HERE", path)

    def start(self, does, name="main-00", clock=None):
        """Starts the stand-in for one run in a new copy of the round. Returns that start's folder."""
        self.copies = getattr(self, "copies", 0) + 1
        folder = self.base / f"copy-{self.copies}"
        shutil.copytree(self.folder, folder)
        place, round_ = crash_check.read_round(folder, 1, self.sha256)
        run = next(run for run in round_["runs"] if run["name"] == name)
        with patch.dict(os.environ, {"STAND_IN": does}), patch.object(crash_check, "time", clock or time):
            crash_check.start(folder, place, round_, run, self.program)
        return place / name

    def test_every_error(self):
        self.sha256 = self.prepare()
        panic = "say(\"\\nthread 'x' (3) panicked at src/a.rs:1:2:\\na card's name\")"
        for does, end, codes in (
            # The run says that it is finished.
            (f"play_all(); {panic}; finish()", "finished", ["panicked"]),
            ("play_all({2: 'step_error'}); finish()", "finished", ["void_class"]),
            ("play_all({2: 'refused_session'}); finish()", "finished", ["void_class", "cards_incomplete"]),
            ("play_all(); play(1); finish()", "finished", ["twice"]),
            ("play_all(); begin(4); finish()", "finished", ["foreign"]),
            ("begin_run(); play(0); play(2); finish()", "finished", ["missing"]),
            ("begin_run(); [play(index) for index in (0, 1, 2)]; begin(3); finish()", "finished", ["missing"]),
            ("play_all(); finish(workers=5)", "finished", ["damaged"]),
            ("play_all(); change('started.json', policy={}); finish()", "finished", ["damaged"]),
            ("play_all(); change('start_checks.json', games=5); finish()", "finished", ["damaged"]),
            ("play_all(); write('games.jsonl', 1); finish()", "finished", ["damaged"]),
            ("begin_run(); [play(index, edit=lambda game: game.ledger[0].update(uniform_word=index * 0 + 1)) "
             "for index in range(count)]; finish()", "finished", ["stream"] * 4),
            ("play_all(); hand_over(0, b'done 4'); finish()", "finished", ["unreadable"]),
            ("play_all(); pipes[0].write(b'begin 4'); finish()", "finished", ["unreadable"]),
            # Its last file is there, but then it ends in another way.
            ("begin_run(); play(0); play(2); finish(); sys.exit(3)", "broken_off", ["missing"]),
            ("begin_run(); play(0); play(2); finish(); stop_file.touch(); wait()", "stop", ["missing"]),
            ("play_all(); pipes[1].write(b'begin 5'); finish(); stop_file.touch(); wait()", "stop", ["unreadable"]),
            ("play_all(); finish(games=5); stop_file.touch(); wait()", "stop", ["damaged"]),
            # It ends without this file.
            ("begin_run(); begin(0); begin(2); sys.exit(1)", "broken_off", ["unreadable"]),
            ("begin_run(); begin(1); [hand_over(1, line) for line in rows(1, 'step_error')[:-1]]; end_by('SIGKILL')",
             "broken_off", ["void_class"]),
            ("begin_run('pool.set'); play_all()", "broken_off", ["difference"]),
            # Its last line has no line break.
            ("begin_run(); say(\"thread 'x' (3) panicked at src/a.rs:1:2:\", end=''); sys.exit(101)",
             "broken_off", ["panicked"]),
            (f"begin_run(); begin(1); {panic}; sys.exit(101)", "broken_off", ["panicked"]),
            ("begin_run(); begin(1); say('memory allocation of 8 bytes failed'); end_by('SIGABRT')",
             "broken_off", ["abort", "crash"]),
            ("begin_run(); play(0); begin(1); end_by('SIGSEGV')", "broken_off", ["crash"]),
        ):
            with self.subTest(does):
                own = self.start(does)
                self.assertEqual(crash_check.codes_of(own), codes)
                self.assertEqual(crash_check.outcome(own), "error")
                found = json.loads((own / "end.json").read_bytes())
                self.assertEqual(found["end"], end)
                self.assertIn("errors.jsonl", found["files"])
                self.assertEqual((own / "digests.jsonl").exists(), end == "finished")
                if "begin(1)" in does:
                    self.assertEqual(found["running"], [1])
                for name in ("run.log", "end.json", "run.exit.json"):
                    self.assertNotIn(b"card", (own / name).read_bytes())

    def test_a_pool_that_does_not_have_its_digest(self):
        """All that the program says about its pool is right, but the rows beside it are others."""
        self.sha256 = self.prepare()
        own = self.start("play_all(); change('start_checks.json', pool=load(permit['pool']) | dict(rows=[])); finish()")
        self.assertEqual([row["reasons"] for row in crash_check.rows_of(own / "errors.jsonl")],
                         [[dict(code="damaged", detail="digest: the pool in start_checks.json")]])

    def test_a_check_that_dies(self):
        """The program plays every game, but nobody has checked them all."""
        self.sha256 = self.prepare()
        # Game 1 is the last one in its pipe, so that the program does not notice.
        does = "begin_run(); [play(index) for index in (0, 2, 3, 1)]; "
        last_row = """if line.startswith(b'game {') and b'"index":1,' in line: os.kill(os.getpid(), 9)"""
        for fault, does, end, errors in (
            (dict(hears=last_row), does + "finish()", "finished", [("check_failed", 1), ("missing", 1)]),
            (dict(hears=last_row), does + "stop_file.touch(); wait()", "stop", [("check_failed", 1)]),
            (dict(ends="sys.exit(3)"), does + "finish()", "finished", [("check_failed", None)] * 2),
            (dict(says="message[0] != 'done'"), does + "finish()", "finished", [("check_failed", None)] * 2),
        ):
            with self.subTest(fault=fault, end=end), self.checker(**fault):
                own = self.start(does)
                self.assertEqual([(row["reasons"][0]["code"], row["index"])
                                  for row in crash_check.rows_of(own / "errors.jsonl")], errors)
                self.assertEqual((crash_check.outcome(own), json.loads((own / "end.json").read_bytes())["end"]),
                                 ("error", end))

    def test_a_start_without_an_error_that_does_not_finish(self):
        self.sha256 = self.prepare()
        for does, end, code, running in (
            ("begin_run(); begin(1); [hand_over(1, line) for line in rows(1, 'terminal_halted')[:-1]]; "
             "end_by('SIGKILL')", "broken_off", 137, [1]),
            ("begin_run(); play(0, 'terminal_limit'); begin(1); end_by('SIGKILL')", "broken_off", 137, [1]),
            ("begin_run(); begin(0); begin(1); fail('no space left')", "broken_off", 1, [0, 1]),
            ("play_all()", "broken_off", 0, []),
            ("play_all(); finish(); sys.exit(3)", "broken_off", 3, []),
            ("play_all(); finish(); stop_file.touch(); wait()", "stop", 137, []),
            # Nothing but the program itself shows that it goes on.
            ("begin_run(); play(0); close_all(); stop_file.touch(); wait()", "stop", 137, []),
        ):
            with self.subTest(does):
                own = self.start(does)
                self.assertEqual((crash_check.codes_of(own), crash_check.outcome(own)), ([], "broken_off"))
                found = json.loads((own / "end.json").read_bytes())
                self.assertEqual((found["end"], found["running"]), (end, running))
                self.assertEqual(json.loads((own / "run.exit.json").read_bytes())["exit_code"], code)
                self.assertFalse((own / "digests.jsonl").exists())

    def test_the_two_time_limits(self):
        self.sha256 = self.prepare()
        # Until then the script has heard all that was handed over.
        soon = f"time.sleep(0.5); open({str(self.base / 'later')!r}, 'a').close()"
        for name, does, ends, end in (
            ("standstill", f"begin_run(); play(0); begin(1); begin(2); {soon}; wait()", "pass", ("broken_off", [1, 2])),
            ("too_long", f"begin_run(); play(0); begin(3); {soon}; wait()", "pass", ("broken_off", [3])),
            # Every pipe is closed, but the program is not over.
            ("standstill", f"play_all(); finish(); close_all(); {soon}; wait()", "pass", ("broken_off", [])),
            # The program is over, but not the check of its games.
            ("standstill", ALL_GAMES, f"{soon}; time.sleep(600)", ("finished", [])),
            ("standstill", ALL_GAMES, f"os.close(1); {soon}; time.sleep(600)", ("finished", [])),
        ):
            with self.subTest(name, does=does, ends=ends), self.checker(ends=ends):
                (self.base / "later").unlink(missing_ok=True)
                # A program that takes too long would stand still long before.
                still = crash_check.STANDSTILL if name == "standstill" else crash_check.LONGEST * 9
                with patch.object(crash_check, "STANDSTILL", still):
                    own = self.start(does, clock=FastClock(self.base))
                self.assertEqual((crash_check.codes_of(own), crash_check.outcome(own)), ([name], "error"))
                found = json.loads((own / "end.json").read_bytes())
                self.assertEqual((found["end"], found["running"]), end)

    def test_a_program_that_has_ended(self):
        """Its last line still counts, and so does the time that ran out after the last look of the loop."""
        for line, seconds, codes in ((b"thread 'x' panicked at src/a.rs:1:2:", 0, ["panicked"]),
                                     (b"", crash_check.LONGEST + 1, ["too_long"])):
            clock, (out, end) = SetClock(), os.pipe()
            os.write(end, line)
            os.close(end)

            def poll():
                clock.now = seconds
                return 0

            own = self.folder / codes[0]
            crash_check.make_start(own)
            with self.subTest(codes), open(out, "rb", buffering=0) as stdout, \
                    patch.object(crash_check, "time", clock), \
                    patch.object(crash_check, "STANDSTILL", crash_check.LONGEST * 9):
                watch = crash_check.Watch(own, io.BytesIO(), {})
                watch.until_over(Mock(stdout=stdout, poll=poll), [], self.folder / "STOP")
                self.assertEqual(crash_check.codes_of(own), codes)

    def test_a_time_limit_and_a_stop(self):
        """At the first look both are there. The run has failed then, and no cause lets it be played again."""
        self.sha256 = self.prepare()

        class Late(crash_check.Watch):
            def __init__(self, own, *others):
                super().__init__(own, *others)
                (own.parents[1] / "STOP").touch()

        with patch.object(crash_check, "STANDSTILL", -1), patch.object(crash_check, "Watch", Late):
            own = self.start("begin_run(); wait()")
        self.assertEqual((crash_check.codes_of(own), crash_check.outcome(own)), (["standstill"], "error"))
        self.assertEqual(json.loads((own / "end.json").read_bytes())["end"], "broken_off")

    def test_a_program_that_ends_right_before_a_stop(self):
        """The script finds the STOP while it still thinks that the program is running."""
        self.sha256 = self.prepare()
        poll, asked = subprocess.Popen.poll, set()

        def late(process):
            """Says once too often that the process is running."""
            if process in asked:
                return poll(process)
            asked.add(process)
            process.wait()
            (self.base / f"copy-{self.copies}/STOP").touch()
            return None

        def found(own):
            return crash_check.codes_of(own), json.loads((own / "end.json").read_bytes())["end"]

        for does, end in (("begin_run(); play(0); sys.exit(1)", "broken_off"), (ALL_GAMES, "finished")):
            with self.subTest(end), patch.object(subprocess.Popen, "poll", late):
                self.assertEqual(found(self.start(does)), ([], end))
        # Somebody else has killed it, and the STOP comes while the script still hears the checks.
        stop = "Path(sys.argv[2]).parents[1].joinpath('STOP').touch(); time.sleep(0.5)"
        with self.checker(ends=stop):
            self.assertEqual(found(self.start("begin_run(); play(0); end_by('SIGKILL')")), ([], "broken_off"))

    def test_a_stop_before_the_start_is_counted(self):
        sha256 = self.prepare()
        check_limit = crash_check.check_limit

        def stop(*arguments):
            check_limit(*arguments)
            (self.folder / "STOP").touch()

        with patch.object(crash_check, "check_limit", stop):
            self.assertEqual(self.run_round(sha256),
                             (3, says(("compare-one", "running", "waits for the end of the STOP"))))
        self.assertFalse((self.folder / "PLAYS.jsonl").exists())
        self.assertFalse((self.folder / "round-1/compare-one").exists())

    def test_a_stop_right_before_the_program(self):
        """The start is counted by then. It ends without a program, and waits for its cause like every other one."""
        sha256 = self.prepare()
        open_run = survey_launch.open_run

        def stop(*arguments):
            (self.folder / "STOP").touch()
            return open_run(*arguments)

        with patch.object(survey_launch, "open_run", stop):
            code, said = self.run_round(sha256, does="run.mkdir()")
        self.assertEqual((code, said), (3, says(("compare-one", "running", "waits for its cause"))))
        self.assertEqual(self.names("compare-one"), ["clean", "end.json", "run.log"])
        self.assertFalse((self.folder / "round-1/compare-one/run").exists())
        end = self.read("round-1/compare-one/end.json")
        self.assertEqual([end[key] for key in ("end", "running", "seconds")], ["stop", [], None])
        [play] = crash_check.rows_of(self.folder / "PLAYS.jsonl")
        self.assertEqual((play["run"], play["games"]), ("compare-one", 3))

    def test_a_stop_and_the_second_start(self):
        sha256 = self.prepare()
        code, said = self.run_round(sha256, does="begin_run(); play(0, 'terminal_halted'); begin(1); "
                                                 "stop_file.touch(); wait()")
        self.assertEqual((code, said), (3, says(("compare-one", "running", "waits for its cause"))))
        own = self.folder / "round-1/compare-one"
        end = self.read("round-1/compare-one/end.json")
        self.assertEqual((end["end"], end["running"], crash_check.codes_of(own)), ("stop", [], []))
        self.assertFalse((own / "digests.jsonl").exists())
        # Only a person can write the cause. One that says nothing is none.
        cause = ["--cause", "compare-one", " "]
        self.assertEqual(self.run_round(sha256, *cause), (2, "refused: format: a cause without a text\n"))
        self.assertEqual(self.run_round(sha256), (3, says(("compare-one", "waits for its cause"))))
        self.assertFalse((own / "cause.json").exists())
        cause[2] = "a reservation"
        self.assertEqual(self.run_round(sha256, *cause),
                         (3, says(("compare-one", "waits for the end of the STOP"))))
        (self.folder / "STOP").unlink()
        before = self.names("compare-one")
        self.assertEqual(self.run_round(sha256)[0], 0)
        self.assertEqual(self.names("compare-one.1"), before)
        clean = self.base / "clean"
        shutil.copytree(self.folder, clean)
        self.assertEqual(self.judge(sha256)[0], 0)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual((receipt["plays"], receipt["different_games"]), (3 * 3 + 4, 7))
        self.assertEqual(receipt["again"], [dict(run="compare-one.1", cause="a reservation")])
        # An error in the first start counts too.
        shutil.rmtree(self.folder)
        clean.rename(self.folder)
        old = self.folder / "round-1/compare-one.1"
        crash_check.add_error(old, "panicked", "")
        (old / "end.json").write_bytes(synth.dump(end | dict(files=crash_check.digests_of(old))))
        self.assertEqual(self.judge(sha256)[0], 1)
        self.assertEqual(self.read("round-1/RECEIPT-1.json")["errors"], dict(panicked=1))

    def test_an_error_before_a_stop(self):
        """The program is ended before the last row of a game, but the stop row is there."""
        sha256 = self.prepare()
        does = "begin_run(); begin(0); [hand_over(0, line) for line in rows(0, 'step_error')[:-1]]; "
        self.assertEqual(self.run_round(sha256, does=does + "stop_file.touch(); wait()"), (3, says(
            ("compare-one", "running", "error"), ("compare-all", "waits for the end of the STOP"))))
        (self.folder / "STOP").unlink()
        # The round goes on, but not with this run.
        self.assertEqual(self.run_round(sha256), (1, says(
            ("compare-one", "error"), ("compare-all", "running", "finished"), ("main-00", "running", "finished"))))
        self.assertEqual(self.judge(sha256)[0], 1)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("result", "errors", "failed", "again")],
                         ["failed", {"void_class": 1}, ["compare"], []])

    def test_a_difference_before_a_stop(self):
        """The digests of a start that was ended are gone, but not what the script saw in them."""
        sha256 = self.prepare()
        other = "begin_run(); play(1, 'terminal_limit'); play(0); stop_file.touch(); wait()"
        does = f"exec({other!r} if permit['workers'] == 2 else {ALL_GAMES!r})"
        self.assertEqual(self.run_round(sha256, does=does), (3, says(
            ("compare-one", "running", "finished"), ("compare-all", "running", "error"),
            ("main-00", "waits for the end of the STOP"))))
        [error] = self.errors("compare-all")
        self.assertEqual((error["index"], [reason["code"] for reason in error["reasons"]]), (1, ["digests_differ"]))
        self.assertFalse((self.folder / "round-1/compare-all/digests.jsonl").exists())
        (self.folder / "STOP").unlink()
        self.assertEqual(self.run_round(sha256), (1, says(
            ("compare-one", "finished"), ("compare-all", "error"), ("main-00", "running", "finished"))))
        self.assertEqual(self.judge(sha256)[0], 1)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("errors", "failed", "again")],
                         [{"digests_differ": 1}, ["compare"], []])

    def test_a_script_that_dies(self):
        sha256 = self.prepare()
        pid = self.base / "pid"
        script = [sys.executable, "-I", "-B", TOOLS / "crash_check.py", "run", self.folder, "1", sha256, self.program]
        does = f"begin_run(); begin(0); open({str(pid)!r}, 'w').write(str(os.getpid()) + '.'); wait()"
        with subprocess.Popen(script, env=os.environ | {"STAND_IN": does}, stdout=subprocess.PIPE) as process:
            until = time.monotonic() + 60
            while not pid.exists() or not pid.read_text().endswith("."):
                self.assertLess(time.monotonic(), until)
                time.sleep(0.05)
            # Without the lock `prepare` would read the receipts, and then say that round 1 is still open.
            meanwhile = [self.try_plan(round=2), self.judge(sha256, "--unfinished"), self.run_round(sha256)]
            process.kill()
        self.assertEqual(meanwhile, [(2, "refused: lock: another run is going on\n")] * 3)
        status = Path("/proc", pid.read_text()[:-1], "status")

        def gone():
            try:
                return "\nState:\tZ" in status.read_text()
            except (FileNotFoundError, ProcessLookupError):
                return True

        while not gone():
            self.assertLess(time.monotonic(), until)
            time.sleep(0.05)

        # The next call finds no error, and nobody has told it the cause.
        self.assertEqual(self.run_round(sha256), (3, says(("compare-one", "waits for its cause"))))
        self.assertEqual(self.read("round-1/compare-one/end.json")["end"], "broken_off")
        for option in (("--cause", "main-00", "a test"), ("--unclear", "other")):
            self.assertEqual(self.run_round(sha256, *option),
                             (2, f"refused: mismatch: {option[1]} waits for no cause\n"))
        self.assertEqual(self.run_round(sha256, "--cause", "compare-one", "a test killed it")[0], 0)
        self.assertEqual(self.judge(sha256)[0], 0)
        self.assertEqual(self.read("round-1/RECEIPT-1.json")["again"],
                         [dict(run="compare-one.1", cause="a test killed it")])

    def test_a_script_that_dies_after_the_program_has_finished(self):
        """The next call checks the files that the program left. Only if they are right, a cause can help."""
        wrong = "change('start_checks.json', pool={}); "
        own = self.folder / "round-1/compare-one"
        for change, state, codes, answer in (
            ("", "waits for its cause", [], "round 1, compare-one: running"),
            (wrong, "error", ["damaged"], "refused: mismatch: compare-one waits for no cause"),
        ):
            with self.subTest(state):
                sha256 = self.prepare()
                script = [sys.executable, "-I", "-B", TOOLS / "crash_check.py", "run", self.folder, "1", sha256,
                          self.program]
                does = f"play_all(); {change}finish(); os.kill(os.getppid(), signal.SIGKILL); wait()"
                done = subprocess.run(script, env=os.environ | {"STAND_IN": does}, stdout=subprocess.DEVNULL)
                self.assertEqual((done.returncode, crash_check.codes_of(own)), (-9, []))
                cause = ("--cause", "compare-one", "a test killed it")
                said = [self.run_round(sha256, *options)[1].split("\n")[0] for options in ((), cause)]
                self.assertEqual(said, [f"round 1, compare-one: {state}", answer])
                self.assertEqual(crash_check.codes_of(own), codes)
                shutil.rmtree(self.folder)
                self.folder.mkdir()

        # This time the script had written the damage down before it could not go on.
        sha256 = self.prepare()
        with patch.object(survey_launch, "write_exit", side_effect=FULL):
            self.assertEqual(self.run_round(sha256, does=f"play_all(); {wrong}finish()")[0], 3)
        self.assertEqual(self.run_round(sha256)[0], 1)
        self.assertEqual(crash_check.codes_of(own), ["damaged"])

    def test_a_script_that_ends_between_a_charge_and_its_folder(self):
        sha256 = self.prepare()
        cause = ()
        for before in (0, 1):
            with patch.object(crash_check, "make_start", side_effect=FULL):
                self.assertEqual(self.run_round(sha256, *cause),
                                 (3, says(("compare-one", "running", f"broken off, {FULL}"))))
            self.assertEqual(self.judge(sha256, "--unfinished"), (
                2, f"refused: count: compare-one has {before} folders, but {before + 1} rows in PLAYS.jsonl\n"))
            self.assertEqual(self.run_round(sha256), (3, says(("compare-one", "waits for its cause"))))
            self.assertEqual(self.names("compare-one"), ["clean", "end.json"])
            cause = ("--cause", "compare-one", "a full disk")
        self.assertEqual(self.run_round(sha256, *cause)[0], 0)
        self.assertEqual(self.judge(sha256)[0], 0)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual((receipt["plays"], [row["run"] for row in receipt["again"]]),
                         (4 * 3 + 4, ["compare-one.1", "compare-one.2"]))

    def test_charges_and_folders_that_do_not_fit(self):
        sha256 = self.prepare()
        self.assertEqual(self.run_round(sha256)[0], 0)
        plays, own = self.folder / "PLAYS.jsonl", self.folder / "round-1/compare-one"
        one, *others = plays.read_bytes().split(b"\n")

        def refused(folders, charged):
            plays.write_bytes(b"\n".join([one] * charged + others))
            due = (2, f"refused: count: compare-one has {folders} folders, but {charged} rows in PLAYS.jsonl\n")
            self.assertEqual((self.run_round(sha256), self.judge(sha256)), (due, due))

        refused(1, 0)
        refused(1, 2)
        # The first of three starts is missing.
        shutil.copytree(own, own.with_name("compare-one.2"))
        refused(1, 3)
        own.rename(self.base / "aside")
        refused(0, 2)

    def test_an_error_that_a_full_disk_keeps_out(self):
        """The mark goes first, and that needs no space. Then no cause makes up for the error."""
        sha256 = self.prepare()
        written = crash_check.append

        def append(path, row):
            if path.name == "errors.jsonl":
                raise FULL
            written(path, row)

        for name, does in (("compare-one", "play_all({1: 'panic'}); finish()"),
                           ("compare-all", "begin_run('pool.set')")):
            with patch.object(crash_check, "append", append):
                code, said = self.run_round(sha256, does=does)
            self.assertEqual((code, said.split("\n")[-3:]),
                             (3, [f"round 1, {name}: running", f"round 1, {name}: broken off, {FULL}", ""]))
            self.assertFalse({"clean", "end.json", "errors.jsonl"} & {*self.names(name)})
        for option in (("--cause", "compare-all", "a full disk"), ("--unclear", "compare-all")):
            self.assertEqual(self.run_round(sha256, *option),
                             (2, "refused: mismatch: compare-all waits for no cause\n"))
        self.assertEqual(self.run_round(sha256), (1, says(
            ("compare-one", "error"), ("compare-all", "error"), ("main-00", "running", "finished"))))
        self.assertEqual(self.judge(sha256)[0], 1)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("errors", "failed", "again")],
                         [{"not_written": 2}, ["compare"], []])

    def test_a_log_that_a_full_disk_keeps_out(self):
        """The program is ended, but every game that it has handed over is still checked."""
        sha256 = self.prepare()
        open_run = survey_launch.open_run

        class Log(io.FileIO):
            """One line does not fit. Then somebody makes room."""

            full = True

            def write(self, data):
                if self.full:
                    self.full = False
                    raise FULL
                return super().write(data)

        def open_log(*arguments):
            folder, log, environment = open_run(*arguments)
            log.close()
            return folder, Log(log.name, "wb"), environment

        with patch.object(survey_launch, "open_run", open_log):
            slow = "time.sleep(line.startswith(b'game ') / 2)"
            for name, does, hears in (("compare-one", "play(1, 'step_error'); begin_run(); wait()", slow),
                                      ("compare-all", ALL_GAMES, "pass")):
                with self.checker(hears=hears):
                    code, said = self.run_round(sha256, does=does)
                self.assertEqual((code, said.split("\n")[-3:]),
                                 (3, [f"round 1, {name}: running", f"round 1, {name}: broken off, {FULL}", ""]))
        self.assertEqual(self.run_round(sha256),
                         (3, says(("compare-one", "error"), ("compare-all", "waits for its cause"))))
        self.assertEqual([[row["reasons"][0]["code"] for row in self.errors(name)]
                          for name in ("compare-one", "compare-all")], [["void_class"], []])
        # Nothing went wrong in a game that was still open, so no file names it.
        self.assertEqual(self.read("round-1/compare-one/end.json")["running"], [])

    def test_a_full_disk(self):
        """The next call never takes half a file for a whole one."""
        sha256 = self.prepare()
        written = Path.write_bytes

        def full_at(place, command, *options):
            """The disk is full in the middle of this file."""
            def write_bytes(path, data):
                if path.match(place):
                    written(path, data[:len(data) // 2])
                    raise FULL
                return written(path, data)

            with patch.object(Path, "write_bytes", write_bytes):
                return command(sha256, *options)

        broken = f"broken off, {FULL}"
        # Nothing was counted yet, so the next call starts the run without a cause.
        with patch.object(crash_check, "append", side_effect=FULL):
            self.assertEqual(self.run_round(sha256), (3, says(("compare-one", "running", broken))))
        self.assertEqual(full_at("compare-one/.end.json", self.run_round),
                         (3, says(("compare-one", "running", broken))))
        self.assertTrue((self.folder / "round-1/compare-one/digests.jsonl").exists())
        refused = (2, f"refused: {FULL}\n")
        self.assertEqual(full_at("compare-one/.end.json", self.run_round), refused)
        self.assertEqual(self.run_round(sha256), (3, says(("compare-one", "waits for its cause"))))
        # Nobody can tell that it had finished, and a start that did not finish leaves no digests.
        self.assertFalse((self.folder / "round-1/compare-one/digests.jsonl").exists())
        clean = self.base / "clean"
        shutil.copytree(self.folder, clean)
        self.assertEqual(self.judge(sha256, "--unfinished")[0], 3)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("errors", "due", "different_games")],
                         [{}, ["compare-one", "compare-all", "main-00"], 0])
        shutil.rmtree(self.folder)
        clean.rename(self.folder)
        cause = ("--cause", "compare-one", "a full disk")
        self.assertEqual(full_at("compare-one/.cause.json", self.run_round, *cause), refused)
        self.assertEqual(self.run_round(sha256), (3, says(("compare-one", "waits for its cause"))))
        self.assertEqual(full_at("compare-all/digests.jsonl", self.run_round, *cause),
                         (3, says(("compare-one", "running", "finished"), ("compare-all", "running", broken))))
        self.assertEqual(self.run_round(sha256, "--cause", "compare-all", "a full disk")[0], 0)
        self.assertEqual(full_at("round-1/.RECEIPT-1.json", self.judge), refused)
        self.assertEqual(self.judge(sha256)[0], 0)
        self.assertEqual(self.read("round-1/RECEIPT-1.json")["again"],
                         [dict(run=f"compare-{name}.1", cause="a full disk") for name in ("one", "all")])

    def test_a_cause_that_stays_unclear(self):
        sha256 = self.prepare()
        self.assertEqual(self.run_round(sha256, does="begin_run(); sys.exit(1)"),
                         (3, says(("compare-one", "running", "waits for its cause"))))
        self.assertEqual(self.judge(sha256), (2, "refused: count: still due: compare-one, compare-all, main-00\n"))
        self.assertEqual(self.run_round(sha256, "--unclear", "compare-one"), (1, says(
            ("compare-one", "error"), ("compare-all", "running", "finished"), ("main-00", "running", "finished"))))
        self.assertEqual(self.judge(sha256)[0], 1)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual((receipt["errors"], receipt["failed"], receipt["plays"]), ({"broken_off": 1}, ["compare"], 10))

    def test_the_limit_counts_every_start(self):
        sha256 = self.prepare()
        plays = self.folder / "PLAYS.jsonl"
        row = dict(purpose="crash_check_rehearsal", round=8, games=89_993, run="main-00")
        # Of another purpose, and of the rounds that have limits of their own.
        others = [row | dict(purpose="crash_check"), row | dict(round=9), row | dict(round=10)]
        plays.write_bytes(synth.lines([*others, row]))
        code, said = self.run_round(sha256)
        self.assertEqual(code, 2)
        self.assertEqual(said.split("\n")[-2],
                         "refused: limit: 89999 of 90000 games were started, this run has 4")
        self.assertEqual(self.judge(sha256), (2, "refused: count: still due: main-00\n"))
        self.assertEqual(self.judge(sha256, "--unfinished")[0], 3)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("result", "due", "plays", "different_games")],
                         ["unfinished", ["main-00"], 6, 3])
        for number, other, allowed in ((1, 9, 90_000), (9, 10, 110_000), (10, 9, 110_000)):
            fixed = dict(purpose="crash_check_rehearsal", round=number)
            free = synth.dump(row | dict(round=other))
            full = synth.dump(row | dict(round=number, games=allowed - 4))
            less = synth.dump(row | dict(round=number, games=allowed - 2_504))
            # Nobody can tell what a cut row stands for, so it counts as the largest run, in every limit.
            for rows in ([full], [less, less[:-1]], [b"", less]):
                plays.write_bytes(b"\n".join([*rows, free]))
                crash_check.check_limit(self.folder, fixed, 4)
                due = f"^{allowed - 4} of {allowed} games were started, this run has 5$"
                with self.assertRaisesRegex(c.Refusal, due):
                    crash_check.check_limit(self.folder, fixed, 5)

    def test_what_the_judge_finds(self):
        sha256 = self.prepare()
        # Two games end in another way if there are two workers.
        does = "play_all(dict.fromkeys((0, 2), 'terminal_halted') if permit['workers'] == 2 else {}); finish()"
        self.assertEqual(self.run_round(sha256, does=does)[0], 1)
        self.assertEqual(sorted((row["index"], row["reasons"][0]["code"]) for row in self.errors("compare-all")),
                         [(0, "digests_differ"), (2, "digests_differ")])
        clean = self.base / "clean"
        shutil.copytree(self.folder, clean)

        def change(name=None, data=None, sha256=sha256):
            shutil.rmtree(self.folder)
            shutil.copytree(clean, self.folder)
            if name:
                (self.folder / name).write_bytes(data)
            return self.judge(sha256)

        def errors():
            receipt = self.read("round-1/RECEIPT-1.json")
            return receipt["errors"], receipt["failed"]

        # `run` has written both down, and nobody counts them twice.
        self.assertEqual((change()[0], errors()), (1, ({"digests_differ": 2}, ["compare"])))
        # The judge looks at the digests too, even if no row names a difference.
        own = clean / "round-1/compare-all"
        (own / "errors.jsonl").rename(own / "clean")
        end = json.loads((own / "end.json").read_bytes())
        (own / "end.json").write_bytes(synth.dump(end | dict(files=crash_check.digests_of(own))))
        self.assertEqual((change()[0], errors()), (1, ({"digests_differ": 2}, ["compare"])))

        for name, due in (
            ("round-1/ROUND-1.json", "digest: ROUND-1.json"),
            ("round-1/main-00.permit.json", "digest: main-00.permit.json"),
            ("round-1/compare.deal.json", "digest: compare.deal.json"),
            ("round-1/main-00.decks/decks.jsonl", "digest: decks.jsonl"),
            ("round-1/main-00/run.log", "digest: files of main-00"),
            ("round-1/main-00/digests.jsonl", "digest: files of main-00"),
            ("round-1/main-00/run/timing.json", "digest: files of main-00"),
            ("PLAYS.jsonl", "count: compare-one has 1 folders, but 0 rows in PLAYS.jsonl"),
        ):
            with self.subTest(name):
                self.assertEqual(change(name, b""), (2, f"refused: {due}\n"))
        round_ = json.loads((clean / "round-1/ROUND-1.json").read_bytes())
        for changes, due in (
            (dict(runs=round_["runs"][:2]), "these are not the runs of the round"),
            (dict(source_commit="d" * 40), "compare-one has another source_commit in its permit"),
        ):
            raw = synth.dump(round_ | changes)
            with self.subTest(due):
                self.assertEqual(change("round-1/ROUND-1.json", raw, synth.sha(raw)),
                                 (2, f"refused: mismatch: {due}\n"))

    def test_what_a_start_needs(self):
        sha256 = self.prepare()
        self.assertEqual(self.run_round("b" * 64), (2, "refused: digest: ROUND-1.json\n"))
        with patch.object(platform, "node", return_value="another"):
            self.assertEqual(self.run_round(sha256), (2, "refused: mismatch: the round names another machine\n"))
        with patch.object(platform, "machine", return_value="aarch64"):
            self.assertEqual(self.run_round(sha256), (2, "refused: mismatch: only Linux on x86-64 runs it\n"))
        with patch.object(os, "WCOREDUMP", return_value=True):
            self.assertEqual(self.run_round(sha256), (2, "refused: dump: a crash leaves a memory dump here\n"))
        self.assertEqual(self.call("run", self.folder, 1, sha256, sys.executable, does=ALL_GAMES),
                         (2, "refused: digest: program\n"))
        for number, receipt in ((9, dict(due=["main-00"])), (10, {})):
            self.judged(number, **receipt)
            self.assertEqual(self.run_round(sha256), (2, OWNER.format(number)))
            shutil.rmtree(self.folder / f"round-{number}")
        # Another round was made, but nobody has judged it.
        (self.folder / "round-9").mkdir()
        self.assertEqual(self.run_round(sha256), (2, "refused: open: round-9 is not judged yet\n"))
        (self.folder / "round-9").rmdir()
        # The name of the purpose is enough here. Nothing is started.
        place = self.folder / "round-1"
        original = (place / "ROUND-1.json").read_bytes()
        round_ = json.loads(original)
        raw = synth.dump(round_ | dict(purpose="crash_check", rehearsal=None))
        (place / "ROUND-1.json").write_bytes(raw)
        for name in ("CI", "GITHUB_ACTIONS"):
            with patch.dict(os.environ, {name: "false"}), patch.object(crash_check, "REAL", round_["rehearsal"]):
                self.assertEqual(self.run_round(synth.sha(raw)),
                                 (2, "refused: mismatch: never on a hosted machine\n"))
        # A round that is not whole, one with another deal than its permits, and one with other rules.
        first, second, main = round_["runs"]
        other = dict(deal_sha256="b" * 64)
        for changes, due in (
            (dict(runs=[second, main]), "these are not the runs of the round"),
            (dict(runs=[first | other, second | other, main]), "compare-one has another deal_sha256 in its permit"),
            (dict(rules_sha256="b" * 64), "compare-one has another rules_sha256 in its permit"),
        ):
            raw = synth.dump(round_ | changes)
            (place / "ROUND-1.json").write_bytes(raw)
            code, said = self.run_round(synth.sha(raw))
            self.assertEqual((code, said.split("\n")[-2]), (2, f"refused: mismatch: {due}"))
        (place / "ROUND-1.json").write_bytes(original)
        permit = self.read("round-1/compare-one.permit.json")
        (place / "compare-one.permit.json").write_bytes(synth.dump(permit | dict(workers=2)))
        code, said = self.run_round(sha256)
        self.assertEqual((code, said.split("\n")[1]), (2, "refused: digest: compare-one.permit.json"))
        self.assertFalse((self.folder / "PLAYS.jsonl").exists())
        self.assertEqual(self.held(), ["LOCK", "round-1"])
        self.assertFalse((place / "compare-one").exists())


if __name__ == "__main__":
    unittest.main()
