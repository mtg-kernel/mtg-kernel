"""Hosted paired CPU probe. Run in the package directory on a fresh runner."""

import hashlib
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

RESULTS = Path("results")
PERIOD_NS = 12_500_000
TESTS = {
    "catalog": "eternal_catalog_v1::playable_snapshot_decks_finish_and_replay_through_public_sessions",
    "bo3": "eternal_bo3_v1::playable_75_decks_play_best_of_three_with_random_sideboarding",
}
# Earlier single-worker costs were about 0.82 and 18.8 seconds per game.
# Eighteen actor games cover all ordered pairs with each starting seat.
GAMES = {"jsonl40": 360, "actor60": 18}
TIMING = {
    "seconds", "server_seconds", "client_seconds", "encode_seconds",
    "input_seconds", "forward_seconds", "apply_seconds",
}


def workload(case, arm):
    if case in TESTS:
        return ["./eternal_integration", "--exact", TESTS[case], "--show-output"]
    command = [
        "./cube_census_v1", "--mode", case, "--workers", "1",
        "--seed", "20261119", "--first-game", "0", "--games", str(GAMES[case]),
        "--cube", "../data/cube_v1/mtgo_vintage_cube_20261007.json",
        "--gaps", "../data/cube_v1/mtgo_vintage_cube_20261007_gaps.json",
        "--out", f"results/{arm}.jsonl",
    ]
    if case == "actor60":
        command.extend(["--snapshot", "../data/eternal_v1/meta_snapshot_mtggoldfish_20261026.json"])
    return command


def test_records(case, output):
    # Keep all captured output, including action counts and aggregate checks.
    # Libtest's duration and slow-test notices are outside this section.
    marker = f"---- {TESTS[case]} stdout ----\n"
    body, separator, footer = output.partition(marker)[2].partition("\nsuccesses:\n")
    if not separator or "test result: ok. 1 passed;" not in footer:
        raise ValueError(f"missing successful {case} test")
    rows = body.splitlines()
    if case == "catalog":
        games = sum(" transcript_sha256=" in line for line in rows)
        if games != 276:
            raise ValueError(f"expected 276 catalog games, got {games}")
    else:
        matches = [line for line in rows if " transcripts=" in line]
        if len(matches) != 138:
            raise ValueError(f"expected 138 matches, got {len(matches)}")
        games = sum(int(re.search(r" games=([23]) ", line)[1]) for line in matches)
    # Count each game once, CPU includes the mandatory internal replay.
    return rows, games


def census_records(case, lines):
    rows = []
    ends = Counter()
    for index, line in enumerate(lines):
        row = json.loads(line)
        if (row["mode"], row["game"], row["worker"]) != (case, index, 0):
            raise ValueError(f"unexpected census record at index {index}")
        end = row["end"]
        ends[end.get("code", end["end"])] += 1
        for key in TIMING:
            row.pop(key, None)
        rows.append(json.dumps(row, sort_keys=True))
    if len(rows) != GAMES[case] or not ends["natural_game_over"]:
        raise ValueError(f"incomplete or empty workload: {len(rows)} records, {ends}")
    print("Census ends:", dict(ends))
    return rows, len(rows)


def measure(case, arm):
    # GNU time inside perf excludes the recorder's CPU from both rates.
    timing = RESULTS / f"{arm}-time.txt"
    command = ["time", "-o", str(timing), "-f", "%e %U %S", *workload(case, arm)]
    if arm == "profile":
        command = [
            "perf", "record", "-e", "cpu-clock:u", "-c", str(PERIOD_NS),
            "--call-graph", "fp", "-o", "perf.data", "--", *command,
        ]
    output = RESULTS / f"{arm}.txt"
    print(command, flush=True)
    with output.open("x") as log:
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    if case in TESTS:
        rows, games = test_records(case, output.read_text())
    else:
        with (RESULTS / f"{arm}.jsonl").open() as receipts:
            rows, games = census_records(case, receipts)
    wall, user, system = map(float, timing.read_text().split())
    cpu = user + system
    # Census counts all receipts, including non-natural ends.
    plays = 2 * games if case in TESTS else games
    summary = (
        f"{case} {arm} games={games} wall={wall} user={user} system={system} "
        f"games_per_cpu_second={games / cpu:.8f} "
        f"plays_including_replays_per_cpu_second={plays / cpu:.8f}"
    )
    print(summary, flush=True)
    with (RESULTS / "rates.txt").open("a") as report:
        print(summary, file=report)
    return rows


def compare(control, profile):
    for index, (left, right) in enumerate(zip(control, profile, strict=True)):
        if left != right:
            raise ValueError(f"records differ at index {index}, see control and profile artifacts")
    print("Ordered records match after excluding timings")


def parse_stacks(lines):
    # perf script emits leaf first, then a blank line between samples.
    frame = re.compile(r"^\s*[\da-fA-F]+\s+(.+)\s+\(([^()]+)\)\s*$")
    stacks = Counter()
    stack = []
    for line in lines:
        if match := frame.match(line):
            symbol = re.sub(r"\+0x[0-9a-fA-F]+$", "", match[1])
            module = match[2].rsplit("/", 1)[-1]
            stack.append(sys.intern(f"{symbol} ({module})"))
        elif not line.strip() and stack:
            stacks[tuple(stack)] += 1
            stack.clear()
    if stack:
        stacks[tuple(stack)] += 1
    if not any(len(s) > 1 and any("mtg_kernel" in f for f in s) for s in stacks):
        raise ValueError("no symbolized engine call stacks")
    return stacks


def summarize(stacks):
    # Keep every distinct path for disjoint attribution and partial-stack checks.
    own = Counter()
    inclusive = Counter()
    with (RESULTS / "stacks.jsonl").open("x") as out:
        for frames, hits in stacks.most_common():
            own[frames[0]] += hits
            for symbol in set(frames):
                inclusive[symbol] += hits
            print(json.dumps(dict(count=hits, leaf_first=frames)), file=out)
    total = stacks.total()
    with (RESULTS / "functions.jsonl").open("x") as out:
        for symbol, hits in inclusive.most_common():
            print(json.dumps(dict(function=symbol, own=own[symbol], inclusive=hits,
                                  samples=total, period_ns=PERIOD_NS)), file=out)
    print(total, "samples in", len(stacks), "distinct stacks")


if __name__ == "__main__":
    case = sys.argv[1]
    if case == "stacks":
        summarize(parse_stacks(sys.stdin))
    else:
        binary = Path(workload(case, "control")[0])
        with binary.open("rb") as program, (RESULTS / "host.txt").open("a") as host:
            print(hashlib.file_digest(program, "sha256").hexdigest(), binary, file=host)
        compare(measure(case, "control"), measure(case, "profile"))
