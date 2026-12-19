import assert from "node:assert/strict";
import test from "node:test";
import { commit, openStore } from "../../site/play/store.js";
import { fingerprint, loadCatalog, recentChanges, restore } from "../../site/play/runtime.js";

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
