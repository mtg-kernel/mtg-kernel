"""M5 PR5 round 2 (Astra on c8283fb3e, findings 4 to 7; the lead's round 2 items 4 to 7), fixtures only:
Gate 5's signature needs its notes, dose plans carry their admitted pilot and mark, D14 under the signed
erratum with A6.18's power disclosure and screened constants, and pilot-path rollups that check each sidecar
and keep to one restart lineage."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
TESTS_DIR = Path(__file__).resolve().parent
REPO = CUBE_V1_DIR.parent.parent
sys.path.insert(0, str(CUBE_V1_DIR))
sys.path.insert(0, str(TESTS_DIR))

import cube_synth as synth  # noqa: E402
import deck_signal_summary as dss  # noqa: E402
import pilot_path  # noqa: E402
import read_plans  # noqa: E402
import read_sets  # noqa: E402
import readers  # noqa: E402
from test_m5_pr4 import P1_PIN, m5_spec, parity_case, bound  # noqa: E402
import test_m5_pr5  # noqa: E402
from test_m5_pr5 import GATE_INFO, P1_INFO, sidecar, size_a_plans, write_update  # noqa: E402
from test_readers import DECL, DECL_SHA  # noqa: E402

IDENTITY_CASES = REPO / "mtg-kernel" / "tests" / "fixtures" / "cube_v1" / "m5_plan_identity_cases.json"
GATE_PIN = P1_PIN | {"checkpoint_sha256": "51" * 32, "after_state_sha256": "52" * 32}
GATE_LINE = "Research lead, K2 is authorized under the gate pilot"


def gate_entry(line: str = GATE_LINE) -> dict:
    return {"kind": "m5_pilot", "role": "gate", "pin": GATE_PIN, "config_sha256": "56" * 32, "signature_line": line}


class SignedEntriesNeedTheirNotesTest(unittest.TestCase):
    """Finding 4: a signed entry is admitted only with its note beside the manifest file; bytes alone are
    refused, never read as signed. P1's unsigned entry reads either way."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def both(self, spec: read_sets.M5ManifestSpec) -> tuple[object, object]:
        """The verdicts by path and by bytes."""
        verdicts = []
        for source in (spec[0], Path(spec[0]).read_bytes()):
            try:
                read_sets.m5_manifest_entries(read_sets.M5ManifestSpec(source, spec[1]))
                verdicts.append("read")
            except read_sets.SetError as exc:
                verdicts.append(str(exc))
        return verdicts[0], verdicts[1]

    def test_k01_k04_k05_by_path_and_by_bytes(self):
        signed = self.both(m5_spec(self.root / "k01", gate_entry()))
        self.assertEqual(signed[0], "read")
        self.assertIn("are signed", signed[1])
        pending = self.both(m5_spec(self.root / "k04", gate_entry("Research lead, pending the gate's certification")))
        self.assertIn("not lead-signed", pending[0])
        self.assertIn("are signed", pending[1])
        off = m5_spec(self.root / "k05", gate_entry())
        (self.root / "k05" / "entry-5.note.md").write_bytes(b"Gate note.\nResearch lead, something else\n")
        off_note = self.both(off)
        self.assertIn("sha256 differs", off_note[0])
        self.assertIn("are signed", off_note[1])
        self.assertEqual(self.both(m5_spec(self.root / "p1")), ("read", "read"))

    def test_calibration_identities_read_the_manifest_by_its_path(self):
        record = json.dumps({"schema": "mtg-kernel-m5-build-record/v1",
                             "executables": {"training_launcher": "ab" * 32}}).encode("utf-8")
        digest = hashlib.sha256(record).hexdigest()
        build = {"kind": "m5_build", "build_record_sha256": digest, "platform": "x86_64-linux",
                 "files": {"build_record": digest}}
        spec = m5_spec(self.root / "cal", build, gate_entry())
        admitted = dss.m5_admitted_identities(Path(spec[0]), spec[1], record)
        self.assertEqual(admitted["binary"], "ab" * 32)
        with self.assertRaisesRegex(read_sets.SetError, "are signed"):
            dss.m5_admitted_identities(Path(spec[0]).read_bytes(), spec[1], record)


class PlanIdentityTest(unittest.TestCase):
    """Finding 5: every dose plan plays its admitted binding's pilot and carries its Q8 mark, checked at
    publication and at reading, even when all plans agree with each other."""

    def test_the_shared_cases(self):
        doc = json.loads(IDENTITY_CASES.read_text(encoding="utf-8"))
        self.assertEqual(len(doc["cases"]), 12)
        for case in doc["cases"]:
            with self.subTest(case["id"]):
                ok = read_sets.m5_plan_identity_ok(case["pin"], case["mark"], case["plan"])
                self.assertEqual("ok" if ok else "refused", case["expect"], case["about"])

    def test_publication_and_reading_refuse_consistent_plans_on_another_pilot(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            man = parity_case("v1 dose-0 fresh")
            spec = m5_spec(root / "records", *bound(man))
            mark = read_sets._m5_set_mark(read_sets.m5_manifest_entries(spec), 1, man["set"])
            right_mark = {"kind": "dose", "label": mark["label"], "ordinal": mark["ordinal"]}
            # Every plan agrees with the others, on the gate's pilot, in a set bound to P1.
            gate = {"kind": "checkpoint", "pin": GATE_PIN["checkpoint_sha256"], "decoding": GATE_PIN["decoding"]}
            plans = {e["file"]: {"pod_index": e["pod_index"], "pilot": gate, "mark": right_mark}
                     for e in man["plans"]}
            with self.assertRaisesRegex(read_sets.SetError, "another pilot or mark"):
                read_plans.write_set(root, man, plans, shakedown_manifest=spec)
            self.assertFalse((root / "dose-m5" / "v1" / "dose-0" / "manifest.json").exists())
            with self.assertRaisesRegex(read_sets.SetError, "another pilot or mark"):
                read_sets.check_m5_plan_identities(spec, man, list(plans.values()))
            # Their mark off by one ordinal, on P1: refused as well.
            p1 = {"kind": "checkpoint", "pin": P1_PIN["checkpoint_sha256"], "decoding": P1_PIN["decoding"]}
            off = [{"pod_index": 0, "pilot": p1, "mark": right_mark | {"ordinal": mark["ordinal"] + 1}}]
            with self.assertRaisesRegex(read_sets.SetError, "another pilot or mark"):
                read_sets.check_m5_plan_identities(spec, man, off)
            read_sets.check_m5_plan_identities(spec, man, [{"pod_index": 0, "pilot": p1, "mark": right_mark}])


class SizingRoundTwoTest(unittest.TestCase):
    """Finding 6: the erratum's eligibility (the drop statistic's) governs every reported count; A6.18's power
    disclosure; a live probe never sizes with test constants; both publication paths check construction."""

    def report(self, outcome):
        with tempfile.TemporaryDirectory() as tmp:
            return test_m5_pr5.SizingPrecedenceTest._size_c(test_m5_pr5.SizingPrecedenceTest(), Path(tmp), outcome)

    def test_zero_or_one_defined_drop_unit_leaves_no_count_anywhere(self):
        def none(p, g, pos):
            return "halt"

        def one(p, g, pos):
            return "halt" if p["unit"] < 2 else ("win" if g["game"] % 2 == 0 else "draw")
        for name, outcome, defined in (("zero", none, 0), ("one", one, 1)):
            with self.subTest(name):
                report = self.report(outcome)
                self.assertEqual(report["sizing"]["drop"]["units_defined"], defined)
                for sc in readers.SCORINGS:
                    sizing = report["sizing"][sc]
                    self.assertEqual((sizing["n"], sizing["n_raw"]), (None, None), sc)
                    self.assertNotIn("disclosure", sizing)
                for sc in readers.SCORINGS[1:]:
                    sizing = report["sizing"][sc]
                    self.assertTrue(sizing["flag"].startswith(readers.SIZING_VOID_BY_DROP), sizing["flag"])
                    # The completions keep their descriptive spreads and unit totals.
                    self.assertEqual(sizing["units_defined"], 3)
                    self.assertIn("s_squared", sizing)
                self.assertEqual(report["verdict"], "void")

    def test_power_is_disclosed_beside_an_eligible_count(self):
        sizing = DECL["reads"]["c"]["sizing"]
        F = readers.Fraction
        values = [F(1, 10), F(-1, 10), F(3, 10)]
        out = readers.disclose_power(readers.size_from_probe(values, sizing, completed=True), values, sizing)
        self.assertIsNotNone(out["n"])
        disclosure = out["disclosure"]
        self.assertTrue(0 < disclosure["approximate_power"] < 1)
        self.assertEqual(disclosure["bound"], {"floor binds": "floor", "cap binds": "cap"}.get(out["flag"]))
        self.assertIn("normal approximation", disclosure["basis"])
        # Some units undefined: the cap, disclosed as the bound, with its power.
        some = [F(1, 10), None, F(-1, 10)]
        out = readers.disclose_power(readers.size_from_probe(some, sizing, completed=True), some, sizing)
        self.assertEqual((out["n"], out["disclosure"]["bound"]), (sizing["cap"], "cap"))
        # Zero spread: the cap, with no power to report.
        same = [F(1, 5)] * 3
        out = readers.disclose_power(readers.size_from_probe(same, sizing, completed=True), same, sizing)
        self.assertNotIn("disclosure", out)
        # At the A6.18 design count the power is 80%: Phi(z_sum - 1.96) = Phi(0.84).
        design = {"delta": F(3, 50), "z_sum": F(14, 5), "floor": 1, "cap": 10 ** 9}
        variance = F(1, 25)
        n_raw = design["z_sum"] ** 2 * variance / design["delta"] ** 2
        self.assertAlmostEqual(readers.approximate_power(variance, n_raw, design), 0.7995, places=3)

    def test_a_live_probe_never_sizes_with_test_constants(self):
        decl = {**DECL, "reads": {**DECL["reads"], "size_c": {**DECL["reads"]["size_c"],
                                                               "namespace": "size-gate-c"}}}
        with self.assertRaisesRegex(readers.ReadError, "unscreened constants"):
            readers.run_read(decl, DECL_SHA, "size_c", 1, [])

    def test_the_manifest_command_checks_construction_as_write_set_does(self):
        with tempfile.TemporaryDirectory() as tmp:
            set_dir = Path(tmp) / "test" / "v1" / "fx-size_a-edge-sizing-d0-fixed"
            (set_dir / "plans").mkdir(parents=True)
            for plan in size_a_plans():
                (set_dir / "plans" / f"pod-{plan['pod_index']}.json").write_text(read_plans.serialize(plan),
                                                                                  encoding="utf-8", newline="")
            spec = Path(tmp) / "spec.json"
            spec.write_text(json.dumps({"kind": "plans", "family": "size_a", "namespace": "test",
                                        "set": "fx-size_a-edge-sizing-d0-fixed", "declaration_sha256": DECL_SHA,
                                        "units": [0, 3]}), encoding="utf-8")
            with self.assertRaisesRegex(read_plans.PlanError, "identical by construction"):
                read_plans.main(["manifest", "--spec", str(spec), "--set-dir", str(set_dir)])
            self.assertFalse((set_dir / "manifest.json").exists())


class RollupRoundTwoTest(unittest.TestCase):
    """Finding 7: one restart lineage per report, and each sidecar checked on its own before any sum."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_mixed_lineages_sharing_p1_are_refused_and_a_restart_lineage_stands(self):
        write_update(self.root / "b1", "b1", 0, "builder_only")
        write_update(self.root / "k1r2", "k1r2", 0, "pick_phase")
        with self.assertRaisesRegex(pilot_path.RollupError, "one restart lineage"):
            pilot_path.pilot_segment_rollups({"b1": self.root / "b1", "k1r2": self.root / "k1r2"})
        for run, segment, pilot in (("b2", "builder_only", P1_INFO), ("k2r2", "pick_phase", GATE_INFO)):
            write_update(self.root / run, run, 0, segment, pilot)
        out = pilot_path.pilot_segment_rollups({run: self.root / run for run in ("b2", "k1r2", "k2r2")})
        self.assertEqual((out["p1"]["scope"]["runs"], out["gate"]["scope"]["runs"]), (["b2", "k1r2"], ["k2r2"]))
        self.assertEqual([pilot_path.lineage_of(r) for r in ("b1", "k1", "k2", "b3", "k1r3", "k2r3")],
                         [1, 1, 1, 3, 3, 3])

    def test_defects_that_cancel_in_the_sum_are_refused(self):
        over = sidecar(chosen_null=2)
        under = sidecar(chosen_null=0)
        self.assertEqual(sum(s["chosen_null"] + sum(s["chosen_by_card"].values()) for s in (over, under)),
                         over["sampled_decisions"] + under["sampled_decisions"])
        with self.assertRaisesRegex(pilot_path.RollupError, "not conserved"):
            pilot_path.rollup([("a", over), ("b", under)], {"kind": "test"})
        with self.assertRaisesRegex(pilot_path.RollupError, "denominator is 8"):
            pilot_path.rollup([("a", sidecar(sample_denom=8)), ("b", sidecar(sample_denom=8))], {"kind": "test"})
        for broken in (sidecar(sampled_games=5), sidecar(sampled_attempts=0), sidecar(sampled_refused_decisions=9)):
            with self.assertRaisesRegex(pilot_path.RollupError, "not conserved"):
                pilot_path.rollup([("a", broken)], {"kind": "test"})
        out = pilot_path.rollup([("a", sidecar()), ("b", sidecar())], {"kind": "test"})
        self.assertIn("unestablished", out["disclosure"])

    def test_dose_segments_keep_to_one_run(self):
        one = pilot_path.rollup([("a", sidecar())], {"kind": "read_set", "run": "v1"})
        two = pilot_path.rollup([("b", sidecar(run="v2"))], {"kind": "read_set", "run": "v2"})
        with self.assertRaisesRegex(pilot_path.RollupError, "one lineage's run"):
            pilot_path.dose_segment_rollups({"dose-0": one, "dose-1": two}, {"dose-0": {"phase": "b1"},
                                                                            "dose-1": {"phase": "b1"}})


if __name__ == "__main__":
    unittest.main()
