import json
from pathlib import Path
import sys
import tempfile
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import popular_coverage_v1 as coverage


def entry(main, side, fmt="modern"):
    return coverage.Entry.from_deck(fmt, {"main": main, "sideboard": side}, {"yorion"})


class PopularCoverage(unittest.TestCase):
    def test_exact_lists_ignore_order_and_spelling_but_keep_counts_and_repeats(self):
        decks = [
            entry({"Lórien Revealed": 2, "Island": 58}, {"Wear/Tear": 1}),
            entry({"Island": 58, "Lorien Revealed": 2}, {"Wear // Tear": 1}),
            entry({"Island": 58, "Lorien Revealed": 2}, {"Wear/Tear": 2}),
            entry({"Island": 59, "Lorien Revealed": 1}, {"Wear/Tear": 2}),
        ]
        result = coverage.counts(decks, {"lorienrevealed", "island"})
        self.assertEqual(result, {
            "entries": 4, "main": 4, "complete": 0,
            "distinct_main_total": 2, "distinct_main_matched": 2,
            "distinct_complete_total": 3, "distinct_complete_matched": 0,
        })

    def test_possible_companion_is_required_for_main_and_stays_in_sideboard(self):
        decks = [
            entry({"Island": 80}, {"Yorion": 1, "Spell Pierce": 1}),
            entry({"Island": 80}, {"Yorion": 2}),
            entry({"Island": 80}, {"Spell Pierce": 1}),
        ]
        before = coverage.census(decks, {"island"})
        self.assertEqual(before["all"]["main"], 1)
        self.assertEqual(before["all"]["distinct_main_total"], 2)
        after = coverage.census(decks, {"island", "yorion"})
        self.assertEqual(after["all"]["distinct_complete_total"], 3)
        self.assertEqual(coverage.delta(before, after)["modern"], {
            "main": 2, "complete": 1,
            "distinct_main_matched": 1, "distinct_complete_matched": 1,
        })

    def test_only_indexed_non_token_full_names_change_actual_counts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def write(path, data):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(data), encoding="utf-8")

            def card(name, **extra):
                return {"name": name, "engine_capability": "full", **extra}

            for path in coverage.REGISTRIES:
                write(root / path, {"version": 2, "cards": [card("Swamp")]})
            write(root / coverage.COMPANIONS, {"companions": []})
            deck = {"main": {"Swamp": 56, "Persist": 4}, "sideboard": {"Pest Control": 1}}
            events = [{"format": "modern", "url": "sample", "decks": [deck]}]
            write(root / "mtgo-challenge-decks-20261201-09.json", {"events": events})
            entries = [entry(deck["main"], deck["sideboard"])]
            plan = {
                "commit": coverage.BASE, "catalogs": coverage.REGISTRIES,
                "events": [{"url": "sample", "entries": 1}],
                "baseline": coverage.census(entries, {"swamp"}),
                "waves": [{
                    "groups": [{"group": 2, "cards": [{"name": "Persist"}]},
                               {"group": 4, "cards": [{"name": "Pest Control"}]}],
                    "coverage": coverage.census(entries, {"swamp", "persist", "pestcontrol"}),
                }],
            }
            write(root / "mtg-kernel-card-priorities-2026-12-10.json", plan)
            index = root / coverage.INDEX
            write(index, {"version": 1, "files": ["part/cards.json"]})
            write(index.parent / "part/cards.json", {"version": 2, "cards": [
                card("Persist"), card("Token", is_token=True),
                card("Pest Control", engine_capability="partial"),
            ]})
            write(index.parent / "unused.json", {"version": 2, "cards": [card("Pest Control")]})
            self.assertEqual(coverage.extension(index), {"persist"})
            report = coverage.report(root, root, project=["G04"])
            self.assertEqual(report["actual_minus_before"]["all"]["main"], 1)
            self.assertEqual(report["actual"]["all"]["complete"], 0)
            self.assertEqual(report["projected_minus_actual"]["all"]["complete"], 1)
            self.assertEqual(coverage.report(root, root, root)["actual_minus_before"]["all"]["main"], 0)
            write(index, {"version": 1, "files": ["../cards_v1.json"]})
            with self.assertRaisesRegex(ValueError, "invalid popular registry path"):
                coverage.extension(index)


if __name__ == "__main__":
    unittest.main()
