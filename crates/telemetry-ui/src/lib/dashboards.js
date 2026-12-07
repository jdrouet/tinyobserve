import { DEFAULTS, addAttr, entries, keyText, millis, rangeParams, readUrl, rowTime, scalarText, severity, snapshot, jsonText, typed, utc } from "./logs.js";
import { AGG, fmt } from "./metrics.js";

export const UNITS_WAIT_MS = 1500;
export const TEXT = {
  timeseries: ["Loading chart…", "No data", "Can't load this chart"],
  value: ["Loading value…", "No data", "Can't load this value"],
  logs: ["Loading logs…", "No logs found", "Can't load these logs"],
};
export const LEVELS = { ok: ["ok", "OK"], warn: ["warn", "Warning"], critical: ["error", "Critical"] };
export const LAST = { "15m": "last 15 minutes", "1h": "last 1 hour", "6h": "last 6 hours", "24h": "last 24 hours", "7d": "last 7 days", "31d": "last 31 days" };

export const nanos = (ms) => (BigInt(ms) * 1000000n).toString();
export const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
export const aggName = (aggregation) => (typeof aggregation === "object" ? `quantile ${aggregation.quantile}` : AGG[aggregation]);

export function heading({ title, kind, query: q }) {
  if (title) return title;
  if (kind === "logs") return q.service ? `Logs from ${q.service}` : "Logs";
  return `${q.metric}, ${aggName(q.aggregation)}`;
}

// A missing or invalid range falls back to the Dashboard's own. A var that is not listed selects the first value.
export function readDashboardUrl(search, dash) {
  const read = readUrl(search);
  const own = read.range === new URLSearchParams(search).get("range");
  const form = { ...DEFAULTS, range: own ? read.range : dash.range };
  if (own && form.range === "custom") [form.from, form.to] = [read.from, read.to];
  const want = new URLSearchParams(search).get("var");
  return { form, index: Math.max(dash.variable?.values.findIndex((v) => String(v) === want) ?? 0, 0) };
}

export function dashboardParams({ name, form, index }, variable) {
  const params = new URLSearchParams({ name });
  for (const [key, value] of rangeParams(form)) params.set(key, value);
  if (variable) params.set("var", String(variable.values[index]));
  return params;
}

const attrLine = (key, v) => `${keyText(key)}=${typeof v === "string" ? (typed(v) !== v || v.trim() !== v ? `"${v}"` : v) : scalarText(v)}`;

export function logsHref(form, q) {
  const params = snapshot({ ...form, service: q.service ?? "", severity: q.min_severity ?? "", text: q.text ?? "", attributes: "" });
  for (const [k, v] of Object.entries(q.attributes ?? {})) addAttr(params, attrLine(k, v));
  return "/?" + params;
}

export function filtered(query, variable, index) {
  if (!variable) return query;
  return { ...query, attributes: { ...query.attributes, [variable.attribute]: variable.values[index] } };
}

export function levelOf(v, t) {
  if (!t || v === null) return "";
  const crossed = (limit) => limit != null && (t.worse === "lower" ? v <= limit : v >= limit);
  return crossed(t.critical) ? "critical" : crossed(t.warn) ? "warn" : "ok";
}

export function tileText(v) {
  const n = Math.round(v);
  return Math.abs(v) >= 1e3 && Math.abs(n) < 1e4 ? String(n) : fmt(v, "");
}

export function logRow(log) {
  const [word, cls] = severity(log);
  const service = log.resource_attributes?.["service.name"];
  const body = log.body;
  return {
    log,
    word,
    cls,
    date: new Date(millis(log.time_unix_nano)),
    service: service === undefined ? "(no service)" : String(service),
    noService: service === undefined,
    msg: body === null ? "(no message)" : (typeof body === "string" ? body : jsonText(body)).replace(/\s*[\r\n]+\s*/g, " "),
  };
}

const stamp = (n) => `${rowTime(new Date(millis(n)), true)} (${utc(n)})`;

export function logGroups(log) {
  const info = [["Time", stamp(log.time_unix_nano)]];
  if (log.observed_time_unix_nano !== "0") info.push(["Observed time", stamp(log.observed_time_unix_nano)]);
  info.push(["Severity", `${log.severity_text} (${log.severity_number})`]);
  if (log.scope_name || log.scope_version) info.push(["Scope", `${log.scope_name} ${log.scope_version}`.trim()]);
  if (log.trace_id) info.push(["Trace ID", log.trace_id, true]);
  if (log.span_id) info.push(["Span ID", log.span_id]);
  if (log.flags) info.push(["Flags", log.flags]);
  return [["Log attributes", entries(log.attributes)], ["Resource attributes", entries(log.resource_attributes)], ["Details", info]];
}
