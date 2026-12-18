"""Unrated, in-memory Spellbench v2 interface regression. No tournament or training."""

from __future__ import annotations

import argparse
from collections import Counter
from contextlib import ExitStack
from hashlib import sha256
import json
from pathlib import Path
import sys

WITNESS = Path(__file__).resolve().parents[2] / "data/paper_v1/protocol_check_v1.json"
PINS = {
    "bridge": "275c23d189c99b0edeb5409c7cac343eb1bd28aee9578e465d08bd133dde7297",
    "catalog": "af8e1b914d76ed6d30318403c6d434fc4d3a651a68d7e37c79c9d09c68cc457e",
    "gorge": "4ea396d59a78033cb9e13576029e0b26690eea4248efd8904285cb2d453536ad",
    "registry": "42ddaff112267bb2554d1cdb5c09a7637c70f6f738bc4e21911b191fa7d19937",
}
SOURCES = "e9522690d4ee66f231db023010b2beb40fbaeea773569aca68263ecb98199ff9"
BUILDS = {
    "kernel": "92ec2393db34bea805a85991163458b9ff890f57",
    "gorge": "0be859f989edfc050ace2094f3821a1ac9312c51",
}
PROFILES = {
    "kernel": "4ca4e5105ef0b8e7f5349b4e53cf87f35729902c7224d67c6c3124c7c86da50b",
    "gorge": "807806a3b0b99689d3dd590ec09836ae5e1749301c316d9e0f60e97d6d6ce20c",
}
LISTS = {
    "Burn": "sha256:20e44003dba8100a83d84878c55f6736f1cb033ec76596a740cdbeb558b580c9",
    "Rally": "sha256:b1b414074a7081c963838b0b82d91b85ce0c46b324feab0a1f542aaabeca73ea",
}
CLOCK = dict(startup_ms=120000, game_start_ms=60000, bank_ms=600000,
             increment_ms=2000, max_decision_ms=60000, engine_step_ms=120000)
LIMITS = dict(max_decisions=10000, max_steps=100000, max_seat_decisions_per_turn=500,
              max_seat_decisions_per_game=4999, max_seat_steps_per_game=49999)
RULES = dict(opponent_decklist="visible", mulligan="none", starting_player="host_assigned",
             starting_seat="p0")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False,
                      ensure_ascii=False).encode()


def check_files(args):
    for name, expected in PINS.items():
        require(sha256(getattr(args, name).read_bytes()).hexdigest() == expected,
                f"unexpected {name} bytes")
    root = args.spellbench
    paths = [*root.glob("python/spellbench/**/*.py"), *root.glob("integrations/mtg_kernel/*.py")]
    digest = sha256()
    for path in sorted(p.relative_to(root).as_posix() for p in paths):
        digest.update(path.encode() + b"\0")
        digest.update(sha256((root / path).read_bytes().replace(b"\r\n", b"\n")).digest())
    require(digest.hexdigest() == SOURCES, "unexpected Spellbench modules or Kernel adapter")


def command(args, name):
    if name == "kernel":
        server = args.spellbench / "integrations/mtg_kernel/kernel_engine_v2.py"
        return [sys.executable, "-E", "-s", "-B", str(server), "--bridge", str(args.bridge),
                "--catalog", str(args.catalog), "--source-revision", BUILDS[name]]
    return [str(args.gorge), "-registry", str(args.registry), "-registry-sha256", PINS["registry"],
            "-source-revision", BUILDS[name], "-auto-pay"]


def configuration(cmd, decks):
    from spellbench.arena.config import TournamentConfig

    return TournamentConfig.from_json({
        "schema": "spellbench-tournament-config/v2", "tournament_dir": ".", "format": "pauper-bo1",
        "decks": [{"catalog_id": deck} for deck in decks], "engine": {"command": cmd},
        "bots": [{"name": "uniform", "version": "2.0.0", "type": "builtin", "seed": 0}],
        "pairs_per_matchup": 1, "stats_seed": 0, "bootstrap_replicates": 1000, "workers": 1,
        "rules": RULES, "extensions": [], "time_control": CLOCK, "limits": LIMITS,
    })


def payment(name, version, default):
    expected = {"kernel": ("pauper-v2.0.0", "engine_autopay"),
                "gorge": ("gorge-26257e0eda17/adapter-0.2.0/autopay", None)}
    require((version, default) == expected[name], f"{name} payment profile differs")


def preflight(args, name, public):
    from spellbench.arena import schedule

    cmd = command(args, name)
    pin = schedule.EnginePin()
    cases = []
    for i, decks in enumerate((tuple(LISTS), tuple(reversed(LISTS)))):
        cfg = configuration(cmd, decks)
        setup = schedule.preflight(cfg, public, pin=pin)
        context = schedule.schedule(cfg, public)[i]
        game = schedule.game_setup(cfg, setup, context, public)
        require(tuple(d.catalog_id for d in context.decks) == decks
                and [setup.decks[d].deck_id for d in context.decks] == [LISTS[d] for d in decks],
                "unexpected deck assignment")
        require(not setup.native_id_extensions and not game.rules.extensions
                and not game.rules.probe and all(game.rules.to_json()[k] == v for k, v in RULES.items()),
                "unexpected information rules")
        payment(name, setup.hello.engine.version, setup.hello.profile.engine_defaults["mana_payment"])
        require(setup.hello.engine.source_revision == BUILDS[name]
                and sha256(canonical(setup.hello.profile.to_json())).hexdigest() == PROFILES[name],
                "unrecognized engine profile")
        cases.append((cfg, setup, context, game))
    return cases


class Audit:
    """Observe RecordPeer exchanges without changing the transport or persisting player views."""

    def __init__(self, streams):
        self.streams = streams
        self.pending = None
        self.kinds = Counter()
        self.seats = Counter()
        self.rows = self.forced = self.pass_only = 0
        self.hash = sha256()
        self.terminal = None
        self.request = None
        self.issue = None

    def write(self, direction, payload):
        # Defer audit errors until the real host has classified the result.
        if self.issue is None:
            try:
                self.observe(direction, json.loads(payload))
            except (ValueError, TypeError, IndexError, KeyError) as error:
                self.issue = str(error)

    def observe(self, direction, message):
        if direction == "host_to_engine":
            require(self.request is None, "overlapping requests")
            self.request = message["request_id"]
            if message["request_type"] != "step":
                require(self.pending is None, "lost decision")
                return
            require(self.pending is not None, "step without menu")
            last, decision = self.pending
            self.pending = None
            seat = decision["acting_seat"]
            menu = decision["candidates"]
            require(bool(menu) and all(type(c["candidate_id"]) is int and c["candidate_id"] == i
                                       for i, c in enumerate(menu)), "invalid ordered menu")
            pick = self.streams[seat].next() % len(menu)
            expected = {"candidate_id": pick, "semantic_echo": menu[pick]["semantic"]}
            require(message["expected_step"] == last and canonical(message["selection"]) == canonical(expected),
                    "uniform pick or selected semantics differ")
            self.hash.update(sha256(canonical([last, seat, decision["context"], menu, expected])).digest())
            self.seats[seat] += 1
            self.kinds[decision["context"]["kind"]] += 1
            self.rows += len(menu)
            if len(menu) == 1:
                self.forced += 1
                self.pass_only += int(menu[0]["semantic"]["kind"] == "pass")
        else:
            require(direction == "engine_to_host" and self.request == message["request_id"],
                    "request/response mismatch")
            self.request = None
            if message["response_type"] == "decision":
                decision = message["seat_decision"]
                seat = decision["acting_seat"]
                view = decision["observation"]
                players = view["players"]
                require(not decision["extensions"] and seat == view["viewer"] and seat in self.streams
                        and len(players) == 2 and {p["seat"] for p in players} == {"p0", "p1"}
                        and all((isinstance(p["hand"], list) and len(p["hand"]) == p["hand_count"])
                                if p["seat"] == seat else p["hand"] is None for p in players),
                        "unexpected viewer, hand or extension")
                self.pending = message["step"], decision
            elif message["response_type"] == "terminal":
                self.terminal = message

    def summary(self, result):
        legal = (self.issue is None and self.request is None and self.pending is None
                 and self.terminal is not None and result.violation is None
                 and result.decisions_checked == result.step_count == sum(self.seats.values())
                 and self.terminal["classification"] == result.classification
                 and self.terminal["reason"] == result.reason
                 and self.terminal["outcome"] == result.outcome
                 and self.terminal["winner"] == result.winner
                 and self.terminal["step_count"] == result.step_count
                 and self.terminal["decision_count"] == result.decision_count)
        return dict(classification=result.classification, reason=result.reason, digest=result.game_digest,
                    steps=result.step_count, groups=result.decision_count, checked=result.decisions_checked,
                    seats=dict(self.seats), kinds=dict(self.kinds), rows=self.rows,
                    forced=self.forced, pass_only=self.pass_only, menus_sha256=self.hash.hexdigest(),
                    legal=legal, audit_error=self.issue, violation=result.violation is not None)


def play(case):
    from spellbench import wire
    from spellbench.arena.drivers import make_driver
    from spellbench.arena.engine_records import RecordPeer
    from spellbench.arena.schedule import EngineProcess
    from spellbench.builtins.uniform import SplitMix64
    from spellbench.host.game import play_game

    cfg, setup, context, game = case
    audit = Audit({s: SplitMix64(seed) for s, seed in zip(("p0", "p1"), game.agent_seeds, strict=True)})
    with ExitStack() as stack:
        peer = wire.SubprocessPeer(list(cfg.engine_command), timeout_s=cfg.time_control.startup_ms / 1000)
        engine = stack.enter_context(EngineProcess(peer=RecordPeer(peer, audit)))
        hello = engine.hello()
        require(hello == setup.hello, "engine hello drifted after preflight")
        seats = {}
        for seat, spec in context.seat_specs:
            driver = make_driver(spec, cfg.time_control)
            stack.callback(driver.close)
            seats[seat] = driver
        result = play_game(game, engine=engine, seats=seats)
    return audit.summary(result)


def compare(first, replay):
    same = first == replay
    accepted = same and first["classification"] == "natural" and first["legal"]
    return {**first, "replayed": same, "accepted": accepted,
            **({} if same else {"replay": replay})}


def verify(report, witness):
    require(set(report) == set(BUILDS), "missing engine")
    for name, result in report.items():
        games = result["games"]
        require([(g["p0"], g["p1"]) for g in games] == [tuple(LISTS), tuple(reversed(LISTS))],
                f"{name} seat assignments differ")
        require(all(g["accepted"] and g["replayed"] and g["legal"] and not g["violation"]
                    and g["classification"] == "natural" for g in games), "excluded game")
    require(canonical(report) == canonical(witness), "differs from pinned replay")


def execute(args):
    from spellbench.run_secret import RunSecret

    plan = {}
    report = {}
    for name in BUILDS:
        public = RunSecret(sha256(f"paper-protocol-check-v1/{name}".encode()).digest())
        cases = plan[name] = preflight(args, name, public)
        hello = cases[0][1].hello
        report[name] = dict(commitment=public.commitment(), engine=hello.engine.to_json(),
                            profile_sha256=sha256(canonical(hello.profile.to_json())).hexdigest(),
                            games=[dict(id=context.game_id, p0=context.decks[0].catalog_id,
                                        p1=context.decks[1].catalog_id) for _, _, context, _ in cases])
    if not args.preflight:
        for name, cases in plan.items():
            for row, case in zip(report[name]["games"], cases, strict=True):
                row.update(compare(play(case), play(case)))
        check_files(args)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("spellbench", *PINS):
        parser.add_argument("--" + key, type=Path, required=True)
    parser.add_argument("--preflight", action="store_true", help="only validate inputs, hello and resets")
    args = parser.parse_args()
    try:
        check_files(args)
        sys.path.insert(0, str(args.spellbench.resolve() / "python"))
        report = execute(args)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(canonical(report).decode())
    if not args.preflight:
        try:
            verify(report, json.loads(WITNESS.read_bytes()))
        except ValueError as error:
            print(error, file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
