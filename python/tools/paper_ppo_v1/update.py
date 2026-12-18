"""Two PPO passes over one frozen collection, preserving whole physical decisions."""

from contextlib import nullcontext
from dataclasses import dataclass
import math

import torch

import paper_ppo_recovery_v1 as recovery
from paper_paired_ppo_v1 import require
from .models import Learner, RECIPE
from .retained import Packed, materialize


@dataclass(slots=True)
class Pick:
    state: dict | Packed
    selected: int
    log_probability: float


@dataclass(slots=True)
class Decision:
    picks: list[Pick]
    advantage: float
    target: float


def _header(model, decisions):
    n = len(decisions)
    require(n > 0 and all(d.picks and math.isfinite(d.advantage) and math.isfinite(d.target)
                          for d in decisions), "empty or invalid training decisions")
    if model.arm == "net8":
        return dict(op="net8_train", step=model.block, groups=n,
                    rows=[dict(group=i, first=j == 0) for i, d in enumerate(decisions)
                          for j in range(len(d.picks))])
    return dict(op="train", batch=n,
                rows=[dict(first=float(j == 0)) for d in decisions for j in range(len(d.picks))])


def loss(parts, values, decisions):
    """The ratio uses the product of the substep probabilities. Value uses the first row."""
    device = values.device
    picks = [p for d in decisions for p in d.picks]
    require(len(parts) == values.numel() == len(picks)
            and all(0 <= p.selected < part.numel() and math.isfinite(p.log_probability)
                    and p.log_probability <= 0 for p, part in zip(picks, parts, strict=True)),
            "unbound PPO action")
    # Ragged log-softmax over live rows, as in gpu_wire_v1. In particular
    # shared candidates contribute once per action, and singleton rows give 0.
    sizes = torch.tensor([part.numel() for part in parts], device=device)
    segment = torch.repeat_interleave(torch.arange(len(parts), device=device), sizes)
    logits = torch.cat(parts).float()
    maximum = logits.new_full((len(parts),), -torch.inf).scatter_reduce(0, segment, logits, "amax")
    shifted = logits - maximum[segment]
    normalizer = logits.new_zeros(len(parts)).index_add(0, segment, shifted.exp()).log()
    chosen = sizes.cumsum(0) - sizes + torch.tensor([p.selected for p in picks], device=device)
    logp = shifted[chosen] - normalizer
    counts = torch.tensor([len(d.picks) for d in decisions], device=device)
    group = torch.repeat_interleave(torch.arange(len(decisions), device=device), counts)
    behavior = logits.new_tensor([p.log_probability for p in picks])
    joint = lambda x: x.new_zeros(len(decisions)).index_add(0, group, x)
    ratio = (joint(logp) - joint(behavior)).exp()
    advantage = logits.new_tensor([d.advantage for d in decisions])
    clip = RECIPE["ppo_clip"]
    policy = -torch.minimum(ratio * advantage, ratio.clamp(1 - clip, 1 + clip) * advantage)
    targets = logits.new_tensor([d.target for d in decisions])
    value = (values.float()[counts.cumsum(0) - counts] - targets).square()
    result = policy.mean() + 0.5 * value.mean()
    require(bool(result.isfinite() & ratio.isfinite().all()), "non-finite PPO loss")
    return result


def update(model: Learner, decisions: list[Decision]):
    """Internal operation on a disposable learner. On any error, discard the entire instance."""
    block = model.block + 1
    header = _header(model, decisions)
    previous = model.step
    stream = nullcontext()
    if model.arm == "entities":
        # All behavior probabilities were recorded before any admission.
        # Loading models and resizing tables must precede stream restoration.
        model.grow([p.state for d in decisions for p in d.picks])
        stream = recovery.paired_entity_stream(model.seed, block, model.saved, model.container, model.step,
                                               recipe=RECIPE, **model.generators())
    consumed = []
    with stream as binding:
        model.net.train()
        for indices in recovery.minibatches(model.seed, block, header, recipe=RECIPE):
            batch = [decisions[i] for i in indices]
            states = materialize([p.state for decision in batch for p in decision.picks])
            parts, values = model.predict(states)
            model.apply(loss(parts, values, batch))
            del states
            consumed.append(indices)
        model.checkpoint(header, consumed, previous, binding)
