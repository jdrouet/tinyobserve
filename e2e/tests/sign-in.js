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
  const replied = page
    .waitForResponse((r) => r.request().method() === "POST" && new URL(r.url()).pathname === "/api/session")
    .then(
      (r) => r.status(),
      () => null,
    );
  return { posted, replied };
}

// A page opened before the reply arrives aborts the sign-in request, so the
// helpers return only once the session is set.
async function awaitReply(page, { posted, replied }, notSent) {
  const status = await within(5000, replied, null);
  if (status === 204) return;
  if (status !== null) throw new Error("SIGN-IN REFUSED " + status);
  const sent = await within(0, posted, false);
  throw new Error((sent ? "SIGN-IN NOT ANSWERED " : notSent + " ") + JSON.stringify(await snapshot(page)));
}

// Firefox drops a press that arrives while the page's event handling is
// suppressed (#379). This helper only needs a session, so it submits without a
// mouse press; the click path has its own test.
export async function submitSignIn(page) {
  const watch = await fillAndWatch(page);
  const button = page.getByRole("button", { name: "Sign in" });
  await expect(button).toBeEnabled();
  await button.dispatchEvent("click");
  await awaitReply(page, watch, "SIGN-IN NOT SUBMITTED");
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
  const watch = await fillAndWatch(page);
  await page.getByRole("button", { name: "Sign in" }).click();
  await awaitReply(page, watch, "LOST CLICK");
}
