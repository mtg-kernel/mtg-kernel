"""Compare Kernel's 16 Standard mainboards with a local Spellbench XMage catalog.

Pass the local catalog.json from Spellbench's XMage overlay as the first argument.
Compare by catalog_id and NFC card name, ignoring order, printings and sideboards.
Exit 0 for matching known cards and counts, 1 for drift, 2 for invalid input.
This checks deck contents only. It makes no claim about gameplay or ratings.
"""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import sys
import unicodedata

import limited_decks_v1 as limited


POOL = limited.REPO_ROOT / "data/standard/magezero_v1"
FORMAT = "standard-2022-25-bo1"
DECK_IDS = {f"Standard-Mono{color}" for color in "WUBRG"} | {
    f"Standard16-{suffix}" for suffix in ("5C", "BW", "GB", "GW", "RB", "RG", "RW", "UB", "UG", "UR", "UW")
}

# Kernel .dck files use the front names. Match Spellbench's explicit FULL_NAMES
# at jackmaiorino/spellbench 676ce9a1260d742d914bf62ff3e9c759d5cb231a,
# engines/xmage/tests/x5/make_catalog.py. Preserve the complete XMage name.
FULL_NAMES = {
    "Braided Net": "Braided Net // Braided Quipu",
    "Brutal Cathar": "Brutal Cathar // Moonrage Brute",
    "Cecil, Dark Knight": "Cecil, Dark Knight // Cecil, Redeemed Paladin",
    "Clay-Fired Bricks": "Clay-Fired Bricks // Cosmium Kiln",
    "Etali, Primal Conqueror": "Etali, Primal Conqueror // Etali, Primal Sickness",
    "Fable of the Mirror-Breaker": "Fable of the Mirror-Breaker // Reflection of Kiki-Jiki",
    "Graveyard Trespasser": "Graveyard Trespasser // Graveyard Glutton",
    "Imodane's Recruiter": "Imodane's Recruiter // Train Troops",
    "Mosswood Dreadknight": "Mosswood Dreadknight // Dread Whispers",
    "Ojer Axonil, Deepest Might": "Ojer Axonil, Deepest Might // Temple of Power",
    "Polukranos Reborn": "Polukranos Reborn // Polukranos, Engine of Ruin",
    "Questing Druid": "Questing Druid // Seek the Beast",
    "Spring-Loaded Sawblades": "Spring-Loaded Sawblades // Bladewheel Chariot",
    "Thousand Moons Smithy": "Thousand Moons Smithy // Barracks of the Thousand",
    "Virtue of Loyalty": "Virtue of Loyalty // Ardenvale Fealty",
}


def kernel_name(name: str) -> str:
    name = unicodedata.normalize("NFC", name)
    return FULL_NAMES.get(name, name)


def kernel_decks(directory: Path) -> dict[str, Counter[str]]:
    decks = {}
    if not directory.is_dir():
        raise ValueError(f"expected a deck directory at {directory}")
    for path in sorted(directory.glob("*.dck")):
        main = limited.parse_dck(path.read_text(encoding="utf-8-sig")).mainboard
        counts = Counter()
        for card in main:
            counts[kernel_name(card.name)] += card.count
        decks[path.stem] = counts
    return decks


def xmage_decks(data: bytes) -> dict[str, Counter[str]]:
    # Use the deck parser's JSON checks, but accept the catalog's array root.
    catalog = json.loads(
        data, object_pairs_hook=limited._unique_object, parse_constant=limited._reject_constant
    )
    if not isinstance(catalog, list):
        raise ValueError("expected a catalog array")
    decks = {}
    seen = set()
    for i, deck in enumerate(catalog):
        if not isinstance(deck, dict):
            raise ValueError(f"catalog entry {i} must be an object")
        key, formats = deck.get("catalog_id"), deck.get("formats")
        if not isinstance(key, str) or not key.strip() or key in seen:
            raise ValueError(f"catalog entry {i} has a missing or duplicate catalog_id")
        seen.add(key)
        if not isinstance(formats, list) or not formats or not all(
            isinstance(f, str) and f.strip() for f in formats
        ):
            raise ValueError(f"{key} has invalid formats")
        if FORMAT not in formats:
            continue
        rows = deck.get("decklist")
        if not isinstance(rows, list) or not rows:
            raise ValueError(f"{key} needs a nonempty decklist")
        counts = Counter()
        for j, row in enumerate(rows):
            if not isinstance(row, dict):
                raise ValueError(f"{key} row {j} must be an object")
            name, count = row.get("name"), row.get("count")
            if not isinstance(name, str) or not name.strip() or type(count) is not int or count <= 0:
                raise ValueError(f"{key} row {j} needs a name and a positive integer count")
            counts[unicodedata.normalize("NFC", name)] += count
        decks[key] = counts
    return decks


def compare_catalog(directory: Path, data: bytes) -> dict:
    kernel = kernel_decks(directory)
    xmage = xmage_decks(data)
    names = limited.load_json((POOL / "card_names.json").read_bytes())["card_names"]
    pool = {kernel_name(name) for name in names} | set(limited.BASIC_LANDS)
    decks = {}
    matched = 0
    for key in sorted(DECK_IDS & kernel.keys() & xmage.keys()):
        left, right = kernel[key], xmage[key]
        cards = left.keys() | right.keys()
        outside = sorted(cards - pool)
        differences = {
            name: {"kernel": left[name], "xmage": right[name]}
            for name in sorted(cards) if left[name] != right[name]
        }
        if not differences and not outside:
            matched += 1
        decks[key] = {
            "kernel_total": left.total(), "xmage_total": right.total(),
            "differences": differences, "outside_kernel_pool": outside,
        }
    return {
        "format": FORMAT, "matched": matched, "decks": decks,
        "missing_kernel": sorted(DECK_IDS - kernel.keys()),
        "missing_xmage": sorted(DECK_IDS - xmage.keys()),
        "unexpected_kernel": sorted(kernel.keys() - DECK_IDS),
        "unexpected_xmage": sorted(xmage.keys() - DECK_IDS),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path, help="XMage catalog.json")
    parser.add_argument("--decks", type=Path, default=POOL / "decks", help="Kernel Standard .dck directory")
    args = parser.parse_args(argv)
    try:
        report = compare_catalog(args.decks, args.catalog.read_bytes())
    except (OSError, ValueError) as exc:
        print(exc, file=sys.stderr)
        return 2
    print(json.dumps(report, sort_keys=True, indent=2))
    if report["unexpected_kernel"] or report["unexpected_xmage"]:
        return 1
    return 0 if report["matched"] == len(DECK_IDS) else 1


if __name__ == "__main__":
    raise SystemExit(main())
