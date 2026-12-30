# A target choice shared with an archived XMage view

The [five X4b recordings](spellbench_trace_eligibility_v1.md) have no
eligible Kernel position. A separate [public XMage callback](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/xmage/tests/stack-text/temporary-effects-public-replay.json)
gives [Spellbench #369](https://github.com/jackmaiorino/spellbench/issues/369)
a narrower comparison. The player must pick a target for Heartfire Immolator
before sacrificing it. The creature can target itself.

## Reproduce the comparison

From this Kernel checkout, use Python 3.11 or later and a local checkout of
[Spellbench at 676ce9a12](https://github.com/jackmaiorino/spellbench/tree/676ce9a1260d742d914bf62ff3e9c759d5cb231a).
The reader checks the source bytes, then uses only the three visible
resolution snapshots and the acting player's decision. No deck, hidden
assignment, recorded policy choice or later outcome enters the comparison.

```sh
python -I -B python/tools/paper_xmage_activation_v1.py path/to/spellbench
cargo test --locked --release -j 1 -p mtg-kernel --features limited-fdn-fixtures --lib xmage_activation_views_targets_and_kernel_continuations
```

The [reader](../python/tools/paper_xmage_activation_v1.py) requires exact
agreement with the [normalized record](../data/paper_v1/xmage_activation_v1.json).
SHA-256 of stdout without its line ending is
`abf6fe3a7c61791b7ea849f6d29905a6ec70047dcc92f44daf6e9d7e8ee476a8`.
It resolves each reference by occurrence before dropping opaque IDs.
The final targets must be unique by controller and name in this fixture.
It preserves menu order and refuses extra or missing targets. This rule
would need a richer mapping for two copies with the same name.

## What to check

The original callback is turn nine, precombat main, P0's step 97.
[XMage's own check](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/xmage/tests/stack-text/PublicReplayEffectsCheck.java)
also tests the two temporary power changes.

| Visible point | Immolator | Spectral Sailor | P0 hand / library | Stack from bottom |
|---|---|---|---|---|
| Prowess has triggered | 2/2 | 1/1 | 2 / 29 | Fleeting Distraction targeting the Sailor, prowess |
| Prowess has resolved | 3/3 | 1/1 | 2 / 29 | Fleeting Distraction |
| Distraction has resolved | 3/3 | 0/1 | 3 / 28 | Empty |
| Elementalist Adept has entered | 3/3 | 0/1 | 2 / 28 | Immolator activation awaiting a target |

The [native test](../mtg-kernel/src/engine/xmage_activation_tests.rs)
starts in a synthetic main phase with the Limited full-pool observation.
A setup cast attaches Imprisoned in the Moon to a Mountain. The fixture
untaps the lands and places the other initial cards. It runs Distraction,
the prowess trigger and the draw, then uses the enchanted land's colorless
mana and an Island to cast the newly drawn Adept. The regular rules generate
the mandatory target menu. The ordinary V2 view cannot represent the
Moon effect. Kernel keeps the announcement separate until costs commit,
so the comparison appends the public Spellbench announcement to the stack.

Each row checks the acting and active seats, priority, phase, life totals,
hand and library sizes, own hand, graveyards, empty pools and exile,
battlefield names with multiplicity, taps, power and toughness, attachments
and stack roles, sources and targets. Two different fillings of both hidden
libraries and the opponent's hand must give the same projections and the
same target actions. The test compares the source and target references in
the live policy menu against the announcement and battlefield. The rows are
P0's Immolator, P0's Adept and P1's Sailor, in that order.

**After selection, only Kernel supplies evidence.** Each branch must tap
Swiftwater Cliffs, spend the red mana once, sacrifice the source and
capture its 3/3 characteristics. With itself as target, the Immolator
has already left. With either other target, that creature dies. The test
requires the same final state after restoring the pending choice and
applying the corresponding rules action directly.

This is a comparison of selected fields and one menu. The synthetic
position does not reconstruct turn history, a legal forty-card deal,
all keyword or timing fields, or the complete observation. It cannot
establish identical future play, policy scores, weight transfer, or
eligibility for an XMage versus Kernel match. There is no rating or
playing-strength result.
