# The web UI is a SvelteKit app compiled into the binary

Issues #460 and #87. The UI was hand-written HTML, CSS and JavaScript with no build step, under a 60 KiB budget for the always-loaded files that was nearly full. Each new page needed its own hand-rolled routing, state and rendering. The UI is a SvelteKit app, and the binary still embeds every file and loads nothing from another host.

## Decision

1. **Toolchain.** SvelteKit 3.5.0, `@sveltejs/adapter-static` 4.0.1, `@sveltejs/vite-plugin-svelte` 7.3.3, svelte 5.60.2 and vite 8.4.1, in JavaScript only. Dependencies install with `npm ci` from a committed `package-lock.json`. Node is pinned by image digest in the Dockerfile `ui` stage and in `.nvmrc`, at the latest Node 26.x.
2. **Where it builds.** Only in the Dockerfile `ui` stage. CI and the release reach it through `scripts/ui-bundle.sh`. Contributors may run npm directly. The bundle is not committed.
3. **Embedding.** `build.rs` embeds the bundle. Without a bundle, cargo embeds a placeholder page with build instructions and prints a warning, so Rust-only builds still work. `TINYOBSERVE_REQUIRE_UI=1` makes a missing bundle an error. The Dockerfile builder, the release build, the CI check and coverage set it.
4. **Routes.** The SPA `index.html` is served at `/`, `/metrics`, `/traces`, `/traces/<one segment>` (ADR 0036), `/dashboards` and `/alerts`. Every other file is served at its exact path. `/index.html` is not served.
5. **Size budget.** All JS and CSS together stay within 300 KiB uncompressed. The first page load stays within 150 KiB. The first load is the JS that SvelteKit's route metadata gives for `/`, the CSS those JS chunks import, and the resources `index.html` references (ADR 0040). This list is checked once against a cold browser load. A Rust test on the embedded bundle enforces both limits. ADR 0038 and ADR 0040 keep the bundle within them.
6. **CSP.** The policy is `default-src 'self'; script-src 'self' 'sha256-…'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'`. The hash covers the single inline bootstrap script and is computed at startup from the embedded `index.html`. `index.html` must hold exactly one inline script, with no CR character. If it does not, the runtime fails closed to `script-src 'self'`, and `build.rs` fails a real bundle that does not. `'unsafe-inline'` is never used. Rust tests and tests in both browsers check the header.
7. **No HTML sinks and no style attributes in the sources.** The XSS rule of ADR 0004 applies to the Svelte sources: no `{@html}`, `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, `eval` or `new Function`, and no `style=` in `src/`. The compiled runtime itself uses `innerHTML`, so the rule cannot apply to it. The sources also use no `style:` directive:
   - Svelte 5.60.2 applies `style:` on the client through the CSSOM (`style.cssText`), which the CSP allows. Only server rendering writes a literal `style` attribute, which the CSP would block. The app sets `ssr = false`, so no such output exists. The rule keeps it that way if prerendering is ever turned on.
   - The source test flags `style:` when the character before it is not a letter, digit, `_` or `-`. Properties such as `list-style:` and `border-top-style:` pass.
   - Data-driven geometry is set in one way: custom properties through `style.setProperty`, read by the component CSS.
   - The test scans every `.svelte`, `.js`, `.html` and `.css` file under `src/` by plain text match. It cannot tell a directive from other text, so it also flags a JS object key written `style:` after a non-word character, such as `{ style: v }`. Sources must avoid that spelling.
8. **uPlot.** It comes from npm at 1.6.32, not from a vendored copy.
9. **SvelteKit's announcer is built without its inline style.** SvelteKit's `root.svelte` has a static `style="position: absolute; …"` on the `#svelte-announcer` element, which announces page titles to screen readers. Svelte compiles it into the template string, so the browser blocks it under the CSP (`style-src-attr`) and logs a console error in Chromium and Firefox (issue #461). A Vite plugin in `vite.config.js` runs before SvelteKit and removes that attribute, so the CSP blocks nothing. The plugin throws unless exactly one attribute matches, and `buildEnd` throws if the `ssr` or `client` build did not transform the file, so a SvelteKit upgrade that changes the element fails the build. The global stylesheet gives `#svelte-announcer` the `.visually-hidden` declarations, so it is invisible but still read by screen readers.

## Consequences

- CI check, coverage and release build jobs need Node or Docker.
- npm dependencies need updating on a schedule.
- A Rust-only build serves the placeholder page.
- The runtime adds a baseline of about 86 KB.
- SvelteKit stamps each build with a version, so the hash changes with every build and bundles are not byte-reproducible.
- The announcer plugin depends on the text of one SvelteKit file. Each SvelteKit upgrade may need the pattern updated.
- The first-load script reads SvelteKit's internal server manifest. It fails the build if that shape changes.

## Considered Options

- **A committed bundle**: rejected. It bloats history and drifts from the sources.
- **`'unsafe-inline'`**: rejected. It removes the protection the CSP gives.
- **Per-route prerendering**: rejected. It gives one inline script per page, so the CSP needs several hashes.
- **Computing the hash in `build.rs`**: rejected. Computing it at startup from the embedded file cannot disagree with what is served.
- **The Vite manifest alone**: rejected. It cannot map routes to nodes, so it cannot give the first-load list.
- **TypeScript**: rejected. JavaScript only keeps the toolchain smaller.
- **Hiding the announcer with CSS only**: rejected. The browser still blocks the inline style and logs the violation.
- **`style-src-attr 'unsafe-hashes' 'sha256-…'`**: rejected. It loosens the policy.
- **Removing the announcer**: rejected. Page titles would no longer be announced on client navigation.
- **patch-package**: rejected. It adds a dependency and a postinstall step.
