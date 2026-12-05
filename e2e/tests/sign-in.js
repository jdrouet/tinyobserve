import { expect } from "@playwright/test";

function within(ms, promise, fallback) {
  let timer;
  const deadline = new Promise((resolve) => {
    timer = setTimeout(() => resolve(fallback), ms);
  });
  return Promise.race([promise, deadline]).finally(() => clearTimeout(timer));
}

function snapshot(page) {
  return within(
    2000,
    page
      .getByLabel("API token")
      .evaluate((input) => {
        const a = document.activeElement;
        const role = a && a.getAttribute("role");
        const submit = input.form && input.form.querySelector('[type="submit"]');
        const nav = performance.getEntriesByType("navigation")[0];
        return {
          activeElement: a
            ? a.tagName.toLowerCase() +
              " " +
              (a.getAttribute("aria-label") || a.labels?.[0]?.textContent || a.textContent || "").trim().slice(0, 40) +
              (a.type ? " type=" + a.type : "") +
              (role ? " role=" + role : "")
            : String(a),
          hasFocus: document.hasFocus(),
          button: submit ? submit.textContent.trim() : null,
          now: Math.round(performance.now()),
          events: window.__signInEvents,
          domContentLoadedEventEnd: nav && Math.round(nav.domContentLoadedEventEnd),
          loadEventEnd: nav && Math.round(nav.loadEventEnd),
        };
      })
      .catch((e) => ({ snapshotError: String(e).split("\n")[0] })),
    { snapshotError: "snapshot timed out after 2 s" },
  );
}

async function fillAndWatch(page) {
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await page.getByLabel("API token").fill("e2e-api-token");
  const posted = page
    .waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/session")
    .then(
      () => true,
      () => false,
    );
  return { posted };
}

// Firefox drops a press that arrives while the page's event handling is
// suppressed (#379). This helper only needs a session, so it submits without a
// mouse press; the click path has its own test.
export async function submitSignIn(page) {
  const { posted } = await fillAndWatch(page);
  const button = page.getByRole("button", { name: "Sign in" });
  await expect(button).toBeEnabled();
  await button.dispatchEvent("click");
  if (await within(5000, posted, false)) return;
  throw new Error("SIGN-IN NOT SUBMITTED " + JSON.stringify(await snapshot(page)));
}

export async function signIn(page, path) {
  await page.goto(path);
  await submitSignIn(page);
}

export async function clickSignIn(page, path) {
  await page.addInitScript(() => {
    const events = (window.__signInEvents = []);
    for (const type of ["pointerdown", "mousedown", "mouseup", "click", "submit", "focusin", "mousemove"]) {
      window.addEventListener(
        type,
        (e) => {
          const el = e.target;
          if (events.length < 50)
            events.push({
              type,
              target: el && el.tagName ? el.tagName.toLowerCase() + " " + (el.textContent || "").trim().slice(0, 40) : String(el),
              t: Math.round(performance.now()),
            });
        },
        { capture: true },
      );
    }
  });
  await page.goto(path);
  const { posted } = await fillAndWatch(page);
  await page.getByRole("button", { name: "Sign in" }).click();
  if (await within(5000, posted, false)) return;
  throw new Error("LOST CLICK " + JSON.stringify(await snapshot(page)));
}
