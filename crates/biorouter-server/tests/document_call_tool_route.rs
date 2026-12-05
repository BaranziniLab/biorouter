//! J-P02: `POST /agent/call_tool` reaches a document only through folder
//! admission, driven through the real handler.
//!
//! The route dispatches with no agent loop above it and nobody to ask. The
//! bundled document server reads a file only when folder admission has put
//! its three keys in the call's `_meta` (`biorouter-file-access-token`,
//! `biorouter-session-id` and `biorouter-file-access-action`) with a live
//! token, and refuses a read without them, so a document's text coming back
//! from the route is those keys arriving. A read outside the working folder
//! is refused with folder admission's own sentence, whether or not the
//! request body carries a `_meta` of the caller's, and PDF image extraction
//! is held to the same rule as a text read.
//!
//! Run with `cargo test -p biorouter-server --test document_call_tool_route`.
#![cfg(unix)]

// Redirects this binary's Biorouter data/config/state dirs at a throwaway root
// before `main`, so nothing here can open the developer's real `sessions.db`.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::path::PathBuf;
use std::sync::Arc;

use axum::{body::Body, http::Request, http::StatusCode, Router};
use biorouter::agents::extension::ExtensionConfig;
use biorouter::session::session_manager::SessionType;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

const PDF: &[u8] = include_bytes!("../../biorouter-mcp/src/webdocuments/tests/data/test.pdf");
const PDF_TEXT: &str = "This is a test PDF";
/// The first words of every folder admission refusal.
const NOT_ADMITTED: &str = "Folder authorization required";
const PDF_TOOL: &str = "webdocuments__pdf_tool";

/// A working folder and a folder outside it, each holding the same PDF.
struct Folders {
    _temporary: tempfile::TempDir,
    workspace: PathBuf,
    outside: PathBuf,
}

impl Folders {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let base = temporary.path().canonicalize().unwrap();
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        for folder in [&workspace, &outside] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("report.pdf"), PDF).unwrap();
        }
        Self {
            _temporary: temporary,
            workspace,
            outside,
        }
    }
}

fn bundled_webdocuments() -> ExtensionConfig {
    ExtensionConfig::Builtin {
        name: "webdocuments".to_string(),
        description: String::new(),
        display_name: None,
        timeout: Some(300),
        bundled: Some(true),
        available_tools: vec![],
    }
}

/// Send one request to the route and return `(status, body)`.
async fn call_tool(app: &Router, payload: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/agent/call_tool")
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn body_text(body: &Value) -> String {
    body["content"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// The three keys, forged by the caller rather than minted by admission.
fn forged_meta(session: &str) -> Value {
    json!({
        "biorouter-file-access-token": "forged-token",
        "biorouter-session-id": session,
        "biorouter-file-access-action": "forged-action",
    })
}

#[tokio::test]
async fn the_route_reads_documents_only_through_folder_admission() {
    let folders = Folders::new();
    let state = AppState::new().await.expect("app state");
    let session = state
        .session_manager()
        .create_session(
            folders.workspace.clone(),
            "document route".to_string(),
            SessionType::User,
        )
        .await
        .unwrap();
    let agent = state.get_agent(session.id.clone()).await.unwrap();
    agent
        .extension_manager
        .set_working_dir(folders.workspace.clone())
        .await;
    agent
        .extension_manager
        .add_extension(bundled_webdocuments())
        .await
        .expect("add webdocuments");
    let app = biorouter_server::routes::agent::routes(Arc::clone(&state));

    // Inside the working folder: admitted, so the keys arrived and the text
    // came back.
    let (status, body) = call_tool(
        &app,
        json!({
            "session_id": session.id,
            "name": PDF_TOOL,
            "arguments": {"operation": "extract_text", "path": "report.pdf"},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["is_error"], json!(false), "{body}");
    assert!(body_text(&body).contains(PDF_TEXT), "{body}");

    // Image extraction inside the working folder is admitted the same way:
    // the PDF was opened, whatever it holds.
    let (status, body) = call_tool(
        &app,
        json!({
            "session_id": session.id,
            "name": PDF_TOOL,
            "arguments": {"operation": "extract_images", "path": "report.pdf"},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["is_error"], json!(false), "{body}");
    let text = body_text(&body);
    assert!(
        text.contains("Saved image to:") || text.contains("No images found"),
        "{text}"
    );

    // Outside it nobody can be asked, so both operations are refused, and a
    // caller's own `_meta` in the body is no admission.
    let report = folders.outside.join("report.pdf");
    for operation in ["extract_text", "extract_images"] {
        for meta in [None, Some(forged_meta(&session.id))] {
            let mut payload = json!({
                "session_id": session.id,
                "name": PDF_TOOL,
                "arguments": {"operation": operation, "path": report},
            });
            if let Some(meta) = &meta {
                payload["_meta"] = meta.clone();
            }
            let (status, body) = call_tool(&app, payload).await;
            assert_eq!(status, StatusCode::OK, "{operation} {meta:?}: {body}");
            assert_eq!(
                body["is_error"],
                json!(true),
                "{operation} {meta:?}: an outside read with nobody to ask ran: {body}"
            );
            let text = body_text(&body);
            assert!(text.contains(NOT_ADMITTED), "{operation} {meta:?}: {text}");
            assert!(!text.contains(PDF_TEXT), "{operation} {meta:?}: {text}");
            assert!(
                !text.contains("Saved image to:"),
                "{operation} {meta:?}: {text}"
            );
        }
    }
    biorouter::folder_access::FolderAccessManager::global().end_session(&session.id);
}
