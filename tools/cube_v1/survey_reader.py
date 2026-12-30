"""Verify finished Cube survey runs and emit a canonical verdict."""

import argparse
import hashlib
import os
import stat
import sys
from collections import defaultdict
from contextlib import ExitStack
from itertools import groupby
from pathlib import Path

if __package__:
    from . import survey_common as c
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import survey_common as c

check, keys, number, text = c.check, c.keys, c.number, c.text
array, hex_digits, encode, Refusal = c.array, c.hex_digits, c.encode, c.Refusal

STAGES = {
    "terminal_limit": "terminal", "terminal_halted": "terminal", "terminal_before_menu": "terminal",
    "refused_configuration": "configure", "refused_session": "reset",
    "refusal_encoding": "score", "refusal_other": "score", "step_error": "step",
    "panic": None, "broken_check": "check",
}
NO_SESSION = ("refused_configuration", "refused_session")
NO_DECISION = (*NO_SESSION, "terminal_before_menu")
TERMINAL = ("natural", "terminal_halted", "terminal_limit")
UNCERTAIN = ("panic", "broken_check")
FIELDS = ("cards", "last_applied", "last_sourced")
PAYLOAD = ("start_checks.json", "games.jsonl", "ledger.jsonl", "stops.jsonl")
FILES = sorted((*PAYLOAD, "started.json", "timing.json"))
VOIDS = ("void_class", "cards_incomplete", "last_unknown")
REFERENCE = {"arena_id", "card_db_id", "owner", "controller", "zone", "zone_change_count"}
EMPTY = {"state": "none"}
UNKNOWN = {"state": "unknown"}
# Section 2.5. The first is the digest of the option's text, the others are of files that are not public.
HAND_PROFILE = {
    "hand-option": "40e6d22b0d1c535c75ad4f63cd630ba237ec8e3d4c07a1a82d4de3981c0a5588",
    "hand-profile": "78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296",
    "hand-profile-signature": "2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9",
}


def same(actual, expected, code, detail):
    # JSON distinguishes booleans from integers even where Python equality does not.
    check(encode(actual) == encode(expected), code, detail)


def validate_rules(rules):
    keys(rules, "status approval_sha256 classes name_fields name_phases screen_workers repeats "
         "screen_count final_count", "rules")
    if rules["status"] == "draft":
        check(rules["approval_sha256"] is None)
    else:
        check(rules["status"] == "signed")
        hex_digits(rules["approval_sha256"])
    keys(rules["classes"], " ".join(STAGES))
    check(all(v in ("stop", "void") for v in rules["classes"].values()))
    check(all(rules["classes"][kind] == "void" for kind in UNCERTAIN), "format", "panic or check rule")
    for field, options in (("name_fields", FIELDS), ("name_phases", ("screen", "final"))):
        values = array(rules[field])
        check(values and values == [v for v in options if v in values], "format", field)
    widths = [number(n, 1, 64) for n in array(rules["screen_workers"])]
    check(widths and widths == sorted(set(widths)), "format", "screen_workers")
    number(rules["repeats"], 0, 64)
    for key in ("screen_count", "final_count"):
        number(rules[key], 1, 100000)


def run_inputs(path, permit):
    keys(permit, "deal pool decks rules phase workers source_commit executable_sha256 policy "
         "approvals out_dir", "permit")
    paths = {k: c.reference(path.parent, permit[k]) for k in ("deal", "pool", "decks", "rules")}
    data = c.inputs(paths["deal"], permit["deal"]["sha256"], rebuild=False)
    rehearsal = data.deal["purpose"] == "rehearsal"
    c.approvals(permit["approvals"], rehearsal)
    approved = {row["name"]: row["sha256"] for row in permit["approvals"]}
    for name, sha in HAND_PROFILE.items():
        check(approved[name] == sha if name in approved else rehearsal, "format", f"approval {name}")
    for key, size in (("source_commit", 40), ("executable_sha256", 64)):
        if not rehearsal or permit[key] is not None:
            hex_digits(permit[key], size)
    keys(permit["policy"], "feature_contract_digest parameters_sha256")
    text(permit["policy"]["feature_contract_digest"])
    hex_digits(permit["policy"]["parameters_sha256"])
    phase = permit["phase"]
    check(phase in ("screen", "repeat", "final"))
    check(phase == "final" or data.deal["purpose"] != "confirmation", "mismatch", "confirmation")
    number(permit["workers"], 1, 1 if phase == "repeat" else 64)
    rules = c.read(paths["rules"], permit["rules"]["sha256"])
    validate_rules(rules)
    count = rules["final_count" if phase == "final" else "screen_count"]
    check(data.deal["count"] == count, "count", "deal size")
    pool = c.read(paths["pool"], permit["pool"]["sha256"])
    same(pool, data.pool, "game", "pool differs from inputs")
    return paths, data, rules


def manifest(folder, payload=FILES):
    check(stat.S_ISDIR(folder.lstat().st_mode), "file_set", "expected run directory")
    entries = list(folder.iterdir())
    names = {p.name for p in entries if stat.S_ISREG(p.lstat().st_mode)}
    check(names == {*payload, "finished.json"} and len(entries) == len(names),
          "file_set", "finished folder")
    obj = c.read(folder / "finished.json")
    keys(obj, "files", "finished")
    rows = array(obj["files"])
    for row in rows:
        keys(row, "name bytes sha256")
        number(row["bytes"])
        hex_digits(row["sha256"])
    check([r["name"] for r in rows] == payload, "file_set", "manifest")
    return {r["name"]: r for r in rows}


def read_payload(folder, files, name):
    with c.input_stream(folder / name) as file:
        raw = file.read()
    entry = files[name]
    check(len(raw) == entry["bytes"] and c.digest(raw) == entry["sha256"], "digest", name)
    return c.parse(raw)


def check_exit(folder, sha):
    obj = c.read(Path(str(folder) + ".exit.json"))
    keys(obj, "permit_sha256 exit_code log_sha256", "exit")
    with c.input_stream(Path(str(folder) + ".log")) as log:
        log_sha = hashlib.file_digest(log, "sha256").hexdigest()
    check(hex_digits(obj["permit_sha256"]) == sha and hex_digits(obj["log_sha256"]) == log_sha,
          "digest", "exit record")
    check(number(obj["exit_code"], 0, 0xFFFFFFFF) == 0, "exit", "nonzero exit")


def lines(file, sha, size=None):
    """Hash exactly the bytes parsed. Validate the last separator even at EOF."""
    h = hashlib.sha256()
    total = 0
    separated = False
    for raw in file:
        h.update(raw)
        total += len(raw)
        separated = raw.endswith(b"\n")
        row = raw[:-1] if separated else raw
        check(row, "format", "empty row")
        yield row, c.parse(row)
    check(not separated, "format", "trailing line break")
    check(h.hexdigest() == sha and (size is None or total == size), "digest", Path(file.name).name)


def take(rows, index, kind):
    item = next(rows, None)
    check(item is not None, "row_order", f"missing {kind} {index}")
    check(number(item[1]["index"]) == index, "row_order", f"{kind} index {index}")
    return item


def take_game(games, stops, index):
    """The next game row and its stop row, each with its bytes. A natural game has no stop row."""
    game = take(games, index, "game")
    kind = text(game[1]["class"])
    check(kind == "natural" or kind in STAGES, "class", "unknown class")
    return game, take(stops, index, "stop") if kind != "natural" else (None, None)


def ending(game, deal):
    kind = game["class"]
    obj = game["ending"]
    if kind not in (*TERMINAL, "terminal_before_menu", "step_error", *UNCERTAIN):
        check(obj is None, "class", "unexpected ending")
        return
    if obj is None and kind in ("step_error", *UNCERTAIN):
        return
    check(obj is not None, "class", "missing ending")
    keys(obj, "classification outcome code winner reward reason")
    reason = text(obj["reason"])
    category = obj["classification"]
    if kind in UNCERTAIN:
        for field in ("classification", "outcome", "code"):
            text(obj[field])
        if obj["winner"] is not None:
            text(obj["winner"])
        check(len(array(obj["reward"])) == 2)
        for value in obj["reward"]:
            number(value, -(1 << 63))
        return
    if kind != "terminal_before_menu":
        expected = {"natural": "natural", "terminal_halted": "halted",
                    "terminal_limit": "truncated", "step_error": "halted"}
        check(category == expected[kind], "class", "ending classification")
    if category == "natural":
        check(not reason.startswith(("physical_decision_cap_reached:", "policy_step_cap_reached:",
                                     "engine_halted:", "fail_closed:")), "class", "natural reason")
        results = {"p0_win": ("p0", [1, -1]), "p1_win": ("p1", [-1, 1]), "draw": (None, [0, 0])}
        outcome = text(obj["outcome"])
        check(outcome in results, "class", "natural outcome")
        winner, reward = results[outcome]
        code = "natural_game_over"
    else:
        outcome, winner, reward = category, None, [0, 0]
        if category == "halted":
            code = "fail_closed"
            check(reason.startswith(("engine_halted:", "fail_closed:")), "class", "halt reason")
        else:
            check(category == "truncated", "class", "ending category")
            code = "decision_cap"
            physical, policy = (deal[k] for k in c.LIMITS)
            check((reason == f"physical_decision_cap_reached:{physical}"
                   and game["counters"]["physical_decisions"] == physical)
                  or (reason == f"policy_step_cap_reached:{policy}"
                      and game["counters"]["policy_steps"] <= policy), "class", "limit reason")
    same(obj, dict(classification=category, outcome=outcome, winner=winner, reward=reward,
                   code=code, reason=reason), "class", "ending")


def opening(game, episode):
    obj = game["opening"]
    kind = game["class"]
    if obj is None:
        check(kind in (*NO_SESSION, *UNCERTAIN), "game", "missing opening")
        return None
    check(kind not in NO_SESSION, "game", "unexpected session")
    keys(obj, "cube_actions hand_knowledge_by_name_v2 hand_departures_by_name_v1 mulligan_modes "
         "library_sha256 pregame_decisions first_turn")
    flags = ("cube_actions", "hand_knowledge_by_name_v2", "hand_departures_by_name_v1")
    check(all(type(obj[f]) is bool for f in flags))
    modes = array(obj["mulligan_modes"])
    check(len(modes) == 2 and all(type(v) is str for v in modes))
    text(obj["library_sha256"])
    counts = obj["pregame_decisions"]
    if counts is not None:
        check(len(array(counts)) == 2)
        for value in counts:
            number(value)
    check(obj["first_turn"] is None or type(obj["first_turn"]) is str)
    if kind in UNCERTAIN:
        return None
    check([obj[f] for f in flags] == [True, True, False] and modes == ["learned"] * 2
          and obj["library_sha256"] == c.library(episode), "game", "opening")
    check(kind != "natural" if counts is None else min(counts) >= 1, "game", "unfinished opening")
    expected = None if counts is None else f"p{episode['starting_player']}"
    check(obj["first_turn"] == expected and (counts is None or sum(counts) <= game["ledger_rows"]),
          "game", "pregame")
    return counts


def check_opening_menu(menu, expected):
    if menu is not None:
        london = all(action["action_kind"] in ("choose_london_mulligan", "choose_london_bottom")
                     for action in menu)
        check(london == expected, "game", "opening menu")


def validate_action(value):
    if type(value) is dict:
        if value.keys() == REFERENCE:
            number(value["card_db_id"], 0, 65535)
            number(value["arena_id"])
            number(value["zone_change_count"])
            for key in ("zone", "owner", "controller"):
                if type(value[key]) is not str:
                    number(value[key])
        for nested in value.values():
            validate_action(nested)
    elif type(value) is list:
        for nested in value:
            validate_action(nested)
    elif type(value) is int:
        number(value, -(1 << 63))


def source(action):
    obj = action.get("source")
    if type(obj) is dict and obj.keys() == REFERENCE:
        check(action["action_kind"].lower() != "pass", "ledger", "Pass with source")
        return number(obj["card_db_id"], 0, 65535)
    return None


def menus(row, width, *, uncertain=False):
    for k in ("menu", "shown"):
        items = row[k]
        if items is None:
            continue
        array(items)
        if not uncertain:
            check(len(items) == width and width, "ledger", "menu width")
        for action in items:
            text(action["action_kind"])
            validate_action(action)
            if not uncertain:
                source(action)
    if not uncertain and row["shown"] is not None:
        check(row["menu"] is not None, "ledger", "shown without menu")
        check(encode(row["shown"]) != encode(row["menu"]), "ledger", "identical shown")


def decision(row, step, physical, deal, last, *, uncertain=False):
    d = row["decision"]
    keys(d, "step revision physical_decision substep substeps actor kind width")
    if uncertain:
        for field in ("step", "revision", "physical_decision", "substep", "substeps", "width"):
            number(d[field])
        text(d["actor"])
        text(d["kind"])
        menus(row, d["width"], uncertain=True)
        return None, d["width"], physical
    check(number(d["step"]) == step == number(d["revision"])
          and number(d["physical_decision"]) == physical, "ledger", "decision counters")
    sub = number(d["substep"])
    total = number(d["substeps"], 1)
    previous = last and last["decision"]
    if previous and previous["substep"] + 1 < previous["substeps"]:
        check(sub == previous["substep"] + 1 and total == previous["substeps"],
              "ledger", "substep sequence")
    else:
        check(sub == 0, "ledger", "initial substep")
    check(sub < total and physical < deal["max_physical_decisions"]
          and step + total - sub <= deal["max_policy_steps"], "ledger", "substeps or limits")
    check(d["kind"] in ("surface", "attacker_inclusion", "blocker_inclusion")
          and d["actor"] in ("p0", "p1"), "ledger", "decision kind or actor")
    width = number(d["width"], 1)
    menus(row, width)
    return int(d["actor"][1]), width, physical + (sub + 1 == total)


def finite(bits):
    check(number(bits, 0, 0xFFFFFFFF) & 0x7F800000 != 0x7F800000, "ledger", "nonfinite score")


def references(obj, path):
    # The parser has already verified canonical key order.
    if type(obj) is dict:
        if obj.keys() == REFERENCE:
            yield ".".join(path), obj
            return
        children = obj.items()
    elif type(obj) is list:
        children = enumerate(obj)
    else:
        return
    for key, child in children:
        path.append(str(key))
        yield from references(child, path)
        path.pop()


def names_for(record, ident, lookup, code):
    name, live = record["name"], record["live_name"]
    check(name is None or type(name) is str, code, "name type")
    check(live is None or type(live) is str, code, "live_name type")
    # A missing last-action name is a void reason under section 8.2.
    if name is not None or code != "last_action":
        check(ident not in lookup or name == lookup[ident], code, "ID name")
    return name, live


def cards(stop, lookup):
    refs = iter(array(stop["refs"]))
    sentinel = object()
    check(type(stop["cards_complete"]) is bool, "cards", "completeness flag")
    found = set()
    complete = stop["menu"] is not None
    for field in ("menu", "shown"):
        for action, item in enumerate(stop[field] or []):
            for occurrence, (role, obj) in enumerate(references(item, [])):
                row = next(refs, sentinel)
                if row is sentinel:
                    check(not stop["cards_complete"], "cards", "missing reference")
                    continue
                keys(row, "in action role occurrence id arena_id zone_change_count zone owner "
                     "controller name live_name")
                ident = obj["card_db_id"]
                names = names_for(row, ident, lookup, "cards")
                expected = {k: v for k, v in obj.items() if k != "card_db_id"}
                expected.update({"in": field}, id=ident, action=action, role=role, occurrence=occurrence,
                                name=names[0], live_name=names[1])
                same(row, expected, "cards", "reference")
                found.update(names)
                complete &= names[0] is not None
    check(next(refs, sentinel) is sentinel, "cards", "extra reference")
    found.discard(None)
    check(stop["cards"] == sorted(found) and (not stop["cards_complete"] or complete), "cards", "card list")


def last_action(value, expected, lookup):
    if expected in (EMPTY, UNKNOWN):
        same(value, expected, "last_action", "state")
        return
    step, action, semantic, ident = expected
    check(type(value) is dict and value.get("state") == "applied", "last_action", "missing applied choice")
    keys(value, "state step action semantic source")
    src = value["source"]
    if ident is not None:
        check(src is not None, "last_action", "missing source")
        keys(src, "id name live_name")
        names_for(src, ident, lookup, "last_action")
        check(number(src["id"]) == ident, "last_action", "source ID")
    else:
        check(src is None, "last_action", "unexpected source")
    same(value, dict(state="applied", step=step, action=action, semantic=semantic, source=src),
         "last_action", "confirmed choice")


def stream_record(rng):
    return dict(start=rng.start, draws=rng.draws, end=rng.state)


def check_stop(game, stop, last, physical, uniform, policy, deal):
    kind = game["class"]
    stage = stop["stage"]
    check(stage in ("configure", "reset", "menu", "score", "draw", "step", "terminal", "check")
          and (kind == "panic" or STAGES[kind] == stage), "class", "stop stage")
    text(stop["error"])
    if kind == "refusal_encoding":
        check(type(stop["refusal_kind"]) is str, "class", "encoding refusal kind")
    else:
        check(stop["refusal_kind"] is None, "class", "refusal kind")
    if kind.startswith("terminal_"):
        check(stop["error"] == game["ending"]["reason"], "class", "terminal error")
    fields = ("decision", "menu", "shown", "input_digest")
    choices = stop["choices"]
    keys(choices, "drawn submitted confirmed")
    if kind in TERMINAL:
        for key in (*fields, "choices"):
            same(stop[key], last[key], "class", f"terminal {key}")
        return False
    drawn, submitted = choices["drawn"], choices["submitted"]
    check(choices["confirmed"] is None, "class", "unconfirmed decision")
    if last and last["reply"] == "terminal":
        check(all(stop[k] is None for k in fields) and drawn is None and submitted is None,
              "class", "decision after terminal reply")
        return False
    if kind in NO_DECISION or stage in ("configure", "reset"):
        check(last is None and all(stop[k] is None for k in fields)
              and drawn is None and submitted is None, "class", "unexpected decision")
        return False

    uncertain = kind in UNCERTAIN
    if stop["input_digest"] is not None:
        if uncertain:
            text(stop["input_digest"])
        else:
            hex_digits(stop["input_digest"])
    if stop["decision"] is None:
        check(kind in UNCERTAIN and drawn is None and submitted is None, "class", "missing decision")
        menus(stop, None, uncertain=True)
        return False

    actor, width, _ = decision(stop, game["ledger_rows"], physical, deal, last, uncertain=uncertain)
    if uncertain:
        if drawn is not None:
            number(drawn)
        check(submitted is None or number(submitted) == drawn, "class", "submission")
        return submitted is not None
    if kind in ("refusal_encoding", "refusal_other"):
        check(drawn is None and submitted is None, "class", "policy refusal choices")
        if kind == "refusal_other" and game["streams"]["policy"][actor]["draws"] == policy[actor].draws + 1:
            policy[actor].word()
        return False
    check(kind == "step_error" and drawn is not None, "class", "step error choices")
    check(submitted is not None and number(submitted) == drawn, "class", "submission")
    check(number(drawn) == uniform.word() % width, "stream", "open uniform choice")
    policy[actor].word()
    return False


def check_game(game, stop, episode, rows, deal, lookup):
    keys(game, "index seed class counters episode starting_player ending opening streams ledger_rows "
         "ledger_sha256")
    kind = game["class"]
    n = number(game["ledger_rows"])
    seed = number(game["seed"])
    check(seed == episode["seed"] and game["episode"] == episode["id"]
          and number(game["starting_player"]) == episode["starting_player"], "game", "episode")
    hex_digits(game["ledger_sha256"])
    check((kind not in TERMINAL or n > 0) and (kind not in NO_DECISION or n == 0),
          "class", "confirmed count")
    if stop is not None:
        keys(stop, "index seed class stage error refusal_kind decision menu shown input_digest refs "
             "cards cards_complete last_applied last_sourced choices counters ending streams")
        for key in ("seed", "class", "counters", "ending", "streams"):
            same(stop[key], game[key], "class", f"stop {key}")
    ending(game, deal)
    pregame = opening(game, episode)
    actor_counts = [0, 0]
    uniform, policy = c.game_streams(seed)
    physical = 0
    last = None
    applied = sourced = EMPTY
    h = hashlib.sha256()
    for step in range(n):
        raw, row = take(rows, game["index"], "ledger")
        if step:
            h.update(b"\n")
        h.update(raw)
        keys(row, "index decision menu shown pairs input_digest logit_bits value_bits policy_word "
             "policy_choice uniform_word choices source reply after")
        check(row["menu"] is not None, "ledger", "missing menu")
        actor, width, physical = decision(row, step, physical, deal, last)
        if kind not in UNCERTAIN:
            check_opening_menu(row["menu"], pregame is None or step < sum(pregame))
        if pregame is not None and step < sum(pregame):
            actor_counts[actor] += 1
        check(len(array(row["pairs"])) % 2 == 0, "ledger", "pairs")
        for value in row["pairs"]:
            number(value, -(1 << 63))
        hex_digits(row["input_digest"])
        check(len(array(row["logit_bits"])) == width, "ledger", "score count")
        for bits in row["logit_bits"]:
            finite(bits)
        finite(row["value_bits"])
        check(number(row["policy_choice"]) < width, "ledger", "policy choice")
        word = uniform.word()
        check(number(row["uniform_word"]) == word and number(row["policy_word"]) == policy[actor].word(),
              "stream", "ledger word")
        pick = word % width
        choices = row["choices"]
        keys(choices, "drawn submitted confirmed")
        check(all(number(v) == pick for v in choices.values()), "ledger", "confirmed choice")
        action = row["menu"][pick]
        ident = source(action)
        if row["source"] is not None:
            number(row["source"])
        check(row["source"] == ident, "ledger", "action source")
        applied = (step, pick, action, ident)
        if ident is not None:
            sourced = applied
        reply = "terminal" if step + 1 == n and kind in TERMINAL else "decision"
        check(row["reply"] == reply or
              (step + 1 == n and kind == "panic" and row["reply"] == "terminal"), "ledger", "reply")
        after = row["after"]
        keys(after, "policy_steps physical_decisions")
        check(number(after["policy_steps"]) == step + 1
              and number(after["physical_decisions"]) == physical, "ledger", "after counters")
        last = row

    if kind == "terminal_limit":
        check(last["decision"]["substep"] + 1 == last["decision"]["substeps"], "class", "limit inside a group")
    check(next(rows, None) is None, "row_order", "extra ledger row")
    check(game["ledger_sha256"] == h.hexdigest(), "digest", "game ledger")
    same(game["counters"], dict(policy_steps=n, physical_decisions=physical), "game", "counters")
    check(pregame is None or pregame == actor_counts, "game", "pregame actors")
    if stop is not None:
        if check_stop(game, stop, last, physical, uniform, policy, deal):
            applied = sourced = UNKNOWN
        if kind not in (*TERMINAL, *UNCERTAIN):
            check_opening_menu(stop["menu"], pregame is None)
        cards(stop, lookup)
        last_action(stop["last_applied"], applied, lookup)
        last_action(stop["last_sourced"], sourced, lookup)
        if applied == sourced:
            same(stop["last_applied"], stop["last_sourced"], "last_action", "same action")
        if kind in ("terminal_limit", "terminal_halted"):
            choice = stop["last_applied"]
            src = choice["source"]
            if src is not None:
                for ref in stop["refs"]:
                    if ref["in"] == "menu" and ref["action"] == choice["action"] and ref["role"] == "source":
                        check(src["name"] == ref["name"] and src["live_name"] == ref["live_name"],
                              "last_action", "terminal source names")
                        break
    if kind in UNCERTAIN:
        streams = game["streams"]
        keys(streams, "uniform policy")
        seats = array(streams["policy"])
        check(len(seats) == 2)
        for record, rng in zip([streams["uniform"], *seats], [uniform, *policy]):
            keys(record, "start end draws")
            check(number(record["start"]) == rng.start, "stream", "stream start")
            number(record["end"])
            number(record["draws"])
        return
    same(game["streams"], dict(uniform=stream_record(uniform), policy=list(map(stream_record, policy))),
         "stream", "stream states or draws")


def card_names(ids):
    return {row["card_id"]: name for name, row in ids.items() if row["card_id"] is not None}


def void_reasons(stop, classes):
    """Section 8.2: the code and the text of each reason why this stopped game makes its run void."""
    if classes[stop["class"]] == "void":
        yield "void_class", f"{stop['class']} at index {stop['index']}"
    sources = (stop[field].get("source") for field in ("last_applied", "last_sourced"))
    if not stop["cards_complete"] or any(src and src["name"] is None for src in sources):
        yield "cards_incomplete", f"index {stop['index']}"
    if UNKNOWN in (stop["last_applied"], stop["last_sourced"]):
        yield "last_unknown", f"index {stop['index']}"


class Run:
    def __init__(self, index, sha):
        self.index = index
        self.summary = dict(permit_sha256=sha, phase=None, workers=None, games=None, classes=None)
        self.reasons = []
        self.names = {k: defaultdict(set) for k in FIELDS}
        self.collect = False
        self.purpose = self.rules_info = None
        self.ready = False
        self.run_folder = None

    def reason(self, code, detail):
        self.reasons.append(dict(run=self.index, code=code, detail=detail))

    def require(self, ok, code, detail):
        if not ok:
            self.reason(code, detail)

    def record(self, stop):
        for code, detail in void_reasons(stop, self.rules["classes"]):
            self.reason(code, detail)
        if self.collect and self.phase in self.rules["name_phases"]:
            for field in self.rules["name_fields"]:
                if field == "cards":
                    names = stop[field]
                else:
                    src = stop[field].get("source")
                    names = (src["name"], src["live_name"]) if src else ()
                for name in names:
                    if name is not None:
                        self.names[field][name].add(stop["seed"])

    def read(self, path, sha, collect_phases):
        permit = c.read(path, sha)
        if isinstance(permit, dict):
            if permit.get("phase") in ("screen", "repeat", "final"):
                self.summary["phase"] = permit["phase"]
            workers = permit.get("workers")
            if type(workers) is int and 1 <= workers <= 64:
                self.summary["workers"] = workers
            self.run_folder = c.relative(path.parent, permit["out_dir"])
        paths, data, self.rules = run_inputs(path, permit)
        folder = self.run_folder
        self.phase = permit["phase"]
        if self.phase in collect_phases:
            self.collect = True
            collect_phases.remove(self.phase)
        self.workers = permit["workers"]
        self.folder = folder.resolve()
        self.deal = deal = data.deal
        self.purpose = deal["purpose"]
        self.require(self.purpose == "rehearsal" or self.rules["status"] == "signed",
                     "mismatch", "draft outside rehearsal")
        self.list_names = data.names
        self.rules_info = dict(sha256=permit["rules"]["sha256"], status=self.rules["status"])
        self.count = 1 if self.phase == "repeat" else deal["count"]
        self.deal_sha = permit["deal"]["sha256"]
        try:
            check_exit(folder, sha)
        except Refusal as exc:
            self.reason(exc.code, str(exc))
        except OSError as exc:
            self.reason("file_set", f"exit or log: {type(exc).__name__}")
        files = manifest(folder)

        started = read_payload(folder, files, "started.json")
        keys(started, "permit_sha256 executable_sha256 kernel_carddb_hash policy inputs", "started")
        exe = hex_digits(started["executable_sha256"])
        digests = {k: permit[k]["sha256"] for k in paths}
        digests.update({k: deal[k] and deal[k]["sha256"] for k in c.INPUTS})
        self.require(started["inputs"] == digests, "digest", "started inputs")
        self.require(started["permit_sha256"] == sha and permit["executable_sha256"] in (None, exe),
                     "digest", "started permit or executable")
        self.require(started["kernel_carddb_hash"] == data.pool["kernel_carddb_hash"]
                     and started["policy"] == permit["policy"], "game", "measured build or policy")
        checks = read_payload(folder, files, "start_checks.json")
        keys(checks, "pool pool_sha256 decks_sha256 games difference", "start_checks")
        self.require(checks["difference"] is None, "game", "reported difference")
        self.require(encode(checks["pool"]) == encode(data.pool), "game", "program pool")
        self.require(checks["pool_sha256"] == digests["pool"]
                     and checks["decks_sha256"] == digests["decks"], "digest", "program pool or decks")
        timing = read_payload(folder, files, "timing.json")
        keys(timing, "elapsed_ns games workers", "timing")
        self.elapsed = number(timing["elapsed_ns"])
        if type(timing["games"]) is int and 0 <= timing["games"] <= c.MAX:
            self.summary["games"] = timing["games"]
        self.require(number(checks["games"]) == deal["count"] and number(timing["games"]) == self.count
                     and number(timing["workers"]) == self.workers, "count", "games or workers")
        self.identity = (self.purpose, digests["rules"], permit["policy"], permit["source_commit"],
                         exe, *(digests[k] for k in (*c.INPUTS[:-1], "pool")), *(deal[k] for k in c.LIMITS))
        self.payload = tuple(files[f]["sha256"] for f in PAYLOAD)
        with ExitStack() as stack:
            def stream(name):
                entry = files[name]
                return lines(stack.enter_context(c.input_stream(folder / name)), entry["sha256"], entry["bytes"])
            decks = lines(stack.enter_context(c.input_stream(paths["decks"])), digests["decks"])
            self.rows(data, decks, stream("games.jsonl"), stream("stops.jsonl"), stream("ledger.jsonl"))
        self.ready = True

    def recover_counts(self):
        # A failed file check must not erase readable game counts or make a run ready.
        folder = self.run_folder
        try:
            if folder is None or not stat.S_ISDIR(folder.lstat().st_mode):
                return
            counts = dict.fromkeys(["natural", *STAGES], 0)
            with c.input_stream(folder / "games.jsonl") as file:
                for raw in file:
                    row = c.parse(raw.removesuffix(b"\n"))
                    counts[row["class"]] += 1
            self.summary.update(games=sum(counts.values()), classes=counts)
        except (OSError, ValueError, TypeError, KeyError, RecursionError):
            return

    def rows(self, data, decks, games, stops, ledger):
        counts = dict.fromkeys(["natural", *STAGES], 0)
        lookup = card_names(data.ids)
        dealer = c.Dealer(data)
        groups = groupby(ledger, key=lambda item: number(item[1]["index"]))
        for index in range(self.deal["count"]):
            raw, deck = take(decks, index, "deck")
            check(raw == encode(dealer.row(index)), "game", f"deck {index}")
            if index >= self.count:
                continue
            (game_raw, game), (stop_raw, stop) = take_game(games, stops, index)
            counts[game["class"]] += 1
            rows = iter(())
            if number(game["ledger_rows"]):
                group_index, rows = next(groups, (None, None))
                check(group_index == index, "row_order", f"ledger index {index}")
            if index == 0:
                self.first = (self.payload[0], c.digest(game_raw), stop_raw and c.digest(stop_raw),
                              game["ledger_sha256"])
            try:
                check_game(game, stop, deck["episode"], rows, self.deal, lookup)
            except Refusal as exc:
                self.reason(exc.code, f"game {index}: {exc}")
                continue
            if stop is not None:
                self.record(stop)
        for stream in (games, stops, groups, decks):
            check(next(stream, None) is None, "row_order", "extra row")
        self.summary.update(games=self.count, classes=counts)


def together(mode, runs, reasons):
    def require(ok, code, detail):
        if not ok:
            reasons.append(dict(run=None, code=code, detail=detail))

    base = runs[0]
    rules = base.rules
    expected = "confirmation" if mode == "confirmation" else "survey"
    require(base.purpose in ("rehearsal", expected) and all(r.identity == base.identity for r in runs),
            "mismatch", "run inputs or purpose")
    require(len({r.folder for r in runs}) == len(runs)
            and len({r.summary["permit_sha256"] for r in runs}) == len(runs), "mismatch", "reused run")
    screens = [r for r in runs if r.phase == "screen"]
    repeats = [r for r in runs if r.phase == "repeat"]
    finals = [r for r in runs if r.phase == "final"]
    widths = [] if mode == "confirmation" else rules["screen_workers"]
    correct_screens = sorted(r.workers for r in screens) == widths
    require(correct_screens and len(repeats) == (0 if mode == "confirmation" else rules["repeats"])
            and len(finals) == int(mode != "screen"), "count", "required runs")
    if not screens:
        return None
    first = screens[0]
    if all(r.deal_sha == first.deal_sha for r in screens + repeats):
        require(all(r.payload == first.payload for r in screens), "screen_differs", "payload")
        require(all(r.first == first.first for r in repeats), "repeat_differs", "index 0")
    else:
        require(False, "mismatch", "different screen deals")
    width = min(screens, key=lambda r: (r.elapsed, r.workers)).workers if correct_screens else None
    for final in finals:
        a, b = first.deal, final.deal
        require(a["first"] + a["count"] <= b["first"] or b["first"] + b["count"] <= a["first"],
                "mismatch", "overlapping deals")
        if mode == "survey" and width is not None:
            require(final.workers == width, "width", "final workers")
    return width


def collect_names(runs):
    result = {}
    base = runs[0]
    for field in base.rules["name_fields"]:
        games = defaultdict(set)
        for run in runs:
            for name, seeds in run.names[field].items():
                games[name].update(seeds)
        result[field] = [dict(name=name, games=sorted(games[name]), on_list=name in base.list_names)
                         for name in sorted(games)]
    return result


def verdict(mode, specs):
    runs = []
    reasons = []
    collect_phases = {"screen", "final"} if mode == "survey" else set()
    for index, (path, sha) in enumerate(specs):
        run = Run(index, sha)
        runs.append(run)
        try:
            run.read(Path(path), sha, collect_phases)
        except Refusal as exc:
            run.reason(exc.code, str(exc))
        except OSError as exc:
            run.reason("file_set", type(exc).__name__)
        except (TypeError, KeyError, ValueError, IndexError, RecursionError, OverflowError) as exc:
            run.reason("format", type(exc).__name__)
        if not run.ready:
            run.recover_counts()
        if not run.ready and all(r["code"] in VOIDS for r in run.reasons):
            run.reason("format", "incomplete verification")
        reasons.extend(run.reasons)
    width = together(mode, runs, reasons) if all(r.ready for r in runs) else None
    reasons.sort(key=lambda r: (r["code"] in VOIDS, r["run"] if r["run"] is not None else len(runs)))
    result = "clean" if not reasons else "void" if reasons[0]["code"] in VOIDS else "refused"
    clean = result == "clean"
    purpose = next((r.purpose for r in runs if r.purpose), None)
    rules = next((r.rules_info for r in runs if r.rules_info), None)
    if any(r.purpose and r.purpose != purpose for r in runs):
        purpose = None
    if any(r.rules_info and r.rules_info != rules for r in runs):
        rules = None
    zero = None
    if clean and mode == "confirmation":
        zero = runs[0].summary["classes"]["natural"] == runs[0].count
    return dict(schema="cube_survey_verdict/v1", mode=mode, result=result, purpose=purpose,
                eligible=clean and rules["status"] == "signed" and purpose != "rehearsal" and zero is not False,
                rules=rules, reasons=reasons, runs=[r.summary for r in runs], width=width,
                names=collect_names(runs) if clean and mode == "survey" else None, zero_stops=zero)


def main(argv=None):
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("mode", choices=("screen", "survey", "confirmation"))
    parser.add_argument("--out", type=Path, required=True, action="append")
    parser.add_argument("--run", nargs=2, action="append", required=True)
    args = parser.parse_args(argv)
    if len(args.out) != 1 or os.path.lexists(args.out[0]):
        parser.error("expected one new verdict path")
    try:
        for _, sha in args.run:
            hex_digits(sha)
    except Refusal:
        parser.error("invalid permit digest")
    try:
        obj = verdict(args.mode, args.run)
        raw = encode(obj)
        with c.output_stream(args.out[0]) as file:
            file.write(raw)
        return {"clean": 0, "void": 3, "refused": 2}[obj["result"]]
    except Exception as exc:
        print(f"format: failed to produce verdict ({type(exc).__name__})", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
