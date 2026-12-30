"""Float64 reference for the native CPU model. Only synthetic public inputs."""
import hashlib
import json
from pathlib import Path
import unittest

import torch

from mtg_kernel_rl.entity_graph_v1 import Graph, Vocabulary
from mtg_kernel_rl.entity_net_v1 import EntityNet, Example, backward_batch


DATA = Path(__file__).resolve().parents[2] / "data/actor_graph_v1"
REFERENCE = DATA / "native_reference_v1.json"


def evaluate():
    cases = json.loads((DATA / "public_cases_v1.json").read_bytes())
    graphs = [Graph.read(cases[name]["record"], live_rows=cases[name]["live_rows"]) for name in sorted(cases)]
    vocab = Vocabulary.from_graphs(graphs, min_states=1)
    with torch.random.fork_rng(devices=[]):
        net = EntityNet(vocab, width=8, heads=2, hidden=12, leaf_dropout=0).double()
    layout = hashlib.sha256()
    offset = 0
    with torch.no_grad():
        for name, param in net.named_parameters():
            layout.update(f"{name} {list(param.shape)}\n".encode("ascii"))
            # Exactly representable in both formats, independent of RNG libraries.
            i = torch.arange(offset + 1, offset + 1 + param.numel(), dtype=torch.int64)
            bits = ((i * 2654435761) ^ (i * 2246822519 >> 13)) & 127
            param.copy_(((bits.double() - 63.5) / 512).reshape(param.shape))
            if "norm" in name and name.endswith(".weight"):
                param.add_(1)
            offset += param.numel()
        net.edge_embedding.weight[0].zero_()
        outputs = net(graphs)
    examples = [Example(g, tuple(range(1, len(g.rows) + 1)), (i-4)/4) for i, g in enumerate(graphs)]
    loss = backward_batch(net, examples)
    gradients = []
    for param in net.parameters():
        grad = param.grad.flatten() if param.grad is not None else torch.zeros_like(param).flatten()
        gradients.append(grad)
    return dict(cases=sorted(cases), tensors_sha256=layout.hexdigest(), parameters=offset,
                logits=[o.logits.tolist() for o in outputs], values=[o.value.item() for o in outputs],
                loss=loss.item()), gradients


def reference():
    result, gradients = evaluate()
    probes = []
    for g in gradients:
        peak = int(g.abs().argmax())
        probes.append([peak, g[peak].item(), g.norm().item()])
    return dict(result, gradient_probes=probes)


class NativeReferenceTests(unittest.TestCase):
    def test_every_head_and_tensor_against_shared_fixture(self):
        expected = json.loads(REFERENCE.read_bytes())
        actual, gradients = evaluate()
        for key in ("cases", "tensors_sha256", "parameters"):
            self.assertEqual(actual[key], expected[key])
        self.assertEqual(len(gradients), len(expected["gradient_probes"]))
        for grad, (i, value, norm) in zip(gradients, expected["gradient_probes"], strict=True):
            self.assertAlmostEqual(grad[i].item(), value, delta=1e-8)
            self.assertAlmostEqual(grad.norm().item(), norm, delta=1e-8)
        for x, y in zip(actual["logits"], expected["logits"], strict=True):
            for a, b in zip(x, y, strict=True):
                self.assertAlmostEqual(a, b, delta=1e-8)
        for a, b in zip(actual["values"], expected["values"], strict=True):
            self.assertAlmostEqual(a, b, delta=1e-8)
        self.assertAlmostEqual(actual["loss"], expected["loss"], delta=1e-8)
