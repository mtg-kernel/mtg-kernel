import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { memoryUsage } from "node:process";
import { join } from "node:path";

// Run the files in dist with the same read-only WASI implementation as the
// browser. The baseline backend receives private files only in this process.
const dist = new URL("./dist/", import.meta.url);
const { createEngine, instantiateEngine, decompress } = await import(new URL("engine.js", dist));
const [module, bot] = await Promise.all([
  readFile(new URL("engine.wasm.gz", dist)).then(decompress).then(bytes => WebAssembly.compile(bytes)),
  readFile(new URL("basilisk-3.bin", dist)).then(decompress),
]);
const hash = value => createHash("sha256").update(value).digest("hex");
const started = performance.now();
const lean = await createEngine(module, bot);
const load_ms = performance.now() - started;
const info = lean.request({ op: "info" });
assert.equal(info.engine.bot, "Basilisk 3");
const ids = info.decks.map(deck => deck.id);
assert.deepEqual(ids, ["Wildfire","Rally","Affinity","Elves","Spy","Burn","CawGates","Faeries"]);
assert.ok(info.decks.every(deck => deck.mainboard.reduce((sum, row) => sum + row.count, 0) >= 60));

const args = new Map();
for (let i = 2; i < process.argv.length; i += 2) args.set(process.argv[i], process.argv[i + 1]);
const modelDir = args.get("--full");
const baseline = args.get("--feasibility");
if ((modelDir && !baseline) || (!modelDir && baseline)) {
  throw new Error("Use --full and --feasibility together for the acceptance suite");
}

function play(engine, setup) {
  const t = performance.now();
  engine.request({ op: "new_game", ...setup });
  const text = engine.callText({ op: "play_out" });
  const response = JSON.parse(text);
  if (response.error) throw new Error(response.error);
  const compute_ms = performance.now() - t;
  const trace = response.ok;
  assert.equal(trace.schema, "mtgk-live-trace/1");
  assert.equal(trace.result.decisions, trace.frames.length);
  assert.deepEqual(trace.decks, setup.decks);
  assert.equal(trace.seed, setup.seed);
  assert.equal(trace.starting_seat, setup.starting_seat);
  for (const frame of trace.frames) {
    if (frame.forced) assert.equal(frame.candidates, undefined);
    else {
      const ps = frame.candidates.map(row => row.p);
      assert.ok(ps.length >= 2 && ps.length <= 5);
      assert.ok(ps.every((p, i) => p > 0 && p <= (ps[i - 1] ?? 1)));
      assert.ok(ps.reduce((a,b) => a + b) <= 1 + Number.EPSILON);
    }
  }
  return {
    text, trace, compute_ms,
    wasm_memory_bytes: engine.memoryBytes(), node_rss_bytes: memoryUsage.rss(),
  };
}

assert.throws(() => lean.request({ op: "play_out" }), /start a game first/);
assert.throws(() => lean.request({ op: "new_game", seed: "18446744073709551616", decks: ids.slice(0, 2), starting_seat: 0 }), /exceeds u64/);
assert.throws(() => lean.request({ op: "new_game", seed: "1", decks: [ids[0], "unknown"], starting_seat: 0 }), /unknown deck/);
assert.throws(() => lean.request({ op: "new_game", seed: "1", decks: ids.slice(0, 2), starting_seat: 2 }), /starting_seat/);

const repeat = { seed: "18446744073709551615", decks: ["Spy", "Faeries"], starting_seat: 1 };
const first = play(lean, repeat);
assert.equal(play(lean, repeat).text, first.text);
{
  const fresh = await createEngine(module, bot);
  assert.equal(play(fresh, repeat).text, first.text);
}
console.log(JSON.stringify({ check: "determinism", seed: repeat.seed, same_instance: true, fresh_instance: true, sha256: hash(first.text) }));

const records = baseline
  ? (await readFile(baseline, "utf8")).trim().split(/\r?\n/).map(line => JSON.parse(line))
  : [];
const setups = records.map(row => ({ seed: String(row.seed), decks: row.decks, starting_seat: row.starting_seat }));
for (let index = setups.length; index < (modelDir ? 56 : 20); index++) {
  setups.push({
    seed: String(1200 + index),
    decks: [ids[index % ids.length], ids[(3 * index + 1) % ids.length]],
    starting_seat: index % 2,
  });
}

let reference;
if (modelDir) {
  assert.equal(records.length, 16);
  const source = JSON.parse(await readFile(join(modelDir, "source-wasi.json"), "utf8"));
  const files = new Map();
  for (const file of ["play-import-wasi.json", "checkpoint-v1.json", "initialization.json", "parameters.f32le"]) {
    files.set(file, await readFile(join(modelDir, file)));
  }
  reference = await instantiateEngine(module, files);
  reference.request({ op: "load", source, reference_checkpoint: true });
  files.clear();
}

const samples = args.get("--samples");
if (samples) await mkdir(samples, { recursive: true });
const sampleNames = new Map([["100","faeries-affinity"],["110","elves-caw-gates"],["130","spy-faeries"]]);
const priorSamples = args.get("--prior-samples");
function gameplay(trace) {
  return {
    result: trace.result,
    frames: trace.frames.map(frame => ({
      active_seat: frame.active_seat,
      actor: frame.actor,
      forced: frame.forced,
      turn: frame.turn,
      phase: frame.phase,
      step: frame.step,
      selected: frame.choice.index,
      probabilities: frame.candidates?.map(({ index, p }) => ({ index, p })),
      state: frame.state,
    })),
  };
}
const receipt = [];
for (const [index, setup] of setups.entries()) {
  const measured = play(lean, setup);
  if (reference) {
    const expected = play(reference, setup);
    assert.equal(hash(measured.text), hash(expected.text), JSON.stringify(setup));
    assert.ok(measured.text === expected.text, "trace bytes differ");
  }
  if (records[index]) {
    const original = records[index];
    const { winner, reason, turn, life, decisions, physical_decisions } = measured.trace.result;
    assert.deepEqual({
      winner: winner === null ? "None" : "Some(P" + winner + ")",
      reason, turn, life, policy_steps: decisions, physical_decisions, selections: measured.trace.frames.length,
    }, {
      winner: original.winner, reason: original.reason, turn: original.turn,
      life: original.life, policy_steps: original.policy_steps, physical_decisions: original.physical_decisions,
      selections: original.selections,
    }, JSON.stringify(setup));
  }
  if (setup.seed === "130" && setup.decks[0] === "Spy") {
    const { frames } = measured.trace;
    const reveal = frames.filter(frame =>
      frame.choice.kind === "reveal_order" && frame.choice.card === "Balustrade Spy");
    assert.equal(reveal.length, 39);
    assert.ok(reveal.slice(0, -1).every(frame => frame.state.players[0].library === 40));
    assert.equal(reveal.at(-1).state.players[0].library, 0);
    assert.ok(frames.some(frame => frame.choice.label === "Sacrifice Wall of Roots to pay for Dread Return"));
    assert.ok(frames.some(frame => frame.choice.card === "Balustrade Spy" && frame.choice.targets?.includes("seat:0")));
    assert.ok(frames.some(frame => /For Winding Way, choose (creature|land)/.test(frame.choice.label)));
  }
  if (priorSamples && sampleNames.has(setup.seed)) {
    const file = sampleNames.get(setup.seed) + ".json";
    const prior = JSON.parse(await readFile(join(priorSamples, file), "utf8"));
    assert.deepEqual(gameplay(measured.trace), gameplay(prior), file);
  }
  if (samples && sampleNames.has(setup.seed)) {
    await writeFile(join(samples, sampleNames.get(setup.seed) + ".json"), JSON.stringify(measured.trace) + "\n");
  }
  if (index < 20) {
    const { compute_ms, wasm_memory_bytes, node_rss_bytes } = measured;
    receipt.push({ ...setup, decisions: measured.trace.result.decisions, compute_ms, wasm_memory_bytes, node_rss_bytes });
  }
}
console.log(JSON.stringify({
  check: "games",
  games: setups.length,
  full_checkpoint_trace_matches: reference ? setups.length : 0,
  feasibility_result_matches: records.length,
  load_ms, measured_games: receipt,
}));

