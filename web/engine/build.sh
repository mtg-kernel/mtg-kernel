#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export MSYS_NO_PATHCONV=1
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_RELEASE_OPT_LEVEL="${WASM_OPT_LEVEL:-s}"
label="${BUILD_LABEL:-engine-${CARGO_PROFILE_RELEASE_OPT_LEVEL}}"
if [[ -n "${DEMOTAPE_ROOT:-}" ]]; then
  export TMP="$DEMOTAPE_ROOT/tmp" TEMP="$DEMOTAPE_ROOT/tmp" TMPDIR="$DEMOTAPE_ROOT/tmp"
  export CARGO_TARGET_DIR="$DEMOTAPE_ROOT/target"
fi

# The shared desktop always enters through the same guarded build path.
# Elsewhere, use the same four-job cap and the pinned Cargo resolution.
build() {
  if [[ -n "${DEMOTAPE_ROOT:-}" ]]; then
    "$PYTHON" gated_wasm_build.py "$label-$1" "${2}" -j 4 "${@:3}"
  else
    cargo "${2}" -j 4 --locked "${@:3}"
  fi
}

phase="${1:-all}"
case "$phase" in
  wasm|export|package|all) ;;
  *) echo "Usage: bash build.sh [wasm|export|package|all] [native-source.json]" >&2; exit 2 ;;
esac

if [[ "$phase" == wasm || "$phase" == all || ( "$phase" == export && -n "${DEMOTAPE_ROOT:-}" ) ]]; then
  PYTHON="$(command -v python3 || command -v python)"
fi

if [[ "$phase" == wasm || "$phase" == all ]]; then
  # Rust panic locations also carry compiler source paths in stripped WASM.
  # Remap them without touching any of the kernel's embedded source bytes.
  (
    CARGO_ENCODED_RUSTFLAGS="$("$PYTHON" - <<'PY'
import os
import shlex
from pathlib import Path

encoded = os.environ.get("CARGO_ENCODED_RUSTFLAGS")
flags = encoded.split("\x1f") if encoded else shlex.split(os.environ.get("RUSTFLAGS", ""))
roots = [
    (Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")), "/cargo"),
    (Path(os.environ.get("CARGO_TARGET_DIR", "target")), "/target"),
    (Path(os.environ.get("DEMOTAPE_ROOT", Path.cwd().parents[1])), "/workspace"),
]
for root, virtual in roots:
    resolved = root.resolve()
    for spelling in dict.fromkeys((str(resolved), resolved.as_posix())):
        flags.append(f"--remap-path-prefix={spelling}={virtual}")
print("\x1f".join(flags), end="")
PY
)"
    export CARGO_ENCODED_RUSTFLAGS
    build wasm build --release --target wasm32-wasip1 --lib
  )
fi
if [[ "$phase" == export || "$phase" == all ]]; then
  source="${2:-${BASILISK_SOURCE:-}}"
  if [[ -z "$source" ]]; then
    echo "Set BASILISK_SOURCE to the private native model source JSON." >&2
    exit 2
  fi
  # The exporter runs one checkpoint load. Fat LTO is only needed on web.
  CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4 \
    build export run --release --bin export_bot -- "$source" dist
fi
if [[ "$phase" == package || "$phase" == all ]]; then
  target="${CARGO_TARGET_DIR:-target}"
  node package.mjs "${ENGINE_WASM:-$target/wasm32-wasip1/release/mtgk_web_engine.wasm}"
fi
