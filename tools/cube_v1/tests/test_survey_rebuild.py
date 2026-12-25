import contextlib
import copy
import hashlib
import io
import json
import re
import shutil
import stat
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


SHIPPED_KNOWN = frozenset(c.KNOWN)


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

    def run_tool(self, *args, reason=None, digest=None):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            actual = rebuild.main([str(self.deal), digest or sha(self.deal), str(self.out), *args])
        self.assertEqual(actual, 2 if reason else 0, err.getvalue())
        if reason:
            self.assertEqual(err.getvalue().strip(), reason)
            self.assertFalse(list(self.base.glob(".rebuild-*")))
            self.assertFalse(self.out.exists())

    def test_vectors_and_isolated_command(self):
        subprocess.run([sys.executable, "-I", "-B", TOOLS / "survey_rebuild.py",
                        self.deal, sha(self.deal), self.out], check=True, cwd=self.base)
        ordinary = self.base / "ordinary"
        ordinary.mkdir()
        self.assertEqual(stat.S_IMODE(self.out.stat().st_mode), stat.S_IMODE(ordinary.stat().st_mode))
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
        self.assertEqual(result.stderr.strip(), b"file_set: output exists")
        self.assertEqual(json.loads((self.out / "rebuild.json").read_bytes()), report)

    def test_overlap_and_exact_names(self):
        self.rows[0].update(group="Multicolor", name=" \u00e9\"\\\n ")
        self.ids[0].update(name=self.rows[0]["name"], has_definition=False, card_id=None)
        self.files["gaps.json"]["fdn_only"].append(self.ids[0]["name"])
        omitted = self.files["removals.json"][0]
        next(row for row in self.ids if row["name"] == omitted).update(has_definition=False, card_id=None)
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
        self.run_tool(reason="format: no playable pair")
        self.ids[25]["is_land"] = True
        self.write()
        self.run_tool(reason="format: no playable pair")
        self.ids[0]["is_land"] = True
        self.config["count"] = 2
        self.write()
        self.run_tool(reason="format: repeated pair at index 1")
        self.config["count"] = 1
        self.write()
        self.run_tool()
        decks = json.loads((self.out / "decks.jsonl").read_bytes())["episode"]["selected"]
        self.assertEqual({d["label"][-2:] for d in decks}, {"WU", "BG"})
        report = self.out / "rebuild.json"
        self.out = self.base / "next"
        self.config["first"] += 1
        self.write()
        self.run_tool("--earlier", str(report), sha(report), reason="format: repeated pair at index 0")
        self.reset()
        self.run_tool("--earlier", str(report), "0" * 64, reason="digest: rebuild.json")
        self.run_tool("--earlier", str(report), sha(report))
        self.assertEqual(json.loads((self.out / "rebuild.json").read_bytes())["earlier"], [sha(report)])
        self.out = self.base / "last"
        prior = json.loads(report.read_bytes())
        for change, detail in (
            (dict(games=2), "earlier pairs"), (dict(pairs=["X"]), "bad hex digits"),
            (dict(extra=0), "expected keys deal_sha256 pool_sha256 decks_sha256 games "
             "reference_card_ids_sha256 pairs earlier"),
            (dict(pairs=prior["pairs"] * 2, games=2), "earlier pairs"),
            (dict(pairs=prior["pairs"] * 2), "earlier pairs"),
            (dict(earlier=[None]), "expected text"), (dict(earlier={}), "expected array"),
            (dict(deal_sha256="0"), "bad hex digits"),
            (dict(reference_card_ids_sha256="0"), "bad hex digits"),
        ):
            with self.subTest(change=change):
                report.write_bytes(encode(prior | change))
                self.run_tool("--earlier", str(report), sha(report), reason="format: " + detail)

    def test_second_table(self):
        self.small()
        self.config["reference_card_ids"] = dict(path="other.json")
        other = self.files["other.json"] = copy.deepcopy(self.files["ids.json"])
        for row in other["cards"]:
            row["card_id"] += 5
        for change, detail in (
            (dict(card_id=90), "different ID order"), (dict(card_id=6), "duplicate card ID"),
            (dict(is_land=False), "land mismatch"),
            (dict(has_definition=False, card_id=None), "missing ID"), (dict(name="Other"), "ID file order"),
        ):
            old = other["cards"][0]
            other["cards"][0] = old | change
            self.write()
            self.run_tool(reason="format: " + detail)
            other["cards"][0] = old
        self.write()
        self.run_tool()
        report = json.loads((self.out / "rebuild.json").read_bytes())
        self.assertEqual(report["reference_card_ids_sha256"], sha(self.base / "other.json"))

    def test_shipped_lock_inputs(self):
        self.assertEqual(len(json.loads(c.PUBLIC_LIST.read_bytes())["cards"]), 540)
        self.assertEqual(len(SHIPPED_KNOWN), 601)

    def test_known_numbers_are_the_same_everywhere(self):
        def numbers(ranges):
            return {n for first, last in ranges for n in range(first, last + 1)}

        program = (TOOLS.parents[1] / "mtg-kernel/src/cube_seed_guard_v1.rs").read_text("utf-8")
        (count, body), = re.findall(
            r"^pub const CUBE_KNOWN_SEEDS_V1: \[\(u64, u64\); (\d+)\] = \[\n(.*?)^\];", program, re.M | re.S)
        body = body.replace("u64::MAX", str(c.MAX)).replace("_", "")
        ranges = [tuple(map(int, pair)) for pair in re.findall(r"^    \((\d+), (\d+)\),$", body, re.M)]
        self.assertEqual((len(ranges), body.count("\n")), (int(count), int(count)))
        self.assertEqual(numbers(ranges), SHIPPED_KNOWN)

        page = (TOOLS / "SURVEY_FORMATS.md").read_text("utf-8")
        table = page.split("These are the known numbers.")[1].split("\n\n")[1].splitlines()
        self.assertEqual(table[:2], ["| Numbers | Count |", "|---|---|"])
        rows = [re.fullmatch(r"\| (\d+)(?: to (\d+))? \| (\d+) \|", row).groups() for row in table[2:]]
        listed = [(int(first), int(last or first)) for first, last, _ in rows]
        self.assertEqual(listed, ranges)
        self.assertEqual([last - first + 1 for first, last in listed], [int(count) for *_, count in rows])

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
            self.run_tool(reason="lock: public list overlap")
            overlap(25)
            for purpose, first, count in (("rehearsal", 4999, 2), ("survey", 5002, 3),
                                          ("confirmation", 4999, 1)):
                self.config.update(purpose=purpose, first=first, count=count,
                                   approvals=[dict(name="a", sha256="1" * 64)])
                self.write()
                reason = "reserved range" if purpose == "rehearsal" else "unavailable range"
                self.run_tool(reason="lock: " + reason)
            self.config.update(first=1000, count=1, purpose="rehearsal")
            self.write()
            self.run_tool()

    def test_crash_checks(self):
        self.small()
        public = self.base / "public.json"
        rows = self.rows
        others = [dict(name=f"Other {i}", group="Azorius") for i in range(50)]
        approvals = [dict(name="a", sha256="1" * 64)]
        crash, rehearsal = "crash_check", "crash_check_rehearsal"
        outside, touches = "lock: outside the crash-check range", "lock: crash-check range"
        with patch.object(c, "PUBLIC_LIST", public), patch.object(c, "CRASH_CHECK", range(2000, 2010)):
            for cards, purpose, first, count, reason in (
                (rows[::-1], crash, 2000, 1, None), (rows, crash, 2009, 1, None),
                (rows, crash, 1999, 1, outside), (rows, crash, 1999, 2, outside),
                (rows, crash, 2009, 2, outside), (rows, crash, 2010, 1, outside),
                (rows[1:], crash, 2000, 1, "lock: not the public list"),
                (rows + others[:1], crash, 2000, 1, "lock: not the public list"),
                ([rows[0] | dict(group="Boros"), *rows[1:]], crash, 2000, 1, "lock: not the public list"),
                (others, rehearsal, 1999, 1, None), (others, rehearsal, 2010, 1, None),
                *((others, purpose, first, count, touches)
                  for purpose in (rehearsal, "rehearsal", "survey", "confirmation")
                  for first, count in ((1999, 2), (2000, 1), (2009, 2), (1999, 12))),
                (others, rehearsal, 4999, 2, "lock: reserved range"),
                # An ordinary rehearsal may share half of the rows, this one not even a name.
                (others[1:] + rows[:1], "rehearsal", 1000, 1, None),
                (others[1:] + [rows[0] | dict(group="Boros")], rehearsal, 1000, 1, "lock: name on the public list"),
            ):
                with self.subTest(purpose=purpose, first=first, count=count, reason=reason):
                    public.write_bytes(encode(dict(schema="cube_list/v1", cards=cards)))
                    self.config.update(purpose=purpose, first=first, count=count,
                                       approvals=[] if purpose == rehearsal else approvals)
                    self.write()
                    self.run_tool(reason=reason)
                    shutil.rmtree(self.out, ignore_errors=True)
            self.config.update(purpose=crash, first=2000, count=1, approvals=[])
            self.write()
            self.run_tool(reason="format: approvals")
        # The shipped range, without a deck.
        start, stop = c.CRASH_CHECK.start, c.CRASH_CHECK.stop
        for first, count in ((start - 1, 2), (stop - 1, 1), (stop - 1, 2)):
            for purpose in (rehearsal, "rehearsal", "survey", "confirmation"):
                with self.assertRaisesRegex(c.Refusal, "^crash-check range$"):
                    c.lock(dict(first=first, count=count, purpose=purpose), [])

    def test_noncanonical_and_digests(self):
        for detail, edit in (
            ("noncanonical JSON", lambda b: b + b"\n"),
            ("invalid JSON", lambda b: b"\xef\xbb\xbf" + b),
            ("invalid JSON number", lambda b: b.replace(b"1000,", b"1e3,")),
            ("invalid JSON number", lambda b: b.replace(b"1000,", b"1000.0,")),
            ("noncanonical JSON", lambda b: b.replace(b"1000,", b"-0,")),
            ("invalid JSON", lambda b: b.replace(b"1000,", b"01000,")),
            ("invalid JSON", lambda b: b.replace(b"1000,", b"+1000,")),
            ("noncanonical JSON", lambda b: b.replace(b"1000,", b"1000, ")),
            ("noncanonical JSON", lambda b: b.replace(b"list", b"l\\u0069st")),
            ("duplicate key", lambda b: b'{"first":1000,' + b[1:]),
            ("invalid JSON", lambda b: b"\xff"),
            ("noncanonical JSON", lambda b: b.replace(b'"count":8,', b'')
             .replace(b'{"approvals"', b'{"count":8,"approvals"')),
        ):
            self.write(transform=edit)
            self.run_tool(reason="format: " + detail)
        self.write({"list.json": b'{"extra":1,"extra":2,' + encode(self.files["list.json"])[1:]})
        self.run_tool(reason="format: duplicate key")
        self.write()
        self.run_tool(reason="digest: deal.json", digest="0" * 64)
        (self.base / "list.json").write_bytes(b"[]")
        self.run_tool(reason="digest: list.json")
        (self.base / "list.json").unlink()
        self.run_tool(reason="format: FileNotFoundError reading or writing deal")

    def test_bad_inputs(self):
        approval = dict(name="a", sha256="1" * 64)
        for change, detail in (
            (dict(schema="bad"), "expected deal schema"),
            (dict(count=0), "integer out of range"), (dict(count=100001), "integer out of range"),
            (dict(first=-1), "integer out of range"), (dict(first=True), "integer out of range"),
            (dict(purpose="bad"), "invalid value"), (dict(max_policy_steps=0), "integer out of range"),
            (dict(max_physical_decisions=False), "integer out of range"),
            (dict(extra=1), "expected keys purpose first count max_physical_decisions max_policy_steps "
             "cube_list gaps removals card_ids reference_card_ids approvals"),
            (dict(approvals=[approval] * 2), "approvals"),
            (dict(approvals=[approval | dict(name="z"), approval]), "approvals"),
            (dict(approvals=[approval | dict(sha256="A" * 64)]), "bad hex digits"),
            (dict(purpose="survey"), "approvals"),
            (dict(cube_list=None), "expected keys path sha256"),
            (dict(reference_card_ids={}), "expected keys path sha256"),
            *((dict(cube_list=dict(path=p, sha256=self.config["cube_list"]["sha256"])), "invalid relative path")
              for p in ("", ".", "..", "/a", "a//b", "a/../b", "./list.json", "a:b", "a\\b")),
        ):
            self.deal.write_bytes(encode(self.config | change))
            self.run_tool(reason="format: " + detail)
        for detail, edit in (
            ("card names", lambda: self.rows[0].update(name="Plains")),
            ("unknown group", lambda: self.rows[0].update(group="Other")),
            ("card names", lambda: self.rows[0].update(name=self.rows[1]["name"])),
            ("integer out of range", lambda: self.ids[0].update(card_id=None)),
            ("integer out of range", lambda: self.ids[0].update(card_id=65536)),
            ("integer out of range", lambda: self.ids[0].update(card_id=True)),
            ("invalid value", lambda: self.ids[0].update(is_land=0)),
            ("invalid value", lambda: self.ids[0].update(has_definition=False)),
            ("missing ID", lambda: self.ids[0].update(has_definition=False, card_id=None)),
            ("missing ID", lambda: self.ids[-1].update(has_definition=False, card_id=None)),
            ("basic is not land", lambda: self.ids[-1].update(is_land=False)),
            ("ID file order", lambda: self.ids.reverse()),
            ("duplicate card ID", lambda: self.ids[0].update(card_id=self.ids[-1]["card_id"])),
            ("bad hex digits", lambda: self.files["ids.json"].update(kernel_carddb_hash="A" * 16)),
            ("gap outside list", lambda: self.files["gaps.json"].update(partial=["unknown"])),
            ("removals", lambda: self.files["removals.json"].reverse()),
            ("removals", lambda: self.files["removals.json"].append("unknown")),
            ("removals", lambda: self.files["removals.json"].append(self.files["removals.json"][-1])),
        ):
            self.reset()
            edit()
            self.write()
            self.run_tool(reason="format: " + detail)

    def test_duplicate_omitted_id(self):
        omitted = self.files["removals.json"][0]
        row = next(r for r in self.ids if r["name"] == omitted)
        row.update(card_id=self.ids[-1]["card_id"], has_definition=True)
        self.write()
        self.run_tool(reason="format: duplicate card ID")
