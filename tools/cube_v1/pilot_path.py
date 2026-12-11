"""M5 pilot-path rollups (D11.7 item 3; M5 rulings r3, 2026-12-08 04:38Z item 2: PR5, with the A6 reads).

Every M5 training update commits `updates/update-NNNN/pilot_path.json`, and every M5 read pod publishes
`exec-<e>/pilot_path/pod-<i:06>.json` beside its record (m4-interfaces/v3 section 4, sample denominator 16).
This module sums them:

- per read set: the sidecars of the set's accepted execution, one per pod of its receipt;
- per training run: the sidecars of the run's committed updates, each checked against its commit's digest;
- by pilot segment: P1 across B1 and K1, the gate across K2 (training runs, and dose-m5 marks by phase).

Every rollup carries the mandatory disclosure: a sampled zero count means pilot-path coverage is unestablished,
never zero incidence in the full population. Counts are summed in u64 with an overflow refused, as the Rust
checked additions do; a rollup's sidecars share one pilot and one sample denominator.
"""

from __future__ import annotations

import hashlib
import re
from pathlib import Path
from typing import Any, Iterable

import deck_signal_summary as dss
import read_plans
import read_sets

ROLLUP_SCHEMA = "mtg-kernel-cube-pilot-path-rollup/v1"
DISCLOSURE = ("Sampled pilot-path counts cover the 1/16 logical-ID preselection only: a sampled zero count means "
              "pilot-path coverage is unestablished, never zero incidence in the full population.")
SUMMED = ("total_games", "sampled_games", "sampled_attempts", "sampled_decisions", "sampled_refused_decisions",
          "offered_decisions_null", "offered_actions_null", "chosen_null")
BY_CARD = ("offered_decisions_by_card", "offered_actions_by_card", "chosen_by_card")
TRAINING_NAMESPACE = "m5-train"
# D11.7 item 3: the M5 sample denominator, 1/16 of logical games (the Rust M5_PILOT_SAMPLE_DENOM).
M5_SAMPLE_DENOM = 16
TRAINING_SEGMENTS = {"b": "builder_only", "k1": "pick_phase", "k2": "pick_phase"}
COMMIT_KEYS = {"batch_index", "files"}
UPDATE_DIR_RE = re.compile(r"update-([0-9]{4,})")


class RollupError(ValueError):
    """A sidecar, commit or listing the rollup refuses."""


def _add(a: int, b: int, what: str) -> int:
    total = a + b
    if total > dss.U64_MAX:
        raise RollupError(f"{what} overflows u64")
    return total


def check_conserved(side: dict[str, Any], what: str) -> None:
    """PR5 round 2 (finding 7): one sidecar on its own, before it enters any sum, so defects that cancel in a
    total are still refused: D11.7's denominator 16, its chosen decisions (by card and null) summing to its
    sampled decisions (the Rust validate_read_pod_pair_bytes identity), no more refused than sampled decisions,
    no more sampled than total games, and at least one sampled attempt per sampled game."""
    chosen = sum(side["chosen_by_card"].values()) + side["chosen_null"]
    if side["sample_denom"] != M5_SAMPLE_DENOM:
        raise RollupError(f"{what}: its sample denominator is {side['sample_denom']}, not D11.7's 16")
    if (chosen != side["sampled_decisions"] or side["sampled_refused_decisions"] > side["sampled_decisions"]
            or side["sampled_games"] > side["total_games"] or side["sampled_attempts"] < side["sampled_games"]):
        raise RollupError(f"{what}: its counts are not conserved")


def rollup(sidecars: Iterable[tuple[str, dict[str, Any]]], scope: dict[str, Any]) -> dict[str, Any]:
    """The sum of typed sidecars (dss.check_pilot_path_sidecar), labelled by `scope`. Each is checked on its own
    first (`check_conserved`); all share one pilot and the sample denominator 16; an empty input is refused,
    since a rollup with no source reports nothing."""
    out: dict[str, Any] | None = None
    sources = 0
    for what, side in sidecars:
        check_conserved(side, what)
        if out is None:
            out = {"schema": ROLLUP_SCHEMA, "scope": scope, "pilot": side["pilot"],
                   "sample_denom": side["sample_denom"], "sources": 0,
                   **{k: 0 for k in SUMMED}, **{k: {} for k in BY_CARD}}
        if side["pilot"] != out["pilot"] or side["sample_denom"] != out["sample_denom"]:
            raise RollupError(f"{what}: its pilot or sample denominator differs from the rollup's")
        for key in SUMMED:
            out[key] = _add(out[key], side[key], f"{scope}'s {key}")
        for key in BY_CARD:
            for card, count in side[key].items():
                out[key][card] = _add(out[key].get(card, 0), count, f"{scope}'s {key}[{card}]")
        sources += 1
    if out is None:
        raise RollupError(f"{scope}: a rollup needs at least one sidecar")
    out["sources"] = sources
    for key in BY_CARD:
        out[key] = dict(sorted(out[key].items()))
    if sum(out["chosen_by_card"].values()) + out["chosen_null"] != out["sampled_decisions"]:
        raise RollupError(f"{scope}: chosen decisions do not sum to the sampled decisions")
    out["disclosure"] = DISCLOSURE
    return out


def _typed(raw: bytes, what: str) -> dict[str, Any]:
    try:
        return dss.check_pilot_path_sidecar(read_plans.strict_loads(raw), what)
    except ValueError as exc:
        raise RollupError(f"{what}: {exc}") from exc


def execution_rollup(exec_dir: Path, pods: list[int], scope: dict[str, Any]) -> dict[str, Any]:
    """The sum of exec-<e>/pilot_path/pod-<i:06>.json over `pods` (an accepted receipt's pods, in order)."""
    exec_dir = Path(exec_dir)
    sides = []
    for index in pods:
        what = f"{exec_dir.name}/pilot_path/pod-{index:06d}.json"
        sides.append((what, _typed(read_sets._read_regular(exec_dir / "pilot_path" / f"pod-{index:06d}.json"), what)))
    return rollup(sides, scope)


def read_set_rollup(set_dir: Path, man: dict[str, Any], execution: int) -> dict[str, Any]:
    """One M5 read set's rollup: execution `execution`'s receipt, read under the one M5 acceptance rule (which
    checks every sidecar against its record and the exact pilot_path/ listing), names the pods; each pod's
    sidecar is summed, a stopped pod's prefix included."""
    set_dir = Path(set_dir)
    exec_dir = set_dir / f"exec-{execution}"
    accepted = read_sets._plan_receipt(exec_dir, man, execution, m5_rules=True)
    pods = sorted(accepted["records"])
    scope = {"kind": "read_set", "namespace": man["namespace"], "run": man["run"], "set": man["set"],
             "execution": execution, "pods": len(pods)}
    return execution_rollup(exec_dir, pods, scope)


def _phase(run: str) -> str:
    """The M5 phase of a training run id (b<n>, k1, k1r<n>, k2, k2r<n>), the Rust m5_run_phase's grammar."""
    if re.fullmatch(r"b[1-9][0-9]*", run):
        return "b"
    if re.fullmatch(r"k1(r(?:[2-9]|[1-9][0-9]+))?", run):
        return "k1"
    if re.fullmatch(r"k2(r(?:[2-9]|[1-9][0-9]+))?", run):
        return "k2"
    raise RollupError(f"{run!r} is not an M5 training run id")


def lineage_of(run: str) -> int:
    """The restart lineage of a training run id (D11.5 item 1): b<n>, k1r<n> and k2r<n> are lineage n; k1 and k2
    are lineage 1."""
    m = re.fullmatch(r"b([1-9][0-9]*)|k[12]r([2-9]|[1-9][0-9]+)|(k[12])", run)
    if m is None:
        raise RollupError(f"{run!r} is not an M5 training run id")
    return int(m.group(1) or m.group(2) or 1)


def committed_sidecars(run_dir: Path, run: str) -> list[tuple[str, dict[str, Any]]]:
    """The pilot-path sidecars of a training run's committed updates, in update order. Each update folder's
    commit.json is read strictly and must list pilot_path.json with that file's digest; the sidecar names this
    run, its segment and its update. A folder that is not update-NNNN, or an update without its commit, is
    refused: the rollup reads only committed updates, complete or stopped segments alike."""
    run_dir = Path(run_dir)
    segment = TRAINING_SEGMENTS[_phase(run)]
    # PR5 round 3: a requested run has its run directory; an existing run with no committed update keeps
    # contributing nothing, as before.
    if run_dir.is_symlink() or not run_dir.is_dir():
        raise RollupError(f"{run} has no run directory at {run_dir}")
    updates = run_dir / "updates"
    out = []
    indexed = []
    for name in read_sets._names_if_present(updates):
        m = UPDATE_DIR_RE.fullmatch(name)
        if m is None or name != f"update-{int(m.group(1)):04d}":
            raise RollupError(f"{run}/updates holds {name!r}, which names no committed update")
        indexed.append((int(m.group(1)), name))
    for expected, (index, name) in enumerate(sorted(indexed)):
        if index != expected:
            raise RollupError(f"{run}/updates lacks update-{expected:04d}")
        folder = updates / name
        if folder.is_symlink() or not folder.is_dir():
            raise RollupError(f"{run}/updates/{name} is not a folder")
        try:
            commit = read_plans.strict_loads(read_sets._read_regular(folder / "commit.json"))
        except (ValueError, read_sets.SetError) as exc:
            raise RollupError(f"{run}/updates/{name}/commit.json: {exc}") from exc
        if (not isinstance(commit, dict) or set(commit) != COMMIT_KEYS or commit["batch_index"] != expected
                or not isinstance(commit["files"], dict)):
            raise RollupError(f"{run}/updates/{name}/commit.json is not this update's commit")
        digest = commit["files"].get("pilot_path.json")
        if digest is None:
            raise RollupError(f"{run}/updates/{name} commits no pilot_path.json (M5 samples every update)")
        raw = read_sets._read_regular(folder / "pilot_path.json")
        if hashlib.sha256(raw).hexdigest() != digest:
            raise RollupError(f"{run}/updates/{name}/pilot_path.json differs from its commit")
        what = f"{run}/updates/{name}/pilot_path.json"
        side = _typed(raw, what)
        if (side["schema"] != dss.PILOT_PATH_SCHEMA or side["namespace"] != TRAINING_NAMESPACE
                or side["run"] != run or side["segment"] != segment or side["update"] != expected):
            raise RollupError(f"{what} does not belong to {TRAINING_NAMESPACE}/{run} update {expected}")
        out.append((what, side))
    return out


def training_run_rollup(run_dir: Path, run: str) -> dict[str, Any]:
    sides = committed_sidecars(run_dir, run)
    return rollup(sides, {"kind": "training_run", "namespace": TRAINING_NAMESPACE, "run": run,
                          "updates": len(sides)})


def pilot_segment_rollups(runs: dict[str, Path]) -> dict[str, dict[str, Any]]:
    """D11.7 item 3's pilot segments of one lineage's training runs ({run id: run folder}): `p1` sums B1's and
    K1's committed updates, `gate` K2's. A segment with no committed update is absent."""
    # PR5 round 2 (finding 7): one report covers one restart lineage, never a same-build restart pooled with the
    # lineage it replaced, even when both play the same P1 pin.
    lineages = sorted({lineage_of(run) for run in runs})
    if len(lineages) != 1:
        raise RollupError(f"pilot segments cover one restart lineage; runs {sorted(runs)} span lineages {lineages}")
    groups: dict[str, list[tuple[str, dict[str, Any]]]] = {"p1": [], "gate": []}
    names: dict[str, list[str]] = {"p1": [], "gate": []}
    for run in sorted(runs):
        role = "gate" if _phase(run) == "k2" else "p1"
        groups[role].extend(committed_sidecars(runs[run], run))
        names[role].append(run)
    return {role: rollup(sides, {"kind": "pilot_segment", "namespace": TRAINING_NAMESPACE, "pilot": role,
                                 "runs": names[role]})
            for role, sides in groups.items() if sides}


def dose_segment_rollups(set_rollups: dict[str, dict[str, Any]], marks: dict[str, dict[str, Any]]
                         ) -> dict[str, dict[str, Any]]:
    """dose-m5 by pilot segment: each set's rollup ({set: rollup}) joins `p1` for a B1 or K1 mark and `gate`
    for a K2 mark ({set: its mark from the lineage's pinned Q8 map})."""
    runs = sorted({set_rollups[name]["scope"]["run"] for name in set_rollups})
    if len(runs) > 1:
        raise RollupError(f"dose pilot segments cover one lineage's run; the sets span runs {runs}")
    groups: dict[str, list[tuple[str, dict[str, Any]]]] = {"p1": [], "gate": []}
    for name in sorted(set_rollups):
        role = "gate" if marks[name]["phase"] == "k2" else "p1"
        side = {k: v for k, v in set_rollups[name].items() if k not in ("schema", "scope", "sources", "disclosure")}
        groups[role].append((name, side))
    return {role: rollup(sides, {"kind": "pilot_segment", "namespace": "dose-m5", "pilot": role,
                                 "sets": [name for name, _ in sides]})
            for role, sides in groups.items() if sides}


def main(argv: list[str] | None = None) -> int:
    """`pilot_path.py segments ROOT RUN...`: D11.7 item 3's pilot-segment rollups of one lineage's training
    runs under ROOT (each RUN a b<n>, k1/k1r<n> or k2/k2r<n> folder), printed as canonical JSON."""
    import argparse
    import json
    parser = argparse.ArgumentParser(description="M5 pilot-path rollups (D11.7 item 3).")
    sub = parser.add_subparsers(dest="command", required=True)
    seg = sub.add_parser("segments", help="pilot-segment rollups of one lineage's training runs")
    seg.add_argument("root", type=Path)
    seg.add_argument("runs", nargs="+")
    args = parser.parse_args(argv)
    out = pilot_segment_rollups({run: args.root / run for run in args.runs})
    print(json.dumps(out, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
