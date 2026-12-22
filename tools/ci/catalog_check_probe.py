"""Compare two pinned builds on the same hosted Linux runner."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

FEATURES = "eternal-fixtures,m5-driver-fixtures"
TESTS = {
    "catalog": "eternal_catalog_v1::playable_snapshot_decks_finish_and_replay_through_public_sessions",
    "bo3": "eternal_bo3_v1::playable_75_decks_play_best_of_three_with_random_sideboarding",
}
CUBE_GAMES = 64
CUBE_SEED = 20261119


def timed(command, cwd, capture=True):
    start = time.perf_counter()
    before = os.times()
    result = subprocess.run(command, cwd=cwd, stdout=subprocess.PIPE if capture else None, text=True)
    after = os.times()
    wall = time.perf_counter() - start
    if result.returncode:
        if capture:
            print(result.stdout)
        result.check_returncode()
    return (result.stdout, wall, after.children_user - before.children_user,
            after.children_system - before.children_system)


def build(workload, root, label):
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    if head != os.environ[label]:
        raise ValueError(f"unexpected {label} revision {head}")
    print(f"building {label} {head}")
    if workload == "cube":
        command = ["cargo", "build", "--release", "--locked", "-p", "mtg-kernel",
                   "--features", FEATURES, "--example", "cube_census_v1"]
        pattern = "examples/cube_census_v1"
    else:
        command = [sys.executable, "python/tools/run_rust_integration_tests.py", "eternal_integration",
                   "--features", FEATURES, "--list-only", "eternal-integration-tests.json"]
        pattern = "deps/eternal_integration-*"
    _, wall, user, system = timed(command, root, capture=False)
    print(f"build {label} wall={wall:.3f}s user={user:.3f}s system={system:.3f}s")
    binary, = [p for p in (root / "target/release").glob(pattern)
               if p.is_file() and os.access(p, os.X_OK)]
    return binary


def parse_test(workload, output):
    if "test result: ok. 1 passed; 0 failed; 0 ignored;" not in output:
        raise ValueError("expected one successful test")
    marker = f"---- {TESTS[workload]} stdout ----\n"
    _, found, rest = output.partition(marker)
    body, end, _ = rest.partition("\nsuccesses:\n")
    if not found or not end:
        raise ValueError("missing captured output")
    rows = [line for line in body.splitlines() if " seed=" in line]
    expected = {"catalog": 276, "bo3": 138}[workload]
    if len(rows) != expected:
        raise ValueError(f"expected {expected} result rows, got {len(rows)}")
    games = 0
    for row in rows:
        if workload == "catalog":
            digests = [row.split(" transcript_sha256=")[1].split()[0]]
        else:
            digests = json.loads(row.split(" transcripts=")[1])
            count = int(row.split(" games=")[1].split()[0])
            if not isinstance(digests, list) or len(digests) != count or not 2 <= count <= 3:
                raise ValueError(row)
        if not all(re.fullmatch("[0-9a-f]{64}", digest) for digest in digests):
            raise ValueError(row)
        games += len(digests)
    # Includes every result, action count, winner, transcript and summary line.
    return body.splitlines(), games


def cube(binary, root):
    # The example supports an action trace for one game per process.
    receipts = []
    wall = user = system = 0.0
    natural = 0
    for game in range(CUBE_GAMES):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp) / "game.jsonl"
            trace = Path(temp) / "actions.jsonl"
            command = [binary, "--mode", "jsonl40", "--workers", "1", "--games", "1",
                       "--seed", str(CUBE_SEED), "--first-game", str(game),
                       "--cube", "data/cube_v1/mtgo_vintage_cube_20261007.json",
                       "--gaps", "data/cube_v1/mtgo_vintage_cube_20261007_gaps.json",
                       "--out", out, "--trace", trace]
            summary, w, u, s = timed(command, root)
            wall += w
            user += u
            system += s
            row = json.loads(out.read_text())
            if row["game"] != game or row["end"]["end"] != "terminal":
                raise ValueError(row)
            natural += row["end"]["code"] == "natural_game_over"
            for key in ("seconds", "server_seconds", "client_seconds"):
                del row[key]
            actions = trace.read_bytes()
            if actions.count(b"\n") != row["decisions"] + 1:
                raise ValueError(f"incomplete trace for game {game}")
            row["trace_sha256"] = hashlib.sha256(actions).hexdigest()
            row["card_db_hash"] = json.loads(summary)["card_db_hash"]
            receipts.append(json.dumps(row, sort_keys=True))
    if not natural:
        raise ValueError("no natural games")
    print(f"cube seed={CUBE_SEED} attempts={CUBE_GAMES} natural={natural} "
          f"natural_games_per_cpu_second={natural / (user + system):.6f}")
    return receipts, natural, wall, user, system


def compare(expected, actual):
    if expected != actual:
        for i, (left, right) in enumerate(zip(expected, actual), 1):
            if left != right:
                raise ValueError(f"result line {i} differs\n{left}\n{right}")
        raise ValueError(f"result length differs: {len(expected)} vs {len(actual)}")


def main(workload, left, right):
    builds = {}
    for label, directory in [(left, "left"), (right, "right")]:
        root = Path(directory).resolve()
        builds[label] = root, build(workload, root, label)
    reference = None
    totals = {label: [0.0, 0.0, 0.0] for label in builds}
    for trial in range(1, 3):
        for label, (root, binary) in builds.items():
            if workload == "cube":
                lines, games, wall, user, system = cube(binary, root)
            else:
                output, wall, user, system = timed(
                    [binary, "--exact", TESTS[workload], "--show-output"], root / "mtg-kernel")
                lines, games = parse_test(workload, output)
            digest = hashlib.sha256("\n".join(lines).encode()).hexdigest()
            print(f"run={trial} version={label} wall={wall:.3f}s user={user:.3f}s "
                  f"system={system:.3f}s games={games} results_sha256={digest}")
            if reference is None:
                reference = lines
            compare(reference, lines)
            for i, seconds in enumerate((wall, user, user + system)):
                totals[label][i] += seconds
    print("All four runs have identical results and digests.")
    for i, measure in enumerate(("wall", "user", "cpu")):
        before, after = totals[left][i], totals[right][i]
        print(f"{measure} seconds {left}={before:.3f} {right}={after:.3f} "
              f"reduction={100 * (1 - after / before):.3f}%")
    if workload == "cube":
        for label, (_, _, cpu) in totals.items():
            print(f"{label} natural_games_per_cpu_second={2 * games / cpu:.6f}")


if __name__ == "__main__":
    main(*sys.argv[1:])
