import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const dist = process.argv[2]
  ? pathToFileURL(resolve(process.argv[2]) + sep)
  : new URL("./dist/", import.meta.url);
const {
  BOT_BYTES, BOT_SHA256, MODULE_BYTES, MODULE_SHA256,
  compileEngine, createEngine, decompress, playGame,
} = await import(new URL("engine.js", dist));
const [release, manifest, archive, bot] = await Promise.all([
  readFile(new URL("./release.json", import.meta.url), "utf8").then(JSON.parse),
  readFile(new URL("basilisk-3.manifest.json", dist), "utf8").then(JSON.parse),
  readFile(new URL("engine.wasm.gz", dist)),
  readFile(new URL("basilisk-3.bin", dist)),
]);
const wasmPin = release.assets.find(asset => asset.name === "engine.wasm.gz");
const botPin = release.assets.find(asset => asset.name === "basilisk-3.bin");
assert.equal(MODULE_BYTES, wasmPin.uncompressed.bytes);
assert.equal(MODULE_SHA256, wasmPin.uncompressed.sha256);
assert.equal(BOT_BYTES, botPin.bytes);
assert.equal(BOT_SHA256, botPin.sha256);
assert.equal(BOT_BYTES, manifest.bot_bytes);
assert.equal(BOT_SHA256, manifest.bot_sha256);

const wasm = await decompress(archive);
const module = await compileEngine(wasm);
// Change the magic byte while preserving the byte count. The pin must reject
// it before WebAssembly.compile would see an invalid header.
wasm[0] ^= 1;
await assert.rejects(compileEngine(wasm), /WASM SHA-256 differs from the pinned module/);

const engine = await createEngine(module, bot);
const { trace } = playGame(engine, { seed: "130", decks: ["Spy", "Faeries"], startingSeat: 0 });
const { winner, turn, life, reason } = trace.result;
assert.deepEqual({ winner, turn, life, reason }, { winner: 0, turn: 5, life: [14, -13], reason: "game_over" });
console.log("Engine pins agree, tampered WASM was rejected, and Spy versus Faeries seed 130 reproduced turn 5, life 14 to -13.");

