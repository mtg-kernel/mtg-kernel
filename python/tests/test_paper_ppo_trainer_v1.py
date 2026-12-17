"""Small CPU fixtures only. No real opponent, game, device qualification or campaign."""

from copy import deepcopy
import io
import math
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "python"), str(ROOT / "python/tools")]
import paper_paired_ppo_v1 as study
from paper_ppo_v1 import store
from test_paper_ppo_collector_v1 import SEED, Stub, fixed, flat, graph, transcript

try:
    import torch
except ImportError:
    torch = None
else:
    from paper_ppo_v1 import collect, trainer
    from paper_ppo_v1.models import Learner, Opponent
    from paper_ppo_v1.update import Decision, Pick, loss, update


class Publication(unittest.TestCase):
    def test_interruption_bad_digest_and_no_clobber(self):
        data = b"parameters and optimizer"
        meta = dict(progress=dict(state_sha256=store.sha(data)))
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "endpoint"
            with patch.object(os, "link", side_effect=OSError("interrupted")), self.assertRaises(OSError):
                store.publish(path, meta, data)
            self.assertEqual(list(Path(root).iterdir()), [])
            pin = store.publish(path, meta, data)
            self.assertEqual(pin, store.publish(path, meta, data))
            with self.assertRaisesRegex(ValueError, "changed"):
                store.publish(path, dict(meta, block=2), data)
            self.assertEqual(store.restore(pin), (meta, data))
            path.write_bytes(path.read_bytes()[:-1])
            with self.assertRaisesRegex(ValueError, "changed"):
                store.restore(pin)


def decisions(model, case="priority", count=65):
    state = flat() if model.arm == "net8" else graph(case)
    logits = model.score([state])[0]["logits"]
    logp = torch.tensor(logits).log_softmax(0).tolist()
    return [Decision([Pick(state, i % 2, logp[i % 2])] * (3 if i == 0 else 1),
                     0.5 if i % 2 else -0.5, 1.0 if i % 3 else -1.0)
            for i in range(count)]


@unittest.skipIf(torch is None, "requires PyTorch")
class Learners(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.threads = torch.get_num_threads()
        torch.set_num_threads(1)

    @classmethod
    def tearDownClass(cls):
        torch.set_num_threads(cls.threads)

    def test_actual_loaded_parameters_must_match_the_separate_start(self):
        for arm in study.ARMS:
            model = Learner(arm, SEED, "cpu")
            row = trainer.checked_start(arm, SEED, "cpu")
            self.assertEqual(row["regenerated_parameters_sha256"], model.start["initial_parameters_sha256"])
            model.confirm_start(row["regenerated_parameters_sha256"])
            self.assertEqual(model.start, row)
            with torch.no_grad():
                next(model.net.parameters()).add_(1.0)
            with self.assertRaisesRegex(ValueError, "seeded start differs"):
                model.confirm_start(row["regenerated_parameters_sha256"])
        with self.assertRaisesRegex(ValueError, "checkpoint bytes"):
            Opponent("basilisk2", b"wrong release", "cpu")

    def test_all_heads_and_shared_indices_stay_in_live_order(self):
        model = Learner("entities", SEED, "cpu")
        states = [graph(case) for case in ("priority", "targets", "boolean", "amount", "triggers", "partial_block")]
        forward = model.score(states)
        reverse = model.score([dict(s, candidates=s["candidates"][::-1]) for s in states])
        for row, other in zip(forward, reverse, strict=True):
            self.assertEqual(row["logits"], list(reversed(other["logits"])))
            self.assertEqual(row["value"], other["value"])
        # Shared mana node, two possible tapped creatures. All three live
        # actions remain in the denominator even though two logits agree.
        shared = dict(states[0], candidates=[34, 34, 36])
        rows = model.score([shared])[0]["logits"]
        self.assertEqual(len(rows), 3)
        self.assertEqual(rows[0], rows[1])

    def test_flat_batched_forward_cannot_mix_games(self):
        model = Learner("net8", SEED, "cpu")
        a, b = flat(), flat()
        b["state"][0, 4] = 9.
        b["action_features"] = b["action_features"][:1]
        combined = model.score([a, b])
        for case, row in zip((a, b), combined, strict=True):
            alone = model.score([case])[0]
            torch.testing.assert_close(torch.tensor(row["logits"]), torch.tensor(alone["logits"]))
            self.assertAlmostEqual(row["value"], alone["value"], places=5)

    def test_raw_net8_values_survive_scoring_and_update(self):
        model = Learner("net8", SEED, "cpu")
        head = model.net.value_head[-1]
        with torch.no_grad():
            head.weight.zero_()
            for value in (-1.25, 1.25):
                head.bias.fill_(value)
                self.assertEqual(model.score([flat()])[0]["value"], value)
        update(model, decisions(model, count=2))
        self.assertEqual((model.block, model.step), (1, 2))

        with torch.no_grad():
            for invalid in (float("nan"), float("inf")):
                head.bias.fill_(invalid)
                with self.assertRaisesRegex(ValueError, "invalid policy output"):
                    model.score([flat()])

    def test_entity_value_still_has_a_tanh_bound(self):
        model = Learner("entities", SEED, "cpu")
        with patch.object(model, "predict", return_value=([torch.zeros(2)], torch.tensor([1.25]))):
            with self.assertRaisesRegex(ValueError, "invalid policy output"):
                model.score([graph()])

    def test_joint_ratio_clips_once_and_only_the_first_value_trains(self):
        # New joint 1/4 vs old 1/8. First policy term -1.2, second +1,
        # value terms (0-1)^2 and (0+1)^2. Forced row has log-probability zero.
        old = -math.log(8) / 2
        groups = [Decision([Pick({}, 1, old), Pick({}, 0, old)], 1, 1),
                  Decision([Pick({}, 0, 0)], -1, -1)]
        v = torch.tensor([0., 99., 0.], requires_grad=True)
        result = loss([torch.zeros(2), torch.zeros(2), torch.zeros(1)], v, groups)
        self.assertAlmostEqual(result.item(), 0.4, places=6)
        result.backward()
        self.assertEqual(v.grad.tolist(), [-0.5, 0.0, 0.5])

    def test_both_adam_layouts_resume_exactly_and_keep_epoch_tails(self):
        from paper_supervisor_v1.worker import check_restore

        for arm in study.ARMS:
            with self.subTest(arm=arm):
                model = Learner(arm, SEED, "cpu")
                before = torch.default_generator.get_state()
                update(model, decisions(model))
                self.assertTrue(torch.equal(torch.default_generator.get_state(), before))
                self.assertEqual((model.block, model.step), (1, 4))
                one = model.saved
                if arm == "net8":
                    self.assertEqual(model.net.scorer[2].bias.item(), model.anchor)
                else:
                    size = len(model.entity.vocab)
                    self.assertGreater(size, 1)
                restored = Learner(arm, SEED, "cpu")
                with self.assertRaisesRegex(ValueError, "wrong optimizer publication"):
                    restored.restore(1, one, model.container[:-1] + bytes([model.container[-1] ^ 1]))
                restored.restore(1, one, model.container)
                check_restore(restored)
                update(model, decisions(model, "known_Island", 11))
                update(restored, decisions(restored, "known_Island", 11))
                self.assertEqual((restored.block, restored.step), (2, 6))
                self.assertEqual(restored.saved, model.saved)
                self.assertEqual(store.sha(restored.container), store.sha(model.container))
                next(iter(restored.opt.state.values()))["exp_avg"].add_(1.0)
                with self.assertRaisesRegex(ValueError, "restore differs"):
                    check_restore(restored)
                if arm == "entities":
                    self.assertGreater(len(restored.entity.vocab), size)
                run = dict(arm=arm, training_seed=SEED, publications=[one, restored.saved])
                study.check_optimizer(run, {}, set())

    def test_compressed_rows_preserve_both_updates_vocab_and_rng(self):
        from paper_ppo_v1.retained import Store
        for arm in study.ARMS:
            with self.subTest(arm=arm):
                a, b = (Learner(arm, SEED, "cpu") for _ in range(2))
                inputs = decisions(a)
                payloads = Store(128 << 20)
                packed = [Decision([Pick(payloads.keep(p.state), p.selected, p.log_probability)
                                    for p in d.picks], d.advantage, d.target) for d in inputs]
                self.assertLess(payloads.retained, payloads.raw)
                update(a, inputs)
                update(b, packed)
                self.assertEqual(a.saved, b.saved)
                self.assertEqual(a.container, b.container)

    def test_live_batch_counts_against_the_same_tensor_limit(self):
        from paper_ppo_v1.retained import Store, materialize
        from paper_ppo_v1.protocol import INTS
        import numpy as np

        state = flat()
        state["object_features"] = np.zeros((0, 98), "<f4")
        state["state"][0, 0] = -0.0
        for name in INTS:
            state[name] = np.zeros(0, dtype="<i8")
        store_rows = Store(100_000)
        row = store_rows.keep(state)
        restored, = materialize([row])
        for key, value in state.items():
            self.assertEqual((value.shape, value.dtype, value.tobytes()),
                             (restored[key].shape, restored[key].dtype, restored[key].tobytes()))
        store_rows.limit = row.size * 2 + store_rows.retained - 1
        with self.assertRaisesRegex(ValueError, "byte limit"):
            materialize([row, row])

    def test_interruption_does_not_consume_dropout_or_publish_progress(self):
        model = Learner("entities", SEED, "cpu")
        data = decisions(model, count=2)
        before = torch.default_generator.get_state()
        with patch.object(model, "apply", side_effect=InterruptedError), self.assertRaises(InterruptedError):
            update(model, data)
        self.assertTrue(torch.equal(torch.default_generator.get_state(), before))
        self.assertIsNone(model.saved)

    def test_growth_retains_moments_and_zeros_new_rows(self):
        model = Learner("entities", SEED, "cpu")
        update(model, decisions(model, count=11))
        old = deepcopy(model.opt.state[model.net.embedding.weight])
        model.grow([graph("known_Mountain")] * 11)
        grown = model.opt.state[model.net.embedding.weight]
        self.assertEqual(old["step"], grown["step"])
        for name in ("exp_avg", "exp_avg_sq"):
            n = len(old[name])
            self.assertGreater(len(grown[name]), n)
            self.assertTrue(torch.equal(old[name], grown[name][:n]))
            self.assertEqual(grown[name][n:].abs().sum().item(), 0.0)

    def test_synthetic_complete_block_publishes_and_replays_one_primary_file(self):
        # Exercise the actual orchestration, learner and optimizer. The native
        # process and reference opponent alone are doubles. No game is played.
        def synthetic(_binary, plan, policies, limit, progress):
            return collect.exchange(transcript(plan), io.BytesIO(), plan, policies, limit, progress)

        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "synthetic"
            path.write_bytes(b"fixture")
            stub = Stub()
            stub.source = fixed("g115")
            start = Learner("net8", SEED, "cpu").start
            start["regenerated_parameters_sha256"] = start["initial_parameters_sha256"]
            run = trainer.Run(store.Pin(path, store.file_digest(path)), "a" * 64, start, 64, "cpu", 128 << 20)
            args = dict(current=None, previous=None, g115=path)
            endpoint = path.with_name("primary")
            with patch.object(trainer, "collect", side_effect=synthetic), patch.object(trainer, "Opponent", return_value=stub):
                phases = []
                report = run.block(1, **args, output=endpoint, progress=lambda phase, **kw: phases.append(phase))
                self.assertEqual([p for p in phases if p != "collection"], ["collect", "update", "publish"])
                self.assertEqual(report["games"], 1620)
                self.assertEqual(report["optimizer"]["adam_step"], 52)
                self.assertEqual(report["optimizer"]["decisions"], 1620)
                pin = store.Pin(endpoint, report["checkpoint"])
                self.assertEqual(report, run.block(1, **args, output=None, replay=pin))
                with self.assertRaisesRegex(ValueError, "wrong publication or block"):
                    run.block(3, current=pin, previous=pin, g115=path, output=path.with_name("wrong"))
                with self.assertRaisesRegex(ValueError, "wrong optimizer publication"):
                    model = Learner("net8", study.TRAINING_SEEDS[1], "cpu")
                    record, container = store.restore(pin)
                    model.restore(1, record["progress"], container)


if __name__ == "__main__":
    unittest.main()
