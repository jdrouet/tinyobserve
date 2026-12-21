# Load scenarios are k6 scripts run from a pinned image

Amended by ADR 0053: an ingest 503 "writer is not available" counts as refused.
Amended by ADR 0054: the scenarios also run in a local Compose stack capped to a Raspberry Pi 4B.
Amended by ADR 0056: setup of `ingest` and `mixed` refuses a store with logs on the scenario's day, not every non-empty store, so they also run on a full store.

Issue #613. The ingest rate tinyobserve sustains and the query latency under ingest need a load test over HTTP, on the dataset of ADR 0046. The storage benchmarks of ADR 0047 isolate the store and cannot show the whole path. The load test must be repeatable, must send each Batch once (ADR 0016), and must leave a result the runner (#614) can read.

## Decision

1. **One k6 script.** `load/scenarios.js` holds every scenario, selected by `SCENARIO`: `ingest`, `query`, `mixed` or `check`. `load/README.md` documents the settings and the summary.
2. **k6 from a pinned image, off the VM.** `scripts/load.sh` runs `grafana/k6:2.4.0` by digest, with only Docker needed. tinyobserve runs on oracle2 and k6 runs on the workstation, so the latency includes the network.
3. **One time-ordered pass.** The scenarios read the dataset files in the time order of the generator and never post a file twice. `ingest` and `mixed` need an empty store and setup refuses a non-empty one. `query` and `mixed` load the part of the dataset they do not measure in setup, outside the timed run.
4. **Four classes, and only one fails a run.** A response is `ok`, `refused`, `timeout` or `unexpected`. Refusals and timeouts are counted. Only `unexpected` fails a run, through a threshold that aborts it. The `check` scenario tests the table below and the ramp rules from its setup, so a mismatch fails the run.

   | Class | Response |
   |---|---|
   | `ok` | Ingest 200 with an empty body. Query 200 with a non-empty result, or a positive `total` |
   | `refused` | 503 "too many requests in flight", or an ingest 503 "writer is not available" (ADR 0053) |
   | `timeout` | 408, a k6 request timeout, or a query 503 "timed out" (#619) |
   | `unexpected` | Everything else, including a partial-success 200 ingest, an empty or malformed 200 query, the disk-cap and "write failed" 503s, a query 503 "storage is not available", and connection errors |

5. **The ramp's limit comes from analysis.** The ingest ramp always runs all its steps. The summary has the counts of each step, and a step is sustained when it has no refusal or timeout, p95 within `LATENCY_TARGET_MS`, at least 95% of its planned Batches ok, and no exhausted dataset. `highest_sustained_rate` is the last step of the leading run of sustained steps. `limit_reached` is true only when that run ended on a refusal, a timeout, the p95 target or the 95% floor.
6. **The JSON summary is the contract with #614.** Each run writes `OUT/<scenario>.json`. A non-zero exit or a missing summary is a failed run.
7. **Never in CI.** Timings on shared runners are noise, and the scenarios need a dataset and a running server. Numbers are taken only on oracle2 through the runner (#614). A local run on the `small` dataset is a smoke check.

## Consequences

- The latency includes the network between the workstation and oracle2. At high rates the k6 client can be the limit.
- The `day` dataset has 5760 Batches and can run out before tinyobserve refuses anything. The summary then has `dataset_exhausted` true and `limit_reached` false.
- `k6/experimental/fs` is experimental and can change across k6 versions. Moving to a newer k6 means changing the digest and running `scripts/load.sh check` and a smoke check.
- `ingest` and `mixed` need an empty store, so the runner must reset it between runs.
- The ingest rate here is not comparable with the append throughput of ADR 0047, which excludes HTTP and posts from one task.

## Considered Options

- **A pinned k6 binary**: rejected. It must be installed and kept in step on each machine, and the image needs only Docker.
- **k6 in the e2e Compose stack**: rejected. The latency would be measured over a container network on one host, not against oracle2.
- **A CI smoke job**: rejected. A run needs a dataset and a server, and a result on a shared runner would suggest a number it cannot give.
- **Looping the dataset**: rejected. A repeated file is deduplicated (ADR 0016), so the repeats would measure nothing.
- **`abortOnFail` to end the ramp**: rejected. The first failed step would hide the later steps, and the counts show where the limit is.
- **Copy oracle1 data**: rejected, as in ADR 0046.
