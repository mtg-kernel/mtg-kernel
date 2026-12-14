"""Synthetic recording tests. CI needs neither the public archive nor the checkpoint."""

import copy
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_search_replay_v1 as audit


def recording():
    board = {"players": [{"hand": []}, {"hand": []}]}
    actions = [{"index": 0}, {"index": 1}]
    nodes = [
        dict(id=0, actor="p0", actions=actions, priors=[700000, 300000], visits=2,
             children=[[1], []], edgeVisits=[2, 0], edgeValueSums=["-5", "0"]),
        dict(id=1, actor="p1", actions=[{"index": 0}], priors=[1000000], visits=2,
             children=[[]], edgeVisits=[1], edgeValueSums=["1"]),
    ]

    def choice(i):
        return dict(node=i, action=0, board=copy.deepcopy(board), scores=[0] * (2-i))

    sims = [
        dict(ordinal=0, value="-6", choices=[choice(0)], reason="expanded", leafNode=1, leaf=board),
        dict(ordinal=1, value="1", choices=[choice(0), choice(1)], reason="transition_budget",
             leafNode=None, leaf=board),
    ]
    stats = [dict(index=0, visits=2, valueSum="-5", meanValue="-2"),
             dict(index=1, visits=0, valueSum="0", meanValue="0")]
    key = {"actor": "p0", "physical": 9, "substep": 2}
    replay = dict(schema="mtg-kernel-search-replay/v2", complete=True, key=key.copy(),
                  nodes=nodes, simulations=sims)
    search = dict(replay=replay, stats=stats, transitions=3, nodes=2, simulations=2,
                  digest="2197dd7793b1ff9c2c699110152a62d42ed14a854fd40fdc30c1d5836a31187d")
    return dict(id="d9", executed=0, actions=copy.deepcopy(actions), key=key, search=search)


class ReplayTest(unittest.TestCase):
    def test_cutoff_is_an_evaluation_without_an_extra_node(self):
        f = recording()
        audit.replay(f)
        traced = audit.work([f])
        self.assertEqual(traced, {"roots": 1, "root_rows": 2, "direct_policy_calls": 1,
                                  "direct_search_transitions": 0, "replayed_roots": 1,
                                  "search_simulations": 2, "search_transitions": 3, "search_nodes": 2,
                                  "search_evaluator_calls_min": 3, "search_evaluator_calls_max": 3})
        incomplete = copy.deepcopy(f)
        del incomplete["search"]["replay"]
        combined = audit.work([f, incomplete])
        self.assertEqual(combined["direct_policy_calls"], 2)
        self.assertEqual(combined["replayed_roots"], 1)
        self.assertEqual(combined["search_evaluator_calls_min"], 5)
        self.assertEqual(combined["search_evaluator_calls_max"], 6)

    def test_impossible_work_and_unsupported_leaf_rejected(self):
        for field, x in [("nodes", 0), ("nodes", 4), ("transitions", 1), ("simulations", False)]:
            f = recording()
            f["search"][field] = x
            with self.assertRaises(ValueError):
                audit.work([f])
        f = recording()
        f["search"]["replay"]["simulations"][-1]["reason"] = "natural"
        with self.assertRaisesRegex(ValueError, "unexpected leaf"):
            audit.replay(f)

    def test_signed_mean_zero_visits_and_expansion(self):
        f = recording()
        self.assertEqual(audit.root_digest(f), f["search"]["digest"])
        self.assertEqual(audit.replay(f)["action_rows"], 3)
        f["search"]["stats"][0]["meanValue"] = "-3"
        with self.assertRaisesRegex(ValueError, "mean"):
            audit.root_digest(f)

    def test_digest_binds_executed_move(self):
        f = recording()
        f["executed"] = 1
        with self.assertRaisesRegex(ValueError, "digest"):
            audit.root_digest(f)

    def test_root_sum_must_fit_its_wire_width(self):
        f = recording()
        f["search"]["stats"][0]["valueSum"] = str(2**63)
        with self.assertRaisesRegex(ValueError, "root sum"):
            audit.root_digest(f)

    def test_unaltered_root_does_not_excuse_changed_leaf_backup_or_link(self):
        for key, value in (("edgeValueSums", ["-1"]), ("visits", 1), ("children", [[0]])):
            with self.subTest(key=key):
                f = recording()
                f["search"]["replay"]["nodes"][1][key] = value
                audit.root_digest(f)
                with self.assertRaises(ValueError):
                    audit.replay(f)

    def test_bad_reference_or_root(self):
        for field, value in (("action", -1), ("action", False), ("node", 2), ("scores", [])):
            with self.subTest(field=field):
                f = recording()
                f["search"]["replay"]["simulations"][1]["choices"][1][field] = value
                with self.assertRaises(ValueError):
                    audit.replay(f)
        f = recording()
        f["key"]["substep"] += 1
        with self.assertRaisesRegex(ValueError, "mapping"):
            audit.replay(f)

    def test_replay_order_redaction_and_return(self):
        for field, value in (("ordinal", 1), ("leafNode", 0), ("value", "-5"),
                             ("leaf", {"players": [{"hand": ["hidden"]}, {"hand": []}]})):
            with self.subTest(field=field):
                f = recording()
                f["search"]["replay"]["simulations"][0][field] = value
                with self.assertRaises(ValueError):
                    audit.replay(f)

    def test_unpinned_archive_rejected_before_parsing(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "bad.zip"
            path.write_bytes(b"wrong")
            with self.assertRaisesRegex(ValueError, "release archive"):
                audit.verify(path)
