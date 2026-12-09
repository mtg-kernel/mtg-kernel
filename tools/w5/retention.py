"""W5 retention, budget and replay selection (collab LANES/lead/W5-DESIGN.md v1.3 sections 2.2 and 9; E7).

A chain is a sequence of native training segments (`native_expanded_training_run_v1` configs) listed in a chain
manifest (schema `w5-chain/v1`):

  {"schema": "w5-chain/v1", "chain": "w5/chain1", "arm": "X" | "C", "launched_unix": 1.0e9,
   "x_cap_seconds": 907200.0,  (optional; the X cap frozen at Stage 0, default 10.5 days)
   "snapshot_dir": "/abs/dir",  (optional; default <manifest stem>-snapshots beside the manifest)
   "c_wall_seconds": 604800.0,  (optional, C manifests; the projection horizon, default the 7-day C wall)
   "segments": [{"config": "/abs/seg-000.json", "offset": 0}, ...]}

A segment entry may also carry `root` and `updates` (the chain driver, tools/w5/chains.py, writes them from the
config it wrote); then the config is not read again, which keeps a long C chain's manifest cheap to load.

`offset` is the global update index of the segment's first iteration. Boundary b is the state after b updates
(b = 0 is the parent). Every segment receipt records the update's after-state hash; with `chain_ledger` it also
records the chain-only ledger (`w5-chain-ledger/v1`).

Rules (frozen in the design):
- Full states: X chains keep every boundary b with b % 64 == 0. C chains keep b % 4096 == 0, and b % 64 == 0
  within the most recent 4,096 updates. Every other checkpoint is pruned once its segment and the next one are
  complete (a live segment resumes from its own checkpoints and the next segment's source).
- Lag (mtg-kernel `collection_policy_lag_v1`, off in every chain until a signed declaration): a run from state b
  (a resume or a continuation) plays its first batch on state b - 1, the input b's update recorded. Every rule
  here that keeps b's full state keeps b - 1's too (`behaviour_predecessors`). Whether a chain runs the lag is
  decided by one authority, the arm file its plan pins and that arm's base, each read through its pin (`arm_lag`):
  a pinned file that is unreadable or differs from its pin counts as the lag (fail closed); unpinned chain files
  (index rows, segment configs) decide nothing. Endpoint replay of a lag chain is
  not supported in this release (LAG_REPLAY_REFUSED): select, replay_config and prune_manifest refuse it before
  anything is written, so a lag endpoint is a kept one.
- Trajectories (`collect/episode-*.json` and their EX1/W5 search-target sidecars `collect/ex1-*.json`): kept for
  the most recent 64 complete segments (rolling).
- Projection (C chain): R-hat(t) = CPU(t) + rate(last 24 h, or since launch) x (7 days - t).
- Snapshots (X chain): from the first update whose ledger passes 0.85 R-hat, every update keeps a weights-only
  snapshot while R_i is open, if (measured snapshot bytes) x (projected updates between 0.85 and 1.10 R-hat) fits
  30 GB. A snapshot (`checkpoint_container_v1 weights-snapshot`) is the parameters alone, about a third of a full
  state; it is cut from the full checkpoint before that checkpoint is pruned, and checked against the recorded
  after-state hash. For play it is materialized (`checkpoint_container_v1 materialize`): the same parameters with
  zero moments. It never resumes training.
- Pause at 1.10 R-hat while C runs. When C ends, R_i is its final ledger; X's endpoint is the first boundary whose
  ledger is at or past R_i. If X paused below R_i, it resumes with `stop_at_usec = R_i`.
- Selection: the endpoint's checkpoint if kept, else its weights-only snapshot, else a replay from the nearest
  kept full state at or before it, which must reproduce every recorded hash. Then a PRUNE manifest lists every
  non-selected full state and snapshot, by kind.
- S learners (XS): a full state is two files, the S checkpoint record (`checkpoint.json`, schema
  `w5-s-learner-checkpoint/v1`) and the S container it pins (`s-train-state.bin`). The container's pin comes from
  the durable update receipt (`update.json` `s_learner.state`) into the index, never from the record, so a
  missing or damaged record cannot hide or redirect it. Every rule above treats the pair as one state: planned
  container first, pruned, kept, verified and counted together, never a file a surviving state uses, no path
  twice (`checkpoint_parts`).

Commands:
  retention.py index CHAIN.json                    per-update index (cached in INDEX next to the manifest; a
                                                   long-lived caller keeps it in memory with IndexCache)
  retention.py snapshot CHAIN.json BINARY --from B  weights-only snapshots of every unpruned checkpoint from B
  retention.py plan CHAIN.json [--snapshot-from B]  rolling prune plan (checkpoints, trajectories) as JSON
  retention.py apply PLAN.json [--hold DIR]         delete (or move to a same-volume hold folder) and log
  retention.py project C_CHAIN.json [--now T]      R-hat and the C chain's rate
  retention.py decide X_CHAIN.json C_CHAIN.json [--c-ended] [--x-running-seconds S] [--now T]
  retention.py select X_CHAIN.json R_USEC          endpoint, and the replay spec when its state is not kept
  retention.py replay-config X_CHAIN.json SPEC.json OUT.json OUTPUT_DIR
  retention.py verify-replay SPEC.json REPLAY_OUTPUT_DIR
  retention.py prune-manifest CHAIN.json SELECTED_BOUNDARY OUT.json
  retention.py guard --cap-bytes N [--next-bytes M] [--chain CHAIN.json ...] ROOT [ROOT ...]
"""
import argparse
import codecs
import contextlib
import copy
import hashlib
import io
import math
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import zlib
from array import array
from collections.abc import Sequence
from pathlib import Path

FULL_STRIDE = 64
C_LONG_STRIDE = 4096
C_RECENT = 4096
TRAJECTORY_SEGMENTS = 64
# A trajectory and its search-target sidecar roll off together.
TRAJECTORY_GLOBS = ('*/attempt-*/collect/episode-*.json', '*/attempt-*/collect/ex1-*.json')
DAY = 86400.0
HORIZON = 7 * DAY
SNAPSHOT_TRIGGER = 0.85
PAUSE_AT = 1.10
SNAPSHOT_CAP_BYTES = 30 * 10**9
X_CAP_SECONDS = 10.5 * DAY  # default; a chain manifest's `x_cap_seconds` (frozen at Stage 0) overrides it
HISTORY_KINDS = ('initial', 'completed_iteration')
INDEX_SCHEMA = 'w5-chain-index/v1'


def read(path):
    return json.loads(Path(path).read_text(encoding='utf-8'))


def write(path, doc):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + '.tmp')
    tmp.write_text(json.dumps(doc, indent=1) + '\n', encoding='utf-8')
    os.replace(tmp, path)


def sha(path):
    with open(path, 'rb') as f:
        if hasattr(hashlib, 'file_digest'):
            return hashlib.file_digest(f, 'sha256').hexdigest()
        h = hashlib.sha256()
        for block in iter(lambda: f.read(1 << 20), b''):
            h.update(block)
    return h.hexdigest()


def state_pin(update_doc):
    """The S or wide container an update published (`update.json`'s `s_learner.state` or `w_learner.state`, the
    wide net-8w128 learner's, which retention treats exactly as S's), or None for net-8."""
    return (update_doc.get('s_learner') or update_doc.get('w_learner') or {}).get('state')


def checkpoint_parts(pin, state=None):
    """The files of one full train state, container first: an S update's container (`state`, from the durable
    update receipt, never from the record) and the checkpoint itself. Each part is {'path', 'sha256', 'part'}."""
    parts = []
    if state is not None:
        parts.append({'path': Path(state['path']).as_posix(), 'sha256': state['sha256'], 'part': 's_state'})
    parts.append({'path': Path(pin['path']).as_posix(), 'sha256': pin['sha256'], 'part': 'checkpoint'})
    return parts


def record_parts(rec):
    return checkpoint_parts(rec['checkpoint'], rec.get('state'))


def state_present(pin, state=None):
    """Every file of the state exists."""
    return all(Path(p['path']).exists() for p in checkpoint_parts(pin, state))


def state_present_any(pin, state=None):
    """Some file of the state exists."""
    return any(Path(p['path']).exists() for p in checkpoint_parts(pin, state))


def state_intact(pin, state=None):
    """Every file of the state exists and matches its pin."""
    return all(Path(p['path']).exists() and sha(p['path']) == p['sha256'] for p in checkpoint_parts(pin, state))


def load_chain(path):
    chain = read(path)
    if chain.get('schema') != 'w5-chain/v1' or chain.get('arm') not in ('X', 'C'):
        raise SystemExit('stop: not a w5-chain/v1 manifest with arm X or C')
    offset = chain_start(chain)
    for seg in chain['segments']:
        if seg['offset'] != offset:
            raise SystemExit(f'stop: segment offsets are not contiguous from {chain_start(chain)}')
        if 'root' not in seg or 'updates' not in seg:
            cfg = read_config(seg['config'])
            seg['root'] = cfg['output_directory']
            seg['updates'] = len(cfg['iterations'])
        offset += seg['updates']
    return chain


def read_config(path):
    """A segment config, or its `<name>.gz` form (chains.py compresses finished scratch segments' configs)."""
    p = Path(path)
    if not p.exists() and p.with_name(p.name + '.gz').exists():
        import gzip
        with gzip.open(p.with_name(p.name + '.gz'), 'rb') as f:
            return json.loads(f.read().decode('utf-8'))
    return read(p)


def segment_complete(seg):
    return Path(seg['root'], 'completion.json').exists()


def index_path(chain_path):
    return Path(chain_path).with_suffix('.index.jsonl')


def chain_start(chain):
    """The boundary the manifest's first segment starts from: 0 (the parent), or a carried continuation's boundary B
    (chains.py `carry`: the chain keeps the global update numbering of the chain it continues)."""
    return (chain.get('carry') or {}).get('boundary', 0)


def unlinked_inside(path, top):
    """`path` has no symlink in any component, no `..` component, and lies inside `top` (both made absolute, `top`
    resolved)."""
    absolute = os.path.abspath(path)
    return '..' not in Path(path).parts and os.path.realpath(absolute) == absolute and \
        Path(top).resolve() in Path(absolute).parents


def own_files(seg_root, *paths, own_dir=None):
    """A carried chain's segment and the files it indexes resolve inside the segment's own chain directory (no link
    out of it), so an index never labels another chain's files with the continuation's boundaries. The segment has
    no link in its path and, given `own_dir` (the manifest's directory), is a direct child of it; every file has no
    link in its path and lies inside the segment (an iteration linked to another iteration is refused)."""
    seg_root = Path(seg_root)
    chain_dir_real = seg_root.parent.resolve()
    real_seg = seg_root.resolve()
    if seg_root.is_symlink() or real_seg.parent != chain_dir_real:
        raise SystemExit(f'stop: {seg_root} is a link or resolves outside its chain directory')
    seg_abs = os.path.abspath(seg_root)
    if os.path.realpath(seg_abs) != seg_abs or (
            own_dir is not None and os.path.dirname(seg_abs) != os.path.abspath(own_dir)):
        raise SystemExit(f'stop: {seg_root} has a link in its path or is not a segment of {own_dir}')
    for p in paths:
        if real_seg not in Path(p).resolve().parents or not unlinked_inside(p, seg_root):
            raise SystemExit(f'stop: {p} resolves outside its segment {seg_root} or has a link in its path')


def guarded(chain):
    """A chain under the link and containment guards: a carried continuation, or an ordinary chain whose manifest
    names `guards` (chains.py `guards` input; set once, never removed). Ordinary chains: unchanged behaviour."""
    return bool(chain.get('carry') or chain.get('guards'))


def carried_dir(chain, chain_path):
    """`scan`'s extra argument for a carried chain (its manifest's directory); none for an ordinary chain, whose
    call stays as before."""
    return (Path(chain_path).parent,) if guarded(chain) else ()


def scan(chain, known, own_dir=None, *, refuse_gap=None):
    """Index records of the completed updates after the first `known` ones (the records already indexed), in order,
    stopping at the first update without its receipt (a segment's iterations complete in order)."""
    known += chain_start(chain)  # a boundary from here on: a carried chain's records start at update B
    carried = guarded(chain)
    new = []
    for s, seg in enumerate(chain['segments']):
        if seg['offset'] + seg['updates'] <= known:
            continue
        if os.path.ismount(seg['root']):  # an in-flight scratch segment (chains.py): indexed once persisted
            return new
        for i in range(max(0, known - seg['offset']), seg['updates']):
            complete = Path(seg['root'], 'iterations', f'{i:06d}', 'complete.json')
            if not complete.exists():
                if not new or refuse_gap is None:
                    return new
                missing = seg['offset'] + i
                evidence = receipt_gap_evidence(chain, missing)
                if evidence is None:
                    return new
                # A live writer may have published both receipts since the first existence check.
                if not complete.exists():
                    refuse_gap(f'update {missing} has no receipt ({complete.as_posix()}) despite {evidence.as_posix()}')
            receipt = read(complete)
            if carried:  # a carried chain indexes only its own files (a link to another tree is refused)
                own_files(seg['root'], complete, receipt['update']['path'], own_dir=own_dir)
            doc = read(receipt['update']['path'])
            if carried:
                own_files(seg['root'], doc['checkpoint']['path'], own_dir=own_dir)
            ledger = receipt.get('chain_ledger') or {}
            rec = {'update': seg['offset'] + i, 'boundary': seg['offset'] + i + 1, 'segment': s, 'iteration': i,
                   'after_state_sha256': doc['after_state_sha256'], 'checkpoint': doc['checkpoint'],
                   'state': state_pin(doc),
                   'ledger_usec': ledger.get('usec'), 'unix_seconds': ledger.get('unix_seconds'),
                   'instance': ledger.get('instance')}
            if receipt.get('collection_policy_lag_v1'):
                rec['lag'] = 1  # a run from this state plays its first batch on the one before (absent otherwise)
            new.append(rec)
    return new


@contextlib.contextmanager
def index_lock(chain_path):
    """The chain index file's writers (`index`, `IndexCache.refresh`) take turns: each reads, scans and appends under
    this lock, so no two append the same records."""
    path = Path(chain_path).with_suffix('.index.lock')
    with open(path, 'a+b') as f:
        if os.name == 'nt':
            import msvcrt
            f.seek(0)
            while True:
                try:
                    msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except OSError:
                    time.sleep(0.05)
            try:
                yield
            finally:
                f.seek(0)
                msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl
            fcntl.flock(f.fileno(), fcntl.LOCK_EX)
            try:
                yield
            finally:
                fcntl.flock(f.fileno(), fcntl.LOCK_UN)


def carried_output_unlinked(out, *dirs):
    """A standalone output for a carried chain: the file, its temporary and the named directories have no link in
    their paths, and nothing inside the directories is a link."""
    out = Path(out)
    paths = [out, out.with_suffix(out.suffix + '.tmp'), *[Path(d) for d in dirs if d]]
    for p in paths:
        absolute = os.path.abspath(p)
        if '..' in Path(p).parts or os.path.islink(p) or os.path.realpath(absolute) != absolute:
            raise SystemExit(f'stop: {p} is a link, lies under one or has a ".." component (a carried chain)')
    for d in dirs:
        if d and Path(d).is_dir():
            for dirpath, dirnames, filenames in os.walk(d, followlinks=False):
                for entry in dirnames + filenames:
                    if os.path.islink(os.path.join(dirpath, entry)):
                        raise SystemExit(f'stop: {os.path.join(dirpath, entry)} is a link (a carried chain)')


def is_carried(chain_path):
    """True when `chain_path` is a readable carried manifest (one with `carry`)."""
    try:
        return Path(chain_path).is_file() and guarded(read(chain_path))
    except (OSError, ValueError):
        return False


def carried_files_unlinked(chain_path):
    """A carried manifest's chain directory, manifest, index, index lock and index temp have no link in any
    component (a link could hand the continuation another chain's index or lock, or append to it)."""
    chain_path = Path(chain_path)
    cache = index_path(chain_path)
    for p in (chain_path.parent, chain_path, cache, chain_path.with_suffix('.index.lock'),
              cache.with_suffix(cache.suffix + '.tmp')):
        absolute = os.path.abspath(p)
        if '..' in Path(p).parts or os.path.islink(p) or os.path.realpath(absolute) != absolute:
            raise SystemExit(f'stop: {p} is a link or lies under one (a carried chain)')


def carried_index_head_ok(chain, chain_path, cache):
    """A carried chain's index starts with its own first update: update B, local segment 0, a checkpoint with no
    link in its path inside the manifest's directory (a copied predecessor's or another continuation's index is
    refused before its rows are used or counted)."""
    if not guarded(chain) or not Path(cache).exists():
        return
    with open(cache, 'rb') as f:
        line = f.readline()
        while line and not line.strip():  # the readers skip blank lines: so does this check
            line = f.readline()
    if not line.strip():
        return
    rec = json.loads(line)
    ck = (rec.get('checkpoint') or {}).get('path', '')
    if rec.get('update') != chain_start(chain) or rec.get('segment') != 0 or \
            not unlinked_inside(ck, Path(chain_path).parent):
        raise SystemExit(f'stop: {cache} does not start at the carried boundary {chain_start(chain)} '
                         f'with this chain\'s own checkpoint')


def index(chain_path):
    """One record per completed update: update, boundary, segment, after-state hash, checkpoint pin, ledger."""
    if is_carried(chain_path):
        carried_files_unlinked(chain_path)
    with index_lock(chain_path):
        return index_locked(chain_path)


def index_locked(chain_path):
    chain = load_chain(chain_path)
    cache = index_path(chain_path)
    records = []
    torn = torn_tail(cache) if cache.exists() else None
    if torn is not None:  # read the complete lines only; the torn bytes are checked and cut below
        with open(cache, 'rb') as f:
            text = f.read(torn.start).decode('utf-8')
        records = [json.loads(line) for line in unrepeated(cache, text.splitlines())]
    elif cache.exists():
        records = [json.loads(line) for line in unrepeated(cache, cache.read_text(encoding='utf-8').splitlines())]
    if torn is None or records:  # (no complete row yet: nothing to check before the recovery)
        carried_index_head_ok(chain, chain_path, cache)
    if any('state' not in r for r in records):
        if torn is not None:  # the migration rewrites every line: never after a recovery
            refuse_tail(cache, torn, chain_start(chain) + len(records), 'the index also needs its S-container '
                        'migration, which rewrites every line')
        # Caches written before S containers were tracked: read each record's container pin from its durable
        # update receipt once, then rewrite the cache (each line as it is, a repeated line too).
        migrate(chain_path, chain)
        records = [json.loads(line) for line in unrepeated(cache, cache.read_text(encoding='utf-8').splitlines())]
    if torn is not None:
        recover_tail(chain, chain_path, cache, torn, len(records))
    new = scan(chain, len(records), *carried_dir(chain, chain_path))
    if new:
        with open(cache, 'ab') as f:
            terminate(f)
            f.write(''.join(json.dumps(rec) + '\n' for rec in new).encode('utf-8'))
    return chain, records + new


def terminate(f):
    """Before an append (`f` open in 'ab'): a last line left without its newline (an interrupted append whose record
    is complete, which `index` reads as a line) gets one, so the new lines never join it."""
    f.flush()  # the size on disk includes what this handle wrote
    size = os.fstat(f.fileno()).st_size
    if size:
        with open(f.name, 'rb') as r:
            r.seek(size - 1)
            if r.read(1) != b'\n':
                f.write(b'\n')


class TornTail:
    """An index file's last line, as the readers split lines (`BREAK`), when no reader can use it: not empty and not
    one complete JSON object (an append stopped just before its newline, which the next append adds). `start` is the
    offset just past the line break before it (0 when there is none), `size` the file's size."""

    def __init__(self, start, size, fragment):
        self.start, self.size, self.fragment = start, size, fragment


# What ends a line for the index readers (str.splitlines of the UTF-8 text: LF, CR, VT, FF, FS, GS, RS, U+0085,
# U+2028, U+2029), as bytes. The rows themselves are ASCII JSON with none of these.
BREAK = re.compile(rb'[\n\r\x0b\x0c\x1c\x1d\x1e]|\xc2\x85|\xe2\x80[\xa8\xa9]')


def torn_tail(cache, block=1 << 16):
    """The index file's torn tail (`TornTail`), or None. Read backward from the end in blocks (never the whole file
    for a clean one)."""
    with open(cache, 'rb') as f:
        size = f.seek(0, 2)
        pos, tail, start = size, b'', 0
        while pos > 0:
            step = min(block, pos)
            pos -= step
            f.seek(pos)
            tail = f.read(step) + tail
            last = None
            for last in BREAK.finditer(tail):
                pass
            if last is not None:  # (a break split across blocks is found once the block before is read)
                tail, start = tail[last.end():], pos + last.end()
                break
    if not tail:
        return None
    try:
        if isinstance(json.loads(tail.decode('utf-8')), dict):
            return None
    except ValueError:
        pass
    return TornTail(start, size, tail)


def log_repeat(cache):
    print(json.dumps({'event': 'index-repeated-line', 'index': Path(cache).as_posix()}), file=sys.stderr, flush=True)


def unrepeated(cache, lines):
    """The non-empty lines, without a line equal to the non-empty line before it (one append written twice: a
    record is one update, so two equal lines are one record). The file keeps the repeat; every reader skips it."""
    prev = None
    for line in lines:
        if not line:
            continue
        if line == prev:
            log_repeat(cache)
            continue
        prev = line
        yield line


def tail_receipt(chain, u):
    """Where update `u`'s receipt is (for a refusal message)."""
    for seg in chain['segments']:
        if seg['offset'] <= u < seg['offset'] + seg['updates']:
            return Path(seg['root'], 'iterations', f"{u - seg['offset']:06d}", 'complete.json').as_posix()
    return f'(no segment of the manifest holds update {u})'


def refuse_tail(cache, torn, u, why):
    print(json.dumps({'event': 'index-tail-refused', 'index': Path(cache).as_posix(), 'update': u,
                      'start': torn.start, 'size': torn.size, 'why': why}), file=sys.stderr, flush=True)
    raise SystemExit(f'stop: {Path(cache).as_posix()}: the last line (bytes {torn.start} to {torn.size}) is a torn '
                     f'append of the row of update {u}, and {why}; nothing was changed (restore the receipt, or '
                     f'repair the index by hand)')


def receipt_gap_evidence(chain, missing):
    """Only a torn-tail recovery checks beyond scan's first missing update. A live prefix has no later receipts."""
    for seg in chain['segments']:
        offset, end = seg['offset'], seg['offset'] + seg['updates']
        if end <= missing:
            continue
        if os.path.ismount(seg['root']):
            break  # scan never indexes still-mounted scratch
        if segment_complete(seg):
            return Path(seg['root'], 'completion.json')
        iterations = Path(seg['root'], 'iterations')
        if iterations.exists():
            for iteration in iterations.iterdir():
                if iteration.name.isascii() and iteration.name.isdecimal():
                    i = int(iteration.name)
                    if missing < offset + i < end and iteration.name == f'{i:06d}':
                        receipt = iteration / 'complete.json'
                        if receipt.exists():
                            return receipt
    return None


def recover_tail(chain, chain_path, cache, torn, known):
    """Under the index lock, an index file whose last line was torn by an interrupted append: the complete lines
    before it are `known` records, so the torn line was the start of update U's row (U = the chain's first update +
    `known`; rows are appended in update order). That row is rebuilt from the update's own receipts exactly as an
    append writes it (`scan`), and must begin with the torn bytes (trailing NULs, which a power cut can leave in
    place of unwritten data, aside). Then the torn bytes alone are cut (truncate, fsync) and the caller appends the
    rows as always. Anything else refuses, with nothing changed: no receipt for U, a receipt that does not read,
    or a row that does not begin with the torn bytes."""
    u = chain_start(chain) + known

    def refuse(why):
        refuse_tail(cache, torn, u, why)
    text, nul, rest = torn.fragment.partition(b'\0')
    if nul and rest.strip(b'\0'):
        refuse('bytes other than NUL follow a NUL in it')
    try:
        new = scan(chain, known, *carried_dir(chain, chain_path), refuse_gap=refuse)
    except Exception as e:  # any receipt that does not read as scan expects (SystemExit, a link refusal, passes)
        refuse(f'the receipt of update {u} does not read ({type(e).__name__}: {e})')
    if not new:
        refuse(f'update {u} has no receipt to rebuild its row from ({tail_receipt(chain, u)})')
    row = json.dumps(new[0]).encode('utf-8')
    if not row.startswith(text):
        refuse(f'the row rebuilt from the receipts of update {u} does not begin with the torn bytes')
    with open(cache, 'r+b') as f:
        if os.fstat(f.fileno()).st_size != torn.size:
            refuse('the file changed size under the index lock (a writer outside the lock)')
        f.truncate(torn.start)
        f.flush()
        os.fsync(f.fileno())
    print(json.dumps({'event': 'index-tail-recovered', 'index': Path(cache).as_posix(), 'update': u,
                      'cut_bytes': torn.size - torn.start}), file=sys.stderr, flush=True)


LINE_BREAK = re.compile('[\n\r\x0b\x0c\x1c\x1d\x1e\x85  ]')  # what str.splitlines splits on


def byte_length(text):
    return len(text) if text.isascii() else len(text.encode('utf-8'))


def stream_lines(f, start=0, chunk=1 << 20):
    """(text, byte offset, byte length) of every non-empty line of `f` from byte `start` on, split as `index` splits
    the file (`read_text(encoding='utf-8').splitlines()`, empty lines skipped), holding one chunk and the line being
    read at a time (a CR-only file or a long line costs that line, not the file)."""
    decoder = codecs.getincrementaldecoder('utf-8')()
    f.seek(start)
    pos, carry, carry_cr = start, [], False
    while True:
        block = f.read(chunk)
        final = not block
        new = decoder.decode(block, final=final)
        if not final and not carry_cr and not LINE_BREAK.search(new):
            carry.append(new)  # still inside one line
            continue
        pieces = (''.join(carry) + new).splitlines(keepends=True)
        carry, carry_cr = [], False
        if not final and pieces:
            last = pieces[-1]
            if last.endswith('\r') or not LINE_BREAK.search(last[-1]):  # unfinished, or a CR a LF may follow
                carry, carry_cr = [pieces.pop()], last.endswith('\r')
        for piece in pieces:
            text = piece.splitlines()[0] if piece else ''
            if text:
                yield text, pos, byte_length(text)
            pos += byte_length(piece)
        if final:
            return


class Prefix:
    """The first `end` bytes of an open file, for `stream_lines` (which seeks and reads)."""

    def __init__(self, f, end):
        self.f, self.end = f, end

    def seek(self, pos):
        return self.f.seek(pos)

    def read(self, n):
        return self.f.read(max(0, min(n, self.end - self.f.tell())))


def parse_bytes(data, start):
    """(record, offset, length, crc) for every record of index file bytes `data` read from file offset `start`."""
    return [(json.loads(text), start + offset, length, zlib.crc32(text.encode('utf-8')))
            for text, offset, length in stream_lines(io.BytesIO(data))]


class Boundaries:
    """A set of boundaries (`IndexCache.settled`) at one bit per boundary: an integer boundary from 0 below 2**28 is
    a bit (a value equal to one, such as True or 2.0, is the same member, as in a set), anything else is in a set."""
    LIMIT = 1 << 28

    def __init__(self, values=()):
        self.bits, self.count, self.other = bytearray(), 0, set()
        self.update(values)

    def _bit(self, b):
        if type(b) is not int:
            if not isinstance(b, (int, float)) or isinstance(b, float) and not b.is_integer():
                return None
            b = int(b)
        return b if 0 <= b < self.LIMIT else None

    def add(self, b):
        i = self._bit(b)
        if i is None:
            self.other.add(b)
            return
        if i >> 3 >= len(self.bits):
            self.bits.extend(bytes(max((i >> 3) + 1 - len(self.bits), len(self.bits))))
        if not self.bits[i >> 3] & (1 << (i & 7)):
            self.bits[i >> 3] |= 1 << (i & 7)
            self.count += 1

    def update(self, values):
        for b in values:
            self.add(b)

    def __ior__(self, values):
        self.update(values)
        return self

    def __contains__(self, b):
        i = self._bit(b)
        if i is None:
            try:
                return b in self.other
            except TypeError:  # unhashable: never a member
                return False
        return i >> 3 < len(self.bits) and bool(self.bits[i >> 3] & (1 << (i & 7)))

    def __len__(self):
        return self.count + len(self.other)

    def __iter__(self):
        for i, byte in enumerate(self.bits):
            if byte:
                for k in range(8):
                    if byte & (1 << k):
                        yield (i << 3) | k
        yield from self.other


class Missing:
    """A field a record does not have (`IndexRecords` columns)."""
    __slots__ = ()

    def __repr__(self):
        return 'MISSING'


MISSING = Missing()


class IndexChanged(RuntimeError):
    """A cached index line no longer reads as it did: the file was rewritten in place (it is append-only)."""


class IndexRecords:
    """The records of one chain index file as `IndexCache` keeps them: each record's line offset, length and CRC-32
    in the file and the scalar fields that scans over every record read (`FIELDS`) in typed arrays, 60 bytes a
    record; a whole record is parsed again from its line when it is read. A value an array cannot hold exactly
    (None, an integer past 64 bits, a float in an integer field) or a field the record lacks (`MISSING`) is kept
    beside the array for that record alone, so every value reads back exactly as it was parsed. Records without an
    `after_state_sha256` are listed (`lacks_after`: `plan` raises KeyError on them as it always did).

    The index is append-only. A line read again must hold the bytes parsed from it: its length and the CRC-32 of its
    bytes (taken when the record was appended), its one line and all five cached fields are checked, and a
    difference raises `IndexChanged` (logged with the chain and boundary) before the record is used. On POSIX the indexed file stays open, so a replacement cannot change what is read; on
    Windows, which refuses to replace an open file, it is opened for each read and must still be the indexed file.
    Records a read-only cache found but did not write are kept parsed (`extra`)."""

    FIELDS = (('update', 'q'), ('boundary', 'q'), ('ledger_usec', 'q'), ('unix_seconds', 'd'), ('instance', 'q'))

    def __init__(self, path):
        self.path = Path(path)
        self.offsets, self.lengths, self.crcs = array('q'), array('q'), array('I')
        self.lacks_after = set()
        self.values = {name: array(code) for name, code in self.FIELDS}
        self.other = {name: {} for name, _ in self.FIELDS}  # record number to a value its array cannot hold
        self.extra = {}  # record number to a record not in the file (read-only caches)
        self.handle, self.ident = None, None

    def __len__(self):
        return len(self.offsets)

    def append(self, rec, offset, length, crc):
        n = len(self.offsets)
        self.offsets.append(offset)
        self.lengths.append(length)
        self.crcs.append(crc)
        if 'after_state_sha256' not in rec:
            self.lacks_after.add(n)
        for name, code in self.FIELDS:
            v = rec.get(name, MISSING)
            if type(v) is (int if code == 'q' else float) and (code == 'd' or -(1 << 63) <= v < 1 << 63):
                self.values[name].append(v)
            else:
                self.values[name].append(0)
                self.other[name][n] = v

    def append_unwritten(self, rec):
        """A record a read-only cache found past the file's end (kept parsed; it is not in the file)."""
        self.extra[len(self.offsets)] = rec
        self.append(rec, -1, -1, 0)

    def drop_unwritten(self):
        """Forgets the unwritten records (all at the end): the file may now hold them."""
        if not self.extra:
            return
        n = min(self.extra)
        for column in [self.offsets, self.lengths, self.crcs] + list(self.values.values()):
            del column[n:]
        for other in self.other.values():
            for k in [k for k in other if k >= n]:
                del other[k]
        self.lacks_after = {k for k in self.lacks_after if k < n}
        self.extra = {}

    def attach(self, ident):
        """The records index the file now at the path, whose (st_dev, st_ino) is `ident` (None: no file)."""
        self.ident = ident
        if ident is not None and os.name != 'nt':
            f = open(self.path, 'rb')
            st = os.fstat(f.fileno())
            if (st.st_dev, st.st_ino) != ident:
                f.close()
                raise IndexChanged(f'stop: {self.path} was replaced while it was read')
            self.handle = f

    @contextlib.contextmanager
    def reader(self):
        if self.handle is not None:
            yield self.handle
            return
        if self.ident is None:  # no file: only unwritten records
            yield None
            return
        with open(self.path, 'rb') as f:
            st = os.fstat(f.fileno())
            if (st.st_dev, st.st_ino) != self.ident:
                raise IndexChanged(f'stop: {self.path} was replaced under its cached records')
            yield f

    def value(self, name, n):
        other = self.other[name]
        return other[n] if n in other else self.values[name][n]

    def read(self, f, n):
        if n in self.extra:
            return copy.deepcopy(self.extra[n])  # a fresh dict, as a record parsed from its line
        f.seek(self.offsets[n])
        data = f.read(self.lengths[n])
        try:
            text = data.decode('utf-8')
            rec = json.loads(text) if len(data) == self.lengths[n] and zlib.crc32(data) == self.crcs[n] and len(
                text.splitlines()) == 1 else None
        except ValueError:
            rec = None
        bad = rec is None or not isinstance(rec, dict) or any(
            not same(rec.get(name, MISSING), self.value(name, n)) for name, _ in self.FIELDS)
        if bad:
            boundary = self.value('boundary', n)
            print(json.dumps({'event': 'index-changed', 'chain': self.path.parent.name, 'index': self.path.as_posix(),
                              'record': n, 'boundary': None if boundary is MISSING else boundary,
                              'offset': self.offsets[n]}, default=str), file=sys.stderr, flush=True)
            raise IndexChanged(f'stop: {self.path}: the line of record {n} (boundary {boundary}) at byte '
                               f'{self.offsets[n]} changed after it was read; the index is append-only (supervise '
                               f'reads it whole again when restarted)')
        return rec

    def forget_buffer(self):
        """Drops what the kept handle read ahead (a seek to the end resets a BufferedReader's buffer): bytes past the
        complete lines may have been a torn tail that another writer's recovery has since cut and rewritten."""
        if self.handle is not None:
            self.handle.seek(0, 2)

    def check(self, n):
        """Reads record `n` again (raises `IndexChanged` if its line changed)."""
        if not 0 <= n < len(self.offsets):
            raise IndexError(f'record {n} of {len(self.offsets)}')
        with self.reader() as f:
            return self.read(f, n)

    def column(self, name, numbers, absent):
        """The field's values of the given record numbers, in order. A record without the field gives None
        (`absent='get'`, as `rec.get`) or raises KeyError when it is reached (`absent='raise'`, as `rec[name]`)."""
        values, other = self.values[name], self.other[name]
        if isinstance(numbers, range) and numbers.step == 1:
            chunk = values[numbers.start:numbers.stop]
            pairs = zip(numbers, chunk) if other else None
            if pairs is None:
                return iter(chunk)
        else:
            pairs = ((n, values[n]) for n in numbers)
            if not other:
                return (v for _, v in pairs)

        def read():
            for n, v in pairs:
                if n in other:
                    v = other[n]
                    if v is MISSING:
                        if absent == 'raise':
                            raise KeyError(name)
                        v = None
                yield v
        return read()

    def view(self):
        return IndexView(self, range(len(self.offsets)))


def same(a, b):
    """Equal and of one type (True is not 1), NaN equal to itself."""
    return type(a) is type(b) and (a == b or (isinstance(a, float) and a != a and b != b))


class IndexView(Sequence):
    """A fixed list of `IndexRecords` records (what `IndexCache.refresh` returns, and `IndexCache.active`). It
    supports what the supervise cycle and the pair code do with the list `index` returns: len, truth, an integer
    index (negative too), slices (a view), iteration, reversed, `in`, `index`, `count`, and == / != against a list
    or a view (never equal to a tuple, as a list is not). Each read parses the record from its line (a fresh dict
    each time). It has no list mutation (append, extend, sort, del, item assignment raise), and records appended to
    the cache later are not in it, as with a copied list. `column`, `where` and `lookup` serve the compact fields
    without parsing records."""

    def __init__(self, store, numbers):
        self.store, self.numbers = store, numbers

    def __len__(self):
        return len(self.numbers)

    def __getitem__(self, i):
        if isinstance(i, slice):
            return IndexView(self.store, self.numbers[i])
        n = self.numbers[i]
        with self.store.reader() as f:
            return self.store.read(f, n)

    def __iter__(self):
        if not len(self.numbers):  # nothing to read (the index file may not exist yet)
            return
        with self.store.reader() as f:
            for n in self.numbers:
                yield self.store.read(f, n)

    def __reversed__(self):
        for j in range(len(self.numbers) - 1, -1, -1):
            yield self[j]

    def __eq__(self, other):
        if not isinstance(other, (list, IndexView)):
            return NotImplemented
        return len(self) == len(other) and all(a == b for a, b in zip(self, other))

    __hash__ = None

    def __repr__(self):
        return f'IndexView({len(self)} records of {self.store.path})'

    def column(self, name, absent='raise'):
        """The field of every record, in order, without parsing them (see `IndexRecords.column`)."""
        return self.store.column(name, self.numbers, absent)

    def where(self, name, keep, absent='raise'):
        """The records whose field `name` satisfies `keep`, in order, as a view."""
        picked = array('q', (n for n, v in zip(self.numbers, self.column(name, absent)) if keep(v)))
        if picked and picked[-1] - picked[0] + 1 == len(picked) and all(
                b - a == 1 for a, b in zip(picked, picked[1:])):
            return IndexView(self.store, range(picked[0], picked[-1] + 1))
        return IndexView(self.store, picked)

    def pick(self, positions):
        """The records at the given positions of this view, in that order, as a view."""
        return IndexView(self.store, array('q', (self.numbers[j] for j in positions)))

    def lookup(self, name):
        """A mapping from each value of the field to the last record holding it (as a dict comprehension over the
        records builds it), parsing only the records looked up."""
        return LazyRecords(self.store, {v: n for n, v in zip(self.numbers, self.column(name))})


class LazyRecords:
    """`IndexView.lookup`'s mapping: value to record, the record parsed when it is looked up."""

    def __init__(self, store, numbers):
        self.store, self.numbers = store, numbers

    def __contains__(self, key):
        return key in self.numbers

    def __getitem__(self, key):
        with self.store.reader() as f:
            return self.store.read(f, self.numbers[key])

    def get(self, key, default=None):
        return self[key] if key in self.numbers else default


def fields(records, *names, absent='get'):
    """Iterators over the named fields of every record, in order, from an `IndexView`'s compact columns without
    parsing the records (a record without a field: None with `absent='get'`, KeyError with `absent='raise'`); None
    for any other sequence (then read the records)."""
    if not isinstance(records, IndexView):
        return None
    return [records.column(name, absent) for name in names]


def migrate(chain_path, chain):
    """`index_locked`'s one-time migration of a cache written before S containers were tracked (each record's
    container pin read from its durable update receipt, the file rewritten), streamed: the same bytes, one record in
    memory at a time. Every line is parsed first, so a file that does not parse is left as it is."""
    cache = index_path(chain_path)
    with open(cache, 'rb') as f:
        for text, _, _ in stream_lines(f):
            json.loads(text)
    tmp = cache.with_suffix(cache.suffix + '.tmp')
    with open(cache, 'rb') as f, open(tmp, 'w', encoding='utf-8') as out:
        for text, _, _ in stream_lines(f):
            rec = json.loads(text)
            if 'state' not in rec:
                seg = chain['segments'][rec['segment']]
                complete = Path(seg['root'], 'iterations', f"{rec['iteration']:06d}", 'complete.json')
                rec['state'] = state_pin(read(read(complete)['update']['path']))
            out.write(json.dumps(rec) + '\n')
    os.replace(tmp, cache)


class IndexCache:
    """`index` with the records kept across calls (`chains.py supervise --loop`): under the index lock, a refresh
    reads only the cache file's new lines and the receipts past them, and appends what it finds as `index` does, so
    it returns the same records. A cache file that was replaced or shortened, whose last line lacks its newline, or
    that does not end at the cursor, is read whole again (streamed, as `index` reads it) instead.

    The records are kept compactly (`IndexRecords`: line offsets, lengths and CRC-32s and the scalar fields scans
    read) and returned as an `IndexView`, which parses a record from its line when it is read, so memory grows by
    about 60 bytes a record rather than a parsed record's kilobyte or more. Each refresh reads the last cached line again: a
    line rewritten in place raises `IndexChanged` before the cycle decides anything from it.

    It also keeps what `plan` and `guard` need not look at again:
    - `settled`: boundaries every file of whose full state was found absent. Nothing writes into a completed
      iteration again, so they stay absent; an absent file is never a plan item or a guard count, and it cannot
      shadow an existing one in `plan`'s set of files surviving states use. `active` is the other records (a view),
      rebuilt whenever the records are read whole; boundaries are settled where they always were (`plan`, `guard`).
    - `complete`: segments found with completion.json (never removed).
    - `swept`: complete segments older than the trajectory window whose trajectories were found gone.

    `read_only` (a dry cycle): no lock, nothing written; records found past the file's end are kept parsed."""

    def __init__(self, chain_path, read_only=False):
        self.chain_path = Path(chain_path)
        self.read_only = read_only
        self.records, self.active, self.offset, self.ident = None, None, 0, None
        self.settled, self.complete, self.swept = Boundaries(), set(), set()

    def _stream(self, cache, store, end=None):
        """Reads the cache file into `store` one line at a time (its first `end` bytes, when given); False when a
        record lacks its S-container pin (the file needs `index`'s migration). `self.consumed` is then (bytes read,
        (st_dev, st_ino)) of that read itself. A line equal to the line before it is skipped (`unrepeated`)."""
        with open(cache, 'rb') as f:
            st = os.fstat(f.fileno())
            prev = None
            for text, offset, length in stream_lines(f if end is None else Prefix(f, end)):
                if text == prev:
                    log_repeat(cache)
                    continue
                prev = text
                rec = json.loads(text)
                if 'state' not in rec:
                    return False
                store.append(rec, offset, length, zlib.crc32(text.encode('utf-8')))
            self.consumed = (f.tell(), (st.st_dev, st.st_ino))
        return True

    def _keep(self, view):
        """`active`: the view's records whose boundary is not settled (record numbers, so appends extend it)."""
        settled = self.settled
        return IndexView(view.store, array('q', (n for n, b in zip(view.numbers, view.column('boundary'))
                                                 if b not in settled)))

    def _whole(self):
        """Every record as `index` reads them (the lock is held), streamed; the cursor is then the file's end."""
        chain = load_chain(self.chain_path)
        cache = index_path(self.chain_path)
        torn = torn_tail(cache) if cache.exists() and not self.read_only else None
        if torn is None:
            carried_index_head_ok(chain, self.chain_path, cache)
        store = IndexRecords(cache)
        self.consumed = (0, None)
        if cache.exists() and not self._stream(cache, store, None if torn is None else torn.start):
            if self.read_only:
                raise SystemExit(f'stop: {cache} needs its S-container migration, which a read-only cache does not do')
            if torn is not None:  # the migration rewrites every line: never after a recovery
                refuse_tail(cache, torn, chain_start(chain) + len(store), 'the index also needs its S-container '
                            'migration, which rewrites every line')
            migrate(self.chain_path, chain)  # a cache written before S containers were tracked (once)
            return self._whole()
        if torn is not None:
            if len(store):  # (no complete row yet: nothing to check before the recovery)
                carried_index_head_ok(chain, self.chain_path, cache)
            recover_tail(chain, self.chain_path, cache, torn, len(store))
        new = scan(chain, len(store), *carried_dir(chain, self.chain_path))
        if self.read_only:
            # The cursor is the end of what was read, not a later size: a row another writer appends meanwhile is
            # read at the next refresh, which then reconciles the unwritten records found past it.
            self.offset, self.ident = self.consumed
            store.attach(self.ident if len(store) else None)
            for rec in new:
                store.append_unwritten(rec)
        else:
            if new:
                lines = [(json.dumps(rec) + '\n').encode('utf-8') for rec in new]
                with open(cache, 'ab') as f:
                    terminate(f)
                    f.flush()
                    at = os.fstat(f.fileno()).st_size
                    f.write(b''.join(lines))
                for rec, line in zip(new, lines):
                    store.append(rec, at, len(line) - 1, zlib.crc32(line[:-1]))
                    at += len(line)
            if cache.exists():
                with open(cache, 'ab') as f:
                    terminate(f)
                    st = os.fstat(f.fileno())
                self.offset, self.ident = st.st_size, (st.st_dev, st.st_ino)
            else:
                self.offset, self.ident = 0, None
            store.attach(self.ident if len(store) else None)
        self.records = store
        self.active = self._keep(store.view())
        return chain, store.view()

    def file_rows(self):
        """How many held records come from the index file (not the unwritten rows a read-only cache keeps)."""
        store = getattr(self.records, 'store', self.records)  # the cache's IndexRecords
        return len(store) - len(store.extra)

    def refresh(self):
        """(chain, records), equal to `index(chain_path)` at the same moment (records: an `IndexView`)."""
        if getattr(self, 'carried', None) is None:
            self.carried = is_carried(self.chain_path)
        if self.carried:
            carried_files_unlinked(self.chain_path)
        if self.read_only:
            return self._refresh()
        with index_lock(self.chain_path):
            return self._refresh()

    def _refresh(self):
        cache = index_path(self.chain_path)
        if self.records is None or (getattr(self, 'carried', False) and self.file_rows() == 0):
            return self._whole()  # a carried chain's first file rows always pass the head check of a full read
        try:
            f = open(cache, 'rb')
        except FileNotFoundError:
            return self._whole()
        with f:  # every fallback below runs with no handle open (a migration replaces the file)
            st = os.fstat(f.fileno())
            moved = (st.st_dev, st.st_ino) != self.ident or st.st_size < self.offset
            if not moved:
                f.seek(self.offset)
                data = f.read()
        if moved:
            return self._whole()  # replaced or shortened
        if data and not data.endswith(b'\n'):
            return self._whole()  # a last line without its newline: read as index() reads it
        written = len(self.records) - len(self.records.extra)
        self.records.forget_buffer()  # before any line read past this cursor is used (another writer's recovery)
        if written:
            self.records.check(written - 1)  # the last cached line still reads as cached
        added = self._unrepeated(parse_bytes(data, self.offset), data, written)
        if any('state' not in r for r, _, _, _ in added):
            return self._whole()  # index() migrates the file first
        if self.read_only and added and self.records.extra:
            # The file grew past records this cache found but did not write: forget them, read the file's rows,
            # and find the rest from the receipts again (no record twice, none skipped).
            first = min(self.records.extra)
            self.records.drop_unwritten()
            self.active = IndexView(self.records, array('q', (n for n in self.active.numbers if n < first)))
        chain = load_chain(self.chain_path)
        new = scan(chain, len(self.records) + len(added), *carried_dir(chain, self.chain_path))
        if new and not self.read_only:
            lines = [(json.dumps(r) + '\n').encode('utf-8') for r in new]
            with open(cache, 'ab') as f:
                before = os.fstat(f.fileno())
                moved = (before.st_dev, before.st_ino) != self.ident or before.st_size != self.offset + len(data)
                if not moved:
                    f.write(b''.join(lines))
                    f.flush()
            if moved:
                return self._whole()  # not the file just read (a writer outside the lock): append nothing
            at = self.offset + len(data)
            for rec, line in zip(new, lines):
                added.append((rec, at, len(line) - 1, zlib.crc32(line[:-1])))
                at += len(line)
            data += b''.join(lines)
        if self.records.ident is None and added:  # the file's first records
            self.records.attach(self.ident)
        self.offset += len(data)
        for rec, offset, length, crc in added:
            n = len(self.records)
            self.records.append(rec, offset, length, crc)
            if rec['boundary'] not in self.settled:
                self.active.numbers.append(n)
        for rec in new if self.read_only else ():
            n = len(self.records)
            self.records.append_unwritten(rec)
            if rec['boundary'] not in self.settled:
                self.active.numbers.append(n)
        return chain, self.records.view()

    def _unrepeated(self, added, data, written):
        """`added` (lines read past the cursor, from `data`) without a line equal to the line before it, the last
        cached line before the first (`unrepeated`)."""
        prev = None
        if written and added:
            with self.records.reader() as f:
                f.seek(self.records.offsets[written - 1])
                prev = f.read(self.records.lengths[written - 1])
        out = []
        for item in added:
            line = data[item[1] - self.offset:item[1] - self.offset + item[2]]
            if line == prev:
                log_repeat(self.records.path)
                continue
            prev = line
            out.append(item)
        return out

    def settle(self, boundaries):
        """Records whose full-state files were all found absent leave `active`."""
        if boundaries:
            self.settled |= boundaries
            self.active = self._keep(self.active)


LAG_REPLAY_REFUSED = ('stop: endpoint replay of a collection_policy_lag_v1 chain is not supported in this release; '
                      'use a kept endpoint (a boundary whose state and behaviour predecessor are on disk)')
LAG, LAG_UNKNOWN, LAG_PLAIN = 'lag', 'unknown', 'plain'  # arm_lag results


def arm_lag(chain, absent=None, seen=None):
    """Whether a chain runs `collection_policy_lag_v1`, from its single authority: the arm file its plan pins
    (`arm_file` in the manifest), read through that pin each time, and the base the arm names, through its own pin.
    LAG when either names `collection_policy_lag_v1` of 1 or more, LAG_PLAIN when they match their pins and do not,
    LAG_UNKNOWN when one is unreadable or differs from its pin. A manifest without an arm pin, or whose arm file is
    absent, gives no evidence: LAG_PLAIN, main's behaviour (a lag chain whose arm file was deleted is out of scope:
    its driver cannot run it either). Index row flags and segment configs decide nothing. Read-only. `absent`
    replaces that result for a pinned arm file that is gone (arm_lag_recorded: LAG_UNKNOWN); `seen` (a list)
    receives each pin whose bytes matched, the arm's then the base's."""
    absent = LAG_PLAIN if absent is None else absent
    pin = chain.get('arm_file')
    if pin is None:
        return LAG_PLAIN
    if not (isinstance(pin, dict) and isinstance(pin.get('path'), str)):
        return LAG_UNKNOWN
    docs = []
    try:
        for item in (pin, None):
            if item is None:
                item = docs[0].get('base') if isinstance(docs[0], dict) else None
                if item is None:
                    break
                if not (isinstance(item, dict) and isinstance(item.get('path'), str)):
                    return LAG_UNKNOWN
            # One open and one read: the bytes hashed are the bytes parsed.
            try:
                with open(item['path'], 'rb') as f:
                    data = f.read()
            except FileNotFoundError:
                if item is pin:
                    return absent  # the arm file absent: no evidence (main's behaviour) unless told otherwise
                return LAG_UNKNOWN  # the arm names a base that is gone
            if hashlib.sha256(data).hexdigest() != item.get('sha256'):
                return LAG_UNKNOWN
            if seen is not None:
                seen.append({'path': item['path'], 'sha256': item['sha256']})
            docs.append(json.loads(data.decode('utf-8')))
    except (OSError, ValueError):
        return LAG_UNKNOWN
    if not all(isinstance(d, dict) for d in docs):
        return LAG_UNKNOWN
    values = [d.get('collection_policy_lag_v1') for d in docs]
    if any(v is not None and not (type(v) is int and v >= 0) for v in values):
        return LAG_UNKNOWN
    return LAG if any(v and v >= 1 for v in values) else LAG_PLAIN


def arm_lag_record(chain):
    """The arm decision of a chain and the pins it was read through, to recheck later (arm_lag_recorded): the arm's
    and the base's (None when absent or not read)."""
    seen = []
    status = arm_lag(chain, seen=seen)
    return {'status': status, 'arm': seen[0] if seen else None, 'base': seen[1] if len(seen) > 1 else None}


def arm_lag_recorded(record):
    """arm_lag again through the pins an arm_lag_record names: a recorded-absent arm stays plain (main's
    behaviour); a recorded arm that is now gone is LAG_UNKNOWN, and so is a base other than the recorded one."""
    if record.get('arm') is None:
        return LAG_PLAIN
    seen = []
    status = arm_lag({'arm_file': record['arm']}, absent=LAG_UNKNOWN, seen=seen)
    if status != LAG_UNKNOWN and (seen[1] if len(seen) > 1 else None) != record.get('base'):
        return LAG_UNKNOWN
    return status


def manifest_arm_lag(chain_path):
    """arm_lag of the manifest at `chain_path`, read directly (no index, no lock, no segment config)."""
    return arm_lag(read(chain_path))


def refuse_lag_replay(status, what=''):
    """LAG_REPLAY_REFUSED unless arm_lag is LAG_PLAIN: endpoint replay and replay-based prunes refuse a lag chain and
    a chain whose pinned arm or base cannot be read or checked, before anything is written."""
    if status != LAG_PLAIN:
        extra = ' (the pinned arm or base cannot be read or differs from its pin)' if status == LAG_UNKNOWN else ''
        raise SystemExit(f'{LAG_REPLAY_REFUSED}{extra}{what}')


def behaviour_predecessors(boundaries, lag):
    """Under `collection_policy_lag_v1` (`lag`: arm_lag is not LAG_PLAIN) a run from state b plays its first batch on
    state b - 1: the boundaries b - 1 of the given boundaries, kept wherever b is. The parent (b - 1 = 0) is outside
    the chain's files and is never listed. Without the lag: none."""
    return {b - 1 for b in boundaries if b >= 2} if lag else set()


def keeps_full_state(arm, boundary, latest):
    """Whether boundary b keeps its full train state under the arm's strides."""
    if boundary % FULL_STRIDE:
        return False
    if arm == 'X':
        return True
    return boundary % C_LONG_STRIDE == 0 or boundary > latest - C_RECENT


def snapshot_dir(chain_path, chain):
    path = Path(chain_path)
    return Path(chain.get('snapshot_dir') or path.with_name(path.stem + '-snapshots'))


def snapshot_index_path(chain_path):
    return Path(chain_path).with_suffix('.snapshots.jsonl')


def snapshots(chain_path):
    """Weights-only snapshots by boundary (the last record of a boundary wins; files must still exist)."""
    path = snapshot_index_path(chain_path)
    out = {}
    if path.exists():
        for line in path.read_text(encoding='utf-8').splitlines():
            if line:
                rec = json.loads(line)
                out[rec['boundary']] = rec
    return {b: r for b, r in out.items() if Path(r['path']).exists()}


def snapshot(chain_path, binary, snapshot_from, max_new=None, cache=None):
    """Cuts a weights-only snapshot of every unpruned checkpoint at or past `snapshot_from` that keeps no full
    state and has none yet (the binary verifies the checkpoint against its pin), earliest first and at most
    `max_new` of them. Each snapshot must have been cut from the recorded after-state. With an `IndexCache` the
    records come from it (as `index` would return them) and only the boundaries are read until one qualifies."""
    chain, records = index(chain_path) if cache is None else cache.refresh()
    latest = records[-1]['boundary'] if records else 0
    have = snapshots(chain_path)
    directory = snapshot_dir(chain_path, chain)
    directory.mkdir(parents=True, exist_ok=True)
    made = []

    def walk():  # (boundary, its record when wanted), in order
        if isinstance(records, IndexView):
            for j, b in enumerate(records.column('boundary')):
                yield b, (lambda j=j: records[j])
        else:
            for r in records:
                yield r['boundary'], (lambda r=r: r)
    for b, record in walk():
        if max_new is not None and len(made) >= max_new:
            break
        if b < snapshot_from or b in have or keeps_full_state(chain['arm'], b, latest):
            continue
        rec = record()
        if not Path(rec['checkpoint']['path']).exists():
            continue
        out = directory / f'b{b:09d}.weights'
        if out.exists():
            raise SystemExit(f'stop: {out} exists without an index record')
        run = subprocess.run([binary, 'weights-snapshot', '--input', rec['checkpoint']['path'], '--sha256',
                              rec['checkpoint']['sha256'], '--output', out.resolve().as_posix()],
                             capture_output=True, text=True)
        if run.returncode != 0:
            raise SystemExit(f'stop: weights snapshot of boundary {b} failed: {run.stderr.strip()[-400:]}')
        receipt = json.loads(run.stdout)
        if receipt['cut_from_state_sha256'] != rec['after_state_sha256']:
            raise SystemExit(f'stop: the snapshot of boundary {b} was cut from another state')
        entry = {'boundary': b, 'path': Path(receipt['output']['path']).as_posix(),
                 'sha256': receipt['output']['sha256'], 'bytes': receipt['snapshot_bytes'],
                 'cut_from_state_sha256': receipt['cut_from_state_sha256'],
                 'parameters_sha256': receipt['parameters_sha256']}
        touch_segments([out, receipt['output']['path']])  # a snapshot directory inside a finished segment
        with open(snapshot_index_path(chain_path), 'a', encoding='utf-8') as f:
            f.write(json.dumps(entry) + '\n')
        made.append(entry)
    return made


def probe_snapshot_bytes(records, binary):
    """The size of a weights-only snapshot of the latest checkpoint, cut to a temporary file and deleted."""
    if binary is None:
        return None
    for rec in reversed(records):
        path = Path(rec['checkpoint']['path'])
        if not path.exists() or sha(path) != rec['checkpoint']['sha256']:
            continue
        seg = next((q for q in path.parents if SEGMENT_DIR.fullmatch(q.name)), None)
        # Beside the segment, never inside it: a finished segment gains no file (ByteCounter).
        with tempfile.TemporaryDirectory(dir=seg.parent if seg is not None else path.parent) as tmp:
            out = Path(tmp).resolve() / 'probe.weights'
            run = subprocess.run([binary, 'weights-snapshot', '--input', path.as_posix(), '--sha256',
                                  rec['checkpoint']['sha256'], '--output', out.as_posix()],
                                 capture_output=True, text=True)
            if run.returncode == 0:
                return json.loads(run.stdout)['snapshot_bytes']
    return None


def plan(chain_path, snapshot_from=None, cache=None):
    """Rolling prune plan. A checkpoint is pruned when its boundary keeps no full state, its segment and the next
    segment are complete, it is not the latest, and, inside the snapshot window (boundary at or past
    `snapshot_from`), its weights-only snapshot exists. Trajectories of complete segments older than the 64 most
    recent are pruned. With an `IndexCache` the same plan reads only its active records and unswept segments."""
    lag_status_made = manifest_arm_lag(chain_path)  # decided read-only, before the indexer
    lag = lag_status_made != LAG_PLAIN
    chain, records = index(chain_path) if cache is None else cache.refresh()
    candidates = records if cache is None else cache.active
    have = snapshots(chain_path)
    # Each boundary's after-state hash (the last candidate of a boundary wins); `verified` asks only inside the
    # snapshot window, so only those boundaries are kept.
    after = {}
    if isinstance(candidates, IndexView):
        lacking = candidates.store.lacks_after
        if lacking and any(n in lacking for n in candidates.numbers):
            raise KeyError('after_state_sha256')  # as the old {boundary: after-state} over every candidate raised
    else:
        after = {r['boundary']: r['after_state_sha256'] for r in candidates}
    if snapshot_from is not None and isinstance(candidates, IndexView):
        for r in candidates:
            if r['boundary'] >= snapshot_from:
                after[r['boundary']] = r['after_state_sha256']

    def verified(b):
        snap = have.get(b)
        return bool(snap) and snap['cut_from_state_sha256'] == after.get(b) and sha(snap['path']) == snap['sha256']
    latest = records[-1]['boundary'] if records else chain_start(chain)
    segs = chain['segments']
    if cache is None:
        complete = [segment_complete(s) for s in segs]
    else:
        cache.complete |= {i for i, s in enumerate(segs) if i not in cache.complete and segment_complete(s)}
        complete = [i in cache.complete for i in range(len(segs))]
    checkpoints, trajectories = [], []
    # One pass over the candidates (a cache's are parsed one at a time) finds the prunable ones and their
    # boundaries; the others' files survive unless their boundary is pruned too. A cache's are kept by position.
    view = isinstance(candidates, IndexView)
    prunable, pruned, others = (array('q'), Boundaries(), array('q')) if view else ([], set(), [])
    prunable_boundaries, lag_kept = [], []  # collection_policy_lag_v1: the kept candidates on disk
    for j, rec in enumerate(candidates):
        s = rec['segment']
        keep = keeps_full_state(chain['arm'], rec['boundary'], latest) or rec['boundary'] == latest or (
            snapshot_from is not None and rec['boundary'] >= snapshot_from and not verified(rec['boundary']))
        if keep or not (complete[s] and s + 1 < len(segs) and complete[s + 1]):
            others.append(j if view else rec)
            if lag and state_present(rec['checkpoint'], rec.get('state')):
                lag_kept.append(rec['boundary'])
            continue
        prunable.append(j if view else rec)
        prunable_boundaries.append(rec['boundary'])
        pruned.add(rec['boundary'])
    # On a lag chain (arm_lag LAG, or LAG_UNKNOWN) a kept state on disk keeps its behaviour predecessor (a run from b
    # plays its first batch on b - 1): those boundaries go back among the kept candidates. Without the lag nothing
    # changes.
    needed = behaviour_predecessors((b for b in lag_kept if b not in pruned), lag)
    # A weights snapshot is an endpoint select can choose: on a lag chain it stands only beside its predecessor's
    # full state, so every snapshot boundary keeps that too.
    needed |= behaviour_predecessors(have, lag)
    if needed and any(b in needed for b in prunable_boundaries):
        back = [i for i, b in enumerate(prunable_boundaries) if b in needed]
        others.extend(prunable[i] for i in back)
        left = [i for i, b in enumerate(prunable_boundaries) if b not in needed]
        prunable = array('q', (prunable[i] for i in left)) if view else [prunable[i] for i in left]
        pruned = Boundaries(prunable_boundaries[i] for i in left) if view else {prunable_boundaries[i] for i in left}
    surviving = {Path(p['path']).as_posix() for r in (candidates.pick(others) if view else others)
                 if r['boundary'] not in pruned for p in record_parts(r)}
    seen, gone = set(), []
    for rec in candidates.pick(prunable) if view else prunable:
        for part in record_parts(rec):
            path = Path(part['path'])
            if part['path'] in surviving or part['path'] in seen or not path.exists():
                continue
            seen.add(part['path'])
            item = {'boundary': rec['boundary'], 'path': path.as_posix(), 'sha256': part['sha256'],
                    'bytes': path.stat().st_size}
            if part['part'] != 'checkpoint':
                item['part'] = part['part']
            checkpoints.append(item)
        if cache is not None and not state_present_any(rec['checkpoint'], rec.get('state')):
            gone.append(rec['boundary'])
    done = [i for i, c in enumerate(complete) if c]
    for s in done[:-TRAJECTORY_SEGMENTS] if len(done) > TRAJECTORY_SEGMENTS else []:
        if cache is not None and s in cache.swept:
            continue
        found = sorted(p for pattern in TRAJECTORY_GLOBS
                       for p in Path(segs[s]['root'], 'iterations').glob(pattern))
        for path in found:
            trajectories.append({'segment': s, 'path': path.as_posix(), 'bytes': path.stat().st_size})
        if cache is not None and not found:
            cache.swept.add(s)
    out = {'schema': 'w5-retention-plan/v1', 'chain': chain['chain'], 'arm': chain['arm'], 'latest': latest,
           'arm_lag': {'chain_path': Path(chain_path).resolve().as_posix(), 'status': lag_status_made},
           'snapshot_from': snapshot_from, 'checkpoints': checkpoints, 'trajectories': trajectories,
           'bytes': sum(c['bytes'] for c in checkpoints) + sum(t['bytes'] for t in trajectories)}
    if guarded(chain):  # absent otherwise: an ordinary plan keeps its bytes
        own = Path(chain_path).parent.resolve().as_posix()
        stray = [i['path'] for i in checkpoints + trajectories if not unlinked_inside(i['path'], own)]
        if stray:
            raise SystemExit(f'stop: a carried chain\'s retention would delete through a link or outside its '
                             f'chain directory: {stray[:3]}')
        out['own_dir'] = own
    if cache is not None:
        cache.settle(gone)
    return out


def apply(plan_doc, log_path, hold=None):
    """Deletes (or moves under `hold`, same volume) every planned file, appending one log line per file.
    Checkpoints are regenerable by replay against their recorded hashes; trajectories by recollection."""
    done, touched = 0, []
    made = plan_doc.get('arm_lag')
    if made is not None:  # the arm decision the plan was made under still holds, before the log or any file moves
        if not Path(made['chain_path']).is_absolute():
            raise SystemExit(f"stop: the plan names its chain by a relative path ({made['chain_path']}): plan again")
        now = manifest_arm_lag(made['chain_path'])
        if now != made['status']:
            raise SystemExit(f"stop: the plan was made with the chain's arm {made['status']}, now {now}: plan again")
    if plan_doc.get('own_dir'):  # a carried chain's plan: every path link-free and inside its chain directory
        stray = [i['path'] for kind in ('checkpoints', 'trajectories') for i in plan_doc[kind]
                 if not unlinked_inside(i['path'], plan_doc['own_dir'])]
        if stray:
            raise SystemExit(f'stop: the plan would delete through a link or outside {plan_doc["own_dir"]}: {stray[:3]}')
        log_abs = os.path.abspath(log_path)
        if '..' in Path(log_path).parts or (hold and '..' in Path(hold).parts):
            raise SystemExit('stop: a carried plan\'s log and hold paths have no ".." component')
        if os.path.realpath(log_abs) != log_abs:
            raise SystemExit(f'stop: the retention log {log_path} is a link or lies under one')
        own_root = Path(os.path.abspath(plan_doc['own_dir'])).parent.parent  # <root>/chains/<name> -> <root>
        if Path(log_abs).parent != own_root / 'retention' or Path(log_abs).suffix != '.jsonl':
            raise SystemExit(f'stop: a carried plan logs to {own_root / "retention"}/<name>.jsonl, not {log_path}')
        if hold:
            hold_abs = os.path.abspath(hold)
            if os.path.realpath(hold_abs) != hold_abs:
                raise SystemExit(f'stop: the hold folder {hold} is a link or lies under one')
            bad = [i['path'] for kind in ('checkpoints', 'trajectories') for i in plan_doc[kind]
                   if not unlinked_inside(Path(hold) / Path(i['path']).relative_to(Path(i['path']).anchor), hold)]
            if bad:
                raise SystemExit(f'stop: a hold destination has a link in its path: {bad[:3]}')
    if made is None:  # after the path checks, before the log or any file
        raise SystemExit('stop: the plan has no arm record: made before this version: plan again')
    try:
        with open(log_path, 'a', encoding='utf-8') as log:
            for kind in ('checkpoints', 'trajectories'):
                for item in plan_doc[kind]:
                    path = Path(item['path'])
                    if not path.exists():
                        continue
                    touched.append(path)
                    if hold:
                        dst = Path(hold) / path.relative_to(path.anchor)
                        dst.parent.mkdir(parents=True, exist_ok=True)
                        os.replace(path, dst)
                        touched.append(dst)  # a hold folder inside a finished segment gains the file
                        item = dict(item, moved_to=dst.as_posix())
                    else:
                        path.unlink()
                    log.write(json.dumps(dict(item, kind=kind, unix_seconds=time.time())) + '\n')
                    done += 1
    finally:
        touch_segments(touched + [log_path])  # a finished segment that lost or gained a file is counted again
    return done


def ledger_series(records):
    columns = fields(records, 'unix_seconds', 'ledger_usec')
    if columns is not None:  # the same pairs from an IndexCache view's compact fields
        return [(t, c) for t, c in zip(*columns) if t is not None and c is not None]
    return [(r['unix_seconds'], r['ledger_usec']) for r in records
            if r.get('unix_seconds') is not None and r.get('ledger_usec') is not None]


def project(c_records, launched, now=None, horizon=HORIZON):
    """R-hat_i(t) = CPU(t) + rate(last 24 h, or since launch if shorter) x (7 days - t), in microseconds (the
    horizon is the C wall: 7 days in Stage 1, a Stage 0 qualification chain's own wall)."""
    series = ledger_series(c_records)
    if not series:
        raise SystemExit('stop: the C chain has no ledger records')
    t_now, cpu = series[-1]
    now = t_now if now is None else now
    elapsed = now - launched
    window_start = max(launched, t_now - DAY)
    base = [(t, c) for t, c in series if t <= window_start]
    t0, c0 = base[-1] if base and window_start > launched else (launched, 0)
    rate = (cpu - c0) / (t_now - t0) if t_now > t0 else 0.0
    rhat = cpu + rate * max(0.0, horizon - elapsed)
    return {'cpu_usec': cpu, 'rate_usec_per_s': rate, 'elapsed_s': elapsed, 'r_hat_usec': rhat,
            'window_s': t_now - t0}


def first_at_or_past(records, r_usec):
    columns = fields(records, 'ledger_usec')
    if columns is not None:  # an IndexCache view: only the record found is parsed
        for j, v in enumerate(columns[0]):
            if v is not None and v >= r_usec:
                return records[j]
        return None
    for rec in records:
        if rec.get('ledger_usec') is not None and rec['ledger_usec'] >= r_usec:
            return rec
    return None


def decide(x_chain, x_records, c_chain, c_records, c_ended, x_running_s=None, now=None,
           snapshot_bytes=None):
    """The pair's next action for X: run, snapshot (cut a weights-only snapshot of every update from now),
    pause, resume_to (R_i), select, or stop_under_budget (X cap). `snapshot_bytes` is the measured size of one
    weights-only snapshot. Ledger values only; never R-hat for recoverability."""
    x_ledger = x_records[-1]['ledger_usec'] if x_records else 0
    x_cap = float(x_chain.get('x_cap_seconds', X_CAP_SECONDS))
    out = {'x_ledger_usec': x_ledger, 'x_boundary': x_records[-1]['boundary'] if x_records else 0,
           'x_cap_seconds': x_cap}
    if c_ended:
        r = c_records[-1]['ledger_usec']
        out['r_usec'] = r
        hit = first_at_or_past(x_records, r)
        if hit:
            return dict(out, action='select', endpoint_boundary=hit['boundary'])
        if x_running_s is not None and x_running_s >= x_cap:
            return dict(out, action='stop_under_budget')
        return dict(out, action='resume_to', stop_at_usec=r)
    horizon = float(c_chain.get('c_wall_seconds') or HORIZON)
    proj = project(c_records, c_chain['launched_unix'], now, horizon)
    out['projection'] = proj
    rhat = proj['r_hat_usec']
    if x_running_s is not None and x_running_s >= x_cap:
        return dict(out, action='stop_under_budget')
    if x_ledger >= PAUSE_AT * rhat:
        return dict(out, action='pause')
    if x_ledger >= SNAPSHOT_TRIGGER * rhat:
        recent = x_records[-65:]
        per_update = ((recent[-1]['ledger_usec'] - recent[0]['ledger_usec']) / (len(recent) - 1)
                      if len(recent) > 1 else None)
        if per_update and snapshot_bytes:
            # Whole boundaries, both ends of the window included.
            projected = math.ceil((PAUSE_AT - SNAPSHOT_TRIGGER) * rhat / per_update) + 1
            fits = snapshot_bytes * projected <= SNAPSHOT_CAP_BYTES
        else:
            projected, fits = None, False
        return dict(out, action='snapshot' if fits else 'run', snapshot_window_updates=projected,
                    snapshot_fits=fits)
    return dict(out, action='run')


def select(chain, records, r_usec, weights=None):
    """The endpoint (first boundary at or past R): its checkpoint if still on disk, else its weights-only snapshot
    (`weights`: boundary to snapshot record), else the replay spec from the nearest kept full state at or before
    it. Under `collection_policy_lag_v1` the endpoint stands only with its behaviour predecessor intact too (a run
    from it plays its first batch there), and an endpoint that would need a replay is refused (LAG_REPLAY_REFUSED)
    before anything is written."""
    hit = first_at_or_past(records, r_usec)
    if not hit:
        raise SystemExit('stop: no boundary reaches R yet')
    endpoint = hit['boundary']
    status = arm_lag(chain)  # the single authority
    lag = status != LAG_PLAIN
    by_boundary = records.lookup('boundary') if isinstance(records, IndexView) else {r['boundary']: r for r in records}
    paired = all(by_boundary.get(p) is not None and state_intact(by_boundary[p]['checkpoint'],
                                                                 by_boundary[p].get('state'))
                 for p in behaviour_predecessors({endpoint}, lag))
    if paired and state_intact(hit['checkpoint'], hit.get('state')):
        return {'endpoint_boundary': endpoint, 'r_usec': r_usec, 'checkpoint': hit['checkpoint'], 'replay': None}
    snap = (weights or {}).get(endpoint)
    if paired and snap and sha(snap['path']) == snap['sha256'] and \
            snap['cut_from_state_sha256'] == hit['after_state_sha256']:
        return {'endpoint_boundary': endpoint, 'r_usec': r_usec, 'checkpoint': hit['checkpoint'],
                'weights_snapshot': {k: snap[k] for k in ('path', 'sha256', 'parameters_sha256')}, 'replay': None}
    refuse_lag_replay(status, f' (endpoint {endpoint})')
    start, first = None, chain_start(chain)  # the chain's start: 0 (its parent) or a carried chain's B (its record)
    for b in range(endpoint - 1, first - 1, -1):
        if b == first:
            start = {'boundary': first, 'checkpoint': None}
            break
        rec = by_boundary.get(b)
        if rec and state_present(rec['checkpoint'], rec.get('state')):
            start = {'boundary': b, 'checkpoint': rec['checkpoint']}
            break
    expected = [{'boundary': b, 'after_state_sha256': by_boundary[b]['after_state_sha256']}
                for b in range(start['boundary'] + 1, endpoint + 1)]
    return {'endpoint_boundary': endpoint, 'r_usec': r_usec, 'checkpoint': hit['checkpoint'],
            'replay': {'chain': chain['chain'], 'from': start, 'updates': len(expected), 'expected': expected}}


def replay_config(chain, spec, out_dir):
    """A segment config that replays boundaries from+1..endpoint: the chain's own iterations, the kept state as
    its source, the global update offset of its first update, and no ledger. Opponent assignments that name the
    run's own history (`initial`, `completed_iteration`) resolve against a segment's source and iteration
    indices, so a replay that slices them is refused; every segment crossed must share one opponent roster and
    one source import. A `collection_policy_lag_v1` chain's replay (arm_lag not LAG_PLAIN) is refused
    (LAG_REPLAY_REFUSED) before anything is written."""
    refuse_lag_replay(arm_lag(chain))
    replay = spec['replay']
    first = replay['from']['boundary']
    last = spec['endpoint_boundary']
    iterations, used = [], []
    for seg in chain['segments']:
        cfg = read_config(seg['config'])
        for i, item in enumerate(cfg['iterations']):
            if first <= seg['offset'] + i < last:
                for episode in item['episodes']:
                    if episode['opponent'].get('kind') in HISTORY_KINDS:
                        raise SystemExit('stop: the replay range uses a history-relative opponent '
                                         f"({episode['opponent']['kind']}); replay its whole segment instead")
                iterations.append(item)
                if not used or used[-1][1] is not seg:
                    used.append((cfg, seg))
    if len(iterations) != last - first or not 1 <= len(iterations) <= 4096:
        raise SystemExit('stop: the replay range is not covered by the chain segments, or exceeds 4096')
    cfg = json.loads(json.dumps(used[0][0]))
    for other, _ in used[1:]:
        if other['opponents'] != cfg['opponents'] or {k: v for k, v in other['initial_source'].items()
                                                       if k != 'checkpoint'} != {
                k: v for k, v in cfg['initial_source'].items() if k != 'checkpoint'}:
            raise SystemExit('stop: the replay crosses segments with different rosters or source imports')
    source = dict(cfg['initial_source'])
    if replay['from']['checkpoint'] is not None:
        source['checkpoint'] = replay['from']['checkpoint']
    elif first != chain_start(chain):
        raise SystemExit('stop: a replay from a nonzero boundary needs its kept checkpoint' if not chain_start(chain)
                         else 'stop: a replay from a boundary after the carried start needs its kept checkpoint')
    else:  # the chain's start: its parent, or a carried chain's recorded source (segment 0's initial source)
        source = dict(read_config(chain['segments'][0]['config'])['initial_source'])
    cfg['initial_source'] = source
    cfg['iterations'] = iterations
    if cfg.get('ex1'):
        cfg['ex1']['update_offset'] = first
    cfg.pop('chain_ledger', None)
    cfg['output_directory'] = Path(out_dir).as_posix()
    return cfg


def verify_replay(spec, replay_root):
    """Every replayed update must reproduce its recorded after-state hash."""
    expected = spec['replay']['expected']
    got, checkpoint, state = [], None, None
    for i, item in enumerate(expected):
        complete = Path(replay_root, 'iterations', f'{i:06d}', 'complete.json')
        doc = read(read(complete)['update']['path']) if complete.exists() else {}
        got.append(doc.get('after_state_sha256'))
        checkpoint = doc.get('checkpoint')
        state = state_pin(doc)
    equal = [g == e['after_state_sha256'] for g, e in zip(got, expected)]
    ok = all(equal) and len(got) == len(expected)
    if ok and not (checkpoint and state_intact(checkpoint, state)):
        ok = False
    return {'schema': 'w5-replay-receipt/v1', 'endpoint_boundary': spec['endpoint_boundary'],
            'from_boundary': spec['replay']['from']['boundary'], 'updates': len(expected),
            'equal': ok, 'first_mismatch': None if all(equal) else expected[equal.index(False)]['boundary'],
            'endpoint_after_state_sha256': got[-1] if got else None,
            'endpoint_checkpoint': checkpoint if ok else None, 'endpoint_state': state if ok else None}


def prune_manifest(chain, records, selected_boundary, replay_receipt=None, weights=None):
    """ARTIFACT-LAW PRUNE manifest after the pair's endpoint is fixed: every full state and every weights-only
    snapshot on disk except the selected endpoint's; receipts (complete.json, update.json, ledgers, the snapshot
    index) are kept. The endpoint is kept as its full state when one is on disk, else its weights-only snapshot,
    else its verified replay (the replayed checkpoint, outside the chain's trees). Under `collection_policy_lag_v1`
    the endpoint kept as its full state or snapshot keeps its behaviour predecessor's full state beside it
    (`behaviour_predecessor`), and a selection without it, or by a replay (LAG_REPLAY_REFUSED), is refused."""
    prune, keep = [], []
    weights = weights or {}
    status = arm_lag(chain)
    lag = status != LAG_PLAIN
    if replay_receipt is not None:  # boundary 1 included
        refuse_lag_replay(status)
    predecessors = behaviour_predecessors({selected_boundary}, lag)
    if replay_receipt is not None:
        if not (replay_receipt.get('equal') and replay_receipt.get('endpoint_boundary') == selected_boundary
                and replay_receipt.get('endpoint_checkpoint')):
            raise SystemExit('stop: the replay receipt is not a verified replay of the selected boundary')
        pin = replay_receipt['endpoint_checkpoint']
        record = next((r for r in records if r['boundary'] == selected_boundary), None)
        if record is None or replay_receipt.get('endpoint_after_state_sha256') != record['after_state_sha256']:
            raise SystemExit("stop: the replayed endpoint's state is not this chain's recorded state")
        replay_state = replay_receipt.get('endpoint_state')
        # An S chain's replayed endpoint is two files: a receipt without the container's pin (one written
        # before containers were tracked) must be re-verified first.
        if record.get('state') is not None and replay_state is None:
            raise SystemExit("stop: the replay receipt lacks the S endpoint's container; rerun verify-replay")
        if not state_intact(pin, replay_state):
            raise SystemExit('stop: the replayed checkpoint differs from its pin')
        for part in checkpoint_parts(pin, replay_state):
            item = {'boundary': selected_boundary, 'kind': 'full', 'path': part['path'], 'sha256': part['sha256'],
                    'bytes': Path(part['path']).stat().st_size, 'replayed': True}
            if part['part'] != 'checkpoint':
                item['part'] = part['part']
            keep.append(item)
    full_prune = []
    for before in predecessors:
        rec_before = next((r for r in records if r['boundary'] == before), None)
        if rec_before is None or not state_intact(rec_before['checkpoint'], rec_before.get('state')):
            raise SystemExit("stop: the selected lag endpoint's behaviour predecessor is not on disk; select a kept "
                             'endpoint')
    kept_predecessor = []
    for rec in records:
        parts = [p for p in record_parts(rec) if Path(p['path']).exists()]
        if not parts:
            continue
        # The endpoint's full state is kept only when every file still matches its pin (as selection requires).
        intact = rec['boundary'] == selected_boundary and not keep and state_intact(rec['checkpoint'],
                                                                                    rec.get('state'))
        predecessor = rec['boundary'] in predecessors  # intact: checked above
        for part in parts:
            item = {'boundary': rec['boundary'], 'kind': 'full', 'path': part['path'], 'sha256': part['sha256'],
                    'bytes': Path(part['path']).stat().st_size}
            if part['part'] != 'checkpoint':
                item['part'] = part['part']
            (keep if intact else kept_predecessor if predecessor else full_prune).append(item)
    # A file the kept endpoint (or its behaviour predecessor) uses is never pruned, and no file is listed twice.
    kept_paths, seen = {k['path'] for k in keep + kept_predecessor}, set()
    for item in full_prune:
        if item['path'] not in kept_paths and item['path'] not in seen:
            seen.add(item['path'])
            prune.append(item)
    for b, snap in sorted(weights.items()):
        item = {'boundary': b, 'kind': 'weights', 'path': snap['path'], 'sha256': snap['sha256'],
                'bytes': Path(snap['path']).stat().st_size}
        if b == selected_boundary and not keep:
            record = next((r for r in records if r['boundary'] == b), None)
            if record is None or snap['cut_from_state_sha256'] != record['after_state_sha256'] or \
                    sha(snap['path']) != snap['sha256']:
                raise SystemExit("stop: the selected snapshot is not this chain's recorded endpoint")
            keep.append(item)
        else:
            prune.append(item)
    if not keep and selected_boundary != chain_start(chain):
        raise SystemExit('stop: the selected endpoint is not on disk (replay it first)')
    by_kind = {k: sum(p['bytes'] for p in prune if p['kind'] == k) for k in ('full', 'weights')}
    kept = {'selected_checkpoint': keep, 'receipts': 'every complete.json, update.json, ledger and the snapshot index'}
    if kept_predecessor:  # absent otherwise: manifests without the lag keep their shape
        kept['behaviour_predecessor'] = kept_predecessor
    return {'schema': 'artifact-prune-manifest/v1', 'lane': 'w5', 'chain': chain['chain'], 'arm': chain['arm'],
            'reason': 'W5 section 2.2: the pair endpoint is fixed; non-selected full states and snapshots pruned',
            'keep': kept, 'prune': prune, 'prune_bytes': sum(p['bytes'] for p in prune), 'prune_bytes_by_kind': by_kind}


def tree_bytes(root):
    total = 0
    for dirpath, _, names in os.walk(root):
        for name in names:
            try:
                total += os.path.getsize(os.path.join(dirpath, name))
            except OSError:
                pass
    return total


SEGMENT_DIR = re.compile(r'seg-\d+')
TOUCH_STEP_NS = 2 * 10**9  # survives any timestamp resolution (NTFS 100 ns, coarse kernel ticks, FAT 2 s)
SETTLE_SECONDS = 10.0  # a reused total is from a count made this long after the directory last changed
FULL_RECOUNT_SECONDS = 6 * 3600


def segment_key(path):
    return os.path.normcase(os.path.abspath(path))


def touch_segments(paths):
    """Moves the modification time of every `seg-<n>` directory above one of `paths` forward (each such ancestor,
    along the path as written and as resolved through links), so a ByteCounter counts it again. Every W5 tool that
    deletes, moves or writes a file under a W5 root calls this for the paths it touches: retention.apply (sources,
    hold destinations and its log, the standalone `retention.py apply` included), snapshots and the removal of
    orphan snapshots, chains.py's hold moves."""
    segments = set()
    for p in paths:
        p = Path(os.path.abspath(p))
        for form in (p, Path(os.path.realpath(p.parent)) / p.name, Path(os.path.realpath(p))):
            segments |= {q for q in form.parents if SEGMENT_DIR.fullmatch(q.name)}
    for seg in segments:
        try:
            before = seg.stat().st_mtime_ns
            stamp = max(time.time_ns(), before + TOUCH_STEP_NS)
            os.utime(seg, ns=(stamp, stamp))
        except OSError:
            pass


class ByteCounter:
    """`tree_bytes` for a long-lived caller (`chains.py supervise --loop`) that is not linear in the files of
    finished chain segments.

    **Precondition** (checked for a plan's own output locations by `chains.counter_safe`, which otherwise makes the
    cycle walk everything): a sealed segment, `<root>/chains/<chain>/seg-<n>` (a directory, not a link, holding
    completion.json), receives files only from the native trainer before completion.json appears; afterwards files
    only leave it, and only through the W5 tools, which move the segment directory's modification time forward
    (`touch_segments`). Nothing writes into it by hand.

    Under it a segment's total is reused only while its directory's modification time is the one seen by the two
    consecutive counts that last counted it, the second made SETTLE_SECONDS after that time (so a publisher's
    same-tick cleanup is in it); otherwise it is counted again. Everything else, other `seg-<n>` directories
    included, is walked every call. A call then returns `sum(tree_bytes(r) for r in roots)`. A hand edit inside a
    finished segment breaks the precondition: every FULL_RECOUNT_SECONDS a call recounts every sealed segment and
    records any segment whose total changed without a touch (`mismatches`)."""

    def __init__(self, full_seconds=FULL_RECOUNT_SECONDS):
        self.sealed = {}  # key -> {'mtime': ns, 'bytes': n, 'stable': bool}
        self.full_seconds = full_seconds
        self.last_full = None
        self.mismatches = []
        self.links = []

    def invalidate(self, paths):
        """Paths the caller deleted or moved: their sealed segments are counted again on the next calls."""
        for p in paths:
            for parent in Path(os.path.abspath(p)).parents:
                if self.sealed.pop(segment_key(parent), None) is not None:
                    break

    def segment(self, path, full, now):
        key = segment_key(path)
        mtime = os.stat(path).st_mtime_ns
        have = self.sealed.get(key)
        if have is not None and have['mtime'] == mtime and have['stable'] and not full:
            return key, have['bytes']
        size = tree_bytes(path)
        if full and have is not None and have['stable'] and have['mtime'] == mtime and have['bytes'] != size:
            self.mismatches.append({'segment': key, 'cached': have['bytes'], 'counted': size, 'unix': round(now, 3)})
        # Stable: the same modification time at two counts, the second made SETTLE_SECONDS after it (a publisher's
        # cleanup in the tick of its link is long done by then; one held longer changes the time when it resumes).
        self.sealed[key] = {'mtime': mtime, 'bytes': size,
                            'stable': have is not None and have['mtime'] == mtime and os.stat(path).st_mtime_ns ==
                            mtime and now - mtime / 1e9 >= SETTLE_SECONDS}
        return key, size

    def total(self, roots, now=None):
        """The bytes under `roots`, as `tree_bytes` counts them. A link outside the sealed segments that resolves into
        a chain segment (a way to write into one without touching it) makes the call count every segment
        (`links` records it)."""
        now = time.time() if now is None else now
        full = self.last_full is None or now - self.last_full >= self.full_seconds
        result = self._total(roots, now, full)
        if result is None:
            self.links_unix = now
            result = self._total(roots, now, True, record=False)
        return result

    def _total(self, roots, now, full, record=True):
        seen, total = set(), 0
        chains_dirs = [Path(os.path.realpath(Path(r) / 'chains')) for r in roots]

        def into_segment(path):
            real = Path(os.path.realpath(path))
            return any(q.parent.parent in chains_dirs and SEGMENT_DIR.fullmatch(q.name) for q in [real, *real.parents])
        for root in roots:
            for dirpath, dirnames, names in os.walk(root):
                for name in names:
                    file = os.path.join(dirpath, name)
                    if record and not full and os.path.islink(file) and into_segment(file):
                        self.links.append({'link': file, 'unix': round(now, 3)})
                        return None
                    try:
                        total += os.path.getsize(file)
                    except OSError:
                        pass
                walk = []
                for d in dirnames:
                    path = os.path.join(dirpath, d)
                    if SEGMENT_DIR.fullmatch(d) and Path(dirpath).parent.name == 'chains' and \
                            Path(dirpath).parent.parent == Path(root) and not os.path.islink(path) and \
                            os.path.exists(os.path.join(path, 'completion.json')):
                        try:
                            key, size = self.segment(path, full, now)
                        except OSError:  # removed while counted
                            continue
                        seen.add(key)
                        total += size
                    else:
                        if record and not full and os.path.islink(path) and into_segment(path):
                            self.links.append({'link': path, 'unix': round(now, 3)})
                            return None
                        walk.append(d)
                dirnames[:] = walk
        for key in [k for k in self.sealed if k not in seen]:  # removed segments
            del self.sealed[key]
        if full:
            self.last_full = now
        return total


def under(path, roots):
    path = Path(path).resolve()
    return any(path == Path(r).resolve() or Path(r).resolve() in path.parents for r in roots)


def guard(roots, cap_bytes, next_bytes=0, chains=(), caches=None, counter=None):
    """The per-node byte guard: refuses (exit 1) when the W5 trees plus the next segment would pass the cap. For
    each chain manifest given, its full states and weights-only snapshots on disk are reported by kind, and every
    one of them must lie under a guarded root (a snapshot directory outside the roots would escape the cap).
    `caches` (manifest path to `IndexCache`) gives the same report from the chains' active records, and `counter`
    (a `ByteCounter`) the same used bytes without walking finished segments again."""
    used = sum(tree_bytes(r) for r in roots) if counter is None else counter.total(roots)
    kinds, escaped = [], []
    for chain_path in chains:
        cache = (caches or {}).get(Path(chain_path).as_posix())
        if cache is None:
            chain, records = index(chain_path)
        else:
            chain, _ = cache.refresh()
            records = cache.active
            cache.settle([r['boundary'] for r in records if not state_present_any(r['checkpoint'], r.get('state'))])
            records = cache.active
        full = sorted({Path(p['path']) for r in records for p in record_parts(r) if Path(p['path']).exists()})
        weights = [Path(s['path']) for s in snapshots(chain_path).values()]
        # Where the chain will write (segment roots and its snapshot directory), checked before anything exists.
        destinations = [Path(seg['root']) for seg in chain['segments']] + [snapshot_dir(chain_path, chain)]
        escaped += [p.as_posix() for p in destinations + full + weights if not under(p, roots)]
        kinds.append({'chain': chain['chain'], 'full_state_bytes': sum(p.stat().st_size for p in full),
                      'full_states': len(full), 'weights_bytes': sum(p.stat().st_size for p in weights),
                      'weights_snapshots': len(weights)})
    return {'schema': 'w5-byte-guard/v1', 'roots': [Path(r).as_posix() for r in roots], 'used_bytes': used,
            'next_bytes': next_bytes, 'cap_bytes': cap_bytes, 'by_chain': kinds, 'outside_roots': escaped[:20],
            'ok': used + next_bytes <= cap_bytes and not escaped}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    p = sub.add_parser('index'); p.add_argument('chain')
    p = sub.add_parser('snapshot'); p.add_argument('chain'); p.add_argument('binary')
    p.add_argument('--from', dest='snapshot_from', type=int, required=True)
    p = sub.add_parser('plan'); p.add_argument('chain'); p.add_argument('--snapshot-from', type=int)
    p = sub.add_parser('apply'); p.add_argument('plan'); p.add_argument('--log', required=True); p.add_argument('--hold')
    p = sub.add_parser('project'); p.add_argument('chain'); p.add_argument('--now', type=float)
    p = sub.add_parser('decide')
    p.add_argument('x_chain'); p.add_argument('c_chain'); p.add_argument('--c-ended', action='store_true')
    p.add_argument('--x-running-seconds', type=float); p.add_argument('--now', type=float)
    p.add_argument('--binary')
    p = sub.add_parser('select'); p.add_argument('chain'); p.add_argument('r_usec', type=int)
    p = sub.add_parser('replay-config')
    p.add_argument('chain'); p.add_argument('spec'); p.add_argument('out'); p.add_argument('output_dir')
    p = sub.add_parser('verify-replay'); p.add_argument('spec'); p.add_argument('replay_root')
    p = sub.add_parser('prune-manifest'); p.add_argument('chain'); p.add_argument('boundary', type=int); p.add_argument('out')
    p.add_argument('--replay-receipt')
    p = sub.add_parser('guard'); p.add_argument('roots', nargs='+'); p.add_argument('--cap-bytes', type=int, required=True)
    p.add_argument('--next-bytes', type=int, default=0)
    p.add_argument('--chain', dest='chains', action='append', default=[])
    a = ap.parse_args(argv)
    if a.cmd == 'index':
        chain, records = index(a.chain)
        out = {'updates': len(records), 'latest_boundary': records[-1]['boundary'] if records else chain_start(chain)}
    elif a.cmd == 'snapshot':
        made = snapshot(a.chain, a.binary, a.snapshot_from)
        out = {'snapshots': len(made), 'bytes': sum(m['bytes'] for m in made)}
    elif a.cmd == 'plan':
        out = plan(a.chain, a.snapshot_from)
    elif a.cmd == 'apply':
        out = {'removed': apply(read(a.plan), a.log, a.hold)}
    elif a.cmd == 'project':
        chain, records = index(a.chain)
        out = project(records, chain['launched_unix'], a.now, float(chain.get('c_wall_seconds') or HORIZON))
    elif a.cmd == 'decide':
        x_chain, x_records = index(a.x_chain)
        c_chain, c_records = index(a.c_chain)
        # A measured snapshot: one already cut, or a probe cut from the latest checkpoint and deleted. Without
        # either the window is not admitted (the endpoint is rebuilt by replay).
        made = snapshots(a.x_chain)
        size, measured = (max(s['bytes'] for s in made.values()), True) if made else (None, False)
        out = decide(x_chain, x_records, c_chain, c_records, a.c_ended, a.x_running_seconds, a.now, size)
        if size is None and out['action'] == 'run' and 'snapshot_fits' in out and a.binary:
            # Only the snapshot admission needs a size: probe now, then decide again.
            size = probe_snapshot_bytes(x_records, a.binary)
            measured = size is not None
            out = decide(x_chain, x_records, c_chain, c_records, a.c_ended, a.x_running_seconds, a.now, size)
        out['snapshot_bytes'] = size
        out['snapshot_bytes_measured'] = measured
    elif a.cmd == 'select':
        # A lag (or undecided) chain is read without the lock or any append (a read-only index), decided read-only
        # first: its selection writes nothing.
        plain = manifest_arm_lag(a.chain) == LAG_PLAIN
        chain, records = index(a.chain) if plain else IndexCache(a.chain, read_only=True).refresh()
        out = select(chain, records, a.r_usec, snapshots(a.chain))
    elif a.cmd == 'replay-config':
        chain = load_chain(a.chain)
        refuse_lag_replay(arm_lag(chain))  # read-only, before any check that writes
        if guarded(chain):
            carried_output_unlinked(a.out, a.output_dir)
        write(a.out, replay_config(chain, read(a.spec), a.output_dir))
        out = {'config': Path(a.out).as_posix()}
    elif a.cmd == 'verify-replay':
        out = verify_replay(read(a.spec), a.replay_root)
    elif a.cmd == 'prune-manifest':
        status = manifest_arm_lag(a.chain)  # read-only, before the index lock
        if a.replay_receipt:
            refuse_lag_replay(status)
        chain, records = index(a.chain) if status == LAG_PLAIN else IndexCache(a.chain, read_only=True).refresh()
        out = prune_manifest(chain, records, a.boundary, read(a.replay_receipt) if a.replay_receipt else None,
                             snapshots(a.chain))
        if guarded(chain):
            carried_output_unlinked(a.out)
        write(a.out, out)
    else:
        out = guard(a.roots, a.cap_bytes, a.next_bytes, a.chains)
    print(json.dumps(out, indent=1))
    ok = out.get('ok', True) and out.get('equal', True)
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())
