"""Audit the five Spellbench X4b recordings for possible Kernel comparisons.

This is a reader for one published fixture pack. A matching card name is
necessary for this comparison. It does not prove a matching engine profile.
"""

from __future__ import annotations

import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import runpy
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare_standard_catalog_v1 as decks


ROOT = Path(__file__).resolve().parents[2]
# The package __init__ loads Torch. Load only our own lightweight PRNG module.
SplitMix64 = runpy.run_path(str(ROOT / "python/mtg_kernel_rl/determinism.py"))["SplitMix64"]
REVISION = "676ce9a1260d742d914bf62ff3e9c759d5cb231a"
INDEX = "0323ba758084af146120e8ba4575964482524e95434098b3b3a0270d716aab44"
# The engine digest intentionally leaves out the handshake and agent traffic.
TRANSCRIPTS = {
    "xmage_library_bottom.transcript.jsonl": "91aaa01e6f7dc63d464c27c5c83efbe2eb538de7474e822eaddc3a73934d2068",
    "xmage_library_top.transcript.jsonl": "71882fe8be80204a0506762cccde2c8208f6b16f64fd807640ae2ff79eb56e0c",
    "xmage_london_bottom.transcript.jsonl": "d05702e0f2891662a9213ac11c204e321f760e2ff62549848e5b41bd629531b3",
    "xmage_scry.transcript.jsonl": "239d3db50ab0737ea67e7f2695bbcac0ec32fb6331e957f66c401b5ffca284a2",
    "xmage_surveil.transcript.jsonl": "a226c6cb6bfef02b246a653867ca2f677d723f94c08a5ccbe90c4d3bc33c1b53",
}
CATALOG = "1daeae5d981222651ac1d62a2ca3064f680d6919657c08ec09faaabc367707e0"
SOURCE = "004913a4fd8e2455f8dfcbcd73a15c568a56bcc2"
PAIR = {
    "Standard16-RG": "sha256:c6092be72a63ed4a15f12b81a893bb8664bfeaf68dd1b2b6db91aca92cc04287",
    "Standard16-UB": "sha256:2977269edadb8c65318ae818f9c3ef6cd1de5094501feb4566a4d31ca8dc02bb",
}


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def canonical(x):
    return json.dumps(x, ensure_ascii=False, sort_keys=True, separators=(",", ":"),
                      allow_nan=False).encode()


def pinned(path, digest):
    data = path.read_bytes().replace(b"\r\n", b"\n")
    check(sha256(data).hexdigest() == digest, f"input differs: {path.name}")
    return data


def index_of(i, bound):
    check(type(i) is int and 0 <= i < bound, "bad index")
    return i


def deck_pair(xmage):
    kernel = decks.kernel_decks(decks.POOL / "decks")
    x1 = decks.kernel_decks(xmage / "tests/x1/decks")
    catalog = xmage / "overlay/src/main/resources/mage/player/spellbench/catalog.json"
    x5 = decks.xmage_decks(pinned(catalog, CATALOG))
    for name, digest in PAIR.items():
        counts = kernel[name]
        check(counts == x1[name] == x5[name] and counts.total() == 60, f"deck differs: {name}")
        rows = [{"name": n, "count": counts[n]} for n in sorted(counts)]
        check("sha256:" + sha256(canonical(rows)).hexdigest() == digest, f"wrong deck id: {name}")
    return PAIR.copy()


def names(view):
    """Read only card_name fields in the seat's own observation."""
    if isinstance(view, dict):
        if view.get("card_name") is not None:
            yield decks.kernel_name(view["card_name"])
        for child in view.values():
            yield from names(child)
    elif isinstance(view, list):
        for child in view:
            yield from names(child)


def registries():
    def pool(path):
        return {decks.kernel_name(c["name"]) for c in json.loads((ROOT / path).read_bytes())["cards"]}

    base = pool("data/cards_v1.json")
    # These two Cargo features append different tables to the same Pauper prefix.
    return {"standard": base | pool("data/standard/magezero_v1/cards_v1.json"),
            "fdn": base | pool("data/limited/fdn_v1/cards_v1.json")}


def selection(decision, choose, answer, step):
    check(choose["decision"] == decision and answer["request_id"] == choose["request_id"],
          "agent saw a different decision")
    seat, obs = decision["acting_seat"], decision["observation"]
    check(seat in ("p0", "p1") and obs["viewer"] == seat, "viewer differs")
    check([p["seat"] for p in obs["players"]] == ["p0", "p1"], "seat mapping differs")
    for p in obs["players"]:
        if p["seat"] == seat:
            check(len(p["hand"]) == p["hand_count"], "own hand size differs")
        else:
            check(p["hand"] is None, "opposing hand present")
    menu = decision["candidates"]
    for i, row in enumerate(menu):
        check(index_of(row["candidate_id"], len(menu)) == i, "candidate order differs")
    i = index_of(answer["selection"]["candidate_id"], len(menu))
    submitted = step["selection"]
    check(index_of(submitted["candidate_id"], len(menu)) == i
          and submitted["semantic_echo"] == menu[i]["semantic"], "selection differs")
    return set(names(obs))


def chain(previous, message):
    # Spellbench v2 section 11.8 excludes agent traffic and request IDs.
    return sha256(previous + canonical({k: v for k, v in message.items() if k != "request_id"})).digest()


def uniform_offsets(decisions, seeds):
    """Two counterfactual index streams over fixed menus. Never play either move."""
    # spellbench-arena-uniform-v2 with configured seed zero, one stream per seat.
    streams = {s: (SplitMix64(seed), SplitMix64(seed)) for s, seed in seeds.items()}
    nonforced = different = different_kind = 0
    for decision in decisions:
        menu = decision["candidates"]
        full, skip = streams[decision["acting_seat"]]
        i = full.next() % len(menu)
        if len(menu) == 1 and menu[0]["semantic"]["kind"] == "pass":
            continue
        j = skip.next() % len(menu)
        if len(menu) > 1:
            nonforced += 1
            different += int(i != j)
            different_kind += int(menu[i]["semantic"]["kind"] != menu[j]["semantic"]["kind"])
    return {"nonforced": nonforced, "different_indices": different, "different_kinds": different_kind}


def inspect(rows, expected, pools):
    """Consume the no-retry, engine-terminated layout of these five goldens."""
    def get(i, direction, kind):
        envelope = rows[i]
        message = envelope["message"]
        key = "response_type" if direction.endswith("_to_host") else "request_type"
        check(envelope["dir"] == direction and message[key] == kind
              and message["protocol"] == "spellbench/v2", f"unexpected message at {i}")
        return message

    hello = get(1, "engine_to_host", "hello_ok")
    check(hello["engine"]["source_revision"] == SOURCE
          and hello["engine_defaults"]["mana_payment"] == "engine_autopay", "profile differs")
    reset = get(10, "host_to_engine", "reset")
    check(reset["format"] == decks.FORMAT and reset["game_id"] == expected["game_id"],
          "wrong fixture reset")
    starts = [get(i, "host_to_agent", "game_start") for i in (4, 8)]
    seeds = {start["seat"]: start["agent_seed"] for start in starts}
    check(set(seeds) == {"p0", "p1"} and all(s["game_id"] == reset["game_id"] for s in starts),
          "bad agent start")
    digest = chain(b"spellbench/v2/game-digest", reset)
    steps = expected["step_count"]
    check(len(rows) == 16 + 4 * steps, "missing or extra messages")
    forced = passes = 0
    kinds, groups, seat_steps = Counter(), Counter(), Counter()
    active = None
    available, missing = Counter(), {name: set() for name in pools}
    request = reset
    for i in range(steps):
        pos = 11 + 4 * i
        response = get(pos, "engine_to_host", "decision")
        choose = get(pos + 1, "host_to_agent", "choose")
        answer = get(pos + 2, "agent_to_host", "choice")
        step = get(pos + 3, "host_to_engine", "step")
        check(response["request_id"] == request["request_id"]
              and all(m["game_id"] == reset["game_id"] for m in (response, choose, step))
              and step["expected_step"] == i, "wrong step binding")
        d = response["seat_decision"]
        visible = selection(d, choose, answer, step)
        for name, pool in pools.items():
            absent = visible - pool
            missing[name].update(absent)
            available[name] += int(not absent)
        menu = d["candidates"]
        kinds.update(row["semantic"]["kind"] for row in menu)
        forced += int(len(menu) == 1)
        passes += int(len(menu) == 1 and menu[0]["semantic"]["kind"] == "pass")
        seat, g = d["acting_seat"], d["group"]
        check(d["seat_step"] == seat_steps[seat] and g["group_id"] == groups[seat],
              "wrong per-seat counters")
        seat_steps[seat] += 1
        count = g["substep_count"]
        sub = index_of(g["substep_index"], count)
        check((seat, count, sub) == (active or (seat, count, 0)), "broken substep order")
        if sub + 1 == count:
            groups[seat] += 1
            active = None
        else:
            active = (seat, count, sub + 1)
        digest = chain(chain(digest, response), step)
        request = step
    terminal = get(11 + 4 * steps, "engine_to_host", "terminal")
    check(active is None and terminal["request_id"] == request["request_id"]
          and terminal["game_id"] == reset["game_id"] and terminal["step_count"] == steps
          and groups.total() == terminal["decision_count"] == expected["decision_count"],
          "incomplete trace")
    ending = [terminal[k] for k in ("outcome", "classification", "reason")]
    check(ending == expected["ending"], "ending differs")
    game_digest = "sha256:" + chain(digest, terminal).hex()
    check(game_digest == expected["game_digest"], "game digest differs")
    decisions = (rows[11 + i * 4]["message"]["seat_decision"] for i in range(steps))
    return {"steps": steps, "decisions": groups.total(), "forced": forced,
            "uniform_skip_only_pass": uniform_offsets(decisions, seeds),
            "only_pass": passes, "candidate_kinds": dict(kinds), "ending": ending,
            "game_digest": game_digest, "seats": dict(seat_steps),
            "views_with_all_names": dict(available),
            "missing_names": {name: sorted(values) for name, values in missing.items()}}


def audit(checkout):
    xmage = checkout / "engines/xmage"
    directory = xmage / "tests/x4s2/goldens"
    index = json.loads(pinned(directory / "index.json", INDEX))
    check(index["transcripts"].keys() == TRANSCRIPTS.keys(), "fixture set differs")
    pools = registries()
    traces = {}
    for file, expected in index["transcripts"].items():
        rows = [json.loads(line) for line in pinned(directory / file, TRANSCRIPTS[file]).splitlines()]
        traces[file] = inspect(rows, expected, pools)
    return {"schema": "kernel-spellbench-trace-eligibility/v1", "spellbench": REVISION,
            "xmage_recording_source": SOURCE, "matched_mainboards": deck_pair(xmage),
            "recordings": traces}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spellbench", type=Path)
    args = parser.parse_args(argv)
    try:
        report = audit(args.spellbench)
    except (OSError, KeyError, IndexError, TypeError, ValueError) as error:
        parser.error(str(error))
    print(canonical(report).decode())
    # Only the Standard registry could qualify a Standard fixture. The FDN
    # count is a diagnostic even when every card name happens to exist.
    return 0 if any(r["views_with_all_names"]["standard"] for r in report["recordings"].values()) else 1


if __name__ == "__main__":
    sys.exit(main())
