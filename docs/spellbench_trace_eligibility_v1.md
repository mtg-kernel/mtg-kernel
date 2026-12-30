# Choosing positions for a two-engine comparison

For [Spellbench #369](https://github.com/jackmaiorino/spellbench/issues/369) and
[Kernel #1236](https://github.com/mtg-kernel/mtg-kernel/issues/1236). These are
offline fixture checks. No games were launched, rated or selected by outcome.

## Can the published positions be reused?

In a checkout of Kernel, give the checker a local checkout of
[Spellbench at 676ce9a12](https://github.com/jackmaiorino/spellbench/tree/676ce9a1260d742d914bf62ff3e9c759d5cb231a).
Python 3.11 or newer suffices. No agent package, network or JAR is required.

```sh
python -I -B python/tools/spellbench_trace_eligibility_v1.py path/to/spellbench
```

**Expected exit 1.** The JSON report is valid, but no recorded Standard
observation passes the necessary name check. Exit 0 would identify at least one
observation to investigate. Exit 2 means verification failed. With Kernel
inputs from `b04ee4ca5`, SHA-256 of stdout without its line ending is
`34a4461e3fc9ccfb498826ff48d9d413043aa6b495301e24abdd84c718528e5c`.
The checker hashes the index, each transcript and the catalog with LF endings.
It recomputes the five [v2 engine traffic chains](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/spec/SPELLBENCH_PROTOCOL_V2.md#L1241-L1255)
and checks each seat's decision, step counters, menu, bot response and submitted
semantic echo. This verifies consistency of the recorded choices without
asking an engine to regenerate them.

Two separate datasets are involved.

* **The intended decks match.** The X1 deck files, X5 catalog and Kernel
  [Standard fixtures](../data/standard/magezero_v1/decks) agree after the
  [documented face expansions](../python/tools/compare_standard_catalog_v1.py).
  The mainboards are 60 cards each. The script checks the complete canonical
  deck identifiers for Standard16-RG and Standard16-UB.
* **The five public [X4b transcripts](https://github.com/jackmaiorino/spellbench/tree/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/xmage/tests/x4s2/goldens) use other decks.**
  XMage reports source `004913a4fd8e2455f8dfcbcd73a15c568a56bcc2` and automatic
  payment. All five games ended naturally. All 584 seat observations (297 for
  seat 0 and 287 for seat 1) include a card name outside Kernel's Standard
  registry. Across the five recordings, the missing names are Air Elemental,
  Colossal Dreadmaw, Craw Wurm, Curate, Hill Giant, Serra Angel and Shivan
  Dragon. The FDN registry also yields zero complete views and cannot stand
  in for a Standard build. Count only `card_name` fields within the acting
  observation. Do not scan the deck list for this test or substitute other cards.

## Why equal seeds can diverge

The [uniform bot](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/python/spellbench/builtins/uniform.py#L57-L78)
draws an index for every prompt, even when the only answer is Pass. Hold the
recorded menus and their order fixed. For each game and seat, start two
SplitMix64 streams with the recorded agent seed and configured seed 0.
Advance the first at every prompt. Advance the second at every prompt except a
singleton Pass. Keep the four other singleton prompts in both streams.

| Recording | Game decisions | Prompts | Pass only | Multiple options | Different index | Different action kind |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Library bottom | 137 | 138 | 120 | 17 | 11 | 6 |
| Library top | 81 | 83 | 62 | 21 | 10 | 3 |
| London bottom | 192 | 194 | 176 | 18 | 5 | 5 |
| Scry | 77 | 83 | 62 | 21 | 9 | 5 |
| Surveil | 80 | 86 | 70 | 13 | 7 | 1 |
| Total | 567 | 584 | 490 | 90 | 42 | 20 |

Here a game decision is one complete per-seat group. A group can span multiple
prompts. The final two columns count only prompts with multiple options.
Four recordings share game index 0 and the same two agent seeds. Only Library
bottom uses game index 3. These counts describe this fixed set of menus.

Once a seat skips its first forced Pass, its two streams use different draw
positions for the rest of the recording. That affects 80 of the 90 multi-option
prompts (17, 21, 8, 21 and 13 in table order), regardless of the initial seeds.
The draws happen to select the same index on 38 of those 80 prompts.
Different indices can select identical-looking copies. A change of action kind
is a stricter distinction. These are hypothetical samples from fixed menus.
The archive used scripted bots. Neither hypothetical trajectory was played and
the later menus could change after the first different move. This calculation
does not measure a Kernel skip rate, a game outcome effect or playing strength.

## Unrated check once a common profile is available

[Kernel v2](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/integrations/mtg_kernel/kernel_engine_v2.py#L607-L637)
advertises Pauper, no mulligans, host-assigned start, automatic payment,
engine-ordered replacement and damage, and optional tracked knowledge.
[XMage v2](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/xmage/overlay/src/main/java/mage/player/spellbench/server/EngineProfile.java)
advertises Standard and FDN, automatic payment in its default profile and no
declared default assignment for replacement or damage. Neither profile supplies
a second eligible server for the other's format. The [reset check](https://github.com/jackmaiorino/spellbench/issues/369)
found that all four proposed Standard resets were refused by Kernel. The native
Standard fixtures are a separate interface.

1. Require two servers that both accept the Standard deck IDs above. Pin the
   source, runtime, adapter, hello, rules and card-pool identities. Use host
   assigned start, visible opposing deck list, no mulligan, no extensions,
   current player knowledge only, automatic payment and no search. Record
   each default that differs and stop at the first unmapped effect.
2. Run both assignments of RG and UB, each with both starting seats, on
   each engine. That gives eight attempted traces per complete deal fixture.
   Use the v2 uniform builtin at the pinned revision with seed 0, no model,
   at most 2,048 decisions and 4,096 prompts per game. Keep the same host
   clock settings in each pair. Bind the real deal and chance schedule in the
   trusted harness. No private setup data reaches a player or a public report.
3. Compare the same acting seat and legally visible history before comparing
   options. Match objects by tracked incarnation, distinguish repeated copies
   and compare complete legal continuations across grouped decisions. Record
   skipped or inserted forced prompts and any unmapped choices. A common menu
   length, candidate ID or seed alone cannot establish the correspondence.
4. Separate two questions. To check that the engines agree on a position, feed
   the same mapped legal continuation to both and stop the paired prefix at
   the first difference. To check an agent in full games, keep each server's
   actual prompts and replay each trace on its own build. Require matching
   digest, legal selections and natural ending for each successful replay.
   Report refusals, mismatches, halts, timeouts, forfeits and exclusions in
   the original eight-attempt denominator.

A comparison of independently trained instances needs matched training and
evaluation protocols. Checkpoint transfer also needs identical weights and
vocabulary, verified actor graphs, ordered option mappings and numerical
agreement. Neither supplies qualification for a rated board. Preserve the
separate [admission and publication checks](https://github.com/jackmaiorino/spellbench/issues/364).
