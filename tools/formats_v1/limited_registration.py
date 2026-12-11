"""Check one player's Limited registration and subsequent builds offline.

From tools/formats_v1, try
  python limited_registration.py --format sealed --pool examples/dom_sealed_pool.dck --match examples/dom_sealed_main.dck

Use one --match per match, listing builds in game order. For example,
--match start.dck change.dck --match start.dck checks a sideboard change
and a reset. A build with no SB: rows requests the complete pool remainder.
Supplying any SB: row asserts the entire sideboard. Both zones may add
ordinary basics. Each build reports its own net additions from outside the
original pool. Exact names determine copies, ignoring printing and row order.

Supply only eligible, acquired cards in --pool (both .dck zones count).
The caller handles tokens, inserts, bonus sheets, promos and other product
exceptions. A set checklist, Cube list or DraftZero deck alone is not a pool.
For a trusted FDN supplied-pack draft, --fdn-draft replays the completed
DraftSession.record() for --seat. It checks picks, not booster collation.
Keep host records and registration output private. Pick-Two uses --pool
after picks. Commander, team pools, special deck construction effects and
game-specific permissions to sideboard are outside this tool's scope.
No catalog, engine or model support is inferred. For an executable FDN
partition use python/tools/limited_pool_v1.py.

Rules checked 2026-12-10
  Magic Tournament Rules effective 2026-02-27, 2.7, 3.16, 7.1-7.3
  https://media.wizards.com/ContentResources/WPN/MTG_MTR_2026_Feb27_EN.pdf
  Comprehensive Rules effective 2026-11-06, 100.2b, 100.4b, 903.13
  https://media.wizards.com/2026/downloads/MagicCompRules%2020261106.pdf
  https://magic.wizards.com/en/formats/booster-draft
  https://magic.wizards.com/en/formats/sealed-deck
  https://magic.wizards.com/en/formats/pick-two-draft
"""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "python/tools"))
import limited_decks_v1 as limited
from limited_draft_v1 import DraftSession


FORMATS = ("booster-draft", "pick-two-draft", "sealed")


def _counts(rows: tuple[limited.DeckEntry, ...]) -> Counter[str]:
    counts: Counter[str] = Counter()
    for row in rows:
        if (not isinstance(row, limited.DeckEntry) or type(row.count) is not int
                or row.count <= 0 or not isinstance(row.name, str)
                or not row.name or row.name != row.name.strip()):
            raise ValueError("expected positive integer counts and exact card names")
        counts[row.name] += row.count
    return counts


def _partition(pool: Counter[str], deck: limited.ImportedDeck) -> dict:
    main = _counts(deck.mainboard)
    if main.total() < 40:
        raise ValueError(f"mainboard has {main.total()} cards, minimum is 40")
    side = _counts(deck.sideboard) if deck.sideboard else pool - main
    used = main + side
    additions = used - pool
    unavailable = {name: n for name, n in additions.items() if name not in limited.BASIC_LANDS}
    if unavailable:
        raise ValueError(f"copies beyond acquired pool: {unavailable}")
    missing = pool - used
    if missing:
        raise ValueError(f"unassigned pool copies: {dict(missing)}")
    return {
        "mainboard": dict(main),
        "sideboard": dict(side),
        "basic_additions": dict(additions),
    }


def register(format_name: str, pool: limited.ImportedDeck,
             matches: list[list[limited.ImportedDeck]], *,
             continuous_construction: bool = False) -> dict:
    """Validate all builds against one snapshot. Reject the whole series on error."""
    if format_name not in FORMATS:
        raise ValueError(f"unsupported Limited format: {format_name}")
    if type(continuous_construction) is not bool:
        raise ValueError("continuous_construction must be a boolean")
    acquired = _counts(pool.mainboard) + _counts(pool.sideboard)
    if not acquired:
        raise ValueError("empty acquired pool")
    if not matches or not all(matches):
        raise ValueError("expected at least one match and one build per match")

    checked = []
    for match_number, match in enumerate(matches, 1):
        builds = []
        for game_number, deck in enumerate(match, 1):
            try:
                build = _partition(acquired, deck)
            except ValueError as exc:
                raise ValueError(f"match {match_number}, game {game_number}: {exc}") from exc
            if checked and game_number == 1 and not continuous_construction and build != checked[0][0]:
                raise ValueError(f"match {match_number}: restore the registered mainboard and sideboard")
            builds.append(build)
        checked.append(builds)

    return {
        "schema": "limited_registration/v1",
        "format": format_name,
        "eligibility": "pool_partition_only",
        "game_support": "unchecked",
        "continuous_construction": continuous_construction,
        "acquired": dict(acquired),
        "matches": checked,
    }


def _read(path: Path) -> limited.ImportedDeck:
    try:
        return limited.parse_dck(path.read_text(encoding="utf-8-sig"))
    except ValueError as exc:
        raise ValueError(f"{path}: {exc}") from exc


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--format", choices=FORMATS, required=True)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--pool", type=Path, help="opened or drafted eligible inventory in .dck format")
    source.add_argument("--fdn-draft", type=Path, help="trusted completed FDN supplied-pack draft JSON")
    parser.add_argument("--seat", type=int, help="zero-based seat for --fdn-draft only")
    parser.add_argument("--match", type=Path, nargs="+", action="append", required=True, metavar="BUILD.dck",
                        help="first build then optional sideboard builds, repeat for another match")
    parser.add_argument("--continuous-construction", action="store_true",
                        help="only for Regular REL without decklists when the organizer allows it")
    args = parser.parse_args(argv)
    try:
        if args.fdn_draft is not None:
            if args.format != "booster-draft" or args.seat is None:
                raise ValueError("--fdn-draft requires --format booster-draft and --seat")
            record = limited.load_json(args.fdn_draft.read_bytes())
            pool = DraftSession.replay(record).acquired_pool(args.seat)
        else:
            if args.seat is not None:
                raise ValueError("--seat requires --fdn-draft")
            pool = _read(args.pool)
        builds = [[_read(path) for path in match] for match in args.match]
        result = register(args.format, pool, builds, continuous_construction=args.continuous_construction)
        result["source"] = ({"kind": "fdn_supplied_draft", "seat": args.seat}
                            if args.fdn_draft is not None else {"kind": "caller_supplied_pool"})
        print(json.dumps(result, sort_keys=True, indent=2))
        return 0
    except (OSError, ValueError) as exc:
        print(json.dumps({"error": str(exc)}), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
