//! The guard of the Russian book (ADR-026): `book/po/ru.po` translates the English chapters through
//! gettext, and nothing in the build would notice a translation that went wrong.
//!
//! - The catalog is whole: no entry is untranslated or `fuzzy` (gettext shows the English text for
//!   both, so a half-done catalog builds a book that silently mixes the two), and none is obsolete.
//! - Each entry says what its English says about the code: the same inline code spans and the same
//!   link targets, and keeps its bold and italic marks. A translation that drops `World::spawn`,
//!   points a link elsewhere or loses the emphasis of a defined term is refused.
//! - Every heading below the chapter title carries an explicit `{#id}` in the English source. The
//!   Russian book takes its anchors from there, so `events.md#a-system-that-does-not-run` reaches
//!   the same section in both books; a heading without one would get an anchor made from the
//!   Russian text, and every link to it would break in the translation only.
//!
//! Whether the catalog covers the current English text is checked in CI, where `mdbook-xgettext`
//! extracts the text afresh and `msgcmp` compares (book/po/README.md).

use std::fs;
use std::path::{Path, PathBuf};

fn book_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().expect("book root")
}

struct Entry {
    msgid: String,
    msgstr: String,
    fuzzy: bool,
    line: usize,
}

fn unquote(text: &str) -> String {
    let inner = text.trim().strip_prefix('"').and_then(|t| t.strip_suffix('"')).expect("a quoted PO string");
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The entries of a PO file, and the lines of its obsolete (`#~`) entries.
fn parse_po(text: &str) -> (Vec<Entry>, Vec<usize>) {
    let mut entries = Vec::new();
    let mut obsolete = Vec::new();
    let mut current: Option<Entry> = None;
    let mut field_is_msgstr = false;
    for (index, line) in text.lines().enumerate() {
        let line_no = index + 1;
        if line.trim().is_empty() {
            entries.extend(current.take());
            continue;
        }
        let entry = current.get_or_insert_with(|| Entry { msgid: String::new(), msgstr: String::new(), fuzzy: false, line: line_no });
        if line.starts_with("#~") {
            obsolete.push(line_no);
        } else if let Some(flags) = line.strip_prefix("#,") {
            entry.fuzzy |= flags.split(',').any(|f| f.trim() == "fuzzy");
        } else if line.starts_with('#') {
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            field_is_msgstr = false;
            entry.msgid = unquote(rest);
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            field_is_msgstr = true;
            entry.msgstr = unquote(rest);
        } else if line.starts_with('"') {
            let target = if field_is_msgstr { &mut entry.msgstr } else { &mut entry.msgid };
            target.push_str(&unquote(line));
        } else {
            panic!("ru.po:{line_no}: a line this guard does not read: `{line}`");
        }
    }
    entries.extend(current);
    (entries, obsolete)
}

/// The inline code spans of a message, sorted: what it says about the API.
fn code_spans(text: &str) -> Vec<String> {
    let mut spans: Vec<String> = text.split('`').skip(1).step_by(2).map(str::to_string).collect();
    spans.sort();
    spans
}

/// The targets of a message's links, sorted.
fn link_targets(text: &str) -> Vec<String> {
    let mut targets: Vec<String> =
        text.split("](").skip(1).map(|rest| rest.split(')').next().unwrap_or("").to_string()).collect();
    targets.sort();
    targets
}

/// How many `**` a message holds outside its code spans: bold lead-ins carry the structure.
fn bold_marks(text: &str) -> usize {
    text.split('`').step_by(2).map(|prose| prose.matches("**").count()).sum()
}

/// How many `_` emphasis marks a message holds outside its code spans: an `_` between two letters
/// is part of a word (`ApexForge_ECS`), any other opens or closes italics - a defined term.
fn italic_marks(text: &str) -> usize {
    text.split('`')
        .step_by(2)
        .map(|prose| {
            let chars: Vec<char> = prose.chars().collect();
            (0..chars.len())
                .filter(|&i| chars[i] == '_')
                .filter(|&i| {
                    let before = i.checked_sub(1).map(|j| chars[j]).is_some_and(char::is_alphanumeric);
                    let after = chars.get(i + 1).copied().is_some_and(char::is_alphanumeric);
                    !(before && after)
                })
                .count()
        })
        .sum()
}

#[test]
fn the_russian_catalog_is_whole_and_says_what_the_english_says() {
    let path = book_root().join("po").join("ru.po");
    let text = fs::read_to_string(&path).expect("book/po/ru.po");
    let (entries, obsolete) = parse_po(&text);
    let mut problems = Vec::new();

    let header = entries.first().filter(|e| e.msgid.is_empty()).expect("ru.po starts with its header");
    if !header.msgstr.lines().any(|l| l.trim() == "Language: ru") {
        problems.push("ru.po: the header does not say `Language: ru`".to_string());
    }
    for line in obsolete {
        problems.push(format!("ru.po:{line}: an obsolete entry - the English text it translated is gone, drop it"));
    }
    for entry in entries.iter().skip(1) {
        let start: String = entry.msgid.chars().take(60).collect();
        let at = format!("ru.po:{} `{start}`", entry.line);
        if entry.msgstr.trim().is_empty() {
            problems.push(format!("{at}: not translated"));
            continue;
        }
        if entry.fuzzy {
            problems.push(format!("{at}: fuzzy - the English changed, check the translation and drop the flag"));
        }
        if code_spans(&entry.msgid) != code_spans(&entry.msgstr) {
            problems.push(format!(
                "{at}: the code spans differ - {:?} against {:?}",
                code_spans(&entry.msgid),
                code_spans(&entry.msgstr)
            ));
        }
        if link_targets(&entry.msgid) != link_targets(&entry.msgstr) {
            problems.push(format!(
                "{at}: the links differ - {:?} against {:?}",
                link_targets(&entry.msgid),
                link_targets(&entry.msgstr)
            ));
        }
        if bold_marks(&entry.msgid) != bold_marks(&entry.msgstr) {
            problems.push(format!("{at}: the bold text differs"));
        }
        if italic_marks(&entry.msgid) != italic_marks(&entry.msgstr) {
            problems.push(format!("{at}: the italic text differs"));
        }
    }

    assert!(entries.len() > 100, "ru.po holds {} entries: the guard checked next to nothing", entries.len());
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn every_section_heading_carries_the_anchor_both_books_share() {
    let src = book_root().join("src");
    let mut problems = Vec::new();
    let mut headings = 0usize;
    for entry in fs::read_dir(&src).expect("read book/src") {
        let path = entry.expect("dir entry").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if path.extension().is_none_or(|e| e != "md") || name == "SUMMARY.md" {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read chapter");
        let mut in_fence = false;
        for (index, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            let level = line.chars().take_while(|&c| c == '#').count();
            if in_fence || level < 2 || !line[level..].starts_with(' ') {
                continue;
            }
            headings += 1;
            let title = line.trim_end();
            let anchored = title
                .rsplit_once(" {#")
                .is_some_and(|(_, id)| id.ends_with('}') && id.len() > 1 && !id.contains(' '));
            if !anchored {
                problems.push(format!(
                    "book/src/{name}:{}: `{title}` has no `{{#id}}` - add the id mdBook gives it today, so the Russian book keeps the anchor",
                    index + 1
                ));
            }
        }
    }
    assert!(headings > 0, "no section heading found: the guard checked nothing");
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
