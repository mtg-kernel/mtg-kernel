"""Propose the RL 06 schedule or summarize one paired opponent panel offline.

With no input, print a small, unapproved design. This tool has no launcher,
checkpoint reader, device access or holdout inputs. The optional input is a
JSON object containing the exported records of two arms per training seed.
Run the two budgets and three opponents separately. See
docs/research/paper_paired_ppo_design_v1.md for the scope and input contract.
"""

from __future__ import annotations

import argparse
from collections import Counter
from fractions import Fraction
from hashlib import sha256
from itertools import product
import json
from math import comb
from pathlib import Path
import re


ROOT = Path(__file__).resolve().parents[2]
POOL_SHA = "68e7602f3a4df6217119406973954630800c358a10fca9f28e6cf9f20fd3b851"
CARDS_SHA = "ef738001c373076039f211582f5fd07b11903788e70641ec7e23c84ba4f69b14"
ARMS = ("net8", "entities")
OPPONENTS = ("basilisk2", "basilisk1", "g115")
N = 6
REPEATS = 12
BLOCKS = 50
GAMES = 1620
HOUR_MS = 3_600_000
TIME_MS = 4 * HOUR_MS
LIMIT_MS = 10 * HOUR_MS
HALF_POINTS = {"loss": 0, "draw": 1, "win": 2}
IDENTITIES = ("panel_sha256", "protocol_sha256", "opponent_sha256", "allocation_sha256")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def canonical(x):
    return json.dumps(x, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def seed(*parts):
    data = canonical(["kernel-paper-rl06-draft-v1", *parts]).encode()
    # Preserve every bit in readers that parse JSON numbers as doubles.
    return int.from_bytes(sha256(data).digest()[:8], "big") >> 11


def schedule():
    pool = (ROOT / "data/runtime_decks_v1.json").read_bytes()
    cards = (ROOT / "data/cards_v1.json").read_bytes()
    require(sha256(pool).hexdigest() == POOL_SHA and sha256(cards).hexdigest() == CARDS_SHA,
            "the Pauper inputs differ from the proposed design")
    decks = [d["id"] for d in json.loads(pool)["decks"]]
    return {
        "schema": "kernel-paper-rl06-draft/v1", "approved": False,
        "arms": list(ARMS), "opponents": list(OPPONENTS), "training_seeds": [seed("train", i) for i in range(N)],
        "scaling_seeds": [seed("scale", i) for i in range(N)],
        "pool_sha256": POOL_SHA, "cards_sha256": CARDS_SHA, "decks": decks,
        "blocks": BLOCKS, "games_per_block": GAMES, "paired_deals_per_matchup": REPEATS,
        "time_checkpoint_ms": TIME_MS, "max_training_ms_per_arm": LIMIT_MS,
        "panel_sha256": {opp: sha256(canonical(list(panel(decks, opp))).encode()).hexdigest() for opp in OPPONENTS},
        "primary": {"budget": "games", "opponent": OPPONENTS[0]},
    }


def panel(decks, opponent):
    for a, b, i in product(decks, decks, range(REPEATS)):
        deal = seed("development", opponent, a, b, i)
        for seat in ("p0", "p1"):
            yield a, b, deal, seat


def ratio(n, d):
    f = Fraction(n, d)
    return [f.numerator, f.denominator]


def summarize(deltas, games_per_seed):
    """Equal weight per independent training pair. Units are half-points."""
    require(len(deltas) == N and games_per_seed > 0, "requires six complete pairs")
    scale = 2 * games_per_seed * N
    pos, neg = sum(d > 0 for d in deltas), sum(d < 0 for d in deltas)
    k = pos + neg
    tail = sum(comb(k, i) for i in range(min(pos, neg) + 1))
    # Enumerate all 6^6 ordered paired resamples, preserving their multiplicities.
    totals = sorted(map(sum, product(deltas, repeat=N)))
    low = (len(totals) - 1) // 40
    return {
        "mean_score_delta": ratio(sum(deltas), scale),
        "bootstrap95": [ratio(totals[low], scale), ratio(totals[-low - 1], scale)],
        "resamples": len(totals), "better": pos, "worse": neg, "tied": N - k,
        "two_sided_sign_p": ratio(min(2**k, 2 * tail), 2**k),
    }


def checkpoint(publications, budget):
    """Choose only from a complete ordered publication history. Charge elapsed wall time."""
    require(budget in ("games", "time"), "unknown budget")
    require(len(publications) == BLOCKS, "missing training blocks")
    selected, previous = None, 0
    for i, row in enumerate(publications, 1):
        elapsed = row["elapsed_ms"]
        require(type(elapsed) is int and previous < elapsed <= LIMIT_MS, "invalid or over-budget time")
        require(type(row["block"]) is int and row["block"] == i
                and type(row["games"]) is int and row["games"] == i * GAMES, "wrong block or games")
        check_hash(row["checkpoint"])
        if budget == "games" or elapsed <= TIME_MS:
            selected = row
        previous = elapsed
    require(selected is not None, "no checkpoint at the time budget")
    return {field: selected[field] for field in ("block", "games", "elapsed_ms", "checkpoint")}


def check_hash(x):
    require(isinstance(x, str) and re.fullmatch("[a-f0-9]{64}", x), "expected a SHA-256 digest")


def score(rows, expected):
    """No selective deletion of draws, missing seats or non-natural outcomes."""
    by_key = {}
    for game in rows:
        key = (game["learner_deck"], game["opponent_deck"], game["deal_seed"], game["seat"])
        require(type(key[2]) is int and key not in by_key, "duplicate or invalid case")
        require(game["ending"] == "natural" and game["outcome"] in HALF_POINTS, "ineligible ending")
        check_hash(game["deal_sha256"])
        by_key[key] = (game["deal_sha256"], HALF_POINTS[game["outcome"]])
    require(by_key.keys() == expected, "panel differs from the scheduled cases")
    # Hash the deal in learner/opponent order, before assigning starting seat.
    for a, b, deal, seat in expected:
        if seat == "p0":
            require(by_key[a, b, deal, seat][0] == by_key[a, b, deal, "p1"][0],
                    "seat swap changed the deal")
    return by_key


def analyze(data):
    plan = schedule()
    budget, opponent = data["budget"], data["opponent"]
    require(budget in ("time", "games") and opponent in OPPONENTS, "unknown panel")
    require(data["panel_sha256"] == plan["panel_sha256"][opponent], "panel schedule differs")
    for field in IDENTITIES:
        check_hash(data[field])
    expected = set(panel(plan["decks"], opponent))
    runs, failures = {}, []
    for run in data["runs"]:
        key = (run["training_seed"], run["arm"])
        require(type(key[0]) is int and key[0] in plan["training_seeds"] and key[1] in ARMS
                and key not in runs, "unknown or duplicate training run")
        runs[key] = run
        require(run["status"] in ("complete", "failed", "stopped", "void"), "unknown run status")
        if run["status"] != "complete":
            failures.append([*key, run["status"]])
    missing = sorted(set(product(plan["training_seeds"], ARMS)) - runs.keys())
    header = {k: data[k] for k in ("budget", "opponent", *IDENTITIES)}
    if failures or missing:
        return {**header, "status": "incomplete", "failed": sorted(failures), "missing": missing}

    observations, deltas = [], []
    reference_deals = None
    training_schedules = set()
    for training_seed in plan["training_seeds"]:
        selections, scores = {}, {}
        training_schedule = runs[training_seed, "net8"]["training_schedule_sha256"]
        check_hash(training_schedule)
        require(training_schedule not in training_schedules, "training schedule reused across seeds")
        training_schedules.add(training_schedule)
        for arm in ARMS:
            run = runs[(training_seed, arm)]
            require(all(run[k] == data[k] for k in IDENTITIES), "run identity differs")
            require(run["training_schedule_sha256"] == training_schedule, "unpaired training cases")
            selected = checkpoint(run["publications"], budget)
            require(selected["checkpoint"] == run["evaluated_checkpoint"], "wrong evaluated checkpoint")
            selections[arm] = selected
            scores[arm] = score(run["games"], expected)
            deals = {k: v[0] for k, v in scores[arm].items()}
            if reference_deals is None:
                reference_deals = deals
            require(reference_deals == deals, "initial deals differ")
        matchups = []
        total = 0
        for a, b in product(plan["decks"], repeat=2):
            counts = {}
            for arm in ARMS:
                counts[arm] = {}
                for seat in ("p0", "p1"):
                    results = Counter(scores[arm][a, b, seed("development", opponent, a, b, i), seat][1]
                                      for i in range(REPEATS))
                    counts[arm][seat] = {label: results[n] for label, n in HALF_POINTS.items()}
            points = {arm: sum(2 * c["win"] + c["draw"] for c in counts[arm].values()) for arm in ARMS}
            delta = points["entities"] - points["net8"]
            matchups.append({"learner_deck": a, "opponent_deck": b,
                             "by_seat": counts, "delta_half_points": delta})
            total += delta
        observations.append({"training_seed": training_seed, "training_schedule_sha256": training_schedule,
                             "selected": selections,
                             "delta_half_points": total, "matchups": matchups})
        deltas.append(total)
    histories = [[s, a, runs[s, a]["training_schedule_sha256"], runs[s, a]["publications"]]
                 for s, a in product(plan["training_seeds"], ARMS)]
    return {**header, "status": "complete", "primary": (budget, opponent) == ("games", OPPONENTS[0]),
            "histories_sha256": sha256(canonical(histories).encode()).hexdigest(),
            "games_per_arm_per_seed": len(expected), "pairs": observations,
            "summary": summarize(deltas, len(expected))}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("panel", type=Path, nargs="?")
    args = parser.parse_args(argv)
    try:
        result = schedule() if args.panel is None else analyze(json.loads(args.panel.read_bytes()))
    except (ValueError, OSError, KeyError, TypeError) as exc:
        parser.error(str(exc))
    print(canonical(result))
    return int(result.get("status") == "incomplete")


if __name__ == "__main__":
    raise SystemExit(main())
