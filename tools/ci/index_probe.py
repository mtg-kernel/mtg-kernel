"""Temporary: catch whatever rewrites .git/index while the crate's build script runs. Not for merging."""
import glob, json, os, subprocess as sp, sys, threading, time
from pathlib import Path

trace = Path(os.environ['RUNNER_TEMP']) / 'git-trace.json'
env = dict(os.environ, GIT_TRACE2_EVENT=str(trace), GIT_TRACE2_PARENT_SID='')
env.pop('GIT_TRACE2_PARENT_SID')
stamp = lambda t: time.strftime('%H:%M:%S', time.gmtime(t)) + f'{t % 1:.3f}'[1:]
index = Path('.git/index')
seen = [index.stat().st_mtime]
print('PROBE index at the start', stamp(seen[0]), flush=True)
stop = threading.Event()


def processes():
    if os.name == 'nt':
        ask = "Get-CimInstance Win32_Process | Where-Object { $_.CreationDate -gt (Get-Date).AddMinutes(-3) } | ForEach-Object { $_.CreationDate.ToUniversalTime().ToString('HH:mm:ss.fff') + ' ' + $_.ProcessId + ' < ' + $_.ParentProcessId + ' ' + $_.CommandLine }"
        return sp.run(['powershell', '-NoProfile', '-Command', ask], capture_output=True, text=True).stdout
    return sp.run(['ps', '-eo', 'lstart,pid,ppid,args', '--sort=-start_time'], capture_output=True, text=True).stdout


def watch():
    while not stop.wait(0.05):
        try:
            now = index.stat().st_mtime
        except OSError:
            continue
        if now != seen[-1]:
            seen.append(now)
            found = time.time()
            print('PROBE index REWRITTEN at', stamp(now), 'noticed', stamp(found), flush=True)
            for line in processes().splitlines():
                if line.strip() and not any(x in line for x in ('svchost', 'conhost', 'powershell')):
                    print('PROBE    process', line.strip()[:260])


threading.Thread(target=watch, daemon=True).start()
build = ['cargo', 'check', '--release', '--locked', '-p', 'mtg-kernel', '--features', 'limited-fdn-fixtures native-training-store-v2-production', '--lib']
child = sp.Popen(build, env=env)
start = time.time()
output = None
while child.poll() is None and time.time() - start < 600:
    time.sleep(1)
    done = [p for p in glob.glob('target/release/build/mtg-kernel-*/output')]
    if done and output is None:
        output = time.time()
        print('PROBE build script started', stamp(os.stat(done[0]).st_mtime), 'and its output was there at', stamp(output), flush=True)
    if output and time.time() - output > 15:
        break
if child.poll() is None:
    sp.run(['taskkill', '/T', '/F', '/PID', str(child.pid)] if os.name == 'nt' else ['kill', str(child.pid)], capture_output=True)
stop.set()
time.sleep(0.5)
print('PROBE Git processes, from their own trace:')
for line in trace.read_text('utf8', 'replace').splitlines() if trace.exists() else []:
    try:
        row = json.loads(line)
    except ValueError:
        continue
    if row.get('event') in ('start', 'exit', 'atexit'):
        print('PROBE   ', row.get('time', '')[11:23], row['event'], ' '.join(row.get('argv', []))[:160], row.get('code', ''))
print('PROBE index mtimes', [stamp(x) for x in seen])
