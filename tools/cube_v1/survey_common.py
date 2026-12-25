"""File checks and deterministic rules shared by the two survey commands."""

import hashlib
import json
import re
import stat
from dataclasses import dataclass
from pathlib import Path

MAX = (1 << 64) - 1
BOUNDARY = 1 << 63
# Already dealt, in public tests or in our own panel of 400 paired games. The program has
# the same list, CUBE_KNOWN_SEEDS_V1 in mtg-kernel/src/cube_seed_guard_v1.rs.
KNOWN = {
    *range(13888764959166300160, 13888764959166300359 + 1),
    *range(13888764959167348736, 13888764959167349135 + 1),
    18446744073709551615,
}
# The numbers of the crash check. No other purpose may use one of them.
CRASH_CHECK = range(4851011574577496064, 4851011574594273280)
CRASH_CHECKS = ("crash_check", "crash_check_rehearsal")
REHEARSALS = ("rehearsal", "crash_check_rehearsal")
PUBLIC_LIST = Path(__file__).resolve().parents[2] / "data/cube_v1/mtgo_vintage_cube_20261007.json"
BASICS = ["Plains", "Island", "Swamp", "Mountain", "Forest"]
PAIRS = "WU WB WR WG UB UR UG BR BG RG".split()
COLOURS = dict(zip(
    "White Blue Black Red Green Colorless Azorius Orzhov Boros Selesnya Dimir Izzet Simic Rakdos Golgari Gruul".split(),
    [*"WUBRG", "", *PAIRS], strict=True,
))
INPUTS = "cube_list gaps removals card_ids reference_card_ids".split()
LIMITS = ["max_physical_decisions", "max_policy_steps"]
# The stack limit of the Cube training. Every game has it, and no deal can ask for another one.
MAX_STACK_OBJECTS = 128


class Refusal(ValueError):
    def __init__(self, code, detail):
        super().__init__(detail)
        self.code = code


def check(ok, code="format", detail="invalid value"):
    if not ok:
        raise Refusal(code, detail)


def keys(obj, fields, schema=None):
    expected = set(fields.split())
    if schema:
        expected.add("schema")
    check(type(obj) is dict and obj.keys() == expected, "format", f"expected keys {fields}")
    if schema:
        check(obj["schema"] == f"cube_survey_{schema}/v1", "format", f"expected {schema} schema")


def text(value):
    check(type(value) is str, "format", "expected text")
    return value


def array(value):
    check(type(value) is list, "format", "expected array")
    return value


def number(value, low=0, high=MAX):
    check(type(value) is int and low <= value <= high, "format", "integer out of range")
    return value


def hex_digits(value, size=64):
    check(re.fullmatch("[0-9a-f]{%d}" % size, text(value)), "format", "bad hex digits")
    return value


def encode(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
                      allow_nan=False).encode("utf-8")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def unique(pairs):
    obj = dict(pairs)
    check(len(obj) == len(pairs), "format", "duplicate key")
    return obj


def invalid_number(_):
    raise Refusal("format", "invalid JSON number")


def parse(data, existing=False):
    try:
        obj = json.loads(data.decode("utf-8"), object_pairs_hook=unique,
                         parse_constant=invalid_number,
                         parse_float=float if existing else invalid_number)
        if not existing:
            check(encode(obj) == data, "format", "noncanonical JSON")
        return obj
    except Refusal:
        raise
    except (ValueError, RecursionError) as exc:
        raise Refusal("format", "invalid JSON") from exc


def input_stream(path):
    check(stat.S_ISREG(path.lstat().st_mode), "file_set", "expected a regular file")
    return path.open("rb")


def output_stream(path):
    return path.open("xb")


def read(path, expected=None, existing=False):
    with input_stream(path) as stream:
        data = stream.read()
    if expected is not None:
        check(digest(data) == hex_digits(expected), "digest", path.name)
    return parse(data, existing)


def relative(base, value):
    check(all(p not in ("", ".", "..") for p in text(value).split("/"))
          and not any(c in value for c in "\\:\0"), "format", "invalid relative path")
    return base / value


def reference(base, ref):
    keys(ref, "path sha256")
    hex_digits(ref["sha256"])
    return relative(base, ref["path"])


def approvals(obj, rehearsal):
    names = []
    for item in array(obj):
        keys(item, "name sha256")
        names.append(text(item["name"]))
        hex_digits(item["sha256"])
    check((names or rehearsal) and names == sorted(set(names)), "format", "approvals")


def card_list(obj):
    check(obj["schema"] == "cube_list/v1")
    rows = [(text(r["name"]), text(r["group"])) for r in array(obj["cards"])]
    names = {name for name, _ in rows}
    check(len(names) == len(rows) and names.isdisjoint(BASICS), "format", "card names")
    return rows


def lock(deal, rows):
    first = number(deal["first"])
    last = first + number(deal["count"], 1, 100000) - 1
    check(last <= MAX, "lock", "range overflow")
    purpose = deal["purpose"]
    if purpose == "crash_check":
        check(first in CRASH_CHECK and last in CRASH_CHECK, "lock", "outside the crash-check range")
        check(sorted(rows) == sorted(card_list(read(PUBLIC_LIST, existing=True))),
              "lock", "not the public list")
        return
    check(last < CRASH_CHECK.start or first >= CRASH_CHECK.stop, "lock", "crash-check range")
    if purpose in REHEARSALS:
        check(last < BOUNDARY, "lock", "reserved range")
        public = card_list(read(PUBLIC_LIST, existing=True))
        if purpose == "crash_check_rehearsal":
            check({n for n, _ in public}.isdisjoint(n for n, _ in rows), "lock", "name on the public list")
        else:
            check(len(set(public).intersection(rows)) * 2 <= len(rows), "lock", "public list overlap")
    else:
        check(first >= BOUNDARY and not any(first <= n <= last for n in KNOWN),
              "lock", "unavailable range")


def card_ids(obj, names):
    check(obj["schema"] == "cube_card_ids/v1")
    hex_digits(obj["kernel_carddb_hash"], 16)
    cards = array(obj["cards"])
    check([c["name"] for c in cards] == names + BASICS, "format", "ID file order")
    seen = set()
    for row in cards:
        check(type(row["is_land"]) is bool and type(row["has_definition"]) is bool)
        if row["has_definition"]:
            ident = number(row["card_id"], 0, 65535)
            check(ident not in seen, "format", "duplicate card ID")
            seen.add(ident)
        else:
            check(row["card_id"] is None)
    return {r["name"]: r for r in cards}


def make_pool(rows, files):
    names = [n for n, _ in rows]
    positions = {n: i for i, n in enumerate(names)}
    gaps = files["gaps"]
    check(gaps["schema"] == "cube_coverage_gaps/v1")
    missing = {text(n) for k in ("partial", "fdn_only", "missing") for n in array(gaps[k])}
    check(missing <= positions.keys(), "format", "gap outside list")
    removed = [text(n) for n in array(files["removals"])]
    check(set(removed) <= positions.keys() and removed == sorted(set(removed), key=positions.get),
          "format", "removals")
    removed = set(removed)
    ids = card_ids(files["card_ids"], names)
    pool = dict(schema="cube_survey_pool/v1", rows=[], omitted=[], basics=[],
                kernel_carddb_hash=files["card_ids"]["kernel_carddb_hash"])
    for name, group in rows:
        check(group in COLOURS or group == "Multicolor", "format", "unknown group")
        reasons = [key for key, applies in (("gap", name in missing), ("removal", name in removed),
                                            ("multicolor", group == "Multicolor")) if applies]
        if reasons:
            pool["omitted"].append(dict(name=name, reasons=reasons))
        else:
            pool["rows"].append(dict(name=name, id=ids[name]["card_id"],
                                     colours=COLOURS[group], land=ids[name]["is_land"]))
    for name in BASICS:
        check(ids[name]["is_land"], "format", "basic is not land")
        pool["basics"].append(dict(name=name, id=ids[name]["card_id"]))

    def in_id_order(table):
        used = {}
        for item in pool["rows"] + pool["basics"]:
            name = item["name"]
            row = table[name]
            ident = row["card_id"]
            check(ident is not None, "format", "missing ID")
            check(row["is_land"] == ids[name]["is_land"], "format", "land mismatch")
            used[ident] = name
        return [used[k] for k in sorted(used)]

    order = in_id_order(ids)
    if files.get("reference_card_ids") is not None:
        other = card_ids(files["reference_card_ids"], names)
        check(in_id_order(other) == order, "format", "different ID order")
    return pool, ids


@dataclass
class Inputs:
    deal: dict
    pool: dict
    ids: dict
    names: set


def inputs(path, sha, *, rebuild):
    deal = read(path, sha)
    keys(deal, "purpose first count max_physical_decisions max_policy_steps cube_list gaps "
         "removals card_ids reference_card_ids approvals", "deal")
    check(deal["purpose"] in ("rehearsal", "survey", "confirmation", *CRASH_CHECKS))
    # The reader never takes a crash check for a survey.
    check(rebuild or deal["purpose"] not in CRASH_CHECKS, "mismatch", "purpose of a crash check")
    approvals(deal["approvals"], deal["purpose"] in REHEARSALS)
    for key in LIMITS:
        number(deal[key], 1)
    files = {}
    for name in INPUTS:
        ref = deal[name]
        if name == "reference_card_ids" and ref is None:
            continue
        files[name] = read(reference(path.parent, ref), ref["sha256"], existing=True)
        check(files[name] is not None)
    rows = card_list(files["cube_list"])
    lock(deal, rows)
    if not rebuild and "reference_card_ids" in files:
        card_ids(files.pop("reference_card_ids"), [n for n, _ in rows])
    pool, ids = make_pool(rows, files)
    return Inputs(deal, pool, ids, {n for n, _ in rows})


INCREMENT = 0x9E3779B97F4A7C15


class Stream:
    def __init__(self, seed):
        self.start = self.state = seed
        self.draws = 0

    def word(self):
        self.draws += 1
        self.state = x = (self.state + INCREMENT) & MAX
        x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9 & MAX
        x = (x ^ (x >> 27)) * 0x94D049BB133111EB & MAX
        return x ^ (x >> 31)

    def below(self, n):
        limit = (1 << 64) // n * n
        while (word := self.word()) >= limit:
            pass
        return word % n

    def shuffle(self, items, *, library=False):
        for i in range(len(items) - 1, 0, -1):
            j = self.word() % (i + 1) if library else self.below(i + 1)
            items[i], items[j] = items[j], items[i]


def game_streams(seed):
    seats = Stream(seed ^ 0x50414952504F4C31)
    return Stream(seed ^ 0x756E69666F726D00), [Stream(seats.word()), Stream(seats.word())]


def library(episode):
    stream = Stream(episode["seed"])
    cards = [d["mainboard"].copy() for d in episode["selected"]]
    for deck in cards:
        stream.shuffle(deck, library=True)
    return digest(encode(cards))


class Dealer:
    """Precompute pair membership once. Each game consumes one continuous stream."""

    def __init__(self, data):
        self.deal = data.deal
        self.basic = dict(zip("WUBRG", (b["id"] for b in data.pool["basics"]), strict=True))
        self.groups = {}
        for pair in PAIRS:
            eligible = ([], [])
            for row in data.pool["rows"]:
                if all(c in pair for c in row["colours"]):
                    eligible[row["land"]].append(row)
            self.groups[pair] = eligible

    def deck(self, stream, used, label):
        pairs = PAIRS.copy()
        stream.shuffle(pairs)
        for pair in pairs:
            spells, lands = ([r for r in group if r["id"] not in used]
                             for group in self.groups[pair])
            if len(spells) >= 23 and len(lands) >= 2:
                break
        else:
            raise Refusal("format", "no playable pair")
        stream.shuffle(spells)
        stream.shuffle(lands)
        chosen = spells[:23]
        ids = [r["id"] for r in chosen + lands[:2]]
        used.update(ids)
        a, b = pair
        if sum(b in r["colours"] for r in chosen) > sum(a in r["colours"] for r in chosen):
            a, b = b, a
        ids.extend([self.basic[a]] * 8 + [self.basic[b]] * 7)
        return dict(label=label + pair, mainboard=sorted(ids), sideboard=[])

    def row(self, index):
        seed = self.deal["first"] + index
        stream = Stream(seed ^ 0x637562656465616C)
        used = set()
        decks = [self.deck(stream, used, f"cube-{seed:016x}-s{seat}-") for seat in range(2)]
        episode = dict(id=f"cube-census-{seed:016x}", seed=seed, starting_player=seed % 2,
                       learner_seat=0, registered=decks, selected=decks, postboard=False,
                       opening="london-v1", mulligan_modes=["learned"] * 2,
                       deck_format="limited40-v1", priority_windows=["engine-windows-v1"] * 2,
                       cube_flat_action_contract=True, flat_v9=True, hand_knowledge_by_name_v2=True,
                       max_stack_objects=MAX_STACK_OBJECTS, **{k: self.deal[k] for k in LIMITS})
        return dict(profile="cube-hand/v2", index=index, episode=episode)
