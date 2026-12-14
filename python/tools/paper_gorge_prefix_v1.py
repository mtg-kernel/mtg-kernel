"""Check one capped gorge recording and extract only the first P0 main-phase menus."""

from __future__ import annotations

import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WITNESS = ROOT / "data/paper_v1/gorge_burn_prefix_v1.json"
SPELLBENCH = "676ce9a1260d742d914bf62ff3e9c759d5cb231a"
TRACE = "e26dd4cb0b741762708e753295bb15af81527503a39c9ce01229f05a16ce7ad6"
DIGESTS = "47140413f89e2afb36fb8548d9995219b30cfb5daa2478f437f715d9513a9bee"
REGISTRY = "68e7602f3a4df6217119406973954630800c358a10fca9f28e6cf9f20fd3b851"
SEATS = ("p0", "p1")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def pinned(path, identity):
    data = path.read_bytes().replace(b"\r\n", b"\n")
    require(sha256(data).hexdigest() == identity, f"changed input {path.name}")
    return data


def canonical(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False,
                      sort_keys=True, allow_nan=False).encode()


def chain(previous, message):
    return sha256(previous + canonical({k: v for k, v in message.items()
                                        if k != "request_id"})).digest()


def deck_id(counts):
    require(sum(counts.values()) == 60, "deck size")
    return "sha256:" + sha256(canonical([{"name": n, "count": counts[n]}
                                        for n in sorted(counts)])).hexdigest()


def compare_catalog(catalog, decks):
    # Mirror spellbench_kernel_catalog full_name for this pinned pool. The
    # Modern Age has a transform face. Roost Seek is an Omen spell form.
    names = {"The Modern Age": "The Modern Age // Vector Glider"}
    kernel = {d["id"]: Counter(names.get(c["name"], c["name"])
                               for c in d["materialized_mainboard"])
              for d in decks if d["id"] != "Terror"}
    result = {}
    for item in catalog:
        name = item["catalog_id"]
        theirs = Counter({c["name"]: c["count"] for c in item["decklist"]})
        require(name not in result and len(theirs) == len(item["decklist"]), "duplicate")
        ours = kernel[name]
        result[name] = {"kernel": deck_id(ours), "gorge": deck_id(theirs),
                        "only_kernel": dict(ours - theirs), "only_gorge": dict(theirs - ours)}
    return result


def uniform(seed):
    """gorge minihost Uniform on 64-bit Go, PCG-DXSM and IntN."""
    size = 1 << 64
    state = seed * size + 1
    width = yield
    while True:
        state = (state * 47026247687942121848144207491837523525
                 + 117397592171526113268558934119004209487) % (size * size)
        upper, lower = divmod(state, size)
        mixed = ((upper ^ (upper >> 32)) * 0xda942042e4dd58b5) % size
        draw = ((mixed ^ (mixed >> 48)) * (lower | 1)) % size
        if width & (width - 1) == 0:
            pick = draw % width
        else:
            pick, residue = divmod(draw * width, size)
            if residue < size % width:
                continue
        width = yield pick


def position(decision, pick):
    """Only P0 priority in this prefix. Require complete occurrence bindings."""
    obs = decision["observation"]
    require(decision["context"]["kind"] == "priority" and not decision["extensions"]
            and decision["acting_seat"] == obs["viewer"] == obs["priority_seat"]
            == obs["active_seat"] == "p0" and obs["turn"] == 1
            and obs["phase_step"] == "precombat_main" and not obs["stack"]
            and not obs["known"] and not obs["pending_triggers"], "unexpected position")
    p, q = obs["players"]
    require((p["seat"], q["seat"]) == SEATS and q["hand"] is None
            and not q["battlefield"] and not q["lands_played_this_turn"]
            and len(p["hand"]) == p["hand_count"] and len(p["battlefield"]) <= 1,
            "player zones")
    for row in (p, q):
        require(row["mulligans_taken"] == 1 and not row["command"]
                and not row["graveyard"] and not row["exile"], "extra zones")
    objects = {}
    for zone in ("hand", "battlefield"):
        for i, card in enumerate(p[zone]):
            oid = card["object_id"]
            require(oid and oid not in objects and card["zone"] == zone
                    and card["owner_seat"] == card["controller_seat"] == "p0"
                    and not card["face_down"] and not card["token"], "object identity")
            objects[oid] = (card["card_name"], zone, i)

    def action(semantic):
        kind = semantic["kind"]
        if kind == "pass":
            require(semantic == {"kind": kind}, "pass")
            return "pass"
        source = semantic["source"]
        name, zone, i = objects[source["object_id"]]
        require((source["card_name"], source["zone"]) == (name, zone)
                and source["owner_seat"] == source["controller_seat"] == "p0",
                "source mismatch")
        extra = {k: v for k, v in semantic.items() if k not in ("kind", "source")}
        if kind == "play_land" and zone == "hand" and extra == {"face": 0}:
            return f"play_hand_{i}"
        if kind == "activate_mana_ability" and zone == "battlefield" and extra == {
                "ability_index": 0, "cost_target": None, "mana_choice": None}:
            return f"tap_board_{i}"
        if kind == "cast_spell" and zone == "hand" and extra == {"method": "normal"}:
            return f"cast_hand_{i}"
        raise ValueError("unsupported choice")

    menu = [action(c["semantic"]) for c in decision["candidates"]]
    require(len(menu) == len(set(menu)), "duplicate action")
    return {
        "hand": [c["card_name"] for c in p["hand"]],
        "board": [[c["card_name"], c["permanent"]["tapped"], c["permanent"]["summoning_sick"]]
                  for c in p["battlefield"]],
        "life": [c["life"] for c in (p, q)],
        "mana": [[c["mana_pool"][s] for s in "WUBRGC"] for c in (p, q)],
        "hand_counts": [c["hand_count"] for c in (p, q)],
        "libraries": [c["library_count"] for c in (p, q)],
        "land_plays": p["lands_played_this_turn"],
        "menu": menu, "selected": menu[pick],
    }


def inspect(rows, decks, expected_digest):
    require(len(rows) == 1208, "expected exactly 300 steps")

    def get(i, direction, kind):
        entry = rows[i]
        msg = entry["message"]
        field = "request_type" if direction.startswith("host") else "response_type"
        require(entry["dir"] == direction and msg[field] == kind
                and msg["protocol"] == "spellbench/v2", f"message {i}")
        if i % 2:
            require(msg["request_id"] == rows[i - 1]["message"]["request_id"], "reply id")
        return msg

    get(0, "host_to_engine", "hello")
    hello = get(1, "engine_to_host", "hello_ok")
    reset = get(6, "host_to_engine", "reset")
    game = reset["game_id"]
    require(reset["format"] == "pauper-bo1" and reset["rules"]["mulligan"] == "london"
            and reset["rules"]["starting_seat"] == "p0" and not reset["rules"]["extensions"]
            and reset["max_steps"] == 300 and hello["engine_defaults"]["mana_payment"] is None,
            "gorge profile")
    catalog = compare_catalog(hello["catalog"], decks)
    burn = catalog["Burn"]["kernel"]
    require(burn == catalog["Burn"]["gorge"], "Burn list")
    require(reset["seats"] == [{"seat": seat, "deck": {"deck_id": burn, "catalog_id": "Burn"}}
                               for seat in SEATS], "reset decks")
    streams = {}
    for i, seat in enumerate(SEATS):
        start = get(2 + 2 * i, "host_to_agent", "game_start")
        get(3 + 2 * i, "agent_to_host", "ack")
        require(start["seat"] == seat and start["game_id"] == game
                and start["opponent_deck"] == start["own_deck"]
                and start["own_deck"]["deck_id"] == burn, "agent start")
        streams[seat] = uniform(start["agent_seed"])
        next(streams[seat])

    digest = chain(b"spellbench/v2/game-digest", reset)
    counts = Counter()
    forced = []
    positions = []
    for t in range(300):
        i = 7 + 4 * t
        engine = get(i, "engine_to_host", "decision")
        ask = get(i + 1, "host_to_agent", "choose")
        answer = get(i + 2, "agent_to_host", "choice")
        step = get(i + 3, "host_to_engine", "step")
        decision = engine["seat_decision"]
        seat = decision["acting_seat"]
        view = decision["observation"]
        require(engine["game_id"] == ask["game_id"] == step["game_id"] == game
                and engine["step"] == t == step["expected_step"]
                and decision == ask["decision"] and seat == view["viewer"]
                and decision["seat_step"] == counts[seat], f"prompt {t}")
        require(next(p for p in view["players"] if p["seat"] != seat)["hand"] is None,
                f"opponent hand {t}")
        menu = decision["candidates"]
        selected = answer["selection"]["candidate_id"]
        require(type(selected) is int and 0 <= selected < len(menu)
                and all(type(c["candidate_id"]) is int and c["candidate_id"] == j
                        for j, c in enumerate(menu)), f"index {t}")
        require(streams[seat].send(len(menu)) == selected
                and step["selection"] == {"candidate_id": selected,
                                          "semantic_echo": menu[selected]["semantic"]},
                f"uniform choice or echo {t}")
        digest = chain(chain(digest, engine), step)
        counts[seat] += 1
        if len(menu) == 1:
            counts["forced"] += 1
            if menu[0]["semantic"]["kind"] == "pass":
                counts["only_pass"] += 1
        if 6 <= t <= 9:
            require(len(menu) == 1 and menu[0]["semantic"] == {"kind": "pass"}, "forced pass")
            forced.append([view["phase_step"], seat])
        if 10 <= t <= 12:
            positions.append(position(decision, selected))
    terminal = get(1207, "engine_to_host", "terminal")
    require(terminal["game_id"] == game and terminal["step_count"] == 300
            and terminal["classification"] == terminal["outcome"] == "truncated"
            and terminal["reason"] == "max_steps" and terminal["winner"] is None, "ending")
    require("sha256:" + chain(digest, terminal).hex() == expected_digest, "game digest")
    return {"spellbench": SPELLBENCH, "trace_sha256": TRACE, "game_digest": expected_digest,
            "engine": hello["engine"], "catalog": catalog, "counts": dict(counts),
            "groups": terminal["decision_count"], "excluded": terminal["reason"],
            "forced_before_main": forced, "positions": positions}


def extract(spellbench):
    root = spellbench / "engines/gorge/testdata/goldens"
    expected = json.loads(pinned(root / "digests.json", DIGESTS))["uniform_game_burn"]
    rows = pinned(root / "uniform_game_burn.transcript.jsonl", TRACE)
    decks = json.loads(pinned(ROOT / "data/runtime_decks_v1.json", REGISTRY))["decks"]
    return inspect([json.loads(row) for row in rows.splitlines()], decks, expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spellbench", type=Path)
    args = parser.parse_args()
    try:
        report = extract(args.spellbench)
        require(canonical(report) == canonical(json.loads(WITNESS.read_bytes())), "witness changed")
    except (OSError, ValueError, KeyError, IndexError, TypeError, StopIteration) as exc:
        parser.error(str(exc))
    print(json.dumps(report, sort_keys=True, separators=(",", ":")))


if __name__ == "__main__":
    main()
