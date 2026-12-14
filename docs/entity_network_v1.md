# Direct entity policy and value reference

This opt-in PyTorch module scores an already visible decision graph in the caller's process. It provides a reference for [the native port](https://github.com/mtg-kernel/mtg-kernel/issues/1234). No current trainer, Rust producer, checkpoint or benchmark profile selects it. There is no evidence here of playing strength, throughput, or transfer of a trained policy.

## Reference identities

| Component | Source and interpretation |
|---|---|
| Design | [MageZero specification, §2–3](https://github.com/WillWroble/MageZero/blob/34de896779b0a610b79df1404dd04be4bda0b0ba/docs/magezero-gnn-spec.md#2-encoder) |
| Direct graph | [XMage StateEncoder](https://github.com/WillWroble/mage/blob/9a2bcee5d8270c2d07c4f8628d11bf9cd77cee3d/Mage.Server.Plugins/Mage.Player.AI/src/main/java/mage/player/ai/encoder/StateEncoder.java#L630-L729). A typed entity points to its context. The producer resolves repeated labels on an ordered pair before export. |
| Vocabulary | [Feature hash v2](https://github.com/WillWroble/MageZero/blob/9a3065fb06f4fef00954b81ac469c1589fe7c6d3/src/magezero/vocab.py#L29-L67) and [ID mapping](https://github.com/WillWroble/MageZero/blob/9a3065fb06f4fef00954b81ac469c1589fe7c6d3/src/magezero/dataset.py#L25-L64). Hash exact UTF-8 bytes. Unknown leaf edges disappear. Unknown labels use row zero. |
| Network | [NetGraph](https://github.com/WillWroble/MageZero/blob/9a3065fb06f4fef00954b81ac469c1589fe7c6d3/src/magezero/model.py#L168-L306), Will Wroble, [MIT](licenses/magezero.txt). This implementation groups queries by fan-out and keeps local cache entries inside one frozen scorer. |
| Earlier Kernel experiment | [S3 report](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md). Its archived tree contains intermediate zones. Its visibility, order choices and flattening differ. A raw tree fails direct graph validation. |

## Data contract

Use `mtg_kernel_rl.entity_graph_v1.Graph.read(record, live_rows=...)` on a graph produced from the **acting player's view**. The caller is responsible for that visibility boundary. The graph reader cannot infer whether a supplied name was legally visible. The columns are signed 32-bit integer lists.

* `indices` is zero for the single root, the hash of PLAYER, STACK_OBJECT, PERMANENT, CARD or ABILITY for each entity, and a feature ID for each leaf. Each leaf carries one entry in `values` and nonleaf values are zero. An edge from exactly one player to the IsDecisionPlayer leaf fixes the perspective.
* `edge_parent`, `edge_child` and `edge_label` specify directed reader, context and label ID. Owners, targets, combat links and stack occurrences must be resolved before building this record. Graph-local indices carry no persistent identity.
* `policy_node` identifies the candidate set. Always supply the **ordered live action map** separately. The earlier [six examples](https://github.com/mtg-kernel/mtg-kernel/issues/1234) show why a sorted candidate set cannot recover this order. Each of the live rows must map to a distinct occurrence. If the producer lost the map, decline the decision.
* `action_type` selects priority (0), amount (1), target (3), choice (4) or Boolean (5). Priority, amount and choice score ability rows. Target scores entity rows. Boolean uses the CLS token with columns 0 for false and 1 for true in the supplied order, and an empty candidate set.

The checkpoint owns ordered leaf and label IDs. Never reconstruct a trained vocabulary from evaluation graphs. `Vocabulary.from_graphs(..., min_states=11)` starts a **new** vocabulary from training states only. It sorts eligible IDs and counts a shared leaf once per state. Changing row order, head count or leaf dropout invalidates a load. The upstream weight files, their exact vocabulary order and cross-engine output pairs have not been verified. This reference accepts its own state dictionary.

## Execution

The default model uses width 128, four heads and feed-forward width 256. Each leaf adds its learned row and a learned vector scaled by the integer value divided by 20 to the leaf type. Two passes update players, permanents, cards, stack objects, abilities and the root in that order. A type reads the prior values of its peers together. Two global layers see CLS and every entity with no positional inputs. The value is the hyperbolic tangent of the acting player's score minus the opponent's.

```python
from mtg_kernel_rl.entity_graph_v1 import Graph, Vocabulary
from mtg_kernel_rl.entity_net_v1 import EntityNet, Example, FrozenScorer, backward_batch
import torch

graph = Graph.read(record, live_rows=live_rows)
model = EntityNet(Vocabulary(tuple(leaf_ids), tuple(label_ids)))
collector = FrozenScorer(model, cache_rows=4096)
output = collector.score([graph])[0]  # logits[i] corresponds to legal action i
optimizer = torch.optim.Adam(model.parameters(), lr=1e-4)
optimizer.zero_grad(set_to_none=True)
loss = backward_batch(model, [Example(graph, tuple(visits), acting_player_value)])
optimizer.step()
collector.refresh(model)  # publish only after the complete synchronous update
```

This example uses the supervised search objective, mean legal visit KL plus value MSE, with no policy loss for a singleton. It does not reproduce the historical PPO run. Training drops shared leaf nodes with probability 0.05 by default and always keeps the decision marker. Save the complete model, Adam moments and step, RNG states and batch order for replay. Discard gradients on failure. Keep the same chunk boundaries for replay with dropout. The exact two-update check covers CPU only. CUDA reductions over shared neighbors can accumulate gradients in different orders. A GPU run needs its own deterministic execution check.

Use one scorer per synchronous collector. A cache hit may reuse a row computed in a different-sized batch. Compare scores within the tolerances below. For a bitwise collection check, preserve call order, batch composition and starting cache state or disable caching with `cache_rows=0` in both runs.

`Limits` bounds state count, nodes, edges and padded global attention pairs per head, including CLS. Both training and collection preflight every singleton. They preserve order when splitting. Gradients for all chunks share the original denominator. These limits bound input shapes, not device bytes. Account separately for weights, optimizer, frozen copy and local cache. Each refresh discards the previous cache, including when only the vocabulary changes. Global attention always reruns.

## Reproduction

From the repository root with the project Python environment, run

```sh
PYTHONPATH=python:python/tests python -m unittest test_entity_graph_v1 test_entity_net_v1
```

The CPU tests use synthetic graphs with all six entity kinds, same-type cycles, repeated-looking abilities, variable padding and all five decision types. Compare the packed query-only implementation against ordinary full attention on each neighborhood at relative tolerance 1e-5 and absolute tolerance 2e-6. Gradient comparisons across chunkings use 1e-4 and 5e-6. A fixed two-update replay restores the first checkpoint, Adam and RNG and requires exact equality at the second update. These are local implementation checks. A live player-view export, external reference scores and native collection timings require separate evidence.
