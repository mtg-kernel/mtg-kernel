"""Reproduce #1178's December MTGO name estimates without importing the sample.

python -B python/tools/popular_coverage_v1.py PATH_TO_INPUT_DIRECTORY
Use --before-root for an earlier checkout and --project G02 G03 to estimate
additional groups on top of the current registry. The default projection is
all targets. No name count demonstrates admission, gameplay or sideboarding.
"""

import argparse
from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import unicodedata


ROOT = Path(__file__).resolve().parents[2]
BASE = "f4e4191a0d3405081ff449ab86f59ac2f3696cfc"
REGISTRIES = (
    "data/cards_v1.json",
    "data/standard/magezero_v1/cards_v1.json",
    "data/eternal_v1/cards_v1.json",
)
INDEX = "data/popular_202612_v1/index.json"
COMPANIONS = "data/eternal_v1/meta_snapshot_mtggoldfish_20261026.json"
MATCHES = ("main", "complete", "distinct_main_matched", "distinct_complete_matched")


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def key(name):
    return "".join(c for c in unicodedata.normalize("NFKD", name.casefold()) if c.isalnum())


def full_names(path):
    data = read(path)
    if data["version"] != 2:
        raise ValueError(f"expected a v2 registry at {path}")
    return {key(card["name"]) for card in data["cards"]
            if card["engine_capability"] == "full" and not card.get("is_token")}


def extension(index):
    if not index.exists():
        return set()
    data = read(index)
    if data["version"] != 1 or not isinstance(data["files"], list):
        raise ValueError(f"expected a v1 index at {index}")
    names = set()
    for relative in data["files"]:
        path = (index.parent / relative).resolve()
        if Path(relative).is_absolute() or not path.is_relative_to(index.parent.resolve()):
            raise ValueError(f"invalid popular registry path {relative!r}")
        names.update(full_names(path))
    return names


def quantities(zone):
    counts = Counter()
    for name, count in zone.items():
        if type(count) is not int or count <= 0 or not key(name):
            raise ValueError(f"invalid card row {name!r}, {count!r}")
        counts[key(name)] += count
    return tuple(sorted(counts.items()))


@dataclass(frozen=True)
class Entry:
    fmt: str
    main: tuple
    side: tuple
    companions: frozenset
    required: frozenset
    registered: frozenset

    @classmethod
    def from_deck(cls, fmt, deck, possible):
        main, side = quantities(deck["main"]), quantities(deck["sideboard"])
        side_names = frozenset(dict(side))
        companions = side_names & possible
        required = frozenset(dict(main)) | companions
        return cls(fmt, main, side, companions, required, required | side_names)


def counts(entries, names):
    mains = [e for e in entries if e.required <= names]
    complete = [e for e in mains if e.registered <= names]
    return {
        "entries": len(entries),
        "main": len(mains),
        "complete": len(complete),
        "distinct_main_total": len({(e.main, e.companions) for e in entries}),
        "distinct_main_matched": len({(e.main, e.companions) for e in mains}),
        "distinct_complete_total": len({(e.main, e.side) for e in entries}),
        "distinct_complete_matched": len({(e.main, e.side) for e in complete}),
    }


def census(entries, names):
    result = {"all": counts(entries, names)}
    for fmt in sorted({e.fmt for e in entries}):
        result[fmt] = counts([e for e in entries if e.fmt == fmt], names)
    return result


def delta(before, after):
    return {fmt: {k: row[k] - before[fmt][k] for k in MATCHES}
            for fmt, row in after.items()}


def report(inputs, root=ROOT, before_root=None, project=None):
    plan = read(inputs / "mtg-kernel-card-priorities-2026-12-10.json")
    events = read(inputs / "mtgo-challenge-decks-20261201-09.json")["events"]
    if plan["commit"] != BASE or plan["catalogs"] != list(REGISTRIES):
        raise ValueError("unexpected priority baseline")
    if [{"url": e["url"], "entries": len(e["decks"])} for e in events] != plan["events"]:
        raise ValueError("challenge sample differs from the priority event list")
    possible = set(map(key, read(root / COMPANIONS)["companions"]))
    entries = [Entry.from_deck(event["format"], deck, possible)
               for event in events for deck in event["decks"]]
    base = set().union(*(full_names(root / path) for path in REGISTRIES))
    baseline = census(entries, base)
    if baseline != plan["baseline"]:
        raise ValueError(f"baseline mismatch at {BASE}: {baseline}")
    projected = base.copy()
    groups = {}
    for wave in plan["waves"]:
        for group in wave["groups"]:
            names = {key(c["name"]) for c in group["cards"]}
            groups[f"G{group['group']:02d}"] = names
            projected.update(names)
        if census(entries, projected) != wave["coverage"]:
            raise ValueError(f"projection mismatch at wave {wave['wave']}")

    actual = base | extension(root / INDEX)
    before = baseline
    if before_root is not None:
        old = set().union(*(full_names(before_root / path) for path in REGISTRIES))
        before = census(entries, old | extension(before_root / INDEX))
    if project is not None:
        if unknown := set(project) - groups.keys():
            raise ValueError(f"unknown groups {sorted(unknown)}")
        projected = set().union(*(groups[g] for g in project))
    current = census(entries, actual)
    estimate = census(entries, actual | projected)
    return {
        "scope": "Non-token Full name matches only. Main includes possible companions. "
                 "Complete includes the entire registered sideboard.",
        "baseline_commit": BASE,
        "baseline": baseline,
        "before": before,
        "actual": current,
        "actual_minus_before": delta(before, current),
        "project_groups": project if project is not None else sorted(groups),
        "projected": estimate,
        "projected_minus_actual": delta(current, estimate),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("--before-root", type=Path)
    parser.add_argument("--project", nargs="+", metavar="GNN")
    args = parser.parse_args()
    print(json.dumps(report(args.inputs, before_root=args.before_root, project=args.project),
                     indent=2))
