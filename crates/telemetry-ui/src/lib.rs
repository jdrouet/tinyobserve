//! The compiled web UI, looked up by exact request path.
//!
//! The build embeds the `SvelteKit` bundle. Without one, the UI is a placeholder page.

use sha2::{Digest, Sha256};
use std::sync::OnceLock;

mod inline_scripts;

include!(concat!(env!("OUT_DIR"), "/bundle.rs"));

const PLACEHOLDER: &[u8] = include_bytes!("../placeholder.html");
const HTML: &str = "text/html; charset=utf-8";

type Files = [(&'static str, &'static [u8], &'static str)];

/// Returns the body and content type for an allowed path, `None` otherwise.
#[must_use]
pub fn asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    lookup(FILES, path)
}

fn lookup(files: &'static Files, path: &str) -> Option<(&'static [u8], &'static str)> {
    match path {
        "/" | "/metrics" | "/traces" | "/dashboards" | "/alerts" => {
            Some((index(files).unwrap_or(PLACEHOLDER), HTML))
        }
        "/index.html" => None,
        _ if path
            .strip_prefix("/traces/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/') && decodes_to_utf8(id)) =>
        {
            Some((index(files).unwrap_or(PLACEHOLDER), HTML))
        }
        _ => files
            .iter()
            .find(|(p, _, _)| *p == path)
            .map(|(_, body, ct)| (*body, *ct)),
    }
}

/// Whether the segment percent-decodes to UTF-8, which is what the browser router needs to mount a route.
fn decodes_to_utf8(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let Some(byte) = segment
                .get(at + 1..at + 3)
                .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            else {
                return false;
            };
            decoded.push(byte);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    std::str::from_utf8(&decoded).is_ok()
}

fn index(files: &Files) -> Option<&'static [u8]> {
    files
        .iter()
        .find(|(p, _, _)| *p == "/index.html")
        .map(|(_, body, _)| *body)
}

/// The `script-src` source for the one inline script of the bundle's `index.html`,
/// or an empty string, which allows no inline script.
#[must_use]
pub fn script_hashes() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| fail_closed(index(FILES).map_or(Ok(None), bootstrap_hash)))
}

fn fail_closed(hash: Result<Option<String>, BootstrapError>) -> String {
    hash.ok().flatten().unwrap_or_default()
}

#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    #[error("more than one inline script")]
    Several,
    #[error("CR in the inline script")]
    CarriageReturn,
}

fn bootstrap_hash(html: &[u8]) -> Result<Option<String>, BootstrapError> {
    let inline = inline_scripts::inline_scripts(html);
    match inline.as_slice() {
        [] => Ok(None),
        [script] if script.contains(&b'\r') => Err(BootstrapError::CarriageReturn),
        [script] => Ok(Some(format!(
            "'sha256-{}'",
            base64(Sha256::digest(script).as_slice())
        ))),
        _ => Err(BootstrapError::Several),
    }
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                let six = usize::try_from((n >> (18 - 6 * i)) & 63).unwrap();
                out.push(char::from(TABLE[six]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    const JS: &str = "text/javascript; charset=utf-8";
    const CSS: &str = "text/css; charset=utf-8";
    const KIB: usize = 1024;

    static FIXTURE: &Files = &[
        ("/index.html", b"<html>app</html>", HTML),
        ("/_app/immutable/entry/app.A.js", b"js", JS),
    ];

    fn js_css_bytes(files: &[(&str, &[u8], &str)]) -> usize {
        files
            .iter()
            .filter(|(_, _, ct)| *ct == JS || *ct == CSS)
            .map(|(_, body, _)| body.len())
            .sum()
    }

    fn first_load_bytes(files: &[(&str, &[u8], &str)], list: &str) -> Result<usize, String> {
        let paths: BTreeSet<&str> = list.lines().filter(|l| !l.is_empty()).collect();
        if paths.is_empty() {
            return Err("the first-load list is empty".to_string());
        }
        if !paths.contains("index.html") {
            return Err("the first-load list lacks index.html".to_string());
        }
        let mut total = 0;
        for path in paths {
            let (_, body, _) = files
                .iter()
                .find(|(p, _, _)| p.strip_prefix('/') == Some(path))
                .ok_or_else(|| format!("{path} is listed but not embedded"))?;
            total += body.len();
        }
        Ok(total)
    }

    fn over_budget(js_css: usize, first: usize) -> Option<String> {
        if js_css > 300 * KIB {
            Some(format!("all JS and CSS is {js_css} bytes, over 307200"))
        } else if first > 150 * KIB {
            Some(format!("first page load is {first} bytes, over 153600"))
        } else {
            None
        }
    }

    fn source_findings(text: &str) -> Vec<&'static str> {
        let without_svg_ns = text.replace("http://www.w3.org/2000/svg", "");
        let mut found = Vec::new();
        for needle in [
            "{@html",
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function",
            "style=",
            "http://",
            "https://",
            "\u{2014}",
        ] {
            if without_svg_ns.contains(needle) {
                found.push(needle);
            }
        }
        let bytes = without_svg_ns.as_bytes();
        let directive = without_svg_ns.match_indices("style:").any(|(at, _)| {
            at == 0
                || !(bytes[at - 1].is_ascii_alphanumeric() || matches!(bytes[at - 1], b'_' | b'-'))
        });
        if directive {
            found.push("style:");
        }
        found
    }

    // Svelte scope ids are `_` + hash, so a hand-written class starting with `_` can
    // collide with one (ADR 0038).
    fn underscore_class(css: bool, text: &str) -> bool {
        let markup = text.lines().filter(|l| l.contains("class")).any(|l| {
            l.as_bytes().windows(3).any(|w| {
                matches!(
                    w[0],
                    b'"' | b'\'' | b'`' | b' ' | b'\t' | b':' | b'[' | b'{' | b'=' | b','
                ) && w[1] == b'_'
                    && (w[2].is_ascii_alphanumeric() || w[2] == b'_')
            })
        });
        let segments: Vec<&str> = if css {
            vec![text]
        } else {
            text.split("<style")
                .skip(1)
                .map(|s| s.split("</style>").next().unwrap_or(s))
                .collect()
        };
        let styles = segments.iter().any(|s| {
            s.as_bytes().windows(3).any(|w| {
                w[0] == b'.' && w[1] == b'_' && (w[2].is_ascii_alphanumeric() || w[2] == b'_')
            })
        });
        markup || styles
    }

    fn host_findings(text: &str) -> Vec<String> {
        let mut found = Vec::new();
        for marker in [
            "src=\"", "src='", "href=\"", "href='", "url(\"", "url('", "url(",
        ] {
            for (at, _) in text.match_indices(marker) {
                let value = &text[at + marker.len()..];
                if ["http://", "https://", "//"]
                    .iter()
                    .any(|p| value.starts_with(p))
                {
                    found.push(format!("{marker}{}", &value[..value.len().min(30)]));
                }
            }
        }
        found
    }

    fn collect_sources(dir: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_sources(&path, out);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| ["svelte", "js", "html", "css"].contains(&e))
            {
                out.push((
                    path.to_str().unwrap().to_string(),
                    std::fs::read_to_string(&path).unwrap(),
                ));
            }
        }
    }

    #[test]
    fn bootstrap_hash_matches_openssl() {
        for (html, want) in [
            (
                "<p><script>alert(1)</script><script src=\"/x.js\"></script>",
                "'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='",
            ),
            (
                "<script>\n\t\t{ a }\n\t</script>",
                "'sha256-sA/DSsFlDswSuqsd8XHPouaLkNJws/G7+ptcfXkwInY='",
            ),
            (
                "<script>x=\"\u{e9}\"</script>",
                "'sha256-MPhu+S1MOlqvzwcVbM1jLJ3OU/wXngUehBueT3jDrGg='",
            ),
        ] {
            assert_eq!(
                bootstrap_hash(html.as_bytes()).unwrap().as_deref(),
                Some(want),
                "{html}"
            );
        }
        assert_eq!(bootstrap_hash(b"<p>x</p>").unwrap(), None);
        assert_eq!(bootstrap_hash(b"<p><script x").unwrap(), None);
    }

    #[test]
    fn the_scan_reads_tags_like_a_browser() {
        let hash = |html: &str| bootstrap_hash(html.as_bytes()).unwrap();
        let a = hash("<script>a</script>");
        assert_eq!(
            a.as_deref(),
            Some("'sha256-ypeBEsobvcr6wjGzmiPcTaeG7/gUfE5yuYB3ha/uSLs='")
        );
        assert_eq!(hash("<SCRIPT>a</SCRIPT>"), a);
        assert_eq!(hash("<scripts>x</scripts><script>a</script>"), a);
        assert_eq!(hash("<script data-src=\"x\">a</script>"), a);
        assert_eq!(hash("<script data-x=\"a>b\">a</script>"), a);
        assert_eq!(hash("<script src = \"x\"></script>"), None);
        assert_eq!(hash("<script src>x</script>"), None);
        assert_eq!(
            hash("<script data-note=\"example src = value\">a</script>"),
            a
        );
        assert_eq!(
            hash("<script>a=\"</scripture>\"</script>").as_deref(),
            Some("'sha256-XOVW7QwQ+BerTWR0RiZCqxK6Y3V+mrIyF79Y9o6GGfI='")
        );
        assert_eq!(
            hash("<script>x=\"&amp;\"</script>").as_deref(),
            Some("'sha256-maFYJK3hfUKnYBRkHE8wCW2ihYFR328hl8z7+fK/kJE='")
        );
        assert!(matches!(
            bootstrap_hash(b"<script>a</script ><script>b</script>"),
            Err(BootstrapError::Several)
        ));
    }

    #[test]
    fn a_required_bundle_is_embedded() {
        if option_env!("TINYOBSERVE_REQUIRE_UI").is_some_and(|v| !v.is_empty()) {
            assert!(!FILES.is_empty());
            assert!(!FIRST_LOAD.is_empty());
        }
    }

    #[test]
    fn bootstrap_hash_rejects_crlf_and_a_second_script() {
        assert!(matches!(
            bootstrap_hash(b"<script>a\r\nb</script>"),
            Err(BootstrapError::CarriageReturn)
        ));
        assert!(matches!(
            bootstrap_hash(b"<script>a</script><script>b</script>"),
            Err(BootstrapError::Several)
        ));
    }

    #[test]
    fn a_bootstrap_error_fails_closed() {
        assert_eq!(fail_closed(Err(BootstrapError::Several)), "");
        assert_eq!(fail_closed(Ok(None)), "");
        assert_eq!(
            fail_closed(Ok(Some("'sha256-x'".to_string()))),
            "'sha256-x'"
        );
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }

    #[test]
    fn bundle_has_exactly_one_bootstrap() {
        if let Some(html) = index(FILES) {
            let hash = bootstrap_hash(html).unwrap().unwrap();
            assert_eq!(script_hashes(), hash);
        } else {
            assert_eq!(script_hashes(), "");
        }
    }

    #[test]
    fn the_ui_routes_serve_the_app_and_files_serve_their_bytes() {
        for path in ["/", "/metrics", "/traces", "/dashboards", "/alerts"] {
            assert_eq!(
                lookup(FIXTURE, path),
                Some((&b"<html>app</html>"[..], HTML)),
                "{path}"
            );
        }
        for path in [
            "/traces/5eed5eed5eed5eed5eed5eed5eed5eed",
            "/traces/xyz",
            "/traces/invalid",
            "/traces/%35eed5eed5eed5eed5eed5eed5eed5eed",
            "/traces/%C3%A9",
        ] {
            assert_eq!(
                lookup(FIXTURE, path),
                Some((&b"<html>app</html>"[..], HTML)),
                "{path}"
            );
        }
        assert_eq!(
            lookup(FIXTURE, "/_app/immutable/entry/app.A.js"),
            Some((&b"js"[..], JS))
        );
        assert_eq!(lookup(&[], "/"), Some((PLACEHOLDER, HTML)));
    }

    #[test]
    fn real_bundle_allowlist() {
        if FILES.is_empty() {
            return;
        }
        let start = FIRST_LOAD
            .lines()
            .find(|l| l.contains("entry/start."))
            .unwrap();
        assert_eq!(asset(&format!("/{start}")).unwrap().1, JS);
        assert!(asset("/_app/immutable/entry/start.missing.js").is_none());
        assert!(asset("/first-load.txt").is_none());
    }

    #[test]
    fn other_paths_are_rejected() {
        for path in [
            "/index.html",
            "/../Cargo.toml",
            "/_app/immutable/entry/app.A.js?x",
            "",
            "/metrics/",
            "/traces/",
            "/traces/a/b",
            "/traces/%FF",
            "/traces/%",
            "/traces/%G1",
            "/traces/%+1",
            "/dashboards/",
            "/alerts/",
            "/_app/",
            "/_app/immutable/",
            "/logs",
            "/favicon.ico",
        ] {
            assert!(lookup(FIXTURE, path).is_none(), "{path}");
        }
        assert!(lookup(&[], "/_app/x.js").is_none());
    }

    #[test]
    fn placeholder_says_how_to_build() {
        let text = std::str::from_utf8(PLACEHOLDER).unwrap();
        for want in [
            "not built",
            "npm ci",
            "npm run build",
            "crates/telemetry-ui",
            "cargo build",
            "scripts/ui-bundle.sh",
            "lang=\"en\"",
        ] {
            assert!(text.contains(want), "{want}");
        }
        assert_eq!(bootstrap_hash(PLACEHOLDER).unwrap(), None);
        assert!(!text.contains("style="));
    }

    #[test]
    fn js_and_css_bytes() {
        let files: [(&str, &[u8], &str); 5] = [
            ("/a.html", &[0; 1000], HTML),
            ("/a.js", &[0; 10], JS),
            ("/a.css", &[0; 5], CSS),
            ("/a.svg", &[0; 100], "image/svg+xml"),
            ("/a.json", &[0; 20], "application/json"),
        ];
        assert_eq!(js_css_bytes(&files), 15);
    }

    #[test]
    fn first_load_counts_each_listed_file_once() {
        let files: [(&str, &[u8], &str); 4] = [
            ("/index.html", &[0; 100], HTML),
            ("/start.js", &[0; 1000], JS),
            ("/dep.js", &[0; 2000], JS),
            ("/lazy.js", &[0; 5000], JS),
        ];
        assert_eq!(
            first_load_bytes(&files, "index.html\nstart.js\ndep.js\nstart.js\n"),
            Ok(3100)
        );
        assert!(first_load_bytes(&files, "index.html\ngone.js\n").is_err());
        assert!(first_load_bytes(&files, "").is_err());
        assert!(first_load_bytes(&files, "start.js\n").is_err());
    }

    #[test]
    fn budget_over_first_load_with_total_under() {
        let shell = vec![0u8; 10 * KIB];
        let dep = vec![0u8; 141 * KIB];
        let files: [(&str, &[u8], &str); 3] = [
            ("/index.html", &[], HTML),
            ("/start.js", &shell, JS),
            ("/dep.js", &dep, JS),
        ];
        let first = first_load_bytes(&files, "index.html\nstart.js\ndep.js\n").unwrap();
        assert_eq!(first, 151 * KIB);
        let over = over_budget(js_css_bytes(&files), first).unwrap();
        assert!(over.contains("first page load"), "{over}");
    }

    #[test]
    fn budget_over_total_with_first_load_under() {
        let listed = vec![0u8; 50 * KIB];
        let lazy = vec![0u8; 251 * KIB];
        let files: [(&str, &[u8], &str); 3] = [
            ("/index.html", &[], HTML),
            ("/start.js", &listed, JS),
            ("/lazy.js", &lazy, JS),
        ];
        let first = first_load_bytes(&files, "index.html\nstart.js\n").unwrap();
        let over = over_budget(js_css_bytes(&files), first).unwrap();
        assert!(over.contains("all JS and CSS"), "{over}");
    }

    #[test]
    fn first_load_counts_a_listed_svg() {
        let start = vec![0u8; 10 * KIB];
        let icon = vec![0u8; 145 * KIB];
        let files: [(&str, &[u8], &str); 3] = [
            ("/index.html", &[], HTML),
            ("/start.js", &start, JS),
            ("/big.svg", &icon, "image/svg+xml"),
        ];
        let first = first_load_bytes(&files, "index.html\nstart.js\nbig.svg\n").unwrap();
        assert_eq!(first, 155 * KIB);
        let over = over_budget(js_css_bytes(&files), first).unwrap();
        assert!(over.contains("first page load"), "{over}");
    }

    #[test]
    fn budget_boundaries() {
        assert_eq!(over_budget(307_200, 153_600), None);
        assert!(over_budget(307_201, 0).is_some());
        assert!(over_budget(0, 153_601).is_some());
    }

    #[test]
    fn bundle_stays_within_budget() {
        if FILES.is_empty() {
            return;
        }
        let js_css = js_css_bytes(FILES);
        let first = first_load_bytes(FILES, FIRST_LOAD).unwrap();
        println!("all JS and CSS: {js_css} of 307200 bytes");
        println!("first page load: {first} of 153600 bytes");
        assert_eq!(over_budget(js_css, first), None);
    }

    #[test]
    fn source_findings_flag_each_rule() {
        for (text, want) in [
            ("{@html x}", "{@html"),
            ("a.innerHTML = 1", "innerHTML"),
            ("a.outerHTML", "outerHTML"),
            ("a.insertAdjacentHTML()", "insertAdjacentHTML"),
            ("document.write(1)", "document.write"),
            ("eval(x)", "eval("),
            ("new Function(x)", "new Function"),
            ("<p style=\"a\">", "style="),
            ("<p style='a'>", "style="),
            ("<p style={s}>", "style="),
            ("<p\n  style=\"a\">", "style="),
            ("fetch('http://x')", "http://"),
            ("fetch('https://x')", "https://"),
            ("a \u{2014} b", "\u{2014}"),
            ("<p style:color={c}>", "style:"),
        ] {
            assert_eq!(source_findings(text), vec![want], "{text}");
        }
        for ok in [
            "list-style: none",
            "border-top-style: dashed",
            "<svg xmlns=\"http://www.w3.org/2000/svg\">",
            "<h1>tinyobserve</h1>",
        ] {
            assert!(source_findings(ok).is_empty(), "{ok}");
        }
    }

    #[test]
    fn host_findings_flag_other_hosts() {
        assert!(!host_findings("<script src=\"https://x/a.js\">").is_empty());
        assert!(!host_findings("<link href='//x/a.css'>").is_empty());
        assert!(!host_findings("a{background:url(http://x/a.png)}").is_empty());
        assert!(host_findings("<link href=\"/a.css\"><a href=\"#x\">").is_empty());
    }

    #[test]
    fn sources_follow_the_ui_rules() {
        let mut sources = Vec::new();
        collect_sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut sources,
        );
        for want in ["app.html", "routes/+page.svelte"] {
            assert!(sources.iter().any(|(p, _)| p.ends_with(want)), "{want}");
        }
        for (path, text) in &sources {
            assert!(source_findings(text).is_empty(), "{path}");
            assert!(
                !underscore_class(
                    Path::new(path).extension().is_some_and(|e| e == "css"),
                    text
                ),
                "{path} writes a class name starting with _ (ADR 0038)"
            );
        }
    }

    #[test]
    fn underscore_classes_are_flagged() {
        for (css, text) in [
            (false, r#"<p class="a _ab">"#),
            (false, r#"el.className = "a _ab""#),
            (false, r#"el.setAttribute("class", "a _ab")"#),
            (false, r#"<p class = "a _ab">"#),
            (false, r#"<p class={["a _ab"]}>"#),
            (false, r#"<p class={c ? "a" : "_ab"}>"#),
            (false, "<p class={c ? `_ab` : ''}>"),
            (false, "<p class:_ab>"),
            (false, "<style>._ab{}</style>"),
            (true, "._ab {}"),
            (false, "<p class=_tr>"),
            (false, "<p class={{active:true,_tr:true}}>"),
            (false, r#"<p class="__custom">"#),
            (true, ".__custom {}"),
        ] {
            assert!(underscore_class(css, text), "flag row ({css}, {text})");
        }
        for (css, text) in [
            (false, "obj._id"),
            (false, r#"const f = "_id""#),
            (false, "(_, i) => i"),
            (false, r#"<p class="a b_c">"#),
            (false, "<script>x._y</script>"),
            (true, "a { margin: .5rem }"),
            (false, r#"<span class="id">{data.trace_id}</span>"#),
        ] {
            assert!(!underscore_class(css, text), "ok row ({css}, {text})");
        }
    }

    #[test]
    fn url_writes_go_through_the_guard() {
        let mut sources = Vec::new();
        collect_sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut sources,
        );
        for (path, text) in sources.iter().filter(|(p, _)| !p.ends_with("lib/url.js")) {
            for (at, _) in text.match_indices("\"$app/navigation\"") {
                let start = text[..at].rfind("import").unwrap_or(0);
                let import = &text[start..at];
                for name in ["goto", "replaceState", "pushState"] {
                    assert!(!import.contains(name), "{path} imports {name}");
                }
            }
            for call in ["history.replaceState", "history.pushState"] {
                assert!(!text.contains(call), "{path} calls {call}");
            }
        }
        for (page, import) in [
            ("routes/+page.svelte", "from \"../lib/url.js\""),
            ("routes/metrics/+page.svelte", "from \"../../lib/url.js\""),
            ("routes/traces/+page.svelte", "from \"../../lib/url.js\""),
            (
                "routes/dashboards/+page.svelte",
                "from \"../../lib/url.js\"",
            ),
            (
                "routes/traces/[id]/+page.svelte",
                "from \"../../../lib/url.js\"",
            ),
        ] {
            let (_, text) = sources.iter().find(|(p, _)| p.ends_with(page)).unwrap();
            assert!(text.contains(import), "{page}");
        }
    }

    #[test]
    fn embedded_html_and_css_reference_no_other_host() {
        let mut texts = vec![("placeholder", PLACEHOLDER)];
        if let Some(html) = index(FILES) {
            texts.push(("index.html", html));
        }
        for (path, body, ct) in FILES {
            if *ct == CSS {
                texts.push((path, body));
            }
        }
        for (name, body) in texts {
            let found = host_findings(std::str::from_utf8(body).unwrap());
            assert!(found.is_empty(), "{name}: {found:?}");
        }
    }
}
