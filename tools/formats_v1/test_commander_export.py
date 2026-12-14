"""Synthetic Commander export contracts, independent of any catalog or arena."""

from contextlib import redirect_stdout
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest

if __package__:
    from .commander_registration import export_registration, main, validate_deck
    from .test_commander_registration import card, double, registration, row
else:
    from commander_registration import export_registration, main, validate_deck
    from test_commander_registration import card, double, registration, row


class CommanderExport(unittest.TestCase):
    def test_colorless_solo_and_complete_record(self):
        leader = card("Ren\u00e9")
        canonical_id = leader["oracle_id"]
        leader["oracle_id"] = canonical_id.upper()
        leader["cmc"] = 3.0
        deck, facts = registration(leader)
        facts["as_of"] = "2026-12-10"
        deck_bytes = ('{"commanders":[{"count":1,"name":"Ren\u00e9"}],'
                      '"main":[{"count":99,"name":"Wastes"}]}').encode("utf-8")
        facts_bytes = json.dumps(facts, ensure_ascii=False, sort_keys=True,
                                 separators=(",", ":")).encode("utf-8")
        self.assertIn(b'"cmc":3.0', facts_bytes)
        integer_bytes = facts_bytes.replace(b'"cmc":3.0', b'"cmc":3')
        self.assertNotEqual(export_registration(deck, facts)["facts_sha256"],
                            sha256(integer_bytes).hexdigest())
        self.assertEqual(export_registration(deck, facts), {
            "schema": "commander-registration/v1",
            "rules_effective": "2026-11-06",
            "as_of": "2026-12-10",
            "deck_sha256": sha256(deck_bytes).hexdigest(),
            "facts_sha256": sha256(facts_bytes).hexdigest(),
            "commanders": [{"slot": 0, "name": "Ren\u00e9", "printed_name": "Ren\u00e9",
                            "oracle_id": canonical_id, "color_identity": []}],
            "main": [{"name": "Wastes", "printed_name": "Wastes", "count": 99,
                      "oracle_id": facts["cards"]["Wastes"]["oracle_id"]}],
        })

    def test_partner_order_and_individual_identities_despite_same_union(self):
        a = card("Zeta", colors="RW", text="Partner")
        b = card("Alpha", colors="GR", text="Partner")
        deck, facts = registration(a, b)
        first = export_registration(deck, facts)
        self.assertEqual(first["main"][0]["count"], 98)
        self.assertEqual(first["commanders"], [
            {"slot": 0, "name": "Zeta", "printed_name": "Zeta",
             "oracle_id": a["oracle_id"], "color_identity": ["W", "R"]},
            {"slot": 1, "name": "Alpha", "printed_name": "Alpha",
             "oracle_id": b["oracle_id"], "color_identity": ["R", "G"]},
        ])
        swapped = deck | {"commanders": deck["commanders"][::-1]}
        self.assertEqual(validate_deck(deck, facts), validate_deck(swapped, facts))
        second = export_registration(swapped, facts)
        self.assertEqual(second["commanders"], [first["commanders"][1] | {"slot": 0},
                                                first["commanders"][0] | {"slot": 1}])
        self.assertNotEqual(first["deck_sha256"], second["deck_sha256"])
        self.assertEqual(first["facts_sha256"], second["facts_sha256"])

        _, changed = registration(card("Zeta", colors="GR", text="Partner"),
                                  card("Alpha", colors="RW", text="Partner"))
        self.assertEqual(validate_deck(deck, facts), validate_deck(deck, changed))
        third = export_registration(deck, changed)
        self.assertEqual([c["color_identity"] for c in third["commanders"]], [["R", "G"], ["W", "R"]])
        self.assertNotEqual(first["facts_sha256"], third["facts_sha256"])

    def test_front_and_whole_names_in_both_zones(self):
        leader = double(card("Dawn"), card("Dusk", "Land", colors="U"), "U")
        spell = double(card("Rain", "Instant"), card("Shine", "Sorcery", "U"), "U", "split")
        deck, facts = registration(leader, extras=[(spell, 1)])
        for zone, source in (("commanders", leader), ("main", spell)):
            front = source["card_faces"][0]["name"]
            facts["cards"][front] = source
            for name in (source["name"], front):
                deck[zone][0] = row(name)
                result = export_registration(deck, facts)
                entry = result[zone][0]
                self.assertEqual(entry["name"], name)
                self.assertEqual(entry["printed_name"], source["name"])
                self.assertEqual(entry["oracle_id"], source["oracle_id"])
                self.assertEqual(result["commanders"][0]["color_identity"], ["U"])
                self.assertEqual([r["count"] for r in result["main"]], [1, 98])

    def test_rejections_match_summary(self):
        deck, facts = registration(card("Leader"))
        for bad_deck, bad_facts in (
            registration(card("Leader", oracle_id="bad UUID")),
            registration(card("Leader"), extras=[(card("Spell", "Instant", oracle_id="bad"), 1)]),
            registration(card("A", text="Partner"), card("B")),
            registration(card("Leader", "Creature")),
            registration(card("Leader", color_identity=None)),
            registration(card("Leader"), extras=[(card("Spell", "Sorcery", "B"), 1)]),
            (deck, facts | {"cards": {"Leader": facts["cards"]["Leader"]}}),
            (deck, facts | {"as_of": "2026-11-05"}),
        ):
            with self.subTest(deck=bad_deck, facts=bad_facts):
                with self.assertRaises(ValueError) as summary:
                    validate_deck(bad_deck, bad_facts)
                with self.assertRaises(ValueError) as export:
                    export_registration(bad_deck, bad_facts)
                self.assertEqual(str(export.exception), str(summary.exception))

    def test_digests_cover_complete_ordered_json_inputs(self):
        deck, facts = registration(card("Leader"))
        first = export_registration(deck, facts)
        reordered = {"cards": dict(reversed(list(facts["cards"].items()))), "as_of": facts["as_of"]}
        self.assertEqual(first, export_registration(dict(reversed(list(deck.items()))), reordered))
        for changed in (facts | {"as_of": "2026-11-07"},
                        facts | {"cards": facts["cards"] | {"Unused": card("Unused")}}):
            result = export_registration(deck, changed)
            self.assertNotEqual(first["facts_sha256"], result["facts_sha256"])
            self.assertEqual(first["deck_sha256"], result["deck_sha256"])
        for invalid in (float("nan"), float("inf"), {1: "key"}, ("tuple",)):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                export_registration(deck, facts | {"extra": invalid})

    def test_cli_opt_in_and_unchanged_summary_bytes(self):
        deck, facts = registration(card("Leader", colors="GR"))
        expected = ('{"legal": true, "as_of": "2026-11-06", "total_cards": 100, '
                    '"color_identity": ["R", "G"]}\n')
        self.assertEqual(json.dumps(validate_deck(deck, facts)) + "\n", expected)
        with tempfile.TemporaryDirectory() as tmp:
            path, index = Path(tmp) / "deck.json", Path(tmp) / "facts.json"
            path.write_text(json.dumps(deck, indent=2), encoding="utf-8")
            index.write_text(json.dumps(facts), encoding="utf-8")
            args = ["--deck", str(path), "--facts", str(index)]
            with redirect_stdout(StringIO()) as output:
                self.assertEqual(main(args), 0)
            self.assertEqual(output.getvalue(), expected)
            with redirect_stdout(StringIO()) as output:
                self.assertEqual(main(args + ["--export"]), 0)
            self.assertEqual(json.loads(output.getvalue()), export_registration(deck, facts))
            path.write_text('{"main":[],"main":[]}', encoding="utf-8")
            for flags in ([], ["--export"]):
                with redirect_stdout(StringIO()) as output:
                    self.assertEqual(main(args + flags), 1)
                self.assertEqual(output.getvalue(), '{"legal": false, "error": "duplicate JSON key"}\n')


if __name__ == "__main__":
    unittest.main()
