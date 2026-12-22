#!/bin/bash
# Temporary, for .github/workflows/windows-heap-probe.yml only: run one of CI's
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

session() { ls -d target/release/incremental/mtg_kernel-*/s-* 2>/dev/null | grep -v '\.lock$' || true; }
status=0
for change in ${PROBE_CHANGES:-none}; do
  if [ "$change" != none ]; then
    curl -fsSL "https://github.com/$GITHUB_REPOSITORY/pull/$change.diff" -o change.diff
    git apply --stat change.diff | tail -n 1
    git apply change.diff
  fi
  touch build-start
  begin=$SECONDS
  case "$PROBE_BUILD" in
    library)
      python python/tools/run_rust_workspace_tests.py --part lib --list-only tests.json > build.log 2>&1 || status=$?
      ;;
    windows)
      cargo test --release --locked -p mtg-kernel --lib --no-run --target x86_64-pc-windows-msvc > build.log 2>&1 || status=$?
      ;;
    eternal)
      python python/tools/run_rust_integration_tests.py eternal_integration \
        --features eternal-fixtures,m5-driver-fixtures --list-only tests.json > build.log 2>&1 || status=$?
      ;;
  esac
  echo "PROBE build of $change: $((SECONDS - begin)) s, exit $status"
  # Pieces of machine code taken from the state keep the state's file times.
  for folder in $(session); do
    echo "PROBE $folder: $(find "$folder" -name '*.o' | wc -l) pieces, $(find "$folder" -name '*.o' -newer build-start | wc -l) of them compiled now"
  done
  grep -E 'Compiling mtg|Finished|Running|error|warning: .*incremental' build.log | head -n 40 || true
  echo "--- phases of five seconds or more, change $change"
  grep -E '^time: ' build.log | awk '$2 + 0 >= 5' || true
  if [ "$status" != 0 ]; then break; fi
done
kill "$watcher" || true
echo '--- machine, every 20 seconds'
cat "$usage"
if [ "$RUNNER_OS" = Windows ]; then
  powershell -NoProfile -Command "Get-CimInstance Win32_PageFileUsage | Format-List Name,AllocatedBaseSize,CurrentUsage,PeakUsage" || true
fi
if [ "$status" != 0 ]; then tail -n 60 build.log; fi
exit "$status"
