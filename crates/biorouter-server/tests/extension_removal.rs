#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::agents::ExtensionConfig;
use biorouter::config::permission::PermissionLevel;
use biorouter::config::{Config, ExtensionEntry, PermissionManager};
use biorouter::session::extension_data::{EnabledExtensionsState, ExtensionState};
use biorouter::session::session_manager::SessionType;
use biorouter_server::state::AppState;
use std::collections::BTreeMap;
use tower::ServiceExt;

const USER_ACTION_KEY: &str = "extension-removal-fixture-user-action";

fn package_removal_request(name: &str) -> Request<Body> {
    let digest: [u8; 32] =
        <sha2::Sha256 as sha2::Digest>::digest(USER_ACTION_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    Request::post("/headless/brxt/uninstall")
        .header("content-type", "application/json")
        .header("X-User-Action", USER_ACTION_KEY)
        .body(Body::from(
            serde_json::json!({ "extensionName": name }).to_string(),
        ))
        .unwrap()
}

#[tokio::test]
#[serial_test::serial]
async fn deleting_either_configured_id_prunes_choices_and_preserves_the_other_roster() {
    let app = AppState::new().await.unwrap();
    let sessions = app.session_manager();
    let permissions = PermissionManager::instance();
    for (removed, remaining, package) in [
        ("gptr", "gptragent", false),
        ("gptragent", "gptr", false),
        ("gptr", "gptragent", true),
        ("gptragent", "gptr", true),
    ] {
        let configs =
            [removed, remaining].map(|id| ExtensionConfig::stdio(id, "unused", "", 30u64));
        let entries: BTreeMap<_, _> = configs
            .iter()
            .map(|config| {
                (
                    config.key(),
                    ExtensionEntry {
                        enabled: false,
                        config: config.clone(),
                    },
                )
            })
            .collect();
        Config::global().set_param("extensions", entries).unwrap();
        let remove_tool = format!("{removed}__view");
        let keep_tool = format!("{remaining}__review");
        let ask_tool = format!("{remaining}__list");
        permissions.update_user_permission(&remove_tool, PermissionLevel::AlwaysAllow);
        permissions.update_user_permission(&keep_tool, PermissionLevel::NeverAllow);
        permissions.update_user_permission(&ask_tool, PermissionLevel::AskBefore);
        let session = sessions
            .create_session(
                std::env::temp_dir(),
                format!("extension removal {removed}"),
                SessionType::User,
            )
            .await
            .unwrap();
        let stored = EnabledExtensionsState::new(configs.to_vec())
            .to_value()
            .unwrap();
        sessions
            .update_extension_state(
                &session.id,
                EnabledExtensionsState::EXTENSION_NAME,
                EnabledExtensionsState::VERSION,
                |_| Ok(stored),
            )
            .await
            .unwrap();

        let second_process =
            PermissionManager::new(permissions.get_config_path().parent().unwrap().into());
        assert_eq!(
            second_process.get_user_permission(&remove_tool),
            Some(PermissionLevel::AlwaysAllow)
        );
        let root = biorouter::extension_install::brxt::extensions_root();
        let response = if package {
            std::fs::create_dir_all(root.join(removed)).unwrap();
            std::fs::create_dir_all(root.join(remaining)).unwrap();
            biorouter_server::routes::shell::routes(app.clone())
                .oneshot(package_removal_request(removed))
                .await
                .unwrap()
        } else {
            biorouter_server::routes::config_management::routes(app.clone())
                .oneshot(
                    Request::delete(format!("/config/extensions/{removed}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        };
        assert_eq!(response.status(), StatusCode::OK);
        if package {
            let body = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"success": true})
            );
            assert!(!root.join(removed).exists());
            assert!(root.join(remaining).exists());
        }
        assert_eq!(second_process.get_user_permission(&remove_tool), None);
        assert_eq!(
            permissions.get_user_permission(&remove_tool),
            None,
            "{removed} choice after removal"
        );
        assert_eq!(
            permissions.get_user_permission(&keep_tool),
            Some(PermissionLevel::NeverAllow)
        );
        assert_eq!(
            permissions.get_user_permission(&ask_tool),
            Some(PermissionLevel::AskBefore)
        );
        let saved = sessions
            .get_extension_state(
                &session.id,
                EnabledExtensionsState::EXTENSION_NAME,
                EnabledExtensionsState::VERSION,
            )
            .await
            .unwrap()
            .unwrap();
        let roster: EnabledExtensionsState = serde_json::from_value(saved).unwrap();
        assert_eq!(roster.extensions.len(), 1);
        assert_eq!(roster.extensions[0].key(), remaining);

        let inventory = biorouter_server::routes::config_management::routes(app.clone())
            .oneshot(
                Request::get("/config/extensions")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let inventory = axum::body::to_bytes(inventory.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let inventory: serde_json::Value = serde_json::from_slice(&inventory).unwrap();
        let listed = inventory["extensions"].as_array().unwrap();
        assert!(listed.iter().any(|entry| entry["name"] == "gptr"));
        assert!(!listed.iter().any(|entry| entry["name"] == "gptragent"));
        assert_eq!(
            inventory["removal_ids"]["gptr"].as_str().unwrap_or("gptr"),
            remaining
        );

        biorouter::extension_rename::migrate_on_start();
        let selected = biorouter::config::extensions::get_extension_entry_by_name("gptr").unwrap();
        biorouter::config::extensions::try_set_extension(selected).unwrap();
        let retry = if package {
            biorouter_server::routes::shell::routes(app.clone())
                .oneshot(package_removal_request(removed))
                .await
                .unwrap()
        } else {
            biorouter_server::routes::config_management::routes(app.clone())
                .oneshot(
                    Request::delete(format!("/config/extensions/{removed}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        };
        assert_eq!(retry.status(), StatusCode::OK);
        let after_retry = Config::global()
            .get_param::<BTreeMap<String, ExtensionEntry>>("extensions")
            .unwrap();
        assert!(
            after_retry
                .values()
                .any(|entry| entry.config.key() == remaining),
            "repeating removal of {removed} preserved {remaining}"
        );
    }
}

#[tokio::test]
#[serial_test::serial]
async fn a_failed_permission_write_restores_the_staged_package() {
    let state = AppState::new().await.unwrap();
    let entries: BTreeMap<_, _> = ["gptr", "gptragent"]
        .into_iter()
        .map(|id| {
            let config = ExtensionConfig::stdio(id, "unused", "", 30u64);
            (
                config.key(),
                ExtensionEntry {
                    enabled: false,
                    config,
                },
            )
        })
        .collect();
    Config::global().set_param("extensions", &entries).unwrap();
    let manager = PermissionManager::instance();
    manager.update_user_permission("gptr__example", PermissionLevel::AlwaysAllow);
    let path = manager.get_config_path();
    let original = std::fs::metadata(path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(path, readonly).unwrap();
    let folder = biorouter::extension_install::brxt::extensions_root().join("gptr");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "example").unwrap();
    let response = biorouter_server::routes::shell::routes(state)
        .oneshot(package_removal_request("gptr"))
        .await
        .unwrap();
    std::fs::set_permissions(path, original).unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"].is_string());
    assert_eq!(
        std::fs::read_to_string(folder.join("note.txt")).unwrap(),
        "example"
    );
    assert_eq!(
        Config::global()
            .get_param::<BTreeMap<String, ExtensionEntry>>("extensions")
            .unwrap(),
        entries
    );
}

#[tokio::test]
#[serial_test::serial]
async fn a_package_delete_cannot_remove_a_folder_claimed_by_another_selector() {
    let app = AppState::new().await.unwrap();
    let root = biorouter::extension_install::brxt::extensions_root();
    let package = root.join("gptr");
    let standalone = root.join("fixture-unconfigured");
    for folder in [&package, &standalone] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("note.txt"), "fixture").unwrap();
    }
    let mut config = ExtensionConfig::stdio("gptragent", "uv", "", 30_u64);
    if let ExtensionConfig::Stdio { args, .. } = &mut config {
        *args = vec![
            "run".into(),
            "--directory".into(),
            package.display().to_string(),
            "gptragent".into(),
        ];
    }
    let rows = BTreeMap::from([(
        "gptragent",
        ExtensionEntry {
            enabled: false,
            config,
        },
    )]);
    Config::global().set_param("extensions", &rows).unwrap();
    let routes = biorouter_server::routes::shell::routes(app);
    let mut unproven = package_removal_request("fixture-unconfigured");
    unproven.headers_mut().remove("X-User-Action");
    let refused = routes.clone().oneshot(unproven).await.unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(standalone.join("note.txt").is_file());

    for name in ["gptr", "fixture-unconfigured"] {
        let response = routes
            .clone()
            .oneshot(package_removal_request(name))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
        if name == "gptr" {
            assert!(data["error"].as_str().unwrap().contains("gptragent"));
        } else {
            assert!(data.get("error").is_none());
        }
    }
    assert!(package.join("note.txt").is_file());
    assert!(!standalone.exists());
    assert_eq!(
        Config::global()
            .get_param::<BTreeMap<String, ExtensionEntry>>("extensions")
            .unwrap(),
        rows.into_iter()
            .map(|(key, entry)| (key.into(), entry))
            .collect()
    );
    std::fs::remove_dir_all(&package).unwrap();
}

#[tokio::test]
#[serial_test::serial]
async fn single_entry_chats_follow_the_surviving_implementation() {
    let app = AppState::new().await.unwrap();
    let sessions = app.session_manager();
    for (removed, survivor) in [("gptr", "gptragent"), ("gptragent", "gptr")] {
        let office = ExtensionConfig::stdio(removed, "fixture-office", "", 30u64);
        let library = ExtensionConfig::stdio(survivor, "fixture-library", "", 30u64);
        let rows: BTreeMap<_, _> = [&office, &library]
            .into_iter()
            .map(|c| {
                (
                    c.key(),
                    ExtensionEntry {
                        enabled: false,
                        config: c.clone(),
                    },
                )
            })
            .collect();
        Config::global().set_param("extensions", rows).unwrap();
        assert!(biorouter::extension_rename::check_package_target(survivor, removed).is_err());
        assert!(biorouter::extension_rename::check_package_target(survivor, survivor).is_ok());
        let historical = ExtensionConfig::stdio(removed, "fixture-library", "", 30u64);
        let mut saved = Vec::new();
        for (extension, keep) in [(&office, false), (&library, true), (&historical, true)] {
            let chat = sessions
                .create_session(
                    std::env::temp_dir(),
                    "single entry".to_owned(),
                    SessionType::User,
                )
                .await
                .unwrap();
            let data = EnabledExtensionsState::new(vec![extension.clone()])
                .to_value()
                .unwrap();
            sessions
                .update_extension_state(
                    &chat.id,
                    EnabledExtensionsState::EXTENSION_NAME,
                    EnabledExtensionsState::VERSION,
                    |_| Ok(data),
                )
                .await
                .unwrap();
            saved.push((chat.id, keep));
        }
        assert!(
            biorouter::extension_install::removal::remove_configured_extension(
                removed, sessions, false
            )
            .await
            .unwrap()
        );
        for (id, keep) in saved {
            let data = sessions
                .get_extension_state(
                    &id,
                    EnabledExtensionsState::EXTENSION_NAME,
                    EnabledExtensionsState::VERSION,
                )
                .await
                .unwrap()
                .unwrap();
            let roster: EnabledExtensionsState = serde_json::from_value(data).unwrap();
            assert_eq!(roster.extensions.len(), usize::from(keep));
        }
    }
}

#[tokio::test]
#[serial_test::serial]
async fn a_missing_installation_leaves_workflow_only_records_intact() {
    let app = AppState::new().await.unwrap();
    let sessions = app.session_manager();
    let id = "workflow-example";
    let c = ExtensionConfig::stdio(id, "fixture-notes", "", 30u64);
    let chat = sessions
        .create_session(std::env::temp_dir(), id.to_owned(), SessionType::User)
        .await
        .unwrap();
    let data = EnabledExtensionsState::new(vec![c]).to_value().unwrap();
    sessions
        .update_extension_state(
            &chat.id,
            EnabledExtensionsState::EXTENSION_NAME,
            EnabledExtensionsState::VERSION,
            |_| Ok(data.clone()),
        )
        .await
        .unwrap();
    let permissions = PermissionManager::instance();
    permissions.update_user_permission("workflow-example__read", PermissionLevel::NeverAllow);
    assert!(
        !biorouter::extension_install::removal::remove_configured_extension(id, sessions, true)
            .await
            .unwrap()
    );
    assert_eq!(
        permissions.get_user_permission("workflow-example__read"),
        Some(PermissionLevel::NeverAllow)
    );
    let saved = sessions
        .get_extension_state(
            &chat.id,
            EnabledExtensionsState::EXTENSION_NAME,
            EnabledExtensionsState::VERSION,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved, data);
}
