// A match uses the desktop rules with P0 always human. Only the starting
// seat alternates. Each game has its own engine and policy seeds.
const bank = 45 * 60 * 1000;
const seed = () => crypto.getRandomValues(new BigUint64Array(1))[0].toString();

export function deal(options, revision, between) {
  const { decks, startingSeat, search, bestOfThree, timed } = between ? info(between) : options;
  const clock = between?.clock || (bestOfThree && timed ? { left: [bank, bank], since: null } : null);
  return {
    id: crypto.randomUUID(), started: between?.started ?? Date.now(), revision, answers: [],
    games: bestOfThree ? between?.games || [] : null, clock,
    setup: { decks, starting_seat: startingSeat, seed: seed(), bot_seed: seed(), search, timed: !!clock },
  };
}

// The UI receives no seed, replay tape or engine state.
export function info(game) {
  const { decks, starting_seat, search } = game.setup;
  return {
    id: game.id, decks, startingSeat: starting_seat, search: search || "off",
    turn: game.turn, moves: game.answers.length, started: game.started,
    bestOfThree: !!game.games, games: game.games, between: !!game.between,
    timed: !!game.clock, clock: game.clock,
  };
}

export function score(games) {
  const wins = [0, 0];
  for (const { result } of games) {
    if (result === "win") ++wins[0];
    if (result === "loss" || result === "conceded") ++wins[1];
  }
  return wins;
}

// Only a live human prompt has a running wall clock, including background
// time. Engine work has a separate measured duration. Replay never charges it.
export function remaining(clock, now = Date.now()) {
  const [human, bot] = clock.left;
  const elapsed = clock.since === null ? 0 : Math.max(0, now - clock.since);
  return [Math.max(0, human - elapsed), bot];
}

export function pause(game, now) {
  if (!game.clock) return game;
  return { ...game, clock: { left: remaining(game.clock, now), since: null } };
}

export function chargeBot(game, millis) {
  if (!game.clock) return game;
  if (!Number.isFinite(millis) || millis < 0) throw new Error("Could not read the game clock.");
  const [human, bot] = game.clock.left;
  return { ...game, clock: { left: [human, Math.max(0, bot - millis)], since: null } };
}

export function expired(game, now) {
  if (!game.clock) return null;
  const [human, bot] = remaining(game.clock, now);
  if (human && bot) return null;
  return { result: human ? "win" : "loss", timeout: human ? 1 : 0, turn: game.turn || 1 };
}

// A finished game and its score are one transaction. Give intermission
// a distinct ID, so a stale answer or second Next tap cannot advance it.
export function finish(game, frame) {
  let finished = { ...info(game), ...frame, finished: Date.now() };
  if (game.games) {
    const { result, timeout } = frame;
    const completed = ["win", "loss", "draw", "conceded"].includes(result) && timeout === undefined;
    const games = completed ? [...game.games, { ...frame, startingSeat: finished.startingSeat }] : game.games;
    const [you, bot] = score(games);
    const first = finished.startingSeat ^ (game.games.length % 2);
    if (completed && you < 2 && bot < 2 && games.length < 3) {
      const next = {
        id: crypto.randomUUID(), started: game.started, answers: [], games, between: true,
        clock: game.clock, setup: { decks: finished.decks, search: finished.search, starting_seat: 1 - finished.startingSeat },
      };
      return { next, finished: null };
    }
    const outcome = you === bot ? "draw" : you > bot ? "win" : "loss";
    finished = { ...finished, games, startingSeat: first, result: completed ? outcome : result, between: false };
  }
  return { next: null, finished };
}
