import { createHash } from "node:crypto";
import { expect, test } from "@playwright/test";
import { signIn } from "./sign-in.js";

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
  await signedIn(page);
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
    await route.fulfill({ status: 401 });
  });
  await page.goto("/dashboards?name=checkout");
  await requested;
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByText("You are signed out.")).toBeVisible();

  const late = page.waitForResponse((r) => new URL(r.url()).pathname === "/api/dashboards");
  release();
  await late;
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
  await page.waitForLoadState("networkidle");
  await expect(signOut).toBeVisible();
  expect(await flag(page)).toBe("1");
});

test("The shell fits a 320 px screen with 32 px controls", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await signedIn(page);
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
  const links = page.getByRole("navigation", { name: "Pages" }).getByRole("link");
  await expect(links).toHaveCount(4);
  const boxes = [];
  for (const link of await links.all()) {
    await expect(link).toBeVisible();
    boxes.push(await link.boundingBox());
  }
  expect(new Set(boxes.map((box) => box.y)).size).toBe(1);
  for (const box of boxes) expect(Math.abs(box.height - 32)).toBeLessThanOrEqual(0.5);
  const signOut = await page.getByRole("button", { name: "Sign out" }).boundingBox();
  expect(Math.abs(signOut.height - 32)).toBeLessThanOrEqual(0.5);

  await page.route("**/api/dashboards", (route) =>
    route.fulfill({ json: { dashboards: [{ name: "checkout", title: "x".repeat(200) }] } }),
  );
  await page.goto("/dashboards?name=checkout");
  await expect(page.getByRole("heading", { level: 1, name: "x".repeat(200) })).toBeVisible();
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
  ).toBeLessThanOrEqual(0);
});

test("The dark theme paints the dark tokens", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/");
  const button = page.getByRole("button", { name: "Sign in" });
  await expect(button).toBeVisible();
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(15, 18, 23)");
  expect(Math.abs((await button.boundingBox()).height - 32)).toBeLessThanOrEqual(0.5);
});
