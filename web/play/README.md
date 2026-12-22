# Play against Basilisk 4

Open [Play](https://mtg-kernel.github.io/mtg-kernel/play/) in a current browser with WebAssembly, module workers and gzip decompression. Choose your deck, the opposing deck and who goes first. Affinity, Burn, CawGates, Faeries, Rally and Spy are available to both players. Each game uses the registered main decks and a fresh deal. Play is unrated. Choose a single game or best of three, with optional on-device search.

On iPhone, open the page in Safari and use Share and Add to Home Screen. On Android, use Install or Add to Home Screen in your browser menu. The first visit needs a connection. When the service worker has finished caching the game files, the same browser can reopen Play offline while the files remain available. Installation is optional. An installed app and a browser tab may have separate storage.

## Choosing a game

- **Single** plays one untimed game. **Best of 3** keeps both decks and alternates the starting player from your Play or Draw selection. There is no sideboarding. The first player with two wins wins the match. After three games the higher score wins, and an equal score is a draw. Conceding gives one game to Basilisk. Tap **Play next game** when ready.
- Best of three is **untimed by default**. **45 min each** gives each player one bank for the whole match. Your clock runs during a decision, including when you leave the tab. Loading, replaying saved decisions and waiting between games are free. A completed automatic pass excludes its scheduled delay. Basilisk pays for its own decisions. Running out of time loses the match regardless of score.
- **Off** uses the trained Basilisk 4 policy directly. **Fast** compares tactical alternatives on simulated continuations. **Deep** looks further ahead with twice the work budget. Both use the same trained model. Search and restoring a game can take longer on slower devices.

## Playing

- Inspect your opening hand. For a London mulligan the engine deals seven, then asks you to put cards on the bottom before the next keep decision.
- Tap a card for its rules and choices. Highlights indicate that the current menu mentions that card. Short codes such as `c2` distinguish identical copies for this decision only.
- Swipe through each row or tap the hand heading for a grid. Tap either player or the stack icon to inspect graveyards, exile, known cards and stack targets. The stack lists the top item first. Use Recent changes to compare life totals and public zones between your decisions. The game rebuilds the list on resume. It can omit actions that resolved between prompts.
- Tap **Actions** for the engine’s legal choices. During combat the rows scroll to the cards in question and you can attack or block directly.
- The main button names the next stop. Tap **Combat** on the phase bar to act before attackers, or **End** to act in the end step. **End turn** passes to Basilisk’s turn and **My turn** returns to yours. The arrow offers other destinations and **Pass once**. Full control makes the single pass the default.
- A destination only passes quiet priority windows. It stops for a spell or ability on the stack, a battlefield or life change, combat decisions, other required choices, or the first decision at or after the destination. The engine skips a phase if you have no choice there. Tap **Stop** to cancel. The game menu also offers optional mana-only auto-pass. Turn it off to float mana.
- The game menu lets you exit or concede. An interrupted game can be resumed from the same browser, which keeps one active game and the 100 latest results. Clear history preserves the active game. Clearing site data removes both. If storage is unavailable the page warns that progress only lasts in the tab.

The service worker caches static files under the Play scope. It waits for older tabs to close before replacing a version, then removes the older files. If the whole browser closed first, they go on a later visit to Play, once no newer version is installing or waiting. A changed engine may no longer be able to replay an older save. If replay fails, the game remains saved until you explicitly end it.

## Runtime

[The worker](../../site/play/worker.js) owns a separate WASI instance. [The controller](../../site/play/controller.js) commits a result and the next match state in one IndexedDB transaction. It saves a timed answer before doing search, so another tab cannot flag the previous prompt. On interruption the next worker can finish that answer. The game records only one result per match, with game scores in History.

The worker loads the model, runs the bot and saves the deal, sampler seeds, human answers and prompt digests locally. It returns player-visible choices and results to the page. The fixed human seat is P0 even when Basilisk starts. P0 gets full priority. P1 uses the native policy with its action windows, including London mulligans.

[The search port](../../mtg-kernel/src/regret_census_v1/stage4a/pauper_play.rs) uses the Spellbench player’s Fast and Deep profiles. It samples hidden zones from the thinking player’s information and the public deck prior. Both candidates get the same sampled world and matched policy draws. The Fast proposal and confirmation horizons are 8 and 16 transitions with a total cap of 16,000 per game. Deep uses 16 and 32 with a cap of 32,000. Mobile finishes a fixed comparison even near clock expiry so replay is independent of the speed of a device. Elapsed time can decide a timeout but never determines which move is selected. Durations stay out of the saved decision hashes.

The game sends no moves to a server. As the engine and saves are local, someone with access to browser developer tools can inspect them. This is casual play. Never use local results as benchmark evidence.

[The build](build.py) checks the byte count and SHA-256 of the [public Spellbench player](https://github.com/jackmaiorino/spellbench/releases/tag/play-v1.2.1) before reading its card text and frozen checkpoint. It never executes the Windows program. The compact export retains the padding row and every card embedding in the Pauper registry. The loader restores unused rows as zeros and checks the reconstructed weights. The spectator engine retains its own separate Basilisk 3 pin.

## Build and test

Run from the repository root with its pinned Rust toolchain and Python, Node 24.14.0, npm 11.18.0 and a GitHub CLI able to download the public spectator release. Use an owned build directory. Follow host reservations and build limits where applicable.

```sh
rustup target add wasm32-wasip1
python web/play/build.py --out web/play/dist
node web/play/smoke.mjs web/play/dist --local
node --test web/play/save.test.mjs web/play/sw.test.mjs
python -m unittest discover -s site/scripts -p test_assemble.py
python web/engine/materialize_release.py
python site/scripts/assemble.py --play-dist web/play/dist --out web/play/target/site
npm ci --prefix viewer
(cd viewer && npx playwright install chromium webkit)
node web/play/browser.mjs web/play/target/site
node web/play/browser.mjs web/play/target/site webkit
node web/play/update.mjs web/play/target/site
node web/play/update.mjs web/play/target/site webkit
```

Use `--archive PATH` to reuse a verified copy of the public ZIP or `--wasm PATH` to package a module already built from this source. Set `PLAY_SCREENSHOTS` to a scratch directory for layout evidence. The browser test also accepts the deployed Play URL in place of the assembled directory. It uses a fresh context and exercises real touch input, storage and a reload with the network disabled. The update test serves the assembled directory as three releases. It checks which files stay stored, that the saved game resumes, and that Play works offline after each update.

The Viewer workflow includes Decision Studio, the spectator release and Play in the same checked artifact. Only the default branch publishes it. The homepage alone can still be assembled without `--play-dist`.

Card text is supplied by the public player from Scryfall. The basilisk illustration is original generated artwork. MTG Kernel is unofficial Fan Content permitted under the Fan Content Policy. Not approved/endorsed by Wizards. Portions of the materials used are property of Wizards of the Coast. ©Wizards of the Coast LLC.
