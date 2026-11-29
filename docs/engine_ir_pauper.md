# Pauper engine and collector measurement

Baseline `a7a5196944946ea57805847f12937122c6e434ac`. The two-seat Burn mirror uses game seeds 2026091601 through 2026091604. N=1 and M=4 share their first seed. The raw path shuffles both libraries, draws seven, uses the existing seeded benchmark policy, calls `advance_until_decision` and `step`, and counts each nonterminal decision once. The collector runs the existing Net8 V4 fixture on both seats through `collect_episode` with full tensor and score recording. It verifies natural terminal classification and agreement between completed policy substeps and recorded rows. The two policies and game drivers differ.

## Reproduction

Run inside an admitted host allocation. Build both images from the same commit using Cargo 1.94.1, `cargo build --locked --release --example bench_kernel -j2 --features FEATURE`. Copy the executable after each build. Use `engine-ir-fixture` for clean and `engine-ir-counters` for meter. Both example paths use the platform system allocator. The profile uses opt-level 3, ThinLTO and one codegen unit.

For each binary, run `--engine-ir MODE COUNT` and `--engine-ir MODE COUNT audit`, with MODE in {raw, collector} and COUNT in {1, 4}. Save each stdout JSON as `{clean|meter}-{mode}-{count}-{0|1}.json`, last digit 1 for audit. Audit hashes the raw ordered decision, action, policy RNG and state hash at each step, and records the terminal game and canonical state. Collector audit hashes the full serialized trajectory, including each tensor, selected action, logits and outcome. Audit is outside the cost passes.

On an admitted Linux placement, run the clean Linux binary twice with `valgrind --tool=callgrind --cache-sim=no --branch-sim=no --callgrind-out-file=callgrind.raw.COUNT ./clean --engine-ir raw COUNT`, substituting 1 and 4 for COUNT. Preserve both profiles and Linux binary/toolchain pins. Whole-process Ir includes game setup, raw policy work, the driver and output. Run `python python/tools/engine_ir_report.py DIRECTORY` to check audit parity and subtract the raw counts before division. The reducer accepts native results while Linux profiling awaits admission.

## Counter interpretation

Each region row contains allocator calls, requested allocation bytes, reallocator calls, requested new sizes, entries and inclusive wall nanoseconds, in that order. Zeroed allocations count as allocations. These byte counts describe requests. The select-and-record and engine-step regions are disjoint. The tensor-copy row is a child of select-and-record. The priority menu and observation rows measure the named work wherever called. Subtract children from their enclosing scope before reporting exclusive shares. The whole collector includes session setup, trajectory validation and the amortized push into its decisions vector.

The instrumented image times ordinary GameState clones at the caller and records the number of objects shared. All three arena mutation entry points check the original strong count and time only the shared `Arc::make_mut`. The diagnostic stores an integer backing address and an independent handle ID. If the writer is the original and several derived copies are live, it charges the most recent outstanding share of that backing. A detach consumes one share. Dropping the clone retires its unused share. Clone time excludes later writes. Site zero/unattributed covers shared writes without a matching live handle. Subtract first detaches from clone calls to obtain clones without a charged first shared write. Compare total arena-handle clones to attributed GameState clones for coverage.

## Placement

Desktop WSL2 read-only host preflight on 2026-11-29 returned HCS `0x8037011b` for CpuGroup, ProcessorTopology, QoSCapabilities and VM access. Query and control of vmmemWSL returned Windows error 5. Guest Valgrind is 3.18.1, Ubuntu package `1:3.18.1-1ubuntu2`. The fleet Mac has an arm64 Colima guest and a separate signed delay-stage container. Mac use requires release of the signed reservation and fresh admission.
