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
const firstStart = Promise.withResolvers();
let downloads = 0;
const types = {
  ".js": "text/javascript", ".html": "text/html", ".css": "text/css",
  ".webmanifest": "application/manifest+json", ".json": "application/json",
  ".txt": "text/plain", ".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp",
};

async function serve(root) {
  const server = createServer(async (request, response) => {
    try {
      const path = new URL(request.url, "http://localhost").pathname;
      if (!path.startsWith("/mtg-kernel/")) throw new Error();
      const file = resolve(root, path.slice("/mtg-kernel/".length), path.endsWith("/") ? "index.html" : "");
      if (!file.startsWith(root + sep)) throw new Error();
      // Reproduce tapping Start before the first offline install completes.
      if (path.endsWith("/play.wasm.gz")) {
        downloads++;
        await firstStart.promise;
      }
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
  const settled = () => page.locator("main:not([aria-busy]):not(:has(.passing))").waitFor();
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

  await page.setViewportSize({ width: 320, height: 568 });
  await page.goto(new URL("../", url).href);
  const entry = page.getByRole("link", { name: "Play against Basilisk" });
  await entry.waitFor();
  // Check the rendered glyphs, since a shrinking flex item can be narrower
  // than its text. Wide system fonts previously pushed Play onto its own row.
  for (const width of [320, 521, 561]) {
    await page.setViewportSize({ width, height: 568 });
    for (const font of ["", '"DejaVu Sans", Verdana, sans-serif']) {
      const layout = await entry.evaluate((link, font) => {
        document.querySelector(".topbar").style.fontFamily = font;
        const range = document.createRange();
        range.selectNodeContents(document.querySelector(".brand-text strong"));
        const brand = range.getBoundingClientRect();
        const button = link.getBoundingClientRect();
        return { brand: brand.toJSON(), button: button.toJSON() };
      }, font);
      const { brand, button } = layout;
      const info = JSON.stringify({ width, font, ...layout });
      assert(button.left >= brand.right && button.right <= width && button.height >= 44, info);
      assert(button.top <= brand.top && button.bottom >= brand.bottom, info);
    }
  }
  await page.locator(".topbar").evaluate(bar => { bar.style.fontFamily = ""; });
  await page.setViewportSize({ width: 320, height: 568 });
  await entry.tap();
  await button("Start game").waitFor();
  assert.equal(page.url(), url);
  await page.setViewportSize({ width: 390, height: 844 });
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
  for (const [deck, card, other] of [["CawGates", "The Modern Age", "Vector Glider"], ["Spy", "Sagu Wildling", "Roost Seek"]]) {
    await tap(deck);
    await tap("Deck list");
    await dialog.locator(".row").filter({ hasText: card }).tap();
    await dialog.getByText(other, { exact: true }).tap();
    await dialog.locator("details[open] p").waitFor();
    await tap("Close");
  }
  await tap("Affinity");
  assert.equal(await button("Affinity").getAttribute("aria-pressed"), "true");
  await tap("Burn");
  await tap(/Basilisk’s deck,/);
  await dialog.getByRole("button", { name: "Rally", exact: true }).tap();
  await tap("Draw first");
  await tap("Play first");
  await tap("Start game");
  firstStart.resolve();
  await button("Keep 7").waitFor();
  if (server) assert.equal(downloads, 1, "the game should reuse the offline engine download");
  await shot("deal");
  assert.equal(await page.locator(".hand-grid .card").count(), 7);
  await page.setViewportSize({ width: 930, height: 430 });
  const grid = await page.locator(".hand-grid").boundingBox();
  const footer = await page.locator(".controls").boundingBox();
  assert(grid.y + grid.height <= footer.y, "opening hand should fit above landscape controls");
  await shot("deal-landscape");
  await page.setViewportSize({ width: 390, height: 844 });
  assert.doesNotMatch(await page.locator(".opening").innerText(), /Goblin Bushwhacker|Experimental Synthesizer/);
  await page.locator(".hand-grid .card").first().tap();
  await dialog.locator(".rules").waitFor();
  await shot("card");
  await tap("Close");
  await tap("Mulligan to 6");
  await page.getByText("Choose a card", { exact: true }).waitFor();
  const spells = page.locator(".hand-grid .card").filter({ hasNotText: "Mountain" });
  await (await spells.count() ? spells : page.locator(".hand-grid .card")).first().tap();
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
  await tap(/Your hand · /);
  await dialog.locator(".card").first().tap();
  await dialog.locator(".rules").waitFor();
  await tap("Back");
  await dialog.getByText("Your hand", { exact: true }).waitFor();
  await tap("Close");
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
    await tap("Recent changes");
    await dialog.getByText(/Your battlefield · Mountain/).first().waitFor();
    await tap("Close");
    await tap("Pass to Combat");
    await settled();
    await page.getByText("Begin combat", { exact: true }).waitFor();
    await tap("Pass options");
    await dialog.getByRole("button", { name: "Pass once" }).waitFor();
    await shot("pass-options");
    await tap("To end step");
    await settled();
    await page.getByText("End step", { exact: true }).waitFor();
    await shot("end-step");
    await tap("Game menu");
    await tap("Full control · Off");
    await button("Pass once").waitFor();
    await tap("Game menu");
    await tap("Full control · On");
    await button("End turn").waitFor();
  } else {
    await dialog.locator(".action").first().tap();
  }
  await tap("Game menu");
  await tap("Save and exit");
  await tap("Resume game");
  await page.locator(".battle").waitFor();
  await page.setViewportSize({ width: 320, height: 568 });
  await shot("board-320");
  await tap("Recent changes");
  if (await page.locator('[data-zone="you"] .card').count()) assert.match(await dialog.innerText(), /Your battlefield/);
  await tap("Close");
  await page.setViewportSize({ width: 844, height: 390 });
  await shot("board-landscape");
  await tap("Game menu");
  await tap("Concede game");
  await tap("Concede");
  await dialog.getByText("Conceded", { exact: true }).waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  await tap("Rematch");
  await tap("Keep 7");
  // Play a passive game using just the public controls. No access to the
  // worker, hands in storage or test-only deal hooks is needed.
  for (let steps = 0; steps < 120; steps++) {
    await settled();
    if (await dialog.isVisible()) break;
    const pass = page.locator(".advance button").first();
    if (await pass.isVisible()) await pass.tap();
    else {
      await tap(/Choose action \(/);
      await dialog.locator(".action").first().tap();
    }
  }
  await dialog.getByText(/^(Victory|Defeat|Draw)$/).waitFor();
  await shot("terminal");
  await tap("Choose decks");
  await page.reload();
  await tap("History");
  assert.match(await dialog.innerText(), /Burn vs Rally/);
  assert.equal(await dialog.locator(".history-item").count(), 2);
  await tap("Clear history");
  await tap("Clear history");
  await dialog.waitFor({ state: "hidden" });
  await page.locator("main:not([aria-busy])").waitFor();
  await tap("History");
  assert.match(await dialog.innerText(), /finished games will appear/);
  await tap("Close");

  await tap("Best of 3");
  assert.equal(await button("Untimed").getAttribute("aria-pressed"), "true");
  await tap("Draw first");
  await tap("About search");
  assert.match(await dialog.innerText(), /simulation budget/);
  await tap("Close");
  await tap("Fast");
  await shot("match");
  await tap("45 min each");
  await shot("timed");
  const start = await button("Start match").boundingBox();
  assert(start.y + start.height <= 845);
  await tap("Start match");
  await button("Keep 7").waitFor();
  assert.match(await page.locator(".turn").innerText(), /You draw first/);
  assert.match(await page.locator(".match-score").innerText(), /Game 1 · You 0–0 Basilisk/);
  assert.match(await page.locator(".clock").innerText(), /You \d+:\d\d/);
  await shot("timed-opening");
  await tap("Keep 7");
  await page.locator(".battle").waitFor();
  await shot("timed-board");
  await tap("Game menu");
  assert.match(await dialog.innerText(), /Fast search/);
  await tap("Concede game");
  await tap("Concede");
  await button("Play next game").waitFor();
  assert.match(await page.locator(".resume").innerText(), /You 0–1 Basilisk/);
  assert.match(await page.locator(".resume").innerText(), /Game 2 · On the play/);
  const paused = await page.locator(".clock").innerText();
  await shot("between");
  await context.setOffline(true);
  await page.reload({ waitUntil: "domcontentloaded" });
  await button("Play next game").waitFor();
  assert.equal(await page.locator(".clock").innerText(), paused);
  await tap("Play next game");
  await button("Keep 7").waitFor();
  assert.match(await page.locator(".turn").innerText(), /You play first/);
  const second = await page.locator(".hand-grid .card").allTextContents();
  await page.reload({ waitUntil: "domcontentloaded" });
  await tap("Resume game");
  await button("Keep 7").waitFor();
  assert.deepEqual(await page.locator(".hand-grid .card").allTextContents(), second);
  assert.match(await page.locator(".match-score").innerText(), /Game 2 · You 0–1 Basilisk/);
  await context.setOffline(false);
  await tap("Game menu");
  await tap("Concede game");
  await tap("Concede");
  await dialog.getByText("Match · Defeat", { exact: true }).waitFor();
  assert.match(await dialog.innerText(), /You 0–2 Basilisk/i);
  await shot("match-result");
  await tap("Choose decks");
  await tap("History");
  assert.equal(await dialog.locator(".match-history").count(), 1);
  await dialog.locator("summary").tap();
  assert.equal(await dialog.locator(".results .history-item").count(), 2);
  await tap("Close");

  await tap("Untimed");
  await tap("Deep");
  await tap("Start match");
  await tap("Keep 7");
  await page.locator(".battle").waitFor();
  assert.equal(await page.locator(".clock").count(), 0);
  await tap("Game menu");
  assert.match(await dialog.innerText(), /Deep search/);
  await tap("Save and exit");
  await tap("End match");
  await dialog.getByRole("button", { name: "End match", exact: true }).tap();
  await button("Start match").waitFor();
  assert.deepEqual([...external], []);
  assert.deepEqual(errors, []);
  console.log(engine.name(), "touch, layout, mulligan, offline restore, stops, match play, search, clock, concession and history passed.");
} finally {
  firstStart.resolve();
  await browser?.close();
  server?.close();
}
