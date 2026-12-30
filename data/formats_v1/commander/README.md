# Commander precon sample

Seven original preconstructed lists for leaders in the first 15 entries on
[EDHREC's two-year Commander ranking](https://edhrec.com/commanders), observed
2026-12-10. Selection favors reproducible published products. The ranks refer
to commanders, not specific builds. These historical lists are neither player
submissions nor average decks. No EDHREC data fetch is required.

The [MTGJSON Deck](https://mtgjson.com/data-models/deck/) exports are pinned
in [sources.json](sources.json) by filename, original reference, product date,
snapshot date, version and SHA-256 of both raw JSON and normalized UTF-8 bytes.
The download URLs roll forward. New exports may have different hashes.
Each file under `decks/` is directly usable as a registration input. Only
`commander` and `mainBoard` contribute to the 100. The importer sums printings
by exact name within each zone, preserving full multi-face names. Display
cards, tokens, sideboards, companions and maybeboards are outside those zones.

## Replay

Run from the repository root. The checked-in lists are sufficient for the
offline census. To reproduce the import, pass the individual MTGJSON files
listed in the manifest under their original filenames to `import` in one call.
Compare the generated manifest and decks to the pinned files.

```sh
python -m tools.formats_v1.commander_decks import --out replay raw/*.json
python -m tools.formats_v1.commander_decks coverage --base f4e4191a0d3405081ff449ab86f59ac2f3696cfc
python -m tools.formats_v1.commander_decks hydrate --cards cards.json --as-of YYYY-MM-DD --out facts.json
python -m tools.formats_v1.commander_registration --deck data/formats_v1/commander/decks/ElvenEmpire_KHC.json --facts facts.json
python -m unittest discover -s tools/formats_v1
```

The default base is HEAD. To check another catalog, supply its local Git
revision with --base. Use --fixtures replay to audit an import. Coverage
and hydration verify all normalized hashes before use.

For deck registration, supply an offline JSON array of English Scryfall objects with one
record per Oracle identity, preferably a small local subset. Use the date of
that snapshot. The registration checker implements the
[November 6, 2026 rules](https://media.wizards.com/2026/downloads/MagicCompRules%2020261106.txt)
and rejects older snapshots. The tool preserves the entire matching object, including face
metadata and legalities, keyed by the exact deck name. A double-faced card
can also match its exact front name. Missing or ambiguous matches fail.
The output records the input SHA-256. The caller supplies the date and
remains responsible for source freshness. Registration checks are separate.

## Exact-name results

The baseline combines the default, Standard MageZero and Eternal registries.
It has 1,587 distinct full-capability names with deck references after
excluding tokens and four prepare-only definitions. Matching is case-sensitive
without aliases, transliteration or splitting faces. Counts include commanders.

| EDHREC position | Commander | Distinct | Base matches | Base copies / 100 |
|---:|---|---:|---:|---: |
| 1 | Y'shtola, Night's Blessed | 92 | 19 | 27 |
| 2 | Edgar Markov | 88 | 15 | 27 |
| 3 | The Ur-Dragon | 87 | 10 | 23 |
| 4 | Atraxa, Praetors' Voice | 83 | 11 | 28 |
| 7 | Teval, the Balanced Scale | 88 | 16 | 28 |
| 10 | Kaalia of the Vast | 79 | 18 | 39 |
| 15 | Lathril, Blade of the Elves | 73 | 7 | 34 |

Across the sample, 58 of 496 distinct names and 206 of 700 copies match.
All seven commanders are missing from the baseline catalog. Command Tower
is missing in seven lists, Evolving Wilds and Path of Ancestry in four each.
The JSON report ranks every gap by deck frequency, then copies, then name.
These counts measure catalog presence only. Engine behavior, format legality,
Commander rules and multiplayer execution remain unverified.

MTGJSON data are distributed under the [MIT license](https://mtgjson.com/license/)
with the [upstream notice](LICENSE-MTGJSON.txt). Magic card names belong to
Wizards of the Coast. This is an unofficial research fixture.
