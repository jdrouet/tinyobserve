/// The bodies of the `<script>` elements without a `src` attribute, as raw bytes.
/// Shared with `build.rs`, so the build and the CSP see the same scripts.
pub fn inline_scripts(html: &[u8]) -> Vec<&[u8]> {
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let mut inline = Vec::new();
    let mut rest = html;
    while let Some(start) = find(rest, b"<script") {
        let after = &rest[start..];
        let Some(gt) = find(after, b">") else { break };
        let body = &after[gt + 1..];
        let end = find(body, b"</script>").unwrap_or(body.len());
        if find(&after[..gt], b"src=").is_none() {
            inline.push(&body[..end]);
        }
        rest = &body[end..];
    }
    inline
}
