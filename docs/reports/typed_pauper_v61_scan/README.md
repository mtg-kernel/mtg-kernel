# Typed Pauper V61 visibility scan

**Decision. Stop work on the empty-registry shortcut.** Three scans per typed observation all qualified for the shortcut. Across four Burn mirrors, their measured difference amounted to 38.3 microseconds per game, a median 0.0605% of collector episode wall. That return on this workload does not warrant production changes or archive qualification. Other observation work and the priority menu remain unmeasured by this probe.

| Per four-game replay | Result |
| --- | ---: |
| Typed observations, P0 / P1 | 566, split 217 / 349 |
| Empty-registry hits / checks | 1,698 / 1,698 |
| Live objects visited by one full scan per check | 205,623 |
| Full predicate, median ns/check | 112.7 |
| Checked shortcut, median ns/check | 23.1 |
| Paired difference, median microseconds/game | 38.3 |
| Paired difference / collector wall, median (five-pass range) | 0.0605% (0.0562% to 0.0909%) |

## What was measured

The scorer's raw V4 observation calls the V61 legacy visibility guard while building public facts. The guard already stores the registry IDs for Alesha, Who Laughs at Fate and Nine-Lives Familiar in a process-wide immutable set. The Pauper registry contains neither card. The probe evaluated the ordinary live-object predicate and the same predicate preceded by `!ids.is_empty()`. It retained the separate history and stack checks, including the unconditional Alesha departure marker. A different reuse opportunity in the V7 scorer would require editing the byte-pinned V2 layout source at its call site. The pinned source and inventories were preserved.

The scratch image ran the ordinary Net8, two-seat typed V4 collector from the pinned diagnostic fixture on engine base `8d2d3d9e0fa0bad3619abc44d767256664e37773`. The four seeds were 2026091601 through 2026091604. At each check, the probe timed full, shortcut, shortcut, full on the same immutable state and viewer, asserted both pairs equal, and returned the full result. The counter enclosed only raw V4 observation construction. The reported object count is the number of entries one full scan visited across those checks. Calls outside that observation scope do not contribute. [Fixture and original scope measurements](https://github.com/mtg-kernel/mtg-kernel/blob/c1037046db1594c9b3934a9b68a16464f77502dd/docs/engine_ir_pauper.md)

Each of six passes included a separate meter-off four-game control with the same binary and seeds. Control and metered process order alternated. The first pass warmed the fixture. For each remaining pass, divide each predicate's accumulated nanoseconds by twice the check count. Divide the difference of the two accumulated times by two and then by the paired meter-off collector wall. The table gives medians of those pass-level statistics. Both predicate measurements include timer overhead. The percentage estimates the contribution of this particular scan inside the typed observation. There is no end-to-end production CPU/game measurement. [Raw counts, timings, seeds and hashes](measurement.json)

All six metered and six control replays reproduced all four archived full trajectory hashes. Each recorded 566 substeps. The patch remained in scratch. The corrected measurement driver exited zero. An earlier diagnostic placement tripped the V2 source-digest guard, and an earlier control-driver assertion failed after linking. The final readout reused the successful binary. Production clone/restore and Cube tests, model/checkpoint archive replay, and production A/B/B/A were outside the no-go measurement.

## Receipts and reproduction

The desktop admitted CPUs 14 and 15, mask `0xc000`, with BelowNormal priority. The Rust 1.94.1 release build used ThinLTO, one codegen unit and MSVC PE linker version 14.50. There was no GPU allocation. The machine-readable receipt contains the exact toolchain, build/readout claims and binary SHA-256.

Cold evidence is under `E:/engine-ir-pauper-20261129/v61-scan-8d2d3d9/`. Its 38-file index SHA-256 is `988c49e22cd192c51c1567ddda62c67940cbc7c5a5011b26cc1cdd3c00abd744`. It includes the per-decision rows, process outputs, failed-attempt logs, driver, reducer, and the scratch-only source patch. The sealed Windows measurement file SHA-256 is `483e33321d2f2c915801135c0c776f4b6939ddad51ddb866e6dfe6e1f0d3c6c8`. The same JSON with repository LF line endings hashes to `f4c50b79b70cb7e8d3fed8868f88fa7b4f25e922cec3df48bbd0bb273b2c716c`. The binary is preserved under `E:/pinned-binaries/2c75699f02262c11d673760d917517b32d6c820a4c9499133edcd6984f2f63ac/`.

To reproduce in an admitted allocation, apply the indexed `diagnostic.patch` to a scratch checkout of the stated base and build `cargo build --release --locked -j2 --example typed_fact_measure`. Run `typed_fact_measure 4` with `MEASURE_TYPED_FACTS` absent for the control and set to `1` for the metered pass. The sealed `readout.py` records the alternating process order, exact-hash checks and row reduction. The reducer also runs directly beside the included measurement JSON.
