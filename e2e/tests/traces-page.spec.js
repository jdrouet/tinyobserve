import { expect, test } from "@playwright/test";
import { cannedReplies, parkNextText, traceNavigation } from "./park.js";
import { SEEDED_TRACE_ID as SEEDED } from "./seed.js";
import { signIn, submitSignIn } from "./sign-in.js";

const SPAN = "5eed".repeat(4);
const NONE = "0".repeat(16);
const BASE = 1700000000000000000n;
const ns = (ms) => String(BASE + BigInt(ms) * 1000000n);
const sid = (n) => n.toString(16).padStart(16, "e");

const link = (trace, span) => ({ trace_id: trace, span_id: span, trace_state: "", attributes: {}, flags: 0 });
const span = (trace, id, parent, name, start, length, extra = {}) => ({
  trace_id: trace,
  span_id: id,
  parent_span_id: parent,
  trace_state: "",
  flags: 0,
  name,
  kind: 2,
  start_time_unix_nano: ns(start),
  end_time_unix_nano: ns(start + length),
  status_code: 0,
  status_message: "",
  attributes: {},
  events: [],
  links: [],
  resource_attributes: { "service.name": "checkout" },
  scope_name: "",
  scope_version: "",
  ...extra,
});
const body = (id, spans) => ({
  trace_id: id,
  start_unix_nano: spans[0].start_time_unix_nano,
  duration_nanos: "2000000",
  span_count: spans.length,
  error: false,
  root: { service: "checkout", name: spans[0].name },
  incomplete: false,
  truncated: false,
  spans,
});

const A = "a".repeat(32);
const B = "b".repeat(32);
const C = "c".repeat(32);
const D = "d".repeat(32);
const ROOT_A = "1".repeat(16);
const KID_A = "2".repeat(16);
const ROOT_B = "3".repeat(16);
const ROOT_C = "4".repeat(16);
const kidC = (n) => String(n).repeat(16);

const TRACES = {
  [A]: body(A, [
    span(A, ROOT_A, NONE, "ROOT A", 0, 2, { links: [link(A, KID_A), link(B, ROOT_B)] }),
    span(A, KID_A, ROOT_A, "KID A", 1, 1, { links: [link(B, ROOT_B)] }),
  ]),
  [B]: body(B, [span(B, ROOT_B, NONE, "ROOT B", 0, 1, { links: [link(A, ROOT_A)] })]),
  [C]: body(C, [
    span(C, ROOT_C, NONE, "ROOT C", 0, 4, { links: [link(C, kidC(7))] }),
    ...[5, 6, 7, 8].map((n, i) => span(C, kidC(n), ROOT_C, `KID ${n - 4}`, i + 1, 1)),
  ]),
};

const isGet = (id) => (request) =>
  new URL(request.url()).pathname === "/api/traces/get" && (id === undefined || request.postDataJSON().trace_id === id);
const getsOf = (page) => {
  const ids = [];
  page.on("request", (request) => isGet()(request) && ids.push(request.postDataJSON().trace_id));
  return ids;
};

// Answers /api/traces/get from TRACES; `hold(id)` may return a promise that delays that reply.
const serve = (page, hold = () => undefined) =>
  page.route("**/api/traces/get", async (route) => {
    const id = route.request().postDataJSON().trace_id;
    await hold(id);
    await (TRACES[id] ? route.fulfill({ json: TRACES[id] }) : route.continue()).catch(() => {});
  });

function gate() {
  let open;
  const held = new Promise((go) => (open = go));
  return { held, open };
}

// Holds the JS chunk whose text contains `text` until `until` settles. `seen` settles once that chunk is requested.
async function holdChunk(page, text, until) {
  let reached;
  const seen = new Promise((go) => (reached = go));
  await page.route("**/_app/immutable/**/*.js", async (route) => {
    const response = await route.fetch({ timeout: 5000 });
    if ((await response.text()).includes(text)) {
      reached();
      await until;
    }
    await route.fulfill({ response }).catch(() => {});
  });
  return { seen };
}

// Records each fetch with its AbortSignal in window.fetches.
const recordFetches = (page) =>
  page.addInitScript(() => {
    const send = window.fetch;
    window.fetches = [];
    window.fetch = function (input, init) {
      window.fetches.push({ url: String(input), signal: init?.signal });
      return send.apply(this, arguments);
    };
  });

const frames = (page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
const waitFor = (page, fn) => page.waitForFunction(fn, undefined, { timeout: 5000, polling: 50 });
const pages = (page, name) => page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name, exact: true });
const heading = (page, name) => page.getByRole("heading", { level: 2, name, exact: true });
const treeRow = (page, name) => page.getByRole("treeitem", { name: new RegExp(`^${name}\\b`) });
const h1 = (page, name) => page.getByRole("heading", { level: 1, name, exact: true });
const pathOf = (page) => {
  const url = new URL(page.url());
  return url.pathname + url.search + url.hash;
};
const entries = (page) => page.evaluate(() => [history.length, history.state["sveltekit:metadata"].historyIndex]);

test("an old trace link becomes the trace route without a history entry", async ({ page }) => {
  const searches = [];
  page.on("request", (request) => new URL(request.url()).pathname === "/api/traces/search" && searches.push(request.url()));
  await signIn(page, "/");
  await expect(page.getByRole("status")).toContainText("Showing");
  await page.waitForLoadState("networkidle");
  const logs = page.url();
  await page.addInitScript(() => (window.start = history.length));
  await page.goto(`/traces#trace=${SEEDED.toUpperCase()}&span=${SPAN}`);
  await expect(treeRow(page, "seeded span")).toBeFocused();
  expect(pathOf(page)).toBe(`/traces/${SEEDED}?span=${SPAN}`);
  expect(await page.evaluate(() => history.length === window.start)).toBe(true);
  expect(searches).toEqual([]);
  await page.goBack();
  await expect(page).toHaveURL(logs);
});

test("an old trace link keeps the token field focused", async ({ page }) => {
  const trace = gate();
  await holdChunk(page, "Back to the waterfall", trace.held);
  try {
    await page.goto(`/traces#trace=${SEEDED}`);
    await expect(page.getByLabel("API token")).toBeFocused();
    trace.open();
    await expect(page).toHaveURL(new RegExp(`/traces/${SEEDED}$`));
    await frames(page);
    await expect(page.getByLabel("API token")).toBeFocused();
  } finally {
    trace.open();
  }
});

test("a hash added to an open trace opens that trace, and Back returns", async ({ page }) => {
  await serve(page);
  await signIn(page, `/traces/${A}`);
  await expect(heading(page, "ROOT A")).toBeVisible();
  await page.evaluate((id) => (location.hash = `trace=${id}`), B);
  await expect(page).toHaveURL(new RegExp(`/traces/${B}$`));
  await expect(heading(page, "ROOT B")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`/traces/${A}$`));
  await expect(heading(page, "ROOT A")).toBeVisible();
  await page.goForward();
  await expect(heading(page, "ROOT B")).toBeVisible();

  await page.goto(`/traces/${A}`);
  await expect(heading(page, "ROOT A")).toBeVisible();
  await page.evaluate(() => (location.hash = "other=1"));
  await page.evaluate((id) => (location.hash = `trace=${id}`), B);
  await expect(page).toHaveURL(new RegExp(`/traces/${B}$`));
  await expect(heading(page, "ROOT B")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`/traces/${A}#other=1$`));
  await expect(heading(page, "ROOT A")).toBeVisible();
});

for (const hash of ["..", "xyz"]) {
  test(`a malformed old link reaches the malformed panel: #trace=${hash}`, async ({ page }) => {
    const gets = getsOf(page);
    const trace = gate();
    await holdChunk(page, "Back to the waterfall", trace.held);
    try {
      await signIn(page, `/traces#trace=${hash}`);
      await expect(pages(page, "Traces")).toBeVisible();
      trace.open();
      await expect(page).toHaveURL(/\/traces\/invalid$/);
      await expect(heading(page, "Can't open the trace")).toBeFocused();
      await expect(page.getByText("This link does not hold a valid trace ID.")).toBeVisible();
      expect(gets).toEqual([]);
    } finally {
      trace.open();
    }
  });
}

test("a malformed ID in the path shows the panel with no request, and a capital ID is looked up in lower case", async ({ page }) => {
  const gets = getsOf(page);
  await signIn(page, "/traces/xyz");
  await expect(heading(page, "Can't open the trace")).toBeVisible();
  await expect(page.getByText("This link does not hold a valid trace ID.")).toBeVisible();
  expect(gets).toEqual([]);
  const typed = `/traces/${SEEDED.toUpperCase()}`;
  await page.goto(typed);
  await expect(treeRow(page, "seeded span")).toBeVisible();
  expect(gets).toEqual([SEEDED]);
  expect(pathOf(page)).toBe(typed);
});

test("a percent-encoded character in the path opens the trace", async ({ page }) => {
  const gets = getsOf(page);
  await signIn(page, `/traces/%35${SEEDED.slice(1)}`);
  await expect(heading(page, "seeded span")).toBeVisible();
  await expect(treeRow(page, "seeded span")).toBeVisible();
  expect(gets).toEqual([SEEDED]);
});

test("an empty #trace= on a trace keeps the trace", async ({ page }) => {
  await signIn(page, `/traces/${SEEDED}#trace=`);
  await expect(treeRow(page, "seeded span")).toBeVisible();
  expect(pathOf(page)).toBe(`/traces/${SEEDED}`);
});

test("selecting a span writes span= without a history entry", async ({ page }) => {
  await serve(page);
  await signIn(page, `/traces/${A}`);
  await expect(heading(page, "ROOT A")).toBeVisible();
  expect(pathOf(page)).toBe(`/traces/${A}`);
  const before = await entries(page);
  await treeRow(page, "KID A").click();
  await expect(page).toHaveURL(new RegExp(`/traces/${A}\\?span=${KID_A}$`));
  expect(await entries(page)).toEqual(before);
  await expect(treeRow(page, "KID A")).toBeFocused();
  await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
});

test("a span selection is not written while a navigation waits to start", async ({ page }) => {
  await serve(page);
  await signIn(page, `/traces/${A}`);
  await expect(heading(page, "ROOT A")).toBeVisible();
  await treeRow(page, "KID A").click();
  await expect(page).toHaveURL(new RegExp(`span=${KID_A}$`));
  const logs = gate();
  const { seen } = await holdChunk(page, "Message contains", logs.held);
  try {
    await pages(page, "Logs").click({ noWaitAfter: true });
    await seen;
    await treeRow(page, "KID A").press("ArrowUp");
    await expect(treeRow(page, "ROOT A")).toHaveAttribute("aria-selected", "true");
    await frames(page);
    expect(pathOf(page)).toBe(`/traces/${A}?span=${KID_A}`);
  } finally {
    logs.open();
  }
  await expect(h1(page, "Logs")).toBeVisible();
});

test("a link to a span of the open trace selects it without a request; Back and Forward move the selection", async ({ page }) => {
  const gets = getsOf(page);
  await serve(page);
  await signIn(page, `/traces/${A}`);
  await expect(heading(page, "ROOT A")).toBeVisible();
  await page.getByRole("link", { name: A, exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/traces/${A}\\?span=${KID_A}$`));
  await expect(treeRow(page, "KID A")).toBeFocused();
  await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
  await page.goBack();
  await expect(treeRow(page, "ROOT A")).toBeFocused();
  await expect(treeRow(page, "ROOT A")).toHaveAttribute("aria-selected", "true");
  await page.goForward();
  await expect(treeRow(page, "KID A")).toBeFocused();
  await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
  expect(gets).toEqual([A]);
});

test("a trace reply inside the navigation is drawn, and its linked row is in view", async ({ page }) => {
  const target = sid(70);
  const kids = Array.from({ length: 80 }, (_, i) => span(D, sid(i + 1), sid(0), `CHILD ${i + 1}`, i + 1, 1));
  const canned = JSON.stringify(body(D, [span(D, sid(0), NONE, "ROOT D", 0, 100), ...kids]));
  await cannedReplies(page);
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    Object.assign(json.logs[0], { trace_id: D, span_id: target });
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await page.locator(".log-row").first().click();
  await page.evaluate((text) => (window.canned["/api/traces/get"] = text), canned);
  await page.locator("#log-detail").getByRole("link", { name: "Open trace" }).click();
  await expect(treeRow(page, "CHILD 70")).toBeFocused();
  await expect(treeRow(page, "CHILD 70")).toBeInViewport();
});

test("a trace GET parked across a same-trace Back still draws", async ({ page }) => {
  const reply = gate();
  let hold = false;
  const gets = getsOf(page);
  await serve(page, (id) => (hold && id === A ? ((hold = false), reply.held) : undefined));
  try {
    await signIn(page, `/traces/${A}?span=${ROOT_A}`);
    await expect(heading(page, "ROOT A")).toBeVisible();
    await page.getByRole("link", { name: A, exact: true }).click();
    await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
    await page.getByRole("link", { name: B, exact: true }).click();
    await expect(heading(page, "ROOT B")).toBeVisible();
    hold = true;
    const requested = page.waitForRequest(isGet(A), { timeout: 5000 });
    await page.goBack();
    await requested;
    await page.goBack();
    reply.open();
    await expect(heading(page, "ROOT A")).toBeVisible();
    await expect(treeRow(page, "ROOT A")).toHaveAttribute("aria-selected", "true");
    await expect(treeRow(page, "ROOT A")).toBeFocused();
    expect(gets).toEqual([A, B, A]);
  } finally {
    reply.open();
  }
});

test("Back after an interrupted departure reopens the trace", async ({ page }) => {
  await recordFetches(page);
  const reply = gate();
  const chunk = gate();
  let hold = false;
  const gets = getsOf(page);
  await serve(page, (id) => (hold && id === A ? ((hold = false), reply.held) : undefined));
  const { seen } = await holdChunk(page, "Show chart", chunk.held);
  try {
    await signIn(page, `/traces/${A}?span=${ROOT_A}`);
    await expect(heading(page, "ROOT A")).toBeVisible();
    await page.getByRole("link", { name: A, exact: true }).click();
    await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
    await page.getByRole("link", { name: B, exact: true }).click();
    await expect(heading(page, "ROOT B")).toBeVisible();
    hold = true;
    const requested = page.waitForRequest(isGet(A), { timeout: 5000 });
    await page.goBack();
    await requested;
    const before = gets.length;
    await page.evaluate(() => {
      const mine = window.fetches.filter((f) => f.url.endsWith("/api/traces/get")).at(-1);
      mine.signal.addEventListener("abort", () => history.back());
    });
    const failed = page.waitForEvent("requestfailed", { predicate: isGet(A), timeout: 5000 });
    await pages(page, "Metrics").click({ noWaitAfter: true });
    await seen;
    await failed;
    await expect(page).toHaveURL(new RegExp(`/traces/${A}\\?span=${ROOT_A}$`), { timeout: 5000 });
    chunk.open();
    await expect(heading(page, "ROOT A")).toBeVisible();
    await expect(treeRow(page, "ROOT A")).toHaveAttribute("aria-selected", "true");
    await expect(treeRow(page, "ROOT A")).toBeFocused();
    expect(gets.length - before).toBe(1);
  } finally {
    chunk.open();
    reply.open();
  }
});

test("a request for a trace left for another is aborted", async ({ page }) => {
  const reply = gate();
  await serve(page, (id) => (id === A ? reply.held : undefined));
  try {
    await signIn(page, `/traces/${B}`);
    await expect(heading(page, "ROOT B")).toBeVisible();
    const requested = page.waitForRequest(isGet(A), { timeout: 5000 });
    await page.getByRole("link", { name: A, exact: true }).click();
    await requested;
    const aborted = page.waitForEvent("requestfailed", { predicate: isGet(A), timeout: 5000 });
    await page.goBack();
    await aborted;
    await expect(heading(page, "ROOT B")).toBeVisible();
  } finally {
    reply.open();
  }
});

test("a trace reply released as Back starts is never drawn", async ({ page }) => {
  await traceNavigation(page);
  await parkNextText(page, "/api/traces/get");
  await serve(page);
  try {
    await signIn(page, `/traces/${A}`);
    await expect(heading(page, "ROOT A")).toBeVisible();
    await page.evaluate(() => window.arm());
    await page.getByRole("link", { name: B, exact: true }).click();
    await waitFor(page, () => window.parked.length === 1);
    await page.evaluate(() => {
      window.order = [];
      window.onPop = window.release;
    });
    await page.goBack();
    await waitFor(page, () => window.order.includes("kit-state"));
    await page.evaluate(() => Promise.allSettled(window.parked));
    await frames(page);
    const order = await page.evaluate(() => window.order);
    expect(order.filter((entry) => entry.startsWith("status:1 span.")), `order ${JSON.stringify(order)}`).toEqual([]);
    await expect(heading(page, "ROOT A")).toBeVisible();
    await expect(page.getByRole("heading", { name: "Sign in" })).toHaveCount(0);
  } finally {
    await page.evaluate(() => window.release()).catch(() => {});
  }
});

test("a late 401 for a trace left for Metrics shows nothing", async ({ page }) => {
  const reply = gate();
  const chunk = gate();
  await page.route("**/api/traces/get", async (route) => {
    await reply.held;
    await route.fulfill({ status: 401 }).catch(() => {});
  });
  const { seen } = await holdChunk(page, "Show chart", chunk.held);
  try {
    await signIn(page, `/traces/${A}`);
    await expect(heading(page, "Loading trace")).toBeVisible();
    const settle = (event) => page.waitForEvent(event, { predicate: isGet(), timeout: 5000 }).then(() => event);
    const settled = Promise.race([settle("requestfinished"), settle("requestfailed")]);
    await pages(page, "Metrics").click({ noWaitAfter: true });
    await seen;
    reply.open();
    const how = await settled;
    await frames(page);
    await expect(page.getByRole("heading", { name: "Sign in" })).toHaveCount(0);
    expect(how).toBe("requestfailed");
  } finally {
    chunk.open();
    reply.open();
  }
  await expect(h1(page, "Metrics")).toBeVisible();
});

test("a trace lookup that ends the session reopens the trace after sign-in", async ({ page }) => {
  const gets = getsOf(page);
  await page.route("**/api/traces/get", (route) => route.fulfill({ status: 401 }), { times: 1 });
  await signIn(page, `/traces/${SEEDED}`);
  await expect(page.getByText("Your session has ended. Enter the token again.")).toBeVisible();
  await submitSignIn(page);
  await expect(page.getByRole("region", { name: "seeded span", exact: true })).toBeVisible();
  expect(gets).toEqual([SEEDED, SEEDED]);
});

test("Open trace from a log uses the trace route", async ({ page }) => {
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    Object.assign(json.logs[0], { trace_id: SEEDED, span_id: SPAN });
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await page.locator(".log-row").first().click();
  const open = page.locator("#log-detail").getByRole("link", { name: "Open trace" });
  await expect(open).toHaveAttribute("href", new RegExp(`^/traces/${SEEDED}\\?range=1h&span=${SPAN}$`));
  await open.click();
  await expect(page.getByRole("region", { name: "seeded span", exact: true })).toBeVisible();
});

test("the nav marks Traces on a trace, carries only the range, and releases it on leaving", async ({ page }) => {
  const hrefs = () => Promise.all(["Logs", "Metrics", "Traces", "Dashboards"].map((name) => pages(page, name).getAttribute("href")));
  await signIn(page, `/traces/${SEEDED}?range=6h&span=${SPAN}`);
  await expect(heading(page, "seeded span")).toBeVisible();
  await expect(pages(page, "Traces")).toHaveAttribute("aria-current", "page");
  expect(await hrefs()).toEqual(["/?range=6h", "/metrics?range=6h", "/traces", "/dashboards"]);
  await pages(page, "Dashboards").click();
  await expect(h1(page, "Dashboards")).toBeVisible();
  expect(await hrefs()).toEqual(["/", "/metrics", "/traces", "/dashboards"]);
});

test("a trace chunk that fails to load says the Traces page did not load", async ({ page }) => {
  await signIn(page, "/");
  await expect(h1(page, "Logs")).toBeVisible();
  await page.route("**/_app/immutable/**/*.js", async (route) => {
    const response = await route.fetch({ timeout: 5000 });
    if ((await response.text()).includes("Back to the waterfall")) return route.abort();
    return route.fulfill({ response });
  });
  await page.goto(`/traces/${SEEDED}`, { timeout: 5000 });
  const failed = page.getByRole("status").filter({ hasText: "The Traces page did not load. Reload the page, then try again." });
  await expect(failed).toBeVisible();
  await expect(failed).toBeFocused();
  await expect(page.locator("main#content").getByRole("heading", { level: 1, name: "Traces", exact: true })).toBeVisible();
});

test("Forward into a span-replaced entry focuses its row", async ({ page }) => {
  const gets = getsOf(page);
  await serve(page);
  await signIn(page, `/traces/${C}`);
  await expect(heading(page, "ROOT C")).toBeVisible();
  await page.getByRole("link", { name: C, exact: true }).click();
  await expect(treeRow(page, "KID 3")).toBeFocused();
  const entry = await entries(page);
  await treeRow(page, "KID 4").click();
  await expect(page).toHaveURL(new RegExp(`span=${kidC(8)}$`));
  expect(await entries(page)).toEqual(entry);
  await page.goBack();
  await expect(treeRow(page, "ROOT C")).toBeFocused();
  await page.goForward();
  await expect(treeRow(page, "KID 4")).toBeFocused();
  await expect(treeRow(page, "KID 4")).toBeInViewport();
  expect(gets).toEqual([C]);
});

test("a linked span in a collapsed branch is expanded, focused and in view", async ({ page }) => {
  const chain = ["LINK 1", "LINK 2", "LINK 3", "LINK 4", "TARGET"];
  const spans = [span(D, sid(0), NONE, "ROOT D", 0, 1000)];
  chain.forEach((name, i) => spans.push(span(D, sid(i + 1), sid(i), name, i + 1, 1)));
  for (let i = 0; i < 594; i++) spans.push(span(D, sid(i + 10), sid(0), `FILL ${i}`, 10 + i, 1));
  await page.route("**/api/traces/get", (route) => route.fulfill({ json: body(D, spans) }));
  await signIn(page, `/traces/${D}?span=${sid(5)}`);
  await expect(treeRow(page, "TARGET")).toBeFocused();
  await expect(treeRow(page, "TARGET")).toHaveAttribute("aria-selected", "true");
  await expect(treeRow(page, "TARGET")).toBeInViewport();
  for (const name of ["ROOT D", ...chain.slice(0, 4)]) {
    await expect(treeRow(page, name)).toHaveAttribute("aria-expanded", "true");
  }
});

test("a stale linked-span warning clears when the span is found, and returns on Back", async ({ page }) => {
  const gets = getsOf(page);
  const warning = page.getByText("The linked span is not in this trace.");
  await serve(page);
  await signIn(page, `/traces/${A}?span=${"9".repeat(16)}`);
  await expect(heading(page, "ROOT A")).toBeVisible();
  await expect(warning).toBeVisible();
  await page.getByRole("link", { name: A, exact: true }).click();
  await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
  await expect(warning).toHaveCount(0);
  await page.goBack();
  await expect(treeRow(page, "ROOT A")).toHaveAttribute("aria-selected", "true");
  await expect(warning).toBeVisible();
  await page.goForward();
  await expect(treeRow(page, "KID A")).toHaveAttribute("aria-selected", "true");
  await expect(warning).toHaveCount(0);
  expect(gets).toEqual([A]);
});

test("on a narrow screen a tap on a row brings the span details into view", async ({ page }) => {
  const kids = Array.from({ length: 80 }, (_, i) => span(D, sid(i + 1), sid(0), `CHILD ${i + 1}`, i + 1, 1));
  await page.route("**/api/traces/get", (route) => route.fulfill({ json: body(D, [span(D, sid(0), NONE, "ROOT D", 0, 100), ...kids]) }));
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, `/traces/${D}`);
  await expect(treeRow(page, "CHILD 3")).toBeVisible();
  await treeRow(page, "CHILD 3").click();
  const title = page.locator("#span-title");
  await expect(title).toBeFocused();
  await expect(title).toHaveText("CHILD 3");
  await expect(title).toBeInViewport();
});

test("selecting a stored span in place clears the linked-span warning", async ({ page }) => {
  const warning = page.getByText("The linked span is not in this trace.");
  const absent = `/traces/${A}?span=${"9".repeat(16)}`;
  await serve(page);
  await signIn(page, absent);
  await expect(warning).toBeVisible();
  await treeRow(page, "KID A").click();
  await expect(page).toHaveURL(new RegExp(`/traces/${A}\\?span=${KID_A}$`));
  await expect(warning).toHaveCount(0);
  await page.goto(absent);
  await expect(warning).toBeVisible();
  await treeRow(page, "ROOT A").focus();
  await treeRow(page, "ROOT A").press("ArrowDown");
  await expect(page).toHaveURL(new RegExp(`/traces/${A}\\?span=${KID_A}$`));
  await expect(warning).toHaveCount(0);
});

// The results view.
const SEARCH = "**/api/traces/search";
const isSearch = (request) => request.method() === "POST" && new URL(request.url()).pathname === "/api/traces/search";
const searchesOf = (page) => {
  const posts = [];
  page.on("request", (request) => isSearch(request) && posts.push(request.postDataJSON()));
  return posts;
};
const status = (page) => page.getByRole("status");
const searchButton = (page) => page.getByRole("button", { name: "Search", exact: true });
const field = (page, name) => page.getByLabel(name, { exact: true });
const rowLink = (page, name) => page.locator("a.trace-row", { has: page.locator(".tname").getByText(name, { exact: true }) });
const back = (page) => page.getByRole("button", { name: "Back to results" });
const older = (page) => page.getByRole("button", { name: "Load older traces" });
const tid = (flag, n) => flag + n.toString(16).padStart(31, "0");
const summary = (id, name, extra = {}) => ({
  trace_id: id,
  start_unix_nano: ns(5),
  duration_nanos: "2000000",
  span_count: 2,
  error: false,
  root: { service: "checkout", name },
  incomplete: false,
  ...extra,
});
const listOf = (traces, next_cursor = null) => ({ traces, next_cursor });
const rowsOf = (prefix, flag, n) => Array.from({ length: n }, (_, i) => summary(tid(flag, i + 1), `${prefix}-${i + 1}`));
// Answers each search with `reply(body)`; undefined lets the request through.
const answer = (page, reply) =>
  page.route(SEARCH, (route) => {
    const json = reply(route.request().postDataJSON());
    return json === undefined ? route.continue() : route.fulfill({ json });
  });
const E1 = "/traces?service=e2e-no-such-service";
const release = (page) => page.evaluate(() => window.release()).catch(() => {});
const mark = (page, hook) =>
  page.evaluate((hook) => {
    window.order = [];
    window[hook] = window.release;
  }, hook);
const near = (actual, expected, tolerance = 0.5) => expect(Math.abs(actual - expected)).toBeLessThanOrEqual(tolerance);

test("a query-only Traces link runs the search", async ({ page }) => {
  const posts = searchesOf(page);
  await signIn(page, E1);
  await expect(status(page)).toHaveText("No traces found.");
  await pages(page, "Traces").click();
  await expect(status(page)).toContainText("Showing");
  expect(posts).toHaveLength(2);
  expect(posts[1].service).toBeUndefined();
});

test("the Traces link to the URL already shown reloads, even when its reply lands before the navigation ends", async ({ page }) => {
  await traceNavigation(page);
  await cannedReplies(page);
  await parkNextText(page, "/api/traces/search");
  await page.route(SEARCH, (route) => route.fulfill({ status: 500, json: { error: "boom" } }), { times: 1 });
  await signIn(page, "/traces");
  await expect(page.getByRole("heading", { name: "The search did not work" })).toBeVisible();
  const before = await entries(page);
  try {
    await page.evaluate(() => window.arm());
    await field(page, "Service").fill("checkout");
    await searchButton(page).click();
    await waitFor(page, () => window.parked.length === 1);
    await mark(page, "onClick");
    await page.evaluate(() => (window.canned["/api/traces/search"] = JSON.stringify({ traces: [], next_cursor: null })));
    await pages(page, "Traces").click();
    await expect(status(page)).toHaveText("No traces found.");
    const order = await page.evaluate(() => window.order);
    expect(order.some((entry) => entry.startsWith("status:Showing")), `order ${JSON.stringify(order)}`).toBe(false);
    expect(order.filter((entry) => entry.startsWith("replace:") && entry.includes("checkout"))).toEqual([]);
    expect(await entries(page)).toEqual(before);
  } finally {
    await release(page);
  }
});

test("a Traces search reply that lands as Back starts does not cancel it or show", async ({ page }) => {
  let hold = false;
  let open;
  const gate = new Promise((go) => (open = go));
  await page.route(SEARCH, async (route) => {
    if (hold && route.request().postDataJSON().service === "e2e-no-such-service") await gate;
    await route.continue().catch(() => {});
  });
  await traceNavigation(page);
  await parkNextText(page, "/api/traces/search");
  await signIn(page, E1);
  await expect(status(page)).toHaveText("No traces found.");
  await page.waitForLoadState("networkidle");
  const e1 = page.url();
  try {
    await pages(page, "Traces").click();
    await expect(status(page)).toContainText("Showing");
    await page.evaluate(() => window.arm());
    await field(page, "Service").fill("checkout");
    await searchButton(page).click();
    await waitFor(page, () => window.parked.length === 1);
    hold = true;
    await mark(page, "onPop");
    await page.goBack();
    await waitFor(page, () => window.order.includes("kit-state"));
    await page.evaluate(() => Promise.allSettled(window.parked));
    await frames(page);
    const order = await page.evaluate(() => window.order);
    expect(order.filter((entry) => entry.startsWith("replace:") && entry.includes("checkout")), `order ${JSON.stringify(order)}`).toEqual([]);
    expect(order.some((entry) => entry.startsWith("status:Showing"))).toBe(false);
    expect(order).toContain("kit-state");
    open();
    await expect(status(page)).toHaveText("No traces found.");
    expect(page.url()).toBe(e1);
  } finally {
    open();
    await release(page);
  }
});

test("a Traces search that ends the session resumes with the typed filters", async ({ page }) => {
  const posts = searchesOf(page);
  await signIn(page, "/traces?service=checkout");
  await expect(status(page)).toContainText("Showing");
  await page.route(SEARCH, (route) => route.fulfill({ status: 401 }), { times: 1 });
  await field(page, "Operation").fill("seeded span");
  await field(page, "Service").fill("typed");
  await searchButton(page).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  expect(new URL(page.url()).searchParams.get("service")).toBe("checkout");
  const resumed = page.waitForRequest(isSearch);
  await submitSignIn(page);
  const sent = (await resumed).postDataJSON();
  expect([sent.service, sent.operation]).toEqual(["typed", "seeded span"]);
  await expect(field(page, "Service")).toHaveValue("typed");
  await expect(field(page, "Operation")).toHaveValue("seeded span");
  expect(posts).toHaveLength(3);
});

test("the Traces URL round trip", async ({ page }) => {
  const requests = [];
  page.on("request", (request) => isSearch(request) && requests.push(request));
  await answer(page, () => listOf([]));
  const input = [
    ["range", "15m"],
    ["service", "checkout"],
    ["operation", "seeded span"],
    ["min_ms", "0.5"],
    ["errors", "1"],
    ["attr", "order.id=9007199254740993"],
  ];
  await signIn(page, `/traces?${new URLSearchParams(input)}`);
  await expect(status(page)).toHaveText("No traces found.");
  const sent = requests[0].postDataJSON();
  expect(sent).toMatchObject({ service: "checkout", operation: "seeded span", min_duration_nanos: "500000", errors_only: true, limit: 50 });
  expect(requests[0].postData()).toContain('"order.id":9007199254740993');
  expect(BigInt(sent.end_unix_nano) - BigInt(sent.start_unix_nano)).toBe(900n * 10n ** 9n);
  await expect(field(page, "Time range")).toHaveValue("15m");
  await expect(field(page, "Service")).toHaveValue("checkout");
  await expect(field(page, "Operation")).toHaveValue("seeded span");
  await expect(field(page, "Min. duration (ms)")).toHaveValue("0.5");
  await expect(field(page, "Only traces with errors")).toBeChecked();
  await expect(field(page, "Attributes")).toHaveValue("order.id=9007199254740993");
  await expect(page.getByText("More filters (1 active)")).toBeVisible();
  const written = [...new URL(page.url()).searchParams].sort();
  expect(written).toEqual([...input].sort());

  await field(page, "Min. duration (ms)").fill("abc");
  await searchButton(page).click();
  await expect(page.getByText("Error: Enter a duration in milliseconds, 0 or more.")).toBeVisible();
  await expect(field(page, "Min. duration (ms)")).toBeFocused();
  await frames(page);
  expect(requests).toHaveLength(1);
});

test("Load older sends the accepted query, not what was typed since", async ({ page }) => {
  const posts = searchesOf(page);
  await answer(page, (body) => (body.cursor ? listOf(rowsOf("older", "1", 5)) : listOf(rowsOf("first", "0", 50), "c1")));
  await signIn(page, "/traces?operation=GET");
  await expect(status(page)).toContainText("Showing 50 traces");
  await field(page, "Operation").fill("zzz");
  await older(page).click();
  await expect(status(page)).toContainText("Showing 55 traces");
  const { cursor, ...rest } = posts[1];
  expect(cursor).toBe("c1");
  expect(rest).toEqual(posts[0]);
});

test("a stretch with no traces but more to read says so and loads the next stretch", async ({ page }) => {
  let calls = 0;
  await answer(page, () => (calls++ === 0 ? listOf([], "c1") : listOf(rowsOf("older", "1", 3))));
  await signIn(page, "/traces");
  await expect(status(page)).toHaveText("No more matches in this stretch. Older traces may still match.");
  await expect(page.getByRole("heading", { name: "No traces found" })).toHaveCount(0);
  await older(page).click();
  await expect(status(page)).toContainText("Showing 3 traces");
});

test("the Traces range publishes to the nav links", async ({ page }) => {
  const hrefs = () => Promise.all(["Logs", "Metrics", "Traces", "Dashboards"].map((name) => pages(page, name).getAttribute("href")));
  await signIn(page, "/traces");
  await expect(status(page)).toContainText("Showing");
  await field(page, "Time range").selectOption("6h");
  await expect(pages(page, "Metrics")).toHaveAttribute("href", "/metrics?range=6h");
  expect(await hrefs()).toEqual(["/?range=6h", "/metrics?range=6h", "/traces", "/dashboards"]);
  await pages(page, "Dashboards").click();
  await expect(h1(page, "Dashboards")).toBeVisible();
  expect(await hrefs()).toEqual(["/", "/metrics", "/traces", "/dashboards"]);
});

test("the three pages render the same Time range markup", async ({ page }) => {
  const markup = async () => {
    await field(page, "Time range").selectOption("custom");
    return page.evaluate(() => {
      const out = [];
      for (let n = document.querySelector("#range").closest(".field-inline"); n && !n.matches("button"); n = n.nextElementSibling) out.push(n.outerHTML);
      return out;
    });
  };
  await signIn(page, "/");
  await expect(h1(page, "Logs")).toBeVisible();
  const logs = await markup();
  await pages(page, "Metrics").click();
  await expect(h1(page, "Metrics")).toBeVisible();
  const metrics = await markup();
  await pages(page, "Traces").click();
  await expect(h1(page, "Traces")).toBeVisible();
  const traces = await markup();
  expect(logs.length).toBeGreaterThan(4);
  expect(metrics).toEqual(logs);
  expect(traces).toEqual(logs);
});

test("a result link is the trace route with the results query", async ({ page }) => {
  await signIn(page, "/traces?service=checkout");
  await expect(status(page)).toContainText("Showing");
  const link = rowLink(page, "seeded span");
  await expect(link).toHaveAttribute("href", `/traces/${SEEDED}?range=1h&service=checkout`);
  await link.click();
  await expect(page).toHaveURL(new RegExp(`/traces/${SEEDED}\\?range=1h&service=checkout$`));
  await expect(page.getByRole("region", { name: "seeded span", exact: true })).toBeVisible();
});

test("Back to results after selecting a span uses the browser history", async ({ page }) => {
  const posts = searchesOf(page);
  await serve(page);
  await answer(page, () => listOf([summary(A, "ROOT A"), summary(B, "ROOT B")]));
  await signIn(page, "/traces?service=checkout");
  await expect(status(page)).toContainText("Showing 2 traces");
  const results = pathOf(page);
  await rowLink(page, "ROOT A").click();
  await expect(heading(page, "ROOT A")).toBeVisible();
  await treeRow(page, "KID A").click();
  await expect(page).toHaveURL(new RegExp(`span=${KID_A}$`));
  const before = await entries(page);
  await back(page).click();
  await expect(rowLink(page, "ROOT A")).toBeVisible();
  expect(pathOf(page)).toBe(results);
  expect(await entries(page)).toEqual([before[0], before[1] - 1]);
  expect(posts).toHaveLength(1);
  await expect(rowLink(page, "ROOT A")).toBeFocused();
});

test("Back to results restores the original list after a fallback trip", async ({ page }) => {
  const posts = searchesOf(page);
  let fresh = 0;
  const original = [summary(A, "orig-1"), ...rowsOf("orig", "0", 50).slice(1)];
  await serve(page);
  await answer(page, (body) => (body.cursor ? listOf(rowsOf("older", "1", 10)) : fresh++ === 0 ? listOf(original, "c1") : listOf(rowsOf("fallback", "f", 10))));
  await signIn(page, "/traces?service=checkout");
  await expect(status(page)).toContainText("Showing 50 traces");
  await older(page).click();
  await expect(status(page)).toContainText("Showing 60 traces");
  await rowLink(page, "orig-1").click();
  await expect(heading(page, "ROOT A")).toBeVisible();
  await page.getByRole("link", { name: B, exact: true }).click();
  await expect(heading(page, "ROOT B")).toBeVisible();
  await back(page).click();
  await expect(status(page)).toContainText("Showing 10 traces");
  await expect(rowLink(page, "fallback-1")).toBeVisible();
  await page.goBack();
  await expect(heading(page, "ROOT B")).toBeVisible();
  await page.goBack();
  await expect(heading(page, "ROOT A")).toBeVisible();
  const before = await entries(page);
  const sent = posts.length;
  await back(page).click();
  await expect(rowLink(page, "orig-1")).toBeVisible();
  expect(await entries(page)).toEqual([before[0], before[1] - 1]);
  expect(posts).toHaveLength(sent);
  await expect(rowLink(page, "older-10")).toBeVisible();
  await expect(rowLink(page, "fallback-1")).toHaveCount(0);
  await expect(rowLink(page, "orig-1")).toBeFocused();
});

test("Back after opening a result keeps the paged list", async ({ page }) => {
  const posts = searchesOf(page);
  const target = rowLink(page, "paged-60");
  await page.route("**/api/traces/get", (route) => {
    const id = route.request().postDataJSON().trace_id;
    return route.fulfill({ json: body(id, [span(id, ROOT_A, NONE, "OPENED", 0, 2)]) });
  });
  await answer(page, (request) => (request.cursor ? listOf(rowsOf("paged", "0", 70).slice(50)) : listOf(rowsOf("paged", "0", 50), "c1")));
  await signIn(page, "/traces?service=checkout");
  await expect(status(page)).toContainText("Showing 50 traces");
  const written = pathOf(page);
  expect(written).toBe("/traces?range=1h&service=checkout");
  await older(page).click();
  await expect(status(page)).toContainText("Showing 70 traces");
  await target.scrollIntoViewIfNeeded();
  const scrolled = await page.evaluate(() => scrollY);
  expect(scrolled).toBeGreaterThan(0);
  const opened = await entries(page);
  const sent = posts.length;
  const returned = async () => {
    await expect(page.locator("a.trace-row")).toHaveCount(70);
    expect(await entries(page)).toEqual([opened[0] + 1, opened[1]]);
    expect(posts).toHaveLength(sent);
    expect(pathOf(page)).toBe(written);
    near(await page.evaluate(() => scrollY), scrolled, 1);
    await expect(target).toBeFocused();
  };

  await target.click();
  await expect(heading(page, "OPENED")).toBeVisible();
  expect(await entries(page)).toEqual([opened[0] + 1, opened[1] + 1]);
  await back(page).click();
  await returned();
  await page.goForward();
  await expect(heading(page, "OPENED")).toBeFocused();
  await page.goBack();
  await returned();
});

test("Back to results after a reload searches and never leaves the app", async ({ page }) => {
  const posts = searchesOf(page);
  await serve(page);
  await answer(page, () => listOf([summary(A, "ROOT A")]));
  await signIn(page, "/traces?range=6h");
  await expect(status(page)).toContainText("Showing 1 trace");
  await rowLink(page, "ROOT A").click();
  await expect(page).toHaveURL(new RegExp(`/traces/${A}\\?range=6h$`));
  await page.reload();
  await expect(heading(page, "ROOT A")).toBeVisible();
  const before = await entries(page);
  const sent = posts.length;
  await back(page).click();
  await expect(h1(page, "Traces")).toBeFocused();
  expect(pathOf(page)).toBe("/traces?range=6h");
  expect(posts).toHaveLength(sent + 1);
  expect(BigInt(posts.at(-1).end_unix_nano) - BigInt(posts.at(-1).start_unix_nano)).toBe(21600n * 10n ** 9n);
  expect(await entries(page)).toEqual([before[0] + 1, before[1] + 1]);
  await page.goBack();
  await expect(heading(page, "ROOT A")).toBeVisible();
  await back(page).click();
  await expect(h1(page, "Traces")).toBeFocused();
  expect(pathOf(page)).toBe("/traces?range=6h");

  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    Object.assign(json.logs[0], { trace_id: A, span_id: ROOT_A });
    await route.fulfill({ response, json });
  });
  await pages(page, "Logs").click();
  await page.locator(".log-row").first().click();
  await page.locator("#log-detail").getByRole("link", { name: "Open trace" }).click();
  await expect(heading(page, "ROOT A")).toBeVisible();
  const logs = posts.length;
  await back(page).click();
  await expect(h1(page, "Traces")).toBeFocused();
  expect(pathOf(page)).toBe("/traces?range=6h");
  expect(posts).toHaveLength(logs + 1);
});

test("Back and Forward between two results queries focus the heading", async ({ page }) => {
  await signIn(page, E1);
  await expect(status(page)).toHaveText("No traces found.");
  await pages(page, "Traces").click();
  await expect(status(page)).toContainText("Showing");
  await page.goBack();
  await expect(status(page)).toHaveText("No traces found.");
  await expect(h1(page, "Traces")).toBeFocused();
  await page.goForward();
  await expect(status(page)).toContainText("Showing");
  await expect(h1(page, "Traces")).toBeFocused();
});

test("results at 1280: the toolbar, the panels and the rows sit as designed", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await answer(page, () => listOf([summary(A, "ROOT A", { error: true }), summary(B, "ROOT B")]));
  await signIn(page, "/traces");
  await expect(status(page)).toContainText("Showing 2 traces");
  const box = (selector) => page.locator(selector).first().boundingBox();
  const head = await box(".page-head");
  near(head.x, 212);
  near(head.y, 12);
  expect(head.height).toBeGreaterThanOrEqual(44);
  const title = await box(".page-head h1");
  const button = await box(".page-head .button-primary");
  const select = await field(page, "Time range").boundingBox();
  expect(title.x).toBeLessThan(select.x);
  expect(title.x - head.x).toBeLessThan(20);
  near(button.x + button.width, head.x + head.width - 13, 1);
  expect(select.x).toBeGreaterThan(head.x + head.width / 2);
  const options = await box(".options");
  const results = await box(".rows-panel");
  near(options.y, head.y + head.height + 8);
  near(results.y, options.y + options.height + 8);
  for (const panel of [options, results]) {
    near(panel.x, head.x);
    near(panel.width, head.width);
  }
  const labels = await Promise.all([0, 1, 2, 3, 4, 5].map((i) => page.locator(".rows-head .label").nth(i).boundingBox()));
  const row = page.locator("a.trace-row").first();
  near((await row.boundingBox()).height, 24);
  const cells = await Promise.all(["time", ".sev", ".svc", ".tname", ".dur", ".spans"].map((selector) => row.locator(selector).boundingBox()));
  cells.forEach((cell, i) => {
    near(cell.x, labels[i].x, 1);
    near(cell.y + cell.height / 2, cells[0].y + cells[0].height / 2, 3);
    expect(cell.height).toBeLessThan(24);
  });
  await expect(row.locator(".sev")).toHaveText("ERROR");
});

for (const [width, height] of [[320, 640], [390, 844], [640, 400]]) {
  test(`results at ${width} px: long names wrap or cut, nothing scrolls sideways or inside`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const long = "n".repeat(200);
    const traces = [summary(A, long, { root: { service: "s".repeat(200), name: long }, error: true }), summary(B, "ROOT B"), ...rowsOf("more", "0", 20)];
    await answer(page, () => listOf(traces));
    await signIn(page, "/traces");
    await expect(status(page)).toContainText("Showing 22 traces");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollHeight > innerHeight)).toBe(true);
    const inner = await page.evaluate(() =>
      [...document.querySelectorAll("main *")]
        .filter((el) => {
          const style = getComputedStyle(el);
          const high = style.overflowY !== "visible" && el.scrollHeight > el.clientHeight + 2 && style.webkitLineClamp === "none";
          // Only a box that clips its text with an ellipsis shows the cut; any other overflow hides content.
          const wide = style.overflowX !== "visible" && !(["hidden", "clip"].includes(style.overflowX) && style.textOverflow === "ellipsis") && el.scrollWidth > el.clientWidth + 2;
          return high || wide;
        })
        .map((el) => el.className),
    );
    expect(inner).toEqual([]);
    const row = page.locator("a.trace-row").first();
    const name = await row.locator(".tname").evaluate((el) => el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight));
    if (width < 960) {
      expect(name).toBeLessThanOrEqual(2.05);
      expect((await row.boundingBox()).height).toBeGreaterThan(36);
      await expect(page.locator(".rows-head")).toBeHidden();
    }
  });
}

test("an old trace link sends no search while the trace route loads", async ({ page }) => {
  const posts = searchesOf(page);
  await signIn(page, "/");
  await expect(h1(page, "Logs")).toBeVisible();
  const trace = gate();
  await holdChunk(page, "Back to the waterfall", trace.held);
  try {
    await page.goto(`/traces#trace=${SEEDED}`);
    await expect(h1(page, "Traces")).toBeVisible();
    await frames(page);
    expect(posts).toEqual([]);
    trace.open();
    await expect(heading(page, "seeded span")).toBeVisible();
    expect(posts).toEqual([]);
  } finally {
    trace.open();
  }
});

test("an empty #trace= on the results shows the results", async ({ page }) => {
  const posts = searchesOf(page);
  await page.addInitScript(() => (window.start = history.length));
  await signIn(page, "/traces#trace=");
  await expect(status(page)).toContainText("Showing");
  const url = new URL(page.url());
  expect([url.pathname, url.hash]).toEqual(["/traces", ""]);
  await expect(h1(page, "Traces")).toBeVisible();
  expect(posts).toHaveLength(1);
  expect(await page.evaluate(() => history.length === window.start)).toBe(true);
});

// The trace view layout. Results layout is covered by the two "results at" tests above.
const LONG = "n".repeat(200);
const WIDE_ID = "0123456789abcdef".repeat(2);
const chain = (id, levels, each = () => ({})) =>
  Array.from({ length: levels }, (_, k) => span(id, sid(k + 1), k ? sid(k) : NONE, `LEVEL ${k + 1}`, k, levels - k, each(k)));

async function openTrace(page, id, spans, size = { width: 1280, height: 800 }) {
  await page.setViewportSize(size);
  await page.route("**/api/traces/get", (route) => route.fulfill({ json: body(id, spans) }));
  await signIn(page, `/traces/${id}`);
  await expect(page.getByRole("treeitem").first()).toBeVisible();
}

const rect = (locator) => locator.evaluate((el) => el.getBoundingClientRect().toJSON());
const tokenColor = (page, name) =>
  page.evaluate((name) => {
    const probe = document.createElement("div");
    probe.style.backgroundColor = `var(${name})`;
    document.body.append(probe);
    const color = getComputedStyle(probe).backgroundColor;
    probe.remove();
    return color;
  }, name);

const deepSpans = chain(WIDE_ID, 30, (k) => ({
  attributes: { "long.attribute": "v".repeat(200) },
  ...(k === 0 || k === 29 ? { name: LONG } : {}),
}));

for (const [label, size] of [
  ["320 px", { width: 320, height: 640 }],
  ["390 px", { width: 390, height: 844 }],
  ["200% zoom on 1280, a 640 px wide viewport", { width: 640, height: 400 }],
]) {
  test(`the trace view at ${label}: nothing scrolls sideways or inside, and the document scrolls`, async ({ page }) => {
    await openTrace(page, WIDE_ID, deepSpans, size);
    for (const level of [1, 30]) {
      await page.locator(`[role=treeitem][aria-level="${level}"]`).click();
      await expect(page.locator("#span-title")).toHaveText(level === 1 || level === 30 ? LONG : `LEVEL ${level}`);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      expect(await page.evaluate(() => document.documentElement.scrollHeight > innerHeight)).toBe(true);
      const inner = await page.evaluate(() =>
        [...document.querySelectorAll("main *")]
          .filter((el) => {
            const style = getComputedStyle(el);
            const high = style.overflowY !== "visible" && el.scrollHeight > el.clientHeight + 2;
            // Only a box that clips its text with an ellipsis shows the cut; any other overflow hides content.
            const wide = style.overflowX !== "visible" && !(["hidden", "clip"].includes(style.overflowX) && style.textOverflow === "ellipsis") && el.scrollWidth > el.clientWidth + 2;
            return high || wide;
          })
          .map((el) => `${el.tagName}.${el.getAttribute("class")}`),
      );
      expect(inner).toEqual([]);
    }
  });
}

test("the sticky span details stay in view while a 200-span waterfall scrolls, and follow it below 60rem", async ({ page }) => {
  const kids = Array.from({ length: 199 }, (_, i) => span(D, sid(i + 1), sid(0), `CHILD ${i + 1}`, i + 1, 1));
  const spans = [span(D, sid(0), NONE, "ROOT D", 0, 300, { attributes: { a: "b" } }), ...kids];
  await openTrace(page, D, spans);
  await page.evaluate(() => scrollTo(0, document.documentElement.scrollHeight));
  await frames(page);
  const panel = page.locator(".span-detail");
  const box = await rect(panel);
  near(box.top, 12);
  expect(box.bottom).toBeLessThanOrEqual(800 - 12 + 0.5);
  expect(await panel.evaluate((el) => getComputedStyle(el).overflowY)).toBe("auto");
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await panel.evaluate((el) => getComputedStyle(el).position)).toBe("static");
  expect((await rect(panel)).top).toBeGreaterThanOrEqual((await rect(page.locator(".waterfall"))).bottom);
});

test("the trace body at 1280: a 728 px waterfall beside a 320 px details panel", async ({ page }) => {
  await openTrace(page, A, TRACES[A].spans);
  const [water, detail] = [await rect(page.locator(".waterfall")), await rect(page.locator(".span-detail"))];
  near(water.width, 728);
  near(detail.width, 320);
  near(detail.left - water.right, 8);
  near(detail.top, water.top);
});

test("bars start at the same fraction of their track at every depth, and a 0 ns span still shows", async ({ page }) => {
  const spans = [
    ...chain(A, 20, (k) => (k < 4 ? {} : { name: k === 4 ? "HALF 4" : k === 16 ? "HALF 16" : `LEVEL ${k + 1}`, start_time_unix_nano: ns(50), end_time_unix_nano: ns(100) })),
    span(A, sid(99), NONE, "HALF 0", 50, 10),
    span(A, sid(98), sid(1), "ZERO", 20, 0),
  ];
  spans[0].end_time_unix_nano = ns(100);
  await openTrace(page, A, spans);
  const tracks = [];
  for (const name of ["HALF 0", "HALF 4", "HALF 16"]) {
    const row = treeRow(page, name);
    const [track, bar] = [await rect(row.locator(".track")), await rect(row.locator(".bar"))];
    tracks.push(track);
    near(bar.left - track.left, track.width / 2);
  }
  for (const track of tracks) {
    near(track.left, tracks[0].left);
    near(track.width, tracks[0].width);
  }
  const zeroBar = treeRow(page, "ZERO").locator(".bar");
  expect((await rect(zeroBar)).width).toBeGreaterThanOrEqual(2);
  await expect(zeroBar).toBeVisible();
  expect(await zeroBar.evaluate((el) => getComputedStyle(el).visibility)).toBe("visible");
});

test("a trace renders with no CSP violation", async ({ page }) => {
  await page.addInitScript(() => {
    window.violations = [];
    document.addEventListener("securitypolicyviolation", (event) => window.violations.push(event.violatedDirective));
  });
  await openTrace(page, WIDE_ID, deepSpans);
  await page.locator('[role=treeitem][aria-level="3"]').click();
  await expect(page.locator(".bar").first()).toBeVisible();
  await frames(page);
  expect(await page.evaluate(() => window.violations)).toEqual([]);
});

for (const scheme of ["light", "dark"]) {
  test(`${scheme}: bars, errors and the selected row use their tokens, and none relies on colour alone`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    const spans = [span(A, ROOT_A, NONE, "ROOT A", 0, 4), span(A, KID_A, ROOT_A, "FAILED A", 1, 2, { status_code: 2 })];
    await openTrace(page, A, spans);
    expect(await page.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches)).toBe(scheme === "dark");
    const bg = (locator) => locator.evaluate((el) => getComputedStyle(el).backgroundColor);
    expect(await bg(treeRow(page, "ROOT A").locator(".bar"))).toBe(await tokenColor(page, "--color-series-1"));
    const failed = page.getByRole("treeitem", { name: /^ERROR FAILED A\b/ });
    expect(await bg(failed.locator(".bar"))).toBe(await tokenColor(page, "--color-sev-error"));
    expect(await bg(treeRow(page, "ROOT A"))).toBe(await tokenColor(page, "--color-accent-subtle"));
    await expect(treeRow(page, "ROOT A")).toHaveAttribute("aria-selected", "true");
    await expect(page.getByRole("region", { name: "ROOT A" })).toBeVisible();
    await expect(failed.locator(".sev")).toHaveText("ERROR");
    await expect(treeRow(page, "ROOT A").locator(".sev")).toHaveCount(0);
  });
}

test("the indent stops at level 4 on a narrow screen and level 16 on a wide one, with L<level> past it", async ({ page }) => {
  const indent = async (level) => {
    const row = page.locator(`[role=treeitem][aria-level="${level}"]`);
    return (await rect(row.locator(".twisty"))).left - (await rect(row)).left;
  };
  await openTrace(page, WIDE_ID, deepSpans, { width: 320, height: 640 });
  const step = (await indent(2)) - (await indent(1));
  expect(step).toBeGreaterThan(0);
  near(await indent(5), (await indent(1)) + 4 * step);
  for (const level of [6, 17, 30]) near(await indent(level), await indent(5));
  await expect(page.locator('[role=treeitem][aria-level="5"] .lvl')).toHaveCount(0);
  await expect(page.locator('[role=treeitem][aria-level="6"] .lvl')).toHaveText("L6");
  await expect(page.locator('[role=treeitem][aria-level="30"] .lvl')).toHaveText("L30");
  await page.setViewportSize({ width: 1280, height: 800 });
  expect(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--indent-cap").trim())).toBe("16");
  near(await indent(17), (await indent(1)) + 16 * step);
  for (const level of [18, 30]) near(await indent(level), await indent(17));
  await expect(page.locator('[role=treeitem][aria-level="10"] .lvl')).toBeHidden();
  await expect(page.locator('[role=treeitem][aria-level="18"] .lvl')).toHaveText("L18");
});

test("the axis shows five labels at 1280 and three at 320", async ({ page }) => {
  await openTrace(page, A, TRACES[A].spans);
  await expect(page.locator(".axis .tick:visible")).toHaveCount(5);
  await page.setViewportSize({ width: 320, height: 640 });
  await expect(page.locator(".axis .tick:visible")).toHaveCount(3);
});

test("selecting another span scrolls the details back to the top", async ({ page }) => {
  const many = Object.fromEntries(Array.from({ length: 80 }, (_, i) => [`attribute.${i}`, `value ${i}`]));
  const spans = [span(A, ROOT_A, NONE, "ROOT A", 0, 4, { attributes: many }), span(A, KID_A, ROOT_A, "KID A", 1, 2, { attributes: many })];
  await openTrace(page, A, spans, { width: 1280, height: 600 });
  const panel = page.locator(".span-detail");
  await expect(page.getByRole("region", { name: "ROOT A" })).toBeVisible();
  await panel.evaluate((el) => (el.scrollTop = 400));
  expect(await panel.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  await treeRow(page, "KID A").click();
  await expect(page.getByRole("region", { name: "KID A" })).toBeVisible();
  await expect.poll(() => panel.evaluate((el) => el.scrollTop), { timeout: 5000 }).toBe(0);
});


// Presses `key` `count` times and returns each stop's accessible name and whether it has a visible ring.
async function stops(page, key, count) {
  const found = [];
  for (let i = 0; i < count; i++) {
    await page.keyboard.press(key);
    found.push(
      await page.evaluate(() => {
        const el = document.activeElement;
        const style = getComputedStyle(el);
        const seen = style.outlineStyle !== "none" && parseFloat(style.outlineWidth) > 0 && style.outlineColor !== "transparent" && !/,\s*0\)$/.test(style.outlineColor);
        return [(el.getAttribute("aria-label") || el.textContent).trim(), seen];
      }),
    );
  }
  return found;
}
const named = (found) => found.map(([name]) => name);
const ringed = (found) => found.map(([, ring]) => ring);

test("the trace view tab stops come in order, each with a ring, and the tree is one stop", async ({ page }) => {
  await serve(page);
  await page.route("**/api/alerts", (route) => route.fulfill({ json: { monitors: [] } }));
  await signIn(page, `/traces/${A}`);
  const title = page.locator("#trace-title");
  await expect(title).toBeFocused();
  await expect(page.locator("[role=tree] [tabindex='0']")).toHaveCount(1);
  const row = await treeRow(page, "ROOT A").getAttribute("aria-label");
  expect(row).toMatch(/^ROOT A checkout .+, starts at 0/);
  const after = await stops(page, "Tab", 4);
  expect(named(after)).toEqual([row, "Back to the waterfall", A, B]);
  await title.focus();
  const before = await stops(page, "Shift+Tab", 8);
  expect(named(before)).toEqual(["Back to results", "Sign out", "Alerts", "Dashboards", "Traces", "Metrics", "Logs", "Skip to content"]);
  expect(ringed([...after, ...before])).toEqual(Array(12).fill(true));
});

test("Expand all is a tab stop before the tree when a branch is collapsed", async ({ page }) => {
  const fillers = Array.from({ length: 500 }, (_, i) => span(D, sid(i + 10), sid(1), `FILL ${i}`, 1, 1));
  const spans = [span(D, sid(1), NONE, "ROOT D", 0, 10), span(D, sid(2), sid(1), "MID D", 1, 5), span(D, sid(3), sid(2), "LEAF D", 2, 1), ...fillers];
  await openTrace(page, D, spans);
  const expand = page.getByRole("button", { name: "Expand all" });
  await expect(expand).toBeVisible();
  await page.locator("#trace-title").focus();
  const found = await stops(page, "Tab", 3);
  expect(named(found)).toEqual(["Expand all", await treeRow(page, "ROOT D").getAttribute("aria-label"), "Back to the waterfall"]);
  expect(ringed(found)).toEqual([true, true, true]);
});

test("Try again is a tab stop after Back to results when the trace fails", async ({ page }) => {
  await page.route("**/api/traces/get", (route) => route.fulfill({ status: 500, json: { error: "get failed" } }));
  await signIn(page, `/traces/${A}`);
  const title = page.locator("#trace-title");
  await expect(title).toBeFocused();
  const found = [...(await stops(page, "Shift+Tab", 1)), ...(await stops(page, "Tab", 1))];
  expect(named(found)).toEqual(["Back to results", "Try again"]);
  expect(ringed(found)).toEqual([true, true]);
});

test.describe("coarse pointer", () => {
  test.use({ hasTouch: true, isMobile: true });

  test("tree and result rows are at least 44 px tall and the chevron slot at least 44 by 44", async ({ page, browserName }) => {
    test.skip(browserName !== "chromium", "Firefox has no isMobile emulation");
    await openTrace(page, A, TRACES[A].spans, { width: 390, height: 844 });
    expect(await page.evaluate(() => matchMedia("(pointer: coarse)").matches)).toBe(true);
    expect((await rect(treeRow(page, "KID A"))).height).toBeGreaterThanOrEqual(44);
    const slot = await rect(treeRow(page, "ROOT A").locator(".twisty"));
    expect(slot.width).toBeGreaterThanOrEqual(44);
    expect(slot.height).toBeGreaterThanOrEqual(44);
    await answer(page, () => listOf([summary(A, "ROOT A")]));
    await page.goto("/traces");
    await expect(status(page)).toContainText("Showing 1 trace");
    const result = page.locator("a.trace-row").first();
    expect((await rect(result)).height).toBeGreaterThanOrEqual(44);
    await page.setViewportSize({ width: 1280, height: 800 });
    expect((await rect(result)).height).toBeGreaterThanOrEqual(44);
  });
});

test("tree rows are at least 24 px tall with a fine pointer, and the chevron slot at least 24 by 24", async ({ page }) => {
  await openTrace(page, A, TRACES[A].spans);
  const row = await rect(treeRow(page, "KID A"));
  expect(row.height).toBeGreaterThanOrEqual(24);
  const slot = await rect(treeRow(page, "ROOT A").locator(".twisty"));
  expect(slot.width).toBeGreaterThanOrEqual(24);
  expect(slot.height).toBeGreaterThanOrEqual(24);
});
