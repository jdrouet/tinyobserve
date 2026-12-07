function park(page, method, ok, paths) {
  return page.addInitScript(
    ([method, ok, paths]) => {
      const read = Response.prototype[method];
      const seen = new Set();
      const releases = [];
      window.parked = [];
      window.release = () => releases.forEach((go) => go());
      Response.prototype[method] = function () {
        const path = paths.find((p) => this.url.endsWith(p));
        if (!path || this.ok !== ok || seen.has(path)) return read.call(this);
        seen.add(path);
        return read.call(this).then(
          (value) =>
            new Promise((go) => {
              window.parked.push(new Promise((done) => releases.push(() => (go(value), done()))));
            }),
        );
      };
    },
    [method, ok, paths],
  );
}

export const parkFirstJson = (page, ...paths) => park(page, "json", false, paths);
export const parkFirstText = (page, ...paths) => park(page, "text", true, paths);

export function parkNextText(page, path) {
  return page.addInitScript((path) => {
    const read = Response.prototype.text;
    const releases = [];
    let armed = false;
    window.parked = [];
    window.arm = () => (armed = true);
    window.release = () => releases.forEach((go) => go());
    Response.prototype.text = function () {
      if (!armed || !this.ok || !this.url.endsWith(path)) return read.call(this);
      armed = false;
      return read.call(this).then(
        (value) =>
          new Promise((go) => {
            window.parked.push(new Promise((done) => releases.push(() => (go(value), done()))));
          }),
      );
    };
  }, path);
}

// Records history writes, status changes and the order of Kit's popstate and click handling in window.order.
export function traceNavigation(page) {
  return page.addInitScript(() => {
    window.order = [];
    const search = (u) => new URL(String(u), location.href).search;
    for (const m of ["replaceState", "pushState"]) {
      const orig = history[m];
      history[m] = function (s, t, u) {
        window.order.push(`${m === "replaceState" ? "replace" : "push"}:${u === undefined ? "" : search(u)}`);
        return orig.apply(this, arguments);
      };
    }
    const d = Object.getOwnPropertyDescriptor(PopStateEvent.prototype, "state");
    Object.defineProperty(PopStateEvent.prototype, "state", {
      ...d,
      get() {
        window.order.push("kit-state");
        return d.get.call(this);
      },
    });
    addEventListener("popstate", () => {
      window.order.push("pop-first");
      window.onPop?.();
    });
    addEventListener("click", () => {
      window.order.push("click");
      window.onClick?.();
    });
    let last;
    new MutationObserver(() => {
      const text = document.querySelector("[role=status]")?.textContent;
      if (text !== undefined && text !== last) window.order.push(`status:${(last = text)}`);
    }).observe(document, { subtree: true, childList: true, characterData: true });
  });
}

// Answers a request for `path` in microtasks while window.canned[path] is set, so the reply lands inside the navigation under way.
// A string is a 200 body; {status, body} sets the status.
export function cannedReplies(page) {
  return page.addInitScript(() => {
    const send = window.fetch;
    window.canned = {};
    window.fetch = function (input) {
      const canned = window.canned[new URL(String(input), location.href).pathname];
      if (canned === undefined) return send.apply(this, arguments);
      const { status = 200, body } = typeof canned === "string" ? { body: canned } : canned;
      return Promise.resolve({
        ok: status < 400,
        status,
        headers: new Headers(),
        text: () => Promise.resolve(body),
        json: () => Promise.resolve(JSON.parse(body)),
      });
    };
  });
}

// After window.armNav(), holds the next navigation open until window.releaseNav(). Kit builds its onNavigate promises with
// Array.from(set, fn) and awaits them in the next call, so that Promise.all is the one held. window.navHeld tells when.
export function holdNavigation(page) {
  return page.addInitScript(() => {
    const [all, from] = [Promise.all, Array.from];
    let armed = false;
    let next = false;
    window.navHeld = false;
    window.armNav = () => (armed = true);
    Array.from = function (items, map) {
      if (armed && items instanceof Set && typeof map === "function") [armed, next] = [false, true];
      return from.apply(this, arguments);
    };
    Promise.all = function (values) {
      if (!next) return all.apply(this, arguments);
      next = false;
      window.navHeld = true;
      return new Promise((resolve, reject) => {
        window.releaseNav = () => {
          window.navHeld = false;
          all.call(Promise, values).then(resolve, reject);
        };
      });
    };
  });
}

export const CHECKOUT = "/dashboards?name=checkout";
export const ENDED = "Your session has ended. Enter the token again.";
export const status = (page) => page.getByRole("status");
export const card = (page, name) => page.getByRole("region", { name, exact: true });
export const tile = (page) => card(page, "Checkout latency, whole range").getByRole("listitem");
export const environment = (page) => page.getByLabel("deployment.environment");
export const list = (page) => page.getByRole("link", { name: /Checkout/ });
export const dashboardsLink = (page) => page.getByRole("navigation").getByRole("link", { name: "Dashboards" });
export const order = (page) => page.evaluate(() => window.order);
export const search = (page) => page.evaluate(() => location.search);
export const fetched = (events, path) => events.filter((event) => event.startsWith(`fetch:${path} `));

// A bounded wait for the page to paint what it has: two animation frames.
export async function settle(page) {
  let timer;
  const stuck = new Promise((_, reject) => (timer = setTimeout(() => reject(new Error("settle took over 3 s")), 3000)));
  try {
    const frames = page.evaluate(async () => {
      await Promise.allSettled(window.parked ?? []);
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    await Promise.race([frames, stuck]);
  } finally {
    clearTimeout(timer);
  }
}
