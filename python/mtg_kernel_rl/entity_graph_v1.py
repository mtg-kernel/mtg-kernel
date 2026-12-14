"""Ordered legal choices on a direct MageZero graph. No hidden game state.

The wire record's policy_node field is a set in some exporters. It is never
an authority for move order. Callers must keep the live row map separately.
See docs/entity_network_v1.md for the pinned producer and vocabulary contract.
"""
from __future__ import annotations

from dataclasses import dataclass
from enum import IntEnum
from typing import Iterable, Mapping, Sequence


class GraphError(ValueError):
    """The producer and the selected graph contract disagree."""


class Kind(IntEnum):
    ROOT = 0
    PLAYER = 1
    STACK_OBJECT = 2
    PERMANENT = 3
    CARD = 4
    ABILITY = 5
    LEAF = 6


class Action(IntEnum):
    PRIORITY = 0
    CHOOSE_NUM = 1
    CHOOSE_TARGET = 3
    MAKE_CHOICE = 4
    CHOOSE_USE = 5


def feature_id(name: str) -> int:
    """XMage feature hash v2, including Java's signed Long.MIN_VALUE case."""
    data = name.encode("utf-8")
    mask = (1 << 64) - 1
    prime = 0x9E3779B185EBCA87

    def mix(word: int) -> int:
        for shift, factor in ((30, 0xBF58476D1CE4E5B9), (27, 0x94D049BB133111EB)):
            word = ((word ^ (word >> shift)) * factor) & mask
        return word ^ (word >> 31)

    digest = mix(prime ^ (len(data) * prime & mask))
    for start in range(0, len(data) + 1, 8):
        block = data[start:start + 8]
        digest ^= mix(int.from_bytes(block, "little"))
        if len(block) == 8:
            rotated = (digest << 27) | (digest >> 37)
            digest = (rotated * prime + 0x165667B19E3779F9) & mask
    for factor in (0xFF51AFD7ED558CCD, 0xC4CEB9FE1A85EC53):
        digest = ((digest ^ (digest >> 33)) * factor) & mask
    digest ^= digest >> 33
    modulus = (1 << 31) - 1
    if digest == 1 << 63:
        return -(digest % modulus)
    return min(digest, (1 << 64) - digest) % modulus


TYPE_IDS = {0: Kind.ROOT, **{feature_id(k.name): k for k in Kind if k not in (Kind.ROOT, Kind.LEAF)}}
DECIDER = feature_id("IsDecisionPlayer")


def _ints(values: Sequence[int], name: str) -> tuple[int, ...]:
    if not isinstance(values, (tuple, list)) or any(
            type(v) is not int or not -(1 << 31) <= v < (1 << 31) for v in values):
        raise GraphError(f"{name} must contain signed 32-bit integers")
    return tuple(values)


def legal_rows(action: Action, recorded: Sequence[int], live: Sequence[int], size: int) -> tuple[int, ...]:
    """Return node indices (binary logit columns for CHOOSE_USE) in live order."""
    stored = _ints(recorded, "policy_node")
    order = _ints(live, "live action mapping")
    if action == Action.CHOOSE_USE:
        if stored or sorted(order) != [0, 1]:
            raise GraphError("binary requires both false/true columns and no candidate nodes")
    elif (not order or len(set(stored)) != len(stored) or sorted(stored) != sorted(order)
          or any(i < 0 or i >= size for i in order)):
        raise GraphError("live actions must be a bijection onto the recorded candidate nodes")
    return order


@dataclass(frozen=True)
class Graph:
    """A single decision. All indices are local to this graph, never arena ids."""

    action: Action
    ids: tuple[int, ...]
    values: tuple[int, ...]
    edges: tuple[tuple[int, int, int], ...]  # reader, read, label
    rows: tuple[int, ...]
    players: tuple[int, int]  # decision player first
    kinds: tuple[Kind, ...]

    @classmethod
    def read(cls, record: Mapping, *, live_rows: Sequence[int]) -> Graph:
        try:
            raw_action = record["action_type"]
            ids, values, parents, children, labels, candidates = (
                _ints(record[key], key) for key in
                ("indices", "values", "edge_parent", "edge_child", "edge_label", "policy_node")
            )
        except KeyError as error:
            raise GraphError(f"missing graph field {error}") from error
        if type(raw_action) is not int:
            raise GraphError(f"unsupported decision type {raw_action}")
        try:
            action = Action(raw_action)
        except ValueError as error:
            raise GraphError(f"unsupported decision type {raw_action}") from error
        if len(values) != len(ids) or len(parents) != len(children) or len(parents) != len(labels):
            raise GraphError("inconsistent node or edge columns")
        kinds = tuple(TYPE_IDS.get(i, Kind.LEAF) for i in ids)
        players = [i for i, k in enumerate(kinds) if k == Kind.PLAYER]
        if kinds.count(Kind.ROOT) != 1 or len(players) != 2:
            raise GraphError("expected one root and two players")
        if any(value for value, kind in zip(values, kinds) if kind != Kind.LEAF):
            raise GraphError("only leaves carry scalar values")
        edges = tuple(zip(parents, children, labels, strict=True))
        seen = set()
        owners = []
        for reader, child, _ in edges:
            if not (0 <= reader < len(ids) and 0 <= child < len(ids)):
                raise GraphError("edge outside this graph")
            if kinds[reader] == Kind.LEAF:
                raise GraphError("leaf with outgoing edges, expected a direct entity graph")
            if (reader, child) in seen:
                raise GraphError("expected at most one label per entity-to-node edge")
            seen.add((reader, child))
            if ids[child] == DECIDER:
                owners.append(reader)
        if len(owners) != 1 or owners[0] not in players:
            raise GraphError("exactly one player must have IsDecisionPlayer")
        own = owners[0]
        rows = legal_rows(action, candidates, live_rows, len(ids))
        if action != Action.CHOOSE_USE:
            for i in rows:
                if kinds[i] in (Kind.ROOT, Kind.LEAF):
                    raise GraphError("policy row is not an actionable entity")
                if action != Action.CHOOSE_TARGET and kinds[i] != Kind.ABILITY:
                    raise GraphError("priority and choice rows must map to abilities")
        players.remove(own)
        return cls(action, ids, values, edges, rows, (own, players[0]), kinds)


@dataclass(frozen=True)
class Vocabulary:
    """The two ordered ID lists belong to the checkpoint. Never guess their order."""

    leaves: tuple[int, ...]
    labels: tuple[int, ...]

    def __post_init__(self):
        for name in ("leaves", "labels"):
            ids = _ints(getattr(self, name), name)
            if len(set(ids)) != len(ids):
                raise GraphError(f"duplicate {name} vocabulary entry")
            object.__setattr__(self, name, ids)
        if DECIDER not in self.leaves or TYPE_IDS.keys() & set(self.leaves):
            raise GraphError("leaf vocabulary must include IsDecisionPlayer and no entity types")

    @classmethod
    def from_graphs(cls, graphs: Iterable[Graph], *, min_states: int) -> Vocabulary:
        """Build a new vocabulary only from an explicitly chosen training corpus."""
        from collections import Counter

        if type(min_states) is not int or min_states < 1:
            raise GraphError("min_states must be a positive integer")
        features, labels = Counter(), Counter()
        for g in graphs:
            features.update({i for i, kind in zip(g.ids, g.kinds) if kind == Kind.LEAF})
            labels.update({label for _, _, label in g.edges})
        return cls(tuple(sorted(i for i, n in features.items() if n >= min_states)),
                   tuple(sorted(i for i, n in labels.items() if n >= min_states)))
