# SvelteKit's announcer is built without its inline style

Issue #461. SvelteKit's `root.svelte` has a static `style="position: absolute; …"` on the `#svelte-announcer` element, which announces page titles to screen readers. Svelte compiles it into the template string, so the browser blocks it under the CSP (`style-src-attr`) and logs a console error in Chromium and Firefox. ADR 0033 point 6 fixes the CSP, so the policy cannot change.

## Decision

1. **Build step.** A Vite plugin in `vite.config.js` runs before SvelteKit and removes the `style` attribute from the `#svelte-announcer` element in `root.svelte`. The CSP stays as ADR 0033 sets it, and it blocks nothing.
2. **Fails loudly.** The plugin throws unless exactly one attribute matches, and `buildEnd` throws if the `ssr` or `client` build did not transform the file. A SvelteKit upgrade that changes the element fails the build instead of bringing the console error back.
3. **Still hidden.** The global stylesheet gives `#svelte-announcer` the `.visually-hidden` declarations, so it is invisible but still read by screen readers.

## Consequences

- The plugin depends on the text of one SvelteKit file. Each SvelteKit upgrade may need the pattern updated.

## Considered Options

- **CSS only**: rejected. The browser still blocks the inline style and logs the violation.
- **`style-src-attr 'unsafe-hashes' 'sha256-…'`**: rejected. It goes beyond ADR 0033 point 6 and loosens the policy.
- **Removing the announcer**: rejected. Page titles would no longer be announced on client navigation.
- **patch-package**: rejected. It adds a dependency and a postinstall step.
