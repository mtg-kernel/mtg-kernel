# Pauper engine and collector measurement

**Historical measurements.** The receipts and timings below describe the original harness and measured revisions only. The port keeps those files unchanged. On the current engine, priority-menu timing includes metered castability previews, engine-step timing covers either collector step path, and the V4 scorer still uses its own observation path. Compare clean and instrumented audits from the same revision before interpreting a new run.

Baseline `a7a5196944946ea57805847f12937122c6e434ac`. The two-seat Burn mirror uses game seeds 2026091601 through 2026091604. N=1 and M=4 share their first seed. The raw path shuffles both libraries, draws seven, uses the existing seeded benchmark policy, calls `advance_until_decision` and `step`, and counts each nonterminal decision once. The collector runs the existing Net8 V4 fixture on both seats through `collect_episode` with full tensor and score recording. It verifies natural terminal classification and agreement between completed policy substeps and recorded rows. The two policies and game drivers differ.

**Measured ranking on the typed V4 collector.** Five matched pairs put the V4 scorer observation scope, including binding and decision checks, at 8.34% of collector episode wall, priority-menu construction at 4.38%, tensor-to-record copying at 1.20%, and first arena detaches at 0.64%. These are upper bounds if the entire measured operation were free. The removable fraction remains unmeasured. The clean Linux run measured **88,492,255 Ir per raw game** and **168,985.85 Ir per posed decision** over the three-game suffix.

## Reproduction

Run inside an admitted host allocation. Build both images from the same commit using Cargo 1.94.1, `cargo build --locked --release --example bench_kernel -j2 --features FEATURE`. Copy the executable after each build. Use `engine-ir-fixture` alone for clean and `engine-ir-counters` for meter. `--engine-ir` rejects `count_allocs` without `engine-ir-counters` because the legacy allocator would instrument the clean process. The combined meter build still uses only the engine IR allocator. Both example paths use the platform system allocator. The profile uses opt-level 3, ThinLTO and one codegen unit.

For each binary, run `--engine-ir MODE COUNT` and `--engine-ir MODE COUNT audit`, with MODE in {raw, collector} and COUNT in {1, 4}. Save each stdout JSON as `{clean|meter}-{mode}-{count}-{0|1}.json`, last digit 1 for audit. Audit hashes the raw ordered decision, action, policy RNG and state hash at each step, and records the terminal game and canonical state. Collector audit hashes the full serialized trajectory, including each tensor, selected action, logits and outcome. Audit is outside the cost passes.

On an admitted two-CPU Linux placement, run one process per guest CPU. The measured guest masks were 14 and 15. The following commands run in the receipt directory under the two-CPU claim.

```sh
set -eu
sha256sum clean > callgrind.sha256
profile() {
    profile_name="callgrind.raw.$1"
    taskset -c "$2" sh -c '
        set -eu
        test "$(awk "/Cpus_allowed_list/ {print \$2}" /proc/self/status)" = "$1"
        exec valgrind --tool=callgrind --cache-sim=no --branch-sim=no \
            --callgrind-out-file="$2" ./clean --engine-ir raw "$3"
    ' _ "$2" "$profile_name" "$1" > "$profile_name.json"
}
profile 1 14 & n_pid=$!
profile 4 15 & m_pid=$!
n_status=0; m_status=0
wait "$n_pid" || n_status=$?
wait "$m_pid" || m_status=$?
test "$n_status:$m_status" = "0:0"
sha256sum callgrind.raw.1 callgrind.raw.1.json callgrind.raw.4 callgrind.raw.4.json >> callgrind.sha256
```

Preserve the binary, profiles, stdout JSON, hash manifest and Linux toolchain pins. Whole-process Ir includes game setup, raw policy work, the driver and output. Run `python python/tools/engine_ir_report.py DIRECTORY` to check audit parity and subtract the raw counts before division. For Ir, the reducer requires one unambiguous instruction count per profile with `0 < Ir(N) < Ir(M)`. It verifies all evidence hashes and requires each profiled run's games, posed and forced counts to match the corresponding reference counts. Use `--require-v4-observations` on the typed follow-up to check its one-observation-per-substep coverage. The reducer also accepts the earlier native-only receipts.

## Counter interpretation

Each region row contains allocator calls, requested allocation bytes, reallocator calls, requested new sizes, entries and inclusive wall nanoseconds, in that order. Zeroed allocations count as allocations. These byte counts describe requests. The select-and-record and engine-step regions are disjoint. The tensor-copy row is a child of select-and-record. The priority menu and observation rows measure the named work wherever called. Subtract children from their enclosing scope before reporting exclusive shares. The whole collector includes session setup, trajectory validation and the amortized push into its decisions vector.

The instrumented image times ordinary GameState clones at the caller and records the number of objects shared. All three arena mutation entry points check the original strong count and time only the shared `Arc::make_mut`. The diagnostic stores an integer backing address and an independent handle ID. If the writer is the original and several derived copies are live, it charges the most recent outstanding share of that backing. A detach consumes one share. Dropping the clone retires its unused share. Clone time excludes later writes. Site zero/unattributed covers shared writes without a matching live handle. Subtract first detaches from clone calls to obtain clones without a charged first shared write. Compare total arena-handle clones to attributed GameState clones for coverage.

## Placement

The lead authorized the desktop Windows host-slot claim plus exact WSL2 guest affinity. The Windows supervisor observed mask `0xc000`. The Linux build used logical CPUs 14 and 15 at nice 10. The two concurrent Callgrind processes verified singleton guest masks 14 (N) and 15 (M) before exec. Physical hypervisor placement remains unverified. The earlier read-only HCS preflight returned `0x8037011b` for placement queries and Windows error 5 for vmmemWSL access. Both profiles exited zero and the claim was released.

## Clean Linux Callgrind result

| Raw Burn mirror | N = 1 | M = 4 | M minus N |
|---|---:|---:|---:|
| Ir | 158,231,638 | 423,708,403 | 265,476,765 |
| Natural games | 1 | 4 | 3 |
| Posed decisions | 937 | 2,508 | 1,571 |
| Forced decisions | 747 | 1,931 | 1,184 |

Dividing 265,476,765 Ir by 3 games gives **88,492,255 Ir/game**. Dividing by 1,571 posed decisions gives **168,985.85 Ir/posed**. These whole-process counts cover raw engine and benchmark policy work. The hash-checking reducer verified the clean ELF, both profiles and both stdout files against the manifest, and matched each game, posed and forced count against the sealed native evidence. A separate Linux audit reproduced the native action-order, RNG, outcome and canonical-state records for all four seeds.

The clean binary was built from `e41d6c5926fa996ecc3869931d77d2280fd7aa54` for `x86_64-unknown-linux-gnu` with Rust/Cargo 1.94.1, opt-level 3, ThinLTO and one codegen unit. The ELF identifies LLD 21.1.8. Valgrind was 3.18.1, Ubuntu package `1:3.18.1-1ubuntu2`. Binary, profile and stdout hashes, exit codes, seeds and placement are in the [Linux receipt](receipts/engine_ir_pauper_linux.json).

## Native result on the four seeded Burn mirrors

The first measurement used commit `0a7c0e2be8c83b21043048972c8bf0d004347bb6`. All four seeds matched between clean and instrumented binaries on ordered action/RNG traces, canonical terminal states, winners and full collector trajectory hashes. The smaller run reproduced the prefix. [Machine-readable raw counts, per-site times, hashes and toolchain](receipts/engine_ir_pauper_windows.json)

| Raw engine and random legal policy | N=1 | M=4 | M minus N |
|---|---:|---:|---:|
| Natural games | 1 | 4 | 3 |
| Posed decisions | 937 | 2,508 | 1,571 |
| Forced one-legal decisions | 747 | 1,931 | 1,184 |
| Alloc calls | 42,005 | 112,113 | 70,108 |
| Realloc calls | 1,199 | 3,765 | 2,566 |
| Alloc requested bytes | 8,035,553 | 21,712,998 | 13,677,445 |
| Realloc requested bytes | 769,176 | 2,556,948 | 1,787,772 |

The suffix has **24,224.7 allocation/reallocation calls per game**, **46.26 per posed decision** and **75.37% forced decisions**. Each rate uses `(counter_M - counter_N) / (denominator_M - denominator_N)`.

| Real collector (fixed two-seat V4 inference) | N=1 | M=4 | M minus N |
|---|---:|---:|---:|
| Natural games | 1 | 4 | 3 |
| Recorded policy substeps | 109 | 566 | 457 |
| Alloc calls | 45,159 | 216,101 | 170,942 |
| Realloc calls | 3,935 | 23,452 | 19,517 |
| Alloc requested bytes | 118,786,524 | 166,272,416 | 47,485,892 |
| Realloc requested bytes | 10,134,640 | 49,151,496 | 39,016,856 |

Across the full collector fixture this is **416.76 calls and 189,284 requested bytes per substep**. The actual select-and-record scope accounts for **179.73 calls and 141,236 bytes/substep**. Engine step separately accounts for **231.35 calls and 45,736 bytes/substep**. The select-and-record scope includes the tensor copy, at 11.13 calls and 16,982 bytes/substep. Its median inclusive wall share is 63.03% across the five paired runs. Only a portion is attributable to record copying.

| Workload and spell_costs_v1.rs baseline line | Clones | With / without first detach | Objects at clone / copied | Clone / detach ms |
|---|---:|---:|---:|---:|
| Raw 90 | 32 | 14 / 18 | 3,904 / 1,707 | 0.120 / 0.729 |
| Raw 2302 | 2 | 2 / 0 | 245 / 245 | 0.016 / 0.098 |
| Raw 2393 | 14 | 14 / 0 | 1,707 / 1,707 | 0.121 / 0.608 |
| Collector 90 | 48 | 15 / 33 | 5,810 / 1,812 | 0.172 / 0.438 |
| Collector 2302 | 6 | 6 / 0 | 728 / 728 | 0.043 / 0.129 |
| Collector 2393 | 18 | 18 / 0 | 2,177 / 2,177 | 0.162 / 0.244 |

These are differenced counts and times from the middle of five warmed pairs. All 48 raw and 72 collector arena-handle clones reconcile to those three sites. All 30 raw and 39 collector detach events matched a live share, with zero ambiguous original writes. The four named engine.rs sites at baseline lines 10282, 12377, 33271 and 36523 each recorded zero clones and zero copies in both workloads. Their cost in decks that exercise them remains unknown.

### Measured opportunity bounds

One warmup and five alternating clean/meter, N/M pairs ran on desktop logical CPUs 0 and 1. For each pair, divide the difference in scope time by the difference in metered collector episode time, then take the median. These are conditional ceilings: a change removing a fraction `f` of a scope could save at most that share times `f` before its own costs. They describe this fixture and exclude training, trajectory serialization and compression. Scope shares can overlap.

| Candidate, ranked on the measured collector work | Measured share of collection wall | Range across paired runs |
|---|---:|---:|
| Priority-menu construction | 4.43% | 3.99% to 4.69% |
| Tensor-to-record buffer copy | 1.29% | 1.16% to 1.42% |
| First shared arena detach | 0.61% | 0.55% to 0.65% |

The menu row covers 1,644 differenced constructions. Observation V1/V2 hooks had **zero invocations** on the typed V4 path, so this result bounds priority-menu construction alone. The first receipt marks that observation timing and the raw driver's unused tensor-copy timing as null. The clone-plus-detach ceiling is 0.86% of collector time. Clone and detach have disjoint timers. The raw driver spends 11.22% in the menu and 3.78% in detaches, each normalized to its own metered wall. The two workloads have different decision distributions.

The paired median overhead `meter/clean - 1` was +12.74% for raw and -0.83% for collector episode time. Ranges were +0.72% to +87.84% and -16.01% to +24.01%, respectively. Timing noise swamps a small collector overhead. The first single-game collector profile had a 12-second wall stall and was retained outside the five-pair timing sample. All six same-CPU passes, including warmup, reproduced the allocation counts above.


### Typed V4 observation follow-up

Commit `1c093cc95a5b95c6b7bcdf97ddf91311e645eb38` adds a timer around the actual V4 scorer observation. The clean comparator, four seeds and build profile match the first measurement. The new timer recorded 109 entries at N and 566 at M. Its 457 incremental calls requested 6,033,475 bytes through 13,563 allocations and 11,800,160 bytes through 1,819 reallocations. Total differenced allocation counts and bytes for both workloads agree exactly with the first measurement. All four ordered action/RNG, outcome, canonical-state and collector trajectory audits still match. [Typed V4 receipt](receipts/engine_ir_pauper_v4_windows.json)

| Rank | Scope eligible for possible savings | Median collector wall share | Range, five warmed pairs |
|---:|---|---:|---:|
| 1 | V4 scorer observation | 8.34% | 8.16% to 8.91% |
| 2 | Raw priority-menu construction inside collection | 4.38% | 4.06% to 4.58% |
| 3 | Tensor-to-record copy | 1.20% | 1.12% to 1.27% |
| 4 | First shared arena detach | 0.64% | 0.52% to 0.67% |

The denominator is differenced metered `collect_episode` wall time for three completed games. These bounds cover the listed scopes, which include allocation and copy work. A cache hit still has lookup, invalidation and verification costs. The inclusive select-and-record median was 62.01% on the typed build and contains the observation and tensor-copy rows. Meter overhead was +8.76% median on collector wall (range -30.99% to +15.08%) and -3.00% median on the raw driver (range -42.75% to +40.49%). Negative pairs show the limits of wall-time differencing at this scale.

The existing Burn goldfish outcome and ordered-priority prefix tests and the legacy 16-game seeded async rollout golden passed (3/3). The unchanged test sources were linked against the original clean release library. The async golden verifies pinned batch membership, episode traces, substep counts and outcomes. Desktop claims were released.
