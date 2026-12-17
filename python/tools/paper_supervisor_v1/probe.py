"""Measure frozen first menus and disposable updates. Never step a real game here."""

from collections import defaultdict
from pathlib import Path
from time import perf_counter_ns

import numpy as np
import torch

import paper_paired_ppo_v1 as study
from paper_paired_ppo_v1 import require
from paper_ppo_v1 import protocol, store
from paper_ppo_v1.collect import decode
from paper_ppo_v1.models import Learner, Opponent
from paper_ppo_v1.retained import Store
from paper_ppo_v1.update import Decision, Pick, update


def _score(models, rows, states, width):
    scores = [None] * len(rows)
    for start in range(0, len(rows), width):
        groups = defaultdict(list)
        for i in range(start, min(start + width, len(rows))):
            groups[rows[i]["role"]].append(i)
        for role, indices in groups.items():
            batch = models[role].score([states[i] for i in indices])
            for i, score in zip(indices, batch, strict=True):
                require(len(score["logits"]) == rows[i]["actions"], "wrong probe menu")
                scores[i] = score
    return np.asarray([n for s in scores for n in [s["value"], *s["logits"]]])


def _synthetic(model, states, directory):
    # No agent action, reward or GAE from the schedule. Hold this synthetic
    # minibatch and its ordering fixed even if score batching differs slightly.
    decisions = [Decision([Pick(state, 0, -1.0)], 0.25, -0.25) for state in states[:64]]
    require(len(decisions) == 64, "missing probe minibatch")
    first = perf_counter_ns()
    update(model, decisions)
    middle = perf_counter_ns()
    path = directory / "probe.tmp"
    pin = store.publish(path, {"progress": model.saved}, model.container)
    try:
        record, container = store.restore(pin)
        require(container == model.container and record["progress"] == model.saved, "probe write mismatch")
    finally:
        path.unlink()
    return middle - first, perf_counter_ns() - middle, pin.sha256


def measure(manifest, start, directory, widths):
    seed, arm = start["training_seed"], start["arm"]
    device = manifest["device"]
    fixed = Opponent("g115", Path(manifest["opponents"]["g115"]).read_bytes(), device)
    current, previous = [Learner(arm, seed, device) for _ in range(2)]
    models = {"current": current, "previous": previous, "g115": fixed}
    sources = {(seed, arm, 0): {"sha256": start["initial_parameters_sha256"]}}
    plan = protocol.Schedule.training(arm, seed, 1, sources, fixed.source, widths[-1])
    before = perf_counter_ns()
    request, rows, payload = protocol.check_first(manifest["binary"], plan)
    arrays = list(protocol.packet_arrays(rows, payload))
    states = [decode(row, a) for row, a in zip(rows, arrays, strict=True)]
    collection_ns = perf_counter_ns() - before
    learners = [s for i, s in enumerate(states) if rows[i]["actor"] == plan.entries[i].opening["learner_seat"]]
    # Warm up both networks, CUDA and Adam before comparing widths.
    _score(models, rows, states, widths[-1])
    _, _, expected = _synthetic(Learner(arm, seed, device), learners, directory)
    store_in_memory = Store(manifest["tensor_bytes"])
    packed = [store_in_memory.keep(s) for s in learners]
    samples, baseline = [], None
    for width in widths:
        before = perf_counter_ns()
        scores = _score(models, rows, states, width)
        inference_ns = perf_counter_ns() - before
        if baseline is None:
            baseline = scores
        require(np.allclose(scores, baseline, rtol=1e-4, atol=1e-5), "probe logits or values diverged")
        update_ns, io_ns, digest = _synthetic(Learner(arm, seed, device), packed, directory)
        require(digest == expected, "probe update not repeatable")
        samples.append(dict(width=width, inference_ns=inference_ns, update_ns=update_ns, io_ns=io_ns,
                            max_abs_error=float(np.abs(scores - baseline).max()), update_sha256=digest))
    return dict(arm=arm, menus=len(rows), packet_sha256=request, collection_ns=collection_ns,
                retained_bytes=store_in_memory.retained,
                learner_bytes=sum(sum(map(len, a.values())) for i, a in enumerate(arrays)
                                  if rows[i]["actor"] == plan.entries[i].opening["learner_seat"]),
                samples=samples)
