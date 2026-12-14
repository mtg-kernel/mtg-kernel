"""Offline Arena Constructed import and checks against caller-supplied facts.

Run python tools/formats_v1/arena_constructed.py deck.txt --format standard
    --mode bo3 --as-of 2026-12-07 --facts snapshot.json [--catalog names.json]
Use "-" for deck text from stdin. See arena_constructed.md for the data contract.
"""

from __future__ import annotations

import argparse
from collections import Counter
from datetime import date
import json
from pathlib import Path
import re
import sys


FORMATS = ("standard", "pioneer", "explorer", "historic", "timeless", "alchemy")
MODES = ("bo1", "bo3")
BASICS = {"Plains", "Island", "Swamp", "Mountain", "Forest", "Wastes"}
BASICS |= {"Snow-Covered " + name for name in BASICS}
COMPANIONS = {
    "Gyruda, Doom of Depths", "Jegantha, the Wellspring", "Kaheera, the Orphanguard",
    "Keruga, the Macrosage", "Lurrus of the Dream-Den", "Lutri, the Spellchaser",
    "Obosh, the Preypiercer", "Umori, the Collector", "Yorion, Sky Nomad",
    "Zirda, the Dawnwaker",
}
HEADINGS = {"Deck": "maindeck", "Sideboard": "sideboard", "Companion": "companion"}
VARIANTS = {"tabletop", "digital", "rebalanced_tabletop", "rebalanced_digital"}
STATUSES = {"legal", "restricted", "banned", "suspended", "not_legal"}
PRINTING = re.compile(r"\s+\([A-Za-z0-9]{2,8}\)\s+[A-Za-z0-9★†-]+$")


def _rows(counts):
    return [{"name": name, "count": n} for name, n in counts.items() if n]


def parse_arena(text: str, *, separate_companion: bool = False) -> dict:
    """Parse an English Arena export. Preserve case, punctuation and face strings."""
    sections = {key: Counter() for key in HEADINGS.values()}
    section = None
    seen = set()
    for line_no, line in enumerate(text.removeprefix("\ufeff").splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        if line == "About" and section is None:
            section = "about"
            continue
        if section == "about":
            if not re.fullmatch(r"Name\s+.+", line):
                raise ValueError(f"line {line_no}: expected Name after About")
            section = "named"
            continue
        if line in HEADINGS:
            section = HEADINGS[line]
            if section in seen:
                raise ValueError(f"line {line_no}: repeated {line} heading")
            seen.add(section)
            continue
        match = re.fullmatch(r"([1-9][0-9]*)\s+(.+)", line)
        if section not in sections or not match:
            raise ValueError(f"line {line_no}: expected section or positive count and name")
        name = PRINTING.sub("", match[2]).rstrip()
        if not name or re.search(r"(?:^|\s)\([A-Za-z0-9]{2,8}\)(?:\s|$)", name):
            raise ValueError(f"line {line_no}: malformed printing")
        sections[section][name] += int(match[1])

    if not sections["maindeck"]:
        raise ValueError("expected nonempty Deck section")
    chosen = sections["companion"]
    if chosen.total() != int("companion" in seen):
        raise ValueError("Companion section must designate exactly one card")
    if chosen and not separate_companion:
        # Arena can also list this very copy in Sideboard. Keep any extras.
        name = next(iter(chosen))
        if sections["sideboard"][name]:
            sections["sideboard"][name] -= 1
    return {key: _rows(counts) for key, counts in sections.items()}


def _rules(format_name, mode, as_of):
    if format_name not in FORMATS or mode not in MODES:
        raise ValueError("unsupported Arena format or mode")
    if not isinstance(as_of, str) or date.fromisoformat(as_of).isoformat() != as_of:
        raise ValueError("expected YYYY-MM-DD")
    # The checks cover the Explorer era onward. Dates are Arena effective dates.
    if as_of < "2022-04-28":
        raise ValueError("snapshots start at 2022-04-28")
    if format_name == "timeless" and as_of < "2023-12-12":
        raise ValueError("Timeless launched 2023-12-12")
    if format_name == "explorer" and as_of >= "2025-05-10":
        raise ValueError("Explorer became Pioneer on 2025-05-10")
    if format_name == "pioneer" and as_of < "2025-05-10":
        raise ValueError("use Explorer before 2025-05-10 on Arena")
    if format_name == "alchemy" and as_of >= "2027-02-02":
        raise ValueError("Alchemy retires 2027-02-02")
    return 7 if mode == "bo1" and as_of < "2026-02-03" else 15


def _snapshot(facts, context):
    if facts is None:
        return {}, None
    if not isinstance(facts, dict) or set(facts) != {*context, "source", "cards"}:
        raise ValueError("expected format, mode, as_of, source and cards in facts")
    if any(facts[key] != value for key, value in context.items()):
        raise ValueError("facts must match format, mode and as_of exactly")
    if not isinstance(facts["source"], str) or not facts["source"].strip():
        raise ValueError("expected nonempty facts source")
    cards = facts["cards"]
    if not isinstance(cards, dict):
        raise ValueError("expected cards keyed by exact Arena name")
    return cards, facts["source"]


def _card(name, fact):
    required = {"variant", "arena", "status"}
    optional = {"copy_limit", "companion_for"}
    if (not isinstance(fact, dict) or not required <= fact.keys()
            or fact.keys() - required - optional):
        raise ValueError(f"{name}: expected variant, arena and status")
    if (not isinstance(fact["arena"], bool)
            or not isinstance(fact["status"], str) or fact["status"] not in STATUSES
            or not isinstance(fact["variant"], str) or fact["variant"] not in VARIANTS):
        raise ValueError(f"{name}: bad Arena card facts")
    limit = fact.get("copy_limit", "any" if name in BASICS else 4)
    if limit != "any" and (type(limit) is not int or limit < 1):
        raise ValueError(f"{name}: bad copy_limit")
    return limit


def _companion_check(name, main, fact, errors, unresolved):
    if name not in COMPANIONS:
        errors.append(f"{name}: not a companion")
    elif name == "Yorion, Sky Nomad":
        if main.total() < 80:
            errors.append("Yorion requires at least 80 cards in the starting deck")
    else:
        # A card-level 'legal' cannot establish a condition on this starting deck.
        approved = fact.get("companion_for")
        if approved is None:
            unresolved.append(f"{name}: missing companion condition check")
        elif (not isinstance(approved, dict)
              or any(type(n) is not int or n < 1 for n in approved.values())):
            raise ValueError(f"{name}: expected companion_for name to count map")
        elif approved != dict(main):
            unresolved.append(f"{name}: companion check is for a different starting deck")


def _coverage(totals, names, label):
    if names is None:
        return None
    if not isinstance(names, list) or not all(isinstance(n, str) and n for n in names):
        raise ValueError(f"{label} must be a JSON array of exact names")
    known = set(names)
    return {
        "matched": [name for name in totals if name in known],
        "missing": [name for name in totals if name not in known],
    }


def import_arena(text: str, *, format_name: str, mode: str, as_of: str,
                 facts: dict | None = None, catalog: list[str] | None = None,
                 modeled: list[str] | None = None, source: str | None = None,
                 separate_companion: bool = False) -> dict:
    """Check the submitted match list. Only 'legal' passes, conditional on the facts."""
    side_limit = _rules(format_name, mode, as_of)
    context = {"format": format_name, "mode": mode, "as_of": as_of}
    cards, fact_source = _snapshot(facts, context)
    deck = parse_arena(text, separate_companion=separate_companion)
    main = Counter({row["name"]: row["count"] for row in deck["maindeck"]})
    totals = main.copy()
    for zone in ("sideboard", "companion"):
        for row in deck[zone]:
            totals[row["name"]] += row["count"]

    errors, unresolved = [], []
    if not 60 <= main.total() <= 250:
        errors.append("Arena maindeck must contain 60 to 250 cards")
    if totals.total() - main.total() > side_limit:
        errors.append(f"sideboard including companion exceeds {side_limit} cards")

    digital, rebalanced = [], []
    identities = {}
    for name, count in totals.items():
        # Flag competing spellings without treating one as evidence for the other.
        front = name.removeprefix("A-").partition("//")[0].rstrip()
        if identities.setdefault(front, name) != name:
            unresolved.append(f"{name}: conflicting variants or face names for {front}")
        if name not in cards:
            unresolved.append(f"{name}: missing exact Arena facts")
            continue
        fact = cards[name]
        limit = _card(name, fact)
        variant, status = fact["variant"], fact["status"]
        if not fact["arena"]:
            errors.append(f"{name}: unavailable on Arena")
        if status == "restricted":
            if format_name != "timeless":
                raise ValueError(f"{name}: restricted status requires Timeless")
            limit = 1
        elif status != "legal":
            errors.append(f"{name}: {status}")
        if limit != "any" and count > limit:
            errors.append(f"{name}: {count} copies exceed limit {limit}")
        # Arena can update digital-only cards in place, with no A- export prefix.
        if ((name.startswith("A-") and not variant.startswith("rebalanced_"))
                or (variant == "rebalanced_tabletop" and not name.startswith("A-"))):
            unresolved.append(f"{name}: Arena prefix and variant disagree")
        if variant.startswith("rebalanced_"):
            rebalanced.append(name)
        if variant.endswith("digital"):
            digital.append(name)
            if format_name in {"standard", "pioneer", "explorer"}:
                errors.append(f"{name}: digital-only card in tabletop format")
        if variant == "rebalanced_tabletop" and (
            format_name not in {"alchemy", "historic"} or as_of >= "2026-09-22"
        ):
            errors.append(f"{name}: requires original tabletop printing")

    if deck["companion"]:
        chosen = deck["companion"][0]["name"]
        _companion_check(chosen, main, cards.get(chosen, {}), errors, unresolved)

    return {
        **context, "source": source, **deck,
        "eligibility": {
            "status": "illegal" if errors else "unresolved" if unresolved else "legal",
            "source": fact_source, "errors": errors, "unresolved": unresolved,
            "sideboard_limit": side_limit,
        },
        "digital_only": digital, "rebalanced": rebalanced,
        "catalog": _coverage(totals, catalog, "catalog"),
        "modeled": _coverage(totals, modeled, "modeled"),
        "gameplay": "not_evaluated",
    }


def _unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def _read_json(path):
    if path is None:
        return None
    data = json.loads(path.read_text(encoding="utf-8-sig"), object_pairs_hook=_unique)
    if data is None:
        raise ValueError("expected JSON object or array")
    return data


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("deck", help="UTF-8 Arena export or - for stdin")
    parser.add_argument("--format", choices=FORMATS, required=True)
    parser.add_argument("--mode", choices=MODES, required=True)
    parser.add_argument("--as-of", required=True)
    parser.add_argument("--facts", type=Path)
    parser.add_argument("--catalog", type=Path)
    parser.add_argument("--modeled", type=Path)
    parser.add_argument("--source")
    parser.add_argument("--separate-companion", action="store_true")
    args = parser.parse_args(argv)
    try:
        raw = sys.stdin.buffer.read() if args.deck == "-" else Path(args.deck).read_bytes()
        report = import_arena(
            raw.decode("utf-8-sig"), format_name=args.format, mode=args.mode,
            as_of=args.as_of, source=args.source, facts=_read_json(args.facts),
            catalog=_read_json(args.catalog), modeled=_read_json(args.modeled),
            separate_companion=args.separate_companion,
        )
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, indent=2))
    return 0 if report["eligibility"]["status"] == "legal" else 1


if __name__ == "__main__":
    sys.exit(main())
