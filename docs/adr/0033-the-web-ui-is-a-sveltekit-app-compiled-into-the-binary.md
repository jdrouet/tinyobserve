# The web UI is a SvelteKit app compiled into the binary

Amended by ADR 0035: the build removes the inline style of `#svelte-announcer`, so the CSP blocks nothing; the global stylesheet hides it.
Amended by ADR 0036: the app is also served at `/traces/<one segment>`.
Amended by ADR 0037: the source rule also forbids the `style:` directive.
Amended by ADR 0038: the UI build uses short scope classes and removes unused uPlot statics and bundles the shared first-load modules into one chunk to stay under the budget.
Amended by ADR 0040: the first load counts only the CSS its JS chunks import; the CSS of a dynamically imported module loads with it.
Note: the switch to main removed the `ported` list (#466). Every browser spec runs in Chromium and Firefox, so point 9 describes the `ui/svelte` branch only.

Issues #460 and #87. The UI was hand-written HTML, CSS and JavaScript with no build step, under a 60 KiB budget for the always-loaded files that is nearly full. Each new page needs its own hand-rolled routing, state and rendering. The UI is rebuilt as a SvelteKit app, one page per story, and the binary still embeds every file and loads nothing from another host.

## Decision

1. **Toolchain.** SvelteKit 3.5.0, `@sveltejs/adapter-static` 4.0.1, `@sveltejs/vite-plugin-svelte` 7.3.3, svelte 5.60.2 and vite 8.4.1, in JavaScript only. Dependencies install with `npm ci` from a committed `package-lock.json`. Node is pinned by image digest in the Dockerfile `ui` stage and in `.nvmrc`, at the latest Node 26.x.
2. **Where it builds.** Only in the Dockerfile `ui` stage. CI and the release reach it through `scripts/ui-bundle.sh`. Contributors may run npm directly. The bundle is not committed.
3. **Embedding.** `build.rs` embeds the bundle. Without a bundle, cargo embeds a placeholder page with build instructions and prints a warning, so Rust-only builds still work. `TINYOBSERVE_REQUIRE_UI=1` makes a missing bundle an error. The Dockerfile builder, the release build, the CI check and coverage set it.
4. **Routes and headers are unchanged, except the CSP (point 6).** The SPA `index.html` is served at `/`, `/metrics`, `/traces` and `/dashboards`. Every other file is served at its exact path. `/index.html` is not served.
5. **Size budget.** All JS and CSS together stay within 300 KiB uncompressed. The first page load stays within 150 KiB. The first load is the file list SvelteKit's route metadata gives for `/`, plus the resources `index.html` references. This list is checked once against a cold browser load. A Rust test on the embedded bundle enforces both limits.
6. **CSP.** The policy is `default-src 'self'; script-src 'self' 'sha256-…'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'`. The hash covers the single inline bootstrap script and is computed at startup from the embedded `index.html`. `index.html` must hold exactly one inline script, with no CR character. If it does not, the runtime fails closed to `script-src 'self'`, and `build.rs` fails a real bundle that does not. `'unsafe-inline'` is never used. Rust tests and tests in both browsers check the header.
7. **No HTML sinks in the sources.** The rule of ADR 0004 moves to the Svelte sources: no `{@html}`, `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, `eval` or `new Function`, and no `style=` in `src/`. The compiled runtime itself uses `innerHTML`, so the rule cannot apply to it.
8. **uPlot.** The vendored copy is removed. It returns from npm at 1.6.32 in the chart story (#87, decision 6).
9. **e2e.** On `ui/svelte`, the e2e suite runs only the specs in a `ported` list. Each page story adds its specs.

## Consequences

- CI check, coverage and release build jobs need Node or Docker.
- npm dependencies need updating on a schedule.
- A Rust-only build serves the placeholder page.
- The runtime adds a baseline of about 86 KB.
- SvelteKit stamps each build with a version, so the hash changes with every build and bundles are not byte-reproducible.
- SvelteKit's `#svelte-announcer` element has an inline style that the CSP blocks, and the browser logs a console report. ADR 0035 removes that style at build time, and the global stylesheet hides the element.
- The first-load script reads SvelteKit's internal server manifest. It fails the build if that shape changes.
- Until each page story ports its page, the old pages are removed on `ui/svelte`.

## Considered Options

- **A committed bundle**: rejected. It bloats history and drifts from the sources.
- **`'unsafe-inline'`**: rejected. It removes the protection the CSP gives.
- **Per-route prerendering**: rejected. It gives one inline script per page, so the CSP needs several hashes.
- **Computing the hash in `build.rs`**: rejected. Computing it at startup from the embedded file cannot disagree with what is served.
- **The Vite manifest alone**: rejected. It cannot map routes to nodes, so it cannot give the first-load list.
- **TypeScript**: rejected. JavaScript only keeps the toolchain smaller.
