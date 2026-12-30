"""Small, synthetic versions of the public cache-on/off trace. No archive required."""

from copy import deepcopy
from hashlib import sha256
from pathlib import Path
import struct
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_uct_cache_replay_v1 as cache


def pair():
    # The canonical order is reversed. Only the completed visit to live index 0 wins.
    actions = [dict(index=0, kind="choose_target", refs=["spell", "giant"]),
               dict(index=1, kind="choose_target", refs=["spell", "wildling"])]
    node = dict(id=0, actor="p0", parent=None, committed=True, visits=1,
                actions=[dict(a, index=i) for i, a in enumerate(reversed(actions))],
                liveOrder=[1, 0], edgeVisits=[0, 1], edgeWins=[0, 1])
    choice = dict(node=0, action=1, step=10, physical=8, substep=0, live=0)
    first = dict(ordinal=0, choices=[choice], reason="win", backedUp=True,
                 terminal=dict(kind="Natural terminal", winner="p0"),
                 rollout=[[0, 10, 8, 0, 0], [1, 11, 9, 0, 0], [0, 12, 10, 0, 1]],
                 inference=dict(codes="umf", groups=[0], cacheBytes=[64], unapplied=False))
    last = dict(ordinal=1, choices=[choice.copy()], reason="truncated", backedUp=False,
                terminal=None, rollout=deepcopy(first["rollout"][:2]),
                inference=dict(codes="uhm", groups=[0, 1], cacheBytes=[64, 128], unapplied=True))
    table = sha256(struct.pack("<8I", 0, 1, 1, 2, 0, 0, 1, 1)).hexdigest()
    replay = dict(schema="mtg-kernel-uct-search-replay/v1", nodes=[node], actions=actions,
                  treeDigest="tree", tableDigest=table, simulations=[first, last],
                  boards=[{"players": [{"hand": []}, {"hand": []}]}])
    stats = [dict(index=0, visits=1, valueSum="1000000", meanValue="1000000"),
             dict(index=1, visits=0, valueSum="0", meanValue="0")]
    root_bytes = (struct.pack("<QIIqqIIqq", 2, 0, 1, 10**6, 10**6, 1, 0, 0, 0)
                  + struct.pack("<4I", 0, 5, 1, 1))
    search = dict(algorithm="persistent-uct", nodes=1, transitions=5, simulations=1,
                  stats=stats, digest=sha256(root_bytes).hexdigest(), uctReplay=replay)
    a = dict(id="d10", key=dict(actor="p0"), search=search, actions=actions, executed=0)
    b = deepcopy(a)
    for frame, cached in [(a, True), (b, False)]:
        r = frame["search"]["uctReplay"]
        if not cached:
            for attempt in r["simulations"]:
                event = attempt["inference"]
                event.update(codes=event["codes"].replace("h", "x").replace("m", "x"), cacheBytes=[])
        r["inference"] = dict(
            schema="mtg-kernel-uct-inference/v1", mode="cache" if cached else "uncached",
            budgetBytes=2**26 if cached else None, groups=2,
            totals=dict(requests=3, hits=int(cached), misses=2 if cached else 0,
                        forwards=3 - int(cached), uct=2, forced=1),
            paired=dict(mode="uncached" if cached else "cache", sourceSha256="off" if cached else "on",
                        requests=3, forwards=2 + int(cached), hits=int(not cached)))
    return a, b


class CacheTests(unittest.TestCase):
    def setUp(self):
        self.on, self.off = pair()
        self.a, self.b = (x["search"]["uctReplay"] for x in (self.on, self.off))

    def replay(self):
        return cache.root(self.on, self.off, "on", "off")

    def test_last_forward_counts_without_transition_or_backup(self):
        r = self.replay()
        self.assertEqual((r["completed"], r["wins"], r["transitions"], r["unapplied"]), (1, 1, 5, 1))
        self.assertEqual((r["tree_moves"], r["forced"], r["uncached_forwards"],
                          r["cached_forwards"], r["hits"]), (2, 1, 3, 2, 1))

    def test_cache_cannot_hit_a_new_group(self):
        self.a["simulations"][0]["inference"]["codes"] = "uhf"
        with self.assertRaisesRegex(ValueError, "first use"):
            self.replay()

    def test_same_counts_with_different_repeated_group(self):
        self.b["simulations"][1]["inference"]["groups"].reverse()
        with self.assertRaisesRegex(ValueError, "input stream"):
            self.replay()

    def test_no_silent_drop_of_unapplied_call(self):
        for r in self.a, self.b:
            r["simulations"][1]["inference"]["unapplied"] = False
        with self.assertRaisesRegex(ValueError, "unapplied"):
            self.replay()

    def test_same_corrupt_visit_counts_in_both_recordings(self):
        for r in self.a, self.b:
            r["nodes"][0]["edgeVisits"][1] += 1
        with self.assertRaisesRegex(ValueError, "backup"):
            self.replay()

    def test_changed_move_and_bad_live_mapping(self):
        self.b["simulations"][0]["rollout"][0][4] = 1
        with self.assertRaisesRegex(ValueError, "sampled path"):
            self.replay()
        self.a["simulations"][0]["rollout"][0][4] = 1
        with self.assertRaisesRegex(ValueError, "tree move"):
            self.replay()

    def test_hidden_hands_and_pair_identity(self):
        self.b["inference"]["paired"]["sourceSha256"] = "other"
        with self.assertRaisesRegex(ValueError, "paired summary"):
            self.replay()
        for r in self.a, self.b:
            r["boards"][0]["players"][0]["hand"] = ["hidden"]
        with self.assertRaisesRegex(ValueError, "sampled hand"):
            self.replay()

    def test_reused_node_needs_current_target_even_when_first_index_is_in_range(self):
        # Same swap as d192, reduced to two rows. Edge 1 used to be live 0.
        source = dict(kind="search-continuation", treeDigest="tree", root="d10")
        now = dict(id="d12", actions=[dict(a, index=i) for i, a in enumerate(reversed(self.on["actions"]))],
                   executed=1, decisionSource=dict(source, artifactSha256="on"),
                   searchLifecycle=dict(root="d10", mode="reuse", node=0, action=1, backups=1))
        other = dict(decisionSource=dict(source, artifactSha256="off"))
        result = cache.binding(now, {"d10": self.a}, "on", "off", other)
        self.assertEqual((result["first_live"], result["actual_live"]), (0, 1))
        now["executed"] = 0
        with self.assertRaisesRegex(ValueError, "object references"):
            cache.binding(now, {"d10": self.a}, "on", "off", other)
