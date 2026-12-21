# Load scenarios

k6 scripts that load a running tinyobserve with the dataset of `tinyobserve-dataset-gen` (ADR 0046, ADR 0048, #613). The release build never includes them, and CI never runs them.

## Where to measure

Measurements are taken only on oracle2, through `scripts/oracle2.sh`, which writes the results described in [docs/experiments/results/README.md](../docs/experiments/results/README.md). tinyobserve runs on oracle2 and k6 runs off the VM, on the workstation, so every latency includes the network and the runner records the round trip. A local run on the `small` dataset is a smoke check that the scenarios work, and its numbers are not results.

## Compose stack

`scripts/load-stack.sh` runs a scenario on any machine with Docker, against tinyobserve capped to a Raspberry Pi 4B (ADR 0054). Each run starts with an empty store and a fresh dataset, unless `FULL_STORE=1` (see "Full store"), and the script exits with k6's exit code.

```
scripts/load-stack.sh ingest|query|mixed OUT
```

The settings of the table below pass through from the environment. `START`, the tokens and the URLs are set by the stack. Four more names apply:

| Name | Default | Meaning |
|---|---|---|
| `SIZE` | `day` | Dataset size, `day` or `small` |
| `FULL_STORE` | unset | `1` runs the scenario on a store that holds 6 days |
| `TINYOBSERVE_CPUS` | `1.2` | CPU cap for tinyobserve |
| `TINYOBSERVE_MEMORY` | `4g` | Memory cap for tinyobserve, with no swap |

A smoke run of the ramp on `small`:

```sh
SIZE=small RAMP_START=1 RAMP_STEP=1 STEP_SECONDS=5 MAX_STEPS=4 scripts/load-stack.sh ingest /tmp/out
```

### Full store

`FULL_STORE=1 scripts/load-stack.sh ingest|query|mixed OUT` runs the scenario on a store that already holds 6 days, the days before the scenario's own day (ADR 0055, ADR 0056). `SIZE` is `small` or `day`, and `date` converts a Unix time, either GNU (`-d @N`) or BSD (`-r N`). The run length is `MAX_STEPS * STEP_SECONDS` for ingest and `DURATION_SECONDS` for query and mixed. Each value is 1 to 9 digits, and an ingest value is at least 1. The length is at most 54000 s for query and 53999 s for ingest and mixed. Anything else exits 2, except an unusable `date`, which exits 1.

- **Build.** The first run builds the snapshot into the volume `tinyobserve-load-snapshot`: 6 days of the dataset, each with its own start and seed, ingested through the storage adapter by uncapped benches, one per Signal.
- **Reuse.** A later run reuses the snapshot when it is for the same commit and `SIZE`, less than 6 h old, and complete. Its oldest day file must also outlive the run: Retention deletes it at the first UTC midnight after the build plus 6 h plus the run time, so a longer run than the one it was built for can force a rebuild. Otherwise the run rebuilds.
- **Copy.** Each run copies the snapshot into an empty store, so the snapshot stays unchanged.
- **Scenario's day.** An ingest or mixed run starts only when the snapshot's 6 days end at or before `START`. A reusable snapshot that does not is rebuilt when a new placement would end in time. Without a reusable snapshot that ends by `START`, a build is refused in the window where no placement can end in time: from 14:55 UTC until midnight with the default lengths. The refusal names the UTC midnight after which to rerun.
- **Midnight overlap.** For query only, when a UTC midnight falls inside that window, the snapshot's days and the scenario's day overlap by at most 9 h 1 min with the default duration.
- **Exit 1.** The run exits 1 when a new snapshot is incomplete, took 6 h or more, or expires too soon, when an ingest or mixed run is refused in the window above, when its oldest day file would be deleted before the run ends, and when a snapshot day file is missing after the run.
- **Drop it.** `docker volume rm tinyobserve-load-snapshot` removes the snapshot.

Disk use is large. The build peaks at the store plus the dataset scratch. Each run holds a copy of the store, its own day dataset and the stored day, next to the snapshot. Docker's filesystem (`docker info -f '{{.DockerRootDir}}'`) must stay under tinyobserve's disk cap of 80%. Above it tinyobserve deletes old day files, so a missing day file can come from the disk cap as well as from Retention.

One measurement with `SIZE=day` at commit `83e12ca`, on an Apple M4 laptop with Docker given 10 CPUs and 16 GB: the first build took 54 min (3246 s), the store holds 6.4 GB, and the build peaks at about 15 GB (store plus 8.8 GB of dataset scratch). A second build took 59 min (3551 s). These are one laptop's numbers, not results.

## Usage

```
scripts/load.sh ingest|query|mixed DATA OUT
scripts/load.sh check
```

The script needs only Docker. It runs the pinned `grafana/k6:2.4.0` image with host networking, mounts `DATA` read-only as `/data` and `OUT` as `/out`, and exits with k6's exit code. The scenarios are in `load/scenarios.js`, selected by `SCENARIO`.

Settings come from the environment by name. The script passes the names below to the container without their values, so a token is never written to a file or to argv. An empty value counts as unset.

| Name | Default | Used by | Meaning |
|---|---|---|---|
| `START` | none, required | ingest, query, mixed | The `--start` the dataset was generated with |
| `INGEST_TOKEN` | none, required | ingest, query, mixed | Bearer token for `/v1/*` |
| `API_TOKEN` | none, required | ingest, query, mixed | Bearer token for `/api/*` |
| `INGEST_URL` | `http://127.0.0.1:4318` | ingest, query, mixed | OTLP listener |
| `API_URL` | `http://127.0.0.1:8080` | ingest, query, mixed | Query API listener |
| `RAMP_START` | 2 | ingest | Batches per second of the first step |
| `RAMP_STEP` | 2 | ingest | Batches per second added by each step |
| `STEP_SECONDS` | 30 | ingest | Length of one step |
| `MAX_STEPS` | 10 | ingest | Number of steps |
| `LATENCY_TARGET_MS` | 1000 | ingest | p95 a step must stay under to be sustained |
| `DURATION_SECONDS` | 60 for query, 300 for mixed | query, mixed | Length of the timed run |
| `INGEST_PER_MINUTE` | 4 | mixed | Batches posted per minute |

## Dataset

Generate the dataset with a recent `--start`, as described under "Times" in [../crates/dataset-gen/README.md](../crates/dataset-gen/README.md). Ingest sets aside records older than Retention, so a `day` dataset needs `--start` between now - 7 days and now - 23 hours. `START` must equal the generator's `--start`, because the query windows are computed from it and from the number of files.

`ingest` and `mixed` need a store with no log on the scenario's day, from `START` to the last nanosecond of `START` + 1 day. A Batch posted twice answers 200 and is stored once (ADR 0016), so logs on that day would hide what is measured. Logs on earlier days are a full store and pass (ADR 0056). Setup counts the logs of that day and refuses a store that holds any. A run interrupted before its first log Batch is not detected. `query` loads the whole dataset itself in setup, which is untimed, and counts those requests under the endpoint `load`. It does not check that the store was empty.

No scenario posts a file twice, because a repeat would be deduplicated.

## Scenarios

**ingest** posts the dataset in time order with a ramping arrival rate. Step `i` lasts `STEP_SECONDS` at `RAMP_START + i * RAMP_STEP` Batches per second, for `MAX_STEPS` steps. Each step has a planned count, the number of arrivals it should produce. Step 0 plans one fewer than rate times `STEP_SECONDS`, because k6 places the first arrival one interval after the start. A step is sustained when all of these hold:

- no response was refused or timed out,
- the dataset did not run out during the step,
- p95 of the ok responses is at most `LATENCY_TARGET_MS`,
- ok responses are at least 95% of the planned count.

`highest_sustained_rate` is the rate of the last step in the leading run of sustained steps, or null when step 0 is not sustained. A step after the first failed step is never sustained, even if it passes alone. The ramp is not aborted. The whole ramp always runs, and the limit comes from the per-step counts in the summary.

`limit_reached` is true only when the leading run ended because of a refusal, a timeout, the p95 target or the 95% floor, and no response was unexpected. A step that ran out of Batches is never sustained, and it does not show a limit by itself: when the dataset runs out, `dataset_exhausted` is true and `limit_reached` is false unless the ending step also had a refusal, timeout or slow p95. Raise the rate only as far as the dataset lasts. The `day` dataset has 5760 Batches.

**query** runs one closed-loop virtual user for `DURATION_SECONDS`. Each iteration runs the query set of #612 back to back, in this order. The endpoint names are:

- `logs.text-search`
- `logs.severity-counts`
- `metrics.p95-by-service`
- `metrics.rate`
- `metrics.names`
- `traces.search`
- `traces.lookup`

In `query` only, each iteration then runs four week-long variants. Each covers the 7 days that end where its base endpoint's window ends, with no clamp at `START`, so on a store that holds less than a week the missing days are empty. The endpoint names are:

- `logs.text-search.week`
- `logs.severity-counts.week`
- `metrics.app-p95-by-service.week`
- `traces.search.week`

`metrics.app-p95-by-service.week` is p95 of `http.server.request.duration` by `service.name`, filtered on `host.name` `host-3`, at a 1 h step. The filter keeps the 40 app Series: a week of them, plus a baseline day, is at most 921,600 Points, under the store's 2,000,000-Point read cap, which the unfiltered metric (608 Series) would exceed. A metric query is capped at 1000 steps, and 1 h is the step the UI picks for 7 days.

The query windows end at the last file of the dataset. `traces.lookup` reads the Trace that setup found.

**mixed** posts steady ingest at `INGEST_PER_MINUTE` Batches per minute and runs the query virtual user at the same time, both for `DURATION_SECONDS`. The default of 4 per minute is oracle1's rate of 5760 Batches per day. The ingest posts the unstored tail of the dataset, the last `ceil(INGEST_PER_MINUTE * DURATION_SECONDS / 60)` Batches in time order, and setup loads the rest. Setup fails when the dataset is smaller than that tail.

## Responses

Every response is classified. Only `unexpected` fails a run. Refusals and timeouts are counted, and they end the sustained run of the ramp.

| Class | Response |
|---|---|
| `ok` | Ingest: 200 with an empty body. Query: 200 with a JSON body whose result field is non-empty (`logs`, `groups`, `metrics`, `traces`, `spans`) or whose `total` is a positive integer |
| `refused` | 503 with "too many requests in flight", or an ingest 503 with "writer is not available" (the writer queue is full, ADR 0053) |
| `timeout` | 408, a k6 request timeout (status 0, code 1050), or a query 503 with "timed out", the search deadline of #619 |
| `unexpected` | Anything else, including a 200 ingest with a body (a partial success), a 200 query with an empty or malformed body, the disk-cap and "write failed" 503s, a query 503 "storage is not available", and connection errors |

A 503 "timed out" on an ingest is `unexpected`. An exception while an iteration runs is also counted `unexpected`.

## JSON summary

Each run writes `OUT/<scenario>.json`, after deleting an older file of that name. Times are in milliseconds.

```
scenario             "ingest", "query" or "mixed"
passed               true when no response was unexpected
start                START
full_store           true when the run started from the snapshot of FULL_STORE=1
snapshot_days        6 on a full store, null otherwise
files                { logs, metrics, traces }: files found in DATA
duration_seconds     DURATION_SECONDS, or MAX_STEPS * STEP_SECONDS for ingest
totals               { requests, ok, refused, timeouts, errors }, without `load`
endpoints            one entry per endpoint, see below
dropped_iterations   arrivals k6 could not start, for the run; 0 for query
ingest               null, or the ramp result for the ingest scenario
```

`endpoints` has the ingest endpoints `logs.ingest`, `metrics.ingest` and `traces.ingest` (ingest and mixed), the seven query endpoints (query and mixed), the four `.week` endpoints (query only), and `load` (all three). Each entry holds:

```
requests, ok, refused, refused_by_reason, timeouts, errors
throughput_per_second   ok responses divided by duration_seconds; null for load
latency_ms              { p50, p95, p99, max } of the ok responses; null for load, or when ok is 0
```

Setup is not in `duration_seconds`. `load` has counts only. `errors` counts the `unexpected` responses. An exception in an iteration counts in `totals.errors` and `passed`, but in no endpoint.

`ingest` holds:

```
latency_target_ms         LATENCY_TARGET_MS
steps                     per step: { rate, planned, ok, refused, refused_by_reason, timeouts, p95_ms, sustained }
highest_sustained_rate    Batches per second, or null
limit_reached             boolean
dataset_exhausted         true when any step ran out of Batches
```

`p95_ms` is null for a step with no ok response.

`refused_by_reason` is `{in_flight, writer_unavailable, other}`, in each endpoint entry and each step. `in_flight` counts a 503 with "too many requests in flight". `writer_unavailable` counts the ingest 503 with "writer is not available" (ADR 0053). `other` counts any other refused response, and is always 0 until another response is classified refused (ADR 0048, ADR 0053). The three sum to `refused`.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The run passed |
| 99 | A response was unexpected during the run, and the threshold aborted it |
| 255 | Setup failed: an empty or wrong dataset, a store with a log on the scenario's day, an unreachable server, a failed load, or a self-check mismatch |
| 2 | Usage error from `scripts/load.sh`, which writes no summary |

`scripts/oracle2.sh` treats a non-zero exit, or a missing summary, as a failed run. A failed run may still leave a summary with `passed` false.

## Self-check

`scripts/load.sh check` runs the classification and ramp tests against synthetic responses, with no server and no data. It also checks the refusal reasons, their tags, thresholds and summary keys, including `full_store` and `snapshot_days` for each scenario, the request of the scenario's day check, that a failed setup post puts its status and body in the error message, and the exact request of every query endpoint, path, result key and window, for query and mixed, on a fixed START and set of ends. It prints `check passed`, and exits 255 on a mismatch.

## Known limits

- The servers' 10 s header read timeout can close an idle keep-alive connection between the mixed ingest posts, which are 15 s apart by default. A rare reset then counts as `unexpected`.
- At high rates the k6 client on the workstation can be the limit instead of tinyobserve. The runner records `dropped_iterations` and the k6 container's CPU to tell the two apart, with the workstation CPU as context.
- The `day` dataset can run out before tinyobserve refuses anything. Then `dataset_exhausted` is true and no limit was found.

## Local smoke check

This checks that the scenarios run. It produces no results.

```sh
cargo build --release -p tinyobserve -p tinyobserve-dataset-gen
START=$(( $(date +%s) - 3600 ))
target/release/tinyobserve-dataset-gen --out /tmp/small --size small --start "$START"
INGEST_TOKEN=$(openssl rand -hex 32)
API_TOKEN=$(openssl rand -hex 32)
cat > /tmp/smoke.toml <<EOF
[ingest]
listen = "127.0.0.1:4318"
tokens = ["$INGEST_TOKEN"]
[storage]
data_dir = "/tmp/smoke-store"
[api]
listen = "127.0.0.1:8080"
tokens = ["$API_TOKEN"]
EOF
export START INGEST_TOKEN API_TOKEN
```

Start `target/release/tinyobserve --config /tmp/smoke.toml`, then run `scripts/load.sh check` and the scenarios. The `small` dataset has 60 files, so give the ingest small knobs. Four steps of 5 s at 1 to 4 Batches per second post about 50 Batches:

```sh
RAMP_START=1 RAMP_STEP=1 STEP_SECONDS=5 MAX_STEPS=4 scripts/load.sh ingest /tmp/small /tmp/out
```

With `MAX_STEPS=6` the dataset runs out. Then `dataset_exhausted` is true and `limit_reached` is false: no limit was found. `mixed` fails in setup when the dataset is smaller than its ingest tail, so keep `DURATION_SECONDS` short:

```sh
scripts/load.sh query /tmp/small /tmp/out
DURATION_SECONDS=60 scripts/load.sh mixed /tmp/small /tmp/out
```

`ingest` and `mixed` each need a store with no log on the scenario's day, which is the dataset's `START` day. Stop tinyobserve, delete `/tmp/smoke-store`, and start it again before each of them, or generate a new dataset whose `--start` is at least a day from the previous one's and pass it as `START`. Then read `/tmp/out/ingest.json`, `/tmp/out/query.json` and `/tmp/out/mixed.json`.
