"""Remove draw-order information from the entity learner's known opponent hand."""

import numpy as np

from mtg_kernel_rl.entity_graph_v1 import Action, feature_id

REVEALED = feature_id("revealed")
NAME = feature_id("name")
CARD = feature_id("CARD")
PLAYER = feature_id("PLAYER")


def canonicalize(state: dict) -> dict:
    """Reorder only revealed siblings, then number the rooted graph by first visit.

    The native knowledge ledger is ordered by object ID, allocated in the
    original shuffle order. Reordering edges alone would leave that order in
    node numbers, including the order of first appearance of shared leaves.
    """
    labels = state["edge_label"]
    revealed = np.flatnonzero(labels == REVEALED)
    if len(revealed) < 2:
        return state

    ids, parents = state["ids"], state["edge_parent"]
    children = state["edge_child"].tolist()
    owner = parents[revealed[0]]
    if ids[owner] != PLAYER or not np.all(parents[revealed] == owner):
        raise ValueError("expected one revealed opponent hand")
    edges = [[] for _ in range(len(ids))]
    for i, parent in enumerate(parents.tolist()):
        edges[parent].append(i)

    # Copies have the same public name. An offered copy is distinguished
    # by its first live action row, never by its old node number.
    candidates = state["candidates"]
    boolean = state["head"] == Action.CHOOSE_USE
    offered = {}
    if not boolean:
        for i, node in enumerate(candidates.tolist()):
            offered.setdefault(node, i)

    # A public reference from elsewhere in the graph also distinguishes
    # copies. Rank it without following any of the hand's reveal edges.
    public = {0: 0}
    queue = [0]
    for node in queue:
        for i in edges[node]:
            child = children[i]
            if labels[i] != REVEALED and child not in public:
                public[child] = len(queue)
                queue.append(child)

    def public_key(card):
        names = [ids[children[i]] for i in edges[card] if labels[i] == NAME]
        if ids[card] != CARD or len(names) != 1:
            raise ValueError("expected a named revealed card")
        return names[0], offered.get(card, len(candidates)), public.get(card, len(ids))

    cards = sorted((children[i] for i in revealed), key=public_key)
    for i, card in zip(revealed, cards, strict=True):
        children[i] = card

    # Preserve every other sibling order, including numbered choices. Visit
    # cycles and shared nodes once, but keep every incoming edge.
    order, edge_order = [0], []
    rank = [-1] * len(ids)
    rank[0] = 0
    for node in order:
        edge_order.extend(edges[node])
        for i in edges[node]:
            child = children[i]
            if rank[child] < 0:
                rank[child] = len(order)
                order.append(child)
    if len(order) != len(ids):
        raise ValueError("unreachable node in revealed hand graph")
    remap = np.asarray(rank, dtype=state["edge_child"].dtype)
    return dict(state, ids=ids[order], values=state["values"][order],
                edge_child=remap[children][edge_order], edge_parent=remap[parents[edge_order]],
                edge_label=labels[edge_order],
                candidates=candidates if boolean else remap[candidates])
