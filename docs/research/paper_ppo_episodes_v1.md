# Translating the paired PPO schedule into episodes

[RL 06 rerun](paper_paired_ppo_design_v1.md) · [settings](paper_paired_ppo_settings_v1.md) · [opponent files](paper_ppo_bindings_v1.md)

The [offline adapter](../../python/tools/paper_ppo_episodes_v1.py) expands the
approved schedule into native input fragments. The [synchronized trainer](paper_ppo_trainer_v1.md)
reconstructs the schedule in Rust and binds both policies to their seats.
The supervisor supplies output paths, worker allocation and qualified
memory limits. Run the [five checks](../../python/tests/test_paper_ppo_episodes_v1.py)
from the repository root with
`python -B -m unittest discover -s python/tests -p test_paper_ppo_episodes_v1.py`.
The tests use dummy sources and public registrations. They run no games.

## What goes into one update

Create `Episodes()` once. Give `training(arm, training_seed, block, sources, g115)`
the trusted collector's sources keyed by training seed, arm and completed block.
Zero is the fresh learner. Block b starts from endpoint b − 1. The previous
opponent is the **start** of block b − 1, so blocks one and two both use
the fresh learner for that role. See the [driver's source rotation](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L248-L288).
Keep the single iteration intact. Each training unit becomes two adjacent
episodes with the same deal seed and starter. The learner plays P0 then P1.
Both registrations and selected lists follow physical seat order.

| Opponent | Games per block | Entity arm, P0 learner | Entity arm, P1 learner |
| --- | ---: | --- | --- |
| Current | 486 | Both XMage | Both XMage |
| Previous | 810 | Both XMage | Both XMage |
| g115 | 324 | XMage, legacy | Legacy, XMage |

Net-8 omits the [combat option](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L96-L115)
for every game. The entity arm uses mixed combat against every released
opponent. This follows the [per-player correction](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md#L29-L35).
The earlier setting could hide pending blocks from net-8.
The [historical training template](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/nine_deck_baseline_v1.py#L169-L175)
allowed [replacement games on different seeds](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L4424-L4441).
Here both collection modes use zero tolerance. A non-natural ending stops
the study. The original command and actual retry history remain unknown.

Call `development(arm, name, opponent, seat)` separately for each physical
learner seat, 972 games each. Against Basilisk 2 the two halves reconstruct
the [published schedule digest for the openings](paper_paired_ppo_settings_v1.md#check-the-actual-openings)
before play. A mirror has identical physical cards in each half, so retain the
actual policy assignment separately. The adapter checks the declared release
checkpoint hash. Only a trusted runner can authenticate the files, the
effective policy, the measured opening and the actor of each action.

## Historical constraints and qualification

* **One synchronized collection.** The [ordinary trainer](https://github.com/mtg-kernel/mtg-kernel/blob/6e9a455e3ec01c2c2b71cfb68723da51e46439cd/mtg-kernel/src/native_expanded_training_run_v1.rs#L976-L984)
  caps an iteration at 1,024 games. Its [episode type](https://github.com/mtg-kernel/mtg-kernel/blob/6e9a455e3ec01c2c2b71cfb68723da51e46439cd/mtg-kernel/src/expanded_deck_training_v1.rs#L1693-L1752)
  lacks the historical combat field. Splitting into two updates changes
  learner weights between games. The [fork limit](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L95-L97)
  is 2,048. Its [remote net-8 path](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L6609-L6619)
  and [entity path](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L6823-L6838)
  both bypass the [older CPU preparation limit](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/ordered_update_preparation.rs#L164-L174).
  The paper collector handles the whole schedule in one invocation.
  It still needs end-to-end qualification on the selected build.
* **Effective settings.** The [comparison script](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/scripts/experiments/entities_compare_v1.sh#L345-L362)
  defaults to A48. The full-block branch specifies a 16,384 MiB trajectory
  batch bound. Net-8 needs the matched PPO option for the same full
  block and previous opponent. Both [servers default to one epoch](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/scripts/experiments/entities_compare_v1.sh#L465-L485).
  Verify g115, two passes, 64 decisions per minibatch, clip 0.2 and
  the declared initialization and sampling seeds in the actual run.
* **Net-8 restart.** The [Rust state](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/net8_remote_v1.rs#L190-L246)
  increments its step once per collection update. The [server](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_gpu_v1/server.py#L353-L363)
  needs the true minibatch Adam count. It [writes a separate mapping](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_gpu_v1/server.py#L443-L457)
  keyed by the parameter bytes. Preserve that entry with the matching
  weights and both moments through publication and recovery.
* **Entity restart.** The [container](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/gpu_server.py#L94-L151)
  saves Adam, the step and [model state with vocabulary counts](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/entity_net.py#L225-L238).
  Loading constructs a [model with seed zero](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/entity_net.py#L146-L155).
  [Leaf dropout](https://github.com/WillWroble/MageZero/blob/ee6876b0ecf6c48fc0eb9dd96b140430613c840d/src/magezero/model.py#L338-L339)
  draws from the device generator. Its state is absent from that container.
  Loading another entity model in the same process can also reseed the
  generator during an uninterrupted run. The servers derive minibatch order
  from different stored counters
  ([entity](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/gpu_server.py#L322-L340),
  [net-8](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_gpu_v1/server.py#L410-L423)).
  Neither historical shuffle uses the training seed. The net-8 server
  uses the block counter, the entity server its optimizer step. The owner
  selected [per-pair optimizer seeds](paper_paired_ppo_settings_v1.md#check-optimizer-randomness)
  in place of both historical rules. Compare the next complete update
  across an uninterrupted and a restored run, including the permutations,
  model parameters, moments and dropout state, before relying on it.

## Check the loaded learner

Call `initial_parameters_sha256(model)` in the
[recovery helpers](../../python/tools/paper_ppo_recovery_v1.py) before
any update. Pass the loaded net-8 or the entity network itself. The
entity model also has a net-8 shell, which does not represent its learned
parameters. The hash covers the concatenated contiguous little-endian
float32 values in parameter registration order. File names, metadata,
optimizer state and vocabulary still need separate authentication.

The historical [fixed net-8 initializer](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/native_policy_value_net_v1.rs#L672-L702)
repeats [tables of 31 and 64 words](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/native_policy_value_net_v1.rs#L2684-L2802)
from the start of each matrix and bias respectively, with a zero padding
row for the card embedding. Reconstructing the 33 arrays in
[payload order](../../python/mtg_kernel_rl/common_model_snapshot_v1.py#L135-L169)
gave SHA-256 `1f3db2782b8e76405a929f5b3974011c2bddbf9d3aee3b2ea4fa99a6cf5264c1`
over 4,923,976 bytes. This identifies the fixed Rust weights.

The [Python fixed initializer](../../python/mtg_kernel_rl/model.py#L220-L229)
uses `torch.linspace` for biases. It reproduced the Rust bytes on Windows.
An [Ubuntu run](https://github.com/mtg-kernel/mtg-kernel/actions/runs/49413635275/job/152111327795)
gave `19490c30801ec090f575d17209d0ccb7ff10f1a88c8632b37b2214f8cf462304`.
The [regression](../../python/tests/test_paper_ppo_recovery_v1.py)
reconstructs both payloads by changing only the 14 hidden bias vectors.
Rounding the product to float32 before adding the endpoint reproduces the
Rust digest. Rounding once after the addition changes 28 of 64 entries in
each vector and reproduces the Ubuntu digest. Both are fixed starts.
The export checker rejects either digest even for a single learner.

The [trainer-seeded initializer](../../python/mtg_kernel_rl/phase1_fresh_initialization_v1.py#L392-L458)
is the selected net-8 start for the rerun. It uses Xavier weights and random
biases. On Python 3.14.3 with CPU PyTorch 2.13 the base-seed-zero control
gave `79f715b11ccce80ac66cc832bfdc0c963a8a20f27f7b492fdfbb433c008a90a5`
twice, despite having the same seed fields as the fixed fixture.

In a separate CPU process with the pinned runtime and source checkout,
call `reproduce_seeded_net8(training_seed, request, manifest, payload)`
with the trusted request and the two original byte strings. It regenerates
the V4 manifest and weights, requires exact equality and returns the raw
parameter digest. Compare it to the [first net-8 training request](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_gpu_v1/server.py#L335-L355)
after load. For entities, construct the seeded model again in isolation
and compare the ordered parameter digest with that of the actual loaded
learner before vocabulary growth. Preserve the same net-8 shell within a
pair. Qualify both loaders and check the vocabularies separately.

In the [entity constructor](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/entity_net.py#L146-L167),
pass the scheduled seed to the network and use
`build_model(**entity_architecture(training_seed, ARCH))` before growing
the initial vocabulary. The helper copies the options so another learner's
settings cannot change. The pair seed replaces the old feature seed of
zero. Retain the effective architecture in the [saved container](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/entity_net.py#L225-L239).
Call `check_entity_start(training_seed, learner)` on the fresh wrapper,
and separately after loading it for first use. This checks the first row
against its per-ID Philox draw and returns the embedding seed and complete
network parameter digest. Changing only the architecture metadata after
the constructor has inserted that row fails the check.

The offline function `paper_paired_ppo_v1.starting_parameters(rows)`
accepts one row per learner with `training_seed`, `arm`, `initialization_seed`,
`regenerated_parameters_sha256` and `initial_parameters_sha256`. Entity
rows must additionally supply `entity_embedding_seed`. It returns
identities in the prescribed serial order.
The [export rules](paper_paired_ppo_settings_v1.md#check-the-starting-weights)
apply the same check before computing scores.

## Keep the two counters separate

Both native checkpoints advance once per synchronized block. This includes
the entity [checkpoint and update record](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/x_learner_v1.rs#L507-L537),
whose field is also called `adam_step`. For the declared PPO recipe the
server advances by **2 × ceil(physical decisions / 64)**. Each epoch ends its
own partial minibatch. For example, 65 decisions give four Adam steps even
when the first decision has three rows. The [net-8 request](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/net8_remote_v1.rs#L195-L224)
marks groups with a boolean. The [entity request](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/x_learner_v1.rs#L461-L495)
uses numeric flags. Both send one row per substep.

The [in-process helpers](../../python/tools/paper_ppo_recovery_v1.py) are for
a trusted caller with exclusive access during an update. Start the cumulative
optimizer count at zero. After each update, bind the returned metadata into
the same verified publication as the native checkpoint. Retain its integrity
digest outside the metadata. Never infer a missing count from the block.

Pass the effective server settings to the helpers as
`recipe={"epochs": EPOCHS, "minibatch": MINIBATCH, "ppo_clip": PPO_CLIP}`.
Use the parsed settings from the actual server configuration. Both the saved
and the incoming values must match the declared two passes, 64 decisions
and clip 0.2. The step count alone cannot distinguish that recipe from one
pass of 32 decisions on a block of 128.

* For net-8 call `net8_progress` with the request header, exact output bytes,
  parameter count, server mapping and previous optimizer count. At restart
  reconstruct the three contiguous little-endian f32 arrays in native order
  from the checkpoint. Use `net8_steps` with the restored block counter to
  recover the one mapping entry. It checks both moments as well as parameters.
  Rebuild the `--adam-steps` file **before** starting the server. It reads
  the file [once at startup](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_gpu_v1/server.py#L597-L605).
  Preserve the native layout, bias anchor and block counter separately.
* For entities use the actual default CPU generator and, on CUDA, the
  learner's default CUDA generator (`torch.cuda.default_generators[ordinal]`).
  Supply `learner_device` from an actual learner parameter on capture and
  restore. A CUDA learner requires the matching explicit device ordinal.
  The caller must exclude other users of the process generators, including
  [initialization outside the model lock](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/gpu_server.py#L365-L379).
  Finish loading models, collecting behavior probabilities and growing the
  vocabulary first. Enter `paired_entity_stream(training_seed, block, saved,
  container, held_step, **runtime)` around the PPO steps. The runtime supplies
  `recipe`, `learner_device`, `cpu` and, for CUDA, `cuda`. At block one use
  `saved=None`, a verified fresh container and step zero. Later calls restore
  the previous publication and check its stream, container, seed, block and
  loaded step. Keep the context's return value as `stream`. Capture
  `entity_progress` with the new reply, container and incoming optimizer step
  inside the context. On exit each generator returns to its state at entry.
  On failure discard the partial learner and return to the last durable state.

## Record the optimizer steps

Both servers take `minibatches(training_seed, block, header, recipe=recipe)`
in order. Each list contains indices of whole decisions, including the last
partial minibatch of each epoch. Retain each list actually passed to the
optimizer as it runs. Call `bind_optimizer(training_seed, block, header,
consumed, progress, stream=stream)` before committing, with the lists and
the output of `net8_progress` or `entity_progress`. For net-8 use
`stream=None`. The helper regenerates each order on a local CPU generator.
An extra, missing, reordered or split batch fails the check. Include this
work in the update clock.

Save the returned object with the private native checkpoint. Export only
its `optimizer` field on each publication in the six panels. It records
the decision count, cumulative Adam step, two shuffle seeds and SHA-256 of
the concatenated decision indices as unsigned 64-bit little-endian integers.
Entities also record the dropout seed and hashes of the incoming and
outgoing generator states. Hash compact sorted JSON mapping device names
to lowercase hexadecimal bytes. The reader checks paired orders at equal
decision counts, the seed schedule, the cumulative count and stream
continuity. The trusted server must supply the actual indices and device
states. Authenticate the publication as a whole before recovery.

The [tests](../../python/tests/test_paper_ppo_recovery_v1.py) check the two
wire layouts, stale counters, parameter and moment changes, alternate PPO
settings, missing or mismatched devices, interruptions and the next CPU
dropout mask. The second stream uses a CPU test double.
The helpers never open or deserialize a checkpoint. These checks cannot
establish GPU determinism, atomic publication or a real optimizer replay.
The [in-process trainer](paper_ppo_trainer_v1.md) integrates these helpers,
including the default learner-device generator used for leaf dropout.
Compare the full GPU update including reductions with repeated indices.

The proposed rerun still needs a qualified trainer and replay. No spending
or launch is authorized.
