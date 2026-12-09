// Hand-written OTLP protobuf bodies, byte-identical to what prost encodes.
const SEC = 1_000_000_000n;
const MIN = 60n * SEC;
const NONE = new Uint8Array();
const text = new TextEncoder();

const cat = (parts) => Uint8Array.from(parts.flatMap((part) => [...part]));

function varint(value) {
  let n = BigInt.asUintN(64, BigInt(value));
  const out = [];
  while (n >= 0x80n) {
    out.push(Number(n & 0x7fn) | 0x80);
    n >>= 7n;
  }
  out.push(Number(n));
  return Uint8Array.from(out);
}

const tag = (field, wire) => varint((field << 3) | wire);

function eight(field, write) {
  const view = new DataView(new ArrayBuffer(8));
  write(view);
  return cat([tag(field, 1), new Uint8Array(view.buffer)]);
}

const fixed64 = (field, value) =>
  value === 0n ? NONE : eight(field, (view) => view.setBigUint64(0, value, true));
const double = (field, value) => eight(field, (view) => view.setFloat64(0, value, true));
const varintField = (field, value) => cat([tag(field, 0), varint(value)]);
const bytes = (field, payload) => cat([tag(field, 2), varint(payload.length), payload]);
const string = (field, value) => (value === "" ? NONE : bytes(field, text.encode(value)));
const message = (field, parts) => bytes(field, cat(parts));

// A oneof member is written even when it holds the default value.
function anyValue(value) {
  if (typeof value === "string") return bytes(1, text.encode(value));
  if (typeof value === "bigint") return varintField(3, value);
  if (value instanceof Uint8Array) return bytes(7, value);
  if (Array.isArray(value)) return message(5, value.map((item) => message(1, [anyValue(item)])));
  if (value.kv) return message(6, attributes(1, value.kv));
  return double(4, value.double);
}

const dbl = (double) => ({ double });

const attributes = (field, list) =>
  list.map(([name, value]) =>
    message(field, [string(1, name), message(2, [anyValue(value)])]),
  );

const resourceEntry = (env, extra = [], service = "checkout") => (items) =>
  message(1, [
    message(1, attributes(1, [
      ["service.name", service],
      ["deployment.environment", env],
      ...extra,
    ])),
    message(2, items.map((item) => bytes(2, item))),
  ]);

const logRecord = (time, severity, severityText, body, attrs) =>
  cat([
    fixed64(1, time),
    varintField(2, severity),
    string(3, severityText),
    message(5, [anyValue(body)]),
    ...attributes(6, attrs),
  ]);

function logsFor(now, env, parity) {
  const records = [];
  for (let i = 1n; i <= 150n; i++) {
    if (i % 2n !== BigInt(parity)) continue;
    const time = now - MIN - (150n - i) * 5n * SEC;
    records.push(logRecord(time, 9, "INFO", `order ${i} placed`, []));
  }
  const error = (n, body, flag, extra = []) =>
    logRecord(now - (BigInt(n) + 1n) * MIN, 17, "ERROR", `${body} (${env})`, [
      ["flag=checkout.v2", flag],
      ...extra,
    ]);
  for (let n = 0; n < 3; n++) records.push(error(n, "payment declined", " on "));
  const id = 9_007_199_254_740_992n + (parity === 1 ? 1n : 0n);
  records.push(
    error(3, "card expired", "on", [
      ['"tier"', "gold"],
      ["order.id", id],
      ["ratio", dbl(1.0)],
      ["tiny", dbl(1e-7)],
      ["note", '"rush" order "x"'],
    ]),
  );
  if (parity === 1) {
    records.push(error(4, "tiny as text", "on", [["order.id", id], ["tiny", "1e-7"]]));
  }
  const production = parity === 1;
  const ints = [
    ["body.kind", "int"],
    ["order.id", id],
  ];
  records.push(
    logRecord(now - 6n * MIN, 9, "INFO", production ? 9_007_199_254_741_001n : 9_007_199_254_740_999n, [
      ...ints,
      ["ids", [9_007_199_254_740_995n]],
    ]),
  );
  if (production) {
    records.push(logRecord(now - 7n * MIN, 9, "INFO", { kv: [["n", 9_007_199_254_740_995n]] }, ints));
  }
  return resourceEntry(env, [["build.id", id]])(records);
}

// A second, smaller service: 6 INFO, 4 WARN and 2 ERROR logs, none matching the checkout filters.
function billingLogs(now) {
  const severities = [
    ...Array(6).fill([9, "INFO"]),
    ...Array(4).fill([13, "WARN"]),
    ...Array(2).fill([17, "ERROR"]),
  ];
  const records = severities.map(([number, name], k) =>
    logRecord(now - 90n * SEC - BigInt(k) * 40n * SEC, number, name, `invoice ${k} sent`, []),
  );
  return resourceEntry("production", [], "billing")(records);
}

export function logsBatch(now) {
  return cat([logsFor(now, "production", 1), logsFor(now, "staging", 0), billingLogs(now)]);
}

export const SEEDED_TRACE_ID = "5eed".repeat(8);
const hexBytes = (hex) => Uint8Array.from(hex.match(/../g), (h) => parseInt(h, 16));

// One server span, so the MCP trace tools read a known trace.
export function tracesBatch(now) {
  const start = now - 2n * MIN;
  const span = cat([
    bytes(1, hexBytes(SEEDED_TRACE_ID)),
    bytes(2, hexBytes("5eed".repeat(4))),
    string(5, "seeded span"),
    varintField(6, 2),
    fixed64(7, start),
    fixed64(8, start + SEC),
    ...attributes(9, [
      ["order.id", 9_007_199_254_740_993n],
      ["order", { kv: [["id", 9_007_199_254_740_993n]] }],
    ]),
    message(11, [
      fixed64(1, start + SEC / 2n),
      string(2, "checkpoint"),
      ...attributes(3, [["order.id", 9_007_199_254_740_993n]]),
    ]),
    message(13, [
      bytes(1, hexBytes("1".repeat(32))),
      bytes(2, hexBytes("1".repeat(16))),
      ...attributes(4, [["order.id", 9_007_199_254_740_993n]]),
    ]),
  ]);
  return resourceEntry("production", [["build.id", 9_007_199_254_740_993n]])([span]);
}

const point = (time, attrs, value) =>
  cat([fixed64(3, time), double(4, value), ...attributes(7, attrs)]);

const gauge = (name, unit, points) =>
  cat([string(1, name), string(3, unit), message(5, points.map((p) => bytes(1, p)))]);

// A monotonic cumulative Sum: OTLP Metric.sum holds data_points, aggregation_temporality (2 is cumulative) and is_monotonic.
const counter = (name, unit, points) =>
  cat([
    string(1, name),
    string(3, unit),
    message(7, [...points.map((p) => bytes(1, p)), varintField(2, 2), varintField(3, 1)]),
  ]);

export function metricsBatch(now) {
  const minutes = [];
  for (let m = 55n; m >= 1n; m--) minutes.push(now - m * MIN);
  const latency = (route, value) =>
    gauge("checkout.latency", "s", minutes.map((t) => point(t, [["http.route", route]], value)));
  const tagged = (name, attrs) => gauge(name, "1", minutes.map((t) => point(t, attrs, 1.0)));
  const flagged = (flag, id, extra = []) =>
    tagged("checkout.flagged", [
      ["flag=checkout.v2", flag],
      ["order.id", id],
      ...extra,
    ]);
  const wide = tagged(
    "checkout.wide",
    Array.from({ length: 52 }, (_, i) => [`k${String(i).padStart(2, "0")}`, "v"]),
  );
  const ratio = (value) => tagged("checkout.ratio", [["ratio", value]]);
  const depth = gauge(
    "queue.depth",
    "1",
    [1, 2, 3, 4, 5, 6, 7, 8, 9].flatMap((q) =>
      minutes.map((t) => point(t, [["queue", `q${q}`]], q)),
    ),
  );
  const at = (value) => minutes.map((t) => point(t, [], value));
  const quantiles = [
    [0.5, 0.002],
    [0.75, 0.003],
    [0.95, 0.004],
    [0.99, 0.008],
  ];
  const gc = cat([
    string(1, "go_gc_duration_seconds"),
    string(3, "s"),
    message(11, minutes.map((t, i) => {
      const n = i + 1;
      return bytes(
        1,
        cat([
          fixed64(2, now - 56n * MIN),
          fixed64(3, t),
          fixed64(4, BigInt(100 * n)),
          double(5, 0.5 * n),
          ...quantiles.map(([q, v]) => bytes(6, cat([double(1, q), double(2, v)]))),
          ...attributes(7, [["gc.phase", "mark"]]),
        ]),
      );
    })),
  ]);
  return cat([
    resourceEntry("production")([
      latency("/pay", 0.2),
      depth,
      gc,
      flagged("on", 9_007_199_254_740_993n, [
        ["ids", [9_007_199_254_740_995n]],
        ["digest", hexBytes("ab01")],
        ["blob", new Uint8Array()],
        ["note", ""],
      ]),
      ratio(dbl(1.0)),
      wide,
      gauge("checkout.size", "By", at(2048)),
      gauge("checkout.mixed", "s", at(1)),
      counter("jobs.completed", "1", at(5)),
    ]),
    resourceEntry("staging")([
      latency("/cart", 0.8),
      flagged("off", 9_007_199_254_740_992n),
      ratio(1n),
      gauge("checkout.size", "KiBy", at(2)),
      counter("checkout.mixed", "s", at(3)),
    ]),
  ]);
}
