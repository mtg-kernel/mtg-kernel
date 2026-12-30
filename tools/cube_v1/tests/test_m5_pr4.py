"""M5 PR4 fixtures-only tests: dose-m5 restart rules and their Python/Rust parity cases, restart
reservations on disk, the B1 referral under an undefined drop interval, the dose ordinal map, and
D12's interruption taken from the ring's own stop record (A3)."""

from __future__ import annotations

from fractions import Fraction
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
REPO = CUBE_V1_DIR.parent.parent
sys.path.insert(0, str(CUBE_V1_DIR))

import deal  # noqa: E402
import deck_signal_summary as dss  # noqa: E402
import read_plans  # noqa: E402
import read_sets  # noqa: E402
import readers  # noqa: E402

PARITY_CASES = REPO / "mtg-kernel" / "tests" / "fixtures" / "cube_v1" / "dose_m5_restart_cases.json"
Q8_S_0_09 = (
    '{"spread":"3242591731706757/36028797018963968","f_raw":"324518553658426726783156020576256/'
    '262860028463325629238805986426225","f":"324518553658426726783156020576256/262860028463325629238805986426225"}'
)


def python_verdict(man: dict) -> bool:
    """What read_sets.load_manifest checks of a manifest's own bytes (no directory)."""
    try:
        read_plans.check_run(man["namespace"], man["run"])
        read_plans.check_set_name(man["namespace"], man["family"], man["set"])
        for r in [man["units"]] + ([man["reserved"]] if man["reserved"] is not None else []) + man["retired"]:
            if not (len(r) == 2 and 0 <= r[0] < r[1]):
                raise read_plans.PlanError("invalid range")
        read_plans.check_d8_v3_manifest_shape(man)
        if man["plan_set_sha256"] != read_plans.plan_set_sha256(man["plans"]):
            raise read_plans.PlanError("plan_set_sha256")
    except read_plans.PlanError:
        return False
    return True


class DoseM5ParityTest(unittest.TestCase):
    """M5 rulings, 2026-12-08 item 5 condition: the Python and Rust validators agree on every new
    dose-m5 case. The Rust half (cube_read_plan_v1 tests) reads the same fixture file."""

    def test_every_shared_case_gets_its_verdict(self):
        doc = json.loads(PARITY_CASES.read_text(encoding="utf-8"))
        self.assertEqual(doc["schema"], "mtg-kernel-m5-dose-restart-parity/v1")
        self.assertGreaterEqual(len(doc["cases"]), 20)
        self.assertTrue(any(case["valid"] for case in doc["cases"]))
        self.assertTrue(any(not case["valid"] for case in doc["cases"]))
        for case in doc["cases"]:
            with self.subTest(case["name"]):
                self.assertEqual(python_verdict(json.loads(case["manifest_json"])), case["valid"])

    def test_dose_m5_runs_take_v_n_and_d8_namespaces_keep_their_rules(self):
        self.assertEqual(read_plans.check_run("dose-m5", "v4"), "v4")
        with self.assertRaises(read_plans.PlanError):
            read_plans.check_run("panel-k1", "v2")
        self.assertNotIn("dose-m5", read_plans.D8_RESTART_NAMESPACES)
        self.assertIn("dose-m5", read_plans.RESTART_NAMESPACES)


def render_m5_manifest(entries: list[dict]) -> bytes:
    """M5-MANIFEST.md bytes in D0's entry syntax, each entry's prefix_sha256 over the bytes before it."""
    out = b""
    for seq, entry in enumerate(entries, 1):
        body = {"seq": seq, "kind": entry["kind"], "time_et": "2026-12-08 01:00 ET",
                "prefix_sha256": hashlib.sha256(out).hexdigest(), "files": {}}
        body.update({k: v for k, v in entry.items() if k != "kind"})
        text = json.dumps(body, separators=(",", ":"), sort_keys=True)
        out += f"## Entry {seq}: {entry['kind']}\n\n```json\n{text}\n```\n".encode("utf-8")
    return out


# PR4 round A3 item 3: typed like the Rust entries (CensusBaselinePin, PilotPin), every field present.
CENSUS = {"run": "census-b-r3", "summary_sha256": "1" * 64, "manifest_sha256": "1a" * 32,
          "build_sha256": "1b" * 32, "fence_sha256": "1c" * 32, "authorization_sha256": "1d" * 32}
P1_PIN = {"checkpoint_sha256": "2" * 64, "after_state_sha256": "2a" * 32, "card_database_sha256": "2b" * 32,
          "table_sha256": "2c" * 32, "training_math": "m3", "source_binary_sha256": "2d" * 32,
          "decoding": "sample-temp1-wide-v1"}
P1_CONFIG = "3" * 64
Q8_RECORD = dss.q8_sizing(3242591731706757 / 36028797018963968, observed=1024, halted=0,
                          interruption=None).to_record()


def read_set_entry(man: dict) -> dict:
    """A set's m5_read_set binding: its manifest fields, Full mode on the census, and P1's identity."""
    return {"kind": "m5_read_set", "namespace": man["namespace"], "run": man["run"], "set": man["set"],
            "plan_set_sha256": man["plan_set_sha256"], "units": man["units"], "reserved": man["reserved"],
            "replaces": man["replaces"], "retired": man["retired"], "panel_sha256": man["panel_sha256"],
            "tripwire": {"mode": "full", "baseline": CENSUS}, "pilot": P1_PIN, "config_sha256": P1_CONFIG}


def bound(man: dict) -> list[dict]:
    """The entries that bind a set: its run's m5_panel pin (when it reads the panel), then its binding."""
    panel = [{"kind": "m5_panel", "run": man["run"], "panel_sha256": man["panel_sha256"]}]
    return (panel if man["panel_sha256"] is not None else []) + [read_set_entry(man)]


def restart(lineage: int, signed: bool = True) -> dict:
    entry = {"kind": "restart", "lineage": lineage, "initial_state_sha256": "4" * 64}
    return entry | ({"signature_line": "Research lead, restart authorized"} if signed else {})


def write_manifest(root: Path, man: dict) -> Path:
    set_dir = root / man["namespace"] / man["run"] / man["set"]
    set_dir.mkdir(parents=True)
    (set_dir / "manifest.json").write_bytes(read_plans.serialize(man).encode("utf-8"))
    return set_dir


def parity_case(name: str) -> dict:
    doc = json.loads(PARITY_CASES.read_text(encoding="utf-8"))
    return next(json.loads(case["manifest_json"]) for case in doc["cases"] if case["name"] == name)


def m5_spec(directory: Path, *entries: dict, name: str = "M5-MANIFEST.md") -> read_sets.M5ManifestSpec:
    """A pinned M5-MANIFEST.md through Gate 4 plus `entries`, written to `directory` with the signed notes
    of its signed entries beside it (D0's rule: entry-<seq>.note.md holds the signature line)."""
    base = [{"kind": "d11_signed", "lead_branch": "lead"},
            {"kind": "m5_census", "census": CENSUS, "scope": "drafted", "drafted_blocks": 15,
             "drafted_games": 200004, "accepted": True},
            {"kind": "m5_pilot", "role": "p1", "pin": P1_PIN, "config_sha256": P1_CONFIG},
            {"kind": "m5_sizing", "q8": Q8_RECORD, "initial_state_sha256": "5" * 64}]
    rendered = []
    directory.mkdir(parents=True, exist_ok=True)
    for seq, entry in enumerate(base + list(entries), 1):
        if "signature_line" in entry:
            note = f"Restart note.\n{entry['signature_line']}\n".encode("utf-8")
            (directory / f"entry-{seq}.note.md").write_bytes(note)
            entry = entry | {"note_path": f"entry-{seq}.note.md",
                             "note_sha256": hashlib.sha256(note).hexdigest()}
        rendered.append(entry)
    raw = render_m5_manifest(rendered)
    path = directory / name
    path.write_bytes(raw)
    return read_sets.M5ManifestSpec(path, hashlib.sha256(raw).hexdigest())


class DoseM5RestartReservationsTest(unittest.TestCase):
    """D11.5 item 4 and D11.8 item 1: a restart lineage n reads on dose-m5 v<n> at units [32(n-1), 32n),
    and a set interrupted on the stopped lineage is replaced under -restart-<k>, retiring exactly its
    unused reserved units, with its lineage's signed restart entry and its own m5_read_set entry (PR4 round
    A2 finding 5: the same rules as the Rust launcher's)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        interrupted = parity_case("v1 dose-0 fresh") | {"set": "dose-3"}
        interrupted["prep_set"] = "dose-m5/v1/prep-dose-3/exec-0"
        interrupted["executions"] = [{"execution": 0, "reason": "first", "expired_games": [],
                                      "binary": "b" * 64, "platform": "x86_64-linux"}]
        set_dir = write_manifest(self.root, interrupted)
        timing = set_dir / "exec-0" / "timing"
        timing.mkdir(parents=True)
        for pod in range(6):  # pods 0..5 started; execution 0 left no receipt
            (timing / f"pod-{pod}.jsonl").write_bytes(b"")
        self.restart = parity_case("v2 restart of an interrupted v1 ordinal")
        self.seq = 0

    def tearDown(self):
        self.tmp.cleanup()

    def spec(self, *entries: dict) -> read_sets.M5ManifestSpec:
        self.seq += 1
        return m5_spec(self.root / "records" / str(self.seq), *entries)

    def test_a_restart_retires_the_unused_units_of_its_interrupted_predecessor(self):
        read_sets.verify_d8_v3_against_root(
            self.root, self.restart, shakedown_manifest=self.spec(restart(2), *bound(self.restart)))

    def test_a_restart_run_without_its_m5_binding_is_refused(self):
        for name, spec in (("no manifest", None), ("no restart entry", self.spec(*bound(self.restart))),
                           ("no binding", self.spec(restart(2))),
                           ("an unsigned restart stub", self.spec(restart(2, signed=False), *bound(self.restart)))):
            with self.subTest(name), self.assertRaises(read_sets.SetError):
                read_sets.verify_d8_v3_against_root(self.root, self.restart, shakedown_manifest=spec)

    def test_a_v1_set_without_its_binding_is_refused(self):
        # Round A2 finding 5: v1 is no exemption.
        fresh = parity_case("v1 dose-0 fresh")
        with self.assertRaisesRegex(read_sets.SetError, "bound by the pinned M5-MANIFEST.md"):
            read_sets.verify_m5_read_binding(None, fresh)
        with self.assertRaisesRegex(read_sets.SetError, "exactly one m5_read_set entry"):
            read_sets.verify_m5_read_binding(self.spec(), fresh)
        read_sets.verify_m5_read_binding(self.spec(*bound(fresh)), fresh)

    def test_the_binding_names_the_census_and_p1(self):
        fresh = parity_case("v1 dose-0 fresh")
        panel = bound(fresh)[0]
        for key, value, message in (
                ("tripwire", {"mode": "full", "baseline": CENSUS | {"run": "census-b-r9"}}, "Full mode on the Gate 2"),
                ("tripwire", {"mode": "q9"}, "Full mode on the Gate 2"),
                ("pilot", P1_PIN | {"checkpoint_sha256": "6" * 64}, "P1's pin and config"),
                ("config_sha256", "7" * 64, "P1's pin and config")):
            with self.subTest(key=key, value=value):
                spec = self.spec(panel, read_set_entry(fresh) | {key: value})
                with self.assertRaisesRegex(read_sets.SetError, message):
                    read_sets.verify_m5_read_binding(spec, fresh)

    def test_a_k2_phase_read_is_refused_until_pr5(self):
        # Round A2 finding 1: ordinal 11 of the S = 0.09 map is k2-256.
        k2 = parity_case("v2 dose-11, the last ordinal")
        with self.assertRaisesRegex(read_sets.SetError, "K2-phase read"):
            read_sets.verify_m5_read_binding(self.spec(restart(2), *bound(k2)), k2)

    def test_retired_must_equal_the_predecessors_unused_units(self):
        wrong = dict(self.restart, retired=[[7, 32]])
        wrong["plan_set_sha256"] = read_plans.plan_set_sha256(wrong["plans"])
        spec = self.spec(restart(2), *bound(wrong))
        with self.assertRaisesRegex(read_sets.SetError, "unused reserved ranges"):
            read_sets.verify_d8_v3_against_root(self.root, wrong, shakedown_manifest=spec)

    def test_the_binding_must_equal_the_set_manifest(self):
        entries = bound(self.restart)
        entries[-1] = entries[-1] | {"retired": [[6, 31]]}
        spec = self.spec(restart(2), *entries)
        with self.assertRaisesRegex(read_sets.SetError, "retired differs"):
            read_sets.verify_d8_v3_against_root(self.root, self.restart, shakedown_manifest=spec)

    def test_an_interrupted_ordinal_must_be_replaced_not_read_fresh(self):
        fresh = parity_case("v2 dose-11, the last ordinal") | {"set": "dose-3"}
        fresh["prep_set"] = "dose-m5/v2/prep-dose-3/exec-0"
        spec = self.spec(restart(2), *bound(fresh))
        with self.assertRaisesRegex(read_sets.SetError, "must use a -restart-<k> name"):
            read_sets.verify_d8_v3_against_root(self.root, fresh, shakedown_manifest=spec)

    def test_a_restart_lineage_reads_every_other_ordinal_fresh(self):
        # D11.5 item 4: the new lineage trains from B1 update 0, so ordinals that were not in
        # progress take their plain names on its fresh panel (here k1-160, ordinal 5).
        fresh = parity_case("v2 dose-11, the last ordinal") | {"set": "dose-5"}
        fresh["prep_set"] = "dose-m5/v2/prep-dose-5/exec-0"
        spec = self.spec(restart(2), *bound(fresh))
        read_sets.verify_d8_v3_against_root(self.root, fresh, shakedown_manifest=spec)

    def test_the_panel_digest_is_the_lineages_own_m5_panel_pin(self):
        # Part B with round A2 finding 6: a dose-m5 set reads its run's one m5_panel pin, pinned before
        # its binding; a restart lineage's fresh panel is never compared with v1's declaration digest.
        dose = parity_case("v2 dose-11, the last ordinal") | {"set": "dose-5"}
        dose["prep_set"] = "dose-m5/v2/prep-dose-5/exec-0"
        spec = self.spec(restart(2), *bound(dose))
        self.assertEqual(read_sets.resolve_pinned_panel(dose, None, spec), dose["panel_sha256"])
        self.assertEqual(read_sets.resolve_pinned_panel(dose, "f" * 64, spec), dose["panel_sha256"])
        v1 = parity_case("v1 dose-0 fresh")
        v1_spec = self.spec(*bound(v1))
        with self.assertRaises(read_sets.SetError):
            read_sets.resolve_pinned_panel(v1, "f" * 64, v1_spec)
        panel, binding = bound(dose)
        for name, entries in (
                ("no m5_panel", [binding]),
                ("another digest", [panel | {"panel_sha256": "f" * 64}, binding]),
                ("pinned after the binding", [binding, panel]),
                ("pinned twice", [panel, panel, binding])):
            with self.subTest(name), self.assertRaises(read_sets.SetError):
                read_sets.resolve_pinned_panel(dose, None, self.spec(restart(2), *entries))

    def test_the_manifest_writer_runs_the_m5_checks(self):
        # Round A2 finding 5: publication applies the same binding and history checks.
        (self.root / "w" / "dose-m5" / "v1" / "dose-0").mkdir(parents=True)
        with self.assertRaisesRegex(read_sets.SetError, "bound by the pinned M5-MANIFEST.md"):
            read_plans.write_set(self.root / "w", parity_case("v1 dose-0 fresh"), {})
        self.assertFalse((self.root / "w" / "dose-m5" / "v1" / "dose-0" / "manifest.json").exists())

    def test_a_d8_shakedown_manifest_never_binds_a_dose_m5_set(self):
        with self.assertRaisesRegex(read_sets.SetError, "bound by M5-MANIFEST.md"):
            read_sets.verify_d8_v3_against_root(self.root, self.restart,
                                                shakedown_manifest=(b"x", "0" * 64))


class ReadTripwireVoidTest(unittest.TestCase):
    """M5 rulings item 4: a dose execution whose Full-mode window fired ends "interrupted" with a typed
    exec-<e>/tripwire.json; the reader's void reason names the rule and the game."""

    def test_the_void_reason_names_the_firing(self):
        with tempfile.TemporaryDirectory() as tmp:
            exec_dir = Path(tmp)
            self.assertIn("restarts in its restart set", read_sets._interruption(exec_dir, "x"))
            record = {"schema": read_sets.READ_TRIPWIRE_SCHEMA, "namespace": "dose-m5", "run": "v1",
                      "set": "dose-3", "execution": 0, "planned_games": 2048, "observed_games": 2048,
                      "game": 2047, "pod_index": 31, "pod_game": 63,
                      "firing": {"window": 0, "rule": {"target": "stop_kind", "stop_kind": "known", "min_games": 5,
                                                       "rate_threshold_bits": 1}, "games": 11,
                                 "denominator": 2048, "observed_rate_bits": 2}}
            (exec_dir / "tripwire.json").write_text(json.dumps(record), encoding="utf-8")
            reason = read_sets._interruption(exec_dir, "execution 0 was interrupted")
            self.assertIn("Full-mode A2.5 firing (stop_kind 'known') at logical game 2047", reason)
            self.assertIn("pod 31, game 63", reason)
            (exec_dir / "tripwire.json").write_text(json.dumps({"schema": "other"}), encoding="utf-8")
            with self.assertRaises(read_sets.SetError):
                read_sets._interruption(exec_dir, "x")


class B1ReferralTest(unittest.TestCase):
    """D11.5 item 2 (SC condition 12) and ruling 6: both negative completion bounds refer B1's final read
    even when the drop interval is undefined."""

    @staticmethod
    def unit_list(defined_drafts: int) -> list:
        """32 drafts of 8 pools, each pool 4 current and 4 initial games (win fractions; None halts).
        Defined drafts: current always loses, initial always wins. The others: current loses and every
        initial game halts, so drop has no pool difference there, the lower completion counts the halts
        as initial wins and the upper as initial losses."""
        loss, win = Fraction(0), Fraction(1)
        drafts = []
        for draft in range(32):
            initial = [win] * 4 if draft < defined_drafts else [None] * 4
            drafts.append([([loss] * 4, list(initial)) for _ in range(8)])
        return drafts

    def referral(self, defined_drafts: int, label: str = "b1-159") -> dict:
        unit_list = self.unit_list(defined_drafts)
        series = {sc: [readers.stat_paired(u, sc) for u in unit_list] for sc in readers.SCORINGS}
        boot = readers.bootstrap(series, "dose-m5", readers.A6_SIGNED_RESAMPLES, readers.A6_SIGNED_LEVEL)
        mark = {"kind": "dose", "label": label, "ordinal": 3}
        return readers.dose_referral(boot, mark, "b1-159")

    def test_both_negative_completion_bounds_refer_with_undefined_drop(self):
        out = self.referral(6)
        self.assertFalse(out["drop_interval_defined"])
        self.assertTrue(out["both_completion_uppers_below_zero"])
        self.assertLess(Fraction(out["upper_95_lower_completion"]["exact"]), 0)
        self.assertLess(Fraction(out["upper_95_upper_completion"]["exact"]), 0)
        self.assertTrue(out["b1_final"])
        self.assertTrue(out["refer_to_lead"])

    def test_only_b1_final_mark_refers(self):
        out = self.referral(6, label="b1-120")
        self.assertTrue(out["both_completion_uppers_below_zero"])
        self.assertFalse(out["refer_to_lead"])

    def test_an_upper_completion_at_zero_does_not_refer(self):
        # With one defined draft, over a third of the resamples draw none of it: the upper
        # completion's 97.5th percentile is exactly 0, which is not strictly below 0.
        out = self.referral(1)
        self.assertFalse(out["drop_interval_defined"])
        self.assertEqual(Fraction(out["upper_95_upper_completion"]["exact"]), 0)
        self.assertFalse(out["both_completion_uppers_below_zero"])
        self.assertFalse(out["refer_to_lead"])


class DoseOrdinalMapTest(unittest.TestCase):
    """Rulings 4 and 6: the map is a pure function of the Q8 record (Rust: M5Sizing::dose_ordinals)."""

    def test_s_0_09_map(self):
        q8 = dss.q8_sizing(3242591731706757 / 36028797018963968, observed=1024, halted=0, interruption=None)
        marks = q8.dose_ordinals()
        self.assertEqual([m["label"] for m in marks], [
            "b1-40", "b1-80", "b1-120", "b1-159", "k1-80", "k1-160", "k1-240", "k1-317",
            "k2-64", "k2-128", "k2-192", "k2-256"])
        self.assertEqual([m["ordinal"] for m in marks], list(range(12)))
        self.assertEqual(q8.b1_referral_ordinal, 3)

    def test_every_f_gives_four_marks_a_phase(self):
        for spread in (0.05, 0.0707, 0.1, 0.12, 0.2, 1.0):
            q8 = dss.q8_sizing(spread, observed=1024, halted=0, interruption=None)
            phases = [m["phase"] for m in q8.dose_ordinals()]
            self.assertEqual(phases, ["b1"] * 4 + ["k1"] * 4 + ["k2"] * 4, spread)


def ring_line(index: int, *, result: str, run: str = "v1", execution: int = 0) -> dict:
    """A D12 line on DN part B's 32-deck ring; `result` is the anchor's "win", "loss" or "halt"."""
    matchup, within = divmod(index, 8)
    deal, seat = divmod(within, 2)
    anchor, other = matchup // 4, (matchup // 4 + matchup % 4 + 1) % 32
    seat_decks = [anchor, other] if seat == 0 else [other, anchor]
    row = {
        "schema": dss.CALIBRATION_LINE_SCHEMA, "part": "B", "run": run, "execution": execution, "index": index,
        "matchup": matchup, "matchup_decks": [anchor, other], "deal": deal, "seat": seat,
        "seat_decks": seat_decks, "kinds": ["C", "C"], "colours": ["WU", "BR"], "game_seed": index,
        "env_seed": index, "episode": matchup * 4 + deal, "decks": [[100 + seat_decks[0]], [100 + seat_decks[1]]],
        "driver_decisions": 50, "physical_decisions": 40, "policy_steps": 60, "last_action_source": None,
        "recent_action_source": None, "first_player_seat": 0, "last_acting_seat": 1, "last_acting_arm": "other",
    }
    if result == "halt":
        row.update(end={"kind": "terminal", "code": "engine_halted", "classification": "engine_halted",
                        "reason": "known"}, completed=False, stop_kind="known", winner_player=None, draw=False,
                   score=None)
    else:
        winner = seat if result == "win" else 1 - seat
        row.update(end={"kind": "natural", "winner_seat": winner, "reason": "life"}, completed=True,
                   stop_kind=None, winner_player=winner, draw=False,
                   score=[1.0, 0.0] if winner == 0 else [0.0, 1.0])
    return row


def sample_game(namespace: str, run: str, pod: int, game: int) -> bool:
    """m4-interfaces/v3 section 4's preselection at denominator 16 (Rust is_pilot_sample_game)."""
    return deal.seed(["pilot-sample", namespace, run, pod, game]) % 16 == 0


def ring_sidecar(rows: list[dict], run: str = "v1") -> dict:
    """The ring's pilot-path sidecar over `rows`: its preselected games, each with 50 null decisions."""
    sampled = sum(1 for row in rows if sample_game("m5-calibration", run, 0, row["index"]))
    return {"schema": "mtg-kernel-cube-pilot-path/v1", "namespace": "m5-calibration", "run": run,
            "segment": None, "update": None, "pilot": P1_INFO, "sample_denom": 16, "total_games": len(rows),
            "sampled_games": sampled, "sampled_attempts": sampled, "sampled_decisions": 50 * sampled,
            "sampled_refused_decisions": 0, "offered_decisions_null": 0, "offered_actions_null": 0,
            "chosen_null": 50 * sampled, "offered_decisions_by_card": {}, "offered_actions_by_card": {},
            "chosen_by_card": {}}


P1_INFO = {"kind": "checkpoint", "pin": "c" * 64, "decoding": "sample-temp1-wide-v1"}
# PR4 round A3 item 5: the identities the launcher admits, which reporting compares as values.
ADMITTED = {"binary": "b" * 64, "pilot": P1_INFO}


def write_ring(exec_dir: Path, rows: list[dict], *, stop: dict | None = None, ended: str = "complete",
               watchdog: str | None = None, timing: bool = True, execution: int = 0) -> None:
    """One whole ring execution in `exec_dir` (`<run>/exec-<e>`), as the Rust launcher writes it."""
    exec_dir.mkdir(parents=True)
    games = "".join(json.dumps(row, separators=(",", ":")) + "\n" for row in rows).encode("utf-8")
    (exec_dir / "games.jsonl").write_bytes(games)
    side = (json.dumps(ring_sidecar(rows), indent=2) + "\n").encode("utf-8")
    (exec_dir / "pilot_path.json").write_bytes(side)
    if timing:
        (exec_dir / "timing.jsonl").write_bytes(b"")
    files = {"games.jsonl": hashlib.sha256(games).hexdigest(), "pilot_path.json": hashlib.sha256(side).hexdigest()}
    if stop is not None:
        raw = (json.dumps(stop, indent=2) + "\n").encode("utf-8")
        (exec_dir / "stop.json").write_bytes(raw)
        files["stop.json"] = hashlib.sha256(raw).hexdigest()
    halts = [row["index"] for row in rows if row["stop_kind"] == "watchdog_seconds"]
    if watchdog is None:
        kind = None if stop is None else stop["kind"]
        watchdog = (kind if kind in ("hang", "watchdog_stop")
                    else "rerun_pending" if ended == "complete" and halts else "none")
    receipt = {"schema": dss.CALIBRATION_EXECUTION_SCHEMA, "namespace": "m5-calibration", "run": "v1",
               "execution": execution, "planned_games": 1024, "observed_games": len(rows), "ended": ended,
               "stop": None if stop is None else stop["kind"], "watchdog_halts": halts, "watchdog": watchdog,
               "binary": "b" * 64, "pilot": P1_INFO, "files": files}
    (exec_dir / "execution.json").write_bytes((json.dumps(receipt, indent=2) + "\n").encode("utf-8"))


def expiring(row: dict) -> dict:
    """`row` ended on a watchdog expiry."""
    return row | {"end": {"kind": "terminal", "code": "watchdog", "classification": "watchdog",
                          "reason": "watchdog_seconds"}, "completed": False, "stop_kind": "watchdog_seconds",
                  "winner_player": None, "draw": False, "score": None}


class CalibrationA3Test(unittest.TestCase):
    """A3 (Opus review of PR1; M5 rulings item 3) and PR4 round A2 finding 8: D12's interruption comes only
    from the execution's own stop record, the whole execution is validated, a watchdog outcome is explicit,
    and only a standing ring, labelled as P1's, publishes spread estimates."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        # 11 halts of one stop kind in 1,024 games: the rate rule closes only with the window.
        self.rows = [ring_line(i, result="halt" if i % 97 == 5 else ("win" if (i * 7) % 3 else "loss"))
                     for i in range(1024)]

    def tearDown(self):
        self.tmp.cleanup()

    def exec_dir(self, name: str) -> Path:
        return self.root / name / "v1" / "exec-0"

    def summary(self, name: str, **kwargs) -> dict:
        exec_dir = self.exec_dir(name)
        write_ring(exec_dir, kwargs.pop("rows", self.rows), **kwargs)
        return dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)

    def test_a_rate_firing_with_every_game_observed_voids_the_ring(self):
        stop = {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1",
                "execution": 0, "kind": "tripwire", "game": 1023, "observed_games": 1024,
                "firing": {"window": 0, "rule": {"target": "stop_kind", "stop_kind": "known", "min_games": 5,
                                                 "rate_threshold_bits": 4572414629676717179},
                           "games": 11, "denominator": 1024, "observed_rate_bits": 0}}
        out = self.summary("fired", stop=stop, ended="interrupted")
        self.assertEqual(out["observed"], 1024)
        self.assertEqual(out["missing"], 0)
        self.assertEqual(out["interruption"], "tripwire")
        self.assertTrue(out["void"])
        self.assertIsNone(out["q8"])
        # Finding 8: a void ring publishes no spread estimates.
        self.assertIsNone(out["summary"])

    def test_the_same_ring_without_a_stop_record_is_sized_as_p1s(self):
        out = self.summary("clean")
        self.assertEqual((out["observed"], out["halted"], out["completed"]), (1024, 11, 1013))
        self.assertIsNone(out["interruption"])
        self.assertFalse(out["void"])
        self.assertEqual(out["halt_share"], "11/1024")
        self.assertEqual(out["halted_by_stop_kind"], {"known": 11})
        self.assertEqual(out["q8"]["b1_updates"] + out["q8"]["k1_updates"], out["q8"]["switch_update"])
        self.assertIn("played by P1", out["summary"]["label"])
        self.assertNotIn("uniform", out["summary"]["label"])

    def test_a_watchdog_halt_in_execution_0_is_an_explicit_disposition_not_an_interruption(self):
        rows = list(self.rows)
        rows[17] = expiring(rows[17])
        out = self.summary("watchdog", rows=rows)
        self.assertIsNone(out["interruption"])
        self.assertEqual(out["watchdog"], "rerun_pending")
        self.assertEqual(out["void_reason"], "watchdog_rerun_pending")
        self.assertIsNone(out["q8"])
        self.assertIsNone(out["summary"])
        # The disposition is the receipt's own, explicit: one that disagrees with the rows is refused.
        exec_dir = self.exec_dir("watchdog-unrecorded")
        write_ring(exec_dir, rows, watchdog="none")
        with self.assertRaisesRegex(ValueError, "watchdog disposition"):
            dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)

    def test_a_short_ring_reports_missing_games(self):
        stop = {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1",
                "execution": 0, "kind": "process_death", "game": 600, "observed_games": 600, "firing": None}
        out = self.summary("death", rows=self.rows[:600], stop=stop, ended="interrupted")
        self.assertEqual((out["observed"], out["missing"]), (600, 424))
        self.assertEqual(out["interruption"], "process_death")
        self.assertIsNone(out["summary"])
        self.assertIsNone(out["q8"])

    def test_a_tampered_or_unpinned_stop_record_is_refused(self):
        exec_dir = self.exec_dir("tampered")
        write_ring(exec_dir, self.rows)
        (exec_dir / "stop.json").write_bytes(b"{}\n")
        with self.assertRaises(ValueError):
            dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)

    def test_the_whole_execution_is_validated(self):
        # Finding 8: timing is required, the receipt names this run's directory, and the sidecar is the rows'.
        exec_dir = self.exec_dir("no-timing")
        write_ring(exec_dir, self.rows, timing=False)
        with self.assertRaisesRegex(ValueError, "listing"):
            dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)
        exec_dir = self.root / "elsewhere" / "v2" / "exec-0"
        write_ring(exec_dir, self.rows)
        with self.assertRaisesRegex(ValueError, "this run's calibration receipt"):
            dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)
        exec_dir = self.exec_dir("sidecar")
        write_ring(exec_dir, self.rows)
        side = json.loads((exec_dir / "pilot_path.json").read_text(encoding="utf-8"))
        side["total_games"] = 1000
        raw = (json.dumps(side, indent=2) + "\n").encode("utf-8")
        (exec_dir / "pilot_path.json").write_bytes(raw)
        receipt = json.loads((exec_dir / "execution.json").read_text(encoding="utf-8"))
        receipt["files"]["pilot_path.json"] = hashlib.sha256(raw).hexdigest()
        (exec_dir / "execution.json").write_bytes((json.dumps(receipt, indent=2) + "\n").encode("utf-8"))
        with self.assertRaisesRegex(ValueError, "pilot_path.json disagrees"):
            dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)


W5_CUBE = REPO / "tools" / "w5" / "tests" / "fixtures" / "cube"
# The sha256 of the whole 32-unit dose-m5 panel `fixed_panel_text` builds; the Rust launcher test
# a4_the_fixed_dose_panel_has_the_committed_digest builds the same bytes (lead, 2026-12-08 15:36Z).
FIXED_PANEL_SHA256 = "82cf0abc1a8be8918954691b70f99157772dff145d564d44542dd3459977d67d"


def fixed_panel_text() -> str:
    """PR4 part B (the lead's cross-language panel check): the whole 32-unit dose-m5 panel of a fixed input,
    built by read_plans.assemble_panel. The input is committed files and fixed rules only: tools/w5's cube
    dealer pool (pool-v3.json) and constants; for unit u and seat s, the 45 card ids from position
    (8u + s) * 45 (mod the number of nonbasic cards) of the pool's sorted nonbasic ids, wrapping; each unit's
    output digest the sha256 of "unit-<u>"; and fixed pins and prep set digest."""
    pool_raw = (W5_CUBE / "pool-v3.json").read_bytes()
    constants_raw = (W5_CUBE / "constants.json").read_bytes()
    pool_doc = read_plans.strict_loads(pool_raw)
    constants_doc = read_plans.strict_loads(constants_raw)
    ids = sorted(card["card_id"] for card in pool_doc["spells"] + pool_doc["nonbasic_lands"])

    def pools(unit: int) -> list[list[int]]:
        out = []
        for seat in range(8):
            start = (unit * 8 + seat) * 45 % len(ids)
            out.append([ids[(start + k) % len(ids)] for k in range(45)])
        return out

    outputs = {unit: ({"draft": {"pools": pools(unit)}}, hashlib.sha256(f"unit-{unit}".encode()).hexdigest())
               for unit in range(32)}
    pins = {"binary": "01" * 32, "cube_list": "02" * 32, "fence_record": "03" * 32, "card_index": "04" * 32,
            "cube_table": "05" * 32}
    # Every card of the pool is in the pinned sources here, so the sources refuse nothing.
    index = {"card_ids": ids + [card["card_id"] for card in pool_doc["basics"]]}
    panel = read_plans.assemble_panel(
        "dose", "dose-m5", {"run": "v1", "units": [0, 32], "plan_set_sha256": "11" * 32}, 0, outputs,
        pins=pins, builders=None, pool_doc=pool_doc, constants_doc=constants_doc,
        pool_sha256=hashlib.sha256(pool_raw).hexdigest(), constants_sha256=hashlib.sha256(constants_raw).hexdigest(),
        card_index=(index, pins["card_index"]), cube_table=(index, pins["cube_table"]))
    return read_plans.serialize(panel)


class FixedPanelDigestTest(unittest.TestCase):
    """PR4 part B (the lead, 2026-12-08 15:36Z): one cheap cross-language check of a whole dose panel. The
    32-unit panel of a fixed input hashes to the committed digest, in Python here and in Rust
    (examples/cube_training_launcher/a4_tests.rs, a4_the_fixed_dose_panel_has_the_committed_digest)."""

    def test_the_fixed_panel_has_the_committed_digest(self):
        text = fixed_panel_text()
        panel = json.loads(text)
        self.assertEqual(len(panel["drafts"]), 32)
        self.assertTrue(all(len(d["opponents"]) == 8 and len(d["games"]) == 64 for d in panel["drafts"]))
        self.assertEqual(hashlib.sha256(text.encode("utf-8")).hexdigest(), FIXED_PANEL_SHA256)


class CalibrationRoundA3Test(unittest.TestCase):
    """PR4 round A3 item 5: reporting compares the admitted identities as values, reconciles execution 1's
    first expiry with execution 0 and its stop record, and knows the publisher's debris (item 6)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.rows = [ring_line(i, result="win" if (i * 7) % 3 else "loss") for i in range(1024)]

    def tearDown(self):
        self.tmp.cleanup()

    def test_a_complete_rerun_with_an_unresolved_halt_publishes_nothing(self):
        # Execution 0 completed with a watchdog halt; a complete execution 1 that also holds one has no stop
        # record naming its first expiry, so it is refused, never reported (no spread).
        run_dir = self.root / "unresolved" / "v1"
        rows0 = list(self.rows)
        rows0[17] = expiring(rows0[17])
        write_ring(run_dir / "exec-0", rows0)
        rows1 = [ring_line(i, result="win" if (i * 7) % 3 else "loss", execution=1) for i in range(1024)]
        rows1[17] = expiring(rows1[17])
        write_ring(run_dir / "exec-1", rows1, watchdog="none", execution=1)
        with self.assertRaisesRegex(ValueError, "not resolved by its stop record"):
            dss.calibration_summary(run_dir / "exec-1", resamples=200, admitted=ADMITTED)

    def test_a_rerun_that_met_an_expiry_never_ends_at_a_later_death(self):
        # PR4 round A4 item D (review item 7): the first event in logical game order decides. The rerun's rows
        # hold its expiry at game 17, so it ended there; a stop record naming a process death at game 18 (or a
        # second expiry before it) is refused. The Rust read_execution applies the same rule.
        run_dir = self.root / "death-after-expiry" / "v1"
        rows0 = list(self.rows)
        rows0[17] = expiring(rows0[17])
        write_ring(run_dir / "exec-0", rows0)
        rows1 = [ring_line(i, result="win" if (i * 7) % 3 else "loss", execution=1) for i in range(18)]
        rows1[17] = expiring(rows1[17])
        stop = {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1",
                "execution": 1, "kind": "process_death", "game": 18, "observed_games": 18, "firing": None}
        write_ring(run_dir / "exec-1", rows1, stop=stop, ended="interrupted", execution=1)
        with self.assertRaisesRegex(ValueError, "not resolved by its stop record"):
            dss.calibration_summary(run_dir / "exec-1", resamples=200, admitted=ADMITTED)
        # The same rows ended at the expiry, as the writer ends them, are read.
        hang = stop | {"kind": "hang", "game": 17}
        write_ring(self.root / "hang" / "v1" / "exec-0", rows0)
        write_ring(self.root / "hang" / "v1" / "exec-1", rows1, stop=hang, ended="watchdog_stop", execution=1)
        dss.calibration_summary(self.root / "hang" / "v1" / "exec-1", resamples=200, admitted=ADMITTED)

    def test_the_identities_are_compared_as_admitted_values(self):
        exec_dir = self.root / "identities" / "v1" / "exec-0"
        write_ring(exec_dir, self.rows)
        dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)
        for admitted in (ADMITTED | {"binary": "e" * 64}, ADMITTED | {"pilot": P1_INFO | {"pin": "f" * 64}},
                         ADMITTED | {"pilot": P1_INFO | {"decoding": "greedy"}}):
            with self.subTest(admitted=admitted), self.assertRaisesRegex(ValueError, "admitted"):
                dss.calibration_summary(exec_dir, resamples=200, admitted=admitted)

    def test_the_publishers_staging_name_beside_the_receipt_is_its_debris(self):
        exec_dir = self.root / "debris" / "v1" / "exec-0"
        write_ring(exec_dir, self.rows)
        (exec_dir / ".execution.json.tmp-7-0").write_bytes((exec_dir / "execution.json").read_bytes())
        dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)
        (exec_dir / ".execution.json.tmp-x").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "listing"):
            dss.calibration_summary(exec_dir, resamples=200, admitted=ADMITTED)


class StrictJsonTest(unittest.TestCase):
    """PR4 round A2 finding 9: Python reads every JSON input with the one strict reader."""

    def test_the_calibration_reader_refuses_nonfinite_constants(self):
        # PR4 round A3 item 5.
        for raw in (b'{"a":NaN}', b'{"a":-Infinity}', b'[Infinity]'):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                dss._strict_json(raw, "x")

    def test_the_readers_refuse_duplicate_members(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "manifest.json"
            path.write_bytes(b'{"schema":"x","schema":"y"}')
            with self.assertRaises(read_sets.SetError):
                read_sets._load(path)
            with self.assertRaises(ValueError):
                read_plans.load_json(path)

    def test_the_strict_reader_refuses_duplicates_and_constants(self):
        for raw in (b'{"a":1,"a":2}', b'{"a":{"b":1,"b":1}}', b'{"a":NaN}', b'[Infinity]'):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                read_plans.strict_loads(raw)


class ReferralFromQ8Test(unittest.TestCase):
    """PR4 round A2 finding 10: the B1 referral's mark comes from the lineage's pinned Q8 record."""

    def test_the_final_b1_mark_is_derived_from_the_pinned_record(self):
        with tempfile.TemporaryDirectory() as tmp:
            spec = m5_spec(Path(tmp))
            self.assertEqual(readers.lineage_b1_final_mark(spec, "v1")["label"], "b1-159")
            # A restart lineage with its own record refers on its own final mark.
            own = dss.q8_sizing(0.05, observed=1024, halted=0, interruption=None).to_record()
            spec2 = m5_spec(Path(tmp) / "2", restart(2) | {"q8": own})
            label = readers.lineage_b1_final_mark(spec2, "v2")["label"]
            self.assertEqual(label, f"b1-{own['b1_updates']}")
            with self.assertRaises(readers.ReadError):
                readers.lineage_b1_final_mark(None, "v1")

    def test_a_record_whose_marks_differ_from_its_sizes_is_refused(self):
        record = json.loads(json.dumps(Q8_RECORD))
        record["marks"]["b1"]["dose_reads"][-1] += 1
        with self.assertRaises(ValueError):
            dss.dose_ordinals_from_q8_record(record)


TYPED_FIRING = {"window": 0, "rule": {"target": "stop_kind", "stop_kind": "known", "min_games": 5,
                                     "rate_threshold_bits": None},
                "games": 5, "denominator": 4, "observed_rate_bits": None}


def canonical(doc: dict) -> bytes:
    """A record's canonical bytes (the Rust to_canonical_pretty_json), as PR4 round A4 requires."""
    return (json.dumps(doc, indent=2) + "\n").encode("utf-8")


class M5ExecutionAcceptanceTest(unittest.TestCase):
    """PR4 round A2 finding 7: reporting accepts a dose-m5 execution under the M5 rule: every pod's
    pilot-path sidecar against its record, and an interrupted execution's one cause."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.man = {"namespace": "dose-m5", "run": "v1", "set": "dose-0", "kind": "plans",
                    "plans": [{"pod_index": 0, "file": "plans/pod-0.json", "sha256": ""}]}
        set_dir = self.root / "dose-m5" / "v1" / "dose-0"
        (set_dir / "plans").mkdir(parents=True)
        plan = json.dumps({"games": [{"game": g} for g in range(4)]}).encode("utf-8")
        (set_dir / "plans" / "pod-0.json").write_bytes(plan)
        self.man["plans"][0]["sha256"] = hashlib.sha256(plan).hexdigest()
        self.exec_dir = set_dir / "exec-0"
        for folder in ("records", "timing", "pilot_path"):
            (self.exec_dir / folder).mkdir(parents=True)
        (self.exec_dir / "records" / "pod-0.json").write_bytes(b"{}")
        (self.exec_dir / "timing" / "pod-0.jsonl").write_bytes(b"")
        self.record = {"namespace": "dose-m5", "run": "v1", "pilot": P1_INFO, "status": "complete",
                       "games": [{"game": g, "attempts": [{"stop_kind": None}]} for g in range(4)], "stop": None}
        sampled = [g for g in range(4) if sample_game("dose-m5", "v1", 0, g)]
        self.side = {"schema": "mtg-kernel-cube-pilot-path/v1", "namespace": "dose-m5", "run": "v1",
                     "segment": None, "update": None, "pilot": P1_INFO, "sample_denom": 16, "total_games": 4,
                     "sampled_games": len(sampled), "sampled_attempts": len(sampled), "sampled_decisions": 0,
                     "sampled_refused_decisions": 0, "offered_decisions_null": 0, "offered_actions_null": 0,
                     "chosen_null": 0, "offered_decisions_by_card": {}, "offered_actions_by_card": {},
                     "chosen_by_card": {}}
        self.write_side(self.side)

    def tearDown(self):
        self.tmp.cleanup()

    def write_side(self, side: dict) -> None:
        (self.exec_dir / "pilot_path" / "pod-000000.json").write_bytes(canonical(side))

    def check(self, ended: str = "complete") -> None:
        rec = {"execution": 0, "plan_set_sha256": "p" * 64, "binary": "b" * 64, "ended": ended,
               "records": [{"pod_index": 0, "sha256": "s" * 64, "status": self.record["status"]}]}
        read_sets._m5_execution_checks(self.exec_dir, self.man, 0, rec, {0: self.record})

    def test_a_complete_execution_with_its_sidecars_is_accepted(self):
        self.check()

    def test_a_missing_or_disagreeing_sidecar_is_refused(self):
        self.write_side(self.side | {"total_games": 3})
        with self.assertRaisesRegex(read_sets.SetError, "sidecar disagrees"):
            self.check()
        (self.exec_dir / "pilot_path" / "pod-000000.json").unlink()
        with self.assertRaisesRegex(read_sets.SetError, "pilot_path holds other files"):
            self.check()

    def test_an_interrupted_execution_names_exactly_one_cause(self):
        with self.assertRaisesRegex(read_sets.SetError, "exactly one cause"):
            self.check("interrupted")
        tripwire = {"schema": read_sets.READ_TRIPWIRE_SCHEMA, "namespace": "dose-m5", "run": "v1",
                    "set": "dose-0", "execution": 0, "planned_games": 4, "observed_games": 4, "game": 3,
                    "pod_index": 0, "pod_game": 3, "firing": TYPED_FIRING}
        (self.exec_dir / "tripwire.json").write_bytes(canonical(tripwire))
        self.check("interrupted")
        # Round A3 item 3 (review item 6): the firing is typed at acceptance, never later in reporting.
        for firing in ({}, TYPED_FIRING | {"games": True}, TYPED_FIRING | {"rule": {"target": "card"}},
                       TYPED_FIRING | {"extra": 1}):
            (self.exec_dir / "tripwire.json").write_bytes(canonical(tripwire | {"firing": firing}))
            with self.assertRaisesRegex(read_sets.SetError, "firing"):
                self.check("interrupted")
        (self.exec_dir / "tripwire.json").write_bytes(canonical(tripwire))
        (self.exec_dir / "tripwire.json").write_bytes(canonical(tripwire | {"pod_game": 2}))
        with self.assertRaisesRegex(read_sets.SetError, "complete planned games"):
            self.check("interrupted")
        with self.assertRaisesRegex(read_sets.SetError, "names an interruption"):
            self.check("complete")
        (self.exec_dir / "tripwire.json").unlink()
        failure = {"schema": read_sets.READ_INTERRUPTION_SCHEMA, "namespace": "dose-m5", "run": "v1",
                   "set": "dose-0", "execution": 0, "kind": "publication_failure", "pod_index": 0,
                   "pod_games": 4}
        (self.exec_dir / "interruption.json").write_bytes(canonical(failure))
        self.check("interrupted")
        reason = read_sets._interruption(self.exec_dir, "execution 0 was interrupted")
        self.assertIn("publication failure after pod 0 finished its 4 games", reason)


if __name__ == "__main__":
    unittest.main()
