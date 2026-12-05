import { expect, test } from "@playwright/test";
import { SEEDED_TRACE_ID, logsBatch, metricsBatch, tracesBatch } from "./seed.js";

const ingest = "http://tinyobserve:14318";
const headers = {
  authorization: "Bearer e2e-ingest-token",
  "content-type": "application/x-protobuf",
};

test("seed the server", async ({ request }) => {
  test.setTimeout(90_000);
  const status = async (url) => (await request.get(url, { timeout: 2_000 })).status();
  const probe = () =>
    Promise.all([status("http://tinyobserve:18080/"), status(`${ingest}/v1/logs`)]).catch(() => [0, 0]);
  await expect.poll(probe, { timeout: 60_000, intervals: [500] }).toEqual([200, 405]);

  // A second `playwright test` against a live stack reruns this. The trace is
  // posted last, so finding it means every Batch is already stored.
  const res = await request.post("http://tinyobserve:18080/api/traces/get", {
    headers: { authorization: "Bearer e2e-api-token" },
    data: { trace_id: SEEDED_TRACE_ID },
  });
  expect([200, 404], "traces/get status before seeding").toContain(res.status());
  if (res.status() === 200) {
    console.log("seed skipped: the seeded trace is already stored");
    return;
  }

  const now = BigInt(Date.now()) * 1_000_000n;
  for (const [path, batch] of [
    ["/v1/logs", logsBatch(now)],
    ["/v1/metrics", metricsBatch(now)],
    ["/v1/traces", tracesBatch(now)],
  ]) {
    const res = await request.post(ingest + path, { headers, data: Buffer.from(batch) });
    expect(res.status(), path).toBe(200);
    expect((await res.body()).length, `${path} partial success`).toBe(0);
  }
});
