"""Immutable private receipts, machine admission and same-input width choice."""

from hashlib import sha256
import json
import math
import os
from pathlib import Path
import re
import tempfile
import time

import paper_paired_ppo_v1 as study
from paper_paired_ppo_v1 import canonical, check_hash, require
from paper_ppo_v1.store import Pin, _sync_directory

from .common import WIDTHS, digest, endpoint, supervisor_digest
from .guards import GIB, Guard
from .process import invoke
from .study import EnvironmentalVoid


def publish(path, record):
    data = (canonical(record) + "\n").encode()
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as file:
        temp = Path(file.name)
        try:
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        except BaseException:
            file.close()
            temp.unlink(missing_ok=True)
            raise
    try:
        os.link(temp, path)
    finally:
        temp.unlink(missing_ok=True)
    _sync_directory(path.parent)
    return sha256(data).hexdigest()


def load_manifest(path, expected):
    raw = Pin(path, expected).read()
    m = json.loads(raw)
    require(raw == (canonical(m) + "\n").encode(), "require canonical manifest with LF")
    required = {"schema", "scope", "operator", "authorization", "placement", "output", "device",
                "binary", "binary_sha256", "opponents", "stops", "max_output_bytes", "tensor_bytes",
                "memory_floor_bytes", "disk_floor_bytes", "min_gpu_free_mib", "max_job_ms", "max_total_ms"}
    formal = m["scope"] == "study"
    if "cuda_allocator_mib" in m:
        required.add("cuda_allocator_mib")
        require(type(m["cuda_allocator_mib"]) is int and m["cuda_allocator_mib"] > 0,
                "invalid CUDA allocator limit")
    if "recheck" in m:
        required.add("recheck")
        r = m["recheck"]
        require(not formal and set(r) == {"arm", "allocation", "allocation_sha256", "prior_preflight_ms"}
                and r["arm"] in study.ARMS and Path(r["allocation"]).is_absolute()
                and type(r["prior_preflight_ms"]) is int and 0 < r["prior_preflight_ms"] < m["max_total_ms"],
                "invalid qualification recheck")
        check_hash(r["allocation_sha256"])
    require(m["scope"] in ("qualify", "study") and m["schema"] == "paper-supervisor/v1"
            and set(m) == (required | ({"study"} if formal else set())), "unknown manifest or scope")
    for field in ("operator", "authorization"):
        require(isinstance(m[field], str) and m[field].strip(), "missing operator or authorization")
    require(isinstance(m["placement"], dict) and all(m["placement"].get(key) for key in
            ("candidates", "choice", "turnaround")), "missing placement evidence")
    require(re.fullmatch(r"cuda:(0|[1-9][0-9]*)", m["device"]) and "CUDA_VISIBLE_DEVICES" not in os.environ,
            "expected a physical CUDA ordinal")
    require(isinstance(m["stops"], list) and all(Path(p).is_absolute() for p in m["stops"]),
            "invalid stop paths")
    for key in ("max_output_bytes", "tensor_bytes", "memory_floor_bytes", "disk_floor_bytes",
                "min_gpu_free_mib", "max_job_ms", "max_total_ms"):
        require(type(m[key]) is int and m[key] > 0, "invalid limit")
    require(m["memory_floor_bytes"] >= 3 * GIB and m["disk_floor_bytes"] >= 60 * GIB
            and m["max_job_ms"] <= study.LIMIT_MS and m["max_total_ms"] <= study.TOTAL_MS,
            "invalid reserves or time limits")
    require(Path(m["output"]).is_absolute() and Path(m["binary"]).is_absolute(), "absolute paths required")
    Pin(Path(m["binary"]), m["binary_sha256"]).checked()
    require(set(m["opponents"]) == (set(study.OPPONENTS) if formal else {"g115"}), "wrong opponent set")
    for name, source in m["opponents"].items():
        require(Path(source).is_absolute(), "absolute opponent path required")
        Pin(Path(source), study.REBOUND[name]).checked()
    if formal:
        require(os.name == "posix", "formal study requires durable directory sync")
        require(set(m["study"]) == {"reserve_tail_ms", "prior_preflight_ms", "opponent_sha256",
                                    "qualification", "qualification_sha256"}
                and type(m["study"]["prior_preflight_ms"]) is int and m["study"]["prior_preflight_ms"] >= 0,
                "invalid study inputs")
        check_hash(m["study"]["qualification_sha256"])
        require(Path(m["study"]["qualification"]).is_absolute(), "invalid qualification path")
    return m


def width_choice(measurements):
    """Minimize summed wall time across arms and cold passes. Ties favor smaller widths."""
    totals = dict.fromkeys(WIDTHS, 0)
    for arm in study.ARMS:
        rows = [row for batch in measurements for row in batch if row["arm"] == arm]
        require(len(rows) == 2 and len({r["packet_sha256"] for r in rows}) == 1,
                "inconsistent cold probe inputs")
        expected = rows[0]["samples"][0]["update_sha256"]
        check_hash(expected)
        for row in rows:
            check_hash(row["packet_sha256"])
            require(row["menus"] == WIDTHS[-1] and row["learner_bytes"] > 0 and row["collection_ns"] > 0
                    and tuple(r["width"] for r in row["samples"]) == WIDTHS, "incomplete scaling evidence")
            for sample in row["samples"]:
                times = [sample[k] for k in ("inference_ns", "update_ns", "io_ns")]
                require(all(type(t) is int and t > 0 for t in times) and math.isfinite(sample["max_abs_error"])
                        and sample["update_sha256"] == expected, "incompatible synthetic updates")
                totals[sample["width"]] += row["collection_ns"] + sum(times)
    return min(totals, key=totals.get)


def admit(probe, manifest_sha, machine, formal):
    require(probe["manifest_sha256"] == manifest_sha and probe["machine"] == machine
            and probe["runtime"]["supervisor"] == supervisor_digest(), "incompatible probe")
    runtime = probe["runtime"]
    require(runtime["deterministic"] and not runtime["warn_only"] and not runtime["tf32"]
            and runtime["intra"] == runtime["inter"] == 1 and runtime["attention"] == "math"
            and runtime["precision"] == "highest" and runtime["workspace"] == ":4096:8",
            "incompatible runtime")
    starts = probe["starts"]
    if formal:
        study.starting_parameters(starts)
    else:
        require([(s["arm"], s["training_seed"]) for s in starts] ==
                [(a, study.TRAINING_SEEDS[0]) for a in study.ARMS], "wrong qualification pair")
        for s in starts:
            pin = s["initial_parameters_sha256"]
            check_hash(pin)
            require(s["regenerated_parameters_sha256"] == pin and pin not in study.FIXED_NET8_DIGESTS
                    and s["initialization_seed"] == s["training_seed"], "wrong fresh parameters")
        require(starts[1]["entity_embedding_seed"] == starts[1]["training_seed"], "wrong embedding seed")
    require(len(probe["measurements"]) == 2 and all([r["arm"] for r in batch] == list(study.ARMS)
            for batch in probe["measurements"]), "missing cold probe")
    return width_choice(probe["measurements"])


def recheck_width(manifest, probe):
    """Keep the original width and trainer. Never import a prior run as a success."""
    plan = manifest["recheck"]
    path = Path(plan["allocation"])
    allocation = json.loads(Pin(path, plan["allocation_sha256"]).read())
    root = path.parent
    old = json.loads(Pin(root / "manifest.json", allocation["manifest_sha256"]).read())
    prior = json.loads(Pin(root / "probe.json", allocation["probe_sha256"]).read())
    require(old["scope"] == manifest["scope"] == "qualify" and "recheck" not in old
            and prior["manifest_sha256"] == allocation["manifest_sha256"]
            and allocation["machine"] == prior["machine"] == probe["machine"]
            and prior["starts"] == probe["starts"], "different qualification inputs")
    for field in ("device", "binary_sha256", "tensor_bytes", "memory_floor_bytes",
                  "disk_floor_bytes", "min_gpu_free_mib", "max_job_ms", "max_total_ms", "max_output_bytes"):
        require(old[field] == manifest[field], "changed qualification limits or device")

    def training_inputs(p):
        components = {k: v for k, v in p["runtime"].items() if k not in ("supervisor", "allocator")}
        cases = [(r["arm"], r["packet_sha256"], r["samples"][0]["update_sha256"])
                 for batch in p["measurements"] for r in batch]
        return components, cases

    require(training_inputs(prior) == training_inputs(probe), "trainer, packet or probe update changed")
    require(width_choice(prior["measurements"]) == allocation["width"], "prior width changed")
    require(not (root / (plan["arm"] + "-verified.json")).exists(), "arm already verified")
    charges = [json.loads(p.read_bytes()) for p in root.glob("charge-*.json")]
    require(any(c["mode"] == "qualify" and c["status"] == "stopped" for c in charges)
            and all(c["manifest_sha256"] == allocation["manifest_sha256"]
                    and type(c["elapsed_ms"]) is int and c["elapsed_ms"] > 0 for c in charges)
            and sum(c["elapsed_ms"] for c in charges) <= plan["prior_preflight_ms"], "unbilled or unstopped run")
    return allocation["width"]


def checked_qualification(plan, runtime, machine):
    """The opening-menu screen alone cannot admit a study or predict its cost."""
    data = json.loads(Pin(Path(plan["qualification"]), plan["qualification_sha256"]).read())
    require(data["status"] == "qualified" and data["games_per_arm"] == study.GAMES
            and set(data["checkpoints"]) == set(study.ARMS) and len(set(data["checkpoints"].values())) == 2,
            "incomplete qualification")
    for pin in data["checkpoints"].values():
        check_hash(pin)
    require(data["runtime"] == runtime and data["machine"] == machine and data["width"] in WIDTHS,
            "qualification machine or runtime changed")
    require(0 < data["preflight_ms"] <= plan["prior_preflight_ms"], "unbilled qualification")
    return data["width"]


class Controller:
    def __init__(self, manifest, manifest_sha, probing, *, start=None):
        self.manifest, self.manifest_sha = manifest, manifest_sha
        self.root = Path(manifest["output"])
        self.formal = manifest["scope"] == "study"
        self.began = time.monotonic_ns() if start is None else start
        self.earlier_ms = manifest.get("recheck", {}).get("prior_preflight_ms", 0)
        self.end = self.began + (manifest["max_total_ms"] - self.earlier_ms) * 1_000_000
        if probing:
            self.root.mkdir(mode=0o700)
            publish(self.root / "manifest.json", manifest)
        Pin(self.root / "manifest.json", manifest_sha).checked()
        self.guard = Guard(manifest, self.root)
        self.guard(force=True)

    def publish(self, name, record):
        return publish(self.root / name, record)

    def elapsed(self):
        return (time.monotonic_ns() - self.began + 999_999) // 1_000_000

    def invoke(self, label, timeout_ms, **request):
        self.guard(force=True)
        deadline = min(self.end, time.monotonic_ns() + min(timeout_ms, self.manifest["max_job_ms"]) * 1_000_000)
        return invoke(self.root, label, dict(request, manifest=self.manifest,
                      gpu_uuid=self.guard.identity["gpu"]["uuid"]), deadline, self.guard)

    def probe(self):
        answers = [self.invoke("probe-" + str(i), self.manifest["max_job_ms"], job={"op": "probe"})
                   for i in range(2)]
        first, second = answers
        require(first["runtime"] == second["runtime"] and first["result"]["starts"] == second["result"]["starts"],
                "cold probe changed")
        result = dict(manifest_sha256=self.manifest_sha, machine=self.guard.identity, runtime=first["runtime"],
                      measurements=[a["result"]["measurements"] for a in answers],
                      starts=first["result"]["starts"], elapsed_ms=self.elapsed())
        admit(result, self.manifest_sha, self.guard.identity, self.formal)
        return self.publish("probe.json", result)

    def execute(self, job, timeout_ms):
        index = job["ordinal"]
        label = "-".join(str(job[k]) for k in ("op", "ordinal", "attempt", "block", "opponent", "seat") if k in job)
        before = time.monotonic_ns()
        try:
            answer = self.invoke(label, timeout_ms, job=job, identity=self.identity, runtime=self.runtime,
                                 start=self.starts[index], width=self.width)
        except EnvironmentalVoid:
            require(job["op"] == "block" and not endpoint(self.root, job, job["block"]).exists(),
                    "interruption raced with publication")
            self.guard(force=True)
            raise
        result = answer.pop("result")
        require(answer.pop("runtime") == self.runtime, "worker identity mismatch")
        if job["op"] == "development":
            row = result
        else:
            row = result.pop("publication")
            Pin(endpoint(self.root, job, job["block"]), row["checkpoint"]).checked()
            answer.update(result)
        self.publish(label + ".json", dict(answer, manifest_sha256=self.identity, job=job, checkpoint=row.get("checkpoint"),
                                          result_sha256=digest(row), elapsed_ns=time.monotonic_ns() - before))
        return row

    def launch(self, probe_sha):
        probe = json.loads(Pin(self.root / "probe.json", probe_sha).read())
        self.width = admit(probe, self.manifest_sha, self.guard.identity, self.formal)
        if "recheck" in self.manifest:
            self.width = recheck_width(self.manifest, probe)
        self.runtime, self.starts = probe["runtime"], probe["starts"]
        require(self.runtime["binary"] == self.manifest["binary_sha256"], "wrong probe binary")
        prior = self.manifest.get("study", {}).get("prior_preflight_ms", 0)
        charges = [json.loads(p.read_bytes()) for p in self.root.glob("charge-*.json")]
        require(any(c["manifest_sha256"] == self.manifest_sha and c["mode"] == "probe"
                    and c["status"] == "complete" and c["result_sha256"] == probe_sha
                    and c["elapsed_ms"] >= probe["elapsed_ms"] for c in charges),
                "missing probe charge")
        require(all(type(c["elapsed_ms"]) is int and c["elapsed_ms"] > 0 for c in charges),
                "invalid preflight charge")
        self.probe_ms = sum(c["elapsed_ms"] for c in charges)
        self.end -= (prior + self.probe_ms) * 1_000_000
        if self.formal:
            # Use the width with an actual full-block replay, even if small
            # timing differences put a neighboring width first on a rerun.
            self.width = checked_qualification(self.manifest["study"], self.runtime, self.guard.identity)
        self.identity = self.publish("allocation.json", dict(manifest_sha256=self.manifest_sha,
                                     probe_sha256=probe_sha, width=self.width, machine=self.guard.identity))
        if self.formal:
            from .study import run_study
            plan = dict(self.manifest["study"], manifest_sha256=self.identity, max_total_ms=self.manifest["max_total_ms"],
                        allocation_sha256=digest(self.guard.identity), preflight_ms=prior + self.probe_ms + self.elapsed())
            return run_study(plan, self.starts, self.execute, self.publish)
        return self.qualify()

    def qualify(self):
        orders, streams, pins = {}, set(), {}
        recheck = self.manifest.get("recheck")
        arms = (recheck["arm"],) if recheck else study.ARMS
        for ordinal, start in enumerate(self.starts):
            if start["arm"] not in arms:
                continue
            job = dict(op="block", ordinal=ordinal, attempt=0, block=1, current=None, previous=None)
            published = self.execute(job, self.manifest["max_job_ms"])
            require(published["games"] == study.GAMES and published["block"] == 1, "incomplete qualification")
            study.check_optimizer(dict(start, publications=[published]), orders, streams)
            replay = self.execute(dict(job, op="replay", checkpoint=published["checkpoint"]),
                                  self.manifest["max_job_ms"])
            require(canonical(replay) == canonical(published), "qualification replay differs")
            self.guard(force=True)
            require(time.monotonic_ns() <= self.end, "qualification deadline exceeded")
            pins[start["arm"]] = published["checkpoint"]
            self.publish(start["arm"] + "-verified.json", dict(manifest_sha256=self.identity,
                         checkpoint=published["checkpoint"], games=study.GAMES, replay=True, restored=True))
        require(set(pins) == set(arms) and len(set(pins.values())) == len(arms), "incomplete qualification")
        self.guard(force=True)
        require(time.monotonic_ns() <= self.end, "qualification deadline exceeded")
        result = dict(status="qualified", manifest_sha256=self.identity, checkpoints=pins,
                      preflight_ms=self.probe_ms + self.elapsed(), machine=self.guard.identity,
                      runtime=self.runtime, width=self.width,
                      games_per_arm=study.GAMES, elapsed_ms=self.elapsed(), min_memory_bytes=self.guard.min_memory,
                      peak_output_bytes=self.guard.peak_bytes)
        if recheck:
            result.update(status="arm_verified", prior_allocation_sha256=recheck["allocation_sha256"])
            result["preflight_ms"] += self.earlier_ms
            self.publish("recheck.json", result)
        else:
            self.publish("qualified.json", result)
        return result
