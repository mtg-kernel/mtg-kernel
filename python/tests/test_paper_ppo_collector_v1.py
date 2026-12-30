"""No play. Native first-packet checks and synthetic transcripts for RL 06."""

from dataclasses import replace
from functools import lru_cache
import io
import json
import os
from pathlib import Path
import struct
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "python"), str(ROOT / "python/tools")]
import paper_paired_ppo_v1 as study
from paper_ppo_v1 import protocol

try:
    import torch
except ImportError:
    torch = None
else:
    import numpy as np
    from paper_ppo_v1.collect import decode, exchange
    from paper_ppo_v1.net8 import WIDTHS

SEED = study.TRAINING_SEEDS[0]
FIRST = {"net8": "039e4607883ce1f88daa6bd7c8cd7d3981fdfa8132b93f414e063c0a65d869f5",
         "entities": "ae7182a245e1f4cbde03c00aff88084a5c8a90d5ea81abd61d544448b780bceb"}


def fixed(role):
    return {"checkpoint": {"sha256": study.REBOUND[role]}}


@lru_cache(maxsize=3)
def training(arm):
    return protocol.Schedule.training(arm, SEED, 1, {(SEED, arm, 0): {}}, fixed("g115"), 64)


class Schedules(unittest.TestCase):
    def test_registered_native_keys(self):
        for arm in study.ARMS:
            plan = training(arm)
            self.assertEqual(plan.config["schedule_sha256"], FIRST[arm])
            self.assertEqual(len(plan.entries), 1620)
        dev = protocol.Schedule.development("entities", "basilisk2", fixed("basilisk2"), 1, 2)
        self.assertEqual(dev.config["schedule_sha256"],
                         "6a4bf9adea8685e07a911f4c47bc93c1c19c417329840ca7e5cd6e19d81d02cf")
        self.assertEqual(len(dev.entries), 972)
        self.assertTrue(all(e.combat == ("legacy", "xmage") for e in dev.entries))
        with self.assertRaisesRegex(ValueError, "width"):
            protocol.Schedule.development("net8", "g115", fixed("g115"), 0, 0)

    @unittest.skipUnless(os.environ.get("MTG_KERNEL_PAPER_TRAINER_BIN"), "requires native collector")
    def test_real_initial_menus_without_scoring_or_acting(self):
        binary = os.environ["MTG_KERNEL_PAPER_TRAINER_BIN"]
        for arm in study.ARMS:
            plan = training(arm)
            digest, rows, payload = protocol.check_first(binary, plan)
            self.assertEqual(digest, protocol.check_first(binary, plan)[0])
            self.assertEqual({r["head"] is None for r in rows}, {True} if arm == "net8" else {True, False})
            if torch is not None:
                for row, arrays in zip(rows, protocol.packet_arrays(rows, payload), strict=True):
                    decode(row, arrays)

    def test_short_frames_and_trailing_payload_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "incomplete"):
            protocol.read(io.BytesIO(protocol.framed({"x": 1})[:-1]))
        with self.assertRaisesRegex(ValueError, "invalid packet size"):
            protocol.read(io.BytesIO(struct.pack("<I", protocol.MAX_PACKET + 1)))
        with self.assertRaisesRegex(ValueError, "trailing"):
            list(protocol.packet_arrays([], b"extra"))


def graph(case="priority"):
    data = json.loads((ROOT / "data/actor_graph_v1/public_cases_v1.json").read_bytes())[case]
    record = data["record"]
    return dict(ids=record["indices"], values=record["values"], head=record["action_type"],
                edge_child=record["edge_child"], edge_parent=record["edge_parent"],
                edge_label=record["edge_label"], candidates=data["live_rows"])


def flat():
    result = {k: np.zeros((1, w), "<f4") for k, w in WIDTHS.items()}
    result.update({k: np.zeros(1, "<i8") for k in protocol.INTS})
    result["action_features"] = np.zeros((2, 195), "<f4")
    result["action_features"][1, 0] = 1
    result["object_card_ids"][0] = 1
    return result


def encoded(state):
    fields = protocol.GRAPH if "head" in state else protocol.FLOATS + protocol.INTS
    data = bytearray()
    for k in fields:
        a = np.asarray(state[k], "<i4" if k in protocol.GRAPH else "<f4" if k in protocol.FLOATS else "<i8")
        data += struct.pack("<I", a.size) + a.tobytes()
    return data


class Stub:
    def __init__(self, value=0.0):
        self.value = value

    def score(self, states):
        for state in states:
            if set(state) & {"opening", "actor", "game", "role", "deal_seed", "deal_sha256"}:
                raise AssertionError("private metadata reached the scorer")
        return [dict(value=self.value, logits=[0., self.value]) for _ in states]


def transcript(plan, change=None):
    """Invent exactly one opponent prompt and two learner substeps per entry."""
    data, receipts, targets = bytearray(), [], []
    wire = {"xmage": encoded(graph()), "legacy": encoded(flat())}
    count = 0
    selected = []
    training_job = plan.config["job"]["kind"] == "training"
    width = plan.config["width"]
    for start in range(0, len(plan.entries), width):
        group = plan.entries[start:start + width]
        for step in range(3):
            rows, payload = [], bytearray()
            for i, entry in enumerate(group, start):
                learner = entry.opening["learner_seat"]
                actor = 1 - learner if step == 0 else learner
                combat = entry.combat[actor]
                rows.append(dict(game=i, actor=actor, step=step, physical=int(step > 0),
                                 role=entry.opponent if step == 0 else "current",
                                 substep=max(0, step - 1), count=1 if step == 0 else 2,
                                 actions=2, head=0 if combat == "xmage" else None))
                payload.extend(wire[combat])
            header = dict(round=count, rows=rows, selected=selected, bytes=len(payload))
            if change:
                change(header)
            data += protocol.framed(header) + payload
            count += 1
            selected = [step % 2] * len(group)
        for entry in group:
            steps = [1, 1]
            steps[entry.opening["learner_seat"]] = 2
            receipts.append(dict(opening=entry.opening.copy(), steps=steps, decisions=[1, 1], reward=1))
            if training_job:
                targets.append([0.25, 1.0])
    final = dict(round=count, selected=selected, schedule_sha256=plan.config["schedule_sha256"],
                 games=receipts, targets=targets)
    if change:
        change(final)
    return io.BytesIO(data + protocol.framed(final))


@unittest.skipIf(torch is None, "requires PyTorch")
class Collection(unittest.TestCase):
    def run_fixture(self, plan, change=None, limit=128 << 20):
        models = {"current": Stub(), "previous": Stub(0.25), "g115": Stub(0.5)}
        return exchange(transcript(plan, change), io.BytesIO(), plan, models, limit)

    def test_full_block_counts_self_play_only_in_the_learner_seat(self):
        plan = training("entities")
        result = self.run_fixture(plan)
        self.assertEqual(len(result.games), 1620)
        self.assertEqual(result.roles, {"current": 3240 + 486, "previous": 810, "g115": 324})
        self.assertEqual(len(result.decisions), 1620)
        self.assertTrue(all([pick.selected for pick in d.picks] == [1, 0] for d in result.decisions))
        self.assertEqual(result.transcript_sha256, self.run_fixture(plan).transcript_sha256)
        dev = protocol.Schedule.development("net8", "g115", fixed("g115"), 1, 64)
        half = self.run_fixture(dev)
        self.assertEqual(len(half.games), 972)
        self.assertFalse(half.decisions)

    def test_malformed_or_partial_result_cannot_reach_an_update(self):
        plan = replace(training("net8"), entries=training("net8").entries[:4])

        def corrupt(where, operation):
            def change(header):
                if header["round"] == where:
                    operation(header)
            return change

        for reason, change in [
            ("physical", corrupt(2, lambda h: h["rows"][0].update(substep=0))),
            ("policy", corrupt(1, lambda h: h["rows"][1].update(role="g115"))),
            ("outside", corrupt(2, lambda h: h["selected"].__setitem__(0, 2))),
            ("wrong opening", corrupt(3, lambda h: h["games"][0]["opening"].update(deal_seed=0))),
            ("terminal receipt", corrupt(3, lambda h: h["games"][0].update(steps=[1, 1]))),
            ("incomplete", corrupt(3, lambda h: h["games"].pop())),
            ("GAE", corrupt(3, lambda h: h["targets"].pop())),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                self.run_fixture(plan, change)
        with self.assertRaisesRegex(ValueError, "byte limit"):
            self.run_fixture(plan, limit=1)

    def test_cross_state_indices_refused_before_batching(self):
        for state, key in [(flat(), "action_ref_node_indices"), (graph(), "edge_child"),
                           (graph("boolean"), "candidates")]:
            row = dict(head=state.get("head"), actions=2)
            state[key][0] = 1000
            arrays, = protocol.packet_arrays([row], encoded(state))
            with self.assertRaisesRegex(ValueError, "references"):
                decode(row, arrays)


if __name__ == "__main__":
    unittest.main()
