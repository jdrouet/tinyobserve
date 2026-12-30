import { goto } from "$app/navigation";
import { navigating, page } from "$app/state";

// A Kit link click whose navigation has not finished: { event, same }.
// Pathnames stand in for routes: only static-route pages call isObsolete. The trace route owns its request by trace id (#464).
let pending = null;

addEventListener(
  "click",
  (e) => {
    const a = e.target.closest?.("a[href]");
    if (!a || e.button || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || a.target || a.hasAttribute("download") || a.origin !== location.origin || a.hash) return;
    const mark = (pending = { event: e, same: a.pathname === location.pathname });
    setTimeout(() => pending === mark && (pending = null), 1000);
  },
  true,
);

const index = () => history.state?.["sveltekit:metadata"]?.historyIndex;

// What a request starts from. Pass the navigation only for the reload that navigation itself asks for.
export const entry = (navigation) => ({ index: index(), event: navigation?.event, complete: navigation?.complete });

export function navigated(navigation) {
  if (navigation.type === "link" && navigation.event === pending?.event) pending = null;
}

// True when a reply belongs to a view of this page that a navigation is replacing.
export function isObsolete(from) {
  const to = navigating.to;
  return !!(
    (pending?.same && pending.event !== from.event) ||
    (to && navigating.complete !== from.complete && to.route.id === page.route.id) ||
    (index() !== from.index && location.pathname === page.url.pathname)
  );
}

let last;

// Writes the URL without a navigation, unless one is under way or the entry changed. Returns the search written.
export function replaceUrl(params, from) {
  if (navigating.to || pending || index() !== from.index) return;
  last = goto(params, { shallow: true, replace: true });
  return new URL(params, location.href).search;
}

// Call right after replaceUrl with its result. Resolves true once that write is in place and nothing took over the entry, false if
// the signal aborted or a navigation did. An undefined search (write refused) resolves true. Never rejects.
export function ready(search, from, signal) {
  if (search === undefined) return Promise.resolve(true);
  if (signal.aborted) {
    last.catch(() => {});
    return Promise.resolve(false);
  }
  return new Promise((done) => {
    const finish = () => {
      signal.removeEventListener("abort", finish);
      done(!signal.aborted && !navigating.to && index() === from.index && location.search === search);
    };
    signal.addEventListener("abort", finish);
    last.then(finish, finish);
  });
}

export const go = (href, options) => goto(href, options);

// The URL an old `/traces#trace=<id>[&span=<id>]` link now has (#464), or undefined.
export function oldLink(url) {
  const hash = new URLSearchParams(url.hash.slice(1));
  if (!/^\/traces(\/[^/]+)?$/.test(url.pathname) || !hash.has("trace")) return;
  const id = hash.get("trace").toLowerCase();
  if (!id) return url.pathname + url.search;
  const query = new URLSearchParams(url.search);
  query.delete("span");
  if (hash.get("span")) query.set("span", hash.get("span"));
  return `/traces/${/^[0-9a-f]{32}$/.test(id) ? id : "invalid"}${query.size ? "?" + query : ""}`;
}

// A live hash edit leaves an entry Kit never stamped, and Kit ignores Back from its replacement, so reload there.
export function followOldLink() {
  const to = oldLink(new URL(location.href));
  if (to === undefined) return;
  if (history.state?.["sveltekit:metadata"]) goto(to, { replace: true });
  else location.replace(to);
}
