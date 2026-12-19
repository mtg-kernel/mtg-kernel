# Play against Basilisk 4

Open [Play](https://mtg-kernel.github.io/mtg-kernel/play/) in a current browser with WebAssembly, module workers and gzip decompression. Choose your deck, the opposing deck and who goes first. Affinity, Burn, CawGates, Faeries, Rally and Spy are available to both players. Each game uses the registered main decks and a fresh deal. Games are untimed and unrated, with no sideboarding, search or suggestions.

On iPhone, open the page in Safari and use Share and Add to Home Screen. On Android, use Install or Add to Home Screen in your browser menu. The first visit needs a connection. When the service worker has finished caching the game files, the same browser can reopen Play offline while the files remain available. Installation is optional. An installed app and a browser tab may have separate storage.

## Playing

- Inspect your opening hand. For a London mulligan the engine deals seven, then asks you to put cards on the bottom before the next keep decision.
- Tap a card for its rules and choices. Highlights indicate that the current menu mentions that card. Short codes such as `c2` distinguish identical copies for this decision only.
- Swipe through each row or tap the hand heading for a grid. Tap either player or the stack icon to inspect graveyards, exile, known cards and stack targets. The stack lists the top item first. Use Recent changes to compare life totals and public zones between your decisions. The game rebuilds the list on resume. It can omit actions that resolved between prompts.
- Tap Actions for the engine’s legal choices. Tap a highlighted card for options involving it. During combat the rows scroll to the cards in question and you can attack or block directly. A single legal choice is automatic. The optional auto-pass setting only advances when all alternatives to passing are mana abilities. Stop it to float mana.
- The game menu lets you exit or concede. An interrupted game can be resumed from the same browser, which keeps one active game and the 100 latest results. Clear history preserves the active game. Clearing site data removes both. If storage is unavailable the page warns that progress only lasts in the tab.

The service worker caches static files under the Play scope. It waits for older tabs to close before replacing a version. A changed engine may no longer be able to replay an older save. If replay fails, the game remains saved until you explicitly end it.

## Runtime

[The worker](../../site/play/worker.js) owns a separate WASI instance. It loads the model, runs the bot and saves the deal, sampler seeds, human answers and prompt digests locally. It returns player-visible choices and results to the page. The fixed human seat is P0 even when Basilisk starts. P0 gets full priority. P1 uses the native policy with its action windows, including London mulligans.

The game sends no moves to a server. As the engine and saves are local, someone with access to browser developer tools can inspect them. This is casual play. Never use local results as benchmark evidence.

[The build](build.py) checks the byte count and SHA-256 of the [public Spellbench player](https://github.com/jackmaiorino/spellbench/releases/tag/play-v1.2.1) before reading its card text and frozen checkpoint. It never executes the Windows program. The compact export retains the padding row and every card embedding in the Pauper registry. The loader restores unused rows as zeros and checks the reconstructed weights. The spectator engine retains its own separate Basilisk 3 pin.

## Build and test

Run from the repository root with its pinned Rust toolchain and Python, Node 24.14.0, npm 11.18.0 and a GitHub CLI able to download the public spectator release. Use an owned build directory. Follow host reservations and build limits where applicable.

```sh
rustup target add wasm32-wasip1
python web/play/build.py --out web/play/dist
node web/play/smoke.mjs web/play/dist --local
node --test web/play/save.test.mjs
python -m unittest discover -s site/scripts -p test_assemble.py
python web/engine/materialize_release.py
python site/scripts/assemble.py --play-dist web/play/dist --out web/play/target/site
npm ci --prefix viewer
(cd viewer && npx playwright install chromium webkit)
node web/play/browser.mjs web/play/target/site
node web/play/browser.mjs web/play/target/site webkit
```

Use `--archive PATH` to reuse a verified copy of the public ZIP or `--wasm PATH` to package a module already built from this source. Set `PLAY_SCREENSHOTS` to a scratch directory for layout evidence. The browser test also accepts the deployed Play URL in place of the assembled directory. It uses a fresh context and exercises real touch input, storage and a reload with the network disabled.

The Viewer workflow includes Decision Studio, the spectator release and Play in the same checked artifact. Only the default branch publishes it. The homepage alone can still be assembled without `--play-dist`.

Card text is supplied by the public player from Scryfall. The basilisk illustration is original generated artwork. MTG Kernel is unofficial Fan Content permitted under the Fan Content Policy. Not approved/endorsed by Wizards. Portions of the materials used are property of Wizards of the Coast. ©Wizards of the Coast LLC.
