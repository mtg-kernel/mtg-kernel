"""Stands in for the survey program in the tests of `crash_check.py`.

The variable STAND_IN holds what it does, as Python statements that use the names below. The rows of
its games come from `survey_synth`, and all its cards are made up.
"""

import json
import os
import signal
import sys
import time
from pathlib import Path

import survey_synth as synth

PERMIT = Path(os.environ["CUBE_SURVEY_V2_PERMIT"])
ENTRY = sys.argv[1]


def load(ref):
    return json.loads((PERMIT.parent / ref["path"]).read_bytes())


permit = json.loads(PERMIT.read_bytes())
count = load(permit["deal"])["count"]
decks = [json.loads(row) for row in (PERMIT.parent / permit["decks"]["path"]).read_bytes().split(b"\n")]
run = PERMIT.parent / permit["out_dir"]
stop_file = PERMIT.parent.parent / "STOP"
pipes = [open(path, "wb", buffering=0) for path in os.environ["MTG_CUBE_CRASH_CHECK"].split(":")]


def say(text, end="\n"):
    print(text, end=end, flush=True)


def write(name, obj):
    (run / name).write_bytes(synth.dump(obj))


def change(name, **changes):
    write(name, json.loads((run / name).read_bytes()) | changes)


def fail(text):
    say(f"cube-crash-check: {text}")
    sys.exit(1)


def begin_run(difference=None):
    """The program's first two files. The test harness leaves its line open while the games are played."""
    say(f"\nrunning 1 test\ntest {ENTRY} ... ", end="")
    run.mkdir()
    write("started.json", dict(
        schema="cube_survey_started/v1", permit_sha256=os.environ["CUBE_SURVEY_V2_PERMIT_SHA256"],
        executable_sha256=permit["executable_sha256"], policy=permit["policy"],
        kernel_carddb_hash=load(permit["pool"])["kernel_carddb_hash"], inputs={}))
    if difference:
        fail(f"the given files differ: {difference}")
    write("start_checks.json", dict(
        schema="cube_survey_start_checks/v1", pool=load(permit["pool"]), pool_sha256=permit["pool"]["sha256"],
        decks_sha256=permit["decks"]["sha256"], games=count, difference=None))


def finish(**changes):
    """Its last two files, and what the test harness prints then."""
    write("timing.json", dict(schema="cube_survey_timing/v1", elapsed_ns=5, games=count,
                              workers=permit["workers"]) | changes)
    files = [dict(name=path.name, bytes=path.stat().st_size, sha256=synth.sha(path.read_bytes()))
             for path in sorted(run.iterdir())]
    write("finished.json", dict(schema="cube_survey_finished/v1", files=files))
    say("ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4113 filtered out; finished in 0.05s\n")


def hand_over(index, line):
    pipes[index % len(pipes)].write(line + b"\n")


def begin(index):
    hand_over(index, b"begin %d" % index)


def rows(index, kind="natural", edit=None):
    """The rows of one game. `edit` may change them before they get their digest."""
    game = synth.Run.__new__(synth.Run)
    game.names = {row["id"]: row["name"] for row in load(permit["pool"])["rows"]}
    game.a, game.b = list(game.names)[:2]
    game.games, game.stops, game.ledger = [], [], []
    game.game(index, decks[index % count]["episode"], kind, 4)
    if edit:
        edit(game)
    game.games[0]["ledger_sha256"] = synth.sha(synth.lines(game.ledger))
    return [word + b" " + synth.dump(row) for word, held in
            ((b"ledger", game.ledger), (b"stop", game.stops), (b"game", game.games)) for row in held]


def play(index, kind="natural", edit=None):
    begin(index)
    for line in rows(index, kind, edit):
        hand_over(index, line)


def play_all(kinds=()):
    """Every game of the deal. `kinds` has the ones that stop."""
    begin_run()
    for index in range(count):
        play(index, dict(kinds).get(index, "natural"))


def close_all():
    """Closes everything that the script can hear."""
    for pipe in pipes:
        pipe.close()
    os.close(1)
    os.close(2)


def wait():
    time.sleep(600)


def end_by(name):
    os.kill(os.getpid(), getattr(signal, name))
    wait()


if __name__ == "__main__":
    exec(os.environ["STAND_IN"])
