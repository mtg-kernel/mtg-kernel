"""Offline checks using synthetic Standard lists and a synthetic XMage catalog."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import compare_standard_catalog_v1 as compare


def deck(key, *cards):
    return {
        "catalog_id": key,
        "formats": ["standard-2022-25-bo1"],
        "decklist": [{"name": name, "count": count} for name, count in cards],
    }


class StandardCatalogTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.catalog = []
        for key in sorted(compare.DECK_IDS):
            self.write_deck(key, "60 Plains")
            self.catalog.append(deck(key, ("Plains", 60)))

    def write_deck(self, key, text):
        (self.root / f"{key}.dck").write_text(text, encoding="utf-8")

    def replace(self, key, *cards):
        row = next(row for row in self.catalog if row["catalog_id"] == key)
        row.update(deck(key, *cards))

    def run_tool(self, expected, raw=None):
        path = self.root / "catalog.json"
        path.write_text(json.dumps(self.catalog) if raw is None else raw, encoding="utf-8")
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            result = compare.main([str(path), "--decks", str(self.root)])
        self.assertEqual(result, expected, err.getvalue() or out.getvalue())
        if expected == 2:
            self.assertFalse(out.getvalue())
            self.assertTrue(err.getvalue())
            return
        self.assertFalse(err.getvalue())
        return json.loads(out.getvalue())

    def test_counts_cross_order_printings_and_rows_with_no_sideboard_or_limited_cards(self):
        self.write_deck("Standard-MonoU", "30 [A:2] Island\n2 Braided Net\n30 [B:7] Island\nSB: 4 Plains")
        self.replace("Standard-MonoU", ("Braided Net // Braided Quipu", 2), ("Island", 59), ("Island", 1))
        self.catalog.append(dict(deck("draft", ("Other", 40)), formats=["fdn-limited-bo1"]))
        report = self.run_tool(0)
        self.assertEqual(report["matched"], 16)
        self.assertEqual(report["decks"]["Standard-MonoU"]["kernel_total"], 62)
        self.assertEqual(report["decks"]["Standard-MonoU"]["xmage_total"], 62)
        self.catalog.reverse()
        self.assertEqual(self.run_tool(0), report)

    def test_equal_totals_still_report_actual_land_counts_and_names_outside_pool(self):
        self.write_deck("Standard-MonoW", "16 Plains\n44 Forest")
        self.replace("Standard-MonoW", ("Plains", 12), ("Forest", 44), ("Cavern of Souls", 4))
        report = self.run_tool(1)
        self.assertEqual(report["matched"], 15)
        white = report["decks"]["Standard-MonoW"]
        self.assertEqual(white["differences"], {
            "Plains": {"kernel": 16, "xmage": 12},
            "Cavern of Souls": {"kernel": 0, "xmage": 4},
        })
        self.assertEqual(white["outside_kernel_pool"], ["Cavern of Souls"])

    def test_only_exact_verified_full_name_matches(self):
        key = "Standard16-RG"
        self.write_deck(key, "4 Questing Druid\n56 Forest")
        for name in ("Questing Druid // Wrong", "Questing Druid", "Forest // Wrong"):
            with self.subTest(name=name):
                self.replace(key, (name, 4), ("Forest", 56))
                diff = self.run_tool(1)["decks"][key]["differences"]
                self.assertEqual(diff[name]["xmage"], 4)
                self.assertEqual(diff["Questing Druid // Seek the Beast"]["kernel"], 4)
        self.replace(key, ("Questing Druid // Seek the Beast", 4), ("Forest", 56))
        self.run_tool(0)

    def test_canonically_equivalent_unknown_names_do_not_pass(self):
        self.write_deck("Standard16-UB", "60 Fictional Cafe\u0301")
        self.replace("Standard16-UB", ("Fictional Caf\u00e9", 60))
        result = self.run_tool(1)["decks"]["Standard16-UB"]
        self.assertEqual(result["differences"], {})
        self.assertEqual(result["outside_kernel_pool"], ["Fictional Caf\u00e9"])

    def test_missing_on_both_sides_and_wrong_format(self):
        key = self.catalog.pop()["catalog_id"]
        (self.root / f"{key}.dck").unlink()
        self.catalog[0]["formats"] = ["fdn-limited-bo1"]
        result = self.run_tool(1)
        self.assertEqual(result["missing_kernel"], [key])
        self.assertEqual(result["missing_xmage"], sorted([key, self.catalog[0]["catalog_id"]]))

    def test_an_extra_standard_list_fails_even_with_sixteen_matches(self):
        self.catalog.append(deck("New", ("Plains", 60)))
        result = self.run_tool(1)
        self.assertEqual(result["matched"], 16)
        self.assertEqual(result["unexpected_xmage"], ["New"])
        self.catalog.pop()
        self.write_deck("New", "60 Plains")
        self.assertEqual(self.run_tool(1)["unexpected_kernel"], ["New"])

    def test_duplicate_id_invalid_rows_and_counts_are_input_errors(self):
        item = deck("Standard-MonoR", ("Mountain", 60))
        for bad in ([item, item], {}, [None], [dict(item, formats="standard-2022-25-bo1")],
                    [dict(item, decklist=[])], [dict(item, decklist=[{}])],
                    [deck("Standard-MonoR", ("", 1))]):
            with self.subTest(bad=bad):
                self.run_tool(2, json.dumps(bad))
        for count in (True, 0, -1, 1.2, "4"):
            with self.subTest(count=count):
                self.run_tool(2, json.dumps([deck("Standard-MonoR", ("Mountain", count))]))
        self.run_tool(2, '[{"catalog_id":"x","catalog_id":"y","formats":["fdn-limited-bo1"]}]')
        self.run_tool(2, "invalid JSON")


if __name__ == "__main__":
    unittest.main()
