//! The existing authenticated API serves discovery. The existing turn log owns ordering,
//! message roles and the lifetime of real decision cards even if a surface reuses a card ID.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    middleware,
};
use biorouter::conversation::message::{Message, MessageContent, TokenState};
use biorouter_mcp::a2ui::{CATALOG_ID, CATALOG_JSON, MIME};
use biorouter_server::{
    auth::check_token,
    routes::{
        self,
        reply::{ActionRequiredEnding, MessageEvent},
    },
    state::AppState,
    turn_stream::{ReaderEvent, StreamReader, TurnStream},
};
use serde_json::{json, Value};
use tower::ServiceExt;

const SECRET: &str = "synthetic-daemon-key";

#[tokio::test]
async fn only_authenticated_clients_can_discover_the_built_in_catalog() {
    let state = AppState::new().await.unwrap();
    let app = routes::configure(state, SECRET.into()).layer(middleware::from_fn_with_state(
        SECRET.to_string(),
        check_token,
    ));
    for key in [None, Some("wrong")] {
        let mut request = Request::get("/a2ui");
        if let Some(key) = key {
            request = request.header("X-Secret-Key", key);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    let request = Request::get("/a2ui")
        .header("X-Secret-Key", SECRET)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let discovery: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        discovery,
        json!({
            "a2uiAgentCapabilities": {
                "1.0": {"supportedCatalogIds": [CATALOG_ID], "acceptsInlineCatalogs": false}
            },
            "catalog": serde_json::from_str::<Value>(CATALOG_JSON).unwrap(),
            "mimeType": MIME,
        })
    );
    assert_eq!(discovery["catalog"]["catalogId"], CATALOG_ID);
    assert_eq!(discovery["catalog"]["protocolVersion"], "1.0");

    let action = json!({
        "version": "1.0",
        "action": {
            "name": "answer", "surfaceId": "form", "sourceComponentId": "root",
            "timestamp": "2026-01-01T00:00:00Z", "context": {"choice": "blue"}
        }
    });
    for (path, body, expected) in [
        ("/a2ui", action.clone(), StatusCode::METHOD_NOT_ALLOWED),
        (
            "/action-required/elicitation",
            action.clone(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "/action-required/tool-confirmation",
            action.clone(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "/action-required/elicitation",
            json!({"session_id": "chat", "id": "form", "data": action}),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let request = Request::post(path)
            .header("X-Secret-Key", SECRET)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected, "{path}");
    }
}

#[test]
fn discovery_is_a_documented_read_only_operation() {
    let schema: Value =
        serde_json::from_str(&biorouter_server::openapi::generate_schema()).unwrap();
    let path = &schema["paths"]["/a2ui"];
    assert!(path.get("post").is_none());
    assert_eq!(path["get"]["security"], json!([{"api_key": []}]));
    let body = &path["get"]["responses"]["200"]["content"]["application/json"]["schema"];
    assert_eq!(body["$ref"], "#/components/schemas/A2uiDiscovery");
    let properties = &schema["components"]["schemas"]["A2uiDiscovery"]["properties"];
    for name in ["a2uiAgentCapabilities", "catalog", "mimeType"] {
        assert!(properties.get(name).is_some(), "{name}");
    }
}

async fn next(reader: &mut StreamReader, replay: bool) -> Value {
    let ReaderEvent::Frame(frame, from_replay) = reader.recv().await else {
        panic!("expected a message frame");
    };
    assert_eq!(from_replay, replay);
    let sse = if replay {
        frame.replay_sse()
    } else {
        frame.live_sse()
    };
    let value: Value = serde_json::from_str(sse.strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(value["turn_id"], "turn-a");
    assert_eq!(value.get("replay").is_some(), replay);
    value
}

#[tokio::test]
async fn surface_ids_never_control_card_lifetime_or_change_a_message_role() {
    let stream = TurnStream::new("chat", "turn-a");
    let mut live = stream.attach(0);
    let surface = json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": "shared", "catalogId": CATALOG_ID,
            "components": [{"id": "root", "component": "Text", "text": "Example"}]
        }
    });
    let text = format!("Before\n```a2ui\n{surface}\n```\nAfter");
    let messages = [
        Message::assistant().with_id("answer").with_text(&text),
        Message::user().with_id("quoted").with_text(&text),
        Message::assistant()
            .with_content(MessageContent::action_required(
                "shared",
                "synthetic".into(),
                Default::default(),
                None,
            ))
            .user_only(),
    ];
    for message in &messages {
        stream.publish(&MessageEvent::Message {
            message: message.clone(),
            token_state: TokenState::default(),
        });
    }
    for message in &messages {
        let frame = next(&mut live, false).await;
        assert_eq!(frame["message"], serde_json::to_value(message).unwrap());
    }
    stream.publish(&MessageEvent::ActionRequiredEnded {
        id: "shared".into(),
        ending: ActionRequiredEnding::Dismissed,
    });
    stream.publish(&MessageEvent::Finish {
        turn_id: None,
        reason: "stop".into(),
        token_state: TokenState::default(),
    });
    stream.close();

    for endings in [true, false] {
        let mut reader = stream.attach_for(0, endings);
        for (seq, role) in ["assistant", "user"].iter().enumerate() {
            let frame = next(&mut reader, true).await;
            assert_eq!(frame["seq"], seq);
            let message = &frame["message"];
            assert_eq!(message["role"], *role);
            assert_eq!(message["content"][0]["type"], "text");
            assert_eq!(message["content"][0]["text"], text);
        }
        if endings {
            assert_eq!(next(&mut reader, true).await["type"], "ActionRequiredEnded");
        }
        assert_eq!(next(&mut reader, true).await["type"], "Finish");
        assert!(matches!(reader.recv().await, ReaderEvent::Closed));
    }
}
