"""Reduce fixed-work bench_kernel --engine-ir receipts (see engine_ir_pauper.md)."""

import argparse
import json
from pathlib import Path


def read_callgrind(path):
    """Each profile must be one whole-process Ir summary, with no intermediate dumps."""
    fields = {}
    for line in path.read_text().splitlines():
        key, _, value = line.partition(":")
        if key in {"events", "summary"}:
            if key in fields:
                raise ValueError(f"multiple {key} fields in {path}")
            fields[key] = value.split()
    return int(fields["summary"][fields["events"].index("Ir")])


def reduce(directory, small=1, large=4, require_v4_observations=False):
    if not 0 < small < large:
        raise ValueError("counts must satisfy 0 < N < M")
    report = {}
    for mode in ("raw", "collector"):
        def load(binary, games, audit=False):
            path = directory / f"{binary}-{mode}-{games}-{int(audit)}.json"
            return json.loads(path.read_text())

        trace_key = "audit" if mode == "raw" else "trajectory_sha256"
        counters = ["games", "posed", "forced"] if mode == "raw" else ["games", "substeps"]
        previous = []
        for games in (small, large):
            base = load("clean", games, True)["result"]
            instrumented = load("meter", games, True)["result"]
            trace = base[trace_key]
            if (len(trace) != games or trace != instrumented[trace_key]
                    or trace[:len(previous)] != previous):
                raise ValueError(f"{mode} parity/prefix failure at {games} games")
            for key in counters:
                values = [load(binary, games, audit)["result"][key]
                          for binary in ("clean", "meter") for audit in (False, True)]
                if len(set(values)) != 1 or (key == "games" and values[0] != games):
                    raise ValueError(f"{mode} inconsistent {key} at {games} games")
            previous = trace

        a, b = (load("meter", games) for games in (small, large))
        delta = {key: b["result"][key] - a["result"][key] for key in counters}
        ndec = delta["posed" if mode == "raw" else "substeps"]
        def difference(x, y):
            return [j-i for i,j in zip(x, y, strict=True)]
        alloc = difference(a["metrics"]["allocation"], b["metrics"]["allocation"])
        calls, requested = alloc[0]+alloc[2], alloc[1]+alloc[3]
        summary = {
            "work": delta, "allocation": alloc, "calls_per_game": calls/delta["games"],
            "calls_per_decision": calls/ndec, "requested_bytes_per_decision": requested/ndec,
            "audit": previous,
        }
        if mode == "raw":
            summary["forced_share"] = delta["forced"]/ndec
            files = [directory/f"callgrind.raw.{games}" for games in (small,large)]
            if any(p.exists() for p in files):
                ir_n, ir_m = map(read_callgrind, files)
                summary["Ir"] = {"N":ir_n,"M":ir_m,"per_game":(ir_m-ir_n)/delta["games"],
                                 "per_posed":(ir_m-ir_n)/ndec}
        attrib = [row["metrics"]["attribution"] for row in (a,b)]
        rows = {}
        for site in sorted(attrib[0]["sites"].keys() | attrib[1]["sites"].keys()):
            first,last = [at["sites"].get(site,{}) for at in attrib]
            rows[site] = {k:last.get(k,0)-first.get(k,0) for k in last.keys() | first.keys()}
        summary["sites"] = rows
        summary["arena_handle_clones"] = attrib[1]["arena_handle_clones"]-attrib[0]["arena_handle_clones"]
        names = ("select_record","step","tensor_copy","priority_menu","observation")
        summary["regions"] = {name:difference(x,y) for name,x,y in
                              zip(names,attrib[0]["collector_regions"],attrib[1]["collector_regions"],strict=True)}
        if mode == "collector":
            required = ["select_record", "step", "tensor_copy"]
            if require_v4_observations:
                required.append("observation")
            for name in required:
                if summary["regions"][name][4] != ndec:
                    raise ValueError(f"{name} count differs from completed policy substeps")
        summary["wall_ns"] = {binary: load(binary, large)["wall_ns"]-load(binary,small)["wall_ns"]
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
