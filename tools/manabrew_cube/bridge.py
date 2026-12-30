"""Single-seat adapter for the human Cube pod's public JSONL stream."""

from __future__ import annotations

import json
import secrets
import threading
from collections import Counter
from typing import Any, BinaryIO

DRAFT = "mtg-kernel-cube-client-draft-build-response/v1"
POD = "mtg-kernel-cube-client-pod-response/v1"
PLAY = "mtg-kernel-cube-client-play-response/v1"
SCHEMAS = {
    DRAFT: {"start", "pick", "build", "build_accepted", "error"},
    POD: {"round", "standings", "pod_complete"},
    PLAY: {"opening", "decision", "game_result", "error"},
}
PROMPTS = {"pick", "build", "opening", "decision"}
# Non-interactive frames can arrive between a command and the next prompt.
NEXT = {
    None: {"start"},
    "start": {"pick"},
    "pick": {"pick", "build"},
    "build": {"build_accepted"},
    "build_accepted": {"round"},
    "round": {"opening"},
    "opening": {"opening", "decision", "game_result"},
    "decision": {"decision", "game_result"},
    "game_result": {"standings"},
    "standings": {"round", "pod_complete"},
    "pod_complete": set(),
}
MAX_LINE = 16 * 1024 * 1024


class InvalidChoice(ValueError):
    """A browser command that must not be sent to the engine."""


def select(data: dict, *fields: str) -> dict:
    return {key: data[key] for key in fields}


def cards(rows: list[dict]) -> list[dict]:
    return [select(row, "id", "name", "text") for row in rows]


def public_view(event: str, view: dict) -> dict:
    """The only input is the fixed-seat projection, never the operator journal."""
    if event == "pick":
        return {**select(view, "round", "pick", "direction", "pool"), "pack": cards(view["pack"])}
    if event == "build":
        return {"pool": cards(view["pool"]), "basics": cards(view["basics"])}
    if event == "opening":
        opening = select(
            view["opening"], "phase", "human_seat", "starting_player", "mulligans_taken",
            "required_bottom", "can_mulligan", "can_keep", "opponent_hand_count",
        )
        opening["hand"] = [
            select(card, "index", "card_id", "name") for card in view["opening"]["hand"]
        ]
        return {"opening": opening, "card_text": cards(view["card_text"])}
    if event == "decision":
        decision = view["decision"]
        state = decision["state"]
        public = select(
            state["public"], "turn", "phase", "active_player", "priority_player",
            "life_totals", "mana_pools", "hand_counts", "library_counts", "battlefield",
            "graveyards", "exile", "stack", "combat", "object_relations", "initiative",
        )
        if "phased_out" in state["public"]:
            public["phased_out"] = state["public"]["phased_out"]
        return {
            "human_seat": decision["human_seat"],
            "public": public,
            "hand": [card["stable"] for card in state["own_hand"]],
            "known_hand": state["known_hand_cards"],
            "known_library": state["known_library_cards"],
            "search": state["extensions"].get("decision_local_library"),
            "known_face_down": state.get("known_face_down_cards", []),
            "restricted_mana": state.get("restricted_mana", [[], []]),
            "poison": state.get("poison_counters", [0, 0]),
            "context": state["policy_context"],
            "actions": [select(row, "action_index", "label") for row in decision["actions"]],
            "card_text": view["card_text"],
        }
    raise ValueError("Unexpected prompt")


def command(event: str, view: dict, choice: dict) -> dict:
    """Resolve only legal choices. Prompt identity always comes from the engine."""
    kind = choice.get("kind")
    if event == "pick" and kind == "pick":
        card = choice.get("card")
        if type(card) is int and any(c["id"] == card for c in view["pack"]):
            return {"kind": kind, "card": card, **select(view, "round", "pick")}
    if event == "build" and kind == "build":
        deck = choice.get("cards")
        if isinstance(deck, list) and len(deck) == 40 and all(type(c) is int for c in deck):
            basics = {c["id"] for c in view["basics"]}
            available = Counter(c["id"] for c in view["pool"])
            if Counter(c for c in deck if c not in basics) <= available:
                return {"kind": kind, "cards": deck}
        raise InvalidChoice("Choose exactly 40 cards from your pool and basic lands.")
    if event in ("opening", "decision"):
        bound = {"kind": kind, **select(view, "episode", "prompt_seq")}
        if kind == "concede":
            return bound
        if event == "opening":
            opening = view["opening"]
            if opening["phase"] == "mulligan" and kind in ("keep", "mulligan") and opening["can_" + kind]:
                return bound
            if opening["phase"] == "bottom" and kind == "bottom":
                order = choice.get("order")
                if (isinstance(order, list) and len(order) == opening["required_bottom"]
                        and all(type(i) is int for i in order)
                        and len(set(order)) == len(order)
                        and set(order) <= {c["index"] for c in opening["hand"]}):
                    return {**bound, "order": order}
        if event == "decision" and kind == "action":
            index = choice.get("action_index")
            if type(index) is int and any(a["action_index"] == index for a in view["decision"]["actions"]):
                return {**bound, "action_index": index}
    raise InvalidChoice("Choose an option from the current prompt.")


class Pod:
    """Keep a reconnectable view of one engine. Never replay a submitted command."""

    def __init__(self, writer: BinaryIO):
        self.writer = writer
        self._lock = threading.Lock()
        self._pending: tuple[str, dict] | None = None
        self._previous: tuple[str, dict] | None = None
        self._picks: dict[int, dict] = {}
        self._last: str | None = None
        self._state: dict[str, Any] = {
            "session": secrets.token_hex(16), "revision": 0, "event": "waiting", "results": [],
        }

    def snapshot(self) -> dict:
        with self._lock:
            return self._state.copy()

    def _publish(self, event: str, data: dict | None = None, **changes: Any) -> None:
        self._state.update(event=event, view=data or {}, revision=self._state["revision"] + 1,
                           message=None, **changes)

    def stop(self) -> None:
        with self._lock:
            self._pending = self._previous = None
            self._publish("stopped")

    def receive(self, frame: dict) -> None:
        event, view = frame["event"], frame["view"]
        if event not in SCHEMAS[frame["schema"]] or not isinstance(view, dict):
            raise ValueError("Unexpected human pod frame")
        with self._lock:
            if self._pending is not None or self._state["event"] in ("complete", "stopped"):
                raise ValueError("Engine advanced without an answer")
            if event == "error":
                if not self._previous:
                    raise ValueError("Unexpected rejection")
                event, view = self._previous
                self._pending = self._previous
                self._publish(event, self._prompt(event, view))
                self._state["message"] = "The engine rejected that choice. Choose again."
                return
            if event not in NEXT[self._last]:
                raise ValueError("Unexpected event order")
            self._last = event
            self._previous = None
            if event == "start":
                if view["seat_package"] not in {"Uniform stand-in", "Shakedown stand-in under random play"}:
                    raise ValueError("Unsupported seat package")
                self._state.update(select(view, "human_chair", "seat_package"))
            elif event in PROMPTS:
                self._publish(event, self._prompt(event, view))
                self._pending = event, view
            elif event == "round":
                if view["round"] != len(self._state["results"]) or view["round"] >= 3:
                    raise ValueError("Unexpected round")
                self._state["round"] = select(view, "round", "play_chair", "draw_chair", "human_seat")
            elif event == "game_result":
                if view["result"] not in ("Draw", {"Win": {"winner": "p0"}}, {"Win": {"winner": "p1"}}):
                    raise ValueError("Unexpected result")
                result = {**self._state["round"], **select(view, "result", "reason")}
                self._publish("scoring", results=[*self._state["results"], result])
            elif event in ("standings", "pod_complete"):
                rows = [select(s, "chair", "points") for s in view["standings"]]
                if sorted(s["chair"] for s in rows) != list(range(8)):
                    raise ValueError("Incomplete standings")
                self._state["standings"] = rows

    def finish(self) -> None:
        """Publish success only after the full transcript, EOF and a clean exit."""
        with self._lock:
            if self._last != "pod_complete" or len(self._state["results"]) != 3:
                raise ValueError("The pod exited before final standings")
            if self._state["event"] != "stopped":
                self._publish("complete")

    def _prompt(self, event: str, view: dict) -> dict:
        data = public_view(event, view)
        if event == "pick":
            # A later pack can wheel. Preserve the native ids and only resend
            # cards the server says were actually drafted by the human.
            self._picks.update((c["id"], c) for c in data["pack"])
            data["pool"] = [self._picks[c] for c in data["pool"]]
        return data

    def submit(self, revision: int, choice: dict) -> None:
        with self._lock:
            if type(revision) is not int or revision != self._state["revision"] or not self._pending:
                raise InvalidChoice("That prompt has already changed. The current one is shown.")
            if not isinstance(choice, dict):
                raise InvalidChoice("Invalid choice.")
            answer = command(*self._pending, choice)
            self._previous, self._pending = self._pending, None
            self._publish("waiting")
            self.writer.write(json.dumps(answer, separators=(",", ":")).encode() + b"\n")
            self.writer.flush()

    def read(self, stream: BinaryIO) -> None:
        while line := stream.readline(MAX_LINE + 1):
            if len(line) > MAX_LINE or not line.endswith(b"\n"):
                raise ValueError("Invalid human pod response size")
            self.receive(json.loads(line))
