# Where the native fixture spent its time

The largest timed region on the [November CPU control](results/t1_native_fixture_desktop_dj1c40r_20261114.md)
was collection. It took **48.91%** of process wall time for the fresh learner.
That includes initialization, gameplay, policy input construction, scoring
and collection output. It gives no isolated estimate of encoder overhead.

## Historical control

Use the [committed receipt](results/t1_native_fixture_desktop_dj1c40r_20261114.json)
and the [reader](../python/tools/paper_fixture_accounting_v1.py) from the same checkout.

```sh
python -I -B python/tools/paper_fixture_accounting_v1.py
```

The input SHA-256 is
`43535c4959dbdbbf9330239bbcfb4f72f304ddfe9cf51933ffabec162b9f579c`.
Python 3.13.14 and 3.14.3 gave the same compact JSON, SHA-256
`2d46e899f8b5d605c8f6d5f4039d1811bf6c2d78db6ecb33ab5ab43a37125023`
before the line ending. Other platforms may round the last digit differently.

Take arm A of run `ab`, binary SHA-256
`a10ac747b715709555319eb50d281294514fbef7359864fb139a912e722b72bf`
at [7e51023b3](https://github.com/mtg-kernel/mtg-kernel/commit/7e51023b3d25e96ade4f993add02d8f688aad653).
The older candidate changed several production paths. Its timings cannot
estimate the effect of copying an observation. The generator, optimizer,
configuration, checkpoint boundaries and raw file hashes are pinned in the
receipt. The control used one collection worker and one preparation worker
on an i7-13700K, Affinity and Terror, seed 2026091601 and synthetic net-8.
Each case has six timed processes in three A-B-B-A blocks. Each process
finished two recoverable updates. Exclude warm-ups, diagnostics runs and
cold resumes. The warm case starts from Adam step 2 and reaches step 4.
Fresh and the two-member opponent pool start at step 0 and reach step 2.

| Case | Total wall (s) | Median (s) | Observed range (s) | Median updates/h |
| --- | ---: | ---: | ---: | ---: |
| Fresh | 9.62740 | 1.60823 | 1.57231–1.62164 | 4,477 |
| Warm | 10.08382 | 1.67975 | 1.67060–1.69137 | 4,286 |
| Pool of two | 12.24669 | 2.03562 | 2.00340–2.08389 | 3,537 |

For each share, divide the sum of that phase's seconds by the sum of the
same processes' wall seconds. Rounding can move a column total slightly away
from 100%. The ranges describe these six measurements only. These short runs
cannot establish a sustainable production rate.

| Share of wall (%) | Fresh | Warm | Pool of two |
| --- | ---: | ---: | ---: |
| Collection, all work | 48.91 | 47.73 | 44.77 |
| Update input read | 6.45 | 6.78 | 6.24 |
| Behavior replay | 5.26 | 5.30 | 12.12 |
| Learner update | 4.71 | 5.72 | 3.63 |
| Checkpoint I/O including readback | 14.31 | 13.39 | 11.01 |
| Collection and update validation | 9.55 | 9.44 | 7.66 |
| Other update, iteration and process work | 10.82 | 11.64 | 14.56 |

## How the clocks fit together

* The process wall spans startup through exit. Subtract each
  [scheduler iteration](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/native_expanded_training_run_v1.rs#L1976-L2252)
  once. Its collection, update and validation intervals are separate.
* The [collection clock](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/expanded_deck_training_v1.rs#L4200-L4251)
  includes initialization. Subtract that prefix from collection elapsed
  and retain the difference between elapsed and scheduler collection time.
  The three pieces together give the first row of the table.
* [Input read and replay](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/expanded_deck_training_v1.rs#L4997-L5133),
  [learner work](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/expanded_deck_training_v1.rs#L5267-L5682)
  and [checkpoint work](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/expanded_deck_training_v1.rs#L5760-L6014)
  are sequential inside update execution. Receipt publication follows the
  last inner timer. Keep all remaining update time together. Preserve
  iteration and process remainders separately in the JSON.
* Compact receipts use six significant digits. The inner sum may exceed the
  rounded update receipt by at most 0.0011%. Any negative reported remainder
  fails. No preparation, GPU or worker CPU counters are added to wall time.
* The [collector](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/expanded_deck_training_v1.rs#L2681-L2707)
  supplies one decision at a time to the
  [scalar CPU path](https://github.com/mtg-kernel/mtg-kernel/blob/7e51023b3d25e96ade4f993add02d8f688aad653/mtg-kernel/src/sideboard_play_policy_v1.rs#L3152-L3167).
  A cache hit can skip a forward. These records contain no GPU batch
  occupancy or measured split of encoding and inference. The historical
  compact rows also lack verified per-sample learner and game rates.

## Applying this to the FlatV4 comparison

For [#1230](https://github.com/mtg-kernel/mtg-kernel/issues/1230), use a
verified two-update receipt from the [same-binary driver](../tools/native_fixture_bench/README.md#optional-flatv4-transport-diagnostic-1230).
Use the run label given to its receipt command. The historical timing run
set `--no-cache-diagnostics`. Use that setting on both arms for a similar
control. The JSON output reports `cache_diagnostics` even if the receipt
stores the setting in the shared policy. When enabled, diagnostics add work
to the timed path. Keep any such comparison separate.

```sh
python -I -B python/tools/paper_fixture_accounting_v1.py --receipt path/to/receipt.json --run matched
```

The reader partitions both arms independently. It checks complete timed
blocks, matching binary and arm settings, and the per-process FlatV4
witness. The count includes both seats and cache hits. Per-second learner
rates cover the learner only and appear only with a value in every timed
row. Use the driver's verified raw outputs, parity report, ordering,
checkpoint pins, separate cold continuation and spread verdict for the
decision. This reader trusts the supplied receipt and cannot authenticate
a reconstructed one. It never adds prefix time to the resumed process.

The candidate adds one in-memory JSON encode and decode per filled decision.
The [hook](https://github.com/mtg-kernel/mtg-kernel/blob/5eee10893f9430dd69727151088834546177d6be/mtg-kernel/src/sideboard_play_policy_v1.rs#L3268-L3286)
runs after tensorization. The difference measures this extra operation in
context. It excludes process transport, queueing and any change of model.
Retain direct scoring if parity fails or wall time is inconclusive. The
historical numbers above contain no measurements of this comparison.
