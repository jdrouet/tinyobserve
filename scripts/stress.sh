#!/usr/bin/env bash
# Ramps OTLP ingest and API queries against a jailed tinyobserve to find where it breaks.
# Usage: scripts/stress.sh [duration]. Knobs are in stress/README.md.
# With STRESS_HOST=user@host, tinyobserve runs there through `ssh sudo docker` and k6 runs here through an SSH tunnel.
set -euo pipefail

K6=grafana/k6@sha256:3d8e5c7f1d53ec59408c2ffbd9943602a0985ffcbd4a2430ec00f3ffca89796e
TOOLS=alpine:3.24
IMAGE=tinyobserve:stress
KNOBS='^(HOSTS|SERIES_PER_HOST|HOSTS_PER_REQUEST|LOGS_PER_REQUEST|LOG_SERVICES|METRICS_[A-Z_]+|LOGS_[A-Z_]+|QUERY_VUS|REQUEST_TIMEOUT)='

STRESS_HOST="${STRESS_HOST:-}"
STRESS_MEMORY="${STRESS_MEMORY:-1g}"
STRESS_SWAP="${STRESS_SWAP:-$STRESS_MEMORY}"
STRESS_MAX_IN_FLIGHT="${STRESS_MAX_IN_FLIGHT:-}"
STRESS_STORE="${STRESS_STORE:-}"
STRESS_CPUS="${STRESS_CPUS:-2}"
SAMPLE_INTERVAL=5
TINY_CPUSET=""
K6_CPUSET=""

DURATION="${1:-10m}"
cd "$(dirname "$0")/.."

RUN="st-$(date -u +%Y%m%dT%H%M%SZ)"
OUT="target/stress/$RUN"
LABEL="tinyobserve.stress=$RUN"
TINY="$RUN-tinyobserve"
HELPER="$RUN-helper"
K6C="$RUN-k6"
TMP=""
CGROUP=""
INGEST=""
API=""
TUNNEL=""
INGEST_PORT=14318
API_PORT=18080
SSH=(ssh -o BatchMode=yes -o ControlMaster=auto -o "ControlPath=${XDG_RUNTIME_DIR:-/tmp}/stress-ssh-%C" -o ControlPersist=120)

command -v docker >/dev/null || { echo "missing prerequisite: docker" >&2; exit 1; }
command -v openssl >/dev/null || { echo "missing prerequisite: openssl" >&2; exit 1; }

# Runs docker where tinyobserve runs: here, or on STRESS_HOST.
rdocker() {
  if [ -n "$STRESS_HOST" ]; then
    "${SSH[@]}" "$STRESS_HOST" "sudo docker $(printf '%q ' "$@")"
  else
    docker "$@"
  fi
}

cleanup() {
  trap - EXIT INT TERM
  set +e
  [ -n "$TUNNEL" ] && kill "$TUNNEL" 2>/dev/null
  docker ps -aq --filter "label=$LABEL" | xargs docker rm -f -v >/dev/null 2>&1
  if [ -n "$STRESS_HOST" ]; then
    rdocker ps -aq --filter "label=$LABEL" | xargs -r -I{} "${SSH[@]}" "$STRESS_HOST" sudo docker rm -f -v {} >/dev/null 2>&1
    "${SSH[@]}" -O exit "$STRESS_HOST" 2>/dev/null
  fi
  rdocker network rm "$RUN" >/dev/null 2>&1
  rdocker volume rm "$RUN-data" >/dev/null 2>&1
  [ -n "$TMP" ] && rm -rf "$TMP"
  return 0
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

write_config() {
  mkdir -p "$TMP/tinyobserve"
  INGEST="$(openssl rand -hex 32)"
  API="$(openssl rand -hex 32)"
  sed -e "s/replace-with-ingest-token/$INGEST/" -e "s/replace-with-api-token/$API/" \
    deploy/config.container.toml > "$TMP/tinyobserve/config.toml"
  if [ -n "$STRESS_MAX_IN_FLIGHT" ]; then
    sed -i "/^\[ingest\]/a max_in_flight = $STRESS_MAX_IN_FLIGHT" "$TMP/tinyobserve/config.toml"
  fi
  chmod 0644 "$TMP/tinyobserve/config.toml"
}

# tinyobserve gets the first CPUs, k6 the rest, so the client never competes with the target.
# On STRESS_HOST k6 runs elsewhere, so tinyobserve may take every CPU.
split_cpus() {
  local ncpu need
  ncpu="$(rdocker info --format '{{.NCPU}}')"
  need="$(awk -v c="$STRESS_CPUS" 'BEGIN {n = int(c); if (n < c) n++; print n}')"
  if [ -n "$STRESS_HOST" ]; then
    [ "$need" -ge 1 ] && [ "$ncpu" -ge "$need" ] || { echo "$STRESS_HOST has $ncpu CPUs, STRESS_CPUS asks for $need" >&2; exit 1; }
    TINY_CPUSET="0-$((need - 1))"
    K6_CPUSET="0-$(($(docker info --format '{{.NCPU}}') - 1))"
    return 0
  fi
  if [ "$need" -lt 1 ] || [ "$ncpu" -lt $((need + 1)) ]; then
    echo "need at least $((need + 1)) host CPUs ($need for tinyobserve, 1 for k6), docker reports $ncpu" >&2
    exit 1
  fi
  TINY_CPUSET="0-$((need - 1))"
  K6_CPUSET="$need-$((ncpu - 1))"
}

ship_image() {
  [ -n "$STRESS_HOST" ] || return 0
  docker save "$IMAGE" | gzip -1 | "${SSH[@]}" "$STRESS_HOST" 'gunzip | sudo docker load -q' >/dev/null
}

# The config is copied in as a tar stream, so the same command works through ssh.
start_tinyobserve() {
  local ports=() store=()
  [ -z "$STRESS_STORE" ] || store=(-e "TINYOBSERVE_EXPERIMENT_STORE=$STRESS_STORE")
  [ -z "$STRESS_HOST" ] || ports=(-p "127.0.0.1:$INGEST_PORT:4318" -p "127.0.0.1:$API_PORT:8080")
  rdocker create --name "$TINY" --network "$RUN" --network-alias stress-tinyobserve "${ports[@]}" "${store[@]}" \
    --label "$LABEL" --memory="$STRESS_MEMORY" --memory-swap="$STRESS_SWAP" --cpus="$STRESS_CPUS" --cpuset-cpus="$TINY_CPUSET" \
    -v "$RUN-data:/var/lib/tinyobserve" "$IMAGE" >/dev/null
  tar -C "$TMP" -c tinyobserve | rdocker cp - "$TINY:/etc/"
  rdocker start "$TINY" >/dev/null
}

open_tunnel() {
  [ -n "$STRESS_HOST" ] || return 0
  ssh -o BatchMode=yes -o ExitOnForwardFailure=yes -N \
    -L "$INGEST_PORT:127.0.0.1:$INGEST_PORT" -L "$API_PORT:127.0.0.1:$API_PORT" "$STRESS_HOST" &
  TUNNEL=$!
}

start_helper() {
  rdocker run -d --name "$HELPER" --pid=host --cgroupns=host --network "$RUN" \
    --label "$LABEL" "$TOOLS" sleep infinity >/dev/null
}

# Without a readable cgroup the CSV keeps the docker stats columns only and memory.peak is unavailable.
resolve_cgroup() {
  local pid id line dir
  pid="$(rdocker inspect -f '{{.State.Pid}}' "$TINY")"
  id="$(rdocker inspect -f '{{.Id}}' "$TINY")"
  line="$(rdocker exec "$HELPER" sed -n 's/^0:://p' "/proc/$pid/cgroup" 2>/dev/null || true)"
  for dir in "/sys/fs/cgroup$line" "/sys/fs/cgroup/docker/$id" "/sys/fs/cgroup/system.slice/docker-$id.scope"; do
    if [ "$dir" != /sys/fs/cgroup ] && rdocker exec "$HELPER" test -r "$dir/memory.current"; then
      CGROUP="$dir"
      return 0
    fi
  done
  echo "warning: cannot read the cgroup of $TINY, memory.peak is unavailable" >&2
}

cgroup_read() {
  [ -n "$CGROUP" ] || return 0
  rdocker exec "$HELPER" cat "$CGROUP/$1" 2>/dev/null || true
}

wait_ready() {
  local i=0
  until rdocker exec "$HELPER" wget -q -O /dev/null http://stress-tinyobserve:8080/; do
    i=$((i + 1))
    [ "$i" -lt 60 ] || { echo "tinyobserve did not become ready" >&2; rdocker logs "$TINY" >&2; exit 1; }
    sleep 1
  done
}

write_run_info() {
  {
    echo "run: $RUN"
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "commit: $(git rev-parse HEAD)"
    echo "duration: $DURATION"
    echo "memory: $STRESS_MEMORY"
    echo "cpus: $STRESS_CPUS"
    echo "tinyobserve cpuset: $TINY_CPUSET"
    echo "k6 cpuset: $K6_CPUSET"
    echo "host: ${STRESS_HOST:-local}"
    echo "swap: $STRESS_SWAP"
    echo "max_in_flight: ${STRESS_MAX_IN_FLIGHT:-default}"
    echo "store: ${STRESS_STORE:-sqlite}"
    echo "cgroup: ${CGROUP:-unavailable}"
    rdocker info --format 'NCPU: {{.NCPU}}
MemTotal: {{.MemTotal}}
KernelVersion: {{.KernelVersion}}'
    echo "image: $K6"
    env | grep -E "$KNOBS" || true
  } > "$OUT/run.txt"
}

# The k6 container runs as the caller so it can write into the results directory.
start_k6() {
  local line args=(-e "DURATION=$DURATION") net=(--network "$RUN") urls=(-e INGEST_URL=http://stress-tinyobserve:4318 -e API_URL=http://stress-tinyobserve:8080)
  if [ -n "${LOGS_BODY:-}" ]; then
    args+=(-v "$(realpath "$LOGS_BODY"):/logs-body.bin:ro" -e LOGS_BODY_FILE=/logs-body.bin)
  fi
  if [ -n "$STRESS_HOST" ]; then
    net=(--network host)
    urls=(-e "INGEST_URL=http://127.0.0.1:$INGEST_PORT" -e "API_URL=http://127.0.0.1:$API_PORT")
  fi
  while read -r line; do
    args+=(-e "$line")
  done < <(env | grep -E "$KNOBS" || true)
  docker run -d --name "$K6C" "${net[@]}" --label "$LABEL" --user "$(id -u):$(id -g)" --cpuset-cpus="$K6_CPUSET" \
    -v "$PWD/stress:/stress:ro" -v "$PWD/$OUT:/out" \
    "${urls[@]}" \
    -e "INGEST_TOKEN=$INGEST" -e "API_TOKEN=$API" "${args[@]}" \
    "$K6" run --quiet --summary-export /out/summary.json --out csv=/out/k6-points.csv.gz /stress/k6.js >/dev/null
}

k6_running() {
  [ "$(docker inspect -f '{{.State.Running}}' "$K6C")" = true ]
}

sample() {
  local began=$SECONDS left stat cpu k6cpu steal
  stat="$(rdocker stats --no-stream --format '{{.MemUsage}},{{.CPUPerc}}' "$TINY" 2>/dev/null || echo ',')"
  cpu="$(cgroup_read cpu.stat | awk '$1 == "usage_usec" {u = $2} $1 == "nr_throttled" {t = $2} END {print u "," t}')"
  k6cpu="$(docker stats --no-stream --format '{{.CPUPerc}}' "$K6C" 2>/dev/null || true)"
  steal="$(rdocker exec "$HELPER" cat /proc/stat 2>/dev/null | awk '$1 == "cpu" {print $9}')"
  echo "$(date +%s),$(cgroup_read memory.current),$(cgroup_read memory.peak),$cpu,$stat,$k6cpu,$steal" >> "$OUT/samples.csv"
  left=$((SAMPLE_INTERVAL - (SECONDS - began)))
  [ "$left" -le 0 ] || sleep "$left"
}

sample_until_k6_exits() {
  echo "epoch,memory_current,memory_peak,usage_usec,nr_throttled,docker_mem,docker_cpu,k6_cpu,host_steal_ticks" > "$OUT/samples.csv"
  while k6_running; do
    sample
  done
}

# Self-metrics flush once a minute, so wait for the flush that follows the last request.
save_refusals() {
  local end start
  sleep 65
  end="$(date +%s)000000000"
  start="$(( $(date +%s) - 3600 ))000000000"
  rdocker exec "$HELPER" wget -q -O - --header "Authorization: Bearer $API" --header 'Content-Type: application/json' \
    --post-data "{\"name\":\"tinyobserve.ingest.refused\",\"start_unix_nano\":\"$start\",\"end_unix_nano\":\"$end\",\"step_nanos\":\"3600000000000\",\"aggregation\":\"last\",\"by\":[\"reason\"]}" \
    http://stress-tinyobserve:8080/api/metrics/query > "$OUT/refused.json" || echo "warning: cannot read tinyobserve.ingest.refused" >&2
}

finish() {
  local peak
  peak="$(cgroup_read memory.peak)"
  {
    echo "memory_peak_bytes: ${peak:-unavailable}"
    rdocker inspect -f 'tinyobserve: oom_killed={{.State.OOMKilled}} exit_code={{.State.ExitCode}} running={{.State.Running}} restarts={{.RestartCount}}' "$TINY"
    echo "cgroup_oom_kill: $(cgroup_read memory.events | awk '$1 == "oom_kill" {print $2}')"
    echo "cgroup_cpu_stat:"
    cgroup_read cpu.stat
  } > "$OUT/peak.txt"
  docker logs "$K6C" > "$OUT/k6.log" 2>&1 || true
  rdocker logs "$TINY" > "$OUT/tinyobserve.log" 2>&1 || true
  cat "$OUT/peak.txt"
  echo "k6 exit code: $(docker inspect -f '{{.State.ExitCode}}' "$K6C")"
  echo "results: $OUT"
}

main() {
  TMP="$(mktemp -d)"
  mkdir -p "$OUT"
  docker build -t "$IMAGE" .
  split_cpus
  write_config
  ship_image
  rdocker network create --label "$LABEL" "$RUN" >/dev/null
  rdocker volume create --label "$LABEL" "$RUN-data" >/dev/null
  start_tinyobserve
  open_tunnel
  start_helper
  resolve_cgroup
  wait_ready
  docker pull -q "$K6" >/dev/null
  write_run_info
  start_k6
  sample_until_k6_exits
  save_refusals
  finish
}

main
