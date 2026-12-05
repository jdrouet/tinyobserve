import { expect, test } from "@playwright/test";

// Each Signal gets 90s to be read back: the Collector's first export can
// land after a few retries while tinyobserve starts.
test.describe.configure({ timeout: 120_000 });

// The Collector sends once at startup, stamped on receipt, so its rows leave the
// 1h views an hour later. Its trace stands in for all three Signals of that export.
test.beforeAll(async ({ playwright }) => {
  const api = await playwright.request.newContext();
  try {
    let res;
    // The collector project does not wait for the seed, so tinyobserve may still be starting.
    const lookup = async () => {
      res = await api
        .post("http://tinyobserve:18080/api/traces/get", {
          headers: { authorization: "Bearer e2e-api-token" },
          data: { trace_id: "5b8efff798038103d269b633813fc60c" },
          timeout: 2_000,
        })
        .catch(() => null);
      return res?.status() ?? 0;
    };
    await expect.poll(lookup, { message: "tinyobserve did not answer traces/get", timeout: 60_000, intervals: [500] }).not.toBe(0);
    expect([200, 404], "traces/get status for the Collector trace").toContain(res.status());
    if (res.status() === 404) return; // not exported yet: the tests poll for it
    const age = Date.now() - Number(BigInt((await res.json()).start_unix_nano) / 1_000_000n);
    expect(age, "the Collector data is over 50 min old: run scripts/e2e.sh down and start a fresh stack").toBeLessThan(50 * 60_000);
  } finally {
    await api.dispose();
  }
});

function lastHour() {
  const now = BigInt(Date.now()) * 1_000_000n;
  return {
    start_unix_nano: String(now - 3_600_000_000_000n),
    end_unix_nano: String(now + 60_000_000_000n),
  };
}

async function read(request, path, query) {
  const res = await request.post(path, {
    headers: { authorization: "Bearer e2e-api-token" },
    data: { ...lastHour(), ...query },
    timeout: 5_000,
  });
  expect(res.status(), path).toBe(200);
  return res.json();
}

test("logs from the Collector are read back", async ({ request }) => {
  await expect(async () => {
    const { logs } = await read(request, "/api/logs/search", {
      service: "collector",
    });
    expect(logs.map((log) => log.body)).toContain("collector log");
  }).toPass({ timeout: 90_000 });
});

test("metrics from the Collector are read back", async ({ request }) => {
  await expect(async () => {
    const { groups } = await read(request, "/api/metrics/query", {
      name: "collector.gauge",
      step_nanos: "3660000000000",
      aggregation: "last",
      attributes: { "service.name": "collector" },
    });
    expect(groups.flatMap((group) => group.values)).toContain(42);
  }).toPass({ timeout: 90_000 });
});

test("traces from the Collector are read back", async ({ request }) => {
  await expect(async () => {
    const { traces } = await read(request, "/api/traces/search", {
      service: "collector",
    });
    expect(traces.map((trace) => trace.root?.name)).toContain("collector span");
  }).toPass({ timeout: 90_000 });
});
