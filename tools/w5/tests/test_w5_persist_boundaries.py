"""Scratch publication across driver exits. Real files and driver, simulated mount and sync barriers.

These tests check ordering and restart decisions on the surviving bytes, not Linux power-loss durability.
"""
import gzip
import hashlib
import json
import os
import shutil
import sys
import tempfile
import threading
import time
import unittest
from contextlib import contextmanager
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import chains  # noqa: E402


def digest(data):
    return hashlib.sha256(data).hexdigest()


def tree(root):
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob('*') if p.is_file()}


def segment(native, offset, count, target=None, before_last=None):
    """Four updates, or three and an in-flight fourth. Receipts name paths through the mount.

    Independently specify the exact records and two full states that must survive publication.
    """
    expected = {}

    def put(rel, data, keep=True):
        path = native / rel
        backing = (target or native) / rel
        backing.parent.mkdir(parents=True, exist_ok=True)
        backing.write_bytes(data)
        if target:
            path.parent.mkdir(parents=True, exist_ok=True)
            os.link(backing, path)
        if keep:
            expected[rel] = data
        return dict(path=path.as_posix(), sha256=digest(data))

    source = {}
    put('run.json', b'{"lag":1}')
    for i in range(4):
        if i == 3 and before_last:
            before_last()
        it = f'iterations/{i:06d}'
        attempt = f'{it}/attempt-000000'
        update = f'{attempt}/update'
        n = offset + i + 1
        put(f'{attempt}/collect/episode-0000.json', b'bulk', False)
        put(f'{attempt}/collect/collection.json', json.dumps([n]).encode(), i < count)
        keep = count - 2 <= i < count
        ck = put(f'{update}/checkpoint.json', f'checkpoint-{n}'.encode(), keep)
        state = put(f'{update}/s-train-state.bin', f'optimizer-{n}'.encode(), keep)
        doc = dict(after_state_sha256=digest(f'after-{n}'.encode()), s_learner=dict(state=state))
        pin = put(f'{update}/update.json', json.dumps(doc).encode(), i < count)
        if i < count:
            receipt = dict(update=pin, source=source, output_identity=dict(checkpoint_sha256=ck['sha256']),
                           collection_policy_lag_v1=dict(lag=1), chain_ledger=dict(usec=n * 100))
            put(f'{it}/complete.json', json.dumps(receipt).encode())
        source = dict(checkpoint=ck, s_learner=dict(initial=state))
    if count == 4:
        put('completion.json', b'{}')
    return expected


class PersistBoundaries(unittest.TestCase):
    @contextmanager
    def chain(self, *, count=4, syncfs=False, before_last=None):
        with tempfile.TemporaryDirectory() as name:
            self.root = Path(name) / 'root'
            self.cdir = self.root / 'chains' / 'c1'
            self.previous = self.cdir / 'seg-00000'
            self.native = self.cdir / 'seg-00001'
            self.stage = self.cdir / '.seg-00001.persist'
            self.marker = self.stage / chains.PERSIST_MARKER
            self.end = self.cdir / 'END.json'
            self.stop = (self.root if syncfs else self.cdir) / 'STOP'
            self.arm = dict(arm='C', recipe='C', c_wall_seconds=3600, segment_updates=4,
                            scratch_root=(Path(name) / 'scratch').as_posix())
            if syncfs:
                self.arm['persist_sync'] = 'syncfs'
            self.target = chains.scratch_dir(self.arm, self.cdir, self.native)
            self.path = self.cdir / 'chain.json'
            self.count = count
            self.before_last = before_last
            self.mounted = False
            segment(self.previous, 0, 4)
            self.old = tree(self.previous)
            man = dict(launched_unix=time.time(), seed_root='fixture',
                       segments=[dict(root=self.previous.as_posix(), offset=0, updates=4)])
            chains.write(self.path, man)
            chains.record_commit(self.cdir, man, 0, 'scratch')
            self.ledger = chains.commit_log(self.cdir)
            self.prefix = self.ledger.read_bytes()
            with mock.patch.object(chains, 'mounted', lambda path: self.mounted and Path(path) == self.native), \
                    mock.patch.object(chains, 'unmount', self.unmount), \
                    mock.patch.object(chains, 'scratch_link', self.mount), \
                    mock.patch.object(chains, 'syncfs_open', lambda path: os.open(os.devnull, os.O_RDONLY)), \
                    mock.patch.object(chains, 'syncfs_fd', return_value=None), \
                    mock.patch.object(chains, 'fsync_path', return_value=None), \
                    mock.patch.object(chains, 'guard_admit', side_effect=[(True, '', None)]), \
                    mock.patch.object(chains, 'arm_config', return_value={'collection_policy_lag_v1': 1}), \
                    mock.patch.object(chains, 'run_trainer', self.train):
                yield

    def mount(self, arm, cdir, native):
        self.assertEqual(native, self.native)
        self.native.mkdir()
        self.target.mkdir(parents=True)
        self.mounted = True

    def unmount(self, native):
        self.assertEqual(native, self.native)
        if self.mounted:
            # Drop only the mounted view. Leave the destination absent so rename works on Windows too.
            shutil.rmtree(native)
            self.mounted = False

    def train(self, arm, path, deadline, logs):
        self.expected = segment(self.native, 4, self.count, self.target, self.before_last)
        return (0, False) if self.count == 4 else (-1, True)

    def drive(self):
        args = SimpleNamespace(chain='c1', ledger_source=None)
        return chains.drive_locked(args, self.arm, self.root, self.cdir, self.path)

    def interrupt_swap(self):
        def crash(native):
            self.unmount(native)
            raise InterruptedError('before rename')

        with mock.patch.object(chains, 'unmount', crash), self.assertRaisesRegex(InterruptedError, 'rename'):
            self.drive()
        self.unchanged()
        self.assertTrue(self.marker.exists())

    def unchanged(self):
        self.assertEqual(tree(self.previous), self.old)
        self.assertEqual(self.ledger.read_bytes(), self.prefix)
        self.assertEqual(chains.committed_through(self.cdir), 4)
        self.assertFalse(self.end.exists())

    def published(self, torn=0):
        boundary = 4 + self.count
        self.assertFalse(self.mounted)
        self.assertFalse(self.stage.exists())
        self.assertEqual(tree(self.previous), self.old)
        self.assertTrue(self.ledger.read_bytes().startswith(self.prefix))
        rows, bad = chains.read_commits(self.cdir)
        self.assertEqual(bad, torn)
        commits = [r for r in rows if r['event'] == 'commit']
        self.assertEqual([(r['segment'], r['boundary']) for r in commits], [(0, 4), (1, boundary)])
        self.assertEqual(commits[-1]['state'], digest(f'after-{boundary}'.encode()))
        self.assertEqual(commits[-1]['cut'], self.count < 4)
        self.assertEqual(chains.committed_through(self.cdir), boundary)
        actual = tree(self.native)
        marker = json.loads(actual.pop(chains.PERSIST_MARKER))
        self.assertEqual(marker['kept'], {p: digest(data) for p, data in self.expected.items()
                                          if p.endswith(('checkpoint.json', '.bin'))})
        self.assertNotIn('run.json', actual)
        actual['run.json'] = gzip.decompress(actual.pop('run.json.gz'))
        self.assertEqual(actual, self.expected)
        carry = chains.next_carry(self.native)
        self.assertEqual(carry['checkpoint']['sha256'], digest(f'checkpoint-{boundary - 1}'.encode()))
        self.assertEqual(carry['s_learner']['initial']['sha256'], digest(f'optimizer-{boundary - 1}'.encode()))
        if self.count < 4:
            end = chains.read(self.end)
            self.assertEqual((end['reason'], end['last_valid_boundary'], end['ledger_usec']),
                             ('c-wall', boundary, boundary * 100))
        else:
            self.assertFalse(self.end.exists())

    def restart(self, torn=0):
        self.stop.touch()
        for _ in range(2):
            self.assertEqual(self.drive(), chains.EXIT_STOP if self.count == 4 else 0)
            self.assertTrue(self.stop.exists())
            self.published(torn)

    def test_stop_with_three_receipts_while_trainer_is_still_running(self):
        # Give the real reaper a tick with a stable prefix. Publication must account for the fourth
        # receipt and rotation of the two kept states, even if earlier immutable files were pre-copied.
        ready = threading.Event()
        tick = chains.Reaper.tick

        def observe(reaper):
            n = tick(reaper)
            if reaper.completed == 3:
                ready.set()
            return n

        def hold():
            self.assertTrue(ready.wait(5), 'no reaper tick with three receipts')
            self.unchanged()
            self.assertFalse(self.marker.exists())
            self.stop.touch()

        with self.chain(before_last=hold, syncfs=True), mock.patch.object(chains, 'REAP_EVERY', 0.005), \
                mock.patch.object(chains.Reaper, 'tick', observe):
            self.assertEqual(self.drive(), chains.EXIT_STOP)
            self.published()
            self.restart()

    def test_interrupted_training_with_an_unmarked_partial_copy(self):
        def interrupt():
            # Surviving pre-copy bytes: one immutable receipt, then an interrupted write.
            rel = Path('iterations/000000/complete.json')
            (self.stage / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(self.native / rel, self.stage / rel)
            (self.stage / 'run.json.gz').write_bytes(b'partial')
            raise InterruptedError('trainer interrupted')

        with self.chain(before_last=interrupt):
            with self.assertRaisesRegex(InterruptedError, 'trainer interrupted'):
                self.drive()
            self.stop.touch()
            for _ in range(2):
                self.assertEqual(self.drive(), chains.EXIT_STOP)
                self.unchanged()
                self.assertFalse(self.mounted)
                self.assertEqual(tree(self.native), {})
            self.assertFalse(self.stage.exists())

    def test_unmarked_copy_cannot_advance_after_scratch_loss(self):
        for point in ('file', 'directory', 'syncfs'):
            with self.subTest(point=point), self.chain(syncfs=point == 'syncfs'):
                def fail(path):
                    path = Path(path)
                    if point != 'syncfs' and self.stage in path.parents and path.is_file() == (point == 'file'):
                        raise OSError('data sync')

                error = OSError('data sync') if point == 'syncfs' else AssertionError('unexpected syncfs')
                with mock.patch.object(chains, 'fsync_path', fail), \
                        mock.patch.object(chains, 'syncfs_fd', side_effect=error), \
                        self.assertRaisesRegex(OSError, 'data sync'):
                    self.drive()
                self.unchanged()
                self.assertTrue(self.mounted)
                self.assertFalse(self.marker.exists())
                self.unmount(self.native)
                shutil.rmtree(self.target)
                self.stop.touch()
                for _ in range(2):
                    self.assertEqual(self.drive(), chains.EXIT_STOP)
                    self.unchanged()
                    self.assertFalse(self.stage.exists())
                    self.assertEqual(tree(self.native), {})

    def test_marker_failure_retries_completed_mount_before_stop(self):
        for point in ('marker', 'directory'):
            with self.subTest(point=point), self.chain():
                def fail(path):
                    if self.marker.exists() and path == (self.marker if point == 'marker' else self.stage):
                        raise OSError('marker sync')

                with mock.patch.object(chains, 'fsync_path', fail), self.assertRaisesRegex(OSError, 'marker sync'):
                    self.drive()
                self.unchanged()
                self.assertTrue(self.mounted)
                self.restart()

    def test_stop_during_publication_finishes_only_this_segment(self):
        for syncfs in (False, True):
            with self.subTest(syncfs=syncfs), self.chain(syncfs=syncfs):
                def stop(path):
                    if path == self.marker:
                        self.unchanged()
                        self.stop.touch()

                with mock.patch.object(chains, 'fsync_path', stop):
                    self.assertEqual(self.drive(), chains.EXIT_STOP)
                self.assertTrue(self.stop.exists())
                self.published()
                self.restart()

    def test_crash_after_unmount_then_failed_recovery_parent_sync(self):
        for count in (3, 4):
            with self.subTest(count=count), self.chain(count=count, syncfs=True):
                self.interrupt_swap()
                self.stop.touch()

                def fail(path):
                    if path == self.cdir:
                        raise OSError('parent sync')

                with mock.patch.object(chains, 'fsync_path', fail), self.assertRaisesRegex(OSError, 'parent sync'):
                    self.drive()
                self.unchanged()
                self.assertTrue((self.native / chains.PERSIST_MARKER).exists())
                with mock.patch.object(chains, 'fsync_path') as sync:
                    self.restart()
                    sync.assert_any_call(self.cdir)

    def interrupt_mounted_cut(self):
        with mock.patch.object(chains, 'unmount', side_effect=InterruptedError('still mounted')), \
                self.assertRaisesRegex(InterruptedError, 'still mounted'):
            self.drive()
        self.unchanged()
        self.assertTrue(self.mounted)
        self.assertTrue(self.marker.exists())
        self.stop.touch()

    def test_marked_wall_cut_before_unmount_settles_once_under_stop(self):
        for syncfs in (False, True):
            with self.subTest(syncfs=syncfs), self.chain(count=3, syncfs=syncfs):
                self.interrupt_mounted_cut()
                events = []

                def unmount(native):
                    events.append('unmount')
                    self.unmount(native)

                with mock.patch.object(chains, 'fsync_path', events.append), \
                        mock.patch.object(chains, 'unmount', unmount):
                    self.restart()
                self.assertEqual(events, [self.marker, self.stage, 'unmount', self.cdir])
                self.assertFalse(self.target.exists())
                self.assertEqual(chains.read_commits(self.cdir)[0][-1]['how'], 'scratch-swap')

    def test_marked_wall_cut_retries_marker_barriers_before_unmount(self):
        for point in ('marker', 'directory'):
            with self.subTest(point=point), self.chain(count=3):
                def fail(path):
                    if self.marker.exists() and path == (self.marker if point == 'marker' else self.stage):
                        raise OSError('marker sync')

                with mock.patch.object(chains, 'fsync_path', fail):
                    for _ in range(2):
                        with self.assertRaisesRegex(OSError, 'marker sync'):
                            self.drive()
                        self.stop.touch()
                        self.unchanged()
                        self.assertTrue(self.mounted)
                        self.assertTrue(self.marker.exists())
                self.restart()

    def test_stale_marked_wall_cut_preserves_both_copies(self):
        for mismatch in ('receipt', 'prefix', 'completion'):
            with self.subTest(mismatch=mismatch), self.chain(count=3):
                self.interrupt_mounted_cut()
                if mismatch == 'receipt':
                    path = self.native / 'iterations/000000/complete.json'
                    path.write_bytes(path.read_bytes() + b' ')
                elif mismatch == 'prefix':
                    (self.native / 'iterations/000003/complete.json').write_bytes(b'{}')
                else:
                    (self.stage / 'completion.json').write_bytes(b'{}')
                before = tree(self.native), tree(self.stage)
                with self.assertRaisesRegex(chains.Stop, 'mounted wall cut'):
                    self.drive()
                self.unchanged()
                self.assertTrue(self.mounted)
                self.assertEqual((tree(self.native), tree(self.stage)), before)

    def test_empty_mounted_cut_ends_at_previous_commit(self):
        with self.chain(count=0):
            self.interrupt_mounted_cut()
            for _ in range(2):
                self.assertEqual(self.drive(), 0)
                self.assertTrue(self.stop.exists())
                self.assertFalse(self.mounted)
                self.assertFalse(self.stage.exists())
                self.assertEqual(self.ledger.read_bytes(), self.prefix)
                self.assertEqual(tree(self.previous), self.old)
                self.assertEqual(chains.read(self.end)['last_valid_boundary'], 4)

    def test_corrupt_lag_predecessor_blocks_recovery_on_either_side_of_swap(self):
        for point in ('mounted', 'unmounted', 'renamed'):
            with self.subTest(point=point), self.chain(count=3):
                if point == 'mounted':
                    self.interrupt_mounted_cut()
                else:
                    self.interrupt_swap()
                if point == 'renamed':
                    self.stage.rename(self.native)
                root = self.native if point == 'renamed' else self.stage
                state = root / 'iterations/000001/attempt-000000/update/s-train-state.bin'
                original = state.read_bytes()
                state.write_bytes(b'x' * len(original))
                self.stop.touch()
                with self.assertRaises(chains.Stop):
                    self.drive()
                self.unchanged()
                self.assertEqual(self.mounted, point == 'mounted')
                self.assertEqual(state.read_bytes(), b'x' * len(original))
                state.write_bytes(original)
                self.restart()

    def test_commit_append_interrupted_before_torn_or_after_synced_row(self):
        for count in (3, 4):
            for point in ('before', 'torn', 'after'):
                with self.subTest(count=count, point=point), self.chain(count=count):
                    append = chains.append_synced
                    synced = False

                    def sync(path):
                        nonlocal synced
                        if path == self.cdir and (self.native / chains.PERSIST_MARKER).exists():
                            self.unchanged()
                            synced = True

                    def interrupt(path, row):
                        self.assertEqual(row['event'], 'commit')
                        self.assertTrue(synced, 'commit attempted before sync of the renamed segment parent')
                        self.assertTrue((self.native / chains.PERSIST_MARKER).exists())
                        self.unchanged()
                        if point == 'torn':
                            with path.open('ab') as f:
                                f.write(b'{"event":"commit","segment":')
                        elif point == 'after':
                            append(path, row)
                        raise InterruptedError('commit append')

                    with mock.patch.object(chains, 'fsync_path', sync), \
                            mock.patch.object(chains, 'append_synced', interrupt), \
                            self.assertRaisesRegex(InterruptedError, 'commit append'):
                        self.drive()
                    self.assertFalse(self.end.exists())
                    self.assertEqual(chains.committed_through(self.cdir), 4 + count if point == 'after' else 4)
                    self.restart(torn=int(point == 'torn'))


if __name__ == '__main__':
    unittest.main()
