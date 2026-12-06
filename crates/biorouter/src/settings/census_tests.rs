//! Censuses 1, 2, 3, 6, 7 and 8: the registry is complete, it covers every key the code
//! reads, it never offers a capability or destination key, sensitive entries are never
//! plainly direct, no entry names a secret, and no built-in skill names a registry id.
//! Census 5 is `golden_tiers.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use super::registry::{registry, Area, Class, ListItem, Rule, Store, Tier, ValueType};
use super::unregistered::{unregistered_reason, UNREGISTERED_CONFIG_KEYS};

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crate sits in crates/")
        .to_path_buf()
}

#[test]
fn registry_parses_and_every_entry_is_complete() {
    let registry = registry();
    let problems = registry.problems();
    assert!(
        problems.is_empty(),
        "settings/registry.json has {} problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
    // Every area the map names is populated, the hidden one included.
    for area in [
        Area::Appearance,
        Area::Layout,
        Area::Display,
        Area::General,
        Area::Approvals,
        Area::Safety,
        Area::Capabilities,
        Area::Contexts,
        Area::AppSdk,
        Area::Dictation,
        Area::Dictionary,
        Area::Usage,
        Area::Privacy,
        Area::ThisChat,
        Area::Terminal,
        Area::Advanced,
        Area::Elsewhere,
    ] {
        assert!(
            registry.area_info(area).is_some(),
            "area {} is not in the area list",
            area.as_str()
        );
    }
    assert_eq!(registry.areas.len(), 17, "sixteen areas and the hidden one");
}

/// The registry's JSON round-trips through the typed structs with nothing lost, so a field
/// the structs do not know cannot hide in it.
#[test]
fn the_registry_round_trips_through_its_types() {
    let source: Value = serde_json::from_str(super::registry::REGISTRY_JSON).expect("json");
    let typed = serde_json::to_value(registry()).expect("serialize");
    let mut differing: Vec<String> = ["version", "areas", "groups", "sections"]
        .into_iter()
        .filter(|key| source[key] != typed[key])
        .map(str::to_string)
        .collect();
    let empty = Vec::new();
    let source_settings = source["settings"].as_array().unwrap_or(&empty);
    let typed_settings = typed["settings"].as_array().unwrap_or(&empty);
    if source_settings.len() != typed_settings.len() {
        differing.push("the number of settings".into());
    }
    for (written, read) in source_settings.iter().zip(typed_settings) {
        if written != read {
            differing.push(format!(
                "{}:\n  written {written}\n  read    {read}",
                written["id"]
            ));
        }
    }
    assert!(
        differing.is_empty(),
        "registry.json holds something its types drop:\n{}",
        differing.join("\n")
    );
}

/// The nine Contexts switches are exactly the shipped contexts, under the key the switch
/// writes.
#[test]
fn the_contexts_entries_are_the_shipped_contexts() {
    let registry = registry();
    let registered: BTreeSet<&str> = registry
        .entries_in(Area::Contexts)
        .filter_map(|entry| match &entry.store {
            Store::Config { key } if key.starts_with("context_") => Some(key.as_str()),
            _ => None,
        })
        .collect();
    let shipped: BTreeSet<String> = crate::agents::skills_extension::context_ids()
        .map(crate::agents::skills_extension::context_config_key)
        .collect();
    let shipped: BTreeSet<&str> = shipped.iter().map(String::as_str).collect();
    assert_eq!(registered, shipped);
}

/// The two dictionary settings and the two dictation history switches are registered by
/// their stored field names.
#[test]
fn the_dictation_records_fields_are_registered() {
    let registry = registry();
    let registered = |record: &str| -> BTreeSet<String> {
        registry
            .settings
            .iter()
            .filter_map(|entry| match &entry.store {
                Store::Record {
                    record: name,
                    field,
                    ..
                } if name == record => Some(field.clone()),
                _ => None,
            })
            .collect()
    };
    let fields_of = |value: Value| -> BTreeSet<String> {
        value
            .as_object()
            .expect("a settings struct serializes to an object")
            .keys()
            .cloned()
            .collect()
    };
    let dictionary = fields_of(
        serde_json::to_value(biorouter_dictation::store::schema::StoreSettings::default())
            .expect("serialize"),
    );
    assert_eq!(
        dictionary,
        registered("dictionary"),
        "dictionary.json settings"
    );
    let history = fields_of(
        serde_json::to_value(biorouter_dictation::history::schema::HistorySettings::default())
            .expect("serialize"),
    );
    assert_eq!(
        history,
        registered("dictation_history"),
        "dictation history settings"
    );
}

// ---------------------------------------------------------------------------- census 2

/// The calls that read or write a configuration key, with the key as a string literal or as a
/// constant (`get_param(SLASH_COMMANDS_CONFIG_KEY)`, `get_param::<Value>(CREW_TASK_MODEL)`).
static PARAM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"\b(?:get_param|get_persisted_param|set_param)\s*(?:::\s*<[^"(]*>)?\s*\(\s*(?:"([A-Za-z0-9_\.]+)"|&?\s*(?:(?:crate|self|super|[a-z_][a-z0-9_]*)\s*::\s*)*([A-Z][A-Z0-9_]*)\s*[,)])"#,
    )
    .expect("param pattern")
});
/// Environment reads, with the name as a literal or a constant.
static ENV: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"\benv::var(?:_os)?\s*\(\s*(?:"([A-Za-z0-9_]+)"|&?\s*(?:(?:crate|self|super|[a-z_][a-z0-9_]*)\s*::\s*)*([A-Z][A-Z0-9_]*)\s*\))"#,
    )
    .expect("env pattern")
});
/// A string constant in one of Biorouter's own namespaces, counted wherever it is used.
static CONST: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"const\s+[A-Z0-9_]+\s*:\s*&(?:'static\s+)?str\s*=\s*"((?:BIOROUTER_|LLAMACPP_|OLLAMA_|SMART_APPROVE_|SECURITY_|PERMISSION_)[A-Z0-9_]+)""#,
    )
    .expect("const pattern")
});
/// Every string constant or static, of any value, so a key passed by its constant resolves.
static STRING_CONST: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"\b(?:const|static)\s+([A-Z][A-Z0-9_]*)\s*:\s*&\s*(?:'static\s+)?str\s*=\s*"([^"\\]*)""#,
    )
    .expect("string constant pattern")
});
static MACRO: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"config_value!\(\s*([A-Z0-9_]+)").expect("macro pattern"));
/// Environment reads in Biorouter's own namespaces; everything else (HOME, PATH) is the
/// platform's.
static OWN_NAMESPACE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(BIOROUTER_|LLAMACPP_|OLLAMA_|SMART_APPROVE_|SECURITY_|PERMISSION_|CLAUDE_THINKING_|OSV_)")
        .expect("namespace pattern")
});
/// `mod name;` (the file of a module declared under a test-only attribute is test code).
static MOD_DECLARATION: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bmod\s+([a-z_][a-z0-9_]*)\s*;").expect("mod declaration pattern"));

/// What a byte of Rust source is part of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lexeme {
    Code,
    Comment,
    Literal,
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Classify every byte of `source` the way the Rust lexer reads it: line comments, nested
/// block comments, strings with escapes, raw strings (`r#"…"#`, `br"…"`, `cr"…"`), and char
/// literals told apart from lifetimes and labels (`'{'` is a literal, `'a` a lifetime).
fn lex(source: &str) -> Vec<Lexeme> {
    let bytes = source.as_bytes();
    let mut kinds = vec![Lexeme::Code; bytes.len()];
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        let next = bytes.get(i + 1).copied();
        if byte == b'/' && next == Some(b'/') {
            let end = source
                .get(i..)
                .and_then(|rest| rest.find('\n'))
                .map_or(bytes.len(), |offset| i + offset);
            kinds[i..end].fill(Lexeme::Comment);
            i = end;
            continue;
        }
        if byte == b'/' && next == Some(b'*') {
            let start = i;
            let mut depth = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            let end = i.min(bytes.len());
            kinds[start..end].fill(Lexeme::Comment);
            i = end;
            continue;
        }
        let at_boundary = i == 0 || !is_ident_byte(bytes[i - 1]);
        let raw_quote = match (byte, next) {
            (b'r', _) => Some(i + 1),
            (b'b' | b'c', Some(b'r')) => Some(i + 2),
            _ => None,
        };
        if let (true, Some(mut quote)) = (at_boundary, raw_quote) {
            let mut hashes = 0;
            while bytes.get(quote) == Some(&b'#') {
                hashes += 1;
                quote += 1;
            }
            if bytes.get(quote) == Some(&b'"') {
                let mut k = quote + 1;
                let end = loop {
                    if k >= bytes.len() {
                        break bytes.len();
                    }
                    if bytes[k] == b'"'
                        && bytes
                            .get(k + 1..k + 1 + hashes)
                            .is_some_and(|run| run.iter().all(|&h| h == b'#'))
                    {
                        break k + 1 + hashes;
                    }
                    k += 1;
                };
                kinds[i..end].fill(Lexeme::Literal);
                i = end;
                continue;
            }
        }
        if byte == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            let end = (i + 1).min(bytes.len());
            kinds[start..end].fill(Lexeme::Literal);
            i = end;
            continue;
        }
        if byte == b'\'' {
            if next == Some(b'\\') {
                // `'\n'`, `'\''`, `'\u{1F600}'`: the quote, the backslash, the escaped byte, then
                // up to the closing quote.
                let start = i;
                i += 3;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                let end = (i + 1).min(bytes.len());
                kinds[start..end].fill(Lexeme::Literal);
                i = end;
                continue;
            }
            if let Some(character) = source.get(i + 1..).and_then(|rest| rest.chars().next()) {
                let after = i + 1 + character.len_utf8();
                if character != '\'' && bytes.get(after) == Some(&b'\'') {
                    kinds[i..=after].fill(Lexeme::Literal);
                    i = after + 1;
                    continue;
                }
            }
            // A lifetime or a label.
            i += 1;
            continue;
        }
        i += 1;
    }
    kinds
}

/// The top-level arguments of a `cfg` predicate list, `a,all(b,c)` → `a`, `all(b,c)`.
fn top_level_args(list: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, character) in list.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(list.get(start..index).unwrap_or_default());
                start = index + 1;
            }
            _ => {}
        }
    }
    args.push(list.get(start..).unwrap_or_default());
    args
}

/// Whether an attribute's body (whitespace removed) makes what it marks exist only in test
/// builds: `cfg(test)` or `cfg(all(test, …))`. `cfg(not(test))` and `cfg(any(test, …))` do not.
fn is_test_cfg(body: &str) -> bool {
    let Some(predicate) = body
        .strip_prefix("cfg(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    predicate == "test"
        || predicate
            .strip_prefix("all(")
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|args| top_level_args(args).contains(&"test"))
}

/// The attribute whose `#` is at `at`: where it ends, whether it is inner (`#![…]`), and
/// whether it is test-only.
fn attribute_at(source: &str, kinds: &[Lexeme], at: usize) -> Option<(usize, bool, bool)> {
    let bytes = source.as_bytes();
    let mut i = at + 1;
    let inner = bytes.get(i) == Some(&b'!');
    if inner {
        i += 1;
    }
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    let open = i;
    let mut depth = 0usize;
    while i < bytes.len() {
        if kinds[i] == Lexeme::Code {
            match bytes[i] {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    let body: String = source
        .get(open + 1..i)
        .unwrap_or_default()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    Some(((i + 1).min(bytes.len()), inner, is_test_cfg(&body)))
}

/// Keywords that start an item whose body is one brace block (`fn`, `mod`, `impl`…).
const BLOCK_ITEMS: &[&str] = &[
    "fn",
    "mod",
    "impl",
    "struct",
    "enum",
    "trait",
    "union",
    "macro_rules",
];

/// Keywords that start an expression statement ending at its block (`if … { }`, with any
/// `else`), rather than at a `;`.
const BLOCK_EXPRESSIONS: &[&str] = &["if", "match", "loop", "while", "for", "unsafe"];

/// What an attribute marks, which decides where it ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Marked {
    /// `#![cfg(test)]`: the rest of the enclosing module.
    Module,
    /// An item with one brace body (`fn`, `mod`, `impl`, a `tokio::task_local! { }` call), or
    /// one ending at `;` (`mod x;`, `struct A(u8);`).
    Item,
    /// `if`, `match`, `loop`, a bare block: ends at its block, `else` included.
    BlockExpression,
    /// A `let`, `const`, `use`, field or arm: ends at its `;` or `,`.
    Expression,
}

/// The first code byte at or after `from`, past whitespace, comments and attributes.
fn first_code(source: &str, kinds: &[Lexeme], from: usize) -> usize {
    let bytes = source.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if kinds[i] != Lexeme::Code || bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i] == b'#' {
            if let Some((attribute_end, _, _)) = attribute_at(source, kinds, i) {
                i = attribute_end;
                continue;
            }
        }
        return i;
    }
    bytes.len()
}

/// The identifier that starts at `at`, or "".
fn word_at(source: &str, at: usize) -> &str {
    let bytes = source.as_bytes();
    let end = (at..bytes.len())
        .find(|&i| !is_ident_byte(bytes[i]))
        .unwrap_or(bytes.len());
    source.get(at..end).unwrap_or_default()
}

fn marked_by(source: &str, kinds: &[Lexeme], from: usize, inner: bool) -> Marked {
    if inner {
        return Marked::Module;
    }
    let bytes = source.as_bytes();
    let first = first_code(source, kinds, from);
    if bytes.get(first) == Some(&b'{') || BLOCK_EXPRESSIONS.contains(&word_at(source, first)) {
        return Marked::BlockExpression;
    }
    let mut depth = 0usize;
    let mut word_start = None;
    for i in from..bytes.len() {
        let byte = bytes[i];
        let code = kinds[i] == Lexeme::Code;
        if code && is_ident_byte(byte) {
            word_start.get_or_insert(i);
            continue;
        }
        if let Some(start) = word_start.take() {
            if BLOCK_ITEMS.contains(&source.get(start..i).unwrap_or_default()) {
                return Marked::Item;
            }
        }
        if !code {
            continue;
        }
        match byte {
            // A macro called with braces (`thread_local! { … }`) is an item.
            b'!' if depth == 0 && bytes.get(first_code(source, kinds, i + 1)) == Some(&b'{') => {
                return Marked::Item;
            }
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            b'{' | b'=' | b';' | b',' | b'}' if depth == 0 => return Marked::Expression,
            _ => {}
        }
    }
    Marked::Expression
}

/// Where what an attribute marks ends, scanning from `from` (just after the attribute).
fn item_end(source: &str, kinds: &[Lexeme], from: usize, inner: bool) -> usize {
    let bytes = source.as_bytes();
    let marked = marked_by(source, kinds, from, inner);
    let mut depth = 0i64;
    for (i, &byte) in bytes.iter().enumerate().skip(from) {
        if kinds[i] != Lexeme::Code {
            continue;
        }
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                // The enclosing block closes: what the attribute marked ended before it.
                if depth < 0 {
                    return i;
                }
                if depth == 0 && byte == b'}' {
                    let else_follows = word_at(source, first_code(source, kinds, i + 1)) == "else";
                    match marked {
                        Marked::Item => return i + 1,
                        Marked::BlockExpression if !else_follows => return i + 1,
                        _ => {}
                    }
                }
            }
            b';' if depth == 0 && marked != Marked::Module => return i + 1,
            b',' if depth == 0 && marked == Marked::Expression => return i + 1,
            _ => {}
        }
    }
    bytes.len()
}

/// A source file with its comments blanked and every test-only item removed, and the modules
/// it declares test-only (`#[cfg(test)] mod golden_tiers;`), whose files are test code too.
fn without_test_code(source: &str) -> (String, Vec<String>) {
    let kinds = lex(source);
    let bytes = source.as_bytes();
    let mut dropped = vec![false; bytes.len()];
    let mut test_modules = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && kinds[i] == Lexeme::Code {
            if let Some((attribute_end, inner, test_only)) = attribute_at(source, &kinds, i) {
                if test_only {
                    let end = item_end(source, &kinds, attribute_end, inner);
                    let item = source.get(attribute_end..end).unwrap_or_default();
                    if let Some(declared) = MOD_DECLARATION.captures(item) {
                        if item.trim_end().ends_with(';') {
                            test_modules.push(declared[1].to_string());
                        }
                    }
                    dropped[i..end].fill(true);
                    i = end;
                } else {
                    i = attribute_end;
                }
                continue;
            }
        }
        i += 1;
    }
    let mut out = String::with_capacity(source.len());
    for (index, character) in source.char_indices() {
        if character == '\n' {
            out.push('\n');
        } else if dropped[index] || kinds[index] == Lexeme::Comment {
            out.push(' ');
        } else {
            out.push(character);
        }
    }
    (out, test_modules)
}

/// Source with comments blanked and every test-only item removed, so test-only keys and keys
/// a comment mentions are not counted.
fn without_test_items(source: &str) -> String {
    without_test_code(source).0
}

fn is_test_file(name: &str) -> bool {
    matches!(name, "tests.rs" | "test_sandbox.rs" | "build.rs")
        || name.ends_with("_tests.rs")
        || name.ends_with("_test.rs")
        || name.starts_with("test_")
        || name.starts_with("tests_")
}

fn walk_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                "target" | "tests" | "benches" | "examples" | "scenario_tests"
            ) {
                continue;
            }
            walk_sources(&path, out);
        } else if name.ends_with(".rs") && !is_test_file(&name) {
            out.push(path);
        }
    }
}

/// The folder a file's child modules live in: beside a `mod.rs`, `lib.rs` or `main.rs`, and in
/// a folder named after the file otherwise.
fn child_module_dir(file: &Path) -> PathBuf {
    let parent = file.parent().unwrap_or(Path::new("")).to_path_buf();
    match file.file_name().and_then(|name| name.to_str()) {
        Some("mod.rs" | "lib.rs" | "main.rs") => parent,
        _ => parent.join(file.file_stem().unwrap_or_default()),
    }
}

/// The workspace's non-test source, each file with its test code removed, and every string
/// constant the code defines.
struct WorkspaceSource {
    /// `(path shown, code)` for every file that is not test code.
    files: Vec<(String, String)>,
    /// Constant name to every value a constant of that name holds somewhere.
    constants: BTreeMap<String, BTreeSet<String>>,
}

static WORKSPACE_SOURCE: Lazy<WorkspaceSource> = Lazy::new(|| {
    let crates = crates_dir();
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(&crates)
        .expect("crates/ is readable")
        .flatten()
    {
        walk_sources(&entry.path().join("src"), &mut paths);
    }
    paths.sort();
    assert!(paths.len() > 100, "the scan found {} files", paths.len());

    let mut stripped = Vec::new();
    let mut test_dirs: Vec<PathBuf> = Vec::new();
    let mut test_files: BTreeSet<PathBuf> = BTreeSet::new();
    for path in paths {
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (code, test_modules) = without_test_code(&source);
        let dir = child_module_dir(&path);
        for module in test_modules {
            test_files.insert(dir.join(format!("{module}.rs")));
            test_dirs.push(dir.join(&module));
        }
        stripped.push((path, code));
    }

    let mut files = Vec::new();
    let mut constants: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (path, code) in stripped {
        if test_files.contains(&path) || test_dirs.iter().any(|dir| path.starts_with(dir)) {
            continue;
        }
        for capture in STRING_CONST.captures_iter(&code) {
            constants
                .entry(capture[1].to_string())
                .or_default()
                .insert(capture[2].to_string());
        }
        let shown = path
            .strip_prefix(&crates)
            .unwrap_or(&path)
            .display()
            .to_string();
        files.push((shown, code));
    }
    WorkspaceSource { files, constants }
});

/// What the scan of the workspace found: every key read, with the first file that reads it,
/// and every constant passed as a key that no string constant defines.
struct KeysRead {
    keys: BTreeMap<String, String>,
    unresolved: BTreeSet<String>,
}

/// Every configuration and Biorouter environment key the workspace's non-test code reads,
/// whether written as a literal or passed by its constant.
fn keys_the_code_reads() -> KeysRead {
    let source = &*WORKSPACE_SOURCE;
    let mut keys = BTreeMap::new();
    let mut unresolved = BTreeSet::new();
    for (shown, code) in &source.files {
        let mut found = |key: &str| {
            keys.entry(key.to_string()).or_insert_with(|| shown.clone());
        };
        let mut resolve =
            |name: &str, own_namespace_only: bool, found: &mut dyn FnMut(&str)| match source
                .constants
                .get(name)
            {
                Some(values) => {
                    for value in values {
                        if !own_namespace_only || OWN_NAMESPACE.is_match(value) {
                            found(value);
                        }
                    }
                }
                None => {
                    unresolved.insert(format!("{name} (in {shown})"));
                }
            };
        for capture in PARAM.captures_iter(code) {
            match (capture.get(1), capture.get(2)) {
                (Some(literal), _) => found(literal.as_str()),
                (None, Some(constant)) => resolve(constant.as_str(), false, &mut found),
                _ => {}
            }
        }
        for capture in ENV.captures_iter(code) {
            match (capture.get(1), capture.get(2)) {
                (Some(literal), _) if OWN_NAMESPACE.is_match(literal.as_str()) => {
                    found(literal.as_str())
                }
                (None, Some(constant)) => resolve(constant.as_str(), true, &mut found),
                _ => {}
            }
        }
        for capture in CONST.captures_iter(code) {
            found(&capture[1]);
        }
        for capture in MACRO.captures_iter(code) {
            found(&capture[1]);
        }
    }
    KeysRead { keys, unresolved }
}

#[test]
fn every_config_key_the_code_reads_is_registered() {
    let registered = registry().config_keys();
    let KeysRead {
        keys: read,
        unresolved,
    } = keys_the_code_reads();
    assert!(
        unresolved.is_empty(),
        "constants passed as a configuration or environment key that no string constant \
         defines, so the census cannot tell which key they name:\n{}",
        unresolved.into_iter().collect::<Vec<_>>().join("\n")
    );
    let missing: Vec<String> = read
        .iter()
        .filter(|(key, _)| !registered.contains(key.as_str()) && unregistered_reason(key).is_none())
        .map(|(key, file)| format!("{key} (read in {file})"))
        .collect();
    assert!(
        missing.is_empty(),
        "keys the code reads that are neither in settings/registry.json nor in \
         UNREGISTERED_CONFIG_KEYS with a reason:\n{}",
        missing.join("\n")
    );

    // A key is registered or left out, never both.
    let both: Vec<&str> = registered
        .iter()
        .copied()
        .filter(|key| unregistered_reason(key).is_some())
        .collect();
    assert!(both.is_empty(), "registered and also left out: {both:?}");

    // Every row of the left-out list still names something the code reads.
    let stale: Vec<&str> = UNREGISTERED_CONFIG_KEYS
        .iter()
        .map(|(pattern, _)| *pattern)
        .filter(|pattern| {
            !read.keys().any(|key| match pattern.strip_suffix('*') {
                Some(prefix) => key.starts_with(prefix),
                None => key == pattern,
            })
        })
        .collect();
    assert!(
        stale.is_empty(),
        "UNREGISTERED_CONFIG_KEYS rows nothing reads: {stale:?}"
    );
}

/// The keys the reviewer of S1 named as invisible to the first census: each is read only
/// through a constant whose value has none of the namespace prefixes.
#[test]
fn the_scan_sees_keys_passed_by_their_constants() {
    let read = keys_the_code_reads().keys;
    for key in [
        "CREW_TASK_MODEL",
        "slash_commands",
        "computer_use_capabilities_version",
        "dictation_dictionary_activation_version",
        "extension_rename_survivors",
    ] {
        assert!(read.contains_key(key), "the scan did not see {key}");
    }
}

#[test]
fn the_scan_skips_test_items() {
    let source = "fn a() { get_param(\"KEPT\"); }\n#[cfg(test)]\nmod tests { fn b() { get_param(\"DROPPED\"); let s = \"}\"; } }\nfn c() {}";
    let kept = without_test_items(source);
    assert!(kept.contains("KEPT"));
    assert!(!kept.contains("DROPPED"));
    assert!(kept.contains("fn c()"));
    let turbofish = r#"config.get_param::<Vec<SuccessCheck>>("BIOROUTER_DONE_GATE_CHECKS")"#;
    assert_eq!(
        PARAM
            .captures(turbofish)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str()),
        Some("BIOROUTER_DONE_GATE_CHECKS")
    );
    let by_constant = "Config::global().get_param::<Value>(setup::CREW_TASK_MODEL)";
    assert_eq!(
        PARAM
            .captures(by_constant)
            .and_then(|c| c.get(2))
            .map(|m| m.as_str()),
        Some("CREW_TASK_MODEL")
    );
}

/// Each shape that left test code behind in the first census's brace counting, which knew
/// strings but not char literals, raw strings, comments or `cfg(all(test, …))`.
#[test]
fn the_scan_reads_rust_as_the_compiler_does() {
    let cases: &[(&str, &str)] = &[
        (
            "char literal braces",
            "#[cfg(test)]\nmod tests { fn f() { let c = '{'; get_param(\"DROPPED\"); } }\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "raw string braces",
            "#[cfg(test)]\nmod tests { const S: &str = r#\"}\"#; fn f() { get_param(\"DROPPED\"); } }\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "comment braces",
            "#[cfg(test)]\nmod tests {\n    // a stray } in a comment\n    /* and { /* nested } */ */\n    fn f() { get_param(\"DROPPED\"); }\n}\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "lifetimes",
            "#[cfg(test)]\nmod tests { fn f<'a>(x: &'a str) -> &'a str { get_param(\"DROPPED\"); x } }\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "an escaped quote char",
            "#[cfg(test)]\nmod tests { fn f() { let q = '\\''; let b = '\\\\'; get_param(\"DROPPED\"); } }\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "cfg(all(test, ..))",
            "#[cfg(all(test, unix))]\nmod tests { fn f() { get_param(\"DROPPED\"); } }\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "a test-only statement",
            "fn f() {\n    #[cfg(test)]\n    let x = Foo { a: get_param(\"DROPPED\") }.b();\n    get_param(\"KEPT\");\n}",
        ),
        (
            "a test-only field",
            "struct S {\n    #[cfg(test)]\n    dropped: Vec<String>,\n    kept: u8\n}\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "an inner attribute",
            "fn after() { get_param(\"KEPT\"); }\nmod inner {\n    #![cfg(test)]\n    fn f() { get_param(\"DROPPED\"); }\n}\nfn later() {}",
        ),
        (
            "a test-only if",
            "fn f() {\n    #[cfg(test)]\n    if active() {\n        get_param(\"DROPPED\");\n    } else {\n        get_param(\"DROPPED\");\n    }\n    get_param(\"KEPT\");\n}",
        ),
        (
            "a test-only macro item",
            "#[cfg(test)]\ntokio::task_local! {\n    static DROPPED: u8;\n}\nfn after() { get_param(\"KEPT\"); }",
        ),
        (
            "a key in a comment",
            "// get_param(\"DROPPED\")\n/* get_param(\"DROPPED\") */\nfn after() { get_param(\"KEPT\"); }",
        ),
    ];
    for (name, source) in cases {
        let kept = without_test_items(source);
        assert!(
            kept.contains("KEPT"),
            "{name}: dropped code it should keep:\n{kept}"
        );
        assert!(!kept.contains("DROPPED"), "{name}: kept test code:\n{kept}");
    }

    for kept_cfg in ["#[cfg(not(test))]", "#[cfg(any(test, feature = \"x\"))]"] {
        let source = format!("{kept_cfg}\nfn f() {{ get_param(\"KEPT\"); }}");
        assert!(
            without_test_items(&source).contains("KEPT"),
            "{kept_cfg} is not test-only"
        );
    }

    let (_, modules) = without_test_code(
        "#[cfg(test)]\nmod golden_tiers;\n#[cfg(test)]\nmod tests { }\nmod kept;",
    );
    assert_eq!(modules, vec!["golden_tiers".to_string()]);
}

/// Across the workspace, what the scan keeps holds no test function: a test left behind is test
/// code whose keys the census would count. The first census left test code in about thirty
/// files.
#[test]
fn the_scan_leaves_no_test_function_behind() {
    let test_attribute = Regex::new(r"#\s*\[\s*(?:tokio\s*::\s*)?test\b").expect("test pattern");
    let leaks: Vec<&str> = WORKSPACE_SOURCE
        .files
        .iter()
        .filter(|(_, code)| test_attribute.is_match(code))
        .map(|(shown, _)| shown.as_str())
        .collect();
    assert!(
        leaks.is_empty(),
        "files whose test code the scan kept: {leaks:#?}"
    );
}

// ---------------------------------------------------------------------------- census 3

/// Writing a capability or destination key is a person's act at the HTTP door, so no entry
/// the agent could set reads one: such an entry is the person's or refused.
#[test]
fn capability_and_destination_keys_are_never_written_by_settings() {
    let mut offenders = Vec::new();
    for entry in &registry().settings {
        let Some(key) = entry.store.config_key() else {
            continue;
        };
        let capability = crate::privacy::is_capability_key(key);
        let destination = crate::providers::destination_keys::is_destination_key(key);
        if !(capability || destination) {
            continue;
        }
        let tier = entry.static_tier(&Value::Null, &Value::Null);
        if !matches!(tier, Tier::Person | Tier::Refused | Tier::Delegated) {
            offenders.push(format!("{} reads {key} and is {tier:?}", entry.id));
        }
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

// ---------------------------------------------------------------------------- census 6

/// O-3: built-in capability defaults are direct both ways although some are class P, $ or X.
const DIRECT_BY_OWNER_DECISION: &[&str] = &[
    "capabilities.developer",
    "capabilities.computercontroller",
    "capabilities.browser",
    "capabilities.code_execution",
    "capabilities.extensionmanager",
    "capabilities.agent_drafter",
    "capabilities.workspace",
    "capabilities.crew",
    "capabilities.decisions",
    "capabilities.chatrecall",
];

#[test]
fn p_dollar_x_d_entries_are_never_plainly_direct() {
    let mut offenders = Vec::new();
    for entry in &registry().settings {
        if !entry.class.is_sensitive() {
            continue;
        }
        if entry.rule == Rule::Direct && !DIRECT_BY_OWNER_DECISION.contains(&entry.id.as_str()) {
            offenders.push(format!(
                "{} is class {} with rule direct",
                entry.id,
                entry.class.letter()
            ));
        }
        if entry.class == Class::Destructive && entry.is_settable() {
            offenders.push(format!("{} is destructive and settable", entry.id));
        }
    }
    // The allowlist holds only what it must.
    for id in DIRECT_BY_OWNER_DECISION {
        let entry = registry().entry(id).expect("an O-3 entry exists");
        assert!(
            entry.class.is_sensitive(),
            "{id} no longer needs the O-3 allowlist"
        );
        assert_eq!(entry.area, Area::Capabilities);
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

// ---------------------------------------------------------------------------- census 7

/// Keyboard keys whose configuration name ends in `_KEY`; not credentials.
const KEYBOARD_KEYS: &[&str] = &["BIOROUTER_CLI_NEWLINE_KEY", "BIOROUTER_CLI_DICTATION_KEY"];

fn names_a_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if KEYBOARD_KEYS.contains(&upper.as_str()) {
        return false;
    }
    // A count of tokens is not a token: `MAX_TOKENS`, `PROTECT_TOKENS`, `BYTES_PER_TOKEN`.
    let upper = upper
        .replace("_TOKENS", "_COUNT")
        .replace("_PER_TOKEN", "_PER_UNIT");
    upper.ends_with("_KEY")
        || upper.ends_with("KEY")
        || upper.contains("_TOKEN")
        || upper.ends_with("TOKEN")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
        || upper.contains("API_KEY")
}

#[test]
fn no_descriptor_names_a_secret() {
    let mut offenders = Vec::new();
    for entry in &registry().settings {
        let names: Vec<&str> = match &entry.store {
            Store::Config { key } | Store::Env { key } | Store::ExtensionDefault { key } => {
                vec![key]
            }
            Store::Record { field, key, .. } => {
                let mut names = vec![field.as_str()];
                names.extend(key.as_deref());
                names
            }
            Store::AppWindow { key, field, .. } => {
                let mut names = vec![key.as_str()];
                names.extend(field.as_deref());
                names
            }
            Store::Main { field, .. } => vec![field],
            Store::Chat { field } => vec![field],
            Store::Permission { .. } | Store::Pointer { .. } | Store::Action => vec![],
        };
        if !names.iter().any(|name| names_a_secret(name)) {
            continue;
        }
        // Only a person's entry with no value the model could read may name one.
        let allowed = entry.rule == Rule::Person
            && entry.value_type.is_none()
            && entry.default.is_none()
            && entry.sensitive_value;
        if !allowed {
            offenders.push(entry.id.clone());
        }
    }
    assert!(
        offenders.is_empty(),
        "entries naming a secret: {offenders:?}"
    );
    // The check sees the shapes it exists for.
    assert!(names_a_secret("OPENAI_API_KEY"));
    assert!(names_a_secret("LLAMACPP_HF_TOKEN"));
    assert!(names_a_secret("externalBiorouterd.secret"));
    assert!(!names_a_secret("BIOROUTER_CLI_NEWLINE_KEY"));
    assert!(!names_a_secret("BIOROUTER_AUTO_COMPACT_MAX_TOKENS"));
    assert!(!names_a_secret("BIOROUTER_COMPACT_BYTES_PER_TOKEN"));
    assert!(names_a_secret("GITHUB_TOKEN"));
}

// ---------------------------------------------------------------------------- census 8

#[test]
fn no_registry_id_appears_in_a_builtin_skill() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/builtin_skills");
    let mut files = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir)
            .expect("builtin_skills is readable")
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    walk(&root, &mut files);
    assert!(
        !files.is_empty(),
        "no built-in skills found under {}",
        root.display()
    );
    let ids: Vec<&str> = registry().settings.iter().map(|e| e.id.as_str()).collect();
    let mut offenders = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for id in &ids {
            if text.contains(id) {
                offenders.push(format!("{} names {id}", file.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "a built-in skill names a registry id; ids are read through settings__read, never \
         copied: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------- shapes

/// A percent is shown as Settings shows it and stored as the owner stores it.
#[test]
fn a_percent_round_trips_between_shown_and_stored() {
    let entry = registry()
        .entry("contexts.auto_compaction")
        .expect("default auto-compaction");
    assert!(matches!(entry.value_type, Some(ValueType::Percent { .. })));
    let stored = super::effective::stored(entry, serde_json::json!(80));
    assert_eq!(stored, serde_json::json!(0.8));
    assert_eq!(
        super::effective::shown(entry, stored),
        serde_json::json!(80)
    );
}

// ------------------------------------------------------- sensitive values and value shapes

/// A path or a command names the person's machine, so the model reads "set" or "not set" and
/// never the value (DESIGN, the `sensitive_value` row of the entry table). S1's review found
/// `safety.search_paths` without the flag.
#[test]
fn every_path_or_command_list_hides_its_value() {
    let shown: Vec<&str> = registry()
        .settings
        .iter()
        .filter(|entry| {
            matches!(
                entry.value_type,
                Some(ValueType::List {
                    item: ListItem::Path | ListItem::Command,
                    ..
                })
            ) && !entry.sensitive_value
        })
        .map(|entry| entry.id.as_str())
        .collect();
    assert!(
        shown.is_empty(),
        "lists of paths or commands the model would read back: {shown:?}"
    );
}

/// String-like values accept only their validated shape, so a private chat cannot park prose in
/// a setting for a public chat to read (DESIGN, Privacy). Every value the model reads back
/// refuses a sentence and a second line; a value it cannot read back is `sensitive_value`. S1's
/// review found the microphone accepting any 200 characters, and list items were never checked
/// against their kind.
#[test]
fn no_setting_the_model_reads_back_holds_prose() {
    let prose = [
        serde_json::json!("the result in bed four came back positive"),
        serde_json::json!("first\nsecond"),
    ];
    let mut open = Vec::new();
    for entry in &registry().settings {
        let Some(value_type) = &entry.value_type else {
            continue;
        };
        if entry.sensitive_value {
            continue;
        }
        for sample in &prose {
            let candidate = match value_type {
                ValueType::List { .. } => serde_json::json!([sample]),
                _ => sample.clone(),
            };
            if value_type.accepts(&candidate) {
                open.push(format!("{} accepts {candidate}", entry.id));
            }
        }
    }
    assert!(
        open.is_empty(),
        "settings that hold prose:\n{}",
        open.join("\n")
    );

    // The shapes still take what a person stores.
    let microphone = registry()
        .entry("dictation.microphone")
        .and_then(|entry| entry.value_type.as_ref())
        .expect("the microphone entry");
    for device in [
        "default",
        "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0",
        "nUkVv8u3OHAs1VZQf2bT+Qp9Xh0=",
    ] {
        assert!(microphone.accepts(&serde_json::json!(device)), "{device}");
    }
    let files = registry()
        .entry("advanced.context_file_names")
        .and_then(|entry| entry.value_type.as_ref())
        .expect("the context file names entry");
    assert!(files.accepts(&serde_json::json!([
        ".biorouterhints",
        "AGENTS.md",
        "CLAUDE.md"
    ])));
    assert!(!files.accepts(&serde_json::json!(["docs/AGENTS.md"])));
    assert!(!files.accepts(&serde_json::json!([".."])));
}
