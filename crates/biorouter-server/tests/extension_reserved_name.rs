//! `POST /config/extensions` (the desktop's Add custom extension dialog, and every other door
//! that adds or updates one extension) refuses an extension of the person's own under a key
//! Biorouter keeps for one of its own capabilities. Before, the write was kept in `config.yaml`,
//! answered "Added extension crew", and the next read dropped it, so the extension never loaded.
//!
//! The same sentence answers a chat-level attach (`POST /agent/add_extension`, RK1), which
//! otherwise did nothing beside Crew's own client or took its key, and a raw write of the whole
//! `extensions` key (`POST /config/upsert`, RK2), which otherwise sat in `config.yaml` and
//! never loaded.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::agents::ExtensionConfig;
use biorouter::config::extensions::get_all_extensions;
use biorouter::config::{Config, ExtensionEntry};
use biorouter::session::SessionType;
use biorouter_server::state::AppState;
use std::sync::Arc;
use tower::ServiceExt;

const CREW_SENTENCE: &str = "\"crew\" is a name Biorouter uses for its own Crew capability, so \
                             choose another name for this extension.";

async fn answer(response: axum::response::Response) -> (StatusCode, String) {
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn attach(
    app: &Arc<AppState>,
    session_id: &str,
    config: ExtensionConfig,
) -> (StatusCode, String) {
    let response = biorouter_server::routes::agent::routes(app.clone())
        .oneshot(
            Request::post("/agent/add_extension")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "session_id": session_id, "config": config }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    answer(response).await
}

async fn upsert_extensions(app: &Arc<AppState>, value: serde_json::Value) -> (StatusCode, String) {
    let response = biorouter_server::routes::config_management::routes(app.clone())
        .oneshot(
            Request::post("/config/upsert")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "key": "extensions", "value": value, "is_secret": false })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    answer(response).await
}

/// The rows `config.yaml` holds under `extensions`, as written.
fn stored_rows() -> Option<serde_yaml::Value> {
    Config::global().get_param("extensions").ok()
}

/// The configured extensions as a whole `extensions` map, keyed the way a read keys them.
fn configured_map() -> serde_json::Map<String, serde_json::Value> {
    get_all_extensions()
        .into_iter()
        .map(|entry| (entry.config.key(), serde_json::to_value(entry).unwrap()))
        .collect()
}

async fn add(
    app: &Arc<AppState>,
    name: &str,
    config: ExtensionConfig,
    enabled: bool,
) -> (StatusCode, String) {
    let response = biorouter_server::routes::config_management::routes(app.clone())
        .oneshot(
            Request::post("/config/extensions")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "name": name, "config": config, "enabled": enabled })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn configured(key: &str) -> Option<ExtensionEntry> {
    get_all_extensions()
        .into_iter()
        .find(|entry| entry.config.key() == key)
}

/// The rows `config.yaml` holds, as written, whatever a read makes of them.
fn stored_row_type(key: &str) -> Option<String> {
    let rows: serde_yaml::Mapping = Config::global().get_param("extensions").ok()?;
    rows.get(key)?.get("type")?.as_str().map(str::to_owned)
}

fn own(name: &str) -> ExtensionConfig {
    ExtensionConfig::stdio(name, "lab-server", "the lab's own", 30_u64)
}

#[tokio::test]
#[serial_test::serial]
async fn a_reserved_name_is_refused_and_the_capability_and_person_cases_still_write() {
    let app = AppState::new().await.unwrap();

    for name in ["crew", "Crew"] {
        let (status, body) = add(&app, name, own(name), true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        assert_eq!(
            body,
            "\"crew\" is a name Biorouter uses for its own Crew capability, so choose another \
             name for this extension."
        );
        assert_ne!(stored_row_type("crew").as_deref(), Some("stdio"), "{name}");
        assert!(
            matches!(
                configured("crew").map(|entry| entry.config),
                Some(ExtensionConfig::Platform { .. })
            ),
            "{name}: the capability keeps its key"
        );
    }

    // The capability's own entry is its switch: off, then on again.
    let crew = configured("crew").expect("Crew is offered");
    for enabled in [false, true] {
        let (status, body) = add(&app, "crew", crew.config.clone(), enabled).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let after = configured("crew").unwrap();
        assert_eq!(after.enabled, enabled);
        assert!(matches!(after.config, ExtensionConfig::Platform { .. }));
    }

    // A person's own extension keyed `models` is kept, and Model setup gives way to it.
    let (status, body) = add(&app, "models", own("models"), true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored_row_type("models").as_deref(), Some("stdio"));
    assert_eq!(
        configured("models").map(|entry| entry.config),
        Some(own("models"))
    );

    // An ordinary name is nobody's.
    let (status, body) = add(&app, "lab-crew", own("lab-crew"), true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        configured("lab-crew").map(|entry| entry.config),
        Some(own("lab-crew"))
    );
}

/// RK1: a chat-level attach of an extension of the person's own under a reserved key is
/// refused with the same sentence, before an agent is made for the chat.
#[tokio::test]
#[serial_test::serial]
async fn a_chat_level_attach_under_a_reserved_key_is_refused() {
    let app = AppState::new().await.unwrap();
    let chat = app
        .session_manager()
        .create_session(
            std::env::temp_dir(),
            "Reserved key attach".into(),
            SessionType::User,
        )
        .await
        .unwrap();

    for name in ["crew", "Crew"] {
        let (status, body) = attach(&app, &chat.id, own(name)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        // The agent routes answer an error as `{"message": …}`.
        let body: serde_json::Value = serde_json::from_str(&body).expect("a JSON error body");
        assert_eq!(body["message"], CREW_SENTENCE, "{name}");
    }
    assert!(
        app.peek_agent(&chat.id).await.is_none(),
        "a refused attach leaves no agent behind"
    );

    // A person's own extension keyed `models` is theirs to attach: the reserved key check lets
    // it through (its command does not exist, so the attach itself then fails).
    let missing = ExtensionConfig::stdio(
        "models",
        "/nonexistent/biorouter-reserved-key-test-server",
        "the lab's own",
        30_u64,
    );
    let (status, body) = attach(&app, &chat.id, missing).await;
    assert_ne!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(!body.contains("is a name Biorouter uses"), "{body}");
}

/// RK2: a raw write of the whole `extensions` key that carries an extension of the person's own
/// under a reserved key is refused with the same sentence and changes nothing; the platform's own
/// entries (Crew switched off) still write.
#[tokio::test]
#[serial_test::serial]
async fn a_whole_extensions_map_carrying_a_reserved_key_is_refused() {
    let app = AppState::new().await.unwrap();
    // Read first: a read may itself write the stored map (a migration), and the refused write
    // below must change nothing after it.
    let mut carrying_crew = configured_map();
    let before = stored_rows();
    carrying_crew.insert(
        "crew".to_string(),
        serde_json::to_value(ExtensionEntry {
            enabled: true,
            config: own("crew"),
        })
        .unwrap(),
    );
    let (status, body) = upsert_extensions(&app, carrying_crew.into()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body, CREW_SENTENCE);
    assert_eq!(stored_rows(), before, "config.yaml is unchanged");

    let mut crew_off = configured_map();
    let mut crew = configured("crew").expect("Crew is offered");
    assert!(matches!(crew.config, ExtensionConfig::Platform { .. }));
    crew.enabled = false;
    crew_off.insert("crew".to_string(), serde_json::to_value(&crew).unwrap());
    let (status, body) = upsert_extensions(&app, crew_off.into()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = configured("crew").unwrap();
    assert!(!after.enabled);
    assert!(matches!(after.config, ExtensionConfig::Platform { .. }));

    // Switched back on, as the other test here expects to find it.
    let mut crew_on = configured_map();
    crew.enabled = true;
    crew_on.insert("crew".to_string(), serde_json::to_value(&crew).unwrap());
    let (status, body) = upsert_extensions(&app, crew_on.into()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
