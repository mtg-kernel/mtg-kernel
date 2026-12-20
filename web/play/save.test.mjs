import assert from "node:assert/strict";
import test from "node:test";
import { commit, openStore } from "../../site/play/store.js";
import { fingerprint, loadCatalog, recentChanges, requestFrame, restore } from "../../site/play/runtime.js";
import { chargeBot, deal as newDeal, expired, finish, info, pause, remaining, score } from "../../site/play/match.js";
import { createController } from "../../site/play/controller.js";
import { keepPassing, passOptions } from "../../site/play/priority.js";

const deal = { prompt: { prompt_seq: 11, actions: [{ label: "Keep 7", action_index: 0 }] } };
const main = { prompt: { prompt_seq: 12, actions: [{ label: "Pass priority", action_index: 0 }] } };
const game = {
  id: "A", revision: "build", setup: { decks: ["Burn", "Spy"] },
  answers: [{ checksum: await fingerprint(deal), action_index: 0 }],
  checksum: await fingerprint(main),
};

test("replay checks the decision before submitting its bound index, including the last frame", async () => {
  const requests = [];
  const engine = { request(message) {
    requests.push(message);
    return message.op === "new_game" ? deal : main;
  } };
  const runtime = { engine, revision: game.revision };
  await assert.rejects(restore({ ...runtime, revision: "older" }, game), /older engine/);
  assert.deepEqual(requests, []);
  const swapped = { ...game, answers: [{ checksum: game.checksum, action_index: 0 }] };
  await assert.rejects(restore(runtime, swapped), /no longer match/);
  assert.deepEqual(requests.splice(0), [{ op: "new_game", ...game.setup }]);
  assert.deepEqual(await restore(runtime, game), main);
  assert.deepEqual(requests[1], { op: "answer", prompt_seq: 11, action_index: 0 });
  await assert.rejects(restore(runtime, { ...game, checksum: "changed" }), /no longer match/);
  await assert.rejects(restore(runtime, { ...game, checksum: undefined }), /no longer match/);
});

test("the same tap in a second tab cannot overwrite, concede or reopen a newer game", () => {
  const before = { live: game, history: [] };
  const moved = { ...game, answers: [...game.answers, { action_index: 0 }] };
  const after = commit(before, "A/1", moved);
  assert.throws(() => commit(after, "A/1", moved), /another tab/);
  assert.throws(() => commit(after, "A/1", null, { result: "conceded" }), /another tab/);
  const finished = commit(after, "A/2", null, { result: "win" });
  assert.equal(finished.live, null);
  assert.deepEqual(finished.history, [{ result: "win" }]);
  assert.throws(() => commit(finished, "A/2", null, { result: "loss" }), /another tab/);
  const newDeal = commit(finished, null, { ...game, id: "B" });
  assert.throws(() => commit(newDeal, "A/1", moved), /another tab/);
});

test("unavailable IndexedDB uses volatile records, bounds history and keeps the live game on clear", async () => {
  const store = await openStore();
  assert.equal(store.durable, false);
  for (let i = 0; i < 102; i++) {
    await store.write(null, game);
    await store.write(game, null, { finished: i });
  }
  const { history } = await store.read();
  assert.equal(history.length, 100);
  assert.equal(history[0].finished, 101);
  assert.equal(history.at(-1).finished, 2);
  await store.write(null, game);
  await store.clear();
  assert.deepEqual(await store.read(), { live: game, history: [] });
});

test("changes compare public counts across new handles, never private zones or hidden IDs", () => {
  const row = (name, handle) => ({ stable: { name, handle } });
  const frame = (creatures, life) => ({ prompt: { state: {
    own_hand: [row("secret", "c8")],
    public: { turn: 5, life_totals: [life, 20], battlefield: [[], creatures], exile: [], graveyards: [[], []] },
  } } });
  const old = frame([row("Hero", "c2")], 20);
  const next = frame([row("Hero", "c3"), row("Hero", "c4")], 18);
  const changes = recentChanges([], old, next);
  assert.deepEqual(changes, [{ turn: 5, notes: ["Your life · 20 → 18", "Basilisk’s battlefield · Hero"] }]);
  assert.equal(recentChanges(changes, next, next), changes);
  const final = recentChanges(changes, next, { result: "loss", turn: 6, life: [0, 20] });
  assert.deepEqual(final[0], { turn: 6, notes: ["Your life · 18 → 0"] });
  assert.doesNotMatch(JSON.stringify(final), /secret|c[0-9]/);
});

test("an interrupted update never displays a card catalog with the wrong digest", async t => {
  t.mock.method(globalThis, "fetch", async url => url.pathname.endsWith("assets.json") ?
    Response.json({ cards: { bytes: 2, sha256: "0".repeat(64) } }) : new Response("{}"));
  await assert.rejects(loadCatalog(), /Game files changed/);
});

const options = { decks: ["Burn", "Faeries"], startingSeat: 1, search: "fast", bestOfThree: true };

test("alternate fixed decks from either seat and atomically advance exactly once per game", async () => {
  const store = await openStore();
  const first = newDeal(options, "build");
  assert.equal(first.clock, null);
  assert.doesNotMatch(JSON.stringify(info(first)), /seed|answers|revision/);
  await store.write(null, first);
  const { next } = finish(first, { result: "conceded", turn: 1 });
  assert(next.between);
  assert.deepEqual(score(next.games), [0, 1]);
  assert.equal(next.setup.starting_seat, 0);
  await store.write(first, next);
  assert.equal((await store.read()).history.length, 0);
  await assert.rejects(store.write(first, next), /another tab/);
  const second = newDeal({}, "build", (await store.read()).live);
  assert.equal(second.started, first.started);
  assert.deepEqual(second.setup.decks, first.setup.decks);
  assert.equal(second.setup.search, "fast");
  assert.notEqual(second.setup.seed, first.setup.seed);
  assert.notEqual(second.setup.bot_seed, first.setup.bot_seed);
  assert.equal(second.setup.starting_seat, 0);
  await store.write(next, second);
  await assert.rejects(store.write(next, newDeal({}, "build", next)), /another tab/);
  const end = finish(second, { result: "loss", turn: 12 });
  assert.equal(end.next, null);
  assert.equal(end.finished.result, "loss");
  assert.equal(end.finished.startingSeat, 1);
  assert.deepEqual(score(end.finished.games), [0, 2]);
  await store.write(second, null, end.finished);
  assert.equal((await store.read()).history.length, 1);
});

test("three games at most, including draws, and no invented win for abandoned or broken games", () => {
  for (const start of [0, 1]) {
    for (const [results, expected] of [
      [["win", "win"], "win"], [["draw", "draw", "draw"], "draw"],
      [["win", "loss", "draw"], "draw"], [["win", "draw", "draw"], "win"],
      [["loss", "win", "conceded"], "loss"], [["conceded", "win", "win"], "win"],
      [["win", "halted"], "halted"], [["loss", "limit"], "limit"], [["win", "interrupted"], "interrupted"],
    ]) {
      let current = newDeal({ ...options, startingSeat: start }, "build");
      for (const [i, result] of results.entries()) {
        assert.equal(current.setup.starting_seat, start ^ (i % 2));
        const { next, finished } = finish(current, { result, turn: 7 });
        if (next) {
          assert(i < results.length - 1);
          current = newDeal({}, "build", next);
        } else {
          assert.equal(i, results.length - 1);
          assert.equal(finished.result, expected);
          assert.equal(finished.startingSeat, start);
          assert.equal(finished.games.length, results.length - Number(["halted", "limit", "interrupted"].includes(result)));
        }
      }
    }
  }
  const single = newDeal({ ...options, bestOfThree: false, timed: true }, "build");
  assert.equal(single.clock, null);
  assert.equal(finish(single, { result: "conceded", turn: 2 }).finished.result, "conceded");
});

test("each clock is banked across games, stays paused between them and can override a lead", () => {
  const bank = 45 * 60000;
  const one = newDeal({ ...options, timed: true }, "build");
  one.clock.since = 1000;
  assert.deepEqual(remaining(one.clock, 500), [bank, bank]);
  const paused = chargeBot(pause(one, 2500), 240.5);
  assert.deepEqual(remaining(paused.clock, 1e10), [bank - 1500, bank - 240.5]);
  const { next } = finish(paused, { result: "win", turn: 10 });
  assert.deepEqual(remaining(next.clock, 1e10), [bank - 1500, bank - 240.5]);
  const two = newDeal({}, "build", next);
  assert.deepEqual(remaining(two.clock, 1e10), remaining(paused.clock));
  assert.equal(expired(two), null);
  const botFlag = chargeBot(two, bank);
  assert.equal(finish(botFlag, expired(botFlag)).finished.result, "win");
  two.clock.since = Date.now() - bank;
  const flag = pause(two);
  const { finished } = finish(flag, expired(flag));
  assert.equal(finished.timeout, 0);
  assert.equal(finished.result, "loss");
  assert.deepEqual(score(finished.games), [1, 0]);
  assert.throws(() => chargeBot(two, NaN), /clock/);
});

test("replay ignores new timings and verifies every decision when migrating the published sampler", async () => {
  const runtime = {
    revision: "build",
    engine: { request: msg => msg.op === "new_game" ? { ...deal, botMillis: 4 } : { ...main, botMillis: 51 } },
  };
  let charged;
  assert.deepEqual(requestFrame(runtime, { op: "answer" }, ms => { charged = ms; }), main);
  assert.equal(charged, 51);
  const legacy = { ...game, revision: "268270906947cdf91f0fb19ebca90e67c3572cf3ef102f750671d2a33e7a5472" };
  assert.deepEqual(await restore(runtime, legacy), main);
  await assert.rejects(restore(runtime, { ...legacy, checksum: "changed" }), /no longer match/);
  await assert.rejects(restore(runtime, { ...legacy, games: [] }), /older engine/);
});

function priority(phase, changes = {}) {
  const field = {
    turn: 5, phase, active_player: "p0", stack: [], life_totals: [20, 20],
    battlefield: [[], []], graveyards: [[], []], exile: [], combat: { ordered_attackers: [] }, ...changes,
  };
  return { prompt: { ...main.prompt, state: { public: field } } };
}

test("the suggested pass follows the turn, honors full control and never yields through a stack", () => {
  const own = priority("main1");
  assert.deepEqual(passOptions(own).map(o => o.target), ["begin_combat", "main2", "end", "turn", "once"]);
  assert.equal(passOptions(own, true)[0].target, "once");
  assert.equal(passOptions({ ...own, canAutoPass: true })[0].target, "turn");
  assert.equal(passOptions({ ...priority("begin_combat"), canAutoPass: true })[0].target, "main2");
  assert.equal(passOptions({ ...priority("upkeep", { active_player: "p1" }), canAutoPass: true })[0].label, "My turn");
  assert.equal(passOptions(priority("upkeep"))[0].target, "main1");
  assert.equal(passOptions(priority("upkeep", { active_player: "p1" }))[0].target, "end");
  assert.equal(passOptions(priority("end", { active_player: "p1" }))[0].label, "My turn");
  assert.equal(passOptions(priority("end"))[0].label, "End turn");
  assert.deepEqual(passOptions(priority("main2", { stack: [{}] })).map(o => o.target), ["once"]);
  assert.deepEqual(passOptions(priority("unexpected")).map(o => o.target), ["once"]);
  assert.deepEqual(passOptions(deal), []);
});

test("a phase stop only passes empty, advancing priority windows on the same turn", () => {
  const start = priority("main1");
  assert(keepPassing(start, priority("begin_combat"), "end"));
  assert(keepPassing(start, priority("end"), "turn"));
  assert(!keepPassing(start, priority("begin_combat"), "begin_combat"));
  assert(!keepPassing(start, priority("main2"), "begin_combat"));
  assert(!keepPassing(start, priority("end"), "end"));
  const card = { stable: { name: "Island", handle: "c1" } };
  const creature = { stable: { name: "Faerie", handle: "c2" } };
  for (const stop of [
    start, priority("upkeep"), priority("unknown"), priority("end", { turn: 6 }),
    priority("end", { active_player: "p1" }), priority("begin_combat", { stack: [{}] }),
    priority("declare_attackers", { combat: { ordered_attackers: [creature] } }),
    priority("declare_blockers", { combat: { ordered_attackers: [creature] } }),
    priority("begin_combat", { battlefield: [[], [card]] }),
    priority("main2", { life_totals: [19, 20] }), priority("main2", { graveyards: [[card], []] }),
    { ...priority("main2"), opening: {} }, { result: "win" }, deal,
  ]) assert.equal(keepPassing(start, stop, "turn"), false);
  const before = priority("upkeep", { battlefield: [[], [card]] });
  const renamed = { stable: { name: "Island", handle: "c4" } };
  assert(keepPassing(before, priority("draw", { battlefield: [[], [renamed]] }), "end"));
  renamed.tapped = true;
  assert(!keepPassing(before, priority("draw", { battlefield: [[], [renamed]] }), "end"));
});

function controller(onRequest) {
  return createController(async () => ({
    revision: "build",
    engine: { request(message) {
      onRequest?.(message);
      return { ...priority(message.op === "new_game" ? "main1" : "begin_combat"),
        canAutoPass: true, botMillis: message.op === "new_game" ? 50 : 200 };
    } },
  }));
}

test("a timed answer survives interruption, cannot be flagged by another tab and pays for search once", async t => {
  const store = await openStore();
  let now = 5000;
  t.mock.method(Date, "now", () => now);
  const tab = controller(message => {
    if (message.op === "answer") throw new Error("worker died");
  });
  const { active, frame } = await tab(store, { type: "start", ...options, timed: true });
  const first = (await store.read()).live;
  const answer = { type: "answer", id: active.id, seq: frame.prompt.prompt_seq, index: 0 };
  await assert.rejects(tab(store, { ...answer, index: 9 }), /choice has changed/);
  assert.deepEqual((await store.read()).live, first);
  now += 2500;
  await assert.rejects(tab(store, answer), /worker died/);
  const { live } = await store.read();
  assert.equal(live.clock.since, null);
  assert.equal(live.pending.checksum, first.checksum);
  assert.deepEqual(live.clock.left, [2697500, 2699950]);
  now += 3600000;
  const second = controller(() => { now += 10000; });
  const home = await second(store, { type: "home" });
  assert.equal(home.active.clock.since, null);
  assert.equal(home.history.length, 0);
  assert.doesNotMatch(JSON.stringify(home), /pending|checksum|seed/);
  await assert.rejects(store.write(first, null, { result: "loss" }), /another tab/);
  const resumed = await second(store, { type: "resume", id: live.id, moves: 0 });
  assert.equal(resumed.active.moves, 1);
  assert.deepEqual(resumed.active.clock.left, [2697500, 2699750]);
  assert.equal(resumed.active.clock.since, now);
  assert.equal((await store.read()).live.pending, undefined);
  await assert.rejects(tab(store, answer), /another tab/);
  now += 1000;
  const other = await second(store, { type: "resume", id: resumed.active.id, moves: 1 });
  assert.deepEqual(other.active.clock.left, [2696500, 2699750]);
  assert.equal(other.active.clock.since, now);
  now += 2696500;
  const flag = await second(store, { type: "expire", id: other.active.id, moves: 1 });
  assert.equal(flag.finished.timeout, 0);
  assert.equal(flag.finished.result, "loss");
  assert.equal(flag.history.length, 1);
});

test("automatic passes exempt only their scheduled delay, and stale tabs cannot deal twice", async t => {
  const store = await openStore();
  let now = 0;
  t.mock.method(Date, "now", () => now);
  const tab = controller();
  const start = await tab(store, { type: "start", ...options, timed: true });
  now = 1300;
  const pass = await tab(store, { type: "answer", id: start.active.id, seq: start.frame.prompt.prompt_seq,
    index: 0, automatic: "mana", delay: 900 });
  assert.equal(pass.active.clock.left[0], 2700000 - 400);
  const intermission = await tab(store, { type: "close", id: pass.active.id, moves: 1, concede: true });
  assert(intermission.active.between);
  const next = { type: "next", id: intermission.active.id, moves: 0 };
  now += 7200000;
  const two = await tab(store, next);
  assert.equal(two.active.clock.left[0], 2700000 - 400);
  assert.equal(two.active.startingSeat, 0);
  await assert.rejects(controller()(store, next), /game has changed/);
  assert.equal((await store.read()).live.id, two.active.id);
});
