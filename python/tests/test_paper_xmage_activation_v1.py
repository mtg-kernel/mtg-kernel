"""Offline controls for the XMage actor-view witness, without a Spellbench checkout."""

import copy
import hashlib
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_xmage_activation_v1 as witness


def callback():
    def ref(name, seat, zone="battlefield"):
        return dict(card_name=name, owner_seat=seat, controller_seat=seat,
                    object_id=f"{name}-{zone}", zone=zone)

    def creature(r):
        return dict(r, face_down=False, characteristics=dict(types=["creature"], power=2, toughness=1),
                    permanent=dict(attached_to=None, damage=0, counters={}, tapped=False))

    def player(seat, objects):
        return dict(seat=seat, life=20, hand_count=0, library_count=30, graveyard=[], exile=[],
                    mana_pool={"R": 0}, hand=None if seat == "p1" else [],
                    battlefield=[creature(o) for o in objects])

    source = ref("Heartfire Immolator", "p0")
    stack = ref(source["card_name"], "p0", "stack")
    targets = [source, ref("Adept", "p0"), ref("Sailor", "p1")]
    view = dict(viewer="p0", active_seat="p0", priority_seat="p0", phase_step="precombat_main",
                turn=9, known=[], pending_triggers=[],
                players=[player("p0", targets[:2]), player("p1", targets[2:])],
                stack=[dict(stack, source=source, stack_kind="activated_ability", copy=False, targets=[])])
    rows = [dict(candidate_id=i, semantic=dict(kind="choose_target", source=stack,
                 target={"object": copy.copy(r)}, slot=0, selected_count=0, minimum=1, maximum=1))
            for i, r in enumerate(targets)]
    return dict(observation=view, candidates=rows, context=dict(kind="choice", source=stack),
                seat_step=97, acting_seat="p0")


def project(d):
    return witness.project([d["observation"]] * 3, d)


class ActivationTest(unittest.TestCase):
    def test_fixture(self):
        golden = json.loads(witness.EXPECTED.read_bytes())
        digest = hashlib.sha256(witness.canonical(golden).encode()).hexdigest()
        self.assertEqual(digest, "abf6fe3a7c61791b7ea849f6d29905a6ec70047dcc92f44daf6e9d7e8ee476a8")
        self.assertEqual(len(golden["frames"]), 4)
        self.assertEqual([len(f["stack"]) for f in golden["frames"]], [2, 1, 0, 1])
        self.assertEqual(golden["targets"], [["p0", "Heartfire Immolator"],
                                            ["p0", "Elementalist Adept"], ["p1", "Spectral Sailor"]])
        with self.assertRaisesRegex(ValueError, "fixture"):
            witness.extract(b"{}")

    def test_maps_by_object_before_removing_ids(self):
        d = callback()
        before = project(d)
        self.assertNotIn("object_id", witness.canonical(before))
        d["observation"]["players"][0]["battlefield"].reverse()
        self.assertEqual(project(d), before)
        rows = d["candidates"]
        rows[0]["semantic"], rows[1]["semantic"] = rows[1]["semantic"], rows[0]["semantic"]
        self.assertEqual(project(d)["targets"], [before["targets"][i] for i in (1, 0, 2)])

    def test_wrong_occurrence_controller_announcement_or_slot(self):
        for field, value in [("object_id", "stale"), ("controller_seat", "p1")]:
            d = callback()
            d["candidates"][0]["semantic"]["target"]["object"][field] = value
            with self.assertRaises(ValueError):
                project(d)
        for field, value in [("source", {}), ("slot", 1), ("maximum", 2)]:
            d = callback()
            d["candidates"][1]["semantic"][field] = value
            with self.assertRaisesRegex(ValueError, "slot"):
                project(d)

    def test_missing_or_duplicate(self):
        d = callback()
        d["candidates"].pop()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            project(d)
        d = callback()
        d["candidates"][1]["semantic"] = d["candidates"][0]["semantic"]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            project(d)

    def test_hand_redaction_and_floating_mana(self):
        for field, value in [("hand", []), ("mana_pool", {"R": 1})]:
            d = callback()
            d["observation"]["players"][1][field] = value
            with self.assertRaises(ValueError):
                project(d)


if __name__ == "__main__":
    unittest.main()
