# The start of a Vintage training game (v1)

`"opening": "vintage-london-v1"` in a training episode makes the game start
like a real Vintage game and lets FlatV9 show phased-out permanents. It exists
only in builds with `eternal-fixtures`. Every other opening, and every episode
without one, keeps its bytes, states and numbers. A later change of anything on
this page needs a new value, not a new meaning of this one.

## What an episode needs

- `cube_flat_action_contract`, `flat_v9`, `deck_format: "limited40-v1"` and
  `priority_windows: ["engine-windows-v1", "engine-windows-v1"]`.
- `mulligan_modes`, as for `london-v1`: the learner's seat is `learned`, a
  frozen opponent may be `keep_seven`.
- `hand_knowledge_by_name_v2` is optional.
- No reset start and no search opponent, as for `london-v1`.
- **All or none.** If one episode of a run file, a collection or an update has
  this opening, every episode must have it. One forgotten line would otherwise
  train a list without its companion, and nothing would say so.

## The start

The deal, the seeds and the London mulligans are those of `london-v1` with
engine windows. Right after the deal, before the first decision:

1. **Companion.** A sideboard card whose companion condition the main deck
   meets starts face up in exile, and both players see it. It is derived from
   the episode's selected lists. If two different cards qualify, the run file
   is refused before any game. A companion card whose condition isn't met is an
   ordinary sideboard card.
2. **Cards outside the game.** All other sideboard cards of both seats, with
   further copies of the companion. Only their owner's effects find them.

Neither step draws a random number. The native Eternal opening is not used, so
a Leyline in a main deck is still refused. Chancellor of the Annex needs
nothing here: the engine asks in the first upkeep.

## Serum Powder

The offer comes before each mulligan choice of a hand with a Serum Powder. A
learned seat gets two ordinary option rows with the card as their source. Row 0
goes on to the mulligan choice, row 1 exiles the hand and draws as many cards.
A `keep_seven` seat declines without a decision. A `london-v1` game still stops
at such an offer.

- The rows have no pregame mark (state column 89), and the keep offset doesn't
  touch them. The export for the Python reference leaves out both London facts.
- `pregame_advantage: terminal_v1` counts the offer as a pregame decision.
- The opening record counts offers in `exposed_pregame_decisions` and has one
  more field, `serum_powders_used`, with one number for each seat.

## Phased-out permanents

Before FlatV9 reads an observation, each phased-out permanent moves to the end
of the public exile list with its card record unchanged. Its row is in the
exile group and has the zone battlefield. No other row has both. Abilities,
targets and attachments that name it still find it. A trigger that waits for its
order or target is read as if its phased-out source were gone. FlatV9's
contract, columns and digest stay the same.

While a permanent is phased out, its entry stamp is kept, so it doesn't read as
newly entered when it returns.

## What stays refused

- Phased-out permanents in every other session, in the entity graph and in the
  search, also when those start from a Vintage game.
- The Cube panels refuse this opening.

## Known limits

- When Karn, the Great Creator looks outside the game, the rows show only the
  number of each option, not its card.
- A game with this opening can be exported for the Python reference. That
  comparison covers the start, Serum Powder and phasing, but not choices among
  cards outside the game.
- The opponent sees Chancellor of the Annex for one step before its owner
  decides, also when the owner declines. That is the engine's rule in every
  game.
