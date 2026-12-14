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
FIXTURES = "mtg-kernel/tests/eternal/popular_decks_v1.json"
MATCHES = ("main", "complete", "distinct_main_matched", "distinct_complete_matched")


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def key(name):
    return "".join(c for c in unicodedata.normalize("NFKD", name.casefold()) if c.isalnum())


def full_names(path, normalize=key):
    data = read(path)
    if data["version"] != 2:
        raise ValueError(f"expected a v2 registry at {path}")
    return {normalize(card["name"]) for card in data["cards"]
            if card["engine_capability"] == "full" and not card.get("is_token")}


def extension(index, normalize=key):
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
        names.update(full_names(path, normalize))
    return names


def identity_map(aliases, cards):
    """Only apply supplied identities. Split cards keep both halves."""
    result = {}
    oracles = {}

    def bind(source, canonical, oracle):
        name = key(source)
        if oracles.setdefault(name, oracle) != oracle:
            raise ValueError(f"conflicting Oracle identities for {source!r}")
        result[name] = key(canonical)

    for row in aliases:
        for source in (row["mtgo_name"], row["oracle_name"], row["front_name"]):
            bind(source, row["front_name"], row["oracle_id"])
    for card in cards:
        front = card["layout"] in ("transform", "modal_dfc")
        canonical = card["faces"][0] if front else card["name"]
        for source in (card["mtgo"], card["target"], card["name"], canonical):
            bind(source, canonical, card["oracle_id"])
    return result


def quantities(zone, aliases):
    counts = Counter()
    for name, count in zone.items():
        if type(count) is not int or count <= 0 or not key(name):
            raise ValueError(f"invalid card row {name!r}, {count!r}")
        normalized = key(name)
        counts[aliases.get(normalized, normalized)] += count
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
    def from_deck(cls, fmt, deck, possible, aliases=None):
        main = quantities(deck["main"], aliases or {})
        side = quantities(deck["sideboard"], aliases or {})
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


def check_fixtures(fixtures, entries, possible, base, targets):
    """Check exact quantities against the private input, without emitting source rows."""
    sample = set(entries)
    checked = set()
    for fixture in fixtures:
        label = fixture["label"]
        row = Entry.from_deck(fixture["format"], fixture, possible)
        if row.companions:
            raise ValueError(f"{label} has an unconfirmed companion")
        if row not in sample or row in checked:
            raise ValueError(f"{label} is not a distinct sample list")
        if sum(dict(row.main).values()) != 60 or sum(dict(row.side).values()) != 15:
            raise ValueError(f"{label} is not a 60 + 15 fixture")
        needs = row.registered - base
        if not needs <= targets or needs != set(map(key, fixture["targets"])):
            raise ValueError(f"{label} has incorrect target names")
        checked.add(row)
    return len(checked)


def exact_import(events, root, possible, identities):
    """Compare case-sensitive deck keys, with only the engine's exact allowlist."""
    def literal(name):
        return name

    index = root / INDEX
    full = set().union(*(full_names(root / path, literal) for path in REGISTRIES))
    full.update(extension(index, literal))
    source = index.with_name("deck_aliases.json")
    aliases = read(source) if index.exists() and source.exists() else {}
    for alias, name in aliases.items():
        if alias in full or name not in full:
            raise ValueError(f"invalid deck import alias {alias!r} for {name!r}")
        if identities.get(key(alias), key(alias)) != key(name):
            raise ValueError(f"deck import changes Oracle identity for {alias!r}")

    def matches(accepted):
        mains = complete = 0
        for event in events:
            for deck in event["decks"]:
                outside = set(deck["sideboard"])
                required = set(deck["main"]) | {n for n in outside if key(n) in possible}
                if required <= accepted:
                    mains += 1
                    complete += outside <= accepted
        return {"main": mains, "complete": complete}

    return {"canonical_only": matches(full), "with_deck_aliases": matches(full | aliases.keys())}


def report(inputs, root=ROOT, before_root=None, project=None):
    plan = read(inputs / "mtg-kernel-card-priorities-2026-12-10.json")
    events = read(inputs / "mtgo-challenge-decks-20261201-09.json")["events"]
    if plan["commit"] != BASE or plan["catalogs"] != list(REGISTRIES):
        raise ValueError("unexpected priority baseline")
    if [{"url": e["url"], "entries": len(e["decks"])} for e in events] != plan["events"]:
        raise ValueError("challenge sample differs from the priority event list")
    omenpaths = read(inputs / "omenpaths-alias-check-20261210.json")
    identities = read(inputs / "scryfall-identities-20261210.json")["cards"]
    aliases = identity_map(omenpaths["aliases"], identities)
    possible = set(map(key, read(root / COMPANIONS)["companions"]))
    base = set().union(*(full_names(root / path) for path in REGISTRIES))
    actual = base | extension(root / INDEX)
    old = base
    if before_root is not None:
        old = set().union(*(full_names(before_root / path) for path in REGISTRIES))
        old.update(extension(before_root / INDEX))

    def sample(mapping):
        return [Entry.from_deck(event["format"], deck, possible, mapping)
                for event in events for deck in event["decks"]]

    def measure(entries, mapping, checks):
        def resolve(names):
            return {mapping.get(n, n) for n in names}

        return compare(entries, resolve(base), resolve(old), resolve(actual),
                       plan["waves"], checks, resolve, project)

    raw_checks = [plan["baseline"]] + [w["coverage"] for w in plan["waves"]]
    by_target = {r["targets"]: r["coverage"] for r in omenpaths["coverage_by_oracle_alias"]}
    alias_checks = [by_target[0]] + [by_target[w["cumulative"]] for w in plan["waves"]]
    raw = sample({})
    targets = {key(card["name"]) for wave in plan["waves"]
               for group in wave["groups"] for card in group["cards"]}
    return {
        "scope": "Non-token Full name matches only. Main includes possible companions "
                 "without asserting designation. Complete includes the entire sideboard. "
                 "Raw folds case, punctuation and accents. Exact import uses literal keys.",
        "baseline_commit": BASE,
        "fixtures_checked": check_fixtures(read(root / FIXTURES), raw, possible, base, targets),
        "exact_import": exact_import(events, root, possible, aliases),
        "raw": measure(raw, {}, raw_checks),
        "alias_resolved": measure(sample(aliases), aliases, alias_checks),
    }


def compare(entries, base, old, actual, waves, checks, resolve, project):
    def verify(result, index):
        # The alias reference omits distinct-list metrics.
        for fmt, expected in checks[index].items():
            for metric, value in expected.items():
                if result[fmt][metric] != value:
                    raise ValueError(f"wave {index} {fmt} {metric} mismatch, "
                                     f"expected {value}, got {result[fmt][metric]}")

    baseline = census(entries, base)
    verify(baseline, 0)
    projected = base.copy()
    groups = {}
    for index, wave in enumerate(waves, 1):
        for group in wave["groups"]:
            names = resolve({key(c["name"]) for c in group["cards"]})
            groups[f"G{group['group']:02d}"] = names
            projected.update(names)
        verify(census(entries, projected), index)

    before = census(entries, old)
    if project is not None:
        if unknown := set(project) - groups.keys():
            raise ValueError(f"unknown groups {sorted(unknown)}")
        projected = set().union(*(groups[g] for g in project))
    current = census(entries, actual)
    estimate = census(entries, actual | projected)
    return {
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
