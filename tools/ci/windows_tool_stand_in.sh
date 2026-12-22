#!/bin/bash
# Temporary, for .github/workflows/windows-heap-probe.yml only. Stands in for
# the C compiler, the librarian and the linker of Windows on a Linux machine:
# writes an empty library where the caller expects a file. The probe measures
# only the Rust compiler.
out=
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out=$2; shift ;;
    -Fo*|/Fo*) out=${1:3} ;;
    -out:*|-OUT:*|/out:*|/OUT:*) out=${1:5} ;;
    cq|rcs|crs|cqT|s) out=$2; shift ;;
  esac
  shift
done
if [ -n "$out" ]; then printf '!<arch>\n' > "$out"; fi
