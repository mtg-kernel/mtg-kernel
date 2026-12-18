// Exercise the real Manabrew components against tests/fixture.py.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const { chromium } = createRequire(resolve(process.argv[2], "package.json"))("playwright");
const browser = await chromium.launch({
  executablePath: process.argv[3],
  args: ["--enable-unsafe-swiftshader"],
});
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(15000);
  const errors = [];
  let submissions = 0;
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/api/pod")) submissions++;
  });
  page.on("pageerror", (err) => errors.push(err.message));
  const button = (name) => page.getByRole("button", { name, exact: true });
  const action = (name) => page.locator(".pod-menu").getByRole("button", { name, exact: true });
  const next = (round) => page.getByRole("button", { name: new RegExp("Play round " + round) });
  await page.goto(process.env.CUBE_URL);
  for (let i = 0; i < 45; i++) {
    await page.locator('.pod-progress progress[value="' + i + '"]').waitFor();
    if (i % 15 === 0) await button("Open booster").click();
    const card = page
      .locator('[aria-label="Current booster"] button[aria-label$="copy 1"]')
      .first();
    const pick = button(i < 23 ? "Pick to Mainboard" : "Pick to Pool");
    // The pack becomes interactive after its arrival animation. Retry only
    // selection, never the irreversible pick.
    for (let tries = 0; tries < 50 && !(await pick.isEnabled()); tries++) {
      await card.evaluate((element) => element.click());
      await page.waitForTimeout(120);
    }
    await pick.click();
  }
  const count = page.locator(".pod-build [role=status]");
  await page.getByText("23 / 40", { exact: true }).waitFor();
  const start = button("Play round 1");
  assert.ok(await start.isDisabled());
  for (let n = 0; n < 17; n++) await button("Add Plains").click();
  await button("Add Island").click();
  assert.equal(await count.innerText(), "41 / 40");
  assert.ok(await start.isDisabled());
  await button("Remove Island").click();
  await page.reload();
  await page.getByText("40 / 40", { exact: true }).waitFor();
  await start.click();
  await action("Keep").click();
  const phased = page.getByRole("region", { name: "Phased out" });
  assert.equal(await phased.count(), 0);
  await action("Play Plains [c1] as your land for the turn").click();
  await phased.waitFor();
  assert.match(await phased.innerText(), /Germ \[c2\].*Yours.*Token.*Tapped.*1 damage.*2 \+1\/\+1 counters/);
  assert.match(await phased.innerText(), /Nettlecyst \[c3\].*Theirs.*Phased out with Germ \[c2\]/);
  assert.equal(await phased.getByRole("button").count(), 0);
  await action("Decline the effect").waitFor();
  // Longer than the client's mana-only auto-pass window.
  await page.waitForTimeout(1700);
  await action("Decline the effect").click();
  await next(2).click();
  await action("Mulligan").click();
  await page.getByText(/You draw first .* 1 mulligan/).waitFor();
  await action("Keep").click();
  await action("Put back 1").waitFor();
  await action("Plains").nth(1).click();
  await action("Put back 1").click();
  await action("Pass priority").waitFor();
  await action("Concede game").click();
  await button("Keep playing").waitFor();
  const before = submissions;
  // Window-level game shortcuts must not answer through the dialog.
  await page.evaluate(() =>
    window.dispatchEvent(new KeyboardEvent("keydown", { key: " ", code: "Space", bubbles: true })),
  );
  await page.waitForTimeout(350);
  assert.equal(submissions, before);
  await button("Keep playing").click();
  await action("Pass priority").click();
  await action("Decline the effect").click();
  await next(3).click();
  await action("Concede game").click();
  await button("Keep playing").click();
  await action("Concede game").click();
  await button("Confirm concession").click();
  await page.getByRole("heading", { name: "Pod complete" }).waitFor();
  assert.equal(await page.locator("tbody tr").count(), 8);
  assert.equal(await page.locator("tr[data-you=true] td").innerText(), "6");
  assert.deepEqual(errors, []);
  console.log("Passed scripted draft, build, reload, three rounds and standings.");
} finally {
  await browser.close();
}
