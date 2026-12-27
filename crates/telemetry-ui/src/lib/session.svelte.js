import { parseExact } from "./logs.js";

const FLAG = "tinyobserve.signedIn";
const ENDED = "Your session has ended. Enter the token again.";

export const session = $state({ view: "checking", notice: "", failure: "network", generation: 0 });

// The current page's time range as a query string, carried by the links to the other pages.
// `attention` is the number of Alerts that need attention, shown on the Alerts link.
export const nav = $state({ range: "", attention: 0 });

export const needAttention = (monitors) =>
  monitors.reduce((n, m) => n + m.alerts.filter((a) => a.state !== "ok").length, 0);

export const attentionText = (n) => (n === 1 ? "1 Alert needs attention" : `${n} Alerts need attention`);

// The last page to publish owns the range; a departing page clears it only if it is still the owner.
let owner;
export function publishRange(range) {
  const mine = (owner = {});
  nav.range = range;
  return () => owner === mine && (nav.range = "");
}

// Blocked storage reads as absent.
function flag(value) {
  try {
    if (value === undefined) return localStorage.getItem(FLAG) === "1";
    if (value) localStorage.setItem(FLAG, "1");
    else localStorage.removeItem(FLAG);
  } catch {
    return false;
  }
}

function show(view, notice = "") {
  session.generation++;
  session.notice = notice;
  session.view = view;
}

function failed(failure) {
  session.failure = failure;
  session.view = "failed";
}

function json(method, body) {
  const text = typeof body === "string" ? body : JSON.stringify(body);
  return { method, headers: { "content-type": "application/json" }, body: text };
}

export async function check() {
  let response;
  try {
    response = await fetch("/api/session");
  } catch {
    return failed("network");
  }
  let signedIn;
  try {
    if (response.status !== 200) throw new Error();
    signedIn = (await response.json()).signed_in;
    if (typeof signedIn !== "boolean") throw new Error();
  } catch {
    return failed("server");
  }
  const ended = !signedIn && flag();
  flag(signedIn);
  session.notice = ended ? ENDED : "";
  session.view = signedIn ? "shell" : "signin";
}

// What a page gives up when its request ends the session, for the same page after sign-in.
let resume = null;

// Leaving the interrupted visit by history drops the snapshot.
addEventListener("popstate", () => (resume = null));

// Returns the value saved for this exact URL once, and drops it otherwise.
export function takeResume() {
  const saved = resume;
  resume = null;
  return saved?.href === location.href ? saved.value : null;
}

// The pending sign-out, so a later sign-in cannot be undone by its late reply.
let signingOut = Promise.resolve();

// Resolves to null on success, else "rejected" (401) or "network".
export async function signIn(token) {
  await signingOut;
  let response;
  try {
    response = await fetch("/api/session", json("POST", { token }));
  } catch {
    return "network";
  }
  if (response.status === 401) return "rejected";
  if (!response.ok) return "network";
  flag(true);
  show("shell");
  return null;
}

export async function signOut() {
  const started = session.generation;
  const request = fetch("/api/session", { method: "DELETE" });
  signingOut = request.catch(() => {});
  let ok;
  try {
    ok = (await request).ok;
  } catch {
    ok = false;
  }
  resume = null;
  if (session.generation !== started) return true;
  if (!ok) return false;
  flag(false);
  show("signin", "You are signed out.");
  return true;
}

// Resolves to the response, or null when the reply is stale or the session has ended.
// A string body is sent as is. `expired` runs when this reply ends the session and returns what to resume with.
export async function post(path, body, signal, expired, isObsolete = () => false) {
  const started = session.generation;
  const response = await fetch(path, { ...json("POST", body), signal });
  if (session.generation !== started || signal?.aborted || isObsolete()) return null;
  if (response.status === 401) {
    resume = expired ? { href: location.href, value: expired() } : null;
    flag(false);
    show("signin", ENDED);
    return null;
  }
  return response;
}

// Waits for the Retry-After of a 503, capped at 5 s.
function retryAfter(response, signal) {
  const ms = Math.min(Number(response.headers.get("retry-after")) || 1, 5) * 1000;
  return new Promise((done) => {
    const timer = setTimeout(done, ms);
    signal.addEventListener("abort", () => (clearTimeout(timer), done()), { once: true });
  });
}

// Resolves to {data}, {error: {status, message}}, or null when aborted or the session changed.
// One 503 is retried after its Retry-After.
export async function request(path, text, signal, expired, isObsolete = () => false) {
  const started = session.generation;
  const stale = () => signal.aborted || session.generation !== started || isObsolete();
  const send = () => post(path, text, signal, expired, isObsolete);
  try {
    let response = await send();
    if (stale()) return null;
    if (response?.status === 503) {
      await retryAfter(response, signal);
      response = stale() ? null : await send();
    }
    if (!response || stale()) return null;
    const result = response.ok
      ? { data: parseExact(await response.text()) }
      : { error: { status: response.status, message: await response.json().then((b) => b?.error || "", () => "") } };
    return stale() ? null : result;
  } catch (e) {
    if (!stale()) throw e;
    return null;
  }
}

// Sets the nav count from a plain fetch, so a 401 here never ends the session. One 503
// is retried, as in `request`. Any other failure counts 0.
export async function countAlerts(signal) {
  const send = () => fetch("/api/alerts", { ...json("POST", "{}"), signal });
  const n = await send()
    .then((r) => (r.status === 503 ? retryAfter(r, signal).then(send) : r))
    .then((r) => (r.ok ? r.json() : { monitors: [] }))
    .then((body) => needAttention(body.monitors))
    .catch(() => 0);
  if (!signal.aborted) nav.attention = n;
}
