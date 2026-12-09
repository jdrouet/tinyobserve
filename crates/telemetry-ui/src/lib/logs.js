export const ROW_CAP = 5000;
export const NETWORK_ERROR = "Can't reach tinyobserve. Check your connection, then try again.";
export const TZ = Intl.DateTimeFormat().resolvedOptions().timeZone;
export const DEFAULTS = { text: "", range: "1h", from: "", to: "", service: "", severity: "", attributes: "" };

const RANGES = { "15m": 900, "1h": 3600, "6h": 21600, "24h": 86400, "7d": 604800, "31d": 2678400 };
const MAX_RANGE = 31 * 86400 * 1000;
const SEVERITIES = [[21, "FATAL"], [17, "ERROR"], [13, "WARN"], [9, "INFO"], [5, "DEBUG"], [1, "TRACE"]];
export const SEVERITY_VALUES = ["trace", "debug", "info", "warn", "error", "fatal"];
const LOCAL_TIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d{1,3})?)?$/;
const SEARCH_SLOW = "The search took too long. Try a shorter time range or add a filter.";
export const BUSY_SENTENCES = {
  "search timed out": SEARCH_SLOW,
  "storage read timed out": SEARCH_SLOW,
  "too many requests in flight": "The server is busy with other searches. Try again in a moment.",
  "query timed out": "The query took too long. Try a shorter time range, a larger step or a filter.",
  "storage is not available":
    "The storage is not available. Check that tinyobserve is running correctly, then try again.",
};

// The local wall-clock time as an ISO string: its UTC fields are the local ones.
const iso = (date) => new Date(date - date.getTimezoneOffset() * 60000).toISOString();
const clock = (date) => iso(date).slice(11, 23);
const day = (date) => iso(date).slice(0, 10);

export function rowTime(date, wide) {
  if (wide) return day(date) + " " + clock(date);
  const today = day(date) === day(new Date());
  return (today ? "" : day(date).slice(5) + " ") + clock(date);
}

export function millis(nanos) {
  return Number(BigInt(nanos) / 1000000n);
}

export function utc(nanos) {
  const whole = new Date(millis(nanos)).toISOString().slice(0, 19);
  return whole + "." + String(BigInt(nanos) % 1000000000n).padStart(9, "0") + "Z";
}

export function local(ms) {
  return iso(new Date(ms)).slice(0, 19);
}

export function severity(log) {
  const number = log.severity_number;
  if (number < 1) return [(log.severity_text || "UNSET").toUpperCase().slice(0, 5), "debug"];
  const label = (SEVERITIES.find(([from]) => number >= from) || SEVERITIES[0])[1];
  return [label, label === "TRACE" ? "debug" : label.toLowerCase()];
}

export function failure({ status, message }, noun = "search") {
  if (status === 503 && BUSY_SENTENCES[message]) return BUSY_SENTENCES[message];
  if (status === 400) return `The server refused the ${noun}: ${message}.`;
  return `The server could not run the ${noun}. Check the tinyobserve logs, then try again.`;
}

export function between(startNano, endNano) {
  const start = new Date(millis(startNano));
  const end = new Date(millis(endNano));
  const hm = (date) => clock(date).slice(0, 5);
  return day(start) === day(end) && day(end) === day(new Date())
    ? `${hm(start)} and ${hm(end)} today`
    : `${day(start)} ${hm(start)} and ${day(end)} ${hm(end)}`;
}

export function typed(text) {
  if (text === "true" || text === "false") return text === "true";
  if (/^-?\d+$/.test(text)) {
    const int = BigInt(text);
    return BigInt.asIntN(64, int) === int ? int : Number(text);
  }
  if (/^-?\d+(\.\d+)?(e[+-]?\d+)?$/i.test(text) && Number.isFinite(Number(text))) return Number(text);
  const quoted = /^"(.*)"$/.exec(text);
  return quoted ? quoted[1] : text;
}

export function parseAttrs(text) {
  const attrs = Object.create(null);
  const lines = text.split("\n");
  for (let i = 0; i < lines.length; i++) {
    if (!lines[i].trim()) continue;
    const q = /^\s*"((?:[^"\\]|\\.)*)"\s*=(.*)$/s.exec(lines[i]);
    const at = lines[i].indexOf("=");
    const key = q ? q[1].replace(/\\(.)/g, "$1") : at < 0 ? "" : lines[i].slice(0, at).trim();
    if (!key) return { error: i + 1 };
    attrs[key] = typed((q ? q[2] : lines[i].slice(at + 1)).trim());
  }
  return { attrs };
}

// A key is quoted when its bare form would not read back.
export function keyText(key) {
  return /^\s|^"|=|\s$/.test(key) ? `"${key.replace(/["\\]/g, "\\$&")}"` : key;
}

export function pretty(value) {
  return typeof value === "string" ? value : jsonText(value, 2);
}

export function entries(object) {
  return Object.keys(object || {})
    .sort()
    .map((key) => [key, object[key]]);
}

export const realId = (id, size) => new RegExp(`^[0-9a-f]{${size}}$`, "i").test(id) && !/^0+$/.test(id);

// A BigInt is an Int and a Number is a Double: a whole Double keeps its ".0".
export function scalarText(v) {
  return typeof v === "number" && /^-?\d+$/.test(String(v)) ? `${v}.0` : String(v);
}

// JSON.stringify cannot write a BigInt, so the attributes member is written by hand.
export function encode(body) {
  const { attributes, ...rest } = body;
  const json = JSON.stringify(rest);
  if (!attributes) return json;
  const text = (v) => (typeof v === "bigint" || Number.isFinite(v) ? scalarText(v) : JSON.stringify(v));
  const members = Object.entries(attributes).map(([k, v]) => `${JSON.stringify(k)}:${text(v)}`);
  return `${json.slice(0, -1)}${json === "{}" ? "" : ","}"attributes":{${members.join(",")}}}`;
}

// With reviver source text an integer literal is an Int (BigInt). Without it we keep the Number.
export const SOURCE_TEXT = JSON.parse("1", (k, v, c) => c?.source === "1");
const SOURCES = new WeakMap();

export function parseExact(text) {
  return JSON.parse(text, function (key, v, c) {
    if (/^-?\d+$/.test(c?.source ?? "")) {
      if (!SOURCES.has(this)) SOURCES.set(this, new Map());
      SOURCES.get(this).set(key, c.source);
    }
    return v;
  });
}

// Writes BigInts as exact digits. Without JSON.rawJSON, values were already rounded when parsed.
export function jsonText(value, space) {
  const raw = JSON.rawJSON ? (x) => JSON.rawJSON(String(x)) : Number;
  return JSON.stringify(value, (k, v) => (typeof v === "bigint" ? raw(v) : v), space);
}

export function exact(holder, key) {
  const n = holder[key];
  if (n !== null && typeof n === "object") return exactKeys(n);
  if (typeof n !== "number") return;
  const source = SOURCES.get(holder)?.get(key);
  if (source) holder[key] = BigInt(source);
  else if (!SOURCE_TEXT) {
    const t = typed(String(n));
    if (typeof t === "bigint") holder[key] = t;
  }
}

export function exactKeys(...objects) {
  for (const o of objects) for (const k of Object.keys(o ?? {})) exact(o, k);
}

export function reviveLogs(data) {
  for (const log of data.logs) {
    exact(log, "body");
    exactKeys(log.attributes, log.resource_attributes);
  }
}

// `attr` keeps the plain key=value rule for saved URLs; quoted-key lines go to `qattr`.
export function addAttr(params, line) {
  params.append(/^\s*"/.test(line) ? "qattr" : "attr", line);
}

function attrLines(text) {
  return text.split("\n").map((line) => line.trim()).filter(Boolean);
}

export function activeCount(filters) {
  return (filters.service.trim() ? 1 : 0) + (filters.severity ? 1 : 0) + attrLines(filters.attributes).length;
}

export function rangeParams(filters) {
  const params = new URLSearchParams({ range: filters.range });
  if (filters.range === "custom") {
    params.set("from", filters.from);
    params.set("to", filters.to);
  }
  return params;
}

export function snapshot(filters) {
  const params = rangeParams(filters);
  if (filters.service.trim()) params.set("service", filters.service.trim());
  if (filters.severity) params.set("severity", filters.severity);
  if (filters.text) params.set("text", filters.text);
  for (const line of attrLines(filters.attributes)) addAttr(params, line);
  return params;
}

// Components are checked apart from the time zone, so a time inside a DST gap stays valid.
function calendarOk(value) {
  const [year, month, dayOfMonth, hour, minute, second = 0] = value.match(/\d+/g).map(Number);
  const length = new Date(Date.UTC(year, month, 0)).getUTCDate();
  return year >= 1 && month >= 1 && month <= 12 && dayOfMonth >= 1 && dayOfMonth <= length && hour < 24 && minute < 60 && second < 60;
}

export function readUrl(search) {
  const params = new URLSearchParams(search);
  const filters = { ...DEFAULTS };
  const range = params.get("range");
  if (range === "custom" || Object.hasOwn(RANGES, range)) filters.range = range;
  for (const id of ["from", "to"]) {
    const value = params.get(id);
    if (LOCAL_TIME.test(value) && calendarOk(value) && !Number.isNaN(new Date(value).getTime())) filters[id] = value;
  }
  if (filters.range === "custom" && check({ ...filters, attributes: "" }, 0).errors) {
    filters.range = "1h";
    filters.from = filters.to = "";
  }
  const severityValue = params.get("severity");
  if (SEVERITY_VALUES.includes(severityValue)) filters.severity = severityValue;
  filters.service = params.get("service") ?? "";
  filters.text = params.get("text") ?? "";
  const attrs = [];
  for (const [name, line] of params) {
    const at = line.indexOf("=");
    const legacy = name === "attr" && /^\s*"/.test(line) && at >= 0;
    if (legacy) attrs.push(keyText(line.slice(0, at).trim()) + line.slice(at));
    else if (name === "attr" || name === "qattr") attrs.push(line);
  }
  filters.attributes = attrs.filter((line) => !parseAttrs(line).error).join("\n");
  return filters;
}

// Returns the field errors, or the request body with the window it covers in ms.
export function check(filters, now) {
  const errors = {};
  let start;
  let end;
  if (filters.range === "custom") {
    const { from, to } = filters;
    if (!from) errors.from = "Error: Enter a date and time.";
    if (!to) errors.to = "Error: Enter a date and time.";
    if (from && to) {
      [start, end] = [new Date(from).getTime(), new Date(to).getTime()];
      if (!(start < end)) errors.to = "Error: To must be after From.";
      else if (end - start > MAX_RANGE) errors.to = "Error: The range can be at most 31 days.";
    }
  } else {
    end = now;
    start = end - (RANGES[filters.range] || RANGES["1h"]) * 1000;
  }
  const parsed = parseAttrs(filters.attributes);
  if (parsed.error) errors.attributes = `Error: Line ${parsed.error} needs the form key=value.`;
  if (Object.keys(errors).length) return { errors };

  const nanos = (ms) => (BigInt(ms) * 1000000n).toString();
  const body = { start_unix_nano: nanos(start), end_unix_nano: nanos(end) };
  if (filters.service.trim()) body.service = filters.service.trim();
  if (filters.severity) body.min_severity = filters.severity;
  if (filters.text) body.text = filters.text;
  if (Object.keys(parsed.attrs).length) body.attributes = parsed.attrs;
  return { body, window: [start, end] };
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

export const traceHref = (log, range) =>
  realId(log.trace_id, 32) ? `/traces/${log.trace_id}?${range}${realId(log.span_id, 16) ? "&span=" + log.span_id : ""}` : "";
