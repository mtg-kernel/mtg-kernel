"""Summarise the deck-signal experiment (cube_deck_signal_v1 JSONL; design note section 10).

Reads one part's game lines (in index order, from index 0) and computes the note's readings,
under three treatments of halted games (any game that did not end `natural_game_over`,
including a process death):

* ``draw``: a halted game counts 0.5 (the primary analysis);
* part A, ``c_loss`` and ``c_win``: a halted game counts as a loss, then as a win, for C;
* part B, ``culprit_loss`` and ``culprit_win``: both decks are coherent, so a halted game is
  charged to the deck that holds the halt's source card (the line's ``last_action_source``,
  else its ``recent_action_source``; decks that meet share no nonbasic card) and counts as a
  loss, then as a win, for that deck. A halt with no source, a source in both decks (a basic
  land) or in neither, or a process death, counts 0.5 in every treatment; the counts of
  charged and uncharged halts are reported.

Part A. Each pair's score is C's mean result over its two games (win 1, draw 0.5, loss 0).
Reported: the mean pair score and its 95% paired bootstrap interval (10,000 resamples of
the pairs; draw ``t`` of resample ``b`` is pair ``seed(["bootstrap", "deck-signal-A", b, t])
mod n``, with ``seed`` as in ``deal.py``; the interval is the replicate means at sorted
positions ``(B - 1) // 40`` and ``(39 (B - 1) + 39) // 40``, as ``evaluation_stats.py``
takes them). The reading, fixed by the note: lower bound above 0.55 is ``positive`` (under
uniform play a coherent deck beats a pile), upper bound below 0.55 is ``negative`` (at this
size it does not), anything else ``inconclusive``. A reading stands only if all three
treatments give it; otherwise the overall reading is ``inconclusive``. If more than 5% of
the games halt, the overall reading is ``technical_failure``.

Part B. The additive model of the note's section 6: the anchor deck's result in a game is
``0.5 + d_anchor - d_other`` plus noise. Strengths ``d`` are fitted by least squares over
every game with ``sum(d) = 0``; ``L`` is the game-weighted Laplacian of the matchups, the
residual variance is ``RSS / (games - (decks - 1))``, and deck ``i``'s noise variance is
``v_i = sigma_e^2 * pinv(L)[i][i]``. Reported: the raw standard deviation of the fitted
strengths, ``sqrt(sum((d_i - mean)^2) / (n - 1))``, and the standard deviation of deck
strength with that noise removed, ``sqrt(max(0, (sum((d_i - mean)^2) - sum(v_i)) / (n - 1)))``
(the note's quantity sigma_d), each with a 95% bootstrap interval over decks: 10,000
resamples, draw ``t`` of resample ``b`` is deck ``seed(["bootstrap", "deck-signal-B", b, t])
mod n``, the statistic recomputed on the resampled ``(d_i, v_i)`` with the fit held at the
full data. No pass or fail; the halt rate is reported.

D12 (D11.4; M5 PR4): `--calibration EXEC_DIR` reads one execution of the M5 calibration ring
(`cube_training_launcher_v1 m5-calibrate`): its receipt `execution.json`, whose digests pin
`games.jsonl` (part B lines with v3 attribution, schema `mtg-kernel-m5-calibration-game/v1`),
`pilot_path.json` and, when the ring stopped, `stop.json`. It reports the planned, observed,
completed, halted (by stop kind, charged and uncharged) and missing counts and the halt share over
the 1,024 planned games, and the Gate 4 Q8 record. A3 (Opus review of PR1): the interruption is
taken only from the execution's own stop record, so a rate rule that fires on the last game voids
the ring even with every planned game observed; an execution 0 with a watchdog halt is void until
its rerun. PR4 round A3: the receipt's launcher digest and pilot are compared with the identities the
launcher admits (from the pinned M5-MANIFEST.md and the build record its m5_build entry binds), and an
execution 1 is read after execution 0, whose halts decide its first expiry.

Usage:
  deck_signal_summary.py --games GAMES.jsonl [--record RUN.json] --out SUMMARY.json
  deck_signal_summary.py --calibration EXEC_DIR --m5-manifest M5-MANIFEST.md --m5-manifest-sha256 SHA256
      --build-record BUILD_RECORD.json --out SUMMARY.json
"""

from __future__ import annotations

import argparse
import collections
from dataclasses import dataclass
from fractions import Fraction
import hashlib
import json
import math
import os
from pathlib import Path
import stat
import sys
from typing import Any, Iterable, Sequence

sys.path.insert(0, str(Path(__file__).resolve().parent))

import b_census_summary as bcs  # noqa: E402
import pod_record  # noqa: E402
from deal import MASK, seed  # noqa: E402

GAME_LINE_SCHEMA = "cube_deck_signal_game/v1"
CALIBRATION_LINE_SCHEMA = "mtg-kernel-m5-calibration-game/v1"
CALIBRATION_EXECUTION_SCHEMA = "mtg-kernel-m5-calibration-execution/v1"
CALIBRATION_STOP_SCHEMA = "mtg-kernel-m5-calibration-stop/v1"
LINE_SCHEMAS = (GAME_LINE_SCHEMA, CALIBRATION_LINE_SCHEMA)
RESAMPLES = 10_000
THRESHOLD = 0.55
HALT_FAILURE_SHARE = 0.05
HALT_FAILURE_SHARE_EXACT = Fraction(1, 20)  # HALT_FAILURE_SHARE as an exact rational
TREATMENTS = (("draw", 0.5), ("c_loss", 0.0), ("c_win", 1.0))
B_TREATMENTS = (("draw", 0.5), ("culprit_loss", 0.0), ("culprit_win", 1.0))
EXPECTED_GAMES = {"A": 800, "B": 1024}
COUNTS = ("driver_decisions", "physical_decisions", "policy_steps")


# ---------------------------------------------------------------------------
# Bootstrap
# ---------------------------------------------------------------------------


def resample_seed(namespace: str, b: int, t: int) -> int:
    """``deal.seed(["bootstrap", namespace, b, t])``, written out for speed.

    For a namespace of printable ASCII without quote or backslash and non-negative integers,
    this is the text ``json.dumps(..., separators=(",", ":"))`` writes."""
    text = f'["bootstrap","{namespace}",{b},{t}]'
    return int.from_bytes(hashlib.sha256(text.encode()).digest()[:8], "little") & MASK


def _check_namespace(namespace: str) -> None:
    if not all(" " <= c <= "~" and c not in '"\\' for c in namespace):
        raise ValueError(f"namespace {namespace!r} needs plain printable ASCII")


def interval_positions(resamples: int) -> tuple[int, int]:
    """Sorted positions of the 95% percentile interval (as evaluation_stats.py)."""
    return (resamples - 1) // 40, (39 * (resamples - 1) + 39) // 40


def bootstrap(
    namespace: str,
    n: int,
    statistics: dict[str, Any],
    resamples: int = RESAMPLES,
) -> dict[str, tuple[float, float]]:
    """For every named statistic (a function of a list of resampled indices), its 95%
    percentile interval over ``resamples`` resamples of ``n`` units. All statistics share
    the same resampled indices."""
    _check_namespace(namespace)
    if n <= 0:
        raise ValueError("nothing to resample")
    replicates: dict[str, list[float]] = {name: [] for name in statistics}
    for b in range(resamples):
        indices = [resample_seed(namespace, b, t) % n for t in range(n)]
        for name, statistic in statistics.items():
            replicates[name].append(statistic(indices))
    low, high = interval_positions(resamples)
    out = {}
    for name, values in replicates.items():
        values.sort()
        out[name] = (values[low], values[high])
    return out


# ---------------------------------------------------------------------------
# Lines
# ---------------------------------------------------------------------------


def read_lines(path: Path) -> list[dict[str, Any]]:
    rows = []
    # PR4 round B3: by its own metadata before the open (pod_record.require_regular).
    pod_record.require_regular(path)
    with open(path, encoding="utf-8") as handle:
        for number, text in enumerate(handle, 1):
            if not text.strip():
                continue
            row = json.loads(text, object_pairs_hook=_unique_members)
            if row.get("schema") not in LINE_SCHEMAS:
                raise ValueError(f"{path}:{number}: schema {row.get('schema')!r} is not one of {LINE_SCHEMAS}")
            rows.append(row)
    if len({row["schema"] for row in rows}) > 1:
        raise ValueError(f"{path}: lines mix schemas")
    return rows


def _unique_members(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """The one strict reader's rule: no duplicate member names."""
    out: dict[str, Any] = {}
    for key, value in pairs:
        if key in out:
            raise ValueError(f"duplicate JSON member name {key!r}")
        out[key] = value
    return out


def check_rows(rows: Sequence[dict[str, Any]]) -> str:
    """The part of the rows; refuses mixed parts and indices that are not 0, 1, 2, ..."""
    if not rows:
        raise ValueError("no game lines")
    parts = {row["part"] for row in rows}
    if len(parts) != 1 or not parts <= {"A", "B"}:
        raise ValueError(f"lines of parts {sorted(parts)}; one part, A or B")
    for expected, row in enumerate(rows):
        if row["index"] != expected:
            raise ValueError(f"line {expected} has index {row['index']}, expected {expected}")
    return parts.pop()


def halted(row: dict[str, Any]) -> bool:
    return not row["completed"]


def completed_score(row: dict[str, Any], seat: int) -> float:
    """PR4 round B4 (Neon advisory): a completed game's score for ``seat``, refused when the row has none (an
    Option in the Rust CalibrationLine), never indexed blind."""
    score = row.get("score")
    if not isinstance(score, list) or len(score) != 2:
        raise ValueError(f"line {row.get('index')}: a completed game without its score")
    return float(score[seat])


def seat_value(row: dict[str, Any], seat: int, halt_value: float) -> float:
    """The result of ``seat`` in the game: its score when completed, else ``halt_value``."""
    if halted(row):
        return halt_value
    return completed_score(row, seat)


def common(rows: Sequence[dict[str, Any]]) -> dict[str, Any]:
    """Halt counts, stop kinds (recomputed from the raw end) and decision counts."""
    stop_kinds = collections.Counter()
    mismatches = []
    for row in rows:
        kind = bcs.stop_kind(row["end"])
        if kind != row.get("stop_kind"):
            mismatches.append({"index": row["index"], "line": row.get("stop_kind"), "recomputed": kind})
        if halted(row):
            stop_kinds[kind] += 1
    halts = sum(1 for row in rows if halted(row))
    counts = {}
    for key in COUNTS:
        values = [row[key] for row in rows if row.get(key) is not None]
        counts[key] = bcs.distribution(values)
        counts[key]["mean"] = sum(values) / len(values) if values else None
    return {
        "games": len(rows),
        "completed": len(rows) - halts,
        "halted": halts,
        "halt_share": halts / len(rows),
        "halt_share_above_5pct": halts / len(rows) > HALT_FAILURE_SHARE,
        "halted_by_stop_kind": dict(sorted(stop_kinds.items(), key=lambda item: (-item[1], item[0]))),
        "stop_kind_mismatches": mismatches,
        "decision_counts": counts,
    }


# ---------------------------------------------------------------------------
# Part A
# ---------------------------------------------------------------------------


def part_a_pairs(rows: Sequence[dict[str, Any]]) -> list[tuple[dict[str, Any], dict[str, Any]]]:
    """The games of each pair, in pair order; refuses a pair that is not one C-first game and
    one P-first game of the same two decks."""
    if len(rows) % 2:
        raise ValueError("part A needs two games per pair")
    pairs = []
    for at in range(0, len(rows), 2):
        first, second = rows[at], rows[at + 1]
        pair = at // 2
        if (first["pair"], first["pair_game"], second["pair"], second["pair_game"]) != (pair, 0, pair, 1):
            raise ValueError(f"pair {pair}: games are not (pair_game 0, pair_game 1)")
        if first["kinds"] != ["C", "P"] or second["kinds"] != ["P", "C"]:
            raise ValueError(f"pair {pair}: seats are not C, P then P, C")
        if first["decks"] != second["decks"][::-1]:
            raise ValueError(f"pair {pair}: the two games do not swap the same decks")
        pairs.append((first, second))
    return pairs


def c_value(row: dict[str, Any], halt_value: float) -> float:
    return seat_value(row, row["kinds"].index("C"), halt_value)


def reading_of(lower: float, upper: float) -> str:
    if lower > THRESHOLD:
        return "positive"
    if upper < THRESHOLD:
        return "negative"
    return "inconclusive"


def summarise_a(rows: Sequence[dict[str, Any]], resamples: int = RESAMPLES) -> dict[str, Any]:
    pairs = part_a_pairs(rows)
    n = len(pairs)
    scores = {
        name: [(c_value(first, value) + c_value(second, value)) / 2 for first, second in pairs]
        for name, value in TREATMENTS
    }
    intervals = bootstrap(
        "deck-signal-A",
        n,
        {name: (lambda idx, s=values: sum(s[i] for i in idx) / n) for name, values in scores.items()},
        resamples,
    )
    treatments = {}
    for name, _ in TREATMENTS:
        lower, upper = intervals[name]
        treatments[name] = {
            "mean_pair_score": sum(scores[name]) / n,
            "lower": lower,
            "upper": upper,
            "reading": reading_of(lower, upper),
        }
    out = common(rows)
    completed = [row for row in rows if not halted(row)]
    out["c_results_completed"] = {
        "wins": sum(1 for row in completed if c_value(row, 0.0) == 1.0),
        "draws": sum(1 for row in completed if c_value(row, 0.0) == 0.5),
        "losses": sum(1 for row in completed if c_value(row, 0.0) == 0.0),
    }
    out["seat0_wins_completed"] = sum(1 for row in completed if row["winner_player"] == 0)
    readings = {treatments[name]["reading"] for name, _ in TREATMENTS}
    if out["halt_share_above_5pct"]:
        overall = "technical_failure"
    elif len(readings) == 1:
        overall = readings.pop()
    else:
        overall = "inconclusive"
    out.update(
        {
            "part": "A",
            "pairs": n,
            "resamples": resamples,
            "interval_positions": interval_positions(resamples),
            "threshold": THRESHOLD,
            "treatments": treatments,
            "reading": overall,
        }
    )
    return out


# ---------------------------------------------------------------------------
# Part B
# ---------------------------------------------------------------------------


def invert(matrix: list[list[float]]) -> list[list[float]]:
    """Gauss-Jordan inverse with partial pivoting."""
    size = len(matrix)
    work = [list(row) + [1.0 if i == j else 0.0 for j in range(size)] for i, row in enumerate(matrix)]
    for col in range(size):
        pivot = max(range(col, size), key=lambda r: abs(work[r][col]))
        if abs(work[pivot][col]) < 1e-12:
            raise ValueError("singular matrix: the matchup graph is not connected")
        work[col], work[pivot] = work[pivot], work[col]
        scale = work[col][col]
        work[col] = [value / scale for value in work[col]]
        for row in range(size):
            if row != col and work[row][col] != 0.0:
                factor = work[row][col]
                work[row] = [a - factor * b for a, b in zip(work[row], work[col])]
    return [row[size:] for row in work]


def fit_additive(games: Sequence[tuple[int, int, float]], decks: int) -> dict[str, Any]:
    """Least-squares strengths of ``y = 0.5 + d[a] - d[o]`` over ``(a, o, y)`` games, with
    ``sum(d) = 0``; the residual variance and each deck's noise variance."""
    laplacian = [[0.0] * decks for _ in range(decks)]
    rhs = [0.0] * decks
    for a, o, y in games:
        laplacian[a][a] += 1.0
        laplacian[o][o] += 1.0
        laplacian[a][o] -= 1.0
        laplacian[o][a] -= 1.0
        rhs[a] += y - 0.5
        rhs[o] -= y - 0.5
    shifted = [[laplacian[i][j] + 1.0 / decks for j in range(decks)] for i in range(decks)]
    inverse = invert(shifted)
    strengths = [sum(inverse[i][j] * rhs[j] for j in range(decks)) for i in range(decks)]
    pinv_diagonal = [inverse[i][i] - 1.0 / decks for i in range(decks)]
    rss = sum((y - 0.5 - strengths[a] + strengths[o]) ** 2 for a, o, y in games)
    dof = len(games) - (decks - 1)
    if dof <= 0:
        raise ValueError("no residual degrees of freedom")
    residual_variance = rss / dof
    return {
        "strengths": strengths,
        "noise_variances": [residual_variance * value for value in pinv_diagonal],
        "residual_variance": residual_variance,
        "residual_dof": dof,
    }


def spread(values: Sequence[float], noise: Sequence[float]) -> tuple[float, float]:
    """(raw SD, noise-corrected SD) of a sample of strengths and their noise variances."""
    n = len(values)
    mean = sum(values) / n
    squares = sum((value - mean) ** 2 for value in values)
    raw = math.sqrt(squares / (n - 1))
    corrected = math.sqrt(max(0.0, (squares - sum(noise)) / (n - 1)))
    return raw, corrected


def _checkpoint_marks(updates: int, step: int) -> tuple[int, ...]:
    return (*range(step, updates, step), updates)


# The Rust M5_K2_UPDATES: K2's fixed 256 updates (D11.4 item 2).
M5_K2_UPDATES = 256


def _q8_ratio(text: Any, *, reduced: bool) -> tuple[int, int] | None:
    """An exact positive rational as Python's str(Fraction) writes it ("p" or "p/q" with q > 1, no leading
    zeros): the Rust parse_ratio (reduced, in u128) or big_ratio (any size, not reduced)."""
    if not isinstance(text, str):
        return None
    p, sep, q = text.partition("/")

    def digits(part: str) -> bool:
        return part != "" and part[0] != "0" and all(c in "0123456789" for c in part)

    if sep:
        if not (digits(p) and digits(q)) or q == "1":
            return None
    elif not digits(p):
        return None
    pn, qn = int(p), int(q) if sep else 1
    if reduced and (math.gcd(pn, qn) != 1 or pn >= 1 << 128 or qn >= 1 << 128):
        return None
    return pn, qn


def _q8_marks(updates: int, step: int) -> list[int]:
    """The Rust mark_steps: multiples of the step below the end, then the end."""
    step = max(step, 1)
    return [i * step for i in range(1, (updates - 1) // step + 1) if i * step < updates] + [updates]


def check_q8_record(record: Any) -> bool:
    """PR4 round A4 item A (review item 2): a Gate 4 Q8 record as the Rust M5Sizing::from_q8_record reads
    it. Every size matches its exact f (U_B1 = ceil(128 f), U_K1 = ceil(256 f), steps ceil(32 f) and
    ceil(64 f), U_K2 = 256, switch U_B1 + U_K1, f in [1/2, 4]); a defined spread records exact rationals
    (f_raw = (1/10 / spread)^2, f its clamp) and needs no spread sign-off, an undefined one sizes at the
    cap and does; requires_halt_authorization is exactly a halt share above 5% of 1,024 games; and every
    phase's marks are its sizes'. Returns whether the record needs the research lead's sign-off."""
    u64 = (1 << 64) - 1

    def uint(value: Any) -> bool:
        return type(value) is int and 0 <= value <= u64

    keys = ("spread", "f_raw", "f", "b1_updates", "k1_updates", "switch_update", "k2_updates", "b1_dose_step",
            "k1_dose_step", "halt_share", "requires_spread_sign_off", "requires_halt_authorization", "marks")
    if not isinstance(record, dict) or set(record) != set(keys):
        raise ValueError("the Q8 record does not have its typed fields")
    ints = ("b1_updates", "k1_updates", "switch_update", "k2_updates", "b1_dose_step", "k1_dose_step")
    if (not all(uint(record[k]) for k in ints) or not all(isinstance(record[k], str) for k in
                                                           ("spread", "f_raw", "f", "halt_share"))
            or type(record["requires_spread_sign_off"]) is not bool
            or type(record["requires_halt_authorization"]) is not bool):
        raise ValueError("the Q8 record's fields are not of their types")
    marks = record["marks"]
    if not isinstance(marks, dict) or set(marks) != {"b1", "k1", "k2"} or not all(
            isinstance(m, dict) and set(m) == {"dose_reads", "owner_views", "read_candidates"}
            and all(isinstance(m[k], list) and all(uint(v) for v in m[k]) for k in m) for m in marks.values()):
        raise ValueError("the Q8 record's marks are not typed")
    f = _q8_ratio(record["f"], reduced=True)
    if f is None:
        raise ValueError("Q8 f is not an exact reduced rational")
    fp, fq = f

    def ceil(n: int) -> int | None:
        value = -(-fp * n // fq)
        return value if value <= u64 else None

    switch = record["b1_updates"] + record["k1_updates"]
    if (not (2 * fp >= fq and fp <= 4 * fq) or record["b1_updates"] != ceil(128)
            or record["k1_updates"] != ceil(256) or record["b1_dose_step"] != ceil(32)
            or record["k1_dose_step"] != ceil(64) or record["k2_updates"] != M5_K2_UPDATES
            or switch > u64 or switch != record["switch_update"]):
        raise ValueError("Q8 sizes differ from their exact f")
    defined = not record["spread"].startswith("undefined: ")
    if defined:
        spread = _q8_ratio(record["spread"], reduced=False)
        f_raw = _q8_ratio(record["f_raw"], reduced=False)
        f_any = _q8_ratio(record["f"], reduced=False)
        exact = spread is not None and f_raw is not None and f_any is not None
        if exact:
            (sp, sq), (ap, aq), (gp, gq) = spread, f_raw, f_any
            if ap * 100 * sp * sp != aq * sq * sq:
                exact = False
            elif ap >= aq * 4:
                exact = (gp, gq) == (4, 1)
            elif ap * 2 <= aq:
                exact = (gp, gq) == (1, 2)
            else:
                exact = gp * aq == gq * ap
        if not exact:
            raise ValueError("the Q8 record's f_raw or f differs from its exact spread")
        spread_consistent = not record["requires_spread_sign_off"]
    else:
        spread_consistent = (record["f_raw"] == record["spread"] and record["f"] == "4"
                             and record["requires_spread_sign_off"])
    share = record["halt_share"]
    if share == "0":
        halts_over: bool | None = False
    else:
        ratio = _q8_ratio(share, reduced=True)
        halts_over = (ratio[0] * 20 > ratio[1]
                      if ratio is not None and ratio[1] <= 1024 and 1024 % ratio[1] == 0 and ratio[0] <= ratio[1]
                      else None)
    if not spread_consistent or halts_over != record["requires_halt_authorization"]:
        raise ValueError("the Q8 record's sign-off flags differ from its spread or halt share")
    sizes = {"b1": (record["b1_updates"], record["b1_dose_step"]), "k1": (record["k1_updates"], record["k1_dose_step"]),
             "k2": (record["k2_updates"], 64)}
    want = {"b1": {"dose_reads": _q8_marks(*sizes["b1"]), "owner_views": [sizes["b1"][0]], "read_candidates": []},
            "k1": {"dose_reads": _q8_marks(*sizes["k1"]), "owner_views": [sizes["k1"][0] // 2, sizes["k1"][0]],
                   "read_candidates": [sizes["k1"][0]]},
            "k2": {"dose_reads": _q8_marks(*sizes["k2"]), "owner_views": [sizes["k2"][0] // 2, sizes["k2"][0]],
                   "read_candidates": [sizes["k2"][0]]}}
    if marks != want:
        raise ValueError("the Q8 record's checkpoint marks differ from its sizes")
    return record["requires_spread_sign_off"] or record["requires_halt_authorization"]


def dose_ordinals_from_q8_record(record: dict[str, Any]) -> list[dict[str, Any]]:
    """Rulings 4 and 6 from a pinned Q8 record (the M5-MANIFEST.md m5_sizing entry's `q8`, or a restart
    entry's): the lineage's dose ordinal map from the record's own sizes, which must give the record's
    checkpoint marks (as the Rust M5Sizing::from_q8_record checks). PR4 round A2 finding 10: the B1
    referral's ordinal and label come from here, never from caller input."""
    try:
        sizes = {"b1": (record["b1_updates"], record["b1_dose_step"]),
                 "k1": (record["k1_updates"], record["k1_dose_step"]), "k2": (record["k2_updates"], 64)}
        marks = {phase: list(_checkpoint_marks(updates, step)) for phase, (updates, step) in sizes.items()}
        recorded = {phase: record["marks"][phase]["dose_reads"] for phase in sizes}
    except (KeyError, TypeError) as exc:
        raise ValueError(f"the Q8 record lacks its sizes or marks: {exc}") from exc
    if any(type(v) is not int or v < 1 for pair in sizes.values() for v in pair) or marks != recorded:
        raise ValueError("the Q8 record's dose marks differ from its sizes")
    flat = [(phase, update) for phase in ("b1", "k1", "k2") for update in marks[phase]]
    return [{"ordinal": ordinal, "phase": phase, "update": update, "label": f"{phase}-{update}"}
            for ordinal, (phase, update) in enumerate(flat)]


def b1_final_mark(record: dict[str, Any]) -> dict[str, Any]:
    """The B1 final mark (checkpoint U_B1) of a pinned Q8 record: where D11.5 item 2 reports referral."""
    return [mark for mark in dose_ordinals_from_q8_record(record) if mark["phase"] == "b1"][-1]


def _exact(value: Fraction | str) -> str:
    """A JSON-safe record of an exact rational ("p/q" or "p") or of the reason it is undefined."""
    return str(value)


@dataclass(frozen=True)
class Q8Sizing:
    """D11.4 Q8 values in exact rational arithmetic.

    ``spread`` and ``f_raw`` hold the exact value, or a string giving the reason the
    value is undefined (never None, inf or NaN), so the manifest record is strict JSON.
    """

    spread: Fraction | str
    f_raw: Fraction | str
    f: Fraction
    b1_updates: int
    k1_updates: int
    k2_updates: int
    halt_share: Fraction
    requires_spread_sign_off: bool
    requires_halt_authorization: bool

    @property
    def switch_update(self) -> int:
        return self.b1_updates + self.k1_updates

    @property
    def b1_dose_step(self) -> int:
        return math.ceil(32 * self.f)

    @property
    def k1_dose_step(self) -> int:
        return math.ceil(64 * self.f)

    @property
    def b1_marks(self) -> tuple[int, ...]:
        return _checkpoint_marks(self.b1_updates, self.b1_dose_step)

    @property
    def k1_marks(self) -> tuple[int, ...]:
        return _checkpoint_marks(self.k1_updates, self.k1_dose_step)

    @property
    def k2_marks(self) -> tuple[int, ...]:
        return _checkpoint_marks(self.k2_updates, 64)

    def checkpoint_marks(self) -> dict[str, dict[str, list[int]]]:
        """Checkpoints each M5 phase pins: dose reads (D11.8 item 1), owner views
        (item 5: U_B1; floor(U_K1 / 2) and U_K1; K2 128 and 256) and candidates (item 2)."""
        return {
            "b1": {"dose_reads": list(self.b1_marks), "owner_views": [self.b1_updates],
                   "read_candidates": []},
            "k1": {"dose_reads": list(self.k1_marks),
                   "owner_views": [self.k1_updates // 2, self.k1_updates],
                   "read_candidates": [self.k1_updates]},
            "k2": {"dose_reads": list(self.k2_marks),
                   "owner_views": [self.k2_updates // 2, self.k2_updates],
                   "read_candidates": [self.k2_updates]},
        }

    def dose_ordinals(self) -> list[dict[str, Any]]:
        """Rulings 4 and 6 (M5 rulings, 2026-12-08 02:11Z): the lineage's dose ordinal map, a pure function
        of this record. Zero-based ordinals within dose-m5/v<n> in B1, K1, K2 order and by checkpoint
        within each phase, each endpoint once, labelled b1-<u>, k1-<u> and k2-<u>. Seeds never depend on
        an ordinal."""
        marks = [("b1", u) for u in self.b1_marks] + [("k1", u) for u in self.k1_marks] + [
            ("k2", u) for u in self.k2_marks]
        return [{"ordinal": ordinal, "phase": phase, "update": update, "label": f"{phase}-{update}"}
                for ordinal, (phase, update) in enumerate(marks)]

    @property
    def b1_referral_ordinal(self) -> int:
        """D11.5 item 2 and ruling 6: the B1 referral is reported on B1's last ordinal (checkpoint U_B1)."""
        return max(mark["ordinal"] for mark in self.dose_ordinals() if mark["phase"] == "b1")

    def to_record(self) -> dict[str, Any]:
        """The Gate 4 record: exact rationals as strings, integer sizes and dose steps."""
        return {
            "spread": _exact(self.spread),
            "f_raw": _exact(self.f_raw),
            "f": _exact(self.f),
            "b1_updates": self.b1_updates,
            "k1_updates": self.k1_updates,
            "switch_update": self.switch_update,
            "k2_updates": self.k2_updates,
            "b1_dose_step": self.b1_dose_step,
            "k1_dose_step": self.k1_dose_step,
            "halt_share": _exact(self.halt_share),
            "requires_spread_sign_off": self.requires_spread_sign_off,
            "requires_halt_authorization": self.requires_halt_authorization,
            "marks": self.checkpoint_marks(),
        }


def _undefined_spread(draw_spread: float | None) -> str | None:
    if draw_spread is None:
        return "undefined: absent"
    if not math.isfinite(draw_spread):
        return "undefined: non-finite"
    if draw_spread == 0.0:
        return "undefined: zero"
    if draw_spread < 0.0:
        return "undefined: negative"
    return None


def q8_sizing(
    draw_spread: float | None, *, observed: int, halted: int, interruption: str | None
) -> Q8Sizing | None:
    """Size M5 from the primary draw sigma_d and the ring outcome. None means void.

    Supply the run-level interruption if process death, a hang, a watchdog stop,
    or an A2.5 tripwire stopped the ring, even if every planned slot was observed.
    The spread's binary64 value is taken exactly; every later step is exact rational
    arithmetic, so no rounding can move a ceiling (D11.8 item 4 uses exact rationals too).
    """
    planned = EXPECTED_GAMES["B"]
    if not 0 <= halted <= observed <= planned:
        raise ValueError("invalid D12 game counts")
    if observed < planned or interruption is not None:
        return None

    reason = _undefined_spread(draw_spread)
    # D11.4: "f_raw = (0.10 / s)^2, f = clamp(f_raw, 0.5, 4.0),
    # U_B1 = ceil(128 * f) ... U_K1 = ceil(256 * f) ... U_K2 = 256 updates".
    if reason is None:
        spread: Fraction | str = Fraction(draw_spread)
        f_raw: Fraction | str = (Fraction(1, 10) / spread) ** 2
        f = min(Fraction(4), max(Fraction(1, 2), f_raw))
    else:
        spread = reason
        f_raw = reason
        f = Fraction(4)

    halt_share = Fraction(halted, planned)
    return Q8Sizing(
        spread=spread,
        f_raw=f_raw,
        f=f,
        b1_updates=math.ceil(128 * f),
        k1_updates=math.ceil(256 * f),
        k2_updates=256,
        halt_share=halt_share,
        requires_spread_sign_off=reason is not None,
        requires_halt_authorization=halt_share > HALT_FAILURE_SHARE_EXACT,
    )


def culprit_seat(row: dict[str, Any]) -> int | None:
    """The seat whose deck alone holds the halted game's source card, if any."""
    for key in ("last_action_source", "recent_action_source"):
        source = row.get(key)
        if source is None:
            continue
        holders = [seat for seat in (0, 1) if source in row["decks"][seat]]
        return holders[0] if len(holders) == 1 else None
    return None


def anchor_value(row: dict[str, Any], charged_value: float) -> float:
    """The anchor deck's result: its score when completed; for a halted game charged to a
    deck, ``charged_value`` for that deck (so ``1 - charged_value`` for the other); else 0.5."""
    seat = row["seat"]
    if not halted(row):
        return completed_score(row, seat)
    culprit = culprit_seat(row)
    if culprit is None:
        return 0.5
    return charged_value if culprit == seat else 1.0 - charged_value


def summarise_b(rows: Sequence[dict[str, Any]], resamples: int = RESAMPLES) -> dict[str, Any]:
    decks = sorted({deck for row in rows for deck in row["matchup_decks"]})
    if decks != list(range(len(decks))) or len(decks) < 3:
        raise ValueError(f"ring decks {decks} are not 0..n-1 with n >= 3")
    n = len(decks)
    for row in rows:
        anchor, other = row["matchup_decks"]
        seat = row["seat"]
        expected = [anchor, other] if seat == 0 else [other, anchor]
        if row["seat_decks"] != expected or row["kinds"] != ["C", "C"]:
            raise ValueError(f"line {row['index']}: seat decks or kinds do not match its seat")
    treatments = {}
    for name, value in B_TREATMENTS:
        games = [(row["matchup_decks"][0], row["matchup_decks"][1], anchor_value(row, value)) for row in rows]
        fit = fit_additive(games, n)
        strengths, noise = fit["strengths"], fit["noise_variances"]
        raw, corrected = spread(strengths, noise)
        intervals = bootstrap(
            "deck-signal-B",
            n,
            {
                "raw": lambda idx: spread([strengths[i] for i in idx], [noise[i] for i in idx])[0],
                "sigma_d": lambda idx: spread([strengths[i] for i in idx], [noise[i] for i in idx])[1],
            },
            resamples,
        )
        deck_games = collections.Counter()
        deck_points = collections.Counter()
        for a, o, y in games:
            deck_games[a] += 1
            deck_games[o] += 1
            deck_points[a] += y
            deck_points[o] += 1.0 - y
        treatments[name] = {
            "sigma_d": corrected,
            "sigma_d_lower": intervals["sigma_d"][0],
            "sigma_d_upper": intervals["sigma_d"][1],
            "raw_sd": raw,
            "raw_sd_lower": intervals["raw"][0],
            "raw_sd_upper": intervals["raw"][1],
            "residual_sd": math.sqrt(fit["residual_variance"]),
            "residual_dof": fit["residual_dof"],
            "mean_noise_sd": math.sqrt(sum(noise) / n),
            "strengths": strengths,
            "deck_mean_scores": [deck_points[d] / deck_games[d] for d in range(n)],
        }
    out = common(rows)
    charged = sum(1 for row in rows if halted(row) and culprit_seat(row) is not None)
    out["halts_charged_to_a_deck"] = charged
    out["halts_uncharged"] = out["halted"] - charged
    out.update(
        {
            "part": "B",
            "decks": n,
            "matchups": len({row["matchup"] for row in rows}),
            "resamples": resamples,
            "interval_positions": interval_positions(resamples),
            "treatments": treatments,
        }
    )
    return out


# ---------------------------------------------------------------------------
# D12: one execution of the M5 calibration ring
# ---------------------------------------------------------------------------

CALIBRATION_FILES = ("games.jsonl", "pilot_path.json", "stop.json")
CALIBRATION_ENTRIES = ("execution.json", "games.jsonl", "timing.jsonl", "pilot_path.json", "stop.json",
                       "stop.error.txt", "diagnostics.jsonl")


def _refuse_constant(name: str) -> Any:
    raise ValueError(f"{name} is not JSON")


def _strict_json(raw: bytes, what: str) -> Any:
    """The one strict reader (PR4 round A3 item 5): UTF-8, no duplicate member, no NaN or infinity."""
    try:
        return json.loads(raw.decode("utf-8"), object_pairs_hook=_unique_members, parse_constant=_refuse_constant)
    except (UnicodeDecodeError, ValueError) as exc:
        raise ValueError(f"{what}: {exc}") from exc


CALIBRATION_EXECUTION_KEYS = ("schema", "namespace", "run", "execution", "planned_games", "observed_games",
                              "ended", "stop", "watchdog_halts", "watchdog", "binary", "pilot", "files")
CALIBRATION_STOP_KEYS = ("schema", "namespace", "run", "execution", "kind", "game", "observed_games", "firing")
CALIBRATION_PILOT_PATH_KEYS = ("schema", "namespace", "run", "segment", "update", "pilot", "sample_denom",
                               "total_games", "sampled_games", "sampled_attempts", "sampled_decisions",
                               "sampled_refused_decisions", "offered_decisions_null", "offered_actions_null",
                               "chosen_null", "offered_decisions_by_card", "offered_actions_by_card",
                               "chosen_by_card")
PILOT_PATH_SCHEMA = "mtg-kernel-cube-pilot-path/v1"
CALIBRATION_NAMESPACE = "m5-calibration"
# The census stop kind of a watchdog expiry, which a ring row carries.
CALIBRATION_WATCHDOG_STOP_KIND = "watchdog_seconds"
M5_SAMPLE_DENOM = 16


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(c in "0123456789abcdef" for c in value)


def _keys(doc: Any, keys: tuple[str, ...], what: str) -> dict[str, Any]:
    if not isinstance(doc, dict) or tuple(doc) != keys:
        raise ValueError(f"{what} does not have its frozen keys")
    return doc


U64_MAX = (1 << 64) - 1


def _u64(value: Any) -> bool:
    """A JSON unsigned integer as serde reads a Rust u64 (never a bool)."""
    return type(value) is int and 0 <= value <= U64_MAX


def _canonical_pretty(doc: Any) -> bytes:
    """The Rust to_canonical_pretty_json of a document whose keys are in its struct's order."""
    return (json.dumps(doc, indent=2, ensure_ascii=True) + "\n").encode("utf-8")


def _check_canonical(raw: bytes, doc: Any, what: str) -> None:
    """PR4 round A4 item A (review item 6): a pinned record is exactly its canonical bytes, as Rust requires."""
    if _canonical_pretty(doc) != raw:
        raise ValueError(f"{what} is not in its canonical form")


def _check_counts_map(value: Any, what: str) -> None:
    if not isinstance(value, dict) or not all(isinstance(k, str) and _u64(v) for k, v in value.items()):
        raise ValueError(f"{what} is not a map of unsigned counts")
    if list(value) != sorted(value):
        raise ValueError(f"{what} is not in its canonical key order")


PILOT_INFO_KEYS = ("kind", "pin", "decoding")


def _canonical_pilot(pilot: Any, what: str) -> dict[str, Any]:
    """PR4 round B2 (Neon finding 4): a pilot typed as the Rust PilotInfo and rebuilt in its struct's key
    order, so a reordered pilot fails the canonical comparison as Rust's re-encoding does."""
    if (not isinstance(pilot, dict) or set(pilot) != set(PILOT_INFO_KEYS)
            or pilot["kind"] not in ("uniform", "checkpoint")
            or not (pilot["pin"] is None or isinstance(pilot["pin"], str))
            or not isinstance(pilot["decoding"], str)):
        raise ValueError(f"{what}: pilot is not a typed PilotInfo")
    return {key: pilot[key] for key in PILOT_INFO_KEYS}


def _canonical_files(files: Any, what: str) -> dict[str, str]:
    """PR4 round B2 (Neon finding 4): a receipt's files as the Rust BTreeMap re-encodes them, by name."""
    if not isinstance(files, dict) or not all(isinstance(v, str) for v in files.values()):
        raise ValueError(f"{what}: files is not a map of digests")
    return {name: files[name] for name in sorted(files)}


def _canonical_firing(firing: Any, what: str) -> dict[str, Any]:
    """PR4 round B2 (Neon finding 4): a stop record's firing typed as the Rust TripwireFiring and rebuilt in
    its key order (read_sets.canonical_tripwire_firing)."""
    import read_sets  # local import keeps the module graph acyclic
    try:
        return read_sets.canonical_tripwire_firing(firing, what)
    except read_sets.SetError as exc:
        raise ValueError(str(exc)) from exc


def _is_f64(value: Any) -> bool:
    """A JSON number as serde_json reads an f64: a finite float, or an integer that rounds to a finite f64
    (PR4 round B4: serde_json refuses a longer one as out of range), never a bool."""
    if type(value) is int:
        try:
            return math.isfinite(float(value))
        except OverflowError:
            return False
    return type(value) is float and math.isfinite(value)


def _pair(check: Any) -> Any:
    """A Rust [T; 2]: exactly two items, each checked."""
    return lambda value: isinstance(value, list) and len(value) == 2 and all(check(item) for item in value)


def _uint(limit: int) -> Any:
    return lambda value: type(value) is int and 0 <= value <= limit


def _string(value: Any) -> bool:
    return isinstance(value, str)


def _option(check: Any) -> Any:
    return lambda value: value is None or check(value)


# PR4 round B3 (Neon advisory): the Rust CalibrationLine, field by field, as serde decodes it with
# deny_unknown_fields: (field, check, Option?). An Option field may be absent (serde's None); every other
# field is required; an unknown field is refused.
CALIBRATION_LINE_FIELDS = (
    ("schema", _string, False), ("part", _string, False), ("run", _string, False),
    ("execution", _uint(U64_MAX), False), ("index", _uint(U64_MAX), False), ("matchup", _uint(U64_MAX), False),
    ("matchup_decks", _pair(_uint(U64_MAX)), False), ("deal", _uint(U64_MAX), False),
    ("seat", _uint(U64_MAX), False), ("seat_decks", _pair(_uint(U64_MAX)), False),
    ("kinds", _pair(_string), False), ("colours", _pair(_option(_string)), False),
    ("game_seed", _uint(U64_MAX), False), ("env_seed", _uint(U64_MAX), False), ("episode", _uint(U64_MAX), False),
    ("decks", _pair(lambda deck: isinstance(deck, list) and all(_uint(0xFFFF)(card) for card in deck)), False),
    ("end", lambda end: _game_end(end), False), ("completed", lambda value: type(value) is bool, False),
    ("stop_kind", _option(_string), True), ("driver_decisions", _uint(U64_MAX), False),
    ("physical_decisions", _option(_uint(U64_MAX)), True), ("policy_steps", _option(_uint(U64_MAX)), True),
    ("last_action_source", _option(_uint(0xFFFF)), True), ("recent_action_source", _option(_uint(0xFFFF)), True),
    ("winner_player", _option(_uint(U64_MAX)), True), ("draw", lambda value: type(value) is bool, False),
    ("score", _option(_pair(_is_f64)), True), ("first_player_seat", _option(_uint(0xFF)), True),
    ("last_acting_seat", _option(_uint(0xFF)), True), ("last_acting_arm", _option(_string), True),
)

# The Rust GameEnd, internally tagged by `kind` and without deny_unknown_fields (an unknown key is ignored):
# each variant's fields, with whether each is an Option.
GAME_END_VARIANTS = {
    "natural": (("winner_seat", _option(_uint(U64_MAX)), True), ("reason", _string, False)),
    "terminal": (("code", _string, False), ("classification", _string, False), ("reason", _string, False)),
    "session_error": (("code", _string, False), ("message", _string, False)),
    "decision_cap": (),
    "panic": (("message", _string, False),),
}


def _typed_fields(doc: Any, fields: tuple, deny_unknown: bool) -> bool:
    if not isinstance(doc, dict):
        return False
    known = {name for name, _, _ in fields}
    if deny_unknown and any(key not in known for key in doc):
        return False
    return all((name in doc and check(doc[name])) or (name not in doc and optional)
               for name, check, optional in fields)


def _game_end(end: Any) -> bool:
    if not isinstance(end, dict) or not isinstance(end.get("kind"), str) or end["kind"] not in GAME_END_VARIANTS:
        return False
    fields = GAME_END_VARIANTS[end["kind"]]
    rest = {key: value for key, value in end.items() if key != "kind"}
    return _typed_fields(rest, fields, deny_unknown=False)


def check_calibration_line(row: Any, what: str) -> dict[str, Any]:
    """PR4 round B3 (Neon advisory): a games.jsonl row typed as the Rust CalibrationLine decodes it: every
    field of its type, an Option field absent or null, an unknown field refused."""
    if not _typed_fields(row, CALIBRATION_LINE_FIELDS, deny_unknown=True):
        raise ValueError(f"{what} is not a typed calibration line")
    # PR4 round B4: the row as serde holds it, an absent Option field None (in the end's variant too), so no
    # later read of an Option field fails on a row Rust accepts.
    end = row["end"]
    end = {**end, **{name: None for name, _, optional in GAME_END_VARIANTS[end["kind"]]
                     if optional and name not in end}}
    return {**row, **{name: None for name, _, optional in CALIBRATION_LINE_FIELDS if optional and name not in row},
            "end": end}


def _watchdog_disposition(execution: int, ended: str, stop: str | None, halts: list[int]) -> str:
    """The Rust launcher's watchdog_disposition: the rerun's stop, or a complete execution 0 whose halts
    void it until its one rerun, or none."""
    if stop in ("hang", "watchdog_stop"):
        return stop
    if execution == 0 and ended == "complete" and halts:
        return "rerun_pending"
    return "none"


def _publisher_stage_target(name: str) -> str | None:
    """`.<final>.tmp-<pid>-<seq>`'s final name: read_sets.published_stage_target's rule (#1162)."""
    if not name.startswith("."):
        return None
    target, sep, suffix = name[1:].rpartition(".tmp-")
    pid, dash, seq = suffix.partition("-")

    def digits(text: str) -> bool:
        return text != "" and all(c in "0123456789" for c in text)

    return target if sep and target and dash and digits(pid) and digits(seq) else None


def m5_admitted_identities(manifest: Path, manifest_sha256: str, build_record: bytes) -> dict[str, Any]:
    """PR4 round A3 item 5: the identities the Rust launcher admits for the ring, for reporting: the
    training launcher's digest from the build record that the pinned M5-MANIFEST.md's one m5_build entry
    binds by its raw digest, and P1's pilot (checkpoint and decoding) from the one m5_pilot entry of role
    p1. Returns {"binary", "pilot"}, compared as values with every receipt. PR5 round 2 (finding 4): the
    manifest is read by its path, so its signed entries are verified against their notes beside it."""
    import read_sets  # local import keeps the module graph acyclic
    entries = read_sets.m5_manifest_entries(read_sets.M5ManifestSpec(manifest, manifest_sha256))
    record_sha = hashlib.sha256(build_record).hexdigest()
    builds = [e for e in entries if e["kind"] == "m5_build" and e["build_record_sha256"] == record_sha]
    p1 = [e for e in entries if e["kind"] == "m5_pilot" and e["role"] == "p1"]
    if len(builds) != 1 or len(p1) != 1:
        raise ValueError("M5-MANIFEST.md binds no one m5_build entry for the build record or no one P1 pin")
    build = _strict_json(build_record, "the build record")
    launcher = build.get("executables", {}).get("training_launcher") if isinstance(build, dict) else None
    if (not isinstance(build, dict) or build.get("schema") != "mtg-kernel-m5-build-record/v1"
            or not _is_sha256(launcher)):
        raise ValueError("the build record names no training launcher digest")
    pin = p1[0]["pin"]
    return {"binary": launcher, "pilot": {"kind": "checkpoint", "pin": pin["checkpoint_sha256"],
                                          "decoding": pin["decoding"]}}


CALIBRATION_PILOT_PATH_COUNTS = ("sample_denom", "total_games", "sampled_games", "sampled_attempts",
                                 "sampled_decisions", "sampled_refused_decisions", "offered_decisions_null",
                                 "offered_actions_null", "chosen_null")


def check_pilot_path_sidecar(side: Any, what: str) -> dict[str, Any]:
    """PR4 round A4 item A (review item 6): a pilot-path sidecar typed as the Rust struct decodes it: every
    count an unsigned 64-bit integer, each by-card map of unsigned counts, and the chosen decisions summed
    in u64 (an overflow disagrees, as Rust's checked addition does)."""
    side = _keys(side, CALIBRATION_PILOT_PATH_KEYS, what)
    if (not all(isinstance(side[k], str) for k in ("schema", "namespace", "run"))
            or not (side["segment"] is None or isinstance(side["segment"], str))
            or not (side["update"] is None or _u64(side["update"]))
            or not all(_u64(side[k]) for k in CALIBRATION_PILOT_PATH_COUNTS)):
        raise ValueError(f"{what}: its fields are not of their types")
    for key in ("offered_decisions_by_card", "offered_actions_by_card", "chosen_by_card"):
        _check_counts_map(side[key], f"{what}.{key}")
    if sum(side["chosen_by_card"].values()) + side["chosen_null"] > U64_MAX:
        raise ValueError(f"{what}: its chosen decisions overflow u64")
    # PR4 round B2 (Neon finding 4): the pilot in its struct's order, for the callers' canonical comparison.
    return {**side, "pilot": _canonical_pilot(side["pilot"], what)}


def calibration_summary(exec_dir: Path, resamples: int = RESAMPLES, *,
                        admitted: dict[str, Any]) -> dict[str, Any]:
    """D11.4's D12 report of one ring execution and its Q8 record (None when void).

    PR4 round A2 finding 8: the whole execution is validated as the Rust launcher's read_execution does it:
    the exact listing (timing included), the receipt's run, execution, P1 pilot and binary digest, every
    pinned file, the rows against the receipt's counts and expired games, the explicit watchdog
    disposition, the stop record against the rows, and the pilot-path sidecar against the rows'
    preselection. The interruption comes only from the stop record (A3); a watchdog disposition is
    reported as such; only a standing ring (every game, no stop, no watchdog halt) publishes spread
    estimates, labelled as played by P1.

    PR4 round A3 item 5: the binary and pilot are compared as values with the admitted identities
    (`admitted`, from m5_admitted_identities), never as shapes; execution 1 is read only after execution 0,
    whose watchdog halts decide its first expiry (a hang on one of them, else watchdog_stop), so a rerun
    with an unresolved halt is refused, never reported."""
    exec_dir = Path(exec_dir)
    checked = _check_ring_execution(exec_dir, admitted)
    if checked["receipt"]["execution"] not in (0, 1):
        raise ValueError(f"{exec_dir}: the ring has executions 0 and 1 only (never e >= 2)")
    if checked["receipt"]["execution"] == 1:
        first = _check_ring_execution(exec_dir.parent / "exec-0", admitted)
        if first["receipt"]["ended"] != "complete" or not first["halts"]:
            raise ValueError(f"{exec_dir}: execution 1 follows only a complete execution 0 with a watchdog halt")
        _reconcile_rerun(exec_dir, checked, first["halts"])
    elif checked["receipt"]["stop"] in ("hang", "watchdog_stop"):
        raise ValueError(f"{exec_dir}: execution 0 never stops on a watchdog expiry")
    return _ring_report(checked, resamples)


def _reconcile_rerun(exec_dir: Path, checked: dict[str, Any], first_expired: list[int]) -> None:
    """The Rust read_execution's rerun rule (PR4 round A4 item D, the one precedence the writer shares):
    the rerun stops at its first event in logical game order. A watchdog expiry stops it at that game, the
    last row, named by its stop record as `hang` (a game execution 0 expired on) or `watchdog_stop`. A
    process death stops it at the game that died; a death and an expiry of the same game resolve to the
    death (its game never finalized). So a halt in the finalized prefix is always the rerun's one stop:
    with a process-death stop, the prefix holds no halt."""
    halts, stop_kind, observed = checked["halts"], checked["receipt"]["stop"], checked["observed"]
    watchdog_stop = stop_kind in ("hang", "watchdog_stop")
    if not halts:
        resolved = not watchdog_stop
    elif len(halts) == 1 and watchdog_stop:
        resolved = (observed > 0 and halts[0] == observed - 1
                    and stop_kind == ("hang" if halts[0] in first_expired else "watchdog_stop"))
    else:
        resolved = False
    if not resolved:
        raise ValueError(f"{exec_dir}: execution 1's watchdog expiry is not resolved by its stop record against "
                         "execution 0's halts")


def _check_ring_execution(exec_dir: Path, admitted: dict[str, Any]) -> dict[str, Any]:
    """One ring execution validated whole (the Rust read_execution), before any report."""
    # PR4 round B3: the execution slot is a directory by its own metadata, never a followed link.
    if not stat.S_ISDIR(os.lstat(exec_dir).st_mode):
        raise ValueError(f"{exec_dir} is not a directory")
    entries = list(exec_dir.iterdir())
    if any(path.is_symlink() or not path.is_file() for path in entries):
        raise ValueError(f"{exec_dir}: an entry is not a file")
    # PR4 round A3 item 6: the publisher's staging name for the receipt, beside the verified receipt,
    # is its known debris (#1162's rule); any other name is still refused below.
    names = {path.name for path in entries if _publisher_stage_target(path.name) != "execution.json"}
    receipt_raw = pod_record.read_regular(exec_dir / "execution.json")
    receipt = _keys(_strict_json(receipt_raw, "execution.json"), CALIBRATION_EXECUTION_KEYS,
                    f"{exec_dir}/execution.json")
    # PR4 round A4 item A: typed and canonical, as the Rust reader decodes and compares it.
    if (not all(isinstance(receipt[k], str) for k in ("schema", "namespace", "run", "watchdog", "binary"))
            or not all(_u64(receipt[k]) for k in ("execution", "planned_games", "observed_games"))
            or receipt["ended"] not in ("complete", "interrupted", "watchdog_stop")
            or not (receipt["stop"] is None or isinstance(receipt["stop"], str))
            or not isinstance(receipt["watchdog_halts"], list) or not all(_u64(h) for h in receipt["watchdog_halts"])
            or not isinstance(receipt["files"], dict)
            or not all(isinstance(v, str) for v in receipt["files"].values())):
        raise ValueError(f"{exec_dir}: execution.json's fields are not of their types")
    # PR4 round B2 (Neon finding 4): nested objects in the order Rust re-encodes them.
    _check_canonical(receipt_raw, {**receipt,
                                   "pilot": _canonical_pilot(receipt["pilot"], f"{exec_dir}/execution.json"),
                                   "files": _canonical_files(receipt["files"], f"{exec_dir}/execution.json")},
                     f"{exec_dir}/execution.json")
    run, execution = receipt["run"], receipt["execution"]
    if (receipt["schema"] != CALIBRATION_EXECUTION_SCHEMA or receipt["namespace"] != CALIBRATION_NAMESPACE
            or exec_dir.parent.name != run or exec_dir.name != f"exec-{execution}"):
        raise ValueError(f"{exec_dir}: execution.json is not this run's calibration receipt")
    pilot = receipt["pilot"]
    if receipt["binary"] != admitted["binary"] or pilot != admitted["pilot"]:
        raise ValueError(f"{exec_dir}: the receipt names another pilot or binary than the admitted P1 and "
                         "launcher")
    hashed = {"games.jsonl", "pilot_path.json"} | ({"stop.json"} if receipt["stop"] is not None else set())
    allowed = hashed | {"execution.json", "timing.jsonl", "diagnostics.jsonl"}
    if receipt["stop"] == "process_death":
        allowed.add("stop.error.txt")
    if not names <= allowed or not (hashed | {"execution.json", "timing.jsonl"}) <= names \
            or set(receipt["files"]) != hashed:
        raise ValueError(f"{exec_dir}: its listing differs from the receipt's files")
    for name, digest in receipt["files"].items():
        if hashlib.sha256(pod_record.read_regular(exec_dir / name)).hexdigest() != digest:
            raise ValueError(f"{exec_dir}/{name} differs from its receipt")
    raw_rows = pod_record.read_regular(exec_dir / "games.jsonl")
    if raw_rows and not raw_rows.endswith(b"\n"):
        raise ValueError(f"{exec_dir}: games.jsonl ends inside a row")
    rows = [check_calibration_line(_strict_json(line, "games.jsonl"), f"{exec_dir}/games.jsonl row {index}")
            for index, line in enumerate(raw_rows.split(b"\n")[:-1])]
    for expected, row in enumerate(rows):
        if (row["schema"] != CALIBRATION_LINE_SCHEMA or row["index"] != expected or row["run"] != run
                or row["execution"] != execution):
            raise ValueError(f"{exec_dir}: line {expected} is not this execution's game {expected}")
    planned = EXPECTED_GAMES["B"]
    observed = len(rows)
    # PR4 round B4 (Neon class A 1): stop_kind is an Option, absent in a row Rust accepts.
    halts = [row["index"] for row in rows if row.get("stop_kind") == CALIBRATION_WATCHDOG_STOP_KIND]
    disposition = _watchdog_disposition(execution, receipt["ended"], receipt["stop"], halts)
    if (receipt["planned_games"] != planned or receipt["observed_games"] != observed
            or receipt["watchdog_halts"] != halts or receipt["watchdog"] != disposition):
        raise ValueError(f"{exec_dir}: the receipt's counts, expired games or watchdog disposition differ "
                         "from games.jsonl")
    stop = None
    if receipt["stop"] is not None:
        stop_raw = pod_record.read_regular(exec_dir / "stop.json")
        stop = _keys(_strict_json(stop_raw, "stop.json"), CALIBRATION_STOP_KEYS, f"{exec_dir}/stop.json")
        if (not all(isinstance(stop[k], str) for k in ("schema", "namespace", "run", "kind"))
                or not all(_u64(stop[k]) for k in ("execution", "game", "observed_games"))):
            raise ValueError(f"{exec_dir}: stop.json's fields are not of their types")
        # PR4 round B2 (Neon finding 4): the firing typed and in its struct's order.
        firing = None if stop["firing"] is None else _canonical_firing(stop["firing"], f"{exec_dir}/stop.json")
        _check_canonical(stop_raw, {**stop, "firing": firing}, f"{exec_dir}/stop.json")
        kind = stop["kind"]
        placed = {"process_death": observed <= stop["game"] < planned,
                  "hang": observed > 0 and stop["game"] == observed - 1,
                  "watchdog_stop": observed > 0 and stop["game"] == observed - 1,
                  "tripwire": stop["game"] < observed == planned}.get(kind, False)
        ended = "watchdog_stop" if kind in ("hang", "watchdog_stop") else "interrupted"
        if (stop["schema"] != CALIBRATION_STOP_SCHEMA or stop["namespace"] != CALIBRATION_NAMESPACE
                or kind != receipt["stop"] or stop["run"] != run or stop["execution"] != execution
                or stop["observed_games"] != observed or (stop["firing"] is not None) != (kind == "tripwire")
                or receipt["ended"] != ended or not placed):
            raise ValueError(f"{exec_dir}: stop.json does not belong to this execution's rows")
    elif receipt["ended"] != "complete" or observed != planned:
        raise ValueError(f"{exec_dir}: an execution without a stop record plays every game")
    side_raw = pod_record.read_regular(exec_dir / "pilot_path.json")
    side = check_pilot_path_sidecar(_strict_json(side_raw, "pilot_path.json"), f"{exec_dir}/pilot_path.json")
    _check_canonical(side_raw, side, f"{exec_dir}/pilot_path.json")
    sampled = sum(1 for row in rows if seed(["pilot-sample", CALIBRATION_NAMESPACE, run, 0, row["index"]])
                  % M5_SAMPLE_DENOM == 0)
    if (side["schema"] != PILOT_PATH_SCHEMA or side["namespace"] != CALIBRATION_NAMESPACE or side["run"] != run
            or side["pilot"] != pilot or side["sample_denom"] != M5_SAMPLE_DENOM or side["total_games"] != observed
            or side["sampled_games"] != sampled
            or sum(side["chosen_by_card"].values()) + side["chosen_null"] != side["sampled_decisions"]):
        raise ValueError(f"{exec_dir}: pilot_path.json disagrees with the rows")
    return {"receipt": receipt, "rows": rows, "halts": halts, "observed": observed, "planned": planned,
            "disposition": disposition, "stop": stop, "pilot": pilot}


def _ring_report(checked: dict[str, Any], resamples: int) -> dict[str, Any]:
    """The D12 report of a ring execution validated whole by _check_ring_execution."""
    receipt, rows, halts, observed = checked["receipt"], checked["rows"], checked["halts"], checked["observed"]
    planned, disposition, stop, pilot = checked["planned"], checked["disposition"], checked["stop"], checked["pilot"]
    run, execution = receipt["run"], receipt["execution"]
    # A3: only this execution's own stop record interrupts the ring. A watchdog disposition is reported
    # as itself: execution 0's halts void it until its rerun, and the rerun's stop is also its record's.
    interruption: str | None = stop["kind"] if stop is not None else None
    void_reason = interruption or ("watchdog_rerun_pending" if disposition == "rerun_pending" else None)
    halted_rows = [row for row in rows if halted(row)]
    counts = common(rows) if rows else {"halted_by_stop_kind": {}, "stop_kind_mismatches": []}
    charged = sum(1 for row in halted_rows if culprit_seat(row) is not None)
    standing = void_reason is None and observed == planned
    summary = summarise(rows, resamples) if standing else None
    if summary is not None:
        summary["label"] = f"D12 ring played by P1 (checkpoint {pilot['pin']}, decoding {pilot['decoding']})"
    draw_spread = summary["treatments"]["draw"]["sigma_d"] if summary is not None else None
    q8 = q8_sizing(draw_spread, observed=observed, halted=len(halted_rows), interruption=void_reason)
    return {
        "schema": "mtg-kernel-m5-calibration-summary/v1",
        "namespace": receipt["namespace"],
        "run": run,
        "execution": execution,
        "planned": planned,
        "observed": observed,
        "missing": planned - observed,
        "completed": observed - len(halted_rows),
        "halted": len(halted_rows),
        "halted_by_stop_kind": counts["halted_by_stop_kind"],
        "stop_kind_mismatches": counts["stop_kind_mismatches"],
        "halts_charged_to_a_deck": charged,
        "halts_uncharged": len(halted_rows) - charged,
        "halt_share": _exact(Fraction(len(halted_rows), planned)),
        "interruption": interruption,
        "watchdog": disposition,
        "void_reason": void_reason,
        "stop": stop,
        "void": q8 is None,
        "q8": q8.to_record() if q8 is not None else None,
        "summary": summary,
    }


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def summarise(rows: Sequence[dict[str, Any]], resamples: int = RESAMPLES) -> dict[str, Any]:
    part = check_rows(rows)
    out = summarise_a(rows, resamples) if part == "A" else summarise_b(rows, resamples)
    out["expected_games"] = EXPECTED_GAMES[part]
    out["complete"] = len(rows) == EXPECTED_GAMES[part]
    if part == "A" and not out["complete"]:
        # The note's reading is for the declared 400 pairs only.
        out["reading_if_complete"] = out["reading"]
        out["reading"] = "incomplete"
    out["label"] = "shakedown under the uniform-legal pilot"
    return out


def main(argv: Iterable[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--games", type=Path)
    source.add_argument("--calibration", type=Path)
    parser.add_argument("--record", type=Path)
    parser.add_argument("--m5-manifest", type=Path, help="with --calibration: the pinned M5-MANIFEST.md")
    parser.add_argument("--m5-manifest-sha256", help="with --calibration: its pin")
    parser.add_argument("--build-record", type=Path,
                        help="with --calibration: the build record its m5_build entry binds")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.calibration is not None:
        if args.record is not None:
            raise SystemExit("--record belongs to --games")
        if args.m5_manifest is None or args.m5_manifest_sha256 is None or args.build_record is None:
            raise SystemExit("--calibration reads the admitted identities: --m5-manifest, --m5-manifest-sha256 "
                             "and --build-record")
        admitted = m5_admitted_identities(args.m5_manifest, args.m5_manifest_sha256,
                                          pod_record.read_regular(args.build_record))
        report = calibration_summary(args.calibration, admitted=admitted)
        if args.out.exists():
            raise SystemExit(f"{args.out} exists; the summary is written fresh")
        args.out.write_text(json.dumps(report, indent=1, sort_keys=True) + "\n", encoding="utf-8", newline="\n")
        print(json.dumps({"run": report["run"], "execution": report["execution"], "observed": report["observed"],
                          "interruption": report["interruption"], "void": report["void"]}))
        return 0
    rows = read_lines(args.games)
    summary = summarise(rows)
    summary["games_file_sha256"] = hashlib.sha256(pod_record.read_regular(args.games)).hexdigest()
    if args.record is not None:
        record = _strict_json(pod_record.read_regular(args.record), str(args.record))
        if record.get("part") != summary["part"]:
            raise SystemExit(f"run record is part {record.get('part')!r}, lines are part {summary['part']!r}")
        summary["run_record"] = {
            key: record.get(key)
            for key in ("binary", "card_db_hash", "fence_sha256", "caps", "seed_namespace", "seeds")
        }
    if args.out.exists():
        raise SystemExit(f"{args.out} exists; the summary is written fresh")
    args.out.write_text(json.dumps(summary, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    brief = {"part": summary["part"], "games": summary["games"], "halt_share": summary["halt_share"]}
    if summary["part"] == "A":
        brief["reading"] = summary["reading"]
        brief["treatments"] = {k: [v["mean_pair_score"], v["lower"], v["upper"]] for k, v in summary["treatments"].items()}
    else:
        brief["sigma_d"] = {
            k: [v["sigma_d"], v["sigma_d_lower"], v["sigma_d_upper"]] for k, v in summary["treatments"].items()
        }
    print(json.dumps(brief))
    return 0


if __name__ == "__main__":
    sys.exit(main())
