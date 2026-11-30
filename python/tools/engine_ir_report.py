"""Reduce fixed-work bench_kernel --engine-ir receipts (see engine_ir_pauper.md)."""

import argparse
import hashlib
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
        result = json.loads((directory / output).read_text())["result"]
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
