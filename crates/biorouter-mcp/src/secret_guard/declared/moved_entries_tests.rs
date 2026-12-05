//! The three entries `origin/main` compiles into the secret guard's pattern table and this
//! release declares as data instead (SCOPE 3.8, K): gptr's session records, the Zotero MCP
//! server's config and Modal's token file. Unlike the rest of this folder's tests, these name
//! real paths on purpose: they are `main`'s own entries, and each path below is one `main`'s
//! tests list, so the embedded copy must refuse (or leave readable) exactly what `main` does,
//! in every process, at the guard's first use and with no call to `declare_credentials`.

use super::*;
use crate::secret_guard::h1_fixtures::{file_url, fixture_url_path, FakeHome};
use crate::secret_guard::SecretGuard;
use serde_json::json;
use std::sync::Arc;

/// The store globs `main` compiles in for the three entries.
const MOVED_GLOBS: &[&str] = &[
    "**/gptr/mcp-serve/serve-*",
    "**/.config/zotero-mcp/config.json",
    "**/.modal.toml",
];

/// gptr's session records as `main`'s `gptr_session_records_are_on_the_floor` lists them,
/// below HOME.
const RECORDS: &[&str] = &[
    "Library/Caches/org.R-project.R/R/gptr/mcp-serve/serve-4242.json",
    "Library/Caches/org.R-project.R/R/gptr/mcp-serve/serve-1a2b3c.tmp",
    ".cache/R/gptr/mcp-serve/serve-4242.json",
    "AppData/Local/R/cache/R/gptr/mcp-serve/serve-4242.json",
];

/// The other two stores as `main`'s `h1_op_p0_03a_new_stores_are_on_the_floor` lists them,
/// below HOME and as bare relative paths.
const STORES: &[&str] = &[".modal.toml", ".config/zotero-mcp/config.json"];

/// The neighbours `main`'s same two tests keep readable, below HOME.
const NEIGHBOURS: &[&str] = &[
    ".cache/R/gptr/sessions/index.json",
    ".cache/R/gptr/mcp-serve/README",
    "project/serve-4242.json",
    "project/mcp-serve/serve-4242.json",
    "modal.toml",
    ".modal/config.toml",
    ".config/zotero-mcp/README.md",
    ".config/zotero-mcp-notes/config.json",
];

/// The commands `main` refuses for a record on disk.
const RECORD_COMMANDS: &[&str] = &[
    "cat ~/.cache/R/gptr/mcp-serve/serve-4242.json",
    "cat ~/.cache/R/gptr/mcp-serve/*.json",
    "jq -r .token \"$HOME/Library/Caches/org.R-project.R/R/gptr/mcp-serve/serve-4242.json\"",
    "cd ~/.cache/R/gptr/mcp-serve && cat serve-4242.json",
];

/// The embedded copy carries the three entries, the set a process starts with holds them
/// with nothing declared, and a guard built from that set (and this process's own guard)
/// refuses every path and command `main`'s tests list for them and reads every neighbour.
#[test]
fn the_embedded_copy_refuses_main_s_moved_entries_at_first_use() {
    let embedded: Vec<&str> = embedded_credential_rows()
        .iter()
        .flat_map(|row| row.stores.iter().map(String::as_str))
        .collect();
    let at_start = Declared::at_first_use(None);
    let in_force = current();
    for glob in MOVED_GLOBS {
        assert!(embedded.contains(glob), "{glob} is not embedded");
        assert!(
            at_start.store_globs().any(|g| g == *glob),
            "{glob} is not in force at first use"
        );
        assert!(
            in_force.store_globs().any(|g| g == *glob),
            "{glob} is not in force"
        );
    }

    let fake = FakeHome::new();
    for rel in [
        ".cache/R/gptr/mcp-serve/serve-4242.json",
        ".modal.toml",
        ".config/zotero-mcp/config.json",
        ".config/zotero-mcp/README.md",
    ] {
        let path = fake.home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}\n").unwrap();
    }
    let env = fake.env();
    let h = fixture_url_path(&fake.home);
    let denied = |g: &SecretGuard, key: &str, value: &str| {
        g.find_denied_access_in(json!({ key: value }).as_object().unwrap(), &env)
            .is_some()
    };

    let mut wrong = Vec::new();
    for (name, g) in [
        (
            "first use",
            SecretGuard::build_with(&fake.project, &[], Arc::new(at_start.clone())),
        ),
        ("in force", fake.guard()),
    ] {
        for rel in RECORDS {
            for spelled in [rel.to_string(), rel.to_uppercase()] {
                if !g.is_denied(&fake.home.join(&spelled)) {
                    wrong.push(format!("  {name}: read ~/{spelled}"));
                }
            }
        }
        for rel in STORES {
            if !g.is_denied(&fake.home.join(rel)) {
                wrong.push(format!("  {name}: read ~/{rel}"));
            }
            if !g.is_denied(Path::new(rel)) {
                wrong.push(format!("  {name}: read {rel}"));
            }
        }
        for rel in NEIGHBOURS {
            if g.is_denied(&fake.home.join(rel)) {
                wrong.push(format!("  {name}: refused ~/{rel}"));
            }
        }
        for &command in RECORD_COMMANDS {
            if !denied(&g, "command", command) {
                wrong.push(format!("  {name}: ran {command}"));
            }
        }
        for url in [
            file_url(&format!("{h}/%2Emodal.toml")),
            file_url(&format!("{h}/.config/zotero-mcp/config%2Ejson")),
        ] {
            if !denied(&g, "url", url.as_str()) {
                wrong.push(format!("  {name}: read {url}"));
            }
        }
        if denied(&g, "command", "cat ~/.config/zotero-mcp/README.md") {
            wrong.push(format!("  {name}: refused the Zotero MCP README"));
        }
        let readme = file_url(&format!("{h}/.config/zotero-mcp/README%2Emd"));
        if denied(&g, "url", readme.as_str()) {
            wrong.push(format!("  {name}: refused {readme}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// This release refuses no token command (SCOPE 3.8, D17), so the copy it embeds declares
/// none: a declared one would read as refused.
#[test]
fn the_embedded_copy_declares_no_token_command() {
    let with_commands: Vec<&str> = embedded_credential_rows()
        .iter()
        .filter(|row| !row.token_commands.is_empty())
        .map(|row| row.id.as_str())
        .collect();
    assert!(with_commands.is_empty(), "{with_commands:?}");
}
