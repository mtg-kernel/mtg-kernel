"""The real recording is external. Keep CI offline and check the common witness."""

from collections import Counter
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_gorge_prefix_v1 as audit


def menu():
    hand = [dict(card_name="Mountain", zone="hand", controller_seat="p0", owner_seat="p0",
                 object_id=oid) for oid in ("a", "b")]
    shared = dict(battlefield=[], graveyard=[], exile=[], command=[], lands_played_this_turn=0,
                  life=20, mulligans_taken=1, hand_count=2, library_count=58,
                  mana_pool=dict.fromkeys("WUBRGC", 0))
    return dict(
        acting_seat="p0", context={"kind": "priority"}, extensions={},
        observation=dict(
            viewer="p0", active_seat="p0", priority_seat="p0", turn=1,
            stack=[], known=[], pending_triggers=[], phase_step="precombat_main",
            players=[dict(shared, seat="p0", hand=[dict(c, face_down=False, token=False) for c in hand]),
                     dict(shared, seat="p1", hand=None)]),
        candidates=[dict(semantic=dict(kind="play_land", face=0, source=c)) for c in reversed(hand)],
    )


class GorgePrefix(unittest.TestCase):
    def test_pinned_public_witness(self):
        w = json.loads(audit.WITNESS.read_bytes())
        self.assertEqual(audit.sha256(audit.canonical(w)).hexdigest(),
                         "95a4f4648f06cae0afb3e28e80a67cd68171dd30c62c5450ae9bfd54aa8441f9")
        self.assertEqual(w["excluded"], "max_steps")
        self.assertEqual([p["selected"] for p in w["positions"]],
                         ["play_hand_0", "tap_board_0", "pass"])
        self.assertEqual(w["counts"], {"p0": 151, "p1": 149, "forced": 200, "only_pass": 199})
        self.assertEqual({n for n, v in w["catalog"].items() if v["kernel"] == v["gorge"]},
                         {"Rally", "Burn", "Wildfire"})
        trace = audit.canonical(w)
        for private in (b"object_id", b"game_secret", b"agent_seed", b"game_id"):
            self.assertNotIn(private, trace)

    def test_runtime_decks_include_every_occurrence(self):
        w = json.loads(audit.WITNESS.read_bytes())
        decks = json.loads(audit.pinned(audit.ROOT / "data/runtime_decks_v1.json", audit.REGISTRY))
        for deck in decks["decks"]:
            if deck["id"] in w["catalog"]:
                cards = Counter(c["name"] for c in deck["materialized_mainboard"])
                if "The Modern Age" in cards:
                    cards["The Modern Age // Vector Glider"] = cards.pop("The Modern Age")
                self.assertEqual(audit.deck_id(cards), w["catalog"][deck["id"]]["kernel"])
        with self.assertRaisesRegex(ValueError, "deck size"):
            audit.deck_id(Counter(Mountain=59))

    def test_minihost_draws_consume_singletons(self):
        stream = audit.uniform(1)
        next(stream)
        self.assertEqual([stream.send(n) for n in (2, 1, 3, 7, 16, 17, 1, 2, 64, 5)],
                         [0, 0, 2, 6, 5, 15, 0, 1, 51, 1])

    def test_duplicate_cards_follow_their_sources(self):
        position = audit.position(menu(), 0)
        self.assertEqual(position["menu"], ["play_hand_1", "play_hand_0"])
        self.assertEqual(position["selected"], "play_hand_1")

    def test_refuse_alias_extra_parameter_and_hidden_hand(self):
        for mutate in (
            lambda m: m["observation"]["players"][1].update(hand=[]),
            lambda m: m["observation"]["players"][0]["hand"][0].update(object_id="b"),
            lambda m: m["candidates"][0]["semantic"]["source"].update(card_name="Island"),
            lambda m: m["candidates"][0]["semantic"]["source"].update(object_id="a"),
            lambda m: m["candidates"][0]["semantic"].update(face=1),
            lambda m: m["candidates"][0]["semantic"].update(target="p1"),
        ):
            m = menu()
            mutate(m)
            with self.assertRaises(ValueError):
                audit.position(m, 0)

    def test_chain_omits_request_id_only(self):
        chain = audit.chain
        a = chain(b"", {"request_id": "a", "expected_step": 12})
        self.assertEqual(a, chain(b"", {"request_id": "b", "expected_step": 12}))
        self.assertNotEqual(a, chain(b"", {"request_id": "a", "expected_step": 13}))


if __name__ == "__main__":
    unittest.main()
