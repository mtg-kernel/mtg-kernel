# Step E no-state-digest fork

Status is unsigned. The research lead must sign the pinned declaration and admit
placement before any strength games. Delay, arithmetic version, batch size,
reward and optimizer settings are common to both arms. The runnable collector
on this branch uses synchronous arithmetic v1, so the proposed comparison is
L0. A later nonzero-delay comparison needs the qualified delayed collector on
its delivered head and an explicit declaration for that configuration.

## Engineering comparison

Use a pinned release build of `native_expanded_training_run_v1` and
`no_state_digest_convert_v1` from the candidate head and a pinned trainer
built at `3cee6e662145116887d4fce23a52c20e927796c8`. Build on the native
toolchain in `rust-toolchain.toml`. Use the archived trained FlatV7 q3c/net-8
config and its unchanged input pins. Each timing arm uses the same first four
120-game batches, scratch output path, eligibility mask, actor/preparer counts
and arithmetic. Run the following under a host-slot claim with the matching
guest affinity:

```sh
python3 python/tools/no_state_digest_scratch_v1.py bench \
  --config "$ARCHIVED_CONFIG" --config-sha256 "$ARCHIVED_CONFIG_SHA256" \
  --converter "$CONVERTER" --trainer "$TRAINER" --scratch "$FRESH_SCRATCH" \
  --engine-head "$CANDIDATE_HEAD" --engine-tree-sha256 "$CANDIDATE_TREE_SHA256" \
  --legacy-trainer "$RELEASE_TRAINER" --legacy-sha256 "$RELEASE_TRAINER_SHA256" \
  --legacy-tree-sha256 "$RELEASE_TREE_SHA256" \
  --cpus "$GUARDED_CPU_LIST" --updates 4 --record-format v1
```

Run a second ABBA in fresh scratch with `--record-format auto`. The v1
comparison holds the checkpoint codec fixed. Auto measures the deployed
writer policy, which selects a container for eligible unconverted
checkpoints and JSON for converted checkpoints. Both comparisons keep the
same trajectory encoding and zstd envelope. Report process CPU divided by
committed games, verified games/hour, per-update collection initialization wall,
and bytes of trajectories and checkpoints. Conversion timing is one-time
setup and is recorded separately. The arms can play different actions, so
neither comparison alone identifies a per-decision tensorizer effect.
Each bracket verifies the candidate control against the release binary at
identical artifact paths and codec. The checkpoint bytes bind parameters and
both Adam moments. Both engines must also match before/after train-state hashes,
canonical trajectories, commands and retry ledgers. Timings and source-build
metadata are measured separately.

## Proposed equal-games declaration

Use 16 independent matched seed pairs, B120, 16 updates and 1,920
committed games per seed and arm. Both arms start from the same trained q3c
parent and keep the same fixed-opponent lineage and slot schedule. The
treatment converts the learner and every fixed opponent with the versioned
converter. Keep the seed namespace separate from the delay ladder and all prior
training. Derive seed roots from the first eight little-endian bytes of
SHA-256 of `q3c-step-e-nsd-v1/train/<0..15>` shifted right one bit. Derive
each scheduled seed the same way from the namespace, root, zero-based update
and zero-based slot separated by slashes.
Freeze and hash all scheduled games and the matching seed map before training.
Use the same record format in both arms.

For each seed, prepare the two native configs from the frozen schedule template
and write the original and converted source pins. The preparation command runs
conversion and native config validation. The resulting configs are the inputs to
the existing guarded native trainer.

```sh
python3 python/tools/no_state_digest_scratch_v1.py prepare \
  --config "$FROZEN_TEMPLATE" --config-sha256 "$FROZEN_TEMPLATE_SHA256" \
  --converter "$CONVERTER" --trainer "$TRAINER" --scratch "$FRESH_PAIR" \
  --seed-index "$SEED_INDEX" --updates 16 --record-format v1
```

At the frozen endpoint, read each arm against one common frozen independent
reference on the same game-one cases from all 81 ordered Pauper deck strata.
Use 100 reciprocal deal pairs per stratum, with scoring from each arm's
physical seat. Freeze explicit cases and their seed, deck, seat and starter
assignments before training. Use the existing guarded explicit-case panel
runner, `python/tools/nine_deck_public_panel_v1.py`, with each committed
endpoint source as `--candidate`. Require the verified endpoint checkpoint,
reference and evaluator pins and every planned case once per arm.

Score natural win/draw/loss as 1/0.5/0. Use paired case differences. Fill
known non-natural or incomplete cases adversely as 0 for the converted arm and
1 for control, and report the reverse fill as sensitivity. A wrong pin, changed
seed, duplicate case or missing endpoint invalidates the decision. Give each
stratum and each training seed equal weight. At all 16 complete seed pairs,
compute the mean paired difference and its one-sided 97.5% Student t lower
bound. The proposed pass criterion is a lower bound of at least -0.010
terminal score at 1,920 games. The lead must confirm the margin, horizon,
panel, seed list and budget at signature. There is no interim efficacy look
or seed replacement. The short horizon measures near-term strength after
conversion and supports no long-horizon training claim.

Complete at signing in the durable declaration: delivered git head, toolchain
and binary hash pins for the trainer, converter and evaluator, parent and fixed
opponent pins, verified conversion receipts, full training schedule and per-seed
panel case pins, admission receipt, budget and lead signature. A pass makes an
explicit fork eligible for consideration.

## Resident interfaces

An actor or transport needs the effective feature contract digest, encoding
digest and pinned conversion record alongside the installed behavior identity
and source for each physical seat. Keep the checked conversion import, original
checkpoint and compact conversion artifact in source dependency resolution.
Bind state version, scheduled slot, seed and retry to the behavior handles.

The learner needs the same contract record and ordered per-seat trajectory
provenance. It must reject nonzero or negative-zero digest inputs, parameters
and both Adam moments, and carry the full optimizer state and conversion pin at
resume. Binary records must reconstruct the canonical contract member and
existing unconverted bytes. Keep action digests, checkpoint and trajectory
hashes, source pin checks and recovery validation. Mixed-contract collection
needs its own specification. The guarded public evaluator can load the two
endpoint contracts independently.

FlatV7 and FlatV8 conversions derive their digests from the installed transfer
identity. A prior conversion stamped with the import's FlatV4 digest under a
FlatV7 or FlatV8 policy is refused. Reconvert from the original verified source
to start a new run. Existing FlatV4 conversions retain their original identity.
