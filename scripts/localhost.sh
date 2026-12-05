#!/usr/bin/env bash
# A seeded tinyobserve on localhost: `up` starts it and prints the URL and token,
# `down` removes everything it started. Own Compose project, so it runs beside the e2e stack.
set -euo pipefail
unset CDPATH
cd -P -- "$(dirname -- "$0")/.."
user="$(id -u):$(id -g)"
project="localhost-$(pwd -P | cksum | cut -d' ' -f1)"
export E2E_USER="$user"
compose() { docker compose -p "$project" -f e2e/compose.yaml -f e2e/localhost.yaml "$@"; }
case "${1:-up}" in
  up)
    compose up -d --build --force-recreate tinyobserve
    compose run --rm --no-deps playwright sh -c 'mkdir /tmp/w && cp -r package.json package-lock.json playwright.config.js tests /tmp/w && cd /tmp/w && npm ci && exec npx playwright test --project seed --output /tmp/test-results'
    addr="$(compose port tinyobserve 18080)"
    echo "URL:   http://$addr/"
    echo "Token: e2e-api-token"
    ;;
  down)
    compose down --rmi local --remove-orphans
    docker image prune -f --filter "label=com.docker.compose.project=$project"
    ;;
  *)
    echo "usage: scripts/localhost.sh [up|down]" >&2
    exit 2
    ;;
esac
