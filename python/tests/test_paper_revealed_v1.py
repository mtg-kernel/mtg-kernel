"""Synthetic Land Grant hand reveals on the private paper collector pipe."""

from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "python"), str(ROOT / "python/tools")]

try:
    import numpy as np
except ImportError:
    np = None
else:
    from mtg_kernel_rl.entity_graph_v1 import Action, feature_id
    from paper_ppo_v1.revealed import canonicalize


def hand(names, boolean=False):
    # The producer allocates the first occurrence of each shared feature
    # as it walks the known cards in arena order.
    ids = [0, feature_id("PLAYER"), feature_id("PLAYER")]
    edges = [(0, 1, "NONE"), (0, 2, "NONE")]
    leaves, cards = {}, {}
    for name in names:
        card = len(ids)
        ids.append(feature_id("CARD"))
        cards.setdefault(name, []).append(card)
        edges.append((2, card, "revealed"))
        for label, text in (("name", name), ("NONE", "Revealed")):
            if text not in leaves:
                leaves[text] = len(ids)
                ids.append(feature_id(text))
            edges.append((card, leaves[text], label))
    # A cycle and a nonzero numeric leaf outside the hand.
    edges.extend([(2, 1, "other"), (1, 2, "other"), (2, len(ids), "NONE")])
    ids.append(feature_id("LifeTotal"))
    parent, child, label = zip(*sorted(edges, key=lambda edge: edge[0]))
    candidates = [1, 0] if boolean else [i for name in sorted(cards) for i in cards[name]]
    array = lambda xs: np.asarray(xs, dtype="<i4")
    return dict(ids=array(ids), values=array([0] * (len(ids) - 1) + [19]),
                edge_parent=array(parent), edge_child=array(child),
                edge_label=array([feature_id(s) for s in label]),
                head=int(Action.CHOOSE_USE if boolean else Action.CHOOSE_TARGET),
                candidates=array(candidates))


@unittest.skipIf(np is None, "requires NumPy")
class RevealedHand(unittest.TestCase):
    def test_same_visible_multiset_and_live_rows(self):
        names = ["Tinder Wall", "Lotus Petal", "Tinder Wall"]
        a, b = hand(names), hand(names[1:] + names[:1])
        self.assertFalse(np.array_equal(a["ids"], b["ids"]))
        # The two Walls first occur in opposite orders. The first and last
        # actions point to the same copy and must keep distinct live rows.
        a["candidates"] = a["candidates"][[2, 0, 1, 2]]
        b["candidates"] = b["candidates"][[1, 0, 2, 1]]
        for state in (a, b):
            state["edge_child"].setflags(write=False)
        result = canonicalize(a)
        for other in (canonicalize(b), canonicalize(result)):
            for key in a:
                np.testing.assert_array_equal(result[key], other[key])
        self.assertEqual(len(result["ids"]), len(a["ids"]))
        self.assertEqual(len(result["edge_label"]), len(a["edge_label"]))
        self.assertEqual(result["values"][result["ids"] == feature_id("LifeTotal")].tolist(), [19])
        naming = result["edge_label"] == feature_id("name")
        labels = dict(zip(result["edge_parent"][naming], result["ids"][result["edge_child"][naming]]))
        rows = result["candidates"]
        self.assertEqual([labels[i] for i in rows],
                         [feature_id(n) for n in ("Tinder Wall", "Lotus Petal", "Tinder Wall", "Tinder Wall")])
        self.assertEqual(len(set(rows)), 3)
        self.assertEqual(rows[0], rows[-1])
        reveal = result["edge_label"] == feature_id("revealed")
        self.assertEqual([labels[i] for i in result["edge_child"][reveal]], sorted(map(feature_id, names)))

    def test_boolean_columns_and_different_public_name(self):
        a = canonicalize(hand(["Tinder Wall", "Lotus Petal"], boolean=True))
        b = canonicalize(hand(["Tinder Wall", "Land Grant"], boolean=True))
        self.assertEqual(a["candidates"].tolist(), [1, 0])
        self.assertFalse(np.array_equal(a["ids"], b["ids"]))

    def test_public_reference_to_one_of_two_identical_copies(self):
        snapshots = []
        for index in (0, 1):
            state = hand(["Lotus Petal"] * 2, boolean=True)
            card = state["edge_child"][state["edge_label"] == feature_id("revealed")][index]
            for field, value in (("edge_parent", 1), ("edge_child", card), ("edge_label", feature_id("other"))):
                state[field] = np.append(state[field], np.int32(value))
            snapshots.append(canonicalize(state))
        for key in snapshots[0]:
            np.testing.assert_array_equal(snapshots[0][key], snapshots[1][key])

    def test_no_relative_order(self):
        for names in ([], ["Tinder Wall"]):
            state = hand(names)
            self.assertIs(canonicalize(state), state)

    def test_invalid_binding_refuses(self):
        for mode in ("name", "owner", "detached"):
            state = hand(["Tinder Wall", "Lotus Petal"])
            if mode == "name":
                state["edge_label"][state["edge_label"] == feature_id("name")] = feature_id("NONE")
            elif mode == "owner":
                state["edge_parent"][list(state["edge_label"]).index(feature_id("revealed"))] = 1
            else:
                state["edge_child"][state["edge_child"] == len(state["ids"]) - 1] = 1
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                canonicalize(state)
