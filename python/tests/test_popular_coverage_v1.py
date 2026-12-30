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
    def test_aliases_and_two_faced_identities_do_not_admit_individual_halves(self):
        def identity(target, name, layout, faces):
            return dict(target=target, mtgo=target.replace(" // ", "/"), name=name,
                        layout=layout, faces=faces, oracle_id=name)

        aliases = coverage.identity_map(
            [dict(mtgo_name="Detect Intrusion", front_name="Spider-Sense",
                  oracle_name="Spider-Sense", oracle_id="Spider-Sense")],
            [
                identity("Detect Intrusion", "Spider-Sense", "normal", []),
                identity("Wear // Tear", "Wear // Tear", "split", ["Wear", "Tear"]),
                identity("The Legend of Roku", "The Legend of Roku // Avatar Roku",
                         "transform", ["The Legend of Roku", "Avatar Roku"]),
                identity("Darkbore Pathway", "Darkbore Pathway // Slitherbore Pathway",
                         "modal_dfc", ["Darkbore Pathway", "Slitherbore Pathway"]),
            ],
        )
        deck = {"main": {"Detect Intrusion": 2, "Spider-Sense": 1},
                "sideboard": {"Wear/Tear": 1, "Darkbore Pathway": 2, "The Legend of Roku": 1}}
        row = coverage.Entry.from_deck("standard", deck, set(), aliases)
        self.assertEqual(row.main, (("spidersense", 3),))
        self.assertEqual(row.registered, {"spidersense", "weartear", "darkborepathway",
                                          "thelegendofroku"})
        self.assertEqual(aliases["darkborepathwayslitherborepathway"], "darkborepathway")
        self.assertEqual(aliases["thelegendofrokuavatarroku"], "thelegendofroku")
        self.assertTrue({"wear", "tear", "slitherborepathway", "avatarroku"}.isdisjoint(aliases))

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

    def test_fixture_needs_exact_source_counts_and_no_ambiguous_companion(self):
        deck = {"label": "sample", "format": "modern", "targets": ["Persist"],
                "main": {"Swamp": 56, "Persist": 4}, "sideboard": {"Island": 15}}
        source = entry(deck["main"], deck["sideboard"])

        def check():
            return coverage.check_fixtures([deck], [source], {"yorion"},
                                           {"island", "swamp"}, {"persist"})

        self.assertEqual(check(), 1)
        deck["main"] = {"Swamp": 57, "Persist": 3}
        with self.assertRaisesRegex(ValueError, "distinct sample list"):
            check()
        deck["sideboard"] = {"Yorion": 1, "Island": 14}
        with self.assertRaisesRegex(ValueError, "unconfirmed companion"):
            check()

    def test_exact_import_does_not_apply_fuzzy_matches_to_deck_rows(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cards = [{"name": name, "engine_capability": "full"}
                     for name in ["Lorien Revealed", "Wear // Tear", "Spider-Sense"]]
            for path in coverage.REGISTRIES:
                registry = root / path
                registry.parent.mkdir(parents=True, exist_ok=True)
                registry.write_text(json.dumps({"version": 2, "cards": cards}), encoding="utf-8")
            index = root / coverage.INDEX
            index.parent.mkdir(parents=True)
            index.write_text(json.dumps({"version": 1, "files": []}), encoding="utf-8")
            aliases = index.with_name("deck_aliases.json")
            aliases.write_text(json.dumps({"Wear/Tear": "Wear // Tear",
                                           "Detect Intrusion": "Spider-Sense"}), encoding="utf-8")
            events = [{"decks": [
                {"main": {"Lorien Revealed": 1}, "sideboard": {"Wear/Tear": 1}},
                {"main": {"Detect Intrusion": 1}, "sideboard": {"WearTear": 1}},
                {"main": {"L\u00f3rien Revealed": 1}, "sideboard": {}},
            ]}]
            actual = coverage.exact_import(events, root, set(), {"detectintrusion": "spidersense"})
            self.assertEqual(actual["canonical_only"], {"main": 1, "complete": 0})
            self.assertEqual(actual["with_deck_aliases"], {"main": 2, "complete": 1})
            with self.assertRaisesRegex(ValueError, "Oracle identity"):
                coverage.exact_import(events, root, set(), {})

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
            write(root / coverage.FIXTURES, [])
            deck = {"main": {"Swamp": 56, "Persist": 4}, "sideboard": {"Pest Control": 1}}
            events = [{"format": "modern", "url": "sample", "decks": [deck]}]
            write(root / "mtgo-challenge-decks-20261201-09.json", {"events": events})
            entries = [entry(deck["main"], deck["sideboard"])]
            plan = {
                "commit": coverage.BASE, "catalogs": coverage.REGISTRIES,
                "events": [{"url": "sample", "entries": 1}],
                "baseline": coverage.census(entries, {"swamp"}),
                "waves": [{
                    "cumulative": 2,
                    "groups": [{"group": 2, "cards": [{"name": "Persist"}]},
                               {"group": 4, "cards": [{"name": "Pest Control"}]}],
                    "coverage": coverage.census(entries, {"swamp", "persist", "pestcontrol"}),
                }],
            }
            write(root / "mtg-kernel-card-priorities-2026-12-10.json", plan)
            write(root / "scryfall-identities-20261210.json", {"cards": []})
            write(root / "omenpaths-alias-check-20261210.json", {
                "aliases": [], "coverage_by_oracle_alias": [
                    {"targets": 0, "coverage": plan["baseline"]},
                    {"targets": 2, "coverage": plan["waves"][0]["coverage"]},
                ],
            })
            index = root / coverage.INDEX
            write(index, {"version": 1, "files": ["part/cards.json"]})
            write(index.parent / "part/cards.json", {"version": 2, "cards": [
                card("Persist"), card("Token", is_token=True),
                card("Pest Control", engine_capability="partial"),
            ]})
            write(index.parent / "unused.json", {"version": 2, "cards": [card("Pest Control")]})
            self.assertEqual(coverage.extension(index), {"persist"})
            report = coverage.report(root, root, project=["G04"])["raw"]
            self.assertEqual(report["actual_minus_before"]["all"]["main"], 1)
            self.assertEqual(report["actual"]["all"]["complete"], 0)
            self.assertEqual(report["projected_minus_actual"]["all"]["complete"], 1)
            same = coverage.report(root, root, root)["alias_resolved"]
            self.assertEqual(same["actual_minus_before"]["all"]["main"], 0)
            write(index, {"version": 1, "files": ["../cards_v1.json"]})
            with self.assertRaisesRegex(ValueError, "invalid popular registry path"):
                coverage.extension(index)


if __name__ == "__main__":
    unittest.main()
