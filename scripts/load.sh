#!/usr/bin/env bash
# Runs a load scenario (#613) in the pinned k6 image and exits with k6's exit code.
# Tokens and settings are passed by name from the environment, never in argv.
set -euo pipefail
unset CDPATH

K6_IMAGE="grafana/k6:2.4.0@sha256:d41bb79cd8de5a7ad619b53570e3712633e8bff0937010a5c6c57a4747e7a276"
ENV_NAMES=(START INGEST_TOKEN API_TOKEN INGEST_URL API_URL RAMP_START RAMP_STEP STEP_SECONDS
  MAX_STEPS LATENCY_TARGET_MS DURATION_SECONDS INGEST_PER_MINUTE)
# sh as PID 1 drops untrapped signals, so TERM and INT go on to k6. The container's cgroup
# vanishes at exit, so its CPU is copied out from inside; k6's status is kept.
# shellcheck disable=SC2016 # expands inside the container
WRAPPER='k6 run /load/scenarios.js &
p=$!
trap "kill -TERM $p" TERM INT
wait $p
s=$?
while kill -0 $p 2>/dev/null; do wait $p; s=$?; done
if [ -d /out ]; then cp /sys/fs/cgroup/cpu.stat /out/k6-cpu.stat; fi
exit $s'

usage() {
  echo "usage: scripts/load.sh ingest|query|mixed DATA OUT" >&2
  echo "       scripts/load.sh check" >&2
  exit 2
}

scenario="${1:-}"
args=(--rm --network host --cgroupns private --user "$(id -u):$(id -g)" -e "SCENARIO=$scenario")
case "$scenario" in
  check) [ "$#" -eq 1 ] || usage ;;
  ingest | query | mixed)
    if [ "$#" -ne 3 ] || [ ! -d "$2" ]; then usage; fi
    data="$(realpath -- "$2")"
    mkdir -p -- "$3"
    out="$(realpath -- "$3")"
    rm -f -- "$out/$scenario.json" "$out/k6-cpu.stat"
    args+=(-v "$data:/data:ro" -v "$out:/out")
    ;;
  *) usage ;;
esac

cd -P -- "$(dirname -- "$0")/.."
for name in "${ENV_NAMES[@]}"; do args+=(-e "$name"); done
exec docker run "${args[@]}" -v "$PWD/load:/load:ro" --entrypoint sh "$K6_IMAGE" -c "$WRAPPER" sh
