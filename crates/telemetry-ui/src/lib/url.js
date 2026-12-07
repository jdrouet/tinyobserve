import { goto } from "$app/navigation";
import { navigating, page } from "$app/state";

// A Kit link click whose navigation has not finished: { event, same }.
// Routes are static, so equal pathnames mean the same route; compare route ids once a route has params.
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

// What a request starts from: the history entry and the link click it started inside, if any.
const index = () => history.state?.["sveltekit:metadata"]?.historyIndex;
export const entry = () => ({ index: index(), click: pending });

export function navigated(navigation) {
  if (navigation.type === "link" && navigation.event === pending?.event) pending = null;
}

// True when a reply belongs to a view of this page that a navigation is replacing.
export function isObsolete(from) {
  const to = navigating.to;
  return !!(
    (pending?.same && pending !== from.click) ||
    (to && !from.click && to.route.id === page.route.id) ||
    (index() !== from.index && location.pathname === page.url.pathname)
  );
}

// Writes the URL without a navigation, unless one is under way or the entry changed. Returns the search written.
export function replaceUrl(params, from) {
  if (navigating.to || pending || index() !== from.index) return;
  goto(params, { shallow: true, replace: true });
  return new URL(params, location.href).search;
}
