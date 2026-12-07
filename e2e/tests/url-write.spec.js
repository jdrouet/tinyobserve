import { expect, test } from "@playwright/test";
import { cannedReplies, holdNavigation, parkNextText, traceNavigation } from "./park.js";
import { signIn } from "./sign-in.js";

// A page that writes its URL and then sends its queries (#488), driven on the Dashboards page.
const CHECKOUT = "/dashboards?name=checkout";
const ENDED = "Your session has ended. Enter the token again.";
const status = (page) => page.getByRole("status");
const card = (page, name) => page.getByRole("region", { name, exact: true });
const tile = (page) => card(page, "Checkout latency, whole range").getByRole("listitem");
const environment = (page) => page.getByLabel("deployment.environment");
const list = (page) => page.getByRole("link", { name: /Checkout/ });
const dashboardsLink = (page) => page.getByRole("navigation").getByRole("link", { name: "Dashboards" });
const search = (page) => page.evaluate(() => location.search);
const order = (page) => page.evaluate(() => window.order);
const entryOf = (page) => page.evaluate(() => [history.length, history.state["sveltekit:metadata"].historyIndex]);
const fetched = (events, path) => events.filter((event) => event.startsWith(`fetch:${path} `));
const holdsNav = (page) => page.waitForFunction(() => window.navHeld, undefined, { timeout: 5000 });
const releaseNav = (page) => page.evaluate(() => window.releaseNav?.());

// A bounded wait for the page to paint what it has: two animation frames.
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

// Records `fetch:<path> <search at dispatch> <body>` in window.order, and every page error.
async function prepare(page) {
  await traceNavigation(page);
  await cannedReplies(page);
  await holdNavigation(page);
  await page.addInitScript(() => {
    window.errors = [];
    addEventListener("unhandledrejection", (e) => window.errors.push("unhandledrejection: " + e.reason));
    addEventListener("error", (e) => window.errors.push("error: " + e.message));
    const send = window.fetch;
    window.fetch = function (input, init) {
      const path = new URL(String(input), location.href).pathname;
      window.order.push(`fetch:${path} ${location.search} ${init?.body ?? ""}`);
      return send.apply(this, arguments);
    };
  });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  return errors;
}

async function noErrors(page, errors) {
  await settle(page);
  expect(errors).toEqual([]);
  expect(await page.evaluate(() => window.errors)).toEqual([]);
}

async function openCheckout(page) {
  await signIn(page, "/dashboards");
  await list(page).click();
  await expect(status(page)).toHaveText(/^3 panels, /);
}

test("U1: a page that writes its URL first still shows the replies it asked for", async ({ page }) => {
  const errors = await prepare(page);
  let network = 0;
  page.on("request", (request) => new URL(request.url()).pathname === "/api/metrics/query" && network++);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toHaveText(/^3 panels, /);
  await expect(tile(page)).toContainText("0.2");

  await page.evaluate(() => {
    const body = JSON.stringify({ groups: [{ labels: {}, values: [0.37] }], timestamps_unix_nano: [String(Date.now()) + "000000"] });
    window.canned["/api/metrics/names"] = JSON.stringify({ metrics: [], truncated: false });
    window.canned["/api/metrics/query"] = body;
    window.canned["/api/logs/search"] = JSON.stringify({ logs: [], next_cursor: null });
  });
  const [mark, before] = [(await order(page)).length, network];
  await environment(page).selectOption({ label: "staging" });

  await expect(tile(page)).toContainText("0.37");
  await expect(status(page)).toHaveText(/^3 panels, /);
  await expect(page.locator('section[aria-busy="true"]')).toHaveCount(0);
  const after = (await order(page)).slice(mark);
  const written = after.findIndex((event) => event.startsWith("replace:") && event.includes("var=staging"));
  expect(written).toBeGreaterThanOrEqual(0);
  expect(written).toBeLessThan(after.findIndex((event) => event.startsWith("fetch:/api/metrics/query ")));
  for (const [path, count] of [["/api/metrics/query", 2], ["/api/metrics/names", 1], ["/api/logs/search", 1]]) {
    expect(fetched(after, path)).toHaveLength(count);
    for (const event of fetched(after, path)) expect(event).toContain("var=staging");
  }
  expect(network).toBe(before);
  await noErrors(page, errors);
});

test("U2: the URL is written before the queries are sent", async ({ page }) => {
  await parkNextText(page, "/api/metrics/query");
  const errors = await prepare(page);
  await openCheckout(page);
  const mark = (await order(page)).length;
  await page.evaluate(() => window.arm());
  try {
    await environment(page).selectOption({ label: "staging" });
    await page.waitForFunction(() => window.parked.length === 1, undefined, { timeout: 5000 });
    const [sent] = fetched((await order(page)).slice(mark), "/api/metrics/query");
    expect(sent).toContain("var=staging");
    expect(sent).toContain('"staging"');
    expect(await search(page)).toContain("var=staging");

    await page.evaluate(() => history.back());
    await expect(list(page)).toBeVisible();
  } finally {
    await page.evaluate(() => window.release());
  }
  await noErrors(page, errors);
  await page.evaluate(() => history.forward());
  await expect(tile(page)).toContainText("0.8");
  await expect(card(page, "Checkout latency").getByRole("checkbox", { name: /http\.route=\/cart/ })).toBeVisible();
  expect(await search(page)).toContain("var=staging");
});

// A write held by the navigation under way is superseded by a link or by Back, without taking over their entry.
for (const [id, name, leave, again] of [
  ["U3", "a link", (page) => dashboardsLink(page).click(), "back"],
  ["U4", "Back", (page) => page.evaluate(() => history.back()), "forward"],
]) {
  test(`${id}: ${name} supersedes a held write`, async ({ page }) => {
    const errors = await prepare(page);
    await openCheckout(page);
    await page.evaluate(() => window.armNav());
    let mark;
    try {
      await environment(page).selectOption({ label: "staging" });
      await holdsNav(page);
      await leave(page);
      await expect(page.getByRole("heading", { level: 1, name: "Dashboards" })).toBeVisible();
      await expect(list(page)).toBeVisible();
      await settle(page);
      mark = (await order(page)).length;
    } finally {
      await releaseNav(page);
    }
    await noErrors(page, errors);
    const after = (await order(page)).slice(mark);
    expect(fetched(after, "/api/dashboards")).toHaveLength(0);
    expect(fetched(after, "/api/metrics/query")).toHaveLength(0);
    expect(await search(page)).toBe("");
    await expect(list(page)).toBeVisible();

    await page.evaluate((direction) => history[direction](), again);
    await expect(tile(page)).toContainText("0.8");
    expect(await search(page)).toContain("var=staging");
    if (id === "U3") {
      await page.evaluate(() => history.forward());
      await expect(list(page)).toBeVisible();
    }
  });
}

test("U5: a same-URL link that overlaps a held write reloads the page", async ({ page }) => {
  const errors = await prepare(page);
  await signIn(page, CHECKOUT);
  await expect(status(page)).toHaveText(/^3 panels, /);
  const before = await entryOf(page);
  await page.evaluate(() => window.armNav());
  let mark;
  try {
    await environment(page).selectOption({ label: "staging" });
    await holdsNav(page);
    const first = (await order(page)).length;
    await page.evaluate(() => {
      const link = document.body.appendChild(document.createElement("a"));
      link.href = location.href;
      link.click();
      link.remove();
    });
    await expect(tile(page)).toContainText("0.8");
    await expect(status(page)).toHaveText(/^3 panels, /);
    expect(fetched((await order(page)).slice(first), "/api/dashboards").length).toBeGreaterThan(0);
    await settle(page);
    mark = (await order(page)).length;
  } finally {
    await releaseNav(page);
  }
  await noErrors(page, errors);
  const after = (await order(page)).slice(mark);
  expect(fetched(after, "/api/dashboards")).toHaveLength(0);
  expect(fetched(after, "/api/metrics/query")).toHaveLength(0);
  expect(await entryOf(page)).toEqual(before);
  expect(await search(page)).toContain("var=staging");
});

test("B2: a same-URL reload keeps the replies it asked for", async ({ page }) => {
  const errors = await prepare(page);
  await signIn(page, "/dashboards");
  await expect(list(page)).toBeVisible();
  const before = await entryOf(page);

  const leg = async (canned, check) => {
    await page.evaluate((reply) => {
      window.canned["/api/dashboards"] = reply;
      window.armNav();
    }, canned);
    try {
      await dashboardsLink(page).click();
      await holdsNav(page);
      await check();
    } finally {
      await releaseNav(page);
    }
  };
  const canned = { dashboards: [{ name: "canned", title: "Canned", range: "1h", panels: [] }] };
  await leg(JSON.stringify(canned), () => expect(page.getByRole("link", { name: /Canned/ })).toBeVisible());
  await settle(page);
  expect(await entryOf(page)).toEqual(before);
  await leg({ status: 401, body: "{}" }, () => expect(page.getByText(ENDED)).toBeVisible());
  await noErrors(page, errors);
});

test("R14: a same-URL reload that changes the Variable writes it after the navigation", async ({ page }) => {
  const errors = await prepare(page);
  await signIn(page, `${CHECKOUT}&range=1h&var=staging`);
  await expect(status(page)).toHaveText(/^3 panels, /);
  const text = await page.evaluate(async () => {
    const response = await fetch("/api/dashboards", { method: "POST", headers: { "content-type": "application/json" }, body: "{}" });
    return response.text();
  });
  const definitions = JSON.parse(text);
  definitions.dashboards.find((d) => d.name === "checkout").variable.values = ["canary", "production"];
  await page.evaluate((reply) => {
    window.canned["/api/dashboards"] = reply;
    window.armNav();
  }, JSON.stringify(definitions));

  const mark = (await order(page)).length;
  try {
    await page.evaluate(() => {
      const link = document.body.appendChild(document.createElement("a"));
      link.href = location.href;
      link.click();
      link.remove();
    });
    await holdsNav(page);
    await expect.poll(() => environment(page).evaluate((select) => select.selectedOptions[0].textContent)).toBe("canary");
    const held = (await order(page)).slice(mark);
    for (const path of ["/api/metrics/query", "/api/metrics/names", "/api/logs/search"]) expect(fetched(held, path)).toHaveLength(0);
    expect(await search(page)).toContain("var=staging");
  } finally {
    await releaseNav(page);
  }
  await expect.poll(() => search(page)).toContain("var=canary");
  await expect(status(page)).toHaveText(/^3 panels, /);
  await expect(page.locator('section[aria-busy="true"]')).toHaveCount(0);
  const after = (await order(page)).slice(mark);
  const queries = fetched(after, "/api/metrics/query");
  expect(queries.length).toBeGreaterThan(0);
  for (const event of queries) expect(event).toContain("var=canary");
  await noErrors(page, errors);
});
