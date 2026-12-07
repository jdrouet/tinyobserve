import { expect, test } from "@playwright/test";
import { holdNavigation, parkFirstText, traceNavigation } from "./park.js";
import { signIn, submitSignIn } from "./sign-in.js";

const CHECKOUT = "/dashboards?name=checkout";
const ENDED = "Your session has ended. Enter the token again.";
const status = (page) => page.getByRole("status");
const card = (page, name) => page.getByRole("region", { name, exact: true });
const series = (page) => card(page, "Checkout latency");
const tile = (page) => card(page, "Checkout latency, whole range").getByRole("listitem");
const environment = (page) => page.getByLabel("deployment.environment");
const list = (page) => page.getByRole("link", { name: /Checkout/ });
const dashboardsLink = (page) => page.getByRole("navigation").getByRole("link", { name: "Dashboards" });
const order = (page) => page.evaluate(() => window.order);
const search = (page) => page.evaluate(() => location.search);
const fetched = (events, path) => events.filter((event) => event.startsWith(`fetch:${path} `));
const bodyOf = (event) => JSON.parse(event.slice(event.indexOf(" {") + 1));
const queryOf = (request) => request.postDataJSON();
const withinSixHours = ({ start_unix_nano: start, end_unix_nano: end }) => BigInt(end) - BigInt(start) > 4n * 3600n * 1000000000n;

async function settle(page) {
  let timer;
  const stuck = new Promise((_, reject) => (timer = setTimeout(() => reject(new Error("settle took over 3 s")), 3000)));
  try {
    const frames = page.evaluate(async () => {
      await Promise.allSettled(window.parked ?? []);
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    await Promise.race([frames, stuck]);
  } finally {
    clearTimeout(timer);
  }
}

// Records `fetch:<path> <search at dispatch> <body>` in window.order, and holds one fetch when window.hold is set:
// {path, status, body, lacks} answers the first match with that status once window.releaseFetch() runs.
async function prepare(page) {
  await traceNavigation(page);
  await holdNavigation(page);
  await page.addInitScript(() => {
    const send = window.fetch;
    window.hold = null;
    window.fetch = function (input, init) {
      const path = new URL(String(input), location.href).pathname;
      window.order.push(`fetch:${path} ${location.search} ${init?.body ?? ""}`);
      const hold = window.hold;
      if (!hold || hold.path !== path || (hold.lacks && String(init?.body).includes(hold.lacks))) return send.apply(this, arguments);
      window.hold = null;
      const signal = init?.signal;
      return new Promise((resolve, reject) => {
        window.heldFetch = true;
        signal?.addEventListener("abort", () => {
          window.order.push("hold:abort");
          reject(new DOMException("aborted", "AbortError"));
        });
        window.releaseFetch = () => {
          window.order.push(`hold:${hold.status} aborted:${!!signal?.aborted}`);
          resolve(new Response(hold.body, { status: hold.status }));
        };
      });
    };
  });
}

// Holds every `/api/metrics/query` at the route until gate.release(); mode "fail" answers 500.
async function gated(page) {
  const gate = { mode: "ok", hits: 0, held: null, release: null };
  gate.arm = () => ((gate.hits = 0), (gate.held = new Promise((done) => (gate.release = done))));
  gate.arm();
  await page.route("**/api/metrics/query", async (route) => {
    gate.hits++;
    await gate.held;
    if (gate.mode === "fail") return route.fulfill({ status: 500, json: { error: "boom" } });
    return route.continue().catch(() => {});
  });
  return gate;
}

test("R2: a Definitions reply for a Dashboard the user left is dropped", async ({ page }) => {
  await parkFirstText(page, "/api/dashboards");
  await prepare(page);
  await signIn(page, CHECKOUT);
  await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
  let shown;
  let mark;
  try {
    await dashboardsLink(page).click();
    await page.getByRole("link", { name: /Queues/ }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Queues" })).toBeVisible();
    await expect(status(page)).toHaveText(/^\d+ panels?, /);
    shown = await status(page).textContent();
    mark = (await order(page)).length;
  } finally {
    await page.evaluate(() => window.release());
  }
  await settle(page);
  const sent = (await order(page)).slice(mark);
  for (const path of ["/api/metrics/query", "/api/metrics/names", "/api/logs/search"]) expect(fetched(sent, path)).toHaveLength(0);
  await expect(page.getByRole("heading", { level: 1, name: "Queues" })).toBeVisible();
  await expect(status(page)).toHaveText(shown);
});

test("R4: a Panel that outlived its units wait draws nothing after the Variable changed", async ({ page }) => {
  await page.addInitScript(() => {
    const [set, clear] = [window.setTimeout, window.clearTimeout];
    window.held = [];
    window.setTimeout = function (fn, ms, ...rest) {
      if (ms !== 1500) return set.call(this, fn, ms, ...rest);
      const timer = { fn, cleared: false };
      window.held.push(timer);
      return timer;
    };
    window.clearTimeout = function (timer) {
      if (window.held.includes(timer)) timer.cleared = true;
      else clear.call(this, timer);
    };
    window.fireHeld = () => window.held.forEach((timer) => !timer.cleared && ((timer.cleared = true), timer.fn()));
    window.restoreTimers = () => Object.assign(window, { setTimeout: set, clearTimeout: clear });
  });
  await parkFirstText(page, "/api/metrics/names");
  await prepare(page);
  await signIn(page, CHECKOUT);
  try {
    await page.waitForFunction(() => window.parked.length === 1 && window.held.length >= 2, undefined, { timeout: 5000 });
    await expect(series(page).getByRole("img")).toHaveCount(0);
    await page.evaluate(() => {
      window.sawPay = false;
      new MutationObserver(() => (window.sawPay ||= document.body.textContent.includes("/pay"))).observe(document.body, {
        subtree: true,
        childList: true,
        characterData: true,
      });
    });
    await environment(page).selectOption({ label: "staging" });
    await expect(series(page).getByRole("checkbox", { name: /http\.route=\/cart/ })).toBeVisible();
    await expect(status(page)).toContainText("1 warning");
    await page.evaluate(() => {
      window.release();
      window.fireHeld();
    });
    await settle(page);
    expect(await page.evaluate(() => window.sawPay)).toBe(false);
    await expect(series(page).getByRole("checkbox", { name: /http\.route=\/cart/ })).toBeVisible();
    await expect(series(page).getByRole("checkbox", { name: /\/pay/ })).toHaveCount(0);
  } finally {
    await page.evaluate(() => (window.release(), window.restoreTimers()));
  }
});

test("R5: Back aborts a Panel request that is still held", async ({ page }) => {
  let hit = false;
  let open;
  const gate = new Promise((done) => (open = done));
  await page.route("**/api/metrics/query", async (route) => {
    if (!queryOf(route.request()).by?.length) return route.continue();
    hit = true;
    await gate;
    await route.continue().catch(() => {});
  });
  await prepare(page);
  await signIn(page, "/dashboards");
  try {
    await list(page).click();
    await expect.poll(() => hit).toBe(true);
    const failed = page.waitForEvent("requestfailed", { predicate: (r) => new URL(r.url()).pathname === "/api/metrics/query" && queryOf(r).by?.length > 0, timeout: 5000 });
    await page.evaluate(() => window.armNav());
    await page.evaluate(() => history.back());
    await page.waitForFunction(() => window.navHeld, undefined, { timeout: 5000 });
    await failed;
  } finally {
    open();
    await page.evaluate(() => window.releaseNav?.());
  }
  await expect(list(page)).toBeVisible();
  await settle(page);
  await expect(status(page)).toHaveText(/dashboards\.$/);
  await expect(status(page)).not.toContainText("panels,");
});

test("R6': a 401 after the URL write signs back in on the written range", async ({ page }) => {
  let armed = false;
  await page.route("**/api/metrics/query", (route) => {
    if (armed && withinSixHours(queryOf(route.request()))) {
      armed = false;
      return route.fulfill({ status: 401, json: { error: "no session" } });
    }
    return route.continue();
  });
  await prepare(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toHaveText(/^3 panels, last 1 hour/);
  armed = true;
  const mark = (await order(page)).length;
  await page.getByLabel("Time range").selectOption("6h");
  await expect(page.getByText(ENDED)).toBeVisible();
  const [first] = fetched((await order(page)).slice(mark), "/api/metrics/query");
  expect(first).toContain("range=6h");

  const ended = (await order(page)).length;
  await submitSignIn(page);
  await expect(status(page)).toHaveText(/^3 panels, last 6 hours/);
  const [again] = fetched((await order(page)).slice(ended), "/api/metrics/query");
  expect(withinSixHours(bodyOf(again))).toBe(true);
  await expect(page.getByLabel("Time range")).toHaveValue("6h");
  expect(await search(page)).toContain("range=6h");
});

test("R7: writes replace the entry, so Back and Forward walk the list", async ({ page }) => {
  await prepare(page);
  await signIn(page, "/dashboards");
  await list(page).click();
  await expect(status(page)).toHaveText(/^3 panels, /);
  const length = await page.evaluate(() => history.length);
  await environment(page).selectOption({ label: "staging" });
  await expect(tile(page)).toContainText("0.8");
  await expect(status(page)).toHaveText(/^3 panels, /);
  expect(await page.evaluate(() => history.length)).toBe(length);
  expect(await search(page)).toContain("var=staging");

  await page.evaluate(() => history.back());
  await expect(list(page)).toBeVisible();
  await page.evaluate(() => history.forward());
  await expect(tile(page)).toContainText("0.8");
  expect(await search(page)).toContain("var=staging");
});

test("R8: focus moves to the heading between the list and a Dashboard", async ({ page }) => {
  await signIn(page, "/dashboards");
  await list(page).click();
  await expect(page.getByRole("heading", { level: 1, name: "Checkout" })).toBeFocused();
  await page.evaluate(() => history.back());
  await expect(page.getByRole("heading", { level: 1, name: "Dashboards" })).toBeFocused();
});

test("R9: a second Try again while the first is pending sends nothing", async ({ page }) => {
  const gate = await gated(page);
  gate.mode = "fail";
  await prepare(page);
  await signIn(page, CHECKOUT);
  try {
    gate.release();
    const failed = series(page).getByRole("heading", { name: "Can't load this chart" });
    await expect(failed).toBeVisible();
    await settle(page);
    gate.arm();
    gate.mode = "ok";
    const mark = (await order(page)).length;
    const again = series(page).getByRole("button", { name: "Try again" });
    await again.click();
    await expect.poll(() => gate.hits).toBe(1);
    await expect(series(page)).toHaveAttribute("aria-busy", "true");
    await again.click();
    await settle(page);
    expect(fetched((await order(page)).slice(mark), "/api/metrics/query")).toHaveLength(1);
  } finally {
    gate.release();
  }
  await expect(series(page).getByRole("img")).toBeVisible();
});

test("R16: a retry that settles before a sibling does not announce completion", async ({ page }) => {
  let failed = false;
  let open;
  const gate = new Promise((done) => (open = done));
  await page.route("**/api/metrics/query", async (route) => {
    if (queryOf(route.request()).by?.length) {
      if (failed) return route.continue();
      failed = true;
      return route.fulfill({ status: 500, json: { error: "boom" } });
    }
    await gate;
    await route.continue().catch(() => {});
  });
  await prepare(page);
  await signIn(page, CHECKOUT);
  try {
    await series(page).getByRole("button", { name: "Try again" }).click();
    await expect(series(page).getByRole("img")).toBeVisible();
    await settle(page);
    await expect(status(page)).toHaveText("Loading 1 panel\u2026");
  } finally {
    open();
  }
  await expect(status(page)).toHaveText(/^3 panels, /);
});

test("R13: a custom range applies on submit, not on each edit", async ({ page }) => {
  await prepare(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toHaveText(/^3 panels, /);
  await page.getByLabel("Time range").selectOption("custom");
  await settle(page);
  const mark = (await order(page)).length;
  const from = page.getByLabel("From", { exact: true });
  const to = page.getByLabel("To", { exact: true });
  const day = 86400000;
  const local = (ms) => new Date(ms - new Date(ms).getTimezoneOffset() * 60000).toISOString().slice(0, 19);

  await from.fill(local(Date.now() - 3 * 3600000));
  await from.blur();
  await settle(page);
  for (const path of ["/api/metrics/query", "/api/metrics/names", "/api/logs/search"]) {
    expect(fetched((await order(page)).slice(mark), path)).toHaveLength(0);
  }

  await to.press("Enter");
  await expect(status(page)).toHaveText(/^3 panels, between /);
  const sent = (await order(page)).slice(mark);
  expect(fetched(sent, "/api/metrics/names")).toHaveLength(1);
  const [value] = fetched(sent, "/api/metrics/query").map(bodyOf).filter((body) => !body.by);
  const span = await page.evaluate(([a, b]) => new Date(b).getTime() - new Date(a).getTime(), [await from.inputValue(), await to.inputValue()]);
  expect((BigInt(value.end_unix_nano) - BigInt(value.start_unix_nano)) / 1000000n).toBe(BigInt(span));

  const second = (await order(page)).length;
  await to.fill(local(Date.now() - 4 * 3600000 - day));
  await to.press("Enter");
  await expect(to).toBeFocused();
  await expect(page.getByText("Error: To must be after From.")).toBeVisible();
  await settle(page);
  expect(fetched((await order(page)).slice(second), "/api/metrics/query")).toHaveLength(0);
});

test("R15: Try again writes nothing, so a reply that lands with its click is kept", async ({ page }) => {
  let failOnce = false;
  await page.route("**/api/metrics/query", (route) => {
    if (failOnce && queryOf(route.request()).by?.length) {
      failOnce = false;
      return route.fulfill({ status: 500, json: { error: "boom" } });
    }
    return route.continue();
  });
  await prepare(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toHaveText(/^3 panels, /);
  failOnce = true;
  const canned = JSON.stringify({ groups: [{ labels: {}, values: [0.37] }], timestamps_unix_nano: [String(Date.now()) + "000000"] });
  await page.evaluate((body) => (window.hold = { path: "/api/metrics/query", status: 200, body, lacks: '"by"' }), canned);
  await environment(page).selectOption({ label: "staging" });
  await expect(series(page).getByRole("heading", { name: "Can't load this chart" })).toBeVisible();
  await page.waitForFunction(() => window.heldFetch, undefined, { timeout: 5000 });

  const mark = (await order(page)).length;
  try {
    await page.evaluate(() => {
      window.armNav();
      window.onClick = () => window.releaseFetch();
    });
    await series(page).getByRole("button", { name: "Try again" }).click();
    expect(await page.evaluate(() => window.navHeld)).toBe(false);
    await expect(tile(page)).toContainText("0.37");
    await expect(series(page).getByRole("checkbox", { name: /http\.route=\/cart/ })).toBeVisible();
    expect(fetched((await order(page)).slice(mark), "/api/metrics/query")).toHaveLength(1);
  } finally {
    await page.evaluate(() => window.releaseNav?.());
  }
});

test("B1: a Definitions 401 that lands with a link click is ignored", async ({ page }) => {
  await prepare(page);
  await signIn(page, "/dashboards");
  await expect(list(page)).toBeVisible();
  await page.evaluate(() => (window.hold = { path: "/api/dashboards", status: 401, body: "{}" }));
  await list(page).click();
  await expect(status(page)).toHaveText("Loading dashboards…");
  await page.waitForFunction(() => window.heldFetch, undefined, { timeout: 5000 });
  await page.evaluate(() => (window.onClick = () => window.releaseFetch()));
  await dashboardsLink(page).click();
  await expect(list(page)).toBeVisible();
  await settle(page);
  await expect(page.getByLabel("API token")).toHaveCount(0);
  await expect(page.getByText(ENDED)).toHaveCount(0);
  const events = await order(page);
  const reply = events.indexOf("hold:401 aborted:false");
  expect(reply).toBeGreaterThanOrEqual(0);
  const abort = events.indexOf("hold:abort");
  if (abort >= 0) expect(reply).toBeLessThan(abort);
});

test("R12: Open in Logs links an all-services Panel whose query fields are null", async ({ page }) => {
  await page.route("**/api/dashboards", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    const checkout = json.dashboards.find((d) => d.name === "checkout");
    checkout.panels.push({ kind: "logs", title: "Every log", query: { service: null, min_severity: null, text: null } });
    checkout.panels.push({ kind: "logs", title: "Two lines", query: { attributes: { note: "a\nb" } } });
    await route.fulfill({ response, json });
  });
  await signIn(page, CHECKOUT);
  const every = card(page, "Every log");
  const link = every.getByRole("link", { name: "Open in Logs" });
  await expect(link).toHaveAttribute("href", "/?range=1h&attr=deployment.environment%3Dproduction");
  await expect(card(page, "Two lines").getByRole("link", { name: "Open in Logs" })).toHaveAttribute(
    "href",
    "/?range=1h&attr=note%3Da%0Ab&attr=deployment.environment%3Dproduction",
  );
  await link.click();
  await expect(page.getByRole("list", { name: "Logs, newest first" })).toBeVisible();
  await expect(page.getByLabel("Attributes", { exact: true })).toHaveValue("deployment.environment=production");
});

test("R17: below 60rem the status line reserves two lines", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 720 });
  await signIn(page, CHECKOUT);
  await expect(status(page)).toContainText("3 panels");
  await expect(status(page)).toHaveCSS("min-height", "36px");
  await page.setViewportSize({ width: 1280, height: 720 });
  await expect(status(page)).toHaveCSS("min-height", "auto");
  await page.setViewportSize({ width: 320, height: 720 });
  await page.goto("/dashboards");
  await expect(list(page)).toBeVisible();
  await expect(status(page)).toHaveCSS("min-height", "auto");
});

test("R18: a range change closes an open log row", async ({ page }) => {
  await signIn(page, CHECKOUT);
  const open = card(page, "Checkout errors").locator("details[open]");
  await card(page, "Checkout errors").locator("summary").first().click();
  await expect(open).toHaveCount(1);
  await page.getByLabel("Time range").selectOption("6h");
  await expect(status(page)).toContainText("last 6 hours");
  await expect(open).toHaveCount(0);
});
