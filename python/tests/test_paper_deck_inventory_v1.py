"""Check the public inputs and distinguish archived replay from qualification."""
from __future__ import annotations

from collections import Counter
import hashlib
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_deck_inventory_v1 as audit


class PaperDeckInventory(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.formats = audit.inventory()["formats"]

    def test_public_ids_and_per_format_counts(self):
        # Hash the catalog-id -> v2 deck-id map independent of registry growth.
        for fmt, size, copies, names, exclusive, expected in (
            (audit.PAUPER, 9, 540, 121, (8, 16),
             "943520b618e60b53a90a09ad2b9c26b0e5b1235fac7d06c26cd1955e099b372f"),
            (audit.STANDARD, 16, 962, 230, (7, 18),
             "3d0b3d8f8df5f1045b01504c02cdd5bfbc2c07dc3779f2e1dbff474066dbb452"),
        ):
            report = self.formats[fmt]
            decks = report["lists"]
            self.assertEqual((len(decks), report["unique_lists"], len(report["proposed_groups"])),
                             (size, size, size))
            self.assertEqual((report["copies"], report["distinct_names"]), (copies, names))
            self.assertEqual(audit.digest({k: v["deck_id"] for k, v in decks.items()}), expected)
            self.assertEqual(report["duplicates"], [])
            self.assertEqual(len(report["overlaps"]), size * (size - 1) // 2)
            counts = [len(d["exclusive_nonbasic_names"]) for d in decks.values()]
            self.assertEqual((min(counts), max(counts)), exclusive)
            for key, deck in decks.items():
                self.assertFalse(deck["all_names_in_other_lists"])
                self.assertFalse(deck["registry_blockers"])
                self.assertEqual(deck["copies"], 62 if key == "Standard-MonoU" else 60)

    def test_protocol_golden_and_xmage_shared_lists(self):
        self.assertEqual(audit.deck_id(Counter({"Mountain": 18, "Lightning Bolt": 4})),
                         "sha256:0df0a001e3c4b74b1061b21e319a645f32fbe3173120e432864e14d6d6f2f5d2")
        lists = self.formats[audit.STANDARD]["lists"]
        self.assertEqual(lists["Standard16-RG"]["deck_id"],
                         "sha256:c6092be72a63ed4a15f12b81a893bb8664bfeaf68dd1b2b6db91aca92cc04287")
        self.assertEqual(lists["Standard16-UB"]["deck_id"],
                         "sha256:2977269edadb8c65318ae818f9c3ef6cd1de5094501feb4566a4d31ca8dc02bb")

    def test_archive_covers_each_seat_once_per_pair_and_no_pauper_claim(self):
        self.assertNotIn("historical_replay", self.formats[audit.PAUPER])
        report = self.formats[audit.STANDARD]
        sessions = report["historical_replay"]["sessions"]
        ids = sorted(report["lists"])
        self.assertEqual(len(sessions), 8)
        for i, row in enumerate(sessions):
            self.assertEqual(row["decks"], ids[2 * i:2 * i + 2])
            self.assertEqual(row["seed"], 0x5354444D0000 + i)
            self.assertEqual(len(row["casts_by_seat"]), 2)
            self.assertGreater(min(row["casts_by_seat"]), 0)

    def test_rejects_stale_or_relabelled_archives(self):
        files = {p.stem: p.read_bytes() for p in (audit.standard.POOL / "decks").glob("*.dck")}
        manifest = audit.limited.load_json(
            (audit.ROOT / "docs/reports/standard_completion_manifest_v1.json").read_bytes())
        files["Standard-MonoU"] += b"\n"
        with self.assertRaisesRegex(ValueError, "deck bytes"):
            audit.standard_history(manifest, files)
        manifest["input_archive_file_sha256"]["data/standard/magezero_v1/decks/Standard-MonoU.dck"] = (
            hashlib.sha256(files["Standard-MonoU"]).hexdigest())
        with self.assertRaisesRegex(ValueError, "input identity"):
            audit.standard_history(manifest, files)
        manifest["sessions"][0]["casts_by_seat"][1] = 0
        with self.assertRaisesRegex(ValueError, "session identity"):
            audit.standard_history(manifest, files)

    def test_transitive_overlap_uses_larger_nonbasic_denominator(self):
        # A and C share 8/10 but both share 9/10 with B. D shares 10/12
        # with A. All four share many basics which must not affect the result.
        report = audit.summarize({
            "A": Counter(x=10, Island=40), "B": Counter(x=9, y=1, Island=40),
            "C": Counter(x=8, y=2, Island=40), "D": Counter(x=12, Island=40),
        }, {})
        self.assertEqual(report["proposed_groups"], [["A", "B", "C"], ["D"]])
        self.assertEqual(report["lists"]["B"]["registry_blockers"],
                         {"x": "missing", "y": "missing", "Island": "missing"})

    def test_duplicate_aliases_unicode_and_basic_only_lists(self):
        report = audit.summarize({
            "A": Counter({"Braided Net": 1, "L\u00f3rien Revealed": 3}),
            "B": Counter({"Lo\u0301rien Revealed": 3, "Braided Net // Braided Quipu": 1}),
            "C": Counter(Island=60), "D": Counter(Island=59), "E": Counter(Island=60),
        }, {})
        self.assertEqual(report["duplicates"], [["A", "B"], ["C", "E"]])
        self.assertEqual(report["proposed_groups"], [["A", "B"], ["C", "E"], ["D"]])
        self.assertTrue(report["lists"]["A"]["all_names_in_other_lists"])
        with self.assertRaises(ValueError):
            audit.summarize({"A": Counter(x=True)}, {})


if __name__ == "__main__":
    unittest.main()
