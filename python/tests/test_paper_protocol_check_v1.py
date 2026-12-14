"""Offline controls for the four public interface tests. No Spellbench install required."""

from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_protocol_check_v1 as check


class Stream:
    def __init__(self):
        self.draws = 0

    def next(self):
        self.draws += 1
        return 1


def fixture():
    audit = check.Audit({"p0": Stream(), "p1": Stream()})
    terminal = dict(classification="natural", outcome="draw", winner=None,
                    reason="draw", step_count=1, decision_count=1)
    result = SimpleNamespace(**terminal, decisions_checked=1, game_digest="public", violation=None)
    seat = dict(acting_seat="p1", extensions={}, context={"kind": "priority"},
                observation=dict(viewer="p1", players=[dict(seat="p0", hand=None),
                                                        dict(seat="p1", hand=[], hand_count=0)]),
                candidates=[dict(candidate_id=0, semantic={"kind": "pass"})])
    events = [
        dict(request_type="reset", request_id="1"),
        dict(response_type="decision", request_id="1", step=0, seat_decision=seat),
        dict(request_type="step", request_id="2", expected_step=0,
             selection=dict(candidate_id=0, semantic_echo={"kind": "pass"})),
        dict(response_type="terminal", request_id="2", **terminal),
    ]
    return audit, result, events


def feed(audit, result, events):
    for i, message in enumerate(events):
        audit.write(("host_to_engine", "engine_to_host")[i % 2], check.canonical(message))
    return audit.summary(result)


class ProtocolTests(unittest.TestCase):
    def test_terminal_fields_are_top_level_and_singleton_draws(self):
        audit, result, events = fixture()
        row = feed(audit, result, events)
        self.assertTrue(row["legal"])
        self.assertEqual((audit.streams["p0"].draws, audit.streams["p1"].draws), (0, 1))
        self.assertEqual((row["forced"], row["pass_only"], row["seats"]), (1, 1, {"p1": 1}))
        self.assertTrue(check.compare(row, dict(row))["accepted"])

    def test_invalid_or_incomplete_decisions_fail(self):
        for mutate in (
            lambda e: e[1]["seat_decision"]["observation"].update(viewer="p0"),
            lambda e: e[1]["seat_decision"]["observation"]["players"][0].update(hand=[]),
            lambda e: e[1]["seat_decision"]["observation"]["players"][1].update(hand=None),
            lambda e: e[1]["seat_decision"]["observation"]["players"][1].update(hand_count=1),
            lambda e: e[1]["seat_decision"].update(extensions={"native": {}}),
            lambda e: e[1]["seat_decision"]["candidates"][0].update(candidate_id=False),
            lambda e: e[1]["seat_decision"]["candidates"].append(dict(candidate_id=1, semantic={"kind": "pass"})),
            lambda e: e[2]["selection"].update(semantic_echo={"kind": "play_land"}),
            lambda e: e[2]["selection"].update(candidate_id=False),
            lambda e: e[2].update(expected_step=1),
            lambda e: e[3].update(request_id="3"),
            lambda e: e[3].update(step_count=2),
            lambda e: e[3].update(winner="p0"),
            lambda e: e.pop(),
        ):
            audit, result, events = fixture()
            mutate(events)
            self.assertFalse(feed(audit, result, events)["legal"])

    def test_host_count_and_violation(self):
        for key, value in [("decisions_checked", 0), ("violation", {})]:
            audit, result, events = fixture()
            setattr(result, key, value)
            self.assertFalse(feed(audit, result, events)["legal"])

    def test_non_natural_and_changed_replay_excluded(self):
        row = feed(*fixture())
        for reason in ("forfeit", "halted", "truncated"):
            bad = dict(row, classification=reason)
            self.assertFalse(check.compare(bad, bad)["accepted"])
        for field in ("digest", "menus_sha256", "reason"):
            changed = dict(row, **{field: "other"})
            report = check.compare(row, changed)
            self.assertFalse(report["accepted"])
            self.assertEqual(report["replay"], changed)

    def test_payment_is_profile_specific(self):
        version = "gorge-26257e0eda17/adapter-0.2.0/autopay"
        check.payment("gorge", version, None)
        check.payment("kernel", "pauper-v2.0.0", "engine_autopay")
        for args in [("gorge", version, "engine_autopay"), ("gorge", version[:-8], None),
                     ("kernel", "pauper-v2.0.0", None)]:
            with self.assertRaises(ValueError):
                check.payment(*args)

    def test_witness_and_seat_swaps(self):
        w = json.loads(check.WITNESS.read_bytes())
        check.verify(w, deepcopy(w))
        self.assertEqual(sha256(check.canonical(w)).hexdigest(),
                         "348c349596460b449f3136f4285b475931d325ae8e70816d698b304c3114dd80")
        games = [g for r in w.values() for g in r["games"]]
        self.assertEqual(len({g["id"] for g in games}), 4)
        self.assertEqual(len({g["digest"] for g in games}), 4)
        self.assertEqual(sum(g["steps"] for g in games), 1359)
        for engine, r in w.items():
            self.assertEqual(r["profile_sha256"], check.PROFILES[engine])
            self.assertEqual(r["engine"]["source_revision"], check.BUILDS[engine])
            for game in r["games"]:
                for n in [sum(game["seats"].values()), sum(game["kinds"].values()), game["checked"]]:
                    self.assertEqual(n, game["steps"])
                self.assertLessEqual(game["pass_only"], game["forced"])
                self.assertLessEqual(game["forced"], game["steps"])
        for mutate in (lambda r: r.pop("kernel"), lambda r: r["gorge"]["games"].pop(),
                       lambda r: r["kernel"]["games"].reverse(),
                       lambda r: r["gorge"]["games"][0].update(classification="forfeit"),
                       lambda r: r["kernel"]["games"][0].update(groups=22)):
            report = deepcopy(w)
            mutate(report)
            with self.assertRaises(ValueError):
                check.verify(report, w)


if __name__ == "__main__":
    unittest.main()
