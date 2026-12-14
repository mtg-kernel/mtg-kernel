# Offline deck checks

Use these tools from the repository root. They report whether a submitted
list meets the checks below using the facts you supply. Each tool runs
offline. A successful check does not establish that the engine can play the
deck or that a policy can use it.

| Format | Entry point | What to supply |
| --- | --- | --- |
| Commander | [Registration](commander_registration.py) | One or two commanders, main deck and dated English card facts. The [seven preconstructed decks](../../data/formats_v1/commander/README.md) include a replay and card matching example. |
| Standard Brawl, Brawl, Duel Commander, Pauper Commander, Oathbreaker, historical MTGO Commander 1v1 | [Singleton variants](singleton_variants.py) | A deck, card facts and a format-specific eligibility snapshot for the same date. The module documents role restrictions and optional zones. |
| Arena Standard, Pioneer, Historic, Timeless, Alchemy and historical Explorer | [Arena import](arena_constructed.md) | An English export, match type, date and Arena eligibility facts. Missing facts give an unresolved result. |
| Booster Draft, Pick-Two Draft and Sealed | [Limited registration](limited_registration.py) | An eligible pool and one or more builds per match. A completed Foundations draft can supply the pool for one seat. |

## Run the included examples

Check the pool and first game of a Sealed match. The tool assigns the
unused pool cards to the sideboard and reports added basic lands.

```sh
python -m tools.formats_v1.limited_registration --format sealed --pool tools/formats_v1/examples/dom_sealed_pool.dck --match tools/formats_v1/examples/dom_sealed_main.dck
```

Compare the Commander lists against the three catalogs at the current
Git revision. This counts exact English names and copies.

```sh
python -m tools.formats_v1.commander_decks coverage
```

Run all registration tests, including the failure cases.

```sh
python -m unittest discover -s tools/formats_v1
```
