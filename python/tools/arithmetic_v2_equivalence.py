"""Score a completed, separately authorized paired terminal qualification."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np

ARMS = ("sequential", "arithmetic_v2")
GAMES = 256 * 120
EVAL_PAIRS = 8192
REPLICATES = 10000
BOOTSTRAP_SEED = 153984
MARGIN = 0.02
HALF_POINTS = {"win": 2, "draw": 1, "loss": 0}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def check_digest(value):
    require(isinstance(value, str) and len(value) == 64 and
            all(c in "0123456789abcdef" for c in value), "invalid SHA-256")
    return value


def score(plan_path: Path, results_path: Path):
    plan_bytes = plan_path.read_bytes()
    plan = json.loads(plan_bytes)
    plan_hash = hashlib.sha256(plan_bytes).hexdigest()
    train_seeds = plan["training_seeds"]
    eval_seeds = plan["evaluation_seeds"]
    for seeds, count in [(train_seeds, 3), (eval_seeds, EVAL_PAIRS)]:
        require(len(seeds) == count and len(set(seeds)) == count and
                all(type(seed) is int and 0 <= seed < 2**64 for seed in seeds),
                "wrong or duplicated seeds in frozen plan")
    for field in ["parent_state", "parent_optimizer", "schedule", "deck_opponent_manifest", *ARMS]:
        check_digest(plan["pins"][field])
    require(plan["pins"][ARMS[0]] != plan["pins"][ARMS[1]], "recipe pins must differ")
    arm_index = {arm: i for i, arm in enumerate(ARMS)}
    train_index = {seed: i for i, seed in enumerate(train_seeds)}
    eval_index = {seed: i for i, seed in enumerate(eval_seeds)}
    scores = np.full((3, EVAL_PAIRS, 2, 2), -1, dtype=np.int8)
    checkpoints = {}
    result_hash = hashlib.sha256()
    with results_path.open("rb") as results:
        for line in results:
            result_hash.update(line)
            if not line.strip():
                continue
            row = json.loads(line)
            require(row["plan_sha256"] == plan_hash, "result names another frozen plan")
            arm = row["arm"]
            require(row["recipe_sha256"] == plan["pins"][arm], "result names another recipe")
            a, t = arm_index[arm], train_index[row["training_seed"]]
            require(row["updates"] == 256 and row["committed_training_games"] == GAMES,
                    "terminal mark or equal-games dose differs")
            checkpoint = check_digest(row["checkpoint_sha256"])
            require(checkpoints.setdefault((a, t), checkpoint) == checkpoint,
                    "checkpoint changed within an arm and training seed")
            e = eval_index[row["evaluation_seed"]]
            seat = row["learner_seat"]
            require(type(seat) is int and seat in (0, 1), "invalid learner seat")
            require(scores[t, e, seat, a] == -1, "duplicate game")
            scores[t, e, seat, a] = HALF_POINTS[row["learner_result"]]
    require(np.all(scores >= 0), "missing arm, seat, or evaluation pair")
    # Each paired difference is in quarter-point units after averaging seats.
    delta = (scores[:, :, :, 1] - scores[:, :, :, 0]).sum(axis=2)
    categories = np.arange(-4, 5)
    probabilities = [np.bincount(row + 4, minlength=9) / EVAL_PAIRS for row in delta]
    rng = np.random.Generator(np.random.PCG64(BOOTSTRAP_SEED))
    seeds = rng.integers(0, 3, size=(REPLICATES, 3))
    totals = np.zeros((REPLICATES, 3), dtype=np.int64)
    for i, probabilities_for_seed in enumerate(probabilities):
        mask = seeds == i
        # Sampling counts is identical in distribution to drawing whole
        # matched evaluation pairs with replacement within each selected seed.
        draws = rng.multinomial(EVAL_PAIRS, probabilities_for_seed, size=int(mask.sum()))
        totals[mask] = draws @ categories
    means = totals.sum(axis=1) / (3 * EVAL_PAIRS * 4)
    lower, upper = np.quantile(means, [0.05, 0.95], method="inverted_cdf").tolist()
    return {
        "plan_sha256": plan_hash, "results_sha256": result_hash.hexdigest(),
        "training_games_per_arm_per_seed": GAMES,
        "evaluation_games_per_arm_per_seed": EVAL_PAIRS * 2,
        "score_difference_by_training_seed": dict(zip(train_seeds, (delta.mean(axis=1) / 4).tolist())),
        "score_difference": float(delta.mean() / 4),
        "paired_90_percent_interval": [lower, upper], "margin": MARGIN,
        "equivalent": lower > -MARGIN and upper < MARGIN,
        "replicates": REPLICATES, "bootstrap_seed": BOOTSTRAP_SEED,
        "numpy_version": np.__version__,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frozen_plan", type=Path)
    parser.add_argument("terminal_results_jsonl", type=Path)
    args = parser.parse_args()
    print(json.dumps(score(args.frozen_plan, args.terminal_results_jsonl), indent=2))
