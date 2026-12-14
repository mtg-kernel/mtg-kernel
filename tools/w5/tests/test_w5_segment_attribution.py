"""Synthetic driver and index fixtures. No subprocess, mount, or Linux syncfs."""
import itertools
import json
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import chains  # noqa: E402
from segment_attribution import analyze, observe  # noqa: E402
from test_w5_chains import FAKE, Node, base_doc, jwrite  # noqa: E402
from test_w5_scratch import iteration  # noqa: E402


def receipts():
    return [dict(segment=s, iteration=i, boundary=16 * s + i + 1, instance=0,
                 after_state_sha256=f'{16 * s + i + 1:064x}',
                 unix_seconds=1000 + s * 10 + i * 0.5, ledger_usec=10**9 * i)
            for s in range(2) for i in range(16)]


class ReceiptGaps(unittest.TestCase):
    def test_one_update_in_the_gap_and_no_inferred_driver_time(self):
        row, = analyze(receipts())
        self.assertIsNone(row['driver'])
        seconds = row['receipt_unix_seconds']
        self.assertEqual(seconds, dict(gap=2.5, mean_intra=0.5, estimated_excess=2.0))

    def test_saved_timers_require_matching_commit_and_do_not_add_to_the_gap(self):
        commit = dict(segment=0, boundary=16, instance=0, state=f'{16:064x}', event='commit',
                      offset=0, updates=16, cut=False, how='scratch', unix=1008, persist_seconds=0.4)
        housekeeping = dict(segment=0, event='housekeeping', unix=1008.5, seconds=0.25)
        row, = analyze(receipts(), durable=[commit, housekeeping])
        self.assertIsNone(row['driver'])
        self.assertEqual(row['durable']['persist_seconds'], 0.4)
        self.assertEqual(row['durable']['housekeeping_seconds'], 0.25)
        self.assertEqual(row['receipt_unix_seconds']['gap'], 2.5)
        for other in (dict(commit, unix=1000), dict(commit, state='wrong'), dict(commit, cut=True),
                      dict(commit, how='scratch-late'), dict(commit, trainer_attempts=[{}, {}])):
            self.assertIsNone(analyze(receipts(), durable=[other, housekeeping])[0]['durable'])
        self.assertIsNone(analyze(receipts(), durable=[commit, dict(housekeeping, unix=1011)])[0]['durable'])
        conflict = dict(commit, commit_unix=1008.25)
        self.assertIsNone(analyze(receipts(), [conflict], durable=[commit])[0]['driver'])

    def test_discontinuous_and_unmatched_samples(self):
        for change in (dict(segment=3), dict(boundary=32), dict(instance=1), dict(unix_seconds=0),
                       dict(unix_seconds=None), dict(unix_seconds=float('nan'))):
            rows = receipts()
            rows[16].update(change)
            self.assertEqual(analyze(rows), [])
        self.assertEqual(analyze(receipts()[:-1]), [])
        wrong = dict(segment=0, boundary=16, instance=1)
        self.assertIsNone(analyze(receipts(), [wrong])[0]['driver'])
        with self.assertRaisesRegex(ValueError, 'ambiguous'):
            analyze(receipts(), [wrong, wrong])


class ScratchHandoff(unittest.TestCase):
    """Two lag-one segments through drive_locked. Only injected ticks are timed."""
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        node = Node(tmp.name)
        self.root = node.root
        self.cdir = chains.chain_dir(self.root, 'c1')
        self.args = SimpleNamespace(chain='c1', ledger_source=node.ledger_source('c1'))
        self.manifest = jwrite(self.cdir / 'chain.json',
                               dict(launched_unix=1000, seed_root='fixture', guards=True, segments=[]))
        jwrite(node.base, dict(base_doc(), collection_policy_lag_v1=1))
        self.arm = dict(arm='C', recipe='C', segment_updates=16, c_wall_seconds=600, x=None, workers=1,
                        scratch_root=str(node.t / 'shm'), trainer=chains.pin(FAKE),
                        base=chains.pin(node.base), parent=chains.pin(node.b512))
        self.ticks = 0
        self.mounts = set()
        self.guard(1)

        def patch(obj, name, value):
            p = mock.patch.object(obj, name, value)
            p.start()
            self.addCleanup(p.stop)

        patch(chains, 'time', SimpleNamespace(time=lambda: 1008, time_ns=itertools.count().__next__,
                                              sleep=lambda poll: self.guard(2)))
        patch(chains, 'mounted', lambda path: Path(path) in self.mounts)
        patch(chains, 'unmount', self.unmount)
        patch(chains.subprocess, 'run', self.mount)
        patch(chains.subprocess, 'Popen', self.launch)
        patch(threading, 'Thread', lambda **kw: SimpleNamespace(start=lambda: None, join=lambda: self.add(50)))
        patch(os, 'fsync', lambda fd: self.add(1000))
        patch(chains, 'fsync_path', lambda path: self.add(10))
        patch(chains, 'syncfs_open', lambda path: os.open(os.devnull, os.O_RDONLY))
        self.syncfs = mock.Mock(side_effect=lambda fd, path: self.add(500))
        patch(chains, 'syncfs_fd', self.syncfs)

    def guard(self, ceiling):
        self.add(100)
        jwrite(self.root / 'GUARD.json', dict(unix=1000, ok=True, ceilings={'c1': ceiling}))

    def add(self, ticks):
        self.ticks += ticks

    def clock(self):
        self.add(1)
        return self.ticks

    def mount(self, argv, check):
        self.assertEqual(argv[1], '--bind')
        target, native = map(Path, argv[2:])
        self.mounts.add(native)
        # The driver sees the completion on the mount. The copy reads the
        # backing directory. Only the two retained iterations need pins.
        for i in range(14):
            jwrite(target / 'iterations' / f'{i:06d}' / 'complete.json', {})
        for i in (14, 15):
            iteration(target, i, lag=True)
        last = target / 'iterations' / '000015' / 'complete.json'
        update = Path(chains.read(last)['update']['path'])
        boundary = 16 if native.name == 'seg-00000' else 32
        jwrite(update, dict(after_state_sha256=f'{boundary:064x}'))
        jwrite(last, dict(chains.read(last), source={}, update=chains.pin(update)))
        for path in (native / 'completion.json', target / 'completion.json', target / 'run.json'):
            jwrite(path, {})
        if native.name == 'seg-00001':
            (self.root / 'STOP').touch()

    def unmount(self, native):
        self.mounts.remove(native)
        (native / 'completion.json').unlink()
        native.rmdir()  # Windows cannot rename over the empty mount point.

    def launch(self, *args, **kwargs):
        self.add(200)

        def wait(timeout):
            self.add(10**7)  # Arbitrary overlapping trainer/reaper work.
            return 0
        return SimpleNamespace(wait=wait)

    def drive(self, follower=None):
        return chains.drive_locked(self.args, self.arm, self.root, self.cdir, self.manifest, follower)

    def check_pair(self, follower=None):
        with observe(chains, clock=self.clock) as windows:
            self.assertEqual(self.drive(follower), chains.EXIT_STOP)
        self.assertIsNone(sys.gettrace())
        row, = windows
        self.assertEqual(row['wall_ns'], sum(row['phase_ns'].values()))
        self.assertLess(row['wall_ns'], 10**7)
        self.assertEqual((row['segment'], row['boundary']), (0, 16))
        durable, bad = chains.read_commits(self.cdir)
        self.assertEqual(bad, 0)
        self.assertEqual([r['boundary'] for r in durable if r['event'] == 'commit'], [16, 32])
        pair, = analyze(receipts(), windows, durable=durable)
        self.assertEqual(pair['driver'], row)
        self.assertEqual(pair['durable']['persist_seconds'], durable[0]['persist_seconds'])
        self.assertEqual(pair['durable']['housekeeping_seconds'], durable[1]['seconds'])
        for other in (dict(row, state='wrong'), dict(row, commit_unix=999)):
            self.assertIsNone(analyze(receipts(), [other])[0]['driver'])
        self.assertNotIn('phase_ns', json.dumps(durable))
        phases = row['phase_ns']
        self.assertEqual(phases['reaper_join'], 51)
        self.assertEqual(phases['guard_wait'], 101)
        # Both nested writes sync once. Neither charge leaks into config.
        self.assertEqual(phases['config_write'], 1001)
        self.assertEqual(phases['manifest_write'], 1001)
        self.assertLess(phases['config'], 1000)
        for name in ('marker_sync', 'stage_sync', 'parent_sync'):
            self.assertEqual(phases[name], 11)
        for name in ('tree_check', 'segment_check', 'admission', 'stop_checks', 'settle', 'enumerate',
                     'metadata', 'copy', 'gzip', 'pins', 'final_reap', 'marker_write', 'index_lock',
                     'unmount', 'swap', 'commit', 'config_gzip', 'housekeeping', 'config', 'config_write',
                     'manifest_write', 'config_check', 'mount', 'launch', 'residual'):
            self.assertGreater(phases[name], 0, name)
        return phases

    def test_per_file_sync_and_launch(self):
        phases = self.check_pair()
        self.assertGreater(phases['launch'], 200)
        self.assertGreater(phases['file_sync'], 10)
        self.assertGreater(phases['directory_sync'], 10)
        self.assertNotIn('syncfs', phases)
        self.syncfs.assert_not_called()

    def test_syncfs_and_follow_handoff(self):
        self.arm['persist_sync'] = 'syncfs'
        follower = chains.Follower(self.arm, self.cdir, self.cdir)
        follower.proc = SimpleNamespace(poll=lambda: None)
        follower.spool, follower.pid, follower.runs = self.cdir / 'spool', 1, 1
        for index in range(3):
            jwrite(follower.spool / chains.follow_done_name(index), {})
        phases = self.check_pair(follower)
        self.assertGreater(phases['follow_hand'], 0)
        self.assertEqual(phases['syncfs'], 501)
        self.assertNotIn('file_sync', phases)
        self.assertNotIn('directory_sync', phases)
        self.assertEqual(self.syncfs.call_count, 2)

    def test_second_sync_error_propagates_and_does_not_publish_a_pair(self):
        self.arm['persist_sync'] = 'syncfs'
        failure = OSError('synthetic writeback failure')
        self.syncfs.side_effect = [None, failure]
        with self.assertRaises(OSError) as caught, observe(chains, clock=self.clock) as windows:
            self.drive()
        self.assertIs(caught.exception, failure)
        self.assertIsNone(sys.gettrace())
        self.assertEqual(windows, [])
        self.assertEqual(chains.committed_through(self.cdir), 16)
        self.assertFalse((self.cdir / '.seg-00001.persist' / chains.PERSIST_MARKER).exists())


if __name__ == '__main__':
    unittest.main()
