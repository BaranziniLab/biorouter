//! `POST /config/extensions` (the desktop's Add custom extension dialog, and every other door
//! that adds or updates one extension) refuses an extension of the person's own under a key
//! Biorouter keeps for one of its own capabilities. Before, the write was kept in `config.yaml`,
//! answered "Added extension crew", and the next read dropped it, so the extension never loaded.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::agents::ExtensionConfig;
use biorouter::config::extensions::get_all_extensions;
use biorouter::config::{Config, ExtensionEntry};
use biorouter_server::state::AppState;
use std::sync::Arc;
use tower::ServiceExt;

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
