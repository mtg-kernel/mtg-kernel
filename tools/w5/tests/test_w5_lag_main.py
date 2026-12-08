"""mtg-kernel `collection_policy_lag_v1` through main's chain features with the stand-in trainer's lag model: a
followed chain (one trainer process, `follow`) carries the lag into each handed config and reaches the plain lag
chain's states and records; rolling retention through the supervise loop's index cache keeps each kept state's
behaviour predecessor, as the list form does; a carried chain and a re-pin refuse a lag chain by name. On Linux a
scratch lag chain (plain or followed trainer, with or without `persist_sync: "syncfs"`) matches the plain lag chain
boundary for boundary and holds exactly the retention-kept states and their predecessors (test_w5_scratch_short's
harness)."""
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
from test_w5_chains import Node, STEP_C, STEP_X, base_doc, jwrite  # noqa: E402
import test_w5_scratch_short  # noqa: E402


def lag_inputs(node, label, segment_updates, c_wall, follow=False):
    """Stage 0 independent inputs with one C chain (c1, seed root oc/c1) on a lag base."""
    base = jwrite(node.t / 'lag-base.json', dict(base_doc(), collection_policy_lag_v1=1))
    inputs = json.loads(Path(node.inputs('0', {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'oc/c1'}}, label=label,
                                         c_wall_seconds=c_wall, independent=True)).read_text())
    for name in ('C', 'F'):
        inputs['arms'][name]['base'] = str(base)
    inputs['arms']['C'] = dict(inputs['arms']['C'], segment_updates=segment_updates)
    if follow:
        inputs['arms']['C']['follow'] = True
    return inputs


class LagFollow(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        env = mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_CPU_STEP_X': str(STEP_X),
                                           'FAKE_SLEEP': '0.01'})
        env.start()
        self.addCleanup(env.stop)
        for name, value in (('GUARD_WAIT', 0.0), ('GUARD_POLL', 0.0), ('GUARD_CEILING_POLL', 0.0)):
            p = mock.patch.object(chains, name, value)
            p.start()
            self.addCleanup(p.stop)

    def run_chain(self, name, follow, segments=3):
        (Path(self.tmp.name) / name).mkdir()
        node = Node(Path(self.tmp.name) / name)
        _, plan = chains.make_plan(jwrite(node.t / 'inputs.json', lag_inputs(node, name, 4, 600.0, follow)))
        node.guard(ceilings={'c1': segments})
        self.assertEqual(node.drive(plan, 'c1'), chains.EXIT_ROOM)
        return node, plan

    @staticmethod
    def documents(node, plan):
        """Every segment config and every receipt, with the node's directory replaced and wall-clock times dropped."""
        man = json.loads(Path(plan['chains']['c1']['manifest']).read_text())
        out = []
        for seg in man['segments']:
            docs = [json.loads(Path(seg['config']).read_text())]
            for it in sorted((Path(seg['root']) / 'iterations').glob('*/complete.json')):
                complete = json.loads(it.read_text())
                complete['update'].pop('sha256')
                docs.append(complete)
            doc = json.loads(json.dumps(docs, sort_keys=True).replace(node.t.as_posix(), '<node>'))
            for d in doc:
                d.get('chain_ledger', {}).pop('unix_seconds', None)
            out.append(doc)
        return out

    def test_a_followed_lag_chain_carries_its_lag_into_every_handed_config(self):
        p_node, p_plan = self.run_chain('plain', False)
        f_node, f_plan = self.run_chain('followed', True)
        rows = [(r['boundary'], r['after_state_sha256'], r.get('lag'))
                for r in retention.index(f_plan['chains']['c1']['manifest'])[1]]
        self.assertEqual(rows, [(r['boundary'], r['after_state_sha256'], r.get('lag'))
                                for r in retention.index(p_plan['chains']['c1']['manifest'])[1]])
        self.assertEqual([lag for _, _, lag in rows], [1] * 12)
        self.assertEqual(self.documents(f_node, f_plan), self.documents(p_node, p_plan))
        man = json.loads(Path(f_plan['chains']['c1']['manifest']).read_text())
        for s, seg in enumerate(man['segments']):
            cfg = json.loads(Path(seg['config']).read_text())
            if s == 0:  # the chain's start: no carry (the lag starts afresh from the parent)
                self.assertNotIn('collection_policy_lag_carry_v1', cfg)
            else:
                last = json.loads((Path(man['segments'][s - 1]['root']) / 'iterations' / '000003' /
                                   'complete.json').read_text())
                self.assertEqual(cfg['collection_policy_lag_carry_v1'], last['source'])
        commits = [r for r in chains.read_commits(f_node.root / 'chains' / 'c1')[0] if r['event'] == 'commit']
        self.assertEqual([r['trainer_run'] for r in commits], [0, 1, 2])  # one process ran all three


class LagIndexCache(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.node = Node(self.tmp.name)
        env = mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_SLEEP': '0'})
        env.start()
        self.addCleanup(env.stop)
        _, self.plan = chains.make_plan(jwrite(self.node.t / 'inputs.json',
                                               lag_inputs(self.node, 'cache', 2, 600.0)))
        self.arm = chains.load_arm(self.plan['arms']['C']['file']['path'])
        self.man_path = Path(self.plan['chains']['c1']['manifest'])
        self.ledger = self.node.ledger_source('c1')

    def segment(self):
        _, cfg_path, native = chains.current_segment(self.arm, json.loads(self.man_path.read_text()),
                                                     self.man_path, str(self.ledger))
        self.assertEqual(chains.run_trainer(self.arm, cfg_path)[0], 0)

    def test_the_cached_plan_keeps_what_the_list_plan_keeps(self):
        """Segments of two updates, a full-state stride of 4: after each segment the cached rolling plan (the
        supervise loop's) prunes exactly what the uncached one does, keeping 4k, the latest and each one's
        predecessor 4k - 1; then select reads the cached records as the list."""
        cache = retention.IndexCache(self.man_path)
        with mock.patch.object(retention, 'FULL_STRIDE', 4):
            for _ in range(6):
                self.segment()
                listed = retention.plan(self.man_path)
                cached = retention.plan(self.man_path, cache=cache)
                self.assertEqual(cached['checkpoints'], listed['checkpoints'])
                retention.apply(cached, self.node.t / 'retention.jsonl')
        chain, records = retention.index(self.man_path)
        present = {r['boundary'] for r in records if Path(r['checkpoint']['path']).exists()}
        # 10 too: 11 is in the newest segment (not yet prunable) and on disk, so its predecessor stays.
        self.assertEqual(present, {3, 4, 7, 8, 10, 11, 12})
        _, view = cache.refresh()
        self.assertIsInstance(view, retention.IndexView)
        for b in (6, 8, 12):
            spec = retention.select(chain, view, STEP_C * b)
            self.assertEqual(spec, retention.select(chain, records, STEP_C * b))
        self.assertEqual(retention.select(chain, records, STEP_C * 6)['replay']['from']['boundary'], 4)
        self.assertEqual(retention.behaviour_predecessors(view, {8, 12, 1}), {7, 11})

    def test_a_lag_chain_is_neither_carried_nor_re_pinned(self):
        self.segment()
        man = json.loads(self.man_path.read_text())
        self.man_path.write_text(json.dumps(dict(man, launched_unix=time.time())))
        out = self.node.t / 'carry'
        with self.assertRaisesRegex(chains.Stop, 'collection_policy_lag_v1 chain is not carried'):
            chains.make_carry(self.man_path, 2, out / 'objects', out / 'carry.json')
        man = json.loads(self.man_path.read_text())
        trainer = man['recipe']['trainer_sha256']
        req = {'schema': chains.REPIN_SCHEMA, 'chain': 'c1', 'id': 'r1', 'guards': True, 'from_sha256': trainer,
               'to_sha256': '0' * 64, 'boundary': 2, 'segment': 1}
        with self.assertRaisesRegex(chains.Stop, 'collection_policy_lag_v1 chain is not re-pinned'):
            chains.check_repin_request(req, 'c1', man)


class ReplayAttempt(unittest.TestCase):
    """Review: supervise's endpoint replay runs one prepared attempt per directory. The config is derived first; the
    old attempt (its record and spec.json first, then exit, receipt, launch record and output) is invalidated before
    the new config is published; an attempt record pinning spec.json and config.json comes last; an exit counts only
    for the config it ran. So a refused config, a stop between the writes, or a round-1 directory with a different
    start or a stale exit or receipt never launches a mismatched pair or skips the repaired launch."""

    SPEC64 = {'endpoint_boundary': 65, 'replay': {'from': {'boundary': 64}, 'updates': 1, 'expected': []}}
    SPEC0 = {'endpoint_boundary': 65, 'replay': {'from': {'boundary': 0}, 'updates': 65, 'expected': []}}

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.cdir = Path(self.tmp.name) / 'chains' / 'x1'
        self.cdir.mkdir(parents=True)
        self.rdir = self.cdir / 'replay' / 'b000000065'
        self.info = {'path': self.cdir / 'chain.json', 'chain': {'chain': 'x1'}, 'records': [], 'name': 'x1'}
        self.plan = {'chains': {'x1': {'arm': 'X8'}}}
        self.spec, self.configs = self.SPEC0, []
        self.launch = mock.Mock(return_value='launched')

        def replay_config(chain, spec, out):
            result = self.configs.pop(0) if self.configs else {'from': spec['replay']['from']['boundary']}
            if isinstance(result, BaseException):
                raise result
            return result
        patches = [mock.patch.object(retention, 'select', side_effect=lambda *a: self.spec),
                   mock.patch.object(retention, 'snapshots', return_value={}),
                   mock.patch.object(retention, 'load_chain', return_value={}),
                   mock.patch.object(retention, 'replay_config', side_effect=replay_config),
                   mock.patch.object(retention, 'verify_replay', return_value={'equal': True}),
                   mock.patch.object(chains, 'ledger_at', return_value=1),
                   mock.patch.object(chains, 'launch_replay', self.launch)]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)

    def select(self):
        return chains.select_endpoint(self.plan, 'p', self.info, 65, {})

    def files(self):
        return sorted(p.name for p in self.rdir.iterdir()) if self.rdir.exists() else []

    def round1(self, exit_doc=None, receipt=True):
        """A directory as the round-1 tree left it: spec.json and config.json of a start at 64, no attempt record,
        maybe an exit and a receipt, and replay output."""
        jwrite(self.rdir / 'spec.json', self.SPEC64)
        jwrite(self.rdir / 'config.json', {'from': 64})
        if exit_doc is not None:
            jwrite(self.rdir / 'EXIT.json', exit_doc)
        if receipt:
            jwrite(self.rdir / 'RECEIPT.json', {'equal': True})
        jwrite(self.rdir / 'native' / 'iterations' / '000000' / 'complete.json', {})

    def assert_prepared(self, start):
        doc = json.loads((self.rdir / chains.REPLAY_PREPARED).read_text())
        self.assertEqual(doc, {'spec_sha256': chains.sha(self.rdir / 'spec.json'),
                               'config_sha256': chains.sha(self.rdir / 'config.json')})
        self.assertEqual(json.loads((self.rdir / 'spec.json').read_text())['replay']['from']['boundary'], start)
        self.assertEqual(json.loads((self.rdir / 'config.json').read_text()), {'from': start})

    def test_a_refused_config_leaves_no_attempt_and_the_next_pass_prepares_it(self):
        self.configs = [SystemExit('stop: the lag carry of a run from boundary 64 differs from its pin')]
        with self.assertRaises(SystemExit):
            self.select()
        self.assertEqual(self.files(), ['REPLAY.lock'])
        self.launch.assert_not_called()
        self.assertEqual(self.select(), 'pending (launched)')
        self.assert_prepared(0)
        self.launch.assert_called_once()

    def test_a_repair_cut_between_its_writes_is_prepared_again(self):
        """Round 1 left a start at 64 with a stale exit and receipt; the repair derives a start at 0 and is cut after
        the new config and before spec.json, then after spec.json and before the attempt record. Neither cut leaves
        an attempt (nothing launches), and the next pass prepares the start at 0 with no stale record or output."""
        real_write = chains.write
        for cut_before in ('spec.json', chains.REPLAY_PREPARED):
            with self.subTest(cut_before=cut_before):
                self.round1(exit_doc={'exit': 0, 'unix': 1.0})

                def cutting(path, doc):
                    if Path(path).name == cut_before:
                        raise KeyboardInterrupt('stopped between the writes')
                    return real_write(path, doc)
                with mock.patch.object(chains, 'write', side_effect=cutting):
                    with self.assertRaises(KeyboardInterrupt):
                        self.select()
                self.assertIsNone(chains.replay_prepared(self.rdir))
                self.assertFalse((self.rdir / chains.REPLAY_PREPARED).exists())
                self.assertEqual(json.loads((self.rdir / 'config.json').read_text()), {'from': 0})
                if cut_before == 'spec.json':  # the old spec went before the new config was published
                    self.assertFalse((self.rdir / 'spec.json').exists())
                for stale in ('EXIT.json', 'RECEIPT.json', 'native'):
                    self.assertFalse((self.rdir / stale).exists(), stale)
                self.launch.assert_not_called()
                self.assertEqual(self.select(), 'pending (launched)')
                self.assert_prepared(0)
                self.launch.assert_called_once()
                self.launch.reset_mock()
                for p in sorted(self.rdir.rglob('*'), reverse=True):
                    p.rmdir() if p.is_dir() else p.unlink()

    def test_a_round1_exit_or_receipt_does_not_skip_the_repaired_launch(self):
        for exit_doc, receipt in (({'exit': 0, 'unix': 1.0}, False), ({'exit': 0, 'unix': 1.0}, True),
                                  (None, True)):
            with self.subTest(exit=exit_doc is not None, receipt=receipt):
                self.round1(exit_doc=exit_doc, receipt=receipt)
                self.assertEqual(self.select(), 'pending (launched)')  # not selected on the stale records
                self.assert_prepared(0)
                self.assertEqual(self.files(), sorted([chains.REPLAY_PREPARED, 'REPLAY.lock', 'config.json',
                                                       'spec.json']))
                self.assertFalse((self.cdir / 'SELECTED.json').exists())
                self.launch.reset_mock()
                for p in sorted(self.rdir.rglob('*'), reverse=True):
                    p.rmdir() if p.is_dir() else p.unlink()

    def test_an_exit_counts_only_for_the_config_it_ran(self):
        self.assertEqual(self.select(), 'pending (launched)')
        config_sha = chains.sha(self.rdir / 'config.json')
        for stale in ({'exit': 0, 'unix': 1.0}, {'exit': 0, 'unix': 1.0, 'config_sha256': '0' * 64}):
            jwrite(self.rdir / 'EXIT.json', stale)
            jwrite(self.rdir / 'RECEIPT.json', {'equal': True})
            self.assertEqual(self.select(), 'pending (launched)')
            self.assertFalse((self.rdir / 'EXIT.json').exists())
            self.assertFalse((self.rdir / 'RECEIPT.json').exists())
        self.assertEqual(self.launch.call_count, 3)
        jwrite(self.rdir / 'EXIT.json', {'exit': 0, 'unix': 1.0, 'config_sha256': config_sha})
        selected = self.select()
        self.assertEqual((selected['kind'], selected['spec']), ('replay', self.SPEC0))
        self.assertEqual(self.launch.call_count, 3)

    def test_an_unprepared_directory_with_a_running_replay_is_left_alone(self):
        self.round1(exit_doc=None, receipt=False)
        held = chains.lock(self.rdir / 'REPLAY.lock')
        try:
            self.assertEqual(self.select(), 'pending (running)')
        finally:
            chains.unlock(held)
        self.assertEqual(json.loads((self.rdir / 'spec.json').read_text()), self.SPEC64)  # untouched while it runs
        self.assertTrue((self.rdir / 'native').exists())
        self.launch.assert_not_called()

    def test_replay_cmd_names_the_config_it_ran(self):
        jwrite(self.rdir / 'config.json', {'from': 0})
        plan = {'trainer': {}, 'root': self.tmp.name, 'chains': {}}
        with mock.patch.object(chains, 'load_plan', return_value=plan), \
                mock.patch.object(chains, 'run_trainer', return_value=(0, False)):
            self.assertEqual(chains.replay_cmd(mock.Mock(plan='p', dir=str(self.rdir))), 0)
        exited = json.loads((self.rdir / 'EXIT.json').read_text())
        self.assertEqual(exited['config_sha256'], chains.sha(self.rdir / 'config.json'))


@unittest.skipUnless(sys.platform.startswith('linux'), 'scratch segments are Linux only (rename onto an empty directory)')
class LagScratch(test_w5_scratch_short.ShortScratchSegments):
    """test_w5_scratch_short's harness on a lag base: the scratch chain persists each segment's two newest states,
    and rolling retention then leaves exactly the kept states and their behaviour predecessors."""

    def chain(self, name, length, scratch, segments, follow=False, persist_sync=None):
        (Path(self.tmp.name) / name).mkdir()
        node = Node(Path(self.tmp.name) / name)
        inputs = lag_inputs(node, 'short', length, segments - 0.5, follow)
        if scratch:
            inputs['scratch_root'] = (node.t / 'shm').as_posix()
            inputs['arms']['C']['scratch'] = True
            if persist_sync:
                inputs['arms']['C']['persist_sync'] = persist_sync
        _, plan = chains.make_plan(jwrite(node.t / 'inputs-short.json', inputs))
        node.guard(ceilings={'c1': 10**6})
        return node, plan, [time.time()]

    def drive(self, node, plan, wall, held=None):
        run = chains.Follower.run

        def run_segment(follower, *args, **kwargs):
            self.prune(node, plan)
            if held is not None:
                latest, states = self.held(plan)
                held[latest] = states
            result = run(follower, *args, **kwargs)
            wall[0] += 1.0
            return result

        with mock.patch.object(chains.Follower, 'run', autospec=True, side_effect=run_segment):
            return super().drive(node, plan, wall, held)

    def kept(self, latest):
        kept = super().kept(latest)
        return kept | {b - 1 for b in kept if b >= 2}

    def check_held(self, length, s_held, p_held):
        """As the harness's, with the lag: the scratch chain holds the kept states and their predecessors; the plain
        chain also holds its last segment and that segment's first predecessor (the state before it)."""
        self.assertEqual(sorted(s_held), sorted(p_held))
        for latest in sorted(s_held):
            if not latest:
                continue
            kept = self.kept(latest)
            self.assertEqual(set(s_held[latest]), kept, latest)
            self.assertEqual(set(p_held[latest]), kept | set(range(max(1, latest - length), latest + 1)), latest)
            self.assertEqual({b: s_held[latest][b] for b in kept}, {b: p_held[latest][b] for b in kept}, latest)

    def test_every_boundary_and_retention_decision_matches_the_plain_chain(self):
        length, updates = 4, 2 * test_w5_scratch_short.LONG
        segments = updates // length
        p_node, p_plan, p_held = self.plain(length, segments)
        for name, follow, persist_sync in (('scratch', False, None), ('followed', True, None),
                                           ('syncfs', True, 'syncfs')):
            with self.subTest(name):
                s_node, s_plan, s_wall = self.chain(name, length, True, segments, follow, persist_sync)
                s_held = {}
                self.assertEqual(self.drive(s_node, s_plan, s_wall, s_held), 0)
                self.assertEqual(self.finish(s_node, s_plan, s_held), updates)
                self.assertEqual(self.records(s_node, s_plan), self.records(p_node, p_plan))
                self.check_held(length, s_held, p_held)
                self.assertIn(63, s_held[test_w5_scratch_short.LONG])  # 64's predecessor, kept beside it
                self.assertNotIn(63, s_held[updates])

    def test_interruptions_around_promotion_and_the_commit_line(self):
        self.skipTest('covered by test_w5_scratch_short without the lag')

    def test_restart_inside_an_unfinished_short_segment(self):
        self.skipTest('covered by test_w5_scratch_short without the lag')


if __name__ == '__main__':
    unittest.main()
