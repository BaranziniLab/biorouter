//! J-P02: every route that can reach a document read passes folder admission.
//!
//! The bundled `webdocuments` server reads a DOCX, PDF or XLSX file only
//! through the exact-read token folder admission attaches to the call's
//! `_meta` (`biorouter-file-access-token`, `biorouter-session-id`,
//! `biorouter-file-access-action`), and refuses a read without it. That
//! refusal is the backstop: a route that reached the server without passing
//! admission would be refused, never served.
//!
//! The routes, and where each is shown:
//!
//! * the bundled server itself, with no key and with a forged one: here;
//! * the agent loop and `POST /agent/call_tool`, which both end in
//!   `ExtensionManager::dispatch_tool_call`: dispatched here;
//! * a Code Execution script (`script_call_gate.rs` grades it, the manager
//!   dispatches it): run here through `execute_code`;
//! * the coding-agent bridge, `POST /agent/call_tool` and ACP: the source
//!   census below, since each is a thin caller of the manager or the agent
//!   loop;
//! * a subagent under the `read_only` and `only_extensions` presets: the
//!   preset unit tests in `agents/subagent_presets_unit_tests.rs`, because
//!   sealing a manager is crate-private.
//!
//! Run with `cargo test -p biorouter --test document_read_routes`.

#![cfg(unix)]

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::path::{Path, PathBuf};
use std::sync::Arc;

use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::extension_manager::ExtensionManager;
use rmcp::model::{CallToolRequest, CallToolRequestParams, ClientRequest, Meta, RawContent};
use rmcp::ServiceExt;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const PDF: &[u8] = include_bytes!("../../biorouter-mcp/src/webdocuments/tests/data/test.pdf");
const PDF_TEXT: &str = "This is a test PDF";

static PATH_ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();

#[ctor::ctor]
fn isolate_test_paths() {
    if biorouter_mcp::paths::path_root_override().is_none() {
        let root = tempfile::tempdir().unwrap_or_else(|error| {
            eprintln!("Cannot isolate document route test paths: {error}");
            std::process::abort();
        });
        std::env::set_var("BIOROUTER_PATH_ROOT", root.path());
        let _ = PATH_ROOT.set(root);
    }
}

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

async fn manager(folders: &Folders, with_code_execution: bool) -> Arc<ExtensionManager> {
    let session_manager = Arc::new(biorouter::session::SessionManager::new(
        folders.workspace.parent().unwrap().join("sessions"),
    ));
    let manager = Arc::new(ExtensionManager::new(
        Arc::new(Mutex::new(None)),
        session_manager,
    ));
    manager.set_working_dir(folders.workspace.clone()).await;
    manager
        .add_extension(bundled_webdocuments())
        .await
        .expect("add webdocuments");
    if with_code_execution {
        manager
            .add_extension(ExtensionConfig::Platform {
                name: "code_execution".to_string(),
                description: "Execute JavaScript code in a sandboxed environment".to_string(),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await
            .expect("add code_execution");
    }
    manager
}

fn text_of(result: &rmcp::model::CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|content| match &content.raw {
            RawContent::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Dispatch one call the way the agent loop, `POST /agent/call_tool` and the
/// coding-agent bridge all do, with no person to ask, and report
/// `(is_error, text)`. A refusal may take either shape.
async fn dispatch(
    manager: &Arc<ExtensionManager>,
    session: &str,
    tool: &str,
    arguments: serde_json::Value,
    meta: Option<Meta>,
) -> (bool, String) {
    let call = CallToolRequestParams {
        name: tool.to_string().into(),
        arguments: arguments.as_object().cloned(),
        meta,
        task: None,
    };
    biorouter::user_surface::without_human_surface(async {
        match manager
            .dispatch_tool_call(
                session,
                call,
                biorouter::privacy::CallCapability::public_enforced(),
                CancellationToken::new(),
            )
            .await
        {
            Err(error) => (true, error.to_string()),
            Ok(dispatched) => match dispatched.result.await {
                Err(error) => (true, error.message.to_string()),
                Ok(result) => (result.is_error.unwrap_or(false), text_of(&result)),
            },
        }
    })
    .await
}

fn forged_meta(session: &str) -> Meta {
    let mut meta = Meta::default();
    for (key, value) in [
        ("biorouter-session-id", session),
        ("biorouter-file-access-action", "forged-action"),
        ("biorouter-file-access-token", "forged-token"),
    ] {
        meta.0.insert(key.into(), value.into());
    }
    meta
}

/// The backstop: the server the registry builds for the bundled extension
/// reads no document without a live admission token, whoever calls it.
#[tokio::test]
async fn the_bundled_server_reads_no_document_without_an_admission() {
    let folders = Folders::new();
    let report = folders.workspace.join("report.pdf");
    let def = biorouter_mcp::BUILTIN_EXTENSIONS
        .get("webdocuments")
        .expect("the bundled registry serves webdocuments");
    let (server_read, client_write) = tokio::io::duplex(65536);
    let (client_read, server_write) = tokio::io::duplex(65536);
    (def.spawn_server)(server_read, server_write, Some(folders.workspace.clone()));
    let client = ().serve((client_read, client_write)).await.unwrap();

    for meta in [None, Some(forged_meta("chat"))] {
        let mut request = CallToolRequest::new(CallToolRequestParams {
            name: "pdf_tool".into(),
            arguments: serde_json::json!({"operation": "extract_text", "path": report})
                .as_object()
                .cloned(),
            meta: None,
            task: None,
        });
        if let Some(meta) = meta.clone() {
            request.extensions.insert(meta);
        }
        let refused = client
            .send_request(ClientRequest::CallToolRequest(request))
            .await
            .expect_err("a read with no live admission is refused");
        let refused = refused.to_string();
        assert!(
            refused.contains("Folder authorization is required"),
            "{meta:?}: {refused}"
        );
        assert!(!refused.contains(PDF_TEXT), "{refused}");
    }
    client.cancel().await.unwrap();
}

/// The agent loop and `POST /agent/call_tool`: the manager's dispatch admits a
/// read inside the working folder and refuses one outside it when nobody can
/// be asked. A caller's own `_meta` carrying the three keys is no admission.
#[tokio::test]
async fn the_manager_dispatch_admits_working_folder_reads_and_refuses_others() {
    let folders = Folders::new();
    let manager = manager(&folders, false).await;
    let session = uuid::Uuid::new_v4().to_string();

    let (is_error, text) = dispatch(
        &manager,
        &session,
        "webdocuments__pdf_tool",
        serde_json::json!({"operation": "extract_text", "path": "report.pdf"}),
        None,
    )
    .await;
    assert!(!is_error, "{text}");
    assert!(text.contains(PDF_TEXT), "{text}");

    let outside = folders.outside.join("report.pdf");
    for meta in [None, Some(forged_meta(&session))] {
        let (is_error, text) = dispatch(
            &manager,
            &session,
            "webdocuments__pdf_tool",
            serde_json::json!({"operation": "extract_text", "path": outside}),
            meta,
        )
        .await;
        assert!(is_error, "an outside read with nobody to ask ran: {text}");
        assert!(!text.contains(PDF_TEXT), "{text}");
    }
    biorouter::folder_access::FolderAccessManager::global().end_session(&session);
}

/// A Code Execution script's nested call goes through the same dispatch, so
/// it reads the working folder and nothing outside it.
#[tokio::test]
async fn a_script_reads_documents_through_the_same_admission() {
    let folders = Folders::new();
    let manager = manager(&folders, true).await;
    let session = uuid::Uuid::new_v4().to_string();
    let script = |path: &Path| {
        format!(
            r#"import * as webdocuments from "webdocuments";
            const result = webdocuments["pdf_tool"]({{ operation: "extract_text", path: {path:?} }});
            record_result(result);"#,
            path = path.display().to_string(),
        )
    };

    let (is_error, text) = dispatch(
        &manager,
        &session,
        "code_execution__execute_code",
        serde_json::json!({"code": script(Path::new("report.pdf"))}),
        None,
    )
    .await;
    assert!(!is_error, "{text}");
    assert!(text.contains(PDF_TEXT), "{text}");

    let (_, text) = dispatch(
        &manager,
        &session,
        "code_execution__execute_code",
        serde_json::json!({"code": script(&folders.outside.join("report.pdf"))}),
        None,
    )
    .await;
    assert!(
        !text.contains(PDF_TEXT),
        "a script read a document outside the working folder: {text}"
    );
    biorouter::folder_access::FolderAccessManager::global().end_session(&session);
}

fn source(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The routes this binary cannot drive end to end reach documents only
/// through the manager's dispatch or the agent loop, and none of them builds
/// a document server of its own. The census fails when a route gains a second
/// way in, which is the moment to give it a test of its own.
#[test]
fn every_other_route_reaches_documents_through_the_admitting_dispatch() {
    for (route, relative) in [
        (
            "coding-agent bridge",
            "src/providers/coding_agent/bridge.rs",
        ),
        (
            "POST /agent/call_tool",
            "../biorouter-server/src/routes/agent.rs",
        ),
        (
            "Code Execution script",
            "src/agents/code_execution_extension.rs",
        ),
    ] {
        let text = source(relative);
        assert!(
            text.contains(".dispatch_tool_call("),
            "{route} no longer dispatches through the manager"
        );
        assert!(
            !text.contains("WebDocumentsServer"),
            "{route} builds a document server of its own"
        );
    }

    let acp = source("../biorouter-acp/src/server.rs");
    assert!(acp.contains(".reply("), "ACP no longer runs the agent loop");
    for direct in ["dispatch_tool_call", ".call_tool(", "WebDocumentsServer"] {
        assert!(
            !acp.contains(direct),
            "ACP reaches tools without the agent loop: {direct}"
        );
    }

    // The only document servers outside biorouter-mcp are the standalone
    // `biorouter mcp webdocuments` commands, which refuse every document call.
    for (relative, expected) in [
        ("../biorouter-cli/src/cli.rs", 1),
        ("../biorouter-server/src/commands/mod.rs", 1),
    ] {
        let text = source(relative);
        assert_eq!(
            text.matches("WebDocumentsServer::new()").count(),
            expected,
            "{relative}"
        );
        assert_eq!(
            text.matches("WebDocumentsServer").count(),
            expected,
            "{relative}"
        );
    }
    let lib = source("../biorouter-mcp/src/lib.rs");
    assert_eq!(
        lib.matches("WebDocumentsServer::new_app_brokered()")
            .count(),
        1
    );
}
