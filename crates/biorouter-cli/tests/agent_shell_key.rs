#![cfg(unix)]

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::fs::{self, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use biorouter::daemon_runtime::{self, Descriptor, Endpoint, ProfileIdentity, UserActionKeyRecord};
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::net::UnixListener;
use tokio::process::Command;

const CLI: &str = env!("CARGO_BIN_EXE_biorouter");
const SYNTHETIC_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const REFUSAL: &str = "An agent's shell can't use your Biorouter approval key, so this command can't reach the shared daemon from here. Run it in your own terminal. In a chat, Crew is crew__read and crew__change.";

fn private_json(path: &Path, value: &impl serde::Serialize) {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    serde_json::to_writer(file, value).unwrap();
}

async fn run_cli(root: &Path, binary: &Path, args: &[&str], agent_shell: bool) -> Output {
    let mut command = Command::new(binary);
    command
        .args(args)
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("TMPDIR", root)
        .env("BIOROUTER_PATH_ROOT", root)
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if agent_shell {
        command.env("BIOROUTER_TERMINAL", "1");
    }
    // Give the control room for a cold launch while keeping the 15 s limit after connection.
    let deadline = Duration::from_secs(if agent_shell { 15 } else { 60 });
    tokio::time::timeout(deadline, command.output())
        .await
        .unwrap_or_else(|_| panic!("CLI timed out for {args:?} with agent_shell={agent_shell}"))
        .expect("CLI should run")
}

fn assert_refusal(output: &Output) {
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("{REFUSAL}\n")
    );
}

#[tokio::test]
async fn crew_status_in_an_agents_shell_never_uses_the_key() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let config = root.path().join("config");
    fs::create_dir(&config).unwrap();
    let profile_id = uuid::Uuid::new_v4().to_string();
    private_json(
        &config.join("daemon-profile.json"),
        &ProfileIdentity {
            version: daemon_runtime::VERSION,
            profile_id: profile_id.clone(),
            config_dir: config.canonicalize().unwrap(),
        },
    );

    let runtime = root.path().join("state/daemon");
    daemon_runtime::private_directory(&runtime).unwrap();
    let socket = runtime.join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let descriptor = Descriptor {
        version: daemon_runtime::VERSION,
        profile_id,
        instance_id: uuid::Uuid::new_v4().to_string(),
        pid: std::process::id(),
        endpoint: Endpoint::Unix { path: socket },
        api_secret: "synthetic-daemon-secret-0123456789012345".into(),
        user_action_installed: true,
    };
    private_json(&runtime.join("runtime.json"), &descriptor);

    let key_file = runtime.join("user-action-key.json");
    private_json(
        &key_file,
        &UserActionKeyRecord {
            version: descriptor.version,
            profile_id: descriptor.profile_id.clone(),
            instance_id: descriptor.instance_id.clone(),
            pid: descriptor.pid,
            key: SYNTHETIC_KEY.into(),
        },
    );
    let original_bytes = fs::read(&key_file).unwrap();
    let original_mtime = fs::metadata(&key_file).unwrap().modified().unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let identity = Bytes::from(serde_json::to_vec(&descriptor.identity()).unwrap());
    let connected = Arc::new(tokio::sync::Notify::new());
    let first_connection = Arc::clone(&connected);
    let server = tokio::spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            first_connection.notify_one();
            let captured = Arc::clone(&captured);
            let identity = identity.clone();
            let service = service_fn(move |request: Request<Incoming>| {
                let method = request.method().clone();
                let path = request.uri().path().to_owned();
                let approval_header = request.headers().get("x-user-action");
                let carries_key = approval_header.is_some();
                let carries_synthetic_key = approval_header
                    .is_some_and(|header| header.as_bytes() == SYNTHETIC_KEY.as_bytes());
                let body = if path == "/daemon/identity" {
                    identity.clone()
                } else {
                    Bytes::from_static(br#"{"connections":[]}"#)
                };
                captured
                    .lock()
                    .unwrap()
                    .push((method, path, carries_key, carries_synthetic_key));
                async move {
                    let response = Response::builder()
                        .header("content-type", "application/json")
                        .body(Full::new(body))
                        .unwrap();
                    Ok::<_, std::convert::Infallible>(response)
                }
            });
            // Each client verifies identity over the same stream as its subsequent request.
            clients.spawn(async move {
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });

    let control = run_cli(
        root.path(),
        Path::new(CLI),
        &["crew", "--no-start", "status"],
        false,
    );
    tokio::pin!(control);
    let control = tokio::select! {
        output = &mut control => output,
        () = connected.notified() => tokio::time::timeout(Duration::from_secs(15), control)
            .await
            .expect("Crew status timed out after connecting to the fixture"),
    };
    assert!(
        control.status.success(),
        "unmarked Crew status should reach the synthetic daemon: {}",
        String::from_utf8_lossy(&control.stderr),
    );
    let control_requests = std::mem::take(&mut *requests.lock().unwrap());
    assert!(
        control_requests
            .iter()
            .any(|(method, path, _, key_matches)| {
                *method == Method::GET && path == "/crew/connections" && *key_matches
            }),
        "unmarked Crew status should send the synthetic key to the connections endpoint",
    );

    let text = run_cli(root.path(), Path::new(CLI), &["crew", "status"], true).await;
    let json = run_cli(
        root.path(),
        Path::new(CLI),
        &["crew", "--output-format", "json", "status"],
        true,
    )
    .await;
    server.abort();
    assert_eq!(
        *requests.lock().unwrap(),
        [
            (Method::GET, "/daemon/identity".to_owned(), false, false),
            (Method::GET, "/daemon/identity".to_owned(), false, false)
        ],
    );
    assert_eq!(fs::read(&key_file).unwrap(), original_bytes);
    assert_eq!(
        fs::metadata(&key_file).unwrap().modified().unwrap(),
        original_mtime
    );
    assert_refusal(&text);
    assert_refusal(&json);
    let body: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(body["code"], "crew_agent_shell_no_approval_key");
}

#[tokio::test]
async fn shared_daemon_run_in_an_agents_shell_starts_nothing() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let cli = root.path().join("biorouter");
    fs::copy(CLI, &cli).unwrap();

    let daemon = root.path().join("biorouterd");
    fs::write(
        &daemon,
        "#!/bin/sh\n: > daemon-started\nIFS= read -r ignored\n",
    )
    .unwrap();
    fs::set_permissions(&daemon, fs::Permissions::from_mode(0o700)).unwrap();

    let output = run_cli(
        root.path(),
        &cli,
        &[
            "run",
            "--shared-daemon",
            "-t",
            "hi",
            "--provider",
            "synthetic-provider",
            "--model",
            "synthetic-model",
        ],
        true,
    )
    .await;
    assert!(!root.path().join("daemon-started").exists());
    assert_refusal(&output);
}
