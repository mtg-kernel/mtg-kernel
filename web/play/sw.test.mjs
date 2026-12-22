// Exact orders of events around an update of the Play page. A real browser
// can't be stopped at a chosen moment, so the real sw.js runs here against a
// small stand-in for the browser's storage.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = await readFile(new URL("../../site/play/sw.js", import.meta.url), "utf8");
const scope = "https://play.test/play/";
const prefix = "mtgk-play-" + scope + "-";

function browser() {
  const stored = new Map();
  // The browser's list of versions stays empty unless a test fills it, so the
  // other tests show what is safe even before an update appears there. `during`
  // lets a test do something, or fail, at one step of an install or a cleanup.
  const registration = { scope, installing: null, waiting: null };
  const world = { stored, registration, during: {} };
  const pause = async step => {
    const event = world.during[step];
    delete world.during[step];
    await event?.();
  };
  // Deleting a cache only removes its name, as in a browser. A download can go
  // on filling it, but nobody finds those files again.
  const caches = {
    async open(name) {
      if (!stored.has(name)) stored.set(name, new Map());
      const files = stored.get(name);
      return {
        async addAll(requests) {
          await pause("download");
          for (const request of requests) files.set(request.url, "file");
        },
        async put(url, response) {
          await pause("list");
          files.set(url, await response.text());
        },
        async match(url) { return files.has(url) ? new Response(files.get(url)) : undefined; },
        async delete(url) { return files.delete(url); },
      };
    },
    async has(name) { return stored.has(name); },
    async keys() { return [...stored.keys()]; },
    async delete(name) {
      await pause("delete");
      return stored.delete(name);
    },
  };

  world.worker = version => {
    const handlers = {};
    runInNewContext(source.replace("PLAY_CACHE_VERSION", version), {
      self: {
        registration,
        clients: { claim: async () => {} },
        addEventListener: (type, handler) => { handlers[type] = handler; },
      },
      caches, Request, Response, URL,
    });
    const send = async (type, details) => {
      const work = [];
      handlers[type]({ waitUntil: promise => work.push(promise), ...details });
      await Promise.all(work);
    };
    return {
      install: () => send("install"),
      activate: () => send("activate"),
      opens: () => send("fetch", { request: { mode: "navigate", method: "GET", url: scope + "?from=bookmark" } }),
    };
  };
  // The worker before this one removes every other version when it takes over.
  world.oldActivate = version => {
    for (const name of [...stored.keys()]) if (name.startsWith(prefix) && name !== prefix + version) stored.delete(name);
  };
  world.versions = () => [...stored.keys()].map(name => name.replace(prefix, "")).sort();
  world.complete = version => stored.get(prefix + version)?.has(scope) ?? false;
  return world;
}

// Version "a" is in charge, and "b" is waiting to replace it.
async function waiting() {
  const world = browser();
  const a = world.worker("a");
  await a.install();
  await a.activate();
  const b = world.worker("b");
  await b.install();
  await a.opens();
  assert(world.complete("a") && world.complete("b"), "the running game and the update both need their files");
  return { world, a, b };
}

test("the version that takes over removes only older files of the same page", async () => {
  const world = browser();
  for (const name of ["someone-elses-cache", prefix + "beta/-a", prefix + "left behind"]) world.stored.set(name, new Map());
  await world.worker("a").install();
  const b = world.worker("b");
  await b.install();
  await b.activate();
  assert.deepEqual(world.versions(), ["b", "beta/-a", "someone-elses-cache"]);
  assert(world.complete("b"));
});

test("a version that took over without an activate event cleans up on the first visit", async () => {
  const { world, b } = await waiting();
  await b.opens();
  assert.deepEqual(world.versions(), ["b"]);
});

test("a cleanup that failed or had to wait is done on a later visit", async () => {
  const { world, b } = await waiting();
  world.registration.installing = {};
  await b.activate();
  assert.deepEqual(world.versions(), ["a", "b"], "another version is installing");
  world.registration.installing = null;
  world.during.delete = () => { throw new Error("busy"); };
  await assert.rejects(b.opens(), /busy/);
  assert.deepEqual(world.versions(), ["a", "b"]);
  await b.opens();
  assert.deepEqual(world.versions(), ["b"]);
});

test("a version keeps every file that is stored after its own install", async () => {
  const { world, b } = await waiting();
  const c = world.worker("c");
  // "b" takes over while "c" downloads. The first try then fails.
  world.during.download = async () => {
    await b.activate();
    await b.opens();
    throw new Error("offline");
  };
  await assert.rejects(c.install(), /offline/);
  assert.deepEqual(world.versions(), ["b", "c"], "only the older files go");
  world.during.download = () => b.opens();
  await c.install();
  await b.opens();
  assert(world.complete("b") && world.complete("c"));
  await c.activate();
  assert.deepEqual(world.versions(), ["c"]);
});

test("the site can go back to an earlier version", async () => {
  const { world, a, b } = await waiting();
  await b.activate();
  assert.deepEqual(world.versions(), ["b"]);
  world.during.download = () => b.opens();
  await a.install();
  await b.opens();
  assert(world.complete("a") && world.complete("b"));
  await a.activate();
  assert.deepEqual(world.versions(), ["a"]);
});

test("a version that comes back keeps its files while the browser lists it", async () => {
  for (const state of ["installing", "waiting"]) {
    const { world, a, b } = await waiting();
    // The running version is installed again, so its list names "b".
    await a.install();
    await b.install();
    world.registration[state] = {};
    await a.opens();
    assert(world.complete("a") && world.complete("b"), state);
    world.registration[state] = null;
    await b.activate();
    assert.deepEqual(world.versions(), ["b"]);
  }
});

test("a failed return to the running version doesn't cost the waiting one its files", async () => {
  const { world, a, b } = await waiting();
  world.registration.waiting = {};
  world.during.download = () => { throw new Error("offline"); };
  await assert.rejects(world.worker("a").install(), /offline/);
  await a.opens();
  assert(world.complete("a") && world.complete("b"));
  world.registration.waiting = null;
  await b.activate();
  assert.deepEqual(world.versions(), ["b"]);
});

test("an install that can't store its list downloads nothing", async () => {
  const { world } = await waiting();
  let downloads = 0;
  world.during.download = () => { downloads++; };
  world.during.list = () => { throw new Error("full"); };
  await assert.rejects(world.worker("c").install(), /full/);
  assert.equal(downloads, 0);
  assert(!world.complete("c"));
});

test("an install fails if an older version removed its files, and works the next time", async () => {
  for (const step of ["list", "download"]) {
    const { world } = await waiting();
    const c = world.worker("c");
    world.during[step] = () => world.oldActivate("b");
    await assert.rejects(c.install(), /removed/, step);
    assert.deepEqual(world.versions(), ["b"]);
    await c.install();
    assert(world.complete("b") && world.complete("c"));
  }
});
