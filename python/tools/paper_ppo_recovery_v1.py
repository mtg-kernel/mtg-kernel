"""In-process restart helpers for the RL 06 two-pass PPO servers.

Call inside the trusted trainer while it exclusively owns the update. These
helpers have no launcher, file I/O, checkpoint deserializer or device selection.
Store the returned metadata with the corresponding native checkpoint.
"""

from contextlib import contextmanager
from hashlib import sha256
import re
from struct import pack

from paper_paired_ppo_v1 import TRAINING_SEEDS, canonical, dropout_seed, require, shuffle_seeds


def entity_architecture(training_seed, arch):
    """Supply this to build_model before the constructor inserts its first feature."""
    require(type(training_seed) is int and training_seed in TRAINING_SEEDS, "unknown training seed")
    require(arch["d_model"] == 128 and arch["embed_std"] == 0.02, "unexpected entity embedding")
    return {**arch, "embed_seed": training_seed}


def check_entity_start(training_seed, learner):
    """Verify the actual first feature before any training states grow the vocabulary."""
    import numpy as np
    from mtg_kernel_rl.entity_graph_v1 import DECIDER

    net = learner.net
    arch = entity_architecture(training_seed, net.arch)
    require(type(net.arch.get("embed_seed")) is int and net.arch["embed_seed"] == training_seed,
            "wrong entity embedding seed")
    require(list(learner.vocab.ids) == [DECIDER] and not len(learner.edge_vocab)
            and not learner.leaf_counts and not learner.label_counts and arch["decision_row"] == 0,
            "expected the initial entity vocabulary")
    # MageZero ee6876b, vocab.initial_rows. A late change to arch["embed_seed"]
    # would leave the already-inserted IsDecisionPlayer row at seed zero.
    philox = np.random.Philox(key=int.from_bytes(b"MZERO_FEATURES", "big") + training_seed,
                              counter=DECIDER)
    expected = np.random.Generator(philox).standard_normal((1, 128), dtype=np.float32) * arch["embed_std"]
    actual = net.embedding.weight.detach().cpu().contiguous().numpy()
    require(actual.dtype.str == "<f4" and actual.shape == expected.shape
            and actual.tobytes() == expected.tobytes(), "initial decision row differs")
    return {"entity_embedding_seed": training_seed,
            "initial_parameters_sha256": initial_parameters_sha256(net)}


def initial_parameters_sha256(model):
    """Hash the loaded learner's parameters in registration order before training."""
    digest = sha256()
    size = 0
    for parameter in model.parameters():
        values = parameter.detach().cpu().contiguous().numpy()
        require(values.dtype.str == "<f4", "expected little-endian float32 parameters")
        digest.update(values.tobytes())
        size += values.size
    require(size > 0, "empty learner")
    return digest.hexdigest()


def _recipe(recipe):
    """Use the running server's effective PPO settings, even for an exact tail."""
    expected = {"epochs": 2, "minibatch": 64, "ppo_clip": 0.2}
    require(type(recipe) is dict and recipe == expected
            and all(type(recipe[k]) is type(v) for k, v in expected.items()),
            "wrong PPO settings")
    return expected


def _decisions(header):
    """One decision may have several rows. Only its first row starts a group."""
    net8 = header["op"] == "net8_train"
    require(net8 or header["op"] == "train", "unknown training request")
    count = header["groups" if net8 else "batch"]
    require(type(count) is int and count > 0, "bad decision count")
    groups = 0
    for row in header["rows"]:
        first = row["first"]
        if net8:
            require(type(first) is bool, "net-8 needs boolean first flags")
        else:
            require(type(first) in (float, int) and first in (0, 1), "bad entity first flag")
        groups += int(first)
        require(groups > 0, "unbound continuation row")
        if net8:
            require(type(row["group"]) is int and row["group"] == groups - 1, "wrong group")
    require(groups == count, "wrong decision count")
    return groups


def _next_step(header, previous):
    """Neither server joins epoch tails."""
    require(type(previous) is int and previous >= 0 and previous % 2 == 0, "bad previous Adam step")
    groups = _decisions(header)
    return previous + 2 * ((groups + 63) // 64)


def minibatches(training_seed, block, header, *, recipe):
    """Yield the decision indices consumed by each PPO step on either server."""
    import torch

    _recipe(recipe)
    seeds = shuffle_seeds(training_seed, block)
    count = _decisions(header)
    if header["op"] == "net8_train":
        require(type(header["step"]) is int and header["step"] == block - 1, "wrong net-8 block")
    for seed in seeds:
        generator = torch.Generator(device="cpu").manual_seed(seed)
        order = torch.randperm(count, generator=generator, device="cpu")
        for chunk in order.split(recipe["minibatch"]):
            yield chunk.tolist()


def _rng_digest(rng):
    return sha256(canonical(rng).encode()).hexdigest()


def bind_optimizer(training_seed, block, header, consumed, progress, *, stream=None):
    """Bind the exact lists used for optimizer steps to a verified publication.

    Retain the indices as each batch is consumed. Regenerate on private CPU
    generators so validation cannot advance a learner's dropout stream.
    """
    expected = minibatches(training_seed, block, header, recipe=progress["recipe"])
    digest = sha256()
    for actual, planned in zip(consumed, expected, strict=True):
        require(type(actual) is list and actual == planned and all(type(i) is int for i in actual),
                "consumed minibatch differs from paired schedule")
        digest.update(pack(f"<{len(actual)}Q", *actual))
    item = {"decisions": _decisions(header), "adam_step": progress["adam_step"],
            "shuffle_seeds": shuffle_seeds(training_seed, block), "orders_sha256": digest.hexdigest()}
    if header["op"] == "train":
        require(stream is not None and stream["training_seed"] == training_seed
                and stream["block"] == block and stream["dropout_seed"] == dropout_seed(training_seed),
                "wrong entity update stream")
        item.update(dropout_seed=stream["dropout_seed"], rng_before_sha256=stream["rng_before_sha256"],
                    rng_after_sha256=_rng_digest(progress["rng"]))
        require(item["rng_before_sha256"] != item["rng_after_sha256"], "unused entity stream")
    else:
        require(stream is None and progress["block"] == block, "wrong net-8 publication")
    return {**progress, "optimizer": item}


def _net8_key(raw, parameter_count):
    # The wire image has three little-endian f32 arrays in native parameter
    # order. The server keys its count by the first array alone.
    require(type(parameter_count) is int and parameter_count > 0
            and len(raw) == 12 * parameter_count, "bad net-8 update length")
    return sha256(memoryview(raw)[:4 * parameter_count]).hexdigest()


def net8_progress(header, raw, parameter_count, adam_steps, previous, *, recipe):
    """Check the update *before* the native runner discards its scratch image."""
    block = header["step"]
    require(header["op"] == "net8_train" and type(block) is int and block >= 0, "bad net-8 block")
    step = _next_step(header, previous)
    require((block == 0) == (previous == 0) and previous >= 2 * block, "wrong block counter")
    key = _net8_key(raw, parameter_count)
    require(type(adam_steps.get(key)) is int and adam_steps[key] == step,
            "missing or wrong net-8 optimizer count")
    return {"recipe": _recipe(recipe), "block": block + 1, "adam_step": step, "parameters_sha256": key,
            "state_sha256": sha256(raw).hexdigest()}


def net8_steps(saved, block, raw, parameter_count, *, recipe):
    """Rebuild one server mapping from a verified publication and restored arrays."""
    _recipe(recipe)
    _recipe(saved["recipe"])
    key = _net8_key(raw, parameter_count)
    step = saved["adam_step"]
    require(type(block) is int and type(saved["block"]) is int and block == saved["block"] > 0
            and type(step) is int and step >= 2 * block and step % 2 == 0, "bad saved counters")
    require(key == saved["parameters_sha256"] and sha256(raw).hexdigest() == saved["state_sha256"],
            "restored net-8 parameters or moments differ")
    return {key: step}


def _generators(learner_device, cpu, cuda):
    require(str(cpu.device) == "cpu", "expected the CPU generator")
    device = str(learner_device)
    if device == "cpu":
        require(cuda is None, "unexpected CUDA generator for CPU learner")
        return (cpu,)
    require(re.fullmatch(r"cuda:(0|[1-9][0-9]*)", device) and cuda is not None
            and str(cuda.device) == device, "expected the learner CUDA generator")
    return cpu, cuda


def _capture(generators):
    return {str(g.device): bytes(g.get_state().tolist()).hex() for g in generators}


def entity_progress(header, reply, container, previous, *, recipe, learner_device, cpu, cuda=None):
    """Capture the learner stream after the update, before any other model load."""
    require(header["op"] == "train" and container.startswith(b"MTGMZ1\0\0")
            and reply["state"] == sha256(container).hexdigest(), "wrong entity container")
    step = _next_step(header, previous)
    require(type(reply["adam_step"]) is int and reply["adam_step"] == step,
            "wrong entity optimizer count")
    return {"recipe": _recipe(recipe), "state_sha256": reply["state"], "adam_step": step,
            "rng": _capture(_generators(learner_device, cpu, cuda))}


@contextmanager
def entity_stream(saved, container, held_step, *, recipe, learner_device, cpu, cuda=None):
    """After loading all models, isolate one update from process-global RNG use.

    Capture the successor with entity_progress *inside* this context. On error,
    discard the partially updated model. Reload the last committed publication.
    """
    _recipe(recipe)
    _recipe(saved["recipe"])
    require(type(held_step) is int and type(saved["adam_step"]) is int
            and held_step == saved["adam_step"] > 0 and held_step % 2 == 0
            and sha256(container).hexdigest() == saved["state_sha256"], "wrong entity state")
    generators = _generators(learner_device, cpu, cuda)
    require(set(saved["rng"]) == {str(g.device) for g in generators}, "generator set differs")
    previous = [g.get_state() for g in generators]
    incoming = []
    for g, state in zip(generators, previous, strict=True):
        raw = bytes.fromhex(saved["rng"][str(g.device)])
        require(len(raw) == state.numel(), "wrong generator state length")
        incoming.append(state.new_tensor(list(raw)))
    try:
        for g, state in zip(generators, incoming, strict=True):
            g.set_state(state)
        yield
    finally:
        for g, state in zip(generators, previous, strict=True):
            g.set_state(state)


@contextmanager
def paired_entity_stream(training_seed, block, saved, container, held_step, *,
                         recipe, learner_device, cpu, cuda=None):
    """Initialize once, then continue the committed stream after all model loads."""
    _recipe(recipe)
    generators = _generators(learner_device, cpu, cuda)
    shuffle_seeds(training_seed, block)  # Check the scheduled block before touching either stream.
    seed = dropout_seed(training_seed)
    stream = {"training_seed": training_seed, "block": block, "dropout_seed": seed}
    if block == 1:
        require(saved is None and type(held_step) is int and held_step == 0
                and container.startswith(b"MTGMZ1\0\0"), "expected a fresh entity learner")
        previous = [g.get_state() for g in generators]
        try:
            for g in generators:
                g.manual_seed(seed)
            yield {**stream, "rng_before_sha256": _rng_digest(_capture(generators))}
        finally:
            for g, state in zip(generators, previous, strict=True):
                g.set_state(state)
    else:
        require(saved is not None, "missing entity predecessor")
        item = saved["optimizer"]
        require(item["shuffle_seeds"] == shuffle_seeds(training_seed, block - 1)
                and item["dropout_seed"] == seed and item["adam_step"] == held_step
                and item["rng_after_sha256"] == _rng_digest(saved["rng"]), "wrong entity predecessor")
        with entity_stream(saved, container, held_step, recipe=recipe, learner_device=learner_device,
                           cpu=cpu, cuda=cuda):
            yield {**stream, "rng_before_sha256": _rng_digest(_capture(generators))}
