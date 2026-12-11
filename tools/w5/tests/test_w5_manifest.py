"""Lag-one segment manifest publication and recovery, without running a trainer."""
import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import chains  # noqa: E402
from test_w5_chains import Node, jwrite  # noqa: E402
from test_w5_lag_main import lag_inputs  # noqa: E402
from test_w5_scratch import iteration  # noqa: E402


class LagManifest(unittest.TestCase):
    def test_exact_bytes_and_nonstandard_history(self):
        row = dict(updates=16, root='R\n"\\\u03bb', offset=1000000, config='C\t\U0001f600')
        man = {'header': {'segments': []}, 'segments': [], 'tail': '\n "segments": []'}
        for extra in (None, row, dict(row, offset=1000016), dict(row, updates=True),
                      dict(row, extension=[1]), {'offset': 1}):
            with self.subTest(extra=extra):
                man['segments'] = [row, extra] if extra else []
                expected = json.dumps(man, indent=1, sort_keys=True)
                self.assertEqual(chains.manifest_json(man), expected)
                self.assertEqual(json.dumps(man, indent=1, sort_keys=True), expected)

    def test_stopped_driver_recovers_lag_swap_before_admission(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'node'
            cdir = root / 'chains' / 'c1'
            native, manifest = cdir / 'seg-00000', cdir / 'chain.json'
            arm = dict(arm='C', recipe='C', c_wall_seconds=600, scratch_root=str(Path(tmp) / 'scratch'))
            target = chains.scratch_dir(arm, cdir, native)
            seg = dict(config=str(cdir / 'segments' / 'seg-00000.json'), offset=0, root=str(native), updates=16)
            chains.write(manifest, dict(segments=[seg], launched_unix=time.time()), encode=chains.manifest_json)
            original = manifest.read_bytes()
            for i in range(16):
                iteration(target, i, lag=True)
            (target / 'completion.json').write_bytes(b'{}')
            chains.reap(target)
            stage = cdir / '.seg-00000.persist'
            with mock.patch.object(chains, 'mounted', return_value=True), \
                    mock.patch.object(chains, 'unmount', side_effect=KeyboardInterrupt), \
                    mock.patch.object(chains, 'fsync_path') as sync:
                sync.side_effect = OSError('data sync failed')
                with self.assertRaisesRegex(OSError, 'data sync failed'):
                    chains.persist(arm, native, cdir)
                self.assertFalse((stage / chains.PERSIST_MARKER).exists())
                sync.side_effect = None
                with self.assertRaises(KeyboardInterrupt):
                    chains.persist(arm, native, cdir)
            self.assertFalse(chains.commit_log(cdir).exists())
            self.assertEqual(len(chains.read(stage / chains.PERSIST_MARKER)['kept']), 2)
            (root / 'STOP').touch()
            args = SimpleNamespace(chain='c1', ledger_source=None)
            with mock.patch.object(chains, 'mounted', return_value=False), \
                    mock.patch.object(chains, 'fsync_path') as sync, mock.patch.object(chains, 'guard_admit') as admit:
                for _ in range(2):
                    self.assertEqual(chains.drive_locked(args, arm, root, cdir, manifest), chains.EXIT_STOP)
                admit.assert_not_called()
                sync.assert_called_once_with(cdir)
            self.assertEqual(manifest.read_bytes(), original)
            self.assertFalse(stage.exists())
            chains.validate_scratch_stage(native)
            rows, unreadable = chains.read_commits(cdir)
            self.assertEqual(unreadable, 0)
            self.assertEqual([(r['how'], r['boundary']) for r in rows], [('scratch-swap', 16)])

    def test_failed_manifest_sync_then_stop_and_restart(self):
        with tempfile.TemporaryDirectory() as tmp:
            node = Node(tmp)
            inputs = lag_inputs(node, 'restart', 16, 600.0)
            _, plan = chains.make_plan(jwrite(node.t / 'inputs.json', inputs))
            arm = chains.load_arm(plan['arms']['C']['file']['path'])
            manifest = Path(plan['chains']['c1']['manifest'])
            ledger = node.ledger_source('c1')
            chains.write(manifest, dict(chains.read(manifest), launched_unix=time.time()))
            previous = manifest.read_bytes()
            config = manifest.parent / 'segments' / 'seg-00000.json'
            fsync = os.fsync

            def fail_manifest(fd):
                if config.exists():  # config fsync and replace already succeeded
                    raise OSError('manifest sync failed')
                fsync(fd)

            def resume():
                return chains.current_segment(arm, chains.read(manifest), manifest, ledger)

            with mock.patch.object(os, 'fsync', fail_manifest), self.assertRaisesRegex(OSError, 'manifest sync'):
                resume()
            original = config.read_bytes()
            self.assertEqual(manifest.read_bytes(), previous)
            node.guard()
            for stop in (node.root / 'STOP', manifest.parent / 'STOP'):
                stop.touch()
                with mock.patch.object(chains, 'guard_admit') as admit, mock.patch.object(chains, 'run_trainer') as run:
                    self.assertEqual(node.drive(plan, 'c1'), chains.EXIT_STOP)
                    admit.assert_not_called()
                    run.assert_not_called()
                self.assertEqual(manifest.read_bytes(), previous)
                stop.unlink()
            config.write_text('{}', encoding='utf-8')
            with self.assertRaisesRegex(chains.Stop, 'differs from the segment config'):
                resume()
            self.assertEqual(manifest.read_bytes(), previous)
            config.write_bytes(original)
            expected = json.loads(previous)
            native = manifest.parent / 'seg-00000'
            expected['segments'].append(dict(config=config.as_posix(), offset=0, root=native.as_posix(), updates=16))
            for _ in range(2):
                self.assertEqual(resume(), (0, config, native))
                self.assertEqual(manifest.read_bytes(), (json.dumps(expected, indent=1, sort_keys=True) + '\n').encode())


if __name__ == '__main__':
    unittest.main()
