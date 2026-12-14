"""Offline registration checks. Run with unittest discover -s tools/formats_v1 -p test_limited_registration.py."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import limited_registration as registration
from limited_decks_v1 import DeckEntry, ImportedDeck, parse_dck
from limited_draft_v1 import DraftSession


def check(pool, build, format_name="sealed"):
    result = registration.register(format_name, parse_dck(pool), [[parse_dck(build)]])
    return result["matches"][0][0]


class RegistrationTests(unittest.TestCase):
    def cli(self, *args, error=None):
        out, err = StringIO(), StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            status = registration.main(list(map(str, args)))
        if error is not None:
            self.assertEqual(status, 2)
            self.assertEqual(out.getvalue(), "")
            self.assertIn(error, json.loads(err.getvalue())["error"])
            return
        self.assertEqual(status, 0, err.getvalue())
        self.assertEqual(err.getvalue(), "")
        return json.loads(out.getvalue())

    def test_published_sealed_pool(self):
        examples = HERE / "examples"
        result = self.cli("--format", "sealed", "--pool", examples / "dom_sealed_pool.dck",
                          "--match", examples / "dom_sealed_main.dck")
        self.assertEqual(result["eligibility"], "pool_partition_only")
        self.assertEqual(result["game_support"], "unchecked")
        self.assertEqual(sum(result["acquired"].values()), 86)
        build = result["matches"][0][0]
        self.assertEqual(sum(build["mainboard"].values()), 40)
        self.assertEqual(sum(build["sideboard"].values()), 62)
        self.assertEqual(build["basic_additions"], {"Swamp": 8, "Island": 8})
        self.assertEqual(build["sideboard"]["Feral Abomination"], 1)
        self.assertEqual(build["sideboard"]["Tragic Poet"], 3)
        self.assertNotIn("Opt", build["sideboard"])

    def test_fifth_copy_across_rows_and_zones_and_no_size_ceiling(self):
        pool = "2 [FDN:227] Llanowar Elves\nSB: 3 Llanowar Elves\nSB: 20 Opt"
        build = check(pool, "5 Llanowar Elves\n36 Forest", "pick-two-draft")
        self.assertEqual(build["sideboard"], {"Opt": 20})
        self.assertEqual(build["mainboard"]["Llanowar Elves"], 5)
        with self.assertRaisesRegex(ValueError, "minimum is 40"):
            check(pool, "5 Llanowar Elves\n34 Forest")
        with self.assertRaisesRegex(ValueError, "beyond acquired pool.*Llanowar Elves"):
            check(pool, "5 Llanowar Elves\n35 Forest\nSB: 1 Llanowar Elves\nSB: 20 Opt")

    def test_only_exact_ordinary_basic_names_are_free_in_either_zone(self):
        pool = "1 Wastes\n1 Snow-Covered Island\n1 Forest"
        build = check(pool, "1 Wastes\n1 Snow-Covered Island\n8 Forest\n8 Island\n8 Mountain\n"
                            "8 Plains\n6 Swamp\nSB: 2 Forest\nSB: 1 Swamp")
        self.assertEqual(build["basic_additions"],
                         {"Forest": 9, "Island": 8, "Mountain": 8, "Plains": 8, "Swamp": 7})
        for name in ("Wastes", "Snow-Covered Island", "forest", "Opt"):
            for extra in ("", "SB: "):
                with self.subTest(name=name, zone=extra), self.assertRaisesRegex(ValueError, "beyond acquired"):
                    check(pool, f"40 Forest\n{extra}2 {name}")

    def test_explicit_reserve_cannot_drop_opened_basics_or_other_cards(self):
        for name in ("Forest", "Opt"):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "unassigned.*" + name):
                check(f"1 {name}\n1 Cast Down", "40 Swamp\nSB: 1 Cast Down")

    def test_rebuild_recomputes_reserve_and_additions_then_restores_both_zones(self):
        pool = parse_dck("3 Opt\n1 Forest\n2 Cast Down")
        start = parse_dck("3 Opt\n37 Island")
        change = parse_dck("2 Cast Down\n38 Swamp\nSB: 3 Opt\nSB: 1 Forest")
        reset = parse_dck("37 Island\n1 Opt\n2 Opt\nSB: 1 Forest\nSB: 2 Cast Down")
        matches = registration.register("booster-draft", pool, [[start, change], [reset]])["matches"]
        self.assertEqual(matches[0][0], matches[1][0])
        self.assertEqual(matches[0][1]["basic_additions"], {"Swamp": 38})
        self.assertEqual(matches[0][1]["sideboard"], {"Opt": 3, "Forest": 1})
        extra = parse_dck("3 Opt\n37 Island\nSB: 2 Cast Down\nSB: 2 Forest")
        for wrong in (change, extra):
            with self.assertRaisesRegex(ValueError, "match 2: restore"):
                registration.register("sealed", pool, [[start, change], [wrong]])
        with self.assertRaisesRegex(ValueError, "match 1, game 3.*beyond acquired"):
            registration.register("sealed", pool, [[start, change, parse_dck("4 Opt\n36 Island")]])

    def test_continuous_construction_still_checks_original_pool(self):
        with tempfile.TemporaryDirectory() as tmp:
            pool, a, b = [Path(tmp) / file for file in ("pool.dck", "a.dck", "b.dck")]
            pool.write_text("1 Opt\n1 Cast Down", encoding="utf-8")
            a.write_text("1 Opt\n39 Island", encoding="utf-8")
            b.write_text("1 Cast Down\n39 Swamp", encoding="utf-8")
            args = ("--format", "sealed", "--pool", pool, "--match", a, b, "--match", b)
            self.cli(*args, error="match 2: restore")
            result = self.cli(*args, "--continuous-construction")
            self.assertEqual(result["matches"][1][0]["sideboard"], {"Opt": 1})
            b.write_text("2 Cast Down\n38 Swamp", encoding="utf-8")
            self.cli(*args, "--continuous-construction", error="match 1, game 2")

    def test_replay_requires_completed_draft_and_uses_only_requested_seat(self):
        session = DraftSession(((parse_dck("1 Llanowar Elves"), parse_dck("1 Healer's Hawk")),))
        with tempfile.TemporaryDirectory() as tmp:
            record, deck = Path(tmp) / "draft.json", Path(tmp) / "build.dck"
            deck.write_text("1 Llanowar Elves\n39 Forest", encoding="utf-8")
            args = ("--fdn-draft", record, "--seat", 0, "--match", deck)
            record.write_text(json.dumps(session.record()), encoding="utf-8")
            self.cli("--format", "booster-draft", *args, error="draft must complete")
            for seat in range(2):
                session.pick(seat, session.view(seat).prompt, 0)
            record.write_text(json.dumps(session.record()), encoding="utf-8")
            result = self.cli("--format", "booster-draft", *args)
            self.assertEqual(result["acquired"], {"Llanowar Elves": 1})
            self.assertNotIn("Healer's Hawk", json.dumps(result))
            for variant in ("sealed", "pick-two-draft"):
                self.cli("--format", variant, *args, error="requires --format booster-draft")
            deck.write_text("1 Healer's Hawk\n39 Plains", encoding="utf-8")
            self.cli("--format", "booster-draft", *args, error="beyond acquired pool")

    def test_unsupported_variants_and_invalid_inventory(self):
        deck = parse_dck("40 Island")
        for variant in ("commander-draft", "team-sealed", "cube"):
            with self.assertRaisesRegex(ValueError, "unsupported"):
                registration.register(variant, deck, [[deck]])
        for count in (True, -1, 0, 1.5):
            pool = ImportedDeck(None, (DeckEntry(count, "Opt"),), ())
            with self.assertRaisesRegex(ValueError, "positive integer"):
                registration.register("sealed", pool, [[deck]])
        with self.assertRaisesRegex(ValueError, "empty acquired pool"):
            registration.register("sealed", ImportedDeck(None, (), ()), [[deck]])
        with self.assertRaisesRegex(ValueError, "one build"):
            registration.register("sealed", deck, [[]])


if __name__ == "__main__":
    unittest.main()
