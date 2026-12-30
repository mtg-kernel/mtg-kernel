# Offline Arena Constructed checks

From the repository root, run a structural import of a [December 7, 2026 ranked Standard list](https://magic.gg/decklists/traditional-standard-ranked-decklists-december-7-2026).
The [anonymous Mono Green Landfall transcription](https://www.mtgcontent.com/decks/cmxdy7b1e1ngop3be65qg96ss)
supplies the 60 main and 15 sideboard cards. It provides no metagame share estimate.

```sh
python tools/formats_v1/arena_constructed.py tools/formats_v1/examples/arena_standard_landfall_20261207.txt --format standard --mode bo3 --as-of 2026-12-07
```

The command prints JSON and returns 1 because eligibility facts are absent.
Supply `--facts snapshot.json` for a decision. Exit 0 means legal under those
facts. Exit 1 covers illegal or unresolved lists, with reasons in `eligibility`.
Exit 2 indicates a bad export, invalid context or malformed input file.
The library entry points are `parse_arena(text)` and `import_arena(text, format_name=..., mode=..., as_of=..., facts=...)`.

## Input

Use English Arena text with a `Deck` heading, optional `About` and `Name ...`
preamble, and optional `Companion` and `Sideboard` headings. Use one positive
quantity and exact name per line. Blank lines have no section semantics.
A trailing `(SET) 123` identifies a printing and is discarded. This checks
names, not ownership or the availability of a specific cosmetic printing.
`maindeck`, `sideboard` and `companion` are disjoint lists of copies represented
as `{"name": "...", "count": 1}`, grouped by exact name in first-seen order.
When the chosen card also appears in Sideboard, Arena's repeated designation
counts once. Use `--separate-companion` when every sideboard occurrence is an
additional physical copy. The companion always uses one sideboard slot.

A minimal test snapshot for a deck containing only Islands looks like this.

```json
{
  "format": "standard",
  "mode": "bo1",
  "as_of": "2026-12-07",
  "source": "example only",
  "cards": {
    "Island": {"arena": true, "variant": "tabletop", "status": "legal"}
  }
}
```

- Bind facts to the exact format, match mode and effective Arena date. Record
  provenance in `source`. Optional CLI `--source` labels the deck separately.
- For every exact name supply `arena` (available for deck construction), the
  exact `variant` and its `status` in that pool and mode including rotation,
  bans and active versions. Use `legal`, `not_legal`, `suspended`, `banned`
  or `restricted` (Timeless only). Omit unknown names. No rules database is
  bundled. A tabletop card can be missing on Arena, including in Pioneer.
- Use `tabletop`, `rebalanced_tabletop`, `digital` or `rebalanced_digital`.
  Supply only the active version as eligible. Digital cards can be updated
  in place. A tabletop rebalance needs the exact `A-` name. Never strip the
  prefix or split a DFC to populate facts. Mixed front/full or original/prefixed
  names cannot pass. Use one canonical spelling per identity throughout,
  including interchangeable names that the importer cannot infer.
- Four copies across all sections by default, unlimited for basic lands.
  Optional card field `copy_limit` accepts a positive integer or `"any"` for
  explicit card-text exceptions. Restricted cards always have limit one.
- The checker handles Yorion's 80-card requirement. For other chosen companions,
  after checking their condition independently, provide `companion_for` on
  that card, a map of exact maindeck names to quantities for the approved
  starting deck. Missing or stale approval leaves the condition unresolved.
- Optional `--catalog` and `--modeled` each take a JSON array of exact names.
  Each reports matched and missing names separately, or null when omitted.
  Neither affects eligibility. Gameplay remains unevaluated. No games run.

## Match rules and scope

The checker covers ordinary `bo1` and traditional `bo3` match lists from
[Explorer's April 28, 2022 launch](https://magic.wizards.com/en/news/mtg-arena/mtg-arena-state-game-streets-new-capenna-2022-04-21).
It makes no claims about event-specific pools or live queue availability.

- [Standard](https://magic.wizards.com/en/formats/standard) and
  [Pioneer](https://magic.wizards.com/en/formats/pioneer) follow tabletop
  versions. Use `explorer` before the [May 10, 2025 change](https://magic.wizards.com/en/news/mtg-arena/announcements-may-5-2025)
  and `pioneer` from then on. Keep historical facts separate.
- [Historic](https://magic.wizards.com/en/formats/historic) and
  [Alchemy](https://magic.wizards.com/en/news/mtg-arena/mtg-arena-state-game-alchemy-2021-12-02)
  allow digital cards. [Wizards reverted tabletop rebalances](https://magic.wizards.com/en/news/mtg-arena/state-of-the-formats-2026)
  across formats on September 22, 2026 and announced Alchemy's retirement
  for February 2, 2027.
- [Timeless](https://magic.wizards.com/en/news/mtg-arena/introducing-timeless-a-new-mtg-arena-format)
  launched December 12, 2023 with original tabletop cards and current digital
  versions. Use dated [restriction facts](https://magic.wizards.com/en/news/announcements/banned-and-restricted-november-30-2026),
  including Vampiric Tutor from the applicable update.
- Main deck minimum 60, [Arena client maximum 250](https://draftsim.com/mtg-deck-size/).
  Sideboard maximum 15 including the [chosen companion](https://magic.wizards.com/en/news/feature/ikoria-lair-behemoths-mechanics-2020-04-02).
  [Best-of-one returned to 15 on February 3, 2026](https://magic.wizards.com/en/news/mtg-arena/announcements-february-2-2026),
  superseding the Historic overview's seven. For [earlier best-of-one matches](https://magic.wizards.com/en/news/mtg-arena/mtg-arena-state-game-strixhaven-school-mages-2021-04-07)
  submit the active seven or fewer. The importer never guesses which cards
  were active in a saved 15-card board.
