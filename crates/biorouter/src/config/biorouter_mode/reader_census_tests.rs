//! The census of every reader of the approval mode (`BIOROUTER_MODE`).
//!
//! An agent keeps its own mode in a `ModeCell`, and `Agent::set_mode` changes
//! it for that chat alone. Everything else that reads the mode reads the
//! configuration, and what a written mode does to it depends on WHEN it reads:
//! at each use, once when something long-lived starts, or only to show it. A
//! change that names its reach (the settings card, the release notes, a person
//! asking "what will this change?") is only as true as this table, so a new
//! reader fails here until someone says what a change does to it, and a row
//! whose reader is gone fails until it is removed.
//!
//! A reader is, in Rust under `crates/*/src`, a call of `get_biorouter_mode(`
//! (the generated getter) or a `"BIOROUTER_MODE"` literal passed to
//! `get_param`, `get`, `get_secret`, `var` or `var_os`; the row names the
//! function the call sits in. Outside the crates, the desktop app
//! (`ui/desktop/src`) and the integrations (`integrations/`) read
//! `config.yaml` themselves, so there a reader is any shipped line naming the
//! key `BIOROUTER_MODE` as a whole word, and the row names the top-level
//! function, constant or class it sits in. Comment lines and tests are
//! skipped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use regex::Regex;

use super::census_source_tests::repository_root;

/// When a reader reads the configuration's mode, which decides what a written
/// mode does to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reads {
    /// At each use, for the life of the process: a written mode reaches its
    /// next use.
    EachUse,
    /// Once, when something long-lived starts: a written mode reaches only
    /// what starts afterwards.
    AtStart,
    /// Only to show the mode. Enforces nothing.
    Display,
}

struct Reader {
    /// Path from the repository root.
    file: &'static str,
    /// The function the read sits in.
    function: &'static str,
    reads: Reads,
    /// What a written mode does to this reader, in a sentence a person can
    /// check.
    effect: &'static str,
}

/// Every reader of the approval mode. Keep each `effect` true: it is the
/// statement a change's reach is built from.
const READERS: &[Reader] = &[
    Reader {
        file: "crates/biorouter/src/agents/agent.rs",
        function: "new",
        reads: Reads::EachUse,
        effect: "Seeds the mode of each agent built through `Agent::new()`. A scheduled run \
                 builds one every time its job fires (`scheduler::execute_job`), so every \
                 enabled schedule follows a written mode from its next run; the terminal's \
                 fallback and `configure` agents take it when built. An agent already built \
                 keeps its own `ModeCell`.",
    },
    Reader {
        file: "crates/biorouter/src/execution/manager.rs",
        function: "get_or_create_agent",
        reads: Reads::EachUse,
        effect: "The daemon builds an agent for a session it has not cached: new desktop and \
                 served chats, a chat reopened after eviction, background agents built \
                 through it. Each takes the mode written at that moment; open chats keep \
                 their own `ModeCell`.",
    },
    Reader {
        file: "crates/biorouter/src/agents/code_execution_extension/watch/durable.rs",
        function: "restore_watch_agent",
        reads: Reads::EachUse,
        effect: "A durable watch whose chat has no live agent restores one at each poll, so \
                 it is admitted or refused under a written mode from its next poll.",
    },
    Reader {
        file: "crates/biorouter/src/providers/ollama.rs",
        function: "effective_tools",
        reads: Reads::EachUse,
        effect: "Every Ollama request: in Chat mode it sends no tools. It reads the \
                 configuration, not the chat's own mode, so an open chat on Ollama sends or \
                 drops tools by a written mode at once and does not follow \
                 `Agent::set_mode`.",
    },
    Reader {
        file: "crates/biorouter/src/providers/llamacpp.rs",
        function: "filtered_tools",
        reads: Reads::EachUse,
        effect: "Every Llama Server request: in Chat mode it sends no tools. It reads the \
                 configuration, not the chat's own mode, so an open chat on Llama Server \
                 sends or drops tools by a written mode at once and does not follow \
                 `Agent::set_mode`.",
    },
    Reader {
        file: "crates/biorouter-server/src/routes/agent.rs",
        function: "start_new_chat",
        reads: Reads::EachUse,
        effect: "A supervised workflow seeds its monitors with the mode when it starts, so \
                 workflows started afterwards take a written mode. The chat's agent is \
                 built at that moment from the same value, so the two agree.",
    },
    Reader {
        file: "crates/biorouter-cli/src/session/mod.rs",
        function: "plan_with_reasoner_model",
        reads: Reads::EachUse,
        effect: "Acting on a `/plan` saves the mode, writes Auto to the configuration for \
                 the act and writes the saved mode back after an act that succeeds. The \
                 session's own agent keeps its `ModeCell`, so the write reaches only what \
                 reads the configuration meanwhile (the rows marked each use).",
    },
    Reader {
        file: "crates/biorouter-acp/src/server.rs",
        function: "new",
        reads: Reads::AtStart,
        effect: "Read once when the ACP server starts; its one shared agent serves every ACP \
                 session in that process, so a written mode reaches ACP servers started \
                 afterwards.",
    },
    Reader {
        file: "crates/biorouter-cli/src/session/builder.rs",
        function: "agent_with_session_manager",
        reads: Reads::AtStart,
        effect: "Read once when a terminal session builds its agent; that session keeps the \
                 mode until its own `/mode`, which also calls `Agent::set_mode`. Terminal \
                 sessions started afterwards take a written mode.",
    },
    Reader {
        file: "crates/biorouter-server/src/routes/agent.rs",
        function: "permission_editor_tools",
        reads: Reads::Display,
        effect: "Settings' permission list shows each tool's default under the written mode.",
    },
    Reader {
        file: "crates/biorouter/src/agents/schedule_tool.rs",
        function: "permission_mode_label",
        reads: Reads::Display,
        effect: "A schedule card names the mode its next run will use, as \"currently\".",
    },
    Reader {
        file: "crates/biorouter-cli/src/commands/configure.rs",
        function: "configure_biorouter_mode_dialog",
        reads: Reads::Display,
        effect: "Reads the environment only to warn that a `BIOROUTER_MODE` variable \
                 outranks the mode the dialog saves.",
    },
    Reader {
        file: "ui/desktop/src/main.ts",
        function: "readBiorouterMode",
        reads: Reads::EachUse,
        effect: "The desktop's main process reads the saved mode (cached for 1.5 s) to size \
                 the file preview allowlist of every window (`isAllowedFilePath`): in Auto \
                 it admits any path that is not sensitive, otherwise only the home, temp \
                 and working-folder roots. It reads the configuration, not any chat's \
                 mode, so a written Auto widens previews in every window within 1.5 s \
                 whatever mode each open chat keeps, a written stricter mode narrows them, \
                 and `Agent::set_mode` alone changes neither.",
    },
    Reader {
        file: "ui/desktop/src/components/settings/mode/storedSettings.ts",
        function: "APPROVAL_MODE_KEY",
        reads: Reads::Display,
        effect: "Settings > Chat > Approvals reads and saves the mode under this key name \
                 (`ModeSection`, `warmSettings`): it shows the saved mode, the one new \
                 chats take, not the mode an open chat keeps.",
    },
    Reader {
        file: "ui/desktop/src/utils/configUtils.ts",
        function: "configLabels",
        reads: Reads::Display,
        effect: "Only the label (\"Mode\") Configuration > Edit shows beside the key; it \
                 reads no value.",
    },
    Reader {
        file: "ui/desktop/src/settings/registry.generated.ts",
        function: "SETTINGS_REGISTRY",
        reads: Reads::Display,
        effect: "The settings registry's entry for the mode (`approvals.mode`), generated from \
                 `settings/registry.json`, names the key it is stored under; it reads no value.",
    },
    Reader {
        file: "ui/desktop/src/settings/registry.generated.ts",
        function: "CONFIG_KEY_SETTINGS",
        reads: Reads::Display,
        effect: "The generated index from a configuration key to its registry entry, by which \
                 the Configuration editor's row carries `approvals.mode`; it reads no value.",
    },
];

/// Files that may never read the configuration's mode, with the reason. The
/// prompt names the mode the agent enforces, so it reads the agent's own.
const NEVER_READERS: &[(&str, &str)] = &[(
    "crates/biorouter/src/agents/prompt_manager.rs",
    "the system prompt takes the agent's own mode through `with_biorouter_mode`; a \
     read of the configuration here made the prompt name a mode the agent did not \
     enforce once `Agent::set_mode` changed it",
)];

/// Every reader found under `crates/*/src`, keyed by (file, enclosing function),
/// with the line numbers of its reads.
fn readers_in_source(root: &Path) -> BTreeMap<(String, String), Vec<usize>> {
    let getter = Regex::new(&format!(r"\b{}\s*\(", concat!("get_", "biorouter_mode"))).unwrap();
    let literal = Regex::new(&format!(
        r#"\b(?:get_param|get_secret|get|var_os|var)\s*(?:::\s*<[^>]*>\s*)?\(\s*"{}""#,
        concat!("BIOROUTER", "_MODE")
    ))
    .unwrap();
    let function = Regex::new(
        r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"#,
    )
    .unwrap();

    let this_file = "crates/biorouter/src/config/biorouter_mode/reader_census_tests.rs";
    let mut found: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    let mut scanned = 0usize;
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
        // Only shipped source: `crates/<crate>/src/...`.
        let mut parts = rel.split('/');
        if parts.next() != Some("crates") || parts.nth(1) != Some("src") || rel == this_file {
            continue;
        }
        let body = std::fs::read_to_string(path).expect("source file reads");
        scanned += 1;
        // Blank comment lines, keeping the line count, so a call split across
        // lines still matches and a line number still points at the call.
        let lines: Vec<&str> = body
            .lines()
            .map(|line| {
                if line.trim_start().starts_with("//") {
                    ""
                } else {
                    line
                }
            })
            .collect();
        let code = lines.join("\n");
        for hit in getter.find_iter(&code).chain(literal.find_iter(&code)) {
            let line = code.as_bytes()[..hit.start()]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count();
            let enclosing = lines[..=line]
                .iter()
                .rev()
                .find_map(|l| function.captures(l).map(|c| c[1].to_string()))
                .unwrap_or_else(|| "<no enclosing fn>".to_string());
            found
                .entry((rel.clone(), enclosing))
                .or_default()
                .push(line + 1);
        }
    }
    assert!(
        scanned > 500,
        "the census read only {scanned} source files; it is not looking where the code is"
    );
    found
}

/// The folders outside the Rust crates that ship code reading `config.yaml`.
const OTHER_SOURCE_ROOTS: &[&str] = &["ui/desktop/src", "integrations"];

/// Every reader found in shipped desktop and integration code, keyed by (file,
/// top-level symbol).
fn readers_in_other_source(root: &Path) -> BTreeMap<(String, String), Vec<usize>> {
    let key = Regex::new(&format!(r"\b{}\b", concat!("BIOROUTER", "_MODE"))).unwrap();
    let symbol = Regex::new(
        r"^(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:function\s*\*?\s*|const\s+|let\s+|var\s+|class\s+|def\s+)([A-Za-z_$][A-Za-z0-9_$]*)",
    )
    .unwrap();
    let mut found: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for folder in OTHER_SOURCE_ROOTS {
        let mut scanned = 0usize;
        let walk = walkdir::WalkDir::new(root.join(folder))
            .into_iter()
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy();
                let rel = entry.path().strip_prefix(root).map_or_else(
                    |_| String::new(),
                    |p| p.to_string_lossy().replace('\\', "/"),
                );
                // Dependencies, build output and the staged binaries are not ours.
                !matches!(
                    name.as_ref(),
                    "node_modules" | ".venv" | "venv" | "__pycache__" | "dist" | "build" | "tests"
                ) && rel != "ui/desktop/src/web"
                    && rel != "ui/desktop/src/bin"
                    // The suite's own helpers, which only tests import.
                    && rel != "ui/desktop/src/test"
            });
        for entry in walk {
            let entry = entry.expect("the census must not silently skip an unreadable directory");
            let path = entry.path();
            let name = entry.file_name().to_string_lossy();
            let shipped_code = matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("ts" | "tsx" | "js" | "mjs" | "cjs" | "py")
            ) && !name.contains(".test.")
                && !name.starts_with("test_")
                && !name.ends_with("_test.py")
                && name != "conftest.py";
            if !shipped_code {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let body = std::fs::read_to_string(path).expect("source file reads");
            scanned += 1;
            let comment_starts: &[&str] = if name.ends_with(".py") {
                &["#"]
            } else {
                &["//", "/*", "*"]
            };
            let lines: Vec<&str> = body.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                let comment = comment_starts
                    .iter()
                    .any(|start| trimmed.starts_with(start));
                if comment || !key.is_match(line) {
                    continue;
                }
                let enclosing = lines[..=index]
                    .iter()
                    .rev()
                    .find_map(|l| symbol.captures(l).map(|c| c[1].to_string()))
                    .unwrap_or_else(|| "<module>".to_string());
                found
                    .entry((rel.clone(), enclosing))
                    .or_default()
                    .push(index + 1);
            }
        }
        assert!(
            scanned > 0 && (*folder != "ui/desktop/src" || scanned > 300),
            "the census read only {scanned} files under {folder}; it is not looking where \
             the code is"
        );
    }
    found
}

#[test]
fn every_reader_of_the_approval_mode_is_classified() {
    let root = repository_root();
    let mut found = readers_in_source(&root);
    found.extend(readers_in_other_source(&root));

    let mut classified: BTreeMap<(String, String), &Reader> = BTreeMap::new();
    for reader in READERS {
        assert!(
            !reader.effect.trim().is_empty(),
            "{}::{} says nothing about what a change does to it",
            reader.file,
            reader.function
        );
        let previous = classified.insert(
            (reader.file.to_string(), reader.function.to_string()),
            reader,
        );
        assert!(
            previous.is_none(),
            "{}::{} is listed twice",
            reader.file,
            reader.function
        );
    }

    for (file, reason) in NEVER_READERS {
        let reads: Vec<String> = found
            .iter()
            .filter(|((f, _), _)| f == file)
            .map(|((_, function), lines)| format!("fn {function} at {lines:?}"))
            .collect();
        assert!(
            reads.is_empty(),
            "{file} reads the configuration's approval mode ({}), which it must not: {reason}",
            reads.join(", ")
        );
    }

    let unclassified: Vec<String> = found
        .iter()
        .filter(|(key, _)| !classified.contains_key(*key))
        .map(|((file, function), lines)| format!("{file}:{lines:?} in fn {function}"))
        .collect();
    assert!(
        unclassified.is_empty(),
        "a new reader of the approval mode is not classified. Add a row to READERS in \
         {} saying when it reads (each use, at start, or display) and what a written \
         mode does to it; if it judges one chat's tool calls, read that agent's own \
         mode (`Agent::mode`, or a `ModeHandle`) instead:\n  {}",
        "crates/biorouter/src/config/biorouter_mode/reader_census_tests.rs",
        unclassified.join("\n  ")
    );

    let found_keys: BTreeSet<&(String, String)> = found.keys().collect();
    let stale: Vec<String> = classified
        .keys()
        .filter(|key| !found_keys.contains(key))
        .map(|(file, function)| format!("{file} fn {function}"))
        .collect();
    assert!(
        stale.is_empty(),
        "these rows name a reader that no longer reads the approval mode; remove or move \
         each, so the table stays a statement about the code:\n  {}",
        stale.join("\n  ")
    );

    // Each kind is still represented, so a reclassification that empties one
    // shows up in review as a change to this line.
    for kind in [Reads::EachUse, Reads::AtStart, Reads::Display] {
        assert!(
            READERS.iter().any(|reader| reader.reads == kind),
            "no reader is classified {kind:?}"
        );
    }
}

/// The `Agent::new` row says every enabled schedule follows a written mode from
/// its next run. That holds only while a run builds its agent through
/// `Agent::new()` when the job fires.
#[test]
fn a_scheduled_run_builds_its_agent_when_its_job_fires() {
    let source =
        std::fs::read_to_string(repository_root().join("crates/biorouter/src/scheduler.rs"))
            .expect("scheduler source reads");
    let execute = source
        .split("\nasync fn execute_job(")
        .nth(1)
        .and_then(|rest| rest.split("\nimpl SchedulerTrait for Scheduler").next())
        .expect("execute_job's production body");
    assert!(
        execute.contains("Agent::new()"),
        "`scheduler::execute_job` no longer builds its agent with `Agent::new()`; update \
         the `Agent::new` row of the approval-mode census to say what a written mode \
         does to a scheduled run now"
    );
}
