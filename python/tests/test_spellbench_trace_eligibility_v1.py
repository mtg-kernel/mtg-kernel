"""Small synthetic transcripts. No checkout of Spellbench is required in CI."""

import copy
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import spellbench_trace_eligibility_v1 as audit


def fixture():
    def msg(direction, kind, request, **fields):
        kind_field = "response_type" if direction.endswith("_to_host") else "request_type"
        return {"dir": direction, "message": dict(fields, protocol="spellbench/v2",
                                                   request_id=request, **{kind_field: kind})}

    rows = [None] * 10
    rows[1] = msg("engine_to_host", "hello_ok", "h",
                  engine={"source_revision": audit.SOURCE}, engine_defaults={"mana_payment": "engine_autopay"})
    for pos, seat in ((4, "p0"), (8, "p1")):
        rows[pos] = msg("host_to_agent", "game_start", "s", seat=seat, game_id="fixture", agent_seed=0)
    rows.append(msg("host_to_engine", "reset", "0", format=audit.decks.FORMAT, game_id="fixture"))
    for sub in (0, 1):
        players = [{"seat": "p0", "hand": None, "hand_count": 1},
                   {"seat": "p1", "hand": [{"card_name": "Island"}], "hand_count": 1}]
        d = dict(acting_seat="p1", seat_step=sub,
                 group=dict(group_id=0, substep_index=sub, substep_count=2),
                 candidates=[dict(candidate_id=0, semantic={"kind": "order_pick"})],
                 observation=dict(viewer="p1", players=players))
        if not sub:
            d["candidates"].append(dict(candidate_id=1, semantic={"kind": "order_pick"}))
        rows.append(msg("engine_to_host", "decision", str(sub), game_id="fixture", seat_decision=d))
        rows.append(msg("host_to_agent", "choose", "q", decision=copy.deepcopy(d), game_id="fixture"))
        rows.append(msg("agent_to_host", "choice", "q", selection=dict(candidate_id=0)))
        rows.append(msg("host_to_engine", "step", str(sub + 1), expected_step=sub, game_id="fixture",
                        selection=dict(candidate_id=0, semantic_echo={"kind": "order_pick"})))
    rows.append(msg("engine_to_host", "terminal", "2", game_id="fixture", step_count=2, decision_count=1,
                    outcome="p1_win", classification="natural", reason="p0_library_empty"))
    rows.extend([None] * 4)
    d = b"spellbench/v2/game-digest"
    for i in (10, 11, 14, 15, 18, 19):
        m = rows[i]["message"].copy()
        del m["request_id"]
        d = hashlib.sha256(d + json.dumps(m, sort_keys=True, separators=(",", ":")).encode()).digest()
    return rows, dict(game_id="fixture", ending=["p1_win", "natural", "p0_library_empty"],
                      step_count=2, decision_count=1, game_digest="sha256:" + d.hex())


class TraceTest(unittest.TestCase):
    def test_skip_only_pass_and_only_in_the_seat_that_sees_it(self):
        def offer(seat, *kinds):
            return {"acting_seat": seat, "candidates": [{"semantic": {"kind": k}} for k in kinds]}

        # For seed 0, the first two indices modulo two are 1 then 0.
        seeds = {"p0": 0, "p1": 0}
        choice = offer("p0", "pass", "play_land")
        forced = offer("p0", "pass")
        other = offer("p1", "pass", "play_land")
        self.assertEqual(audit.uniform_offsets([forced, other, choice], seeds),
                         {"nonforced": 2, "different_indices": 1, "different_kinds": 1})
        self.assertEqual(audit.uniform_offsets([offer("p0", "order_pick"), choice], seeds)["different_indices"], 0)
        repeated = offer("p0", "play_land", "play_land")
        self.assertEqual(audit.uniform_offsets([forced, repeated], seeds),
                         {"nonforced": 1, "different_indices": 1, "different_kinds": 0})

    def test_steps_and_groups_are_distinct(self):
        rows, index = fixture()
        report = audit.inspect(rows, index, {"one": {"Island"}, "two": {"Mountain"}})
        self.assertEqual(report["views_with_all_names"], {"one": 2, "two": 0})
        self.assertEqual(report["missing_names"], {"one": [], "two": ["Island"]})
        self.assertEqual([report[k] for k in ("steps", "decisions", "forced", "only_pass")], [2, 1, 1, 0])
        self.assertEqual(report["candidate_kinds"], {"order_pick": 3})
        self.assertEqual(report["seats"], {"p1": 2})

    def test_engine_and_agent_must_agree(self):
        rows, index = fixture()
        rows[12]["message"]["decision"]["candidates"].reverse()
        with self.assertRaisesRegex(ValueError, "agent saw"):
            audit.inspect(rows, index, {})

    def test_semantic_echo_and_candidate_must_match(self):
        for change in ({"semantic_echo": {"kind": "pass"}}, {"candidate_id": 1},
                       {"candidate_id": True}, {"candidate_id": -1}):
            with self.subTest(change=change):
                rows, index = fixture()
                rows[14]["message"]["selection"].update(change)
                with self.assertRaises(ValueError):
                    audit.inspect(rows, index, {})

    def test_early_group_and_hidden_hand_are_rejected_before_digest(self):
        for key, msg in (("bad-step", "substep"), ("opponent", "opposing hand"), ("seat", "viewer")):
            rows, index = fixture()
            engine = rows[15]["message"]["seat_decision"]
            bot = rows[16]["message"]["decision"]
            for d in (engine, bot):
                if key == "bad-step":
                    d["group"]["substep_index"] = 0
                elif key == "opponent":
                    d["observation"]["players"][0]["hand"] = [{"card_name": "Mountain"}]
                else:
                    d["observation"]["viewer"] = "p0"
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, msg):
                audit.inspect(rows, index, {})

    def test_recorded_digest_and_ending_are_checked(self):
        for key, value in (("game_digest", "sha256:" + "0" * 64), ("ending", ["halted"])):
            rows, index = fixture()
            index[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                audit.inspect(rows, index, {})

    def test_only_normalize_line_endings(self):
        with tempfile.TemporaryDirectory() as root:
            file = Path(root) / "sample"
            digest = hashlib.sha256(b"a\n").hexdigest()
            file.write_bytes(b"a\r\n")
            self.assertEqual(audit.pinned(file, digest), b"a\n")
            file.write_bytes(b"a \n")
            with self.assertRaisesRegex(ValueError, "input differs"):
                audit.pinned(file, digest)
