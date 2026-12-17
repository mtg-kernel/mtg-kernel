# RL 06 settings and unresolved inputs

[Adopted design](paper_paired_ppo_design_v1.md) · [source and model inventory](https://github.com/mtg-kernel/mtg-kernel/issues/1235)

The original command lines, run manifests, starting learners, exact rebound
models and episode records are missing. Values below separate observations in
the published code from choices for the **rerun under declared settings**.
Freeze the remaining gaps before training. Recover the original records
before calling anything an exact replication.

| Setting | Proposed value and scope | Basis |
| --- | --- | --- |
| Engine and launcher | Use one reviewed, qualified implementation for both arms. Reconcile it against fork 440881b7c, including both two-pass servers, before freezing executable and source hashes. | [Comparison driver](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L118-L158). The older encoder revision alone lacks two-pass net-8. |
| Pool | The [registered nine lists](sideboard_plan_inputs_2026-09/registered_nine_75s.json), preboard only. Every main matches the runtime 60. Keep the 15 sideboard cards as metadata. | [Registration checks](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/nine_deck_baseline_v1.py#L103-L135). The offline plan checks the registry, pool and registration hashes. |
| Opening and priority | Both arms use the ordinary opening, no London, the unmodified priority filter, automatic payment and the same player-only visibility rules. Leave optional flags absent. | [Scheduled episodes](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/nine_deck_baseline_v1.py#L138-L161) omit those flags. These are declared choices pending the actual run records. |
| Architecture | Historical entity port with MageZero ee6876b, 128 channels, 4 heads, feedforward 256, 2 passes and 2 global layers versus historical net-8. No canonical direct-graph substitution. | [Earlier entity definition](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/entity_net.py#L41-L51). |
| Representation and regularization | Combat follows each seat's own family. Entity training uses leaf dropout 0.1, no ordinary dropout. Net-8 has no leaf dropout. No dropout during scoring. Grow the entity vocabulary only from training states, count above ten, omit PlayerA and PlayerB. Save ordered rows and counts at publication. | [Per-seat combat](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L96-L108) and the earlier entity definition. This contrast includes regularization. |
| Optimization | Both arms start fresh. One synchronized 1,620-game collection per block, two PPO passes, 64 whole decisions per minibatch, clip 0.2, Adam at 0.0001, GAE with gamma 1 and lambda 0.9, value weight 0.5, entropy weight 0. | [Matched report](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md#L55-L64). Require effective settings in both server receipts. |
| Training opponents | Per ordered matchup, repeat numbers 0–2 current, 3–7 previous, 8–9 g115. Previous means the start of the last block. Use the fresh learner in blocks 1 and 2, then the published endpoint of block b − 2. | [Update order](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L248-L288) with the previous-block option on. |
| Randomness | Use the proposed training seed for fresh initialization and optimization. Derive unit order and deal seeds as in the offline plan. Use the scheduled episode seed with the same qualified engine's native per-seat sampling streams. Preserve RNG and minibatch order on restore. No search or exploration override during evaluation. | Proposed. These are fresh 53-bit seeds. The [historical schedule](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/nine_deck_baseline_v1.py#L62-L90) used another derivation. |
| Fixed opponents | g115, Basilisk 1 and Basilisk 2 from the release digests in the plan. Freeze each input, the checked [rebinding procedure](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/rebind_card_db_v1.py#L39-L71), its actual output and the policy configuration before use. No A48 substitution. | Release hashes verified in RL 06. The historical post-rebinding digests remain unknown. |
| Endings | Learner perspective at natural terminal. Stop on a failed, capped or unsupported episode. Caps of 100,000 physical decisions and 200,000 policy steps. Set no additional turn limit. Any unexpected engine turn cap also stops the study. Exclude no completed pair after results. | [Panel contract](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/nine_deck_baseline_v1.py#L231-L263). |

Before exposure, name the operator and device, reserve a comparable allocation,
and freeze the launcher, effective hyperparameters, optimizer initializers,
sampling and dropout implementations, model and vocabulary digests, engine,
versions, worker counts, clocks and replay tolerances in one run manifest.
Verify the slower arm can fit. The research owner selected nine pairs
after independent review of the sampling unit, sensitivity, settings,
interruption policy and cost arithmetic. The second review required showing
moderate-effect sensitivity and freezing all results before analysis. Both
are in the design. Final implementation and budget still need qualification.
The decision grants no launch authority.

## Offline verification

Run `python -I -B python/tools/paper_paired_ppo_v1.py` for the selected design.
The SHA-256 of the output without its final newline is
`faaf6fcb867b312faf10eeb0ee0c364c397e50449abb1bda441c3660e985a418`.
The [synthetic fixture](../../python/tests/test_paper_paired_ppo_v1.py) shows the export shape.
The order digest covers 50 LF-terminated compact JSON lists of proposed
training units. Each unit specifies learner deck, opponent deck, deal seed,
starting seat and opponent kind. Expand each into P0 and P1 in that order.

Supply a trusted JSON export per budget and opponent. The single-file CLI
reports validation without scores. Each game must name the evaluated
checkpoint and actual opposing policy by digest. Bind the opponent's
configuration with `opponent_sha256` and the [expected bound checkpoint](paper_ppo_bindings_v1.md)
with `opponent_checkpoint_sha256` at all three levels (export, run and game).
The latter is a reconstruction for the v34 Pauper target. The original
post-rebinding records are still needed for historical replication.
Each export repeats the same
study-wide costs and training history, including every attempt and 900
distinct checkpoint identities. The deal digest covers both initial hands
and ordered libraries keyed by learner deck, opposing deck, seed and learner
seat. The harness must authenticate the records, enforce actual serial order,
freeze timing and prevent evaluation during training. Digests alone verify
consistency. Fractions are [numerator, denominator]. Exit 1 means stopped
or incomplete. Exit 2 means invalid input.

If block 50 is recoverable by four hours, both budgets select the same
checkpoint for that learner. Check every outcome against the other export
for that opponent. Each arm's `outcomes_sha256` hashes one byte per game
in the frozen panel order, with loss 0, draw 1 and win 2. Comparing the
1,944 entries catches swapped wins and losses even within one seat and
matchup. Reordering the export has no effect. This is a consistency check.
The primary store still requires deterministic replay.

In the six-panel output, only the primary summary reports
`meets_scaling_score_condition`. It requires both eight positive pairs
and a positive mean. Eight narrow wins and a large enough loss can give
directional support with a zero or negative mean. A true value still
requires separate result, split, design and budget reviews before scaling.

## Check the starting weights

The [historical launcher](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/scripts/experiments/entities_compare_v1.sh#L508-L512)
writes both starts once, with argument 1. Changing that argument alone
leaves net-8 fixed. The [pair builder](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/x_learner_v1.rs#L556-L581)
sends the seed to the entity server. It separately creates a
[net-8 source](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/s_update_fixture_v1.rs#L347-L375)
with [fixed parameters](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/fresh_initialization_source.rs#L745-L761)
and [synthetic seed fields](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/fresh_initialization_source.rs#L856-L873).
This is a property of that source path. The original run's input files
have not been recovered.

**Research decision, 14 December 2026.** Use fresh seeded starts and
optimizer randomness for both arms. This changes the published comparison.
Use Kernel's trainer-seeded V4 net-8 initializer. It draws
[Xavier weights including card embeddings](../../python/mtg_kernel_rl/model.py#L231-L243)
and random biases, with a zero padding row. Use the pair seed in the
entity constructor and for feature embeddings. The
[feature rows](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entity_net_gpu_v1/entity_net.py#L157-L167)
use MageZero's [per-ID streams](https://github.com/WillWroble/MageZero/blob/ee6876b0ecf6c48fc0eb9dd96b140430613c840d/src/magezero/vocab.py#L70-L77)
with the pair seed in place of the [historical default of zero](https://github.com/WillWroble/MageZero/blob/ee6876b0ecf6c48fc0eb9dd96b140430613c840d/src/magezero/model.py#L261-L270).
This includes the first `IsDecisionPlayer` row and later leaf and edge
rows. Within a pair the ID fixes its initial row regardless of when it
enters the vocabulary. Record the effective `entity_embedding_seed` on
each entity run. Disclose this change with the new net-8 start.

Use the scheduled training seed as the base for each fresh learner.
Record it as `initialization_seed` on the run. Pin the exact initializer
and derived seed in the run manifest. This differs from replaying the
fixed net-8 fixture. Check the [loaded parameters](paper_ppo_episodes_v1.md#check-the-loaded-learner)
before training. Each run and each attempt, including a void attempt,
records `initial_parameters_sha256`. Require the loaded values to match a
separate regeneration, recorded on the run as `regenerated_parameters_sha256`.
The six panels must agree on every starting identity. A restart uses
the same start. The eighteen distinct
learners must have different parameter digests. The checker rejects both the
[fixed Rust weights and the observed Python rounding variant](paper_ppo_episodes_v1.md#check-the-loaded-learner)
even if either appears only once. The trainer must still verify how each
seed produced the loaded weights.

## Check optimizer randomness

Use the existing [53-bit seed function](../../python/tools/paper_paired_ppo_v1.py).
For training seed `s`, block `b` from 1 through 50 and epoch `e` in 0, 1,
use `seed("ppo_minibatch", s, b, e)` on a fresh CPU generator for each
permutation of whole decisions. Use the same PyTorch build for both arms.
When decision counts differ, a shared key does not pair the orders.
The reader compares orders only at equal counts. Otherwise it relies on
the trusted server to regenerate and check the indices it used. Equal
counts alone say nothing about the positions the policies reached.
Initialize the entity learner's dropout
stream once with `seed("entity_leaf_dropout", s)` and resume it thereafter.
Net-8 has no dropout. The historical shuffles use the block counter for
net-8 and the optimizer step for entities.

The [seed-table regression](../../python/tests/test_paper_paired_ppo_v1.py)
hashes the compact JSON list of nine rows in training-seed order. Each row
contains the training seed, 50 pairs of shuffle seeds and the dropout seed.
SHA-256 is `9a3f92178c891c9a51f59e3c512cbe0ad732979f921261957356d0d670104123`.
This supplements the unchanged game schedule. Include both digests, the
exact generator implementation and the [measured orders and stream checks](paper_ppo_episodes_v1.md#record-the-optimizer-steps)
in the study manifest or its linked publications.

## Check the actual openings

Use the [registered lists](../../python/tools/nine_deck_baseline_v1.py#L103-L135)
in ascending card ID order. The [historical constructor](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/sideboard.rs#L106-L145)
sorts each zone. For the [ordinary start](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L3861-L3895)
use the episode seed as the [environment root](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/rl.rs#L2176-L2209).
The [V2 reference](../../python/tools/environment_randomization_v2_reference.py)
derives a separate initial shuffle per physical seat with ordinal zero.

In the trusted harness, immediately after the seven draws per seat and
before any turn actions, compute `deal_sha256` over the actual card definition
IDs as `[[p0_hand,p0_library],[p1_hand,p1_library]]`. Keep each hand in
draw order and each remaining library next draw first. Hash UTF-8 compact
JSON with no whitespace or trailing newline. Export only the digest. Never
pass the two-seat record to an agent or fill in an expected hash in place
of a measurement.

Capture this digest inside the [native reset boundary](../../mtg-kernel/src/environment_randomization_v2/reset_physical_trajectory_goldens_v1.rs#L4-L24),
on the game state returned by `build_preflighted_deck_pair_environment_v2`.
The [session constructor](https://github.com/mtg-kernel/mtg-kernel/blob/10f9640cb981548562bca4a7ec5174ad067d9b7b/mtg-kernel/src/rl_session.rs#L8737-L8749)
advances before it returns. A first-decision snapshot can already contain
different cards. The [native opening receipt](../native_opening_receipt_v1.md)
measures the actual opening and checks the starter. The launcher must keep
that session and record which policy controlled each physical seat. The card
digest alone cannot verify either the starter or the policy assignment.

For the panel hash, sort `[[learner_deck,opponent_deck,deal_seed,seat],deal_sha256]`
rows by the four key fields in order, comparing ASCII names lexically and
seeds as integers. Hash the resulting array in the same encoding.
The [offline test](../../python/tests/test_paper_paired_ppo_v1.py)
reconstructs the expected digest
`462aa796a243c7c4971cd010cfecce737df8ff1becee7c5d388188f3688aa539`
from the registered inputs and checks the draw convention against the
[reset fixtures](../../data/environment_randomization_v2/reset_physical_trajectory_goldens_v1.json).
There are 1,944 keys and 1,836 distinct openings. The 108 mirror pairs
repeat the same physical opening with different learner seats. Using raw
catalog order instead changes all 1,944 digests even with the same seeds.
These are reference calculations. The [native regression](../native_opening_receipt_v1.md#check-every-public-development-opening)
checks all public starts against them. Verify the actual game receipts separately.

## Follow-up decision

Use all nine Pauper lists for this rerun. Only in fresh scaling runs,
hold out whole unordered matchups in both orientations after a separate
split review. Audit each proposed holdout across self, previous,
g115, pretraining, vocabularies and rebinding. Defer unseen-list and
unseen-card claims until there are independently qualified lists. Compare the same run
at 50 and 100 blocks, width 128 versus 256 at 50, broader eligible pool at
50, then 0 versus 512 search transitions on identical weights. Freeze each
primary endpoint, the multiplicity rule and the separate budget before
exposure. Two points support a local difference only.
