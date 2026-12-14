# Kernel direct actor graph v1

An opt-in input to a policy, scoped to [#1233](https://github.com/mtg-kernel/mtg-kernel/issues/1233)
and [#1234](https://github.com/mtg-kernel/mtg-kernel/issues/1234). Profile
`kernel-direct-actor-graph/v1` is separate from the frozen Flat encoders.
It changes no default driver, game rules, payment settings or checkpoint format.

## A decision in session order

1. Keep the complete `FastActorDecisionV1` from the live session.
   Call `session.actor_graph_v1(decision)` for that decision. The session
   validates it using the V4 player-view path and supplies an ObservationV6
   and the ordered frozen-source action semantics. Only this input reaches
   graph construction. Refusal of any action rejects the whole request.
2. Pass the resulting `record` and `live_rows` to the [direct reader](entity_network_v1.md).
   Gate by profile before combining inputs. One score corresponds to one
   original menu position. The sorted `policy_node` array is the **set** of
   admissible entities. Its order may differ from the live option order.
   A Boolean maps menu positions to the false and true logit columns instead.
3. Use the chosen **menu position** with the original session binding.
   Always leave the downstream binding and legality checks in place. A graph
   grants no authority to submit a move. Discard it once the decision changes.

For a trusted producer that already separates trigger picks, call
`trigger_graph_v1(&view, &prefix, &remaining)` with its acting-seat V5 view.
The two index lists must partition the first acting player's group, with two
through seven original occurrences and at least one remaining. A pick refers to
an original occurrence even when two abilities look alike. The returned rows
follow the supplied remaining list. Each pick changes the prefix in the caller.
Only the producer can validate the menu against the live game and commit an
order. This helper cannot intercept or shrink the legacy permutation menu.
The V5 trigger input lacks all V6 extensions, including historical sources,
cast-object costs, queued and pending Ward payments, creature costs and
library-search state. This path cannot encode those facts or apply V6 checks
on them. Use it only when the model can work without those fields.

## What the graph can represent

* There is one root, one player node per seat and one decision marker.
  Mana, life, turn, counts, public dungeons, current priority and active
  player are features. Each object resolves against its full visible reference
  on this decision. Its arena number and zone-change count serve lookup only.
  An earlier reference cannot silently bind to an object that re-entered play.
* Static facts use the matching compiled card database. These include name,
  printed types and subtypes, mana value, generic, X and colored costs, and
  number of printed activations. Legal activated abilities have individual
  source and index links. A granted activation carries the exiled donor and
  printed ordinal. This is a subset of the rules text, with Kernel-specific
  labels. It cannot reconstruct a different engine's ability text.
* Permanent features include effective stats, keywords, counters, chosen color,
  attachments and goad. Continuous effects carry duration, relative visible
  timestamp order, source where known, affected entities, and modifications.
  Public stack occurrences remain distinct even when they have the same source.
  Targets and Ward payments use the current public stack index. Raw stack IDs
  are excluded. Paid references, modes, cast method and target order are kept
  where available.
* The hand comes from the acting seat. Remembered hand names and known library
  cards come from that viewer's knowledge rows. These are facts with multiplicity
  and known positions, never live target handles. Each graph is rebuilt from
  the current view. A full shuffle removes invalidated positions through the
  engine's ordinary knowledge transition. There is no persistent identity or
  cross-decision history reconstruction in this profile.
* Priority abilities, target and cost picks, amounts, option and color choices,
  Boolean choices and inclusion scans have separate mappings. A selected
  blocker points to its attacker, including assignments made on earlier
  attackers. The edge carries the blocker's ordinal for that attacker.
  Repeated facts across the two partial views count once. Committed blockers
  also retain their order for damage assignment. The current pair is marked
  separately. Selected trigger occurrences retain order and cease to be legal
  rows. The vocabulary must include the required ordinal labels. Unseen
  labels share the reference scorer's unknown row and can lose order.
* On an ordinary discard down to seven in cleanup, the target head scores
  the acting player's remaining hand cards in live menu order. Copies with
  the same name have distinct nodes. Previously chosen cards stay in the
  hand until the last pick. Each gets an ordered `DiscardPicked@i` edge and
  leaves the menu. The graph requires the full private partition, the
  remaining count and an exact match to the menu. It refuses any visible
  resume source, nonempty stack or pending cast, activation or effect.
  `CleanupDiscard` describes the visible decision. The [observation](../mtg-kernel/src/rl.rs)
  maps several resume cases to `None`. An effect that leaves the same
  empty-stack cleanup position and discard count can therefore look like
  a hand-limit discard. The V5 trigger helper still refuses private picks.

This profile refuses unknown menus, multiple heads in one menu, duplicate
candidate rows, incorrect observation versions or database identity,
unresolvable references, conflicting labels on one ordered pair and integer
overflow. It also rejects decision-local library searches, known face-down
identities, player loss or an empty-library draw flag, stale historical sources,
structured creature options, selected-creature costs and unsupported
extensions such as staged Escape, restricted mana, public shroud, alternate
turn schedules and planeswalker ledgers. See the checks in
[position.rs](../mtg-kernel/src/actor_graph_v1/position.rs) and
[actions.rs](../mtg-kernel/src/actor_graph_v1/actions.rs) for the full admitted
subset. Even a legitimate stack source or target can be refused after a zone
change, for example when an ability sacrifices its source. Engine scheduler
bookkeeping and a complete history of previous turns
are outside the input. A collector should report refusals with profile and
decision kind before proposing a training pool. Do not silently discard
unsupported games or fill in hidden facts.

## Reproduction and limits

The [shared examples](../data/actor_graph_v1/public_cases_v1.json) record
nine complete column sets and their original menu mappings. They cover
priority, two different revealed tops, player targets, Boolean, amount,
duplicate triggers, two stack occurrences and a partial block. The miniature
block keeps the three relevant combatants from the first
[V8 example](../data/flat_policy_v8/blocker_parity_fixture_v1.json). Several
menus deliberately use a Forest as a placeholder source, including two stack
rows. They test the representation only. No inference about their game legality
is intended.

Run the Rust tests in the default Pauper build and the Python tests in the
project environment.

```sh
cargo test -p mtg-kernel --lib actor_graph_v1
PYTHONPATH=python:python/tests python -m unittest test_native_actor_graph_v1
```

Rust also tests live priority in both seats, private and observed looks, real
shuffles, stale decisions and incarnations, actual Ward triggers and all four
untrimmed partial-block inputs, including temporary haste. The Python tests
read the same columns, check the ordered assignments and run the five heads
alone, in batches and after refreshing weights. The numerical limits are those
of the [reference tests](entity_network_v1.md). These checks do not establish
XMage graph equality, checkpoint transfer, campaign coverage or game strength.
