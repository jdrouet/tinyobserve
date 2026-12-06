/// The bodies of the `<script>` elements without a `src` attribute, as raw bytes.
/// Also compiled into the build script, so the build and the CSP see the same scripts.
pub fn inline_scripts(html: &[u8]) -> Vec<&[u8]> {
    let mut inline = Vec::new();
    let mut at = 0;
    while let Some(p) = find(&html[at..], b"<script", |c| c == b'>') {
        let name_end = at + p + b"<script".len();
        let Some(gt) = tag_end(html, name_end) else {
            break;
        };
        let body = &html[gt + 1..];
        let end = find(body, b"</script", |c| c == b'>' || c == b'/').unwrap_or(body.len());
        if !has_src(&html[name_end..gt]) {
            inline.push(&body[..end]);
        }
        at = gt + 1 + end;
    }
    inline
}

/// The first case-insensitive `needle` followed by whitespace or a byte `also` accepts.
fn find(hay: &[u8], needle: &[u8], also: impl Fn(u8) -> bool) -> Option<usize> {
    (0..hay.len().saturating_sub(needle.len())).find(|&i| {
        hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
            && (also(hay[i + needle.len()]) || hay[i + needle.len()].is_ascii_whitespace())
    })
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

/// Whether the attributes hold a `src` name outside quoted values.
fn has_src(attrs: &[u8]) -> bool {
    let mut quote = None;
    for (i, c) in attrs.iter().enumerate() {
        match (quote, *c) {
            (None, q @ (b'"' | b'\'')) => quote = Some(q),
            (Some(q), c) if c == q => quote = None,
            (None, _)
                if i > 0
                    && attrs[i - 1].is_ascii_whitespace()
                    && attrs[i..].len() >= 3
                    && attrs[i..i + 3].eq_ignore_ascii_case(b"src")
                    && attrs
                        .get(i + 3)
                        .is_none_or(|n| n.is_ascii_whitespace() || matches!(n, b'=' | b'/')) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}
