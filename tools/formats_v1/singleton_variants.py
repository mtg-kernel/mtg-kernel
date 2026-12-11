"""Offline registration and proposed starting zones for singleton variants.

Call validate_deck(deck, facts, format_id) or run with --format, --deck and
--facts. Use commander_registration's English card records and name/count
rows. Supply commanders and main, plus signature_spells for Oathbreaker
(one per planeswalker in the same order). Only Duel Commander and Brawl
support the optional companion list here, bounded to one Jegantha with
normal-layout starting cards. Other outside zones, sideboards, swaps,
pregame color choices and unhandled pair rules are outside this check.

Example facts shape (the two cards maps have different keys):
{"as_of":"2026-12-10", "cards":{"<deck name>": <Oracle record>},
 "eligibility":{"format":"duel_commander", "as_of":"2026-12-10",
                "cards":{"<oracle_id>":{"name":"<full English name>", "status":"legal"}}}}

The eligibility snapshot is an independent, trusted input for the chosen
product's card pool, versions and bans. It must include each referenced UUID.
Only Duel also accepts banned_as_commander, banned_in_deck or banned_as_companion
where applicable. Pauper Commander requires a rarities list on each eligibility
row, e.g. ["paper:common", "mtgo:uncommon"], from qualifying releases only.
Its legal status attests general eligibility including a traditional paper
printing. Oathbreaker eligibility includes Vintage legality. Standard Brawl
includes Arena-specific exceptions. Never substitute Standard, Competitive
Brawl, multiplayer Commander or another organizer's data. Neither stock
legalities nor one printing's rarity can prove these facts.

Rules reviewed 2026-12-10. Supply facts dated 2026-11-06 or later,
except for retired MTGO Commander 1v1 (historical input only). This tool
does not supply the snapshots or certify card coverage, game or model support.

* CR 903.3-5, 903.11-12, 702.139, effective 2026-11-06
  https://media.wizards.com/2026/downloads/MagicCompRules%2020261106.pdf
* Arena 1v1 only. Standard Brawl uses 60, regular Brawl uses 100.
  https://magic.wizards.com/en/news/mtg-arena/mtg-arena-state-game-jumpstart-historic-horizons-2021-07-29
  https://magic.wizards.com/en/formats/brawl
  https://magic.wizards.com/en/news/mtg-arena/announcements-june-23-2025
  https://magic.wizards.com/en/banned-restricted-list
  https://magic.wizards.com/en/news/announcements/april-13-2020-banned-and-restricted-announcement
  https://magic.wizards.com/en/news/feature/march-of-the-machine-release-notes
* Duel Commander Committee rules 206, 301-305, 401-407 and 2026-11-30 list
  https://www.duelcommander.org/rules/duelcommander_comprehensiverules/
  https://www.duelcommander.org/banlist/
* MTGO removed this queue on 2023-07-12. Wizards describes deck construction.
  The historical life and damage values come from Ari Lax, 2017-05-29.
  https://www.mtgo.com/news/mtgo-blog-7112023
  https://magic.wizards.com/en/formats/commander-1v1
  https://articles.starcitygames.com/articles/exploring-1v1-commander/
* Pauper Commander uses the current summary for vehicles and spacecraft.
  https://pdhhomebase.com/rules/
  https://pdhhomebase.com/updating-pdhs-framework/
  https://pdhhomebase.com/rule-break-month-5/
  https://pdhhomebase.com/wp-content/uploads/2024/10/pdh-comprehensive-rules-v5.3.2.txt
* Oathbreaker rules 906.3-13, including signature spells and outside cards
  https://oathbreakermtg.org/rules/
  https://oathbreakermtg.org/faq/
  https://oathbreakermtg.org/banned-list/
"""

from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import dataclass
from datetime import date
import json
from pathlib import Path
import re
from uuid import UUID

if __package__:
    from . import commander_registration as cr
else:
    import commander_registration as cr


@dataclass(frozen=True)
class Profile:
    size: int
    starting_life: int
    commander_damage: int | None  # combat damage from one commander
    free_mulligan: bool
    multiplayer: bool = False


PROFILES = {
    "standard_brawl": Profile(60, 25, None, True),
    "brawl": Profile(100, 25, None, True),
    "duel_commander": Profile(100, 20, None, False),
    "mtgo_commander_1v1": Profile(100, 30, 21, False),
    "pauper_commander": Profile(100, 30, 16, True, multiplayer=True),
    "oathbreaker": Profile(60, 20, None, True, multiplayer=True),
}
BRAWL = {"standard_brawl", "brawl"}
DUEL = "duel_commander"
MTGO = "mtgo_commander_1v1"
PDH = "pauper_commander"
OATH = "oathbreaker"


def _snapshot(facts: dict, fmt: str) -> dict:
    if not isinstance(facts, dict) or not isinstance(facts.get("cards"), dict):
        raise ValueError("expected dated card facts")
    stamp = cr._string(facts, "as_of")
    if date.fromisoformat(stamp).isoformat() != stamp:
        raise ValueError("expected YYYY-MM-DD")
    if fmt == MTGO and not "2017-05-10" <= stamp < "2023-07-12":
        raise ValueError("MTGO Commander 1v1 requires a historical snapshot before retirement")
    if fmt != MTGO and stamp < cr.RULES_EFFECTIVE:
        raise ValueError(f"card facts predate the supported rules effective {cr.RULES_EFFECTIVE}")
    snapshot = facts.get("eligibility")
    if (not isinstance(snapshot, dict) or snapshot.get("format") != fmt
            or snapshot.get("as_of") != stamp or not isinstance(snapshot.get("cards"), dict)):
        raise ValueError("expected matching format and date in eligibility snapshot")
    return snapshot["cards"]


def _eligible(raw: dict, index: dict, fmt: str, zone: str) -> None:
    if not isinstance(raw, dict):
        raise ValueError("missing card facts")
    oracle_id = cr._string(raw, "oracle_id")
    if str(UUID(oracle_id)) != oracle_id:
        raise ValueError("expected canonical oracle_id")
    record = index.get(oracle_id)
    if not isinstance(record, dict) or record.get("name") != cr._string(raw, "name"):
        raise ValueError("missing or mismatched eligibility identity")
    status = cr._string(record, "status")
    restrictions = {"banned_as_commander": "commanders", "banned_in_deck": "main",
                    "banned_as_companion": "companion"}
    if status != "legal" and not (fmt == DUEL and status in restrictions
                                  and zone != restrictions[status]):
        raise ValueError(f"{status} or unproven eligibility in {zone}")
    if fmt == PDH:
        required = "uncommon" if zone == "commanders" else "common"
        rarities = record.get("rarities")
        valid = {f"{source}:{rank}" for source in ("paper", "mtgo")
                 for rank in ("uncommon", "common")}
        if (not isinstance(rarities, list) or not all(isinstance(r, str) and r in valid for r in rarities)
                or not {f"paper:{required}", f"mtgo:{required}"}.intersection(rarities)):
            raise ValueError(f"missing qualifying {required} printing")


def _leaders(fmt: str, leaders: list[cr._Card], spells: list[cr._Card]) -> None:
    for card in leaders:
        if any("Rulebreaker" in line or "choose a color before the game" in line
               for line in card.rules):
            raise ValueError("unsupported pregame commander rule")
    if fmt == OATH:
        for walker, spell in zip(leaders, spells, strict=True):
            if "Planeswalker" not in walker.types:
                raise ValueError("expected a front-face planeswalker")
            if not spell.types & {"Instant", "Sorcery"} or not spell.identity <= walker.identity:
                raise ValueError("expected an instant or sorcery within its Oathbreaker's identity")
    if len(leaders) == 2:
        if not cr._pair(*leaders, oathbreaker=fmt == OATH):
            raise ValueError("unsupported commander pair")
        return
    card = leaders[0]
    if fmt == OATH:
        return
    if fmt == PDH:
        vessel = "Artifact" in card.types and card.subtypes & {"Vehicle", "Spacecraft"}
        if card.has_pt and "Land" not in card.types and ("Creature" in card.types or vessel):
            return
    elif fmt == MTGO:
        # Before legendary vehicles and spacecraft gained general permission.
        if ({"Legendary", "Creature"} <= card.types
                or f"{card.name} can be your commander." in card.rules):
            return
    elif cr._solo(card) or (fmt in BRAWL and {"Legendary", "Planeswalker"} <= card.types):
        return
    raise ValueError(f"{card.name}: unproven commander eligibility for {fmt}")


def _colors(fmt: str, cards, identity: set[str]) -> None:
    basic_types = set()
    for card in cards:
        if card.identity <= identity and card.land_colors <= identity:
            continue
        if fmt in BRAWL and not identity and {"Basic", "Land"} <= card.types:
            # CR 903.12e permits one basic land type, without granting that
            # color to spells, nonbasic lands or the commander's identity.
            types = card.subtypes & cr.LAND_TYPES.keys()
            basic_types.update(types)
            allowed = {cr.LAND_TYPES[t] for t in types}
            if len(basic_types) == 1 and card.identity | card.land_colors <= allowed:
                continue
        raise ValueError(f"{card.name}: outside commander color identity")


def _companion(card: cr._Card, starting_cards: list[dict]) -> None:
    requirement = ("Companion \u2014 No card in your starting deck has more than one "
                   "of the same mana symbol in its mana cost.")
    if (card.name != "Jegantha, the Wellspring" or requirement not in card.rules
            or card.identity != set(cr.COLORS)):
        raise ValueError("unsupported companion or missing Jegantha facts")
    for raw in starting_cards:
        if raw["layout"] != "normal":
            raise ValueError("unsupported layout for Jegantha check")
        symbols = re.findall(r"\{[^{}]+\}", raw["mana_cost"])
        if len(symbols) != len(set(symbols)):
            raise ValueError(f"{raw['name']}: repeated mana symbol for Jegantha")


def validate_deck(deck: dict, facts: dict, format_id: str) -> dict:
    """Return a registration summary and setup parameters, or raise ValueError."""
    fmt = format_id
    if not isinstance(fmt, str) or fmt not in PROFILES:
        raise ValueError("unknown singleton variant")
    profile = PROFILES[fmt]
    index = _snapshot(facts, fmt)
    zones = ["commanders", "main"]
    if fmt == OATH:
        zones.append("signature_spells")
    if isinstance(deck, dict) and "companion" in deck and (fmt in BRAWL or fmt == DUEL):
        zones.append("companion")
    if (not isinstance(deck, dict) or set(deck) != set(zones)
            or not all(isinstance(rows, list) for rows in deck.values())):
        raise ValueError(f"expected only these list zones: {zones}")
    n = len(deck["commanders"])
    if n != 1 and not (n == 2 and fmt in (DUEL, OATH)):
        raise ValueError("unsupported commander count")
    if fmt == OATH and len(deck["signature_spells"]) != n:
        raise ValueError("expected one signature spell per Oathbreaker")
    if "companion" in zones and len(deck["companion"]) != 1:
        raise ValueError("expected exactly one companion when supplied")

    parsed = {zone: [] for zone in zones}
    cards, names = {}, {}
    copies = Counter()
    starting_cards = []
    for zone in zones:
        for row in deck[zone]:
            if not isinstance(row, dict) or set(row) != {"name", "count"}:
                raise ValueError(f"expected name and count in {zone}")
            name, count = cr._string(row, "name"), row["count"]
            if type(count) is not int or count <= 0 or (zone != "main" and count != 1):
                raise ValueError(f"{name}: invalid count in {zone}")
            raw = facts["cards"].get(name)
            try:
                _eligible(raw, index, fmt, zone)
                # Adapt the checked role to the Commander parser's single
                # legality slot on a private copy. Never use Commander bans.
                card = cr._read_card(name, raw | {"legalities": {"commander": "legal"}})
            except ValueError as error:
                raise ValueError(f"{name}: {error}") from error
            if (cards.setdefault(card.oracle_id, card) != card
                    or names.setdefault(card.name, card.oracle_id) != card.oracle_id):
                raise ValueError(f"{name}: conflicting card identity")
            copies[card.oracle_id] += count
            if copies[card.oracle_id] > card.limit or (zone == "companion" and copies[card.oracle_id] > 1):
                raise ValueError(f"{name}: exceeds copy limit")
            parsed[zone].append(card)
            if zone != "companion":
                starting_cards.append(raw)

    total = sum(copies.values()) - len(parsed.get("companion", []))
    if total != profile.size:
        raise ValueError(f"expected {profile.size} cards including command zone, got {total}")
    leaders, spells = parsed["commanders"], parsed.get("signature_spells", [])
    _leaders(fmt, leaders, spells)
    identity = set().union(*(c.identity for c in leaders))
    _colors(fmt, cards.values(), identity)
    companion = None
    if "companion" in parsed:
        companion = parsed["companion"][0]
        _companion(companion, starting_cards)
    setup = {
        "mode": "multiplayer" if profile.multiplayer else "1v1",
        "starting_life": profile.starting_life,
        "commander_damage": profile.commander_damage,
        "free_mulligan": profile.free_mulligan,
        "command_zone": [c.name for c in leaders + spells],
        "library_size": total - len(leaders) - len(spells),
        "companion": companion.name if companion else None,
    }
    if fmt == DUEL:
        setup["one_distinct_commander_cast_from_command_zone"] = True
    if fmt == OATH:
        setup["signatures"] = [{"spell": s.name, "requires_control_of": c.name}
                               for c, s in zip(leaders, spells, strict=True)]
    return {"format": fmt, "as_of": facts["as_of"], "legal": True, "historical": fmt == MTGO,
            "total_cards": total, "color_identity": [c for c in cr.COLORS if c in identity],
            "setup": setup, "game_supported": False, "model_supported": False}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--format", choices=PROFILES, required=True)
    parser.add_argument("--deck", type=Path, required=True)
    parser.add_argument("--facts", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        deck, facts = (json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=cr._unique)
                       for path in (args.deck, args.facts))
        result = validate_deck(deck, facts, args.format)
    except (OSError, ValueError) as error:
        print(json.dumps({"legal": False, "error": str(error)}))
        return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
