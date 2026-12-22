#!/bin/bash
# Temporary, for .github/workflows/build-time-probe.yml only: run one of CI's
# big builds and print how long it took, the compiler's phases that lasted a
# second or more, and the machine's memory, paging and processor use.
set -euo pipefail

usage="$RUNNER_TEMP/usage.txt"
if [ "$RUNNER_OS" = Windows ]; then
  usage=$(cygpath -u "$usage")
  powershell -NoProfile -Command "Get-CimInstance Win32_PageFileUsage | Format-List Name,AllocatedBaseSize,CurrentUsage,PeakUsage; (Get-CimInstance Win32_Processor).Name" || true
  typeperf '\Memory\Available MBytes' '\Memory\Committed Bytes' '\Memory\Pages Input/sec' \
    '\Memory\Pages Output/sec' '\Processor(_Total)\% Processor Time' '\PhysicalDisk(_Total)\% Disk Time' \
    -si 20 > "$usage" 2>&1 &
else
  grep -m 1 'model name' /proc/cpuinfo
  export CARGO_BUILD_JOBS=4
  vmstat -t -S M 20 > "$usage" 2>&1 &
fi
watcher=$!

begin=$SECONDS
status=0
case "$PROBE_BUILD" in
  library)
    python python/tools/run_rust_workspace_tests.py --part lib --list-only tests.json > build.log 2>&1 || status=$?
    ;;
  eternal)
    python python/tools/run_rust_integration_tests.py eternal_integration \
      --features eternal-fixtures,m5-driver-fixtures --list-only tests.json > build.log 2>&1 || status=$?
    ;;
esac
echo "PROBE build $((SECONDS - begin)) s, exit $status"
kill "$watcher" || true
grep -E 'Compiling mtg|Finished|Running|error|warning: .*incremental' build.log | head -n 40 || true
echo '--- phases of a second or more'
grep -E '^time: +[1-9][0-9]*\.' build.log | tail -n 400 || true
echo '--- machine, every 20 seconds'
cat "$usage"
if [ "$RUNNER_OS" = Windows ]; then
  powershell -NoProfile -Command "Get-CimInstance Win32_PageFileUsage | Format-List Name,AllocatedBaseSize,CurrentUsage,PeakUsage" || true
fi
if [ "$status" != 0 ]; then tail -n 60 build.log; fi
exit "$status"
