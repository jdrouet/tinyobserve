# Ingest concurrency

This page measures how many OTLP requests tinyobserve should process at once on the smallest host it targets: `ingest.max_in_flight`, which [ADR 0044](adr/0044-ingest-concurrency-stays-at-the-writer-queue-depth.md) keeps at 4. The OTLP server answers 503 with `Retry-After: 1` to a request that arrives while that many are in flight, before it reads the body, and counts it as `busy` (ADR 0043).

## 1. Result

Keep 4. On a 1/8 OCPU VM with a 256 MiB memory limit:

- From 4 up, the cap no longer limits throughput. The storage writer does: one thread with a queue of 4 jobs (ADR 0010). Above 4, refusals move from `busy` to `storage_unavailable`, which comes after the body was read and decoded, so the host spends CPU on data it then refuses.
- Below 4, throughput drops and logs lose against metrics. At cap 1, 49% of log requests were refused against 12% of metric requests at the same offered rate.
- With batches near the 4 MiB body cap, memory grows with the cap: 168 MiB peak at 4 and 205 MiB at 8, against the 200 MiB budget of [memory-budget.md](memory-budget.md) and the `MemoryMax=256M` of the systemd unit. At 16, parallel uploads shared the link, timed out at the 10 second body read timeout, and almost nothing got through.
- Under overload, accepted throughput follows the CPU that the hypervisor gives the VM, not the cap. The same cap accepted 1833 or 719 metric points per second depending on it.

![Accepted throughput, latency, refusals, memory and CPU against max_in_flight](ingest-concurrency.svg)

Each dot is one run. The line goes through the mean of the runs at a cap. The data is in [ingest-concurrency.csv](ingest-concurrency.csv).

## 2. Steady load: 8 metric and 8 log requests per second

About 1200 metric points and 2400 log records per second offered, five times the metric rate of the production host. The host was not short of CPU: every run used about 0.5 cores, of which 0.35 to 0.39 were stolen by the hypervisor.

| `max_in_flight` | Metric points/s | Log records/s | Refused, metrics | Refused, logs | p95, metrics | `busy` | `storage_unavailable` | Memory peak |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 1062 | 1220 | 11.8% | 49.3% | 139 ms | 863 | 0 | 77 MiB |
| 2 | 1118 | 2228 | 7.0% | 7.3% | 181 ms | 211 | 0 | 89 MiB |
| 4 | 1168 | 2334 | 3.2% | 3.2% | 231 ms | 92 | 0 | 115 MiB |
| 8 | 1181 | 2354 | 1.8% | 2.2% | 217 ms | 0 | 60 | 114 MiB |
| 16 | 1195 | 2362 | 0.3% | 1.5% | 220 ms | 0 | 38 | 107 MiB |
| 32 | 1169 | 2272 | 2.7% | 5.4% | 296 ms | 0 | 101 | 77 MiB |

From 4 to 16, throughput is the same within 2%. A higher cap refuses a little less at this load, because a short burst waits in a decoded request instead of getting a 503, but the collector retries a refused batch after 1 second in any case. At 32, latency and refusals rise again.

## 3. Overload: 20 metric and 20 log requests per second

About 3000 metric points and 6000 log records per second offered. Some caps ran twice.

| `max_in_flight` | Metric points/s | Log records/s | Refused, metrics | Refused, logs | p95, metrics | `busy` | `storage_unavailable` | CPU used + stolen |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 1659 | 2275 | 44.4% | 61.9% | 144 ms | 3587 | 0 | 0.83 |
| 2 | 1815 | 3413 | 39.4% | 43.0% | 247 ms | 2740 | 0 | 1.05 |
| 4 | 1833 | 3936 | 38.3% | 33.8% | 377 ms | 2298 | 0 | 1.12 |
| 4 | 719 | 898 | 76.0% | 85.0% | 430 ms | 5747 | 0 | 0.54 |
| 8 | 813 | 964 | 72.9% | 83.9% | 1018 ms | 4 | 5696 | 0.55 |
| 8 | 823 | 926 | 72.2% | 84.4% | 514 ms | 4 | 5499 | 0.55 |
| 16 | 2186 | 3226 | 26.7% | 45.9% | 477 ms | 0 | 2393 | 1.23 |
| 32 | 1980 | 3411 | 33.8% | 43.0% | 467 ms | 0 | 2473 | 1.26 |

The runs split in two groups by the CPU the VM got: about 1.1 to 1.3 cores, or about 0.55. The second cap 4 run and both cap 8 runs fell in the slow group. With 0.55 cores, cap 4 and cap 8 accept the same. No run timed out or failed, and none was killed for memory.

## 4. Large batches

Logs at 3 requests per second, each request 32,000 records in 3.84 MB (92% of the 4 MiB body cap), plus 1 metric request per second, with a 60 second client timeout.

| `max_in_flight` | Log records/s | Log requests accepted | Refused (503) | Failed (408) | p50 | Memory peak |
| --- | --- | --- | --- | --- | --- | --- |
| 4 | 20465 | 129 | 411 | 0 | 5.2 s | 168 MiB |
| 8 | 22769 | 128 | 411 | 0 | 9.2 s | 205 MiB |
| 16 | 1178 | 23 | 267 | 248 | 12.9 s | 161 MiB |

Cap 8 accepts as many requests as cap 4 and needs 37 MiB more. At 16, each upload gets a sixteenth of the link, and the 10 second body read timeout fails half of them.

## 5. How it was measured

- Host: oracle2, an Oracle Cloud VM.Standard.E2.1.Micro like the production host: 2 vCPUs of an AMD EPYC 7J13 with a baseline of 1/8 OCPU, 951 MB of memory, Ubuntu 24.04, x86_64. It ran nothing else apart from an idle container.
- tinyobserve: the release image of the branch, built from the Dockerfile, in a container with `--memory=256m --memory-swap=-1`, as `MemoryMax=256M` with unlimited swap under the systemd unit.
- Load: `scripts/stress-sweep.sh` runs `scripts/stress.sh` per cap at a constant rate for 3 minutes, and the first 30 seconds are left out. A metrics request holds 150 points, a logs request 300 records. One VU queries the API in a loop. k6 runs on a workstation and reaches the VM through an SSH tunnel. Section 4 used `LOGS_BODY` with `stress/logs-body.py 32000`.
- Order: the caps ran shuffled (4, 32, 1, 16, 2, 8), each at both rates, then cap 8 and cap 4 again at the overload rate, then the large batches.
- Refusals: `busy` and `storage_unavailable` come from `tinyobserve.ingest.refused`, read after the self-metrics flush that follows each run. Their sum matched the 503 count that k6 saw in every run.
- CPU: the container's `usage_usec`, plus the VM's steal time from `/proc/stat`, over the run.

## 6. Limits

- The VM's CPU share changes with time. Over an hour of load the share dropped by half, so runs at the same cap differ, as section 3 shows. The steady load stays far enough below the limit to be stable.
- The SSH tunnel is not the WireGuard path that collectors use, and it carries every request over one TCP connection. It slows large uploads more than WireGuard would, which makes section 4 worse at high caps.
- The production host also runs the collector, PostgreSQL and Redis, so tinyobserve gets less CPU there than in this test.
- k6 does not send like a collector. A collector with `num_consumers: 1` has one request in flight per pipeline, so a few hosts are far from 4 at once, except while a queue drains after an outage.

## 7. Repeat it

```sh
STRESS_HOST=ubuntu@vm STRESS_MEMORY=256m STRESS_SWAP=-1 STRESS_CPUS=2 QUERY_VUS=1 \
  scripts/stress-sweep.sh "4 32 1 16 2 8" "8 20" 3m
```

For section 4, generate the body and run each cap:

```sh
stress/logs-body.py 32000 target/logs-32k.bin
STRESS_HOST=ubuntu@vm STRESS_MEMORY=256m STRESS_SWAP=-1 QUERY_VUS=1 STRESS_MAX_IN_FLIGHT=4 \
  LOGS_BODY=target/logs-32k.bin LOGS_PER_REQUEST=32000 LOGS_RATE_START=3 LOGS_RATE_END=3 \
  METRICS_RATE_START=1 METRICS_RATE_END=1 LOGS_MAX_VUS=40 REQUEST_TIMEOUT=60s scripts/stress.sh 3m
```

[stress/README.md](../stress/README.md) describes the scripts and their output. To redraw the plot, run `stress/sweep.py target/stress/plot RUN_DIR...` and copy `target/stress/plot.svg` and `target/stress/plot.csv` here. It also writes a Markdown table.
