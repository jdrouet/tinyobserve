#!/usr/bin/env bash
# Runs a load scenario in Compose against tinyobserve capped to a Raspberry Pi 4B (ADR 0054).
# Every run starts from an empty store and a fresh dataset, and exits with k6's exit code.
set -euo pipefail
unset CDPATH

usage() {
  echo "usage: scripts/load-stack.sh ingest|query|mixed OUT" >&2
  exit 2
}
[ "$#" -eq 2 ] || usage
case "$1" in ingest | query | mixed) ;; *) usage ;; esac
mkdir -p -- "$2"
OUT="$(realpath -- "$2")"
rm -f -- "$OUT/$1.json"
cd -P -- "$(dirname -- "$0")/.."

# A day dataset must start between now - 7 days and now - 23 hours (load/README.md).
START=$(($(date +%s) - 86400))
LOAD_USER="$(id -u):$(id -g)"
export SCENARIO="$1" OUT START LOAD_USER
compose() { docker compose -f load/compose.yaml "$@"; }
trap 'compose down -v >/dev/null 2>&1 || true' EXIT
compose down -v >/dev/null 2>&1 || true
compose run --build --rm k6
