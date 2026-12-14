"""Synthetic server requests and byte arrays only. No training or CUDA work."""

from hashlib import sha256
import json
from pathlib import Path
import struct
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_ppo_recovery_v1 as recovery

try:
    import torch
except ImportError:
    torch = None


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
        first = recovery.net8_progress(request(65), self.raw, 2, {self.key: 4, "unused": 12}, 0)
        saved = json.loads(json.dumps(first))
        self.assertEqual(saved["block"], 1)
        self.assertEqual(recovery.net8_steps(saved, 1, self.raw, 2), {self.key: 4})
        header = dict(request(64), step=1)
        second = recovery.net8_progress(header, self.raw, 2, {self.key: 6}, first["adam_step"])
        self.assertEqual((second["block"], second["adam_step"]), (2, 6))
        for at in (0, 8, 16):
            changed = bytearray(self.raw)
            changed[at] ^= 1
            with self.assertRaises(ValueError):
                recovery.net8_steps(saved, 1, changed, 2)
        with self.assertRaises(ValueError):
            recovery.net8_steps(saved, 2, self.raw, 2)

    def test_wrong_map_and_ambiguous_counters_refused(self):
        for mapping in ({}, {self.key: 1}, {self.key: 2}, {self.key: 4.0},
                        {sha256(self.raw).hexdigest(): 4}):
            with self.assertRaises(ValueError):
                recovery.net8_progress(request(65), self.raw, 2, mapping, 0)
        with self.assertRaises(ValueError):
            recovery.net8_progress(request(65), self.raw[:-1], 2, {self.key: 4}, 0)
        with self.assertRaises(ValueError):
            recovery.net8_progress(dict(request(65), step=1), self.raw, 2, {self.key: 4}, 0)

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
        self.streams = {"cpu": self.cpu, "cuda": self.gpu_double}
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

    def test_default_generator_reproduces_the_next_dropout_mask(self):
        with torch.random.fork_rng(devices=[]):
            cpu = torch.default_generator
            cpu.manual_seed(895)
            values = torch.ones(512)
            saved = recovery.entity_progress(self.header, self.reply, self.container, 0, cpu=cpu)
            expected = torch.nn.functional.dropout(values, p=0.1)
            cpu.manual_seed(0)
            self.assertFalse(torch.equal(torch.nn.functional.dropout(values, p=0.1), expected))
            state = cpu.get_state()
            with recovery.entity_stream(saved, self.container, 4, cpu=cpu):
                self.assertTrue(torch.equal(torch.nn.functional.dropout(values, p=0.1), expected))
            self.assertTrue(torch.equal(state, cpu.get_state()))

    def test_opponent_load_and_interruption_do_not_advance_the_saved_streams(self):
        expected, following = self.draw(), self.draw()
        self.cpu.manual_seed(0)
        self.gpu_double.stream.manual_seed(0)
        outside = self.draw()
        self.assertNotEqual(outside, expected)
        states = [g.get_state() for g in self.streams.values()]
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
        for g, before in zip(self.streams.values(), states, strict=True):
            self.assertTrue(torch.equal(g.get_state(), before))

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
