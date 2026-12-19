// Mobile regression for the assembled Pages bundle or its deployed URL.
// Usage: node web/play/browser.mjs <site directory or https://.../play/> [webkit]
import assert from "node:assert/strict";
import { mkdir, readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { extname, join, resolve, sep } from "node:path";
import { once } from "node:events";

const { chromium, webkit } = createRequire(new URL("../../viewer/package.json", import.meta.url))("playwright");
const source = process.argv[2];
const engine = process.argv[3] === "webkit" ? webkit : chromium;
const evidence = process.env.PLAY_SCREENSHOTS;
const types = {
  ".js": "text/javascript", ".html": "text/html", ".css": "text/css",
  ".webmanifest": "application/manifest+json", ".json": "application/json",
  ".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp",
};

async function serve(root) {
  const server = createServer(async (request, response) => {
    try {
      const path = new URL(request.url, "http://localhost").pathname;
      if (!path.startsWith("/mtg-kernel/")) throw new Error();
      const file = resolve(root, path.slice("/mtg-kernel/".length), path.endsWith("/") ? "index.html" : "");
      if (!file.startsWith(root + sep)) throw new Error();
      const body = await readFile(file);
      response.writeHead(200, { "Content-Type": types[extname(file)] || "application/octet-stream" });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return server;
}

const server = source.startsWith("https://") ? null : await serve(resolve(source));
const url = server ? "http://127.0.0.1:" + server.address().port + "/mtg-kernel/play/" : source;
let browser;
try {
  browser = await engine.launch();
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2,
  });
  const page = await context.newPage();
  page.setDefaultTimeout(45000);
  const errors = [];
  const external = new Set();
  page.on("pageerror", error => errors.push(error.message));
  context.on("request", request => {
    if (new URL(request.url()).origin !== new URL(url).origin) external.add(request.url());
    assert.equal(request.method(), "GET");
  });
  const button = name => page.getByRole("button", { name, exact: typeof name === "string" });
  const tap = name => button(name).tap();
  const dialog = page.getByRole("dialog");
  async function shot(name) {
    const metrics = await page.evaluate(() => ({
      width: document.documentElement.clientWidth, content: document.documentElement.scrollWidth,
    }));
    assert.equal(metrics.width, metrics.content, name + " should fit horizontally");
    if (evidence) {
      await mkdir(evidence, { recursive: true });
      await page.screenshot({ path: join(evidence, engine.name() + "-" + name + ".png"), scale: "css" });
    }
  }

  await page.goto(url);
  await button("Start game").waitFor();
  assert.equal(await page.locator(".deck").count(), 6);
  await shot("home");
  for (const [width, height] of [[320, 568], [844, 390], [1280, 800]]) {
    await page.setViewportSize({ width, height });
    await shot("home-" + width);
  }
  await page.setViewportSize({ width: 390, height: 844 });
  await tap("Deck list");
  assert.match(await dialog.innerText(), /60 cards/);
  await dialog.locator(".row").first().tap();
  await dialog.locator(".rules").waitFor();
  await tap("Close");
  await tap("Affinity");
  assert.equal(await button("Affinity").getAttribute("aria-pressed"), "true");
  await tap("Burn");
  await tap(/Basilisk’s deck,/);
  await dialog.getByRole("button", { name: "Rally", exact: true }).tap();
  await tap("Draw first");
  await tap("Play first");
  await tap("Start game");
  await button("Keep 7").waitFor();
  await shot("deal");
  assert.equal(await page.locator(".hand-grid .card").count(), 7);
  await page.locator(".hand-grid .card").first().tap();
  await dialog.locator(".rules").waitFor();
  await shot("card");
  await tap("Close");
  await tap("Mulligan to 6");
  await page.getByText("Choose a card", { exact: true }).waitFor();
  await page.locator(".hand-grid .card").first().tap();
  await dialog.locator(".action").first().tap();
  await button("Keep 6").waitFor();
  const hand = await page.locator(".hand-grid .card").allTextContents();
  assert.equal(hand.length, 6);
  await page.waitForFunction(() => !!navigator.serviceWorker?.controller);
  // A real reload also tears down the WASM worker and all in-memory state.
  await context.setOffline(true);
  await page.reload({ waitUntil: "domcontentloaded" });
  await tap("Resume game");
  await button("Keep 6").waitFor();
  assert.deepEqual(await page.locator(".hand-grid .card").allTextContents(), hand);
  await context.setOffline(false);
  await tap("Keep 6");
  await page.locator(".battle").waitFor();
  await shot("board");
  await tap("Zones and stack");
  await dialog.getByText(/Your graveyard/).waitFor();
  await tap("Close");
  await tap(/Actions \(|Choose action \(/);
  assert(await dialog.locator(".action").count() >= 2);
  const land = dialog.locator(".action").filter({ hasText: /^Play .* as your land/ });
  await shot("actions");
  if (await land.count()) {
    await land.first().tap();
    await page.locator('[data-zone="you"] .card').first().waitFor();
  } else {
    await dialog.locator(".action").first().tap();
  }
  await tap("Game menu");
  await tap("Save and exit");
  await tap("Resume game");
  await page.locator(".battle").waitFor();
  await page.setViewportSize({ width: 320, height: 568 });
  await shot("board-320");
  await page.setViewportSize({ width: 844, height: 390 });
  await shot("board-landscape");
  await tap("Game menu");
  await tap("Concede game");
  await tap("Concede");
  await dialog.getByText("Conceded", { exact: true }).waitFor();
  await tap("Choose decks");
  await page.reload();
  await tap("History");
  assert.match(await dialog.innerText(), /Burn vs Rally/);
  await tap("Clear history");
  await tap("Clear history");
  await dialog.waitFor({ state: "hidden" });
  await page.locator("main:not([aria-busy])").waitFor();
  await tap("History");
  assert.match(await dialog.innerText(), /finished games will appear/);
  assert.deepEqual([...external], []);
  assert.deepEqual(errors, []);
  console.log(engine.name(), "touch, layout, mulligan, offline resume, play, history and clear passed.");
} finally {
  await browser?.close();
  server?.close();
}
