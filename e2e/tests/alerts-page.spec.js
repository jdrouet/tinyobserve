import { expect, test } from "@playwright/test";
import { signIn } from "./sign-in.js";

const BIG = "9007199254740993";
const TOKEN = { Authorization: "Bearer e2e-api-token", "Content-Type": "application/json" };

const block = (page, name) => page.getByRole("region", { name, exact: true });
const openRows = (section) => section.locator(":scope > ol > li");

// The page shows the local time of `ms` as YYYY-MM-DD HH:MM:SS.
const localText = (page, ms) =>
  page.evaluate((ms) => {
    const d = new Date(ms);
    const p = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  }, ms);

const localIso = async (page, ms) => (await localText(page, ms)).replace(" ", "T");
const param = (page, key) => new URL(page.url()).searchParams.get(key);
const field = (page, id) => page.locator("#" + id);
const OPENED = "Opened from an Alert. This page cannot show: ";
const said = (page, panel) => page.getByRole("region", { name: panel }).getByRole("status");

const metricQuery = (metric, by = [], attributes = {}) => ({
  signal: "metrics",
  metric,
  attributes,
  by,
  aggregation: "avg",
  step_secs: 60,
});

function monitor(name, query, alerts, extra = {}) {
  return {
    name,
    query,
    condition: { comparison: ">", threshold: 90 },
    interval_secs: 60,
    for: 1,
    no_data: true,
    connectors: [],
    alerts,
    ...extra,
  };
}

// Each inner group is itself a JSON string, so its big integer is made bare before the outer
// JSON.stringify, and the outer `where` value after it. A rounding parser at either layer shows.
const group = (tagged) => JSON.stringify(tagged).replace('"__BIG__"', BIG);
const serve = (monitors) => JSON.stringify({ monitors }).replace('"__WHERE__"', BIG);

test("Alerts page lists the seeded Monitors, attention first", async ({ page, request }) => {
  test.setTimeout(90_000);
  await expect
    .poll(
      async () => {
        const response = await request.post("/api/alerts", { headers: TOKEN, data: {} });
        if (!response.ok()) return { status: response.status() };
        const { monitors } = await response.json();
        return Object.fromEntries(monitors.map((m) => [m.name, m.alerts.map((a) => a.state)]));
      },
      {
        timeout: 30_000,
        message: "seeded Monitor states (e2e-quiet ok, e2e-firing firing, e2e-silent no_data)",
      },
    )
    .toEqual({ "e2e-quiet": ["ok"], "e2e-firing": ["firing"], "e2e-silent": ["no_data"], "e2e-pending": [] });

  await signIn(page, "/alerts");
  await expect(page.getByRole("heading", { level: 1, name: "Alerts" })).toBeVisible();
  await expect(page).toHaveTitle("Alerts · tinyobserve");
  await expect(page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: /^Alerts/ })).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["e2e-firing", "e2e-silent", "e2e-quiet", "e2e-pending"]);

  const firing = block(page, "e2e-firing");
  await expect(firing.getByRole("listitem")).toHaveCount(1);
  const row = firing.getByRole("listitem");
  await expect(row).toContainText("FIRING");
  await expect(row).toContainText("All data");
  await expect(row.getByText(/^\d+(s|m)$/)).toBeVisible();
  await expect(row.locator("time")).toHaveText(/^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d$/);
  await expect(firing.locator(".counts")).toHaveText("1 firing");
  await expect(firing.locator(".condition")).toHaveText("logs from e2e-no-such-service < 1 per 60 s Step");
  await expect(firing.locator(".settings")).toHaveText("Every 60 s · Step 60 s · No Connector");

  const silent = block(page, "e2e-silent");
  await expect(silent.getByRole("listitem")).toContainText("NO DATA");
  await expect(silent.locator(".counts")).toHaveText("1 no data");
  await expect(silent.locator(".condition")).toHaveText("avg e2e.no.such.metric > 0");
  await expect(silent.locator(".settings")).toHaveText("Every 5 s · Step 5 s · No data alert on · No Connector");

  const quiet = block(page, "e2e-quiet");
  await expect(quiet.getByRole("listitem")).toHaveCount(0);
  await expect(quiet.locator("summary")).toHaveText("1 OK");
  await quiet.locator("summary").click();
  await expect(quiet.getByRole("listitem")).toContainText(["OK"]);
  await expect(quiet.getByRole("listitem")).toContainText(["All data"]);

  const pending = block(page, "e2e-pending");
  await expect(pending.locator(".condition")).toHaveText("avg e2e.no.such.metric > 90 for 3 checks by host where state=user");
  await expect(pending).toContainText("No Alert yet. The first check has not run.");

  await expect(page.getByRole("status")).toHaveText(
    /^Checked at \d\d:\d\d:\d\d\. 2 Alerts need attention\. Times are in .+\.$/,
  );

  const since = new Date(await silent.locator("time").getAttribute("datetime")).getTime();
  await silent.getByRole("link", { name: /Open in Metrics$/ }).click();
  await expect(page).toHaveURL(/\/metrics\?/);
  await expect(field(page, "name")).toHaveValue("e2e.no.such.metric");
  await expect(field(page, "agg")).toHaveValue("avg");
  await expect(field(page, "step")).toHaveValue("0");
  await expect(page.getByRole("paragraph").filter({ hasText: OPENED + "Step 5 s." })).toBeVisible();
  await expect.poll(() => param(page, "from")).toBe(await localIso(page, since - 30 * 60_000));
  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
  await expect(page.getByRole("heading", { level: 1, name: "Alerts" })).toBeVisible();

  await block(page, "e2e-firing").getByRole("link", { name: /Open in Logs$/ }).click();
  await expect(page).toHaveURL(/service=e2e-no-such-service/);
  expect(new URL(page.url()).pathname).toBe("/");
  await expect(field(page, "service")).toHaveValue("e2e-no-such-service");
  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
});

test("Alerts page decodes groups, sorts Alerts and refreshes", async ({ page }) => {
  const now = Date.now();
  const since = (ms) => String(BigInt(now - ms) * 1000000n);
  const alert = (g, state, ms, failed = false) => ({
    group: g,
    state,
    since_unix_nano: since(ms),
    notification_failed: failed,
  });
  const host = (h, region) => JSON.stringify({ host: { s: h }, region: { s: region } });
  const m = 60_000;
  const h = 60 * m;
  const d = 24 * h;

  const fixture = (web3) => [
    monitor("m-ok", metricQuery("m.ok", ["host"]), [
      alert(JSON.stringify({ host: { s: "a" } }), "ok", 5 * m),
      alert(JSON.stringify({ host: { s: "b" } }), "ok", 9 * m),
    ]),
    monitor("m-silent", metricQuery("m.silent"), [alert("{}", "no_data", 30 * m)]),
    monitor(
      "m-typed",
      metricQuery("m.typed", ["ratio", "ids", "up"]),
      [alert(group({ ids: { a: [{ i: "__BIG__" }, { s: "x" }] }, ratio: { d: "0" }, up: null }), "firing", 2 * m)],
    ),
    monitor(
      "m-grouped",
      metricQuery("system.cpu.utilization", ["host", "region"]),
      [
        alert(host("web-1", "eu"), "ok", 4 * d + h),
        alert(host("web-2", "eu"), "firing", 3 * h + 5 * m + 10_000),
        alert(host("web-3", "us"), web3, 12 * m + 5000, web3 === "firing"),
        alert(host("web-4", "us"), "ok", 2 * d),
        alert(group({ host: { i: "__BIG__" }, region: null }), "no_data", h),
      ],
      { for: 3, connectors: ["phone", "home"] },
    ),
    monitor(
      "m-logs",
      {
        signal: "logs",
        service: "api",
        min_severity: "error",
        attributes: { "order.id": "__WHERE__" },
        text: "timeout",
        by: ["service.name"],
        step_secs: 60,
      },
      [],
      { condition: { comparison: ">=", threshold: 1 }, no_data: false },
    ),
  ];

  const initial = serve(fixture("firing"));
  expect(initial).toContain(`\\"i\\":${BIG}`);
  expect(initial).toContain(`"order.id":${BIG}`);
  let next = () => ({ status: 200, body: initial });
  await page.route("**/api/alerts", (route) => {
    const { status, body } = next();
    return route.fulfill({ status, body, contentType: "application/json" });
  });
  await page.clock.setFixedTime(now);
  await signIn(page, "/alerts");

  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["m-typed", "m-grouped", "m-silent", "m-ok", "m-logs"]);
  await expect(page.getByRole("status")).toContainText("5 Alerts need attention");
  await expect(block(page, "m-typed").getByRole("listitem")).toContainText(`ids=[${BIG}, x], ratio=0, up=(none)`);

  const grouped = block(page, "m-grouped");
  const open = openRows(grouped);
  await expect(open).toHaveCount(3);
  await expect(open.nth(0)).toContainText("host=web-3, region=us");
  await expect(open.nth(0).locator("[aria-hidden]")).toHaveText("12m");
  await expect(open.nth(0).locator(".for .visually-hidden")).toHaveText("for 12 minutes");
  await expect(open.nth(0).getByText("Notification failed")).toBeVisible();
  await expect(open.nth(1)).toContainText("host=web-2, region=eu");
  await expect(open.nth(1).locator("[aria-hidden]")).toHaveText("3h 5m");
  await expect(open.nth(2)).toContainText(`host=${BIG}, region=(none)`);
  await expect(grouped.locator(".counts")).toHaveText("2 firing · 1 no data · 2 OK");
  await expect(grouped.locator(".settings")).toHaveText("Every 60 s · Step 60 s · No data alert on · Notifies phone, home");
  await expect(grouped.locator(".condition")).toHaveText(
    "avg system.cpu.utilization > 90 for 3 checks by host, region",
  );

  const fold = grouped.locator("details");
  await expect(fold.locator("summary")).toHaveText("2 OK");
  await fold.locator("summary").click();
  const folded = fold.getByRole("listitem");
  await expect(folded).toHaveCount(2);
  await expect(folded.nth(0)).toContainText("host=web-4");
  await expect(folded.nth(0).locator("[aria-hidden]")).toHaveText("2d");
  await expect(folded.nth(1)).toContainText("host=web-1");
  await expect(folded.nth(1).locator("[aria-hidden]")).toHaveText("4d");

  await expect(block(page, "m-logs").locator(".condition")).toHaveText(
    `logs from api at ERROR or above containing "timeout" >= 1 per 60 s Step by service.name where order.id=${BIG}`,
  );

  const sinceMs = now - (12 * m + 5000);
  const time = open.nth(0).locator("time");
  await expect(time).toBeVisible();
  await expect(time).toHaveAttribute("datetime", new Date(sinceMs).toISOString());
  await expect(time).toHaveText(await localText(page, sinceMs));

  const refresh = page.getByRole("button", { name: "Refresh", exact: true });
  const refreshed = serve(fixture("ok"));
  next = () => ({ status: 200, body: refreshed });
  await refresh.click();
  await expect(grouped.locator(".counts")).toHaveText("1 firing · 1 no data · 3 OK");
  await expect(grouped.locator("summary")).toHaveText("3 OK");
  await expect(grouped.locator("details").getByRole("listitem").filter({ hasText: "host=web-3" })).toBeVisible();
  await expect(refresh).toBeFocused();

  const status = page.getByRole("status");
  const checked = await status.textContent();
  const web2 = open.filter({ hasText: "host=web-2" }).locator("[aria-hidden]");
  await expect(web2).toHaveText("3h 5m");
  await page.clock.setFixedTime(now + 61_000);
  next = () => ({ status: 500, body: JSON.stringify({ error: "alerts failed" }) });
  await refresh.click();
  await expect(page.getByRole("heading", { level: 2, name: "Error: Alerts could not be loaded." })).toBeVisible();
  await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
  const list = page.locator(".monitors");
  await expect(list).toHaveCSS("opacity", "0.6");
  await expect(list).not.toHaveAttribute("aria-busy", /.*/);
  await expect(grouped).toBeVisible();
  await expect(status).toHaveText(checked);
  await expect(web2).toHaveText("3h 5m");
  await expect(refresh).toHaveText("Refresh");
  await expect(refresh).not.toHaveAttribute("aria-busy", /.*/);
  await expect(refresh).toBeFocused();
});

test("Alerts page fits 320 px with long names", async ({ page }) => {
  const now = Date.now();
  const longName = "monitor-" + "n".repeat(80);
  const connector = "connector-" + "c".repeat(80);
  const value = "h".repeat(120);
  const sinceMs = now - 90_000;
  const body = serve([
    monitor(longName, metricQuery("m.long", ["host"]), [
      {
        group: JSON.stringify({ host: { s: value } }),
        state: "firing",
        since_unix_nano: String(BigInt(sinceMs) * 1000000n),
        notification_failed: true,
      },
    ], { connectors: [connector] }),
  ]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.setViewportSize({ width: 320, height: 640 });
  await signIn(page, "/alerts");

  const section = block(page, longName);
  const row = section.getByRole("listitem");
  await expect(row).toContainText(`host=${value}`);
  await expect(row.locator("time")).toBeVisible();
  await expect(row.locator("time")).toHaveText(await localText(page, sinceMs));
  await expect(row.getByText("Notification failed")).toBeVisible();

  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  for (const part of [section.getByRole("heading", { level: 2 }), section.locator(".settings"), row.locator(".group")]) {
    const fits = await part.evaluate((el) => {
      const { fontSize } = getComputedStyle(el);
      return el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().height > 1.5 * parseFloat(fontSize);
    });
    expect(fits).toBe(true);
  }
});

test("A first load that fails can be retried, and no Monitors says so", async ({ page }) => {
  let calls = 0;
  await page.route("**/api/alerts", (route) =>
    ++calls === 1
      ? route.fulfill({ status: 500, body: JSON.stringify({ error: "alerts failed" }), contentType: "application/json" })
      : route.fulfill({ body: JSON.stringify({ monitors: [] }), contentType: "application/json" }),
  );
  await signIn(page, "/alerts");

  await expect(page.getByRole("heading", { level: 2, name: "Error: Alerts could not be loaded." })).toBeVisible();
  await expect(page.locator(".monitors")).toHaveCount(0);

  await page.getByRole("button", { name: "Try again" }).click();
  await expect(
    page.getByText("No Monitors are configured. Monitors are defined in the [alerting] section of the config file."),
  ).toBeVisible();
  await expect(page.getByRole("status")).toContainText("No Alert needs attention.");
  await expect(page.getByRole("heading", { level: 1, name: "Alerts" })).toBeFocused();
});

test("Try again leaves focus alone when the user moved it while the request was pending", async ({ page }) => {
  let calls = 0;
  let release;
  const held = new Promise((resolve) => (release = resolve));
  await page.route("**/api/alerts", async (route) => {
    if (++calls === 1) {
      return route.fulfill({ status: 500, body: JSON.stringify({ error: "alerts failed" }), contentType: "application/json" });
    }
    await held;
    return route.fulfill({ body: JSON.stringify({ monitors: [] }), contentType: "application/json" });
  });
  await signIn(page, "/alerts");
  await expect(page.getByRole("heading", { level: 2, name: "Error: Alerts could not be loaded." })).toBeVisible();

  await page.getByRole("button", { name: "Try again" }).click();
  await expect.poll(() => calls).toBe(2);
  const refresh = page.getByRole("button", { name: /^Refresh/ });
  await refresh.focus();
  await expect(refresh).toBeFocused();
  release();

  await expect(page.getByText("No Monitors are configured.")).toBeVisible();
  await expect(refresh).toBeFocused();
  await expect(page.getByRole("heading", { level: 1, name: "Alerts" })).not.toBeFocused();
});

test("Alert rows open Metrics and Logs with the Monitor query and the group", async ({ page }) => {
  const now = Date.now();
  const m = 60_000;
  const click = now + 5 * m;
  const since = (ms) => String(BigInt(ms) * 1000000n);
  const alert = (g, state, at, failed = false) => ({ group: g, state, since_unix_nano: since(at), notification_failed: failed });
  const body = serve([
    monitor(
      "m-cpu",
      { ...metricQuery("e2e.alert.cpu", ["host", "n", "ratio", "up"], { state: "user" }), aggregation: { quantile: 0.75 }, step_secs: 300 },
      [alert(group({ host: { s: "123" }, n: { i: "__BIG__" }, ratio: { d: "3ff0000000000000" }, up: { bool: true } }), "firing", now - 12 * m, true)],
    ),
    monitor(
      "m-logs",
      {
        signal: "logs",
        service: "api",
        min_severity: "error",
        attributes: { "order.id": "__WHERE__" },
        text: "timeout",
        by: ["pod", "service.name"],
        step_secs: 60,
      },
      [
        alert(group({ pod: null, "service.name": { s: "api" } }), "firing", now - 12 * m),
        alert(JSON.stringify({ pod: { s: "p-1" }, "service.name": { s: "api" } }), "ok", now - 40 * 24 * 60 * m),
      ],
      { condition: { comparison: ">=", threshold: 1 } },
    ),
    monitor("m-count", { ...metricQuery("e2e.alert.count"), aggregation: "sum" }, [alert("{}", "firing", now - 2 * m)]),
  ]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.route("**/api/metrics/names", (route) =>
    route.fulfill({
      json: { metrics: [{ name: "e2e.alert.count", kind: "counter", unit: "1", series: 1 }], truncated: false },
    }),
  );
  await page.route("**/api/metrics/query", (route) => route.fulfill({ json: { timestamps_unix_nano: [], groups: [] } }));
  await page.route("**/api/metrics/tags", (route) => route.fulfill({ json: { series: 0, tags: [] } }));
  await page.route("**/api/logs/search", (route) => route.fulfill({ json: { logs: [], next_cursor: null } }));
  await page.clock.setFixedTime(now);
  await signIn(page, "/alerts");
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["m-cpu", "m-logs", "m-count"]);

  const back = async () => {
    await page.goBack();
    await expect(page.getByRole("heading", { level: 1, name: "Alerts" })).toBeVisible();
  };
  const notice = (text) => expect(page.getByRole("paragraph").filter({ hasText: OPENED + text })).toBeVisible();

  const cpu = block(page, "m-cpu").getByRole("link", { name: /^FIRING host=123.* Open in Metrics$/ });
  await page.clock.setFixedTime(click);
  await cpu.focus();
  await page.keyboard.press("Enter");
  await expect(field(page, "name")).toHaveValue("e2e.alert.cpu");
  await expect(field(page, "agg")).toHaveValue("quantile");
  await expect(field(page, "quantile")).toHaveValue("0.75");
  await expect(field(page, "step")).toHaveValue("300");
  await expect(field(page, "attributes")).toHaveValue('state=user\nhost="123"\nn=9007199254740993\nratio=1.0\nup=true');
  await expect.poll(() => param(page, "from")).toBe(await localIso(page, now - 42 * m));
  await expect.poll(() => param(page, "to")).toBe(await localIso(page, click));
  await expect(page.getByText(OPENED)).toHaveCount(0);
  await expect.soft(said(page, "Chart")).toHaveText("No data found.");
  await back();

  const logs = block(page, "m-logs");
  await logs.getByRole("link", { name: /^FIRING .* Open in Logs$/ }).click();
  await expect(field(page, "service")).toHaveValue("api");
  await expect(page.getByRole("radio", { name: /^error\b/i })).toBeChecked();
  await expect(field(page, "text")).toHaveValue("timeout");
  await expect(field(page, "attributes")).toHaveValue("order.id=9007199254740993\nservice.name=api");
  await notice("pod=(none).");
  await expect.soft(said(page, "Results")).toHaveText("No logs found. " + OPENED + "pod=(none).");
  await back();

  await logs.locator("summary").click();
  const later = now + 10 * m;
  await page.clock.setFixedTime(later);
  await logs.locator("details").getByRole("link", { name: /Open in Logs$/ }).click();
  const floor = await localIso(page, later - 31 * 24 * 60 * m);
  await expect.poll(() => param(page, "from")).toBe(floor);
  await notice(`data before ${floor.replace("T", " ")}.`);
  await expect.soft(said(page, "Results")).toHaveText(`No logs found. ${OPENED}data before ${floor.replace("T", " ")}.`);
  await back();

  await page.clock.setFixedTime(click);
  await block(page, "m-count").getByRole("link", { name: /Open in Metrics$/ }).click();
  await expect(field(page, "agg")).toHaveValue("rate");
  await notice("Aggregation Sum.");
  await expect.soft(said(page, "Chart")).toHaveText("No data found. " + OPENED + "Aggregation Sum.");
});

test("Try again keeps the Alert note when the first chart request failed", async ({ page }) => {
  const at = (ms) => String(BigInt(ms) * 1000000n);
  const body = serve([monitor("m-count", { ...metricQuery("e2e.alert.count"), aggregation: "sum" }, [{ group: "{}", state: "firing", since_unix_nano: at(Date.now() - 120_000), notification_failed: false }])]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.route("**/api/metrics/names", (route) =>
    route.fulfill({ json: { metrics: [{ name: "e2e.alert.count", kind: "counter", unit: "1", series: 1 }], truncated: false } }),
  );
  let first = true;
  await page.route("**/api/metrics/query", (route) => {
    if (first) {
      first = false;
      return route.fulfill({ status: 500, json: { error: "chart failed" } });
    }
    return route.fulfill({ json: { timestamps_unix_nano: [], groups: [] } });
  });
  await page.route("**/api/metrics/tags", (route) => route.fulfill({ json: { series: 0, tags: [] } }));
  await signIn(page, "/alerts");
  await block(page, "m-count").getByRole("link", { name: /Open in Metrics$/ }).click();
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("paragraph").filter({ hasText: OPENED + "Aggregation Sum." })).toBeVisible();
  await expect(said(page, "Chart")).toHaveText("No data found. " + OPENED + "Aggregation Sum.");
});

test("An Alert row opened in a new tab, or whose context menu opens, ends its range at the open time", async ({ page, browserName }) => {
  const now = Date.now();
  const m = 60_000;
  const pressed = now + 5 * m;
  const released = pressed + 2 * m;
  const menu = now + m;
  const since = String(BigInt(now - 12 * m) * 1000000n);
  const body = serve([monitor("m-tab", metricQuery("e2e.alert.tab"), [{ group: "{}", state: "firing", since_unix_nano: since, notification_failed: false }])]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.clock.setFixedTime(now);
  await signIn(page, "/alerts");
  await expect(page.getByRole("status")).toContainText("Checked at");
  const link = block(page, "m-tab").getByRole("link", { name: /Open in Metrics$/ });
  const hrefTo = async () => new URL(await link.getAttribute("href"), page.url()).searchParams.get("to");

  await page.clock.setFixedTime(menu);
  await link.evaluate((el) => el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true })));
  expect(await hrefTo()).toBe(await localIso(page, menu));

  await link.hover();
  await page.clock.setFixedTime(pressed);
  if (browserName === "firefox") {
    await page.mouse.down({ button: "middle" });
    expect(await hrefTo()).toBe(await localIso(page, pressed));
    await page.mouse.up({ button: "middle" });
  } else {
    await page.mouse.down({ button: "middle" });
    await page.clock.setFixedTime(released);
    const context = page.context();
    const [tab, nav] = await Promise.all([
      context.waitForEvent("page", { timeout: 5000 }),
      context.waitForEvent("request", {
        predicate: (r) => r.isNavigationRequest() && new URL(r.url()).pathname === "/metrics",
        timeout: 5000,
      }),
      page.mouse.up({ button: "middle" }),
    ]);
    expect(new URL(nav.url()).searchParams.get("to")).toBe(await localIso(page, released));
    await expect(page).toHaveURL(/\/alerts$/);
    await tab.close();
  }
});

const hosts = (state, names) =>
  names.map((host, i) => ({
    group: JSON.stringify({ host: { s: host } }),
    state,
    since_unix_nano: String(BigInt(Date.now() - (i + 1) * 60_000) * 1000000n),
    notification_failed: false,
  }));
const h1 = (page, name) => page.getByRole("heading", { level: 1, name, exact: true });
const rowFor = (scope, host) => scope.getByRole("link", { name: new RegExp(`host=${host}\\b`) });
const alertsLoaded = async (page, rows) => {
  await expect(page.getByRole("status")).toContainText("Checked at");
  await expect(page.getByRole("link", { name: /^(FIRING|OK|NO DATA)/ })).toHaveCount(rows);
};

test("Back from an Alert row puts focus back on that row", async ({ page }) => {
  let body = serve([monitor("m-two", metricQuery("e2e.alert.two"), hosts("firing", ["a", "b"]))]);
  let hold = null;
  let arrived = false;
  await page.route("**/api/alerts", async (route) => {
    const from = new URL((await route.request().allHeaders()).referer ?? "http://x/").pathname;
    if (hold && from === "/alerts") {
      arrived = true;
      await hold;
    }
    await route.fulfill({ body, contentType: "application/json" });
  });
  await page.route("**/api/metrics/**", (route) =>
    route.fulfill({ json: { timestamps_unix_nano: [], groups: [], metrics: [], truncated: false, series: 0, tags: [] } }),
  );
  await signIn(page, "/alerts");
  const section = block(page, "m-two");
  await expect(section.getByRole("listitem")).toHaveCount(2);
  const second = rowFor(section, "b");
  const openSecond = async () => {
    await second.focus();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/\/metrics\?/);
    await expect(h1(page, "Metrics")).toBeVisible();
  };

  await openSecond();
  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
  await expect(second).toBeFocused();

  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
  await expect(h1(page, "Metrics")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
  await alertsLoaded(page, 2);
  await expect(page.locator("body")).toBeFocused();

  await openSecond();
  let release;
  hold = new Promise((resolve) => (release = resolve));
  await page.goBack();
  await expect.poll(() => arrived).toBe(true);
  const refresh = page.getByRole("button", { name: /^Refresh/ });
  await refresh.focus();
  await expect(refresh).toBeFocused();
  hold = null;
  release();
  await alertsLoaded(page, 2);
  await expect(refresh).toBeFocused();

  await openSecond();
  body = serve([monitor("m-two", metricQuery("e2e.alert.two"), hosts("firing", ["a"]))]);
  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
  await alertsLoaded(page, 1);
  await expect(page.locator("body")).toBeFocused();
});

test("Back from an OK row reopens the fold and focuses that row", async ({ page }) => {
  const body = serve([monitor("m-logs-ok", { signal: "logs", attributes: {}, by: ["host"], step_secs: 60 }, hosts("ok", ["a", "b"]))]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.route("**/api/logs/**", (route) => route.fulfill({ json: { logs: [], next_cursor: null } }));
  await signIn(page, "/alerts");
  const section = block(page, "m-logs-ok");
  await section.locator("summary").click();
  const second = rowFor(section, "b");
  await second.focus();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/\?/);
  await expect(h1(page, "Logs")).toBeVisible();

  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
  await expect(section.locator("details[open]")).toHaveCount(1);
  await expect(second).toBeFocused();
});

test("Back after a nav link superseded the Alert row leaves focus alone", async ({ page }) => {
  const body = serve([monitor("m-two", metricQuery("e2e.alert.two"), hosts("firing", ["a", "b"]))]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.route("**/api/metrics/**", (route) =>
    route.fulfill({ json: { timestamps_unix_nano: [], groups: [], metrics: [], truncated: false, series: 0, tags: [] } }),
  );
  let hold = null;
  const held = new Set();
  await page.route("**/_app/immutable/**/*.js", async (route) => {
    const gate = hold;
    if (!gate) return route.continue();
    const response = await route.fetch({ timeout: 5000 });
    if ((await response.text()).includes("Show chart")) {
      held.add(route.request().url());
      await gate;
    }
    return route.fulfill({ response });
  });
  await signIn(page, "/alerts");
  await alertsLoaded(page, 2);

  let release;
  hold = new Promise((resolve) => (release = resolve));
  const second = rowFor(block(page, "m-two"), "b");
  await second.focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => held.size).toBe(1);
  await expect(page).toHaveURL(/\/alerts$/);
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
  hold = null;
  release();
  await expect(h1(page, "Metrics")).toBeVisible();
  expect(held.size).toBe(1);
  await expect(page).toHaveURL(/\/metrics$/);

  await page.goBack();
  await expect(page).toHaveURL(/\/alerts$/);
  await alertsLoaded(page, 2);
  await expect(page.locator("body")).toBeFocused();
});

const navLink = (page) => page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: /^Alerts/ });
const badge = (page) => page.locator(".nav-count");

// One Monitor whose Alerts take the given states.
const withStates = (states) =>
  serve([
    monitor(
      "nav-count",
      metricQuery("m.nav"),
      states.map((state, i) => ({
        group: JSON.stringify({ host: { s: `h${i}` } }),
        state,
        since_unix_nano: String(BigInt(Date.now() - 60_000) * 1000000n),
        notification_failed: false,
      })),
    ),
  ]);

test("The Alerts link counts firing and no data Alerts, on each page navigation", async ({ page }) => {
  let body = withStates(["firing", "firing", "no_data", "ok"]);
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await signIn(page, "/");
  await expect(badge(page)).toHaveText("3");
  await expect(navLink(page)).toHaveAccessibleName("Alerts 3 Alerts need attention");

  body = withStates(["firing", "ok"]);
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
  await expect(navLink(page)).toHaveAccessibleName("Alerts 1 Alert needs attention");
  await expect(badge(page)).toHaveText("1");

  body = withStates(["ok"]);
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Traces" }).click();
  await expect(navLink(page)).toHaveAccessibleName("Alerts", { exact: true });
  await expect(badge(page)).toHaveCount(0);
});

test("Searching Logs does not refetch the Alert count", async ({ page }) => {
  await page.route("**/api/alerts", (route) =>
    route.fulfill({ body: withStates(["firing"]), contentType: "application/json" }),
  );
  // Counted when the page calls fetch, so a refetch shows before Playwright reports the request.
  await page.addInitScript(() => {
    const send = window.fetch;
    window.counted = 0;
    window.fetch = function (input) {
      const url = input instanceof Request ? input.url : input;
      if (new URL(url, location.href).pathname === "/api/alerts") window.counted++;
      return send.apply(this, arguments);
    };
  });
  await signIn(page, "/");
  await expect(badge(page)).toHaveText("1");
  const before = await page.evaluate(() => ({ count: window.counted, origin: performance.timeOrigin }));
  expect(before.count).toBeGreaterThanOrEqual(1);
  for (const text of ["first", "second"]) {
    await page.getByLabel("Message contains", { exact: true }).fill(text);
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page).toHaveURL(new RegExp(`text=${text}`));
    // Catches refetches started synchronously or by microtasks after the URL write; one behind a later timer or network reply can escape.
    const after = await page.evaluate(
      () => new Promise((done) => setTimeout(() => done({ count: window.counted, origin: performance.timeOrigin }))),
    );
    expect(after).toEqual(before);
  }
});

const alertsReply = (page) => page.waitForResponse((r) => new URL(r.url()).pathname === "/api/alerts");
const alertsFailure = (page) => page.waitForEvent("requestfailed", (r) => new URL(r.url()).pathname === "/api/alerts");

for (const [label, status, wait] of [
  ["a 500", 500, alertsReply],
  ["a 401", 401, alertsReply],
  ["an aborted request", 0, alertsFailure],
]) {
  test(`The Alerts link drops its count when the next request is ${label}`, async ({ page }) => {
    let answer = (route) => route.fulfill({ body: withStates(["firing"]), contentType: "application/json" });
    await page.route("**/api/alerts", (route) => answer(route));
    await signIn(page, "/");
    await expect(badge(page)).toHaveText("1");

    answer = (route) =>
      status ? route.fulfill({ status, body: JSON.stringify({ error: "no" }), contentType: "application/json" }) : route.abort();
    const done = wait(page);
    await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
    await done;
    await expect(badge(page)).toHaveCount(0);
    await expect(page.getByRole("heading", { level: 1, name: "Metrics" })).toBeVisible();
    await expect(page.getByRole("heading", { name: "Sign in" })).toHaveCount(0);
  });
}

test("The Alerts link keeps its count while the server is busy, then updates it", async ({ page }) => {
  let answer = (route) => route.fulfill({ body: withStates(["firing"]), contentType: "application/json" });
  await page.route("**/api/alerts", (route) => answer(route));
  await signIn(page, "/");
  await expect(badge(page)).toHaveText("1");

  answer = (route) => {
    answer = (retry) => retry.fulfill({ body: withStates(["firing", "firing"]), contentType: "application/json" });
    return route.fulfill({ status: 503, headers: { "retry-after": "1" }, json: { error: "busy" } });
  };
  const busy = alertsReply(page);
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
  expect((await busy).status()).toBe(503);
  await expect(badge(page)).toHaveText("1");
  await expect(badge(page)).toHaveText("2");
});

test("On the Alerts page the count comes from its own request, once per load and Refresh", async ({ page }) => {
  let body = withStates(["firing", "no_data", "ok"]);
  let calls = 0;
  await page.route("**/api/alerts", (route) => {
    calls++;
    return route.fulfill({ body, contentType: "application/json" });
  });
  await signIn(page, "/alerts");
  await expect(badge(page)).toHaveText("2");
  await expect(page.getByRole("status")).toContainText("2 Alerts need attention");
  expect(calls).toBe(1);

  body = withStates(["ok"]);
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("status")).toContainText("No Alert needs attention");
  await expect(badge(page)).toHaveCount(0);
  await expect(navLink(page)).toHaveAccessibleName("Alerts", { exact: true });
  expect(calls).toBe(2);
});

test("The Alerts count fits the 320 px nav on one row", async ({ page }) => {
  await page.route("**/api/alerts", (route) =>
    route.fulfill({ body: withStates(Array(12).fill("firing")), contentType: "application/json" }),
  );
  await page.setViewportSize({ width: 320, height: 640 });
  await signIn(page, "/");
  await expect(badge(page)).toHaveText("12");
  const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
  await expect(links).toHaveCount(5);
  const boxes = await Promise.all((await links.all()).map((link) => link.boundingBox()));
  expect(new Set(boxes.map((box) => box.y)).size).toBe(1);
  for (const link of await links.all()) {
    expect(await link.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test("Alert rows reflow without sideways scroll at 160 px", async ({ page }) => {
  const now = Date.now();
  const nano = (ms) => String(BigInt(now - ms) * 1000000n);
  const m = 60_000;
  const h = 60 * m;
  const d = 24 * h;
  const long = "h".repeat(120);
  const rows = [
    {
      name: "r-firing",
      by: ["host", "region"],
      g: group({ host: { s: "web-1" }, region: { s: "eu" } }),
      state: "firing",
      ms: 3 * h + 5 * m + 10_000,
      failed: true,
      word: "FIRING",
      text: "host=web-1, region=eu",
      compact: "3h 5m",
    },
    {
      name: "r-silent",
      by: ["host"],
      g: group({ host: { s: long } }),
      state: "no_data",
      ms: 12 * m + 5000,
      failed: false,
      word: "NO DATA",
      text: `host=${long}`,
      compact: "12m",
    },
    {
      name: "r-quiet",
      by: [],
      g: "{}",
      state: "ok",
      ms: 4 * d + h,
      failed: false,
      word: "OK",
      text: "All data",
      compact: "4d",
    },
  ];
  const body = serve(
    rows.map((r) =>
      monitor(r.name, metricQuery("m.reflow", r.by), [
        { group: r.g, state: r.state, since_unix_nano: nano(r.ms), notification_failed: r.failed },
      ]),
    ),
  );
  await page.route("**/api/alerts", (route) => route.fulfill({ body, contentType: "application/json" }));
  await page.setViewportSize({ width: 160, height: 800 });
  await page.clock.setFixedTime(now);
  await signIn(page, "/alerts");
  await block(page, "r-quiet").locator("summary").click();
  await expect(page.locator("section.panel li > a")).toHaveCount(3);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
  ).toBeLessThanOrEqual(0);

  for (const r of rows) {
    const link = block(page, r.name).locator("li > a");
    const cells = [link.locator(".state"), link.locator(".group"), link.locator(".for > [aria-hidden]"), link.locator("time")];
    await expect(link.locator(".state")).toHaveText(r.word);
    await expect(link.locator(".group")).toHaveText(r.text);
    await expect(link.locator(".for > [aria-hidden]")).toHaveText(r.compact);
    await expect(link.locator("time")).toHaveText(await localText(page, now - r.ms));
    await expect(link.locator(".note")).toHaveCount(r.failed ? 1 : 0);
    if (r.failed) cells.push(link.locator(".note"));
    for (const cell of cells) await expect(cell).toBeVisible();

    const outside = await link.evaluate((row) => {
      const within = (rect, box) =>
        rect.left >= box.left - 0.5 &&
        rect.right <= box.right + 0.5 &&
        rect.top >= box.top - 0.5 &&
        rect.bottom <= box.bottom + 0.5;
      const box = row.getBoundingClientRect();
      const bad = [];
      for (const sel of [".state", ".group", ".for", ".since", ".target", ".note"]) {
        const cell = row.querySelector(sel);
        if (!cell) continue;
        if (!within(cell.getBoundingClientRect(), box) || cell.scrollWidth > cell.clientWidth) bad.push(sel);
        if (sel === ".target") continue;
        const range = document.createRange();
        range.selectNodeContents(sel === ".for" ? cell.querySelector("[aria-hidden]") : cell);
        if (!within(range.getBoundingClientRect(), box)) bad.push(sel + " text");
      }
      return bad;
    });
    expect(outside).toEqual([]);
  }

  const nav = page.getByRole("navigation", { name: "Pages" });
  await expect(nav.locator(".nav-count")).toHaveText("2");
  const navOutside = await nav.evaluate((el) => {
    const width = document.documentElement.clientWidth;
    return [...el.querySelectorAll("a, .nav-count")]
      .filter((n) => {
        const r = n.getBoundingClientRect();
        return r.left < 0 || r.right > width || n.scrollWidth > n.clientWidth;
      })
      .map((n) => n.textContent);
  });
  expect(navOutside).toEqual([]);
});
