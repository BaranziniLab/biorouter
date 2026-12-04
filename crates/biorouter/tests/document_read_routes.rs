//! J-P02: every route that can reach a document read passes folder admission,
//! and every route that grades a call asks before a document write.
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
//! * the agent loop, which ends in `ExtensionManager::dispatch_tool_call`:
//!   dispatched here, inside `without_human_surface` with
//!   `CallCapability::public_enforced()`, as [`dispatch`] calls it;
//! * `POST /agent/call_tool`, census only: it lives in `biorouter-server`,
//!   which this binary cannot drive. The census pins its handler building the
//!   call with no `_meta` of the caller's and `dispatch_direct_tool` handing
//!   that call, unchanged, to the same dispatch the same way, so the manager
//!   test is that route's behaviour; and its background form being judged by
//!   the script gate before that dispatch. A behavioural test of the route
//!   belongs in `biorouter-server`'s own tests;
//! * a Code Execution script with no judge above it, the shape
//!   `POST /agent/call_tool` gives one: run here through `execute_code`;
//! * the coding-agent bridge: driven here through `BridgeGrant::call`, with
//!   the manager as its dispatcher and a forged `_meta` on the child's call;
//! * a subagent under the `read_only` and `only_extensions` presets: the
//!   preset unit tests in `agents/subagent_presets_unit_tests.rs`, because
//!   sealing a manager is crate-private; a subagent's document write is put to
//!   the agent that started it, which escalates it: asked here through
//!   `DelegationPolicy::ask_ancestor`;
//! * ACP: the census below only (it runs the agent loop and calls no tool
//!   itself). A behavioural ACP test belongs in `biorouter-acp`'s own tests.
//!
//! The census also holds the backstop's two premises across every crate's
//! source: only folder admission mints a document read token, and only the
//! MCP client writes the three `_meta` keys, so no route can attach its own.
//!
//! Writes: the permission check the agent loop, its subagents' delegation, the
//! bridge and the Code Execution script gate all run asks before every
//! document write in every mode that runs tools, and refuses an operation it
//! does not know: shown here for the shared inspector and the bridge, and for
//! the script gate in `permission/tool_risk.rs`'s unit tests (the gate is
//! crate-private).
//!
//! Run with `cargo test -p biorouter --test document_read_routes`.

#![cfg(unix)]

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use biorouter::agents::approval_relay::{AskClass, DelegatedVerdict, DelegationPolicy};
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::extension_manager::ExtensionManager;
use biorouter::agents::{Agent, AgentConfig};
use biorouter::config::permission::PermissionLevel;
use biorouter::config::{BioRouterMode, PermissionManager};
use biorouter::conversation::message::ToolRequest;
use biorouter::conversation::Conversation;
use biorouter::hooks::{HooksConfig, HooksManager};
use biorouter::managed::ManagedPolicy;
use biorouter::permission::{PermissionInspector, SmartApproveConfig, ToolRiskRegistry};
use biorouter::privacy::CallCapability;
use biorouter::providers::coding_agent::bridge::{BridgeGrant, BridgeToolDispatch};
use biorouter::session::Session;
use biorouter::tool_inspection::ToolInspectionManager;
use rmcp::model::{CallToolRequest, CallToolRequestParams, ClientRequest, Meta, RawContent, Tool};
use rmcp::ServiceExt;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const PDF: &[u8] = include_bytes!("../../biorouter-mcp/src/webdocuments/tests/data/test.pdf");
const PDF_TEXT: &str = "This is a test PDF";
/// The first words of every folder admission refusal
/// (`folder_access::authorization_required`).
const NOT_ADMITTED: &str = "Folder authorization required";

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
                CallCapability::public_enforced(),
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
            meta.clone(),
        )
        .await;
        assert!(is_error, "an outside read with nobody to ask ran: {text}");
        assert!(text.contains(NOT_ADMITTED), "{meta:?}: {text}");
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

    // The nested call's refusal fails the script, and the script's error is
    // folder admission's own sentence, not some other failure.
    let (is_error, text) = dispatch(
        &manager,
        &session,
        "code_execution__execute_code",
        serde_json::json!({"code": script(&folders.outside.join("report.pdf"))}),
        None,
    )
    .await;
    assert!(
        is_error,
        "a script's refused document read must fail the script: {text}"
    );
    assert!(text.contains(NOT_ADMITTED), "{text}");
    assert!(
        !text.contains(PDF_TEXT),
        "a script read a document outside the working folder: {text}"
    );
    biorouter::folder_access::FolderAccessManager::global().end_session(&session);
}

/// The permission check every graded route shares: the agent loop's own
/// inspector stack, which a subagent's delegated ask is also put to (in the
/// ancestor's own mode, `approval_relay::DelegationPolicy::ask_ancestor`), and
/// which the bridge and the script gate run on each call.
fn permission_check(permissions: &Arc<PermissionManager>) -> ToolInspectionManager {
    let mut inspections = ToolInspectionManager::new();
    inspections.add_inspector(Box::new(PermissionInspector::with_smart_config(
        Arc::new(ToolRiskRegistry::new()),
        Arc::clone(permissions),
        Arc::new(ManagedPolicy::empty()),
        Arc::new(Mutex::new(None)),
        SmartApproveConfig::default(),
    )));
    inspections
}

fn tool_request(id: &str, tool: &str, arguments: serde_json::Value) -> ToolRequest {
    ToolRequest {
        id: id.to_string(),
        tool_call: Ok(CallToolRequestParams {
            name: tool.to_string().into(),
            arguments: arguments.as_object().cloned(),
            meta: None,
            task: None,
        }),
        metadata: None,
        tool_meta: None,
    }
}

fn ids(requests: &[ToolRequest]) -> BTreeSet<String> {
    requests.iter().map(|request| request.id.clone()).collect()
}

fn numbered(prefix: &str, count: usize) -> BTreeSet<String> {
    (0..count)
        .map(|index| format!("{prefix}-{index}"))
        .collect()
}

const DOCUMENT_TOOLS: [&str; 3] = [
    "webdocuments__docx_tool",
    "webdocuments__pdf_tool",
    "webdocuments__xlsx_tool",
];

/// Every document write the three tools have.
const DOCUMENT_WRITES: [(&str, &str); 4] = [
    ("webdocuments__docx_tool", "update_doc"),
    ("webdocuments__pdf_tool", "extract_images"),
    ("webdocuments__xlsx_tool", "update_cell"),
    ("webdocuments__xlsx_tool", "save"),
];

/// A person who set the document tools to always allow, so the only thing
/// left that can ask is the document rule itself.
fn always_allowing_document_tools(config: &Path) -> Arc<PermissionManager> {
    let permissions = Arc::new(PermissionManager::new(config.to_path_buf()));
    for tool in DOCUMENT_TOOLS {
        permissions.update_user_permission(tool, PermissionLevel::AlwaysAllow);
    }
    permissions
}

/// Every document write is put to a person in every mode that runs tools,
/// even with the tool set to always allow, and an operation the check does not
/// know, a missing one or one of the wrong type is refused. A read is not held
/// back. Chat mode runs no tools at all.
///
/// The write's ask is one an ancestor agent may be consulted on
/// ([`AskClass::Delegable`]); what the ancestor then answers is
/// [`a_subagents_document_write_is_escalated_past_the_agent_that_started_it`].
#[tokio::test]
async fn the_permission_check_asks_before_every_document_write_in_every_mode() {
    let config = tempfile::tempdir().unwrap();
    let inspections = permission_check(&always_allowing_document_tools(config.path()));
    let session = Session::default();

    let writes = DOCUMENT_WRITES;
    let unknown = [
        serde_json::json!({"path": "report.pdf", "operation": "render"}),
        serde_json::json!({"path": "report.pdf", "operation": "EXTRACT_TEXT"}),
        serde_json::json!({"path": "report.pdf"}),
        serde_json::json!({"path": "report.pdf", "operation": 7}),
    ];
    let mut requests = Vec::new();
    for (index, (tool, operation)) in writes.iter().enumerate() {
        requests.push(tool_request(
            &format!("write-{index}"),
            tool,
            serde_json::json!({"path": "report", "operation": operation}),
        ));
    }
    for (index, arguments) in unknown.iter().enumerate() {
        requests.push(tool_request(
            &format!("unknown-{index}"),
            "webdocuments__pdf_tool",
            arguments.clone(),
        ));
    }
    requests.push(tool_request(
        "read",
        "webdocuments__pdf_tool",
        serde_json::json!({"path": "report.pdf", "operation": "extract_text"}),
    ));

    for mode in [
        BioRouterMode::Auto,
        BioRouterMode::Approve,
        BioRouterMode::SmartApprove,
    ] {
        let results = inspections
            .inspect_tools(&requests, &[], mode, &session)
            .await
            .expect("the permission check runs");
        let decision = inspections
            .process_inspection_results_with_permission_inspector(&requests, &results)
            .expect("a permission decision");
        assert_eq!(
            ids(&decision.needs_approval),
            numbered("write", writes.len()),
            "{mode:?}"
        );
        assert_eq!(
            ids(&decision.denied),
            numbered("unknown", unknown.len()),
            "{mode:?}"
        );
        assert_eq!(
            ids(&decision.approved),
            BTreeSet::from(["read".to_string()]),
            "{mode:?}"
        );
        for index in 0..writes.len() {
            assert_eq!(
                DelegationPolicy::class_of(&format!("write-{index}"), &results),
                AskClass::Delegable,
                "{mode:?}"
            );
        }
    }
}

/// A subagent's document write is put to the agent that started it
/// (`DelegationPolicy::ask_ancestor`), which answers with its own check in its
/// own mode, always Auto for a chat that delegates. That check holds no
/// approval for a document write even with the tools set to always allow, so
/// the ask is escalated towards a person and no agent decides it. The same
/// ancestor refuses an operation it does not know and, in Auto mode, grants a
/// read, which shows its own check is the one consulted.
#[tokio::test]
async fn a_subagents_document_write_is_escalated_past_the_agent_that_started_it() {
    let folders = Folders::new();
    let config = tempfile::tempdir().unwrap();
    let permissions = always_allowing_document_tools(config.path());
    let sessions = Arc::new(biorouter::session::SessionManager::new(
        config.path().join("sessions"),
    ));
    let child = Session {
        working_dir: folders.workspace.clone(),
        ..Session::default()
    };

    for mode in [
        BioRouterMode::Auto,
        BioRouterMode::Approve,
        BioRouterMode::SmartApprove,
    ] {
        let ancestor = Agent::with_config(
            AgentConfig::new(Arc::clone(&sessions), Arc::clone(&permissions), None, mode)
                .with_project_hooks(false),
        );
        for (index, (tool, operation)) in DOCUMENT_WRITES.iter().enumerate() {
            let write = tool_request(
                &format!("write-{index}"),
                tool,
                serde_json::json!({"path": "report", "operation": operation}),
            );
            let verdict =
                DelegationPolicy::ask_ancestor(&ancestor, &write, &child, AskClass::Delegable)
                    .await;
            assert!(
                matches!(verdict, DelegatedVerdict::Escalate(_)),
                "{mode:?}: the agent that started a subagent decided its {tool} {operation}: {verdict:?}"
            );
            assert_eq!(DelegationPolicy::agent_decision(&verdict), None, "{mode:?}");
        }

        let unknown = tool_request(
            "unknown",
            "webdocuments__pdf_tool",
            serde_json::json!({"path": "report.pdf", "operation": "render"}),
        );
        let verdict =
            DelegationPolicy::ask_ancestor(&ancestor, &unknown, &child, AskClass::Delegable).await;
        assert!(
            matches!(verdict, DelegatedVerdict::Refuse(_)),
            "{mode:?}: {verdict:?}"
        );

        if mode == BioRouterMode::Auto {
            let read = tool_request(
                "read",
                "webdocuments__pdf_tool",
                serde_json::json!({"path": "report.pdf", "operation": "extract_text"}),
            );
            let verdict =
                DelegationPolicy::ask_ancestor(&ancestor, &read, &child, AskClass::Delegable).await;
            assert!(
                matches!(verdict, DelegatedVerdict::Grant(_)),
                "an Auto-mode ancestor that always allows the tool refused its read: {verdict:?}"
            );
        }
    }
}

/// Run one call through the coding-agent bridge the way its HTTP route does
/// (`BridgeGrant::call`), with nobody to ask, and report `(is_error, text)`.
async fn bridged(
    bridge: &BridgeGrant,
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
        match bridge.call(call).await {
            Err(error) => (true, error),
            Ok(result) => (result.is_error.unwrap_or(false), text_of(&result)),
        }
    })
    .await
}

/// The coding-agent bridge, driven: a child's read in the working folder is
/// admitted, a read outside it is refused by folder admission whatever `_meta`
/// the child sends, a write is put to a person (and not run, with nobody to
/// ask) although the person always allows the tool and the chat is in Auto
/// mode, and an operation the check does not know is refused.
#[tokio::test]
async fn the_coding_agent_bridge_admits_reads_and_puts_writes_to_a_person() {
    let folders = Folders::new();
    let manager = manager(&folders, false).await;
    let config = tempfile::tempdir().unwrap();
    let session_id = uuid::Uuid::new_v4().to_string();
    let mut session = Session::default();
    session.id = session_id.clone();
    session.working_dir = folders.workspace.clone();
    let dispatcher: Arc<dyn BridgeToolDispatch> = manager.clone();
    let granted: Vec<Tool> = DOCUMENT_TOOLS
        .iter()
        .map(|name| {
            Tool::new(
                name.to_string(),
                String::new(),
                Arc::new(serde_json::Map::new()),
            )
        })
        .collect();
    let bridge = BridgeGrant::new(
        session,
        BioRouterMode::Auto,
        dispatcher,
        Arc::new(permission_check(&always_allowing_document_tools(
            config.path(),
        ))),
        CallCapability::public_enforced(),
        granted,
        Conversation::empty(),
        None,
        Arc::new(HooksManager::with_config(
            HooksConfig::default(),
            false,
            Arc::new(Mutex::new(None)),
        )),
        None,
        Arc::new(ToolRiskRegistry::new()),
    );

    let (is_error, text) = bridged(
        &bridge,
        "webdocuments__pdf_tool",
        serde_json::json!({"operation": "extract_text", "path": "report.pdf"}),
        None,
    )
    .await;
    assert!(!is_error, "{text}");
    assert!(text.contains(PDF_TEXT), "{text}");

    let outside = folders.outside.join("report.pdf");
    for meta in [None, Some(forged_meta(&session_id))] {
        let (is_error, text) = bridged(
            &bridge,
            "webdocuments__pdf_tool",
            serde_json::json!({"operation": "extract_text", "path": outside}),
            meta.clone(),
        )
        .await;
        assert!(is_error, "{meta:?}: a bridged outside read ran: {text}");
        assert!(text.contains(NOT_ADMITTED), "{meta:?}: {text}");
        assert!(!text.contains(PDF_TEXT), "{text}");
    }

    let written = folders.workspace.join("notes.docx");
    let (is_error, text) = bridged(
        &bridge,
        "webdocuments__docx_tool",
        serde_json::json!({"operation": "update_doc", "path": "notes.docx", "content": "x"}),
        None,
    )
    .await;
    assert!(is_error, "a bridged document write ran unasked: {text}");
    assert!(text.contains("needed a person's approval"), "{text}");
    assert!(!written.exists(), "the refused write still wrote");

    let (is_error, text) = bridged(
        &bridge,
        "webdocuments__pdf_tool",
        serde_json::json!({"operation": "render", "path": "report.pdf"}),
        None,
    )
    .await;
    assert!(is_error, "an unknown document operation ran: {text}");
    assert!(text.contains("was denied"), "{text}");
    biorouter::folder_access::FolderAccessManager::global().end_session(&session_id);
}

fn source(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Every Rust file under `crates/<member>/src`, as its path relative to
/// `crates/` and its text. Test binaries under `crates/<member>/tests` are not
/// routes and are left out.
fn workspace_sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, crates: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, crates, out);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let relative = path
                    .strip_prefix(crates)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                out.push((relative, text));
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates folder")
        .to_path_buf();
    let mut members: Vec<PathBuf> = std::fs::read_dir(&crates)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    members.sort();
    let mut out = Vec::new();
    for member in members {
        let src = member.join("src");
        if src.is_dir() {
            walk(&src, &crates, &mut out);
        }
    }
    assert!(
        out.iter()
            .any(|(relative, _)| relative == "biorouter/src/folder_access.rs"),
        "the walk found no source"
    );
    out
}

/// The files, relative to `crates/`, whose text contains `needle`.
fn files_naming(sources: &[(String, String)], needle: &str) -> BTreeSet<String> {
    sources
        .iter()
        .filter(|(_, text)| text.contains(needle))
        .map(|(relative, _)| relative.clone())
        .collect()
}

fn set(files: &[&str]) -> BTreeSet<String> {
    files.iter().map(|file| file.to_string()).collect()
}

/// The byte length of the string or character literal `rest` starts with, or
/// `None` when it starts with neither. A lifetime has no closing quote, so it
/// is not a literal.
fn literal_len(rest: &str, at_word_start: bool) -> Option<usize> {
    let raw_prefix = if !at_word_start {
        0
    } else if rest.starts_with("br") {
        2
    } else if rest.starts_with('r') {
        1
    } else {
        0
    };
    if raw_prefix > 0 {
        let hashes = rest[raw_prefix..]
            .bytes()
            .take_while(|byte| *byte == b'#')
            .count();
        if !rest[raw_prefix + hashes..].starts_with('"') {
            return None;
        }
        let body = raw_prefix + hashes + 1;
        let close = format!("\"{}", "#".repeat(hashes));
        return Some(body + rest[body..].find(&close)? + close.len());
    }
    let bytes = rest.as_bytes();
    match *bytes.first()? {
        b'"' => {
            let mut at = 1;
            while bytes[at] != b'"' {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            Some(at + 1)
        }
        b'\'' if rest[1..].starts_with('\\') => Some(3 + rest[3..].find('\'')? + 1),
        b'\'' => {
            let width = rest[1..].chars().next()?.len_utf8();
            rest[1 + width..].starts_with('\'').then_some(width + 2)
        }
        _ => None,
    }
}

/// The code of the item whose header starts at `header`, through the brace
/// that closes its body, with its comments left out. Braces are counted
/// outside comments, string literals and character literals, so the cut does
/// not depend on how the file is laid out. The header must occur exactly once
/// in the file.
fn item_code(text: &str, header: &str) -> String {
    assert_eq!(
        text.matches(header).count(),
        1,
        "`{header}` must occur exactly once"
    );
    let start = text.find(header).unwrap();
    let bytes = text.as_bytes();
    let ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut code = String::new();
    let mut depth = 0usize;
    let mut at = start;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            at += 2 + comment.find("*/").expect("an unclosed block comment") + 2;
            continue;
        }
        let at_word_start = at == 0 || !ident(bytes[at - 1]);
        if let Some(length) = literal_len(rest, at_word_start) {
            code.push_str(&rest[..length]);
            at += length;
            continue;
        }
        let next = rest.chars().next().unwrap();
        code.push(next);
        at += next.len_utf8();
        match next {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return code;
                }
            }
            _ => {}
        }
    }
    panic!("`{header}` has no end");
}

/// `code` with every space and line break taken out, so a shape can be
/// matched whatever the layout.
fn squeezed(code: &str) -> String {
    code.split_whitespace().collect()
}

/// How many times `word` occurs in `code` as a whole word.
fn word_count(code: &str, word: &str) -> usize {
    let ident = |next: char| next.is_alphanumeric() || next == '_';
    code.match_indices(word)
        .filter(|(at, _)| {
            !code[..*at].chars().next_back().is_some_and(ident)
                && !code[*at + word.len()..].chars().next().is_some_and(ident)
        })
        .count()
}

/// The backstop's premises, across every crate's source: only folder
/// admission mints a document read token, and only the MCP client writes the
/// three `_meta` keys the bundled server reads. A route that attached its own
/// keys, minted its own token or built a document server of its own fails this
/// census, which is the moment to give it a test of its own.
#[test]
fn only_folder_admission_can_hand_the_document_server_a_read() {
    let sources = workspace_sources();

    // Minting: the definition, folder admission, and the server's own unit
    // tests.
    assert_eq!(
        files_naming(&sources, "register_exact_read("),
        set(&[
            "biorouter-mcp/src/webdocuments/mod.rs",
            "biorouter-sandbox/src/bounded_fs.rs",
            "biorouter/src/folder_access.rs",
        ])
    );
    // The keys: the server reading them (and its tests), the shared file
    // access module, and the MCP client writing what admission minted.
    for key in [
        "biorouter-file-access-token",
        "biorouter-file-access-action",
    ] {
        assert_eq!(
            files_naming(&sources, key),
            set(&[
                "biorouter-mcp/src/file_access.rs",
                "biorouter-mcp/src/webdocuments/mod.rs",
                "biorouter/src/agents/mcp_client.rs",
            ]),
            "{key}"
        );
    }
    // The servers: the module itself, the bundled registry, and the two
    // standalone commands, which refuse every document call.
    let servers = files_naming(&sources, "WebDocumentsServer");
    for file in &servers {
        assert!(
            file.starts_with("biorouter-mcp/src/webdocuments/")
                || [
                    "biorouter-mcp/src/lib.rs",
                    "biorouter-cli/src/cli.rs",
                    "biorouter-server/src/commands/mod.rs",
                ]
                .contains(&file.as_str()),
            "{file} builds a document server of its own"
        );
    }
    assert!(servers.contains("biorouter-mcp/src/lib.rs"), "{servers:?}");
}

/// The routes this binary cannot drive end to end reach documents only
/// through the manager's dispatch or the agent loop.
///
/// `POST /agent/call_tool` is census only. Its handler builds the call with no
/// `_meta` of the caller's, and `dispatch_direct_tool` hands that call,
/// unchanged, to the manager's dispatch inside `without_human_surface` with
/// `CallCapability::public_enforced()`, as [`dispatch`] does here, so the
/// manager test above is that route's behaviour. Its background form is judged
/// by the script gate before it reaches the same dispatch.
#[test]
fn every_other_route_reaches_documents_through_the_admitting_dispatch() {
    let routes = source("../biorouter-server/src/routes/agent.rs");

    let handler = item_code(&routes, "async fn call_tool(");
    let handler_shape = squeezed(&handler);
    let (_, built) = handler_shape
        .split_once("lettool_call=CallToolRequestParams{")
        .expect("POST /agent/call_tool no longer builds the call it dispatches");
    let built = &built[..built.find("};").expect("the call's end")];
    assert!(
        built.contains("meta:None"),
        "POST /agent/call_tool passes a caller's _meta on: {built}"
    );
    for hand_off in [
        "dispatch_direct_tool(&agent,&payload.session_id,tool_call,",
        "start_direct_background_tool(",
    ] {
        assert!(
            handler_shape.contains(hand_off),
            "POST /agent/call_tool no longer hands its call to {hand_off}"
        );
    }
    assert_eq!(
        word_count(&handler, "tool_call"),
        3,
        "POST /agent/call_tool uses its call somewhere new: built, then handed to the \
         foreground or the background dispatch, and nothing else"
    );

    let direct_call = item_code(&routes, "async fn dispatch_direct_tool(");
    let direct_shape = squeezed(&direct_call);
    for shape in [
        "tool_call:CallToolRequestParams",
        "without_human_surface(",
        ".dispatch_tool_call(session_id,tool_call,biorouter::privacy::CallCapability::public_enforced(),",
    ] {
        assert!(
            direct_shape.contains(shape),
            "POST /agent/call_tool no longer dispatches the way this test does: {shape}"
        );
    }
    assert_eq!(
        word_count(&direct_call, "tool_call"),
        2,
        "dispatch_direct_tool changes the call before it dispatches it"
    );

    let background = squeezed(&item_code(
        &source("src/agents/background_tool_job/direct.rs"),
        "pub async fn start(",
    ));
    for shape in [
        "letcapability=CallCapability::public_enforced();",
        "letScriptCallVerdict::Run(approved)=verdictelse{returnErr(refused());};",
    ] {
        assert!(
            background.contains(shape),
            "a background call through POST /agent/call_tool is no longer judged first: {shape}"
        );
    }
    let judged = background
        .find("gate.judge(")
        .expect("a background call is no longer judged by the script gate");
    let dispatched = background
        .find(".dispatch_tool_call(&session.id,approved,capability,")
        .expect("a background call no longer dispatches what the gate approved");
    assert!(
        judged < dispatched,
        "a background call is dispatched before it is judged"
    );

    for (route, relative) in [
        (
            "coding-agent bridge",
            "src/providers/coding_agent/bridge.rs",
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
