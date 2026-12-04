#!/usr/bin/env python3
"""Build-time script to fetch Scryfall card image URLs for the 8 Pauper decks and their tokens.

Reads ../../data/pauper_pool_v1.json and ../../data/cards_v1.json, queries Scryfall's
POST /cards/collection endpoint (max 75 identifiers/request, >= 100 ms between requests),
and writes ../cards.json keyed by exact kernel/pool English card names.

Usage (from repo root or site/):
    python site/scripts/fetch_cards.py
"""

from __future__ import annotations

import json
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

SCRYFALL_COLLECTION_URL = "https://api.scryfall.com/cards/collection"
USER_AGENT = "mtg-kernel-site-build/1.0"
BATCH_SIZE = 75
DELAY_SECONDS = 0.12

TARGET_DECK_IDS = {
    "Wildfire",
    "Rally",
    "Affinity",
    "Elves",
    "Spy",
    "Burn",
    "CawGates",
    "Faeries",
}

# Exact kernel/pool card names whose Scryfall exact name differs (diacritics).
CARD_NAME_ALIASES: dict[str, dict[str, str]] = {
    "Lorien Revealed": {"name": "Lórien Revealed"},
    "Troll of Khazad-dum": {"name": "Troll of Khazad-dûm"},
}

# Known Pauper token names mapped to official Scryfall token identifiers (name + token set).
TOKEN_IDENTIFIERS: dict[str, dict[str, str]] = {
    "Blood Token": {"name": "Blood", "set": "tvow"},
    "Human Soldier Token": {"name": "Human Soldier", "set": "tltr"},
    "Samurai Token": {"name": "Samurai", "set": "tneo"},
    "Bird Illusion Token": {"name": "Bird Illusion", "set": "tgrn"},
    "Food Token": {"name": "Food", "set": "tltr"},
    "Map Token": {"name": "Map", "set": "tlci"},
    "Sacred Cat Embalmed Token": {"name": "Sacred Cat", "set": "takh"},
    "Treasure Token": {"name": "Treasure", "set": "tsnc"},
    "Eldrazi Spawn Token": {"name": "Eldrazi Spawn", "set": "tmh3"},
    "Hero Token": {"name": "Hero", "set": "tfin"},
    "Wizard Token": {"name": "Wizard", "set": "tfin"},
    "Clue Token": {"name": "Clue", "set": "tmkm"},
    "Skeleton Token": {"name": "Skeleton", "set": "tclb"},
    "Squirrel Token": {"name": "Squirrel", "set": "tmh2"},
}


def post_collection(identifiers: list[dict[str, str]]) -> dict:
    payload = json.dumps({"identifiers": identifiers}).encode("utf-8")
    req = urllib.request.Request(
        SCRYFALL_COLLECTION_URL,
        data=payload,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json",
            "User-Agent": USER_AGENT,
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"Scryfall HTTP {exc.code}: {body}") from exc


def extract_image_uris(card_obj: dict, face_index: int = 0) -> dict[str, str] | None:
    uris = card_obj.get("image_uris")
    if uris and "normal" in uris:
        return {
            "small": uris.get("small", uris["normal"]),
            "normal": uris["normal"],
        }
    faces = card_obj.get("card_faces") or []
    if len(faces) > face_index:
        f_uris = faces[face_index].get("image_uris")
        if f_uris and "normal" in f_uris:
            return {
                "small": f_uris.get("small", f_uris["normal"]),
                "normal": f_uris["normal"],
            }
    return None


def main() -> int:
    site_dir = Path(__file__).resolve().parent.parent
    repo_root = site_dir.parent
    pool_path = repo_root / "data" / "pauper_pool_v1.json"
    cards_v1_path = repo_root / "data" / "cards_v1.json"
    out_path = site_dir / "cards.json"

    with pool_path.open(encoding="utf-8") as f:
        pool = json.load(f)

    deck_card_names: set[str] = set()
    for deck in pool["decks"]:
        if deck["id"] in TARGET_DECK_IDS:
            for entry in deck["mainboard"]["cards"] + deck["sideboard"]["cards"]:
                deck_card_names.add(entry["name"])

    token_names: set[str] = set(TOKEN_IDENTIFIERS.keys())
    if cards_v1_path.exists():
        with cards_v1_path.open(encoding="utf-8") as f:
            cards_v1 = json.load(f).get("cards", [])
        for entry in cards_v1:
            name = entry.get("name", "")
            if entry.get("is_token") or name.endswith(" Token"):
                token_names.add(name)

    # Build ordered lookup requests: (exact_output_key, scryfall_identifier, extra_back_face_key)
    lookup_items: list[tuple[str, dict[str, str]]] = []
    for name in sorted(deck_card_names):
        ident = CARD_NAME_ALIASES.get(name, {"name": name})
        lookup_items.append((name, ident))

    for tname in sorted(token_names):
        ident = TOKEN_IDENTIFIERS.get(tname)
        if ident:
            lookup_items.append((tname, ident))

    # Map lowercase scryfall lookup name (+ optional set) back to exact output keys.
    result_cards: dict[str, dict[str, str]] = {}
    unresolved: list[str] = []

    for start in range(0, len(lookup_items), BATCH_SIZE):
        if start > 0:
            time.sleep(DELAY_SECONDS)
        batch = lookup_items[start : start + BATCH_SIZE]
        identifiers = [ident for _, ident in batch]
        print(
            f"Querying Scryfall /cards/collection batch {start // BATCH_SIZE + 1} "
            f"({len(identifiers)} identifiers)..."
        )
        resp = post_collection(identifiers)
        returned = resp.get("data", [])
        not_found = resp.get("not_found", [])

        # Index returned cards by (lowercase name, set) and lowercase name / front face name
        by_name_set: dict[tuple[str, str], dict] = {}
        by_name: dict[str, dict] = {}
        for card in returned:
            cname = card.get("name", "").lower()
            cset = card.get("set", "").lower()
            by_name_set[(cname, cset)] = card
            by_name.setdefault(cname, card)
            if " // " in cname:
                front = cname.split(" // ", 1)[0].strip()
                by_name.setdefault(front, card)

        for exact_key, ident in batch:
            qname = ident["name"].lower()
            qset = ident.get("set", "").lower()
            card = by_name_set.get((qname, qset)) if qset else by_name.get(qname)
            if not card:
                card = by_name.get(qname)
            if not card and " // " in qname:
                card = by_name.get(qname.split(" // ", 1)[0].strip())
            if not card:
                unresolved.append(exact_key)
                continue

            uris = extract_image_uris(card, face_index=0)
            if not uris:
                unresolved.append(exact_key)
                continue
            result_cards[exact_key] = uris

            # Also expose transformed/back face for double-faced cards like The Modern Age // Vector Glider
            faces = card.get("card_faces") or []
            if len(faces) >= 2 and faces[1].get("image_uris"):
                back_name = faces[1].get("name")
                back_uris = extract_image_uris(card, face_index=1)
                if back_name and back_uris:
                    result_cards[back_name] = back_uris

        if not_found:
            print("  Scryfall not_found entries:", not_found)

    # Also store bare token names (e.g. "Blood", "Food", "Map") pointing to same URLs
    # in case a trace omits the " Token" suffix.
    for tname in sorted(token_names):
        if tname in result_cards and tname.endswith(" Token"):
            short_name = tname[: -len(" Token")]
            if short_name not in result_cards:
                result_cards[short_name] = result_cards[tname]

    output = {
        "schema": "mtgk-cards-images/1",
        "credit": "Card images: Scryfall",
        "cards": dict(sorted(result_cards.items())),
    }
    out_path.write_text(json.dumps(output, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    size_kb = out_path.stat().st_size / 1024
    print(f"Wrote {len(result_cards)} card image mappings to {out_path} ({size_kb:.1f} KB)")
    if unresolved:
        print(f"Unresolved ({len(unresolved)}): {unresolved}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
