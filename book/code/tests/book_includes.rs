//! The book's guard (ADR-026): a chapter shows only code that `cargo test` compiles and runs.
//!
//! Every chapter in `book/src` is read, and the test fails when
//! - a fenced Rust block holds anything but `{{#include ...}}` / `{{#rustdoc_include ...}}` lines
//!   (hand-written code is what rotted in the old guide: 134 blocks nothing compiled);
//! - an include points at a file outside `book/code` (only that crate's tests are run for the book),
//!   at a file that does not exist, or at an anchor the file does not open and close;
//! - a `SUMMARY.md` link names a chapter file that does not exist (draft entries `()` are fine);
//! - `book.toml` leaves the playground runnable: mdBook then wraps every snippet in a hidden
//!   `fn main` that no test compiled, and its play button fails, the playground has no apex crates.
//!
//! It also refuses to pass on an empty book: no chapter or no include means it checked nothing.
//!
//! A line of a paragraph that starts with `- ` or `1. ` opens a list in Markdown, so a sentence
//! wrapped before a dash breaks in two on the page (`no_wrapped_line_opens_a_list`; events.md held
//! one until the translation read it).
//!
//! The repository's `README.md` is read on GitHub and crates.io, where an include is not expanded,
//! so its Rust blocks are written out - and each must be, line for line, an `ANCHOR:` region of a
//! test here (`the_readme_shows_the_code_its_test_runs`).

use std::fs;
use std::path::{Path, PathBuf};

fn book_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().expect("book root")
}

/// A chapter's path as a reader of the failure wants it: `book/src/...`.
fn show(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    match text.rsplit_once("/book/src/") {
        Some((_, rest)) => format!("book/src/{rest}"),
        None => text,
    }
}

fn chapters(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read book/src") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            chapters(&path, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
}

/// The argument of an include directive on this line, if it is one.
fn include_target(line: &str) -> Option<&str> {
    let line = line.trim();
    let rest = line
        .strip_prefix("{{#include ")
        .or_else(|| line.strip_prefix("{{#rustdoc_include "))?;
    rest.strip_suffix("}}").map(str::trim)
}

/// Checks one include argument (`path` or `path:anchor`) of the chapter at `chapter`.
fn check_include(chapter: &Path, arg: &str, code_root: &Path, problems: &mut Vec<String>) {
    let (path, anchor) = match arg.split_once(':') {
        Some((p, a)) => (p, Some(a)),
        None => (arg, None),
    };
    let base = chapter.parent().expect("chapter dir");
    let Ok(file) = base.join(path).canonicalize() else {
        problems.push(format!("{}: include `{arg}` - no such file", show(chapter)));
        return;
    };
    if !file.starts_with(code_root) {
        problems.push(format!(
            "{}: include `{arg}` - outside book/code, so no test compiles it",
            show(chapter)
        ));
        return;
    }
    // A line range (`10:20`) or a bare number is not an anchor: mdBook allows it, the guard does
    // not - a range silently shifts when the file changes.
    let Some(anchor) = anchor else { return };
    if anchor.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        problems.push(format!(
            "{}: include `{arg}` - a line range, use an `ANCHOR:` region instead",
            show(chapter)
        ));
        return;
    }
    let text = fs::read_to_string(&file).expect("read included file");
    let opens = text.lines().any(|l| l.trim() == format!("// ANCHOR: {anchor}"));
    let closes = text.lines().any(|l| l.trim() == format!("// ANCHOR_END: {anchor}"));
    if !(opens && closes) {
        problems.push(format!(
            "{}: include `{arg}` - the file does not open and close anchor `{anchor}`",
            show(chapter)
        ));
    }
}

#[test]
fn every_chapter_shows_only_code_the_tests_compile() {
    let root = book_root();
    let src = root.join("src");
    let code_root = root.join("code");
    let mut files = Vec::new();
    chapters(&src, &mut files);
    let mut problems = Vec::new();
    let mut includes = 0usize;

    for chapter in &files {
        let text = fs::read_to_string(chapter).expect("read chapter");
        let mut in_rust = false;
        let mut in_other = false;
        for line in text.lines() {
            let fence = line.trim_start().starts_with("```");
            if fence {
                if in_rust || in_other {
                    in_rust = false;
                    in_other = false;
                } else {
                    let info = line.trim_start().trim_start_matches('`').trim();
                    in_rust = info.split(',').next().is_some_and(|lang| lang.trim() == "rust");
                    in_other = !in_rust;
                }
                continue;
            }
            if let Some(arg) = include_target(line) {
                includes += 1;
                check_include(chapter, arg, &code_root, &mut problems);
            } else if in_rust && !line.trim().is_empty() {
                problems.push(format!(
                    "{}: hand-written Rust `{}` - put it in a test under book/code and include it",
                    show(chapter),
                    line.trim()
                ));
            }
        }
    }

    let summary = fs::read_to_string(src.join("SUMMARY.md")).expect("book/src/SUMMARY.md");
    for link in summary.split("](").skip(1) {
        let target = link.split(')').next().unwrap_or("");
        if !target.is_empty() && !src.join(target).is_file() {
            problems.push(format!("SUMMARY.md: chapter `{target}` does not exist"));
        }
    }

    let config = fs::read_to_string(root.join("book.toml")).expect("book/book.toml");
    let mut section = "";
    let mut runnable_off = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if section == "[output.html.playground]" && line.replace(' ', "") == "runnable=false" {
            runnable_off = true;
        }
    }
    if !runnable_off {
        problems.push("book.toml: `[output.html.playground] runnable = false` is missing".into());
    }

    assert!(files.len() >= 2 && includes > 0, "the book is empty: {} files, {includes} includes", files.len());
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Every `ANCHOR:` region of the tests under `book/code/tests`, as `(file:anchor, lines)`.
fn anchored_regions(code_root: &Path) -> Vec<(String, Vec<String>)> {
    let mut regions = Vec::new();
    for entry in fs::read_dir(code_root.join("tests")).expect("read book/code/tests") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read test");
        let lines: Vec<&str> = text.lines().collect();
        for (start, line) in lines.iter().enumerate() {
            let Some(name) = line.trim().strip_prefix("// ANCHOR: ") else { continue };
            let end_marker = format!("// ANCHOR_END: {name}");
            if let Some(len) = lines[start + 1..].iter().position(|l| l.trim() == end_marker) {
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                let body = lines[start + 1..start + 1 + len].iter().map(|l| l.to_string()).collect();
                regions.push((format!("{file}:{name}"), body));
            }
        }
    }
    regions
}

#[test]
fn the_readme_shows_the_code_its_test_runs() {
    let root = book_root();
    let readme = fs::read_to_string(root.join("..").join("README.md")).expect("README.md");
    let regions = anchored_regions(&root.join("code"));

    let mut blocks: Vec<Vec<String>> = Vec::new();
    let mut current: Option<Vec<String>> = None;
    let mut in_other = false;
    for line in readme.lines() {
        if line.trim_start().starts_with("```") {
            if let Some(block) = current.take() {
                blocks.push(block);
            } else if in_other {
                in_other = false;
            } else {
                let info = line.trim_start().trim_start_matches('`').trim();
                if info.split(',').next().is_some_and(|lang| lang.trim() == "rust") {
                    current = Some(Vec::new());
                } else {
                    in_other = true;
                }
            }
        } else if let Some(block) = current.as_mut() {
            block.push(line.to_string());
        }
    }

    assert!(!blocks.is_empty(), "README.md shows no Rust: the guard checked nothing");
    for block in &blocks {
        let first = block.iter().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
        assert!(
            regions.iter().any(|(_, body)| body == block),
            "README.md: the Rust block starting `{}` is not an ANCHOR region of book/code/tests - put it in a test there, word for word",
            first.trim()
        );
    }
}

/// Whether a line opens a list item: `- `, `* `, `+ `, or a number followed by `. ` or `) `.
fn opens_list_item(line: &str) -> bool {
    let line = line.trim_start();
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        return true;
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") "))
}

#[test]
fn no_wrapped_line_opens_a_list() {
    let mut files = Vec::new();
    chapters(&book_root().join("src"), &mut files);
    let mut problems = Vec::new();
    for chapter in &files {
        let text = fs::read_to_string(chapter).expect("read chapter");
        let mut in_fence = false;
        // What the current block is: a paragraph of prose, or anything else (a list, a heading, a
        // table, HTML). Only inside a paragraph is a list marker a wrapped sentence.
        let mut in_paragraph = false;
        // A block starts after a blank line and after a heading, which is a block of one line.
        let mut starts_block = true;
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") {
                in_fence = !in_fence;
                in_paragraph = false;
                starts_block = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            if trimmed.is_empty() {
                in_paragraph = false;
                starts_block = true;
                continue;
            }
            if starts_block {
                in_paragraph = !(opens_list_item(line)
                    || trimmed.starts_with('#')
                    || trimmed.starts_with('|')
                    || trimmed.starts_with('<')
                    || trimmed.starts_with('>'));
            } else if in_paragraph && opens_list_item(line) {
                problems.push(format!(
                    "{}:{}: `{}` - a wrapped line of a paragraph starts a list here; move the marker to the line before",
                    show(chapter),
                    index + 1,
                    trimmed
                ));
            }
            starts_block = trimmed.starts_with('#');
        }
    }
    assert!(!files.is_empty(), "no chapter found: the guard checked nothing");
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
