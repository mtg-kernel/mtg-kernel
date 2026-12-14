"""Partition process wall time in the RL 01 native two-update fixture receipts.

The driver owns parity, raw file verification and the A-B-B-A verdict.
This reader accepts its compact, already verified receipts. It never runs a trainer.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import re
from statistics import median

ROOT = Path(__file__).resolve().parents[2]
HISTORICAL = ROOT / "docs/results/t1_native_fixture_desktop_dj1c40r_20261114.json"
HISTORICAL_SHA256 = "43535c4959dbdbbf9330239bbcfb4f72f304ddfe9cf51933ffabec162b9f579c"
WORK = ("games_per_second", "learner_physical_decisions_per_second",
        "learner_policy_substeps_per_second")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def number(value):
    require(type(value) in (float, int) and math.isfinite(value) and value >= 0, "invalid timer or rate")
    return value


def partition(row):
    """Scheduler and receipt durations are nested. Subtract only direct children."""
    def scheduler(name):
        return number(row[f"scheduler.{name}_seconds"])

    def receipt(name):
        return number(row[f"receipts.{name}_seconds"])

    wall = number(row["wall_seconds"])
    require(wall > 0, "empty process")
    iteration = scheduler("iteration_wall")
    collect = scheduler("collection_execution")
    update = scheduler("update_execution")
    validation = scheduler("collection_validation") + scheduler("update_validation")
    init = receipt("collection_initialization")
    elapsed = receipt("collection_elapsed")
    stages = {key: receipt(key) for key in
              ("input_read", "behavior_replay", "learner_update", "checkpoint_io")}
    update_elapsed = receipt("update_elapsed")
    # The two internal clocks can agree to within the rounding of the receipt.
    # Keep all unassigned update time in one bucket through final publication.
    measured = math.fsum(stages.values())
    require(measured <= update_elapsed * (1 + 1.1e-5) and update_elapsed <= update,
            "inconsistent update duration")
    stages.update({
        "collection_initialization": init,
        "collection_after_initialization": elapsed - init,
        "collection_remainder": collect - elapsed,
        "update_remainder": update - measured,
        "validation": validation,
        "iteration_remainder": iteration - validation - collect - update,
        "outside_iterations": wall - iteration,
    })
    require(min(stages.values()) >= 0, "overlapping or inconsistent clocks")
    require(math.isclose(math.fsum(stages.values()), wall), "unreconciled process")
    return stages


def summarize(rows):
    costs = [partition(row) for row in rows]
    walls = [row["wall_seconds"] for row in rows]
    total = math.fsum(walls)
    seconds = {name: math.fsum(cost[name] for cost in costs) for name in costs[0]}
    rates = {}
    for name in ("updates_per_hour", *WORK):
        if all(row.get(name) is not None for row in rows):
            rates[name] = median(number(row[name]) for row in rows)
    return {
        "samples": len(rows), "recoverable_updates": 2 * len(rows),
        "wall_seconds": total, "wall_median": median(walls),
        "wall_range": [min(walls), max(walls)], "median_rates": rates,
        "phase_seconds": seconds,
        "share_percent": {name: 100 * value / total for name, value in seconds.items()},
    }


def transports(row, mode):
    """Only single-process timed rows are eligible. Count both seats, including cache hits."""
    report, = row["fixture_flat_v4"]
    n = report["recorded"]
    require(report["schema"] == "mtg-kernel-fixture-flat-v4/v1" and report["mode"] == mode
            and type(n) is int and n > 0 and type(report["scored"]) is int and report["scored"] == n
            and type(report["round_trips"]) is int and report["round_trips"] == (0 if mode == "direct" else n),
            "wrong FlatV4 witness")
    return n


def account(run, historical):
    require(run["ok"] is True and run["binaries_unchanged"] is True, "unverified run")
    a, b = (run["arms"][role] for role in ("baseline", "candidate"))
    names = (a["name"], b["name"])
    require(names[0] != names[1] and (a["letter"], b["letter"]) == ("A", "B"), "ambiguous arm")
    if not historical:
        require(a["binary"] == b["binary"] and a["sha256"] == b["sha256"]
                and re.fullmatch("[a-f0-9]{64}", a["sha256"])
                and a["env"] == b["env"]
                and (a["fixture_flat_v4"], b["fixture_flat_v4"]) == ("direct", "json"),
                "expected same-build direct and JSON")
    columns = run["sample_columns"]
    require(len(set(columns)) == len(columns), "duplicate column")
    samples = [dict(zip(columns, row, strict=True)) for row in run["samples"]]
    require(samples and {s["case"] for s in samples} == set(run["cases"]), "case set changed")
    require(all(s["ok"] is True and s["error"] is None and s["arm"] in names
                and s["kind"] in ("warmup", "timed", "cold_resume")
                and s["parity"] in ("reference", "identical", "equal_up_to_accounted_fields")
                for s in samples), "missing parity")
    cases = {}
    for case, record in run["cases"].items():
        require(record["parity_ok"] is True and not record["failures"], "failed case")
        rows = [s for s in samples if s["case"] == case and s["kind"] == "timed"]
        blocks, extra = divmod(len(rows), 4)
        require(blocks and not extra and record["timed_samples"] == dict.fromkeys(names, blocks * 2),
                "incomplete blocks")
        for index, row in enumerate(rows):
            block, slot = divmod(index, 4)
            require(row["arm"] == names[(0, 1, 1, 0)[slot]] and row["block"] == block
                    and row["position"] == ("A1", "B1", "B2", "A2")[slot], "wrong block order")
            require(row["durable_completed_iterations"] == 2 and row["first_process_wall_seconds"] is None
                    and math.isclose(number(row["updates_per_hour"]) * number(row["wall_seconds"]),
                                     7200, rel_tol=1.1e-5), "expected two fresh process updates")
        label = "historical_A" if historical else "direct"
        result = {label: summarize([r for r in rows if r["arm"] == names[0]])}
        if not historical:
            counts = {transports(r, "direct" if r["arm"] == names[0] else "json") for r in rows}
            require(len(counts) == 1, "different decision counts")
            result["decisions_both_seats_per_process"] = counts.pop()
            result["json"] = summarize([r for r in rows if r["arm"] == names[1]])
        cases[case] = result
    return cases


def read(data, label=None):
    digest = hashlib.sha256(data).hexdigest()
    historical = label is None
    if historical:
        require(digest == HISTORICAL_SHA256, "historical receipt changed")
        label = "ab"
    doc = json.loads(data)
    require(doc["schema"] == "mtg-kernel-native-fixture-receipt/v1", "wrong receipt schema")
    run = doc["runs"][label]
    # The driver hoists identical settings across runs into the common section.
    policies = [section["policy"] for section in (run, doc.get("common", {})) if "policy" in section]
    require(len(policies) == 1, "missing or conflicting run policy")
    diagnostics = policies[0]["cache_diagnostics"]
    require(type(diagnostics) is bool, "unknown cache diagnostics setting")
    return {"source_sha256": digest, "run": label, "population": "timed",
            "cache_diagnostics": diagnostics, "cases": account(run, historical)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receipt", type=Path)
    parser.add_argument("--run", help="name supplied to the fixture driver's receipt command")
    args = parser.parse_args()
    if (args.receipt is None) != (args.run is None):
        parser.error("supply --receipt and --run together")
    try:
        report = read((args.receipt or HISTORICAL).read_bytes(), args.run)
    except (OSError, TypeError, ValueError, KeyError, OverflowError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, sort_keys=True, allow_nan=False, separators=(",", ":")))


if __name__ == "__main__":
    main()
