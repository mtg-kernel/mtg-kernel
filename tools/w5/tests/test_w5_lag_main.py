"""mtg-kernel `collection_policy_lag_v1` through main's chain features with the stand-in trainer's lag model: a
followed chain (one trainer process, `follow`) carries the lag into each handed config and reaches the plain lag
chain's states and records; rolling retention through the supervise loop's index cache keeps each kept state's
behaviour predecessor, as the list form does; a carried chain, a re-pin and endpoint replay refuse a lag chain
by name. On Linux a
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

    def test_sixteen_update_configs_match_the_copying_builder_and_standard_encoder(self):
        # A short schedule repeats slots within one segment. A longer one wraps between segments.
        for size in (3, 19):
            with self.subTest(size=size), tempfile.TemporaryDirectory() as tmp:
                node = Node(tmp)
                inputs = lag_inputs(node, 'lag16', 16, 600.0, follow=True)
                base = chains.read(inputs['arms']['C']['base'])
                base['iterations'] = [base_doc()['iterations'][0] for _ in range(size)]
                for i, item in enumerate(base['iterations']):
                    for entry in item['episodes']:
                        # Distinct registered/selected, reverse insertion order, repeated decks and escaped text.
                        entry['episode'].update(selected=[{'mainboard': [i, 1], 'sideboard': []}],
                                                registered=[{'label': 'A\n"B\\\u03b1', 'mainboard': [2, 3]}])
                jwrite(inputs['arms']['C']['base'], base)
                _, plan = chains.make_plan(jwrite(node.t / 'inputs.json', inputs))
                node.guard(ceilings={'c1': 2})
                self.assertEqual(node.drive(plan, 'c1'), chains.EXIT_ROOM)
                man = chains.read(plan['chains']['c1']['manifest'])
                self.assertEqual(len(man['segments']), 2)
                ledger = node.root / 'state' / 'c1' / 'ledger-source.json'
                parent = chains.read(node.b512)
                original = json.dumps(base)
                for s, seg in enumerate(man['segments']):
                    expected = chains.xact.build_config(base, parent, seg['root'], man['seed_root'], 16 * s, 16,
                                                        1, ledger_source=ledger)
                    if s:
                        previous = man['segments'][s - 1]['root']
                        expected['initial_source'] = chains.next_source(previous)
                        expected['collection_policy_lag_carry_v1'] = chains.next_carry(previous)
                    raw = (json.dumps(expected, indent=1, sort_keys=True) + '\n').encode()
                    self.assertEqual((chains.segment_json(expected) + '\n').encode(), raw)
                    self.assertEqual(Path(seg['config']).read_bytes(), raw)
                self.assertEqual(json.dumps(base), original)
                self.assertEqual(chains.read(inputs['arms']['C']['base']), base)

    def test_deck_marker_in_other_fields_keeps_the_original_bytes(self):
        doc = base_doc()
        episode = doc['iterations'][0]['episodes'][0]['episode']
        episode.update(registered=[{'label': '__w5_deck_array__'}], selected=[], label='__w5_deck_array__')
        expected = json.dumps(doc, indent=1, sort_keys=True)
        self.assertEqual(chains.segment_json(doc), expected)
        self.assertEqual(json.dumps(doc, indent=1, sort_keys=True), expected)

    def test_failed_config_sync_and_unfinished_segment_restart(self):
        node = Node(self.tmp.name)
        inputs = lag_inputs(node, 'restart', 16, 600.0)
        _, plan = chains.make_plan(jwrite(node.t / 'inputs.json', inputs))
        arm = chains.load_arm(plan['arms']['C']['file']['path'])
        manifest = Path(plan['chains']['c1']['manifest'])
        ledger = node.ledger_source('c1')

        def resume():
            return chains.current_segment(arm, chains.read(manifest), manifest, ledger)

        with mock.patch.object(chains.os, 'fsync', side_effect=OSError('sync failed')), \
                self.assertRaisesRegex(OSError, 'sync failed'):
            resume()
        self.assertFalse((manifest.parent / 'segments' / 'seg-00000.json').exists())
        self.assertEqual(chains.read(manifest)['segments'], [])
        s, path, native = resume()
        self.assertEqual(resume(), (s, path, native))
        self.assertEqual(len(chains.read(manifest)['segments']), 1)
        cfg = chains.read(path)
        cfg['iterations'][0]['episodes'][0]['episode']['seed'] += 1
        jwrite(path, cfg)
        with self.assertRaisesRegex(chains.Stop, 'differs from the segment config'):
            resume()


class LagConfigRead(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.path = self.root / 'seg-00000.json'

    def test_only_exact_new_bytes_skip_the_parse(self):
        node = Node(self.root)
        inputs = lag_inputs(node, 'snapshot', 16, 600.0)
        base = chains.read(inputs['arms']['C']['base'])
        # A deck marker collision must keep the ordinary sorted JSON and the correct lag value.
        base['iterations'][0]['episodes'][0]['episode'].update(
            registered=[{'name': 'A"\n\u03b1'}], label='__w5_deck_array__')
        jwrite(inputs['arms']['C']['base'], base)
        _, plan = chains.make_plan(jwrite(node.t / 'inputs.json', inputs))
        arm = chains.load_arm(plan['arms']['C']['file']['path'])
        manifest = Path(plan['chains']['c1']['manifest'])
        ledger = node.ledger_source('c1')

        def prepare(snapshot):
            return chains.current_segment(arm, chains.read(manifest), manifest, ledger, lag_snapshot=snapshot)

        fresh = chains.Lag16Snapshot()
        s, path, native = prepare(fresh)
        cfg = chains.read(path)
        raw = (json.dumps(cfg, indent=1, sort_keys=True) + '\n').encode()
        self.assertEqual(path.read_bytes(), raw)
        self.assertEqual(fresh.raw, raw)
        with mock.patch.object(json, 'loads', side_effect=AssertionError('unnecessary parse')), \
                mock.patch.object(chains, 'Reaper') as reaper, \
                mock.patch.object(chains, 'run_trainer', return_value=(0, False)):
            chains.run_reaped(arm, path, None, self.root, native, lag_snapshot=fresh)
            reaper.assert_called_once_with(native, None, True)
        self.assertIsNone(fresh.raw)
        restarted = chains.Lag16Snapshot()
        self.assertEqual(prepare(restarted), (s, path, native))
        self.assertIsNone(restarted.raw)
        self.assertTrue(restarted.lagged(path))
        self.assertEqual(len(chains.read(manifest)['segments']), 1)

    def test_same_size_replacement_and_invalid_json_are_read_from_disk(self):
        doc = dict(base_doc(), collection_policy_lag_v1=1, note='collection_policy_lag_v1')
        snapshot = chains.Lag16Snapshot()
        chains.write(self.path, doc, encode=snapshot.encode)
        replacement = snapshot.raw.replace(b'"collection_policy_lag_v1": 1', b'"collection_policy_lag_v1": 0')
        self.path.write_bytes(replacement)
        self.assertFalse(snapshot.lagged(self.path))
        chains.write(self.path, doc, encode=snapshot.encode)
        self.path.write_bytes(snapshot.raw[:-2])
        with self.assertRaises(json.JSONDecodeError):
            snapshot.lagged(self.path)

    def test_limit_and_archive_round_trip(self):
        limit = 16 * 1024 * 1024
        doc = dict(base_doc(), collection_policy_lag_v1=1, pad='')
        doc['pad'] = 'x' * (limit - len(json.dumps(doc, indent=1, sort_keys=True)) - 1)
        snapshot = chains.Lag16Snapshot()
        chains.write(self.path, doc, encode=snapshot.encode)
        self.assertEqual(len(snapshot.raw), limit)
        pin = chains.pin(self.path)
        self.assertTrue(snapshot.lagged(self.path))
        raw = self.path.read_bytes()
        compact = (json.dumps(doc, sort_keys=True, separators=(',', ':')) + '\n').encode()
        self.assertEqual(json.loads(compact), doc)
        self.assertNotEqual(compact, raw)
        with mock.patch.object(chains.os, 'replace', side_effect=OSError('interrupted')), \
                self.assertRaisesRegex(OSError, 'interrupted'):
            chains.compress_config(self.path)
        self.assertEqual(chains.pin(self.path), pin)
        chains.compress_config(self.path)
        self.assertEqual(chains.config_bytes(self.path), raw)
        self.assertEqual(retention.read_config(self.path), doc)
        self.assertEqual(chains.compress_config(self.path), 0)
        doc['pad'] += 'x'
        chains.write(self.path, doc, encode=snapshot.encode)
        self.assertEqual(self.path.stat().st_size, limit + 1)
        self.assertIsNone(snapshot.raw)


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
        for b in (8, 12):  # kept endpoints beside their intact predecessors
            spec = retention.select(chain, view, STEP_C * b)
            self.assertEqual(spec, retention.select(chain, records, STEP_C * b))
            self.assertIsNone(spec['replay'])
        for form in (view, records):  # 6 would need a replay: refused in this release
            with self.assertRaisesRegex(SystemExit, 'not supported in this release'):
                retention.select(chain, form, STEP_C * 6)
        self.assertEqual(retention.arm_lag(chain), retention.LAG)
        self.assertEqual(retention.behaviour_predecessors({8, 12, 1}, True), {7, 11})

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


class LagEndpointReplay(unittest.TestCase):
    """Endpoint replay of a lag chain is not supported in this release: supervise's endpoint selection
    (chains.select_endpoint, reached only through a pair's finalization) refuses it by name before it writes
    anything, while a kept endpoint beside its intact predecessor is selected as before."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.node = Node(self.tmp.name)
        env = mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_SLEEP': '0'})
        env.start()
        self.addCleanup(env.stop)
        self.path, self.plan = chains.make_plan(jwrite(self.node.t / 'inputs.json',
                                                       lag_inputs(self.node, 'sel', 2, 600.0)))
        arm = chains.load_arm(self.plan['arms']['C']['file']['path'])
        self.man_path = Path(self.plan['chains']['c1']['manifest'])
        ledger = self.node.ledger_source('c1')
        for _ in range(4):
            _, cfg_path, _ = chains.current_segment(arm, json.loads(self.man_path.read_text()), self.man_path,
                                                    str(ledger))
            self.assertEqual(chains.run_trainer(arm, cfg_path)[0], 0)
        with mock.patch.object(retention, 'FULL_STRIDE', 4):
            retention.apply(retention.plan(self.man_path), self.node.t / 'retention.jsonl')

    def info(self):
        chain, records = retention.index(self.man_path)
        return {'path': self.man_path, 'chain': chain, 'records': records, 'name': 'c1'}

    def tree(self):
        return sorted(p.as_posix() for p in self.node.t.rglob('*'))

    def test_a_lag_replay_request_is_refused_and_nothing_is_written(self):
        info = self.info()
        self.assertFalse(Path(info['records'][4]['checkpoint']['path']).exists())  # boundary 5 is pruned
        before = self.tree()
        with mock.patch.object(chains, 'launch_replay') as launch, \
                self.assertRaisesRegex(SystemExit, 'not supported in this release'):
            chains.select_endpoint(self.plan, self.path, info, 5, {'headroom': 10**12})
        launch.assert_not_called()
        self.assertEqual(self.tree(), before)  # no replay folder, spec, config or SELECTED.json
        self.assertFalse((self.man_path.parent / 'replay').exists())
        self.assertFalse((self.man_path.parent / 'SELECTED.json').exists())

    def test_rows_without_lag_still_make_a_lag_chain(self):
        """Index rows written without `lag` (by main's indexer) do not make a lag chain's replay possible: the chain's
        configs decide, and select_endpoint refuses before it writes anything."""
        cache = retention.index_path(self.man_path)
        rows = [json.loads(line) for line in cache.read_text(encoding='utf-8').splitlines()]
        self.assertTrue(all(r.get('lag') for r in rows))
        with open(cache, 'w', encoding='utf-8', newline='\n') as f:
            for row in rows:
                row.pop('lag', None)
                f.write(json.dumps(row) + '\n')
        info = self.info()
        self.assertFalse(any('lag' in r for r in info['records']))
        before = self.tree()
        with mock.patch.object(chains, 'launch_replay') as launch, \
                self.assertRaisesRegex(SystemExit, 'not supported in this release'):
            chains.select_endpoint(self.plan, self.path, info, 5, {'headroom': 10**12})
        launch.assert_not_called()
        self.assertEqual(self.tree(), before)

    def test_r7_a_saved_lag_selection_is_checked_again(self):
        """Round 7 item 4: a saved SELECTED.json of a lag chain is returned only while its endpoint and predecessor
        still stand; with the predecessor gone it is refused, as a fresh selection would be."""
        info = self.info()
        sel = chains.select_endpoint(self.plan, self.path, info, 8, {'headroom': 10**12})
        self.assertEqual((sel['boundary'], sel['kind']), (8, 'checkpoint'))
        self.assertEqual(chains.select_endpoint(self.plan, self.path, self.info(), 8, {'headroom': 10**12}), sel)
        Path(info['records'][6]['checkpoint']['path']).unlink()  # the predecessor 7
        before = self.tree()
        with self.assertRaisesRegex(SystemExit, 'not supported in this release'):
            chains.select_endpoint(self.plan, self.path, self.info(), 8, {'headroom': 10**12})
        self.assertEqual(self.tree(), before)

    def test_r7_a_staged_replay_refuses_a_lag_chain_before_its_lock(self):
        """Round 7 item 5: the detached _replay checks the chain it was staged for (CHAIN.json: manifest path and
        digest) and the chain's pinned arm before it takes REPLAY.lock or runs anything."""
        rdir = self.man_path.parent / 'replay' / 'b000000005'
        jwrite(rdir / 'spec.json', {'endpoint_boundary': 5, 'replay': {'updates': 5}})
        jwrite(rdir / 'config.json', {'iterations': []})
        args = mock.Mock(plan=str(self.path), dir=str(rdir))
        for binding, why in ((None, 'not supported in this release'),
                             ({'path': self.man_path.as_posix(), 'sha256': '0' * 64}, 'chain changed'),
                             ({'path': self.man_path.as_posix(), 'sha256': chains.sha(self.man_path)},
                              'not supported in this release')):
            with self.subTest(binding=binding is not None and binding['sha256'][:4]):
                if binding is not None:
                    jwrite(rdir / chains.REPLAY_CHAIN, binding)
                with mock.patch.object(chains, 'run_trainer') as trainer, \
                        self.assertRaisesRegex((SystemExit, chains.Stop), why):
                    chains.replay_cmd(args)
                trainer.assert_not_called()
                self.assertFalse((rdir / 'REPLAY.lock').exists())
                self.assertFalse((rdir / 'EXIT.json').exists())

    def test_r7_the_look_keeps_a_snapshot_boundarys_predecessor(self):
        """Round 7 item 3, the look: on a lag chain, protected_paths keeps the predecessor of every weights
        snapshot boundary too."""
        info = dict(self.info())
        rec = {r['boundary']: r for r in info['records']}
        snap = self.node.t / 'snap-6.bin'
        snap.write_bytes(b'weights')
        retention.snapshot_index_path(self.man_path).write_text(json.dumps(
            {'boundary': 6, 'path': snap.as_posix(), 'sha256': chains.sha(snap), 'parameters_sha256': 'p',
             'cut_from_state_sha256': rec[6]['after_state_sha256']}) + '\n')
        keep = chains.protected_paths(info, set())
        self.assertIn(rec[5]['checkpoint']['path'], keep)
        self.assertNotIn(rec[4]['checkpoint']['path'], keep)

    def test_an_old_format_plan_refuses_on_a_lag_chain(self):
        """A plan document without the arm record (written before it) is refused before the log or any file."""
        rec = {r['boundary']: r for r in self.info()['records']}
        seven = Path(rec[7]['checkpoint']['path'])  # 8's predecessor, kept
        self.assertTrue(seven.exists())
        old = {'schema': 'w5-retention-plan/v1', 'chain': 'c1', 'arm': 'C', 'checkpoints': [
            {'boundary': 7, 'path': seven.as_posix(), 'sha256': rec[7]['checkpoint']['sha256'], 'bytes': 1}],
            'trajectories': []}
        log = self.node.t / 'old-plan.jsonl'
        before = self.tree()
        with self.assertRaisesRegex(SystemExit, 'made before this version'):
            retention.apply(old, log)
        self.assertEqual(self.tree(), before)
        self.assertFalse(log.exists())
        self.assertTrue(seven.exists())

    def test_r8_a_saved_selection_needs_the_same_artifact(self):
        """Round 8 item 1: a saved checkpoint selection whose checkpoint is gone is refused even when a weights
        snapshot of the same boundary now stands beside the intact predecessor: a fresh select gives another
        artifact."""
        info = self.info()
        sel = chains.select_endpoint(self.plan, self.path, info, 8, {'headroom': 10**12})
        self.assertEqual(sel['kind'], 'checkpoint')
        rec = {r['boundary']: r for r in info['records']}
        snap = self.node.t / 'snap-8.bin'
        snap.write_bytes(b'weights')
        retention.snapshot_index_path(self.man_path).write_text(json.dumps(
            {'boundary': 8, 'path': snap.as_posix(), 'sha256': chains.sha(snap), 'parameters_sha256': 'p',
             'cut_from_state_sha256': rec[8]['after_state_sha256']}) + '\n')
        self.assertEqual(chains.select_endpoint(self.plan, self.path, self.info(), 8, {'headroom': 10**12}), sel)
        Path(rec[8]['checkpoint']['path']).unlink()
        with self.assertRaisesRegex(chains.Stop, 'no longer stands'):
            chains.select_endpoint(self.plan, self.path, self.info(), 8, {'headroom': 10**12})

    def test_r8_a_bound_replay_reads_its_manifest_once(self):
        """Round 8 item 2: a bound replay digests and decides from one read of the manifest. A manifest removed
        right after a digest is taken cannot turn the decision plain; a bound replay whose manifest is gone
        refuses."""
        rdir = self.man_path.parent / 'replay' / 'b000000005'
        jwrite(rdir / 'spec.json', {'endpoint_boundary': 5, 'replay': {'updates': 5}})
        jwrite(rdir / 'config.json', {'iterations': []})
        jwrite(rdir / chains.REPLAY_CHAIN, {'path': self.man_path.as_posix(), 'sha256': chains.sha(self.man_path)})
        kept = self.man_path.read_bytes()
        real_sha = chains.sha

        def digest_then_remove(path):
            out = real_sha(path)
            if Path(path) == self.man_path:
                self.man_path.unlink()  # gone after its digest
            return out
        args = mock.Mock(plan=str(self.path), dir=str(rdir))
        with mock.patch.object(chains, 'sha', digest_then_remove), \
                mock.patch.object(chains, 'run_trainer', return_value=(0, False)) as trainer, \
                self.assertRaisesRegex(SystemExit, 'not supported in this release'):
            chains.replay_cmd(args)
        trainer.assert_not_called()
        self.assertFalse((rdir / 'REPLAY.lock').exists())
        if self.man_path.exists():
            self.man_path.unlink()
        with mock.patch.object(chains, 'run_trainer') as trainer, \
                self.assertRaisesRegex(chains.Stop, 'no readable manifest'):
            chains.replay_cmd(args)
        trainer.assert_not_called()
        self.man_path.write_bytes(kept)

    def test_a_kept_lag_endpoint_is_selected_as_before(self):
        info = self.info()
        sel = chains.select_endpoint(self.plan, self.path, info, 8, {'headroom': 10**12})
        self.assertEqual((sel['boundary'], sel['kind']), (8, 'checkpoint'))
        self.assertFalse((self.man_path.parent / 'replay').exists())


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
