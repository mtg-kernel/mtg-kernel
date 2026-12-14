"""Offline Commander deck checks, independent of Git history and network access."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from tools.formats_v1 import commander_decks as cd


def row(name, count=1):
    return {"name": name, "count": count}


def deck(name):
    return {"commanders": [row(name)], "main": [row("Forest", 99)]}


class CommanderDeckTests(unittest.TestCase):
    def test_pinned_precons(self):
        decks = cd.load_decks(cd.FIXTURES)
        self.assertEqual(len(decks), 7)
        for data in decks.values():
            self.assertEqual(set(data), {"commanders", "main"})
            self.assertEqual(data["commanders"][0]["count"], 1)
            self.assertEqual(len(data["commanders"]), 1)
            self.assertEqual(sum(r["count"] for r in data["main"]), 99)
            self.assertEqual(len(data["main"]), len(cd.quantities(data["main"])))
        self.assertEqual(cd.deck_counts(decks["BreedLethality_C16"])["Forest"], 7)
        self.assertEqual(decks["HeavenlyInferno_CMD"]["commanders"], [row("Kaalia of the Vast")])
        report = cd.coverage(decks, set())
        self.assertEqual((report["distinct"], report["copies"]), (496, 700))

    def test_separate_zones_and_add_multiple_printings(self):
        data = {"type": "Commander Deck", "code": "SET", "name": "Example",
                "releaseDate": "2025-05-01", "source": "https://example.org",
                "commander": [row("A"), row("B")],
                "mainBoard": [row("Island", 49), row("Island", 49)]}
        for zone in ("tokens", "displayCommander", "sideBoard", "companion", "maybeboard"):
            data[zone] = [row("Excluded")]
        with TemporaryDirectory() as directory:
            path = Path(directory) / "Example_SET.json"
            path.write_text(json.dumps({"data": data, "meta": {
                "date": "2025-06-01", "version": "5"}}), encoding="utf-8")
            out = path.parent / "out"
            cd.import_decks([path], out)
            self.assertEqual(cd.load_decks(out)[path.stem], {
                "commanders": [row("A"), row("B")], "main": [row("Island", 98)]})
            (out / "decks" / path.name).write_bytes(b"{}")
            with self.assertRaisesRegex(ValueError, "hash mismatch"):
                cd.load_decks(out)

    def test_excluded_cards_cannot_fill_or_inflate_deck(self):
        for bad in (98, 100, 0, -1, True, 99.0, "99"):
            with self.subTest(count=bad), self.assertRaises(ValueError):
                cd.normalize({"type": "Commander Deck", "commander": [row("A")],
                              "mainBoard": [row("Forest", bad)], "tokens": [row("Token")]})
        for extra in ({"side": "b"}, {"layout": "token"}):
            with self.assertRaises(ValueError):
                cd.normalize({"type": "Commander Deck", "commander": [row("A")],
                              "mainBoard": [dict(row("Forest", 99), **extra)]})

    def test_exact_playable_names_and_frequency_before_copies(self):
        card = {"name": "A", "decks": ["fixture"], "engine_capability": "full"}
        names = cd.playable_names({"version": 2, "cards": [
            card, dict(card, name="Forest", is_token=True), dict(card, name="a", decks=[]),
            dict(card, name="B", engine_capability="partial")]})
        self.assertEqual(names, {"A"})
        decks = {"one": deck("A"), "two": deck("a"), "three": deck("a")}
        decks["one"]["main"] = [row("Island", 99)]
        decks["two"]["main"] = [row("Mountain", 99)]
        report = cd.coverage(decks, names)
        self.assertEqual(report["copies_matched"], 1)
        self.assertEqual(report["missing_by_deck_frequency"][0],
                         {"name": "a", "copies": 2, "decks": 2})
        self.assertEqual(cd.coverage(decks, names | {"Island"})["complete_by_name"], 1)

    def test_hydrate_preserves_faces_and_rejects_ambiguous_or_inexact_names(self):
        forest = {"lang": "en", "name": "Forest", "layout": "normal",
                  "oracle_id": "forest", "produced_mana": ["G"]}
        front = {"lang": "en", "name": "Front // Back", "layout": "modal_dfc",
                 "oracle_id": "dfc", "card_faces": [{"name": "Front"}, {"name": "Back"}]}
        cards = [forest, front, dict(front, lang="fr")]
        for key in ("Front", "Front // Back"):
            facts = cd.hydrate({"test": deck(key)}, cards, "2026-12-10")
            self.assertEqual(facts, {"as_of": "2026-12-10", "cards": {key: front, "Forest": forest}})
        for key in ("Back", "front", "Front/Back"):
            with self.assertRaisesRegex(ValueError, "missing exact"):
                cd.hydrate({"test": deck(key)}, cards, "2026-12-10")
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            cd.hydrate({"test": deck("Front")}, cards + [dict(front, oracle_id="other")],
                       "2026-12-10")
        with self.assertRaisesRegex(ValueError, "missing exact"):
            cd.hydrate({"test": deck("Front")}, [forest, dict(front, layout="split")],
                       "2026-12-10")


if __name__ == "__main__":
    unittest.main()
