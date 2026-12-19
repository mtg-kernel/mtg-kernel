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

export async function restore(runtime, game) {
  if (game.revision !== runtime.revision) {
    throw new Error("This save uses an older engine. End the saved game to start a new one.");
  }
  let frame = runtime.engine.request({ op: "new_game", ...game.setup });
  const mismatch = "The saved decisions no longer match. The save has been left untouched.";
  for (const { checksum, action_index } of game.answers) {
    if (!frame.prompt || await fingerprint(frame) !== checksum) throw new Error(mismatch);
    frame = runtime.engine.request({ op: "answer", prompt_seq: frame.prompt.prompt_seq, action_index });
  }
  if ((game.answers.length || game.checksum !== undefined) && await fingerprint(frame) !== game.checksum) {
    throw new Error(mismatch);
  }
  return frame;
}
