"""RL 06 schedule expansion with dummy sources. No model, gameplay or training."""

from collections import Counter
from hashlib import sha256
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import nine_deck_baseline_v1 as registered
import paper_paired_ppo_v1 as study
from paper_ppo_episodes_v1 import Episodes
from test_paper_paired_ppo_v1 import projected_opening


def fixed(name):
    return {"checkpoint": {"path": "unused", "sha256": study.REBOUND[name]}}


def physical(own, other, deal, first, seat, decks):
    pair = [decks[own], decks[other]]
    return {
        "seed": deal, "starting_player": first, "learner_seat": seat,
        "registered": pair[::-1] if seat else pair, "selected": pair[::-1] if seat else pair,
        "postboard": False, "max_physical_decisions": 100_000, "max_policy_steps": 200_000,
    }


class EpisodeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = Episodes()
        cls.seed = study.seed("train", 0)
        cls.sources = {(cls.seed, arm, i): {"test": [arm, i]}
                       for arm in study.ARMS for i in range(50)}
        cls.decks = registered.load_decks(study.ROOT / "data/runtime_decks_v1.json")

    def block(self, arm, block):
        return self.inputs.training(arm, self.seed, block, self.sources, fixed("g115"))

    def test_both_arms_one_update_same_physical_deals_and_opponents(self):
        units = study.training_block(self.seed, 50)
        for arm in study.ARMS:
            config = self.block(arm, 50)
            self.assertEqual(config["max_non_natural_episode_fraction"], 0.0)
            self.assertEqual(config["learning_rate"], 1e-4)
            self.assertEqual(config["value_coefficient"], 0.5)
            self.assertEqual(config["loss_selection"], {"kind": "gae_advantage_value_v1",
                             "gamma": 1.0, "lambda": 0.9, "entropy_coefficient": 0.0})
            iteration, = config["iterations"]
            rows = iteration["episodes"]
            self.assertEqual(len(rows), 1620)
            self.assertEqual(len({r["episode"]["id"] for r in rows}), 1620)
            counts = Counter()
            for i, row in enumerate(rows):
                own, other, seed, first, role = units[i // 2]
                seat = i % 2
                expected = physical(own, other, seed, first, seat, self.decks)
                if arm == "entities":
                    expected["combat_decisions"] = ("xmage" if role != "g115" else
                                                    [["xmage", "legacy"], ["legacy", "xmage"]][seat])
                episode = {k: v for k, v in row["episode"].items() if k != "id"}
                self.assertEqual(episode, expected)
                opponent = {"kind": "current"} if role == "current" else {
                    "kind": "fixed", "id": "previous-block" if role == "previous" else "g115"}
                self.assertEqual(row["opponent"], opponent)
                counts[role] += 1
            self.assertEqual(counts, {"current": 486, "previous": 810, "g115": 324})

    def test_previous_is_start_of_last_block_including_fresh_boundary(self):
        for block, current, previous in [(1, 0, 0), (2, 1, 0), (3, 2, 1), (50, 49, 48)]:
            config = self.block("entities", block)
            self.assertEqual(config["initial_source"], self.sources[self.seed, "entities", current])
            self.assertEqual(config["opponents"], [
                {"id": "g115", "source": fixed("g115")},
                {"id": "previous-block", "source": self.sources[self.seed, "entities", previous]}])

    def test_development_halves_cover_same_schedule_and_actual_registered_order(self):
        rows = []
        for seat in range(2):
            half = self.inputs.development("entities", "basilisk2", fixed("basilisk2"), seat)
            self.assertEqual(half["max_non_natural_episode_fraction"], 0.0)
            self.assertEqual(len(half["episodes"]), 972)
            expected = (case for case in study.panel(registered.DECK_NAMES) if case[3] == f"p{seat}")
            for episode, (a, b, seed, learner, first) in zip(half["episodes"], expected, strict=True):
                want = physical(registered.DECK_NAMES.index(a), registered.DECK_NAMES.index(b),
                                seed, int(first[1]), seat, self.decks)
                want["combat_decisions"] = [["xmage", "legacy"], ["legacy", "xmage"]][seat]
                want["opponent"] = fixed("basilisk2")
                self.assertEqual({k: v for k, v in episode.items() if k != "id"}, want)
                opening = [projected_opening(d["mainboard"], episode["seed"], f"p{i}")
                           for i, d in enumerate(episode["selected"])]
                digest = sha256(study.canonical(opening).encode()).hexdigest()
                rows.append([(a, b, seed, learner), digest])
        self.assertEqual(sha256(study.canonical(sorted(rows)).encode()).hexdigest(),
                         study.DEVELOPMENT_DEALS_SHA)

    def test_no_extra_flags_or_shared_mutable_seat_data(self):
        source = fixed("basilisk1")
        rows = self.inputs.development("net8", "basilisk1", source, 1)["episodes"]
        self.assertTrue(all("combat_decisions" not in row for row in rows))
        # The first case is a mirror. Mutations must stay on that copy only.
        rows[0]["registered"][0]["mainboard"].clear()
        rows[0]["opponent"]["checkpoint"].clear()
        self.assertEqual(len(rows[0]["registered"][1]["mainboard"]), 60)
        self.assertEqual(rows[0]["selected"][0], self.decks[0])
        self.assertEqual(rows[1]["registered"][0], self.decks[0])
        self.assertEqual(rows[1]["opponent"], fixed("basilisk1"))
        self.assertEqual(source, fixed("basilisk1"))

    def test_rejects_unknown_or_misbound_inputs(self):
        for args in [("net8", self.seed, 0), ("net8", self.seed, 51),
                     ("net8", 0, 1), ("other", self.seed, 1)]:
            with self.assertRaises(ValueError):
                self.inputs.training(*args, self.sources, fixed("g115"))
        with self.assertRaises(KeyError):
            self.inputs.training("net8", self.seed, 3, {}, fixed("g115"))
        with self.assertRaises(ValueError):
            self.inputs.training("net8", self.seed, 1, self.sources, fixed("basilisk2"))
        for name, seat in [("basilisk2", 1), ("a48", 1), ("g115", 2), ("g115", True)]:
            with self.assertRaises(ValueError):
                self.inputs.development("net8", name, fixed("g115"), seat)
