//! Tests of the credentials parser: the shared case table
//! (`landing/scripts/lib/declarations-cases.json`, which the BAAM build
//! check's tests read too), the tolerant reader and the embedded copy. Every
//! id, path and program here is invented.

use super::*;
use serde_json::json;

const CASES_TEXT: &str = include_str!("../../../../../landing/scripts/lib/declarations-cases.json");

fn cases() -> Value {
    serde_json::from_str(CASES_TEXT).expect("the shared case table is JSON")
}

fn group(name: &str) -> Vec<Value> {
    cases()[name]
        .as_array()
        .unwrap_or_else(|| panic!("the case table has a {name} list"))
        .clone()
}

/// The outcome a case expects: `None` for a pass, else the reason.
fn expected(case: &Value) -> Option<String> {
    if case["ok"] == json!(true) {
        None
    } else {
        Some(
            case["refused"]
                .as_str()
                .expect("a refused case names its reason")
                .to_owned(),
        )
    }
}

fn limit(name: &str) -> usize {
    usize::try_from(cases()["limits"][name].as_u64().expect("a named limit")).unwrap()
}

#[test]
fn the_limits_shared_folders_and_ordinary_files_are_the_case_tables() {
    let table = cases();
    assert_eq!(table["format"], json!(1));
    assert_eq!(limit("document_bytes"), MAX_DECLARATIONS_BYTES);
    assert_eq!(limit("id_bytes"), MAX_ID_BYTES);
    assert_eq!(limit("glob_chars"), MAX_GLOB_CHARS);
    assert_eq!(limit("globs_per_row"), MAX_GLOBS_PER_ROW);
    assert_eq!(limit("glob_chars_per_row"), MAX_GLOB_CHARS_PER_ROW);
    assert_eq!(limit("used_by_per_row"), MAX_USED_BY_PER_ROW);
    assert_eq!(limit("token_commands_per_row"), MAX_TOKEN_COMMANDS_PER_ROW);
    assert_eq!(limit("programs_per_command"), MAX_PROGRAMS_PER_COMMAND);
    assert_eq!(limit("program_chars"), MAX_PROGRAM_CHARS);
    assert_eq!(limit("path_levels"), MAX_PATH_LEVELS);
    assert_eq!(limit("path_words"), MAX_PATH_WORDS);
    assert_eq!(limit("path_word_chars"), MAX_WORD_CHARS);
    assert_eq!(limit("flag_names"), MAX_FLAG_NAMES);
    let strings = |name: &str| -> Vec<String> {
        serde_json::from_value(table[name].clone()).expect("a list of strings")
    };
    assert_eq!(strings("shared_folders"), SHARED_FOLDERS);
    assert_eq!(strings("ordinary_files"), ORDINARY_FILES);
}

#[test]
fn the_shared_case_table_holds_for_store_globs() {
    let cases = group("store_globs");
    assert!(cases.len() > 40);
    for case in cases {
        let glob = case["glob"].as_str().unwrap();
        assert_eq!(
            store_glob_refusal(glob).map(str::to_owned),
            expected(&case),
            "{glob:?}"
        );
    }
}

#[test]
fn the_brief_named_refusals_hold_a_leading_bang_an_over_long_glob_and_an_example_file() {
    assert_eq!(
        store_glob_refusal("!**/.example-cli/token.json"),
        Some("negation")
    );
    let long = format!("**/.example-cli/{}", "a".repeat(MAX_GLOB_CHARS));
    assert_eq!(store_glob_refusal(&long), Some("length"));
    assert_eq!(store_glob_refusal("**/.config/*"), Some("anchor"));
    assert_eq!(store_glob_refusal("**/.env.example"), Some("ordinary-file"));
    assert_eq!(store_glob_refusal("**/.example-cli/token.json"), None);
}

#[test]
fn the_ordinary_file_ceiling_refuses_a_glob_naming_any_fixture_path() {
    for path in ORDINARY_FILES {
        let glob = format!("**/{path}");
        assert!(
            glob_matches_path(&glob, path),
            "{glob} matches its own path"
        );
        assert!(store_glob_refusal(&glob).is_some(), "{glob} is refused");
    }
    assert!(glob_matches_path(
        "**/.vscode",
        "project/.vscode/settings.json"
    ));
    assert!(!glob_matches_path(
        "**/.example-cli/token.json",
        "project/package.json"
    ));
}

#[test]
fn the_shared_case_table_holds_for_programs_and_token_commands() {
    for case in group("programs") {
        let program = case["program"].as_str().unwrap();
        assert_eq!(
            program_refusal(program).map(str::to_owned),
            expected(&case),
            "{program:?}"
        );
    }
    for case in group("token_commands") {
        assert_eq!(
            token_command_from_value(&case["command"])
                .err()
                .map(str::to_owned),
            expected(&case),
            "{}",
            case["command"]
        );
    }
}

#[test]
fn the_shared_case_table_holds_for_credential_rows() {
    for case in group("credential_rows") {
        assert_eq!(
            credential_row_from_value(&case["row"])
                .err()
                .map(str::to_owned),
            expected(&case),
            "{}",
            case["row"]
        );
    }
}

#[test]
fn the_shared_case_table_holds_for_ids() {
    for case in group("ids") {
        let id = case["id"].as_str().unwrap();
        assert_eq!(is_catalog_id(id), case["ok"] == json!(true), "{id:?}");
    }
}

#[test]
fn the_shared_case_table_holds_for_documents() {
    for case in group("documents") {
        let bytes = serde_json::to_vec(&case["document"]).unwrap();
        let parsed = parse_document(&bytes);
        assert_eq!(
            parsed.as_ref().err().map(|r| r.reason().to_owned()),
            expected(&case),
            "{}",
            case["label"]
        );
        if let (Ok(document), Some(kept)) = (&parsed, case.get("kept")) {
            let ids: Vec<String> = credential_rows(document)
                .into_iter()
                .map(|r| r.id)
                .collect();
            assert_eq!(json!(ids), kept["credentials"], "{}", case["label"]);
        }
    }
    for case in group("document_texts") {
        let text = case["text"].as_str().unwrap();
        assert_eq!(
            parse_document(text.as_bytes()).err().map(|r| r.reason()),
            case["refused"].as_str(),
            "{}",
            case["label"]
        );
    }
    let too_large = vec![b' '; MAX_DECLARATIONS_BYTES + 1];
    assert_eq!(parse_document(&too_large), Err(DocumentRefusal::TooLarge));
}

#[test]
fn an_unknown_field_in_a_credential_row_is_ignored_and_the_row_still_applies() {
    let document = json!({
        "format": 1,
        "future_field": true,
        "credentials": [{
            "id": "example-cli",
            "used_by": ["example-notes"],
            "stores": ["**/.example-cli/token.json"],
            "future_field": { "anything": 1 },
            "token_commands": [{
                "programs": ["example-cli"],
                "path": [["auth"], ["print-token"]],
                "future_field": "ignored"
            }]
        }]
    });
    let document = parse_document(&serde_json::to_vec(&document).unwrap()).unwrap();
    let rows = credential_rows(&document);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].stores,
        vec!["**/.example-cli/token.json".to_owned()]
    );
    assert_eq!(
        rows[0].token_commands[0].path,
        vec![vec!["auth".to_owned()], vec!["print-token".to_owned()]]
    );
}

#[test]
fn a_credential_row_with_an_invalid_known_field_is_dropped_alone() {
    let document = json!({
        "format": 1,
        "credentials": [
            { "id": "example-other", "used_by": ["example-notes"], "stores": ["**/package.json"] },
            { "id": "example-cli", "used_by": ["example-notes"], "stores": ["**/.example-cli/token.json"] }
        ]
    });
    let document = parse_document(&serde_json::to_vec(&document).unwrap()).unwrap();
    let ids: Vec<String> = credential_rows(&document)
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, vec!["example-cli".to_owned()]);
}

#[test]
fn the_embedded_document_parses_and_drops_no_row() {
    let document = parse_document(EMBEDDED_DECLARATIONS).expect("the embedded copy loads");
    let rows = document
        .get("credentials")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    assert_eq!(credential_rows(&document).len(), rows);
    assert_eq!(
        embedded_credential_rows(),
        credential_rows(&document).as_slice()
    );
}

#[test]
fn a_bounded_read_refuses_a_file_over_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("declarations-last-good.json");
    assert_eq!(read_bounded(&path, 8), None, "an absent file is no copy");
    std::fs::write(&path, b"12345678").unwrap();
    assert_eq!(read_bounded(&path, 8), Some(b"12345678".to_vec()));
    std::fs::write(&path, b"123456789").unwrap();
    assert_eq!(read_bounded(&path, 8), None);
}

/// The compiled floor's row repeats what the guard's pattern table holds, so a guard built
/// from any set (the floor alone included) refuses the same floor stores.
#[test]
fn the_floor_row_repeats_the_compiled_pattern_table() {
    for glob in FLOOR_STORES {
        assert!(
            crate::secret_guard::DEFAULT_SECRET_PATTERNS.contains(glob),
            "{glob} is in the floor row but not in DEFAULT_SECRET_PATTERNS"
        );
    }
}

/// A program glob names a file and never a folder above it, and matches an absolute path,
/// a Windows path written with `/` and any case.
#[test]
fn a_program_glob_matches_only_the_file_it_names() {
    let glob = "**/example-vendor/bin/run";
    assert!(glob_matches_exactly(glob, "/opt/example-vendor/bin/run"));
    assert!(glob_matches_exactly(
        glob,
        "C:/Tools/Example-Vendor/BIN/run"
    ));
    assert!(glob_matches_exactly(glob, "example-vendor/bin/run"));
    assert!(!glob_matches_exactly(glob, "/opt/example-vendor/bin"));
    assert!(!glob_matches_exactly(glob, "/opt/example-vendor/bin/run/x"));
    assert!(!glob_matches_exactly(glob, "/opt/example-vendor/lib/run"));
    assert!(!glob_matches_exactly(glob, "run"));
}

/// The examples a test reads every declared row by stay inside what each row names.
#[test]
fn the_example_path_and_command_are_named_by_their_row() {
    for (glob, path) in [
        ("**/.example-cli/token.json", ".example-cli/token.json"),
        ("**/.example-post/**", ".example-post/x"),
        (
            "**/.example-drive/*_token_cache.json",
            ".example-drive/x_token_cache.json",
        ),
        (
            "**/example-vault/settings-v3/grpc[c]onfig.json",
            "example-vault/settings-v3/grpcconfig.json",
        ),
    ] {
        assert_eq!(example_path(glob), path);
        assert!(glob_matches_path(glob, &example_path(glob)), "{glob}");
    }
    let command = TokenCommand {
        programs: vec!["**/example-vendor/bin/run".to_string()],
        path: vec![
            vec!["auth".to_string(), "login".to_string()],
            vec!["print-token".to_string()],
        ],
        flag: Some(Flag {
            names: vec!["c".to_string(), "cli".to_string()],
            boolean: true,
        }),
    };
    assert_eq!(
        example_command(&command),
        "/opt/example-vendor/bin/run auth print-token -c"
    );
    // One line per program, in the row's order; a program glob whose folders hold a blank or
    // a quote is written as one shell word, and a wildcard folder as `x`.
    let command = TokenCommand {
        programs: vec![
            "example-vault-bridge".to_string(),
            "**/Example Vault.app/Contents/MacOS/bridge".to_string(),
            "**/example-vault/settings-v3/updates/*/bridge".to_string(),
            "**/Example's Vault/bridge".to_string(),
        ],
        path: vec![],
        flag: Some(Flag {
            names: vec!["cli".to_string(), "c".to_string()],
            boolean: true,
        }),
    };
    assert_eq!(
        example_commands(&command),
        [
            "example-vault-bridge --cli",
            "'/opt/Example Vault.app/Contents/MacOS/bridge' --cli",
            "/opt/example-vault/settings-v3/updates/x/bridge --cli",
            "'/opt/Example'\\''s Vault/bridge' --cli",
        ]
    );
    assert_eq!(example_command(&command), "example-vault-bridge --cli");
    for program in &command.programs {
        assert_eq!(program_refusal(program), None, "{program}");
    }
}

/// A row written back out reads in as the same row, so the set in force can check every row
/// it adds against the floors again.
#[test]
fn a_row_survives_the_round_trip_through_its_document_form() {
    for row in Declared::floor_only().rows() {
        assert_eq!(
            credential_row_from_value(&row_to_value(row)),
            Ok(row.clone())
        );
    }
    for row in embedded_credential_rows() {
        assert_eq!(
            credential_row_from_value(&row_to_value(row)),
            Ok(row.clone())
        );
    }
}
