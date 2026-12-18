# Measure a registered opening before policy advance

The [paired study](https://github.com/mtg-kernel/mtg-kernel/issues/1235)
needs to detect a wrong deal even when both arms produce the same error.
The [reference check](https://github.com/mtg-kernel/mtg-kernel/blob/011109c1e0250f2e212a2402bf21d648f42159be/docs/research/paper_paired_ppo_settings_v1.md#check-the-actual-openings)
derives the expected hands and libraries independently. This API measures
the game that will actually be played.

## Trusted caller

Call `episode.start_with_opening_receipt_v1()?` on an
[`ExpandedEpisodeV1`](../mtg-kernel/src/expanded_deck_training_v1.rs).
Keep the returned session for the game. Save the receipt alongside that
game's private evidence. A second reset cannot attest to the first one.

Use ordinary preboard 60/15 episodes. Omit optional priority, mulligan,
rules, deck format, history, stack cap, search, opponent kind and prefix
settings. The usual registration and episode checks still apply. A fixed
opponent can be named as metadata. This start loads no weights and
selects no actions. It neither limits the caller to the nine development
lists nor verifies the identity of a model that eventually acts.

* `deal_sha256` covers the two hands in draw order and the two libraries
  next draw first, immediately after seven alternating rounds of draws.
  Encode card definition IDs as compact decimal JSON arrays in physical
  order, `[[p0_hand,p0_library],[p1_hand,p1_library]]`. Hash those bytes
  without a newline. The [reset](../mtg-kernel/src/rl_session.rs) computes
  this before advancing to the first decision. The ordinary and Cube
  constructors take no receipt and execute no new hashing.
* `deal_seed`, `starting_player` and `learner_seat` identify the requested
  schedule entry. Native seats are integers 0 and 1. Convert them to
  `p0` and `p1` for the analysis export. The starting seat is checked
  against the game at the capture point. Bind the actual policies separately.
* `episode_sha256` hashes the entire episode as serialized by this build
  with `serde_json::to_vec`. This includes labels, supplied list order,
  seat assignment and limits. Two equivalent sorted deals can have
  different episode hashes. Preserve the exact episode and build for replay.

The digest covers both players' hidden information. Never include it or
the deal seed in observations, scores, policy inputs, search keys or a
public game stream. Keep replay and evidence handling within the trusted
harness. These values can check consistency, but cannot authenticate who
produced an export. The study still needs a qualified launcher and separate
execution authority.

## Check with public fixtures

Run `cargo test --release --locked -j 1 -p mtg-kernel --lib opening_receipt_v1`
in the default Pauper build. The [tests](../mtg-kernel/src/expanded_deck_training_v1/opening_receipt_v1.rs)
use repeats 0 and 1 of Burn versus Rally and repeat 0 of the Affinity
mirror in both seat assignments. They compare the ordinary start, the
opening digest, the first view and legal rows for Burn and Rally, and
check the seat binding even when a mirror repeats the physical opening.
These are reset checks. They make no claim about game completions,
playing strength, or historical training receipts.

To reproduce the five expected digests with the [Python reference](../python/tools/environment_randomization_v2_reference.py)
and the registered lists, run this from the repository root with Python 3.11
or newer. The seeds are from the [development schedule](https://github.com/mtg-kernel/mtg-kernel/blob/011109c1e0250f2e212a2402bf21d648f42159be/python/tools/paper_paired_ppo_v1.py#L128-L140).

```python
import hashlib, json, sys
from pathlib import Path

sys.path.insert(0, "python/tools")
import environment_randomization_v2_reference as env
import nine_deck_baseline_v1 as base

decks = base.load_decks(Path("data/runtime_decks_v1.json"))
cards = dict(zip(base.DECK_NAMES, (d["mainboard"] for d in decks), strict=True))
for a, b, root in [
    ("Burn", "Rally", 7095852784692750),
    ("Burn", "Rally", 1590968166637300),
    ("Affinity", "Affinity", 5329499723806235),
]:
    for pair in ((a, b), (b, a)):
        hands = []
        for owner, name in zip(("p0", "p1"), pair, strict=True):
            seed = env.derive_seed(root, owner, "initial-library-shuffle", 0)
            order = env.permutation_for(seed, cards[name])
            hands.append([order[:7], order[7:]])
        raw = json.dumps(hands, separators=(",", ":")).encode()
        print(pair, root, hashlib.sha256(raw).hexdigest())
```

## Check every public development opening

The default Pauper test `opening_receipt_v1_all_registered_deals_reach_an_actor_menu`
runs with the same command above. It uses the returned sessions for each
check. It loads no opponent and answers no decisions.

* Compare the ordered nine registrations including labels and sideboards
  with the [Python registration loader](../python/tools/nine_deck_baseline_v1.py).
* Compare the requested learners, measured starting players, seed order and
  matchup names with `panel_sha256.basilisk2` in the [plan](../python/tools/paper_paired_ppo_v1.py).
  Basilisk 2 names the development schedule only. Changing every starter
  preserves all the opening card digests, so the schedule needs a separate check.
* Compare all 1,944 native post-deal digests with the independent
  [reference](research/paper_paired_ppo_settings_v1.md#check-the-actual-openings).
  There are 1,836 distinct openings. For the 108 mirror pairs, require the
  acting seat and the whole first [player graph](native_actor_graph_v1.md)
  to stay the same when the requested learner seat changes. For every entry,
  require a live graph row for each option on the first menu.
* Check the 16 positions where the first choice is a cleanup discard.
  In zero-based entry 533, Spy starts against Affinity. Neither the
  starter's seven nor the second player's eight after drawing include a
  land, Lotus Petal or Land Grant. Automatic passes reach the second
  player's cleanup. All eight hand occurrences must be selectable. The
  [actor graph](native_actor_graph_v1.md) checks the private hand partition.
  The trusted opening receipt still covers seven cards per hand.

The graph checks the current Kernel interface. The historical PPO port
uses a different encoder. The digest excludes model identities and actions.
A good first menu establishes neither support for later choices nor a legal
natural result. No held-out lists, ratings or policy scores enter this check.
