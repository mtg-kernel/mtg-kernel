"""The W5 replay sample (tools/w5/replay_sample.py and its supervise integration) on any OS with the stand-in
trainer: label-blind selection keyed on the seed root, staging of every selected X update before rolling retention
(C and Stage 0 never sampled), protection of unstaged selected files, the guard's exact reservation, and the ship to
E: with hash checks and the per-arm quota (the kept set does not depend on the shipping order)."""
import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import chains  # noqa: E402
import replay_sample  # noqa: E402
import retention  # noqa: E402
from test_w5_chains import Node, STEP_C, STEP_X, jwrite  # noqa: E402

try:
    replay_sample.zstd_api()
    HAS_ZSTD = True
except replay_sample.SampleError:
    HAS_ZSTD = False

STAGE1A = {'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1'},
           'x8-1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/chain1'},
           'c2': {'arm': 'C', 'slot': 2, 'pair': 2, 'seed_root': 'w5/chain2'},
           'x8-2': {'arm': 'X8', 'slot': 3, 'pair': 2, 'seed_root': 'w5/chain2'}}


class SelectionTests(unittest.TestCase):
    def test_label_blind_selection_keyed_on_the_seed_root(self):
        digest = replay_sample.selection_hash('w5/chain1', 0)
        text = json.dumps(['w5/replay-sample', 'w5/chain1', 0], separators=(',', ':'))
        self.assertEqual(digest, replay_sample.sha_bytes(text.encode()))
        self.assertEqual(replay_sample.selected('0' + 'f' * 63), True)
        self.assertEqual(replay_sample.selected('1' + '0' * 63), False)
        hits = sum(replay_sample.selected(replay_sample.selection_hash('w5/chain3', u)) for u in range(32_000))
        self.assertAlmostEqual(hits / 32_000, 1 / 16, delta=0.006)
        self.assertTrue(replay_sample.sampled('1a', 'X8') and replay_sample.sampled('1b', 'XS'))
        self.assertFalse(replay_sample.sampled('1a', 'C') or replay_sample.sampled('0', 'X8'))

    def test_the_prefix_rule_whatever_the_order(self):
        """Hashes A < B < C, sizes 8, 3, 2, quota 10: the prefix rule keeps A alone (A + B passes the quota), so
        B and C are out in every shipping order."""
        sizes = {'A': 8, 'B': 3, 'C': 2}
        import itertools
        for order in itertools.permutations('ABC'):
            arm, out = replay_sample.Arm({}), set()
            for name in order:
                evict, accept = arm.room_for(name, sizes[name], 10)
                for _, k in evict:
                    arm.remove(k)
                    out.add(k)
                if accept and not (out and name > min(out)):  # the cutoff refuses anything past an exclusion
                    arm.add(name, name, sizes[name])
                else:
                    out.add(name)
            self.assertEqual(sorted(arm.bytes), ['A'], order)


@unittest.skipUnless(HAS_ZSTD, 'no zstd (Python 3.14 or the zstandard package)')
class StagingTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.node = Node(self.tmp.name)
        for patch in (mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_CPU_STEP_X': str(STEP_X)}),
                      mock.patch.object(chains, 'GUARD_WAIT', 0.0), mock.patch.object(chains, 'GUARD_POLL', 0.0),
                      mock.patch.object(retention, 'TRAJECTORY_SEGMENTS', 2)):
            patch.start()
            self.addCleanup(patch.stop)
        self.path, self.plan = self.node.plan('1a', dict(STAGE1A))

    def tearDown(self):
        self.tmp.cleanup()

    def advance(self, name, segments):
        cdir = self.node.root / 'chains' / name
        self.node.guard(ceilings={name: chains.admitted(cdir) + segments})
        self.assertEqual(self.node.drive(self.plan, name), chains.EXIT_ROOM)

    def cycle(self):
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.object(chains.subprocess, 'Popen'):
            return chains.cycle(chains.load_plan(self.path), self.path)

    def selected_updates(self, records, seed_root='w5/chain1'):
        return [r['update'] for r in records if replay_sample.selected(replay_sample.selection_hash(seed_root,
                                                                                                    r['update']))]

    def test_selected_updates_are_staged_before_rolling_retention(self):
        manifest = self.plan['chains']['x8-1']['manifest']
        for _ in range(12):
            self.advance('x8-1', 2)
            self.advance('c1', 1)
            report = self.cycle()
            self.assertNotIn('error', report['replay_sample'].get('x8-1', {}))
        _, records = retention.index(manifest)
        chosen = self.selected_updates(records)
        self.assertGreaterEqual(len(chosen), 1, 'the history should select at least one update')
        staging = self.node.root / 'replay-sample'
        entries = sorted(staging.glob('X8/x8-1/u*/ENTRY.json'))
        self.assertEqual([json.loads(p.read_text())['update'] for p in entries], chosen)
        self.assertFalse(list(staging.glob('C/**/*')))  # C is not sampled
        _, decompress = replay_sample.zstd_api()[1:]
        for p in entries:
            entry = json.loads(p.read_text())
            names = sorted(i['path'].split('/')[-1] for i in entry['files'])
            self.assertEqual(names, ['collection.json', 'complete.json', 'episode-0000.json', 'ex1-0000.json',
                                     'update.json'])
            for item in entry['files']:
                frame = (p.parent / f'{item["path"]}.zst').read_bytes()
                self.assertEqual(replay_sample.sha_bytes(frame), item['zst_sha256'])
                self.assertEqual(replay_sample.sha_bytes(decompress(frame)), item['sha256'])
        # Rolling retention ran: old trajectories are gone, and the staged copies are what remains of them.
        gone = [r for r in records if not list(Path(chains.read(manifest)['segments'][r['segment']]['root'])
                                                .glob(f'iterations/{r["iteration"]:06d}/attempt-*/collect/episode-*'))]
        self.assertTrue(gone)
        progress = replay_sample.progress(self.node.root, 'X8', 'x8-1')
        self.assertEqual(progress['next_update'], len(records))
        self.assertEqual(progress['missing'], [])

    def test_unstaged_selected_files_survive_retention(self):
        manifest = self.plan['chains']['x8-1']['manifest']
        with mock.patch.object(replay_sample, 'stage_update', side_effect=OSError('disk full')):
            for _ in range(12):
                self.advance('x8-1', 2)
                report = self.cycle()
        self.assertIn('error', report['replay_sample']['x8-1'])
        _, records = retention.index(manifest)
        segs = chains.read(manifest)['segments']
        present = {r['update'] for r in records if list(Path(segs[r['segment']]['root']).glob(
            f'iterations/{r["iteration"]:06d}/attempt-*/collect/episode-*'))}
        chosen = self.selected_updates(records)
        self.assertTrue(chosen)
        self.assertTrue(set(chosen) <= present)  # every selected trajectory kept for the next staging
        self.assertLess(len(present), len(records))  # the others rolled off
        report = self.cycle()  # staging recovers and stages them
        self.assertEqual(report['replay_sample']['x8-1']['staged'], len(chosen))

    def test_the_verdict_reserves_the_selected_frames_it_may_admit(self):
        plan = chains.load_plan(self.path)
        base = chains.guard_reservation(plan, self.node.root)
        length, bpu = plan['arms']['X8']['segment_updates'], plan['arms']['X8']['bytes_per_update']
        expected = 0
        for name, seed in (('x8-1', 'w5/chain1'), ('x8-2', 'w5/chain2')):
            last = chains.GUARD_SEGMENTS * length - 1
            count = sum(replay_sample.selected(replay_sample.selection_hash(seed, u)) for u in range(last + 1))
            expected += count * int(bpu * replay_sample.FRAME_OVERHEAD + 65536)
        segments = sum((chains.GUARD_SEGMENTS + 1) * plan['arms'][c['arm']]['segment_updates'] *
                       plan['arms'][c['arm']]['bytes_per_update'] for c in plan['chains'].values())
        self.assertEqual(base, segments + 2 * 4 * plan['arms']['F']['segment_updates'] *
                         plan['arms']['F']['bytes_per_update'] + expected)

    def test_an_update_whose_trajectory_is_gone_is_missing_not_partial(self):
        self.gone_is_missing('episode-*.json')

    def test_an_update_whose_sidecar_is_gone_is_missing_not_partial(self):
        self.gone_is_missing('ex1-*.json')

    def gone_is_missing(self, pattern):
        manifest = self.plan['chains']['x8-1']['manifest']
        while True:
            self.advance('x8-1', 2)
            _, records = retention.index(manifest)
            chosen = self.selected_updates(records)
            if chosen:
                break
        segs = chains.read(manifest)['segments']
        rec = next(r for r in records if r['update'] == chosen[0])
        for ep in Path(segs[rec['segment']]['root']).glob(
                f'iterations/{rec["iteration"]:06d}/attempt-*/collect/{pattern}'):
            ep.unlink()
        self.cycle()
        progress = replay_sample.progress(self.node.root, 'X8', 'x8-1')
        self.assertIn(chosen[0], progress['missing'])
        self.assertFalse(replay_sample.entry_dir(self.node.root / 'replay-sample', 'X8', 'x8-1', chosen[0]).exists()
                         and (replay_sample.entry_dir(self.node.root / 'replay-sample', 'X8', 'x8-1', chosen[0]) /
                              'ENTRY.json').exists())

    def test_an_ended_chains_pending_staging_stays_reserved(self):
        self.advance('x8-1', 12)
        _, records = retention.index(self.plan['chains']['x8-1']['manifest'])
        chains.write_once(self.node.root / 'chains' / 'x8-1' / 'END.json', {'reason': 'operator', 'unix': 0})
        plan = chains.load_plan(self.path)
        pending = sum(replay_sample.selected(replay_sample.selection_hash('w5/chain1', r['update'])) for r in records)
        self.assertGreater(pending, 0)
        with_pending = chains.guard_reservation(plan, self.node.root)
        replay_sample.write_json(replay_sample.chain_staging(self.node.root, 'X8', 'x8-1') / 'PROGRESS.json',
                                 {'next_update': len(records), 'staged': pending, 'missing': []})
        caught_up = chains.guard_reservation(plan, self.node.root)
        bpu = plan['arms']['X8']['bytes_per_update']
        self.assertEqual(with_pending - caught_up, pending * int(bpu * replay_sample.FRAME_OVERHEAD + 65536))

    def test_stage0_is_not_sampled(self):
        node = Node(tempfile.mkdtemp(dir=self.tmp.name))
        path, plan = node.stage0(c_wall=600.0)
        node.guard(ceilings={'x1': 4})
        node.drive(plan, 'x1')
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.object(chains.subprocess, 'Popen'):
            report = chains.cycle(chains.load_plan(path), path)
        self.assertEqual(report['replay_sample'], {})


def fake_entry(staging, arm, chain, seed_root, update, size, **receipt):
    """A staged entry of one selected update with an incompressible trajectory of `size` bytes."""
    seg = Path(staging).parent / 'segs' / chain
    d = seg / 'iterations' / f'{update:06d}'
    a = d / 'attempt-000000'
    state = receipt.setdefault('after_state_sha256', f'{update:064x}')
    upd = jwrite(a / 'update' / 'update.json', receipt)
    (a / 'collect').mkdir(parents=True, exist_ok=True)
    ep = a / 'collect' / 'episode-0000.json'
    ep.write_text(json.dumps({'x': os.urandom(size // 2).hex()}))
    jwrite(a / 'collect' / 'collection.json', {'trajectories': [{'path': ep.as_posix(),
                                                                 'sha256': replay_sample.sha_file(ep)}]})
    jwrite(d / 'complete.json', {'update': {'path': upd.as_posix()}})
    rec = {'update': update, 'boundary': update + 1, 'iteration': update, 'after_state_sha256': state}
    with mock.patch.object(replay_sample, 'staging_dir', lambda root: Path(staging)):
        return replay_sample.stage_update(None, arm, chain, seed_root, rec, seg, replay_sample.zstd_api())


def selected_updates(seed_root, count):
    out, u = [], 0
    while len(out) < count:
        if replay_sample.selected(replay_sample.selection_hash(seed_root, u)):
            out.append(u)
        u += 1
    return out


@unittest.skipUnless(HAS_ZSTD, 'no zstd (Python 3.14 or the zstandard package)')
class ShipTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.t = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def assert_kept(self, store, entry, cutoff=None):
        """One retained update, its manifest pins, actual frames and byte counts all agree."""
        key = (entry['arm'], entry['chain'], entry['update'])
        kept, _, _ = replay_sample.store_state(store)
        self.assertEqual(list(kept[key[0]]), [key])
        event = kept[key[0]][key]
        for field in ('seed_root', 'boundary', 'selection_sha256', 'after_state_sha256', 'files'):
            self.assertEqual(event[field], entry[field])
        dest = replay_sample.entry_dir(store, *key)
        self.assertEqual(replay_sample.read_json(dest / 'ENTRY.json'), entry)
        frames = {dest / (item['path'] + '.zst') for item in entry['files']}
        self.assertEqual(set(store.rglob('*.zst')), frames)
        size = sum(p.stat().st_size for p in frames)
        self.assertEqual(size, entry['zst_bytes'])
        self.assertEqual(replay_sample.verify(store), {'checked': 1, 'bad': [], 'ok': True})
        self.assertEqual(replay_sample.store_summary(store), {'arms': {key[0]: {
            'updates': 1, 'zst_bytes': size, 'raw_bytes': entry['raw_bytes'], 'cutoff': cutoff}}})

    def test_conflicting_replay_is_not_a_duplicate(self):
        staging, store = self.t / 'staged', self.t / 'store'
        u = selected_updates('w5/chain1', 1)[0]
        original = fake_entry(staging, 'X8', 'x8-1', 'w5/chain1', u, 0)
        report = replay_sample.ship(staging, store)
        self.assertEqual((report['failed'], report['shipped']), ([], 1))
        self.assert_kept(store, original)
        manifest = (store / 'MANIFEST.jsonl').read_bytes()
        # Stage a different state and its real compressed update receipt at exactly the same selection.
        other = fake_entry(staging, 'X8', 'x8-1', 'w5/chain1', u, 0, after_state_sha256='f' * 64)
        self.assertEqual(original['selection_sha256'], other['selection_sha256'])
        self.assertNotEqual(original['after_state_sha256'], other['after_state_sha256'])
        src = replay_sample.entry_dir(staging, 'X8', 'x8-1', u)
        self.assertTrue(replay_sample.frames_intact(src, other))
        receipt = next(src.rglob('update.json.zst')).read_bytes()
        self.assertEqual(json.loads(replay_sample.zstd_api()[2](receipt))['after_state_sha256'],
                         other['after_state_sha256'])
        report = replay_sample.ship(staging, store)
        self.assertTrue((src / 'ENTRY.json').exists(), report)
        self.assertEqual((report['duplicates'], report['repaired'], report['shipped']), (0, 0, 0))
        self.assertIn('conflict', report['failed'][0]['reason'])
        self.assertEqual((store / 'MANIFEST.jsonl').read_bytes(), manifest)
        self.assert_kept(store, original)
        self.assertEqual(replay_sample.read_json(src / 'ENTRY.json'), other)
        self.assertTrue(replay_sample.frames_intact(src, other))

    def test_conflict_in_a_batch_precedes_eviction(self):
        staging, store = self.t / 'staged', self.t / 'store'
        winner, u = sorted(selected_updates('w5/chain1', 2),
                           key=lambda n: replay_sample.selection_hash('w5/chain1', n))
        old = fake_entry(staging, 'X8', 'b', 'w5/chain1', u, 0, tag='A')
        quota = old['zst_bytes']
        replay_sample.ship(staging, store, quota, 2 * quota)
        manifest = (store / 'MANIFEST.jsonl').read_bytes()
        # The first path would evict b before the second reveals a different receipt with the same sizes.
        fake_entry(staging, 'X8', 'a', 'w5/chain1', winner, 0)
        other = fake_entry(staging, 'X8', 'b', 'w5/chain1', u, 0, tag='B')
        for field in ('after_state_sha256', 'raw_bytes', 'zst_bytes'):
            self.assertEqual(other[field], old[field])
        for field in ('path', 'bytes', 'zst_bytes'):
            self.assertEqual([f[field] for f in other['files']], [f[field] for f in old['files']])
        self.assertNotEqual([f['sha256'] for f in other['files']], [f['sha256'] for f in old['files']])
        report = replay_sample.ship(staging, store, quota, 2 * quota)
        self.assertEqual(report['evicted'], 0, report)
        self.assertIn('conflict', report['failed'][0]['reason'])
        self.assertEqual(report['failed'][0]['fields'], ['files'])
        src = replay_sample.entry_dir(staging, 'X8', 'b', u)
        self.assertEqual(replay_sample.read_json(src / 'ENTRY.json'), other)
        self.assertTrue(replay_sample.frames_intact(src, other))
        self.assertEqual((store / 'MANIFEST.jsonl').read_bytes(), manifest)
        self.assert_kept(store, old)

    def test_interrupted_eviction_without_staging_then_restart(self):
        staging, store = self.t / 'staged', self.t / 'store'
        first, middle, last = sorted(selected_updates('w5/chain1', 3),
                                     key=lambda u: replay_sample.selection_hash('w5/chain1', u))
        old = fake_entry(staging, 'X8', 'x8-1', 'w5/chain1', middle, 6000)
        quota = old['zst_bytes']
        replay_sample.ship(staging, store, quota, 2 * quota)
        self.assert_kept(store, old)
        manifest = (store / 'MANIFEST.jsonl').read_bytes()
        new = fake_entry(staging, 'X8', 'x8-1', 'w5/chain1', first, 100)

        def interrupt(_, event):
            self.assertEqual((event['event'], event['update']), ('evict', middle))
            self.assertFalse(replay_sample.entry_dir(store, 'X8', 'x8-1', middle).exists())
            raise OSError('interrupted before evict append')

        with mock.patch.object(replay_sample, 'append_event', interrupt):
            with self.assertRaisesRegex(OSError, 'interrupted before evict append'):
                replay_sample.ship(staging, store, quota, 2 * quota)
        parked = staging.rename(self.t / 'offline')
        staging.mkdir()
        for present in (True, False):
            if not present:
                staging.rmdir()
            for command in (['ship', '--staging', str(staging), '--arm-quota-bytes', str(quota)], ['status']):
                with self.subTest(staging_exists=present, command=command[0]):
                    with contextlib.redirect_stdout(io.StringIO()) as output:
                        code = replay_sample.main(command + ['--store', str(store)])
                    report = json.loads(output.getvalue())
                    self.assertNotEqual(code, 0, report)
                    self.assertNotIn('arms', report)
                    self.assertIn('incomplete', report['failed'][0]['reason'])
                    self.assertEqual((store / 'MANIFEST.jsonl').read_bytes(), manifest)
                    self.assertFalse(list(store.rglob('*.zst')))
        # Offering the winning sample again completes the deletion and records the original cutoff.
        report = replay_sample.ship(parked, store, quota, 2 * quota)
        self.assertEqual((report['failed'], report['evicted'], report['shipped']), ([], 1, 1))
        self.assert_kept(store, new, old['selection_sha256'])
        small = fake_entry(staging, 'X8', 'x8-1', 'w5/chain1', last, 100)
        self.assertLess(new['zst_bytes'] + small['zst_bytes'], quota)
        self.assertEqual(replay_sample.ship(staging, store, quota, 2 * quota)['refused'], 1)
        self.assertEqual([e['event'] for e in replay_sample.manifest_events(store)], ['add', 'evict', 'add', 'refuse'])
        self.assertEqual(replay_sample.ship(staging, store, quota, 2 * quota)['failed'], [])
        self.assert_kept(store, new, old['selection_sha256'])

    def nodes(self, tag):
        """Two nodes' staging, chains 1 to 3 and 4 to 6 of X8, three selected updates each."""
        out = []
        for node, chains_ in (('n1', (1, 2, 3)), ('n2', (4, 5, 6))):
            staging = self.t / tag / node / 'replay-sample'
            for i in chains_:
                for u in selected_updates(f'w5/chain{i}', 3):
                    fake_entry(staging, 'X8', f'x8-{i}', f'w5/chain{i}', u, 3000)
            out.append(staging)
        return out

    def test_quota_keeps_the_smallest_hashes_whatever_the_order(self):
        a1, b1 = self.nodes('a')
        a2, b2 = self.nodes('b')
        sizes = [json.loads(p.read_text())['zst_bytes'] for p in a1.glob('*/*/u*/ENTRY.json')]
        quota = int(sum(sizes) * 0.8)  # binds on the first node's entries alone
        s1, s2 = self.t / 'store1', self.t / 'store2'
        with contextlib.redirect_stdout(io.StringIO()):
            replay_sample.ship(a1, s1, quota, 4 * quota)
            replay_sample.ship(b1, s1, quota, 4 * quota)
            replay_sample.ship(b2, s2, quota, 4 * quota)
            replay_sample.ship(a2, s2, quota, 4 * quota)
        kept1, cut1, _ = replay_sample.store_state(s1)
        kept2, cut2, _ = replay_sample.store_state(s2)
        self.assertEqual(sorted(kept1['X8']), sorted(kept2['X8']))
        self.assertEqual(cut1, cut2)
        # The kept set is the longest run, in hash order, of every offered update that fits the quota.
        offered = sorted((replay_sample.selection_hash(f'w5/chain{i}', u), ('X8', f'x8-{i}', u))
                         for i in range(1, 7) for u in selected_updates(f'w5/chain{i}', 3))
        sizes = {k: e['zst_bytes'] for k, e in kept1['X8'].items()}
        prefix = [k for _, k in offered][:len(sizes)]
        self.assertEqual(sorted(prefix), sorted(sizes))
        self.assertLessEqual(sum(sizes.values()), quota)
        self.assertEqual(cut1['X8'], offered[len(sizes)][0])
        # Staged copies are gone once their fate is in the manifest; the store verifies.
        self.assertFalse(list(a1.glob('*/*/u*')) + list(b2.glob('*/*/u*')))
        self.assertTrue(replay_sample.verify(s1)['ok'])
        self.assertEqual(sorted(p.parent.name for p in s1.glob('X8/*/u*/ENTRY.json')),
                         sorted(f'u{k[2]:09d}' for k in kept1['X8']))

    def test_a_frame_that_differs_at_the_destination_stays_staged(self):
        staging, _ = self.nodes('c')
        entry = sorted(staging.glob('*/*/u*/ENTRY.json'))[0]
        frame = next(entry.parent.rglob('*.zst'))
        good = frame.read_bytes()
        frame.write_bytes(good[:-1] + bytes([good[-1] ^ 1]))
        store = self.t / 'store'
        report = replay_sample.ship(staging, store)
        self.assertEqual(len(report['failed']), 1)
        self.assertTrue(entry.exists())
        frame.write_bytes(good)
        report = replay_sample.ship(staging, store)
        self.assertEqual((report['failed'], report['shipped']), ([], 1))
        self.assertTrue(replay_sample.verify(store)['ok'])

    def test_the_store_never_holds_more_than_the_quota(self):
        a, b = self.nodes('q')
        sizes = sorted(json.loads(p.read_text())['zst_bytes'] for p in a.glob('*/*/u*/ENTRY.json'))
        quota = sum(sizes[:4])
        store = self.t / 'store'
        real, peak = replay_sample.publish, []

        def watched(store_, key, src, entry):
            out = real(store_, key, src, entry)
            peak.append(sum(f.stat().st_size for f in Path(store_).rglob('*.zst')))
            return out
        with mock.patch.object(replay_sample, 'publish', watched):
            replay_sample.ship(a, store, quota, 2 * quota)
            replay_sample.ship(b, store, quota, 2 * quota)
        self.assertTrue(peak)
        self.assertLessEqual(max(peak), quota)

    def test_crash_states_are_repaired(self):
        a, _ = self.nodes('r')
        entries = sorted(a.glob('*/*/u*/ENTRY.json'))
        keep = self.t / 'keep'
        shutil.copytree(a, keep)
        store = self.t / 'store'
        replay_sample.ship(a, store)
        # A torn manifest tail (an interrupted append) is cut before the next line.
        with open(store / 'MANIFEST.jsonl', 'ab') as f:
            f.write(b'{"event": "add", "ar')
        # A frame of a kept entry went missing; the same update is staged again (a rerun): it is repaired.
        first = json.loads(entries[0].read_text()) if entries[0].exists() else json.loads(
            (keep / entries[0].relative_to(a)).read_text())
        dest = replay_sample.entry_dir(store, first['arm'], first['chain'], first['update'])
        next(dest.rglob('*.zst')).unlink()
        self.assertNotIn('arms', replay_sample.store_summary(store))  # a partial directory is incomplete too
        # Frames published without their manifest line (a crash before it) are removed.
        orphan = replay_sample.entry_dir(store, 'X8', 'x8-1', 999_999)
        (orphan / 'collect').mkdir(parents=True)
        (orphan / 'collect' / 'episode-0000.json.zst').write_bytes(b'x')
        report = replay_sample.ship(keep, store)
        self.assertEqual((report['repaired'], report['orphans_removed']), (1, 1))
        self.assertEqual(replay_sample.read_json(dest / 'ENTRY.json'), first)
        self.assertEqual(report['arms']['X8']['zst_bytes'], sum(p.stat().st_size for p in store.rglob('*.zst')))
        self.assertFalse(orphan.exists())
        self.assertTrue(replay_sample.verify(store)['ok'])
        replay_sample.manifest_events(store)  # the torn tail is ignored on read
        _, other = self.nodes('r2')  # the next line written cuts the tail first
        self.assertGreater(replay_sample.ship(other, store)['shipped'], 0)
        self.assertTrue((store / 'MANIFEST.jsonl').read_bytes().endswith(b'\n'))
        self.assertNotIn(b'"ar\n', (store / 'MANIFEST.jsonl').read_bytes())
        replay_sample.manifest_events(store)  # the hash chain holds

    def test_repair_uses_only_the_recorded_frames(self):
        a, _ = self.nodes('h')
        entry = sorted(a.glob('*/*/u*/ENTRY.json'))[0]
        doc = json.loads(entry.read_text())
        keep = self.t / 'h-copy'
        shutil.copytree(entry.parent, keep / doc['arm'] / doc['chain'] / entry.parent.name)
        store = self.t / 'store'
        replay_sample.ship(a, store)
        dest = replay_sample.entry_dir(store, doc['arm'], doc['chain'], doc['update'])
        frame = next(dest.rglob('episode-*.zst'))
        frame.unlink()
        (frame.parent / 'stray.tmp').write_bytes(b'z' * 50)  # an interrupted repair's temporary file
        staged = next((keep / doc['arm'] / doc['chain'] / entry.parent.name).rglob('episode-*.zst'))
        staged.write_bytes(b'other bytes')  # a restaged copy that is not the recorded one
        report = replay_sample.ship(keep, store)
        self.assertEqual(len(report['failed']), 1)
        self.assertFalse(frame.exists())
        self.assertTrue(list(keep.glob('*/*/u*/ENTRY.json')))  # kept for a later repair
        self.assertFalse((frame.parent / 'stray.tmp').exists())  # unaccounted bytes never stay

    def test_an_orphan_that_cannot_be_removed_stops_the_ship(self):
        a, _ = self.nodes('o')
        store = self.t / 'store'
        orphan = replay_sample.entry_dir(store, 'X8', 'x8-9', 5)
        orphan.mkdir(parents=True)
        real = replay_sample.remove_tree
        with mock.patch.object(replay_sample, 'remove_tree', lambda p: False if Path(p) == orphan else real(p)):
            with self.assertRaisesRegex(replay_sample.SampleError, 'could not be removed'):
                replay_sample.ship(a, store)
        self.assertTrue(list(a.glob('*/*/u*/ENTRY.json')))  # nothing shipped, nothing dropped

    def test_refusals_and_reruns(self):
        with self.assertRaisesRegex(replay_sample.SampleError, 'pass the total cap'):
            replay_sample.ship(self.t, self.t / 'store', 60 * 10**9, 100 * 10**9)
        staging, _ = self.nodes('d')
        entry = sorted(staging.glob('*/*/u*/ENTRY.json'))[0]
        kept = json.loads(entry.read_text())
        copy = self.t / 'again' / 'X8' / kept['chain'] / entry.parent.name
        shutil.copytree(entry.parent, copy)
        store = self.t / 'store'
        replay_sample.ship(staging, store)
        manifest = (store / 'MANIFEST.jsonl').read_bytes()
        jwrite(copy / 'ENTRY.json', dict(kept, staged_unix=0))  # a new staging time is not a conflict
        report = replay_sample.ship(self.t / 'again', store)  # the same update staged twice ships once
        self.assertEqual((report['duplicates'], report['shipped']), (1, 0))
        self.assertFalse(copy.exists())
        self.assertEqual((store / 'MANIFEST.jsonl').read_bytes(), manifest)
        self.assertEqual(report['arms']['X8']['zst_bytes'], sum(p.stat().st_size for p in store.rglob('*.zst')))
        self.assertTrue(replay_sample.verify(store)['ok'])
        # If the whole directory was deleted before an eviction was recorded, a matching copy can restore it.
        dest = replay_sample.entry_dir(store, kept['arm'], kept['chain'], kept['update'])
        shutil.copytree(dest, copy)
        shutil.rmtree(dest)
        report = replay_sample.ship(self.t / 'again', store)
        self.assertEqual((report['failed'], report['repaired'], report['duplicates']), ([], 1, 1))
        self.assertEqual(replay_sample.read_json(dest / 'ENTRY.json'), kept)
        self.assertEqual((store / 'MANIFEST.jsonl').read_bytes(), manifest)
        self.assertTrue(replay_sample.verify(store)['ok'])
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(replay_sample.main(['status', '--store', str(store)]), 0)
            self.assertEqual(replay_sample.main(['selected', 'w5/chain1', '0']), 0)


if __name__ == '__main__':
    unittest.main()
