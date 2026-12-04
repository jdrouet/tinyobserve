import { expect } from "@playwright/test";

export async function signIn(page, path) {
  // Temporary #379 probe: record what input reaches the page, and fail fast on a lost click.
  await page.addInitScript(() => {
    window.seen = [];
    for (const type of ["pointerdown", "mousedown", "mouseup", "click", "submit", "focusin", "blur"])
      window.addEventListener(type, (e) => window.seen.push(`${type}:${e.target?.id || e.target?.tagName}@${Math.round(performance.now())}`), true);
  });
  await page.goto(path);
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await page.getByLabel("API token").fill("e2e-api-token");
  const posted = page.waitForRequest("**/api/session", { timeout: 5000 }).then(() => true, () => false);
  await page.getByRole("button", { name: "Sign in" }).click();
  if (!(await posted)) {
    const info = await page.evaluate(() => ({
      seen: window.seen,
      active: document.activeElement?.id,
      hasFocus: document.hasFocus(),
      visibility: document.visibilityState,
    }));
    throw new Error("LOST CLICK " + JSON.stringify(info));
  }
}
