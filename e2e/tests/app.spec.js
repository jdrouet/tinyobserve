import { createHash } from "node:crypto";
import { expect, test } from "@playwright/test";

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

  await expect(page.getByRole("heading", { level: 1, name: "tinyobserve" })).toBeVisible();
  await page.waitForLoadState("networkidle");

  const violations = await page.evaluate(() => window.violations);
  expect(violations.filter((d) => d.startsWith("script-src"))).toEqual([]);
  expect(errors).toEqual([]);
  expect([...origins]).toEqual([new URL(baseURL).origin]);
});
