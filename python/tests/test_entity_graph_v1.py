"""Small independent entity graphs, with live order different from record order."""
from __future__ import annotations

import unittest

from mtg_kernel_rl.entity_graph_v1 import Action, DECIDER, Graph, GraphError, Vocabulary, feature_id


def record(*, action=Action.PRIORITY, actor=1, life=17, extra=0):
    # 0 root, 1-2 players, 3-4 duplicate-looking ability occurrences, 5 card,
    # 6-7 attacking/blocking permanents, 8 stack. Include a cycle: neither
    # member of a same-stage pair should see the new version of the other.
    ids = [0] + [feature_id(k) for k in
                 ("PLAYER", "PLAYER", "ABILITY", "ABILITY", "CARD", "PERMANENT", "PERMANENT", "STACK_OBJECT")]
    links = [(0, 8, "DecisionSource"), (3, 5, "source"), (4, 6, "source"), (5, 1, "owner"),
             (6, 7, "blocked"), (7, 6, "attachment"), (8, 7, "TARGET@0"), (8, 2, "controller")]
    ids.extend([DECIDER, feature_id("LifeTotal"), feature_id("player"), feature_id("Island")])
    values = [0] * len(ids)
    values[10] = life
    links += [(actor, 9, "NONE"), (1, 10, "NONE"), (1, 11, "name"), (2, 11, "name"), (5, 12, "name")]
    for i in range(extra):
        links.append((0, len(ids), "ChoicePile"))
        ids.append(feature_id("ABILITY"))
        values.append(0)
    candidates = [3, 4]
    if action == Action.CHOOSE_TARGET:
        candidates = [1, 7, 8]
    if action == Action.CHOOSE_USE:
        candidates = []
    return {"action_type": int(action), "indices": ids, "values": values, "policy_node": candidates,
            "edge_parent": [p for p, _, _ in links], "edge_child": [c for _, c, _ in links],
            "edge_label": [feature_id(name) for _, _, name in links]}


def graph(**options):
    source = record(**options)
    return Graph.read(source, live_rows=(source["policy_node"] or [0, 1])[::-1])


class GraphTests(unittest.TestCase):
    def test_xmage_v2_golden_names(self):
        # Independently checked with Java 23 long arithmetic and UTF-8 byte
        # packing per WillWroble/mage 9a2bcee5, StateEncoder.java:823-850.
        for name, expected in (("DecisionSource", 2010485505), ("CandidateChoice", 2129764260),
                               ("TriggerOrderOptionPile", 1349562452), ("TARGET@0", 1247051105),
                               ("StopChoosing", 2144963772), ("Lórien Revealed", 1452262886),
                               ("Lo\u0301rien Revealed", 1241253186)):
            self.assertEqual(feature_id(name), expected)

    def test_candidate_and_player_order_comes_from_the_live_decision(self):
        source = record(actor=2)
        ordered = Graph.read(source, live_rows=[4, 3])
        source["policy_node"].clear()
        self.assertEqual(ordered.rows, (4, 3))
        self.assertEqual(ordered.players, (2, 1))
        self.assertEqual(graph(action=Action.CHOOSE_USE).rows, (1, 0))
        self.assertEqual(graph(action=Action.CHOOSE_TARGET).rows, (8, 7, 1))
        for action in (Action.CHOOSE_NUM, Action.MAKE_CHOICE):
            self.assertEqual(graph(action=action).rows, (4, 3))

    def test_no_fallback_to_a_different_policy_or_head(self):
        for order in ([], [3], [3, 3], [3, 5], [3, -1], [True, 3]):
            with self.assertRaises(GraphError):
                Graph.read(record(), live_rows=order)
        for order in ([0, 0], [0, 2], [False, True]):
            with self.assertRaises(GraphError):
                Graph.read(record(action=Action.CHOOSE_USE), live_rows=order)
        for node in (0, 1, 5, 9, -1, 99):
            with self.assertRaises(GraphError):
                Graph.read(dict(record(), policy_node=[node]), live_rows=[node])
        for code in (True, 2, 6):
            with self.assertRaises(GraphError):
                Graph.read(dict(record(), action_type=code), live_rows=[3, 4])

    def test_invalid_edges_roles_and_columns(self):
        for field, offset, bad in (("edge_child", 0, -1), ("edge_parent", 0, 13),
                                   ("edge_parent", 0, 9), ("indices", 9, 42),
                                   ("values", 1, 1), ("edge_parent", 8, 0)):
            with self.subTest(field=field, bad=bad):
                source = record()
                source[field][offset] = bad
                with self.assertRaises(GraphError):
                    Graph.read(source, live_rows=[4, 3])
        for p, c in [(2, 9), (0, 8)]:
            source = record()
            source["edge_parent"].append(p)
            source["edge_child"].append(c)
            source["edge_label"].append(0)
            with self.assertRaises(GraphError):
                Graph.read(source, live_rows=[4, 3])
        for key in record():
            source = record()
            del source[key]
            with self.assertRaises(GraphError):
                Graph.read(source, live_rows=[4, 3])

    def test_vocabulary_counts_states_not_repeated_edges(self):
        source = record()
        source["indices"][11] = feature_id("rare")
        rare = Graph.read(source, live_rows=[3, 4])
        v = Vocabulary.from_graphs([rare, graph()], min_states=2)
        self.assertNotIn(feature_id("rare"), v.leaves)
        self.assertIn(DECIDER, v.leaves)
        for ids in ((), (DECIDER, DECIDER), (DECIDER, 0)):
            with self.assertRaises(GraphError):
                Vocabulary(ids, ())
