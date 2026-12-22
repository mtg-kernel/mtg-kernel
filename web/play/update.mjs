// Offline update regression for the assembled Pages bundle.
// Usage: node web/play/update.mjs <site directory> [webkit]
//
// One package is served as three releases. Each has its own cache version and
// a marked stylesheet, so a page shows which release it runs. The first update
// loses its files during the download and is tried again. It takes over after
// the old tab closes. The second is still waiting when the whole browser closes.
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
let lastFile, downloading;

const server = await serve(process.argv[2], async (path, body) => {
  if (path.endsWith("/play/basilisk-4.bin")) {
    downloading?.();
    await lastFile;
  }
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
const older = play + "older-caches";
// The second name belongs to a copy of Play in the folder "-beta".
const kept = [site + "kept"];
const unrelated = { "someone-elses-cache": kept, [prefix + "beta/-release-1"]: kept };

const profile = await mkdtemp(join(tmpdir(), "play-update-"));
const launch = () => engine.launchPersistentContext(profile, {
  viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true,
});
let context, page, hand, files;
const errors = [];
const button = name => page.getByRole("button", { name, exact: true });
const cards = () => page.locator(".hand-grid .card").allTextContents();

async function open() {
  page = await context.newPage();
  page.setDefaultTimeout(45000);
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(play);
}

// The files in every cache of this origin, by name. A version's list of older
// caches is not a file.
const stored = tab => tab.evaluate(async older => {
  const found = {};
  for (const name of await caches.keys()) {
    const entries = await (await caches.open(name)).keys();
    found[name] = entries.map(request => request.url).filter(url => url !== older).sort();
  }
  return found;
}, older);
const holding = (...numbers) => ({ ...unrelated, ...Object.fromEntries(numbers.map(number => [cache(number), files])) });
const store = names => page.evaluate(async ({ names, url }) => {
  for (const name of names) await (await caches.open(name)).put(url, new Response("kept"));
}, { names, url: kept[0] });

// Wait on the names alone. Opening a cache by name would create it again if
// the worker had just removed it.
async function settles(tab, expected, message) {
  const names = Object.keys(expected).sort();
  const current = () => tab.evaluate(async () => (await caches.keys()).sort());
  for (let tries = 0; tries < 150 && !isDeepStrictEqual(await current(), names); tries++) {
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.deepEqual(await current(), names, message);
  assert.deepEqual(await stored(tab), expected, message);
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

// Find the next release while the open tab keeps the current one in use.
const findUpdate = () => page.evaluate(async () => {
  const registration = await navigator.serviceWorker.getRegistration();
  await registration.update();
  self.update = registration.installing || registration.waiting;
  if (!self.update) throw new Error("no update was found");
});
const updateEnds = () => page.waitForFunction(() =>
  ["installed", "redundant"].includes(self.update.state) && self.update.state).then(state => state.jsonValue());

async function publish(number) {
  release = number;
  await findUpdate();
  assert.equal(await updateEnds(), "installed");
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
  assert.equal(hand.length, 7);
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  files = (await stored(page))[cache(1)];
  assert(files.length > 15, "the first release should be stored for offline play");
  await store(Object.keys(unrelated));
  assert.deepEqual(await stored(page), holding(1));

  // An older worker that takes over during the download removes the new files.
  // This tab does that here. The install has to fail, and a second try to work.
  release = 2;
  let finish;
  const started = new Promise(resolve => { downloading = resolve; });
  lastFile = new Promise(resolve => { finish = resolve; });
  await findUpdate();
  await started;
  assert(await page.evaluate(name => caches.delete(name), cache(2)), "the download should have a cache by now");
  finish();
  assert.equal(await updateEnds(), "redundant", "an update without its files must not wait to take over");

  // Closing the Play tab lets the update take over in the open browser.
  await publish(2);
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

  // The cleanup is over, so files that come later stay. That holds for a newer
  // release and for an older one that the site went back to.
  await store([cache(2), cache(4)]);
  await page.reload();
  await resumes(3);
  assert.deepEqual(await stored(page), { ...holding(3), [cache(2)]: kept, [cache(4)]: kept }, "later files should stay");
  assert.deepEqual(errors, []);
  console.log(engine.name(), "failed update, second try, handover, browser restart, saved game and offline files passed.");
} finally {
  try {
    await context?.close();
  } finally {
    server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 5 });
  }
}
