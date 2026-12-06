import { expect, test } from "@playwright/test";
import { parkFirstJson, parkFirstText } from "./park.js";
import { measureRows } from "./rows.js";
import { signIn } from "./sign-in.js";

test("search, expand and page logs", async ({ page }) => {
  await signIn(page, "/");
  await page.getByLabel("Message contains").fill("order");
  await page.getByRole("button", { name: "Search", exact: true }).click();

  const logs = page.getByRole("list", { name: "Logs, newest first" });
  await expect(page.getByRole("status")).toContainText("Showing 100 logs, newest first");
  await expect(logs.getByRole("listitem")).toHaveCount(100);

  const newest = logs.getByRole("listitem").filter({ hasText: "order 150 placed" });
  await newest.click();
  await expect(page.getByRole("heading", { name: "Resource attributes" })).toBeVisible();
  await expect(page.locator("#log-detail")).toContainText("deployment.environment");

  await page.getByRole("button", { name: "Load older logs" }).click();
  await expect(page.getByRole("status")).toContainText("Showing 150 logs");
  await expect(logs.getByRole("listitem")).toHaveCount(150);
  await expect(page.getByText("No older logs in this range.")).toBeVisible();
  await expect(logs.getByRole("listitem").filter({ hasText: "order 1 placed" })).toBeVisible();
});

test("log details show integers above 2^53 exactly", async ({ page }) => {
  await signIn(page, "/?range=1h&text=card%20expired");
  const logs = page.getByRole("list", { name: "Logs, newest first" });
  for (const [env, id] of [["production", "9007199254740993"], ["staging", "9007199254740992"]]) {
    const item = logs.getByRole("listitem").filter({ hasText: `card expired (${env})` });
    await item.click();
    await expect(page.locator("#log-detail").getByText(id, { exact: true })).toHaveCount(2);
  }
});

test("integer log bodies and nested values above 2^53 show exactly", async ({ page }) => {
  await signIn(page, "/?range=1h&attr=body.kind%3Dint");
  await expect(page.getByRole("status")).toContainText("Showing 3 logs");
  const logs = page.getByRole("list", { name: "Logs, newest first" });
  const item = (text) => logs.getByRole("listitem").filter({ hasText: text });

  await expect(item("9007199254740999")).toHaveCount(1);
  await expect(item("9007199254741000")).toHaveCount(0);
  const production = item("9007199254741001");
  await expect(production).toHaveCount(1);
  await production.click();
  await expect(page.locator("main").getByText("9007199254741001", { exact: true })).toHaveCount(2);
  await expect(page.locator("#log-detail").getByText(/9007199254740995/)).toBeVisible();
  await expect(item('{"n":9007199254740995}')).toHaveCount(1);
});

test("a saved attr URL keeps its meaning", async ({ page }) => {
  await signIn(page, "/?range=1h&attr=%22tier%22%3Dgold&attr=deployment.environment%3Dstaging");
  await expect(page.getByRole("status")).toContainText("Showing 1 log");
  await expect(page.getByRole("list", { name: "Logs, newest first" })).toContainText("card expired (staging)");
  await expect(page.getByLabel("Attributes", { exact: true })).toHaveValue(
    '"\\"tier\\""=gold\ndeployment.environment=staging',
  );

  await page.reload();
  await expect(page.getByRole("status")).toContainText("Showing 1 log");
  await expect(page).toHaveURL(/qattr=/);
  await expect(page.getByLabel("Attributes", { exact: true })).toHaveAccessibleDescription(
    'One key=value per line, for example http.status_code=500. Put a value in quotes to match it as text. Quote a key that contains =, for example "flag=checkout.v2"=on.',
  );
});

test("an integer attribute above 2^53 matches exactly", async ({ page }) => {
  await signIn(page, "/?range=1h&attr=order.id%3D9007199254740993");
  const logs = page.getByRole("list", { name: "Logs, newest first" });
  await expect(logs).toContainText("card expired (production)");
  await expect(logs).not.toContainText("(staging)");
});

test("the Logs page keeps its rows readable at 320 px with 200% text", async ({ page }) => {
  const now = Date.now();
  const body = "x".repeat(10000);
  const service = "s".repeat(60);
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    if (!response.ok()) return route.fulfill({ response });
    const json = await response.json();
    const make = (nanos, svc, text) => {
      const log = structuredClone(json.logs[0]);
      log.time_unix_nano = String(nanos);
      log.resource_attributes["service.name"] = svc;
      log.body = text;
      return log;
    };
    json.logs = [make(BigInt(now) * 1000000n, service, body), make((BigInt(now) - 2n * 86400000n) * 1000000n, "checkout", "older line")];
    json.next_cursor = null;
    await route.fulfill({ response, json });
  });
  await page.clock.setFixedTime(now);
  await page.setViewportSize({ width: 320, height: 640 });
  await signIn(page, "/");
  const lines = page.getByRole("list", { name: "Logs, newest first" });
  await expect(lines.getByRole("listitem")).toHaveCount(2);
  const texts = [[service, body], ["checkout", "older line"]];
  await expect(lines.getByRole("listitem").first().getByText(service, { exact: true }).first()).toBeVisible();
  const times = lines.getByRole("time");
  await expect(times.first()).toHaveText(/^\d{2}:\d{2}:\d{2}\.\d{3}$/);
  await expect(times.nth(1)).toHaveText(/^\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}$/);

  let font;
  for (const [size, today, earlier] of [["100%", 140, 140], ["200%", 360, 400]]) {
    if (size === "200%") await page.evaluate(() => (document.documentElement.style.fontSize = "200%"));
    const { page: fits, rows } = await measureRows(lines, texts);
    expect(fits).toBe(true);
    if (font) expect(rows[0].font).toBeCloseTo(2 * font, 0);
    font = rows[0].font;
    for (const row of rows) {
      expect(row.time[0]).toBeGreaterThan(0);
      expect(row.time[1]).toBeLessThanOrEqual(0);
      expect(row.svc).toBeGreaterThan(2 * row.font);
    }
    expect(rows[0].height).toBeLessThan(today);
    expect(rows[1].height).toBeLessThan(earlier);
    expect(rows[0].lines).toBeGreaterThan(2.5);
    expect(rows[0].lines).toBeLessThan(3.2);
  }

  await lines.getByRole("listitem").first().getByRole("time").click();
  // The row summary repeats the body, so the full body is the second match.
  const bodies = page.locator("main").getByText(body, { exact: true });
  await expect(bodies).toHaveCount(2);
  const pre = bodies.nth(1);
  await expect(pre).toBeVisible();
  await expect(pre).toHaveText(body);
  expect(await pre.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect((await measureRows(lines, texts)).page).toBe(true);

  await page.evaluate(() => (document.documentElement.style.fontSize = ""));
  await page.setViewportSize({ width: 1280, height: 800 });
  for (const [i, row] of texts.entries()) {
    const item = lines.getByRole("listitem").nth(i);
    const time = await item.getByRole("time").boundingBox();
    for (const text of row) {
      const box = await item.getByText(text, { exact: true }).first().boundingBox();
      expect(box.y).toBeLessThan(time.y + time.height);
      expect(box.y + box.height).toBeGreaterThan(time.y);
    }
  }
});

test("a Logs search replaced by a newer one shows no stale error", async ({ page }) => {
  await parkFirstJson(page, "/api/logs/search");
  let calls = 0;
  await page.route("**/api/logs/search", (route) =>
    calls++ === 0 ? route.fulfill({ status: 500, json: { error: "boom" } }) : route.continue(),
  );
  await signIn(page, "/");
  await page.waitForFunction(() => window.parked.length === 1);
  await page.getByRole("button", { name: "Search", exact: true }).filter({ visible: true }).click();

  const status = page.getByRole("status").filter({ hasText: "Showing 100 logs" });
  await expect(status).toBeVisible();

  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await expect(page.getByRole("heading", { name: "The search did not work" }).filter({ visible: true })).toHaveCount(0);
  await expect(status).toBeVisible();
});

test("a late Logs result after a newer search is ignored", async ({ page }) => {
  const stale = "late reply from a replaced search";
  await parkFirstText(page, "/api/logs/search");
  let calls = 0;
  await page.route("**/api/logs/search", async (route) => {
    if (calls++ !== 0) return route.continue();
    const response = await route.fetch({ timeout: 5000 });
    const json = await response.json();
    json.logs = json.logs.slice(0, 1);
    json.logs[0].body = stale;
    json.next_cursor = null;
    await route.fulfill({ response, json });
  });
  await signIn(page, "/");
  await page.waitForFunction(() => window.parked.length === 1, null, { timeout: 5000 });
  await page.getByRole("button", { name: "Search", exact: true }).filter({ visible: true }).click();

  const status = page.getByRole("status").filter({ hasText: "Showing 100 logs" });
  await expect(status).toBeVisible({ timeout: 5000 });

  await page.evaluate(async () => {
    window.release();
    await Promise.allSettled(window.parked);
    await new Promise((done) => setTimeout(done, 0));
  });
  await expect(page.getByText(stale)).toHaveCount(0, { timeout: 5000 });
  await expect(status).toBeVisible({ timeout: 5000 });
});

test("a signed-in Logs search that gets 401 shows the session-ended sign-in", async ({ page }) => {
  await signIn(page, "/");
  await expect(page.getByRole("status")).toContainText("Showing 100 logs", { timeout: 5000 });
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 401 }));
  await page.getByRole("button", { name: "Search", exact: true }).filter({ visible: true }).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible({ timeout: 5000 });
  await expect(page.getByText("Your session has ended. Enter the token again.")).toBeVisible({ timeout: 5000 });
});
