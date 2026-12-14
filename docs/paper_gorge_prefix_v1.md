# A Burn opening in two priority interfaces

The first land play has three ways to play a Mountain. Keep all three. Once
the first Mountain is in play, a policy that samples uniformly over menu
rows can face a different distribution even with the same cards and rules
outcome. This check isolates that interface difference.

## Reproduce the observation

Use a Git checkout of [Spellbench at 676ce9a](https://github.com/jackmaiorino/spellbench/tree/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/gorge)
as **data**. From this Kernel checkout with Python 3.11+ and Rust 1.94.1,
on an admitted build host, run

```sh
python -I -B python/tools/paper_gorge_prefix_v1.py /path/to/spellbench
python -B -m unittest discover -s python/tests -p test_paper_gorge_prefix_v1.py
cargo test --release --locked -j 1 -p mtg-kernel --lib gorge_burn_
```

The [reader](../python/tools/paper_gorge_prefix_v1.py) checks both raw inputs after LF
normalization and recomputes the v2 game digest from reset, responses and
steps, excluding request IDs. It checks request/reply binding, the prompt,
the hand redaction, all indices and selected semantic echoes, then replays
the [minihost agent](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/gorge/internal/minihost/agents.go)
against those fixed menus. Its `uniform-go` v1 uses a separate
[PCG stream](https://go.dev/src/math/rand/v2/pcg.go) per seat with the
recorded seed and low half 1, then [64-bit IntN](https://go.dev/src/math/rand/v2/rand.go).
Singletons consume a draw. There are no weights or search. The two advertised
clock fields are 600,000 and 60,000 ms. The recording supplies no timing result.

The [small witness](../data/paper_v1/gorge_burn_prefix_v1.json) contains hashes, catalog differences,
counts and three P0 views stripped of object IDs. Canonical CLI output has
SHA-256 `32eb8920390d351cd7552d8b5af35ff024f627ea9d5b5fe4d51c141b18dad470`
excluding the final newline. The reader exits 2 on an input or witness mismatch.
The 300 choices cover 151 P0 and 149 P1 prompts across 297 groups. Of 200
singletons, 199 were Pass. The recording reached its 300-step cap. **Exclude
the game.** Replay here verifies the transcript and the bot's actions on its
menus. Replaying the underlying gorge transitions needs the pinned engine
and its external Forge corpus.

## Matched position and legal continuations

The recording uses the gorge adapter at the pinned Spellbench revision,
gorge 26257e0, the exact pool and rules IDs in the witness, a visible Burn
mirror, London with one mulligan each, P0 starting and no extensions.
The adapter's source revision field is null. The recorded engine has manual
mana activation. At turn one, both seats see a forced pass in upkeep and
again in draw. P0 then has six cards, both libraries have 54, life is 20–20
and there is no stack or battlefield.

The [Kernel test](../mtg-kernel/src/agent_bridge_v1/gorge_prefix_tests.rs) starts at Untap with both
compiled 60-card Burn lists, P0's six visible cards and two different private
fillings of the other hand and libraries. It uses a FastActorSessionV1
V3 fixture with the default priority filter, reading P0's V6 observation
and legal menu through the V4 encoder. The first policy step is in Main1.
Compare the hand,
battlefield, tapped and summoning status, life, mana, land use, zone counts,
active and priority seats and empty zones. Both views report no known
cards. Neither carries the private London bottom-card history. Resolve a source
against the entire current object reference before comparing zone and ordinal.
The test checks all rows independent of their order and replays the first two
choices from a saved session. The hand indices below start at zero.

| gorge step | Recorded options | Answer | Expected Kernel menu difference |
| --- | --- | --- | --- |
| 10 | Pass or play hand 0, 2 or 5 | play 0 | none |
| 11 | Pass or tap the new Mountain | tap | also cast Faithless Looting directly from hand 2 |
| 12 | Pass or cast Faithless Looting with the floating red | Pass | none |

The separate Kernel branches take the direct cast and the tap-then-cast
route and check one tapped Mountain, no mana left and the spell committed
while still in the first main phase.
The recorded gorge player passed at step 12. An automatic cast on gorge is
outside this recording. A source's zone change retires its earlier reference.
The only mana choice is red. The gorge activation leaves the color field
empty and Kernel spells it out. Likewise gorge says normal cast while
[Kernel's v2 adapter](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/integrations/mtg_kernel/kernel_semantics_v2.py)
emits a null method. These are scoped semantic matches. The Rust test stops
at the native boundary, before v2 serialization. It does not reconstruct
London choices, a known bottom card from private history, full rules state,
identical deals or all fields of an observation.

## Next unrated check

The first shared Standard lists RG and UB have matching contents, but the
ordinary Kernel v2 server accepts only Pauper. Use the three exact v2 deck
IDs for Burn, Rally and Wildfire from the witness. The public Kernel catalog
expands The Modern Age to its two faces. The remaining CawGates difference
is three copies of Lórien Revealed. Spy differs on four Sagu Wildling
names and one Troll of Khazad-dûm. Keep both out.

For a small check fix Burn versus Rally, two games per engine with decks
swapped across seats and P0 starting. Use independent committed game
identities under v2 §11.6. A numeric seed is insufficient to match positions.
Use the same [arena uniform v2.0.0](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/python/spellbench/builtins/uniform.py)
on both seats with configured seed 0, no model, no search and no extensions.
That implementation uses SplitMix64. Use visible opposing lists, actor-only
views, host-assigned starts and no mulligans. Pin the ordinary
[Kernel v2 adapter](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/integrations/mtg_kernel/kernel_engine_v2.py)
with engine autopay and the
[gorge adapter](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/gorge/README.md)
with `-auto-pay`. This adds ordinary atomic casts, while triggered payments
remain interactive. Record that asymmetry and keep counts by prompt kind.

Before running, bind both binary hashes, the licensed corpus and registry,
engine and bot profiles, run commitment and qualified host. Use one worker,
120 s for startup and engine step, 60 s for game start and each decision,
600 s bank and 2 s increment. Stop at 10,000 groups, 100,000 steps, 500
seat decisions per turn, 4,999 decisions or 49,999 steps per seat per game.
Retain four attempts including any failure, with both ordered menus, selected
semantics, observed endings and per-engine digests. Replay each same-engine
transcript. Count only natural outcomes with legal steps and matching digests.
Separate caps, forfeits, projection refusals, timeouts and replay failures.
Any exclusion leaves an incomplete check. No ratings or strength estimate.

Retraining a common architecture requires comparable observation and
decision coverage and matched training budgets. Identical checkpoint
transfer additionally needs a frozen vocabulary, parameters, matching
numeric outputs and a bijection to live actions. A rated board separately
requires the existing qualification, visibility, pairing, resource and
publication gates, including [#348](https://github.com/jackmaiorino/spellbench/issues/348),
[#349](https://github.com/jackmaiorino/spellbench/issues/349),
[#364](https://github.com/jackmaiorino/spellbench/issues/364) and
[#368](https://github.com/jackmaiorino/spellbench/issues/368). This fixture
does not change any board, policy or default.
