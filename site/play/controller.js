import { passAction, passDelay } from "./priority.js";
import { fingerprint, recentChanges, requestFrame, restore } from "./runtime.js";
import { chargeBot, deal, expired, finish, info, pause } from "./match.js";

function home({ live, history }) {
  return { active: live && info(live), history };
}

// One controller per tab. Only the store is shared. The worker serializes
// commands, and the store rejects stale writes across workers.
export function createController(loadRuntime) {
  let runtime, current;

  async function publish(store, previous, game, frame, recent = []) {
    if (frame.result) {
      const { next, finished } = finish(game, frame);
      const saved = await store.write(previous, next, finished);
      current = null;
      return { ...home(saved), finished, recent, intermission: !!next };
    }
    game.turn = frame.prompt.state.public.turn;
    game.checksum = await fingerprint(frame);
    if (game.clock && game.clock.since === null) {
      game = { ...game, id: crypto.randomUUID(), clock: { ...game.clock, since: Date.now() } };
    }
    await store.write(previous, game);
    current = { game, frame, recent };
    return { active: info(game), frame, recent };
  }

  function advance(game, message) {
    const frame = requestFrame(runtime, message, millis => { game = chargeBot(game, millis); });
    return { game, frame: expired(game) || frame };
  }

  // Persist the pause before spending time loading, rebuilding or searching.
  // A different tab cannot flag the previous decision or overwrite the new
  // one. A killed worker can replay up to the accepted index and finish it.
  async function hold(store, previous, paused, pending = previous.pending) {
    if (!paused.clock) return paused;
    const held = { ...paused, id: crypto.randomUUID(), pending };
    await store.write(previous, held);
    return held;
  }

  function submit(store, previous, game, frame, action, recent) {
    const next = advance({ ...game, answers: [...game.answers, action] }, {
      op: "answer", prompt_seq: frame.prompt.prompt_seq, action_index: action.action_index,
    });
    return publish(store, previous, next.game, next.frame, recentChanges(recent, frame, next.frame));
  }

  async function run(store, message) {
    const now = Date.now();
    if (message.type === "answer") {
      if (!current || current.game.id !== message.id || current.frame.prompt.prompt_seq !== message.seq) {
        throw new Error("This choice has changed. Reopen the game.");
      }
      const { game, frame, recent } = current;
      if (!frame.prompt.actions.some(a => a.action_index === message.index)) {
        throw new Error("This choice has changed. Reopen the game.");
      }
      // Exempt only the bounded delay of a completed automatic priority pass.
      const allowance = passAction(frame)?.action_index === message.index && !frame.prompt.state.public.stack.length
        ? passDelay(message.automatic, frame.canAutoPass) : 0;
      const waiting = pause(game, now - Math.min(allowance, message.delay || 0));
      const flag = expired(waiting);
      if (flag) return publish(store, game, waiting, flag);
      const action = { action_index: message.index, checksum: game.checksum };
      const held = await hold(store, game, waiting, action);
      return submit(store, held, waiting, frame, action, recent);
    }

    const saved = message.type === "clear" ? await store.clear() : await store.read();
    let { live } = saved;
    const flag = live && expired(live, now);
    if (flag) return publish(store, live, pause(live, now), flag);
    if (message.type === "home" || message.type === "clear") {
      current = null;
      return home(saved);
    }
    if (message.type === "start" ? live : !live || live.id !== message.id || live.answers.length !== message.moves) {
      throw new Error("The game has changed. Reload to see its latest state.");
    }
    if (message.type === "expire") {
      // A suspended tab may wake a little early. Only the worker decides whether a clock has run out.
      return current ? { active: info(live), frame: current.frame, recent: current.recent } : home(saved);
    }
    if (message.type === "close" && !(message.concede && live.between)) {
      return publish(store, live, pause(live, now), {
        result: message.concede ? "conceded" : "interrupted", turn: live.turn,
      });
    }
    if (message.type !== "start" && message.type !== (live.between ? "next" : "resume")) {
      throw new Error("The saved game has changed. Reload to continue.");
    }
    if (message.type === "resume") live = await hold(store, live, pause(live, now));
    if (!runtime) {
      try {
        runtime = await loadRuntime();
      } catch {
        throw new Error("Could not load Basilisk. Check your connection and reload the game.");
      }
    }
    if (message.type === "resume") {
      let recent = [];
      const frame = await restore(runtime, live, (before, after) => {
        recent = recentChanges(recent, before, after);
      });
      const { pending, ...restored } = live;
      restored.revision = runtime.revision;
      if (pending) {
        if (pending.checksum !== live.checksum || !frame.prompt.actions.some(a => a.action_index === pending.action_index)) {
          throw new Error("The saved choice no longer matches.");
        }
        return submit(store, live, restored, frame, pending, recent);
      }
      return publish(store, live, restored, frame, recent);
    }
    const game = deal(message, runtime.revision, live);
    const next = advance(game, { op: "new_game", ...game.setup });
    return publish(store, live, next.game, next.frame);
  }

  return run;
}
