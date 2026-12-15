# Adapted from WillWroble/MageZero ee6876b0ecf6c48fc0eb9dd96b140430613c840d.
# Copyright (c) 2025 Will Wroble. MIT, see docs/licenses/magezero.txt.
"""The historical NetGraph implementation, isolated from the separate native entity model.

Keep constructor order, parameter shapes, and the local and global attention operations of
src/magezero/model.py. Only the fixed architecture in entities.py is used by the trainer.
"""
import math
from enum import IntEnum
from typing import NamedTuple

import torch
import torch.nn.functional as F
from torch import nn

GLOBAL_MAX = 2**31-1

D_MODEL = 256
N_HEADS = 4
D_FF = 512
DROPOUT = 0.0
N_PASSES = 2
GLOBAL_LAYERS = 2
HIDDEN_MLP = 256
# 31-40, 41-60, 61+ (life totals, library and zone sizes); everything below -5 is one bucket
VALUE_BOUNDS = list(range(-5, 22)) + [26, 31, 41, 61]
VALUE_SCALE = 20  # value_encoding "scaled": most numbers in Magic are integers 0-20


class NodeType(IntEnum):
    """Java FeatureGraph.Node.Type, plus the root."""
    ROOT = 0
    PLAYER = 1
    ZONE = 2
    STACK_OBJECT = 3
    PERMANENT = 4
    CARD = 5
    ABILITY = 6
    LEAF = 7


STAGES = (NodeType.ABILITY, NodeType.CARD, NodeType.PERMANENT, NodeType.STACK_OBJECT,
          NodeType.ZONE, NodeType.PLAYER, NodeType.ROOT)


class Graphs(NamedTuple):
    """A batch of state graphs, concatenated: the network's input."""
    node_type: torch.Tensor     # [N] NodeType
    node_row: torch.Tensor      # [N] leaf vocab row; -1 for typed nodes and leaves outside the vocab
    node_value: torch.Tensor    # [N] numeric value (0 for non-numeric)
    node_offsets: torch.Tensor  # [B+1] first node of each state
    edge_child: torch.Tensor    # [E] node index (batch-wide)
    edge_parent: torch.Tensor   # [E] node index (batch-wide)
    edge_label: torch.Tensor    # [E] edge vocab row + 1; 0 for labels outside the vocab

    def to(self, device):
        return Graphs(*(t.to(device, non_blocking=True) for t in self))


class Plan(NamedTuple):
    """NetGraph.plan's output: index tensors for one batch of graphs, and the global sequence width."""
    leaves: torch.Tensor      # nodes with a leaf embedding
    child: torch.Tensor       # kept edges (both ends have embeddings)
    parent: torch.Tensor
    label: torch.Tensor
    leaf_edges: torch.Tensor  # kept edges whose child is a leaf
    stages: list              # (layer name, nodes, children, edge labels, each child's parent position), plus
                              # with a node cache (cache slots of the nodes, nodes read from the cache, their slots)
    internal: torch.Tensor    # global tokens
    gi: torch.Tensor          # state of each global token
    pos: torch.Tensor         # position of each global token in its state's sequence
    counts: torch.Tensor      # global tokens per state
    width: int                # padded sequence length (1 + the largest count)
    down_stages: list = []    # top-down passes: (layer name, nodes, their leaves and parents, edge labels, each
                              # token's node position), types in reverse STAGES order; "both" passes: all children
                              # and parents, plus a mask of the parent tokens
    owner: torch.Tensor = None  # owner_context: each node's PLAYER ancestor (-1 for none)

    def to(self, device):
        def move(x):
            return x.to(device, non_blocking=True) if isinstance(x, torch.Tensor) else x
        return Plan(*(move(x) for x in self[:5]), [tuple(move(x) for x in st) for st in self.stages],
                    *(move(x) for x in self[6:11]), [tuple(move(x) for x in st) for st in self.down_stages],
                    move(self.owner))


def graph_index(offsets: torch.Tensor) -> torch.Tensor:
    """State of each node, from a batch's node offsets."""
    return torch.repeat_interleave(torch.arange(offsets.numel() - 1, device=offsets.device), offsets.diff())


def segment_logsumexp(x: torch.Tensor, seg: torch.Tensor, n: int) -> torch.Tensor:
    """Log-sum-exp over the rows of x that share an index in seg (values 0..n-1); returns n rows."""
    index = seg.view(-1, *([1] * (x.dim() - 1))).expand_as(x)
    with torch.no_grad():  # the max only stabilizes; the result and its gradient don't depend on it
        m = x.new_full((n, *x.shape[1:]), float("-inf")).scatter_reduce(0, index, x, "amax")
    return m + x.new_zeros((n, *x.shape[1:])).index_add(0, seg, (x - m[seg]).exp()).log()


class LocalLayer(nn.TransformerEncoderLayer):
    """A pre-norm transformer layer run over each node's [node, children...] sequence, keeping only
    the node's output token. The children's output tokens would be discarded, so only the node's
    query is computed: attention from the node to itself and its children, then the FFN on the node.
    Same parameters, init and result as nn.TransformerEncoderLayer, without padding to the largest
    child count and without running the FFN on children."""

    def __init__(self, d_model, n_heads, d_ff, dropout):
        super().__init__(d_model, n_heads, d_ff, dropout, activation="gelu", batch_first=True, norm_first=True)

    def forward(self, node: torch.Tensor, child: torch.Tensor, seg: torch.Tensor) -> torch.Tensor:
        """node: [S, d] this stage's nodes; child: [E, d] child tokens (child embedding + edge label
        embedding); seg: [E] position in `node` of each child's parent. Returns the nodes' new embeddings."""
        S, d = node.shape
        H, dh = self.self_attn.num_heads, self.self_attn.head_dim
        w, b = self.self_attn.in_proj_weight, self.self_attn.in_proj_bias
        q, k, v = F.linear(self.norm1(node), w, b).chunk(3, dim=-1)
        k_child, v_child = F.linear(self.norm1(child), w[d:], b[d:]).chunk(2, dim=-1)
        seg = torch.cat([torch.arange(S, device=seg.device), seg])  # each node also attends to itself
        k = torch.cat([k, k_child]).view(-1, H, dh)
        v = torch.cat([v, v_child]).view(-1, H, dh)
        score = (q.reshape(S, H, dh)[seg] * k).sum(-1).float() / math.sqrt(dh)  # [S+E, H]
        attn = (score - segment_logsumexp(score, seg, S)[seg]).exp()
        attn = F.dropout(attn, self.self_attn.dropout, self.training)
        out = torch.zeros(S, H, dh, device=node.device).index_add_(
            0, seg, (attn.to(v.dtype).unsqueeze(-1) * v).float())
        node = node + self.dropout1(self.self_attn.out_proj(out.view(S, d)))
        return node + self._ff_block(self.norm2(node))


def mlp(d_model: int, out_dim: int, *tail: nn.Module) -> nn.Sequential:
    return nn.Sequential(nn.Linear(d_model, HIDDEN_MLP), nn.ReLU(), nn.Linear(HIDDEN_MLP, out_dim), *tail)


def value_tail(value_loss: str) -> tuple:
    """The value head's last module: tanh (MSE), or none: a CE head outputs a logit (value_estimate)."""
    return () if value_loss == "ce" else (nn.Tanh(),)


class NetGraph(nn.Module):

    def __init__(self, num_embeddings: int = 0, num_edge_labels: int = 0, d_model: int = D_MODEL,
                 n_heads: int = N_HEADS, d_ff: int = D_FF, dropout: float = DROPOUT, n_passes: int = N_PASSES,
                 global_layers: int = GLOBAL_LAYERS, local: str = "sequential", global_tokens: str = "internal",
                 policy_domain: str = "legal", legality_weight: float = 0.0, legality_heads: str = "shared",
                 value_loss: str = "mse", value_token: str = "cls", decision_row: int = -1, directions: list = None,
                 owner_context: bool = False, hide_decider: bool = False, registers: int = 0, leaf_dropout: float = 0.0,
                 embed_std: float = 1.0, value_encoding: str = "bucket", embed_seed: int = 0,
                 flat_zones=False, entity_dropout: float = 0.0, pointers: str = "down", containment_row: int = -1):
        super().__init__()
        self.arch = dict(d_model=d_model, n_heads=n_heads, d_ff=d_ff, dropout=dropout, n_passes=n_passes,
                         global_layers=global_layers, local=local, global_tokens=global_tokens,
                         policy_domain=policy_domain, legality_weight=legality_weight, legality_heads=legality_heads,
                         value_loss=value_loss, value_token=value_token, decision_row=decision_row,
                         directions=list(directions or ["up"] * n_passes), owner_context=owner_context,
                         hide_decider=hide_decider, registers=registers, leaf_dropout=leaf_dropout,
                         embed_std=embed_std, value_encoding=value_encoding, embed_seed=embed_seed,
                         flat_zones=flat_zones, entity_dropout=entity_dropout, pointers=pointers,
                         containment_row=containment_row)
        self.embedding = nn.Embedding(num_embeddings, d_model)                         # leaves
        self.edge_embedding = nn.Embedding(num_edge_labels + 1, d_model, padding_idx=0)  # row 0: unknown label
        self.type_embedding = nn.Embedding(len(NodeType), d_model)
        if value_encoding == "scaled":
            self.value_vector = nn.Parameter(embed_std * torch.randn(d_model))
        else:
            self.value_embedding = nn.Embedding(len(VALUE_BOUNDS) + 1, d_model)
            self.value_embedding.weight.data.mul_(embed_std)
        self.register_buffer("value_bounds", torch.tensor(VALUE_BOUNDS), persistent=False)
        with torch.no_grad():
            for table in (self.embedding, self.edge_embedding, self.type_embedding):
                table.weight.mul_(embed_std)

        self.groups = {"INTERNAL": STAGES} if local == "joint" else {t.name: (t,) for t in STAGES}
        self.local_layers = nn.ModuleList(
            nn.ModuleDict({name: LocalLayer(d_model, n_heads, d_ff, dropout) for name in self.groups})
            for _ in range(0 if local == "flat" else n_passes))

        self.cls = nn.Parameter(torch.randn(d_model))
        if registers:
            self.registers = nn.Parameter(torch.randn(registers, d_model))
        if "both" in self.arch["directions"]:
            self.from_parent = nn.Parameter(torch.randn(d_model))
        if owner_context:
            self.owner_proj = nn.Linear(d_model, d_model)
        global_layer = nn.TransformerEncoderLayer(d_model, n_heads, d_ff, dropout, activation="gelu",
                                                  batch_first=True, norm_first=True)
        self.global_layers = nn.TransformerEncoder(global_layer, global_layers, norm=nn.LayerNorm(d_model),
                                                   enable_nested_tensor=False)

        self.priority_head = mlp(d_model, 1)
        self.target_head = mlp(d_model, 1)
        self.binary_head = mlp(d_model, 2)
        self.value_head = mlp(d_model, 1, *(() if value_token == "players" else value_tail(value_loss)))
        if legality_weight > 0:
            self.legality_head = mlp(d_model, 1)
            if legality_heads == "split":
                self.target_legality_head = mlp(d_model, 1)

    def resize_embedding(self, num_embeddings: int, init_rows=None, name: str = "embedding") -> None:
        """Grow an embedding table to `num_embeddings` rows, keeping existing rows unchanged.
        Used when a new generation adds ids to a vocab. `init_rows` supplies the added rows
        (vocab.initial_rows draws each from its id, so an id starts from the same row whatever
        generation first sees it); without it they get nn.Embedding's default init."""
        old = getattr(self, name)
        if num_embeddings == old.num_embeddings:
            return
        if num_embeddings < old.num_embeddings:
            raise ValueError("vocabs are append-only; an embedding table cannot shrink")
        new = nn.Embedding(num_embeddings, old.embedding_dim, padding_idx=old.padding_idx).to(old.weight.device)
        with torch.no_grad():
            new.weight[:old.num_embeddings] = old.weight
            if init_rows is not None:
                added = num_embeddings - old.num_embeddings
                new.weight[old.num_embeddings:] = torch.as_tensor(
                    init_rows, dtype=new.weight.dtype, device=new.weight.device)[:added]
        setattr(self, name, new)

    def plan(self, g: Graphs, cached=None) -> "Plan":
        """The forward pass's index work, which depends only on the graphs' structure. Built where `g` lives;
        the server builds it on the CPU, where its nonzero() and max() calls don't stall the GPU.
        cached: (slot, compute) per node from NodeCache.lookup. The local layers then run only on the nodes
        to compute, store them at their slots, and read every other internal node from its slot."""
        B, N = g.node_offsets.numel() - 1, g.node_type.numel()
        visible = g.node_row >= 0
        if self.training and self.arch.get("leaf_dropout"):
            visible &= (torch.rand(N, device=visible.device) >= self.arch["leaf_dropout"]) | (g.node_row == self.arch["decision_row"])
        if self.arch.get("hide_decider"):
            visible &= g.node_row != self.arch["decision_row"]
        leaves = visible.nonzero().squeeze(1)

        # leaves outside the vocab (and a hidden decider leaf) have no embedding, so their edges are dropped
        keep = (g.node_type[g.edge_child] != NodeType.LEAF) | visible[g.edge_child]
        child, parent, label = g.edge_child[keep], g.edge_parent[keep], g.edge_label[keep]
        leaf_edges = (g.node_type[child] == NodeType.LEAF).nonzero().squeeze(1)

        # one stage per group of types: its nodes, their children, and each child's parent position
        if cached is not None:
            slot, compute = (t.to(g.node_type.device) for t in cached)
        stages, groups = [], list(self.groups.items())
        if self.arch.get("flat_zones") == "context" and "ABILITY" in self.groups:  # abilities read their card (above it)
            groups.append(groups.pop(list(self.groups).index("ABILITY")))
        for name, types in groups:
            run = torch.isin(g.node_type, torch.tensor(types, device=g.node_type.device))
            if cached is not None:
                fill = (run & ~compute).nonzero().squeeze(1)
                run &= compute
            nodes = run.nonzero().squeeze(1)
            if len(nodes) or cached is not None and len(fill):
                edges = run[parent].nonzero().squeeze(1)
                stage = (name, nodes, child[edges], label[edges], torch.searchsorted(nodes, parent[edges]))
                stages.append(stage if cached is None else stage + (slot[nodes], fill, slot[fill]))

        # top-down stages: each node's tokens are its leaves (all its children for "both") and its parents
        down_stages, directions = [], set(self.arch["directions"])
        if directions & {"down", "both"}:
            if cached is not None:
                raise ValueError("the node cache only supports bottom-up passes")
            if directions >= {"down", "both"}:
                raise ValueError('"down" and "both" passes cannot be mixed')
            both = "both" in directions
            from_leaf = g.node_type[child] == NodeType.LEAF
            mode = self.arch.get("pointers", "down")
            pointer = ~from_leaf & (label != self.arch["containment_row"]) if mode != "down" else torch.zeros_like(from_leaf)
            reversed_ = ~from_leaf & ~pointer if mode == "up" else ~from_leaf
            for name, types in reversed(self.groups.items()):
                run = torch.isin(g.node_type, torch.tensor(types, device=g.node_type.device))
                nodes = run.nonzero().squeeze(1)
                if len(nodes):
                    up, down = (run[parent] & (from_leaf | pointer | both)).nonzero().squeeze(1), (run[child] & reversed_).nonzero().squeeze(1)
                    stage = (name, nodes, torch.cat([child[up], parent[down]]), torch.cat([label[up], label[down]]),
                             torch.searchsorted(nodes, torch.cat([parent[up], child[down]])))
                    down_stages.append(stage + (torch.arange(len(up) + len(down), device=up.device) >= len(up),) if both else stage)

        # owners: each PLAYER owns itself; ownership flows down the internal edges, ZONE before what it holds
        owner = None
        if self.arch["owner_context"]:
            owner = torch.full((N,), -1, dtype=torch.long, device=g.node_type.device)
            players = (g.node_type == NodeType.PLAYER).nonzero().squeeze(1)
            owner[players] = players
            inner = g.node_type[child] != NodeType.LEAF
            for t in reversed(STAGES[:-2]):  # ZONE, STACK_OBJECT, PERMANENT, CARD, ABILITY
                for pt in reversed(STAGES[1:]):  # a node's zone (or player) sets its owner before e.g. a blocked attacker
                    e = (inner & (g.node_type[child] == t) & (g.node_type[parent] == pt) & (owner[parent] >= 0)
                         & (owner[child] < 0)).nonzero().squeeze(1)
                    owner[child[e]] = owner[parent[e]]

        # global tokens: [CLS, tokens] per state
        internal = g.node_type != NodeType.LEAF
        if self.arch["global_tokens"] == "all":
            internal |= visible
        internal = internal.nonzero().squeeze(1)
        gi = graph_index(g.node_offsets)[internal]
        counts = torch.bincount(gi, minlength=B)
        pos = torch.arange(len(internal), device=gi.device) - (counts.cumsum(0) - counts)[gi] + 1
        return Plan(leaves, child, parent, label, leaf_edges, stages, internal, gi, pos, counts, int(counts.max()) + 1,
                    down_stages, owner)

    def forward(self, g: Graphs, plan: "Plan" = None, cache: torch.Tensor = None):
        """Returns per-node priority and target scores [N] (-inf at leaves), choose_use logits
        [B, 2] (false, true) and value [B]. `plan`: self.plan(g), built ahead (see plan); computed here if omitted.
        `cache`: NodeCache.table [passes, slots, d], with a plan built from its lookup."""
        if plan is None:
            plan = self.plan(g)
        B, N = g.node_offsets.numel() - 1, g.node_type.numel()
        child, parent, label = plan.child, plan.parent, plan.label

        # initial embeddings: typed nodes their type, leaves their name and numeric value
        value = g.node_value[plan.leaves]
        if self.arch.get("value_encoding") == "scaled":
            value = (value.float() / VALUE_SCALE).unsqueeze(1) * self.value_vector
        else:
            value = self.value_embedding(torch.bucketize(value, self.value_bounds, right=True))
        h = self.type_embedding(g.node_type).index_add(0, plan.leaves, self.embedding(g.node_row[plan.leaves]) + value)

        if self.arch["local"] == "flat":
            p = parent[plan.leaf_edges]
            count = torch.bincount(p, minlength=N).clamp(min=1).unsqueeze(1)
            h = h + h.new_zeros(h.shape).index_add(
                0, p, h[child[plan.leaf_edges]] + self.edge_embedding(label[plan.leaf_edges])) / count

        # local layers, bottom-up passes. sequential: children earlier in the order arrive updated in this
        # pass, children of the same type or later in the order (attachments, targets, linked exile) from the last one
        # cached nodes are read from the cache at their own stage, so later stages see them as if computed.
        # Inference writes rows in place (sequential only: parallel stages read the pass's starting embeddings);
        # an out-of-place copy rewrites every node, leaves included, at each stage
        inplace = self.arch["local"] == "sequential" and not torch.is_grad_enabled()
        for p, layers in enumerate(self.local_layers):
            src, direction = h, self.arch["directions"][p]
            for name, nodes, c, lbl, seg, *fill in (plan.stages if direction == "up" else plan.down_stages):
                if self.arch["local"] == "sequential":
                    src = h
                if len(nodes):
                    tokens = src[c] + self.edge_embedding(lbl)
                    if direction == "both":
                        tokens = tokens + fill[0].unsqueeze(1) * self.from_parent
                    out = layers[name](src[nodes], tokens, seg)
                    h = h.index_copy_(0, nodes, out) if inplace else h.index_copy(0, nodes, out)
                    if cache is not None:
                        cache[p].index_copy_(0, fill[0], out)
                if cache is not None and len(fill[1]):
                    h = h.index_copy_(0, fill[1], cache[p][fill[2]]) if inplace else h.index_copy(0, fill[1], cache[p][fill[2]])

        # global layers: self-attention over [CLS, tokens], one padded sequence per state
        R = self.arch["registers"]
        internal, gi, pos = plan.internal, plan.gi, plan.pos + R
        x = h.new_zeros(B, plan.width + R, h.shape[1])
        x[:, 0] = self.cls
        if R:
            x[:, 1:R + 1] = self.registers
        tokens = h[internal]
        if self.arch["owner_context"]:
            o = plan.owner[internal]
            tokens = tokens + self.owner_proj(h[o.clamp(min=0)]) * (o >= 0).unsqueeze(1)
        x[gi, pos] = tokens
        pad = torch.arange(plan.width + R, device=h.device) > plan.counts.unsqueeze(1) + R
        x = self.global_layers(x, src_key_padding_mask=pad)
        cls, z = x[:, 0], x[gi, pos]

        def per_node(head):
            return torch.full((N,), float("-inf"), device=h.device).index_copy(
                0, internal, head(z).squeeze(-1).float())

        if self.arch["value_token"] == "players":
            player = g.node_type[internal] == NodeType.PLAYER
            dec = (g.node_type[g.edge_child] == NodeType.LEAF) & (g.node_row[g.edge_child] == self.arch["decision_row"])
            own = torch.zeros(N, dtype=torch.bool, device=h.device)
            own[g.edge_parent[dec]] = True
            score = self.value_head(z[player]).squeeze(-1).float() * torch.where(own[internal[player]], 1.0, -1.0)
            value = torch.zeros(B, device=h.device).index_add(0, gi[player], score)
            value = value if self.arch["value_loss"] == "ce" else torch.tanh(value)
        else:
            value = self.value_head(z[g.node_type[internal] == NodeType.ROOT] if self.arch["value_token"] == "root" else cls).squeeze(-1)
        out = per_node(self.priority_head), per_node(self.target_head), self.binary_head(cls), value
        if self.arch["legality_weight"] <= 0:
            return out
        legality = per_node(self.legality_head)
        if self.arch["legality_heads"] == "split":  # target types read their own head
            legality = torch.where(g.node_type == NodeType.ABILITY, legality, per_node(self.target_legality_head))
        return out + (legality,)
