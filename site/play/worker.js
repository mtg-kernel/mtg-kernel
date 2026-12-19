import { openStore } from "./store.js";
import { fingerprint, load, recentChanges, restore } from "./runtime.js";

const storage = openStore();
let runtime, current;
const seed = () => crypto.getRandomValues(new BigUint64Array(1))[0].toString();
const info = game => ({
  id: game.id, decks: game.setup.decks, startingSeat: game.setup.starting_seat,
  turn: game.turn, moves: game.answers.length, started: game.started,
});

function home({ live, history }) {
  return { active: live && info(live), history };
}

async function publish(store, previous, game, frame, recent = []) {
  if (frame.result) {
    const finished = { ...info(game), ...frame, finished: Date.now() };
    const saved = await store.write(previous, null, finished);
    current = null;
    return { ...home(saved), finished, recent };
  }
  game.turn = frame.prompt.state.public.turn;
  game.checksum = await fingerprint(frame);
  await store.write(previous, game);
  current = { game, frame, recent };
  return { active: info(game), frame, recent };
}

async function run(store, message) {
  if (message.type === "home") return home(await store.read());
  if (message.type === "clear") return home(await store.clear());
  if (message.type === "close") {
    const { live } = await store.read();
    if (!live || live.id !== message.id || live.answers.length !== message.moves) {
      throw new Error("The game has changed. Reload to see its latest state.");
    }
    return publish(store, live, live, {
      result: message.concede ? "conceded" : "interrupted", turn: live.turn,
    });
  }
  if (message.type === "start" || message.type === "resume") {
    const { live } = await store.read();
    if (message.type === "start" ? live : !live || live.id !== message.id) {
      throw new Error("The saved game has changed. Reload to continue.");
    }
    if (!runtime) {
      try {
        runtime = await load();
      } catch {
        throw new Error("Could not load Basilisk. Check your connection and reload the game.");
      }
    }
    const game = live || {
      id: crypto.randomUUID(), started: Date.now(), revision: runtime.revision, answers: [],
      setup: { decks: message.decks, starting_seat: message.startingSeat, seed: seed(), bot_seed: seed() },
    };
    let recent = [];
    const frame = await restore(runtime, game, (before, after) => {
      recent = recentChanges(recent, before, after);
    });
    return publish(store, live, game, frame, recent);
  }
  if (message.type !== "answer" || !current || current.game.id !== message.id ||
      current.frame.prompt.prompt_seq !== message.seq) {
    throw new Error("This choice has changed. Reopen the game.");
  }
  const { game } = current;
  const action = { action_index: message.index, checksum: game.checksum };
  const frame = runtime.engine.request({
    op: "answer", prompt_seq: message.seq, action_index: message.index,
  });
  const recent = recentChanges(current.recent, current.frame, frame);
  return publish(store, game, { ...game, answers: [...game.answers, action] }, frame, recent);
}

let queue = Promise.resolve();
self.onmessage = ({ data }) => {
  queue = queue.then(async () => {
    try {
      const store = await storage;
      const result = await run(store, data);
      self.postMessage({ ...result, durable: store.durable });
    } catch (error) {
      current = null;
      if (error instanceof WebAssembly.RuntimeError) runtime = null;
      // Engine internals and browser diagnostics stay in the worker.
      const problem = error instanceof Error && error.constructor === Error &&
        /^(The saved|This (choice|save|game)|The game|Could not |The save|Basilisk could|This decision)/.test(error.message)
        ? error.message : "The game stopped. Reopen it to retry the last saved decision.";
      self.postMessage({ problem });
    }
  });
};
