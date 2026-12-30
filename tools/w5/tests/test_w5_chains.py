"""W5 chain controller (tools/w5/chains.py) on any OS with a stand-in trainer (fake_trainer.py): plan rules and
pins, the in-box driver's segments, C wall, stop at R_i, restarts, STOP and the byte guard, the pair decisions,
and a pair's selection with a replay, the PRUNE manifest and the hold folder. The real cgroup path (w5box) runs in
chains_acceptance.py on Ubuntu."""
import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import chains  # noqa: E402
import retention  # noqa: E402
import w5box  # noqa: E402

FAKE = HERE / 'fake_trainer.py'
CONTAINER = HERE / 'fake_container.py'
STEP_C, STEP_X = 1_000_000, 3_000_000


def jwrite(path, doc):
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_text(json.dumps(doc), encoding='utf-8')
    return Path(path)


def dose(t, name):
    ck = Path(t) / f'{name}.ckpt'
    ck.write_text(f'{name} weights')
    return jwrite(Path(t) / f'{name}-dose.json', {'source': {'checkpoint': chains.pin(ck), 'play_import': {
        'path': '/imports/flat-v4.json', 'sha256': '1' * 64}}})


def s_dose(t, name):
    """An S source at its initial train state (XS's parent): no checkpoint, the pin is `s_learner.initial`."""
    st = Path(t) / f'{name}.bin'
    st.write_text(f'{name} S state')
    return jwrite(Path(t) / f'{name}-dose.json', {'source': {'checkpoint': None, 'play_import': {
        'path': '/imports/flat-v4.json', 'sha256': '1' * 64},
        's_learner': {'schema': 'w5-s-learner/v1', 'initial': chains.pin(st)}}})


def base_doc(kinds=('current', 'fixed')):
    return {'schema': 'test-base', 'opponents': [{'id': 'd6107922'}], 'iterations': [
        {'episodes': [{'episode': {'learner_seat': s}, 'opponent': {'kind': k}} for s, k in enumerate(kinds)]}]}


class Node:
    """A node root with inputs for a plan."""

    def __init__(self, tmp, boxes=4):
        self.t = Path(tmp)
        self.root = self.t / 'node'
        self.b512, self.s0 = dose(self.t, 'b512'), s_dose(self.t, 's0')
        self.base = jwrite(self.t / 'base.json', base_doc())
        topology = {'online': list(range(boxes)), 'domains': [[[i] for i in range(boxes)]]}
        self.layout = jwrite(self.t / 'layout.json', dict(w5box.compute_layout(topology, 1, 0), host_class='test'))
        self.frozen = jwrite(self.t / 'FROZEN.json', {'w5': 'frozen constants'})

    def inputs(self, stage, chain_specs, label=None, **extra):
        arm = {'parent': str(self.b512), 'workers': 1, 'memory_max_bytes': 1 << 30, 'bytes_per_update': 1000}
        doc = {'schema': chains.INPUTS_SCHEMA, 'stage': stage, 'node': 'node1', 'root': self.root.as_posix(),
               'cgroup_root': (self.t / 'cgroup').as_posix(), 'isolation': 'none', 'host_class': 'test',
               'layout': str(self.layout), 'python': sys.executable, 'trainer': str(FAKE),
               'container_tool': str(CONTAINER), 'base': str(self.base), 'frozen': str(self.frozen),
               'arms': {'C': dict(arm, segment_updates=4), 'F': dict(arm, segment_updates=2),
                        'X8': dict(arm, segment_updates=3, budget=16384, coefficient=0.5, dose='primary'),
                        'XS': dict(arm, parent=str(self.s0), segment_updates=3, budget=16384, coefficient=0.7,
                                   dose='primary')},
               'chains': chain_specs}
        if label:
            doc['label'] = label
        doc.update(extra)
        return jwrite(self.t / f'inputs-{label or stage}.json', doc)

    def plan(self, stage, chain_specs, **extra):
        if stage != '0':
            extra.setdefault('r_nom_usec', 10**9)
        path, plan = chains.make_plan(self.inputs(stage, chain_specs, **extra))
        return path, plan

    def stage0(self, c_wall=1.5, **extra):
        return self.plan('0', {'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/q1'},
                               'x1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/q1'},
                               'f2': {'arm': 'F', 'slot': 2, 'seed_root': 'w5/qf2'}},
                         c_wall_seconds=c_wall, **extra)

    def ledger_source(self, name, stop=None, closed=0):
        state = self.root / 'state' / name
        stat = state / 'cpu.stat'
        if not stat.exists():
            stat.parent.mkdir(parents=True, exist_ok=True)
            stat.write_text('usage_usec 0\n')
        doc = {'schema': 'w5-chain-ledger-source/v1', 'closed_usec': closed, 'instance': 0,
               'cpu_stat': stat.as_posix()}
        if stop is not None:
            doc['stop_at_usec'] = stop
        return jwrite(state / 'ledger-source.json', doc)

    def guard(self, ok=True, ceilings=None):
        jwrite(self.root / 'GUARD.json', {'ok': ok, 'unix': time.time(), 'used_bytes': 0, 'cap_bytes': 1,
                                          'ceilings': ceilings or {'c1': 10**6, 'x1': 10**6}, 'headroom': 10**15})

    def ledger(self, name, *events):
        led = w5box.Ledger(self.root / 'state' / name / 'ledger.jsonl')
        (self.root / 'state' / name / 'control').mkdir(parents=True, exist_ok=True)
        for event in events:
            if event == 'open':
                led.append({'event': 'open', 'instance': 0, 'base_usec': 0, 'cgroup': 'x', 'cgroup_inode': 0,
                            'manifest_sha256': '0'})
            else:
                led.append({'event': 'close', 'instance': 0, 'final_usec': 0, 'closed_total_usec': 0})

    def drive(self, plan, name):
        c = plan['chains'][name]
        source = self.root / 'state' / name / 'ledger-source.json'
        if not source.exists():
            self.ledger_source(name)
        return chains.main(['_drive', '--arm-file', plan['arms'][c['arm']]['file']['path'], '--chain', name,
                            '--seed-root', c['seed_root'], '--state', str(self.root / 'state' / name),
                            '--ledger-source', str(source)])

    def drive_c_segments(self, plan, name, step_seconds=1.0):
        """Drive a C chain while advancing `chains.time` only between real stand-in segments so host startup and
        filesystem latency never decide how many segments fit before `c_wall`."""
        wall = [time.time()]
        run_trainer = chains.run_trainer

        def run_segment(*args, **kwargs):
            result = run_trainer(*args, **kwargs)
            wall[0] += step_seconds
            return result

        with mock.patch.object(chains, 'time', wraps=time) as clock, \
                mock.patch.object(chains, 'run_trainer', side_effect=run_segment) as trainer:
            clock.time.side_effect = lambda: wall[0]
            code = self.drive(plan, name)
        return code, trainer.call_count


class ChainTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.node = Node(self.tmp.name)
        self.budget = {'headroom': 10**15}
        env = mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_CPU_STEP_X': str(STEP_X),
                                           'FAKE_SLEEP': '0.01'})
        env.start()
        self.addCleanup(env.stop)

    def tearDown(self):
        self.tmp.cleanup()

    # ------------------------------------------------------------ plan

    def test_independent_plan_holds_no_box_and_starts_no_filler(self):
        path, plan = self.node.plan('0', {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'oc/c1'},
                                          'c2': {'arm': 'C', 'slot': 1, 'seed_root': 'oc/c2'}},
                                    c_wall_seconds=1.5, independent=True, label='indep')
        self.assertIs(plan['independent'], True)
        box = json.loads(Path(plan['arms']['C']['w5box_plan']['path']).read_text())
        self.assertEqual({n: s['handoff'] for n, s in box['chains'].items()}, {'c1': False, 'c2': False})
        with mock.patch.object(chains, 'occupancy', side_effect=AssertionError('no fills')):
            report = chains.cycle(plan, path)
        self.assertIsNone(report['fills'])
        with self.assertRaises(chains.Stop):
            self.node.plan('0', {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'oc/c1'},
                                 'f2': {'arm': 'F', 'slot': 1, 'seed_root': 'oc/f2'}},
                           c_wall_seconds=1.5, independent=True, label='indepf')
        with self.assertRaises(chains.Stop):
            self.node.plan('1a', {'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1'},
                                  'x1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/chain1'}},
                           independent=True, label='indep1a')

    def test_extra_c_arms_in_an_independent_plan(self):
        arm = {'parent': str(self.node.s0), 'workers': 1, 'memory_max_bytes': 1 << 30, 'bytes_per_update': 1000,
               'segment_updates': 4}
        specs = {'s1': {'arm': 'CS', 'slot': 0, 'seed_root': 'oc/s1'},
                 'p1': {'arm': 'CP', 'slot': 1, 'seed_root': 'oc/p1'}}
        inputs = json.loads(Path(self.node.inputs('0', specs, label='extra', c_wall_seconds=1.5,
                                                  independent=True)).read_text())
        inputs['arms']['CS'] = arm
        inputs['arms']['CP'] = dict(arm, parent=str(self.node.b512))
        path, plan = chains.make_plan(jwrite(self.node.t / 'extra.json', inputs))
        self.assertEqual(sorted(plan['arms']), ['CP', 'CS', 'F'])
        for a in ('CS', 'CP'):
            doc = json.loads(Path(plan['arms'][a]['file']['path']).read_text())
            self.assertEqual((doc['recipe'], doc['retention_arm'], doc['c_wall_seconds']), ('C', 'C', 1.5))
        inputs.pop('independent')
        with self.assertRaises(chains.Stop):
            chains.make_plan(jwrite(self.node.t / 'extra2.json', dict(inputs, label='extra2')))

    def test_fork_arms_on_a_box_subset(self):
        """FBA and FBB (two bases) in an independent plan that owns boxes 2 and 3 of the layout (box_slots)."""
        arm = {'parent': str(self.node.b512), 'workers': 1, 'memory_max_bytes': 1 << 30, 'bytes_per_update': 1000,
               'segment_updates': 4}
        specs = {'fa': {'arm': 'FBA', 'slot': 2, 'seed_root': 'forks/fb'},
                 'fb': {'arm': 'FBB', 'slot': 3, 'seed_root': 'forks/fb'}}
        inputs = json.loads(Path(self.node.inputs('0', specs, label='forks', c_wall_seconds=1.5, independent=True,
                                                  box_slots=[2, 3])).read_text())
        other = jwrite(self.node.t / 'base-b.json', dict(base_doc(), learning_rate=0.0006))
        inputs['arms']['FBA'] = arm
        inputs['arms']['FBB'] = dict(arm, base=str(other))
        path, plan = chains.make_plan(jwrite(self.node.t / 'forks.json', inputs))
        self.assertEqual(sorted(plan['arms']), ['F', 'FBA', 'FBB'])
        self.assertEqual(plan['box_slots'], [2, 3])
        for a in ('FBA', 'FBB'):
            doc = json.loads(Path(plan['arms'][a]['file']['path']).read_text())
            self.assertEqual((doc['recipe'], doc['retention_arm']), ('C', 'C'))
            box = json.loads(Path(plan['arms'][a]['w5box_plan']['path']).read_text())
            self.assertEqual(box['box_slots'], [2, 3])
            self.assertEqual(w5box.throughput_binding(box, next(iter(box['chains'].values())))['box_slots'], [2, 3])
        self.assertNotEqual(plan['arms']['FBA']['file']['sha256'], plan['arms']['FBB']['file']['sha256'])
        # the throughput phases run on the plan's own boxes: one, then both
        _, binding, phases = chains.throughput_plans(path, 'FBA', 'tq', [1, 2])
        self.assertEqual([sorted(c['slot'] for c in p['chains'].values()) for _, p in phases], [[2], [2, 3]])
        with self.assertRaisesRegex(chains.Stop, 'rise from 1'):
            chains.throughput_plans(path, 'FBA', 'tr', [1, 4])
        for bad, why in (({'box_slots': [3, 2]}, 'box_slots'), ({'box_slots': [2, 9]}, 'box_slots'),
                         ({'box_slots': [3]}, 'not one of the plan box_slots'),
                         ({'box_slots': [2, 3], 'independent': False}, 'box_slots')):
            with self.assertRaisesRegex(chains.Stop, why):
                chains.make_plan(jwrite(self.node.t / 'bad.json', dict(inputs, label='bad', **bad)))
        # a plan without box_slots keeps its launch plans' bytes (no key)
        _, whole = self.node.plan('0', {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'oc/c1'}}, label='whole',
                                  independent=True)
        self.assertNotIn('box_slots', whole)
        self.assertNotIn('box_slots', json.loads(Path(whole['arms']['C']['w5box_plan']['path']).read_text()))

    def scratch_inputs(self, label, length, specs=None, stage='0', arm='C', **extra):
        specs = specs or {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'oc/c1'}}
        extra.setdefault('independent', True)
        if stage == '0':
            extra.setdefault('c_wall_seconds', 1.5)
        inputs = json.loads(Path(self.node.inputs(stage, specs, label=label, **extra)).read_text())
        inputs['scratch_root'] = (self.node.t / 'shm').as_posix()
        inputs['arms'][arm] = dict(inputs['arms'][arm], segment_updates=length, scratch=True)
        return inputs

    def test_scratch_segment_lengths(self):
        """A scratch segment length divides 4,096 and divides or is a multiple of 64: every power of two to 4,096,
        so 4, 8 and 16 for 480-, 240- and 120-game updates."""
        for length, ok in ((1, True), (4, True), (8, True), (16, True), (32, True), (64, True), (4096, True),
                           (12, False), (48, False), (96, False), (192, False)):
            path = jwrite(self.node.t / f'scr{length}.json', self.scratch_inputs(f'scr{length}', length))
            if ok:
                _, plan = chains.make_plan(path)
                arm = json.loads(Path(plan['arms']['C']['file']['path']).read_text())
                self.assertEqual((arm['segment_updates'], arm['scratch_root']), (length, (self.node.t / 'shm')
                                                                                 .as_posix()))
            else:
                with self.assertRaisesRegex(chains.Stop, 'divides 4096 and divides or is a multiple of 64'):
                    chains.make_plan(path)

    def test_persist_sync_is_an_opt_in_scratch_arm_key(self):
        """`persist_sync: "syncfs"` reaches the arm file of a scratch arm and stays out of the recipe identity;
        absent, the arm file has no such key; any other value, or a non-scratch arm, is refused."""
        _, plan = chains.make_plan(jwrite(self.node.t / 'ps0.json', self.scratch_inputs('ps0', 16)))
        plain = json.loads(Path(plan['arms']['C']['file']['path']).read_text())
        self.assertNotIn('persist_sync', plain)
        inputs = self.scratch_inputs('ps1', 16)
        inputs['arms']['C'] = dict(inputs['arms']['C'], persist_sync='syncfs')
        _, plan = chains.make_plan(jwrite(self.node.t / 'ps1.json', inputs))
        arm = json.loads(Path(plan['arms']['C']['file']['path']).read_text())
        self.assertEqual(arm['persist_sync'], 'syncfs')
        self.assertEqual(chains.recipe_identity(arm), chains.recipe_identity(plain))
        self.assertEqual({k: v for k, v in arm.items() if k != 'persist_sync'}, plain)
        bad = self.scratch_inputs('ps2', 16)
        bad['arms']['C'] = dict(bad['arms']['C'], persist_sync='fsync')
        with self.assertRaisesRegex(chains.Stop, 'persist_sync is one of'):
            chains.make_plan(jwrite(self.node.t / 'ps2.json', bad))
        unscratched = self.scratch_inputs('ps3', 16)
        unscratched['arms']['C'] = dict(unscratched['arms']['C'], scratch=False, persist_sync='syncfs')
        with self.assertRaisesRegex(chains.Stop, 'persist_sync is for scratch arms'):
            chains.make_plan(jwrite(self.node.t / 'ps3.json', unscratched))

    def test_short_scratch_segments_keep_every_other_scratch_refusal(self):
        cases = {
            'look': (self.scratch_inputs('rlook', 16, r_nom_usec=10**9), 'no look state'),
            'stage': (self.scratch_inputs('rstage', 16, stage='1a', independent=False, specs={
                'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1'},
                'x1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/chain1'}}, r_nom_usec=10**9),
                      'Stage 0 plans only'),
            'x-arm': (self.scratch_inputs('rx', 16, arm='X8', independent=False, specs={
                'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/q1'},
                'x1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/q1'}}), 'C-recipe chains'),
            'filler': (self.scratch_inputs('rf', 16, arm='F', independent=False, specs={
                'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'w5/q1'}, 'f2': {'arm': 'F', 'slot': 1,
                                                                            'seed_root': 'w5/qf2'}}),
                       'C-recipe chains'),
            'pair': (self.scratch_inputs('rpair', 16, independent=False, specs={
                'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/q1'},
                'x1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/q1'}}), 'has no pair'),
        }
        relative = self.scratch_inputs('rrel', 16)
        relative['scratch_root'] = 'shm'
        cases['relative'] = (relative, 'absolute scratch_root')
        for name, (inputs, message) in cases.items():
            with self.subTest(name), self.assertRaisesRegex(chains.Stop, message):
                chains.make_plan(jwrite(self.node.t / f'refuse-{name}.json', inputs))

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the w5box node log is Linux only')
    def test_independent_plan_thaws_after_an_oom_end(self):
        path, plan = self.node.plan('0', {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'oc/c1'},
                                          'c2': {'arm': 'C', 'slot': 1, 'seed_root': 'oc/c2'}},
                                    c_wall_seconds=1.5, independent=True, label='indepoom')
        node = w5box.NodeLog(self.node.root / 'state')
        with node.locked():
            node.append({'event': 'outage-start', 'box_slot': 0, 'handoff': True, 'id': 'c1/0/handoff/1',
                         'chain': 'c1', 'instance': 0, 'reason': 'oom', 'affected': []})
        self.assertIn(0, w5box.NodeLog.state(*node.read())['open_outages'])
        report = chains.cycle(plan, path)
        self.assertEqual(report['released_boxes'], [])  # c1 has not ended: the outage stays
        jwrite(self.node.root / 'chains' / 'c1' / 'END.json', {'chain': 'c1', 'reason': 'chain-failure'})
        report = chains.cycle(plan, path)
        self.assertEqual(report['released_boxes'], [0])
        self.assertEqual(w5box.NodeLog.state(*node.read())['open_outages'], {})

    def test_plan_pins_the_arm_files_and_is_idempotent(self):
        path, plan = self.node.stage0()
        first = chains.sha(path)
        path2, _ = self.node.stage0()
        self.assertEqual(chains.sha(path2), first)
        box = json.loads(Path(plan['arms']['X8']['w5box_plan']['path']).read_text())
        spec = box['chains']['x1']
        self.assertEqual(spec['argv'][0], Path(sys.executable).as_posix())
        self.assertEqual(spec['binary']['sha256'], chains.sha(sys.executable))
        self.assertEqual(spec['config'], plan['arms']['X8']['file'])
        self.assertIs(spec['handoff'], True)  # w5box holds the box on every close of this chain's instance
        self.assertIn(plan['arms']['X8']['file']['path'], spec['argv'])
        self.assertEqual(box['filler']['config'], plan['arms']['F']['file'])
        # w5box's own pin check accepts the launch (argv[0] is the pinned binary, the arm file is in argv)
        w5box.check_launch(spec, w5box.chain_argv(spec, 'x1', Path(box['state_root']) / 'x1'), 'chain')
        w5box.check_launch(box['filler'], w5box.filler_argv(box['filler'], 'w5/filler0', 0, 0), 'filler')
        arm = json.loads(Path(plan['arms']['X8']['file']['path']).read_text())
        self.assertEqual(arm['x'], {'budget': 16384, 'coefficient': 0.5, 'dose': 'primary'})
        self.assertEqual(arm['tools'], chains.tools_shas())
        man = json.loads(Path(plan['chains']['x1']['manifest']).read_text())
        self.assertEqual((man['arm'], man['arm_name'], man['seed_root'], man['segments']), ('X', 'X8', 'w5/q1', []))
        self.assertEqual(plan['pairs'], {'1': {'C': 'c1', 'X': 'x1', 'c_external': False}})

    def test_record_envelope_is_an_optional_c_recipe_arm_key(self):
        _, plain = self.node.stage0()
        plain_arm = json.loads(Path(plain['arms']['C']['file']['path']).read_text())
        self.assertNotIn('record_envelope', plain_arm)  # absent: every existing arm file keeps its bytes
        self.assertNotIn('record_envelope', chains.arm_config(plain_arm, 'w5/q1', 0, 4, self.node.t / 'p'))
        inputs = json.loads(self.node.inputs('0', {'ce1': {'arm': 'C', 'slot': 0, 'seed_root': 'w5/q1'}},
                                             label='env').read_text())
        inputs['arms']['C']['record_envelope'] = 'zstd1'
        _, plan = chains.make_plan(jwrite(self.node.t / 'env.json', inputs))
        arm = json.loads(Path(plan['arms']['C']['file']['path']).read_text())
        self.assertEqual(arm['record_envelope'], 'zstd1')
        self.assertNotEqual(plan['arms']['C']['file']['sha256'], plain['arms']['C']['file']['sha256'])
        self.assertEqual(chains.recipe_identity(arm)['record_envelope'], 'zstd1')
        self.assertEqual(chains.arm_config(arm, 'w5/q1', 0, 4, self.node.t / 'e')['record_envelope'], 'zstd1')
        self.assertIn('record_envelope', chains.PAIR_ONLY_KEYS)  # it changes bytes on disk, never a game
        for arm_name, value in (('C', 'zstd'), ('X8', 'zstd'), ('XS', 'none')):
            bad = json.loads(json.dumps(inputs))
            bad['label'] = 'bad'
            bad['arms'][arm_name]['record_envelope'] = value
            bad['chains'] = {'cb1': {'arm': 'C', 'slot': 0, 'seed_root': 'w5/q1'},
                             'xb1': {'arm': 'X8', 'slot': 1, 'seed_root': 'w5/q1'},
                             'xs1': {'arm': 'XS', 'slot': 2, 'seed_root': 'w5/q1'}}
            with self.assertRaisesRegex(chains.Stop, 'record_envelope'):
                chains.make_plan(jwrite(self.node.t / f'bad-{arm_name}.json', bad))
        both = json.loads(json.dumps(inputs))
        both['label'] = 'env-x'
        both['arms']['X8']['record_envelope'] = 'zstd1'
        both['arms']['X8']['preparation_workers'] = 4
        both['arms']['XS']['record_envelope'] = 'zstd1'
        both['arms']['XS']['preparation_workers'] = 4
        both['chains'] = {'cx1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/q1'},
                          'xx1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/q1'},
                          'cx2': {'arm': 'C', 'slot': 2, 'pair': 2, 'seed_root': 'w5/q2'},
                          'xs2': {'arm': 'XS', 'slot': 3, 'pair': 2, 'seed_root': 'w5/q2'}}
        _, x_plan = chains.make_plan(jwrite(self.node.t / 'env-x.json', both))
        x8_arm = json.loads(Path(x_plan['arms']['X8']['file']['path']).read_text())
        xs_arm = json.loads(Path(x_plan['arms']['XS']['file']['path']).read_text())
        self.assertEqual(x8_arm['record_envelope'], 'zstd1')
        self.assertEqual(x8_arm['preparation_workers'], 4)
        self.assertEqual(chains.recipe_identity(x8_arm)['preparation_workers'], 4)
        x8_cfg = chains.arm_config(x8_arm, 'w5/q1', 0, 4, self.node.t / 'ex8')
        xs_cfg = chains.arm_config(xs_arm, 'w5/q1', 0, 4, self.node.t / 'exs')
        self.assertEqual(x8_cfg['record_envelope'], 'zstd1')
        self.assertEqual(x8_cfg['preparation_workers'], 4)
        self.assertEqual(xs_cfg['record_envelope'], 'zstd1')
        self.assertEqual(xs_cfg['preparation_workers'], 4)
        for bad_arm, bad_prep in (('C', 2), ('X8', 0), ('X8', 33), ('XS', True)):
            bad = json.loads(json.dumps(both))
            bad['label'] = 'bad-prep'
            bad['arms'][bad_arm]['preparation_workers'] = bad_prep
            with self.assertRaisesRegex(chains.Stop, 'preparation_workers'):
                chains.make_plan(jwrite(self.node.t / f'bad-prep-{bad_arm}-{bad_prep}.json', bad))

    def test_verified_reads_is_an_optional_c_recipe_arm_key(self):
        _, plain = self.node.stage0()
        plain_arm = json.loads(Path(plain['arms']['C']['file']['path']).read_text())
        self.assertNotIn('verified_reads', plain_arm)  # absent: every existing arm file keeps its bytes
        self.assertNotIn('verified_reads', chains.arm_config(plain_arm, 'w5/q1', 0, 4, self.node.t / 'p'))
        self.assertNotIn('verified_reads', chains.recipe_identity(plain_arm))
        inputs = json.loads(self.node.inputs('0', {'cr1': {'arm': 'C', 'slot': 0, 'seed_root': 'w5/q1'}},
                                             label='res').read_text())
        inputs['arms']['C']['verified_reads'] = 'resident'
        _, plan = chains.make_plan(jwrite(self.node.t / 'res.json', inputs))
        arm = json.loads(Path(plan['arms']['C']['file']['path']).read_text())
        self.assertEqual(arm['verified_reads'], 'resident')
        self.assertNotEqual(plan['arms']['C']['file']['sha256'], plain['arms']['C']['file']['sha256'])
        self.assertEqual(chains.recipe_identity(arm)['verified_reads'], 'resident')
        self.assertEqual(chains.arm_config(arm, 'w5/q1', 0, 4, self.node.t / 'r')['verified_reads'], 'resident')
        self.assertIn('verified_reads', chains.PAIR_ONLY_KEYS)  # it changes memory traffic, never a game
        for arm_name, value in (('C', 'reread'), ('C', 'Resident'), ('X8', 'reread'), ('XS', 'Resident')):
            bad = json.loads(json.dumps(inputs))
            bad['label'] = 'bad'
            bad['arms'][arm_name]['verified_reads'] = value
            bad['chains'] = {'cb1': {'arm': 'C', 'slot': 0, 'seed_root': 'w5/q1'},
                             'xb1': {'arm': 'X8', 'slot': 1, 'seed_root': 'w5/q1'},
                             'xs1': {'arm': 'XS', 'slot': 2, 'seed_root': 'w5/q1'}}
            with self.assertRaisesRegex(chains.Stop, 'verified_reads'):
                chains.make_plan(jwrite(self.node.t / f'bad-{arm_name}-{value}.json', bad))
        ok = json.loads(json.dumps(inputs))
        ok['label'] = 'res-x'
        ok['arms']['X8']['verified_reads'] = 'resident'
        ok['arms']['XS']['verified_reads'] = 'resident'
        ok['chains'] = {'cx1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/q1'},
                        'xx1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/q1'},
                        'cx2': {'arm': 'C', 'slot': 2, 'pair': 2, 'seed_root': 'w5/q2'},
                        'xs2': {'arm': 'XS', 'slot': 3, 'pair': 2, 'seed_root': 'w5/q2'}}
        _, x_plan = chains.make_plan(jwrite(self.node.t / 'res-x.json', ok))
        x8_arm = json.loads(Path(x_plan['arms']['X8']['file']['path']).read_text())
        self.assertEqual(x8_arm['verified_reads'], 'resident')
        self.assertEqual(chains.arm_config(x8_arm, 'w5/q1', 0, 4, self.node.t / 'rx8')['verified_reads'], 'resident')

    def test_r_nom_is_frozen_in_the_manifests(self):
        self.node.stage0(r_nom_usec=100)
        with self.assertRaisesRegex(chains.Stop, 'R_nom is frozen'):
            self.node.stage0(r_nom_usec=200)
        _, plan = self.node.stage0(r_nom_usec=100)
        self.assertEqual(json.loads(Path(plan['chains']['c1']['manifest']).read_text())['r_nom_usec'], 100)

    def test_stage0_unpaired_chains_share_a_seed_root(self):
        _, plan = self.node.plan('0', {f'tc{k}': {'arm': 'C', 'slot': k, 'seed_root': 'w5/q-throughput'}
                                       for k in range(4)}, c_wall_seconds=60.0)
        self.assertEqual(plan['pairs'], {})
        box = json.loads(Path(plan['arms']['C']['w5box_plan']['path']).read_text())
        self.assertEqual(len({json.dumps(dict(spec, box_slot=None))
                              for spec in box['chains'].values()}), 1)
        with self.assertRaises(chains.Stop):  # paired chains keep their own seed roots
            self.node.plan('0', {'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/q1'},
                                 'c2': {'arm': 'C', 'slot': 1, 'pair': 2, 'seed_root': 'w5/q1'}})

    def stage1a(self, **changes):
        specs = {'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1'},
                 'x8-1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/chain1'},
                 'c2': {'arm': 'C', 'slot': 2, 'pair': 2, 'seed_root': 'w5/chain2'},
                 'x8-2': {'arm': 'X8', 'slot': 3, 'pair': 2, 'seed_root': 'w5/chain2'}}
        for name, spec in changes.items():
            if spec is None:
                specs.pop(name)
            else:
                specs[name] = spec
        return self.node.plan('1a', specs)

    def test_stage1_rules(self):
        _, plan = self.stage1a()
        self.assertEqual(sorted(plan['pairs']), ['1', '2'])
        for bad in ({'x8-2': {'arm': 'X8', 'slot': 3, 'pair': 2, 'seed_root': 'w5/chain7'}},
                    {'x8-2': None},
                    {'x8-2': {'arm': 'C', 'slot': 3, 'pair': 3, 'seed_root': 'w5/chain3'}}):
            with self.assertRaises(chains.Stop):
                self.stage1a(**bad)
        with self.assertRaises(chains.Stop):  # Stage 1 needs the freeze record and the 7-day C wall
            self.node.plan('1a', {}, c_wall_seconds=60.0)

    def test_x8_differs_from_c_only_in_the_search_block(self):
        other = jwrite(self.node.t / 'other-base.json', base_doc(('fixed', 'current')))
        inputs = json.loads(self.node.inputs('1a', {}, r_nom_usec=10**9).read_text())
        inputs['arms']['X8']['base'] = str(other)
        inputs['chains'] = {'c1': {'arm': 'C', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1'},
                            'x8-1': {'arm': 'X8', 'slot': 1, 'pair': 1, 'seed_root': 'w5/chain1'},
                            'c2': {'arm': 'C', 'slot': 2, 'pair': 2, 'seed_root': 'w5/chain2'},
                            'x8-2': {'arm': 'X8', 'slot': 3, 'pair': 2, 'seed_root': 'w5/chain2'}}
        with self.assertRaisesRegex(chains.Stop, 'opponent schedules'):
            chains.make_plan(jwrite(self.node.t / 'bad.json', inputs))
        # A five-update schedule that differs only at update 2 is refused too (the whole cycle is compared).
        five = base_doc()
        five['iterations'] = five['iterations'] * 5
        jwrite(self.node.base, five)
        changed = json.loads(json.dumps(five))
        changed['iterations'][2]['episodes'][1]['opponent']['kind'] = 'current'
        inputs['arms']['X8']['base'] = str(jwrite(self.node.t / 'five-x.json', changed))
        with self.assertRaisesRegex(chains.Stop, 'opponent schedules'):
            chains.make_plan(jwrite(self.node.t / 'bad5.json', inputs))
        jwrite(self.node.base, base_doc())
        jwrite(self.node.base, base_doc(('current', 'initial')))
        with self.assertRaisesRegex(chains.Stop, 'history-relative'):
            self.stage1a()

    def test_stage1b_pairs_xs_with_ended_c_chains(self):
        self.stage1a()
        specs = {'xs-1': {'arm': 'XS', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1', 'partner': 'c1'},
                 'xs-2': {'arm': 'XS', 'slot': 1, 'pair': 2, 'seed_root': 'w5/chain2', 'partner': 'c2'},
                 'f2': {'arm': 'F', 'slot': 2, 'seed_root': 'w5/filler2'},
                 'f3': {'arm': 'F', 'slot': 3, 'seed_root': 'w5/filler3'}}
        with self.assertRaisesRegex(chains.Stop, 'has not ended'):
            self.node.plan('1b', specs)
        for c in ('c1', 'c2'):
            chains.write_once(self.node.root / 'chains' / c / 'END.json', {'reason': 'c-wall'})
        _, plan = self.node.plan('1b', specs)
        record = plan['pairs']['1'].pop('c_arm_lag')  # the partner's arm decision and its pins
        self.assertEqual(plan['pairs']['1'], {'C': 'c1', 'X': 'xs-1', 'c_external': True})
        c_man = json.loads((self.node.root / 'chains' / 'c1' / 'chain.json').read_text())
        self.assertEqual((record['status'], record['arm'], record['pin']),
                         (retention.LAG_PLAIN, c_man['arm_file'], c_man['arm_file']))
        self.assertEqual(plan['xs_recipe_differences'], {'1': ['initial_source'], '2': ['initial_source']})

    def stage1b_ready(self):
        self.stage1a()
        for c in ('c1', 'c2'):
            chains.write_once(self.node.root / 'chains' / c / 'END.json', {'reason': 'c-wall'})
        return {'xs-1': {'arm': 'XS', 'slot': 0, 'pair': 1, 'seed_root': 'w5/chain1', 'partner': 'c1'},
                'xs-2': {'arm': 'XS', 'slot': 1, 'pair': 2, 'seed_root': 'w5/chain2', 'partner': 'c2'},
                'f2': {'arm': 'F', 'slot': 2, 'seed_root': 'w5/filler2'},
                'f3': {'arm': 'F', 'slot': 3, 'seed_root': 'w5/filler3'}}

    def repin_c1_arm(self, lag):
        """c1's manifest pins a copy of its arm (with a lag base when `lag`); returns (manifest, arm path)."""
        man_path = self.node.root / 'chains' / 'c1' / 'chain.json'
        man = json.loads(man_path.read_text())
        arm = json.loads(Path(man['arm_file']['path']).read_text())
        if lag:
            base = dict(json.loads(Path(arm['base']['path']).read_text()), collection_policy_lag_v1=1)
            lag_base = jwrite(self.node.t / 'lag-base.json', base)
            arm = dict(arm, base={'path': lag_base.as_posix(), 'sha256': chains.sha(lag_base)})
        copy = jwrite(self.node.t / ('lag-arm.json' if lag else 'arm-copy.json'), arm)
        man['arm_file'] = {'path': copy.as_posix(), 'sha256': chains.sha(copy)}
        man_path.write_text(json.dumps(man))
        return man, copy

    def test_r10_stage1b_refuses_a_lag_partner_at_planning(self):
        """Round 10: Stage 1b with a lag (or unverifiable) external C partner is not supported in this version: the
        plan refuses it."""
        specs = self.stage1b_ready()
        self.repin_c1_arm(lag=True)
        with self.assertRaisesRegex(chains.Stop, 'Stage 1b with a lag or unverifiable partner is not supported'):
            self.node.plan('1b', specs)

    def test_r10_an_external_partner_is_finalized_only_as_recorded(self):
        """Round 10: external_partner_ok refuses an UNKNOWN recheck even when UNKNOWN was recorded, and a current
        manifest whose arm pin differs from the recorded one; a recorded plain partner, unchanged, passes, and so
        does a recorded absent arm; a plan without the record refuses."""
        specs = self.stage1b_ready()
        _, plan = self.node.plan('1b', specs)
        pair = plan['pairs']['1']
        c_man = json.loads((self.node.root / 'chains' / 'c1' / 'chain.json').read_text())
        self.assertEqual(pair['c_arm_lag']['status'], retention.LAG_PLAIN)
        self.assertEqual(pair['c_arm_lag']['pin'], c_man['arm_file'])
        chains.external_partner_ok(pair, c_man)  # plain, as recorded
        # An UNKNOWN recorded and found again (the arm's base differs from its pin): refused.
        base_pin = json.loads(Path(c_man['arm_file']['path']).read_text())['base']
        base = Path(base_pin['path'])
        kept = base.read_bytes()
        base.write_bytes(kept + b' ')
        unknown = dict(pair, c_arm_lag={'status': retention.LAG_UNKNOWN, 'arm': c_man['arm_file'], 'base': base_pin,
                                        'pin': c_man['arm_file']})
        self.assertEqual(retention.arm_lag_recorded(unknown['c_arm_lag']), retention.LAG_UNKNOWN)
        with self.assertRaisesRegex(chains.Stop, 'not supported in this version'):
            chains.external_partner_ok(unknown, c_man)
        base.write_bytes(kept)
        # The current manifest pins another arm path (same recipe, as a Stage 1a replan can publish): refused.
        moved, _ = self.repin_c1_arm(lag=False)
        with self.assertRaisesRegex(chains.Stop, 'pins another arm'):
            chains.external_partner_ok(pair, moved)
        # A partner recorded with no arm (and a manifest without the pin) keeps main's behaviour.
        absent = dict(pair, c_arm_lag={'status': retention.LAG_PLAIN, 'arm': None, 'base': None, 'pin': None})
        chains.external_partner_ok(absent, {k: v for k, v in c_man.items() if k != 'arm_file'})
        with self.assertRaisesRegex(chains.Stop, 'plan again'):  # a plan made before the record
            chains.external_partner_ok({k: v for k, v in pair.items() if k != 'c_arm_lag'}, c_man)

    # ------------------------------------------------------------ the in-box driver

    def test_c_chain_runs_segments_to_its_wall_and_matches_one_run(self):
        _, plan = self.node.stage0(c_wall=1.5)
        self.node.guard()
        self.assertEqual(self.node.drive_c_segments(plan, 'c1'), (0, 2))
        root = self.node.root
        end = json.loads((root / 'chains' / 'c1' / 'END.json').read_text())
        chain, records = retention.index(plan['chains']['c1']['manifest'])
        self.assertEqual(end['reason'], 'c-wall')
        self.assertEqual(len(records), 8)
        self.assertEqual(end['last_valid_boundary'], records[-1]['boundary'])
        self.assertEqual(end['ledger_usec'], records[-1]['ledger_usec'])
        self.assertEqual([r['ledger_usec'] for r in records], [STEP_C * (i + 1) for i in range(len(records))])
        self.assertEqual([s['offset'] for s in chain['segments']], [4 * i for i in range(len(chain['segments']))])
        # Segmented equals one run: the first 8 updates as a single native run reach the same states.
        arm = chains.load_arm(plan['arms']['C']['file']['path'])
        cfg = chains.arm_config(arm, 'w5/q1', 0, 8, self.node.t / 'whole')
        path = jwrite(self.node.t / 'whole.json', cfg)
        self.assertEqual(chains.run_trainer(arm, path)[0], 0)
        whole = [json.loads(Path(json.loads(p.read_text())['update']['path']).read_text())['after_state_sha256']
                 for p in sorted((self.node.t / 'whole' / 'iterations').glob('*/complete.json'))]
        self.assertEqual(whole, [r['after_state_sha256'] for r in records[:8]])
        # An ended chain does nothing more.
        self.assertEqual(self.node.drive(plan, 'c1'), 0)

    def test_x_chain_restarts_after_a_failure_and_stops_at_r(self):
        _, plan = self.node.stage0()
        self.node.guard()
        with mock.patch.dict(os.environ, {'FAKE_FAIL_AT': '5'}):
            self.assertEqual(self.node.drive(plan, 'x1'), chains.EXIT_FAILED)
        partial = self.node.root / 'chains' / 'x1' / 'seg-00001' / 'iterations' / '000002' / 'attempt-000000'
        (partial / 'collect' / '.episode-0000.json.stage').write_text('x' * 100)  # an unfinished publication
        cdir = self.node.root / 'chains' / 'x1'
        self.assertEqual(json.loads((cdir / 'FAILURE.json').read_text())['boundary'], 5)
        self.node.ledger_source('x1', stop=8 * STEP_X)
        self.assertEqual(self.node.drive(plan, 'x1'), 0)
        end = json.loads((cdir / 'END.json').read_text())
        self.assertEqual((end['reason'], end['last_valid_boundary'], end['ledger_usec']), ('x-stop-at', 8, 8 * STEP_X))
        moved = list((cdir / 'interrupted').iterdir())
        self.assertTrue(moved)  # the crashed iteration was moved aside, its bulk deleted
        self.assertFalse([f for m in moved for f in m.rglob('*') if 'episode-' in f.name or f.name.endswith('.stage')])
        _, records = retention.index(plan['chains']['x1']['manifest'])
        self.assertEqual(len(records), 8)
        cfg = json.loads(Path(json.loads(Path(plan['chains']['x1']['manifest']).read_text())
                              ['segments'][2]['config']).read_text())
        self.assertEqual(cfg['ex1']['update_offset'], 6)
        self.assertEqual(cfg['ex1']['w5'], {'budget': 16384})
        self.assertEqual(cfg['chain_ledger']['source'], (self.node.root / 'state' / 'x1' /
                                                         'ledger-source.json').as_posix())

    def test_stop_file_guard_and_pins(self):
        _, plan = self.node.stage0()
        self.node.guard()
        (self.node.root / 'STOP').write_text('')
        self.assertEqual(self.node.drive(plan, 'c1'), chains.EXIT_STOP)
        (self.node.root / 'STOP').unlink()
        self.node.guard(ok=False)
        with mock.patch.object(chains, 'GUARD_WAIT', 0.0), mock.patch.object(chains, 'GUARD_POLL', 0.0):
            self.assertEqual(self.node.drive(plan, 'c1'), chains.EXIT_ROOM)
        self.assertEqual(json.loads(Path(plan['chains']['c1']['manifest']).read_text())['segments'], [])
        trainer = Path(self.tmp.name) / 'trainer-copy.py'
        trainer.write_text(FAKE.read_text())
        _, plan = self.node.stage0(trainer=str(trainer))
        trainer.write_text(FAKE.read_text() + '\n# changed\n')
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(self.node.drive(plan, 'c1'), w5box.EXIT_REFUSED)
            self.assertEqual(chains.main(['run', '--plan', str(self.node.root / 'plan' / 'stage0' /
                                                               'CHAINS-PLAN.json'), '--chain', 'c1']),
                             w5box.EXIT_REFUSED)

    def test_a_guard_verdict_admits_a_bounded_number_of_segments(self):
        _, plan = self.node.stage0(c_wall=600.0)
        self.node.guard(ceilings={'c1': 2, 'x1': 1})
        with mock.patch.object(chains, 'GUARD_WAIT', 0.0), mock.patch.object(chains, 'GUARD_POLL', 0.0):
            self.assertEqual(self.node.drive(plan, 'c1'), chains.EXIT_ROOM)
            self.assertEqual(len(json.loads(Path(plan['chains']['c1']['manifest']).read_text())['segments']), 2)
            # A rerun of an unfinished segment is an admission too (its moved-aside attempt stays on disk).
            with mock.patch.dict(os.environ, {'FAKE_FAIL_AT': '1'}):
                self.assertEqual(self.node.drive(plan, 'x1'), chains.EXIT_FAILED)
                self.assertEqual(self.node.drive(plan, 'x1'), chains.EXIT_ROOM)
            self.assertEqual(chains.admitted(self.node.root / 'chains' / 'x1'), 1)

    def test_filler_keeps_only_the_live_segment(self):
        _, plan = self.node.stage0()
        arm = chains.load_arm(plan['arms']['F']['file']['path'])
        out = self.node.root / 'fillers' / 'slot1'
        (out / 'run-old').mkdir(parents=True)
        calls = []
        code = chains.run_filler(arm, out, 'w5/filler1', lambda: calls.append(1) or len(calls) > 3)
        self.assertEqual(code, chains.EXIT_STOP)
        runs = list(out.glob('run-*'))
        self.assertEqual(len(runs), 1)
        self.assertEqual(sorted(p.name for p in runs[0].glob('seg-*')), ['seg-00002'])

    def test_segcheck(self):
        path, _ = self.node.stage0()
        for arm in ('C', 'X8'):
            out = self.node.t / f'segcheck-{arm}.json'
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(chains.main(['segcheck', '--plan', str(path), '--arm', arm, '--out', str(out)]), 0)
            self.assertTrue(json.loads(out.read_text())['pass'])

    # ------------------------------------------------------------ run and end

    def test_run_records_an_oom_kill_and_end_is_once(self):
        path, plan = self.node.stage0(c_wall=600.0)
        self.node.guard()
        with mock.patch.dict(os.environ, {'FAKE_FAIL_AT': '3'}):
            self.node.drive(plan, 'c1')
        with contextlib.redirect_stderr(io.StringIO()):  # the filler box (f2, slot 2) holds no verified filler
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'c1']), w5box.EXIT_REFUSED)
        stop = self.node.root / 'plan' / 'stage0' / 'fills' / 'STOP'
        jwrite(self.node.root / 'state' / 'box2.fill.json', {'pid': 1, 'unix': time.time(), 'stop': 'other stage'})
        with contextlib.redirect_stderr(io.StringIO()):  # another stage's fill does not count
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'c1']), w5box.EXIT_REFUSED)
        jwrite(self.node.root / 'state' / 'box2.fill.json', {'pid': 1, 'unix': time.time(), 'stop': str(stop)})
        with contextlib.redirect_stderr(io.StringIO()):  # the stage was not launched
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'c1']), w5box.EXIT_REFUSED)
        jwrite(self.node.root / 'plan' / 'stage0' / 'LAUNCHED.json', {'unix': time.time()})
        with mock.patch.object(chains.subprocess, 'call', return_value=w5box.EXIT_OOM) as call:
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'c1']), w5box.EXIT_OOM)
        self.assertEqual(call.call_args[0][0][2:7], ['run', '--plan', plan['arms']['C']['w5box_plan']['path'],
                                                     '--chain', 'c1'])
        end = json.loads((self.node.root / 'chains' / 'c1' / 'END.json').read_text())
        self.assertEqual((end['reason'], end['last_valid_boundary'], end['detail']), ('chain-failure', 3,
                                                                                       {'cause': 'oom kill'}))
        # A recovered OOM close (no `run` saw it) ends the chain at supervise's next look, and `run` refuses it.
        self.node.ledger('x1', 'open')
        w5box.Ledger(self.node.root / 'state' / 'x1' / 'ledger.jsonl').append(
            {'event': 'close', 'instance': 0, 'final_usec': 0, 'closed_total_usec': 0, 'chain_failure': True,
             'recovered': 'cgroup'})
        self.assertEqual(chains.end_oom_failures(plan, self.node.root), ['x1'])
        self.assertEqual(json.loads((self.node.root / 'chains' / 'x1' / 'END.json').read_text())['reason'],
                         'chain-failure')
        (self.node.root / 'chains' / 'x1' / 'END.json').unlink()
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'x1']), w5box.EXIT_REFUSED)
        shutil.rmtree(self.node.root / 'state' / 'x1')
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'c1']), w5box.EXIT_REFUSED)
        with mock.patch.dict(os.environ, {'FAKE_FAIL_AT': '2'}):
            self.node.drive(plan, 'x1')
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(chains.main(['end', '--plan', str(path), '--chain', 'x1', '--reason', 'quality gate',
                                          '--boundary', '1']), 0)
            self.assertEqual(chains.main(['end', '--plan', str(path), '--chain', 'x1', '--reason', 'again']), 1)
        end = json.loads((self.node.root / 'chains' / 'x1' / 'END.json').read_text())
        self.assertEqual((end['reason'], end['last_valid_boundary'], end['ledger_usec']), ('operator', 1, STEP_X))
        self.assertFalse(retention.index_path(plan['chains']['x1']['manifest']).exists())  # supervise's to write

    # ------------------------------------------------------------ supervise

    def test_running_seconds(self):
        events = [{'event': 'open', 'unix': 0}, {'event': 'pause', 'unix': 10}, {'event': 'resume', 'unix': 25},
                  {'event': 'close', 'unix': 30}, {'event': 'open', 'unix': 100}, {'event': 'pause', 'unix': 104}]
        self.assertEqual(chains.running_seconds(events, 200), 15 + 4)
        self.assertEqual(chains.running_seconds(events[:5], 110), 15 + 10)
        # Node freezes (amendment A1 enforcement) are not running time either.
        log = self.node.root / 'state' / 'occupancy.jsonl'
        log.parent.mkdir(parents=True, exist_ok=True)
        log.write_text(''.join(json.dumps(e) + '\n' for e in (
            {'event': 'enforced', 'frozen': True, 'unix': 5}, {'event': 'enforced', 'frozen': False, 'unix': 27},
            {'event': 'enforced', 'frozen': True, 'unix': 105})))
        frozen = chains.frozen_intervals(self.node.root, 110)
        self.assertEqual(frozen, [(5, 27), (105, 110)])
        self.assertEqual(chains.running_seconds(events[:5], 110, frozen), (5 + 3) + 5)
        # A recovered close (the supervisor had died) and a dead open instance end at their last live reading.
        state = self.node.root / 'state' / 'x9'
        jwrite(state / 'instance-0000' / 'live.json', {'unix': 20})
        jwrite(state / 'instance-0001' / 'live.json', {'unix': 150})
        dead = [{'event': 'open', 'instance': 0, 'unix': 0}, {'event': 'close', 'unix': 500, 'recovered': 'cgroup'},
                {'event': 'open', 'instance': 1, 'unix': 100}]
        self.assertEqual(chains.running_seconds(dead, 1000, (), state), 20 + 50)
        self.assertEqual(chains.running_seconds(dead, 160, (), state), 20 + 60)  # its supervisor is alive
        # The driver outlives its supervisor: update receipts after the last live reading are running time too.
        self.assertEqual(chains.running_seconds(dead, 1000, (), state, {0: 300, 1: 900}), 300 + 800)
        # A recovery that stopped a still running chain: it ran until that close.
        killed = [{'event': 'open', 'instance': 0, 'unix': 0},
                  {'event': 'close', 'unix': 500, 'recovered': 'cgroup', 'killed_running': True}]
        self.assertEqual(chains.running_seconds(killed, 1000, (), state, {0: 300}), 500)
        # An instance that died before its first live reading or receipt ran for no time.
        self.assertEqual(chains.running_seconds([{'event': 'open', 'instance': 5, 'unix': 10}], 1000, (), state), 0)

    def synthetic(self, plan, c_end=None, x_ledgers=(), paused=False, stop_at=None, x_cap=1e6, opened=0.0):
        t0 = 1.0e9
        c_records = [{'boundary': b, 'ledger_usec': b * 1_000_000, 'unix_seconds': t0 + b} for b in range(1, 51)]
        c = {'name': 'c1', 'chain': {'launched_unix': t0, 'c_wall_seconds': 100.0}, 'records': c_records,
             'end': c_end, 'live': c_end is None}
        x_records = [{'boundary': i + 1, 'ledger_usec': v, 'unix_seconds': t0 + i, 'checkpoint': {
            'path': '/missing', 'sha256': '0'}} for i, v in enumerate(x_ledgers)]
        state = self.node.root / 'state' / 'x1'
        (state / 'control').mkdir(parents=True, exist_ok=True)
        if paused:
            jwrite(state / 'paused.json', {})
        x = {'name': 'x1', 'path': Path(plan['chains']['x1']['manifest']), 'chain': {'x_cap_seconds': x_cap},
             'records': x_records, 'end': None, 'live': True, 'paused': paused, 'state': state, 'stop_at': stop_at,
             'ledger': [{'event': 'open', 'unix': t0 + opened}]}
        return c, x, t0 + 50

    def control(self):
        return sorted(p.name for p in (self.node.root / 'state' / 'x1' / 'control').iterdir())

    def test_pair_decisions_drive_w5box(self):
        _, plan = self.node.stage0()
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            # R-hat = 50e6 + 1e6/s x 50 s = 100e6. Inside the snapshot window (0.85 to 1.10 R-hat):
            st = {'probe_bytes': 10}
            c, x, now = self.synthetic(plan, x_ledgers=[40e6, 80e6, 90e6])
            self.assertEqual(chains.pair_decide(plan, c, x, st, now, self.budget)['action'], 'snapshot')
            self.assertEqual((st['snapshot_from'], st['snapshotting']), (3, True))
            self.assertEqual(self.control(), [])
            # Past 1.10 R-hat: one controller pause.
            c, x, now = self.synthetic(plan, x_ledgers=[40e6, 112e6])
            self.assertEqual(chains.pair_decide(plan, c, x, st, now, self.budget)['action'], 'pause')
            self.assertEqual(self.control(), ['pause.now'])
            chains.pair_decide(plan, c, x, st, now, self.budget)
            self.assertEqual(self.control(), ['pause.now'])
            (self.node.root / 'state' / 'x1' / 'control' / 'pause.now').unlink()
            # C ended at its wall: R_i is its final (closed) ledger, here 50e6 plus an update cut at the wall.
            c_end = {'reason': 'c-wall', 'last_valid_boundary': 50}
            led = w5box.Ledger(self.node.root / 'state' / 'c1' / 'ledger.jsonl')
            led.append({'event': 'open', 'instance': 0, 'base_usec': 0, 'cgroup': 'c', 'cgroup_inode': 0,
                        'manifest_sha256': '0'})
            c, x, now = self.synthetic(plan, c_end, x_ledgers=[40e6], paused=True)
            self.assertEqual(chains.pair_decide(plan, c, x, {}, now, self.budget)['action'], 'wait-for-c-close')
            led.append({'event': 'close', 'instance': 0, 'final_usec': 50_400_000, 'closed_total_usec': 50_400_000})
            c, x, now = self.synthetic(plan, c_end, x_ledgers=[40e6], paused=True)
            self.assertEqual(chains.pair_decide(plan, c, x, {}, now, self.budget)['action'], 'resume_to')
            req = json.loads((self.node.root / 'state' / 'x1' / 'control' / 'resume.request').read_text())
            self.assertEqual(req['stop_at_usec'], 50_400_000)
            (self.node.root / 'state' / 'x1' / 'control' / 'resume.request').unlink()
            (self.node.root / 'state' / 'x1' / 'paused.json').unlink()
            # A running X without that stop: paused, to be resumed with it; with it: left alone.
            c, x, now = self.synthetic(plan, c_end, x_ledgers=[40e6])
            chains.pair_decide(plan, c, x, {}, now, self.budget)
            self.assertEqual(self.control(), ['pause.now'])
            (self.node.root / 'state' / 'x1' / 'control' / 'pause.now').unlink()
            c, x, now = self.synthetic(plan, c_end, x_ledgers=[40e6], stop_at=50_400_000)
            chains.pair_decide(plan, c, x, {}, now, self.budget)
            self.assertEqual(self.control(), [])
            # An open window stays open while R_i is not final, even when the projection rises.
            st = {'probe_bytes': 10, 'snapshot_from': 3}
            c, x, now = self.synthetic(plan, x_ledgers=[40e6])
            self.assertEqual(chains.pair_decide(plan, c, x, st, now, self.budget)['action'], 'run')
            self.assertTrue(st['snapshotting'])
            # A C failure sets R at its last valid boundary: X is past it, so X ends and is killed.
            c, x, now = self.synthetic(plan, {'reason': 'operator', 'last_valid_boundary': 30},
                                       x_ledgers=[20e6, 40e6])
            self.assertEqual(chains.pair_decide(plan, c, x, {}, now, self.budget)['r_usec'], 30_000_000)
            self.assertEqual(self.control(), ['kill.request'])
            end = json.loads((self.node.root / 'chains' / 'x1' / 'END.json').read_text())
            self.assertEqual(end['reason'], 'reached-r')
        (self.node.root / 'chains' / 'x1' / 'END.json').unlink()
        (self.node.root / 'state' / 'x1' / 'control' / 'kill.request').unlink()
        with contextlib.redirect_stdout(out):
            # The X cap while C runs: X stops, labelled later.
            c, x, now = self.synthetic(plan, x_ledgers=[10e6], x_cap=40.0)
            self.assertEqual(chains.pair_decide(plan, c, x, {}, now, self.budget)['action'], 'stop_under_budget')
            self.assertEqual(json.loads((self.node.root / 'chains' / 'x1' / 'END.json').read_text())['reason'],
                             'x-cap')

    def test_x_cap_before_the_first_update_and_kill_retries(self):
        _, plan = self.node.stage0()
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            c, x, now = self.synthetic(plan, x_ledgers=[], x_cap=40.0)
            c['records'] = []
            self.assertEqual(chains.pair_decide(plan, c, x, {}, now, self.budget)['action'], 'stop_under_budget')
            self.assertEqual(self.control(), ['kill.request'])
            (self.node.root / 'state' / 'x1' / 'control' / 'kill.request').unlink()
            # The kill did not land (X still open): it is requested again once the END is old enough.
            self.node.ledger('x1', 'open')
            self.assertEqual(chains.enforce_ends(plan, self.node.root), [])
            end_path = self.node.root / 'chains' / 'x1' / 'END.json'
            end = json.loads(end_path.read_text())
            end['unix'] -= 2 * chains.END_KILL_GRACE
            end_path.write_text(json.dumps(end))
            self.assertEqual(chains.enforce_ends(plan, self.node.root), ['x1'])
            self.assertEqual(self.control(), ['kill.request'])

    def test_an_ended_chains_box_holds_the_filler(self):
        path, plan = self.node.stage0()
        root = self.node.root
        chains.write_once(root / 'chains' / 'c1' / 'END.json', {'reason': 'c-wall', 'unix': time.time()})
        self.node.ledger('c1', 'open', 'close')
        self.node.ledger('x1', 'open')
        with mock.patch.object(chains.subprocess, 'Popen') as popen, contextlib.redirect_stdout(io.StringIO()):
            self.assertIn('held', chains.occupancy(plan, root))  # no guard verdict yet: no filler starts
            self.node.guard()
            self.assertIn('held', chains.occupancy(plan, root))  # nor one of another plan
            verdict = json.loads((root / 'GUARD.json').read_text())
            jwrite(root / 'GUARD.json', dict(verdict, plan='stage0'))
            # The filler box (f2, slot 2) first, then the ended chain's box.
            self.assertEqual(chains.occupancy(plan, root), {'started': [2, 0], 'stopped': []})
            cmd = popen.call_args[0][0]
            stop = root / 'plan' / 'stage0' / 'fills' / 'STOP'
            self.assertEqual(cmd[1:9], [str(chains.HERE / 'w5box.py'), 'fill', '--plan',
                                        plan['arms']['C']['w5box_plan']['path'], '--slot', '0', '--stop', str(stop)])
            self.assertEqual(cmd[9], '--empty-since')
            self.assertEqual(chains.occupancy(plan, root)['started'], [])  # starting
            # Every measured chain ended and closed: the stage's fills stop.
            chains.write_once(root / 'chains' / 'x1' / 'END.json', {'reason': 'x', 'unix': time.time()})
            self.node.ledger('x1', 'close')
            with mock.patch.object(chains, 'fill_running', lambda root, slot, stop=None: slot in (0, 2)):
                self.assertEqual(chains.occupancy(plan, root), {'started': [], 'stopped': [0, 2],
                                                                'handoffs_closed': []})
        self.assertTrue(stop.exists())
        with contextlib.redirect_stderr(io.StringIO()):  # a filler box is not a chain
            self.assertEqual(chains.main(['run', '--plan', str(path), '--chain', 'f2']), w5box.EXIT_REFUSED)

    def test_failed_x_keeps_its_last_valid_boundary(self):
        _, plan = self.node.stage0()
        recs = [{'boundary': b, 'ledger_usec': v} for b, v in ((1, 90), (2, 110), (3, 130))]
        self.node.ledger('c1', 'open', 'close')
        c = {'name': 'c1', 'records': [{'boundary': 1, 'ledger_usec': 100}], 'end': {'reason': 'c-wall'}}
        for reason, endpoint, label in (('x-cap', 2, 'matched'), ('chain-failure', 3, 'under-budget'),
                                        ('operator', 3, 'under-budget')):
            x = {'name': 'x1', 'records': recs, 'end': {'reason': reason, 'last_valid_boundary': 3}}
            with mock.patch.object(chains, 'select_endpoint', lambda *a: {'boundary': a[3], 'kind': 'checkpoint'}), \
                    mock.patch.object(chains, 'prune_chain', lambda *a: {}), \
                    contextlib.redirect_stdout(io.StringIO()):
                st = chains.pair_finalize(plan, 'p', c, x, {}, {}, {'headroom': 0})
            self.assertEqual((st['endpoints']['x1'], st['label']), (endpoint, label), reason)
        # C ended before its first update: R_i = 0, so X's endpoint is boundary 0 (its parent).
        c = {'name': 'c1', 'records': [], 'end': {'reason': 'chain-failure', 'last_valid_boundary': 0}}
        x = {'name': 'x1', 'records': recs, 'end': {'reason': 'x-stop-at', 'last_valid_boundary': 3}}
        with mock.patch.object(chains, 'select_endpoint', lambda *a: {'boundary': a[3], 'kind': 'checkpoint'}), \
                mock.patch.object(chains, 'prune_chain', lambda *a: {}):
            st = chains.pair_finalize(plan, 'p', c, x, {}, {}, {'headroom': 0})
        self.assertEqual((st['r_usec'], st['endpoints'], st['label']), (0, {'c1': 0, 'x1': 0}, 'under-budget'))
        # C reached its wall before its first update: R_i is still its final ledger.
        c = {'name': 'c1', 'records': [], 'end': {'reason': 'c-wall', 'last_valid_boundary': 0}}
        led = w5box.Ledger(self.node.root / 'state' / 'c1' / 'ledger.jsonl')
        led.append({'event': 'open', 'instance': 1, 'base_usec': 0, 'cgroup': 'c', 'cgroup_inode': 0,
                    'manifest_sha256': '0'})
        led.append({'event': 'close', 'instance': 1, 'final_usec': 100, 'closed_total_usec': 100})
        x = {'name': 'x1', 'records': recs, 'end': {'reason': 'reached-r', 'last_valid_boundary': None}}
        with mock.patch.object(chains, 'select_endpoint', lambda *a: {'boundary': a[3], 'kind': 'checkpoint'}), \
                mock.patch.object(chains, 'prune_chain', lambda *a: {}):
            st = chains.pair_finalize(plan, 'p', c, x, {}, {}, {'headroom': 0})
        self.assertEqual((st['r_usec'], st['endpoints'], st['label']), (100, {'c1': 0, 'x1': 2}, 'matched'))
        # An OOM close of X recorded by w5box overrides an END that said otherwise: the chain failed.
        c = {'name': 'c1', 'records': [{'boundary': 1, 'ledger_usec': 100}], 'end': {'reason': 'c-wall'}}
        self.node.ledger('x1', 'open')
        w5box.Ledger(self.node.root / 'state' / 'x1' / 'ledger.jsonl').append(
            {'event': 'close', 'instance': 0, 'final_usec': 0, 'closed_total_usec': 0, 'chain_failure': True})
        x = {'name': 'x1', 'records': recs, 'end': {'reason': 'reached-r', 'last_valid_boundary': None}}
        with mock.patch.object(chains, 'select_endpoint', lambda *a: {'boundary': a[3], 'kind': 'checkpoint'}), \
                mock.patch.object(chains, 'prune_chain', lambda *a: {}):
            st = chains.pair_finalize(plan, 'p', c, x, {}, {}, {'headroom': 0})
        self.assertEqual((st['endpoints']['x1'], st['label']), (3, 'under-budget'))
        shutil.rmtree(self.node.root / 'state' / 'x1')
        # C failing early at R_i = 100 with X failed later: the first boundary at or past R_i.
        c = {'name': 'c1', 'records': [{'boundary': 1, 'ledger_usec': 100}], 'end': {'reason': 'operator',
                                                                                    'last_valid_boundary': 1}}
        x = {'name': 'x1', 'records': recs, 'end': {'reason': 'chain-failure', 'last_valid_boundary': 3}}
        with mock.patch.object(chains, 'select_endpoint', lambda *a: {'boundary': a[3], 'kind': 'checkpoint'}), \
                mock.patch.object(chains, 'prune_chain', lambda *a: {}):
            st = chains.pair_finalize(plan, 'p', c, x, {}, {}, {'headroom': 0})
        self.assertEqual((st['endpoints']['x1'], st['label']), (2, 'under-budget'))

    def test_snapshots_one_at_a_time_within_both_budgets(self):
        _, plan = self.node.stage0()
        self.node.guard()
        self.node.ledger_source('x1', stop=8 * STEP_X)
        self.node.drive(plan, 'x1')
        info = chains.chain_info(self.node.root, 'x1')
        snapdir = self.node.root / 'chains' / 'x1' / 'snapshots'
        snapdir.mkdir(parents=True)
        (snapdir / 'b000000003.weights').write_bytes(b'half-written')  # a supervise died mid-cut
        real = retention.subprocess.run

        def fake_run(args, **kw):
            if str(args[0]).endswith('.py'):
                args = [sys.executable] + list(args)
            return real(args, **kw)
        size = 40  # fake_container writes 40 bytes
        est = int(size * chains.SNAPSHOT_MARGIN) + 1
        st = {'snapshot_from': 2}
        budget = {'headroom': 3 * est}
        with mock.patch.object(retention.subprocess, 'run', fake_run), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(chains.cut_snapshots(plan, info, st, size, budget), 3)
            self.assertEqual(sorted(retention.snapshots(info['path'])), [2, 3, 4])  # orphan removed, 3 cut again
            self.assertEqual(budget['headroom'], 3 * est - 3 * size)
            with mock.patch.object(retention, 'SNAPSHOT_CAP_BYTES', 3 * size + 10):  # no room for one more
                self.assertEqual(chains.cut_snapshots(plan, info, st, size, {'headroom': 10**9}), 0)
        self.assertTrue(st['snapshot_capped'])

    def test_replays_in_one_cycle_share_the_headroom(self):
        _, plan = self.node.stage0()
        budget = {'headroom': 10_000}
        dirs = []
        for b in (5, 9):
            d = self.node.root / 'chains' / 'x1' / 'replay' / f'b{b:09d}'
            jwrite(d / 'spec.json', {'replay': {'updates': 7}})
            dirs.append(d)
        with mock.patch.object(chains.subprocess, 'Popen') as popen:
            self.assertEqual(chains.launch_replay(plan, 'p', dirs[0], 'X8', budget), 'launched')
            self.assertIn('waiting', chains.launch_replay(plan, 'p', dirs[1], 'X8', budget))
        self.assertEqual((popen.call_count, budget['headroom']), (1, 3000))
        # What a cycle spends from a verdict is on disk: a restarted supervise starts from what is left.
        jwrite(self.node.root / 'GUARD.json', {'ok': True, 'id': 7, 'headroom': 10_000})
        budget = chains.load_budget(self.node.root)
        chains.spend(budget, 7_000)
        self.assertEqual(chains.load_budget(self.node.root)['headroom'], 3_000)
        jwrite(self.node.root / 'GUARD.json', {'ok': True, 'id': 8, 'headroom': 10_000})
        self.assertEqual(chains.load_budget(self.node.root)['headroom'], 10_000)

    def test_guard_reservation(self):
        _, plan = self.node.stage0()
        c, x, f = (plan['arms'][a]['segment_updates'] * 1000 for a in ('C', 'X8', 'F'))
        self.assertEqual(chains.guard_reservation(plan, self.node.root), 5 * (c + x) + 2 * 3 * f)
        chains.write_once(self.node.root / 'chains' / 'c1' / 'END.json', {'reason': 'c-wall'})
        self.assertEqual(chains.guard_reservation(plan, self.node.root), 5 * x + 2 * 3 * f)
        self.node.ledger('c1', 'open')  # ended but still open: it may still write
        self.assertEqual(chains.guard_reservation(plan, self.node.root), 5 * (c + x) + 2 * 3 * f)
        jwrite(self.node.root / 'chains' / 'x1' / 'replay' / 'b000000009' / 'spec.json', {'replay': {'updates': 7}})
        self.assertEqual(chains.guard_reservation(plan, self.node.root), 5 * (c + x) + 2 * 3 * f + 7 * 1000)

    def test_supervise_selects_replays_and_prunes_a_pair(self):
        path, plan = self.node.stage0(c_wall=1.5, r_nom_usec=10_000_000)
        self.node.guard()
        self.assertEqual(self.node.drive_c_segments(plan, 'c1'), (0, 2))
        _, c_records = retention.index(plan['chains']['c1']['manifest'])
        r = c_records[-1]['ledger_usec']
        stop = (r // STEP_X + 3) * STEP_X
        self.node.ledger_source('x1', stop=stop)
        self.assertEqual(self.node.drive(plan, 'x1'), 0)
        _, x_records = retention.index(plan['chains']['x1']['manifest'])
        hit = retention.first_at_or_past(x_records, r)
        self.assertLess(hit['boundary'], x_records[-1]['boundary'])
        Path(hit['checkpoint']['path']).unlink()  # as a rolling prune leaves it: the endpoint needs a replay
        self.node.ledger('c1', 'open', 'close')  # C's w5box instance has closed: R_i is final
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            report = chains.cycle(chains.load_plan(path), path)
            self.assertIn('pending', report['pairs']['1']['waiting'])
            rdir = self.node.root / 'chains' / 'x1' / 'replay' / f'b{hit["boundary"]:09d}'
            deadline = time.time() + 60
            while not (rdir / 'EXIT.json').exists() and time.time() < deadline:
                time.sleep(0.2)
            report = chains.cycle(chains.load_plan(path), path)
        pair = json.loads((self.node.root / 'pairs' / 'c1--x1' / 'PAIR.json').read_text())
        self.assertTrue(pair['done'], pair)
        self.assertEqual(pair['label'], 'matched')
        self.assertEqual(pair['endpoints'], {'c1': c_records[-1]['boundary'], 'x1': hit['boundary']})
        self.assertEqual(pair['selected']['x1']['kind'], 'replay')
        self.assertTrue(pair['selected']['x1']['receipt']['equal'])
        self.assertEqual(pair['selected']['c1']['kind'], 'checkpoint')
        # The looks (first boundary at 0.5 R_nom) stay; every other non-selected full state went to the hold.
        looks = {n: json.loads((self.node.root / 'chains' / n / 'LOOK.json').read_text())['boundary']
                 for n in ('c1', 'x1')}
        self.assertEqual(looks, {'c1': 5, 'x1': 2})
        for name, records, keep in (('c1', c_records, {5, c_records[-1]['boundary']}), ('x1', x_records, {2})):
            for rec in records:
                self.assertEqual(Path(rec['checkpoint']['path']).exists(), rec['boundary'] in keep,
                                 (name, rec['boundary']))
        moves = (self.node.root / 'hold' / 'MOVES.jsonl').read_text().splitlines()
        self.assertEqual(len(moves), len(c_records) - 2 + len(x_records) - 2)
        self.assertTrue(all(Path(json.loads(m)['to']).exists() for m in moves))
        self.assertTrue(json.loads((self.node.root / 'GUARD.json').read_text())['ok'])
        self.assertEqual(chains.purge_hold(self.node.root, 7, time.time()), 0)
        self.assertEqual(chains.purge_hold(self.node.root, 7, time.time() + 8 * 86400), len(moves))
        with contextlib.redirect_stdout(io.StringIO()) as status:
            chains.main(['status', '--plan', str(path)])
        doc = json.loads(status.getvalue())
        self.assertEqual(doc['chains']['x1']['end'], 'x-stop-at')
        self.assertTrue(doc['pairs']['1']['done'])

    def test_rolling_retention_keeps_strides_and_the_look(self):
        path, plan = self.node.stage0(c_wall=2.0, r_nom_usec=10_000_000)
        self.node.guard()
        self.node.ledger_source('x1', stop=30 * STEP_X)
        self.assertEqual(self.node.drive(plan, 'x1'), 0)
        (self.node.root / 'chains' / 'x1' / 'END.json').unlink()  # as if still running
        _, records = retention.index(plan['chains']['x1']['manifest'])
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.object(chains.subprocess, 'Popen'):
            chains.cycle(chains.load_plan(path), path)
        present = {r['boundary'] for r in records if Path(r['checkpoint']['path']).exists()}
        # Segments of 3: a segment's checkpoints go once the next segment is complete, so only the last segment
        # (28 to 30) keeps them; the look (boundary 2) stays.
        self.assertEqual(present, {2, 28, 29, 30})

    def test_load_chain_trusts_entry_fields(self):
        _, plan = self.node.stage0()
        self.node.guard()
        self.node.ledger_source('x1', stop=4 * STEP_X)
        self.node.drive(plan, 'x1')
        man = json.loads(Path(plan['chains']['x1']['manifest']).read_text())
        for seg in man['segments']:
            Path(seg['config']).unlink()
        chain = retention.load_chain(plan['chains']['x1']['manifest'])
        self.assertEqual([s['updates'] for s in chain['segments']], [3, 3])

    def test_run_trainer_provides_vector_tanh_dir_under_clean_env(self):
        _, plan = self.node.stage0()
        arm = chains.load_arm(plan['arms']['C']['file']['path'])
        cfg = self.node.t / 'noop-seg.json'
        jwrite(cfg, {'output_directory': (self.node.t / 'noop-out').as_posix(),
                     'initial_source': {'checkpoint': None, 'play_import': {'path': str(self.node.b512),
                                                                            'sha256': chains.sha(self.node.b512)}},
                     'iterations': []})
        captured = {}

        class DummyProc:
            pid = 12345

            def wait(self, timeout=None):
                return 0

        def fake_popen(cmd, **kwargs):
            captured['env'] = kwargs.get('env')
            return DummyProc()

        with mock.patch.dict(os.environ, {'PATH': os.environ.get('PATH', ''), 'LANG': 'C.UTF-8'}, clear=True), \
                mock.patch.object(chains.subprocess, 'Popen', side_effect=fake_popen):
            code, killed = chains.run_trainer(arm, cfg)
        self.assertEqual((code, killed), (0, False))
        expected = chains.vector_tanh_dir(arm['root'])
        self.assertEqual(captured['env']['MTG_KERNEL_VECTOR_TANH_DIR'], str(expected))
        self.assertTrue(expected.is_dir())



class LagChainTests(unittest.TestCase):
    """mtg-kernel `collection_policy_lag_v1` through the chain controller with the stand-in trainer's lag model
    (off in every chain until a signed declaration): every continuation carries the lag or is refused by name,
    retention keeps each kept state's behaviour predecessor, and after actual pruning the chain's next segment still
    runs; endpoint replay of a lag chain is refused in this release."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.node = Node(self.tmp.name)
        env = mock.patch.dict(os.environ, {'FAKE_CPU_STEP': str(STEP_C), 'FAKE_SLEEP': '0'})
        env.start()
        self.addCleanup(env.stop)

    def lag_plan(self, **arms):
        """The plan path and plan of an unpaired Stage 0 C chain `c1` whose arms take a lag base; `arms` overrides
        arm keys (per arm)."""
        base = jwrite(self.node.t / 'lag-base.json', dict(base_doc(), collection_policy_lag_v1=1))
        inputs = json.loads(self.node.inputs('0', {'c1': {'arm': 'C', 'slot': 0, 'seed_root': 'w5/lag1'}},
                                             label='lag').read_text())
        for name in ('C', 'F'):
            inputs['arms'][name]['base'] = str(base)
            inputs['arms'][name].update(arms.get(name, {}))
        return chains.make_plan(jwrite(self.node.t / 'inputs-lag.json', inputs))

    def run_segments(self, plan, count):
        """`count` segments of c1 through the driver's own continuation (current_segment), each run to its end."""
        arm = chains.load_arm(plan['arms']['C']['file']['path'])
        man_path = Path(plan['chains']['c1']['manifest'])
        ledger = self.node.ledger_source('c1')
        for _ in range(count):
            _, cfg_path, native = chains.current_segment(arm, json.loads(man_path.read_text()), man_path,
                                                         str(ledger))
            self.assertEqual(chains.run_trainer(arm, cfg_path)[0], 0)
            self.assertTrue((native / 'completion.json').exists())
        return arm, man_path, ledger

    @staticmethod
    def receipt(man, update):
        """The receipt of global update `update` of a chain of one-update segments."""
        return json.loads(Path(man['segments'][update]['root'], 'iterations', '000000', 'complete.json').read_text())

    def test_a_lag_chain_carries_its_lag_and_continues_after_actual_pruning(self):
        _, plan = self.lag_plan(C={'segment_updates': 1})
        arm, man_path, ledger = self.run_segments(plan, 10)
        chain, records = retention.index(man_path)
        self.assertEqual([r['boundary'] for r in records], list(range(1, 11)))
        self.assertTrue(all(r.get('lag') for r in records))
        man = json.loads(man_path.read_text())
        # Every continuation carries the source the previous segment's last update started from.
        for s, seg in enumerate(man['segments']):
            cfg = json.loads(Path(seg['config']).read_text())
            self.assertEqual(cfg['collection_policy_lag_v1'], 1)
            if s == 0:
                self.assertNotIn('collection_policy_lag_carry_v1', cfg)
            else:
                self.assertEqual(cfg['collection_policy_lag_carry_v1'], self.receipt(man, s - 1)['source'])
        # So the segmented chain reaches the states of one whole lag run (a fork at any segment would not).
        whole = self.node.t / 'whole'
        path = jwrite(self.node.t / 'whole.json', chains.arm_config(arm, 'w5/lag1', 0, 10, whole))
        self.assertEqual(chains.run_trainer(arm, path)[0], 0)
        states = [json.loads(Path(json.loads(p.read_text())['update']['path']).read_text())['after_state_sha256']
                  for p in sorted((whole / 'iterations').glob('*/complete.json'))]
        self.assertEqual(states, [r['after_state_sha256'] for r in records])
        # A continuation without its carry is refused by name rather than started as a fork.
        with self.assertRaises(chains.Stop) as refused:
            chains.arm_config(arm, 'w5/lag1', 10, 1, self.node.t / 'fork',
                              chains.next_source(man['segments'][-1]['root']))
        self.assertIn('collection_policy_lag_v1 continuation needs its carry', str(refused.exception))

        # Rolling retention at a stride of 4, actually applied: the strides 4 and 8, the latest (10) and each one's
        # behaviour predecessor (3, 7, 9) keep their states; the rest are deleted.
        with mock.patch.object(retention, 'FULL_STRIDE', 4):
            doc = retention.plan(man_path)
        self.assertEqual(sorted(c['boundary'] for c in doc['checkpoints']), [1, 2, 5, 6])
        retention.apply(doc, self.node.t / 'retention.jsonl')
        present = {r['boundary'] for r in records if Path(r['checkpoint']['path']).exists()}
        self.assertEqual(present, {3, 4, 7, 8, 9, 10})
        by_boundary = {r['boundary']: r for r in records}

        # Boundary 6 is gone: endpoint replay of a lag chain is not supported in this release, so its selection is
        # refused by name before anything is written; kept endpoint 8 (its predecessor 7 intact) stands.
        chain, records = retention.index(man_path)
        before = sorted(p.as_posix() for p in self.node.t.rglob('*'))
        with self.assertRaisesRegex(SystemExit, 'not supported in this release'):
            retention.select(chain, records, STEP_C * 6)
        self.assertEqual(sorted(p.as_posix() for p in self.node.t.rglob('*')), before)
        self.assertIsNone(retention.select(chain, records, STEP_C * 8)['replay'])

        # The selected endpoint 10 keeps its behaviour predecessor in the PRUNE manifest.
        manifest = retention.prune_manifest(chain, records, 10)
        self.assertEqual([k['boundary'] for k in manifest['keep']['selected_checkpoint']], [10])
        self.assertEqual([k['boundary'] for k in manifest['keep']['behaviour_predecessor']], [9])
        self.assertNotIn(9, [p['boundary'] for p in manifest['prune']])

        # The chain's next segment after the pruning carries state 9, still on disk, and runs.
        _, cfg_path, native = chains.current_segment(arm, json.loads(man_path.read_text()), man_path, str(ledger))
        self.assertEqual(json.loads(Path(cfg_path).read_text())['collection_policy_lag_carry_v1']['checkpoint'],
                         by_boundary[9]['checkpoint'])
        self.assertEqual(chains.run_trainer(arm, cfg_path)[0], 0)
        self.assertTrue((native / 'completion.json').exists())

    def test_a_lag_filler_of_one_update_segments_keeps_the_segment_of_its_carry(self):
        _, plan = self.lag_plan(F={'segment_updates': 1})
        arm = chains.load_arm(plan['arms']['F']['file']['path'])
        out = self.node.root / 'fillers' / 'slot1'
        calls = []
        code = chains.run_filler(arm, out, 'w5/filler1', lambda: calls.append(1) or len(calls) > 4)
        self.assertEqual(code, chains.EXIT_STOP)
        run = next(out.glob('run-*'))
        # Segment 3's carry was segment 2's source, segment 1's output: one more segment is kept than without it.
        self.assertEqual(sorted(p.name for p in run.glob('seg-*')), ['seg-00002', 'seg-00003'])
        for s in (1, 2, 3):
            self.assertIn('collection_policy_lag_carry_v1',
                          json.loads((run / 'segments' / f'seg-{s:05d}.json').read_text()))

    def test_segcheck_carries_the_lag(self):
        path, _ = self.lag_plan()
        out = self.node.t / 'segcheck-lag.json'
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(chains.main(['segcheck', '--plan', str(path), '--arm', 'C', '--out', str(out)]), 0)
        # Two one-update segments (seg-b carrying the lag) reach the states of one two-update lag run.
        record = json.loads(out.read_text())
        self.assertTrue(record['pass'])
        self.assertEqual(record['states_whole'], record['states_segmented'])


if __name__ == '__main__':
    unittest.main()
