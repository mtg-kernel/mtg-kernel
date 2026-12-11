"""Offline import, exact name census and Scryfall hydration for Commander precons.

See data/formats_v1/commander/README.md for replay commands and scope.
"""

import argparse
from collections import Counter
from datetime import date
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "data/formats_v1/commander"
CATALOGS = ("data/cards_v1.json", "data/standard/magezero_v1/cards_v1.json",
            "data/eternal_v1/cards_v1.json")
POPULAR = "data/popular_202612_v1"
ZONES = ("commanders", "main")


def iso_date(value):
    if date.fromisoformat(value).isoformat() != value:
        raise ValueError("expected YYYY-MM-DD")
    return value


def quantities(rows):
    counts = Counter()
    for row in rows:
        name, count = row["name"], row["count"]
        if not isinstance(name, str) or not name.strip() or name != name.strip():
            raise ValueError(f"bad card name {name!r}")
        if type(count) is not int or count < 1:
            raise ValueError(f"bad quantity for {name!r}")
        counts[name] += count
    return counts


def deck_counts(deck):
    if set(deck) != set(ZONES) or not deck["commanders"]:
        raise ValueError("expected commanders and main only, with a commander")
    counts = quantities(deck["commanders"]) + quantities(deck["main"])
    if sum(counts.values()) != 100:
        raise ValueError("expected 100 cards including commanders")
    return counts


def normalize(data):
    """MTGJSON Deck. Do not infer commanders from display cards or board order."""
    if data["type"] != "Commander Deck":
        raise ValueError("expected a Commander Deck")
    deck = {}
    for zone, key in zip(ZONES, ("commander", "mainBoard")):
        rows = data[key]
        if any(row.get("side", "a") != "a" or "token" in row.get("layout", "")
               for row in rows):
            raise ValueError(f"unexpected back face or token in {key}")
        deck[zone] = [{"name": name, "count": count}
                      for name, count in sorted(quantities(rows).items())]
    deck_counts(deck)
    return deck


def encode_deck(deck):
    # One row per line keeps the quantity and name together in diffs.
    zones = []
    for zone in ZONES:
        rows = ",\n    ".join(json.dumps(row, ensure_ascii=False) for row in deck[zone])
        zones.append(f'  "{zone}": [\n    {rows}\n  ]')
    return ("{\n" + ",\n".join(zones) + "\n}\n").encode()


def import_decks(paths, out):
    sources = {}
    normalized = {}
    decks = out / "decks"
    for path in sorted(paths):
        raw = path.read_bytes()
        obj = json.loads(raw)
        data = obj["data"]
        if (not re.fullmatch(r"[A-Za-z0-9_]+\.json", path.name)
                or not path.stem.endswith("_" + data["code"]) or path.name in sources):
            raise ValueError(f"invalid or repeated MTGJSON filename {path.name}")
        result = encode_deck(normalize(data))
        sources[path.name] = {
            "product": data["name"],
            "released": iso_date(data["releaseDate"]),
            "reference": data["source"],
            "url": "https://mtgjson.com/api/v5/decks/" + path.name,
            "snapshot": iso_date(obj["meta"]["date"]),
            "version": obj["meta"]["version"],
            "source_sha256": sha256(raw).hexdigest(),
            "deck_sha256": sha256(result).hexdigest(),
        }
        normalized[path.name] = result
    if not sources or {p.name for p in decks.glob("*.json")} - sources.keys():
        raise ValueError("empty input or unrelated decks in destination")
    decks.mkdir(parents=True, exist_ok=True)
    for name, result in normalized.items():
        (decks / name).write_bytes(result)
    (out / "sources.json").write_bytes((json.dumps(sources, indent=2) + "\n").encode())


def load_decks(root):
    sources = json.loads((root / "sources.json").read_bytes())
    files = {p.name: p for p in (root / "decks").glob("*.json")}
    if not sources or files.keys() != sources.keys():
        raise ValueError("deck files differ from source manifest")
    decks = {}
    for name, source in sources.items():
        raw = files[name].read_bytes()
        if sha256(raw).hexdigest() != source["deck_sha256"]:
            raise ValueError(f"deck hash mismatch for {name}")
        deck = json.loads(raw)
        deck_counts(deck)
        decks[files[name].stem] = deck
    return decks


def playable_names(registry):
    if registry["version"] != 2:
        raise ValueError("expected a v2 catalog")
    # Empty deck coverage identifies prepare-only spells in these registries.
    return {c["name"] for c in registry["cards"] if c["engine_capability"] == "full"
            and not c.get("is_token") and c.get("decks")}


def git_json(rev, path):
    return json.loads(subprocess.check_output(
        ["git", "cat-file", "blob", f"{rev}:{path}"], cwd=ROOT))


def catalog(rev, *, additions=False):
    paths = CATALOGS
    if additions:
        index = git_json(rev, POPULAR + "/index.json")
        if index["version"] != 1:
            raise ValueError("expected a v1 popular index")
        paths = [f"{POPULAR}/{file}" for file in index["files"]]
    return set().union(*(playable_names(git_json(rev, path)) for path in paths))


def coverage(decks, names):
    missing = Counter()
    totals = Counter()
    rows = {}
    for key, deck in decks.items():
        counts = deck_counts(deck)
        totals.update(counts)
        absent = counts.keys() - names
        missing.update(absent)
        rows[key] = {
            "commanders_missing": sorted(quantities(deck["commanders"]).keys() - names),
            "distinct": len(counts),
            "matched": len(counts) - len(absent),
            "copies_matched": sum(n for card, n in counts.items() if card in names),
            "missing": sorted(absent),
        }
    return {
        "catalog_names": len(names),
        "distinct": len(totals),
        "matched": len(totals.keys() & names),
        "copies": sum(totals.values()),
        "copies_matched": sum(row["copies_matched"] for row in rows.values()),
        "complete_by_name": sum(not row["missing"] for row in rows.values()),
        "decks": rows,
        "missing_by_deck_frequency": [
            {"name": name, "decks": missing[name], "copies": totals[name]}
            for name in sorted(missing, key=lambda n: (-missing[n], -totals[n], n))
        ],
    }


def hydrate(decks, cards, as_of):
    """Select whole English card objects without joining unrelated faces or printings."""
    wanted = set().union(*(deck_counts(deck) for deck in decks.values()))
    facts = {}
    for card in cards:
        if card.get("lang") != "en" or "token" in card["layout"]:
            continue
        keys = {card["name"]}
        faces = card.get("card_faces", [])
        if (card["layout"] in {"transform", "modal_dfc", "reversible_card"}
                and len(faces) == 2 and card["name"] == " // ".join(f["name"] for f in faces)):
            keys.add(faces[0]["name"])
        for key in keys & wanted:
            if not card.get("oracle_id") or key in facts:
                raise ValueError(f"missing or ambiguous Oracle identity for {key}")
            facts[key] = card
    if missing := wanted - facts.keys():
        raise ValueError(f"missing exact English cards: {sorted(missing)}")
    return {"as_of": iso_date(as_of), "cards": facts}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    ingest = commands.add_parser("import")
    ingest.add_argument("paths", nargs="+", type=Path)
    ingest.add_argument("--out", type=Path, required=True)
    report = commands.add_parser("coverage")
    report.add_argument("--base", default="HEAD")
    report.add_argument("--additions")
    facts = commands.add_parser("hydrate")
    facts.add_argument("--cards", type=Path, required=True, help="local Scryfall JSON array")
    facts.add_argument("--as-of", type=iso_date, required=True)
    facts.add_argument("--out", type=Path, required=True)
    for command in (report, facts):
        command.add_argument("--fixtures", type=Path, default=FIXTURES)
    args = parser.parse_args()
    if args.command == "import":
        import_decks(args.paths, args.out)
        return
    decks = load_decks(args.fixtures)
    if args.command == "hydrate":
        raw = args.cards.read_bytes()
        result = hydrate(decks, json.loads(raw), args.as_of)
        result["source_sha256"] = sha256(raw).hexdigest()
        args.out.write_bytes((json.dumps(result, sort_keys=True, indent=2) + "\n").encode())
        return
    base = catalog(args.base)
    result = {"base": args.base, "baseline": coverage(decks, base)}
    if args.additions:
        extra = catalog(args.additions, additions=True)
        result.update(additions=args.additions, new_names=len(extra - base),
                      projected=coverage(decks, base | extra))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
