//! Tests of the declarations channel: the shared case table
//! (`landing/scripts/lib/declarations-cases.json`), the tolerant reader, and
//! the load order (live, last good, embedded) with its merge rules. Every id,
//! path and program here is invented.

use super::*;
use crate::marketplace::FakeFetcher;
use serde_json::json;

const CASES_TEXT: &str = include_str!("../../../../landing/scripts/lib/declarations-cases.json");
const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn cases() -> Value {
    serde_json::from_str(CASES_TEXT).expect("the shared case table is JSON")
}

fn group(name: &str) -> Vec<Value> {
    cases()[name].as_array().expect("a case group").clone()
}

fn expected(case: &Value) -> Option<String> {
    if case["ok"] == json!(true) {
        None
    } else {
        Some(case["refused"].as_str().expect("a reason").to_owned())
    }
}

fn credential(id: &str, store: &str) -> Value {
    json!({ "id": id, "used_by": ["example-notes"], "stores": [store] })
}

fn document(credentials: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "format": 1,
        "extensions": { "example-notes": { "min_biorouter": "1.95.0" } },
        "tool_kinds": [{
            "id": "example-notes",
            "version": "1.2.3",
            "bundle_sha256": DIGEST,
            "tools": { "search": "read", "send": "consequential" }
        }],
        "credentials": credentials
    }))
    .unwrap()
}

fn ids(rows: &[CredentialRow]) -> Vec<&str> {
    rows.iter().map(|row| row.id.as_str()).collect()
}

fn parsed(bytes: &[u8]) -> Arc<Declarations> {
    Arc::new(Declarations::from_bytes(bytes).expect("a loadable document"))
}

#[test]
fn the_limits_are_the_case_tables() {
    let limits = &cases()["limits"];
    assert_eq!(limits["tools_per_row"], json!(MAX_TOOLS_PER_ROW));
    assert_eq!(limits["tool_name_chars"], json!(MAX_TOOL_NAME_CHARS));
    assert_eq!(
        limits["exact_version_chars"],
        json!(MAX_EXACT_VERSION_CHARS)
    );
    assert_eq!(limits["document_bytes"], json!(MAX_DECLARATIONS_BYTES));
    assert_eq!(limits["skill_rows"], json!(MAX_SKILL_ROWS));
    assert_eq!(
        limits["components_per_bundle"],
        json!(MAX_COMPONENTS_PER_BUNDLE)
    );
}

#[test]
fn the_shared_case_table_holds_for_skill_rows_and_their_one_address() {
    for case in group("skill_rows") {
        let id = case["id"].as_str().unwrap();
        assert_eq!(
            skill_row(id, &case["row"]).err().map(str::to_owned),
            expected(&case),
            "{id} {}",
            case["row"]
        );
    }
    for case in group("skill_release_addresses") {
        let id = case["id"].as_str().unwrap();
        assert_eq!(skill_release_address(id), case["address"].as_str().unwrap());
    }
}

fn skill(version: &str, status: &str, replacement: Option<&str>) -> Value {
    let mut row =
        json!({ "version": version, "sha256": DIGEST, "kind": "skill", "status": status });
    if let Some(target) = replacement {
        row["replacement"] = json!(target);
    }
    row
}

#[test]
fn a_replacement_that_is_not_an_active_row_reads_as_retired() {
    let bytes = serde_json::to_vec(&json!({
        "format": 1,
        "skills": {
            "example-new": skill("2.0.0", "active", None),
            "example-old": skill("1.1.0", "superseded", Some("example-new")),
            "example-gone": skill("1.0.0", "retired", None),
            "example-dead-end": skill("1.0.0", "superseded", Some("example-gone")),
            "example-missing": skill("1.0.0", "superseded", Some("example-nowhere")),
            "example-shipped": skill("1.1.1", "superseded", Some("builtin:develop-biorouter-skill")),
        }
    }))
    .unwrap();
    let declarations = Declarations::from_bytes(&bytes).unwrap();
    let old = declarations.skill_release("example-old").unwrap();
    assert_eq!(old.status, SkillReleaseStatus::Superseded);
    assert_eq!(
        old.replacement,
        Some(SkillReplacement::Catalog("example-new".into()))
    );
    for id in ["example-dead-end", "example-missing"] {
        let row = declarations.skill_release(id).unwrap();
        assert_eq!(row.status, SkillReleaseStatus::Retired, "{id}");
        assert_eq!(row.replacement, None, "{id}");
    }
    assert_eq!(
        declarations
            .skill_release("example-shipped")
            .unwrap()
            .replacement,
        Some(SkillReplacement::Builtin("develop-biorouter-skill".into()))
    );
    assert_eq!(
        declarations.skill_release("example-new").unwrap().address(),
        "https://github.com/BaranziniLab/biorouter-skills/releases/download/skill-example-new/example-new.zip"
    );
}

#[test]
fn a_malformed_skills_value_drops_the_skill_rows_and_keeps_the_credentials() {
    for skills in [json!([]), json!("x"), json!(7), Value::Null] {
        let bytes = serde_json::to_vec(&json!({
            "format": 1,
            "credentials": [credential("example-cli", "**/.example-cli/token.json")],
            "skills": skills,
        }))
        .unwrap();
        let declarations = Declarations::from_bytes(&bytes).expect("never refused for skills");
        assert!(declarations.skills.is_empty());
        assert_eq!(ids(&declarations.credentials), ["example-cli"]);
    }
}

#[test]
fn only_a_recent_live_copy_counts_as_live() {
    let at = |source, fetched_at| DeclarationsLoad {
        declarations: Arc::new(Declarations::default()),
        source,
        fetched_at,
    };
    let day = std::time::Duration::from_secs(25 * 3600);
    let now = SystemTime::now();
    assert!(at(MarketplaceCatalogSource::Live, Some(now)).is_live_within(day));
    assert!(!at(
        MarketplaceCatalogSource::Live,
        Some(now - std::time::Duration::from_secs(26 * 3600))
    )
    .is_live_within(day));
    assert!(!at(MarketplaceCatalogSource::LastGood, Some(now)).is_live_within(day));
    assert!(!at(MarketplaceCatalogSource::Embedded, None).is_live_within(day));
}

#[test]
fn the_shared_case_table_holds_for_tool_kinds_extension_entries_and_versions() {
    for case in group("tool_kind_rows") {
        assert_eq!(
            tool_kind_row(&case["row"]).err().map(str::to_owned),
            expected(&case),
            "{}",
            case["row"]
        );
    }
    for case in group("extension_entries") {
        let id = case["id"].as_str().unwrap();
        let got = extension_entry(id, &case["entry"]);
        assert_eq!(
            got.as_ref().err().map(|r| (*r).to_owned()),
            expected(&case),
            "{case}"
        );
        if let Ok(declaration) = got {
            assert_eq!(
                declaration.min_biorouter.map(|v| v.to_string()),
                case["min_biorouter"].as_str().map(str::to_owned),
                "{case}"
            );
        }
    }
    for case in group("plain_versions") {
        let version = case["version"].as_str().unwrap();
        assert_eq!(
            is_plain_version(version),
            case["ok"] == json!(true),
            "{version:?}"
        );
        if is_plain_version(version) {
            assert!(
                semver::Version::parse(version).is_ok(),
                "{version:?} is semver"
            );
        }
    }
    for case in group("exact_versions") {
        let version = case["version"].as_str().unwrap();
        assert_eq!(
            is_exact_version(version),
            case["ok"] == json!(true),
            "{version:?}"
        );
    }
}

#[test]
fn the_shared_case_table_holds_for_documents() {
    for case in group("documents") {
        let bytes = serde_json::to_vec(&case["document"]).unwrap();
        let parsed = Declarations::from_bytes(&bytes);
        assert_eq!(
            parsed.as_ref().err().map(|r| r.reason().to_owned()),
            expected(&case),
            "{}",
            case["label"]
        );
        if let (Ok(declarations), Some(kept)) = (&parsed, case.get("kept")) {
            let extensions: Vec<&String> = declarations.extensions.keys().collect();
            let tool_kinds: Vec<&String> =
                declarations.tool_kinds.iter().map(|row| &row.id).collect();
            assert_eq!(json!(extensions), kept["extensions"]);
            assert_eq!(json!(tool_kinds), kept["tool_kinds"]);
            assert_eq!(json!(ids(&declarations.credentials)), kept["credentials"]);
            if let Some(skills) = kept.get("skills") {
                let kept_skills: Vec<&String> = declarations.skills.keys().collect();
                assert_eq!(json!(kept_skills), *skills, "{}", case["label"]);
            }
        }
    }
}

#[test]
fn the_embedded_declarations_load_with_every_row() {
    let document: Value = serde_json::from_slice(EMBEDDED_DECLARATIONS).unwrap();
    let declarations = Declarations::from_bytes(EMBEDDED_DECLARATIONS).unwrap();
    let count = |field: &str| document[field].as_array().map_or(0, Vec::len);
    assert_eq!(declarations.credentials.len(), count("credentials"));
    assert_eq!(declarations.tool_kinds.len(), count("tool_kinds"));
    assert_eq!(
        declarations.extensions.len(),
        document["extensions"].as_object().map_or(0, Map::len)
    );
    assert_eq!(
        declarations.skills.len(),
        document["skills"].as_object().map_or(0, Map::len)
    );
    assert_eq!(
        declarations.credentials,
        declared::embedded_credential_rows()
    );
}

#[test]
fn the_last_good_copy_applies_before_any_live_load() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("declarations-last-good.json");
    std::fs::write(
        &cache,
        document(vec![credential(
            "example-cli",
            "**/.example-cli/token.json",
        )]),
    )
    .unwrap();
    let embedded = parsed(&document(vec![]));

    let first = first_use_from(&cache, &embedded);
    assert_eq!(first.source, MarketplaceCatalogSource::LastGood);
    assert_eq!(ids(&first.declarations.credentials), ["example-cli"]);
    assert_eq!(
        first.declarations.min_biorouter("example-notes"),
        Some(&semver::Version::new(1, 95, 0))
    );
    let merged = merged_credential_rows(&embedded.credentials, &first.declarations);
    assert_eq!(ids(&merged), ["example-cli"]);

    // With no last good copy, the embedded copy stands.
    let none = first_use_from(&dir.path().join("absent.json"), &embedded);
    assert_eq!(none.source, MarketplaceCatalogSource::Embedded);
    assert!(Arc::ptr_eq(&none.declarations, &embedded));
}

#[test]
fn an_unknown_field_in_a_row_is_ignored_and_the_row_still_applies() {
    let bytes = serde_json::to_vec(&json!({
        "format": 1,
        "future_field": [1, 2, 3],
        "extensions": { "example-notes": { "min_biorouter": "1.95.0", "future_field": true } },
        "tool_kinds": [{
            "id": "example-notes",
            "version": "1.2.3",
            "bundle_sha256": DIGEST,
            "tools": { "search": "read" },
            "future_field": "ignored"
        }],
        "credentials": [{
            "id": "example-cli",
            "used_by": ["example-notes"],
            "stores": ["**/.example-cli/token.json"],
            "future_field": { "anything": 1 }
        }]
    }))
    .unwrap();
    let declarations = Declarations::from_bytes(&bytes).unwrap();
    assert_eq!(
        declarations.min_biorouter("example-notes"),
        Some(&semver::Version::new(1, 95, 0))
    );
    assert_eq!(declarations.tool_kinds.len(), 1);
    assert_eq!(declarations.tool_kinds[0].tools["search"], ToolKind::Read);
    assert_eq!(ids(&declarations.credentials), ["example-cli"]);
}

#[test]
fn a_row_with_an_invalid_known_field_is_dropped_alone() {
    let bytes = serde_json::to_vec(&json!({
        "format": 1,
        "extensions": {
            "example-notes": { "min_biorouter": "1.95.0" },
            "example-other": { "min_biorouter": "v2" }
        },
        "tool_kinds": [
            { "id": "example-other", "version": "1.2.3", "tools": { "search": "read" } },
            { "id": "example-notes", "version": "1.2.3", "tools": { "send": "consequential" } }
        ],
        "credentials": [
            credential("example-other", "**/.config/*"),
            credential("example-cli", "**/.example-cli/token.json")
        ]
    }))
    .unwrap();
    let declarations = Declarations::from_bytes(&bytes).unwrap();
    assert_eq!(
        declarations.extensions.keys().collect::<Vec<_>>(),
        ["example-notes"]
    );
    assert_eq!(declarations.min_biorouter("example-other"), None);
    assert_eq!(
        declarations
            .tool_kinds
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["example-notes"]
    );
    assert_eq!(ids(&declarations.credentials), ["example-cli"]);
}

#[tokio::test]
async fn a_live_document_that_drops_a_row_keeps_every_embedded_row() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("declarations-last-good.json");
    let embedded_bytes = document(vec![
        credential("example-cli", "**/.example-cli/token.json"),
        credential("example-vault", "**/.example-vault/key.db"),
    ]);
    let live_bytes = document(vec![credential(
        "example-cli",
        "**/.example-cli/token.json",
    )]);

    let load = load_with(
        &FakeFetcher::bytes(live_bytes.clone()),
        &cache,
        &embedded_bytes,
    )
    .await;
    assert_eq!(load.source, MarketplaceCatalogSource::Live);
    assert!(
        load.fetched_at.is_some(),
        "a live copy carries its fetch time"
    );
    assert_eq!(ids(&load.declarations.credentials), ["example-cli"]);
    assert_eq!(
        std::fs::read(&cache).unwrap(),
        live_bytes,
        "kept as last good"
    );

    let embedded = parsed(&embedded_bytes);
    let merged = merged_credential_rows(&embedded.credentials, &load.declarations);
    assert_eq!(ids(&merged), ["example-cli", "example-vault"]);
}

#[tokio::test]
async fn a_row_added_live_arrives_and_leaves_with_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("declarations-last-good.json");
    let embedded_bytes = document(vec![]);
    let embedded = parsed(&embedded_bytes);

    let with_row = document(vec![credential(
        "example-cli",
        "**/.example-cli/token.json",
    )]);
    let load = load_with(&FakeFetcher::bytes(with_row), &cache, &embedded_bytes).await;
    let merged = merged_credential_rows(&embedded.credentials, &load.declarations);
    assert_eq!(ids(&merged), ["example-cli"]);

    // The catalog retracts the row: the next document applies without it.
    let load = load_with(
        &FakeFetcher::bytes(embedded_bytes.clone()),
        &cache,
        &embedded_bytes,
    )
    .await;
    let merged = merged_credential_rows(&embedded.credentials, &load.declarations);
    assert!(merged.is_empty());
}

#[tokio::test]
async fn a_format_above_one_keeps_the_last_good_copy() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("declarations-last-good.json");
    let good = document(vec![credential(
        "example-cli",
        "**/.example-cli/token.json",
    )]);
    std::fs::write(&cache, &good).unwrap();
    let newer = serde_json::to_vec(&json!({ "format": 2, "credentials": [] })).unwrap();

    for bad in [
        newer,
        b"<html>maintenance</html>".to_vec(),
        vec![b' '; MAX_DECLARATIONS_BYTES + 1],
    ] {
        let load = load_with(&FakeFetcher::bytes(bad), &cache, &document(vec![])).await;
        assert_eq!(load.source, MarketplaceCatalogSource::LastGood);
        assert_eq!(ids(&load.declarations.credentials), ["example-cli"]);
        assert_eq!(
            std::fs::read(&cache).unwrap(),
            good,
            "the last good copy is untouched"
        );
    }
}

#[tokio::test]
async fn an_oversized_or_broken_last_good_copy_falls_back_to_the_embedded_one() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("declarations-last-good.json");
    let embedded_bytes = document(vec![credential(
        "example-cli",
        "**/.example-cli/token.json",
    )]);
    for planted in [b"corrupt".to_vec(), vec![b' '; MAX_DECLARATIONS_BYTES + 1]] {
        std::fs::write(&cache, &planted).unwrap();
        let load = load_with(&FakeFetcher::offline(), &cache, &embedded_bytes).await;
        assert_eq!(load.source, MarketplaceCatalogSource::Embedded);
        assert_eq!(ids(&load.declarations.credentials), ["example-cli"]);
        let first = first_use_from(&cache, &parsed(&embedded_bytes));
        assert_eq!(first.source, MarketplaceCatalogSource::Embedded);
    }
}

#[test]
fn the_floor_is_a_semver_version_and_reaches_only_its_id() {
    let declarations = parsed(&document(vec![]));
    let floor = declarations.min_biorouter("example-notes").unwrap();
    assert!(floor > &semver::Version::new(1, 94, 99));
    assert_eq!(declarations.min_biorouter("example-absent"), None);
}

// ---- The guard sees what a load declares (Brief 0 and Brief 1) ---------------

/// Brief 0, test 1: a credential row the embedded copy does not carry arrives from the live
/// document. The guard refuses its store only once the load is declared to it, and the load
/// alone (before `declare_loaded`) changes nothing the guard does.
#[tokio::test]
async fn a_declaration_absent_from_the_embedded_copy_arrives_from_the_live_document() {
    use biorouter_mcp::secret_guard::SecretGuard;
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let cache = root.join("declarations-last-good.json");
    let glob = "**/.example-live-cli/token.json";
    let store = root.join("home/.example-live-cli/token.json");
    assert!(
        !declared::embedded_credential_rows()
            .iter()
            .any(|row| row.stores.iter().any(|s| s == glob)),
        "the embedded copy must not carry the row under test"
    );
    assert!(!SecretGuard::for_dir(&root).is_denied(&store));

    let live = document(vec![credential("example-live-cli", glob)]);
    let load = load_with(&FakeFetcher::bytes(live), &cache, &document(vec![])).await;
    assert_eq!(load.source, MarketplaceCatalogSource::Live);
    assert_eq!(ids(&load.declarations.credentials), ["example-live-cli"]);
    assert!(
        !SecretGuard::for_dir(&root).is_denied(&store),
        "loaded but not declared"
    );

    declare_loaded(&load);
    assert!(SecretGuard::for_dir(&root).is_denied(&store));
    assert!(SecretGuard::cached_for_dir(&root).is_denied(&store));
}

/// Brief 1: every store the embedded declarations carry is refused once they are loaded and
/// declared, read from the data, naming no row.
#[tokio::test]
async fn every_store_in_the_embedded_declarations_is_refused_after_load() {
    use biorouter_mcp::secret_guard::SecretGuard;
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let cache = root.join("declarations-last-good.json");
    let load = load_with(&FakeFetcher::offline(), &cache, EMBEDDED_DECLARATIONS).await;
    assert_eq!(load.source, MarketplaceCatalogSource::Embedded);
    assert!(
        !load.declarations.credentials.is_empty(),
        "the embedded declarations carry no credential rows, so this would hold vacuously"
    );
    declare_loaded(&load);

    let guard = SecretGuard::for_dir(&root);
    let mut missed = Vec::new();
    for row in &load.declarations.credentials {
        for glob in &row.stores {
            let path = root.join("home").join(declared::example_path(glob));
            if !guard.is_denied(&path) {
                missed.push(format!("  {}: {glob} ({})", row.id, path.display()));
            }
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}
