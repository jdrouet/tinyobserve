# Svelte sources use no style directive

Issue #464. ADR 0033 point 7 forbids `style=` in the sources because the CSP blocks style attributes. The `style:` directive needs a rule too, though it does not break the CSP today.

## Context

Svelte 5.60.2 applies `style:` on the client through the CSSOM (`style.cssText`), which the CSP allows. Only server rendering writes a literal `style` attribute, which the CSP would block. The app sets `ssr = false`, so no such output exists now.

## Decision

1. The source test also flags `style:` when the character before it is not a letter, digit, `_` or `-`. Properties such as `list-style:` and `border-top-style:` pass.
2. Data-driven geometry is set in one way: custom properties through `style.setProperty`, read by the component CSS. The sources then stay valid if prerendering is ever turned on.
3. Scope: the test scans every `.svelte`, `.js`, `.html` and `.css` file under `src/` by plain text match. It cannot tell a directive from other text, so it also flags a JS object key written `style:` after a non-word character, such as `{ style: v }`. Sources must avoid that spelling.

## Consequences

- A `style:` directive in any scanned file fails `cargo test -p tinyobserve-telemetry-ui`.
