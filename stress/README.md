# Stress test

A k6 test that ramps OTLP ingest and API queries against tinyobserve running in a memory and CPU limited container, to find where it breaks. It is not part of CI or the Gate.

## What it measures

- `metrics_ingest` and `logs_ingest` post protobuf batches to `/v1/metrics` and `/v1/logs`, with an arrival rate that rises linearly over the run, past capacity.
- `queries` runs a few constant VUs that post `/api/metrics/query` and `/api/logs/search` over the last 15 minutes, so query latency is measured under write load.
- Each ingest request is tagged `ok` (200), `shed` (503), `timeout` or `error` (anything else, including connection resets). The summary has `ingest_outcome`, `ingest_latency` and `ingest_units_accepted` per signal, and `query_outcome` and `query_latency` per query.
- `dropped_iterations` counts requests k6 could not start because its VUs were busy. A high value means the target slowed down.
- After the load, a teardown query reports `verify_metric_groups_with_points` and `verify_log_records_found`: both must be above 0 for the accepted data to be readable.
- The thresholds only create the per-outcome sub-metrics, and k6 exits 99 on them. The script ignores the exit code.

## Run

Needs Docker and openssl.

```sh
scripts/stress.sh [duration]   # default 10m
STRESS_MEMORY=512m STRESS_CPUS=1 METRICS_RATE_END=200 scripts/stress.sh 5m
```

The script builds the image from the Dockerfile, starts tinyobserve with `--memory` and `--memory-swap` equal to `STRESS_MEMORY` and `--cpus` equal to `STRESS_CPUS`, and runs k6 on the same Docker network. tinyobserve is also pinned to the first CPUs (`--cpuset-cpus`, one per whole `STRESS_CPUS`) and k6 to the remaining ones, so the client does not compete with it. The script stops when the host has no CPU left for k6. Each request is pre-encoded once per VU, and an iteration only patches the timestamps, so counter and histogram values repeat. Everything is removed on exit.

## Knobs

Environment variables, all optional:

| Variable | Default | Meaning |
| --- | --- | --- |
| `STRESS_MEMORY` | `1g` | Container memory and swap limit (the production host has about 951 MB) |
| `STRESS_CPUS` | `2` | Container CPU limit |
| `METRICS_RATE_START`, `METRICS_RATE_END` | `1`, `100` | Metrics requests per second at the start and at the end of the ramp |
| `LOGS_RATE_START`, `LOGS_RATE_END` | `1`, `100` | The same for logs |
| `METRICS_MAX_VUS`, `LOGS_MAX_VUS` | `200` | VU ceiling per ingest scenario (`*_PREALLOCATED_VUS`, default 50) |
| `HOSTS` | `20` | Distinct `host.name` values. Series count is `HOSTS` x `SERIES_PER_HOST` x 3 metrics |
| `SERIES_PER_HOST` | `10` | Series per host and metric (label `series`) |
| `HOSTS_PER_REQUEST` | `5` | Resources in one metrics batch |
| `LOGS_PER_REQUEST` | `300` | Records in one logs batch |
| `LOG_SERVICES` | `5` | Distinct `service.name` values |
| `TEMPLATES` | `4` | Pre-encoded batches per VU and signal, cycled with different hosts or services. Only timestamps change between requests |
| `QUERY_VUS` | `3` | Query VUs |
| `REQUEST_TIMEOUT` | `10s` | Per-request timeout |

## Results

`target/stress/<run>/` holds:

- `summary.json`: the k6 summary (`--summary-export`), and `k6.log` with the printed summary.
- `k6-points.csv.gz`: every k6 sample with its timestamp, to see at which rate shedding started.
- `samples.csv`: container memory and CPU every 5 s (cgroup `memory.current`, `memory.peak`, CPU time, throttled periods, docker stats, and the k6 container CPU to show whether the client was saturated).
- `peak.txt`: peak memory (cgroup `memory.peak`, when readable), OOM state and CPU throttling.
- `run.txt` and `tinyobserve.log`: the run settings and the service log.
