"""Print the RL 06 rerun design, validate one export or analyze all six offline.

The design confers no execution or spending authority. This tool has no launcher,
checkpoint reader, device access or holdout inputs. The optional input is a
JSON object containing the exported records of two arms per training seed.
Run the two budgets and three opponents separately. See
docs/research/paper_paired_ppo_design_v1.md for the scope and input contract.
"""

from __future__ import annotations

import argparse
from collections import Counter
from fractions import Fraction
from functools import lru_cache
from hashlib import sha256
from itertools import product
import json
from math import comb
from pathlib import Path
import re


ROOT = Path(__file__).resolve().parents[2]
POOL_SHA = "68e7602f3a4df6217119406973954630800c358a10fca9f28e6cf9f20fd3b851"
CARDS_SHA = "ef738001c373076039f211582f5fd07b11903788e70641ec7e23c84ba4f69b14"
REGISTRATIONS_SHA = "095d66eef513caec81585d554cbd49304d1f5b1daf2e7ea969c5b5c982933104"
# Reproduced independently from the registered mainboards and the Environment V2
# shuffle in test_paper_paired_ppo_v1. Require actual post-deal receipts in exports.
DEVELOPMENT_DEALS_SHA = "462aa796a243c7c4971cd010cfecce737df8ff1becee7c5d388188f3688aa539"
# The historical xsources command only seeds the entity learner. Its fixed
# net-8 fixture is a useful control, never a seed-specific starting learner.
FIXED_NET8_SHA = "1f3db2782b8e76405a929f5b3974011c2bddbf9d3aee3b2ea4fa99a6cf5264c1"
# The Python fixed initializer can round the 64-wide bias interpolation
# once. Its bytes differ from the Rust table above, but it also ignores the seed.
FIXED_NET8_SINGLE_ROUND_SHA = "19490c30801ec090f575d17209d0ccb7ff10f1a88c8632b37b2214f8cf462304"
FIXED_NET8_DIGESTS = (FIXED_NET8_SHA, FIXED_NET8_SINGLE_ROUND_SHA)
PRIOR_INPUTS = {
    "g115": "88c0b997708c2b5156b44f3940ad9d5d682f78ac24d346978bb3c9f34c59e8d1",
    "basilisk1": "8a52be51b92d9f7bbca211c5f0a20c7f291c1c78a74f1dd83fb71c1cb27c8837",
    "basilisk2": "a4d9838498dfd9e9be9a2ff166fd3efe40b16787a49d2093518764fb0d6344ab",
}
# Expected checkpoint bytes for the v34 target, independent of the policy
# configuration. See paper_ppo_bindings_v1.py for the offline reconstruction.
REBOUND = {
    "g115": "27931d5034af020020422995be056bf8716cbeced921d20333bd6b41433936a1",
    "basilisk1": "fe965343388688adce5a011f1dc01bb751620a248f679181cacdbfba40f85131",
    "basilisk2": "f507446b6e484688c092d79f82b994953ca7eabc552d74f8245b8c0dc7e502b8",
}
ARMS = ("net8", "entities")
OPPONENTS = ("basilisk2", "basilisk1", "g115")
N = 9
THRESHOLD = 8
REPEATS = 12
BLOCKS = 50
GAMES = 1620
HOUR_MS = 3_600_000
TIME_MS = 4 * HOUR_MS
LIMIT_MS = 10 * HOUR_MS
TOTAL_MS = N * (2 * LIMIT_MS + 6 * HOUR_MS)
HALF_POINTS = {"loss": 0, "draw": 1, "win": 2}
IDENTITIES = ("panel_sha256", "protocol_sha256", "opponent_sha256",
              "opponent_checkpoint_sha256", "allocation_sha256")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def canonical(x):
    return json.dumps(x, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def seed(*parts):
    # Keep the seed namespace of the independently reviewed proposal.
    data = canonical(["kernel-paper-rl06-draft-v1", *parts]).encode()
    # Preserve every bit in readers that parse JSON numbers as doubles.
    return int.from_bytes(sha256(data).digest()[:8], "big") >> 11


TRAINING_SEEDS = tuple(seed("train", i) for i in range(N))


def shuffle_seeds(training_seed, block):
    """Use the same two streams for the paired arms, regardless of Adam step."""
    require(type(training_seed) is int and training_seed in TRAINING_SEEDS, "unknown training seed")
    require(type(block) is int and 1 <= block <= BLOCKS, "wrong optimizer block")
    return [seed("ppo_minibatch", training_seed, block, epoch) for epoch in (0, 1)]


def dropout_seed(training_seed):
    require(type(training_seed) is int and training_seed in TRAINING_SEEDS, "unknown training seed")
    return seed("entity_leaf_dropout", training_seed)


def training_block(training_seed, block):
    """One entry per deal. Always play learner p0 then p1. Deck indices are zero based."""
    require(1 <= block <= BLOCKS, "bad training block")
    ordered = []
    for a, b, repeat in product(range(9), range(9), range(10)):
        key = (training_seed, block, a, b, repeat)
        opponent = "current" if repeat < 3 else "previous" if repeat < 8 else "g115"
        case = (a, b, seed("training_deal", *key), (a + b + repeat) % 2, opponent)
        ordered.append((seed("order", *key), case))
    return [case for _, case in sorted(ordered)]


@lru_cache(maxsize=9)
def training_identity(training_seed):
    digest = sha256()
    for block in range(1, BLOCKS + 1):
        digest.update(canonical(training_block(training_seed, block)).encode() + b"\n")
    return digest.hexdigest()


def schedule():
    pool = (ROOT / "data/runtime_decks_v1.json").read_bytes()
    cards = (ROOT / "data/cards_v1.json").read_bytes()
    registration = (ROOT / "docs/research/sideboard_plan_inputs_2026-09/registered_nine_75s.json").read_bytes()
    require(sha256(pool).hexdigest() == POOL_SHA and sha256(cards).hexdigest() == CARDS_SHA
            and sha256(registration).hexdigest() == REGISTRATIONS_SHA,
            "the Pauper inputs differ from the proposed design")
    registered = json.loads(registration)["decks"]
    runtime = sorted(json.loads(pool)["decks"], key=lambda d: d["canonical_pool_order"])
    decks = [d["id"] for d in runtime]
    require(len(decks) == 9 and set(decks) == registered.keys(), "registration differs")
    for deck in runtime:
        row = registered[deck["id"]]
        main = Counter(c["name"] for c in deck["materialized_mainboard"])
        require(main == row["main"] and main.total() == 60 and sum(row["side"].values()) == 15,
                "registered deck differs")
    seeds = list(TRAINING_SEEDS)
    return {
        "schema": "kernel-paper-rl06-rerun/v1", "decision": "design_only",
        "label": "rerun under declared settings", "launch_authorized": False,
        "spending_authorized": False, "holdout_exposure_authorized": False,
        "required_directional_wins": THRESHOLD,
        "require_all_training_before_panel": True, "search_transitions": 0,
        "arms": list(ARMS), "opponents": list(OPPONENTS), "training_seeds": seeds,
        "serial_order": [[s, a] for i, s in enumerate(seeds) for a in (ARMS[::-1] if i % 2 else ARMS)],
        "training_schedule_sha256": [training_identity(s) for s in seeds],
        "scaling_seeds": [seed("scale", i) for i in range(N)],
        "pool_sha256": POOL_SHA, "cards_sha256": CARDS_SHA, "decks": decks,
        "registrations_sha256": REGISTRATIONS_SHA, "before_rebinding": dict(PRIOR_INPUTS),
        "blocks": BLOCKS, "games_per_block": GAMES, "paired_deals_per_matchup": REPEATS,
        "time_checkpoint_ms": TIME_MS, "max_attempt_ms": LIMIT_MS, "max_total_device_ms": TOTAL_MS,
        "max_physical_decisions": 100000, "max_policy_steps": 200000, "max_void_restarts_per_run": 1,
        "panel_sha256": {opp: sha256(canonical([opp, list(panel(decks))]).encode()).hexdigest()
                         for opp in OPPONENTS},
        "primary": {"budget": "games", "opponent": OPPONENTS[0]},
    }


def panel(decks):
    for ai, bi, i in product(range(len(decks)), range(len(decks)), range(REPEATS)):
        a, b = decks[ai], decks[bi]
        # One development deal panel reused across opponents and both budgets.
        deal = seed("development", a, b, i)
        for seat in ("p0", "p1"):
            yield a, b, deal, seat, f"p{(i + ai + bi) % 2}"


def ratio(n, d):
    f = Fraction(n, d)
    return [f.numerator, f.denominator]


def percentiles(deltas):
    """Convolve integer counts, preserving every ordered resample's multiplicity."""
    counts = Counter({0: 1})
    for _ in deltas:
        combined = Counter()
        for total, count in counts.items():
            for value in deltas:
                combined[total + value] += count
        counts = combined
    size = len(deltas) ** len(deltas)
    require(sum(counts.values()) == size, "incomplete resampling distribution")
    trim = (size - 1) // 40
    bounds = []
    for reverse in (False, True):
        rank = trim
        for value in sorted(counts, reverse=reverse):
            rank -= counts[value]
            if rank < 0:
                bounds.append(value)
                break
    return bounds


def summarize(deltas, games_per_seed, primary):
    """Equal weight per independent training pair. Units are half-points."""
    require(len(deltas) == N and games_per_seed > 0, "requires every planned training pair")
    scale = 2 * games_per_seed * N
    pos, neg = sum(d > 0 for d in deltas), sum(d < 0 for d in deltas)
    summary = {
        "mean_score_delta": ratio(sum(deltas), scale),
        "seed_resample_percentiles_025_975": [ratio(x, scale) for x in percentiles(deltas)],
        "resamples": N**N, "better": pos, "worse": neg, "tied": N - pos - neg,
    }
    if primary:
        k = pos + neg
        tail = sum(comb(k, i) for i in range(min(pos, neg) + 1))
        summary["two_sided_sign_p"] = ratio(min(2**k, 2 * tail), 2**k)
        summary["direction"] = ("support" if pos >= THRESHOLD else
                                "reversed" if neg >= THRESHOLD else "inconclusive")
        # Eight narrow wins can still be outweighed by one large loss.
        summary["meets_scaling_score_condition"] = pos >= THRESHOLD and sum(deltas) > 0
    return summary


class Stopped(ValueError):
    """Validly recorded interruption. No panel statistic may be produced."""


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
    if selected is None:
        raise Stopped("no checkpoint at the time budget")
    return {field: selected[field] for field in ("block", "games", "elapsed_ms", "checkpoint")}


def check_hash(x):
    require(isinstance(x, str) and re.fullmatch("[a-f0-9]{64}", x), "expected a SHA-256 digest")


def check_optimizer(run, orders, first_streams):
    """Reconcile the trusted server's measured order and stream receipts."""
    training_seed = run["training_seed"]
    step, last_rng = 0, None
    for block, row in enumerate(run["publications"], 1):
        item = row["optimizer"]
        n = item["decisions"]
        require(type(n) is int and n > 0, "invalid optimizer decision count")
        step += 2 * ((n + 63) // 64)
        require(type(item["adam_step"]) is int and item["adam_step"] == step,
                "wrong cumulative minibatch count")
        require(item["shuffle_seeds"] == shuffle_seeds(training_seed, block)
                and all(type(s) is int for s in item["shuffle_seeds"]), "wrong shuffle seeds")
        digest = item["orders_sha256"]
        check_hash(digest)
        # The same shuffle seed need not give the same order at different widths.
        key = training_seed, block, n
        require(orders.setdefault(key, digest) == digest, "paired decision orders differ")
        if run["arm"] == "entities":
            require(type(item["dropout_seed"]) is int
                    and item["dropout_seed"] == dropout_seed(training_seed), "wrong dropout seed")
            before, after = item["rng_before_sha256"], item["rng_after_sha256"]
            check_hash(before)
            check_hash(after)
            require(before != after and (last_rng is None or last_rng == before),
                    "interrupted entity generator stream")
            if block == 1:
                require(before not in first_streams, "reused initial entity stream")
                first_streams.add(before)
            last_rng = after
        else:
            require(not {"dropout_seed", "rng_before_sha256", "rng_after_sha256"}.intersection(item),
                    "net-8 has no dropout stream")


def starting_parameters(rows):
    """Check actual learner weights in schedule order, independently of file metadata."""
    order = list(map(tuple, schedule()["serial_order"]))
    starts = {}
    for row in rows:
        key = row["training_seed"], row["arm"]
        require(type(key[0]) is int and key in order and key not in starts,
                "unknown or duplicate starting learner")
        require(type(row["initialization_seed"]) is int and row["initialization_seed"] == key[0],
                "wrong initialization seed")
        if key[1] == "entities":
            require(type(row["entity_embedding_seed"]) is int and row["entity_embedding_seed"] == key[0],
                    "wrong entity embedding seed")
        else:
            require("entity_embedding_seed" not in row, "unexpected entity embedding seed")
        check_hash(row["initial_parameters_sha256"])
        require(row["regenerated_parameters_sha256"] == row["initial_parameters_sha256"],
                "loaded parameters differ from regenerated start")
        require(row["initial_parameters_sha256"] not in FIXED_NET8_DIGESTS, "fixed net-8 fixture")
        starts[key] = row["initial_parameters_sha256"]
    require(len(starts) == len(order), "missing starting learner")
    require(len(set(starts.values())) == len(starts), "reused starting parameters")
    return [[*key, starts[key]] for key in order]


def score(rows, expected, checkpoint_sha256, header):
    """No selective deletion of draws, missing seats or non-natural outcomes."""
    by_key = {}
    for game in rows:
        key = (game["learner_deck"], game["opponent_deck"], game["deal_seed"], game["seat"])
        require(type(key[2]) is int and key not in by_key and key in expected, "duplicate or invalid case")
        require(game["starting_player"] == expected[key], "wrong starting seat")
        require(game["checkpoint_sha256"] == checkpoint_sha256
                and game["opponent_sha256"] == header["opponent_sha256"]
                and game["opponent_checkpoint_sha256"] == header["opponent_checkpoint_sha256"],
                "game identity differs")
        if game["ending"] in ("turn_cap", "decision_cap", "policy_cap", "forfeit", "timeout", "halt"):
            raise Stopped(f"non-natural ending at {key}: {game['ending']}")
        require(game["ending"] == "natural" and game["outcome"] in HALF_POINTS, "unknown ending or outcome")
        check_hash(game["deal_sha256"])
        by_key[key] = (game["deal_sha256"], HALF_POINTS[game["outcome"]])
    if len(by_key) != len(expected):
        raise Stopped(f"missing {len(expected) - len(by_key)} scheduled games")
    return by_key


def attempts(run, index):
    """Charge void attempts too. The harness classifies interruptions when they occur."""
    require(type(run["ordinal"]) is int and run["ordinal"] == index, "wrong serial order")
    history = run["attempts"]
    require(1 <= len(history) <= 2 and history[-1]["status"] == run["status"], "wrong attempt record")
    if len(history) == 2:
        require(history[0]["status"] == "void", "restart after non-void attempt")
    for attempt in history:
        require(type(attempt["elapsed_ms"]) is int and attempt["elapsed_ms"] > 0, "invalid elapsed time")
        check_hash(attempt["receipt_sha256"])
        if attempt["status"] == "void":
            require(attempt["reason"] == "environmental", "unauthorized void classification")
    if run["status"] == "complete":
        require(len(run["publications"]) == BLOCKS and
                history[-1]["elapsed_ms"] >= run["publications"][-1]["elapsed_ms"], "unbilled publication")
    return [{k: attempt[k] for k in ("elapsed_ms", "receipt_sha256", "status", "reason") if k in attempt}
            for attempt in history]


def analyze(data):
    plan = schedule()
    budget, opponent = data["budget"], data["opponent"]
    require(budget in ("time", "games") and opponent in OPPONENTS, "unknown panel")
    require(data["panel_sha256"] == plan["panel_sha256"][opponent], "panel schedule differs")
    require(data["opponent_checkpoint_sha256"] == REBOUND[opponent], "unexpected opponent checkpoint")
    for field in IDENTITIES:
        check_hash(data[field])
    expected = {(a, b, d, seat): first for a, b, d, seat, first in panel(plan["decks"])}
    runs, failures, ledger = {}, [], {}
    costs = {k: data[k] for k in ("preflight_ms", "evaluation_ms", "replay_ms")}
    require(all(type(x) is int and x >= 0 for x in costs.values()), "invalid study costs")
    order = list(map(tuple, plan["serial_order"]))
    for run in data["runs"]:
        key = (run["training_seed"], run["arm"])
        require(type(key[0]) is int and key[0] in plan["training_seeds"] and key[1] in ARMS
                and key not in runs, "unknown or duplicate training run")
        runs[key] = run
        require(run["status"] in ("complete", "failed", "stopped", "void"), "unknown run status")
        ledger[key] = attempts(run, order.index(key))
        if run["status"] != "complete":
            failures.append([*key, run["status"]])
    missing = sorted(set(product(plan["training_seeds"], ARMS)) - runs.keys())
    charges = [attempt for key in order for attempt in ledger.get(key, [])]
    require(len({a["receipt_sha256"] for a in charges}) == len(charges), "reused attempt receipt")
    costs["training_ms"] = sum(a["elapsed_ms"] for a in charges)
    costs["total_ms"] = sum(costs.values())
    header = {k: data[k] for k in ("budget", "opponent", *IDENTITIES)}
    header["device_ms"] = costs
    header["attempts"] = [[*key, ledger[key]] for key in order if key in ledger]
    if costs["total_ms"] > TOTAL_MS or any(a["elapsed_ms"] > LIMIT_MS for a in charges):
        return {**header, "status": "stopped", "reason": "device time ceiling exceeded",
                "failed": sorted(failures), "missing": missing}
    if failures or missing:
        return {**header, "status": "incomplete", "failed": sorted(failures), "missing": missing}
    require(all(v > 0 for v in costs.values()), "missing qualification, evaluation or replay charge")
    try:
        return complete_panel(plan, runs, expected, header)
    except Stopped as exc:
        return {**header, "status": "stopped", "reason": str(exc)}


def complete_panel(plan, runs, expected, header):
    budget, opponent = header["budget"], header["opponent"]
    starts = starting_parameters(runs.values())
    for seed_id, arm, digest in starts:
        for attempt in runs[seed_id, arm]["attempts"]:
            require(attempt["initial_parameters_sha256"] == digest, "starting parameters changed")
    observations, deltas = [], []
    reference_deals = None
    training_schedules, checkpoints = set(), set()
    orders, first_streams = {}, set()
    for training_seed in plan["training_seeds"]:
        selections, scores = {}, {}
        training_schedule = runs[training_seed, "net8"]["training_schedule_sha256"]
        check_hash(training_schedule)
        require(training_schedule not in training_schedules, "training schedule reused across seeds")
        training_schedules.add(training_schedule)
        for arm in ARMS:
            run = runs[(training_seed, arm)]
            require(all(run[k] == header[k] for k in IDENTITIES), "run identity differs")
            require(run["training_schedule_sha256"] == training_schedule, "unpaired training cases")
            selected = checkpoint(run["publications"], budget)
            for row in run["publications"]:
                require(row["checkpoint"] not in checkpoints, "duplicate published checkpoint")
                checkpoints.add(row["checkpoint"])
            check_optimizer(run, orders, first_streams)
            require(selected["checkpoint"] == run["evaluated_checkpoint"], "wrong evaluated checkpoint")
            selections[arm] = selected
            scores[arm] = score(run["games"], expected, selected["checkpoint"], header)
            deals = {k: v[0] for k, v in scores[arm].items()}
            if reference_deals is None:
                observed = sha256(canonical(sorted(deals.items())).encode()).hexdigest()
                require(observed == DEVELOPMENT_DEALS_SHA, "unexpected registered opening deals")
                reference_deals = deals
            require(reference_deals == deals, "initial deals differ")
        require(training_schedule == training_identity(training_seed), "unexpected training schedule")
        matchups = []
        total = 0
        for a, b in product(plan["decks"], repeat=2):
            counts = {}
            for arm in ARMS:
                counts[arm] = {}
                for seat in ("p0", "p1"):
                    results = Counter(scores[arm][a, b, seed("development", a, b, i), seat][1]
                                      for i in range(REPEATS))
                    counts[arm][seat] = {label: results[n] for label, n in HALF_POINTS.items()}
            points = {arm: sum(2 * c["win"] + c["draw"] for c in counts[arm].values()) for arm in ARMS}
            delta = points["entities"] - points["net8"]
            matchups.append({"learner_deck": a, "opponent_deck": b,
                             "by_seat": counts, "delta_half_points": delta})
            total += delta
        observations.append({"training_seed": training_seed, "training_schedule_sha256": training_schedule,
                             "selected": selections,
                             # One half-point count per case in frozen panel order.
                             "outcomes_sha256": {
                                 arm: sha256(bytes(scores[arm][key][1] for key in expected)).hexdigest()
                                 for arm in ARMS
                             },
                             "by_arm": {
                                 arm: {
                                     "mean_score": ratio(sum(v for _, v in scores[arm].values()), 2 * len(expected)),
                                     "win_rate": ratio(sum(v == 2 for _, v in scores[arm].values()), len(expected)),
                                 }
                                 for arm in ARMS
                             },
                             "delta_half_points": total, "matchups": matchups})
        deltas.append(total)
    histories = [[s, a, runs[s, a]["training_schedule_sha256"], runs[s, a]["publications"]]
                 for s, a in product(plan["training_seeds"], ARMS)]
    primary = (budget, opponent) == ("games", OPPONENTS[0])
    return {**header, "status": "complete", "primary": primary,
            "starting_parameters": starts,
            "histories_sha256": sha256(canonical(histories).encode()).hexdigest(),
            "deals_sha256": observed,
            "games_per_arm_per_seed": len(expected), "pairs": observations,
            "summary": summarize(deltas, len(expected), primary)}


def reconcile(reports):
    """Compare the same completed training history across all six exports."""
    expected = set(product(("games", "time"), OPPONENTS))
    seen = {(r["budget"], r["opponent"]) for r in reports}
    require(len(reports) == len(expected) and seen == expected, "expected each panel exactly once")
    if any(r["status"] != "complete" for r in reports):
        return {"status": "incomplete", "panels": [
            [r["budget"], r["opponent"], r["status"], r.get("reason")] for r in reports
        ]}
    for key in ("protocol_sha256", "allocation_sha256", "histories_sha256", "attempts", "device_ms",
                "starting_parameters", "deals_sha256"):
        require(all(r[key] == reports[0][key] for r in reports), "study binding differs: " + key)
    for opp in OPPONENTS:
        pair = [r for r in reports if r["opponent"] == opp]
        require(pair[0]["opponent_sha256"] == pair[1]["opponent_sha256"], "opponent changed")
        # A fast arm can reach block 50 by four hours. Both exports then
        # describe the same checkpoint playing the same scheduled games.
        outcomes = {}
        for report in pair:
            for row in report["pairs"]:
                for arm in ARMS:
                    checkpoint_id = row["selected"][arm]["checkpoint"]
                    digest = row["outcomes_sha256"][arm]
                    require(outcomes.setdefault(checkpoint_id, digest) == digest,
                            "same checkpoint and opponent produced different game outcomes")
    require(len({r["opponent_sha256"] for r in reports}) == len(OPPONENTS), "opponent identity reused")
    return {"status": "complete", "panels": sorted(reports, key=lambda r: (r["budget"], r["opponent"]))}


def validate_one(report):
    """Single-panel CLI diagnostics never disclose scores or a direction."""
    return {k: v for k, v in report.items() if k not in ("summary", "pairs")}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("panel", type=Path, nargs="*")
    args = parser.parse_args(argv)
    try:
        require(len(args.panel) in (0, 1, 6), "provide a single export or all six")
        reports = [analyze(json.loads(p.read_bytes())) for p in args.panel]
        result = (schedule() if not reports else validate_one(reports[0]) if len(reports) == 1
                  else reconcile(reports))
    except (ValueError, OSError, KeyError, TypeError) as exc:
        parser.error(str(exc))
    print(canonical(result))
    return int(result.get("status") in ("incomplete", "stopped"))


if __name__ == "__main__":
    raise SystemExit(main())
