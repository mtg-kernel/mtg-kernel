"""Temporary: measure one shared CI build on a hosted machine. Not for merging.

Runs the same Cargo command as CI, samples memory and disk every ten seconds, prints the compiler's own pass times,
then times a fixed set of tests from the built program. usage: build_probe.py {workspace,limited}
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
TESTS = {
    'workspace': [
        'infoset_v1::tests::combat_scan_payloads_import_at_the_live_scan_point',
        'infoset_v1::tests::released_exports_are_unchanged_by_the_hand_token_fix',
        'async_flat_scored_rollout_v2::tests::population_selection_reaches_rollout_once_per_episode',
        'infoset_v1::harness::ac1_f_choice_wildfire_burn_handle_order_witness',
        'infoset_v1::fixtures::spy_versus_terror_engine_fixture',
    ],
    'limited': [
        'greatwurm_consumer_v1::tests::genuine_graveyard_cast_keeps_private_units_original_indices_and_full_width_debit',
        'harvester_consumer_v1::tests::declared_forty_card_v3_reset_pays_three_for_exact_harvester_both_seats',
    ],
}
# Prefixes add tests whose full names are long.
MORE = {'workspace': [], 'eternal': ['full_text_v1::tests::registered::volrath_native_'], 'limited': [
    'current_mixed_policy_v1::kaito::tests::burst_lightning::paid_burst_both_kicker_routes_damage_real_paid_liliana',
    'current_mixed_policy_v1::kaito::tests::threshold_loot::paid_scavenger_empty_draw_still_discards_then_loses_nat',
    'current_mixed_policy_v1::next_five::tests::paid_snack_and_infernal_death_keep_original_owner_controller_and_re',
    'limited_prepared_session_v5::tests::v5_paid_elenda_natural_combat_lifelink_current_thresholds_and_restored_rep',
]}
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
    what = sys.argv[1]
    root = Path(tempfile.mkdtemp(prefix='probe'))
    print(platform.platform(), platform.processor(), psutil.cpu_count(), 'logical', psutil.cpu_count(False), 'physical',
          psutil.virtual_memory().total >> 20, 'MiB,', psutil.swap_memory().total >> 20, 'MiB swap')
    print('one-thread loop', f'{min(spin() for _ in range(3)):.2f} s; settings',
          {k: v for k, v in os.environ.items() if k.startswith('CARGO_')}, flush=True)
    if os.name == 'nt':
        ask = ('Get-CimInstance Win32_PageFileUsage | Format-List Name,AllocatedBaseSize,CurrentUsage,PeakUsage; '
               'Get-PhysicalDisk | Format-Table FriendlyName,MediaType,BusType,Size; '
               'Get-Volume | Format-Table DriveLetter,Size,SizeRemaining; Get-MMAgent | Format-List MemoryCompression; '
               '(Get-MpComputerStatus).RealTimeProtectionEnabled; Get-Process | Where-Object Name -match "Memory Compression" | Format-Table Name,WorkingSet64')
        sp.run(['powershell', '-NoProfile', '-Command', ask], check=False)
        sys.stdout.flush()
    (root / 'wrapper.rs').write_text(WRAPPER, 'utf8')
    wrapper = root / ('wrapper.exe' if os.name == 'nt' else 'wrapper')
    sp.run(['rustc', '-O', str(root / 'wrapper.rs'), '-o', str(wrapper)], check=True, cwd=root)
    env = dict(os.environ, RUSTC_WORKSPACE_WRAPPER=str(wrapper), CARGO_TERM_COLOR='never')
    if what == 'workspace':
        command = ['cargo', 'test', '--release', '--locked', '--workspace', '--lib', '--no-run']
    else:
        command = ['cargo', 'test', '--release', '--locked', '-p', 'mtg-kernel', '--features', what.replace('limited', 'limited-fdn') + '-fixtures', '--lib', '--no-run']
    threading.Thread(target=sample, daemon=True).start()
    programs = {}
    for build in sys.argv[2:]:
        lto, units, jobs = build.split('/')
        env.update(CARGO_BUILD_JOBS=jobs, CARGO_PROFILE_RELEASE_LTO=lto, CARGO_PROFILE_RELEASE_CODEGEN_UNITS=units, CARGO_TARGET_DIR=str(root / build.replace('/', '-')))
        first, start = len(rows), time.time()
        log = sp.run(command, env=env, stdout=sp.PIPE, stderr=sp.STDOUT, text=True, encoding='utf8', errors='replace')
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
        programs[build] = exe if exe.is_absolute() else Path.cwd() / exe
        print(f'PROBE {build}: program {programs[build].stat().st_size / 1e6:.0f} MB')
    stop.set()
    names = [x[:-6] for x in sp.run([str(next(iter(programs.values()))), '--list'], capture_output=True, text=True).stdout.splitlines() if x.endswith(': test')]
    chosen = [n for n in names if n in TESTS.get(what, []) or n.startswith(tuple(MORE[what] or ['?']))]
    # Alternate the programs, so a machine that slows down slows both.
    for turn in range(3):
        for build, exe in programs.items():
            t = time.time()
            r = sp.run([str(exe), '--exact', '--test-threads=1', *chosen], cwd='mtg-kernel', capture_output=True, text=True)
            print(f'PROBE {build}: turn {turn + 1}, {len(chosen)} tests one at a time: {time.time() - t:.1f} s, exit {r.returncode}', flush=True)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
