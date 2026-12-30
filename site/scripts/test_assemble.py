import contextlib
import gzip
import hashlib
import io
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import assemble


class AssemblePlayTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.site = root / "site"
        self.engine = root / "engine-dist"
        self.play = root / "play-dist"
        self.out = root / "out"
        for path in (self.site / "play", self.engine, self.play):
            path.mkdir(parents=True)

        self.homepage = b"<html>\r\n<head></head>\r\n<body><!-- PLAY_LINK --></body>\r\n</html>"
        (self.site / "index.html").write_bytes(self.homepage)
        for name in assemble.REQUIRED_PLAY_FILES:
            (self.site / "play" / name).write_bytes(b"PLAY_CACHE_VERSION" if name == "sw.js" else b"")
        for name in ("engine.js", "worker.js", "basilisk-3.bin", "basilisk-3.manifest.json"):
            (self.engine / name).write_bytes(b"")
        (self.engine / "engine.wasm.gz").write_bytes(gzip.compress(b"wasm"))
        for name in ("basilisk-4.bin", "assets.json", "cards.json", "scratch.bin"):
            (self.play / name).write_bytes(b"")
        (self.play / "play.wasm.gz").write_bytes(gzip.compress(b"play wasm"))

    def run_assemble(self, *args, out=None):
        stderr = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(stderr):
            result = assemble.main([
                "--site-dir", str(self.site), "--engine-dist", str(self.engine),
                "--out", str(out or self.out), *args,
            ])
        return result, stderr.getvalue()

    def test_standalone_and_demotape_omit_play(self):
        self.assertEqual(self.run_assemble(), (0, ""))
        self.assertFalse((self.out / "play").exists())
        self.assertEqual((self.out / "index.html").read_bytes(), self.homepage)
        self.assertTrue((self.out / "engine/engine.wasm.gz").is_file())

        self.assertEqual(self.run_assemble("--engine-base", "https://example.net/engine/"), (0, ""))
        self.assertFalse((self.out / "play").exists())
        self.assertFalse((self.out / "engine/engine.wasm.gz").exists())
        index = (self.out / "index.html").read_bytes()
        self.assertNotIn(b'href="./play/"', index)
        self.assertIn(b'<meta name="mtgk-engine-base" content="https://example.net/engine/">', index)

    def test_play_bundles_static_files_and_only_expected_build_assets(self):
        self.assertEqual(self.run_assemble("--play-dist", str(self.play)), (0, ""))
        self.assertEqual(
            {p.name for p in (self.out / "play").iterdir()},
            {*assemble.REQUIRED_PLAY_FILES,
             "basilisk-4.bin", "assets.json", "cards.json", "play.wasm.gz"},
        )
        self.assertEqual(
            (self.out / "index.html").read_bytes(),
            self.homepage.replace(b"<!-- PLAY_LINK -->", b'<a class="play-link" href="./play/">Play against Basilisk</a>'),
        )
        self.assertEqual((self.site / "index.html").read_bytes(), self.homepage)

    def test_cache_version_tracks_ui_model_and_shared_loader(self):
        def version():
            self.assertEqual(self.run_assemble("--play-dist", str(self.play)), (0, ""))
            return (self.out / "play/sw.js").read_bytes()
        versions = {version()}
        for path in (self.site / "play/ui.js", self.play / "basilisk-4.bin", self.engine / "engine.js"):
            path.write_bytes(b"changed")
            versions.add(version())
        self.assertEqual(len(versions), 4)
        self.assertTrue(all(len(value) == 64 for value in versions))

    def test_incomplete_play_package_preserves_previous_output(self):
        self.assertEqual(self.run_assemble(), (0, ""))
        (self.play / "assets.json").unlink()
        code, stderr = self.run_assemble("--play-dist", str(self.play))
        self.assertEqual(code, 1)
        self.assertIn("assets.json", stderr)
        self.assertEqual((self.out / "index.html").read_bytes(), self.homepage)
        self.assertFalse((self.out / "play").exists())

    def test_play_wasm_goes_through_decompressed_privacy_scan(self):
        (self.play / "play.wasm.gz").write_bytes(gzip.compress(b"debug location /home/test-user/code.rs"))
        code, stderr = self.run_assemble("--play-dist", str(self.play))
        self.assertEqual(code, 1)
        self.assertIn("play/play.wasm.gz (decompressed)", stderr)
        self.assertFalse(self.out.exists())

    def test_tensor_allowlist_cannot_hide_another_file_or_changed_bytes(self):
        weights = self.play / "basilisk-4.bin"
        raw = bytes.fromhex("543a5c54")
        weights.write_bytes(raw)
        name = "play/basilisk-4.bin"
        allowed = {(name, hashlib.sha256(raw).hexdigest()): {(0, raw)}}
        with patch.object(assemble, "ALLOWED_WEIGHT_MATCHES", allowed):
            self.assertFalse(assemble.scan_file(weights, name)[0])
            self.assertTrue(assemble.scan_file(weights, "engine/other.bin")[0])
            weights.write_bytes(raw + b".")
            self.assertTrue(assemble.scan_file(weights, name)[0])

    def test_play_files_count_toward_bundle_limit(self):
        self.assertEqual(self.run_assemble(), (0, ""))
        previous_size = sum(p.stat().st_size for p in self.out.rglob("*") if p.is_file())
        with patch.object(assemble, "MAX_TOTAL_BYTES", previous_size):
            code, stderr = self.run_assemble("--play-dist", str(self.play))
        self.assertEqual(code, 1)
        self.assertIn("exceeds limit", stderr)
        self.assertFalse((self.out / "play").exists())

    def test_play_dist_cannot_be_replaced_by_output(self):
        code, stderr = self.run_assemble("--play-dist", str(self.play), out=self.play)
        self.assertEqual(code, 1)
        self.assertIn("overlaps with play dist directory", stderr)
        self.assertTrue((self.play / "play.wasm.gz").is_file())


if __name__ == "__main__":
    unittest.main()
