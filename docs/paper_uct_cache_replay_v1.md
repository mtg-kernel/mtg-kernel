# Dread Return and the changing menu

At decision d192 of the public Spy versus Wildfire game, the player was casting
Dread Return and had to choose a creature from the graveyard. The search
tree had seen this decision before. Its preferred target, Lotleth Giant,
was in a different place in the live menu.

| Decision d192, zero-based indices | Row | Target |
| --- | ---: | --- |
| Search d186, node 297, canonical action | 32 | Lotleth Giant |
| Live index recorded when that node was created | 28 | Lotleth Giant in the earlier menu |
| Live index 28 in the actual game | 28 | Sagu Wildling |
| Executed in the actual game | 19 | Lotleth Giant |

The [capture](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/mtg-kernel/src/regret_census_v1/stage4a/viewer_uct.rs#L245-L279)
stores an order at node creation and a live index on each subsequent
choice. Here the recorded spell and target references are `o21` and
`o25`. Reusing row 28 would have targeted `o9`. The recorded game made
the intended choice. In the simulated games, **13 of 5,991 tree choices**
used a different live index from the one stored at node creation.
Twelve of those changes concerned this one target. The thirteenth was
another Dread Return target, Saruli Caretaker.
Every recorded choice's own live index and action kind agreed with its
applied move. Interior labels matched too. Some simulated moves lack
object references, so this cannot identify every card occurrence.
This is why a policy adapter needs a current action mapping.

## What did the prediction cache save?

The same archive contains two complete recordings of this game, with
and without the 64 MiB [frozen-policy cache](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/mtg-kernel/src/inference_cache_v1.rs#L1-L18).
Both start search at d181. They agree on all 198 game frames, two
searches, six later uses of the second tree and the natural ending.
The [checker](../python/tools/paper_uct_cache_replay_v1.py) compares the
boards, moves, decisions and recorded results. It omits descriptions,
bookmarks and other presentation metadata from the comparison.

| Search | Simulated moves | Completed attempts | Uncached forwards | Cached forwards | Hits | Distinct input groups |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| d181 | 128,000 | 917 | 120,998 | 119,951 | 1,047 | 116,436 |
| d186 | 64,000 | 534 | 59,861 | 59,684 | 177 | 58,562 |
| Total | 192,000 | 1,451 | 180,859 | 179,635 | 1,224 | 174,998 |

Each search ended with one more scoring call after the last applied move.
The two truncated attempts count toward work and contribute no backup.
Thus 192,002 events comprise 5,991 tree choices, 5,152 forced moves and
180,859 scoring requests. Replaying the terminal outcomes reproduces all
10,724 action rows, both table hashes and both root digests. This includes
two uncommitted nodes with zero visits. Wins count from P0's perspective.

The cache avoided **0.68%** of forwards. With a cold start at each root and
the same [exact input groups](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/mtg-kernel/src/regret_census_v1/stage4a/viewer_uct.rs#L280-L297),
only 5,861 requests (3.24%) were repeats even with unlimited retention.
For each search, read the `m` and `h` codes in order alongside `groups`
and `cacheBytes`. At every `m` for a group seen earlier in that search
(4,637 repeat misses), the reported occupancy after the call exceeded
99.89% of the budget. This alone cannot establish why an entry was missing.
The [public format](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/python/tools/viewer_uct_export_v1.py#L15-L95)
shows first-use ordinals and outcomes. The raw input keys, logits and
private histories are absent. Matching ordinals establishes the pattern
of reuse. It cannot establish byte equality of the two raw input streams.

This is one selected game with approximate sampled worlds. It measures
calls in persistent UCT. It supplies no elapsed times, training throughput,
playing-strength estimate or bound on reuse of parts of an entity graph.
The [T512 example](paper_evidence_v1.md#search-work-at-identical-decision-points)
uses another model and search algorithm.

## Separately test what the cache can see

The [native V4 test](../mtg-kernel/src/rl_session/flat_action_v4/search_state.rs)
`v4_search_prediction_cache_follows_the_observers_library_knowledge`
uses the frozen scorer and its cache probe. For each seat it expects a
shared entry after a hidden swap or a private look by the other player,
two new entries for the two different cards shown to the actor, and the
original entry after shuffling. It compares every logit and value by bits
against the uncached scorer. This tests visibility on a constructed pair
of states. The archive alone cannot check the underlying cache keys.

## Reproduce the counts

Use the [same public zip](https://github.com/mtg-kernel/mtg-kernel/releases/download/viewer-spy-cache-demo-v1/viewer-demo.zip)
as the T512 check. Its [frozen SHA-256](reports/paper_search_replay_v1.json)
is checked before reading either member. Python 3.11 or newer suffices.

```sh
python -I -B python/tools/paper_uct_cache_replay_v1.py path/to/viewer-demo.zip
python -B -m unittest discover -s python/tests -p test_paper_uct_cache_replay_v1.py
```

The first command emits compact JSON with SHA-256
`d4e4f27f1ce9c20ed9424309885671ce8b1c37829c901b423a2065c6702f1325`
before its final newline. The output includes both raw capture digests,
the model identifiers, the shared executable digest and the execution
binding reported by the archive.

Both recordings name [f21bded64](https://github.com/mtg-kernel/mtg-kernel/commit/f21bded6499de57643e2309e57cb1c37ef2ff64e)
as the engine revision. That commit predates the [recording of per-call events](https://github.com/mtg-kernel/mtg-kernel/commit/d14d7f0d34612f60c891b32161665778ada7bf26).
The [runtime](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/mtg-kernel/src/gameplay_trace_v1.rs#L210-L222)
also records tracked tree and cleanliness fields. Those fields are absent
from the [exported identity](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/python/tools/viewer_export_v1.py#L275-L279).
The reported revision alone cannot reproduce the instrumented build. The
source links above describe the format at the [demo release pin](https://github.com/mtg-kernel/mtg-kernel/blob/91b3472cfb498bc50873cbebb8796f9bb6742c13/viewer/demo-release.json).
The replay checks the public records without rebuilding the executable,
rescoring positions or deriving the hidden native tree keys.
