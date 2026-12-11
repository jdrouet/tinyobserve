// Ramps OTLP ingest and API queries against tinyobserve. See stress/README.md for the knobs.
import http from 'k6/http';
import exec from 'k6/execution';
import { sleep } from 'k6';
import { Counter, Gauge, Trend } from 'k6/metrics';
import { SENTINEL, counter, gauge, histogram, histogramPoint, logRecord, logsRequest, metricsRequest, numberPoint, timestampOffsets } from './otlp.js';

const env = (name, fallback) => (__ENV[name] === undefined ? fallback : __ENV[name]);
const num = (name, fallback) => Number(env(name, fallback));

const DURATION = env('DURATION', '10m');
const INGEST_URL = env('INGEST_URL', 'http://localhost:4318');
const API_URL = env('API_URL', 'http://localhost:8080');
const INGEST_TOKEN = env('INGEST_TOKEN', '');
const API_TOKEN = env('API_TOKEN', '');

const HOSTS = num('HOSTS', 20);
const SERIES_PER_HOST = num('SERIES_PER_HOST', 10);
const HOSTS_PER_REQUEST = num('HOSTS_PER_REQUEST', 5);
const LOGS_PER_REQUEST = num('LOGS_PER_REQUEST', 300);
const LOG_SERVICES = num('LOG_SERVICES', 5);
const TEMPLATES = num('TEMPLATES', 4);
const REQUEST_TIMEOUT = env('REQUEST_TIMEOUT', '10s');
// A logs body pre-encoded by stress/logs-body.py, for batches too large to encode in k6.
const LOGS_BODY = __ENV.LOGS_BODY_FILE ? open(__ENV.LOGS_BODY_FILE, 'b') : null;

function template(buffer, units) {
  return { buffer, units, view: new DataView(buffer), offsets: timestampOffsets(buffer) };
}

// The nanosecond offset keeps two requests in the same millisecond distinct.
function stamp(t) {
  const now = BigInt(Date.now()) * 1000000n + BigInt(exec.scenario.iterationInTest % 1000000);
  for (const offset of t.offsets) t.view.setBigUint64(offset, now, true);
}

const SIGNALS = ['metrics', 'logs'];
const OUTCOMES = ['ok', 'shed', 'timeout', 'error'];

const ingestOutcome = new Counter('ingest_outcome');
const ingestLatency = new Trend('ingest_latency', true);
const ingestUnits = new Counter('ingest_units_accepted');
const queryOutcome = new Counter('query_outcome');
const queryLatency = new Trend('query_latency', true);
const verifyMetricGroups = new Gauge('verify_metric_groups_with_points');
const verifyLogRecords = new Gauge('verify_log_records_found');

// Thresholds only create the tagged sub-metrics in the summary: none of them aborts the run.
const thresholds = {};
for (const scenario of ['metrics_ingest', 'logs_ingest']) thresholds[`iteration_duration{scenario:${scenario}}`] = ['p(95)>=0'];
for (const signal of SIGNALS) {
  for (const outcome of OUTCOMES) {
    thresholds[`ingest_outcome{signal:${signal},outcome:${outcome}}`] = ['count>=0'];
    thresholds[`ingest_latency{signal:${signal},outcome:${outcome}}`] = ['p(95)<1000'];
  }
}
for (const query of ['metrics', 'logs']) {
  for (const outcome of OUTCOMES) {
    thresholds[`query_outcome{query:${query},outcome:${outcome}}`] = ['count>=0'];
    thresholds[`query_latency{query:${query},outcome:${outcome}}`] = ['p(95)<1000'];
  }
}

// Linear ramp from the start rate to the end rate (requests per second) over the whole duration.
function ingestScenario(exec_, prefix, startRate, endRate) {
  return {
    executor: 'ramping-arrival-rate',
    exec: exec_,
    startRate,
    timeUnit: '1s',
    preAllocatedVUs: num(`${prefix}_PREALLOCATED_VUS`, 50),
    maxVUs: num(`${prefix}_MAX_VUS`, 200),
    stages: [{ target: endRate, duration: DURATION }],
  };
}

export const options = {
  scenarios: {
    metrics_ingest: ingestScenario('metricsIngest', 'METRICS', num('METRICS_RATE_START', 1), num('METRICS_RATE_END', 100)),
    logs_ingest: ingestScenario('logsIngest', 'LOGS', num('LOGS_RATE_START', 1), num('LOGS_RATE_END', 100)),
    ...(num('QUERY_VUS', 3) > 0 && {
      queries: { executor: 'constant-vus', exec: 'queries', vus: num('QUERY_VUS', 3), duration: DURATION },
    }),
  },
  thresholds,
  summaryTrendStats: ['avg', 'min', 'med', 'p(90)', 'p(95)', 'p(99)', 'max'],
};

export function setup() {
  return { startMs: Date.now() };
}

function classify(res) {
  if (res.status === 200) return 'ok';
  if (res.status === 503) return 'shed';
  if (res.status === 0 && res.error_code === 1050) return 'timeout';
  return 'error';
}

function postIngest(signal, path, body, units) {
  const res = http.post(`${INGEST_URL}${path}`, body, {
    headers: { Authorization: `Bearer ${INGEST_TOKEN}`, 'Content-Type': 'application/x-protobuf' },
    timeout: REQUEST_TIMEOUT,
    tags: { signal },
  });
  const outcome = classify(res);
  const tags = { signal, outcome };
  ingestOutcome.add(1, tags);
  ingestLatency.add(res.timings.duration, tags);
  if (outcome === 'ok') ingestUnits.add(units, { signal });
}

function postApi(query, path, body) {
  const res = http.post(`${API_URL}${path}`, JSON.stringify(body), {
    headers: { Authorization: `Bearer ${API_TOKEN}`, 'Content-Type': 'application/json' },
    timeout: REQUEST_TIMEOUT,
    tags: { query },
  });
  const outcome = classify(res);
  queryOutcome.add(1, { query, outcome });
  queryLatency.add(res.timings.duration, { query, outcome });
  return res;
}

function metricsTemplate(startMs, t) {
  const startNs = BigInt(startMs) * 1000000n;
  const hosts = [];
  for (let h = 0; h < HOSTS_PER_REQUEST; h++) {
    const gauges = [];
    const counters = [];
    const histograms = [];
    for (let s = 0; s < SERIES_PER_HOST; s++) {
      const labels = { series: String(s) };
      gauges.push(numberPoint(SENTINEL, 50 + s, labels));
      counters.push(numberPoint(SENTINEL, 1000 * (s + 1), labels));
      histograms.push(histogramPoint(startNs, SENTINEL, s + 1, labels));
    }
    hosts.push({
      host: `stress-host-${(t * HOSTS_PER_REQUEST + h) % HOSTS}`,
      metrics: [gauge('stress.gauge', gauges), counter('stress.counter', counters), histogram('stress.histogram', histograms)],
    });
  }
  return template(metricsRequest(hosts), 3 * SERIES_PER_HOST * HOSTS_PER_REQUEST);
}

const SEVERITIES = [
  [5, 'DEBUG'],
  [9, 'INFO'],
  [13, 'WARN'],
  [17, 'ERROR'],
];

function logsTemplate(t) {
  const records = [];
  for (let i = 0; i < LOGS_PER_REQUEST; i++) {
    const [severity, text] = SEVERITIES[(t + i) % SEVERITIES.length];
    const body = `stress log ${t}-${i}: request handled for user ${i % 97} in ${i % 250} ms`;
    records.push(logRecord(SENTINEL, severity, text, body, { 'http.route': `/route/${i % 20}` }));
  }
  return template(logsRequest(`stress-svc-${t % LOG_SERVICES}`, records), LOGS_PER_REQUEST);
}

// Each VU encodes its templates on first use, so the iteration only patches timestamps in place.
let metricsTemplates;
let logsTemplates;

function pick(list) {
  const t = list[exec.scenario.iterationInTest % list.length];
  stamp(t);
  return t;
}

export function metricsIngest(data) {
  if (!metricsTemplates) metricsTemplates = Array.from({ length: TEMPLATES }, (_, t) => metricsTemplate(data.startMs, t));
  const t = pick(metricsTemplates);
  postIngest('metrics', '/v1/metrics', t.buffer, t.units);
}

export function logsIngest() {
  if (!logsTemplates) {
    logsTemplates = LOGS_BODY
      ? [template(LOGS_BODY.slice(0), LOGS_PER_REQUEST)]
      : Array.from({ length: TEMPLATES }, (_, t) => logsTemplate(t));
  }
  const t = pick(logsTemplates);
  postIngest('logs', '/v1/logs', t.buffer, t.units);
}

const FIFTEEN_MINUTES_NS = 15n * 60n * 1000000000n;

function range() {
  const end = BigInt(Date.now()) * 1000000n;
  return { start_unix_nano: String(end - FIFTEEN_MINUTES_NS), end_unix_nano: String(end) };
}

const metricsQuery = () => ({
  name: 'stress.gauge',
  ...range(),
  step_nanos: '60000000000',
  aggregation: 'avg',
  by: ['host.name'],
});

const logsSearch = () => ({ ...range(), service: 'stress-svc-0', limit: 100 });

export function queries() {
  postApi('metrics', '/api/metrics/query', metricsQuery());
  postApi('logs', '/api/logs/search', logsSearch());
  sleep(1);
}

// Proves the accepted data is readable once the load has stopped.
export function teardown() {
  const metrics = postApi('metrics', '/api/metrics/query', metricsQuery());
  const logs = postApi('logs', '/api/logs/search', logsSearch());
  if (metrics.status === 200) {
    const groups = metrics.json().groups || [];
    verifyMetricGroups.add(groups.filter((g) => g.values.some((v) => v !== null)).length);
  }
  if (logs.status === 200) verifyLogRecords.add((logs.json().logs || []).length);
}
