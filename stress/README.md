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

The script builds the image from the Dockerfile, starts tinyobserve with `--memory` equal to `STRESS_MEMORY`, `--memory-swap` equal to `STRESS_SWAP` and `--cpus` equal to `STRESS_CPUS`, and runs k6 on the same Docker network. tinyobserve is also pinned to the first CPUs (`--cpuset-cpus`, one per whole `STRESS_CPUS`) and k6 to the remaining ones, so the client does not compete with it. The script stops when the host has no CPU left for k6. Each request is pre-encoded once per VU, and an iteration only patches the timestamps, so counter and histogram values repeat. Everything is removed on exit.

### On another host

With `STRESS_HOST=user@host`, tinyobserve runs on that host and k6 runs here. The script copies the image over SSH, runs every tinyobserve and helper command as `ssh user@host sudo docker ...`, publishes the ports on the host's loopback only, and reaches them through an SSH tunnel. The user needs passwordless `sudo` for `docker`. tinyobserve may then take every CPU of the host, because k6 does not share it.

```sh
STRESS_HOST=ubuntu@vm STRESS_MEMORY=256m STRESS_SWAP=-1 QUERY_VUS=1 scripts/stress.sh 3m
```

### A sweep over `max_in_flight`

`scripts/stress-sweep.sh CAPS RATES [duration]` runs `scripts/stress.sh` once per pair, at a constant rate per signal, and writes `summary.md`, `summary.csv` and `summary.svg` to `target/stress/sweep-<date>/` with `stress/sweep.py`. Give the caps in a shuffled order. [docs/ingest-concurrency.md](../docs/ingest-concurrency.md) has the results.

```sh
STRESS_HOST=ubuntu@vm STRESS_MEMORY=256m STRESS_SWAP=-1 QUERY_VUS=1 scripts/stress-sweep.sh "4 32 1 16 2 8" "8 20" 3m
```

## Knobs

Environment variables, all optional:

| Variable | Default | Meaning |
| --- | --- | --- |
| `STRESS_HOST` | none | Run tinyobserve on this SSH host instead of here |
| `STRESS_MEMORY` | `1g` | Container memory limit (the systemd unit sets `MemoryMax=256M`) |
| `STRESS_SWAP` | `STRESS_MEMORY` | Container memory plus swap limit, `-1` for unlimited swap as under systemd |
| `STRESS_CPUS` | `2` | Container CPU limit |
| `STRESS_MAX_IN_FLIGHT` | default | `ingest.max_in_flight` in the tinyobserve config |
| `METRICS_RATE_START`, `METRICS_RATE_END` | `1`, `100` | Metrics requests per second at the start and at the end of the ramp |
| `LOGS_RATE_START`, `LOGS_RATE_END` | `1`, `100` | The same for logs |
| `METRICS_MAX_VUS`, `LOGS_MAX_VUS` | `200` | VU ceiling per ingest scenario (`*_PREALLOCATED_VUS`, default 50) |
| `HOSTS` | `20` | Distinct `host.name` values. Series count is `HOSTS` x `SERIES_PER_HOST` x 3 metrics |
| `SERIES_PER_HOST` | `10` | Series per host and metric (label `series`) |
| `HOSTS_PER_REQUEST` | `5` | Resources in one metrics batch |
| `LOGS_PER_REQUEST` | `300` | Records in one logs batch |
| `LOGS_BODY` | none | A logs body written by `stress/logs-body.py RECORDS FILE`, for batches too large to encode in k6. Set `LOGS_PER_REQUEST` to the same count |
| `LOG_SERVICES` | `5` | Distinct `service.name` values |
| `TEMPLATES` | `4` | Pre-encoded batches per VU and signal, cycled with different hosts or services. Only timestamps change between requests |
| `QUERY_VUS` | `3` | Query VUs |
| `REQUEST_TIMEOUT` | `10s` | Per-request timeout |

## Results

`target/stress/<run>/` holds:

- `summary.json`: the k6 summary (`--summary-export`), and `k6.log` with the printed summary.
- `k6-points.csv.gz`: every k6 sample with its timestamp, to see at which rate shedding started.
- `samples.csv`: container memory and CPU every 5 s, or slower through SSH (cgroup `memory.current`, `memory.peak`, CPU time, throttled periods, docker stats, the k6 container CPU to show whether the client was saturated, and the host's steal time from `/proc/stat`).
- `refused.json`: `tinyobserve.ingest.refused` per reason, read after the self-metrics flush that follows the load.
- `peak.txt`: peak memory (cgroup `memory.peak`, when readable), OOM state and CPU throttling.
- `run.txt` and `tinyobserve.log`: the run settings and the service log.
