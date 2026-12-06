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
  expect(await field(page, "Time range").evaluate((select) => select.selectedOptions[0].textContent)).toBe("Last 6 hours");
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
  ];
  await page.route("**/api/metrics/names", (route) => route.fulfill({ json: { metrics, truncated: false } }));
  const queries = [];
  page.on("request", (request) => new URL(request.url()).pathname.startsWith("/api/metrics/") && queries.push(request.url()));
  await signIn(page, "/metrics");
  await expect(page.getByRole("heading", { name: "Pick a metric" })).toBeVisible();
  await expect(page.getByText("3 metrics in this time range")).toBeVisible();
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

  await page.getByText(/metrics in this time range/).click();
  await field(page, "Sort by").selectOption("series");
  await expect(page.getByRole("row", { name: "c.mixed 5" })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Series" })).toHaveAttribute("aria-sort", "descending");
  expect(queries).toHaveLength(1);
});
