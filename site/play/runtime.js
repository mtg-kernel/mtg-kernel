const bytes = new TextEncoder();
async function digest(buffer) {
  const result = await crypto.subtle.digest("SHA-256", buffer);
  return Array.from(new Uint8Array(result), b => b.toString(16).padStart(2, "0")).join("");
}

async function get(file) {
  const response = await fetch(new URL(file, import.meta.url));
  if (!response.ok) throw new Error("Missing game file.");
  return response;
}

async function asset(file, pin, decode = data => new Uint8Array(data)) {
  const data = await decode(await (await get(file)).arrayBuffer());
  if (data.length !== pin.bytes || await digest(data) !== pin.sha256) {
    throw new Error("Game files changed. Reload to get the latest version.");
  }
  return data;
}

export async function loadCatalog() {
  const pins = await (await get("assets.json")).json();
  return JSON.parse(new TextDecoder().decode(await asset("cards.json", pins.cards)));
}

export async function load() {
  const { createPlayEngine, decompress, PLAY_BOT_SHA256 } = await import("../engine/engine.js");
  const pins = await (await get("assets.json")).json();
  if (pins.schema !== 1 || pins.weights.sha256 !== PLAY_BOT_SHA256) throw new Error("Unknown version.");
  const [module, weights] = await Promise.all([
    asset("play.wasm.gz", pins.wasm, decompress).then(wasm => WebAssembly.compile(wasm)),
    asset("basilisk-4.bin", pins.weights),
  ]);
  return { engine: await createPlayEngine(module, weights), revision: pins.wasm.sha256 };
}

// Save enough to replay, never a spectator trace. On resume verify every
// displayed decision before resubmitting the associated public action index.
export const fingerprint = frame => digest(bytes.encode(JSON.stringify(frame)));

// Compare only what the player saw at two consecutive decisions. Card
// handles are local to one prompt, so compare counts by name, not handle.
export function recentChanges(recent, before, after) {
  const prev = before.prompt.state.public;
  const next = after.prompt?.state.public;
  const notes = [];
  function arrivals(title, oldRows, newRows) {
    const changes = new Map();
    for (const { stable } of oldRows) changes.set(stable.name, (changes.get(stable.name) || 0) - 1);
    for (const { stable } of newRows) changes.set(stable.name, (changes.get(stable.name) || 0) + 1);
    const names = [];
    for (const [name, count] of changes) if (count > 0) names.push(count === 1 ? name : count + "× " + name);
    if (names.length) notes.push(title + " · " + names.join(", "));
  }
  const life = next?.life_totals || after.life;
  for (const i of [0, 1]) {
    const player = i ? "Basilisk’s " : "Your ";
    if (life && prev.life_totals[i] !== life[i]) {
      notes.push(player + "life · " + prev.life_totals[i] + " → " + life[i]);
    }
    if (!next) continue;
    arrivals(player + "battlefield", prev.battlefield[i], next.battlefield[i]);
    arrivals(player + "graveyard", prev.graveyards[i], next.graveyards[i]);
  }
  if (next) arrivals("Exile", prev.exile, next.exile);
  return notes.length ? [{ turn: next?.turn ?? after.turn, notes }, ...recent].slice(0, 20) : recent;
}

// Durations vary by device and must never enter the replay fingerprint.
export function requestFrame(runtime, message, onTime) {
  const { botMillis, ...frame } = runtime.engine.request(message);
  onTime?.(botMillis);
  return frame;
}

export async function restore(runtime, game, onStep) {
  // Only the original, published single-game sampler can be migrated. As
  // with a same-build resume every prompt (including the last) must match.
  const original = game.revision === "268270906947cdf91f0fb19ebca90e67c3572cf3ef102f750671d2a33e7a5472" &&
    !game.games && !game.setup.search && !game.setup.timed && game.checksum;
  if (game.revision !== runtime.revision && !original) {
    throw new Error("This save uses an older engine. End the saved game to start a new one.");
  }
  let frame = requestFrame(runtime, { op: "new_game", ...game.setup });
  const mismatch = "The saved decisions no longer match. The save has been left untouched.";
  for (const { checksum, action_index } of game.answers) {
    if (!frame.prompt || await fingerprint(frame) !== checksum) throw new Error(mismatch);
    const before = frame;
    frame = requestFrame(runtime, { op: "answer", prompt_seq: frame.prompt.prompt_seq, action_index });
    onStep?.(before, frame);
  }
  if ((game.answers.length || game.checksum !== undefined) && await fingerprint(frame) !== game.checksum) {
    throw new Error(mismatch);
  }
  return frame;
}
