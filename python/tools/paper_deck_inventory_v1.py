"""Rebuild the two public BO1 inventories. No game, split assignment or model load."""

from __future__ import annotations

from collections import Counter, defaultdict
import hashlib
from itertools import combinations
import json
from pathlib import Path
import sys

import compare_standard_catalog_v1 as standard
import generate_pauper_manifests as pauper
import limited_decks_v1 as limited

ROOT = limited.REPO_ROOT
PAUPER = "pauper-bo1"
STANDARD = standard.FORMAT
HISTORICAL_BUILD = "2dbb091435c20fb278bb49c5bf334ac40bc09925"
HISTORICAL_SESSIONS = "28b1bed6ceda8fa908732acbe2cde904b87444f1f8bcd14685f6fe40c80afd24"
HISTORICAL_DECKS = "b34f0265842f098713947ffee20d7bc3f52801a4e6cb1c9e20434317e5473ddd"


def digest(value: object) -> str:
    data = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(data.encode("utf-8")).hexdigest()


def deck_id(counts: Counter[str]) -> str:
    """Spellbench v2 section 4.3, after NFC and the documented front-name expansion."""
    return "sha256:" + digest([{"name": n, "count": counts[n]} for n in sorted(counts)])


def summarize(decks: dict[str, Counter[str]], registry: dict[str, limited.RegistryCard]) -> dict:
    # Use engine spellings for capability lookups, full names for comparison.
    names = {}
    by_id = defaultdict(list)
    lists = {}
    for key, raw in sorted(decks.items()):
        counts = Counter()
        unsupported = {}
        for name, count in raw.items():
            if type(count) is not int or count < 1:
                raise ValueError(f"{key}: invalid count for {name}")
            counts[standard.kernel_name(name)] += count
            status = limited.card_status(name, registry)
            if status != "full":
                unsupported[name] = status
        if not counts:
            raise ValueError(f"{key}: empty mainboard")
        names[key] = counts
        identity = deck_id(counts)
        by_id[identity].append(key)
        lists[key] = {
            "deck_id": identity,
            "copies": counts.total(),
            "distinct_names": len(counts),
            "registry_blockers": unsupported,
        }

    nonbasic = {key: Counter({n: c for n, c in cards.items() if n not in limited.BASIC_LANDS})
                for key, cards in names.items()}
    appearances = Counter(n for cards in names.values() for n in cards)
    for key, cards in names.items():
        lists[key]["exclusive_nonbasic_names"] = sorted(n for n in nonbasic[key] if appearances[n] == 1)
        lists[key]["all_names_in_other_lists"] = all(appearances[n] > 1 for n in cards)

    # Report every unordered pair, including zero intersections. Take connected
    # components so A~B and B~C cannot put A and C in different groups.
    groups = {key: {key} for key in lists}
    pairs = []
    for a, b in combinations(lists, 2):
        shared = (nonbasic[a] & nonbasic[b]).total()
        larger = max(nonbasic[a].total(), nonbasic[b].total())
        duplicate = lists[a]["deck_id"] == lists[b]["deck_id"]
        near = larger > 0 and 10 * shared >= 9 * larger
        if duplicate or near:
            joined = groups[a] | groups[b]
            for key in joined:
                groups[key] = joined
        pairs.append({"decks": [a, b], "shared_nonbasic_copies": shared, "larger_nonbasic_count": larger})
    return {
        "lists": lists,
        "copies": sum(row["copies"] for row in lists.values()),
        "distinct_names": len(appearances),
        "unique_lists": len(by_id),
        "duplicates": [v for v in by_id.values() if len(v) > 1],
        "proposed_groups": [sorted(group) for key, group in groups.items() if key == min(group)],
        "overlaps": pairs,
    }


def standard_history(manifest: dict, files: dict[str, bytes]) -> list[dict]:
    """Link only the archived sessions with their original deck files."""
    sessions = manifest["sessions"]
    if (manifest["gameplay_source_commit"] != HISTORICAL_BUILD or digest(sessions) != HISTORICAL_SESSIONS
            or set(files) != standard.DECK_IDS):
        raise ValueError("historical Standard session identity changed")
    hashes = {}
    for key, data in files.items():
        path = f"data/standard/magezero_v1/decks/{key}.dck"
        hashes[key] = hashlib.sha256(data).hexdigest()
        if manifest["input_archive_file_sha256"][path] != hashes[key]:
            raise ValueError(f"{key}: historical deck bytes differ")
    if digest(hashes) != HISTORICAL_DECKS:
        raise ValueError("historical Standard input identity changed")
    return sessions


def inventory(root: Path = ROOT) -> dict:
    base = (root / "data/cards_v1.json").read_bytes()
    cards = limited.load_json(base)
    runtime = limited.load_json((root / pauper.RUNTIME_DECKS_PATH).read_bytes())
    expected = pauper.build_runtime_decks_manifest(root, cards)
    if digest(runtime) != digest(expected):
        raise ValueError("runtime mainboards differ from the canonical XML and registry")
    pauper_lists = {
        deck["id"]: Counter(card["name"] for card in deck["materialized_mainboard"])
        for deck in runtime["decks"]
    }
    pauper_result = summarize(pauper_lists, limited.registry_from_json(cards))
    for deck in runtime["decks"]:
        pauper_result["lists"][deck["id"]].update(
            source_sha256=deck["source_sha256"], runtime_deck_hash=deck["runtime_deck_hash"]
        )

    folder = root / "data/standard/magezero_v1"
    files = {p.stem: p.read_bytes() for p in (folder / "decks").glob("*.dck")}
    manifest = limited.load_json((root / "docs/reports/standard_completion_manifest_v1.json").read_bytes())
    sessions = standard_history(manifest, files)
    standard_lists = {}
    for key, data in files.items():
        counts = Counter()
        for row in limited.parse_dck(data.decode("utf-8-sig")).mainboard:
            counts[row.name] += row.count
        standard_lists[key] = counts
    extension = (folder / "cards_v1.json").read_bytes()
    standard_result = summarize(standard_lists, limited.combined_registry(base, [extension]))
    for key, data in files.items():
        standard_result["lists"][key]["source_sha256"] = hashlib.sha256(data).hexdigest()
    standard_result["historical_replay"] = {"gameplay_source_commit": HISTORICAL_BUILD, "sessions": sessions}
    return {
        "schema": "kernel_paper_deck_inventory/v1",
        "registry_sha256": {"base": hashlib.sha256(base).hexdigest(),
                            "standard_extension": hashlib.sha256(extension).hexdigest()},
        "formats": {PAUPER: pauper_result, STANDARD: standard_result},
    }


def main() -> int:
    try:
        report = inventory()
    except (KeyError, OSError, ValueError, pauper.ManifestError) as exc:
        print(f"cannot bind public deck inventory: {exc}", file=sys.stderr)
        return 2
    sys.stdout.buffer.write((json.dumps(report, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
