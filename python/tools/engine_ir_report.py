"""Reduce fixed-work bench_kernel --engine-ir receipts (see engine_ir_pauper.md)."""

import argparse
import hashlib
import json
import re
from functools import cache
from pathlib import Path


REGIONS = ("select_record", "step", "tensor_copy", "priority_menu", "observation")


def _uint(value):
    return type(value) is int and 0 <= value < 2**64


def _counts(values, size):
    return (isinstance(values, list) and len(values) == size
            and all(_uint(v) for v in values))


def _allocation(values):
    """Checks for the fixed Burn workloads, which allocate on every added game."""
    if not _counts(values, 4):
        return False
    calls, requested, reallocs, resized = values
    return (calls + reallocs > 0
            and (calls == requested == 0 or 0 < calls <= requested)
            and (reallocs == resized == 0 or 0 < reallocs <= resized))


def _region_allocations(regions, total):
    """Select-and-record and step are disjoint. Nested regions overlap them."""
    outer = [x + y for x, y in zip(regions[0][:4], regions[1][:4], strict=True)]
    for counts in [outer, *(row[:4] for row in regions)]:
        if any(counts) and not _allocation(counts):
            return False
        if any(x > y for x, y in zip(counts, total, strict=True)):
            return False
    return all(x <= y for x, y in zip(regions[2][:4], regions[0][:4], strict=True))


def _sites(sites, handles, *, suffix=False):
    """One share can fund at most one first detach. Other clones may be untracked."""
    counts = ("clones", "objects_at_clone", "first_detaches",
              "ambiguous_original_writes", "detaches", "copied")
    times = ("clone_ns", "detach_ns")
    if not _uint(handles) or not isinstance(sites, dict):
        return False
    attributed = 0
    for name, row in sites.items():
        if (not isinstance(row, dict) or set(row) != set(counts + times)
                or not all(_uint(row[k]) for k in counts)
                or (not suffix and not all(type(row[k]) is int and 0 <= row[k] < 2**128
                                          for k in times))):
            return False
        if name == "unattributed:0":
            if any(row[k] for k in ("clones", "objects_at_clone", "clone_ns", "first_detaches")):
                return False
        elif ((not suffix and not row["clones"]) or not re.fullmatch(r".+:[1-9][0-9]*", name)
              or row["detaches"] != row["first_detaches"]):
            return False
        if not row["ambiguous_original_writes"] <= row["first_detaches"] <= row["clones"]:
            return False
        attributed += row["clones"]
    return attributed <= handles


def _digest(value, size=64):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{%d}" % size, value) is not None


def _raw_game(game, seed):
    return (
        isinstance(game, dict) and _uint(game["seed"]) and game["seed"] == seed
        and _uint(game["steps"]) and game["steps"] > 0
        and (game["winner"] is None or (_uint(game["winner"]) and game["winner"] < 2))
        and isinstance(game["rng"], dict) and _uint(game["rng"]["state"])
        and _digest(game["canonical"], 16) and _digest(game["state_sha256"])
        and _digest(game["trajectory_sha256"])
    )


def _receipt(path, mode, games, *, meter, audit, require_v4=False):
    """Validate each individual pass before comparing traces or subtracting totals."""
    row = json.loads(path.read_text())
    result, metrics = row["result"], row["metrics"]
    trace = result["audit" if mode == "raw" else "trajectory_sha256"]
    if not isinstance(trace, list) or len(trace) != (games if audit else 0):
        raise ValueError(f"wrong audit pass in {path}")
    if not _uint(result["games"]) or result["games"] != games:
        raise ValueError(f"wrong game count in {path}")
    if mode == "raw":
        if (not _uint(result["posed"]) or not _uint(result["forced"])
                or result["forced"] > result["posed"]):
            raise ValueError(f"invalid decision counters in {path}")
        if audit and (not all(_raw_game(game, 2026091601 + i) for i, game in enumerate(trace))
                      or sum(game["steps"] for game in trace) != result["posed"]):
            raise ValueError(f"invalid raw trace in {path}")
    elif (not _uint(result["substeps"]) or result["substeps"] == 0
          or not all(map(_digest, trace))):
        raise ValueError(f"invalid collector trace in {path}")
    if not meter:
        if metrics is not None:
            raise ValueError(f"unexpected instrumentation in {path}")
        return row

    if not isinstance(metrics, dict) or not _allocation(metrics.get("allocation")):
        raise ValueError(f"missing or invalid allocation counters in {path}")
    attribution = metrics.get("attribution")
    regions = attribution.get("collector_regions") if isinstance(attribution, dict) else None
    if (not isinstance(regions, list) or len(regions) != len(REGIONS)
            or not all(_counts(region, 6) for region in regions)):
        raise ValueError(f"missing or invalid region counters in {path}")
    if not _sites(attribution.get("sites"), attribution.get("arena_handle_clones")):
        raise ValueError(f"invalid clone attribution in {path}")
    if not _region_allocations(regions, metrics["allocation"]):
        raise ValueError(f"invalid region allocation in {path}")
    if mode == "collector":
        for name, values in zip(REGIONS, regions, strict=True):
            if name == "priority_menu" or (name == "observation" and not require_v4):
                continue
            if values[4] != result["substeps"]:
                raise ValueError(f"{name} count differs from completed policy substeps in {path}")
    return row


def read_callgrind(path):
    """Each profile must be one whole-process Ir summary, with no intermediate dumps."""
    fields = {}
    for line in path.read_text().splitlines():
        key, _, value = line.partition(":")
        if key in {"events", "summary"}:
            if key in fields:
                raise ValueError(f"multiple {key} fields in {path}")
            fields[key] = value.split()
    events, totals = fields.get("events", []), fields.get("summary", [])
    if events.count("Ir") != 1 or len(events) != len(totals):
        raise ValueError(f"ambiguous Callgrind Ir summary in {path}")
    value = totals[events.index("Ir")]
    if not re.fullmatch(r"[0-9]+", value) or int(value) == 0:
        raise ValueError(f"expected positive Callgrind Ir in {path}")
    return int(value)


def read_callgrind_pair(directory, expected_counts):
    manifest = directory / "callgrind.sha256"
    profiles = [f"callgrind.raw.{count}" for count in expected_counts]
    stdout = [f"{name}.json" for name in profiles]
    if not manifest.exists() and not any((directory / name).exists() for name in profiles + stdout):
        return None

    required_files = {"clean", *profiles, *stdout}
    if not manifest.is_file() or not all((directory / name).is_file() for name in required_files):
        raise ValueError("Callgrind needs both profiles, their stdout, clean, and callgrind.sha256")
    pins = {}
    for line in manifest.read_text().splitlines():
        sha256, name = line.split(maxsplit=1)
        if name not in required_files or name in pins:
            raise ValueError(f"unexpected or duplicate Callgrind pin: {name}")
        pins[name] = sha256
    if pins.keys() != required_files:
        raise ValueError("Callgrind manifest is missing evidence pins")
    for name, expected in pins.items():
        digest = hashlib.sha256()
        with (directory / name).open("rb") as file:
            for block in iter(lambda: file.read(1024 * 1024), b""):
                digest.update(block)
        if digest.hexdigest() != expected:
            raise ValueError(f"Callgrind evidence hash mismatch: {name}")

    runs = {}
    for count, counts in expected_counts.items():
        profile = f"callgrind.raw.{count}"
        output = f"{profile}.json"
        result = _receipt(directory / output, "raw", count, meter=False, audit=False)["result"]
        if {key: result[key] for key in counts} != counts:
            raise ValueError(f"Callgrind workload differs from reference at {count} games")
        runs[count] = {
            "counts": counts,
            "Ir": read_callgrind(directory / profile),
            "profile_sha256": pins[profile],
            "stdout_sha256": pins[output],
        }
    return pins["clean"], runs


def reduce(directory, small=1, large=4, require_v4_observations=False):
    if not 0 < small < large:
        raise ValueError("counts must satisfy 0 < N < M")
    report = {}
    for mode in ("raw", "collector"):
        @cache
        def load(binary, games, audit):
            path = directory / f"{binary}-{mode}-{games}-{int(audit)}.json"
            return _receipt(
                path, mode, games, meter=binary == "meter", audit=audit,
                require_v4=require_v4_observations,
            )

        trace_key = "audit" if mode == "raw" else "trajectory_sha256"
        counters = ["games", "posed", "forced"] if mode == "raw" else ["games", "substeps"]
        previous = []
        for games in (small, large):
            base = load("clean", games, True)["result"]
            instrumented = load("meter", games, True)["result"]
            trace = base[trace_key]
            if (trace != instrumented[trace_key]
                    or trace[:len(previous)] != previous):
                raise ValueError(f"{mode} parity/prefix failure at {games} games")
            for key in counters:
                values = [load(binary, games, audit)["result"][key]
                          for binary in ("clean", "meter") for audit in (False, True)]
                if len(set(values)) != 1:
                    raise ValueError(f"{mode} inconsistent {key} at {games} games")
            previous = trace

        a, b = (load("meter", games, False) for games in (small, large))
        delta = {key: b["result"][key] - a["result"][key] for key in counters}
        ndec = delta["posed" if mode == "raw" else "substeps"]
        if ndec <= 0 or (mode == "raw" and not 0 <= delta["forced"] <= ndec):
            raise ValueError(f"invalid incremental {mode} work")

        def difference(x, y):
            return [j-i for i,j in zip(x, y, strict=True)]
        alloc = difference(a["metrics"]["allocation"], b["metrics"]["allocation"])
        if not _allocation(alloc):
            raise ValueError(f"invalid incremental {mode} allocation")
        calls, requested = alloc[0]+alloc[2], alloc[1]+alloc[3]
        summary = {
            "work": delta, "allocation": alloc, "calls_per_game": calls/delta["games"],
            "calls_per_decision": calls/ndec, "requested_bytes_per_decision": requested/ndec,
            "audit": previous,
        }
        if mode == "raw":
            summary["forced_share"] = delta["forced"]/ndec
            counts = {
                games: {key: result[key] for key in counters}
                for games, result in ((small, a["result"]), (large, b["result"]))
            }
            callgrind = read_callgrind_pair(directory, counts)
            if callgrind is not None:
                binary_sha256, runs = callgrind
                ir_n, ir_m = runs[small]["Ir"], runs[large]["Ir"]
                if ir_m <= ir_n:
                    raise ValueError("Callgrind M must retire more instructions than N")
                summary["Ir"] = {
                    "N": ir_n, "M": ir_m, "per_game": (ir_m-ir_n)/delta["games"],
                    "per_posed": (ir_m-ir_n)/ndec, "binary_sha256": binary_sha256,
                    "runs": runs,
                }
        attrib = [row["metrics"]["attribution"] for row in (a,b)]
        rows = {}
        for site in sorted(attrib[0]["sites"].keys() | attrib[1]["sites"].keys()):
            first,last = [at["sites"].get(site,{}) for at in attrib]
            rows[site] = {k:last.get(k,0)-first.get(k,0) for k in last.keys() | first.keys()}
        summary["sites"] = rows
        summary["arena_handle_clones"] = attrib[1]["arena_handle_clones"]-attrib[0]["arena_handle_clones"]
        summary["regions"] = {
            name: difference(x, y) for name, x, y in zip(
                REGIONS, attrib[0]["collector_regions"], attrib[1]["collector_regions"], strict=True
            )
        }
        # The prefix uses the same game seeds. Counts are cumulative, but
        # subtracting independent clock samples can yield negative durations.
        if not _sites(rows, summary["arena_handle_clones"], suffix=True):
            raise ValueError(f"invalid incremental {mode} clone attribution")
        regions = list(summary["regions"].values())
        if (not _region_allocations(regions, alloc)
                or any(region[4] < 0 for region in regions)):
            raise ValueError(f"invalid incremental {mode} region counters")
        summary["wall_ns"] = {binary: load(binary, large, False)["wall_ns"]-load(binary, small, False)["wall_ns"]
                              for binary in ("clean","meter")}
        report[mode] = summary
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--small", type=int, default=1)
    parser.add_argument("--large", type=int, default=4)
    parser.add_argument("--require-v4-observations", action="store_true")
    args = parser.parse_args()
    print(json.dumps(reduce(args.directory, args.small, args.large, args.require_v4_observations), indent=2))
