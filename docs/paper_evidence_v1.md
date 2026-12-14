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
`83cb28b9c8738f1d08a783973c382d40c5809e0280e8fd8e9e8985aed0abb9b6`.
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

## Claim index and boundaries

| Question | Evidence | What remains open |
| --- | --- | --- |
| What can a player see and choose? | [Eleven requirements and profile-specific sources](https://github.com/mtg-kernel/mtg-kernel/issues/1231#issuecomment-7700641964) at Kernel `cb349b61e` against [the proposal](https://github.com/WillWroble/MageZero/blob/34de896779b0a610b79df1404dd04be4bda0b0ba/docs/engine-standard-proposal.md). Four supported, seven partial. | [Ordering](https://github.com/mtg-kernel/mtg-kernel/issues/1232), [visible inputs](https://github.com/mtg-kernel/mtg-kernel/issues/1233) and [priority and payment](https://github.com/mtg-kernel/mtg-kernel/issues/1243) need separate qualification by profile. |
| Does a common engine interface cost throughput? | The [native baseline](https://github.com/mtg-kernel/mtg-kernel/issues/1230#issuecomment-7701302444) and [same-binary control](https://github.com/mtg-kernel/mtg-kernel/blob/5eee10893f9430dd69727151088834546177d6be/tools/native_fixture_bench/README.md) specify a pinned workload and replay checks. | Missing matched costs, occupancy and recovery receipts for this control. Even a measured JSON round trip would cover just that boundary. |
| Does the same model work in both engines? | [Two different encoder revisions](https://github.com/mtg-kernel/mtg-kernel/issues/1234#issuecomment-7701008395), [deck inventory](https://github.com/mtg-kernel/mtg-kernel/issues/1237#issuecomment-7701186696) and [zero shared server format IDs](https://github.com/jackmaiorino/spellbench/issues/369#issuecomment-7701105822) at Spellbench `676ce9a12`. | No agreed holdout. Every list contains an exclusive nonbasic name. A retrained port can test an architecture. Transfer requires the same weights, vocabulary, inputs, legal row mapping and matched scores. |
| Does search compute the reported values? | The receipt above checks backups. The [API inventory](https://github.com/mtg-kernel/mtg-kernel/issues/1236#issuecomment-7701167581) identifies refusal cases and alternative search paths. | Recomputing the model's estimates and pricing search on and off on the same profile require separate runs. |
| Can a larger run be justified? | [Readiness and recovery evidence](https://github.com/mtg-kernel/mtg-kernel/issues/1239) separates the historical CPU trainer from GPU PPO. | Missing representative sustained capacity, recovery on the candidate, operating and spending limits, and a research decision. |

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

## Draft for readers

Imagine seven effects trigger at once. A rules engine can list all 5,040 possible
orders. A player can also pick the first effect, then the next, all the way down
to the last. The choices lead to the same orders. The model sees very different
questions. Which one is faster to learn from, and does the player still see
everything it needs?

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
