import { attrLine, logsHref } from "./dashboards.js";
import { DEFAULTS, exact, local, millis, parseAttrs, parseExact, snapshot } from "./logs.js";
import { STEP_OPTIONS, buildQuery } from "./metrics.js";
import { request } from "./session.svelte.js";

export const loadAlerts = (signal) => request("/api/alerts", "{}", signal);

// History entry of the Alerts page to the Alert row opened from it, so Back can refocus that row.
export const opened = new Map();

const rank = (m) => (m.alerts.some((a) => a.state === "firing") ? 0 : m.alerts.some((a) => a.state === "no_data") ? 1 : 2);

function newest(a, b) {
  const [x, y] = [BigInt(a.since_unix_nano), BigInt(b.since_unix_nano)];
  return x < y ? 1 : x > y ? -1 : 0;
}

export const sortMonitors = (monitors) => [...monitors].sort((a, b) => rank(a) - rank(b));

export const openAlerts = (m) =>
  m.alerts.filter((a) => a.state !== "ok").sort((a, b) => (a.state === b.state ? newest(a, b) : a.state === "firing" ? -1 : 1));

export const okAlerts = (m) => m.alerts.filter((a) => a.state === "ok").sort(newest);

export function condition({ query: q, condition: c, for: checks }) {
  const by = q.by.length ? ` by ${q.by.join(", ")}` : "";
  const where = Object.entries(q.attributes);
  const filters = where.length ? ` where ${where.map(([k, v]) => `${k}=${v}`).join(", ")}` : "";
  const tail = `${checks > 1 ? ` for ${checks} checks` : ""}${by}${filters}`;
  if (q.signal === "metrics") {
    const agg = typeof q.aggregation === "object" ? `quantile ${q.aggregation.quantile}` : q.aggregation;
    return `${agg} ${q.metric} ${c.comparison} ${c.threshold}${tail}`;
  }
  const from = q.service ? ` from ${q.service}` : "";
  const level = q.min_severity ? ` at ${q.min_severity.toUpperCase()} or above` : "";
  const text = q.text ? ` containing "${q.text}"` : "";
  return `logs${from}${level}${text} ${c.comparison} ${c.threshold} per ${q.step_secs} s Step${tail}`;
}

export function settings(m) {
  const noData = m.query.signal === "metrics" ? ` · No data alert ${m.no_data ? "on" : "off"}` : "";
  const notifies = m.connectors.length ? `Notifies ${m.connectors.join(", ")}` : "No Connector";
  return `Every ${m.interval_secs} s · Step ${m.query.step_secs} s${noData} · ${notifies}`;
}

function double(v) {
  const view = new DataView(new ArrayBuffer(8));
  view.setBigUint64(0, BigInt("0x" + v));
  return view.getFloat64(0);
}

function text(t) {
  if (t === null) return "(none)";
  const [tag, v] = Object.entries(t)[0];
  if (tag === "i") {
    exact(t, "i");
    return String(t.i);
  }
  if (tag === "d") return String(double(v));
  if (tag === "empty") return "";
  if (tag === "a") return `[${v.map(text).join(", ")}]`;
  if (tag === "kv") return `{${v.map(([k, x]) => `${k}=${text(x)}`).join(", ")}}`;
  return String(v);
}

export function groupText(group) {
  const pairs = Object.entries(parseExact(group));
  return pairs.length ? pairs.map(([k, t]) => `${k}=${text(t)}`).join(", ") : "All data";
}

// The value an attribute line can carry, or undefined when the group label has none.
function scalar(t) {
  if (t === null) return undefined;
  const [tag, v] = Object.entries(t)[0];
  if (tag === "s" || tag === "bool") return v;
  if (tag === "i") return (exact(t, "i"), BigInt(t.i));
  if (tag === "d") return Number.isFinite(double(v)) ? double(v) : undefined;
  return undefined;
}

const DAY = 86400000;

// The Logs or Metrics link for an Alert. `missing` always ends the query: empty means "opened from an Alert".
export function alertHref(m, a, now) {
  const q = m.query;
  const items = [];
  const attributes = { ...q.attributes };
  for (const [key, t] of Object.entries(parseExact(a.group))) {
    const v = scalar(t);
    if (v === undefined) items.push(`${key}=${text(t)}`);
    else attributes[key] = v;
  }
  for (const [key, v] of Object.entries(attributes)) {
    const line = attrLine(key, v);
    if (line.includes("\n") || parseAttrs(line).attrs?.[key] !== v) {
      items.push(`${key}=${v}`);
      delete attributes[key];
    }
  }
  const wanted = Math.min(millis(a.since_unix_nano), now) - 30 * 60000;
  const from = Math.max(wanted, now - 31 * DAY);
  if (from > wanted) items.push(`data before ${local(from).replace("T", " ")}`);
  const range = { ...DEFAULTS, range: "custom", from: local(from), to: local(now) };
  let base;
  if (q.signal !== "metrics") {
    base = logsHref(range, { ...q, attributes });
  } else {
    const quantile = typeof q.aggregation === "object";
    const form = {
      ...range,
      attributes: Object.entries(attributes).map(([k, v]) => attrLine(k, v)).join("\n"),
      name: q.metric,
      agg: quantile ? "quantile" : q.aggregation,
      quantile: quantile ? String(q.aggregation.quantile) : "",
      step: STEP_OPTIONS.some(([s]) => s === q.step_secs) ? String(q.step_secs) : "0",
      by: "",
    };
    const stepItem = `Step ${q.step_secs} s`;
    if (form.step === "0") items.push(stepItem);
    let built = buildQuery(form, now);
    if (built.errors?.step && form.step !== "0") {
      form.step = "0";
      items.push(stepItem);
      built = buildQuery(form, now);
    }
    if (built.errors) {
      const label = (key) => (key === "name" ? `Metric "${q.metric}"` : key === "from" || key === "to" ? "Range" : key);
      items.push(...new Set(Object.keys(built.errors).map(label)));
      const params = snapshot(form);
      params.set("name", form.name);
      params.set("agg", form.agg);
      if (quantile) params.set("quantile", form.quantile);
      if (form.step !== "0") params.set("step", form.step);
      base = "/metrics?" + params;
    } else {
      base = "/metrics?" + built.params;
    }
  }
  return `${base}&${new URLSearchParams({ missing: items.join("; ") })}`;
}

const unit = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

function parts(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return [[s, "s", "second"]];
  if (s < 3600) return [[Math.floor(s / 60), "m", "minute"]];
  if (s < 86400) {
    const rest = Math.floor((s % 3600) / 60);
    return [[Math.floor(s / 3600), "h", "hour"], ...(rest ? [[rest, "m", "minute"]] : [])];
  }
  return [[Math.floor(s / 86400), "d", "day"]];
}

export const compact = (ms) => parts(ms).map(([n, short]) => n + short).join(" ");
export const spoken = (ms) => "for " + parts(ms).map(([n, , word]) => unit(n, word)).join(" ");

export function counts({ alerts }) {
  const n = (state) => alerts.filter((a) => a.state === state).length;
  return [[n("firing"), "firing"], [n("no_data"), "no data"], [n("ok"), "OK"]]
    .filter(([count]) => count)
    .map(([count, word]) => `${count} ${word}`)
    .join(" · ");
}
