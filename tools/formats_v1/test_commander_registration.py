"""Small synthetic Oracle records exercise registration independently of the catalog."""

from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from uuid import NAMESPACE_URL, uuid5

if __package__:
    from .commander_registration import main, validate_deck
else:
    from commander_registration import main, validate_deck


LEGEND = "Legendary Creature \u2014 Dragon"


def card(name, types=LEGEND, colors="", text="", **fields):
    return dict(name=name, oracle_id=str(uuid5(NAMESPACE_URL, name)), layout="normal",
                type_line=types, oracle_text=text, mana_cost="".join("{%s}" % c for c in colors),
                color_identity=list(colors), colors=list(colors), legalities={"commander": "legal"}) | fields


def double(front, back, identity, layout="modal_dfc"):
    return card(front["name"] + " // " + back["name"],
                front["type_line"] + " // " + back["type_line"], identity,
                layout=layout, card_faces=[front, back])


def row(name, count=1):
    return {"name": name, "count": count}


def registration(*leaders, extras=()):
    lands = card("Wastes", "Basic Land", text="{T}: Add {C}.")
    deck = {"commanders": [row(c["name"]) for c in leaders],
            "main": [row(c["name"], n) for c, n in extras]
                    + [row("Wastes", 100 - len(leaders) - sum(n for _, n in extras))]}
    cards = {c["name"]: c for c in [lands, *leaders, *(c for c, _ in extras)]}
    return deck, {"as_of": "2026-11-06", "cards": cards}


class Registration(unittest.TestCase):
    def test_legal_summary_and_untyped_mana_production(self):
        deck, facts = registration(
            card("Dragon", colors="RW"),
            extras=[(card("Tower", "Land", produced_mana=list("WUBRG")), 1),
                    (card("Snow", "Basic Snow Land \u2014 Plains", produced_mana=["W"]), 12)])
        self.assertEqual(validate_deck(deck, facts),
                         dict(legal=True, as_of="2026-11-06", color_identity=["W", "R"], total_cards=100))

    def test_exact_shape_and_quantities(self):
        deck, facts = registration(card("Dragon"))
        for change in (dict(commanders=[]), dict(commanders=[row("Dragon")] * 3),
                       dict(commanders=[row("Dragon", 2)], main=[row("Wastes", 98)]),
                       dict(commanders=[row("Dragon", True)]), dict(main={}), dict(sideboard=[]),
                       dict(main=[row("Wastes", 99) | {"copies": 3}]),
                       dict(main=[row("Wastes", 100), row("Wastes", -1)])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate_deck(deck | change, facts)
        for qty in (None, False, 99.0, "99", -1, 0, 98, 100):
            with self.subTest(count=qty), self.assertRaises(ValueError):
                validate_deck(deck | {"main": [row("Wastes", qty)]}, facts)

    def test_dates_names_and_missing_evidence(self):
        leader = card("Dragon")
        deck, facts = registration(leader)
        for stamp in (None, "2026-11-31", "20261106", "2026-W01-1"):
            with self.subTest(stamp=stamp), self.assertRaises(ValueError):
                validate_deck(deck, facts | {"as_of": stamp})
        for field in leader.keys() - {"colors"}:
            with self.subTest(field=field), self.assertRaises(ValueError):
                facts["cards"]["Dragon"] = {k: v for k, v in leader.items() if k != field}
                validate_deck(deck, facts)
        for change in (dict(name="Other"), dict(oracle_id=""), dict(color_identity=["C"]),
                       dict(lang="fr"), dict(type_line="Token Legendary Creature"),
                       dict(color_identity="R"), dict(color_identity=["R", "R"]), dict(layout="token"),
                       dict(layout="transform"), dict(layout="meld"), dict(legalities={"duel": "legal"})):
            with self.subTest(change=change), self.assertRaises(ValueError):
                facts["cards"]["Dragon"] = leader | change
                validate_deck(deck, facts)
        with self.assertRaisesRegex(ValueError, "missing card facts"):
            validate_deck(deck, facts | {"cards": {}})

    def test_current_vehicle_permission_does_not_apply_to_historical_snapshots(self):
        deck, facts = registration(card("Ship", "Legendary Artifact \u2014 Vehicle"))
        self.assertTrue(validate_deck(deck, facts)["legal"])
        for stamp in ("2024-06-01", "2026-11-05"):
            with self.subTest(stamp=stamp), self.assertRaisesRegex(ValueError, "2026-11-06"):
                validate_deck(deck, facts | {"as_of": stamp})

    def test_legality_for_both_zones(self):
        for status in ("banned", "not_legal", "restricted", None):
            for name in ("Dragon", "Wastes"):
                deck, facts = registration(card("Dragon"))
                facts["cards"][name]["legalities"]["commander"] = status
                with self.subTest(name=name, status=status), self.assertRaisesRegex(ValueError, "legalities"):
                    validate_deck(deck, facts)

    def test_eligibility_and_explicit_permission(self):
        vessel = "Legendary Artifact \u2014 Spacecraft"
        walker = "Legendary Planeswalker"
        for leader in (card("Ship", "Legendary Artifact \u2014 Vehicle"),
                       card("Ship", vessel, power="5", toughness="3"),
                       card("Walker", walker, text="Walker can be your commander.")):
            validate_deck(*registration(leader))
        for leader in (card("Ship", "Legendary Artifact"), card("Ship", vessel, power="5"),
                       card("Ship", "Artifact \u2014 Vehicle"), card("Dragon", "Creature"),
                       card("Walker", walker, text="Other can be your commander."),
                       card("Walker", walker, text="(Walker can be your commander.)"),
                       card("Walker", walker, text="If you pay {2}, Walker can be your commander."),
                       card("Legend", text="Rulebreaker \u2014 A deck with this commander can have any lands."),
                       card("Piper", text="If Piper is your commander, choose a color before the game begins.")):
            with self.subTest(leader=leader), self.assertRaises(ValueError):
                validate_deck(*registration(leader))

    def test_face_names_eligibility_and_identity(self):
        land = card("Field", "Land", text="{T}: Add {U}.")
        dragon = card("Dragon", colors="R")
        leader = double(dragon, land, "RU")
        deck, facts = registration(leader, extras=[(card("Spell", "Instant", "U"), 1)])
        deck["commanders"] = [row("Dragon")]
        facts["cards"]["Dragon"] = leader
        self.assertEqual(validate_deck(deck, facts)["color_identity"], ["U", "R"])
        for name in ("Field", "dragon"):
            facts["cards"][name] = leader
            with self.assertRaisesRegex(ValueError, "name"):
                validate_deck(deck | {"commanders": [row(name)]}, facts)
        with self.assertRaisesRegex(ValueError, "eligibility"):
            validate_deck(*registration(double(land, dragon, "RU")))
        for change in (dict(card_faces=[dragon]), dict(color_identity=["R"]),
                       dict(card_faces=[dragon, {k: v for k, v in land.items() if k != "colors"}]),
                       dict(card_faces=[dragon, land | {"oracle_text": None}]),
                       dict(card_faces=[dragon, land | {"color_indicator": ["G"]}])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate_deck(*registration(leader | change))
        deck["main"] = [row(leader["name"]), row("Wastes", 98)]
        facts["cards"][leader["name"]] = leader | {"oracle_id": card("Other")["oracle_id"]}
        with self.assertRaisesRegex(ValueError, "conflicting oracle_id"):
            validate_deck(deck, facts)
        for layout in ("transform", "adventure", "split", "modal_dfc"):
            extra = double(card("Spell", "Instant"), card("Echo", "Sorcery", "U"), "U", layout)
            with self.subTest(layout=layout), self.assertRaisesRegex(ValueError, "outside commander"):
                validate_deck(*registration(dragon, extras=[(extra, 1)]))

    def test_symbols_and_land_types(self):
        leader = card("Dragon", colors="W")
        validate_deck(*registration(leader, extras=[(card("Tithe", "Creature", "W", "Extort ({W/B})"), 1)]))
        for extra in (card("Spell", "Sorcery", mana_cost="{W/U}"),
                      card("Spell", "Sorcery", text="{R/P}: Draw a card."),
                      card("Spell", "Sorcery", colors="U"),
                      card("Dual", "Land \u2014 Plains Island", produced_mana=["W", "U"]),
                      card("Dual", "Land \u2014 Plains", produced_mana=["W", "B"]),
                      card("Dual", "Land \u2014 Plains Island", produced_mana=["W"]),
                      card("Dual", "Land \u2014 Island")):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                validate_deck(*registration(leader, extras=[(extra, 1)]))

    def test_count_across_zones_rows_and_aliases(self):
        leader, spell = card("Leader"), card("Spell", "Instant")
        alias = card("Alias", "Instant", oracle_id=spell["oracle_id"])
        for extras in ([(leader, 1)], [(spell, 1), (spell, 1)], [(spell, 1), (alias, 1)],
                       [(card("Land", "Land \u2014 Forest", produced_mana=["G"]), 2)]):
            with self.subTest(extras=extras), self.assertRaisesRegex(ValueError, "copy limit|oracle_id"):
                validate_deck(*registration(leader, extras=extras))

    def test_meld_result_cannot_be_registered(self):
        part = card("Half", layout="meld", id="printing",
                    all_parts=[dict(name="Half", id="printing", component="meld_part")])
        validate_deck(*registration(part))
        part["all_parts"][0]["component"] = "meld_result"
        with self.assertRaisesRegex(ValueError, "meld part"):
            validate_deck(*registration(part))

    def test_copy_limit_requires_exact_self_reference(self):
        for phrase, limit in (("up to seven", 7), ("up to nine", 9), ("any number of", 98)):
            extra = card("Swarm", "Creature", text=f"A deck can have {phrase} cards named Swarm.")
            validate_deck(*registration(card("Leader"), extras=[(extra, limit)]))
            if limit < 98:
                with self.assertRaisesRegex(ValueError, "copy limit"):
                    validate_deck(*registration(card("Leader"), extras=[(extra, limit), (extra, 1)]))
        for text in ("A deck can have any number of cards named Other.",
                     "A deck can have up to ninety cards named Swarm.",
                     "(A deck can have any number of cards named Swarm.)"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_deck(*registration(card("Leader"), extras=[(card("Swarm", text=text), 2)]))

    def test_pair_permissions_are_specific_and_symmetric(self):
        for keyword in ("Partner", "Partner\u2014Character select", "Partner\u2014Father & son",
                        "Partner\u2014Friends forever", "Partner\u2014Survivors"):
            a = card("A", colors="U", text=keyword + " (Reminder.)")
            b = card("B", colors="G", text=keyword)
            result = validate_deck(*registration(a, b, extras=[(card("Spell", "Instant", "UG"), 1)]))
            self.assertEqual(result["color_identity"], ["U", "G"])
        background = card("B", "Legendary Enchantment \u2014 Background")
        doctor = card("B", "Legendary Creature \u2014 Time Lord Doctor")
        for a, b in ((card("A", text="Partner with B"), card("B", text="Partner with A")),
                     (card("A", text="Choose a Background"), background),
                     (card("A", text="Doctor's companion"), doctor)):
            validate_deck(*registration(a, b))
            validate_deck(*registration(b, a))
        for a, b in ((card("A", text="Partner"), card("B", text="Partner with A")),
                     (card("A", text="Partner"), card("B", "Creature", text="Partner")),
                     (card("A", text="Partner with B"), card("B", text="Partner with C")),
                     (card("A", text="Partner\u2014Survivors"), card("B", text="Partner\u2014Friends forever")),
                     (card("A", text="Partner\u2014Unknown"), card("B", text="Partner\u2014Unknown")),
                     (card("A", text="Choose a Background"), card("B", "Legendary Creature \u2014 Background")),
                     (card("A", text="Doctor's companion"), doctor | {"type_line": doctor["type_line"] + " Elf"}),
                     (card("A"), background), (card("A"), card("B"))):
            with self.subTest(a=a, b=b), self.assertRaisesRegex(ValueError, "pair"):
                validate_deck(*registration(a, b))
        with self.assertRaisesRegex(ValueError, "eligibility"):
            validate_deck(*registration(background))

    def test_partner_keywords_do_not_waive_individual_eligibility(self):
        for a, b in (
            (card("A", text="Partner"), card("B", "Legendary Land", text="Partner")),
            (card("A", text="Partner with B"), card("B", "Legendary Artifact", text="Partner with A")),
            (card("A", "Legendary Land", text="Choose a Background"),
             card("B", "Legendary Enchantment \u2014 Background")),
        ):
            for pair in ((a, b), (b, a)):
                with self.subTest(pair=pair), self.assertRaisesRegex(ValueError, "pair"):
                    validate_deck(*registration(*pair))

    def test_cli_and_duplicate_json_key(self):
        deck, facts = registration(card("Dragon"))
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "deck.json"
            index = Path(tmp) / "facts.json"
            index.write_text(json.dumps(facts), encoding="utf-8")
            for data, code in ((json.dumps(deck), 0), ('{"main":[],"main":[]}', 1)):
                path.write_text(data, encoding="utf-8")
                with redirect_stdout(StringIO()) as output:
                    self.assertEqual(main(["--deck", str(path), "--facts", str(index)]), code)
                report = json.loads(output.getvalue())
                self.assertEqual(report["legal"], code == 0)
                if code:
                    self.assertIn("duplicate JSON key", report["error"])


if __name__ == "__main__":
    unittest.main()
