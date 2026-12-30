# Basilisk 3 browser engine

This crate wraps the pinned MTG kernel release with a reusable WebAssembly reactor. Use [TRACE.md](../TRACE.md) for the worker protocol and JSON contract.

## Build

On a fresh machine, install Git, Bash, Python 3, Rustup and Node 22 or newer. From this directory install the target with `rustup target add wasm32-wasip1`. The toolchain file selects Rust 1.94.1. Cargo resolves the Git dependency at the exact kernel commit in the manifest. The WebAssembly build needs no C toolchain. The native exporter uses the Rust host linker.

```sh
bash build.sh wasm
BASILISK_SOURCE=/private/model/source-native.json bash build.sh export
bash build.sh package
node test.mjs
```

The native source JSON and its SHA-pinned inputs are private prerequisites for reproducing the bot export. If you already have `basilisk-3.bin` and `basilisk-3.manifest.json`, put both in `dist/` and skip the export. The export verifies the full checkpoint with the normal kernel loader and verifies that precisely the loaded trained parameters are being packed. The blob contains raw binary32 little-endian weights for the 192 registered cards, the padding row, and all non-embedding tensors. Mainboards and token creation share the same registry. The browser reconstructs unused rows as positive zero and checks both file and padded weight identities. It builds the loader's compatibility envelope entirely in memory from the pinned code contract. The optimizer buffers the public loader allocates in memory start at zero.

The build script writes `engine.wasm.gz`, `engine.js` and `worker.js` alongside the bot. Set `WASM_OPT_LEVEL=z` to try a smaller Rust build. To optimize at packaging time, set `WASM_OPT` to the Binaryen executable and add `WASM_OPT_NODE=1` if that executable is the npm JavaScript CLI. The package command reports raw, gzip level 9, and Brotli quality 9 byte counts. With Binaryen enabled it ships whichever module has the smaller gzip payload. With an existing WASM, set `ENGINE_WASM` before packaging.

On the shared Windows desktop, set `DEMOTAPE_ROOT`, `DEMOTAPE_CUBE_ROOT` and `DEMOTAPE_HOST_SLOTS` to the assigned scratch root, Cube drive, and host-slots script. This selects the copied guarded build script and the assigned scratch target and temporary directories. A local Git-source patch in the git-ignored `.cargo/config.toml` can select the existing release checkout. Cargo may rewrite the lock's package source for a path-patched build. Restore the portable Git-source resolution when handing back the files.

## Verify

```sh
export MSYS_NO_PATHCONV=1
node test.mjs --full /private/model --feasibility /private/logs/matchups.jsonl --samples samples
```

This test loads the distributed module with the same shim as the browser. The private fixtures provide a second instance of the same WASM that loads the full checkpoint and compares each chosen index with the kernel's deployed sampler. The test compares complete trace bytes, replays the feasibility outcomes and emits per-game time, WASM linear memory and Node RSS for 20 games. Use plain `node test.mjs` for the public weights-only test.

