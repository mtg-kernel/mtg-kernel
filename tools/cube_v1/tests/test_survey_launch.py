"""The launcher of the Cube survey program, with small scripts in place of the program."""

import contextlib
import hashlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tools.cube_v1 import survey_launch

# Its first argument is a statement to run after it has printed what it was given.
STAND_IN = """
import json, os, sys
names = ["CUBE_SURVEY_V2_PERMIT", "CUBE_SURVEY_V2_PERMIT_SHA256"]
mtg = [name for name in os.environ if name.startswith("MTG_")]
print(json.dumps([sys.argv[2:], [os.environ[name] for name in names], mtg]), flush=True)
print("an error text", file=sys.stderr, flush=True)
exec(sys.argv[1])
"""
FINISH = "os.mkdir('run'); open('run/finished.json', 'x').close()"


def sha(data):
    return hashlib.sha256(data).hexdigest()


class LaunchTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name).resolve()
        self.stand_in = self.folder / "stand_in.py"
        self.stand_in.write_text(STAND_IN, encoding="utf-8")

    def permit(self, **changes):
        return self.write(survey_launch.canonical({"executable_sha256": None, "out_dir": "run", **changes}))

    def write(self, data):
        path = self.folder / "permit.json"
        path.write_bytes(data)
        return path, sha(data)

    def launch(self, statement, permit):
        # The stand-in makes its files in the current folder. The launcher does not depend on it.
        with contextlib.chdir(self.folder):
            return survey_launch.launch([sys.executable, str(self.stand_in), statement], *permit)

    def names(self):
        return sorted(path.name for path in self.folder.iterdir())

    def test_starts_the_one_test_and_records_the_end(self):
        path, sha256 = self.permit(executable_sha256=survey_launch.file_sha256(Path(sys.executable)))
        with mock.patch.dict(os.environ, {"MTG_KERNEL_VECTOR_TANH": "1", "CUBE_SURVEY_V2_PERMIT": "another"}):
            code, folder = self.launch(FINISH, (Path(path.name), sha256))
        self.assertEqual((code, folder), (0, self.folder / "run"))
        self.assertEqual(
            self.names(), ["permit.json", "run", "run.exit.json", "run.log", "stand_in.py"]
        )
        log = (self.folder / "run.log").read_bytes()
        given, error = log.decode().splitlines()
        self.assertEqual(
            json.loads(given),
            [[survey_launch.ENTRY, "--exact", "--ignored", "--nocapture"], [str(path), sha256], []],
        )
        self.assertEqual(error, "an error text")
        self.assertEqual(
            (self.folder / "run.exit.json").read_bytes(),
            b'{"exit_code":0,"log_sha256":"%s","permit_sha256":"%s","schema":"cube_survey_exit/v1"}'
            % (sha(log).encode(), sha256.encode()),
        )

    def test_records_a_program_that_fails(self):
        # Windows has no signals. There this kill ends the program with the code 9.
        killed = 9 if os.name == "nt" else 128 + 9
        for number, (statement, due) in enumerate(
            [("sys.exit(101)", 101), ("os.kill(os.getpid(), 9)", killed)]
        ):
            out_dir = f"run{number}"
            with self.subTest(statement):
                code, _ = self.launch(statement, self.permit(out_dir=out_dir))
                record = json.loads((self.folder / f"{out_dir}.exit.json").read_bytes())
                self.assertEqual((code, record["exit_code"]), (due, due))

    def refuses(self, permit, words):
        before = self.names()
        with self.assertRaisesRegex(survey_launch.Refused, words):
            self.launch(FINISH, permit)
        self.assertEqual(self.names(), before)

    def test_starts_nothing_twice(self):
        for name in ("run", "run.log", "run.exit.json"):
            for make in (Path.mkdir, Path.touch):
                with self.subTest(name, make=make.__name__):
                    path = self.folder / name
                    make(path)
                    self.refuses(self.permit(), "there already")
                    path.rmdir() if path.is_dir() else path.unlink()

    def test_refuses_a_wrong_permit(self):
        path, sha256 = self.permit()
        self.refuses((path, sha(b"another permit")), "digest")
        self.refuses((path, sha256.upper()), "digest")
        self.refuses((self.folder / "absent.json", sha256), "absent.json")
        self.refuses((self.folder, sha256), "not a regular file")
        if os.name != "nt":  # There a link can need special rights.
            link = self.folder / "link.json"
            link.symlink_to(path)
            self.refuses((link, sha256), "not a regular file")
        self.refuses(self.permit(executable_sha256=sha(b"another program")), "another program")
        spaced, repeated = b'{"out_dir": "run"}', b'{"out_dir":"a","out_dir":"run"}'
        for data in (spaced, repeated, b'["run"]', b'{"out_dir":"\\ud800"}'):
            with self.subTest(data):
                self.refuses(self.write(data), "canonical|surrogates")
        parts = ("", ".", "..", "/run", "run/", "a//run", "../run", "a/../run", "a\\run", "c:run")
        for out_dir in (None, 1, *parts):
            with self.subTest(out_dir=out_dir):
                self.refuses(self.permit(out_dir=out_dir), "out_dir")
        self.refuses(self.permit(out_dir="absent/run"), "absent")

    def main(self, *arguments):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = survey_launch.main([str(argument) for argument in arguments])
        return code, out.getvalue()

    def test_command_line(self):
        permit = self.permit()
        code, text = self.main(self.folder / "no_program", *permit)
        self.assertEqual(code, 2)
        self.assertIn("did not start", text)
        self.assertEqual(self.names(), ["permit.json", "stand_in.py"])
        # Python takes the name of the test for a script, and does not find it.
        code, text = self.main(sys.executable, *permit)
        self.assertEqual(code, 1)
        self.assertIn("exit code 2, not finished", text)
        self.assertIn(b"cube_survey_v2_run", (self.folder / "run.log").read_bytes())

    def test_only_a_finished_folder_is_a_success(self):
        folder = self.folder / "run"
        whole = survey_launch.canonical({"files": [], "schema": "cube_survey_finished/v1"})
        # No folder, then an empty file, a cut one, other content, more brackets than json.loads
        # can follow, and the whole one.
        for data in (None, b"", whole[:-1], b"{}", b"[]", b"\xff", b"[" * 100_000, whole):
            if data is not None:
                folder.mkdir(exist_ok=True)
                (folder / "finished.json").write_bytes(data)
            for code in (0, 101):
                due = 0 if data == whole and code == 0 else 1
                with self.subTest(data=data and data[:50], code=code):
                    with mock.patch.object(survey_launch, "launch", return_value=(code, folder)):
                        result, text = self.main("program", "permit", "digest")
                    self.assertEqual(result, due)
                    self.assertEqual("not finished" in text, data != whole)


if __name__ == "__main__":
    unittest.main()
