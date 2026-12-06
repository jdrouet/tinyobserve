/// The bodies of the `<script>` elements without a `src` attribute, as raw bytes.
/// Also compiled into the build script, so the build and the CSP see the same scripts.
pub fn inline_scripts(html: &[u8]) -> Vec<&[u8]> {
    let find = |hay: &[u8], needle: &[u8]| {
        hay.windows(needle.len())
            .position(|w| w.eq_ignore_ascii_case(needle))
    };
    let mut inline = Vec::new();
    let mut at = 0;
    while let Some(p) = find(&html[at..], b"<script") {
        let name_end = at + p + b"<script".len();
        at = name_end;
        if !html
            .get(name_end)
            .is_some_and(|c| *c == b'>' || c.is_ascii_whitespace())
        {
            continue;
        }
        let Some(gt) = tag_end(html, name_end) else {
            break;
        };
        let body = &html[gt + 1..];
        let end = find(body, b"</script").unwrap_or(body.len());
        if !has_src(&html[name_end..gt]) {
            inline.push(&body[..end]);
        }
        at = gt + 1 + end;
    }
    inline
}

/// The index of the first `>` that is not inside a quoted attribute value.
fn tag_end(html: &[u8], from: usize) -> Option<usize> {
    let mut quote = None;
    for (i, c) in html.iter().enumerate().skip(from) {
        match (quote, *c) {
            (None, b'>') => return Some(i),
            (None, q @ (b'"' | b'\'')) => quote = Some(q),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    None
}

/// Whether the attributes hold a `src` name: preceded by whitespace, followed by `=`.
fn has_src(attrs: &[u8]) -> bool {
    (1..attrs.len()).any(|i| {
        attrs[i - 1].is_ascii_whitespace()
            && attrs[i..].len() >= 3
            && attrs[i..i + 3].eq_ignore_ascii_case(b"src")
            && attrs[i + 3..]
                .iter()
                .find(|c| !c.is_ascii_whitespace())
                .is_some_and(|c| *c == b'=')
    })
}
