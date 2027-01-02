"""Supervised CPU admission for native-expanded training and collection.

Qualification runs one complete initial update, or at most 20 evaluation games.
Production requires compatible measured serial/parallel receipts and the fastest
eligible allocation; for a study of several runs that may be a qualified pack of
side-by-side slots (native_expanded_pack_v1.py). The runtime binding is
independent of the launcher's commit.
Runs on the two Windows hosts, on an explicitly named owned Linux compute
host, or on a rented Linux pod with live lease-guard evidence
(docs/native_expanded_dispatch_v1.md).
"""
from __future__ import annotations

import argparse
import copy
from datetime import datetime, timezone
import hashlib
from collections import OrderedDict
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import threading
import time

from public_training_dispatch_v2 import checked, pin, read, write, DISK_RESERVE_BYTES

SCHEMA = "native-expanded-cpu-dispatch/v1"
CHOICE = "native-expanded-cpu-allocation/v1"
# Side-by-side runs (docs/native_expanded_dispatch_v1.md, "Packs"): a family's
# qualification payload alone on one slot of each kind, then on every slot at once.
PACK = "native-expanded-cpu-pack/v1"
SLOT_FIELDS = ("host", "cpu_affinity", "workers", "preparation_workers", "memory_bytes")
# The compute host's machine name is site configuration, not a public constant.
HOSTS = {"desktop": "DESKTOP-DJ1C40R", "computehost": os.environ.get("COMPUTE_HOST_NAME", "COMPUTEHOST").upper()}
PLACEMENTS = ("desktop", "computehost", "runpod")
OWNED_LINUX_COMPUTEHOST = "owned_linux_computehost"
CAP = 192 * 1024**3
WINDOWS = os.name == "nt"
# A Linux runtime also pins the system libraries its output bits depend on
# (f32::tanh goes through libm): phase1_cloud/runtime_observation.LIBRARIES.
PLATFORM = "linux-x86_64"
LIBRARIES = ("ld-linux-x86-64.so.2", "libc.so.6", "libm.so.6", "libgcc_s.so.1")
# runpod: the pod's resident guard state (phase1_cloud/lease_guard.py --state),
# holding its guard.json and a copy of its lease as lease.json.
LEASE_GUARD_ENV = "MTG_LEASE_GUARD_DIR"
PROC = Path("/proc")


_INFERENCE_SHAPES = OrderedDict()


def _inference_shape(checkpoint):
    return {key: checkpoint[key] for key in
            ("schema", "source_import", "feature_contract_digest", "feature_encoding_digest", "card_db_hash")} | {
                "parameters": [(row["name"], row["shape"], len(row["values"])) for row in checkpoint["parameters"]]}


def inference_shape(source):
    item = source["checkpoint"]
    payload = Path(item["path"]).read_bytes()
    require(hashlib.sha256(payload).hexdigest() == item["sha256"],
            "changed pinned input: " + item["path"])
    # Cache only a small derived shape, after checking the current exact bytes.
    # A matching path/size/mtime does not establish immutable contents.
    if item["sha256"] not in _INFERENCE_SHAPES:
        _INFERENCE_SHAPES[item["sha256"]] = _inference_shape(checkpoint_document(payload))
        if len(_INFERENCE_SHAPES) > 16:
            _INFERENCE_SHAPES.popitem(last=False)
    _INFERENCE_SHAPES.move_to_end(item["sha256"])
    return copy.deepcopy(_INFERENCE_SHAPES[item["sha256"]])


def fresh_import_shape(item):
    """A fresh-initialization ``play_import``'s lineage-independent shape: its schema, the initializer's
    identity, the model architecture and configuration, the parameter layout and payload size, and the
    target. Lineage id, seeds and parameter hashes are left out, so sibling fresh lineages of one recipe share
    it; every byte read is checked against its pin first."""
    def pinned(pin_):
        data = Path(pin_["path"]).read_bytes()
        require(hashlib.sha256(data).hexdigest() == pin_["sha256"], "changed pinned input: " + pin_["path"])
        return json.loads(data)
    descriptor = pinned(item)
    require(descriptor.get("schema") == "mtg-kernel-fresh-initialization-source/v1",
            "own-history blocks start from a fresh-initialization source")
    manifest = pinned(descriptor["initialization"])
    payload = manifest["payload"]
    return {"schema": descriptor["schema"], "manifest_schema": manifest["schema"],
            "initializer": {key: manifest["initializer"][key] for key in ("identity", "authority", "seed_derivation")},
            "model": manifest["model"], "target": manifest["target"],
            "payload": {key: payload[key] for key in ("bytes", "element_count", "encoding", "layout",
                                                       "parameter_layout_sha256", "tensor_count")},
            "parameters": [(row["name"], row["shape"]) for row in manifest["parameters"]]}


def runtime_identity(runtime):
    identity = {key: runtime[key] for key in ("engine_commit", "tracked_tree_sha256")} | {
        "binary_sha256": runtime["binary"]["sha256"]}
    if "platform" in runtime:  # Linux only, so never equal to a Windows identity
        identity |= {"platform": runtime["platform"],
                     "library_sha256": {name: item["sha256"] for name, item in runtime["libraries"].items()}}
    return identity


def artifact_reader(mappings):
    """Resolve verified recovery copies without rewriting captured native pins."""
    pairs = [(Path(m["source_root"]).resolve(), Path(m["local_root"]).resolve()) for m in mappings]
    require(len({p[0] for p in pairs}) == len(pairs), "duplicate recovery mapping")
    def target_path(item):
        source = Path(item["path"]).resolve()
        matches = [(a, b) for a, b in pairs if source.is_relative_to(a)]
        require(len(matches) <= 1, "ambiguous recovery mapping")
        target = matches[0][1] / source.relative_to(matches[0][0]) if matches else source
        return target
    def resolve(item):
        return checked({"path": str(target_path(item)), "sha256": item["sha256"]})
    resolve.target_path = target_path
    return resolve


def checkpoint_document(payload):
    """A checkpoint's v1 document from pinned bytes in either record format (v1 JSON or the checkpoint container,
    the default for ordinary fresh checkpoints). The container is decoded in Python without the Rust binary; the
    sibling module is imported only when a container appears, so the guard modules copied to a target need not
    carry it."""
    if payload.startswith(b"MTGCKPT"):
        import checkpoint_container_v1
        return checkpoint_container_v1.document_from_bytes(payload)
    return json.loads(payload)


def read_pinned_json(item, resolve=checked, validated_files=None, parse=json.loads):
    """Hash and parse the same bytes, without a separate full-file hash read.

    Recovery resolution remains path-only until these exact bytes are checked.
    Unknown custom resolvers retain their existing verification contract.
    No path/stat cache is used: each call detects same-path modifications.
    """
    path = (Path(item["path"]) if resolve is checked else
            resolve.target_path(item) if hasattr(resolve, "target_path") else resolve(item))
    payload = path.read_bytes()
    require(hashlib.sha256(payload).hexdigest() == item["sha256"],
            "changed pinned input: " + str(path))
    document = parse(payload)
    if validated_files is not None:
        validated_files[str(path.resolve())] = item["sha256"]
    return document


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":"),
                                     allow_nan=False).encode()).hexdigest()


def positive(value, name):
    require(type(value) in (int, float) and math.isfinite(value) and value > 0,
            "invalid " + name)
    return value


SCHEDULE_FAMILIES = (None, "permuted-units-v1", "permuted-units-own-history-v1")


def workload(config, kind, keep_seeds=False, family=None):
    """Bind complete scientific schedules while permitting paired seed replicas.

    IDs/seeds and output placement do not alter batch shape. Training keeps
    source bits and optimizer settings. Evaluation permits new admitted weights
    with the same import, feature contract and parameter layout, retaining the
    complete deck/opponent/seat schedule. Actual endpoint pins stay in each job.

    A training request may opt into ``family="permuted-units-v1"`` for chained
    blocks of one balanced schedule. Every block must then hold the identical
    multiset of scheduled episodes (decks, seats, starting player, opponent
    assignment, limits) and the same number of episodes in each update, in a
    block-specific order, and start from admitted weights with the same import,
    feature contract and parameter layout. Everything else stays bound.

    ``family="permuted-units-own-history-v1"`` (self-play lineages that play
    their own earlier checkpoints, collab LANES/g-references-20261028) binds the
    same, except: a block may start from its fresh initialization or from any
    checkpoint of that import; the import binds by its lineage-independent shape
    (``fresh_import_shape``), so sibling lineages of one recipe share a family;
    every named opponent must be a checkpoint of the block's own import and
    feature transfer, and every named assignment must name a listed opponent.
    A named assignment binds as ``history``, without its id, so the share of
    history episodes stays bound while the pool grows; a block whose pool is
    still empty (``initial`` in that slot) is a second family.
    """
    require(family in SCHEDULE_FAMILIES, "unknown schedule family")
    require(family is None or kind == "training", "schedule families apply to training only")
    value = copy.deepcopy(config)
    value.pop("output_directory")
    if kind == "training":
        value.pop("collection_workers", None)
        value.pop("preparation_workers", None)
        for key, default in {"update_backend": {"kind": "cpu"}, "update_backward_execution": "sequential",
                             "max_non_natural_episode_fraction": 0.0,
                             "max_prepared_tensor_mebibytes": 256}.items():
            value.setdefault(key, default)
        episodes = [item["episode"] for update in value["iterations"]
                    for item in update["episodes"]]
    else:
        value.pop("workers", None)
        value["mode"] = "collect"
        if not keep_seeds:
            value["source"]["checkpoint"] = inference_shape(value["source"])
        episodes = value["episodes"]
    if not keep_seeds:
        for episode in episodes:
            episode.pop("id")
            episode.pop("seed")
        # E case ids are replica identifiers like episode ids; the slot positions stay bound.
        for slots in value.get("e_supported", {}).get("slots", []):
            for slot in slots:
                slot.pop("case_id")
        if family == "permuted-units-own-history-v1":
            start = {key: value["initial_source"][key] for key in ("play_import", "feature_transfer")}
            opponents = value.get("opponents", [])
            require(all({key: item["source"].get(key) for key in start} == start and item["source"].get("checkpoint")
                        for item in opponents),
                    "own-history opponents must be checkpoints of the start's import and feature transfer")
            names = {item["id"] for item in opponents}
            require(len(names) == len(opponents), "duplicate own-history opponent ids")
            value["initial_source"] = {"play_import": fresh_import_shape(start["play_import"]),
                                       "feature_transfer": start["feature_transfer"]}
            value["opponents"] = "own-history"
            for update in value["iterations"]:
                for item in update["episodes"]:
                    if isinstance(item["opponent"], dict) and item["opponent"].get("kind") == "fixed":
                        require(item["opponent"].get("id") in names, "own-history assignment names no opponent")
                        item["opponent"] = {"kind": "history"}
        elif family == "permuted-units-v1":
            value["initial_source"]["checkpoint"] = inference_shape(value["initial_source"])
        if family is not None:
            shapes = sorted(json.dumps(item, sort_keys=True, separators=(",", ":"))
                            for update in value["iterations"] for item in update["episodes"])
            value["iterations"] = {"sizes": [len(update["episodes"]) for update in value["iterations"]],
                                   "episode_multiset_sha256": digest(shapes)}
    return digest(value)


def scratch_roots(storage):
    raw = [Path(path) for path in storage.get("scratch_roots", [])]
    require(all(path.is_absolute() for path in raw), "absolute scratch roots required")
    for path in raw:
        require(all(not item.is_symlink() and not item.is_junction() for item in (path, *path.parents)),
                "scratch root traverses a link")
    return [path.resolve() for path in raw]


def accounting_roots(storage):
    """The accounting roots, checked: absolute, link-free, disjoint, apart from any scratch root."""
    raw_roots = [Path(path) for path in storage["accounting_roots"]]
    require(all(path.is_absolute() for path in raw_roots), "absolute accounting roots required")
    for raw in raw_roots:
        require(all(not path.is_symlink() and not path.is_junction() for path in (raw, *raw.parents)),
                "accounting root traverses a link")
    roots = [path.resolve() for path in raw_roots]
    require(roots and len(set(roots)) == len(roots), "missing or duplicate accounting roots")
    require(all(not a.is_relative_to(b) for a in roots for b in roots if a != b),
            "overlapping accounting roots")
    # Opt-in block scratch (G(i) amendment 2): a native output tree there is pruned at its block's end, so it
    # is outside the artifact cap; the campaign driver admits each block against the scratch volume instead.
    scratch = scratch_roots(storage)
    require(all(not a.is_relative_to(b) and not b.is_relative_to(a) for a in scratch for b in roots),
            "scratch root overlaps an accounting root")
    return roots


def accounting_bytes(storage):
    """The checked accounting roots (accounting_roots) and the logical bytes of every file under them."""
    roots = accounting_roots(storage)
    logical = 0
    for root in roots:
        if root.exists():
            require(not root.is_symlink() and not root.is_junction(), "accounting root is a link")
            # One directory read per folder, the entry types from it, one lstat per file: on a network volume
            # each round trip counts (a path walk made three per entry).
            pending = [root]
            while pending:
                try:
                    with os.scandir(pending.pop()) as entries:
                        listed = list(entries)
                except FileNotFoundError:  # a folder removed mid-walk
                    continue
                for entry in listed:
                    require(not entry.is_symlink() and not entry.is_junction(), "accounting tree contains a link")
                    try:
                        if entry.is_dir(follow_symlinks=False):
                            pending.append(entry.path)
                        elif entry.is_file(follow_symlinks=False):
                            logical += entry.stat(follow_symlinks=False).st_size
                    except FileNotFoundError:
                        # Jobs sharing this root delete their own outputs; a file gone mid-walk is freed space.
                        pass
    return roots, logical


# A campaign driver that walked the accounting trees to admit a block passes that walk in the request
# ("admission"), so its dispatcher checks the same numbers without walking again (mtg-kernel#463: on a network
# volume each dispatcher's own walks took about 40 min, eight at once, before any native work). The driver admits
# on a walk for 600 s after it completed and the dispatch follows within seconds, so the dispatcher uses it while
# it completed at most ADMISSION_WALK_SECONDS ago. A stale shared admission uses a fresh published bound or refuses.
ADMISSION_SCHEMA = "native-expanded-storage-admission/v1"
ADMISSION_WALK_SECONDS = 900
CLOCK_SKEW_SECONDS = 60


def finite_time(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def admitted_bytes(admission, storage, now=None):
    """The retained-bytes bound from the driver's admission walk: its logical bytes plus, for each block finished
    since it, that block's projected retained bytes (the bound the driver admitted on). None without an
    admission or when the walk is too old (the caller then walks)."""
    if admission is None:
        return None
    require(isinstance(admission, dict) and admission.get("schema") == ADMISSION_SCHEMA,
            "unsupported storage admission")
    logical, finished = admission.get("logical_bytes"), admission.get("finished_since")
    walked, completed = admission.get("walked_unix"), admission.get("completed_unix")
    require(type(logical) is int and logical >= 0 and type(finished) is int and finished >= 0
            and finite_time(walked) and finite_time(completed) and walked <= completed,
            "invalid storage admission")
    shared = admission.get("shared_walk")
    require(shared is None or isinstance(shared, str) and Path(shared).is_absolute(), "invalid shared walk path")
    in_flight = admission.get("in_flight", 0)
    require(type(in_flight) is int and in_flight >= 0, "invalid storage admission")
    age = (time.time() if now is None else now) - completed
    if not -CLOCK_SKEW_SECONDS <= age <= ADMISSION_WALK_SECONDS:
        return None
    return logical + finished * storage["projected_additional_bytes"]


# This process's last storage validation: its logical bytes and the Unix time its data stands for (a walk's
# start). A dispatch seeds its emergency samples from it (seed_emergency).
LAST_STORAGE = {"logical": None, "unix": None}


def validate_storage(storage, extra=None, admission=None):
    cap = storage["max_logical_bytes"]
    require(type(cap) is int and 0 < cap <= CAP, "storage cap exceeds 192 GiB")
    require(storage["reserve_bytes"] >= DISK_RESERVE_BYTES, "reserve below 60 GiB")
    bound = admitted_bytes(admission, storage)
    source = "admission"
    siblings = 0
    if bound is None and admission is not None and admission.get("shared_walk"):
        found = shared_walk(admission["shared_walk"])
        require(found is not None and time.time() - found[2] <= ADMISSION_WALK_SECONDS,
                "storage admission walk is stale; no fresh shared walk")
        measured, walked, _, blocks = found
        roots = accounting_roots(storage)
        logical = measured + blocks * storage["projected_additional_bytes"]
        source = "shared-walk"
    elif bound is None:
        walked = time.time()
        roots, logical = accounting_bytes(storage)
        source = "walk"
    else:
        walked, roots, logical = admission["walked_unix"], accounting_roots(storage), bound
        siblings = admission.get("in_flight", 0) * storage["projected_additional_bytes"]
    for root in roots:
        anchor = root
        while not anchor.exists():
            anchor = anchor.parent
        volume = anchor.drive.upper()
        prospective = storage["projected_volume_bytes"].get(volume, 0) if extra is None else 0
        require(type(prospective) is int and prospective >= 0, "invalid per-volume projection")
        require(volume in storage["projected_volume_bytes"], "missing per-volume storage projection")
        require(shutil.disk_usage(anchor).free >= storage["reserve_bytes"] + prospective,
                "target-volume reserve unavailable")
    projected = storage["projected_additional_bytes"] if extra is None else extra
    require(type(projected) is int and projected >= 0, "invalid storage projection")
    if extra is None:
        require(sum(storage["projected_volume_bytes"].values()) >= projected,
                "volume projection omits planned writes")
    require(logical + projected <= cap, "retained plus projected storage exceeds allowance")
    # The emergency seed also counts the other blocks in flight at admission, each at its projected retained
    # bytes: their outputs may postdate the walk (the driver's own admission bound).
    LAST_STORAGE.update(logical=logical + siblings, unix=walked)
    return {"logical_bytes": logical, "cap_bytes": cap, "source": source}


EMERGENCY_WALK_SECONDS = 600
# The campaign driver's one background walker publishes each walk (shared_walk); the samples read the newest. It
# walks again EMERGENCY_WALK_SECONDS after a walk completes, and a walk of the network volume takes about 11 min
# alone (its heartbeat bound is 30 min), so a published walk completes at most about 40 min after the last. Only
# when no walk completed for EMERGENCY_FALLBACK_SECONDS (the walker stopped) does an attempt walk for itself.
EMERGENCY_FALLBACK_SECONDS = 3600
MONITOR_POLL_SECONDS = 30  # a running attempt's sample interval (telemetry, memory, storage)
SHARED_WALK_SCHEMA = "native-expanded-volume-walk/v1"
OWN_WALK_RECORD = "storage-walk.json"
ARCHIVE_PROGRESS_RECORD = "archive-progress.json"
EMERGENCY_LOCK = threading.Lock()


def _fresh_emergency():
    return {"at": 0.0, "logical": None, "unix": None, "thread": None, "error": None, "closed": False}


# This attempt's emergency sample: when it was last updated (monotonic), its bytes, the Unix time its data stands
# for (a walk's start), its own background walk in flight, that walk's error (raised at the next sample), and
# whether the attempt has left its native part.
EMERGENCY_WALK = _fresh_emergency()


def reset_emergency():
    """Forget this process's walks (tests; each dispatch is its own process)."""
    with EMERGENCY_LOCK:
        EMERGENCY_WALK.clear()
        EMERGENCY_WALK.update(_fresh_emergency())
        LAST_STORAGE.update(logical=None, unix=None)


def seed_emergency():
    """Start this attempt's emergency samples from its validation (a walk, or the driver's admission walk), aged
    by that data's time, so no sample walks in place."""
    with EMERGENCY_LOCK:
        if EMERGENCY_WALK["logical"] is None and LAST_STORAGE["logical"] is not None:
            age = max(0.0, time.time() - LAST_STORAGE["unix"])
            EMERGENCY_WALK.update(logical=LAST_STORAGE["logical"], unix=LAST_STORAGE["unix"],
                                  at=time.monotonic() - age)


def close_emergency():
    """The native part ended: this attempt starts no walk of its own (one in flight finishes). Its CPU after the
    native part is the lease's activity, so a walk must not stand in for a stalled finish."""
    with EMERGENCY_LOCK:
        EMERGENCY_WALK["closed"] = True


def publish_walk(path, logical, walked_unix, completed_unix, walker, in_flight=0):
    """Publish a walk atomically. ``in_flight`` includes blocks in flight at its start and later admissions;
    the retained outputs of either can postdate the measurement."""
    path = Path(path)
    temporary = path.with_name(f"{path.name}.{os.getpid()}.{threading.get_ident()}.tmp")
    temporary.write_text(json.dumps({"schema": SHARED_WALK_SCHEMA, "logical_bytes": logical,
                                     "walked_unix": walked_unix, "completed_unix": completed_unix,
                                     "seconds": round(completed_unix - walked_unix, 1), "walker": walker,
                                     "in_flight": in_flight}),
                         encoding="utf-8")
    os.replace(temporary, path)


def shared_walk(path):
    """(bytes, walk start, walk end, projected blocks) of a well-formed shared walk record, else None."""
    try:
        value = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    if not isinstance(value, dict) or value.get("schema") != SHARED_WALK_SCHEMA:
        return None
    logical, walked, completed = (value.get(key) for key in ("logical_bytes", "walked_unix", "completed_unix"))
    in_flight = value.get("in_flight", 0)
    if type(logical) is not int or logical < 0 or not finite_time(walked) or not finite_time(completed) \
            or walked > completed or completed - time.time() > CLOCK_SKEW_SECONDS \
            or type(in_flight) is not int or in_flight < 0:
        return None
    return logical, walked, completed, in_flight


def adopt_shared(shared, storage):
    """Take a newer published walk or raised projection on the current one, and report publisher freshness."""
    found = shared_walk(shared) if shared else None
    if found is None:
        return False
    logical, walked, completed, in_flight = found
    bound = logical + in_flight * storage["projected_additional_bytes"]
    with EMERGENCY_LOCK:
        if EMERGENCY_WALK["unix"] is None or walked > EMERGENCY_WALK["unix"]:
            EMERGENCY_WALK.update(logical=bound, unix=walked, at=time.monotonic())
        elif walked == EMERGENCY_WALK["unix"]:
            EMERGENCY_WALK["logical"] = max(EMERGENCY_WALK["logical"], bound)
    return time.time() - completed <= EMERGENCY_FALLBACK_SECONDS


def emergency_refresh(storage, marker=None):
    """One walk of the accounting trees for this attempt's sample. Errors are kept for the next sample."""
    try:
        if marker is not None:
            temporary = marker.with_suffix(".tmp")
            temporary.write_text(json.dumps({"completed_unix": None}), encoding="utf-8")
            os.replace(temporary, marker)
        started = time.time()
        logical = accounting_bytes(storage)[1]
        with EMERGENCY_LOCK:
            if EMERGENCY_WALK["unix"] is None or started > EMERGENCY_WALK["unix"]:
                EMERGENCY_WALK.update(logical=logical, unix=started)
            EMERGENCY_WALK["at"] = time.monotonic()
    except BaseException as error:
        with EMERGENCY_LOCK:
            EMERGENCY_WALK.update(error=error, at=time.monotonic())
    finally:
        if marker is not None:
            try:
                temporary = marker.with_suffix(".tmp")
                temporary.write_text(json.dumps({"completed_unix": time.time()}), encoding="utf-8")
                os.replace(temporary, marker)
            except OSError:
                pass  # the live marker continues to exclude this attempt's uncertain CPU


def running_storage(storage, shared=None, pending=(), *, root=None):
    """The storage check of a running attempt. With the opt-in ``storage.emergency`` (G(i) amendment 2) it ends
    the attempt only on a physical shortage: the accounting trees past the provisioned volume less its margin,
    or a scratch volume's free space below its margin. The cap and projections then gate new dispatches only.
    Without it, the cap check as before.

    A network volume's free space (df) says nothing of its provisioned size: its use is the logical bytes of a
    walk. A sample never waits for a walk (inside the monitor loop a walk of minutes hid a native child's end from
    the lease guard, mtg-kernel#463). With a ``shared`` record (the campaign driver's one background walker) the
    sample takes its newest walk, and the attempt walks only when no walk completed for EMERGENCY_FALLBACK_SECONDS
    and its own sample is that old; without one, it walks at most every EMERGENCY_WALK_SECONDS as before. Its own
    walks run in a background thread and start only in the native part; only a process with no sample yet walks
    in place. ``pending``: (bytes, Unix time they were all written by) of this attempt's own outputs, each added
    unless the sample's walk started after that time (a walk overlapping their writing may count some twice)."""
    spec = storage.get("emergency")
    if spec is None:
        return validate_storage(storage, 0)
    volume, margin = spec["volume_bytes"], spec["margin_fraction"]
    require(type(volume) is int and volume > 0 and isinstance(margin, (int, float)) and 0 <= margin < 1,
            "invalid storage emergency spec")
    live = adopt_shared(shared, storage)
    with EMERGENCY_LOCK:
        thread = EMERGENCY_WALK["thread"]
        busy = thread is not None and thread.is_alive()
        first = EMERGENCY_WALK["logical"] is None
        if first or EMERGENCY_WALK["closed"]:
            own = False
        elif shared:  # the driver's walker serves; walk only once it has stopped publishing
            own = not live and time.time() - EMERGENCY_WALK["unix"] > EMERGENCY_FALLBACK_SECONDS
        else:
            own = time.monotonic() - EMERGENCY_WALK["at"] > EMERGENCY_WALK_SECONDS
        start = own and not busy
        if start:
            marker = root / OWN_WALK_RECORD if root is not None else None
            thread = threading.Thread(target=emergency_refresh, args=(storage, marker), name="emergency-walk", daemon=True)
            EMERGENCY_WALK["thread"] = thread
    if first:
        emergency_refresh(storage)  # nothing to sample yet: walk in place
    elif start:
        thread.start()
    with EMERGENCY_LOCK:
        error, EMERGENCY_WALK["error"] = EMERGENCY_WALK["error"], None
        logical, walked = EMERGENCY_WALK["logical"], EMERGENCY_WALK["unix"]
    if error is not None:
        raise error
    logical += sum(size for size, written in pending if walked is None or walked < written)
    require(logical <= volume * (1 - margin), "storage emergency: the volume's use passed its provisioned size "
                                              "less the margin")
    for root in scratch_roots(storage):
        anchor = root
        while not anchor.exists():
            anchor = anchor.parent
        disk = shutil.disk_usage(anchor)
        require(disk.free >= margin * disk.total, "storage emergency: scratch volume free space below its margin")
    return {"logical_bytes": logical, "cap_bytes": storage["max_logical_bytes"]}


def own_output_bytes(storage, path):
    """The logical bytes of an attempt's own output tree when it lies under an accounting root (the emergency
    samples' walk may predate it), else 0 (block scratch: outside the cap)."""
    path = Path(path).resolve()
    if storage.get("emergency") is None or not path.exists() \
            or not any(path.is_relative_to(root) for root in accounting_roots(storage)):
        return 0
    return accounting_bytes({"accounting_roots": [str(path)]})[1]


def runtime_for(request, resolve=checked):
    runtime = read(resolve(request["runtime"]))
    require(len(runtime["engine_commit"]) == 40 and len(runtime["tracked_tree_sha256"]) == 64,
            "missing compiled runtime identity")
    require("platform" not in runtime or runtime["platform"] == PLATFORM
            and sorted(runtime["libraries"]) == sorted(LIBRARIES)
            and all(item["path"].startswith("/") and len(item["sha256"]) == 64
                    for item in runtime["libraries"].values()), "Linux runtime needs loader/libc/libm/libgcc_s pins")
    resolve(runtime["binary"])
    return runtime


def host_runtime(runtime):
    """A Linux runtime runs only on Linux with its pinned libraries; a Windows one only on Windows."""
    require(runtime.get("platform") == (None if WINDOWS else PLATFORM), "runtime platform differs from this host")
    if not WINDOWS:
        require(sys.platform.startswith("linux") and platform.machine() == "x86_64",
                "runtime platform differs from this host")
        for item in runtime["libraries"].values():
            checked(item)
        # An interposed or redirected library would change native output bits unseen.
        require(not any(value and (name.startswith("LD_") or name == "GLIBC_TUNABLES")
                        for name, value in os.environ.items()), "dynamic loader environment override")


def lease_guard():
    """phase1_cloud/lease_guard.py (its modules import their siblings by bare name)."""
    folder = str(Path(__file__).resolve().parent / "phase1_cloud")
    if folder not in sys.path:
        sys.path.append(folder)
    import lease_guard
    return lease_guard


def runpod_lease(work_seconds, now=None):
    """Lease evidence for a runpod placement: this Linux pod (RUNPOD_POD_ID), whose
    resident guard in $MTG_LEASE_GUARD_DIR is fresh, unlatched, provider- and
    funds-verified, has no stop request, and leaves work_seconds before the
    lease deadline less recovery_seconds (when the guard latches 'deadline')."""
    now = time.time() if now is None else now
    pod, folder = os.environ.get("RUNPOD_POD_ID"), os.environ.get(LEASE_GUARD_ENV)
    require(not WINDOWS and sys.platform.startswith("linux") and pod and folder,
            "runpod placement needs this pod's lease guard")
    folder = Path(folder)
    lease, guard = read(folder/"lease.json"), read(folder/"guard.json")
    lease_guard().validate(lease)
    require(guard["pod_id"] == pod and guard["name"] == lease["name"], "lease guard belongs to another pod")
    # The guard rewrites guard.json every poll, after up to two 15 s provider requests.
    require(-5 <= now - guard["epoch"] <= 3 * lease["poll_seconds"] + 30, "lease guard is stale")
    require(not guard["latched"] and guard["release_epoch"] is None and guard["provider_ok"] is True
            and guard["allow_new_dispatch"] is True and not (folder/"stop-request.json").exists(),
            "lease guard has stopped new work")
    available = lease["deadline_epoch"] - lease["recovery_seconds"] - now
    require(available >= positive(work_seconds, "lease work seconds"), "lease time exhausted")
    return {"pod_id": pod, "lease": lease["name"], "available_seconds": available}


def owned_linux_computehost(request):
    """The explicit, case-sensitive Linux hostname for the computehost placement."""
    if OWNED_LINUX_COMPUTEHOST not in request:
        return None
    name = request[OWNED_LINUX_COMPUTEHOST]
    require(request["placement"]["host"] == "computehost" and type(name) is str
            and bool(name) and name == name.strip(),
            "owned_linux_computehost requires an explicit hostname and computehost placement")
    return name


def require_host(request):
    """Bind the named Windows or owned Linux host, or the pod with its live lease."""
    host = request["placement"]["host"]
    require(host in PLACEMENTS, "no paid or unknown placement")
    owned_name = owned_linux_computehost(request)
    if owned_name is not None:
        require(not os.environ.get("RUNPOD_POD_ID") and not os.environ.get(LEASE_GUARD_ENV),
                "owned Linux computehost cannot run on RunPod")
        require(not WINDOWS and sys.platform.startswith("linux") and platform.machine() == "x86_64"
                and platform.node() == owned_name, "wrong owned Linux computehost")
    elif host == "runpod":
        wall = positive(request["wall_seconds"], "wall-time limit")
        runpod_lease(min(positive(request.get("lease_work_seconds", wall), "lease work seconds"), wall))
    else:
        require(WINDOWS and HOSTS[host] == platform.node().upper(), "wrong target host")


def profile_gae_requested(request):
    """Explicit request control survives environment-free WMI supervisors."""
    require("profile_gae" not in request or request["kind"] == "training",
            "GAE profiling applies to training requests only")
    value = request.get("profile_gae", False)
    require(type(value) is bool, "profile_gae must be Boolean")
    return value


def start_barrier(request, qualification):
    """A packed qualification trial's start barrier, or None. Its trial waits after
    its checks until the pack tool (`owner`, by pid and creation time) writes
    `release` ({"go": true} starts it, {"go": false} fails it); the wait is no
    part of the trial's seconds."""
    barrier = request.get("start_barrier")
    if barrier is None:
        return None
    owner = barrier.get("owner") if type(barrier) is dict else None
    require(qualification and request["kind"] == "training" and type(barrier) is dict
            and sorted(barrier) == ["owner", "ready", "release", "timeout_seconds"]
            and all(type(barrier[key]) is str and Path(barrier[key]).is_absolute() for key in ("ready", "release"))
            and type(owner) is dict and sorted(owner) == ["creation_time", "pid"]
            and all(type(owner[key]) is int and owner[key] > 0 for key in owner),
            "a start barrier belongs to a training qualification trial, with absolute paths and its owner")
    positive(barrier["timeout_seconds"], "start barrier timeout")
    return barrier


def await_release(barrier, request_path, poll=0.02, owner_poll=1.0, checkpoint=None):
    """Records that this trial waits at its start barrier, then waits for the
    release. The wait fails once the barrier's owner has ended without releasing
    it (looked at every `owner_poll` seconds), so a dead pack tool cannot hold the
    trial and its reservation; the timeout is only a backstop. ``checkpoint`` runs
    each poll (a latched stop ends the wait). Returns the seconds waited."""
    import host_reservation_v1 as reservations
    write(Path(barrier["ready"]), {"request": pin(request_path), "pid": os.getpid()})
    waited = looked = time.monotonic()
    release, owner = Path(barrier["release"]), barrier["owner"]
    while not release.exists():  # the pack tool renames a complete file into place
        if checkpoint is not None:
            checkpoint()
        require(time.monotonic() - waited <= barrier["timeout_seconds"], "start barrier timed out")
        if time.monotonic() - looked >= owner_poll:
            looked = time.monotonic()
            gone = reservations.process_state(owner["pid"], owner["creation_time"]) == "absent"
            # A release written just before its owner ended still counts.
            require(not gone or release.exists(), "the start barrier's pack tool ended without releasing it")
        time.sleep(poll)
    require(read(release) == {"go": True}, "start barrier released without go")
    return time.monotonic() - waited


def native_child_environment(request):
    environment = os.environ.copy()
    # A shell or supervisor's inherited diagnostic flag cannot silently profile
    # an unprofiled request or contaminate its allocation timing receipt.
    environment.pop("MTG_KERNEL_PROFILE_GAE_V1", None)
    if profile_gae_requested(request):
        environment["MTG_KERNEL_PROFILE_GAE_V1"] = "1"
    return environment


def validate_request(request, qualification):
    if "fixed_claim" in request:
        fixed_claim(request)
    require(request["schema"] == SCHEMA, "unsupported request")
    require(request["kind"] in ("training", "evaluation"), "unsupported native workload")
    profile_gae_requested(request)
    start_barrier(request, qualification)
    runtime = runtime_for(request)
    host_runtime(runtime)
    config = read(checked(request["config"]))
    placement = request["placement"]
    require_host(request)
    workers = placement["workers"]
    require(type(workers) is int and 1 <= workers <= 64, "invalid worker count")
    cpus = placement["cpu_affinity"]
    require(cpus and len(set(cpus)) == len(cpus)
            and all(type(c) is int and 0 <= c < (os.cpu_count() or 1) for c in cpus),
            "invalid eligible CPU set")
    require(workers <= len(cpus), "workers exceed eligible CPUs")
    positive(placement["memory_bytes"], "memory limit")
    positive(request["wall_seconds"], "wall-time limit")
    root, cold = Path(request["root"]), Path(request["cold_root"])
    require(root.is_absolute() and cold.is_absolute() and root.resolve() != cold.resolve(),
            "distinct absolute hot/recovery roots required")
    accounting = [Path(p).resolve() for p in request["storage"]["accounting_roots"]]
    for path in (root, cold):
        require(any(path.resolve().is_relative_to(p) for p in accounting),
                "output is outside storage accounting")
    if not qualification:  # the native tree: counted, or block scratch
        native = Path(config["output_directory"]).resolve()
        require(any(native.is_relative_to(p) for p in accounting + scratch_roots(request["storage"])),
                "output is outside storage accounting")
    family = request.get("schedule_family")
    require(family in SCHEDULE_FAMILIES and (family is None or request["kind"] == "training"),
            "unknown or non-training schedule family")
    # Tolerance is opt-in: the request must restate the config's fraction, so
    # an old request can never admit a tolerant config by accident.
    fraction = config.get("max_non_natural_episode_fraction", 0)
    tolerance = request.get("non_natural_tolerance")
    require(fraction == 0 and tolerance is None
            or request["kind"] == "training" and type(fraction) in (int, float) and 0 < fraction < 1
            and tolerance == fraction, "non-natural game tolerance must be declared by a training request")
    if request["kind"] == "training":
        require(config.get("update_backend", {"kind": "cpu"}) == {"kind": "cpu"}, "CPU runtime required")
        prep = placement["preparation_workers"]
        require(type(prep) is int and 1 <= prep <= len(cpus), "invalid preparation workers")
        require("e_supported" not in config or prep == 1,
                "E supported-choice updates use serial preparation")
        require(config["iterations"] and all(i["episodes"] for i in config["iterations"]),
                "empty training schedule")
        if qualification:
            require(len(config["iterations"][0]["episodes"]) <= 32,
                    "qualification exceeds one bounded complete batch")
    else:
        require(config["mode"] in ("collect", "collect_parallel"), "collection only")
        require(config["episodes"], "empty evaluation schedule")
        if qualification:
            indices = request["episode_indices"]
            require(2 <= len(indices) <= 20 and len(set(indices)) == len(indices)
                    and indices == sorted(indices)
                    and all(type(i) is int and 0 <= i < len(config["episodes"]) for i in indices),
                    "invalid bounded evaluation sample")
    validate_storage(request["storage"], admission=request.get("admission"))
    return config, runtime


def placed_config(request, config, qualification):
    result = copy.deepcopy(config)
    p = request["placement"]
    if qualification:
        result["output_directory"] = str(Path(request["root"])/"native")
    if request["kind"] == "training":
        for field, count in (("collection_workers", p["workers"]),
                             ("preparation_workers", p["preparation_workers"])):
            # Native serde omits serial defaults in run.json, but the input
            # parser permits explicit defaults. Preserve the input spelling.
            if count == 1 and field not in result:
                continue
            result[field] = count
    else:
        result["mode"] = "collect" if p["workers"] == 1 else "collect_parallel"
        result.pop("workers", None)
        if p["workers"] > 1:
            result["workers"] = p["workers"]
        if qualification:
            result["episodes"] = [result["episodes"][i] for i in request["episode_indices"]]
    if not qualification:
        require(result == config, "formal configuration does not implement qualified placement")
    return result


def collection_fingerprint(path, expected, resolve=checked, ledgers=None, validated_files=None,
                           exposure_inputs=None):
    """Ordered trajectory hashes of a complete, all-natural collection.

    A tolerant training collection may also pin a non-natural ledger of
    discarded attempts (the kept retries are still natural trajectories).
    Its SHA256 is appended to ``ledgers`` so serial/parallel parity covers the
    discarded attempts too; without ``ledgers`` any ledger is refused.
    """
    collection = read_pinned_json(path, resolve, validated_files)
    require(collection["complete"] and len(collection["trajectories"]) == expected,
            "incomplete ordered collection")
    if "non_natural_ledger" in collection:
        require(ledgers is not None, "non-natural collection attempt")
        ledger = read_pinned_json(collection["non_natural_ledger"], resolve, validated_files)
        require(ledger["schema"] == "mtg-kernel-non-natural-collection-ledger/v1"
                and all(0 <= entry["slot"] < expected for entry in ledger["entries"]),
                "invalid non-natural ledger")
        ledgers.append(collection["non_natural_ledger"]["sha256"])
    elif ledgers is not None:
        ledgers.append(None)
    hashes = []
    for item in collection["trajectories"]:
        trajectory = read_pinned_json(item, resolve, validated_files)
        require(trajectory["terminal"]["terminal_classification"] == "natural",
                "non-natural terminal")
        hashes.append(item["sha256"])
        if exposure_inputs is not None:
            from nine_deck_exposure_collector_v1 import exposure_projection
            exposure_inputs.append({"source": dict(item), "trajectory": exposure_projection(trajectory)})
    return hashes


FINGERPRINT_TIMING = ("collection_seconds", "checkpoint_read_hash_parse_seconds",
                      "checkpoint_encode_hash_seconds", "receipt_read_hash_parse_seconds")
# Memory allowed per fingerprint worker process, out of the placement's limit
# (one nine-deck checkpoint peaks near 150 MB in a worker).
FINGERPRINT_WORKER_BYTES = 1024**3


def iteration_fingerprint(index, item, expected, tolerant, project, resolve=checked):
    """One update's fingerprint entry, with the files it validated, its exposure
    projections (when ``project``) and its phase timings."""
    validated_files, timing = {}, dict.fromkeys(FINGERPRINT_TIMING, 0.0)
    phase_started = time.monotonic()
    receipt = read_pinned_json(item, resolve, validated_files)
    timing["receipt_read_hash_parse_seconds"] += time.monotonic() - phase_started
    require(receipt["iteration"] == index, "unordered update receipts")
    ledgers = [] if tolerant else None
    projected = [] if project else None
    phase_started = time.monotonic()
    trajectories = collection_fingerprint(receipt["collection"], expected, resolve, ledgers, validated_files,
                                          projected)
    timing["collection_seconds"] += time.monotonic() - phase_started
    phase_started = time.monotonic()
    update = read_pinned_json(receipt["update"], resolve, validated_files)
    timing["receipt_read_hash_parse_seconds"] += time.monotonic() - phase_started
    require(update["complete"], "incomplete optimizer update")
    phase_started = time.monotonic()
    checkpoint = read_pinned_json(update["checkpoint"], resolve, validated_files, checkpoint_document)
    timing["checkpoint_read_hash_parse_seconds"] += time.monotonic() - phase_started
    require([t["sha256"] for t in checkpoint["trajectories"]] == trajectories,
            "optimizer used different ordered trajectories")
    if checkpoint.get("schema") == "w5-s-learner-checkpoint/v1":
        # S publishes parameters and both Adam moments in a separate container.
        # Bind its bytes, then remove the trial-specific path from the fingerprint.
        phase_started = time.monotonic()
        state = checkpoint["state"]
        require(Path(state["path"]) == Path(update["checkpoint"]["path"]).with_name("s-train-state.bin")
                and update["s_learner"]["state"] == state
                and update["after_state_sha256"] == checkpoint["state_sha256"]
                and update["adam_step"] == checkpoint["adam_step"],
                "S checkpoint state does not bind this update")
        state_path = resolve(state)
        validated_files[str(state_path.resolve())] = state["sha256"]
        checkpoint["state"] = state["sha256"]
        timing["checkpoint_read_hash_parse_seconds"] += time.monotonic() - phase_started
    # Read the complete parameter and Adam tensors. Only the output-root
    # metadata in trajectory pins differs between serial/parallel trials.
    checkpoint["trajectories"] = trajectories
    e_packet = None
    if "e_supported" in update:
        # The E packet is bound by content; its pin path names the output root.
        e_packet = read_pinned_json(update["e_supported"]["packet"], resolve, validated_files)
        packet_pin = checkpoint["e_supported"]["packet"]
        require(packet_pin["sha256"] == update["e_supported"]["packet"]["sha256"]
                and e_packet["scheduled"] == update["e_supported"]["scheduled"],
                "E checkpoint does not bind its update's teacher packet")
        checkpoint["e_supported"]["packet"] = packet_pin["sha256"]
    phase_started = time.monotonic()
    entry = {"trajectories": trajectories, "checkpoint_bits": digest(checkpoint)}
    if e_packet is not None:
        entry["e_packet_sha256"] = update["e_supported"]["packet"]["sha256"]
    timing["checkpoint_encode_hash_seconds"] += time.monotonic() - phase_started
    if tolerant:
        entry["non_natural_ledger"] = ledgers[0]
    return entry, validated_files, projected, timing


def _iteration_fingerprint_task(task):
    return iteration_fingerprint(*task)


def output_fingerprint(config, kind, result, runtime, qualification, resolve=checked, collection_ref=None, run_ref=None, validated_files=None, timing=None, exposure_inputs=None, workers=1):
    """``workers`` > 1 reads, hashes and parses the updates in that many worker
    processes (pinned files only, read through ``checked``). Each update's work is
    unchanged and the entries, validated files and projections are merged in
    update order, so the result is identical and the first failing update in
    order raises its own error; phase timings then sum the workers' time."""
    if kind == "evaluation":
        return {"trajectories": collection_fingerprint(
            collection_ref or pin(Path(config["output_directory"])/"collection.json"), len(config["episodes"]), resolve,
            validated_files=validated_files)}
    root = Path(config["output_directory"])
    run = read_pinned_json(run_ref, resolve) if run_ref else read(root/"run.json")
    require(run["git_commit"] == runtime["engine_commit"]
            and run["tracked_tree_sha256"] == runtime["tracked_tree_sha256"],
            "compiled native runtime differs from binding")
    count = 1 if qualification else len(config["iterations"])
    require(result["completed_iterations"] == count
            and result["planned_iterations"] == len(config["iterations"])
            and len(result["iterations"]) == count
            and result["complete"] == (count == len(config["iterations"])),
            "incomplete native update coverage")
    tolerant = config.get("max_non_natural_episode_fraction", 0) > 0
    tasks = [(index, item, len(config["iterations"][index]["episodes"]), tolerant, exposure_inputs is not None)
             for index, item in enumerate(result["iterations"])]
    if timing is not None:
        timing.update(dict.fromkeys(FINGERPRINT_TIMING, 0.0))
    workers = min(workers, len(tasks))
    if workers > 1 and resolve is checked:
        from concurrent.futures import ProcessPoolExecutor
        with ProcessPoolExecutor(max_workers=workers) as pool:
            parts = pool.map(_iteration_fingerprint_task, tasks)
            fingerprints = [_merge_iteration(part, validated_files, timing, exposure_inputs) for part in parts]
    else:
        fingerprints = [_merge_iteration(iteration_fingerprint(*task, resolve), validated_files, timing,
                                         exposure_inputs) for task in tasks]
    return {"iterations": fingerprints}


def fingerprint_workers(placement):
    """One fingerprint process per placed CPU (the native child has exited and the
    processes inherit its affinity), within the placement's memory limit."""
    return max(1, min(len(placement["cpu_affinity"]),
                      int(placement["memory_bytes"] // FINGERPRINT_WORKER_BYTES)))


def _merge_iteration(part, validated_files, timing, exposure_inputs):
    entry, validated, projected, phases = part
    if validated_files is not None:
        validated_files.update(validated)
    if timing is not None:
        for name, seconds in phases.items():
            timing[name] += seconds
    if exposure_inputs is not None:
        exposure_inputs.append(projected)
    return entry


def native_update_seconds(report, resolve=checked):
    """A training qualification's one update, as its native child timed it
    (`scheduler_timing.iteration_wall_seconds` in its pinned stdout, which
    excludes the child's initialization), or None for a report that predates
    the pinned stdout."""
    if "native_stdout" not in report:
        return None
    lines = [json.loads(line) for line in
             resolve(report["native_stdout"]).read_text(encoding="utf-8").splitlines() if line.strip()]
    timings = [line.get("scheduler_timing") for line in lines if "completed_iteration" in line]
    require(len(timings) == 1 and type(timings[0]) is dict
            and timings[0].get("schema") == "phase1-scheduler-wall/v1",
            "qualification stdout must time exactly one update")
    return positive(timings[0]["iteration_wall_seconds"], "native update seconds")


def projection_basis(report, kind):
    """How a qualification projects: an evaluation scales its games to the
    whole sample; a training trial runs one update, projected per update when
    its stdout is pinned and, in reports from before that, as the whole trial
    per update."""
    if kind != "training":
        return "evaluation"
    return "per-update" if "native_stdout" in report else "whole-trial"


def projected_seconds(report, config, kind, resolve=checked):
    """The whole workload's seconds from one qualification. A training trial
    pays once what a run pays once (the launcher's setup, the native child's
    initialization and exit, the storage checks and the report). Each update
    repeats the native update and its archive. The trial fingerprinted its one
    update in one process; a run fingerprints every update over the
    fingerprint_workers of its placement."""
    seconds = positive(report["seconds"], "completed-work seconds")
    if kind != "training":
        return seconds * len(config["episodes"]) / report["completed_games"]
    updates = len(config["iterations"])
    require(report["completed_updates"] == 1, "a training qualification runs one update")
    update = native_update_seconds(report, resolve)
    if update is None:
        return seconds * updates
    execution = read(resolve(report["execution"]))
    require(update < positive(execution["seconds"], "native wall seconds"),
            "qualification update outlasts its native execution")
    timing = report.get("artifact_timing")
    require(type(timing) is dict, "qualification lacks its artifact timing")
    fingerprint = positive(timing.get("fingerprint_seconds"), "fingerprint seconds")
    archive = positive(timing.get("archive_seconds"), "archive seconds")
    once = seconds - update - fingerprint - archive
    require(once >= 0, "qualification update, fingerprint and archive outlast its trial")
    return once + updates * (update + archive + fingerprint / fingerprint_workers(report["placement"]))


def qualification_evidence(report, request, config, runtime, family, resolve, verify_outputs):
    """The identity checks of one qualification report, before its outputs are
    compared with other trials: returns its request, that request's config, the
    executed config and the output fingerprint (recomputed when verifying)."""
    require(report["schema"] == SCHEMA and report["qualification"] and report["complete"],
            "not completed qualification")
    original = read(resolve(report["request"]))
    if any("fixed_claim" in item for item in (request, original, report)):
        require(all("fixed_claim" in item for item in (request, original, report))
                and fixed_claim(original) == fixed_claim(request) == report["fixed_claim"]
                and original["lane"] == request["lane"] and original["stop_files"] == request["stop_files"]
                and original["placement"]["cpu_affinity"] == request["placement"]["cpu_affinity"]
                and report["launcher_sha256"] == pin(__file__)["sha256"],
                "qualification differs from the fixed claim or launcher")
    require(not profile_gae_requested(original),
            "profiled qualification cannot select production allocation")
    expected_host = (owned_linux_computehost(request)
                     if original["placement"]["host"] == "computehost" else None)
    require(owned_linux_computehost(original) == expected_host,
            "qualification owned Linux computehost differs")
    actual_config = read(resolve(report["executed_config"]))
    original_config = read(resolve(original["config"]))
    other_runtime = runtime_for(original, resolve)
    require(runtime_identity(other_runtime) == runtime_identity(runtime)
            and runtime_identity(report["runtime"]) == runtime_identity(runtime), "qualification runtime differs")
    require(original.get("schedule_family") == request.get("schedule_family")
            and workload(original_config, request["kind"], family=original.get("schedule_family")) == family
            and actual_config == placed_config(original, original_config, True),
            "qualification workload or placement differs")
    actual = report["fingerprint"]
    if verify_outputs:
        result = read(resolve(report["native_result"]))
        actual = output_fingerprint(actual_config, request["kind"], result, runtime, True, resolve,
                                    report.get("collection"), report.get("run"))
        require(actual == report["fingerprint"], "qualification outputs changed")
    return original, original_config, actual_config, actual


def qualification_sample(original, original_config, kind):
    """The exact trial: the configuration with its seeds, and any evaluation sample."""
    return digest({"configuration": workload(original_config, kind, keep_seeds=True),
                   "indices": original.get("episode_indices")})


def qualification_work(report, request, actual_config, resolve, verify_outputs):
    """The execution, completed-work and recovery checks of one qualification
    report; returns its execution record."""
    execution = read(resolve(report["execution"]))
    require(execution["exit_code"] == 0 and execution["error"] is None,
            "qualification native execution failed")
    require(report["seconds"] >= positive(execution["seconds"], "native wall seconds"),
            "qualification omits native wall time")
    expected_games = len(actual_config["iterations"][0]["episodes"]) if request["kind"] == "training" else len(actual_config["episodes"])
    require(report["completed_games"] == expected_games and report["completed_updates"] ==
            (1 if request["kind"] == "training" else 0), "qualification completed-work count differs")
    archive = read(resolve(report["archive"]))
    require(archive["mismatches"] == 0 and len(archive["shards"]) == 2
            and archive["scheme"] == "two-deflate1-shards-full-readback/v1"
            and archive["native_root"] == actual_config["output_directory"],
            "qualification recovery does not match native output")
    if verify_outputs:
        for shard in archive["shards"]:
            resolve(shard["archive"])
    return execution


def placement_overheads(choice, host):
    """Measured transport and remaining queue seconds of an inventory host."""
    status = choice["inventory"][host]
    # External transport must be measured and retained, never assumed free.
    transport = status["transport_seconds"]
    require(type(transport) in (int, float) and math.isfinite(transport) and transport >= 0,
            "invalid measured transport overhead")
    queue = status.get("queue_seconds", 0)
    require(type(queue) in (int, float) and math.isfinite(queue) and queue >= 0,
            "invalid measured remaining queue time")
    if queue:
        checked(status["queue_evidence"])
    return transport, queue


def host_topology():
    """This host's physical cores (host_slots_v1.topology), read at each admission."""
    import host_slots_v1
    return host_slots_v1.topology()


def slot_kinds(slots, topology):
    """Each slot's kind: its workers and the core type of its CPUs (one efficiency
    class, the physical cores and logical CPUs it spans). Equal kinds are
    equivalent slots."""
    import host_slots_v1
    owner = {}
    for row in topology:
        for cpu in host_slots_v1.parse_cores(row["cpus"]):
            owner[cpu] = (row["cpus"], row["efficiency_class"])
    kinds = []
    for slot in slots:
        cpus = slot["cpu_affinity"]
        require(all(cpu in owner for cpu in cpus), "slot CPU outside this host's topology")
        classes = {owner[cpu][1] for cpu in cpus}
        require(len(classes) == 1, "slot spans core types")
        kinds.append(f"class{classes.pop()}-cores{len({owner[cpu][0] for cpu in cpus})}-cpus{len(cpus)}"
                     f"-w{slot['workers']}-p{slot['preparation_workers']}")
    return kinds


def layout(slots):
    """A layout's identity: each slot's host, CPUs and worker counts, in any order
    (memory limits aside)."""
    return sorted([slot["host"], sorted(slot["cpu_affinity"]), slot["workers"], slot["preparation_workers"]]
                  for slot in slots)


def pack_load(pack, cpus):
    """The load a pack recorded before its solo trials, at its packed trials' release
    and after them: at each point one live timed declaration of the qualifying
    reservation, holding every slot CPU and its SMT siblings, and no other claim
    running on the declared cores. Returns how many claims ran elsewhere on the
    host (background load)."""
    import host_slots_v1
    core_of = {}
    for row in pack["topology"]:
        core = set(host_slots_v1.parse_cores(row["cpus"]))
        for cpu in core:
            core_of[cpu] = core
    covered = set().union(*(core_of[cpu] for cpu in cpus))
    load = pack.get("load")
    require(type(load) is dict and sorted(load) == ["end", "packed", "start"], "a pack must record its host load")
    points = [load[point] for point in ("start", "packed", "end")]
    token = points[0]["token_sha256"]
    require(token and all(point["token_sha256"] == token and point["cores"] is not None
                          and covered <= set(point["cores"]) for point in points),
            "a pack must qualify under one declaration of its slots and their SMT siblings")
    background = set()
    for point in points:
        for claim in point["claims"]:
            if claim["state"] != "suspended":
                require(not set(claim["cores"]) & set(point["cores"]), "another claim ran on the pack's declared cores")
                background.add(claim["id"])
    return len(background)


def pack_candidate(entry, request, config, runtime, family, choice, eligible, verify_outputs, reference):
    """A pack qualification of this family, or None for another family's.

    Its trials are the family's qualification payload, with one exact
    configuration and seeds: alone on one slot of each kind, one after another,
    then on every slot at once. It is refused unless every trial passes the
    qualification checks, each trial's placement is its slot, every trial's
    sample and outputs equal `reference` (the family's serial/parallel
    qualifications'), the packed trials started together (within a tenth of the
    shortest one's native seconds) and each solo trial overlapped no other, by
    the start times the trials' receipts bind. Its slots share one worker
    count, and it qualified under a declaration of
    its slots (pack_load). Kinds come from the host topology recorded at
    qualification, which must still be this host's when the pack is on this
    host. Returns the slowest packed slot's projected seconds, the host's
    overheads, the pin, the slots, each slot's packed projected seconds, the
    slowdown of each kind (mean packed over solo projected seconds), the
    number of background claims it recorded and its trials' projection bases."""
    ref = entry.get("report", entry)
    resolve = artifact_reader(entry.get("path_mappings", []))
    pack = read(checked(ref))
    require(pack["schema"] == PACK, "unsupported pack qualification")
    if pack["workload"] != family:
        return None
    require(request["kind"] == "training", "packs apply to training only")
    slots = pack["slots"]
    require(slots and all(sorted(slot) == sorted(SLOT_FIELDS) for slot in slots), "invalid pack slots")
    host = slots[0]["host"]
    require(all(slot["host"] == host for slot in slots) and host in eligible,
            "pack placement no longer eligible")
    cpus = [cpu for slot in slots for cpu in slot["cpu_affinity"]]
    require(len(cpus) == len(set(cpus)), "pack slots overlap")
    # A member's configuration implements its slot's worker counts, so in a pack of
    # mixed counts fewer members than slots could run at once.
    require(len({(slot["workers"], slot["preparation_workers"]) for slot in slots}) == 1,
            "a pack's slots must share one worker count")
    require(set(cpus) <= set(choice["inventory"][host]["cpu_affinity"]), "pack exceeds eligible CPU set")
    if host == request["placement"]["host"]:
        require(pack["topology"] == host_topology(), "host topology changed since the pack qualified")
    kinds = slot_kinds(slots, pack["topology"])
    background = pack_load(pack, cpus)
    solo, packed = pack["solo"], pack["packed"]
    require([member["slot"] for member in packed] == list(range(len(slots))),
            "a pack needs one packed trial per slot, in slot order")
    require(all(type(member["slot"]) is int and 0 <= member["slot"] < len(slots) for member in solo)
            and sorted(kinds[member["slot"]] for member in solo) == sorted(set(kinds)),
            "a pack needs one solo trial per slot kind")
    intervals, seconds, bases = [], [], set()
    for member in solo + packed:
        report = read(resolve(member["report"]))
        require(report["workload"] == family, "pack trial workload differs")
        original, original_config, actual_config, actual = qualification_evidence(
            report, request, config, runtime, family, resolve, verify_outputs)
        require(report["placement"] == original["placement"] == slots[member["slot"]],
                "pack trial placement differs from its slot")
        require((qualification_sample(original, original_config, request["kind"]), actual) == reference,
                "packed trials changed the sample or the saved learning outputs")
        execution = qualification_work(report, request, actual_config, resolve, verify_outputs)
        started = read(resolve(member["started"]))
        require(started["request"] == report["request"], "pack trial start record belongs to another request")
        start = started["started_unix"]
        require(execution.get("started_unix") == start, "pack trial start time differs from its receipt")
        intervals.append((start, start + positive(execution["child_seconds"], "native child seconds")))
        seconds.append(projected_seconds(report, config, request["kind"], resolve))
        bases.add(projection_basis(report, request["kind"]))
    alone, together = intervals[:len(solo)], intervals[len(solo):]
    starts = [start for start, _ in together]
    require(max(starts) - min(starts) <= 0.1 * min(end - start for start, end in together),
            "packed trials did not start together")
    for index, (start, end) in enumerate(alone):
        require(all(end <= other_start or other_end <= start
                    for other, (other_start, other_end) in enumerate(intervals) if other != index),
                "a solo trial overlapped another trial")
    baseline = {kinds[member["slot"]]: value for member, value in zip(solo, seconds)}
    packed_seconds = seconds[len(solo):]
    slowdown = {kind: sum(value for value, other in zip(packed_seconds, kinds) if other == kind)
                / kinds.count(kind) / baseline[kind] for kind in sorted(set(kinds))}
    transport, queue = placement_overheads(choice, host)
    return max(packed_seconds), transport, queue, ref, slots, packed_seconds, slowdown, background, bases


def selected_slots(ref):
    """The slots of a choice's selected allocation: a pack's, or a qualification's one placement."""
    allocation = read(checked(ref))
    return allocation["slots"] if allocation.get("schema") == PACK else [allocation["placement"]]


def require_choice(path, request, verify_outputs=False, validated=None):
    """The selected allocation of a throughput choice. ``validated``: the (config, runtime) its caller already
    validated from this request (its storage check walks the accounting trees, so it runs once)."""
    choice = read(checked(path))
    require(choice["schema"] == CHOICE, "unsupported throughput choice")
    require("fixed_claim" not in request or "packs" not in choice, "fixed claims cannot use packs")
    config, runtime = validate_request(request, False) if validated is None else validated
    owned_name = owned_linux_computehost(request)
    require((OWNED_LINUX_COMPUTEHOST in choice) == (owned_name is not None)
            and choice.get(OWNED_LINUX_COMPUTEHOST) == owned_name, "choice owned Linux computehost differs")
    family = workload(config, request["kind"], family=request.get("schedule_family"))
    require(set(choice["inventory"]) == {"desktop", "computehost", "runpod"},
            "inspect all three placement options")
    eligible = set()
    for host, status in choice["inventory"].items():
        checked(status["evidence"])
        age = (datetime.now(timezone.utc) - datetime.fromisoformat(status["checked_at"])).total_seconds()
        require(0 <= age <= 86400 and type(status["eligible"]) is bool and status["reason"],
                "stale or incomplete placement inventory")
        if status["eligible"]:
            require(host in PLACEMENTS and status["cpu_affinity"], "paid/unknown or empty eligible placement")
            eligible.add(host)
    candidates, worker_counts, fingerprints, bases = [], {}, {}, set()
    for entry in choice["qualifications"]:
        ref = entry.get("report", entry)
        resolve = artifact_reader(entry.get("path_mappings", []))
        report = read(checked(ref))
        if report["workload"] != family:
            continue
        original, original_config, actual_config, actual = qualification_evidence(
            report, request, config, runtime, family, resolve, verify_outputs)
        if "fixed_claim" in request:
            # A rejected final checkpoint may leave an otherwise valid
            # report.pending. Only the published receipt can price a run.
            published = Path(original["root"]) / "report.json"
            require(Path(ref["path"]) == published and published.resolve() == published,
                    "fixed qualification requires the published report.json")
        require("start_barrier" not in original, "a packed trial cannot price a solo allocation")
        placement = report["placement"]
        require(placement == original["placement"] and placement["host"] in eligible,
                "qualification placement no longer eligible")
        status = choice["inventory"][placement["host"]]
        require(set(placement["cpu_affinity"]) <= set(status["cpu_affinity"]),
                "qualification exceeds eligible CPU set")
        # Same exact sample for each family on every candidate host. Replication
        # seeds may differ in production but cannot be changed between trials.
        sample = qualification_sample(original, original_config, request["kind"])
        if fingerprints:
            require((sample, actual) == next(iter(fingerprints.values())),
                    "serial/parallel qualification changed sample or saved learning outputs")
        fingerprints[ref["sha256"]] = (sample, actual)
        worker_counts.setdefault(placement["host"], []).append(placement["workers"])
        qualification_work(report, request, actual_config, resolve, verify_outputs)
        seconds = projected_seconds(report, config, request["kind"], resolve)
        bases.add(projection_basis(report, request["kind"]))
        transport, queue = placement_overheads(choice, placement["host"])
        candidates.append((seconds, transport, queue, ref, placement))
    require(set(worker_counts) == eligible, "eligible host lacks measured allocation")
    require(all(counts[0] == 1 and counts == sorted(set(counts)) and any(w > 1 for w in counts)
                for counts in worker_counts.values()), "each host needs serial then increasing workers")
    require(candidates, "missing compatible completed-work throughput evidence")
    # Projections compare only on one basis (projection_basis).
    if "packs" not in choice:
        require(len(bases) == 1, "a choice's qualifications must share one projection basis")
        best = min(((seconds + transport + queue, ref, placement)
                    for seconds, transport, queue, ref, placement in candidates), key=lambda item: item[0])
        require(choice["selected"][family] == best[1] and request["placement"] == best[2],
                "production does not use fastest qualified eligible allocation")
        selected = {"qualification": best[1], "projected_seconds": best[0], "workload": family}
    else:
        # A study of `runs` runs of this family: each solo allocation runs them one
        # after another; a pack runs one per slot at once, wave after wave.
        runs = choice.get("study_runs", {}).get(family)
        require(type(runs) is int and runs > 0, "invalid study size")
        options = [(runs * (seconds + transport) + queue, ref, [placement], "qualification", None)
                   for seconds, transport, queue, ref, placement in candidates]
        reference = next(iter(fingerprints.values()))
        for entry in choice["packs"]:
            pack = pack_candidate(entry, request, config, runtime, family, choice, eligible, verify_outputs,
                                  reference)
            if pack is not None:
                wave, transport, queue, ref, slots, slot_seconds, slowdown, background, pack_bases = pack
                bases |= pack_bases
                options.append((math.ceil(runs / len(slots)) * (wave + transport) + queue, ref, slots,
                                "pack", {"slots": len(slots), "slot_seconds": slot_seconds, "slowdown": slowdown,
                                         "background_claims": background}))
        require(len(bases) == 1, "a choice's qualifications must share one projection basis")
        best = min(options, key=lambda item: item[0])
        require(choice["selected"][family] == best[1] and request["placement"] in best[2],
                "production does not use fastest qualified eligible allocation")
        # All arms of one study run in one layout, so their timing stays comparable.
        require(all(layout(selected_slots(ref)) == layout(best[2]) for ref in choice["selected"].values()),
                "a study's families must run in one layout")
        selected = {best[3]: best[1], "projected_seconds": best[0], "workload": family, "study_runs": runs}
        if best[3] == "pack":
            selected |= best[4]
    if not verify_outputs:
        verification = read(checked(request["choice_verification"]))
        if "fixed_claim" in request:
            require(verification.get("launcher") == pin(__file__), "fixed-claim verification launcher changed")
        require(verification["schema"] == CHOICE and verification["choice"] == path
                and verification["selected"] == selected and verification["outputs_verified"],
                "missing or incompatible verified qualification snapshot")
    return selected


def set_affinity(cpus):
    if not WINDOWS:  # inherited by the native child; logical CPUs under host_slots_v1's CPU binding
        import host_slots_v1
        granted = host_slots_v1.physical_cpus(cpus)
        os.sched_setaffinity(0, granted)
        require(os.sched_getaffinity(0) == set(granted), "cannot bind eligible CPU affinity")
        return
    import ctypes
    kernel = ctypes.windll.kernel32
    kernel.GetCurrentProcess.restype = ctypes.c_void_p
    kernel.SetProcessAffinityMask.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    kernel.GetProcessAffinityMask.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
                                              ctypes.POINTER(ctypes.c_size_t)]
    process, mask = kernel.GetCurrentProcess(), sum(1 << c for c in cpus)
    actual, system = ctypes.c_size_t(0), ctypes.c_size_t(0)
    # Read back: inside a job with an affinity limit the call can fail or change nothing.
    require(kernel.SetProcessAffinityMask(process, mask)
            and kernel.GetProcessAffinityMask(process, ctypes.byref(actual), ctypes.byref(system))
            and actual.value == mask, "cannot bind eligible CPU affinity")


def process_sample(child):
    if not WINDOWS:
        # VmRSS is the resident set (Windows: working set), absent once the child
        # has exited; utime+stime sum every thread, as GetProcessTimes does.
        status = (PROC/str(child.pid)/"status").read_text()
        rss = next((int(line.split()[1]) * 1024 for line in status.splitlines() if line.startswith("VmRSS:")), 0)
        fields = (PROC/str(child.pid)/"stat").read_text().rsplit(")", 1)[1].split()
        return {"at_unix": time.time(), "pid": child.pid, "rss_bytes": rss,
                "cpu_seconds": (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")}
    import ctypes
    from ctypes import wintypes
    handle = wintypes.HANDLE(int(child._handle))
    class Memory(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (key, ctypes.c_size_t) for key in ("peak_rss", "rss", "peak_paged", "paged",
                                              "peak_nonpaged", "nonpaged", "pagefile", "peak_pagefile")]
    memory = Memory(); memory.cb = ctypes.sizeof(memory)
    require(ctypes.windll.psapi.GetProcessMemoryInfo(handle, ctypes.byref(memory), memory.cb),
            "cannot read owned native memory")
    times = [wintypes.FILETIME() for _ in range(4)]
    require(ctypes.windll.kernel32.GetProcessTimes(handle, *[ctypes.byref(t) for t in times]),
            "cannot read owned native CPU time")
    return {"at_unix": time.time(), "pid": child.pid, "rss_bytes": memory.rss,
            "cpu_seconds": sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 1e7}


def require_mapped_libraries(child, runtime, timeout=30.0, checkpoint=None):
    """One /proc/<pid>/maps observation, once the loader has mapped all four pinned
    libraries: each mapping must resolve to its pinned file, else the launch fails.
    ``checkpoint`` runs each poll (a latched stop ends the wait)."""
    pinned = {name: os.path.realpath(item["path"]) for name, item in runtime["libraries"].items()}
    names = {Path(real).name: name for name, real in pinned.items()} | {name: name for name in pinned}
    deadline = time.monotonic() + timeout
    while True:
        if checkpoint is not None:
            checkpoint()
        mapped = {}
        for line in (PROC/str(child.pid)/"maps").read_text().splitlines():
            parts = line.split(maxsplit=5)
            name = names.get(Path(parts[-1].removesuffix(" (deleted)")).name) if len(parts) == 6 else None
            if name:
                mapped.setdefault(name, set()).add(parts[-1])
        if set(mapped) == set(pinned):
            break
        require(child.poll() is None and time.monotonic() < deadline, "pinned runtime libraries were not mapped")
        time.sleep(0.01)
    require(all({os.path.realpath(path) for path in paths} == {pinned[name]} for name, paths in mapped.items()),
            "mapped runtime library differs from its pin")
    return mapped


class ExternalStop(BaseException):
    """This dispatcher was stopped from outside (a signal), not by its block."""


INTERRUPTION_SIGNALS = ("SIGTERM", "SIGHUP", "SIGINT")
# The first stop signal this dispatch received (number, Unix time), latched by the handler. The handler only
# latches: it neither polls the child nor raises, so it cannot interrupt the child's reaping, a write or the
# cleanup, and later signals change nothing. The dispatch acts on it at its own checkpoints (check_stop).
STOP = {"signal": None, "at": None, "child": None,  # child: the native child once spawned (not used by the handler)
        "release_marker": None}
# Before it signals a dispatcher, the lease's release path writes a marker named by that dispatcher's PID and start
# ticks in this Pod-local folder (the container's own disk, never the network volume). The handler looks for its
# own marker (one local stat) before it latches the first stop: that ties the first stop to the release path without
# comparing clocks (G(i) AMENDMENT-3 3(b)). Off Linux there is no marker and no such evidence.
RELEASE_MARKER_DIR = "/run/g-release-markers"


def own_marker():
    """This process's release-marker path (RELEASE_MARKER_DIR/<pid>-<start ticks>), or None off Linux."""
    try:
        ticks = Path("/proc/self/stat").read_text().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return None
    return os.path.join(RELEASE_MARKER_DIR, f"{os.getpid()}-{ticks}")
STOP_WAIT_SECONDS = 1.0  # the monitor loop's longest wait between checkpoints


def record_interruption(root, child, signum, at=None, release_marker=None):
    """Write ``interruption.json`` once, atomically: the signal, and whether the native child was still running
    when the dispatch acted on it (a running child stopped from outside) or had already exited (with its exit
    code). Called from the dispatch's own code, never inside the signal handler. An attempt with no such record has
    no positive evidence of an external stop (a SIGKILL or a lost Pod writes none)."""
    path = Path(root) / "interruption.json"
    if path.exists():
        return
    code = None if child is None else child.poll()
    temporary = path.with_name(path.name + ".partial")
    temporary.write_text(json.dumps({"schema": "native-expanded-interruption/v1",
                                     "signal": signal.Signals(signum).name,
                                     "at_unix": time.time() if at is None else at, "recorded_unix": time.time(),
                                     "child_started": child is not None,
                                     "child_running": child is not None and code is None,
                                     "child_exit_code": code,
                                     "release_marker_seen": release_marker}, indent=2), encoding="utf-8")
    os.replace(temporary, path)


def check_stop(root, child):
    """At a checkpoint: if a stop signal was latched, record it (record_interruption) and end the attempt."""
    if STOP["signal"] is not None:
        record_interruption(root, child, STOP["signal"], STOP["at"], STOP["release_marker"])
        raise ExternalStop(f"stopped from outside by {signal.Signals(STOP['signal']).name}")


def reset_stop():
    """Forget any latched stop (each dispatch starts clear; tests)."""
    STOP.update(signal=None, at=None, child=None, release_marker=None)
    STOP.pop("first", None)


def install_stop_record():
    """Latch the first of INTERRUPTION_SIGNALS (STOP), noting whether the release path's marker for this process
    (own_marker) existed at that moment; returns the previous handlers for restore_handlers."""
    reset_stop()
    marker = own_marker()
    previous = {}

    def stopped(signum, frame):
        if "first" in STOP:
            return
        seen = None if marker is None else os.path.exists(marker)  # a local stat, before the latch
        at = time.time()
        # One C-level call, which no handler can interrupt: the first latch to complete wins, and a nested handler
        # that latched meanwhile keeps its own, earlier observation.
        first = STOP.setdefault("first", (signum, at, seen))
        STOP.update(signal=first[0], at=first[1], release_marker=first[2])
    for name in INTERRUPTION_SIGNALS:
        number = getattr(signal, name, None)
        if number is not None:
            try:
                previous[number] = signal.signal(number, stopped)
            except (ValueError, OSError):  # not the main thread, or not settable here
                pass
    return previous


def restore_handlers(previous):
    for number, handler in previous.items():
        signal.signal(number, handler)


def busy_pattern(binary=None):
    """Image names that make the host busy. Linux image names carry no .exe, so
    there the pinned binary's own file name joins the pattern."""
    pattern = r"native_expanded_training|expanded_deck_training|cargo|rustc|trainer\.exe"
    if WINDOWS:
        return pattern
    return pattern + r"|^trainer$" + ("|^" + re.escape(Path(binary).name) + "$" if binary else "")


def fixed_claim(request):
    """Static identity, also checkable after the Windows slot has been released."""
    value = request["fixed_claim"]
    require(isinstance(value, dict) and set(value) == {"id", "work_id", "pid", "creation_time"}
            and isinstance(value["id"], str) and re.fullmatch("[a-f0-9]{32}", value["id"])
            and isinstance(value["work_id"], str) and value["work_id"].strip()
            and all(type(value[k]) is int and value[k] > 0 for k in ("pid", "creation_time"))
            and isinstance(request.get("lane"), str) and request["lane"].strip()
            and request["placement"]["host"] == "desktop" and "start_barrier" not in request,
            "fixed Windows desktop claim required")
    stops = request.get("stop_files")
    require(isinstance(stops, list) and stops and all(isinstance(p, str) and Path(p).is_absolute() for p in stops),
            "declare absolute STOP paths for the fixed claim")
    return value


def check_claim_ancestry(slots, pid):
    """Follow live parent links back to this claim, refusing PID reuse."""
    table = slots.process_table()
    child, born = slots.self_identity()
    seen = set()
    while child != pid:
        require(child in table and child not in seen, "missing or cyclic slot ancestry")
        seen.add(child)
        parent = table[child][0]
        created = slots.creation_time(parent) if parent else None
        require(created is not None and created <= born, "unverified or reused slot ancestor")
        child, born = parent, created
    require(seen, "the dispatcher must be a descendant of the slot owner")


def check_claim_tree(slots, pid, cores):
    """The launcher is a supervised descendant, with the grant's entire fixed affinity."""
    import ctypes
    from ctypes import wintypes
    check_claim_ancestry(slots, pid)
    process = slots._GetCurrentProcess()
    priority = slots._fn(slots._k32, "GetPriorityClass", wintypes.DWORD, wintypes.HANDLE)
    inside = wintypes.BOOL()
    require(slots._IsProcessInJob(process, None, ctypes.byref(inside)) and inside.value
            and slots.current_affinity() == cores and priority(process) == slots.PRIORITY_CLASS["below_normal"],
            "dispatcher outside the fixed BelowNormal slot tree")


def bounded_stop_check(paths):
    """A final stop read must not tie up the slot registry if a volume stalls."""
    result = []

    def scan():
        try:
            result.append(not any(Path(p).exists() for p in paths))
        except OSError:
            result.append(False)

    worker = threading.Thread(target=scan, daemon=True)
    worker.start()
    worker.join(timeout=.5)
    require(result == [True], "STOP or unconfirmed stop check during fixed dispatch")


def check_fixed_claim(request, *, final=False):
    """Check the canonical foreground grant before launch and during the attempt."""
    import host_slots_v1 as slots

    grant = fixed_claim(request)
    cores = sorted(request["placement"]["cpu_affinity"])
    require(WINDOWS and platform.node().upper() == HOSTS["desktop"]
            and not any(k in os.environ for k in (slots.ROOT_ENV, slots.HOST_ENV, slots.TOKEN_ENV,
                                                  "MTG_HOST_RESERVATION_TEST_ROOT"))
            and slots.root_dir() == Path(slots.CANONICAL_ROOT)
            and os.environ.get(slots.CLAIM_ENV) == grant["id"]
            and os.environ.get(slots.CORES_ENV) == slots.format_cores(cores),
            "wrong host, claim or inherited cores for fixed dispatch")
    require(not any(Path(p).exists() for p in request["stop_files"]), "STOP during fixed dispatch")
    # Check the grant after the process walk. A suspended monitor can miss
    # an entire transition while walking the tree.
    check_claim_tree(slots, grant["pid"], cores)
    with slots.Mutex():
        # The last post-wait STOP check and grant read form one decision.
        # A controller cannot suspend and resume us between these checks.
        if final:
            bounded_stop_check(request["stop_files"])
        row = slots.read_json(slots.slots_dir() / ("claim-" + grant["id"] + ".json"))
        # A fresh foreground claim starts running without state_at. The
        # supervisor stamps every transition, even when both this monitor
        # and its child were suspended and missed the entire conflict.
        require(row and row["schema"] == slots.SCHEMA and all(row.get(k) == v for k, v in grant.items())
                and row["lane"] == request["lane"] and row["state"] == "running" and "state_at" not in row
                and not row.get("overdue")
                and row.get("on_overdue") == "kill" and row.get("deadline_mono", 0) > time.monotonic()
                and not row["background"] and not row.get("shared") and row["priority"] == "below_normal"
                and sorted(row["cores"]) == row.get("core_pool") == cores and row.get("core_pool_reason") == "timing"
                and slots.process_state(grant["pid"], grant["creation_time"]) == "alive"
                and not slots.claim_conflicts(cores, False),
                "lost, conflicting or mismatched fixed timing claim")
    # Both the mutex and the process walk can block after the first check.
    if not final:
        require(not any(Path(p).exists() for p in request["stop_files"]), "STOP during fixed dispatch")
    require(row["deadline_mono"] > time.monotonic(), "fixed dispatch deadline reached")


def execute(request_path, qualification, *, fixed=False):
    from public_training_storage_v1 import archive_native
    import host_reservation_v1 as reservations
    started = time.monotonic()
    request = read(request_path)
    require(fixed == ("fixed_claim" in request), "fixed claim and dispatch entry disagree")
    config, runtime = validate_request(request, qualification)
    token = os.environ.get("MTG_HOST_RESERVATION_TOKEN")
    if fixed:
        check_fixed_claim(request)
    else:
        require(token and reservations.status(token).get("token_fate") == "holds",
                "canonical host reservation is not held")
    selected = None if qualification else require_choice(request["choice"], request, validated=(config, runtime))
    seed_emergency()
    shared = (request.get("admission") or {}).get("shared_walk")
    root, cold = Path(request["root"]), Path(request["cold_root"])
    require(not root.exists() and not cold.exists(), "fresh dispatch and recovery roots required")
    root.mkdir(parents=True); cold.mkdir(parents=True)
    placed = placed_config(request, config, qualification)
    require(not Path(placed["output_directory"]).exists(), "fresh native output root required")
    write(root/"config.json", placed)
    set_affinity(request["placement"]["cpu_affinity"])
    command = [str(checked(runtime["binary"])), str((root/"config.json").resolve())]
    if qualification and request["kind"] == "training":
        command.extend(["--max-new-iterations", "1"])
    handlers = install_stop_record()
    try:
        return run_attempt(request_path, request, qualification, config, runtime, selected, shared, root, cold,
                           placed, command, started, token, archive_native, reservations)
    except BaseException:
        if STOP["signal"] is not None:  # a stop latched while another error ended the attempt: its evidence
            try:  # evidence only: the original error is the one raised
                record_interruption(root, STOP["child"], STOP["signal"], STOP["at"], STOP["release_marker"])
            except Exception:
                pass
        raise
    finally:
        restore_handlers(handlers)


def run_attempt(request_path, request, qualification, config, runtime, selected, shared, root, cold, placed,
                command, started, token, archive_native, reservations):
    """The attempt after its admission checks: the barrier, the native child, its records and archive."""
    def checkpoint(child):
        check_stop(root, child)
        if "fixed_claim" in request:
            check_fixed_claim(request)
            check_stop(root, child)

    barrier = start_barrier(request, qualification)
    barrier_seconds = 0.0 if barrier is None else await_release(barrier, request_path,
                                                                 checkpoint=lambda: check_stop(root, None))
    started += barrier_seconds  # waiting for the other packed trials is not this trial's time
    if request["placement"]["host"] == "runpod":
        require_host(request)  # the lease still has the work's time and allows new work, after the checks above
    if "fixed_claim" not in request:
        checkpoint(None)
    failure = None
    with (root/"stdout.jsonl").open("x") as stdout, (root/"stderr.log").open("x") as stderr, \
            (root/"telemetry.jsonl").open("x") as telemetry:
        # Linux: nice 10 before exec, so every native thread inherits it.
        options = ({"creationflags": subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW}
                   if WINDOWS else {"preexec_fn": lambda: os.nice(10)})
        if "fixed_claim" in request:
            checkpoint(None)
        child_started = time.monotonic()
        child = subprocess.Popen(command, stdout=stdout, stderr=stderr,
                                 env=native_child_environment(request), **options)
        STOP["child"] = child
        # Before the reservation's lock, which packed trials take one after another.
        started_unix = time.time()
        grant = {"fixed_claim": request["fixed_claim"]} if "fixed_claim" in request else {}
        # Under host_slots the entire tree already belongs to its kill-on-close Job.
        if not grant:
            reservations.record_descendant(token, child.pid)
        try:
            write(root/"started.json", {"pid": child.pid, "started_unix": started_unix,
                                        "placement": request["placement"], "request": pin(request_path), **grant})
            if not WINDOWS:
                require_mapped_libraries(child, runtime, checkpoint=lambda: check_stop(root, child))
            sample_at = time.monotonic() + MONITOR_POLL_SECONDS
            while child.poll() is None:
                checkpoint(child)
                remaining = request["wall_seconds"] - (time.monotonic() - started)
                require(remaining > 0, "native wall-time limit exceeded")
                try:
                    child.wait(timeout=max(0.01, min(STOP_WAIT_SECONDS, remaining, sample_at - time.monotonic())))
                except subprocess.TimeoutExpired:
                    if time.monotonic() >= sample_at:
                        sample_at = time.monotonic() + MONITOR_POLL_SECONDS
                        sample = process_sample(child)
                        sample.update(running_storage(request["storage"], shared, root=root))
                        telemetry.write(json.dumps(sample) + "\n"); telemetry.flush()
                        require(sample["rss_bytes"] <= request["placement"]["memory_bytes"],
                                "native memory limit exceeded")
            checkpoint(child)  # a stop as the child ended: recorded with its exit code
            require(child.returncode == 0, "native process failed")
        except BaseException as error:
            failure = str(error)
            if STOP["signal"] is not None:  # a stop latched while another error ended the loop: its evidence
                try:  # before the kill below; evidence only, so a failed write never skips the cleanup
                    record_interruption(root, child, STOP["signal"], STOP["at"], STOP["release_marker"])
                except Exception:
                    pass
            if child.poll() is None:
                child.kill()
            child.wait()
        finally:
            close_emergency()  # the native part is over: its end is recorded now
            native_ended = time.time()
            child_seconds = time.monotonic() - child_started
            # A qualification's receipt binds its start, which a pack's evidence compares.
            write(root/"execution.json", {"exit_code": child.returncode, "error": failure,
                                         "child_seconds": child_seconds,
                                         "seconds": time.monotonic() - started,
                                         **({"barrier_seconds": barrier_seconds} if barrier else {}),
                                         **({"started_unix": started_unix} if qualification else {})})
    if failure:
        raise RuntimeError(failure + "; preserve failed outputs at " + str(root))
    last = None
    with (root/"stdout.jsonl").open(encoding="utf-8") as stream:
        for line in stream:
            if line.strip():
                last = json.loads(line)
    require(last is not None, "missing native result")
    write(root/"native-result.json", last)
    checkpoint(child)
    fingerprint_started = time.monotonic()
    validated_files = {}
    fingerprint_timing = {}
    exposure_iterations = [] if request["kind"] == "training" else None
    fingerprint = output_fingerprint(placed, request["kind"], last, runtime, qualification,
                                     validated_files=validated_files, timing=fingerprint_timing,
                                     exposure_inputs=exposure_iterations,
                                     workers=fingerprint_workers(request["placement"]))
    exposure_pin = None
    if exposure_iterations is not None:
        from nine_deck_exposure_collector_v1 import INPUT_SCHEMA
        exposure_path = Path(placed["output_directory"])/"exposure-inputs.json"
        write(exposure_path, {"schema": INPUT_SCHEMA, "iterations": exposure_iterations})
        exposure_pin = pin(exposure_path)
        validated_files[str(exposure_path.resolve())] = exposure_pin["sha256"]
    fingerprint_seconds = time.monotonic() - fingerprint_started
    storage_started = time.monotonic()
    native = (own_output_bytes(request["storage"], placed["output_directory"]), native_ended)
    running_storage(request["storage"], shared, pending=[native])
    storage_validation_seconds = time.monotonic() - storage_started
    # Existing checked, durable, two-shard archive includes full readback. Raw
    # outputs remain. Both locations count against the same campaign allowance.
    checkpoint(child)
    try:
        write(root / ARCHIVE_PROGRESS_RECORD, {"root": str(cold)})
    except OSError:
        pass  # archive progress can still be observed through CPU and completion records
    archive = archive_native(Path(placed["output_directory"]), cold, validated_files)
    storage_started = time.monotonic()
    running_storage(request["storage"], shared, pending=[native, (archive["compressed_bytes"], time.time())])
    storage_validation_seconds += time.monotonic() - storage_started
    games = len(placed["iterations"][0]["episodes"]) if request["kind"] == "training" and qualification else (
        sum(len(i["episodes"]) for i in placed["iterations"]) if request["kind"] == "training" else len(placed["episodes"]))
    report = {"schema": SCHEMA, "qualification": qualification, "complete": True,
              "request": pin(request_path), "executed_config": pin(root/"config.json"),
              "execution": pin(root/"execution.json"),
              "native_result": pin(root/"native-result.json"), "native_stdout": pin(root/"stdout.jsonl"),
              "runtime": runtime,
              "launcher_sha256": pin(__file__)["sha256"], "workload": workload(config, request["kind"], family=request.get("schedule_family")),
              "placement": request["placement"], "fingerprint": fingerprint,
              "completed_games": games, "completed_updates": (1 if qualification else len(config["iterations"]))
                  if request["kind"] == "training" else 0,
              "seconds": time.monotonic() - started, "archive": pin(cold/"archive.json"),
              "artifact_timing": {"fingerprint_seconds": fingerprint_seconds,
                                  "fingerprint_phases": fingerprint_timing,
                                  "storage_validation_seconds": storage_validation_seconds,
                                  "archive_seconds": archive["seconds"]},
              "native_logical_bytes": archive["source_bytes"], "recovery_bytes": archive["compressed_bytes"],
              "selected": selected, **grant}
    if request["kind"] == "evaluation":
        report["collection"] = pin(Path(placed["output_directory"])/"collection.json")
    else:
        report["run"] = pin(Path(placed["output_directory"])/"run.json")
        report["exposure_inputs"] = exposure_pin
    if grant:
        # Finish slow output I/O before the final grant check. Only the
        # same-directory, no-replacement Windows rename remains after it.
        staged = root / "report.pending"
        write(staged, report)
        check_stop(root, child)
        check_fixed_claim(request, final=True)
        check_stop(root, child)
        staged.rename(root / "report.json")
    else:
        checkpoint(child)
        write(root/"report.json", report)
    print(json.dumps({"complete": True, "report": pin(root/"report.json")}))


def main():
    require(not sys.flags.optimize, "optimized execution bypasses imported archive checks")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("qualify", "dispatch", "_qualify", "_dispatch", "check-choice",
                                            "claim-qualify", "claim-dispatch"))
    parser.add_argument("request", type=Path)
    # WMI-created supervisors inherit no environment: the launching shell's
    # COMPUTE_HOST_NAME travels to the guarded child on its command line.
    parser.add_argument("--compute-host-name")
    args = parser.parse_args()
    if args.compute_host_name:
        HOSTS["computehost"] = args.compute_host_name.upper()
    require(args.request.is_absolute(), "absolute request path required")
    request = read(args.request)
    qualification = args.action in ("qualify", "_qualify", "claim-qualify")
    fixed = args.action.startswith("claim-")
    if args.action != "check-choice":
        require(fixed == ("fixed_claim" in request), "fixed claim and dispatch entry disagree")
    if fixed or args.action.startswith("_"):
        try:
            execute(args.request, qualification, fixed=fixed)
        except BaseException as error:
            # The attempt's own record of a launcher-side failure (a storage refusal after the native run,
            # say): its driver reads the cause from failure.json, since this process's stderr is not kept.
            root = Path(request["root"])
            if root.is_dir() and not (root/"report.json").exists() and not (root/"failure.json").exists():
                write(root/"failure.json", {"error": f"{type(error).__name__}: {error}"})
            raise
    elif args.action == "check-choice":
        selected = require_choice(request["choice"], request, verify_outputs=True)
        write(request["choice_verification_output"], {"schema": CHOICE, "choice": request["choice"],
              "selected": selected, "outputs_verified": True, "launcher": pin(__file__)})
        print(json.dumps(selected))
    else:
        config, runtime = validate_request(request, qualification)
        if not qualification:
            require_choice(request["choice"], request, validated=(config, runtime))
        import host_reservation_v1 as reservations
        result = reservations.dispatch(
            lane=request["lane"], work_id=Path(request["root"]).name,
            release_condition="native-expanded process, durable archive and guarded receipt complete or fail",
            command=[sys.executable, "-B", str(Path(__file__).resolve()), "_" + args.action, str(args.request)]
                    + ["--compute-host-name", HOSTS["computehost"]],
            cwd=str(Path(__file__).resolve().parents[2]),
            busy_pattern=busy_pattern(runtime["binary"]["path"]))
        print(json.dumps(result))


if __name__ == "__main__":
    main()
