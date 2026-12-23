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
has to wait: for the end of a STOP, or for the cause of a run that broke off.
"""

import argparse
import contextlib
import ctypes
import json
import os
import platform
import re
import selectors
import shutil
import signal
import subprocess
import sys
import time
import traceback
import uuid
from collections import Counter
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
# What the permit of a crash check names besides the hand profile.
APPROVALS = ["crash-check-review", "crash-check-rules", "owner-answer"]
# What the program writes, besides `finished.json`.
PAYLOAD = ["start_checks.json", "started.json", "timing.json"]
# What a stopped game may be without an error. Every other class is void.
STOPS = ("refusal_encoding", "terminal_halted", "terminal_limit")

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
TICK = 1.0


def save(path, data):
    """Writes a new file. It has its name only when the disk has all of it, so the next call never finds half a file."""
    part = path.with_name(f".{path.name}")
    part.unlink(missing_ok=True)  # From a call that broke off here.
    with c.output_stream(part) as file:
        file.write(data)
        file.flush()
        os.fsync(file.fileno())
    part.rename(path)


def append(path, row):
    """Adds a row and waits until the disk has it. A row that a full disk cuts stays a line of its own."""
    with path.open("ab") as file:
        file.write((b"\n" if file.tell() else b"") + c.encode(row))
        file.flush()
        os.fsync(file.fileno())


def rows_of(path):
    """The rows that `append` wrote, and None for a cut one."""
    if not os.path.lexists(path):
        return []
    with c.input_stream(path) as file:
        raw = file.read()
    rows = []
    for line in raw.split(b"\n") if raw else ():
        try:
            rows.append(c.parse(line))
        except c.Refusal:
            rows.append(None)
    return rows


def place_of(error):
    """The kind of an exception and its last line in these tools. Its own text could name a card."""
    frames = [(Path(frame.f_code.co_filename), line) for frame, line in traceback.walk_tb(error.__traceback__)]
    path, line = [item for item in frames if item[0].resolve().parent == HERE.parent][-1]
    return f"{type(error).__name__} at {path.name}:{line}"


# ---- Before a round ----


def read_round(folder, number, sha256):
    place = folder / f"round-{number}"
    obj = c.read(place / f"ROUND-{number}.json", sha256)
    c.keys(obj, "purpose round machine workers source_commit executable_sha256 approvals rules_sha256 runs",
           "crash_round")
    c.check(obj["round"] == number, "mismatch", "another round")
    return place, obj


def read_receipt(folder, number):
    return c.read(folder / f"round-{number}" / f"RECEIPT-{number}.json")


def check_plan(plan):
    """Returns the sizes of the deals."""
    c.keys(plan, "purpose round machine workers mains again source_commit executable_sha256 policy inputs "
           "approvals approval_sha256 rehearsal", "crash_plan")
    c.check(plan["purpose"] in c.CRASH_CHECKS, "mismatch", "purpose")
    real = plan["purpose"] == "crash_check"
    c.text(plan["machine"])
    c.number(plan["workers"], 2, 64)
    mains, again = c.number(plan["mains"]), len(c.array(plan["again"]))
    if c.number(plan["round"], 1, 10) < 9:
        c.check(1 <= mains + again <= 16, "count", "a round has 1 to 16 deals besides its comparison")
    else:
        c.check(mains == 38 and not again, "count", "rounds 9 and 10 have 38 new deals")
    c.hex_digits(plan["source_commit"], 40)
    c.hex_digits(plan["executable_sha256"])
    c.keys(plan["inputs"], " ".join(c.INPUTS))
    c.approvals(plan["approvals"], not real)
    if real:
        c.check([row["name"] for row in plan["approvals"]] == APPROVALS, "format", "approvals")
        c.check(plan["rehearsal"] is None, "format", "a crash check has fixed sizes")
        return REAL
    sizes = plan["rehearsal"]
    c.keys(sizes, " ".join(REAL))
    c.check(c.number(sizes["screen_count"], 1) <= MAIN_NUMBERS
            and mains * c.number(sizes["final_count"], 1) <= MAIN_NUMBERS, "count", "numbers of another round")
    return sizes


def deals_of(folder, plan, sizes):
    """The name, the phase and the first number of each deal."""
    start = sizes["first"] + (plan["round"] - 1) * ROUND_NUMBERS
    deals = [("compare", "screen", start)]
    for main in range(plan["mains"]):
        deals.append((f"main-{main:02}", "final", start + MAIN_NUMBERS + main * sizes["final_count"]))
    # Deals that failed in another round. They keep their numbers and the name of their first round.
    for item in plan["again"]:
        c.keys(item, "round deal")
        number, name = item["round"], item["deal"]
        receipt = read_receipt(folder, c.number(number, 1, 9))
        _, old = read_round(folder, number, receipt["round_sha256"])
        c.check(name in receipt["failed"], "mismatch", f"{name} did not fail in round {number}")
        run = next(run for run in old["runs"] if run["deal"] == name)
        c.check(run["count"] == sizes[f"{run['phase']}_count"], "count", f"{name} had another size")
        deals.append((name if name.startswith("r") else f"r{number}-{name}", run["phase"], run["first"]))
    c.check(len({name for name, _, _ in deals}) == len(deals), "mismatch", "a deal was named twice")
    return deals


def prepare(folder, plan_path):
    """Makes the files of a round. Returns the digest of the round's file."""
    plan = c.read(plan_path, existing=True)
    sizes = check_plan(plan)
    number = plan["round"]
    c.check(number < 10 or read_receipt(folder, 9)["result"] == "failed", "mismatch", "round 9 did not fail")
    deals = deals_of(folder, plan, sizes)
    out = folder / f"round-{number}"
    c.check(not os.path.lexists(out), "file_set", f"{out.name} exists")
    stage = folder / f".round-{uuid.uuid4().hex}"
    stage.mkdir()
    try:
        sha256 = write_round(stage, plan, sizes, deals, plan_path.parent)
        stage.rename(out)
    except BaseException:
        shutil.rmtree(stage)
        raise
    return sha256


def write_round(stage, plan, sizes, deals, plan_folder):
    def write(name, data):
        save(stage / name, data)
        return dict(path=name, sha256=c.digest(data))

    (stage / "inputs").mkdir()
    inputs = dict.fromkeys(c.INPUTS)
    for name, ref in plan["inputs"].items():
        if ref is None and name == "reference_card_ids":
            continue
        c.keys(ref, "path sha256")
        with c.input_stream(plan_folder / ref["path"]) as file:
            data = file.read()
        c.check(c.digest(data) == ref["sha256"], "digest", name)
        inputs[name] = write(f"inputs/{name}.json", data)

    signed = plan["purpose"] == "crash_check"
    rules = dict(schema="cube_survey_rules/v1", status="signed" if signed else "draft",
                 approval_sha256=plan["approval_sha256"],
                 classes={kind: "stop" if kind in STOPS else "void" for kind in reader.STAGES},
                 name_fields=[*reader.FIELDS], name_phases=["screen", "final"],
                 screen_workers=[1, plan["workers"]], repeats=0,
                 screen_count=sizes["screen_count"], final_count=sizes["final_count"])
    reader.validate_rules(rules)
    rules = write("rules.json", c.encode(rules))
    profile = [dict(name=name, sha256=sha256) for name, sha256 in reader.HAND_PROFILE.items()]
    approvals = sorted(plan["approvals"] + profile, key=lambda row: row["name"])
    c.approvals(approvals, False)

    runs = []
    for name, phase, first in deals:
        count = sizes[f"{phase}_count"]
        deal = dict(schema="cube_survey_deal/v1", purpose=plan["purpose"], first=first, count=count,
                    approvals=plan["approvals"], **inputs, **{key: sizes[key] for key in c.LIMITS})
        deal = write(f"{name}.deal.json", c.encode(deal))
        decks = f"{name}.decks"
        survey_rebuild.rebuild(stage / deal["path"], deal["sha256"], stage / decks, [])
        report = c.read(stage / decks / "rebuild.json")
        crews = [("", plan["workers"])] if phase == "final" else [("-one", 1), ("-all", plan["workers"])]
        for ending, workers in crews:
            permit = dict(schema="cube_survey_permit/v1", phase=phase, workers=workers, deal=deal, rules=rules,
                          pool=dict(path=f"{decks}/pool.json", sha256=report["pool_sha256"]),
                          decks=dict(path=f"{decks}/decks.jsonl", sha256=report["decks_sha256"]),
                          approvals=approvals, out_dir=f"{name}{ending}/run",
                          **{key: plan[key] for key in ("source_commit", "executable_sha256", "policy")})
            permit = write(f"{name}{ending}.permit.json", c.encode(permit))
            runs.append(dict(name=name + ending, deal=name, phase=phase, first=first, count=count,
                             workers=workers, deal_sha256=deal["sha256"], permit_sha256=permit["sha256"]))
    fixed = {key: plan[key] for key in ("purpose", "round", "machine", "workers", "source_commit",
                                        "executable_sha256", "approvals")}
    round_ = dict(schema="cube_survey_crash_round/v1", rules_sha256=rules["sha256"], runs=runs, **fixed)
    return write(f"ROUND-{plan['round']}.json", c.encode(round_))["sha256"]


# ---- One worker's games, in a process of its own ----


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


def check_game(index, rows, episode, deal, lookup, classes):
    """The error row of one game, or None if the survey's reader takes its rows and finds nothing void."""
    game = stop = None
    try:
        games, stops, ledger = (((raw, c.parse(raw)) for raw in rows[word])
                                for word in (b"game", b"stop", b"ledger"))
        (_, game), (_, stop) = reader.take_game(games, stops, index)
        reader.check_game(game, stop, episode, ledger, deal, lookup)
        for left in (games, stops):
            c.check(next(left, None) is None, "row_order", "extra row")
        reasons = [*reader.void_reasons(stop, classes)] if stop else []
    except c.Refusal as error:
        reasons = [(error.code, str(error))]
    except Exception as error:
        reasons = [("check_failed", place_of(error))]
    if not reasons:
        return None
    # Without its stop row nobody can repair such a game. No other stop row is ever kept.
    void = stop is not None and stop.get("class") == game["class"] and classes[game["class"]] == "void"
    incomplete = any(code == "cards_incomplete" for code, _ in reasons)
    return dict(index=index, reasons=[dict(code=code, detail=detail) for code, detail in reasons],
                stop=stop if void else None, nameless=nameless(stop) if incomplete else None)


def check_worker(permit_path, sha256, lines, say):
    """Checks the games of one worker. `lines` is what the program hands over, and `say` gets each message."""
    permit = c.read(permit_path, sha256)
    paths = {key: c.reference(permit_path.parent, permit[key]) for key in ("deal", "decks", "rules")}
    data = c.inputs(paths["deal"], permit["deal"]["sha256"], rebuild=True)
    classes = c.read(paths["rules"], permit["rules"]["sha256"])["classes"]
    lookup = reader.card_names(data.ids)
    with c.input_stream(paths["decks"]) as file:
        episodes = [deck["episode"] for _, deck in reader.lines(file, permit["decks"]["sha256"])]
    say("ready")
    index, rows = None, {}
    for line in lines:
        if not line.endswith(b"\n"):
            break  # The program ended while it wrote this line.
        word, _, row = line[:-1].partition(b" ")
        if word == b"begin" and row.isdigit():
            index, rows = int(row), {b"ledger": [], b"stop": [], b"game": []}
            say("begin", index)
        elif word in rows:
            rows[word].append(row)
            if word == b"game":
                sha256 = c.digest(b"\n".join(rows[b"game"] + rows[b"stop"]))
                if index < len(episodes):
                    error = check_game(index, rows, episodes[index], data.deal, lookup, classes)
                else:
                    error = dict(index=index, reasons=[dict(code="foreign", detail="not a game of this deal")],
                                 stop=None, nameless=None)
                say("end", index, sha256, error)
                index, rows = None, {}
        else:
            say("unreadable")
            return
    say("done")


# ---- One start of the program ----

ENTRY = re.escape(survey_launch.ENTRY)
PLACE = re.compile(r"panicked at ([^\s:]+:\d+:\d+)")
ABORT = re.compile(
    r"thread panicked while processing panic\. aborting\.|thread caused non-unwinding panic\. aborting\."
    r"|aborting due to panic at [^\s:]+:\d+:\d+|fatal runtime error: [ -~]+"
    r"|memory allocation of \d+ bytes failed|thread '[\w:<>-]*' (\(\d+\) )?has overflowed its stack"
)
LAST_LINE = re.compile("cube-crash-check: .*")
HARNESS = re.compile(
    rf"running \d+ tests?|ok|FAILED|failures:|    {ENTRY}|test {ENTRY} \.\.\. (ok|FAILED)"
    rf"|test {ENTRY} has been running for over \d+ seconds"
    r"|test result: \w+\. \d+ passed; \d+ failed; \d+ ignored; \d+ measured; \d+ filtered out; finished in [\d.]+s"
)


def add_row(own, row):
    try:
        append(own / "errors.jsonl", row)
    except OSError as error:
        # The next call would see only a run that broke off, so this one has to say it.
        raise OSError(f"an error was found but not written down: {error}") from error


def add_error(own, code, detail, index=None):
    add_row(own, dict(index=index, reasons=[dict(code=code, detail=detail)], stop=None, nameless=None))


class Watch:
    """What one start of the program shows, until the program and the processes at its pipes are silent."""

    def __init__(self, own, log):
        self.own, self.log = own, log
        self.digests, self.begun, self.running = {}, set(), {}
        self.done = 0
        self.last = time.monotonic()

    def hear_program(self, line):
        """Keeps a line only if it is one of the known ones. The engine's own lines can name cards."""
        text = line.decode("utf-8", "replace")
        if "panicked at" in text:
            place = PLACE.search(text)
            place = place[1] if place else "an unknown place"
            add_error(self.own, "panicked", place)
            text = f"panicked at {place}"
        elif found := ABORT.search(text):
            text = found[0]
            add_error(self.own, "abort", text)
        elif found := LAST_LINE.search(text):
            text = found[0]
        elif not HARNESS.fullmatch(text):
            return
        self.log.write(text.encode() + b"\n")
        self.log.flush()

    def hear_checker(self, worker, line):
        kind, *rest = json.loads(line)
        self.last = time.monotonic()
        if kind == "begin":
            [index] = rest
            if index in self.begun:
                add_error(self.own, "twice", "the game was played twice", index)
            self.begun.add(index)
            self.running[worker] = index
        elif kind == "end":
            index, sha256, error = rest
            if error:
                add_row(self.own, error)
            self.digests[index] = sha256
            del self.running[worker]
        elif kind == "unreadable":
            add_error(self.own, "unreadable", "the program handed over an unknown line")
        else:
            self.done += 1

    def until_silent(self, program, checkers, stop):
        """Returns why this script ended the program, or None if it did not."""
        started = look = time.monotonic()
        why = None
        with selectors.DefaultSelector() as selector:
            hear = [self.hear_program, *(lambda line, n=n: self.hear_checker(n, line) for n in range(len(checkers)))]
            for process, listener in zip((program, *checkers), hear, strict=True):
                selector.register(process.stdout, selectors.EVENT_READ, [b"", listener])
            while selector.get_map():
                for key, _ in selector.select(TICK):
                    data = key.fileobj.read(1 << 16)
                    if not data:
                        selector.unregister(key.fileobj)
                        # The last line of a program that died can lack its line break.
                        data = b"\n" if key.fileobj is program.stdout else b""
                    *lines, key.data[0] = (key.data[0] + data).split(b"\n")
                    for line in lines:
                        key.data[1](line)
                now = time.monotonic()
                if why is None and now >= look and program.poll() is None:
                    look = now + TICK
                    if os.path.lexists(stop):
                        why = "stop"
                    elif now - self.last > STANDSTILL:
                        why = "standstill"
                        add_error(self.own, why, "no game began or ended for too long")
                    elif now - started > LONGEST:
                        why = "too_long"
                        add_error(self.own, why, "the run did not end in time")
                    if why:
                        program.kill()
        return why


def die_with_parent():
    """For a new process: the kernel kills it as soon as this script has ended."""
    parent, prctl, set_death_signal = os.getpid(), ctypes.CDLL(None).prctl, 1

    def ask():
        prctl(set_death_signal, signal.SIGKILL)
        if os.getppid() != parent:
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


def digest_rows(phase, digests):
    """One row for each game of a comparison, and one for each group of games in a main deal."""
    size = 1 if phase == "screen" else GROUP
    groups = {}
    for index in sorted(digests):
        groups.setdefault(index // size * size, []).append(digests[index])
    return [dict(index=index, games=len(group),
                 sha256=group[0] if size == 1 else c.digest("\n".join(group).encode()))
            for index, group in groups.items()]


def write_end(own, end, running=(), seconds=None):
    """Closes a start: looks for a difference and writes its last file."""
    try:
        difference = json.loads(survey_launch.read_regular(own / "run/start_checks.json"))["difference"]
    except (OSError, LookupError, TypeError, ValueError):
        difference = None  # The program did not get that far.
    if difference is not None:
        add_error(own, "difference", "start_checks.json names it")
    save(own / "end.json", c.encode(dict(schema="cube_survey_crash_end/v1", end=end, files=digests_of(own),
                                         running=sorted(running), seconds=seconds)))


def digests_of(own):
    names = ["digests.jsonl", "errors.jsonl", "run.exit.json", "run.log",
             *(f"run/{name}" for name in (*PAYLOAD, "finished.json"))]
    return {name: survey_launch.file_sha256(own / name) for name in names if os.path.lexists(own / name)}


def write_cause(own, cause):
    """Why a run broke off. None if nobody knows, and then it is an error."""
    save(own / "cause.json", c.encode(dict(schema="cube_survey_crash_cause/v1", cause=cause)))


def check_limit(folder, round_, games):
    """Every start counts in full, whatever became of it."""
    number = round_["round"]
    rounds, limit = (range(1, 9), 90_000) if number < 9 else ((number,), 110_000)
    counted = sum(row["games"] for row in rows_of(folder / "PLAYS.jsonl")
                  if row and row["purpose"] == round_["purpose"] and row["round"] in rounds)
    c.check(counted + games <= limit, "limit", f"{counted} of {limit} games were started, this run has {games}")


def read_permit(place, run):
    """The path and the content of a run's permit. Refuses them if a file that it names has changed."""
    path = place / f"{run['name']}.permit.json"
    permit = c.read(path, run["permit_sha256"])
    c.check(permit["deal"]["sha256"] == run["deal_sha256"], "mismatch", "the permit has another deal")
    for key in ("deal", "pool", "decks", "rules"):
        named = c.reference(place, permit[key])
        c.check(survey_launch.file_sha256(named) == permit[key]["sha256"], "digest", named.name)
    return path, permit


def start(folder, place, round_, run, binary):
    """Starts the program for one run and stays until its games are checked."""
    sha256 = run["permit_sha256"]
    permit_path, permit = read_permit(place, run)
    check_limit(folder, round_, run["count"])
    own = place / run["name"]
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

        append(folder / "PLAYS.jsonl", dict(purpose=round_["purpose"], round=round_["round"], run=run["name"],
                                            games=run["count"], permit_sha256=sha256,
                                            utc=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())))
        own.mkdir()
        save(own / "errors.jsonl", b"")
        run_folder, log, environment = survey_launch.open_run(binary, permit_path, sha256)
        stack.enter_context(log)
        pipes = [checker.stdin.fileno() for checker in checkers]
        environment[PIPES] = os.pathsep.join(f"/dev/fd/{pipe}" for pipe in pipes)
        watch, begun = Watch(own, log), time.monotonic()
        program = launch([str(binary), *survey_launch.ARGUMENTS], stdin=subprocess.DEVNULL,
                         stderr=subprocess.STDOUT, env=environment, pass_fds=pipes)
        for checker in checkers:
            checker.stdin.close()  # So that only the program holds the pipe open.
        why = watch.until_silent(program, checkers, folder / "STOP")
        code = program.wait()
    for name in CRASHES:
        if code == -getattr(signal, name):
            add_error(own, "crash", name)
    code = survey_launch.write_exit(run_folder, sha256, code)

    if code == 0 and survey_launch.is_finished(run_folder) and watch.done == len(checkers):
        why = "finished"
        missing = sorted(set(range(run["count"])) - watch.digests.keys())
        if missing:
            add_error(own, "missing", f"{len(missing)} games are missing, this is the first", missing[0])
        if damage := find_damage(own, run, permit):
            add_error(own, "damaged", damage)
        save(own / "digests.jsonl", b"\n".join(map(c.encode, digest_rows(run["phase"], watch.digests))))
    running = () if why in ("finished", "stop") else watch.running.values()
    write_end(own, why or "broken_off", running, int(time.monotonic() - begun))
    if why == "stop":
        write_cause(own, "STOP")


# ---- A round ----


def codes_of(own):
    return [reason["code"] for row in rows_of(own / "errors.jsonl")
            for reason in (row["reasons"] if row else [dict(code="cut")])]


def outcome(own):
    """What the last start of a run came to: `finished`, `error`, `broken_off`, or `again` if its cause is known."""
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
def open_round(folder, number, sha256):
    """The folder and the file of a round that is not judged yet, for one process at a time."""
    c.check((sys.platform, platform.machine()) == ("linux", "x86_64"), "mismatch", "only Linux on x86-64 runs it")
    import fcntl
    with (folder / "LOCK").open("ab") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise c.Refusal("lock", "another run is going on") from None
        place, round_ = read_round(folder, number, sha256)
        c.check(not os.path.lexists(place / f"RECEIPT-{number}.json"), "file_set", "the round is judged already")
        yield place, round_


def run_round(folder, place, round_, binary, cause):
    """Plays what is due. `cause` tells why one run broke off, if it did. Returns the exit code."""
    hosted = "CI" in os.environ or "GITHUB_ACTIONS" in os.environ
    c.check(round_["purpose"] != "crash_check" or not hosted, "mismatch", "never on a hosted machine")
    c.check(platform.node() == round_["machine"], "mismatch", "the round names another machine")
    c.check(survey_launch.file_sha256(binary) == round_["executable_sha256"], "digest", "program")
    names = [run["name"] for run in round_["runs"]]
    for name in names:
        # This script ended before that start was over.
        if os.path.lexists(place / name) and not os.path.lexists(place / name / "end.json"):
            write_end(place / name, "broken_off")
    if cause:
        name, text = cause
        c.check(name in names and os.path.lexists(place / name) and outcome(place / name) == "broken_off",
                "mismatch", f"{name} did not break off")
        write_cause(place / name, text)
    forbid_dumps()

    def report(name, state):
        print(f"round {round_['round']}, {name}: {state}", flush=True)

    errors = False
    for run in round_["runs"]:
        name, own = run["name"], place / run["name"]
        state = outcome(own) if os.path.lexists(own) else "again"
        if state == "again":
            if os.path.lexists(folder / "STOP"):
                report(name, "waits for the end of the STOP")
                return 3
            if os.path.lexists(own):
                own.rename(place / f"{name}.{len(starts_of(place, name))}")
            report(name, "running")
            try:
                start(folder, place, round_, run, binary)
            except OSError as error:
                # A full disk, for example. The next call looks at what is there.
                report(name, f"broken off, {error}")
                return 3
            state = outcome(own)
            report(name, dict(again="stopped by STOP", broken_off="broken off").get(state, state))
        if state == "again":
            return 3
        if state == "broken_off":
            report(name, "waits for its cause")
            return 3
        errors |= state == "error"
    return int(errors)


def judge_run(place, run, counted):
    """Checks every file of a run. Returns its part of the receipt, and its digests if it finished."""
    name = run["name"]
    read_permit(place, run)
    starts = starts_of(place, name)
    c.check(len(starts) <= counted, "count", f"PLAYS.jsonl lacks a start of {name}")
    part = dict(codes=[], ends={}, again=[], seconds=0)
    digests = None
    for own in starts:
        end = c.read(own / "end.json")
        c.check(end["files"] == digests_of(own), "digest", f"files of {own.name}")
        part["ends"][own.name] = survey_launch.file_sha256(own / "end.json")
        part["seconds"] += end["seconds"] or 0
        part["codes"] += codes_of(own)
        if own.name != name:
            part["again"].append(dict(run=own.name, cause=c.read(own / "cause.json")["cause"]))
        elif end["end"] == "finished":
            digests = rows_of(own / "digests.jsonl")
    state = outcome(place / name) if place / name in starts else "again"
    if state == "error" and not part["codes"]:
        part["codes"] = ["broken_off"]
    return dict(part, due=state in ("again", "broken_off")), digests


def judge(folder, place, round_, sha256, unfinished):
    """Checks every file of a round and writes its receipt. Returns the exit code."""
    number, runs = round_["round"], round_["runs"]
    plays = [row for row in rows_of(folder / "PLAYS.jsonl")
             if row and (row["purpose"], row["round"]) == (round_["purpose"], number)]
    counted = Counter(row["run"] for row in plays)
    parts, digests = {}, {}
    for run in runs:
        parts[run["name"]], digests[run["name"]] = judge_run(place, run, counted[run["name"]])
    due = [name for name, part in parts.items() if part["due"]]
    c.check(unfinished or not due, "count", f"still due: {', '.join(due)}")

    errors = Counter(code for part in parts.values() for code in part["codes"])
    failed = {run["deal"] for run in runs if parts[run["name"]]["codes"]}
    for deal in {run["deal"] for run in runs if run["phase"] == "screen"}:
        one, both = digests[f"{deal}-one"], digests[f"{deal}-all"]
        if None not in (one, both) and one != both:
            errors["digests_differ"] += max(1, sum(a != b for a, b in zip(one, both)))
            failed.add(deal)
    result = "failed" if errors else "unfinished" if due else "passed"
    finished = {run["deal"]: run["count"] for run in runs if digests[run["name"]] is not None}
    receipt = dict(schema="cube_survey_crash_receipt/v1", purpose=round_["purpose"], round=number, round_sha256=sha256,
                   result=result, machine=round_["machine"], workers=round_["workers"],
                   source_commit=round_["source_commit"], executable_sha256=round_["executable_sha256"],
                   plays=sum(row["games"] for row in plays), different_games=sum(finished.values()),
                   errors=dict(errors), failed=sorted(failed), due=due,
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
        if options.command == "prepare":
            print(f"SHA256 {prepare(folder, options.plan)}")
            return 0
        with open_round(folder, options.round, options.sha256) as (place, round_):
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
