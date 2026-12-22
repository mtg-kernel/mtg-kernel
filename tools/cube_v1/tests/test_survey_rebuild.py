import contextlib
import copy
import hashlib
import io
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

TOOLS = Path(__file__).resolve().parents[1]
FIXTURE = TOOLS / "tests/fixtures/survey_deal_v1"
sys.path.insert(0, str(TOOLS))
import survey_common as c
import survey_rebuild as rebuild


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class RebuildTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.deal = self.base / "deal.json"
        self.out = self.base / "out"
        self.enterContext(patch.object(c, "BOUNDARY", 5000))
        self.enterContext(patch.object(c, "KNOWN", {5003}))
        self.reset()

    def reset(self):
        shutil.copytree(FIXTURE, self.base, dirs_exist_ok=True)
        self.files = {p.name: json.loads(p.read_bytes()) for p in self.base.glob("*.json")}
        self.config = self.files["deal.json"]
        self.rows = self.files["list.json"]["cards"]
        self.ids = self.files["ids.json"]["cards"]

    def write(self, raw=None, transform=None):
        for k in ("cube_list", "gaps", "removals", "card_ids", "reference_card_ids"):
            ref = self.config[k]
            if ref:
                path = self.base / ref["path"]
                path.write_bytes((raw or {}).get(path.name, encode(self.files[path.name])))
                ref["sha256"] = sha(path)
        data = encode(self.config)
        self.deal.write_bytes(transform(data) if transform else data)

    def run_tool(self, *args, status=0, digest=None):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            actual = rebuild.main([str(self.deal), digest or sha(self.deal), str(self.out), *args])
        self.assertEqual(actual, status, err.getvalue())
        if status:
            self.assertTrue(err.getvalue())
            self.assertFalse(self.out.exists())

    def test_vectors_and_isolated_command(self):
        subprocess.run([sys.executable, "-I", "-B", TOOLS / "survey_rebuild.py",
                        self.deal, sha(self.deal), self.out], check=True, cwd=self.base)
        for name in ("pool.json", "decks.jsonl"):
            self.assertEqual((self.out / name).read_bytes(), (FIXTURE / name).read_bytes())
        report = json.loads((self.out / "rebuild.json").read_bytes())
        rows = [json.loads(line) for line in (self.out / "decks.jsonl").read_bytes().split(b"\n")]
        vectors = self.files["vectors.json"]
        self.assertEqual(vectors["schema"], "cube_survey_vectors/v1")
        for seed, key in ((1, "splitmix64_from_1"), (1000 ^ 0x637562656465616C, "first_deal_words")):
            rng = c.Stream(seed)
            self.assertEqual([rng.word() for _ in range(3)], vectors[key])
        for i, row in enumerate(rows):
            uniform, seats = c.game_streams(row["episode"]["seed"])
            self.assertEqual(vectors["games"][i], dict(
                index=i, uniform_start=uniform.start, policy_starts=[s.start for s in seats],
                pair_sha256=report["pairs"][i], library_sha256=c.library(row["episode"])))
        self.assertEqual(report, dict(
            schema="cube_survey_rebuild/v1", deal_sha256=sha(self.deal), games=8,
            pool_sha256=sha(self.out / "pool.json"), decks_sha256=sha(self.out / "decks.jsonl"),
            reference_card_ids_sha256=None, earlier=[], pairs=[g["pair_sha256"] for g in vectors["games"]]))
        result = subprocess.run([sys.executable, "-I", "-B", TOOLS / "survey_rebuild.py",
                                 self.deal, sha(self.deal), self.out], capture_output=True)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(json.loads((self.out / "rebuild.json").read_bytes()), report)

    def test_overlap_and_exact_names(self):
        self.rows[0].update(group="Multicolor", name=" \u00e9\"\\\n ")
        self.ids[0].update(name=self.rows[0]["name"], has_definition=False, card_id=None)
        self.files["gaps.json"]["fdn_only"].append(self.ids[0]["name"])
        self.files["removals.json"].insert(0, self.ids[0]["name"])
        self.write()
        self.run_tool()
        pool = json.loads((self.out / "pool.json").read_bytes())
        self.assertEqual(pool["omitted"][0], dict(name=self.ids[0]["name"],
                                                  reasons=["gap", "removal", "multicolor"]))

    def small(self):
        self.files["removals.json"] = []
        self.files["gaps.json"]["missing"] = []
        self.rows[:] = [dict(name=f"Test {i}", group="Azorius" if i < 25 else "Golgari")
                        for i in range(50)]
        self.ids[:-5] = [dict(name=r["name"], card_id=i, is_land=i % 25 < 2, has_definition=True)
                         for i, r in enumerate(self.rows)]
        self.config["count"] = 1

    def test_fallback_and_pair_reuse(self):
        self.small()
        self.ids[0]["is_land"] = self.ids[25]["is_land"] = False
        self.write()
        self.run_tool(status=2)
        self.ids[25]["is_land"] = True
        self.write()
        self.run_tool(status=2)
        self.ids[0]["is_land"] = True
        self.config["count"] = 2
        self.write()
        self.run_tool(status=2)
        self.config["count"] = 1
        self.write()
        self.run_tool()
        decks = json.loads((self.out / "decks.jsonl").read_bytes())["episode"]["selected"]
        self.assertEqual({d["label"][-2:] for d in decks}, {"WU", "BG"})
        report = self.out / "rebuild.json"
        self.out = self.base / "next"
        self.config["first"] += 1
        self.write()
        self.run_tool("--earlier", str(report), sha(report), status=2)
        self.reset()
        self.run_tool("--earlier", str(report), "0" * 64, status=2)
        self.run_tool("--earlier", str(report), sha(report))
        self.assertEqual(json.loads((self.out / "rebuild.json").read_bytes())["earlier"], [sha(report)])
        self.out = self.base / "last"
        prior = json.loads(report.read_bytes())
        for edit in (dict(games=2), dict(pairs=["X"]), dict(extra=0),
                     dict(pairs=prior["pairs"] * 2, games=2), dict(earlier=[None])):
            report.write_bytes(encode(prior | edit))
            self.run_tool("--earlier", str(report), sha(report), status=2)

    def test_second_table(self):
        self.small()
        self.config["reference_card_ids"] = dict(path="other.json")
        other = self.files["other.json"] = copy.deepcopy(self.files["ids.json"])
        for row in other["cards"]:
            row["card_id"] += 5
        for change in (dict(card_id=90), dict(card_id=6), dict(is_land=False),
                       dict(has_definition=False, card_id=None), dict(name="Other")):
            old = other["cards"][0]
            other["cards"][0] = old | change
            self.write()
            self.run_tool(status=2)
            other["cards"][0] = old
        self.write()
        self.run_tool()
        report = json.loads((self.out / "rebuild.json").read_bytes())
        self.assertEqual(report["reference_card_ids_sha256"], sha(self.base / "other.json"))

    def test_shipped_lock_inputs(self):
        self.assertEqual(len(json.loads(c.PUBLIC_LIST.read_bytes())["cards"]), 540)
        self.assertEqual(len(c.KNOWN), 207)

    def test_lock(self):
        self.small()
        public = self.base / "public.json"
        def overlap(n):
            public.write_bytes(encode(dict(schema="cube_list/v1", cards=self.rows[:n][::-1])))
        # Exercise overflow only on the range predicate, never through a dealer.
        with self.assertRaisesRegex(c.Refusal, "range overflow"):
            c.lock(dict(first=c.MAX, count=2, purpose="survey"), [])
        with patch.object(c, "PUBLIC_LIST", public):
            overlap(26)
            self.write()
            self.run_tool(status=2)
            overlap(25)
            for purpose, first, count in (("rehearsal", 4999, 2), ("survey", 5002, 3),
                                          ("confirmation", 4999, 1)):
                self.config.update(purpose=purpose, first=first, count=count,
                                   approvals=[dict(name="a", sha256="1" * 64)])
                self.write()
                self.run_tool(status=2)
            self.config.update(first=1000, count=1, purpose="rehearsal")
            self.write()
            self.run_tool()

    def test_noncanonical_and_digests(self):
        for edit in (lambda b: b + b"\n", lambda b: b"\xef\xbb\xbf" + b,
                     lambda b: b.replace(b"1000,", b"1e3,"),
                     lambda b: b.replace(b"1000,", b"1000.0,"),
                     lambda b: b.replace(b"1000,", b"-0,"),
                     lambda b: b.replace(b"1000,", b"01000,"),
                     lambda b: b.replace(b"1000,", b"+1000,"),
                     lambda b: b.replace(b"1000,", b"1000, "),
                     lambda b: b.replace(b"list", b"l\\u0069st"),
                     lambda b: b'{"first":1000,' + b[1:], lambda b: b"\xff",
                     lambda b: json.dumps(self.config, separators=(",", ":"), sort_keys=False)
                     .replace('"count":8,', '').replace('{"approvals"', '{"count":8,"approvals"').encode()):
            self.write(transform=edit)
            self.run_tool(status=2)
        self.write({"list.json": b'{"extra":1,"extra":2,' + encode(self.files["list.json"])[1:]})
        self.run_tool(status=2)
        self.write()
        self.run_tool(status=2, digest="0" * 64)
        (self.base / "list.json").write_bytes(b"[]")
        self.run_tool(status=2)
        (self.base / "list.json").unlink()
        self.run_tool(status=2)

    def test_bad_inputs(self):
        approval = dict(name="a", sha256="1" * 64)
        for change in (dict(schema="bad"), dict(count=0), dict(count=100001), dict(first=-1),
                       dict(first=True), dict(purpose="bad"), dict(max_policy_steps=0),
                       dict(max_physical_decisions=False), dict(extra=1), dict(approvals=[approval] * 2),
                       dict(approvals=[approval | dict(name="z"), approval]),
                       dict(approvals=[approval | dict(sha256="A" * 64)]), dict(purpose="survey"),
                       dict(cube_list=None), dict(reference_card_ids={}),
                       *(dict(cube_list=dict(path=p, sha256="0" * 64)) for p in
                         ("", ".", "..", "/a", "a//b", "a/../b", "a/./b", "a:b", "a\\b"))):
            self.deal.write_bytes(encode(self.config | change))
            self.run_tool(status=2)
        for edit in (
            lambda: self.rows[0].update(name="Plains"), lambda: self.rows[0].update(group="Other"),
            lambda: self.rows[0].update(name=self.rows[1]["name"]),
            lambda: self.ids[0].update(card_id=None), lambda: self.ids[0].update(card_id=65536),
            lambda: self.ids[0].update(card_id=True), lambda: self.ids[0].update(is_land=0),
            lambda: self.ids[0].update(has_definition=False),
            lambda: self.ids[0].update(has_definition=False, card_id=None),
            lambda: self.ids[-1].update(has_definition=False, card_id=None),
            lambda: self.ids[-1].update(is_land=False), lambda: self.ids.reverse(),
            lambda: self.ids[0].update(card_id=self.ids[-1]["card_id"]),
            lambda: self.files["ids.json"].update(kernel_carddb_hash="A" * 16),
            lambda: self.files["gaps.json"].update(partial=["unknown"]),
            lambda: self.files["removals.json"].reverse(),
            lambda: self.files["removals.json"].append("unknown"),
            lambda: self.files["removals.json"].append(self.files["removals.json"][-1]),
        ):
            self.reset()
            edit()
            self.write()
            self.run_tool(status=2)
