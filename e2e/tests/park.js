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

// Answers a request for `path` in microtasks with `body` while window.canned[path] is set, so the reply lands inside the navigation under way.
export function cannedReplies(page) {
  return page.addInitScript(() => {
    const send = window.fetch;
    window.canned = {};
    window.fetch = function (input) {
      const body = window.canned[new URL(String(input), location.href).pathname];
      return body === undefined ? send.apply(this, arguments) : Promise.resolve({ ok: true, status: 200, headers: new Headers(), text: () => Promise.resolve(body) });
    };
  });
}
