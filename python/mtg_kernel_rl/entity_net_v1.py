"""Opt-in in-process policy/value network for direct entity graphs.

Based on the architecture of Will Wroble's MageZero NetGraph (MIT, see
docs/licenses/magezero.txt). No training or device selection at import time.
"""
from __future__ import annotations

import copy
import hashlib
import math
import struct
from collections import OrderedDict, defaultdict
from dataclasses import dataclass
from typing import NamedTuple, Sequence

import torch
from torch import Tensor, nn
from torch.nn import functional as F

from .entity_graph_v1 import Action, DECIDER, Graph, GraphError, Kind, Vocabulary


_STAGES = (Kind.PLAYER, Kind.PERMANENT, Kind.CARD, Kind.STACK_OBJECT, Kind.ABILITY, Kind.ROOT)


@dataclass(frozen=True)
class Limits:
    """Per forward/backward call. Pairs count padded global attention per head."""

    states: int = 64
    nodes: int = 32_768
    edges: int = 65_536
    pairs: int = 2_097_152

    def __post_init__(self):
        if any(type(x) is not int or x <= 0 for x in (self.states, self.nodes, self.edges, self.pairs)):
            raise GraphError("batch limits must be positive integers")

    def slices(self, graphs: Sequence[Graph]) -> list[slice]:
        if not graphs:
            raise GraphError("empty graph batch")
        chunks = []
        start = nodes = edges = width = 0
        for i, graph in enumerate(graphs):
            n, e = len(graph.ids), len(graph.edges)
            w = 1 + n - graph.kinds.count(Kind.LEAF)  # include CLS
            if n > self.nodes or e > self.edges or w * w > self.pairs:
                raise GraphError(f"graph {i} exceeds single-state limits ({n} nodes, {e} edges, width {w})")
            count = i - start + 1
            if (count > self.states or nodes + n > self.nodes or edges + e > self.edges
                    or count * max(width, w) ** 2 > self.pairs):
                chunks.append(slice(start, i))
                start, nodes, edges, width = i, 0, 0, 0
            nodes += n
            edges += e
            width = max(width, w)
        chunks.append(slice(start, len(graphs)))
        return chunks


class Output(NamedTuple):
    logits: Tensor  # only the legal rows, in live order
    value: Tensor   # scalar, acting player's perspective


def _head(width: int, outputs: int) -> nn.Sequential:
    return nn.Sequential(nn.Linear(width, 256), nn.ReLU(), nn.Linear(256, outputs))


class EntityNet(nn.Module):
    """One graph per decision. The model owns the order of both vocabularies."""

    def __init__(self, vocab: Vocabulary, *, width: int = 128, heads: int = 4,
                 hidden: int = 256, leaf_dropout: float = 0.05):
        super().__init__()
        if not 0 <= leaf_dropout < 1:
            raise GraphError("leaf dropout must be in [0, 1)")
        if min(width, heads, hidden) <= 0 or width % heads:
            raise GraphError("invalid attention dimensions")
        self.vocab = vocab
        self._features = {token: i for i, token in enumerate(vocab.leaves)}
        self._labels = {token: i + 1 for i, token in enumerate(vocab.labels)}
        self.leaf_dropout = leaf_dropout
        self.embedding = nn.Embedding(len(vocab.leaves), width)
        self.type_embedding = nn.Embedding(len(Kind), width)
        self.edge_embedding = nn.Embedding(1 + len(vocab.labels), width, padding_idx=0)
        for table in (self.embedding, self.type_embedding, self.edge_embedding):
            nn.init.normal_(table.weight, std=0.02)
        with torch.no_grad():
            self.edge_embedding.weight[0].zero_()
        self.value_vector = nn.Parameter(torch.randn(width) * 0.02)
        self.cls = nn.Parameter(torch.randn(width))

        def layer():
            return nn.TransformerEncoderLayer(width, heads, hidden, dropout=0, activation="gelu",
                                              batch_first=True, norm_first=True)

        self.local_layers = nn.ModuleList(nn.ModuleDict({k.name: layer() for k in _STAGES}) for _ in range(2))
        self.global_layers = nn.TransformerEncoder(layer(), 2, norm=nn.LayerNorm(width),
                                                   enable_nested_tensor=False)
        self.priority_head = _head(width, 1)
        self.target_head = _head(width, 1)
        self.binary_head = _head(width, 2)
        self.value_head = _head(width, 1)
        self.register_load_state_dict_pre_hook(_validate_recipe)

    def get_extra_state(self):
        # A state dict of the same shape can have completely different meanings.
        layer = self.local_layers[0]["PLAYER"]
        return {"schema": "kernel-entity-net-v1", "hash_version": 2,
                "leaves": self.vocab.leaves, "labels": self.vocab.labels,
                "heads": layer.self_attn.num_heads, "leaf_dropout": self.leaf_dropout}

    def set_extra_state(self, state):
        if state != self.get_extra_state():
            raise GraphError("incompatible entity graph or vocabulary")

    def forward(self, graphs: Sequence[Graph], *, limits: Limits = Limits()) -> list[Output]:
        if len(limits.slices(graphs)) != 1:
            raise GraphError("batch needs splitting, use FrozenScorer or backward_batch")
        return self._run(graphs, cache=None)

    def _run(self, graphs: Sequence[Graph], cache: _Cache | None) -> list[Output]:
        # Flat node indices stay local to this call. A missing vocabulary row
        # drops the whole edge, not just the leaf's embedding.
        device = self.cls.device
        kinds, leaf_nodes, leaf_rows, leaf_values = [], [], [], []
        children, entities, offsets = defaultdict(list), [], []
        stages = defaultdict(list)
        for g in graphs:
            offset = len(kinds)
            offsets.append(offset)
            kinds.extend(g.kinds)
            entities.append([])
            for i, kind in enumerate(g.kinds):
                if kind != Kind.LEAF:
                    stages[kind].append(offset + i)
                    entities[-1].append(offset + i)
                elif g.ids[i] in self._features:
                    leaf_nodes.append(offset + i)
                    leaf_rows.append(self._features[g.ids[i]])
                    leaf_values.append(g.values[i])
        keep = set(leaf_nodes)
        if self.training and self.leaf_dropout:
            drop = torch.rand(len(leaf_nodes)) < self.leaf_dropout
            keep.difference_update(i for i, row, omitted in zip(leaf_nodes, leaf_rows, drop.tolist())
                                   if omitted and row != self._features[DECIDER])
        for g, offset in zip(graphs, offsets):
            for reader, child, label in g.edges:
                if g.kinds[child] != Kind.LEAF or offset + child in keep:
                    children[offset + reader].append((offset + child, self._labels.get(label, 0)))

        def indices(values):
            return torch.tensor(values, dtype=torch.long, device=device)

        hidden = self.type_embedding(indices(kinds))
        scalars = torch.tensor(leaf_values, dtype=hidden.dtype, device=device).unsqueeze(1)
        features = self.embedding(indices(leaf_rows)) + (scalars / 20) * self.value_vector
        hidden = hidden.index_add(0, indices(leaf_nodes), features)
        signatures = []
        if cache is not None:
            signatures = [bytes([k]) for k in kinds]
            for i, row, value in zip(leaf_nodes, leaf_rows, leaf_values):
                signatures[i] = struct.pack("<Bii", Kind.LEAF, row, value)
        for step, layers in enumerate(self.local_layers):
            for kind in _STAGES:
                # Read every member of one kind before committing any updates.
                # This matters for cycles, e.g. a pair of blocking permanents.
                nodes = stages[kind]
                if not nodes:
                    continue
                pending, updated, keys = defaultdict(list), {}, {}
                for i in nodes:
                    if cache is not None:
                        key = _signature(step, kind, signatures[i], children[i], signatures)
                        keys[i] = key
                        hit = cache.get(key)
                        if hit is not None:
                            updated[i] = hit
                            continue
                    pending[len(children[i])].append(i)
                for degree, group in pending.items():
                    # Group by fan-out. Total local token storage is O(nodes + edges),
                    # even for a single entity with thousands of outgoing edges.
                    node = hidden[indices(group)].unsqueeze(1)
                    if degree:
                        neighbors = [pair for i in group for pair in children[i]]
                        ids, labels = zip(*neighbors)
                        context = hidden[indices(ids)] + self.edge_embedding(indices(labels))
                        tokens = torch.cat((node, context.reshape(len(group), degree, -1)), dim=1)
                    else:
                        tokens = node
                    layer = layers[kind.name]
                    norm = layer.norm1(tokens)
                    attended, _ = layer.self_attn(norm[:, :1], norm, norm, need_weights=False)
                    base = node + attended
                    result = base + layer.linear2(F.gelu(layer.linear1(layer.norm2(base))))
                    updated.update(zip(group, result[:, 0].unbind()))
                    if cache is not None:
                        for i in group:
                            cache.put(keys[i], updated[i])
                hidden = hidden.index_copy(0, indices(nodes), torch.stack([updated[i] for i in nodes]))
                for i, key in keys.items():
                    signatures[i] = key

        # No positional encodings. Padding is masked even when batch neighbors
        # are much larger. Global attention always runs, even on a cache hit.
        seqs, positions = [], []
        for nodes in entities:
            seqs.append(torch.cat((self.cls[None], hidden[indices(nodes)])))
            positions.append({n: p for p, n in enumerate(nodes, start=1)})
        padded = nn.utils.rnn.pad_sequence(seqs, batch_first=True)
        pad = torch.arange(padded.shape[1], device=device)[None, :] >= indices([len(s) for s in seqs])[:, None]
        states = self.global_layers(padded, src_key_padding_mask=pad)
        outputs = []
        for state, g, offset, pos in zip(states, graphs, offsets, positions):
            def tokens(local):
                return state[indices([pos[offset + i] for i in local])]

            own, other = self.value_head(tokens(g.players)).flatten().unbind()
            if g.action == Action.CHOOSE_USE:
                logits = self.binary_head(state[0])[indices(g.rows)]
            else:
                head = self.target_head if g.action == Action.CHOOSE_TARGET else self.priority_head
                logits = head(tokens(g.rows)).flatten()
            outputs.append(Output(logits, torch.tanh(own - other)))
        return outputs


def _validate_recipe(module, state, prefix, *_):
    # Reject even non-strict loads before copying the first parameter.
    module.set_extra_state(state.get(prefix + "_extra_state"))


def _signature(step, kind, previous, edges, signatures):
    # Include the actual inputs at this stage, not a recursive graph walk.
    # Fixed-width digests and length prefixes keep multigraph paths unambiguous.
    digest = hashlib.sha256(bytes([step, kind, len(previous)]) + previous)
    for child, label in edges:
        value = signatures[child]
        digest.update(struct.pack("<IB", label, len(value)))
        digest.update(value)
    return digest.digest()


class _Cache:
    def __init__(self, capacity):
        self.capacity = capacity
        self.entries = OrderedDict()
        self.hits = 0

    def get(self, key):
        value = self.entries.get(key)
        if value is not None:
            self.entries.move_to_end(key)
            self.hits += 1
        return value

    def put(self, key, value):
        # Clone one row. A view could keep a whole old minibatch alive.
        self.entries[key] = value.clone()
        self.entries.move_to_end(key)
        if len(self.entries) > self.capacity:
            self.entries.popitem(last=False)


class FrozenScorer:
    """One immutable weight snapshot per synchronous collection batch."""

    def __init__(self, model: EntityNet, *, cache_rows: int = 0, limits: Limits = Limits()):
        if type(cache_rows) is not int or cache_rows < 0:
            raise GraphError("invalid cache size")
        self.cache_rows = cache_rows
        self.limits = limits
        self.refresh(model)

    def refresh(self, model: EntityNet) -> None:
        self._net = copy.deepcopy(model).eval().requires_grad_(False)
        self._cache = _Cache(self.cache_rows) if self.cache_rows else None

    @property
    def hits(self) -> int:
        return self._cache.hits if self._cache else 0

    @torch.no_grad()
    def score(self, graphs: Sequence[Graph]) -> list[Output]:
        # Cache precision must be fixed throughout a snapshot.
        with torch.autocast(self._net.cls.device.type, enabled=False):
            return [out for section in self.limits.slices(graphs)
                    for out in self._net._run(graphs[section], self._cache)]


@dataclass(frozen=True)
class Example:
    graph: Graph
    visits: tuple[float, ...]  # in the same order as graph.rows
    value: float

    def __post_init__(self):
        if not math.isfinite(self.value) or not -1 <= self.value <= 1:
            raise GraphError("invalid acting-player value")
        if (len(self.visits) != len(self.graph.rows)
                or not all(math.isfinite(x) and x >= 0 for x in self.visits)
                or not 0 < sum(self.visits) < math.inf):
            raise GraphError("invalid legal action visits")


def backward_batch(model: EntityNet, examples: Sequence[Example], *, limits: Limits = Limits()) -> Tensor:
    """Accumulate mean KL + value MSE. The caller owns zero_grad and a single optimizer step.

    This is the supervised search-target objective. Forced actions train value
    only. No optimization step or policy update occurs between memory chunks.
    """
    if not model.training:
        raise GraphError("backward_batch needs training mode")
    graphs = [ex.graph for ex in examples]
    sections = limits.slices(graphs)
    total = model.cls.new_zeros(())
    for section in sections:
        outputs = model(graphs[section], limits=limits)
        losses = []
        for ex, (logits, value) in zip(examples[section], outputs, strict=True):
            loss = (value - ex.value).square()
            if len(ex.visits) > 1:
                norm = sum(ex.visits)
                target = logits.new_tensor([v / norm for v in ex.visits])
                loss = loss + F.kl_div(logits.log_softmax(0), target, reduction="sum")
            losses.append(loss)
        batch_loss = torch.stack(losses).sum() / len(examples)
        if not torch.isfinite(batch_loss):
            raise FloatingPointError("nonfinite loss, discard this batch's gradients")
        batch_loss.backward()
        total += batch_loss.detach()
    return total
