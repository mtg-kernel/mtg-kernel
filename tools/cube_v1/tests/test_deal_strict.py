"""Unit tests for tools/cube_v1/deal_strict.py, compared with the pinned tools/cube_v1/deal.py."""

from __future__ import annotations

from contextlib import redirect_stderr, redirect_stdout
import copy
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from typing import Any
import unittest

CUBE_V1_DIR = Path(__file__).resolve().parent.parent
FIXTURES_DIR = Path(__file__).resolve().parent / "fixtures"

sys.path.insert(0, str(CUBE_V1_DIR))

import deal  # noqa: E402
import deal_strict  # noqa: E402
import pool  # noqa: E402

MARK = "@second member@"
BASE = {
    "schema": "mtg-kernel-native-expanded-training-run/v1",
    "iterations": [
        {
            "episodes": [
                {
                    "episode": {
                        "learner_seat": 0,
                        "max_physical_decisions": 16384,
                        "max_policy_steps": 32768,
                        "mulligan_modes": ["learned", "keep_seven"],
                    }
                }
            ]
        }
    ],
    "output_directory": "out/strict",
}


def _plain(key: str) -> str:
    return json.dumps(key)


def _escaped(key: str) -> str:
    """The same member name with its first character written as a unicode escape."""
    return f'"\\u{ord(key[0]):04x}{key[1:]}"'


def _duplicated(doc: Any, path: tuple[Any, ...], value: Any, spelled: str, first: bool) -> bytes:
    """`doc` as JSON, where the object that holds the member at `path` holds it a second time with
    `value`, under the name `spelled`, as its first or its last member."""
    doc = copy.deepcopy(doc)
    target = doc
    for step in path[:-1]:
        target = target[step]
    members = dict(target)
    assert path[-1] in members
    target.clear()
    target.update({MARK: value, **members} if first else {**members, MARK: value})
    return json.dumps(doc).replace(json.dumps(MARK), spelled).encode("utf-8")


class StrictDealerTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        pool_doc = pool.build_pool_from_paths(
            FIXTURES_DIR / "cube_list.json",
            FIXTURES_DIR / "gaps.json",
            FIXTURES_DIR / "id_export.json",
            FIXTURES_DIR / "fence.json",
        )
        constants = json.loads((FIXTURES_DIR / "constants.json").read_text(encoding="utf-8"))
        # Two dealt decks stand in for drafted decks. Each holds a basic land more than once.
        deck_a, deck_b = deal.deal_pair(
            deal.validate_pool(pool_doc), deal.validate_constants(constants), "fixture", "drafted", 0, 0
        )
        self.deck_a = deck_a["mainboard"]
        self.deck_b = deck_b["mainboard"]
        self.assertNotEqual(self.deck_a, self.deck_b)
        self.docs = {
            "pool": pool_doc,
            "constants": constants,
            "base": BASE,
            "deck": {"label": "x", "mainboard": self.deck_a, "source": {"id": 1}},
        }
        self.paths = {
            name: self._write(f"{name}.json", json.dumps(doc).encode("utf-8")) for name, doc in self.docs.items()
        }

    def _write(self, name: str, data: bytes) -> Path:
        path = self.tmp / name
        path.write_bytes(data)
        return path

    def _args(self, form: str, include_base: bool = False, **replaced: Path) -> list[str]:
        paths = {**self.paths, **replaced}
        args = ["--pool", str(paths["pool"]), "--constants", str(paths["constants"])]
        args += ["--namespace", "strict", "--run", "r1"]
        if form == "schedule":
            args += ["--update-start", "0", "--update-end", "2"]
        else:
            args += ["--read-b-deck", str(paths["deck"]), "--index", "2"]
        return args + (["--base", str(paths["base"])] if include_base else [])

    def _run(self, tool: Any, args: list[str]) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = tool.main(args)
        return code, out.getvalue(), err.getvalue()

    def _run_script(self, script: str, args: list[str]) -> subprocess.CompletedProcess[bytes]:
        command = [sys.executable, str(CUBE_V1_DIR / script), *args]
        return subprocess.run(command, capture_output=True, check=False)

    def _assert_same_bytes(self, args: list[str]) -> dict[str, Any]:
        """Both dealers accept `args` and write the same file; returns the document."""
        written = []
        for name, tool in (("pinned.json", deal), ("strict.json", deal_strict)):
            out = self.tmp / name
            self.assertEqual(self._run(tool, args + ["--out", str(out)]), (0, "", ""))
            written.append(out.read_bytes())
            out.unlink()
        self.assertEqual(written[0], written[1])
        return json.loads(written[1])

    def _assert_refused(self, args: list[str], bad: Path, key: str) -> None:
        """deal_strict refuses `args`, naming the file and the key, and writes nothing."""
        folder = self.tmp / "refused"
        code, out, err = self._run(deal_strict, args + ["--out", str(folder / "out.json")])
        self.assertEqual((code, out), (1, ""))
        self.assertEqual(err, f"deal.py: failed to parse JSON {bad}: duplicate JSON key {key!r}\n")
        self.assertFalse(folder.exists())
        self.assertEqual(self._run(deal_strict, args), (1, "", err))

    def test_refuses_a_second_mainboard_in_both_orders_and_escaped(self):
        for spelled in ('"mainboard"', r'"main\u0062oard"'):
            dealt = []
            for lists in ((self.deck_a, self.deck_b), (self.deck_b, self.deck_a)):
                with self.subTest(spelled=spelled, first=lists[0]):
                    text = f'{{"mainboard": {json.dumps(lists[0])}, {spelled}: {json.dumps(lists[1])}}}'
                    bad = self._write("bad.json", text.encode("utf-8"))
                    args = self._args("read_b", deck=bad)
                    # The pinned dealer takes the last list and records the digest of the whole file.
                    code, out, _ = self._run(deal, args)
                    self.assertEqual(code, 0)
                    doc = json.loads(out)
                    self.assertEqual(doc["drafted_deck"]["mainboard"], sorted(lists[1]))
                    self.assertEqual(doc["drafted_deck_sha256"], hashlib.sha256(bad.read_bytes()).hexdigest())
                    dealt.append(doc["drafted_deck"])
                    self._assert_refused(args, bad, "mainboard")
            self.assertNotEqual(dealt[0], dealt[1])

    def test_refuses_a_second_member_at_any_depth_of_every_input(self):
        episode = ("iterations", 0, "episodes", 0, "episode")
        cases = (
            ("pool", ("kernel_carddb_hash",), "0000000000000000"),
            ("pool", ("spells", 0, "name"), "Another Name"),
            ("pool", ("fenced", 0, "name"), "Not In The Pool"),
            ("constants", ("deck_size",), 12),
            ("base", ("output_directory",), "out/other"),
            ("base", (*episode, "max_policy_steps"), 32000),
            ("deck", ("label",), "x"),  # an equal value is a duplicate too
            ("deck", ("source", "id"), 2),  # an object that the dealer does not use
        )
        for source, path, value in cases:
            for form in ("read_b",) if source == "deck" else ("schedule", "read_b"):
                for spell in (_plain, _escaped):
                    for first in (True, False):
                        with self.subTest(source=source, path=path, form=form, spell=spell.__name__, first=first):
                            data = _duplicated(self.docs[source], path, value, spell(path[-1]), first)
                            bad = self._write("bad.json", data)
                            args = self._args(form, include_base=source == "base", **{source: bad})
                            # Nothing but the second member is wrong: the pinned dealer deals this input.
                            self.assertEqual(self._run(deal, args)[0], 0)
                            self._assert_refused(args, bad, path[-1])

    def test_refusal_leaves_an_existing_output_file_alone(self):
        bad = self._write("bad.json", b'{"mainboard": [1], "mainboard": [1]}')
        out = self._write("out.json", b"original")
        code, _, err = self._run(deal_strict, self._args("read_b", deck=bad) + ["--out", str(out)])
        self.assertEqual(code, 1)
        self.assertIn("duplicate JSON key 'mainboard'", err)
        self.assertEqual(out.read_bytes(), b"original")

    def test_valid_inputs_give_the_bytes_and_digests_of_the_pinned_dealer(self):
        self.assertLess(len(set(self.deck_a)), len(self.deck_a))
        decks = {
            "list": json.dumps(self.deck_a),
            "object": json.dumps({"label": "x", "mainboard": self.deck_a}, indent=1),
            "every id repeated": json.dumps(self.deck_a + self.deck_a),
            "escaped name, once": rf'{{"main\u0062oard": {json.dumps(self.deck_a)}}}',
            "one name in two objects": json.dumps({"mainboard": self.deck_a, "other": {"mainboard": [1]}}),
            "CRLF and outer spaces": " " + json.dumps(self.deck_a, indent=2).replace("\n", "\r\n") + "\r\n",
        }
        for name, text in decks.items():
            with self.subTest(deck=name):
                deck = self._write("valid.json", text.encode("utf-8"))
                doc = self._assert_same_bytes(self._args("read_b", deck=deck))
                self.assertEqual(doc["drafted_deck_sha256"], hashlib.sha256(deck.read_bytes()).hexdigest())
                self._assert_same_bytes(self._args("read_b", include_base=True, deck=deck))
        for form in ("schedule", "read_b"):
            with self.subTest(form=form):
                doc = self._assert_same_bytes(self._args(form))
                for source in ("pool", "constants"):
                    digest = hashlib.sha256(self.paths[source].read_bytes()).hexdigest()
                    self.assertEqual(doc[f"{source}_sha256"], digest)
                stamped = self._assert_same_bytes(self._args(form, include_base=True))
                self.assertEqual(stamped["output_directory"], "out/strict")
                self._assert_same_bytes(
                    self._args(form) + ["--max-physical-decisions", "500", "--max-policy-steps", "900"]
                )

    def test_other_refusals_are_those_of_the_pinned_dealer(self):
        for data in (b'{"mainboard": "1,2"}', b'{"label": "x"}', b"[]", b"[1.5]", b'{"mainboard": [1', b"\xff", b""):
            with self.subTest(data=data):
                args = self._args("read_b", deck=self._write("bad.json", data))
                pinned = self._run(deal, args)
                self.assertEqual(pinned[:2], (1, ""))
                self.assertEqual(self._run(deal_strict, args), pinned)
        args = self._args("read_b", deck=self.tmp / "absent.json")
        pinned = self._run(deal, args)
        self.assertEqual(pinned[:2], (1, ""))
        self.assertEqual(self._run(deal_strict, args), pinned)

    def test_the_functions_match_and_refuse_and_leave_the_deal_module_alone(self):
        pool_path, constants_path = self.paths["pool"], self.paths["constants"]
        schedule = (pool_path, constants_path, "strict", "r1", 0, 2)
        self.assertEqual(deal_strict.build_schedule_from_paths(*schedule), deal.build_schedule_from_paths(*schedule))
        read_b = (pool_path, constants_path, self.paths["deck"], "strict", "r1", 2)
        self.assertEqual(deal_strict.build_read_b_from_paths(*read_b), deal.build_read_b_from_paths(*read_b))

        bad = self._write("bad.json", _duplicated(self.docs["pool"], ("schema",), "other", '"schema"', True))
        with self.assertRaisesRegex(ValueError, "duplicate JSON key 'schema'"):
            deal_strict.build_schedule_from_paths(bad, *schedule[1:])
        with self.assertRaisesRegex(ValueError, "duplicate JSON key 'schema'"):
            deal_strict.build_read_b_from_paths(bad, *read_b[1:])
        # A caller of deal.py keeps its reader, also after deal_strict was imported and used.
        self.assertIs(deal.json, json)
        deal.build_schedule_from_paths(bad, *schedule[1:])

    def test_command_line_writes_the_same_stdout_bytes_and_nothing_on_refusal(self):
        for form in ("schedule", "read_b"):
            with self.subTest(form=form):
                pinned, strict = (self._run_script(name, self._args(form)) for name in ("deal.py", "deal_strict.py"))
                self.assertEqual(pinned.returncode, 0, pinned.stderr.decode("utf-8", "replace"))
                self.assertEqual(strict.returncode, 0, strict.stderr.decode("utf-8", "replace"))
                self.assertTrue(strict.stdout)
                self.assertEqual(strict.stdout, pinned.stdout)
        bad = self._write("bad.json", b'{"mainboard": [1], "mainboard": [1]}')
        refused = self._run_script("deal_strict.py", self._args("read_b", deck=bad))
        self.assertEqual((refused.returncode, refused.stdout), (1, b""))
        self.assertTrue(refused.stderr.startswith(b"deal.py: failed to parse JSON "), refused.stderr)
        self.assertIn(b"duplicate JSON key 'mainboard'", refused.stderr)

    def test_wrong_arguments_give_the_message_of_the_pinned_dealer(self):
        schedule, read_b = self._args("schedule"), self._args("read_b")
        cases = {
            "read (b) without an index": (read_b[:-2], b"--read-b-deck requires --index"),
            "read (b) with an update range": (read_b + ["--update-start", "0"], b"does not take --update-start"),
            "an index without read (b)": (schedule + ["--index", "2"], b"--index is only valid with --read-b-deck"),
            "neither form": (schedule[:-4], b"--update-start and --update-end are required"),
            "an index that is no integer": (read_b[:-1] + ["two"], b"argument --index: invalid int value"),
            "no pool": (schedule[2:], b"the following arguments are required: --pool"),
            "an unknown option": (schedule + ["--unknown"], b"unrecognized arguments: --unknown"),
        }
        for name, (args, message) in cases.items():
            with self.subTest(case=name):
                pinned, strict = (self._run_script(script, args) for script in ("deal.py", "deal_strict.py"))
                self.assertEqual((pinned.returncode, pinned.stdout), (2, b""))
                self.assertIn(b"deal.py: error: ", pinned.stderr)
                self.assertIn(message, pinned.stderr)
                self.assertEqual((strict.returncode, strict.stdout, strict.stderr), (2, b"", pinned.stderr))


if __name__ == "__main__":
    unittest.main()
