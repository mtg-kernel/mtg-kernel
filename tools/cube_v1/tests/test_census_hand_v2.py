"""Two fabricated pairs. No card export, real pool, model, or game."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from tools.cube_v1 import b_census_summary, census_hand_v2, deal


def sha(data):
    return hashlib.sha256(data).hexdigest()


def case():
    pool = {
        "kernel_carddb_hash": "0123456789abcdef",
        "spells": [],
        "nonbasic_lands": [],
        "basics": [
            {"name": f"basic-{c}", "card_id": i, "colors": [], "color": c, "is_land": True}
            for i, c in enumerate("WUBRG", 61_001)
        ],
    }
    constants = {
        "deck_size": 40,
        "colours_per_seat": 2,
        "nonland_spells": 0,
        "nonbasic_lands": 0,
        "basic_split": "even_first_colour_extra",
        "pairs_per_update": 2,
    }
    args = dict(
        pool=deal.serialize_json(pool).encode(),
        constants=deal.serialize_json(constants).encode(),
        namespace="fixture-é",
        run="one",
        update_start=3,
        update_end=4,
    )
    original = deal.build_schedule(
        pool, constants, "fixture-é", "one", 3, 4,
        pool_sha256=sha(args["pool"]), constants_sha256=sha(args["constants"]),
        max_physical_decisions=16_384, max_policy_steps=32_768,
    )
    raw = deal.serialize_json(original).encode()
    return {**args, "dealer_sha256": sha(raw)}, raw


class DealtHandTests(unittest.TestCase):
    def test_exact_dealer_projection(self):
        args, raw = case()
        stamped = census_hand_v2.materialize(**args)
        self.assertEqual(stamped, census_hand_v2.materialize(**args))
        fixtures = Path(__file__).parent / "fixtures"
        self.assertEqual(raw, (fixtures / "census_hand_pair_v1.json").read_bytes())
        self.assertEqual(stamped, (fixtures / "census_hand_pair_v2.json").read_bytes())
        doc = json.loads(stamped)
        self.assertEqual(doc["schema"], "cube_deal_schedule/v2")
        self.assertEqual(doc.pop("cube_hand_profile"), "cube-hand/v2")
        self.assertIs(doc.pop("hand_knowledge_by_name_v2"), True)
        doc["schema"] = "cube_deal_schedule/v1"
        games = doc["iterations"][0]["episodes"]
        self.assertEqual(len(games), 4)
        for slot, item in enumerate(games):
            ep = item["episode"]
            self.assertIs(ep.pop("hand_knowledge_by_name_v2"), True)
            self.assertEqual(ep["seed"], deal.seed(["fixture-é", "one", 3, slot]))
            self.assertEqual(ep["learner_seat"], slot % 2)
            self.assertEqual(ep["selected"], ep["registered"])
            self.assertEqual(ep["selected"], games[slot ^ 1]["episode"]["selected"][::-1])
        self.assertEqual(deal.serialize_json(doc).encode(), raw)

    def test_wrong_dealer_inputs(self):
        args, _ = case()
        for key, other in (
            ("pool", args["pool"] + b" "),
            ("constants", args["constants"] + b" "),
            ("namespace", "other"),
            ("run", "two"),
            ("update_end", 5),
            ("dealer_sha256", "0" * 64),
        ):
            with self.subTest(key), self.assertRaisesRegex(ValueError, "independent dealer pin"):
                census_hand_v2.materialize(**{**args, key: other})

    def test_ambiguous_inputs(self):
        args, _ = case()
        for key in ("pool", "constants"):
            other = b'{"x":{"k":false,"k":true},' + args[key][1:]
            with self.subTest(key), self.assertRaisesRegex(ValueError, "duplicate JSON"):
                census_hand_v2.materialize(**{**args, key: other})
            for invalid in [b"NaN", b"Infinity", b"-Infinity"]:
                with self.subTest(key, invalid=invalid), self.assertRaisesRegex(ValueError, "non-finite"):
                    census_hand_v2.materialize(**{**args, key: b'{"x":' + invalid + b',' + args[key][1:]})
        with self.assertRaisesRegex(ValueError, "64-bit"):
            census_hand_v2.materialize(**{**args, "update_end": 1 << 64})

    def test_historical_summary_refuses_new_game_rows(self):
        # Both historical summaries consume b_census_summary.read_lines.
        for schema in ("cube_b_census_game/v2", "cube_b_census_game/v3"):
            with self.subTest(schema), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "part.jsonl"
                old = {"schema": "cube_b_census_game/v1", "index": 0}
                new = {"schema": schema, "index": 1}
                path.write_text(json.dumps(old) + "\n" + json.dumps(new) + "\n", encoding="utf-8")
                rows = b_census_summary.read_lines([path])
                self.assertEqual(next(rows), old)
                with self.assertRaisesRegex(ValueError, schema):
                    next(rows)


if __name__ == "__main__":
    unittest.main()
