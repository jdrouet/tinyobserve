import { BUSY_SENTENCES, check, readUrl, snapshot } from "./logs.js";

export const BAD_ID = "This link does not hold a valid trace ID. A trace ID is 32 hexadecimal characters.";
export const NOT_FOUND = "No spans are stored for this trace ID. It may be older than the retention period, or the ID may be wrong.";
const SLOW = "Opening the trace took too long. Try again in a moment.";
const MIN_MS = "Error: Enter a duration in milliseconds, 0 or more.";

// Results views by Kit historyIndex, and the trace entries whose previous entry is the results view.
export const trip = { lists: new Map(), eligible: new Set() };

// The duration in ms, 0 when empty, or null when it is not a number of 0 or more.
function minMs(text) {
  const trimmed = text.trim();
  const number = trimmed === "" ? 0 : Number(trimmed);
  return number >= 0 && Number.isFinite(number) ? number : null;
}

export function readTracesUrl(search) {
  const params = new URLSearchParams(search);
  const min = params.get("min_ms") ?? "";
  return {
    ...readUrl(search),
    text: "",
    severity: "",
    operation: params.get("operation")?.trim() ?? "",
    min_ms: minMs(min) === null ? "" : min,
    errors: params.get("errors") === "1",
  };
}

// Returns the field errors in page order, or the request body with the window it covers in ms.
export function tracesQuery(filters, now) {
  const found = check(filters, now);
  const ms = minMs(filters.min_ms);
  const all = { ...found.errors, ...(ms === null && { min_ms: MIN_MS }) };
  const errors = Object.fromEntries(["from", "to", "min_ms", "attributes"].filter((k) => all[k]).map((k) => [k, all[k]]));
  if (Object.keys(errors).length) return { errors };
  const body = { ...found.body, limit: 50 };
  if (filters.operation.trim()) body.operation = filters.operation.trim();
  if (ms) body.min_duration_nanos = String(Math.round(ms * 1e6));
  if (filters.errors) body.errors_only = true;
  return { body, window: found.window };
}

export function tracesParams(filters) {
  const params = snapshot(filters);
  if (filters.operation.trim()) params.set("operation", filters.operation.trim());
  if (filters.min_ms.trim()) params.set("min_ms", filters.min_ms.trim());
  if (filters.errors) params.set("errors", "1");
  return params;
}

// The trace ID a pathname names, decoded and lower-cased, or undefined.
export function traceIn(path) {
  const segment = /^\/traces\/([^/]+)$/.exec(path)?.[1];
  if (segment === undefined) return;
  try {
    return decodeURIComponent(segment).toLowerCase();
  } catch {
    return;
  }
}

// The time from `from` to `nanos`, 0 when it is earlier.
export function after(nanos, from) {
  const gap = BigInt(nanos) - from;
  return gap > 0n ? gap : 0n;
}

export const plural = (n) => `${n.toLocaleString("en-US")} span${n === 1 ? "" : "s"}`;

export function fmtDuration(value) {
  const n = BigInt(value);
  if (!n) return "0 ms";
  const secs = Number(n / 1000000000n);
  if (secs >= 3600) return `${Math.floor(secs / 3600)} h ${Math.floor((secs % 3600) / 60)} min`;
  if (secs >= 60) return `${Math.floor(secs / 60)} min ${secs % 60} s`;
  const units = [["s", 1e9], ["ms", 1e6], ["µs", 1e3], ["ns", 1]];
  let at = units.findIndex(([, size]) => n >= BigInt(size));
  const show = () => Number((Number(n) / units[at][1]).toPrecision(3));
  if (at < 0) at = 3;
  if (show() >= 1000 && at > 0) at--;
  return `${show()} ${units[at][0]}`;
}

export function traceFailure({ status, message }) {
  if (status === 404) return NOT_FOUND;
  if (status === 503 && ["query timed out", "storage read timed out"].includes(message)) return SLOW;
  if (status === 503 && BUSY_SENTENCES[message]) return BUSY_SENTENCES[message];
  if (status === 400) return `The server refused the request: ${message}.`;
  return "The server could not open the trace. Check the tinyobserve logs, then try again.";
}

// Nodes in span order, rows in tree order, the top-level nodes, and the node selected by default.
export function buildTree(spans) {
  const nodes = spans.map((span, i) => ({
    span,
    i,
    start: BigInt(span.start_time_unix_nano),
    depth: 0,
    parent: null,
    children: [],
    orphan: false,
  }));
  const byId = new Map();
  for (const n of nodes) if (!byId.has(n.span.span_id)) byId.set(n.span.span_id, n);
  const order = (a, b) => (a.start < b.start ? -1 : a.start > b.start ? 1 : a.i - b.i);
  const pending = new Map(nodes.map((n) => [n, []]));
  const tops = [];
  for (const n of nodes) {
    const id = n.span.parent_span_id;
    const root = /^0*$/.test(id);
    const parent = root ? null : byId.get(id);
    if (parent) pending.get(parent).push(n);
    else {
      n.orphan = !root;
      tops.push(n);
    }
  }
  const rows = [];
  const seen = new Set();
  const visit = (top) => {
    const stack = [top];
    while (stack.length) {
      const n = stack.pop();
      if (seen.has(n)) continue;
      seen.add(n);
      rows.push(n);
      const kids = pending.get(n).filter((c) => !seen.has(c)).sort(order);
      kids.forEach((c, k) => Object.assign(c, { parent: n, depth: n.depth + 1, pos: k + 1, size: kids.length }));
      n.children = kids;
      for (let k = kids.length - 1; k >= 0; k--) stack.push(kids[k]);
    }
  };
  tops.sort(order).forEach(visit);
  for (const n of nodes.slice().sort(order)) {
    if (seen.has(n)) continue;
    n.orphan = true;
    tops.push(n);
    visit(n);
  }
  tops.forEach((n, k) => Object.assign(n, { pos: k + 1, size: tops.length }));
  return { nodes, rows, tops, first: tops.find((n) => !n.orphan) || rows[0] };
}

// The rows shown, in tree order: a node's children follow it while `open` holds its index.
export function visible(nodes, open) {
  const out = [];
  const stack = nodes.slice().reverse();
  while (stack.length) {
    const n = stack.pop();
    out.push(n);
    if (open.has(n.i)) for (let k = n.children.length - 1; k >= 0; k--) stack.push(n.children[k]);
  }
  return out;
}
