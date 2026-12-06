import { expect, test } from "@playwright/test";
import { parkFirstText } from "./park.js";
import { signIn, submitSignIn } from "./sign-in.js";

const isNames = (request) => new URL(request.url()).pathname === "/api/metrics/names";
const isQuery = (request) => request.method() === "POST" && new URL(request.url()).pathname === "/api/metrics/query";
const queries = (page) => {
  const posts = [];
  page.on("request", (request) => isQuery(request) && posts.push(request.postDataJSON()));
  return posts;
};
const status = (page) => page.getByRole("status");
const show = (page) => page.getByRole("button", { name: "Show chart" });
const settle = (page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
const CHECKOUT = "/metrics?range=1h&name=checkout.latency";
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

test("a quantile in exponent notation is accepted and a hexadecimal one is rejected", async ({ page }) => {
  const error = page.getByText("Error: Enter a quantile from 0 to 1, for example 0.75.");
  await signIn(page, "/metrics?name=e2e.none&agg=quantile&quantile=7.5e-1");
  await expect(field(page, "Quantile")).toHaveValue("7.5e-1");
  await show(page).click();
  await expect(error).toHaveCount(0);

  for (const bad of ["0x1", "%2B0.75", "1."]) {
    await page.goto(`/metrics?name=e2e.none&agg=quantile&quantile=${bad}`);
    await expect(field(page, "Quantile")).toHaveValue("");
    await show(page).click();
    await expect(error).toBeVisible();
  }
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

test("a replaced chart's late success is ignored", async ({ page }) => {
  await parkFirstText(page, "/api/metrics/query");
  await signIn(page, "/metrics");
  await field(page, "Metric").fill("queue.depth");
  await show(page).click();
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await field(page, "Group by").fill("queue");
  await show(page).click();
  await expect(status(page)).toContainText("Showing 8 of 9 lines");
  await expect.poll(() => new URL(page.url()).searchParams.get("by")).toBe("queue");

  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await settle(page);
  await expect(status(page)).toContainText("Showing 8 of 9 lines");
  expect(new URL(page.url()).searchParams.get("by")).toBe("queue");
});

test("a named URL sends one query", async ({ page }) => {
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  expect(sent).toHaveLength(1);
});

test("an obsolete names load starts no query", async ({ page }) => {
  const sent = queries(page);
  await parkFirstText(page, "/api/metrics/names");
  await signIn(page, CHECKOUT);
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await page.route("**/api/metrics/names", (route) =>
    route.fulfill({ json: { metrics: [{ name: "e2e.only", kind: "gauge", unit: "", series: 1 }], truncated: false } }),
  );
  await field(page, "Time range").selectOption("6h");
  await expect(page.getByText("1 metric in this time range")).toBeVisible();

  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await settle(page);
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  expect(sent).toHaveLength(0);
});

for (const fresh of [false, true]) {
  test(`a chart that lands while another page loads does not cancel the navigation${fresh ? ", even a new one" : ""}`, async ({ page }) => {
    let release;
    const held = new Promise((done) => (release = done));
    let hit;
    const requested = new Promise((done) => (hit = done));
    let reached;
    const gated = new Promise((done) => (reached = done));
    let open;
    const slow = new Promise((done) => (open = done));
    let calls = 0;
    let gates = 0;
    await page.route("**/api/metrics/query", async (route) => {
      if (calls++ > 0) return route.continue();
      hit();
      await held;
      await route.continue().catch(() => {});
    });
    await signIn(page, "/metrics?range=1h&name=queue.depth");
    await requested;
    await page.route("**/_app/immutable/nodes/*.js", async (route) => {
      gates++;
      reached();
      await slow;
      await route.continue().catch(() => {});
    });
    const aborted = fresh ? null : page.waitForEvent("requestfailed", { predicate: isQuery, timeout: 5000 });
    try {
      await link(page, "Logs").click({ noWaitAfter: true });
      await gated;
      expect(gates).toBe(1);
      if (fresh) {
        await field(page, "Group by").fill("queue");
        await show(page).click();
        await expect(status(page)).toContainText("Showing 8 of 9 lines");
      }
      if (aborted) await aborted;
      release();
      await settle(page);
    } finally {
      release();
      open();
    }
    await expect(page.getByRole("heading", { name: "Logs", level: 1 })).toBeVisible();
    await expect(page).toHaveURL(/\/\?range=1h$/);
  });
}

test("a chart that ends the session resumes with the form", async ({ page }) => {
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  await page.route("**/api/metrics/query", (route) => route.fulfill({ status: 401 }), { times: 1 });
  await field(page, "Group by").fill("http.route");
  await show(page).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  expect(new URL(page.url()).searchParams.get("by")).toBeNull();

  const resumed = page.waitForRequest(isQuery, { timeout: 5000 });
  await submitSignIn(page);
  expect((await resumed).postDataJSON().by).toEqual(["http.route"]);
  await expect(status(page)).toContainText("2 lines");
  await expect(field(page, "Group by")).toHaveValue("http.route");
  expect(sent).toHaveLength(3);
});

test("a pending chart left by signing out is not replayed", async ({ page }) => {
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  await page.route("**/api/metrics/query", async (route) => {
    hit();
    await held;
    await route.fulfill({ status: 401 }).catch(() => {});
  });
  try {
    await field(page, "Group by").fill("abandoned");
    await show(page).click();
    await requested;
    await page.getByRole("button", { name: "Sign out" }).click();
    await expect(page.getByText("You are signed out.")).toBeVisible();
  } finally {
    release();
  }
  await page.unroute("**/api/metrics/query");

  const next = page.waitForRequest(isQuery, { timeout: 5000 });
  await submitSignIn(page);
  expect((await next).postDataJSON().by).toBeUndefined();
  await expect(field(page, "Group by")).toHaveValue("");
  expect(sent.filter((body) => body.by?.[0] === "abandoned")).toHaveLength(1);
});

test("a chart 401 while Sign out is pending is not replayed", async ({ page }) => {
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  let releaseDelete;
  const heldDelete = new Promise((done) => (releaseDelete = done));
  await page.route("**/api/session", async (route) => {
    if (route.request().method() !== "DELETE") return route.fallback();
    await heldDelete;
    await route.continue().catch(() => {});
  });
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  await page.route("**/api/metrics/query", async (route) => {
    hit();
    await held;
    await route.fulfill({ status: 401 }).catch(() => {});
  });
  try {
    await field(page, "Group by").fill("http.route");
    await show(page).click();
    await requested;
    await page.getByRole("button", { name: "Sign out" }).click();
    release();
    await expect(page.getByText("Your session has ended. Enter the token again.")).toBeVisible();
  } finally {
    release();
    const deleted = page.waitForResponse((r) => r.request().method() === "DELETE" && r.url().endsWith("/api/session"), { timeout: 5000 });
    releaseDelete();
    await deleted;
  }
  await page.unroute("**/api/metrics/query");

  const next = page.waitForRequest(isQuery, { timeout: 5000 });
  await submitSignIn(page);
  expect((await next).postDataJSON().by).toBeUndefined();
  expect(sent.filter((body) => body.by?.[0] === "http.route")).toHaveLength(1);
});

test("the URL follows the last chart without a history entry", async ({ page }) => {
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  const entries = await page.evaluate(() => history.length);
  await field(page, "Group by").fill("http.route");
  await show(page).click();
  await expect(status(page)).toContainText("2 lines");
  const params = new URL(page.url()).searchParams;
  expect([params.get("name"), params.get("agg"), params.get("by")]).toEqual(["checkout.latency", "avg", "http.route"]);
  expect(await page.evaluate(() => history.length)).toBe(entries);
});

test("Back and Forward restore the chart and focus the heading", async ({ page }) => {
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  const documents = [];
  page.on("request", (request) => request.resourceType() === "document" && documents.push(request.url()));

  await page.getByText(/metrics in this time range/).click();
  await page.getByRole("link", { name: "queue.depth", exact: true }).click();
  await expect(field(page, "Metric")).toHaveValue("queue.depth");
  await expect.poll(() => sent.at(-1).name).toBe("queue.depth");

  await page.goBack();
  await expect(field(page, "Metric")).toHaveValue("checkout.latency");
  await expect.poll(() => sent.at(-1).name).toBe("checkout.latency");
  await expect(status(page)).toContainText("1 line");
  await expect(heading(page)).toBeFocused();

  await page.goForward();
  await expect(field(page, "Metric")).toHaveValue("queue.depth");
  await expect.poll(() => sent.at(-1).name).toBe("queue.depth");
  await expect(status(page)).toContainText("1 line");
  await expect(heading(page)).toBeFocused();
  expect(documents).toEqual([]);
});

test("a name typed while the names load starts no query", async ({ page }) => {
  const sent = queries(page);
  await parkFirstText(page, "/api/metrics/names");
  await signIn(page, "/metrics?range=1h");
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await field(page, "Metric").fill("queue.depth");
  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await settle(page);
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  expect(sent).toHaveLength(0);
  expect(new URL(page.url()).searchParams.get("name")).toBeNull();
});

test("a chart submitted while the names load is not queried again", async ({ page }) => {
  const sent = queries(page);
  await parkFirstText(page, "/api/metrics/names");
  await signIn(page, CHECKOUT);
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await field(page, "Group by").fill("http.route");
  await show(page).click();
  await expect(status(page)).toContainText("2 lines");
  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await settle(page);
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  expect(sent.map((body) => body.by)).toEqual([["http.route"]]);
});

test("a metric link aborts the pending chart before it commits", async ({ page }) => {
  await parkFirstText(page, "/api/metrics/query");
  await page.addInitScript(() => {
    const signals = [];
    const atPush = [];
    window.atPush = atPush;
    const send = window.fetch;
    window.fetch = function (input, init) {
      if (String(input).endsWith("/api/metrics/query")) signals.push(init.signal);
      return send.apply(this, arguments);
    };
    const push = history.pushState;
    history.pushState = function () {
      atPush.push(signals.map((signal) => signal.aborted));
      return push.apply(this, arguments);
    };
  });
  await signIn(page, CHECKOUT);
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await page.getByText(/metrics in this time range/).click();
  try {
    await page.getByRole("link", { name: "queue.depth", exact: true }).click();
    await expect(field(page, "Metric")).toHaveValue("queue.depth");
  } finally {
    await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  }
  await settle(page);
  expect(await page.evaluate(() => window.atPush)).toEqual([[true]]);
  await expect.poll(() => new URL(page.url()).searchParams.get("name")).toBe("queue.depth");
  await expect(heading(page)).toBeFocused();
});

test("a field edited while the names load cancels the automatic chart", async ({ page }) => {
  const sent = queries(page);
  await parkFirstText(page, "/api/metrics/names");
  await signIn(page, CHECKOUT);
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  await field(page, "Metric").fill("queue.depth");
  await page.evaluate(() => (window.release(), Promise.allSettled(window.parked)));
  await settle(page);
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  expect(sent).toHaveLength(0);
});

test("Back to the URL already shown reloads a chart that was in flight", async ({ page }) => {
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  let calls = 0;
  await page.route("**/api/metrics/query", async (route) => {
    if (calls++ !== 2) return route.continue();
    hit();
    await held;
    await route.continue().catch(() => {});
  });
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  await page.getByText(/metrics in this time range/).click();
  await page.getByRole("link", { name: "checkout.latency", exact: true }).click();
  await expect.poll(() => calls).toBe(2);
  await expect(page).toHaveURL(/agg=avg/);
  try {
    await show(page).click();
    await requested;
    await page.goBack();
    await expect(status(page)).toContainText("1 line");
  } finally {
    release();
  }
});

const DID_NOT_LOAD = "The Metrics page did not load. Reload the page, then try again.";

const blockMetrics = async (page) => {
  const blocked = [];
  await page.route("**/_app/immutable/**/*.js", async (route) => {
    const response = await route.fetch({ timeout: 5000 });
    if ((await response.text()).includes("Show chart")) {
      blocked.push(route.request().url());
      return route.abort();
    }
    return route.fulfill({ response });
  });
  return blocked;
};

const failed = (page) => page.getByRole("status").filter({ hasText: DID_NOT_LOAD });

test("a Metrics chunk that fails to load shows the error page in the shell", async ({ page }) => {
  const documents = [];
  page.on("request", (request) => request.resourceType() === "document" && documents.push(request.url()));
  await signIn(page, "/");
  await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible({ timeout: 5000 });
  const blocked = await blockMetrics(page);
  const before = documents.length;

  await page.goto("/metrics", { timeout: 5000 });
  await expect(failed(page)).toBeVisible({ timeout: 5000 });
  await expect(failed(page)).toBeFocused({ timeout: 5000 });
  await expect(page.locator("main#content").getByRole("heading", { level: 1, name: "Metrics", exact: true })).toBeVisible({ timeout: 5000 });
  await expect(page.getByRole("navigation", { name: "Pages" })).toBeVisible({ timeout: 5000 });
  expect(documents.length - before).toBe(1);
  expect(blocked).toHaveLength(1);
});

test("the Metrics link shows the error page without a document request", async ({ page }) => {
  const documents = [];
  await signIn(page, "/");
  await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible({ timeout: 5000 });
  const blocked = await blockMetrics(page);
  page.on("request", (request) => request.resourceType() === "document" && documents.push(request.url()));

  await link(page, "Metrics").click();
  await expect(failed(page)).toBeVisible({ timeout: 5000 });
  await expect(failed(page)).toBeFocused({ timeout: 5000 });
  expect(documents).toEqual([]);
  expect(new Set(blocked).size).toBe(1);
});

test("signing in straight into a page that did not load focuses its status", async ({ page }) => {
  await blockMetrics(page);
  await page.goto("/metrics", { timeout: 5000 });
  await submitSignIn(page);
  await expect(failed(page)).toBeVisible({ timeout: 5000 });
  await expect(failed(page)).toBeFocused({ timeout: 5000 });
});
