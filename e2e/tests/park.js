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
