//! Human-operated clients for the profile's shared daemon.
use crate::commands::needs_terminal;
use anyhow::{bail, ensure, Context, Result};
use biorouter::crew::observation::{ObserveEvent, ObserveRequest};
use biorouter::daemon_runtime::{self, Descriptor, Identity};
use serde_json::{json, Value};
use std::io::{IsTerminal, Read};
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;
use zeroize::Zeroizing;

pub struct CrewClient {
    descriptor: Descriptor,
    proof: Zeroizing<String>,
}

#[derive(Debug)]
pub struct DaemonRefusal {
    pub status: u16,
    pub kind: Option<String>,
    /// The broker's own code when the daemon forwarded a broker refusal (`name_taken`,
    /// `already_approved`, …): the body's `broker_code`, or the code inside an older daemon's
    /// `Crew broker refused request: {json}` text.
    pub broker_code: Option<String>,
    /// The daemon's `institution_refusal` beside its institution refusal: the model, who
    /// approved it, the workspace and its institution, for the desktop's sentence (Q2-76).
    pub institution_refusal: Option<Value>,
    /// The daemon's `connection_institution` beside an institution refusal about this
    /// computer's connection rather than the model (admission's "This connection is for …,
    /// but … belongs to …."). That refusal carries the model's details too, so this is what
    /// tells the two apart; it is never printed.
    pub connection_institution: Option<String>,
    message: String,
    /// The daemon's `detail`: OpenSSH's own words beside a failed connect, each line made
    /// terminal-safe on its own so the lines stay lines.
    detail: Option<String>,
    /// `actual_mode` and `expected_mode` beside a privacy-mode refusal (`crew_mode_mismatch`):
    /// the connection's mode and the one the request required.
    modes: Option<(String, String)>,
    /// The refusal's other machine-readable fields, as the daemon sent them ([`REFUSAL_FIELDS`]),
    /// bounded: what a script reads beside `code`, such as `actual_mode`, `institution_refusal`,
    /// `reason` or `connection_id` (AGT2-N5). Never printed as text.
    fields: serde_json::Map<String, Value>,
}

/// The optional fields of the daemon's `CrewError` a JSON failure carries through, beside the
/// `error`, `code`, `broker_code` and `detail` the CLI writes itself ([`CLI_WRITTEN_FIELDS`]).
/// The daemon's `request_id` is left out: the CLI's own is the one to retry with. A test in
/// `commands::crew` reads `CrewError` from `ui/desktop/openapi.json` and fails when a field is
/// in neither list, so a field the daemon adds is never silently dropped from JSON output.
pub const REFUSAL_FIELDS: &[&str] = &[
    "host",
    "is_host",
    "server_login",
    "host_username",
    "connection_id",
    "reason",
    "missing",
    "ssh_code",
    "workspace",
    "actual_mode",
    "expected_mode",
    "institution_refusal",
    "connection",
    "connection_institution",
    "institution",
    "workspace_institution",
    "institutions",
    "kind",
    "text",
    "candidates",
    "session_id",
    "run_id",
    "stopped_on_this_device",
    "remote_revocation_confirmed",
    "task_status",
    "task_status_error",
];

/// The `CrewError` fields a JSON failure writes from the CLI's own reading rather than copying
/// ([`REFUSAL_FIELDS`]): the sentence, the code, the CLI's request ID, and the broker's code and
/// OpenSSH's detail, which are checked before they are kept.
pub const CLI_WRITTEN_FIELDS: &[&str] = &["error", "code", "request_id", "broker_code", "detail"];

/// A daemon value kept for JSON output, bounded so a malformed answer cannot grow it: strings
/// to 4096 characters, lists to 64 items, objects to 32 fields, three levels deep.
fn bounded_field(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(text) => Value::String(text.chars().take(4096).collect()),
        Value::Array(items) if depth > 0 => Value::Array(
            items
                .iter()
                .take(64)
                .map(|item| bounded_field(item, depth - 1))
                .collect(),
        ),
        Value::Object(fields) if depth > 0 => Value::Object(
            fields
                .iter()
                .take(32)
                .map(|(key, item)| (key.clone(), bounded_field(item, depth - 1)))
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::Null,
        other => other.clone(),
    }
}

impl DaemonRefusal {
    /// The daemon's text, terminal-safe. For a broker refusal it is the broker's own
    /// `code: sentence`, with an older daemon's envelope removed.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// OpenSSH's own words beside a failed connect (`detail`), terminal-safe, when the daemon
    /// sent them.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// The connection's mode and the mode the request required, beside a privacy-mode refusal.
    pub fn modes(&self) -> Option<(&str, &str)> {
        self.modes
            .as_ref()
            .map(|(actual, expected)| (actual.as_str(), expected.as_str()))
    }

    /// The refusal's other fields ([`REFUSAL_FIELDS`]) that the daemon sent.
    pub fn fields(&self) -> &serde_json::Map<String, Value> {
        &self.fields
    }

    /// One of [`Self::fields`] as text, such as `reason` or `connection_id`.
    pub fn field_text(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }

    /// A refusal as the daemon would answer it with `body`, for a test elsewhere in the crate.
    /// It builds on every platform, like the parser it calls: the crew tests that use it are
    /// not Unix-only, and a Windows test build must still compile them.
    #[cfg(test)]
    pub fn for_test(status: u16, body: Value) -> Self {
        daemon_refusal(status, Some(&body), "Daemon refused the request")
    }

    /// A failure the daemon reported inside an answer rather than as a refusal: a setup job's
    /// `error`, `{code, message, detail, host}` (OW-9). It is read as a refusal with the same
    /// fields would be, so a person reads the same sentence and a script the same code, detail
    /// and host.
    pub fn reported(status: u16, error: &Value) -> Self {
        let body = json!({
            "error": error.get("message"),
            "code": error.get("code"),
            "detail": error.get("detail"),
            "host": error.get("host"),
        });
        daemon_refusal(status, Some(&body), "Crew setup failed")
    }
}

/// A refusal said in words for a person, keeping a stable code for JSON output. It is a
/// definite answer: nothing was changed, so no retry is offered.
#[derive(Debug)]
pub struct Restated {
    message: String,
    pub code: Option<&'static str>,
}

impl Restated {
    pub fn new(message: impl Into<String>, code: Option<&'static str>) -> Self {
        Self {
            message: message.into(),
            code,
        }
    }
}

impl std::fmt::Display for Restated {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Restated {}

/// A request the daemon never received (M16): hyper handed it back unsent, because the
/// connection could not take it (it was not ready yet, or it closed first). Nothing reached the
/// daemon, so running the command again is always safe, and no retry ID is needed.
#[derive(Debug)]
pub struct NotSent {
    cause: String,
}

impl NotSent {
    /// What a person reads: the connection, then that nothing was sent.
    pub const SENTENCE: &'static str =
        "The daemon connection wasn't ready. Nothing was sent; run it again.";
    /// The JSON code beside [`Self::SENTENCE`], the daemon's own code for the same outcome.
    pub const CODE: &'static str = "crew_not_sent";

    #[cfg(unix)]
    fn new(cause: impl std::fmt::Display) -> Self {
        Self {
            cause: cause.to_string(),
        }
    }

    /// One for a test elsewhere in the crate.
    #[cfg(test)]
    pub fn for_test() -> Self {
        Self {
            cause: "connection was not ready".to_owned(),
        }
    }

    /// hyper's own words, for a log or a bug report.
    pub fn cause(&self) -> &str {
        &self.cause
    }
}

impl std::fmt::Display for NotSent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(Self::SENTENCE)
    }
}

impl std::error::Error for NotSent {}

/// Send `request` once `sender`'s connection can take it, and wait up to `timeout` for the
/// answer.
///
/// Every connection here carries two requests: the identity check, then the request itself.
/// hyper lets the first through at once, but takes the next only after the connection task
/// has finished the previous answer, and that task runs on another thread. Sending without
/// waiting was refused as "connection was not ready" about once in a thousand (M16). A request
/// the connection hands back unsent is [`NotSent`]; one that failed after it was written keeps
/// hyper's error, because its outcome is not known.
#[cfg(unix)]
async fn send_when_ready<B>(
    sender: &mut hyper::client::conn::http1::SendRequest<B>,
    request: hyper::Request<B>,
    timeout: Duration,
) -> Result<hyper::Response<hyper::body::Incoming>>
where
    B: hyper::body::Body + 'static,
{
    match tokio::time::timeout(Duration::from_secs(5), sender.ready()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(NotSent::new(error).into()),
        Err(_) => return Err(NotSent::new("the connection did not become ready in time").into()),
    }
    match tokio::time::timeout(timeout, sender.try_send_request(request)).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(mut error)) => {
            if error.take_message().is_some() {
                Err(NotSent::new(error.into_error()).into())
            } else {
                Err(error.into_error().into())
            }
        }
        Err(elapsed) => Err(elapsed.into()),
    }
}

/// What `daemon status` and `--no-start` say when no daemon is running, whether it never
/// started or it died and left its discovery record behind.
pub const DAEMON_NOT_RUNNING: &str = "No Biorouter daemon is running for this profile.";
/// The JSON code beside [`DAEMON_NOT_RUNNING`].
pub const DAEMON_NOT_RUNNING_CODE: &str = "crew_daemon_not_running";
/// A running daemon this command cannot use and, under `--no-start`, may not replace: it was
/// started by an older Biorouter, or its saved user-action key is missing or refused.
pub const DAEMON_NEEDS_RESTART: &str = "The running Biorouter daemon was started by an older version of Biorouter, so this command cannot use it. Run biorouter crew daemon stop, then run this command again.";
/// The JSON code beside [`DAEMON_NEEDS_RESTART`].
pub const DAEMON_NEEDS_RESTART_CODE: &str = "crew_daemon_needs_restart";
/// The shared daemon's saved approval key is available from a person's terminal.
pub const AGENT_SHELL_NO_KEY: &str = "An agent's shell can't use your Biorouter approval key, so this command can't reach the shared daemon from here. Run it in your own terminal. In a chat, Crew is crew__read and crew__change.";
/// The JSON code beside [`AGENT_SHELL_NO_KEY`].
pub const AGENT_SHELL_NO_KEY_CODE: &str = "crew_agent_shell_no_approval_key";
/// How long a reader waits for the starter of a just published daemon to save its key.
#[cfg(unix)]
const KEY_FILE_GRACE: Duration = Duration::from_secs(5);
/// Crew from a terminal needs the shared daemon's Unix socket.
pub const PLATFORM_UNSUPPORTED: &str =
    "Shared Crew daemon IPC is unavailable on this platform. biorouter crew runs on macOS and Linux.";
/// The JSON code beside [`PLATFORM_UNSUPPORTED`].
pub const PLATFORM_UNSUPPORTED_CODE: &str = "crew_platform_unsupported";
/// A hidden prompt with no terminal to show it on.
const SECRET_NEEDS_A_TERMINAL: &str = "Biorouter needs a terminal to ask for the vault passphrase without showing it. In a script, add --passphrase-stdin and send the passphrase as the first line of standard input.";
const NEW_VAULT_PASSPHRASE: &str = "New vault passphrase:";
const VAULT_PASSPHRASE: &str = "Vault passphrase:";
const VAULT_PASSPHRASE_AGAIN: &str = "Type the same vault passphrase again:";
const VAULT_PASSPHRASES_DIFFER: &str = "The two passphrases don't match. The vault was not set up.";

/// Crew needs the shared daemon's Unix socket; on any other platform every command says so
/// before it asks for anything.
pub fn require_supported_platform(unix: bool) -> Result<()> {
    if unix {
        Ok(())
    } else {
        Err(Restated::new(PLATFORM_UNSUPPORTED, Some(PLATFORM_UNSUPPORTED_CODE)).into())
    }
}

/// True when the daemon refused the user-action key itself (as opposed to anything else going
/// wrong): the daemon holds a different key, so this command cannot use it.
#[cfg(unix)]
fn key_refused(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonRefusal>()
        .is_some_and(|refused| refused.status == 403)
}

fn daemon_needs_restart() -> anyhow::Error {
    Restated::new(DAEMON_NEEDS_RESTART, Some(DAEMON_NEEDS_RESTART_CODE)).into()
}

fn daemon_not_running() -> anyhow::Error {
    Restated::new(DAEMON_NOT_RUNNING, Some(DAEMON_NOT_RUNNING_CODE)).into()
}

impl std::fmt::Display for DaemonRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Daemon returned {}: {}",
            self.status, self.message
        )
    }
}

impl std::error::Error for DaemonRefusal {}

fn daemon_refusal(status: u16, value: Option<&Value>, fallback: &str) -> DaemonRefusal {
    let message = value
        .and_then(|value| value.get("error").or_else(|| value.get("message")))
        .and_then(Value::as_str)
        .unwrap_or(fallback);
    // An older daemon forwarded a broker refusal as `Crew broker refused request: {json}`.
    let legacy = legacy_broker_refusal(message);
    let broker_code = value
        .and_then(|value| value.get("broker_code"))
        .and_then(Value::as_str)
        .and_then(broker_code_text)
        .or_else(|| legacy.as_ref().map(|(code, _)| code.clone()));
    let message = legacy.as_ref().map_or(message, |(_, text)| text.as_str());
    let detail = value
        .and_then(|value| value.get("detail"))
        .and_then(Value::as_str)
        .map(|detail| terminal_safe_lines(&detail.chars().take(4096).collect::<String>()))
        .filter(|detail| !detail.trim().is_empty());
    // A mode is one of two words: anything else is not one and is dropped, not printed.
    let mode = |key: &str| {
        value
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .filter(|mode| matches!(*mode, "private" | "public"))
            .map(str::to_owned)
    };
    let modes = mode("actual_mode").zip(mode("expected_mode"));
    let fields = REFUSAL_FIELDS
        .iter()
        .filter_map(|key| {
            let field = value?.get(*key)?;
            (!field.is_null()).then(|| ((*key).to_owned(), bounded_field(field, 3)))
        })
        .collect();
    DaemonRefusal {
        status,
        detail,
        modes,
        fields,
        kind: value
            .and_then(|value| value.get("status").or_else(|| value.get("code")))
            .and_then(Value::as_str)
            .map(|kind| kind.chars().take(128).collect()),
        broker_code,
        institution_refusal: value
            .and_then(|value| value.get("institution_refusal"))
            .filter(|details| details.is_object())
            .cloned(),
        connection_institution: value
            .and_then(|value| value.get("connection_institution"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|institution| !institution.is_empty())
            .map(|institution| terminal_safe(&institution.chars().take(128).collect::<String>())),
        message: terminal_safe(&message.chars().take(1024).collect::<String>()),
    }
}

/// What an older daemon wrote before the broker's JSON error object.
const LEGACY_BROKER_REFUSAL: &str = "Crew broker refused request: ";

/// A broker code as the broker writes one (`[a-z][a-z0-9_]*`), capped like `kind`. Anything
/// else is not a code and is dropped rather than printed.
fn broker_code_text(code: &str) -> Option<String> {
    let mut chars = code.chars();
    let shaped = chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
    shaped.then(|| code.chars().take(128).collect())
}

/// `Crew broker refused request: {"code":…,"message":…}` from a daemon that predates
/// `broker_code`: the code, and the broker's own text (its message, else the code alone).
fn legacy_broker_refusal(text: &str) -> Option<(String, String)> {
    let encoded = text.trim().strip_prefix(LEGACY_BROKER_REFUSAL)?;
    let error = serde_json::from_str::<Value>(encoded).ok()?;
    let code = broker_code_text(error.get("code")?.as_str()?)?;
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .unwrap_or(&code)
        .to_owned();
    Some((code, message))
}

/// The daemon's sentence exactly, quotes and apostrophes included, with only what a terminal
/// would act on escaped: control characters and invisible formatting. `escape_debug` used to
/// run here and printed `the model\'s` in text and `model\\'s` in JSON, so a script matching
/// the daemon's canonical sentence missed it.
fn terminal_safe(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    for ch in message.chars() {
        if ch.is_control() || biorouter::utils::is_invisible_formatting(ch) {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
    }
    out
}

/// [`terminal_safe`] line by line: the line breaks stay, and nothing else a terminal acts on.
fn terminal_safe_lines(text: &str) -> String {
    text.split('\n')
        .map(|line| terminal_safe(line.strip_suffix('\r').unwrap_or(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

impl CrewClient {
    #[cfg(all(test, unix))]
    pub(crate) fn for_test(descriptor: Descriptor, proof: &str) -> Self {
        Self {
            descriptor,
            proof: Zeroizing::new(proof.to_owned()),
        }
    }

    pub async fn connect(no_start: bool) -> Result<Self> {
        Self::connect_with_input(no_start, false).await
    }

    /// Connect to this profile's shared daemon with the user-action key its starter saved,
    /// asking nothing. A daemon this command cannot use (started by an older Biorouter, or
    /// its key missing or refused) is stopped and replaced, unless `no_start` forbids it.
    /// `approval_key_stdin` is accepted for compatibility: the first line of standard input
    /// is read and ignored.
    pub async fn connect_with_input(no_start: bool, approval_key_stdin: bool) -> Result<Self> {
        discard_legacy_approval_line(approval_key_stdin).await?;
        if let Some(descriptor) = discover_shared_daemon().await? {
            if let Some(client) = Self::with_saved_key(descriptor.clone()).await? {
                return Ok(client);
            }
            if no_start {
                return Err(daemon_needs_restart());
            }
            stop_by_signal(&descriptor).await?;
        } else if no_start {
            return Err(Restated::new(
                format!("{DAEMON_NOT_RUNNING} Start one with biorouter crew daemon start, then run this command again."),
                Some(DAEMON_NOT_RUNNING_CODE),
            )
            .into());
        }
        start_daemon().await
    }

    /// A client for the running daemon `descriptor`, with its saved key, when that key exists
    /// and the daemon accepts it; `None` when this command cannot use the daemon.
    async fn with_saved_key(descriptor: Descriptor) -> Result<Option<Self>> {
        needs_terminal::require(!needs_terminal::in_agent_shell(), AGENT_SHELL_NO_KEY)?;
        #[cfg(not(unix))]
        {
            let _ = descriptor;
            bail!("Shared Crew daemon IPC is unavailable on this platform");
        }
        #[cfg(unix)]
        {
            if !descriptor.user_action_installed {
                return Ok(None);
            }
            // The starter saves the key right after the daemon publishes, so a daemon that
            // appeared a moment ago may not have one yet.
            let deadline = tokio::time::Instant::now() + KEY_FILE_GRACE;
            let proof = loop {
                match daemon_runtime::read_user_action_key(&descriptor) {
                    Ok(Some(key)) => break key,
                    Ok(None) | Err(_) if tokio::time::Instant::now() < deadline => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    Ok(None) | Err(_) => return Ok(None),
                }
            };
            let client = Self { descriptor, proof };
            match client.request("GET", "/crew/connections", None).await {
                Ok(_) => Ok(Some(client)),
                Err(error) if key_refused(&error) => Ok(None),
                Err(error) => Err(error),
            }
        }
    }

    pub async fn request(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        request(
            &self.descriptor,
            Some(self.proof.as_str()),
            method,
            path,
            body,
        )
        .await
    }

    pub async fn request_text(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<String> {
        #[cfg(not(unix))]
        {
            let _ = (method, path, body);
            bail!("Shared daemon IPC is unavailable on this platform");
        }
        #[cfg(unix)]
        {
            let (response, _connection) = self
                .authenticated_response(method, path, body, "application/json, text/plain")
                .await?;
            let content_type = response_media_type(&response)?;
            let bytes = bounded_response(response, 16 * 1024 * 1024).await?;
            if bytes.is_empty() {
                return Ok(String::new());
            }
            let text = String::from_utf8(bytes.to_vec()).context("Daemon response is not UTF-8")?;
            match content_type.as_str() {
                "application/json" => {
                    serde_json::from_str::<Value>(&text).context("Invalid daemon JSON response")?;
                }
                "text/plain" => (),
                _ => bail!("Daemon returned an unsupported response content type"),
            }
            Ok(text)
        }
    }

    pub async fn event_stream(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<DaemonEventStream> {
        #[cfg(not(unix))]
        {
            let _ = (method, path, body);
            bail!("Shared daemon event streaming is unavailable on this platform");
        }
        #[cfg(unix)]
        {
            let (response, connection) = self
                .authenticated_response(method, path, body, "text/event-stream")
                .await?;
            ensure!(
                response_media_type(&response)? == "text/event-stream",
                "Daemon returned an invalid event stream content type"
            );
            Ok(DaemonEventStream {
                body: response.into_body(),
                connection,
                chunk: bytes::Bytes::new(),
                decoder: EventDecoder::default(),
                ended: false,
            })
        }
    }

    #[cfg(unix)]
    async fn authenticated_response(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        accept: &str,
    ) -> Result<(hyper::Response<hyper::body::Incoming>, ObserverConnection)> {
        use http_body_util::Full;
        ensure!(
            path.starts_with('/') && !path.starts_with("//") && !path.contains(['\r', '\n']),
            "Invalid daemon request path"
        );
        let (mut sender, connection) = verified_observer_connection(&self.descriptor).await?;
        let has_json_body = body.is_some();
        let bytes = body
            .map(|body| serde_json::to_vec(&body))
            .transpose()?
            .unwrap_or_default();
        ensure!(
            bytes.len() <= 16 * 1024 * 1024,
            "Daemon request exceeds 16 MiB"
        );
        let mut request = hyper::Request::builder()
            .method(method)
            .uri(path)
            .header("Host", "localhost")
            .header("Accept", accept)
            .header("X-Secret-Key", &self.descriptor.api_secret)
            .header("X-Daemon-Instance", &self.descriptor.instance_id)
            .header("X-User-Action", self.proof.as_str());
        if accept == "text/event-stream" {
            request = request.header("X-Card-Endings", "1");
        }
        if has_json_body {
            request = request.header("Content-Type", "application/json");
        }
        let request = request.body(Full::new(bytes::Bytes::from(bytes)))?;
        let response = send_when_ready(&mut sender, request, Duration::from_secs(180))
            .await
            .map_err(|error| {
                if error.is::<tokio::time::error::Elapsed>() {
                    error
                        .context("Daemon response timed out; inspect session state before retrying")
                } else {
                    error
                }
            })?;
        if !response.status().is_success() {
            let status = response.status();
            let bytes = bounded_response(response, 16 * 1024)
                .await
                .with_context(|| format!("Daemon returned {status}; refusal body unavailable"))?;
            let value = serde_json::from_slice::<Value>(&bytes).ok();
            return Err(daemon_refusal(
                status.as_u16(),
                value.as_ref(),
                std::str::from_utf8(&bytes).unwrap_or("Request refused; check the daemon"),
            )
            .into());
        }
        Ok((response, connection))
    }

    /// Follow the daemon's observer at `path`, handing each frame to `on_frame`, which may
    /// wait (to look up an attachment's name, say) before the next frame is read.
    pub async fn observe<F, Fut>(
        &self,
        path: &str,
        body: &ObserveRequest,
        on_frame: F,
    ) -> Result<Option<String>>
    where
        F: FnMut(ObserveEvent) -> Fut,
        Fut: std::future::Future<Output = Result<std::ops::ControlFlow<Option<String>>>>,
    {
        #[cfg(not(unix))]
        {
            let _ = (path, body, on_frame);
            bail!("Shared Crew daemon IPC is unavailable on this platform");
        }
        #[cfg(unix)]
        {
            use bytes::Bytes;
            use http_body_util::Full;
            use hyper::Request;
            ensure!(
                path.starts_with('/') && !path.starts_with("//") && !path.contains(['\r', '\n']),
                "Invalid daemon observer path"
            );
            let (mut sender, _connection) = verified_observer_connection(&self.descriptor).await?;
            let request = Request::builder()
                .method("POST")
                .uri(path)
                .header("Host", "localhost")
                .header("Content-Type", "application/json")
                .header("Accept", "application/x-ndjson")
                .header("X-Secret-Key", &self.descriptor.api_secret)
                .header("X-Daemon-Instance", &self.descriptor.instance_id)
                .header("X-User-Action", self.proof.as_str())
                .body(Full::new(Bytes::from(serde_json::to_vec(body)?)))?;
            let response = send_when_ready(&mut sender, request, Duration::from_secs(180)).await?;
            ensure!(
                response.status().is_success(),
                "Crew observer refused ({}); check the connection and daemon",
                response.status()
            );
            ensure!(
                response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.split(';').next() == Some("application/x-ndjson")),
                "Daemon returned an invalid observer content type"
            );
            tokio::time::timeout(
                Duration::from_secs(610),
                read_observer_frames(response.into_body(), on_frame),
            )
            .await
            .context("Crew observation timed out without a reconnect frame; inspect connection status before watching again")?
        }
    }

    /// `crew auth`: sign in to a saved connection's server, and succeed only once the daemon has
    /// verified and kept the connection behind the sign-in.
    pub async fn authenticate_ssh(&self, connection_id: &str) -> Result<Value> {
        // SF2-N6: the usage refusal (exit 2, `crew_needs_terminal`), like every other command
        // that needs a person at a terminal, before anything else is checked.
        #[cfg(unix)]
        sign_in_possible(std::io::stdin().is_terminal() && std::io::stdout().is_terminal())?;
        ensure!(
            connection_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "Invalid connection ID"
        );
        let signed_in = self
            .authenticate_ssh_at(
                &format!("/crew/connections/{connection_id}/authentication"),
                AUTH_NEEDS_A_TERMINAL,
            )
            .await?;
        ensure!(
            signed_in["authenticated"].as_bool() == Some(true),
            "SSH authentication ended before the daemon verified and retained the broker connection"
        );
        Ok(signed_in)
    }

    /// The sign-in terminal the daemon prepares at `prepare_path`: a saved connection's
    /// `…/authentication`, or a setup job's `/crew/setup/{job}/authentication` (OW-9), whose
    /// sign-in setup then rides. The server's own prompts (a password, a key's passphrase, a
    /// verification code) are shown here in raw mode and answered from this keyboard. A host
    /// key is never asked here: every Crew ssh runs with `StrictHostKeyChecking yes`, so an
    /// unknown or changed key is refused before any prompt. The terminal itself is
    /// `GET /crew/authentication/{id}/terminal` either way. `no_terminal` is the usage refusal
    /// said when there is no terminal to sign in at.
    ///
    /// Answers `{authentication_id, exit_code, authenticated}`. Whether that sign-in is what
    /// the caller needed is the caller's to judge: setup asks its job, `crew auth` requires
    /// `authenticated`.
    pub async fn authenticate_ssh_at(
        &self,
        prepare_path: &str,
        no_terminal: &str,
    ) -> Result<Value> {
        #[cfg(not(unix))]
        {
            let _ = (prepare_path, no_terminal);
            bail!("Shared Crew terminal authentication is unavailable on this platform");
        }
        #[cfg(unix)]
        {
            use crossterm::{
                event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers},
                terminal,
            };
            use futures::{SinkExt, StreamExt};
            use tokio_tungstenite::tungstenite::Message;
            needs_terminal::require(
                std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
                no_terminal,
            )?;
            ensure!(
                prepare_path.starts_with("/crew/")
                    && prepare_path.ends_with("/authentication")
                    && prepare_path
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_/".contains(&b)),
                "Invalid sign-in path"
            );
            let controller = uuid::Uuid::new_v4().to_string();
            // A pty a script opened (`ssh -tt`) can report 0x0, which the daemon refuses.
            let (cols, rows) = terminal::size().map_or(DEFAULT_SIGN_IN_SIZE, |(cols, rows)| {
                sign_in_terminal_size(cols, rows)
            });
            let started = self.request("POST", prepare_path, Some(json!({"request_id": uuid::Uuid::new_v4().to_string(), "controller_id": controller, "cols": cols, "rows": rows}))).await?;
            let id = started["authentication_id"]
                .as_str()
                .context("Daemon returned no authentication ID")?;
            let path = format!("/crew/authentication/{id}/terminal");
            let mut socket =
                authenticated_terminal_socket(&self.descriptor, &self.proof, &path, &controller)
                    .await?;
            terminal::enable_raw_mode()?;
            struct RawTerminal;
            impl Drop for RawTerminal {
                fn drop(&mut self) {
                    let _ = crate::commands::shared_conversation::discard_terminal_input();
                    let _ = crossterm::terminal::disable_raw_mode();
                }
            }
            let _raw = RawTerminal;
            let mut input = EventStream::new();
            let mut exit_code = None;
            let mut authenticated = false;
            loop {
                tokio::select! {
                    frame = socket.next() => match frame {
                        Some(Ok(Message::Binary(bytes))) => { use std::io::Write; std::io::stdout().write_all(&bytes)?; std::io::stdout().flush()?; },
                        Some(Ok(Message::Text(text))) => {
                            let value: Value = serde_json::from_str(&text)?;
                            if value["type"] == "exit" { exit_code = value["exit_code"].as_i64(); authenticated = value["authenticated"].as_bool() == Some(true); break; }
                            if value["type"] == "error" {
                                if let Some(missing) = bridge_missing_frame(&value) {
                                    return Err(missing.into());
                                }
                                let message = value.get("code").and_then(Value::as_str)
                                    .and_then(biorouter::crew::authentication::terminal_failure_message)
                                    .unwrap_or("SSH authentication ended; inspect the daemon's connection status");
                                bail!("{message}");
                            }
                        },
                        Some(Ok(Message::Ping(data))) => socket.send(Message::Pong(data)).await?,
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Err(error)) => return Err(error.into()),
                        _ => (),
                    },
                    event = input.next() => match event {
                        Some(Ok(Event::Resize(cols, rows))) => {
                            let (cols, rows) = sign_in_terminal_size(cols, rows);
                            socket.send(Message::Text(json!({"type":"resize","cols":cols,"rows":rows}).to_string().into())).await?;
                        }
                        Some(Ok(Event::Key(key))) if key.kind != KeyEventKind::Release => {
                            let data = match key.code {
                                KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::CONTROL) && c.is_ascii() => Some(((c.to_ascii_lowercase() as u8) & 0x1f) as char),
                                KeyCode::Char(c) => Some(c), KeyCode::Enter => Some('\r'), KeyCode::Backspace => Some('\x7f'),
                                KeyCode::Tab => Some('\t'), KeyCode::Esc => Some('\x1b'), _ => None,
                            };
                            if let Some(data) = data { socket.send(Message::Text(json!({"type":"input","data":data.to_string()}).to_string().into())).await?; }
                        },
                        Some(Ok(Event::Paste(data))) => { ensure!(data.len() <= 4096, "Terminal paste exceeds 4096 bytes"); socket.send(Message::Text(json!({"type":"input","data":data}).to_string().into())).await?; },
                        Some(Err(error)) => return Err(error.into()),
                        None => break,
                        _ => (),
                    }
                }
            }
            socket.close(None).await.ok();
            Ok(json!({"authentication_id":id,"exit_code":exit_code,"authenticated":authenticated}))
        }
    }
}

/// The sign-in terminal's error frame for a sign-in that worked on a server with no Crew in the
/// account (C13, C28): its `code` stays `crew_handoff_failed` for older clients, and
/// `bridge_missing: true` says what it is. Read as the connect failure it is,
/// `crew_bridge_missing`, so the person is told to set Crew up, and `crew join` and setup act on
/// it. `None` for any other frame.
#[cfg_attr(not(unix), allow(dead_code))]
fn bridge_missing_frame(frame: &Value) -> Option<DaemonRefusal> {
    (frame["type"] == "error" && frame["bridge_missing"].as_bool() == Some(true)).then(|| {
        DaemonRefusal::reported(
            409,
            &json!({"code": "crew_bridge_missing", "message": frame.get("error")}),
        )
    })
}

/// What `crew auth` says with no terminal to show the server's prompts in (SF2-N6). A server that
/// takes this computer's SSH key alone needs no prompt, so `connect` is named for it. It names
/// no host-key prompt: Crew's ssh never shows one (`StrictHostKeyChecking yes`).
pub const AUTH_NEEDS_A_TERMINAL: &str = "Signing in needs a terminal, to show the server's password and verification-code prompts. Run biorouter crew auth in a terminal. If the server takes this computer's SSH key alone, biorouter crew connect signs in without one.";

/// `Ok` when `crew auth` has a terminal to sign in at, else the usage refusal (exit 2).
#[cfg(unix)]
fn sign_in_possible(terminal: bool) -> Result<(), needs_terminal::NeedsTerminal> {
    needs_terminal::require(terminal, AUTH_NEEDS_A_TERMINAL)
}

/// The size a sign-in terminal gets when the real one reports none (a pty a script opened can
/// report 0x0): the classic 80 by 24.
#[cfg(unix)]
const DEFAULT_SIGN_IN_SIZE: (u16, u16) = (80, 24);

/// A terminal size the daemon's sign-in accepts (20 to 500 columns, 5 to 200 rows,
/// `dimensions` in `crew/authentication.rs`): an unknown size (a zero) is 80 by 24, and any
/// other is clamped into range, so a very small or very large window still signs in.
#[cfg(unix)]
fn sign_in_terminal_size(cols: u16, rows: u16) -> (u16, u16) {
    if cols == 0 || rows == 0 {
        return DEFAULT_SIGN_IN_SIZE;
    }
    (cols.clamp(20, 500), rows.clamp(5, 200))
}

// Match the daemon turn replay hard ceiling, with room for SSE field framing.
// This is a client refusal bound, not a claim that every server event is capped.
#[cfg(unix)]
const MAX_SSE_FRAME: usize = 32 * 1024 * 1024 + 64 * 1024;

pub struct DaemonEventStream {
    #[cfg(unix)]
    body: hyper::body::Incoming,
    #[cfg(unix)]
    connection: ObserverConnection,
    #[cfg(unix)]
    chunk: bytes::Bytes,
    #[cfg(unix)]
    decoder: EventDecoder,
    #[cfg(unix)]
    ended: bool,
}
impl DaemonEventStream {
    pub async fn next_event(&mut self) -> Result<Option<Value>> {
        #[cfg(not(unix))]
        bail!("Shared daemon event streaming is unavailable on this platform");
        #[cfg(unix)]
        {
            if self.ended {
                return Ok(None);
            }
            let result = self.read_event().await;
            if !matches!(result, Ok(Some(_))) {
                self.ended = true;
                self.connection.0.abort();
            }
            result
        }
    }
    #[cfg(unix)]
    async fn read_event(&mut self) -> Result<Option<Value>> {
        use bytes::Buf;
        use http_body_util::BodyExt;
        loop {
            while self.chunk.has_remaining() {
                let byte = self.chunk.get_u8();
                if let Some(value) = self.decoder.push(byte)? {
                    return Ok(Some(value));
                }
            }
            let frame = tokio::time::timeout(Duration::from_secs(180), self.body.frame())
                .await
                .context("Daemon event stream stalled; inspect session state before retrying")?;
            let Some(frame) = frame else {
                ensure!(
                    self.decoder.at_boundary(),
                    "Daemon event stream ended with a truncated frame"
                );
                return Ok(None);
            };
            if let Ok(bytes) = frame
                .context("Daemon event stream interrupted; no request was resubmitted")?
                .into_data()
            {
                ensure!(
                    bytes.len() <= MAX_SSE_FRAME,
                    "Daemon stream transport chunk exceeds 32 MiB plus framing allowance"
                );
                self.chunk = bytes;
            }
        }
    }
}

#[cfg(unix)]
#[derive(Default)]
struct EventDecoder {
    line: Vec<u8>,
    data: String,
    has_data: bool,
    frame_bytes: usize,
}
#[cfg(unix)]
impl EventDecoder {
    fn at_boundary(&self) -> bool {
        self.frame_bytes == 0
    }
    fn push(&mut self, byte: u8) -> Result<Option<Value>> {
        self.frame_bytes += 1;
        ensure!(
            self.frame_bytes <= MAX_SSE_FRAME,
            "Daemon SSE frame exceeds 32 MiB plus framing allowance"
        );
        if byte != b'\n' {
            self.line.push(byte);
            return Ok(None);
        }
        if self.line.last() == Some(&b'\r') {
            self.line.pop();
        }
        let line =
            std::str::from_utf8(&self.line).context("Daemon SSE frame contains invalid UTF-8")?;
        if line.is_empty() {
            self.frame_bytes = 0;
            let value = if self.has_data {
                Some(
                    serde_json::from_str(&self.data)
                        .context("Daemon SSE data is not valid JSON")?,
                )
            } else {
                None
            };
            self.data.clear();
            self.has_data = false;
            self.line.clear();
            return Ok(value);
        }
        if let Some(data) = line
            .strip_prefix("data:")
            .or_else(|| (line == "data").then_some(""))
        {
            if self.has_data {
                self.data.push('\n');
            }
            self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            self.has_data = true;
        }
        self.line.clear();
        Ok(None)
    }
}

#[cfg(unix)]
fn response_media_type(response: &hyper::Response<hyper::body::Incoming>) -> Result<String> {
    Ok(response
        .headers()
        .get("content-type")
        .map(|value| value.to_str())
        .transpose()
        .context("Invalid daemon content type")?
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase())
}

#[cfg(unix)]
async fn bounded_response(
    response: hyper::Response<hyper::body::Incoming>,
    limit: usize,
) -> Result<bytes::Bytes> {
    use http_body_util::{BodyExt, Limited};
    tokio::time::timeout(
        Duration::from_secs(180),
        Limited::new(response.into_body(), limit).collect(),
    )
    .await
    .context("Daemon response body timed out; inspect session state before retrying")?
    .map(|body| body.to_bytes())
    .map_err(|_| anyhow::anyhow!("Daemon response body was interrupted or exceeded its size limit"))
}

#[cfg(unix)]
struct ObserverConnection(tokio::task::JoinHandle<Result<(), hyper::Error>>);

#[cfg(unix)]
impl Drop for ObserverConnection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(unix)]
async fn verified_observer_connection(
    descriptor: &Descriptor,
) -> Result<(
    hyper::client::conn::http1::SendRequest<http_body_util::Full<bytes::Bytes>>,
    ObserverConnection,
)> {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full, Limited};
    use hyper::{client::conn::http1, Request};
    let stream = checked_socket(descriptor).await?;
    let (mut sender, connection) = tokio::time::timeout(
        Duration::from_secs(5),
        http1::handshake(hyper_util::rt::TokioIo::new(stream)),
    )
    .await??;
    let connection = ObserverConnection(tokio::spawn(connection));
    let request = Request::builder()
        .method("GET")
        .uri("/daemon/identity")
        .header("Host", "localhost")
        .header("X-Secret-Key", &descriptor.api_secret)
        .body(Full::new(Bytes::new()))?;
    let response = send_when_ready(&mut sender, request, Duration::from_secs(5)).await?;
    ensure!(
        response.status().is_success(),
        "Shared daemon identity was refused"
    );
    let bytes = tokio::time::timeout(
        Duration::from_secs(5),
        Limited::new(response.into_body(), 16 * 1024).collect(),
    )
    .await?
    .map_err(|_| anyhow::anyhow!("Invalid shared daemon identity response"))?
    .to_bytes();
    let identity: Identity = serde_json::from_slice(&bytes)?;
    ensure!(
        identity == descriptor.identity(),
        "Shared daemon identity changed; no user-action credentials were sent"
    );
    Ok((sender, connection))
}

#[cfg(unix)]
async fn read_observer_frames<F, Fut>(
    mut body: hyper::body::Incoming,
    mut on_frame: F,
) -> Result<Option<String>>
where
    F: FnMut(ObserveEvent) -> Fut,
    Fut: std::future::Future<Output = Result<std::ops::ControlFlow<Option<String>>>>,
{
    use http_body_util::BodyExt;
    const MAX_FRAME: usize = 1024 * 1024;
    let mut pending = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.context(
            "Crew observation interrupted; inspect connection status before watching again",
        )?;
        let Ok(bytes) = frame.into_data() else {
            continue;
        };
        for segment in bytes.split_inclusive(|byte| *byte == b'\n') {
            ensure!(
                pending.len() + segment.len() <= MAX_FRAME,
                "Crew observer frame exceeds 1 MiB"
            );
            pending.extend_from_slice(segment);
            if segment.last() == Some(&b'\n') {
                let value =
                    serde_json::from_slice(&pending).context("Invalid Crew observer frame")?;
                pending.clear();
                if let std::ops::ControlFlow::Break(cursor) = on_frame(value).await? {
                    return Ok(cursor);
                }
            }
        }
    }
    bail!("Crew observation ended without a reconnect frame; inspect connection status before watching again")
}

#[cfg(unix)]
async fn authenticated_terminal_socket(
    descriptor: &Descriptor,
    proof: &str,
    path: &str,
    controller: &str,
) -> Result<tokio_tungstenite::WebSocketStream<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>>> {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full, Limited};
    use hyper::{client::conn::http1, Request};
    use hyper_util::rt::TokioIo;
    use tokio_tungstenite::{
        tungstenite::{
            client::IntoClientRequest,
            handshake::derive_accept_key,
            protocol::{Role, WebSocketConfig},
        },
        WebSocketStream,
    };
    ensure!(
        path.starts_with('/') && !path.starts_with("//") && !path.contains(['\r', '\n']),
        "Invalid daemon terminal path"
    );
    let stream = checked_socket(descriptor).await?;
    let (mut sender, connection) = tokio::time::timeout(
        Duration::from_secs(5),
        http1::handshake(TokioIo::new(stream)),
    )
    .await??;
    struct ConnectionTask(tokio::task::JoinHandle<Result<(), hyper::Error>>);
    impl Drop for ConnectionTask {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _connection = ConnectionTask(tokio::spawn(connection.with_upgrades()));
    let identity_request = Request::builder()
        .method("GET")
        .uri("/daemon/identity")
        .header("Host", "localhost")
        .header("X-Secret-Key", &descriptor.api_secret)
        .body(Full::new(Bytes::new()))?;
    let response = send_when_ready(&mut sender, identity_request, Duration::from_secs(5)).await?;
    ensure!(
        response.status().is_success(),
        "Shared daemon identity was refused before terminal authentication"
    );
    let bytes = tokio::time::timeout(
        Duration::from_secs(5),
        Limited::new(response.into_body(), 16 * 1024).collect(),
    )
    .await?
    .map_err(|error| anyhow::anyhow!(error.to_string()))?
    .to_bytes();
    let identity: Identity = serde_json::from_slice(&bytes)?;
    ensure!(
        identity == descriptor.identity(),
        "Shared daemon identity changed; no user-action credentials were sent"
    );
    // Upgrade the identity-verified HTTP/1 connection itself. Never reconnect
    // between this check and sending the saved user-action proof.
    let mut upgrade = format!("ws://localhost{path}").into_client_request()?;
    *upgrade.uri_mut() = path.parse()?;
    let expected_accept = derive_accept_key(upgrade.headers()["Sec-WebSocket-Key"].as_bytes());
    upgrade
        .headers_mut()
        .insert("X-Secret-Key", descriptor.api_secret.parse()?);
    upgrade
        .headers_mut()
        .insert("X-User-Action", proof.parse()?);
    upgrade
        .headers_mut()
        .insert("X-Crew-Controller", controller.parse()?);
    upgrade
        .headers_mut()
        .insert("X-Daemon-Instance", descriptor.instance_id.parse()?);
    let (parts, _) = upgrade.into_parts();
    let mut response = send_when_ready(
        &mut sender,
        Request::from_parts(parts, Full::new(Bytes::new())),
        Duration::from_secs(15),
    )
    .await?;
    validate_terminal_upgrade(&response, &expected_accept)?;
    let upgraded =
        tokio::time::timeout(Duration::from_secs(5), hyper::upgrade::on(&mut response)).await??;
    let config = WebSocketConfig::default()
        .max_message_size(Some(16 * 1024))
        .max_frame_size(Some(16 * 1024));
    Ok(WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Client, Some(config)).await)
}

#[cfg(unix)]
fn validate_terminal_upgrade(
    response: &hyper::Response<hyper::body::Incoming>,
    expected_accept: &str,
) -> Result<()> {
    use hyper::StatusCode;
    ensure!(
        response.status() == StatusCode::SWITCHING_PROTOCOLS,
        "Daemon refused terminal websocket upgrade"
    );
    ensure!(
        response
            .headers()
            .get("Upgrade")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket")),
        "Invalid terminal websocket upgrade protocol"
    );
    ensure!(
        response
            .headers()
            .get("Connection")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))),
        "Invalid terminal websocket connection upgrade"
    );
    ensure!(
        response
            .headers()
            .get("Sec-WebSocket-Accept")
            .and_then(|v| v.to_str().ok())
            == Some(expected_accept),
        "Invalid terminal websocket acceptance key"
    );
    ensure!(
        !response.headers().contains_key("Sec-WebSocket-Extensions")
            && !response.headers().contains_key("Sec-WebSocket-Protocol"),
        "Daemon selected an unsolicited websocket extension or protocol"
    );
    Ok(())
}

/// `--approval-key-stdin` is kept so scripts written for 1.92.0 still run: when it is set and
/// standard input is not a terminal, the first line (the approval secret those scripts send) is
/// read once per process and ignored. The vault passphrase, if any, is the next line, as before.
async fn discard_legacy_approval_line(approval_key_stdin: bool) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DISCARDED: AtomicBool = AtomicBool::new(false);
    if !approval_key_stdin
        || std::io::stdin().is_terminal()
        || DISCARDED.swap(true, Ordering::SeqCst)
    {
        return Ok(());
    }
    tokio::task::spawn_blocking(|| -> Result<()> {
        let mut stdin = std::io::stdin().lock();
        loop {
            let mut byte = Zeroizing::new([0u8]);
            if stdin.read(byte.as_mut())? == 0 || byte[0] == b'\n' {
                break;
            }
        }
        Ok(())
    })
    .await?
}

/// A new vault passphrase, chosen now: read once, and on a terminal read again and compared,
/// because a hidden typo would become a passphrase nobody knows. From stdin the script supplies
/// one line and owns its correctness, as it does for every other line it sends.
pub(crate) async fn new_secret<R, F>(
    prompts: [&'static str; 3],
    from_stdin: bool,
    mut read: R,
) -> Result<Zeroizing<String>>
where
    R: FnMut(&'static str, bool) -> F,
    F: std::future::Future<Output = Result<Zeroizing<String>>>,
{
    let [prompt, again, differ] = prompts;
    let secret = read(prompt, from_stdin).await?;
    if !from_stdin {
        let repeated = read(again, from_stdin).await?;
        ensure!(secret.as_str() == repeated.as_str(), "{differ}");
    }
    Ok(secret)
}

/// The passphrase for `credentials init` (asked twice on a terminal) or `unlock` (once).
async fn vault_passphrase<R, F>(
    action: &str,
    from_stdin: bool,
    read: R,
) -> Result<Zeroizing<String>>
where
    R: FnMut(&'static str, bool) -> F,
    F: std::future::Future<Output = Result<Zeroizing<String>>>,
{
    if action == "init" {
        new_secret(
            [
                NEW_VAULT_PASSPHRASE,
                VAULT_PASSPHRASE_AGAIN,
                VAULT_PASSPHRASES_DIFFER,
            ],
            from_stdin,
            read,
        )
        .await
    } else {
        let mut read = read;
        read(VAULT_PASSPHRASE, from_stdin).await
    }
}

/// `Ok` when a hidden prompt can be shown, else the refusal that exits with the usage status.
fn secret_prompt_possible(terminal: bool) -> Result<(), needs_terminal::NeedsTerminal> {
    needs_terminal::require(terminal, SECRET_NEEDS_A_TERMINAL)
}

pub(crate) async fn read_secret(
    prompt: &'static str,
    from_stdin: bool,
) -> Result<Zeroizing<String>> {
    tokio::task::spawn_blocking(move || {
        let secret = if from_stdin {
            let mut bytes = Zeroizing::new(Vec::new());
            let mut stdin = std::io::stdin().lock();
            for _ in 0..4097 {
                let mut byte = [0u8];
                if stdin.read(&mut byte)? == 0 || byte[0] == b'\n' {
                    break;
                }
                bytes.push(byte[0]);
            }
            ensure!(bytes.len() <= 4096, "Secret exceeds 4096 bytes");
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            Zeroizing::new(std::str::from_utf8(&bytes)?.to_owned())
        } else {
            secret_prompt_possible(
                std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
            )?;
            eprintln!("{prompt}");
            Zeroizing::new(console::Term::stderr().read_secure_line()?)
        };
        ensure!(
            !secret.is_empty() && secret.len() <= 4096,
            "A nonempty secret of at most 4096 bytes is required"
        );
        Ok(secret)
    })
    .await?
}

#[cfg(unix)]
async fn checked_socket(descriptor: &Descriptor) -> Result<tokio::net::UnixStream> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    let current = daemon_runtime::read_descriptor()?;
    ensure!(
        current.identity() == descriptor.identity(),
        "Daemon instance changed; reconnect to the current instance"
    );
    let daemon_runtime::Endpoint::Unix { path } = &descriptor.endpoint;
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.file_type().is_socket()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0,
        "Daemon socket is not private to this user"
    );
    let stream = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::UnixStream::connect(path),
    )
    .await??;
    ensure!(
        stream.peer_cred()?.uid() == unsafe { libc::geteuid() },
        "Daemon socket peer belongs to another user"
    );
    Ok(stream)
}

async fn discover_shared_daemon() -> Result<Option<Descriptor>> {
    match std::fs::symlink_metadata(daemon_runtime::descriptor_path()) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .context("Cannot inspect shared daemon discovery; refusing replacement");
        }
        Ok(_) => (),
    }
    let descriptor = daemon_runtime::read_descriptor()
        .context("Invalid or inaccessible daemon discovery; refusing replacement")?;
    match verify_identity(&descriptor).await {
        Ok(()) => Ok(Some(descriptor)),
        Err(error)
            if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                )
            }) =>
        {
            // Only native missing/refused sockets mark a validated descriptor
            // stale. The new daemon acquires owner.lock before replacing it.
            Ok(None)
        }
        Err(error) => {
            Err(error).context("Daemon identity could not be verified; refusing replacement")
        }
    }
}

async fn verify_identity(descriptor: &Descriptor) -> Result<()> {
    let value = request(descriptor, None, "GET", "/daemon/identity", None).await?;
    let identity: Identity = serde_json::from_value(value)?;
    ensure!(
        identity == descriptor.identity(),
        "Daemon identity does not match this profile's discovery record"
    );
    Ok(())
}

async fn request(
    descriptor: &Descriptor,
    proof: Option<&str>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value> {
    #[cfg(not(unix))]
    {
        let _ = (descriptor, proof, method, path, body);
        bail!("Shared Crew daemon IPC is unavailable on this platform");
    }
    #[cfg(unix)]
    {
        use bytes::Bytes;
        use http_body_util::{BodyExt, Full, Limited};
        use hyper::{client::conn::http1, Request};
        use hyper_util::rt::TokioIo;
        ensure!(
            path.starts_with('/') && !path.starts_with("//") && !path.contains(['\r', '\n']),
            "Invalid daemon request path"
        );
        let stream = checked_socket(descriptor).await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let connection_task = tokio::spawn(connection);
        struct ConnectionTask(tokio::task::JoinHandle<Result<(), hyper::Error>>);
        impl Drop for ConnectionTask {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _connection = ConnectionTask(connection_task);
        let identity_request = Request::builder()
            .method("GET")
            .uri("/daemon/identity")
            .header("Host", "localhost")
            .header("X-Secret-Key", &descriptor.api_secret)
            .body(Full::new(Bytes::new()))?;
        let response =
            send_when_ready(&mut sender, identity_request, Duration::from_secs(5)).await?;
        ensure!(
            response.status().is_success(),
            "Shared daemon identity was refused"
        );
        let bytes = tokio::time::timeout(
            Duration::from_secs(5),
            Limited::new(response.into_body(), 16 * 1024).collect(),
        )
        .await?
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        .to_bytes();
        let identity: Identity = serde_json::from_slice(&bytes)?;
        ensure!(
            identity == descriptor.identity(),
            "Shared daemon identity changed; no user-action credentials were sent"
        );
        if path == "/daemon/identity" && method == "GET" {
            return Ok(serde_json::to_value(identity)?);
        }
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("Host", "localhost")
            .header("X-Secret-Key", &descriptor.api_secret)
            .header("X-Daemon-Instance", &descriptor.instance_id);
        if body.is_some() {
            builder = builder.header("Content-Type", "application/json");
        }
        if let Some(proof) = proof {
            builder = builder.header("X-User-Action", proof);
        }
        let bytes = body
            .map(|body| serde_json::to_vec(&body))
            .transpose()?
            .unwrap_or_default();
        let response = send_when_ready(
            &mut sender,
            builder.body(Full::new(Bytes::from(bytes)))?,
            Duration::from_secs(180),
        )
        .await?;
        let status = response.status();
        let bytes = bounded_response(response, 16 * 1024 * 1024).await?;
        let value: Value = if bytes.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&bytes).context("Daemon returned a non-JSON response")?
        };
        if !status.is_success() {
            return Err(daemon_refusal(
                status.as_u16(),
                Some(&value),
                "Request refused; check the shared daemon",
            )
            .into());
        }
        Ok(value)
    }
}

/// Start this profile's shared daemon: generate its user-action key, hand the daemon only the
/// key's digest on stdin, and once the daemon has published itself save the key beside its
/// runtime record, so every later launcher connects without asking anything. When another
/// launcher started a daemon at the same moment and won the profile, connect to that one.
async fn start_daemon() -> Result<CrewClient> {
    needs_terminal::require(!needs_terminal::in_agent_shell(), AGENT_SHELL_NO_KEY)?;
    #[cfg(not(unix))]
    {
        bail!("Shared Crew daemon IPC is unavailable on this platform");
    }
    #[cfg(unix)]
    {
        if let Some(descriptor) = discover_shared_daemon().await? {
            if let Some(client) = CrewClient::with_saved_key(descriptor.clone()).await? {
                return Ok(client);
            }
            stop_by_signal(&descriptor).await?;
        }
        let binary = std::env::current_exe()?
            .parent()
            .context("CLI executable has no directory")?
            .join("biorouterd");
        launch_daemon(
            &binary,
            &daemon_runtime::socket_path(),
            DAEMON_START_TIMEOUT,
        )
        .await
    }
}

/// How long a new shared daemon has to publish itself before it is stopped.
#[cfg(unix)]
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(30);

/// Spawn `binary` as this profile's shared daemon, which will serve `socket`, and wait up to
/// `timeout` for it to publish itself. A socket path the system cannot bind is refused before
/// anything is spawned. The daemon's stderr goes to [`daemon_runtime::startup_log_path`] until
/// it publishes itself, so a daemon that exits says why, at once, instead of after the whole
/// wait. Only the child started here is ever stopped.
#[cfg(unix)]
async fn launch_daemon(binary: &Path, socket: &Path, timeout: Duration) -> Result<CrewClient> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    daemon_runtime::check_socket_path(socket)?;
    ensure!(
        binary.is_file(),
        "biorouterd must be installed alongside biorouter for shared Crew startup"
    );
    daemon_runtime::private_directory(&daemon_runtime::runtime_directory())?;
    let log_path = daemon_runtime::startup_log_path();
    let log = open_startup_log(&log_path)?;
    let proof = daemon_runtime::generate_user_action_key();
    let mut command = tokio::process::Command::new(binary);
    command
        .arg("agent")
        .env(daemon_runtime::SHARED_ENV, "1")
        .env(daemon_runtime::STARTUP_LOG_ENV, "1")
        .env("BIOROUTER_USER_ACTION_EXPECTED", "1")
        .env("BIOROUTER_HOST", "127.0.0.1")
        .env("BIOROUTER_PORT", "0")
        .env(
            "BIOROUTER_SERVER__SECRET_KEY",
            uuid::Uuid::new_v4().simple().to_string(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    use std::os::unix::process::CommandExt;
    command.as_std_mut().process_group(0);
    let mut child = command.spawn()?;
    let child_pid = child.id().context("New daemon has no process ID")?;
    let mut pipe = child
        .stdin
        .take()
        .context("New daemon has no startup pipe")?;
    let digest = daemon_runtime::user_action_digest_hex(&proof);
    let startup_error = pipe.write_all(format!("{digest}\n").as_bytes()).await.err();
    drop(pipe);
    if startup_error.is_some() {
        child.kill().await.ok();
        child.wait().await.ok();
    }
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let out_of_time = tokio::time::Instant::now() >= deadline;
        if let Some(status) = child.try_wait()? {
            // Another launcher's daemon may have taken the profile first; use it.
            if let Some(descriptor) = discover_shared_daemon().await? {
                if descriptor.pid != child_pid {
                    if let Some(client) = CrewClient::with_saved_key(descriptor).await? {
                        let _ = std::fs::remove_file(&log_path);
                        return Ok(client);
                    }
                }
            }
            // That daemon holds the owner lock until it publishes; with no owner, nothing
            // will, and the child's own output says why it stopped.
            if out_of_time || !profile_has_a_running_owner() {
                return Err(daemon_did_not_start(
                    &log_path,
                    DidNotStart::Exited(status),
                    startup_error,
                ));
            }
        } else if out_of_time {
            child.kill().await.ok();
            child.wait().await.ok();
            return Err(daemon_did_not_start(
                &log_path,
                DidNotStart::TimedOut(timeout),
                startup_error,
            ));
        } else if let Ok(descriptor) = daemon_runtime::read_descriptor() {
            if descriptor.pid == child_pid
                && descriptor.user_action_installed
                && verify_identity(&descriptor).await.is_ok()
            {
                let client = finish_daemon_start(&mut child, descriptor, proof).await?;
                let _ = std::fs::remove_file(&log_path);
                return Ok(client);
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A fresh, private startup log for a new daemon's stderr. An older one is removed first, and
/// the new file is created exclusively, so nothing at that name (a link included) is written
/// through.
#[cfg(unix)]
fn open_startup_log(path: &Path) -> Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => (),
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .with_context(|| format!("Cannot create the daemon's startup log {}", path.display()))
}

/// True while some daemon holds this profile's owner lock: one that is still starting will
/// publish itself, so a launcher whose own child lost the race waits for it. A lock file that
/// is missing, or that fails the checks a daemon's own lock passes, has no holder.
#[cfg(unix)]
fn profile_has_a_running_owner() -> bool {
    use std::os::fd::AsRawFd;
    let Ok(owner) = open_daemon_owner_lock() else {
        return false;
    };
    // The probe lock, when it is taken, is released as `owner` drops.
    unsafe { libc::flock(owner.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
}

/// How a new daemon failed to publish itself.
#[cfg(unix)]
enum DidNotStart {
    Exited(std::process::ExitStatus),
    TimedOut(Duration),
}

/// "The daemon did not start: <cause>", the cause read from the end of its startup log at
/// `log_path`, then where the whole log is.
#[cfg(unix)]
fn daemon_did_not_start(
    log_path: &Path,
    how: DidNotStart,
    startup_error: Option<std::io::Error>,
) -> anyhow::Error {
    let log = read_log_tail(log_path);
    let cause = startup_failure_cause(&log);
    let mut message = match (how, cause) {
        (DidNotStart::Exited(_), Some(cause)) => format!("The daemon did not start: {cause}"),
        (DidNotStart::Exited(status), None) => match startup_error {
            Some(error) => format!("The daemon did not start: {error}"),
            None => format!("The daemon did not start: it stopped ({status}) and printed nothing."),
        },
        (DidNotStart::TimedOut(timeout), cause) => {
            let mut message = format!(
                "The daemon did not start within {} seconds, so Biorouter stopped the one it had just started.",
                timeout.as_secs()
            );
            if let Some(cause) = cause {
                message.push_str(&format!(" Its last output: {cause}"));
            }
            message
        }
    };
    if !log.trim().is_empty() {
        message.push_str(&format!("\nIts full output is in {}.", log_path.display()));
    }
    anyhow::anyhow!(message)
}

/// The last 64 KiB of the startup log, or nothing when it cannot be read.
#[cfg(unix)]
fn read_log_tail(path: &Path) -> String {
    use std::io::{Seek, SeekFrom};
    const TAIL: u64 = 64 * 1024;
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file
        .seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .is_err()
    {
        return String::new();
    }
    let mut bytes = Vec::new();
    let _ = file.take(TAIL).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Why a daemon stopped, from its stderr: the error `main` returned (`Error: <message>` and
/// its `Caused by:` chain, on one line), or else the last few lines it wrote, such as a panic.
#[cfg(unix)]
fn startup_failure_cause(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().map(str::trim).collect();
    if let Some(start) = lines.iter().rposition(|line| line.starts_with("Error: ")) {
        let mut chain = vec![lines[start].trim_start_matches("Error: ")];
        let mut causes = false;
        for line in &lines[start + 1..] {
            if *line == "Caused by:" {
                causes = true;
            } else if !line.is_empty() {
                // anyhow numbers a chain of two or more causes: "0: …", "1: …".
                let numbered = line
                    .split_once(": ")
                    .filter(|(index, _)| causes && index.parse::<usize>().is_ok());
                chain.push(numbered.map_or(line, |(_, cause)| cause));
            }
        }
        return Some(chain.join(": "));
    }
    const LAST_LINES: usize = 5;
    let written: Vec<&str> = lines.into_iter().filter(|line| !line.is_empty()).collect();
    (!written.is_empty()).then(|| written[written.len().saturating_sub(LAST_LINES)..].join("\n"))
}

#[cfg(unix)]
async fn finish_daemon_start(
    child: &mut tokio::process::Child,
    descriptor: Descriptor,
    proof: Zeroizing<String>,
) -> Result<CrewClient> {
    let client = CrewClient { descriptor, proof };
    let ready = match daemon_runtime::write_user_action_key(&client.descriptor, &client.proof) {
        Ok(()) => client.request("GET", "/crew/connections", None).await,
        Err(error) => Err(error),
    };
    if let Err(error) = ready {
        child.kill().await.ok();
        child.wait().await.ok();
        daemon_runtime::remove_user_action_key(&client.descriptor.instance_id);
        return Err(error);
    }
    Ok(client)
}

/// Stop the verified daemon `descriptor` describes without its key: it runs as this same user,
/// so a signal is enough. The pid is signalled only while it still belongs to a process named
/// `biorouterd` and the daemon still answers with this identity.
async fn stop_by_signal(descriptor: &Descriptor) -> Result<()> {
    #[cfg(not(unix))]
    {
        let _ = descriptor;
        bail!("Shared daemon shutdown is unavailable on this platform");
    }
    #[cfg(unix)]
    {
        let could_not_stop = || {
            anyhow::anyhow!(
                "Biorouter could not stop the old background service (process {}). Quit it, then open Biorouter again.",
                descriptor.pid
            )
        };
        let pid = libc::pid_t::try_from(descriptor.pid).map_err(|_| could_not_stop())?;
        verify_identity(descriptor)
            .await
            .context("The running Biorouter daemon could not be verified, so it was not stopped")?;
        if !daemon_runtime::process_is_biorouterd(descriptor.pid) {
            return Err(could_not_stop());
        }
        let gone = || {
            let alive = unsafe { libc::kill(pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
            !alive || owner_lock_is_free()
        };
        unsafe { libc::kill(pid, libc::SIGTERM) };
        for _ in 0..150 {
            if gone() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if daemon_runtime::process_is_biorouterd(descriptor.pid) {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        for _ in 0..30 {
            if gone() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(could_not_stop())
    }
}

/// True when no daemon holds this profile's owner lock. The probe lock is released before this
/// returns, so a daemon started next can take it.
#[cfg(unix)]
fn owner_lock_is_free() -> bool {
    use std::os::fd::AsRawFd;
    let Ok(owner) = open_daemon_owner_lock() else {
        return false;
    };
    unsafe { libc::flock(owner.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

#[cfg(unix)]
fn open_daemon_owner_lock() -> Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    daemon_runtime::private_directory(&daemon_runtime::runtime_directory())?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(daemon_runtime::runtime_directory().join("owner.lock"))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o7777 == 0o600
            && metadata.nlink() == 1,
        "Daemon owner lock must be a private regular file owned by this user"
    );
    Ok(file)
}

async fn wait_for_daemon_stop(expected: &Descriptor) -> Result<Value> {
    #[cfg(not(unix))]
    {
        let _ = expected;
        bail!("Shared daemon shutdown verification is unavailable on this platform");
    }
    #[cfg(unix)]
    {
        use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
        let owner = open_daemon_owner_lock()
            .context("Stop accepted, but daemon ownership could not be inspected")?;
        let original = owner.metadata()?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let current =
                std::fs::symlink_metadata(daemon_runtime::runtime_directory().join("owner.lock"))?;
            ensure!(
                current.dev() == original.dev() && current.ino() == original.ino(),
                "Stop accepted, but daemon owner lock changed; shutdown is unconfirmed"
            );
            if unsafe { libc::flock(owner.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                // Dropping this descriptor releases the probe lock before a subsequent start.
                return Ok(json!({"stopped":true,"instance_id":expected.instance_id}));
            }
            let error = std::io::Error::last_os_error();
            ensure!(
                error.kind() == std::io::ErrorKind::WouldBlock,
                "Stop accepted, but daemon owner lock could not be checked: {error}"
            );
            match daemon_runtime::read_descriptor() {
                Ok(current) => {
                    if current.identity() != expected.identity() {
                        tokio::time::timeout_at(deadline, verify_identity(&current))
                            .await
                            .context(
                                "Stop accepted, but replacement identity verification timed out",
                            )?
                            .context("Stop accepted, but replacement identity is unverified")?;
                        return Ok(json!({"stopped":true,"instance_id":expected.instance_id,
                            "replacement_instance_id":current.instance_id}));
                    }
                }
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
                Err(error) => {
                    return Err(error)
                        .context("Stop accepted, but current daemon discovery is invalid");
                }
            }
            ensure!(
                tokio::time::Instant::now() < deadline,
                "Stop accepted, but the daemon still owns this profile after 30 seconds; shutdown is unconfirmed. Check daemon status before restarting"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

pub async fn daemon_control(action: &str, approval_key_stdin: bool) -> Result<Value> {
    discard_legacy_approval_line(approval_key_stdin).await?;
    match action {
        // A missing discovery record and one a crashed daemon left behind (its socket gone or
        // refusing) both mean no daemon is running, in one sentence with one code; anything
        // else keeps its own error.
        "status" => match discover_shared_daemon().await? {
            Some(descriptor) => Ok(serde_json::to_value(descriptor.identity())?),
            None => Err(daemon_not_running()),
        },
        "start" => {
            ensure!(
                discover_shared_daemon().await?.is_none(),
                "A Biorouter daemon is already running for this profile. Stop it first with biorouter crew daemon stop."
            );
            let client = start_daemon().await?;
            Ok(serde_json::to_value(client.descriptor.identity())?)
        }
        "stop" => {
            let Some(descriptor) = discover_shared_daemon().await? else {
                return Err(daemon_not_running());
            };
            // With the saved key the daemon stops itself; a daemon started by an older
            // Biorouter, or one whose key is gone, is stopped with a signal instead.
            match CrewClient::with_saved_key(descriptor.clone()).await? {
                Some(client) => {
                    client
                        .request(
                            "POST",
                            "/daemon/stop",
                            Some(json!({"instance_id":client.descriptor.instance_id})),
                        )
                        .await?;
                }
                None => stop_by_signal(&descriptor).await?,
            }
            wait_for_daemon_stop(&descriptor).await
        }
        _ => bail!("Unknown daemon action"),
    }
}

/// What `credentials unlock` says when this profile keeps its Crew keys in the OS keyring.
pub const NO_VAULT_TO_UNLOCK: &str = "There's no Crew vault to unlock: this computer keeps Crew keys in the OS keyring. To use a passphrase vault instead, run biorouter crew credentials init.";
/// The same, on a computer whose keyring cannot keep a key (a headless Linux node).
const NO_VAULT_NO_KEYRING: &str = "There's no Crew vault to unlock, and this computer has no keyring service Biorouter can use. Run biorouter crew credentials init to set up a vault.";
/// The same, for a development profile that keeps its keys in files.
const NO_VAULT_TO_UNLOCK_FILES: &str =
    "There's no Crew vault to unlock: this development profile keeps Crew keys in files.";
/// The JSON code beside [`NO_VAULT_TO_UNLOCK`].
pub const NO_VAULT_TO_UNLOCK_CODE: &str = "crew_no_vault";

/// `Ok` when `status` (`GET /crew/credentials`) names a vault `credentials unlock` can open;
/// the refusal otherwise. Only an initialized encrypted vault can be unlocked.
fn no_vault_to_unlock(status: &Value) -> Result<()> {
    let sentence = match status["backend"].as_str() {
        Some("encrypted_vault") if status["initialized"].as_bool() != Some(false) => return Ok(()),
        Some("file") => NO_VAULT_TO_UNLOCK_FILES,
        _ if status["available"].as_bool() == Some(false) => NO_VAULT_NO_KEYRING,
        _ => NO_VAULT_TO_UNLOCK,
    };
    Err(Restated::new(sentence, Some(NO_VAULT_TO_UNLOCK_CODE)).into())
}

/// `credentials` commands. The vault passphrase comes from the first line of standard input with
/// `passphrase_stdin`, or the line after the ignored approval line with `approval_key_stdin`
/// (how 1.92.0 scripts send it), else from a hidden prompt.
pub async fn credentials_control(
    action: &str,
    no_start: bool,
    approval_key_stdin: bool,
    passphrase_stdin: bool,
) -> Result<Value> {
    let client = CrewClient::connect_with_input(no_start, approval_key_stdin).await?;
    match action {
        "status" => client.request("GET", "/crew/credentials", None).await,
        "lock" => client.request("POST", "/crew/credentials/lock", None).await,
        "init" | "unlock" => {
            if action == "unlock" {
                // CLIDOCS-F6: with no vault there is nothing to unlock, so say so before asking
                // for a passphrase that could only be refused.
                let status = client.request("GET", "/crew/credentials", None).await?;
                no_vault_to_unlock(&status)?;
            }
            let passphrase =
                vault_passphrase(action, approval_key_stdin || passphrase_stdin, read_secret)
                    .await?;
            client
                .request(
                    "POST",
                    &format!("/crew/credentials/{action}"),
                    Some(json!({"passphrase":passphrase.as_str()})),
                )
                .await
        }
        _ => bail!("Unknown credential action"),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{
        bridge_missing_frame, credentials_control, daemon_control, daemon_refusal, key_refused,
        launch_daemon, no_vault_to_unlock, open_daemon_owner_lock, read_observer_frames,
        require_supported_platform, secret_prompt_possible, sign_in_possible,
        sign_in_terminal_size, startup_failure_cause, vault_passphrase, wait_for_daemon_stop,
        CrewClient, DaemonRefusal, EventDecoder, Restated, AUTH_NEEDS_A_TERMINAL,
        DAEMON_NEEDS_RESTART, DAEMON_NEEDS_RESTART_CODE, DAEMON_NOT_RUNNING,
        DAEMON_NOT_RUNNING_CODE, MAX_SSE_FRAME, NEW_VAULT_PASSPHRASE, NO_VAULT_NO_KEYRING,
        NO_VAULT_TO_UNLOCK, NO_VAULT_TO_UNLOCK_CODE, NO_VAULT_TO_UNLOCK_FILES, VAULT_PASSPHRASE,
        VAULT_PASSPHRASE_AGAIN,
    };
    use crate::commands::needs_terminal::NeedsTerminal;
    use biorouter::crew::observation::ObserveEvent;
    use biorouter::daemon_runtime::{self, Descriptor, Endpoint, Identity};
    use bytes::Bytes;
    use http_body_util::{BodyExt, Full, StreamBody};
    use hyper::server::conn::http1 as server_http1;
    use hyper::{body::Frame, client::conn::http1, service::service_fn, Request, Response};
    use hyper_util::rt::TokioIo;
    use serde_json::Value;
    use serial_test::serial;
    use std::fs::{self, File};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn runtime_dir() -> PathBuf {
        let directory = daemon_runtime::runtime_directory();
        daemon_runtime::private_directory(&directory).expect("test runtime directory is private");
        let _ = fs::remove_file(directory.join("owner.lock"));
        let _ = fs::remove_file(directory.join("owner.lock.old"));
        let _ = fs::remove_file(daemon_runtime::descriptor_path());
        let _ = fs::remove_file(daemon_runtime::user_action_key_path());
        directory
    }

    fn expected_descriptor(directory: &Path) -> Descriptor {
        Descriptor {
            version: daemon_runtime::VERSION,
            profile_id: daemon_runtime::profile_identity()
                .expect("synthetic test profile identity"),
            instance_id: "22222222-2222-4222-8222-222222222222".to_owned(),
            pid: std::process::id(),
            endpoint: Endpoint::Unix {
                path: directory.join("daemon.sock"),
            },
            api_secret: "daemon-secret-for-owner-lock-tests-123".to_owned(),
            user_action_installed: true,
        }
    }

    async fn daemon_http_fixture(
        body: Bytes,
        content_type: &'static str,
        identity: Identity,
        response_status: hyper::StatusCode,
    ) -> (Descriptor, Arc<Mutex<Vec<Option<String>>>>) {
        let directory = runtime_dir();
        let socket_path = directory.join("daemon.sock");
        let _ = fs::remove_file(&socket_path);
        let listener = tokio::net::UnixListener::bind(&socket_path).expect("fixture socket binds");
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))
            .expect("fixture socket is private");
        let mut descriptor = expected_descriptor(&directory);
        descriptor.endpoint = Endpoint::Unix { path: socket_path };
        daemon_runtime::write_private(&daemon_runtime::descriptor_path(), &descriptor)
            .expect("fixture descriptor writes");
        let proofs = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&proofs);
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("fixture accepts connection");
            let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                let captured = Arc::clone(&captured);
                let body = body.clone();
                let identity = identity.clone();
                async move {
                    captured.lock().expect("fixture capture lock").push(
                        request
                            .headers()
                            .get("X-User-Action")
                            .and_then(|v| v.to_str().ok().map(str::to_owned)),
                    );
                    if request.uri().path() == "/daemon/identity" {
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .header("content-type", "application/json")
                                .body(Full::new(Bytes::from(
                                    serde_json::to_vec(&identity).expect("identity serializes"),
                                )))
                                .expect("identity response builds"),
                        )
                    } else {
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .status(response_status)
                                .header("content-type", content_type)
                                .body(Full::new(body))
                                .expect("fixture response builds"),
                        )
                    }
                }
            });
            let _ = server_http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
        (descriptor, proofs)
    }

    #[derive(Debug, Clone)]
    struct CapturedRequest {
        method: String,
        content_type: Option<String>,
        body: Bytes,
    }

    async fn request_header_fixture() -> (Descriptor, Arc<Mutex<Vec<CapturedRequest>>>) {
        let directory = runtime_dir();
        let socket_path = directory.join("daemon.sock");
        let _ = fs::remove_file(&socket_path);
        let listener = tokio::net::UnixListener::bind(&socket_path).expect("fixture socket binds");
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))
            .expect("fixture socket is private");
        let mut descriptor = expected_descriptor(&directory);
        descriptor.endpoint = Endpoint::Unix { path: socket_path };
        daemon_runtime::write_private(&daemon_runtime::descriptor_path(), &descriptor)
            .expect("fixture descriptor writes");
        let identity = descriptor.identity();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let requests = Arc::clone(&captured);
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("fixture accepts connection");
            let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                let requests = Arc::clone(&requests);
                let identity = identity.clone();
                async move {
                    if request.uri().path() == "/daemon/identity" {
                        return Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .header("content-type", "application/json")
                                .body(Full::new(Bytes::from(
                                    serde_json::to_vec(&identity).expect("identity serializes"),
                                )))
                                .expect("identity response builds"),
                        );
                    }
                    let (parts, body) = request.into_parts();
                    let body = body.collect().await.expect("request body reads").to_bytes();
                    requests
                        .lock()
                        .expect("request capture lock")
                        .push(CapturedRequest {
                            method: parts.method.to_string(),
                            content_type: parts
                                .headers
                                .get("content-type")
                                .and_then(|value| value.to_str().ok())
                                .map(str::to_owned),
                            body,
                        });
                    Ok::<_, std::convert::Infallible>(
                        Response::builder()
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from_static(br#"{}"#)))
                            .expect("fixture response builds"),
                    )
                }
            });
            server_http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
                .expect("fixture serves request");
        });
        (descriptor, captured)
    }

    fn create_owner_lock(directory: &Path) {
        fs::write(directory.join("owner.lock"), b"lock").expect("lock writes");
        fs::set_permissions(
            directory.join("owner.lock"),
            fs::Permissions::from_mode(0o600),
        )
        .expect("lock mode sets");
    }

    fn hold_lock(file: &File) {
        assert_eq!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
    }

    #[tokio::test]
    #[serial]
    async fn stop_waits_for_the_current_owner_to_release_then_returns_verified_stop() {
        let directory = runtime_dir();
        create_owner_lock(&directory);
        let owner = open_daemon_owner_lock().expect("owner lock opens");
        hold_lock(&owner);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(owner);
        });

        let result = wait_for_daemon_stop(&expected_descriptor(&directory))
            .await
            .expect("owner release confirms stop");
        release.join().expect("release thread exits");
        assert!(result["stopped"].as_bool().unwrap_or(false));
        assert_eq!(
            result["instance_id"],
            "22222222-2222-4222-8222-222222222222"
        );
    }

    #[tokio::test]
    #[serial]
    async fn stop_does_not_confirm_when_descriptor_disappears_before_lock_release() {
        let directory = runtime_dir();
        create_owner_lock(&directory);
        let owner = open_daemon_owner_lock().expect("owner lock opens");
        hold_lock(&owner);
        let expected = expected_descriptor(&directory);
        let mut waiter = Box::pin(wait_for_daemon_stop(&expected));

        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut waiter)
                .await
                .is_err(),
            "a missing descriptor cannot prove shutdown while the owner lock is held"
        );

        drop(owner);
        let result = waiter
            .await
            .expect("releasing the owner lock confirms stop");
        assert!(result["stopped"].as_bool().unwrap_or(false));
        assert_eq!(
            result["instance_id"],
            "22222222-2222-4222-8222-222222222222"
        );
    }

    #[tokio::test]
    #[serial]
    async fn stop_refuses_malformed_and_insecure_existing_descriptors() {
        let directory = runtime_dir();
        create_owner_lock(&directory);
        let owner = open_daemon_owner_lock().expect("owner lock opens");
        hold_lock(&owner);
        let descriptor_path = daemon_runtime::descriptor_path();

        fs::write(&descriptor_path, b"{not-json}").expect("malformed descriptor writes");
        fs::set_permissions(&descriptor_path, fs::Permissions::from_mode(0o600))
            .expect("malformed descriptor mode sets");
        let expected = expected_descriptor(&directory);
        let error = wait_for_daemon_stop(&expected)
            .await
            .expect_err("malformed descriptor must refuse shutdown confirmation");
        assert!(
            format!("{error:#}").contains("current daemon discovery is invalid"),
            "unexpected malformed descriptor refusal: {error:#}"
        );

        fs::write(
            &descriptor_path,
            serde_json::to_vec(&expected).expect("descriptor serializes"),
        )
        .expect("insecure descriptor writes");
        fs::set_permissions(&descriptor_path, fs::Permissions::from_mode(0o644))
            .expect("insecure descriptor mode sets");
        let error = wait_for_daemon_stop(&expected)
            .await
            .expect_err("insecure descriptor must refuse shutdown confirmation");
        assert!(
            format!("{error:#}").contains("current daemon discovery is invalid"),
            "unexpected insecure descriptor refusal: {error:#}"
        );

        drop(owner);
        fs::remove_file(descriptor_path).expect("descriptor removes");
    }

    #[test]
    #[serial]
    fn owner_lock_rejects_symlink_and_insecure_mode() {
        let directory = runtime_dir();
        let target = directory.join("owner-target");
        fs::write(&target, b"lock").expect("target writes");
        std::os::unix::fs::symlink(&target, directory.join("owner.lock")).expect("symlink creates");
        assert!(open_daemon_owner_lock().is_err());
        fs::remove_file(directory.join("owner.lock")).expect("symlink removes");
        fs::write(directory.join("owner.lock"), b"lock").expect("lock writes");
        // On macOS a new file takes its directory's group, and chmod silently
        // drops S_ISGID when that group is not one of ours: under /tmp (group
        // wheel) 0o2600 lands as 0o600, a secure mode, and the refusal below
        // then fails for the fixture's sake. Give the file our own group first.
        std::os::unix::fs::chown(
            directory.join("owner.lock"),
            None,
            Some(unsafe { libc::getegid() }),
        )
        .expect("lock group sets");
        for mode in [0o400, 0o644, 0o700, 0o4600, 0o2600, 0o1600] {
            fs::set_permissions(
                directory.join("owner.lock"),
                fs::Permissions::from_mode(mode),
            )
            .expect("insecure mode sets");
            let applied = fs::symlink_metadata(directory.join("owner.lock"))
                .expect("lock metadata reads")
                .permissions()
                .mode()
                & 0o7777;
            assert_eq!(applied, mode, "the fixture did not apply mode {mode:o}");
            assert!(open_daemon_owner_lock().is_err(), "mode {mode:o}");
        }
        fs::remove_file(target).expect("target removes");
    }

    #[test]
    #[serial]
    fn owner_lock_rejects_a_displaced_hardlink_inode() {
        let directory = runtime_dir();
        let target = directory.join("owner-target");
        fs::write(&target, b"lock").expect("target writes");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).expect("target mode sets");
        fs::hard_link(&target, directory.join("owner.lock")).expect("hardlink creates");
        assert!(open_daemon_owner_lock().is_err());
        fs::remove_file(directory.join("owner.lock")).expect("hardlink removes");
        fs::remove_file(target).expect("target removes");
    }

    async fn observer_body(chunks: Vec<Vec<u8>>) -> hyper::body::Incoming {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("observer fixture listener");
        let address = listener.local_addr().expect("observer fixture address");
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("observer fixture accept");
            let service = service_fn(move |_request: Request<hyper::body::Incoming>| {
                let chunks = chunks.clone();
                async move {
                    let frames = futures::stream::iter(chunks.into_iter().map(|chunk| {
                        Ok::<_, std::convert::Infallible>(Frame::data(Bytes::from(chunk)))
                    }));
                    let body = StreamBody::new(frames);
                    Ok::<_, std::convert::Infallible>(Response::new(body))
                }
            });
            server_http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
                .expect("observer fixture response");
        });
        let stream = tokio::net::TcpStream::connect(address)
            .await
            .expect("observer fixture connect");
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .expect("observer fixture handshake");
        tokio::spawn(async move {
            connection
                .await
                .expect("observer fixture client connection");
        });
        sender
            .send_request(
                Request::builder()
                    .uri("/")
                    .body(Full::new(Bytes::new()))
                    .expect("observer fixture request"),
            )
            .await
            .expect("observer fixture response headers")
            .into_body()
    }

    #[tokio::test]
    async fn observer_parser_handles_split_frames_and_stops_on_reconnect() {
        let body = observer_body(vec![
            br#"{"type":"state""#.to_vec(),
            br#","connection_id":"synthetic-connection","connection_mode":"private","connection_policy_epoch":7,"connection_institution_id":"ucsf","snapshot":{},"runs":[]}
{"type":"reconnect","cursor":"cursor-2"}
"#
            .to_vec(),
        ])
        .await;
        let mut frames = Vec::new();
        let cursor = read_observer_frames(body, |frame| {
            let reconnect = matches!(&frame, ObserveEvent::Reconnect { .. });
            frames.push(frame);
            std::future::ready(if reconnect {
                Ok(std::ops::ControlFlow::Break(Some("cursor-2".into())))
            } else {
                Ok(std::ops::ControlFlow::Continue(()))
            })
        })
        .await
        .expect("split NDJSON frames parse");
        assert_eq!(cursor.as_deref(), Some("cursor-2"));
        assert_eq!(frames.len(), 2);
        match &frames[0] {
            ObserveEvent::State {
                connection_policy_epoch,
                connection_institution_id,
                ..
            } => {
                assert_eq!(*connection_policy_epoch, 7);
                assert_eq!(connection_institution_id.as_deref(), Some("ucsf"));
            }
            _ => panic!("expected state frame"),
        }
    }

    #[tokio::test]
    async fn observer_parser_rejects_malformed_and_oversized_framing() {
        let malformed = observer_body(vec![b"{not-json}\n".to_vec()]).await;
        let error = read_observer_frames(malformed, |_| {
            std::future::ready(Ok(std::ops::ControlFlow::Continue(())))
        })
        .await
        .expect_err("malformed observer JSON must fail closed");
        assert!(error.to_string().contains("Invalid Crew observer frame"));

        let mut oversized = vec![b'x'; 1_048_577];
        oversized.push(b'\n');
        let oversized = observer_body(vec![oversized]).await;
        let error = read_observer_frames(oversized, |_| {
            std::future::ready(Ok(std::ops::ControlFlow::Continue(())))
        })
        .await
        .expect_err("oversized observer frame must fail closed");
        assert!(error.to_string().contains("exceeds 1 MiB"));
    }

    #[tokio::test]
    #[serial]
    async fn identity_mismatch_refuses_before_sending_human_proof() {
        let expected = expected_descriptor(&runtime_dir());
        let mut mismatched = expected.identity();
        mismatched.instance_id = "33333333-3333-4333-8333-333333333333".into();
        let (descriptor, proofs) = daemon_http_fixture(
            Bytes::from_static(b"must not reach handler"),
            "text/plain",
            mismatched,
            hyper::StatusCode::OK,
        )
        .await;
        let client = CrewClient {
            descriptor,
            proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
        };
        let error = client
            .request_text(
                "POST",
                "/crew/conversations",
                Some(serde_json::json!({"prompt":"x"})),
            )
            .await
            .expect_err("mismatched daemon identity must refuse");
        assert!(error.to_string().contains("identity changed"));
        assert_eq!(
            proofs.lock().expect("fixture capture lock").as_slice(),
            &[None],
            "the identity probe carries no human proof and the authenticated request is never sent"
        );
    }

    #[tokio::test]
    #[serial]
    async fn request_text_returns_plain_text_and_empty_successes() {
        for body in [Bytes::from_static(b"daemon reply"), Bytes::new()] {
            let descriptor = expected_descriptor(&runtime_dir());
            let (descriptor, proofs) = daemon_http_fixture(
                body.clone(),
                "text/plain",
                descriptor.identity(),
                hyper::StatusCode::OK,
            )
            .await;
            let client = CrewClient {
                descriptor,
                proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
            };
            let response = client
                .request_text("GET", "/crew/conversations/session-1", None)
                .await
                .expect("plain-text response succeeds");
            assert_eq!(response.as_bytes(), body.as_ref());
            assert_eq!(
                proofs.lock().expect("fixture capture lock").as_slice(),
                &[
                    None,
                    Some("synthetic-human-proof-01234567890123456789".into())
                ]
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn authenticated_requests_only_mark_json_when_a_body_is_present() {
        for (body, expected_wire_body, expected_content_type) in [
            (None, Bytes::new(), None),
            (
                Some(serde_json::json!({"file_capability":"capability-1"})),
                Bytes::from_static(br#"{"file_capability":"capability-1"}"#),
                Some("application/json"),
            ),
            (
                Some(Value::Null),
                Bytes::from_static(b"null"),
                Some("application/json"),
            ),
        ] {
            let (descriptor, captured) = request_header_fixture().await;
            let client = CrewClient {
                descriptor,
                proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
            };
            client
                .request("DELETE", "/crew/transfers/transfer-1", body)
                .await
                .expect("synthetic cleanup request succeeds");
            let requests = captured.lock().expect("request capture lock");
            let request = requests.first().expect("authenticated request captured");
            assert_eq!(request.method, "DELETE");
            assert_eq!(request.content_type.as_deref(), expected_content_type);
            assert_eq!(request.body, expected_wire_body);
        }
    }

    #[tokio::test]
    #[serial]
    async fn request_text_refuses_a_body_over_the_response_bound() {
        let body = Bytes::from(vec![b'x'; 16 * 1024 * 1024 + 1]);
        let expected = expected_descriptor(&runtime_dir());
        let (descriptor, _) = daemon_http_fixture(
            body,
            "text/plain",
            expected.identity(),
            hyper::StatusCode::OK,
        )
        .await;
        let client = CrewClient {
            descriptor,
            proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
        };
        let error = client
            .request_text("GET", "/crew/conversations/session-1", None)
            .await
            .expect_err("oversized response must be refused");
        assert!(error.to_string().contains("exceeded its size limit"));
    }

    #[tokio::test]
    #[serial]
    async fn typed_daemon_http_refusals_preserve_status_and_kind() {
        let expected = expected_descriptor(&runtime_dir());
        let (descriptor, _) = daemon_http_fixture(
            Bytes::from_static(br#"{"status":"unknown","error":"expired"}"#),
            "application/json",
            expected.identity(),
            hyper::StatusCode::CONFLICT,
        )
        .await;
        let client = CrewClient {
            descriptor,
            proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
        };
        let error = client
            .request("POST", "/action-required/elicitation", None)
            .await
            .expect_err("typed daemon refusal must be returned");
        let refusal = error
            .downcast_ref::<DaemonRefusal>()
            .expect("HTTP refusal must retain its typed error");
        assert_eq!(refusal.status, 409);
        assert_eq!(refusal.kind.as_deref(), Some("unknown"));
    }

    const INSTITUTION_REFUSAL: &str = "Crew institution does not match the model's resolved affiliation; choose a local model or a model approved for this institution";

    #[test]
    fn an_institution_refusal_keeps_its_details_for_the_desktops_sentence() {
        let details = serde_json::json!({
            "model": "gpt-5.5",
            "approved_for": ["ucsf"],
            "workspace": "foreign-lab",
            "workspace_institution": "stanford",
        });
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "code": "crew_request_refused",
                "error": INSTITUTION_REFUSAL,
                "institution_refusal": details,
            })),
            "fallback",
        );
        assert_eq!(refusal.institution_refusal.as_ref(), Some(&details));
        assert_eq!(refusal.message(), INSTITUTION_REFUSAL);
        let older = daemon_refusal(
            400,
            Some(&serde_json::json!({ "error": INSTITUTION_REFUSAL, "institution_refusal": "x" })),
            "fallback",
        );
        assert_eq!(older.institution_refusal, None, "only an object is kept");
        assert_eq!(
            refusal.connection_institution, None,
            "the model refusal names none"
        );
    }

    /// W2-CLI-7: admission's refusal of a connection set to another institution carries the
    /// model's details as well, and `connection_institution` is what marks it as being about
    /// the connection, so it is kept beside them.
    #[test]
    fn a_connection_institution_refusal_keeps_the_connections_institution() {
        const SENTENCE: &str = "This connection is for stanford, but lab belongs to ucsf.";
        let details = serde_json::json!({
            "model": "gpt-5.5",
            "approved_for": ["ucsf"],
            "workspace": "lab",
            "workspace_institution": "ucsf",
        });
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "code": "crew_institution_mismatch",
                "error": SENTENCE,
                "connection_institution": "stanford",
                "institution_refusal": details,
            })),
            "fallback",
        );
        assert_eq!(refusal.connection_institution.as_deref(), Some("stanford"));
        assert_eq!(refusal.institution_refusal.as_ref(), Some(&details));
        assert_eq!(refusal.message(), SENTENCE);
        for absent in [
            serde_json::json!(""),
            serde_json::json!(7),
            serde_json::json!(null),
        ] {
            let refusal = daemon_refusal(
                400,
                Some(&serde_json::json!({
                    "code": "crew_institution_mismatch",
                    "error": SENTENCE,
                    "connection_institution": absent,
                })),
                "fallback",
            );
            assert_eq!(refusal.connection_institution, None, "{absent}");
        }
    }

    /// W2-CLI-14: the route's body for a request the daemon never sent (`lost_request`) keeps
    /// its code and its sentence, which the crew commands then print as they are.
    #[test]
    fn a_request_the_daemon_never_sent_keeps_its_code_and_sentence() {
        const SENTENCE: &str = "Couldn't sign in to hpc as bob: the server refused this computer's SSH key. Nothing was sent.";
        let refusal = daemon_refusal(
            503,
            Some(&serde_json::json!({
                "code": "crew_not_sent",
                "error": SENTENCE,
                "ssh_code": "crew_ssh_key_refused",
            })),
            "fallback",
        );
        assert_eq!(refusal.kind.as_deref(), Some("crew_not_sent"));
        assert_eq!(refusal.message(), SENTENCE);
    }

    #[test]
    fn daemon_refusals_keep_the_daemons_exact_sentence() {
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({ "error": INSTITUTION_REFUSAL })),
            "fallback",
        );
        assert_eq!(
            refusal.to_string(),
            format!("Daemon returned 400: {INSTITUTION_REFUSAL}")
        );
        let quoted = daemon_refusal(
            409,
            Some(&serde_json::json!({ "message": r#"Say "stop" \ then retry"# })),
            "fallback",
        );
        assert_eq!(
            quoted.to_string(),
            r#"Daemon returned 409: Say "stop" \ then retry"#
        );
    }

    #[test]
    fn daemon_refusals_still_escape_terminal_controls_and_invisible_formatting() {
        let hostile = "red\u{1b}[31m\nnext\u{202e}flip\u{2068}iso\u{200b}zero";
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({ "error": hostile })),
            "fallback",
        )
        .to_string();
        for raw in ['\u{1b}', '\n', '\u{202e}', '\u{2068}', '\u{200b}'] {
            assert!(!refusal.contains(raw), "raw {raw:?} reached the terminal");
        }
        for escaped in ["\\u{1b}[31m", "\\n", "\\u{202e}", "\\u{2068}", "\\u{200b}"] {
            assert!(
                refusal.contains(escaped),
                "{escaped} missing from {refusal}"
            );
        }
        let fallback = daemon_refusal(502, None, "Gateway's answer was not JSON").to_string();
        assert_eq!(
            fallback,
            "Daemon returned 502: Gateway's answer was not JSON"
        );
    }

    /// `broker/join.rs`'s literal `already_approved` refusal.
    const ALREADY_APPROVED: &str = "already_approved: You already entered a code for @eve. If it didn't match their computer, enter the code they sent and choose Replace.";

    #[test]
    fn a_broker_refusal_carries_the_brokers_code_and_its_own_text() {
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "code": "crew_request_refused",
                "broker_code": "already_approved",
                "error": ALREADY_APPROVED,
            })),
            "fallback",
        );
        assert_eq!(refusal.kind.as_deref(), Some("crew_request_refused"));
        assert_eq!(refusal.broker_code.as_deref(), Some("already_approved"));
        assert_eq!(refusal.message(), ALREADY_APPROVED);

        let plain = daemon_refusal(
            400,
            Some(&serde_json::json!({ "code": "crew_request_refused", "error": "x" })),
            "fallback",
        );
        assert_eq!(plain.broker_code, None);
    }

    #[test]
    fn an_older_daemons_envelope_is_unwrapped_to_the_brokers_text() {
        let envelope = format!(
            "Crew broker refused request: {}",
            serde_json::json!({"code": "already_approved", "message": ALREADY_APPROVED})
        );
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({ "code": "crew_request_refused", "error": envelope })),
            "fallback",
        );
        assert_eq!(refusal.broker_code.as_deref(), Some("already_approved"));
        assert_eq!(refusal.message(), ALREADY_APPROVED);
        assert!(!refusal.to_string().contains("Crew broker refused request"));
        assert!(!refusal.to_string().contains('{'));

        let code_only = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "error": "Crew broker refused request: {\"code\":\"stale_cursor\"}"
            })),
            "fallback",
        );
        assert_eq!(code_only.broker_code.as_deref(), Some("stale_cursor"));
        assert_eq!(code_only.message(), "stale_cursor");

        for unreadable in [
            "Crew broker refused request: not json",
            "Crew broker refused request: {\"message\":\"no code\"}",
            "Crew broker refused request: {\"code\":\"Not A Code\",\"message\":\"x\"}",
        ] {
            let refusal = daemon_refusal(
                400,
                Some(&serde_json::json!({ "error": unreadable })),
                "fallback",
            );
            assert_eq!(refusal.broker_code, None, "{unreadable}");
            assert_eq!(refusal.message(), unreadable);
        }
    }

    #[test]
    fn a_broker_code_is_only_ever_a_code() {
        let hostile = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "broker_code": "name_taken\u{1b}[31m",
                "error": "name_taken: x",
            })),
            "fallback",
        );
        assert_eq!(hostile.broker_code, None);
        let long = "a".repeat(300);
        let capped = daemon_refusal(
            400,
            Some(&serde_json::json!({ "broker_code": long, "error": "x" })),
            "fallback",
        );
        assert_eq!(capped.broker_code.map(|code| code.len()), Some(128));
    }

    #[test]
    fn a_broker_refusal_keeps_its_apostrophes_and_still_escapes_controls() {
        let text = "code_mismatch: The host hasn't let this device in.\u{1b}[31m";
        let envelope = format!(
            "Crew broker refused request: {}",
            serde_json::json!({"code": "code_mismatch", "message": text})
        );
        for body in [
            serde_json::json!({ "broker_code": "code_mismatch", "error": text }),
            serde_json::json!({ "error": envelope }),
        ] {
            let refusal = daemon_refusal(400, Some(&body), "fallback");
            assert!(
                refusal.message().contains("hasn't"),
                "{}",
                refusal.message()
            );
            assert!(!refusal.message().contains("hasn\\'t"));
            assert!(!refusal.message().contains('\u{1b}'));
            assert!(refusal.message().ends_with("in.\\u{1b}[31m"));
        }
    }

    #[tokio::test]
    #[serial]
    async fn daemon_http_refusal_text_carries_the_apostrophe_unescaped() {
        let expected = expected_descriptor(&runtime_dir());
        let body = serde_json::to_vec(&serde_json::json!({
            "status": "crew_institution_mismatch",
            "error": INSTITUTION_REFUSAL,
        }))
        .expect("refusal serializes");
        let (descriptor, _) = daemon_http_fixture(
            Bytes::from(body),
            "application/json",
            expected.identity(),
            hyper::StatusCode::BAD_REQUEST,
        )
        .await;
        let client = CrewClient {
            descriptor,
            proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
        };
        let error = client
            .request("POST", "/crew/connections/c/runs", None)
            .await
            .expect_err("the daemon refused");
        let text = format!("{error:#}");
        assert!(text.contains("the model's resolved affiliation"), "{text}");
        assert!(!text.contains("model\\'s"), "{text}");
    }

    /// The prompts a scripted reader was asked, in order.
    type Asked = Arc<Mutex<Vec<&'static str>>>;
    /// One scripted answer.
    type Answer = std::future::Ready<anyhow::Result<zeroize::Zeroizing<String>>>;

    /// A reader that answers each prompt with the next scripted line and records the prompts.
    fn scripted(answers: &[&str]) -> (Asked, impl FnMut(&'static str, bool) -> Answer) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let mut answers: Vec<String> = answers.iter().rev().map(|a| (*a).to_owned()).collect();
        (asked, move |prompt: &'static str, _stdin: bool| {
            seen.lock().expect("prompts").push(prompt);
            std::future::ready(
                answers
                    .pop()
                    .map(zeroize::Zeroizing::new)
                    .ok_or_else(|| anyhow::anyhow!("no more input")),
            )
        })
    }

    /// CLI-2: `credentials init` asks for the new passphrase twice and refuses a mismatch
    /// before anything is sent; `unlock` asks once.
    #[tokio::test]
    async fn a_new_vault_passphrase_is_typed_twice() {
        let (asked, read) = scripted(&["vault words", "vault words"]);
        let passphrase = vault_passphrase("init", false, read)
            .await
            .expect("the same passphrase twice");
        assert_eq!(passphrase.as_str(), "vault words");
        assert_eq!(
            *asked.lock().unwrap(),
            [NEW_VAULT_PASSPHRASE, VAULT_PASSPHRASE_AGAIN]
        );

        let (_, read) = scripted(&["vault words", "vault wrods"]);
        let error = vault_passphrase("init", false, read)
            .await
            .expect_err("a typo");
        assert_eq!(
            error.to_string(),
            "The two passphrases don't match. The vault was not set up."
        );

        let (asked, read) = scripted(&["vault words"]);
        vault_passphrase("unlock", false, read)
            .await
            .expect("unlock");
        assert_eq!(*asked.lock().unwrap(), [VAULT_PASSPHRASE]);

        let (asked, read) = scripted(&["vault words"]);
        vault_passphrase("init", true, read)
            .await
            .expect("one line from stdin");
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    /// CLI-7: a failed connect keeps OpenSSH's words, line by line, terminal-safe.
    #[test]
    fn a_connect_refusal_keeps_its_detail_line_by_line() {
        let refused = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "code": "crew_ssh_host_key_unknown",
                "error": "Crew SSH failure [host_key; child_before_cleanup=exit_255]: x",
                "detail": "Host key verification failed.\r\nfingerprint SHA256:abc\u{1b}[2J"
            })),
            "fallback",
        );
        assert_eq!(refused.kind.as_deref(), Some("crew_ssh_host_key_unknown"));
        assert_eq!(
            refused.detail(),
            Some("Host key verification failed.\nfingerprint SHA256:abc\\u{1b}[2J")
        );
        let none = daemon_refusal(400, Some(&serde_json::json!({"error": "x"})), "fallback");
        assert_eq!(none.detail(), None);
    }

    /// C13, C28: the frame the daemon really sends when a sign-in worked and the server has no
    /// Crew in the account (`handoff_failure_frame`): `crew_handoff_failed` with
    /// `bridge_missing`, read as `crew_bridge_missing`. The same code without the flag stays
    /// what it was.
    #[test]
    fn a_sign_in_without_crew_on_the_server_is_crew_bridge_missing() {
        let frame = serde_json::json!({
            "type": "error", "code": "crew_handoff_failed",
            "error": "Signed in, but Crew couldn't start on the server.", "bridge_missing": true
        });
        let missing = bridge_missing_frame(&frame).expect("a missing bridge");
        assert_eq!(missing.kind.as_deref(), Some("crew_bridge_missing"));
        assert_eq!(missing.status, 409);
        let plain =
            serde_json::json!({"type": "error", "code": "crew_handoff_failed", "error": "x"});
        assert!(bridge_missing_frame(&plain).is_none());
        let exit = serde_json::json!({"type": "exit", "bridge_missing": true});
        assert!(bridge_missing_frame(&exit).is_none());
    }

    /// A 403 that says the key was not accepted marks the daemon as one this command cannot
    /// use; a non-403 refusal is an ordinary error.
    #[test]
    fn a_refused_key_marks_the_daemon_unusable() {
        for code in [
            "crew_user_action_required",
            "crew_human_authority_unavailable",
            "unknown_forbidden",
        ] {
            let refused = daemon_refusal(
                403,
                Some(&serde_json::json!({"code": code, "error": "x"})),
                "fallback",
            );
            assert!(key_refused(&refused.into()), "{code}");
        }
        let other = daemon_refusal(
            409,
            Some(&serde_json::json!({"code": "crew_registry_unreadable", "error": "x"})),
            "fallback",
        );
        assert!(!key_refused(&other.into()));
    }

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A running daemon whose starter saved its key is used with that key, and nothing is
    /// asked; the key file is private.
    #[tokio::test]
    #[serial]
    async fn a_saved_key_connects_without_asking() {
        let descriptor = serving_daemon_fixture().await;
        daemon_runtime::write_user_action_key(&descriptor, KEY).expect("key saves");
        let mode = fs::metadata(daemon_runtime::user_action_key_path())
            .expect("key file exists")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let client = CrewClient::connect_with_input(true, false)
            .await
            .expect("connects with the saved key");
        assert_eq!(client.proof.as_str(), KEY);
        let _ = fs::remove_file(daemon_runtime::user_action_key_path());
        let _ = fs::remove_file(daemon_runtime::descriptor_path());
    }

    /// A running daemon with no saved key for its instance (one an older Biorouter started) is
    /// refused under `--no-start` with a sentence that says what to do, never a prompt.
    #[tokio::test]
    #[serial]
    async fn a_daemon_without_a_saved_key_needs_a_restart_under_no_start() {
        let descriptor = serving_daemon_fixture().await;
        let mut other = descriptor.clone();
        other.instance_id = "33333333-3333-4333-8333-333333333333".into();
        daemon_runtime::write_user_action_key(&other, KEY).expect("key saves");
        let error = match CrewClient::connect_with_input(true, false).await {
            Ok(_) => panic!("a key for another instance must not be used"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), DAEMON_NEEDS_RESTART);
        assert_eq!(
            error.downcast_ref::<Restated>().and_then(|r| r.code),
            Some(DAEMON_NEEDS_RESTART_CODE)
        );
        let _ = fs::remove_file(daemon_runtime::user_action_key_path());
        let _ = fs::remove_file(daemon_runtime::descriptor_path());
    }

    #[tokio::test]
    #[serial]
    async fn crew_credentials_no_start_refuses_before_any_vault_prompt() {
        runtime_dir();
        for action in ["status", "lock", "init", "unlock"] {
            let error = credentials_control(action, true, false, false)
                .await
                .expect_err(
                    "no-start credentials must not launch a daemon or ask for a passphrase",
                );
            assert_eq!(
                error
                    .downcast_ref::<Restated>()
                    .and_then(|refusal| refusal.code),
                Some(DAEMON_NOT_RUNNING_CODE),
                "{action} must report missing daemon before reaching its credential operation"
            );
        }
    }

    /// `daemon stop` with nothing running says so and asks for nothing.
    #[tokio::test]
    #[serial]
    async fn stop_with_no_daemon_says_so() {
        runtime_dir();
        let error = daemon_control("stop", false).await.expect_err("no daemon");
        assert_eq!(error.to_string(), DAEMON_NOT_RUNNING);
    }

    /// CLI-12: no discovery record, and one a killed daemon left behind, both say that no
    /// daemon is running, with one code, instead of the operating system's error.
    #[tokio::test]
    #[serial]
    async fn status_says_no_daemon_is_running_whatever_it_left_behind() {
        let directory = runtime_dir();
        let socket = directory.join("daemon.sock");
        // Nothing left; a record whose socket is gone; a record whose socket nobody listens on.
        for left in ["nothing", "record", "dead socket"] {
            let _ = fs::remove_file(&socket);
            if left != "nothing" {
                daemon_runtime::write_private(
                    &daemon_runtime::descriptor_path(),
                    &expected_descriptor(&directory),
                )
                .expect("stale descriptor writes");
            }
            if left == "dead socket" {
                drop(std::os::unix::net::UnixListener::bind(&socket).expect("socket binds"));
                fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
                    .expect("socket is private");
            }
            let error = daemon_control("status", false)
                .await
                .expect_err("no daemon");
            assert_eq!(error.to_string(), DAEMON_NOT_RUNNING, "left: {left}");
            assert_eq!(
                error.downcast_ref::<Restated>().and_then(|r| r.code),
                Some(DAEMON_NOT_RUNNING_CODE)
            );
        }
        let _ = fs::remove_file(daemon_runtime::descriptor_path());
        let _ = fs::remove_file(&socket);
    }

    /// CLI-13 and CLI-14: the platform refusal comes before any prompt, and a hidden prompt
    /// without a terminal is the usage refusal.
    #[test]
    fn platform_and_terminal_refusals_are_typed() {
        require_supported_platform(true).expect("unix");
        let error = require_supported_platform(false).expect_err("elsewhere");
        assert!(error
            .to_string()
            .starts_with("Shared Crew daemon IPC is unavailable on this platform."));
        assert_eq!(
            error.downcast_ref::<Restated>().and_then(|r| r.code),
            Some("crew_platform_unsupported")
        );
        secret_prompt_possible(true).expect("a terminal");
        let refusal: NeedsTerminal = secret_prompt_possible(false).expect_err("no terminal");
        assert!(refusal.to_string().contains("--passphrase-stdin"));
    }

    /// SF2-N6: `auth` with no terminal is the usage refusal every other such command gives
    /// (exit 2), and names `connect` for a server that takes the key alone.
    #[test]
    fn auth_without_a_terminal_is_the_usage_refusal_and_names_connect() {
        sign_in_possible(true).expect("a terminal");
        let refusal: NeedsTerminal = sign_in_possible(false).expect_err("no terminal");
        let text = refusal.to_string();
        assert_eq!(text, AUTH_NEEDS_A_TERMINAL);
        assert!(text.contains("biorouter crew connect"), "{text}");
        assert!(!text.contains("MFA"), "{text}");
        // Crew's ssh never shows a host-key prompt (`StrictHostKeyChecking yes`).
        assert!(!text.contains("host-key"), "{text}");
        // It survives the `?` into an anyhow error, which is what `main` downcasts.
        let error: anyhow::Error = sign_in_possible(false).unwrap_err().into();
        assert!(error.chain().any(|cause| cause.is::<NeedsTerminal>()));
    }

    /// SETUPHPC2-F-B: a terminal size the daemon would refuse (a 0x0 pty from `ssh -tt`) is
    /// never sent; an unknown size is 80 by 24 and any other is clamped into its range.
    #[test]
    fn a_sign_in_terminal_size_is_always_one_the_daemon_accepts() {
        assert_eq!(sign_in_terminal_size(0, 0), (80, 24));
        assert_eq!(sign_in_terminal_size(0, 50), (80, 24));
        assert_eq!(sign_in_terminal_size(120, 0), (80, 24));
        assert_eq!(sign_in_terminal_size(10, 2), (20, 5));
        assert_eq!(sign_in_terminal_size(900, 900), (500, 200));
        assert_eq!(sign_in_terminal_size(132, 43), (132, 43));
        for cols in [0, 1, 19, 20, 80, 500, 501, u16::MAX] {
            for rows in [0, 1, 4, 5, 24, 200, 201, u16::MAX] {
                let (cols, rows) = sign_in_terminal_size(cols, rows);
                assert!((20..=500).contains(&cols) && (5..=200).contains(&rows));
            }
        }
    }

    /// CLIDOCS-F6: `credentials unlock` with no vault refuses before any passphrase is asked,
    /// in a sentence that names what to run, with its own code.
    #[test]
    fn unlocking_without_a_vault_is_refused_before_the_passphrase() {
        for (status, sentence) in [
            (
                serde_json::json!({"backend": "keyring", "initialized": false, "locked": false, "available": true}),
                NO_VAULT_TO_UNLOCK,
            ),
            (
                serde_json::json!({"backend": "keyring", "initialized": false, "locked": false, "available": false}),
                NO_VAULT_NO_KEYRING,
            ),
            (
                serde_json::json!({"backend": "file", "initialized": false, "locked": false, "available": true}),
                NO_VAULT_TO_UNLOCK_FILES,
            ),
        ] {
            let error = no_vault_to_unlock(&status).expect_err("no vault");
            assert_eq!(error.to_string(), sentence);
            assert_eq!(
                error.downcast_ref::<Restated>().and_then(|r| r.code),
                Some(NO_VAULT_TO_UNLOCK_CODE)
            );
        }
        for sentence in [NO_VAULT_TO_UNLOCK, NO_VAULT_NO_KEYRING] {
            assert!(
                sentence.contains("biorouter crew credentials init"),
                "{sentence}"
            );
        }
        no_vault_to_unlock(&serde_json::json!({"backend": "encrypted_vault", "initialized": true, "locked": true, "available": true}))
            .expect("a locked vault can be unlocked");
    }

    /// AGT2-N5: a refusal keeps the daemon's machine-readable fields for JSON output, bounded,
    /// and never the daemon's own `request_id`.
    #[test]
    fn a_refusal_keeps_the_daemons_structured_fields() {
        let refusal = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "code": "crew_mode_mismatch",
                "error": "Your connection is Private, but this request required Public.",
                "actual_mode": "private",
                "expected_mode": "public",
                "workspace": "lab",
                "request_id": "the-daemons",
                "candidates": (0..100).map(|n| format!("c{n}")).collect::<Vec<_>>(),
                "host": "x".repeat(5000),
                "reason": null,
                "unrelated": "dropped",
            })),
            "fallback",
        );
        let fields = refusal.fields();
        assert_eq!(fields["actual_mode"], "private");
        assert_eq!(fields["expected_mode"], "public");
        assert_eq!(fields["workspace"], "lab");
        assert_eq!(refusal.field_text("workspace"), Some("lab"));
        assert!(!fields.contains_key("request_id"));
        assert!(!fields.contains_key("unrelated"));
        assert!(!fields.contains_key("reason"), "a null is not kept");
        assert_eq!(fields["candidates"].as_array().map(Vec::len), Some(64));
        assert_eq!(fields["host"].as_str().map(str::len), Some(4096));
        let institution = daemon_refusal(
            400,
            Some(&serde_json::json!({
                "code": "crew_institution_mismatch",
                "error": "x",
                "institution_refusal": {"model": "gpt-5.5", "approved_for": ["ucsf"], "workspace": "lab", "workspace_institution": "stanford"},
            })),
            "fallback",
        );
        assert_eq!(
            institution.fields()["institution_refusal"]["approved_for"],
            serde_json::json!(["ucsf"])
        );
    }

    fn decode_sse(input: &[u8]) -> anyhow::Result<(Vec<serde_json::Value>, EventDecoder)> {
        let mut decoder = EventDecoder::default();
        let mut events = Vec::new();
        for byte in input {
            if let Some(value) = decoder.push(*byte)? {
                events.push(value);
            }
        }
        Ok((events, decoder))
    }

    #[test]
    fn sse_decoder_accepts_lf_crlf_and_multidata_frames() {
        let (events, decoder) =
            decode_sse(b": keep-alive\r\n\r\ndata: {\"kind\":\ndata: \"joined\"}\r\n\r\n")
                .expect("valid SSE frames decode");
        assert!(decoder.at_boundary());
        assert_eq!(events, vec![serde_json::json!({"kind": "joined"})]);
    }

    #[test]
    fn sse_decoder_emits_each_event_and_ignores_non_data_fields() {
        let (events, decoder) =
            decode_sse(b"event: delta\nid: first\ndata: {\"n\":1}\n\n\ndata: {\"n\":2}\n\n")
                .expect("valid events decode");
        assert!(decoder.at_boundary());
        assert_eq!(
            events,
            vec![serde_json::json!({"n": 1}), serde_json::json!({"n": 2})]
        );
    }

    #[test]
    fn sse_decoder_rejects_invalid_utf8_and_json() {
        let utf8 = decode_sse(b"data: \xff\n\n")
            .map(|_| ())
            .expect_err("invalid UTF-8 must fail closed");
        assert!(utf8.to_string().contains("invalid UTF-8"));

        let json = decode_sse(b"data: {not-json}\n\n")
            .map(|_| ())
            .expect_err("invalid JSON must fail closed");
        assert!(json.to_string().contains("not valid JSON"));
    }

    #[test]
    fn sse_decoder_rejects_empty_data_frames() {
        let error = decode_sse(b"data\n\n")
            .map(|_| ())
            .expect_err("empty SSE data must fail closed");
        assert!(error.to_string().contains("not valid JSON"));
    }

    #[test]
    fn sse_decoder_detects_truncated_and_oversized_frames() {
        let (_, truncated) = decode_sse(b"data: {\"unfinished\": true}\n")
            .expect("a partial frame is accepted until EOF");
        assert!(!truncated.at_boundary());

        let mut decoder = EventDecoder {
            frame_bytes: MAX_SSE_FRAME,
            ..EventDecoder::default()
        };
        let error = decoder
            .push(b'x')
            .expect_err("the byte after the bound must be refused");
        assert!(error.to_string().contains("exceeds 32 MiB"));
    }

    /// A daemon that serves every connection it is offered: `/daemon/identity` answers
    /// `descriptor`'s identity and every other path answers `{"ok":true}`.
    async fn serving_daemon_fixture() -> Descriptor {
        let directory = runtime_dir();
        let socket_path = directory.join("daemon.sock");
        let _ = fs::remove_file(&socket_path);
        let listener = tokio::net::UnixListener::bind(&socket_path).expect("fixture socket binds");
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))
            .expect("fixture socket is private");
        let mut descriptor = expected_descriptor(&directory);
        descriptor.endpoint = Endpoint::Unix { path: socket_path };
        daemon_runtime::write_private(&daemon_runtime::descriptor_path(), &descriptor)
            .expect("fixture descriptor writes");
        let identity = descriptor.identity();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let identity = identity.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                        let body = if request.uri().path() == "/daemon/identity" {
                            serde_json::to_vec(&identity).expect("identity serializes")
                        } else {
                            br#"{"ok":true}"#.to_vec()
                        };
                        async move {
                            Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .expect("fixture response builds"),
                            )
                        }
                    });
                    let _ = server_http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        descriptor
    }

    /// M16: a request the connection hands back unsent is [`NotSent`], which says that nothing
    /// was sent; a connection whose task is gone takes nothing.
    #[tokio::test]
    async fn a_request_the_connection_never_took_is_not_sent() {
        let (client_end, _server_end) = tokio::net::UnixStream::pair().expect("a socket pair");
        let (mut sender, connection) = http1::handshake::<_, Full<Bytes>>(TokioIo::new(client_end))
            .await
            .expect("handshake");
        // The connection task is never run: its dispatcher is gone, so it can take nothing.
        drop(connection);
        let request = Request::builder()
            .uri("/crew/connections")
            .header("Host", "localhost")
            .body(Full::new(Bytes::new()))
            .expect("request builds");
        let error = super::send_when_ready(&mut sender, request, Duration::from_secs(1))
            .await
            .expect_err("nothing can be sent");
        let not_sent = error
            .downcast_ref::<super::NotSent>()
            .expect("the request was never written");
        assert_eq!(
            not_sent.to_string(),
            "The daemon connection wasn't ready. Nothing was sent; run it again."
        );
        assert!(!not_sent.cause().is_empty());
    }

    /// M16: every request is the identity check and then the request itself, on one connection.
    /// hyper takes the second only once the connection task has finished the first answer, and
    /// that task runs on another thread (the CLI's `block_on` host thread is not a worker). A
    /// second send that got there first was refused as "connection was not ready" about once
    /// in a thousand, which failed `crew send` and every watch at random. Each send now waits
    /// for the connection to be ready.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial]
    async fn back_to_back_requests_on_one_connection_never_fail_as_not_ready() {
        // Before the fix this failed a few times in every few thousand. Four callers on their
        // own threads, as the CLI's host thread is, make a regression all but certain to show.
        const CALLERS: usize = 4;
        const REQUESTS: usize = 5_000;
        let descriptor = serving_daemon_fixture().await;
        let client = Arc::new(CrewClient {
            descriptor,
            proof: zeroize::Zeroizing::new("synthetic-human-proof-01234567890123456789".into()),
        });
        let runtime = tokio::runtime::Handle::current();
        let callers: Vec<_> = (0..CALLERS)
            .map(|_| {
                let client = Arc::clone(&client);
                let runtime = runtime.clone();
                std::thread::spawn(move || {
                    runtime.block_on(async move {
                        let mut failures = Vec::new();
                        for _ in 0..REQUESTS {
                            if let Err(error) =
                                client.request("GET", "/crew/connections", None).await
                            {
                                failures.push(format!("{error:#}"));
                            }
                        }
                        failures
                    })
                })
            })
            .collect();
        let failures: Vec<String> = tokio::task::spawn_blocking(move || {
            callers
                .into_iter()
                .flat_map(|caller| caller.join().expect("a caller thread"))
                .collect()
        })
        .await
        .expect("the callers finish");
        assert!(
            failures.is_empty(),
            "{} of {} requests failed; the first: {:?}",
            failures.len(),
            CALLERS * REQUESTS,
            failures.first()
        );
    }

    /// An executable shell script standing in for `biorouterd`: `body` runs as it. A child
    /// process writes it, because Linux refuses to run a file this process may still hold
    /// open for writing ("Text file busy"); see `crate::test_sandbox::write_executable`.
    fn fake_daemon(directory: &Path, body: &str) -> PathBuf {
        let binary = directory.join("biorouterd");
        crate::test_sandbox::write_executable(
            &binary,
            format!("#!/bin/sh\n{body}\n").as_bytes(),
            0o755,
        );
        binary
    }

    /// W1-11: under a long `BIOROUTER_PATH_ROOT` the daemon's socket path passes the
    /// system's limit. That is refused, in a sentence naming the path, its length, the
    /// limit and the way out, before anything is spawned; it used to spawn, wait 30 s and
    /// say only "did not establish authenticated shared readiness".
    #[tokio::test]
    #[serial]
    async fn a_socket_path_over_the_limit_is_refused_before_spawning() {
        let _ = runtime_dir();
        let scratch = tempfile::tempdir().expect("scratch directory");
        let spawned = scratch.path().join("spawned");
        let binary = fake_daemon(
            scratch.path(),
            &format!("touch '{}'\nexit 1", spawned.display()),
        );
        let root = format!("/{}", "r".repeat(108));
        assert_eq!(root.len(), 109);
        let socket = Path::new(&root).join("state/daemon/daemon.sock");
        let error = launch_daemon(&binary, &socket, Duration::from_secs(5))
            .await
            .err()
            .expect("the start is refused")
            .to_string();
        assert!(
            error.starts_with("The daemon cannot start: its socket path "),
            "{error}"
        );
        assert!(error.contains(&socket.display().to_string()), "{error}");
        assert!(
            error.contains(&format!("is {} bytes long", socket.as_os_str().len())),
            "{error}"
        );
        assert!(
            error.contains(&format!("at most {}", daemon_runtime::socket_path_limit())),
            "{error}"
        );
        assert!(
            error.contains("Set BIOROUTER_PATH_ROOT to a folder whose path is at least"),
            "{error}"
        );
        assert!(!spawned.exists(), "nothing was spawned");
    }

    /// W1-31: a daemon that exits during startup is reported at once, with the error its
    /// `main` wrote to stderr, instead of after the whole 30 s wait with stderr discarded.
    #[tokio::test]
    #[serial]
    async fn an_early_child_exit_reports_its_stderr() {
        let _ = runtime_dir();
        let scratch = tempfile::tempdir().expect("scratch directory");
        let binary = fake_daemon(
            scratch.path(),
            "echo 'INFO starting the daemon' >&2\n\
             echo 'Error: Cannot bind private daemon socket /run/x/daemon.sock' >&2\n\
             echo >&2\n\
             echo 'Caused by:' >&2\n\
             echo '    path must be shorter than SUN_LEN' >&2\n\
             exit 1",
        );
        let started = std::time::Instant::now();
        let error = launch_daemon(
            &binary,
            &daemon_runtime::socket_path(),
            Duration::from_secs(30),
        )
        .await
        .err()
        .expect("the start fails")
        .to_string();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "reported after {:?}",
            started.elapsed()
        );
        assert!(
            error.starts_with(
                "The daemon did not start: Cannot bind private daemon socket \
                 /run/x/daemon.sock: path must be shorter than SUN_LEN"
            ),
            "{error}"
        );
        assert!(
            error.contains(&daemon_runtime::startup_log_path().display().to_string()),
            "{error}"
        );
        assert!(!error.contains("readiness"), "{error}");
    }

    /// A lock no daemon could hold (here a directory at `owner.lock`) does not keep the
    /// launcher waiting for a daemon that will never publish itself.
    #[tokio::test]
    #[serial]
    async fn a_lock_no_daemon_could_hold_does_not_hold_the_wait() {
        struct RemoveDir(PathBuf);
        impl Drop for RemoveDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir(&self.0);
            }
        }
        let directory = runtime_dir();
        let lock = directory.join("owner.lock");
        fs::create_dir(&lock).expect("a directory at the lock path");
        let _cleanup = RemoveDir(lock);
        let scratch = tempfile::tempdir().expect("scratch directory");
        let binary = fake_daemon(scratch.path(), "echo 'Error: Is a directory' >&2\nexit 1");
        let started = std::time::Instant::now();
        let error = launch_daemon(
            &binary,
            &daemon_runtime::socket_path(),
            Duration::from_secs(30),
        )
        .await
        .err()
        .expect("the start fails")
        .to_string();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "reported after {:?}",
            started.elapsed()
        );
        assert!(
            error.starts_with("The daemon did not start: Is a directory"),
            "{error}"
        );
    }

    /// A daemon that never publishes itself is stopped at the deadline, and what it last
    /// wrote is shown. The deadline leaves a loaded machine time to start the script.
    #[tokio::test]
    #[serial]
    async fn a_daemon_that_never_publishes_is_stopped_with_its_last_output() {
        let _ = runtime_dir();
        let scratch = tempfile::tempdir().expect("scratch directory");
        let binary = fake_daemon(scratch.path(), "echo 'still loading' >&2\nexec sleep 60");
        let error = launch_daemon(
            &binary,
            &daemon_runtime::socket_path(),
            Duration::from_secs(8),
        )
        .await
        .err()
        .expect("the start times out")
        .to_string();
        assert!(
            error.starts_with(
                "The daemon did not start within 8 seconds, so Biorouter stopped the one it \
                 had just started. Its last output: still loading"
            ),
            "{error}"
        );
    }

    #[test]
    fn the_cause_is_mains_error_or_the_last_lines() {
        let chained = "log\nError: Cannot bind\n\nCaused by:\n    0: outer 1: 2\n    1: inner\n";
        assert_eq!(
            startup_failure_cause(chained).as_deref(),
            Some("Cannot bind: outer 1: 2: inner")
        );
        let panic = "a\nb\nc\nthread 'main' panicked at src/main.rs:3:5:\nboom\n\
                     note: run with `RUST_BACKTRACE=1` environment variable\n\nd\n";
        assert_eq!(
            startup_failure_cause(panic).as_deref(),
            Some(
                "c\nthread 'main' panicked at src/main.rs:3:5:\nboom\n\
                 note: run with `RUST_BACKTRACE=1` environment variable\nd"
            )
        );
        assert_eq!(startup_failure_cause("\n  \n"), None);
    }
}
