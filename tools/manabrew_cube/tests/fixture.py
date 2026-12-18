"""Scripted human feed for adapter tests. No game engine, seeds or operator files."""

from __future__ import annotations

import json
from pathlib import Path
import sys

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from manabrew_cube.bridge import DRAFT, PLAY, POD, PROMPTS


def frame(schema, event, **view):
    return {"schema": schema, "event": event, "view": view}


def card(i, name):
    return {"id": i, "name": name, "text": None}


BASICS = [card(i, name) for i, name in enumerate(("Plains", "Island", "Swamp", "Mountain", "Forest"), 1000)]
START = frame(DRAFT, "start", human_chair=3, seat_package="Uniform stand-in")


def opening(seat, episode, seq, phase, taken):
    cards = [BASICS[i] for i in (0, 1, 0, 2, 3, 4, 0)]
    hand = [{"index": i, "card_id": c["id"], "name": c["name"]} for i, c in enumerate(cards)]
    return frame(
        PLAY, "opening", episode=episode, prompt_seq=seq, card_text=cards,
        opening={
            "phase": phase, "human_seat": seat, "starting_player": "p0", "mulligans_taken": taken,
            "required_bottom": taken if phase == "bottom" else 0, "can_keep": phase == "mulligan",
            "can_mulligan": phase == "mulligan" and taken < 7, "opponent_hand_count": 7, "hand": hand,
        },
    )


def decision(seat, episode, seq, labels):
    land = {"handle": "c1", "owner": seat, "controller": seat, "name": "Plains", "zone": "hand"}
    public = {
        "turn": 1, "phase": "main1", "active_player": seat, "priority_player": seat,
        "life_totals": [20, 18], "mana_pools": [[0] * 6, [0] * 6],
        "hand_counts": [1, 7] if seat == "p0" else [7, 1],
        "library_counts": [33, 33], "battlefield": [[], []], "graveyards": [[], []],
        "exile": [], "stack": [], "object_relations": [], "initiative": None,
        "combat": {"ordered_attackers": [], "attacker_to_ordered_blockers": []},
    }
    if "Decline the effect" in labels:
        other = "p1" if seat == "p0" else "p0"
        token = dict(land, handle="c2", name="Germ", zone="battlefield")
        gear = dict(token, handle="c3", name="Nettlecyst", owner=other, controller=other)
        public["phased_out"] = [
            {"card": {"stable": token, "is_token": True, "tapped": True, "damage": 1,
                      "counters": {"plus1_plus1": 2}, "attachments": [gear]}},
            {"card": {"stable": gear, "is_token": False, "tapped": False, "damage": 0,
                      "counters": {}, "attachments": []}, "phased_out_with": token},
        ]
    state = {
        "public": public, "own_hand": [{"stable": land}],
        "known_hand_cards": [[], []], "known_library_cards": [[], []],
        "extensions": {}, "policy_context": {"current_stage": "priority"},
    }
    actions = [{"action_index": i, "label": label} for i, label in enumerate(labels)]
    return frame(
        PLAY, "decision", episode=episode, prompt_seq=seq, card_text={},
        decision={"human_seat": seat, "actions": actions, "state": state},
    )


def transcript():
    """Offer one prompt at a time, accepting commands through generator.send()."""
    yield START
    cube = Path(__file__).resolve().parents[3] / "data/cube_v1/mtgo_vintage_cube_20261007.json"
    cards = [card(i, c["name"]) for i, c in enumerate(json.loads(cube.read_bytes())["cards"][:45])]
    pool = []
    for r in range(3):
        pack = cards[15*r:15*r+15]
        for p in range(15):
            pick = yield frame(DRAFT, "pick", round=r, pick=p, pack=pack.copy(), pool=pool.copy(),
                               direction="right" if r == 1 else "left", seen_not_taken=[])
            assert (pick["kind"], pick["round"], pick["pick"]) == ("pick", r, p)
            chosen = cards[pick["card"]]
            pack.remove(chosen)
            pool.append(chosen["id"])
    deck = yield frame(DRAFT, "build", pool=[cards[i] for i in pool], basics=BASICS)
    assert deck["kind"] == "build" and len(deck["cards"]) == 40
    yield frame(DRAFT, "build_accepted", deck=deck["cards"])
    points = [0] * 8
    for r in range(3):
        seat, other = ("p1", "p0") if r == 1 else ("p0", "p1")
        play, draw = (r, 3) if r == 1 else (3, r)
        yield frame(POD, "round", round=r, play_chair=play, draw_chair=draw, human_seat=seat)
        episode, seq, taken = r * 4, 1, 0
        while True:
            command = yield opening(seat, episode, seq, "mulligan", taken)
            assert (command["episode"], command["prompt_seq"]) == (episode, seq)
            if command["kind"] != "mulligan":
                break
            seq += 1
            taken += 1
        if command["kind"] == "keep" and taken:
            seq += 1
            command = yield opening(seat, episode, seq, "bottom", taken)
        if command["kind"] != "concede":
            seq += 1
            command = yield decision(seat, episode, seq, [
                "Pass priority", "Play Plains [c1] as your land for the turn",
            ])
        if command["kind"] != "concede":
            seq += 1
            command = yield decision(seat, episode, seq, ["Pass priority", "Decline the effect"])
        assert (command["episode"], command["prompt_seq"]) == (episode, seq)
        loss = command["kind"] == "concede"
        yield frame(PLAY, "game_result", episode=episode, result={"Win": {"winner": other if loss else seat}},
                    reason="conceded" if loss else "natural")
        points[r if loss else 3] += 3
        standings = [{"chair": i, "points": n} for i, n in enumerate(points)]
        yield frame(POD, "standings", round=r, standings=standings)
    yield frame(POD, "pod_complete", standings=standings)


if __name__ == "__main__":
    frames = transcript()
    response = None
    while True:
        try:
            output = frames.send(response)
        except StopIteration:
            break
        print(json.dumps(output), flush=True)
        response = json.loads(sys.stdin.buffer.readline()) if output["event"] in PROMPTS else None
