"""Play the crash checks of the Cube survey program, and judge them.

Usage:
  python -I -B tools/cube_v1/crash_check.py prepare FOLDER PLAN
  python -I -B tools/cube_v1/crash_check.py run FOLDER ROUND SHA256 BINARY [--cause RUN TEXT | --unclear RUN]
  python -I -B tools/cube_v1/crash_check.py judge FOLDER ROUND SHA256 [--unfinished]

A crash check plays games as a survey does, but it keeps nothing except the errors of the program.
Section 6.1 of `SURVEY_FORMATS.md` names its files, and `SURVEY_RUNBOOK.md` has the steps.

FOLDER holds all rounds. `prepare` makes the files of one round from the plan and prints the SHA256
of the round's file. `run` plays the runs that are still due, one after another. `judge` checks all
files again and writes the receipt. The last two need Linux on x86-64.

The program hands over the rows of its games through one pipe for each worker. A process of this
script at the other end lets the survey's reader check them, and throws them away.

Exit codes: 0 if no error was found, 1 if there is one, 2 if the command was refused, 3 if the round
has to wait: for the end of a STOP, or for the cause of a run that did not finish.
"""

import argparse
import contextlib
import ctypes
import os
import platform
import re
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import traceback
from collections import Counter
from itertools import groupby
from pathlib import Path

HERE = Path(__file__).resolve()
if __package__:
    from . import survey_common as c, survey_launch, survey_reader as reader, survey_rebuild
else:
    sys.path.insert(0, str(HERE.parent))
    import survey_common as c
    import survey_launch
    import survey_reader as reader
    import survey_rebuild

# The program takes the paths of its pipes from here.
PIPES = "MTG_CUBE_CRASH_CHECK"
# What the program writes, besides `finished.json`.
PAYLOAD = ["start_checks.json", "started.json", "timing.json"]
# The rules of the crash check fix how a game may stop without an error. Every other class is void.
CLASSES = {kind: "stop" if kind in ("refusal_encoding", "terminal_halted", "terminal_limit") else "void"
           for kind in reader.STAGES}
# An empty file in the folder of each start: no error so far. The first error takes it away, and it never comes back.
CLEAN = "clean"

# What a real crash check has to name: its approvals besides the hand profile, the signature of its rules, and the
# survey's own lists. These leave a pool of so many cards.
APPROVALS = {
    "crash-check-review": "d614b8717ffef385f8c7afee9a9b03f91fb89dd508431847f7a4cb15d321145c",
    "crash-check-rules": "56c9a6d5bd212bc8aeb72acbd3985f6d8f4eef2f8a9163cad388b918a7c5cfb6",
    "owner-answer": "847db86a44d5f703c2422be8aedcad1938da75feb006602d58b4b0849f5f794d",
}
SIGNATURE = "ee3c40733f6dd7b5733eb6f948776fd52c51f1faf11a0545d4e0974f6ade9e2c"
LISTS = {
    "cube_list": "e647de154da68a25caf5c97f022a9466311b2bf9d604143f35ceef9ac6aaf02d",
    "gaps": "e42a19ef89a0cb984655d7ba25426371a664f345d3e074390a97f477dc5debee",
    "removals": "e06f93641da21e6cacd3cf90be852932dd48a50b3cbe2bc83b2244517da152b3",
}
CARDS = 506

# The numbers of one round. The first half is for the comparison, the second for the main deals.
ROUND_NUMBERS = 1 << 18
MAIN_NUMBERS = ROUND_NUMBERS // 2
# Only the plan of a rehearsal has other values.
REAL = dict(first=c.CRASH_CHECK.start, screen_count=500, final_count=2500,
            max_physical_decisions=100_000, max_policy_steps=200_000)
# A final run has one digest for so many games.
GROUP = 500

# Signals that a program gets only through a fault of its own.
CRASHES = ("SIGABRT", "SIGBUS", "SIGFPE", "SIGILL", "SIGSEGV")

# In seconds.
STANDSTILL = 30 * 60
LONGEST = 3 * 60 * 60
TICK = 0.1


def sync():
    """Waits until the disk has everything, also what other programs wrote. Not on Windows, where no game is played."""
    if os.name == "posix":
        os.sync()


def save(path, data):
    """Writes a new file. It has its name only when the disk has all of it, and all that was written before."""
    part = path.with_name(f".{path.name}")
    part.write_bytes(data)
    sync()
    part.rename(path)
    sync()  # A power failure cannot take back what is printed after this.


def append(path, row):
    """Adds a row and waits until the disk has it. A row that a full disk cuts stays a line of its own."""
    with path.open("ab") as file:
        file.write((b"\n" if file.tell() else b"") + c.encode(row))
        file.flush()
        os.fsync(file.fileno())  # Unlike `sync`, this fails if the disk does not take the row.


def row_of(line):
    """A row, or None if nobody can read it."""
    try:
        return c.parse(line)
    except c.Refusal:
        return None


def rows_of(path):
    """The rows that `append` wrote, and None for a cut one."""
    if not os.path.lexists(path):
        return []
    with c.input_stream(path) as file:
        raw = file.read()
    return [row_of(line) for line in raw.split(b"\n")] if raw else []


def place_of(error):
    """The kind of an exception and its last line in these tools. Its own text could name a card."""
    frames = [(Path(frame.f_code.co_filename), line) for frame, line in traceback.walk_tb(error.__traceback__)]
    path, line = [item for item in frames if item[0].resolve().parent == HERE.parent][-1]
    return f"{type(error).__name__} at {path.name}:{line}"


# ---- Before a round ----

# What the plan of a round and its file have in common.
FIXED = "purpose round machine workers mains again source_commit executable_sha256 approvals rehearsal"


def sizes_of(obj):
    """The first number and the sizes for the deals of a round. Only a rehearsal has its own."""
    if obj["purpose"] == "crash_check":
        c.check(obj["rehearsal"] is None, "format", "a crash check has fixed sizes")
        return REAL
    c.keys(obj["rehearsal"], " ".join(REAL))
    return obj["rehearsal"]


def deal_of(name, number, sizes):
    """The phase, the first number and the size of a deal in the round with this number."""
    # A deal that is played again has its first round in its name, such as `r1-main-03`.
    old, main = re.fullmatch(r"(?:r([1-9])-)?(?:compare|main-(\d\d))", name).groups()
    first = sizes["first"] + (int(old or number) - 1) * ROUND_NUMBERS
    if main is None:
        return "screen", first, sizes["screen_count"]
    return "final", first + MAIN_NUMBERS + int(main) * sizes["final_count"], sizes["final_count"]


def runs_of(obj):
    """All runs of a round. They follow from the values that its plan and its file have in common."""
    mains, again, sizes = c.number(obj["mains"]), c.array(obj["again"]), sizes_of(obj)
    if obj["round"] < 9:
        c.check(1 <= mains + len(again) <= 16, "count", "a round has 1 to 16 deals besides its comparison")
    else:
        c.check(mains == 38 and not again, "count", "rounds 9 and 10 have 38 new deals")
    c.check(c.number(sizes["screen_count"], 1) <= MAIN_NUMBERS
            and mains * c.number(sizes["final_count"], 1) <= MAIN_NUMBERS, "count", "numbers of another round")
    deals = ["compare", *(f"main-{main:02}" for main in range(mains)), *again]
    c.check(len(set(deals)) == len(deals), "mismatch", "a deal was named twice")
    runs = []
    for deal in deals:
        phase, first, count = deal_of(deal, obj["round"], sizes)
        # Only a comparison is played twice.
        crews = [("", obj["workers"])] if phase == "final" else [("-one", 1), ("-all", obj["workers"])]
        runs += [dict(name=deal + crew, deal=deal, phase=phase, first=first, count=count, workers=workers)
                 for crew, workers in crews]
    return runs


def read_round(folder, number, sha256):
    """The folder and the file of a round. Refuses a file whose runs do not follow from its other values."""
    place = folder / f"round-{number}"
    obj = c.read(place / f"ROUND-{number}.json", sha256)
    c.keys(obj, f"{FIXED} rules_sha256 runs", "crash_round")
    c.check(obj["round"] == number, "mismatch", "another round")
    bare = [{key: run[key] for key in run if key not in ("deal_sha256", "permit_sha256")} for run in obj["runs"]]
    c.check(bare == runs_of(obj), "mismatch", "these are not the runs of the round")
    # Both runs of a comparison play the same deal, and no two deals are the same.
    pairs = {(run["deal"], run["deal_sha256"]) for run in obj["runs"]}
    c.check(all(len(set(side)) == len(pairs) for side in zip(*pairs)), "mismatch", "not one digest for each deal")
    return place, obj


def receipts(folder, purpose):
    """The receipts of all rounds of this purpose that are judged, by the round's number."""
    paths = [folder / f"round-{number}/RECEIPT-{number}.json" for number in range(1, 11)]
    found = [c.read(path) for path in paths if os.path.lexists(path)]
    return {receipt["round"]: receipt for receipt in found if receipt["purpose"] == purpose}


def check_others(folder, number, judged):
    """Refuses while another round is open, and everything more after the last round."""
    for other in range(1, 11):
        place = folder / f"round-{other}"
        if other != number and os.path.lexists(place):
            c.check(os.path.lexists(place / f"RECEIPT-{other}.json"), "open", f"{place.name} is not judged yet")
    for other, receipt in judged.items():
        # Repairs and round 10 can follow only on a round 9 that failed and was played to its end.
        over = other == 10 or (other == 9 and (receipt["result"] == "passed" or receipt["due"]))
        c.check(not over, "owner", f"after this end of round {other} only the owner can decide what is played")


def check_plan(plan):
    c.keys(plan, f"{FIXED} policy inputs approval_sha256", "crash_plan")
    c.check(plan["purpose"] in c.CRASH_CHECKS, "mismatch", "purpose")
    real = plan["purpose"] == "crash_check"
    c.text(plan["machine"])
    c.number(plan["round"], 1, 10)
    c.number(plan["workers"], 2, 64)
    c.hex_digits(plan["source_commit"], 40)
    c.hex_digits(plan["executable_sha256"])
    c.keys(plan["inputs"], " ".join(c.INPUTS))
    c.approvals(plan["approvals"], not real)
    if real:
        c.check({row["name"]: row["sha256"] for row in plan["approvals"]} == APPROVALS, "digest", "approvals")
        c.check(plan["approval_sha256"] == SIGNATURE, "digest", "approval_sha256")


def prepare(folder, plan_path):
    """Makes the files of a round. Returns the digest of the round's file."""
    plan = c.read(plan_path, existing=True)
    check_plan(plan)
    number, judged = plan["round"], receipts(folder, plan["purpose"])
    check_others(folder, number, judged)
    if number == 10:
        c.check(9 in judged and judged[9]["result"] == "failed", "mismatch", "round 9 did not fail")
        for key in ("source_commit", "executable_sha256"):
            c.check(plan[key] != judged[9][key], "mismatch", f"round 9 had the same {key}")
    failed = {f"r{other}-{name}": receipt for other, receipt in judged.items() for name in receipt["failed"]}
    for name in c.array(plan["again"]):
        c.check(name in failed, "mismatch", f"{name} did not fail in another round")
        _, old = read_round(folder, failed[name]["round"], failed[name]["round_sha256"])
        c.check(plan["rehearsal"] == old["rehearsal"], "mismatch", f"{name} had other sizes")
    out = folder / f"round-{number}"
    c.check(not os.path.lexists(out), "file_set", f"{out.name} exists")
    with tempfile.TemporaryDirectory(dir=folder, prefix=".") as parent:
        stage = Path(parent) / out.name
        stage.mkdir()
        sha256 = write_round(stage, plan, plan_path.parent)
        sync()
        stage.rename(out)
        sync()
    return sha256


def write_round(stage, plan, plan_folder):
    def write(name, data):
        (stage / name).write_bytes(data)
        return dict(path=name, sha256=c.digest(data))

    runs, sizes, real = runs_of(plan), sizes_of(plan), plan["purpose"] == "crash_check"
    (stage / "inputs").mkdir()
    inputs = dict.fromkeys(c.INPUTS)
    for name, ref in plan["inputs"].items():
        if ref is None and name == "reference_card_ids":
            continue
        c.keys(ref, "path sha256")
        with c.input_stream(plan_folder / ref["path"]) as file:
            data = file.read()
        c.check(c.digest(data) == ref["sha256"], "digest", name)
        c.check(not real or c.digest(data) == LISTS.get(name, ref["sha256"]), "digest", f"not the survey's {name}")
        inputs[name] = write(f"inputs/{name}.json", data)

    rules = dict(schema="cube_survey_rules/v1", status="signed" if real else "draft",
                 approval_sha256=plan["approval_sha256"], classes=CLASSES,
                 name_fields=[*reader.FIELDS], name_phases=["screen", "final"],
                 screen_workers=[1, plan["workers"]], repeats=0,
                 screen_count=sizes["screen_count"], final_count=sizes["final_count"])
    reader.validate_rules(rules)
    rules = write("rules.json", c.encode(rules))
    profile = [dict(name=name, sha256=sha256) for name, sha256 in reader.HAND_PROFILE.items()]
    approvals = sorted(plan["approvals"] + profile, key=lambda row: row["name"])
    c.approvals(approvals, False)

    for name, crew in groupby(runs, key=lambda run: run["deal"]):
        crew = [*crew]
        deal = dict(schema="cube_survey_deal/v1", purpose=plan["purpose"], first=crew[0]["first"],
                    count=crew[0]["count"], approvals=plan["approvals"], **inputs,
                    **{key: sizes[key] for key in c.LIMITS})
        deal = write(f"{name}.deal.json", c.encode(deal))
        decks = f"{name}.decks"
        survey_rebuild.rebuild(stage / deal["path"], deal["sha256"], stage / decks, [])
        report = c.read(stage / decks / "rebuild.json")
        cards = len(c.read(stage / decks / "pool.json", report["pool_sha256"])["rows"])
        c.check(not real or cards == CARDS, "count", f"the pool has {cards} cards, not {CARDS}")
        for run in crew:
            permit = dict(schema="cube_survey_permit/v1", phase=run["phase"], workers=run["workers"], deal=deal,
                          rules=rules, pool=dict(path=f"{decks}/pool.json", sha256=report["pool_sha256"]),
                          decks=dict(path=f"{decks}/decks.jsonl", sha256=report["decks_sha256"]),
                          approvals=approvals, out_dir=f"{run['name']}/run",
                          **{key: plan[key] for key in ("source_commit", "executable_sha256", "policy")})
            permit = write(f"{run['name']}.permit.json", c.encode(permit))
            run.update(deal_sha256=deal["sha256"], permit_sha256=permit["sha256"])
    round_ = dict(schema="cube_survey_crash_round/v1", rules_sha256=rules["sha256"], runs=runs,
                  **{key: plan[key] for key in FIXED.split()})
    return write(f"ROUND-{plan['round']}.json", c.encode(round_))["sha256"]


# ---- One worker's games, in a process of its own ----


def error_row(index, reasons, stop=None, nameless=None):
    return dict(index=index, reasons=[dict(code=code, detail=detail) for code, detail in reasons],
                stop=stop, nameless=nameless)


def nameless(stop):
    """The first reference of a stop row that has no name: its place and its card number."""
    for ref in stop["refs"]:
        if ref["name"] is None:
            return {key: ref[key] for key in ("in", "action", "role", "occurrence", "id")}
    for field in ("last_applied", "last_sourced"):
        source = stop[field].get("source")
        if source and source["name"] is None:
            return {"in": field, "id": source["id"]}
    return None


def check_game(index, rows, episode, deal, lookup):
    """The error row of one game, or None if the survey's reader takes its rows and finds nothing void.

    Without a game row the game was broken off. Then only a stop row that came can show an error.
    """
    try:
        if rows[b"game"]:
            games, stops, ledger = (((raw, c.parse(raw)) for raw in rows[word])
                                    for word in (b"game", b"stop", b"ledger"))
            (_, game), (_, stop) = reader.take_game(games, stops, index)
            reader.check_game(game, stop, episode, ledger, deal, lookup)
            c.check(next(stops, None) is None, "row_order", "extra row")
        reasons = [reason for raw in rows[b"stop"] for reason in reader.void_reasons(c.parse(raw), CLASSES)]
    except c.Refusal as error:
        reasons = [(error.code, str(error))]
    except Exception as error:
        reasons = [("check_failed", place_of(error))]
    if not reasons:
        return None
    # Without its stop row nobody can repair a void game. No other stop row is ever kept.
    void = first = None
    with contextlib.suppress(Exception):  # What is wrong with the row stands in the reasons.
        [stop] = map(c.parse, rows[b"stop"])
        if CLASSES[stop["class"]] == "void":
            void = stop
        if any(code == "cards_incomplete" for code, _ in reasons):
            first = nameless(stop)
    return error_row(index, reasons, void, first)


def check_worker(permit_path, sha256, lines, say):
    """Checks the games of one worker. `lines` is what the program hands over, and `say` gets each message."""
    permit = c.read(permit_path, sha256)
    paths = {key: c.reference(permit_path.parent, permit[key]) for key in ("deal", "decks")}
    data = c.inputs(paths["deal"], permit["deal"]["sha256"], rebuild=True)
    lookup = reader.card_names(data.ids)
    with c.input_stream(paths["decks"]) as file:
        episodes = [deck["episode"] for _, deck in reader.lines(file, permit["decks"]["sha256"])]
    say("ready")

    def check(episode=None):
        if error := check_game(index, rows, episode, data.deal, lookup):
            say("error", error)

    index, rows, cut = None, {}, False
    for line in lines:
        cut = not line.endswith(b"\n")
        if cut:
            break  # The program ended while it wrote this line.
        word, _, row = line[:-1].partition(b" ")
        if word == b"begin" and index is None and row.isdigit():
            index, rows = int(row), {b"ledger": [], b"stop": [], b"game": []}
            say("begin", index)
            if index >= len(episodes):
                say("error", error_row(index, [("foreign", "not a game of this deal")]))
                break
        elif word in rows and (word == b"game" or not rows[b"stop"]):  # Only the game row comes after a stop row.
            rows[word].append(row)
            if word == b"game":
                check(episodes[index])
                say("end", index, c.digest(b"\n".join(rows[b"game"] + rows[b"stop"])))
                index, rows = None, {}
        else:
            say("error", error_row(index, [("unreadable", "an unknown line, or one in the wrong place")]))
            break
    if rows:
        check()  # This game was broken off.
    # After a `break` nobody reads the pipe any more, and so the program ends too.
    say("done", cut)


# ---- One start of the program ----

PLACE = re.compile(r"panicked at ([^\s:]+:\d+:\d+)")
ABORT = re.compile(
    r"thread panicked while processing panic\. aborting\.|thread caused non-unwinding panic\. aborting\."
    r"|aborting due to panic at [^\s:]+:\d+:\d+|fatal runtime error: [ -~]+"
    r"|memory allocation of \d+ bytes failed|thread '[\w:<>-]*' (\(\d+\) )?has overflowed its stack"
)
# The program's last line if it failed, and the harness's lines. Without `test ENTRY ... ok`: that line looks different
# if the engine printed one of its own before the `ok`, so the log would show that a game stopped.
KNOWN = re.compile(
    rf"cube-crash-check: .*|running \d+ tests?|failures:|    {re.escape(survey_launch.ENTRY)}"
    r"|test result: \w+\. \d+ passed; \d+ failed; \d+ ignored; \d+ measured; \d+ filtered out; finished in [\d.]+s"
)


def make_start(own):
    """Makes the folder of a start. It has its name only with the mark in it."""
    part = own.with_name(f".{own.name}")
    shutil.rmtree(part, ignore_errors=True)  # From a call that broke off here.
    part.mkdir()
    (part / CLEAN).touch()
    sync()
    part.rename(own)
    sync()


def add_row(own, row):
    """Takes the mark away before it writes the row. So an error counts even if its row never reaches the disk."""
    (own / CLEAN).unlink(missing_ok=True)
    sync()
    append(own / "errors.jsonl", row)


def add_error(own, code, detail, index=None):
    add_row(own, error_row(index, [(code, detail)]))


class Watch:
    """What one start of the program shows, until the program and the processes at its pipes have ended."""

    def __init__(self, own, log, first):
        self.own, self.log = own, log
        self.first = first  # The digests of the comparison's first run, if this is the second one.
        self.digests, self.begun, self.running = {}, set(), {}
        self.done = {}  # For each process that is done: whether the last line from the program was cut off.
        self.log_error, self.stopped, self.late = None, False, False
        self.started = self.last = time.monotonic()

    def hear_program(self, line):
        """Keeps a line only if it begins as one of the known ones. The engine's own lines can name cards."""
        # The harness leaves its line open, so the next one can stand behind it.
        text = line.decode("utf-8", "replace").removeprefix(f"test {survey_launch.ENTRY} ... ")
        if "panicked at" in text:
            place = PLACE.search(text)
            text = f"panicked at {place[1] if place else 'an unknown place'}"
            add_error(self.own, "panicked", text)
        elif found := ABORT.match(text):
            text = found[0]
            add_error(self.own, "abort", text)
        elif text.startswith("cube-crash-check: the given files differ: "):
            add_error(self.own, "difference", "the program's last line names it")
        elif not KNOWN.fullmatch(text):
            return
        try:
            self.log.write(text.encode() + b"\n")
            self.log.flush()
        except OSError as error:
            self.log_error = error

    def hear_checker(self, worker, line):
        """Every message has to be a known one in its place, and none comes after `done`."""
        match None if worker in self.done else row_of(line):
            case ["begin", index] if worker not in self.running:
                self.go_on()
                if index in self.begun:
                    add_error(self.own, "twice", "the game was played twice", index)
                self.begun.add(index)
                self.running[worker] = index
            case ["end", index, sha256] if self.running.get(worker) == index:
                self.go_on()
                if self.first.get(index, sha256) != sha256:
                    add_error(self.own, "digests_differ", "the first run of the comparison had another digest", index)
                self.digests[index] = sha256
                del self.running[worker]
            case ["error", row]:
                add_row(self.own, row)
            case ["done", cut]:
                self.done[worker] = cut
            case _:
                add_error(self.own, "check_failed", "an unknown message from a process that checks games")

    def go_on(self):
        """A game began or ended. Nothing else sets the clock of the standstill back."""
        now = time.monotonic()
        self.check_time(now)
        self.last = now

    def check_time(self, now):
        """Whether one of the two time limits is over. Then the run has failed, whatever else ends it."""
        for code, since, limit, detail in (
            ("standstill", self.last, STANDSTILL, "no game began or ended for too long"),
            ("too_long", self.started, LONGEST, "the run did not end in time"),
        ):
            if not self.late and now - since > limit:
                self.late = True
                add_error(self.own, code, detail)
        return self.late

    def until_over(self, program, checkers, stop):
        """Hears all of them until they have ended. Ends the program on a STOP or without a log, all on a time limit."""
        processes = (program, *checkers)
        with selectors.DefaultSelector() as selector:
            hear = [self.hear_program, *(lambda line, n=n: self.hear_checker(n, line) for n in range(len(checkers)))]
            for process, listener in zip(processes, hear, strict=True):
                selector.register(process.stdout, selectors.EVENT_READ, [b"", listener])
            while selector.get_map() or any(process.poll() is None for process in processes):
                for key, _ in selector.select(TICK):
                    data = key.fileobj.read(1 << 16)
                    if not data:
                        selector.unregister(key.fileobj)
                        # The last line of a program that died can lack its line break.
                        data = b"\n" if key.fileobj is program.stdout else b""
                    *lines, key.data[0] = (key.data[0] + data).split(b"\n")
                    for line in lines:
                        key.data[1](line)
                if self.check_time(time.monotonic()):
                    for process in processes:
                        process.kill()
                elif program.poll() is None:
                    self.stopped |= os.path.lexists(stop)
                    if self.stopped or self.log_error:
                        program.kill()
        self.check_time(time.monotonic())  # They can have ended since the last look.


def die_with_parent():
    """For a new process: the kernel kills it as soon as this script has ended."""
    parent, prctl, set_death_signal = os.getpid(), ctypes.CDLL(None).prctl, 1

    def ask():
        if prctl(set_death_signal, signal.SIGKILL) != 0 or os.getppid() != parent:
            os._exit(1)

    return ask


def verify(own, run, permit):
    """Refuses the files of a run that says it is finished, if they do not fit its permit."""
    folder = own / "run"
    files = reader.manifest(folder, PAYLOAD)
    checks, started, timing = (reader.read_payload(folder, files, name) for name in PAYLOAD)
    c.keys(started, "permit_sha256 executable_sha256 kernel_carddb_hash policy inputs", "started")
    c.check((started["permit_sha256"], started["executable_sha256"], started["policy"])
            == (run["permit_sha256"], permit["executable_sha256"], permit["policy"]), "digest", "started.json")
    c.keys(checks, "pool pool_sha256 decks_sha256 games difference", "start_checks")
    c.check((checks["pool_sha256"], checks["decks_sha256"], checks["games"], checks["difference"])
            == (permit["pool"]["sha256"], permit["decks"]["sha256"], run["count"], None),
            "digest", "start_checks.json")
    c.check(c.digest(c.encode(checks["pool"])) == permit["pool"]["sha256"], "digest", "the pool in start_checks.json")
    c.keys(timing, "elapsed_ns games workers", "timing")
    c.check((timing["games"], timing["workers"]) == (run["count"], run["workers"]), "count", "timing.json")


def find_damage(own, run, permit):
    """What `verify` has against a finished run, or None."""
    try:
        verify(own, run, permit)
    except c.Refusal as error:
        return f"{error.code}: {error}"
    except (OSError, LookupError, TypeError, ValueError) as error:
        return place_of(error)
    return None


def find_last_errors(own, run, permit, watch, code, checkers, over):
    """The errors that show only when all processes have ended. `over`: the program says that it is finished."""
    for name in CRASHES:
        if code == -getattr(signal, name):
            add_error(own, "crash", name)
    for worker, checker in enumerate(checkers):
        # After a time limit this script ended them itself.
        if (checker.returncode != 0 or worker not in watch.done) and not watch.late:
            add_error(own, "check_failed", "the process that checks the games broke off", watch.running.get(worker))
    if over:
        # A game that has no end is missing, unless it came twice or is foreign.
        if missing := sorted(set(range(run["count"])) - watch.digests.keys()):
            add_error(own, "missing", f"{len(missing)} games are missing, this is the first", missing[0])
        if any(watch.done.values()):
            add_error(own, "unreadable", "the last line of a worker is cut off")
        if damage := find_damage(own, run, permit):
            add_error(own, "damaged", damage)


def digest_rows(phase, digests):
    """One row for each game of a comparison, and one for each group of games in a main deal."""
    size = 1 if phase == "screen" else GROUP
    groups = {}
    for index in sorted(digests):
        groups.setdefault(index // size * size, []).append(digests[index])
    return [dict(index=index, games=len(group),
                 sha256=group[0] if size == 1 else c.digest("\n".join(group).encode()))
            for index, group in groups.items()]


def digests_in(own):
    """The digests that a finished start left, by the first index of each. There are none after any other end."""
    return {row["index"]: row["sha256"] for row in rows_of(own / "digests.jsonl")}


def write_end(own, end, running=(), seconds=None):
    """Closes a start with its last file. Only a finished one keeps its digests."""
    if end != "finished":
        (own / "digests.jsonl").unlink(missing_ok=True)
    save(own / "end.json", c.encode(dict(schema="cube_survey_crash_end/v1", end=end, files=digests_of(own),
                                         running=sorted(running), seconds=seconds)))


def digests_of(own):
    names = [CLEAN, "digests.jsonl", "errors.jsonl", "run.exit.json", "run.log",
             *(f"run/{name}" for name in (*PAYLOAD, "finished.json"))]
    return {name: survey_launch.file_sha256(own / name) for name in names if os.path.lexists(own / name)}


def check_limit(folder, round_, games):
    """Every start counts in full, whatever became of it. A row that nobody can read counts as the largest run."""
    number = round_["round"]
    rounds, limit = (range(1, 9), 90_000) if number < 9 else ((number,), 110_000)
    counted = sum(row["games"] if row else REAL["final_count"] for row in rows_of(folder / "PLAYS.jsonl")
                  if not row or row["purpose"] == round_["purpose"] and row["round"] in rounds)
    c.check(counted + games <= limit, "limit", f"{counted} of {limit} games were started, this run has {games}")


def read_permit(place, round_, run):
    """The path and the content of a run's permit. Refuses it if it does not fit the round or a file has changed."""
    path = place / f"{run['name']}.permit.json"
    permit = c.read(path, run["permit_sha256"])
    for key in ("deal", "pool", "decks", "rules"):
        named = c.reference(place, permit[key])
        c.check(survey_launch.file_sha256(named) == permit[key]["sha256"], "digest", named.name)
    found = permit | c.read(c.reference(place, permit["deal"]))
    found |= {f"{key}_sha256": permit[key]["sha256"] for key in ("deal", "rules")}
    for key in ("purpose", "phase", "first", "count", "workers", "source_commit", "executable_sha256", "deal_sha256",
                "rules_sha256"):
        c.check(found[key] == (round_ | run)[key], "mismatch", f"{run['name']} has another {key} in its permit")
    return path, permit


def start(folder, place, round_, run, binary):
    """Starts the program for one run and stays until its games are checked. After a STOP it starts nothing."""
    name, sha256, stop = run["name"], run["permit_sha256"], folder / "STOP"
    permit_path, permit = read_permit(place, round_, run)
    check_limit(folder, round_, run["count"])
    own = place / name
    first = digests_in(place / f"{run['deal']}-one") if name.endswith("-all") else {}
    with contextlib.ExitStack() as stack:
        def launch(command, **options):
            process = stack.enter_context(subprocess.Popen(command, stdout=subprocess.PIPE, bufsize=0,
                                                           preexec_fn=die_with_parent(), **options))
            stack.callback(process.kill)
            return process

        command = [sys.executable, "-I", "-B", str(HERE), "check", str(permit_path), sha256]
        checkers = [launch(command, stdin=subprocess.PIPE) for _ in range(run["workers"])]
        for checker in checkers:
            c.check(checker.stdout.readline() == b'["ready"]\n', "format", "the reader cannot check this deal")

        if os.path.lexists(stop):
            return
        if os.path.lexists(own):
            own.rename(place / f"{name}.{len(starts_of(place, name))}")
            sync()
        append(folder / "PLAYS.jsonl", dict(purpose=round_["purpose"], round=round_["round"], run=name,
                                            games=run["count"], permit_sha256=sha256,
                                            utc=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())))
        make_start(own)
        run_folder, log, environment = survey_launch.open_run(binary, permit_path, sha256)
        stack.enter_context(log)
        if os.path.lexists(stop):  # The digest of the program took a while.
            return write_end(own, "stop")
        pipes = [checker.stdin.fileno() for checker in checkers]
        environment[PIPES] = os.pathsep.join(f"/dev/fd/{pipe}" for pipe in pipes)
        watch = Watch(own, log, first)
        program = launch([str(binary), *survey_launch.ARGUMENTS], stdin=subprocess.DEVNULL,
                         stderr=subprocess.STDOUT, env=environment, pass_fds=pipes)
        for checker in checkers:
            checker.stdin.close()  # So that only the program holds the pipe open.
        watch.until_over(program, checkers, stop)
        code, over = program.returncode, survey_launch.is_finished(run_folder)
        # Errors come first. On a full disk everything after them can fail, even the end of the log.
        find_last_errors(own, run, permit, watch, code, checkers, over)
        if watch.log_error:
            raise watch.log_error
    survey_launch.write_exit(run_folder, sha256, code)
    # A program that had already ended by itself was not ended by the STOP.
    end = "finished" if over and code == 0 else "stop" if watch.stopped and code == -signal.SIGKILL else "broken_off"
    if end == "finished":
        (own / "digests.jsonl").write_bytes(b"\n".join(map(c.encode, digest_rows(run["phase"], watch.digests))))
    write_end(own, end, () if end == "stop" else watch.running.values(), int(time.monotonic() - watch.started))


# ---- A round ----


def codes_of(own):
    """The codes of a start's errors. Without its mark it has one, also if no row says which."""
    codes = [reason["code"] for row in rows_of(own / "errors.jsonl")
             for reason in (row["reasons"] if row else [dict(code="not_written")])]
    return codes or ([] if os.path.lexists(own / CLEAN) else ["not_written"])


def outcome(own):
    """What the last start of a run came to: `finished`, `error`, `broken_off` until it has a cause, or `again`."""
    if not os.path.lexists(own):
        return "again"
    if codes_of(own):
        return "error"
    if c.read(own / "end.json")["end"] == "finished":
        return "finished"
    if not os.path.lexists(own / "cause.json"):
        return "broken_off"
    return "error" if c.read(own / "cause.json")["cause"] is None else "again"


def starts_of(place, name):
    """The folders of all starts of a run, the oldest first."""
    old = []
    while os.path.lexists(place / f"{name}.{len(old) + 1}"):
        old.append(place / f"{name}.{len(old) + 1}")
    last = place / name
    return [*old, last] if os.path.lexists(last) else old


def check_starts(place, name, charged):
    starts = starts_of(place, name)
    c.check(len(starts) == charged, "count", f"{name} has {len(starts)} folders, but {charged} rows in PLAYS.jsonl")
    return starts


def plays_of(folder, round_):
    """The rows of `PLAYS.jsonl` for this round. Each start has one."""
    return [row for row in rows_of(folder / "PLAYS.jsonl")
            if row and (row["purpose"], row["round"]) == (round_["purpose"], round_["round"])]


def forbid_dumps():
    """A memory dump could hold cards, so no process started from here may leave one."""
    import resource
    # With 0 some systems still hand a dump to a program of theirs. The kernel never does with 1.
    limit = 0 if resource.getrlimit(resource.RLIMIT_CORE)[1] == 0 else 1
    resource.setrlimit(resource.RLIMIT_CORE, (limit, limit))
    crash = [sys.executable, "-I", "-c", "import os; os.abort()"]
    _, status = os.waitpid(os.posix_spawn(sys.executable, crash, os.environ), 0)
    c.check(os.WIFSIGNALED(status) and not os.WCOREDUMP(status), "dump", "a crash leaves a memory dump here")


@contextlib.contextmanager
def lock(folder):
    """Keeps every other command for this folder out. Not on Windows, where no game is played."""
    with (folder / "LOCK").open("ab") as file:
        if os.name == "posix":
            import fcntl
            try:
                fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise c.Refusal("lock", "another run is going on") from None
        yield


def open_round(folder, number, sha256):
    """The folder and the file of a round that is not judged yet."""
    c.check((sys.platform, platform.machine()) == ("linux", "x86_64"), "mismatch", "only Linux on x86-64 runs it")
    place, round_ = read_round(folder, number, sha256)
    c.check(not os.path.lexists(place / f"RECEIPT-{number}.json"), "file_set", "the round is judged already")
    return place, round_


def run_round(folder, place, round_, binary, cause):
    """Plays what is due. `cause` tells why one run broke off, if it did. Returns the exit code."""
    hosted = "CI" in os.environ or "GITHUB_ACTIONS" in os.environ
    c.check(round_["purpose"] != "crash_check" or not hosted, "mismatch", "never on a hosted machine")
    c.check(platform.node() == round_["machine"], "mismatch", "the round names another machine")
    c.check(survey_launch.file_sha256(binary) == round_["executable_sha256"], "digest", "program")
    check_others(folder, round_["round"], receipts(folder, round_["purpose"]))
    charged = Counter(row["run"] for row in plays_of(folder, round_))
    for run in round_["runs"]:
        name, own = run["name"], place / run["name"]
        # This script ended between the row of a start and its folder.
        if not os.path.lexists(own) and len(starts_of(place, name)) + 1 == charged[name]:
            make_start(own)
        check_starts(place, name, charged[name])
        # This script ended before that start was over.
        if os.path.lexists(own) and not os.path.lexists(own / "end.json"):
            # The files of a finished program are checked after any end, and their damage counts once.
            if survey_launch.is_finished(own / "run") and "damaged" not in codes_of(own):
                _, permit = read_permit(place, round_, run)
                if damage := find_damage(own, run, permit):
                    add_error(own, "damaged", damage)
            write_end(own, "broken_off")
    if cause:
        name, text = cause
        c.check(outcome(place / name) == "broken_off", "mismatch", f"{name} waits for no cause")
        c.check(text is None or text.strip(), "format", "a cause without a text")
        save(place / name / "cause.json", c.encode(dict(schema="cube_survey_crash_cause/v1", cause=text)))
    forbid_dumps()

    def report(name, state):
        print(f"round {round_['round']}, {name}: {state}", flush=True)

    waits = dict(again="waits for the end of the STOP", broken_off="waits for its cause")
    errors = False
    for run in round_["runs"]:
        name, own = run["name"], place / run["name"]
        state = outcome(own)
        if state == "again" and not os.path.lexists(folder / "STOP"):
            report(name, "running")
            try:
                start(folder, place, round_, run, binary)
            except OSError as error:
                # A full disk, for example. The next call looks at what is there.
                report(name, f"broken off, {error}")
                return 3
            state = outcome(own)
        report(name, waits.get(state, state))
        if state in waits:
            return 3
        errors |= state == "error"
    return int(errors)


def judge_run(place, round_, run, charged):
    """Checks every file of a run. Returns its part of the receipt."""
    name = run["name"]
    read_permit(place, round_, run)
    part = dict(codes=[], ends={}, again=[], seconds=0, finished=False)
    for own in check_starts(place, name, charged):
        end = c.read(own / "end.json")
        c.check(end["files"] == digests_of(own), "digest", f"files of {own.name}")
        part["ends"][own.name] = survey_launch.file_sha256(own / "end.json")
        part["seconds"] += end["seconds"] or 0
        part["codes"] += codes_of(own)
        if own.name != name:
            part["again"].append(dict(run=own.name, cause=c.read(own / "cause.json")["cause"]))
        else:
            part["finished"] = end["end"] == "finished"
    state = outcome(place / name)
    if state == "error" and not part["codes"]:
        part["codes"] = ["broken_off"]
    return dict(part, due=state in ("again", "broken_off"))


def judge(folder, place, round_, sha256, unfinished):
    """Checks every file of a round and writes its receipt. Returns the exit code."""
    number, runs = round_["round"], round_["runs"]
    plays = plays_of(folder, round_)
    charged = Counter(row["run"] for row in plays)
    parts = {run["name"]: judge_run(place, round_, run, charged[run["name"]]) for run in runs}
    due = [name for name, part in parts.items() if part["due"]]
    c.check(unfinished or not due, "count", f"still due: {', '.join(due)}")

    errors = Counter(code for part in parts.values() for code in part["codes"])
    failed = {run["deal"] for run in runs if parts[run["name"]]["codes"]}
    for deal in {run["deal"] for run in runs if run["phase"] == "screen"}:
        one, both = (digests_in(place / f"{deal}-{crew}") for crew in ("one", "all"))
        differ = sum(both.get(index, digest) != digest for index, digest in one.items())
        # `run` has written down each difference that it saw. This only looks once more.
        if differ and "digests_differ" not in parts[f"{deal}-all"]["codes"]:
            errors["digests_differ"] += differ
            failed.add(deal)
    result = "failed" if errors else "unfinished" if due else "passed"
    finished = {run["deal"]: run["count"] for run in runs if parts[run["name"]]["finished"]}
    failed_rounds = [other for other, receipt in receipts(folder, round_["purpose"]).items()
                     if receipt["result"] == "failed"]
    receipt = dict(schema="cube_survey_crash_receipt/v1", purpose=round_["purpose"], round=number, round_sha256=sha256,
                   result=result, machine=round_["machine"], workers=round_["workers"],
                   source_commit=round_["source_commit"], executable_sha256=round_["executable_sha256"],
                   plays=sum(row["games"] for row in plays), different_games=sum(finished.values()),
                   errors=dict(errors), failed=sorted(failed), due=due, failed_rounds=failed_rounds,
                   again=[row for part in parts.values() for row in part["again"]],
                   ends={name: end for part in parts.values() for name, end in part["ends"].items()},
                   seconds=sum(part["seconds"] for part in parts.values()))
    raw = c.encode(receipt)
    save(place / f"RECEIPT-{number}.json", raw)
    print(f"round {number}: {result}, {c.digest(raw)}")
    return dict(passed=0, failed=1, unfinished=3)[result]


def main(arguments=None):
    parser = argparse.ArgumentParser(allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    command = commands.add_parser("prepare")
    command.add_argument("folder", type=Path)
    command.add_argument("plan", type=Path)
    for name in ("run", "judge"):
        command = commands.add_parser(name)
        command.add_argument("folder", type=Path)
        command.add_argument("round", type=int)
        command.add_argument("sha256")
        if name == "run":
            command.add_argument("binary", type=Path)
            cause = command.add_mutually_exclusive_group()
            cause.add_argument("--cause", nargs=2, metavar=("RUN", "TEXT"))
            cause.add_argument("--unclear", metavar="RUN")
        else:
            command.add_argument("--unfinished", action="store_true")
    # `run` starts this itself, once for each worker.
    command = commands.add_parser("check")
    command.add_argument("permit", type=Path)
    command.add_argument("sha256")
    options = parser.parse_args(arguments)
    try:
        if options.command == "check":
            def say(*message):
                sys.stdout.buffer.write(c.encode(message) + b"\n")
                sys.stdout.buffer.flush()

            check_worker(options.permit, options.sha256, sys.stdin.buffer, say)
            return 0
        folder = options.folder.absolute()
        with lock(folder):
            if options.command == "prepare":
                print(f"SHA256 {prepare(folder, options.plan)}")
                return 0
            place, round_ = open_round(folder, options.round, options.sha256)
            if options.command == "judge":
                return judge(folder, place, round_, options.sha256, options.unfinished)
            cause = options.cause or (options.unclear and (options.unclear, None))
            return run_round(folder, place, round_, options.binary.absolute(), cause)
    except c.Refusal as error:
        print(f"refused: {error.code}: {error}", file=sys.stderr)
    except (OSError, survey_launch.Refused) as error:
        print(f"refused: {error}", file=sys.stderr)
    except Exception as error:
        print(f"failed: {place_of(error)}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
