import { expect, test } from "@playwright/test";
import { SEEDED_TRACE_ID } from "./seed.js";
import { clickSignIn, signIn } from "./sign-in.js";

const pages = [
  ["/", "Logs"],
  ["/metrics", "Metrics"],
  ["/traces", "Traces"],
  ["/dashboards", "Dashboards"],
  ["/alerts", "Alerts"],
  ["/dashboards?name=checkout", "Checkout"],
];

for (const [path, name] of pages) {
  test(`${name} page opens signed in without a script error`, async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));

    // Sign in on "/" so a route that crashes on load still has a session.
    await signIn(page, "/");
    await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible();

    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1, name, exact: true })).toBeVisible();
    await page.waitForLoadState("networkidle");

    expect(errors).toEqual([]);
  });
}

const statusPages = [
  ["Logs", "/"],
  ["Metrics", "/metrics"],
  ["Traces", "/traces"],
  ["Trace view", `/traces/${SEEDED_TRACE_ID}`],
  ["Dashboards", "/dashboards"],
  ["Alerts", "/alerts"],
];

for (const [name, path] of statusPages) {
  test(`${name} status line is announced as a whole`, async ({ page }) => {
    await signIn(page, "/");
    await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible({ timeout: 5000 });

    await page.goto(path, { timeout: 5000 });
    // On Metrics the tags summary is also a status, so look inside the Chart region.
    const scope = name === "Metrics" ? page.getByRole("region", { name: "Chart" }) : page;
    const line = scope.getByRole("status");
    await expect(line).toHaveCount(1, { timeout: 5000 });
    // The error page is also a status, so rule it out.
    await expect(line).not.toHaveText(/page did not load/);
    await expect(line).toHaveAttribute("aria-atomic", "true");
  });
}

test("Sign in by clicking the button opens the Logs page", async ({ page }) => {
  await clickSignIn(page, "/");
  await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible();
});
