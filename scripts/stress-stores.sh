#!/usr/bin/env bash
# Runs scripts/stress.sh once per (round, store) at a constant rate with no queries, then summarises with stress/sweep.py.
# Usage: scripts/stress-stores.sh "sqlite sqlite-normal parquet-wal parquet-memory" rate [rounds] [duration].
# Each round rotates the store order, so a drift in the host's CPU share does not favour one store.
set -euo pipefail

read -r -a STORES <<< "$1"
RATE="$2"
ROUNDS="${3:-3}"
DURATION="${4:-3m}"
cd "$(dirname "$0")/.."

SWEEP="target/stress/stores-$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$SWEEP"
runs=()
for ((round = 0; round < ROUNDS; round++)); do
  for ((i = 0; i < ${#STORES[@]}; i++)); do
    store="${STORES[$(((i + round) % ${#STORES[@]}))]}"
    echo "== round=$round store=$store rate=$RATE" | tee -a "$SWEEP/sweep.log"
    STRESS_STORE="$store" QUERY_VUS=0 METRICS_RATE_START="$RATE" METRICS_RATE_END="$RATE" \
      LOGS_RATE_START="$RATE" LOGS_RATE_END="$RATE" scripts/stress.sh "$DURATION" >> "$SWEEP/sweep.log" 2>&1 || true
    runs+=("$(sed -n 's/^results: //p' "$SWEEP/sweep.log" | tail -1)")
  done
done
python3 -I stress/sweep.py "$SWEEP/summary" "${runs[@]}"
echo "sweep: $SWEEP"
