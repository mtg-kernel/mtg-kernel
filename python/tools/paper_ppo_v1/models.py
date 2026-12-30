"""Fresh learners, authenticated reference policies and the two Adam layouts.

The caller owns an exclusive process. Loading an opponent must never advance
the learner's dropout stream. Only a successful whole update is publishable.
"""

from hashlib import sha256
import io
import json

import numpy as np
import torch

from mtg_kernel_rl.determinism import derive_model_init_seed
from mtg_kernel_rl.model import INITIALIZER_TRAINER_SEEDED_V1
import paper_paired_ppo_v1 as study
import paper_ppo_recovery_v1 as recovery
from paper_paired_ppo_v1 import require
from . import entities, net8

RECIPE = dict(epochs=2, minibatch=64, ppo_clip=0.2)
MAGIC = b"MTGMZ1\0\0"
PARAMETERS = 1_230_994
MOMENTS = ("exp_avg", "exp_avg_sq")


def digest(data):
    return sha256(data).hexdigest()


def _adam(net):
    return torch.optim.Adam(net.parameters(), lr=0.0001, betas=(0.9, 0.999), eps=1e-8)


def _flat_net(seed, device):
    with torch.random.fork_rng(devices=[]):
        net = net8.Net8(initializer=INITIALIZER_TRAINER_SEEDED_V1,
                        initializer_seed=derive_model_init_seed(seed))
    require(sum(p.numel() for p in net.parameters()) == PARAMETERS, "net-8 parameter layout changed")
    return net.to(device)


def _check_finite(tensors):
    require(bool(torch.stack([t.detach().isfinite().all() for t in tensors]).all()),
            "non-finite model or optimizer")


class Policy:
    def __init__(self, arm, device):
        self.arm = arm
        self.device = torch.device(device)
        require(str(self.device) == "cpu" or (self.device.type == "cuda" and self.device.index is not None),
                "use cpu or an explicit CUDA ordinal")

    def predict(self, states):
        if self.arm == "entities":
            return self.entity.predict(states)
        batch = net8.pack(states, self.device)
        logits, value = self.net.forward_batch(batch)
        return [logits[a:b] for a, b in batch.ranges], value

    @torch.no_grad()
    def score(self, states):
        require(not self.net.training, "collection requires frozen evaluation mode")
        parts, values = self.predict(states)
        packed = torch.cat([values.view(-1), *parts]).float().cpu()
        # The net-8 learner and reference opponents use a linear value head.
        # Preserve its raw baseline for GAE. Only the entity head uses tanh.
        require(len(parts) == len(states) == values.numel() and packed.isfinite().all()
                and (self.arm == "net8" or (packed[:len(parts)].abs() <= 1).all()),
                "invalid policy output")
        scores = []
        offset = len(parts)
        for value, logits in zip(packed[:offset].tolist(), parts, strict=True):
            end = offset + logits.numel()
            scores.append({"value": value, "logits": packed[offset:end].tolist()})
            offset = end
        return scores


class Opponent(Policy):
    """Read only the v34 rebound bytes already registered by the offline check."""

    def __init__(self, name, checkpoint, device):
        super().__init__("net8", device)
        require(name in study.OPPONENTS and digest(checkpoint) == study.REBOUND[name],
                "wrong opponent checkpoint bytes")
        self.name = name
        self.source = {"checkpoint": {"sha256": digest(checkpoint)}}
        with torch.random.fork_rng(devices=[]):
            self.net = net8.Net8()
        parts = []
        for (name, parameter), row in zip(self.net.named_parameters(),
                                          json.loads(checkpoint)["parameters"], strict=True):
            require(row["name"] == name and row["shape"] == list(parameter.shape)
                    and len(row["values"]) == parameter.numel(), "opponent tensor layout")
            parts.append(np.asarray(row["values"], "<u4").view("<f4"))
        self.net.load_flat(torch.from_numpy(np.concatenate(parts)))
        _check_finite(self.net.parameters())
        self.net.to(device).eval().requires_grad_(False)


class Learner(Policy):
    def __init__(self, arm, seed, device):
        super().__init__(arm, device)
        require(arm in study.ARMS and type(seed) is int and seed in study.TRAINING_SEEDS,
                "unknown learner")
        self.seed = seed
        self.step = self.block = 0
        self.saved = None
        self.container = MAGIC if arm == "entities" else b""
        if arm == "entities":
            self.entity = entities.MageZeroNet(self.device, seed)
            self.net = self.entity.net
            self.start = recovery.check_entity_start(seed, self.entity)
        else:
            self.net = _flat_net(seed, self.device)
            self.start = {"initial_parameters_sha256": recovery.initial_parameters_sha256(self.net)}
            self.anchor = self.net.scorer[2].bias.item()
        self.start.update(arm=arm, training_seed=seed, initialization_seed=seed)
        self.net.eval()
        self.opt = _adam(self.net)

    def confirm_start(self, regenerated):
        """Compare the bytes actually held for inference against a separate regeneration."""
        actual = recovery.initial_parameters_sha256(self.net)
        require(self.block == self.step == 0 and actual == self.start["initial_parameters_sha256"]
                and actual == regenerated and actual not in study.FIXED_NET8_DIGESTS,
                "seeded start differs")
        self.start["regenerated_parameters_sha256"] = regenerated

    def generators(self):
        gpu = torch.cuda.default_generators[self.device.index] if self.device.type == "cuda" else None
        return dict(learner_device=self.device, cpu=torch.default_generator, cuda=gpu)

    def grow(self, states):
        """Keep Adam's per-parameter step and pad new vocabulary rows with zero moments."""
        old = {name: self.opt.state.get(p) for name, p in self.net.named_parameters()}
        with torch.random.fork_rng(devices=[]):
            if not self.entity.count(states):
                return
        self.opt = _adam(self.net)
        for name, parameter in self.net.named_parameters():
            prior = old[name]
            if prior is not None:
                state = {"step": prior["step"]}
                for key in MOMENTS:
                    state[key] = torch.zeros_like(parameter)
                    state[key][:len(prior[key])] = prior[key]
                self.opt.state[parameter] = state

    def apply(self, loss):
        self.opt.zero_grad(set_to_none=True)
        loss.backward()
        if self.arm == "net8":
            # Rust Adam is dense even for an unused encoder. The additive
            # policy bias is a fixed gauge with two zero moments.
            for p in self.net.parameters():
                if p.grad is None:
                    p.grad = torch.zeros_like(p)
            bias = self.net.scorer[2].bias
            bias.grad.zero_()
        self.opt.step()
        if self.arm == "net8":
            with torch.no_grad():
                bias.fill_(self.anchor)
                for key in MOMENTS:
                    self.opt.state[bias][key].zero_()
        self.step += 1

    def _net8_image(self):
        chunks = [self.net.flat()]
        for key in MOMENTS:
            chunks.append(torch.cat([self.opt.state[p][key].reshape(-1) for p in self.net.parameters()]))
        require(all(float(self.opt.state[p]["step"]) == self.step for p in self.net.parameters()),
                "different net-8 Adam counters")
        return torch.cat(chunks).detach().cpu().numpy().astype("<f4", copy=False).tobytes()

    def checkpoint(self, header, consumed, previous_step, stream):
        _check_finite([*self.net.parameters(), *(v[k] for v in self.opt.state.values() for k in MOMENTS)])
        if self.arm == "entities":
            buf = io.BytesIO()
            torch.save(dict(net=self.entity.state_dict(), adam=self.opt.state_dict(), step=self.step), buf)
            container = MAGIC + buf.getvalue()
            reply = {"state": digest(container), "adam_step": self.step}
            progress = recovery.entity_progress(header, reply, container, previous_step,
                                                recipe=RECIPE, **self.generators())
        else:
            container = self._net8_image()
            counts = {recovery.initial_parameters_sha256(self.net): self.step}
            progress = recovery.net8_progress(header, container, PARAMETERS, counts, previous_step, recipe=RECIPE)
        self.saved = recovery.bind_optimizer(self.seed, self.block + 1, header, consumed, progress, stream=stream)
        self.block += 1
        self.container = container
        self.net.eval()

    def restore(self, block, saved, container):
        require(self.step == 0 and 1 <= block <= study.BLOCKS and saved["state_sha256"] == digest(container)
                and saved["optimizer"]["shuffle_seeds"] == study.shuffle_seeds(self.seed, block)
                and saved["optimizer"]["adam_step"] == saved["adam_step"]
                and saved["recipe"] == RECIPE, "wrong optimizer publication")
        if self.arm == "entities":
            require(container.startswith(MAGIC), "wrong entity state")
            state = torch.load(io.BytesIO(container[len(MAGIC):]), weights_only=True, map_location="cpu")
            self.entity.load_state_dict(state["net"])
            self.opt = _adam(self.net)
            self.opt.load_state_dict(state["adam"])
            self.step = state["step"]
            with recovery.entity_stream(saved, container, self.step, recipe=RECIPE, **self.generators()):
                pass
        else:
            counts = recovery.net8_steps(saved, block, container, PARAMETERS, recipe=RECIPE)
            self.step = counts[saved["parameters_sha256"]]
            values, mean, square = torch.from_numpy(np.frombuffer(container, "<f4").copy()).view(3, -1)
            self.net.load_flat(values)
            offset = 0
            for p in self.net.parameters():
                end = offset + p.numel()
                self.opt.state[p] = dict(step=torch.tensor(float(self.step)),
                                         exp_avg=mean[offset:end].view_as(p).to(self.device),
                                         exp_avg_sq=square[offset:end].view_as(p).to(self.device))
                offset = end
            bias = self.net.scorer[2].bias
            require(bias.item() == self.anchor and all(self.opt.state[bias][k].item() == 0 for k in MOMENTS),
                    "wrong net-8 bias or moments")
        self.saved, self.block, self.container = saved, block, container
        self.net.eval()
