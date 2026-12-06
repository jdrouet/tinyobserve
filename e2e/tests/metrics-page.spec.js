import { expect, test } from "@playwright/test";
import { parkFirstText } from "./park.js";
import { signIn } from "./sign-in.js";

const isNames = (request) => new URL(request.url()).pathname === "/api/metrics/names";
const link = (page, name) => page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name, exact: true });
const field = (page, name) => page.getByLabel(name, { exact: true });
const heading = (page) => page.getByRole("heading", { level: 1, name: "Metrics", exact: true });

test("the range carries from Logs to Metrics and back", async ({ page }) => {
  const names = [];
  page.on("request", (request) => isNames(request) && names.push(request.postDataJSON()));
  await signIn(page, "/?range=6h");
  await link(page, "Metrics").click();
  await expect(heading(page)).toBeVisible();
  await expect(field(page, "Time range")).toHaveValue("6h");
  await expect(field(page, "Time range").locator("option:checked")).toHaveText("Last 6 hours");
  await expect.poll(() => names.length).toBe(1);
  const span = (BigInt(names[0].end_unix_nano) - BigInt(names[0].start_unix_nano)) / 1000000n;
  expect(Math.abs(Number(span) - 6 * 3600 * 1000)).toBeLessThanOrEqual(1000);

  await field(page, "Time range").selectOption("custom");
  await field(page, "From").fill("2026-01-02T10:00:00");
  await field(page, "To").fill("2026-01-02T11:00:00");
  const query = "range=custom&from=2026-01-02T10%3A00&to=2026-01-02T11%3A00";
  await expect(link(page, "Logs")).toHaveAttribute("href", `/?${query}`);

  await link(page, "Logs").click();
  await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible();
  await expect(field(page, "Time range")).toHaveValue("custom");
  await expect(field(page, "From")).toHaveValue("2026-01-02T10:00");
  await expect(field(page, "To")).toHaveValue("2026-01-02T11:00");
});

test("a names reply for an old range does not replace the list", async ({ page }) => {
  await parkFirstText(page, "/api/metrics/names");
  await signIn(page, "/metrics");
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await page.route("**/api/metrics/names", (route) =>
    route.fulfill({
      json: { metrics: [{ name: "e2e.only", kind: "gauge", unit: "", series: 1 }], truncated: false },
    }),
  );
  await field(page, "Time range").selectOption("6h");
  await expect(page.getByText("1 metric in this time range")).toBeVisible();

  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await expect(page.getByText("1 metric in this time range")).toBeVisible();
});

test("a metric link loads its URL client-side and focuses the heading", async ({ page }) => {
  await signIn(page, "/metrics?range=1h&name=checkout.latency");
  await expect(field(page, "Metric")).toHaveValue("checkout.latency");
  const documents = [];
  page.on("request", (request) => request.resourceType() === "document" && documents.push(request.url()));
  const before = await page.evaluate(() => history.length);

  await page.getByText(/metrics in this time range/).click();
  await page.getByRole("link", { name: "queue.depth", exact: true }).click();

  await expect(field(page, "Metric")).toHaveValue("queue.depth");
  await expect(heading(page)).toBeFocused();
  expect(await page.evaluate(() => history.length)).toBe(before + 1);
  expect(documents).toEqual([]);
});

test("the page asks for a metric and narrows the aggregations by kind", async ({ page }) => {
  const metrics = [
    { name: "a.latency", kind: "histogram", unit: "s", series: 2 },
    { name: "b.requests", kind: "counter", unit: "1", series: 3 },
    { name: "c.mixed", kind: "gauge", unit: "1", series: 1 },
    { name: "c.mixed", kind: "counter", unit: "1", series: 4 },
    { name: "d.sizes", kind: "histogram", unit: "By", series: 1 },
    { name: "d.sizes", kind: "histogram", unit: "KiBy", series: 1 },
  ];
  await page.route("**/api/metrics/names", (route) => route.fulfill({ json: { metrics, truncated: false } }));
  const queries = [];
  page.on("request", (request) => new URL(request.url()).pathname.startsWith("/api/metrics/") && queries.push(request.url()));
  await signIn(page, "/metrics");
  await expect(page.getByRole("heading", { name: "Pick a metric" })).toBeVisible();
  await expect(page.getByText("4 metrics in this time range")).toBeVisible();
  const aggregation = field(page, "Aggregation");
  const options = () => aggregation.evaluate((select) => [...select.options].map((option) => option.textContent));

  await field(page, "Metric").fill("c.mixed");
  expect(await options()).toHaveLength(10);
  await expect(aggregation.locator("option:checked")).toHaveText("Average");
  await field(page, "Metric").fill("a.latency");
  expect(await options()).toEqual(["p95", "p50 (median)", "p99", "Other quantile"]);
  await expect(aggregation.locator("option:checked")).toHaveText("p95");
  await field(page, "Metric").fill("b.requests");
  expect(await options()).toEqual(["Rate per second", "Last value"]);
  await field(page, "Metric").fill("d.sizes");
  expect(await options()).toEqual(["p95", "p50 (median)", "p99", "Other quantile"]);

  await page.getByText(/metrics in this time range/).click();
  await field(page, "Sort by").selectOption("series");
  await expect(page.getByRole("row", { name: "c.mixed 5" })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Series" })).toHaveAttribute("aria-sort", "descending");
  const suggested = await page.locator("#metric-names option").evaluateAll((list) => list.map((option) => option.value));
  expect(suggested).toEqual(["a.latency", "b.requests", "c.mixed", "d.sizes"]);
  expect(queries).toHaveLength(1);
});

test("the aggregation from a URL waits for the descriptors of its own range", async ({ page }) => {
  const kinds = ["histogram", "gauge", "histogram"];
  let release;
  const gate = new Promise((done) => (release = done));
  let calls = 0;
  await page.route("**/api/metrics/names", async (route) => {
    const kind = kinds[calls++];
    if (calls === 3) await gate;
    await route.fulfill({ json: { metrics: [{ name: "e2e.size", kind, unit: "", series: 1 }], truncated: false } });
  });
  await signIn(page, "/metrics?range=6h&name=e2e.size&agg=p99");
  await expect(field(page, "Aggregation").locator("option:checked")).toHaveText("p99");
  await page.getByText(/metric in this time range/).click();
  await page.getByRole("link", { name: "e2e.size", exact: true }).click();
  await expect(field(page, "Aggregation").locator("option:checked")).toHaveText("Average");

  await page.goBack();
  await expect.poll(() => calls).toBe(3);
  await expect(field(page, "Aggregation").locator("option:checked")).toHaveText("p99");
  release();
  await expect(field(page, "Aggregation").locator("option:checked")).toHaveText("p99");
});

test("an invalid Custom range settles the names request and drops its reply", async ({ page }) => {
  await parkFirstText(page, "/api/metrics/names");
  await signIn(page, "/metrics?range=custom&from=2026-01-02T10%3A00&to=2026-01-02T11%3A00");
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await expect(page.getByText("Loading metrics…")).toBeVisible();

  await field(page, "From").fill("2026-01-02T12:00");
  await expect(page.getByText("Loading metrics…")).toHaveCount(0);
  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await expect(page.getByText(/metrics? in this time range/)).toHaveCount(0);
});

test("a quantile that is not a plain decimal is rejected, not shown blank", async ({ page }) => {
  const error = page.getByText("Error: Enter a quantile from 0 to 1, for example 0.75.");
  await signIn(page, "/metrics?name=e2e.none&agg=quantile&quantile=7.5e-1");
  await expect(field(page, "Quantile")).toHaveValue("7.5e-1");
  await page.getByRole("button", { name: "Show chart" }).click();
  await expect(error).toHaveCount(0);

  await page.goto("/metrics?name=e2e.none&agg=quantile&quantile=0x1");
  await page.getByRole("button", { name: "Show chart" }).click();
  await expect(error).toBeVisible();
});

test("leaving for another page aborts the names request, so its late 401 cannot sign out", async ({ page }) => {
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  let reached;
  const gated = new Promise((done) => (reached = done));
  let open;
  const slow = new Promise((done) => (open = done));
  await page.route("**/api/metrics/names", async (route) => {
    hit();
    await held;
    await route.fulfill({ status: 401, json: { error: "expired" } }).catch(() => {});
  });
  await signIn(page, "/metrics");
  await requested;
  await page.route("**/_app/immutable/nodes/*.js", async (route) => {
    reached();
    await slow;
    await route.continue().catch(() => {});
  });
  const aborted = page.waitForEvent("requestfailed", { predicate: isNames, timeout: 5000 });
  try {
    await link(page, "Logs").click({ noWaitAfter: true });
    await gated;
    await aborted;
    release();
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  } finally {
    open();
  }
  await expect(page.getByRole("heading", { name: "Logs", level: 1 })).toBeVisible();
  await expect(page).toHaveURL(/\/\?range=1h$/);
  await expect(page.getByLabel("API token")).toHaveCount(0);
});
