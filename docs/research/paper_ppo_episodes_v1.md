# Translating the paired PPO schedule into episodes

[RL 06 rerun](paper_paired_ppo_design_v1.md) · [settings](paper_paired_ppo_settings_v1.md) · [opponent files](paper_ppo_bindings_v1.md)

The [offline adapter](../../python/tools/paper_ppo_episodes_v1.py) expands the
approved schedule into native input fragments. The runner still supplies
the schema, output directory, backend, worker allocation and qualified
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

## What still prevents a run

* **One synchronized collection.** The [main trainer](https://github.com/mtg-kernel/mtg-kernel/blob/6e9a455e3ec01c2c2b71cfb68723da51e46439cd/mtg-kernel/src/native_expanded_training_run_v1.rs#L976-L984)
  caps an iteration at 1,024 games. Its [episode type](https://github.com/mtg-kernel/mtg-kernel/blob/6e9a455e3ec01c2c2b71cfb68723da51e46439cd/mtg-kernel/src/expanded_deck_training_v1.rs#L1693-L1752)
  lacks the historical combat field. Splitting into two updates changes
  learner weights between games. The [fork limit](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L95-L97)
  is 2,048. Its [remote net-8 path](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L6609-L6619)
  and [entity path](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1.rs#L6823-L6838)
  both bypass the [older CPU preparation limit](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/expanded_deck_training_v1/ordered_update_preparation.rs#L164-L174).
  These code paths still need end-to-end qualification on the selected build.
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
  Freeze the actual optimization streams and compare the next complete
  update across an uninterrupted and a restored run before relying on them.

This is source evidence about the two implementations. The proposed rerun
still needs a qualified trainer and replay. No spending or launch is authorized.
