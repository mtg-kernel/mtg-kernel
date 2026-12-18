"""One synchronized update or one development half, for a separately supervised caller.

The operator supplies authenticated paths and the study manifest identifier.
This library does not allocate hardware, choose a split, retry a game or start a campaign.
"""

from dataclasses import dataclass
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys

import torch

import paper_paired_ppo_v1 as study
from paper_paired_ppo_v1 import canonical, require
from .collect import collect
from .models import Learner, Opponent
from .protocol import Schedule, SCHEMA
from . import store
from .update import update


def checked_start(arm, seed, device):
    """Regenerate in a clean CPU process so verification cannot disturb a learner."""
    python = study.ROOT / "python"
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, (python, python / "tools"))))
    result = subprocess.run([sys.executable, "-B", "-m", "paper_ppo_v1.initialization", arm, str(seed)],
                            env=env, stdout=subprocess.PIPE, check=True, timeout=180)
    comparison = json.loads(result.stdout)
    require(comparison["arm"] == arm and comparison["training_seed"] == seed, "wrong verifier response")
    model = Learner(arm, seed, device)
    model.confirm_start(comparison["parameters"])
    return model.start


def _code_identity():
    root = Path(__file__).parent
    sources = list(root.glob("*.py")) + [root.parent / name for name in (
        "paper_paired_ppo_v1.py", "paper_ppo_episodes_v1.py", "paper_ppo_recovery_v1.py",
        "paper_ppo_bindings_v1.py", "environment_randomization_v2_reference.py", "nine_deck_baseline_v1.py",
        "phase1_breadth_v1/catalog_v1.py")]
    sources.extend(study.ROOT / "python/mtg_kernel_rl" / name for name in (
        "model.py", "determinism.py", "features_v7.py", "features.py", "common_model_snapshot_v1.py",
        "entity_graph_v1.py", "phase1_fresh_initialization_v1.py", "features_v6.py", "checkpoint.py"))
    rows = [(p.relative_to(study.ROOT).as_posix(), store.file_digest(p)) for p in sorted(sources)]
    return sha256(canonical(rows).encode()).hexdigest()


@dataclass(frozen=True)
class Run:
    """One approved arm/seed identity. The caller owns timing and the immutable ledger."""

    binary: store.Pin
    manifest_sha256: str
    start: dict
    width: int
    device: str
    tensor_bytes: int

    def _identity(self):
        study.check_hash(self.manifest_sha256)
        require(type(self.width) is int and 1 <= self.width <= 256
                and type(self.tensor_bytes) is int and self.tensor_bytes > 0, "invalid collection bounds")
        self.binary.checked()
        return dict(schema=SCHEMA, start=self.start, manifest_sha256=self.manifest_sha256,
                    binary_sha256=self.binary.sha256, trainer_sha256=_code_identity(),
                    torch=str(torch.__version__), device=self.device, width=self.width,
                    tensor_bytes=self.tensor_bytes)

    def _load(self, identity, index, pin):
        arm, seed = self.start["arm"], self.start["training_seed"]
        model = Learner(arm, seed, self.device)
        model.confirm_start(self.start["regenerated_parameters_sha256"])
        require(model.start == self.start, "fresh parameters or seed changed")
        if index == 0:
            require(pin is None, "unexpected predecessor")
            return model, self.start["initial_parameters_sha256"], None
        require(isinstance(pin, store.Pin), "missing predecessor")
        record, container = store.restore(pin)
        require(record["identity"] == identity and record["block"] == index
                and record["games"] == index * study.GAMES, "wrong publication or block")
        model.restore(index, record["progress"], container)
        return model, pin.sha256, record["current"]

    def block(self, number, *, current, previous, g115, output, replay=None, progress=None):
        """Read endpoints b-1 and max(0,b-2). None denotes the verified fresh learner.

        Pass a pinned prior result as replay to check it without writing anything.
        On an error discard the in-process objects and retain the previous endpoint.
        """
        seed, arm = self.start["training_seed"], self.start["arm"]
        require(type(number) is int and 1 <= number <= study.BLOCKS, "unknown training block")
        require((output is None) == (replay is not None), "choose publication or replay")
        identity = self._identity()
        model, now, parent = self._load(identity, number - 1, current)
        prior, before, _ = self._load(identity, max(0, number - 2), previous)
        require(before == (now if number == 1 else parent), "previous-block opponent is off-chain")
        fixed = Opponent("g115", Path(g115).read_bytes(), self.device)
        sources = {(seed, arm, number - 1): {"sha256": now},
                   (seed, arm, max(0, number - 2)): {"sha256": before}}
        plan = Schedule.training(arm, seed, number, sources, fixed.source, self.width)
        policies = {"current": model, "previous": prior, "g115": fixed}
        if progress is not None:
            progress("collect")
        result = collect(self.binary.path, plan, policies, self.tensor_bytes, progress)
        require(len(result.games) == study.GAMES, "incomplete synchronized update")
        # The learner is unchanged through the last action, including any
        # current-policy opponent decisions. Only its designated seat trains.
        del policies, fixed, prior
        if progress is not None:
            progress("update", completed=len(result.games), decisions=len(result.decisions),
                     policy_steps=sum(result.roles.values()))
        update(model, result.decisions)
        if progress is not None:
            progress("publish")
        require(model.block == number and identity == self._identity(), "trainer changed during the block")
        record = dict(identity=identity, current=now, previous=before, g115=study.REBOUND["g115"],
                      block=number, games=number * study.GAMES, schedule_sha256=plan.config["schedule_sha256"],
                      transcript_sha256=result.transcript_sha256, role_steps=result.roles,
                      receipts=result.games, progress=model.saved)
        if replay is None:
            pin = store.publish(output, record, model.container)
        else:
            expected, payload = store.restore(replay)
            require(record == expected and model.container == payload, "block replay differs")
            pin = replay
        # The supervisor adds elapsed_ms only after the publication is durable.
        return dict(checkpoint=pin.sha256, optimizer=model.saved["optimizer"],
                    block=number, games=number * study.GAMES)

    def development(self, block, endpoint, name, opponent, opponent_sha256, seat):
        """Produce the raw 972 records for a single development seat. Never update or select a model."""
        require(type(block) is int and 1 <= block <= study.BLOCKS, "unknown development endpoint")
        study.check_hash(opponent_sha256)
        identity = self._identity()
        model, digest, _ = self._load(identity, block, endpoint)
        fixed = Opponent(name, Path(opponent).read_bytes(), self.device)
        plan = Schedule.development(model.arm, name, fixed.source, seat, self.width)
        result = collect(self.binary.path, plan, {"current": model, name: fixed}, self.tensor_bytes)
        require(not result.decisions and identity == self._identity(), "invalid development result")
        games = []
        for entry, game in zip(plan.entries, result.games, strict=True):
            opening = entry.opening
            games.append(dict(learner_deck=entry.decks[seat], opponent_deck=entry.decks[1 - seat],
                              deal_seed=opening["deal_seed"], seat=f"p{seat}",
                              starting_player=f"p{opening['starting_player']}", deal_sha256=opening["deal_sha256"],
                              checkpoint_sha256=digest, opponent_sha256=opponent_sha256,
                              opponent_checkpoint_sha256=study.REBOUND[name], ending="natural",
                              outcome={-1: "loss", 0: "draw", 1: "win"}[game["reward"]]))
        return dict(games=games, transcript_sha256=result.transcript_sha256, role_steps=result.roles)
