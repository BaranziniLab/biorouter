//! `biorouter models check` and `biorouter models status`, through the real
//! binary, against a loopback server that rejects every key. Nothing leaves the
//! machine and no keychain is read (`BIOROUTER_DISABLE_KEYRING`).
//!
//! - a rejected key exits 1, names the fix, and never prints the key;
//! - a target whose address is not the provider's default prints the address
//!   and the note, and asks y/N before sending: answering no sends nothing;
//! - `--yes` sends without asking;
//! - `models status` lists the row with its address and never a value.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SEEDED_KEY: &str = "sk-models-cli-seeded-9d4f2a6c8e1b";

/// A loopback HTTP server that answers 401 to every request and counts them.
struct Rejecting {
    address: String,
    requests: Arc<AtomicUsize>,
}

fn rejecting_server() -> Rejecting {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut seen = Vec::new();
            let mut buffer = [0u8; 4096];
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => seen.extend_from_slice(&buffer[..n]),
                }
            }
            let body = format!("{{\"error\":{{\"message\":\"rejected {SEEDED_KEY}\"}}}}");
            let _ = write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: \
                 {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Rejecting { address, requests }
}

struct Root {
    scratch: tempfile::TempDir,
}

impl Root {
    fn home(&self) -> PathBuf {
        self.scratch.path().join("home")
    }
    fn root(&self) -> PathBuf {
        self.scratch.path().join("root")
    }
}

/// A throwaway root whose config points OpenAI at `server`, with a throwaway
/// key in the plaintext store.
fn root_for(server: &Rejecting) -> Root {
    let scratch = tempfile::tempdir().unwrap();
    let root = Root { scratch };
    for path in [
        root.home(),
        root.root().join("config"),
        root.root().join("data"),
    ] {
        std::fs::create_dir_all(path).unwrap();
    }
    std::fs::write(
        root.root().join("config").join("config.yaml"),
        format!(
            "BIOROUTER_PROVIDER: openai\nBIOROUTER_MODEL: gpt-4o\nOPENAI_HOST: http://{}\n",
            server.address
        ),
    )
    .unwrap();
    std::fs::write(
        root.root().join("config").join("secrets.yaml"),
        format!("OPENAI_API_KEY: {SEEDED_KEY}\n"),
    )
    .unwrap();
    root
}

async fn run(root: &Root, args: &[&str], stdin: &str) -> Output {
    let home = root.home();
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouter"));
    command
        .args(args)
        .env_clear()
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("BIOROUTER_PATH_ROOT", root.root())
        .env("BIOROUTER_DISABLE_KEYRING", "1")
        .env("BIOROUTER_CLASSIC", "1")
        .env("DO_NOT_TRACK", "1")
        // Ollama, which the decision model listing asks, is not running here.
        .env("OLLAMA_HOST", "http://127.0.0.1:9")
        .current_dir(&home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in ["PATH", "SystemRoot", "WINDIR", "TMP", "TEMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command.spawn().unwrap();
    {
        use tokio::io::AsyncWriteExt;
        let mut input = child.stdin.take().unwrap();
        input.write_all(stdin.as_bytes()).await.unwrap();
        drop(input);
    }
    tokio::time::timeout(Duration::from_secs(180), child.wait_with_output())
        .await
        .expect("the CLI must exit on its own")
        .unwrap()
}

fn said(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn no_key_in(output: &Output, root: &Path) {
    let text = said(output);
    assert!(!text.contains(SEEDED_KEY), "the key was printed: {text}");
    let results = root.join("data").join("models").join("checks");
    if let Ok(entries) = std::fs::read_dir(&results) {
        for entry in entries.flatten() {
            if entry.path().is_file() {
                let stored = std::fs::read_to_string(entry.path()).unwrap_or_default();
                assert!(
                    !stored.contains(SEEDED_KEY),
                    "a stored result holds the key"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_rejected_key_exits_1_with_its_fix_and_never_prints_the_key() {
    let server = rejecting_server();
    let root = root_for(&server);
    let output = run(&root, &["models", "check", "--yes", "chat/openai"], "").await;
    let text = said(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Credentials"), "{text}");
    assert!(
        text.contains(
            "OpenAI did not accept the key. Enter it again with Set up… (Models > Chat models)."
        ),
        "{text}"
    );
    assert!(
        server.requests.load(Ordering::SeqCst) > 0,
        "nothing was sent"
    );
    assert!(
        !text.contains("rejected sk-"),
        "the provider's own words were printed: {text}"
    );
    no_key_in(&output, &root.root());

    // The row shows the kept result.
    let output = run(&root, &["models", "status"], "").await;
    let text = said(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("Needs attention"), "{text}");
    assert!(
        text.contains(&format!("sends to {}", server.address)),
        "{text}"
    );
    no_key_in(&output, &root.root());
}

#[tokio::test]
async fn a_target_with_a_note_is_asked_about_and_no_sends_nothing() {
    let server = rejecting_server();
    let root = root_for(&server);
    let output = run(&root, &["models", "check", "chat/openai"], "n\n").await;
    let text = said(&output);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains(&format!("sends to {}", server.address)),
        "{text}"
    );
    assert!(
        text.contains(&format!("Sends your key to {}", server.address)),
        "the note was not printed: {text}"
    );
    assert!(text.contains("[y/N]"), "{text}");
    assert!(text.contains("Nothing was sent."), "{text}");
    assert_eq!(
        server.requests.load(Ordering::SeqCst),
        0,
        "a request reached the server before the person said yes"
    );

    // Saying yes sends it.
    let output = run(&root, &["models", "check", "chat/openai"], "y\n").await;
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert!(server.requests.load(Ordering::SeqCst) > 0);
    no_key_in(&output, &root.root());
}
