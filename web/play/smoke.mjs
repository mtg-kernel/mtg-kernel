// Run directly on a fresh build or an assembled Pages tree.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const root = resolve(process.argv[2] || "web/play/dist");
const api = process.argv[3] === "--local" ? new URL("../engine/engine.js", import.meta.url)
  : pathToFileURL(join(root, "../engine/engine.js"));
const { createPlayEngine, createEngine, decompress, PLAY_BOT_SHA256 } = await import(api);
const read = name => readFile(join(root, name));
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const manifest = JSON.parse(await read("assets.json"));
const wasm = await decompress(await read("play.wasm.gz"));
const weights = await read("basilisk-4.bin");
const catalog = await read("cards.json");
for (const [bytes, pin] of [[wasm, manifest.wasm], [weights, manifest.weights], [catalog, manifest.cards]]) {
  assert.equal(bytes.byteLength, pin.bytes);
  assert.equal(digest(bytes), pin.sha256);
}
assert.equal(digest(weights), PLAY_BOT_SHA256);
const { decks } = JSON.parse(catalog);
const names = ["Affinity", "Burn", "CawGates", "Faeries", "Rally", "Spy"];
assert.deepEqual(Object.keys(decks).sort(), names);
const module = await WebAssembly.compile(wasm);
await assert.rejects(createEngine(module, weights), /Basilisk 3 weights/);
// Buffer.slice aliases the original file in Node. Mutate only a copy.
const altered = new Uint8Array(weights);
altered[0] ^= 1;
await assert.rejects(createPlayEngine(module, altered), /Basilisk 4 weights/);
const engine = await createPlayEngine(module, weights);

function newGame(first, second, starting_seat, seed, options = {}) {
  return engine.request({
    op: "new_game", decks: [first, second], starting_seat,
    seed: String(seed), bot_seed: "18221118889431223453", ...options,
  });
}

function answer({ prompt }, { action_index }) {
  return engine.request({ op: "answer", prompt_seq: prompt.prompt_seq, action_index });
}

function validate({ prompt, canAutoPass }) {
  assert.equal(prompt.human_seat, "p0");
  assert.equal(prompt.state.own_hand.length, prompt.state.public.hand_counts[0]);
  assert.doesNotMatch(JSON.stringify(prompt), /"(arena_id|card_db_id|episode_id|zone_change_count|seed|logits|weights|library_order)":/);
  assert.deepEqual(prompt.actions.map(a => a.action_index), prompt.actions.map((_, n) => n));
  assert.equal(new Set(prompt.actions.map(a => a.label)).size, prompt.actions.length);
  if (canAutoPass) assert(prompt.actions.some(a => a.label === "Pass priority"));
}

assert.throws(() => newGame("Elves", "Rally", 0, 123));
assert.throws(() => newGame("Burn", "Wildfire", 1, 44));
assert.throws(() => newGame("Burn", "Spy", 2, 123));
const initial = newGame("Burn", "Faeries", 0, 13);
validate(initial);
assert.equal(initial.prompt.state.own_hand.length, 7);
assert.deepEqual(initial.prompt.state.known_hand_cards[1], []);
for (const { name } of decks.Faeries) assert(!JSON.stringify(initial.prompt).includes('"' + name + '"'));
assert.throws(() => answer(initial, {action_index: 10000}));
const mulligan = initial.prompt.actions.find(a => a.label === "Mulligan to 6");
const bottom = answer(initial, mulligan);
assert.equal(bottom.prompt.actions.length, 7);
assert.throws(() => answer(initial, mulligan));
const six = answer(bottom, bottom.prompt.actions[0]);
assert.equal(six.prompt.state.own_hand.length, 6);
assert(six.prompt.actions.some(a => a.label === "Keep 6"));
assert.deepEqual(answer(newGame("Burn", "Faeries", 0, 13), mulligan), bottom);

function choose({ actions }) {
  // A small correctness script. The browser never chooses spells for the human.
  for (const pattern of [/^Keep /, /^Play .* as your land/, /^Begin casting /,
    /^Attack with /, /^Do not assign /, /^Pass priority$/, /opponent/i, /^Decline /]) {
    const found = actions.find(a => pattern.test(a.label));
    if (found) return found;
  }
  return actions[0];
}

function complete(player, opponent, first, seed) {
  let frame = newGame(player, opponent, first, seed);
  let steps = 0;
  for (; frame.prompt && steps < 2500; steps++) {
    validate(frame);
    const action = choose(frame.prompt);
    try {
      frame = answer(frame, action);
    } catch (error) {
      throw new Error([player, opponent, seed, steps, action.label, error.message].join(" / "));
    }
  }
  assert(["win", "loss", "draw"].includes(frame.result), JSON.stringify([player, opponent, steps, frame.result]));
  console.log(player, "vs", opponent, "reached a natural terminal in", steps, "human prompts");
}

// Play and draw for each deck. The fixed cross-deck deals include two
// Journeys exiling identical cards and two separate Toxin Analysis effects.
for (const [i, player] of names.entries()) {
  complete(player, names[(i + 1) % names.length], i % 2, 113 + i);
  complete(player, player, 1 - i % 2, 19 + i);
}

// Real tactical work on the packaged model. The decision tape must be
// identical even with the optional clock enabled and after another game.
function searchGame(search, timed) {
  const tape = createHash("sha256");
  // This deal reaches a confirmed alternative under both profiles. Some
  // perfectly legal games end without an eligible tactical comparison.
  let frame = newGame("Burn", "CawGates", 1, 114, { search, timed });
  let bot = 0, slowest = 0;
  for (let step = 0; step < 2500; step++) {
    const { botMillis, ...stable } = frame;
    if (timed) {
      assert(Number.isFinite(botMillis) && botMillis >= 0);
      bot += botMillis;
      slowest = Math.max(slowest, botMillis);
    } else assert.equal(botMillis, undefined);
    tape.update(JSON.stringify(stable));
    if (!frame.prompt) break;
    assert.equal(frame.searchWork, undefined);
    validate(frame);
    frame = answer(frame, choose(frame.prompt));
  }
  assert(["win", "loss", "draw"].includes(frame.result));
  const { transitions, switches } = frame.searchWork;
  assert(transitions > 0 && transitions <= (search === "fast" ? 16000 : 32000));
  assert(switches > 0 && switches <= transitions);
  if (timed) {
    assert(bot > 0);
    console.log(search, "simulated steps", transitions, "changed moves", switches, "bot ms total/max per reply",
      Math.round(bot), Math.round(slowest));
  }
  return tape.digest("hex");
}
assert.throws(() => newGame("Burn", "Faeries", 0, 114, { search: "unknown" }));
const fast = searchGame("fast", true);
const deep = searchGame("deep", true);
assert.notEqual(fast, deep);
assert.equal(searchGame("fast", false), fast);
assert.equal(searchGame("deep", false), deep);
assert.deepEqual(newGame("Burn", "Faeries", 0, 13, { search: "off" }), initial);
