# Direct entity network on the native CPU path

This opt-in implementation of [the direct reference](entity_network_v1.md)
uses [Kernel's player-view graph](native_actor_graph_v1.md). The
[network design](https://github.com/WillWroble/MageZero/blob/9a3065fb06f4fef00954b81ac469c1589fe7c6d3/src/magezero/model.py#L168-L306)
is by Will Wroble ([MIT](licenses/magezero.txt)). The API is
`mtg_kernel::entity_net_v1`. It shares math and layout helpers with the
native S model and has separate weights, schema and training objective.
There is no change to S, net-8, the default collector or campaign settings.

## Collect and update

* Construct a `RecipeV1` with the **ordered** training leaf and edge label
  IDs, width, head count, feed-forward width and leaf dropout in millionths.
  The reference defaults are 128, 4, 256 and 50,000. Use signed feature
  hash v2. `recipe.tensors()?` gives names, shapes and contiguous offsets
  in PyTorch `EntityNet.named_parameters()` order. For a fresh import,
  compare that entire layout and the model's extra state before flattening
  each tensor in logical row-major order to f32. Keep label row 0 zero.
  `TrainerV1::new(recipe, weights, dropout_seed)?` accepts those parameters.
  The caller owns the provenance of the supplied weights and vocabulary.
* Borrow `trainer.scorer(cache_rows)?` throughout synchronous collection.
  `scorer.score_session(&session, decision)?` checks the live decision and
  returns its graph and scores in order. Submit the chosen **index** with
  the original episode and step through the session. Retain only the
  authorized player graph and legal targets in an example. For externally
  assembled batches use `scorer.score(&graphs)?` on trusted graphs. The
  column checks cannot verify their provenance or their legal visibility.
* For a [native trigger menu](../mtg-kernel/src/step_bound_v1/native_trigger_order_v1.rs),
  form the graph with `trigger_graph_v1(menu.observation(), menu.ordered_prefix(), menu.remaining())`.
  Score it with `scorer.score(&[&graph])?`. If the policy selects logit
  position `j`, submit `order.pick(&menu, menu.remaining()[j])?`. Use
  this mapping again for the forced last pick. After earlier selections,
  a logit position can differ from the original occurrence index.
  Call `order.finish()?` once when the group is complete.
* Each local cache key covers the stage, previous row, and every retained
  child signature with its label row in order. It has no game handle.
  FIFO eviction affects reuse only. A cache belongs to one immutable
  borrow. End that borrow before updating, then acquire a new scorer.
  Training never reads cached rows.
* `trainer.update(&examples, rate)?` takes one ordered batch of legal visit
  counts and decision-player values in [−1,1]. Average visit KL plus value
  MSE by example, with only value loss on singletons. Drop each known
  training leaf once per graph, always keeping the decision marker.
  Accumulate all gradients before one dense Adam step. An unused tensor has
  zero gradient and its moments still decay. Set analytically zero common
  bias gradients to zero (attention keys, scalar policy and player outputs).
  This differs from skipping inactive heads in some PyTorch optimizers.
  An error leaves the old state intact, including the RNG.
* Publish `trainer.checkpoint()?` with its SHA-256 and external data cursor
  using the caller's durable store. Restore with the expected recipe, bytes
  and trusted digest. The schema fixes the graph hash and math version.
  The bytes contain weights, vocabulary, both moments, step and SplitMix
  state. Hold the caller's data, order and learning rates fixed for replay.
  The JSON snapshot is intended for correctness checks. No store durability,
  GPU equivalence, trained checkpoint transfer or PPO replication is claimed.

## Bounds and work

The batch admits 1 to 64 decisions. It retains one decision's scratch at a
time and refuses oversized states before attention. Each decision permits
4,096 nodes, 8,192 edges, 255 entities plus CLS and 256 live rows. The model
permits width up to 256, up to 16 heads, hidden width up to 1,024, 65,536
leaf IDs and 8,192 label IDs. Local attention stores one query per reader.
Global attention uses at most 256 × 256 pairs per head and layer. Count
parameters, both moments, candidate state, gradients, checkpoints and up to
65,536 cached width-sized rows separately when planning memory.

`scorer.work()` is cumulative. `update(...).forward` covers the training
forward only. The following expected work counts are for the nine public
graphs in sorted case-name order, 410 nodes, 539 edges and 19 choices. The
synthetic model uses width 8, two heads, hidden width 12, 92 leaf IDs,
16 label IDs, no dropout and 18,909 parameters. An empty cache has space for
1,024 local rows. Identical rows within a type can hit before the stage commits.

| Pass | Local queries computed | Local tokens read | Hits | Global queries | Global pairs per head |
| --- | ---: | ---: | ---: | ---: | ---: |
| Collection from empty cache | 60 | 630 | 68 | 146 | 1,210 |
| Repeat in reverse order | 0 | 0 | 128 | 146 | 1,210 |
| Uncached training forward | 128 | 1,206 | 0 | 146 | 1,210 |

An update adds the reverse pass for the nine graphs and a single dense
optimizer pass. These counts exclude rules work, graph construction, timing,
checkpoint I/O and hardware utilization. They cannot predict training speed.

## Check the contract

```sh
cargo test -p mtg-kernel --lib native_entity_v1
PYTHONPATH=python:python/tests python -m unittest test_entity_native_parity_v1
```

Both read the [same inputs](../data/actor_graph_v1/public_cases_v1.json)
and [small reference](../data/actor_graph_v1/native_reference_v1.json).
The [Python test](../python/tests/test_entity_native_parity_v1.py) generates
exact dyadic parameters and compares the float64 reference to the fixture.
For each of 191 tensors the fixture gives the index of a maximum-magnitude
gradient, its signed value and the full tensor gradient norm. It also gives
all 19 logits, nine values, the loss and a digest of ordered names and shapes.
Compare native f32 with absolute tolerance 5e-6 plus 1e-4 times the reference
magnitude. Within the same native build require exact cached and uncached
outputs and byte-identical restored state after the second dropout update.
An additional live test plays one legal step in each seat, including a
hidden-card control and session replay. A Pauper test also scores all 28
rows of seven successive menus with and without caching. Seven simultaneous
sacrifices give one Gixian Infiltrator seven identical-looking triggers.
The last menu's only logit is at position zero and selects original index
one. The full order commits as one rules action. The included training
target is synthetic.
