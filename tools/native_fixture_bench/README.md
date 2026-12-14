# Native fixture benchmark (#595)

An opt-in local benchmark of `native_expanded_training_run_v1` on a small
deterministic workload. It follows the common benchmark contract in #594 and
needs no private checkpoint, plan or fleet access. Standard-library Python 3.11+
on Linux, macOS or Windows. Linux and macOS time each run with `os.wait4`, and
Windows runs each in its own job object (see [Windows](#windows)).

The workload is the source-generated net-8 fixture that the run's own tests use:

- synthetic, valid FlatV4 weights;
- the checked-in Affinity and Terror decks;
- ordinary self-play against the current learner (the C recipe);
- an explicit seed schedule: episode `g` of iteration `i` has seed `seed + i * games + g` and starting player `g % 2`.

It has two cases:

- `fresh` runs `--updates` iterations from the fresh source (Adam step 0).
- `warm` resumes a retained warmed checkpoint. The generator runs the first `--warmup-updates` iterations of the same schedule in process. The warm case then runs the next `--updates` iterations from that state.

With `--pool-members`, it adds pool cases (#599), which play a W5-shaped roster of fixed opponents instead of the current learner:

- The generator writes the largest pool's members under `pool/member-NN/`. Each member is a distinct, valid checkpoint container (about 15 MB) over the fresh source's import, which all members share. No private model is used.
- `poolN` runs the `fresh` schedule, except that every slot plays a fixed member of the first N. Slot `j` of iteration `i` plays member `u64_be(sha256(json([tag, seed_root, i, j]))[0..8]) mod N`. The JSON is compact, the tag is `mtg-kernel-pool-fixture-draw/v1` and the seed root is the fixture seed in decimal. `fixture.json` records the members and every case's drawn ids.

Before running a pool fixture, the driver verifies the shared descriptor and all
member checkpoint pins. It recomputes each draw and checks that the pool config
matches the fresh schedule with those fixed opponents. This reads the pinned
files before timing. Each sample starts a new process with the existing OS page
cache. The benchmark manifest records the roster and the draws of selected cases.
- Start with `--pool-members 2,18`. Add 64 only after the 18-member memory envelope is known.

## 1. Build the two arms

Build the baseline (for example `origin/main`) and the candidate in separate worktrees. Use the same toolchain, profile and flags for both. Name both binaries in the results.

```bash
cargo build --release --locked -j 1 -p mtg-kernel --bin native_expanded_training_run_v1
```

On Windows the binary is `native_expanded_training_run_v1.exe`, built with the MSVC toolchain. On a shared project machine, run every build and timed run through its installed reservation and build guard (#594): builds as `python/tools/host_slots_v1.py run --wait` claims, and the timed comparison inside a `python/tools/host_reservation_v1.py` reservation with `host_slots_v1.py timed --cores` ([docs/host_slots_v1.md](../../docs/host_slots_v1.md)).

The checked-in release profile (thin LTO, `codegen-units = 1`) needs well over 15 GiB of RAM to build the crate's lib tests. On a smaller machine you can apply the same override to both arms and record it with `--build-profile`. Timings from such a build are not checked-in-profile results.

```bash
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_INCREMENTAL=0
```

### Optional FlatV4 transport diagnostic (#1230)

Build a single CPU trainer with the extra Cargo feature
`--features fixture-flat-v4-json`. Pass the **same executable** to both
`--baseline` and `--candidate` under different names and add `--flat-v4-json`
to `bench.py run`. Use shared `--env` settings only. The driver rejects
`--arm-env` and checks parity as a single build. The usual fixture generation,
guard, retention and comparison rules still apply.

The driver passes `--fixture-flat-v4 direct` to A and `--fixture-flat-v4 json`
to B. For each acting seat, B serializes the filled FlatV4 tensor's 13 vectors
to JSON once in memory and decodes them back into the scorer's tensor slot.
The existing cache lookup, forward, menu order, seat RNG and trajectory capture
all use the same code in both arms. The diagnostic excludes IPC and bot selection.
Leaving the feature off removes the hooks and the native option.

Each process checks its score count against the policy decisions recorded for
both seats, including cache hits. A must report zero round trips. B must report
one per decision. The driver retains the stdout-only `fixture_flat_v4` counts
in sample and receipt order, prefix first on a cold resume, and rejects missing
or inconsistent evidence. These counts are separate from the learner-only work
rates. Run files and the timed interval stay unchanged.

## 2. Generate the fixture

The generator is an ignored lib test of the candidate source, `native_expanded_training_run_v1::fixture_bench_v1::write_native_fixture_v1`.

```bash
python3 tools/native_fixture_bench/bench.py generate --root /abs/fixture \
  --seed 2026091601 --updates 2 --games 2 --warmup-updates 2
# or, with an already built lib test executable:
#   ... generate --root /abs/fixture --test-binary target/release/deps/mtg_kernel-<hash>
```

`--root` must be absent or empty. It receives:

- `source/` and `descriptor.json`;
- `cases/NAME/config.json`;
- `warmup/run/` and `warm/checkpoint.json`;
- with `--pool-members`, `pool/member-NN/checkpoint.json`;
- `fixture.json`, the schema `mtg-kernel-native-fixture/v1`. It holds the options, the generator's build identity and every case's config pin;
- `generate/`, the command and logs. Generation time includes the warm-up and is not a sample.

Every case writes its run to the fixed `ROOT/work/NAME/run`.

## 3. Run the comparison

```bash
python3 tools/native_fixture_bench/bench.py run --fixture /abs/fixture --out /abs/results \
  --baseline main=/abs/main/native_expanded_training_run_v1 \
  --candidate branch=/abs/branch/native_expanded_training_run_v1 \
  --blocks 2 --warmup-runs 1 --cold-resume \
  --build-profile "release, checked-in profile" --label "machine, conditions"
```

For each case the driver runs, in order:

1. untimed warm-up runs, A then B;
2. `--blocks` A-B-B-A blocks;
3. with `--cold-resume`, a check for each arm. It stops after one iteration with `--max-new-iterations 1`, then finishes in a new process.

Every sample is a new process. The page cache is not dropped. `--plan-only` prints the order. After each sample, the driver moves the case's fixed run directory to `runs/CASE/NNN-KIND-POSITION-ARM/run`.

For every sample, the driver records:

- wall time, user and system CPU and peak RSS, from `wait4` (on Windows, from the sample's job object);
- the run's own per-iteration `scheduler_timing` lines;
- the receipts' phase timings: collection, input read, replay and preparation, learner update and checkpoint I/O;
- durable completed iterations, the state at each boundary and storage bytes;
- the cache diagnostics file, from `MTG_KERNEL_CACHE_DIAGNOSTICS_V1`.

### Completed work per second

After the process exits, the driver reads the collection and update receipts
pinned by each completed iteration. It divides each total below by the final
process's wall time, including startup, validation and publication. Higher is
better for all three rates.

| Metric | Work counted |
|---|---|
| `games_per_second` | One completed game per trajectory in the collection consumed by the update |
| `learner_physical_decisions_per_second` | Learner game decisions (`physical_decisions` in the update) |
| `learner_policy_substeps_per_second` | Learner policy selections (`policy_substeps` in the update). A game decision can require several selections. |

The final process's ordered iteration numbers, Adam steps and checkpoint pins
must match the durable boundaries. For a cold resume the archive also contains
iteration 0, which ran in the first process. The driver excludes its counts,
phase times and wall time. Only timed samples enter the A-B-B-A comparison.

Older cold-resume reports summed receipt phases over both processes. When
reading retained samples, `compare` and `receipt` recompute cold `receipts.*`
totals from the verified final-process iterations. A missing checkpoint match
leaves these totals unavailable. A missing duration in that interval leaves
that phase unavailable. The driver leaves the stored sample rows unchanged.

A missing or invalid count in any included iteration leaves that rate
unavailable for the sample. Unverified or mismatched receipts cannot supply
rates. The driver keeps the counts in `samples.jsonl` before pruning. Both
`compare` and `receipt` use those counts even if the run tree is gone. Older
samples containing only timings remain readable and supply no inferred rates.

### Cache diagnostics

The driver sets `MTG_KERNEL_CACHE_DIAGNOSTICS_V1` for every sample by default.
Use `--no-cache-diagnostics` for a matched timing run that excludes diagnostic
report creation. It also removes an inherited diagnostics path from the sample
environment. Cache counters still run in builds that include the instrumentation.
A build without support for that variable ignores it.
`--env KEY=VALUE` and `--arm-env ARM:KEY=VALUE` pass extra settings to the samples.

Each diagnostics line holds this process's cumulative counters, so differences between lines give one iteration's. The sections are:

- `loaded_source` (#595): loads and copies by caller role;
- `opponent_cache` (#599) records lookup outcomes, hit, pin revalidation and fork time, full-load work, entries and evictions. `revalidated_payload_bytes` counts held payload covered by successful hit revalidation, including resident checks that skip the byte read. Held policy bytes count owned f32 payloads and shared model f32 payloads. It also reports the summed collection caches, with their transient-slot hits and live and peak charged bytes, and the collection boundary's pin checks.
- `verified_bytes`: the verified-bytes memo's budget, entries, comparisons, misses by reason, hashes, records, copied bytes and evictions, and with resident reads (#592) the reads it served;
- `retained_files`: logical file payload bytes across both caches, and how much repeats equal bytes at the same path;
- `io`: pinned file reads by the fresh-source reader and checkpoint decodes. Process-cache hit revalidation uses a separate reader.
- `process`: peak and current resident memory, on Linux only, and CPU seconds. Elsewhere the memory fields are null, and the driver's own figures cover each sample (`wait4`, or the job object on Windows).

Opponent cache bounds (#599 milestone 3). Both kinds of cache are LRU under an entry cap and a byte budget: the process cache, and one cache per collector and per serial replay. An entry larger than the budget is served once and not kept; a collector or replay cache keeps that one entry in a transient slot and serves it again until it loads another source, keeps an entry of that source or refuses another entry. A load served from the slot is not revalidated or reloaded, as a kept entry is not at the default budget, so under 0 entries or a tiny budget a repeated source is no longer re-verified (serial replay) or loaded in full (an unverified collector source) on each load. None of these settings enters a run config or identity. A flag above its maximum is rejected; a variable above its maximum is clamped to it, and a variable that does not parse as a number falls back to the default:

| Cache | Flag | Variable | Default | Maximum |
|---|---|---|---:|---:|
| process, entries | `--opponent-cache-entries` | `MTG_KERNEL_OPPONENT_CACHE_ENTRIES` | 32 | 256 |
| process, MiB | `--opponent-cache-mib` | `MTG_KERNEL_OPPONENT_CACHE_MIB` | 768 | 16384 |
| per collector or replay, entries | `--collection-opponent-cache-entries` | `MTG_KERNEL_COLLECTION_OPPONENT_CACHE_ENTRIES` | 8 | 128 |
| per collector or replay, MiB | `--collection-opponent-cache-mib` | `MTG_KERNEL_COLLECTION_OPPONENT_CACHE_MIB` | 256 | 16384 |

The process cache charges each entry's owned policy bytes and pin metadata, and each shared model once. A collector or replay cache charges each entry's owned policy bytes and source descriptor, and each distinct model its entries hold, once per cache, whether or not the process cache also holds that model. Both budgets cover the float payloads of base net-8 models and any installed S models or wide nets held by admitted entries. The collector or replay budget covers these payloads even for models the process cache evicted, refused for its budget, could not re-verify or fork, or never saw (an unverified full load). A model held by both kinds of cache is counted in both, so the sum of the charges can exceed the memory used. Because the per-collector budget now also pays for each model, a larger model leaves room for fewer entries under the same default: an entry of the pool fixture charges 9,845,009 bytes, so 8 fit in 256 MiB easily, but a larger production model may keep fewer than 8 and cause more process-cache traffic (not measured; outputs are unaffected). The transient slot and the working buffers a policy grows while it plays remain outside these budgets. The slot holds at most one refused entry per collector or replay cache. An update with preparation workers uses no replay cache: it holds one policy per distinct opponent of the update, at most 32, under no byte budget. Process-cache entries keep pins, not file copies, and a revalidating hit streams every pinned file against its SHA-256. Pass the variables to one arm with `--arm-env` to force eviction; outputs must not change.

Outputs in `--out` (absent or empty):

- `bench.json` (`mtg-kernel-native-fixture-bench/v1`) is the manifest. It records:
  - fixture and config pins;
  - both binaries' paths and SHA-256;
  - the host, the build profile note, the policy and the plan;
  - the SHA-256 of the outputs.
- `samples.jsonl` holds one raw record per sample, failed ones included. The sample directories keep the stdout, stderr and diagnostics files.
- `comparison.json` holds each case's comparison. Its metrics give the per-arm median, range and spread, the candidate/baseline ratio, the per-block ratios and the verdict. It also includes the parity results, the counters and the cold-resume results.

### Windows

Windows has no `wait4`. The driver starts each sample suspended, puts it in a new job object and only then lets it run, so every process the run starts is in the job:

- `user_seconds` and `sys_seconds` are the job's total user and kernel time, over every process in it;
- `max_rss_mib` is the started process's own peak working set, the counterpart of the peak resident set. The native binary runs as one process. A wrapper that starts the real work as a child, such as a virtual environment's `python.exe`, would report only its own;
- `wall_seconds` comes from `time.perf_counter`, because `time.monotonic` ticks only every 15.6 ms there before Python 3.13;
- the sample also records `page_faults` (soft and hard together), `job_processes` (every process that ran in the job) and `peak_commit_mib` (the largest peak commit of any of them). Major page faults and context switches are not available there and are recorded as null.

A timeout ends the job's whole tree, as `killpg` does elsewhere, and closing the job ends anything the run left behind. Rust's `canonicalize` returns verbatim paths (`\\?\C:\...`) on Windows; the driver compares them in their ordinary form. Windows also refuses to rename a directory while a file in it is open, so moving a run tree out of the fixed path is retried for about 8 seconds, in case an on-access scanner briefly holds the files the run just wrote.

### Parity

Each case's first completed sample is the reference. Every later sample's run tree is compared with it file by file. Identical raw files are expected, because every sample writes to the same fixed path. A difference is accepted only in these cases:

- **timing**: a numeric field whose key ends in `_seconds`, `_nanos` or `_ns`, such as `update.json`'s `checkpoint_io_seconds`;
- **provenance**: `git_commit`, `tracked_tree_sha256`, `implementation_sha256` or `git_clean` (the build identity in `run.json` and the engine identity in `complete.json` and `completion.json`), and only between samples of different builds;
  this includes a whole top-level `engine` member (schema `mtg-kernel-engine-identity/v1`) that only one build's `complete.json` or `completion.json` carries, as when a build from before engine identities were recorded is compared with one from after; a differing `rules_version` stays a mismatch;
- **pin**: the `sha256` of a run file that itself differs only in accepted fields.

Any other difference is a mismatch and is listed, as is a missing or extra file. A mismatch also occurs when the per-iteration output identity or the checkpoint bytes differ. On a mismatch the driver exits 1. The checkpoints hold the full parameters and both Adam moments, and the trajectories hold the ordered decisions.

The cold-resume check covers a fresh-process continuation after the completion marker. It does not cover an interruption before the marker. That is the failpoint tests' job and the handoff regression's in #595 milestone 3.

### Verdict rule

For each metric, the verdict is one of these:

- **inconclusive**: there are fewer than two complete A-B-B-A blocks, or the candidate/baseline median ratio is within the larger arm's relative spread (max minus min, over the median), or the blocks disagree in direction;
- **improvement** or **regression**: otherwise.

Raw samples are always kept. Do not report the fastest sample.

To see the noise floor of a machine, run an A/A comparison: pass the same binary as both arms under two names. One such probe here, with one block and a build running alongside, showed a 12% "effect" between identical binaries. That is why one block is never conclusive. With three blocks on an idle 4-vCPU cloud guest, the wall-time spread was 15–29%.

`--keep-runs reference` prunes a nonreference run tree only after it passes parity.
Failed and mismatched runs keep their files for diagnosis.

## 4. Recompute and write the receipt

```bash
python3 tools/native_fixture_bench/bench.py compare --out /abs/results
python3 tools/native_fixture_bench/bench.py receipt --run aa=/abs/aa --run ab=/abs/results \
  --write docs/results/NAME.json
```

`compare` recomputes `comparison.json` from the retained samples, for example after a driver fix. It refuses when `samples.jsonl` no longer matches its pin in `bench.json`. The new comparison records the SHA-256 of the driver that computed it.

`receipt` writes one small file to commit, after checking each run's outputs against its manifest. It holds:

- the pins the runs share, once: fixture, configs, seed, generator commit, host and build profile;
- for each run, the command, both arms with their SHA-256 and run provenance, and the SHA-256 of the three raw outputs;
- every sample as one row, with `sample_columns` naming the fields;
- each case's verdict rows, with `verdict_columns` naming the fields;
- the state at each boundary, storage bytes by file kind, the cold-resume results and the counters.

Floats are rounded to six significant digits. The raw outputs keep full precision.

## Tests

```bash
python3 -m unittest discover -v -s tools/native_fixture_bench/tests -p 'test_*.py'
```

The tests use a fake run binary and need no Rust build. The generator's own Rust tests are in `native_expanded_training_run_v1::fixture_bench_v1`.
