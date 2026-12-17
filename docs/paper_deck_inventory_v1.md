# Public deck inventory for RL

Reproduce [#1237](https://github.com/mtg-kernel/mtg-kernel/issues/1237) with `python python/tools/paper_deck_inventory_v1.py` from a Git checkout (Python 3.11+, standard library). The command writes UTF-8 JSON with LF endings to stdout. It reads only public mainboards, registries and the archived Standard session manifest. It assigns no split, reads no held-out game and does no simulation.

At [the audit baseline](https://github.com/mtg-kernel/mtg-kernel/commit/5eee10893f9430dd69727151088834546177d6be), stdout has SHA-256 `839ff0ade4aca41521894aea75b24197e023a0264aea2cc526fc95beeeccd68d`. The digest includes the registry versions. For a comparison across builds, also compare the individual deck IDs.

## Which lists can be compared?

| Public mainboards | Unique lists | Total copies | Names | Exclusive nonbasic names per list | Largest shared nonbasic multiset |
|---|---:|---:|---:|---:|---|
| [Pauper](../data/runtime_decks_v1.json) | 9 of 9 | 540 | 121 | 8 to 16 | 23 of 59, Affinity / Wildfire |
| [MageZero Standard](../data/standard/magezero_v1/README.md) | 16 of 16 | 962 | 230 | 7 to 18 | 16 of 53, MonoW / RW |

The tool rebuilds Pauper in XML row and copy order and checks the whole runtime manifest. Standard uses the checked-in decks, including all 62 cards in MonoU. Source hashes retain these differences. The separate [Spellbench v2 deck ID](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/spec/SPELLBENCH_PROTOCOL_V2.md#L73-L94) counts names in code point order after NFC normalization and the [15 explicit front-name expansions](../python/tools/compare_standard_catalog_v1.py). This comparison ignores printing, copy order and sideboards. Use the original source identities for reproducing a deal.

Every list contains at least one name absent from all its peers in the same format. Even training on every other list cannot supply a known-card holdout here. To isolate deck composition, first source other legal lists whose names all occur in the actual training union. The inventory can rule out a candidate. It cannot prove a split free of leakage from generated cards, opponents, pretraining or vocabulary construction.

The **proposed** grouping keeps exact duplicates together. For each pair remove Plains, Island, Swamp, Mountain and Forest, sum the smaller multiplicity for each shared name, then divide by the larger remaining deck size. Group at 90% or above using connected components. Two all-basic lists have no such ratio. This leaves 9 and 16 singleton groups respectively. Retain both orientations of a withheld matchup together. The research owner still needs to choose and freeze any training and evaluation split.

## What the evidence covers

| Path | Rules and terminal evidence | Visible inputs and policy | Benchmark adapter |
|---|---|---|---|
| Pauper, nine | All copies marked full in the base registry. [81 ordered resets](../mtg-kernel/tests/pauper/rl_session.rs) check the hashes and end at decision cap zero. They provide no natural-game count. | Audit each chosen policy on its actual menus. [Policy v5](../mtg-kernel/src/agent_bridge_v1.rs) cannot represent the Escape decisions staged by Terror. | Kernel v2 serves Pauper and excludes Terror. The [eight matching XMage agent kit entries](https://github.com/jackmaiorino/spellbench/issues/369) run on Kernel and supply no second rules engine. |
| Standard, sixteen | All copies marked full with the Standard extension. [Eight paired public sessions](reports/standard_completion_v1.md) each reached natural game over, had casts by both seats and replayed on the archived build. | [Frozen feature authorities](../python/tests/test_standard_feature_refusal_v1.py) reject unsupported fields such as poison and restricted mana. A successful public session alone cannot qualify a model. | Kernel v2 declines this format. [XMage catalog comparison](../python/tools/compare_standard_catalog_v1.py) matches 15 lists. MonoW differs by four Plains in Kernel versus four Cavern of Souls in XMage. Retain both originals. |

The JSON binds the [historical games](reports/standard_completion_manifest_v1.json) to their original build, deck bytes, seeds, ordered seats, casts and transcript hashes. The [current test](../mtg-kernel/tests/standard/standard_sessions_completion_v1.rs) describes the replay condition. The audit verifies archived identities only. A new engine or encoder requires separate qualification for legal continuation, visibility, row mapping and natural terminal behavior. See [#454](https://github.com/mtg-kernel/mtg-kernel/issues/454) for other formats' tensorizer coverage and [#1233](https://github.com/mtg-kernel/mtg-kernel/issues/1233) for the visibility contract.

To reproduce the other side of the Standard comparison, pass [the pinned XMage catalog](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/xmage/overlay/src/main/resources/mage/player/spellbench/catalog.json) to `python python/tools/compare_standard_catalog_v1.py path/to/catalog.json`. Expect exit 1 and the single MonoW difference. The two shared RG and UB deck IDs have regression checks in [the inventory tests](../python/tests/test_paper_deck_inventory_v1.py).
