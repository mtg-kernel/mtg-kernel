"""W5 label-blind replay sample (collab LANES/lead/W5-DESIGN.md v1.3 section 7.5.6 and section 9; the lead's
ruling on 7.5.6 of 2026-11-05).

The sample keeps 1 in 16 X updates for offline refits of S, M and L. The rules (the ruling's):
- **Arms:** X8 and XS chains of Stage 1 (1a and 1b). C is not sampled. Stage 0 qualification chains are not sampled.
- **Selection (label-blind):** update u of a chain with seed root R is selected when
  SHA256(json(["w5/replay-sample", R, u])) < 2^256 / 16, with compact UTF-8 JSON as `xact.hash_u64` writes it and the
  digest read big-endian (its first hex digit is 0). It is keyed on the seed root, so X8 chain i and XS chain i
  select the same updates, and it never reads an outcome.
- **Records:** every `collect/episode-*.json` trajectory and `collect/ex1-*.json` search-target sidecar of the
  update's completed attempt, and its small receipts (`complete.json`, `collect/collection.json`,
  `update/update.json`).
- **Compression:** zstd (level 3), one frame per file; every frame is decoded and checked against the raw file's
  SHA-256 when it is staged.
- **Budget:** each arm keeps at most 50 GB of frames on E:, 100 GB in all. When an arm's quota binds, the arm keeps
  the updates with the smallest selection hashes: the longest run of its offered updates, in hash order, whose
  frames fit the quota. Updates past it are evicted or refused (a cutoff hash is recorded), so the kept set does
  not depend on the order in which nodes ship. The 1-in-16 rate is never changed.

**Staging** (`stage`, run by `chains.py supervise` every cycle before rolling retention): each selected update of
a sampled chain is compressed into `<root>/replay-sample/<arm>/<chain>/u<update>/` (inside the node's W5 root, so
the byte guard counts it) with `ENTRY.json` written last; `PROGRESS.json` per chain is the watermark of updates
already considered. Files of a selected update not yet staged are protected from rolling deletion
(`protected`). An update whose files were already gone is recorded as missing and never staged.

**Transfer** (`ship`, run where the node's staging directory and E: are both mounted): under a store lock, room is
made first (evictions by the prefix rule, each confirmed deleted before its manifest line; an entry that would be
the first one out is refused without a copy), so the store never holds more than an arm's quota. Then each staged
entry's frames are written to `<store>/<arm>/<chain>/u<update>/`, fsynced and hashed there, published, recorded in
`<store>/MANIFEST.jsonl` (hash-chained, fsynced; a torn tail from an interrupted append is cut before the next),
and only then is the staged copy deleted. A conflict with a kept entry stops the batch before any eviction and
leaves both copies in place. A matching copy can repair missing or damaged frames. Ship and status withhold totals
if a kept frame is missing or the wrong size, including after a deletion interrupted before its eviction record.
Frames left by an interrupted ship that the manifest does not keep are removed. Evicted frames are deleted
(trajectories are regenerable by deterministic replay from the chain's kept full states).

  replay_sample.py selected SEED_ROOT UPDATE
  replay_sample.py ship --staging DIR --store DIR [--arm-quota-bytes N] [--total-cap-bytes N]
  replay_sample.py status --store DIR
  replay_sample.py verify --store DIR               every kept frame against its recorded hash (and decoded)
"""
import argparse
import contextlib
import hashlib
import json
import os
import shutil
import stat
import sys
import time
from pathlib import Path

TAG = 'w5/replay-sample'
RATE_DENOMINATOR = 16
SAMPLED_ARMS = ('X8', 'XS')
SAMPLED_STAGES = ('1a', '1b')
ZSTD_LEVEL = 3
ARM_QUOTA_BYTES = 50 * 10**9
TOTAL_CAP_BYTES = 100 * 10**9
ENTRY_SCHEMA = 'w5-replay-sample-entry/v1'
MANIFEST_SCHEMA = 'w5-replay-sample-manifest/v1'
ADD_FIELDS = ('arm', 'chain', 'seed_root', 'update', 'boundary', 'selection_sha256', 'after_state_sha256',
              'zst_bytes', 'raw_bytes', 'files')
STAGING = 'replay-sample'
FRAME_OVERHEAD = 1.01  # a zstd frame of incompressible data is at most a little larger than its input


class SampleError(Exception):
    pass


def require(ok, message):
    if not ok:
        raise SampleError(message)


# ---------------------------------------------------------------- selection

def selection_hash(seed_root, update):
    text = json.dumps([TAG, seed_root, int(update)], separators=(',', ':'), ensure_ascii=False)
    return hashlib.sha256(text.encode('utf-8')).hexdigest()


def selected(digest):
    """The digest, read as a 256-bit integer, is below 2^256 / 16."""
    return int(digest, 16) < (1 << 256) // RATE_DENOMINATOR


def sampled(stage, arm):
    return stage in SAMPLED_STAGES and arm in SAMPLED_ARMS


# ---------------------------------------------------------------- zstd and files

def zstd_api():
    """(library, compress(data), decompress(frame)) from compression.zstd (Python 3.14) or the zstandard package."""
    try:
        from compression import zstd as z
        return 'compression.zstd', lambda data: z.compress(data, level=ZSTD_LEVEL), z.decompress
    except ImportError:
        pass
    try:
        import zstandard as z
    except ImportError:
        raise SampleError('the replay sample needs zstd: Python 3.14 (compression.zstd) or the zstandard package')
    return ('zstandard', lambda data: z.ZstdCompressor(level=ZSTD_LEVEL).compress(data),
            lambda frame: z.ZstdDecompressor().decompress(frame, max_output_size=1 << 34))


def sha_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha_file(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for block in iter(lambda: f.read(1 << 20), b''):
            h.update(block)
    return h.hexdigest()


def sync_dir(path):
    """Makes a directory's entries durable (POSIX; NTFS journals metadata itself)."""
    if hasattr(os, 'O_DIRECTORY'):
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def sync_ancestors(path, top):
    """Makes `path` and every directory above it up to `top` (inclusive) durable, so a new file's directory chain
    survives a crash."""
    path, top = Path(os.path.abspath(path)), Path(os.path.abspath(top))
    for d in [path] + list(path.parents):
        sync_dir(d)
        if d == top or d == d.parent:
            break


def write_bytes(path, data):
    """An atomic, durable write: the file fsynced, renamed into place and its directory synced."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f'{path.name}.{os.getpid()}.{time.time_ns()}.tmp')
    with open(tmp, 'wb') as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)
    sync_dir(path.parent)


def write_json(path, doc):
    write_bytes(path, (json.dumps(doc, indent=1, sort_keys=True) + '\n').encode('utf-8'))


def read_json(path):
    return json.loads(Path(path).read_text(encoding='utf-8'))


def update_files(seg_root, iteration):
    """(relative path, absolute path) of the update's sampled files, from its completed attempt; None if its receipt
    is gone."""
    d = Path(seg_root) / 'iterations' / f'{iteration:06d}'
    complete = d / 'complete.json'
    if not complete.exists():
        return None
    receipt = read_json(complete)
    update_json = Path(receipt['update']['path'])
    attempt = update_json.parent.parent
    files = [('complete.json', complete), (update_json.relative_to(d).as_posix(), update_json)]
    collect = attempt / 'collect'
    for path in sorted(collect.glob('*.json')) if collect.exists() else []:
        if path.name == 'collection.json' or path.name.startswith(('episode-', 'ex1-')):
            files.append((path.relative_to(d).as_posix(), path))
    return files


def trajectories_intact(files):
    """Every trajectory and EX1 sidecar the update's collection receipt names (`trajectories`, `ex1.episodes`) is
    among `files` and matches its pin (one already rolled off makes the update missing, never a partial sample)."""
    collection = next((p for rel, p in files if rel.endswith('collect/collection.json')), None)
    if collection is None:
        return False
    have = {Path(os.path.abspath(p)) for _, p in files}
    doc = read_json(collection)
    for pin in doc.get('trajectories', []) + ((doc.get('ex1') or {}).get('episodes') or []):
        path = Path(os.path.abspath(pin['path']))
        if path not in have or not path.exists() or sha_file(path) != pin['sha256']:
            return False
    return True


# ---------------------------------------------------------------- staging (on the node, by supervise)

def staging_dir(root):
    return Path(root) / STAGING


def chain_staging(root, arm, chain):
    return staging_dir(root) / arm / chain


def entry_dir(base, arm, chain, update):
    return Path(base) / arm / chain / f'u{update:09d}'


def progress(root, arm, chain):
    path = chain_staging(root, arm, chain) / 'PROGRESS.json'
    return read_json(path) if path.exists() else {'next_update': 0, 'staged': 0, 'missing': []}


def stage_update(root, arm, chain, seed_root, rec, seg_root, api):
    """Compresses one selected update into staging (ENTRY.json last). Returns the entry, or None if its files are
    gone."""
    files = update_files(seg_root, rec['iteration'])
    if files is None or not all(p.exists() for _, p in files) or not trajectories_intact(files):
        return None
    library, compress, decompress = api
    out = entry_dir(staging_dir(root), arm, chain, rec['update'])
    items = []
    for rel, path in files:
        raw = path.read_bytes()
        frame = compress(raw)
        require(decompress(frame) == raw, f'{path}: the zstd frame does not decode to the file')
        write_bytes(out / f'{rel}.zst', frame)
        items.append({'path': rel, 'sha256': sha_bytes(raw), 'bytes': len(raw), 'zst_sha256': sha_bytes(frame),
                      'zst_bytes': len(frame)})
    entry = {'schema': ENTRY_SCHEMA, 'arm': arm, 'chain': chain, 'seed_root': seed_root, 'update': rec['update'],
             'boundary': rec['boundary'], 'selection_sha256': selection_hash(seed_root, rec['update']),
             'after_state_sha256': rec['after_state_sha256'], 'files': items, 'library': library,
             'level': ZSTD_LEVEL, 'raw_bytes': sum(i['bytes'] for i in items),
             'zst_bytes': sum(i['zst_bytes'] for i in items), 'staged_unix': round(time.time(), 3)}
    sync_entry(root, out)  # every frame's name durable before ENTRY.json makes the entry visible
    write_json(out / 'ENTRY.json', entry)
    sync_entry(root, out)
    return entry


def sync_entry(root, out):
    """The entry directory's files and every directory up to the staging root's parent, durable."""
    for f in Path(out).rglob('*'):
        if f.is_file():
            with open(f, 'r+b') as h:  # Windows commits only a writable handle
                os.fsync(h.fileno())
    for d in sorted({q.parent for q in Path(out).rglob('*')} | {Path(out)}, key=lambda q: -len(q.parts)):
        sync_ancestors(d, staging_dir(root).parent)


def since(records, update):
    """The records whose update is at or past `update`, in order. A view of a supervisor's index cache
    (`retention.IndexView`) selects them from its compact fields without parsing the others."""
    where = getattr(records, 'where', None)
    todo = where('update', lambda u: u >= update) if where is not None else None
    return todo if todo is not None else [r for r in records if r['update'] >= update]


def stage(root, arm, chain, seed_root, chain_doc, records, api=None):
    """Stages every selected update past the chain's watermark (records are completed updates, in order). Returns
    the counts for the cycle report."""
    prog = progress(root, arm, chain)
    todo = since(records, prog['next_update'])
    if not todo:
        return {'staged': 0, 'missing': 0, 'next_update': prog['next_update']}
    staged = missing = 0
    for rec in todo:
        if selected(selection_hash(seed_root, rec['update'])):
            api = api or zstd_api()
            done = entry_dir(staging_dir(root), arm, chain, rec['update']) / 'ENTRY.json'
            if done.exists():  # an earlier cycle staged it; its names are made durable again before the watermark
                sync_entry(root, done.parent)
            else:
                if stage_update(root, arm, chain, seed_root, rec, chain_doc['segments'][rec['segment']]['root'],
                                api) is None:
                    prog['missing'].append(rec['update'])
                    missing += 1
                else:
                    staged += 1
        prog['next_update'] = rec['update'] + 1
    prog['staged'] += staged
    write_json(chain_staging(root, arm, chain) / 'PROGRESS.json', prog)
    return {'staged': staged, 'missing': missing, 'next_update': prog['next_update']}


def protected(root, arm, chain, seed_root, chain_doc, records):
    """Absolute paths (posix) of the files of selected updates past the watermark (not staged yet): rolling
    retention keeps them."""
    nxt = progress(root, arm, chain)['next_update']
    out = set()
    for rec in since(records, nxt):
        if selected(selection_hash(seed_root, rec['update'])):
            files = update_files(chain_doc['segments'][rec['segment']]['root'], rec['iteration']) or []
            out |= {Path(p).as_posix() for _, p in files}
    return out


def reservation(root, arm, chain, seed_root, last_update, bytes_per_update):
    """Bytes staging may add before the next guard verdict: the selected updates from the watermark through
    `last_update` (the last update the verdict admits), each at most its raw bytes plus the frame overhead."""
    nxt = progress(root, arm, chain)['next_update']
    count = sum(1 for u in range(nxt, last_update + 1) if selected(selection_hash(seed_root, u)))
    return count * int(bytes_per_update * FRAME_OVERHEAD + 65536)


# ---------------------------------------------------------------- the store on E: (ship)

@contextlib.contextmanager
def store_lock(store):
    path = Path(store) / 'SHIP.lock'
    path.parent.mkdir(parents=True, exist_ok=True)
    f = open(path, 'a+b')
    try:
        if os.name == 'nt':
            import msvcrt
            f.seek(0)
            try:
                msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
            except OSError:
                raise SampleError('another ship holds the store')
        else:
            import fcntl
            try:
                fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                raise SampleError('another ship holds the store')
        yield
    finally:
        f.close()


def manifest_lines(store):
    """The manifest's complete lines and whether a torn tail (an interrupted append) follows them."""
    path = Path(store) / 'MANIFEST.jsonl'
    data = path.read_bytes() if path.exists() else b''
    cut = data.rfind(b'\n') + 1
    return data[:cut].splitlines(), cut < len(data)


def manifest_events(store):
    out, prev = [], None
    lines, _ = manifest_lines(store)
    for number, raw in enumerate(lines, 1):
        event = json.loads(raw)
        require(event.get('prev_sha256') == prev, f'{store}/MANIFEST.jsonl: line {number} breaks the hash chain')
        prev = sha_bytes(raw)
        out.append(event)
    return out


def append_event(store, event):
    """Appends one hash-chained line (fsynced). A torn tail is cut first: its event never happened, and the staged
    copy it would have retired is still there."""
    path = Path(store) / 'MANIFEST.jsonl'
    lines, torn = manifest_lines(store)
    if torn:
        write_bytes(path, b''.join(line + b'\n' for line in lines))
    event = dict(event, schema=MANIFEST_SCHEMA, prev_sha256=sha_bytes(lines[-1]) if lines else None,
                 unix=round(time.time(), 3))
    new = not path.exists()
    with open(path, 'ab') as f:
        f.write(json.dumps(event, sort_keys=True, separators=(',', ':')).encode('utf-8') + b'\n')
        f.flush()
        os.fsync(f.fileno())
    if new:
        sync_dir(path.parent)
    return event


def store_state(store):
    """Kept entries per arm (key -> add event), each arm's cutoff hash (None until a quota binds) and every key with
    its fate."""
    kept, cutoff, fate = {}, {}, {}
    for e in manifest_events(store):
        key = (e['arm'], e['chain'], e['update'])
        if e['event'] == 'add':
            kept.setdefault(e['arm'], {})[key] = e
            fate[key] = 'kept'
        elif e['event'] in ('evict', 'refuse'):
            kept.get(e['arm'], {}).pop(key, None)
            fate[key] = e['event']
            if cutoff.get(e['arm']) is None or e['selection_sha256'] < cutoff[e['arm']]:
                cutoff[e['arm']] = e['selection_sha256']
    return kept, cutoff, fate


def remove_tree(path):
    """Deletes a directory and confirms it is gone (False if any of it remains)."""
    path = Path(path)
    if path.exists():
        shutil.rmtree(path, ignore_errors=True)
    return not path.exists()


def frames_intact(dest, entry):
    return all((Path(dest) / f'{i["path"]}.zst').exists() and sha_file(Path(dest) / f'{i["path"]}.zst') ==
               i['zst_sha256'] for i in entry['files'])


def copy_frames(src, tmp, entry):
    """Copies the staged frames into `tmp`, each written, fsynced and hashed at the destination. Returns the files
    whose destination hash differs."""
    bad = []
    for item in entry['files']:
        data = (Path(src) / f'{item["path"]}.zst').read_bytes()
        target = Path(tmp) / f'{item["path"]}.zst'
        target.parent.mkdir(parents=True, exist_ok=True)
        with open(target, 'wb') as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        if sha_file(target) != item['zst_sha256'] or target.stat().st_size != item['zst_bytes']:
            bad.append(item['path'])
    return bad


def publish(store, key, src, entry):
    """The entry's frames at their store place, durable and checked there; False (nothing published) if a frame's
    hash differs."""
    dest = entry_dir(store, *key)
    tmp = dest.with_name(dest.name + '.incoming')
    require(remove_tree(tmp), f'{tmp} could not be cleared')
    bad = copy_frames(src, tmp, entry)
    if bad:
        require(remove_tree(tmp), f'{tmp}: a failed copy could not be removed')
        return bad
    write_json(tmp / 'ENTRY.json', entry)
    for d in sorted({p.parent for p in tmp.rglob('*')} | {tmp}, key=lambda p: -len(p.parts)):
        sync_dir(d)
    require(remove_tree(dest), f'{dest} could not be cleared')
    os.replace(tmp, dest)
    sync_ancestors(dest.parent, store)
    return []


def sweep(dest, kept):
    """Removes files in a kept entry's directory that it does not record (a temporary file of an interrupted
    repair), so the store holds only accounted bytes."""
    want = {f'{i["path"]}.zst' for i in kept['files']} | {'ENTRY.json'}
    for f in Path(dest).rglob('*'):
        if f.is_file() and f.relative_to(dest).as_posix() not in want:
            f.unlink()
            require(not f.exists(), f'{f}: a stray file could not be removed')


def sync_kept(store, dest):
    """A kept entry's files and directory chain up to the store, durable (before a staged copy of it goes)."""
    for f in Path(dest).rglob('*'):
        if f.is_file():
            with open(f, 'r+b') as h:  # Windows commits only a writable handle
                os.fsync(h.fileno())
    for d in sorted({q.parent for q in Path(dest).rglob('*')} | {Path(dest)}, key=lambda q: -len(q.parts)):
        sync_ancestors(d, store)


def repair(store, key, src, kept):
    """A kept entry's missing or damaged frames rewritten in place from a staged copy, one at a time and only from
    staged frames whose hash is the one the manifest recorded (`kept`, its add event), each damaged file removed
    before its replacement is written, so the store never holds more than its accounted bytes. Returns the frames
    it could not restore."""
    dest, bad = entry_dir(store, *key), []
    sweep(dest, kept)
    for item in kept['files']:
        target = dest / f'{item["path"]}.zst'
        if target.exists() and sha_file(target) == item['zst_sha256']:
            continue
        staged = Path(src) / f'{item["path"]}.zst'
        data = staged.read_bytes() if staged.exists() else b''
        if sha_bytes(data) != item['zst_sha256']:
            bad.append(item['path'])
            continue
        target.unlink(missing_ok=True)
        write_bytes(target, data)
        sync_ancestors(target.parent, store)
        if sha_file(target) != item['zst_sha256']:
            bad.append(item['path'])
    return bad


class Arm:
    """One arm's kept entries in selection-hash order, with their frame bytes."""

    def __init__(self, entries):
        self.order = sorted((e['selection_sha256'], key) for key, e in entries.items())
        self.bytes = {key: e['zst_bytes'] for key, e in entries.items()}
        self.total = sum(self.bytes.values())

    def room_for(self, digest, size, quota):
        """The prefix rule over the kept entries and a newcomer: (the kept entries it excludes, largest hash first;
        whether the newcomer is kept). Everything from the first entry, in hash order, that does not fit is out."""
        merged = sorted(self.order + [(digest, None)], key=lambda e: e[0])
        total, cut = 0, len(merged)
        for i, (h, key) in enumerate(merged):
            total += size if key is None else self.bytes[key]
            if total > quota:
                cut = i
                break
        out = merged[cut:]
        return [(h, k) for h, k in reversed(out) if k is not None], all(k is not None for _, k in out)

    def remove(self, key):
        self.order = [(h, k) for h, k in self.order if k != key]
        self.total -= self.bytes.pop(key)

    def add(self, digest, key, size):
        self.order.append((digest, key))
        self.order.sort()
        self.bytes[key] = size
        self.total += size


def ship(staging, store, arm_quota=ARM_QUOTA_BYTES, total_cap=TOTAL_CAP_BYTES):
    """Copies every staged entry to the store with its frames' hashes checked there, applies the quota, then deletes
    the staged copy (module docstring). The store never holds more than an arm's quota: room is made (evictions,
    each confirmed deleted before it is recorded) before an entry is copied, and an entry that would be the first
    one out is refused without a copy."""
    staging, store = Path(staging), Path(store)
    require(arm_quota * len(SAMPLED_ARMS) <= total_cap, 'the arm quotas pass the total cap')
    report = {'shipped': 0, 'refused': 0, 'evicted': 0, 'duplicates': 0, 'repaired': 0, 'orphans_removed': 0,
              'failed': []}
    with store_lock(store):
        sync_ancestors(store, Path(os.path.abspath(store)).anchor)  # a new store's own entry durable too
        manifest = store / 'MANIFEST.jsonl'
        if manifest.exists():  # what an earlier ship appended may not have reached the disk yet
            with open(manifest, 'r+b') as h:
                os.fsync(h.fileno())
            sync_dir(store)
        kept, cutoff, fate = store_state(store)
        arms = {arm: Arm(kept.get(arm, {})) for arm in SAMPLED_ARMS}
        # Frames left by an interrupted ship (published without their manifest line, or an unfinished copy).
        listed = {(arm, chain, update) for arm in kept for (_, chain, update) in kept[arm]}
        for d in sorted(store.glob('*/*/u*')):
            name = d.name.split('.')[0]
            if d.is_dir() and ('.' in d.name or (d.parent.parent.name, d.parent.name, int(name[1:])) not in listed):
                require(remove_tree(d), f'{d}: frames the manifest does not keep could not be removed')
                report['orphans_removed'] += 1
        # Check the entire batch against the original manifest. An earlier arrival in path order could
        # otherwise evict the stored copy before we notice a conflict. Staging times are not part of an add.
        pending = []
        for entry_path in sorted(staging.glob('*/*/u*/ENTRY.json')):
            entry = read_json(entry_path)
            require(entry.get('schema') == ENTRY_SCHEMA and entry['arm'] in SAMPLED_ARMS, f'{entry_path}: not an entry')
            require(entry['selection_sha256'] == selection_hash(entry['seed_root'], entry['update']) and
                    selected(entry['selection_sha256']), f'{entry_path}: not a selected update')
            key = (entry['arm'], entry['chain'], entry['update'])
            if key in listed:
                recorded = kept[key[0]][key]
                differences = [field for field in ADD_FIELDS if entry[field] != recorded[field]]
                if differences:
                    report['failed'].append({'entry': entry_path.as_posix(), 'reason': 'conflict with kept entry',
                                             'fields': differences})
            pending.append((entry_path, key, entry))
        if report['failed']:
            return report
        for entry_path, key, entry in pending:
            src, arm, digest = entry_path.parent, arms[entry['arm']], entry['selection_sha256']
            if fate.get(key) == 'kept':  # shipped before; its frames are checked and repaired from this copy
                recorded = kept[key[0]][key]
                dest = entry_dir(store, *key)
                if not frames_intact(dest, recorded):
                    bad = repair(store, key, src, recorded)
                    if bad:
                        report['failed'].append({'entry': entry_path.as_posix(), 'files': bad})
                        continue
                    report['repaired'] += 1
                if not (dest / 'ENTRY.json').exists():  # the entire directory may have been evicted
                    write_json(dest / 'ENTRY.json', entry)
                sweep(dest, recorded)
                sync_kept(store, dest)
                report['duplicates'] += 1
            elif key in fate:  # evicted or refused before
                report['duplicates'] += 1
            else:
                if cutoff.get(key[0]) is not None and digest >= cutoff[key[0]]:
                    room, accept = [], False
                else:
                    room, accept = arm.room_for(digest, entry['zst_bytes'], arm_quota)
                others = sum(a.total for name, a in arms.items() if name != key[0])
                if accept and others + arm.total + entry['zst_bytes'] - \
                        sum(arm.bytes[k] for _, k in room) > total_cap:
                    accept = False
                stuck = False
                for h, out in room:  # the prefix rule's exclusions, whether or not the newcomer is kept
                    if not remove_tree(entry_dir(store, *out)):
                        report['failed'].append({'evict': list(out), 'reason': 'its frames could not be deleted'})
                        stuck = True
                        break
                    append_event(store, {'event': 'evict', 'arm': out[0], 'chain': out[1], 'update': out[2],
                                         'selection_sha256': h, 'zst_bytes': arm.bytes[out], 'reason': 'arm quota'})
                    fate[out] = 'evict'
                    cutoff[key[0]] = h if cutoff.get(key[0]) is None else min(cutoff[key[0]], h)
                    arm.remove(out)
                    report['evicted'] += 1
                if stuck:
                    continue  # the staged copy stays for the next ship
                if not accept:
                    append_event(store, {'event': 'refuse', 'arm': key[0], 'chain': key[1], 'update': key[2],
                                         'selection_sha256': digest, 'zst_bytes': entry['zst_bytes'],
                                         'reason': 'past the arm cutoff or quota'})
                    fate[key] = 'refuse'
                    cutoff[key[0]] = digest if cutoff.get(key[0]) is None else min(cutoff[key[0]], digest)
                    report['refused'] += 1
                else:
                    bad = publish(store, key, src, entry)
                    if bad:
                        report['failed'].append({'entry': entry_path.as_posix(), 'files': bad})
                        continue
                    append_event(store, dict({k: entry[k] for k in ADD_FIELDS}, event='add'))
                    fate[key] = 'kept'
                    arm.add(digest, key, entry['zst_bytes'])
                    report['shipped'] += 1
            if fate.get(key) != 'kept':
                remove_tree(entry_dir(store, *key))  # nothing of a refused or evicted entry stays in the store
            remove_tree(src)  # its fate is in the manifest
        if not report['failed']:
            report.update(store_summary(store))
    return report


def store_summary(store):
    """Count only a complete store. Check metadata even with no staging, leaving hashing and decoding to verify."""
    kept, cutoff, _ = store_state(store)
    for entries in kept.values():
        for key, entry in entries.items():
            dest = entry_dir(store, *key)
            for item in entry['files']:
                path = dest / f'{item["path"]}.zst'
                try:
                    info = path.stat()
                except OSError:
                    info = None
                if info is None or not stat.S_ISREG(info.st_mode) or info.st_size != item['zst_bytes']:
                    return {'failed': [{'entry': dest.as_posix(), 'files': [item['path']],
                                        'reason': 'incomplete store: frame unavailable or wrong size'}]}
    return {'arms': {arm: {'updates': len(entries), 'zst_bytes': sum(e['zst_bytes'] for e in entries.values()),
                           'raw_bytes': sum(e['raw_bytes'] for e in entries.values()), 'cutoff': cutoff.get(arm)}
                     for arm, entries in sorted(kept.items())}}


def verify(store):
    """Every kept frame matches its recorded hash and decodes to the recorded raw bytes."""
    _, _, decompress = zstd_api()
    kept, _, _ = store_state(store)
    bad = []
    for arm, entries in kept.items():
        for key, e in entries.items():
            for item in e['files']:
                path = entry_dir(store, *key) / f'{item["path"]}.zst'
                if not path.exists() or sha_file(path) != item['zst_sha256'] or \
                        sha_bytes(decompress(path.read_bytes())) != item['sha256']:
                    bad.append(path.as_posix())
    return {'checked': sum(len(v) for v in kept.values()), 'bad': bad, 'ok': not bad}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    p = sub.add_parser('selected')
    p.add_argument('seed_root')
    p.add_argument('update', type=int)
    p = sub.add_parser('ship')
    p.add_argument('--staging', required=True)
    p.add_argument('--store', required=True)
    p.add_argument('--arm-quota-bytes', type=int, default=ARM_QUOTA_BYTES)
    p.add_argument('--total-cap-bytes', type=int, default=TOTAL_CAP_BYTES)
    for name in ('status', 'verify'):
        sub.add_parser(name).add_argument('--store', required=True)
    a = ap.parse_args(argv)
    try:
        if a.cmd == 'selected':
            digest = selection_hash(a.seed_root, a.update)
            out = {'selection_sha256': digest, 'selected': selected(digest)}
        elif a.cmd == 'ship':
            out = ship(a.staging, a.store, a.arm_quota_bytes, a.total_cap_bytes)
        elif a.cmd == 'status':
            out = store_summary(a.store)
        else:
            out = verify(a.store)
    except SampleError as exc:
        print(f'refused: {exc}', file=sys.stderr)
        return 2
    print(json.dumps(out, indent=1))
    return 0 if out.get('ok', True) and not out.get('failed') else 1


if __name__ == '__main__':
    sys.exit(main())
