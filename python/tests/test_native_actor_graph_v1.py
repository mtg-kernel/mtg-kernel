"""Direct graph column parity shared with the native actor tests."""
from __future__ import annotations

import json
from pathlib import Path
import unittest

import torch

from mtg_kernel_rl.entity_graph_v1 import Action, Graph, Vocabulary, feature_id
from mtg_kernel_rl.entity_net_v1 import EntityNet, Example, FrozenScorer, backward_batch

CASES = Path(__file__).resolve().parents[2] / "data/actor_graph_v1/public_cases_v1.json"


class NativeActorGraphTests(unittest.TestCase):
    def setUp(self):
        self.records = json.loads(CASES.read_bytes())
        self.graphs = {}
        for name, case in self.records.items():
            self.assertEqual(case["profile"], "kernel-direct-actor-graph/v1")
            self.graphs[name] = Graph.read(case["record"], live_rows=case["live_rows"])

    def test_shared_columns_and_matching_legal_order(self):
        self.assertEqual(len(self.graphs), 9)
        self.assertEqual({g.action for g in self.graphs.values()}, set(Action))
        priority = self.graphs["priority"]
        names = {a: priority.ids[b] for a, b, label in priority.edges if label == feature_id("name")}
        self.assertEqual([names[i] for i in priority.rows], [feature_id("PassAbility"), feature_id("PlayLand")])
        self.assertNotIn(feature_id("Island"), priority.ids)
        self.assertNotIn(feature_id("Mountain"), priority.ids)
        for card in ("Island", "Mountain"):
            shown = self.graphs["known_" + card]
            self.assertIn(feature_id(card), shown.ids)
            self.assertIn(feature_id("KnownLibraryPosition"), shown.ids)
        target = self.graphs["targets"]
        self.assertEqual(target.rows, target.players[::-1])
        self.assertEqual(self.graphs["boolean"].rows, (1, 0))
        ordered = self.graphs["triggers"]
        self.assertEqual(len(set(ordered.rows)), 2)
        self.assertEqual(ordered.rows, tuple(reversed(self.records["triggers"]["record"]["policy_node"])))
        selected = [b for _, b, label in ordered.edges if label == feature_id("OrderedTrigger@0")]
        self.assertEqual(len(selected), 1)
        self.assertNotIn(selected[0], ordered.rows)

    def test_occurrence_order_and_partial_block(self):
        def linked(g, node, name):
            [result] = [b for a, b, label in g.edges if a == node and label == feature_id(name)]
            return result

        stack = self.graphs["stack_targets"]
        upper, lower = stack.rows
        self.assertGreater(upper, lower)
        self.assertEqual(linked(stack, upper, "CardSource"), linked(stack, lower, "CardSource"))
        self.assertEqual(stack.ids[upper], feature_id("STACK_OBJECT"))
        self.assertEqual(stack.ids[lower], feature_id("STACK_OBJECT"))

        combat = self.graphs["partial_block"]
        self.assertEqual(combat.rows, (0, 1))
        [(picked, assigned)] = [(a, b) for a, b, label in combat.edges if label == feature_id("PendingBlock@0")]
        self.assertEqual(assigned, linked(combat, 0, "CandidateAttacker"))
        current = linked(combat, 0, "CandidateBlocker")
        self.assertNotEqual(picked, current)
        self.assertEqual(linked(combat, current, "controller"), combat.players[0])
        self.assertEqual(linked(combat, assigned, "controller"), combat.players[1])
        for n, expected in ((picked, "Timberwatch Elf"), (assigned, "Goblin Bushwhacker"), (current, "Nyxborn Hydra")):
            self.assertEqual(combat.ids[linked(combat, n, "name")], feature_id(expected))

    def test_all_five_heads_score_in_order_and_update_together(self):
        with torch.random.fork_rng(devices=[]):
            torch.manual_seed(1249)
            graphs = list(self.graphs.values())
            vocab = Vocabulary.from_graphs(graphs, min_states=1)
            model = EntityNet(vocab, width=16, heads=2, hidden=32, leaf_dropout=0)
            scalar = FrozenScorer(model)
            batched = FrozenScorer(model, cache_rows=512)
            first = batched.score(graphs)
            repeat = batched.score(graphs[::-1])[::-1]
            self.assertGreater(batched.hits, 0)
            examples = []
            for graph, output, warm in zip(graphs, first, repeat, strict=True):
                alone = scalar.score([graph])[0]
                self.assertEqual(output.logits.numel(), len(graph.rows))
                for other in (alone, warm):
                    torch.testing.assert_close(output.logits, other.logits, rtol=1e-5, atol=2e-6)
                    torch.testing.assert_close(output.value, other.value, rtol=1e-5, atol=2e-6)
                examples.append(Example(graph, tuple(range(1, len(graph.rows) + 1)), 0.25))
            optimizer = torch.optim.Adam(model.parameters(), lr=1e-4)
            optimizer.zero_grad(set_to_none=True)
            self.assertTrue(torch.isfinite(backward_batch(model, examples)))
            optimizer.step()
            batched.refresh(model)
            self.assertEqual(batched.hits, 0)
            updated = batched.score(graphs)
            self.assertTrue(any(not torch.equal(a.value, b.value) for a, b in zip(first, updated, strict=True)))


if __name__ == "__main__":
    unittest.main()
