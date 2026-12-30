# Ordinary trainer PGO build

This opt-in Linux x86-64 recipe produces an ordinary native trainer using a sealed LLVM profile. It uses Rust and Cargo 1.94.1, LLVM and LLD 21.1.8, the GCC 11.4.0 driver, the source's ThinLTO and one-codegen-unit release settings, and the x86-64-v3 target. Run it under the existing build resource guard. The active Stage 1 ladder retains its signed binary.

## Build and reproduce

Use a clean checkout of the source commit named in the input manifest with the pinned Rust toolchain on PATH and an available locked Cargo dependency cache. Keep source, toolchain, profile and target at the same absolute guest paths across the two builds. Give each build a new target directory path. A private mount namespace can give independent targets the same visible path.

```sh
python3 tools/pinned-release-build/ordinary-pgo/build.py \
    --source "$source" --target-dir "$fresh_target" \
    --manifest "$profile_manifest" --manifest-sha256 "$manifest_sha" \
    --profdata "$profdata" --expected-elf-sha256 "$reference_elf_sha"
```

Add `--check` for preflight. The builder verifies the manifest digest, Git commit and tree, source cleanliness, profile SHA-256, toolchain and actual ELF linker. It passes a recorded environment to the pinned toolchain and rejects Cargo configuration in the selected dependency cache and the source's ancestor directories. Use `--cargo-home` to select a configuration-free cache. With an expected ELF digest it refuses a mismatch and retains the produced ELF for diagnosis. A successful build writes `pgo-build-receipt.json` alongside the output tree.

For a new profile or source pin, first run without `--expected-elf-sha256` to obtain a candidate digest. The receipt records null for `elf_matches_expected_sha256` when no expected digest was supplied. Repeat under the same pins with clean target state and supply the candidate digest. Both artifacts stay outside the lineage launcher until archive qualification.

The E1 reference manifest is [e1-profile.json](e1-profile.json), SHA-256 `ec8c4b10375058631249e9a20fcd44f7b94cb2184a57e096d329c708b98b752e`. The reference ELF is `217cbac899e0ff6c3372531bbf90ee358d58671fa788f3b0514f580b38abd5db`. The E1 private archive and toolchain custody records retain the original absolute paths and the profile bytes. The manifest's `source_date_epoch` pins the build clock for C dependencies that embed a date or time. E1 matches the allocator timestamp in the qualified ELF. For a new profile or source manifest, choose the source commit's UTC epoch and keep it fixed across the two builds.

## Profile generation and refresh

1. Build the same ordinary target from the pinned commit and toolchain, with `-C target-cpu=x86-64-v3 -C profile-generate=...` in an independent empty target. Pin the instrumented binary.
2. Replay the frozen profile workloads through the ordinary exact archive guard. For E1 these were pair 02 B120-L0 segments 001872 and 003744, each 16 updates. The manifest binds both configs, their exact replay receipts, and their raw profiles, the instrumented ELF and merge-tool digests, and the reserved comparison configs. Use a separate fresh profile output for each run. Keep compiler-generated and unrelated runtime profiles out of the merge.
3. Use LLVM 21.1.8 `llvm-profdata merge --num-threads=1` on exactly those verified raw profile files. The E1 `llvm-profdata` executable SHA-256 was `06460e224774bc4078d949d16bf81b793632b42ad3d06351b91d9548aa1616b9`. Seal the guide and its SHA-256. Reproduce from the sealed guide. Running the instrumentation again creates a new profile input if its bytes differ.
4. Sign off on the new profile manifest, repeat clean-build reproduction and exact archive replay, and record the updated pins. Qualification attaches to the ELF and new guide, including a refreshed guide for an existing source.

## Archive gate before use

Run the ordinary exact archive guard using the actual rebuilt ELF on a distinct, pinned comparison segment. E1 reserved early 000000 and late 007472 for verification. Compare ordered trajectories and retry ledgers, every before and after state pair, and full checkpoint bytes including Adam. In the launch receipt record the admitted ELF SHA-256, the profile manifest and guide SHA-256s, and the successful reproduction and replay receipt hashes. Acquire the required exact-head cross-family tooling review before deployment. Rebracket at the post-ladder placement before using the measured uplift for that placement's capacity estimate.
