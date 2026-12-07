# Svelte sources use no style directive

Issue #464. The CSP blocks style attributes (ADR 0033 point 6). Svelte compiles `style:color={c}` to a style attribute write, so the `style:` directive breaks the CSP as `style=` does. The source rule of ADR 0033 point 7 forbade `style=` only.

## Decision

1. The source test in `crates/telemetry-ui` also flags `style:` when the character before it is not a letter, digit, `_` or `-`. CSS properties such as `list-style:` and `border-top-style:` are not flagged.
2. Geometry that depends on data is set as custom properties through the CSSOM (`node.style.setProperty`), which the CSP allows, and read by the component CSS.

## Consequences

- A `style:` directive in any file under `src/` fails `cargo test -p tinyobserve-telemetry-ui`.
