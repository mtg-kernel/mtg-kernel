"""W5 runtime parity receipt (collab LANES/lead/W5-DESIGN.md v1.3 section 2 "Runtime", lead ruling 7; E11).

The training runtime must equal the board's: the Spellbench v2 adapter plays with mulligans off, as the bridge
declares, and W5 trains the same way. This tool compares, from declarations, data and source, never from an
outcome. Every check must hold for the receipt to pass:

- **Mulligans:** the board run's resolved `information_rules.rules.mulligan` is `none` (and `none` is supported);
  every training episode has no `opening` and no `mulligan_modes` (the keep-seven deal). The training episodes may
  instead all carry the opening that is the board's rule (`london-v1` is the board rule `london`): both mulligan
  checks then hold, provided each episode's learner seat has the `learned` mulligan mode (otherwise nobody
  mulligans and the set is `unknown`, which no flag covers); the seat modes are recorded in the receipt's training
  block (`mulligan_modes`, only for a set with an opening). A training set that differs from the board's rule (an
  `opening` on a `none` board, or some episodes with an opening and some without) fails
  `mulligans_off_in_training`, exactly as before, unless the caller passes `--allow-london-training REASON`
  (non-empty). The flag covers only `london-v1` openings (alone or mixed
  with no-opening episodes) on a board that declares a supported rule; the receipt then records the exception, the
  reason, the training openings and the board rule, and says that parity holds only with a recorded exception. The
  checks themselves stay honest (the excepted ones read false); only the overall `pass` honors the exception.
- **Runtime rules profile:** every training episode's `runtime_rules` is absent (the engine's default rules), and
  the bridge sources at the board revision never call `set_runtime_rules_v1` (the FlatV4 lockstep resets with the
  default profile). A static source check: it cannot see a default changed elsewhere in the engine.
- **Neutral choices:** the board engine declares Spellbench neutral choices when its `rules_snapshot_id` carries
  `:neutral-`; training sessions (`episode_session_v1`) never enable them, so the two expose different decisions
  (singleton choices) and parity needs both off.
- **Ordinary starts:** no training episode starts from a recorded history (`reset`); every episode is game 1
  (`postboard` false) with two registrations of 60-card mainboards (sideboards at most 15) and `selected` equal to
  `registered`. A training set with post-board games (the chain tools' declared `postboard_exposure`: `postboard`
  true and a `selected` 60 and 15 that differs from `registered`) fails `ordinary_starts_game_one`, exactly as
  before, unless the caller passes `--postboard-exception REASON` (non-empty; the name shares no prefix with
  `--allow-london-training`, so that flag's abbreviations keep working). Without the flag nothing here reads a set
  differently than before. With it:
  - `postboard` must be a boolean (the trainer's field), and every registered and selected deck a string label
    with two lists of card ids; anything else counts as a malformed registration;
  - a game one's `selected` decks must equal its `registered` decks whole (label, mainboard, sideboard and any other
    field), whether or not the set has any post-board game; a difference fails `ordinary_starts_game_one`;
  - a post-board game's decks are read from `registered` (its selected 60 is not a deck the board plays), and the
    receipt gains a `postboard` block;
  - the exception is recorded only for a set with no reset start and no malformed registration, in which every
    post-board game's `selected` lists hold exactly its registered 75 under the registered label on each seat and
    no game one differs from its registration. The board plays game one only, so the check itself stays false.
- **Starting player:** the board assigns it (`host_assigned`) and swaps seats within each pair; training uses both
  starting seats and the learner both plays first and second.
- **Limits:** training `max_physical_decisions` and `max_policy_steps` equal the board's `max_decisions` and
  `max_steps` (the board's per-seat caps are recorded beside).
- **Decks:** each board pool deck, as the board revision materializes it (`data/runtime_decks_v1.json`: card ids
  and names), equals at least one training label's mainboard by card id and by name (names from
  `data/cards_v1.json` at each side's revision), so native ids and cards agree. Training-only decks are listed
  (W5: Terror).

  runtime_parity.py --training-config CFG.json [...] --board-run RUN_DIR --repo MTG_KERNEL_REPO
                    [--training-revision REV] [--allow-london-training REASON]
                    [--postboard-exception REASON] [--out RECEIPT.json]

`--board-run` is a Spellbench run directory on the board (manifest.json and config.json; for v2, Phase A's run).
`--repo` is an mtg-kernel checkout holding both revisions; the board revision is the manifest's
`engine.source_revision`.

**Cube segments** (Cube M2 T12; collab M2-DESIGN section 5 T12). A Cube chain has no board run: its segment is
dealt by the T11 dealer (`tools/cube_v1/deal.py`) from a pinned pool and constants, so the segment is compared with
its pins and with the dealer's own replay instead of a board. `--cube-pins` selects this mode; the Pauper flags
(`--board-run`, `--repo`, `--allow-london-training`, `--postboard-exception`) are refused in it, and without it
nothing above changes.

  runtime_parity.py --training-config SEGMENT.json [...] --cube-pins PINS.json --cube-pool POOL.json
                    --cube-constants CONSTANTS.json --cube-base BASE.json [--out RECEIPT.json]

The pins (`w5-cube-segment-pins/v1`) name the SHA-256 of the dealer, pool, constants and base, the pool's
`kernel_carddb_hash` and recorded inputs (cube list, gaps, id export, fence), the segment (`namespace`, `run`,
`update_start`, `update_end`) and the episode opt-ins every dealt episode carries (`deck_format: "limited40-v1"`,
T1; `cube_flat_action_contract: true`, T4; `flat_v9: true`, T6). Every check must hold:

- **Identities:** the dealer, pool, constants and base hash to their pins, and the pool's own carddb hash and
  input hashes equal the pinned ones.
- **Decks:** every registered and selected deck holds exactly `deck_size` cards of the pinned pool (so no fenced
  card), an empty sideboard, `selected` equals `registered`, no game is post-board, and the two decks of a game
  share no nonbasic card.
- **Episode opt-ins:** every episode carries exactly the pinned opt-ins.
- **Run fields:** every segment config equals the base outside `iterations`, `output_directory` and
  `initial_source`. The model source retains the base import hash and transfer settings; later segments may
  supply a pinned checkpoint. Update ranges, checkpoint digests, output paths and model sources are recorded.
- **Schedule:** the segment's iterations, in order across the configs, equal the dealer's replay of the pinned
  segment from the supplied pool, constants and base, stamped with the opt-ins (`cube_segment_config`): episode ids,
  seeds, seats, decks, limits and opponents. The first difference is recorded.

The receipt (`w5-runtime-parity-cube/v1`) also records the pins verbatim. `runtime_receipt.py` binds a passing
segment to the signed M3 Stage 1 identities.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

SCHEMA = "w5-runtime-parity/v1"
BRIDGE_FILES = ("mtg-kernel/src/agent_bridge_v1.rs", "mtg-kernel/src/agent_bridge_flat_v4.rs")
RULES_CALL = re.compile(r"\bset_runtime_rules_v1\s*\(")
RAW_STRING = re.compile(r'[bc]?r(#*)"')
OPENING_RULES = {"london-v1": "london"}  # a training `opening` protocol -> the board mulligan rule it plays
MULLIGAN_CHECKS = ("mulligans_off_on_board", "mulligans_off_in_training")
POSTBOARD_CHECK = "ordinary_starts_game_one"
CUBE_SCHEMA = "w5-runtime-parity-cube/v1"
CUBE_PINS_SCHEMA = "w5-cube-segment-pins/v1"
CUBE_DEALER = Path(__file__).resolve().parents[1] / "cube_v1" / "deal.py"
CUBE_SEGMENT_KEYS = ("namespace", "run", "update_start", "update_end")
CUBE_OPT_INS = {"deck_format": "limited40-v1", "cube_flat_action_contract": True, "flat_v9": True}
CUBE_PER_SEGMENT_KEYS = ("output_directory", "initial_source")  # set per segment by the chain; recorded
POOL_INPUTS = ("cube_list", "gaps", "id_export", "fence")


class ParityError(Exception):
    pass


def git_show(repo: Path, revision: str, path: str) -> bytes:
    out = subprocess.run(["git", "-C", str(repo), "show", f"{revision}:{path}"], capture_output=True)
    if out.returncode != 0:
        raise ParityError(f"git show {revision}:{path} failed: {out.stderr.decode(errors='replace').strip()}")
    return out.stdout


def git_rev(repo: Path, revision: str) -> str:
    out = subprocess.run(["git", "-C", str(repo), "rev-parse", "--verify", f"{revision}^{{commit}}"],
                         capture_output=True, text=True)
    if out.returncode != 0:
        raise ParityError(f"unknown revision {revision}")
    return out.stdout.strip()


def episodes(config: dict):
    for item in config["iterations"]:
        for entry in item["episodes"]:
            yield entry["episode"] if "episode" in entry else entry


def deck_key(ids, card_names: list[str]) -> Counter:
    """A mainboard as a multiset of (native card id, card name)."""
    return Counter((i, card_names[i]) for i in ids)


def typed_deck(deck) -> bool:
    """A registration as the trainer reads one: a string label and two lists of card ids (ints in [0, 65535]; a
    bool is not a card id). Judged only under `--postboard-exception`, before any multiset is compared."""
    if not isinstance(deck, dict) or deck.keys() != {"label", "mainboard", "sideboard"}:
        return False
    return isinstance(deck["label"], str) and all(
        isinstance(deck.get(zone), list) and all(type(card) is int and 0 <= card <= 65535 for card in deck[zone])
        for zone in ("mainboard", "sideboard"))


def same_json(a, b) -> bool:
    """Equality of two JSON values as JSON: Python's own equality takes true for 1 and 1 for 1.0, at any depth."""
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def training_side(configs: list[dict], card_names: list[str], postboard_flag: bool = False) -> dict:
    """Mulligan profile, rules, starts, limits and decks of every training episode. With `postboard_flag` (the
    caller passed `--postboard-exception`) a post-board game's decks are its registered ones and the side gains
    a `postboard` block; without it every set is read exactly as before."""
    profiles, rules, starts, limits, learner_starts = Counter(), Counter(), Counter(), Counter(), Counter()
    mode_mix = Counter()
    resets = postboard = registered_differs = malformed = 0
    postboard_conserving = postboard_seats = stray = 0
    decks: dict[str, Counter] = {}
    for config in configs:
        for ep in episodes(config):
            opening, modes = ep.get("opening"), ep.get("mulligan_modes")
            if opening is None and modes is None:
                profiles["none"] += 1
            else:
                # An opening plays as the board's rule only when the learner seat's mulligans are learned (the
                # trainer's own rule); the seat modes are recorded, so a London set that nobody mulligans is never
                # taken for the board's London rule.
                learned = isinstance(modes, list) and len(modes) == 2 and type(ep["learner_seat"]) is int \
                    and ep["learner_seat"] in (0, 1) \
                    and modes[ep["learner_seat"]] == "learned"
                profiles[f"opening={opening}" if learned else f"opening={opening};learner-mode-not-learned"] += 1
                mode_mix["/".join(map(str, modes)) if isinstance(modes, list) else repr(modes)] += 1
            rules["default" if ep.get("runtime_rules") is None else str(ep["runtime_rules"])] += 1
            starts[ep["starting_player"]] += 1
            learner_starts["first" if ep["learner_seat"] == ep["starting_player"] else "second"] += 1
            limits[(ep["max_physical_decisions"], ep["max_policy_steps"])] += 1
            resets += ep.get("reset") is not None
            postboard += bool(ep.get("postboard"))
            malformed += not (len(ep["registered"]) == len(ep["selected"]) == 2 and all(
                len(d["mainboard"]) == 60 and len(d.get("sideboard", [])) <= 15
                for d in ep["registered"] + ep["selected"]))
            for registered, selected in zip(ep["registered"], ep["selected"]):
                if postboard_flag:  # under the flag a deck is compared whole, the sideboard included
                    registered_differs += not same_json(registered, selected)
                else:
                    registered_differs += (registered["label"], registered["mainboard"]) != (
                        selected["label"], selected["mainboard"])
            if postboard_flag and type(ep.get("postboard")) is not bool:
                malformed += 1  # the trainer's field is a bool: "false", 1 or a missing key is not a game it plays
            if postboard_flag and not all(typed_deck(deck) for deck in ep["registered"] + ep["selected"]):
                malformed += 1  # a string of 15 characters has length 15 and a multiset, and is not a sideboard
            exposed = postboard_flag and ep.get("postboard") is True
            if exposed:
                # A post-board game: each seat's selected 60 and 15 must hold exactly its registered 75.
                postboard_seats += sum(not same_json(registered, selected)
                                       for registered, selected in zip(ep["registered"], ep["selected"]))
                postboard_conserving += all(
                    registered["label"] == selected["label"]
                    and len(selected["mainboard"]) == 60 and len(selected.get("sideboard", [])) == 15
                    and Counter(registered["mainboard"]) + Counter(registered.get("sideboard", []))
                    == Counter(selected["mainboard"]) + Counter(selected.get("sideboard", []))
                    for registered, selected in zip(ep["registered"], ep["selected"]))
            elif postboard_flag:
                # A game one whose selected decks are not its registration, in any field (a changed sideboard alone
                # is invisible to the counter above).
                stray += not same_json(ep["registered"], ep["selected"])
            # Under the flag, board decks are compared with the registered 60 of a post-board game.
            for deck in (ep["registered"] if exposed else ep["selected"]):
                named = deck_key(deck["mainboard"], card_names)
                if deck["label"] in decks and decks[deck["label"]] != named:
                    raise ParityError(f"training deck {deck['label']} has two different mainboards")
                decks[deck["label"]] = named
    side = {"mulligan_profiles": dict(profiles), "runtime_rules": dict(rules),
            "starting_players": {str(k): v for k, v in sorted(starts.items())},
            "learner_plays": dict(learner_starts), "malformed_registrations": malformed,
            "limits": [{"max_physical_decisions": a, "max_policy_steps": b, "episodes": n}
                       for (a, b), n in sorted(limits.items())],
            "reset_episodes": resets, "postboard_episodes": postboard,
            "selected_differs_from_registered": registered_differs, "decks": decks}
    if mode_mix:  # only a set with an opening or modes adds this key, so a keep-seven receipt is unchanged
        side["mulligan_modes"] = dict(sorted(mode_mix.items()))
    if postboard_flag and (postboard or stray):  # only under the flag, and only a set that departs from game one
        side["postboard"] = {"episodes": postboard, "conserving_episodes": postboard_conserving,
                             "seats_changed": postboard_seats, "game_one_episodes_with_changed_decks": stray}
    return side


def board_decks(runtime_decks: dict, pool: list[str], card_names: list[str]) -> dict[str, Counter]:
    by_id = {deck["id"]: deck for deck in runtime_decks["decks"]}
    out = {}
    for deck_id in pool:
        if deck_id not in by_id:
            raise ParityError(f"board deck {deck_id} is not in the board engine's runtime decks")
        rows = by_id[deck_id]["materialized_mainboard"]
        for row in rows:
            if card_names[row["card_id"]] != row["name"]:
                raise ParityError(f"board card id {row['card_id']} is not {row['name']} at the board revision")
        out[deck_id] = Counter((row["card_id"], row["name"]) for row in rows)
    return out


def char_literal_end(source: str, i: int) -> int | None:
    """The index after the char literal opening at source[i] == "'", or None (a lifetime or label)."""
    j = i + 1
    if j >= len(source):
        return None
    if source[j] == "\\":
        kind = source[j + 1:j + 2]
        if kind == "x":
            j += 4
        elif kind == "u":
            close = source.find("}", j)
            if close < 0:
                return None
            j = close + 1
        else:
            j += 2
    else:
        j += 1
    return j + 1 if source[j:j + 1] == "'" else None


def strip_rust(source: str) -> str:
    """Rust source without comments (nested block comments included), string, raw-string and char literals."""
    out, i, n = [], 0, len(source)
    while i < n:
        two = source[i:i + 2]
        if two == "//":
            end = source.find("\n", i)
            i = n if end < 0 else end
        elif two == "/*":
            depth, i = 1, i + 2
            while i < n and depth:
                if source[i:i + 2] == "/*":
                    depth, i = depth + 1, i + 2
                elif source[i:i + 2] == "*/":
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
        elif source[i] in "rbc" and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_")) \
                and RAW_STRING.match(source, i):
            raw = RAW_STRING.match(source, i)
            hashes = raw.group(1)
            end = source.find('"' + hashes, raw.end())
            i = n if end < 0 else end + 1 + len(hashes)
        elif source[i] == '"':
            i += 1
            while i < n and source[i] != '"':
                i += 2 if source[i] == "\\" else 1
            i += 1
        elif source[i] == "'" and char_literal_end(source, i) is not None:
            i = char_literal_end(source, i)  # 'x', '\'', '\x41', '\u{1F600}' (b'..' too); a lifetime has no close
        else:
            out.append(source[i])
            i += 1
            continue
        out.append(" ")
    return "".join(out)


def bridge_rules(sources: list[str]) -> dict:
    """The board bridge's runtime-rules facts at its revision (static: calls in code, not comments or strings)."""
    return {"calls_set_runtime_rules": any(RULES_CALL.search(strip_rust(source)) for source in sources)}


def check_reason(reason) -> str | None:
    """The stripped `--allow-london-training` reason; None when the flag is absent; refuses an empty one."""
    if reason is None:
        return None
    if not isinstance(reason, str) or not reason.strip():
        raise ParityError("--allow-london-training needs a non-empty reason")
    return reason.strip()


def mulligan_rule_of(profiles) -> str:
    """The one board mulligan rule the training profiles play: `none`, `london`, `mixed` (those two together) or
    `unknown` (an opening or mode set the board has no rule for)."""
    rules = set()
    for key in profiles:
        if key == "none":
            rules.add("none")
        elif key.startswith("opening=") and key[len("opening="):] in OPENING_RULES:
            rules.add(OPENING_RULES[key[len("opening="):]])
        else:
            return "unknown"
    return rules.pop() if len(rules) == 1 else "mixed"


def mulligan_parity(training: dict, board_rule, supported: dict, reason: str | None) -> tuple[dict, dict | None]:
    """The two mulligan checks and, only when the training set carries an opening, the receipt block recording
    them (None otherwise, so a keep-seven receipt is unchanged). The block holds the exception when the flag turns
    a failing check into a recorded one."""
    profiles = training["mulligan_profiles"]
    training_rule = mulligan_rule_of(profiles)
    board_supported = board_rule in supported["mulligan"]
    equal = training_rule in ("none", "london") and training_rule == board_rule
    checks = {"mulligans_off_on_board": board_supported and (board_rule == "none" or equal),
              "mulligans_off_in_training": training_rule == "none" or equal}
    if set(profiles) == {"none"}:
        return checks, None
    failing = [name for name in MULLIGAN_CHECKS if not checks[name]]
    exception = None
    if reason is not None and failing and board_supported and training_rule in ("london", "mixed"):
        exception = {"flag": "--allow-london-training", "reason": reason, "excepted_checks": failing,
                     "training_openings": sorted(k[len("opening="):] if k != "none" else k for k in profiles),
                     "board_rule": board_rule}
    return checks, {"board_rule": board_rule, "board_rule_supported": board_supported,
                    "training_rule": training_rule, "rules_equal": equal, "exception": exception}


def check_postboard_reason(reason) -> str | None:
    """The stripped `--postboard-exception` reason; None when the flag is absent; refuses an empty one."""
    if reason is None:
        return None
    if not isinstance(reason, str) or not reason.strip():
        raise ParityError("--postboard-exception needs a non-empty reason")
    return reason.strip()


def postboard_parity(training: dict, reason: str | None) -> dict | None:
    """The receipt block of a training set with post-board games read under the flag (None otherwise, so every
    other receipt is unchanged). The exception is recorded only when the post-board games are the set's only
    departure from ordinary starts: no reset, no malformed registration, every post-board game conserving its
    registered 75 and no game one with changed decks."""
    block = training.get("postboard")
    if block is None or reason is None:
        return None
    covered = training["reset_episodes"] == 0 and training["malformed_registrations"] == 0 \
        and block["conserving_episodes"] == block["episodes"] and block["game_one_episodes_with_changed_decks"] == 0
    exception = None
    if covered:
        exception = {"flag": "--postboard-exception", "reason": reason, "excepted_checks": [POSTBOARD_CHECK]}
    return {**block, "covered_by_the_flag": covered, "exception": exception}


def passes(result: dict) -> bool:
    """Every check holds, except those a recorded exception covers."""
    excepted = list(((result.get("mulligan") or {}).get("exception") or {}).get("excepted_checks", []))
    excepted += ((result.get("postboard") or {}).get("exception") or {}).get("excepted_checks", [])
    return all(v for k, v in result["checks"].items() if k not in excepted)


def compare(training: dict, board_manifest: dict, board_config: dict, board_pool_decks: dict, bridge: dict,
            allow_london_training: str | None = None, allow_postboard_training: str | None = None) -> dict:
    reason = check_reason(allow_london_training)
    postboard_block = postboard_parity(training, check_postboard_reason(allow_postboard_training))
    rules = board_manifest["information_rules"]["rules"]
    supported = board_manifest["engine_profile"]["rules_supported"]
    mulligan_checks, mulligan_block = mulligan_parity(training, rules["mulligan"], supported, reason)
    board_limits = board_config.get("limits") or board_manifest.get("tournament", {}).get("limits") or {}
    snapshot_id = board_manifest["engine"].get("rules_snapshot_id", "")
    board_neutral = ":neutral-" in snapshot_id
    checks = {
        **mulligan_checks,
        "training_rules_profile_is_default": set(training["runtime_rules"]) == {"default"},
        "board_rules_profile_is_default": not bridge["calls_set_runtime_rules"],
        "neutral_choices_equal": not board_neutral,  # training sessions never enable them
        "ordinary_starts_game_one": training["reset_episodes"] == 0 and training["postboard_episodes"] == 0
        and training["selected_differs_from_registered"] == 0 and training["malformed_registrations"] == 0,
        "starting_player_assigned_both_seats": rules["starting_player"] == "host_assigned"
        and set(training["starting_players"]) == {"0", "1"} and set(training["learner_plays"]) == {"first", "second"},
        "limits_equal": [(x["max_physical_decisions"], x["max_policy_steps"]) for x in training["limits"]]
        == [(board_limits.get("max_decisions"), board_limits.get("max_steps"))],
    }
    matches, unmatched_board = {}, []
    for deck_id, cards in board_pool_decks.items():
        labels = sorted(label for label, named in training["decks"].items() if named == cards)
        if labels:
            matches[deck_id] = labels
        else:
            unmatched_board.append(deck_id)
    checks["every_board_deck_equals_a_training_deck"] = not unmatched_board
    matched = {label for labels in matches.values() for label in labels}
    result = {"checks": checks, "deck_matches": matches, "unmatched_board_decks": unmatched_board,
              "training_only_decks": sorted(set(training["decks"]) - matched),
              "recorded": {"board_limits": board_limits, "training_limits": training["limits"],
                           "board_rules": {k: rules.get(k) for k in ("mulligan", "starting_player", "starting_seat",
                                                                     "extensions")},
                           "board_rules_supported": supported, "board_engine": board_manifest["engine"],
                           "board_neutral_choices": board_neutral,
                           "board_engine_defaults": board_manifest["information_rules"].get("engine_defaults")}}
    if mulligan_block is not None:  # only a training set with an opening adds these keys
        result["mulligan"] = mulligan_block
    if postboard_block is not None:  # only a training set with post-board games adds this key
        result["postboard"] = postboard_block
    exceptions = [block["exception"] for block in (mulligan_block, postboard_block)
                  if block is not None and block["exception"] is not None]
    if exceptions and passes(result):
        result["parity"] = "holds only with a recorded exception: " + "; ".join(
            ", ".join(exception["excepted_checks"]) + f" ({exception['flag']}: {exception['reason']})"
            for exception in exceptions)
    return result


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


# ---- Cube segments (T12) -------------------------------------------------------------------------------------

CUBE_RUNTIME_FIELDS = (
    "opening", "mulligan_modes", "runtime_rules", "priority_windows",
    "max_physical_decisions", "max_policy_steps", "max_stack_objects", "flat_v9",
)
STAMPED_EPISODE_KEYS = frozenset(CUBE_OPT_INS) | {"max_stack_objects", "priority_windows"}  # seat-independent fields the pins may stamp


def load_dealer():
    """The T11 dealer (`tools/cube_v1/deal.py`) of this checkout, imported by path."""
    spec = importlib.util.spec_from_file_location("cube_v1_deal_for_parity", CUBE_DEALER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def is_sha256(value) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(c in "0123456789abcdef" for c in value)


def read_cube_json(raw: bytes):
    def unique_pairs(pairs):
        fields = {}
        for key, value in pairs:
            if key in fields:
                raise ParityError(f"duplicate JSON key {key!r}")
            fields[key] = value
        return fields

    def reject_constant(value):
        raise ParityError(f"non-finite JSON number {value!r}")

    return json.loads(raw, object_pairs_hook=unique_pairs, parse_constant=reject_constant)


def check_cube_pins(pins) -> dict:
    """The pins as `w5-cube-segment-pins/v1` declares them; refuses anything else."""
    if not isinstance(pins, dict) or pins.get("schema") != CUBE_PINS_SCHEMA:
        raise ParityError(f"the cube pins are not {CUBE_PINS_SCHEMA}")
    for key in ("dealer", "pool", "constants", "base"):
        if not isinstance(pins.get(key), dict) or not is_sha256(pins[key].get("sha256")):
            raise ParityError(f"the cube pins lack a {key}.sha256")
    pool = pins["pool"]
    if not isinstance(pool.get("kernel_carddb_hash"), str) or not pool["kernel_carddb_hash"]:
        raise ParityError("the cube pins lack pool.kernel_carddb_hash")
    inputs = pool.get("input_sha256")
    if not isinstance(inputs, dict) or set(inputs) != set(POOL_INPUTS) or not all(map(is_sha256, inputs.values())):
        raise ParityError(f"the cube pins' pool.input_sha256 must hold exactly {list(POOL_INPUTS)}")
    segment = pins.get("segment")
    if not isinstance(segment, dict) or set(segment) != set(CUBE_SEGMENT_KEYS) \
            or not all(isinstance(segment[k], str) and segment[k] for k in ("namespace", "run")) \
            or not all(type(segment[k]) is int for k in ("update_start", "update_end")) \
            or not 0 <= segment["update_start"] < segment["update_end"]:
        raise ParityError(f"the cube pins' segment must hold {list(CUBE_SEGMENT_KEYS)} with 0 <= start < end")
    episode = pins.get("episode")
    if not isinstance(episode, dict) or not all(k in episode and same_json(episode[k], v) for k, v in CUBE_OPT_INS.items()):
        raise ParityError(f"the cube pins' episode must declare {CUBE_OPT_INS}")
    if set(episode) - STAMPED_EPISODE_KEYS:
        raise ParityError(f"the cube pins' episode may stamp only {sorted(STAMPED_EPISODE_KEYS)}")
    if "max_stack_objects" in episode:
        cap = episode["max_stack_objects"]
        if type(cap) is not int or not 1 <= cap <= 0xFFFFFFFF:
            raise ParityError("max_stack_objects must be a positive u32")
    return pins


def cube_segment_config(dealer, pool_doc: dict, constants_doc: dict, base_doc: dict, pins: dict) -> dict:
    """The segment the pins declare: the dealer's schedule for the pinned segment on the base, every episode
    stamped with the pinned episode fields. The chain sets `output_directory` and `initial_source` afterwards."""
    segment = pins["segment"]
    config = dealer.build_schedule(pool_doc, constants_doc, segment["namespace"], segment["run"],
                                   segment["update_start"], segment["update_end"], base_config=base_doc)
    for item in config["iterations"]:
        for entry in item["episodes"]:
            entry["episode"].update(json.loads(json.dumps(pins["episode"])))
    return config


def cube_decks(configs: list[dict], pool_doc: dict, deck_size: int) -> dict:
    """Deck identity of every training episode against the pinned pool and deck size."""
    basics = {card["card_id"] for card in pool_doc["basics"]}
    pool_ids = basics | {card["card_id"] for key in ("spells", "nonbasic_lands") for card in pool_doc[key]}
    count, labels, violations = 0, set(), []
    for config in configs:
        for ep in episodes(config):
            count += 1
            problems = []
            if ep.get("postboard") is not False:
                problems.append("not a game one (postboard is not false)")
            registered, selected = ep.get("registered"), ep.get("selected")
            if not all(isinstance(side, list) and len(side) == 2 and all(map(typed_deck, side))
                       for side in (registered, selected)):
                violations.append({"episode": ep.get("id"), "problems": problems + ["malformed registration"]})
                continue
            if not same_json(registered, selected):
                problems.append("selected differs from registered")
            for seat, deck in enumerate(registered):
                labels.add(deck["label"])
                if len(deck["mainboard"]) != deck_size:
                    problems.append(f"seat {seat} holds {len(deck['mainboard'])} cards, not {deck_size}")
                if deck["sideboard"]:
                    problems.append(f"seat {seat} has a sideboard")
                outside = sorted(set(deck["mainboard"]) - pool_ids)
                if outside:
                    problems.append(f"seat {seat} holds cards outside the pinned pool: {outside[:5]}")
                twice = sorted(i for i, n in Counter(deck["mainboard"]).items() if n > 1 and i not in basics)
                if twice:
                    problems.append(f"seat {seat} holds a nonbasic card twice: {twice[:5]}")
            shared = sorted((set(registered[0]["mainboard"]) & set(registered[1]["mainboard"])) - basics)
            if shared:
                problems.append(f"nonbasic cards in both decks: {shared[:5]}")
            if problems:
                violations.append({"episode": ep.get("id"), "problems": problems})
    return {"episodes": count, "deck_labels": len(labels), "violating_episodes": len(violations),
            "violations": violations[:10]}


def first_schedule_difference(actual: list, expected: list) -> dict | None:
    """Where the segment's iterations first depart from the dealer's replay (None when equal)."""
    if len(actual) != len(expected):
        return {"iterations": len(actual), "expected_iterations": len(expected)}
    for i, (got, want) in enumerate(zip(actual, expected)):
        if same_json(got, want):
            continue
        got_eps = got.get("episodes") if isinstance(got, dict) else None
        if not isinstance(got_eps, list) or len(got_eps) != len(want["episodes"]):
            return {"iteration": i, "difference": "iteration shape"}
        if not same_json({k: v for k, v in got.items() if k != "episodes"},
                         {k: v for k, v in want.items() if k != "episodes"}):
            return {"iteration": i, "difference": "iteration metadata"}
        for slot, (got_ep, want_ep) in enumerate(zip(got_eps, want["episodes"])):
            if same_json(got_ep, want_ep):
                continue
            fields = ["entry"] if not isinstance(got_ep, dict) else sorted(
                k for k in set(got_ep) | set(want_ep) if k != "episode" and not same_json(got_ep.get(k), want_ep.get(k)))
            got_inner = got_ep.get("episode") if isinstance(got_ep, dict) else None
            if isinstance(got_inner, dict):
                want_inner = want_ep["episode"]
                fields += sorted(f"episode.{k}" for k in set(got_inner) | set(want_inner)
                                 if k not in got_inner or k not in want_inner
                                 or not same_json(got_inner[k], want_inner[k]))
            return {"iteration": i, "slot": slot, "expected_id": want_ep["episode"]["id"], "fields": fields}
    return None


def initial_model_identity(source):
    if not isinstance(source, dict) or not isinstance(source.get("play_import"), dict):
        return None
    play_import = source["play_import"]
    if not is_sha256(play_import.get("sha256")) or not valid_pin_path(play_import):
        return None
    # A chain can stage the same import at a different path. Its identity
    # and feature transfer stay fixed while the trainer advances checkpoints.
    return {
        **{k: v for k, v in source.items() if k not in ("checkpoint", "play_import")},
        "play_import": {k: v for k, v in play_import.items() if k != "path"},
    }


def valid_pin_path(pin: dict) -> bool:
    path = pin.get("path")
    return isinstance(path, str) and bool(path.strip())


def checkpoint_sha256(source: dict | None) -> str | None:
    checkpoint = source.get("checkpoint") if isinstance(source, dict) else None
    digest = checkpoint.get("sha256") if isinstance(checkpoint, dict) and valid_pin_path(checkpoint) else None
    return digest if is_sha256(digest) else None


def config_segments(configs: list[dict], start: int) -> list[dict]:
    """Bind each checkpoint to the absolute interval executed by its config."""
    segments = []
    for config in configs:
        end = start + len(config["iterations"])
        segments.append({"update_start": start, "update_end": end,
                         "checkpoint_sha256": checkpoint_sha256(config.get("initial_source"))})
        start = end
    return segments


def cube_segment_structure_matches(configs: list[dict], base: dict, start: int) -> bool:
    expected = initial_model_identity(base.get("initial_source"))
    if expected is None:
        return False
    locations = set()
    for index, config in enumerate(configs):
        iterations = config.get("iterations")
        if not isinstance(iterations, list) or not 1 <= len(iterations) <= 4096:
            return False
        location = config.get("output_directory")
        if not isinstance(location, str) or not location:
            return False
        canonical_location = os.path.normcase(os.path.abspath(location))
        if canonical_location in locations:
            return False
        locations.add(canonical_location)
        source = config.get("initial_source")
        if not same_json(initial_model_identity(source), expected):
            return False
        checkpoint = source.get("checkpoint")
        digest = checkpoint_sha256(source)
        if index == 0 and start == 0:
            base_checkpoint = base["initial_source"].get("checkpoint")
            if base_checkpoint is None:
                if checkpoint is not None:
                    return False
            elif digest is None or digest != checkpoint_sha256(base["initial_source"]):
                return False
        elif digest is None:
            return False
    return True


def cube_runtime_profiles(configs: list[dict]) -> list[dict]:
    profiles = {}
    for config in configs:
        for episode in episodes(config):
            profile = {key: episode.get(key) for key in CUBE_RUNTIME_FIELDS}
            profiles[json.dumps(profile, sort_keys=True)] = profile
    return list(profiles.values())


def run_fields(config: dict) -> dict:
    return {k: v for k, v in config.items() if k != "iterations" and k not in CUBE_PER_SEGMENT_KEYS}


def cube_compare(configs: list[dict], pins: dict, pool_doc: dict, constants_doc: dict, base_doc: dict,
                 hashes: dict, dealer) -> dict:
    """The cube segment checks (module docstring); `hashes` holds the SHA-256 of the dealer, pool, constants and
    base bytes as supplied."""
    try:
        constants = dealer.validate_constants(constants_doc)
        dealer.validate_pool(pool_doc)
    except ValueError as exc:
        raise ParityError(f"the dealer refuses the supplied pool or constants: {exc}") from exc
    if not isinstance(base_doc, dict):
        raise ParityError("the cube base must be a JSON object")
    pool_pin = pins["pool"]
    update_start = pins["segment"]["update_start"]
    update_count = pins["segment"]["update_end"] - update_start
    games_per_update = 2 * constants["pairs_per_update"]
    actual = [item for config in configs for item in config["iterations"]]
    if len(actual) != update_count:
        difference = {"iterations": len(actual), "expected_iterations": update_count}
    else:
        difference = next(
            ({"iteration": i, "difference": "iteration shape"} for i, item in enumerate(actual)
             if not isinstance(item, dict) or not isinstance(item.get("episodes"), list)
             or len(item["episodes"]) != games_per_update),
            None,
        )
        if difference is None:
            try:
                expected = cube_segment_config(dealer, pool_doc, constants_doc, base_doc, pins)["iterations"]
                difference = first_schedule_difference(actual, expected)
            except ValueError as exc:
                difference = {"dealer_refused": str(exc)}
    decks = cube_decks(configs, pool_doc, constants["deck_size"])
    checks = {
        "dealer_is_pinned": hashes["dealer"] == pins["dealer"]["sha256"],
        "pool_is_pinned": hashes["pool"] == pool_pin["sha256"]
        and pool_doc.get("kernel_carddb_hash") == pool_pin["kernel_carddb_hash"]
        and same_json(pool_doc.get("input_sha256"), pool_pin["input_sha256"]),
        "constants_are_pinned": hashes["constants"] == pins["constants"]["sha256"],
        "base_is_pinned": hashes["base"] == pins["base"]["sha256"],
        "decks_are_dealt_cube_decks": decks["violating_episodes"] == 0 and decks["episodes"] > 0,
        "episodes_carry_the_pinned_opt_ins": all(all(k in ep and same_json(ep[k], v) for k, v in pins["episode"].items())
                                                 for c in configs for ep in episodes(c)),
        "run_fields_equal_the_base": all(same_json(run_fields(c), run_fields(base_doc)) for c in configs)
        and cube_segment_structure_matches(configs, base_doc, pins["segment"]["update_start"]),
        "schedule_equals_the_dealer": difference is None,
    }
    return {"checks": checks, "decks": decks,
            "schedule": {"segment": pins["segment"], "iterations": update_count,
                         "episodes": update_count * games_per_update,
                         "first_difference": difference,
                         "config_segments": config_segments(configs, update_start)},
            "per_segment_fields": [{k: c.get(k) for k in CUBE_PER_SEGMENT_KEYS} for c in configs],
            "episode_runtime_profiles": cube_runtime_profiles(configs),
            "pins": pins}


def cube_main(args, parser) -> int:
    pauper = [flag for flag, value in (("--board-run", args.board_run), ("--repo", args.repo),
                                       ("--allow-london-training", args.allow_london_training),
                                       ("--postboard-exception", args.postboard_exception)) if value is not None]
    if args.training_revision != "HEAD":
        pauper.append("--training-revision")
    if pauper:
        parser.error(f"{', '.join(pauper)} not allowed with --cube-pins")
    missing = [flag for flag, value in (("--cube-pool", args.cube_pool), ("--cube-constants", args.cube_constants),
                                        ("--cube-base", args.cube_base)) if value is None]
    if missing:
        parser.error(f"--cube-pins requires {', '.join(missing)}")
    try:
        raw_configs = [p.read_bytes() for p in args.training_config]
        configs = [read_cube_json(raw) for raw in raw_configs]
        raw = {name: path.read_bytes() for name, path in (("pins", args.cube_pins), ("pool", args.cube_pool),
                                                          ("constants", args.cube_constants), ("base", args.cube_base),
                                                          ("dealer", CUBE_DEALER))}
        docs = {name: read_cube_json(data) for name, data in raw.items() if name != "dealer"}
        pins = check_cube_pins(docs["pins"])
        hashes = {name: sha256(data) for name, data in raw.items()}
        result = cube_compare(configs, pins, docs["pool"], docs["constants"], docs["base"], hashes, load_dealer())
    except (OSError, ParityError, KeyError, IndexError, TypeError, AttributeError, ValueError) as exc:
        print(f"error: {exc!r}", file=sys.stderr)
        return 1
    receipt = {"schema": CUBE_SCHEMA, "pass": all(result["checks"].values()), **result,
               "inputs": {"training_configs": [{"path": str(p), "sha256": sha256(data)}
                                               for p, data in zip(args.training_config, raw_configs)],
                          "pins_sha256": hashes["pins"], "pool_sha256": hashes["pool"],
                          "constants_sha256": hashes["constants"], "base_sha256": hashes["base"],
                          "dealer_sha256": hashes["dealer"]}}
    text = json.dumps(receipt, indent=2) + "\n"
    if args.out:
        args.out.write_text(text, encoding="utf-8", newline="\n")
    print(text, end="")
    return 0 if receipt["pass"] else 1


def main(argv=None) -> int:
    argv = sys.argv[1:] if argv is None else list(argv)
    cube = any(arg == "--cube-pins" or arg.startswith("--cube-pins=") for arg in argv)
    description = __doc__ if cube else __doc__.split("\n\n**Cube segments**", 1)[0]
    parser = argparse.ArgumentParser(description=description, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--training-config", type=Path, action="append", required=True)
    parser.add_argument("--board-run", type=Path, required=not cube)
    parser.add_argument("--repo", type=Path, required=not cube)
    parser.add_argument("--training-revision", default="HEAD")
    parser.add_argument("--allow-london-training", metavar="REASON", default=None,
                        help="record a London-opening training set as an exception to the board's mulligan rule "
                             "(non-empty reason, kept in the receipt)")
    parser.add_argument("--postboard-exception", metavar="REASON", default=None,
                        help="record a training set with post-board games (the declared postboard_exposure) as an "
                             "exception to ordinary starts (non-empty reason, kept in the receipt)")
    parser.add_argument("--out", type=Path)
    # The Cube flags stay out of the usage line, so every Pauper message keeps its bytes; the docstring documents them.
    parser.add_argument("--cube-pins", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--cube-pool", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--cube-constants", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--cube-base", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.cube_pins is not None:
        return cube_main(args, parser)
    if any(value is not None for value in (args.cube_pool, args.cube_constants, args.cube_base)):
        parser.error("--cube-pool, --cube-constants and --cube-base need --cube-pins")
    try:
        reason = check_reason(args.allow_london_training)
        postboard_reason = check_postboard_reason(args.postboard_exception)
        raw_configs = [p.read_bytes() for p in args.training_config]
        configs = [read_cube_json(raw) for raw in raw_configs]
        manifest_raw = (args.board_run / "manifest.json").read_bytes()
        config_raw = (args.board_run / "config.json").read_bytes()
        manifest, board_config = json.loads(manifest_raw), json.loads(config_raw)
        board_rev = git_rev(args.repo, manifest["engine"]["source_revision"])
        training_rev = git_rev(args.repo, args.training_revision)
        cards_raw = git_show(args.repo, training_rev, "data/cards_v1.json")
        card_names = [card["name"] for card in json.loads(cards_raw)["cards"]]
        board_cards_raw = git_show(args.repo, board_rev, "data/cards_v1.json")
        board_card_names = [card["name"] for card in json.loads(board_cards_raw)["cards"]]
        decks_raw = git_show(args.repo, board_rev, "data/runtime_decks_v1.json")
        bridge_raw = {}
        for path in BRIDGE_FILES:
            try:
                bridge_raw[path] = git_show(args.repo, board_rev, path)
            except ParityError:
                pass  # a revision without the FlatV4 lockstep file
        if BRIDGE_FILES[0] not in bridge_raw:
            raise ParityError(f"{BRIDGE_FILES[0]} is missing at the board revision")
        pool = [d["catalog_id"] for d in board_config["deck_pool"]]
        training = training_side(configs, card_names, postboard_flag=postboard_reason is not None)
        result = compare(training, manifest, board_config,
                         board_decks(json.loads(decks_raw), pool, board_card_names),
                         bridge_rules([raw.decode("utf-8") for raw in bridge_raw.values()]), reason,
                         postboard_reason)
    except (ParityError, KeyError, IndexError) as exc:
        print(f"error: {exc!r}", file=sys.stderr)
        return 1
    receipt = {"schema": SCHEMA, "pass": passes(result), **result,
               "training": {k: v for k, v in training.items() if k != "decks"},
               "inputs": {"training_configs": [{"path": str(p), "sha256": sha256(raw)}
                                               for p, raw in zip(args.training_config, raw_configs)],
                          "board_manifest_sha256": sha256(manifest_raw), "board_config_sha256": sha256(config_raw),
                          "board_revision": board_rev, "training_revision": training_rev,
                          "training_cards_v1_sha256": sha256(cards_raw),
                          "board_cards_v1_sha256": sha256(board_cards_raw),
                          "board_runtime_decks_sha256": sha256(decks_raw),
                          "board_bridge_sha256": {k: sha256(v) for k, v in bridge_raw.items()}}}
    text = json.dumps(receipt, indent=2) + "\n"
    if args.out:
        args.out.write_text(text, encoding="utf-8", newline="\n")
    print(text, end="")
    return 0 if receipt["pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
