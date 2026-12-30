"""Synthetic server requests and byte arrays only. No training or CUDA work."""

from hashlib import sha256
import json
from pathlib import Path
import struct
import sys
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_ppo_recovery_v1 as recovery
import paper_paired_ppo_v1 as study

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

    def manual_seed(self, seed):
        self.stream.manual_seed(seed)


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

    def test_paired_orders_depend_on_seed_and_block_and_leave_global_rng_alone(self):
        seed, other = study.TRAINING_SEEDS[:2]
        before = torch.default_generator.get_state()

        def batches(s, block, net8=True):
            header = request(65, net8=net8)
            if net8:
                header["step"] = block - 1
            return list(recovery.minibatches(s, block, header, recipe=RECIPE))

        actual = batches(seed, 1)
        self.assertEqual([len(b) for b in actual], [64, 1, 64, 1])
        self.assertEqual(actual, batches(seed, 1, False))
        self.assertEqual(actual, batches(seed, 1))
        self.assertNotEqual(actual, batches(other, 1))
        self.assertNotEqual(actual, batches(seed, 2))
        for epoch, key in enumerate((4452826650903053, 7143616800755679)):
            expected = torch.randperm(65, generator=torch.Generator().manual_seed(key))
            self.assertEqual(actual[2*epoch] + actual[2*epoch+1], expected.tolist())
        self.assertTrue(torch.equal(torch.default_generator.get_state(), before))
        with self.assertRaisesRegex(ValueError, "wrong net-8 block"):
            list(recovery.minibatches(seed, 2, request(65), recipe=RECIPE))

    def test_bind_the_consumed_batches_including_epoch_tails(self):
        seed = study.TRAINING_SEEDS[0]
        args = seed, 1, request(65)
        raw, key = CounterTests.raw, CounterTests.key
        progress = recovery.net8_progress(args[2], raw, 2, {key: 4}, 0, recipe=RECIPE)
        used = list(recovery.minibatches(*args, recipe=RECIPE))
        saved = recovery.bind_optimizer(*args, used, progress)
        digest = sha256(struct.pack("<130Q", *sum(used, []))).hexdigest()
        self.assertEqual(saved["optimizer"], {
            "orders_sha256": digest, "decisions": 65, "adam_step": 4,
            "shuffle_seeds": study.shuffle_seeds(seed, 1),
        })
        for bad in (used[2:] + used[:2], used[:-1], used + [[]], [sum(used, [])],
                    [used[0][::-1], *used[1:]]):
            with self.assertRaises(ValueError):
                recovery.bind_optimizer(*args, bad, progress)

    def test_seeded_dropout_continues_across_loads_and_interruption(self):
        seed, other = study.TRAINING_SEEDS[:2]
        # Match the leaf mask draw from the default device generator.
        with torch.random.fork_rng(devices=[]):
            cpu = torch.default_generator
            runtime = {"cpu": cpu, "learner_device": cpu.device, "recipe": RECIPE}
            independent = torch.Generator().manual_seed(study.dropout_seed(seed))
            before = cpu.get_state()

            def update(pair, block, previous, *, fail=False):
                raw = self.container + bytes([block-1])
                count = 4 * (block-1)
                with recovery.paired_entity_stream(pair, block, previous, raw, count, **runtime) as stream:
                    seen = list(recovery.minibatches(pair, block, self.header, recipe=RECIPE))
                    mask = torch.rand(512) >= 0.1
                    if fail:
                        raise RuntimeError("interrupted")
                    next_raw = self.container + bytes([block])
                    reply = {"state": sha256(next_raw).hexdigest(), "adam_step": count + 4}
                    progress = recovery.entity_progress(self.header, reply, next_raw, count, **runtime)
                    bound = recovery.bind_optimizer(pair, block, self.header, seen, progress, stream=stream)
                return mask, json.loads(json.dumps(bound))

            first, saved = update(seed, 1, None)
            self.assertTrue(torch.equal(first, torch.rand(512, generator=independent) >= 0.1))
            self.assertFalse(torch.equal(first, update(other, 1, None)[0]))
            self.assertTrue(torch.equal(cpu.get_state(), before))
            cpu.manual_seed(0)  # A separate server operation loaded another model.
            outside = cpu.get_state()
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                update(seed, 2, saved, fail=True)
            self.assertTrue(torch.equal(cpu.get_state(), outside))
            second, successor = update(seed, 2, saved)
            self.assertTrue(torch.equal(second, torch.rand(512, generator=independent) >= 0.1))
            self.assertEqual(saved["optimizer"]["rng_after_sha256"],
                             successor["optimizer"]["rng_before_sha256"])
            self.assertEqual(successor, update(seed, 2, saved)[1])
            for args in ((seed, 2, None), (seed, 1, saved), (other, 2, saved),
                         (seed, 3, saved), (seed, 51, saved),
                         (seed, 2, dict(saved, rng=successor["rng"]))):
                with self.assertRaises(ValueError):
                    update(*args)
            self.assertTrue(torch.equal(cpu.get_state(), outside))

    def test_first_entity_update_seeds_only_the_two_supplied_generators(self):
        before = [g.get_state() for g in self.generators]
        pair = study.TRAINING_SEEDS[0]
        with recovery.paired_entity_stream(pair, 1, None, self.container, 0, **self.streams):
            expected = torch.Generator().manual_seed(study.dropout_seed(pair))
            self.assertEqual(self.draw(), [torch.rand(48, generator=expected).tolist()] * 2)
        for g, state in zip(self.generators, before, strict=True):
            self.assertTrue(torch.equal(g.get_state(), state))

    def test_embedding_seed_applies_before_the_first_feature_is_added(self):
        import numpy as np

        base = {"d_model": 128, "embed_std": 0.02}
        net = torch.nn.Module()
        learner = SimpleNamespace(net=net, vocab=SimpleNamespace(ids=[1947300738]),
                                  edge_vocab=[], leaf_counts={}, label_counts={})

        def row(s):
            key = 0x4D5A45524F5F4645415455524553 + s
            rng = np.random.Generator(np.random.Philox(key=key, counter=1947300738))
            values = 0.02 * rng.standard_normal(128, dtype=np.float32)
            return torch.nn.Embedding.from_pretrained(torch.from_numpy(values).unsqueeze(0))

        digests = []
        for s in study.TRAINING_SEEDS:
            net.arch = dict(recovery.entity_architecture(s, base), decision_row=0)
            self.assertNotIn("embed_seed", base)
            net.embedding = row(s)
            result = recovery.check_entity_start(s, learner)
            self.assertEqual(result["entity_embedding_seed"], s)
            digests.append(result["initial_parameters_sha256"])
            net.embedding = row(0)  # Correct metadata, but the old constructor's first row.
            with self.assertRaisesRegex(ValueError, "initial decision row"):
                recovery.check_entity_start(s, learner)
        self.assertEqual(len(set(digests)), 9)
        self.assertEqual(sha256(study.canonical(digests).encode()).hexdigest(),
                         "c948960e07a91ea649e69ea1890e2d07c08fe06f392de5f08069126965fe4f54")
        net.arch["embed_seed"] = 0
        with self.assertRaisesRegex(ValueError, "embedding seed"):
            recovery.check_entity_start(study.TRAINING_SEEDS[-1], learner)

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

    def test_fixed_bias_rounding_reproduces_both_complete_payloads(self):
        from mtg_kernel_rl.model import KernelPolicyValueNet, ModelConfig

        model = KernelPolicyValueNet(ModelConfig(), configure_runtime=False)
        self.assertIn(recovery.initial_parameters_sha256(model), study.FIXED_NET8_DIGESTS)
        biases = [p for p in model.parameters() if p.shape == (64,)]
        self.assertEqual(len(biases), 14)

        # Specify each rounding in software, independently of torch.linspace.
        def f32(value):
            return struct.unpack("<f", struct.pack("<f", value))[0]

        left = f32(-0.05)
        step = f32(-2 * left / 63)

        def fixed_digest(round_product):
            # Evaluate from the nearer endpoint. A Python float holds the
            # product of this float32 step and a small integer exactly.
            half = [f32(left + round_product(i * step)) for i in range(32)]
            row = torch.tensor(half + [-x for x in reversed(half)], dtype=torch.float32, device="cpu")
            with torch.no_grad():
                for bias in biases:
                    bias.copy_(row)
            return recovery.initial_parameters_sha256(model)

        self.assertEqual(fixed_digest(f32), study.FIXED_NET8_SHA)
        self.assertEqual(fixed_digest(float), study.FIXED_NET8_SINGLE_ROUND_SHA)

    def test_runner_fixed_is_distinct_from_repeatable_trainer_starts(self):
        from mtg_kernel_rl.determinism import derive_model_init_seed
        from mtg_kernel_rl.model import (
            INITIALIZER_TRAINER_SEEDED_V1, KernelPolicyValueNet, ModelConfig,
        )

        def fresh(seed):
            model = KernelPolicyValueNet(ModelConfig(), configure_runtime=False,
                                         initializer=INITIALIZER_TRAINER_SEEDED_V1,
                                         initializer_seed=derive_model_init_seed(seed))
            return recovery.initial_parameters_sha256(model)

        first = fresh(0)
        self.assertNotIn(first, study.FIXED_NET8_DIGESTS)
        self.assertEqual(first, fresh(0))
        second = fresh(1)
        self.assertNotIn(second, study.FIXED_NET8_DIGESTS)
        self.assertNotEqual(first, second)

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
