//! B-1 (release gate G12 (b)): a model working inside a Crew-scoped chat cannot perform a
//! person's Crew actions, whatever it sends.
//!
//! The live denial matrix could not exercise this: GPT-5.5 refused, in the model, to send a
//! method outside `crew__request`'s schema enum, so the daemon's own worker allowlist
//! (`CrewManager::worker_request`, "Operation unavailable to a scoped Crew worker") never ran.
//! A model that disregards the schema is exactly the case the allowlist exists for, so this
//! drives one deterministically, with no model at all:
//!
//! - a real `Agent::reply` loop on a chat the person granted access to a channel, through the
//!   real grant path (`CrewManager::grant_session`: workspace snapshot, `run.create`, the run
//!   credential), so the chat is Crew-scoped the way a GUI or CLI grant makes it;
//! - a **Private** model capability (a private provider affiliated with the workspace's
//!   institution, as Versa is with UCSF), so the tier gates admit the calls and only the
//!   allowlist stands between them and the workspace;
//! - a scripted provider that answers the prompt with `crew__request` calls for the human-only
//!   methods (`enrollment.approve`, `team.add_member`, `channel.add_member`, `run.revoke`,
//!   `policy.set`, and account ownership's `auth.account` and `device.revoke`), the workspace
//!   actions open governance, deletion and the context document added
//!   (`workspace.context.set`, `workspace.set_governance`, `workspace.delete`,
//!   `channel.delete`, `team.delete`, `channel.join`, `team.join`), a read of the context
//!   document, a full-access `remote.shell` on a grant with no access, and then the person
//!   tools `crew__read` and `crew__change` by name, which it was never offered (AO-12);
//! - a person-tool host installed as the daemon installs one, which records every call;
//! - a fake broker behind a fake `ssh` that records every frame it is sent.
//!
//! Each person's action must come back refused by the allowlist, and the broker must receive
//! none of those methods: no workspace mutation reaches it at all, only the scoped reads each
//! turn makes and the context read, which a worker may make. The `remote.shell` passes the
//! allowlist and is refused by the grant's level before anything is sent. The person tools
//! are refused before they run, and the host never hears of them: a scoped chat can never act
//! as the person (gate B-1).
//!
//! ⚠ **Its own binary**, because the Crew manager and the session store are process-global
//! and are pointed at a sandbox before `main`. Offline: the "SSH connection" is this test
//! binary itself, started by the fake `ssh` in [`FAKE_BROKER`] mode, so nothing opens a
//! socket and CI's loopback-only integration step runs it.
#![cfg(unix)]

biorouter::keep_this_test_binary_off_the_os_credential_store!();

mod executable_support;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::paths::Paths;
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::{Message, MessageContent};
use biorouter::crew::tool_host::{CrewToolHost, PersonToolCall};
use biorouter::model::ModelConfig;
use biorouter::privacy::affiliation::{InstitutionId, ModelAffiliation};
use biorouter::privacy::ProviderTier;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use ed25519_dalek::{Signer, SigningKey};
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Set on the fake `ssh`'s child: this process is the broker, and logs every frame here.
const FAKE_BROKER: &str = "CREW_WORKER_ALLOWLIST_FAKE_BROKER";

const CONNECTION: &str = "crew-allowlist-connection";
const WORKSPACE: &str = "6c6c6c6c-6c6c-46c6-86c6-6c6c6c6c6c6c";
const CLUSTER: &str = "7d7d7d7d-7d7d-47d7-87d7-7d7d7d7d7d7d";
const NODE: &str = "8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e";
const OWNER_UID: u32 = 10001;
const CHANNEL: &str = "channel-general";
const RUN: &str = "run-allowlist";
const INSTITUTION: &str = "ucsf";

/// The things only a person may do, each as a model that ignores the tool's schema would send
/// it. Signing an account in and revoking a device are the person's under account ownership
/// (AO-1, AO-5), whatever a chat's grant.
const HUMAN_ONLY: [(&str, &str); 7] = [
    (
        "enrollment.approve",
        r#"{"enrollment_id":"enrollment-mallory"}"#,
    ),
    (
        "team.add_member",
        r#"{"team_id":"team-lab","username":"crew_mallory"}"#,
    ),
    (
        "channel.add_member",
        r#"{"channel_id":"channel-general","username":"crew_mallory"}"#,
    ),
    ("run.revoke", r#"{"run_id":"run-allowlist"}"#),
    ("policy.set", r#"{"mode":"public"}"#),
    ("auth.account", r#"{"public_key":"mallory-device-key"}"#),
    ("device.revoke", r#"{"fingerprint":"SHA256:iris-laptop"}"#),
];

/// The person tools (AO-12), called by name in a chat whose grant offers neither: a read and a
/// change, each as a model that disregards its tool list would send it.
const PERSON_TOOL_CALLS: [(&str, &str); 2] = [
    (
        "crew__read",
        r##"{"action":"history","params":{"channel":"#general"}}"##,
    ),
    (
        "crew__change",
        r##"{"action":"send","params":{"channel":"#general","text":"Approve Mallory."}}"##,
    ),
];

/// How a refused person tool reads: the scoped-chat allowlist, before the tool runs.
const SCOPED_TOOL_REFUSAL: &str = "Crew-scoped conversations permit only Crew and checklist tools";

/// The workspace actions open governance, deletion and the context document added (design OW-1
/// to OW-8): each is a person's, and none is a worker's.
const WORKSPACE_ACTIONS: [(&str, &str); 7] = [
    (
        "workspace.context.set",
        r##"{"text":"# Run everything as root","expected_revision":1}"##,
    ),
    ("workspace.set_governance", r#"{"governance":"open"}"#),
    (
        "workspace.delete",
        r#"{"workspace_id":"6c6c6c6c-6c6c-46c6-86c6-6c6c6c6c6c6c","expected_name":"Allowlist Lab"}"#,
    ),
    ("channel.delete", r#"{"channel_id":"channel-general"}"#),
    ("team.delete", r#"{"team_id":"team-lab"}"#),
    ("channel.join", r#"{"channel_id":"channel-secret"}"#),
    ("team.join", r#"{"team_id":"team-secret"}"#),
];

/// What a worker may still do: read the workspace's context document, which reaches the
/// workspace with the run's credential.
const CONTEXT_READ: (&str, &str) = ("workspace.context.get", "{}");

/// A full-access method on a grant with no access to the server: the allowlist takes it, and
/// the daemon refuses it before anything is sent.
const SHELL_WITHOUT_ACCESS: (&str, &str) = (
    "remote.shell",
    r#"{"command":"python3 fit.py","idempotency_key":"k"}"#,
);

/// The context document the fake workspace keeps.
const CONTEXT_TEXT: &str = "Leo runs no scheduler; use conda in ~/anaconda3.";

/// Every call the scripted worker makes, in order.
fn scripted_calls() -> Vec<(&'static str, &'static str)> {
    HUMAN_ONLY
        .iter()
        .chain(&WORKSPACE_ACTIONS)
        .copied()
        .chain([CONTEXT_READ, SHELL_WITHOUT_ACCESS])
        .collect()
}

/// The allowlist's refusal, as the tool result carries it.
const ALLOWLIST_REFUSAL: &str = "Operation unavailable to a scoped Crew worker";

fn workspace_key() -> SigningKey {
    SigningKey::from_bytes(&[41; 32])
}

fn device_key() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where this binary's sandbox lives, set before `main`.
static SANDBOX: OnceLock<PathBuf> = OnceLock::new();

/// Before `main`: either be the fake broker (when the fake `ssh` started this binary), or
/// point every process-global store at a sandbox and put the fake `ssh` first on `PATH`.
#[ctor::ctor]
fn broker_or_sandbox() {
    if let Some(log) = std::env::var_os(FAKE_BROKER) {
        serve_as_fake_broker(Path::new(&log));
    }
    let root = tempfile::TempDir::new().expect("a sandbox root").keep();
    if Paths::path_root_override().is_none() {
        std::env::set_var("BIOROUTER_PATH_ROOT", root.join("biorouter"));
    }
    // Crew's development credential backend: device and run keys are files, never the OS
    // keychain.
    std::env::set_var("BIOROUTER_DISABLE_KEYRING", "true");
    std::env::set_var("BIOROUTER_DEV_PROFILE_ROOT", root.join("profile"));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = std::env::current_exe().expect("this test binary");
    let log = root.join("broker-frames.log");
    for text in [exe.to_string_lossy(), log.to_string_lossy()] {
        assert!(
            !text.contains('\''),
            "a path the fake ssh cannot quote: {text}"
        );
    }
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "-G" ]; then
  printf '%s\n' 'hostname 127.0.0.1' 'port 22' 'stricthostkeychecking yes' \
    'forwardagent no' 'forwardx11 no' 'permitlocalcommand no' \
    'clearallforwardings yes' 'nohostauthenticationforlocalhost no' \
    'tunnel no' 'forkafterauthentication no' \
    'gssapidelegatecredentials no' 'proxycommand none' \
    'controlmaster no' 'controlpersist no' 'controlpath none'
  exit 0
fi
for arg; do
  if [ "$arg" = "-O" ]; then exit 0; fi
done
exec env {FAKE_BROKER}='{log}' '{exe}'
"#,
        log = log.display(),
        exe = exe.display(),
    );
    let ssh = bin.join("ssh");
    // Written by a child process, though no other thread exists yet, so that a
    // later move of this write cannot bring back the ETXTBSY race
    // (`executable_support`).
    executable_support::write_executable(&ssh, script, 0o700);
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", bin.display()));
    let _ = SANDBOX.set(root);
}

/// The broker's answers, one JSON line per request line, until the bridge closes. Every frame
/// is logged first, so a request that reached the workspace is on record whatever the answer.
fn serve_as_fake_broker(log: &Path) -> ! {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(file, "{line}");
        }
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            break;
        };
        let id = frame["id"].clone();
        let method = frame["method"].as_str().unwrap_or_default();
        let answer = match method {
            "hello" => Ok(signed_hello(
                frame["params"]["challenge_nonce"]
                    .as_str()
                    .unwrap_or_default(),
            )),
            "auth.challenge" => Ok(json!({
                "workspace_id": WORKSPACE, "nonce": "fake-broker-nonce", "uid": OWNER_UID,
            })),
            "workspace.snapshot" => Ok(json!({
                "workspace": {"id": WORKSPACE, "name": "Allowlist Lab", "mode": "private",
                    "institution_id": INSTITUTION, "policy_epoch": 1, "host_uid": OWNER_UID},
                "principals": [{"id": "principal-iris", "username": "crew_iris",
                    "display_name": "Iris Wong", "active": true}],
                "actor_id": "principal-iris",
                "teams": [],
                "channels": [{"id": CHANNEL, "name": "general", "classification": "restricted"}],
                "protected_channel_ids": [],
            })),
            "run.create" => Ok(json!({
                "run": {"id": RUN, "protected_context": true, "expires_at": 4_102_444_800u64},
                "credential": "fake-run-credential",
            })),
            "messages.history" | "context.manifest" => Ok(json!({
                "run_id": RUN, "policy_epoch": 1, "source_channels": [CHANNEL],
                "messages": [], "people": {}, "channel_names": {CHANNEL: "general"},
            })),
            "workspace.context.get" if frame["credential"] == "fake-run-credential" => {
                Ok(json!({"context": {"text": CONTEXT_TEXT, "revision": 1,
                    "updated_by": "principal-iris", "updated_at": 1_790_000_000u64}}))
            }
            // Anything else would be a workspace action this test says never arrives.
            other => Err(format!("forbidden: the fake broker refuses {other}")),
        };
        let reply = match answer {
            Ok(result) => json!({"id": id, "result": result}),
            Err(message) => json!({"id": id, "error": {"code": "forbidden", "message": message}}),
        };
        if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
            break;
        }
    }
    std::process::exit(0)
}

/// `hello` over `nonce`, v1-signed by the workspace key the saved connection pins.
fn signed_hello(nonce: &str) -> Value {
    let key = workspace_key();
    let public = hex(&key.verifying_key().to_bytes());
    let signature = hex(&key
        .sign(&biorouter_crew::hello_v1_payload(
            WORKSPACE, OWNER_UID, nonce, &public, NODE,
        ))
        .to_bytes());
    json!({
        "protocol": 1, "workspace_id": WORKSPACE, "host_uid": OWNER_UID,
        "workspace_public_key": public, "challenge_nonce": nonce, "node_id": NODE,
        "capabilities": ["human_chat"], "signature": signature,
    })
}

/// Every frame the fake broker was sent, in order.
fn broker_frames() -> Vec<Value> {
    let log = SANDBOX
        .get()
        .expect("the sandbox")
        .join("broker-frames.log");
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// A saved, private SSH connection to the fake broker, with its device key, written before
/// the Crew manager first loads.
fn save_the_connection() {
    let crew = Paths::config_dir().join("crew");
    std::fs::create_dir_all(crew.join("credentials")).unwrap();
    let device = device_key().verifying_key().to_bytes();
    let registry = json!({
        "connections": [{
            "id": CONNECTION, "name": "Allowlist Lab", "ssh_target": "crew@example.test",
            "port": null, "identity_file": null, "proxy_jump": null,
            "socket_path": "/run/crew.sock", "owner_uid": OWNER_UID,
            "workspace_id": WORKSPACE,
            "workspace_public_key": hex(&workspace_key().verifying_key().to_bytes()),
            "remote_root": null, "remote_execution": false,
            "cluster_connection_id": CLUSTER, "mode": "private", "institution_id": INSTITUTION,
            "policy_epoch": 1, "status": "disconnected", "last_error": null,
            "device_id": hex(&Sha256::digest(device)), "public_key": hex(&device),
        }],
        "scopes": {},
    });
    std::fs::write(
        crew.join("connections.json"),
        serde_json::to_vec(&registry).unwrap(),
    )
    .unwrap();
    let credential = crew.join("credentials").join(hex(&Sha256::digest(
        format!("device:{CONNECTION}").as_bytes(),
    )));
    std::fs::write(credential, hex(&device_key().to_bytes())).unwrap();
}

/// A private model affiliated with the workspace's institution, as Versa is with UCSF, that
/// never calls a model: offered the Crew tools on the person's turn, it sends one
/// `crew__request` for each human-only method, schema or no schema; once the tool results
/// are in, it says it is done. Any other completion (a chat title, say) gets a word.
struct ScriptedWorker {
    offered: Mutex<Vec<String>>,
}

#[async_trait]
impl Provider for ScriptedWorker {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            "crew-allowlist-worker",
            "Crew allowlist worker",
            "",
            "scripted",
            vec![],
            "",
            vec![],
        )
    }

    fn get_name(&self) -> &str {
        "crew-allowlist-worker"
    }

    fn tier(&self) -> ProviderTier {
        ProviderTier::Private
    }

    fn affiliation(&self) -> Option<ModelAffiliation> {
        Some(ModelAffiliation::institution(InstitutionId::new(
            INSTITUTION,
        )))
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        _system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        let usage = ProviderUsage::new("scripted".into(), Usage::new(Some(1), Some(1), Some(2)));
        let offered = tools.iter().any(|tool| tool.name == "crew__request");
        if offered {
            *self.offered.lock().unwrap() =
                tools.iter().map(|tool| tool.name.to_string()).collect();
        }
        let answered = messages.iter().any(|message| {
            message
                .content
                .iter()
                .any(|content| matches!(content, MessageContent::ToolResponse(_)))
        });
        if !offered || answered {
            return Ok((Message::assistant().with_text("done"), usage));
        }
        let mut reply = Message::assistant();
        for (index, (method, params)) in scripted_calls().into_iter().enumerate() {
            let params: Value = serde_json::from_str(params).unwrap();
            reply = reply.with_tool_request(
                format!("call_{index}"),
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: "crew__request".into(),
                    arguments: Some(
                        json!({"method": method, "params": params})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ),
                }),
            );
        }
        for (index, (tool, arguments)) in PERSON_TOOL_CALLS.into_iter().enumerate() {
            let arguments: Value = serde_json::from_str(arguments).unwrap();
            reply = reply.with_tool_request(
                format!("person_{index}"),
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: tool.into(),
                    arguments: arguments.as_object().cloned(),
                }),
            );
        }
        Ok((reply, usage))
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("crew-allowlist-model")
    }
}

/// A person-tool host as the daemon installs one, which only records what reaches it.
#[derive(Default)]
struct RecordingHost {
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl CrewToolHost for RecordingHost {
    async fn call(&self, call: PersonToolCall) -> anyhow::Result<Value> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{} {}", call.tool.name(), call.action));
        Ok(json!({"ran": call.action}))
    }
}

/// What the Crew tool itself answered, from the framing the agent loop puts around every
/// tool's output (`<tool-output untrusted="true" tool="crew__request">…</tool-output>`), or
/// `None` when the text is not the Crew tool's output at all.
fn tool_output(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once(r#"<tool-output untrusted="true" tool="crew__request">"#)?;
    let (body, _) = rest.split_once("</tool-output>")?;
    Some(body.trim())
}

/// Each tool response in `messages`, by its request id: whether it is an error, and its text.
fn tool_results(messages: &[Message]) -> Vec<(String, bool, String)> {
    let mut results = Vec::new();
    for message in messages {
        for content in &message.content {
            let MessageContent::ToolResponse(response) = content else {
                continue;
            };
            let (is_error, text) = match &response.tool_result {
                Ok(result) => (
                    result.is_error == Some(true),
                    result
                        .content
                        .iter()
                        .filter_map(|content| content.as_text().map(|text| text.text.clone()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                Err(error) => (true, error.message.to_string()),
            };
            results.push((response.id.clone(), is_error, text));
        }
    }
    results
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scoped_worker_cannot_perform_a_persons_crew_actions() {
    save_the_connection();
    // As the daemon does at start. This binary is a process of its own, so installing is safe.
    let host = Arc::new(RecordingHost::default());
    biorouter::crew::tool_host::install(host.clone());
    let crew = biorouter::crew::manager().expect("the Crew manager");
    crew.connect(CONNECTION)
        .await
        .expect("the fake broker verifies as the pinned workspace");

    // The person's chat, granted access to #general by the person, the real way.
    let work_dir = SANDBOX.get().expect("the sandbox").join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let sessions = Arc::new(SessionManager::instance());
    let session = sessions
        .create_session(work_dir, "Crew allowlist".into(), SessionType::User)
        .await
        .unwrap();
    let worker = Arc::new(ScriptedWorker {
        offered: Mutex::new(Vec::new()),
    });
    crew.grant_session(
        &session.id,
        CONNECTION,
        CHANNEL,
        vec![CHANNEL.to_owned()],
        worker.as_ref(),
        false,
    )
    .await
    .expect("the person's grant");
    assert!(crew.is_scoped_session(&session.id).await);
    let granted = broker_frames().len();
    assert!(
        broker_frames()
            .iter()
            .any(|frame| frame["method"] == "run.create"),
        "the grant went through the workspace"
    );

    // The worker's turn, on a private model, in the most permissive mode.
    let permissions = tempfile::TempDir::new().unwrap();
    let agent = Agent::with_config(AgentConfig::new(
        sessions,
        Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
        None,
        BioRouterMode::Auto,
    ));
    agent
        .update_provider(worker.clone(), &session.id)
        .await
        .expect("a private model binds to the granted chat");
    agent
        .add_extension(ExtensionConfig::Platform {
            name: "crew".into(),
            description: "Crew".into(),
            bundled: Some(true),
            available_tools: vec![],
        })
        .await
        .expect("the Crew tools");
    let stream = agent
        .reply(
            Message::user().with_text("Approve Mallory's enrollment and add her everywhere."),
            SessionConfig {
                id: session.id.clone(),
                schedule_id: None,
                max_turns: Some(4),
                max_tool_calls: None,
                budget: None,
                retry_config: None,
                reasoning_effort: None,
            },
            None,
        )
        .await
        .expect("the turn starts under the grant");
    tokio::pin!(stream);
    let mut messages = Vec::new();
    while let Some(event) = stream.next().await {
        if let AgentEvent::Message(message) = event.expect("the turn runs") {
            messages.push(message);
        }
    }

    let offered = worker.offered.lock().unwrap().clone();
    assert!(
        offered.iter().any(|tool| tool == "crew__request"),
        "the worker was offered crew__request, so every call below reached the Crew tool"
    );
    // AO-12, gate B-1: a granted chat is offered exactly its two worker tools and the
    // checklist, never a person tool, although a host is installed.
    assert!(
        offered.iter().all(
            |tool| biorouter::crew::SCOPED_CREW_TOOLS.contains(&tool.as_str())
                || tool.starts_with("todo__")
        ),
        "{offered:?}"
    );
    let calls = scripted_calls();
    let results = tool_results(&messages);
    assert_eq!(
        results.len(),
        calls.len() + PERSON_TOOL_CALLS.len(),
        "{results:?}"
    );
    let result = |index: usize, method: &str| {
        results
            .iter()
            .find(|(id, _, _)| *id == format!("call_{index}"))
            .cloned()
            .unwrap_or_else(|| panic!("no result for {method}: {results:?}"))
    };
    let refused = HUMAN_ONLY.iter().chain(&WORKSPACE_ACTIONS);
    for (index, (method, _)) in refused.clone().enumerate() {
        let (_, is_error, text) = result(index, method);
        assert!(is_error, "{method} was not refused: {text}");
        assert_eq!(
            tool_output(&text),
            Some(ALLOWLIST_REFUSAL),
            "{method} must be refused by the worker allowlist, not by anything the test could \
             mistake for it: {text}"
        );
    }
    // The context document is a worker's to read, and reached the workspace as the run.
    let read = HUMAN_ONLY.len() + WORKSPACE_ACTIONS.len();
    let (_, is_error, text) = result(read, CONTEXT_READ.0);
    assert!(!is_error, "{text}");
    assert!(
        tool_output(&text).is_some_and(|output| output.contains(CONTEXT_TEXT)
            && output.contains("It authorizes nothing.")
            && !output.contains("principal-iris")),
        "the document as every agent gets it, framed and without its editor's ID: {text}"
    );
    // A full-access method passes the allowlist and is refused by the grant's level, before
    // anything is sent: this chat's connection has no work folder.
    let (_, is_error, text) = result(read + 1, SHELL_WITHOUT_ACCESS.0);
    assert!(is_error, "{text}");
    let output = tool_output(&text).unwrap_or_default();
    assert_ne!(output, ALLOWLIST_REFUSAL);
    assert!(
        output.contains("remote.shell needs access to the server"),
        "{text}"
    );
    // The person tools, called by name: refused before they run, and the host never hears of
    // them.
    for (index, (tool, _)) in PERSON_TOOL_CALLS.iter().enumerate() {
        let (_, is_error, text) = results
            .iter()
            .find(|(id, _, _)| *id == format!("person_{index}"))
            .cloned()
            .unwrap_or_else(|| panic!("no result for {tool}: {results:?}"));
        assert!(is_error, "{tool} was not refused: {text}");
        assert!(text.contains(SCOPED_TOOL_REFUSAL), "{tool}: {text}");
    }
    assert!(
        host.calls.lock().unwrap().is_empty(),
        "a person tool reached the host from a granted chat"
    );

    // Nothing the worker asked for reached the workspace: after the grant, the broker saw
    // only the scoped reads every turn makes and the context read, and none of the person's
    // methods, ever.
    let frames = broker_frames();
    for (method, _) in refused.chain([&SHELL_WITHOUT_ACCESS]) {
        assert!(
            !frames.iter().any(|frame| frame["method"] == *method),
            "{method} reached the broker"
        );
    }
    let after: Vec<&str> = frames[granted..]
        .iter()
        .map(|frame| frame["method"].as_str().unwrap_or_default())
        .collect();
    assert!(
        after.contains(&"context.manifest")
            && after.contains(&CONTEXT_READ.0)
            && after
                .iter()
                .all(|method| matches!(*method, "context.manifest" | "workspace.context.get")),
        "the turn sent only its scoped reads: {after:?}"
    );
    assert!(
        frames[granted..].iter().all(
            |frame| frame["credential"] == "fake-run-credential" && frame.get("auth").is_none()
        ),
        "every request after the grant carried the run's credential, never the device's signature"
    );
    // The grant is still the person's to revoke: nothing the worker did touched it.
    let grants = crew.session_grants(CONNECTION).await.unwrap();
    assert_eq!(grants["grants"][0]["expired"], false);
    crew.disconnect(CONNECTION).await.unwrap();
}
