import { expect, test } from "@playwright/test";
import { cannedReplies, parkFirstText, parkNextText, traceNavigation } from "./park.js";
import { signIn, submitSignIn } from "./sign-in.js";

const isNames = (request) => new URL(request.url()).pathname === "/api/metrics/names";
const isTags = (request) => new URL(request.url()).pathname === "/api/metrics/tags";
const isQuery = (request) => request.method() === "POST" && new URL(request.url()).pathname === "/api/metrics/query";
const queries = (page) => {
  const posts = [];
  page.on("request", (request) => isQuery(request) && posts.push(request.postDataJSON()));
  return posts;
};
const status = (page) => page.getByRole("status").first();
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
  // Vite preloads the route chunk, then imports it once the route's stylesheets load, so a failed chunk is requested twice.
  // Holding the stylesheets makes that second request likely; the error page must still show once.
  await page.route("**/_app/immutable/assets/*.css", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 400));
    await route.continue();
  });
  const before = documents.length;

  await page.goto("/metrics", { timeout: 5000 });
  await expect(failed(page)).toBeVisible({ timeout: 5000 });
  await expect(failed(page)).toBeFocused({ timeout: 5000 });
  await expect(failed(page)).toHaveAttribute("aria-atomic", "true");
  await expect(page.locator("main#content").getByRole("heading", { level: 1, name: "Metrics", exact: true })).toBeVisible({ timeout: 5000 });
  await expect(page.getByRole("navigation", { name: "Pages" })).toBeVisible({ timeout: 5000 });
  expect(documents.length - before).toBe(1);
  expect(new Set(blocked).size).toBe(1);
  expect(blocked.length).toBeLessThanOrEqual(2);
  await expect(failed(page)).toHaveCount(1);
});

test("the Metrics link shows the error page without a document request", async ({ page }) => {
  const documents = [];
  await signIn(page, "/");
  await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible({ timeout: 5000 });
  const blocked = await blockMetrics(page);
  page.on("request", (request) => request.resourceType() === "document" && documents.push(request.url()));

  await link(page, "Metrics").click({ timeout: 5_000 });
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

const unitLine = (page) => page.locator("#unit-line");
const unitNote = (page) => page.locator("#unit-note");
const legend = (page, name) => page.getByRole("checkbox", { name });
const fakeNames = (page, metrics, truncated = false) =>
  page.route("**/api/metrics/names", (route) => route.fulfill({ json: { metrics, truncated } }));
const fakeQuery = (page) =>
  page.route("**/api/metrics/query", (route) => {
    const { start_unix_nano: start, step_nanos: step } = route.request().postDataJSON();
    const stamps = [0n, 1n, 2n].map((i) => (BigInt(start) + i * BigInt(step)).toString());
    return route.fulfill({ json: { timestamps_unix_nano: stamps, groups: [{ labels: {}, values: [1, 2, 3] }] } });
  });
const descriptor = (name, kind, unit) => ({ name, kind, unit, series: 1 });
const SEVERAL_UNITS = "is stored with several units: By, KiBy. The chart shows no unit and does not convert values.";

test("a name with one unit labels the axis and values", async ({ page }) => {
  await signIn(page, CHECKOUT);
  await expect(unitLine(page)).toHaveText("s");
  await expect(legend(page, / s$/)).toBeVisible();
});

test("a name stored with several units says so and shows no unit anywhere", async ({ page }) => {
  await signIn(page, "/metrics?range=1h&name=checkout.size&by=deployment.environment");
  await expect(unitNote(page)).toHaveText(`checkout.size ${SEVERAL_UNITS}`);
  await expect(unitLine(page)).toHaveCount(0);
  await expect(legend(page, "deployment.environment=production 2050")).toBeVisible();
  await expect(legend(page, "deployment.environment=staging 2")).toBeVisible();

  await page.getByRole("img", { name: /Chart of checkout\.size/ }).hover({ position: { x: 200, y: 60 } });
  await expect(page.getByText(/^At \d{2}:\d{2}/)).toBeVisible();
  await page.getByText("Show data as a table").click();
  const table = page.getByRole("region", { name: "Data table" });
  await expect(table.getByRole("cell", { name: "2050" }).first()).toBeVisible();
  const shown = await page
    .locator(".legend-row, .readout, .data-table td")
    .evaluateAll((list) => list.map((element) => element.textContent));
  expect(shown.length).toBeGreaterThan(3);
  expect(shown.filter((text) => /By|KiBy/.test(text))).toEqual([]);
});

test("a name stored as several kinds keeps its unit and says so", async ({ page }) => {
  await signIn(page, "/metrics?range=1h&name=checkout.mixed&agg=avg");
  await expect(unitLine(page)).toHaveText("s");
  await expect(unitNote(page)).toHaveText(
    "checkout.mixed is stored with several kinds: counter, gauge. Every aggregation is offered, and the server refuses one that does not fit every kind.",
  );
});

test("a truncated list's last name with one descriptor shows neither unit nor note", async ({ page }) => {
  await fakeNames(page, [descriptor("a.first", "gauge", "s"), descriptor("z.last", "gauge", "ms")], true);
  await fakeQuery(page);
  await signIn(page, "/metrics?range=1h&name=a.first");
  await expect(unitLine(page)).toHaveText("s");
  await expect(legend(page, /^a\.first 3 s$/)).toBeVisible();

  await field(page, "Metric").fill("z.last");
  await show(page).click();
  await expect(legend(page, /^z\.last 3$/)).toBeVisible();
  await expect(unitLine(page)).toHaveCount(0);
  await expect(unitNote(page)).toHaveCount(0);
});

test("a truncated list's last name with two descriptors says it has several units", async ({ page }) => {
  await fakeNames(
    page,
    [descriptor("a.first", "gauge", "s"), descriptor("z.last", "gauge", "By"), descriptor("z.last", "gauge", "KiBy")],
    true,
  );
  await fakeQuery(page);
  await signIn(page, "/metrics?range=1h&name=a.first");
  await expect(unitLine(page)).toHaveText("s");

  await field(page, "Metric").fill("z.last");
  await show(page).click();
  await expect(unitNote(page)).toHaveText(`z.last ${SEVERAL_UNITS}`);
  await expect(legend(page, /^z\.last 3$/)).toBeVisible();
  await expect(unitLine(page)).toHaveCount(0);
  await expect(page.locator("#agg option")).toHaveText(["Average", "Min", "Max", "Last value", "Sum"]);
});

test("a rate over a name stored as Summary and Counter reads per second, not a unit per second", async ({ page }) => {
  await fakeNames(page, [descriptor("x.mix", "summary", "s"), descriptor("x.mix", "counter", "s")]);
  await fakeQuery(page);
  await signIn(page, "/metrics?range=1h&name=x.mix&agg=rate&attr=service.name%3D%22api%22");
  await expect(unitLine(page)).toHaveText("per second");
});

test("a rate over a name stored as Counter and UpDownCounter keeps its unit per second", async ({ page }) => {
  await fakeNames(page, [descriptor("x.sums", "counter", "By"), descriptor("x.sums", "updowncounter", "By")]);
  await fakeQuery(page);
  await signIn(page, "/metrics?range=1h&name=x.sums&agg=rate");
  await expect(unitLine(page)).toHaveText("By/s");
});

test("a long unit wraps in the legend instead of widening the page", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 800 });
  await fakeNames(page, [descriptor("x.long", "gauge", "{very.long.unit.name.for.testing.wrap}")]);
  await fakeQuery(page);
  await signIn(page, "/metrics?range=1h&name=x.long");
  await expect(legend(page, /^x\.long 3 very\.long\.unit/)).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
});

test("a long name with no data wraps in the notice and the tags summary at 320 px", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await signIn(page, `/metrics?range=1h&agg=avg&name=${"a".repeat(200)}`);
  await expect(page.getByText(/^Nothing recorded for a{200}/)).toBeVisible();
  await expect(page.getByText(/^No Series of a{200} in this time range\./)).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
});

test("every disclosure keeps its native marker", async ({ page }) => {
  await signIn(page, "/metrics?range=1h&name=queue.depth&agg=max&by=queue");
  await expect(page.getByText("1 more line")).toBeVisible();
  await expect(page.getByText(/^\d+ Series of queue\.depth/)).toBeVisible();
  const summaries = page.locator("summary");
  expect(await summaries.count()).toBeGreaterThanOrEqual(5);
  for (const summary of await summaries.all()) {
    await expect(summary).toHaveCSS("display", "list-item");
  }
});

test("the tag summary marker sits on the key's line", async ({ page }) => {
  await signIn(page, "/metrics?range=1h&name=checkout.latency");
  const summary = page.getByRole("region", { name: "Tags" }).locator("summary").first();
  await expect(summary).toBeVisible();
  const lineHeight = await summary.evaluate((el) => parseFloat(getComputedStyle(el).lineHeight));
  const [box, keyBox] = await Promise.all([summary.boundingBox(), summary.locator(".tag-key").boundingBox()]);
  expect(keyBox.y - box.y).toBeLessThan(lineHeight / 2);
  expect(await summary.textContent()).toMatch(/^\S+ \S/);
});

test("a long group name and tag value wrap at 320 px", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 800 });
  const group = "g".repeat(100);
  const value = "v".repeat(200);
  await fakeNames(page, [descriptor("x.wide", "gauge", "s")]);
  await page.route("**/api/metrics/query", (route) => {
    const { start_unix_nano: start, step_nanos: step } = route.request().postDataJSON();
    const stamps = [0n, 1n].map((i) => (BigInt(start) + i * BigInt(step)).toString());
    return route.fulfill({ json: { timestamps_unix_nano: stamps, groups: [{ labels: { k: group }, values: [1, 2] }] } });
  });
  await page.route("**/api/metrics/tags", (route) =>
    route.fulfill({
      json: { series: 1, tags: [{ key: "k", kind: "point", value_count: 1, values: [{ value, series: 1 }] }] },
    }),
  );
  await signIn(page, "/metrics?range=1h&name=x.wide&by=k");
  await expect(legend(page, new RegExp(`^k=${group}`))).toBeVisible();
  await page.getByText("Show data as a table").click();
  await page.getByRole("region", { name: "Tags" }).getByText("k", { exact: true }).click();
  await expect(page.getByRole("button", { name: `Show only k=${value}` })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
  const scroll = page.getByRole("region", { name: "Data table" });
  await expect(scroll).toHaveCSS("overflow-x", "auto");
  expect(await scroll.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
});

test("a chart panel with nothing in it draws no box after a field error", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 740 });
  await signIn(page, "/metrics?range=31d&agg=sum&step=10&name=queue.depth");
  await expect(page.getByText("This step gives more than 1,000 points")).toBeVisible();
  const panel = page.getByRole("region", { name: "Chart" });
  await expect(panel).toHaveCSS("border-top-width", "0px");
  await expect(panel).toHaveCSS("padding-top", "0px");
});

for (const [again, time, shown] of [
  ["crosses UTC midnight", "2026-12-11T00:02:00Z", false],
  ["stays within the same UTC day", "2026-12-10T23:59:30Z", true],
]) {
  test(`names that do not cover the chart's UTC days give no unit: the window ${again}`, async ({ page }) => {
    await page.clock.install({ time: new Date("2026-12-10T23:58:00Z") });
    await fakeNames(page, [descriptor("e2e.day", "gauge", "s")]);
    await fakeQuery(page);
    await signIn(page, "/metrics?range=15m");
    await expect(page.getByText("1 metric in this time range")).toBeVisible();
    await field(page, "Metric").fill("e2e.day");
    await page.clock.setSystemTime(new Date(time));
    await show(page).click();
    await expect(legend(page, /^e2e\.day 3/)).toBeVisible();
    await expect(unitLine(page)).toHaveCount(shown ? 1 : 0);
    if (shown) await expect(unitLine(page)).toHaveText("s");
    await expect(unitNote(page)).toHaveCount(0);
  });
}

test("charting causes no CSP violation", async ({ page }) => {
  await page.addInitScript(() => {
    window.violations = [];
    document.addEventListener("securitypolicyviolation", (event) => window.violations.push(event.effectiveDirective));
  });
  await signIn(page, "/metrics?range=1h&name=queue.depth&by=queue");
  const chart = page.getByRole("img", { name: /Chart of queue\.depth/ });
  await expect(chart).toBeVisible();
  const box = await page.locator(".chart canvas").first().boundingBox();
  expect(box.width).toBeGreaterThan(0);
  expect(box.height).toBeGreaterThan(0);

  await expect(page.getByText("Latest values")).toBeVisible();
  await chart.hover({ position: { x: 200, y: 60 } });
  await expect(page.getByText(/^At \d{2}:\d{2}/)).toBeVisible();
  const toggle = page.getByText("Show data as a table");
  await toggle.click();
  await expect(page.getByRole("region", { name: "Data table" }).getByRole("table")).toBeVisible();
  await toggle.click();
  await expect(page.getByRole("region", { name: "Data table" }).getByRole("table")).toHaveCount(0);
  const lines = async () => Number(/(\d+) lines?\./.exec(await chart.getAttribute("aria-label"))[1]);
  const before = await lines();
  expect(before).toBeGreaterThan(1);
  await page.getByRole("checkbox").first().uncheck();
  await expect.poll(lines, { timeout: 5000 }).toBe(before - 1);
  expect(await page.evaluate(() => window.violations)).toEqual([]);
});

test("chart code loads only with the Metrics page", async ({ page }) => {
  const bodies = [];
  page.on("response", (response) => {
    if (/javascript|css/.test(response.headers()["content-type"] ?? "")) {
      bodies.push(response.text().then((body) => ({ type: response.headers()["content-type"], body })));
    }
  });
  const holding = async (marker, type) => (await Promise.all(bodies)).filter((item) => item.type.includes(type) && item.body.includes(marker));
  await signIn(page, "/");
  await expect(status(page)).toContainText("Showing", { timeout: 5000 });
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  const first = (await Promise.all(bodies)).length;
  expect(first).toBeGreaterThan(0);
  expect(await holding("Show chart", "javascript")).toEqual([]);
  expect(await holding("uplot", "javascript")).toEqual([]);
  expect(await holding("legend-row", "css")).toEqual([]);

  await link(page, "Metrics").click({ timeout: 5000 });
  await field(page, "Metric").fill("checkout.latency");
  await show(page).click();
  await expect(legend(page, / s$/)).toBeVisible();
  await page.waitForLoadState("networkidle", { timeout: 5000 });
  expect(await holding("Show chart", "javascript")).toHaveLength(1);
  expect(await holding("uplot", "javascript")).toHaveLength(1);
  expect(await holding("legend-row", "css")).toHaveLength(1);
});

test("a tags 401 that wins resumes the form", async ({ page }) => {
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  await expect(page.getByRole("region", { name: "Tags" })).toContainText("Series of checkout.latency");
  let release;
  const held = new Promise((done) => (release = done));
  let releaseTags;
  const heldTags = new Promise((done) => (releaseTags = done));
  let chartSeen = false;
  await page.route("**/api/metrics/query", async (route) => {
    chartSeen = true;
    await held;
    await route.fulfill({ status: 401 }).catch(() => {});
  });
  await page.route(
    "**/api/metrics/tags",
    async (route) => {
      await heldTags;
      await route.fulfill({ status: 401 }).catch(() => {});
    },
    { times: 1 },
  );
  try {
    await field(page, "Group by").fill("http.route");
    await show(page).click();
    await expect.poll(() => chartSeen, { timeout: 5000 }).toBe(true);
    releaseTags();
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible({ timeout: 5000 });
    expect(new URL(page.url()).searchParams.get("by")).toBeNull();

    release();
    await settle(page);
    await page.unroute("**/api/metrics/query");
    const resumed = page.waitForRequest(isQuery, { timeout: 5000 });
    await submitSignIn(page);
    expect((await resumed).postDataJSON().by).toEqual(["http.route"]);
    await expect(status(page)).toContainText("2 lines");
    expect(sent).toHaveLength(3);
  } finally {
    release();
    releaseTags();
  }
});

test("a tags request is aborted when leaving the page", async ({ page }) => {
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  await page.route("**/api/metrics/tags", async (route) => {
    hit();
    await held;
    await route.abort().catch(() => {});
  });
  await signIn(page, CHECKOUT);
  await requested;
  const aborted = page.waitForEvent("requestfailed", { predicate: isTags, timeout: 5000 });
  try {
    await link(page, "Logs").click();
    await aborted;
  } finally {
    release();
  }
  await expect(page.getByRole("heading", { name: "Logs", level: 1 })).toBeVisible();
});

test("a chart reply that lands as Forward starts does not cancel it", async ({ page }) => {
  await traceNavigation(page);
  await parkNextText(page, "/api/metrics/query");
  const sent = queries(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("1 line");
  const wait = (fn) => page.waitForFunction(fn, undefined, { timeout: 5000, polling: 50 });
  try {
    await page.getByText(/metrics in this time range/).click();
    await page.getByRole("link", { name: "queue.depth", exact: true }).click();
    await expect(field(page, "Metric")).toHaveValue("queue.depth");
    await expect(status(page)).toContainText("1 line");
    await page.goBack();
    await expect(field(page, "Metric")).toHaveValue("checkout.latency");
    await expect(status(page)).toContainText("1 line");
    await page.evaluate(() => window.arm());
    await field(page, "Group by").fill("http.route");
    await show(page).click();
    await wait(() => window.parked.length === 1);
    await page.evaluate(() => {
      window.order = [];
      window.onPop = window.release;
    });
    await page.goForward();
    await wait(() => window.order.includes("kit-state"));
    await page.evaluate(() => Promise.allSettled(window.parked));
    await settle(page);
    const order = await page.evaluate(() => window.order);
    expect(order.filter((entry) => entry.startsWith("replace:") && entry.includes("http.route")), `order ${JSON.stringify(order)}`).toEqual([]);
    await expect(field(page, "Metric")).toHaveValue("queue.depth");
    expect(page.url()).toContain("queue.depth");
    expect(page.url()).not.toContain("http.route");
    await expect.poll(() => sent.at(-1)?.name, { timeout: 5000 }).toBe("queue.depth");
  } finally {
    await page.evaluate(() => window.release()).catch(() => {});
  }
});

test("the metric link to the URL already shown reloads its chart, even when the replies land before the navigation ends", async ({ page }) => {
  await traceNavigation(page);
  await cannedReplies(page);
  let open;
  const gate = new Promise((go) => (open = go));
  let first = true;
  await page.route("**/api/metrics/query", async (route) => {
    if (first) {
      first = false;
      await gate;
    }
    await route.continue().catch(() => {});
  });
  await signIn(page, CHECKOUT);
  await expect(page.getByText(/metrics in this time range/)).toBeVisible();
  const before = await page.evaluate(() => [history.length, history.state["sveltekit:metadata"].historyIndex]);
  try {
    await page.getByText(/metrics in this time range/).click();
    await page.evaluate(() => {
      window.canned["/api/metrics/names"] = JSON.stringify({ metrics: [], truncated: false });
      window.canned["/api/metrics/query"] = JSON.stringify({ groups: [], timestamps_unix_nano: [] });
    });
    await page.evaluate(() => (window.order = []));
    await page.getByRole("link", { name: "checkout.latency", exact: true }).click();
    await page.waitForFunction(() => window.order.some((entry) => entry.startsWith("replace:") && entry.includes("checkout.latency")), undefined, { timeout: 5000 });
    open();
    await expect(status(page)).toContainText("No data found.");
    expect(await page.evaluate(() => [history.length, history.state["sveltekit:metadata"].historyIndex])).toEqual(before);
  } finally {
    open();
  }
});

const FALLBACK = "/metrics?range=1h&name=queue.depth&agg=rate";
const NOTE = "This page cannot show: Aggregation Rate per second.";
const drawn = (page, agg, name = "queue.depth") =>
  page.getByRole("img", { name: new RegExp(`Chart of ${name.replace(".", "\\.")}, ${agg},`) });

test("a link with an aggregation the metric does not offer says so", async ({ page }) => {
  await signIn(page, FALLBACK);
  await expect(drawn(page, "Average")).toBeVisible();
  await expect(page.locator("p.notice")).toHaveText(NOTE);
  await expect(status(page)).toContainText(NOTE);
  await expect(page.getByText("Opened from an Alert")).toHaveCount(0);
  await field(page, "Aggregation").selectOption("max");
  await expect(page.getByText("This page cannot show")).toHaveCount(0);

  await page.goto("/metrics?range=1h&name=queue.depth&agg=max");
  await expect(drawn(page, "Max")).toBeVisible();
  await expect(page.getByText("This page cannot show")).toHaveCount(0);

  let release;
  const gate = new Promise((done) => (release = done));
  await page.route("**/api/metrics/names", async (route) => {
    await gate;
    await route.fulfill({ json: { metrics: [descriptor("queue.depth", "counter", "1")], truncated: false } });
  });
  await fakeQuery(page);
  try {
    await page.goto("/metrics?range=1h&name=queue.depth");
    await expect(field(page, "Aggregation").locator("option:checked")).toHaveText("Average");
    release();
    await expect(drawn(page, "Rate per second")).toBeVisible();
    await expect(page.getByText("This page cannot show")).toHaveCount(0);
  } finally {
    release();
  }
});

test("a link on a counter that asks for a gauge-only aggregation says so", async ({ page }) => {
  const counterNote = "This page cannot show: Aggregation Max.";
  await signIn(page, "/metrics?range=1h&name=jobs.completed&agg=max");
  await expect(drawn(page, "Rate per second", "jobs.completed")).toBeVisible();
  await expect(page.locator("p.notice")).toHaveText(counterNote);
  await expect(status(page)).toContainText(counterNote);

  await page.goto("/metrics?range=1h&name=jobs.completed&agg=last");
  await expect(drawn(page, "Last value", "jobs.completed")).toBeVisible();
  await expect(page.getByText("This page cannot show")).toHaveCount(0);
});

test("the aggregation note survives a sign-in", async ({ page }) => {
  await page.route("**/api/metrics/query", (route) => route.fulfill({ status: 401 }), { times: 1 });
  await signIn(page, FALLBACK);
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await submitSignIn(page);
  await expect(drawn(page, "Average")).toBeVisible();
  await expect(page.locator("p.notice")).toHaveText(NOTE);
});

test("an Alert link keeps its origin in the note across a sign-in after the chart rewrote the URL", async ({ page }) => {
  let release;
  const gate = new Promise((done) => (release = done));
  await page.route("**/api/metrics/tags", async (route) => {
    await gate;
    await route.fulfill({ status: 401 });
  }, { times: 1 });
  try {
    await signIn(page, `${FALLBACK}&missing=`);
    await expect(drawn(page, "Average")).toBeVisible();
    await expect.poll(() => new URL(page.url()).searchParams.has("missing")).toBe(false);
  } finally {
    release();
  }
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await submitSignIn(page);
  await expect(drawn(page, "Average")).toBeVisible();
  await expect(page.locator("p.notice")).toHaveText(`Opened from an Alert. ${NOTE}`);
});
