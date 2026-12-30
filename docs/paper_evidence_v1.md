# What can a reader reproduce about Kernel RL?

Working research notes for [RL 12](https://github.com/mtg-kernel/mtg-kernel/issues/1240).
The scope of each check matters. In particular, reproducing a table from a recording
requires far fewer artifacts than training the player that produced the recording.

## One complete game and three search traces

Get the [public demo zip](https://github.com/mtg-kernel/mtg-kernel/releases/download/viewer-spy-cache-demo-v1/viewer-demo.zip).
In a Git checkout run the following with Python 3.11 or newer. The command uses the
standard library, reads the zip in memory and prints a deterministic JSON object.

```sh
python -I -B python/tools/paper_search_replay_v1.py path/to/viewer-demo.zip
```

The [small receipt](reports/paper_search_replay_v1.json) pins the release, the
`search-game.json` member and the expected object, including the embedded source,
runtime, database and checkpoint identities. Its release entry is a copy of
[the viewer pin at capture](https://github.com/mtg-kernel/mtg-kernel/blob/5eee10893f9430dd69727151088834546177d6be/viewer/demo-release.json).
The tool uses that frozen digest before opening the archive, even if the website
later publishes a different demo. The SHA-256 of the
compact stdout object **without the line ending** is
`5e8ebfdea8d40ba29c87cb21b43e882aaf331449e42d9a991425a339cf589ba8`.
A mismatched input or table is a failure. This read-only operation can be repeated
from the start after interruption. No optimizer or checkpoint file is needed.

The [capture record](https://github.com/mtg-kernel/mtg-kernel/blob/cb349b61e27a0a09f168f9d35bb514ceb7385436/docs/design/viewer_search_replay_v1.md#L13)
identifies seed 2026101202. The 113 frames cover one illustrative Burn versus
Rally game ending naturally with seat 1 winning. The earlier incomplete attempt
and the earlier two-trace capture are excluded. Only the released three-trace
recording enters the arithmetic below. No train/test assignment applies.

* **60 seat 0 searches, 153 recorded action rows.** Recompute every signed mean
  with truncation toward zero, check the count and action indices, then reconstruct
  the little-endian root digest including the executed move and resource counts.
  See [the viewer's independent implementation](https://github.com/mtg-kernel/mtg-kernel/blob/5eee10893f9430dd69727151088834546177d6be/viewer/src/recording.ts#L268-L286).
  Each visible distribution sums to exactly 2^64. The sample differs from the
  executed action on 10 frames. The alternatives were never played out here.
* **Three recorded traversals.** Only these frames contain the paths needed to
  rebuild every edge. Count a visit on expansion, accumulate signed returns from
  the root player's perspective and compare every child set, including multiple
  worlds reached from one action. Reject a future node, a sampled hand in the
  hypothetical hand fields or a mismatch with either the node table or the root.
  Digests of the other 57 roots cannot establish their internal traversals.

| Decision | Simulations | Transitions | Nodes | Action rows |
| --- | ---: | ---: | ---: | ---: |
| d1 | 114 | 512 | 111 | 339 |
| d15 | 110 | 512 | 106 | 765 |
| d44 | 223 | 512 | 220 | 694 |
| Total | 447 | 1,536 | 437 | 1,798 |

This check consumes the recorded actions and leaf values. It neither calls the
network nor reconstructs hidden cards, gameplay legality or the search policy.
The three decisions came from the same game and were chosen for illustration.
There is no estimate of playing strength, search speedup or sampling uncertainty.

## Search work at identical decision points

The [capture](https://github.com/mtg-kernel/mtg-kernel/blob/bc1a2f03997626a19defd9e4b221699989e63ea4/mtg-kernel/src/viewer_capture_v1.rs#L231-L246)
records the direct policy sample **before** [searching the very same position](https://github.com/mtg-kernel/mtg-kernel/blob/bc1a2f03997626a19defd9e4b221699989e63ea4/mtg-kernel/src/viewer_capture_v1.rs#L318-L332).
Charge the direct alternative one [policy score](https://github.com/mtg-kernel/mtg-kernel/blob/bc1a2f03997626a19defd9e4b221699989e63ea4/mtg-kernel/src/sideboard_play_policy_v1.rs#L1519-L1535)
per root. T512 starts its own root evaluation. It receives no credit for
reusing the diagnostic sample. Count these as alternative paths. The
recording process itself did both. Include only the visible P0 roots.

| Same Burn vs Rally roots | Direct calls | Direct simulated steps | T512 evaluator calls | T512 simulations | T512 simulated steps |
| --- | ---: | ---: | ---: | ---: | ---: |
| d1, d15, d44 | 3 | 0 | 450 | 447 | 1,536 |
| All 60, including those three | 60 | 0 | 16,389–17,127 | 17,067 | 30,720 |

The [root prior](https://github.com/mtg-kernel/mtg-kernel/blob/bc1a2f03997626a19defd9e4b221699989e63ea4/mtg-kernel/src/model_guided_search_core_v4.rs#L453-L460)
costs one evaluation. Each [simulation](https://github.com/mtg-kernel/mtg-kernel/blob/bc1a2f03997626a19defd9e4b221699989e63ea4/mtg-kernel/src/model_guided_search_core_v4.rs#L470-L700)
either reaches a natural ending without another call or evaluates one new
node or cutoff. Each node costs one call including the root. Revisited
internal nodes incur transitions without another expansion. The three
complete traces have 437 nodes and 13 evaluated cutoffs. Their verified
leaf reasons exclude natural endings. For all 60, add those 13 calls
to 16,376 nodes for the lower bound. At most one leaf call per simulation
plus 60 roots gives the upper bound. The range comes from missing leaf
reasons. The three fully traced roots contain no depth cutoffs or natural
leaves. The [search evaluator](https://github.com/mtg-kernel/mtg-kernel/blob/bc1a2f03997626a19defd9e4b221699989e63ea4/mtg-kernel/src/sideboard_play_policy_v1/search_leaf_v4.rs#L73-L89)
and direct scorer use different entry points and scratch buffers. Costs
can also vary by menu. Dividing the call counts gives no latency ratio.

For [the two-engine protocol](https://github.com/jackmaiorino/spellbench/issues/369)
report this as a **Kernel-only** policy comparison on fixed positions.
The two-engine uniform checks have no model or search. They use different
builds, prompts and deals. Neither cost table predicts a complete game
after switching policies. Keep both separate from learner wall time.

The [Spy versus Wildfire replay](paper_uct_cache_replay_v1.md) checks
another question with another algorithm. Could a cache skip identical
scoring requests while persistent UCT kept the same moves and backups?
In these two recorded searches, enabling a 64 MiB prediction cache saved
1,224 of 180,859 calls. The public archive measures no wall time.

## Claim index and boundaries

| Question | Evidence | What remains open |
| --- | --- | --- |
| What can a player see and choose? | [Eleven requirements and profile-specific sources](https://github.com/mtg-kernel/mtg-kernel/issues/1231#issuecomment-7700641964) at Kernel `cb349b61e` against [the proposal](https://github.com/WillWroble/MageZero/blob/34de896779b0a610b79df1404dd04be4bda0b0ba/docs/engine-standard-proposal.md). Four supported, seven partial. | [Ordering](https://github.com/mtg-kernel/mtg-kernel/issues/1232), [visible inputs](https://github.com/mtg-kernel/mtg-kernel/issues/1233) and [priority and payment](https://github.com/mtg-kernel/mtg-kernel/issues/1243) need separate qualification by profile. |
| Does a common engine interface cost throughput? | The [native baseline](https://github.com/mtg-kernel/mtg-kernel/issues/1230#issuecomment-7701302444) and [same-binary control](https://github.com/mtg-kernel/mtg-kernel/blob/5eee10893f9430dd69727151088834546177d6be/tools/native_fixture_bench/README.md) specify a pinned workload and replay checks. | Missing matched costs, occupancy and recovery receipts for this control. Even a measured JSON round trip would cover just that boundary. |
| Does the same model work in both engines? | [Two different encoder revisions](https://github.com/mtg-kernel/mtg-kernel/issues/1234#issuecomment-7701008395), [deck inventory](https://github.com/mtg-kernel/mtg-kernel/issues/1237#issuecomment-7701186696) and [zero shared server format IDs](https://github.com/jackmaiorino/spellbench/issues/369#issuecomment-7701105822) at Spellbench `676ce9a12`. | No agreed holdout. Every list contains an exclusive nonbasic name. A retrained port can test an architecture. Transfer requires the same weights, vocabulary, inputs, legal row mapping and matched scores. |
| Does search compute the reported values? | The receipt checks backups and counts calls at fixed positions. The [API inventory](https://github.com/mtg-kernel/mtg-kernel/issues/1236#issuecomment-7701167581) identifies refusal cases and alternative search paths. | Recomputing the model's estimates and measuring full-game latency with search on and off require separate runs. |
| Can a larger run be justified? | The [readiness decision](https://github.com/mtg-kernel/mtg-kernel/issues/1239) defers the large run. Historical CPU and GPU PPO measurements use different recipes. | Missing representative sustained capacity, recovery on an eligible candidate, a qualified operator and launch authority. |

## Historical comparison and uncertainty

The [single-seed report](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md#L55-L114)
and [the specification](https://github.com/WillWroble/MageZero/blob/34de896779b0a610b79df1404dd04be4bda0b0ba/docs/magezero-gnn-spec.md#L165-L178)
describe the same comparison. At 283,500 training games per arm, the reported
entity player led net-8 by 9.2, 11.9 and 13.1 percentage points against g115,
Basilisk 1 and Basilisk 2. The [equal-game reconstruction](https://github.com/mtg-kernel/mtg-kernel/issues/1235#issuecomment-7701056618)
records the historical model and seat-specific combat prompts. g115 also
appeared in training. These results address a combined system change.

At approximate costs of nine and six minutes per block, 150 and 225 blocks
respectively would take about 22.5 hours per arm. The corresponding reported
differences were 7.6, 7.6 and 9.5 points. The [time reconstruction](https://github.com/mtg-kernel/mtg-kernel/issues/1238#issuecomment-7701210043)
uses rounded averages. The [out-of-memory failure at block 181](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md#L128-L140)
limits the comparison. Neither repeated checkpoints nor many games against one
trained model supply independent training repeats. There is no defensible
between-run interval, isolated architecture effect or scaling law here.

## Which results can enter a paper?

* Use the [two-seat visibility controls](https://github.com/mtg-kernel/mtg-kernel/blob/1af8cd05f25d43c06f1fd6684f644f512cad6edd/mtg-kernel/src/flat_policy_v3.rs#L674-L745)
  with the [pending-decision tests](https://github.com/mtg-kernel/mtg-kernel/blob/1af8cd05f25d43c06f1fd6684f644f512cad6edd/python/tests/test_player_visible_inputs_v1.py).
  A private look by the other player leaves the actor's encoding unchanged.
  A permitted look changes it until the shuffle. This tests specific inputs,
  including a Ward occurrence, temporary haste and a partially declared block.
* The [direct graph reference](https://github.com/mtg-kernel/mtg-kernel/blob/4f8a20e7bc902d2170f36d74b4202fc6613d7348/docs/entity_network_v1.md)
  has separate code, vocabulary and numerical checks. No paired XMage
  checkpoint, ordered training vocabulary and reference scores have been
  supplied. The historical PPO result concerns an earlier implementation.
* The [Burn and Rally check](https://github.com/mtg-kernel/mtg-kernel/blob/dde2fad218b1b9f608b38944aca24d7146e78662/docs/paper_protocol_check_v1.md)
  replays four natural games under a shared uniform policy across Kernel
  and gorge. All 1,359 choices checked. These are four deterministic
  interface tests. The [five XMage recordings](https://github.com/mtg-kernel/mtg-kernel/blob/c762e22b9b5b9efdb15154a12ab13031783533bd/docs/spellbench_trace_eligibility_v1.md)
  remain excluded. Neither the games nor a common list ID establish that a
  learned policy can move between engines.
* The [public inventory](https://github.com/mtg-kernel/mtg-kernel/blob/92b4e06e508d74bbd26fd4022fc25307963ec52a/docs/paper_deck_inventory_v1.md)
  distinguishes list overlap and runtime support. Use all nine Pauper
  decks for development. Reserve any holdout for a fresh, separately
  reviewed split that keeps both directions of each matchup together.
  There is no result on unseen cards, lists or matchups.
* The [nine-pair plan](https://github.com/mtg-kernel/mtg-kernel/blob/c6b6d60e278f09b3f43e0ee0659c95201db11e4e/docs/research/paper_paired_ppo_design_v1.md)
  and [declared settings](https://github.com/mtg-kernel/mtg-kernel/blob/c6b6d60e278f09b3f43e0ee0659c95201db11e4e/docs/research/paper_paired_ppo_settings_v1.md)
  record a design decision only. Against Basilisk 2 after 81,000 games per
  arm, the support rule requires eight of nine paired improvements. Report
  four hours separately. A single large win cannot substitute for eight
  pairs. An inconclusive outcome leaves the advantage unresolved.
  Training, budget release, scaling and the [weeklong run](https://github.com/mtg-kernel/mtg-kernel/blob/c6b6d60e278f09b3f43e0ee0659c95201db11e4e/docs/research/paper_large_run_decision_v1.md)
  remain on hold.

Independent source checks covered the replay arithmetic, observation
fixtures, inventory and direct model. Two design reviews addressed the
paired study and resource accounting. For the review scope and revisions
see [replay](https://github.com/mtg-kernel/mtg-kernel/pull/1251),
[visibility](https://github.com/mtg-kernel/mtg-kernel/pull/1247),
[inventory](https://github.com/mtg-kernel/mtg-kernel/pull/1250),
[model](https://github.com/mtg-kernel/mtg-kernel/pull/1249) and
[design](https://github.com/mtg-kernel/mtg-kernel/pull/1258).
No new training or transfer result has passed result review. The public
recording suffices for the arithmetic only. Neither model redistribution
nor replaying training from weights alone follows from these checks.

## Draft for readers

Imagine seven effects trigger at once. A rules engine can list all 5,040 possible
orders. A player can also pick the first effect, then the next, all the way down
to the last. The choices lead to the same orders. The model sees very different
questions. Which one is faster to learn from, and does the player still see
everything it needs?

Now imagine picking Lotleth Giant from a graveyard. When the search first
saw the menu, the Giant was at row 28. By the time the player had to
choose, that row contained Sagu Wildling.
The player had to find the Giant again, at row 19. That happened at
[decision 192](paper_uct_cache_replay_v1.md) in a recorded game. Even
when two menus offer the same target, remembering a number can send
the wrong creature back to the battlefield.

In another game, Burn faced a choice during Rally's main phase on turn
three. The network sampled “pass.” Search explored several futures and
began casting Lava Dart instead. That was one of ten disagreements in
the game. We can reconstruct
the 149 visits to the spell and the 73 visits to passing at d44.
We cannot see how the game would have ended had Burn passed.
Across three recorded decisions, direct sampling took three network calls
and search took 450. To ask whether the extra work pays off, we need
results from many matched games under a fixed budget.

For a technical account, follow one decision through four stages.

1. Identify which engine rules produce the decision, including skipped windows.
2. Show how the encoder hides private cards and maps each visible option back
   to a rule action. Count the choices required to submit one action.
3. Compare what a learning update rewards with how search reuses the estimates.
   Use d44 to distinguish a policy sample from the move that was played.
4. Show which entities the network connects, what the cache can reuse, and how
   model size affects collection and update time. Report failures alongside wins.

Before release, confirm contributors' roles and credit with them, redistribution
rights for each dataset and model, and independent design and result reviews.
Link the exact reviewed protocol, repeats, exclusions, cost, outcomes and replay
identity for any new comparison. Public source access does not settle permission
to redistribute checkpoints. Authorship and release remain undecided. A human
comparison would require its own design, consent and approval.
