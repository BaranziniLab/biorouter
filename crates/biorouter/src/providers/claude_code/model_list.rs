//! Claude Code's model list, read from the CLI itself.
//!
//! The Claude Code CLI answers two control requests on its stream-json input
//! with the models the signed-in account may use: `initialize`, which every
//! Agent SDK version sends before anything else (its `supportedModels()` reads
//! the answer), and `list_models`, which later SDKs added. Both were measured on
//! 2.1.323 and 2.1.337 (2026-12-05), signed in and signed out, and both answer
//! in about half a second.
//!
//! # What a read does, and what it never does
//!
//! It starts the CLI with the turn's isolation flags (`--setting-sources ""`,
//! `--strict-mcp-config`, `--tools ""`, `--no-session-persistence`), in a new
//! empty folder, with the profile, `PATH` and credential scrub a turn gets. It
//! writes `initialize`, and only when that is refused or carries no `models`,
//! `list_models`. It never writes a `user` message, so nothing reaches a model
//! and nothing is billed. It never passes `--bare` (which ignores the
//! subscription sign-in), `--model` or `--mcp-config`. Then it closes stdin,
//! gives the CLI two seconds to leave, and kills it.
//!
//! # What it keeps
//!
//! The `initialize` answer also carries an `account` object, and on a signed-in
//! CLI that holds the person's email address and organization. The answer is
//! read into a type with a `models` field and nothing else, so `account` is
//! never deserialized, stored, logged or returned. No line the CLI writes is
//! logged; a failure logs the response's subtype and the CLI's own error text
//! cut to 200 characters. Sign-in state comes from the CLI's `auth status`
//! probe, which the read runs first, never from `account`.
//!
//! # How a row becomes a model
//!
//! The id is the row's `resolvedModel`, the plain model id, never its `value`:
//! a value can be an alias that moves when the CLI's alias map moves (`sonnet`)
//! or a variant that can bill usage credits (`claude-fable-5-2[1m]`), and
//! Biorouter does not parse it to tell which. Rows with the same id merge, and
//! each `value` is kept as an alias so a typed `opus` finds its row. The row
//! whose value is `default` marks the CLI's own default. A row with no
//! `resolvedModel` is left out, and its value logged once.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};

use super::KIND;
use crate::providers::coding_agent::catalog::{CatalogModel, ReaderOutcome};
use crate::providers::coding_agent::discovery::{self, AuthState};
use crate::providers::coding_agent::{self, env as agent_env};

/// The arguments of a listing run: the turn's isolation flags, stream-json in
/// both directions, and nothing that names a model or a tool server.
const LISTING_ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--setting-sources",
    "",
    "--strict-mcp-config",
    "--tools",
    "",
    "--no-session-persistence",
];

/// How long the CLI gets to leave after its answer, once stdin is closed.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// The whole read, sign-in probe and both requests included. It ends before the
/// catalog's own bound (`REFRESH_BOUND`, 15 s) with room for [`CLOSE_GRACE`], so
/// this reader always kills and reaps its own child rather than leaving that to
/// a dropped future.
const READ_DEADLINE: Duration = Duration::from_secs(12);

/// How much of the CLI's stderr is kept for a failure's detail.
const STDERR_CAP: usize = 16 * 1024;

/// How much of the CLI's own error text reaches a log line.
const ERROR_TEXT_CAP: usize = 200;

/// The effort levels every row of both measured CLIs lists, in order.
pub(super) const CLI_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// What a listing run needs: which binary, which profile, and (for tests) a
/// shorter bound.
#[derive(Clone, Debug)]
pub(super) struct ListingTarget {
    pub(super) command: PathBuf,
    pub(super) profile_home: Option<PathBuf>,
    pub(super) list_bound: Option<Duration>,
}

impl ListingTarget {
    /// The catalog's reader: the uncached sign-in probe, then the listing run.
    pub(super) async fn read(self) -> ReaderOutcome {
        let started = Instant::now();
        let auth = discovery::probe_auth(KIND, &self.command, self.profile_home.as_deref()).await;
        match auth {
            AuthState::SignedInSubscription { .. } => {}
            AuthState::SignedOut => return ReaderOutcome::SignedOut,
            AuthState::SignedInWithApiKey => {
                let refusal = coding_agent::unavailable_error(
                    KIND,
                    &discovery::availability(
                        KIND,
                        Some(&self.command),
                        None,
                        auth,
                        self.profile_home.as_deref(),
                    ),
                );
                return ReaderOutcome::Refused(super::refusal_text(refusal));
            }
            AuthState::NotInstalled => {
                return ReaderOutcome::Failed("the CLI could not be found".into())
            }
            AuthState::Indeterminate { detail } => return ReaderOutcome::Failed(detail),
        }
        let bound = self
            .list_bound
            .unwrap_or_else(|| READ_DEADLINE.saturating_sub(started.elapsed()));
        self.list(bound).await
    }

    /// Start the CLI, ask for its models, and stop it. `bound` covers both
    /// requests; a CLI that has not answered by then is killed.
    pub(super) async fn list(&self, bound: Duration) -> ReaderOutcome {
        let cwd = match tempfile::tempdir() {
            Ok(cwd) => cwd,
            Err(error) => {
                return ReaderOutcome::Failed(format!("could not make a working folder: {error}"))
            }
        };
        let mut child = match self.command(cwd.path()).spawn() {
            Ok(child) => child,
            Err(error) => {
                return ReaderOutcome::Failed(format!("could not start the CLI: {error}"))
            }
        };
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill().await;
            return ReaderOutcome::Failed("the CLI's pipes were not available".into());
        };
        let stderr_task = tokio::spawn(read_capped(stderr));
        let mut lines = BufReader::new(stdout).lines();

        let conversation = tokio::time::timeout(bound, converse(&mut stdin, &mut lines))
            .await
            .unwrap_or(Conversation::TimedOut);

        drop(stdin);
        drop(lines);
        let timed_out = matches!(conversation, Conversation::TimedOut);
        // An answered CLI leaves on its own once stdin closes; a silent one is
        // stopped at once. `kill` waits, so the child is reaped either way.
        if timed_out
            || tokio::time::timeout(CLOSE_GRACE, child.wait())
                .await
                .is_err()
        {
            let _ = child.kill().await;
        }
        let stderr = match tokio::time::timeout(Duration::from_secs(1), stderr_task).await {
            Ok(Ok(text)) => text,
            _ => String::new(),
        };

        match conversation {
            Conversation::Listed(rows) => {
                let models = catalog_rows(&rows);
                if models.is_empty() {
                    ReaderOutcome::Failed("the CLI listed no model with a resolved id".into())
                } else {
                    ReaderOutcome::Listed(models)
                }
            }
            Conversation::Refused { subtype, error } => {
                tracing::info!(subtype = %subtype, "Claude Code answered neither model request");
                ReaderOutcome::Failed(format!(
                    "the CLI answered both model requests with `{subtype}`: {error}"
                ))
            }
            Conversation::Closed => ReaderOutcome::Failed(format!(
                "the CLI exited before it listed its models{}",
                first_line(&stderr)
                    .map(|line| format!(": {line}"))
                    .unwrap_or_default()
            )),
            Conversation::WriteFailed => {
                ReaderOutcome::Failed("the CLI stopped reading before it was asked".into())
            }
            Conversation::TimedOut => ReaderOutcome::Failed(format!(
                "the CLI did not answer within {} ms and was stopped",
                bound.as_millis()
            )),
        }
    }

    /// The child for a listing run, built the way a turn's is: the resolved
    /// binary, the augmented `PATH`, the profile, and the credential scrub last.
    fn command(&self, cwd: &Path) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.command);
        cmd.args(LISTING_ARGS);
        cmd.current_dir(cwd);
        if let Some(path) = super::child_search_path(&self.command) {
            cmd.env("PATH", path);
        }
        if let Some(home) = &self.profile_home {
            agent_env::select_native_profile(&mut cmd, KIND, home);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // LAST, after every arg and env: see `command_for`.
        agent_env::configure_subscription_child(&mut cmd);
        cmd
    }
}

/// How the exchange with the CLI ended.
enum Conversation {
    /// The `models` array of the answer that carried one.
    Listed(Vec<Value>),
    /// Both requests were refused (the second one's subtype and text).
    Refused { subtype: String, error: String },
    /// stdout ended before an answer.
    Closed,
    /// The CLI stopped reading its input.
    WriteFailed,
    /// No answer within the bound.
    TimedOut,
}

/// One answer to one request.
enum Answer {
    Success(Option<Vec<Value>>),
    Error { subtype: String, error: String },
}

/// `initialize`, then `list_models` when `initialize` is refused or carries no
/// `models`. Never anything else.
async fn converse<W, R>(stdin: &mut W, lines: &mut tokio::io::Lines<R>) -> Conversation
where
    W: AsyncWrite + Unpin,
    R: AsyncBufRead + Unpin,
{
    let id = format!(
        "biorouter-models-{}",
        NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
    );
    if write_request(stdin, &id, "initialize").await.is_err() {
        return Conversation::WriteFailed;
    }
    match answer(lines, &id).await {
        None => return Conversation::Closed,
        Some(Answer::Success(Some(rows))) => return Conversation::Listed(rows),
        Some(Answer::Success(None)) => {}
        Some(Answer::Error { subtype, .. }) => {
            tracing::debug!(subtype = %subtype, "Claude Code refused `initialize`");
        }
    }

    let fallback = format!("{id}-l");
    if write_request(stdin, &fallback, "list_models")
        .await
        .is_err()
    {
        return Conversation::WriteFailed;
    }
    match answer(lines, &fallback).await {
        None => Conversation::Closed,
        Some(Answer::Success(Some(rows))) => Conversation::Listed(rows),
        Some(Answer::Success(None)) => Conversation::Refused {
            subtype: "success".into(),
            error: "the answer carried no models".into(),
        },
        Some(Answer::Error { subtype, error }) => Conversation::Refused { subtype, error },
    }
}

async fn write_request<W: AsyncWrite + Unpin>(
    stdin: &mut W,
    request_id: &str,
    subtype: &str,
) -> std::io::Result<()> {
    let line = serde_json::json!({
        "type": "control_request",
        "request_id": request_id,
        "request": { "subtype": subtype },
    })
    .to_string();
    stdin.write_all(line.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await
}

/// A stdout line, read only as far as a control response's routing fields
/// and its `models`. Every other field, `account` among them, is skipped
/// unread.
#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "type", default)]
    kind: Option<Value>,
    #[serde(default)]
    response: Option<Control>,
}

#[derive(Deserialize)]
struct Control {
    #[serde(default)]
    subtype: Option<Value>,
    #[serde(default)]
    request_id: Option<Value>,
    #[serde(default)]
    response: Option<ModelsOnly>,
    #[serde(default)]
    error: Option<Value>,
}

/// The body of a successful answer, with its `models` and nothing else.
#[derive(Deserialize)]
struct ModelsOnly {
    #[serde(default)]
    models: Option<Value>,
}

/// Read stdout until the answer to `request_id`, skipping every other line.
/// `None` when stdout ends first.
async fn answer<R: AsyncBufRead + Unpin>(
    lines: &mut tokio::io::Lines<R>,
    request_id: &str,
) -> Option<Answer> {
    loop {
        let line = lines.next_line().await.ok()??;
        if let Some(answer) = parse_answer(&line, request_id) {
            return Some(answer);
        }
    }
}

fn parse_answer(line: &str, request_id: &str) -> Option<Answer> {
    let envelope = serde_json::from_str::<Envelope>(line).ok()?;
    if envelope.kind.as_ref().and_then(Value::as_str) != Some("control_response") {
        return None;
    }
    let control = envelope.response?;
    if control.request_id.as_ref().and_then(Value::as_str) != Some(request_id) {
        return None;
    }
    let subtype = control
        .subtype
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if subtype == "success" {
        let rows = control
            .response
            .and_then(|body| body.models)
            .and_then(|models| match models {
                Value::Array(rows) => Some(rows),
                _ => None,
            });
        return Some(Answer::Success(rows));
    }
    let error = control
        .error
        .as_ref()
        .and_then(Value::as_str)
        .map(|text| cut(text, ERROR_TEXT_CAP))
        .unwrap_or_default();
    Some(Answer::Error { subtype, error })
}

/// The CLI's rows as catalog models, in the CLI's order. See the module header.
pub(super) fn catalog_rows(rows: &[Value]) -> Vec<CatalogModel> {
    let mut models: Vec<CatalogModel> = Vec::new();
    for row in rows {
        let text = |key: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let value = text("value");
        let Some(id) = text("resolvedModel") else {
            if let Some(value) = &value {
                note_dropped(value);
            }
            continue;
        };
        let index = match models.iter().position(|model| model.id == id) {
            Some(index) => index,
            None => {
                models.push(CatalogModel {
                    id: id.clone(),
                    display_name: None,
                    aliases: Vec::new(),
                    cli_default: false,
                    upgrade: None,
                    default_effort: None,
                    efforts: row_efforts(row),
                });
                models.len() - 1
            }
        };
        let model = &mut models[index];
        if let Some(value) = value {
            if value == "default" {
                model.cli_default = true;
            } else if model.display_name.is_none() {
                model.display_name = text("displayName");
            }
            if value != model.id && !model.aliases.contains(&value) {
                model.aliases.push(value);
            }
        }
    }
    models
}

/// A row's effort levels: none when it says it takes no effort, its own list
/// when it gives one, and the CLI's whole ladder when it says it takes effort
/// but lists none.
fn row_efforts(row: &Value) -> Vec<String> {
    if row.get("supportsEffort").and_then(Value::as_bool) == Some(false) {
        return Vec::new();
    }
    match row.get("supportedEffortLevels").and_then(Value::as_array) {
        Some(levels) => levels
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => CLI_EFFORTS.iter().map(|level| level.to_string()).collect(),
    }
}

/// Log a row with no resolved id once per value, so a CLI that stops sending
/// `resolvedModel` is visible without repeating on every read.
fn note_dropped(value: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let value = cut(value, 80);
    let first = SEEN
        .get_or_init(Default::default)
        .lock()
        .map(|mut seen| seen.insert(value.clone()))
        .unwrap_or(false);
    if first {
        tracing::info!(
            "Claude Code listed `{value}` with no resolved model id; it is left out of the picker"
        );
    }
}

async fn read_capped(mut stderr: tokio::process::ChildStderr) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let room = STDERR_CAP.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..read.min(room)]);
            }
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| cut(line, ERROR_TEXT_CAP))
}

fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}...")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED_IN: &str = include_str!(
        "../../../tests/fixtures/coding_agent/claude/initialize-2.1.337-signed-in.json"
    );
    const SIGNED_OUT: &str = include_str!(
        "../../../tests/fixtures/coding_agent/claude/initialize-2.1.337-signed-out.json"
    );
    const LIST_MODELS: &str =
        include_str!("../../../tests/fixtures/coding_agent/claude/list-models-2.1.323.json");
    const ERROR: &str =
        include_str!("../../../tests/fixtures/coding_agent/claude/initialize-error.json");

    fn rows(fixture: &str) -> Vec<Value> {
        let body: Value = serde_json::from_str(fixture).expect("fixture parses");
        body["models"].as_array().expect("models").clone()
    }

    /// A success frame on one line, as the CLI writes it; `body` may be a
    /// pretty-printed fixture.
    fn success(request_id: &str, body: &str) -> String {
        let body: Value = serde_json::from_str(body).unwrap();
        format!(
            r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{request_id}","response":{body}}}}}"#
        )
    }

    #[test]
    fn default_and_opus_merge_into_one_row_marked_as_the_clis_default() {
        let models = catalog_rows(&rows(SIGNED_IN));
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "claude-opus-5-5",
                "claude-fable-5-2",
                "claude-sonnet-5-5",
                "claude-haiku-5-5"
            ]
        );
        let opus = &models[0];
        assert!(opus.cli_default);
        assert_eq!(opus.display_name.as_deref(), Some("Opus"));
        assert_eq!(opus.aliases, ["default", "opus"]);
        assert_eq!(opus.efforts, CLI_EFFORTS);
        assert!(models[1..].iter().all(|m| !m.cli_default));
    }

    #[test]
    fn fable_is_the_plain_id_signed_in_and_signed_out() {
        for (fixture, alias) in [
            (SIGNED_IN, "claude-fable-5-2[1m]"),
            (SIGNED_OUT, "fable"),
            (LIST_MODELS, "fable"),
        ] {
            let models = catalog_rows(&rows(fixture));
            let fable = models
                .iter()
                .find(|m| m.answers_to(alias))
                .expect("fable row");
            assert_eq!(fable.id, "claude-fable-5-2");
            assert_eq!(fable.display_name.as_deref(), Some("Fable"));
        }
    }

    #[test]
    fn a_row_with_no_resolved_model_is_left_out() {
        let rows = vec![
            serde_json::json!({"value": "mystery", "displayName": "Mystery"}),
            serde_json::json!({"value": "sonnet", "resolvedModel": "claude-sonnet-5-5"}),
        ];
        let models = catalog_rows(&rows);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-sonnet-5-5");
        assert!(catalog_rows(&rows[..1]).is_empty());
    }

    #[test]
    fn a_row_that_takes_no_effort_lists_none() {
        let rows = vec![
            serde_json::json!({"value": "a", "resolvedModel": "a-1", "supportsEffort": false,
                "supportedEffortLevels": ["low"]}),
            serde_json::json!({"value": "b", "resolvedModel": "b-1", "supportsEffort": true}),
            serde_json::json!({"value": "c", "resolvedModel": "c-1", "supportsEffort": true,
                "supportedEffortLevels": ["low", "high"]}),
        ];
        let models = catalog_rows(&rows);
        assert!(models[0].efforts.is_empty());
        assert_eq!(models[1].efforts, CLI_EFFORTS);
        assert_eq!(models[2].efforts, ["low", "high"]);
    }

    #[test]
    fn only_the_answer_to_this_request_counts() {
        let body = r#"{"models":[{"value":"opus","resolvedModel":"claude-opus-5-5"}],
            "account":{"email":"someone","organization":"somewhere"}}"#;
        assert!(parse_answer(&success("other", body), "mine").is_none());
        assert!(parse_answer("not json", "mine").is_none());
        assert!(parse_answer(r#"{"type":"system","subtype":"init"}"#, "mine").is_none());
        match parse_answer(&success("mine", body), "mine") {
            Some(Answer::Success(Some(rows))) => assert_eq!(rows.len(), 1),
            _ => panic!("expected the models"),
        }
        let no_models = success("mine", r#"{"commands":[]}"#);
        assert!(matches!(
            parse_answer(&no_models, "mine"),
            Some(Answer::Success(None))
        ));
    }

    #[test]
    fn a_refusal_carries_its_subtype_and_cut_text() {
        let mut frame: Value = serde_json::from_str(ERROR).expect("fixture parses");
        frame["response"]["request_id"] = Value::from("mine");
        match parse_answer(&frame.to_string(), "mine") {
            Some(Answer::Error { subtype, error }) => {
                assert_eq!(subtype, "error");
                assert!(error.starts_with("Unsupported control request subtype"));
            }
            _ => panic!("expected the refusal"),
        }
        let long = "x".repeat(500);
        let frame = format!(
            r#"{{"type":"control_response","response":{{"subtype":"error","request_id":"mine","error":"{long}"}}}}"#
        );
        match parse_answer(&frame, "mine") {
            Some(Answer::Error { error, .. }) => assert_eq!(error.chars().count(), 203),
            _ => panic!("expected the refusal"),
        }
    }

    #[tokio::test]
    async fn a_refused_initialize_falls_back_to_list_models() {
        let (ours, theirs) = tokio::io::duplex(64 * 1024);
        let cli = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(theirs);
            let mut requests = BufReader::new(read).lines();
            let mut seen = Vec::new();
            while let Ok(Some(line)) = requests.next_line().await {
                let request: Value = serde_json::from_str(&line).unwrap();
                let id = request["request_id"].as_str().unwrap().to_string();
                let subtype = request["request"]["subtype"].as_str().unwrap().to_string();
                seen.push(subtype.clone());
                let reply = if subtype == "initialize" {
                    format!(
                        r#"{{"type":"control_response","response":{{"subtype":"error","request_id":"{id}","error":"Unsupported control request subtype: initialize"}}}}"#
                    )
                } else {
                    success(&id, LIST_MODELS.trim())
                };
                write.write_all(reply.as_bytes()).await.unwrap();
                write.write_all(b"\n").await.unwrap();
                if subtype == "list_models" {
                    break;
                }
            }
            seen
        });
        let (read, mut write) = tokio::io::split(ours);
        let mut lines = BufReader::new(read).lines();
        let conversation = converse(&mut write, &mut lines).await;
        let Conversation::Listed(rows) = conversation else {
            panic!("expected the list_models answer");
        };
        assert_eq!(catalog_rows(&rows).len(), 4);
        assert_eq!(cli.await.unwrap(), ["initialize", "list_models"]);
    }

    /// A refusal's text is the CLI's own and can name the account.
    #[test]
    fn a_refused_request_is_logged_by_its_subtype() {
        crate::test_tracing::unmarked_after(&["Claude Code refused `initialize`"], async {
            let (ours, theirs) = tokio::io::duplex(64 * 1024);
            let cli = tokio::spawn(async move {
                let (read, mut write) = tokio::io::split(theirs);
                let mut requests = BufReader::new(read).lines();
                for _ in 0..2 {
                    let line = requests.next_line().await.unwrap().unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let id = &request["request_id"];
                    let reply = format!(
                        r#"{{"type":"control_response","response":{{"subtype":"error","request_id":{id},"error":"zebraword"}}}}"#
                    );
                    write.write_all(reply.as_bytes()).await.unwrap();
                    write.write_all(b"\n").await.unwrap();
                }
            });
            let (read, mut write) = tokio::io::split(ours);
            let answer = converse(&mut write, &mut BufReader::new(read).lines()).await;
            assert!(matches!(answer, Conversation::Refused { .. }));
            cli.await.unwrap();
        });
    }
}
