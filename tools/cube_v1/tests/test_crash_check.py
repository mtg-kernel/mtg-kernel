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
from unittest.mock import patch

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
ALL_GAMES = "play_all(); finish()"
on_linux = unittest.skipUnless((sys.platform, platform.machine()) == ("linux", "x86_64"), "needs Linux on x86-64")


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

    def check(self, permit, sha256, lines):
        said = []
        crash_check.check_worker(Path(permit), sha256, lines, lambda *message: said.append(message))
        self.assertEqual((said[0], said[-1]), (("ready",), ("done",)))
        return said[1:-1]

    def compare(self, spec, lines=None):
        """Gives one game to both. Returns the reader's codes and the checker's error row."""
        reasons = [(reason["code"], reason["detail"].removeprefix("game 0: "))
                   for reason in reader.verdict("confirmation", [spec])["reasons"]]
        begin, end = self.check(*spec, lines or lines_of(Path(spec[0]).parent / "run"))
        self.assertEqual((begin, end[:2]), (("begin", 0), ("end", 0)))
        error = end[3]
        if not reasons:
            self.assertIsNone(error)
            return [], None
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
            due += [("begin", index), ("end", index, synth.sha(b"\n".join(rows)), None)]
        self.assertEqual(said, due)

    def test_every_class(self):
        void = {"refusal_other", "refused_configuration", "refused_session", "step_error",
                "terminal_before_menu", "panic", "broken_check"}
        for kind in ("natural", *synth.STAGES):
            with self.subTest(kind):
                run = synth.Run(self.root, kind, kinds=(kind,))
                codes, error = self.compare(run.write())
                self.assertEqual("void_class" in codes, kind in void)
                if kind in void:
                    self.assertEqual(error["stop"], run.stops[0])
                else:
                    self.assertIsNone(error)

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
                kind = run.games[0]["class"]
                self.assertTrue(error["stop"] is None or crash_check.reader.STAGES.get(kind, "") != ""
                                and kind not in crash_check.STOPS)
                found += 1
        self.assertGreater(found, 70)

    def test_checks_around_the_one_of_a_game(self):
        def wrong_index(run):
            run.stops[0]["index"] = 1

        def unknown_class(run):
            run.games[0]["class"] = run.stops[0]["class"] = "stopped"

        for kind, change, due in (
            ("terminal_halted", wrong_index, ("row_order", "stop index 0")),
            ("natural", lambda run: run.stops.extend(synth.Run(self.root, "other", kinds=("panic",)).stops),
             ("row_order", "extra row")),
            ("terminal_halted", lambda run: run.stops.clear(), ("row_order", "missing stop 0")),
            ("terminal_halted", unknown_class, ("class", "unknown class")),
            ("panic", lambda run: run.stops[0].pop("class"),
             ("format", "expected keys index seed class stage error refusal_kind decision menu shown input_digest "
              "refs cards cards_complete last_applied last_sourced choices counters ending streams")),
            ("natural", lambda run: run.ledger.append(run.ledger[-1]), ("row_order", "extra ledger row")),
            ("natural", lambda run: run.ledger.pop(), ("row_order", "missing ledger 0")),
        ):
            with self.subTest(due):
                run = synth.Run(self.root, kinds=(kind,))
                change(run)
                spec = run.write()
                rows = [(b"ledger", run.ledger), (b"stop", run.stops), (b"game", run.games)]
                lines = [b"begin 0\n", *(word + b" " + synth.dump(row) + b"\n" for word, held in rows for row in held)]
                codes, error = self.compare(spec, lines)
                self.assertEqual(codes, [due[0]])
                self.assertEqual(error, dict(index=0, reasons=[dict(code=due[0], detail=due[1])],
                                             stop=None, nameless=None))

    def test_a_check_that_breaks_off(self):
        """Its text could name a card, so only its kind and its line are kept."""
        run = synth.Run(self.root, kinds=("refusal_other",))
        run.games[0]["streams"] = run.stops[0]["streams"] = None
        codes, error = self.compare(run.write())
        self.assertEqual(codes, ["format"])
        self.assertIsNotNone(error["stop"])
        with patch.object(reader, "check_game", side_effect=KeyError("the name of a card")):
            _, end = self.check(*synth.Run(self.root, "raises").write(),
                                lines_of(self.root / "raises/run"))
        [reason] = end[3]["reasons"]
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
        for cut in (whole[:second] + [b"begi"], whole[:-1] + [whole[-1][:-1]]):
            self.assertEqual([message[0] for message in self.check(*spec, cut)].count("end"), 1)
        foreign = [b"begin 2\n", *whole[second + 1:]]
        error = self.check(*spec, foreign)[-1][3]
        self.assertEqual(error["reasons"], [dict(code="foreign", detail="not a game of this deal")])
        for wrong in ([b"done\n"], [b"begin x\n"], whole[1:], whole[:second] + whole[second + 1:]):
            said = []
            crash_check.check_worker(Path(spec[0]), spec[1], wrong, lambda *message: said.append(message))
            self.assertEqual(said[-1], ("unreadable",))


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


class PrepareTests(Rounds):
    def test_the_files_of_a_round(self):
        sha256 = self.prepare(mains=2)
        place = self.folder / "round-1"
        round_ = self.read("round-1/ROUND-1.json")
        self.assertEqual(sha256, synth.sha((place / "ROUND-1.json").read_bytes()))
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
        self.assertEqual([path.name for path in self.folder.iterdir()], ["round-1"])

    def real(self, **changes):
        approvals = [dict(name=name, sha256=synth.DUMMY) for name in
                     ("crash-check-review", "crash-check-rules", "owner-answer")]
        return dict(purpose="crash_check", approvals=approvals, approval_sha256="b" * 64, rehearsal=None) | changes

    def test_plans_that_are_refused(self):
        sizes = self.plan()["rehearsal"]
        again = [dict(round=1, deal="main-00")]
        for changes, says in (
            (dict(purpose="survey"), "mismatch: purpose"),
            (dict(round=0), "format: integer out of range"),
            (dict(round=11), "format: integer out of range"),
            (dict(workers=1), "format: integer out of range"),
            (dict(mains=0), "count: a round has 1 to 16 deals besides its comparison"),
            (dict(mains=17), "count: a round has 1 to 16 deals besides its comparison"),
            (dict(mains=16, again=again), "count: a round has 1 to 16 deals besides its comparison"),
            (dict(round=9, mains=37), "count: rounds 9 and 10 have 38 new deals"),
            (dict(round=9, mains=38, again=again), "count: rounds 9 and 10 have 38 new deals"),
            (dict(executable_sha256=None), "format: expected text"),
            (dict(source_commit="e" * 39), "format: bad hex digits"),
            (dict(approval_sha256="b" * 64), "format: invalid value"),
            (dict(inputs=self.plan()["inputs"] | dict(gaps=dict(path="gaps.json", sha256="b" * 64))), "digest: gaps"),
            (dict(approvals=[dict(name="hand-option", sha256=synth.DUMMY)]), "format: approvals"),
            (dict(rehearsal=sizes | dict(final_count=(1 << 17) + 1)), "count: numbers of another round"),
            # These two touch the real range, so nothing is dealt.
            (dict(rehearsal=sizes | dict(first=c.CRASH_CHECK.start - 2)), "lock: crash-check range"),
            (dict(rehearsal=sizes | dict(first=c.CRASH_CHECK.stop - 1)), "lock: crash-check range"),
            (self.real(rehearsal=sizes), "format: a crash check has fixed sizes"),
            (self.real(approvals=[]), "format: approvals"),
            (self.real(approvals=self.real()["approvals"][1:]), "format: approvals"),
            (self.real(approval_sha256=None), "format: expected text"),
            # Everything else is right, so the list alone stops it, before the first deck.
            (self.real(), "lock: not the public list"),
        ):
            with self.subTest(says=says, changes=changes):
                self.assertEqual(self.try_plan(**changes), (2, f"refused: {says}\n"))
                self.assertEqual([*self.folder.iterdir()], [])

    def test_the_numbers_of_the_real_rounds(self):
        """Only the numbers. No deck is made."""
        base = 0x4352415348000000
        self.assertEqual((c.CRASH_CHECK.start, len(c.CRASH_CHECK)), (base, 1 << 24))
        self.assertEqual(crash_check.REAL, dict(first=base, screen_count=500, final_count=2_500,
                                                max_physical_decisions=100_000, max_policy_steps=200_000))
        seen = []
        for number in range(1, 11):
            mains = 38 if number > 8 else 16
            deals = crash_check.deals_of(self.folder, dict(round=number, mains=mains, again=[]), crash_check.REAL)
            start = base + (number - 1) * 262_144
            self.assertEqual(deals, [("compare", "screen", start), *(
                (f"main-{main:02}", "final", start + 131_072 + main * 2_500) for main in range(mains))])
            for _, phase, first in deals:
                seen.append((first, first + (500 if phase == "screen" else 2_500)))
        self.assertTrue(all(last <= first for (_, last), (first, _) in zip(seen, seen[1:])))
        self.assertLess(seen[-1][1], c.CRASH_CHECK.stop)

    def judged(self, number, sha256, **receipt):
        path = self.folder / f"round-{number}/RECEIPT-{number}.json"
        path.write_bytes(synth.dump(dict(round_sha256=sha256, result="failed", failed=[]) | receipt))

    def test_deals_of_a_failed_round(self):
        first = self.prepare()
        self.assertEqual(self.try_plan(round=2, again=[dict(round=1, deal="compare")])[0], 2)
        self.judged(1, first, failed=["compare", "main-00"])
        again = [dict(round=1, deal="compare"), dict(round=1, deal="main-00")]
        for changes, says in (
            (dict(again=[dict(round=1, deal="main-01")]), "mismatch: main-01 did not fail in round 1"),
            (dict(again=again[:1] * 2), "mismatch: a deal was named twice"),
            (dict(again=again, rehearsal=self.plan()["rehearsal"] | dict(final_count=5)),
             "count: main-00 had another size"),
        ):
            self.assertEqual(self.try_plan(round=2, **changes), (2, f"refused: {says}\n"))
        second = self.prepare(round=2, again=again)
        old, new = (self.read(f"round-{number}/ROUND-{number}.json")["runs"] for number in (1, 2))
        self.assertEqual([run["name"] for run in new],
                         ["compare-one", "compare-all", "main-00", "r1-compare-one", "r1-compare-all", "r1-main-00"])
        for before, after in zip(old, new[3:], strict=True):
            for key in ("first", "count", "phase", "workers"):
                self.assertEqual(before[key], after[key])
        self.assertEqual(new[0]["first"], old[0]["first"] + (1 << 18))
        # It fails once more, and keeps its name in a round that has a lower number.
        self.judged(2, second, failed=["r1-main-00"])
        self.prepare(round=3, mains=0, again=[dict(round=2, deal="r1-main-00")])
        self.assertEqual(self.read("round-3/ROUND-3.json")["runs"][2]["name"], "r1-main-00")

    def test_round_10_needs_a_failed_round_9(self):
        tiny = self.plan()["rehearsal"] | dict(screen_count=1, final_count=1)
        self.assertEqual(self.try_plan(round=10, mains=38, rehearsal=tiny)[0], 2)
        sha256 = self.prepare(round=9, mains=38, rehearsal=tiny)
        for result, code in (("passed", 2), ("unfinished", 2), ("failed", 0)):
            self.judged(9, sha256, result=result)
            self.assertEqual(self.try_plan(round=10, mains=38, rehearsal=tiny)[0], code, result)
        # A round before the final build may take in what failed in round 9.
        self.judged(9, sha256, failed=["main-37"])
        self.prepare(round=2, again=[dict(round=9, deal="main-37")], rehearsal=tiny)


class LogTests(unittest.TestCase):
    def test_only_known_lines(self):
        entry = survey_launch.ENTRY
        panic = "\nthread 'cube-survey-3' (77) panicked at mtg-kernel/src/a.rs:80:13:\na card's name\n"
        for text, kept, codes in (
            (f"\nrunning 1 test\ntest {entry} ... ok\n", f"running 1 test\ntest {entry} ... ok\n", []),
            (f"test {entry} ... a card's name\nok\n", "ok\n", []),
            (f"test {entry} has been running for over 60 seconds\n", None, []),
            (f"\nfailures:\n\nfailures:\n    {entry}\n", f"failures:\nfailures:\n    {entry}\n", []),
            ("test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4113 filtered out; finished in 9.10s\n",
             None, []),
            ("a card's name\n\n\nengine_halted: a card's name\nok a card's name\n\xe9\xff\n", "", []),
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
            ("cube-crash-check: worker 0: a panic outside a game\n", None, []),
            (f"test {entry} ... cube-crash-check: no disk", "cube-crash-check: no disk\n", []),
        ):
            with self.subTest(text), tempfile.TemporaryDirectory() as tmp:
                log = io.BytesIO()
                watch = crash_check.Watch(Path(tmp), log)
                for line in text.encode("latin-1").split(b"\n"):
                    watch.hear_program(line)
                self.assertEqual(log.getvalue().decode(), text if kept is None else kept)
                self.assertEqual(crash_check.codes_of(Path(tmp)), codes)
                for path in Path(tmp).iterdir():
                    self.assertNotIn(b"card", path.read_bytes())

    def test_a_row_that_a_full_disk_cut(self):
        with tempfile.TemporaryDirectory() as tmp:
            own = Path(tmp)
            self.assertEqual(crash_check.codes_of(own), [])
            crash_check.add_error(own, "first", "")
            with (own / "errors.jsonl").open("ab") as file:
                file.write(b'\n{"index":')
            crash_check.add_error(own, "last", "")
            self.assertEqual(crash_check.codes_of(own), ["first", "cut", "last"])

    def test_every_message_starts_the_time_again(self):
        with tempfile.TemporaryDirectory() as tmp:
            watch = crash_check.Watch(Path(tmp), None)
            for message in (b'["begin",0]', b'["end",0,"",null]'):
                watch.last = None
                watch.hear_checker(0, message)
                self.assertIsNotNone(watch.last)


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
        self.assertEqual(said, "".join(f"round 1, {name}: running\nround 1, {name}: finished\n" for name in names))
        for name in names:
            self.assertEqual(self.names(name), [
                "digests.jsonl", "end.json", "errors.jsonl", "run.exit.json", "run.log", "run/finished.json",
                "run/start_checks.json", "run/started.json", "run/timing.json"])
            self.assertEqual(self.errors(name), [])
            end = self.read(f"round-1/{name}/end.json")
            self.assertEqual((end["end"], end["running"]), ("finished", []))
        one, both, main = (crash_check.rows_of(self.folder / f"round-1/{name}/digests.jsonl") for name in names[:3])
        self.assertEqual(one, both)
        self.assertEqual([(row["index"], row["games"]) for row in one], [(0, 1), (1, 1), (2, 1)])
        self.assertEqual([(row["index"], row["games"]) for row in main], [(0, 3), (3, 1)])
        plays = crash_check.rows_of(self.folder / "PLAYS.jsonl")
        self.assertEqual([(row["run"], row["games"], row["round"]) for row in plays],
                         [(name, games, 1) for name, games in zip(names, (3, 3, 4, 4))])

        # Nothing is left to play.
        self.assertEqual(self.run_round(sha256), (0, ""))
        code, said = self.judge(sha256)
        self.assertEqual(code, 0, said)
        raw = (self.folder / "round-1/RECEIPT-1.json").read_bytes()
        self.assertEqual(said, f"round 1: passed, {synth.sha(raw)}\n")
        receipt = json.loads(raw)
        self.assertEqual(raw, synth.dump(receipt))
        keys = ("result", "plays", "different_games", "errors", "failed", "due", "again")
        self.assertEqual([receipt[key] for key in keys], ["passed", 14, 11, {}, [], [], []])
        self.assertEqual(sorted(receipt["ends"]), sorted(names))
        for again in (self.judge(sha256), self.run_round(sha256)):
            self.assertEqual(again, (2, "refused: file_set: the round is judged already\n"))

    def test_normal_stops_leave_no_trace(self):
        """Two runs differ only in their games. Then only the digests and the times differ."""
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
            plays = tree["PLAYS.jsonl"] = [json.loads(row) for row in tree["PLAYS.jsonl"].split(b"\n")]
            for row in plays:
                del row["utc"]
            trees.append((said, judged.split(",")[0], tree, digests))
        (*first, digests), (*second, others) = trees
        self.assertEqual(first, second)
        self.assertEqual(digests.keys(), others.keys())
        self.assertTrue(all(digests[name] != others[name] for name in digests))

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
            ("play_all(); play(4); finish()", "finished", ["foreign"]),
            ("begin_run(); play(0); play(2); finish()", "finished", ["missing"]),
            ("begin_run(); [play(index) for index in (0, 1, 2)]; begin(3); finish()", "finished", ["missing"]),
            ("play_all(); finish(workers=5)", "finished", ["damaged"]),
            ("play_all(); change('started.json', policy={}); finish()", "finished", ["damaged"]),
            ("play_all(); change('start_checks.json', games=5); finish()", "finished", ["damaged"]),
            ("play_all(); write('games.jsonl', 1); finish()", "finished", ["damaged"]),
            ("begin_run(); [play(index, edit=lambda game: game.ledger[0].update(uniform_word=index * 0 + 1)) "
             "for index in range(count)]; finish()", "finished", ["stream"] * 4),
            # It ends without saying so.
            ("play_all(); hand_over(0, b'done 4'); finish()", "broken_off", ["unreadable"]),
            ("begin_run('decks: a card'); say('cube-crash-check: another deck'); sys.exit(1)",
             "broken_off", ["difference"]),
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
                self.assertEqual((own / "digests.jsonl").exists(), end == "finished")
                if "begin(1)" in does:
                    self.assertEqual(found["running"], [1])
                for name in ("run.log", "end.json", "run.exit.json"):
                    self.assertNotIn(b"card", (own / name).read_bytes())

    def test_a_start_without_an_error_that_does_not_finish(self):
        self.sha256 = self.prepare()
        for does, code, running in (
            ("begin_run(); play(0, 'terminal_limit'); begin(1); end_by('SIGKILL')", 137, [1]),
            ("begin_run(); begin(0); begin(1); say('cube-crash-check: no space left'); sys.exit(1)", 1, [0, 1]),
            ("play_all()", 0, []),
            ("play_all(); finish(); sys.exit(3)", 3, []),
        ):
            with self.subTest(does):
                own = self.start(does)
                self.assertEqual((crash_check.codes_of(own), crash_check.outcome(own)), ([], "broken_off"))
                end = json.loads((own / "end.json").read_bytes())
                self.assertEqual((end["end"], end["running"]), ("broken_off", running))
                self.assertEqual(json.loads((own / "run.exit.json").read_bytes())["exit_code"], code)
                self.assertFalse((own / "digests.jsonl").exists())

    def test_the_two_time_limits(self):
        self.sha256 = self.prepare()
        later = f"open({str(self.base / 'later')!r}, 'x').close()"
        for name, does, running in (
            ("standstill", f"begin_run(); play(0); begin(1); begin(2); {later}; wait()", [1, 2]),
            ("too_long", f"begin_run(); play(0); begin(3); {later}; wait()", [3]),
        ):
            with self.subTest(name):
                (self.base / "later").unlink(missing_ok=True)
                # The second program would stand still long before its time is over.
                still = crash_check.STANDSTILL if name == "standstill" else crash_check.LONGEST * 2
                with patch.object(crash_check, "STANDSTILL", still), patch.object(crash_check, "TICK", 0.1):
                    own = self.start(does, clock=FastClock(self.base))
                self.assertEqual(crash_check.codes_of(own), [name])
                end = json.loads((own / "end.json").read_bytes())
                self.assertEqual((end["end"], end["running"]), (name, running))

    def test_a_stop_and_the_second_start(self):
        sha256 = self.prepare()
        code, said = self.run_round(sha256, does="begin_run(); play(0, 'terminal_halted'); begin(1); "
                                                 "stop_file.touch(); wait()")
        self.assertEqual((code, said), (3, "round 1, compare-one: running\nround 1, compare-one: stopped by STOP\n"))
        own = self.folder / "round-1/compare-one"
        end = self.read("round-1/compare-one/end.json")
        self.assertEqual((end["end"], end["running"], self.errors("compare-one")), ("stop", [], []))
        self.assertFalse((own / "digests.jsonl").exists())
        self.assertEqual(self.run_round(sha256), (3, "round 1, compare-one: waits for the end of the STOP\n"))
        (self.folder / "STOP").unlink()
        before = self.names("compare-one")
        self.assertEqual(self.run_round(sha256)[0], 0)
        self.assertEqual(self.names("compare-one.1"), before)
        clean = self.base / "clean"
        shutil.copytree(self.folder, clean)
        self.assertEqual(self.judge(sha256)[0], 0)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual((receipt["plays"], receipt["different_games"]), (3 * 3 + 4, 7))
        self.assertEqual(receipt["again"], [dict(run="compare-one.1", cause="STOP")])
        # An error in the first start counts too.
        shutil.rmtree(self.folder)
        clean.rename(self.folder)
        old = self.folder / "round-1/compare-one.1"
        crash_check.add_error(old, "panicked", "")
        (old / "end.json").write_bytes(synth.dump(end | dict(files=crash_check.digests_of(old))))
        self.assertEqual(self.judge(sha256)[0], 1)
        self.assertEqual(self.read("round-1/RECEIPT-1.json")["errors"], dict(panicked=1))

    def test_an_error_before_a_stop(self):
        sha256 = self.prepare()
        code, said = self.run_round(sha256, does="begin_run(); play(0, 'step_error'); stop_file.touch(); wait()")
        self.assertEqual(code, 3)
        self.assertEqual(said, "round 1, compare-one: running\nround 1, compare-one: error\n"
                               "round 1, compare-all: waits for the end of the STOP\n")
        (self.folder / "STOP").unlink()
        # The round goes on, but not with this run.
        code, said = self.run_round(sha256)
        self.assertEqual(code, 1)
        self.assertNotIn("compare-one", said)
        self.assertEqual(self.judge(sha256)[0], 1)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("result", "errors", "failed", "again")],
                         ["failed", {"void_class": 1}, ["compare"], []])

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
            for meanwhile in (self.run_round(sha256), self.judge(sha256, "--unfinished")):
                self.assertEqual(meanwhile, (2, "refused: lock: another run is going on\n"))
            process.kill()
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
        self.assertEqual(self.run_round(sha256), (3, "round 1, compare-one: waits for its cause\n"))
        self.assertEqual(self.read("round-1/compare-one/end.json")["end"], "broken_off")
        for option in (("--cause", "main-00", "a test"), ("--unclear", "other")):
            code, said = self.run_round(sha256, *option)
            self.assertEqual((code, said), (2, f"refused: mismatch: {option[1]} did not break off\n"))
        self.assertEqual(self.run_round(sha256, "--cause", "compare-one", "a test killed it")[0], 0)
        self.assertEqual(self.judge(sha256)[0], 0)
        self.assertEqual(self.read("round-1/RECEIPT-1.json")["again"],
                         [dict(run="compare-one.1", cause="a test killed it")])

    def test_a_full_disk(self):
        """The script itself breaks off. An error that it cannot write down is at least said."""
        sha256 = self.prepare()
        full = OSError(errno.ENOSPC, "No space left on device")
        written, synced = crash_check.append, os.fsync

        def append(path, row):
            if path.name == "errors.jsonl":
                raise full
            written(path, row)

        for does in ("play_all({1: 'panic'}); finish()", "begin_run('decks'); sys.exit(1)"):
            with patch.object(crash_check, "append", append):
                code, said = self.run_round(sha256, does=does)
            self.assertEqual((code, said), (3, "round 1, compare-one: running\nround 1, compare-one: broken off, "
                                               f"an error was found but not written down: {full}\n"))
            shutil.rmtree(self.folder / "round-1/compare-one")

        def full_at(place, command, *options):
            """The disk is full as soon as the script writes this file."""
            def fsync(file):
                if Path(os.readlink(f"/proc/self/fd/{file}")).match(place):
                    raise full
                synced(file)

            with patch.object(os, "fsync", fsync):
                return command(sha256, *options)

        # The next call never finds half a file, whichever it is.
        code, said = full_at("compare-one/*end.json", self.run_round)
        self.assertEqual((code, said.split("\n")[1:]), (3, [f"round 1, compare-one: broken off, {full}", ""]))
        refused = (2, f"refused: {full}\n")
        self.assertEqual(full_at("compare-one/*end.json", self.run_round), refused)
        self.assertEqual(self.run_round(sha256), (3, "round 1, compare-one: waits for its cause\n"))
        # Its digests are there, but it did not finish.
        self.assertTrue((self.folder / "round-1/compare-one/digests.jsonl").exists())
        clean = self.base / "clean"
        shutil.copytree(self.folder, clean)
        self.assertEqual(self.judge(sha256, "--unfinished")[0], 3)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual([receipt[key] for key in ("errors", "due", "different_games")],
                         [{}, ["compare-one", "compare-all", "main-00"], 0])
        shutil.rmtree(self.folder)
        clean.rename(self.folder)
        cause = ("--cause", "compare-one", "a full disk")
        self.assertEqual(full_at("compare-one/*cause.json", self.run_round, *cause), refused)
        code, said = full_at("compare-all/*digests.jsonl", self.run_round, *cause)
        self.assertEqual((code, said.split("\n")[-2]), (3, f"round 1, compare-all: broken off, {full}"))
        self.assertEqual(self.run_round(sha256, "--cause", "compare-all", "a full disk")[0], 0)
        self.assertEqual(full_at("round-1/*RECEIPT-1.json", self.judge), refused)
        self.assertEqual(self.judge(sha256)[0], 0)
        self.assertEqual(self.read("round-1/RECEIPT-1.json")["again"],
                         [dict(run=f"compare-{name}.1", cause="a full disk") for name in ("one", "all")])

    def test_a_cause_that_stays_unclear(self):
        sha256 = self.prepare()
        code, said = self.run_round(sha256, does="begin_run(); sys.exit(1)")
        self.assertEqual((code, said.split("\n")[1:3]),
                         (3, ["round 1, compare-one: broken off", "round 1, compare-one: waits for its cause"]))
        self.assertEqual(self.judge(sha256), (2, "refused: count: still due: compare-one, compare-all, main-00\n"))
        code, said = self.run_round(sha256, "--unclear", "compare-one")
        self.assertEqual(code, 1)
        self.assertNotIn("compare-one", said)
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
        for number, allowed in ((9, 110_000), (10, 110_000)):
            plays.write_bytes(synth.lines([row, row | dict(round=number, games=allowed - 4)]))
            fixed = dict(purpose="crash_check_rehearsal", round=number)
            crash_check.check_limit(self.folder, fixed, 4)
            with self.assertRaises(c.Refusal):
                crash_check.check_limit(self.folder, fixed, 5)

    def test_what_the_judge_finds(self):
        sha256 = self.prepare()
        # Two games end in another way if there are two workers.
        does = "play_all(dict.fromkeys((0, 2), 'terminal_halted') if permit['workers'] == 2 else {}); finish()"
        self.assertEqual(self.run_round(sha256, does=does)[0], 0)
        clean = self.base / "clean"
        shutil.copytree(self.folder, clean)
        self.assertEqual(self.judge(sha256)[0], 1)
        receipt = self.read("round-1/RECEIPT-1.json")
        self.assertEqual((receipt["errors"], receipt["failed"]), ({"digests_differ": 2}, ["compare"]))

        def change(name, data):
            shutil.rmtree(self.folder)
            shutil.copytree(clean, self.folder)
            (self.folder / name).write_bytes(data)
            return self.judge(sha256)

        for name, says in (
            ("round-1/ROUND-1.json", "digest: ROUND-1.json"),
            ("round-1/main-00.permit.json", "digest: main-00.permit.json"),
            ("round-1/compare.deal.json", "digest: compare.deal.json"),
            ("round-1/main-00.decks/decks.jsonl", "digest: decks.jsonl"),
            ("round-1/main-00/run.log", "digest: files of main-00"),
            ("round-1/main-00/digests.jsonl", "digest: files of main-00"),
            ("round-1/main-00/run/timing.json", "digest: files of main-00"),
            ("PLAYS.jsonl", "count: PLAYS.jsonl lacks a start of compare-one"),
        ):
            with self.subTest(name):
                self.assertEqual(change(name, b""), (2, f"refused: {says}\n"))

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
        # The name of the purpose is enough here. Nothing is started.
        place = self.folder / "round-1"
        round_ = self.read("round-1/ROUND-1.json") | dict(purpose="crash_check")
        original = (place / "ROUND-1.json").read_bytes()
        (place / "ROUND-1.json").write_bytes(synth.dump(round_))
        for name in ("CI", "GITHUB_ACTIONS"):
            with patch.dict(os.environ, {name: "false"}):
                self.assertEqual(self.run_round(synth.sha(synth.dump(round_))),
                                 (2, "refused: mismatch: never on a hosted machine\n"))
        # A deal and a permit that are not the ones of the round's file.
        round_ = json.loads(original)
        round_["runs"][0]["deal_sha256"] = "b" * 64
        (place / "ROUND-1.json").write_bytes(synth.dump(round_))
        code, said = self.run_round(synth.sha(synth.dump(round_)))
        self.assertEqual((code, said.split("\n")[1]), (2, "refused: mismatch: the permit has another deal"))
        (place / "ROUND-1.json").write_bytes(original)
        permit = self.read("round-1/compare-one.permit.json")
        (place / "compare-one.permit.json").write_bytes(synth.dump(permit | dict(workers=2)))
        code, said = self.run_round(sha256)
        self.assertEqual((code, said.split("\n")[1]), (2, "refused: digest: compare-one.permit.json"))
        self.assertFalse((self.folder / "PLAYS.jsonl").exists())
        self.assertEqual(sorted(path.name for path in self.folder.iterdir()), ["LOCK", "round-1"])
        self.assertFalse((place / "compare-one").exists())


if __name__ == "__main__":
    unittest.main()
