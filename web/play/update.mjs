// Offline update regression for the assembled Pages bundle.
// Usage: node web/play/update.mjs <site directory> [webkit]
//
// One package is served as three releases. Each has its own cache version and
// a marked stylesheet, so a page shows which release it runs. The first update
// takes over after the old tab closes. The second is still waiting when the
// whole browser closes.
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { serve } from "./serve.mjs";

const { chromium, webkit } = createRequire(new URL("../../viewer/package.json", import.meta.url))("playwright");
const engine = process.argv[3] === "webkit" ? webkit : chromium;
const stamp = /const version = "[0-9a-f]{64}"/;
let release = 1;

const server = await serve(process.argv[2], (path, body) => {
  if (path.endsWith("/play/sw.js")) {
    assert.match(String(body), stamp);
    return String(body).replace(stamp, 'const version = "release-' + release + '"');
  }
  return path.endsWith("/play/play.css") ? body + "\n:root { --release: " + release + "; }\n" : body;
});
const site = "http://127.0.0.1:" + server.address().port + "/mtg-kernel/";
const play = site + "play/";
const prefix = "mtgk-play-" + play + "-";
const cache = number => prefix + "release-" + number;
const newest = prefix + "newest";
// The second name belongs to a copy of Play in the folder "-beta".
const unrelated = { "someone-elses-cache": 1, [prefix + "beta/-release-1"]: 1 };

const profile = await mkdtemp(join(tmpdir(), "play-update-"));
const launch = () => engine.launchPersistentContext(profile, {
  viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true,
});
let context, page, hand, size;
const errors = [];
const button = name => page.getByRole("button", { name, exact: true });
const cards = () => page.locator(".hand-grid .card").allTextContents();

async function open() {
  page = await context.newPage();
  page.setDefaultTimeout(45000);
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(play);
}

// The number of files in every cache of this origin, by name, without the note
// about the last installed version.
const stored = tab => tab.evaluate(async newest => {
  const counts = {};
  for (const name of await caches.keys()) {
    if (name !== newest) counts[name] = (await (await caches.open(name)).keys()).length;
  }
  return counts;
}, newest);
const holding = (...numbers) => ({ ...unrelated, ...Object.fromEntries(numbers.map(number => [cache(number), size])) });

// Wait on the names alone. Opening a cache by name would create it again if
// the worker had just removed it.
async function settles(tab, expected, message) {
  const names = Object.keys(expected).sort();
  const current = () => tab.evaluate(async newest =>
    (await caches.keys()).filter(name => name !== newest).sort(), newest);
  for (let tries = 0; tries < 150 && !isDeepStrictEqual(await current(), names); tries++) {
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.deepEqual(await current(), names, message);
  assert.deepEqual(await stored(tab), expected, message);
}

// Open Play from a bookmark and wait until its worker has finished cleaning up.
async function opensAgain() {
  await page.goto(play + "?from=bookmark");
  await page.evaluate(lock => navigator.locks.request(lock, () => {}), prefix);
}

async function resumes(number) {
  await button("Resume game").tap();
  await button("Keep 7").waitFor();
  assert.deepEqual(await cards(), hand, "the saved hand should survive");
  const shown = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--release"));
  assert.equal(Number(shown), number, "the page should run release " + number);
}

async function resumesOffline(number) {
  await context.setOffline(true);
  await page.reload({ waitUntil: "domcontentloaded" });
  await resumes(number);
  await context.setOffline(false);
}

// Install the next release while the open tab keeps the current one in use. An
// empty cache stands in for a failed first try, and this tab for another one
// that is just removing that cache. The install has to wait for it.
async function publish(number, { leavesNote = true } = {}) {
  release = number;
  await page.evaluate(async ({ lock, leftover }) => {
    const registration = await navigator.serviceWorker.getRegistration();
    await caches.open(leftover);
    const next = await navigator.locks.request(lock, async () => {
      await registration.update();
      const worker = registration.installing || registration.waiting;
      if (!worker) throw new Error("no update was found");
      const waits = async () => (await navigator.locks.query()).pending.some(request => request.name === lock);
      for (let tries = 0; !await waits(); tries++) {
        if (tries === 200) throw new Error("the install did not wait for the cleanup");
        await new Promise(resolve => setTimeout(resolve, 50));
      }
      await caches.delete(leftover);
      return worker;
    });
    await new Promise((resolve, reject) => {
      const check = () => {
        if (next.state === "installed") resolve();
        if (next.state === "redundant") reject(new Error("the update could not be installed"));
      };
      next.addEventListener("statechange", check);
      check();
      setTimeout(() => reject(new Error("the update is still " + next.state)), 60000);
    });
  }, { lock: prefix, leftover: cache(number) });
  const note = await page.evaluate(async ({ newest, url }) =>
    (await caches.match(url, { cacheName: newest })).json(), { newest, url: play });
  assert.equal(note.version, "release-" + number, "the install should leave its name");
  assert(Math.abs(Date.now() - note.time) < 60000, "the install should leave the time");
  // An older worker leaves no note. The registration alone has to protect it.
  if (!leavesNote) await page.evaluate(name => caches.delete(name), newest);
  // The running game reloads on its own release. The waiting files stay.
  await page.reload();
  await resumes(number - 1);
  await resumesOffline(number - 1);
  assert.deepEqual(await stored(page), holding(number - 1, number), "a waiting update and the running game both need their files");
}

try {
  context = await launch();
  await open();
  await button("Start game").tap();
  await button("Keep 7").waitFor();
  hand = await cards();
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  size = (await stored(page))[cache(1)];
  assert(size > 15, "the first release should be stored for offline play");
  await page.evaluate(async names => {
    for (const name of names) await (await caches.open(name)).put("/kept", new Response("kept"));
  }, Object.keys(unrelated));
  assert.deepEqual(await stored(page), holding(1));

  // Closing the Play tab lets the update take over in the open browser.
  await publish(2, { leavesNote: false });
  const elsewhere = await context.newPage();
  await elsewhere.goto(site + "engine/basilisk-3.manifest.json");
  await page.close();
  await settles(elsewhere, holding(2), "the first release should go when the update takes over");
  await open();
  await resumes(2);
  await resumesOffline(2);

  // In WebKit, the activate event alone doesn't clean up after this restart.
  await publish(3);
  await context.close();
  context = await launch();
  await open();
  await resumes(3);
  await settles(page, holding(3), "the second release should go after a browser restart");
  await resumesOffline(3);
  assert.deepEqual(await stored(page), holding(3));

  // The registration can be a moment late to show a finished update. Here it
  // shows none, but the update left a note just now, so its files must stay.
  const installed = (version, minutesAgo) => page.evaluate(async ({ newest, url, version, minutesAgo }) =>
    (await caches.open(newest)).put(url, new Response(JSON.stringify({ version, time: Date.now() - minutesAgo * 60000 }))),
  { newest, url: play, version, minutesAgo });
  await page.evaluate(async name => (await caches.open(name)).put("/kept", new Response("kept")), cache(4));
  await installed("release-4", 0);
  await opensAgain();
  assert.deepEqual(await stored(page), { ...holding(3), [cache(4)]: 1 }, "a finished update needs its files");

  // An old note without a waiting update is from an install that never ended.
  // Its files go when Play opens, also from a bookmark.
  await installed("release-4", 2);
  await opensAgain();
  assert.deepEqual(await stored(page), holding(3), "files left behind should go when Play opens");
  assert.deepEqual(errors, []);
  console.log(engine.name(), "update handover, second try, browser restart, waiting update, saved game and offline files passed.");
} finally {
  try {
    await context?.close();
  } finally {
    server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 5 });
  }
}
