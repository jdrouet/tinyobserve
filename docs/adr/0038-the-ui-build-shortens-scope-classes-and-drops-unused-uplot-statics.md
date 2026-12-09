# The UI build shortens scope classes and drops unused uPlot statics

Amended by ADR 0040: `Pairs.svelte` left the shared group; the log detail modules form their own lazy chunk.

Issue #500. The embedded bundle is limited by the budget in ADR 0033. These build-time changes in `vite.config.js` shrink it with no visible change. Each fails the build when its assumption stops holding.

## Decision

1. **Short scope classes.** Svelte's `cssHash` option gives each styled component a scope class of `_` plus the last two characters of a base36 hash of its source path relative to the UI package. The default `svelte-` plus seven characters repeats on every scoped element and selector. The id depends only on the path, so it changes only when a styled file is added or renamed.
2. **Collision guard.** The build throws when two files get the same id, with the message "two components share the CSS scope <id>: lengthen it". The fix is to use three characters instead of two. The invariant is that no hand-written class name starts with `_`. The prefix is `_` because an `s` prefix collided with the real classes `.sev` and `.svc`.
3. **No Svelte version comment.** `discloseVersion: false` stops each build from adding the Svelte version to the bundle.
4. **uPlot statics.** A Vite plugin, client build only, removes four statements from `uplot/dist/uPlot.esm.js`: `uPlot.join = join;`, `paths.stepped`, `paths.bars` and `paths.spline`. The app only calls `new uPlot(...)`, so the bundler then drops the code that only these statics reach. The plugin throws unless each statement is found exactly once, and `buildEnd` throws if it never ran. The match is tied to uplot 1.6.32: an upgrade must recheck the four statements, and the build fails until it does.
5. **Shared chunk.** A rolldown `codeSplitting` group under `environments.client` builds the modules shared by the first load (`svelte`, `clsx`, `logs.js`, `session.svelte.js`, `url.js`, `RangeFields.svelte`, `Pairs.svelte`, the layout and error pages) as one chunk. The rule: `svelte` and `clsx` go in whole, and app modules go in only if they are on the first load. Route pages and code that only lazy pages use never go in, because the e2e tests find chunks by their text. The OWNED check in `first-load.js` catches only the modules it lists, so the rule is not fully enforced by the build. The group must sit under `environments.client`: a top-level `build.rolldownOptions` also reaches the server build, which then fails with "addEventListener is not defined".
6. **Payload chunk.** Kit ships `payload.js` as its own entry so `start.js` sets the payload before the runtime loads, and `$app/env` `version` and `$app/paths` read it at load time. So `payload.js` has its own group with a higher priority than "shared". The Kit client runtime lands in "shared" on purpose: it is pulled in with its dependencies (`includeDependenciesRecursively`, default on). The layout, error, session, url, logs, `RangeFields` and `Pairs` modules evaluate when the client-entry chunk loads, after `init()` and before Kit registers its listeners. This is safe because the payload is already set and no listener is registered yet. The `client-chunks` plugin fails the build if `start.js` imports anything but the payload and preload chunks, or if the start chunk is not found.

## Consequences

- The plugin depends on the text of one uPlot file, as ADR 0035 does for SvelteKit.
- A new hand-written class name starting with `_` can clash with a scope class and must not be added.

## Considered Options

- **An `esnext` build target**: rejected. It did not give enough savings.
- **Minifier options**: rejected. They gave almost no savings.
- **Moving component CSS into `app.css`**: rejected. It loses scoping and loads all styles on first load.
- **A negative lookahead such as `node_modules\/(?!uplot\/)` in the group**: rejected. It pulls in more modules and the build fails with "Could not find the client runtime chunk".
- **A `terser` dependency**: rejected. It adds a dependency for a small saving.
- **A group without the Kit runtime**: rejected. The first load is 151,333 B (measured before the shared key-value list), over the 150,528 B target.
- **`includeDependenciesRecursively: false`**: rejected. The build fails on Kit's strict entry signatures.
- **`strictExecutionOrder`**: rejected. 309,667 B total and 171,003 B first load.
