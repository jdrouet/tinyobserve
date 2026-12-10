Browser and API tests. Test toolchain only, nothing here ships (ADR 0020, ADR 0026).

From the repository root, with only Docker installed:

    scripts/e2e.sh up --build --exit-code-from playwright

The script runs `docker compose -f e2e/compose.yaml` with the arguments given. This builds tinyobserve from the release Dockerfile, starts it, and runs the suite in the official Playwright image. The exit code is the suite's. Every browser test runs in Chromium and Firefox. The `collector` and `mcp` projects use no browser and run once (ADR 0028).

- The script runs `playwright` as your user, so node_modules and test-results stay yours.
- `--build` rebuilds the image, so an edit to the source or to crates/telemetry-ui is picked up.
- The Playwright image tag in compose.yaml must match `@playwright/test` in package.json. CI checks it. Bump both together. Both images are pinned by digest: a bump takes the new index digest from `docker buildx imagetools inspect <image>:<tag>`.

Clean up with:

    scripts/e2e.sh down --rmi local

This also removes this checkout's `e2e-<n>-tinyobserve` image. The pulled Collector and Playwright images stay.

Each checkout gets its own Compose project, named from its path, so stacks from several worktrees run at once. In the `scripts/e2e.sh` stack nothing is published on the host, so they do not collide on ports. Set `COMPOSE_PROJECT_NAME` to choose the name; two checkouts must not share one.

A stack started with a bare `docker compose -f e2e/compose.yaml` runs under the project `tinyobserve-e2e`. Stop it once with `E2E_USER=0 docker compose -f e2e/compose.yaml down`.

In the `scripts/e2e.sh` stack tinyobserve is reachable only on the Compose network, at http://tinyobserve:18080. Its data directory is a tmpfs, so each new stack starts empty. A second `playwright test` on a running stack finds the seeded data and skips the seed. If that data is more than 30 minutes old, the seed fails: run `scripts/e2e.sh down` and start a fresh stack. The first test seeds it over OTLP, and the Collector sends its Batches at startup. The store therefore holds the seeded data and the Collector's data, all stamped within the last hour, so both show in the default views. A test that expects no results must scope its query, for example to a service that does not exist, as tests/traces.spec.js does with `e2e-no-such-service`.

The `collector` service runs a pinned OpenTelemetry Collector (contrib). It reads collector/batches.json, one OTLP JSON request per line, and exports it over OTLP/HTTP protobuf with gzip. tests/collector.spec.js reads each signal back through the query API, filtered on service.name `collector`.

- It is its own Playwright project and does not depend on the seed, so an ingest break still names the failing signal.
- The fixture has no timestamps on purpose: tinyobserve stamps the receive time.
- The Collector sends once, at startup, so its rows leave the 1h views an hour later. If its trace is more than 50 minutes old, collector.spec.js fails: run `scripts/e2e.sh down` and start a fresh stack.
- To test a newer Collector, change its tag and digest in compose.yaml and check that the alpha `otlp_json_file` receiver still exists and behaves the same.

tests/mcp.spec.js runs the pinned MCP Inspector CLI from the `playwright` service against /mcp. It checks each tool's input schema and each call's arguments against it with the pinned Ajv (JSON Schema 2020-12), then lists and calls every tool on the seeded data. Each test is named after its tool.

- To bump the Inspector or Ajv, change the exact versions in package.json and regenerate package-lock.json in the Playwright image.
- config.toml declares four Monitors, none with a Connector, so list_monitors and the Alerts page have every state to show: `e2e-quiet` stays `ok`, `e2e-firing` goes `firing` at its first check, `e2e-silent` goes `no_data` within about 10 s, and `e2e-pending` has no Alert at all. The stack never produces a failed Notification or a grouped Alert, so tests/alerts-page.spec.js mocks those.

## Run one spec or one test

One spec file, in Firefox:

    scripts/e2e.sh run --rm playwright sh -c "npm ci && npx playwright test tests/traces.spec.js --project=firefox"

One test, by a part of its title:

    scripts/e2e.sh run --rm playwright sh -c "npm ci && npx playwright test tests/pages.spec.js -g 'Sign in by clicking the button' --project=firefox"

- `run` replaces the service command, so the command runs `npm ci` itself.
- `run` builds tinyobserve if its image is missing, starts it and leaves it running.
- The `seed` project runs first, except for `collector.spec.js`. On a running stack it finds the seeded data and seeds nothing. Once that data is more than 30 minutes old the seed fails: run `scripts/e2e.sh down`.
- Use `--project=chromium` for Chromium.
- `collector.spec.js` and `mcp.spec.js` are not run by the browser projects, so leave out `--project` for them. `collector.spec.js` also needs the Collector, which `run` does not start: run `scripts/e2e.sh up -d collector` first.
- After an app change, run `scripts/e2e.sh build tinyobserve` and then `scripts/e2e.sh down`. A running tinyobserve keeps its old image until `down`. The next `run` starts the new image with an empty store.

Clean up with `scripts/e2e.sh down --rmi local`, as above.

## Seeded tinyobserve on localhost

    scripts/localhost.sh

This builds tinyobserve, starts it, seeds it with the e2e seed, and prints its URL and API token. `up` is the default argument. To remove it:

    scripts/localhost.sh down

`down` removes the project's containers, network and every image built for it. The pulled Playwright image stays.

- It runs as its own Compose project, `localhost-<n>`, and publishes only tinyobserve, on a free port of 127.0.0.1. It therefore runs next to the `scripts/e2e.sh` stack and next to other worktrees.
- The seed runs from a copy of the tests inside the container, so it writes nothing to the checkout.
- Each `up` recreates tinyobserve with an empty store and seeds it again. The seed leaves the 1h views about 46 minutes after seeding: run `up` again then.
