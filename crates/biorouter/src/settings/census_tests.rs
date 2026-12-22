//! Censuses 1, 2, 3, 6, 7 and 8: the registry is complete, it covers every key the code
//! reads (directly or through a helper that forwards its key), it never offers a capability
//! or destination key, sensitive entries are never plainly direct, no entry names a secret,
//! and no built-in skill names a registry id. Beside them, every lock kind sits exactly on
//! the entries whose door its policy narrows, and every loosening names the unattended work it
//! reaches. Census 5 is `golden_tiers_tests.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use super::registry::{
    registry, Area, Class, Effect, Entry, ListItem, Lock, Reach, Registry, Rule, Scope, Store,
    Surface, Tier, ValueType,
};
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
/// A whole string literal in one of Biorouter's own namespaces, counted wherever it appears: as
/// a constant's value, an argument to a helper the scan cannot follow
/// (`ModelConfig::new_with_context_env(model, Some("BIOROUTER_PLANNER_CONTEXT_LIMIT"))`), or an
/// element of a list a loop reads. A literal ending in `_` names a prefix (`"BIOROUTER_"`,
/// `"BIOROUTER_SERVER__"`), not a key, and is not counted.
static NAMESPACED_LITERAL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#""((?:BIOROUTER_|LLAMACPP_|OLLAMA_|SMART_APPROVE_|SECURITY_|PERMISSION_)[A-Z0-9_]*[A-Z0-9])""#,
    )
    .expect("namespaced literal pattern")
});
/// A key read whose key is a variable, `get_param::<usize>(key)` or `set_param(&key, …)`: inside
/// a function or closure whose parameter it is, that function forwards its argument as a key.
static PARAM_BY_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"\b(?:get_param|get_persisted_param|set_param)\s*(?:::\s*<[^"(]*>)?\s*\(\s*&?\s*([a-z_][a-z0-9_]*)\s*(?:\.\s*as_(?:str|ref)\s*\(\s*\)\s*)?[,)]"#,
    )
    .expect("param by name pattern")
});
/// An environment read whose name is a variable, `env::var(name)`.
static ENV_BY_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"\benv::var(?:_os)?\s*\(\s*&?\s*([a-z_][a-z0-9_]*)\s*(?:\.\s*as_(?:str|ref)\s*\(\s*\)\s*)?\)"#,
    )
    .expect("env by name pattern")
});
/// A function item: `fn name`, with any `pub`, `pub(crate)`, `const`, `async`, `unsafe` or
/// `extern "C"` before it.
static FN_ITEM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?:\b(pub)\b\s*(?:\([^)]*\)\s*)?)?(?:(?:const|async|unsafe|extern(?:\s*"[^"]*")?)\s+)*\bfn\s+([a-z_][a-z0-9_]*)\b"#,
    )
    .expect("fn item pattern")
});
/// A closure bound to a name: `let read = |key: &str| …`, `let flag = move |k| …`, with any
/// type written after the name.
static CLOSURE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\blet\s+(?:mut\s+)?([a-z_][a-z0-9_]*)\s*(?::[^=;]*)?=\s*(?:move\s+)?\|")
        .expect("closure pattern")
});
/// A call by name, as a method (`.name(`) or not, with any turbofish.
static CALL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(\.\s*)?\b([a-z_][a-z0-9_]*)\s*(?:::\s*<[^"(;{}]*>\s*)?\("#)
        .expect("call pattern")
});
/// An argument that names a constant, `WORKER_MODEL_KEY` or `setup::CREW_TASK_MODEL`.
static CONSTANT_ARGUMENT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(?:(?:crate|self|super|[a-z_][a-z0-9_]*)\s*::\s*)*([A-Z][A-Z0-9_]*)$")
        .expect("constant argument pattern")
});
/// An argument that is a key written as a literal.
static LITERAL_ARGUMENT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"^"([A-Za-z0-9_\.]+)"$"#).expect("literal argument pattern"));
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
/// it declares test-only (`#[cfg(test)] mod golden_tiers_tests;`), whose files are test code too.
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

/// The workspace's non-test source, each file with its test code removed, every string constant
/// the code defines, and every helper that passes one of its arguments on as a key.
struct WorkspaceSource {
    /// `(path shown, code)` for every file that is not test code.
    files: Vec<(String, String)>,
    /// How the lexer reads each file's code, by the file's index.
    kinds: Vec<Vec<Lexeme>>,
    /// Constant name to every value a constant of that name holds somewhere.
    constants: BTreeMap<String, BTreeSet<String>>,
    /// The functions and closures whose callers' arguments are keys.
    forwarders: Vec<Forwarder>,
}

impl WorkspaceSource {
    fn new(files: Vec<(String, String)>) -> Self {
        let mut constants: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (_, code) in &files {
            for capture in STRING_CONST.captures_iter(code) {
                constants
                    .entry(capture[1].to_string())
                    .or_default()
                    .insert(capture[2].to_string());
            }
        }
        let kinds: Vec<Vec<Lexeme>> = files.iter().map(|(_, code)| lex(code)).collect();
        let forwarders = find_forwarders(&files, &kinds);
        WorkspaceSource {
            files,
            kinds,
            constants,
            forwarders,
        }
    }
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
    for (path, code) in stripped {
        if test_files.contains(&path) || test_dirs.iter().any(|dir| path.starts_with(dir)) {
            continue;
        }
        let shown = path
            .strip_prefix(&crates)
            .unwrap_or(&path)
            .display()
            .to_string();
        files.push((shown, code));
    }
    WorkspaceSource::new(files)
});

// ------------------------------------------------- census 2: keys read through a helper

/// A function or closure that passes one of its arguments on as a configuration or environment
/// key, directly (`fn config_usize(key: &str, …) { get_param::<usize>(key) }`) or through
/// another forwarder. The scan reads its callers' arguments as keys, so a setting read through
/// a helper is seen as one read in place. S1's review found `context_budget.rs` and
/// `workspace_summary.rs` reading ten keys that way, and `BIOROUTER_DECISION_PROVIDER` read
/// only through a closure, none of them registered or listed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Forwarder {
    name: String,
    /// The file a private function or a closure is defined in, whose calls alone can reach it;
    /// `None` for a `pub` function or a method, which other files call.
    file: Option<usize>,
    /// It takes `self`, so it is called as `.name(…)`.
    method: bool,
    /// Its parameters, `self` not counted. A call with another count is something else.
    arity: usize,
    /// Which argument is the key.
    key_at: usize,
    /// The key goes to `env::var`, so only Biorouter's own namespaces count.
    env: bool,
}

/// A function or a closure bound to a name: its parameters (`self` not counted) and its body.
struct Callable {
    name: String,
    file: usize,
    public: bool,
    method: bool,
    params: Vec<String>,
    body: std::ops::Range<usize>,
}

/// The index of the bracket that closes the one at `open`, counting only code.
fn closing(code: &str, kinds: &[Lexeme], open: usize) -> usize {
    let bytes = code.as_bytes();
    let mut depth = 0usize;
    for i in open..bytes.len() {
        if kinds[i] != Lexeme::Code {
            continue;
        }
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    bytes.len()
}

/// The pieces of `code[start..end]` split at top-level commas, a trailing comma ignored. With
/// `angles`, `<…>` nests as well (a parameter's `HashMap<K, V>`), `->` and `=>` aside.
fn split_top_level<'c>(
    code: &'c str,
    kinds: &[Lexeme],
    start: usize,
    end: usize,
    angles: bool,
) -> Vec<&'c str> {
    let bytes = code.as_bytes();
    let mut pieces = Vec::new();
    let mut depth = 0i64;
    let mut piece_start = start;
    for i in start..end.min(bytes.len()) {
        if kinds[i] != Lexeme::Code {
            continue;
        }
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'<' if angles => depth += 1,
            b'>' if angles && !matches!(bytes.get(i.wrapping_sub(1)), Some(b'-' | b'=')) => {
                depth -= 1
            }
            b',' if depth == 0 => {
                pieces.push(code.get(piece_start..i).unwrap_or_default());
                piece_start = i + 1;
            }
            _ => {}
        }
    }
    let last = code.get(piece_start..end).unwrap_or_default();
    if !last.trim().is_empty() {
        pieces.push(last);
    }
    pieces
}

/// A parameter's name; `None` for `self` in any form, and "" for a pattern that is not one name.
fn parameter_name(param: &str) -> Option<String> {
    let head = param.split(':').next().unwrap_or_default().trim();
    let mut bare = head.trim_start_matches('&').trim_start();
    if let Some(lifetime) = bare.strip_prefix('\'') {
        bare = lifetime
            .trim_start_matches(|character: char| character.is_alphanumeric() || character == '_')
            .trim_start();
    }
    for prefix in ["mut ", "ref "] {
        bare = bare.strip_prefix(prefix).unwrap_or(bare).trim_start();
    }
    if bare == "self" {
        return None;
    }
    let one_name = bare
        .bytes()
        .next()
        .is_some_and(|byte| !byte.is_ascii_digit())
        && bare
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    Some(if one_name {
        bare.to_string()
    } else {
        String::new()
    })
}

/// Where a function's body opens: the first `{` at depth 0, or `None` for a declaration that
/// ends at `;` (`fn get(&self, key: &str) -> u8;` in a trait).
fn body_start(code: &str, kinds: &[Lexeme], from: usize) -> Option<usize> {
    let bytes = code.as_bytes();
    let mut depth = 0i64;
    for i in from..bytes.len() {
        if kinds[i] != Lexeme::Code {
            continue;
        }
        match bytes[i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'{' if depth == 0 => return Some(i),
            b';' | b'}' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Where an expression that starts at `from` ends: a `;` or `,` at its depth, or the bracket
/// that closes the one around it.
fn expression_end(code: &str, kinds: &[Lexeme], from: usize) -> usize {
    let bytes = code.as_bytes();
    let mut depth = 0i64;
    for i in from..bytes.len() {
        if kinds[i] != Lexeme::Code {
            continue;
        }
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    return i;
                }
            }
            b';' | b',' if depth == 0 => return i,
            _ => {}
        }
    }
    bytes.len()
}

/// Every function and named closure in one file.
fn callables_in(file: usize, code: &str, kinds: &[Lexeme]) -> Vec<Callable> {
    let bytes = code.as_bytes();
    let skip_space = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    };
    let mut callables = Vec::new();
    for capture in FN_ITEM.captures_iter(code) {
        let Some(name) = capture.get(2) else {
            continue;
        };
        if kinds[name.start()] != Lexeme::Code {
            continue;
        }
        let mut i = skip_space(name.end());
        if bytes.get(i) == Some(&b'<') {
            let mut depth = 0i64;
            while i < bytes.len() {
                match bytes[i] {
                    b'<' => depth += 1,
                    b'>' if bytes[i - 1] != b'-' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            i = skip_space(i);
        }
        if bytes.get(i) != Some(&b'(') {
            continue;
        }
        let close = closing(code, kinds, i);
        let mut method = false;
        let mut params = Vec::new();
        for piece in split_top_level(code, kinds, i + 1, close, true) {
            match parameter_name(piece) {
                Some(param) => params.push(param),
                None => method = true,
            }
        }
        let Some(open) = body_start(code, kinds, close + 1) else {
            continue;
        };
        callables.push(Callable {
            name: name.as_str().to_string(),
            file,
            public: capture.get(1).is_some(),
            method,
            params,
            body: open..closing(code, kinds, open),
        });
    }
    for capture in CLOSURE.captures_iter(code) {
        let Some(whole) = capture.get(0) else {
            continue;
        };
        if kinds[whole.start()] != Lexeme::Code {
            continue;
        }
        let open_bar = whole.end() - 1;
        let Some(close_bar) =
            (open_bar + 1..bytes.len()).find(|&i| kinds[i] == Lexeme::Code && bytes[i] == b'|')
        else {
            continue;
        };
        let params: Vec<String> = split_top_level(code, kinds, open_bar + 1, close_bar, true)
            .into_iter()
            .filter_map(parameter_name)
            .collect();
        let mut start = first_code(code, kinds, close_bar + 1);
        if code.get(start..).is_some_and(|rest| rest.starts_with("->")) {
            match (start..bytes.len()).find(|&i| kinds[i] == Lexeme::Code && bytes[i] == b'{') {
                Some(open) => start = open,
                None => continue,
            }
        }
        let body = if bytes.get(start) == Some(&b'{') {
            start..closing(code, kinds, start)
        } else {
            start..expression_end(code, kinds, start)
        };
        callables.push(Callable {
            name: capture[1].to_string(),
            file,
            public: false,
            method: false,
            params,
            body,
        });
    }
    callables
}

/// The reads in one file whose key is a variable: where, the variable, and whether it is an
/// environment read.
fn reads_by_name(code: &str, kinds: &[Lexeme]) -> Vec<(usize, String, bool)> {
    let mut reads = Vec::new();
    for (pattern, env) in [(&*PARAM_BY_NAME, false), (&*ENV_BY_NAME, true)] {
        for capture in pattern.captures_iter(code) {
            let (Some(whole), Some(variable)) = (capture.get(0), capture.get(1)) else {
                continue;
            };
            if kinds[whole.start()] == Lexeme::Code {
                reads.push((variable.start(), variable.as_str().to_string(), env));
            }
        }
    }
    reads
}

/// The calls in one file that reach a forwarder: where, which forwarder, and the arguments.
fn forwarder_calls<'c, 'f>(
    code: &'c str,
    kinds: &[Lexeme],
    file: usize,
    forwarders: &'f [Forwarder],
) -> Vec<(usize, &'f Forwarder, Vec<&'c str>)> {
    let mut calls = Vec::new();
    if forwarders.is_empty() {
        return calls;
    }
    for capture in CALL.captures_iter(code) {
        let (Some(whole), Some(name)) = (capture.get(0), capture.get(2)) else {
            continue;
        };
        if kinds[name.start()] != Lexeme::Code {
            continue;
        }
        // `fn name(` defines it rather than calling it.
        let before = code.get(..name.start()).unwrap_or_default().trim_end();
        if before.ends_with("fn")
            && !before
                .get(..before.len() - 2)
                .and_then(|rest| rest.bytes().last())
                .is_some_and(is_ident_byte)
        {
            continue;
        }
        let method = capture.get(1).is_some();
        let reached: Vec<&Forwarder> = forwarders
            .iter()
            .filter(|forwarder| {
                forwarder.name == name.as_str()
                    && forwarder.method == method
                    && forwarder.file.is_none_or(|own| own == file)
            })
            .collect();
        if reached.is_empty() {
            continue;
        }
        let open = whole.end() - 1;
        let args = split_top_level(code, kinds, open + 1, closing(code, kinds, open), false);
        for forwarder in reached {
            if forwarder.arity == args.len() {
                calls.push((name.start(), forwarder, args.clone()));
            }
        }
    }
    calls
}

/// Every forwarder in the workspace: those that read a parameter as a key, then those that pass
/// a parameter to a forwarder, until no more are found.
fn find_forwarders(files: &[(String, String)], kinds: &[Vec<Lexeme>]) -> Vec<Forwarder> {
    let callables: Vec<Vec<Callable>> = files
        .iter()
        .enumerate()
        .map(|(file, (_, code))| callables_in(file, code, &kinds[file]))
        .collect();
    let forwarder = |callable: &Callable, key_at: usize, env: bool| Forwarder {
        name: callable.name.clone(),
        file: (!callable.public && !callable.method).then_some(callable.file),
        method: callable.method,
        arity: callable.params.len(),
        key_at,
        env,
    };
    // A parameter named at `at` inside a callable's body makes it a forwarder.
    let forwarders_at = |file: usize, at: usize, variable: &str, env: bool| -> Vec<Forwarder> {
        callables[file]
            .iter()
            .filter(|callable| callable.body.contains(&at))
            .filter_map(|callable| {
                let key_at = callable.params.iter().position(|param| param == variable)?;
                Some(forwarder(callable, key_at, env))
            })
            .collect()
    };
    let mut found: Vec<Forwarder> = Vec::new();
    for (file, (_, code)) in files.iter().enumerate() {
        for (at, variable, env) in reads_by_name(code, &kinds[file]) {
            for candidate in forwarders_at(file, at, &variable, env) {
                if !found.contains(&candidate) {
                    found.push(candidate);
                }
            }
        }
    }
    loop {
        let mut more = Vec::new();
        for (file, (_, code)) in files.iter().enumerate() {
            for (at, callee, args) in forwarder_calls(code, &kinds[file], file, &found) {
                let Some(argument) = args.get(callee.key_at) else {
                    continue;
                };
                let variable = argument.trim().trim_start_matches('&').trim();
                for candidate in forwarders_at(file, at, variable, callee.env) {
                    if !found.contains(&candidate) && !more.contains(&candidate) {
                        more.push(candidate);
                    }
                }
            }
        }
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

/// What the scan of the workspace found: every key read, with the first file that reads it,
/// and every constant passed as a key that no string constant defines.
struct KeysRead {
    keys: BTreeMap<String, String>,
    unresolved: BTreeSet<String>,
}

/// Every configuration and Biorouter environment key the workspace's non-test code reads,
/// written as a literal or passed by its constant, directly or through a helper, and every
/// literal in Biorouter's own namespaces.
fn keys_the_code_reads() -> &'static KeysRead {
    static KEYS: OnceLock<KeysRead> = OnceLock::new();
    KEYS.get_or_init(|| keys_read_in(&WORKSPACE_SOURCE))
}

fn keys_read_in(source: &WorkspaceSource) -> KeysRead {
    let mut keys = BTreeMap::new();
    let mut unresolved = BTreeSet::new();
    for (file, (shown, code)) in source.files.iter().enumerate() {
        let kinds = &source.kinds[file];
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
        for (_, forwarder, args) in forwarder_calls(code, kinds, file, &source.forwarders) {
            let Some(argument) = args.get(forwarder.key_at) else {
                continue;
            };
            let argument = argument.trim().trim_start_matches('&').trim();
            if let Some(literal) = LITERAL_ARGUMENT.captures(argument) {
                if !forwarder.env || OWN_NAMESPACE.is_match(&literal[1]) {
                    found(&literal[1]);
                }
            } else if let Some(constant) = CONSTANT_ARGUMENT.captures(argument) {
                resolve(&constant[1], forwarder.env, &mut found);
            }
        }
        for capture in NAMESPACED_LITERAL.captures_iter(code) {
            let Some(quote) = capture.get(0).map(|whole| whole.start()) else {
                continue;
            };
            let opens_a_literal = kinds[quote] == Lexeme::Literal
                && (quote == 0 || kinds[quote - 1] != Lexeme::Literal);
            if opens_a_literal {
                found(&capture[1]);
            }
        }
        for capture in MACRO.captures_iter(code) {
            found(&capture[1]);
        }
    }
    KeysRead { keys, unresolved }
}

#[test]
fn only_the_workspace_shares_its_key_scan() {
    let first = keys_the_code_reads();
    let other = std::thread::spawn(keys_the_code_reads)
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
    assert!(std::ptr::eq(&first.keys, &other.keys));
    assert!(std::ptr::eq(&first.unresolved, &other.unresolved));

    assert!(!first.keys.is_empty());
    assert!(keys_read_in(&WorkspaceSource::new(Vec::new()))
        .keys
        .is_empty());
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
        unresolved
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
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

/// S6 (DESIGN, "Environment-only tunables"): after it, the only registered settings read from
/// the environment alone are a terminal's own, which the terminal reads from the shell it was
/// started in. Every other tunable the code read with a bare environment read is a
/// `config.yaml` setting now, read from its variable first and then from the file. A new
/// environment-only tunable fails here until it moves too or is a terminal's own.
#[test]
fn only_a_terminals_own_settings_are_environment_only() {
    let environment_only: Vec<(&str, &str)> = registry()
        .settings
        .iter()
        .filter_map(|entry| match &entry.store {
            Store::Env { key } => Some((entry.id.as_str(), key.as_str())),
            _ => None,
        })
        .collect();
    let elsewhere: Vec<&str> = environment_only
        .iter()
        .filter(|(id, _)| registry().entry(id).map(|entry| entry.area) != Some(Area::Terminal))
        .map(|(id, _)| *id)
        .collect();
    assert!(
        elsewhere.is_empty(),
        "settings read only from the environment outside the terminal: {elsewhere:?}"
    );
    let read = &keys_the_code_reads().keys;
    for (id, key) in &environment_only {
        let file = read
            .get(*key)
            .unwrap_or_else(|| panic!("{id}: nothing reads {key}"));
        assert!(
            read_in_the_terminal(file),
            "{id}: {key} is read in {file}, outside the terminal"
        );
    }
}

/// Whether a scanned file belongs to the terminal's crate. A scanned path is written with the
/// platform's separator, so it is compared with forward slashes.
fn read_in_the_terminal(shown: &str) -> bool {
    shown.replace('\\', "/").starts_with("biorouter-cli/")
}

/// The terminal check failed on Windows, where a scanned path reads `biorouter-cli\src\...`.
#[test]
fn a_terminal_file_is_recognised_with_either_separator() {
    assert!(read_in_the_terminal("biorouter-cli/src/session/output.rs"));
    assert!(read_in_the_terminal(r"biorouter-cli\src\session\output.rs"));
    assert!(!read_in_the_terminal("biorouter/src/agents/reply_parts.rs"));
    assert!(!read_in_the_terminal(
        r"biorouter\src\agents\reply_parts.rs"
    ));
}

/// The keys the reviewer of S1 named as invisible to the first census: each is read only
/// through a constant whose value has none of the namespace prefixes.
#[test]
fn the_scan_sees_keys_passed_by_their_constants() {
    let read = &keys_the_code_reads().keys;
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

/// S1's second review: keys read through a helper that takes the key as a parameter were
/// invisible, so a setting added that way passed the census unregistered. Each is read only
/// through such a helper or closure, or named only as an argument the scan cannot follow.
#[test]
fn the_scan_sees_keys_read_through_helpers() {
    let read = &keys_the_code_reads().keys;
    for key in [
        // `context_budget.rs`'s private `config_usize`.
        "CONTEXT_INJECTION_BUDGET_TOKENS",
        "MAX_HINTS_FILE_TOKENS",
        "MAX_MOIM_TOKENS",
        "MAX_SKILL_BODY_TOKENS",
        // `workspace_summary.rs`'s `config_bool`, `config_usize` and `config_u64`.
        "CONTEXT_WORKSPACE_SUMMARY",
        "CONTEXT_WORKSPACE_SUMMARY_BUDGET_MS",
        "CONTEXT_WORKSPACE_SUMMARY_MAX_DEPTH",
        "CONTEXT_WORKSPACE_SUMMARY_MAX_ENTRIES",
        "CONTEXT_WORKSPACE_SUMMARY_MAX_TOKENS",
        "CONTEXT_WORKSPACE_SUMMARY_TTL_SECS",
        // A `read` closure in `decision/service.rs` and `commands/decide.rs`.
        "BIOROUTER_DECISION_PROVIDER",
        // The `flag` closure in `routes/apps.rs`.
        "brsdk_tracing",
        // A literal handed to `ModelConfig::new_with_context_env`.
        "BIOROUTER_PLANNER_CONTEXT_LIMIT",
    ] {
        assert!(read.contains_key(key), "the scan did not see {key}");
    }
    let forwarders = &WORKSPACE_SOURCE.forwarders;
    let file_of = |shown: &str| {
        WORKSPACE_SOURCE
            .files
            .iter()
            // A scanned path has the platform's separator, and the names below use `/`.
            .position(|(file, _)| file.replace('\\', "/").ends_with(shown))
            .expect("the file is scanned")
    };
    for (name, file) in [
        ("config_usize", "biorouter/src/context_budget.rs"),
        ("config_u64", "biorouter/src/agents/workspace_summary.rs"),
        ("read", "biorouter/src/decision/service.rs"),
    ] {
        assert!(
            forwarders
                .iter()
                .any(|forwarder| forwarder.name == name && forwarder.file == Some(file_of(file))),
            "{name} in {file} is not seen forwarding its key"
        );
    }
    // `Config::get(&self, key, is_secret)` forwards to `get_param`, and other files call it.
    assert!(forwarders.iter().any(|forwarder| forwarder.name == "get"
        && forwarder.method
        && forwarder.file.is_none()
        && forwarder.arity == 2
        && forwarder.key_at == 0));
}

/// Each shape a helper takes, and what is not a helper.
#[test]
fn the_scan_follows_keys_through_helpers() {
    let a = r#"
fn config_usize(key: &str, default: usize) -> usize {
    Config::global().get_param::<usize>(key).unwrap_or(default)
}
fn budget() -> usize { config_usize("HELPER_KEY", 4) }
fn wrapped(name: &str) -> usize { config_usize(name, 1) }
fn through() -> usize { wrapped("TRANSITIVE_KEY") }
const BY_CONSTANT: &str = "CONSTANT_KEY";
fn constant() -> usize { config_usize(BY_CONSTANT, 2) }
fn closures(config: &Config) {
    let read = |key: &str| config.get_param::<String>(key).ok();
    read("CLOSURE_KEY");
    let flag = move |k: &str, fallback: bool| -> bool {
        config.get_param::<bool>(k).unwrap_or(fallback)
    };
    flag("TYPED_CLOSURE_KEY", false);
}
struct Reader;
impl Reader {
    pub fn read_flag<'a>(&'a self, key: &str) -> bool {
        self.inner().get_param::<bool>(key).unwrap_or(false)
    }
}
fn env_helper(name: &str) -> bool { std::env::var(name).is_ok() }
fn envs() { env_helper("BIOROUTER_ENV_HELPER_KEY"); env_helper("HOME"); }
fn wrong_arity() { config_usize("ARITY_KEY"); }
fn not_a_key(key: &str) -> usize { key.len() }
fn plain() { not_a_key("NOT_A_KEY"); }
fn named() -> &'static str { "BIOROUTER_ONLY_NAMED" }
fn escaped() -> &'static str { "say \"BIOROUTER_ESCAPED\" twice" }
const PREFIXES: &[&str] = &["BIOROUTER_", "BIOROUTER_PRIVATE__"];
"#;
    let b = r#"
fn config_usize(key: &str, default: usize) -> usize { key.len() + default }
fn elsewhere(reader: &Reader) {
    config_usize("OTHER_FILE_KEY", 1);
    reader.read_flag("METHOD_KEY");
    budget("NOT_A_HELPER_KEY");
}
"#;
    let source = WorkspaceSource::new(vec![
        ("a.rs".to_string(), a.to_string()),
        ("b.rs".to_string(), b.to_string()),
    ]);
    let KeysRead { keys, unresolved } = keys_read_in(&source);
    assert!(unresolved.is_empty(), "{unresolved:?}");
    for key in [
        "HELPER_KEY",
        "TRANSITIVE_KEY",
        "CONSTANT_KEY",
        "CLOSURE_KEY",
        "TYPED_CLOSURE_KEY",
        "METHOD_KEY",
        "BIOROUTER_ENV_HELPER_KEY",
        "BIOROUTER_ONLY_NAMED",
    ] {
        assert!(keys.contains_key(key), "missed {key}: {keys:?}");
    }
    for key in [
        // The call does not match the helper's parameters.
        "ARITY_KEY",
        // The function reads its parameter, but not as a key.
        "NOT_A_KEY",
        // b.rs has its own private `config_usize`, which is no helper.
        "OTHER_FILE_KEY",
        // `budget` takes no key.
        "NOT_A_HELPER_KEY",
        // An environment helper counts only Biorouter's own names.
        "HOME",
        // Part of a longer literal.
        "BIOROUTER_ESCAPED",
        // Prefixes, not keys.
        "BIOROUTER_",
        "BIOROUTER_PRIVATE__",
    ] {
        assert!(!keys.contains_key(key), "counted {key}: {keys:?}");
    }
    let config_usize: Vec<&Forwarder> = source
        .forwarders
        .iter()
        .filter(|forwarder| forwarder.name == "config_usize")
        .collect();
    assert_eq!(config_usize.len(), 1, "{config_usize:?}");
    assert_eq!(
        config_usize[0].file,
        Some(0),
        "a private helper is its file's"
    );
    let read_flag = source
        .forwarders
        .iter()
        .find(|forwarder| forwarder.name == "read_flag")
        .expect("the method helper");
    assert!(read_flag.method && read_flag.file.is_none() && read_flag.arity == 1);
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
        "#[cfg(test)]\nmod golden_tiers_tests;\n#[cfg(test)]\nmod tests { }\nmod kept;",
    );
    assert_eq!(modules, vec!["golden_tiers_tests".to_string()]);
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

// ---------------------------------------------------------------------------- locks

/// Each lock kind sits on the entries whose door a policy narrows today, so a write that asks the
/// locks first meets them (DESIGN, "Asked before any write"). S1's second review found
/// `managed:dictation` and `host_managed` defined and attached to nothing, which read every
/// dictionary and history setting as unlocked under a managed dictation policy. The sets are
/// pinned: a door a policy starts narrowing adds its entry here and in `registry.json` together,
/// and a new lock kind does not compile until it has its arm.
#[test]
fn every_lock_kind_sits_where_its_policy_narrows_a_door() {
    let expected = |lock: Lock| -> BTreeSet<&'static str> {
        match lock {
            // `PermissionManager` refuses a change to a tool the managed policy names.
            Lock::ManagedPermissions => {
                BTreeSet::from(["approvals.tool_permission", "approvals.smart_permission"])
            }
            // The managed `dictation:` block. `dictionary` and `dictionary_agent_writes` deny
            // every `dictionary__` tool and refuse raising the dictionary's settings
            // (`routes/dictionary.rs`, `authority_of`); `history` refuses raising the history
            // switches (`routes/dictation_history.rs`, `authority_of`); `enabled` and `capture`
            // refuse turning on dictation into other apps (`main.ts`, `dictation:anywhere:set`).
            // The other dictation rows have no door that reads the policy.
            Lock::ManagedDictation => BTreeSet::from([
                "capabilities.dictionary",
                "dictation.anywhere",
                "dictation.history",
                "dictation.public_by_default",
                "dictionary.agent_terms",
                "dictionary.learn_from_chats",
            ]),
            // A browser-served daemon refuses a capability-key write from a page it did not admit
            // (SD-1, SD-18), so Switch models (the default), a decision model's install and the
            // provider reset are disabled or refused there; the provider list stays live.
            Lock::HostManaged => BTreeSet::from([
                "elsewhere.default_model",
                "elsewhere.decision_model",
                "elsewhere.reset_provider",
            ]),
            // The managed policy's `allow_project_hooks` wins over the person's switch
            // (`HooksManager::with_config_and_managed`), whichever way it points.
            Lock::ManagedHooks => BTreeSet::from(["safety.project_hooks"]),
        }
    };
    for lock in [
        Lock::ManagedPermissions,
        Lock::ManagedDictation,
        Lock::HostManaged,
        Lock::ManagedHooks,
    ] {
        let attached: BTreeSet<&str> = registry()
            .settings
            .iter()
            .filter(|entry| entry.locks.contains(&lock))
            .map(|entry| entry.id.as_str())
            .collect();
        assert!(!attached.is_empty(), "{lock:?} sits on no entry");
        assert_eq!(attached, expected(lock), "the entries {lock:?} sits on");
    }

    // What the pinned lists must agree with, read from the entries themselves.
    for entry in &registry().settings {
        assert_eq!(
            matches!(entry.store, Store::Permission { .. }),
            entry.locks.contains(&Lock::ManagedPermissions),
            "{}: a permission store and only a permission store carries managed:permissions",
            entry.id
        );
        if let Store::Record { record, .. } = &entry.store {
            if matches!(record.as_str(), "dictionary" | "dictation_history") {
                assert!(
                    entry.locks.contains(&Lock::ManagedDictation),
                    "{}: the managed dictation block narrows its record",
                    entry.id
                );
            }
        }
        if entry.locks.contains(&Lock::HostManaged) {
            assert!(
                entry.surfaces.contains(&Surface::Served),
                "{}: host management exists only on a served daemon",
                entry.id
            );
        }
    }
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

/// Every pointer to Model setup's change tool names an action the tool takes, so a chat is never
/// sent to one that does not exist.
#[test]
fn every_pointer_to_model_setup_names_an_action_it_takes() {
    let mut pointed = Vec::new();
    for entry in &registry().settings {
        let Store::Pointer {
            tool: Some(tool),
            action,
        } = &entry.store
        else {
            continue;
        };
        if tool != crate::agents::models_extension::CHANGE_TOOL {
            continue;
        }
        assert!(
            action.as_deref().is_some_and(
                |action| crate::model_setup::tool_host::CHANGE_ACTIONS.contains(&action)
            ),
            "{} points at {tool} {action:?}",
            entry.id
        );
        pointed.push(entry.id.as_str());
    }
    assert!(pointed.len() >= 4, "{pointed:?}");
}

/// Every pointer at a Skills tool names a tool the Skills capability lists, so a renamed tool
/// cannot leave the registry pointing at nothing. And an entry says it exists on the served page
/// only where its tool is offered there: `biorouter serve` can never obtain the person's proof,
/// so the tools whose approval needs it are withheld (SD-8), and the person uses the Skills page.
#[test]
fn every_pointer_to_a_skills_tool_names_a_tool_it_offers() {
    use crate::agents::skills_extension::SkillsClient;
    let offered = SkillsClient::offered_tool_names(true);
    let served = SkillsClient::offered_tool_names(false);
    let prefix = format!("{}__", crate::agents::skills_extension::EXTENSION_NAME);
    let mut pointed = Vec::new();
    for entry in &registry().settings {
        let Store::Pointer {
            tool: Some(tool), ..
        } = &entry.store
        else {
            continue;
        };
        if !tool.starts_with(&prefix) {
            continue;
        }
        assert!(
            offered.contains(tool),
            "{} points at {tool}, which Skills does not list ({offered:?})",
            entry.id
        );
        assert_eq!(
            entry.surfaces.contains(&Surface::Served),
            served.contains(tool),
            "{}: the served page lists {tool} only where a person can be asked",
            entry.id
        );
        pointed.push(entry.id.as_str());
    }
    assert!(pointed.len() >= 2, "{pointed:?}");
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
/// `safety.search_paths` without the flag. A done gate check holds a command or a path too.
#[test]
fn every_path_or_command_list_hides_its_value() {
    let shown: Vec<&str> = registry()
        .settings
        .iter()
        .filter(|entry| {
            matches!(
                entry.value_type,
                Some(ValueType::List {
                    item: ListItem::Path | ListItem::Command | ListItem::SuccessCheck,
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

/// The done gate reads `BIOROUTER_DONE_GATE_CHECKS` as `Vec<SuccessCheck>`
/// (`agents/done_gate.rs`), objects tagged by `type`. S1's round 3 review found the entry typed
/// as a list of command strings, which the done gate fails to parse and ignores with a
/// warning: a chat would have written checks that never run. The type, its example and every
/// value it takes now go through `SuccessCheck`.
#[test]
fn the_done_gate_checks_take_what_the_done_gate_reads() {
    use crate::agents::types::SuccessCheck;

    let entry = registry()
        .entry("safety.done_gate_checks")
        .expect("the done gate checks entry");
    assert!(
        matches!(&entry.store, Store::Config { key } if key == "BIOROUTER_DONE_GATE_CHECKS"),
        "the entry stores the key the done gate reads"
    );
    let value_type = entry.value_type.as_ref().expect("a settable type");

    let payload: Value =
        serde_json::from_str(&super::render::example_payload(entry).expect("an example payload"))
            .expect("the example payload is JSON");
    let example = payload["changes"][0]["value"].clone();
    serde_json::from_value::<Vec<SuccessCheck>>(example.clone())
        .unwrap_or_else(|error| panic!("the example {example} is not a list of checks: {error}"));
    assert!(value_type.accepts(&example), "{example}");

    // Every kind the done gate runs, as its own documentation writes it.
    let kinds = serde_json::json!([
        {"type": "shell", "command": "cargo build"},
        {"type": "output_contains", "command": "pytest", "substring": "passed"},
        {"type": "file_exists", "path": "out.csv"},
        {"type": "file_non_empty", "path": "report.md"},
        {"type": "json_schema", "path": "r.json", "schema": {"type": "object"}},
    ]);
    assert!(value_type.accepts(&kinds), "{kinds}");
    let parsed: Vec<SuccessCheck> =
        serde_json::from_value(kinds).expect("the kinds parse as the done gate reads them");
    assert_eq!(parsed.len(), 5);

    for refused in [
        // The shape the entry had: a bare command is not a check.
        serde_json::json!(["cargo test"]),
        serde_json::json!([{"type": "rm", "command": "rm -rf /"}]),
        serde_json::json!([{"command": "cargo test"}]),
        serde_json::json!([{"type": "shell"}]),
        serde_json::json!([{"type": "shell", "command": "  "}]),
        serde_json::json!([{"type": "shell", "command": "cargo test\nrm -rf /"}]),
        serde_json::json!([{"type": "file_exists", "path": "out.csv", "note": "a sentence"}]),
        serde_json::json!([{"type": "json_schema", "path": "r.json", "schema": "object"}]),
        serde_json::json!({"type": "shell", "command": "cargo test"}),
    ] {
        assert!(!value_type.accepts(&refused), "{refused}");
    }
    let too_many = Value::Array(vec![
        serde_json::json!({"type": "shell", "command": "true"});
        17
    ]);
    assert!(!value_type.accepts(&too_many), "seventeen checks");
}

/// The example `set` payload `describe` shows is a value its own entry takes, for every
/// settable entry, so the model is never shown a change the type would refuse.
#[test]
fn every_example_payload_is_a_value_its_entry_takes() {
    let mut wrong = Vec::new();
    for entry in registry()
        .settings
        .iter()
        .filter(|entry| entry.is_settable())
    {
        let Some(payload) = super::render::example_payload(entry) else {
            wrong.push(format!("{}: no example payload", entry.id));
            continue;
        };
        let payload: Value = serde_json::from_str(&payload).expect("a JSON payload");
        let value = &payload["changes"][0]["value"];
        let value_type = entry
            .value_type
            .as_ref()
            .expect("a settable entry has a type");
        if !value_type.accepts(value) {
            wrong.push(format!("{}: {value}", entry.id));
        }
    }
    assert!(
        wrong.is_empty(),
        "examples their own type refuses:\n{}",
        wrong.join("\n")
    );
}

// ------------------------------------------------------- what a loosening also reaches

/// Dictation starts from a person's recording.
const A_PERSONS_RECORDING: &str = "a dictation is a recording a person makes on this \
     computer; no scheduled run, background watch or subagent dictates";

/// An entry whose rule asks before a loosening and that names no `reaches`.
#[derive(Clone, Copy)]
struct ReachesNothingElse {
    id: &'static str,
    /// Why no unattended work reads it.
    reason: &'static str,
    /// For a `config.yaml` key, every file of non-test code that names the key or its accessor.
    /// The reason is a claim about these files, so a new reader fails the census rather than
    /// making the reason false. Empty for any other store.
    key_read_in: &'static [&'static str],
}

const fn no_key(id: &'static str, reason: &'static str) -> ReachesNothingElse {
    ReachesNothingElse {
        id,
        reason,
        key_read_in: &[],
    }
}

/// Entries whose rule asks before a loosening and that name no `reaches`, each with the reason
/// no unattended work reads them. Every other such entry names what it reaches (DESIGN, the
/// `reaches` row: "Unattended or other work the change also reaches. The card names each").
///
/// The three App SDK entries were here until S1's round 4, as "read only by applications". An
/// application's agent can run with nobody at it: `routes/apps.rs` starts a turn on a message
/// from the application's page, the page is its author's code and may send one from a timer for
/// as long as it stays open, and a scheduled run or a background turn with a shell can open one
/// (`biorouter apps open`). They name their reach now, and [`no_reason_exempts`] keeps a
/// `config.yaml` key read at each request out of this table.
const REACHES_NO_UNATTENDED_WORK: &[ReachesNothingElse] = &[
    ReachesNothingElse {
        id: "approvals.max_active_agents",
        reason: "how many chats the server keeps loaded (`execution/manager.rs`); a scheduled \
                 run builds its own agent outside that cache, and a larger cache starts no work",
        key_read_in: &[
            "biorouter/src/config/base.rs",
            "biorouter/src/execution/manager.rs",
        ],
    },
    no_key("dictation.anywhere", A_PERSONS_RECORDING),
    no_key("dictation.fn_key", A_PERSONS_RECORDING),
    no_key("dictation.fn_other_apps", A_PERSONS_RECORDING),
    no_key("dictation.type_into_front_app", A_PERSONS_RECORDING),
    no_key("dictation.history", A_PERSONS_RECORDING),
    no_key("dictation.public_by_default", A_PERSONS_RECORDING),
    no_key(
        "dictionary.learn_from_chats",
        "the extractor learns only from a person's own message in a user chat \
         (`dictation::extractor::chat_may_learn`, held by its own test \
         `only_a_persons_own_chat_outside_crew_may_learn`), never from a scheduled run, a \
         subagent or a Crew chat",
    ),
    ReachesNothingElse {
        id: "terminal.system_prompt_mode",
        reason: "read only when a terminal session starts (`biorouter-cli`'s \
                 `session/builder.rs`); the daemon's scheduled runs and background watches \
                 never read it",
        key_read_in: &["biorouter-cli/src/session/builder.rs"],
    },
];

/// A rule that can ask the person before a change loosens something.
fn asks_before_loosening(entry: &Entry) -> bool {
    matches!(
        entry.rule,
        Rule::Card | Rule::AnyChange | Rule::ByDirection { .. } | Rule::CardAndOsAuth
    )
}

/// Read at each call by every chat that is open, whatever started its turn: `permission.yaml`,
/// and the two privacy records, which the daemon holds in memory.
fn every_chat_reads_it_at_each_call(entry: &Entry) -> bool {
    entry.scope == Scope::Machine
        && (entry.area == Area::Privacy || matches!(entry.store, Store::Permission { .. }))
}

/// Entries unattended work certainly reads, so no row of [`REACHES_NO_UNATTENDED_WORK`] can
/// stand for their reach: what every chat reads at each call, the usage limits, the extensions a
/// new chat starts with, and a machine configuration key read at each request, at the next turn
/// or in new chats. Scheduled runs and background turns read all of those in the daemon. A key
/// read only when a process or a terminal session starts may be exempt, with its readers named.
fn no_reason_exempts(entry: &Entry) -> bool {
    entry.scope == Scope::Machine
        && (every_chat_reads_it_at_each_call(entry)
            || entry.area == Area::Usage
            || matches!(entry.store, Store::ExtensionDefault { .. })
            || matches!(entry.store, Store::Config { .. })
                && !matches!(
                    entry.effect,
                    Effect::NewWindows | Effect::NextSession | Effect::Restart
                ))
}

/// The reach an entry that asks, and is not exempt, has to name, with why.
fn reach_it_has(entry: &Entry) -> Vec<(Reach, &'static str)> {
    let mut reach = match entry.scope {
        Scope::Machine => vec![
            (
                Reach::Schedules,
                "one value for the machine, which every scheduled run reads too",
            ),
            (
                Reach::Background,
                "one value for the machine, which background turns, subagents and watches \
                 read too",
            ),
        ],
        Scope::Chat => vec![(
            Reach::Background,
            "the chat's background subagents, and the turns it takes by itself, run under the \
             chat's own value",
        )],
        Scope::AppWindow => Vec::new(),
    };
    if every_chat_reads_it_at_each_call(entry) {
        reach.push((
            Reach::AllChatsNow,
            "every open chat reads it at its next call",
        ));
    }
    if matches!(&entry.store, Store::Config { key } if key == "BIOROUTER_MODE") {
        reach.push((
            Reach::LocalProviderRequests,
            "Ollama and Llama Server read the mode at each request",
        ));
        reach.push((
            Reach::DesktopFilePreviews,
            "the desktop reads the mode to decide which files a preview may open",
        ));
    }
    reach
}

/// What is wrong with the reach `registry` states, given the entries left out of it.
fn reach_problems(registry: &Registry, exempt: &[ReachesNothingElse]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut exempt_ids = BTreeSet::new();
    for row in exempt {
        let id = row.id;
        if !exempt_ids.insert(id) {
            problems.push(format!("{id}: exempt twice"));
        }
        if row.reason.trim().is_empty() {
            problems.push(format!("{id}: exempt with no reason"));
        }
        let Some(entry) = registry.entry(id) else {
            problems.push(format!("{id}: exempt, and the registry has no such entry"));
            continue;
        };
        if !asks_before_loosening(entry) {
            problems.push(format!(
                "{id}: exempt, but its rule never asks, so it needs no row"
            ));
        }
        if !entry.reaches.is_empty() {
            problems.push(format!("{id}: names its reach and is exempt too"));
        }
        if no_reason_exempts(entry) {
            problems.push(format!(
                "{id}: exempt, but scheduled runs and background turns read it as every chat \
                 does, so it names them"
            ));
        }
        if matches!(entry.store, Store::Config { .. }) == row.key_read_in.is_empty() {
            problems.push(format!(
                "{id}: an exempt configuration key lists the files that read it, and nothing \
                 else does"
            ));
        }
    }
    for entry in &registry.settings {
        let id = &entry.id;
        if entry.reaches.contains(&Reach::AllChatsNow) && entry.effect != Effect::Now {
            problems.push(format!(
                "{id}: says it reaches every chat at once and takes effect \"{}\"",
                entry.effect.phrase()
            ));
        }
        if !asks_before_loosening(entry) || exempt_ids.contains(id.as_str()) {
            continue;
        }
        if entry.reaches.is_empty() {
            problems.push(format!(
                "{id}: asks before a loosening and names neither what else it reaches nor why \
                 it reaches nothing"
            ));
        }
        for (reach, why) in reach_it_has(entry) {
            if !entry.reaches.contains(&reach) {
                problems.push(format!(
                    "{id}: asks before a loosening and does not say it reaches {} ({why})",
                    reach.phrase()
                ));
            }
        }
    }
    problems
}

/// What an approval says a loosening reaches is right, not only present (census of `reaches`).
///
/// Every entry whose rule asks before a loosening names its reach or sits in
/// [`REACHES_NO_UNATTENDED_WORK`] with a reason, and the reach it names includes everything
/// [`reach_it_has`] gives it: scheduled runs and background work for every machine-wide value,
/// every chat at once for what each call reads (`permission.yaml`, the privacy records), local
/// model requests for the approval mode, and background work for this chat's own limit.
///
/// S1's round 3 review found loosenings that named no reach; round 4 found this census taking
/// any reach at all, so the tool permissions and both privacy entries said only "every chat at
/// once", and `["all_chats_now"]` on the approval mode would have passed. The mutations are
/// [`the_reach_census_refuses_a_wrong_reach`], so they run every time. By hand, the same one is:
/// in `registry.json`, replace the approval mode's `reaches` with `["all_chats_now"]`, and this
/// test fails naming `approvals.mode` three times (scheduled runs, background work, local model
/// requests) and once for its effect.
#[test]
fn every_loosening_names_the_unattended_work_it_reaches() {
    let problems = reach_problems(registry(), REACHES_NO_UNATTENDED_WORK);
    assert!(
        problems.is_empty(),
        "loosenings whose stated reach is missing or wrong:\n{}",
        problems.join("\n")
    );
}

/// The reach census fails on every wrong reach it is there to catch, each tried on a copy of the
/// registry: every entry that asks, with its reach emptied, replaced by "every chat at once"
/// alone, or short of one value it has; and every entry no reason can exempt, exempted anyway.
#[test]
fn the_reach_census_refuses_a_wrong_reach() {
    let problems_about = |id: &str, reaches: &[Reach], exempt: &[ReachesNothingElse]| {
        let mut changed = registry().clone();
        let entry = changed
            .settings
            .iter_mut()
            .find(|entry| entry.id == id)
            .expect("the entry");
        entry.reaches = reaches.to_vec();
        let about = format!("{id}: ");
        reach_problems(&changed, exempt)
            .into_iter()
            .filter(|problem| problem.starts_with(&about))
            .collect::<Vec<_>>()
    };

    // The mutation the review named.
    let named = problems_about(
        "approvals.mode",
        &[Reach::AllChatsNow],
        REACHES_NO_UNATTENDED_WORK,
    );
    // Every chat at once is wrong for a setting that takes effect in this chat and new chats,
    // and the four places it does reach are each missing.
    assert_eq!(named.len(), 5, "{named:#?}");

    let exempt_ids: BTreeSet<&str> = REACHES_NO_UNATTENDED_WORK
        .iter()
        .map(|row| row.id)
        .collect();
    let mut tried = 0;
    let mut never_exempt = BTreeSet::new();
    for entry in &registry().settings {
        if !asks_before_loosening(entry) || exempt_ids.contains(entry.id.as_str()) {
            continue;
        }
        let mut wrong = vec![Vec::new()];
        if entry.scope != Scope::AppWindow {
            wrong.push(vec![Reach::AllChatsNow]);
        }
        for (missing, _) in reach_it_has(entry) {
            wrong.push(
                entry
                    .reaches
                    .iter()
                    .copied()
                    .filter(|reach| *reach != missing)
                    .collect(),
            );
        }
        for reaches in wrong {
            tried += 1;
            assert!(
                !problems_about(&entry.id, &reaches, REACHES_NO_UNATTENDED_WORK).is_empty(),
                "{}: the census takes {reaches:?}",
                entry.id
            );
        }
        if no_reason_exempts(entry) {
            never_exempt.insert(entry.id.as_str());
            let key_read_in: &[&str] = match entry.store {
                Store::Config { .. } => &["biorouter/src/lib.rs"],
                _ => &[],
            };
            let mut exempt = REACHES_NO_UNATTENDED_WORK.to_vec();
            exempt.push(ReachesNothingElse {
                id: entry.id.as_str(),
                reason: "read only by applications",
                key_read_in,
            });
            assert!(
                !problems_about(&entry.id, &[], &exempt).is_empty(),
                "{}: the census takes an exemption",
                entry.id
            );
        }
    }
    assert!(tried > 150, "only {tried} wrong reaches were tried");
    for id in [
        "approvals.mode",
        "approvals.tool_permission",
        "approvals.smart_permission",
        "privacy.tiers",
        "privacy.mixing",
        "usage.monthly_limit",
        "usage.chat_default_limit",
        "capabilities.dictionary",
        "app_sdk.pii_guardrail",
        "app_sdk.encrypted_vault",
        "app_sdk.output_retries",
    ] {
        assert!(never_exempt.contains(id), "{id} can be exempted");
    }
}

/// A configuration key that reaches no unattended work is read only in the files its exemption
/// names, so the reason stays a claim about code this test has seen.
#[test]
fn an_exempt_key_is_read_only_where_its_reason_says() {
    for row in REACHES_NO_UNATTENDED_WORK {
        let Some(Store::Config { key }) = registry().entry(row.id).map(|entry| &entry.store) else {
            continue;
        };
        // `config_value!(KEY, T)` reads through `get_key()`, so the case of the name varies.
        let key = key.to_ascii_lowercase();
        let found: BTreeSet<String> = WORKSPACE_SOURCE
            .files
            .iter()
            .filter(|(_, code)| code.to_ascii_lowercase().contains(&key))
            .map(|(shown, _)| shown.replace('\\', "/"))
            .collect();
        let named: BTreeSet<String> = row
            .key_read_in
            .iter()
            .map(|file| file.to_string())
            .collect();
        assert_eq!(
            found, named,
            "{}: check that its reason still holds in every file that reads it ({})",
            row.id, row.reason
        );
    }
}

/// Project instruction files are read each time a chat's instructions are built, which is every
/// turn (`SystemPromptBuilder::with_hints`, from `prepare_tools_and_prompt`), so a change reaches the
/// chats already open. The entry said "new chats", which understated a loosening on its card.
#[test]
fn the_instruction_file_names_take_effect_at_the_next_turn() {
    let entry = registry()
        .entry("advanced.context_file_names")
        .expect("the context file names entry");
    let read_in: Vec<&str> = WORKSPACE_SOURCE
        .files
        .iter()
        .filter(|(_, code)| code.contains("\"CONTEXT_FILE_NAMES\""))
        .map(|(shown, _)| shown.as_str())
        .collect();
    assert_eq!(read_in.len(), 1, "{read_in:?}");
    assert!(
        read_in[0].ends_with("prompt_manager.rs"),
        "the key is read in {read_in:?}, so check when a change takes effect"
    );
    assert_eq!(entry.effect, Effect::NextTurn);
}

/// The spellings a values text names (`light, dark, system`; `on, off`; `on, off (off hides
/// nothing)`; `0 to 1000 calls, 0 off`; `{"dollars": 200} or {"tokens": 500000}, "unlimited",
/// or none`), read back out of the text itself, so a text that names a spelling the type
/// refuses cannot ship.
fn spellings_named_by(value_type: &ValueType, text: &str) -> Vec<Value> {
    let words = |list: &str| -> Vec<Value> {
        list.split(", ")
            .map(|word| Value::String(word.to_string()))
            .collect()
    };
    match value_type {
        // What a switch's value does that its name does not say is said last, in parentheses,
        // and names no value.
        ValueType::Bool {
            note: Some(note), ..
        } => words(
            text.strip_suffix(&format!(" ({note})"))
                .expect("the note is said last"),
        ),
        ValueType::Enum { .. } | ValueType::Bool { .. } => words(text),
        ValueType::Keyed { .. } => words(text.strip_prefix("per key: ").unwrap_or(text)),
        ValueType::Int { .. } | ValueType::Number { .. } | ValueType::Percent { .. } => {
            // Which way the range runs is said last, and names no value.
            let text = match value_type {
                ValueType::Number {
                    note: Some(note), ..
                } => text
                    .strip_suffix(&format!(", {note}"))
                    .expect("the note is said last"),
                _ => text,
            };
            let (range, zero) = match text.split_once(", 0 ") {
                Some((range, meaning)) => (range, Some(meaning)),
                None => (text, None),
            };
            let (min, max) = range.split_once(" to ").expect("a range reads min to max");
            let mut named = vec![Value::String(min.into()), Value::String(max.into())];
            if let Some(meaning) = zero {
                named.push(Value::String(meaning.into()));
            }
            named
        }
        ValueType::Text { .. } => vec![Value::String(
            text.strip_prefix("text like ").unwrap_or(text).into(),
        )],
        ValueType::Shortcut => vec![Value::String("none".into())],
        ValueType::List { .. } => Vec::new(),
        ValueType::Limit { .. } => {
            static OBJECT: Lazy<Regex> =
                Lazy::new(|| Regex::new(r"\{[^{}]*\}").expect("the object pattern"));
            let mut named: Vec<Value> = OBJECT
                .find_iter(text)
                .map(|found| serde_json::from_str(found.as_str()).expect("the shape parses"))
                .collect();
            if text.contains("\"unlimited\"") {
                named.push(Value::String("unlimited".into()));
            }
            named.push(Value::String("none".into()));
            named
        }
    }
}

/// M1: every spelling the search and describe lines name for a value is one a change takes.
/// "on, off" for a switch that stores `true` and `false`, and "0 off" for a number, were both
/// refused before the change normalised them.
#[test]
fn every_value_the_values_text_names_is_accepted() {
    let mut refused = Vec::new();
    for entry in &registry().settings {
        let Some(value_type) = entry.value_type.as_ref() else {
            continue;
        };
        let Some(text) = super::render::values_text(entry) else {
            continue;
        };
        let named = spellings_named_by(value_type, &text);
        if named.is_empty() && !matches!(value_type, ValueType::List { .. }) {
            refused.push(format!("{}: nothing read out of \"{text}\"", entry.id));
        }
        for spelling in named {
            let value = value_type.normalize(&spelling);
            if !value_type.accepts(&value) {
                refused.push(format!(
                    "{}: {spelling} (named by \"{text}\") is refused as {value}",
                    entry.id
                ));
            }
        }
    }
    assert!(
        refused.is_empty(),
        "values texts name spellings a change refuses:\n{}",
        refused.join("\n")
    );
}

/// The spellings the search and describe lines and the refusals lead a model to send for
/// `entry`, each with the canonical value it names: each switch word, each choice's label and
/// folded value, each number with its unit and each limit written as words. The host's own
/// test (`a_spelling_gets_the_tier_of_its_value`) sends each through a whole change.
pub(crate) fn spelling_pairs(entry: &Entry) -> Vec<(Value, Value)> {
    use super::registry::switch_words;
    let Some(value_type) = entry.value_type.as_ref() else {
        return Vec::new();
    };
    match value_type {
        ValueType::Bool { on, off, .. } => {
            let (on_words, off_words) = switch_words(on, off);
            on_words
                .into_iter()
                .map(|word| (Value::String(word.to_uppercase()), Value::Bool(true)))
                .chain(
                    off_words
                        .into_iter()
                        .map(|word| (Value::String(word), Value::Bool(false))),
                )
                .collect()
        }
        ValueType::Enum { values } | ValueType::Keyed { values } => values
            .iter()
            .flat_map(|candidate| {
                let canonical = Value::String(candidate.value.clone());
                [
                    (Value::String(candidate.label.clone()), canonical.clone()),
                    (Value::String(candidate.value.to_uppercase()), canonical),
                ]
            })
            .collect(),
        ValueType::Int { unit, example, .. } => vec![(
            Value::String(format!("{example} {unit}")),
            Value::from(*example),
        )],
        ValueType::Number { unit, example, .. } => vec![(
            Value::String(format!("{example} {unit}")),
            serde_json::json!(example),
        )],
        ValueType::Percent { example, .. } => vec![(
            Value::String(format!("{example}%")),
            serde_json::json!(example),
        )],
        ValueType::Limit { .. } => vec![
            (
                Value::String("$200".into()),
                serde_json::json!({"dollars": 200}),
            ),
            (
                Value::String("200 USD".into()),
                serde_json::json!({"dollars": 200}),
            ),
            (
                Value::String("500,000 tokens".into()),
                serde_json::json!({"tokens": 500000}),
            ),
        ],
        _ => Vec::new(),
    }
}

/// M1: a spelling names exactly the value its canonical form names, so the value a change
/// carries never depends on how the model spelled it. The tier half is the host's
/// `a_spelling_gets_the_tier_of_its_value`, which sends each spelling through a whole change:
/// asked here of `tier_for` with the value already folded, it could never fail.
#[test]
fn a_spelling_names_its_value() {
    let mut moved = Vec::new();
    for entry in registry()
        .settings
        .iter()
        .filter(|entry| entry.is_settable())
    {
        let Some(value_type) = entry.value_type.as_ref() else {
            continue;
        };
        for (spelling, canonical) in spelling_pairs(entry) {
            let value = value_type.normalize(&spelling);
            let as_number = |value: &Value| value.as_f64();
            let same = value == canonical
                || (as_number(&value).is_some() && as_number(&value) == as_number(&canonical));
            if !same {
                moved.push(format!(
                    "{}: {spelling} names {value}, not {canonical}",
                    entry.id
                ));
            }
        }
    }
    assert!(
        moved.is_empty(),
        "a spelling moves a value:\n{}",
        moved.join("\n")
    );
}

/// M1: a switch's own labels never name the other side ("Open" for on is not an off word), and
/// a choice's labels and values name one value each, so folding a spelling is never a guess.
#[test]
fn every_spelling_names_one_value() {
    use super::registry::switch_words;
    let mut ambiguous = Vec::new();
    for entry in &registry().settings {
        match entry.value_type.as_ref() {
            Some(ValueType::Bool { on, off, .. }) => {
                let (on_words, off_words) = switch_words(on, off);
                for word in &on_words {
                    if off_words.contains(word) {
                        ambiguous.push(format!("{}: \"{word}\" is both on and off", entry.id));
                    }
                }
            }
            Some(ValueType::Enum { values } | ValueType::Keyed { values }) => {
                let mut named: BTreeMap<String, &str> = BTreeMap::new();
                for candidate in values {
                    for word in [&candidate.value, &candidate.label] {
                        let folded = word.to_lowercase();
                        if let Some(other) = named.insert(folded.clone(), &candidate.value) {
                            if other != candidate.value {
                                ambiguous.push(format!(
                                    "{}: \"{folded}\" names both {other} and {}",
                                    entry.id, candidate.value
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    assert!(
        ambiguous.is_empty(),
        "spellings that name two values:\n{}",
        ambiguous.join("\n")
    );
}

/// M5: a refusal for a setting read from the environment names its variable, on the tier's
/// reason and on the approval line, whether or not the entry carries its own reason. The name
/// is derived from the store in `policy::refusal_reason`, so no entry can leave it out.
#[test]
fn every_environment_refusal_names_its_variable() {
    use super::policy::{refusal_reason, test_support, tier_for};
    let registry = registry();
    let stores = test_support::everything();
    let process = test_support::process(&stores);
    let mut silent = Vec::new();
    for entry in &registry.settings {
        let Store::Env { key } = &entry.store else {
            continue;
        };
        let reason = refusal_reason(entry).unwrap_or_default();
        if !reason.contains(key.as_str()) {
            silent.push(format!("{}: the reason \"{reason}\" omits {key}", entry.id));
        }
        let decision = tier_for(
            registry,
            entry,
            None,
            &Value::Null,
            entry.default.as_ref().unwrap_or(&Value::Null),
            &process,
        );
        if decision.tier != Tier::Refused
            || !decision
                .reason
                .as_deref()
                .is_some_and(|said| said.contains(key.as_str()))
        {
            silent.push(format!(
                "{}: the tier says {:?} {:?}",
                entry.id, decision.tier, decision.reason
            ));
        }
        let line = super::render::approval_text(registry, entry);
        if !line.contains(key.as_str()) {
            silent.push(format!(
                "{}: the approval line \"{line}\" omits {key}",
                entry.id
            ));
        }
    }
    assert!(
        silent.is_empty(),
        "environment refusals that do not name their variable:\n{}",
        silent.join("\n")
    );
}
