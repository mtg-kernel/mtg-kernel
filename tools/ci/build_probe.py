"""Temporary: measure one shared CI build on a hosted machine. Not for merging.

Runs the same Cargo command as CI, samples memory and disk every ten seconds, prints the compiler's own pass times,
then times a fixed set of tests from the built program. usage: build_probe.py main candidate (or reversed)
"""
import os
import platform
import re
import subprocess as sp
import sys
import tempfile
import threading
import time
from pathlib import Path

import psutil

WRAPPER = r'''
use std::process::{exit, Command};
fn main() {
    let mut args = std::env::args_os().skip(1);
    let rustc = args.next().expect("rustc path");
    let args: Vec<_> = args.collect();
    let has = |want: &str| args.iter().any(|a| a == want);
    let mut run = Command::new(rustc);
    run.args(&args);
    if has("mtg_kernel") && has("--test") {
        run.env("RUSTC_BOOTSTRAP", "1").arg("-Ztime-passes");
    }
    let start = std::time::Instant::now();
    let code = run.status().expect("start rustc").code().unwrap_or(1);
    if has("mtg_kernel") && has("--test") {
        eprintln!("PROBE rustc took {:.0} s", start.elapsed().as_secs_f64());
    }
    exit(code);
}
'''
PREFIXES = (
    'greatwurm_consumer_v1::tests::genuine_graveyard_cast_keeps_private_units_original_indices_and_full_width_debit',
    'harvester_consumer_v1::tests::declared_forty_card_v3_reset_pays_three_for_exact_harvester_both_seats',
    'current_mixed_policy_v1::kaito::tests::burst_lightning::paid_burst_both_kicker_routes_damage_real_paid_liliana',
    'current_mixed_policy_v1::kaito::tests::threshold_loot::paid_scavenger_empty_draw_still_discards_then_loses_nat',
    'current_mixed_policy_v1::next_five::tests::paid_snack_and_infernal_death_keep_original_owner_controller_and_re',
    'limited_prepared_session_v5::tests::v5_paid_elenda_natural_combat_lifelink_current_thresholds_and_restored_rep',
)
rows, stop = [], threading.Event()


def sample():
    start, last = time.time(), psutil.disk_io_counters()
    faults = 0
    while not stop.wait(10):
        m, s, d = psutil.virtual_memory(), psutil.swap_memory(), psutil.disk_io_counters()
        big = max((p for p in psutil.process_iter(['name', 'memory_info']) if p.info['memory_info']),
                  key=lambda p: p.info['memory_info'].rss)
        info = big.info['memory_info']
        now = getattr(info, 'num_page_faults', 0)
        rows.append((time.time() - start, m.available >> 20, s.used >> 20, (d.read_bytes - last.read_bytes) >> 20,
                     (d.write_bytes - last.write_bytes) >> 20, psutil.cpu_percent(), big.info['name'], info.rss >> 20,
                     getattr(info, 'private', 0) >> 20, max(0, now - faults)))
        last, faults = d, now


def spin(n=6_000_000):
    t, x = time.perf_counter(), 0
    for i in range(n):
        x = (x * 31 + i) & 0xffffffff
    return time.perf_counter() - t


def main():
    order = sys.argv[1:]
    if sorted(order) != ['candidate', 'main']:
        raise ValueError('expected main and candidate, in either order')
    root = Path(tempfile.mkdtemp(prefix='probe'))
    print(platform.platform(), platform.processor(), psutil.cpu_count(), 'logical', psutil.cpu_count(False), 'physical',
          psutil.virtual_memory().total >> 20, 'MiB,', psutil.swap_memory().total >> 20, 'MiB swap')
    print('one-thread loop', f'{min(spin() for _ in range(3)):.2f} s; settings',
          {k: v for k, v in os.environ.items() if k in ('CARGO_BUILD_JOBS', 'CARGO_PROFILE_RELEASE_LTO', 'CARGO_PROFILE_RELEASE_CODEGEN_UNITS')}, flush=True)
    (root / 'wrapper.rs').write_text(WRAPPER, 'utf8')
    wrapper = root / 'wrapper'
    sp.run(['rustc', '-O', str(root / 'wrapper.rs'), '-o', str(wrapper)], check=True, cwd='main')
    env = dict(os.environ, RUSTC_WORKSPACE_WRAPPER=str(wrapper), CARGO_TERM_COLOR='never')
    command = ['cargo', 'test', '--release', '--locked', '-p', 'mtg-kernel',
               '--features', 'limited-fdn-fixtures', '--lib', '--no-run']
    # Warm the registry before either timer starts. Build outputs are always cold.
    for build in order:
        sp.run(['cargo', 'fetch', '--locked', '--target', 'x86_64-unknown-linux-gnu'], check=True, cwd=build)
    threading.Thread(target=sample, daemon=True).start()
    programs = {}
    for build in order:
        env.update(CARGO_TARGET_DIR=str(root / build))
        sha = sp.check_output(['git', 'rev-parse', 'HEAD'], cwd=build, text=True).strip()
        print(f'PROBE {build}: {sha}, lto=false units=16 jobs=4', flush=True)
        first, start = len(rows), time.time()
        log = sp.run(command, cwd=build, env=env, stdout=sp.PIPE, stderr=sp.STDOUT, text=True, encoding='utf8', errors='replace')
        took, mine = time.time() - start, rows[first:]
        print(f'PROBE {build}: build exit {log.returncode}, {took:.0f} s in all', flush=True)
        for line in log.stdout.splitlines():
            m = re.match(r'\s*time:\s+([0-9.]+)', line)
            if (m and float(m[1]) >= 3) or (not m and re.search(r'PROBE|error|Finished|Executable', line)):
                print('  ', line[:200])
        if mine:
            print(f'PROBE {build}: lowest free {min(r[1] for r in mine)} MB, highest swap {max(r[2] for r in mine)} MB, '
                  f'disk read {sum(r[3] for r in mine) / 1024:.1f} GB, written {sum(r[4] for r in mine) / 1024:.1f} GB')
        if log.returncode:
            print(log.stdout[-4000:])
            return log.returncode
        exe = next(Path(m[1]) for m in re.finditer(r'\(([^()]*mtg_kernel-[0-9a-f]+(?:\.exe)?)\)', log.stdout))
        programs[build] = exe if exe.is_absolute() else Path(build).resolve() / exe
        binary = programs[build]
        sizes = sp.check_output(['size', '-A', str(binary)], text=True)
        code = next(int(line.split()[1]) for line in sizes.splitlines() if line.startswith('.text '))
        print(f'PROBE {build}: program {binary.stat().st_size} bytes, .text {code} bytes', flush=True)
    stop.set()

    def test_list(build):
        return sorted(sp.check_output([str(programs[build]), '--list'], cwd=Path(build) / 'mtg-kernel',
                                      text=True).splitlines())
    names = test_list('main')
    if names != test_list('candidate'):
        raise RuntimeError('test inventories differ')
    chosen = [n[:-6] for n in names if n.endswith(': test') and n.startswith(PREFIXES)]
    if not all(any(name.startswith(prefix) for name in chosen) for prefix in PREFIXES):
        raise RuntimeError(f'incomplete test selection: {chosen}')
    print(f'PROBE inventories agree, {len(chosen)} timed tests', flush=True)
    # Alternate the programs, so a machine that slows down slows both.
    for turn in range(3):
        for build, exe in programs.items():
            t = time.time()
            r = sp.run([str(exe), '--exact', '--test-threads=1', *chosen], cwd=Path(build) / 'mtg-kernel', capture_output=True, text=True)
            print(f'PROBE {build}: turn {turn + 1}, {len(chosen)} tests one at a time: {time.time() - t:.1f} s, exit {r.returncode}', flush=True)
            if r.returncode:
                print(r.stdout[-4000:], r.stderr[-4000:])
                return r.returncode
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
