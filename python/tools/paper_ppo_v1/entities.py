# Adapted from WillWroble/mtg-kernel 440881b7cae58c325ade56a5b772ef0b5166ec34.
# MIT, see LICENSE.txt.
"""Fixed entity learner. The Rust projection already excludes the opponent's hidden cards."""

from types import SimpleNamespace

import numpy as np
import torch

import paper_ppo_recovery_v1 as recovery
from paper_paired_ppo_v1 import require
from . import features, graph
from .retained import materialize

MAGEZERO_COMMIT = "ee6876b0ecf6c48fc0eb9dd96b140430613c840d"
NodeType = graph.NodeType
# ActionEncoder.ActionType ordinals (MageZero's ActionType lists only the ones with heads).
PRIORITY, CHOOSE_NUM, CHOOSE_TARGET, MAKE_CHOICE, CHOOSE_USE = 0, 1, 3, 4, 5
# The choose decisions XMage gives no head score their options (ability
# nodes) with the priority head (Will, 2026-12-01).
PRIORITY_HEAD = (PRIORITY, MAKE_CHOICE, CHOOSE_NUM)

# P2-1 (``v4-dd-players-legal-noname-h5-d128-sv20-es002-ld02-cos-s1``) with
# flat_zones "entities", leaf dropout 0.1 (Will, 2026-12-01).
ARCH = dict(d_model=128, n_heads=4, d_ff=256, dropout=0.0, n_passes=2, global_layers=2, local="sequential",
            global_tokens="internal", directions=["down", "down"], pointers="down", policy_domain="legal",
            value_token="players", value_loss="mse", value_encoding="scaled", embed_std=0.02, leaf_dropout=0.1,
            flat_zones="entities")
# train.py --drop-player-names: the player names never get a row.
DROPPED = set(int(i) for i in (features.feature_id("PlayerA"), features.feature_id("PlayerB")))
# An id gets a row once it has occurred in more than this many training
# states (vocab.kept_feature_ids, k=10), counted over every update so far.
KEEP_AFTER = 10


def concat(states: list[dict]) -> SimpleNamespace:
    """The states as one batch, in ``H5Graphs``' layout (edges and candidates local to their state)."""
    count = lambda key: np.array([len(s[key]) for s in states], np.int64)
    offsets = lambda key: np.concatenate([[0], np.cumsum(count(key))])
    cat = lambda key, dtype: np.concatenate([np.asarray(s[key], dtype) for s in states]) if states \
        else np.empty(0, dtype)
    ids = cat("ids", np.int64)
    return SimpleNamespace(N=len(states), ids=ids, values=cat("values", np.int64),
                           node_type=features.node_types(ids), offsets=offsets("ids"),
                           edge_child=cat("edge_child", np.int64), edge_parent=cat("edge_parent", np.int64),
                           edge_label=cat("edge_label", np.int64), edge_offsets=offsets("edge_child"),
                           cand_node=cat("candidates", np.int64), cand_offsets=offsets("candidates"))

def prepare(states: list[dict]) -> SimpleNamespace:
    """Flatten zones once per batch. Boolean answers are head columns, never node IDs."""
    d = concat(states)
    *arrays, offsets, edge_offsets, keep = features.flatten_zones(
        d.ids, d.values, d.node_type, d.edge_child, d.edge_parent, d.edge_label, d.offsets, d.edge_offsets,
        ARCH["flat_zones"])
    d.ids, d.values, d.node_type, d.edge_child, d.edge_parent, d.edge_label = arrays
    # Candidates follow their nodes (H5Graphs.flatten_zones does the same).
    cand_state = features.states_of(d.cand_offsets)
    columns = np.array([s["head"] == CHOOSE_USE for s in states])[cand_state]
    nodes = ~columns
    cand = d.cand_node[nodes] + d.offsets[cand_state[nodes]]
    require(keep[cand].all(), "a policy candidate was flattened away")
    d.cand_node[nodes] = (np.cumsum(keep) - 1)[cand] - offsets[cand_state[nodes]]
    d.offsets, d.edge_offsets = offsets, edge_offsets
    return d


class MageZeroNet:
    """NetGraph with its leaf and edge-label vocabs and their state counts."""

    def __init__(self, device, seed):
        # Constructor draws on CPU only. Do not reseed the default CUDA
        # generators when loading the previous-block opponent.
        self.device = device
        with torch.random.fork_rng(devices=[]):
            torch.default_generator.manual_seed(seed)
            self.net = graph.NetGraph(**recovery.entity_architecture(seed, ARCH)).to(device)
        self.vocab = features.FeatureVocab(feature_hash_bins=graph.GLOBAL_MAX)
        self.edge_vocab = features.FeatureVocab(feature_hash_bins=graph.GLOBAL_MAX)
        self.leaf_counts: dict[int, int] = {}
        self.label_counts: dict[int, int] = {}
        # value_token "players" finds the own player by its IsDecisionPlayer leaf: it needs a row from the start.
        self.grow([features.feature_id("IsDecisionPlayer")], [])

    def grow(self, leaves, labels) -> None:
        """Appends ids to the vocabs, their rows drawn as train.prepare_vocab draws them."""
        arch, d = self.net.arch, self.net.arch["d_model"]
        std, seed = arch["embed_std"], arch.get("embed_seed", 0)
        for vocab, ids, table, extra in ((self.vocab, leaves, "embedding", 0),
                                         (self.edge_vocab, labels, "edge_embedding", 1)):
            before = len(vocab)
            if vocab.extend(ids):
                self.net.resize_embedding(len(vocab) + extra, std * features.initial_rows(vocab.ids[before:], d, seed),
                                          table)
        arch["decision_row"] = int(self.vocab.lookup([features.feature_id("IsDecisionPlayer")])[0])

    def count(self, states):
        """Admit new rows in ascending ID order only after seeing the full block."""
        before = len(self.vocab), len(self.edge_vocab)
        seen = [set(), set()]
        for start in range(0, len(states), 256):
            d = prepare(materialize(states[start:start + 256]))
            for ids, offsets, counts, keep, found in (
                (d.ids, d.offsets, self.leaf_counts, d.node_type == NodeType.LEAF, seen[0]),
                (d.edge_label, d.edge_offsets, self.label_counts, None, seen[1]),
            ):
                present, n = features.feature_state_counts(ids, offsets, keep)
                for key, count in zip(present.tolist(), n.tolist(), strict=True):
                    counts[key] = counts.get(key, 0) + count
                    if counts[key] > KEEP_AFTER and key not in DROPPED:
                        found.add(key)
        self.grow(*(sorted(ids) for ids in seen))
        return (len(self.vocab), len(self.edge_vocab)) != before

    def predict(self, states):
        d = prepare(states)
        node_row, edge_row = features.map_ids(d.ids, d.node_type, d.edge_label, self.vocab, self.edge_vocab)
        node_row[np.isin(d.ids, list(DROPPED)) & (d.node_type == NodeType.LEAF)] = -1
        t = lambda x: torch.from_numpy(np.ascontiguousarray(x, np.int64))
        state = features.states_of(d.edge_offsets)
        g = graph.Graphs(t(d.node_type), t(node_row), t(d.values), t(d.offsets), t(d.edge_child + d.offsets[state]),
                            t(d.edge_parent + d.offsets[state]), t(edge_row))
        plan = self.net.plan(g).to(self.device) if not torch.is_grad_enabled() and d.N <= 32 else None
        priority, target, use, value = self.net(g.to(self.device), plan)
        parts = []
        for k, state_row in enumerate(states):
            kind = state_row["head"]
            lo, hi = d.cand_offsets[k:k + 2]
            columns = d.cand_node[lo:hi]
            if kind == CHOOSE_USE:
                part = use[k, torch.as_tensor(columns, device=self.device)]
            else:
                require(kind in (*PRIORITY_HEAD, CHOOSE_TARGET), "unknown entity policy head")
                nodes = torch.as_tensor(columns + d.offsets[k], device=self.device)
                part = (priority if kind in PRIORITY_HEAD else target)[nodes]
            # Repeated nodes (e.g. Caretaker's choice of which creature to tap)
            # remain distinct legal indices in both sampling and the PPO loss.
            parts.append(part)
        return parts, value

    def state_dict(self) -> dict:
        return {"magezero_commit": MAGEZERO_COMMIT, "arch": dict(self.net.arch), "model": self.net.state_dict(),
                "feature_vocab": self.vocab.state_dict(), "edge_vocab": self.edge_vocab.state_dict(),
                "leaf_counts": self.leaf_counts, "label_counts": self.label_counts}

    def load_state_dict(self, s: dict) -> None:
        if s["magezero_commit"] != MAGEZERO_COMMIT:
            raise ValueError(f"checkpoint from MageZero {s['magezero_commit']}, this is {MAGEZERO_COMMIT}")
        self.vocab = features.FeatureVocab.from_state_dict(s["feature_vocab"])
        self.edge_vocab = features.FeatureVocab.from_state_dict(s["edge_vocab"])
        self.leaf_counts, self.label_counts = dict(s["leaf_counts"]), dict(s["label_counts"])
        self.net.resize_embedding(len(self.vocab))
        self.net.resize_embedding(len(self.edge_vocab) + 1, name="edge_embedding")
        self.net.load_state_dict(s["model"])
        require(self.net.arch == s["arch"], "entity checkpoint architecture or seed differs")
        require(self.vocab.lookup([features.feature_id("IsDecisionPlayer")])[0] == self.net.arch["decision_row"],
                "entity decision row changed")
