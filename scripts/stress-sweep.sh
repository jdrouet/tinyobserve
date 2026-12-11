#!/usr/bin/env bash
# Runs scripts/stress.sh once per (offered load, max_in_flight) pair at a constant rate, then summarises with stress/sweep.py.
# Usage: scripts/stress-sweep.sh "1 2 4 8" "8 20" [duration]. Rates are requests per second per signal.
# Give the caps in a shuffled order, so a drift in the host's CPU credit does not bias one end of the curve.
set -euo pipefail

CAPS="$1"
RATES="$2"
DURATION="${3:-3m}"
cd "$(dirname "$0")/.."

SWEEP="target/stress/sweep-$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$SWEEP"
runs=()
for cap in $CAPS; do
  for rate in $RATES; do
    echo "== max_in_flight=$cap rate=$rate" | tee -a "$SWEEP/sweep.log"
    STRESS_MAX_IN_FLIGHT="$cap" METRICS_RATE_START="$rate" METRICS_RATE_END="$rate" \
      LOGS_RATE_START="$rate" LOGS_RATE_END="$rate" scripts/stress.sh "$DURATION" >> "$SWEEP/sweep.log" 2>&1
    runs+=("$(sed -n 's/^results: //p' "$SWEEP/sweep.log" | tail -1)")
  done
done
python3 -I stress/sweep.py "$SWEEP/summary" "${runs[@]}"
echo "sweep: $SWEEP"
