import { createHash } from "node:crypto";
import { expect, test } from "@playwright/test";
import { signIn, submitSignIn } from "./sign-in.js";

test("The app boots under the CSP with its bootstrap script allowed by hash", async ({
  page,
  baseURL,
}) => {
  const errors = [];
  const origins = new Set();
  page.on("pageerror", (err) => errors.push(err.message));
  page.on("request", (request) => origins.add(new URL(request.url()).origin));
  await page.addInitScript(() => {
    window.violations = [];
    document.addEventListener("securitypolicyviolation", (event) =>
      window.violations.push(event.effectiveDirective),
    );
  });

  const response = await page.goto("/");
  const csp = response.headers()["content-security-policy"];
  const scriptSrc = csp.split(";").map((d) => d.trim()).filter((d) => d.startsWith("script-src"));
  expect(scriptSrc).toHaveLength(1);

  // Hashed in Node: the e2e origin is not a secure context, so the page has no crypto.subtle.
  const scripts = await page.locator("script:not([src])").evaluateAll((els) => els.map((e) => e.textContent));
  expect(scripts).toHaveLength(1);
  const digest = createHash("sha256").update(scripts[0], "utf8").digest("base64");
  expect(scriptSrc[0]).toBe(`script-src 'self' 'sha256-${digest}'`);

  await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  await page.waitForLoadState("networkidle");

  const violations = await page.evaluate(() => window.violations);
  expect(violations.filter((d) => d.startsWith("script-src"))).toEqual([]);
  expect(errors).toEqual([]);
  expect([...origins]).toEqual([new URL(baseURL).origin]);
});

const FLAG = "tinyobserve.signedIn";
const ENDED = "Your session has ended. Enter the token again.";
const REJECTED = "Error: That token was not accepted. Check it against api.tokens in the tinyobserve config.";
const logs = (page) => page.getByRole("heading", { level: 1, name: "Logs", exact: true });
const flag = (page) => page.evaluate((key) => localStorage.getItem(key), FLAG);

async function signedIn(page) {
  await signIn(page, "/");
  await expect(logs(page)).toBeVisible();
}

test("A fresh browser asks only GET /api/session and logs no error", async ({ page }) => {
  const errors = [];
  const apiRequests = [];
  page.on("console", (message) => message.type() === "error" && errors.push(message.text()));
  page.on("pageerror", (err) => errors.push(err.message));
  page.on("request", (request) => {
    const { pathname } = new URL(request.url());
    if (pathname.startsWith("/api/")) apiRequests.push(`${request.method()} ${pathname}`);
  });
  await page.addInitScript(() => {
    window.violations = [];
    document.addEventListener("securitypolicyviolation", (event) =>
      window.violations.push(event.effectiveDirective),
    );
  });
  const checked = page.waitForResponse((r) => new URL(r.url()).pathname === "/api/session");

  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  await expect(page.getByLabel("API token")).toBeFocused();
  await expect(page.getByRole("navigation", { name: "Pages" })).toHaveCount(0);
  const response = await checked;
  expect(response.status()).toBe(200);
  expect(await response.json()).toEqual({ signed_in: false });
  await page.waitForLoadState("networkidle");

  expect(apiRequests).toEqual(["GET /api/session"]);
  expect(errors).toEqual([]);
  expect(await page.evaluate(() => window.violations)).toEqual([]);
});

test("The cookie resumes the session without localStorage", async ({ page }) => {
  await signedIn(page);
  await page.addInitScript(() => {
    window.tokenSeen = false;
    new MutationObserver(() => {
      if (document.querySelector("#token")) window.tokenSeen = true;
    }).observe(document, { childList: true, subtree: true });
  });
  await page.evaluate(() => localStorage.clear());
  await page.reload();
  await expect(logs(page)).toBeVisible();
  expect(await page.evaluate(() => window.tokenSeen)).toBe(false);
});

test("Sign out shows the signed-out notice and forgets the flag", async ({ page }) => {
  await signedIn(page);
  expect(await flag(page)).toBe("1");
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByText("You are signed out.")).toBeVisible();
  await expect(page.getByLabel("API token")).toBeFocused();
  expect(await flag(page)).toBeNull();
  await page.reload();
  await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  await expect(page.getByText(ENDED)).toHaveCount(0);
});

test("Client navigation sets the title in an assertive announcer", async ({ page }) => {
  await signedIn(page);
  const documents = [];
  page.on("request", (request) => request.resourceType() === "document" && documents.push(request.url()));
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Metrics", exact: true })).toBeVisible();
  expect(documents).toEqual([]);
  const announcer = page.locator("#svelte-announcer");
  await expect(announcer).toHaveText("Metrics · tinyobserve");
  await expect(announcer).toHaveAttribute("aria-live", "assertive");
  await expect(announcer).toHaveAttribute("aria-atomic", "true");
  const box = await announcer.evaluate((el) => el.getBoundingClientRect().toJSON());
  expect(box.width).toBeLessThanOrEqual(1);
  expect(box.height).toBeLessThanOrEqual(1);
  await expect(announcer).not.toHaveAttribute("style");
  expect(await announcer.evaluate((el) => getComputedStyle(el).display)).not.toBe("none");
});

test("A wrong token is refused in the field", async ({ page }) => {
  await page.goto("/");
  const token = page.getByLabel("API token");
  await token.fill("wrong-token");
  const refused = page.waitForResponse(
    (r) => r.request().method() === "POST" && new URL(r.url()).pathname === "/api/session",
  );
  await token.press("Enter");
  expect((await refused).status()).toBe(401);
  await expect(page.getByText(REJECTED)).toBeVisible();
  await expect(token).toHaveAttribute("aria-invalid", "true");
  await expect(token).toBeFocused();
});

test("A failed session check shows a retry panel, not the sign-in card", async ({ page }) => {
  await page.route("**/api/session", (route) =>
    route.request().method() === "GET" ? route.abort() : route.continue(),
  );
  await page.goto("/");
  const heading = page.getByRole("heading", { level: 2, name: "Can't reach tinyobserve" });
  await expect(heading).toBeVisible();
  await expect(heading).toBeFocused();
  await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
  await expect(page.getByLabel("API token")).toHaveCount(0);
  await page.unroute("**/api/session");
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByLabel("API token")).toBeVisible();
});

test("A revoked token ends the session on reload", async ({ page, context, baseURL }) => {
  const counted = page.waitForResponse((r) => new URL(r.url()).pathname === "/api/logs/counts");
  await signedIn(page);
  await counted;
  await context.addCookies([
    {
      name: "tinyobserve_session",
      value: "72656d6f766564",
      domain: new URL(baseURL).hostname,
      path: "/api",
      httpOnly: true,
      sameSite: "Strict",
    },
  ]);
  await page.reload();
  await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  await expect(page.getByText(ENDED)).toBeVisible();
  expect(await flag(page)).toBeNull();
});

test("A 401 from a page request ends the session", async ({ page }) => {
  await signedIn(page);
  await page.route("**/api/dashboards", (route) => route.fulfill({ status: 401 }));
  await page.goto("/dashboards?name=checkout");
  await expect(page.getByText(ENDED)).toBeVisible();
  expect(await flag(page)).toBeNull();
});

test("A page reply that arrives after sign out is ignored", async ({ page }) => {
  await signedIn(page);
  let release;
  const held = new Promise((resolve) => (release = resolve));
  let hit;
  const requested = new Promise((resolve) => (hit = resolve));
  await page.route("**/api/dashboards", async (route) => {
    hit();
    await held;
    await route.fulfill({ status: 401 }).catch(() => {});
  });
  try {
    await page.goto("/dashboards?name=checkout");
    await requested;
    const aborted = page.waitForEvent("requestfailed", {
      predicate: (r) => new URL(r.url()).pathname === "/api/dashboards",
      timeout: 5000,
    });
    await page.getByRole("button", { name: "Sign out" }).click();
    await expect(page.getByText("You are signed out.")).toBeVisible();
    await aborted;
  } finally {
    release();
  }
  await page.waitForLoadState("networkidle");
  await expect(page.getByText("You are signed out.")).toBeVisible();
  await expect(page.getByText(ENDED)).toHaveCount(0);
});

test("A sign-out reply that arrives after a new sign-in does not end it", async ({ page }) => {
  await signedIn(page);
  let release;
  const held = new Promise((resolve) => (release = resolve));
  await page.route("**/api/session", async (route) => {
    if (route.request().method() !== "DELETE") return route.continue();
    await held;
    await route.continue();
  });
  await page.route("**/api/dashboards", (route) => route.fulfill({ status: 401 }));
  const order = [];
  page.on("response", (r) => r.request().method() === "DELETE" && order.push("delete finished"));
  page.on("request", (r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/session" && order.push("post started"));
  await page.getByRole("button", { name: "Sign out" }).click();
  await page.evaluate(() => {
    const link = document.body.appendChild(document.createElement("a"));
    link.href = "/dashboards?name=checkout";
    link.click();
  });
  await expect(page.getByText(ENDED)).toBeVisible();
  await page.unroute("**/api/dashboards");

  await page.getByLabel("API token").fill("e2e-api-token");
  await page.getByRole("button", { name: "Sign in" }).dispatchEvent("click");
  release();
  const signOut = page.getByRole("button", { name: "Sign out" });
  await expect(signOut).toBeVisible();
  expect(order).toEqual(["delete finished", "post started"]);
  // Not networkidle: Firefox reports no end for the count request that the 401 aborts as it starts.
  await expect(page.getByRole("heading", { level: 1, name: "Checkout" })).toBeVisible();
  await expect(signOut).toBeVisible();
  expect(await flag(page)).toBe("1");
});

test("A page opened right after signing in is signed in", async ({ page }) => {
  await page.route("**/api/session", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    await new Promise((resolve) => setTimeout(resolve, 1000));
    await route.continue().catch(() => {});
  });
  await signIn(page, "/");
  await page.goto("/dashboards");
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Sign in" })).toHaveCount(0);
});

test("The shell fits a 320 px screen with 32 px tabs and 28 px controls", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await signedIn(page);
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
  const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
  await expect(links).toHaveCount(5);
  const boxes = [];
  for (const link of await links.all()) {
    await expect(link).toBeVisible();
    boxes.push(await link.boundingBox());
  }
  expect(new Set(boxes.map((box) => box.y)).size).toBe(1);
  for (const box of boxes) expect(Math.abs(box.height - 32)).toBeLessThanOrEqual(0.5);
  const signOut = await page.getByRole("button", { name: "Sign out" }).boundingBox();
  expect(Math.abs(signOut.height - 28)).toBeLessThanOrEqual(0.5);

  await page.route("**/api/dashboards", (route) =>
    route.fulfill({ json: { dashboards: [{ name: "checkout", title: "x".repeat(200) }] } }),
  );
  await page.goto("/dashboards?name=checkout");
  await expect(page.getByRole("heading", { level: 1, name: "x".repeat(200) })).toBeVisible();
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
  ).toBeLessThanOrEqual(0);

  await page.goto("/dashboards");
  await expect(links.nth(3)).toHaveAttribute("aria-current", "page");
  const row = await links.evaluateAll((all) => all.map((a) => a.getBoundingClientRect().y));
  expect(row).toHaveLength(5);
  expect(new Set(row).size).toBe(1);
  expect(await links.evaluateAll((all) => all.every((a) => a.scrollWidth <= a.clientWidth))).toBe(true);

  await page.setViewportSize({ width: 200, height: 640 });
  const wrapped = await links.evaluateAll((all) =>
    all.map((a) => {
      const { left, right } = a.getBoundingClientRect();
      return { inside: left >= 0 && right <= innerWidth, fits: a.scrollWidth <= a.clientWidth };
    }),
  );
  expect(wrapped.every(({ inside, fits }) => inside && fits)).toBe(true);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
  ).toBeLessThanOrEqual(0);
});

const near = (actual, expected) => expect(Math.abs(actual - expected)).toBeLessThanOrEqual(0.5);
const paint = (page) =>
  page.evaluate(() => {
    const color = (selector) => getComputedStyle(document.querySelector(selector)).backgroundColor;
    const primary = [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "Sign in");
    return { body: color("body"), header: color("header"), button: getComputedStyle(primary).backgroundColor };
  });

test("The dark theme paints the dark tokens", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/");
  const button = page.getByRole("button", { name: "Sign in" });
  await expect(button).toBeVisible();
  expect(await paint(page)).toEqual({
    body: "rgb(20, 21, 26)",
    header: "rgb(30, 31, 38)",
    button: "rgb(79, 95, 232)",
  });
  near((await button.boundingBox()).height, 28);
});

test("The light theme paints the light tokens", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Sign in" })).toBeVisible();
  expect(await paint(page)).toEqual({
    body: "rgb(247, 248, 250)",
    header: "rgb(30, 31, 38)",
    button: "rgb(79, 95, 232)",
  });
});

test("The wide sign-in panel is 360 px, centred in the work area beside an empty sidebar", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  const button = page.getByRole("button", { name: "Sign in" });
  await expect(button).toBeVisible();
  const card = await page.locator(".signin-card").boundingBox();
  near(card.width, 360);
  near(card.x + card.width / 2, (200 + 1280) / 2);
  near(card.y + card.height / 2, 400);
  near((await page.getByLabel("API token").boundingBox()).height, 28);
  near((await button.boundingBox()).height, 28);
  await expect(page.locator("header").getByRole("link")).toHaveCount(0);
  await expect(page.locator("header").getByRole("button")).toHaveCount(0);
});

test("The wide shell is a 200 px sidebar beside a 44 px toolbar panel, with no motion under reduced motion", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await signedIn(page);
  const header = await page.locator("header").boundingBox();
  expect(header).toMatchObject({ x: 0, width: 200, height: 800 });
  near((await page.locator("main#content").boundingBox()).x, 200);
  const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
  const boxes = [];
  for (const link of await links.all()) boxes.push(await link.boundingBox());
  expect(boxes).toHaveLength(5);
  expect(new Set(boxes.map((box) => box.x)).size).toBe(1);
  expect(new Set(boxes.map((box) => box.y)).size).toBe(5);
  for (const box of boxes) near(box.height, 28);
  const signOut = await page.getByRole("button", { name: "Sign out" }).boundingBox();
  near(signOut.height, 28);
  near(800 - (signOut.y + signOut.height), 12);
  const current = links.first();
  expect(await current.evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
  expect(await current.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe("rgb(79, 95, 232)");
  expect(await links.nth(1).evaluate((el) => getComputedStyle(el).transitionDuration)).toBe("0s");

  const toolbar = page.locator(".page-head");
  expect(await toolbar.boundingBox()).toMatchObject({ x: 212, y: 12, height: 44 });
  const sizes = await page.evaluate(() => ({
    body: getComputedStyle(document.body).fontSize,
    h1: getComputedStyle(document.querySelector(".page-head h1")).fontSize,
    weight: getComputedStyle(document.querySelector(".page-head h1")).fontWeight,
  }));
  expect(sizes).toEqual({ body: "13px", h1: "15px", weight: "600" });
});

test("A short wide screen keeps 28 px sidebar targets and scrolls the sidebar", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 150 });
  await signedIn(page);
  const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
  for (const link of await links.all()) near((await link.boundingBox()).height, 28);
  const signOut = page.getByRole("button", { name: "Sign out" });
  near((await signOut.boundingBox()).height, 28);
  await signOut.scrollIntoViewIfNeeded();
  await expect(signOut).toBeInViewport({ ratio: 1 });
  await signOut.click();
  await expect(page.getByLabel("API token")).toBeVisible();
});

test("Navigating from a scrolled page opens the next page at the top", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 400 });
  await signedIn(page);
  const main = page.locator("main#content");
  const scrolled = () => main.evaluate((el) => window.scrollY + el.scrollTop);
  await main.evaluate((el) => {
    const tall = document.createElement("div");
    tall.style.height = "3000px";
    tall.style.flexShrink = "0";
    el.append(tall);
    window.scrollTo(0, 800);
    el.scrollTop = 800;
  });
  await expect.poll(scrolled).toBe(800);
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" }).click();
  const heading = page.getByRole("heading", { level: 1, name: "Metrics", exact: true });
  await expect(heading).toBeVisible();
  await expect.poll(scrolled).toBe(0);
  await expect(heading).toBeInViewport();
});

test("Focus rings are the indigo focus color in the sign-in panel and the sidebar", async ({ page }) => {
  const ring = (locator) =>
    locator.evaluate((el) => {
      const style = getComputedStyle(el);
      return [style.outlineColor, style.outlineWidth];
    });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  await expect(page.getByLabel("API token")).toBeFocused();
  expect(await ring(page.getByLabel("API token"))).toEqual(["rgb(91, 108, 240)", "2px"]);
  await submitSignIn(page);
  await expect(logs(page)).toBeVisible();
  await page.keyboard.press("Tab");
  const link = page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Metrics" });
  await link.focus();
  expect(await ring(link)).toEqual(["rgb(91, 108, 240)", "2px"]);
});

test("The current phone tab rings in the chrome text color, the others in the focus color", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 800 });
  await signedIn(page);
  const ring = (locator) =>
    locator.evaluate((el) => {
      const style = getComputedStyle(el);
      return [style.outlineColor, style.outlineStyle !== "none", style.outlineWidth];
    });
  await page.locator("a.skip-link").focus();
  await page.keyboard.press("Tab");
  const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
  await expect(links.first()).toBeFocused();
  expect(await ring(links.first())).toEqual(["rgb(255, 255, 255)", true, "2px"]);
  await page.keyboard.press("Tab");
  await expect(links.nth(1)).toBeFocused();
  expect(await ring(links.nth(1))).toEqual(["rgb(91, 108, 240)", true, "2px"]);
});

test.describe("coarse pointer", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 320, height: 800 } });

  test("tabs, Sign out, the token input and Sign in are 44 px tall", async ({ page, browserName }) => {
    test.skip(browserName !== "chromium", "Firefox has no isMobile emulation");
    await page.goto("/");
    near((await page.getByLabel("API token").boundingBox()).height, 44);
    near((await page.getByRole("button", { name: "Sign in" }).boundingBox()).height, 44);
    await submitSignIn(page);
    await expect(logs(page)).toBeVisible();
    const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
    const boxes = [];
    for (const link of await links.all()) boxes.push(await link.boundingBox());
    expect(boxes).toHaveLength(5);
    expect(new Set(boxes.map((box) => box.y)).size).toBe(1);
    for (const box of boxes) near(box.height, 44);
    near((await page.getByRole("button", { name: "Sign out" }).boundingBox()).height, 44);
  });
});

test("nav links are bare on a page that sets no range", async ({ page }) => {
  await signedIn(page);
  const nav = page.getByRole("navigation", { name: "Pages" });
  await page.getByLabel("Time range").selectOption("6h");
  await expect(nav.getByRole("link", { name: "Metrics" })).toHaveAttribute("href", /range=6h/);
  await nav.getByRole("link", { name: "Dashboards" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Dashboards", exact: true })).toBeVisible();
  const hrefs = await nav.getByRole("link").evaluateAll((links) => links.map((a) => a.getAttribute("href")));
  expect(hrefs).toEqual(["/", "/metrics", "/traces", "/dashboards", "/alerts"]);
  await nav.getByRole("link", { name: "Logs" }).click();
  await page.getByLabel("Time range").selectOption("6h");
  await expect(nav.getByRole("link", { name: "Alerts" })).toHaveAttribute("href", "/alerts");
});

test("the range fields have one rule set", async ({ page }) => {
  await signedIn(page);
  const nav = page.getByRole("navigation", { name: "Pages" });
  await nav.getByRole("link", { name: "Metrics" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Metrics", exact: true })).toBeVisible();
  await expect(page.getByLabel("Time range")).toBeVisible();
  const rules = await page.evaluate(() => {
    const flat = (list) => [...list].flatMap((rule) => [rule, ...(rule.cssRules ? flat(rule.cssRules) : [])]);
    return [...document.styleSheets]
      .flatMap((sheet) => flat(sheet.cssRules))
      .flatMap((rule) => (rule.selectorText ?? "").split(",").map((s) => s.trim()))
      .filter((s) => /^\.field-inline(\._[\w-]+)?$/.test(s));
  });
  expect(rules).toEqual([".field-inline"]);
});
