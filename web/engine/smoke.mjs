import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const dist = process.argv[2]
  ? pathToFileURL(resolve(process.argv[2]) + sep)
  : new URL("./dist/", import.meta.url);
const { createEngine, decompress, playGame } = await import(new URL("engine.js", dist));
const [wasm, bot] = await Promise.all([
  readFile(new URL("engine.wasm.gz", dist)).then(decompress).then(bytes => WebAssembly.compile(bytes)),
  readFile(new URL("basilisk-3.bin", dist)),
]);
const engine = await createEngine(wasm, bot);
const { trace } = playGame(engine, { seed: "130", decks: ["Spy", "Faeries"], startingSeat: 0 });
const { winner, turn, life, reason } = trace.result;
assert.deepEqual({ winner, turn, life, reason }, { winner: 0, turn: 5, life: [14, -13], reason: "game_over" });
console.log("Spy versus Faeries seed 130 reproduced turn 5, life 14 to -13.");

