import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { expect, test } from "@playwright/test";
import Ajv2020 from "ajv/dist/2020.js";
import { SEEDED_TRACE_ID } from "./seed.js";

const MCP = "http://tinyobserve:18080/mcp";
const AUTH = "Bearer e2e-api-token";
const run = promisify(execFile);
const ajv = new Ajv2020({ allowUnionTypes: true });

// Each call spawns the official MCP Inspector CLI against the HTTP endpoint.
// A tool failure (isError) or a protocol break makes the CLI exit non-zero.
async function inspector(...args) {
  const { stdout } = await run(
    "./node_modules/.bin/inspector",
    [
      "--cli",
      MCP,
      "--transport",
      "http",
      "--header",
      `Authorization: ${AUTH}`,
      ...args,
    ],
    { timeout: 30_000 },
  );
  return JSON.parse(stdout);
}

async function call(tool, args = {}) {
  const found = tools.find((t) => t.name === tool);
  expect(found, `${tool} listed`).toBeTruthy();
  let validate;
  expect(() => {
    validate = ajv.compile(found.inputSchema);
  }, `${tool} inputSchema`).not.toThrow();
  expect(validate(args), `${tool} arguments: ${ajv.errorsText(validate.errors)}`).toBe(true);
  const pairs = Object.entries(args).map(
    ([key, value]) => `${key}=${typeof value === "string" ? value : JSON.stringify(value)}`,
  );
  const result = await inspector(
    "--method",
    "tools/call",
    "--tool-name",
    tool,
    ...(pairs.length ? ["--tool-arg", ...pairs] : []),
  );
  expect(result.isError, `${tool} isError`).toBe(false);
  expect(result.content, `${tool} content`).toHaveLength(1);
  return JSON.parse(result.content[0].text);
}

function lastHour() {
  const now = BigInt(Date.now()) * 1_000_000n;
  return {
    start_unix_nano: String(now - 3_600_000_000_000n),
    end_unix_nano: String(now + 60_000_000_000n),
  };
}

const TOOLS = [
  "count_logs",
  "get_metric_tags",
  "get_trace",
  "list_dashboards",
  "list_metric_names",
  "list_monitors",
  "query_metrics",
  "search_logs",
  "search_traces",
];

let tools;

// The Inspector reports a 401 as OAuth and terminal output, so check the token first.
test.beforeAll(async ({ playwright }) => {
  const api = await playwright.request.newContext();
  try {
    const res = await api.post(MCP, {
      headers: { authorization: AUTH },
      data: { jsonrpc: "2.0", id: 0, method: "ping" },
    });
    expect(res.status(), "/mcp answered 401 to the MCP token").not.toBe(401);
  } finally {
    await api.dispose();
  }
  ({ tools } = await inspector("--method", "tools/list"));
});

test("tools/list", () => {
  expect(tools.map((tool) => tool.name).sort(), "tools/list names").toEqual(TOOLS);
});

test("search_logs", async () => {
  const { logs } = await call("search_logs", {
    ...lastHour(),
    service: "checkout",
    text: "card expired",
    min_severity: "error",
    limit: 5,
  });
  expect(logs.map((log) => log.body).sort()).toEqual([
    "card expired (production)",
    "card expired (staging)",
  ]);
});

test("count_logs", async () => {
  const counts = await call("count_logs", { ...lastHour(), service: "billing", min_severity: "warn" });
  expect(counts.total).toBe(12);
  expect(counts.severity).toEqual({ trace: 12, debug: 12, info: 12, warn: 6, error: 2, fatal: 0 });
  expect(counts.histogram.total).toBe(6);
  expect(counts.histogram.errors).toBe(2);
  expect(counts.services.top).toContainEqual({ name: "billing", count: 6 });
  expect(counts.partial).toBe(false);
});

test("search_traces", async () => {
  const { traces } = await call("search_traces", {
    ...lastHour(),
    service: "checkout",
    operation: "seeded span",
    limit: 5,
  });
  expect(traces.map((trace) => trace.trace_id)).toEqual([SEEDED_TRACE_ID]);
});

test("get_trace", async () => {
  const trace = await call("get_trace", { trace_id: SEEDED_TRACE_ID });
  expect(trace.trace_id).toBe(SEEDED_TRACE_ID);
  expect(trace.spans.map((span) => span.name)).toEqual(["seeded span"]);
});

test("list_metric_names", async () => {
  const { metrics } = await call("list_metric_names", lastHour());
  expect(metrics.map((metric) => metric.name)).toContain("checkout.latency");
});

test("get_metric_tags", async () => {
  const { tags } = await call("get_metric_tags", { name: "checkout.latency", ...lastHour() });
  const route = tags.find((tag) => tag.key === "http.route");
  expect(route.values.map((v) => v.value).sort()).toEqual(["/cart", "/pay"]);
});

test("query_metrics", async () => {
  const { groups } = await call("query_metrics", {
    name: "checkout.latency",
    ...lastHour(),
    step_nanos: "3660000000000",
    aggregation: "last",
    attributes: { "http.route": "/pay" },
    by: ["http.route"],
  });
  expect(groups.map((group) => group.labels)).toEqual([{ "http.route": "/pay" }]);
  const values = groups.flatMap((group) => group.values).filter((v) => v !== null);
  expect(values.length).toBeGreaterThan(0);
  expect([...new Set(values)]).toEqual([0.2]);
});

test("list_monitors", async () => {
  const { monitors } = await call("list_monitors");
  expect(monitors.map((monitor) => monitor.name)).toEqual(["e2e-quiet", "e2e-firing", "e2e-silent", "e2e-pending"]);
  expect(monitors[0]).toEqual({
    name: "e2e-quiet",
    query: {
      signal: "logs",
      service: "e2e-no-such-service",
      min_severity: null,
      attributes: {},
      text: null,
      by: [],
      step_secs: 60,
    },
    condition: { comparison: ">=", threshold: 1 },
    interval_secs: 60,
    for: 1,
    no_data: false,
    connectors: [],
    alerts: expect.any(Array),
  });
});

test("list_dashboards", async () => {
  const { dashboards } = await call("list_dashboards");
  expect(dashboards.map((dashboard) => dashboard.title)).toContain("Checkout");
});
