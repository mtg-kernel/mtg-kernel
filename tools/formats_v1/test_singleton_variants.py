"""Synthetic registration snapshots. No catalog, network or game execution."""

from copy import deepcopy
import unittest
from uuid import NAMESPACE_URL, uuid5

if __package__:
    from .singleton_variants import validate_deck
else:
    from singleton_variants import validate_deck


def card(name, types="Legendary Creature", colors="", text="", **fields):
    return dict(name=name, type_line=types, layout="normal", oracle_text=text,
                oracle_id=str(uuid5(NAMESPACE_URL, name)), color_identity=list(colors),
                mana_cost="".join("{%s}" % c for c in colors),
                legalities={"commander": "banned"}) | fields


def row(name, count=1):
    return {"name": name, "count": count}


def registration(fmt, *leaders, size=100, extras=(), spells=(), companion=None):
    stamp = "2023-07-11" if fmt == "mtgo_commander_1v1" else "2026-12-10"
    filler = card("Wastes", "Basic Land", text="{T}: Add {C}.")
    remaining = size - len(leaders) - len(extras) - len(spells)
    deck = {"commanders": [row(c["name"]) for c in leaders],
            "main": [row(c["name"]) for c in extras] + [row(filler["name"], remaining)]}
    if spells:
        deck["signature_spells"] = [row(c["name"]) for c in spells]
    if companion:
        deck["companion"] = [row(companion["name"])]
    cards = {c["name"]: c for c in [filler, *leaders, *extras, *spells, companion] if c}
    records = {}
    for c in cards.values():
        entry = {"name": c["name"], "status": "legal"}
        if fmt == "pauper_commander":
            entry["rarities"] = ["mtgo:uncommon" if c in leaders else "paper:common"]
        records[c["oracle_id"]] = entry
    return deck, {"as_of": stamp, "cards": cards,
                  "eligibility": {"format": fmt, "as_of": stamp, "cards": records}}


def eligibility(facts, name):
    return facts["eligibility"]["cards"][facts["cards"][name]["oracle_id"]]


class Variants(unittest.TestCase):
    def test_profiles_and_no_game_claim(self):
        for fmt, size, life, damage, free in (
            ("standard_brawl", 60, 25, None, True), ("brawl", 100, 25, None, True),
            ("duel_commander", 100, 20, None, False), ("mtgo_commander_1v1", 100, 30, 21, False),
            ("pauper_commander", 100, 30, 16, True),
        ):
            with self.subTest(fmt=fmt):
                deck, facts = registration(fmt, card("Leader", power="2", toughness="2"), size=size)
                original = deepcopy(facts)
                result = validate_deck(deck, facts, fmt)
                self.assertEqual(facts, original)
                self.assertFalse(result["game_supported"])
                self.assertFalse(result["model_supported"])
                self.assertEqual(result["historical"], fmt == "mtgo_commander_1v1")
                setup = result["setup"]
                self.assertEqual((setup["starting_life"], setup["commander_damage"],
                                  setup["free_mulligan"], setup["library_size"]),
                                 (life, damage, free, size - 1))
                deck["main"][0]["count"] = 99 if size == 60 else 59
                with self.assertRaisesRegex(ValueError, f"expected {size} cards"):
                    validate_deck(deck, facts, fmt)

    def test_current_and_retired_rules_have_separate_date_windows(self):
        deck, facts = registration("brawl", card("Leader"))
        facts["as_of"] = facts["eligibility"]["as_of"] = "2026-11-05"
        with self.assertRaisesRegex(ValueError, "2026-11-06"):
            validate_deck(deck, facts, "brawl")
        facts["as_of"] = facts["eligibility"]["as_of"] = "2026-11-06"
        self.assertTrue(validate_deck(deck, facts, "brawl")["legal"])
        historical = registration("mtgo_commander_1v1", card("Leader"))
        self.assertTrue(validate_deck(*historical, "mtgo_commander_1v1")["historical"])

    def test_independent_product_date_and_ban_evidence(self):
        deck, facts = registration("brawl", card("Leader"))
        for fmt in ("duel_commander", "standard_brawl", "competitive_brawl", "commander"):
            with self.assertRaises(ValueError):
                validate_deck(deck, facts, fmt)
        for stamp in ("2026-12-09", "20261210", None):
            other = deepcopy(facts)
            other["eligibility"]["as_of"] = stamp
            with self.assertRaises(ValueError):
                validate_deck(deck, other, "brawl")
        for status in ("banned", "not_legal", "restricted", "banned_as_commander", "", True, None):
            other = deepcopy(facts)
            eligibility(other, "Wastes")["status"] = status
            other["cards"]["Wastes"]["legalities"] = {"commander": "legal", "standard": "legal"}
            with self.assertRaises(ValueError):
                validate_deck(deck, other, "brawl")
        for change in ({"name": "leader"}, {"oracle_id": card("Other")["oracle_id"]}):
            other = deepcopy(facts)
            other["cards"]["Leader"].update(change)
            with self.assertRaisesRegex(ValueError, "eligibility identity"):
                validate_deck(deck, other, "brawl")
        del facts["eligibility"]["cards"]
        with self.assertRaises(ValueError):
            validate_deck(deck, facts, "brawl")

    def test_noncanonical_uuid_cannot_select_a_second_eligibility_row(self):
        deck, facts = registration("brawl", card("Leader"))
        records = facts["eligibility"]["cards"]
        original = facts["cards"]["Leader"]["oracle_id"]
        alternative = original.replace("-", "")
        records[alternative] = dict(records[original])
        records[original]["status"] = "banned"
        facts["cards"]["Leader"]["oracle_id"] = alternative
        with self.assertRaisesRegex(ValueError, "canonical oracle_id"):
            validate_deck(deck, facts, "brawl")

    def test_quantities_names_and_zones(self):
        deck, facts = registration("duel_commander", card("Leader"))
        for change in ({"sideboard": []}, {"commanders": []}, {"commanders": [row("Leader", 2)]},
                       {"main": [row("Wastes", True)]}, {"main": [row("Wastes", 99.0)]},
                       {"main": [row("Wastes", 100), row("Wastes", -1)]},
                       {"main": [row("Wastes ", 99)]}, {"main": [row("Leader"), row("Wastes", 98)]},
                       {"companion": []}, {"signature_spells": []}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate_deck(deck | change, facts, "duel_commander")

    def test_brawl_leaders_and_historical_mtgo(self):
        walker = card("Walker", "Legendary Planeswalker")
        ship = card("Ship", "Legendary Artifact - Spacecraft", power="4", toughness="4")
        for leader in (walker, ship, card("Car", "Legendary Artifact - Vehicle")):
            deck, facts = registration("standard_brawl", leader, size=60)
            self.assertTrue(validate_deck(deck, facts, "standard_brawl")["legal"])
            deck, facts = registration("mtgo_commander_1v1", leader)
            with self.assertRaisesRegex(ValueError, "commander eligibility"):
                validate_deck(deck, facts, "mtgo_commander_1v1")
        deck, facts = registration("mtgo_commander_1v1", card("Leader"))
        facts["as_of"] = facts["eligibility"]["as_of"] = "2023-07-12"
        with self.assertRaisesRegex(ValueError, "retirement"):
            validate_deck(deck, facts, "mtgo_commander_1v1")
        for leader in (card("Plane", "Planeswalker"), card("Ship", "Legendary Artifact - Spacecraft")):
            with self.assertRaises(ValueError):
                validate_deck(*registration("brawl", leader), "brawl")

    def test_brawl_colorless_basic_type_exception_is_narrow(self):
        island = card("Island", "Basic Land - Island", color_identity=["U"], produced_mana=["U"])
        snow = card("Snow-Covered Island", "Basic Snow Land - Island", produced_mana=["U"])
        deck, facts = registration("brawl", card("Leader"), extras=[island, snow])
        self.assertEqual(validate_deck(deck, facts, "brawl")["color_identity"], [])
        for extra in (card("Swamp", "Basic Land - Swamp", produced_mana=["B"]),
                      card("Sea", "Land - Island", produced_mana=["U"]), card("Blue", "Instant", "U")):
            deck, facts = registration("brawl", card("Leader"), extras=[island, extra])
            with self.assertRaisesRegex(ValueError, "color identity"):
                validate_deck(deck, facts, "brawl")
        deck, facts = registration("duel_commander", card("Leader"), extras=[island])
        with self.assertRaisesRegex(ValueError, "color identity"):
            validate_deck(deck, facts, "duel_commander")

    def test_duel_restrictions_follow_the_role(self):
        edgar = card("Edgar Markov", colors="WBR")
        leader = card("Leader", colors="WBR")
        deck, facts = registration("duel_commander", leader, extras=[edgar])
        eligibility(facts, edgar["name"])["status"] = "banned_as_commander"
        self.assertTrue(validate_deck(deck, facts, "duel_commander")["legal"])
        deck["commanders"][0], deck["main"][0] = deck["main"][0], deck["commanders"][0]
        with self.assertRaisesRegex(ValueError, "banned_as_commander"):
            validate_deck(deck, facts, "duel_commander")
        eligibility(facts, edgar["name"])["status"] = "banned_in_deck"
        self.assertTrue(validate_deck(deck, facts, "duel_commander")["legal"])
        eligibility(facts, leader["name"])["status"] = "banned"
        with self.assertRaisesRegex(ValueError, "banned"):
            validate_deck(deck, facts, "duel_commander")

    def test_duel_partners_and_cast_limit(self):
        leaders = [card("West", colors="U", text="Partner"), card("East", colors="R", text="Partner")]
        deck, facts = registration("duel_commander", *leaders)
        result = validate_deck(deck, facts, "duel_commander")
        self.assertEqual(result["color_identity"], ["U", "R"])
        self.assertEqual(result["setup"]["library_size"], 98)
        self.assertTrue(result["setup"]["one_distinct_commander_cast_from_command_zone"])
        facts["cards"]["East"]["oracle_text"] = ""
        with self.assertRaisesRegex(ValueError, "pair"):
            validate_deck(deck, facts, "duel_commander")

    def test_companion_is_outside_and_checks_the_commander(self):
        companion = card("Jegantha, the Wellspring", colors="WUBRG",
                         text="Companion \u2014 No card in your starting deck has more than "
                              "one of the same mana symbol in its mana cost.")
        leader = card("Leader", colors="WUBRG")
        deck, facts = registration("duel_commander", leader, companion=companion)
        result = validate_deck(deck, facts, "duel_commander")
        self.assertEqual(result["total_cards"], 100)
        self.assertEqual(result["setup"]["companion"], companion["name"])
        self.assertEqual(result["setup"]["library_size"], 99)
        leader["mana_cost"] += "{W}"
        with self.assertRaisesRegex(ValueError, "repeated mana"):
            validate_deck(deck, facts, "duel_commander")
        lutri = card("Lutri, the Spellchaser", colors="UR")
        deck, facts = registration("duel_commander", leader, companion=lutri)
        eligibility(facts, lutri["name"])["status"] = "banned_as_companion"
        with self.assertRaisesRegex(ValueError, "banned_as_companion"):
            validate_deck(deck, facts, "duel_commander")
        deck["main"][0]["count"] -= 1
        deck["main"].extend(deck.pop("companion"))
        self.assertTrue(validate_deck(deck, facts, "duel_commander")["legal"])

    def test_pauper_uncommon_nonlegend_and_common_library(self):
        deck, facts = registration("pauper_commander", card("Scout", "Creature", power="1", toughness="1"))
        self.assertTrue(validate_deck(deck, facts, "pauper_commander")["legal"])
        for name, bad in (("Scout", ["paper:common"]), ("Scout", ["arena:uncommon"]),
                          ("Wastes", ["mtgo:uncommon"]), ("Wastes", None)):
            other = deepcopy(facts)
            eligibility(other, name)["rarities"] = bad
            with self.assertRaisesRegex(ValueError, "printing"):
                validate_deck(deck, other, "pauper_commander")
        deck2, facts2 = registration("pauper_commander", card("Ship", "Artifact - Spacecraft",
                                                              power="4", toughness="3"))
        self.assertTrue(validate_deck(deck2, facts2, "pauper_commander")["legal"])
        del facts2["cards"]["Ship"]["power"]
        with self.assertRaisesRegex(ValueError, "commander eligibility"):
            validate_deck(deck2, facts2, "pauper_commander")
        facts["cards"]["Scout"]["type_line"] = "Land Creature"
        with self.assertRaisesRegex(ValueError, "commander eligibility"):
            validate_deck(deck, facts, "pauper_commander")

    def test_oathbreaker_signature_is_required_in_the_sixty(self):
        walker = card("Walker", "Legendary Planeswalker", "U")
        spell = card("Draw", "Instant", "U")
        deck, facts = registration("oathbreaker", walker, size=60, spells=[spell])
        setup = validate_deck(deck, facts, "oathbreaker")["setup"]
        self.assertEqual(setup["command_zone"], ["Walker", "Draw"])
        self.assertEqual(setup["signatures"], [{"spell": "Draw", "requires_control_of": "Walker"}])
        self.assertEqual((setup["library_size"], setup["starting_life"], setup["commander_damage"]),
                         (58, 20, None))
        for change in ({"signature_spells": []}, {"companion": [row("Draw")]},
                       {"main": [row("Draw"), row("Wastes", 57)]}):
            with self.assertRaises(ValueError):
                validate_deck(deck | change, facts, "oathbreaker")
        spell["type_line"] = "Creature"
        with self.assertRaisesRegex(ValueError, "instant or sorcery"):
            validate_deck(deck, facts, "oathbreaker")

    def test_partner_signatures_use_individual_identities(self):
        leaders = [card(c, "Legendary Planeswalker", c, "Partner") for c in "UR"]
        spells = [card(c + " spell", "Sorcery", c) for c in "UR"]
        deck, facts = registration("oathbreaker", *leaders, size=60, spells=spells)
        self.assertEqual(validate_deck(deck, facts, "oathbreaker")["setup"]["library_size"], 56)
        deck["signature_spells"].reverse()
        with self.assertRaisesRegex(ValueError, "Oathbreaker"):
            validate_deck(deck, facts, "oathbreaker")


if __name__ == "__main__":
    unittest.main()
