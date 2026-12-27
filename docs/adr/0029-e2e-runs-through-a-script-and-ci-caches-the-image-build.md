# The e2e suite runs through a script and CI caches the image build

Amended by ADR 0065: each browser has its own CI job, which builds the image and runs its own projects.

Amends ADR 0026: the one command changes, and CI builds the image before the suite runs.

The one command is `scripts/e2e.sh up --build --exit-code-from playwright`.

1. **A script runs Compose.** `scripts/e2e.sh` runs `docker compose -f e2e/compose.yaml` and sets `E2E_USER` to the caller's uid and gid, so `playwright` writes no root-owned files (#350). It also gives each checkout its own Compose project, named from a checksum of its path, so worktrees can run at once (#354). `COMPOSE_PROJECT_NAME` overrides the name. A bare `docker compose` for this file fails on the `E2E_USER` guard.
2. **CI builds the image first.** The `e2e` job builds the release image with `docker/build-push-action` and a GitHub Actions layer cache in `mode=max`. It then runs the script with `up --no-build` and `COMPOSE_PROJECT_NAME=e2e`, so Compose uses the image built before (#349). While the build context is unchanged (Cargo files, toolchain, crates) and a matching cache entry is available to the run, the builder layers come from the cache. A failed cache upload does not fail the job. BuildKit cache mounts are not exported, so a change under crates still compiles cold.
3. **Pinned images.** The Collector and Playwright images are pinned by digest, so a re-pushed tag cannot change them (#357).

Consequences:

- No e2e command needs `E2E_USER` set by hand.
- The `e2e` job depends on the Compose project name and the image tag `e2e-tinyobserve` staying in step.

## Considered Options

- **`cache_from` and `cache_to` in `compose.yaml`**: rejected. The `gha` backend needs the Actions runtime, and the default Docker driver cannot export a cache, so local runs break.
- **A fixed `E2E_USER` default**: rejected. Compose cannot run `id`.
- **`chown` on exit**: rejected. It needs root in the container, an interrupted run leaves root-owned files, and it does not fix #354.
- **Project names from the directory basename**: rejected. Two checkouts can share a basename, and a basename can hold uppercase letters, which Compose rejects.
