import { jsonText, millis, rowTime } from "./logs.js";

export function utc(nanos) {
  const whole = new Date(millis(nanos)).toISOString().slice(0, 19);
  return whole + "." + String(BigInt(nanos) % 1000000000n).padStart(9, "0") + "Z";
}

export function pretty(value) {
  return typeof value === "string" ? value : jsonText(value, 2);
}

export function entries(object) {
  return Object.keys(object || {})
    .sort()
    .map((key) => [key, object[key]]);
}

const realId = (id, size) => new RegExp(`^[0-9a-f]{${size}}$`, "i").test(id) && !/^0+$/.test(id);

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

export const traceHref = (log, range) =>
  realId(log.trace_id, 32) ? `/traces/${log.trace_id}?${range}${realId(log.span_id, 16) ? "&span=" + log.span_id : ""}` : "";
