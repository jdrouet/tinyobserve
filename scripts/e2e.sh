#!/usr/bin/env bash
# docker compose for the e2e stack: playwright runs as the caller so the checkout
# stays theirs, and each checkout gets its own Compose project so worktrees can run at once.
set -euo pipefail
unset CDPATH
cd -P -- "$(dirname -- "$0")/.."
user="$(id -u):$(id -g)"
project="${COMPOSE_PROJECT_NAME:-e2e-$(pwd -P | cksum | cut -d' ' -f1)}"
export E2E_USER="$user" COMPOSE_PROJECT_NAME="$project"
exec docker compose -f e2e/compose.yaml "$@"
