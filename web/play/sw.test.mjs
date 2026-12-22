// Exact orders of events around an update of the Play page. A real browser
// can't be stopped at a chosen moment, so the real sw.js runs here against
// small stand-ins for the browser's storage, locks and list of versions.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = await readFile(new URL("../../site/play/sw.js", import.meta.url), "utf8");
const scope = "https://play.test/play/";
const prefix = "mtgk-play-" + scope + "-";
const newest = prefix + "newest";

function browser() {
  const stored = new Map();
  const registration = { scope, installing: null, waiting: null };
  const world = { stored, registration, time: 1e12, meanwhile: {} };

  // Lets a test do something while a worker waits for this storage call.
  const pause = async call => {
    const event = world.meanwhile[call];
    delete world.meanwhile[call];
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
          await pause("addAll");
          for (const request of requests) files.set(request.url, "file");
        },
        async put(url, response) { files.set(url, await response.text()); },
      };
    },
    async match(url, { cacheName }) {
      const text = stored.get(cacheName)?.get(url);
      await pause("match");
      return text === undefined ? undefined : new Response(text);
    },
    async keys() {
      await pause("keys");
      const names = [...stored.keys()];
      await pause("names found");
      return names;
    },
    async delete(name) { return stored.delete(name); },
  };
  let requests = 0;
  let last = Promise.resolve();
  const locks = {
    async request(name, options, work = options) {
      if (options.ifAvailable && requests) return work(null);
      requests++;
      const turn = last;
      const result = turn.then(() => work({ name }));
      last = result.catch(() => {}).then(() => { requests--; });
      return result;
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
      caches, navigator: { locks }, Request, Response, URL, Date: { now: () => world.time },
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
  // The worker before this one takes no turns and leaves no note.
  world.oldInstall = async (version, download) => {
    const cache = await caches.open(prefix + version);
    await download;
    await cache.addAll([{ url: scope }]);
  };
  world.versions = () => [...stored.keys()].filter(name => name !== newest).map(name => name.replace(prefix, "")).sort();
  world.complete = version => stored.get(prefix + version)?.has(scope) ?? false;
  return world;
}

// Version "a" is in charge, and its own install is long over.
async function running() {
  const world = browser();
  const a = world.worker("a");
  await a.install();
  world.time += 3600000;
  return { world, a };
}

test("an install leaves its name and the time once its files are stored", async () => {
  const { world } = await running();
  world.meanwhile.addAll = () => assert.equal(JSON.parse(world.stored.get(newest).get(scope)).version, "a");
  await world.worker("b").install();
  assert.deepEqual(JSON.parse(world.stored.get(newest).get(scope)), { version: "b", time: world.time });
  assert(world.complete("b"));
});

test("a version keeps a waiting update that left no note", async () => {
  const { world, a } = await running();
  await world.oldInstall("old");
  world.registration.waiting = {};
  await a.opens();
  assert(world.complete("old"));
});

test("a version keeps an update that starts while the cleanup runs", async () => {
  for (const moment of ["match", "keys", "names found"]) {
    const { world, a } = await running();
    let finishDownload, installed;
    const download = new Promise(resolve => { finishDownload = resolve; });
    world.meanwhile[moment] = () => {
      world.registration.installing = {};
      installed = world.oldInstall("old", download);
    };
    await a.opens();
    finishDownload();
    await installed;
    assert(world.complete("old"), "started during " + moment);
  }
});

test("a finished update that the browser doesn't show yet is safe for a minute", async () => {
  const { world, a } = await running();
  await world.worker("b").install();
  world.time += 59999;
  await a.opens();
  assert(world.complete("b"));
  // Without a waiting update, that install never ended. Its files go.
  world.time += 1;
  await a.opens();
  assert.deepEqual(world.versions(), ["a"]);
});

test("a missing note doesn't stop the cleanup", async () => {
  const { world, a } = await running();
  await world.oldInstall("left behind");
  world.stored.delete(newest);
  await a.opens();
  assert.deepEqual(world.versions(), ["a"]);
});

test("a cleanup leaves a download alone, and a download waits for a cleanup", async () => {
  // The browser's list stays empty here, so that only the turns can help.
  const { world, a } = await running();
  const b = world.worker("b");
  world.meanwhile.addAll = async () => {
    await a.activate();
    await a.opens();
    throw new Error("offline");
  };
  await assert.rejects(b.install(), /offline/);
  assert.deepEqual(world.versions(), ["a", "b"], "the failed try leaves its cache behind");

  let secondTry;
  world.meanwhile["names found"] = () => { secondTry = b.install(); };
  await a.opens();
  await secondTry;
  assert(world.complete("b"));
});

test("the version that takes over removes only older files of the same page", async () => {
  const { world } = await running();
  const b = world.worker("b");
  await b.install();
  for (const name of ["someone-elses-cache", prefix + "beta/-a"]) world.stored.set(name, new Map());
  await b.activate();
  assert.deepEqual(world.versions(), ["b", "beta/-a", "someone-elses-cache"]);
});
