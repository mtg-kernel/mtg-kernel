"""In-process restart helpers for the RL 06 two-pass PPO servers.

Call inside the trusted trainer while it exclusively owns the update. These
helpers have no launcher, file I/O, checkpoint deserializer or device selection.
Store the returned metadata with the corresponding native checkpoint.
"""

from contextlib import contextmanager
from hashlib import sha256
import re

from paper_paired_ppo_v1 import require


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


def _next_step(header, previous):
    """Count whole physical decisions. Neither server joins epoch tails."""
    require(type(previous) is int and previous >= 0 and previous % 2 == 0, "bad previous Adam step")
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
    return previous + 2 * ((groups + 63) // 64)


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


def entity_progress(header, reply, container, previous, *, recipe, learner_device, cpu, cuda=None):
    """Capture the learner stream after the update, before any other model load."""
    require(header["op"] == "train" and container.startswith(b"MTGMZ1\0\0")
            and reply["state"] == sha256(container).hexdigest(), "wrong entity container")
    step = _next_step(header, previous)
    require(type(reply["adam_step"]) is int and reply["adam_step"] == step,
            "wrong entity optimizer count")
    return {"recipe": _recipe(recipe), "state_sha256": reply["state"], "adam_step": step,
            "rng": {str(g.device): bytes(g.get_state().tolist()).hex()
                    for g in _generators(learner_device, cpu, cuda)}}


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
