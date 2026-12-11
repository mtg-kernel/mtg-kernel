"""Offline Commander registration under CR 903.3-5 and 702.124 (2026-11-06).

Run commander_registration.py --deck DECK.json --facts FACTS.json or call
validate_deck(deck, facts). The only deck keys are commanders and main, each a
list of {"name": str, "count": int}. No sideboard, companion or house rules.

Use --export or export_registration(deck, facts) for commander-registration/v1.
Each row retains the deck name and the whole English printed_name. Commander
slots follow deck order, starting at zero, with individual WUBRG identities.
deck_sha256 and facts_sha256 cover the complete respective input objects,
including the snapshot date and unused facts. Hash the UTF-8 bytes of Python's
json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
allow_nan=False) with no trailing newline. Keys sort by Unicode code point.
Numbers use Python's JSON spelling, so 3.0 remains 3.0. A successful export
has the schema key. Consumers must independently pin and authenticate the
export. Input digests alone cannot authenticate the roster.

Supply {"as_of": "YYYY-MM-DD", "cards": {deck_name: Scryfall_card, ...}}.
Use the exact English card name or the first face's name. Keep name, oracle_id
(the same UUID for interchangeable names), layout, type_line, color_identity,
legalities.commander and the complete English oracle_text and mana_cost (even
when empty). For two faces retain both card_faces with name, type_line, costs
and text, including colors on each side of a double-faced card. Preserve
color_indicator, power, toughness and produced_mana
where present. Typed lands need produced_mana. Meld parts need id and all_parts.

The snapshot supplies authoritative whole-card identities, including defining
abilities, and the ban list as of its date. Only referenced cards are checked.
Use a snapshot dated 2026-11-06 or later. Earlier rules are not modeled.
This does not establish catalog coverage, gameplay support or bracket suitability.
"""

from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import dataclass
from datetime import date
from hashlib import sha256
import json
from pathlib import Path
import re
from uuid import UUID


RULES_EFFECTIVE = "2026-11-06"
COLORS = "WUBRG"
LAND_TYPES = dict(zip(("Plains", "Island", "Swamp", "Mountain", "Forest"), COLORS))
SINGLE = {"normal", "leveler", "class", "saga", "mutate", "prototype", "case", "meld"}
DFC = {"transform", "modal_dfc", "battle"}
DOUBLE = DFC | {"split", "flip", "adventure", "omen"}
PARTNERS = {"Character select", "Father & son", "Friends forever", "Survivors"}
CARD_TYPES = {"Artifact", "Battle", "Creature", "Enchantment", "Instant", "Kindred",
              "Land", "Planeswalker", "Sorcery", "Tribal"}


def _string(obj: dict, key: str, *, empty: bool = False) -> str:
    value = obj.get(key)
    if not isinstance(value, str) or (not empty and (not value or value != value.strip())):
        raise ValueError(f"missing or invalid {key}")
    return value


def _colors(value: object, key: str, allowed: str = COLORS) -> set[str]:
    if (not isinstance(value, list)
            or any(not isinstance(c, str) or len(c) != 1 or c not in allowed for c in value)
            or len(set(value)) != len(value)):
        raise ValueError(f"missing or invalid {key}")
    return set(value)


def _faces(card: dict) -> list[dict]:
    layout = _string(card, "layout")
    name, types = _string(card, "name"), _string(card, "type_line")
    if layout in DOUBLE:
        faces = card.get("card_faces")
        if (not isinstance(faces, list) or len(faces) != 2
                or not all(isinstance(f, dict) for f in faces)
                or name != " // ".join(_string(f, "name") for f in faces)
                or types != " // ".join(_string(f, "type_line") for f in faces)):
            raise ValueError("missing or inconsistent card_faces")
        return faces
    if layout not in SINGLE or "card_faces" in card or "//" in name or "//" in types:
        raise ValueError(f"unsupported or inconsistent layout {layout}")
    if layout == "meld":
        parts = card.get("all_parts")
        if not isinstance(parts, list) or not any(
            isinstance(p, dict) and p.get("component") == "meld_part"
            and p.get("id") == _string(card, "id") and p.get("name") == name for p in parts
        ):
            raise ValueError("unproven meld part")
    return [card]


def _rules(face: dict) -> str:
    # Reminder text supplies neither color identity nor deck-building permissions.
    text = _string(face, "oracle_text", empty=True)
    while "(" in text or ")" in text:
        stripped = re.sub(r"\([^()]*\)", "", text)
        if stripped == text:
            raise ValueError("unbalanced reminder text")
        text = stripped
    return text


def _types(face: dict) -> tuple[set[str], set[str]]:
    line, _, subtypes = face["type_line"].replace("\u2014", "-").partition(" - ")
    types = set(line.split())
    if not types & CARD_TYPES or types - CARD_TYPES - {"Basic", "Legendary", "Snow", "World"}:
        raise ValueError("unsupported or invalid type_line")
    return types, set(subtypes.split())


def _copy_limit(name: str, rules: set[str], types: set[str]) -> int:
    limits = {"any number of": 100, "up to seven": 7, "up to nine": 9}
    clauses = {line for line in rules if line.startswith("A deck can have")}
    if clauses:
        for phrase, limit in limits.items():
            if clauses == {f"A deck can have {phrase} cards named {name}."}:
                return limit
        raise ValueError("unsupported copy limit or mismatched card name")
    return 100 if {"Basic", "Land"} <= types else 1


@dataclass
class _Card:
    name: str
    oracle_id: UUID
    identity: set[str]
    land_colors: set[str]
    limit: int
    types: set[str]
    subtypes: set[str]
    rules: set[str]
    has_pt: bool


def _read_card(key: str, card: object) -> _Card:
    if not isinstance(card, dict):
        raise ValueError("missing card facts")
    if card.get("lang", "en") != "en":
        raise ValueError("expected English card facts")
    legality = card.get("legalities")
    if not isinstance(legality, dict) or legality.get("commander") != "legal":
        raise ValueError("banned, not legal or missing legalities.commander")
    oracle_id = UUID(_string(card, "oracle_id"))
    faces = _faces(card)
    front = faces[0]
    if key not in (card["name"], front["name"]):
        raise ValueError("card name does not match index key")
    identity = _colors(card.get("color_identity"), "color_identity")
    land_colors = set()
    for face in faces:
        types, subtypes = _types(face)
        if "Land" in types:
            land_colors.update(LAND_TYPES[t] for t in subtypes & LAND_TYPES.keys())
        cost = _string(face, "mana_cost", empty=True)
        if not re.fullmatch(r"(?:\{[^{}]+\})*", cost):
            raise ValueError("invalid mana_cost")
        # Check both faces, including hybrid and Phyrexian mana. Never infer
        # identity from produced_mana on an untyped land such as Command Tower.
        evidence = set()
        for symbol in re.findall(r"\{([^{}]+)\}", cost + _rules(face)):
            evidence.update(set(symbol.split("/")).intersection(COLORS))
        for field in ("colors", "color_indicator", "color_identity"):
            if field in face or (field == "colors" and card["layout"] in DFC):
                evidence.update(_colors(face.get(field), field))
        if not evidence <= identity:
            raise ValueError("color_identity omits colors from a face")
    if land_colors:
        produced = _colors(card.get("produced_mana"), "produced_mana", COLORS + "C")
        if not land_colors <= produced:
            raise ValueError("produced_mana omits a basic land type")
        land_colors.update(produced - {"C"})

    types, subtypes = _types(front)
    rules = {line.strip() for line in _rules(front).splitlines()}
    limit = _copy_limit(front["name"], rules, types)
    has_pt = all(isinstance(front.get(k), str) and re.fullmatch(r"-?\d+|\*|\d+\+\*", front[k])
                 for k in ("power", "toughness"))
    return _Card(front["name"], oracle_id, identity, land_colors, limit, types, subtypes, rules, has_pt)


def _solo(card: _Card) -> bool:
    if f"{card.name} can be your commander." in card.rules:
        return True
    if "Legendary" not in card.types or "Background" in card.subtypes:
        return False
    if "Creature" in card.types or ("Artifact" in card.types and "Vehicle" in card.subtypes):
        return True
    if "Artifact" in card.types and "Spacecraft" in card.subtypes:
        return card.has_pt
    # This characteristic-defining ability applies outside the battlefield.
    return card.name == "Grist, the Hunger Tide" and (
        "As long as Grist isn't on the battlefield, it's a 1/1 Insect creature in addition to its other types."
        in card.rules
    )


def _partners(card: _Card) -> set[str]:
    groups = set()
    for line in card.rules:
        if line == "Partner":
            groups.add(line)
        match = re.fullmatch(r"Partner *\u2014 *(.*)", line)
        if match and match[1] in PARTNERS:
            groups.add(match[1])
    return groups


def _pair(a: _Card, b: _Card, *, oathbreaker: bool = False) -> bool:
    if "Legendary" not in a.types or "Legendary" not in b.types or a.oracle_id == b.oracle_id:
        return False
    # The Background receives its permission from the other commander.
    # Oathbreaker has already checked both designated planeswalkers.
    if not oathbreaker:
        for leader, background in ((a, b), (b, a)):
            if (_solo(leader) and "Choose a Background" in leader.rules
                    and "Enchantment" in background.types and "Background" in background.subtypes):
                return True
        if not (_solo(a) and _solo(b)):
            return False
    if _partners(a) & _partners(b):
        return True
    if f"Partner with {b.name}" in a.rules and f"Partner with {a.name}" in b.rules:
        return True
    for first, second in ((a, b), (b, a)):
        if ({"Doctor's companion", "Doctor\u2019s companion"} & first.rules
                and "Creature" in first.types & second.types
                and second.subtypes == {"Time", "Lord", "Doctor"}):
            return True
    return False


def _validate(deck: dict, facts: dict) -> tuple[dict, dict[str, _Card]]:
    if not isinstance(facts, dict) or not isinstance(facts.get("cards"), dict):
        raise ValueError("expected a dated cards index")
    as_of = _string(facts, "as_of")
    if date.fromisoformat(as_of).isoformat() != as_of:
        raise ValueError("expected as_of in YYYY-MM-DD format")
    if as_of < RULES_EFFECTIVE:
        raise ValueError(f"card facts predate the supported rules effective {RULES_EFFECTIVE}")
    if (not isinstance(deck, dict) or set(deck) != {"commanders", "main"}
            or not all(isinstance(rows, list) for rows in deck.values())
            or len(deck["commanders"]) not in (1, 2)):
        raise ValueError("expected one or two commanders and main only")

    commanders = []
    resolved = {}
    cards = {}
    names = {}
    copies = Counter()
    for zone in ("commanders", "main"):
        for row in deck[zone]:
            if not isinstance(row, dict) or set(row) != {"name", "count"}:
                raise ValueError(f"expected name and count in {zone}")
            name, count = _string(row, "name"), row["count"]
            if type(count) is not int or count < 1 or (zone == "commanders" and count != 1):
                raise ValueError(f"{name}: invalid count in {zone}")
            try:
                card = _read_card(name, facts["cards"].get(name))
            except ValueError as error:
                raise ValueError(f"{name}: {error}") from error
            resolved[name] = card
            if cards.setdefault(card.oracle_id, card) != card:
                raise ValueError(f"{name}: conflicting facts for one oracle_id")
            if names.setdefault(card.name, card.oracle_id) != card.oracle_id:
                raise ValueError(f"{name}: conflicting oracle_id for one English name")
            copies[card.oracle_id] += count
            if copies[card.oracle_id] > card.limit:
                raise ValueError(f"{name}: exceeds copy limit {card.limit}")
            if zone == "commanders":
                if any("Rulebreaker" in line or "choose a color before the game" in line
                       for line in card.rules):
                    raise ValueError(f"{name}: unsupported commander deck rule or color choice")
                commanders.append(card)
    total = sum(copies.values())
    if total != 100:
        raise ValueError(f"expected 100 cards including commanders, got {total}")
    if len(commanders) == 1 and not _solo(commanders[0]):
        raise ValueError(f"{commanders[0].name}: unproven commander eligibility")
    if len(commanders) == 2 and not _pair(*commanders):
        raise ValueError("invalid or unsupported commander pair")
    identity = set().union(*(card.identity for card in commanders))
    for card in cards.values():
        if not card.land_colors <= identity:
            raise ValueError(f"{card.name}: basic land type produces off-color mana")
        if not card.identity <= identity:
            raise ValueError(f"{card.name}: outside commander color identity")
    summary = {"legal": True, "as_of": as_of, "total_cards": total,
               "color_identity": [c for c in COLORS if c in identity]}
    return summary, resolved


def validate_deck(deck: dict, facts: dict) -> dict:
    """Return a registration summary. Raise ValueError for invalid or unproven input."""
    summary, _ = _validate(deck, facts)
    return summary


def _digest(value: dict) -> str:
    # json.dumps silently converts non-string keys and tuples for Python callers.
    def check_types(item: object) -> None:
        if isinstance(item, dict):
            for key, child in item.items():
                if not isinstance(key, str):
                    raise ValueError("expected JSON string key")
                check_types(child)
        elif isinstance(item, list):
            for child in item:
                check_types(child)
        elif item is not None and not isinstance(item, (str, int, float, bool)):
            raise ValueError("expected JSON value")

    check_types(value)
    data = json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    return sha256(data.encode("utf-8")).hexdigest()


def export_registration(deck: dict, facts: dict) -> dict:
    """Export a validated roster for a consumer that independently pins the result."""
    summary, resolved = _validate(deck, facts)

    def entry(name: str) -> dict:
        return {"name": name, "printed_name": facts["cards"][name]["name"],
                "oracle_id": str(resolved[name].oracle_id)}

    commanders = []
    for slot, row in enumerate(deck["commanders"]):
        name = row["name"]
        identity = resolved[name].identity
        commanders.append({"slot": slot, **entry(name),
                           "color_identity": [c for c in COLORS if c in identity]})
    return {
        "schema": "commander-registration/v1",
        "rules_effective": RULES_EFFECTIVE,
        "as_of": summary["as_of"],
        "deck_sha256": _digest(deck),
        "facts_sha256": _digest(facts),
        "commanders": commanders,
        "main": [{**entry(row["name"]), "count": row["count"]} for row in deck["main"]],
    }


def _unique(pairs: list) -> dict:
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--deck", type=Path, required=True)
    parser.add_argument("--facts", type=Path, required=True)
    parser.add_argument("--export", action="store_true", help="emit the versioned registration record")
    args = parser.parse_args(argv)
    try:
        deck, facts = (json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique)
                       for path in (args.deck, args.facts))
        result = export_registration(deck, facts) if args.export else validate_deck(deck, facts)
    except (OSError, ValueError) as error:
        print(json.dumps({"legal": False, "error": str(error)}))
        return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
