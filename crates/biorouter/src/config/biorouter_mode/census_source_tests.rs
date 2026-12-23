//! What the approval-mode censuses read: the repository's Rust source under
//! `crates/*/src`, with comment lines blanked and every line marked as shipped
//! or test-only.
//!
//! Test-only means a file a `#[cfg(test)]` module declaration brings in (and
//! every module file under it), or the lines of an item written right after a
//! `#[cfg(test)]` attribute (a module, function, `impl`, field or statement),
//! found with a small lexer that skips strings, character literals and
//! comments. If an end is ever not found, [`shipped_rust_sources`] panics
//! rather than guess. The census of the programs tests write
//! (`written_executables_tests`) reads the same marked sources.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use regex::Regex;

pub(crate) fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root resolves")
}

/// The function a line sits in: the nearest `fn` at or above it.
pub(super) fn enclosing_rust_fn(lines: &[String], line: usize) -> String {
    let function = Regex::new(
        r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"#,
    )
    .unwrap();
    lines[..=line]
        .iter()
        .rev()
        .find_map(|l| function.captures(l).map(|c| c[1].to_string()))
        .unwrap_or_else(|| "<no enclosing fn>".to_string())
}

/// The zero-based line a byte offset of `code` falls on.
pub(crate) fn line_of(code: &str, byte: usize) -> usize {
    code.as_bytes()[..byte]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
}

pub(crate) struct RustSource {
    /// Path from the repository root, `/`-separated.
    pub(crate) rel: String,
    /// The file's lines, comment lines blanked so the count is kept.
    pub(crate) lines: Vec<String>,
    /// Per line: true when it is test-only.
    pub(crate) test_only: Vec<bool>,
}

impl RustSource {
    /// The lines joined, so a call split across lines still matches.
    pub(crate) fn code(&self) -> String {
        self.lines.join("\n")
    }
}

fn blank_comment_lines(body: &str) -> Vec<String> {
    body.replace("\r\n", "\n")
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("//") {
                String::new()
            } else {
                line.to_string()
            }
        })
        .collect()
}

fn is_test_cfg(trimmed: &str) -> Option<&str> {
    ["#[cfg(test)]", "#[cfg(all(test,"]
        .iter()
        .find(|prefix| trimmed.starts_with(*prefix))
        .map(|_| {
            // What follows the attribute on its own line, if anything.
            let close = trimmed.find(")]").map_or(trimmed.len(), |i| i + 2);
            trimmed.get(close..).unwrap_or("").trim_start()
        })
}

/// Whether the item starting at `text` is an item (a function, module, type,
/// `impl`, `use`, `static`, `const`, `let` ...), which ends at a `;` or where
/// its block closes, rather than a field, variant, arm or expression, which
/// also ends at a `,`.
fn is_item(text: &str) -> bool {
    let mut rest = text.trim_start();
    if let Some(after) = rest.strip_prefix("pub") {
        rest = after.trim_start();
        if rest.starts_with('(') {
            rest = rest
                .find(')')
                .and_then(|i| rest.get(i + 1..))
                .unwrap_or("")
                .trim_start();
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '!')
        .collect();
    matches!(
        word.as_str(),
        "fn" | "async"
            | "const"
            | "unsafe"
            | "extern"
            | "impl"
            | "struct"
            | "enum"
            | "union"
            | "trait"
            | "mod"
            | "type"
            | "use"
            | "static"
            | "let"
            | "macro_rules!"
    )
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The zero-based last line of the item that starts at byte `start` of
/// `code`, which is on line `start_line`.
///
/// A small lexer: strings (raw ones too), character literals and comments are
/// skipped, so a brace or comma inside them does not count.
fn item_end(code: &str, start: usize, start_line: usize, rel: &str) -> usize {
    let text = code
        .get(start..)
        .expect("the item starts on a character boundary");
    let item = is_item(text);
    let bytes = text.as_bytes();
    let (mut depth, mut angle) = (0i32, 0i32);
    let (mut line, mut last_content) = (start_line, start_line);
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied().unwrap_or(0);
        let prev = if i > 0 { bytes[i - 1] } else { b' ' };
        match b {
            b'\n' => line += 1,
            b'/' if next == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if next == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b'\n') {
                        line += 1;
                    }
                    i += 1;
                }
                last_content = line;
            }
            b'r' if (next == b'"' || next == b'#')
                && (!is_ident(prev) || (prev == b'b' && (i < 2 || !is_ident(bytes[i - 2])))) =>
            {
                let hashes = bytes[i + 1..].iter().take_while(|c| **c == b'#').count();
                if bytes.get(i + 1 + hashes) == Some(&b'"') {
                    let close: Vec<u8> = std::iter::once(b'"')
                        .chain(std::iter::repeat_n(b'#', hashes))
                        .collect();
                    i += 2 + hashes;
                    while i < bytes.len() && !bytes[i..].starts_with(&close) {
                        if bytes[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                    i += close.len();
                    last_content = line;
                    continue;
                }
            }
            b'\'' => {
                // A character literal, or a lifetime (which has no closing quote
                // one character later).
                if next == b'\\' {
                    // Past the backslash and the character it escapes.
                    i += 3;
                    while i < bytes.len() && bytes[i] != b'\'' {
                        i += 1;
                    }
                } else if bytes.get(i + 2) == Some(&b'\'') {
                    i += 2;
                } else if next >= 0x80 {
                    let width = text
                        .get(i + 1..)
                        .and_then(|rest| rest.chars().next())
                        .map_or(1, char::len_utf8);
                    if bytes.get(i + 1 + width) == Some(&b'\'') {
                        i += 1 + width;
                    }
                }
                last_content = line;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                last_content = line;
            }
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return last_content;
                }
                depth -= 1;
                last_content = line;
                if depth == 0 && b == b'}' && angle == 0 {
                    return line;
                }
            }
            b'<' if !item && depth == 0 && next != b'=' => angle += 1,
            b'>' if !item && depth == 0 && angle > 0 && prev != b'-' && prev != b'=' => angle -= 1,
            b';' if depth == 0 && angle == 0 => return line,
            b',' if !item && depth == 0 && angle == 0 => return line,
            _ if !b.is_ascii_whitespace() => last_content = line,
            _ => {}
        }
        i += 1;
    }
    panic!(
        "{rel}:{}: the census could not find where this #[cfg(test)] item ends",
        start_line + 1
    );
}

/// Marks the test-only lines of one file and returns the names (with any
/// `#[path]`) of the module files those lines declare.
fn mark_test_items(
    lines: &[String],
    rel: &str,
    file_is_test: bool,
) -> (Vec<bool>, Vec<(String, Option<String>)>) {
    static MODULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;").unwrap()
    });
    static PATH_ATTR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^\s*#\[path\s*=\s*"([^"]+)"\s*\]"#).unwrap());
    let mut test_only = vec![file_is_test; lines.len()];
    if !file_is_test {
        let code = lines.join("\n");
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(
                code.bytes()
                    .enumerate()
                    .filter(|(_, b)| *b == b'\n')
                    .map(|(i, _)| i + 1),
            )
            .collect();
        let mut i = 0;
        while i < lines.len() {
            let line = &lines[i];
            let trimmed = line.trim_start();
            let Some(rest) = is_test_cfg(trimmed) else {
                i += 1;
                continue;
            };
            let (start, from_byte) = if rest.is_empty() {
                let mut j = i + 1;
                while j < lines.len()
                    && (lines[j].trim().is_empty() || lines[j].trim_start().starts_with("#["))
                {
                    j += 1;
                }
                (j, 0)
            } else {
                (i, line.len() - rest.len())
            };
            if start >= lines.len() {
                break;
            }
            let end = item_end(&code, line_starts[start] + from_byte, start, rel);
            for flag in &mut test_only[i..=end] {
                *flag = true;
            }
            i = end + 1;
        }
    }
    let mut children = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !test_only[i] {
            continue;
        }
        if let Some(found) = MODULE.captures(line) {
            let path = lines[..i]
                .iter()
                .rev()
                .take_while(|l| l.trim_start().starts_with("#["))
                .find_map(|l| PATH_ATTR.captures(l).map(|c| c[1].to_string()));
            children.push((found[1].to_string(), path));
        }
    }
    (test_only, children)
}

/// The file a `mod name;` (or `#[path = "..."] mod name;`) in `parent` loads.
fn module_file(root: &Path, parent: &str, name: &str, path: Option<&str>) -> Option<String> {
    let parent_path = root.join(parent);
    let dir = parent_path.parent()?;
    let file_name = parent_path.file_name()?.to_str()?;
    let candidates: Vec<PathBuf> = match path {
        Some(path) => vec![dir.join(path)],
        None => {
            let base = if matches!(file_name, "mod.rs" | "lib.rs" | "main.rs") {
                dir.to_path_buf()
            } else {
                dir.join(file_name.trim_end_matches(".rs"))
            };
            vec![
                base.join(format!("{name}.rs")),
                base.join(name).join("mod.rs"),
            ]
        }
    };
    candidates.into_iter().find(|c| c.is_file()).map(|c| {
        c.strip_prefix(root)
            .unwrap_or(&c)
            .to_string_lossy()
            .replace('\\', "/")
    })
}

/// Every `.rs` file under `crates/*/src`, each line marked shipped or
/// test-only.
pub(crate) fn shipped_rust_sources(root: &Path) -> Arc<[RustSource]> {
    static SOURCES: OnceLock<Arc<[RustSource]>> = OnceLock::new();
    // Only the checkout is immutable for the duration of the test process.
    if root != repository_root() {
        return scan_rust_sources(root).into();
    }
    Arc::clone(SOURCES.get_or_init(|| scan_rust_sources(root).into()))
}

fn scan_rust_sources(root: &Path) -> Vec<RustSource> {
    let mut sources: Vec<RustSource> = Vec::new();
    for entry in walkdir::WalkDir::new(root.join("crates")) {
        let entry = entry.expect("the census must not silently skip an unreadable directory");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let mut parts = rel.split('/');
        if parts.next() != Some("crates") || parts.nth(1) != Some("src") {
            continue;
        }
        let body = std::fs::read_to_string(path).expect("source file reads");
        sources.push(RustSource {
            lines: blank_comment_lines(&body),
            test_only: Vec::new(),
            rel,
        });
    }
    assert!(
        sources.len() > 500,
        "the census read only {} source files; it is not looking where the code is",
        sources.len()
    );

    // Test-only files reach a fixpoint: a file a test module declares is test
    // code, and so is every module file it declares in turn.
    let mut test_files: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut found: BTreeSet<String> = BTreeSet::new();
        for source in &sources {
            let (_, children) =
                mark_test_items(&source.lines, &source.rel, test_files.contains(&source.rel));
            for (name, path) in children {
                if let Some(file) = module_file(root, &source.rel, &name, path.as_deref()) {
                    if !test_files.contains(&file) {
                        found.insert(file);
                    }
                }
            }
        }
        if found.is_empty() {
            break;
        }
        test_files.extend(found);
    }
    for source in &mut sources {
        source.test_only =
            mark_test_items(&source.lines, &source.rel, test_files.contains(&source.rel)).0;
    }
    sources
}

#[test]
fn the_mode_censuses_share_the_marked_workspace_sources() {
    let root = repository_root();
    let first = shipped_rust_sources(&root);
    let other = std::thread::spawn(move || shipped_rust_sources(&root))
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
    assert!(std::ptr::eq(first.as_ptr(), other.as_ptr()));
}

#[test]
fn the_test_only_marks_follow_cfg_test() {
    let root = repository_root();
    let sources = shipped_rust_sources(&root);
    let by_rel = |rel: &str| {
        sources
            .iter()
            .find(|s| s.rel == rel)
            .unwrap_or_else(|| panic!("{rel} was not read"))
    };
    let line_with = |source: &RustSource, needle: &str| {
        source
            .lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{} has no line with {needle:?}", source.rel))
    };

    // A file a `#[cfg(test)] #[path = ...] mod` loads is test-only throughout.
    let tests_file = by_rel("crates/biorouter/src/agents/agent_mode_cell_tests.rs");
    assert!(tests_file.test_only.iter().all(|t| *t));
    // A plain `#[cfg(test)] mod name;` too, resolved beside a non-mod file.
    let census = by_rel("crates/biorouter/src/config/biorouter_mode/reader_census_tests.rs");
    assert!(census.test_only.iter().all(|t| *t));

    // In a shipped file, the door is shipped and the inline test module is not.
    let agent = by_rel("crates/biorouter/src/agents/agent.rs");
    assert!(!agent.test_only[line_with(agent, "pub fn set_mode(&self")]);
    assert!(!agent.test_only[line_with(agent, "pub fn with_config(config: AgentConfig)")]);
    assert!(agent.test_only[line_with(agent, "async fn agent_for_tests(mode")]);
    assert!(
        agent.test_only[line_with(agent, "fn coding_agent_bridge_steering_is_scoped_to_direct")]
    );

    // A `#[cfg(test)]` top-level function ends at its own closing brace.
    let bridge = by_rel("crates/biorouter/src/providers/coding_agent/bridge.rs");
    let inert = line_with(bridge, "pub(crate) fn inert_grant_for_test()");
    assert!(bridge.test_only[inert]);
    assert!(!bridge.test_only[line_with(bridge, "pub fn live_grants() -> usize")]);
    assert!(!bridge.test_only[line_with(bridge, "pub fn active_bridge_url()")]);

    // A shipped file is not swallowed by its own test module's opening line.
    let mode = by_rel("crates/biorouter/src/config/biorouter_mode.rs");
    assert!(!mode.test_only[line_with(mode, "pub(crate) fn replace_mode(")]);
    assert!(mode.test_only[line_with(mode, "fn a_cloned_cell_is_a_copy_not_a_share")]);
}
