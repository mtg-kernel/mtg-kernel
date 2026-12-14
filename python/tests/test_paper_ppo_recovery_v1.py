"""Synthetic server requests and byte arrays only. No training or CUDA work."""

from hashlib import sha256
import json
from pathlib import Path
import struct
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_ppo_recovery_v1 as recovery

try:
    import torch
except ImportError:
    torch = None


RECIPE = {"epochs": 2, "minibatch": 64, "ppo_clip": 0.2}


def request(n, *, net8=True):
    rows = []
    for i in range(n):
        # Three substeps of a single decision stay together.
        for j in range(3 if i == 0 else 1):
            rows.append({"group": i, "first": j == 0} if net8 else {"first": float(j == 0)})
    if net8:
        return {"op": "net8_train", "step": 0, "groups": n, "rows": rows}
    return {"op": "train", "batch": n, "rows": rows}


class CounterTests(unittest.TestCase):
    raw = struct.pack("<6f", 1.25, -2.5, 0, 0.25, 0.125, 0.5)
    key = sha256(raw[:8]).hexdigest()

    def test_each_pass_has_its_own_tail_and_decisions_are_whole(self):
        for n, expected in [(1, 2), (63, 2), (64, 2), (65, 4), (96, 4), (129, 6)]:
            with self.subTest(n=n):
                for net8 in (True, False):
                    self.assertEqual(recovery._next_step(request(n, net8=net8), 8), 8 + expected)

    def test_next_block_uses_true_count_with_the_restored_parameters_and_moments(self):
        first = recovery.net8_progress(
            request(65), self.raw, 2, {self.key: 4, "unused": 12}, 0, recipe=RECIPE)
        saved = json.loads(json.dumps(first))
        self.assertEqual(saved["block"], 1)
        self.assertEqual(recovery.net8_steps(saved, 1, self.raw, 2, recipe=RECIPE), {self.key: 4})
        header = dict(request(64), step=1)
        second = recovery.net8_progress(
            header, self.raw, 2, {self.key: 6}, first["adam_step"], recipe=RECIPE)
        self.assertEqual((second["block"], second["adam_step"]), (2, 6))
        for at in (0, 8, 16):
            changed = bytearray(self.raw)
            changed[at] ^= 1
            with self.assertRaises(ValueError):
                recovery.net8_steps(saved, 1, changed, 2, recipe=RECIPE)
        with self.assertRaises(ValueError):
            recovery.net8_steps(saved, 2, self.raw, 2, recipe=RECIPE)

    def test_same_step_count_cannot_hide_another_recipe(self):
        # 128/32 once and 128/64 twice both report 4 optimizer steps.
        args = (request(128), self.raw, 2, {self.key: 4}, 0)
        effective = dict(RECIPE)
        saved = recovery.net8_progress(*args, recipe=effective)
        effective["epochs"] = 1
        self.assertEqual(saved["recipe"], RECIPE)
        for bad in (dict(RECIPE, epochs=1, minibatch=32), dict(RECIPE, ppo_clip=0.1),
                    dict(RECIPE, minibatch=64.0), {}):
            with self.assertRaisesRegex(ValueError, "PPO settings"):
                recovery.net8_progress(*args, recipe=bad)
            with self.assertRaisesRegex(ValueError, "PPO settings"):
                recovery.net8_steps(saved, 1, self.raw, 2, recipe=bad)
            with self.assertRaisesRegex(ValueError, "PPO settings"):
                recovery.net8_steps(dict(saved, recipe=bad), 1, self.raw, 2, recipe=RECIPE)

    def test_wrong_map_and_ambiguous_counters_refused(self):
        for mapping in ({}, {self.key: 1}, {self.key: 2}, {self.key: 4.0},
                        {sha256(self.raw).hexdigest(): 4}):
            with self.assertRaises(ValueError):
                recovery.net8_progress(request(65), self.raw, 2, mapping, 0, recipe=RECIPE)
        with self.assertRaises(ValueError):
            recovery.net8_progress(request(65), self.raw[:-1], 2, {self.key: 4}, 0, recipe=RECIPE)
        with self.assertRaises(ValueError):
            recovery.net8_progress(
                dict(request(65), step=1), self.raw, 2, {self.key: 4}, 0, recipe=RECIPE)

    def test_reject_incomplete_or_misbound_decisions(self):
        for i, changes in [(0, {"first": False}), (0, {"first": 1}),
                           (1, {"group": 1}), (2, {"first": True})]:
            header = request(2)
            header["rows"][i].update(changes)
            with self.assertRaises(ValueError):
                recovery._next_step(header, 0)
        for bad in (True, -1, 0.5, 2.0, float("nan")):
            header = request(2, net8=False)
            header["rows"][1]["first"] = bad
            with self.assertRaises(ValueError):
                recovery._next_step(header, 0)
        with self.assertRaises(ValueError):
            recovery._next_step(dict(request(2, net8=False), batch=3), 0)


class DeviceDouble:
    """Exercise the second stream and ordinal check using an independent CPU stream."""
    device = "cuda:0"

    def __init__(self, stream):
        self.stream = stream

    def get_state(self):
        return self.stream.get_state()

    def set_state(self, state):
        self.stream.set_state(state)


@unittest.skipIf(torch is None, "PyTorch required for generator state checks")
class StreamTests(unittest.TestCase):
    def setUp(self):
        self.cpu = torch.Generator().manual_seed(73)
        self.gpu_double = DeviceDouble(torch.Generator().manual_seed(16))
        self.generators = (self.cpu, self.gpu_double)
        self.streams = {"cpu": self.cpu, "cuda": self.gpu_double,
                        "learner_device": "cuda:0", "recipe": RECIPE}
        self.container = b"MTGMZ1\0\0opaque"
        self.reply = {"state": sha256(self.container).hexdigest(), "adam_step": 4}
        self.header = request(65, net8=False)
        self.draw()
        saved = recovery.entity_progress(self.header, self.reply, self.container, 0, **self.streams)
        self.saved = json.loads(json.dumps(saved))

    def draw(self):
        return [torch.rand(48, generator=g).tolist() for g in (self.cpu, self.gpu_double.stream)]

    def restore(self, state=None):
        return recovery.entity_stream(state or self.saved, self.container, 4, **self.streams)

    def test_initial_identity_uses_loaded_weights_in_order_and_ignores_packaging(self):
        model = torch.nn.ParameterList([
            torch.nn.Parameter(torch.tensor([[1.25, -2.5]], dtype=torch.float32)),
            torch.nn.Parameter(torch.tensor([0.5], dtype=torch.float32)),
        ])
        expected = sha256(struct.pack("<3f", 1.25, -2.5, 0.5)).hexdigest()
        self.assertEqual(recovery.initial_parameters_sha256(model), expected)
        model.register_buffer("metadata", torch.tensor(42))
        self.assertEqual(recovery.initial_parameters_sha256(model), expected)
        with torch.no_grad():
            model[1].add_(1)
        self.assertNotEqual(recovery.initial_parameters_sha256(model), expected)
        with self.assertRaisesRegex(ValueError, "float32"):
            recovery.initial_parameters_sha256(model.double())
        with self.assertRaisesRegex(ValueError, "empty learner"):
            recovery.initial_parameters_sha256(torch.nn.Module())

    def test_runner_fixed_is_distinct_from_repeatable_trainer_starts(self):
        from mtg_kernel_rl.determinism import derive_model_init_seed
        from mtg_kernel_rl.model import (
            INITIALIZER_TRAINER_SEEDED_V1, KernelPolicyValueNet, ModelConfig,
        )
        from paper_paired_ppo_v1 import FIXED_NET8_SHA

        def parameters(**kwargs):
            model = KernelPolicyValueNet(ModelConfig(), configure_runtime=False, **kwargs)
            return recovery.initial_parameters_sha256(model)

        def fresh(seed):
            return parameters(initializer=INITIALIZER_TRAINER_SEEDED_V1,
                              initializer_seed=derive_model_init_seed(seed))

        self.assertEqual(parameters(), FIXED_NET8_SHA)
        first = fresh(0)
        self.assertNotEqual(FIXED_NET8_SHA, first)
        self.assertEqual(first, fresh(0))
        self.assertNotEqual(first, fresh(1))

    def test_default_generator_reproduces_the_next_dropout_mask(self):
        with torch.random.fork_rng(devices=[]):
            cpu = torch.default_generator
            cpu.manual_seed(895)
            values = torch.ones(512)
            runtime = {"cpu": cpu, "learner_device": values.device, "recipe": RECIPE}
            saved = recovery.entity_progress(self.header, self.reply, self.container, 0, **runtime)
            expected = torch.nn.functional.dropout(values, p=0.1)
            cpu.manual_seed(0)
            self.assertFalse(torch.equal(torch.nn.functional.dropout(values, p=0.1), expected))
            state = cpu.get_state()
            with recovery.entity_stream(saved, self.container, 4, **runtime):
                self.assertTrue(torch.equal(torch.nn.functional.dropout(values, p=0.1), expected))
            self.assertTrue(torch.equal(state, cpu.get_state()))

    def test_opponent_load_and_interruption_do_not_advance_the_saved_streams(self):
        expected, following = self.draw(), self.draw()
        self.cpu.manual_seed(0)
        self.gpu_double.stream.manual_seed(0)
        outside = self.draw()
        self.assertNotEqual(outside, expected)
        states = [g.get_state() for g in self.generators]
        with self.assertRaisesRegex(RuntimeError, "interrupted"):
            with self.restore():
                self.assertEqual(self.draw(), expected)
                raise RuntimeError("interrupted")
        next_raw = self.container + b"next"
        reply = {"state": sha256(next_raw).hexdigest(), "adam_step": 8}
        with self.restore():
            self.assertEqual(self.draw(), expected)
            successor = recovery.entity_progress(self.header, reply, next_raw, 4, **self.streams)
        with recovery.entity_stream(successor, next_raw, 8, **self.streams):
            self.assertEqual(self.draw(), following)
        for g, before in zip(self.generators, states, strict=True):
            self.assertTrue(torch.equal(g.get_state(), before))

    def test_both_operations_require_the_resolved_learner_device_and_effective_recipe(self):
        missing = dict(self.streams)
        del missing["cuda"]
        alternate = dict(RECIPE, ppo_clip=0.0)
        before = [g.get_state() for g in self.generators]
        for args in (missing, dict(self.streams, learner_device="cuda:1"),
                     dict(self.streams, learner_device="cuda"),
                     dict(self.streams, learner_device="cpu"),
                     dict(self.streams, recipe=alternate)):
            with self.assertRaises(ValueError):
                recovery.entity_progress(self.header, self.reply, self.container, 0, **args)
            with self.assertRaises(ValueError), recovery.entity_stream(
                    self.saved, self.container, 4, **args):
                self.fail("entered a stream with the wrong device or recipe")
        with self.assertRaisesRegex(ValueError, "PPO settings"), self.restore(
                dict(self.saved, recipe=alternate)):
            self.fail("ignored the published recipe")
        for g, state in zip(self.generators, before, strict=True):
            self.assertTrue(torch.equal(g.get_state(), state))

    def test_wrong_container_count_or_generator_is_refused(self):
        for reply in (dict(self.reply, adam_step=1), dict(self.reply, state="0" * 64)):
            with self.assertRaises(ValueError):
                recovery.entity_progress(self.header, reply, self.container, 0, **self.streams)
        bad_rng = dict(self.saved["rng"])
        bad_rng["cuda:0"] = "00"
        for bad in (dict(self.saved, state_sha256="0" * 64), dict(self.saved, adam_step=6),
                    dict(self.saved, rng={"cpu": "00"}), dict(self.saved, rng=bad_rng)):
            with self.assertRaises(ValueError), self.restore(bad):
                self.fail("entered a mismatched stream")
        self.gpu_double.device = "cuda:1"
        with self.assertRaises(ValueError), self.restore():
            self.fail("accepted a different device")


if __name__ == "__main__":
    unittest.main()
