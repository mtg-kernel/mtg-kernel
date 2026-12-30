"""Small offline checks. Except for the cited ranked list, facts are test inputs."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))

from arena_constructed import import_arena, main, parse_arena  # noqa: E402


LAND = "Deck\n60 Island"
YORION = "Yorion, Sky Nomad"
LURRUS = "Lurrus of the Dream-Den"
DAY = "2026-12-07"
FIXTURE = Path(__file__).with_name("examples") / "arena_standard_landfall_20261207.txt"


def card(variant="tabletop", status="legal", **kwargs):
    return {"variant": variant, "status": status, "arena": True, **kwargs}


def snapshot(cards=None, fmt="standard", mode="bo1", day=DAY):
    return {
        "format": fmt, "mode": mode, "as_of": day, "source": "test facts",
        "cards": {"Island": card(), **(cards or {})},
    }


def check(text, cards=None, fmt="standard", mode="bo1", day=DAY, **kwargs):
    return import_arena(
        text, format_name=fmt, mode=mode, as_of=day,
        facts=snapshot(cards, fmt, mode, day), **kwargs,
    )["eligibility"]


class ArenaImport(unittest.TestCase):
    def test_exact_names_and_quantities(self):
        dfc = "Bala Ged Recovery // Bala Ged Sanctuary"
        text = (
            "\ufeffAbout\r\nName Test\r\n\r\nDeck\r\n"
            f"1 {dfc} (ZNR) 180\n2 {dfc}\n1 Éowyn, Fearless Knight (LTR) 247\n"
            "1 A-Esika's Chariot (KHM) 169\n1 Fire // Ice\n\nSideboard\n1 Fire // Ice"
        )
        deck = parse_arena(text)
        self.assertEqual(deck["maindeck"], [
            {"name": dfc, "count": 3}, {"name": "Éowyn, Fearless Knight", "count": 1},
            {"name": "A-Esika's Chariot", "count": 1}, {"name": "Fire // Ice", "count": 1},
        ])
        self.assertEqual(deck["sideboard"], [{"name": "Fire // Ice", "count": 1}])
        self.assertEqual(deck["companion"], [])

    def test_bad_exports(self):
        for text in (
            "", "Deck", "1 Island", "Commander\n1 Island\nDeck\n60 Island",
            "Deck\n0 Island", "Deck\n-1 Island", "Deck\n1.5 Island",
            "Deck\n1 Island (M21)", "Deck\n1 Island (M21) 15 junk",
            LAND + "\nDeck\n1 Island", "Companion\n" + LAND,
            "Companion\n2 Lutri, the Spellchaser\n" + LAND,
            "Companion\n1 A\n1 B\n" + LAND, "About\nDeck\n60 Island",
        ):
            with self.subTest(text=text), self.assertRaises(ValueError):
                parse_arena(text)

    def test_chosen_copy_and_extra_copies(self):
        text = f"Companion\n1 {YORION} (IKO) 232\nDeck\n80 Island\nSideboard\n2 {YORION}"
        deck = parse_arena(text)
        self.assertEqual(deck["companion"], [{"name": YORION, "count": 1}])
        self.assertEqual(deck["sideboard"], [{"name": YORION, "count": 1}])
        self.assertEqual(parse_arena(text, separate_companion=True)["sideboard"][0]["count"], 2)
        self.assertEqual(check(text, {YORION: card()}, "pioneer")["status"], "legal")
        for invalid in (text.replace("80", "79"), text + "\n14 Island",
                        text.replace("2 Yorion", "5 Yorion")):
            self.assertEqual(check(invalid, {YORION: card()}, "pioneer")["status"], "illegal")

    def test_companion_condition_is_deck_specific(self):
        text = f"Companion\n1 {LURRUS}\n{LAND}\nSideboard\n14 Island"
        for fact in (card(), card(companion_for={"Island": 61})):
            self.assertEqual(check(text, {LURRUS: fact}, "timeless")["status"], "unresolved")
        facts = {LURRUS: card(companion_for={"Island": 60})}
        self.assertEqual(check(text, facts, "timeless")["status"], "legal")
        self.assertEqual(check(text + "\n1 Island", facts, "timeless")["status"], "illegal")
        self.assertEqual(check(f"Companion\n1 Island\n{LAND}")["status"], "illegal")


class ArenaEligibility(unittest.TestCase):
    def test_modes_sizes_and_sideboard_cutover(self):
        for fmt in ("historic", "timeless", "alchemy", "standard", "pioneer"):
            for mode in ("bo1", "bo3"):
                with self.subTest(fmt=fmt, mode=mode):
                    valid = LAND + "\nSideboard\n15 Island"
                    self.assertEqual(check(valid, fmt=fmt, mode=mode)["status"], "legal")
                    self.assertEqual(check(valid + "\n1 Island", fmt=fmt, mode=mode)["status"],
                                     "illegal")
        eight = LAND + "\nSideboard\n8 Island"
        self.assertEqual(check(eight, day="2026-02-02")["status"], "illegal")
        self.assertEqual(check(eight, day="2026-02-03")["status"], "legal")
        self.assertEqual(check(eight, day="2026-02-02", mode="bo3")["status"], "legal")
        for n, result in ((59, "illegal"), (60, "legal"), (250, "legal"), (251, "illegal")):
            self.assertEqual(check(f"Deck\n{n} Island")["status"], result)

    def test_context_and_format_dates(self):
        for fmt, day in (("explorer", "2025-05-09"), ("pioneer", "2025-05-10"),
                         ("timeless", "2023-12-12"), ("alchemy", "2027-02-01")):
            self.assertEqual(check(LAND, fmt=fmt, day=day)["status"], "legal")
        for fmt, day in (("explorer", "2025-05-10"), ("pioneer", "2025-05-09"),
                         ("timeless", "2023-12-11"), ("alchemy", "2027-02-02"),
                         ("explorer", "2022-04-27"), ("standard", "2026-02-29"),
                         ("standard", "20261207"), ("brawl", DAY), ("commander", DAY)):
            with self.subTest(fmt=fmt), self.assertRaises(ValueError):
                check(LAND, fmt=fmt, day=day)
        with self.assertRaises(ValueError):
            check(LAND, mode="bo5")
        for facts in (snapshot(day="2026-12-06"), snapshot(mode="bo3"),
                      snapshot(fmt="alchemy"), {**snapshot(), "source": ""}):
            with self.assertRaises(ValueError):
                import_arena(LAND, format_name="standard", mode="bo1", as_of=DAY, facts=facts)

    def test_restricted_and_copy_exceptions(self):
        tutor = {"Vampiric Tutor": card(status="restricted", copy_limit="any")}
        one = LAND + "\nSideboard\n1 Vampiric Tutor"
        two = LAND + "\n1 Vampiric Tutor\nSideboard\n1 Vampiric Tutor"
        self.assertEqual(check(one, tutor, "timeless")["status"], "legal")
        self.assertIn("limit 1", check(two, tutor, "timeless")["errors"][0])
        with self.assertRaises(ValueError):
            check(one, tutor, "historic")
        five = LAND + "\n4 Opt (XLN) 65\nSideboard\n1 Opt (M21) 59"
        self.assertEqual(check(five, {"Opt": card()}, "pioneer")["status"], "illegal")
        rats = LAND + "\n7 Rat Colony"
        self.assertEqual(check(rats, {"Rat Colony": card(copy_limit="any")}, "historic")["status"],
                         "legal")
        dwarves = LAND + "\n8 Seven Dwarves"
        self.assertEqual(check(dwarves, {"Seven Dwarves": card(copy_limit=7)}, "pioneer")["status"],
                         "illegal")

    def test_rebalances_are_never_substituted(self):
        name = "A-Orcish Bowmasters"
        text = LAND + "\n1 " + name
        facts = {name: card("rebalanced_tabletop")}
        self.assertEqual(check(text, facts, "historic", day="2026-09-21")["status"], "legal")
        for fmt in ("historic", "alchemy"):
            self.assertEqual(check(text, facts, fmt, day="2026-09-22")["status"], "illegal")
        for fmt in ("timeless", "standard", "explorer"):
            self.assertEqual(check(text, facts, fmt, day="2025-01-01")["status"], "illegal")
        for cards in ({"Orcish Bowmasters": card()}, {name: card()}):
            self.assertEqual(check(text, cards, "historic")["status"], "unresolved")
        cards = {**facts, "Orcish Bowmasters": card()}
        self.assertEqual(check(text + "\n1 Orcish Bowmasters", cards, "historic",
                               day="2025-01-01")["status"], "unresolved")
        both = LAND + "\n4 Hengegate Pathway\n1 Hengegate Pathway // Mistgate Pathway"
        dfcs = {"Hengegate Pathway": card(), "Hengegate Pathway // Mistgate Pathway": card()}
        self.assertEqual(check(both, dfcs, "pioneer")["status"], "unresolved")

    def test_digital_only_and_unmodeled(self):
        for name, variant in (("Oracle of the Alpha", "digital"),
                              ("Summitfest Closing Ceremony", "rebalanced_digital")):
            facts = {name: card(variant)}
            text = LAND + "\n1 " + name
            for fmt in ("historic", "alchemy", "timeless"):
                self.assertEqual(check(text, facts, fmt)["status"], "legal")
            for fmt in ("pioneer", "standard"):
                self.assertEqual(check(text, facts, fmt)["status"], "illegal")
            report = import_arena(text, format_name="historic", mode="bo1", as_of=DAY,
                                  facts=snapshot(facts, "historic"), catalog=["Island", name],
                                  modeled=["Island"])
            self.assertEqual(report["digital_only"], [name])
            self.assertEqual(report["catalog"]["missing"], [])
            self.assertEqual(report["modeled"], {"matched": ["Island"], "missing": [name]})
            self.assertEqual(report["gameplay"], "not_evaluated")

    def test_catalog_is_not_eligibility(self):
        report = import_arena(LAND, format_name="standard", mode="bo1", as_of=DAY,
                              catalog=["Island"])
        self.assertEqual(report["eligibility"]["status"], "unresolved")
        self.assertEqual(report["catalog"]["missing"], [])
        for fact in (card(arena=False), card(status="banned"), card(status="suspended"),
                     card(status="not_legal")):
            self.assertEqual(check(LAND, {"Island": fact}, catalog=["Island"])["status"], "illegal")
        for fact in ({}, card(status="ok"), card(arena=1), card("unknown"), card(copy_limit=True),
                     card(restricted=True)):
            with self.assertRaises(ValueError):
                check(LAND, {"Island": fact})

    def test_ranked_landfall_cli(self):
        # Anonymous Dec 7 Arena ranked sample, transcribed from the linked list in the docs.
        # These test facts simulate caller coverage, not an official card database.
        text = FIXTURE.read_text(encoding="utf-8")
        deck = parse_arena(text)
        self.assertEqual(sum(r["count"] for r in deck["maindeck"]), 60)
        self.assertEqual(sum(r["count"] for r in deck["sideboard"]), 15)
        self.assertIn({"name": "Sazh's Chocobo", "count": 4}, deck["maindeck"])
        self.assertIn({"name": "Hard-Hitting Question", "count": 3}, deck["sideboard"])
        cards = {r["name"]: card() for rows in deck.values() for r in rows}
        args = [str(FIXTURE), "--format", "standard", "--mode", "bo3", "--as-of", DAY]
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "facts.json"
            path.write_text(json.dumps(snapshot(cards, mode="bo3")), encoding="utf-8")
            with redirect_stdout(StringIO()) as out:
                self.assertEqual(main(args + ["--facts", str(path)]), 0)
            self.assertEqual(json.loads(out.getvalue())["maindeck"], deck["maindeck"])
            with redirect_stdout(StringIO()):
                self.assertEqual(main(args), 1)
            path.write_text('{"cards": {}, "cards": {}}', encoding="utf-8")
            with redirect_stderr(StringIO()) as err, self.assertRaises(SystemExit) as exc:
                main(args + ["--facts", str(path)])
            self.assertEqual(exc.exception.code, 2)
            self.assertIn("duplicate JSON key", err.getvalue())


if __name__ == "__main__":
    unittest.main()
