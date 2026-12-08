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


def read_set_entry(man: dict) -> dict:
    return {"kind": "m5_read_set", "namespace": man["namespace"], "run": man["run"], "set": man["set"],
            "plan_set_sha256": man["plan_set_sha256"], "units": man["units"], "reserved": man["reserved"],
            "replaces": man["replaces"], "retired": man["retired"], "panel_sha256": man["panel_sha256"],
            "tripwire": {"mode": "full", "baseline": {"run": "census-b-r3"}}}


def write_manifest(root: Path, man: dict) -> Path:
    set_dir = root / man["namespace"] / man["run"] / man["set"]
    set_dir.mkdir(parents=True)
    (set_dir / "manifest.json").write_bytes(read_plans.serialize(man).encode("utf-8"))
    return set_dir


def parity_case(name: str) -> dict:
    doc = json.loads(PARITY_CASES.read_text(encoding="utf-8"))
    return next(json.loads(case["manifest_json"]) for case in doc["cases"] if case["name"] == name)


class DoseM5RestartReservationsTest(unittest.TestCase):
    """D11.5 item 4 and D11.8 item 1: a restart lineage n reads on dose-m5 v<n> at units [32(n-1), 32n),
    and a set interrupted on the stopped lineage is replaced under -restart-<k>, retiring exactly its
    unused reserved units, with its lineage's restart entry and its own m5_read_set entry."""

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

    def tearDown(self):
        self.tmp.cleanup()

    def spec(self, *entries: dict) -> read_sets.M5ManifestSpec:
        raw = render_m5_manifest([{"kind": "d11_signed", "lead_branch": "lead"}, *entries])
        return read_sets.M5ManifestSpec(raw, hashlib.sha256(raw).hexdigest())

    def test_a_restart_retires_the_unused_units_of_its_interrupted_predecessor(self):
        read_sets.verify_d8_v3_against_root(
            self.root, self.restart,
            shakedown_manifest=self.spec({"kind": "restart", "lineage": 2}, read_set_entry(self.restart)))

    def test_a_restart_run_without_its_m5_binding_is_refused(self):
        for spec in (None, self.spec(read_set_entry(self.restart)),
                     self.spec({"kind": "restart", "lineage": 2})):
            with self.subTest(spec=spec is not None), self.assertRaises(read_sets.SetError):
                read_sets.verify_d8_v3_against_root(self.root, self.restart, shakedown_manifest=spec)

    def test_retired_must_equal_the_predecessors_unused_units(self):
        wrong = dict(self.restart, retired=[[7, 32]])
        wrong["plan_set_sha256"] = read_plans.plan_set_sha256(wrong["plans"])
        spec = self.spec({"kind": "restart", "lineage": 2}, read_set_entry(wrong))
        with self.assertRaisesRegex(read_sets.SetError, "unused reserved ranges"):
            read_sets.verify_d8_v3_against_root(self.root, wrong, shakedown_manifest=spec)

    def test_the_binding_must_equal_the_set_manifest(self):
        entry = read_set_entry(self.restart) | {"retired": [[6, 31]]}
        spec = self.spec({"kind": "restart", "lineage": 2}, entry)
        with self.assertRaisesRegex(read_sets.SetError, "retired differs"):
            read_sets.verify_d8_v3_against_root(self.root, self.restart, shakedown_manifest=spec)

    def test_an_interrupted_ordinal_must_be_replaced_not_read_fresh(self):
        fresh = parity_case("v2 dose-11, the last ordinal") | {"set": "dose-3"}
        fresh["prep_set"] = "dose-m5/v2/prep-dose-3/exec-0"
        spec = self.spec({"kind": "restart", "lineage": 2}, read_set_entry(fresh))
        with self.assertRaisesRegex(read_sets.SetError, "must use a -restart-<k> name"):
            read_sets.verify_d8_v3_against_root(self.root, fresh, shakedown_manifest=spec)

    def test_a_restart_lineage_reads_every_other_ordinal_fresh(self):
        # D11.5 item 4: the new lineage trains from B1 update 0, so ordinals that were not in
        # progress take their plain names on its fresh panel.
        fresh = parity_case("v2 dose-11, the last ordinal")
        spec = self.spec({"kind": "restart", "lineage": 2}, read_set_entry(fresh))
        read_sets.verify_d8_v3_against_root(self.root, fresh, shakedown_manifest=spec)

    def test_the_panel_digest_comes_from_the_sets_binding(self):
        # Gate 4 and item 5: a dose-m5 set's panel digest is its m5_read_set entry's, equal to its manifest.
        dose = parity_case("v2 dose-11, the last ordinal")
        spec = self.spec({"kind": "restart", "lineage": 2}, read_set_entry(dose))
        self.assertEqual(read_sets.resolve_pinned_panel(dose, None, spec), dose["panel_sha256"])
        self.assertEqual(read_sets.resolve_pinned_panel(dose, dose["panel_sha256"], spec), dose["panel_sha256"])
        with self.assertRaises(read_sets.SetError):
            read_sets.resolve_pinned_panel(dose, "f" * 64, spec)
        other = read_set_entry(dose) | {"panel_sha256": "f" * 64}
        with self.assertRaisesRegex(read_sets.SetError, "panel_sha256 differs"):
            read_sets.resolve_pinned_panel(dose, None, self.spec({"kind": "restart", "lineage": 2}, other))
        # Without M5-MANIFEST.md, a restart run's set has no binding at all.
        with self.assertRaises(read_sets.SetError):
            read_sets.verify_m5_read_binding(None, dose)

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


def write_ring(exec_dir: Path, rows: list[dict], *, stop: dict | None = None, watchdog: list[int] | None = None,
               ended: str = "complete") -> None:
    exec_dir.mkdir(parents=True)
    games = "".join(json.dumps(row, separators=(",", ":")) + "\n" for row in rows).encode("utf-8")
    (exec_dir / "games.jsonl").write_bytes(games)
    (exec_dir / "pilot_path.json").write_bytes(b"{}\n")
    (exec_dir / "timing.jsonl").write_bytes(b"")
    files = {"games.jsonl": hashlib.sha256(games).hexdigest(),
             "pilot_path.json": hashlib.sha256(b"{}\n").hexdigest()}
    if stop is not None:
        raw = (json.dumps(stop, indent=2) + "\n").encode("utf-8")
        (exec_dir / "stop.json").write_bytes(raw)
        files["stop.json"] = hashlib.sha256(raw).hexdigest()
    receipt = {"schema": dss.CALIBRATION_EXECUTION_SCHEMA, "namespace": "m5-calibration", "run": "v1",
               "execution": 0, "planned_games": 1024, "observed_games": len(rows), "ended": ended,
               "stop": None if stop is None else stop["kind"], "watchdog_halts": watchdog or [],
               "binary": "b" * 64, "pilot": {"kind": "checkpoint", "pin": "c" * 64, "decoding": "x"},
               "files": files}
    (exec_dir / "execution.json").write_bytes((json.dumps(receipt, indent=2) + "\n").encode("utf-8"))


class CalibrationA3Test(unittest.TestCase):
    """A3 (Opus review of PR1; M5 rulings item 3): D12's interruption comes only from the execution's own
    stop record, so a rate rule that fires on the last game voids the ring with all 1,024 games observed."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        # 11 halts of one stop kind in 1,024 games: the rate rule closes only with the window.
        self.rows = [ring_line(i, result="halt" if i % 97 == 5 else ("win" if (i * 7) % 3 else "loss"))
                     for i in range(1024)]

    def tearDown(self):
        self.tmp.cleanup()

    def summary(self, name: str, **kwargs) -> dict:
        exec_dir = self.root / name / "exec-0"
        write_ring(exec_dir, kwargs.pop("rows", self.rows), **kwargs)
        return dss.calibration_summary(exec_dir, resamples=200)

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

    def test_the_same_ring_without_a_stop_record_is_sized(self):
        out = self.summary("clean")
        self.assertEqual((out["observed"], out["halted"], out["completed"]), (1024, 11, 1013))
        self.assertIsNone(out["interruption"])
        self.assertFalse(out["void"])
        self.assertEqual(out["halt_share"], "11/1024")
        self.assertEqual(out["halted_by_stop_kind"], {"known": 11})
        self.assertEqual(out["q8"]["b1_updates"] + out["q8"]["k1_updates"], out["q8"]["switch_update"])

    def test_a_watchdog_halt_in_execution_0_voids_until_its_rerun(self):
        out = self.summary("watchdog", watchdog=[17])
        self.assertEqual(out["interruption"], "watchdog_rerun_pending")
        self.assertIsNone(out["q8"])

    def test_a_short_ring_reports_missing_games(self):
        stop = {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1",
                "execution": 0, "kind": "process_death", "game": 600, "observed_games": 600, "firing": None}
        out = self.summary("death", rows=self.rows[:600], stop=stop, ended="interrupted")
        self.assertEqual((out["observed"], out["missing"]), (600, 424))
        self.assertEqual(out["interruption"], "process_death")
        self.assertIsNone(out["summary"])
        self.assertIsNone(out["q8"])

    def test_a_tampered_or_unpinned_stop_record_is_refused(self):
        exec_dir = self.root / "tampered" / "exec-0"
        write_ring(exec_dir, self.rows)
        (exec_dir / "stop.json").write_bytes(b"{}\n")
        with self.assertRaises(ValueError):
            dss.calibration_summary(exec_dir, resamples=200)


if __name__ == "__main__":
    unittest.main()
