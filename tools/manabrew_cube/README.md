# Manabrew Cube pod

One human drafts three 15-card packs with seven local seats, builds a 40-card deck and plays three single-game Swiss rounds in the same browser tab. The [native pod](../../mtg-kernel/src/bin/cube_human_pod_v1.rs) deals the packs, validates every choice, plays the other seats, pairs rounds and scores the games. No account, deck export or running Manabrew server is needed.

This is a **local engineering client**. Uniform stand-ins use the uniform seats. A shakedown package can supply its own drafter and builder. Both use uniform gameplay. The service refuses release packages. A finished session has no qualification or playing-strength significance.

## Build the client

Use Python 3.11+, Git, Node 24 and a trusted, prepared [Manabrew checkout](https://github.com/witchesofthehill/manabrew/tree/8c1d79da381e785faa8df063ce5e047f7ad6d4a2). The pinned commit is `8c1d79da381e785faa8df063ce5e047f7ad6d4a2`. Use matching web dependencies, generated protocol, hub bindings and WASM. On a fresh checkout, follow the upstream prerequisites and run `yarn install`, `yarn gen:types` and `yarn ensure:wasm` there.

Run from the kernel repository root. Choose a new private output directory outside both source trees.

```sh
python -I -B tools/manabrew_cube/build.py --manabrew /path/to/manabrew --output /private/cube-client --check
```

The builder stages the pinned upstream source in a temporary directory, adds this adapter as the app entry point and uses the installed dependencies. It leaves the checkout, local modifications, normal build output and other game launchers alone. Keep the resulting bundle local. Manabrew provides its [AGPL license](https://github.com/witchesofthehill/manabrew/blob/8c1d79da381e785faa8df063ce5e047f7ad6d4a2/LICENSE.md) and [third-party notices](https://github.com/witchesofthehill/manabrew/blob/8c1d79da381e785faa8df063ce5e047f7ad6d4a2/THIRD-PARTY-NOTICES.md) separately.

## Run a pod

Use the operator's compatible `cube_human_pod_v1` executable and a verified [seat package](../../mtg-kernel/src/cube_seat_package_v1.rs) pinned to it. The [operator configuration](../../mtg-kernel/src/cube_human_draft_build_v1.rs) is a private UTF-8 JSON file. For example, replace the file paths and SHA-256 in this template with the operator's values.

```json
{
  "schema": "mtg-kernel-cube-client-draft-build-config/v1",
  "seat_package": {
    "path": "/private/uniform.json",
    "sha256": "<64 lowercase hex digits>"
  },
  "run": "fixture",
  "pod_index": 1,
  "human_chair": 3,
  "journal_path": "/private/new-session.jsonl",
  "card_text_path": "/private/card-text.json"
}
```

Use absolute paths and a **fresh journal** for every launch. The journal's parent directory must already exist. The chair is zero-based, so chair 3 appears as Seat 4. The text file maps decimal registry IDs to local rules text. An empty JSON object (`{}`) is valid. Keep all inputs, journals and diagnostics outside the static client directory.

```sh
python -I -B tools/manabrew_cube/serve.py --client /private/cube-client --engine /path/to/cube_human_pod_v1 --config /private/operator.json
```

The launcher binds an ephemeral port on `127.0.0.1` and opens the private link. Use `--no-browser` to print the link instead. Keep it private. Leave the process running while playing. Refresh the same tab to reconnect without resending the last action. Ctrl+C ends the session. A journal records the pod for the operator and cannot resume a stopped process.

1. Open each booster. Pick to the pool or directly to the main deck. Use **Pool / build** to start sorting during the draft.
2. Finish the main deck in the Limited builder. Add or remove basics with the counters. **Play round 1** submits exactly 40 cards from this pool plus basics. The deck stays fixed through all rounds.
3. Keep or mulligan. When putting cards back, select them in order. The last card goes at the bottom. Use the board or the **Legal actions** panel. Card references distinguish copies. The panel also exposes choices without board shortcuts. Each game starts in full control. Tab toggles Manabrew's autopass mode, which can pass priority on a timer when only mana abilities or passing are available. Conceding ends just that game.
4. After the other tables finish, check the points and enter the next round. **Pod complete** requires final standings and a clean engine exit. If the engine stops early, retain the private journal and check the launcher output.

## Data boundary

Only the fixed human JSONL stream enters the adapter. The browser receives the visible seat's prompts, public results and standings. There is no endpoint for operator files, command lines, bot pools, hidden hands, seeds or the journal. The bridge binds the engine's command identifiers to a single outstanding revision. It rejects stale clicks and validates deck membership, opening indices and action indices before writing a command.

Manabrew uses browser storage for local UI state. Its usual artwork, card lookup and font requests can go to Scryfall, jsDelivr and pinned GitHub asset paths. Visible card names may be sent for lookups. The local server fetches and caches mana symbols from `svgs.scryfall.io` so the board can read the SVGs on the same origin. It requests only the pinned client's known symbol filenames and sends no browser headers, query strings or pod data. The launcher is for a trusted computer and browser profile. It has no remote hosting mode.

## Verify without an engine

```sh
python -I -B -m unittest discover -s python/tests -p test_manabrew_cube.py
python -I -B tools/manabrew_cube/tests/browser.py --client /private/cube-client --manabrew /path/to/manabrew
```

The second command uses the prepared checkout's Playwright and Chromium. Supply `--browser /path/to/chromium` for an existing browser installation. It runs a scripted feed through the real loopback server and built UI, including all picks, deck-size checks, refresh, both play and draw, ordered bottoming, a nonstandard action, concession and final standings. It consumes no operator configuration or native games.
