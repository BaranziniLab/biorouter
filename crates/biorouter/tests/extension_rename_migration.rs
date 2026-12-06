//! The start migration of a renamed extension id (`gptragent` -> `gptr`), end
//! to end through the public functions, on a fake config root: the config
//! entry, the install folder and the provenance record move once, every reader
//! loads the current id before, during and after the move, and the tier never
//! changes. gptr is public since owner decision 63 (2026-12-05); a build from
//! before it compiled both ids as private, which is what the "older reader"
//! checks below still protect. On Unix, the Rust installer installs an old id
//! under its current name.
//!
//! No network: the fake `uv` below answers `--version` and `sync` locally.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

mod executable_support;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use biorouter::agents::ExtensionConfig;
use biorouter::config::extensions::{
    extension_entry_is_persisted, get_all_extension_names, get_extension_entry_by_name,
    ExtensionEntry,
};
use biorouter::config::paths::Paths;
use biorouter::extension_install::brxt::extensions_root;
use biorouter::extension_rename::{
    migrate_on_start, migrate_stopping_after, MigrationEnv, Phase, RenameOutcome, JOURNAL_DIR,
};
use biorouter::privacy::provenance::{
    extension_provenance_for_key, marketplace_installs_for_registry_id, provenance_path, record,
    ExtensionProvenance,
};
use biorouter::privacy::{classify_extension_entry, ProviderTier};

/// The renames are compiled in, so every test here works on the same two ids
/// and must not overlap another.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn sandbox() -> &'static Path {
    static ROOT: OnceLock<tempfile::TempDir> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = tempfile::tempdir().unwrap();
        std::env::set_var("BIOROUTER_PATH_ROOT", root.path());
        std::env::set_var("BIOROUTER_DISABLE_KEYRING", "true");
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::write(root.path().join("config/config.yaml"), "{}\n").unwrap();
        std::fs::write(root.path().join("config/secrets.yaml"), "{}\n").unwrap();
        #[cfg(unix)]
        install_fake_uv(root.path());
        root
    })
    .path()
}

/// A `uv` that builds nothing and records where each `sync` ran.
#[cfg(unix)]
fn install_fake_uv(root: &Path) {
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let uv = bin.join("uv");
    // Written by a child process: the migration runs it while sibling tests
    // spawn processes (`executable_support`).
    executable_support::write_executable(
        &uv,
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  printf 'uv 0.9.0\n'
  exit 0
fi
if [ "$1" != "sync" ]; then exit 64; fi
mkdir -p .venv
pwd -P >> "$BIOROUTER_TEST_UV_SYNC_LOG"
"#,
        0o755,
    );
    std::env::set_var("BIOROUTER_TEST_UV_SYNC_LOG", root.join("uv-sync.log"));
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
}

fn config_file() -> PathBuf {
    sandbox().join("config/config.yaml")
}

fn old_dir() -> PathBuf {
    extensions_root().join("gptragent")
}

fn new_dir() -> PathBuf {
    extensions_root().join("gptr")
}

fn journal_dir() -> PathBuf {
    Paths::in_config_dir(JOURNAL_DIR)
}

/// Back to a machine that never had either id.
fn reset() {
    sandbox();
    std::fs::write(config_file(), "{}\n").unwrap();
    for dir in [
        old_dir(),
        new_dir(),
        extensions_root().join("UnmappedFixture"),
    ] {
        let _ = std::fs::remove_dir_all(dir);
    }
    let provenance = provenance_path();
    let _ = std::fs::remove_file(&provenance);
    let mut journal = provenance.into_os_string();
    journal.push(".d");
    let _ = std::fs::remove_dir_all(PathBuf::from(journal));
    let _ = std::fs::remove_dir_all(journal_dir());
    let _ = std::fs::remove_file(sandbox().join("uv-sync.log"));
}

fn old_config() -> ExtensionConfig {
    ExtensionConfig::Stdio {
        name: "gptragent".to_owned(),
        description: "Work in a live R session.".to_owned(),
        cmd: "uv".to_owned(),
        args: vec![
            "run".to_owned(),
            "--directory".to_owned(),
            old_dir().display().to_string(),
            "gptragent".to_owned(),
        ],
        envs: Default::default(),
        env_keys: Vec::new(),
        timeout: Some(300),
        bundled: None,
        available_tools: Vec::new(),
    }
}

/// A marketplace install of `gptragent` as release 1.94.6 left it. No
/// `pyproject.toml`: where the fake `uv` is not on the path (Windows), the
/// move's background `uv sync` then fails at once instead of resolving a
/// project.
fn install_old() {
    std::fs::create_dir_all(old_dir().join(".venv")).unwrap();
    std::fs::write(old_dir().join(".venv/marker"), "venv").unwrap();
    let entries = serde_yaml::to_string(&serde_yaml::Mapping::from_iter([(
        serde_yaml::Value::from("extensions"),
        serde_yaml::to_value(indexmap::IndexMap::from([(
            "gptragent".to_owned(),
            ExtensionEntry {
                enabled: true,
                config: old_config(),
            },
        )]))
        .unwrap(),
    )]))
    .unwrap();
    std::fs::write(config_file(), entries).unwrap();
    record(
        "gptragent",
        ExtensionProvenance {
            install_id: Some("11111111-2222-3333-4444-555555555555".to_owned()),
            registry_id: "gptragent".to_owned(),
            install_dir: Some(old_dir().display().to_string()),
            source_url: Some(
                "https://github.com/Broccolito/GptrAgent/releases/download/v0.1.2/gptragent.brxt"
                    .to_owned(),
            ),
            bundle_sha256: Some("6de59047".to_owned()),
            recorded_at: Some("2026-11-01T00:00:00Z".to_owned()),
            ..Default::default()
        },
    )
    .unwrap();
}

/// `config.yaml`'s `extensions` keys, read off the file itself.
fn stored_keys() -> Vec<String> {
    let text = std::fs::read_to_string(config_file()).unwrap();
    let values: serde_yaml::Mapping = serde_yaml::from_str(&text).unwrap();
    match values.get("extensions") {
        Some(serde_yaml::Value::Mapping(extensions)) => extensions
            .keys()
            .filter_map(|key| key.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn folder_arg(config: &ExtensionConfig) -> PathBuf {
    match config {
        ExtensionConfig::Stdio { args, .. } => PathBuf::from(&args[2]),
        other => panic!("a stdio entry: {other:?}"),
    }
}

/// What every reader in this process loads for the extension, whatever state
/// the move is in: the current id, a folder that exists, and one tier, Public.
fn assert_loads_as_gptr(when: &str) {
    for name in ["gptragent", "gptr"] {
        let entry = get_extension_entry_by_name(name)
            .unwrap_or_else(|| panic!("{when}: {name} finds the extension"));
        assert_eq!(entry.config.name(), "gptr", "{when}");
        assert!(
            folder_arg(&entry.config).join(".venv/marker").is_file(),
            "{when}: it runs from {}",
            folder_arg(&entry.config).display()
        );
        assert_eq!(
            classify_extension_entry(&entry.config.key(), Some(&entry.config)),
            ProviderTier::Public,
            "{when}: the move never changes the tier, not even for one call"
        );
    }
    let names = get_all_extension_names();
    assert!(names.iter().any(|name| name == "gptr"), "{when}: {names:?}");
    assert!(
        !names.iter().any(|name| name == "gptragent"),
        "{when}: {names:?}"
    );
    assert!(extension_entry_is_persisted("gptr"), "{when}");
}

fn assert_old_reader_launches_from(path: &Path) {
    let raw: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(config_file()).unwrap()).unwrap();
    let entry: ExtensionEntry =
        serde_yaml::from_value(raw["extensions"]["gptragent"].clone()).unwrap();
    assert_eq!(entry.config.key(), "gptragent");
    assert!(!stored_keys().iter().any(|key| key == "gptr"));
    assert_eq!(folder_arg(&entry.config), path);
    assert!(path.join(".venv/marker").is_file());
}

#[tokio::test]
async fn daemon_start_preserves_an_old_install_and_its_authorized_launch() {
    let _serial = SERIAL.lock().await;
    reset();
    install_old();
    let original: serde_yaml::Value =
        serde_yaml::from_slice(&std::fs::read(config_file()).unwrap()).unwrap();
    for _ in 0..2 {
        let before = std::fs::read(config_file()).unwrap();
        migrate_on_start();
        assert_eq!(std::fs::read(config_file()).unwrap(), before);
        assert_loads_as_gptr("current reader");
        assert_old_reader_launches_from(&old_dir());
        assert!(!new_dir().exists());
        assert!(!sandbox().join("uv-sync.log").exists());
        let after: serde_yaml::Value =
            serde_yaml::from_slice(&std::fs::read(config_file()).unwrap()).unwrap();
        assert_eq!(after["extensions"], original["extensions"]);
        assert_eq!(marketplace_installs_for_registry_id("gptragent").len(), 1);
    }
}

#[tokio::test]
async fn startup_recovers_the_durable_launch_at_every_prior_journal_phase_without_building() {
    let _serial = SERIAL.lock().await;
    for phase in Phase::ALL {
        reset();
        install_old();
        let outcomes = migrate_stopping_after(&MigrationEnv::global(), phase);
        assert!(outcomes
            .iter()
            .any(|(_, outcome)| *outcome == RenameOutcome::Stopped(phase)));
        let active_path = if old_dir().exists() {
            old_dir()
        } else {
            new_dir()
        };
        migrate_on_start();
        assert_old_reader_launches_from(&active_path);
        assert_loads_as_gptr(&format!("recovered after {phase:?}"));
        assert!(!sandbox().join("uv-sync.log").exists());
    }
}

/// A writer that still says `gptragent` (an older desktop's install form, a
/// hand-made call) writes the current entry, never a second one beside it:
/// two entries would load two copies of the same tools.
#[tokio::test]
async fn an_entry_written_under_the_old_id_is_the_current_entry() {
    let _serial = SERIAL.lock().await;
    reset();
    install_old();
    migrate_on_start();
    let mut rewritten = old_config();
    if let ExtensionConfig::Stdio { timeout, .. } = &mut rewritten {
        *timeout = Some(42);
    }
    biorouter::config::extensions::set_extension(ExtensionEntry {
        enabled: false,
        config: rewritten,
    });
    let keys = stored_keys();
    assert!(keys.iter().any(|key| key == "gptragent"), "{keys:?}");
    assert!(!keys.iter().any(|key| key == "gptr"), "{keys:?}");
    let entry = get_extension_entry_by_name("gptr").unwrap();
    assert!(!entry.enabled);
    let ExtensionConfig::Stdio { name, timeout, .. } = &entry.config else {
        panic!("a stdio entry: {:?}", entry.config)
    };
    assert_eq!((name.as_str(), *timeout), ("gptr", Some(42)));
    assert_eq!(
        folder_arg(&entry.config),
        old_dir(),
        "the original working launch directory stays in use"
    );
}

fn assert_old_reader_private_without_marketplace_receipt() {
    let raw: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(config_file()).unwrap()).unwrap();
    assert_eq!(
        raw["extensions"]["gptragent"]["name"].as_str(),
        Some("gptragent")
    );
    assert!(marketplace_installs_for_registry_id("gptragent").is_empty());
}

#[tokio::test]
async fn a_saved_workflow_endpoint_keeps_its_own_identity_beside_a_different_install() {
    use biorouter::session::extension_data::{EnabledExtensionsState, ExtensionState};
    let _serial = SERIAL.lock().await;
    reset();
    install_old();
    let matching_workflow = [old_config()];
    let workflow = biorouter::config::extensions::resolve_extensions_for_new_session(
        Some(&matching_workflow),
        None,
    );
    assert_eq!(workflow[0].key(), "gptr");
    let override_roster = biorouter::config::extensions::resolve_extensions_for_new_session(
        None,
        Some(matching_workflow.to_vec()),
    );
    assert_eq!(override_roster[0].key(), "gptr");

    let projected = get_extension_entry_by_name("gptr").unwrap().config;
    let known = EnabledExtensionsState::new(vec![projected])
        .to_value()
        .unwrap();
    assert_eq!(known["extensions"][0]["name"], "gptragent");
    let restored = EnabledExtensionsState::from_value(&known).unwrap();
    assert_eq!(restored.extensions[0].key(), "gptr");

    let old_workflow = ExtensionConfig::stdio("gptragent", "fixture-library", "", 30_u64);
    let old_roster =
        serde_json::to_value(EnabledExtensionsState::new(vec![old_workflow.clone()])).unwrap();
    let restored = EnabledExtensionsState::from_value(&old_roster).unwrap();
    assert_eq!(restored.extensions, [old_workflow]);
    assert_eq!(
        restored.to_value().unwrap()["extensions"],
        old_roster["extensions"]
    );
    let workflow = ExtensionConfig::stdio("gptr", "fixture-library", "", 30_u64);
    let distinct = EnabledExtensionsState::new(vec![workflow])
        .to_value()
        .unwrap();
    assert_eq!(distinct["extensions"][0]["name"], "gptr");
    let proof = extension_provenance_for_key("gptr").unwrap();
    assert_eq!(proof.registry_id, "gptragent");
    assert!(proof.source_url.is_none());
    assert_eq!(stored_keys(), ["gptragent"]);
}

/// The desktop's file install registers its entry through the daemon's config
/// write, under the current id, with no provenance at all.
#[tokio::test]
async fn a_new_local_current_name_is_private_to_older_readers_without_inventing_a_marketplace_receipt(
) {
    let _serial = SERIAL.lock().await;
    reset();
    std::fs::create_dir_all(new_dir()).unwrap();
    let mut config = old_config();
    if let ExtensionConfig::Stdio { name, args, .. } = &mut config {
        *name = "gptr".to_owned();
        args[2] = new_dir().display().to_string();
    }
    biorouter::config::extensions::set_extension(ExtensionEntry {
        enabled: true,
        config,
    });
    assert_old_reader_private_without_marketplace_receipt();

    // Written once: a second write leaves the record as it is.
    let first = extension_provenance_for_key("gptr");
    biorouter::config::extensions::set_extension_enabled("gptr", false);
    assert_eq!(extension_provenance_for_key("gptr"), first);
    assert_old_reader_private_without_marketplace_receipt();
}

#[cfg(unix)]
mod installers {
    use super::*;
    use biorouter::extension_install::{
        BrxtManifest, CredentialPolicy, ExtensionInstallTransaction, InstallSource, InstallState,
    };
    use std::io::Write;

    fn bundle(dir: &Path, name: &str, entry_point: &str) -> PathBuf {
        let manifest = BrxtManifest {
            name: name.to_owned(),
            display_name: "gptr Agent".to_owned(),
            description: "fixture".to_owned(),
            version: "0.1.2".to_owned(),
            entry_point: entry_point.to_owned(),
            repository: "https://github.com/Broccolito/gptr".to_owned(),
            tools_count: None,
            env_vars: Vec::new(),
        };
        let path = dir.join(format!("{name}.brxt"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::FileOptions::default();
        for (entry, bytes) in [
            ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
            ("README.md", b"# fixture\n".to_vec()),
            (
                "pyproject.toml",
                format!("[project]\nname = '{entry_point}'\nversion = '0.1.2'\n").into_bytes(),
            ),
            ("src/server.py", b"# fixture\n".to_vec()),
        ] {
            zip.start_file(entry, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    /// An install saves the whole extension map, built-in entries included.
    fn assert_single_legacy_storage() {
        let keys = stored_keys();
        assert!(keys.iter().any(|key| key == "gptragent"), "{keys:?}");
        assert!(!keys.iter().any(|key| key == "gptr"), "{keys:?}");
    }

    fn args(config: &ExtensionConfig) -> Vec<String> {
        match config {
            ExtensionConfig::Stdio { args, .. } => args.clone(),
            other => panic!("a stdio entry: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_bundle_under_the_old_id_installs_as_the_current_one() {
        let _serial = SERIAL.lock().await;
        reset();
        let bundles = tempfile::tempdir().unwrap();
        let path = bundle(bundles.path(), "gptragent", "gptragent");
        for _ in 0..2 {
            let report =
                ExtensionInstallTransaction::new(InstallSource::LocalFile { path: path.clone() })
                    .enabled(false)
                    .run(CredentialPolicy::Refuse, None)
                    .await;
            assert_eq!(report.state, InstallState::Installed, "{report:?}");
            assert_eq!(report.extension_name.as_deref(), Some("gptr"));
            assert!(!report.enabled);
        }
        assert_single_legacy_storage();
        let entry = get_extension_entry_by_name("gptr").unwrap();
        assert_eq!(entry.config.name(), "gptr");
        assert_eq!(
            args(&entry.config),
            [
                "run".to_owned(),
                "--directory".to_owned(),
                new_dir().display().to_string(),
                "gptragent".to_owned(),
            ],
            "the folder is the current id; the entry point is the bundle's own script"
        );
        assert!(new_dir().join("manifest.json").is_file());
        assert!(!old_dir().exists());
        assert_old_reader_private_without_marketplace_receipt();

        // Nothing for the daemon to move afterwards.
        migrate_on_start();
        assert_single_legacy_storage();
        assert!(new_dir().join("manifest.json").is_file());
        let (inventory, selectors) = biorouter::config::extensions::management_inventory();
        assert!(inventory
            .iter()
            .any(|entry| entry.config.key() == "gptr" && !entry.enabled));
        let selector = &selectors["gptr"];
        assert_eq!(selector, "gptragent");
        let sessions = biorouter::session::SessionManager::new(bundles.path().join("sessions"));
        assert!(
            biorouter::extension_install::removal::remove_configured_extension(
                selector, &sessions, true
            )
            .await
            .unwrap()
        );
        assert!(!new_dir().exists());
        assert!(get_extension_entry_by_name("gptr").is_none());
    }

    #[tokio::test]
    async fn every_other_bundle_keeps_its_exact_name() {
        let _serial = SERIAL.lock().await;
        reset();
        let bundles = tempfile::tempdir().unwrap();
        let report = ExtensionInstallTransaction::new(InstallSource::LocalFile {
            path: bundle(bundles.path(), "UnmappedFixture", "unmappedfixture"),
        })
        .run(CredentialPolicy::Refuse, None)
        .await;
        assert_eq!(report.state, InstallState::Installed, "{report:?}");
        assert_eq!(report.extension_name.as_deref(), Some("UnmappedFixture"));
        let entry = get_extension_entry_by_name("UnmappedFixture").unwrap();
        assert_eq!(entry.config.name(), "UnmappedFixture");
        assert_eq!(
            folder_arg(&entry.config),
            extensions_root().join("UnmappedFixture")
        );
        reset();
    }

    #[tokio::test]
    async fn a_marketplace_row_refuses_a_bundle_of_another_extension() {
        let _serial = SERIAL.lock().await;
        reset();
        let bundles = tempfile::tempdir().unwrap();
        let refused = ExtensionInstallTransaction::new(InstallSource::LocalFile {
            path: bundle(bundles.path(), "spokeagent", "spokeagent"),
        })
        .expect_extension("gptragent")
        .run(CredentialPolicy::Refuse, None)
        .await;
        let InstallState::Failed { reason } = &refused.state else {
            panic!("another extension's bundle is refused: {refused:?}")
        };
        assert!(reason.contains("spokeagent"), "{reason}");
        assert!(!extensions_root().join("spokeagent").exists());
        assert!(get_extension_entry_by_name("spokeagent").is_none());

        // The renamed bundle is the same extension as the row's old id.
        let accepted = ExtensionInstallTransaction::new(InstallSource::LocalFile {
            path: bundle(bundles.path(), "gptr", "gptr"),
        })
        .expect_extension("gptragent")
        .run(CredentialPolicy::Refuse, None)
        .await;
        assert_eq!(accepted.state, InstallState::Installed, "{accepted:?}");
        assert_eq!(accepted.extension_name.as_deref(), Some("gptr"));
        reset();
    }
}
