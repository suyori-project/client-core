//! Static provider-agnosticism guard for production code in `client-core`.
//!
//! Ensures library, UniFFI adapter, and example code never hardcode concrete
//! provider identifiers, external API/CDN domains, plugin IDs, or direct-redirect
//! assumptions.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_PROVIDER_TOKENS: &[&str] = &[
    "anilist",
    "anidb",
    "myanimelist",
    "tmdb",
    "thetvdb",
    "tvdb",
    "kitsu",
    "trakt",
    "simkl",
    "opensubtitles",
    "prowlarr",
    "jackett",
    "torznab",
    "newznab",
    "animetosho",
    "aniskip",
    "introdb",
    "webdav",
    "discord",
    "mal_id",
    "tmdb_id",
    "tvdb_id",
    "imdb_id",
    "anilist_id",
    "anidb_id",
    "storage_local",
    "source_nntp",
    "source_http",
    "metadata_anilist",
    "metadata_anidb",
    "metadata_tmdb",
    "library_anilist",
    "library_trakt",
    "api.themoviedb.org",
    "graphql.anilist.co",
    "api.anidb.net",
    "api.myanimelist.net",
    "api.trakt.tv",
    "api.simkl.com",
    "api.opensubtitles.com",
    "api.thetvdb.com",
    "supports_direct_redirect(true)",
];

const FORBIDDEN_PLUGIN_ID_PREFIXES: &[&str] = &[
    "metadata_",
    "library_",
    "indexer_",
    "source_",
    "storage_",
    "subtitles_",
    "enrichment_",
    "presence_",
    "recommendations_",
];

const ALLOWED_NON_PLUGIN_IDS: &[&str] = &[
    "source_plugin_id",
    "source_tier",
    "presence_plugin_id",
    "library_entry",
    "metadata_provider",
];

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            out.push(path);
        }
    }
}

fn production_lines(content: &str) -> Vec<(usize, &str)> {
    let mut lines = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed == "#[cfg(test)]" {
            break;
        }
        lines.push((idx + 1, line));
    }
    lines
}

fn check_string_literals(line: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    let literal = &line[start..i];
                    if !ALLOWED_NON_PLUGIN_IDS.contains(&literal)
                        && FORBIDDEN_PLUGIN_ID_PREFIXES
                            .iter()
                            .any(|prefix| literal.starts_with(prefix))
                    {
                        violations.push(format!("hardcoded plugin ID literal {literal:?}"));
                    }
                    break;
                }
                i += 1;
            }
        }
        i += 1;
    }
    violations
}

fn scan_content(path: &Path, content: &str, violations: &mut Vec<String>) {
    for (line_no, line) in production_lines(content) {
        let lower = line.to_ascii_lowercase();
        for token in FORBIDDEN_PROVIDER_TOKENS {
            if lower.contains(token) {
                violations.push(format!(
                    "{}:{line_no}: forbidden provider/redirect token {token:?}",
                    path.display()
                ));
            }
        }
        for msg in check_string_literals(line) {
            violations.push(format!("{}:{line_no}: {msg}", path.display()));
        }
    }
}

#[test]
fn production_code_is_provider_agnostic() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for root in ["src", "bindings/android/src", "examples"] {
        let dir = manifest_dir.join(root);
        if dir.exists() {
            collect_rs_files(&dir, &mut files);
        }
    }
    files.sort();
    assert!(!files.is_empty(), "expected production Rust source files");

    let mut violations = Vec::new();
    for path in files {
        let content =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        scan_content(&path, &content, &mut violations);
    }
    assert!(
        violations.is_empty(),
        "provider-agnosticism violations detected:\n{}",
        violations.join("\n")
    );
}

#[test]
fn scanner_rejects_hardcoded_providers_and_direct_redirect() {
    let mut violations = Vec::new();
    scan_content(
        Path::new("fixture.rs"),
        "let id = \"source_custom\";\nlet caps = b.supports_direct_redirect(true);\nlet u = \"https://api.themoviedb.org/3\";\n",
        &mut violations,
    );
    assert_eq!(violations.len(), 3, "unexpected violations: {violations:?}");
}
