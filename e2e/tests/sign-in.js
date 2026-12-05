import { expect } from "@playwright/test";

function within(ms, promise, fallback) {
  let timer;
  const deadline = new Promise((resolve) => {
    timer = setTimeout(() => resolve(fallback), ms);
  });
  return Promise.race([promise, deadline]).finally(() => clearTimeout(timer));
}

// Diagnostic for #379: when the click never produces POST /api/session, fail
// fast with the recorded input events instead of a 30 s timeout elsewhere.
export async function signIn(page, path) {
  await page.goto(path);
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await page.getByLabel("API token").fill("e2e-api-token");
  await page.evaluate(() => {
    window.__signInStop?.abort();
    window.__signInStop = new AbortController();
    window.__signInEvents = [];
    window.__describe = (el) => {
      if (!el || !el.tagName) return String(el);
      const name =
        el.getAttribute("aria-label") ||
        el.labels?.[0]?.textContent ||
        el.textContent ||
        "";
      return el.tagName.toLowerCase() + " " + name.trim().slice(0, 40);
    };
    for (const type of ["pointerdown", "mousedown", "mouseup", "click", "submit", "focusin"]) {
      window.addEventListener(
        type,
        (e) =>
          window.__signInEvents.push({
            type,
            target: window.__describe(e.target),
            t: Math.round(performance.now()),
          }),
        { capture: true, signal: window.__signInStop.signal },
      );
    }
  });
  const posted = page
    .waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/session")
    .then(
      () => true,
      () => false,
    );
  await page.getByRole("button", { name: "Sign in" }).click();
  if (await within(5000, posted, false)) return;
  const info = await within(
    2000,
    page
      .getByLabel("API token")
      .evaluate((input) => {
        const a = document.activeElement;
        const role = a && a.getAttribute("role");
        const submit = input.form && input.form.querySelector('[type="submit"]');
        return {
          events: window.__signInEvents,
          activeElement:
            window.__describe(a) + (a && a.type ? " type=" + a.type : "") + (role ? " role=" + role : ""),
          hasFocus: document.hasFocus(),
          button: submit ? submit.textContent.trim() : null,
          now: Math.round(performance.now()),
        };
      })
      .catch((e) => ({ snapshotError: String(e).split("\n")[0] })),
    { snapshotError: "snapshot timed out after 2 s" },
  );
  throw new Error("LOST CLICK " + JSON.stringify(info));
}
