//! The three entries `origin/main` compiles into the secret guard's pattern table and this
//! release declares as data instead (SCOPE 3.8, K). The entries, and the paths, commands and
//! file URLs `main`'s own tests list for them, are data in `moved_entries_cases.json` beside
//! this file, so this test names none of them. The embedded copy must refuse (or leave
//! readable) exactly what `main` does, in every process, at the guard's first use and with no
//! call to `declare_credentials`.

use super::*;
use crate::secret_guard::h1_fixtures::{file_url, fixture_url_path, FakeHome};
use crate::secret_guard::SecretGuard;
use serde_json::{json, Value};
use std::sync::Arc;

/// `main`'s three entries and what its tests list for them.
static CASES: &str = include_str!("moved_entries_cases.json");

/// The strings of the list `key` in [`CASES`].
fn case_list(cases: &Value, key: &str) -> Vec<String> {
    cases[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is not a list"))
        .iter()
        .map(|item| {
            item.as_str()
                .unwrap_or_else(|| panic!("{key} holds a value that is not a string"))
                .to_string()
        })
        .collect()
}

/// The embedded copy carries the three entries, the set a process starts with holds them
/// with nothing declared, and a guard built from that set (and this process's own guard)
/// refuses every path and command `main`'s tests list for them and reads every neighbour.
#[test]
fn the_embedded_copy_refuses_main_s_moved_entries_at_first_use() {
    let cases: Value = serde_json::from_str(CASES).expect("moved_entries_cases.json parses");
    let moved_globs = case_list(&cases, "moved_globs");
    let records = case_list(&cases, "records");
    let stores = case_list(&cases, "stores");
    let neighbours = case_list(&cases, "neighbours");
    let refused_commands = case_list(&cases, "refused_commands");
    let readable_commands = case_list(&cases, "readable_commands");
    let refused_urls = case_list(&cases, "refused_file_urls_below_home");
    let readable_urls = case_list(&cases, "readable_file_urls_below_home");
    assert_eq!(moved_globs.len(), 3, "main moved three entries");

    let embedded: Vec<&str> = embedded_credential_rows()
        .iter()
        .flat_map(|row| row.stores.iter().map(String::as_str))
        .collect();
    let at_start = Declared::at_first_use(None);
    let in_force = current();
    for glob in &moved_globs {
        assert!(embedded.contains(&glob.as_str()), "{glob} is not embedded");
        assert!(
            at_start.store_globs().any(|g| g == glob),
            "{glob} is not in force at first use"
        );
        assert!(
            in_force.store_globs().any(|g| g == glob),
            "{glob} is not in force"
        );
    }

    let fake = FakeHome::new();
    for rel in case_list(&cases, "files_on_disk") {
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
        for rel in &records {
            for spelled in [rel.clone(), rel.to_uppercase()] {
                if !g.is_denied(&fake.home.join(&spelled)) {
                    wrong.push(format!("  {name}: read ~/{spelled}"));
                }
            }
        }
        for rel in &stores {
            if !g.is_denied(&fake.home.join(rel)) {
                wrong.push(format!("  {name}: read ~/{rel}"));
            }
            if !g.is_denied(Path::new(rel)) {
                wrong.push(format!("  {name}: read {rel}"));
            }
        }
        for rel in &neighbours {
            if g.is_denied(&fake.home.join(rel)) {
                wrong.push(format!("  {name}: refused ~/{rel}"));
            }
        }
        for command in &refused_commands {
            if !denied(&g, "command", command.as_str()) {
                wrong.push(format!("  {name}: ran {command}"));
            }
        }
        for command in &readable_commands {
            if denied(&g, "command", command.as_str()) {
                wrong.push(format!("  {name}: refused {command}"));
            }
        }
        for rel in &refused_urls {
            let url = file_url(&format!("{h}/{rel}"));
            if !denied(&g, "url", url.as_str()) {
                wrong.push(format!("  {name}: read {url}"));
            }
        }
        for rel in &readable_urls {
            let url = file_url(&format!("{h}/{rel}"));
            if denied(&g, "url", url.as_str()) {
                wrong.push(format!("  {name}: refused {url}"));
            }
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
