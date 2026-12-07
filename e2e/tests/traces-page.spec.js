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
