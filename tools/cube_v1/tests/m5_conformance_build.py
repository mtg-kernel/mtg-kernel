"""Builds mtg-kernel/tests/fixtures/cube_v1/m5_conformance_cases.json, the one M5 conformance suite (PR4
round A3 item 3) that the Rust validators (examples/cube_training_launcher/a3_tests.rs) and the Python ones
(test_m5_conformance.py) both run, each case to the same expected verdict.

Usage: python m5_conformance_build.py PLAN_TREES.json PREP_TREES.json

PLAN_TREES.json holds real fixture executions of a one-pod test set in every execution state, written by the
ignored lib test cube_read_plan_v1::m5_a3_tests::a3_write_conformance_plan_trees (M5_CONFORMANCE_TREES=<file>).
PREP_TREES.json (round A4) holds a one-unit prep set of the test namespace with its accepted execution and the
fixture's dealer documents, written by the ignored launcher test a4_tests::a4_write_conformance_prep_trees
(M5_CONFORMANCE_PREP_TREES=<file>).
Both classifiers read those trees under the M5 rules. The binding, restart, prep-receipt and calibration trees
are built here, in the bytes the Rust writers produce (canonical compact entries, pretty receipts). Each case
is layers of trees plus edits, a check, its arguments and the verdict both sides must give. A tree file is its
text, or {"blob": sha256} naming a text stored once under "blobs" (the large records recur across trees).
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import sys

TESTS = Path(__file__).resolve().parent
REPO = TESTS.parent.parent.parent
sys.path.insert(0, str(TESTS.parent))

import deck_signal_summary as dss  # noqa: E402

FIXTURES = REPO / "mtg-kernel" / "tests" / "fixtures" / "cube_v1"
PARITY = json.loads((FIXTURES / "dose_m5_restart_cases.json").read_text(encoding="utf-8"))
OUT = FIXTURES / "m5_conformance_cases.json"


def sha(data: str | bytes) -> str:
    return hashlib.sha256(data.encode("utf-8") if isinstance(data, str) else data).hexdigest()


def pretty(doc: object) -> str:
    """The Rust to_canonical_pretty_json: two-space indent, ASCII, trailing LF, keys in struct order."""
    return json.dumps(doc, indent=2, ensure_ascii=True) + "\n"


def parity_manifest(name: str) -> dict:
    return next(json.loads(case["manifest_json"]) for case in PARITY["cases"] if case["name"] == name)


def hexd(byte: int) -> str:
    return f"{byte:02x}" * 32


# ---------------------------------------------------------------------------------------------
# Bindings and restarts: M5-MANIFEST.md in the launcher's canonical entry syntax.

CENSUS = {"run": "census-b-r3", "summary_sha256": hexd(0x11), "manifest_sha256": hexd(0x12),
          "build_sha256": hexd(0x13), "fence_sha256": hexd(0x14), "authorization_sha256": hexd(0x15)}
P1_PIN = {"checkpoint_sha256": hexd(0x21), "after_state_sha256": hexd(0x22), "card_database_sha256": hexd(0x23),
          "table_sha256": hexd(0x24), "training_math": "m3", "source_binary_sha256": hexd(0x25),
          "decoding": "sample-temp1-wide-v1"}
P1_CONFIG = hexd(0x26)
Q8 = dss.q8_sizing(3242591731706757 / 36028797018963968, observed=1024, halted=0, interruption=None).to_record()


def manifest_text(entries: list[dict]) -> str:
    """M5-MANIFEST.md: per entry `## Entry <seq>: <kind>`, a blank line and one fenced canonical compact JSON
    block (sorted keys, ASCII), each prefix_sha256 over the bytes before it."""
    out = ""
    for seq, entry in enumerate(entries, 1):
        body = {"seq": seq, "kind": entry["kind"], "time_et": "2026-12-08 01:00 ET",
                "prefix_sha256": sha(out), "files": {}}
        body.update({k: v for k, v in entry.items() if k not in ("kind", "_note")})
        text = json.dumps(body, separators=(",", ":"), sort_keys=True, ensure_ascii=True)
        out += f"## Entry {seq}: {entry['kind']}\n\n```json\n{text}\n```\n"
    return out


def signed(entry: dict, seq: int, line: str = "Research lead, restart authorized") -> tuple[dict, str]:
    """`entry` lead-signed by its fixed note entry-<seq>.note.md; returns it and the note's text."""
    note = f"Restart note.\n{line}\n"
    return entry | {"signature_line": line, "note_path": f"entry-{seq}.note.md", "note_sha256": sha(note)}, note


BASE = [{"kind": "d11_signed", "lead_branch": "lead"},
        {"kind": "m5_census", "census": CENSUS, "scope": "drafted", "drafted_blocks": 15, "drafted_games": 200004,
         "accepted": True},
        {"kind": "m5_pilot", "role": "p1", "pin": P1_PIN, "config_sha256": P1_CONFIG},
        {"kind": "m5_sizing", "q8": Q8, "initial_state_sha256": hexd(0x31)}]


def read_set_entry(man: dict, **edits: object) -> dict:
    entry = {"kind": "m5_read_set", "namespace": man["namespace"], "run": man["run"], "set": man["set"],
             "plan_set_sha256": man["plan_set_sha256"], "units": man["units"], "reserved": man["reserved"],
             "replaces": man["replaces"], "retired": man["retired"], "panel_sha256": man["panel_sha256"],
             "tripwire": {"mode": "full", "baseline": CENSUS}, "pilot": P1_PIN, "config_sha256": P1_CONFIG}
    for key, value in edits.items():
        if value is None:
            entry.pop(key)
        else:
            entry[key] = value
    return entry


def binding_tree(man: dict, entries: list[dict], notes: dict[int, str] | None = None) -> dict:
    files = {"M5-MANIFEST.md": manifest_text(entries),
             f"{man['namespace']}/{man['run']}/{man['set']}/manifest.json": pretty(man)}
    for seq, note in (notes or {}).items():
        files[f"entry-{seq}.note.md"] = note
    return {"files": files, "dirs": []}


def binding_cases(trees: dict, cases: list) -> None:
    v1 = parity_manifest("v1 dose-0 fresh")
    panel = {"kind": "m5_panel", "run": "v1", "panel_sha256": v1["panel_sha256"]}

    def case(cid: str, man: dict, entries: list[dict], expect: str, about: str,
             notes: dict[int, str] | None = None) -> None:
        trees[cid] = binding_tree(man, entries, notes)
        cases.append({"id": cid, "check": "binding", "trees": [cid], "edits": [],
                      "args": {"manifest": "M5-MANIFEST.md",
                               "set": f"{man['namespace']}/{man['run']}/{man['set']}"},
                      "expect": expect, "about": about})

    case("D01", v1, BASE + [panel, read_set_entry(v1)], "bound", "a complete v1 binding")
    case("D02", v1, BASE + [panel, read_set_entry(v1, pilot=None)], "refused",
         "the m5_read_set entry omits P1's pin")
    case("D03", v1, BASE + [panel, read_set_entry(v1, config_sha256=None)], "refused",
         "the m5_read_set entry omits P1's config digest")
    bare_p1 = {"kind": "m5_pilot", "role": "p1"}
    case("D04", v1, BASE[:2] + [bare_p1, BASE[3], panel, read_set_entry(v1, pilot=None, config_sha256=None)],
         "refused", "both entries omit the pin and config: absent never equals absent")
    case("D05", v1, BASE + [panel, read_set_entry(v1, tripwire={"mode": "full",
                                                                  "baseline": CENSUS | {"run": "census-b-r9"}})],
         "refused", "the binding names another census")
    case("D06", v1, BASE + [read_set_entry(v1)], "refused", "a panel digest without its run's earlier m5_panel pin")
    case("D07", v1, BASE + [panel, read_set_entry(v1) | {"host": "box-1"}], "refused",
         "an entry names a host (an unknown field)")
    census_dealt = dict(BASE[1], scope="dealt")
    case("D08", v1, [BASE[0], census_dealt, BASE[2], BASE[3], panel, read_set_entry(v1)], "refused",
         "the census entry is not Gate 2's drafted census")
    # Restart lineage 2: dose-m5 v2's sets need lineage 2's lead-signed restart entry, whole.
    v2 = parity_manifest("v2 restart of an interrupted v1 ordinal")
    panel2 = {"kind": "m5_panel", "run": "v2", "panel_sha256": v2["panel_sha256"]}
    seq = len(BASE) + 1
    restart, note = signed({"kind": "restart", "lineage": 2, "initial_state_sha256": hexd(0x41)}, seq)
    case("D09", v2, BASE + [restart, panel2, read_set_entry(v2)], "bound", "a signed restart lineage",
         {seq: note})
    stateless = {k: v for k, v in restart.items() if k != "initial_state_sha256"}
    case("D10", v2, BASE + [stateless, panel2, read_set_entry(v2)], "refused",
         "a signed restart without its checkpoint-0 state", {seq: note})
    unsigned = {"kind": "restart", "lineage": 2, "initial_state_sha256": hexd(0x41)}
    case("D11", v2, BASE + [unsigned, panel2, read_set_entry(v2)], "refused", "an unsigned restart stub")
    pending, pending_note = signed({"kind": "restart", "lineage": 2, "initial_state_sha256": hexd(0x41)}, seq,
                                   "Research lead, pending review")
    case("D12", v2, BASE + [pending, panel2, read_set_entry(v2)], "refused",
         "a restart signature line that is still pending", {seq: pending_note})
    bad_checkpoint = restart | {"initial_checkpoint_sha256": "not-a-digest"}
    case("D13", v2, BASE + [bad_checkpoint, panel2, read_set_entry(v2)], "refused",
         "a restart's initial checkpoint pin that is no sha256", {seq: note})
    case("D14", v2, BASE + [panel2, read_set_entry(v2)], "refused", "lineage 2 without its restart entry")
    case("D16", v1, BASE + [panel], "refused", "a set without its m5_read_set entry")
    case("D17", v1, BASE + [panel, read_set_entry(v1, pilot=P1_PIN | {"checkpoint_sha256": hexd(0x27)})],
         "refused", "the binding names another checkpoint than P1's pin")
    flagged = dss.q8_sizing(None, observed=1024, halted=0, interruption=None).to_record()
    unauthorized = dict(BASE[3], q8=flagged)
    case("D18", v1, BASE[:3] + [unauthorized, panel, read_set_entry(v1)], "refused",
         "a Q8 record that needs the lead's sign-off, without its authorization line")
    line = "Research lead, the undefined spread is authorized"
    sizing_note = f"Sizing note.\n{line}\n"
    authorized = dict(BASE[3], q8=flagged, lead_authorization=line, note_path="entry-4.note.md",
                      note_sha256=sha(sizing_note))
    case("D19", v1, BASE[:3] + [authorized, panel, read_set_entry(v1)], "bound",
         "a flagged Q8 record with the lead's signed authorization", {4: sizing_note})
    k2 = parity_manifest("v2 dose-11, the last ordinal")
    case("D15", k2, BASE + [restart, panel2, read_set_entry(k2)], "refused",
         "a K2-phase read plays the gate pilot, refused without Gate 5's signed gate entry", {seq: note})
    gate_cases(case, v1, panel, v2, panel2, k2, restart, note)


GATE_PIN = P1_PIN | {"checkpoint_sha256": hexd(0x51), "after_state_sha256": hexd(0x52)}
GATE_CONFIG = hexd(0x56)


def gate_cases(case, v1: dict, panel: dict, v2: dict, panel2: dict, k2: dict, restart: dict, note: str) -> None:
    """PR5 (rulings Q1, Q6): Gate 5's m5_pilot gate entry is lead-signed (its K2 launch authorization) and a
    K2 mark's read binds the gate's pin and config; every other set keeps P1's, and a P1 entry is unsigned."""
    restart_seq = len(BASE) + 1
    gate_seq = restart_seq + 1
    gate, gate_note = signed({"kind": "m5_pilot", "role": "gate", "pin": GATE_PIN, "config_sha256": GATE_CONFIG},
                             gate_seq, "Research lead, K2 is authorized under the gate pilot")
    notes = {restart_seq: note, gate_seq: gate_note}
    on_gate = read_set_entry(k2, pilot=GATE_PIN, config_sha256=GATE_CONFIG)
    case("K01", k2, BASE + [restart, gate, panel2, on_gate], "bound",
         "a K2-phase read bound to the gate's pin and config under Gate 5's signed entry", notes)
    case("K02", k2, BASE + [restart, gate, panel2, read_set_entry(k2)], "refused",
         "a K2-phase read that names P1's pin and config", notes)
    unsigned = {"kind": "m5_pilot", "role": "gate", "pin": GATE_PIN, "config_sha256": GATE_CONFIG}
    case("K03", k2, BASE + [restart, unsigned, panel2, on_gate], "refused",
         "an unsigned gate entry is refused, never read as Gate 5 absent", {restart_seq: note})
    pending, pending_note = signed(dict(unsigned), gate_seq, "Research lead, pending the gate's certification")
    case("K04", k2, BASE + [restart, pending, panel2, on_gate], "refused",
         "a gate signature line that is still pending", {restart_seq: note, gate_seq: pending_note})
    other_note = "Gate note.\nResearch lead, something else\n"
    off_note = dict(gate, note_sha256=sha(other_note))
    case("K05", k2, BASE + [restart, off_note, panel2, on_gate], "refused",
         "a gate signature line that is not a line of its signed note",
         {restart_seq: note, gate_seq: other_note})
    signed_p1, p1_note = signed(dict(BASE[2]), 3, "Research lead, P1 is certified")
    case("K06", v1, BASE[:2] + [signed_p1, BASE[3], panel, read_set_entry(v1)], "refused",
         "P1's entry carries no signature fields", {3: p1_note})
    other_role = dict(BASE[2], role="gate2")
    case("K07", v1, BASE + [other_role, panel, read_set_entry(v1)], "refused",
         "an m5_pilot entry names an undeclared role")
    v1_gate_seq = len(BASE) + 1
    v1_gate, v1_gate_note = signed(dict(unsigned), v1_gate_seq, "Research lead, K2 is authorized under the gate")
    case("K08", v1, BASE + [v1_gate, panel, read_set_entry(v1)], "bound",
         "a B1 or K1 read keeps P1's binding beside Gate 5's entry", {v1_gate_seq: v1_gate_note})
    case("K09", v1, BASE + [v1_gate, panel, read_set_entry(v1, pilot=GATE_PIN, config_sha256=GATE_CONFIG)],
         "refused", "a B1 or K1 read bound to the gate's pin", {v1_gate_seq: v1_gate_note})
    second, second_note = signed(dict(unsigned), gate_seq + 1, "Research lead, a second gate")
    case("K10", k2, BASE + [restart, gate, second, panel2, on_gate], "refused",
         "two gate entries", notes | {gate_seq + 1: second_note})
    # PR5 round 3 (item 3): Gate 3 holds for a gate read too: K01 with a second P1 entry, and K01 without P1
    # (its signed entries re-signed at their new ordinals, the prefixes rebuilt).
    case("K13", k2, BASE + [restart, gate, BASE[2], panel2, on_gate], "refused",
         "a gate read beside a second P1 entry", notes)
    unsign = ("signature_line", "note_path", "note_sha256")
    no_p1 = BASE[:2] + BASE[3:]
    restart_seq2, gate_seq2 = len(no_p1) + 1, len(no_p1) + 2
    restart2, restart2_note = signed({k: v for k, v in restart.items() if k not in unsign}, restart_seq2)
    gate2, gate2_note = signed(dict(unsigned), gate_seq2, "Research lead, K2 is authorized under the gate pilot")
    case("K14", k2, no_p1 + [restart2, gate2, panel2, on_gate], "refused",
         "a gate read with no P1 entry (Gate 3)", {restart_seq2: restart2_note, gate_seq2: gate2_note})


# ---------------------------------------------------------------------------------------------
# M5 prep receipts in history: platform-free, everywhere.

def prep_tree(name: str) -> tuple[dict, str]:
    man = parity_manifest(name)
    man["executions"] = [{"execution": 0, "reason": "first", "expired_games": [], "binary": hexd(0x51),
                          "platform": "x86_64-windows", "claim_id": "m5-conformance-claim"}]
    path = f"{man['namespace']}/{man['run']}/{man['set']}"
    return {"files": {f"{path}/manifest.json": pretty(man)}, "dirs": []}, path


def prep_receipt(man_path: str, trees: dict, tree: str, platform: bool = False) -> str:
    man = json.loads(trees[tree]["files"][f"{man_path}/manifest.json"])
    receipt = {"execution": 0, "plan_set_sha256": man["plan_set_sha256"], "binary": hexd(0x51)}
    if platform:
        receipt["platform"] = "x86_64-windows"
    receipt.update({"ended": "interrupted", "outputs": []})
    return pretty(receipt)


def prep_cases(trees: dict, cases: list) -> None:
    trees["prep_dose"], dose = prep_tree("v3 prep-dose restart of v2's")
    trees["prep_panel"], panel = prep_tree("v1 prep-panel")

    def case(cid: str, tree: str, path: str, edits: list, expect: object, about: str) -> None:
        cases.append({"id": cid, "check": "prep_history", "trees": [tree], "edits": edits,
                      "args": {"set": path}, "expect": expect, "about": about})

    absent = {"state": "absent"}
    case("C01", "prep_dose", dose, [], {"states": [{"state": "declared"}, absent], "history": "pending"},
         "a declared prep execution that never started is pending")
    case("C02", "prep_dose", dose, [{"op": "mkdir", "path": f"{dose}/exec-0"}],
         {"states": [{"state": "started"}, absent], "history": "interrupted"},
         "an empty attempt folder is a started execution")
    receipt = {"op": "write", "path": f"{dose}/exec-0/execution.json",
               "text": prep_receipt(dose, trees, "prep_dose")}
    case("C03", "prep_dose", dose, [receipt], {"states": [{"state": "interrupted"}, absent],
                                               "history": "interrupted"},
         "an interrupted prep receipt in the platform-free M5 layout")
    with_platform = dict(receipt, text=prep_receipt(dose, trees, "prep_dose", platform=True))
    case("C04", "prep_dose", dose, [with_platform], "refused", "a dose-m5 prep receipt that names a platform")
    panel_receipt = {"op": "write", "path": f"{panel}/exec-0/execution.json",
                     "text": prep_receipt(panel, trees, "prep_panel")}
    case("C05", "prep_panel", panel, [panel_receipt], {"states": [{"state": "interrupted"}, absent],
                                                       "history": "pending"},
         "an interrupted prep-panel is never replaced")
    case("C06", "prep_dose", dose, [{"op": "mkdir", "path": f"{dose}/.supervisor-exec-0"}],
         {"states": [{"state": "started"}, absent], "history": "interrupted"},
         "an empty journal folder is a started execution too")


# ---------------------------------------------------------------------------------------------
# PR4 round A4: prep acceptance (items A and C) and the dose panel entry (item B), on the generator's
# one-unit prep set of the test namespace (a4_write_conformance_prep_trees) and its dealer documents.

PREP_SET = "test/v1/fx-dose-provisional-d0-prep-panel"


def prep_accept_cases(prep_trees: dict, trees: dict, cases: list) -> None:
    trees["prep_test"] = prep_trees["prep_test"]
    files = trees["prep_test"]["files"]
    result_sha = sha(files[f"{PREP_SET}/exec-0/prep/unit-0.json"])
    cases.append({"id": "G01", "check": "prep_accept", "trees": ["prep_test"], "edits": [],
                  "args": {"set": PREP_SET}, "expect": {"execution": 0, "outputs": {"0": result_sha}},
                  "about": "a complete prep execution, its result checked against its request"})
    # A result on another draft seed, with its marker and receipt naming its new digest: only the result's
    # check against its request refuses it.
    result = json.loads(files[f"{PREP_SET}/exec-0/prep/unit-0.json"])
    other_seed = pretty(result | {"draft": result["draft"] | {"draft_seed": result["draft"]["draft_seed"] + 1}})
    marker = files[f"{PREP_SET}/exec-0/done/0.json"].replace(result_sha, sha(other_seed))
    receipt = json.loads(files[f"{PREP_SET}/exec-0/execution.json"])
    receipt["outputs"][0]["sha256"] = sha(other_seed)
    cases.append({"id": "G02", "check": "prep_accept", "trees": ["prep_test"],
                  "edits": [{"op": "write", "path": f"{PREP_SET}/exec-0/prep/unit-0.json", "text": other_seed},
                            {"op": "write", "path": f"{PREP_SET}/exec-0/done/0.json", "text": marker},
                            {"op": "write", "path": f"{PREP_SET}/exec-0/execution.json", "text": pretty(receipt)}],
                  "args": {"set": PREP_SET}, "expect": "refused",
                  "about": "a result whose draft is on another seed than its request's"})
    draft_args = {"set": PREP_SET, "unit": 0, "pool": "dealer/pool.json", "constants": "dealer/constants.json"}
    cases.append({"id": "G03", "check": "panel_draft", "trees": ["prep_test"], "edits": [], "args": draft_args,
                  "expect": None, "about": "one unit's dose panel entry: seeds, pools, dealt opponents and games"})
    constants = json.loads(files["dealer/constants.json"])
    cases.append({"id": "G04", "check": "panel_draft", "trees": ["prep_test"],
                  "edits": [{"op": "write", "path": "dealer/constants.json",
                             "text": pretty(constants | {"deck_size": 65536, "nonland_spells": 23})}],
                  "args": draft_args, "expect": "refused",
                  "about": "constants that ask for a deck above 65535 cards"})


# ---------------------------------------------------------------------------------------------
# Calibration identities: compared as admitted values, not shapes.

P1_INFO = {"kind": "checkpoint", "pin": P1_PIN["checkpoint_sha256"], "decoding": P1_PIN["decoding"]}
BINARY = hexd(0x61)


def ring_tree() -> dict:
    """A ring execution 0 that a worker death stopped before its first game: whole, and small."""
    base = "m5-calibration/v1/exec-0"
    sidecar = {"schema": dss.PILOT_PATH_SCHEMA, "namespace": "m5-calibration", "run": "v1", "segment": None,
               "update": None, "pilot": P1_INFO, "sample_denom": 16, "total_games": 0, "sampled_games": 0,
               "sampled_attempts": 0, "sampled_decisions": 0, "sampled_refused_decisions": 0,
               "offered_decisions_null": 0, "offered_actions_null": 0, "chosen_null": 0,
               "offered_decisions_by_card": {}, "offered_actions_by_card": {}, "chosen_by_card": {}}
    stop = {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1", "execution": 0,
            "kind": "process_death", "game": 0, "observed_games": 0, "firing": None}
    files = {"games.jsonl": "", "pilot_path.json": pretty(sidecar), "stop.json": pretty(stop)}
    receipt = {"schema": dss.CALIBRATION_EXECUTION_SCHEMA, "namespace": "m5-calibration", "run": "v1",
               "execution": 0, "planned_games": 1024, "observed_games": 0, "ended": "interrupted",
               "stop": "process_death", "watchdog_halts": [], "watchdog": "none", "binary": BINARY,
               "pilot": P1_INFO, "files": {name: sha(text) for name, text in sorted(files.items())}}
    out = {f"{base}/{name}": text for name, text in files.items()}
    out[f"{base}/timing.jsonl"] = ""
    out[f"{base}/execution.json"] = pretty(receipt)
    return {"files": out, "dirs": []}


def calibration_cases(trees: dict, cases: list) -> None:
    trees["ring_death"] = ring_tree()
    base = "m5-calibration/v1/exec-0"

    def case(cid: str, admitted: dict, edits: list, expect: str, about: str) -> None:
        cases.append({"id": cid, "check": "calibration", "trees": ["ring_death"], "edits": edits,
                      "args": {"run": "m5-calibration/v1", "run_id": "v1", "execution": 0,
                               "admitted": admitted},
                      "expect": expect, "about": about})

    admitted = {"binary": BINARY, "pilot": P1_INFO}
    case("E01", admitted, [], "accepted", "the receipt names the admitted launcher and P1")
    case("E02", admitted | {"binary": hexd(0x62)}, [], "refused",
         "a digest-shaped binary that is not the admitted launcher's")
    case("E03", admitted | {"pilot": P1_INFO | {"pin": hexd(0x63)}}, [], "refused",
         "a digest-shaped checkpoint that is not P1's")
    case("E04", admitted | {"pilot": P1_INFO | {"decoding": "greedy"}}, [], "refused",
         "P1's checkpoint under another decoding")
    receipt = trees["ring_death"]["files"][f"{base}/execution.json"]
    case("E05", admitted, [{"op": "write", "path": f"{base}/.execution.json.tmp-7-0", "text": receipt}],
         "accepted", "the publisher's staging name beside the verified receipt is its known debris")
    case("E06", admitted, [{"op": "mkdir", "path": f"{base}/.execution.json.tmp-7-0"}], "refused",
         "a folder with the staging name is no publisher debris")
    case("E07", admitted, [{"op": "write", "path": f"{base}/.execution.json.tmp-x", "text": receipt}],
         "refused", "a name the publisher never stages is a forbidden extra file")
    # Round A4 advisory: two standalone rows of table (b) as shared cases.
    nonfinite = receipt.replace('"observed_games": 0', '"observed_games": NaN')
    assert nonfinite != receipt
    case("E08", admitted, [{"op": "write", "path": f"{base}/execution.json", "text": nonfinite}], "refused",
         "a nonfinite JSON constant is no number")
    sidecar = json.loads(trees["ring_death"]["files"][f"{base}/pilot_path.json"])
    overflowing = pretty(sidecar | {"chosen_by_card": {"7": 18446744073709551615, "8": 1}})
    resummed = json.loads(receipt)
    resummed["files"]["pilot_path.json"] = sha(overflowing)
    case("E09", admitted, [{"op": "write", "path": f"{base}/pilot_path.json", "text": overflowing},
                           {"op": "write", "path": f"{base}/execution.json", "text": pretty(resummed)}],
         "refused", "sidecar counts whose sum overflows u64 are refused, never wrapped")


# ---------------------------------------------------------------------------------------------
# Execution states and acceptance, on the Rust trees.

SET = "test/v1/fx-aa-swap-d0"
GENERATED_SET = "test/v1/fixed"


def rename_set(plan_trees: dict) -> None:
    """PR4 round A4 item A: the generator's one-pod test set, renamed from `fixed` to the fixture name both
    manifest readers accept (`fx-aa-<case>-<binding>`), in every path and in the canonical files that name it
    (the manifest and the typed firing), so both sides read and validate the same manifests."""
    for tree in plan_trees.values():
        renamed = {}
        for path, text in tree["files"].items():
            if path.rsplit("/", 1)[-1] in ("manifest.json", "tripwire.json"):
                doc = json.loads(text)
                assert doc["set"] == "fixed", path
                text = pretty(doc | {"set": SET.rsplit("/", 1)[-1]})
            renamed[SET + path[len(GENERATED_SET):] if path.startswith(GENERATED_SET + "/") else path] = text
        tree["files"] = renamed
        tree["dirs"] = [SET + d[len(GENERATED_SET):] if d.startswith(GENERATED_SET) else d for d in tree["dirs"]]


def plan_cases(plan_trees: dict, trees: dict, cases: list) -> None:
    for name, tree in plan_trees.items():
        trees[f"plan_{name}"] = tree

    def expired(name: str, e: int) -> list[list[int]]:
        """The watchdog halts a generated tree's records hold, as [pod, game] (data, not a verdict)."""
        files = plan_trees[name]["files"]
        out = []
        for path, text in sorted(files.items()):
            if path.startswith(f"{SET}/exec-{e}/records/"):
                record = json.loads(text)
                out += [[record["pod_index"], g["game"]] for g in record["games"] for a in g["attempts"]
                        if a["stop_kind"] == "terminal:watchdog"]
        return sorted(out)

    def manifest_with_rerun(name: str, expired_games: list[list[int]]) -> str:
        man = json.loads(plan_trees[name]["files"][f"{SET}/manifest.json"])
        first = man["executions"][0]
        man["executions"].append({k: (1 if k == "execution" else "watchdog_rerun" if k == "reason"
                                      else expired_games if k == "expired_games" else v)
                                  for k, v in first.items()})
        return pretty(man)

    absent = {"state": "absent"}
    e0 = expired("halted", 0)
    vbw0 = {"state": "void_by_watchdog", "expired_games": e0}

    def standing(cid, layers, edits, states, status, history, about):
        expect = "refused" if states is None else {"states": states, "standing": status, "history": history}
        cases.append({"id": cid, "check": "plan_standing", "trees": layers, "edits": edits,
                      "args": {"set": SET}, "expect": expect, "about": about})

    def acceptance(cid, layers, edits, execution, expect, about):
        cases.append({"id": cid, "check": "acceptance", "trees": layers, "edits": edits,
                      "args": {"set": SET, "execution": execution}, "expect": expect, "about": about})

    pending0 = {"standing": "pending", "execution": 0, "expired_games": []}
    standing("A01", ["plan_declared"], [], [{"state": "declared"}, absent], pending0, "pending",
             "execution 0 declared, no attempt folder")
    for cid, folder in (("A02", "exec-0"), ("A03", ".supervisor-exec-0")):
        standing(cid, ["plan_declared"], [{"op": "mkdir", "path": f"{SET}/{folder}"}],
                 [{"state": "started"}, absent], {"standing": "void", "execution": 0, "cause": "unpublished"},
                 "interrupted", f"an empty {folder} is evidence that execution 0 started")
    receipt0 = plan_trees["published"]["files"][f"{SET}/exec-0/execution.json"]
    standing("A04", ["plan_published"],
             [{"op": "remove", "path": f"{SET}/exec-0/execution.json"},
              {"op": "write", "path": f"{SET}/exec-0/.execution.json.tmp-7-0", "text": receipt0}],
             [{"state": "started"}, absent], {"standing": "void", "execution": 0, "cause": "unpublished"},
             "interrupted", "a staging name without its final receipt publishes nothing")
    standing("A05", ["plan_published"], [], [{"state": "published"}, absent],
             {"standing": "read", "execution": 0}, "complete", "a complete execution 0 without a halt")
    standing("A06", ["plan_published"],
             [{"op": "write", "path": f"{SET}/exec-0/.execution.json.tmp-7-0", "text": receipt0}],
             [{"state": "published"}, absent], {"standing": "read", "execution": 0}, "complete",
             "the publisher's two-name state is its known debris")
    standing("A07", ["plan_published"],
             [{"op": "write", "path": f"{SET}/exec-0/.execution.json.tmp-x", "text": receipt0}],
             None, None, None, "a name the publisher never stages is refused")
    standing("A08", ["plan_halted"], [], [vbw0, absent],
             {"standing": "pending", "execution": 1, "expired_games": e0}, "pending",
             "a complete execution 0 voided by a watchdog halt awaits its rerun")
    declared1 = {"op": "write", "path": f"{SET}/manifest.json", "text": manifest_with_rerun("halted", e0)}
    standing("A09", ["plan_halted"], [declared1], [vbw0, {"state": "declared"}],
             {"standing": "pending", "execution": 1, "expired_games": e0}, "pending",
             "a declared but unstarted rerun is pending in every consumer")
    standing("A10", ["plan_halted"], [declared1, {"op": "mkdir", "path": f"{SET}/exec-1"}],
             [vbw0, {"state": "started"}], {"standing": "void", "execution": 1, "cause": "unpublished"},
             "interrupted", "a started rerun without its receipt is void and never replays")
    standing("A11", ["plan_died"], [], [{"state": "interrupted"}, absent],
             {"standing": "void", "execution": 0, "cause": "interrupted"}, "interrupted",
             "a process death interrupts execution 0")
    standing("A12", ["plan_fired"], [], [{"state": "void_by_tripwire"}, absent],
             {"standing": "void", "execution": 0, "cause": "tripwire"}, "interrupted",
             "execution 0's Full-mode window fired")
    standing("A13", ["plan_rerun_published"], [], [vbw0, {"state": "published"}],
             {"standing": "read", "execution": 1}, "complete", "the rerun completed without an expiry")
    standing("A14", ["plan_rerun_hang"], [],
             [vbw0, {"state": "void_by_watchdog", "expired_games": expired("rerun_hang", 1)}],
             {"standing": "void", "execution": 1, "cause": "hang"}, "interrupted",
             "the rerun expired on the same game: a hang")
    standing("A15", ["plan_rerun_other_game"], [],
             [vbw0, {"state": "void_by_watchdog", "expired_games": expired("rerun_other_game", 1)}],
             {"standing": "void", "execution": 1, "cause": "infrastructure_failure"}, "infrastructure_failure",
             "the rerun expired on another game: a void infrastructure failure")
    standing("A16", ["plan_published"], [{"op": "mkdir", "path": f"{SET}/exec-1"}], None, None, None,
             "an attempt of execution 1 beside a final execution 0 is refused")
    wrong = {"op": "write", "path": f"{SET}/manifest.json", "text": manifest_with_rerun("halted", [[0, 30]])}
    standing("A17", ["plan_halted"], [wrong], None, None, None,
             "a rerun entry that does not list execution 0's expired games")
    # PR4 round A4 item C (review item 4): an attempt is any entry at an attempt name, a regular file too.
    for cid, name in (("A18", ".supervisor-exec-2"), ("A19", "exec-2")):
        standing(cid, ["plan_published"], [{"op": "write", "path": f"{SET}/{name}", "text": ""}], None, None,
                 None, f"a regular file named {name} is an attempt of execution 2, which is forbidden")
    # Round A4 advisory: execution 1 beside an execution 0 that started or was interrupted is refused.
    standing("A20", ["plan_declared"], [{"op": "mkdir", "path": f"{SET}/exec-0"},
                                         {"op": "mkdir", "path": f"{SET}/exec-1"}], None, None, None,
             "an attempt of execution 1 beside a started execution 0 is refused")
    standing("A21", ["plan_died"], [{"op": "mkdir", "path": f"{SET}/exec-1"}], None, None, None,
             "an attempt of execution 1 beside an interrupted execution 0 is refused")
    # Round A4 item C (review item 4): a watchdog rerun ends at its first expiry, so it holds exactly one. The
    # rerun's record with a second expiry before its stop (game 1 expired too, its halt in the ledger), the
    # receipt naming the record's new digest.
    files = plan_trees["rerun_other_game"]["files"]
    record_path, receipt_path = f"{SET}/exec-1/records/pod-0.json", f"{SET}/exec-1/execution.json"
    record = json.loads(files[record_path])
    assert pretty(record) == files[record_path] and pretty(json.loads(files[receipt_path])) == files[receipt_path]
    game, stopped = record["games"][1], record["games"][2]
    attempt = game["attempts"][0]
    expired_attempt = stopped["attempts"][0]
    attempt.update({key: expired_attempt[key] for key in ("end", "halted", "stop_kind", "last_action_source",
                                                           "first_player_seat", "last_acting_seat",
                                                           "last_acting_arm")})
    game["scores"] = None
    record["halts"].insert(0, {"game": game["game"], "attempt": 0, "stop_kind": attempt["stop_kind"],
                               "last_action_source": None, "deal_seed": attempt["deal_seed"]})
    record_text = pretty(record)
    receipt = json.loads(files[receipt_path])
    receipt["records"][0]["sha256"] = sha(record_text)
    standing("A22", ["plan_rerun_other_game"], [{"op": "write", "path": record_path, "text": record_text},
                                                 {"op": "write", "path": receipt_path, "text": pretty(receipt)}],
             None, None, None, "a watchdog rerun that holds two expiries did not end at its first")

    acceptance("B01", ["plan_published"], [], 0, "accepted", "a whole execution")
    for cid, folder, name in (("B02", "timing", "pod-0.jsonl"), ("B03", "pilot_path", "pod-000000.json"),
                              ("B04", "records", "pod-0.json")):
        acceptance(cid, ["plan_published"],
                   [{"op": "remove", "path": f"{SET}/exec-0/{folder}/{name}"},
                    {"op": "mkdir", "path": f"{SET}/exec-0/{folder}/{name}"}], 0, "refused",
                   f"a folder carrying the expected {folder} file name is no regular file")
    acceptance("B05", ["plan_fired"], [], 0, "accepted", "a typed firing record")
    tripwire_path = f"{SET}/exec-0/tripwire.json"
    tripwire = json.loads(plan_trees["fired"]["files"][tripwire_path])
    for cid, firing, about in (
            ("B06", {}, "an untyped firing"),
            ("B07", tripwire["firing"] | {"games": "5"}, "a firing count that is a string"),
            ("B08", tripwire["firing"] | {"rule": {"target": "card"}}, "a card rule without its fields"),
            ("B09", tripwire["firing"] | {"rule": {"target": "unknown"}}, "an unknown rule target"),
            ("B10", tripwire["firing"] | {"extra": 1}, "a firing with an unknown field")):
        acceptance(cid, ["plan_fired"], [{"op": "write", "path": tripwire_path,
                                          "text": pretty(tripwire | {"firing": firing})}], 0, "refused", about)
    acceptance("B11", ["plan_published"],
               [{"op": "write", "path": f"{SET}/exec-0/.execution.json.tmp-7-0", "text": receipt0}], 0,
               "accepted", "the publisher's staging name beside the verified receipt")
    acceptance("B12", ["plan_published"], [{"op": "mkdir", "path": f"{SET}/exec-0/.execution.json.tmp-7-0"}], 0,
               "refused", "a folder with the staging name is no publisher debris")


# ---------------------------------------------------------------------------------------------
# PR4 round B2: rings with rows (a tripwire stop; the rerun rules of A3 item 7), prep sets with more than one
# attempt (Neon finding 3), and file types by their own metadata (finding 5).

RING_HALTS = (5, 9)


def ring_row(execution: int, index: int, halt: bool) -> dict:
    """One CalibrationLine in its struct's order: small, every field typed."""
    end = ({"kind": "terminal", "code": "watchdog", "classification": "watchdog", "reason": "expired"} if halt
           else {"kind": "natural", "winner_seat": 0, "reason": "life"})
    return {"schema": dss.CALIBRATION_LINE_SCHEMA, "part": "B", "run": "v1", "execution": execution,
            "index": index, "matchup": 0, "matchup_decks": [0, 1], "deal": 0, "seat": 0, "seat_decks": [0, 1],
            "kinds": ["a", "b"], "colours": [None, None], "game_seed": index, "env_seed": index,
            "episode": index, "decks": [[], []], "end": end, "completed": not halt,
            "stop_kind": dss.CALIBRATION_WATCHDOG_STOP_KIND if halt else None, "driver_decisions": 0,
            "physical_decisions": None, "policy_steps": None, "last_action_source": None,
            "recent_action_source": None, "winner_player": None if halt else 0, "draw": False,
            "score": None if halt else [1.0, 0.0], "first_player_seat": 0, "last_acting_seat": None,
            "last_acting_arm": None}


FIRING = {"window": 1, "rule": {"target": "stop_kind", "stop_kind": dss.CALIBRATION_WATCHDOG_STOP_KIND,
                                "min_games": 2, "rate_threshold_bits": None},
          "games": 2, "denominator": 1024, "observed_rate_bits": None}


def ring_exec(execution: int, halts: tuple, observed: int, stop: str | None = None,
              stop_game: int | None = None, firing: dict | None = None, *, stop_text: str | None = None,
              sidecar_text: str | None = None, receipt_edit=None, row_edit=None) -> dict:
    """The files of ring execution `execution` of run v1, in the bytes the Rust writer publishes: `observed`
    rows (a halt at each of `halts`), the sidecar of those rows, the stop record and the receipt."""
    base = f"m5-calibration/v1/exec-{execution}"
    rows = [ring_row(execution, i, i in halts) for i in range(observed)]
    if row_edit is not None:
        rows = row_edit(rows)
    games = "".join(json.dumps(row, separators=(",", ":"), ensure_ascii=True) + "\n" for row in rows)
    sampled = sum(1 for row in rows if dss.seed(["pilot-sample", "m5-calibration", "v1", 0, row["index"]])
                  % dss.M5_SAMPLE_DENOM == 0)
    sidecar = {"schema": dss.PILOT_PATH_SCHEMA, "namespace": "m5-calibration", "run": "v1", "segment": None,
               "update": None, "pilot": P1_INFO, "sample_denom": dss.M5_SAMPLE_DENOM, "total_games": observed,
               "sampled_games": sampled, "sampled_attempts": 0, "sampled_decisions": 0,
               "sampled_refused_decisions": 0, "offered_decisions_null": 0, "offered_actions_null": 0,
               "chosen_null": 0, "offered_decisions_by_card": {}, "offered_actions_by_card": {},
               "chosen_by_card": {}}
    files = {"games.jsonl": games, "pilot_path.json": sidecar_text or pretty(sidecar)}
    if stop is not None:
        files["stop.json"] = stop_text or pretty(
            {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1",
             "execution": execution, "kind": stop, "game": stop_game, "observed_games": observed,
             "firing": firing})
    ended = ("complete" if stop is None else "watchdog_stop" if stop in ("hang", "watchdog_stop")
             else "interrupted")
    halted = [i for i in range(observed) if i in halts]
    receipt = {"schema": dss.CALIBRATION_EXECUTION_SCHEMA, "namespace": "m5-calibration", "run": "v1",
               "execution": execution, "planned_games": 1024, "observed_games": observed, "ended": ended,
               "stop": stop, "watchdog_halts": halted,
               "watchdog": dss._watchdog_disposition(execution, ended, stop, halted), "binary": BINARY,
               "pilot": P1_INFO, "files": {name: sha(text) for name, text in sorted(files.items())}}
    if receipt_edit is not None:
        receipt = receipt_edit(receipt)
    out = {f"{base}/{name}": text for name, text in files.items()}
    out[f"{base}/timing.jsonl"] = ""
    out[f"{base}/execution.json"] = pretty(receipt)
    return out


def swapped(doc: dict, first: str, second: str) -> dict:
    """`doc` with members `first` and `second` in each other's place (a non-canonical order)."""
    order = list(doc)
    i, j = order.index(first), order.index(second)
    order[i], order[j] = order[j], order[i]
    return {key: doc[key] for key in order}


def ring_rows_cases(trees: dict, cases: list) -> None:
    trees["ring_tripwire"] = {"files": ring_exec(0, RING_HALTS, 1024, "tripwire", 1000, FIRING), "dirs": []}
    trees["ring_rerun"] = {"files": ring_exec(0, RING_HALTS, 1024), "dirs": []}
    admitted = {"binary": BINARY, "pilot": P1_INFO}

    def case(cid: str, tree: str, execution: int, files: dict, expect: str, about: str) -> None:
        cases.append({"id": cid, "check": "calibration", "trees": [tree],
                      "edits": [{"op": "write", "path": path, "text": text} for path, text in sorted(files.items())],
                      "args": {"run": "m5-calibration/v1", "run_id": "v1", "execution": execution,
                               "admitted": admitted},
                      "expect": expect, "about": about})

    def tripwire(**kwargs) -> dict:
        """The tripwire execution's files that its edits change (the tree holds the rest)."""
        files = ring_exec(0, RING_HALTS, 1024, "tripwire", 1000, FIRING, **kwargs)
        return {path: text for path, text in files.items() if text != trees["ring_tripwire"]["files"][path]}

    case("E10", "ring_tripwire", 0, {}, "accepted",
         "a ring stopped by its tripwire after every game, with its typed firing")
    stop = {"schema": dss.CALIBRATION_STOP_SCHEMA, "namespace": "m5-calibration", "run": "v1", "execution": 0,
            "kind": "tripwire", "game": 1000, "observed_games": 1024, "firing": FIRING}
    case("E11", "ring_tripwire", 0, tripwire(stop_text=pretty(stop | {"firing": FIRING | {"games": "2"}})),
         "refused", "a tripwire stop whose firing is untyped (Neon finding 4), its digest pinned")
    case("E12", "ring_tripwire", 0,
         tripwire(stop_text=pretty(stop | {"firing": swapped(FIRING, "window", "rule")})),
         "refused", "a firing in another key order than its struct's (Neon finding 4), its digest pinned")
    sidecar = json.loads(trees["ring_tripwire"]["files"]["m5-calibration/v1/exec-0/pilot_path.json"])
    case("E13", "ring_tripwire", 0,
         tripwire(sidecar_text=pretty(sidecar | {"pilot": swapped(P1_INFO, "kind", "pin")})),
         "refused", "a sidecar whose pilot is in another key order (Neon finding 4), its digest pinned")
    case("E14", "ring_tripwire", 0,
         tripwire(receipt_edit=lambda r: r | {"files": swapped(r["files"], "games.jsonl", "stop.json")}),
         "refused", "a receipt whose files are out of their sorted order (Neon finding 4)")
    case("E15", "ring_tripwire", 0,
         tripwire(receipt_edit=lambda r: r | {"pilot": swapped(r["pilot"], "kind", "decoding")}),
         "refused", "a receipt whose pilot is in another key order (Neon finding 4)")
    # A3 item 7, standalone: the rerun stops at its first event in logical game order (a tie to the death).
    rerun = [
        ("E16", (), 7, "process_death", 7, "accepted", "a rerun that died at game 7, no expiry before it"),
        ("E17", (5,), 6, "hang", 5, "accepted", "a rerun that expired on game 5, which execution 0 halted on"),
        ("E18", (6,), 7, "watchdog_stop", 6, "accepted", "a rerun that expired on game 6, a new expiry"),
        ("E19", (6,), 7, "hang", 6, "refused", "a new expiry named a hang"),
        ("E20", (5,), 8, "process_death", 8, "refused",
         "a death after an expiry: the rerun ends at its first event, the expiry, never at a later death"),
        ("E21", (5, 6), 7, "watchdog_stop", 6, "refused", "a rerun that went on past its first expiry"),
        ("E22", (), 5, "process_death", 5, "accepted",
         "a death on game 5, which execution 0 halted on: a same-game tie resolves to the death"),
    ]
    for cid, halts, observed, stop_kind, game, expect, about in rerun:
        case(cid, "ring_rerun", 1, ring_exec(1, halts, observed, stop_kind, game), expect, about)


def multi_attempt_cases(trees: dict, cases: list) -> None:
    files = trees["prep_test"]["files"]
    receipt = json.loads(files[f"{PREP_SET}/exec-0/execution.json"])
    result = json.loads(files[f"{PREP_SET}/exec-0/prep/unit-0.json"])
    other = pretty(result | {"draft": result["draft"] | {"draft_seed": result["draft"]["draft_seed"] + 1}})
    result_sha = sha(files[f"{PREP_SET}/exec-0/prep/unit-0.json"])
    marker = files[f"{PREP_SET}/exec-0/done/0.json"].replace(result_sha, sha(other))

    def case(cid: str, edits: list, expect: object, about: str) -> None:
        cases.append({"id": cid, "check": "prep_accept", "trees": ["prep_test"], "edits": edits,
                      "args": {"set": PREP_SET}, "expect": expect, "about": about})

    exec1 = f"{PREP_SET}/exec-1"
    case("G05", [{"op": "mkdir", "path": exec1}], "refused",
         "a published exec-0 beside an unmanifested attempt without a receipt (Neon finding 3)")
    case("G06", [{"op": "write", "path": f"{exec1}/execution.json", "text": pretty(receipt | {"execution": 1})}],
         "refused", "an unmanifested attempt with a receipt")
    case("G07", [{"op": "write", "path": f"{exec1}/prep/unit-0.json", "text": other},
                 {"op": "write", "path": f"{exec1}/done/0.json", "text": marker}],
         "refused", "an unmanifested attempt whose marked output conflicts with exec-0's")
    case("G09", [{"op": "mkdir", "path": f"{PREP_SET}/.supervisor-exec-1"}], "refused",
         "an unmanifested attempt known by its journal folder alone (an attempt by name, whatever its type)")
    case("G10", [{"op": "mkdir", "path": f"{PREP_SET}/exec-x"}], {"execution": 0, "outputs": {"0": result_sha}},
         "a non-decimal exec-x name is no attempt, alike in both readers (Neon advisory 2)")


def file_type_cases(trees: dict, cases: list) -> None:
    dose = next(case["args"]["set"] for case in cases if case["id"] == "C01")
    cases.append({"id": "C07", "check": "prep_history", "trees": ["prep_dose"],
                  "edits": [{"op": "write", "path": f"{dose}/exec-0", "text": "not a directory\n"}],
                  "args": {"set": dose}, "expect": "refused",
                  "about": "a regular file at exec-0 is refused before its receipt is probed (Neon finding 5)"})
    cases.append({"id": "A23", "check": "plan_standing", "trees": ["plan_declared"],
                  "edits": [{"op": "write", "path": f"{SET}/exec-0", "text": "not a directory\n"}],
                  "args": {"set": SET}, "expect": "refused",
                  "about": "a regular file at a declared plan set's exec-0 (Neon finding 5)"})


# ---------------------------------------------------------------------------------------------
# PR4 round B3: rows typed whole (the Rust CalibrationLine), an unreferenced q8 record, and a prep slot that is
# no directory beside a complete retry.

def calibration_line_cases(trees: dict, cases: list) -> None:
    trees["ring_rows3"] = {"files": ring_exec(0, (), 3, "process_death", 3), "dirs": []}
    admitted = {"binary": BINARY, "pilot": P1_INFO}

    def row1(change):
        def edit(rows: list) -> list:
            rows = [dict(row) for row in rows]
            rows[1] = change(dict(rows[1]))
            return rows
        return edit

    def without(key: str):
        return lambda row: {k: v for k, v in row.items() if k != key}

    def case(cid: str, change, expect: str, about: str) -> None:
        files = {} if change is None else ring_exec(0, (), 3, "process_death", 3, row_edit=row1(change))
        edits = [{"op": "write", "path": path, "text": text} for path, text in sorted(files.items())
                 if text != trees["ring_rows3"]["files"][path]]
        cases.append({"id": cid, "check": "calibration", "trees": ["ring_rows3"], "edits": edits,
                      "args": {"run": "m5-calibration/v1", "run_id": "v1", "execution": 0, "admitted": admitted},
                      "expect": expect, "about": about})

    case("E23", None, "accepted", "a ring a worker death stopped after three typed rows")
    case("E24", lambda row: row | {"zz_unknown": 0}, "refused",
         "a row with an unknown field, its digest pinned (the Rust CalibrationLine denies unknown fields)")
    case("E25", lambda row: row | {"end": row["end"] | {"zz_unknown": 0}}, "accepted",
         "an unknown key inside a row's end, which the Rust GameEnd ignores")
    case("E26", without("physical_decisions"), "accepted", "a row without an Option field, which reads as null")
    case("E27", without("part"), "refused", "a row without a required field")
    case("E28", lambda row: row | {"decks": [[65536], []]}, "refused", "a card id above u16 in a row's deck")
    case("E29", lambda row: row | {"score": [1, 0]}, "accepted", "integer scores, which read as f64")
    case("E30", lambda row: row | {"end": {"kind": "decision_cap"}}, "accepted", "a decision-cap end, no fields")
    case("E31", lambda row: row | {"end": {"kind": "natural", "winner_seat": 0}}, "refused",
         "a natural end without its reason")


def unreferenced_q8_cases(trees: dict, cases: list) -> None:
    v1 = parity_manifest("v1 dose-0 fresh")
    panel = {"kind": "m5_panel", "run": "v1", "panel_sha256": v1["panel_sha256"]}
    seq = len(BASE) + 1

    def case(cid: str, q8: dict, expect: str, about: str) -> None:
        restart, note = signed({"kind": "restart", "lineage": 2, "initial_state_sha256": hexd(0x41), "q8": q8}, seq)
        trees[cid] = binding_tree(v1, BASE + [restart, panel, read_set_entry(v1)], {seq: note})
        cases.append({"id": cid, "check": "binding", "trees": [cid], "edits": [],
                      "args": {"manifest": "M5-MANIFEST.md",
                               "set": f"{v1['namespace']}/{v1['run']}/{v1['set']}"},
                      "expect": expect, "about": about})

    case("D20", Q8, "bound", "v1 bound beside lineage 2's restart, whose q8 record no v1 rule reads")
    broken = json.loads(json.dumps(Q8))
    del broken["marks"]["b1"]["read_candidates"]
    case("D21", broken, "refused",
         "the unreferenced restart's q8 marks lack b1's read candidates (every entry is typed whole)")


def prep_slot_cases(trees: dict, cases: list) -> None:
    files = trees["prep_test"]["files"]
    man = json.loads(files[f"{PREP_SET}/manifest.json"])
    man["executions"].append(man["executions"][0] | {"execution": 1, "reason": "prep_retry"})
    receipt = json.loads(files[f"{PREP_SET}/exec-0/execution.json"])
    retry = [{"op": "write", "path": f"{PREP_SET}/manifest.json", "text": pretty(man)},
             {"op": "write", "path": f"{PREP_SET}/exec-1/execution.json", "text": pretty(receipt | {"execution": 1})}]
    for name in ("done/0.json", "prep/unit-0.json"):
        retry.append({"op": "write", "path": f"{PREP_SET}/exec-1/{name}", "text": files[f"{PREP_SET}/exec-0/{name}"]})
    result_sha = sha(files[f"{PREP_SET}/exec-0/prep/unit-0.json"])

    def case(cid: str, edits: list, expect: object, about: str) -> None:
        cases.append({"id": cid, "check": "prep_accept", "trees": ["prep_test"], "edits": edits,
                      "args": {"set": PREP_SET}, "expect": expect, "about": about})

    gone = {"op": "remove", "path": f"{PREP_SET}/exec-0"}
    case("G11", retry + [gone, {"op": "write", "path": f"{PREP_SET}/exec-0", "text": "not a directory\n"}],
         "refused", "a complete exec-1 beside a regular file at exec-0: refused at once (Neon B3 finding 4)")
    case("G12", retry + [gone, {"op": "mkdir", "path": f"{PREP_SET}/exec-0"}],
         {"execution": 1, "outputs": {"0": result_sha}},
         "a complete exec-1 beside an exec-0 that left no receipt: the retry is accepted")


# ---------------------------------------------------------------------------------------------
# PR4 round B4: a row without its optional stop_kind (Neon class A 1), the started units of a set whose
# manifested slot is a dangling link or no directory (class A 2 and the prep advisory), and direct acceptance
# through a linked slot (advisory). A symlink edit is made where the platform allows one; elsewhere (a Windows
# desktop without the link privilege) both runners skip that case alike, and CI's Linux runs it.

def b4_cases(trees: dict, cases: list) -> None:
    admitted = {"binary": BINARY, "pilot": P1_INFO}

    def without_stop_kind(rows: list) -> list:
        rows = [dict(row) for row in rows]
        rows[1] = {k: v for k, v in rows[1].items() if k != "stop_kind"}
        return rows

    files = ring_exec(0, (), 3, "process_death", 3, row_edit=without_stop_kind)
    cases.append({"id": "E32", "check": "calibration", "trees": ["ring_rows3"],
                  "edits": [{"op": "write", "path": path, "text": text} for path, text in sorted(files.items())
                            if text != trees["ring_rows3"]["files"][path]],
                  "args": {"run": "m5-calibration/v1", "run_id": "v1", "execution": 0, "admitted": admitted},
                  "expect": "accepted",
                  "about": "a row without stop_kind, an Option the Rust CalibrationLine reads as null, its digest "
                           "pinned (Neon B4 class A 1: Python indexed it)"})

    def started(cid: str, layers: list, edits: list, set_dir: str, expect: object, about: str) -> None:
        cases.append({"id": cid, "check": "d8_started", "trees": layers, "edits": edits, "args": {"set": set_dir},
                      "expect": expect, "about": about})

    declared1 = next(case for case in cases if case["id"] == "A09")["edits"]
    started("H01", ["plan_halted"], declared1, SET, {"started": [0]},
            "the units started in a set whose watchdog rerun is declared, not begun")
    started("H02", ["plan_halted"], declared1 + [{"op": "symlink", "path": f"{SET}/exec-1", "target": "exec-1-gone"}],
            SET, "refused", "a dangling link at the manifested exec-1, refused by both (Neon B4 class A 2: Python "
                            "passed it over)")
    started("H03", ["plan_halted"], declared1 + [{"op": "write", "path": f"{SET}/exec-1", "text": "not a directory\n"}],
            SET, "refused", "a regular file at the manifested exec-1")
    g11 = next(case for case in cases if case["id"] == "G11")["edits"]
    retry = [edit for edit in g11 if edit["path"] != f"{PREP_SET}/exec-0"]
    started("H04", ["prep_test"], retry, PREP_SET, {"started": [0]}, "both prep executions marked unit 0")
    started("H05", ["prep_test"], g11, PREP_SET, "refused",
            "a regular file at a manifested prep slot, refused before its markers are probed (Neon B4 advisory)")
    started("H06", ["prep_test"], retry + [{"op": "remove", "path": f"{PREP_SET}/exec-0"},
                                           {"op": "symlink", "path": f"{PREP_SET}/exec-0", "target": "exec-0-gone"}],
            PREP_SET, "refused", "a dangling link at a manifested prep slot (Neon B4 advisory)")
    cases.append({"id": "A24", "check": "acceptance", "trees": ["plan_published"],
                  "edits": [{"op": "rename", "path": f"{SET}/exec-0", "to": f"{SET}/exec-0-elsewhere"},
                            {"op": "symlink", "path": f"{SET}/exec-0", "target": "exec-0-elsewhere"}],
                  "args": {"set": SET, "execution": 0}, "expect": "refused",
                  "about": "direct acceptance through a link at exec-0 to a whole valid execution, refused, never "
                           "followed (Neon B4 advisory)"})


# ---------------------------------------------------------------------------------------------
# PR4 round B5 (Neon class A): d8_started on every receipt path: a dose-m5 receipt read strictly (whole or
# refused), a D8 receipt read as serde_json's Value (records null, a negative pod_index), a non-ASCII digit in a
# record name, and a receipt that is no regular file.

def b5_cases(trees: dict, cases: list) -> None:
    def started(cid: str, layers: list, edits: list, set_dir: str, expect: object, about: str) -> None:
        cases.append({"id": cid, "check": "d8_started", "trees": layers, "edits": edits, "args": {"set": set_dir},
                      "expect": expect, "about": about})

    dose = "dose-m5/v1/dose-0"
    receipt = {"execution": 0, "plan_set_sha256": hexd(0x31), "binary": hexd(0x32), "ended": "interrupted",
               "records": [{"pod_index": 3, "sha256": hexd(0x33), "status": "complete"}]}
    dose_files = [{"op": "write", "path": f"{dose}/exec-0/records/pod-3.json", "text": "{}\n"}]
    started("H07", ["D20"], dose_files + [{"op": "write", "path": f"{dose}/exec-0/execution.json",
                                          "text": pretty(receipt)}],
            dose, {"started": [3]}, "a dose-m5 set's interrupted execution 0, its v3 receipt read strictly")
    damaged = receipt | {"records": [receipt["records"][0] | {"status": "bogus"}]}
    started("H08", ["D20"], dose_files + [{"op": "write", "path": f"{dose}/exec-0/execution.json",
                                          "text": pretty(damaged)}],
            dose, "refused", "a dose-m5 receipt whose record has no valid status: refused whole, never passed over "
                             "(Neon B5 class A: Python swallowed it)")
    plan = json.loads(trees["plan_halted"]["files"][f"{SET}/exec-0/execution.json"])
    receipt_path = f"{SET}/exec-0/execution.json"
    started("H09", ["plan_halted"], [{"op": "write", "path": receipt_path, "text": pretty(plan | {"records": None})}],
            SET, {"started": [0]}, "a D8 receipt whose records are null counts none (Python raised a TypeError)")
    negative = plan | {"records": [plan["records"][0] | {"pod_index": -1}]}
    started("H10", ["plan_halted"], [{"op": "write", "path": receipt_path, "text": pretty(negative)}],
            SET, {"started": [0]}, "a D8 receipt's negative pod_index is no u64 and counts none (Python counted it)")
    started("H11", ["plan_halted"],
            [{"op": "write", "path": f"{SET}/exec-0/records/pod-\u0663.json", "text": "{}\n"}],
            SET, {"started": [0]}, "a record named with a non-ASCII digit counts none (Python's \\d matched it)")
    started("H12", ["plan_halted"], [{"op": "remove", "path": receipt_path}, {"op": "mkdir", "path": receipt_path}],
            SET, "refused", "an execution.json that is a folder: refused, never passed over (Python swallowed it)")


def expected_panel_draft(doc: dict, case: dict) -> object:
    """The panel entry's digest, from the Python assembler (read_plans.py); the Rust one must equal it."""
    import tempfile
    sys.path.insert(0, str(TESTS))
    import test_m5_conformance as conformance
    with tempfile.TemporaryDirectory() as tmp:
        conformance.materialize(Path(tmp), doc, case)
        return conformance.python_verdict(Path(tmp), case)


def main(argv: list[str]) -> int:
    plan_trees = json.loads(Path(argv[1]).read_text(encoding="utf-8"))
    prep_trees = json.loads(Path(argv[2]).read_text(encoding="utf-8"))
    rename_set(plan_trees)
    trees: dict = {}
    cases: list = []
    plan_cases(plan_trees, trees, cases)
    prep_cases(trees, cases)
    prep_accept_cases(prep_trees, trees, cases)
    binding_cases(trees, cases)
    calibration_cases(trees, cases)
    ring_rows_cases(trees, cases)
    multi_attempt_cases(trees, cases)
    file_type_cases(trees, cases)
    calibration_line_cases(trees, cases)
    unreferenced_q8_cases(trees, cases)
    prep_slot_cases(trees, cases)
    b4_cases(trees, cases)
    b5_cases(trees, cases)
    ids = [case["id"] for case in cases]
    assert len(ids) == len(set(ids)), ids
    # Every file text over 2 KiB is stored once, by its digest; a tree names it as {"blob": digest}.
    blobs: dict[str, str] = {}
    for tree in trees.values():
        for path, text in tree["files"].items():
            if len(text) > 2048:
                blobs[sha(text)] = text
                tree["files"][path] = {"blob": sha(text)}
    doc = {"schema": "mtg-kernel-m5-conformance/v1",
           "about": "PR4 round A3 item 3: one set of evidence cases; the Rust validators (examples/"
                    "cube_training_launcher/a3_tests.rs) and the Python ones (tools/cube_v1/tests/"
                    "test_m5_conformance.py) run every case to its expected verdict. Built by "
                    "tools/cube_v1/tests/m5_conformance_build.py.",
           "blobs": blobs, "trees": trees, "cases": cases}
    for case in cases:
        if case["expect"] is None:
            case["expect"] = expected_panel_draft(doc, case)
            assert isinstance(case["expect"], dict), case
    OUT.write_bytes((json.dumps(doc, indent=1, ensure_ascii=True) + "\n").encode("utf-8"))
    print(f"{len(cases)} cases, {OUT.stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
