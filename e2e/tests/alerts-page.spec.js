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
  await expect(page.getByRole("link", { name: "Alerts", exact: true })).toHaveAttribute("aria-current", "page");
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
  await expect(open.nth(0).locator(".visually-hidden")).toHaveText("for 12 minutes");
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
