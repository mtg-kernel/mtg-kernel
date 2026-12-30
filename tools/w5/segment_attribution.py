"""Opt-in scratch handoff diagnostics for a fresh, isolated W5 driver.

    with observe(chains) as handoffs:
        status = chains.drive(args)  # the caller's existing, authorized invocation
    durable, bad = chains.read_commits(cdir)
    rows = analyze(index_rows, handoffs, durable=durable)

No launcher, output files, patches to the driver, or probes in other threads.
Only the driver thread is traced. Tracing adds overhead (especially to Python
loops). These are diagnostic wall intervals, not uninstrumented timings.

An index gap runs from one chain_ledger.unix_seconds reading to the next.
It includes an ordinary update. The per-pair reference is the mean spacing
inside the following segment. Excess over that reference is an estimate.
The monotonic driver window starts when the trainer returns to run_reaped
and ends after the next Popen or follower handoff, before polling/waiting.
It excludes trainer teardown before return and can overlap trainer startup.
Only reaper signal and join time enter the handoff, never concurrent reaper
work. The exclusive phase_ns sum to wall_ns. Copy includes copy2 metadata,
gzip includes stream setup and close, and index_lock includes entry and exit.
Residual includes unclassified setup, logging and control flow. Never sum
across clocks, CPU ledgers, or inclusive durable-log timers. In particular
persist_seconds includes the pre-copy segment and post-copy tree checks.
"""
import inspect
import math
import sys
import time
from collections import Counter
from contextlib import contextmanager
from itertools import groupby


def _key(row):
    return row['segment'], row['boundary'], row.get('instance')


def _full_scratch(row):
    return (row and row['how'] == 'scratch' and not row['cut'] and row['updates'] == 16
            and row['boundary'] == row['offset'] + 16 and len(row.get('trainer_attempts', ())) <= 1)


def _timers(durable):
    """Match a housekeeping line only to the commit immediately before it."""
    timers = {}
    prior = None
    for row in durable:
        if row['event'] == 'commit' and _full_scratch(row):
            if _key(row) in timers:
                raise ValueError('ambiguous scratch commit')
            timers[_key(row)] = dict(commit_unix=row['unix'], state=row['state'],
                                     persist_seconds=row['persist_seconds'])
            prior = row
        else:
            if prior and row['event'] == 'housekeeping' and row['segment'] == prior['segment']:
                timers[_key(prior)].update(housekeeping_unix=row['unix'], housekeeping_seconds=row['seconds'])
            prior = None
    return timers


def _aligned(sample, previous, end):
    return (sample and sample['state'] and sample['state'] == previous.get('after_state_sha256')
            and previous['unix_seconds'] <= sample['commit_unix'] <= sample.get('housekeeping_unix', end) <= end)


def analyze(index_rows, handoffs=(), *, durable=()):
    """Read one chain in index order. Keep complete, contiguous same-instance
    16-update pairs only. Absent trace data stays absent, never inferred from
    a commit timestamp or averaged across unaligned segments. Both optional
    inputs must come from this chain. A clock reversal, state mismatch or
    out-of-gap commit cannot align a sample. Use saved rows, not a live scan.
    """
    windows = {}
    for row in handoffs:
        key = _key(row)
        if key in windows:
            raise ValueError('ambiguous driver handoff')
        windows[key] = row
    timers = _timers(durable)
    previous = None
    result = []
    for segment, group in groupby(index_rows, key=lambda r: r['segment']):
        rows = list(group)
        first = rows[0]
        instance = first.get('instance')
        if instance is None or len(rows) != 16 or any(
                r['iteration'] != i or r['boundary'] != first['boundary'] + i or r.get('instance') != instance
                for i, r in enumerate(rows)):
            previous = None
            continue
        stamps = [r.get('unix_seconds') for r in rows]
        if not all(type(t) in (int, float) and math.isfinite(t) for t in stamps) or any(
                b < a for a, b in zip(stamps, stamps[1:])):
            previous = None
            continue
        if (previous and previous['segment'] + 1 == segment and previous['boundary'] + 1 == first['boundary']
                and previous.get('instance') == instance and previous['unix_seconds'] <= stamps[0]):
            key = _key(previous)
            gap = stamps[0] - previous['unix_seconds']
            normal = (stamps[-1] - stamps[0]) / 15
            driver, timer = windows.get(key), timers.get(key)
            if not _aligned(timer, previous, stamps[0]):
                timer = None
            if not _aligned(driver, previous, stamps[0]) or (timer and timer['commit_unix'] != driver['commit_unix']):
                driver = None
            result.append(dict(segment=key[0], boundary=key[1], instance=instance,
                               receipt_unix_seconds=dict(gap=gap, mean_intra=normal, estimated_excess=gap - normal),
                               durable=timer, driver=driver))
        previous = rows[-1]
    return result


def _lines(fn, **phases):
    """Resolve statement anchors once, before installing the trace. Line numbers
    can move. A changed or removed anchor requires reviewing the mapping.
    """
    lines, start = inspect.getsourcelines(fn)
    labels = {}
    for phase, prefixes in phases.items():
        for prefix in prefixes:
            hits = [start + i for i, line in enumerate(lines) if line.lstrip().startswith(prefix)]
            if not hits:
                raise ValueError(f'{fn.__qualname__}: missing attribution anchor {prefix!r}')
            for line in hits:
                labels[line] = phase
    return labels


def _locations(ch):
    # A line event precedes the statement. Untraced callees (including
    # generators consumed by sorted) are charged to that statement.
    locations = {
        ch.drive_locked: ('residual', _lines(ch.drive_locked, guard_wait=['time.sleep(poll)'])),
        ch.run_reaped: ('reaper_setup', _lines(ch.run_reaped, begin=['stop.set()'], reaper_join=['t.join()'],
                                               config_check=['lag = Path(config_path)'],
                                               residual=['return code, killed, count[0]'])),
        ch.run_trainer: ('launch', _lines(ch.run_trainer, dispatched=['if deadline is None:'])),
        ch.Follower.run: ('launch', _lines(ch.Follower.run, follow_hand=['self.hand(config_path)'],
                                           dispatched=['while True:'])),
        ch.current_segment: ('config', _lines(ch.current_segment, config_write=['write(path, cfg,'],
                                              manifest_write=['write(man_path, man,'])),
        ch.persist: ('residual', _lines(
            ch.persist,
            enumerate=['done = sorted(', 'for f in sorted(', 'dirs = {tmp}', 'for d in sorted('],
            metadata=['if not f.is_file()', 'rel = f.relative_to(', 'if scratch_bulk(', 'if rel.parts',
                      'target / ', 'dst = tmp / rel', 'dst.parent.mkdir(', 'copied += dst.stat()',
                      'files.append(', 'tmp.mkdir('],
            pins=['keep = scratch_kept_state(', 'require(dst.exists()'],
            monitor=['monitor.record_all('], final_reap=['reap(native)'],
            cleanup=['shutil.rmtree('], copy=['shutil.copy2('],
            gzip=['with open(f,', 'shutil.copyfileobj('],
            syncfs_open=['sync_fd = syncfs_open('], syncfs=['syncfs_fd('],
            file_sync=['fsync_path(dst)'], directory_sync=['fsync_path(d)'],
            marker_write=['marker.write_text(', "'kept': {"], marker_sync=['fsync_path(marker)'],
            stage_sync=['fsync_path(tmp)'], index_lock=['with retention.index_lock('],
            unmount=['unmount(native)'], swap=['os.rename('], parent_sync=['fsync_path(native.parent)'])),
    }
    for name, phase in {
            'guard_admit': 'admission', 'stopped': 'stop_checks', 'reached_stop': 'stop_checks',
            'repin_first_hold': 'stop_checks', 'carried_from_stopped': 'stop_checks',
            'carried_tree_held': 'tree_check', 'carried_trees_unlinked': 'tree_check',
            'carried_dirs_apart': 'tree_check', 'carried_segment_ok': 'segment_check',
            'scratch_settle': 'settle', 'scratch_link': 'mount', 'quarantine': 'quarantine',
            'record_commit': 'commit', 'compress_config': 'config_gzip', 'record_housekeeping': 'housekeeping',
    }.items():
        locations[getattr(ch, name)] = (phase, {})
    return {fn.__code__: spec for fn, spec in locations.items()}


class _Trace:
    def __init__(self, ch, clock):
        self.locations = _locations(ch)
        self.drive = ch.drive_locked.__code__
        self.clock = clock
        self.handoffs = []
        self.active = False

    def switch(self, phase):
        # Partition a single thread's timeline. Entering a nested phase
        # suspends its parent. No inclusive timers enter this accumulator.
        if phase == 'begin':
            self.start = self.last = self.clock()
            self.totals = Counter()
            self.receipt = None
            self.phase = 'reaper_signal'
            return
        if self.totals is None or phase == self.phase:
            return
        now = self.clock()
        self.totals[self.phase] += now - self.last
        self.last, self.phase = now, phase
        if phase == 'dispatched':
            # A retry without a fresh commit invalidates the pending pair.
            self.pending = None
            if self.receipt is not None:
                self.pending = dict(self.receipt, wall_ns=now - self.start, phase_ns=dict(self.totals))
            self.totals = None

    def committed(self, row):
        if not _full_scratch(row):
            self.pending = None
            return
        if (self.pending and self.pending['segment'] + 1 == row['segment']
                and self.pending['boundary'] == row['offset'] and self.pending['instance'] == row['instance']):
            self.handoffs.append(self.pending)
        self.pending = None
        self.receipt = dict(segment=row['segment'], boundary=row['boundary'], instance=row['instance'],
                            persist_sync=self.sync, commit_unix=row['unix'], state=row['state'])

    def __call__(self, frame, event, arg):
        code = frame.f_code
        if code is self.drive:
            arm = frame.f_locals['arm']
            self.active = bool(arm.get('scratch_root')) and arm.get('segment_updates') == 16
            self.sync = arm.get('persist_sync', 'fsync')
            self.totals = self.pending = self.receipt = None
            self.phase = 'residual'
        if not self.active or code not in self.locations:
            return None
        default, lines = self.locations[code]
        outer = self.phase
        self.switch(default)
        frame.f_trace_lines = bool(lines)

        def local(frame, event, arg):
            if event == 'line':
                self.switch(lines.get(frame.f_lineno, default))
            elif event == 'return':
                if code is self.drive:
                    self.active = False
                elif default == 'commit' and self.totals is not None:
                    self.committed(arg)
                self.switch(outer)
            return local
        return local


@contextmanager
def observe(chains, *, clock=time.monotonic_ns):
    """Install before calling the driver. Collect only adjacent, fully committed
    scratch segments. A STOP, cut, crash, retry or restart cannot bridge a pair.
    The clock argument is for deterministic tests.
    """
    if sys.gettrace() is not None:
        raise RuntimeError('segment attribution needs a dedicated untraced driver thread')
    trace = _Trace(chains, clock)
    sys.settrace(trace)
    try:
        yield trace.handoffs
    finally:
        sys.settrace(None)
