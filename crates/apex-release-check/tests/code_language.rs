//! The code of the repository is written in English - comments, docs, string literals, the
//! book's scripts. Russian lives in the `.md` documents and in the translation catalog.
//!
//! Found without a gate: `book/lang-switch.js` held the word "Russian" in Cyrillic under a comment
//! saying it was written as escapes (2026-12-15). The one ratified exception is the historical
//! phase and fork glyphs of old comments - `R-5` and `F3` written with the Cyrillic letters Er
//! and Ef: a notation, not Russian text.

use std::path::Path;
use std::process::Command;

/// Extensions of the files that are code.
const CODE: &[&str] = &["rs", "js", "css", "toml", "wgsl", "lua"];

fn cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
}

/// The line with every historical glyph taken out: a Cyrillic Er and a hyphen, or a Cyrillic Ef,
/// before a digit.
fn without_glyphs(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let glyph = match c {
            '\u{0420}' => chars.get(i + 1) == Some(&'-') && chars.get(i + 2).is_some_and(|d| d.is_ascii_digit()),
            '\u{0424}' => chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()),
            _ => false,
        };
        if !glyph {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[test]
fn no_code_file_holds_cyrillic() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let listed = Command::new("git")
        .args(["ls-files"])
        .current_dir(&root)
        .output()
        .expect("git lists the files of the repository");
    assert!(listed.status.success(), "git ls-files failed: the gate cannot see the code");
    let files = String::from_utf8(listed.stdout).expect("file names are UTF-8");
    let mut checked = 0usize;
    let mut found = Vec::new();
    for file in files.lines() {
        let is_code = Path::new(file)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| CODE.contains(&e));
        if !is_code {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root.join(file)) else { continue };
        checked += 1;
        for (n, line) in text.lines().enumerate() {
            if without_glyphs(line).chars().any(cyrillic) {
                found.push(format!("{file}:{}", n + 1));
            }
        }
    }
    assert!(checked > 100, "only {checked} code files were read: the walk lost the repository");
    assert!(
        found.is_empty(),
        "Cyrillic in code (write it in English, or as \\u escapes where the text must be Russian):\n  {}",
        found.join("\n  ")
    );
}

#[test]
fn the_glyph_exception_is_only_the_glyph() {
    assert!(!without_glyphs("the R-5 canon (\u{0420}-5, \u{0424}3)").chars().any(cyrillic));
    assert!(without_glyphs("\u{0420}\u{0443}\u{0441}\u{0441}\u{043a}\u{0438}\u{0439}").chars().any(cyrillic));
    assert!(without_glyphs("\u{0420}-x").chars().any(cyrillic), "a glyph is followed by a digit");
}
