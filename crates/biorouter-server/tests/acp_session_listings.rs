#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use biorouter::{
    conversation::message::Message,
    privacy::SessionClassification,
    session::{AcpOrigin, SessionType},
};
use biorouter_server::{routes::session, state::AppState};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const USER_KEY: &str = "acp-listing-test-key";

async fn get(app: &Router, uri: &str, desktop: bool) -> Value {
    let mut request = Request::builder().uri(uri);
    if desktop {
        request = request.header("X-User-Action", USER_KEY);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn listings_partition_used_chats_before_paging_and_count_only_visible_rows() {
    biorouter_server::auth::install_user_action_digest(Some(Sha256::digest(USER_KEY).into()));
    let state = AppState::new().await.unwrap();
    let manager = state.session_manager();
    let folder = std::env::temp_dir();
    let regular = manager
        .create_session(folder.clone(), "ACP Session".into(), SessionType::User)
        .await
        .unwrap();
    let message = Message::user().with_text("Question");
    manager.add_message(&regular.id, &message).await.unwrap();
    for project in ["one", "two", "empty", "private"] {
        let session = manager
            .create_acp_session(
                folder.clone(),
                "ACP Session".into(),
                AcpOrigin {
                    client: "Explorer".into(),
                    project_id: Some(project.into()),
                    project_name: Some(format!("Graph {project}")),
                },
            )
            .await
            .unwrap();
        if project != "empty" {
            manager.add_message(&session.id, &message).await.unwrap();
            manager.set_acp_title(&session.id, "Renamed").await.unwrap();
        }
        if project == "private" {
            manager
                .update(&session.id)
                .raise_privacy(SessionClassification::Private, "test")
                .apply()
                .await
                .unwrap();
        }
    }

    let app = session::routes(state);
    for path in ["/sessions", "/sessions/sidebar"] {
        let all = get(&app, path, false).await;
        assert_eq!(all["sessions"].as_array().unwrap().len(), 3);
        assert!(all.get("total").is_none());

        let ordinary = get(&app, &format!("{path}?origin=regular&limit=1"), false).await;
        assert_eq!(ordinary["total"], 1);
        assert_eq!(ordinary["has_more"], false);
        assert_eq!(ordinary["sessions"][0]["id"], regular.id);
        assert!(ordinary["sessions"][0].get("acp").is_none());

        let uri = format!("{path}?origin=acp&limit=1");
        let first = get(&app, &uri, false).await;
        assert_eq!(first["total"], 2);
        assert_eq!(first["has_more"], true);
        let cursor = first["next_cursor"].as_str().unwrap();
        let last = get(&app, &format!("{uri}&cursor={cursor}"), false).await;
        assert_eq!(last["total"], 2);
        assert_eq!(last["has_more"], false);
        let mut projects = Vec::new();
        for page in [&first, &last] {
            assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
            assert_eq!(page["sessions"][0]["name"], "Renamed");
            assert_eq!(page["sessions"][0]["user_set_name"], true);
            let origin = &page["sessions"][0]["acp"];
            assert_eq!(origin["client"], "Explorer");
            let id = origin["project_id"].as_str().unwrap();
            assert_eq!(origin["project_name"], format!("Graph {id}"));
            projects.push(id);
        }
        projects.sort_unstable();
        assert_eq!(projects, ["one", "two"]);

        let desktop = get(&app, &format!("{path}?origin=acp"), true).await;
        assert_eq!(desktop["total"], 3);
        assert_eq!(desktop["sessions"].as_array().unwrap().len(), 3);
    }
}
