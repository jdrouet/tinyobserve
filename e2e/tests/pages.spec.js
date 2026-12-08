import { expect, test } from "@playwright/test";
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

test("Sign in by clicking the button opens the Logs page", async ({ page }) => {
  await clickSignIn(page, "/");
  await expect(page.getByRole("heading", { level: 1, name: "Logs", exact: true })).toBeVisible();
});
