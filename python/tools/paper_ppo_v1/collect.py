"""Bind private native collection to the policy for each acting seat, one round at a time."""

from collections import defaultdict
from dataclasses import dataclass, field
from hashlib import sha256
import math
from pathlib import Path
import subprocess

import numpy as np

from paper_paired_ppo_v1 import require
from . import protocol
from .net8 import WIDTHS
from .revealed import canonicalize
from .retained import Store
from .update import Decision, Pick


def _in_range(array, n):
    return not len(array) or (array.min() >= 0 and array.max() < n)


def decode(row, arrays):
    """Validate indices *before* offsetting them into another player's batch."""
    if row["head"] is not None:
        fields = {key: np.frombuffer(value, "<i4") for key, value in arrays.items()}
        n = len(fields["ids"])
        columns = fields["candidates"]
        require(n == len(fields["values"]) > 0 and len(columns) == row["actions"]
                and len(fields["edge_child"]) == len(fields["edge_parent"]) == len(fields["edge_label"])
                and _in_range(fields["edge_parent"], n) and _in_range(fields["edge_child"], n)
                and _in_range(columns, 2 if row["head"] == 5 else n), "invalid graph references")
        return canonicalize(dict(fields, head=row["head"]))
    fields = {name: np.frombuffer(arrays[name], "<f4").reshape(-1, width) for name, width in WIDTHS.items()}
    fields.update({name: np.frombuffer(arrays[name], "<i8") for name in protocol.INTS})
    n = len(fields["object_features"])
    require(len(fields["state"]) == 1 and len(fields["action_features"]) == row["actions"]
            and n == len(fields["object_card_ids"]) == len(fields["object_groups"])
            and _in_range(fields["object_card_ids"], 65537) and _in_range(fields["object_groups"], 20)
            and len(fields["edge_features"]) == len(fields["edge_source_indices"]) == len(fields["edge_target_indices"])
            and _in_range(fields["edge_source_indices"], n) and _in_range(fields["edge_target_indices"], n)
            and len(fields["action_ref_features"]) == len(fields["action_ref_node_indices"])
            == len(fields["action_ref_action_indices"]) and _in_range(fields["action_ref_node_indices"], n)
            and _in_range(fields["action_ref_action_indices"], row["actions"]), "invalid flat references")
    return fields


@dataclass
class _Game:
    steps: list[int] = field(default_factory=lambda: [0, 0])
    groups: list[int] = field(default_factory=lambda: [0, 0])
    actor: int | None = None
    substep: int = 0
    count: int = 0
    picks: list[list[Pick]] = field(default_factory=list)

    def observe(self, row):
        actor = row["actor"]
        require(all(type(row[k]) is int for k in ("physical", "step", "substep", "count"))
                and row["physical"] == sum(self.groups) and row["step"] == sum(self.steps)
                and row["substep"] == self.substep < row["count"], "wrong physical decision or substep")
        if self.substep == 0:
            self.actor, self.count = actor, row["count"]
        require(self.actor == actor and self.count == row["count"], "changed actor or group length")
        self.steps[actor] += 1
        self.substep += 1
        if self.substep == self.count:
            self.groups[actor] += 1
            self.substep = 0


@dataclass
class Collection:
    games: list[dict]
    decisions: list[Decision]
    transcript_sha256: str
    roles: dict[str, int]


def _finish(plan, games, header, transcript, roles):
    require(header["schedule_sha256"] == plan.config["schedule_sha256"]
            and len(header["games"]) == len(games), "incomplete or changed schedule")
    training = plan.config["job"]["kind"] == "training"
    picks = []
    for game, receipt, entry in zip(games, header["games"], plan.entries, strict=True):
        require(receipt["opening"] == entry.opening, "wrong opening, registration or seat")
        require(game.substep == 0 and sum(game.steps) > 0 and receipt["steps"] == game.steps
                and receipt["decisions"] == game.groups and type(receipt["reward"]) is int
                and receipt["reward"] in (-1, 0, 1), "inconsistent terminal receipt")
        if training:
            require(len(game.picks) == game.groups[entry.opening["learner_seat"]], "learner decision count")
            picks.extend(game.picks)
    targets = header["targets"]
    require(len(targets) == len(picks), "incomplete or unexpected GAE targets")
    decisions = [Decision(group, *target) for group, target in zip(picks, targets, strict=True)]
    return Collection(header["games"], decisions, transcript.hexdigest(), dict(roles))


def _selected(pending, selected):
    require(len(pending) == len(selected), "wrong reply width")
    for (row, game, state, score), action in zip(pending, selected, strict=True):
        require(type(action) is int and 0 <= action < row["actions"], "sample outside the live menu")
        if state is not None:
            # Record the unquantized behavior log-probability of the exact
            # action the native sampler actually took, before vocabulary growth.
            logits = score["logits"]
            maximum = max(logits)
            logp = logits[action] - maximum - math.log(math.fsum(math.exp(x - maximum) for x in logits))
            if row["substep"] == 0:
                game.picks.append([])
            game.picks[-1].append(Pick(state, action, logp))


def exchange(reader, writer, plan, policies, limit, progress=None):
    """Only the selected, actor-visible tensor arrays enter score(). No game metadata."""
    training = plan.config["job"]["kind"] == "training"
    games = [_Game() for _ in plan.entries]
    pending = []
    transcript = sha256()
    roles = defaultdict(int)
    store = Store(limit)
    round_id = started = 0
    active = set()
    writer.write(protocol.framed(plan.config))
    writer.flush()
    while True:
        header, payload, request = protocol.read(reader)
        require(type(header["round"]) is int and header["round"] == round_id, "stale native round")
        transcript.update(bytes.fromhex(request))
        _selected(pending, header["selected"])
        if "games" in header:
            require(not payload and "rows" not in header and started == len(games), "early terminal frame")
            if progress is not None:
                progress("collection", rounds=round_id, completed=started, retained=store.retained,
                         raw=store.raw, policy_steps=sum(roles.values()))
            return _finish(plan, games, header, transcript, roles)

        rows = header["rows"]
        require(0 < len(rows) <= plan.config["width"], "invalid batch width")
        current = [row["game"] for row in rows]
        require(all(type(i) is int and 0 <= i < len(games) for i in current)
                and current == sorted(set(current)), "duplicate or reordered games")
        states, groups, pending = [], defaultdict(list), []
        live = 0
        for i, (row, arrays) in enumerate(zip(rows, protocol.packet_arrays(rows, payload), strict=True)):
            k = row["game"]
            if k >= started:
                require(k == started, "skipped a game")
                started += 1
            else:
                require(k in active, "a completed game returned")
            entry = plan.entries[k]
            protocol.check_menu(entry, row)
            games[k].observe(row)
            states.append(decode(row, arrays))
            groups[row["role"]].append(i)
            roles[row["role"]] += 1
            if training and row["actor"] == entry.opening["learner_seat"]:
                live += sum(map(len, arrays.values())) + 4 * len(arrays)
                store.check(live)
        active = set(current)
        if progress is not None and round_id % 128 == 0:
            progress("collection", rounds=round_id, completed=started - len(active),
                     retained=store.retained, raw=store.raw, policy_steps=sum(roles.values()))
        scores = [None] * len(rows)
        for role, indices in groups.items():
            batch = policies[role].score([states[i] for i in indices])
            for i, score in zip(indices, batch, strict=True):
                require(len(score["logits"]) == rows[i]["actions"], "policy returned wrong live width")
                scores[i] = score
        for row, state, score in zip(rows, states, scores, strict=True):
            k = row["game"]
            keep = training and row["actor"] == plan.entries[k].opening["learner_seat"]
            pending.append((row, games[k], store.keep(state) if keep else None, score))
        store.check(live)
        reply = protocol.framed(dict(request_sha256=request, scores=scores))
        transcript.update(sha256(reply).digest())
        writer.write(reply)
        writer.flush()
        round_id += 1


def collect(executable, plan, policies, limit, progress=None):
    """Exactly one native process. Failed, interrupted or trailing output cannot reach update()."""
    require(type(limit) is int and limit > 0, "missing tensor byte limit")
    with subprocess.Popen([str(Path(executable).resolve(strict=True)), "--paper-ppo-v1"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            result = exchange(proc.stdout, proc.stdin, plan, policies, limit, progress)
            proc.stdin.close()
            require(not proc.stdout.read(1) and proc.wait() == 0, "native collector failed")
            return result
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
