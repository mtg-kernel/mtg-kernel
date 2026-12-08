"""Scratch segments (chains.py): reaping, persisting and resetting, with the bind mount simulated; and the counting
fixture of scratch_bench.py (mtg-kernel#601)."""
import errno
import gzip
import hashlib
import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import chains  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import scratch_bench  # noqa: E402


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return hashlib.sha256(data).hexdigest()


def iteration(seg, i, done=True, s_state=False, lag=False):
    it = seg / 'iterations' / f'{i:06d}'
    att = it / 'attempt-000000'
    for j in range(3):
        write(att / 'collect' / f'episode-{j:04d}.json', b'traj' * 100)
    write(att / 'collect' / 'collection.json', b'{}')
    digest = write(att / 'update' / 'checkpoint.json', f'ckpt-{i}'.encode() * 50)
    update = att / 'update' / 'update.json'
    update_hash = write(update, b'{}' if not s_state else json.dumps(
        {'s_learner': {'state': {'path': (att / 'update' / 's-train-state.bin').as_posix(),
                                 'sha256': write(att / 'update' / 's-train-state.bin', f'S{i}'.encode() * 9)}}}).encode())
    if done:
        receipt = {'update': {'path': update.as_posix(), 'sha256': update_hash},
                   'output_identity': {'checkpoint_sha256': digest}}
        if lag:  # mtg-kernel collection_policy_lag_v1: the batch was played on the state before the update's input
            receipt['collection_policy_lag_v1'] = {'lag': 1, 'behaviour': None, 'behaviour_state_sha256': 'b'}
        write(it / 'complete.json', json.dumps(receipt).encode())


@unittest.skipUnless(sys.platform.startswith('linux'), 'scratch segments are Linux only (rename onto an empty directory)')
class Scratch(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.cdir = base / 'root' / 'chains' / 'c1'
        self.native = self.cdir / 'seg-00000'
        self.arm = {'scratch_root': (base / 'shm').as_posix()}
        self.target = chains.scratch_dir(self.arm, self.cdir, self.native)
        self.mounts = set()
        # The simulated mount: the native path reads the target while "mounted".
        patches = [mock.patch.object(chains, 'mounted', lambda p: Path(p) in self.mounts),
                   mock.patch.object(chains, 'unmount', self.fake_unmount)]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        self.addCleanup(self.tmp.cleanup)

    def fake_unmount(self, native):
        self.mounts.discard(Path(native))
        Path(native).mkdir(parents=True, exist_ok=True)

    def test_reap_keeps_the_newest_completed_iteration(self):
        for i in range(3):
            iteration(self.target, i)
        iteration(self.target, 3, done=False)
        n = chains.reap(self.target)
        self.assertEqual(n, 2 * 4)  # three episodes and a checkpoint for iterations 0 and 1
        for i in (0, 1):
            att = self.target / 'iterations' / f'{i:06d}' / 'attempt-000000'
            self.assertFalse(list(att.rglob('episode-*')))
            self.assertFalse((att / 'update' / 'checkpoint.json').exists())
            self.assertTrue((att / 'update' / 'update.json').exists())
        for i in (2, 3):
            att = self.target / 'iterations' / f'{i:06d}' / 'attempt-000000'
            self.assertTrue((att / 'update' / 'checkpoint.json').exists())
            self.assertEqual(len(list(att.rglob('episode-*'))), 3)

    def test_persist_copies_records_and_the_newest_checkpoint(self):
        for i in range(3):
            iteration(self.target, i)
        iteration(self.target, 3, done=False)  # a wall cut
        write(self.target / 'run.json', b'{"run": 1}')
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        chains.persist(self.arm, self.native, self.cdir)
        self.assertFalse(self.target.exists())
        self.assertFalse(chains.mounted(self.native))
        self.assertTrue((self.native / 'run.json.gz').exists())
        self.assertFalse((self.native / 'run.json').exists())
        files = sorted(p.relative_to(self.native).as_posix() for p in self.native.rglob('*') if p.is_file())
        self.assertNotIn('iterations/000003/attempt-000000/update/update.json', files)  # unfinished iteration
        self.assertEqual([f for f in files if f.endswith('checkpoint.json')],
                         ['iterations/000002/attempt-000000/update/checkpoint.json'])
        self.assertFalse([f for f in files if 'episode-' in f])
        for i in range(3):
            self.assertIn(f'iterations/{i:06d}/complete.json', files)
        self.assertFalse((self.cdir / '.seg-00000.persist').exists())

    def test_under_the_lag_reap_and_persist_keep_the_behaviour_predecessor(self):
        """collection_policy_lag_v1: the running update plays its batch on the second newest state, and the next
        segment carries it, so reaping and persisting keep its full state (not its trajectories)."""
        for i in range(3):
            iteration(self.target, i, lag=True)
        iteration(self.target, 3, done=False, lag=True)
        n = chains.reap(self.target)
        self.assertEqual(n, 4 + 3)  # iteration 0's episodes and checkpoint, iteration 1's episodes

        def att(root, i):
            return root / 'iterations' / f'{i:06d}' / 'attempt-000000'
        self.assertFalse((att(self.target, 0) / 'update' / 'checkpoint.json').exists())
        self.assertTrue((att(self.target, 1) / 'update' / 'checkpoint.json').exists())
        self.assertFalse(list(att(self.target, 1).rglob('episode-*')))
        self.assertTrue((att(self.target, 2) / 'update' / 'checkpoint.json').exists())
        write(self.target / 'run.json', b'{"run": 1}')
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        chains.persist(self.arm, self.native, self.cdir)
        files = sorted(p.relative_to(self.native).as_posix() for p in self.native.rglob('*') if p.is_file())
        self.assertEqual([f for f in files if f.endswith('checkpoint.json')],
                         ['iterations/000001/attempt-000000/update/checkpoint.json',
                          'iterations/000002/attempt-000000/update/checkpoint.json'])
        self.assertFalse([f for f in files if 'episode-' in f])

    def test_persist_refuses_a_checkpoint_that_differs_from_its_pin(self):
        iteration(self.target, 0)
        (self.target / 'iterations' / '000000' / 'attempt-000000' / 'update' / 'checkpoint.json').write_bytes(b'x')
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        with self.assertRaises(chains.Stop):
            chains.persist(self.arm, self.native, self.cdir)
        self.assertTrue(chains.mounted(self.native))  # nothing swapped

    def test_settle_finishes_a_swap_and_resets_an_unfinished_segment(self):
        root = self.cdir.parent.parent
        seg1 = self.cdir / 'seg-00001'
        iteration(self.target, 0)
        write(self.target / 'completion.json', b'{}')
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        chains.persist(self.arm, self.native, self.cdir)
        tmp = self.cdir / '.seg-00000.persist'
        self.native.rename(tmp)
        self.native.mkdir()  # the empty directory an unmount leaves
        iteration(chains.scratch_dir(self.arm, self.cdir, seg1), 0)
        seg1.mkdir(parents=True)
        self.mounts.add(seg1)
        man = {'segments': [{'root': p.as_posix(), 'offset': i, 'updates': 1}
                            for i, p in enumerate((self.native, seg1))]}
        with mock.patch.object(chains, 'log'):
            chains.scratch_settle(self.arm, root, self.cdir, man)
        self.assertTrue((self.native / 'completion.json').exists())
        self.assertFalse(tmp.exists())
        self.assertFalse(chains.mounted(seg1))
        self.assertFalse(chains.scratch_dir(self.arm, self.cdir, seg1).exists())

    def test_persist_keeps_the_newest_s_container(self):
        for i in range(3):
            iteration(self.target, i, s_state=True)
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        chains.persist(self.arm, self.native, self.cdir)
        bins = sorted(p.relative_to(self.native).as_posix() for p in self.native.rglob('*.bin'))
        self.assertEqual(bins, ['iterations/000002/attempt-000000/update/s-train-state.bin'])

    def test_settle_discards_an_unmarked_staging_copy(self):
        root = self.cdir.parent.parent
        tmp = self.cdir / '.seg-00000.persist'
        write(tmp / 'completion.json', b'{}')  # a copy cut before its marker
        self.native.mkdir(parents=True)
        man = {'segments': [{'root': self.native.as_posix()}]}
        with mock.patch.object(chains, 'log'):
            chains.scratch_settle(self.arm, root, self.cdir, man)
        self.assertFalse(tmp.exists())
        self.assertFalse((self.native / 'completion.json').exists())

    def test_persist_writes_its_marker(self):
        iteration(self.target, 0)
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        chains.persist(self.arm, self.native, self.cdir)
        self.assertTrue((self.native / chains.PERSIST_MARKER).exists())

    def test_read_config_reads_the_gzip_form(self):
        import retention
        cfg = self.cdir / 'segments' / 'seg-00000.json'
        write(cfg, b'{"iterations": [1]}')
        chains.compress_config(cfg)
        self.assertEqual(retention.read_config(cfg), {'iterations': [1]})

    def test_settle_ends_a_persisted_wall_cut(self):
        root = self.cdir.parent.parent
        for i in range(2):
            iteration(self.target, i)
        iteration(self.target, 2, done=False)
        self.native.mkdir(parents=True)
        self.mounts.add(self.native)
        chains.persist(self.arm, self.native, self.cdir)  # the cut was persisted; the driver stopped before END
        man = {'segments': [{'root': self.native.as_posix(), 'offset': 0, 'updates': 256}]}
        arm = dict(self.arm, arm='C')
        with mock.patch.object(chains, 'log'):
            chains.scratch_settle(arm, root, self.cdir, man)
        end = json.loads((self.cdir / 'END.json').read_text())
        self.assertEqual((end['reason'], end['last_valid_boundary']), ('c-wall', 2))
        self.assertTrue((self.native / 'iterations' / '000001' / 'complete.json').exists())

    def test_latest_persisted_skips_a_mounted_segment(self):
        seg0, seg1 = self.cdir / 'seg-00000', self.cdir / 'seg-00001'
        iteration(seg0, 0)
        iteration(seg1, 0)
        self.mounts.add(seg1)
        man = {'segments': [{'root': seg0.as_posix(), 'offset': 0}, {'root': seg1.as_posix(), 'offset': 1}]}
        self.assertEqual(chains.latest(man)[0], 2)
        self.assertEqual(chains.latest(man, persisted=True)[0], 1)

    def test_compress_config(self):
        cfg = self.cdir / 'segments' / 'seg-00000.json'
        write(cfg, b'{"iterations": []}' * 100)
        chains.compress_config(cfg)
        self.assertFalse(cfg.exists())
        import gzip
        self.assertEqual(gzip.open(cfg.with_name('seg-00000.json.gz')).read(), b'{"iterations": []}' * 100)

    def test_plan_accepts_scratch_only_for_c_in_stage_0(self):
        src = Path(chains.__file__).read_text(encoding='utf-8')
        self.assertIn("recipe == 'C' and a != 'F' and stage == '0'", src)


def main_persist(ch, arm, native, cdir):
    """chains.persist as it stood on main before `persist_sync` (verbatim but for the module prefix): the reference
    that persist without the arm key must equal call for call and byte for byte."""
    native = Path(native)
    ch.require(ch.mounted(native), f'{native} is not a mounted scratch segment')
    target = ch.scratch_dir(arm, cdir, native)
    its = target / 'iterations'
    done = sorted(p for p in its.iterdir() if (p / 'complete.json').exists()) if its.exists() else []
    keep = ch.scratch_kept_pins(done[-1] if done else None)
    if arm.get('mull_monitor'):  # before reap and the copy: the newest iteration's trajectories are dropped unread
        monitor = ch.monitor_module()
        monitor.record_all(target, monitor.opening_log_path(target))
    ch.reap(native)
    tmp = Path(cdir) / f'.{native.name}.persist'
    shutil.rmtree(tmp, ignore_errors=True)
    copied, files = 0, []
    for f in sorted(target.rglob('*')):
        if not f.is_file() or f.is_symlink():
            continue
        rel = f.relative_to(target)
        if ch.scratch_bulk(f) and f not in keep:
            continue
        if rel.parts[:1] == ('iterations',) and len(rel.parts) > 1 and not (target / 'iterations' / rel.parts[1] /
                                                                           'complete.json').exists():
            continue  # an unfinished iteration (a wall cut): its records are not a boundary
        dst = tmp / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        if f.name in ch.SCRATCH_GZIP:
            dst = dst.with_name(dst.name + '.gz')
            with open(f, 'rb') as src, gzip.open(dst, 'wb', compresslevel=1) as out:
                shutil.copyfileobj(src, out)
        else:
            shutil.copy2(f, dst)
        ch.fsync_path(dst)
        copied += dst.stat().st_size
        files.append(dst.relative_to(tmp).as_posix())
    for f, digest in keep.items():
        dst = tmp / f.relative_to(target)
        ch.require(dst.exists() and ch.sha(dst) == digest, f'{dst} is missing or differs from its pin')
    tmp.mkdir(parents=True, exist_ok=True)
    dirs = {tmp} | {q for q in tmp.rglob('*') if q.is_dir()}
    for d in sorted(dirs, key=lambda q: -len(q.parts)):  # every directory entry is durable before the marker
        ch.fsync_path(d)
    marker = tmp / ch.PERSIST_MARKER
    marker.write_text(json.dumps({'files': len(files), 'bytes': copied,
                                  'kept': {f.relative_to(target).as_posix(): d for f, d in keep.items()}}) + '\n')
    ch.fsync_path(marker)
    ch.fsync_path(tmp)
    with ch.retention.index_lock(Path(cdir) / 'chain.json'):  # supervise's index scans wait out the swap
        ch.unmount(native)
        os.rename(tmp, native)  # replaces the empty segment directory left by the unmount
        ch.fsync_path(native.parent)
    shutil.rmtree(target, ignore_errors=True)
    return copied


@unittest.skipUnless(sys.platform.startswith('linux'), 'scratch segments are Linux only (rename onto an empty directory)')
class PersistSync(unittest.TestCase):
    """The arm key `persist_sync`: absent, persist makes exactly main's calls and bytes; `"syncfs"` replaces the
    per-file and per-directory fsyncs with one syncfs of the root's filesystem after the last copy and before the
    marker, and the copy, marker and swap are otherwise the same."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.mounts = set()
        self.events = []  # (twin, call, path relative to the twin's directory)
        self.opened, self.synced, self.at_open, self.sync_error = [], [], None, None
        self.real_open, self.real_sync = chains.syncfs_open, chains.syncfs_fd
        patches = [mock.patch.object(chains, 'mounted', lambda p: Path(p) in self.mounts),
                   mock.patch.object(chains, 'unmount', self.fake_unmount),
                   mock.patch.object(chains, 'fsync_path', self.recorder('fsync', chains.fsync_path)),
                   mock.patch.object(chains, 'syncfs_open', self.opener),
                   mock.patch.object(chains, 'syncfs_fd', self.syncer)]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)

    def fake_unmount(self, native):
        self.mounts.discard(Path(native))
        Path(native).mkdir(parents=True, exist_ok=True)

    def recorder(self, call, real):
        def record(path):
            rel = Path(path).relative_to(self.base)
            kind = 'dir' if Path(path).is_dir() else 'file'
            self.events.append((rel.parts[0], call, kind, Path(*rel.parts[1:]).as_posix()))
            return real(path)
        return record

    def opener(self, path):
        """chains.syncfs_open, recorded: what the staging directory held when the descriptor was opened."""
        rel = Path(path).relative_to(self.base)
        self.events.append((rel.parts[0], 'syncfs-open', 'dir', Path(*rel.parts[1:]).as_posix()))
        staging = Path(path) / '.seg-00000.persist'
        self.at_open = sorted(p.relative_to(staging).as_posix() for p in staging.rglob('*')) \
            if staging.exists() else None
        self.opened.append(self.real_open(path))
        return self.opened[-1]

    def syncer(self, fd, what):
        """chains.syncfs_fd, recorded: the descriptor it syncs and the staging copy at that moment."""
        rel = Path(what).relative_to(self.base)
        self.events.append((rel.parts[0], 'syncfs', 'dir', Path(*rel.parts[1:]).as_posix()))
        self.synced.append(fd)
        os.fstat(fd)  # still open
        self.at_syncfs = self.tree(Path(what) / '.seg-00000.persist', gz_raw=True)
        if self.sync_error is not None:
            raise self.sync_error
        return self.real_sync(fd, what)

    def twin(self, name, s_state=False, lag=False, cut=True):
        cdir = self.base / name / 'root' / 'chains' / 'c1'
        native = cdir / 'seg-00000'
        write(cdir / '.seg-00000.persist' / 'stale.json', b'{}')  # a staging copy cut before its marker
        arm = {'scratch_root': (self.base / name / 'shm').as_posix()}
        target = chains.scratch_dir(arm, cdir, native)
        for i in range(4):
            iteration(target, i, s_state=s_state, lag=lag)
        if cut:
            iteration(target, 4, done=False, s_state=s_state, lag=lag)  # a wall cut
        write(target / 'run.json', b'{"run": 1}' * 20)
        write(target / 'iterations' / '000000' / 'attempt-000000' / 'update-command.json', b'{"cmd": 0}' * 20)
        native.mkdir(parents=True)
        self.mounts.add(native)
        return arm, native, cdir

    def tree(self, root, gz_raw=False):
        """Relative path to content (a .gz file by its decompressed bytes: its header holds a time), with the twin's
        own directory in the records (receipts name absolute paths) replaced by a placeholder."""
        out = {}
        twin = (self.base / Path(root).relative_to(self.base).parts[0]).as_posix().encode()
        for p in sorted(Path(root).rglob('*')):
            if p.is_file():
                data = p.read_bytes()
                data = data if gz_raw or p.suffix != '.gz' else gzip.decompress(data)
                out[p.relative_to(root).as_posix()] = data.replace(twin, b'<twin>')
        return out

    def calls(self, name):
        """The twin's sync calls in order. persist fsyncs its directories deepest first, and directories of one
        depth in the order of a set (which differs between twins), so each run of directory fsyncs is compared
        sorted by depth, then path, after checking that it runs deepest first."""
        out, run = [], []
        for twin, call, kind, path in self.events + [(name, None, None, None)]:
            if twin != name:
                continue
            if call == 'fsync' and kind == 'dir':
                run.append((call, path))
                continue
            if run:
                depths = [-len(p.split('/')) for _, p in run]
                self.assertEqual(depths, sorted(depths))
                out += sorted(run, key=lambda c: (-len(c[1].split('/')), c[1]))
                run = []
            if call is not None:
                out.append((call, path))
        return out

    def persisted(self, name, persist, arm_extra=None, **kwargs):
        """Builds the twin `name`, persists it with `persist`, and returns (bytes returned, sync calls, tree, marker
        bytes, tree at the syncfs); the twin is then removed, so the next twin of that name has the same paths (the
        receipts pin documents that name them)."""
        self.events, self.at_syncfs = [], None
        arm, native, cdir = self.twin(name, **kwargs)
        n = persist(dict(arm, **(arm_extra or {})), native, cdir)
        out = (n, self.calls(name), self.tree(native), (native / chains.PERSIST_MARKER).read_bytes(), self.at_syncfs,
               self.tree(native, gz_raw=True))
        shutil.rmtree(self.base / name)
        self.mounts.clear()
        return out

    def test_absent_is_mains_persist_call_for_call_and_byte_for_byte(self):
        for case, kwargs in (('plain', {}), ('s', {'s_state': True}), ('whole', {'cut': False})):
            with self.subTest(case):
                old = self.persisted(case, lambda *a: main_persist(chains, *a), **kwargs)
                new = self.persisted(case, chains.persist, **kwargs)
                self.assertTrue(old[1])
                self.assertNotIn('syncfs', [call for call, _ in new[1]])
                self.assertEqual(new[:4], old[:4])  # bytes returned, calls in order, tree, marker

    def test_syncfs_replaces_the_data_fsyncs_before_the_marker(self):
        for case, kwargs in (('plain', {}), ('s', {'s_state': True}), ('lag', {'lag': True})):
            with self.subTest(case):
                ref = self.persisted(case, chains.persist, **kwargs)
                fs = self.persisted(case, chains.persist, {'persist_sync': 'syncfs'}, **kwargs)
                self.assertEqual(fs[0], ref[0])
                tmp = 'root/chains/c1/.seg-00000.persist'
                # A descriptor on the chain directory first, one syncfs on it, then the marker and its directory
                # entry, then the swap's parent: nothing else.
                self.assertEqual(fs[1], [('syncfs-open', 'root/chains/c1'), ('syncfs', 'root/chains/c1'),
                                         ('fsync', f'{tmp}/{chains.PERSIST_MARKER}'), ('fsync', tmp),
                                         ('fsync', 'root/chains/c1')])
                # The reference fsyncs the same marker, directory entry and parent last, after its data fsyncs.
                self.assertEqual(ref[1][-3:], fs[1][2:])
                self.assertGreater(len(ref[1]), 3)
                # At the syncfs every copied file is in place with its final bytes, and the marker is not.
                self.assertEqual(fs[4], {k: v for k, v in fs[5].items() if k != chains.PERSIST_MARKER})
                self.assertNotIn(chains.PERSIST_MARKER, fs[4])
                self.assertEqual(fs[2:4], ref[2:4])  # the same tree and marker

    def test_the_syncfs_descriptor_is_opened_before_the_first_staging_write(self):
        """Linux reports a writeback error only to descriptors opened before it: the descriptor syncfs uses is
        opened before persist touches the staging directory (the stale copy is still there, nothing copied yet),
        stays open through the copy, is the one synced, and is closed afterwards."""
        closed = []
        real_close = os.close

        def closing(fd):
            if fd in self.opened:
                closed.append((fd, list(self.synced)))  # with what had been synced when it was closed
            return real_close(fd)
        with mock.patch.object(os, 'close', side_effect=closing):
            self.persisted('order', chains.persist, {'persist_sync': 'syncfs'})
        self.assertEqual(self.at_open, ['stale.json'])  # before the stale copy's removal and the first copy
        self.assertEqual(len(self.opened), 1)
        self.assertEqual(self.synced, self.opened)
        # The first close of that number is this descriptor's (no other file can hold it while it is open), and it
        # comes after its syncfs; later closes of the same number are later files (fsync_path's).
        self.assertEqual(closed[0], (self.opened[0], self.opened))
        self.assertIn('iterations/000003/complete.json', self.at_syncfs)  # the copy was complete at the syncfs
        self.assertNotIn('stale.json', self.at_syncfs)

    def test_a_failed_syncfs_writes_no_marker_and_keeps_the_scratch_segment(self):
        self.sync_error = OSError(errno.EIO, 'injected writeback error')
        arm, native, cdir = self.twin('eio')
        target = chains.scratch_dir(arm, cdir, native)
        with mock.patch.object(os, 'close', wraps=os.close) as close:
            with self.assertRaises(OSError) as raised:
                chains.persist(dict(arm, persist_sync='syncfs'), native, cdir)
        self.assertEqual(raised.exception.errno, errno.EIO)
        self.assertIn(mock.call(self.opened[0]), close.call_args_list)  # closed on the error path too
        staging = cdir / '.seg-00000.persist'
        self.assertFalse((staging / chains.PERSIST_MARKER).exists())  # scratch_settle discards an unmarked copy
        self.assertIn(native, self.mounts)  # not unmounted, not swapped
        self.assertFalse(any(native.iterdir()))
        self.assertTrue((target / 'iterations' / '000003' / 'complete.json').exists())  # the scratch segment stays
        self.assertNotIn('fsync', [call for _, call, _, _ in self.events])  # no marker fsync, no swap

    def test_syncfs_calls_libc(self):
        (self.base / 'fs').mkdir()
        fd = self.real_open(self.base / 'fs')
        try:
            self.real_sync(fd, self.base / 'fs')  # the real call
        finally:
            os.close(fd)
        with self.assertRaises(FileNotFoundError):
            self.real_open(self.base / 'fs' / 'absent')


class ReaperCursor(unittest.TestCase):
    """mtg-kernel#601 milestone 2: the reaper thread's completion cursor (chains.Reaper) deletes what the full scan
    (chains.reap) deletes, keeps what it keeps, and starts again from the first iteration in a new process."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)

    @staticmethod
    def files(seg):
        return sorted(p.relative_to(seg).as_posix() for p in seg.rglob('*') if p.is_file())

    @staticmethod
    def bulk(seg, i):
        return sorted(p.relative_to(seg).as_posix() for p in (seg / 'iterations' / f'{i:06d}').rglob('*')
                      if p.is_file() and chains.scratch_bulk(p))

    def test_ticks_delete_what_the_full_scan_deletes(self):
        """Seeded schedules of starts, completions (several between ticks at times) and ticks: one tree is reaped by
        chains.reap on every tick, its twin by one Reaper."""
        rng = random.Random(601)
        for trial in range(12):
            full, cur = self.base / f'full{trial}', self.base / f'cursor{trial}'
            reaper, started, completed = chains.Reaper(cur), 0, 0
            for step in range(48):
                op = rng.choice(('start', 'complete', 'complete', 'tick', 'tick', 'tick'))
                if op == 'start' and started == completed:  # the next iteration is in flight
                    for seg in (full, cur):
                        iteration(seg, started, done=False, s_state=started % 3 == 0)
                    started += 1
                elif op == 'complete':  # the in-flight iteration, or a new one, completes
                    for seg in (full, cur):
                        iteration(seg, completed, s_state=completed % 3 == 0)
                    completed += 1
                    started = completed
                elif op == 'tick':
                    self.assertEqual(reaper.tick(), chains.reap(full), (trial, step))
                    self.assertEqual(self.files(cur), self.files(full), (trial, step))
            self.assertEqual(reaper.tick(), chains.reap(full))
            self.assertEqual(self.files(cur), self.files(full))
            self.assertEqual(chains.reap(cur), 0)  # persist's full pass finds nothing the ticks left

    def test_under_the_lag_ticks_delete_what_the_full_scan_deletes(self):
        """collection_policy_lag_v1: the same seeded schedules as above, every receipt naming the lag; the cursor
        keeps the second newest completed iteration's full state while it is the behaviour, as reap does."""
        rng = random.Random(1113)
        for trial in range(12):
            full, cur = self.base / f'lfull{trial}', self.base / f'lcursor{trial}'
            reaper, started, completed = chains.Reaper(cur, lag=True), 0, 0
            for step in range(48):
                op = rng.choice(('start', 'complete', 'complete', 'tick', 'tick', 'tick'))
                if op == 'start' and started == completed:
                    for seg in (full, cur):
                        iteration(seg, started, done=False, s_state=started % 3 == 0, lag=True)
                    started += 1
                elif op == 'complete':
                    for seg in (full, cur):
                        iteration(seg, completed, s_state=completed % 3 == 0, lag=True)
                    completed += 1
                    started = completed
                elif op == 'tick':
                    self.assertEqual(reaper.tick(), chains.reap(full), (trial, step))
                    self.assertEqual(self.files(cur), self.files(full), (trial, step))
                    if completed >= 2:  # the behaviour predecessor's full state is on disk
                        held = cur / 'iterations' / f'{completed - 2:06d}' / 'attempt-000000' / 'update'
                        self.assertTrue((held / 'checkpoint.json').exists(), (trial, step))
            self.assertEqual(reaper.tick(), chains.reap(full))
            self.assertEqual(self.files(cur), self.files(full))
            self.assertEqual(chains.reap(cur), 0)

    def test_under_the_lag_the_held_state_goes_after_the_next_completion(self):
        seg = self.base / 'seg'
        for i in range(3):
            iteration(seg, i, s_state=True, lag=True)
        iteration(seg, 3, done=False, s_state=True, lag=True)
        reaper = chains.Reaper(seg, lag=True)
        # Iteration 0 whole (three trajectories, checkpoint, S container); iteration 1 its trajectories only.
        self.assertEqual(reaper.tick(), 5 + 3)
        self.assertEqual(reaper.held, 1)
        self.assertEqual(sorted(Path(p).name for p in self.bulk(seg, 1)), ['checkpoint.json', 's-train-state.bin'])
        self.assertEqual(reaper.tick(), 0)
        iteration(seg, 3, s_state=True, lag=True)
        self.assertEqual(reaper.tick(), 2 + 3)  # iteration 1's held state, then iteration 2's trajectories
        self.assertEqual((reaper.held, self.bulk(seg, 1)), (2, []))
        self.assertEqual(len(self.bulk(seg, 3)), 5)
        # Without the lag nothing is held.
        plain = self.base / 'plain'
        for i in range(3):
            iteration(plain, i)
        self.assertEqual(chains.Reaper(plain).tick(), 2 * 4)

    def test_newest_in_flight_and_records_are_kept(self):
        seg = self.base / 'seg'
        for i in range(4):
            iteration(seg, i, s_state=True)
        iteration(seg, 4, done=False, s_state=True)
        reaper = chains.Reaper(seg)
        self.assertEqual(reaper.tick(), 3 * 5)  # three trajectories, a checkpoint and an S container each, 0 to 2
        for i in range(3):
            self.assertEqual(self.bulk(seg, i), [])
            it = seg / 'iterations' / f'{i:06d}'
            for rel in ('complete.json', 'attempt-000000/update/update.json', 'attempt-000000/collect/collection.json'):
                self.assertTrue((it / rel).is_file(), (i, rel))
        for i in (3, 4):  # the newest completed iteration (the next update's source) and the one in flight
            self.assertEqual(len(self.bulk(seg, i)), 5, i)
        self.assertEqual(reaper.tick(), 0)

    def test_a_new_process_rescans_the_completed_prefix(self):
        """A driver start or a resumed trainer gets a new Reaper. Its first tick, here in a new process, reaps every
        completed iteration but the newest, whatever an earlier process left."""
        seg, twin = self.base / 'seg', self.base / 'twin'
        for i in range(3):
            iteration(seg, i)
        self.assertEqual(chains.Reaper(seg).tick(), 2 * 4)  # iterations 0 and 1
        for i in range(3, 6):  # that process then stopped ticking: three more completions, one in flight
            iteration(seg, i)
        iteration(seg, 6, done=False)
        write(seg / 'iterations' / '000001' / 'attempt-000000' / 'collect' / 'episode-0001.json', b'left' * 100)
        shutil.copytree(seg, twin)
        code = 'import sys; sys.path.insert(0, sys.argv[1]); import chains; print(chains.Reaper(sys.argv[2]).tick())'
        r = subprocess.run([sys.executable, '-c', code, str(Path(chains.__file__).resolve().parent), str(seg)],
                           capture_output=True, text=True, check=True)
        self.assertEqual(int(r.stdout), 1 + 3 * 4)  # the left trajectory, then iterations 2 to 4
        self.assertEqual(chains.reap(twin), 1 + 3 * 4)
        self.assertEqual(self.files(seg), self.files(twin))
        self.assertEqual((len(self.bulk(seg, 5)), len(self.bulk(seg, 6))), (4, 4))

    def test_a_failed_deletion_is_raised_and_not_skipped(self):
        """An unlink error reaches the caller (the reaper thread) and leaves the cursor before that iteration, so a
        later tick, or persist's full pass, deletes the rest."""
        seg = self.base / 'seg'
        for i in range(3):
            iteration(seg, i)
        iteration(seg, 3, done=False)
        reaper = chains.Reaper(seg)
        bad = seg / 'iterations' / '000001' / 'attempt-000000' / 'update' / 'checkpoint.json'
        unlink = os.unlink

        def failing(path, *args, **kwargs):
            if Path(path) == bad:
                raise PermissionError(13, 'injected', str(path))
            return unlink(path, *args, **kwargs)
        with mock.patch.object(os, 'unlink', failing), self.assertRaises(PermissionError):
            reaper.tick()
        self.assertEqual((reaper.reaped, self.bulk(seg, 0)), (1, []))
        self.assertTrue(bad.exists())
        left = len(self.bulk(seg, 1))
        self.assertEqual(reaper.tick(), left)
        self.assertEqual((reaper.reaped, self.bulk(seg, 1), len(self.bulk(seg, 2))), (2, [], 4))

    def test_a_gap_in_the_prefix_stops_the_cursor(self):
        """The trainer refuses a prefix with a gap. Were one there, the cursor would stop at it and keep the
        iteration before it: it reaps less than the full scan, never more."""
        cur, full = self.base / 'cursor', self.base / 'full'
        for seg in (cur, full):
            for i in (0, 1, 3):
                iteration(seg, i)
            iteration(seg, 2, done=False)
        self.assertEqual(chains.Reaper(cur).tick(), 4)  # iteration 0 only
        self.assertEqual(chains.reap(full), 2 * 4)  # iterations 0 and 1: 3 counts as the newest
        self.assertLess(set(self.files(full)), set(self.files(cur)))
        self.assertEqual(len(self.bulk(cur, 1)), 4)

    def test_run_reaped_ticks_one_reaper_beside_the_trainer(self):
        """Each completion releases the iteration before it while the trainer runs; run_reaped returns the number
        of files its ticks deleted."""
        seg = self.base / 'seg'

        def trainer(arm, config_path, deadline, logs):
            for i in range(5):
                iteration(seg, i)
                until = time.monotonic() + 60
                while i and self.bulk(seg, i - 1) and time.monotonic() < until:  # the reaper releases i - 1
                    time.sleep(0.005)
            return 0, False
        with mock.patch.object(chains, 'run_trainer', trainer), mock.patch.object(chains, 'REAP_EVERY', 0.005):
            code, killed, reaped = chains.run_reaped({}, self.base / 'config.json', None, self.base, seg)
        self.assertEqual((code, killed, reaped), (0, False, 4 * 4))
        self.assertEqual([self.bulk(seg, i) for i in range(4)], [[]] * 4)
        self.assertEqual(len(self.bulk(seg, 4)), 4)


@unittest.skipUnless(sys.platform.startswith('linux'), 'scratch segments are Linux only (rename onto an empty directory)')
class ScratchWork(unittest.TestCase):
    """mtg-kernel#601: the counting fixture behind scratch_bench.py, which ticks the tree's own reaper."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.profile = scratch_bench.PROFILES['small']

    def segment(self, name, n):
        sim = scratch_bench.MountSim(chains)
        sim.__enter__()
        self.addCleanup(sim.__exit__)
        seg = scratch_bench.Segment(chains, self.base / name / 'work', self.base / name / 'shm', self.profile, 7)
        seg.build(n, sim)
        return seg

    def test_fixture_is_deterministic_and_location_free(self):
        def tree(seg):
            return {p.relative_to(seg.target).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
                    for p in seg.target.rglob('*') if p.is_file()}
        a, b = self.segment('a', 3), self.segment('b', 3)
        self.assertEqual(tree(a), tree(b))
        self.assertEqual(a.fixture_digest(), b.fixture_digest())
        self.assertEqual(len([f for f in tree(a) if f.endswith('checkpoint.json')]), 1)  # the newest; others reaped

    def test_ticks_delete_exactly_the_reaped_bulk_and_persist_keeps_every_member(self):
        out = scratch_bench.run_segment(chains, 4, self.profile, 7, self.base / 'shm', self.base / 'work', True)
        bulk = self.profile['episodes'] + 1  # trajectories and the checkpoint
        prod, idle = out['reap']['productive'], out['reap']['idle']
        self.assertEqual(prod['deleted'], [0, bulk, bulk, bulk])
        self.assertEqual(idle['deleted'], [0] * 4)
        self.assertEqual(prod['unlink'], prod['deleted'])  # the counter sees every deletion
        self.assertEqual(prod['new'][0], 0)  # the first tick has nothing to reap
        self.assertTrue(out['persist']['identical'])
        self.assertEqual(out['persist']['logical_digest'], out['persist']['fixture_digest'])
        self.assertEqual(out['persist']['returned_bytes'], out['persist']['physical_bytes'])
        self.assertLess(out['compress_config']['out_bytes'], out['compress_config']['in_bytes'])

    def test_counts_are_deterministic(self):
        runs = [scratch_bench.run_segment(chains, 3, self.profile, 7, self.base / f'shm{k}', self.base / f'work{k}',
                                          True) for k in range(2)]
        self.assertEqual(runs[0]['reap'], runs[1]['reap'])
        for scenario, field in scratch_bench.DETERMINISTIC:
            self.assertEqual(runs[0][scenario][field], runs[1][scenario][field], (scenario, field))

    def test_reaper_ticks_do_not_grow_with_reaped_history(self):
        """Milestone 2: no tick visits an already-reaped iteration, so each idle tick makes the same operations, and
        so does each productive tick after the first."""
        out = scratch_bench.run_segment(chains, 6, self.profile, 7, self.base / 'shm', self.base / 'work', True)
        self.assertEqual(out['reaper'], 'Reaper.tick')
        prod, idle = out['reap']['productive'], out['reap']['idle']
        self.assertEqual((prod['reaped'], idle['reaped']), ([0] * 6, [0] * 6))
        ops = {kind: [sum(rows[k][i] for k in scratch_bench.REAP_OPS) for i in range(6)]
               for kind, rows in (('productive', prod), ('idle', idle))}
        self.assertEqual(len(set(ops['idle'])), 1, ops)
        self.assertEqual(len(set(ops['productive'][1:])), 1, ops)

    def test_persist_durability_operations_in_order(self):
        """Every staged member and staging directory is fsynced before the marker, the marker before the swap, the
        swap and the parent fsync under the index lock: milestones 3 and 4 must keep these boundaries."""
        seg = self.segment('p', 3)
        with scratch_bench.Ops(full=True, classify=scratch_bench.persist_classifier(seg), events=True) as ops:
            chains.persist(seg.arm, seg.native, seg.cdir)
        ev = ops.events
        at = {k: [i for i, (op, cat, _) in enumerate(ev) if (cat, op) == k] for k in {(c, o) for o, c, _ in ev}}
        tmp = str(seg.tmp)
        staged = {p for op, cat, p in ev if (cat, op) == ('staging', 'fsync_file')}
        members = {os.path.join(tmp, os.path.relpath(p, seg.native)) for p in map(str, seg.native.rglob('*'))
                   if Path(p).is_file() and not p.endswith(chains.PERSIST_MARKER)}
        self.assertEqual(staged, members)
        synced_dirs = {p for op, cat, p in ev if (cat, op) == ('staging', 'fsync_dir')}
        dirs = {tmp} | {os.path.join(tmp, os.path.relpath(p, seg.native)) for p in map(str, seg.native.rglob('*'))
                        if Path(p).is_dir()}
        self.assertEqual(synced_dirs, dirs)
        marker_write = at[('marker', 'open')][0]
        self.assertGreater(marker_write, max(at[('staging', 'fsync_file')] + at[('staging', 'fsync_dir')][:-1]))
        self.assertGreater(at[('marker', 'fsync_file')][0], marker_write)
        lock, rename = at[('lock', 'flock')][0], at[('staging', 'rename')][0]
        parent, unlock = at[('chain_dir', 'fsync_dir')][0], at[('lock', 'funlock')][0]
        self.assertTrue(at[('marker', 'fsync_file')][0] < at[('staging', 'fsync_dir')][-1] < lock)  # staging root
        self.assertTrue(lock < rename < parent < unlock, (lock, rename, parent, unlock))

    def test_settle_cases_reach_their_states(self):
        out = scratch_bench.run_settle(chains, 3, self.profile, 7, self.base / 'shm', self.base / 'work', False)
        state = {case: out[case]['outcome'] for case in out}
        for case in ('steady', 'swap_finish', 'late_persist'):
            self.assertEqual(state[case], {'segment_persisted': True, 'mounted': False, 'scratch_left': False}, case)
        self.assertEqual(state['reset'], {'segment_persisted': False, 'mounted': False, 'scratch_left': False})

    def test_settle_setup_keeps_two_bulk_iterations_and_one_case_at_a_time(self):
        scratch, work = self.base / 'shm', self.base / 'work'
        live_iterations = peak_bytes = 0
        put = scratch_bench.Segment.put

        def observe(segment, *args, **kwargs):
            nonlocal live_iterations, peak_bytes
            result = put(segment, *args, **kwargs)
            live_iterations = max(live_iterations, len(segment.bulk))
            for parent in (scratch, work):
                if parent.exists():
                    self.assertLessEqual(len(list(parent.iterdir())), 1)
            peak_bytes = max(peak_bytes, sum(
                path.stat().st_size for parent in (scratch, work) for path in parent.rglob('*')
                if path.is_file() and not path.is_symlink()))
            return result

        with mock.patch.object(scratch_bench.Segment, 'put', observe):
            scratch_bench.run_settle(chains, 8, self.profile, 7, scratch, work, False)
        self.assertEqual(live_iterations, 2)
        self.assertLessEqual(peak_bytes, scratch_bench.fixture_bytes(self.profile, 8, settle=True, seed=7))
        self.assertEqual(list(scratch.iterdir()), [])
        self.assertEqual(list(work.iterdir()), [])

    def test_schedule_runs_each_size_a_b_b_a(self):
        order = scratch_bench.schedule([16, 64], ['A', 'B'], 2)
        for n in (16, 64):
            self.assertEqual([v for r, m, v in order if m == n], ['A', 'B', 'B', 'A'])
        self.assertEqual([m for r, m, v in order], [16, 16, 64, 64, 64, 64, 16, 16])

    def test_paired_verdict_needs_a_difference_beyond_each_arm_range(self):
        def receipt(a, b):
            samples = [{'variant': v, 'n': 2, 'round': r, 'reap': {'productive': {'wall_ns': [x]},
                                                                   'idle': {'wall_ns': [0]}},
                        'persist': {'wall_ns': x}} for v, xs in (('A', a), ('B', b)) for r, x in enumerate(xs)]
            return {'sizes': [2], 'rounds': len(a), 'samples': samples}
        same = scratch_bench.paired(receipt([100, 120], [110, 105]), 'A', 'B')['by_size']['2']['persist_ns']
        self.assertEqual(same['verdict'], 'inconclusive')
        fast = scratch_bench.paired(receipt([100, 104], [50, 52]), 'A', 'B')['by_size']['2']['persist_ns']
        self.assertEqual(fast['verdict'], 'b_faster')
        one = scratch_bench.paired(receipt([100], [50]), 'A', 'B')['by_size']['2']['persist_ns']
        self.assertEqual(one['verdict'], 'inconclusive')

    def test_bench_writes_a_complete_receipt(self):
        out = self.base / 'receipt.json'
        rc = scratch_bench.main(['--out', str(out), '--sizes', '2', '--rounds', '2', '--scratch-dir', self.tmp.name,
                                 '--work-dir', self.tmp.name, '--max-wall-seconds', '120', '--quiet'])
        self.assertEqual(rc, 0)
        r = json.loads(out.read_text())
        self.assertEqual((r['schema'], r['complete'], r['sizes']), (scratch_bench.SCHEMA, True, [2]))
        self.assertTrue(r['counts']['A']['2']['deterministic'])
        self.assertEqual([row['status'] for row in r['attempts']], ['complete'] * 4)
        self.assertTrue(r['summary']['A']['2']['counts']['persist_identical'])
        self.assertEqual([s['round'] for s in r['samples']], [0, 1])
        self.assertEqual([len(s['reap']['idle']['wall_us']) for s in r['samples']], [2, 2])  # every tick kept
        self.assertEqual(r['counts']['A']['2']['reap']['productive']['totals']['deleted'],
                         self.profile['episodes'] + 1)
        self.assertEqual(r['variants']['A']['files']['chains.py'], hashlib.sha256(
            Path(chains.__file__).read_bytes()).hexdigest())
        self.assertEqual(sorted(p.name for p in self.base.iterdir()), ['receipt.json'])  # workers clean up

    def test_bench_retains_completed_count_and_cleans_partial_worker_on_failure(self):
        original_run = subprocess.run
        for status in ('timed_out', 'failed'):
            with self.subTest(status=status):
                root = self.base / status
                root.mkdir()
                out = root / 'receipt.json'
                starts = []

                def fail_second(command, *args, **kwargs):
                    if len(command) < 3 or command[2] != scratch_bench.WORKER:
                        return original_run(command, *args, **kwargs)
                    payload = json.loads(command[3])
                    paths = [Path(payload[k]) for k in ('scratch', 'work')]
                    starts.append(paths)
                    self.assertTrue(all(path.parent == root for path in paths))
                    if len(starts) == 1:
                        return original_run(command, *args, **kwargs)
                    for path in paths:
                        (path / 'partial-fixture').write_text('owned sample', encoding='utf-8')
                    if status == 'timed_out':
                        raise subprocess.TimeoutExpired(
                            command, kwargs['timeout'], output=b'partial stdout', stderr=b'fault stderr')
                    raise subprocess.CalledProcessError(
                        7, command, output='partial stdout', stderr='fault stderr')

                with mock.patch.object(scratch_bench.subprocess, 'run', side_effect=fail_second):
                    rc = scratch_bench.main([
                        '--out', str(out), '--sizes', '2', '--rounds', '2',
                        '--scratch-dir', str(root), '--work-dir', str(root),
                        '--max-wall-seconds', '120', '--quiet',
                    ])
                self.assertEqual(rc, 3)
                receipt = json.loads(out.read_text(encoding='utf-8'))
                self.assertFalse(receipt['complete'])
                self.assertIsNone(receipt['counts']['A']['2']['deterministic'])
                self.assertTrue(receipt['counts']['A']['2']['persist']['identical'])
                self.assertEqual([row['status'] for row in receipt['attempts']], ['complete', status])
                failure = receipt['attempts'][1]
                self.assertEqual((failure['variant'], failure['n'], failure['repeat']), ('A', 2, 1))
                self.assertEqual(failure['stdout_tail'], 'partial stdout')
                self.assertEqual(failure['stderr_tail'], 'fault stderr')
                if status == 'failed':
                    self.assertEqual(failure['exit'], 7)
                else:
                    self.assertGreater(failure['timeout_seconds'], 0)
                self.assertEqual(sorted(path.name for path in root.iterdir()), ['receipt.json'])


class ScratchBenchSupervisor(unittest.TestCase):
    def test_parent_removes_only_owned_worker_paths_after_timeout(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            unrelated = root / 'keep'
            unrelated.write_text('outside the worker', encoding='utf-8')

            def interrupted(command, **kwargs):
                payload = json.loads(command[3])
                paths = [Path(payload[key]) for key in ('scratch', 'work')]
                self.assertNotEqual(*paths)
                for path in paths:
                    self.assertEqual(path.parent, root)
                    (path / 'partial').write_text('unfinished fixture', encoding='utf-8')
                raise subprocess.TimeoutExpired(command, kwargs['timeout'])

            with mock.patch.object(scratch_bench.subprocess, 'run', side_effect=interrupted):
                with self.assertRaises(subprocess.TimeoutExpired):
                    scratch_bench.spawn({'scratch': name, 'work': name}, timeout=0.1)
            self.assertEqual(list(root.iterdir()), [unrelated])
            self.assertEqual(unrelated.read_text(encoding='utf-8'), 'outside the worker')


class ScratchStagePinRecovery(unittest.TestCase):
    """Check real stage creation and restart with the bind mount and stage fsync simulated."""

    def scratch_candidate(self, base, with_updates=True, complete=True):
        root = base / 'root'
        cdir = root / 'chains' / 'c1'
        previous, native = (cdir / f'seg-{i:05d}' for i in range(2))
        arm = {'arm': 'C', 'scratch_root': (base / 'scratch').as_posix()}
        man = {'segments': [{'root': p.as_posix(), 'offset': i, 'updates': 1}
                            for i, p in enumerate((previous, native))]}

        iteration(previous, 0, s_state=True)
        write(previous / 'completion.json', b'{}')
        chains.record_commit(cdir, man, 0, 'scratch')
        retained = {p: p.read_bytes() for p in previous.rglob('*') if p.is_file()}
        retained[chains.commit_log(cdir)] = chains.commit_log(cdir).read_bytes()

        target = chains.scratch_dir(arm, cdir, native)
        write(target / 'run.json', b'{}')
        if with_updates:
            iteration(target, 0, s_state=True)
            if complete:
                write(target / 'completion.json', b'{}')
        return (arm, root, cdir, man), native, target, retained

    def interrupted_swap(self, base, with_updates=True, complete=True):
        args, native, _, retained = self.scratch_candidate(base, with_updates, complete)
        arm, _, cdir, _ = args
        with mock.patch.object(chains, 'mounted', return_value=True), \
                mock.patch.object(chains, 'unmount', side_effect=KeyboardInterrupt('before swap')), \
                mock.patch.object(chains, 'fsync_path'):
            with self.assertRaises(KeyboardInterrupt):
                chains.persist(arm, native, cdir)
        stage = cdir / f'.{native.name}.persist'
        self.assertTrue((stage / chains.PERSIST_MARKER).is_file())
        return args, native, stage, retained

    def settle(self, args):
        with mock.patch.object(chains, 'mounted', return_value=False), \
                mock.patch.object(chains, 'fsync_path'), mock.patch.object(chains, 'log'):
            chains.scratch_settle(*args)

    def test_corrupted_stage_keeps_previous_durable_boundary_and_failed_bytes(self):
        for name, omit_pin in (('checkpoint.json', False), ('s-train-state.bin', False),
                               ('s-train-state.bin', True)):
            with self.subTest(name=name, omit_pin=omit_pin), tempfile.TemporaryDirectory() as directory:
                args, native, stage, retained = self.interrupted_swap(Path(directory))
                marker = stage / chains.PERSIST_MARKER
                manifest = chains.read(marker)
                rel = next(p for p in manifest['kept'] if Path(p).name == name)
                corrupt = stage / rel
                original = corrupt.read_bytes()
                broken = bytes([original[0] ^ 1]) + original[1:]
                corrupt.write_bytes(broken)  # same length, so count/size checks cannot substitute for a pin
                if omit_pin:
                    del manifest['kept'][rel]
                    marker.write_text(json.dumps(manifest), encoding='utf-8')
                expected_stage = {p: p.read_bytes() for p in stage.rglob('*') if p.is_file()}
                error = None
                try:
                    self.settle(args)
                except chains.Stop as exc:
                    error = str(exc)
                for p, expected in retained.items():
                    self.assertEqual(p.read_bytes(), expected, 'corrupted stage advanced durable state')
                self.assertFalse(native.exists(), 'corrupted stage was promoted')
                self.assertIsNotNone(error, 'corrupted stage was not refused')
                self.assertIn('kept pins' if omit_pin else 'differs from its pin', error)
                self.assertEqual({p: p.read_bytes() for p in stage.rglob('*') if p.is_file()}, expected_stage)

    def test_corrupted_fresh_update_cannot_hide_the_s_pin(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, target, retained = self.scratch_candidate(Path(directory))
            arm, _, cdir, _ = args
            update = target / 'iterations' / '000000' / 'attempt-000000' / 'update' / 'update.json'
            doc = chains.read(update)
            del doc['s_learner']
            update.write_text(json.dumps(doc), encoding='utf-8')
            expected = {p: p.read_bytes() for p in target.rglob('*') if p.is_file()}
            error = None
            with mock.patch.object(chains, 'mounted', return_value=True), \
                    mock.patch.object(chains, 'unmount'), mock.patch.object(chains, 'fsync_path'):
                try:
                    chains.persist(arm, native, cdir)
                except chains.Stop as exc:
                    error = str(exc)
            self.assertFalse(native.exists(), 'corrupted fresh update was promoted')
            self.assertFalse((cdir / f'.{native.name}.persist').exists())
            self.assertIsNotNone(error)
            self.assertIn('update.json', error)
            self.assertIn('differs from its pin', error)
            for p, data in (retained | expected).items():
                self.assertEqual(p.read_bytes(), data)

    def test_corrupted_stage_update_cannot_hide_the_s_pin(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, stage, retained = self.interrupted_swap(Path(directory))
            marker = stage / chains.PERSIST_MARKER
            manifest = chains.read(marker)
            rel = next(p for p in manifest['kept'] if Path(p).suffix == '.bin')
            del manifest['kept'][rel]
            marker.write_text(json.dumps(manifest), encoding='utf-8')
            update = (stage / rel).with_name('update.json')
            doc = chains.read(update)
            del doc['s_learner']
            update.write_text(json.dumps(doc), encoding='utf-8')
            error = None
            try:
                self.settle(args)
            except chains.Stop as exc:
                error = str(exc)
            for p, expected in retained.items():
                self.assertEqual(p.read_bytes(), expected, 'corrupted update advanced durable state')
            self.assertFalse(native.exists())
            self.assertIsNotNone(error)
            self.assertIn('update.json', error)
            self.assertIn('differs from its pin', error)
            self.assertEqual(chains.read(update), doc)

    def test_corrupted_stage_missing_update_pin_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, stage, retained = self.interrupted_swap(Path(directory))
            receipt = stage / 'iterations' / '000000' / 'complete.json'
            doc = chains.read(receipt)
            del doc['update']['sha256']
            receipt.write_text(json.dumps(doc), encoding='utf-8')
            error = None
            try:
                self.settle(args)
            except chains.Stop as exc:
                error = str(exc)
            for p, expected in retained.items():
                self.assertEqual(p.read_bytes(), expected, 'unpinned stage advanced durable state')
            self.assertFalse(native.exists())
            self.assertIsNotNone(error)
            self.assertIn('missing a valid update SHA-256 pin', error)
            self.assertEqual(chains.read(receipt), doc)

    def recover_promoted(self, args, complete):
        if complete:
            with mock.patch.object(chains, 'mounted', return_value=False), \
                    mock.patch.object(chains, 'fsync_path'):
                chains.commit_recovered(args[2], args[3])
        else:
            self.settle(args)

    def test_corrupted_promoted_scratch_does_not_commit_or_end(self):
        for complete in (True, False):
            for name in ('checkpoint.json', 's-train-state.bin'):
                with self.subTest(complete=complete, name=name), tempfile.TemporaryDirectory() as directory:
                    args, native, stage, retained = self.interrupted_swap(Path(directory), complete=complete)
                    stage.rename(native)
                    marker = native / chains.PERSIST_MARKER
                    pins = chains.read(marker)['kept']
                    path = native / next(p for p in pins if Path(p).name == name)
                    path.write_bytes(b'corrupt')
                    error = None
                    try:
                        self.recover_promoted(args, complete)
                    except chains.Stop as exc:
                        error = str(exc)
                    for p, expected in retained.items():
                        self.assertEqual(p.read_bytes(), expected, 'corrupted promoted state advanced durable state')
                    self.assertFalse((args[2] / 'END.json').exists(), 'corrupted promoted state ended the chain')
                    self.assertIsNotNone(error)
                    self.assertIn('differs from its pin', error)
                    self.assertEqual(path.read_bytes(), b'corrupt')
                    self.assertTrue(marker.is_file())

    def test_valid_promoted_scratch_recovers_commit_before_end(self):
        for complete in (True, False):
            with self.subTest(complete=complete), tempfile.TemporaryDirectory() as directory:
                args, native, stage, _ = self.interrupted_swap(Path(directory), complete=complete)
                stage.rename(native)
                self.recover_promoted(args, complete)
                self.assertEqual(chains.committed_through(args[2]), 2)
                end = args[2] / 'END.json'
                if complete:
                    self.assertFalse(end.exists())
                else:
                    self.assertEqual(chains.read(end)['last_valid_boundary'], 2)

    def external_end(self, args, route, boundary=None, sync=None):
        _, root, cdir, man = args
        plan = {'root': str(root), 'label': 'fixture', 'chains': {'c1': {'arm': 'C'}}, 'pairs': {}}
        write(cdir / 'chain.json', json.dumps(man).encode())
        write(root / 'plan' / 'fixture' / 'LAUNCHED.json', b'{}')
        command = SimpleNamespace(plan='fixture', chain='c1', boundary=boundary, reason='fixture',
                                  qualification=None, accept_lower_bound=False)
        with mock.patch.object(chains, 'load_plan', return_value=plan), \
                mock.patch.object(chains, 'mounted', return_value=False), \
                mock.patch.object(chains, 'fsync_path', side_effect=sync), \
                mock.patch.object(chains, 'log'), mock.patch('builtins.print'):
            if route == 'operator':
                return chains.end_cmd(command)
            if route == 'supervise':
                with mock.patch.object(chains, 'oom_closed', return_value=True):
                    return chains.end_oom_failures(plan, root)
            with mock.patch.object(chains, 'w5box_plan', return_value='fixture'), \
                    mock.patch.object(chains.subprocess, 'call', return_value=chains.w5box.EXIT_OOM):
                return chains.run(command)

    def test_corrupted_promoted_scratch_cannot_be_named_by_external_end(self):
        for route in ('operator', 'supervise', 'run'):
            with self.subTest(route=route), tempfile.TemporaryDirectory() as directory:
                args, native, stage, retained = self.interrupted_swap(Path(directory))
                stage.rename(native)
                pins = chains.read(native / chains.PERSIST_MARKER)['kept']
                checkpoint = native / next(p for p in pins if Path(p).name == 'checkpoint.json')
                checkpoint.write_bytes(b'corrupt')
                error = None
                try:
                    self.external_end(args, route)
                except chains.Stop as exc:
                    error = str(exc)
                self.assertFalse((args[2] / 'END.json').exists(), 'external END named corrupted scratch')
                self.assertIsNotNone(error)
                self.assertIn('differs from its pin', error)
                for p, expected in retained.items():
                    self.assertEqual(p.read_bytes(), expected)
                self.assertEqual(checkpoint.read_bytes(), b'corrupt')

    def test_external_end_requires_parent_sync_before_publication(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, stage, retained = self.interrupted_swap(Path(directory))
            stage.rename(native)
            end = args[2] / 'END.json'

            def sync_parent(path):
                self.assertEqual(Path(path), native.parent)
                self.assertFalse(end.exists())

            def fail_sync(path):
                sync_parent(path)
                raise OSError('simulated parent fsync failure')

            with self.assertRaisesRegex(OSError, 'simulated parent fsync failure'):
                self.external_end(args, 'operator', sync=fail_sync)
            self.assertFalse(end.exists())
            self.assertEqual(chains.committed_through(args[2]), 1)
            for p, expected in retained.items():
                self.assertEqual(p.read_bytes(), expected)
            self.assertTrue((native / chains.PERSIST_MARKER).is_file())

            synced = mock.Mock(side_effect=sync_parent)
            self.assertEqual(self.external_end(args, 'operator', sync=synced), 0)
            synced.assert_called_once_with(native.parent)
            self.assertEqual(chains.read(end)['last_valid_boundary'], 2)
            self.assertEqual(chains.committed_through(args[2]), 1)

    def test_operator_can_end_at_logged_boundary_before_corrupted_promoted_scratch(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, stage, retained = self.interrupted_swap(Path(directory))
            stage.rename(native)
            corrupt = native / 'iterations' / '000000' / 'complete.json'
            corrupt.write_bytes(b'corrupt later receipt')
            self.assertEqual(self.external_end(args, 'operator', boundary=1), 0)
            self.assertEqual(chains.read(args[2] / 'END.json')['last_valid_boundary'], 1)
            for p, expected in retained.items():
                self.assertEqual(p.read_bytes(), expected)
            self.assertEqual(corrupt.read_bytes(), b'corrupt later receipt')

    def test_valid_stage_promotes_checkpoint_and_s_container(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, stage, _ = self.interrupted_swap(Path(directory))
            pins = chains.read(stage / chains.PERSIST_MARKER)['kept']
            self.assertEqual({Path(p).name for p in pins}, {'checkpoint.json', 's-train-state.bin'})
            self.settle(args)
            self.assertFalse(stage.exists())
            for path, digest in pins.items():
                self.assertEqual(chains.sha(native / path), digest)
            self.assertEqual(chains.committed_through(args[2]), 2)

    def test_empty_marked_wall_cut_keeps_previous_boundary(self):
        with tempfile.TemporaryDirectory() as directory:
            args, native, stage, retained = self.interrupted_swap(Path(directory), with_updates=False)
            self.assertEqual(chains.read(stage / chains.PERSIST_MARKER)['kept'], {})
            self.settle(args)
            self.assertFalse(stage.exists())
            self.assertTrue((native / chains.PERSIST_MARKER).is_file())
            for p, expected in retained.items():
                self.assertEqual(p.read_bytes(), expected)
            self.assertEqual(chains.read(args[2] / 'END.json')['last_valid_boundary'], 1)


if __name__ == '__main__':
    unittest.main()
