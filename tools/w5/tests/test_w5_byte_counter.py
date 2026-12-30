"""The byte guard's counter for `supervise --loop` (retention.ByteCounter): over scripted chain histories (rolling
retention, a pair's PRUNE moves into the hold folder) it returns exactly what walking the whole root returns; a
deletion outside the supervisor is corrected at the next full recount and reported; and on a large tree of
finished segments its steady call does not walk them."""
import contextlib
import io
import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import chains  # noqa: E402
import retention  # noqa: E402
from test_w5_chains import Node, STEP_C, STEP_X, jwrite  # noqa: E402


class CounterTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.node = Node(self.tmp.name)
        for patch in (mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_CPU_STEP_X': str(STEP_X)}),
                      mock.patch.object(chains, 'GUARD_WAIT', 0.0), mock.patch.object(chains, 'GUARD_POLL', 0.0),
                      mock.patch.object(retention, 'TRAJECTORY_SEGMENTS', 2),
                      mock.patch.object(retention, 'FULL_STRIDE', 4)):
            patch.start()
            self.addCleanup(patch.stop)

    def tearDown(self):
        self.tmp.cleanup()

    def cycle(self, path, counter, caches):
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.object(chains.subprocess, 'Popen'):
            return chains.cycle(chains.load_plan(path), path, caches=caches, counter=counter)

    def test_equal_to_walking_everything_over_a_history_with_prunes(self):
        path, plan = self.node.stage0(c_wall=600.0, r_nom_usec=10_000_000)
        counter, caches = retention.ByteCounter(), {}
        root = self.node.root
        for step, burst in enumerate((1, 2, 1, 3, 2, 1, 2)):
            for name in ('c1', 'x1'):
                self.node.guard(ceilings={name: chains.admitted(root / 'chains' / name) + burst})
                self.assertEqual(self.node.drive(plan, name), chains.EXIT_ROOM)
            report = self.cycle(path, counter, caches)
            self.assertEqual(counter.total([root]), retention.tree_bytes(root), f'step {step}')
            self.assertGreater(sum(r['removed'] for r in report['retention'].values()), -1)
        self.assertTrue(counter.sealed)
        # The pair ends: C at its last boundary, X stops there; selection and PRUNE move files out of finished
        # segments into the hold folder.
        _, c_records = retention.index(plan['chains']['c1']['manifest'])
        chains.write_once(root / 'chains' / 'c1' / 'END.json', chains.end_doc(
            'c1', 'C', 'c-wall', c_records[-1]['boundary'], None, 'test'))
        self.node.ledger('c1', 'open', 'close')
        _, x_records = retention.index(plan['chains']['x1']['manifest'])
        chains.write_once(root / 'chains' / 'x1' / 'END.json', chains.end_doc(
            'x1', 'X8', 'chain-failure', x_records[-1]['boundary'], None, 'test'))
        with mock.patch.object(chains, 'r_i', lambda root, c: c_records[-1]['ledger_usec']):
            self.cycle(path, counter, caches)
        self.assertTrue((root / 'hold' / 'MOVES.jsonl').exists())
        self.assertEqual(counter.total([root]), retention.tree_bytes(root))

    def test_an_outside_deletion_is_corrected_at_the_full_recount(self):
        path, plan = self.node.stage0(c_wall=600.0)
        root = self.node.root
        self.node.guard(ceilings={'c1': 3})
        self.node.drive(plan, 'c1')
        counter = retention.ByteCounter(full_seconds=3600)
        t0 = time.time() + 2 * retention.SETTLE_SECONDS  # counts made after the segments settled
        self.assertEqual(counter.total([root], t0), retention.tree_bytes(root))
        self.assertEqual(counter.total([root], t0 + 0.5), retention.tree_bytes(root))  # now reused
        victim = next((root / 'chains' / 'c1' / 'seg-00000').rglob('episode-*.json'))
        size = victim.stat().st_size
        victim.unlink()  # not through the supervisor: the cached total is now larger than the truth
        self.assertEqual(counter.total([root], t0 + 1), retention.tree_bytes(root) + size)
        self.assertEqual(counter.total([root], t0 + 3601), retention.tree_bytes(root))
        self.assertEqual(len(counter.mismatches), 1)
        # A deletion reported to it is counted again at once; a removed segment drops out.
        victim = next((root / 'chains' / 'c1' / 'seg-00001').rglob('episode-*.json'))
        victim.unlink()
        counter.invalidate([victim])
        self.assertEqual(counter.total([root], t0 + 3602), retention.tree_bytes(root))
        import shutil
        shutil.rmtree(root / 'chains' / 'c1' / 'seg-00001')
        self.assertEqual(counter.total([root], t0 + 3603), retention.tree_bytes(root))
        self.assertNotIn(retention.segment_key(root / 'chains' / 'c1' / 'seg-00001'), counter.sealed)

    def test_tool_deletions_and_a_finishing_publication_are_counted_at_once(self):
        path, plan = self.node.stage0(c_wall=600.0)
        root = self.node.root
        self.node.guard(ceilings={'c1': 3})
        self.node.drive(plan, 'c1')
        counter = retention.ByteCounter(full_seconds=10**9)
        for _ in range(3):
            self.assertEqual(counter.total([root]), retention.tree_bytes(root))
        # The standalone `retention.py apply` (no counter in sight) deletes from a finished segment.
        victim = next((root / 'chains' / 'c1' / 'seg-00000').rglob('episode-*.json'))
        doc = {'checkpoints': [], 'trajectories': [{'path': victim.as_posix(), 'bytes': victim.stat().st_size}],
               'arm_lag': {'chain_path': (root / 'chains' / 'c1' / 'chain.json').resolve().as_posix(),
                           'status': retention.LAG_PLAIN}}  # a plan carries its chain's arm decision
        jlog = self.node.t / 'apply.jsonl'
        with contextlib.redirect_stdout(io.StringIO()):
            retention.main(['apply', str(jwrite(self.node.t / 'plan.json', doc)), '--log', str(jlog)])
        self.assertFalse(victim.exists())
        self.assertEqual(counter.total([root]), retention.tree_bytes(root))
        # A segment seen while its publisher still removes a staging name, in the same clock tick as the link.
        seg = root / 'chains' / 'c1' / 'seg-00001'
        staging = seg / '.completion.json.stage'
        staging.write_text('x' * 500)
        stamp = seg.stat().st_mtime_ns
        counter.invalidate([staging])
        self.assertEqual(counter.total([root]), retention.tree_bytes(root))
        staging.unlink()
        os.utime(seg, ns=(stamp, stamp))  # the same modification time as when it was counted
        self.assertEqual(counter.total([root]), retention.tree_bytes(root))  # not yet reused: counted again
        self.assertEqual(counter.total([root]), retention.tree_bytes(root))

    def test_an_output_location_inside_a_segment_turns_the_counter_off(self):
        path, plan = self.node.stage0(c_wall=600.0)
        root = self.node.root
        self.node.guard(ceilings={'c1': 3})
        self.node.drive(plan, 'c1')
        self.assertTrue(chains.counter_safe(plan, root))
        man = json.loads(Path(plan['chains']['x1']['manifest']).read_text())
        man['snapshot_dir'] = (root / 'chains' / 'c1' / 'seg-00000' / 'iterations').as_posix()
        Path(plan['chains']['x1']['manifest']).write_text(json.dumps(man))
        self.assertFalse(chains.counter_safe(plan, root))
        report = self.cycle(path, retention.ByteCounter(), {})
        self.assertIn('off', report['guard']['counter'])
        self.assertEqual(report['guard']['used_bytes'], json.loads((root / 'GUARD.json').read_text())['used_bytes'])

    def test_a_link_into_a_segment_makes_the_call_count_everything(self):
        path, plan = self.node.stage0(c_wall=600.0)
        root = self.node.root
        self.node.guard(ceilings={'c1': 3})
        self.node.drive(plan, 'c1')
        later = time.time() + 2 * retention.SETTLE_SECONDS
        counter = retention.ByteCounter(full_seconds=10**9)
        target = next((root / 'chains' / 'c1' / 'seg-00000').rglob('episode-*.json'))
        link = root / 'retention' / 'c1.jsonl'
        link.parent.mkdir(parents=True, exist_ok=True)
        try:
            os.symlink(target, link)
        except (OSError, NotImplementedError):
            self.skipTest('this host cannot make symbolic links')
        for _ in range(3):
            counter.total([root], later)
        with open(link, 'a') as f:  # retention's log, appended through the link into the finished segment
            f.write('x' * 500)
        self.assertEqual(counter.total([root], later + 1), retention.tree_bytes(root))
        self.assertTrue(counter.links)

    def test_a_hold_folder_inside_a_finished_segment_is_counted(self):
        path, plan = self.node.stage0(c_wall=600.0)
        root = self.node.root
        self.node.guard(ceilings={'c1': 3})
        self.node.drive(plan, 'c1')
        later = time.time() + 2 * retention.SETTLE_SECONDS
        counter = retention.ByteCounter(full_seconds=10**9)
        for _ in range(3):
            counter.total([root], later)
        victim = next((root / 'chains' / 'c1' / 'seg-00000').rglob('episode-*.json'))
        hold = root / 'chains' / 'c1' / 'seg-00001' / 'iterations'  # an existing directory of another segment
        doc = {'checkpoints': [], 'trajectories': [{'path': victim.as_posix(), 'bytes': victim.stat().st_size}],
               'arm_lag': {'chain_path': (root / 'chains' / 'c1' / 'chain.json').resolve().as_posix(),
                           'status': retention.LAG_PLAIN}}  # a plan carries its chain's arm decision
        retention.apply(doc, self.node.t / 'apply.jsonl', hold=hold)
        self.assertEqual(counter.total([root], later + 5), retention.tree_bytes(root))


class LargeTreeTests(unittest.TestCase):
    SEGMENTS, FILES = 400, 120

    def test_steady_call_skips_finished_segments(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t) / 'node'
            for s in range(self.SEGMENTS + 1):
                seg = root / 'chains' / 'big' / f'seg-{s:05d}'
                for i in range(self.FILES):
                    d = seg / 'iterations' / f'{i:06d}'
                    d.mkdir(parents=True)
                    (d / 'complete.json').write_text('x' * (i % 7 + 1))
                if s < self.SEGMENTS:
                    (seg / 'completion.json').write_text('{}')
            counter = retention.ByteCounter()
            later = time.time() + 2 * retention.SETTLE_SECONDS  # the steady state: segments finished a while ago
            counter.total([root], later)
            counter.total([root], later)  # a segment is reused once two counts saw it unchanged
            t0 = time.perf_counter()
            walked = retention.tree_bytes(root)
            t1 = time.perf_counter()
            counted = counter.total([root], later)
            t2 = time.perf_counter()
            self.assertEqual(counted, walked)
            timing = {'files': self.SEGMENTS * self.FILES, 'walk_seconds': round(t1 - t0, 3),
                      'counter_seconds': round(t2 - t1, 3)}
            print(json.dumps(timing), file=sys.stderr)
            self.assertLess(t2 - t1, 0.25 * (t1 - t0), timing)


if __name__ == '__main__':
    unittest.main()
