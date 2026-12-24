"""Small independent run writer. All deals use invented fixture cards and games."""

import hashlib
import json
from pathlib import Path

SAMPLES = Path(__file__).resolve().parent / "fixtures/survey_deal_v1"
DRAFT = SAMPLES.parents[2] / "survey_rules_draft.json"
STAGES = dict(terminal_limit="terminal", terminal_halted="terminal", terminal_before_menu="terminal",
              refused_session="reset", refused_configuration="configure", refusal_encoding="score",
              refusal_other="score", step_error="step", panic="step", broken_check="check")
NO_ROWS = ("terminal_before_menu", "refused_configuration", "refused_session")
NO_CHOICE = dict(drawn=None, submitted=None, confirmed=None)
DUMMY = "a" * 64


def dump(obj):
    return json.dumps(obj, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()


def lines(rows):
    return b"\n".join(map(dump, rows))


def sha(buf):
    return hashlib.sha256(buf).hexdigest()


def hand_profile():
    """The rows that the permit of a real run needs."""
    option = dict(cube_hand_profile="cube-hand/v2", hand_knowledge_by_name_v2=True)
    return [dict(name="hand-option", sha256=sha(dump(option))),
            dict(name="hand-profile",
                 sha256="78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296"),
            dict(name="hand-profile-signature",
                 sha256="2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9")]


def stream(seed):
    return dict(start=seed, draws=0, end=seed)


def draw(state):
    state["draws"] += 1
    x = state["end"] = (state["end"] + 11400714819323198485) % 2**64
    x = ((x >> 30) ^ x) * 13787848793156543929 % 2**64
    x = ((x >> 27) ^ x) * 10723151780598845931 % 2**64
    return x ^ (x >> 31)


def library(episode):
    rng = stream(episode["seed"])
    boards = []
    for deck in episode["registered"]:
        ids = list(deck["mainboard"])
        for count in range(40, 1, -1):
            n = draw(rng) % count
            ids[n], ids[count-1] = ids[count-1], ids[n]
        boards.append(ids)
    return sha(dump(boards))


def decision(step, width):
    return dict(step=step, revision=step, physical_decision=step, actor=f"p{step % 2}",
                kind="surface", width=width, substep=0, substeps=1)


def counters(steps):
    return dict(policy_steps=steps, physical_decisions=steps)


def ref(ident):
    return dict(card_db_id=ident, arena_id=ident + 10, owner="p0", controller="p0",
                zone="hand", zone_change_count=2)


def reference(where, index, role, ident, name, live, occurrence=0):
    obj = ref(ident)
    del obj["card_db_id"]
    return dict(obj, **{"in": where}, action=index, role=role, occurrence=occurrence,
                id=ident, name=name, live_name=live)


class Run:
    def __init__(self, root, label="r", phase="final", workers=1, kinds=("natural",),
                 offset=0, purpose="rehearsal", signed=False, elapsed=10, steps=4):
        self.root = root / label
        self.root.mkdir(exist_ok=True)
        self.files = {p.name: p.read_bytes() for p in SAMPLES.glob("*.json")}
        self.deal = json.loads(self.files["deal.json"])
        approvals = [] if purpose == "rehearsal" else [dict(name="test", sha256=DUMMY)]
        self.deal.update(count=len(kinds), first=1000 + offset, purpose=purpose, approvals=approvals)
        self.pool = json.loads(self.files["pool.json"])
        self.names = {row["id"]: row["name"] for row in self.pool["rows"]}
        self.a, self.b = list(self.names)[:2]
        self.rules = json.loads(DRAFT.read_bytes())
        self.rules.update(screen_workers=[1, 2], repeats=1, screen_count=len(kinds), final_count=len(kinds))
        if signed:
            self.rules.update(status="signed", approval_sha256=DUMMY)
        self.decks = [json.loads(row) for row in (SAMPLES / "decks.jsonl").read_bytes().split(b"\n")
                      ][offset:offset + len(kinds)]
        self.games, self.stops, self.ledger = [], [], []
        for index, row in enumerate(self.decks):
            row["index"] = index
            if phase != "repeat" or index == 0:
                self.game(index, row["episode"], kinds[index], steps)
        self.permit = dict(schema="cube_survey_permit/v1", phase=phase, workers=workers,
                           source_commit="e" * 40, executable_sha256=DUMMY,
                           approvals=approvals and hand_profile() + approvals,
                           policy=dict(feature_contract_digest="policy", parameters_sha256=DUMMY),
                           out_dir="run")
        self.started = dict(schema="cube_survey_started/v1", executable_sha256=DUMMY,
                            kernel_carddb_hash=self.pool["kernel_carddb_hash"], policy=self.permit["policy"].copy())
        self.checks = dict(schema="cube_survey_start_checks/v1", pool=self.pool, games=len(kinds), difference=None)
        self.timing = dict(schema="cube_survey_timing/v1", workers=workers, games=len(self.games), elapsed_ns=elapsed)
        self.exit = dict(schema="cube_survey_exit/v1", exit_code=0)
        self.folder = self.root / "run"
        self.folder.mkdir(exist_ok=True)

    def menu(self):
        menu = [dict(action_kind="cast", source=ref(self.a), extra=-1),
                dict(action_kind="play", source=ref(self.a), cost_targets=[ref(self.a)])]
        shown = [dict(action_kind="cast", target=dict(object=ref(self.b))),
                 dict(action_kind="play", chosen="ignored")]
        name = self.names[self.a]
        refs = [reference("menu", 0, "source", self.a, name, "Live"),
                reference("menu", 1, "cost_targets.0", self.a, name, "Live"),
                reference("menu", 1, "source", self.a, name, "Live", 1),
                reference("shown", 0, "target.object", self.b, self.names[self.b], "Shown")]
        return menu, shown, refs

    @staticmethod
    def opening_menu(step):
        return [dict(action_kind="choose_london_mulligan", keep=keep)
                for keep in ([True, False] if not step else [True])], None, []

    def game(self, index, ep, kind, steps):
        variant = kind
        kind = {"step_halted": "step_error", "other_scored": "refusal_other",
                "panic_draw": "panic", "broken_width": "broken_check"}.get(kind, kind)
        seed = ep["seed"]
        seats = stream(seed ^ 0x50414952504F4C31)
        uniform = stream(seed ^ 0x756E69666F726D00)
        policy = [stream(draw(seats)), stream(draw(seats))]
        streams = dict(uniform=uniform, policy=policy)
        terminal = kind in ("terminal_limit", "terminal_halted", "natural")
        n = 0 if kind in NO_ROWS else steps
        ending = None
        if kind in ("terminal_halted", "terminal_before_menu") or variant == "step_halted":
            ending = dict(classification="halted", outcome="halted", code="fail_closed",
                          reward=[0, 0], winner=None, reason="engine_halted:StackSizeCapExceeded:source:7")
        if kind == "terminal_limit":
            ending = dict(classification="truncated", outcome="truncated", code="decision_cap",
                          reward=[0, 0], winner=None, reason=f"policy_step_cap_reached:{ep['max_policy_steps']}")
        if kind == "natural":
            ending = dict(classification="natural", outcome="p0_win", code="natural_game_over",
                          reward=[1, -1], winner="p0", reason="ok")
        opening = None
        if not kind.startswith("refused_"):
            opening = dict(cube_actions=True, hand_knowledge_by_name_v2=True, hand_departures_by_name_v1=False,
                           mulligan_modes=["learned"] * 2, library_sha256=library(ep),
                           pregame_decisions=[1, 1] if n >= 2 else None,
                           first_turn=f"p{seed % 2}" if n >= 2 else None)
        game = dict(index=index, seed=seed, episode=ep["id"], starting_player=ep["starting_player"],
                    counters=counters(n), ending=ending, opening=opening, streams=streams, ledger_rows=n)
        game["class"] = kind
        self.games.append(game)
        applied = sourced = dict(state="none")
        for step in range(n):
            if step < 2:
                menu, shown, refs = self.opening_menu(step)
            elif step % 2 == 0:
                menu, shown, refs = self.menu()
            else:
                menu, shown, refs = [dict(action_kind="Pass")], None, []
            d = decision(step, len(menu))
            word = draw(uniform)
            pick = word % len(menu)
            choices = dict(drawn=pick, confirmed=pick, submitted=pick)
            src = self.a if step >= 2 and step % 2 == 0 else None
            self.ledger.append(dict(index=index, decision=d, menu=menu, shown=shown, pairs=[1, -1],
                                    input_digest=DUMMY, logit_bits=[0] * len(menu), value_bits=0,
                                    policy_word=draw(policy[step % 2]), policy_choice=0,
                                    uniform_word=word, choices=choices, source=src,
                                    reply="terminal" if terminal and step == n-1 else "decision",
                                    after=counters(step + 1)))
            applied = dict(state="applied", step=step, action=pick, semantic=menu[pick], source=None)
            if src is not None:
                applied["source"] = dict(id=src, name=self.names[src], live_name="Live")
                sourced = applied
        if kind == "natural":
            return
        if not terminal:
            choices = NO_CHOICE.copy()
            if kind in NO_ROWS:
                d = menu = shown = None
                refs = []
            else:
                menu, shown, refs = self.menu() if n >= 2 else self.opening_menu(n)
                d = decision(n, len(menu) + (variant == "broken_width"))
                if variant == "other_scored":
                    draw(policy[n % 2])
                if kind in ("step_error", "panic"):
                    draw(policy[n % 2])
                    pick = draw(uniform) % len(menu)
                    if variant != "panic_draw":
                        choices.update(drawn=pick, submitted=pick)
                        if kind == "panic":
                            applied = sourced = dict(state="unknown")
        self.stops.append({
            **{k: game[k] for k in ("index", "seed", "class", "streams", "ending", "counters")},
            "stage": "draw" if variant == "panic_draw" else STAGES[kind], "error": ending["reason"] if ending else "stopped",
            "refusal_kind": "Encoding" if kind == "refusal_encoding" else None,
            "decision": d, "menu": menu, "shown": shown, "input_digest": DUMMY if terminal else None,
            "refs": refs, "cards": sorted({r[k] for r in refs for k in ("name", "live_name")}),
            "cards_complete": menu is not None, "choices": choices,
            "last_applied": applied, "last_sourced": sourced,
        })

    def write(self, edit=None, *, damage=None):
        for k in ("cube_list", "card_ids", "removals", "gaps"):
            ref = self.deal[k]
            ref["sha256"] = sha(self.files[ref["path"]])
            (self.root / ref["path"]).write_bytes(self.files[ref["path"]])
        inputs = {k: self.deal[k]["sha256"] for k in ("cube_list", "card_ids", "removals", "gaps")}
        inputs["reference_card_ids"] = None
        for key, buf in (("deal", dump(self.deal)), ("pool", dump(self.pool)),
                         ("rules", dump(self.rules)), ("decks", lines(self.decks))):
            path = key + (".jsonl" if key == "decks" else ".json")
            (self.root / path).write_bytes(buf)
            self.permit[key] = dict(path=path, sha256=sha(buf))
            inputs[key] = sha(buf)
        permit = self.root / "permit.json"
        permit.write_bytes(dump(self.permit))
        digest = sha(permit.read_bytes())
        self.started.update(permit_sha256=digest, inputs=inputs)
        self.checks.update(pool_sha256=inputs["pool"], decks_sha256=inputs["decks"])
        if damage:
            damage("started", self.started)
            damage("checks", self.checks)
        log = b"test log"
        Path(str(self.folder) + ".log").write_bytes(log)
        self.exit.update(log_sha256=sha(log), permit_sha256=digest)
        if damage:
            damage("exit", self.exit)
        Path(str(self.folder) + ".exit.json").write_bytes(dump(self.exit))
        payload = {"ledger.jsonl": lines(self.ledger), "stops.jsonl": lines(self.stops),
                   "started.json": dump(self.started), "timing.json": dump(self.timing),
                   "start_checks.json": dump(self.checks)}
        if edit:
            edit(payload)
        groups = {}
        for line in payload["ledger.jsonl"].split(b"\n"):
            if line:
                groups.setdefault(json.loads(line)["index"], []).append(line)
        for game in self.games:
            game["ledger_sha256"] = sha(b"\n".join(groups.get(game["index"], [])))
        if damage:
            damage("games", self.games)
        payload["games.jsonl"] = lines(self.games)
        files = []
        for name, buf in sorted(payload.items()):
            (self.folder / name).write_bytes(buf)
            files.append(dict(name=name, bytes=len(buf), sha256=sha(buf)))
        finished = dict(schema="cube_survey_finished/v1", files=files)
        if damage:
            damage("finished", finished)
        (self.folder / "finished.json").write_bytes(dump(finished))
        return str(permit), digest

    def damaged(self, target, replacement):
        # Apply damage to a derived file just before it is hashed by its parent.
        file, *parts = target.split(".")
        path = [int(k) if k.isdecimal() else k for k in parts]

        def replace(obj):
            return replacement(obj) if callable(replacement) else replacement

        def apply(name, obj):
            if name == file:
                for key in path[:-1]:
                    obj = obj[key]
                obj[path[-1]] = replace(obj[path[-1]])
                if target.startswith("games.0.ending") and self.stops:
                    stop = self.stops[0]
                    stop["ending"] = self.games[0]["ending"]
                    if stop["stage"] == "terminal":
                        stop["error"] = stop["ending"]["reason"]

        if target == "pool.schema":
            self.checks["pool"] = self.pool.copy()
        if file in ("list", "gaps", "ids", "removals"):
            name = file + ".json"
            data = json.loads(self.files[name])
            if path:
                apply(file, data)
            else:
                data = replace(data)
            self.files[name] = dump(data)
        elif file in ("started", "checks", "exit", "finished") or target == "games.0.ledger_sha256":
            return self.write(damage=apply)
        else:
            apply(file, getattr(self, file))
            if target == "stops.0.last_applied" and self.games[0]["class"] == "panic":
                self.stops[0]["last_sourced"] = replacement
            if target.startswith("permit.policy"):
                self.started["policy"] = self.permit["policy"].copy()
            if target in ("deal.max_policy_steps", "deal.max_physical_decisions"):
                self.decks[0]["episode"][path[0]] = replacement
        return self.write()


def damage_fixture(root, fixture):
    kind = {"broken_ending": "broken_check", "early": "refusal_other", "no_refs": "refusal_other", "narrow": "step_error",
            "token": "refusal_encoding", "sourced": "terminal_halted",
            "empty": "terminal_before_menu", "group": "refusal_other", "initial": "refusal_other"}.get(fixture, fixture)
    if kind not in STAGES and kind != "panic_draw":
        kind = "natural"
    steps = {"early": 0, "no_refs": 1, "narrow": 1, "sourced": 3}.get(fixture, 4)
    signed = fixture in ("confirmation", "known")
    purpose = "confirmation" if fixture == "confirmation" else "survey" if signed else "rehearsal"
    run = Run(root, kinds=(kind,), steps=steps, purpose=purpose, signed=signed)
    if fixture == "broken_ending":
        run.games[0]["ending"] = run.stops[0]["ending"] = dict(
            classification="natural", outcome="draw", code="natural_game_over",
            winner=None, reward=[0, 0], reason="ok")
    elif fixture == "draft":
        run.deal["approvals"] = [dict(name="test", sha256=DUMMY)]
        run.permit["approvals"] = hand_profile()
    elif fixture == "empty":
        run.stops.clear()
        run.games[0]["ending"] = dict(classification="natural", outcome="draw", code="natural_game_over",
                                      winner=None, reward=[0, 0], reason="ok")
    elif fixture == "unpinned":
        run.permit["executable_sha256"] = None
    elif fixture == "token":
        stop = run.stops[0]
        stop["menu"][0]["source"] = ref(500)
        stop["refs"][0] = reference("menu", 0, "source", 500, "Token", "Live")
        stop["cards"] = sorted(stop["cards"] + ["Token"])
    elif fixture == "group":
        run.ledger[-1]["decision"]["substeps"] = 2
        run.ledger[-1]["after"]["physical_decisions"] = 3
        run.games[0]["counters"]["physical_decisions"] = 3
        run.stops[0]["decision"].update(substep=1, substeps=2, physical_decision=3)
    elif fixture == "initial":
        run.stops[0]["decision"]["substeps"] = 2
    elif fixture == "terminal_limit":
        run.stops[0]["decision"] = run.stops[0]["decision"].copy()
    elif fixture == "sourced":
        stop = run.stops[0]
        stop["last_applied"] = dict(stop["last_applied"], source=stop["last_applied"]["source"].copy())
    return run
