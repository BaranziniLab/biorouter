//! No test writes a program with `std::fs` and then starts it.
//!
//! Linux refuses to start a file that any process holds open for writing (`ETXTBSY`), and a
//! child another test thread is starting holds a copy of every descriptor open here until its own
//! `exec`. So a program this process wrote fails to start now and then, on Linux CI only. Each
//! crate has a helper that has a child shell write the file instead ([`HELPERS`]).
//!
//! In the test code under `crates/` the census refuses:
//!
//! - `set_permissions` with an execute bit on a path the same function wrote with `fs::write`,
//!   `File::create` or `fs::copy`, or on an open file, whether the bit comes from `from_mode` in
//!   the call or from `set_mode` on the permissions it is given;
//! - `OpenOptions::new()` or `File::options()` creating a file with an execute bit;
//! - `fs::copy` of a program: `current_exe()` or a `CARGO_BIN_EXE_*`;
//! - a copy of the helper's shell script anywhere but in a helper.
//!
//! A fixture that is only marked executable and never started uses the helper too, so there is
//! no list of exceptions. A folder's mode is never refused. The census reads literals: a mode
//! number in a variable, a path marked in another function than the one that wrote it, and a copy
//! of some other program get past it.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::config::biorouter_mode::census_source_tests::{
    line_of, repository_root, shipped_rust_sources,
};

/// The one helper of each crate, and `biorouter`'s second: its integration tests cannot reach
/// the one in the library.
const HELPERS: &[&str] = &[
    "crates/biorouter-cli/src/test_sandbox.rs",
    "crates/biorouter-crew/tests/support/mod.rs",
    "crates/biorouter-mcp/src/test_sandbox.rs",
    "crates/biorouter-server/src/test_sandbox.rs",
    "crates/biorouter/src/test_sandbox.rs",
    "crates/biorouter/tests/executable_support/mod.rs",
];

/// The arguments of the call whose `(` ends at byte `open` of `code`, trimmed.
fn arguments(code: &str, open: usize) -> Vec<&str> {
    let bytes = code.as_bytes();
    let (mut depth, mut start, mut i) = (0, open, open);
    let mut found = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b',' if depth == 0 => {
                found.push(code.get(start..i).unwrap_or("").trim());
                start = i + 1;
            }
            b')' | b']' | b'}' if depth == 0 => {
                found.push(code.get(start..i).unwrap_or("").trim());
                break;
            }
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    // What follows a trailing comma is not an argument.
    if found.last().is_some_and(|last| last.is_empty()) {
        found.pop();
    }
    found
}

/// `&path`, `path.as_path()` and `path.clone()` all name `path`.
fn path_named(expression: &str) -> String {
    let mut text: String = expression.split_whitespace().collect();
    while let Some(rest) = text.strip_prefix('&') {
        text = rest.to_owned();
    }
    for ending in [".as_path()", ".clone()"] {
        if let Some(rest) = text.strip_suffix(ending) {
            text = rest.to_owned();
        }
    }
    text
}

/// Whether `text` holds a literal mode with an execute bit, as `call(0o755)`.
fn sets_an_execute_bit(text: &str, call: &str) -> bool {
    static MODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\w+)\(\s*0o([0-7]+)\s*\)").unwrap());
    MODE.captures_iter(text).any(|found| {
        &found[1] == call && u32::from_str_radix(&found[2], 8).is_ok_and(|mode| mode & 0o111 != 0)
    })
}

/// Every program `code` writes without the helper: its zero-based line and what it does.
fn programs_written_here(code: &str) -> Vec<(usize, &'static str)> {
    static FUNCTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfn\s+\w+").unwrap());
    static MARKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(.)\bset_permissions\(").unwrap());
    static WRITES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(fs::write|File::create(?:_new)?|fs::copy|create_dir(?:_all)?)\(").unwrap()
    });
    static OPENS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:OpenOptions::new|File::options)\(\)[^;]*").unwrap());
    static SET_MODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\w+)\s*\.(set_mode\([^)]*\))").unwrap());
    static PROGRAM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bcurrent_exe\(\)|CARGO_BIN_EXE_").unwrap());
    static NAMES_A_PROGRAM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(let|const|static)\s+(?:mut\s+)?(\w+)[^=;]*=[^;]*?(?:\bcurrent_exe\(\)|CARGO_BIN_EXE_)")
            .unwrap()
    });
    static SCRIPT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"cat > \\?"\$1\\?"[^\n]*chmod"#).unwrap());

    // The text from the nearest `fn` above a byte up to it.
    let functions: Vec<usize> = FUNCTION
        .find_iter(code)
        .map(|found| found.start())
        .collect();
    let function_before = |at: usize| {
        let start = functions.iter().rev().find(|start| **start < at);
        code.get(start.copied().unwrap_or(0)..at).unwrap_or("")
    };
    let mut found = Vec::new();
    for mark in MARKS.captures_iter(code) {
        let call = mark.get(0).unwrap();
        let given = arguments(code, call.end());
        let before = function_before(call.start());
        // A mode in the call, or the last one set on the permissions the call is given.
        let executable = given.last().is_some_and(|mode| {
            let named = path_named(mode);
            let set = SET_MODE.captures_iter(before).filter(|set| set[1] == named);
            sets_an_execute_bit(mode, "from_mode")
                || set
                    .last()
                    .is_some_and(|set| sets_an_execute_bit(&set[2], "set_mode"))
        });
        if !executable {
            continue;
        }
        if &mark[1] == "." {
            found.push((
                line_of(code, call.start()),
                "marks a file it holds open executable",
            ));
            continue;
        }
        let marked = path_named(given[0]);
        // The last thing made at that path: a folder's mode is nobody's concern here.
        let made = WRITES.captures_iter(before).filter(|made| {
            let given = arguments(before, made.get(0).unwrap().end());
            let path = given.get(usize::from(&made[1] == "fs::copy"));
            path.is_some_and(|path| path_named(path) == marked)
        });
        let written = made
            .last()
            .is_some_and(|made| !made[1].starts_with("create_dir"));
        if written {
            found.push((
                line_of(code, call.start()),
                "marks a file it wrote executable",
            ));
        }
    }
    for open in OPENS.find_iter(code) {
        if sets_an_execute_bit(open.as_str(), "mode") {
            found.push((line_of(code, open.start()), "creates an executable file"));
        }
    }
    for copy in WRITES
        .captures_iter(code)
        .filter(|copy| &copy[1] == "fs::copy")
    {
        let call = copy.get(0).unwrap();
        let source = arguments(code, call.end()).first().copied().unwrap_or("");
        let named = path_named(source);
        let before = function_before(call.start());
        let names_a_program = |text: &str, constants: bool| {
            NAMES_A_PROGRAM
                .captures_iter(text)
                .any(|name| (&name[1] != "let") == constants && name[2] == named)
        };
        if PROGRAM.is_match(source) || names_a_program(before, false) || names_a_program(code, true)
        {
            found.push((line_of(code, call.start()), "copies a program"));
        }
    }
    for script in SCRIPT.find_iter(code) {
        found.push((line_of(code, script.start()), "copies the helper's script"));
    }
    found.sort_unstable();
    found
}

/// Every Rust file outside a crate's `src/`: integration tests, their modules, and examples.
fn files_outside_src(root: &Path) -> Vec<(String, String)> {
    walkdir::WalkDir::new(root.join("crates"))
        .into_iter()
        .map(|entry| entry.expect("the census must not skip an unreadable directory"))
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "rs"))
        .filter_map(|entry| {
            let rel = entry.path().strip_prefix(root).unwrap();
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel.split('/').nth(2) == Some("src") {
                return None;
            }
            let body = std::fs::read_to_string(entry.path()).expect("source file reads");
            let code: Vec<&str> = body
                .lines()
                .map(|line| {
                    if line.trim_start().starts_with("//") {
                        ""
                    } else {
                        line
                    }
                })
                .collect();
            Some((rel, code.join("\n")))
        })
        .collect()
}

#[test]
fn every_program_a_test_writes_is_written_by_a_child() {
    let root = repository_root();
    let mut found = Vec::new();
    let mut scripts = Vec::new();
    let mut read = |rel: &str, code: &str, is_test: &dyn Fn(usize) -> bool| {
        for (line, what) in programs_written_here(code) {
            if HELPERS.contains(&rel) {
                scripts.push(rel.to_owned());
            } else if is_test(line) {
                found.push(format!("{rel}:{}: {what}", line + 1));
            }
        }
    };
    for source in shipped_rust_sources(&root).iter() {
        // This file's own seeds are written the way it refuses.
        if !source.rel.ends_with("/written_executables_tests.rs") {
            read(&source.rel, &source.code(), &|line| source.test_only[line]);
        }
    }
    let outside = files_outside_src(&root);
    assert!(
        outside.len() > 100,
        "read only {} test files",
        outside.len()
    );
    for (rel, code) in &outside {
        read(rel, code, &|_| true);
    }
    assert!(
        found.is_empty(),
        "a test wrote a program itself. Starting it fails at random on Linux (ETXTBSY) while any \
         other test starts a child; write it with the crate's `write_executable` (one of \
         {HELPERS:?}):\n{}",
        found.join("\n")
    );
    // Each helper was read, and holds the one copy of the script.
    scripts.sort_unstable();
    assert_eq!(scripts, HELPERS);
}

#[test]
fn the_census_finds_each_way_to_write_a_program_and_nothing_else() {
    let refused = [
        // The write behind the failure of pull request 727's library job.
        r#"fn a() { let path = dir.join("claude"); std::fs::write(&path, script).unwrap();
           std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap(); }"#,
        r#"fn a() { fs::write(dir.join("x"), format!("{}, {}", 1, 2))?;
           fs::set_permissions(dir.join("x"), Permissions::from_mode(0o0100),) }"#,
        r#"fn a() { let mut file = File::create(&path).unwrap(); file.write_all(b"x").unwrap();
           fs::set_permissions(path.as_path(), fs::Permissions::from_mode(0o700)).unwrap(); }"#,
        r#"fn a() { fs::copy(&from, &to).unwrap(); fs::set_permissions(&to, Permissions::from_mode(0o755)); }"#,
        r#"fn a() { file.set_permissions(Permissions::from_mode(0o755)).unwrap(); }"#,
        r#"fn a() { fs::write(&path, script).unwrap(); let mut mode = fs::metadata(&path).unwrap().permissions();
           mode.set_mode(0o755); fs::set_permissions(&path, mode).unwrap(); }"#,
        r#"fn a() { let file = File::create(&path)?; let mut permissions = file.metadata()?.permissions();
           permissions.set_mode(0o700); file.set_permissions(permissions.clone())?; }"#,
        r#"fn a() { fs::copy(&from, &to)?; let mut p = fs::metadata(&to)?.permissions(); p.set_mode(0o644);
           p.set_mode(0o100); fs::set_permissions(to.as_path(), p) }"#,
        r#"fn a() { OpenOptions::new().write(true).create(true).mode(0o755).open(&path).unwrap(); }"#,
        r#"fn a() { std::fs::File::options().write(true).create_new(true).mode(0o711).open(&path)?; }"#,
        r#"const CLI: &str = env!("CARGO_BIN_EXE_biorouter"); fn a() { fs::copy(CLI, &cli).unwrap(); }"#,
        r#"fn a() { let exe = std::env::current_exe().unwrap(); fs::copy(&exe, &copy).unwrap(); }"#,
        r#"fn a() { std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap(); }"#,
        r#"fn a() { Command::new("/bin/sh").args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"]); }"#,
    ];
    for code in refused {
        assert_eq!(programs_written_here(code).len(), 1, "{code}");
    }
    let allowed = [
        // A folder's mode, a private file's, and a mode set back on a file nothing wrote here.
        r#"fn a() { fs::create_dir(&dir).unwrap(); fs::set_permissions(&dir, Permissions::from_mode(0o700)); }"#,
        r#"fn a() { fs::write(&key, "k").unwrap(); fs::set_permissions(&key, Permissions::from_mode(0o600)); }"#,
        r#"fn a() { fs::write(dir.join("f"), "f").unwrap(); fs::set_permissions(&dir, Permissions::from_mode(0o755)); }"#,
        r#"fn a() { match shape { 0 => fs::write(at, b"").unwrap(), _ => { fs::create_dir(at).unwrap();
           fs::set_permissions(at, Permissions::from_mode(0o711)).unwrap(); } } }"#,
        r#"fn a() { fs::write(&path, "x").unwrap(); } fn b() { fs::set_permissions(&path, Permissions::from_mode(0o755)); }"#,
        r#"fn a() { OpenOptions::new().write(true).mode(0o600).open(&path); DirBuilder::new().mode(0o700).create(&dir); }"#,
        r#"fn a() { File::options().append(true).mode(0o600).open(&path)?; DirBuilder::new().mode(0o700).create(&dir)?; }"#,
        // The same through `set_mode`, the permissions of another path, and a chat's mode.
        r#"fn a() { fs::create_dir(&dir)?; let mut p = fs::metadata(&dir)?.permissions(); p.set_mode(0o755);
           fs::set_permissions(&dir, p) }"#,
        r#"fn a() { fs::write(&key, "k")?; let mut p = fs::metadata(&key)?.permissions(); p.set_mode(0o700);
           p.set_mode(0o600); fs::set_permissions(&key, p) }"#,
        r#"fn a() { let mut p = fs::metadata(&found)?.permissions(); p.set_mode(0o755); fs::set_permissions(&found, p) }"#,
        r#"fn a() { fs::write(&key, "k")?; let mut open = p.clone(); open.set_mode(0o755); fs::set_permissions(&dir, open)?;
           fs::set_permissions(&key, private) }"#,
        r#"fn a() { fs::write(&path, "x")?; agent.set_mode(BioRouterMode::Auto).await; }"#,
        // A program that is only started, a copy of data, and the helper itself.
        r#"fn a() { let exe = std::env::current_exe().unwrap(); Command::new(&exe); fs::copy(&data, &copy); }"#,
        r#"fn a() { let exe = std::env::current_exe().unwrap(); } fn b(exe: &Path) { fs::copy(exe, &copy); }"#,
        r#"fn a() { write_executable(&path, script, 0o755); }"#,
    ];
    for code in allowed {
        assert_eq!(programs_written_here(code), [], "{code}");
    }
}
