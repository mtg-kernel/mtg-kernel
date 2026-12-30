# Adapted from WillWroble/MageZero ee6876b0ecf6c48fc0eb9dd96b140430613c840d.
# Copyright (c) 2025 Will Wroble. MIT, see docs/licenses/magezero.txt.
"""The live subset of vocab.py and dataset.py. Keep full-width graph indices."""
from __future__ import annotations

from typing import Iterable, Optional

import numpy as np
import torch

VOCAB_FORMAT_VERSION = 2

# How XMage turned a feature into the id stored in the data. A vocab's rows are only meaningful
# under the encoding they were built with, so this travels in the checkpoint and is checked on load.
# Version 2: graph encoder, ids are leaf names and edge labels (version 1 hashed flat feature paths).
HASH_ALGORITHM = "xmage_feature_hash"
HASH_VERSION = 2

# Keyed generator for an id's initial embedding row, so the row an id starts from depends only on
# the id and not on when it was first seen.
FEATURE_INIT_KEY = 0x4D5A45524F5F4645415455524553   # "MZERO_FEATURES"

# StateEncoder's hash constants (Java longs, as unsigned 64-bit)
_MASK = (1 << 64) - 1
_GOLDEN = 0x9E3779B185EBCA87
_TABLE_SIZE = 2**31 - 1


def _mix64(z: int) -> int:
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & _MASK
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & _MASK
    return z ^ (z >> 31)


def feature_id(name: str) -> int:
    """The id XMage stores for a leaf name or edge label: StateEncoder.indexFor(hash64(name))."""
    data = name.encode("utf-8")
    h = _mix64(_GOLDEN ^ (len(data) * _GOLDEN & _MASK))
    full = len(data) // 8 * 8
    for i in range(0, full, 8):
        h ^= _mix64(int.from_bytes(data[i:i + 8], "little"))
        h = (((h << 27 | h >> 37) & _MASK) * _GOLDEN + 0x165667B19E3779F9) & _MASK
    h ^= _mix64(int.from_bytes(data[full:], "little"))
    h = ((h ^ (h >> 33)) * 0xFF51AFD7ED558CCD) & _MASK
    h = ((h ^ (h >> 33)) * 0xC4CEB9FE1A85EC53) & _MASK
    h ^= h >> 33
    if h == 1 << 63:  # Long.MIN_VALUE: Java's -h overflows and the remainder keeps the sign
        return -((1 << 63) % _TABLE_SIZE)
    return (h if h < 1 << 63 else (1 << 64) - h) % _TABLE_SIZE


def initial_rows(ids, embedding_dim: int, seed: int = 0) -> np.ndarray:
    """N(0, 1) rows (nn.Embedding's own init) drawn from a per-id stream keyed by seed."""
    ids = np.asarray(ids, dtype=np.int64)
    out = np.empty((len(ids), embedding_dim), dtype=np.float32)
    for i, fid in enumerate(ids):
        rng = np.random.Generator(np.random.Philox(key=FEATURE_INIT_KEY + seed, counter=int(fid)))
        out[i] = rng.standard_normal(embedding_dim, dtype=np.float32)
    return out


class FeatureVocab:
    def __init__(self, ids: Iterable[int] = (), feature_hash_bins: Optional[int] = None,
                 hash_algorithm: str = HASH_ALGORITHM, hash_version: int = HASH_VERSION):
        self.ids = np.asarray(list(ids) if not isinstance(ids, np.ndarray) else ids, dtype=np.int64)
        if len(np.unique(self.ids)) != len(self.ids):
            raise ValueError("feature vocab ids must be unique")
        self.feature_hash_bins = feature_hash_bins
        self.hash_algorithm = hash_algorithm
        self.hash_version = hash_version
        self._index()

    def _index(self) -> None:
        self._order = np.argsort(self.ids, kind="stable")
        self._sorted = self.ids[self._order]

    def __len__(self) -> int:
        return int(self.ids.shape[0])

    def extend(self, ids: Iterable[int]) -> int:
        """Append ids not yet in the vocab (in ascending order) and return how many were added.
        Existing ids keep their rows."""
        ids = np.unique(np.asarray(list(ids) if not isinstance(ids, np.ndarray) else ids, dtype=np.int64))
        new = ids[self.lookup(ids) < 0]
        if len(new):
            self.ids = np.concatenate([self.ids, new])
            self._index()
        return int(len(new))

    def lookup(self, ids) -> np.ndarray:
        """Row for each id, or -1 for ids not in the vocab."""
        ids = np.asarray(ids, dtype=np.int64)
        if len(self) == 0 or ids.size == 0:
            return np.full(ids.shape, -1, dtype=np.int64)
        pos = np.searchsorted(self._sorted, ids)
        pos_c = np.minimum(pos, len(self) - 1)
        hit = self._sorted[pos_c] == ids
        return np.where(hit, self._order[pos_c], -1)

    def encoding(self) -> dict:
        return {"hash_algorithm": self.hash_algorithm, "hash_version": self.hash_version,
                "feature_hash_bins": self.feature_hash_bins}

    def require_encoding(self, feature_hash_bins: Optional[int], hash_algorithm: str = HASH_ALGORITHM,
                         hash_version: int = HASH_VERSION) -> None:
        """Fail closed when this vocab's rows were built under a different feature encoding."""
        want = {"hash_algorithm": hash_algorithm, "hash_version": hash_version,
                "feature_hash_bins": feature_hash_bins}
        have = self.encoding()
        if have["feature_hash_bins"] is None:       # vocabs may be built before bins are known
            have = {**have, "feature_hash_bins": want["feature_hash_bins"]}
        if have != want:
            raise ValueError(f"feature vocab was built for {have} but this run uses {want}; its rows "
                             f"would mean different features. Rebuild the vocab or keep the old encoding.")

    def state_dict(self) -> dict:
        return {"format_version": VOCAB_FORMAT_VERSION,
                "ids": torch.from_numpy(self.ids.copy()),
                "feature_hash_bins": self.feature_hash_bins,
                "hash_algorithm": self.hash_algorithm,
                "hash_version": self.hash_version}

    @classmethod
    def from_state_dict(cls, d: dict) -> "FeatureVocab":
        if d.get("format_version") not in (1, VOCAB_FORMAT_VERSION):
            raise ValueError(f"unsupported feature vocab format: {d.get('format_version')}")
        ids = d["ids"].numpy() if isinstance(d["ids"], torch.Tensor) else np.asarray(d["ids"])
        # format 1 predates the encoding record; it can only have been written by the flat encoder
        return cls(ids, d.get("feature_hash_bins"),
                   d.get("hash_algorithm", HASH_ALGORITHM), d.get("hash_version", 1))


def feature_state_counts(ids, offsets, keep=None, chunk: int = 100_000) -> tuple[np.ndarray, np.ndarray]:
    """(sorted distinct ids, number of states each occurs in). ids [items] with offsets [N+1] marking each state's
    items; keep: optional bool mask over the items to count. An id repeated within a state (numeric leaves share
    their name's id) counts once. Counted a chunk of states at a time, so memory stays small for large data sets."""
    parts = []
    for a in range(0, len(offsets) - 1, chunk):
        b = min(a + chunk, len(offsets) - 1)
        items = slice(offsets[a], offsets[b])
        state = np.repeat(np.arange(b - a, dtype=np.int64), np.diff(offsets[a:b + 1]))
        x = np.asarray(ids[items], dtype=np.int64) - np.iinfo(np.int32).min   # ids are Java ints -> [0, 2^32)
        if keep is not None:
            state, x = state[keep[items]], x[keep[items]]
        parts.append(np.unique(np.unique(state << 32 | x) & 0xFFFFFFFF, return_counts=True))
    if not parts:
        return np.zeros(0, np.int64), np.zeros(0, np.int64)
    present, inverse = np.unique(np.concatenate([p for p, _ in parts]), return_inverse=True)
    counts = np.bincount(inverse, np.concatenate([c for _, c in parts])).astype(np.int64)
    return present + np.iinfo(np.int32).min, counts

from .graph import NodeType

TYPE_IDS = {0: NodeType.ROOT}
for _t in NodeType:
    if _t not in (NodeType.ROOT, NodeType.LEAF):
        TYPE_IDS[feature_id(_t.name)] = _t


# a player's own zones; flatten_zones replaces them with leaves (Exile and the Stack hang from the root and stay)
FLAT_ZONES = ("Battlefield", "Hand", "Graveyard", "CommandZone")


def flatten_zones(ids, values, node_type, edge_child, edge_parent, edge_label, offsets, edge_offsets, mode=True):
    """Removes each player's own ZONE nodes (FLAT_ZONES): what a zone held hangs from its PLAYER, with the zone's name
    leaf as a child of each card or permanent (edge label "zone"), and the zone's counters (BattlefieldSize,
    GraveyardSize) become the PLAYER's leaves. Raw ids, edges local to their state.
    mode "players": then each PLAYER is also cut from what it holds (its cards, permanents and Pass ability: the
    internal children on containment edges), which become parentless; the deciding player's IsDecisionPlayer leaf
    becomes a child of each of its own (edge label "owner"). Pointer edges to and from the PLAYER stay.
    "entities": as "players", and every other containment edge between internal nodes is cut too, except a card's,
    permanent's or stack object's own abilities: each of those is a root, as are the players and ROOT's zones; a card
    in exile gets the Exile zone's name leaf as a child (edge label "zone"), like the player zones' cards.
    "leaves": as "entities", and every edge between internal nodes is cut, pointers and abilities included.
    "context": the flags of "entities" (owner, Exile) but nothing cut; instead each card's, permanent's or stack
    object's abilities become its parents, so in up passes (NetGraph runs ABILITY last then) they read their card.
    Returns (ids, values, node_type, edge_child, edge_parent, edge_label, offsets, edge_offsets, keep): keep marks the
    original nodes that remain, in order."""
    e_state, state = states_of(edge_offsets), states_of(offsets)
    child, parent = edge_child + offsets[e_state], edge_parent + offsets[e_state]
    t, leaf = node_type, node_type[child] == NodeType.LEAF
    named = leaf & (edge_label == feature_id("name"))
    zone = np.zeros(len(ids), bool)
    zone[parent[named & (t[parent] == NodeType.ZONE) & np.isin(ids[child], [feature_id(z) for z in FLAT_ZONES])]] = True
    owner = np.full(len(ids), -1)
    up = zone[child] & (t[parent] == NodeType.PLAYER)
    owner[child[up]] = parent[up]
    zone &= owner >= 0
    into = zone[parent]
    zone_name = np.full(len(ids), -1)
    zone_name[parent[into & named]] = child[into & named]
    moved = parent.copy()
    moved[into & ~named] = owner[parent[into & ~named]]
    ent = into & ~leaf & (zone_name[parent] >= 0)                     # a card or permanent: it gets the zone's name
    keep_e = ~(into & named) & ~zone[child]
    child, parent = (np.concatenate([child[keep_e], zone_name[parent[ent]]]),
                     np.concatenate([moved[keep_e], child[ent]]))
    edge_label = np.concatenate([edge_label[keep_e], np.full(int(ent.sum()), feature_id("zone"), edge_label.dtype)])
    e_state = np.concatenate([e_state[keep_e], e_state[ent]])
    if mode in ("players", "entities", "leaves", "context"):
        is_dec = ids[child] == feature_id("IsDecisionPlayer")
        dec_leaf = np.full(len(ids), -1)
        dec_leaf[parent[is_dec]] = child[is_dec]
        inner, contain = t[child] != NodeType.LEAF, edge_label == feature_id("NONE")
        held = (t[parent] == NodeType.PLAYER) & inner & contain
        flag = held & (dec_leaf[parent] >= 0)
        own = (t[child] == NodeType.ABILITY) & np.isin(t[parent], (NodeType.CARD, NodeType.PERMANENT, NodeType.STACK_OBJECT))
        cut = {"players": held, "entities": inner & contain & ~own, "leaves": inner, "context": np.zeros_like(held)}[mode]
        exile = np.full(len(ids), -1)                                   # Exile and its piles: Exile's name leaf
        if mode != "players":
            ex = (t[parent] == NodeType.ZONE) & (edge_label == feature_id("name")) & (ids[child] == feature_id("Exile"))
            exile[parent[ex]] = child[ex]
            pile = contain & (t[child] == NodeType.ZONE) & (exile[parent] >= 0)
            exile[child[pile]] = exile[parent[pile]]
        exiled = contain & (t[child] == NodeType.CARD) & (exile[parent] >= 0)
        if mode == "context":                                           # each ability becomes its card's parent
            flip = own & contain
            child, parent = np.where(flip, parent, child), np.where(flip, child, parent)
        child, parent = (np.concatenate([child[~cut], dec_leaf[parent[flag]], exile[parent[exiled]]]),
                         np.concatenate([parent[~cut], child[flag], child[exiled]]))
        edge_label = np.concatenate([edge_label[~cut], np.full(int(flag.sum()), feature_id("owner"), edge_label.dtype),
                                     np.full(int(exiled.sum()), feature_id("zone"), edge_label.dtype)])
        e_state = np.concatenate([e_state[~cut], e_state[flag], e_state[exiled]])
    order = np.argsort(e_state, kind="stable")
    keep = ~zone
    offsets = np.concatenate([[0], np.cumsum(np.bincount(state[keep], minlength=len(offsets) - 1))]).astype(np.int64)
    local = np.cumsum(keep) - 1 - offsets[state]
    edge_offsets = np.concatenate([[0], np.cumsum(np.bincount(e_state, minlength=len(offsets) - 1))]).astype(np.int64)
    return (ids[keep], values[keep], t[keep], local[child[order]].astype(np.int64), local[parent[order]].astype(np.int64),
            edge_label[order], offsets, edge_offsets, keep)

def node_types(ids: np.ndarray) -> np.ndarray:
    types = np.full(ids.shape, NodeType.LEAF, dtype=np.int8)
    for type_id, t in TYPE_IDS.items():
        types[ids == type_id] = t
    return types


def states_of(offsets: np.ndarray) -> np.ndarray:
    """State index of each item, from its offsets array."""
    return np.repeat(np.arange(len(offsets) - 1), np.diff(offsets))


def lookup(vocab, ids, chunk=50_000_000) -> np.ndarray:
    """vocab.lookup as full-width rows, in chunks: its int64 temporaries would be several times the data's size."""
    rows = np.empty(len(ids), np.int64)
    for a in range(0, len(ids), chunk):
        rows[a:a + chunk] = vocab.lookup(ids[a:a + chunk])
    return rows


def map_ids(ids, node_type, edge_label, vocab, edge_vocab):
    """(node_row, edge_row) for the network: each leaf's vocab row (-1 for typed nodes and leaves
    outside the vocab, whose edges the network drops) and each edge label's row + 1 (0 for labels
    outside the vocab). Training data and inference requests map the same way."""
    node_row = lookup(vocab, ids)
    node_row[node_type != NodeType.LEAF] = -1
    edge_row = lookup(edge_vocab, edge_label)
    edge_row += 1
    return node_row, edge_row
