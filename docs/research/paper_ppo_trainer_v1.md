# One synchronized PPO update for RL 06

The [Python trainer](../../python/tools/paper_ppo_v1/trainer.py) runs one
registered block with a private [native collector](../../mtg-kernel/src/native_expanded_training_run_v1/paper_ppo_v1.rs).
The [study](paper_paired_ppo_design_v1.md) remains a rerun under declared settings.
A study launch, hardware allocation and spending require separate decisions.

## What changes at game 1,025

Only the input to the next policy call changes. The learner, previous
opponent, fixed g115 and vocabularies stay frozen for **all 1,620 games**.
The ordinary training interface retains its 1,024-game limit. The separate
`--paper-ppo-v1` mode accepts one seed and block from the registered plan.
It reconstructs the two seats of every deal and checks the Python
[schedule](paper_ppo_episodes_v1.md) digest before opening any game.
The digest covers the episode ID, seed, starter, learner seat, ordered
deck labels, opponent role and both combat settings. A separate hash
binds the actual card IDs and counts for the nine 60/15 registrations.

The width (1 through 256 active games) limits concurrent collection.
Each round issues at most one prompt per live game in schedule order.
The parent groups scores by policy, scatters them into the original row
order and echoes the digest of the exact header and tensor bytes.
Rust samples from the complete legal menu with the legacy categorical
sampler and a stream per physical seat. The next packet returns the
selected indices, including the last choices of games that just ended.
The transcript digest covers every batch, reply and terminal frame.

Each receipt includes the opening observed before the first advance, the
number of prompts and physical decisions by seat, and the reward from
the learner's perspective. Python reconstructs both sorted decks and both
initial shuffles independently. An incorrect opening, stale reply, failed
game, cap, wrong actor, invalid reference or partial group stops the block.
There are no replacement deals. Development uses two independent 972-game
halves with neither targets nor training.

After the last natural ending Rust orders the designated learner's decisions
by game and then by physical decision. It computes GAE separately within
games and normalizes the advantages once across the block. Python keeps the
selected substeps together, sums their log probabilities, and uses the
first value of each decision. Net-8 and the reference opponents return raw
finite values that may fall outside [−1, 1]. Only the entity model bounds
its value with tanh. A current-policy opponent contributes no training
rows. The policy loss uses the floating softmax of the issued
logits, an approximation to the native quantized sampler. Both passes use
the [registered settings](paper_paired_ppo_settings_v1.md). Each pass
keeps its own final minibatch. The two arms share shuffle keys, with
identical orders only when the decision counts agree.

## Reproducing the engineering checks

Use the default Pauper v34 build and a checkout with the declared Python
dependencies. From the repository root the affected commands are

```sh
cargo test --release --locked -j 1 -p mtg-kernel --lib native_expanded_training_run_v1::paper_ppo_v1
cargo test --release --locked -j 1 -p mtg-kernel --lib xmage_
cargo build --release --locked -j 1 --bin native_expanded_training_run_v1
MTG_KERNEL_PAPER_TRAINER_BIN="$PWD/target/release/native_expanded_training_run_v1" \
  python -B -m unittest discover -s python/tests -p 'test_paper*ppo*v1.py'
```

The environment variable points to the built binary (include `.exe` on
Windows). With it [the packet check](../../python/tests/test_paper_ppo_collector_v1.py)
uses `--check-paper-ppo-v1` to compare two initial batches byte for byte
on each architecture. It supplies no scores and selects no actions.
Without the binary, that check skips. The [CPU tests](../../python/tests/test_paper_ppo_trainer_v1.py)
use invented tensors, public graph fixtures and a synthetic stream.
They compare uninterrupted and restored second updates for both arms,
including vocabulary growth and a 65-decision tail. A 1,620-entry
synthetic stream tests publication and replay with the net-8 optimizer.
No synthetic result measures gameplay, speed or GPU reproducibility.

## Integration with a supervised run

For a bounded qualification or separately authorized study use the
[supervisor](paper_ppo_supervisor_v1.md). The following library interface
expects its caller to own the resource limits, accounting and replay.

Use `python` and `python/tools` on the Python import path. Import `Run`
and `checked_start` from `paper_ppo_v1.trainer` and `Pin` from
`paper_ppo_v1.store`. The trusted caller owns a single exclusive process,
the authenticated manifest, resource guards, serial run order, attempt
ledger, wall clock and stop decisions. In particular, it must terminate
the process group on timeout. The pipe has no independent watchdog.

1. Run `checked_start(arm, seed, device)` for the entire planned roster
   before exposure. Pass the resulting rows to
   `paper_paired_ppo_v1.starting_parameters`. Pin these rows in the
   manifest. A separate CPU process reproduces the fresh parameter bytes.
   The learner checks the actual bytes again on load. Use `cpu` or an
   explicit CUDA ordinal. Match the software build across both arms.
2. Construct `Run(Pin(binary_path, binary_sha256), manifest_sha256, start,
   width, device, tensor_bytes)`. The last argument caps retained raw
   learner tensors. Allow additional room for Python objects, full model
   states, activations and optimizer scratch. The child accepts at most
   16 MiB per reply and 128 MiB each for headers and batch payloads.
3. Call `run.block(b, current=current, previous=previous, g115=path,
   output=endpoint)` with a private, unique destination and the
   [rebound reference checkpoint](paper_ppo_bindings_v1.md).
   `current` and `previous` are pinned publications for blocks b−1 and
   max(0, b−2). Zero is represented by `None`. The predecessor link must
   agree with the current publication. Every fixed opponent is verified
   against its registered file hash before loading. Add measured
   `elapsed_ms` to the returned publication after the durable write.
4. To verify the same block, pass the same predecessors with `output=None`
   and `replay=Pin(endpoint, checkpoint)`. This compares the full transcript,
   receipts, counters, parameters, moments and generator state without
   writing a second result. It fails on drift. The supervisor charges replay
   separately. A failed call leaves the prior endpoint as the restart point.
5. Only when the study permits panel evaluation, call
   `run.development(block, endpoint_pin, name, checkpoint_path,
   opponent_sha256, seat)` for each seat. The configuration hash is the
   caller's pin for that opponent's settings. Preserve both receipts.
   Feed the concatenated `games` records to the existing six-panel analysis
   after the final costs and all exports have been frozen.

The [store](../../python/tools/paper_ppo_v1/store.py) writes one private
file per endpoint. It synchronizes a same-directory temporary file and
links it under its final name without replacing a file. It syncs the
directory on POSIX. A lost acknowledgement permits an identical retry.
Use qualified storage with durable hard links and directory flushes for
a run. The Windows tests establish application-level interruption
handling only. The whole-file digest must come from the trusted ledger.
Seeds, opening hashes and receipts are private and never go to a policy.

## Historical compatibility and limitations

The port uses [the historical fork](https://github.com/WillWroble/mtg-kernel/tree/440881b7cae58c325ade56a5b772ef0b5166ec34)
and [MageZero](https://github.com/WillWroble/MageZero/tree/ee6876b0ecf6c48fc0eb9dd96b140430613c840d/src/magezero)
under the [Kernel](../../LICENSE.txt) and [MageZero](../licenses/magezero.txt)
MIT notices. It uses the two original model families through a synchronous
Python owner, without a remote optimizer service or a node cache.

* Net-8 uses the seeded V4 initializer in place of the historical fixed
  source. The scorer bias remains anchored. The checkpoint holds the
  parameter array and both dense Adam moment arrays with their true
  minibatch counter.
* Entities uses the 128-wide, two-pass, top-down NetGraph with two global
  layers and player-relative value. It seeds the model and per-ID embedding
  rows from the training seed. The decision marker exists from the start.
  Other rows enter after more than ten learner states, after collection.
  Adam retains existing moments and starts added rows at zero. Dropout
  draws from the learner device during optimization. Restore the default
  generators only after loading models and growing vocabularies.
* Each seat uses its own combat style. Both arms use name-level hand
  knowledge. The [graph encoder](../../mtg-kernel/src/xmage_graph_v1.rs)
  excludes hidden cards before building shared nodes, preserves historical
  stack occurrences and uses arena IDs as internal keys. The private
  native packet can list revealed cards in arena order. Before scoring,
  counting vocabulary rows or drawing dropout masks, the
  [consumer](../../python/tools/paper_ppo_v1/revealed.py) sorts those
  siblings by their public name feature and renumbers the graph. It
  remaps node references without changing action order or Boolean columns.
  The encoder uses Kernel substitutes for
  some rules text. A shared mana node can give identical logits to different
  costs, including which creature Saruli Caretaker taps. The legal indices,
  their individual probability mass and the selected cost stay distinct.

The selected device, full native trajectories, effective reference
policies, peak memory, timing, storage durability and exact replay on that
device still need qualification before any research result. GPU reductions
with repeated indices deserve particular attention. Neither the historical
run's timing nor its score transfers to this implementation.
