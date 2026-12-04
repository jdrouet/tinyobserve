// Temporary #379 probe: repeats the real signIn in Firefox to catch a lost Sign in click.
import { test } from "@playwright/test";
import { signIn } from "./sign-in.js";

const PATHS = ["/dashboards", "/metrics", "/traces#trace=" + "a".repeat(32), "/"];

for (let i = 0; i < 600; i++) {
  const path = PATHS[i % PATHS.length];
  test(`probe ${i} sign-in on ${path}`, async ({ page, browserName }) => {
    test.skip(browserName !== "firefox", "probe is Firefox-only");
    await page.addInitScript(() => {
      window.seen = [];
      for (const type of ["pointerdown", "mousedown", "mouseup", "click", "submit", "focusin", "blur"])
        window.addEventListener(type, (e) => window.seen.push(`${type}:${e.target?.id || e.target?.tagName}@${Math.round(performance.now())}`), true);
    });
    await page.route("**/api/metrics/query", (route) => route.continue());
    const posted = page.waitForRequest("**/api/session", { timeout: 60000 });
    posted.catch(() => {});
    await signIn(page, path);
    const ok = await Promise.race([posted.then(() => true), new Promise((r) => setTimeout(() => r(false), 5000))]);
    if (!ok) {
      const info = await page.evaluate(() => ({
        seen: window.seen,
        active: document.activeElement?.id,
        hasFocus: document.hasFocus(),
        visibility: document.visibilityState,
      }));
      throw new Error("LOST CLICK " + JSON.stringify(info));
    }
  });
}
