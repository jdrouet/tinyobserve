const FLAG = "tinyobserve.signedIn";
const ENDED = "Your session has ended. Enter the token again.";

export const session = $state({ view: "checking", notice: "", failure: "network", generation: 0 });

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
  return { method, headers: { "content-type": "application/json" }, body: JSON.stringify(body) };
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
  if (session.generation !== started) return true;
  if (!ok) return false;
  flag(false);
  show("signin", "You are signed out.");
  return true;
}

// Resolves to the response, or null when the reply is stale or the session has ended.
export async function post(path, body) {
  const started = session.generation;
  const response = await fetch(path, json("POST", body));
  if (session.generation !== started) return null;
  if (response.status === 401) {
    flag(false);
    show("signin", ENDED);
    return null;
  }
  return response;
}
