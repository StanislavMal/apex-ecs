//! What crates.io needs from every published crate, read from `cargo metadata`: a check that
//! runs with the tests instead of only in `cargo publish --dry-run`, which needs the network
//! and packs every crate.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The crates that go to crates.io; every other member of the workspace has `publish = false`.
const PUBLISHED: [&str; 10] = [
    "apex-macros",
    "apex-core",
    "apex-scheduler",
    "apex-serialization",
    "apex-scripting",
    "apex-isolated",
    "apex-hot-reload",
    "apex-ecs",
    "apexforge",
    "apexforge-ecs",
];

/// Reserved names: no code, so no keywords or categories to find them by.
const PLACEHOLDERS: [&str; 2] = ["apexforge", "apexforge-ecs"];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = workspace_root().join("Cargo.toml");
    let out = Command::new(cargo)
        .args(["metadata", "--no-deps", "--offline", "--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .output()
        .expect("cargo metadata runs");
    assert!(out.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn packages(meta: &Value) -> Vec<&Value> {
    meta["packages"].as_array().unwrap().iter().collect()
}

fn name(pkg: &Value) -> &str {
    pkg["name"].as_str().unwrap()
}

fn is_published(pkg: &Value) -> bool {
    // `publish = false` is an empty list of registries; no `publish` key is null.
    pkg["publish"].is_null()
}

fn manifest_dir(pkg: &Value) -> PathBuf {
    Path::new(pkg["manifest_path"].as_str().unwrap()).parent().unwrap().to_path_buf()
}

/// A text file as its lines: a checkout may turn line ends either way.
fn text(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

#[test]
fn exactly_the_release_crates_are_published() {
    let meta = metadata();
    let mut published: Vec<&str> =
        packages(&meta).into_iter().filter(|p| is_published(p)).map(name).collect();
    published.sort_unstable();
    let mut expected = PUBLISHED.to_vec();
    expected.sort_unstable();
    assert_eq!(published, expected, "a member is published by mistake, or a release crate is not");
}

#[test]
fn every_published_crate_carries_its_metadata() {
    let meta = metadata();
    for pkg in packages(&meta).into_iter().filter(|p| is_published(p)) {
        let crate_name = name(pkg);
        let description = pkg["description"].as_str().unwrap_or("");
        assert!(!description.trim().is_empty(), "{crate_name}: no description");
        assert_eq!(pkg["license"], "MIT", "{crate_name}: licence");
        assert_eq!(pkg["repository"], "https://github.com/StanislavMal/apex-ecs", "{crate_name}");
        assert!(
            pkg["authors"].as_array().is_some_and(|a| !a.is_empty()),
            "{crate_name}: no authors"
        );

        let readme = pkg["readme"].as_str().unwrap_or_else(|| panic!("{crate_name}: no readme"));
        assert!(manifest_dir(pkg).join(readme).is_file(), "{crate_name}: readme {readme} is missing");

        // The licence text travels in the package: MIT asks for the notice in every copy.
        let licence = manifest_dir(pkg).join("LICENSE");
        assert_eq!(
            text(&licence),
            text(&workspace_root().join("LICENSE")),
            "{crate_name}: its LICENSE is not the workspace's"
        );

        let keywords = pkg["keywords"].as_array().unwrap();
        let categories = pkg["categories"].as_array().unwrap();
        // crates.io: at most five of each; a keyword is ASCII, at most 20 characters, starts with a letter.
        assert!(keywords.len() <= 5 && categories.len() <= 5, "{crate_name}: more than five");
        for keyword in keywords.iter().map(|k| k.as_str().unwrap()) {
            let ok = keyword.len() <= 20
                && keyword.starts_with(|c: char| c.is_ascii_alphabetic())
                && keyword.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            assert!(ok, "{crate_name}: keyword {keyword:?} is not one crates.io takes");
        }
        if !PLACEHOLDERS.contains(&crate_name) {
            assert!(!keywords.is_empty() && !categories.is_empty(), "{crate_name}: not findable");
        }
    }
}

/// crates.io shows a crate's readme with every relative link resolved against the crate's own
/// directory in the repository. The workspace README, which every library crate ships, would
/// point into `crates/<crate>/book/...`, a path that does not exist, so a shipped readme links
/// absolute URLs only. Found on the 0.1.0 pages, where every link into the book was dead.
#[test]
fn a_shipped_readme_links_only_absolute_urls() {
    let meta = metadata();
    let mut checked = 0;
    for pkg in packages(&meta).into_iter().filter(|p| is_published(p)) {
        let crate_name = name(pkg);
        let readme = manifest_dir(pkg).join(pkg["readme"].as_str().unwrap());
        let mut in_code = false;
        for (n, line) in text(&readme).lines().enumerate() {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
                continue;
            }
            if in_code {
                continue;
            }
            for target in link_targets(line) {
                checked += 1;
                assert!(
                    target.starts_with("https://") || target.starts_with("http://"),
                    "{crate_name}: {}:{}: the link `{target}` is relative, and crates.io resolves it against the crate's directory",
                    readme.display(),
                    n + 1
                );
            }
        }
    }
    assert!(checked > 20, "the readmes showed {checked} links: the guard checked almost nothing");
}

/// The targets of the inline Markdown links `[text](target)` on one line.
fn link_targets(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("](") {
        let after = &rest[i + 2..];
        let end = after.find(')').unwrap_or(after.len());
        out.push(&after[..end]);
        rest = &after[end..];
    }
    out
}

#[test]
fn a_published_crate_depends_on_published_crates_by_version() {
    let meta = metadata();
    let all = packages(&meta);
    let published_member = |dep: &str| all.iter().any(|p| name(p) == dep && is_published(p));
    for pkg in all.iter().filter(|p| is_published(p)) {
        for dep in pkg["dependencies"].as_array().unwrap() {
            if dep["path"].is_null() {
                continue; // from crates.io already
            }
            let dep_name = dep["name"].as_str().unwrap();
            let has_version = dep["req"] != "*";
            if dep["kind"] == "dev" {
                // Publishing drops a path-only dev-dependency; one with a version must be on
                // crates.io, so a member that is not published may not carry one.
                assert!(
                    published_member(dep_name) || !has_version,
                    "{}: dev-dependency {dep_name} is not published but carries a version",
                    name(pkg)
                );
            } else {
                assert!(published_member(dep_name), "{}: depends on unpublished {dep_name}", name(pkg));
                assert!(has_version, "{}: {dep_name} has a path and no version", name(pkg));
            }
        }
    }
}
