// Hand-written OTLP protobuf encoder for the stress test. Field numbers follow telemetry-otlp.

const bytes = (list) => Uint8Array.from(list);

function varint(n) {
  const out = [];
  while (n > 127) {
    out.push((n & 127) | 128);
    n = Math.floor(n / 128);
  }
  out.push(n);
  return bytes(out);
}

function littleEndian(size, write) {
  const v = new DataView(new ArrayBuffer(size));
  write(v);
  return new Uint8Array(v.buffer);
}

const fixed64 = (big) => littleEndian(8, (v) => v.setBigUint64(0, big, true));
const fixed32 = (n) => littleEndian(4, (v) => v.setUint32(0, n, true));
const double = (x) => littleEndian(8, (v) => v.setFloat64(0, x, true));

// Parts are Uint8Arrays: copying with set() keeps nested messages cheap to build.
function concat(parts) {
  let size = 0;
  for (const p of parts) size += p.length;
  const out = new Uint8Array(size);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const key = (field, wire) => varint(field * 8 + wire);
const vint = (field, n) => concat([key(field, 0), varint(n)]);
const f64 = (field, big) => concat([key(field, 1), fixed64(big)]);
const f32 = (field, n) => concat([key(field, 5), fixed32(n)]);
const dbl = (field, x) => concat([key(field, 1), double(x)]);
const lenDelim = (field, body) => concat([key(field, 2), varint(body.length), body]);
// Strings are ASCII: every generated name and text is.
const str = (field, s) => lenDelim(field, Uint8Array.from(s, (c) => c.charCodeAt(0)));

const keyValue = (k, v) => concat([str(1, k), lenDelim(2, str(1, v))]);
const attrs = (field, map) => concat(Object.entries(map).map(([k, v]) => lenDelim(field, keyValue(k, v))));
const resource = (map) => lenDelim(1, attrs(1, map));
const buffer = (body) => body.buffer;

// Placeholder timestamp: timestampOffsets finds each fixed64 holding it so a request can be patched in place.
export const SENTINEL = 0x5a5a5a5a5a5a5a5an;

export function timestampOffsets(buf) {
  const b = new Uint8Array(buf);
  const offsets = [];
  for (let i = b.indexOf(0x5a); i >= 0 && i + 8 <= b.length; i = b.indexOf(0x5a, i + 1)) {
    let j = 1;
    while (j < 8 && b[i + j] === 0x5a) j++;
    if (j === 8) {
      offsets.push(i);
      i += 7;
    }
  }
  return offsets;
}

const CUMULATIVE = 2;
const BOUNDS = [10, 50, 100, 500];

export function numberPoint(tsNs, value, labels) {
  return concat([f64(3, tsNs), dbl(4, value), attrs(7, labels)]);
}

export function histogramPoint(startNs, tsNs, base, labels) {
  const buckets = [1, 2, 3, 2, 1].map((w) => BigInt(base * w));
  const count = buckets.reduce((a, b) => a + b, 0n);
  return concat([
    f64(2, startNs),
    f64(3, tsNs),
    f64(4, count),
    dbl(5, Number(count) * 30),
    lenDelim(6, concat(buckets.map(fixed64))),
    lenDelim(7, concat(BOUNDS.map(double))),
    attrs(9, labels),
  ]);
}

const points = (list) => concat(list.map((p) => lenDelim(1, p)));
const metric = (name, unit, dataField, data) => lenDelim(2, concat([str(1, name), str(3, unit), lenDelim(dataField, data)]));

export const gauge = (name, list) => metric(name, '1', 5, points(list));
export const counter = (name, list) => metric(name, '1', 7, concat([points(list), vint(2, CUMULATIVE), vint(3, 1)]));
export const histogram = (name, list) => metric(name, 'ms', 9, concat([points(list), vint(2, CUMULATIVE)]));

// `hosts` is a list of { host, metrics } where metrics are already-encoded Metric messages.
export function metricsRequest(hosts) {
  return buffer(
    concat(
      hosts.map(({ host, metrics }) =>
        lenDelim(1, concat([resource({ 'host.name': host }), lenDelim(2, concat(metrics))])),
      ),
    ),
  );
}

export function logRecord(tsNs, severity, severityText, body, labels) {
  return concat([
    f64(1, tsNs),
    vint(2, severity),
    str(3, severityText),
    lenDelim(5, str(1, body)),
    attrs(6, labels),
    f32(8, 1),
    f64(11, tsNs),
  ]);
}

export function logsRequest(service, records) {
  const scope = lenDelim(2, concat(records.map((r) => lenDelim(2, r))));
  return buffer(lenDelim(1, concat([resource({ 'service.name': service }), scope])));
}
