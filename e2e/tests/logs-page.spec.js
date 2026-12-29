import { expect, test } from "@playwright/test";
import { cannedReplies, parkNextText, traceNavigation } from "./park.js";
import { signIn, submitSignIn } from "./sign-in.js";

const isSearch = (request) => request.method() === "POST" && new URL(request.url()).pathname === "/api/logs/search";
const searches = (page) => {
  const posts = [];
  page.on("request", (request) => isSearch(request) && posts.push({ request, at: Date.now() }));
  return posts;
};
const list = (page) => page.getByRole("list", { name: "Logs, newest first" });
const status = (page) => page.getByRole("status");
const search = (page) => page.getByRole("button", { name: "Search", exact: true });
const older = (page) => page.getByRole("button", { name: "Load older logs" });
const field = (page, name) => page.getByLabel(name, { exact: true });
const failed = (page) => page.getByRole("heading", { name: "The search did not work" });
const row = (page) => page.locator(".log-row").first();
const detail = (page) => page.locator("#log-detail");
const longBody = (page) =>
  page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    json.logs[0].body = "x".repeat(10000);
    await route.fulfill({ response, json });
  });
const overflowY = (locator) => locator.evaluate((el) => getComputedStyle(el).overflowY);
const top = async (locator) => (await locator.boundingBox()).y;
const near = (actual, expected, tolerance = 0.5) => expect(Math.abs(actual - expected)).toBeLessThanOrEqual(tolerance);

test("desktop: only the rows, the filters and the detail scroll, and appending keeps the place", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  const items = list(page).getByRole("listitem");
  const scroll = page.locator(".rows-scroll");

  expect(await page.evaluate(() => document.documentElement.scrollHeight <= innerHeight)).toBe(true);
  expect(await overflowY(scroll)).toBe("auto");
  expect(await overflowY(page.locator("aside.filters"))).toBe("auto");
  expect(await overflowY(page.locator("main#content"))).toBe("visible");
  expect(await scroll.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
  expect(await scroll.evaluate((el) => getComputedStyle(el).scrollPaddingTop)).toBe("24px");

  // A row in the middle stays where it is when 50 older logs append below it.
  const probe = items.nth(40);
  await probe.scrollIntoViewIfNeeded();
  const before = await top(probe);
  await older(page).dispatchEvent("click");
  await expect(status(page)).toContainText("Showing 150 logs");
  near(await top(probe), before, 1);

  await search(page).click();
  await expect(status(page)).toContainText("Showing 100 logs");
  await expect(items).toHaveCount(100);
  const toolbar = await top(page.locator(".page-head"));
  const line = await top(status(page));
  await scroll.evaluate((el) => (el.scrollTop = el.scrollHeight));
  expect(await scroll.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  expect(await page.evaluate(() => document.scrollingElement.scrollTop)).toBe(0);
  near(await top(page.locator(".page-head")), toolbar);
  near(await top(page.locator(".page-head")), 12);
  near(await top(status(page)), line);
  near(await top(page.locator(".rows-head")), await top(scroll));
  await expect(older(page)).toBeInViewport({ ratio: 1 });

  const node = await scroll.elementHandle();
  const first = await items.first().elementHandle();
  await older(page).focus();
  await page.keyboard.press("Enter");
  await expect(items).toHaveCount(150);
  expect(await scroll.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  expect(await node.evaluate((el) => el === document.querySelector(".rows-scroll"))).toBe(true);
  expect(await first.evaluate((el) => el.isConnected && el.textContent.includes("order 150 placed"))).toBe(true);
  await expect(page.getByText("No older logs in this range.")).toBeFocused();

  await page.unroute("**/api/logs/search");
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
  await search(page).click();
  await expect(failed(page)).toBeVisible();
  await expect(page.getByText("No older logs in this range.")).toHaveCount(0);
});

test.describe("in a zone with a DST gap", () => {
  test.use({ timezoneId: "Europe/Paris" });

  test("a custom range that starts inside the gap is kept", async ({ page }) => {
    await signIn(page, "/?range=custom&from=2026-03-29T02:30&to=2026-03-30T00:00");
    await expect(field(page, "Time range")).toHaveValue("custom");
    await expect(field(page, "From")).toHaveValue("2026-03-29T02:30");
  });
});

test("a window shorter than the panes minimum scrolls the document as well as the rows", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 300 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  near((await page.locator("form.logs").boundingBox()).height, 320);
  const sizes = await page.evaluate(() => ({
    height: document.documentElement.scrollHeight,
    client: document.documentElement.clientHeight,
  }));
  near(sizes.height, 344, 1);
  expect(sizes.height).toBeGreaterThan(sizes.client);
  const scroll = page.locator(".rows-scroll");
  expect(await scroll.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);

  await page.evaluate(() => (document.scrollingElement.scrollTop = 20));
  expect(await page.evaluate(() => document.scrollingElement.scrollTop)).toBeGreaterThan(0);
  await scroll.evaluate((el) => (el.scrollTop = 50));
  expect(await scroll.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
});

for (const [width, height] of [[390, 844], [320, 640]]) {
  test(`phone ${width} px: the document scrolls and no panel has its own scroll`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await signIn(page, "/?text=order");
    await expect(status(page)).toContainText("Showing 100 logs");
    for (const selector of ["form.logs", "aside.filters", ".rows-panel", ".rows-scroll"]) {
      expect(await overflowY(page.locator(selector)), selector).toBe("visible");
    }
    expect(await page.evaluate(() => document.documentElement.scrollHeight > innerHeight)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    await older(page).scrollIntoViewIfNeeded();
    await expect(older(page)).toBeInViewport();
    expect(await page.evaluate(() => document.scrollingElement.scrollTop)).toBeGreaterThan(0);
  });
}

test("phone filters are a disclosure, closed by default and always open when wide", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  const summary = page.getByText("Filters", { exact: true });
  await expect(summary).toBeVisible();
  await expect(field(page, "Service")).toBeHidden();
  await summary.click();
  await expect(field(page, "Service")).toBeVisible();
  await summary.click();
  await expect(field(page, "Service")).toBeHidden();

  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(summary).toBeHidden();
  await expect(field(page, "Service")).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(summary).toBeVisible();
  await expect(field(page, "Service")).toBeHidden();

  await page.setViewportSize({ width: 320, height: 640 });
  await field(page, "Time range").selectOption("custom");
  await summary.click();
  await page.evaluate(() => (document.documentElement.style.fontSize = "200%"));
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test("an open the reader did not make is not kept as the phone choice", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await expect(field(page, "Service")).toBeHidden();
  // The wide layout's open can reach its toggle event after the viewport is phone again (#486).
  const browserOpens = () =>
    page.locator("aside.filters details").evaluate(
      (details) =>
        new Promise((resolve) => {
          details.addEventListener("toggle", resolve, { once: true });
          details.open = true;
        }),
    );
  await browserOpens();
  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(field(page, "Service")).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(field(page, "Service")).toBeHidden();

  // As after Find in page: one press closes what is shown.
  await browserOpens();
  await expect(field(page, "Service")).toBeVisible();
  await page.getByText("Filters", { exact: true }).press("Enter");
  await expect(field(page, "Service")).toBeHidden();
});

test("a URL filter opens the phone panel and counts it, and a bad attribute opens it again", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, "/?service=checkout&severity=error&attr=ratio%3D1");
  await expect(page.getByText("Filters (3 active)", { exact: true })).toBeVisible();
  await expect(field(page, "Service")).toHaveValue("checkout");
  await expect(field(page, "Service")).toBeVisible();
  await expect(status(page)).toContainText(/Showing|No logs found/);

  const posts = searches(page);
  await field(page, "Attributes").fill("nokey");
  await page.getByText("Filters (3 active)", { exact: true }).click();
  await expect(field(page, "Attributes")).toBeHidden();
  await search(page).click();
  await expect(field(page, "Attributes")).toBeFocused();
  await expect(page.getByText("Error: Line 1 needs the form key=value.")).toBeVisible();
  expect(posts).toHaveLength(0);
});

test("a row opens its detail: focus, headings, size, and the ways to close it", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await expect(detail(page)).toHaveCount(0);
  await expect(row(page)).toHaveAttribute("aria-expanded", "false");

  await row(page).click();
  await expect(row(page)).toHaveAttribute("aria-expanded", "true");
  await expect.poll(() => row(page).evaluate((el) => getComputedStyle(el).backgroundColor)).toBe("rgb(238, 240, 254)");
  await expect(page.locator("#detail-title")).toBeFocused();
  await expect(detail(page).getByRole("heading", { level: 3 })).toHaveText(["Log attributes", "Resource attributes", "Details"]);
  await expect(detail(page).getByText("None", { exact: true })).toHaveCount(1);
  const box = await detail(page).boundingBox();
  const rows = await page.locator(".rows-panel").boundingBox();
  near(box.width, 320);
  expect(box.x).toBeGreaterThanOrEqual(rows.x + rows.width + 8 - 0.5);
  expect(await overflowY(detail(page))).toBe("auto");

  await page.keyboard.press("Escape");
  await expect(detail(page)).toHaveCount(0);
  await expect(row(page)).toBeFocused();
  await expect(row(page)).toHaveAttribute("aria-expanded", "false");

  await page.keyboard.press("Enter");
  await expect(page.locator("#detail-title")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(row(page)).toBeFocused();
  await page.keyboard.press("Space");
  await expect(page.locator("#detail-title")).toBeFocused();
  await detail(page).getByRole("button", { name: "Close" }).click();
  await expect(detail(page)).toHaveCount(0);
  await expect(row(page)).toBeFocused();

  await row(page).click();
  await row(page).click();
  await expect(detail(page)).toHaveCount(0);
  await row(page).click();
  await expect(detail(page)).toBeVisible();
  await search(page).click();
  await expect(detail(page)).toHaveCount(0);
});

test("a reply that replaces the rows closes the detail of a log that is gone", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  await page.route("**/api/logs/search", async (route) => {
    hit();
    await held;
    await route.continue().catch(() => {});
  });
  await search(page).click();
  await requested;
  await row(page).click();
  await expect(detail(page)).toBeVisible();
  release();
  await expect(detail(page)).toHaveCount(0);
  await expect(page.locator(".log-row:focus")).toHaveCount(0);
});

test("only the built-in Trace ID gets an Open trace link", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    json.logs[0].trace_id = "0123456789abcdef0123456789abcdef";
    json.logs[0].attributes["Trace ID"] = "not-a-trace";
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await row(page).click();
  await expect(detail(page).getByText("not-a-trace")).toBeVisible();
  await expect(detail(page).getByRole("link", { name: "Open trace" })).toHaveCount(1);
});

test("between 60 and 80 rem the detail overlays the rows and scrolls on its own", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 800 });
  await longBody(page);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  const before = await page.locator(".rows-panel").boundingBox();
  await row(page).click();
  await expect(detail(page)).toBeVisible();
  const rows = await page.locator(".rows-panel").boundingBox();
  const box = await detail(page).boundingBox();
  near(rows.width, before.width);
  expect(box.x).toBeLessThan(rows.x + rows.width);
  expect(box.x + box.width).toBeGreaterThanOrEqual(rows.x + rows.width - 0.5);
  expect(box.y).toBeLessThan(rows.y + rows.height);
  expect(box.y + box.height).toBeGreaterThan(rows.y);
  expect(await detail(page).evaluate((el) => getComputedStyle(el).position)).toBe("absolute");

  const scroll = page.locator(".rows-scroll");
  await scroll.evaluate((el) => (el.scrollTop = 100));
  const kept = await scroll.evaluate((el) => el.scrollTop);
  expect(kept).toBeGreaterThan(0);
  await detail(page).hover();
  await page.mouse.wheel(0, 300);
  await expect.poll(() => detail(page).evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  expect(await scroll.evaluate((el) => el.scrollTop)).toBe(kept);
});

test("a 10 KB message wraps in the detail without any horizontal scroll", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await longBody(page);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await row(page).click();
  const message = page.locator(".detail-message");
  await expect(message).toBeVisible();
  expect(await message.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect(await detail(page).evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect((await message.boundingBox()).height).toBeGreaterThan(200);
});

test("the detail slides in, and does not under reduced motion", async ({ page }) => {
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await row(page).click();
  expect(await detail(page).evaluate((el) => getComputedStyle(el).animationName)).not.toBe("none");
  await page.emulateMedia({ reducedMotion: "reduce" });
  expect(await detail(page).evaluate((el) => getComputedStyle(el).animationName)).toBe("none");
});

for (const [width, height] of [[390, 844], [320, 640]]) {
  test(`phone ${width} px: the detail is part of the page and its long text wraps`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await longBody(page);
    await signIn(page, "/?text=order");
    await expect(status(page)).toContainText("Showing 100 logs");
    await row(page).click();
    await expect(detail(page)).toBeVisible();
    expect(await overflowY(detail(page))).toBe("visible");
    expect(await detail(page).locator(".detail-message").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    await page.evaluate(() => document.querySelector("#detail-title").scrollIntoView());
    await expect(page.locator("#detail-title")).toBeInViewport();
  });
}

test("rows are 24 px with aligned columns, a visible FATAL badge and a 200 px filter panel", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    if (!response.ok()) return route.fulfill({ response });
    const json = await response.json();
    json.logs[0].severity_number = 21;
    json.logs[0].severity_text = "FATAL";
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  const labels = page.locator(".rows-head .label");
  const message = (await labels.nth(3).boundingBox()).x;
  const service = (await labels.nth(2).boundingBox()).x;
  for (const i of [0, 1, 2]) {
    const row = page.locator(".log-row").nth(i);
    near((await row.boundingBox()).height, 24);
    near((await row.locator(".msg").boundingBox()).x, message);
    const cells = await Promise.all(["time", ".sev", ".svc", ".msg"].map((selector) => row.locator(selector).boundingBox()));
    for (const cell of cells) near(cell.y + cell.height / 2, cells[0].y + cells[0].height / 2, 3);
  }
  const badge = page.locator(".log-row").first().locator(".sev-fatal > span");
  await expect(badge).toHaveText("FATAL");
  const box = await badge.boundingBox();
  expect(box.x + box.width).toBeLessThanOrEqual(service);
  near((await page.locator("aside.filters").boundingBox()).width, 200);
});

test("the custom range fields share the toolbar row with Time range, and the error sits below", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/");
  await expect(status(page)).toContainText("Showing 100 logs");
  await field(page, "Time range").selectOption("custom");
  await field(page, "From").fill("2026-01-02T10:00:00");
  await field(page, "To").fill("2026-01-02T10:00:00");
  await search(page).click();
  const error = page.getByText("Error: To must be after From.");
  await expect(error).toBeVisible();

  const ys = await Promise.all([field(page, "Time range"), field(page, "From"), field(page, "To")].map(top));
  for (const y of ys) near(y, ys[0], 1);
  const row = await search(page).boundingBox();
  expect(await top(error)).toBeGreaterThanOrEqual(row.y + row.height);

  const content = await page.locator(".page-head").evaluate((el) => {
    const style = getComputedStyle(el);
    return el.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  });
  const controls = await Promise.all([field(page, "Time range"), field(page, "From"), field(page, "To")].map((c) => c.boundingBox()));
  const bottom = Math.max(...controls.map((box) => box.y + box.height));
  for (const note of [page.getByText("In your local time zone,"), error]) {
    const box = await note.boundingBox();
    near(box.width, content, 1);
    expect(box.y).toBeGreaterThanOrEqual(bottom);
  }
});

test("a bad field sends nothing, names the first bad field and keeps the form", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/");
  await expect(status(page)).toContainText("Showing 100 logs");
  const posts = searches(page);

  await field(page, "Time range").selectOption("custom");
  await expect(field(page, "From")).not.toHaveValue("");
  await field(page, "From").fill("2026-01-02T10:00:00");
  await field(page, "To").fill("2026-01-02T10:00:00");
  await field(page, "Attributes").fill("nokey");
  await search(page).click();
  await expect(field(page, "To")).toBeFocused();
  await expect(page.getByText("Error: To must be after From.")).toBeVisible();
  await expect(page.getByText("Error: Line 1 needs the form key=value.")).toBeVisible();

  await field(page, "Attributes").fill("");
  await field(page, "To").fill("2026-02-10T10:00:00");
  await search(page).click();
  await expect(page.getByText("Error: The range can be at most 31 days.")).toBeVisible();

  await field(page, "From").fill("");
  await search(page).click();
  await expect(field(page, "From")).toBeFocused();
  await expect(page.getByText("Error: Enter a date and time.")).toBeVisible();
  expect(posts).toHaveLength(0);

  // Whole minutes, as a datetime-local field drops ":00" seconds from its value.
  const [from, to] = await page.evaluate(() => {
    const text = (date) => new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    const now = new Date();
    return [text(new Date(now - 3600e3)), text(now)];
  });
  await field(page, "From").fill(from);
  await field(page, "To").fill(to);
  await search(page).click();
  await expect(status(page)).toContainText(/Showing|No logs found/);
  const params = new URL(page.url()).searchParams;
  expect([params.get("range"), params.get("from"), params.get("to")]).toEqual(["custom", from, to]);
  await page.reload();
  await expect(field(page, "Time range")).toHaveValue("custom");
  await expect(field(page, "From")).toHaveValue(from);
  await expect(field(page, "To")).toHaveValue(to);

  await page.goto("/?range=bogus&severity=loud&from=zzz");
  await expect(field(page, "Time range")).toHaveValue("1h");
  await expect(level(page, "any")).toBeChecked();
  await page.goto("/?range=custom&from=nope&to=nope");
  await expect(field(page, "Time range")).toHaveValue("1h");
  await expect(field(page, "From")).toHaveCount(0);
  await page.goto("/?range=custom&from=2026-02-30T00:00&to=2026-03-05T00:00");
  await expect(field(page, "Time range")).toHaveValue("1h");
  await expect(field(page, "From")).toHaveCount(0);
  await page.goto("/?range=custom&from=0000-01-01T00:00&to=0000-01-02T00:00");
  await expect(field(page, "Time range")).toHaveValue("1h");
  await expect(field(page, "From")).toHaveCount(0);
});

test("Load older sends the accepted query, not what was typed since", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  const first = posts[0].request.postDataJSON();
  await field(page, "Message contains").fill("zzz");
  await older(page).click();
  await expect(status(page)).toContainText("Showing 150 logs");
  const { cursor, ...rest } = posts[1].request.postDataJSON();
  expect(typeof cursor).toBe("string");
  expect(rest).toEqual(first);
});

test("the URL follows the last search, and the Logs link and Back read it", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await page.waitForLoadState("networkidle");
  expect(posts).toHaveLength(1);

  const entries = await page.evaluate(() => history.length);
  await field(page, "Message contains").fill("card expired");
  await search(page).click();
  await expect(status(page)).toContainText("Showing 2 logs");
  expect(new URL(page.url()).searchParams.get("text")).toBe("card expired");
  expect(await page.evaluate(() => history.length)).toBe(entries);

  const link = page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Logs", exact: true });
  await link.click();
  await expect(field(page, "Message contains")).toHaveValue("");
  await expect(status(page)).toContainText("Showing 100 logs");
  expect(posts.at(-1).request.postDataJSON().text).toBeUndefined();

  await page.goBack();
  await expect(field(page, "Message contains")).toHaveValue("card expired");
  await expect(status(page)).toContainText("Showing 2 logs");
  expect(posts.at(-1).request.postDataJSON().text).toBe("card expired");
});

test("the Logs link from a bare URL resets a form that was never searched", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }), { times: 1 });
  await signIn(page, "/");
  await expect(failed(page)).toBeVisible();
  expect(new URL(page.url()).search).toBe("");
  await field(page, "Message contains").fill("draft");

  await page
    .getByRole("navigation", { name: "Pages" })
    .getByRole("link", { name: "Logs", exact: true })
    .click();
  await expect(field(page, "Message contains")).toHaveValue("");
  await expect(status(page)).toContainText("Showing 100 logs");
  expect(posts).toHaveLength(2);
  expect(posts[1].request.postDataJSON().text).toBeUndefined();
});

test("a search that ends the session resumes with the form after sign-in", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 401 }), { times: 1 });
  await field(page, "Message contains").fill("card expired");
  await search(page).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  expect(new URL(page.url()).searchParams.get("text")).toBe("order");

  const resumed = page.waitForRequest(isSearch);
  await submitSignIn(page);
  expect((await resumed).postDataJSON().text).toBe("card expired");
  await expect(status(page)).toContainText("Showing 2 logs");
  await expect(field(page, "Message contains")).toHaveValue("card expired");
  expect(posts).toHaveLength(3);
});

test("a pending search that is left by signing out is not replayed after the next sign-in", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  let release;
  const held = new Promise((done) => (release = done));
  let hit;
  const requested = new Promise((done) => (hit = done));
  await page.route("**/api/logs/search", async (route) => {
    hit();
    await held;
    await route.fulfill({ status: 401 }).catch(() => {});
  });
  await field(page, "Message contains").fill("abandoned");
  await search(page).click();
  await requested;
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByText("You are signed out.")).toBeVisible();
  release();
  await page.unroute("**/api/logs/search");

  const next = page.waitForRequest(isSearch);
  await submitSignIn(page);
  expect((await next).postDataJSON().text).toBe("order");
  await expect(field(page, "Message contains")).toHaveValue("order");
  expect(posts.filter((post) => post.request.postDataJSON().text === "abandoned")).toHaveLength(1);
});

test("a busy server is retried once, after its Retry-After wait", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  let calls = 0;
  await page.route("**/api/logs/search", (route) =>
    calls++ === 0
      ? route.fulfill({ status: 503, headers: { "retry-after": "2" }, json: { error: "search timed out" } })
      : route.continue(),
  );
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  expect(posts).toHaveLength(2);
  expect(posts[1].request.postData()).toBe(posts[0].request.postData());
  expect(posts[1].at - posts[0].at).toBeGreaterThanOrEqual(1900);
  await expect(failed(page)).toHaveCount(0);
});

test("a server that stays busy gets one retry and then an error with its sentence", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const posts = searches(page);
  await page.route("**/api/logs/search", (route) =>
    route.fulfill({ status: 503, headers: { "retry-after": "1" }, json: { error: "search timed out" } }),
  );
  await signIn(page, "/?text=order");
  await expect(failed(page)).toBeFocused();
  await expect(page.getByText("The search took too long. Try a shorter time range or add a filter.")).toBeVisible();
  await page.waitForLoadState("networkidle");
  expect(posts).toHaveLength(2);
});

test("a 500 whose JSON body is null shows the server-error sentence", async ({ page }) => {
  await page.route("**/api/logs/search", (route) =>
    route.fulfill({ status: 500, contentType: "application/json", body: "null" }),
  );
  await signIn(page, "/?text=order");
  await expect(failed(page)).toBeVisible();
  await expect(page.getByText("The server could not run the search. Check the tinyobserve logs, then try again.")).toBeVisible();
});

test("a failed search clears the list, says why and recovers on Try again", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");

  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
  await search(page).click();
  await expect(failed(page)).toBeFocused();
  await expect(page.getByText("The server could not run the search. Check the tinyobserve logs, then try again.")).toBeVisible();
  await expect(status(page)).toHaveText("The search did not work.");
  await expect(list(page)).toHaveCount(0);

  await page.unroute("**/api/logs/search");
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 400, json: { error: "bad cursor" } }));
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("The server refused the search: bad cursor.")).toBeVisible();

  await page.unroute("**/api/logs/search");
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(status(page)).toContainText("Showing 100 logs");
  await expect(failed(page)).toHaveCount(0);
});

test("a failed Load older keeps the rows and focuses Try again, which recovers", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
  await older(page).click();
  const retry = page.getByRole("button", { name: "Try again" });
  await expect(retry).toBeFocused();
  await expect(failed(page)).toBeVisible();
  await expect(list(page).getByRole("listitem")).toHaveCount(100);

  await page.unroute("**/api/logs/search");
  await retry.click();
  await expect(status(page)).toContainText("Showing 150 logs");
  await expect(list(page).getByRole("listitem")).toHaveCount(150);
});

test("an empty result explains itself without a list", async ({ page }) => {
  await signIn(page, "/?service=e2e-no-such-service");
  await expect(page.getByRole("heading", { name: "No logs found" })).toBeVisible();
  await expect(page.getByText(/^Nothing matches these filters between .* Try a wider time range or remove a filter\.$/)).toBeVisible();
  await expect(status(page)).toHaveText("No logs found.");
  await expect(list(page)).toHaveCount(0);
  await expect(older(page)).toHaveCount(0);
});

test("a page with no matches but more to read says so and loads the next stretch", async ({ page }) => {
  let calls = 0;
  await page.route("**/api/logs/search", async (route) => {
    if (calls++ > 0) return route.continue();
    const response = await route.fetch();
    const json = await response.json();
    json.logs = [];
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await expect(status(page)).toHaveText("No more matches in this stretch. Older logs may still match.");
  await expect(page.getByRole("heading", { name: "No logs found" })).toHaveCount(0);
  await older(page).click();
  await expect(status(page)).toContainText("Showing 50 logs");
});

test("a stretch that ends the logs shows the end note and keeps the focus", async ({ page }) => {
  let calls = 0;
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    json.logs = [];
    if (calls++ > 0) json.next_cursor = null;
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await expect(status(page)).toHaveText("No more matches in this stretch. Older logs may still match.");
  await older(page).focus();
  await page.keyboard.press("Enter");
  await expect(status(page)).toHaveText("No logs found.");
  await expect(page.getByText("No older logs in this range.")).toBeFocused();
});

for (const again of [false, true]) {
  test(`a search that lands while another page loads does not cancel the navigation${again ? ", even a new one" : ""}`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await signIn(page, "/?text=order");
    await expect(status(page)).toContainText("Showing 100 logs");
    const posts = searches(page);
    let release;
    const held = new Promise((done) => (release = done));
    let hit;
    const requested = new Promise((done) => (hit = done));
    let reached;
    const gated = new Promise((done) => (reached = done));
    let open;
    const slow = new Promise((done) => (open = done));
    let calls = 0;
    await page.route("**/api/logs/search", async (route) => {
      if (calls++ > 0) return route.continue();
      hit();
      await held;
      await route.continue().catch(() => {});
    });
    // The Metrics code stays unloaded until the searches have settled.
    await page.route("**/_app/immutable/nodes/*.js", async (route) => {
      reached();
      await slow;
      await route.continue().catch(() => {});
    });
    const aborted = again
      ? null
      : page.waitForEvent("requestfailed", { predicate: isSearch, timeout: 5000 });
    await field(page, "Message contains").fill("card expired");
    await search(page).click();
    await requested;
    try {
      await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics", exact: true }).click({ noWaitAfter: true });
      await gated;
      if (again) {
        await search(page).click();
        await expect.poll(() => posts.length).toBe(2);
        await expect(status(page)).toContainText("Showing");
      }
      release();
      if (aborted) await aborted;
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    } finally {
      open();
    }
    await expect(page.getByRole("heading", { name: "Metrics", level: 1 })).toBeVisible();
    await expect(page).toHaveURL(/\/metrics\?range=1h$/);
  });
}

test("the time range carries into the other pages' links", async ({ page }) => {
  await signIn(page, "/");
  const link = (name) => page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name, exact: true });
  const hrefs = () => Promise.all(["Logs", "Metrics", "Traces", "Dashboards"].map((name) => link(name).getAttribute("href")));

  await field(page, "Time range").selectOption("6h");
  await expect(link("Metrics")).toHaveAttribute("href", "/metrics?range=6h");
  expect(await hrefs()).toEqual(["/", "/metrics?range=6h", "/traces?range=6h", "/dashboards"]);

  await field(page, "Time range").selectOption("custom");
  await field(page, "From").fill("2026-01-02T10:00:00");
  await field(page, "To").fill("2026-01-02T11:00:00");
  const query = "range=custom&from=2026-01-02T10%3A00&to=2026-01-02T11%3A00";
  await expect(link("Metrics")).toHaveAttribute("href", `/metrics?${query}`);
  expect(await hrefs()).toEqual(["/", `/metrics?${query}`, `/traces?${query}`, "/dashboards"]);
});

test("5,000 rows stop the paging with a note", async ({ page }) => {
  await page.route("**/api/logs/search", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    json.logs = Array.from({ length: 5000 }, (_, i) => structuredClone(json.logs[i % json.logs.length]));
    await route.fulfill({ response, json });
  });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 5000 logs");
  await expect(page.getByText("5,000 logs loaded. Narrow the time range or filters to see older ones.")).toBeVisible();
  await expect(older(page)).toHaveCount(0);
});

const E1 = "/?text=card expired";
const pages = (page, name) => page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name, exact: true });
const frames = (page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
const waitFor = (page, fn) => page.waitForFunction(fn, undefined, { timeout: 5000, polling: 50 });
const release = (page) => page.evaluate(() => window.release()).catch(() => {});
const writes = (order, text) => order.filter((entry) => entry.startsWith("replace:") && entry.includes(text));
const traced = (page) => page.evaluate(() => window.order);
const mark = (page, hook) =>
  page.evaluate((hook) => {
    window.order = [];
    window[hook] = window.release;
  }, hook);

async function parkSearch(page, text) {
  await page.evaluate(() => window.arm());
  await field(page, "Message contains").fill(text);
  await search(page).click();
  await waitFor(page, () => window.parked.length === 1);
}

async function openE1(page, parked = "/api/logs/search") {
  await traceNavigation(page);
  await parkNextText(page, parked);
  await signIn(page, E1);
  await expect(status(page)).toContainText("Showing 2 logs");
  await page.waitForLoadState("networkidle");
  return page.url();
}

async function backFromStaleSearch(page, { identical }) {
  let hold = false;
  let open;
  const gate = new Promise((go) => (open = go));
  await page.route("**/api/logs/search", async (route) => {
    if (hold && route.request().postDataJSON().text === "card expired") await gate;
    await route.continue().catch(() => {});
  });
  const e1 = await openE1(page);
  try {
    await pages(page, "Logs").click();
    await expect(status(page)).toContainText("Showing 100 logs");
    if (identical) {
      await field(page, "Message contains").fill("card expired");
      await search(page).click();
      await expect(status(page)).toContainText("Showing 2 logs");
      await page.waitForLoadState("networkidle");
      expect(page.url()).toBe(e1);
    }
    await parkSearch(page, "payment declined");
    hold = !identical;
    await mark(page, "onPop");
    await page.goBack();
    await waitFor(page, () => window.order.includes("kit-state"));
    await page.evaluate(() => Promise.allSettled(window.parked));
    await frames(page);
    const order = await traced(page);
    expect(writes(order, "payment"), `order ${JSON.stringify(order)}`).toEqual([]);
    expect(order.some((entry) => entry.startsWith("status:Showing 6 logs"))).toBe(false);
    expect(order).toContain("kit-state");
    if (identical) expect(page.url()).toBe(e1);
    else {
      open();
      await expect(status(page)).toContainText("Showing 2 logs");
    }
  } finally {
    open();
    await release(page);
  }
}

test("a search reply that lands as Back starts does not cancel it or show", async ({ page }) => {
  await backFromStaleSearch(page, { identical: false });
});

test("a search reply that lands as Back starts to an identical URL does not overwrite it", async ({ page }) => {
  await backFromStaleSearch(page, { identical: true });
});

test("a search reply that lands while a Logs link waits to start changes nothing", async ({ page }) => {
  const e1 = await openE1(page);
  try {
    await parkSearch(page, "payment declined");
    await mark(page, "onClick");
    await pages(page, "Logs").click();
    await waitFor(page, () => window.order.includes("push:"));
    await frames(page);
    const order = await traced(page);
    expect(writes(order, "payment"), `order ${JSON.stringify(order)}`).toEqual([]);
    expect(order.some((entry) => entry.startsWith("status:Showing 6 logs"))).toBe(false);
    await expect(status(page)).toContainText("Showing 100 logs");
    await page.goBack();
    await frames(page);
    expect(page.url()).toBe(e1);
  } finally {
    await release(page);
  }
});

test("a Load older reply that lands while a Logs link waits to start adds no rows", async ({ page }) => {
  await traceNavigation(page);
  await parkNextText(page, "/api/logs/search");
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  try {
    await page.evaluate(() => window.arm());
    await older(page).dispatchEvent("click");
    await waitFor(page, () => window.parked.length === 1);
    await mark(page, "onClick");
    await pages(page, "Logs").click();
    await waitFor(page, () => window.order.includes("push:"));
    await frames(page);
    const order = await traced(page);
    expect(order.some((entry) => entry.startsWith("status:Showing 150 logs")), `order ${JSON.stringify(order)}`).toBe(false);
  } finally {
    await release(page);
  }
});

test("a chart reply that lands as Back to Logs starts does not overwrite the Logs entry", async ({ page }) => {
  const e1 = await openE1(page, "/api/metrics/query");
  try {
    const entries = await page.evaluate(() => history.length);
    await pages(page, "Metrics").click();
    await expect(page.getByRole("heading", { level: 1, name: "Metrics", exact: true })).toBeVisible();
    await field(page, "Metric").fill("queue.depth");
    await page.getByRole("button", { name: "Show chart" }).click();
    await expect(status(page).first()).toContainText("1 line");
    expect(await page.evaluate(() => history.length)).toBe(entries + 1);
    await page.evaluate(() => window.arm());
    await field(page, "Group by").fill("http.route");
    await page.getByRole("button", { name: "Show chart" }).click();
    await waitFor(page, () => window.parked.length === 1);
    await mark(page, "onPop");
    await page.goBack();
    await waitFor(page, () => window.order.includes("kit-state"));
    await page.evaluate(() => Promise.allSettled(window.parked));
    await frames(page);
    const order = await traced(page);
    expect(writes(order, "http.route"), `order ${JSON.stringify(order)}`).toEqual([]);
    await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible();
    expect(page.url()).toBe(e1);
  } finally {
    await release(page);
  }
});

test("the Logs link to the URL already shown reloads, even when its reply lands before the navigation ends", async ({ page }) => {
  await traceNavigation(page);
  await cannedReplies(page);
  await parkNextText(page, "/api/logs/search");
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }), { times: 1 });
  await signIn(page, "/");
  await expect(failed(page)).toBeVisible();
  const before = await page.evaluate(() => [history.length, history.state["sveltekit:metadata"].historyIndex]);
  try {
    await parkSearch(page, "payment declined");
    await mark(page, "onClick");
    await page.evaluate(() => (window.canned["/api/logs/search"] = JSON.stringify({ logs: [], next_cursor: null })));
    await pages(page, "Logs").click();
    await expect(status(page)).toContainText("No logs found.");
    const order = await traced(page);
    expect(order.some((entry) => entry.startsWith("status:Showing 6 logs")), `order ${JSON.stringify(order)}`).toBe(false);
    expect(writes(order, "payment")).toEqual([]);
    expect(await page.evaluate(() => [history.length, history.state["sveltekit:metadata"].historyIndex])).toEqual(before);
  } finally {
    await release(page);
  }
});

test("a search that starts while a Logs link waits to start is dropped", async ({ page }) => {
  const start = Date.now();
  await page.clock.install({ time: start });
  await page.clock.pauseAt(start + 1000);
  await traceNavigation(page);
  await page.addInitScript(() => {
    const send = window.fetch;
    const held = (window.held = []);
    window.fetch = function (input) {
      const reply = send.apply(this, arguments);
      if (!window.hold || !String(input).endsWith("/api/logs/search")) return reply;
      return reply.then((response) => new Promise((go) => held.push(() => go(response))));
    };
  });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  try {
    await page.evaluate(() => (window.order = []));
    await pages(page, "Logs").click();
    await page.evaluate(() => (window.hold = true));
    await field(page, "Message contains").fill("payment declined");
    await search(page).click();
    await waitFor(page, () => window.held.length === 1);
    await page.evaluate(() => window.held.forEach((go) => go()));
    await expect(search(page)).not.toHaveAttribute("aria-busy", "true", { timeout: 5000 });
    const order = await traced(page);
    expect(order.some((entry) => entry.startsWith("status:Showing 6 logs")), `order ${JSON.stringify(order)}`).toBe(false);
    await page.evaluate(() => (window.hold = false));
    await page.clock.runFor(100);
    await expect(status(page)).toContainText("Showing 100 logs");
  } finally {
    await page.evaluate(() => window.held.forEach((go) => go())).catch(() => {});
  }
});

test("a fresh search after Back from Traces updates the URL", async ({ page }) => {
  const start = Date.now();
  await page.clock.install({ time: start });
  await page.clock.pauseAt(start + 1000);
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await pages(page, "Traces").click();
  await page.clock.runFor(100);
  await expect(page.getByRole("heading", { level: 1, name: "Traces", exact: true })).toBeVisible();
  await page.goBack();
  await expect(status(page)).toContainText("Showing 100 logs");
  await field(page, "Message contains").fill("card expired");
  await search(page).click();
  await expect.poll(() => new URL(page.url()).searchParams.get("text"), { timeout: 5000 }).toBe("card expired");
});

test("a Logs link aborts the pending search before it commits", async ({ page }) => {
  await page.addInitScript(() => {
    const send = window.fetch;
    const push = history.pushState;
    let held;
    window.pushed = [];
    window.fetch = function (input, init) {
      if (String(input).endsWith("/api/logs/search") && typeof init?.body === "string" && init.body.includes("payment declined")) held = init.signal;
      return send.apply(this, arguments);
    };
    history.pushState = function (state, title, url) {
      if (url !== undefined && new URL(String(url), location.href).search === "") window.pushed.push(held.aborted);
      return push.apply(this, arguments);
    };
  });
  await openE1(page);
  try {
    await parkSearch(page, "payment declined");
    await pages(page, "Logs").click();
    await waitFor(page, () => window.pushed.length === 1);
    expect(await page.evaluate(() => window.pushed)).toEqual([true]);
    await release(page);
    await expect(status(page)).toContainText("Showing 100 logs");
  } finally {
    await release(page);
  }
});

test("Back to the URL already shown aborts and reloads a search that was in flight", async ({ page }) => {
  let open;
  const gate = new Promise((go) => (open = go));
  await page.route("**/api/logs/search", async (route) => {
    if (route.request().postDataJSON().text === "payment declined") await gate;
    await route.continue().catch(() => {});
  });
  const e1 = await openE1(page);
  try {
    await pages(page, "Logs").click();
    await expect(status(page)).toContainText("Showing 100 logs");
    await field(page, "Message contains").fill("card expired");
    await search(page).click();
    await expect(status(page)).toContainText("Showing 2 logs");
    await page.waitForLoadState("networkidle");
    expect(page.url()).toBe(e1);
    await field(page, "Message contains").fill("payment declined");
    const stale = page.waitForRequest((request) => isSearch(request) && request.postDataJSON().text === "payment declined", { timeout: 5000 });
    await search(page).click();
    await stale;
    const reload = page.waitForRequest((request) => isSearch(request) && request.postDataJSON().text === "card expired", { timeout: 5000 });
    await mark(page, "onPop");
    await page.goBack();
    await reload;
    await expect(status(page)).toContainText("Showing 2 logs");
    open();
    await frames(page);
    const order = await traced(page);
    expect(order.some((entry) => entry.startsWith("status:Showing 6 logs")), `order ${JSON.stringify(order)}`).toBe(false);
    expect(page.url()).toBe(e1);
  } finally {
    open();
  }
});

test("a search reply read after its request was aborted changes nothing", async ({ page }) => {
  await page.addInitScript(() => {
    const controllers = new Map();
    const Controller = AbortController;
    window.AbortController = class extends Controller {
      constructor() {
        super();
        controllers.set(this.signal, this);
      }
    };
    const send = window.fetch;
    const read = Response.prototype.text;
    let signal;
    let reply;
    window.fired = false;
    window.fetch = function (input, init) {
      const sent = send.apply(this, arguments);
      if (!String(input).endsWith("/api/logs/search") || !window.armText || typeof init?.body !== "string" || !init.body.includes(window.armText)) return sent;
      signal = init.signal;
      return sent.then((response) => (reply = response));
    };
    // Aborts two microtasks after the body is read: after request() last checked, before the page resumes.
    Response.prototype.text = function () {
      const body = read.call(this);
      if (this !== reply) return body;
      return body.then((value) => {
        queueMicrotask(() =>
          queueMicrotask(() => {
            window.fired = true;
            controllers.get(signal).abort();
          }),
        );
        return value;
      });
    };
  });
  await traceNavigation(page);
  await signIn(page, E1);
  await expect(status(page)).toContainText("Showing 2 logs");
  await page.waitForLoadState("networkidle");
  const url = page.url();
  const rows = await page.locator(".log-row").count();
  const seen = (await traced(page)).length;
  await page.evaluate(() => (window.armText = "payment declined"));
  await field(page, "Message contains").fill("payment declined");
  await search(page).click();
  await waitFor(page, () => window.fired);
  await frames(page);
  const order = (await traced(page)).slice(seen);
  expect(order.filter((entry) => entry.startsWith("status:")), `order ${JSON.stringify(order)}`).toEqual(["status:Searching…"]);
  expect(writes(order, "payment")).toEqual([]);
  expect(await page.locator(".log-row").count()).toBe(rows);
  expect(page.url()).toBe(url);
});

const LEVELS = ["trace", "debug", "info", "warn", "error", "fatal"];
const WORDS = ["any", ...LEVELS];
const isCounts = (request) => request.method() === "POST" && new URL(request.url()).pathname === "/api/logs/counts";
const levels = (page) => page.getByRole("group", { name: "Min. severity" });
const level = (page, word) => levels(page).getByRole("radio", { name: new RegExp(`^${word}\\b`, "i") });
const named = (word, count) => new RegExp(`^${word === "any" ? "Any" : word}${count === "" ? "" : ` ${count}`}$`);
const hasCount = (page, word, count) => expect(level(page, word), word).toHaveAccessibleName(named(word, count));
const localIso = (ms) => new Date(ms - new Date(ms).getTimezoneOffset() * 60000).toISOString().slice(0, 16);
const absolute = () => {
  const now = Date.now();
  return `range=custom&from=${encodeURIComponent(localIso(now - 3 * 3600e3))}&to=${encodeURIComponent(localIso(now + 3600e3))}`;
};
const number = async (locator) => Number((await locator.ariaSnapshot()).match(/"\S+ ([\d,]+)"/)[1].replace(/,/g, ""));

async function oracle(page, body, overrides) {
  const { limit, cursor, min_severity, ...rest } = body;
  const base = { ...rest, ...overrides };
  let total = 0;
  let next;
  do {
    const res = await page.request.post("/api/logs/search", {
      headers: { authorization: "Bearer e2e-api-token" },
      data: { ...base, limit: 1000, ...(next && { cursor: next }) },
    });
    expect(res.status()).toBe(200);
    const json = await res.json();
    total += json.logs.length;
    next = json.next_cursor;
  } while (next);
  return total;
}

test("the severity rows show the counts the search finds, whatever minimum is chosen", async ({ page }) => {
  const sent = page.waitForRequest(isSearch);
  const counted = page.waitForRequest(isCounts);
  await signIn(page, `/?${absolute()}&severity=error&attr=deployment.environment%3Dproduction`);
  const body = (await counted).postDataJSON();
  expect(body).toEqual((await sent).postDataJSON());
  expect(body.min_severity).toBe("error");
  await expect(levels(page).getByRole("radio")).toHaveCount(7);
  await expect(level(page, "error")).toBeChecked();
  await hasCount(page, "any", "\\d.*");

  const totals = {};
  for (const word of WORDS) {
    totals[word] = await oracle(page, body, word === "any" ? {} : { min_severity: word });
    await hasCount(page, word, totals[word].toLocaleString("en-US"));
  }
  expect(totals.error).toBeGreaterThan(0);
  expect(totals.any).toBeGreaterThan(totals.error);
});

test("choosing a severity row searches once with it and keeps the focus on the radio", async ({ page }) => {
  await signIn(page, `/?${absolute()}`);
  await hasCount(page, "warn", "\\d.*");
  const expected = await number(level(page, "warn"));
  expect(expected).toBeGreaterThan(0);
  expect(expected).toBeLessThan(100);
  await page.waitForLoadState("networkidle");

  const posts = searches(page);
  await level(page, "warn").click();
  await expect(status(page)).toContainText(`Showing ${expected} ${expected === 1 ? "log" : "logs"}`);
  await expect.poll(() => new URL(page.url()).searchParams.get("severity")).toBe("warn");
  await expect(list(page).getByRole("listitem")).toHaveCount(expected);
  await expect(level(page, "warn")).toBeFocused();
  await hasCount(page, "warn", String(expected));
  expect(posts.map(({ request }) => request.postDataJSON().min_severity)).toEqual(["warn"]);
});

test("the counts still fill after the search answers with an error", async ({ page }) => {
  await page.route("**/api/logs/search", (route) => route.fulfill({ status: 503, headers: { "retry-after": "1" }, json: { error: "search timed out" } }));
  await signIn(page, `/?${absolute()}`);
  await expect(failed(page)).toBeVisible();
  await hasCount(page, "any", "\\d.*");
});

test("partial counts show as minimums and the hint describes the group", async ({ page }) => {
  const reply = { total: 1234, severity: Object.fromEntries(LEVELS.map((word) => [word, 1234])), services: { total: 1234, top: [], more: false }, histogram: { total: 1234, errors: 12, steps: [] }, partial: true };
  reply.severity.fatal = 0;
  await page.route("**/api/logs/counts", (route) => route.fulfill({ json: reply }));
  await signIn(page, `/?${absolute()}`);
  for (const word of WORDS) await hasCount(page, word, "≥ \\d.*");
  await hasCount(page, "any", "≥ 1,234");
  await hasCount(page, "fatal", "≥ 0");
  await expect(levels(page)).toHaveAccessibleDescription("Counts stop after 50,000 logs or 32 MiB read, so they are minimums.");
});

test("a failed counts request leaves the rows and the filter working", async ({ page }) => {
  const unavailable = "Counts are not available. The filter still works.";
  const settled = async () => {
    await expect(status(page)).toContainText("Showing");
    await expect(levels(page)).toHaveAccessibleDescription(unavailable);
    for (const word of WORDS) await hasCount(page, word, "");
    await expect(failed(page)).toHaveCount(0);
  };
  await page.route("**/api/logs/counts", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
  await signIn(page, `/?${absolute()}`);
  await settled();

  const next = page.waitForRequest((request) => isSearch(request) && request.postDataJSON().min_severity === "error");
  await level(page, "error").click();
  await next;
  await settled();

  await page.unroute("**/api/logs/counts");
  await search(page).click();
  await hasCount(page, "any", "\\d.*");
  await expect(levels(page)).toHaveAccessibleDescription("");

  await page.route("**/api/logs/counts", (route) => route.abort());
  await search(page).click();
  await settled();
});

const services = (page) => page.getByRole("group", { name: "Services found" });
const serviceRow = (page, name) => services(page).getByRole("radio", { name: new RegExp(`^${name}\\b`) });
const anyService = (page) => services(page).getByRole("radio", { name: /^Any service\b/ });
const moreHint = "More services sent logs than this list holds. Type a name above to filter by one.";
const partialHint = "Counts stop after 50,000 logs or 32 MiB read, so they are minimums.";
const unavailable = "Counts are not available. The filter still works.";
const countsReply = ({ top = [], more = false, partial = false, histogram = { total: 1234, errors: 12, steps: [] } } = {}) => ({
  total: 1234,
  severity: Object.fromEntries(LEVELS.map((word) => [word, 1234])),
  services: { total: 1234, top, more },
  histogram,
  partial,
});
const isServiceSearch = (name) => (request) => isSearch(request) && request.postDataJSON().service === name;

// Reads each radio's name and count from the accessibility tree, "Any service" first.
async function serviceCounts(page) {
  const found = {};
  for (const radio of await services(page).getByRole("radio").all()) {
    const [, name, count] = (await radio.ariaSnapshot()).match(/"(.+) ([\d,]+)"/);
    found[name] = Number(count.replace(/,/g, ""));
  }
  return found;
}

async function expectServiceCounts(page, body) {
  const found = await serviceCounts(page);
  expect(Object.keys(found)).toEqual(expect.arrayContaining(["Any service", "checkout", "billing"]));
  const { min_severity } = body;
  const { "Any service": total, ...named } = found;
  expect(total).toBe(await oracle(page, body, { service: undefined, min_severity }));
  for (const [name, count] of Object.entries(named)) {
    expect(count, name).toBe(await oracle(page, body, { service: name, min_severity }));
  }
  const counts = Object.values(named);
  expect(counts).toEqual([...counts].sort((a, b) => b - a));
  return found;
}

test("the service rows list the services the search finds with their counts", async ({ page }) => {
  const sent = page.waitForRequest(isCounts);
  await signIn(page, `/?${absolute()}`);
  const body = (await sent).postDataJSON();
  await expect(serviceRow(page, "billing")).toHaveAccessibleName(/ \d+$/);
  await expect(anyService(page)).toBeChecked();
  await expectServiceCounts(page, body);
});

test("the service rows ignore the service the search is already filtered by", async ({ page }) => {
  const sent = page.waitForRequest(isCounts);
  await signIn(page, `/?${absolute()}&service=checkout`);
  const body = (await sent).postDataJSON();
  expect(body.service).toBe("checkout");
  await expect(serviceRow(page, "billing")).toHaveAccessibleName(/ \d+$/);
  await expect(serviceRow(page, "checkout")).toBeChecked();
  await expectServiceCounts(page, body);
});

test("choosing a service searches once with it and keeps the focus on the radio", async ({ page }) => {
  await signIn(page, `/?${absolute()}`);
  await expect(serviceRow(page, "billing")).toHaveAccessibleName(/ 12$/);
  await page.waitForLoadState("networkidle");

  const posts = searches(page);
  await serviceRow(page, "billing").click();
  await expect(status(page)).toContainText("Showing 12 logs");
  await expect.poll(() => new URL(page.url()).searchParams.get("service")).toBe("billing");
  await expect(field(page, "Service")).toHaveValue("billing");
  await expect(list(page).getByRole("listitem")).toHaveCount(12);
  await expect(serviceRow(page, "billing")).toBeFocused();
  expect(posts.map(({ request }) => request.postDataJSON().service)).toEqual(["billing"]);
});

test("Any service clears the service filter", async ({ page }) => {
  await signIn(page, `/?${absolute()}&service=checkout`);
  await expect(serviceRow(page, "checkout")).toHaveAccessibleName(/ \d+$/);
  await page.waitForLoadState("networkidle");

  const next = page.waitForRequest(isSearch, { timeout: 5000 });
  await anyService(page).click();
  expect((await next).postDataJSON()).not.toHaveProperty("service");
  await expect(field(page, "Service")).toHaveValue("");
  await expect(anyService(page)).toBeChecked();
});

test("the service rows follow the Service field in the tab order and answer the arrow keys", async ({ page }) => {
  await signIn(page, `/?${absolute()}`);
  await expect(serviceRow(page, "checkout")).toHaveAccessibleName(/ \d+$/);
  await page.waitForLoadState("networkidle");

  await field(page, "Service").focus();
  await page.keyboard.press("Tab");
  await expect(anyService(page)).toBeFocused();
  await expect(anyService(page)).toBeChecked();

  const next = page.waitForRequest(isServiceSearch("checkout"), { timeout: 5000 });
  const posts = searches(page);
  await page.keyboard.press("ArrowDown");
  await next;
  await expect(serviceRow(page, "checkout")).toBeChecked();
  await expect(status(page)).toContainText("Showing");
  expect(posts.map(({ request }) => request.postDataJSON().service)).toEqual(["checkout"]);
});

test("a typed service still searches, and the rows check the one that matches", async ({ page }) => {
  await signIn(page, `/?${absolute()}`);
  await expect(serviceRow(page, "checkout")).toHaveAccessibleName(/ \d+$/);
  await page.waitForLoadState("networkidle");

  const typed = page.waitForRequest(isServiceSearch("e2e-no-such-service"), { timeout: 5000 });
  await field(page, "Service").fill("e2e-no-such-service");
  await field(page, "Service").press("Enter");
  await typed;
  await expect(services(page).getByRole("radio", { checked: true })).toHaveCount(0);
  await expect(serviceRow(page, "checkout")).toHaveAccessibleName(/ \d+$/);

  await field(page, "Service").fill("");
  await expect(anyService(page)).toBeChecked();
  await field(page, "Service").fill("checkout");
  await expect(serviceRow(page, "checkout")).toBeChecked();
});

test("a list shorter than the services found scrolls and says more services exist", async ({ page }) => {
  const top = Array.from({ length: 100 }, (_, i) => ({ name: `svc-${String(i).padStart(3, "0")}`, count: 1000 - i }));
  await page.route("**/api/logs/counts", (route) => route.fulfill({ json: countsReply({ top, more: true }) }));
  await signIn(page, `/?${absolute()}`);
  await expect(services(page).getByRole("radio")).toHaveCount(101);
  await expect(serviceRow(page, "svc-000")).toHaveAccessibleName("svc-000 1,000");
  expect((await services(page).boundingBox()).height).toBeLessThan(500);
  await expect(serviceRow(page, "svc-099")).not.toBeInViewport();
  await expect(services(page)).toHaveAccessibleDescription(moreHint);

  const typed = page.waitForRequest(isServiceSearch("svc-zzz"), { timeout: 5000 });
  await field(page, "Service").fill("svc-zzz");
  await field(page, "Service").press("Enter");
  await typed;
});

test("partial service counts show as minimums and the hint describes the group", async ({ page }) => {
  const top = [{ name: "checkout", count: 1200 }];
  await page.route("**/api/logs/counts", (route) => route.fulfill({ json: countsReply({ top, partial: true }) }));
  await signIn(page, `/?${absolute()}`);
  await expect(serviceRow(page, "checkout")).toHaveAccessibleName("checkout ≥ 1,200");
  await expect(anyService(page)).toHaveAccessibleName("Any service ≥ 1,234");
  await expect(services(page)).toHaveAccessibleDescription(partialHint);
});

test("a failed counts request leaves only Any service, and a typed service still searches", async ({ page }) => {
  await page.route("**/api/logs/counts", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
  await signIn(page, `/?${absolute()}`);
  await expect(services(page)).toHaveAccessibleDescription(unavailable);
  await expect(services(page).getByRole("radio")).toHaveCount(1);
  await expect(anyService(page)).toHaveAccessibleName("Any service");
  await expect(failed(page)).toHaveCount(0);

  const typed = page.waitForRequest(isServiceSearch("billing"), { timeout: 5000 });
  await field(page, "Service").fill("billing");
  await field(page, "Service").press("Enter");
  await typed;
});

test("the service rows count with the minimum severity and ignore the chosen service", async ({ page }) => {
  const sent = page.waitForRequest(isCounts);
  await signIn(page, `/?${absolute()}&service=checkout&severity=warn`);
  const body = (await sent).postDataJSON();
  expect([body.service, body.min_severity]).toEqual(["checkout", "warn"]);
  await expect(serviceRow(page, "billing")).toHaveAccessibleName(/ \d+$/);
  await expect(serviceRow(page, "checkout")).toBeChecked();
  const found = await expectServiceCounts(page, body);
  expect(found.billing).toBe(6);
});

test("a URL service opens the phone panel with its row checked", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, "/?service=checkout");
  await expect(page.getByText("Filters (1 active)", { exact: true })).toBeVisible();
  await expect(serviceRow(page, "checkout")).toBeVisible();
  await expect(serviceRow(page, "checkout")).toBeChecked();
});

const within = (promise) => {
  let timer;
  const deadline = new Promise((_, reject) => (timer = setTimeout(() => reject(new Error("timed out after 5 s")), 5000)));
  return Promise.race([promise, deadline]).finally(() => clearTimeout(timer));
};
const rowButton = (page) => list(page).getByRole("button").first();
const logAttributes = (page) => page.getByRole("heading", { level: 3, name: "Log attributes" });
const detailTitle = (page) =>
  page
    .getByRole("complementary")
    .filter({ has: page.getByRole("button", { name: "Close" }) })
    .getByRole("heading", { level: 2 });

// Holds the JS chunk with the detail panel's text until release(). `seen` settles with its URL once it is requested.
async function holdDetailChunk(page) {
  let reached;
  let release;
  const seen = new Promise((go) => (reached = go));
  const held = new Promise((go) => (release = go));
  await page.route("**/_app/immutable/chunks/*.js", async (route) => {
    const response = await route.fetch({ timeout: 5000 });
    if ((await response.text()).includes("detail-message")) {
      reached(route.request().url());
      await held;
    }
    await route.fulfill({ response }).catch(() => {});
  });
  return { seen, release };
}

test("a row clicked before the detail code arrives opens once it does", async ({ page }) => {
  const chunk = await holdDetailChunk(page);
  try {
    await signIn(page, "/?text=order");
    await expect(status(page)).toContainText("Showing 100 logs");
    await within(chunk.seen);
    await rowButton(page).click();
    await expect(rowButton(page)).toHaveAttribute("aria-expanded", "true");
    await expect(logAttributes(page)).toHaveCount(0);
    chunk.release();
    await expect(logAttributes(page)).toBeVisible();
    await expect(detailTitle(page)).toBeFocused();
  } finally {
    chunk.release();
  }
});

test("Escape before the detail code arrives keeps the detail closed", async ({ page }) => {
  const chunk = await holdDetailChunk(page);
  try {
    await signIn(page, "/?text=order");
    await expect(status(page)).toContainText("Showing 100 logs");
    const url = await within(chunk.seen);
    await rowButton(page).click();
    await page.keyboard.press("Escape");
    await expect(rowButton(page)).toBeFocused();
    await expect(rowButton(page)).toHaveAttribute("aria-expanded", "false");
    const arrived = page.waitForResponse(url, { timeout: 5000 });
    chunk.release();
    await arrived;
    await frames(page);
    await expect(logAttributes(page)).toHaveCount(0);
    await expect(rowButton(page)).toBeFocused();
  } finally {
    chunk.release();
  }
});

test("the first view of the Logs page fetches no lazy CSS", async ({ page }) => {
  const sheets = [];
  page.on("request", (request) => /\/_app\/immutable\/assets\/[^/]+\.css$/.test(request.url()) && sheets.push(request.url()));
  let reached;
  let release;
  const seen = new Promise((go) => (reached = go));
  const held = new Promise((go) => (release = go));
  let first = true;
  await page.route("**/api/logs/search", async (route) => {
    if (first) {
      first = false;
      reached();
      await held;
    }
    await route.continue();
  });
  try {
    await signIn(page, "/?text=order");
    await within(seen);
    const before = [...sheets];
    expect(before.filter((url) => /\/detail\.[^/]*\.css$/.test(url))).toEqual([]);
    release();
    await expect(status(page)).toContainText("Showing");
    await expect.poll(() => sheets.length - before.length, { timeout: 5000 }).toBeGreaterThan(0);
  } finally {
    release();
  }
});

test("a failed detail chunk collapses the row, and the next click retries", async ({ page }) => {
  let blocked = true;
  let aborts = 0;
  await page.route("**/_app/immutable/chunks/*.js", async (route) => {
    const response = await route.fetch({ timeout: 5000 });
    if (blocked && (await response.text()).includes("detail-message")) {
      aborts++;
      return route.abort();
    }
    await route.fulfill({ response }).catch(() => {});
  });
  await signIn(page, "/?text=order");
  await expect(status(page)).toContainText("Showing 100 logs");
  await frames(page);
  await rowButton(page).click();
  await expect(rowButton(page)).toHaveAttribute("aria-expanded", "false", { timeout: 5000 });
  await expect(rowButton(page)).toBeFocused();
  await expect.poll(() => aborts, { timeout: 5000 }).toBeGreaterThanOrEqual(2);
  blocked = false;
  await rowButton(page).click();
  await expect(logAttributes(page)).toBeVisible({ timeout: 5000 });
});

const strip = (page) => page.getByRole("region", { name: / · |^Counting…$|^Counts are not available\.$/ });
const summarised = (page) => expect(strip(page)).toHaveAccessibleName(/ · /);
// The bars have no role or text of their own, so they are reached through the strip: its last child holds one column
// per Step, and each column starts with its bar.
const bars = (region) =>
  region.evaluate((el) =>
    [...el.lastElementChild.children].map((column) => {
      const bar = column.firstElementChild;
      const part = bar.firstElementChild;
      return {
        height: bar.getBoundingClientRect().height,
        errors: part.getBoundingClientRect().height,
        colour: getComputedStyle(part).backgroundColor,
        fill: getComputedStyle(bar).backgroundColor,
      };
    }),
  );
const tokenColour = (page, token) =>
  page.evaluate((token) => {
    const probe = document.createElement("i");
    probe.style.color = `var(${token})`;
    document.body.append(probe);
    const colour = getComputedStyle(probe).color;
    probe.remove();
    return colour;
  }, token);
const errorColour = (page) => tokenColour(page, "--color-sev-error");
const histogramReply = (steps, partial = false) => {
  const counted = steps.filter(Boolean);
  const sum = (i) => counted.reduce((n, step) => n + step[i], 0);
  return countsReply({ partial, histogram: { total: sum(0), errors: sum(1), steps } });
};
const withSteps = (page, steps, partial) =>
  page.route("**/api/logs/counts", (route) => route.fulfill({ json: histogramReply(steps, partial) }));
const grouped = (n) => n.toLocaleString("en-US");
const spanned = (pattern) => new RegExp(`^${pattern} · (\\d{2}-\\d{2} )?\\d{2}:\\d{2}–(\\d{2}-\\d{2} )?\\d{2}:\\d{2}$`);
const toolbar = (page) => page.getByRole("heading", { name: "Logs", level: 1 }).locator("..");

test("the strip summary names the logs and errors the severity rows count", async ({ page }) => {
  await signIn(page, `/?${absolute()}`);
  await hasCount(page, "any", "\\d.*");
  const [any, error] = [await number(level(page, "any")), await number(level(page, "error"))];
  expect(error).toBeGreaterThan(0);
  await expect(strip(page)).toHaveAccessibleName(spanned(`${grouped(any)} logs · ${grouped(error)} errors`));
});

test("the strip applies the minimum severity and the service", async ({ page }) => {
  await signIn(page, `/?${absolute()}&severity=error`);
  await hasCount(page, "error", "\\d.*");
  const error = await number(level(page, "error"));
  await expect(strip(page)).toHaveAccessibleName(spanned(`${grouped(error)} logs · ${grouped(error)} errors`));

  await page.goto(`/?${absolute()}&service=billing`);
  await expect(serviceRow(page, "billing")).toHaveAccessibleName(/ \d+$/);
  const billing = await number(serviceRow(page, "billing"));
  await expect(strip(page)).toHaveAccessibleName(spanned(`${grouped(billing)} logs · \\d+ errors?`));
});

test("the bars are hidden from the accessibility tree", async ({ page }) => {
  await signIn(page, `/?${absolute()}`);
  await summarised(page);
  const tree = async () => (await strip(page).ariaSnapshot()).trim().split("\n");
  const hidden = async () => {
    const lines = await tree();
    expect(lines).toHaveLength(3);
    expect(lines[1]).toMatch(/^\s*- paragraph: .* logs · /);
    expect(lines[2].trim()).toBe('- slider "Logs over time"');
  };
  await hidden();
  await chart(page).focus();
  await expect(chart(page)).toHaveText(/ · /);
  await hidden();
});

test("the strip draws 60 bars for the last hour and 31 for 31 days", async ({ page }) => {
  await signIn(page, "/?range=1h");
  await summarised(page);
  expect(await bars(strip(page))).toHaveLength(60);

  await page.goto("/?range=31d");
  await summarised(page);
  expect(await bars(strip(page))).toHaveLength(31);
});

test("bar heights follow the largest bucket in steps of a sixteenth, and errors show red", async ({ page }) => {
  await withSteps(page, [[0, 0], [1, 1], [50, 0], [100, 100]]);
  await signIn(page, `/?${absolute()}`);
  await expect(strip(page)).toHaveAccessibleName(spanned("151 logs · 101 errors"));
  const found = await bars(strip(page));
  const red = await errorColour(page);
  expect(found.map((bar) => bar.height)).toEqual([0, 4, 32, 64]);
  expect(found.map((bar) => bar.errors)).toEqual([0, 4, 0, 64]);
  expect([found[1].colour, found[3].colour]).toEqual([red, red]);
});

test("one log and one error read in the singular", async ({ page }) => {
  await withSteps(page, [[1, 1]]);
  await signIn(page, `/?${absolute()}`);
  await expect(strip(page)).toHaveAccessibleName(spanned("1 log · 1 error"));
});

test.describe("the strip span, in UTC at 2026-12-10 15:30:45", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(new Date("2026-12-10T15:30:45Z")));
  const day = "range=custom&from=2026-12-10T14:00&to=2026-12-10T15:00";

  test("the strip summary ends with the span its bars cover, in the rows' time format", async ({ page }) => {
    await withSteps(page, [[3, 1]]);
    const spans = [
      ["range=1h", "14:30–15:30"],
      [day, "14:00–15:00"],
      ["range=custom&from=2026-12-09T23:30&to=2026-12-10T00:30", "12-09 23:30–12-10 00:30"],
      ["range=custom&from=2026-12-03T15:03&to=2026-12-10T15:03", "12-03 15:03–12-10 15:03"],
      ["range=custom&from=2026-11-30T22:00&to=2026-12-01T02:00", "11-30 22:00–12-01 02:00"],
      ["range=custom&from=2026-12-10T14:00&to=2026-12-11T02:00", "14:00–12-11 02:00"],
    ];
    await signIn(page, `/?${spans[0][0]}`);
    for (const [query, span] of spans) {
      if (query !== spans[0][0]) await page.goto(`/?${query}`);
      await expect.soft(strip(page)).toHaveAccessibleName(`3 logs · 1 error · ${span}`);
    }
  });

  test("a partial strip shows minimums, the sentence, and grey blocks for the buckets not read", async ({ page }) => {
    await withSteps(page, [null, null, [0, 0], [5, 2]], true);
    await signIn(page, `/?${day}`);
    await expect(strip(page)).toHaveAccessibleName(
      "≥ 5 logs · ≥ 2 errors · 14:00–15:00. Counts stop after 50,000 logs or 32 MiB read, so they are minimums.",
    );
    const found = await bars(strip(page));
    expect(found.map((bar) => bar.height)).toEqual([64, 64, 0, 64]);
    const grey = await tokenColour(page, "--color-surface-strong");
    expect([found[0].fill, found[1].fill]).toEqual([grey, grey]);
    expect(found[3].fill).not.toBe(grey);
  });

  test("the span comes from the counted range even when the search fails", async ({ page }) => {
    await page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
    await withSteps(page, [[3, 1]]);
    await signIn(page, `/?${day}`);
    await expect(strip(page)).toHaveAccessibleName("3 logs · 1 error · 14:00–15:00");
  });
});

test("a failed counts request leaves the strip saying so and the rows alone", async ({ page }) => {
  await signIn(page, "/?text=order");
  const fails = [
    (route) => route.fulfill({ status: 500, json: { error: "boom" } }),
    (route) => route.fulfill({ status: 502, contentType: "text/html", body: "<b>Bad gateway</b>" }),
    (route) => route.abort(),
  ];
  for (const fail of fails) {
    await page.route("**/api/logs/counts", fail);
    await page.goto(`/?${absolute()}`);
    await expect(strip(page)).toHaveAccessibleName("Counts are not available.");
    expect(await bars(strip(page))).toHaveLength(0);
    await expect(status(page)).toContainText("Showing");
    await expect(failed(page)).toHaveCount(0);
    await page.unroute("**/api/logs/counts");
  }
});

test("a new search shows Counting… and clears the bars until the counts return", async ({ page }) => {
  await parkNextText(page, "/api/logs/counts");
  await signIn(page, `/?${absolute()}`);
  await summarised(page);
  expect((await bars(strip(page))).length).toBeGreaterThan(0);
  try {
    await page.evaluate(() => window.arm());
    await search(page).click();
    await waitFor(page, () => window.parked.length === 1);
    await expect(strip(page)).toHaveAccessibleName("Counting…");
    expect(await bars(strip(page))).toHaveLength(0);
  } finally {
    await release(page);
  }
  await summarised(page);
  expect((await bars(strip(page))).length).toBeGreaterThan(0);
});

test("a counts reply read after a new search replaced its search changes nothing", async ({ page }) => {
  await page.addInitScript(() => {
    const send = window.fetch;
    const read = Response.prototype.text;
    let reply;
    window.fired = false;
    window.fetch = function (input) {
      const sent = send.apply(this, arguments);
      if (!String(input).endsWith("/api/logs/counts") || !window.armed) return sent;
      window.armed = false;
      return sent.then((response) => (reply = response));
    };
    // Starts a new search two microtasks after the body is read: after request() last checked, before the page resumes.
    Response.prototype.text = function () {
      const body = read.call(this);
      if (this !== reply) return body;
      return body.then((value) => {
        queueMicrotask(() =>
          queueMicrotask(() => {
            window.fired = true;
            [...document.querySelectorAll("button")].find((button) => button.textContent.trim() === "Search").click();
          }),
        );
        return value;
      });
    };
  });
  await signIn(page, `/?${absolute()}`);
  await hasCount(page, "any", "\\d.*");
  await summarised(page);
  await expect(serviceRow(page, "checkout")).toHaveAccessibleName(/ \d+$/);
  await page.waitForLoadState("networkidle");
  // The armed search's counts continue; the counts of the search that replaces it are held.
  let calls = 0;
  let open;
  const held = new Promise((done) => (open = done));
  await page.route("**/api/logs/counts", async (route) => {
    if (++calls < 2) return route.continue();
    await held;
    await route.fulfill({ json: countsReply() });
  });
  try {
    await page.evaluate(() => (window.armed = true));
    await search(page).click();
    await waitFor(page, () => window.fired);
    await expect.poll(() => calls, { timeout: 5000 }).toBe(2);
    await frames(page);
    await expect(serviceRow(page, "checkout")).toHaveAccessibleName("checkout");
    await expect(anyService(page)).toHaveAccessibleName("Any service");
    for (const word of WORDS) await hasCount(page, word, "");
    await expect(strip(page)).toHaveAccessibleName("Counting…");
  } finally {
    open();
  }
  await hasCount(page, "any", "1,234");
  await expect(strip(page)).toHaveAccessibleName(spanned("1,234 logs · 12 errors"));
});

test("no matching logs gives 0 logs · 0 errors and bars with nothing drawn", async ({ page }) => {
  await signIn(page, `/?${absolute()}&text=e2e-no-such-message`);
  await expect(strip(page)).toHaveAccessibleName(spanned("0 logs · 0 errors"));
  await expect(page.getByRole("heading", { name: "No logs found" })).toBeVisible();
  const found = await bars(strip(page));
  expect(found.length).toBeGreaterThan(0);
  expect(found.map((bar) => bar.height)).toEqual(found.map(() => 0));
});

test("desktop: the strip sits below the toolbar, above the panes, and as wide as the toolbar", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page, "/?text=order");
  await summarised(page);
  const head = await toolbar(page).boundingBox();
  const found = await strip(page).boundingBox();
  near(found.width, head.width, 1);
  expect(found.y).toBeGreaterThanOrEqual(head.y + head.height - 0.5);
  for (const pane of [page.getByRole("complementary", { name: "Filters" }), page.getByRole("region", { name: "Results" })]) {
    expect((await pane.boundingBox()).y).toBeGreaterThanOrEqual(found.y + found.height - 0.5);
  }
});

for (const [width, height] of [[390, 844], [320, 640]]) {
  for (const size of ["100%", "200%"]) {
    test(`phone ${width} px at ${size} text: the strip sits between the toolbar and the Filters disclosure`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await signIn(page, "/?text=order");
      await summarised(page);
      await page.evaluate((fontSize) => (document.documentElement.style.fontSize = fontSize), size);
      const head = await toolbar(page).boundingBox();
      const found = await strip(page).boundingBox();
      const filters = await page.getByText("Filters", { exact: true }).boundingBox();
      expect(found.y).toBeGreaterThanOrEqual(head.y + head.height - 0.5);
      expect(filters.y).toBeGreaterThanOrEqual(found.y + found.height - 0.5);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    });
  }
}

const chart = (page) => page.getByRole("slider", { name: "Logs over time" });
const filled = (n, at = {}) => Array.from({ length: n }, (_, i) => (i in at ? at[i] : [0, 0]));
const distinct = (n) => Array.from({ length: n }, (_, i) => [i + 1, 1]);
const custom = (from, to) => `/?range=custom&from=${from}&to=${to}`;
// 31 one-hour Steps with a short last bar of 36 minutes.
const R31 = custom("2026-12-27T20:10", "2026-12-29T02:46");
const framed = (page) =>
  chart(page).evaluate((el) => [...el.children].flatMap((column, i) => (getComputedStyle(column).outlineStyle === "solid" ? [i] : [])));
const boxOf = async (page) => {
  await chart(page).scrollIntoViewIfNeeded();
  return chart(page).boundingBox();
};
// The mouse leaves first, so that a column under it from before is entered again.
const point = async (page, i, n) => {
  await page.mouse.move(0, 0);
  const box = await boxOf(page);
  await page.mouse.move(box.x + ((i + 0.5) / n) * box.width, box.y + 4);
};
const showsBar = async (page, i, text) => {
  await expect(chart(page)).toHaveText(text);
  await expect.poll(() => framed(page)).toEqual([i]);
};
const showsNothing = async (page) => {
  await expect(chart(page)).toHaveText("");
  await expect.poll(() => framed(page)).toEqual([]);
};
// The bars with the selection line under them.
const marked = (page) =>
  chart(page).evaluate((el) => [...el.children].flatMap((column, i) => (getComputedStyle(column).borderBottomStyle === "solid" ? [i] : [])));
const nanos = (instant) => `${Date.parse(instant)}000000`;
// The bodies of the searches and counts asked from now on.
const asked = (page) => {
  const sent = { search: [], counts: [] };
  page.on("request", (request) => {
    const kind = request.method() === "POST" && /\/api\/logs\/(search|counts)$/.exec(request.url())?.[1];
    if (kind) sent[kind].push(request.postDataJSON());
  });
  return sent;
};
const forget = (sent) => [sent.search, sent.counts].forEach((list) => list.splice(0));
const prevented = (page, init) =>
  chart(page).evaluate((el, init) => !el.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init })), init);

test.describe("the chart tooltip, in UTC at 2026-12-29 15:03:45", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(new Date("2026-12-29T15:03:45Z")));

  test("pointing anywhere in a column frames it and shows its span, logs and errors", async ({ page }) => {
    await withSteps(page, filled(31, { 29: [1, 0], 30: [412, 3] }));
    await signIn(page, R31);
    const full = "12-29 02:10–02:46 · 412 logs · 3 errors";
    for (const [i, text] of [
      [30, full],
      [29, "12-29 01:10–02:10 · 1 log · 0 errors"],
      [28, "12-29 00:10–01:10 · 0 logs · 0 errors"],
    ]) {
      await point(page, i, 31);
      await showsBar(page, i, text);
    }

    const box = await boxOf(page);
    for (let i = 1; i < 31; i++) {
      const edge = box.x + (i / 31) * box.width;
      for (const [x, column] of [
        [Math.floor(edge - 1), i - 1],
        [Math.ceil(edge + 1), i],
      ]) {
        await page.mouse.move(0, 0);
        await page.mouse.move(x, box.y + 4);
        expect(await framed(page), `boundary ${i} at ${x}`).toEqual([column]);
      }
    }

    await point(page, 30, 31);
    const tip = await chart(page).getByText(full, { exact: true }).boundingBox();
    await page.mouse.move(box.x + (30.5 / 31) * box.width, tip.y + tip.height / 2, { steps: 5 });
    await showsBar(page, 30, full);
    await page.mouse.move(0, 0);
    await showsNothing(page);
  });

  test("each tooltip states its bar's span in the summary's format", async ({ page }) => {
    const cases = [
      ["2026-12-28T05:45", "2026-12-29T05:45", 48, 36, [412, 3], "12-28 23:45–12-29 00:15 · 412 logs · 3 errors"],
      ["2026-12-27T23:00", "2026-12-29T12:00", 37, 24, [1, 1], "12-28 23:00–12-29 00:00 · 1 log · 1 error"],
      ["2026-12-28T23:50", "2026-12-29T00:10", 40, 19, [12345, 1234], "12-28 23:59:30–12-29 00:00:00 · 12,345 logs · 1,234 errors"],
      ["2026-11-28T15:03", "2026-12-29T15:03", 31, 30, [0, 0], "12-28 15:03–12-29 15:03 · 0 logs · 0 errors"],
      ["2026-12-29T14:00", "2026-12-29T14:20", 40, 6, [412, 3], "12-29 14:03:00–14:03:30 · 412 logs · 3 errors"],
      ["2026-12-29T14:00", "2026-12-29T14:59:30", 60, 59, [412, 3], "12-29 14:59:00–14:59:30 · 412 logs · 3 errors"],
      ["2026-12-27T20:10", "2026-12-29T02:46", 31, 30, [412, 3], "12-29 02:10–02:46 · 412 logs · 3 errors"],
    ];
    let reply;
    await page.route("**/api/logs/counts", (route) => route.fulfill({ json: reply }));
    for (const [at, [from, to, n, i, counts, text]] of cases.entries()) {
      reply = histogramReply(filled(n, { [i]: counts }));
      if (at === 0) await signIn(page, custom(from, to));
      else await page.goto(custom(from, to));
      await expect(chart(page)).toHaveAttribute("aria-valuemax", String(n - 1));
      await point(page, i, n);
      await showsBar(page, i, text);
      if (at === 0) await expect(strip(page)).toHaveAccessibleName("412 logs · 3 errors · 12-28 05:45–12-29 05:45");
    }
  });

  test("partial counts read as minimums and an unread bar as not counted", async ({ page }) => {
    await withSteps(page, filled(60, { 0: null, 59: [412, 3] }), true);
    await signIn(page, custom("2026-12-29T14:00", "2026-12-29T15:00"));
    for (const [i, text] of [
      [0, "12-29 14:00–14:01 · not counted"],
      [1, "12-29 14:01–14:02 · ≥ 0 logs · ≥ 0 errors"],
      [59, "12-29 14:59–15:00 · ≥ 412 logs · ≥ 3 errors"],
    ]) {
      await point(page, i, 60);
      await showsBar(page, i, text);
    }
  });

  test("the tooltip stays in the window and off the bars", async ({ page }) => {
    let n = 40;
    await page.route("**/api/logs/counts", (route) =>
      route.fulfill({ json: histogramReply(filled(n).map(() => [12345, 1234]), true) }),
    );
    await signIn(page, custom("2026-12-28T23:50", "2026-12-29T00:10"));

    const placed = async (i, text, where, phone) => {
      if (phone) await chart(page).evaluate((el) => el.scrollIntoView({ block: "center" }));
      await point(page, i, n);
      await expect(chart(page)).toHaveText(text);
      const slider = await chart(page).boundingBox();
      const { tip, width, height, scroll } = await chart(page).evaluate((el, i) => {
        const root = document.documentElement;
        const tip = el.children[i].lastElementChild.getBoundingClientRect().toJSON();
        return { tip, width: root.clientWidth, height: root.clientHeight, scroll: root.scrollWidth };
      }, i);
      const label = `${where}, bar ${i}`;
      expect(tip.left, label).toBeGreaterThanOrEqual(-0.5);
      expect(tip.top, label).toBeGreaterThanOrEqual(-0.5);
      expect(tip.right, label).toBeLessThanOrEqual(width + 0.5);
      expect(tip.bottom, label).toBeLessThanOrEqual(height + 0.5);
      expect(tip.bottom, label).toBeLessThanOrEqual(slider.y + 0.5);
      expect(scroll, label).toBeLessThanOrEqual(width);
      if (phone === "200%") near(tip.width, slider.width);
      if (phone === "100%") expect(tip.width, label).toBeLessThanOrEqual(0.66 * slider.width + 0.5);
    };

    // The longest text: the 30 second bar that crosses midnight, on a partial reply.
    const longest = /^12-28 23:59:30–12-29 00:00:00 · ≥ 12,345 logs/;
    for (const [from, to, count, bars, text = /≥ 12,345 logs/] of [
      ["2026-12-28T23:50", "2026-12-29T00:10", 40, [0, 13, 14, 19, 25, 26, 39]],
      ["2026-12-28T23:59:30", "2026-12-29T00:19:30", 40, [0], longest],
      ["2026-12-28T23:40", "2026-12-29T00:00", 40, [39], longest],
      ["2026-12-29T14:00:00", "2026-12-29T14:00:01", 1, [0]],
      ["2026-12-29T14:00:00", "2026-12-29T14:00:03", 3, [0, 1, 2]],
    ]) {
      n = count;
      for (const [width, height, size] of [
        [1280, 800, "100%"],
        [320, 640, "100%"],
        [320, 640, "200%"],
      ]) {
        await page.setViewportSize({ width, height });
        await page.goto(custom(from, to));
        await expect(chart(page)).toHaveAttribute("aria-valuemax", String(n - 1));
        await page.evaluate((size) => (document.documentElement.style.fontSize = size), size);
        for (const i of bars) await placed(i, text, `${n} bars at ${width} px and ${size}`, width === 320 && size);
      }
    }
  });

  test("with no room above, the tooltip goes below the bars", async ({ page }) => {
    await page.setViewportSize({ width: 320, height: 240 });
    await withSteps(page, filled(31, { 30: [412, 3] }));
    await signIn(page, R31);
    await chart(page).evaluate((el) => el.scrollIntoView());
    const slider = await chart(page).boundingBox();
    expect(slider.y).toBeLessThan(1);
    await page.mouse.move(slider.x + (30.5 / 31) * slider.width, slider.y + 4);
    const text = "12-29 02:10–02:46 · 412 logs · 3 errors";
    await showsBar(page, 30, text);
    const tip = await chart(page).getByText(text, { exact: true }).boundingBox();
    expect(tip.y).toBeGreaterThanOrEqual(slider.y + slider.height - 0.5);
    expect(tip.x).toBeGreaterThanOrEqual(-0.5);
    expect(tip.x + tip.width).toBeLessThanOrEqual(320.5);
    expect(tip.y + tip.height).toBeLessThanOrEqual(240.5);
  });

  test("leaving, Escape and losing focus each hide the tooltip", async ({ page }) => {
    await withSteps(page, distinct(31));
    await signIn(page, R31);
    const bar5 = "12-28 01:10–02:10 · 6 logs · 1 error";
    const bar6 = "12-28 02:10–03:10 · 7 logs · 1 error";

    await field(page, "Message contains").focus();
    await point(page, 5, 31);
    await showsBar(page, 5, bar5);
    await page.mouse.move(0, 0);
    await showsNothing(page);
    await point(page, 5, 31);
    await page.keyboard.press("Escape");
    await showsNothing(page);
    await expect(field(page, "Message contains")).toBeFocused();

    const clickBar5 = async () => {
      await page.mouse.down();
      await page.mouse.up();
      await showsBar(page, 5, bar5);
      await expect(chart(page)).toBeFocused();
    };
    await clickBar5();
    await page.keyboard.press("Escape");
    await showsNothing(page);
    await clickBar5();

    await page.mouse.move(0, 0);
    await chart(page).focus();
    await page.keyboard.press("Home");
    for (let i = 0; i < 5; i++) await page.keyboard.press("ArrowRight");
    await showsBar(page, 5, bar5);
    await page.keyboard.press("Escape");
    await showsNothing(page);
    await expect(chart(page)).toBeFocused();
    await page.keyboard.press("ArrowRight");
    await showsBar(page, 6, bar6);
    await search(page).focus();
    await showsNothing(page);

    await page.unroute("**/api/logs/counts");
    await page.goto(`/?${absolute()}`);
    await rowButton(page).click();
    await expect(logAttributes(page)).toBeVisible();
    await point(page, 0, 1);
    await expect(chart(page)).toHaveText(/ · /);
    await page.keyboard.press("Escape");
    await expect(logAttributes(page)).toBeHidden();
    await showsNothing(page);
  });

  test("the chart is one Tab stop and the keys move bar by bar", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await withSteps(page, distinct(31));
    await signIn(page, R31);
    await expect(chart(page)).toBeVisible();
    await search(page).focus();
    await page.keyboard.press("Tab");
    await expect(chart(page)).toBeFocused();
    await expect.poll(() => framed(page)).toEqual([30]);
    await page.keyboard.press("Tab");
    await expect(page.getByText("Filters", { exact: true })).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(chart(page)).toBeFocused();

    for (const [key, i] of [["ArrowLeft", 29], ["Home", 0], ["ArrowLeft", 0], ["End", 30], ["ArrowRight", 30]]) {
      await page.keyboard.press(key);
      await showsBar(page, i, new RegExp(` · ${i + 1} logs? · 1 error$`));
    }

    for (const key of ["ArrowRight", "End", "Home", "ArrowLeft"]) expect(await prevented(page, { key }), key).toBe(true);
    await expect.poll(() => framed(page)).toEqual([0]);
    await page.keyboard.press("ArrowRight");
    for (const init of [
      { key: "ArrowUp" },
      { key: "PageDown" },
      { key: " " },
      { key: "ArrowLeft", altKey: true },
      { key: "ArrowLeft", ctrlKey: true },
      { key: "ArrowLeft", metaKey: true },
    ])
      expect(await prevented(page, init), JSON.stringify(init)).toBe(false);
    await expect.poll(() => framed(page)).toEqual([1]);
  });

  test("the value a screen reader gets follows the keys, not the pointer", async ({ page }) => {
    await withSteps(page, distinct(31));
    await signIn(page, R31);
    await chart(page).focus();
    const reads = async (i) => {
      await showsBar(page, i, new RegExp(` · ${i + 1} logs? · 1 error$`));
      await expect(chart(page)).toHaveAttribute("aria-valuetext", await chart(page).textContent());
      await expect(chart(page)).toHaveAttribute("aria-valuenow", String(i));
      await expect(chart(page)).toHaveAttribute("aria-valuemax", "30");
    };
    await reads(30);
    for (const [key, i] of [["ArrowLeft", 29], ["Home", 0], ["ArrowRight", 1], ["End", 30]]) {
      await page.keyboard.press(key);
      await reads(i);
    }
    const value = await chart(page).getAttribute("aria-valuetext");
    await point(page, 3, 31);
    await showsBar(page, 3, / · 4 logs · 1 error$/);
    await expect(chart(page)).toHaveAttribute("aria-valuetext", value);
    await expect(chart(page)).toHaveAttribute("aria-valuenow", "30");
    await expect(status(page)).toHaveCount(1);
  });

  test("a pointer resting above the bars does not take the tooltip from the keys", async ({ page }) => {
    await withSteps(page, distinct(31));
    await signIn(page, R31);
    const box = await boxOf(page);
    await page.mouse.move(box.x + (2.5 / 31) * box.width, box.y - 10);
    await search(page).focus();
    await page.keyboard.press("Tab");
    await expect(chart(page)).toBeFocused();
    await page.keyboard.press("Home");
    await expect.poll(() => framed(page)).toEqual([0]);
    await page.keyboard.press("End");
    await showsBar(page, 30, "12-29 02:10–02:46 · 31 logs · 1 error");
  });

  test.describe("on a touch screen", () => {
    test.use({ hasTouch: true });

    test("a tap shows a bar's tooltip and a tap elsewhere hides it", async ({ page }) => {
      await withSteps(page, distinct(31));
      const sent = asked(page);
      await signIn(page, R31);
      await summarised(page);
      const [first] = sent.counts;
      forget(sent);
      const box = await boxOf(page);
      for (const [i, text] of [
        [5, "12-28 01:10–02:10 · 6 logs · 1 error"],
        [20, "12-28 16:10–17:10 · 21 logs · 1 error"],
      ]) {
        await page.touchscreen.tap(box.x + ((i + 0.5) / 31) * box.width, box.y + 4);
        await showsBar(page, i, text);
        expect(await marked(page)).toEqual([]);
      }
      await expect(field(page, "From")).toHaveValue("2026-12-27T20:10");
      const summary = await strip(page).getByRole("paragraph").boundingBox();
      await page.touchscreen.tap(summary.x + 5, summary.y + summary.height / 2);
      await showsNothing(page);
      // A search on purpose: a request from a tap would show before it.
      await frames(page);
      expect(sent).toEqual({ search: [], counts: [] });
      await search(page).click();
      await expect.poll(() => sent.counts.length, { timeout: 5000 }).toBe(1);
      expect(sent).toEqual({ search: [first], counts: [first] });
    });
  });
});

test("a new search hides the tooltip at once and keeps the focus on the chart", async ({ page }) => {
  await parkNextText(page, "/api/logs/counts");
  await signIn(page, "/?range=1h");
  await summarised(page);
  await chart(page).focus();
  await page.keyboard.press("Home");
  await showsBar(page, 0, / · /);
  const bars = () => strip(page).evaluate((el) => ({ text: el.lastElementChild.textContent.trim(), focused: document.activeElement === el.lastElementChild }));
  try {
    await page.evaluate(() => window.arm());
    await search(page).dispatchEvent("click");
    await waitFor(page, () => window.parked.length === 1);
    await expect(strip(page)).toHaveAccessibleName("Counting…");
    expect(await bars()).toEqual({ text: "", focused: true });
    await expect(chart(page)).toHaveCount(0);
  } finally {
    await release(page);
  }
  await expect(chart(page)).toBeFocused();
  await showsNothing(page);
  await expect(chart(page)).toHaveAttribute("aria-valuenow", "59");
});

test("with no counts the chart is not a control", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page, `/?${absolute()}`);
  await expect(chart(page)).toBeVisible();

  await page.route("**/api/logs/counts", (route) => route.fulfill({ status: 500, json: { error: "boom" } }));
  await page.goto(`/?${absolute()}`);
  await expect(strip(page)).toHaveAccessibleName("Counts are not available.");
  await expect(chart(page)).toHaveCount(0);
  await search(page).focus();
  await page.keyboard.press("Tab");
  await expect(page.getByText("Filters", { exact: true })).toBeFocused();
});

const tipPlace = async (page) => {
  const { width, height } = page.viewportSize();
  const slider = await chart(page).boundingBox();
  const tip = await chart(page).getByText(/ · /).boundingBox();
  return {
    inside: tip.x >= -0.5 && tip.y >= -0.5 && tip.x + tip.width <= width + 0.5 && tip.y + tip.height <= height + 0.5,
    side: tip.y + tip.height <= slider.y + 0.5 ? "above" : tip.y >= slider.y + slider.height - 0.5 ? "below" : "over",
  };
};

test("scrolling with the tooltip open keeps it in the window", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await withSteps(page, distinct(31));
  await signIn(page, `/?${absolute()}`);
  await expect(rowButton(page)).toBeVisible();
  await expect(chart(page)).toBeVisible();
  await search(page).focus();
  await page.keyboard.press("Tab");
  await expect(chart(page)).toBeFocused();
  const placed = () => tipPlace(page);
  await expect.poll(placed).toEqual({ inside: true, side: "above" });
  const start = await page.evaluate(() => window.scrollY);
  await chart(page).evaluate((el) => el.scrollIntoView());
  expect((await chart(page).boundingBox()).y).toBeLessThan(1);
  await expect.poll(placed).toEqual({ inside: true, side: "below" });
  await page.evaluate((y) => window.scrollTo(0, y), start);
  await expect.poll(placed).toEqual({ inside: true, side: "above" });
});

test("resizing with the tooltip open keeps it in the window", async ({ page }) => {
  await page.setViewportSize({ width: 560, height: 640 });
  await withSteps(page, filled(31).map(() => [12345, 1234]), true);
  await signIn(page, `/?${absolute()}`);
  await expect(rowButton(page)).toBeVisible();
  await chart(page).focus();
  // 30 px above the chart holds the tooltip on one line, not on the two it takes once narrower.
  await chart(page).evaluate((el) => window.scrollBy(0, el.getBoundingClientRect().top - 30));
  // The pending scroll event must run before the resize, or it would place the tooltip afterwards.
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await expect.poll(() => tipPlace(page)).toEqual({ inside: true, side: "above" });
  await page.setViewportSize({ width: 400, height: 640 });
  await expect.poll(() => tipPlace(page)).toEqual({ inside: true, side: "below" });
});

test("the shell alert paints over the chart", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 240 });
  await withSteps(page, distinct(31));
  await page.route("**/api/session", (route) => (route.request().method() === "DELETE" ? route.abort() : route.continue()));
  await signIn(page, `/?${absolute()}`);
  await expect(rowButton(page)).toBeVisible();
  await expect(chart(page)).toBeVisible();
  await page.getByRole("button", { name: "Sign out" }).click();
  const alert = page.getByRole("alert").filter({ hasText: "Can't sign out" });
  await expect(alert).toBeVisible();
  const over = await alert.boundingBox();
  await chart(page).evaluate((el, y) => window.scrollBy(0, el.getBoundingClientRect().bottom - y), over.y + over.height);
  const slider = await chart(page).boundingBox();
  const x = Math.max(over.x, slider.x) + 5;
  const y = Math.max(over.y, slider.y) + 5;
  expect(x).toBeLessThan(Math.min(over.x + over.width, slider.x + slider.width));
  expect(y).toBeLessThan(Math.min(over.y + over.height, slider.y + slider.height));
  expect(await alert.evaluate((el, [x, y]) => el.contains(document.elementFromPoint(x, y)), [x, y])).toBe(true);
});

// The expected values come from the Step list of ADR 0039, against the real server.
test.describe("the bar spans, against the server's Steps", () => {
  test.use({ timezoneId: "UTC" });

  const follows = async (page, cases) => {
    for (const [at, [to, max, last]] of cases.entries()) {
      const path = custom("2026-01-01T00:00", `2026-${to}`);
      if (at === 0) await signIn(page, path);
      else await page.goto(path);
      await expect(chart(page), to).toHaveAttribute("aria-valuemax", String(max));
      await expect(chart(page), to).toHaveAttribute("aria-valuetext", new RegExp(`^${last} · `));
    }
  };

  test("the bar spans follow the server's Steps", async ({ page }) => {
    await follows(page, [
      ["01-01T00:01", 59, "01-01 00:00:59–00:01:00"],
      ["01-01T00:05", 59, "01-01 00:04:55–00:05:00"],
      ["01-01T00:10", 59, "01-01 00:09:50–00:10:00"],
      ["01-01T00:30", 59, "01-01 00:29:30–00:30:00"],
      ["01-01T01:00", 59, "01-01 00:59–01:00"],
      ["01-01T05:00", 59, "01-01 04:55–05:00"],
      ["01-01T15:00", 59, "01-01 14:45–15:00"],
      ["01-02T06:00", 59, "01-02 05:30–06:00"],
      ["01-03T12:00", 59, "01-03 11:00–12:00"],
      ["01-08T12:00", 59, "01-08 09:00–12:00"],
      ["01-16T00:00", 59, "01-15 18:00–01-16 00:00"],
      ["01-31T00:00", 59, "01-30 12:00–01-31 00:00"],
      ["02-01T00:00", 30, "01-31 00:00–02-01 00:00"],
    ]);
  });

  test("one second past each limit moves the bars to the next Step", async ({ page }) => {
    await follows(page, [
      ["01-01T00:01:01", 12, "01-01 00:01:00–00:01:01"],
      ["01-01T00:05:01", 30, "01-01 00:05:00–00:05:01"],
      ["01-01T00:10:01", 20, "01-01 00:10:00–00:10:01"],
      ["01-01T00:30:01", 30, "01-01 00:30:00–00:30:01"],
      ["01-01T01:00:01", 12, "01-01 01:00:00–01:00:01"],
      ["01-01T05:00:01", 20, "01-01 05:00:00–05:00:01"],
      ["01-01T15:00:01", 30, "01-01 15:00:00–15:00:01"],
      ["01-02T06:00:01", 30, "01-02 06:00:00–06:00:01"],
      ["01-03T12:00:01", 20, "01-03 12:00:00–12:00:01"],
      ["01-08T12:00:01", 30, "01-08 12:00:00–12:00:01"],
      ["01-16T00:00:01", 30, "01-16 00:00:00–00:00:01"],
      ["01-31T00:00:01", 30, "01-31 00:00:00–00:00:01"],
    ]);
  });
});

test.describe("drag to zoom", () => {
  test.use({ timezoneId: "UTC" });
  test.beforeEach(({ page }) => page.clock.setFixedTime(new Date("2026-12-29T15:03:45Z")));

  // Moves to bar i of n without leaving the chart first, so a held button keeps dragging.
  const over = async (page, i, n) => {
    const box = await boxOf(page);
    await page.mouse.move(box.x + ((i + 0.5) / n) * box.width, box.y + 4);
  };
  const drag = async (page, i, j, n = 31) => {
    await point(page, i, n);
    await page.mouse.down();
    await over(page, j, n);
  };
  const zoom = async (page, i, j, n = 31) => {
    await drag(page, i, j, n);
    await page.mouse.up();
  };
  const drop = async (page) => {
    await page.keyboard.press("Escape");
    await page.mouse.up();
  };
  const run = (from, to) => Array.from({ length: to - from + 1 }, (_, i) => from + i);
  const fills = (page) =>
    chart(page).evaluate((el) =>
      [...el.children].map((column) =>
        [column.firstElementChild, column.firstElementChild.firstElementChild].map((part) => part.getBoundingClientRect().toJSON()),
      ),
    );
  const between = (body, start, end) => ({ ...body, start_unix_nano: nanos(start), end_unix_nano: nanos(end) });
  // A datetime-local field drops zero seconds.
  const inField = (time) => new RegExp(`^${time.length > 16 ? time.replace(/:00$/, "") : time}(:00)?$`);
  const ranged = async (page, from, to) => {
    await expect(field(page, "Time range")).toHaveValue("custom");
    await expect(field(page, "From")).toHaveValue(inField(from));
    await expect(field(page, "To")).toHaveValue(inField(to));
  };
  // The summary ends with the span of the range the counts on screen were asked for.
  const counted = (page, span) => expect(strip(page)).toHaveAccessibleName(new RegExp(` · ${span}$`));
  // The fields, then the chart over the range, then every request asked, in order.
  const zoomedTo = async (page, sent, first, [from, to], span, earlier = []) => {
    await ranged(page, from, to);
    await counted(page, span);
    const all = [...earlier, between(first, `${from}Z`, `${to}Z`)];
    expect(sent).toEqual({ search: all, counts: all });
  };
  const state = async (page, sent) => ({
    range: await field(page, "Time range").inputValue(),
    url: page.url(),
    entries: await page.evaluate(() => history.length),
    searches: sent.search.length,
    counts: sent.counts.length,
  });
  const unchanged = async (page, sent, before) => {
    await frames(page);
    expect(await state(page, sent)).toEqual(before);
  };
  // Signs in and waits for the first counts, whose body it returns. `sent` then starts empty.
  const open = async (page, path = R31) => {
    const sent = asked(page);
    await signIn(page, path);
    await summarised(page);
    const [first] = sent.counts;
    forget(sent);
    return { sent, first };
  };
  const BARS_4_TO_6 = [["2026-12-28T00:10", "2026-12-28T03:10"], "12-28 00:10–12-28 03:10"];

  test("a drag either way, and past each edge, zooms to the selected bars with the same filters", async ({ page }) => {
    const logs = [
      ["2026-12-27T20:40Z", "older than the selection"],
      ["2026-12-28T01:00Z", "first inside"],
      ["2026-12-28T02:30Z", "second inside"],
      ["2026-12-28T05:00Z", "newer than the selection"],
    ];
    const inside = ({ start_unix_nano, end_unix_nano }) =>
      logs.filter(([at]) => BigInt(nanos(at)) >= BigInt(start_unix_nano) && BigInt(nanos(at)) < BigInt(end_unix_nano)).reverse();
    await page.route("**/api/logs/search", (route) => {
      const found = inside(route.request().postDataJSON()).map(([at, body]) => ({
        time_unix_nano: nanos(at), severity_number: 13, body, attributes: {}, resource_attributes: {},
      }));
      return route.fulfill({ json: { logs: found, next_cursor: null } });
    });
    await page.route("**/api/logs/counts", (route) =>
      route.fulfill({ json: histogramReply(filled(31, { 0: [inside(route.request().postDataJSON()).length, 0] })) }),
    );
    const path = `${R31}&service=checkout&severity=warn&text=order&attr=http.status_code%3D500`;
    const { sent, first } = await open(page, path);
    expect(first).toMatchObject({ service: "checkout", min_severity: "warn", text: "order", attributes: { "http.status_code": 500 } });
    const items = list(page).getByRole("listitem");

    const above = (box) => [1279, box.y - 30];
    const below = (box) => [5, box.y + box.height + 50];
    const legs = [
      [4, 6, ...BARS_4_TO_6, [/second inside/, /first inside/]],
      [6, 4, ...BARS_4_TO_6, [/second inside/, /first inside/]],
      [28, above, ["2026-12-29T00:10", "2026-12-29T02:46"], "00:10–02:46", []],
      [2, below, ["2026-12-27T20:10", "2026-12-27T23:10"], "12-27 20:10–12-27 23:10", [/older than the selection/]],
    ];
    for (const [leg, [from, to, times, span, rows]] of legs.entries()) {
      if (leg > 0) await page.goto(path);
      await counted(page, "12-27 20:10–12-29 02:46");
      await expect(items).toHaveCount(4);
      forget(sent);
      await point(page, from, 31);
      await page.mouse.down();
      if (leg === 1) {
        const oldest = await items.last().boundingBox();
        await page.mouse.move(oldest.x + oldest.width / 2, oldest.y + oldest.height / 2, { steps: 5 });
        expect(await page.evaluate(() => getSelection().toString())).toBe("");
      }
      if (typeof to === "function") await page.mouse.move(...to(await boxOf(page)));
      else await over(page, to, 31);
      await page.mouse.up();
      await zoomedTo(page, sent, first, times, span);
      await expect(items).toHaveText(rows);
      await expect(strip(page)).toHaveAccessibleName(`${rows.length} ${rows.length === 1 ? "log" : "logs"} · 0 errors · ${span}`);
    }
  });

  test("while dragging, the line is under the selected bars and the tooltip totals them", async ({ page }) => {
    const three = (i, a, b, c) => ({ [i]: a, [i + 1]: b, [i + 2]: c });
    const some = three(28, [200, 1], [212, 3], [30, 1]);
    const unread = (at) => Array.from({ length: 31 }, (_, i) => (i < 29 ? null : (at[i] ?? [0, 0])));
    const R = ["2026-12-27T20:10", "2026-12-29T02:46"];
    const cases = [
      [R, filled(31, some), false, 28, 30, "12-29 00:10–02:46 · 442 logs · 5 errors"],
      [R, filled(31), false, 28, 30, "12-29 00:10–02:46 · 0 logs · 0 errors"],
      [R, filled(31, { 29: [1, 1] }), false, 28, 30, "12-29 00:10–02:46 · 1 log · 1 error"],
      [R, filled(31, some), true, 28, 30, "12-29 00:10–02:46 · ≥ 442 logs · ≥ 5 errors"],
      [R, unread({ 29: [412, 4], 30: [30, 1] }), true, 30, 28, "12-29 00:10–02:46 · ≥ 442 logs · ≥ 5 errors"],
      [R, unread({}), true, 28, 29, "12-29 00:10–02:10 · ≥ 0 logs · ≥ 0 errors"],
      [R, unread({}), true, 26, 28, "12-28 22:10–12-29 01:10 · not counted"],
      [R, filled(31, some), false, 27, 30, "12-28 23:10–12-29 02:46 · 442 logs · 5 errors"],
      [["2026-12-29T14:00", "2026-12-29T14:10"], filled(60, three(19, [200, 1], [212, 3], [30, 1])), false, 19, 21, "12-29 14:03:10–14:03:40 · 442 logs · 5 errors"],
      [["2026-12-29T14:00", "2026-12-29T14:20"], filled(40, three(7, [200, 1], [212, 3], [30, 1])), false, 7, 9, "12-29 14:03:30–14:05:00 · 442 logs · 5 errors"],
      [["2026-12-29T14:00", "2026-12-29T14:59:30"], filled(60, { 58: [200, 1], 59: [242, 4] }), false, 58, 59, "12-29 14:58–14:59 · 442 logs · 5 errors"],
    ];
    let reply;
    await page.route("**/api/logs/counts", (route) => route.fulfill({ json: reply }));
    for (const [at, [[from, to], steps, partial, i, j, text]] of cases.entries()) {
      reply = histogramReply(steps, partial);
      if (at === 0) await signIn(page, custom(from, to));
      else await page.goto(custom(from, to));
      const n = steps.length;
      await expect(chart(page)).toHaveAttribute("aria-valuemax", String(n - 1));
      await point(page, i, n);
      const before = await fills(page);
      await page.mouse.down();
      await over(page, j, n);
      expect(await marked(page), text).toEqual(run(Math.min(i, j), Math.max(i, j)));
      await showsBar(page, j, text);
      expect(await fills(page), text).toEqual(before);
      expect(await chart(page).evaluate((el) => getComputedStyle(el.firstElementChild).cursor)).toBe("crosshair");
      await drop(page);
    }
  });

  test("a click, a drag back to its bar and a release below that bar change no range", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);
    const before = await state(page, sent);
    const bar5 = "12-28 01:10–02:10 · 6 logs · 1 error";

    await drag(page, 5, 8);
    expect(await marked(page)).toEqual(run(5, 8));
    await over(page, 5, 31);
    expect(await marked(page)).toEqual([]);
    await page.mouse.up();
    await showsBar(page, 5, bar5);

    await point(page, 5, 31);
    await page.mouse.down();
    await page.mouse.up();
    await showsBar(page, 5, bar5);
    expect(await marked(page)).toEqual([]);

    await page.mouse.down();
    const box = await boxOf(page);
    await page.mouse.move(box.x + (5.5 / 31) * box.width, box.y + 124);
    await page.mouse.up();
    await showsNothing(page);
    expect(await marked(page)).toEqual([]);
    await unchanged(page, sent, before);

    await zoom(page, 4, 6);
    await zoomedTo(page, sent, first, ...BARS_4_TO_6);
  });

  // A release at bar i of 31 that no move came before, as when the browser merges or skips the last one.
  const releaseAt = async (page, i, y) => {
    const box = await boxOf(page);
    await chart(page).dispatchEvent("mouseup", { button: 0, clientX: box.x + ((i + 0.5) / 31) * box.width, clientY: y ?? box.y + 4 });
  };

  test("a release away from the last move zooms to the bar under the release", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);

    await drag(page, 4, 5);
    await releaseAt(page, 6);
    await page.mouse.up();
    await zoomedTo(page, sent, first, ...BARS_4_TO_6);
  });

  test("a release on the pressed bar after a move to another changes no range", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent } = await open(page);
    const before = await state(page, sent);

    await drag(page, 4, 6);
    await releaseAt(page, 4);
    await page.mouse.up();
    await unchanged(page, sent, before);
  });

  test("a release outside the window on the pressed bar hides the tooltip", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent } = await open(page);
    const before = await state(page, sent);

    await point(page, 5, 31);
    await page.mouse.down();
    await releaseAt(page, 5, -10);
    await showsNothing(page);
    await page.mouse.up();
    await unchanged(page, sent, before);
  });

  test("Escape during a drag drops the selection, and the release does nothing", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);
    const before = await state(page, sent);

    await drag(page, 5, 8);
    expect(await marked(page)).toEqual(run(5, 8));
    await page.keyboard.press("Escape");
    await showsNothing(page);
    expect(await marked(page)).toEqual([]);
    await expect(chart(page)).toBeFocused();
    await over(page, 9, 31);
    await showsBar(page, 9, "12-28 05:10–06:10 · 10 logs · 1 error");
    expect(await marked(page)).toEqual([]);
    await page.mouse.up();
    await unchanged(page, sent, before);

    await zoom(page, 4, 6);
    await zoomedTo(page, sent, first, ...BARS_4_TO_6);
  });

  test("zooms add history entries that Back and Forward walk with their filters", async ({ page }) => {
    const now = Math.floor(Date.now() / 1000) * 1000;
    await page.clock.setFixedTime(new Date(now));
    await parkNextText(page, "/api/logs/search");
    const { sent, first } = await open(page, "/?range=1h&text=order&severity=info");
    // The last hour has 60 one-minute bars, 31 minutes of it have 31, and 16 minutes have 32 of 30 seconds.
    const minute = (i) => now - 3600e3 + i * 60e3;
    const written = (ms) => new Date(ms).toISOString().slice(0, 19);
    const hm = (ms) => new Date(ms).toISOString().slice(11, 16);
    const zoom1 = [minute(10), minute(41)];
    const zoom2 = [minute(15), minute(31)];
    const hour = [now - 3600e3, now];
    const body = ([start, end]) => between(first, new Date(start).toISOString(), new Date(end).toISOString());
    const searches = [];
    const counts = [];
    const shows = async (times) => {
      if (times === hour) await expect(field(page, "Time range")).toHaveValue("1h");
      else await ranged(page, written(times[0]), written(times[1]));
      await counted(page, `(\\d\\d-\\d\\d )?${hm(times[0])}–(\\d\\d-\\d\\d )?${hm(times[1])}`);
      searches.push(body(times));
      counts.push(body(times));
      expect(sent).toEqual({ search: searches, counts });
      await expect(field(page, "Message contains")).toHaveValue("order");
      await expect(level(page, "info")).toBeChecked();
    };
    const entries = () => page.evaluate(() => history.length);
    const start = await entries();

    await field(page, "Message contains").fill("zzz");
    await zoom(page, 10, 40, 60);
    await shows(zoom1);
    await zoom(page, 5, 20);
    await shows(zoom2);
    expect(await entries()).toBe(start + 2);

    await page.goBack();
    await shows(zoom1);
    await page.goBack();
    await shows(hour);
    await page.goForward();
    await shows(zoom1);
    await page.goForward();
    await shows(zoom2);
    expect(await entries()).toBe(start + 2);

    // Back with a selection open: the release does nothing.
    await drag(page, 2, 6, 32);
    expect(await marked(page)).toEqual(run(2, 6));
    await page.goBack();
    await shows(zoom1);
    expect(await marked(page)).toEqual([]);
    const before = await state(page, sent);
    await page.mouse.up();
    await unchanged(page, sent, before);

    // Back while the zoom's search is held: its late reply changes nothing.
    await page.evaluate(() => window.arm());
    try {
      await zoom(page, 3, 5);
      await waitFor(page, () => window.parked.length === 1);
      searches.push(body([minute(13), minute(16)]));
      await page.goBack();
      await shows(zoom1);
    } finally {
      await release(page);
    }
    await frames(page);
    await ranged(page, written(zoom1[0]), written(zoom1[1]));
    await counted(page, `(\\d\\d-\\d\\d )?${hm(zoom1[0])}–(\\d\\d-\\d\\d )?${hm(zoom1[1])}`);
    expect(sent).toEqual({ search: searches, counts });

    await zoom(page, 5, 20);
    await shows(zoom2);
  });

  test("a zoom asks for whole seconds that cover the bars", async ({ page }) => {
    await page.clock.setFixedTime(new Date("2026-12-29T15:03:45.250Z"));
    const { sent, first } = await open(page, "/?range=1h");
    await zoom(page, 10, 12, 60);
    await zoomedTo(page, sent, first, ["2026-12-29T14:13:45", "2026-12-29T14:16:46"], "14:13–14:16");
  });

  test("all of the last 31 days becomes a range of exactly 31 days", async ({ page }) => {
    await page.clock.setFixedTime(new Date("2026-12-29T15:03:45.500Z"));
    const { sent, first } = await open(page, "/?range=31d");
    await zoom(page, 0, 30);
    await zoomedTo(page, sent, first, ["2026-11-28T15:03:46", "2026-12-29T15:03:46"], "11-28 15:03–12-29 15:03");
    const [body] = sent.counts;
    expect(BigInt(body.end_unix_nano) - BigInt(body.start_unix_nano)).toBe(2_678_400_000_000_000n);
    await expect(page.getByText(/^Error: /)).toHaveCount(0);
  });

  test("every bar of a relative range zooms to a Custom range", async ({ page }) => {
    const { sent, first } = await open(page, "/?range=1h");
    await zoom(page, 0, 59, 60);
    await zoomedTo(page, sent, first, ["2026-12-29T14:03:45", "2026-12-29T15:03:45"], "14:03–15:03");
  });

  test.describe("over the end of summer time", () => {
    test.use({ timezoneId: "Europe/Paris" });

    const zoomsTo = async (page, sent, first, [from, to], [start, end]) => {
      await ranged(page, from, to);
      await expect.poll(() => sent.counts.length, { timeout: 5000 }).toBe(1);
      await summarised(page);
      const body = between(first, start, end);
      expect(sent).toEqual({ search: [body], counts: [body] });
    };

    test("a zoom in the repeated hour covers it", async ({ page }) => {
      const { sent, first } = await open(page, custom("2026-10-25T00:00", "2026-10-25T06:00"));
      await zoom(page, 13, 14, 28);
      await zoomsTo(page, sent, first, ["2026-10-25T02:15", "2026-10-25T03:00"], ["2026-10-25T00:15Z", "2026-10-25T02:00Z"]);
    });

    test("a zoom to all of 31 days that ends in the repeated hour stays within 31 days", async ({ page }) => {
      await page.clock.setFixedTime(new Date("2026-10-25T01:30:00.500Z"));
      const { sent, first } = await open(page, "/?range=31d");
      await zoom(page, 0, 30);
      await zoomsTo(page, sent, first, ["2026-09-24T04:00", "2026-10-25T03:00"], ["2026-09-24T02:00Z", "2026-10-25T02:00Z"]);
      const [body] = sent.counts;
      expect(BigInt(body.end_unix_nano) - BigInt(body.start_unix_nano)).toBe(2_678_400_000_000_000n);
      await expect(page.getByText(/^Error: /)).toHaveCount(0);
    });
  });

  test("Shift with the arrow keys selects bars, and Enter zooms to them", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);
    const before = await state(page, sent);
    await page.mouse.move(0, 0);
    await chart(page).focus();
    const press = async (key, bars, moving) => {
      await page.keyboard.press(key);
      expect(await marked(page), key).toEqual(bars);
      await expect.poll(() => framed(page), key).toEqual(moving === undefined ? [] : [moving]);
    };

    await press("Shift+ArrowLeft", [29, 30], 29);
    await press("Shift+Home", run(0, 30), 0);
    await press("Shift+End", [30], 30);
    await press("Shift+ArrowRight", [30], 30);
    await press("Shift+ArrowLeft", [29, 30], 29);
    await press("Shift+ArrowLeft", run(28, 30), 28);
    await press("ArrowLeft", [], 27);
    await press("Enter", [], 27);
    await press("Shift+ArrowLeft", [26, 27], 26);
    await press("Control+Enter", [26, 27], 26);
    await press("Escape", [], undefined);
    await expect(chart(page)).toBeFocused();
    await press("ArrowRight", [], 27);
    await press("Shift+ArrowLeft", [26, 27], 26);
    await press("Shift+ArrowRight", [27], 27);
    await unchanged(page, sent, before);

    await page.keyboard.press("Enter");
    await zoomedTo(page, sent, first, ["2026-12-28T23:10", "2026-12-29T00:10"], "12-28 23:10–12-29 00:10");
    await expect(chart(page)).toBeFocused();
    await showsNothing(page);
    await expect(chart(page)).toHaveAttribute("aria-valuenow", "30");
  });

  test("a screen reader hears a keyboard selection and nothing from a drag", async ({ page }) => {
    await withSteps(page, distinct(31));
    await signIn(page, R31);
    await chart(page).focus();
    const reads = async (text, now) => {
      await expect(chart(page)).toHaveAttribute("aria-valuetext", text);
      await expect(chart(page)).toHaveAttribute("aria-valuenow", now);
    };
    for (const [key, text, now] of [
      ["Shift+ArrowLeft", "Selected 12-29 01:10–02:46 · 61 logs · 2 errors", "29"],
      ["Shift+ArrowLeft", "Selected 12-29 00:10–02:46 · 90 logs · 3 errors", "28"],
      ["Shift+ArrowRight", "Selected 12-29 01:10–02:46 · 61 logs · 2 errors", "29"],
      ["Shift+ArrowRight", "Selected 12-29 02:10–02:46 · 31 logs · 1 error", "30"],
      ["Escape", "12-29 02:10–02:46 · 31 logs · 1 error", "30"],
    ]) {
      await page.keyboard.press(key);
      await reads(text, now);
    }

    await point(page, 5, 31);
    await page.mouse.down();
    const value = await chart(page).getAttribute("aria-valuetext");
    const now = await chart(page).getAttribute("aria-valuenow");
    await over(page, 10, 31);
    expect(await marked(page)).toEqual(run(5, 10));
    await reads(value, now);
    await expect(status(page)).toHaveCount(1);
    await drop(page);
  });

  test("the pointer leaves a keyboard selection alone until a click", async ({ page }) => {
    await withSteps(page, distinct(31));
    await signIn(page, R31);
    await page.mouse.move(0, 0);
    await chart(page).focus();
    await page.keyboard.press("Shift+ArrowLeft");
    await page.keyboard.press("Shift+ArrowLeft");
    const text = "12-29 00:10–02:46 · 90 logs · 3 errors";
    const stays = async () => {
      expect(await marked(page)).toEqual(run(28, 30));
      await showsBar(page, 28, text);
    };
    await stays();
    await over(page, 20, 31);
    await stays();
    await page.mouse.move(0, 0);
    await stays();
    await over(page, 20, 31);
    await page.mouse.down({ button: "right" });
    await page.mouse.up({ button: "right" });
    await stays();

    await page.mouse.down();
    await page.mouse.up();
    expect(await marked(page)).toEqual([]);
    await showsBar(page, 20, "12-28 16:10–17:10 · 21 logs · 1 error");
  });

  test("a drag survives other buttons and keys, and a lost button, focus or chart drops it", async ({ page }) => {
    await parkNextText(page, "/api/logs/counts");
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);
    const selecting = async () => {
      await drag(page, 3, 6);
      expect(await marked(page)).toEqual(run(3, 6));
    };
    const dropped = async () => {
      expect(await marked(page)).toEqual([]);
      const before = await state(page, sent);
      await page.mouse.up();
      await unchanged(page, sent, before);
    };

    await selecting();
    await page.mouse.down({ button: "right" });
    await page.mouse.up({ button: "right" });
    expect(await marked(page)).toEqual(run(3, 6));
    await over(page, 8, 31);
    expect(await marked(page)).toEqual(run(3, 8));
    for (const key of ["ArrowLeft", "Shift+ArrowLeft", "Home", "Enter"]) {
      await page.keyboard.press(key);
      expect(await marked(page), key).toEqual(run(3, 8));
      expect(await framed(page), key).toEqual([8]);
    }
    await drop(page);

    await selecting();
    await chart(page).dispatchEvent("mousemove", { buttons: 0 });
    await dropped();

    await selecting();
    await field(page, "Message contains").focus();
    await dropped();

    await selecting();
    await page.keyboard.press("Tab");
    await dropped();

    // A release the page never hears: the next press starts again.
    await selecting();
    await page.evaluate(() => addEventListener("mouseup", (e) => e.stopPropagation(), { capture: true, once: true }));
    await page.mouse.up();
    expect(await marked(page)).toEqual(run(3, 6));
    await page.mouse.down();
    expect(await marked(page)).toEqual([]);
    await expect.poll(() => framed(page)).toEqual([6]);
    await over(page, 9, 31);
    expect(await marked(page)).toEqual(run(6, 9));
    await drop(page);

    // A new search drops the selection, and a press while there are no bars starts nothing.
    for (const [held, pressed] of [[1, false], [2, true]]) {
      if (!pressed) await selecting();
      const box = await boxOf(page);
      await page.evaluate(() => window.arm());
      try {
        await search(page).dispatchEvent("click");
        await page.waitForFunction((n) => window.parked.length === n, held, { timeout: 5000, polling: 50 });
        await expect(chart(page)).toHaveCount(0);
        if (pressed) {
          await page.mouse.move(box.x + (3.5 / 31) * box.width, box.y + 4);
          await page.mouse.down();
        }
      } finally {
        await release(page);
      }
      await summarised(page);
      await over(page, 9, 31);
      expect(await marked(page)).toEqual([]);
      const before = await state(page, sent);
      await page.mouse.up();
      await unchanged(page, sent, before);
    }

    await zoom(page, 4, 6);
    await zoomedTo(page, sent, first, ...BARS_4_TO_6, [first, first]);
  });

  test("a zoom to the Custom range already shown does nothing", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);
    const before = await state(page, sent);

    await drag(page, 0, 30);
    expect(await marked(page)).toEqual(run(0, 30));
    await page.mouse.up();
    expect(await marked(page)).toEqual([]);
    await showsBar(page, 30, "12-29 02:10–02:46 · 31 logs · 1 error");
    await unchanged(page, sent, before);

    await page.keyboard.press("Shift+Home");
    await page.keyboard.press("Enter");
    expect(await marked(page)).toEqual(run(0, 30));
    await unchanged(page, sent, before);
    await page.keyboard.press("Escape");

    await page.unroute("**/api/logs/counts");
    await zoom(page, 4, 6);
    await zoomedTo(page, sent, first, ...BARS_4_TO_6);
    const zoomed = await state(page, sent);
    await zoom(page, 0, 35, 36);
    await unchanged(page, sent, zoomed);
    await page.goBack();
    await ranged(page, "2026-12-27T20:10", "2026-12-29T02:46");
  });

  test("the longest selection text fits above the chart", async ({ page }) => {
    await withSteps(page, filled(40).map(() => [25000, 25000]), true);
    const text = "12-28 23:59:30–12-29 00:00:30 · ≥ 50,000 logs · ≥ 50,000 errors";
    let signedIn = false;
    for (const [from, to, i, j] of [
      ["2026-12-28T23:59:30", "2026-12-29T00:19:30", 1, 0],
      ["2026-12-28T23:50", "2026-12-29T00:10", 19, 20],
      ["2026-12-28T23:40:30", "2026-12-29T00:00:30", 38, 39],
    ]) {
      for (const [width, height, size] of [
        [1280, 800, "100%"],
        [320, 640, "100%"],
        [320, 640, "200%"],
      ]) {
        const label = `bars ${i} to ${j} at ${width} px and ${size}`;
        await page.setViewportSize({ width, height });
        await (signedIn ? page.goto(custom(from, to)) : signIn(page, custom(from, to)));
        signedIn = true;
        await expect(chart(page)).toHaveAttribute("aria-valuemax", "39");
        await page.evaluate((size) => (document.documentElement.style.fontSize = size), size);
        await chart(page).evaluate((el) => el.scrollIntoView({ block: "center" }));
        await point(page, i, 40);
        const before = await fills(page);
        await page.mouse.down();
        await over(page, j, 40);
        await expect(chart(page), label).toHaveText(text);
        expect(await tipPlace(page), label).toEqual({ inside: true, side: "above" });
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), label).toBe(true);
        expect(await fills(page), label).toEqual(before);
        await drop(page);
      }
    }
  });

  test("a tooltip below the chart starts under the selection line", async ({ page }) => {
    await page.setViewportSize({ width: 320, height: 240 });
    await withSteps(page, filled(31));
    await signIn(page, R31);
    const tip = () => chart(page).getByText(/ · /).boundingBox();
    // Bar 3 is in both selections, so its bottom edge is the bottom of the line.
    const clear = async (label) => {
      const line = await chart(page).evaluate((el) => el.children[3].getBoundingClientRect().bottom);
      expect((await tip()).y, label).toBeGreaterThanOrEqual(line - 0.5);
      const box = await chart(page).boundingBox();
      const at = [box.x + (3.5 / 31) * box.width, line - 1];
      expect(await chart(page).getByText(/ · /).evaluate((el, [x, y]) => el.contains(document.elementFromPoint(x, y)), at), label).toBe(false);
      expect(await tipPlace(page), label).toEqual({ inside: true, side: "below" });
    };
    for (const size of ["100%", "200%"]) {
      await page.evaluate((size) => (document.documentElement.style.fontSize = size), size);
      await chart(page).evaluate((el) => el.scrollIntoView());

      await drag(page, 6, 0);
      expect(await marked(page)).toEqual(run(0, 6));
      await clear(`pointer at ${size}`);
      await drop(page);

      await page.keyboard.press("End");
      await page.keyboard.press("Shift+Home");
      expect(await marked(page)).toEqual(run(0, 30));
      await clear(`keyboard at ${size}`);
      await page.keyboard.press("Escape");

      await point(page, 3, 31);
      const box = await boxOf(page);
      near((await tip()).y, box.y + box.height);
    }
  });

  test("a selection stays through a scroll and a resize", async ({ page }) => {
    await page.setViewportSize({ width: 320, height: 640 });
    await withSteps(page, distinct(31));
    await signIn(page, `/?${absolute()}`);
    await expect(rowButton(page)).toBeVisible();
    await search(page).focus();
    await page.keyboard.press("Tab");
    await page.keyboard.press("Shift+ArrowLeft");
    const stays = async () => {
      expect(await marked(page)).toEqual([29, 30]);
      await expect.poll(async () => (await tipPlace(page)).inside).toBe(true);
    };
    await stays();
    const start = await page.evaluate(() => window.scrollY);
    await chart(page).evaluate((el) => el.scrollIntoView());
    await stays();
    await page.evaluate((y) => window.scrollTo(0, y), start);
    await stays();
    await page.setViewportSize({ width: 400, height: 640 });
    await stays();

    await page.keyboard.press("Escape");
    await point(page, 5, 31);
    await page.mouse.down();
    await page.setViewportSize({ width: 1000, height: 640 });
    await over(page, 9, 31);
    expect(await marked(page)).toEqual(run(5, 9));
    await drop(page);
  });

  test("a press on the tooltip starts at the bar under the pointer", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page);
    const before = await state(page, sent);
    await field(page, "Message contains").focus();
    await point(page, 0, 31);
    const box = await boxOf(page);
    const tip = await chart(page).getByText("12-27 20:10–21:10 · 1 log · 1 error", { exact: true }).boundingBox();
    const x = box.x + (5.5 / 31) * box.width;
    const y = tip.y + tip.height / 2;
    expect(x).toBeGreaterThan(tip.x);
    expect(x).toBeLessThan(tip.x + tip.width);
    expect(y).toBeLessThan(box.y);
    await page.mouse.move(box.x + (0.5 / 31) * box.width, y, { steps: 5 });
    await page.mouse.move(x, y, { steps: 5 });
    await expect.poll(() => framed(page)).toEqual([0]);

    await page.mouse.down();
    await expect.poll(() => framed(page)).toEqual([5]);
    await expect(chart(page)).toBeFocused();
    await page.mouse.move(x + 1, y);
    expect(await marked(page)).toEqual([]);
    await page.mouse.up();
    await unchanged(page, sent, before);
    await page.keyboard.press("Shift+ArrowRight");
    expect(await marked(page)).toEqual([5, 6]);

    await page.keyboard.press("Enter");
    await zoomedTo(page, sent, first, ["2026-12-28T01:10", "2026-12-28T03:10"], "12-28 01:10–12-28 03:10");
  });

  test("a zoom after a failed search keeps the filters the chart counted", async ({ page }) => {
    await withSteps(page, distinct(31));
    const path = `${R31}&text=order`;
    const { sent, first } = await open(page, path);
    const fail = () =>
      page.route("**/api/logs/search", (route) => route.fulfill({ status: 500, json: { error: "boom" } }), { times: 1 });
    const text = () => new URL(page.url()).searchParams.get("text");

    await field(page, "Message contains").fill("payment");
    await fail();
    await search(page).click();
    await expect(failed(page)).toBeVisible();
    await summarised(page);
    forget(sent);
    await zoom(page, 4, 6);
    const payment = { ...first, text: "payment" };
    await zoomedTo(page, sent, payment, ...BARS_4_TO_6);
    await expect.poll(text).toBe("payment");

    forget(sent);
    await page.goBack();
    await expect(field(page, "Message contains")).toHaveValue("order");
    await counted(page, "12-27 20:10–12-29 02:46");
    expect(sent).toEqual({ search: [first], counts: [first] });

    forget(sent);
    await zoom(page, 4, 6);
    await zoomedTo(page, sent, first, ...BARS_4_TO_6);
    await field(page, "From").fill("2026-12-27T20:10");
    await field(page, "To").fill("2026-12-29T02:46");
    await fail();
    await search(page).click();
    await expect(failed(page)).toBeVisible();
    await counted(page, "12-27 20:10–12-29 02:46");
    forget(sent);
    await zoom(page, 4, 6);
    await zoomedTo(page, sent, first, ...BARS_4_TO_6);
    await expect(failed(page)).toHaveCount(0);
  });

  test("a zoom keeps focus and scroll, and so does Back", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const { sent } = await open(page, `/?${absolute()}&text=order`);
    await expect(rowButton(page)).toBeVisible();
    await chart(page).focus();
    await page.evaluate(() => window.scrollTo(0, 60));
    const start = await page.evaluate(() => window.scrollY);
    expect(start).toBeGreaterThan(0);
    const kept = async (n) => {
      await expect.poll(() => sent.counts.length, { timeout: 5000 }).toBe(n);
      await summarised(page);
      await frames(page);
      await expect(chart(page)).toBeFocused();
      expect(await page.evaluate(() => window.scrollY)).toBe(start);
    };

    await page.keyboard.press("Shift+Home");
    await page.keyboard.press("Shift+ArrowRight");
    const last = Number(await chart(page).getAttribute("aria-valuemax"));
    expect(await marked(page)).toEqual(run(1, last));
    await page.keyboard.press("Enter");
    await kept(1);
    await page.goBack();
    await kept(2);
  });

  test("a zoom that ends the session resumes after sign-in, and Back leaves it", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page, `${R31}&text=order`);
    let answer;
    const held = new Promise((done) => (answer = done));
    await page.route(
      "**/api/logs/search",
      async (route) => {
        await held;
        await route.fulfill({ status: 401 });
      },
      { times: 1 },
    );
    await zoom(page, 4, 6);
    await ranged(page, ...BARS_4_TO_6[0]);
    await expect.poll(() => sent.search.length, { timeout: 5000 }).toBe(1);
    await field(page, "Message contains").fill("card expired");
    answer();
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();

    forget(sent);
    await submitSignIn(page);
    await zoomedTo(page, sent, { ...first, text: "card expired" }, ...BARS_4_TO_6);
    await expect(field(page, "Message contains")).toHaveValue("card expired");

    forget(sent);
    await page.goBack();
    await ranged(page, "2026-12-27T20:10", "2026-12-29T02:46");
    await expect(field(page, "Message contains")).toHaveValue("order");
    await counted(page, "12-27 20:10–12-29 02:46");
    expect(sent).toEqual({ search: [first], counts: [first] });
  });

  test("Load older, failed or not, leaves a zoom selection and the focus alone", async ({ page }) => {
    await withSteps(page, distinct(31));
    const { sent, first } = await open(page, `/?${absolute()}&text=order`);
    await expect(status(page)).toContainText("Showing 100 logs");
    let answer;
    const held = new Promise((done) => (answer = done));
    await page.route(
      "**/api/logs/search",
      async (route) => {
        await held;
        await route.fulfill({ status: 500, json: { error: "boom" } });
      },
      { times: 1 },
    );

    await drag(page, 3, 6);
    expect(await marked(page)).toEqual(run(3, 6));
    const text = await chart(page).textContent();
    const stays = async () => {
      await frames(page);
      expect(await marked(page)).toEqual(run(3, 6));
      await showsBar(page, 6, text);
      await expect(chart(page)).toBeFocused();
    };
    await older(page).dispatchEvent("click");
    answer();
    const retry = page.getByRole("button", { name: "Try again" });
    await expect(retry).toBeVisible();
    await stays();
    await retry.dispatchEvent("click");
    await expect(status(page)).toContainText("Showing 150 logs");
    await stays();
    expect(sent.counts).toEqual([]);
    expect(sent.search.map(({ cursor, ...body }) => [Boolean(cursor), body])).toEqual([[true, first], [true, first]]);
    await drop(page);
  });
});
