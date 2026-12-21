// Load scenarios for tinyobserve (#613), run from a pinned k6 image.
// SCENARIO is ingest, query, mixed or check (check needs no server and no data).
import http from 'k6/http';
import exec from 'k6/execution';
import { Counter, Trend } from 'k6/metrics';
import { open, SeekMode } from 'k6/experimental/fs';

const SCENARIO = __ENV.SCENARIO;
const env = (name, fallback) => (__ENV[name] !== undefined && __ENV[name] !== '' ? __ENV[name] : fallback);
const need = (name) => {
  const value = env(name);
  if (value === undefined) throw new Error(`${name} is required`);
  return value;
};
const num = (name, fallback) => Number(env(name, fallback));

const INGEST_URL = env('INGEST_URL', 'http://127.0.0.1:4318');
const API_URL = env('API_URL', 'http://127.0.0.1:8080');
const RAMP_START = num('RAMP_START', 2);
const RAMP_STEP = num('RAMP_STEP', 2);
const STEP_SECONDS = num('STEP_SECONDS', 30);
const MAX_STEPS = num('MAX_STEPS', 10);
const LATENCY_TARGET_MS = num('LATENCY_TARGET_MS', 1000);
const INGEST_PER_MINUTE = num('INGEST_PER_MINUTE', 4);
const DURATION_SECONDS = num('DURATION_SECONDS', SCENARIO === 'mixed' ? 300 : 60);
const FLOOR = 0.95;

const live = SCENARIO !== 'check';
const START = live ? Number(need('START')) : 0;
const INGEST_TOKEN = live ? need('INGEST_TOKEN') : undefined;
const API_TOKEN = live ? need('API_TOKEN') : undefined;
const SNAPSHOT_DAYS = live ? num('SNAPSHOT_DAYS', 0) : 0;

const SIGNALS = ['metrics', 'logs', 'traces'];
const INGEST = ['logs.ingest', 'metrics.ingest', 'traces.ingest'];

const ok = new Counter('ok');
const refused = new Counter('refused');
const timeouts = new Counter('timeouts');
const unexpected = new Counter('unexpected');
const exhausted = new Counter('exhausted');
const latency = new Trend('latency', true);

async function probe(signal) {
  const found = [];
  for (let i = 0; ; i++) {
    try {
      found.push(await open(`/data/${signal}/${String(i).padStart(6, '0')}.pb`));
    } catch (e) {
      if (e.name !== 'NotFoundError') throw e;
      return found;
    }
  }
}

const files = {};
for (const signal of SIGNALS) files[signal] = live ? await probe(signal) : [];

// Time order of the generator: two 30 s metric files, then one logs and one traces file per minute.
const merged = [];
for (let g = 0; g < Math.max(Math.ceil(files.metrics.length / 2), files.logs.length, files.traces.length); g++) {
  for (const [signal, index] of [['metrics', 2 * g], ['metrics', 2 * g + 1], ['logs', g], ['traces', g]]) {
    if (index < files[signal].length) merged.push([signal, index]);
  }
}

const mixedBatches = Math.ceil((INGEST_PER_MINUTE * DURATION_SECONDS) / 60);
const storedLimit = SCENARIO === 'mixed' ? merged.length - mixedBatches : merged.length;
const stored = { metrics: 0, logs: 0, traces: 0 };
for (const [signal] of merged.slice(0, Math.max(0, storedLimit))) stored[signal]++;

const ns = (seconds) => `${seconds}000000000`;
const dayCheck = (start) => ['/api/logs/counts', { start_unix_nano: ns(start), end_unix_nano: `${start + 86399}999999999` }];
const ENDS = { start: START, logs: START + 60 * stored.logs, metrics: START + 30 * stored.metrics, traces: START + 60 * stored.traces };
const WEEK = 7 * 86400;

// The mixed scenario keeps the seven base queries; query adds a week-long variant of four.
function queriesOf(scenario, t = ENDS) {
  const metricsBody = (name, aggregation, by) => ({
    name,
    start_unix_nano: ns(Math.max(t.start, t.metrics - 21600)),
    end_unix_nano: ns(t.metrics),
    step_nanos: 60e9,
    aggregation,
    by,
  });
  const logsWindow = { start_unix_nano: ns(t.start), end_unix_nano: ns(t.logs) };
  const week = (end) => ({ start_unix_nano: ns(end - WEEK), end_unix_nano: ns(end) });
  const base = [
    ['logs.text-search', '/api/logs/search', 'logs', () => ({ ...logsWindow, text: 'accepted' })],
    ['logs.severity-counts', '/api/logs/counts', 'total', () => logsWindow],
    ['metrics.p95-by-service', '/api/metrics/query', 'groups', () => metricsBody('http.server.request.duration', 'p95', ['service.name'])],
    ['metrics.rate', '/api/metrics/query', 'groups', () => metricsBody('traefik_00', 'rate', [])],
    ['metrics.names', '/api/metrics/names', 'metrics', () => ({ start_unix_nano: ns(t.start), end_unix_nano: ns(t.metrics) })],
    [
      'traces.search',
      '/api/traces/search',
      'traces',
      () => ({ start_unix_nano: ns(Math.max(t.start, t.traces - 900)), end_unix_nano: ns(t.traces) }),
    ],
    ['traces.lookup', '/api/traces/get', 'spans', (traceId) => ({ trace_id: traceId })],
  ];
  if (scenario === 'mixed') return base;
  return [
    ...base,
    ['logs.text-search.week', '/api/logs/search', 'logs', () => ({ ...week(t.logs), text: 'accepted' })],
    ['logs.severity-counts.week', '/api/logs/counts', 'total', () => week(t.logs)],
    // host-3 keeps the 40 app Series, so a week of Points stays under the 2M read cap; 60 s steps would exceed 1000 steps.
    [
      'metrics.app-p95-by-service.week',
      '/api/metrics/query',
      'groups',
      () => ({
        name: 'http.server.request.duration',
        ...week(t.metrics),
        step_nanos: 3600e9,
        aggregation: 'p95',
        attributes: { 'host.name': 'host-3' },
        by: ['service.name'],
      }),
    ],
    ['traces.search.week', '/api/traces/search', 'traces', () => week(t.traces)],
  ];
}

const endpointsByScenario = {
  ingest: [...INGEST, 'load'],
  query: [...queriesOf('query').map((q) => q[0]), 'load'],
  mixed: [...INGEST, ...queriesOf('mixed').map((q) => q[0]), 'load'],
};

const REASONS = ['in_flight', 'writer_unavailable', 'other'];
const reasonKey = (scope, r) => `refused{${scope},reason:${r}}`;

const stepsOf = () => Array.from({ length: MAX_STEPS }, (_, i) => i);

function thresholds(scenario) {
  const out = { unexpected: [{ threshold: 'count==0', abortOnFail: true }] };
  for (const endpoint of endpointsByScenario[scenario]) {
    for (const metric of ['ok', 'refused', 'timeouts', 'unexpected']) out[`${metric}{endpoint:${endpoint}}`] = ['count>=0'];
    for (const r of REASONS) out[reasonKey(`endpoint:${endpoint}`, r)] = ['count>=0'];
    out[`latency{endpoint:${endpoint}}`] = ['max>=0'];
  }
  if (scenario === 'ingest') {
    for (const step of stepsOf()) {
      for (const metric of ['ok', 'refused', 'timeouts', 'exhausted']) out[`${metric}{step:${step}}`] = ['count>=0'];
      for (const r of REASONS) out[reasonKey(`step:${step}`, r)] = ['count>=0'];
      out[`latency{step:${step}}`] = ['max>=0'];
    }
  }
  return out;
}

function scenarios() {
  const query = { executor: 'constant-vus', vus: 1, duration: `${DURATION_SECONDS}s`, exec: 'queries' };
  if (SCENARIO === 'ingest') {
    const stages = [];
    for (const i of stepsOf()) {
      const target = RAMP_START + i * RAMP_STEP;
      stages.push({ target, duration: '0s' }, { target, duration: `${STEP_SECONDS}s` });
    }
    return {
      ingest: {
        executor: 'ramping-arrival-rate',
        startRate: RAMP_START,
        timeUnit: '1s',
        preAllocatedVUs: 10,
        maxVUs: 100,
        stages,
        exec: 'ingest',
      },
    };
  }
  if (SCENARIO === 'query') return { queries: query };
  if (SCENARIO === 'mixed') {
    return {
      ingest: {
        executor: 'constant-arrival-rate',
        rate: INGEST_PER_MINUTE,
        timeUnit: '1m',
        duration: `${DURATION_SECONDS}s`,
        preAllocatedVUs: 2,
        maxVUs: 10,
        exec: 'ingest',
      },
      queries: query,
    };
  }
  return { check: { executor: 'shared-iterations', vus: 1, iterations: 1, exec: 'idle' } };
}

export const options = {
  scenarios: scenarios(),
  thresholds: live ? thresholds(SCENARIO) : {},
  setupTimeout: '2h',
  summaryTrendStats: ['med', 'p(95)', 'p(99)', 'max', 'count'],
};

// Mirrors the table of ADR 0048. res needs status, body and error_code.
function classify(res, kind, key) {
  const body = res.body === null || res.body === undefined ? '' : String(res.body);
  if (res.status === 0) return res.error_code === 1050 ? 'timeout' : 'unexpected';
  if (res.status === 200) {
    if (kind === 'ingest') return body === '' ? 'ok' : 'unexpected';
    try {
      const value = JSON.parse(body)[key];
      const good = key === 'total' ? Number.isInteger(value) && value > 0 : Array.isArray(value) && value.length > 0;
      return good ? 'ok' : 'unexpected';
    } catch (e) {
      return 'unexpected';
    }
  }
  if (res.status === 503 && body.includes('too many requests in flight')) return 'refused';
  if (res.status === 503 && kind === 'ingest' && body.includes('writer is not available')) return 'refused';
  if (res.status === 503 && kind === 'query' && body.includes('timed out')) return 'timeout';
  return res.status === 408 ? 'timeout' : 'unexpected';
}

function reason(res) {
  const body = String(res.body);
  if (body.includes('too many requests in flight')) return 'in_flight';
  return body.includes('writer is not available') ? 'writer_unavailable' : 'other';
}

function tagsOf(verdict, res, endpoint, step) {
  const tags = step === undefined ? { endpoint } : { endpoint, step: String(step) };
  return verdict === 'refused' ? { ...tags, reason: reason(res) } : tags;
}

const describe = (res) => `status ${res.status} code ${res.error_code} body ${JSON.stringify(String(res.body ?? '').slice(0, 200))}`;

function record(res, endpoint, kind, key, step) {
  const verdict = classify(res, kind, key);
  const tags = tagsOf(verdict, res, endpoint, step);
  const counter = { ok, refused, timeout: timeouts, unexpected }[verdict];
  counter.add(1, tags);
  if (verdict === 'ok' && endpoint !== 'load') latency.add(res.timings.duration, tags);
  if (verdict === 'unexpected') {
    console.error(`${endpoint}: ${describe(res)}`);
  }
  return verdict;
}

async function guard(endpoint, fn) {
  try {
    await fn();
    return true;
  } catch (e) {
    if (!e.counted) unexpected.add(1, { endpoint });
    console.error(`${endpoint}: ${e}`);
    return false;
  }
}

async function read([signal, index]) {
  const file = files[signal][index];
  const buffer = new ArrayBuffer((await file.stat()).size);
  await file.seek(0, SeekMode.Start);
  const read = await file.read(new Uint8Array(buffer));
  if (read !== buffer.byteLength) throw new Error(`${signal}/${index}: short read`);
  return buffer;
}

async function post(entry, endpoint, step) {
  const params = { headers: { 'Content-Type': 'application/x-protobuf', Authorization: `Bearer ${INGEST_TOKEN}` } };
  const res = http.post(`${INGEST_URL}/v1/${entry[0]}`, await read(entry), params);
  return [record(res, endpoint, 'ingest', null, step), res];
}

function query(path, body) {
  const headers = { 'Content-Type': 'application/json', Authorization: `Bearer ${API_TOKEN}` };
  return http.post(`${API_URL}${path}`, JSON.stringify(body), { headers });
}

// A refused or timed out response is fatal in setup: the store would be partly loaded.
function must(verdict, what, res) {
  if (verdict === 'ok') return;
  const error = new Error(`${what}: ${verdict}, ${describe(res)}`);
  error.counted = verdict === 'unexpected';
  throw error;
}

async function prepare() {
  for (const signal of ['logs', 'metrics', 'traces']) {
    if (files[signal].length === 0) throw new Error(`the dataset in /data has no ${signal} Batches`);
  }
  const data = {};
  if (SCENARIO !== 'query') {
    // Duplicates answer 200 (ADR 0016), so logs on the scenario's day would hide what is measured.
    // Older days are a full store (ADR 0056).
    const res = query(...dayCheck(START));
    let total = null;
    try { total = JSON.parse(res.body).total; } catch (e) { /* not JSON: reported below */ }
    if (res.status !== 200 || total !== 0) throw new Error(`the store must hold no log on the scenario's day before the ${SCENARIO} scenario (${describe(res)})`);
    if (SCENARIO === 'ingest') return data;
  }
  if (storedLimit <= 0) {
    throw new Error('the dataset is too small for the mixed ingest');
  }
  for (const entry of merged.slice(0, storedLimit)) {
    const [verdict, res] = await post(entry, 'load');
    must(verdict, `load ${entry[0]}`, res);
  }
  const res = query('/api/traces/search', { start_unix_nano: ns(START), end_unix_nano: ns(START + 60) });
  must(record(res, 'load', 'query', 'traces'), 'first trace', res);
  data.traceId = JSON.parse(res.body).traces[0].trace_id;
  return data;
}

export async function setup() {
  if (!live) {
    await check();
    return {};
  }
  try {
    return await prepare();
  } catch (e) {
    if (!e.counted) unexpected.add(1, { endpoint: 'load' });
    throw new Error(`setup failed: ${e.message}`);
  }
}

export function idle() {}

export async function ingest() {
  await guard('ingest', async () => {
    const index = (SCENARIO === 'mixed' ? merged.length - mixedBatches : 0) + exec.scenario.iterationInTest;
    const elapsed = Date.now() - exec.scenario.startTime;
    const step = SCENARIO === 'ingest' ? Math.min(Math.floor(elapsed / (STEP_SECONDS * 1000)), MAX_STEPS - 1) : undefined;
    if (index >= merged.length) {
      exhausted.add(1, step === undefined ? {} : { step: String(step) });
      return;
    }
    const entry = merged[index];
    await post(entry, `${entry[0]}.ingest`, step);
  });
}

export async function queries(data) {
  await guard('queries', async () => {
    for (const [endpoint, path, key, body] of queriesOf(SCENARIO)) {
      record(query(path, body(data.traceId)), endpoint, 'query', key);
    }
  });
}

// Highest sustained rate: the last step of the leading run of sustained steps.
function sustained(row) {
  return row.exhausted === 0 && row.refused === 0 && row.timeouts === 0 && row.p95_ms !== null && row.p95_ms <= LATENCY_TARGET_MS && row.ok >= FLOOR * row.planned;
}

function ramp(rows) {
  let n = 0;
  while (n < rows.length && sustained(rows[n])) n++;
  const stop = rows[n];
  const limitReached =
    stop !== undefined &&
    (stop.refused > 0 ||
      stop.timeouts > 0 ||
      (stop.p95_ms !== null && stop.p95_ms > LATENCY_TARGET_MS) ||
      (stop.ok < FLOOR * stop.planned && stop.exhausted === 0));
  return { n, highest: n > 0 ? rows[n - 1].rate : null, limitReached };
}

async function check() {
  const synthetic = (status, body, errorCode) => ({ status, body, error_code: errorCode || 0 });
  const logs = (body) => synthetic(200, body);
  const rows = [
    [synthetic(200, ''), 'ingest', null, 'ok'],
    [synthetic(200, null), 'ingest', null, 'ok'],
    [synthetic(200, '\n\x0cpartial'), 'ingest', null, 'unexpected'],
    [logs('{"logs":[{}]}'), 'query', 'logs', 'ok'],
    [logs('{"total":3}'), 'query', 'total', 'ok'],
    [logs('{"logs":[]}'), 'query', 'logs', 'unexpected'],
    [logs('{"total":0}'), 'query', 'total', 'unexpected'],
    [logs('not json'), 'query', 'logs', 'unexpected'],
    [synthetic(503, 'too many requests in flight'), 'ingest', null, 'refused'],
    [synthetic(503, 'too many requests in flight'), 'query', 'logs', 'refused'],
    [synthetic(503, 'search timed out'), 'query', 'logs', 'timeout'],
    [synthetic(503, 'search timed out'), 'ingest', null, 'unexpected'],
    [synthetic(408, ''), 'ingest', null, 'timeout'],
    [synthetic(0, null, 1050), 'ingest', null, 'timeout'],
    [synthetic(503, 'disk is above its cap'), 'ingest', null, 'unexpected'],
    [synthetic(503, 'writer is not available'), 'ingest', null, 'refused'],
    [synthetic(503, 'writer is not available'), 'query', 'logs', 'unexpected'],
    [synthetic(503, 'write failed'), 'query', 'logs', 'unexpected'],
    [synthetic(503, 'storage is not available'), 'query', 'logs', 'unexpected'],
    [synthetic(0, null, 1212), 'ingest', null, 'unexpected'],
    [synthetic(0, null, 1212), 'query', 'logs', 'unexpected'],
    [synthetic(500, 'boom'), 'query', 'logs', 'unexpected'],
    [logs('{"groups":true}'), 'query', 'groups', 'unexpected'],
    [logs('{"total":[1]}'), 'query', 'total', 'unexpected'],
    [logs('{"total":"3"}'), 'query', 'total', 'unexpected'],
    [logs('{}'), 'query', 'total', 'unexpected'],
  ];
  const wrong = rows.filter(([res, kind, key, want]) => classify(res, kind, key) !== want);
  if (wrong.length > 0) throw new Error(`classify mismatch: ${JSON.stringify(wrong)}`);

  const step = (rate, extra) => ({ rate, planned: rate * STEP_SECONDS, ok: rate * STEP_SECONDS, refused: 0, timeouts: 0, p95_ms: 1, exhausted: 0, ...extra });
  const cases = [
    [[step(2), step(4), step(6)], 6, false],
    [[step(2), step(4, { refused: 1 }), step(6)], 2, true],
    [[step(2), step(4, { timeouts: 1 }), step(6)], 2, true],
    [[step(2), step(4, { p95_ms: LATENCY_TARGET_MS + 1 })], 2, true],
    [[step(2), step(4, { ok: 4 * STEP_SECONDS * 0.5 })], 2, true],
    [[step(2), step(4, { ok: 4 * STEP_SECONDS * 0.5, exhausted: 3 })], 2, false],
    [[step(2), step(4, { planned: 120, ok: 116, exhausted: 4 })], 2, false],
    [[step(2), step(4, { exhausted: 1, refused: 1 })], 2, true],
    [[step(2, { ok: 0, p95_ms: null, exhausted: 5 })], null, false],
    [[step(2, { refused: 1 }), step(4)], null, true],
  ];
  for (const [rows2, highest, limit] of cases) {
    const got = ramp(rows2);
    if (got.highest !== highest || got.limitReached !== limit) throw new Error(`ramp mismatch: ${JSON.stringify(got)} for ${JSON.stringify(rows2)}`);
  }

  if ((await guard('check', () => { throw new Error('expected'); })) !== false) {
    throw new Error('an exception in an iteration must be counted unexpected');
  }
  for (const [metrics, expected] of [[{ dropped_iterations: { values: { count: 3 } } }, 3], [{}, 0]]) {
    if (summaryOf({ metrics }, 'query').dropped_iterations !== expected) throw new Error('summary mismatch: dropped_iterations');
  }
  for (const scenario of ['query', 'ingest', 'mixed']) {
    for (const [days, full, reported] of [[0, false, null], [6, true, 6]]) {
      const got = summaryOf({ metrics: {} }, scenario, days);
      if (got.full_store !== full || got.snapshot_days !== reported) throw new Error(`summary mismatch: full_store ${scenario}`);
    }
  }
  const wantDay = JSON.stringify(['/api/logs/counts', { start_unix_nano: '1000000000000000', end_unix_nano: '1086399999999999' }]);
  if (JSON.stringify(dayCheck(1000000)) !== wantDay) throw new Error(`scenario day mismatch: ${JSON.stringify(dayCheck(1000000))}`);
  const writerDown = synthetic(503, '\x08\x0e\x12\x17writer is not available');
  const reasonRows = [
    [synthetic(503, '\x08\x0e\x12\x1btoo many requests in flight'), 'in_flight'],
    [synthetic(503, '{"error":"too many requests in flight"}'), 'in_flight'],
    [writerDown, 'writer_unavailable'],
    [synthetic(503, 'queue full'), 'other'],
  ];
  const badReasons = reasonRows.filter(([res, want]) => reason(res) !== want);
  if (badReasons.length > 0) throw new Error(`reason mismatch: ${JSON.stringify(badReasons)}`);

  const refusedTags = tagsOf('refused', writerDown, 'logs.ingest', 1);
  if (JSON.stringify(refusedTags) !== JSON.stringify({ endpoint: 'logs.ingest', step: '1', reason: 'writer_unavailable' })) {
    throw new Error(`tags mismatch: refused ${JSON.stringify(refusedTags)}`);
  }
  if ('reason' in tagsOf('ok', synthetic(200, ''), 'logs.ingest', 1)) throw new Error('tags mismatch: ok carries a reason');

  const keys = Object.keys(thresholds('ingest'));
  for (const key of ['refused{step:1,reason:writer_unavailable}', 'refused{endpoint:logs.ingest,reason:in_flight}', 'refused{endpoint:load,reason:other}']) {
    if (!keys.includes(key)) throw new Error(`threshold keys mismatch: missing ${key}`);
  }

  const counts = { 'refused{step:1,reason:in_flight}': 1, 'refused{step:1,reason:writer_unavailable}': 3, 'refused{endpoint:logs.ingest,reason:other}': 2 };
  const metrics = {};
  for (const key of keys.filter((k) => k.includes('reason:'))) metrics[key] = { values: { count: counts[key] || 0 } };
  const summary = summaryOf({ metrics }, 'ingest');
  const gotStep = JSON.stringify(summary.ingest.steps[1].refused_by_reason);
  const gotEndpoint = JSON.stringify(summary.endpoints['logs.ingest'].refused_by_reason);
  if (gotStep !== '{"in_flight":1,"writer_unavailable":3,"other":0}') throw new Error(`summary mismatch: step refused_by_reason ${gotStep}`);
  if (gotEndpoint !== '{"in_flight":0,"writer_unavailable":0,"other":2}') throw new Error(`summary mismatch: endpoint refused_by_reason ${gotEndpoint}`);

  let setupMessage = '';
  try {
    must('refused', 'load logs', writerDown);
  } catch (e) {
    setupMessage = e.message;
  }
  if (!setupMessage.includes('status 503') || !setupMessage.includes('writer is not available')) {
    throw new Error(`setup message mismatch: ${JSON.stringify(setupMessage)}`);
  }
  const t = { start: 1000000, logs: 1003600, metrics: 1030000, traces: 1001800 };
  const logsW = { start_unix_nano: '1000000000000000', end_unix_nano: '1003600000000000' };
  const logsWeek = { start_unix_nano: '398800000000000', end_unix_nano: '1003600000000000' };
  const metricsOf = (name, aggregation, by) => ({ name, start_unix_nano: '1008400000000000', end_unix_nano: '1030000000000000', step_nanos: 60e9, aggregation, by });
  const EXPECTED = [
    ['logs.text-search', '/api/logs/search', 'logs', { ...logsW, text: 'accepted' }],
    ['logs.severity-counts', '/api/logs/counts', 'total', logsW],
    ['metrics.p95-by-service', '/api/metrics/query', 'groups', metricsOf('http.server.request.duration', 'p95', ['service.name'])],
    ['metrics.rate', '/api/metrics/query', 'groups', metricsOf('traefik_00', 'rate', [])],
    ['metrics.names', '/api/metrics/names', 'metrics', { start_unix_nano: '1000000000000000', end_unix_nano: '1030000000000000' }],
    ['traces.search', '/api/traces/search', 'traces', { start_unix_nano: '1000900000000000', end_unix_nano: '1001800000000000' }],
    ['traces.lookup', '/api/traces/get', 'spans', { trace_id: 'trace-1' }],
    ['logs.text-search.week', '/api/logs/search', 'logs', { ...logsWeek, text: 'accepted' }],
    ['logs.severity-counts.week', '/api/logs/counts', 'total', logsWeek],
    [
      'metrics.app-p95-by-service.week',
      '/api/metrics/query',
      'groups',
      {
        name: 'http.server.request.duration',
        start_unix_nano: '425200000000000',
        end_unix_nano: '1030000000000000',
        step_nanos: 3600e9,
        aggregation: 'p95',
        attributes: { 'host.name': 'host-3' },
        by: ['service.name'],
      },
    ],
    ['traces.search.week', '/api/traces/search', 'traces', { start_unix_nano: '397000000000000', end_unix_nano: '1001800000000000' }],
  ];
  const requestsOf = (scenario, ends) => JSON.stringify(queriesOf(scenario, ends).map(([e, p, k, b]) => [e, p, k, b('trace-1')]));
  for (const [scenario, want] of [['query', EXPECTED], ['mixed', EXPECTED.slice(0, 7)]]) {
    const got = requestsOf(scenario, t);
    if (got !== JSON.stringify(want)) throw new Error(`queries mismatch: ${scenario} ${got} want ${JSON.stringify(want)}`);
  }
  const names = EXPECTED.map((r) => r[0]);
  for (const [scenario, want] of [['query', [...names, 'load']], ['mixed', [...INGEST, ...names.slice(0, 7), 'load']]]) {
    if (JSON.stringify(endpointsByScenario[scenario]) !== JSON.stringify(want)) {
      throw new Error(`endpoints mismatch: ${scenario} ${JSON.stringify(endpointsByScenario[scenario])}`);
    }
  }
  // Metrics and traces end soon after START, so the 6 h and 15 min windows clamp to START.
  const clamped = JSON.parse(requestsOf('query', { start: 1000000, logs: 1000600, metrics: 1000600, traces: 1000600 }));
  for (const i of [2, 3, 5]) {
    if (clamped[i][3].start_unix_nano !== '1000000000000000') throw new Error(`clamp mismatch: ${clamped[i][0]} ${clamped[i][3].start_unix_nano}`);
  }
  console.log('check passed');
}

const count = (data, key) => (data.metrics[key] ? data.metrics[key].values.count : 0);

const byReason = (data, scope) => Object.fromEntries(REASONS.map((r) => [r, count(data, reasonKey(scope, r))]));

function endpointSummary(data, endpoint, seconds) {
  const tag = `{endpoint:${endpoint}}`;
  const counts = { ok: count(data, `ok${tag}`), refused: count(data, `refused${tag}`), timeouts: count(data, `timeouts${tag}`), errors: count(data, `unexpected${tag}`) };
  const values = data.metrics[`latency${tag}`] ? data.metrics[`latency${tag}`].values : null;
  const timed = endpoint !== 'load';
  return {
    requests: counts.ok + counts.refused + counts.timeouts + counts.errors,
    ...counts,
    refused_by_reason: byReason(data, `endpoint:${endpoint}`),
    throughput_per_second: timed ? counts.ok / seconds : null,
    latency_ms: timed && counts.ok > 0 ? { p50: values.med, p95: values['p(95)'], p99: values['p(99)'], max: values.max } : null,
  };
}

function ingestSummary(data) {
  const rows = stepsOf().map((i) => {
    const tag = `{step:${i}}`;
    const rate = RAMP_START + i * RAMP_STEP;
    const values = data.metrics[`latency${tag}`] ? data.metrics[`latency${tag}`].values : null;
    const okCount = count(data, `ok${tag}`);
    return {
      rate,
      // k6 places the first arrival one interval after the start, so step 0 is one short.
      planned: rate * STEP_SECONDS - (i === 0 ? 1 : 0),
      ok: okCount,
      refused: count(data, `refused${tag}`),
      refused_by_reason: byReason(data, `step:${i}`),
      timeouts: count(data, `timeouts${tag}`),
      p95_ms: okCount > 0 ? values['p(95)'] : null,
      exhausted: count(data, `exhausted${tag}`),
    };
  });
  const result = ramp(rows);
  return {
    latency_target_ms: LATENCY_TARGET_MS,
    steps: rows.map(({ exhausted: _, ...row }, i) => ({ ...row, sustained: i < result.n })),
    highest_sustained_rate: result.highest,
    limit_reached: result.limitReached && count(data, 'unexpected') === 0,
    dataset_exhausted: rows.some((row) => row.exhausted > 0),
  };
}

function summaryOf(data, scenario, days = SNAPSHOT_DAYS) {
  const seconds = scenario === 'ingest' ? MAX_STEPS * STEP_SECONDS : DURATION_SECONDS;
  const endpoints = {};
  for (const endpoint of endpointsByScenario[scenario]) endpoints[endpoint] = endpointSummary(data, endpoint, seconds);
  const without = (name, field) => count(data, name) - endpoints.load[field];
  const totals = {
    ok: without('ok', 'ok'),
    refused: without('refused', 'refused'),
    timeouts: without('timeouts', 'timeouts'),
    errors: without('unexpected', 'errors'),
  };
  return {
    scenario,
    passed: count(data, 'unexpected') === 0,
    start: START,
    full_store: days > 0,
    snapshot_days: days > 0 ? days : null,
    files: { logs: files.logs.length, metrics: files.metrics.length, traces: files.traces.length },
    duration_seconds: seconds,
    totals: { requests: totals.ok + totals.refused + totals.timeouts + totals.errors, ...totals },
    endpoints,
    dropped_iterations: count(data, 'dropped_iterations'),
    ingest: scenario === 'ingest' ? ingestSummary(data) : null,
  };
}

export function handleSummary(data) {
  if (!live) return {};
  const summary = summaryOf(data, SCENARIO);
  const out = `/out/${SCENARIO}.json`;
  return { [out]: JSON.stringify(summary, null, 2), stdout: `${SCENARIO} ${summary.passed ? 'passed' : 'FAILED'} -> ${out}\n` };
}
