"""Extract the public Heartfire Immolator decision from one Spellbench XMage fixture."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

SOURCE = "engines/xmage/tests/stack-text/temporary-effects-public-replay.json"
SOURCE_SHA256 = "e9550942d1c2ddad506540cbbec1629362ed6a7eb821485819b894c6056141d7"
EXPECTED = Path(__file__).resolve().parents[2] / "data/paper_v1/xmage_activation_v1.json"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def extract_frame(view):
    require((view["viewer"], view["active_seat"], view["priority_seat"]) == ("p0",) * 3,
            "unexpected perspective")
    require((view["turn"], view["phase_step"]) == (9, "precombat_main"), "unexpected phase")
    require(not view["known"] and not view["pending_triggers"], "additional visible state")
    a, b = view["players"]
    require((a["seat"], b["seat"]) == ("p0", "p1") and b["hand"] is None
            and len(a["hand"]) == a["hand_count"], "wrong hand visibility")
    board = {}
    for p in (a, b):
        require(not p["exile"] and not any(p["mana_pool"].values()), "extra resource")
        for row in p["battlefield"]:
            require(row["zone"] == "battlefield" and row["controller_seat"] == p["seat"]
                    and row["owner_seat"] == p["seat"] and not row["face_down"]
                    and row["object_id"] not in board, "ambiguous battlefield")
            board[row["object_id"]] = row

    def resolve(ref):
        row = board.get(ref["object_id"])
        require(row and all(row[k] == ref[k] for k in
                            ("zone", "controller_seat", "owner_seat", "card_name")),
                "unbound battlefield reference")
        return [row["controller_seat"], row["card_name"]]

    players = []
    attachments = []
    for p in (a, b):
        permanents = []
        for row in p["battlefield"]:
            state, stats = row["permanent"], row["characteristics"]
            require(not state["damage"] and not state["counters"], "marked permanent")
            if state["attached_to"]:
                attachments.append([resolve(row), resolve(state["attached_to"]["object"])])
            permanents.append([row["card_name"], state["tapped"], stats["power"],
                               stats["toughness"]])
        players.append({
            "life": p["life"], "hand_count": p["hand_count"], "library_count": p["library_count"],
            "graveyard": sorted(o["card_name"] for o in p["graveyard"]),
            "battlefield": sorted(permanents),
        })
    stack = []
    for item in view["stack"]:
        require(item["controller_seat"] == "p0" and not item["copy"], "unexpected stack row")
        if item["stack_kind"] != "spell":
            require(resolve(item["source"]) == ["p0", item["card_name"]], "unbound producer")
        stack.append([item["stack_kind"], item["card_name"],
                      [resolve(t["object"]) for t in item["targets"]]])
    return {
        "own_hand": sorted(o["card_name"] for o in a["hand"]),
        "players": players, "attachments": attachments, "stack": stack,
    }, board, resolve


def project(visible_resolutions, decision):
    require(len(visible_resolutions) == 3 and decision["acting_seat"] == "p0"
            and decision["seat_step"] == 97, "wrong callback")
    frames = [extract_frame(view)[0] for view in visible_resolutions]
    view = decision["observation"]
    last, board, resolve = extract_frame(view)
    activation, = view["stack"]
    context = decision["context"]
    require(context["kind"] == "choice" and activation["stack_kind"] == "activated_ability"
            and activation["card_name"] == "Heartfire Immolator" and not activation["targets"]
            and all(context["source"][key] == activation[key] for key in
                    ("object_id", "card_name", "owner_seat", "controller_seat"))
            and context["source"]["zone"] == "stack", "wrong announcement")

    eligible = {key for key, row in board.items()
                if {"creature", "planeswalker"}.intersection(row["characteristics"]["types"])}
    targets = []
    for index, candidate in enumerate(decision["candidates"]):
        s = candidate["semantic"]
        require(candidate["candidate_id"] == index and s["kind"] == "choose_target"
                and s["source"] == context["source"]
                and (s["slot"], s["selected_count"], s["minimum"], s["maximum"]) == (0, 0, 1, 1),
                "wrong target slot")
        ref = s["target"]["object"]
        require(ref["object_id"] in eligible, "missing or duplicate target")
        eligible.remove(ref["object_id"])
        targets.append(resolve(ref))
    require(not eligible and len(set(map(tuple, targets))) == len(targets) == 3,
            "incomplete or ambiguous target menu")
    return {"frames": frames + [last], "targets": targets}


def extract(data):
    require(hashlib.sha256(data).hexdigest() == SOURCE_SHA256, "wrong Spellbench fixture")
    case = json.loads(data)
    return project(case["visible_resolutions"], case["record"]["decision"])


def canonical(result):
    return json.dumps(result, sort_keys=True, separators=(",", ":"), allow_nan=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spellbench", type=Path)
    args = parser.parse_args()
    try:
        output = canonical(extract((args.spellbench / SOURCE).read_bytes()))
        require(output == canonical(json.loads(EXPECTED.read_bytes())), "projection changed")
    except (OSError, ValueError, TypeError, IndexError, KeyError) as exc:
        parser.error(str(exc))
    print(output)


if __name__ == "__main__":
    main()
