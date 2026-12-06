//! Embeds the built `SvelteKit` bundle, or an empty file list when there is none.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/inline_scripts.rs"]
mod inline_scripts;

const MISSING: &str = "UI bundle missing and TINYOBSERVE_REQUIRE_UI is set: run `npm ci && npm run build` in crates/telemetry-ui, or scripts/ui-bundle.sh";

fn main() {
    println!("cargo::rerun-if-changed=build");
    println!("cargo::rerun-if-env-changed=TINYOBSERVE_REQUIRE_UI");
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("build");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("bundle.rs");
    let code = if root.join("index.html").exists() {
        bundle(&root)
    } else {
        let required = std::env::var("TINYOBSERVE_REQUIRE_UI").is_ok_and(|v| !v.is_empty());
        assert!(!required, "{MISSING}");
        println!(
            "cargo::warning=UI bundle not built: serving a placeholder page. Run npm ci && npm run build in crates/telemetry-ui, or scripts/ui-bundle.sh."
        );
        "pub(crate) static FILES: &[(&str, &[u8], &str)] = &[];\n#[cfg(test)]\npub(crate) static FIRST_LOAD: &str = \"\";\n".to_string()
    };
    fs::write(out, code).unwrap();
}

fn bundle(root: &Path) -> String {
    let first_load = root.join("first-load.txt");
    assert!(
        first_load.exists(),
        "UI bundle incomplete: rerun npm run build in crates/telemetry-ui"
    );
    let mut files = Vec::new();
    walk(root, &mut files);
    check_one_inline_script(&fs::read(root.join("index.html")).unwrap());
    files.retain(|p| p != &first_load);
    files.sort();
    let mut code = String::from("pub(crate) static FILES: &[(&str, &[u8], &str)] = &[\n");
    for path in &files {
        let rel = path.strip_prefix(root).unwrap().to_str().unwrap();
        writeln!(
            code,
            "    ({:?}, include_bytes!({:?}), {:?}),",
            format!("/{rel}"),
            path.to_str().unwrap(),
            content_type(path)
        )
        .unwrap();
    }
    writeln!(
        code,
        "];\n#[cfg(test)]\npub(crate) static FIRST_LOAD: &str = include_str!({:?});",
        first_load.to_str().unwrap()
    )
    .unwrap();
    code
}

fn walk(path: &Path, out: &mut Vec<PathBuf>) {
    let meta = fs::symlink_metadata(path).unwrap();
    assert!(
        !meta.file_type().is_symlink(),
        "UI bundle must not hold symlinks: {}",
        path.display()
    );
    if meta.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            walk(&entry.unwrap().path(), out);
        }
    } else {
        assert!(
            meta.is_file(),
            "UI bundle entry is not a regular file: {}",
            path.display()
        );
        out.push(path.to_path_buf());
    }
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        _ => panic!("no content type for UI bundle file {}", path.display()),
    }
}

fn check_one_inline_script(html: &[u8]) {
    let inline = inline_scripts::inline_scripts(html);
    assert!(
        inline.len() == 1,
        "index.html must hold exactly one inline script, found {}",
        inline.len()
    );
    assert!(
        !inline[0].contains(&b'\r'),
        "the inline script in index.html contains a CR"
    );
}
