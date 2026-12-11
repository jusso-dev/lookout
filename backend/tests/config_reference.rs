//! Keeps the configuration reference honest (#158).
//!
//! - Every environment variable named in `src/`, the web render script, the
//!   compose files and `.env.example` is in `config_reference::ENV_VARS`.
//! - Every entry there is still used somewhere.
//! - `docs/configuration.md` is exactly `lookout config --print-reference`.
//!
//! Regenerate the doc with
//! `LOOKOUT_UPDATE_CONFIG_REFERENCE=1 cargo test --test config_reference`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use lookout::config_reference::{ENV_VARS, find, markdown};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("backend/ has a parent")
        .to_path_buf()
}

/// Variables that are not Lookout configuration: test-only switches and
/// variables Postgres or nginx read themselves.
const NOT_CONFIG: &[&str] = &[
    "LOOKOUT_UPDATE_CORPUS_REPORT",
    "LOOKOUT_UPDATE_CONFIG_REFERENCE",
    "LOOKOUT_BUILD_ID",
];

/// Upper-case identifiers that look like config variables.
fn candidates(text: &str, out: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_uppercase() || bytes[i].is_ascii_digit() || bytes[i] == b'_')
        {
            i += 1;
        }
        if i > start {
            let word = &text[start..i];
            let boundary_before = start == 0
                || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            let boundary_after = i == bytes.len() || !(bytes[i].is_ascii_alphanumeric());
            let interesting = [
                "LOOKOUT_",
                "DATABASE_URL",
                "POSTGRES_",
                "NGINX_RESOLVER",
                "RUST_LOG",
            ]
            .iter()
            .any(|p| word.starts_with(p));
            if boundary_before && boundary_after && interesting && !word.ends_with('_') {
                out.insert(word.to_owned());
            }
        } else {
            i += 1;
        }
    }
}

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, ext, out);
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
}

/// Variables the code, scripts and compose files actually use.
fn used() -> BTreeSet<String> {
    let root = repo_root();
    let mut paths = Vec::new();
    files(&root.join("backend/src"), "rs", &mut paths);
    paths.retain(|p| !p.ends_with("config_reference.rs"));
    paths.push(root.join("frontend/nginx/40-lookout-render.sh"));
    for f in [
        "docker-compose.yml",
        "docker-compose.dev.yml",
        "docker-compose.test.yml",
        "deploy/caddy/docker-compose.caddy.yml",
        "deploy/traefik/docker-compose.traefik.yml",
        ".env.example",
    ] {
        let p = root.join(f);
        if p.exists() {
            paths.push(p);
        }
    }
    let mut names = BTreeSet::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).unwrap();
        // Rust sources: only string literals count, so doc comments that
        // mention a variable in prose do not.
        if path.extension().is_some_and(|e| e == "rs") {
            for literal in text.split('"').skip(1).step_by(2) {
                candidates(literal, &mut names);
            }
        } else {
            candidates(&text, &mut names);
        }
    }
    names.retain(|n| !NOT_CONFIG.contains(&n.as_str()));
    names
}

#[test]
fn every_used_variable_is_documented() {
    let missing: Vec<_> = used().into_iter().filter(|n| find(n).is_none()).collect();
    assert!(
        missing.is_empty(),
        "add these to backend/src/config_reference.rs: {missing:?}"
    );
}

#[test]
fn every_documented_variable_is_used() {
    let used = used();
    let unused: Vec<_> = ENV_VARS
        .iter()
        .map(|v| v.name)
        .filter(|n| !used.contains(*n))
        .collect();
    assert!(
        unused.is_empty(),
        "documented but never read; remove from backend/src/config_reference.rs: {unused:?}"
    );
}

#[test]
fn cli_prints_the_reference() {
    let out = Command::new(env!("CARGO_BIN_EXE_lookout"))
        .args(["config", "--print-reference"])
        .env_remove("DATABASE_URL")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), markdown());
}

#[test]
fn docs_configuration_md_is_current() {
    let path = repo_root().join("docs/configuration.md");
    let expected = markdown();
    if std::env::var_os("LOOKOUT_UPDATE_CONFIG_REFERENCE").is_some() {
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    let actual = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        actual == expected,
        "docs/configuration.md is out of date; run \
         `LOOKOUT_UPDATE_CONFIG_REFERENCE=1 cargo test --test config_reference` in backend/"
    );
}
