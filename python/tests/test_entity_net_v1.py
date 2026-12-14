from __future__ import annotations

import copy
import unittest

import torch

from mtg_kernel_rl.entity_graph_v1 import Action, DECIDER, Graph, GraphError, Kind, Vocabulary
from mtg_kernel_rl.entity_net_v1 import EntityNet, Example, FrozenScorer, Limits, Output, backward_batch
from test_entity_graph_v1 import graph, record


def reference(net, g):
    """Single state, no packing, masking or cache. Full self-attention on each neighborhood."""
    vectors = [net.type_embedding.weight[k] for k in g.kinds]
    for i, k in enumerate(g.kinds):
        if k == Kind.LEAF and g.ids[i] in net.vocab.leaves:
            row = net.vocab.leaves.index(g.ids[i])
            vectors[i] = vectors[i] + (net.embedding.weight[row] + g.values[i] / 20 * net.value_vector)
    for layers in net.local_layers:
        for kind in (Kind.PLAYER, Kind.PERMANENT, Kind.CARD, Kind.STACK_OBJECT, Kind.ABILITY, Kind.ROOT):
            after = list(vectors)
            for i, k in enumerate(g.kinds):
                if k != kind:
                    continue
                tokens = [vectors[i]]
                for owner, child, label in g.edges:
                    if owner != i or (g.kinds[child] == Kind.LEAF and g.ids[child] not in net.vocab.leaves):
                        continue
                    row = net.vocab.labels.index(label) + 1 if label in net.vocab.labels else 0
                    tokens.append(vectors[child] + net.edge_embedding.weight[row])
                after[i] = layers[kind.name](torch.stack(tokens)[None])[0, 0]
            vectors = after
    order = [i for i, kind in enumerate(g.kinds) if kind != Kind.LEAF]
    global_tokens = torch.stack([net.cls] + [vectors[i] for i in order])
    encoded = net.global_layers(global_tokens[None])[0]
    nodes = dict(zip(order, encoded[1:]))
    scores = [net.value_head(nodes[player])[0] for player in g.players]
    if g.action == Action.CHOOSE_USE:
        policy = net.binary_head(encoded[0])[list(g.rows)]
    else:
        head = net.target_head if g.action == Action.CHOOSE_TARGET else net.priority_head
        policy = torch.stack([head(nodes[i])[0] for i in g.rows])
    return Output(policy, torch.tanh(scores[0] - scores[1]))


class EntityNetTests(unittest.TestCase):
    def setUp(self):
        # Small independent deterministic weights. Do not change the suite's
        # global RNG state or spawn many CPU workers for tiny test matrices.
        state = torch.get_rng_state()
        threads = torch.get_num_threads()
        self.addCleanup(torch.set_rng_state, state)
        self.addCleanup(torch.set_num_threads, threads)
        torch.set_num_threads(1)
        torch.manual_seed(4517)
        self.graphs = [graph(action=a, extra=i, actor=1 + i % 2) for i, a in enumerate(Action)]
        self.vocab = Vocabulary.from_graphs(self.graphs, min_states=1)
        self.net = EntityNet(self.vocab, width=16, heads=4, hidden=32, leaf_dropout=0)

    def assert_scores(self, left, right):
        self.assertEqual(len(left), len(right))
        for actual, expected in zip(left, right):
            torch.testing.assert_close(actual.logits, expected.logits, rtol=1e-5, atol=2e-6)
            torch.testing.assert_close(actual.value, expected.value, rtol=1e-5, atol=2e-6)

    def test_every_head_matches_full_attention_without_batching(self):
        self.net.eval()
        expected = [reference(self.net, g) for g in self.graphs]
        outputs = self.net(self.graphs)
        self.assert_scores(outputs, expected)
        for g, output in zip(self.graphs, outputs):
            self.assertEqual(tuple(output.logits.shape), (len(g.rows),))
            self.assertTrue(-1 <= output.value.item() <= 1)
        self.assert_scores(FrozenScorer(self.net, limits=Limits(states=2)).score(self.graphs), expected)
        self.assert_scores(FrozenScorer(self.net).score(self.graphs[::-1]), expected[::-1])

    def test_legal_order_is_not_sorted_and_does_not_change_value(self):
        for g in self.graphs:
            other = Graph.read(record(action=g.action, actor=g.players[0], extra=len(g.ids) - 13),
                               live_rows=g.rows[::-1])
            x, y = self.net([g, other])
            torch.testing.assert_close(x.logits, y.logits.flip(0))
            torch.testing.assert_close(x.value, y.value)

    def test_unknown_leaves_and_edges_use_their_distinct_fallbacks(self):
        v = Vocabulary((DECIDER,), ())
        net = EntityNet(v, width=8, heads=2, hidden=16, leaf_dropout=0).eval()
        a, b = graph(life=1), graph(life=20)
        self.assert_scores(net([a, b]), [reference(net, a), reference(net, a)])
        self.assertTrue(torch.all(net.edge_embedding.weight[0] == 0))
        self.assertNotEqual(self.net([a])[0].value.item(), self.net([b])[0].value.item())

    def test_cache_reuses_only_current_local_inputs_and_current_weights(self):
        g = self.graphs[0]
        scorer = FrozenScorer(self.net, cache_rows=128)
        baseline = scorer.score([g])
        self.assertEqual(scorer.hits, 0)
        self.assert_scores(scorer.score([g]), baseline)
        self.assertEqual(scorer.hits, 18)
        old_hits = scorer.hits
        changed = graph(life=7)
        self.assert_scores(scorer.score([changed]), FrozenScorer(self.net).score([changed]))
        self.assertTrue(0 < scorer.hits - old_hits < 18)
        with torch.no_grad():
            self.net.priority_head[2].bias.add_(1)
            self.net.embedding.weight.mul_(2)
        self.assert_scores(scorer.score([g]), baseline)
        scorer.refresh(self.net)
        after = scorer.score([g])
        self.assertEqual(scorer.hits, 0)
        self.assert_scores(after, FrozenScorer(self.net).score([g]))
        self.assertFalse(torch.equal(after[0].logits, baseline[0].logits))
        tiny = FrozenScorer(self.net, cache_rows=1)
        self.assert_scores(tiny.score(self.graphs), FrozenScorer(self.net).score(self.graphs))
        self.assertLessEqual(len(tiny._cache.entries), 1)

    def test_memory_checks_use_padded_entities_plus_cls_and_reject_singletons(self):
        g = graph()
        larger = graph(extra=5)
        # Global widths 10 and 15. 2 * 15**2 > 449, but the unpadded sum is 325.
        self.assertEqual(Limits(pairs=449).slices([g, larger]), [slice(0, 1), slice(1, 2)])
        self.assertEqual(Limits(pairs=450).slices([g, larger]), [slice(0, 2)])
        for limits in (Limits(pairs=99), Limits(nodes=12), Limits(edges=12)):
            with self.assertRaisesRegex(GraphError, "single-state"):
                FrozenScorer(self.net, limits=limits).score([g])
        with self.assertRaisesRegex(GraphError, "splitting"):
            self.net([g, larger], limits=Limits(states=1))
        # Avoid constructing a global attention table for the reported failure.
        with self.assertRaisesRegex(GraphError, "graph 83"):
            Limits().slices([g] * 83 + [graph(extra=5224)])

    def test_microbatches_share_a_single_gradient_denominator(self):
        examples = [Example(g, tuple(range(len(g.rows))), (-1) ** i * 0.8)
                    for i, g in enumerate(self.graphs)]
        scalar = copy.deepcopy(self.net)
        batch_loss = backward_batch(self.net, examples)
        single_loss = backward_batch(scalar, examples, limits=Limits(states=1))
        torch.testing.assert_close(batch_loss, single_loss, rtol=1e-5, atol=2e-6)
        for a, b in zip(self.net.parameters(), scalar.parameters(), strict=True):
            torch.testing.assert_close(a.grad, b.grad, rtol=1e-4, atol=5e-6)
        for head in (self.net.priority_head, self.net.target_head, self.net.binary_head, self.net.value_head):
            self.assertGreater(head[2].weight.grad.abs().sum().item(), 0)

    def test_reject_oversize_before_accumulating_and_skip_forced_policy_loss(self):
        g = Graph.read(dict(record(), policy_node=[3]), live_rows=[3])
        example = Example(g, (1,), 1)
        oversized = Example(graph(extra=1), (2, 1), 0)
        with self.assertRaisesRegex(GraphError, "graph 1"):
            backward_batch(self.net, [example, oversized], limits=Limits(nodes=13))
        self.assertTrue(all(p.grad is None for p in self.net.parameters()))
        backward_batch(self.net, [example])
        self.assertIsNone(self.net.priority_head[2].weight.grad)
        self.assertIsNotNone(self.net.value_head[2].weight.grad)
        for visits, value in [((0,), 1), ((-1,), 1), ((1, 0), 0), ((1,), float("nan"))]:
            with self.assertRaises(GraphError):
                Example(g, visits, value)

    def test_replay_one_update_with_optimizer_and_shared_leaf_dropout(self):
        self.net.leaf_dropout = 0.3
        optimizer = torch.optim.Adam(self.net.parameters(), lr=0.0001)
        batch = [Example(g, tuple(range(1, len(g.rows) + 1)), 0.5) for g in self.graphs]

        def step():
            optimizer.zero_grad(set_to_none=True)
            loss = backward_batch(self.net, batch)
            optimizer.step()
            return loss

        step()
        model = copy.deepcopy(self.net.state_dict())
        adam = copy.deepcopy(optimizer.state_dict())
        generator = torch.get_rng_state()
        loss = step()
        weights = copy.deepcopy(self.net.state_dict())
        moments = copy.deepcopy(optimizer.state_dict())
        self.net.load_state_dict(model)
        optimizer.load_state_dict(adam)
        torch.set_rng_state(generator)
        torch.testing.assert_close(step(), loss, rtol=0, atol=0)
        current = self.net.state_dict()
        self.assertEqual(current.pop("_extra_state"), weights.pop("_extra_state"))
        torch.testing.assert_close(current, weights, rtol=0, atol=0)
        self.assertEqual(optimizer.state_dict()["param_groups"], moments["param_groups"])
        torch.testing.assert_close(optimizer.state_dict()["state"], moments["state"], rtol=0, atol=0)

    def test_same_size_different_vocabulary_must_be_refused(self):
        renamed = Vocabulary(self.vocab.leaves[::-1], self.vocab.labels)
        other = EntityNet(renamed, width=16, heads=4, hidden=32, leaf_dropout=0)
        original = other.cls.detach().clone()
        with self.assertRaisesRegex(GraphError, "vocabulary"):
            other.load_state_dict(self.net.state_dict())
        torch.testing.assert_close(original, other.cls, atol=0, rtol=0)
        with self.assertRaisesRegex(GraphError, "vocabulary"):
            other.load_state_dict({}, strict=False)
