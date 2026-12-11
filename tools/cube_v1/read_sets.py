"""Read sets: manifests, executions, prep acceptance, look allocation, restarts and frozen panels.

Implements, for the readers (D7), read plan v3: v1 sections 5 and 7 with the v2 and v3 deltas.

- A set is one directory <root>/<namespace>/<run>/<set>/ with manifest.json, its plan or request
  files and one exec-<e>/ directory per execution.
- Plan sets: execution e = 0, and e = 1 only as the single watchdog rerun (A6.7). The chosen
  execution follows section 7; a watchdog stop or an interruption voids the read.
- Prep sets (v2 change 1): a unit counts as completed in an execution only with a valid marker
  exec-<e>/done/<unit>.json naming exactly the unit's output files with matching hashes. Every
  completed unit must be byte-identical across all executions; a difference stops the set. The
  accepted execution is the lowest-numbered one whose receipt passes v1's checks and whose listed
  units all carry valid markers equal to the receipt.
- Frozen panels (v2 change 2): pinned-panel checks apply to every dose and d13 set except the
  stage-1 prep set `prep-panel`, which its receipt rules alone check.

Marker format (written by D5, read here): {"unit": u, "files": [{"file": "prep/unit-<u>.json",
"sha256": h}]}, the files of the unit in the plan's unit layout, in that order.
"""

from __future__ import annotations

import hashlib
import json
import math
import os
import stat
from pathlib import Path
import re
import subprocess
import sys
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))

import deal  # noqa: E402
import pod_record  # noqa: E402
import read_plans  # noqa: E402

PLAN_RECEIPT_KEYS = ("execution", "plan_set_sha256", "binary", "platform", "ended", "records")
PREP_RECEIPT_KEYS = ("execution", "plan_set_sha256", "binary", "platform", "ended", "outputs")
M5_PREP_RECEIPT_KEYS = ("execution", "plan_set_sha256", "binary", "ended", "outputs")
RECEIPT_RECORD_KEYS = ("pod_index", "sha256", "status")
RECEIPT_OUTPUT_KEYS = ("unit", "sha256", "status")
MARKER_KEYS = ("unit", "files")
MARKER_FILE_KEYS = ("file", "sha256")
WATCHDOG_STOP_KIND = "terminal:watchdog"


class SetError(ValueError):
    """A set, execution, receipt or panel the readers refuse."""


def _regular(path: Path) -> None:
    """PR4 round A4 item A: a store file is a regular file by its own metadata, checked before any open (a
    link, a folder or a FIFO is not), as the Rust require_regular_file checks it."""
    try:
        mode = os.lstat(path).st_mode
    except OSError as exc:
        raise SetError(f"{path}: {exc}") from exc
    if not stat.S_ISREG(mode):
        raise SetError(f"{path} is not a regular file")


def _set_object(value: Any, path: str, keys: tuple[str, ...]) -> dict[str, Any]:
    """PR5 (PR4 round B5 advisory): a receipt or execution record's frozen keys, refused as a SetError, as
    _load_prep_receipt wraps pod_record's RecordError; pod records themselves keep RecordError."""
    try:
        return pod_record._object(value, path, keys)
    except pod_record.RecordError as exc:
        raise SetError(str(exc)) from exc


def _read_regular(path: Path) -> bytes:
    """PR4 round B3: the one read path of a set file or input (pod_record.read_regular's rule), refused as a
    SetError when its own metadata shows no regular file or cannot be read."""
    _regular(path)
    return Path(path).read_bytes()


def _sha_file(path: Path) -> str:
    return hashlib.sha256(_read_regular(path)).hexdigest()


def _load(path: Path) -> Any:
    """PR4 round A2 finding 9: every JSON input through the one strict reader (round A4: a regular file)."""
    try:
        return read_plans.strict_loads(_read_regular(path))
    except (OSError, ValueError) as exc:
        if isinstance(exc, SetError):
            raise
        raise SetError(f"{path.name}: unreadable JSON ({exc})") from exc


def _range(value: Any, label: str) -> list[int]:
    if not (isinstance(value, list) and len(value) == 2 and all(type(v) is int and v >= 0 for v in value)
            and value[0] <= value[1]):
        raise SetError(f"{label} must be [first, end) with first <= end")
    return value


# ---------------------------------------------------------------------------------------------
# Manifests


# PR4 round A4 item A: the Rust manifest parser's family tables (PlanFamily, PrepFamily).
_PLAN_FAMILY_NAMESPACES = {
    "aa": ("read-d8-aa",), "a": ("read-gate-a",), "a_early": ("read-early-a",), "size_a": ("size-gate-a",),
    "size_a_early": ("size-early-a",), "a_one": ("read-gate-a-one",), "a_early_one": ("read-early-a-one",),
    "a_all": ("read-gate-a-all",), "a_early_all": ("read-early-a-all",), "b": ("read-gate-b",),
    "c": ("read-gate-c",), "size_b": ("size-gate-b",), "size_c": ("size-gate-c",),
    "dose": ("dose-d8", "dose-m5"), "d13": ("panel-k1",),
}
_PLAN_FAMILIES_WITH_PREP = ("b", "c", "size_b", "size_c", "dose", "d13")
_PREP_FAMILY_NAMESPACES = {
    "b_c": ("read-gate-pools",), "b": (), "c": (), "size_b": ("size-gate-b",), "size_c": ("size-gate-c",),
    "dose": ("dose-d8", "dose-m5"), "d13": ("panel-k1",),
}
_PANEL_FAMILIES = ("dose", "d13")


def _check_manifest_fields(man: dict[str, Any]) -> None:
    """PR4 round A4 item A: every manifest field typed as the Rust parse_and_validate_manifest_json types it:
    strings, digests, look, ranges (first < end), the family's namespace, prep and panel pattern, the entries
    and the executions."""
    def u64(value: Any) -> bool:
        return type(value) is int and 0 <= value <= pod_record.U64

    def sha_or_null(value: Any) -> bool:
        return value is None or read_plans._is_sha(value)

    def strict_range(value: Any) -> bool:
        return (isinstance(value, list) and len(value) == 2 and all(u64(v) for v in value)
                and value[0] < value[1])

    def fail(message: str) -> None:
        raise SetError(f"manifest: {message}")

    family, ns, set_name = man["family"], man["namespace"], man["set"]
    if not (isinstance(family, str) and isinstance(ns, str) and re.fullmatch(r"[a-z0-9-]+", ns)
            and isinstance(set_name, str) and set_name):
        fail("family, namespace and set are strings, the namespace a token and the set non-empty")
    if not read_plans._is_sha(man["declaration_sha256"]):
        fail("declaration_sha256 is a sha256")
    look = man["look"]
    if not (look is None or (type(look) is int and look in (1, 2))):
        fail("look is null, 1 or 2")
    if not strict_range(man["units"]) or not (man["reserved"] is None or strict_range(man["reserved"])):
        fail("units and reserved are [first, end) with first < end")
    if not isinstance(man["retired"], list) or not all(strict_range(r) for r in man["retired"]):
        fail("retired holds [first, end) ranges with first < end")
    if not sha_or_null(man["pools_with"]) or (look == 2) != (man["pools_with"] is not None):
        fail("pools_with is a sha256 exactly when look is 2")
    if not sha_or_null(man["panel_sha256"]):
        fail("panel_sha256 is null or a sha256")
    for key in ("prep_set", "replaces"):
        if not (man[key] is None or isinstance(man[key], str)):
            fail(f"{key} is null or a string")
    panel = man["panel_sha256"] is not None
    if man["kind"] == "plans":
        if family not in _PLAN_FAMILY_NAMESPACES:
            fail(f"unknown plan family {family!r}")
        if ns != read_plans.TEST and ns not in _PLAN_FAMILY_NAMESPACES[family]:
            fail(f"namespace {ns!r} is invalid for family {family!r}")
        if (family in _PLAN_FAMILIES_WITH_PREP) != (man["prep_set"] is not None):
            fail("prep_set's null pattern disagrees with the family")
        if (family in _PANEL_FAMILIES) != panel:
            fail("panel_sha256 is required for dose and d13 plan sets and null otherwise")
    else:
        if family not in _PREP_FAMILY_NAMESPACES:
            fail(f"unknown prep family {family!r}")
        if ns != read_plans.TEST and ns not in _PREP_FAMILY_NAMESPACES[family]:
            fail(f"namespace {ns!r} is invalid for prep family {family!r}")
        if man["prep_set"] is not None:
            fail("prep_set is null on prep manifests")
        base = read_plans.fixture_base(set_name) if ns == read_plans.TEST else None
        name = set_name[len(base) + 1:] if base and set_name.startswith(base + "-") else set_name
        if name == "prep-panel" or name.startswith("prep-panel-restart-"):
            if family not in _PANEL_FAMILIES or panel:
                fail("prep-panel has family dose or d13 and panel_sha256 null")
        elif (family in _PANEL_FAMILIES) != panel:
            fail("panel_sha256 is required for dose and d13 prep sets other than prep-panel, null otherwise")
    previous = None
    for i, entry in enumerate(man["plans"]):
        index = entry.get("pod_index" if man["kind"] == "plans" else "unit") if isinstance(entry, dict) else None
        if not u64(index) or (previous is not None and index <= previous):
            fail(f"plans[{i}] has a u64 index above the one before it")
        previous = index
        if not read_plans._is_sha(entry.get("sha256")):
            fail(f"plans[{i}].sha256 is a sha256")
    for i, entry in enumerate(man["executions"]):
        expired = entry.get("expired_games") if isinstance(entry, dict) else None
        if not u64(entry.get("execution")) or entry.get("reason") not in ("first", "watchdog_rerun", "prep_retry"):
            fail(f"executions[{i}] has a u64 execution and a known reason")
        if not (isinstance(expired, list)
                and all(isinstance(pair, list) and len(pair) == 2 and all(u64(v) for v in pair) for pair in expired)):
            fail(f"executions[{i}].expired_games holds [pod_index, game] pairs")
        if not read_plans._is_sha(entry.get("binary")):
            fail(f"executions[{i}].binary is a sha256")
        if not (isinstance(entry.get("platform"), str) and entry["platform"]):
            fail(f"executions[{i}].platform is a non-empty string")
        if man["kind"] == "prep" and expired:
            fail("prep executions have no expired games")


def load_manifest(set_dir: Path) -> dict[str, Any]:
    """manifest.json with strict keys, schema, set name, entry files and plan_set_sha256."""
    set_dir = Path(set_dir)
    man = _load(set_dir / "manifest.json")
    try:
        man = pod_record._object(man, "manifest", read_plans.MANIFEST_KEYS)
    except pod_record.RecordError as exc:
        raise SetError(str(exc)) from exc
    if man["schema"] != read_plans.PLAN_SCHEMA or man["interfaces"] != read_plans.INTERFACES:
        raise SetError(f"manifest schema or interfaces unknown: {man['schema']!r}, {man['interfaces']!r}")
    if man["kind"] not in ("plans", "prep"):
        raise SetError("manifest kind is plans or prep")
    if (set_dir.name, set_dir.parent.name, set_dir.parent.parent.name) != (man["set"], man["run"], man["namespace"]):
        raise SetError("the set directory is not <namespace>/<run>/<set> of its manifest")
    try:
        read_plans.check_run(man["namespace"], man["run"])
        read_plans.check_set_name(man["namespace"], man["family"], man["set"])
    except read_plans.PlanError as exc:
        raise SetError(str(exc)) from exc
    _range(man["units"], "manifest.units")
    if man["reserved"] is not None:
        _range(man["reserved"], "manifest.reserved")
    for r in man["retired"]:
        _range(r, "manifest.retired entry")
    try:
        read_plans.check_d8_v3_manifest_shape(man)
    except read_plans.PlanError as exc:
        raise SetError(str(exc)) from exc
    index_key = "pod_index" if man["kind"] == "plans" else "unit"
    folder, stem = ("plans", "pod") if man["kind"] == "plans" else ("requests", "unit")
    for i, entry in enumerate(man["plans"]):
        pod_record._object(entry, f"manifest.plans[{i}]", (index_key, "file", "sha256"))
        if entry["file"] != f"{folder}/{stem}-{entry[index_key]}.json":
            raise SetError(f"manifest entry {i} names file {entry['file']!r}")
    if man["plan_set_sha256"] != read_plans.plan_set_sha256(man["plans"]):
        raise SetError("plan_set_sha256 does not match the manifest's plans")
    for i, entry in enumerate(man["executions"]):
        # Live prep execution entries carry claim_id as the 6th key after platform (read plan v2 change 1,
        # aligned with D5). Test-namespace prep entries keep the 5-key form and also accept the 6-key form;
        # played-set execution entries keep the 5-key form.
        if man["kind"] == "prep" and (
            man["namespace"] != read_plans.TEST
            or (isinstance(entry, dict) and len(entry) == len(read_plans.PREP_EXECUTION_ENTRY_KEYS))
        ):
            expected_keys = read_plans.PREP_EXECUTION_ENTRY_KEYS
        else:
            expected_keys = read_plans.EXECUTION_ENTRY_KEYS
        try:
            pod_record._object(entry, f"manifest.executions[{i}]", expected_keys)
        except pod_record.RecordError as exc:
            raise SetError(str(exc)) from exc
        if "claim_id" in entry:
            claim_id = entry["claim_id"]
            if not isinstance(claim_id, str) or not claim_id.strip():
                raise SetError(f"manifest.executions[{i}].claim_id must be a non-empty string")
        if entry["execution"] != i:
            raise SetError("execution entries are numbered from 0 in order")
        allowed = ("first",) if i == 0 else (("prep_retry",) if man["kind"] == "prep" else ("watchdog_rerun",))
        if entry["reason"] not in allowed:
            raise SetError(f"execution {i} has reason {entry['reason']!r}")
    if man["kind"] == "plans" and len(man["executions"]) > 2:
        raise SetError("a plan set has at most executions 0 and 1")
    _check_manifest_fields(man)
    return man


def load_entries(set_dir: Path, man: dict[str, Any]) -> dict[int, tuple[Any, str]]:
    """The plan or request files: exactly the listed files, each hashing to its entry."""
    set_dir = Path(set_dir)
    index_key = "pod_index" if man["kind"] == "plans" else "unit"
    folder = "plans" if man["kind"] == "plans" else "requests"
    listed = {e["file"] for e in man["plans"]}
    # PR4 round B2 (Neon advisory 2): every name, dotfiles included, as the Rust read_dir lists them.
    present = {f"{folder}/{name}" for name in _names_if_present(set_dir / folder)}
    if listed != present:
        raise SetError(f"{folder}/ holds {sorted(present - listed)} unlisted, lacks {sorted(listed - present)}")
    out = {}
    for entry in man["plans"]:
        path = set_dir / entry["file"]
        if _sha_file(path) != entry["sha256"]:
            raise SetError(f"{entry['file']} does not hash to its manifest entry")
        out[entry[index_key]] = (_load(path), entry["sha256"])
    return out


# ---------------------------------------------------------------------------------------------
# Prep sets (v1 section 5 with v2 change 1)


def _valid_marker(exec_dir: Path, unit: int) -> str | None:
    """The output hash of a unit completed in this execution, or None if its marker is absent or
    invalid (missing or extra files, non-u64 unit, or a hash that does not match)."""
    marker_path = exec_dir / "done" / f"{unit}.json"
    if not marker_path.exists():
        return None
    try:
        marker = pod_record._object(_load(marker_path), "marker", MARKER_KEYS)
        marker_unit = marker["unit"]
        if type(marker_unit) is not int or not (0 <= marker_unit <= pod_record.U64) or marker_unit != unit:
            return None
        files = marker["files"]
        expected = [f"prep/unit-{unit}.json"]
        if not isinstance(files, list) or [
                pod_record._object(f, "marker.file", MARKER_FILE_KEYS)["file"] for f in files] != expected:
            return None
        sha = files[0]["sha256"]
        if not read_plans._is_sha(sha):
            return None
        path = exec_dir / expected[0]
        if not path.exists() or _sha_file(path) != sha:
            return None
        return sha
    except (pod_record.RecordError, SetError, KeyError, TypeError):
        return None


def accept_prep_set(set_dir: Path, man: dict[str, Any] | None = None, *,
                    expected_pins: Any = None, expected_picker: Any = None,
                    expected_builders: dict[str, Any] | None = None) -> dict[str, Any]:
    """The accepted execution of a prep set and its outputs {unit: (result, sha256)}."""
    set_dir = Path(set_dir)
    man = man or load_manifest(set_dir)
    if man["kind"] != "prep":
        raise SetError("not a prep set")
    requests = load_entries(set_dir, man)
    first_bindings = None
    for unit, (request, _) in sorted(requests.items()):
        try:
            read_plans.check_prep_request(
                request, expected_pins=expected_pins, expected_picker=expected_picker,
                expected_builders=expected_builders,
            )
            b = read_plans.prep_request_bindings(request)
        except (read_plans.PlanError, pod_record.RecordError) as exc:
            raise SetError(f"request of unit {unit}: {exc}") from exc
        if first_bindings is None:
            first_bindings = b
        elif b != first_bindings:
            raise SetError(f"prep request unit {unit} bindings differ from unit {min(requests)}")
    units = sorted(requests)
    first, end = man["units"]
    if units != list(range(first, end)):
        raise SetError("the prep manifest lists one request per unit of its range")
    # PR4 round B2 (Neon finding 3, advisory 2): every attempt, found by name whatever its type, has a manifest
    # entry, and the attempts are exec-0, exec-1, ... without gaps, exactly as the Rust accept_prep_execution
    # reconciles them; an unmanifested attempt, with or without a receipt, is refused.
    attempts = _attempted_by_name(set_dir)
    if attempts != list(range(len(attempts))):
        raise SetError("execution directories are exec-0, exec-1, ... without gaps")
    if len(attempts) > len(man["executions"]):
        raise SetError("an execution directory has no manifest entry")
    exec_dirs = [set_dir / f"exec-{e}" for e in attempts]
    # PR4 round B3: each execution slot is a directory by its own metadata, or the set is refused at once,
    # never passed over for a later execution (the Rust accept_prep_execution).
    for exec_dir in exec_dirs:
        _exec_receipt_present(exec_dir)
    # Byte identity across every attempt: a unit's completed outputs must agree.
    completed: dict[int, dict[int, str]] = {}
    for e, exec_dir in enumerate(exec_dirs):
        for unit in units:
            sha = _valid_marker(exec_dir, unit)
            if sha is not None:
                completed.setdefault(unit, {})[e] = sha
    for unit, by_exec in completed.items():
        if len(set(by_exec.values())) > 1:
            raise SetError(f"determinism failure: unit {unit} differs across executions {sorted(by_exec)}; "
                           "the set stops for a fix")
    reasons = []
    for e, exec_dir in enumerate(exec_dirs):
        reason = _prep_receipt_problem(exec_dir, man, e, units, requests)
        if reason is None:
            outputs = {u: (_load(exec_dir / "prep" / f"unit-{u}.json"), completed[u][e]) for u in units}
            for unit, (result, _) in outputs.items():
                try:
                    read_plans.check_prep_result(result, requests[unit][0], requests[unit][1])
                except (read_plans.PlanError, pod_record.RecordError) as exc:
                    raise SetError(f"prep result of unit {unit}: {exc}") from exc
            return {"execution": e, "outputs": outputs, "requests": requests, "manifest": man}
        reasons.append(f"exec-{e}: {reason}")
    raise SetError("no accepted prep execution: " + "; ".join(reasons or ["none ran"]))


def _prep_receipt_problem(exec_dir: Path, man: dict[str, Any], e: int, units: list[int],
                          requests: dict[int, tuple[Any, str]]) -> str | None:
    path = exec_dir / "execution.json"
    try:
        if not _exec_receipt_present(exec_dir):
            return "no receipt"
    except SetError as exc:
        return str(exc)
    # PR4 round A2 (advisory): a dose-m5 prep receipt names no platform; its manifest entry does.
    m5 = man["namespace"] in read_plans.M5_RESTART_NAMESPACES
    try:
        rec = pod_record._object(_load(path), "execution", M5_PREP_RECEIPT_KEYS if m5 else PREP_RECEIPT_KEYS)
    except (pod_record.RecordError, SetError) as exc:
        return str(exc)
    entry = man["executions"][e]
    mine = (rec["execution"], rec["binary"]) + (() if m5 else (rec["platform"],))
    if mine != (e, entry["binary"]) + (() if m5 else (entry["platform"],)):
        return "receipt differs from its manifest entry"
    if rec["plan_set_sha256"] != man["plan_set_sha256"]:
        return "receipt names another plan set"
    if rec["ended"] != "complete":
        return f"ended {rec['ended']!r}"
    listed = [o.get("unit") for o in rec["outputs"]] if isinstance(rec["outputs"], list) else None
    if listed is None or sorted(listed) != units or len(set(listed)) != len(listed):
        return "outputs do not list every unit exactly once"
    # PR4 round B2 (Neon advisory 2): every name, dotfiles included, as the Rust read_dir lists them.
    prep_files = set(_names_if_present(exec_dir / "prep"))
    if prep_files != {f"unit-{u}.json" for u in units}:
        return "prep/ holds other files than the listed outputs"
    for out in rec["outputs"]:
        try:
            pod_record._object(out, "output", RECEIPT_OUTPUT_KEYS)
        except pod_record.RecordError as exc:
            return str(exc)
        unit = out["unit"]
        if out["status"] != "complete":
            return f"unit {unit} status {out['status']!r}"
        if _sha_file(exec_dir / "prep" / f"unit-{unit}.json") != out["sha256"]:
            return f"unit {unit} does not hash to its entry"
        if _valid_marker(exec_dir, unit) != out["sha256"]:
            return f"unit {unit} lacks a valid completion marker equal to the receipt"
        result = _load(exec_dir / "prep" / f"unit-{unit}.json")
        if not isinstance(result, dict) or result.get("request_sha256") != requests[unit][1]:
            return f"unit {unit} answers another request"
        # PR4 round A4 item A (review item 3): the whole result, against its request, as Rust reads it.
        try:
            read_plans.check_prep_result(result, requests[unit][0], requests[unit][1])
        except (read_plans.PlanError, pod_record.RecordError) as exc:
            return f"unit {unit}: {exc}"
    return None


# ---------------------------------------------------------------------------------------------
# Plan sets: choosing the execution (v1 section 7)


M5_PLAN_RECEIPT_KEYS = ("execution", "plan_set_sha256", "binary", "ended", "records")
M5_SAMPLE_DENOM = 16
PILOT_PATH_SCHEMA = "mtg-kernel-cube-pilot-path/v1"
PILOT_PATH_KEYS = ("schema", "namespace", "run", "segment", "update", "pilot", "sample_denom", "total_games",
                   "sampled_games", "sampled_attempts", "sampled_decisions", "sampled_refused_decisions",
                   "offered_decisions_null", "offered_actions_null", "chosen_null", "offered_decisions_by_card",
                   "offered_actions_by_card", "chosen_by_card")
READ_INTERRUPTION_SCHEMA = "mtg-kernel-cube-read-interruption/v1"
READ_INTERRUPTION_KEYS = ("schema", "namespace", "run", "set", "execution", "kind", "pod_index", "pod_games")
READ_TRIPWIRE_KEYS = ("schema", "namespace", "run", "set", "execution", "planned_games", "observed_games",
                      "game", "pod_index", "pod_game", "firing")


def is_pilot_sample_game(namespace: str, run: str, pod_index: int, game: int, denom: int) -> bool:
    """m4-interfaces/v3 section 4's preselection, the Rust is_pilot_sample_game's twin."""
    return denom > 0 and deal.seed(["pilot-sample", namespace, run, pod_index, game]) % denom == 0


def _m5_execution_checks(exec_dir: Path, man: dict[str, Any], e: int, rec: dict[str, Any],
                         records: dict[int, dict[str, Any]]) -> None:
    """PR4 round A2 finding 7: the one M5 acceptance rule the Rust accept_m5_plan_execution applies, for
    reporting as for history and launch: exact inventories, every pod's pilot-path sidecar against its
    record, and an interrupted execution's one cause reconciled with the planned games."""
    allowed = {"records": True, "timing": True, "pilot_path": True, "diagnostics": True,
               "execution.json": False, "tripwire.json": False, "interruption.json": False}
    for path in [exec_dir / name for name in _names_if_present(exec_dir)]:
        # PR4 round A3 item 6: the shared publisher's known debris, its staging name for the receipt,
        # beside the complete receipt _plan_receipt verified (#1162's rule); anything else is refused.
        want_dir = allowed.get(path.name, False if published_stage_target(path.name) == "execution.json" else None)
        if want_dir is None or path.is_symlink() or path.is_dir() != want_dir or not (want_dir or path.is_file()):
            raise SetError(f"exec-{e}: unexpected entry {path.name!r}")
    pods = [item["pod_index"] for item in rec["records"]]

    def listing(folder: str, want: set[str], optional: bool) -> None:
        # PR4 round A3 item 3 (review item 6): the Rust inventory, file types included: every entry is a
        # regular file, never a folder or a link that merely carries an expected name.
        entries = [exec_dir / folder / name for name in _names_if_present(exec_dir / folder)]
        if any(path.is_symlink() or not path.is_file() for path in entries):
            raise SetError(f"exec-{e}/{folder} holds an entry that is not a regular file")
        have = {path.name for path in entries}
        if not have <= want or (not optional and have != want):
            raise SetError(f"exec-{e}/{folder} holds other files than the receipt's pods")

    listing("records", {f"pod-{i}.json" for i in pods}, False)
    listing("timing", {f"pod-{i}.jsonl" for i in pods}, False)
    listing("diagnostics", {f"pod-{i:06d}.jsonl" for i in pods}, True)
    listing("pilot_path", {f"pod-{i:06d}.json" for i in pods}, False)
    import deck_signal_summary as dss  # local import keeps the module graph acyclic
    for index in pods:
        record = records[index]
        side_path = exec_dir / "pilot_path" / f"pod-{index:06d}.json"
        side_raw = _read_regular(side_path)
        # PR4 round A4 item A: typed (u64 counts) and canonical, as Rust decodes and compares it.
        try:
            side = dss.check_pilot_path_sidecar(_load(side_path), f"exec-{e} pilot_path pod {index}")
            dss._check_canonical(side_raw, side, f"exec-{e} pilot_path pod {index}")
        except ValueError as exc:
            raise SetError(str(exc)) from exc
        sampled = [g for g in record["games"]
                   if is_pilot_sample_game(record["namespace"], record["run"], index, g["game"], M5_SAMPLE_DENOM)]
        if (side["schema"] != PILOT_PATH_SCHEMA or side["namespace"] != record["namespace"]
                or side["run"] != record["run"] or side["segment"] is not None or side["update"] is not None
                or side["pilot"] != record["pilot"] or side["sample_denom"] != M5_SAMPLE_DENOM
                or side["total_games"] != len(record["games"]) or side["sampled_games"] != len(sampled)
                or side["sampled_attempts"] != sum(len(g["attempts"]) for g in sampled)
                or sum(side["chosen_by_card"].values()) + side["chosen_null"] != side["sampled_decisions"]):
            raise SetError(f"exec-{e} pod {index}'s pilot-path sidecar disagrees with its record")
    tripwire = exec_dir / "tripwire.json"
    interruption = exec_dir / "interruption.json"
    if rec["ended"] != "interrupted":
        if tripwire.exists() or interruption.exists():
            raise SetError(f"exec-{e} names an interruption although it ended {rec['ended']}")
        return
    last = records[pods[-1]] if pods else None
    died = (last is not None and last["status"] == "stopped"
            and last["stop"]["attempts"][0]["stop_kind"] == "process_death")
    causes = [died, tripwire.exists(), interruption.exists()]
    if sum(causes) != 1:
        raise SetError(f"exec-{e}: an interrupted execution names exactly one cause: a process death in its "
                       "last pod, its tripwire firing, or a publication failure")
    plans = load_entries(exec_dir.parent, man)
    if tripwire.exists():
        doc = _read_tripwire_record(tripwire, f"exec-{e} tripwire.json")
        sequence = [(index, g["game"]) for index in sorted(plans) for g in plans[index][0]["games"]]
        planned = len(sequence)
        placed = 0 <= doc["game"] < planned and sequence[doc["game"]] == (doc["pod_index"], doc["pod_game"])
        if (doc["schema"] != READ_TRIPWIRE_SCHEMA or (doc["namespace"], doc["run"], doc["set"], doc["execution"])
                != (man["namespace"], man["run"], man["set"], e) or pods != sorted(plans)
                or any(r["status"] != "complete" for r in records.values())
                or doc["planned_games"] != planned or doc["observed_games"] != planned or not placed):
            raise SetError(f"exec-{e}: tripwire.json does not belong to this execution's complete planned games")
    if interruption.exists():
        doc = _read_interruption_record(interruption, f"exec-{e} interruption.json")
        planned = len(plans[pods[-1]][0]["games"]) if pods and pods[-1] in plans else -1
        finished = ((last["status"] == "complete" and len(last["games"]) == planned)
                    or (e == 1 and last["status"] == "stopped"
                        and last["stop"]["attempts"][0]["stop_kind"] == WATCHDOG_STOP_KIND))
        if (doc["schema"] != READ_INTERRUPTION_SCHEMA or (doc["namespace"], doc["run"], doc["set"], doc["execution"])
                != (man["namespace"], man["run"], man["set"], e) or doc["kind"] != "publication_failure"
                or doc["pod_index"] != pods[-1] or doc["pod_games"] != len(last["games"]) or not finished):
            raise SetError(f"exec-{e}: interruption.json does not name this execution's finished last pod")


U64_MAX = 2 ** 64 - 1


def _uint(value: Any, limit: int = U64_MAX) -> bool:
    """A JSON unsigned integer within `limit` (never a bool), as serde reads a Rust u64 or u32."""
    return type(value) is int and 0 <= value <= limit


def _uint_or_null(value: Any) -> bool:
    return value is None or _uint(value)


def _check_tripwire_firing(firing: Any, where: str) -> dict[str, Any]:
    """PR4 round A3 item 3 (review item 6): the typed firing schema, the Rust TripwireFiring and
    TripwireRule (internally tagged by `target`), so a firing is refused at acceptance, never later."""
    keys = {"window", "rule", "games", "denominator", "observed_rate_bits"}
    if not isinstance(firing, dict) or set(firing) != keys:
        raise SetError(f"{where}: firing does not have its typed fields")
    if not (_uint_or_null(firing["window"]) and _uint(firing["games"]) and _uint(firing["denominator"])
            and _uint_or_null(firing["observed_rate_bits"])):
        raise SetError(f"{where}: firing's counts are not typed")
    rule = firing["rule"]
    if not isinstance(rule, dict):
        raise SetError(f"{where}: firing.rule is not an object")
    target = rule.get("target")
    counted = {"target", "min_games", "rate_threshold_bits"}
    if target == "stop_kind":
        ok = (set(rule) == counted | {"stop_kind"} and isinstance(rule["stop_kind"], str)
              and _uint(rule["min_games"]) and _uint_or_null(rule["rate_threshold_bits"]))
    elif target == "card":
        ok = (set(rule) == counted | {"card"} and _uint(rule["card"], 0xFFFF)
              and _uint(rule["min_games"]) and _uint_or_null(rule["rate_threshold_bits"]))
    else:
        ok = target in ("process_death", "hang") and set(rule) == {"target"}
    if not ok:
        raise SetError(f"{where}: firing.rule is not a typed tripwire rule")
    return firing


def canonical_tripwire_firing(firing: Any, where: str) -> dict[str, Any]:
    """A firing typed by _check_tripwire_firing, rebuilt in the key order the Rust TripwireFiring and
    TripwireRule re-encode (the tag first), so a reordered firing fails a canonical comparison as in Rust
    (PR4 round B2: shared by the read tripwire record and the calibration stop record)."""
    _check_tripwire_firing(firing, where)
    rule = firing["rule"]
    canonical_rule = {"target": rule["target"]} | {
        k: rule[k] for k in ("stop_kind", "card", "min_games", "rate_threshold_bits") if k in rule}
    return {"window": firing["window"], "rule": canonical_rule, "games": firing["games"],
            "denominator": firing["denominator"], "observed_rate_bits": firing["observed_rate_bits"]}


def _canonical(path: Path, doc: dict[str, Any], where: str) -> None:
    """PR4 round A4 item A (review item 6): a pinned record is exactly its canonical bytes (the Rust
    to_canonical_pretty_json of its struct), never another encoding of the same values."""
    if (json.dumps(doc, indent=2, ensure_ascii=True) + "\n").encode("utf-8") != _read_regular(path):
        raise SetError(f"{where} is not in its canonical form")


def _read_tripwire_record(path: Path, where: str) -> dict[str, Any]:
    """exec-<e>/tripwire.json, typed whole (the Rust ReadTripwireRecord), in its canonical bytes."""
    doc = _set_object(_load(path), where, READ_TRIPWIRE_KEYS)
    if not (all(isinstance(doc[k], str) for k in ("schema", "namespace", "run", "set"))
            and all(_uint(doc[k]) for k in ("execution", "planned_games", "observed_games", "game", "pod_index"))
            and _uint(doc["pod_game"], 0xFFFFFFFF)):
        raise SetError(f"{where}: its fields are not typed")
    canonical = {k: doc[k] for k in READ_TRIPWIRE_KEYS if k != "firing"} | {
        "firing": canonical_tripwire_firing(doc["firing"], where)}
    _canonical(path, canonical, where)
    return doc


def _read_interruption_record(path: Path, where: str) -> dict[str, Any]:
    """exec-<e>/interruption.json, typed whole (the Rust ReadInterruptionRecord), in its canonical bytes."""
    doc = _set_object(_load(path), where, READ_INTERRUPTION_KEYS)
    if not (all(isinstance(doc[k], str) for k in ("schema", "namespace", "run", "set", "kind"))
            and all(_uint(doc[k]) for k in ("execution", "pod_index", "pod_games"))):
        raise SetError(f"{where}: its fields are not typed")
    _canonical(path, doc, where)
    return doc


def published_stage_target(name: str) -> str | None:
    """The final name a publisher staging file stands for, `.<final>.tmp-<pid>-<seq>` (PR4 round A3 item
    6): the Rust cube_training_driver_v1::published_stage_target's twin, #1162's rule. None otherwise."""
    if not name.startswith("."):
        return None
    target, sep, suffix = name[1:].rpartition(".tmp-")
    pid, dash, seq = suffix.partition("-")

    def digits(text: str) -> bool:
        return text != "" and all(c in "0123456789" for c in text)

    return target if sep and target and dash and digits(pid) and digits(seq) else None


def _present(path: Path) -> bool:
    """Whether `path` names an entry, by its own metadata (a link counts); a failed lookup raises."""
    try:
        os.lstat(path)
    except FileNotFoundError:
        return False
    except OSError as exc:
        raise SetError(f"{path}: {exc}") from exc
    return True


def _names_if_present(folder: Path) -> list[str]:
    """PR4 round B4: the names in `folder`, dotfiles included, the Rust read_dir_if_present's twin: an absent
    folder (a dangling link included) lists none, a link to a folder is listed as that folder, and anything
    else standing there (a regular file, a FIFO) is refused, as listing it fails on every platform."""
    try:
        return os.listdir(folder)
    except FileNotFoundError:
        return []
    except OSError as exc:
        raise SetError(f"{folder}: {exc}") from exc


def _exec_slot_present(exec_dir: Path) -> bool:
    """PR4 round B4 (Neon advisory): whether execution slot exec_dir is present, by its own metadata: absent
    is False, a directory True, anything else (a regular file, a link, dangling or not, a FIFO) refused, as
    the Rust exec_slot_present decides it, before any probe through the slot."""
    try:
        mode = os.lstat(exec_dir).st_mode
    except FileNotFoundError:
        return False
    except OSError as exc:
        raise SetError(f"{exec_dir}: {exc}") from exc
    if not stat.S_ISDIR(mode):
        raise SetError(f"{exec_dir} is not a directory")
    return True


def _exec_receipt_present(exec_dir: Path) -> bool:
    """PR4 round B2 (Neon finding 5): whether the execution directory holds a receipt, probed only once
    exec_dir is a directory by its own metadata; anything else at exec-<e> (a regular file, a link, a FIFO)
    is refused on every platform (the Rust exec_receipt_present's twin). An absent exec_dir holds none."""
    return _exec_slot_present(exec_dir) and _present(Path(exec_dir) / "execution.json")


class _MinusSigned:
    """A JSON integer written with a minus sign, -0 included: never a u64, as both Rust readers read one (the
    JsonParser's I64, serde_json's negative integer or -0.0)."""

    __slots__ = ()


_MINUS_SIGNED = _MinusSigned()


def _json_int(text: str) -> Any:
    return _MINUS_SIGNED if text.startswith("-") else int(text)


def _json_float(text: str) -> float:
    value = float(text)
    if not math.isfinite(value):
        raise ValueError(f"number out of range: {text}")
    return value


def _refuse_lone_surrogates(value: Any) -> None:
    if isinstance(value, str):
        if any(0xD800 <= ord(c) <= 0xDFFF for c in value):
            raise ValueError("a lone surrogate in a string")
    elif isinstance(value, dict):
        for key, item in value.items():
            _refuse_lone_surrogates(key)
            _refuse_lone_surrogates(item)
    elif isinstance(value, list):
        for item in value:
            _refuse_lone_surrogates(item)


def _json_value(raw: bytes, *, later_duplicate_wins: bool) -> Any:
    """PR4 round B5: JSON as the Rust readers read it: UTF-8 (a byte-order mark is no whitespace), no NaN or
    infinity, no number beyond the f64 range, no lone surrogate, and a minus-signed integer never a u64. A
    duplicate member name is refused (the Rust JsonParser) or the later one wins (serde_json's Value). Any
    failure is a ValueError."""
    hook = dict if later_duplicate_wins else read_plans._unique_members
    doc = json.loads(raw.decode("utf-8"), object_pairs_hook=hook, parse_constant=read_plans._refuse_constant,
                     parse_float=_json_float, parse_int=_json_int)
    _refuse_lone_surrogates(doc)
    return doc


def _is_u64(value: Any) -> bool:
    return type(value) is int and 0 <= value <= pod_record.U64


def _plan_receipt_strict(raw: bytes, what: str) -> dict[str, Any]:
    """PR4 round B5: the Rust parse_and_validate_plan_execution_receipt_json's twin: a receipt read whole and
    strictly, a v3 one (no platform) or an older one with its platform, every key in its frozen order and every
    field of its type; anything else is refused."""
    try:
        doc = _json_value(raw, later_duplicate_wins=False)
    except ValueError as exc:
        raise SetError(f"{what}: {exc}") from exc
    v3 = not (isinstance(doc, dict) and "platform" in doc)
    rec = _set_object(doc, what, M5_PLAN_RECEIPT_KEYS if v3 else PLAN_RECEIPT_KEYS)
    if (not _is_u64(rec["execution"]) or not read_plans._is_sha(rec["plan_set_sha256"])
            or not read_plans._is_sha(rec["binary"]) or not (v3 or isinstance(rec["platform"], str))
            or rec["ended"] not in ("complete", "watchdog_stop", "interrupted")
            or not isinstance(rec["records"], list)):
        raise SetError(f"{what}: a field is not of its type")
    for index, item in enumerate(rec["records"]):
        entry = _set_object(item, f"{what}.records[{index}]", RECEIPT_RECORD_KEYS)
        if (not _is_u64(entry["pod_index"]) or not read_plans._is_sha(entry["sha256"])
                or entry["status"] not in ("complete", "stopped")):
            raise SetError(f"{what}.records[{index}]: a field is not of its type")
    return rec


def _attempted_by_name(set_dir: Path) -> list[int]:
    """PR4 round B2 (Neon advisory 2): the executions attempted, by name alone: every entry of set_dir named
    exec-<e> or .supervisor-exec-<e>, dotfiles included, whatever its type and with no link followed, <e> a
    decimal u64; no other name is an attempt (the Rust attempted_by_name's twin)."""
    found = set()
    for name in _names_if_present(set_dir):
        m = re.fullmatch(r"(?:\.supervisor-)?exec-([0-9]+)", name)
        if m and int(m.group(1)) <= pod_record.U64:
            found.add(int(m.group(1)))
    return sorted(found)


def _attempt_indices(set_dir: Path, man: dict[str, Any]) -> list[int]:
    """PR4 round A4 item C (review item 4): the executions declared or attempted, an attempt being any entry
    named exec-<e> or .supervisor-exec-<e> whatever its type (enumerated by name before any type
    filter), the Rust attempt_indices' twin."""
    return sorted({entry["execution"] for entry in man["executions"]} | set(_attempted_by_name(set_dir)))


def execution_attempted(set_dir: Path, e: int) -> bool:
    """PR4 round A3 item 1: execution e was attempted: an entry named exec-<e> or .supervisor-exec-<e>
    exists, even an empty folder (the Rust execution_attempted's twin)."""
    return _present(Path(set_dir) / f"exec-{e}") or _present(Path(set_dir) / f".supervisor-exec-{e}")


def m5_execution_state(set_dir: Path, man: dict[str, Any], e: int) -> dict[str, Any]:
    """PR4 round A3 item 1: the one classification of execution e of a dose-m5 plan set, the Rust
    m5_execution_state's twin (the same JSON): absent; declared (a manifest entry, no attempt folder);
    started (an attempt folder, even empty, and no published receipt); interrupted; published (complete,
    no watchdog halt); void_by_watchdog (execution 0 complete with halts, or the rerun's watchdog_stop,
    with its expired games); void_by_tripwire. A receipt the one M5 acceptance rule refuses raises."""
    set_dir = Path(set_dir)
    if not execution_attempted(set_dir, e):
        return {"state": "declared" if e < len(man["executions"]) else "absent"}
    exec_dir = set_dir / f"exec-{e}"
    if not _exec_receipt_present(exec_dir):
        return {"state": "started"}
    if e >= len(man["executions"]):
        raise SetError(f"exec-{e} has a receipt but no manifest entry")
    accepted = _plan_receipt(exec_dir, man, e, m5_rules=True)
    ended = accepted["receipt"]["ended"]
    expired = _expired(accepted["records"])
    if ended == "interrupted":
        return {"state": "void_by_tripwire" if _present(exec_dir / "tripwire.json") else "interrupted"}
    if ended == "watchdog_stop":
        if e == 0:
            raise SetError("only the rerun (execution 1) may end watchdog_stop")
        # PR4 round A4 item C: the rerun ends at its first expiry, so it holds exactly that one.
        if len(expired) != 1:
            raise SetError("a watchdog rerun ends at its first expiry: it holds exactly one")
        return {"state": "void_by_watchdog", "expired_games": expired}
    if not expired:
        return {"state": "published"}
    if e == 0:
        return {"state": "void_by_watchdog", "expired_games": expired}
    raise SetError("a rerun that meets a watchdog expiry stops at once")


def _check_rerun_entry(man: dict[str, Any], expired0: list[list[int]]) -> None:
    if len(man["executions"]) != 2:
        raise SetError("execution 1 was attempted without its manifest entry")
    entry0, entry1 = man["executions"]
    if (entry1["binary"], entry1["platform"]) != (entry0["binary"], entry0["platform"]):
        raise SetError("the watchdog rerun uses another binary or platform")
    if entry1["expired_games"] != expired0:
        raise SetError("the rerun's manifest entry does not list execution 0's expired games")


def m5_read_status(set_dir: Path, man: dict[str, Any]) -> dict[str, Any]:
    """PR4 round A3 item 1: a dose-m5 plan set's standing from the one classification, the Rust
    m5_read_status's twin (the same JSON): {"standing": "pending", "execution", "expired_games"},
    {"standing": "read", "execution"} or {"standing": "void", "execution", "cause"}, with cause one of
    unpublished, interrupted, tripwire, hang and infrastructure_failure. A declared-but-unstarted rerun is
    pending; a started rerun without its receipt is void (unpublished)."""
    set_dir = Path(set_dir)
    if man["kind"] != "plans":
        raise SetError("a read standing needs a plan set")
    beyond = [e for e in _attempt_indices(set_dir, man) if e > 1]
    if beyond:
        raise SetError(f"dose-m5 execution {beyond[0]} is forbidden (never e >= 2)")
    first = m5_execution_state(set_dir, man, 0)
    rerun = m5_execution_state(set_dir, man, 1)

    def alone(status: dict[str, Any]) -> dict[str, Any]:
        if rerun["state"] != "absent":
            raise SetError("execution 1 exists although no watchdog halt voided a complete execution 0")
        return status

    def void(e: int, cause: str) -> dict[str, Any]:
        return {"standing": "void", "execution": e, "cause": cause}

    s0 = first["state"]
    if s0 in ("absent", "declared"):
        return alone({"standing": "pending", "execution": 0, "expired_games": []})
    if s0 in ("started", "interrupted", "void_by_tripwire"):
        return alone(void(0, {"started": "unpublished", "void_by_tripwire": "tripwire"}.get(s0, s0)))
    if s0 == "published":
        return alone({"standing": "read", "execution": 0})
    expired0 = first["expired_games"]
    s1 = rerun["state"]
    if s1 != "absent":
        _check_rerun_entry(man, expired0)
    if s1 in ("absent", "declared"):
        return {"standing": "pending", "execution": 1, "expired_games": expired0}
    if s1 in ("started", "interrupted", "void_by_tripwire"):
        return void(1, {"started": "unpublished", "void_by_tripwire": "tripwire"}.get(s1, s1))
    if s1 == "published":
        return {"standing": "read", "execution": 1}
    same = any(game in expired0 for game in rerun["expired_games"])
    return void(1, "hang" if same else "infrastructure_failure")


def _load_m5_prep_receipt(path: Path) -> dict[str, Any]:
    """A dose-m5 prep receipt in its platform-free layout, typed (PR4 round A3 item 3)."""
    doc = _load(path)
    try:
        rec = pod_record._object(doc, "execution", M5_PREP_RECEIPT_KEYS)
    except pod_record.RecordError as exc:
        raise SetError(f"{path}: malformed prep receipt: {exc}") from exc
    if (not _uint(rec["execution"]) or not read_plans._is_sha(rec["plan_set_sha256"])
            or not read_plans._is_sha(rec["binary"]) or rec["ended"] not in ("complete", "interrupted")
            or not isinstance(rec["outputs"], list)):
        raise SetError(f"{path}: malformed prep receipt")
    for idx, item in enumerate(rec["outputs"]):
        try:
            out = pod_record._object(item, f"execution.outputs[{idx}]", RECEIPT_OUTPUT_KEYS)
        except pod_record.RecordError as exc:
            raise SetError(f"{path}: malformed prep receipt: {exc}") from exc
        if not _uint(out["unit"]) or not read_plans._is_sha(out["sha256"]) or out["status"] != "complete":
            raise SetError(f"{path}: execution.outputs[{idx}] is malformed")
    return rec


def m5_prep_execution_state(set_dir: Path, man: dict[str, Any], e: int) -> dict[str, Any]:
    """PR4 round A3 item 1: execution e of a dose-m5 prep set, the Rust m5_prep_execution_state's twin:
    absent, declared, started, interrupted (its platform-free receipt ended interrupted) or published (its
    complete receipt, accepted whole)."""
    set_dir = Path(set_dir)
    if man["kind"] != "prep":
        raise SetError("a prep execution state needs a prep set")
    if not execution_attempted(set_dir, e):
        return {"state": "declared" if e < len(man["executions"]) else "absent"}
    exec_dir = set_dir / f"exec-{e}"
    if not _exec_receipt_present(exec_dir):
        return {"state": "started"}
    if e >= len(man["executions"]):
        raise SetError(f"prep exec-{e} has a receipt but no manifest entry")
    rec = _load_m5_prep_receipt(exec_dir / "execution.json")
    entry = man["executions"][e]
    if ((rec["execution"], rec["binary"], rec["plan_set_sha256"])
            != (e, entry["binary"], man["plan_set_sha256"])):
        raise SetError(f"prep exec-{e}: its receipt disagrees with the manifest")
    if rec["ended"] == "interrupted":
        return {"state": "interrupted"}
    requests = load_entries(set_dir, man)
    problem = _prep_receipt_problem(exec_dir, man, e, sorted(requests), requests)
    if problem is not None:
        raise SetError(f"prep exec-{e}'s complete receipt is not accepted: {problem}")
    return {"state": "published"}


def m5_history_status(set_dir: Path, man: dict[str, Any]) -> str:
    """PR4 round A3 item 1: restart history of a dose-m5 set by the one classification, the Rust
    m5_history_status's twin: pending, complete, interrupted or infrastructure_failure."""
    set_dir = Path(set_dir)
    if man["kind"] == "prep":
        # PR4 round A4 item C: every attempt is classified, and a published one counts only once the set's
        # attempts reconcile (accept_prep_set: one accepted execution, byte-identical marked outputs).
        states = [m5_prep_execution_state(set_dir, man, e)["state"] for e in _attempt_indices(set_dir, man)]
        if "published" in states:
            accept_prep_set(set_dir, man)
            return "complete"
        started = any(state not in ("absent", "declared") for state in states)
        prep_panel = man["set"] == "prep-panel" or man["set"].startswith("prep-panel-restart-")
        return "interrupted" if started and not prep_panel else "pending"
    status = m5_read_status(set_dir, man)
    if status["standing"] == "pending":
        return "pending"
    if status["standing"] == "read":
        return "complete"
    return "infrastructure_failure" if status["cause"] == "infrastructure_failure" else "interrupted"


def _plan_receipt(exec_dir: Path, man: dict[str, Any], e: int, *, m5_rules: bool | None = None) -> dict[str, Any]:
    """Execution e's receipt and records, accepted. A dose-m5 set (or `m5_rules`: the one classification
    reads every execution under them, as the Rust m5_execution_state does) also takes the one M5 acceptance
    rule; the receipt layout follows the namespace."""
    path = exec_dir / "execution.json"
    # PR4 round B4 (Neon advisory): the slot by its own metadata before any probe through it, also when
    # called directly (the Rust accept_plan_execution).
    if not _exec_receipt_present(exec_dir):
        raise SetError(f"exec-{e} has no execution.json")
    # PR4 round A2 (advisory): a dose-m5 receipt names no platform; its manifest entry does.
    m5 = man["namespace"] in read_plans.M5_RESTART_NAMESPACES
    rec = _set_object(_load(path), "execution", M5_PLAN_RECEIPT_KEYS if m5 else PLAN_RECEIPT_KEYS)
    entry = man["executions"][e]
    mine = (rec["execution"], rec["binary"]) + (() if m5 else (rec["platform"],))
    want = (e, entry["binary"]) + (() if m5 else (entry["platform"],))
    if mine != want:
        raise SetError(f"exec-{e}'s receipt differs from its manifest entry")
    if rec["plan_set_sha256"] != man["plan_set_sha256"]:
        raise SetError(f"exec-{e}'s receipt names another plan set")
    if rec["ended"] not in ("complete", "watchdog_stop", "interrupted"):
        raise SetError(f"exec-{e} ended {rec['ended']!r}")
    pods = {p["pod_index"] for p in man["plans"]}
    names = []
    for item in rec["records"]:
        _set_object(item, "receipt record", RECEIPT_RECORD_KEYS)
        names.append(item["pod_index"])
    if len(set(names)) != len(names) or not set(names) <= pods:
        raise SetError(f"exec-{e}'s receipt names a pod twice or outside the manifest")
    # PR4 round B4: every name, dotfiles included, as the Rust read_dir_if_present lists records/.
    files = set(_names_if_present(exec_dir / "records"))
    if files != {f"pod-{i}.json" for i in names}:
        raise SetError(f"exec-{e}/records holds other files than the receipt lists")
    records = {}
    for item in rec["records"]:
        path = exec_dir / "records" / f"pod-{item['pod_index']}.json"
        if _sha_file(path) != item["sha256"]:
            raise SetError(f"exec-{e} pod {item['pod_index']} does not hash to its receipt entry")
        record = pod_record.validate_record(_load(path), f"exec-{e}/pod-{item['pod_index']}")
        if record["status"] != item["status"]:
            raise SetError(f"exec-{e} pod {item['pod_index']} status differs from its receipt entry")
        records[item["pod_index"]] = record
    statuses = {r["status"] for r in records.values()}
    if rec["ended"] == "complete" and (set(names) != pods or statuses - {"complete"}):
        raise SetError(f"exec-{e} ended complete without every pod complete")
    if rec["ended"] == "watchdog_stop":
        stopped_pods = [i for i, r in sorted(records.items()) if r["status"] == "stopped"]
        if len(stopped_pods) != 1:
            raise SetError(f"exec-{e} ended watchdog_stop without exactly one stopped pod")
        sp = records[stopped_pods[0]]
        if not sp["games"] or sp["games"][-1]["attempts"][-1]["stop_kind"] != WATCHDOG_STOP_KIND:
            raise SetError(f"exec-{e} watchdog_stop pod {stopped_pods[0]} did not stop on {WATCHDOG_STOP_KIND}")
    if m5 if m5_rules is None else m5_rules:
        _m5_execution_checks(exec_dir, man, e, rec, records)
    return {"receipt": rec, "records": records}


def _expired(records: dict[int, dict[str, Any]]) -> list[list[int]]:
    return [[i, g["game"]] for i in sorted(records) for g in records[i]["games"]
            for a in g["attempts"] if a["stop_kind"] == WATCHDOG_STOP_KIND]


READ_TRIPWIRE_SCHEMA = "mtg-kernel-cube-read-tripwire/v1"


def _interruption(exec_dir: Path, what: str) -> str:
    """Why an interrupted execution is void. An M5 read whose Full-mode A2.5 window fired after its games
    ended (M5 rulings, 2026-12-08 item 4) names the rule and game from its typed exec-<e>/tripwire.json."""
    path = exec_dir / "tripwire.json"
    failure = exec_dir / "interruption.json"
    if failure.exists():
        doc = _load(failure)
        if not isinstance(doc, dict) or doc.get("schema") != READ_INTERRUPTION_SCHEMA:
            raise SetError(f"{failure} is not a read interruption record")
        return (f"{what} by a publication failure after pod {doc['pod_index']} finished its {doc['pod_games']} "
                "games; the read is void and restarts in its restart set")
    if not path.exists():
        return f"{what}; the read restarts in its restart set"
    doc = _load(path)
    if not isinstance(doc, dict) or doc.get("schema") != READ_TRIPWIRE_SCHEMA:
        raise SetError(f"{path} is not a read tripwire record")
    rule = doc["firing"]["rule"]
    named = rule.get("stop_kind", rule.get("card", rule.get("target")))
    return (f"{what} by a Full-mode A2.5 firing ({rule['target']} {named!r}) at logical game {doc['game']} "
            f"(pod {doc['pod_index']}, game {doc['pod_game']}); the read is void (A6.7)")


def _choose_m5_plan_execution(set_dir: Path, man: dict[str, Any]) -> dict[str, Any]:
    """PR4 round A3 item 1: reporting of a dose-m5 set through the one classification (m5_read_status),
    so launch, history and reporting read every execution state the same way."""
    status = m5_read_status(set_dir, man)
    e, standing = status["execution"], status["standing"]
    out: dict[str, Any] = {"execution": e, "records": {}, "expired": {}, "void": None, "standing": status}
    for i in range(e + 1):
        if _exec_receipt_present(set_dir / f"exec-{i}"):
            accepted = _plan_receipt(set_dir / f"exec-{i}", man, i, m5_rules=True)
            out["expired"][str(i)] = _expired(accepted["records"])
            if i == e or (standing == "pending" and i == 0):
                out["records"] = accepted["records"]
    if standing == "pending":
        if e == 0:
            out.update(execution=None, void="execution 0 has not run")
        else:
            out.update(execution=0, void="execution 0 holds a watchdog halt and its rerun has not run")
    elif standing == "void":
        what = "execution 0" if e == 0 else "the rerun"
        cause = status["cause"]
        if cause == "unpublished":
            out.update(execution=None, void=f"{what} started and never published its receipt; the read "
                                            "restarts in its restart set")
        elif cause in ("interrupted", "tripwire"):
            out["void"] = _interruption(set_dir / f"exec-{e}", f"{what} was interrupted")
        elif cause == "hang":
            out["void"] = "hang: the rerun expired on the same game (A6.7 restart)"
        else:
            out["void"] = "void infrastructure failure: the rerun expired on a different game"
    return out


def choose_plan_execution(set_dir: Path, man: dict[str, Any]) -> dict[str, Any]:
    """Section 7. Returns {execution, records, expired: {e: games}, void: None or a reason}; a dose-m5 set
    adds its standing (PR4 round A3 item 1)."""
    set_dir = Path(set_dir)
    if man["namespace"] in read_plans.M5_RESTART_NAMESPACES:
        return _choose_m5_plan_execution(set_dir, man)
    if not man["executions"]:
        raise SetError("the set has no execution")
    e0 = _plan_receipt(set_dir / "exec-0", man, 0)
    expired0 = _expired(e0["records"])
    out = {"execution": 0, "records": e0["records"], "expired": {"0": expired0}, "void": None}
    if e0["receipt"]["ended"] == "interrupted":
        out["void"] = _interruption(set_dir / "exec-0", "execution 0 was interrupted")
        return out
    if e0["receipt"]["ended"] == "watchdog_stop":
        raise SetError("only the rerun (e = 1) may end watchdog_stop")
    if not expired0:
        if len(man["executions"]) > 1:
            raise SetError("execution 1 exists although execution 0 holds no watchdog halt")
        return out
    # e = 0 holds a watchdog halt: it is void and e = 1 must exist on the same seeds and platform.
    if len(man["executions"]) < 2:
        out["void"] = "execution 0 holds a watchdog halt and its rerun has not run"
        return out
    entry0, entry1 = man["executions"]
    if (entry1["binary"], entry1["platform"]) != (entry0["binary"], entry0["platform"]):
        raise SetError("the watchdog rerun uses another binary or platform")
    if entry1["expired_games"] != expired0:
        raise SetError("the rerun's manifest entry does not list execution 0's expired games")
    e1 = _plan_receipt(set_dir / "exec-1", man, 1)
    expired1 = _expired(e1["records"])
    out.update(execution=1, records=e1["records"])
    out["expired"]["1"] = expired1
    ended = e1["receipt"]["ended"]
    if ended == "interrupted":
        out["void"] = _interruption(set_dir / "exec-1", "the rerun was interrupted")
    elif ended == "watchdog_stop":
        same = any(g in expired0 for g in expired1)
        out["void"] = ("hang: the rerun expired on the same game (A6.7 restart)" if same
                       else "void infrastructure failure: the rerun expired on a different game")
    elif expired1:
        raise SetError("a rerun that meets a watchdog expiry stops at once")
    return out


# ---------------------------------------------------------------------------------------------
# Look allocation and restarts (v1 section 5, A6.6, A6.7, A6.16)


def check_look_allocation(man: dict[str, Any], look: int, n: int, look1: dict[str, Any] | None = None) -> None:
    """Look 1 has units [f, f + n) and reserves [f, f + 3n); look 2 has [f + n, f + 3n) and names
    the look-1 plan set in pools_with."""
    first, end = man["units"]
    if man["look"] != look:
        raise SetError(f"manifest look is {man['look']!r}, not {look}")
    if look == 1:
        if end - first != n or man["reserved"] != [first, first + 3 * n] or man["pools_with"] is not None:
            raise SetError(f"look 1 has n = {n} units and reserves 3n: units {man['units']}, "
                           f"reserved {man['reserved']}")
        return
    if look1 is None:
        raise SetError("look 2 is read with its look-1 set")
    f = look1["units"][0]
    if man["units"] != [f + n, f + 3 * n] or man["pools_with"] != look1["plan_set_sha256"]:
        raise SetError("look 2 has the 2n fresh units after look 1 and names look 1 in pools_with")


def check_restart(interrupted: dict[str, Any], restart: dict[str, Any]) -> None:
    """A restart set names the interrupted set, starts at the next unreserved index, and retires the
    interrupted set's unused reserved units."""
    if restart["replaces"] != interrupted["set"] or not restart["set"].startswith(interrupted["set"].split(
            "-restart-")[0] + "-restart-"):
        raise SetError("a restart set is <set>-restart-<k> and replaces the interrupted set")
    reserved = interrupted["reserved"] or interrupted["units"]
    unused = [interrupted["units"][1], reserved[1]]
    if restart["units"][0] < reserved[1]:
        raise SetError("a restart starts at the next unreserved index")
    want = [unused] if unused[0] < unused[1] else []
    if restart["retired"] != want:
        raise SetError(f"the restart retires the interrupted set's unused reserved units {want}")


def check_shared_prefix_restart(prior_bc: list[dict[str, Any]], new_bc: dict[str, Any], n_b: int, n_c: int) -> None:
    """A6.7 shared prefix: the new b_c prep manifest reserves [f', f' + 3 max(n_b, n_c)) with f' the
    first read-gate-pools index above every earlier b_c reservation."""
    f_new = max((m["reserved"] or m["units"])[1] for m in prior_bc)
    want_range = [f_new, f_new + 3 * max(n_b, n_c)]
    if new_bc["reserved"] != want_range or new_bc["units"] != want_range:
        raise SetError(
            f"the shared-prefix restart must have units and reserved {want_range} "
            f"(f' = {f_new}, 3 max(n_b, n_c) = {3 * max(n_b, n_c)})"
        )
    check_restart(prior_bc[-1], new_bc)


def _set_bindings(plans: dict[int, dict[str, Any]]) -> dict[str, Any]:
    """Extract and enforce uniform pins, pilot, inputs, picker and builders across a plan set."""
    if not plans:
        raise SetError("plan set holds no plans")
    ref = None
    for pid, plan in sorted(plans.items()):
        pb = read_plans.plan_bindings(plan)
        cur = {
            "pins": plan["pins"],
            "pilot": plan["pilot"],
            "inputs": plan["inputs"],
            "picker": pb["picker"],
            "builders": pb["builders"],
        }
        if ref is None:
            ref = cur
        elif cur != ref:
            raise SetError(f"plan {pid} bindings differ from earlier plans in the same set")
    return ref


def check_look_bindings(look1_set: dict[str, Any], look2_set: dict[str, Any]) -> None:
    """Enforce identical pins, pilot, inputs, picker, builders and prep_set across look 1 and look 2 (A6.2, A6.6)."""
    if look1_set["manifest"]["prep_set"] != look2_set["manifest"]["prep_set"]:
        raise SetError("look 2 prep_set differs from look 1: both looks draw from the same prep set")
    b1 = _set_bindings(look1_set["plans"])
    b2 = _set_bindings(look2_set["plans"])
    for key in ("pins", "pilot", "inputs", "picker", "builders"):
        if b1[key] != b2[key]:
            raise SetError(f"look 2 {key} differs from look 1: policies and inputs must stay fixed across looks")


def _is_restarted_bc_set(opened: dict[str, Any]) -> bool:
    man = opened["manifest"]
    if man["replaces"] is not None:
        return True
    if man["prep_set"] is not None:
        prep_path, _, _ = man["prep_set"].rpartition("/exec-")
        prep_dir = Path(opened["set_dir"]).parents[2] / prep_path
        if (prep_dir / "manifest.json").exists():
            prep_man = load_manifest(prep_dir)
            if prep_man["replaces"] is not None:
                return True
    return False


def check_shared_bc_prefix(b_sets: list[dict[str, Any]], c_sets: list[dict[str, Any]]) -> None:
    """READ-PLAN-v1 section 7, A6.7 & A6.16: for (b) and (c) on the same unit, check equal
    prep_sha256, prep_set, seeds, pools, and candidate cards/bindings. Different starting units are
    permitted only when the earlier gate completed and the later gate restarted disjointly above
    the completed gate's reservation (A6.7)."""
    b_by_unit: dict[int, tuple[dict[str, Any], dict[str, Any]]] = {}
    for s in b_sets:
        if s["manifest"]["family"] != "b":
            raise SetError(f"expected family 'b' in shared (b)/(c) prefix check, got {s['manifest']['family']!r}")
        for plan in s["plans"].values():
            b_by_unit[plan["unit"]] = (plan, s["manifest"])
    c_by_unit: dict[int, tuple[dict[str, Any], dict[str, Any]]] = {}
    for s in c_sets:
        if s["manifest"]["family"] != "c":
            raise SetError(f"expected family 'c' in shared (b)/(c) prefix check, got {s['manifest']['family']!r}")
        for plan in s["plans"].values():
            c_by_unit[plan["unit"]] = (plan, s["manifest"])
    if not b_by_unit or not c_by_unit:
        raise SetError("shared (b)/(c) prefix check requires non-empty (b) and (c) sets")
    if min(b_by_unit) != min(c_by_unit):
        if min(b_by_unit) < min(c_by_unit):
            early_sets, late_sets, late_start = b_sets, c_sets, min(c_by_unit)
        else:
            early_sets, late_sets, late_start = c_sets, b_sets, min(b_by_unit)
        early_completed = all(s.get("void") is None for s in early_sets)
        early_reserved_end = max((s["manifest"]["reserved"] or s["manifest"]["units"])[1] for s in early_sets)
        late_first = min(late_sets, key=lambda s: s["manifest"]["units"][0])
        if not (early_completed and _is_restarted_bc_set(late_first) and late_start >= early_reserved_end):
            raise SetError(f"shared (b)/(c) prefix: (b) starts at unit {min(b_by_unit)}, (c) at unit {min(c_by_unit)}")
    for unit in sorted(set(b_by_unit) & set(c_by_unit)):
        bp, bman = b_by_unit[unit]
        cp, cman = c_by_unit[unit]
        if bman["prep_set"] != cman["prep_set"]:
            raise SetError(f"shared unit {unit}: (b) and (c) cite different prep_set ({bman['prep_set']!r} vs {cman['prep_set']!r})")
        if bp["prep_sha256"] != cp["prep_sha256"]:
            raise SetError(f"shared unit {unit}: (b) and (c) cite different prep_sha256")
        if bp["seeds"] != cp["seeds"]:
            raise SetError(f"shared unit {unit}: (b) and (c) have different seeds")
        if bp["pools"] != cp["pools"]:
            raise SetError(f"shared unit {unit}: (b) and (c) have different pools")
        for s_idx in range(pod_record.SEATS):
            if bp["chairs"][s_idx]["picker"] != cp["chairs"][s_idx]["picker"]:
                raise SetError(f"shared unit {unit} chair {s_idx}: (b) and (c) have different pickers")
            b_cand = bp["decks"][2 * s_idx]
            c_cand = cp["decks"][3 * s_idx]
            if b_cand["builder"] != c_cand["builder"] or b_cand["cards"] != c_cand["cards"]:
                raise SetError(f"shared unit {unit} chair {s_idx}: (b) and (c) have different candidate cards or builder")


def discover_peer_bc_sets(sets: list[dict[str, Any]], peer_family: str, peer_ns: str,
                          declaration_sha: str, *, expected_pins: Any = None) -> list[list[dict[str, Any]]]:
    """Discover active (non-replaced) peer (b)/(c) plan sets on disk under <root>/<peer_ns>/<run>/."""
    if not sets:
        return []
    root = Path(sets[0]["set_dir"]).parents[2]
    run = sets[0]["manifest"]["run"]
    peer_run_dir = root / peer_ns / run
    if not peer_run_dir.is_dir():
        return []
    candidates: list[tuple[Path, dict[str, Any]]] = []
    for s_dir in [peer_run_dir / name for name in sorted(_names_if_present(peer_run_dir))]:
        # PR4 round B4: a set is a folder whose manifest.json is present by its own metadata (as in
        # verify_d8_v3_against_root's history); a stray file is passed over, a linked manifest refused.
        if not s_dir.is_dir() or not _present(s_dir / "manifest.json"):
            continue
        s_man = load_manifest(s_dir)
        if (s_man["kind"] == "plans" and s_man["family"] == peer_family
                and s_man["declaration_sha256"] == declaration_sha):
            candidates.append((s_dir, s_man))
    if not candidates:
        return []
    replaced = {m["replaces"] for _, m in candidates if m["replaces"] is not None}
    active = [(d, m) for d, m in candidates if m["set"] not in replaced]
    if not active:
        return []
    pool, constants, card_index, cube_table = sets[0].get("_dealer", (None, None, None, None))
    opened_all = [
        open_plan_set(d, declaration_sha, pool=pool, constants=constants,
                      card_index=card_index, cube_table=cube_table, expected_pins=expected_pins)
        for d, _ in active
    ]
    by_sha = {o["manifest"]["plan_set_sha256"]: o for o in opened_all}
    look1s = [o for o in opened_all if o["manifest"]["look"] == 1]
    look2s = [o for o in opened_all if o["manifest"]["look"] == 2]
    groups: list[list[dict[str, Any]]] = []
    used: set[str] = set()
    for l1 in look1s:
        sha1 = l1["manifest"]["plan_set_sha256"]
        grp = [l1]
        used.add(sha1)
        for l2 in look2s:
            if l2["manifest"]["pools_with"] == sha1:
                grp.append(l2)
                used.add(l2["manifest"]["plan_set_sha256"])
        groups.append(grp)
    for o in opened_all:
        if o["manifest"]["plan_set_sha256"] not in used and o["manifest"]["pools_with"] not in by_sha:
            groups.append([o])
    return groups


def _merge_ranges(indices: list[int]) -> list[list[int]]:
    """Merge sorted unique integers into contiguous half-open [first, end) ranges."""
    if not indices:
        return []
    out: list[list[int]] = []
    start = prev = indices[0]
    for x in indices[1:]:
        if x == prev + 1:
            prev = x
        else:
            out.append([start, prev + 1])
            start = prev = x
    out.append([start, prev + 1])
    return out


def _exec_dirs_and_indices(set_dir: Path, man: dict[str, Any]) -> list[tuple[int, Path]]:
    found: dict[int, Path] = {}
    for entry in man["executions"]:
        e = entry["execution"]
        found[e] = set_dir / f"exec-{e}"
    for name in _names_if_present(set_dir):
        # The Rust d8_exec_indices: an entry that is a folder (a link followed, as entry.path().is_dir()
        # follows one) names an attempt; every index found, and every manifested one, is then probed by its
        # own metadata (_exec_slot_present, _exec_receipt_present) before anything is read through it.
        if not (set_dir / name).is_dir():
            continue
        # PR4 round B2: ASCII decimal u64 names only, as the Rust decimal_index reads them.
        m = re.fullmatch(r"(?:\.supervisor-)?exec-([0-9]+)", name)
        if m and int(m.group(1)) <= pod_record.U64:
            e = int(m.group(1))
            found.setdefault(e, set_dir / f"exec-{e}")
    return sorted(found.items())


def d8_started_units(set_dir: Path, man: dict[str, Any]) -> set[int]:
    """Q2.1 & New 1: union of units started in ANY execution of a D8 set, aligned with D5.
    For plan sets: scans execution.json, records/pod-*.json, timing/pod-*.jsonl AND D5 supervisor
    journal files .supervisor-exec-<e>/pod-<pod_index>.journal.jsonl.
    For prep sets: counts a unit as started/used iff it has a valid completion marker in exec-<e>
    (matching D5 valid_prep_marker and RP v2 change 1 discard of unmarked partial outputs)."""
    set_dir = Path(set_dir)
    started: set[int] = set()
    is_aa = man["family"] == "aa"
    if man["kind"] == "prep":
        units_range = range(man["units"][0], man["units"][1])
        for _, exec_dir in _exec_dirs_and_indices(set_dir, man):
            # PR4 round B4 (Neon advisory): the slot by its own metadata before any marker probe.
            if not _exec_slot_present(exec_dir):
                continue
            for u in units_range:
                if _valid_marker(exec_dir, u) is not None:
                    started.add(u)
        return started

    # The Rust m5_namespace: a dose-m5 receipt is published atomically, so it is read strictly, whole or refused.
    m5 = man["namespace"] in read_plans.M5_RESTART_NAMESPACES
    for e, exec_dir in _exec_dirs_and_indices(set_dir, man):
        # PR4 round B4 (Neon class A 2): every slot by its own metadata, a dangling link included (refused,
        # as the Rust d8_started_units refuses it), before its receipt or any folder under it.
        if _exec_receipt_present(exec_dir):
            # PR4 round B5 (Neon class A): read outside any try, so a receipt that is no regular file is refused
            # as the Rust read_regular refuses it.
            raw = _read_regular(exec_dir / "execution.json")
            if m5:
                for item in _plan_receipt_strict(raw, f"exec-{e}/execution.json")["records"]:
                    started.add(item["pod_index"] // 2 if is_aa else item["pod_index"])
            else:
                # A D8 receipt may be partial after host loss: only its visible u64 pod ids count, read as the
                # Rust serde_json::from_slice::<Value> reads them (a receipt it cannot parse counts none).
                try:
                    doc = _json_value(raw, later_duplicate_wins=True)
                except ValueError:
                    doc = None
                records = doc.get("records") if isinstance(doc, dict) else None
                for item in records if isinstance(records, list) else ():
                    pid = item.get("pod_index") if isinstance(item, dict) else None
                    if _is_u64(pid):
                        started.add(pid // 2 if is_aa else pid)
        # The Rust d8_started_units' folders: records/ and timing/ through _names_if_present (exec_dir is now
        # absent or a directory by its own metadata), and the supervisor journal folder by its own metadata
        # first (PR4 round B5); a name counts when its digits are ASCII and within u64, as decimal_index reads.
        supervisor = set_dir / f".supervisor-exec-{e}"
        for folder, pat in ((exec_dir / "records", r"pod-([0-9]+)\.json"),
                            (exec_dir / "timing", r"pod-([0-9]+)\.jsonl"),
                            (supervisor, r"pod-([0-9]+)\.journal\.jsonl")):
            if folder == supervisor and not _exec_slot_present(supervisor):
                continue
            for name in _names_if_present(folder):
                m = re.fullmatch(pat, name)
                if m and int(m.group(1)) <= pod_record.U64:
                    pid = int(m.group(1))
                    started.add(pid // 2 if is_aa else pid)
    return started


def d8_unused_reserved_ranges(set_dir: Path, man: dict[str, Any]) -> list[list[int]]:
    """Q2.1: reserved range minus the union of units started in ANY execution, merged into [first, end)."""
    r0, r1 = man["reserved"]
    started = d8_started_units(set_dir, man)
    unused = [u for u in range(r0, r1) if u not in started]
    return _merge_ranges(unused)


def _load_prep_receipt(path: Path) -> dict[str, Any]:
    """Strictly parse and validate a prep-set exec-<e>/execution.json receipt (D5 parity)."""
    doc = _load(path)
    try:
        rec = pod_record._object(doc, "execution", PREP_RECEIPT_KEYS)
    except pod_record.RecordError as exc:
        raise SetError(f"{path}: malformed prep receipt: {exc}") from exc
    if type(rec["execution"]) is not int or not (0 <= rec["execution"] <= pod_record.U64):
        raise SetError(f"{path}: execution.execution must be a u64")
    if not read_plans._is_sha(rec["plan_set_sha256"]):
        raise SetError(f"{path}: execution.plan_set_sha256 must be a sha256 hex digest")
    if not read_plans._is_sha(rec["binary"]):
        raise SetError(f"{path}: execution.binary must be a sha256 hex digest")
    if not isinstance(rec["platform"], str):
        raise SetError(f"{path}: execution.platform must be a string")
    if rec["ended"] not in ("complete", "interrupted"):
        raise SetError(f"{path}: execution.ended invalid {rec['ended']!r}")
    if not isinstance(rec["outputs"], list):
        raise SetError(f"{path}: execution.outputs must be a list")
    for idx, item in enumerate(rec["outputs"]):
        try:
            out = pod_record._object(item, f"execution.outputs[{idx}]", RECEIPT_OUTPUT_KEYS)
        except pod_record.RecordError as exc:
            raise SetError(f"{path}: malformed prep receipt: {exc}") from exc
        if type(out["unit"]) is not int or not (0 <= out["unit"] <= pod_record.U64):
            raise SetError(f"{path}: execution.outputs[{idx}].unit must be a u64")
        if not read_plans._is_sha(out["sha256"]):
            raise SetError(f"{path}: execution.outputs[{idx}].sha256 must be a sha256 hex digest")
        if out["status"] != "complete":
            raise SetError(f"{path}: execution.outputs[{idx}].status must be 'complete', got {out['status']!r}")
    return rec


def is_d8_interrupted_set(set_dir: Path, man: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Q2.2: predicate for an existing interrupted set in dose-d8 / read-d8-aa.
    Includes: ended 'interrupted', same-game watchdog hang, (i) execution leaving no execution.json,
    (ii) interrupted prep set (prep-dose-<ordinal>). Excludes (iii) completed sets and
    different-game watchdog infrastructure failures."""
    set_dir = Path(set_dir)
    man = man or load_manifest(set_dir)
    if man["namespace"] in read_plans.M5_RESTART_NAMESPACES:
        # PR4 round A3 item 1: a dose-m5 set's history is its one classification, the platform-free
        # M5 prep receipt included.
        status = m5_history_status(set_dir, man)
        return {"interrupted": (True, "the dose-m5 set was interrupted (its one classification)"),
                "complete": (False, "set completed and stands on its build"),
                "pending": (False, "the dose-m5 set is pending its next execution"),
                "infrastructure_failure": (False, "different-game watchdog expiry is a void infrastructure "
                                                  "failure, not restartable")}[status]
    execs = _exec_dirs_and_indices(set_dir, man)
    if man["kind"] == "prep":
        if man["set"] == "prep-panel" or man["set"].startswith("prep-panel-restart-"):
            return False, "prep-panel is never replaced"
        try:
            accept_prep_set(set_dir, man)
            return False, "prep set completed with an accepted execution"
        except SetError:
            pass
        if not execs:
            return False, "prep set has no execution"
        interrupted_reason: str | None = None
        for e, exec_dir in execs:
            receipt_path = exec_dir / "execution.json"
            # PR4 round B3: the slot by its own metadata before its receipt (the Rust d8_set_status).
            if not _exec_receipt_present(exec_dir):
                if interrupted_reason is None:
                    interrupted_reason = f"prep execution {e} left no execution.json"
                continue
            rec = _load_prep_receipt(receipt_path)
            if e < len(man["executions"]):
                entry = man["executions"][e]
                if (rec["execution"], rec["binary"], rec["platform"]) != (e, entry["binary"], entry["platform"]):
                    raise SetError(f"{receipt_path}: receipt metadata differs from manifest.executions[{e}]")
            if rec["plan_set_sha256"] != man["plan_set_sha256"]:
                raise SetError(f"{receipt_path}: plan_set_sha256 differs from manifest")
            if rec["ended"] == "interrupted" and interrupted_reason is None:
                interrupted_reason = f"prep execution {e} ended interrupted"
        if interrupted_reason is not None:
            return True, interrupted_reason
        return True, "prep set did not complete"

    if not execs:
        return False, "plan set has no execution"
    exec_map = dict(execs)
    if 0 not in exec_map:
        return False, "plan set has no execution 0"
    if not _exec_receipt_present(exec_map[0]):
        return True, "execution 0 left no execution.json"
    e0 = _plan_receipt(exec_map[0], man, 0)
    ended0 = e0["receipt"]["ended"]
    if ended0 == "interrupted":
        return True, "execution 0 ended interrupted"
    if ended0 == "complete":
        expired0 = _expired(e0["records"])
        if not expired0:
            return False, "set completed and stands on its build"
        if 1 not in exec_map:
            return False, "execution 0 holds a watchdog halt and its rerun has not started"
        if not _exec_receipt_present(exec_map[1]):
            return True, "execution 1 left no execution.json"
        e1 = _plan_receipt(exec_map[1], man, 1)
        ended1 = e1["receipt"]["ended"]
        expired1 = _expired(e1["records"])
        if ended1 == "complete" and not expired1:
            return False, "set completed on watchdog rerun and stands on its build"
        if ended1 == "interrupted":
            return True, "execution 1 ended interrupted"
        if ended1 == "watchdog_stop":
            if any(g in expired0 for g in expired1):
                return True, "same-game watchdog hang"
            return False, "different-game watchdog expiry is a void infrastructure failure, not restartable"
    return False, f"set execution state {ended0!r} is not a restartable interruption"


def _set_base_and_k(set_name: str) -> tuple[str, int]:
    m = read_plans.RESTART_SUFFIX_RE.fullmatch(set_name)
    if m is None:
        return set_name, 0
    return m.group(1), int(m.group(2))


def _is_d8_completed_set(set_dir: Path, man: dict[str, Any]) -> bool:
    """True iff a D8 set completed cleanly and stands on its build."""
    interrupted, reason = is_d8_interrupted_set(set_dir, man)
    if interrupted:
        return False
    return "completed" in reason


ShakedownManifestSpec = (
    tuple[Path | bytes, str]
    | tuple[Path | bytes, str, Path | None]
    | tuple[Path | bytes, str, Path | None, str | None]
)


def _unpack_shakedown_manifest(
    shakedown_manifest: ShakedownManifestSpec,
    manifest_repo: Path | None = None,
    lead_branch: str | None = None,
) -> tuple[Path | bytes, str, Path | None, str | None]:
    if len(shakedown_manifest) == 2:
        manifest, expected_sha = shakedown_manifest
        repo, branch = manifest_repo, lead_branch
    elif len(shakedown_manifest) == 3:
        manifest, expected_sha, sm_repo = shakedown_manifest
        repo = manifest_repo if manifest_repo is not None else sm_repo
        branch = lead_branch
    elif len(shakedown_manifest) == 4:
        manifest, expected_sha, sm_repo, sm_branch = shakedown_manifest
        repo = manifest_repo if manifest_repo is not None else sm_repo
        branch = lead_branch if lead_branch is not None else sm_branch
    else:
        raise SetError(
            "shakedown_manifest must be (manifest, sha256), (manifest, sha256, manifest_repo), "
            "or (manifest, sha256, manifest_repo, lead_branch)"
        )
    if branch is not None and repo is None:
        raise SetError("lead_branch assertion requires manifest_repo")
    return manifest, expected_sha, repo, branch


class M5ManifestSpec(tuple):
    """The pinned M5-MANIFEST.md that binds dose-m5 sets: (path or bytes, sha256). It stands where a D8
    set takes its D0.3b shakedown manifest."""

    def __new__(cls, manifest: Path | bytes, sha256: str) -> "M5ManifestSpec":
        return super().__new__(cls, (manifest, sha256))


# PR4 round A3 item 3 (review item 4): the typed M5-MANIFEST.md entries, the Rust m5_entry! schemas
# (deny_unknown_fields): each kind's required and optional fields and their types. Every entry is checked
# against its kind before any comparison, so an omitted field is refused, never compared as None.
M5_ENTRY_COMMON = {"seq": "u64", "kind": "str", "time_et": "str", "prefix_sha256": "str", "files": "files"}
M5_ENTRY_KINDS: dict[str, tuple[dict[str, str], dict[str, str]]] = {
    "d11_signed": ({"lead_branch": "str"}, {}),
    "m5_build": ({"build_record_sha256": "str", "platform": "str"}, {}),
    "m5_census": ({"census": "census", "scope": "str", "drafted_blocks": "u64", "drafted_games": "u64",
                   "accepted": "bool"}, {}),
    # PR5 (rulings Q1): Gate 5's gate entry carries D0's signature-and-note fields (its K2 launch authorization).
    "m5_pilot": ({"role": "str", "pin": "pin", "config_sha256": "str"},
                 {"signature_line": "str", "note_path": "str", "note_sha256": "str"}),
    "m5_sizing": ({"q8": "q8", "initial_state_sha256": "str"},
                  {"lead_authorization": "str", "note_path": "str", "note_sha256": "str"}),
    "restart": ({"lineage": "u64", "signature_line": "str", "note_path": "str", "note_sha256": "str",
                 "initial_state_sha256": "str"},
                {"initial_checkpoint_sha256": "str", "q8": "q8", "lead_authorization": "str"}),
    "training_run": ({"run_id": "str", "tripwire": "tripwire"}, {}),
    "resume": ({"run_id": "str", "last_published_update": "u64", "resume_batch": "u64"}, {}),
    "m5_calibration": ({"run": "str", "tripwire": "tripwire", "pilot": "pin", "config_sha256": "sha"}, {}),
    "m5_read_set": ({"namespace": "str", "run": "str", "set": "str", "plan_set_sha256": "str", "units": "range",
                     "reserved": "range", "replaces": "str?", "retired": "ranges", "panel_sha256": "str?",
                     "tripwire": "tripwire", "pilot": "pin", "config_sha256": "sha"}, {}),
    "m5_panel": ({"run": "lineage_run", "panel_sha256": "sha"}, {}),
}
M5_FILE_ROLES = {"m5_build": ("build_record",), "training_run": ("run.json",)}
# PR5 (rulings Q1, Q6): the roles an m5_pilot entry names, and those whose entry is lead-signed (the Rust
# M5_PILOT_ROLES and M5_SIGNED_PILOT_ROLES).
M5_PILOT_ROLES = ("p1", "gate")
M5_SIGNED_PILOT_ROLES = ("gate",)
M5_PILOT_SIGNATURE_FIELDS = ("signature_line", "note_path", "note_sha256")
PILOT_PIN_KEYS = ("checkpoint_sha256", "after_state_sha256", "card_database_sha256", "table_sha256",
                  "training_math", "source_binary_sha256", "decoding")
CENSUS_PIN_KEYS = ("run", "summary_sha256", "manifest_sha256", "build_sha256", "fence_sha256",
                   "authorization_sha256")
Q8_RECORD_TYPES = {"spread": "str", "f_raw": "str", "f": "str", "b1_updates": "u64", "k1_updates": "u64",
                   "switch_update": "u64", "k2_updates": "u64", "b1_dose_step": "u64", "k1_dose_step": "u64",
                   "halt_share": "str", "requires_spread_sign_off": "bool",
                   "requires_halt_authorization": "bool", "marks": "marks"}


def _m5_typed(value: Any, kind: str) -> bool:
    """Whether `value` has the type a Rust M5 entry field of type `kind` decodes."""
    if kind == "str":
        return isinstance(value, str)
    if kind == "str?":
        return value is None or isinstance(value, str)
    if kind == "sha":
        return read_plans._is_sha(value)
    if kind == "u64":
        return _uint(value)
    if kind == "bool":
        return type(value) is bool
    if kind == "files":
        return isinstance(value, dict) and all(isinstance(v, str) for v in value.values())
    if kind == "range":
        return isinstance(value, list) and len(value) == 2 and all(_uint(v) for v in value)
    if kind == "ranges":
        return isinstance(value, list) and all(_m5_typed(r, "range") for r in value)
    if kind in ("pin", "census"):
        keys = PILOT_PIN_KEYS if kind == "pin" else CENSUS_PIN_KEYS
        return isinstance(value, dict) and set(value) == set(keys) and all(isinstance(v, str) for v in value.values())
    if kind == "tripwire":
        return isinstance(value, dict) and (value == {"mode": "q9"} or (
            set(value) == {"mode", "baseline"} and value["mode"] == "full" and _m5_typed(value["baseline"], "census")))
    if kind == "q8":
        return (isinstance(value, dict) and set(value) == set(Q8_RECORD_TYPES)
                and all(_m5_typed(value[k], t) for k, t in Q8_RECORD_TYPES.items()))
    if kind == "marks":
        return isinstance(value, dict) and set(value) == {"b1", "k1", "k2"} and all(
            _m5_typed(v, "checkpoint_marks") for v in value.values())
    if kind == "checkpoint_marks":
        # PR4 round B2 (Neon advisory 3): the Rust CheckpointMarks, on every q8 record, referenced or not,
        # as the Rust canonical_m5_entry decodes each entry whole.
        return (isinstance(value, dict) and set(value) == {"dose_reads", "owner_views", "read_candidates"}
                and all(isinstance(v, list) and all(_uint(x) for x in v) for v in value.values()))
    if kind == "lineage_run":
        return isinstance(value, str) and re.fullmatch(r"v[1-9][0-9]*", value) is not None
    raise AssertionError(kind)


def check_m5_entry(entry: Any) -> dict[str, Any]:
    """One M5-MANIFEST.md entry against its kind's typed schema (the Rust canonical_m5_entry decode, its
    per-kind checks included): no unknown or missing field, and every field of its type."""
    if not isinstance(entry, dict) or entry.get("kind") not in M5_ENTRY_KINDS:
        raise SetError(f"M5-MANIFEST.md: unknown entry kind {entry.get('kind') if isinstance(entry, dict) else entry!r}")
    required, optional = M5_ENTRY_KINDS[entry["kind"]]
    required = {**M5_ENTRY_COMMON, **required}
    where = f"M5-MANIFEST.md entry {entry.get('seq')} ({entry['kind']})"
    if not set(required) <= set(entry) <= set(required) | set(optional):
        raise SetError(f"{where}: its fields differ from its kind's schema")
    for key, kind in {**required, **optional}.items():
        if key in entry and not _m5_typed(entry[key], kind):
            raise SetError(f"{where}: field {key} is not of its type")
    # PR4 round A4 item A (review item 2): each kind pins files only by its fixed roles (the Rust
    # m5_file_roles).
    if not set(entry["files"]) <= set(M5_FILE_ROLES.get(entry["kind"], ())):
        raise SetError(f"{where}: an M5 manifest entry pins a file outside its kind's fixed roles")
    if entry["kind"] == "m5_build" and entry["files"] != {"build_record": entry["build_record_sha256"]}:
        raise SetError(f"{where}: an M5 build entry pins its record once")
    if entry["kind"] == "m5_sizing" and (("note_path" in entry) != ("note_sha256" in entry) or (
            "lead_authorization" in entry and "note_path" not in entry)):
        raise SetError(f"{where}: an M5 sizing entry binds a note only by both note_path and note_sha256")
    if entry["kind"] == "m5_pilot":
        if entry["role"] not in M5_PILOT_ROLES:
            raise SetError(f"{where}: an m5_pilot entry's role is one of {list(M5_PILOT_ROLES)}")
        present = [f in entry for f in M5_PILOT_SIGNATURE_FIELDS]
        if entry["role"] in M5_SIGNED_PILOT_ROLES and not all(present):
            raise SetError(f"{where}: Gate 5's m5_pilot entry is lead-signed: signature_line, note_path and "
                           "note_sha256")
        if entry["role"] not in M5_SIGNED_PILOT_ROLES and any(present):
            raise SetError(f"{where}: the {entry['role']} m5_pilot entry carries no signature fields")
    return entry


def _check_m5_panels(entries: list[dict[str, Any]]) -> None:
    """The Rust check_m5_panels: each run's panel is pinned once, by one m5_panel entry, and every
    m5_read_set entry carrying a panel digest comes after its run's pin and carries exactly its digest."""
    panels: dict[str, str] = {}
    for entry in entries:
        if entry["kind"] == "m5_panel":
            if entry["run"] in panels:
                raise SetError(f"dose-m5/{entry['run']}'s panel is pinned twice; one m5_panel entry pins it once")
            panels[entry["run"]] = entry["panel_sha256"]
        elif entry["kind"] == "m5_read_set" and entry["panel_sha256"] is not None:
            if panels.get(entry["run"]) != entry["panel_sha256"]:
                raise SetError(f"m5_read_set entry {entry['seq']} carries a panel digest that no earlier "
                               f"m5_panel entry of dose-m5/{entry['run']} pins")


def m5_manifest_entries(spec: M5ManifestSpec) -> list[dict[str, Any]]:
    """The entries of a pinned M5-MANIFEST.md (D0's entry syntax), each checked against its kind's typed
    schema, with the panel pin rules (PR4 round A3 item 3; the launcher checks its signatures)."""
    source, expected = spec
    # PR4 round B3: by its own metadata first, as the Rust Pinned::read reads it.
    raw = source if isinstance(source, bytes) else _read_regular(Path(source))
    if hashlib.sha256(raw).hexdigest() != expected:
        raise SetError("M5-MANIFEST.md differs from its pin")
    entries = [check_m5_entry(entry) for entry in _parse_shakedown_manifest_entries(raw)]
    # PR4 round A4 item A (review item 2): the Rust admit_manifest_bytes. The bytes are exactly the
    # canonical rendering of the typed entries (`## Entry <n>: <kind>`, a blank line and one fenced
    # compact JSON block of sorted keys each, LF only, nothing else); d11_signed comes first with a valid
    # lead branch; and each bound note is the entry's fixed note at its digest.
    rendered = "".join(f"## Entry {i}: {e['kind']}\n\n```json\n"
                       f"{json.dumps(e, separators=(',', ':'), sort_keys=True, ensure_ascii=True)}\n```\n"
                       for i, e in enumerate(entries, 1))
    if rendered.encode("utf-8") != raw:
        raise SetError("M5-MANIFEST.md holds only canonical entries, with no prose")
    if not entries or entries[0]["kind"] != "d11_signed" or not _valid_lead_branch(entries[0]["lead_branch"]):
        raise SetError("M5-MANIFEST.md must begin with d11_signed and a valid lead_branch")
    # PR5 round 2 (finding 4): a signed entry (Gate 5's gate entry, a restart, a signed sizing note) is admitted
    # only with its note, which lies beside the manifest file; bytes alone cannot verify it, so they are refused,
    # never read as signed (the Rust launcher always reads the notes beside its pinned manifest).
    if isinstance(source, bytes):
        signed = [e["seq"] for e in entries if any(k in e for k in ("note_path", "signature_line"))
                  or (e["kind"] == "m5_pilot" and e["role"] in M5_SIGNED_PILOT_ROLES)]
        if signed:
            raise SetError(f"M5-MANIFEST.md entries {signed} are signed: their notes are verified only beside the "
                           "manifest file, so pass its path, not its bytes")
    else:
        for entry in entries:
            if "note_path" in entry:
                if entry["note_path"] != f"entry-{entry['seq']}.note.md":
                    raise SetError(f"manifest entry {entry['seq']} must name its note entry-{entry['seq']}.note.md")
                note_path = Path(source).parent / entry["note_path"]
                try:
                    # PR4 round B2: by its own metadata first (a link, a folder or a FIFO is refused).
                    note = _read_regular(note_path)
                except OSError as exc:
                    raise SetError(f"the signed note {entry['note_path']} is absent ({exc})") from exc
                if hashlib.sha256(note).hexdigest() != entry["note_sha256"]:
                    raise SetError("the signed note's sha256 differs from its entry")
        # PR5 (rulings Q1): the gate's entry is lead-signed (the Rust admit_manifest_bytes); one whose signature
        # does not hold is refused here, never read as Gate 5 absent.
        for entry in entries:
            if entry["kind"] == "m5_pilot" and entry["role"] in M5_SIGNED_PILOT_ROLES:
                _m5_signed(spec, entry, f"M5-MANIFEST.md entry {entry['seq']} (m5_pilot {entry['role']})")
    _check_m5_panels(entries)
    return entries


def _valid_lead_branch(branch: str) -> bool:
    """The Rust launcher's valid_lead_branch: git's branch-name rules it enforces."""
    import unicodedata
    return not (
        branch == "" or branch == "@" or branch.endswith(".") or ".." in branch or "@{" in branch
        or any(c in branch for c in "~^:?*[\\")
        or any(part == "" or part.startswith(".") or part.endswith(".lock") for part in branch.split("/"))
        or branch.startswith("-")
        or any(c.isspace() or unicodedata.category(c) == "Cc" for c in branch))


LEAD_SIGNATURE = "Research lead,"
# The Rust cube_training_tripwire_v1 constants of Gate 2's census.
M5_CENSUS_DRAFTED_BLOCKS = 15
M5_CENSUS_DRAFTED_GAMES = 200_004


def _m5_signed(spec: M5ManifestSpec, entry: dict[str, Any], where: str, field: str = "signature_line") -> None:
    """D0's signature rule, the Rust launcher's check_lead_signature: the entry's fixed note
    entry-<seq>.note.md beside the manifest hashes to its note_sha256, and its `field` line (signature_line,
    or a Q8 record's lead_authorization) begins "Research lead,", says more, has no word "pending", and is a
    complete line of that note."""
    source = spec[0]
    if isinstance(source, bytes):
        raise SetError(f"{where}: a restart lineage's signed entry is checked with the manifest file beside "
                       "its notes")
    note_path = entry.get("note_path")
    line = entry.get(field)
    if note_path != f"entry-{entry.get('seq')}.note.md" or not isinstance(line, str):
        raise SetError(f"{where}: the restart entry names no fixed signed note and signature line")
    try:
        note = _read_regular(Path(source).parent / note_path)
    except OSError as exc:
        raise SetError(f"{where}: the restart entry's signed note is absent ({exc})") from exc
    words = [w.lower() for w in re.split(r"[^A-Za-z0-9]", line)]
    # PR4 round A4 item A (review item 2): lines are LF-delimited only, as Rust's str::lines splits them
    # (a trailing CR dropped); a Unicode line or paragraph separator is no line break.
    if (hashlib.sha256(note).hexdigest() != entry.get("note_sha256") or not line.startswith(LEAD_SIGNATURE)
            or not line[len(LEAD_SIGNATURE):].strip() or "pending" in words
            or line not in [ln.rstrip("\r") for ln in note.decode("utf-8").split("\n")]):
        raise SetError(f"{where}: the restart entry is not lead-signed")


def _m5_set_mark(entries: list[dict[str, Any]], lineage: int, set_name: str) -> dict[str, Any] | None:
    """The dose mark a dose-m5 set reads (rulings 4 and 6), from its lineage's pinned Q8 record; None for
    prep-panel."""
    base = set_name.split("-restart-")[0]
    if base == "prep-panel":
        return None
    digits = base.removeprefix("prep-dose-") if base.startswith("prep-dose-") else base.removeprefix("dose-")
    sizing = [e for e in entries if e.get("kind") == "m5_sizing"]
    if len(sizing) != 1:
        raise SetError("M5-MANIFEST.md needs exactly one m5_sizing entry (Gate 4's Q8 record)")
    record = sizing[0].get("q8")
    if lineage >= 2:
        record = next((e.get("q8", record) for e in entries
                       if e.get("kind") == "restart" and e.get("lineage") == lineage), record)
    import deck_signal_summary  # local import keeps the module graph acyclic
    try:
        marks = deck_signal_summary.dose_ordinals_from_q8_record(record)
    except ValueError as exc:
        raise SetError(f"lineage {lineage}'s Q8 record: {exc}") from exc
    if not digits.isdigit() or (digits != "0" and digits.startswith("0")) or int(digits) >= len(marks):
        raise SetError(f"{set_name} is not a dose-m5 set of lineage {lineage}")
    return marks[int(digits)]


def m5_plan_identity_ok(pin: dict[str, Any], mark: dict[str, Any] | None, plan: Any) -> bool:
    """PR5 round 2 (finding 5), the Rust reads.rs plan_identity_ok: a dose plan plays the bound role's pilot (its
    checkpoint and decoding) and carries the set's Q8 mark (kind dose, label and ordinal), or no mark for a set
    without one. The shared cases are m5_plan_identity_cases.json."""
    if not isinstance(plan, dict):
        return False
    pilot = {"kind": "checkpoint", "pin": pin["checkpoint_sha256"], "decoding": pin["decoding"]}
    got = plan.get("mark")
    if mark is None:
        mark_ok = got is None
    else:
        mark_ok = (isinstance(got, dict) and list(got) == ["kind", "label", "ordinal"] and got["kind"] == "dose"
                   and got["label"] == mark["label"] and type(got["ordinal"]) is int
                   and got["ordinal"] == mark["ordinal"])
    return mark_ok and plan.get("pilot") == pilot


def check_m5_plan_identities(spec: M5ManifestSpec | None, man: dict[str, Any], plans: Iterable[Any]) -> None:
    """PR5 round 2 (finding 5): every plan of an M5 dose plan set, at publication and at reading, plays its
    admitted binding's pilot and carries its Q8 mark, even when all the plans agree with each other."""
    if man["kind"] != "plans" or man["namespace"] not in read_plans.M5_RESTART_NAMESPACES:
        return
    entry = verify_m5_read_binding(spec, man)
    mark = _m5_set_mark(m5_manifest_entries(spec), read_plans.run_number(man["run"]), man["set"])
    for plan in plans:
        if not m5_plan_identity_ok(entry["pilot"], mark, plan):
            index = plan.get("pod_index") if isinstance(plan, dict) else None
            raise SetError(f"{man['namespace']}/{man['run']}/{man['set']}: plan {index} names another pilot or mark "
                           "than its admitted binding and its Q8 mark")


def verify_m5_read_binding(spec: M5ManifestSpec | None, man: dict[str, Any]) -> dict[str, Any]:
    """D11.5 and D11.8 (M5 rulings, 2026-12-08 02:11Z item 5) with PR4 round A2 findings 1, 5 and 6, the
    rules the Rust launcher applies at admission and in its read stages: every dose-m5 set, v1 included,
    is bound by exactly one m5_read_set entry of its pinned M5-MANIFEST.md, equal to its manifest, binding
    Full mode on the Gate 2 census (the m5_census entry) and its pilot's pin and config digest (the m5_pilot
    entry: P1's, or for a K2 mark the gate's, refused without Gate 5's signed entry; PR5); a set that reads the panel carries
    its run's one m5_panel pin, pinned before the set's entry; and dose-m5 v<n> with n >= 2 belongs to
    restart lineage n, whose restart entry is lead-signed. Returns the set's entry."""
    n = read_plans.run_number(man["run"])
    where = f"{man['namespace']}/{man['run']}/{man['set']}"
    if not isinstance(spec, M5ManifestSpec):
        raise SetError(f"{where}: a dose-m5 set is bound by the pinned M5-MANIFEST.md")
    # PR4 round A3 item 3: typed entries first; every comparison below reads present, typed values.
    entries = m5_manifest_entries(spec)
    m5_lineage_admitted(spec, entries, n, where)
    found = [e for e in entries if e.get("kind") == "m5_read_set" and e.get("namespace") == man["namespace"]
             and e.get("run") == man["run"] and e.get("set") == man["set"]]
    if len(found) != 1:
        raise SetError(f"{where}: M5-MANIFEST.md needs exactly one m5_read_set entry for the set")
    entry = found[0]
    for key in ("plan_set_sha256", "units", "reserved", "replaces", "retired", "panel_sha256"):
        if entry[key] != man[key]:
            raise SetError(f"{where}: the m5_read_set entry's {key} differs from the set manifest")
    census = [e for e in entries if e["kind"] == "m5_census"]
    if len(census) != 1 or entry["tripwire"] != {"mode": "full", "baseline": census[0]["census"]}:
        raise SetError(f"{where}: the m5_read_set entry does not bind Full mode on the Gate 2 census")
    # The Rust census(): Gate 2's census is drafted, of 15 blocks and 200,004 games, its summary accepted.
    if (census[0]["scope"], census[0]["drafted_blocks"], census[0]["drafted_games"], census[0]["accepted"]) != (
            "drafted", M5_CENSUS_DRAFTED_BLOCKS, M5_CENSUS_DRAFTED_GAMES, True):
        raise SetError(f"{where}: the census is incomplete: Gate 2 needs 15 drafted blocks, 200,004 games and an "
                       "accepted summary")
    # PR5 (D11:95): a K2 mark plays the gate, admitted by Gate 5's signed entry; every other set plays P1.
    mark = _m5_set_mark(entries, n, man["set"])
    # PR5 round 3 (item 3): Gate 3 holds for every read, a gate read included: exactly one P1 entry, as every
    # M5 launch requires (the Rust p1_entry, in check_read_set_binding and SharedPins::read).
    if len([e for e in entries if e["kind"] == "m5_pilot" and e["role"] == "p1"]) != 1:
        raise SetError(f"{where}: M5-MANIFEST.md needs exactly one certified P1 entry (Gate 3)")
    role = "gate" if mark is not None and mark["phase"] == "k2" else "p1"
    pilots = [e for e in entries if e["kind"] == "m5_pilot" and e["role"] == role]
    if len(pilots) > 1:
        raise SetError(f"{where}: M5-MANIFEST.md has a duplicate m5_pilot {role} entry")
    if not pilots and role == "gate":
        raise SetError(f"{where}: a K2-phase read plays the gate pilot, which M5-MANIFEST.md has not admitted "
                       "(Gate 5's signed gate entry)")
    if not pilots or entry["pilot"] != pilots[0]["pin"] or entry["config_sha256"] != pilots[0]["config_sha256"]:
        label = "P1's" if role == "p1" else "the gate's"
        raise SetError(f"{where}: the m5_read_set entry does not bind {label} pin and config digest")
    panels = [e for e in entries if e.get("kind") == "m5_panel" and e.get("run") == man["run"]]
    if len(panels) > 1:
        raise SetError(f"{where}: dose-m5/{man['run']}'s panel is pinned twice")
    if man["panel_sha256"] is not None and (not panels or panels[0].get("seq", 0) >= entry.get("seq", 0)
                                            or panels[0].get("panel_sha256") != man["panel_sha256"]):
        raise SetError(f"{where}: the set's panel digest is not its run's earlier m5_panel pin")
    return entry


def m5_lineage_admitted(spec: M5ManifestSpec, entries: list[dict[str, Any]], lineage: int, where: str) -> None:
    """PR4 round A3 item 3 (review item 4): the Rust launcher's lineage_plan admission. Lineage 1 is sized
    by the one m5_sizing entry; lineage n >= 2 needs exactly one restart entry, lead-signed, with its
    checkpoint-0 state (typed above) and a present initial_checkpoint_sha256 a sha256 digest. The Q8 record
    that sizes the lineage (the restart's own, else the sizing entry's) is consistent, and a flagged record
    carries the lead's authorization line in its entry's signed note."""
    import deck_signal_summary  # local import keeps the module graph acyclic
    sizing = [e for e in entries if e["kind"] == "m5_sizing"]
    if len(sizing) != 1:
        raise SetError(f"{where}: M5-MANIFEST.md needs exactly one m5_sizing entry (Gate 4's Q8 record)")
    sized = sizing[0]
    if lineage >= 2:
        restarts = [e for e in entries if e["kind"] == "restart" and e["lineage"] == lineage]
        if len(restarts) != 1:
            raise SetError(f"{where}: M5-MANIFEST.md needs exactly one restart entry for lineage {lineage}")
        restart = restarts[0]
        _m5_signed(spec, restart, where)
        checkpoint = restart.get("initial_checkpoint_sha256")
        if checkpoint is not None and not read_plans._is_sha(checkpoint):
            raise SetError(f"{where}: the restart entry's initial_checkpoint_sha256 is not a sha256")
        if "q8" in restart:
            sized = restart
    # PR4 round A4 item A (review item 2): the record's full consistency, its flags included, as the Rust
    # M5Sizing::from_q8_record checks it.
    try:
        needs_sign_off = deck_signal_summary.check_q8_record(sized["q8"])
    except ValueError as exc:
        raise SetError(f"{where}: lineage {lineage}'s Q8 record: {exc}") from exc
    if needs_sign_off:
        if "lead_authorization" not in sized:
            raise SetError(f"{where}: the Q8 record needs the research lead's lead_authorization line")
        _m5_signed(spec, sized, where, "lead_authorization")


def m5_panel_pin(spec: M5ManifestSpec, run: str) -> str | None:
    """Gate 4's panel pin of dose-m5/<run>: its one m5_panel entry's digest."""
    panels = [e for e in m5_manifest_entries(spec) if e.get("kind") == "m5_panel" and e.get("run") == run]
    if len(panels) > 1:
        raise SetError(f"dose-m5/{run}'s panel is pinned twice")
    return panels[0].get("panel_sha256") if panels else None


def verify_d8_v3_against_root(root: Path, man: dict[str, Any], *,
                              shakedown_manifest: ShakedownManifestSpec | None = None) -> None:
    """Enforce READ-PLAN-v3 Change 1 (Q2.1, Q2.2, New 1, New 2) against existing sets under
    `root/<namespace>/` and the D0.3b-pinned shakedown manifest. dose-m5 (D11.5, D11.8) takes the same
    on-disk rules, with its pinned M5-MANIFEST.md ([`M5ManifestSpec`]) in place of D0.3b's."""
    ns = man["namespace"]
    if ns not in read_plans.RESTART_NAMESPACES:
        return
    try:
        read_plans.check_d8_v3_manifest_shape(man)
    except read_plans.PlanError as exc:
        raise SetError(str(exc)) from exc
    n = read_plans.run_number(man["run"])
    ns_dir = Path(root) / ns

    # Every D8 restart run (v2+) must be explicitly authorized in the D0.3b-pinned shakedown manifest.
    restart_auth: dict[str, Any] | None = None
    if ns in read_plans.M5_RESTART_NAMESPACES:
        spec = shakedown_manifest if isinstance(shakedown_manifest, M5ManifestSpec) else None
        if shakedown_manifest is not None and spec is None:
            raise SetError(f"{ns}/{man['run']}/{man['set']}: a dose-m5 set is bound by M5-MANIFEST.md")
        verify_m5_read_binding(spec, man)
        # D11.5 item 4: a restart lineage trains B1 again from update 0, so every ordinal is read again.
        restart_auth = {"restart_kind": "amendment"} if n >= 2 else None
    elif n >= 2:
        if shakedown_manifest is None:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: D8 restart run {man['run']} requires a "
                "D0.3b-pinned shakedown manifest authorizing the restart"
            )
        sm_src, sm_sha, sm_repo, sm_branch = _unpack_shakedown_manifest(shakedown_manifest)
        sm = load_shakedown_manifest(sm_src, sm_sha, manifest_repo=sm_repo, lead_branch=sm_branch)
        restart_auth = sm["restarts"].get((ns, man["run"]))
        if restart_auth is None:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: D0.3b shakedown manifest does not authorize "
                f"restart run {ns}/{man['run']}"
            )
        if man["declaration_sha256"] != restart_auth["a6_part2_sha256"]:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: declaration_sha256 {man['declaration_sha256']!r} differs from "
                f"authorized a6_part2_sha256 {restart_auth['a6_part2_sha256']!r} in D0.3b shakedown manifest"
            )
        if man["replaces"] is not None:
            if restart_auth["replaces"].get(man["set"]) != man["replaces"]:
                raise SetError(
                    f"{ns}/{man['run']}/{man['set']}: D0.3b shakedown manifest does not authorize "
                    f"replacing {man['replaces']!r} with {man['set']!r} in {ns}/{man['run']}"
                )
            if restart_auth["retired"].get(man["set"]) != man["retired"]:
                raise SetError(
                    f"{ns}/{man['run']}/{man['set']}: retired {man['retired']} differs from D0.3b "
                    f"shakedown manifest authorized retired {restart_auth['retired'].get(man['set'])}"
                )

    earlier_hwm = 0
    earlier_sets: list[tuple[int, Path, dict[str, Any]]] = []
    all_other_sets: list[tuple[int, Path, dict[str, Any]]] = []
    for run_name in sorted(_names_if_present(ns_dir)):
        run_dir = ns_dir / run_name
        rm = read_plans.RUN_RE.fullmatch(run_name)
        if not rm or not run_dir.is_dir():
            continue
        r_num = int(rm.group(1))
        for s_dir in [run_dir / name for name in sorted(_names_if_present(run_dir))]:
            # PR4 round B4 (Neon advisory): a set is a folder (a link followed, as the Rust is_dir() follows
            # one) whose manifest.json is present by its own metadata; a stray file is passed over.
            if not s_dir.is_dir() or not _present(s_dir / "manifest.json"):
                continue
            s_man = load_manifest(s_dir)
            if s_man["run"] == man["run"] and s_man["set"] == man["set"]:
                continue
            all_other_sets.append((r_num, s_dir, s_man))
            if r_num < n:
                earlier_sets.append((r_num, s_dir, s_man))
                if s_man["reserved"] is not None:
                    earlier_hwm = max(earlier_hwm, s_man["reserved"][1])
    if man["units"][0] < earlier_hwm:
        raise SetError(
            f"{ns}/{man['run']}/{man['set']}: units start at {man['units'][0]}, below namespace high-water mark {earlier_hwm}"
        )
    if ns == "read-d8-aa" and n >= 2:
        if earlier_hwm == 0 or man["units"][0] != earlier_hwm:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: read-d8-aa restart must start at namespace high-water mark {earlier_hwm}, "
                f"got {man['units'][0]}"
            )
    if man["replaces"] is None:
        if ns in read_plans.DOSE_NAMESPACES and n >= 2 and man["set"] != "prep-panel":
            base_name, _ = _set_base_and_k(man["set"])
            is_full_restart = restart_auth is not None and restart_auth.get("restart_kind") == "amendment"
            same_kind_earlier = [
                (r_num, _set_base_and_k(s_man["set"])[1], s_dir, s_man)
                for r_num, s_dir, s_man in earlier_sets
                if s_man["kind"] == man["kind"] and _set_base_and_k(s_man["set"])[0] == base_name
            ]
            if same_kind_earlier:
                _, _, latest_dir, latest_man = max(same_kind_earlier, key=lambda item: (item[0], item[1]))
                interrupted, _ = is_d8_interrupted_set(latest_dir, latest_man)
                if interrupted:
                    raise SetError(
                        f"{ns}/{man['run']}/{man['set']}: earlier set {latest_man['run']}/{latest_man['set']} was interrupted, "
                        f"so this ordinal must use a -restart-<k> name and replaces"
                    )
                if man["kind"] == "plans" and _is_d8_completed_set(latest_dir, latest_man) and not is_full_restart:
                    raise SetError(
                        f"{ns}/{man['run']}/{man['set']}: earlier set {latest_man['run']}/{latest_man['set']} already completed "
                        f"on this build and cannot be replayed under a fresh name"
                    )
            if man["kind"] == "prep" and base_name.startswith("prep-dose-"):
                plan_base = base_name[len("prep-"):]
                plan_earlier = [
                    (r_num, _set_base_and_k(s_man["set"])[1], s_dir, s_man)
                    for r_num, s_dir, s_man in earlier_sets
                    if s_man["kind"] == "plans" and _set_base_and_k(s_man["set"])[0] == plan_base
                ]
                if plan_earlier:
                    _, _, latest_plan_dir, latest_plan_man = max(plan_earlier, key=lambda item: (item[0], item[1]))
                    if _is_d8_completed_set(latest_plan_dir, latest_plan_man) and not is_full_restart:
                        raise SetError(
                            f"{ns}/{man['run']}/{man['set']}: earlier plan set "
                            f"{latest_plan_man['run']}/{latest_plan_man['set']} already completed on this build; "
                            "cannot replay its prep under a fresh name"
                        )
        return

    # No forked restart histories: each predecessor may be replaced at most once across the namespace.
    for _, _, other_man in all_other_sets:
        if other_man["replaces"] == man["replaces"]:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: predecessor {man['replaces']!r} is already replaced by "
                f"{other_man['run']}/{other_man['set']} (forked restart history)"
            )

    pred_run, pred_set = man["replaces"].split("/", 1)
    pred_dir = ns_dir / pred_run / pred_set
    if not (pred_dir / "manifest.json").exists():
        raise SetError(f"{ns}/{man['run']}/{man['set']}: replaced set {man['replaces']!r} does not exist")
    pred_man = load_manifest(pred_dir)
    if (pred_man["namespace"], pred_man["family"], pred_man["kind"]) != (ns, man["family"], man["kind"]):
        raise SetError(f"{ns}/{man['run']}/{man['set']}: replaced set {man['replaces']!r} differs in family or kind")
    cur_base, cur_k = _set_base_and_k(man["set"])
    pred_base, pred_k = _set_base_and_k(pred_man["set"])
    if cur_base != pred_base:
        raise SetError(
            f"{ns}/{man['run']}/{man['set']}: base set {cur_base!r} does not match predecessor {pred_man['set']!r}"
        )
    same_base_earlier = [
        (r_num, _set_base_and_k(s_man["set"])[1], s_man)
        for r_num, _, s_man in earlier_sets
        if s_man["kind"] == man["kind"] and _set_base_and_k(s_man["set"])[0] == cur_base
    ]
    if ns == "read-d8-aa":
        if cur_k != pred_k + 1:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: restart index k = {cur_k} must follow predecessor k = {pred_k}"
            )
    else:
        # READ-PLAN-v3 section 5: in dose-d8, -restart-<k> numbers restarts of that ordinal across
        # the namespace starting at 1 (k = 1 + count of earlier restart sets of that ordinal).
        earlier_restart_count = sum(1 for _, k_val, _ in same_base_earlier if k_val > 0)
        want_k = 1 + earlier_restart_count
        if cur_k != want_k:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: restart index k = {cur_k}, expected {want_k} "
                f"(1 + {earlier_restart_count} earlier restart(s) of {cur_base})"
            )
        for _, _, other_man in all_other_sets:
            if other_man["kind"] == man["kind"] and _set_base_and_k(other_man["set"]) == (cur_base, cur_k):
                raise SetError(
                    f"{ns}/{man['run']}/{man['set']}: duplicate restart index k = {cur_k} for {cur_base} "
                    f"(already used by {other_man['run']}/{other_man['set']})"
                )
    # Require replacing the latest earlier instance of (kind, cur_base) across all earlier runs.
    if same_base_earlier:
        _, _, latest_man = max(same_base_earlier, key=lambda item: (item[0], item[1]))
        latest_ref = f"{latest_man['run']}/{latest_man['set']}"
        if man["replaces"] != latest_ref:
            raise SetError(
                f"{ns}/{man['run']}/{man['set']}: must replace latest predecessor {latest_ref!r}, not {man['replaces']!r}"
            )
    interrupted, reason = is_d8_interrupted_set(pred_dir, pred_man)
    if not interrupted:
        raise SetError(
            f"{ns}/{man['run']}/{man['set']}: replaced set {man['replaces']!r} is not an interrupted set ({reason})"
        )
    want_retired = d8_unused_reserved_ranges(pred_dir, pred_man)
    if man["retired"] != want_retired:
        raise SetError(
            f"{ns}/{man['run']}/{man['set']}: retired {man['retired']} differs from unused reserved ranges "
            f"{want_retired} of {man['replaces']}"
        )


RESTART_KINDS = ("amendment", "note")
MANIFEST_ENTRY_HEADING_RE = re.compile(r"^## Entry ([1-9]\d*): ([A-Za-z0-9_-]+)[ \t]*\r?$")
MANIFEST_TIME_ET_RE = re.compile(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2} ET$")
MANIFEST_FENCE_OPEN_RE = re.compile(r"^```([^\r\n]*)\r?$")
MANIFEST_FENCE_CLOSE_RE = re.compile(r"^```[ \t]*\r?$")


def _manifest_object_no_duplicates(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Refuse a manifest JSON object that repeats a key (json.loads would keep the last)."""
    out: dict[str, Any] = {}
    for key, value in pairs:
        if key in out:
            raise ValueError(f"duplicate key {key!r}")
        out[key] = value
    return out


def _manifest_reject_constant(token: str) -> Any:
    """Refuse NaN, Infinity and -Infinity, which strict JSON does not allow."""
    raise ValueError(f"non-standard JSON constant {token}")


def _parse_shakedown_manifest_entries_with_bytes(raw: bytes) -> list[tuple[dict[str, Any], bytes]]:
    """Parse structured `## Entry <seq>: <kind>` fenced-json blocks per SHAKEDOWN-MANIFEST-FORMAT.md,
    returning `(entry_dict, exact_entry_bytes)` pairs. Prose, non-Entry headings and proposals are
    commentary and are never parsed as entries. Validates seq continuity (1..k without gaps/duplicates),
    heading/block kind agreement, time_et format, files map, and exact prefix_sha256 over raw manifest
    bytes before each heading."""
    try:
        raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise SetError(f"shakedown manifest is not valid UTF-8: {exc}") from exc

    raw_lines = raw.splitlines(keepends=True)
    # Track exact byte offset of every line and locate top-level level-2 headings outside fences.
    line_offsets: list[int] = []
    pos = 0
    for ln in raw_lines:
        line_offsets.append(pos)
        pos += len(ln)

    headings: list[tuple[int, int, str]] = []
    in_fence = False
    for idx, raw_ln in enumerate(raw_lines):
        ln = raw_ln.decode("utf-8").rstrip("\n")
        if in_fence:
            if MANIFEST_FENCE_CLOSE_RE.match(ln):
                in_fence = False
            continue
        if MANIFEST_FENCE_OPEN_RE.match(ln):
            in_fence = True
            continue
        if ln.startswith("## "):
            headings.append((idx, line_offsets[idx], ln))
    if in_fence:
        raise SetError("shakedown manifest contains an unclosed fenced code block")

    parsed: list[tuple[dict[str, Any], bytes]] = []
    for h_pos, (line_idx, byte_off, h_line) in enumerate(headings):
        if not (h_line == "## Entry" or h_line.startswith("## Entry ") or h_line.startswith("## Entry:")):
            # Non-entry heading (commentary, proposal, notes): never parsed as authorization.
            continue
        hm = MANIFEST_ENTRY_HEADING_RE.match(h_line)
        if hm is None:
            raise SetError(f"malformed shakedown manifest entry heading: {h_line!r}")
        heading_seq = int(hm.group(1))
        heading_kind = hm.group(2)

        next_line_idx = headings[h_pos + 1][0] if h_pos + 1 < len(headings) else len(raw_lines)
        body_lines = [raw_lines[i].decode("utf-8") for i in range(line_idx + 1, next_line_idx)]
        json_blocks: list[str] = []
        block_fence_open = False
        block_tag = ""
        block_buf: list[str] = []
        fence_close_end_off: int | None = None
        for rel_i, bln in enumerate(body_lines):
            abs_line_idx = line_idx + 1 + rel_i
            bln_no_nl = bln.rstrip("\n")
            if not block_fence_open:
                fm = MANIFEST_FENCE_OPEN_RE.match(bln_no_nl)
                if fm is not None:
                    block_fence_open = True
                    block_tag = fm.group(1).strip()
                    block_buf = []
            else:
                if MANIFEST_FENCE_CLOSE_RE.match(bln_no_nl):
                    if block_tag == "json":
                        json_blocks.append("".join(block_buf))
                        fence_close_end_off = line_offsets[abs_line_idx] + len(raw_lines[abs_line_idx])
                    block_fence_open = False
                    block_tag = ""
                    block_buf = []
                else:
                    block_buf.append(bln)
        if block_fence_open:
            raise SetError(f"shakedown manifest entry {heading_seq} has an unclosed fenced block")
        if len(json_blocks) != 1 or fence_close_end_off is None:
            raise SetError(
                f"shakedown manifest entry {heading_seq} must contain exactly one fenced json block, "
                f"found {len(json_blocks)}"
            )
        # Keep the exact raw bytes from the heading start through the closing fence line,
        # preserving the closing fence's exact line terminator (LF, CRLF, or EOF).
        entry_bytes = raw[byte_off:fence_close_end_off]
        try:
            entry = json.loads(
                json_blocks[0],
                object_pairs_hook=_manifest_object_no_duplicates,
                parse_constant=_manifest_reject_constant,
            )
        except (json.JSONDecodeError, ValueError) as exc:
            raise SetError(f"shakedown manifest entry {heading_seq} has invalid JSON: {exc}") from exc
        if not isinstance(entry, dict):
            raise SetError(f"shakedown manifest entry {heading_seq} JSON block must be an object")

        seq = entry.get("seq")
        if type(seq) is not int or seq != heading_seq:
            raise SetError(
                f"shakedown manifest entry {heading_seq} JSON seq {seq!r} does not match heading"
            )
        expected_seq = len(parsed) + 1
        if seq != expected_seq:
            raise SetError(
                f"shakedown manifest seq discontinuity: expected {expected_seq}, got {seq}"
            )
        kind = entry.get("kind")
        if not isinstance(kind, str) or kind != heading_kind:
            raise SetError(
                f"shakedown manifest entry {seq} JSON kind {kind!r} does not match heading {heading_kind!r}"
            )
        time_et = entry.get("time_et")
        if not isinstance(time_et, str) or not MANIFEST_TIME_ET_RE.fullmatch(time_et):
            raise SetError(f"shakedown manifest entry {seq} has invalid time_et {time_et!r}")
        prefix_sha = entry.get("prefix_sha256")
        expected_prefix = hashlib.sha256(raw[:byte_off]).hexdigest()
        if not read_plans._is_sha(prefix_sha) or prefix_sha != expected_prefix:
            raise SetError(
                f"shakedown manifest entry {seq} prefix_sha256 {prefix_sha!r} differs from "
                f"manifest prefix {expected_prefix}"
            )
        files = entry.get("files")
        if not isinstance(files, dict):
            raise SetError(f"shakedown manifest entry {seq} must carry a 'files' object")
        for fpath, fsha in files.items():
            if not isinstance(fpath, str) or not fpath or not read_plans._is_sha(fsha):
                raise SetError(
                    f"shakedown manifest entry {seq} has invalid files entry {fpath!r}: {fsha!r}"
                )
        parsed.append((entry, entry_bytes))

    if not parsed:
        raise SetError("shakedown manifest contains no structured '## Entry <seq>: <kind>' entries")
    return parsed


def _parse_shakedown_manifest_entries(raw: bytes) -> list[dict[str, Any]]:
    return [entry for entry, _ in _parse_shakedown_manifest_entries_with_bytes(raw)]


def _valid_branch_name(name: Any) -> bool:
    return (
        isinstance(name, str)
        and bool(name)
        and not name.startswith("-")
        and not any(c.isspace() or ord(c) < 0x20 for c in name)
    )


def _run_git(
    repo: Path,
    args: list[str],
    *,
    text: bool = True,
    input_data: str | bytes | None = None,
) -> subprocess.CompletedProcess[Any]:
    try:
        return subprocess.run(
            ["git", "-C", str(repo), *args],
            input=input_data,
            capture_output=True,
            text=text,
            encoding="utf-8" if text else None,
            check=False,
            timeout=30,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise SetError(f"git is unavailable for shakedown manifest lead-branch check: {exc}") from exc


SHAKEDOWN_MANIFEST_FILENAME = "SHAKEDOWN-MANIFEST.md"


def _verify_restart_commit_on_lead_branch(
    manifest_path: Path,
    raw_manifest: bytes,
    seq: int,
    entry_bytes: bytes,
    entry1_bytes: bytes,
    manifest_repo: Path,
    lead_branch: str,
) -> str:
    """Verify per SHAKEDOWN-MANIFEST-FORMAT.md (r5 append-only rule) that:
    1. `manifest_path` has the fixed filename `SHAKEDOWN-MANIFEST.md` inside `manifest_repo`.
    2. `lead_branch` (from entry 1 `d0_signed`, never caller-chosen) resolves in `manifest_repo`.
    3. On `lead_branch`'s first-parent chain (`git rev-list --first-parent --parents <lead_ref>`),
       starting from the commit that creates `rel_path`:
       - The creation commit is not a merge, rename, or copy, and does not already contain the
         restart entry.
       - Every later first-parent commit keeps `rel_path` present and leaves all previous manifest
         bytes as an exact byte prefix of the new bytes (no rename, deletion/recreation,
         truncation, or rewrite of any byte, line endings included).
    4. The restart entry's introducing commit is the single-parent non-merge commit on that
       first-parent chain whose append adds entry `seq`, and the tip's entry `seq` (and entry 1)
       match the verified bytes verbatim.

    Scope limit (unsigned git history): this check verifies first-parent commit topology and
    exact append-only byte history on `lead_branch`; it does not verify cryptographic commit
    signatures or author identities. A fast-forward merge or rebase of a side-authored commit
    onto `lead_branch` produces a single-parent commit on the first-parent chain and cannot be
    distinguished from a direct lead commit without signed commits."""
    if manifest_path.name != SHAKEDOWN_MANIFEST_FILENAME:
        raise SetError(
            f"shakedown manifest restart entry {seq}: manifest filename must be "
            f"{SHAKEDOWN_MANIFEST_FILENAME!r}, got {manifest_path.name!r}"
        )
    if not _valid_branch_name(lead_branch):
        raise SetError(f"shakedown manifest restart entry {seq}: invalid lead_branch {lead_branch!r}")
    repo = Path(manifest_repo)
    if not repo.is_dir():
        raise SetError(f"shakedown manifest restart entry {seq}: manifest_repo {manifest_repo} does not exist")

    top = _run_git(repo, ["rev-parse", "--show-toplevel"])
    if top.returncode != 0 or not top.stdout.strip():
        err = (top.stderr or "").strip()
        raise SetError(f"shakedown manifest restart entry {seq}: manifest_repo {manifest_repo} is not a git repo: {err}")
    repo_root = Path(top.stdout.strip()).resolve()
    try:
        rel_path = manifest_path.resolve().relative_to(repo_root).as_posix()
    except ValueError as exc:
        raise SetError(
            f"shakedown manifest restart entry {seq}: manifest {manifest_path} is outside manifest_repo {repo_root}"
        ) from exc

    candidates = (
        [lead_branch] if lead_branch.startswith(("refs/heads/", "refs/remotes/"))
        else [f"refs/heads/{lead_branch}", f"refs/remotes/{lead_branch}"]
    )
    lead_ref: str | None = None
    for cand in candidates:
        ref_check = _run_git(repo_root, ["show-ref", "--verify", "--quiet", cand])
        if ref_check.returncode == 0:
            lead_ref = cand
            break
    if lead_ref is None:
        raise SetError(
            f"shakedown manifest restart entry {seq}: lead branch {lead_branch!r} not found in {repo_root}"
        )

    rev_res = _run_git(repo_root, ["rev-list", "--first-parent", "--parents", lead_ref])
    if rev_res.returncode != 0:
        err = (rev_res.stderr or "").strip()
        raise SetError(f"shakedown manifest restart entry {seq}: git rev-list failed: {err}")
    chain_tip_to_root: list[tuple[str, list[str]]] = []
    for ln in rev_res.stdout.splitlines():
        parts = ln.strip().split()
        if parts:
            chain_tip_to_root.append((parts[0], parts[1:]))
    if not chain_tip_to_root:
        raise SetError(f"shakedown manifest restart entry {seq}: lead branch {lead_branch!r} has no commits")

    # Resolve the blob OID of rel_path at every commit on the first-parent chain in one git call.
    batch_in = "".join(f"{c}:{rel_path}\n" for c, _ in chain_tip_to_root)
    batch_res = _run_git(
        repo_root, ["cat-file", "--batch-check=%(objecttype) %(objectname)"], input_data=batch_in
    )
    if batch_res.returncode != 0:
        err = (batch_res.stderr or "").strip()
        raise SetError(f"shakedown manifest restart entry {seq}: git cat-file --batch-check failed: {err}")
    batch_lines = batch_res.stdout.splitlines()
    if len(batch_lines) != len(chain_tip_to_root):
        raise SetError(
            f"shakedown manifest restart entry {seq}: unexpected git cat-file --batch-check output length"
        )
    blob_oids_tip_to_root: list[str | None] = []
    for bln in batch_lines:
        if bln.startswith("blob "):
            blob_oids_tip_to_root.append(bln.split()[1])
        else:
            blob_oids_tip_to_root.append(None)

    blob_raw_cache: dict[str, bytes] = {}
    blob_entry_cache: dict[str, dict[int, bytes]] = {}

    def read_blob(blob_oid: str) -> bytes:
        if blob_oid not in blob_raw_cache:
            blob = _run_git(repo_root, ["cat-file", "blob", blob_oid], text=False)
            if blob.returncode != 0:
                raise SetError(f"shakedown manifest restart entry {seq}: git cat-file blob {blob_oid} failed")
            blob_raw_cache[blob_oid] = blob.stdout
        return blob_raw_cache[blob_oid]

    def parse_blob_entries(blob_oid: str, commit: str) -> dict[int, bytes]:
        if blob_oid not in blob_entry_cache:
            raw_blob = read_blob(blob_oid)
            try:
                parsed_blob = _parse_shakedown_manifest_entries_with_bytes(raw_blob)
            except SetError as exc:
                raise SetError(
                    f"shakedown manifest restart entry {seq}: invalid manifest at commit {commit} "
                    f"on lead branch {lead_branch!r}: {exc}"
                ) from exc
            blob_entry_cache[blob_oid] = {e["seq"]: eb for e, eb in parsed_blob}
        return blob_entry_cache[blob_oid]

    # Check tip first: the verified manifest must be an exact prefix of (or equal to) the tip blob,
    # and both entry 1 and entry seq at the tip must match the verified bytes verbatim.
    tip_oid = blob_oids_tip_to_root[0]
    if tip_oid is None:
        raise SetError(
            f"shakedown manifest restart entry {seq}: {rel_path!r} not present at lead branch {lead_branch!r} tip"
        )
    tip_raw = read_blob(tip_oid)
    tip_entries = parse_blob_entries(tip_oid, chain_tip_to_root[0][0])
    if seq not in tip_entries:
        raise SetError(
            f"shakedown manifest restart entry {seq}: entry not present at lead branch {lead_branch!r} tip"
        )
    if tip_entries[seq] != entry_bytes:
        raise SetError(
            f"shakedown manifest restart entry {seq}: entry bytes at lead branch {lead_branch!r} tip "
            "differ from verified entry"
        )
    if tip_entries.get(1) != entry1_bytes:
        raise SetError(
            f"shakedown manifest restart entry {seq}: entry 1 bytes at lead branch {lead_branch!r} tip "
            "differ from verified entry 1"
        )
    if not tip_raw.startswith(raw_manifest) or (
        len(tip_raw) > len(raw_manifest) and not raw_manifest.endswith(b"\n")
    ):
        raise SetError(
            f"shakedown manifest restart entry {seq}: verified manifest bytes are not an exact byte prefix "
            f"of {rel_path!r} at lead branch {lead_branch!r} tip"
        )

    # Walk chronologically (root -> tip) along lead_branch's first-parent chain from the commit
    # that creates rel_path, enforcing strict byte-for-byte append-only history at every step.
    chain_chron = list(reversed(list(zip(chain_tip_to_root, blob_oids_tip_to_root))))
    create_idx = next((idx for idx, (_, oid) in enumerate(chain_chron) if oid is not None), None)
    if create_idx is None:
        raise SetError(
            f"shakedown manifest restart entry {seq}: {rel_path!r} never created on lead branch {lead_branch!r}"
        )
    (create_commit, create_parents), create_oid = chain_chron[create_idx]
    assert create_oid is not None
    if len(create_parents) >= 2:
        raise SetError(
            f"shakedown manifest restart entry {seq}: manifest {rel_path!r} was created on lead branch "
            f"{lead_branch!r} by merge commit {create_commit}"
        )
    if len(create_parents) == 1:
        diff_res = _run_git(
            repo_root,
            ["diff-tree", "-r", "-M", "-C", "--find-copies-harder", "--name-status", "--no-commit-id", "-z",
             create_parents[0], create_commit],
        )
        if diff_res.returncode != 0:
            err = (diff_res.stderr or "").strip()
            raise SetError(f"shakedown manifest restart entry {seq}: git diff-tree failed: {err}")
        tokens = diff_res.stdout.split("\0")
        t_idx = 0
        while t_idx < len(tokens) and tokens[t_idx]:
            status = tokens[t_idx]
            if status.startswith(("R", "C")):
                if t_idx + 2 >= len(tokens):
                    break
                old_p, new_p = tokens[t_idx + 1], tokens[t_idx + 2]
                if new_p == rel_path:
                    raise SetError(
                        f"shakedown manifest restart entry {seq}: manifest {rel_path!r} was created by "
                        f"rename/copy from {old_p!r} in commit {create_commit}"
                    )
                t_idx += 3
            else:
                t_idx += 2

    prev_oid = create_oid
    prev_raw = read_blob(create_oid)
    create_entries = parse_blob_entries(create_oid, create_commit)
    if seq in create_entries:
        raise SetError(
            f"shakedown manifest restart entry {seq}: restart entry cannot be introduced in the commit "
            f"{create_commit} that creates {rel_path!r} (must be appended in a later non-merge commit)"
        )

    intro_commit: str | None = None
    intro_entry_bytes: bytes | None = None
    for (commit, parents), oid in chain_chron[create_idx + 1:]:
        if oid is None:
            raise SetError(
                f"shakedown manifest restart entry {seq}: commit {commit} on lead branch {lead_branch!r} "
                f"deleted or renamed away {rel_path!r} (append-only violation)"
            )
        if oid == prev_oid:
            continue
        curr_raw = read_blob(oid)
        if len(curr_raw) < len(prev_raw):
            raise SetError(
                f"shakedown manifest restart entry {seq}: commit {commit} on lead branch {lead_branch!r} "
                f"truncated {rel_path!r} (append-only violation)"
            )
        if not curr_raw.startswith(prev_raw):
            raise SetError(
                f"shakedown manifest restart entry {seq}: commit {commit} on lead branch {lead_branch!r} "
                f"rewrote earlier bytes of {rel_path!r} (append-only violation, line endings included)"
            )
        curr_entries = parse_blob_entries(oid, commit)
        if intro_commit is None:
            if seq in curr_entries:
                if len(parents) != 1:
                    kind_desc = "merge commit" if len(parents) >= 2 else "root commit"
                    raise SetError(
                        f"shakedown manifest restart entry {seq}: introduced on lead branch {lead_branch!r} "
                        f"by {kind_desc} {commit} (must be a single-parent non-merge commit on the "
                        "first-parent chain)"
                    )
                intro_commit = commit
                intro_entry_bytes = curr_entries[seq]
        else:
            if seq not in curr_entries or curr_entries[seq] != intro_entry_bytes:
                raise SetError(
                    f"shakedown manifest restart entry {seq}: later first-parent commit {commit} on "
                    f"lead branch {lead_branch!r} changed entry bytes"
                )
        prev_oid = oid
        prev_raw = curr_raw

    if intro_commit is None:
        raise SetError(
            f"shakedown manifest restart entry {seq}: commit introducing entry not found on "
            f"lead branch {lead_branch!r} first-parent chain"
        )
    if intro_entry_bytes != entry_bytes:
        raise SetError(
            f"shakedown manifest restart entry {seq}: entry bytes at introducing commit {intro_commit} "
            f"differ from verified entry"
        )
    return intro_commit


def load_shakedown_manifest(
    manifest: Path | bytes,
    expected_sha256: str,
    *,
    manifest_repo: Path | None = None,
    lead_branch: str | None = None,
) -> dict[str, Any]:
    """Q2.4, R3 & R4: Verify the shakedown manifest (D0.3b, SHAKEDOWN-MANIFEST-FORMAT.md) against its
    pinned sha256 BEFORE trusting any panel digest or restart authorization inside it. Only structured
    fenced json blocks under `## Entry <seq>: <kind>` are read; prose never counts as authorization.
    Every `restart` entry also verifies via `manifest_repo` that it was introduced by a single-parent
    non-merge commit on the first-parent chain of entry 1 (`d0_signed`)'s `lead_branch`, with no later
    first-parent commit modifying its bytes. `lead_branch`, if passed by the caller, is checked only as
    an assertion against entry 1's `lead_branch`."""
    if not read_plans._is_sha(expected_sha256):
        raise SetError("shakedown manifest D0.3b pin must be a 64-char hex sha256")
    if lead_branch is not None and manifest_repo is None:
        raise SetError("lead_branch assertion requires manifest_repo")
    manifest_path: Path | None
    manifest_dir: Path | None
    if isinstance(manifest, (bytes, bytearray)):
        raw = bytes(manifest)
        manifest_path = None
        manifest_dir = None
    else:
        manifest_path = Path(manifest)
        raw = _read_regular(manifest_path)
        manifest_dir = manifest_path.resolve().parent
    actual_sha = hashlib.sha256(raw).hexdigest()
    if actual_sha != expected_sha256:
        raise SetError(
            f"shakedown manifest sha256 {actual_sha} differs from D0.3b pin {expected_sha256}"
        )

    entries_with_bytes = _parse_shakedown_manifest_entries_with_bytes(raw)
    entries = [e for e, _ in entries_with_bytes]
    entry1, entry1_bytes = entries_with_bytes[0]
    manifest_lead_branch: str | None = None
    if entry1["kind"] == "d0_signed":
        lb = entry1.get("lead_branch")
        if not _valid_branch_name(lb):
            raise SetError(
                "shakedown manifest entry 1 (d0_signed) must carry a valid non-empty 'lead_branch' string"
            )
        manifest_lead_branch = lb
        if lead_branch is not None and lead_branch != manifest_lead_branch:
            raise SetError(
                f"caller lead_branch {lead_branch!r} disagrees with manifest entry 1 lead_branch "
                f"{manifest_lead_branch!r}"
            )
    elif lead_branch is not None:
        raise SetError(
            "caller passed lead_branch assertion, but shakedown manifest entry 1 is not 'd0_signed'"
        )
    panels: dict[str, str] = {}
    restarts: dict[tuple[str, str], dict[str, Any]] = {}

    def record_panel(run: str, digest: str) -> None:
        try:
            read_plans.check_run("dose-d8", run)
        except read_plans.PlanError as exc:
            raise SetError(f"shakedown manifest invalid dose-d8 run {run!r}: {exc}") from exc
        if not read_plans._is_sha(digest):
            raise SetError(f"shakedown manifest invalid panel sha256 for {run}: {digest!r}")
        if run in panels and panels[run] != digest:
            raise SetError(f"shakedown manifest records conflicting panel digests for dose-d8 {run}")
        panels[run] = digest

    for entry, entry_bytes in entries_with_bytes:
        seq = entry["seq"]
        kind = entry["kind"]
        if kind == "panel":
            p_obj = entry.get("panel")
            if isinstance(p_obj, dict):
                prun = p_obj.get("run")
                psha = p_obj.get("sha256")
                if not isinstance(prun, str) or not isinstance(psha, str):
                    raise SetError(f"shakedown manifest panel entry {seq} has invalid panel object")
                record_panel(prun, psha)
            elif "run" in entry and ("panel_sha256" in entry or "sha256" in entry):
                record_panel(entry["run"], entry.get("panel_sha256") or entry.get("sha256"))
            else:
                raise SetError(f"shakedown manifest panel entry {seq} lacks panel run and sha256")
        elif kind == "restart":
            run = entry.get("run")
            if not isinstance(run, str) or not read_plans.RUN_RE.fullmatch(run) or read_plans.run_number(run) < 2:
                raise SetError(f"shakedown manifest restart entry {seq} requires run v2 or later, got {run!r}")
            rkind = entry.get("restart_kind")
            if rkind not in RESTART_KINDS:
                raise SetError(
                    f"shakedown manifest restart entry {seq} restart_kind must be 'amendment' or 'note', got {rkind!r}"
                )
            note_path = entry.get("note_path")
            note_sha = entry.get("note_sha256")
            sig_line = entry.get("signature_line")
            a6_part2_sha = entry.get("a6_part2_sha256")
            if not isinstance(note_path, str) or not note_path:
                raise SetError(f"shakedown manifest restart entry {seq} requires non-empty note_path")
            if not read_plans._is_sha(note_sha):
                raise SetError(f"shakedown manifest restart entry {seq} requires valid note_sha256")
            if (not isinstance(sig_line, str) or not sig_line or "\n" in sig_line or "\r" in sig_line
                    or not sig_line.startswith("Research lead,")):
                raise SetError(
                    f"shakedown manifest restart entry {seq} signature_line must be a single non-empty line "
                    f"starting with 'Research lead,', got {sig_line!r}"
                )
            if not read_plans._is_sha(a6_part2_sha):
                raise SetError(f"shakedown manifest restart entry {seq} requires valid a6_part2_sha256")

            note_p = Path(note_path)
            if not note_p.is_absolute() and manifest_dir is not None:
                note_p = manifest_dir / note_p
            if not note_p.is_file():
                raise SetError(f"shakedown manifest restart entry {seq} note_path {note_path!r} does not exist")
            note_raw = _read_regular(note_p)
            actual_note_sha = hashlib.sha256(note_raw).hexdigest()
            if actual_note_sha != note_sha:
                raise SetError(
                    f"shakedown manifest restart entry {seq} note_path sha256 {actual_note_sha} "
                    f"differs from note_sha256 {note_sha}"
                )
            try:
                note_text = note_raw.decode("utf-8")
            except UnicodeDecodeError as exc:
                raise SetError(f"shakedown manifest restart entry {seq} note file is not UTF-8: {exc}") from exc
            if sig_line not in note_text.replace("\r\n", "\n").splitlines():
                raise SetError(
                    f"shakedown manifest restart entry {seq} signature_line does not appear verbatim in {note_path!r}"
                )

            panel_obj = entry.get("panel")
            auth_namespaces: set[str] = set()
            if panel_obj is not None:
                if not isinstance(panel_obj, dict) or panel_obj.get("run") != run or not read_plans._is_sha(panel_obj.get("sha256")):
                    raise SetError(
                        f"shakedown manifest restart entry {seq} panel must be null or {{run: {run!r}, sha256: <sha>}}"
                    )
                record_panel(run, panel_obj["sha256"])
                auth_namespaces.add("dose-d8")

            raw_ns = entry.get("namespaces")
            if raw_ns is not None:
                if not isinstance(raw_ns, list) or any(ns not in read_plans.D8_RESTART_NAMESPACES for ns in raw_ns):
                    raise SetError(f"shakedown manifest restart entry {seq} has invalid namespaces {raw_ns!r}")
                auth_namespaces.update(raw_ns)

            replacements = entry.get("replacements")
            if not isinstance(replacements, list):
                raise SetError(f"shakedown manifest restart entry {seq} requires a 'replacements' list")
            rep_by_ns: dict[str, dict[str, str]] = {}
            ret_by_ns: dict[str, dict[str, list[list[int]]]] = {}
            for r_idx, rep in enumerate(replacements):
                if not isinstance(rep, dict):
                    raise SetError(f"shakedown manifest restart entry {seq} replacements[{r_idx}] must be an object")
                r_ns = rep.get("namespace")
                r_set = rep.get("set")
                r_pred = rep.get("replaces")
                r_ret = rep.get("retired")
                if r_ns not in read_plans.D8_RESTART_NAMESPACES:
                    raise SetError(
                        f"shakedown manifest restart entry {seq} replacements[{r_idx}] invalid namespace {r_ns!r}"
                    )
                if not isinstance(r_set, str) or not r_set or read_plans.RESTART_SUFFIX_RE.fullmatch(r_set) is None:
                    raise SetError(
                        f"shakedown manifest restart entry {seq} replacements[{r_idx}] invalid set {r_set!r}"
                    )
                if not isinstance(r_pred, str) or "/" not in r_pred:
                    raise SetError(
                        f"shakedown manifest restart entry {seq} replacements[{r_idx}] invalid replaces {r_pred!r}"
                    )
                if not isinstance(r_ret, list):
                    raise SetError(
                        f"shakedown manifest restart entry {seq} replacements[{r_idx}] retired must be a list"
                    )
                norm_ret = [_range(rng, f"entry {seq} replacements[{r_idx}].retired") for rng in r_ret]
                auth_namespaces.add(r_ns)
                ns_reps = rep_by_ns.setdefault(r_ns, {})
                ns_rets = ret_by_ns.setdefault(r_ns, {})
                if r_set in ns_reps and (ns_reps[r_set] != r_pred or ns_rets[r_set] != norm_ret):
                    raise SetError(
                        f"shakedown manifest restart entry {seq} conflicting replacement for {r_ns}/{run}/{r_set}"
                    )
                ns_reps[r_set] = r_pred
                ns_rets[r_set] = norm_ret

            if not auth_namespaces:
                raise SetError(
                    f"shakedown manifest restart entry {seq} must authorize at least one namespace "
                    "via panel, replacements or namespaces"
                )
            if manifest_lead_branch is None:
                raise SetError(
                    f"shakedown manifest restart entry {seq} requires entry 1 (d0_signed) to declare "
                    "a valid 'lead_branch'"
                )
            if manifest_repo is None:
                raise SetError(
                    f"shakedown manifest restart entry {seq} requires manifest_repo to verify the "
                    f"commit on lead branch {manifest_lead_branch!r}"
                )
            if manifest_path is None:
                raise SetError(
                    f"shakedown manifest restart entry {seq} requires a manifest file path inside manifest_repo"
                )
            commit_sha = _verify_restart_commit_on_lead_branch(
                manifest_path, raw, seq, entry_bytes, entry1_bytes, manifest_repo, manifest_lead_branch
            )
            for ns in sorted(auth_namespaces):
                key = (ns, run)
                slot = restarts.setdefault(key, {
                    "restart_kind": rkind,
                    "a6_part2_sha256": a6_part2_sha,
                    "note_path": note_path,
                    "note_sha256": note_sha,
                    "signature_line": sig_line,
                    "commit": commit_sha,
                    "replaces": {},
                    "retired": {},
                })
                if (slot["restart_kind"], slot["a6_part2_sha256"], slot["note_sha256"]) != (
                        rkind, a6_part2_sha, note_sha):
                    raise SetError(f"shakedown manifest conflicting restart authorization for {ns}/{run}")
                for s_name, pred_ref in rep_by_ns.get(ns, {}).items():
                    ret_val = ret_by_ns[ns][s_name]
                    if s_name in slot["replaces"] and (
                            slot["replaces"][s_name] != pred_ref or slot["retired"][s_name] != ret_val):
                        raise SetError(f"shakedown manifest conflicting replacement for {ns}/{run}/{s_name}")
                    slot["replaces"][s_name] = pred_ref
                    slot["retired"][s_name] = ret_val

    return {"entries": entries, "panels": panels, "restarts": restarts}


def load_shakedown_manifest_panels(
    manifest: Path | bytes,
    expected_sha256: str,
    *,
    manifest_repo: Path | None = None,
    lead_branch: str | None = None,
) -> dict[str, str]:
    """Q2.4: Verify the shakedown manifest (D0.3b) against its pinned sha256 BEFORE trusting any
    panel digest inside it, then return {run: panel_sha256} for dose-d8."""
    panels = load_shakedown_manifest(
        manifest, expected_sha256, manifest_repo=manifest_repo, lead_branch=lead_branch
    )["panels"]
    if not panels:
        raise SetError("shakedown manifest records no dose-d8 panel digest")
    return panels


def resolve_pinned_panel(man: dict[str, Any], pinned_panel: str | None,
                         shakedown_manifest: ShakedownManifestSpec | None) -> str:
    """Resolve the pinned panel digest for a dose or d13 set (Q2.4)."""
    run = man["run"]
    if isinstance(shakedown_manifest, M5ManifestSpec):
        # PR4 round A2 finding 6: the lineage's own pin, its run's m5_panel entry; a restart lineage's
        # fresh panel is never compared with v1's declaration digest.
        verify_m5_read_binding(shakedown_manifest, man)
        resolved = m5_panel_pin(shakedown_manifest, run)
        if resolved is None or (pinned_panel is not None and run == read_plans.RUN and pinned_panel != resolved):
            raise SetError(f"{man['namespace']}/{run}/{man['set']}: its run's m5_panel entry pins no matching panel")
        return resolved
    if shakedown_manifest is not None:
        sm_src, sm_sha, sm_repo, sm_branch = _unpack_shakedown_manifest(shakedown_manifest)
        panels = load_shakedown_manifest_panels(sm_src, sm_sha, manifest_repo=sm_repo, lead_branch=sm_branch)
        if run not in panels:
            raise SetError(f"shakedown manifest has no pinned panel digest for {man['namespace']} run {run}")
        resolved = panels[run]
        if pinned_panel is not None and run == read_plans.RUN and pinned_panel != resolved:
            raise SetError("declaration panel_sha256 disagrees with the D0.3b shakedown manifest for v1")
        return resolved
    if man["namespace"] == "dose-d8" and run != read_plans.RUN:
        raise SetError(
            f"dose-d8 restart run {run} requires a D0.3b-pinned shakedown manifest for its panel digest"
        )
    if pinned_panel is None:
        raise SetError("a dose or d13 set requires a pinned panel digest")
    return pinned_panel


def verify_set_restarts(opened_set: dict[str, Any], *, n_b: int | None = None, n_c: int | None = None,
                        shakedown_manifest: ShakedownManifestSpec | None = None) -> None:
    """Verify restart and shared-prefix restart rules from the reader entry point (A6.7, section 7, v3)."""
    man = opened_set["manifest"]
    set_dir = Path(opened_set["set_dir"])
    root = set_dir.parents[2]
    if man["namespace"] in read_plans.RESTART_NAMESPACES:
        verify_d8_v3_against_root(root, man, shakedown_manifest=shakedown_manifest)
        if man["prep_set"] is not None:
            prep_path, _, _ = man["prep_set"].rpartition("/exec-")
            prep_dir = root / prep_path
            prep_man = load_manifest(prep_dir)
            verify_d8_v3_against_root(root, prep_man, shakedown_manifest=shakedown_manifest)
        return
    if man["replaces"] is not None:
        pred_dir = set_dir.parent / man["replaces"]
        if not (pred_dir / "manifest.json").exists():
            raise SetError(f"replaced set {man['replaces']!r} does not exist at {pred_dir}")
        pred_man = load_manifest(pred_dir)
        check_restart(pred_man, man)
    if man["prep_set"] is not None:
        prep_path, _, _ = man["prep_set"].rpartition("/exec-")
        prep_dir = root / prep_path
        prep_man = load_manifest(prep_dir)
        if prep_man["family"] == "b_c" and prep_man["replaces"] is not None:
            if n_b is None or n_c is None:
                raise SetError("shared-prefix restart check requires both n_b and n_c")
            chain: list[dict[str, Any]] = []
            cur = prep_man
            seen = {cur["set"]}
            while cur["replaces"] is not None:
                prev_name = cur["replaces"]
                if prev_name in seen:
                    raise SetError(f"cycle in b_c prep replaces chain at {prev_name!r}")
                seen.add(prev_name)
                prev_dir = prep_dir.parent / prev_name
                if not (prev_dir / "manifest.json").exists():
                    raise SetError(f"replaced b_c prep set {prev_name!r} does not exist")
                cur = load_manifest(prev_dir)
                chain.append(cur)
            chain.reverse()
            # Scan all sibling b_c prep manifests in the same run directory so any competing
            # earlier b_c reservation (even outside this replaces chain) advances f'.
            siblings: dict[str, dict[str, Any]] = {}
            for s_dir in [prep_dir.parent / name for name in sorted(_names_if_present(prep_dir.parent))]:
                # PR4 round B4: a set is a folder whose manifest.json is present by its own metadata.
                if not s_dir.is_dir() or not _present(s_dir / "manifest.json"):
                    continue
                s_man = load_manifest(s_dir)
                if s_man["kind"] == "prep" and s_man["family"] == "b_c":
                    siblings[s_man["set"]] = s_man
            # Exclude prep_man itself and any later descendants whose replaces chain leads to prep_man.
            descendants = {prep_man["set"]}
            changed = True
            while changed:
                changed = False
                for name, s_man in siblings.items():
                    if name not in descendants and s_man["replaces"] in descendants:
                        descendants.add(name)
                        changed = True
            chain_names = {m["set"] for m in chain}
            extra_prior = [
                s_man for name, s_man in sorted(siblings.items())
                if name not in descendants and name not in chain_names
            ]
            # Place direct predecessor (chain[-1]) last so check_shared_prefix_restart checks replaces against it.
            prior_bc = extra_prior + chain
            check_shared_prefix_restart(prior_bc, prep_man, n_b, n_c)
            if man["look"] == 1 and man["units"][0] != prep_man["units"][0]:
                raise SetError(
                    f"restarted look-1 set starts at unit {man['units'][0]}, expected shared prefix f' = {prep_man['units'][0]}"
                )


# ---------------------------------------------------------------------------------------------
# Frozen panels (v1 section 5, v2 change 2, v3 change 2)


def panel_set_names(namespace: str, set_name: str) -> tuple[str, str]:
    """(prep-panel set, panel set) of a dose or d13 set; in `test` they hang from the fixture name."""
    if namespace == read_plans.TEST:
        base = read_plans.fixture_base(set_name)
        return f"{base}-prep-panel", f"{base}-panel"
    return "prep-panel", "panel"


def verify_panel(root: Path, namespace: str, pinned: str, *, pool_doc: Any, constants_doc: Any,
                 pool_sha256: str, constants_sha256: str, set_name: str = "", run: str = read_plans.RUN,
                 card_index: tuple[Any, str] | None = None, cube_table: tuple[Any, str] | None = None,
                 shakedown_manifest: ShakedownManifestSpec | None = None) -> dict[str, Any]:
    """Rebuild panel.json from the accepted prep-panel execution, require identical bytes and the
    pinned digest. Returns the panel. The stage-1 prep-panel set itself is never checked against a
    pinned panel (read plan v2 change 2)."""
    try:
        read_plans.check_run(namespace, run)
    except read_plans.PlanError as exc:
        raise SetError(str(exc)) from exc
    if namespace != read_plans.TEST and (card_index is None or cube_table is None):
        raise SetError(f"live panel verification in {namespace} requires pinned card_index and cube_table")
    prep_name, panel_name = panel_set_names(namespace, set_name)
    panel_path = Path(root) / namespace / run / panel_name / "panel.json"
    if not panel_path.exists():
        raise SetError(f"panel.json is missing at {namespace}/{run}/{panel_name}")
    if _sha_file(panel_path) != pinned:
        raise SetError("panel.json does not hash to the pinned panel digest")
    panel = _load(panel_path)
    if panel.get("run") != run:
        raise SetError(f"panel.json run {panel.get('run')!r} differs from expected run {run!r}")
    prep_dir = Path(root) / namespace / run / prep_name
    prep_man = load_manifest(prep_dir)
    if prep_man["run"] != run:
        raise SetError(f"prep-panel run {prep_man['run']!r} differs from expected run {run!r}")
    if prep_man["panel_sha256"] is not None:
        raise SetError("the stage-1 prep-panel set runs with panel_sha256 null")
    if namespace in read_plans.RESTART_NAMESPACES:
        verify_d8_v3_against_root(Path(root), prep_man, shakedown_manifest=shakedown_manifest)
    accepted = accept_prep_set(prep_dir, prep_man)
    family = prep_man["family"]
    builders = None
    if family == "d13":
        first = panel["drafts"][0]["built"]
        builders = {d["row"]: d["builder"] for d in first if d["row"] != "stated"}
    rebuilt = read_plans.assemble_panel(family, namespace, prep_man, accepted["execution"], accepted["outputs"],
                                        pins=panel["pins"], builders=builders, pool_doc=pool_doc,
                                        constants_doc=constants_doc, pool_sha256=pool_sha256,
                                        constants_sha256=constants_sha256, card_index=card_index,
                                        cube_table=cube_table)
    if read_plans.serialize(rebuilt).encode("utf-8") != _read_regular(panel_path):
        raise SetError("panel.json differs from its rebuild from the accepted prep-panel execution")
    return panel


# ---------------------------------------------------------------------------------------------
# Opening a plan set for reading


def check_prep_dose_set(set_dir: Path, pinned_panel: str | None = None, *, pool: tuple[Any, str],
                        constants: tuple[Any, str],
                        card_index: tuple[Any, str] | None = None,
                        cube_table: tuple[Any, str] | None = None,
                        shakedown_manifest: ShakedownManifestSpec | None = None) -> dict[str, Any]:
    """A downstream prep-dose-<ordinal> set: it carries the pinned panel digest, and each accepted
    result's draft pools equal the panel's. (prep-panel is exempt: read plan v2 change 2.)"""
    set_dir = Path(set_dir)
    man = load_manifest(set_dir)
    root = set_dir.parents[2]
    if man["namespace"] in read_plans.RESTART_NAMESPACES:
        verify_d8_v3_against_root(root, man, shakedown_manifest=shakedown_manifest)
    resolved_panel = resolve_pinned_panel(man, pinned_panel, shakedown_manifest)
    if man["panel_sha256"] != resolved_panel:
        raise SetError("a prep-dose set carries the pinned panel digest")
    panel = verify_panel(root, man["namespace"], resolved_panel, pool_doc=pool[0],
                         constants_doc=constants[0], pool_sha256=pool[1], constants_sha256=constants[1],
                         set_name=man["set"], run=man["run"],
                         card_index=card_index, cube_table=cube_table,
                         shakedown_manifest=shakedown_manifest)
    accepted = accept_prep_set(set_dir, man)
    by_unit = {d["unit"]: d for d in panel["drafts"]}
    for unit, (result, _) in accepted["outputs"].items():
        if unit not in by_unit or result["draft"]["pools"] != by_unit[unit]["pools"]:
            raise SetError(f"prep-dose unit {unit}'s pools differ from the panel's")
    return accepted


TIMING_KEYS = ("game", "attempt", "elapsed_ms", "host")


def load_timing_side_files(set_dir: Path, execution: int, records: dict[int, dict[str, Any]]
                           ) -> dict[int, dict[int, dict[str, Any]]] | None:
    """Load and validate exec-<e>/timing/pod-<pod_index>.jsonl side files (READ-PLAN-v1 section 5).
    Returns None when the timing directory is absent; raises SetError on malformed or incomplete files."""
    timing_dir = Path(set_dir) / f"exec-{execution}" / "timing"
    if not timing_dir.exists():
        return None
    if not timing_dir.is_dir():
        raise SetError(f"{timing_dir} is not a directory")
    out: dict[int, dict[int, dict[str, Any]]] = {}
    for pod_index, rec in sorted(records.items()):
        path = timing_dir / f"pod-{pod_index}.jsonl"
        if not path.exists():
            raise SetError(f"missing timing side file {path.name}")
        per_game: dict[int, dict[str, Any]] = {}
        try:
            lines = _read_regular(path).decode("utf-8").splitlines()
        except (OSError, UnicodeDecodeError) as exc:
            raise SetError(f"timing/{path.name} is unreadable: {exc}") from exc
        for lineno, raw in enumerate(lines, 1):
            if not raw.strip():
                continue
            try:
                entry = read_plans.strict_loads(raw.encode("utf-8"))
            except ValueError as exc:
                raise SetError(f"timing/{path.name}:{lineno} is not valid JSON: {exc}") from exc
            if not isinstance(entry, dict) or tuple(entry.keys()) != TIMING_KEYS:
                raise SetError(f"timing/{path.name}:{lineno} must have keys {TIMING_KEYS}")
            game = entry["game"]
            attempt = entry["attempt"]
            elapsed_ms = entry["elapsed_ms"]
            host = entry["host"]
            if type(game) is not int or not (0 <= game <= pod_record.U32):
                raise SetError(f"timing/{path.name}:{lineno}: game must be a u32")
            if type(attempt) is not int or attempt != 0:
                raise SetError(f"timing/{path.name}:{lineno}: read attempt must be 0")
            if type(elapsed_ms) is not int or not (0 <= elapsed_ms <= pod_record.U64):
                raise SetError(f"timing/{path.name}:{lineno}: elapsed_ms must be a u64")
            if not isinstance(host, str) or not host:
                raise SetError(f"timing/{path.name}:{lineno}: host must be a non-empty string")
            if game in per_game:
                raise SetError(f"timing/{path.name}:{lineno}: duplicate timing entry for game {game}")
            per_game[game] = entry
        expected_games = {g["game"] for g in rec["games"]}
        if set(per_game) != expected_games:
            raise SetError(
                f"timing/{path.name} covers games {sorted(per_game)}, expected {sorted(expected_games)}"
            )
        out[pod_index] = per_game
    return out


def open_plan_set(set_dir: Path, declaration_sha: str, *, pool: tuple[Any, str] | None = None,
                  constants: tuple[Any, str] | None = None, pinned_panel: str | None = None,
                  card_index: tuple[Any, str] | None = None, cube_table: tuple[Any, str] | None = None,
                  expected_pins: Any = None, expected_pilot: Any = None, expected_picker: Any = None,
                  expected_builders: dict[str, Any] | None = None,
                  shakedown_manifest: ShakedownManifestSpec | None = None) -> dict[str, Any]:
    """Check a plan set and its chosen execution before data: manifest, plans (regenerated), prep
    acceptance, mirrors, panel, then each record against its plan."""
    set_dir = Path(set_dir)
    man = load_manifest(set_dir)
    if man["kind"] != "plans":
        raise SetError("not a plan set")
    if man["declaration_sha256"] != declaration_sha:
        raise SetError("the manifest's declaration_sha256 is not the declaration read")
    root = set_dir.parents[2]
    family = man["family"]
    if read_plans.FAMILIES[family]["layout"] in ("c", "d13") and man["namespace"] != read_plans.TEST:
        if card_index is None or cube_table is None:
            raise SetError(
                f"live common-opponent set {man['namespace']}/{man['run']}/{man['set']} requires "
                "pinned card_index and cube_table"
            )
    if man["namespace"] in read_plans.RESTART_NAMESPACES:
        verify_d8_v3_against_root(root, man, shakedown_manifest=shakedown_manifest)
    plans = load_entries(set_dir, man)
    # PR5 round 2 (finding 5): each plan's pilot and mark, from the admitted binding.
    if man["namespace"] in read_plans.M5_RESTART_NAMESPACES:
        check_m5_plan_identities(shakedown_manifest if isinstance(shakedown_manifest, M5ManifestSpec) else None,
                                 man, [plan for plan, _ in plans.values()])
    outputs: dict[str, tuple[dict[str, Any], str]] = {}
    requests_by_sha: dict[str, dict[str, Any]] = {}
    if read_plans.FAMILIES[family].get("prep"):
        if man["prep_set"] is None:
            raise SetError("a plan set with prep names its accepted prep execution")
        prep_path, _, exec_name = man["prep_set"].rpartition("/exec-")
        prep_dir = root / prep_path
        prep_man = load_manifest(prep_dir)
        if man["namespace"] in read_plans.RESTART_NAMESPACES:
            verify_d8_v3_against_root(root, prep_man, shakedown_manifest=shakedown_manifest)
            if prep_man["run"] != man["run"]:
                raise SetError(f"prep_set run {prep_man['run']!r} differs from plan set run {man['run']!r}")
        accepted = accept_prep_set(
            prep_dir, prep_man, expected_pins=expected_pins, expected_picker=expected_picker,
            expected_builders=expected_builders if family != "b" else None,
        )
        if str(accepted["execution"]) != exec_name:
            raise SetError(f"prep_set names exec-{exec_name}, the accepted execution is {accepted['execution']}")
        outputs = {sha: (doc, sha) for doc, sha in accepted["outputs"].values()}
        requests_by_sha = {sha: accepted["requests"][u][0] for u, (_, sha) in accepted["outputs"].items()}
    elif man["prep_set"] is not None:
        raise SetError("this family has no prep")
    panel = None
    if family in ("dose", "d13"):
        resolved_panel = resolve_pinned_panel(man, pinned_panel, shakedown_manifest)
        if man["panel_sha256"] is None or man["panel_sha256"] != resolved_panel:
            raise SetError("a dose or d13 set carries the pinned panel digest")
        panel = verify_panel(root, man["namespace"], resolved_panel, pool_doc=pool[0], constants_doc=constants[0],
                             pool_sha256=pool[1], constants_sha256=constants[1], set_name=man["set"],
                             run=man["run"], card_index=card_index, cube_table=cube_table,
                             shakedown_manifest=shakedown_manifest)
    elif man["panel_sha256"] is not None:
        raise SetError("only dose and d13 sets carry a panel digest")
    first, end = man["units"]
    checked: dict[int, dict[str, Any]] = {}
    for index, (plan, _) in plans.items():
        prep = outputs.get(plan.get("prep_sha256")) if isinstance(plan, dict) else None
        prep_req = requests_by_sha.get(plan.get("prep_sha256")) if isinstance(plan, dict) else None
        if read_plans.FAMILIES[family].get("prep") and prep is None:
            raise SetError(f"plan {index}'s prep_sha256 is not an output of the accepted prep execution")
        try:
            read_plans.check_plan(plan, prep, pool[0] if pool else None, constants[0] if constants else None,
                                  pool[1] if pool else None, constants[1] if constants else None,
                                  card_index=card_index, cube_table=cube_table, prep_request=prep_req,
                                  expected_pins=expected_pins, expected_pilot=expected_pilot,
                                  expected_picker=expected_picker, expected_builders=expected_builders)
        except (read_plans.PlanError, pod_record.RecordError) as exc:
            raise SetError(f"plan {index}: {exc}") from exc
        if (plan["family"] != family or plan["namespace"] != man["namespace"]
                or plan["run"] != man["run"] or plan["pod_index"] != index):
            raise SetError(f"plan {index} is not this set's family, namespace, run and pod index")
        if not first <= plan["unit"] < end:
            raise SetError(f"plan {index}'s unit lies outside the manifest's units")
        if panel is not None:
            read_plans.check_plan_against_panel(plan, panel)
        checked[index] = plan
    _set_bindings(checked)
    layout = read_plans.FAMILIES[family]["layout"]
    per_unit = {"a": 2, "one": 8}.get(layout, 1)
    if len(checked) != per_unit * (end - first):
        raise SetError(f"the set has {len(checked)} plans for {end - first} units")
    if layout == "a":
        for unit in range(first, end):
            read_plans.check_mirrors(checked[2 * unit], checked[2 * unit + 1])
    chosen = choose_plan_execution(set_dir, man)
    for index, record in chosen["records"].items():
        read_plans.check_record_against_plan(record, checked[index])
    if family == "aa" and chosen["void"] is None:
        for unit in range(first, end):
            a, b = chosen["records"].get(2 * unit), chosen["records"].get(2 * unit + 1)
            if a and b and (a["draft"]["pools"] != b["draft"]["pools"]
                            or [d["cards"] for d in a["decks"]] != [d["cards"] for d in b["decks"]]):
                raise SetError(f"A/A pair {unit}: mirrors differ in pools or decks (A6.12)")
    timing = (
        load_timing_side_files(set_dir, chosen["execution"], chosen["records"])
        if chosen["execution"] is not None else None
    )
    basic_ids = (
        sorted(deal.validate_pool(pool[0])["basic_id_by_color"].values())
        if pool is not None else None
    )
    return {"manifest": man, "plans": checked, "execution": chosen["execution"], "records": chosen["records"],
            "expired": chosen["expired"], "void": chosen["void"], "set_dir": set_dir,
            "timing": timing, "basic_ids": basic_ids,
            "checked_card_index": card_index is not None, "checked_cube_table": cube_table is not None,
            "_dealer": (pool, constants, card_index, cube_table)}
