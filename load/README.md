# Load scenarios

k6 scripts that load a running tinyobserve with the dataset of `tinyobserve-dataset-gen` (ADR 0046, ADR 0048, #613). The release build never includes them, and CI never runs them.

## Where to measure

Measurements are taken only on oracle2, through `scripts/oracle2.sh`, which writes the results described in [docs/experiments/results/README.md](../docs/experiments/results/README.md). tinyobserve runs on oracle2 and k6 runs off the VM, on the workstation, so every latency includes the network and the runner records the round trip. A local run on the `small` dataset is a smoke check that the scenarios work, and its numbers are not results.

## Compose stack

`scripts/load-stack.sh` runs a scenario on any machine with Docker, against tinyobserve capped to a Raspberry Pi 4B (ADR 0054). Each run starts with an empty store and a fresh dataset, unless `FULL_STORE=1` (see "Full store"), and the script exits with k6's exit code.

```
scripts/load-stack.sh ingest|query|mixed OUT
scripts/load-stack.sh suite OUT
scripts/load-stack.sh compare BASE CANDIDATE
```

The settings of the table below pass through from the environment. `START`, the tokens and the URLs are set by the stack. Five more names apply:

| Name | Default | Meaning |
|---|---|---|
| `SIZE` | `day` | Dataset size, `day` or `small` |
| `ENGINE` | `sqlite` | Storage engine of logs, metrics and traces, `sqlite` or `parquet` (ADR 0054) |
| `FULL_STORE` | unset | `1` runs the scenario on a store that holds 6 days |
| `TINYOBSERVE_CPUS` | `1.2` | CPU cap for tinyobserve |
| `TINYOBSERVE_MEMORY` | `4g` | Memory cap for tinyobserve, with no swap |

A smoke run of the ramp on `small`:

```sh
SIZE=small RAMP_START=1 RAMP_STEP=1 STEP_SECONDS=5 MAX_STEPS=4 scripts/load-stack.sh ingest /tmp/out
```

### Full store

`FULL_STORE=1 scripts/load-stack.sh ingest|query|mixed OUT` runs the scenario on a store that already holds 6 days, the days before the scenario's own day (ADR 0055, ADR 0056, ADR 0057). `SIZE` is `small` or `day`, and `date` converts a Unix time, either GNU (`-d @N`) or BSD (`-r N`). The run length is `MAX_STEPS * STEP_SECONDS` for ingest and `DURATION_SECONDS` for query and mixed. Each value is 1 to 9 digits, and an ingest value is at least 1. The length is at most 54000 s, because a run budgets 3 h of setup and build time plus its length, and a snapshot is reused for up to 6 h. Anything else exits 2, except an unusable `date`, which exits 1.

- **Build.** The first run builds the snapshot into the volume `tinyobserve-load-snapshot`: 6 days of the dataset, each with its own start and seed, ingested through the storage adapter by uncapped benches, one per Signal. With `ENGINE=parquet` the days are then compacted, as tinyobserve would do on its first tick, so that the compaction does not run during the measurement.
- **Reuse.** A later run reuses the snapshot when it is for the same commit, `SIZE` and `ENGINE`, less than 6 h old, and complete. Otherwise the run rebuilds. A snapshot placed by an earlier version of the script is rebuilt too.
- **Copy.** Each run copies the snapshot into an empty store, so the snapshot stays unchanged.
- **Scenario's day.** The 6 days start 7 days before the build, rounded down to a whole minute, and end a day before it or earlier, so they end at or before `START` and never overlap the scenario's day. The load stack keeps logs and traces for 8 days (`load/config.sqlite.toml` and `load/config.parquet.toml`), so Retention keeps the oldest day file until at least a day after the build, past the end of any run that starts within 6 h of it. A run can start at any time of day, and no run is refused because of the UTC placement window.
- **Exit 1.** The run exits 1 when a new snapshot is incomplete, took 6 h or more, or expires too soon, when its oldest day file would be deleted before the run ends, and when a snapshot day is missing after the run.
- **Drop it.** `docker volume rm tinyobserve-load-snapshot` removes the snapshot.

Disk use is large. The build peaks at the store plus the dataset scratch. Each run holds a copy of the store, its own day dataset and the stored day, next to the snapshot. Docker's filesystem (`docker info -f '{{.DockerRootDir}}'`) must stay under tinyobserve's disk cap of 80%. Above it tinyobserve deletes old day files, so a missing day file can come from the disk cap as well as from Retention.

One measurement with `SIZE=day` at commit `83e12ca`, on an Apple M4 laptop with Docker given 10 CPUs and 16 GB: the first build took 54 min (3246 s), the store holds 6.4 GB, and the build peaks at about 15 GB (store plus 8.8 GB of dataset scratch). A second build took 59 min (3551 s). These are one laptop's numbers, not results.

### Suite

`scripts/load-stack.sh suite OUT` runs the four standard runs in order, one command, and writes a summary for each and an index of them to `OUT`:

| Run | Scenario | Store |
|---|---|---|
| `ingest-empty` | ingest | empty |
| `ingest-full` | ingest | 6 days |
| `query-full` | query | 6 days |
| `mixed-full` | mixed | 6 days |

`SIZE`, `ENGINE`, the CPU and memory caps and the scenario settings of the table above apply to every run. `FULL_STORE` is ignored, because each run sets it. The suite needs Docker and `jq`, and the full-store prerequisites of "Full store" apply. It deletes `OUT/index.json` once preflight has passed, so a failed preflight leaves an older index in place, and rewrites it after each run.

Each run writes the JSON summary of "JSON summary" and the suite renames it to `OUT/<run>.json`, for example `OUT/ingest-full.json`. A failed scenario does not stop the later runs. The suite records the run's own exit code, and `file` is null when the run left no summary or one that is not a single JSON object. It does not read `passed`: a run with an unexpected response exits 99. A failed preflight (no `jq`, no Docker, no git checkout) and a failed write to `OUT` or its index stop the suite.

`OUT/index.json` holds `host.cpus`, the logical CPUs of the machine, and `docker`, what Docker reports. On macOS that is the VM, and it is separate from the caps of tinyobserve:

```json
{"commit": "<sha>", "size": "day", "engine": "sqlite", "tinyobserve_cpus": "1.2", "tinyobserve_memory": "4g", "snapshot_days": 6,
 "host": {"cpu_model": "Apple M4", "cpus": 10}, "docker": {"cpus": 10, "memory_bytes": 16757342208},
 "runs": [{"name": "ingest-empty", "scenario": "ingest", "full_store": false, "file": "ingest-empty.json", "exit_code": 0},
          {"name": "ingest-full", "scenario": "ingest", "full_store": true, "file": "ingest-full.json", "exit_code": 99},
          {"name": "query-full", "scenario": "query", "full_store": true, "file": null, "exit_code": 1},
          {"name": "mixed-full", "scenario": "mixed", "full_store": true, "file": "mixed-full.json", "exit_code": 0}]}
```

`commit` is `HEAD`, so uncommitted changes are not recorded. `cpu_model` and `host.cpus` are null when the machine does not report them.

The exit code is 0 when all four runs wrote a summary and exited 0, and 1 otherwise, including a preflight failure. It is 2 on a usage error, including a bad `SIZE`.

The first suite takes more than an hour: the `day` snapshot build took 54 to 59 min on the Apple M4 above, the runs last 300 s, 300 s, 60 s and 300 s by default, and each run adds its own setup. A later run reuses the snapshot only while it passes the rules of "Reuse", so the build runs again when HEAD or `SIZE` changed, or when the snapshot is 6 h old, counted from the start of its build. A suite that builds and then runs for 6 h can rebuild for a later run. Disk use is the one of "Full store".

### Compare

`scripts/load-stack.sh compare BASE CANDIDATE` reads two suite output directories and prints their numbers side by side. It needs `jq`, and reports numbers only: it never judges a slower candidate.

The output has three parts:

- **Warnings.** One line `warning: not comparable: <key> <base> vs <candidate>` for each of `size`, `tinyobserve_cpus`, `tinyobserve_memory`, `snapshot_days`, `host.cpu_model` and `host.cpus` that differs in `index.json`. A missing key counts as null, so null and a value differ. `commit`, `docker` and other keys are not compared. The numbers print after the warnings.
- **Commits.** `base <commit>, candidate <commit>`.
- **Runs.** For each run, a heading `== <run> (base exit <code>, candidate exit <code>) ==` and a table. Runs match by `name`, in the order of BASE, then the runs only CANDIDATE has. A run that has no summary on one side has a heading and a header, and its missing side shows `-`.

Each table has a row of p50, p95 (`latency_ms`) and `throughput/s` for each endpoint, in the order of BASE, then the endpoints only CANDIDATE has. `load` is skipped, because it has counts only. A run with an `ingest` result in either summary ends with a row `highest_sustained_rate` in `batches/s`.

```
== ingest-empty (base exit 0, candidate exit 0) ==
endpoint                          metric              base   candidate    change
logs.ingest                       p50 ms              3.00        4.00    +33.3%
logs.ingest                       p95 ms             20.00       15.46    -22.7%
logs.ingest                       throughput/s        0.00        3.00         -
highest_sustained_rate            batches/s           4.00           -         -
```

A value shows with 2 decimals, and the change from BASE to CANDIDATE with 1 decimal, a sign and `%`. The rounding is jq's `round` on the float, so 1.005 prints as `1.00`. A change that rounds to zero prints `+0.0%`. A value or change of 1e15 or more prints as jq's `tostring` without fixed decimals, and one that is not finite (too large for a double) shows `-`. A value that is missing, null or not a number shows `-`, and so does the change when either side is `-` or BASE is 0.

The exit code is 0 for any numbers, any `exit_code` in the runs and any warnings. It is 1 on unreadable input:

- BASE or CANDIDATE is not a directory.
- `index.json` is missing or is not a single JSON object.
- `runs` is not an array, or an entry is not an object, has a `name` that is not a string, or has a `file` that is neither null nor a plain `*.json` file name.
- A named summary is missing or is not a single JSON object.

A wrong number of arguments exits 2, and a missing `jq` exits 1. Both are failures of the invocation, not of the input.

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

Each run writes `OUT/<scenario>.json`, after deleting an older file of that name. The suite renames it to `OUT/<run>.json`. Times are in milliseconds.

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

`scripts/load-stack.sh check` tests the freshness, Retention and suite logic and `compare` on fixture directories, with no Docker. It prints `check passed`, and exits 1 on a mismatch. Run it by its path, because the compare tests start the script again.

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
