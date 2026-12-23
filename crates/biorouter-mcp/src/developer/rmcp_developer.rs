use anyhow::anyhow;
use base64::Engine;
use include_dir::{include_dir, Dir};
use indoc::{formatdoc, indoc};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, CancelledNotificationParam, Content, ErrorCode, ErrorData,
        GetPromptRequestParams, GetPromptResult, Implementation, InitializeRequestParams,
        ListPromptsResult, LoggingLevel, LoggingMessageNotificationParam, PaginatedRequestParams,
        ProgressToken, Prompt, PromptArgument, PromptMessage, PromptMessageRole, Role,
        ServerCapabilities, ServerInfo,
    },
    schemars::JsonSchema,
    service::{NotificationContext, RequestContext},
    tool, tool_handler, tool_router, RoleServer, ServerHandler,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    env::join_paths,
    ffi::OsString,
    future::Future,
    io::{Cursor, Read as _},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::RwLock,
};
use tokio_stream::{wrappers::SplitStream, Stream as _, StreamExt as _};
use tokio_util::sync::CancellationToken;

use crate::developer::{
    paths::get_shell_path_dirs,
    shell::{shell_fact_line, shell_kind, ShellConfig, ShellKind},
};
use crate::secret_guard::SecretGuard;

use super::analyze::{types::AnalyzeParams, CodeAnalyzer};
use super::background::{bounded_preview, head_tail_preview};
use super::editor_models::{create_editor_model, EditorModel};
#[cfg(test)]
use super::shell::is_absolute_path;
use super::shell::{
    configure_shell_command, expand_path, first_line, foreground_timeout_message,
    kill_process_group,
};
use super::text_editor::{
    text_editor_insert_bounded as text_editor_insert,
    text_editor_replace_bounded as text_editor_replace,
    text_editor_undo_bounded as text_editor_undo, text_editor_view_bounded as text_editor_view,
    text_editor_write_bounded as text_editor_write,
};
use super::undo_history::{self, FileHistory};
use crate::file_access::{absolute_file_path, file_error, EditorAccess, EditorPath};
use biorouter_sandbox::bounded_fs::{AccessMode, BoundedFs};

/// The `_meta` key Biorouter's MCP client writes the dispatching chat's id
/// under, on every tool call (`McpMeta` / `session_context::SESSION_ID_HEADER`
/// in the `biorouter` crate, which this crate cannot name). The knowledge and
/// Application Drafter servers read the same key.
const SESSION_ID_META_KEY: &str = "biorouter-session-id";
pub const TOOL_DOOR_META_KEY: &str = "biorouter-tool-door";
/// The `_meta` key that asks a foreground `shell` call for its whole output
/// instead of a preview. Biorouter's client sets it for a Code Execution
/// script, which reads the output as data; the model never can.
pub const FULL_OUTPUT_META_KEY: &str = "biorouter-full-output";

/// The chat a tool call was dispatched from, when a Biorouter client sent it.
///
/// It rides the call's `_meta`, which the client composes itself — the model
/// supplies the arguments and never this — so it is the chat that asked, not a
/// chat the model named. `None` for a call from any other MCP client.
///
/// Issue #56: the shell's active-work rows carry it, because `GET /active_work`
/// shows a row only to a caller that could open its chat and answers a row
/// that names no chat as a private chat's.
fn dispatching_session_id(context: &RequestContext<RoleServer>) -> Option<String> {
    context
        .meta
        .0
        .get(SESSION_ID_META_KEY)
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn redirect_target_within_base(base: &Path, target: &str) -> Option<PathBuf> {
    // Path::join preserves relative targets and replaces the base for absolute
    // ones on every supported platform. Always check the resulting path: a
    // hand-written absolute-path predicate missed Windows C:/ and rooted forms,
    // which let an out-of-tree target bypass this snapshot-only containment.
    let resolved = base.join(target);
    resolved.starts_with(base).then_some(resolved)
}

fn captured_directory_alias(filesystem: Arc<BoundedFs>, alias: &Path) -> Arc<BoundedFs> {
    // Retain the opened alias only when it is the already-authorized object.
    // Later pathname changes cannot redirect I/O through the captured spelling.
    match BoundedFs::open(alias) {
        Ok(candidate)
            if candidate.identity() == filesystem.identity()
                && candidate.root() == filesystem.root() =>
        {
            Arc::new(candidate)
        }
        _ => filesystem,
    }
}

fn capture_workspace_filesystem(base: &Path) -> Option<Arc<BoundedFs>> {
    let filesystem = Arc::new(BoundedFs::open(base).ok()?);
    if let Some(pwd) = std::env::var_os("PWD").map(PathBuf::from) {
        if pwd.is_absolute() && pwd != base {
            let captured = captured_directory_alias(filesystem.clone(), &pwd);
            if !Arc::ptr_eq(&captured, &filesystem) {
                return Some(captured);
            }
        }
    }
    #[cfg(target_os = "macos")]
    let filesystem = if ["/private/var", "/private/tmp", "/private/etc"]
        .iter()
        .any(|prefix| base.starts_with(prefix))
    {
        match base.strip_prefix("/private") {
            Ok(suffix) => captured_directory_alias(filesystem, &Path::new("/").join(suffix)),
            Err(_) => filesystem,
        }
    } else {
        filesystem
    };
    Some(filesystem)
}

/// The text a live `shell_output` notification carries for one line of
/// output, or `None` when the line is not worth streaming.
///
/// Only the line terminator comes off — `\n`, or `\r\n` — so indentation and
/// any trailing spaces reach the client as the command printed them. This
/// used to be a full `trim()`, which flattened every indented line (a `--help`
/// listing, a stack trace, YAML) in the live view while the recorded tool
/// result kept it. A line that is nothing but whitespace is still skipped: it
/// carries nothing to watch, and the complete output, blank lines included,
/// arrives with the tool result.
fn streamed_shell_line(line: &str) -> Option<&str> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    (!line.trim().is_empty()).then_some(line)
}

/// The `data` of one live `shell_output` logging notification.
///
/// `type`, `stream` and `output` are the shape every client already reads;
/// `seq` is additive (see [`read_foreground_output`]), and so is
/// `progress_token` (see [`with_progress_token`]).
fn shell_output_notification_data(
    stream: &str,
    output: &str,
    seq: u64,
    progress_token: Option<&ProgressToken>,
) -> serde_json::Value {
    with_progress_token(
        serde_json::json!({
            "type": "shell_output",
            "stream": stream,
            "output": output,
            "seq": seq,
        }),
        progress_token,
    )
}

/// Stamp a shell logging notification's `data` with the progress token of the
/// tool call it belongs to, when that call carried one.
///
/// MCP logging notifications have no request linkage of their own, so a
/// client connection running several tool calls at once (two chats' shell
/// commands on one developer process, or one chat's parallel batch) cannot
/// tell whose line a notification is. The progress token is the one
/// per-request identifier the client chose itself and the spec has us echo
/// (on progress notifications), so echoing it here lets the client deliver
/// each line to exactly the call that ran the command instead of to every
/// call in flight. Additive: a client that ignores it sees the shape it always
/// did, and a call without a token produces no key at all.
fn with_progress_token(
    mut data: serde_json::Value,
    progress_token: Option<&ProgressToken>,
) -> serde_json::Value {
    if let (Some(token), Some(object)) = (progress_token, data.as_object_mut()) {
        if let Ok(value) = serde_json::to_value(token) {
            object.insert("progress_token".to_string(), value);
        }
    }
    data
}

/// How long the `git` calls of [`git_context_block`] may take together when a server starts. The
/// chat waits for them, so a slower `git` (a network home folder, a very large repository, a
/// loaded computer) costs the chat its git lines and no more time.
const GIT_CONTEXT_LIMIT: Duration = Duration::from_secs(2);

/// `git` had not answered at the deadline.
struct GitTooSlow;

/// What `git` prints in `cwd`, trimmed, or `None` when it cannot be started or fails. One that
/// is still running at `deadline` is ended.
fn git_output(cwd: &Path, args: &[&str], deadline: Instant) -> Result<Option<String>, GitTooSlow> {
    if Instant::now() >= deadline {
        return Err(GitTooSlow);
    }
    let mut command = std::process::Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::developer::shell::strip_daemon_private_env_std(&mut command);
    crate::developer::shell::no_console_window_std(&mut command);
    let Ok(mut child) = command.spawn() else {
        return Ok(None);
    };
    // Read on a thread of its own: `git` stops for good at a full pipe that nobody reads, and a
    // program it started can keep the pipe open after it.
    let (sender, receiver) = std::sync::mpsc::channel();
    let stdout = child.stdout.take();
    let _ = std::thread::Builder::new().spawn(move || {
        let mut printed = Vec::new();
        let read = stdout.map(|mut stdout| stdout.read_to_end(&mut printed));
        let _ = sender.send(matches!(read, Some(Ok(_))).then_some(printed));
    });
    let finished = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .and_then(|printed| loop {
            // Its output is closed, so it is ending.
            match child.try_wait() {
                Ok(Some(status)) => break Some((printed, status)),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                _ => break None,
            }
        });
    let Some((printed, status)) = finished else {
        let _ = child.kill();
        // Collected on a thread of its own: a process held in a disk or network call ends only
        // when that call returns.
        let _ = std::thread::Builder::new().spawn(move || child.wait());
        return Err(GitTooSlow);
    };
    Ok(printed
        .filter(|_| status.success())
        .map(|printed| String::from_utf8_lossy(&printed).trim().to_string()))
}

/// Build a git context + version-control policy block for the extension
/// instructions. If `cwd` is inside a git work tree, the agent is told the
/// current branch and how many files are uncommitted, plus one rule forbidding
/// destructive history ops without an explicit request. It says nothing about
/// committing: the system prompt's rule (commit or push only when the user asks)
/// is the one rule. Outside a repo, or when `git` takes longer than `limit`,
/// this returns an empty string.
fn git_context_block(cwd: &Path, limit: Duration) -> String {
    git_context_lines(cwd, Instant::now() + limit).unwrap_or_default()
}

fn git_context_lines(cwd: &Path, deadline: Instant) -> Result<String, GitTooSlow> {
    let git = |args: &[&str]| git_output(cwd, args, deadline);

    // Only emit anything when we're actually inside a work tree.
    if git(&["rev-parse", "--is-inside-work-tree"])?.as_deref() != Some("true") {
        return Ok(String::new());
    }

    let branch =
        git(&["rev-parse", "--abbrev-ref", "HEAD"])?.unwrap_or_else(|| "unknown".to_string());
    // Without `--no-optional-locks`, `git status` holds the repository's `index.lock` while it
    // works. Ended at the deadline it would leave that file behind, and every later `git add` or
    // `git commit` of the person's would refuse to run.
    let dirty = git(&["--no-optional-locks", "status", "--porcelain"])?
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
    let dirty_str = if dirty == 0 {
        "clean".to_string()
    } else {
        format!("{dirty} uncommitted change(s)")
    };

    Ok(formatdoc! {r#"

        Version control (this directory is a git repository):
        - git: branch {branch}, {dirty_str}
        - Never run history-rewriting or destructive git commands (`git reset --hard`,
          `git push --force`, `git clean -fd`, `git rebase`, branch deletion) unless the
          user explicitly asks for them.
    "#})
}

/// The opening of the Developer instructions: what the capability is for, then
/// the environment facts (operating system, working directory, the `shell:`
/// line and whether this is a container). A pure function of its inputs, so the
/// text for every operating system can be checked on any of them.
fn base_instructions(os: &str, cwd: &str, shell_fact: &str, in_container: bool) -> String {
    let container_info = if in_container { "container: true" } else { "" };
    match os {
        "windows" => formatdoc! {r#"
            The Developer capability lets you edit files and run shell commands,
            and can be used to solve a wide range of problems.

            This capability is the default, first-choice tool for everyday file and system work: use `shell`
            to list, copy, move, delete, or find files and to run commands, and use `text_editor` to read
            (`view`), create/overwrite (`write`), and edit (`str_replace`, `insert`) files. Prefer these
            direct tools over routing a simple file or shell operation through a code-execution script or
            another capability or extension. Reach for those only when a task needs real computation, control flow, or a
            specialized capability.

            Use `analyze` for delegated codebase understanding when it is in the effective tool roster; retain its summary.

            operating system: {os}
            current directory: {cwd}
            {shell_fact}
            {container_info}
            "#
        },
        _ => formatdoc! {r#"
            The Developer capability lets you edit files and run shell commands,
            and can be used to solve a wide range of problems.

            This capability is the default, first-choice tool for everyday file and system work: use `shell`
            to list, copy, move, delete, or find files (`ls`, `cp`, `mv`, `rm`, `mkdir`, `rg`) and to run
            commands, and use `text_editor` to read (`view`), create/overwrite (`write`), and edit
            (`str_replace`, `insert`) files. Prefer these direct tools over routing a simple file or shell
            operation through a code-execution script or another capability or extension. Reach for those only when a task
            needs real computation, control flow, or a specialized capability. When you just need a file's
            contents, use `text_editor` view rather than `cat`/`head` in shell.

            Use `analyze` for delegated codebase understanding when it is in the effective tool roster; retain its summary.

            operating system: {os}
            current directory: {cwd}
            {shell_fact}
            {container_info}
            "#
        },
    }
}

/// The shell tool's instructions: what holds in every shell and that the shell
/// tool's own description does not say, then [`shell_guidance`] for the kind of
/// shell that runs. What a call returns, the foreground budget and background
/// jobs are described in the individual tools. The file tool guidance is in
/// [`base_instructions`].
fn shell_tool_instructions(kind: ShellKind) -> String {
    let common = indoc! {r#"
        Additional Shell Tool Instructions:
        **Important**: Each shell command runs in its own process. Things like directory changes or
        sourcing files do not persist between tool calls. So you may need to repeat them each time by
        stringing together commands.

        If fetching web content, consider adding Accept: text/markdown header
    "#};
    format!("{common}\n{}", shell_guidance(kind))
}

/// The Developer text that depends on the kind of shell that runs: how to find
/// files and code, how to run a virtual environment's programs, and, on
/// Windows, how to write paths. A pure function of the kind, so every kind can
/// be checked on any operating system. How to chain commands is the `shell:`
/// fact line's ([`ShellKind::fact_line`]), so no guidance names `&&`.
pub fn shell_guidance(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::Posix | ShellKind::OtherUnix => UNIX_SHELL_GUIDANCE,
        ShellKind::PowerShell7 | ShellKind::WindowsPowerShell51 => POWERSHELL_SHELL_GUIDANCE,
        ShellKind::Cmd => CMD_SHELL_GUIDANCE,
    }
}

const UNIX_SHELL_GUIDANCE: &str = indoc! {r#"
    **Important**: Use ripgrep - `rg` - exclusively when you need to locate a file or a code reference,
    other solutions may produce too large output because of hidden files! For example *do not* use `find` or `ls -r`
      - List files by name: `rg --files | rg <filename>`
      - List files that contain a regex: `rg '<regex>' -l`

    Run a virtual environment's programs by path, as in `venv/bin/python -m pip install numpy`.
"#};

/// Both PowerShell kinds read the same syntax here; only their chaining differs,
/// and that is the fact line's. A virtual environment is used by path rather
/// than through `Activate.ps1`, which the default execution policy of a Windows
/// client refuses to run.
const POWERSHELL_SHELL_GUIDANCE: &str = indoc! {r#"
    **Important**: To find files and code, prefer ripgrep (`rg`); it respects .gitignore and is fast:
      - A file by name: `rg --files | rg example.py`
      - Content inside files: `rg 'class Example'`
    Without ripgrep, use PowerShell (it may also list ignored or hidden files):
      - A file by name: `Get-ChildItem -Recurse -Filter example.py`
      - Content inside files: `Get-ChildItem -Recurse -Filter *.py | Select-String 'class Example'`

    Run a virtual environment's programs by path, as in `./venv/Scripts/python -m pip install numpy`.
    Use forward slashes in paths (e.g. `C:/Users/name`), so a sequence such as \n in a path is not read as a newline.
"#};

/// cmd quotes with `"` only, and its own commands read `/` as an option.
const CMD_SHELL_GUIDANCE: &str = indoc! {r#"
    **Important**: To find files and code, prefer ripgrep (`rg`); it respects .gitignore and is fast:
      - A file by name: `rg --files | rg example.py`
      - Content inside files: `rg "class Example"`
    Without ripgrep, use cmd (it may also list ignored or hidden files):
      - A file by name: `dir /s /b example.py`
      - Content inside files: `findstr /s /i "class Example" *.py`

    Run a virtual environment's programs by path, as in `venv\Scripts\python -m pip install numpy`.
    Write paths with backslashes (`C:\Users\name`): cmd's own commands, such as `dir`, read `/` as an option.
"#};

/// Parameters for the text_editor tool
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct TextEditorParams {
    /// Absolute path to file or directory, e.g. `/repo/file.py` or `/repo`.
    /// Accepts `file_path` as an alias: some models (e.g. Xiaomi MiMo) intermittently
    /// emit the key as `file_path`, which previously caused an opaque
    /// `-32602: missing field 'path'` deserialization failure and a wasted turn.
    #[serde(alias = "file_path")]
    pub path: String,

    /// The operation to perform. Allowed options are: `view`, `write`, `str_replace`, `insert`, `undo_edit`.
    pub command: String,

    /// Unified diff to apply. Supports editing multiple files simultaneously. Cannot create or delete files
    /// Example: "--- a/file\n+++ b/file\n@@ -1,3 +1,3 @@\n context\n-old\n+new\n context"
    /// Preferred edit method.
    pub diff: Option<String>,

    /// Optional array of two integers specifying the start and end line numbers to view.
    /// Line numbers are 1-indexed, and -1 for the end line means read to the end of the file.
    /// This parameter only applies when viewing files, not directories.
    pub view_range: Option<Vec<i64>>,

    /// The content to write to the file. Required for `write` command.
    pub file_text: Option<String>,

    /// The old string to replace.
    pub old_str: Option<String>,

    /// The new string to replace with. Required for `insert` command.
    pub new_str: Option<String>,

    /// The line number after which to insert text (0 for beginning). Required for `insert` command.
    pub insert_line: Option<i64>,
}

/// Parameters for the shell tool
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ShellParams {
    /// The command string to execute in the shell
    pub command: String,
    /// Optional directory to run this command in, overriding the session's
    /// working directory for this call only. An absolute path is recommended; a
    /// relative path resolves against the session working directory. Note that a
    /// `cd` inside `command` does not persist to later calls (each call runs in
    /// its own process) — use this field instead.
    #[serde(default)]
    pub working_directory: Option<String>,
    /// Run the command in the background instead of waiting for it to finish.
    /// Use this for long-lived commands (dev servers, builds, test suites,
    /// training runs) you need to keep running and observe. Returns a job_id
    /// and a log file that receives the job's output and, once it ends, a last
    /// line with its exit status. A job that ends within 2 seconds reports its
    /// exit status and output at once. Do NOT append `&` yourself for this — set
    /// background=true.
    #[serde(default)]
    pub background: Option<bool>,
    /// Foreground wall-clock limit in seconds. Defaults to the configured limit.
    #[serde(default)]
    #[schemars(range(min = 1, max = 270))]
    pub timeout_secs: Option<u64>,
    /// Optional short label for a background job, shown by shell_status.
    #[serde(default)]
    pub label: Option<String>,
}

/// Parameters for tools that act on a background job by id.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct JobIdParams {
    /// The job_id returned by `shell` when run with background=true.
    pub job_id: String,
}

/// The longest `shell_status` wait, re-exported so `biorouter` can test it
/// against its own per-call extension timeout.
pub const SHELL_STATUS_MAX_WAIT_SECS: u64 = super::background::MAX_WAIT_SECS;
/// The per-call timeout that wait was sized against.
pub const SHELL_STATUS_ASSUMED_CALL_TIMEOUT_SECS: u64 =
    super::background::EXTENSION_CALL_TIMEOUT_SECS;

/// A foreground command's output stays inline up to this many lines.
const SHELL_INLINE_MAX_LINES: usize = 100;
/// ...and up to this many characters (about 10k tokens, the agent's default
/// inline limit for any tool result).
const SHELL_INLINE_MAX_CHARS: usize = 40_000;
#[cfg(test)]
const SHELL_PREVIEW_MAX_CHARS: usize = 8_000;

/// How long a `background=true` call waits before answering, so a job that
/// fails at once reports its exit status and output instead of "Started"
/// (issue #538). A job still running at the end of it costs this much once.
const BACKGROUND_EARLY_EXIT_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a foreground call waits for its output pipes to close once the
/// shell itself has exited (issue #536).
///
/// The call used to wait for end of file on both pipes and only then for the
/// shell, so a process the shell left behind holding them (`cd x && nohup job
/// > log 2>&1 &` under bash, `nohup job &` under any shell) blocked the call
/// until the job ended or the foreground budget killed it with its group. The
/// shell's own output follows its exit within milliseconds; this is the same
/// grace the background supervisor gives its readers (`finish_output` in
/// `background.rs`).
const FOREGROUND_PIPE_GRACE: Duration = Duration::from_secs(2);

/// How long the pipes must have been empty since the shell exited before a
/// call that is still without end of file stops listening. The reader waits for
/// the client on every line, so on a busy machine it can be behind when
/// [`FOREGROUND_PIPE_GRACE`] ends, with the shell's own last output unread.
const FOREGROUND_PIPE_EMPTY: Duration = Duration::from_millis(250);

/// More than two pipes can hold (64 KiB each by default, 1 MiB at most on
/// Linux without privileges). Output past this came after the shell's own.
const FOREGROUND_PIPE_BACKLOG_MAX: usize = 2 * 1024 * 1024;

/// How long a foreground call's pipes are still read, and what is read thrown
/// away, after the call stopped listening while some process held them
/// (issue #536). Counted from the moment the shell's exit (or its kill) was
/// observed.
///
/// Closing the read ends at once would make that process's next write fail,
/// which by default kills it (SIGPIPE), so they are drained for a while. Not
/// for ever: a process that keeps writing would keep a task of a finished call
/// alive with it. After this the pipes are closed.
const FOREGROUND_QUIET_DRAIN: Duration = Duration::from_secs(30);

/// The most quiet drains one server keeps at once. A call that would be one
/// more closes its pipes at once and says so.
const FOREGROUND_QUIET_DRAINS_MAX: usize = 16;

/// What a foreground command has printed so far, shared by the task that reads
/// its pipes and `execute_shell_command`, which can stop listening before the
/// pipes close.
#[derive(Clone, Default)]
struct ForegroundCapture(Arc<std::sync::Mutex<CapturedOutput>>);

#[derive(Default)]
struct CapturedOutput {
    text: String,
    /// Set once the call stopped listening. Lines read after this are dropped.
    frozen: bool,
    /// How long the reader has found both pipes empty, up to `empty_since`.
    empty_for: Duration,
    /// Since when it has found them empty this time.
    empty_since: Option<tokio::time::Instant>,
}

impl ForegroundCapture {
    fn lock(&self) -> std::sync::MutexGuard<'_, CapturedOutput> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keep `line` unless the call has stopped listening. `false` when it has.
    fn append(&self, line: &str) -> bool {
        let mut captured = self.lock();
        if captured.frozen {
            return false;
        }
        captured.text.push_str(line);
        true
    }

    /// Note whether the reader found the pipes empty when it last looked.
    fn found_empty(&self, empty: bool) {
        let mut captured = self.lock();
        if empty {
            captured
                .empty_since
                .get_or_insert_with(tokio::time::Instant::now);
        } else if let Some(since) = captured.empty_since.take() {
            captured.empty_for += since.elapsed();
        }
    }

    /// How long the pipes have been empty in all, and how much was kept.
    fn progress(&self) -> (Duration, usize) {
        let captured = self.lock();
        let empty = captured
            .empty_since
            .map_or(Duration::ZERO, |since| since.elapsed());
        (captured.empty_for + empty, captured.text.len())
    }

    /// Stop keeping lines and take what was kept. Under the same lock as
    /// [`Self::append`], so no line lands after the take.
    fn freeze(&self) -> String {
        let mut captured = self.lock();
        captured.frozen = true;
        std::mem::take(&mut captured.text)
    }
}

/// Owns the quiet drains (see [`FOREGROUND_QUIET_DRAIN`]) of one developer
/// server's foreground calls, so none outlives the server, and bounds how many
/// run at once.
#[derive(Default)]
struct ForegroundDrains(std::sync::Mutex<Vec<tokio::task::JoinHandle<std::io::Result<()>>>>);

impl ForegroundDrains {
    /// Keep `reader` until it ends on its own. `false` when too many are
    /// already kept: `reader` is then aborted, which closes its pipes.
    fn adopt(&self, reader: tokio::task::JoinHandle<std::io::Result<()>>) -> bool {
        let mut drains = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        drains.retain(|drain| !drain.is_finished());
        if drains.len() >= FOREGROUND_QUIET_DRAINS_MAX {
            reader.abort();
            return false;
        }
        drains.push(reader);
        true
    }
}

impl Drop for ForegroundDrains {
    fn drop(&mut self) {
        let drains = self
            .0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for drain in drains.drain(..) {
            drain.abort();
        }
    }
}

/// The task reading one foreground command's pipes, from the spawn to the end
/// of its quiet drain (issue #536).
///
/// Every way out of `execute_shell_command`, including the future being
/// dropped, ends in [`Self::release`]: the reader then either has finished, or
/// is draining under an absolute deadline in the server's [`ForegroundDrains`],
/// or was aborted. No reader is left running with nobody to stop it.
struct ForegroundReader {
    capture: ForegroundCapture,
    /// Cancelled once nobody watches the live lines any more.
    streaming: CancellationToken,
    deadline: Option<tokio::sync::oneshot::Sender<tokio::time::Instant>>,
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    drains: Arc<ForegroundDrains>,
}

impl ForegroundReader {
    fn spawn(
        stdout: tokio::process::ChildStdout,
        stderr: tokio::process::ChildStderr,
        peer: rmcp::service::Peer<RoleServer>,
        progress_token: Option<ProgressToken>,
        drains: Arc<ForegroundDrains>,
    ) -> Self {
        let capture = ForegroundCapture::default();
        let streaming = CancellationToken::new();
        let (deadline, quiet_until) = tokio::sync::oneshot::channel();
        let read = read_foreground_output(
            stdout,
            stderr,
            peer,
            progress_token,
            capture.clone(),
            streaming.clone(),
        );
        let task = tokio::spawn(async move {
            tokio::select! {
                read = read => read,
                () = quiet_drain_deadline(quiet_until) => Ok(()),
            }
        });
        Self {
            capture,
            streaming,
            deadline: Some(deadline),
            task: Some(task),
            drains,
        }
    }

    fn stop_streaming(&self) {
        self.streaming.cancel();
    }

    /// Wait up to `grace` for end of file on both pipes. `None` when some
    /// process still held a pipe when the grace ran out.
    async fn wait_for_eof(&mut self, grace: Duration) -> Option<Result<(), ErrorData>> {
        let task = self.task.as_mut()?;
        let joined = tokio::time::timeout(grace, task).await.ok()?;
        self.task = None;
        Some(match joined {
            Ok(read) => {
                read.map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))
            }
            Err(e) => Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                e.to_string(),
                None,
            )),
        })
    }

    /// Wait for everything the shell itself printed, now that it is gone.
    /// `None` when some process still holds a pipe after that.
    ///
    /// Everything the shell printed was in the pipes when it exited, so it is
    /// all read once they have been found empty, or once more than they can
    /// hold has been read.
    async fn wait_for_printed(&mut self) -> Option<Result<(), ErrorData>> {
        let (empty_before, kept_before) = self.capture.progress();
        if let Some(read) = self.wait_for_eof(FOREGROUND_PIPE_GRACE).await {
            return Some(read);
        }
        // The result carries every line; stop waiting for the client to take
        // each of them first.
        self.stop_streaming();
        loop {
            let (empty, kept) = self.capture.progress();
            if empty.saturating_sub(empty_before) >= FOREGROUND_PIPE_EMPTY
                || kept.saturating_sub(kept_before) > FOREGROUND_PIPE_BACKLOG_MAX
            {
                return None;
            }
            if let Some(read) = self.wait_for_eof(Duration::from_millis(20)).await {
                return Some(read);
            }
        }
    }

    /// Stop streaming and keeping lines, and take what was kept. A command
    /// whose pipes reached end of file within the grace has streamed every
    /// line by then.
    fn freeze(&self) -> String {
        self.stop_streaming();
        self.capture.freeze()
    }

    /// Hand a reader that has not finished to the server's quiet drains, to
    /// stop at `deadline`. `false` only when it could not be kept and its pipes
    /// were closed instead.
    fn release(&mut self, deadline: tokio::time::Instant) -> bool {
        self.stop_streaming();
        let quiet_until = self.deadline.take();
        let Some(task) = self.task.take() else {
            return true;
        };
        if task.is_finished() {
            return true;
        }
        if let Some(quiet_until) = quiet_until {
            // Fails only when the task has just ended, which needs no deadline.
            let _ = quiet_until.send(deadline);
        }
        self.drains.adopt(task)
    }

    /// The output of a command whose shell exited at `exited`. If some
    /// process still holds a pipe after [`Self::wait_for_printed`], it ends with a
    /// note saying so, and the reader drains until `exited` plus
    /// [`FOREGROUND_QUIET_DRAIN`].
    async fn finish_after_exit(
        &mut self,
        exited: tokio::time::Instant,
    ) -> Result<String, ErrorData> {
        if let Some(read) = self.wait_for_printed().await {
            read?;
            return Ok(self.freeze());
        }
        let mut out = self.freeze();
        let draining = self.release(exited + FOREGROUND_QUIET_DRAIN);
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&foreground_pipe_note(draining));
        out.push('\n');
        Ok(out)
    }

    /// What a command printed before its group was killed at `killed`.
    ///
    /// The group is gone, so end of file normally follows at once, but a
    /// descendant that left the group can hold the pipe with no end of file,
    /// so the wait is bounded.
    async fn finish_after_kill(&mut self, killed: tokio::time::Instant) -> String {
        let _ = self.wait_for_printed().await;
        let printed = self.freeze();
        self.release(killed + FOREGROUND_QUIET_DRAIN);
        printed
    }

    /// Stop listening now, keeping nothing.
    fn abandon(&mut self) {
        self.freeze();
        self.release(tokio::time::Instant::now() + FOREGROUND_QUIET_DRAIN);
    }
}

impl Drop for ForegroundReader {
    fn drop(&mut self) {
        self.abandon();
    }
}

/// Resolves when a released reader's quiet drain is over. Pending while the
/// call still listens; resolves at once if the call vanished without saying.
async fn quiet_drain_deadline(quiet_until: tokio::sync::oneshot::Receiver<tokio::time::Instant>) {
    if let Ok(deadline) = quiet_until.await {
        tokio::time::sleep_until(deadline).await;
    }
}

/// Stream a foreground command's output in real time and keep it in `capture`.
///
/// Merges stdout and stderr and sends each line as a logging notification
/// until `streaming` is cancelled, and keeps each line until the capture is
/// frozen. After that it goes on reading to end of file, keeping nothing, so a
/// process that still holds a pipe is not stopped by a closed one; the task
/// around it bounds how long (see [`ForegroundReader::release`]).
///
/// Each notification carries the line as the command printed it — leading
/// whitespace intact, only the line terminator removed (see
/// [`streamed_shell_line`]) — and a `seq` that counts this command's
/// streamed lines from 0. The `seq` exists because rmcp hands every
/// incoming notification to its own tokio task on the client side, so
/// adjacent lines reach a client in nondeterministic order; a client that
/// wants the command's own order puts them back by `seq`. It is additive:
/// a client that ignores it sees exactly the shape it always did.
///
/// `progress_token` is the tool call's own, echoed on every line (see
/// [`with_progress_token`]) so the client routes the line to this call.
async fn read_foreground_output(
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    peer: rmcp::service::Peer<RoleServer>,
    progress_token: Option<ProgressToken>,
    capture: ForegroundCapture,
    streaming: CancellationToken,
) -> std::io::Result<()> {
    // Counts the lines this command streamed, so it is contiguous over
    // exactly the notifications a client can receive. Advanced for a
    // send that fails too: that only happens once the transport is
    // gone, when no later line reaches the client either.
    let mut seq: u64 = 0;

    // Merge stdout and stderr streams
    // ref https://blog.yoshuawuyts.com/futures-concurrency-3
    let stdout = SplitStream::new(BufReader::new(stdout).split(b'\n')).map(|v| ("stdout", v));
    let stderr = SplitStream::new(BufReader::new(stderr).split(b'\n')).map(|v| ("stderr", v));
    let mut merged = stdout.merge(stderr);

    while let Some((stream_type, line)) = std::future::poll_fn(|cx| {
        let next = std::pin::Pin::new(&mut merged).poll_next(cx);
        capture.found_empty(next.is_pending());
        next
    })
    .await
    {
        let mut line = line?;
        // Re-add newline as clients expect it
        line.push(b'\n');
        // Convert to UTF-8 to avoid corrupted output. A line ends at a
        // newline byte, which never occurs inside a multibyte character.
        let line_str = String::from_utf8_lossy(&line);

        if !capture.append(&line_str) || streaming.is_cancelled() {
            continue;
        }

        // Stream each line back to the client in real-time
        if let Some(output) = streamed_shell_line(&line_str) {
            let data =
                shell_output_notification_data(stream_type, output, seq, progress_token.as_ref());
            seq += 1;
            let notification = peer.notify_logging_message(LoggingMessageNotificationParam {
                level: LoggingLevel::Info,
                data,
                logger: Some("shell_tool".to_string()),
            });
            tokio::select! {
                biased;
                // The call has stopped listening: no line reaches the client
                // after its result.
                () = streaming.cancelled() => {}
                sent = notification => {
                    if let Err(e) = sent {
                        // Don't break execution if streaming fails, just log it
                        eprintln!("Failed to stream output line: {}", e);
                    }
                }
            }
        }
    }
    Ok(())
}

/// The line a foreground call adds when it returned while a process the shell
/// started still held its output pipe (issue #536). It does not name
/// `shell_status`: that leftover process is not a background job.
fn foreground_pipe_note(draining: bool) -> String {
    let closing = if draining {
        format!(
            "Anything it prints there is discarded, and the pipe is closed {}s after the shell \
             exited, which can stop a process that writes to it later.",
            FOREGROUND_QUIET_DRAIN.as_secs()
        )
    } else {
        "Too many earlier commands are still holding pipes, so this pipe was closed now, which \
         can stop that process if it writes to it again."
            .to_string()
    };
    format!(
        "[shell: the shell exited, but a process it started in the background still holds its \
         output pipe, so this call returned without waiting for that process, which keeps \
         running. {closing} Start long work with background=true, or send its output to a file \
         (`cmd > log 2>&1 &`) and read the file.]"
    )
}

/// The error a foreground command gets when its budget kills it (issue #537):
/// the actionable message, the tail of what the command printed before the
/// kill, and an explicit error envelope.
///
/// The envelope matters because without one the agent's error taxonomy
/// classified the kill from its text, found "timeout" inside the name of the
/// budget's environment variable and called it `retryable=true`, with advice
/// that one retry is reasonable. An identical retry is killed again.
fn foreground_timeout_error(
    command: &str,
    elapsed: Duration,
    limit: Duration,
    printed: &str,
) -> ErrorData {
    let message = foreground_timeout_message(command, elapsed, limit);
    let summary = message.lines().next().unwrap_or_default().to_string();
    ErrorData::new(
        ErrorCode::INTERNAL_ERROR,
        format!("{message}\n{}", printed_before_kill(printed)),
        Some(serde_json::json!({
            "error": {
                "kind": "timeout",
                "retryable": false,
                // Short on purpose: the taxonomy persists this message, and
                // the model reads the full one.
                "message": summary,
            }
        })),
    )
}

fn printed_before_kill(printed: &str) -> String {
    let printed = printed.trim_end_matches(['\n', '\r']);
    if printed.trim().is_empty() {
        return "It printed nothing before it was killed.".to_string();
    }
    if printed.lines().count()
        <= super::background::STATUS_HEAD_LINES + super::background::STATUS_TAIL_LINES
        && printed.chars().count()
            <= super::background::STATUS_HEAD_MAX_CHARS + super::background::STATUS_TAIL_MAX_CHARS
    {
        return format!("Output before the kill (all of it):\n{printed}");
    }
    format!(
        "Output before the kill (showing its first and last lines):\n{}",
        head_tail_preview(printed)
    )
}

fn effective_foreground_timeout(
    requested: Option<u64>,
    configured: Option<Duration>,
) -> Result<Option<Duration>, ErrorData> {
    match requested {
        Some(0) => Err(ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            "timeout_secs must be at least 1",
            None,
        )),
        Some(secs) => Ok(Some(Duration::from_secs(
            secs.min(SHELL_STATUS_MAX_WAIT_SECS),
        ))),
        None => Ok(configured),
    }
}

/// Parameters for the `shell_status` tool.
///
/// ⚠ Both fields optional and both plain scalars — no `oneOf`, no tagged
/// variant. `providers/formats/google.rs` strips a discriminated union to
/// nothing, so a merged tool that used one would reach Gemini with no usable
/// parameters at all.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ShellStatusParams {
    /// The job_id returned by `shell` when run with background=true. Omit it to
    /// list every background job instead — id, label, status, runtime, whether
    /// unread output is waiting, and the command. Listing never consumes
    /// output, so use it to rediscover a job_id you have lost.
    #[serde(default)]
    pub job_id: Option<String>,
    /// Only meaningful with job_id. Omit it for an instant, non-blocking check
    /// that returns the job's status and any output produced since the last
    /// look. Give it to BLOCK instead, returning the moment the job exits or
    /// when the seconds are up. Capped at 270 seconds, which keeps the call
    /// under the 300-second tool-call timeout; a larger value waits 270. If the
    /// job is still running when the time elapses the result says so; call
    /// again to keep watching. Waiting never kills the job, and one blocking
    /// wait is far cheaper than many quick checks.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

/// Parameters for the image_processor tool
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ImageProcessorParams {
    /// Absolute path to the image file to process
    pub path: String,
}

/// Template structure for prompt definitions
#[derive(Debug, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub template: String,
    pub arguments: Vec<PromptArgumentTemplate>,
}

/// Template structure for prompt arguments
#[derive(Debug, Serialize, Deserialize)]
pub struct PromptArgumentTemplate {
    pub name: String,
    pub description: Option<String>,
    pub required: Option<bool>,
}

// Embeds the prompts directory to the build
static PROMPTS_DIR: Dir = include_dir!("$CARGO_MANIFEST_DIR/src/developer/prompts");

/// Loads prompt files from the embedded PROMPTS_DIR and returns a HashMap of prompts.
/// Ensures that each prompt name is unique.
fn load_prompt_files() -> HashMap<String, Prompt> {
    let mut prompts = HashMap::new();

    for entry in PROMPTS_DIR.files() {
        // Only process JSON files
        if entry.path().extension().is_none_or(|ext| ext != "json") {
            continue;
        }

        let prompt_str = String::from_utf8_lossy(entry.contents()).into_owned();

        let template: PromptTemplate = match serde_json::from_str(&prompt_str) {
            Ok(t) => t,
            Err(e) => {
                eprintln!(
                    "Failed to parse prompt template in {}: {}",
                    entry.path().display(),
                    e
                );
                continue; // Skip invalid prompt file
            }
        };

        let arguments = template
            .arguments
            .into_iter()
            .map(|arg| PromptArgument {
                name: arg.name,
                description: arg.description,
                required: arg.required,
                title: None,
            })
            .collect::<Vec<PromptArgument>>();

        let prompt = Prompt::new(&template.id, Some(&template.template), Some(arguments));

        if prompts.contains_key(&prompt.name) {
            eprintln!("Duplicate prompt name '{}' found. Skipping.", prompt.name);
            continue; // Skip duplicate prompt name
        }

        prompts.insert(prompt.name.clone(), prompt);
    }

    prompts
}

/// Developer MCP Server using official RMCP SDK
#[derive(Clone)]
pub struct DeveloperServer {
    tool_router: ToolRouter<Self>,
    file_history: Arc<FileHistory>,
    secret_guard: SecretGuard,
    editor_model: Option<EditorModel>,
    prompts: HashMap<String, Prompt>,
    code_analyzer: CodeAnalyzer,
    #[cfg(test)]
    pub running_processes: Arc<RwLock<HashMap<String, CancellationToken>>>,
    #[cfg(not(test))]
    running_processes: Arc<RwLock<HashMap<String, CancellationToken>>>,
    /// Long-lived background jobs started by `shell` with background=true.
    background_jobs: Arc<super::background::BackgroundJobs>,
    bash_env_file: Option<PathBuf>,
    extend_path_with_shell: bool,
    /// The session's working directory, when known. Shell commands run here
    /// (unless a per-call `working_directory` overrides it). When `None`, the
    /// shell falls back to `BIOROUTER_WORKING_DIR` / the process cwd. Set at
    /// construction from the session so the tool follows the GUI folder picker.
    working_dir: Option<PathBuf>,
    /// The directory `working_dir` denoted when it was bound, with symlinks
    /// resolved — the jail's identity, as opposed to its name (#68). `None`
    /// when no working directory is bound, or when it could not be resolved at
    /// bind time (it did not exist yet), in which case there is nothing to
    /// compare against and the path alone remains the boundary.
    canonical_working_dir: Option<PathBuf>,
    workspace_filesystem: Option<Arc<BoundedFs>>,
    skill_filesystem: Option<Arc<BoundedFs>>,
    skill_anchor: Option<(Arc<BoundedFs>, PathBuf)>,
    #[cfg(test)]
    skill_read_root: Option<PathBuf>,
    /// Wall-clock budget for a **foreground** shell command (issue #72), read
    /// once from `BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS` at construction so
    /// the value cannot change under a running command. `None` disables the
    /// watchdog. Distinct from the generic per-extension MCP timeout — see
    /// `shell::FOREGROUND_TIMEOUT_DEFAULT`.
    foreground_timeout: Option<Duration>,
    /// Pipe readers of foreground calls that returned while a process the
    /// shell left behind still held their output (issue #536).
    foreground_drains: Arc<ForegroundDrains>,
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for DeveloperServer {
    /// The default steps, with [`Self::get_info`] off the async thread: it runs `git`, and every
    /// chat in the process shares the async threads.
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ServerInfo, ErrorData> {
        if context.peer.peer_info().is_none() {
            context.peer.set_peer_info(request);
        }
        let server = self.clone();
        tokio::task::spawn_blocking(move || server.get_info())
            .await
            .map_err(|error| ErrorData::internal_error(error.to_string(), None))
    }

    /// Blocks while `git` runs, for [`GIT_CONTEXT_LIMIT`] at most.
    #[allow(clippy::too_many_lines)]
    fn get_info(&self) -> ServerInfo {
        // Get base instructions and working directory. Report the base the tools
        // actually resolve against, so the instructions can never name a
        // directory the jail disagrees with. It is legitimately unavailable when
        // the working directory has been deleted, and `get_info` runs during
        // `initialize` — saying so beats taking the process down with an
        // `expect` (#64).
        let cwd = self.effective_cwd().ok();
        let cwd_display = cwd.as_ref().map_or_else(
            || "unavailable (the working directory no longer exists)".to_string(),
            |dir| dir.to_string_lossy().into_owned(),
        );
        let os = std::env::consts::OS;
        let in_container = Self::is_definitely_container();

        let base_instructions =
            base_instructions(os, &cwd_display, &shell_fact_line(), in_container);

        // Check if editor model exists and augment with custom llm editor tool description
        let editor_description = if let Some(ref editor) = self.editor_model {
            formatdoc! {r#"

                Additional Text Editor Tool Instructions:

                Perform text editing operations on files.
                The `command` parameter specifies the operation to perform. Allowed options are:
                - `view`: View the content of a file.
                - `write`: Create or overwrite a file with the given content
                - `str_replace`: Replace text in one or more files.
                - `insert`: Insert text at a specific line location in the file.
                - `undo_edit`: Undo the last edit made to a file.

                To use the write command, you must specify `file_text` which will become the new content of the file. Be careful with
                existing files! This is a full overwrite, so you must include everything - not just sections you are modifying.

                To use the insert command, you must specify both `insert_line` (the line number after which to insert, 0 for beginning, -1 for end)
                and `new_str` (the text to insert).

                To use the str_replace command to edit multiple files, use the `diff` parameter with a unified diff.
                To use the str_replace command to edit one file, you must specify both `old_str` and `new_str` - the `old_str` needs to exactly match one
                unique section of the original file, including any whitespace. Make sure to include enough context that the match is not
                ambiguous. The entire original string will be replaced with `new_str`

                When possible, batch file edits together by using a multi-file unified `diff` within a single str_replace tool call.

                {}

            "#, editor.get_str_replace_description()}
        } else {
            formatdoc! {r#"

                Additional Text Editor Tool Instructions:

                Perform text editing operations on files.

                The `command` parameter specifies the operation to perform. Allowed options are:
                - `view`: View the content of a file.
                - `write`: Create or overwrite a file with the given content
                - `str_replace`: Replace text in one or more files.
                - `insert`: Insert text at a specific line location in the file.
                - `undo_edit`: Undo the last edit made to a file.

                To use the write command, you must specify `file_text` which will become the new content of the file. Be careful with
                existing files! This is a full overwrite, so you must include everything - not just sections you are modifying.

                To use the str_replace command to edit multiple files, use the `diff` parameter with a unified diff.
                To use the str_replace command to edit one file, you must specify both `old_str` and `new_str` - the `old_str` needs to exactly match one
                unique section of the original file, including any whitespace. Make sure to include enough context that the match is not
                ambiguous. The entire original string will be replaced with `new_str`

                When possible, batch file edits together by using a multi-file unified `diff` within a single str_replace tool call.

                To use the insert command, you must specify both `insert_line` (the line number after which to insert, 0 for beginning, -1 for end)
                and `new_str` (the text to insert).


            "#}
        };

        let shell_tool_desc = shell_tool_instructions(shell_kind());

        let git_desc = cwd
            .as_deref()
            .map(|cwd| git_context_block(cwd, GIT_CONTEXT_LIMIT))
            .unwrap_or_default();

        let instructions =
            format!("{base_instructions}{git_desc}{editor_description}\n{shell_tool_desc}");

        ServerInfo {
            server_info: Implementation {
                name: "biorouter-developer".to_string(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
                title: None,
                icons: None,
                website_url: None,
            },
            capabilities: ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
            instructions: Some(instructions),
            ..Default::default()
        }
    }

    // TODO: use the rmcp prompt macros instead when SDK is updated
    // Current rmcp version 0.6.0 doesn't support prompt macros yet.
    // When upgrading to a newer version that supports it, replace this manual
    // implementation with the macro-based approach for better maintainability.
    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, ErrorData>> + Send + '_ {
        let prompts: Vec<Prompt> = self.prompts.values().cloned().collect();
        std::future::ready(Ok(ListPromptsResult {
            prompts,
            next_cursor: None,
            meta: None,
        }))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetPromptResult, ErrorData>> + Send + '_ {
        let prompt_name = request.name;
        let arguments = request.arguments.unwrap_or_default();

        match self.prompts.get(&prompt_name) {
            Some(prompt) => {
                // Get the template from the prompt description
                let template = prompt.description.clone().unwrap_or_default();

                // Validate template length
                if template.len() > 10000 {
                    return std::future::ready(Err(ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        "Prompt template exceeds maximum allowed length".to_string(),
                        None,
                    )));
                }

                // Validate arguments for security (same checks as router)
                for (key, value) in &arguments {
                    // Check for empty or overly long keys/values
                    if key.is_empty() || key.len() > 1000 {
                        return std::future::ready(Err(ErrorData::new(
                            ErrorCode::INVALID_PARAMS,
                            "Argument keys must be between 1-1000 characters".to_string(),
                            None,
                        )));
                    }

                    // Validate key with allowlist: only alphanumeric, underscore, dash, dot
                    if !key
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')
                    {
                        return std::future::ready(Err(ErrorData::new(
                            ErrorCode::INVALID_PARAMS,
                            format!(
                                "Invalid parameter key '{}': only alphanumeric, underscore, dash, and dot characters are allowed",
                                key
                            ),
                            None,
                        )));
                    }

                    let value_str = value.as_str().unwrap_or_default();
                    // Reject values longer than 1MB
                    if value_str.len() > 1_048_576 {
                        return std::future::ready(Err(ErrorData::new(
                            ErrorCode::INVALID_PARAMS,
                            "Argument values must not exceed 1MB".to_string(),
                            None,
                        )));
                    }
                }

                // Validate required arguments
                if let Some(args) = &prompt.arguments {
                    for arg in args {
                        if arg.required.unwrap_or(false)
                            && (!arguments.contains_key(&arg.name)
                                || arguments
                                    .get(&arg.name)
                                    .and_then(|v| v.as_str())
                                    .is_none_or(str::is_empty))
                        {
                            return std::future::ready(Err(ErrorData::new(
                                ErrorCode::INVALID_PARAMS,
                                format!("Missing required argument: '{}'", arg.name),
                                None,
                            )));
                        }
                    }
                }

                // Create a mutable copy of the template to fill in arguments
                let mut template_filled = template.clone();

                // Replace each argument placeholder with its value from the arguments object
                for (key, value) in &arguments {
                    let placeholder = format!("{{{}}}", key);
                    template_filled =
                        template_filled.replace(&placeholder, value.as_str().unwrap_or_default());
                }

                // Create prompt messages with the filled template
                let messages = vec![PromptMessage::new_text(
                    PromptMessageRole::User,
                    template_filled.clone(),
                )];

                let result = GetPromptResult {
                    description: Some(template_filled),
                    messages,
                };
                std::future::ready(Ok(result))
            }
            None => std::future::ready(Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Prompt '{}' not found", prompt_name),
                None,
            ))),
        }
    }

    /// Called when the client cancels a specific request.
    /// This method cancels the running process associated with the given request_id.
    #[allow(clippy::manual_async_fn)]
    fn on_cancelled(
        &self,
        notification: CancelledNotificationParam,
        _context: NotificationContext<RoleServer>,
    ) -> impl Future<Output = ()> + Send + '_ {
        async move {
            let request_id = notification.request_id.to_string();
            let processes = self.running_processes.read().await;

            if let Some(token) = processes.get(&request_id) {
                token.cancel();
                tracing::debug!("Found process for request {}, cancelling token", request_id);
            } else {
                tracing::warn!("No process found for request ID: {}", request_id);
            }
        }
    }
}

impl Default for DeveloperServer {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router(router = tool_router)]
impl DeveloperServer {
    pub fn new() -> Self {
        // Build the shared secret/ignore guard (BR-23) rooted where the file
        // tools will actually work (#68).
        //
        // `with_working_dir` re-roots it for the in-process builtin, but the
        // out-of-process server — `biorouter mcp developer` and `biorouterd mcp
        // developer` — never calls it: that child is told its base through
        // `BIOROUTER_WORKING_DIR`. Rooting the guard at the process cwd there
        // left the guard and the jail pointing at two different directories,
        // and the ignore file of the directory the tools were working in was
        // never read (measured, not inferred). Both now consult the one
        // resolution routine, so they cannot disagree.
        let base = Self::sanctioned_base_of(None)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let secret_guard = SecretGuard::for_dir(&base);

        // Initialize editor model for AI-powered code editing
        let editor_model = create_editor_model();

        // Pin the shell sandbox's `config.yaml` settings before any tool can write that
        // file, so a later write can tighten the sandbox but not loosen it.
        super::shell::sandbox_in_force();

        Self {
            tool_router: Self::tool_router(),
            file_history: Arc::new(FileHistory::in_memory()),
            secret_guard,
            editor_model,
            prompts: load_prompt_files(),
            code_analyzer: CodeAnalyzer::new(),
            running_processes: Arc::new(RwLock::new(HashMap::new())),
            background_jobs: Arc::new(super::background::BackgroundJobs::new()),
            extend_path_with_shell: false,
            bash_env_file: None,
            working_dir: None,
            canonical_working_dir: None,
            workspace_filesystem: capture_workspace_filesystem(&base),
            skill_filesystem: BoundedFs::open(crate::paths::in_config_dir("skills"))
                .ok()
                .map(Arc::new),
            #[cfg(test)]
            skill_read_root: Self::bind_skill_read_root(&crate::paths::in_config_dir("skills")),
            skill_anchor: Self::bind_skill_anchor(&crate::paths::in_config_dir("skills")),
            foreground_timeout: super::shell::foreground_timeout_from_settings(),
            foreground_drains: Arc::default(),
        }
    }

    pub fn extend_path_with_shell(mut self, value: bool) -> Self {
        self.extend_path_with_shell = value;
        self
    }

    /// Override the foreground shell budget (issue #72). Exists so tests can pin
    /// a short budget without mutating the process environment — this workspace
    /// has a known env-var test race, and the value is read once at construction
    /// precisely so it cannot change under a running command.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_foreground_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.foreground_timeout = timeout;
        self
    }

    /// Set the session working directory that shell commands run in. When unset,
    /// the shell falls back to `BIOROUTER_WORKING_DIR` / the process cwd.
    ///
    /// Once the working directory is known, the `undo_edit` history is persisted
    /// to disk keyed by that directory (BR-44), so undo survives a developer
    /// server restart. Any prior history for this directory is reloaded here.
    ///
    /// The `SecretGuard` is re-rooted here too (#68). `new()` has to root it at
    /// the process cwd because that is all it knows, but every real caller
    /// constructs and *then* binds a working directory — so leaving the guard
    /// where `new()` put it meant the deny set was read relative to a directory
    /// this server was never bound to, and the project's own `.biorouterignore`
    /// was never read at all (measured, not inferred). The guard is a security
    /// root, so it tracks the same base [`Self::effective_cwd`] jails to rather
    /// than whichever directory the process happened to start in.
    ///
    /// This is defence in depth, not the only enforcement: the extension
    /// manager's dispatch boundary already builds a guard rooted at the resolved
    /// session directory for every tool call. It should not be the only one that
    /// gets the root right.
    ///
    /// The canonical directory is pinned here too (#68). A jail base is a
    /// directory, not a string: `Path::is_dir` follows symlinks, so replacing
    /// the bound path with a link to somewhere wider answers every existence
    /// check while silently moving the boundary. Recording what the path
    /// resolved to when it was sanctioned lets [`Self::effective_cwd`] notice
    /// that it no longer denotes the same directory.
    pub fn with_working_dir(mut self, dir: PathBuf) -> Self {
        self.workspace_filesystem = BoundedFs::open(&dir).ok().map(Arc::new);
        self.file_history = Arc::new(match self.workspace_filesystem.as_ref() {
            Some(filesystem) => FileHistory::persistent_for_filesystem(&dir, filesystem),
            None => FileHistory::in_memory(),
        });
        self.secret_guard = SecretGuard::for_dir(&dir);
        self.canonical_working_dir = std::fs::canonicalize(&dir).ok();
        self.working_dir = Some(dir);
        self
    }

    /// Resolve the directory a shell command should run in: an explicit per-call
    /// `working_directory` wins (resolved against the session dir if relative),
    /// then the session working directory, then `BIOROUTER_WORKING_DIR`. `None`
    /// means inherit the process cwd (the pre-existing behavior).
    fn resolve_shell_cwd(&self, override_dir: Option<&str>) -> Option<PathBuf> {
        if let Some(s) = override_dir.map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(s);
            return Some(if p.is_absolute() {
                p
            } else if let Some(base) = &self.working_dir {
                base.join(p)
            } else {
                p
            });
        }
        self.working_dir.clone().or_else(|| {
            std::env::var("BIOROUTER_WORKING_DIR")
                .ok()
                .map(PathBuf::from)
        })
    }

    /// The session working directory to run in, honoring existence: the session
    /// dir if it still exists, else `BIOROUTER_WORKING_DIR` if it exists, else
    /// `None` (inherit the process cwd). A candidate that has vanished (deleted
    /// after selection, or a stale session row) is logged and skipped instead of
    /// jamming every shell command with an opaque spawn error.
    ///
    /// **This is the shell's helper alone** (#68). It once backed the
    /// `text_editor` jail too, on the reasoning that both should agree on where
    /// "here" is — but the two questions have different risk profiles. This one
    /// answers *where a command runs*, which grants no file access, so walking
    /// down to the next candidate costs nothing. The jail base answers *what the
    /// file tools may touch*; substituting a candidate there moves a security
    /// boundary, and when the session dir sat inside `BIOROUTER_WORKING_DIR` it
    /// moved it outward. The jail resolves its own base in
    /// [`Self::effective_cwd`] and refuses rather than falling through. Do not
    /// re-point it here.
    fn session_cwd_or_fallback(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.working_dir {
            if dir.is_dir() {
                return Some(dir.clone());
            }
            tracing::warn!(
                dir = %dir.display(),
                "session working directory no longer exists; falling back to BIOROUTER_WORKING_DIR / process cwd"
            );
        }
        if let Some(dir) = std::env::var("BIOROUTER_WORKING_DIR")
            .ok()
            .map(PathBuf::from)
        {
            if dir.is_dir() {
                return Some(dir);
            }
            tracing::warn!(
                dir = %dir.display(),
                "BIOROUTER_WORKING_DIR does not exist; falling back to process cwd"
            );
        }
        None
    }

    /// Existence-checked variant of [`resolve_shell_cwd`], keeping the same
    /// resolution order but validating the target:
    /// - a per-call `working_directory` override that does not exist or is not a
    ///   directory is a hard error naming the path (the caller explicitly asked
    ///   for it, so never run somewhere else silently);
    /// - a missing session dir / `BIOROUTER_WORKING_DIR` is not fatal — it warns
    ///   and falls back to the next candidate so the shell keeps working.
    fn resolve_shell_cwd_checked(
        &self,
        override_dir: Option<&str>,
    ) -> Result<Option<PathBuf>, ErrorData> {
        if override_dir.map(str::trim).is_some_and(|s| !s.is_empty()) {
            // Same absolute/relative-to-session resolution as the pure helper.
            let resolved = self
                .resolve_shell_cwd(override_dir)
                .expect("a non-empty override always resolves to Some");
            if !resolved.is_dir() {
                return Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!(
                        "working_directory `{}` does not exist or is not a directory",
                        resolved.display()
                    ),
                    None,
                ));
            }
            return Ok(Some(resolved));
        }
        Ok(self.session_cwd_or_fallback())
    }

    pub fn bash_env_file(mut self, value: Option<PathBuf>) -> Self {
        self.bash_env_file = value;
        self
    }

    /// Snapshot the pre-command content of files a shell command redirects to
    /// (`>`/`>>`), so `undo_edit <path>` restores the state before the write
    /// (BR-44). Best-effort and side-effect free on the command: an unresolved,
    /// out-of-tree, ignored, or `..`-containing target is simply skipped.
    fn snapshot_shell_redirect_targets(&self, command: &str, working_dir: Option<&Path>) {
        let targets = undo_history::redirect_targets(command);
        if targets.is_empty() {
            return;
        }
        // Resolve the base directory without the panicking `effective_cwd`: if
        // the process has no valid cwd there is nothing safe to snapshot.
        let base = match working_dir {
            Some(w) => w.to_path_buf(),
            None => match std::env::current_dir() {
                Ok(d) => d,
                Err(_) => return,
            },
        };
        for raw in targets {
            if raw.contains("..") {
                continue;
            }
            let expanded = expand_path(&raw);
            let Some(resolved) = redirect_target_within_base(&base, &expanded) else {
                continue;
            };
            // Don't copy ignored files (.env, secrets, ...) into the history.
            if self.is_ignored(&resolved) {
                continue;
            }
            if let Ok(access) = self.editor_access(rmcp::model::Meta::default()) {
                if let Ok(path) = access.bind(&resolved, AccessMode::Read) {
                    let _ = self.file_history.snapshot_bounded(&path.bound);
                }
            }
        }
    }

    /// Perform text editing operations on files.
    ///
    /// The `command` parameter specifies the operation to perform. Allowed options are:
    /// - `view`: View the content of a file.
    /// - `write`: Create or overwrite a file with the given content
    /// - `str_replace`: Replace old_str with new_str in the file.
    /// - `insert`: Insert text at a specific line location in the file.
    /// - `undo_edit`: Undo the last edit made to a file.
    #[tool(
        name = "text_editor",
        description = "Perform text editing operations in the workspace, or ask for explicit folder approval to work on external files in place. View also supports Biorouter's installed skills. Commands: view (show file content), write (create/overwrite file), str_replace (edit file), insert (insert at line), undo_edit (undo last change)."
    )]
    pub async fn text_editor_with_context(
        &self,
        params: Parameters<TextEditorParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.text_editor_authorized(params, context.meta).await
    }

    pub(crate) async fn text_editor_authorized(
        &self,
        params: Parameters<TextEditorParams>,
        meta: rmcp::model::Meta,
    ) -> Result<CallToolResult, ErrorData> {
        let params = params.0;
        let access = self.editor_access(meta)?;
        let requested =
            absolute_file_path(&params.path, access.workspace.root()).map_err(file_error)?;
        let is_diff = params.command == "str_replace" && params.diff.is_some();
        let path = access.bind(
            &requested,
            if params.command == "view" || is_diff {
                AccessMode::Read
            } else {
                AccessMode::Write
            },
        )?;

        let is_mutation = params.command != "view";
        let diagnostics_requested = access
            .meta
            .0
            .get("biorouter-post-edit-diagnostics")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let diagnostic_targets = if !diagnostics_requested {
            Vec::new()
        } else if is_diff {
            super::text_editor::diff_target_paths_bounded(&path, params.diff.as_deref().unwrap())?
        } else {
            vec![path.to_path_buf()]
        };
        let mut result = CallToolResult::success(self.execute_editor_command(&path, params).await?);
        if is_mutation && diagnostics_requested {
            let mut diagnostics = Vec::new();
            for target in diagnostic_targets {
                let Ok(file) = access.bind(&target, AccessMode::Read) else {
                    continue;
                };
                let Ok(content) = file
                    .bound
                    .read_to_string_limited(super::analyze::diagnostics::MAX_DIAGNOSE_BYTES as u64)
                else {
                    continue;
                };
                let lines: Vec<_> = self
                    .code_analyzer
                    .diagnose_source(&target, &content)
                    .iter()
                    .map(|diagnostic| diagnostic.render())
                    .collect();
                if !lines.is_empty() {
                    diagnostics.push(serde_json::json!({"path":target, "lines":lines}));
                }
            }
            result.meta.get_or_insert_with(Default::default).0.insert(
                "biorouter-bounded-edit-diagnostics".into(),
                serde_json::Value::Array(diagnostics),
            );
        }
        if is_mutation {
            if let Some(notice) = self.file_history.take_persistence_notice() {
                result.content.push(Content::text(notice));
            }
        }
        Ok(result)
    }

    async fn execute_editor_command(
        &self,
        path: &EditorPath,
        params: TextEditorParams,
    ) -> Result<Vec<Content>, ErrorData> {
        match params.command.as_str() {
            "view" => {
                let view_range = params.view_range.as_ref().and_then(|range| {
                    if range.len() == 2 {
                        Some((range[0] as usize, range[1]))
                    } else {
                        None
                    }
                });
                text_editor_view(path, view_range).await
            }
            "write" => {
                let file_text = params.file_text.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'file_text' parameter for write command".to_string(),
                        None,
                    )
                })?;
                // Whole-file overwrites retain their previous contents for undo too.
                let previous = match path.read_to_string() {
                    Ok(content) => content,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(error) => return Err(file_error(error)),
                };
                let content = text_editor_write(path, &file_text).await?;
                self.file_history
                    .record(&path.bound.try_history_key().map_err(file_error)?, previous);
                Ok(content)
            }
            "str_replace" => self.replace_editor_command(path, &params).await,
            "insert" => {
                let insert_line = params.insert_line.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'insert_line' parameter for insert command".to_string(),
                        None,
                    )
                })? as usize;
                let new_str = params.new_str.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'new_str' parameter for insert command".to_string(),
                        None,
                    )
                })?;
                text_editor_insert(path, insert_line as i64, &new_str, &self.file_history).await
            }
            "undo_edit" => text_editor_undo(path, &self.file_history).await,
            _ => Err(ErrorData::new(
                ErrorCode::INVALID_PARAMS,
                format!("Unknown command '{}'", params.command),
                None,
            )),
        }
    }

    async fn replace_editor_command(
        &self,
        path: &EditorPath,
        params: &TextEditorParams,
    ) -> Result<Vec<Content>, ErrorData> {
        if let Some(diff) = params.diff.as_deref() {
            return text_editor_replace(
                path,
                "",
                "",
                Some(diff),
                &self.editor_model,
                &self.file_history,
            )
            .await;
        }
        let old_str = params.old_str.as_deref().ok_or_else(|| {
            ErrorData::new(
                ErrorCode::INVALID_PARAMS,
                "Missing 'old_str' parameter for str_replace command".to_string(),
                None,
            )
        })?;
        let new_str = params.new_str.as_deref().ok_or_else(|| {
            ErrorData::new(
                ErrorCode::INVALID_PARAMS,
                "Missing 'new_str' parameter for str_replace command".to_string(),
                None,
            )
        })?;
        text_editor_replace(
            path,
            old_str,
            new_str,
            None,
            &self.editor_model,
            &self.file_history,
        )
        .await
    }

    fn editor_access(&self, meta: rmcp::model::Meta) -> Result<EditorAccess, ErrorData> {
        let workspace = self.workspace_filesystem.clone().ok_or_else(|| {
            file_error(
                "The session workspace could not be opened; choose an existing folder and retry",
            )
        })?;
        Ok(EditorAccess {
            workspace,
            skills: self.skill_filesystem.clone().or_else(|| {
                let (anchor, relative) = self.skill_anchor.as_ref()?;
                let path = anchor.bind(relative, AccessMode::Read).ok()?;
                if path.relative_path() != relative {
                    return None;
                }
                path.open_dir().ok().map(Arc::new)
            }),
            guard: self.secret_guard.clone(),
            meta,
        })
    }

    /// Direct library calls retain workspace-only authority; broker grants
    /// enter exclusively through the MCP request metadata handler.
    pub async fn text_editor(
        &self,
        params: Parameters<TextEditorParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.text_editor_authorized(params, rmcp::model::Meta::default())
            .await
    }

    /// Execute a command in the shell.
    ///
    /// This will return the output and error concatenated into a single string, as
    /// you would see from running on the command line. There will also be an indication
    /// of if the command succeeded or failed.
    ///
    /// Avoid commands that produce a large amount of output, and consider piping those outputs to files.
    /// For long-lived commands (dev servers, builds, test suites), set `background=true` instead of
    /// appending `&`; this returns a job_id and a log file, and the reply says how to read it.
    #[tool(
        name = "shell",
        description = "Execute a command in the shell.This will return the output and error concatenated into a single string, as you would see from running on the command line. There will also be an indication of if the command succeeded or failed. Avoid commands that produce a large amount of output, and consider piping those outputs to files. For a long-lived command (dev server, build, test suite, training run) that you need to keep running and observe, set background=true instead of appending `&`: it returns a job_id and the path of a log file that receives the job's output and ends with its exit status. A foreground command has a wall-clock budget (240s by default, or set timeout_secs from 1 to 270): if it exceeds it, its whole process group is killed and the call fails, so anything that may run longer belongs in background=true. Keep each foreground command, any sleep included, under about 200s at the default budget; one that starts with a sleep as long as the budget is refused without running."
    )]
    pub async fn shell(
        &self,
        params: Parameters<ShellParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let params = params.0;
        let command = &params.command;
        // Read before `context` is taken apart below.
        let session_id = dispatching_session_id(&context);
        // Echoed on every live line so the client can deliver it to this call
        // alone (see `with_progress_token`).
        let progress_token = context.meta.get_progress_token();
        let tool_door = context
            .meta
            .0
            .get(TOOL_DOOR_META_KEY)
            .and_then(serde_json::Value::as_str);
        let full_output = context
            .meta
            .0
            .get(FULL_OUTPUT_META_KEY)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let peer = context.peer;
        let request_id = context.id;
        // rmcp's own request-scoped token. It is a descendant of the serve
        // loop's, so it trips both when the peer sends `notifications/cancelled`
        // (redundantly with `on_cancelled` below) and — the case that matters —
        // when the connection itself goes away and the running service's drop
        // guard fires. Session eviction does exactly that, racing the
        // cancellation notification it sent a moment earlier (issue #72).
        let request_ct = context.ct;

        // Resolve the directory this command runs in: a per-call override, else
        // the session working directory, else the process cwd. A missing
        // override errors here; a vanished session/env dir warns and falls back
        // so the shell keeps working. Applies to both foreground and background.
        let working_dir = self.resolve_shell_cwd_checked(params.working_directory.as_deref())?;

        // Validate the shell command against the directory it will really run
        // in, so a relative path is judged where it resolves (H1).
        self.validate_shell_command(command, working_dir.as_deref())?;

        let budget = effective_foreground_timeout(params.timeout_secs, self.foreground_timeout)?;

        // Issue #537: a foreground command that opens with a sleep as long as
        // the budget would only spend the budget to be killed inside it.
        if !params.background.unwrap_or(false) {
            if let (Some(limit), Some(secs)) = (budget, super::shell::leading_sleep_secs(command)) {
                if secs >= limit.as_secs_f64() {
                    return Err(ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        super::shell::sleep_over_budget_message(secs, limit),
                        None,
                    ));
                }
            }
        }

        // Snapshot the pre-command content of any file this command redirects
        // to (`>`/`>>`), so `undo_edit` can revert shell-driven writes, not just
        // text_editor edits (BR-44).
        self.snapshot_shell_redirect_targets(command, working_dir.as_deref());

        // Background mode: start the command in its own process group, register
        // it, and return a job_id without waiting for it to finish. A job that
        // ends inside a short window reports how it ended instead (issue #538).
        if params.background.unwrap_or(false) {
            let id = self
                .background_jobs
                .spawn(command, params.label.clone(), working_dir, session_id)
                .await
                .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e, None))?;
            // A cancelled call stops waiting; the job itself keeps running.
            let report = tokio::select! {
                report = self.background_jobs.start_report(&id, BACKGROUND_EARLY_EXIT_WINDOW) => report,
                _ = request_ct.cancelled() => {
                    self.background_jobs.start_report(&id, std::time::Duration::ZERO).await
                }
            }
            .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e, None))?;
            let (text, failure) = report.reply(&id, BACKGROUND_EARLY_EXIT_WINDOW);
            let mut result = CallToolResult::success(vec![Content::text(text)]);
            result.is_error = Some(failure.is_some());
            if let Some(line) = failure {
                result.structured_content = Some(serde_json::json!({
                    "error": { "kind": "tool_failure", "message": line }
                }));
            }
            if let Some(start) = report.running_result(&id) {
                result.structured_content = Some(start);
                result.meta = Some(rmcp::model::Meta(serde_json::Map::from_iter([(
                    "io.biorouter/job".into(),
                    serde_json::json!({
                        "version": 1,
                        "id": id,
                        "check": {"tool": "shell_status", "arguments": {"job_id": id}},
                    }),
                )])));
            }
            return Ok(result);
        }

        let cancellation_token = CancellationToken::new();
        // Track the process using the request ID
        {
            let mut processes = self.running_processes.write().await;
            let request_id_str = request_id.to_string();
            processes.insert(request_id_str.clone(), cancellation_token.clone());
        }

        // Execute the command and capture output. Either token ending the run
        // means the same thing — nobody is waiting for this command any more —
        // so they are folded into one for the run itself.
        let run_ct = cancellation_token.child_token();
        let mirror_ct = run_ct.clone();
        let _mirror = super::shell::AbortOnDrop::new(tokio::spawn(async move {
            request_ct.cancelled().await;
            mirror_ct.cancel();
        }));
        let output_result = self
            .execute_shell_command(
                command,
                working_dir,
                session_id,
                &peer,
                progress_token,
                run_ct,
                budget,
                tool_door,
            )
            .await;

        // Clean up the process from tracking
        {
            let mut processes = self.running_processes.write().await;
            let request_id_str = request_id.to_string();
            let was_present = processes.remove(&request_id_str).is_some();
            if !was_present {
                tracing::warn!(
                    "Process for request_id {} was not in tracking map when trying to remove",
                    request_id
                );
            }
        }

        let (output_str, exit_code) = output_result?;

        // Validate output size
        self.validate_shell_output_size(command, &output_str)?;

        // Process and format the output
        let (final_output, user_output) = self.process_shell_output(&output_str, full_output)?;

        // PAR-02: honour the documented contract — say whether the command
        // succeeded. A non-zero exit is appended as an explicit status line (so
        // the model can see it even when the command wrote nothing at all) and
        // flips `is_error`, which is what the chat UI reads to render a failed
        // call as an error card instead of a green success (dfa6dc32).
        //
        // Only a genuinely non-zero exit is an error. Exit 0 stays clean, and a
        // signal-terminated process (`code() == None`) is reported as a failure
        // too, since it certainly did not succeed.
        let failed = exit_code != Some(0);
        let status_line = match exit_code {
            Some(0) => None,
            Some(code) => Some(format!("[shell: command exited with status {code}]")),
            None => Some("[shell: command terminated by a signal]".to_string()),
        };
        let with_status = |body: String| match &status_line {
            None => body,
            Some(line) if body.trim().is_empty() => line.clone(),
            Some(line) => format!("{body}\n{line}"),
        };

        let mut result = CallToolResult::success(vec![
            Content::text(with_status(final_output)).with_audience(vec![Role::Assistant]),
            Content::text(with_status(user_output))
                .with_audience(vec![Role::User])
                .with_priority(0.0),
        ]);
        result.is_error = Some(failed);
        // Name the failure ourselves. `is_error` is what admits a result into
        // the BR-51 taxonomy, and with no envelope of its own that taxonomy
        // falls back to substring-matching the raw command output against
        // curated patterns ("401", "403", "not found", "timeout", …). Ordinary
        // build and test output contains those words for reasons that have
        // nothing to do with why the command exited non-zero, so the model
        // could be told a failed build was `permission_denied` and
        // `retryable=false` — advice to stop rather than to fix. A non-zero
        // exit is definitionally a plain tool failure: the command ran, nothing
        // was missing and the environment refused nothing. Saying so takes the
        // guesswork out, because a tool-supplied envelope wins over the text
        // heuristics.
        if failed {
            result.structured_content = Some(serde_json::json!({
                "error": {
                    "kind": "tool_failure",
                    "message": status_line
                        .clone()
                        .unwrap_or_else(|| "command failed".to_string()),
                }
            }));
        }
        Ok(result)
    }

    #[tool(
        name = "shell_status",
        description = "Look at background shell jobs (started by `shell` with background=true). Omit job_id to list every job with its id, label, status, runtime and command. Give job_id for one job's status and the output produced since your last look, as a terminal shows it; long output comes back as its first and last lines plus the path of a file holding all of it. Add timeout_secs to that to BLOCK until it exits instead of peeking: up to 270 seconds per call (the tool-call timeout is 300), and the job is never killed by waiting. Prefer one long blocking wait over repeated quick checks; each check costs a full model request."
    )]
    pub async fn shell_status(
        &self,
        params: Parameters<ShellStatusParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let p = params.0;
        // ⚠ Three tools became one because they were three READS of one
        // registry: list, peek, and block-until-exit. The arguments already
        // distinguished them — `shell_list` took none, `shell_output` took a
        // job_id, `shell_wait` took a job_id and a timeout — so the
        // discriminator was there and only the tool count was wrong.
        // `shell_kill` stays separate: it MUTATES, and folding a destructive
        // verb into a read would let one permission grant cover both.
        let Some(job_id) = p
            .job_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            return Ok(CallToolResult::success(vec![Content::text(
                self.background_jobs.list().await,
            )]));
        };
        let timeout = p
            .timeout_secs
            .map(|secs| secs.min(SHELL_STATUS_MAX_WAIT_SECS));
        let receipt = self
            .background_jobs
            .status_receipt(job_id, timeout)
            .await
            .map_err(|e| ErrorData::new(ErrorCode::INVALID_PARAMS, e, None))?;
        let operation = receipt.operation(job_id);
        let mut result = CallToolResult::success(vec![Content::text(receipt.text)]);
        result.meta = Some(rmcp::model::Meta(serde_json::Map::from_iter([(
            "io.biorouter/operation".into(),
            operation,
        )])));
        Ok(result)
    }

    #[tool(
        name = "shell_kill",
        description = "Stop a background shell job by killing its whole process group (SIGTERM then SIGKILL). Its status becomes killed."
    )]
    pub async fn shell_kill(
        &self,
        params: Parameters<JobIdParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let out = self
            .background_jobs
            .kill(&params.0.job_id)
            .await
            .map_err(|e| ErrorData::new(ErrorCode::INVALID_PARAMS, e, None))?;
        Ok(CallToolResult::success(vec![Content::text(out)]))
    }

    /// Validate a shell command before execution: it must not be empty, and it
    /// must not reach a file the secret guard denies.
    ///
    /// `working_dir` is where the command will run (`None`: the process cwd).
    fn validate_shell_command(
        &self,
        command: &str,
        working_dir: Option<&Path>,
    ) -> Result<(), ErrorData> {
        self.validate_shell_command_in(
            command,
            working_dir,
            &crate::secret_guard::ShellEnv::from_process(),
        )
    }

    /// [`Self::validate_shell_command`] against an explicit environment.
    ///
    /// H1 (QA-C): this used to split the command on whitespace, skip every
    /// token that did not exist relative to the *process* cwd, and test the
    /// rest literally — so `~/…`, `$HOME/…`, a glob and `cd … && head` all
    /// passed, and a path relative to the directory the command actually runs
    /// in was judged against a different one. It now reads the command the way
    /// the shell will, from `working_dir`, through the same resolver as the
    /// dispatch boundary (`SecretGuard::find_denied_in_command`).
    fn validate_shell_command_in(
        &self,
        command: &str,
        working_dir: Option<&Path>,
        env: &crate::secret_guard::ShellEnv,
    ) -> Result<(), ErrorData> {
        if command.trim().is_empty() {
            return Err(ErrorData::new(
                ErrorCode::INVALID_PARAMS,
                "Shell command cannot be empty".to_string(),
                None,
            ));
        }

        let cwd = match working_dir {
            Some(dir) => dir.to_path_buf(),
            None => std::env::current_dir()
                .ok()
                .or_else(|| self.sanctioned_base())
                .unwrap_or_default(),
        };
        if let Some(denied) = self.secret_guard.find_denied_in_command(command, &cwd, env) {
            return Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                denied.message(),
                None,
            ));
        }

        Ok(())
    }

    /// The shell to run commands in, plus the `BASH_ENV` this server was
    /// configured with when that shell is bash.
    fn shell_config_for_run(&self) -> ShellConfig {
        let mut shell_config = ShellConfig::default();
        let shell_name = std::path::Path::new(&shell_config.executable)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("bash");

        if let Some(ref env_file) = self.bash_env_file {
            if shell_name == "bash" {
                shell_config.envs.push((
                    OsString::from("BASH_ENV"),
                    env_file.clone().into_os_string(),
                ))
            }
        }
        shell_config
    }

    /// The foreground budget's timer (issue #72). `None` disables the watchdog,
    /// in which case this never resolves and its `select!` arm never fires.
    async fn foreground_watchdog(budget: Option<Duration>) {
        match budget {
            Some(limit) => tokio::time::sleep(limit).await,
            None => std::future::pending().await,
        }
    }

    /// Execute a shell command and return the combined output plus the exit
    /// code the command finished with.
    ///
    /// PAR-02: the exit code is part of the return value because the tool's own
    /// contract ("There will also be an indication of if the command succeeded
    /// or failed") depends on it. It used to be discarded, which made a command
    /// that failed silently (`exit 7`, a build that dies with no stderr)
    /// indistinguishable from one that succeeded quietly — both surfaced as an
    /// `Ok` result with empty text and a green card.
    ///
    /// `None` means the process was terminated by a signal and reported no code.
    ///
    /// Streams output in real-time to the client using logging notifications.
    ///
    /// #72: the command runs under foreground supervision — a process-group
    /// reaper, an active-work entry, a heartbeat, and an explicit budget. Every
    /// exit path from here must leave nothing of the command's process tree
    /// running.
    #[allow(clippy::too_many_arguments)]
    async fn execute_shell_command(
        &self,
        command: &str,
        working_dir: Option<PathBuf>,
        session_id: Option<String>,
        peer: &rmcp::service::Peer<RoleServer>,
        progress_token: Option<ProgressToken>,
        cancellation_token: CancellationToken,
        budget: Option<Duration>,
        tool_door: Option<&str>,
    ) -> Result<(String, Option<i32>), ErrorData> {
        let shell_config = self.shell_config_for_run();

        // Kept for the supervision messages below, which have to name the
        // command the user actually asked for.
        let command_text = command.to_string();

        // BR-69: under `BIOROUTER_SHELL_SANDBOX=strict` on a host that cannot
        // provide a full sandbox, refuse to run rather than silently degrade.
        let mut command = configure_shell_command(&shell_config, command, working_dir.as_deref())
            .map_err(|e| ErrorData::new(ErrorCode::INVALID_REQUEST, e, None))?;
        if let Some(url) = tool_door {
            command.env("BIOROUTER_TOOL_DOOR", url);
        }
        // The assistant-visible sandbox tier line, prepended to the output so the
        // model (and a bug reporter) can see which enforcement actually applied.
        let sandbox_status_line = super::shell::shell_sandbox_status_line(working_dir.as_deref());

        if self.extend_path_with_shell {
            if let Err(e) = get_shell_path_dirs()
                .await
                .and_then(|dirs| join_paths(dirs).map_err(|e| anyhow!(e)))
                .map(|path| command.env("PATH", path))
            {
                tracing::error!("Failed to extend PATH with shell directories: {}", e)
            }
        }

        let mut child = command
            .spawn()
            .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;

        let pid = child.id();
        if let Some(pid) = pid {
            tracing::debug!("Shell process spawned with PID: {}", pid);
        } else {
            tracing::warn!("Shell process spawned but PID not available");
        }

        // #72: `kill_on_drop(true)` (set in `configure_shell_command`) signals
        // only the direct `$SHELL -c …` child; anything that shell forked is
        // reparented to init and keeps running. Declared *after* `child` so it
        // drops first, while the pid still names the group. Disarmed on every
        // path that waits on or kills the child — see `ProcessGroupReaper`.
        let mut reaper = super::shell::ProcessGroupReaper::arm(pid);

        // #72, foreground supervision. Three parts, all keyed off `started`:
        //  - the command shows up in the process-wide active-work view for as
        //    long as it runs, with a cancel action that kills its process group,
        //    so a runaway foreground command is both visible and stoppable;
        //  - a heartbeat tells the client how long it has been running, so a
        //    silent command is not indistinguishable from a hung agent;
        //  - an explicit budget bounds it (see `FOREGROUND_TIMEOUT_DEFAULT`).
        //
        // Both are RAII rather than explicit stop calls, because the arms below
        // can leave this function by `?` as well as by returning a value, and a
        // heartbeat that outlives its command would notify the client forever.
        let started = std::time::Instant::now();
        let _active_work =
            super::shell::ForegroundWorkGuard::register(&command_text, pid, session_id);
        let _heartbeat = super::shell::AbortOnDrop::new(Self::foreground_heartbeat(
            peer.clone(),
            command_text.clone(),
            started,
            progress_token.clone(),
        ));

        // Stream the output in a task of its own, while waiting for the shell
        // with cancellation support. The arms below read what it kept without
        // waiting for end of file. Declared after `reaper`, so on a dropped
        // future it is released before the group is reaped.
        let mut reader = ForegroundReader::spawn(
            child.stdout.take().unwrap(),
            child.stderr.take().unwrap(),
            peer.clone(),
            progress_token,
            self.foreground_drains.clone(),
        );

        tokio::select! {
            // Issue #536: the command is over when the shell exits, not when
            // its pipes close, since a process it backgrounded can hold them
            // for as long as it runs. Waiting on the shell, never on the pipes,
            // also keeps the budget over a shell that closes its own output and
            // runs on (`exec >&- 2>&-; sleep 600`).
            waited = child.wait() => {
                let ended = tokio::time::Instant::now();
                // PAR-02: the status is the only signal that a silent command
                // failed — carry it out. The pid has been reaped (or the wait
                // failed and nothing more can be done with it); either way it
                // is no longer ours to signal, and after reaping it can be
                // recycled. A process the shell left behind keeps running, as
                // after `job > log 2>&1 &` it always did.
                reaper.disarm();
                let exit_status = waited.map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;
                let out = reader.finish_after_exit(ended).await?;
                // BR-69: prepend the sandbox tier line when the gate is on.
                let out = match sandbox_status_line {
                    Some(line) => format!("{line}\n{out}"),
                    None => out,
                };
                Ok((out, exit_status.code()))
            }
            _ = cancellation_token.cancelled() => {
                tracing::info!("Cancellation token triggered! Attempting to kill process and all child processes");
                reader.stop_streaming();

                // Kill the process and its children using platform-specific approach
                match kill_process_group(&mut child, pid).await {
                    Ok(_) => {
                        tracing::debug!("Successfully killed shell process and child processes");
                    }
                    Err(e) => {
                        tracing::error!("Failed to kill shell process and child processes: {}", e);
                    }
                }
                reaper.disarm();
                reader.abandon();

                Err(ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    "Shell command was cancelled by user".to_string(),
                    None,
                ))
            }
            _ = Self::foreground_watchdog(budget) => {
                let elapsed = started.elapsed();
                tracing::warn!(
                    "foreground shell command exceeded its {:?} budget after {}; killing its process group",
                    budget,
                    super::shell::humanize_secs(elapsed),
                );
                let _ = kill_process_group(&mut child, pid).await;
                reaper.disarm();
                // Issue #537: what the command printed goes back with the
                // error; it used to be dropped with the reader.
                let printed = reader
                    .finish_after_kill(tokio::time::Instant::now())
                    .await;

                Err(foreground_timeout_error(
                    &command_text,
                    elapsed,
                    budget.unwrap_or_default(),
                    &printed,
                ))
            }
        }
    }

    /// Report a still-running foreground command to the client every
    /// [`FOREGROUND_HEARTBEAT`] (issue #72). The returned handle is aborted the
    /// moment the command finishes, so a fast command emits nothing at all.
    ///
    /// The heartbeat names the command, so it carries the call's progress token
    /// exactly as the output lines do: without it a client running two calls
    /// on this connection cannot tell whose command it names, and hands it to
    /// both.
    fn foreground_heartbeat(
        peer: rmcp::service::Peer<RoleServer>,
        command: String,
        started: std::time::Instant,
        progress_token: Option<ProgressToken>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(super::shell::FOREGROUND_HEARTBEAT).await;
                let elapsed = super::shell::humanize_secs(started.elapsed());
                let message = format!(
                    "shell: still running after {elapsed}: {}",
                    first_line(&command)
                );
                if peer
                    .notify_logging_message(LoggingMessageNotificationParam {
                        level: LoggingLevel::Info,
                        data: with_progress_token(
                            serde_json::json!({
                                "type": "shell_progress",
                                "message": message,
                                "elapsed_seconds": started.elapsed().as_secs(),
                                "command": command,
                            }),
                            progress_token.as_ref(),
                        ),
                        logger: Some("shell_tool".to_string()),
                    })
                    .await
                    .is_err()
                {
                    // Nobody is listening any more; stop rather than spin.
                    break;
                }
            }
        })
    }

    /// Validate that shell output doesn't exceed size limits.
    fn validate_shell_output_size(&self, command: &str, output: &str) -> Result<(), ErrorData> {
        const MAX_CHAR_COUNT: usize = 400_000; // 400KB
        let char_count = output.chars().count();

        if char_count > MAX_CHAR_COUNT {
            // The command has run, perhaps for minutes and with effects of its
            // own, so what it printed is kept rather than lost with the call.
            let kept = match save_shell_output(output) {
                Ok(path) => format!(
                    "All of it is saved to {}. Read that file in parts; do not run the command again to see it.",
                    path.display()
                ),
                Err(error) => format!("It could not be saved to a file ({error})."),
            };
            return Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!(
                    "Shell output from command '{}' has too many characters ({}). Maximum character count is {}. The command has already run. {kept}",
                    command,
                    char_count,
                    MAX_CHAR_COUNT
                ),
                None,
            ));
        }

        Ok(())
    }

    /// Analyze code structure and relationships.
    ///
    /// Automatically selects the appropriate analysis:
    /// - Files: Semantic analysis with call graphs
    /// - Directories: Structure overview with metrics
    /// - With focus parameter: Track symbol across files
    ///
    /// Examples:
    /// analyze(path="file.py") -> semantic analysis
    /// analyze(path="src/") -> structure overview down to max_depth subdirs
    /// analyze(path="src/", focus="main") -> track main() across files in src/ down to max_depth subdirs
    #[tool(
        name = "analyze",
        description = "Analyze code structure in 3 modes: 1) Directory overview - file tree with LOC/function/class counts to max_depth. 2) File details - functions, classes, imports. 3) Symbol focus - call graphs across directory to max_depth (requires directory path, case-sensitive). Typical flow: directory → files → symbols. Functions called >3x show •N."
    )]
    pub async fn analyze_with_context(
        &self,
        params: Parameters<AnalyzeParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.analyze_authorized(params, context.meta)
    }

    pub async fn analyze(
        &self,
        params: Parameters<AnalyzeParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.analyze_authorized(params, Default::default())
    }

    fn analyze_authorized(
        &self,
        params: Parameters<AnalyzeParams>,
        meta: rmcp::model::Meta,
    ) -> Result<CallToolResult, ErrorData> {
        let params = params.0;
        let mut access = self.editor_access(meta)?;
        access.refresh_workspace_guard()?;
        let requested =
            absolute_file_path(&params.path, access.workspace.root()).map_err(file_error)?;
        let path = access.bind(&requested, AccessMode::Read)?;
        self.code_analyzer
            .analyze_bounded(params, &path, access.guard.gitignore())
    }

    /// Process an image file from disk.
    ///
    /// The image will be:
    /// 1. Resized if larger than max width while maintaining aspect ratio
    /// 2. Converted to PNG format
    /// 3. Returned as base64 encoded data
    ///
    /// This allows processing image files for use in the conversation.
    #[tool(
        name = "image_processor",
        description = "Process an image file from disk. Resizes if needed, converts to PNG, and returns as base64 data."
    )]
    pub async fn image_processor_with_context(
        &self,
        params: Parameters<ImageProcessorParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.image_processor_authorized(params, context.meta).await
    }

    pub async fn image_processor(
        &self,
        params: Parameters<ImageProcessorParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.image_processor_authorized(params, Default::default())
            .await
    }

    async fn image_processor_authorized(
        &self,
        params: Parameters<ImageProcessorParams>,
        meta: rmcp::model::Meta,
    ) -> Result<CallToolResult, ErrorData> {
        let params = params.0;
        let access = self.editor_access(meta)?;
        let mut requested =
            absolute_file_path(&params.path, access.workspace.root()).map_err(file_error)?;
        if cfg!(target_os = "macos") {
            requested = self.normalize_mac_screenshot_path(&requested);
        }
        let path = access.bind(&requested, AccessMode::Read)?;

        // Check file size (10MB limit for image files)
        const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024; // 10MB in bytes
        let file_size = path
            .bound
            .metadata()
            .map_err(|e| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Failed to get file metadata: {}", e),
                    None,
                )
            })?
            .len();

        if file_size > MAX_FILE_SIZE {
            return Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!(
                    "File '{}' is too large ({:.2}MB). Maximum size is 10MB.",
                    path.display(),
                    file_size as f64 / (1024.0 * 1024.0)
                ),
                None,
            ));
        }

        // Open and decode the image
        let bytes = path.bound.read_limited(MAX_FILE_SIZE).map_err(file_error)?;
        let decoded = match image::ImageFormat::from_path(&*path) {
            Ok(format) => image::load_from_memory_with_format(&bytes, format),
            Err(_) => image::load_from_memory(&bytes),
        };
        let image = decoded.map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Failed to open image file: {}", e),
                None,
            )
        })?;

        // Resize if necessary while preserving aspect ratio
        let mut processed_image = image;
        let max_width = 768;
        if processed_image.width() > max_width {
            let scale = max_width as f32 / processed_image.width() as f32;
            let new_height = (processed_image.height() as f32 * scale) as u32;
            processed_image = image::DynamicImage::ImageRgba8(image::imageops::resize(
                &processed_image,
                max_width,
                new_height,
                image::imageops::FilterType::Lanczos3,
            ));
        }

        // Convert to PNG and encode as base64
        let mut bytes: Vec<u8> = Vec::new();
        processed_image
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .map_err(|e| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Failed to write image buffer: {}", e),
                    None,
                )
            })?;

        let data = base64::prelude::BASE64_STANDARD.encode(bytes);

        Ok(CallToolResult::success(vec![
            Content::text(format!(
                "Successfully processed image from {}",
                path.display()
            ))
            .with_audience(vec![Role::Assistant]),
            Content::image(data, "image/png").with_priority(0.0),
        ]))
    }

    /// The base a caller explicitly *sanctioned* for this server: the session
    /// working directory it was constructed with, else `BIOROUTER_WORKING_DIR`
    /// (which the app sets to the same value for child extension processes).
    ///
    /// Unlike [`Self::session_cwd_or_fallback`] this does not check existence —
    /// it answers "was a base ever chosen for us?", which is what separates
    /// "the process cwd *is* the intended base" (plain `biorouter session`, no
    /// folder picked) from "the intended base has disappeared". An empty env var
    /// counts as unset, since the desktop app writes `''` when no folder is
    /// selected.
    ///
    /// **The separation depends on the spawner, and one caller does not hold up
    /// its end.** For an out-of-process extension both signals come from the
    /// parent, and `prepare_child_environment`
    /// (`biorouter/src/agents/extension_manager.rs`) sets the child's
    /// `current_dir` *and* `BIOROUTER_WORKING_DIR` only when the session
    /// directory still exists. A child spawned after that directory vanished is
    /// told nothing, so `None` here is indistinguishable from "no folder was
    /// ever picked" and the tools adopt the inherited process cwd — the
    /// daemon's, typically far wider. Nothing on this side can tell the two
    /// apart: refusing whenever no base is named would break every legitimate
    /// standalone `biorouter mcp developer`, where the inherited cwd *is* the
    /// base the spawner chose. The fix belongs where the information is:
    /// export the explicit session path unconditionally and set `current_dir`
    /// only when it exists. This side already handles that correctly — a
    /// sanctioned base that does not exist is refused, never substituted.
    fn sanctioned_base(&self) -> Option<PathBuf> {
        Self::sanctioned_base_of(self.working_dir.as_deref())
    }

    /// [`Self::sanctioned_base`] without a server, so construction can resolve
    /// the same base the file tools will later jail to (#68).
    ///
    /// This is the single place the rule lives. `new()` roots the `SecretGuard`
    /// through it before any working directory is bound; `effective_cwd` reads
    /// it on every call. Two copies of the rule is what let the guard sit at
    /// the process cwd while the jail followed `BIOROUTER_WORKING_DIR`.
    fn sanctioned_base_of(working_dir: Option<&Path>) -> Option<PathBuf> {
        working_dir.map(Path::to_path_buf).or_else(|| {
            std::env::var("BIOROUTER_WORKING_DIR")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
        })
    }

    // Helper method to resolve and validate file paths
    /// The base directory file operations resolve against and are jailed to:
    /// the session working directory (so the text_editor jail tracks the same
    /// directory the shell runs in), or the process cwd when no base was ever
    /// chosen.
    ///
    /// **This is a jail base, so it is never guessed** (#64). When a base *was*
    /// sanctioned and has since vanished, this fails instead of quietly
    /// substituting the process cwd or `"."`: those are different directories —
    /// usually much wider ones (`/` under the desktop app) — and re-rooting the
    /// jail there would hand the tools every path the sanctioned base excluded,
    /// under a justification ("don't panic") that has nothing to do with the
    /// boundary it moves. Failing the call keeps the boundary intact and says
    /// exactly what went wrong; only the caller's directory can restore it.
    ///
    /// Note the deliberate asymmetry with [`Self::session_cwd_or_fallback`],
    /// which the shell uses: *where a command runs* may fall back, because the
    /// shell is not jailed by this base at all and a fallback grants nothing.
    /// *What the file tools may touch* may not. That asymmetry is why this
    /// resolves the base itself rather than calling the shell's helper — see
    /// #68 below.
    ///
    /// **The base is the one the caller was actually given** (#68). This reads
    /// [`Self::sanctioned_base`] and requires *that* directory to exist; it does
    /// not walk the shell's candidate list. Sharing that list left one live
    /// substitution behind #64's: when `working_dir` vanished but
    /// `BIOROUTER_WORKING_DIR` survived, the jail moved to the env directory.
    /// Both are values the application sanctioned, so it was never an escape to
    /// an arbitrary path — but a session working in a *subdirectory* of the env
    /// base had its jail widened to the parent when that subdirectory was
    /// deleted, and a sibling file refused a moment earlier became writable
    /// (measured, not inferred). "Sanctioned somewhere" is not the property that
    /// matters; "the base this jail was built from" is. A wider directory the
    /// app also blessed is still a different directory.
    fn effective_cwd(&self) -> Result<PathBuf, ErrorData> {
        if let Some(base) = self.sanctioned_base() {
            if base.is_dir() {
                self.verify_pinned_base(&base)?;
                return Ok(base);
            }
            return Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!(
                    "The working directory `{}` no longer exists, so file paths cannot be \
                     resolved. File access stays confined to that directory and is not \
                     re-rooted elsewhere: recreate it, or start a session in a directory \
                     that exists, and retry.",
                    base.display()
                ),
                None,
            ));
        }
        // No base was ever chosen, so the process cwd is the intended one. If
        // even that is gone (the directory a `biorouter session` started in was
        // deleted) there is nothing to resolve against — fail this call rather
        // than the whole process.
        std::env::current_dir().map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!(
                    "No working directory is available to resolve file paths against: the \
                     process working directory could not be read ({e}). Run from a directory \
                     that exists, or set BIOROUTER_WORKING_DIR."
                ),
                None,
            )
        })
    }

    /// Require a bound base to still denote the directory it named when it was
    /// bound (#68).
    ///
    /// The existence check above answers "is there a directory here?", and
    /// `Path::is_dir` follows symlinks — so deleting the session directory and
    /// putting a symlink to its own parent in its place passes it, and the
    /// canonicalization the jail performs a moment later then resolves the base
    /// to the parent. Every sibling the jail refused becomes reachable without
    /// the sanctioned path ever changing. A jail base is the directory, not the
    /// string that names it, so the pinned identity is what is enforced;
    /// re-pointing the path is refused exactly like deleting it.
    ///
    /// Only a base bound through [`Self::with_working_dir`] is pinned. A base
    /// read from `BIOROUTER_WORKING_DIR` is re-read from the environment on
    /// every call and has no bind moment to pin.
    fn verify_pinned_base(&self, base: &Path) -> Result<(), ErrorData> {
        let Some(pinned) = self.canonical_working_dir.as_ref() else {
            return Ok(());
        };
        let now = std::fs::canonicalize(base).map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!(
                    "The working directory `{}` could not be resolved ({e}), so file paths \
                     cannot be resolved against it.",
                    base.display()
                ),
                None,
            )
        })?;
        if &now != pinned {
            return Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!(
                    "The working directory `{}` no longer refers to the directory it was \
                     bound to (`{}`); it now resolves to `{}`. File access stays confined \
                     to the directory this session was given and is not re-rooted \
                     elsewhere: restore it, or start a session in that directory, and \
                     retry.",
                    base.display(),
                    pinned.display(),
                    now.display()
                ),
                None,
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    fn resolve_path(&self, path_str: &str) -> Result<PathBuf, ErrorData> {
        self.resolve_path_jailed(path_str)
    }

    fn bind_skill_anchor(configured: &Path) -> Option<(Arc<BoundedFs>, PathBuf)> {
        let root = Self::bind_skill_read_root(configured)?;
        let mut existing = root.as_path();
        while !existing.is_dir() {
            existing = existing.parent()?;
        }
        let filesystem = Arc::new(BoundedFs::open(existing).ok()?);
        let relative = root.strip_prefix(filesystem.root()).ok()?.to_path_buf();
        Some((filesystem, relative))
    }

    fn bind_skill_read_root(configured: &Path) -> Option<PathBuf> {
        let ancestor = configured.ancestors().find(|path| path.exists())?;
        let canonical = ancestor.canonicalize().ok()?;
        Some(canonical.join(configured.strip_prefix(ancestor).ok()?))
    }

    /// Resolve `path_str` against the effective working directory and enforce
    /// the session's containment jail.
    #[cfg(test)]
    fn resolve_path_jailed(&self, path_str: &str) -> Result<PathBuf, ErrorData> {
        self.resolve_path_scoped(path_str, false)
    }

    #[cfg(test)]
    fn resolve_path_scoped(
        &self,
        path_str: &str,
        allow_skill_read: bool,
    ) -> Result<PathBuf, ErrorData> {
        let expanded = expand_path(path_str);
        let path = Path::new(&expanded);

        // Ask for the base only where it is actually used. A relative path is
        // meaningless without a base.
        let resolved = if is_absolute_path(&expanded) {
            path.to_path_buf()
        } else {
            self.effective_cwd()?.join(path)
        };

        // Issue #63 review, finding 2. Biorouter's machine-wide memory store is
        // a directory of text files, so every tool that resolves a path here
        // could read, rewrite or delete a global memory — the exact disclosure
        // the #63 consent gate exists to put to the user, taken with a tool that
        // gate does not recognise. It is refused as a *place*, before the jail
        // and independently of the containment check below.
        if let Some(reason) = crate::memory::protected_memory_store_refusal(&resolved) {
            return Err(ErrorData::new(ErrorCode::INVALID_PARAMS, reason, None));
        }

        // Enforcing the jail always needs the base.
        let cwd = self.effective_cwd()?;

        // Canonicalize the cwd for comparison
        let canonical_cwd = std::fs::canonicalize(&cwd).map_err(|e| {
            ErrorData::new(
                rmcp::model::ErrorCode::INTERNAL_ERROR,
                format!("Failed to canonicalize working directory: {}", e),
                None,
            )
        })?;

        // Check that the resolved path stays within cwd
        if resolved.exists() {
            let canonical_resolved = std::fs::canonicalize(&resolved).map_err(|e| {
                ErrorData::new(
                    rmcp::model::ErrorCode::INTERNAL_ERROR,
                    format!("Failed to canonicalize path: {}", e),
                    None,
                )
            })?;
            // Installed skills live outside most projects. Only views may use
            // that explicit read scope; links out of it remain outside the jail.
            let skill_read = allow_skill_read
                && self.skill_read_root.as_ref().is_some_and(|root| {
                    root.is_dir()
                        && canonical_resolved.starts_with(root)
                        && !SecretGuard::for_dir(root).is_denied_resolved(&resolved)
                });
            if !canonical_resolved.starts_with(&canonical_cwd) && !skill_read {
                return Err(ErrorData::new(
                    rmcp::model::ErrorCode::INVALID_PARAMS,
                    format!("Path '{}' is outside the working directory", path_str),
                    None,
                ));
            }
        } else {
            // Path doesn't exist yet — check its nearest existing ancestor
            let mut ancestor = resolved.as_path();
            loop {
                if std::fs::symlink_metadata(ancestor)
                    .is_ok_and(|metadata| metadata.file_type().is_symlink())
                {
                    return Err(ErrorData::new(
                        rmcp::model::ErrorCode::INVALID_PARAMS,
                        format!("Path '{}' contains a dangling symlink", path_str),
                        None,
                    ));
                }
                if let Some(parent) = ancestor.parent() {
                    if parent.exists() {
                        let canonical_parent = std::fs::canonicalize(parent).map_err(|e| {
                            ErrorData::new(
                                rmcp::model::ErrorCode::INTERNAL_ERROR,
                                format!("Failed to canonicalize path: {}", e),
                                None,
                            )
                        })?;
                        if !canonical_parent.starts_with(&canonical_cwd) {
                            return Err(ErrorData::new(
                                rmcp::model::ErrorCode::INVALID_PARAMS,
                                format!("Path '{}' is outside the working directory", path_str),
                                None,
                            ));
                        }
                        break;
                    }
                    ancestor = parent;
                } else {
                    // Reached root without finding an existing ancestor within cwd
                    return Err(ErrorData::new(
                        rmcp::model::ErrorCode::INVALID_PARAMS,
                        format!("Path '{}' is outside the working directory", path_str),
                        None,
                    ));
                }
            }
        }

        Ok(resolved)
    }

    // Helper method to check if a path should be ignored. Delegates to the
    // shared `SecretGuard` (BR-23) so the Developer server and the central
    // extension-manager dispatch boundary enforce the same deny set. Judged
    // after symlinks too (H1): a `notes.txt` that links to `.env` is `.env`.
    fn is_ignored(&self, path: &Path) -> bool {
        self.secret_guard.is_denied_resolved(path)
    }

    // Only returns true when 100% certain (checks /proc/1/cgroup for container markers)
    fn is_definitely_container() -> bool {
        let Ok(content) = std::fs::read_to_string("/proc/1/cgroup") else {
            // If the file doesn't exist, we're definitely not in a Linux container
            return false;
        };

        // Check for definitive container markers in cgroup paths
        for line in content.lines() {
            if line.contains("/docker/")
                || line.contains("/docker-")
                || line.contains("/kubepods/")
                || line.contains("/libpod-")
                || line.contains("/lxc/")
                || line.contains("/containerd/")
            {
                return true;
            }
        }

        // Check for cgroups v2 unified hierarchy in containers
        // In Docker with cgroups v2, we typically see just "0::/"
        // This is a strong signal when it's the only line
        if content.trim() == "0::/" {
            return true;
        }

        false
    }

    // Helper function to handle Mac screenshot filenames that contain U+202F (narrow no-break space)
    fn normalize_mac_screenshot_path(&self, path: &Path) -> PathBuf {
        crate::file_access::normalize_image_path(path)
    }

    /// Bound what a foreground command's output puts into the chat.
    ///
    /// Output over [`SHELL_INLINE_MAX_LINES`] lines OR over
    /// [`SHELL_INLINE_MAX_CHARS`] characters is written whole to a temporary
    /// file, and the model gets the first and last lines plus the file path.
    /// Counting lines alone let a three-line, 300 KB result (one JSON blob, one
    /// wide row) through untouched, and every later request re-sent it.
    ///
    /// `full_output` is a Code Execution script's call: the script gets all of
    /// it, because a preview that a script writes back to a file replaces the
    /// file's contents with a notice about them. What a person sees is still the
    /// preview.
    fn process_shell_output(
        &self,
        output_str: &str,
        full_output: bool,
    ) -> Result<(String, String), ErrorData> {
        let line_count = output_str.lines().count();
        let char_count = output_str.chars().count();

        let too_many_lines = line_count > SHELL_INLINE_MAX_LINES;
        let too_many_chars = char_count > SHELL_INLINE_MAX_CHARS;
        if !too_many_lines && !too_many_chars {
            return Ok((output_str.to_string(), output_str.to_string()));
        }

        let size = if too_many_chars {
            format!("{line_count} lines and {char_count} characters")
        } else {
            format!("{line_count} lines")
        };
        let preview = head_tail_preview(output_str);
        let user_output =
            format!("NOTE: Output was {size}, showing its first and last lines.\n\n{preview}");
        if full_output {
            return Ok((output_str.to_string(), user_output));
        }

        let path = save_shell_output(output_str)
            .map_err(|error| ErrorData::new(ErrorCode::INTERNAL_ERROR, error, None))?;
        // "remainder of lines in <path> do not show tmp file to user" is the
        // phrase tests and the guardrail docs read the path between; keep it.
        let final_output = bounded_preview(&preview, &size, Ok(path), None);

        Ok((final_output, user_output))
    }
}

/// Keep a command's whole output in a temporary file, readable only by the
/// person, and return where it is.
fn save_shell_output(output: &str) -> Result<PathBuf, String> {
    let file = tempfile::NamedTempFile::new()
        .map_err(|error| format!("Failed to create temporary file: {error}"))?;
    std::fs::write(file.path(), output)
        .map_err(|error| format!("Failed to write to temporary file: {error}"))?;
    let (_, path) = file
        .keep()
        .map_err(|error| format!("Failed to persist temporary file: {error}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    #[serial]
    fn only_foreground_shell_installs_tool_door_after_the_shared_scrub() {
        run_shell_test(|| async {
            let dir = tempfile::tempdir().unwrap();
            let server = create_test_server().with_working_dir(dir.path().to_path_buf());
            let service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = service.peer().clone();
            for (background, issued, command) in [
                (
                    false,
                    true,
                    r#"test "$BIOROUTER_TOOL_DOOR" = synthetic-current-door"#,
                ),
                (false, false, r#"test -z "${BIOROUTER_TOOL_DOOR+x}""#),
                (true, true, r#"test -z "${BIOROUTER_TOOL_DOOR+x}""#),
            ] {
                let mut meta = rmcp::model::Meta::new();
                if issued {
                    meta.0
                        .insert(TOOL_DOOR_META_KEY.into(), "synthetic-current-door".into());
                }
                let result = server
                    .shell(
                        Parameters(ShellParams {
                            command: command.into(),
                            working_directory: None,
                            background: Some(background),
                            timeout_secs: Some(15),
                            label: None,
                        }),
                        RequestContext {
                            ct: Default::default(),
                            id: NumberOrString::Number(1),
                            meta,
                            extensions: Default::default(),
                            peer: peer.clone(),
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    result.is_error,
                    Some(false),
                    "background={background}, issued={issued}"
                );
                if let Some(job) = result
                    .meta
                    .as_ref()
                    .and_then(|m| m.0.get("io.biorouter/job"))
                {
                    let job_id = job["id"].as_str().unwrap();
                    let status = server
                        .shell_status(Parameters(ShellStatusParams {
                            job_id: Some(job_id.into()),
                            timeout_secs: Some(15),
                        }))
                        .await
                        .unwrap();
                    let operation = &status.meta.unwrap().0["io.biorouter/operation"];
                    assert_eq!(operation["status"], "completed");
                }
            }
            cleanup_test_service(service, peer);
        });
    }

    #[test]
    fn timeout_secs_lowers_and_caps_at_270() {
        let configured = Some(Duration::from_secs(240));
        assert_eq!(
            effective_foreground_timeout(Some(1), configured).unwrap(),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            effective_foreground_timeout(Some(500), configured).unwrap(),
            Some(Duration::from_secs(270))
        );
        assert_eq!(
            effective_foreground_timeout(None, configured).unwrap(),
            configured
        );
        assert_eq!(effective_foreground_timeout(None, None).unwrap(), None);
        assert_eq!(
            effective_foreground_timeout(Some(1), None).unwrap(),
            Some(Duration::from_secs(1))
        );
        assert!(effective_foreground_timeout(Some(0), configured).is_err());
    }

    #[test]
    fn test_text_editor_params_accepts_file_path_alias() {
        // Some models (e.g. Xiaomi MiMo) intermittently emit `file_path` instead
        // of `path`; the alias prevents an opaque -32602 deserialization failure.
        let with_alias: TextEditorParams = serde_json::from_value(serde_json::json!({
            "file_path": "/repo/src/lib.rs",
            "command": "view"
        }))
        .expect("file_path alias should deserialize");
        assert_eq!(with_alias.path, "/repo/src/lib.rs");
        assert_eq!(with_alias.command, "view");

        // Canonical `path` still works.
        let canonical: TextEditorParams = serde_json::from_value(serde_json::json!({
            "path": "/repo/src/lib.rs",
            "command": "view"
        }))
        .expect("path should deserialize");
        assert_eq!(canonical.path, "/repo/src/lib.rs");
    }

    use rmcp::handler::server::wrapper::Parameters;
    use rmcp::model::{CancelledNotificationParam, NumberOrString};
    use rmcp::service::{serve_directly, NotificationContext};
    use rmcp::ServerHandler;
    use serial_test::serial;
    use std::{
        fs,
        time::{Duration, Instant},
    };
    use tempfile::TempDir;
    use tokio::io::AsyncReadExt;
    use tokio::time::timeout;

    use crate::developer::shell::normalize_line_endings;

    fn create_test_server() -> DeveloperServer {
        DeveloperServer::new()
    }

    #[cfg(windows)]
    #[test]
    fn windows_idle_workspace_can_move_without_reauthorizing_its_replacement() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let moved = fixture.path().join("moved-workspace");
        let outside = fixture.path().join("outside.txt");
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("inside.txt"), "approved").unwrap();
        fs::write(&outside, "outside canary").unwrap();
        let server = DeveloperServer::new().with_working_dir(workspace.clone());
        fs::rename(&workspace, &moved).unwrap();
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("inside.txt"), "replacement canary").unwrap();
        {
            let access = server.editor_access(Default::default()).unwrap();
            assert!(access.bind(&outside, AccessMode::Read).is_err());
            assert_eq!(
                access
                    .bind(&workspace.join("inside.txt"), AccessMode::Read)
                    .unwrap()
                    .read_to_string()
                    .unwrap(),
                "approved"
            );
            access
                .bind(&workspace.join("inside.txt"), AccessMode::Write)
                .unwrap()
                .write("approved update")
                .unwrap();
        }
        assert_eq!(
            fs::read_to_string(moved.join("inside.txt")).unwrap(),
            "approved update"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("inside.txt")).unwrap(),
            "replacement canary"
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "outside canary");
        drop(server);
        fs::remove_dir_all(&moved).unwrap();
        fs::remove_dir_all(&workspace).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn captured_workspace_alias_retains_the_authorized_object_after_retargeting() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original");
        let outside = directory.path().join("outside");
        let alias = directory.path().join("selected-alias");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(original.join("file.txt"), "authorized").unwrap();
        fs::write(outside.join("file.txt"), "outside canary").unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let retained = Arc::new(BoundedFs::open(&original).unwrap());
        let captured = captured_directory_alias(retained.clone(), &alias);
        assert_eq!(captured.identity(), retained.identity());
        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&outside, &alias).unwrap();
        let bound = captured
            .bind(alias.join("file.txt"), AccessMode::Read)
            .unwrap();
        assert_eq!(bound.read_to_string().unwrap(), "authorized");
        assert!(captured
            .bind(outside.join("file.txt"), AccessMode::Read)
            .is_err());
        assert_eq!(
            fs::read_to_string(outside.join("file.txt")).unwrap(),
            "outside canary"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_different_directory_is_never_captured_as_a_workspace_alias() {
        let directory = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let retained = Arc::new(BoundedFs::open(directory.path()).unwrap());
        let captured = captured_directory_alias(retained.clone(), outside.path());
        assert!(Arc::ptr_eq(&captured, &retained));
        assert!(captured.bind(outside.path(), AccessMode::Read).is_err());
    }

    /// Enters a directory for the duration of a `#[serial]` test and puts the
    /// process back where it was on drop.
    ///
    /// The tests below run in a temporary directory and let the `TempDir` drop
    /// at the end — which deletes the directory the **process** is standing in
    /// and leaves everything that runs afterwards with no valid working
    /// directory. `std::env::current_dir()` then fails for reasons that have
    /// nothing to do with the code under test, which is precisely why #64's
    /// panic was so easy to reproduce in this file: the condition it needed was
    /// already lying around, left by an earlier test.
    ///
    /// Restoration has to be on `Drop`, not a line at the end of the test: a
    /// failing assertion unwinds past that line, so exactly the runs that most
    /// need a clean process are the ones that leak. Declaring the guard *after*
    /// the `TempDir` also gets the teardown order right — locals drop in reverse,
    /// so the cwd is restored before the directory is removed.
    struct CwdGuard(Option<PathBuf>);

    impl CwdGuard {
        fn enter(dir: impl AsRef<Path>) -> Self {
            let previous = std::env::current_dir().ok();
            std::env::set_current_dir(dir).unwrap();
            CwdGuard(previous)
        }
    }

    impl Drop for CwdGuard {
        fn drop(&mut self) {
            if let Some(dir) = self.0.take() {
                let _ = std::env::set_current_dir(dir);
            }
        }
    }

    /// #2: the shell runs in the session working directory, an absolute
    /// `working_directory` overrides it, and a relative one resolves against it.
    #[test]
    fn shell_cwd_prefers_session_dir_and_override() {
        let server = DeveloperServer::new().with_working_dir(PathBuf::from("/session/dir"));
        assert_eq!(
            server.resolve_shell_cwd(None),
            Some(PathBuf::from("/session/dir"))
        );
        assert_eq!(
            server.resolve_shell_cwd(Some("/other")),
            Some(PathBuf::from("/other"))
        );
        assert_eq!(
            server.resolve_shell_cwd(Some("sub/dir")),
            Some(PathBuf::from("/session/dir/sub/dir"))
        );
        // Blank override is ignored.
        assert_eq!(
            server.resolve_shell_cwd(Some("   ")),
            Some(PathBuf::from("/session/dir"))
        );
        // An absolute override still works with no session dir.
        assert_eq!(
            DeveloperServer::new().resolve_shell_cwd(Some("/abs")),
            Some(PathBuf::from("/abs"))
        );
    }

    /// #2 regression: a per-call `working_directory` that does not exist is an
    /// explicit request that must fail loudly, naming the path — never silently
    /// run somewhere else.
    #[test]
    fn shell_cwd_missing_override_is_error() {
        let server = DeveloperServer::new();
        let missing = "/no/such/dir/for/biorouter-test";
        let err = server
            .resolve_shell_cwd_checked(Some(missing))
            .expect_err("a missing override must error");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(
            err.message.contains(missing),
            "error should name the offending path: {}",
            err.message
        );
    }

    /// #2 regression: a per-call override pointing at a file (not a directory)
    /// is likewise rejected.
    #[test]
    fn shell_cwd_override_that_is_a_file_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("not-a-dir.txt");
        std::fs::write(&file, "x").unwrap();
        let server = DeveloperServer::new();
        let err = server
            .resolve_shell_cwd_checked(Some(file.to_str().unwrap()))
            .expect_err("a file override must error");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
    }

    /// #2 regression: a session working dir that no longer exists must NOT jam
    /// the shell — resolution falls back to the next candidate.
    #[test]
    #[serial]
    fn shell_cwd_missing_session_dir_falls_back() {
        // Isolate from a stray BIOROUTER_WORKING_DIR so the fallback lands on
        // the process cwd (None).
        let saved = std::env::var("BIOROUTER_WORKING_DIR").ok();
        std::env::remove_var("BIOROUTER_WORKING_DIR");

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        // This fixture tests shell fallback, without acquiring file authority
        // that deliberately prevents deleting a live workspace on Windows.
        let mut server = DeveloperServer::new();
        server.working_dir = Some(dir.clone());
        // While it exists, it is honored.
        assert_eq!(
            server.resolve_shell_cwd_checked(None).unwrap(),
            Some(dir.clone())
        );
        // Once deleted, resolution falls back rather than returning the dead dir.
        tmp.close().unwrap();
        let resolved = server.resolve_shell_cwd_checked(None).unwrap();
        assert_ne!(
            resolved,
            Some(dir),
            "must not resolve to the deleted session dir"
        );
        assert_eq!(resolved, None, "with no env dir, falls back to process cwd");

        if let Some(v) = saved {
            std::env::set_var("BIOROUTER_WORKING_DIR", v);
        }
    }

    /// #2 regression: a missing session dir falls THROUGH to a still-present
    /// BIOROUTER_WORKING_DIR before the process cwd.
    #[test]
    #[serial]
    fn shell_cwd_missing_session_dir_falls_back_to_env() {
        let saved = std::env::var("BIOROUTER_WORKING_DIR").ok();
        let env_dir = tempfile::tempdir().unwrap();
        std::env::set_var("BIOROUTER_WORKING_DIR", env_dir.path());

        let gone = tempfile::tempdir().unwrap();
        let gone_path = gone.path().to_path_buf();
        drop(gone);
        let server = DeveloperServer::new().with_working_dir(gone_path);
        assert_eq!(
            server.resolve_shell_cwd_checked(None).unwrap(),
            Some(env_dir.path().to_path_buf())
        );

        match saved {
            Some(v) => std::env::set_var("BIOROUTER_WORKING_DIR", v),
            None => std::env::remove_var("BIOROUTER_WORKING_DIR"),
        }
    }

    /// #2 regression: BIOROUTER_WORKING_DIR pointing at a missing dir warns and
    /// falls back to the process cwd instead of erroring.
    #[test]
    #[serial]
    fn shell_cwd_missing_env_dir_falls_back() {
        let saved = std::env::var("BIOROUTER_WORKING_DIR").ok();
        std::env::set_var("BIOROUTER_WORKING_DIR", "/no/such/env/dir/biorouter");
        let server = DeveloperServer::new();
        assert_eq!(server.resolve_shell_cwd_checked(None).unwrap(), None);

        match saved {
            Some(v) => std::env::set_var("BIOROUTER_WORKING_DIR", v),
            None => std::env::remove_var("BIOROUTER_WORKING_DIR"),
        }
    }

    /// #2 wiring: an actually-executed shell command runs in the session dir.
    #[test]
    #[serial]
    fn shell_executes_in_session_dir() {
        run_shell_test(|| async {
            let tmp = tempfile::tempdir().unwrap();
            // Resolve symlinks (macOS /var → /private/var) so `pwd` matches.
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let server = DeveloperServer::new().with_working_dir(dir.clone());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let command = if cfg!(windows) {
                "(Get-Location).Path"
            } else {
                "pwd"
            };
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: command.to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(4242),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await
                .expect("pwd should run");
            let text = result
                .content
                .iter()
                .find_map(|c| c.as_text())
                .expect("shell output has text")
                .text
                .clone();
            let expected_dir = dir
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .replace('\\', "/")
                .to_ascii_lowercase();
            let comparable_text = text.replace('\\', "/").to_ascii_lowercase();
            assert!(
                comparable_text.contains(&expected_dir),
                "pwd should report the session dir {}, got: {text}",
                dir.display()
            );

            cleanup_test_service(running_service, peer);
        });
    }

    /// #2 wiring: when the session dir has been deleted, the shell still runs
    /// (falling back to the process cwd) instead of failing to spawn.
    #[test]
    #[serial]
    fn shell_survives_deleted_session_dir() {
        run_shell_test(|| async {
            let saved = std::env::var("BIOROUTER_WORKING_DIR").ok();
            std::env::remove_var("BIOROUTER_WORKING_DIR");

            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().to_path_buf();
            drop(tmp);
            let server = DeveloperServer::new().with_working_dir(dir);
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: "pwd".to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(4343),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;
            assert!(
                result.is_ok(),
                "shell must keep working after the session dir disappears: {result:?}"
            );

            cleanup_test_service(running_service, peer);
            if let Some(v) = saved {
                std::env::set_var("BIOROUTER_WORKING_DIR", v);
            }
        });
    }

    /// #2: the text_editor path jail follows the session working directory too,
    /// so file edits and shell commands agree on where "here" is.
    #[test]
    fn editor_path_jail_uses_session_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let server = DeveloperServer::new().with_working_dir(tmp.path().to_path_buf());
        // A (not-yet-existing) path inside the session dir resolves.
        assert!(server
            .resolve_path(tmp.path().join("new.txt").to_str().unwrap())
            .is_ok());
        // A path outside the session dir is rejected by the jail.
        assert!(server.resolve_path("/etc/hosts").is_err());
    }

    #[test]
    fn path_jail_cannot_be_relaxed_outside_the_working_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let server = DeveloperServer::new().with_working_dir(tmp.path().to_path_buf());
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("br-jail-relax-probe.md");
        let target_str = target.to_str().unwrap();

        assert!(
            server.resolve_path_jailed(target_str).is_err(),
            "an outside-working-dir path must always be rejected"
        );
    }

    #[tokio::test]
    async fn installed_skill_files_are_readable_but_not_writable_outside_the_project() {
        let project = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        let script = skills.path().join("example/scripts/install_deps.sh");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, "echo installed\n").unwrap();
        let mut server = DeveloperServer::new().with_working_dir(project.path().to_path_buf());
        server.skill_read_root = Some(skills.path().canonicalize().unwrap());
        server.skill_filesystem = Some(Arc::new(BoundedFs::open(skills.path()).unwrap()));

        let params = |command: &str| {
            Parameters(TextEditorParams {
                path: script.to_string_lossy().into_owned(),
                command: command.to_string(),
                file_text: Some("changed".to_string()),
                diff: None,
                view_range: None,
                old_str: Some("installed".to_string()),
                new_str: Some("changed".to_string()),
                insert_line: Some(1),
            })
        };
        let result = server.text_editor(params("view")).await.unwrap();
        assert!(view_result_model_text(&result).contains("echo installed"));
        for command in ["write", "str_replace", "insert", "undo_edit"] {
            let err = server.text_editor(params(command)).await.unwrap_err();
            assert!(err.message.contains("outside the working directory"));
        }
        assert_eq!(std::fs::read_to_string(script).unwrap(), "echo installed\n");
        assert!(server
            .resolve_path_scoped(project.path().parent().unwrap().to_str().unwrap(), true)
            .is_err());
    }

    #[test]
    fn installed_skill_reads_respect_secret_and_ignore_rules() {
        let project = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        std::fs::write(skills.path().join(".biorouterignore"), "private.txt\n").unwrap();
        let mut server = DeveloperServer::new().with_working_dir(project.path().to_path_buf());
        server.skill_read_root = Some(skills.path().canonicalize().unwrap());
        server.skill_filesystem = Some(Arc::new(BoundedFs::open(skills.path()).unwrap()));
        for name in [".env", "private.txt"] {
            let path = skills.path().join(name);
            std::fs::write(&path, "confidential").unwrap();
            assert!(server
                .resolve_path_scoped(path.to_str().unwrap(), true)
                .is_err());
        }
    }

    #[test]
    #[cfg(unix)]
    fn installed_skill_reads_do_not_follow_links_outside_the_skill_root() {
        let project = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("notes.txt");
        std::fs::write(&target, "outside").unwrap();
        let link = skills.path().join("notes.txt");
        std::os::unix::fs::symlink(target, &link).unwrap();
        let mut server = DeveloperServer::new().with_working_dir(project.path().to_path_buf());
        server.skill_read_root = Some(skills.path().canonicalize().unwrap());
        server.skill_filesystem = Some(Arc::new(BoundedFs::open(skills.path()).unwrap()));
        assert!(server
            .resolve_path_scoped(link.to_str().unwrap(), true)
            .is_err());
    }

    #[test]
    fn skills_installed_after_server_start_are_readable() {
        let project = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let skills = config.path().join("new-config/skills");
        let mut server = DeveloperServer::new().with_working_dir(project.path().to_path_buf());
        server.skill_read_root = DeveloperServer::bind_skill_read_root(&skills);
        server.skill_filesystem = None;
        server.skill_anchor = DeveloperServer::bind_skill_anchor(&skills);
        std::fs::create_dir_all(&skills).unwrap();
        let script = skills.join("SKILL.md");
        std::fs::write(&script, "Installed after the server started.").unwrap();
        assert!(server
            .resolve_path_scoped(script.to_str().unwrap(), true)
            .is_ok());
        assert!(server.resolve_path(script.to_str().unwrap()).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn a_late_skills_root_symlink_does_not_grant_reads_outside_the_pinned_scope() {
        let project = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let skills = config.path().join("skills");
        let mut server = DeveloperServer::new().with_working_dir(project.path().to_path_buf());
        server.skill_read_root = DeveloperServer::bind_skill_read_root(&skills);
        server.skill_filesystem = None;
        server.skill_anchor = DeveloperServer::bind_skill_anchor(&skills);
        std::fs::write(outside.path().join("notes.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(outside.path(), &skills).unwrap();
        assert!(server
            .resolve_path_scoped(skills.join("notes.txt").to_str().unwrap(), true)
            .is_err());
    }

    /// #2 regression, narrowed by #64: if the session dir is deleted, the editor
    /// jail must not blow up on a missing root — the #2 failure was an opaque
    /// "Failed to canonicalize working directory" INTERNAL_ERROR. That intent is
    /// kept: the caller gets a clean error that names the directory and says how
    /// to fix it.
    ///
    /// What #64 overturns is the *other* half of the original #2 fix, which made
    /// this resolve against the process cwd instead. That silently moved the
    /// jail base — the one value bounding every path these tools may touch —
    /// onto a directory nobody sanctioned, and the widening is asserted against
    /// directly in `editor_jail_is_not_widened_when_session_dir_disappears`. The
    /// shell keeps its fallback (see `shell_cwd_missing_session_dir_falls_back`):
    /// it is not jailed by this base, so running elsewhere grants nothing.
    #[test]
    #[serial]
    fn editor_path_jail_refuses_when_session_dir_missing() {
        let saved = std::env::var("BIOROUTER_WORKING_DIR").ok();
        std::env::remove_var("BIOROUTER_WORKING_DIR");

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        drop(tmp);
        let server = DeveloperServer::new().with_working_dir(dir.clone());
        let err = server.resolve_path_jailed("scratch.txt").expect_err(
            "a relative path has no base to resolve against once the session dir is gone",
        );

        if let Some(v) = saved {
            std::env::set_var("BIOROUTER_WORKING_DIR", v);
        }

        assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
        assert!(
            err.message.contains(&dir.display().to_string()),
            "the error must name the directory that vanished, got: {}",
            err.message
        );
        assert!(
            !err.message.contains("canonicalize"),
            "and must not surface as the opaque canonicalize failure #2 fixed, got: {}",
            err.message
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    #[serial]
    async fn text_editor_write_rejects_dangling_symlinks_without_widening_the_jail() {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let outside = fixture.path().join("outside");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let outside_file = outside.join("new.txt");
        let outside_dir = outside.join("missing-dir");
        symlink(&outside_file, workspace.join("file-link")).unwrap();
        symlink(&outside_dir, workspace.join("dir-link")).unwrap();
        let mut server = DeveloperServer::new().with_working_dir(workspace.clone());
        server.file_history = Arc::new(FileHistory::in_memory());
        let write = |path: &str| {
            Parameters(TextEditorParams {
                path: path.to_string(),
                command: "write".to_string(),
                view_range: None,
                file_text: Some("SYNTHETIC_AUDIT_CONTENT".to_string()),
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            })
        };

        for path in ["file-link", "dir-link/new.txt"] {
            let err = server.text_editor(write(path)).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
            assert!(err.message.contains("symbolic link"));
        }
        assert!(!outside_file.exists());
        assert!(!outside_dir.exists());

        server.text_editor(write("normal.txt")).await.unwrap();
        symlink(workspace.join("normal.txt"), workspace.join("valid-link")).unwrap();
        server.text_editor(write("valid-link")).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(workspace.join("normal.txt")).unwrap(),
            "SYNTHETIC_AUDIT_CONTENT\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    #[serial]
    async fn text_editor_diff_rejects_symlink_escapes_before_creating_directories() {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let outside = fixture.path().join("outside");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let outside_file = outside.join("new.txt");
        let outside_dir = outside.join("missing-dir");
        symlink(&outside_file, workspace.join("file-link")).unwrap();
        symlink(&outside_dir, workspace.join("dir-link")).unwrap();
        symlink(&outside, workspace.join("outside-link")).unwrap();
        let mut server = DeveloperServer::new().with_working_dir(workspace.clone());
        server.file_history = Arc::new(FileHistory::in_memory());
        let create_patch = |path: &str| {
            Parameters(TextEditorParams {
                path: ".".to_string(),
                command: "str_replace".to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: Some(format!(
                    "--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+SYNTHETIC_AUDIT_CONTENT\n"
                )),
            })
        };

        for path in ["file-link", "dir-link/new.txt"] {
            let err = server.text_editor(create_patch(path)).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
            assert!(err.message.contains("symbolic link"));
        }
        assert!(!outside_file.exists());
        assert!(!outside_dir.exists());

        for path in [
            "outside-link/missing/new.txt",
            "workspace/outside-link/missing/new.txt",
        ] {
            let err = server.text_editor(create_patch(path)).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
            assert!(err.message.contains("authorized directory"));
            assert!(!outside.join("missing").exists());
        }

        for (path, actual) in [
            ("normal/nested/new.txt", "normal/nested/new.txt"),
            ("workspace/overlap/nested/new.txt", "overlap/nested/new.txt"),
        ] {
            server.text_editor(create_patch(path)).await.unwrap();
            assert_eq!(
                std::fs::read_to_string(workspace.join(actual)).unwrap(),
                "SYNTHETIC_AUDIT_CONTENT\n"
            );
        }
    }

    /// #64: the jail base is not re-rooted when the session working directory
    /// disappears. Every path the developer tools may touch is resolved relative
    /// to this base, so quietly substituting the process cwd — a *different*,
    /// usually much wider directory (`/` under the desktop app) — hands the tools
    /// everything the sanctioned base excluded, and does it under a justification
    /// ("don't panic") that has nothing to do with the boundary it moves.
    #[test]
    #[serial]
    #[cfg(not(windows))]
    fn editor_jail_is_not_widened_when_session_dir_disappears() {
        let saved_env = std::env::var("BIOROUTER_WORKING_DIR").ok();
        std::env::remove_var("BIOROUTER_WORKING_DIR");

        // The process sits in `outside`; the session is jailed to `session`.
        let outside = tempfile::tempdir().unwrap();
        let outside_path = std::fs::canonicalize(outside.path()).unwrap();
        let _cwd = CwdGuard::enter(&outside_path);

        let session = tempfile::tempdir().unwrap();
        let server = DeveloperServer::new().with_working_dir(session.path().to_path_buf());

        // A real file that lives in the process cwd but outside the session jail.
        let probe = outside_path.join("outside-the-jail.txt");
        std::fs::write(&probe, "not for the tools").unwrap();
        let probe_str = probe.to_str().unwrap().to_string();
        // Sanity: while the session dir exists the jail refuses it.
        assert!(
            server.resolve_path_jailed(&probe_str).is_err(),
            "sanity: a path outside the session dir must be refused"
        );

        // The session directory disappears mid-session.
        drop(session);

        let outcome = server.resolve_path_jailed(&probe_str);

        // The cwd is `CwdGuard`'s job now; only the env var is restored by hand.
        if let Some(v) = saved_env {
            std::env::set_var("BIOROUTER_WORKING_DIR", v);
        }

        let err = outcome.expect_err(
            "a path outside the session dir must stay refused after the session dir \
             disappears: the jail must not be re-rooted onto the process cwd",
        );
        assert!(
            err.message.contains("no longer exists"),
            "the refusal must name the real reason, got: {}",
            err.message
        );
    }

    /// #68, the related shape: the `SecretGuard` backing `.biorouterignore` is
    /// rooted at construction, before `with_working_dir` is called — so it used
    /// to keep the *process* cwd as its root for the whole session, and a
    /// project's own `.biorouterignore` was never read. Measured with this test
    /// against the pre-fix code: the file was readable through `text_editor`.
    ///
    /// Deliberately touches neither the process cwd nor the environment: the
    /// rule names a file no ambient ignore source mentions, so the assertion can
    /// only pass if the guard is rooted at the session directory.
    #[test]
    fn secret_guard_is_rerooted_onto_the_session_working_directory() {
        let session = tempfile::tempdir().unwrap();
        // A name matching none of DEFAULT_SECRET_PATTERNS, so only the project's
        // own ignore file can deny it.
        std::fs::write(
            session.path().join(".biorouterignore"),
            "proprietary-notes.md\n",
        )
        .unwrap();
        let denied = session.path().join("proprietary-notes.md");
        std::fs::write(&denied, "internal").unwrap();

        let unbound = DeveloperServer::new();
        assert!(
            !unbound.is_ignored(&denied),
            "sanity: with no session dir bound, the project's ignore file is not this \
             server's to read; otherwise the test proves nothing"
        );

        let server = DeveloperServer::new().with_working_dir(session.path().to_path_buf());
        assert!(
            server.is_ignored(&denied),
            "the session directory's .biorouterignore must be honoured once the server \
             is bound to it"
        );
    }

    /// H1 (QA-C) through the Developer server's own check — the second layer
    /// behind the dispatch scan, and the only one when this server is spawned
    /// on its own. The same rows and the same throwaway HOME as
    /// `secret_guard`'s table, resolved against the directory the command
    /// actually runs in. Never the operator's real credentials.
    #[test]
    fn h1_developer_shell_refuses_every_spelling_of_a_secret() {
        use crate::secret_guard::h1_fixtures::{h1_leaking_spellings, FakeHome};
        let fake = FakeHome::new();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        let leaked: Vec<String> = h1_leaking_spellings(&fake.home)
            .into_iter()
            .filter(|(_, command)| {
                server
                    .validate_shell_command_in(command, Some(&fake.project), &env)
                    .is_ok()
            })
            .map(|(name, command)| format!("  {name}: {command}"))
            .collect();
        assert!(
            leaked.is_empty(),
            "{} spelling(s) reached a secret through developer__shell:\n{}",
            leaked.len(),
            leaked.join("\n")
        );
    }

    #[test]
    fn h1_developer_shell_allows_ordinary_commands() {
        use crate::secret_guard::h1_fixtures::{h1_ordinary_commands, FakeHome};
        let fake = FakeHome::new();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        for command in h1_ordinary_commands(&fake.home) {
            assert!(
                server
                    .validate_shell_command_in(&command, Some(&fake.project), &env)
                    .is_ok(),
                "refused an ordinary command: {command}"
            );
        }
    }

    /// OP-P0-03a through the Developer server's own check: a `file:` URL given to a
    /// fetcher, `ps` with an environment option, `/proc/*/environ`, the credential store
    /// readers and the user-action key, with the same rows and fake HOME as `secret_guard`'s
    /// table.
    #[test]
    fn h1_developer_shell_refuses_op_p0_03a_commands() {
        use crate::secret_guard::h1_fixtures::{
            op_p0_03a_leaking_commands, op_p0_03a_round2_leaking_commands, FakeHome,
        };
        let fake = FakeHome::new().with_op_p0_03a_stores().with_fake_proc();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        let leaked: Vec<String> = op_p0_03a_leaking_commands(&fake)
            .into_iter()
            .chain(op_p0_03a_round2_leaking_commands(&fake))
            .filter(|(_, command)| {
                server
                    .validate_shell_command_in(command, Some(&fake.project), &env)
                    .is_ok()
            })
            .map(|(name, command)| format!("  {name}: {command}"))
            .collect();
        assert!(
            leaked.is_empty(),
            "{} command(s) reached a secret through developer__shell:\n{}",
            leaked.len(),
            leaked.join("\n")
        );
    }

    #[test]
    fn h1_developer_shell_allows_op_p0_03a_ordinary_commands() {
        use crate::secret_guard::h1_fixtures::{
            op_p0_03a_ordinary_commands, op_p0_03a_round2_ordinary_commands, FakeHome,
        };
        let fake = FakeHome::new().with_op_p0_03a_stores().with_fake_proc();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        for command in op_p0_03a_ordinary_commands(&fake)
            .into_iter()
            .chain(op_p0_03a_round2_ordinary_commands())
        {
            assert!(
                server
                    .validate_shell_command_in(&command, Some(&fake.project), &env)
                    .is_ok(),
                "refused an ordinary command: {command}"
            );
        }
    }

    /// OP-P0-03 through the Developer server's own check: recursive readers above each declared
    /// account store, and `main`'s secret readers given their arguments in a variable the shell
    /// splits, with the same rows and fake HOME as `secret_guard`'s table. Its invented declared
    /// rows reach this server's guard because `FakeHome::new` declares them with
    /// `declared::declare_credentials`, as a live load does.
    #[test]
    fn h1_developer_shell_refuses_op_p0_03_account_commands() {
        use crate::secret_guard::h1_fixtures::{account_leaking_commands, FakeHome};
        let fake = FakeHome::new().with_account_stores();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        let leaked: Vec<String> = account_leaking_commands()
            .into_iter()
            .filter(|(_, command)| {
                server
                    .validate_shell_command_in(command, Some(&fake.project), &env)
                    .is_ok()
            })
            .map(|(name, command)| format!("  {name}: {command}"))
            .collect();
        assert!(
            leaked.is_empty(),
            "{} command(s) reached an account store through developer__shell:\n{}",
            leaked.len(),
            leaked.join("\n")
        );
    }

    #[test]
    fn h1_developer_shell_allows_op_p0_03_account_ordinary_commands() {
        use crate::secret_guard::h1_fixtures::{account_ordinary_commands, FakeHome};
        let fake = FakeHome::new().with_account_stores();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        for command in account_ordinary_commands() {
            assert!(
                server
                    .validate_shell_command_in(&command, Some(&fake.project), &env)
                    .is_ok(),
                "refused an ordinary command: {command}"
            );
        }
    }

    /// The per-call `working_directory` is where the command runs, so it is
    /// where a relative path has to be resolved.
    #[test]
    fn h1_developer_shell_resolves_against_the_per_call_working_directory() {
        use crate::secret_guard::h1_fixtures::FakeHome;
        let fake = FakeHome::new();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        let aws = fake.home.join(".aws");
        assert!(
            server
                .validate_shell_command_in("cat credentials", Some(&aws), &fake.env())
                .is_err(),
            "`cat credentials` run inside the fake ~/.aws was allowed"
        );
    }

    /// The refusal is wired into `shell` itself, before anything is spawned.
    /// Absolute paths, so the process's own HOME is never consulted.
    #[test]
    fn h1_shell_tool_refuses_a_cd_spelling_before_running_it() {
        use crate::secret_guard::h1_fixtures::FakeHome;
        run_shell_test(|| async {
            let fake = FakeHome::new();
            let server = DeveloperServer::new().with_working_dir(fake.project.clone());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: format!("cd {}/.aws && head credentials", fake.home.display()),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;
            let refused = matches!(&result, Err(e) if e.code == ErrorCode::INTERNAL_ERROR);
            cleanup_test_service(running_service, peer);
            assert!(
                refused,
                "`cd <home>/.aws && head credentials` ran: {:?}",
                result.map(|r| r.content)
            );
        });
    }

    /// Wave 1e through the Developer shell: every desktop row is refused by its own check, every
    /// ordinary row is let through, and the refusal reaches the model from the `shell` tool, in
    /// the foreground and as a background job, before anything is spawned. The tool is called
    /// only with a program that is not installed on a test host, so nothing could act on the
    /// desktop even if the check failed.
    #[test]
    fn desktop_developer_shell_refuses_and_allows() {
        use crate::secret_guard::h1_fixtures::{
            desktop_ordinary_commands, desktop_refused_commands, FakeHome,
        };
        let fake = FakeHome::new().with_desktop_scripts();
        let env = fake.env();
        let server = DeveloperServer::new().with_working_dir(fake.project.clone());
        let here = cfg!(windows);
        for (id, command, hosts) in desktop_refused_commands() {
            if !hosts.asserted_on(here) {
                continue;
            }
            let refusal = server
                .validate_shell_command_in(&command, Some(&fake.project), &env)
                .expect_err(id);
            assert!(
                refusal.message.contains("captures the screen"),
                "{id}: {}",
                refusal.message
            );
        }
        for (id, command, hosts) in desktop_ordinary_commands() {
            if hosts.asserted_on(here) {
                assert!(
                    server
                        .validate_shell_command_in(&command, Some(&fake.project), &env)
                        .is_ok(),
                    "{id}: {command}"
                );
            }
        }

        run_shell_test(|| async {
            for background in [None, Some(true)] {
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();
                let result = server
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command: "nircmd savescreenshot s.png".to_string(),
                            background,
                            timeout_secs: None,
                            label: None,
                        }),
                        RequestContext {
                            ct: Default::default(),
                            id: NumberOrString::Number(1),
                            meta: Default::default(),
                            extensions: Default::default(),
                            peer: peer.clone(),
                        },
                    )
                    .await;
                cleanup_test_service(running_service, peer);
                match result {
                    Err(e) => assert!(
                        e.code == ErrorCode::INTERNAL_ERROR
                            && e.message.contains("captures the screen"),
                        "background {background:?}: {e:?}"
                    ),
                    Ok(r) => panic!(
                        "background {background:?}: the command ran: {:?}",
                        r.content
                    ),
                }
            }
        });
    }

    /// #68: pinning the canonical base must not reject a base that is *itself*
    /// reached through a symlink and simply stays put. Every macOS temp
    /// directory is one (`/var/…` → `/private/var/…`), and so is many a user's
    /// project directory, so a pin that compared the bound path against its own
    /// resolved form would refuse ordinary work on this platform.
    #[test]
    fn editor_jail_accepts_a_stable_symlinked_base() {
        let real = tempfile::tempdir().unwrap();
        let real_path = std::fs::canonicalize(real.path()).unwrap();
        let link_root = tempfile::tempdir().unwrap();
        let link = std::fs::canonicalize(link_root.path())
            .unwrap()
            .join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real_path, &link).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir(&real_path, &link).is_err() {
            return; // creating symlinks needs a privilege we may not have
        }

        // Bound by its symlinked name, exactly as a folder picker would hand it
        // over — and never re-pointed.
        let server = DeveloperServer::new().with_working_dir(link.clone());
        let inside = link.join("notes.txt");
        server
            .resolve_path_jailed(inside.to_str().unwrap())
            .expect("a stable symlinked base must keep resolving its own files");
        server
            .resolve_path_jailed("notes.txt")
            .expect("and relative paths against it");
    }

    /// #68: the second base substitution, the one #64 left standing. When the
    /// session directory is a *subdirectory* of `BIOROUTER_WORKING_DIR`, deleting
    /// it used to hand the jail to the env base — widening it to the parent, so a
    /// sibling file the jail refused a moment earlier became reachable.
    ///
    /// Both values are app-sanctioned, so this is not an escape to an arbitrary
    /// path; it is still a base *substitution*, and the base is the one value
    /// bounding every path these tools may touch. The jail now requires the
    /// directory it was actually given, and refuses instead of moving.
    #[test]
    #[serial]
    #[cfg(not(windows))]
    fn editor_jail_is_not_widened_to_the_env_base_when_session_dir_disappears() {
        let saved_env = std::env::var("BIOROUTER_WORKING_DIR").ok();

        // The env base is the *parent*; the session works in a subdirectory of
        // it. This is the shape that widens: the two do not vanish together.
        let env_base = tempfile::tempdir().unwrap();
        let env_path = std::fs::canonicalize(env_base.path()).unwrap();
        std::env::set_var("BIOROUTER_WORKING_DIR", &env_path);

        let session_path = env_path.join("session");
        std::fs::create_dir(&session_path).unwrap();
        let server = DeveloperServer::new().with_working_dir(session_path.clone());

        // A real file inside the env base but outside the session jail.
        let probe = env_path.join("sibling.txt");
        std::fs::write(&probe, "not for the tools").unwrap();
        let probe_str = probe.to_str().unwrap().to_string();
        assert!(
            server.resolve_path_jailed(&probe_str).is_err(),
            "sanity: a sibling of the session dir must be refused while it exists"
        );

        // The session subdirectory disappears; the env base survives.
        std::fs::remove_dir_all(&session_path).unwrap();
        assert!(env_path.is_dir(), "the env base must still exist");

        let outcome = server.resolve_path_jailed(&probe_str);

        // This test never moves the process cwd, so only the env var needs
        // restoring before the assertions can unwind.
        match saved_env {
            Some(v) => std::env::set_var("BIOROUTER_WORKING_DIR", v),
            None => std::env::remove_var("BIOROUTER_WORKING_DIR"),
        }

        let err = outcome.expect_err(
            "a path outside the session dir must stay refused after the session dir \
             disappears: the jail must not widen to BIOROUTER_WORKING_DIR",
        );
        assert!(
            err.message.contains("no longer exists"),
            "the refusal must name the real reason, got: {}",
            err.message
        );
        assert!(
            err.message.contains(&session_path.display().to_string()),
            "and must name the directory that vanished, got: {}",
            err.message
        );
    }

    /// #64: `effective_cwd` used to `expect()` the process working directory, so
    /// in `biorouter session` — where the process cwd *is* the session cwd —
    /// deleting the directory you started in panicked the whole process on the
    /// next tool call. The tool call must fail; the process must not.
    ///
    /// ⚠ **Unix only, because the precondition does not exist on Windows.**
    /// That is a statement about Windows, not about this test being awkward
    /// there. Two independent reasons, either one sufficient:
    ///
    /// 1. A Windows process holds an open handle to its own current directory,
    ///    opened without `FILE_SHARE_DELETE`, so the `drop(tmp)` below cannot
    ///    remove it: `TempDir::drop` swallows the sharing violation and the
    ///    directory is still there when the assertions run. On windows-latest
    ///    the call therefore *succeeded*, resolving to
    ///    `…\Temp\.tmpXXXX\scratch.txt`, and the `expect_err` failed.
    /// 2. Even if it could vanish, `std::env::current_dir()` on Windows is
    ///    `GetCurrentDirectoryW`, which reads the path string out of the PEB
    ///    and never touches the filesystem. It returns the stale path rather
    ///    than an error, so the `Err` arm of `effective_cwd` that this test
    ///    exists to reach is not reachable from a Windows kernel at all.
    ///
    /// So this is not lost Windows coverage of a behaviour that has one: the
    /// behaviour is the Unix one. What Windows *does* have, a bound base that
    /// no longer exists, is the first arm of `effective_cwd`, and
    /// `get_info_reports_a_missing_working_directory` below covers it on every
    /// platform.
    #[cfg(unix)]
    #[test]
    #[serial]
    fn resolve_path_errors_instead_of_panicking_when_process_cwd_is_gone() {
        let saved_env = std::env::var("BIOROUTER_WORKING_DIR").ok();
        std::env::remove_var("BIOROUTER_WORKING_DIR");

        // No session working directory: the process cwd is the intended base.
        // This test is the one that genuinely *wants* the process standing on a
        // deleted directory, so `CwdGuard` earning its keep here — restoring on
        // unwind, not at a line the assertions jump over — is the whole point.
        let server = DeveloperServer::new();
        let tmp = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(tmp.path());
        drop(tmp);

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            server.resolve_path_jailed("scratch.txt")
        }));

        if let Some(v) = saved_env {
            std::env::set_var("BIOROUTER_WORKING_DIR", v);
        }

        let resolved =
            outcome.expect("a vanished working directory must not panic the whole process");
        let err = resolved.expect_err("with no base to resolve against, the call must fail");
        assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
        assert!(
            err.message.contains("working directory"),
            "the error must say what is missing, got: {}",
            err.message
        );
    }

    /// #64, the sibling site: `get_info` runs during `initialize` and carried
    /// the same `expect()`. It now reads the one base helper, so it reports the
    /// missing directory rather than panicking — and, because that helper is the
    /// jail base, the instructions can no longer advertise a directory the tools
    /// would refuse to work in.
    #[test]
    #[serial]
    fn get_info_reports_a_missing_working_directory() {
        let saved = std::env::var("BIOROUTER_WORKING_DIR").ok();
        std::env::remove_var("BIOROUTER_WORKING_DIR");

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        drop(tmp);
        let server = DeveloperServer::new().with_working_dir(dir.clone());

        let instructions = server.get_info().instructions.unwrap_or_default();

        if let Some(v) = saved {
            std::env::set_var("BIOROUTER_WORKING_DIR", v);
        }

        assert!(
            instructions.contains("current directory: unavailable"),
            "the instructions must say the working directory is gone, got: {instructions}"
        );
        assert!(
            !instructions.contains(&dir.display().to_string()),
            "and must not advertise the directory that no longer exists"
        );
    }

    /// The instructions `get_info` reports for a server over a fresh folder.
    fn instructions_in_a_fresh_folder() -> String {
        let tmp = tempfile::tempdir().unwrap();
        DeveloperServer::new()
            .with_working_dir(tmp.path().to_path_buf())
            .get_info()
            .instructions
            .unwrap_or_default()
    }

    /// Each kind's shell text teaches that shell's syntax only, and chaining is
    /// said once, on the `shell:` line: Windows PowerShell 5.1 has no `&&`,
    /// PowerShell gets no cmd syntax, cmd gets no PowerShell, and a Unix shell
    /// the code does not know gets no chaining advice at all.
    #[test]
    fn shell_guidance_names_each_kind_and_its_chaining() {
        for kind in ShellKind::ALL {
            let fact = kind.fact_line("/bin/example");
            let guidance = shell_guidance(kind);
            assert!(
                !guidance.contains("&&"),
                "{kind:?}: chaining is the fact line's to say:\n{guidance}"
            );
            match kind {
                ShellKind::WindowsPowerShell51 => assert!(
                    fact.contains("not '&&'") && !fact.contains("chain with '&&'"),
                    "{fact}"
                ),
                ShellKind::PowerShell7 | ShellKind::Cmd | ShellKind::Posix => {
                    assert!(fact.contains("chain with '&&'"), "{kind:?}: {fact}")
                }
                ShellKind::OtherUnix => {
                    assert_eq!(fact, "shell: /bin/example", "no chaining advice unchecked")
                }
            }
            let (must, must_not): (&[&str], &[&str]) = match kind {
                ShellKind::PowerShell7 | ShellKind::WindowsPowerShell51 => (
                    &["Get-ChildItem", "Select-String"],
                    &["dir /s", "findstr", "activate.bat", "tail"],
                ),
                ShellKind::Cmd => (
                    &["dir /s /b", "findstr", r#"rg "class Example""#],
                    &["Get-ChildItem", "Select-String", "Activate.ps1", "rg '"],
                ),
                ShellKind::Posix | ShellKind::OtherUnix => (
                    &["rg --files"],
                    &["Get-ChildItem", "Select-String", "dir /s", "findstr"],
                ),
            };
            for word in must {
                assert!(
                    guidance.contains(word),
                    "{kind:?} lacks {word}:\n{guidance}"
                );
            }
            for word in must_not {
                assert!(
                    !guidance.contains(word),
                    "{kind:?} teaches {word}, another shell's syntax:\n{guidance}"
                );
            }
        }
    }

    #[test]
    fn unix_kind_follows_the_shell_file_name() {
        for shell in [
            "/bin/bash",
            "/bin/zsh",
            "/usr/local/bin/fish",
            "/bin/sh",
            "/usr/bin/dash",
            "/bin/ksh",
            "bash",
        ] {
            assert_eq!(ShellKind::of_unix_shell(shell), ShellKind::Posix, "{shell}");
        }
        for shell in ["/usr/bin/nu", "/usr/bin/xonsh", "/opt/bash5"] {
            assert_eq!(
                ShellKind::of_unix_shell(shell),
                ShellKind::OtherUnix,
                "{shell}"
            );
        }
    }

    /// The fact line names its kind and the kind can be read back, so a reader
    /// of the prompt (the first-request budget) finds the guidance it carries.
    #[test]
    fn the_fact_line_names_its_kind_and_back() {
        for kind in ShellKind::ALL {
            let fact = kind.fact_line("/usr/bin/example");
            assert!(fact.starts_with("shell: "), "{fact}");
            assert_eq!(ShellKind::from_fact_line(&fact), Some(kind), "{fact}");
        }
        assert_eq!(ShellKind::from_fact_line("operating system: macos"), None);
    }

    /// The `shell:` line names the shell `ShellConfig` runs. It used to read
    /// `SHELL` itself and fall back to `/bin/sh`, while the runner fell back to
    /// `bash`, so with `SHELL` unset the text named a shell that never ran.
    #[cfg(unix)]
    #[test]
    #[serial]
    fn the_shell_line_names_what_runs() {
        let saved = std::env::var_os("SHELL");
        std::env::remove_var("SHELL");
        let instructions = instructions_in_a_fresh_folder();
        let runs = ShellConfig::default().executable;
        if let Some(value) = saved {
            std::env::set_var("SHELL", value);
        }
        let line = instructions
            .lines()
            .find(|line| line.starts_with("shell:"))
            .expect("the instructions carry a shell: line");
        assert!(
            line == format!("shell: {runs}") || line.starts_with(&format!("shell: {runs};")),
            "the shell: line {line:?} must name the shell that runs, {runs:?}"
        );
    }

    /// The text names the kind this process detected: its `shell:` line reads
    /// back as that kind, and every line of that kind's guidance is in it.
    #[test]
    #[serial]
    fn detected_kind_matches_the_text() {
        let instructions = instructions_in_a_fresh_folder();
        let kind = shell_kind();
        let line = instructions
            .lines()
            .find(|line| line.starts_with("shell:"))
            .expect("the instructions carry a shell: line on every OS");
        assert_eq!(ShellKind::from_fact_line(line), Some(kind), "{line}");
        for wanted in shell_guidance(kind)
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            assert!(
                instructions.lines().any(|line| line == wanted),
                "{kind:?}: the instructions lack {wanted:?}"
            );
        }
        let runs = ShellConfig::default().executable;
        #[cfg(windows)]
        let runs = runs.to_lowercase();
        #[cfg(windows)]
        match kind {
            ShellKind::PowerShell7 => assert!(runs.ends_with("pwsh.exe"), "{runs}"),
            ShellKind::WindowsPowerShell51 => assert!(runs.ends_with("powershell.exe"), "{runs}"),
            ShellKind::Cmd => assert_eq!(runs, "cmd"),
            other => panic!("a Unix kind on Windows: {other:?}"),
        }
        #[cfg(not(windows))]
        assert_eq!(kind, ShellKind::of_unix_shell(&runs), "{runs}");
    }

    /// Every operating system's text carries the `shell:` line it is given.
    /// Windows used to say "PowerShell or CMD" and carry no line at all.
    #[test]
    fn every_os_carries_the_shell_line() {
        for (os, kind) in [
            ("windows", ShellKind::WindowsPowerShell51),
            ("windows", ShellKind::Cmd),
            ("macos", ShellKind::Posix),
            ("linux", ShellKind::OtherUnix),
        ] {
            let fact = kind.fact_line("/bin/example");
            let text = base_instructions(os, "/work", &fact, false);
            assert!(text.lines().any(|line| line == fact), "{os}: {text}");
            assert!(!text.contains("PowerShell or CMD"), "{os}: {text}");
        }
    }

    /// Background jobs work in every shell, and what the model reads about them
    /// is the shell and job tools' own descriptions, which go out with the
    /// tools on every operating system. The instructions never repeat it.
    #[test]
    fn background_advice_lives_in_the_tool_descriptions_only() {
        let tools = DeveloperServer::tool_router().list_all();
        let description = |name: &str| {
            tools
                .iter()
                .find(|tool| tool.name == name)
                .and_then(|tool| tool.description.as_deref())
                .unwrap_or_default()
                .to_string()
        };
        let shell = description("shell");
        assert!(shell.contains("set background=true"), "{shell}");
        assert!(shell.contains("job_id"), "{shell}");
        assert!(!shell.contains("shell_status and shell_kill"), "{shell}");
        assert!(shell.contains("wall-clock budget"), "{shell}");
        assert!(
            description("shell_status").contains("BLOCK until it exits"),
            "shell_status says how to wait"
        );
        for kind in ShellKind::ALL {
            let text = shell_tool_instructions(kind);
            for owned in [
                "background=true",
                "job_id",
                "shell_status",
                "shell_kill",
                "wall-clock",
            ] {
                assert!(
                    !text.contains(owned),
                    "{kind:?}: the instructions repeat {owned:?}, which the tool descriptions say: {text}"
                );
            }
        }
    }

    /// Words, lower-cased, with the punctuation at either end of each taken off,
    /// so a repeat is found whatever wraps or ends it.
    fn words(text: &str) -> Vec<String> {
        text.split_whitespace()
            .map(|word| {
                word.trim_matches(|c: char| !c.is_alphanumeric() && c != '`' && c != '_')
                    .to_lowercase()
            })
            .filter(|word| !word.is_empty())
            .collect()
    }

    /// Every run of [`REPEAT_WORDS`] consecutive words in `text`.
    fn runs(text: &str) -> Vec<String> {
        let words = words(text);
        words
            .windows(REPEAT_WORDS)
            .map(|window| window.join(" "))
            .collect()
    }

    /// The shortest run of words that counts as saying something twice. Two
    /// sentences that differ only after their first seven words, such as the
    /// editor's two `str_replace` sentences, are not a repeat.
    const REPEAT_WORDS: usize = 8;

    /// Each thing the Developer text says, it says once: no run of words
    /// appears twice in the instructions, nor in the instructions and a
    /// Developer tool's own description. Checked for every operating system
    /// and every kind of shell it can run, from the pure parts of the text.
    #[test]
    fn the_developer_text_says_each_thing_once() {
        let tools = DeveloperServer::tool_router().list_all();
        let described: std::collections::HashSet<String> = tools
            .iter()
            .filter_map(|tool| tool.description.as_deref())
            .flat_map(runs)
            .collect();
        for (os, kinds) in [
            (
                "windows",
                &[
                    ShellKind::PowerShell7,
                    ShellKind::WindowsPowerShell51,
                    ShellKind::Cmd,
                ][..],
            ),
            ("macos", &[ShellKind::Posix, ShellKind::OtherUnix][..]),
            ("linux", &[ShellKind::Posix, ShellKind::OtherUnix][..]),
        ] {
            for kind in kinds {
                let text = format!(
                    "{}\n{}",
                    base_instructions(os, "/work", &kind.fact_line("/bin/sh"), false),
                    shell_tool_instructions(*kind)
                );
                let mut seen = std::collections::HashSet::new();
                for run in runs(&text) {
                    assert!(
                        seen.insert(run.clone()),
                        "{os} {kind:?}: the instructions say {run:?} twice:\n{text}"
                    );
                    assert!(
                        !described.contains(&run),
                        "{os} {kind:?}: the instructions repeat a tool description, {run:?}:\n{text}"
                    );
                }
                // The same advice in other words: which tool reads a file is
                // said once, in the opening, never again in the shell section.
                let shell_section = shell_tool_instructions(*kind);
                assert!(
                    !shell_section.contains("text_editor"),
                    "{os} {kind:?}: {shell_section}"
                );
                assert!(
                    !shell_section.contains("code-execution"),
                    "{os} {kind:?}: {shell_section}"
                );
            }
        }
        // The whole text this machine sends, the editor's block included.
        let instructions = create_test_server()
            .get_info()
            .instructions
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        for run in runs(&instructions) {
            assert!(
                seen.insert(run.clone()),
                "the instructions say {run:?} twice:\n{instructions}"
            );
            assert!(
                !described.contains(&run),
                "the instructions repeat a tool description, {run:?}:\n{instructions}"
            );
        }
    }

    /// The shell tool's own description and schema go out with every request
    /// and cannot know the shell, so they name no shell's syntax.
    #[test]
    fn the_shell_tool_description_does_not_hard_code_and_and() {
        let tools = DeveloperServer::tool_router().list_all();
        let shell = tools.iter().find(|tool| tool.name == "shell").unwrap();
        let description = shell.description.as_deref().unwrap_or_default();
        let schema = serde_json::to_string(&shell.input_schema).unwrap();
        for text in [description, schema.as_str()] {
            assert!(!text.contains("&&"), "{text}");
            assert!(!text.contains("`tail`"), "{text}");
        }
    }

    /// Enough for `git` on a very loaded computer.
    const GIT_TEST_LIMIT: Duration = Duration::from_secs(60);

    fn run_git(folder: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(folder)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    /// The system prompt's rule is to commit only when the user asks, so the git
    /// block keeps the branch and the destructive-git rule and asks for no
    /// commit.
    #[test]
    fn no_commit_mandate_in_the_git_block() {
        let repo = tempfile::tempdir().unwrap();
        run_git(repo.path(), &["init", "-q"]);
        let block = git_context_block(repo.path(), GIT_TEST_LIMIT);
        assert!(
            block.contains("Version control (this directory is a git repository)"),
            "{block}"
        );
        assert!(block.contains("Never run history-rewriting"), "{block}");
        for line in block.lines() {
            let line = line.trim_start();
            assert!(
                line.starts_with("- git:") || !line.contains("commit"),
                "the git block asks for a commit: {line}"
            );
        }
    }

    /// The git lines word for word, in a clean repository and with a list of changes longer than
    /// a pipe holds, and none at all outside a repository or once the time is up. Asking must not
    /// write the repository's index: a `git` ended while it does leaves `index.lock` behind.
    #[test]
    fn the_git_block_says_the_branch_and_the_changes_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let repo = folder.path();
        assert_eq!(git_context_block(repo, GIT_TEST_LIMIT), "");

        run_git(repo, &["init", "-q"]);
        run_git(repo, &["symbolic-ref", "HEAD", "refs/heads/work"]);
        let tracked = repo.join("tracked.txt");
        std::fs::write(&tracked, "one\n").unwrap();
        run_git(repo, &["add", "tracked.txt"]);
        run_git(repo, &["commit", "-q", "-m", "one"]);
        let block = |changes: &str| {
            format!(
                "\nVersion control (this directory is a git repository):\n\
                 - git: branch work, {changes}\n\
                 - Never run history-rewriting or destructive git commands (`git reset --hard`,\n  \
                 `git push --force`, `git clean -fd`, `git rebase`, branch deletion) unless the\n  \
                 user explicitly asks for them.\n"
            )
        };
        assert_eq!(git_context_block(repo, GIT_TEST_LIMIT), block("clean"));

        // The same contents at another time: `git status` alone would write the index again.
        let earlier = std::time::SystemTime::now() - Duration::from_secs(3600);
        let file = std::fs::File::options().write(true).open(&tracked).unwrap();
        file.set_modified(earlier).unwrap();
        drop(file);
        let index = std::fs::read(repo.join(".git/index")).unwrap();
        for n in 0..1500 {
            std::fs::write(repo.join(format!("{n:0>60}")), "").unwrap();
        }
        assert_eq!(
            git_context_block(repo, GIT_TEST_LIMIT),
            block("1500 uncommitted change(s)")
        );
        assert!(
            std::fs::read(repo.join(".git/index")).unwrap() == index,
            "reading the changes wrote the repository's index"
        );
        assert_eq!(git_context_block(repo, Duration::ZERO), "");
    }

    /// The Developer text mentions no window or screen tools; it has none.
    #[test]
    fn no_window_or_screen_tools_sentence() {
        for os in ["windows", "macos", "linux"] {
            let text = base_instructions(os, "/work", "shell: /bin/bash", false);
            assert!(!text.contains("windows/screen"), "{os}: {text}");
            assert!(!text.contains("visual debugging"), "{os}: {text}");
        }
    }

    /// Creates a test transport using in-memory streams instead of stdio
    /// This avoids the hanging issues caused by multiple tests competing for stdio
    fn create_test_transport() -> impl rmcp::transport::IntoTransport<
        RoleServer,
        std::io::Error,
        rmcp::transport::async_rw::TransportAdapterAsyncCombinedRW,
    > {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let mut buffer = [0_u8; 8192];
            while client.read(&mut buffer).await.unwrap_or(0) != 0 {}
        });
        server
    }

    /// Helper function to run shell tests with proper runtime management
    /// This ensures clean shutdown and prevents hanging tests
    fn run_shell_test<F, Fut, T>(test_fn: F) -> T
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        // Create a separate runtime for this test to ensure clean shutdown
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(test_fn());

        // Force shutdown the runtime to kill ALL spawned tasks
        // This terminates the fire-and-forget tasks that rmcp doesn't track
        rt.shutdown_timeout(std::time::Duration::from_millis(100));

        // Return the test result
        result
    }

    /// Helper function to clean up test services and prevent hanging tests
    /// This should be called at the end of tests that create running services
    fn cleanup_test_service(
        running_service: rmcp::service::RunningService<RoleServer, DeveloperServer>,
        peer: rmcp::service::Peer<RoleServer>,
    ) {
        let cancellation_token = running_service.cancellation_token();
        cancellation_token.cancel();
        drop(peer);
        drop(running_service);
    }

    #[test]
    #[serial]
    fn test_shell_missing_parameters() {
        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // Test directly on the server instead of using peer.call_tool
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: "".to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;

            assert!(result.is_err());
            let err = result.err().unwrap();
            assert_eq!(err.code, ErrorCode::INVALID_PARAMS);

            // Force cleanup before runtime shutdown
            cleanup_test_service(running_service, peer);
        });
    }

    #[test]
    #[serial]
    #[cfg(windows)]
    fn test_windows_specific_commands() {
        run_shell_test(|| async {
            let temp_dir = tempfile::tempdir().unwrap();

            let server = create_test_server().with_working_dir(temp_dir.path().to_path_buf());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let shell_params = Parameters(ShellParams {
                working_directory: None,
                command: "Get-ChildItem | Out-Null; Write-Output biorouter-windows-shell-ok"
                    .to_string(),
                background: None,
                timeout_secs: None,
                label: None,
            });

            let result = server
                .shell(
                    shell_params,
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await
                .expect("PowerShell command should run");
            assert!(result.content.iter().any(|content| {
                content
                    .as_text()
                    .is_some_and(|text| text.text.contains("biorouter-windows-shell-ok"))
            }));

            let allowed_dir = temp_dir.path().join("windows-path-test");
            std::fs::create_dir(&allowed_dir).unwrap();
            assert_eq!(
                server
                    .resolve_path(allowed_dir.to_str().unwrap())
                    .expect("an absolute Windows path inside the working directory should resolve"),
                allowed_dir
            );

            let system_dir = r"C:\Windows\System32";
            if Path::new(system_dir).exists() {
                let error = server
                    .resolve_path(system_dir)
                    .expect_err("a path outside the working directory must remain jailed");
                assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            }

            // Force cleanup before runtime shutdown
            cleanup_test_service(running_service, peer);
        });
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_size_limits() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());
        let server = create_test_server();

        // Test file size limit
        {
            let large_file_path = temp_dir.path().join("large.txt");

            // Create a file larger than 2MB
            let content = "x".repeat(3 * 1024 * 1024); // 3MB
            fs::write(&large_file_path, content).unwrap();

            let view_params = Parameters(TextEditorParams {
                path: large_file_path.to_str().unwrap().to_string(),
                command: "view".to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            });

            let result = server.text_editor(view_params).await;

            assert!(result.is_err());
            let err = result.err().unwrap();
            assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
            assert!(err.to_string().contains("too large"));
        }

        // Test character count limit
        {
            let many_chars_path = temp_dir.path().join("many_chars.txt");

            // This is above MAX_FILE_SIZE
            let content = "x".repeat(500_000);
            fs::write(&many_chars_path, content).unwrap();

            let view_params = Parameters(TextEditorParams {
                path: many_chars_path.to_str().unwrap().to_string(),
                command: "view".to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            });

            let result = server.text_editor(view_params).await;

            assert!(result.is_err());
            let err = result.err().unwrap();
            assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
            assert!(err.to_string().contains("is too large"));
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_write_and_view_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a new file
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("Hello, world!".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // View the file
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let view_result = server.text_editor(view_params).await.unwrap();

        assert!(!view_result.content.is_empty());
        let user_content = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();
        assert!(user_content.text.contains("Hello, world!"));
    }

    /// BR-44: a whole-file `write` snapshots the previous content, so an
    /// overwrite is undoable — not just `str_replace`/`insert`/diff edits.
    #[tokio::test]
    #[serial]
    async fn test_write_then_undo_restores_previous_content() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("doc.txt");
        let file_path_str = file_path.to_str().unwrap().to_string();
        let _cwd = CwdGuard::enter(temp_dir.path());
        let server = create_test_server();

        let write = |text: &str| {
            Parameters(TextEditorParams {
                path: file_path_str.clone(),
                command: "write".to_string(),
                view_range: None,
                file_text: Some(text.to_string()),
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            })
        };

        server.text_editor(write("v1\n")).await.unwrap();
        server.text_editor(write("v2\n")).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            normalize_line_endings("v2\n")
        );

        let undo = Parameters(TextEditorParams {
            path: file_path_str.clone(),
            command: "undo_edit".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });
        server.text_editor(undo).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            normalize_line_endings("v1\n")
        );
    }

    /// BR-44: a `shell` redirect target is pre-snapshotted, so `undo_edit`
    /// reverts shell-driven writes back to their pre-command content.
    #[tokio::test]
    #[serial]
    async fn test_shell_redirect_snapshot_enables_undo() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());
        let out = temp_dir.path().join("out.txt");
        std::fs::write(&out, "before\n").unwrap();
        let server = create_test_server();

        // The shell tool snapshots redirect targets before running the command.
        server.snapshot_shell_redirect_targets("echo more >> out.txt", Some(temp_dir.path()));
        // Simulate the append the shell command would perform.
        std::fs::write(&out, "before\nmore\n").unwrap();

        super::super::text_editor::text_editor_undo(&out, &server.file_history)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "before\n");
    }

    #[cfg(windows)]
    #[test]
    fn redirect_snapshots_stay_inside_the_windows_working_directory() {
        let base = Path::new(r"C:\workspace");

        for inside in [
            r"logs\out.txt",
            r"C:\workspace\logs\out.txt",
            "C:/workspace/out.txt",
        ] {
            assert!(
                redirect_target_within_base(base, inside).is_some(),
                "expected an in-tree target: {inside}"
            );
        }
        for outside in [
            r"C:\outside\out.txt",
            "C:/outside/out.txt",
            r"\outside\out.txt",
            r"\\server\share\out.txt",
            r"C:\workspace-sibling\out.txt",
        ] {
            assert!(
                redirect_target_within_base(base, outside).is_none(),
                "expected an out-of-tree target: {outside}"
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_str_replace() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a new file
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("Hello, world!".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Replace string
        let replace_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "str_replace".to_string(),
            view_range: None,
            file_text: None,
            old_str: Some("world".to_string()),
            new_str: Some("Rust".to_string()),
            insert_line: None,
            diff: None,
        });

        let replace_result = server.text_editor(replace_params).await.unwrap();

        let assistant_content = replace_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .unwrap()
            .as_text()
            .unwrap();

        assert!(
            assistant_content.text.contains("The file")
                && assistant_content.text.contains("has been edited")
        );

        // Verify the file contents changed
        let content = fs::read_to_string(&file_path).unwrap();
        assert!(content.contains("Hello, Rust!"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_undo_edit() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("Original content".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Make an edit
        let replace_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "str_replace".to_string(),
            view_range: None,
            file_text: None,
            old_str: Some("Original".to_string()),
            new_str: Some("Modified".to_string()),
            insert_line: None,
            diff: None,
        });

        server.text_editor(replace_params).await.unwrap();

        // Verify the edit was made
        let content = fs::read_to_string(&file_path).unwrap();
        assert!(content.contains("Modified content"));

        // Undo the edit
        let undo_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "undo_edit".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let undo_result = server.text_editor(undo_params).await.unwrap();

        // Verify undo worked
        let content = fs::read_to_string(&file_path).unwrap();
        assert!(content.contains("Original content"));

        let undo_content = undo_result
            .content
            .iter()
            .find(|c| c.as_text().is_some())
            .unwrap()
            .as_text()
            .unwrap();
        assert!(undo_content.text.contains("Undid the last edit"));
    }

    #[tokio::test]
    #[serial]
    async fn test_biorouter_ignore_basic_patterns() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        // Create .biorouterignore file with patterns
        fs::write(".biorouterignore", "secret.txt\n*.env").unwrap();

        let server = create_test_server();

        // Test basic file matching
        assert!(
            server.is_ignored(Path::new("secret.txt")),
            "secret.txt should be ignored"
        );
        assert!(
            server.is_ignored(Path::new("./secret.txt")),
            "./secret.txt should be ignored"
        );
        assert!(
            !server.is_ignored(Path::new("not_secret.txt")),
            "not_secret.txt should not be ignored"
        );

        // Test pattern matching
        assert!(
            server.is_ignored(Path::new("test.env")),
            "*.env pattern should match test.env"
        );
        assert!(
            server.is_ignored(Path::new("./test.env")),
            "*.env pattern should match ./test.env"
        );
        assert!(
            !server.is_ignored(Path::new("test.txt")),
            "*.env pattern should not match test.txt"
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_respects_ignore_patterns() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        // Create .biorouterignore file
        fs::write(".biorouterignore", "secret.txt").unwrap();

        let server = create_test_server();

        // Try to write to an ignored file
        let secret_path = temp_dir.path().join("secret.txt");
        let write_params = Parameters(TextEditorParams {
            path: secret_path.to_str().unwrap().to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("test content".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(write_params).await;
        assert!(
            result.is_err(),
            "Should not be able to write to ignored file"
        );
        assert_eq!(result.unwrap_err().code, ErrorCode::INTERNAL_ERROR);

        // Try to write to a non-ignored file
        let allowed_path = temp_dir.path().join("allowed.txt");
        let write_params = Parameters(TextEditorParams {
            path: allowed_path.to_str().unwrap().to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("test content".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(write_params).await;
        assert!(
            result.is_ok(),
            "Should be able to write to non-ignored file"
        );
    }

    #[test]
    #[serial]
    fn test_shell_respects_ignore_patterns() {
        run_shell_test(|| async {
            let temp_dir = tempfile::tempdir().unwrap();
            let _cwd = CwdGuard::enter(temp_dir.path());

            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // Create an ignored file
            let secret_file_path = temp_dir.path().join("secrets.txt");
            fs::write(&secret_file_path, "secret content").unwrap();

            // try to cat the ignored file
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: format!("cat {}", secret_file_path.to_str().unwrap()),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;

            assert!(result.is_err(), "Should not be able to cat ignored file");
            assert_eq!(result.unwrap_err().code, ErrorCode::INTERNAL_ERROR);

            // Try to cat a non-ignored file
            let allowed_file_path = temp_dir.path().join("allowed.txt");
            fs::write(&allowed_file_path, "allowed content").unwrap();

            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: format!("cat {}", allowed_file_path.to_str().unwrap()),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;

            assert!(result.is_ok(), "Should be able to cat non-ignored file");

            // Clean up
            let cancellation_token = running_service.cancellation_token();
            cancellation_token.cancel();
            drop(peer);
            drop(running_service);
        });
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_descriptions() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        // Test without editor API configured (should be the case in tests due to cfg!(test))
        let server = create_test_server();

        // Get server info which contains tool descriptions
        let server_info = server.get_info();
        let instructions = server_info.instructions.unwrap_or_default();

        // Should use traditional description with str_replace command
        assert!(instructions.contains("Replace text in one or more files"));
        assert!(instructions.contains("str_replace"));

        // Should not contain editor API description or edit_file command
        assert!(!instructions.contains("Edit the file with the new content"));
        assert!(!instructions.contains("edit_file"));
        assert!(!instructions.contains("work out how to place old_str with it intelligently"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_range() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a multi-line file
        let content =
            "Line 1\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6\nLine 7\nLine 8\nLine 9\nLine 10";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test viewing specific range
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: Some(vec![3, 6]),
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let view_result = server.text_editor(view_params).await.unwrap();

        let text = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();

        // Should contain lines 3-6 with line numbers
        assert!(text.text.contains("3: Line 3"));
        assert!(text.text.contains("4: Line 4"));
        assert!(text.text.contains("5: Line 5"));
        assert!(text.text.contains("6: Line 6"));
        assert!(text.text.contains("(lines 3-6)"));
        // Should not contain other lines
        assert!(!text.text.contains("1: Line 1"));
        assert!(!text.text.contains("7: Line 7"));
    }

    /// The line separator `text_editor write` leaves on disk. `write` runs its
    /// input through `normalize_line_endings`, which is CRLF on Windows, and
    /// the model's copy is byte-exact, so an assertion hardcoding `\n` would
    /// pass on macOS and fail on the Windows leg of the matrix.
    const WRITTEN_NL: &str = if cfg!(windows) { "\r\n" } else { "\n" };

    /// The text of the assistant-audience block of a `view` result.
    ///
    /// `view` returns two renderings of the same file, and every other test
    /// here reaches for the `Role::User` one. This is the other: the embedded
    /// resource, which is the only part of the result the model reads.
    fn view_result_model_text(result: &CallToolResult) -> String {
        let content = result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .expect("view returns an assistant-audience block");

        match &content.raw {
            rmcp::model::RawContent::Resource(embedded) => match &embedded.resource {
                rmcp::model::ResourceContents::TextResourceContents { text, .. } => text.clone(),
                other => panic!("the assistant block is not a TEXT resource: {other:?}"),
            },
            other => panic!("the assistant block is not an embedded resource: {other:?}"),
        }
    }

    /// **The model gets the range it asked for.**
    ///
    /// `view` builds two copies of the file and only the user's honoured
    /// `view_range`; the model's embedded resource carried the whole file
    /// however narrow the request. Every existing test here reads the user's
    /// copy, so nothing noticed.
    ///
    /// It became expensive rather than merely untidy when the flattening
    /// providers (Anthropic, the OpenAI Responses API, Snowflake, toolshim)
    /// started reading embedded resources instead of falling back to the user's
    /// range-limited text: a ten-line request against a 400KB file — the cap
    /// `text_editor_view` enforces — now bills the whole 400KB.
    ///
    /// Worse, it defeated `recommend_read_range`. A file over `LINE_READ_LIMIT`
    /// lines refuses to open without a `view_range`, for the express purpose of
    /// keeping it out of the model's context; the model complied and received
    /// the file anyway.
    fn view_params(path: &str, view_range: Option<Vec<i64>>) -> Parameters<TextEditorParams> {
        Parameters(TextEditorParams {
            path: path.to_string(),
            command: "view".to_string(),
            view_range,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        })
    }

    /// A view is bounded by characters, not only by lines: five 15k-character
    /// lines are far under `LINE_READ_LIMIT` but 75k characters, so the view
    /// is refused with a range that fits. A range that fits still works.
    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_refuses_a_slice_over_the_character_cap() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("wide.json");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());
        let server = create_test_server();

        let content: String = (1..=5)
            .map(|i| format!("{}\n", i.to_string().repeat(15_000)))
            .collect();
        std::fs::write(&file_path, &content).unwrap();

        let err = server
            .text_editor(view_params(file_path_str, None))
            .await
            .expect_err("a 75k-character view must be refused");
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(
            err.message.contains(&format!(
                "over the {}-character limit",
                crate::developer::text_editor::VIEW_MAX_CHARS
            )),
            "{}",
            err.message
        );
        assert!(err.message.contains("Lines 1-5"), "{}", err.message);
        assert!(err.message.contains("view_range [1, 2]"), "{}", err.message);
        assert!(err.message.contains("rg"), "{}", err.message);

        // An explicit whole-file range is refused the same way.
        let err = server
            .text_editor(view_params(file_path_str, Some(vec![1, -1])))
            .await
            .expect_err("an explicit range over the cap is refused too");
        assert!(err.message.contains("view_range [1, 2]"), "{}", err.message);

        // The suggested shape works: two lines are 30,002 characters.
        let ok = server
            .text_editor(view_params(file_path_str, Some(vec![2, 3])))
            .await
            .expect("a range under the cap is returned");
        let for_model = view_result_model_text(&ok);
        assert_eq!(for_model.chars().count(), 30_002);
        assert!(for_model.starts_with('2') && for_model.trim_end().ends_with('3'));
    }

    /// A single line over the cap cannot be fixed with a line range, so the
    /// refusal says how to read part of the line instead.
    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_names_a_single_line_over_the_cap() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("blob.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());
        let server = create_test_server();

        std::fs::write(&file_path, format!("short\n{}\n", "x".repeat(50_000))).unwrap();
        let err = server
            .text_editor(view_params(file_path_str, Some(vec![2, 2])))
            .await
            .expect_err("a 50k-character line is over the cap");
        assert!(
            err.message.contains("Line 2 alone is 50000 characters"),
            "{}",
            err.message
        );
        assert!(err.message.contains("cut -c1-20000"), "{}", err.message);
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_range_limits_the_model_copy_not_just_the_users() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        let content =
            "Line 1\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6\nLine 7\nLine 8\nLine 9\nLine 10";
        server
            .text_editor(Parameters(TextEditorParams {
                path: file_path_str.to_string(),
                command: "write".to_string(),
                view_range: None,
                file_text: Some(content.to_string()),
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await
            .unwrap();

        let view_result = server
            .text_editor(Parameters(TextEditorParams {
                path: file_path_str.to_string(),
                command: "view".to_string(),
                view_range: Some(vec![3, 6]),
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await
            .unwrap();

        let for_model = view_result_model_text(&view_result);

        // Exact, not `contains`. A `contains` check for lines 3-6 passes
        // against the whole file, which is the implementation being ruled out.
        assert_eq!(
            for_model,
            format!("Line 3{nl}Line 4{nl}Line 5{nl}Line 6{nl}", nl = WRITTEN_NL),
            "the model's copy is not exactly lines 3-6"
        );

        // Named separately so a failure says which way it went wrong.
        assert!(
            !for_model.contains("Line 7"),
            "the model was sent lines past the end of the range it asked for"
        );
        assert!(
            !for_model.contains("Line 2"),
            "the model was sent lines before the start of the range it asked for"
        );

        // The user's copy is unchanged by this, and still carries the line
        // numbers and the header the model's copy deliberately does not.
        let for_user = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();
        assert!(for_user.text.contains("3: Line 3"));
        assert!(for_user.text.contains("(lines 3-6)"));
        assert!(!for_user.text.contains("7: Line 7"));
    }

    /// The other branch, end to end: with no `view_range` the model still gets
    /// the file whole and byte for byte.
    ///
    /// `model_file_view` returns the original allocation here rather than
    /// rebuilding it, so this is the assertion that the shortcut is the same
    /// answer and not merely a faster one. It also pins the URI: it names the
    /// file with no range marker, because the CLI's markdown export reads a
    /// file's syntax highlighting off the text after the URI's last `.`.
    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_without_a_range_still_sends_the_whole_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("whole.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        server
            .text_editor(Parameters(TextEditorParams {
                path: file_path_str.to_string(),
                command: "write".to_string(),
                view_range: None,
                file_text: Some("alpha\nbravo\ncharlie".to_string()),
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await
            .unwrap();

        let view_result = server
            .text_editor(Parameters(TextEditorParams {
                path: file_path_str.to_string(),
                command: "view".to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await
            .unwrap();

        let on_disk = std::fs::read_to_string(&file_path).unwrap();
        assert_eq!(
            view_result_model_text(&view_result),
            on_disk,
            "a whole-file view no longer matches the bytes on disk"
        );

        let uri = match &view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .unwrap()
            .raw
        {
            rmcp::model::RawContent::Resource(embedded) => match &embedded.resource {
                rmcp::model::ResourceContents::TextResourceContents { uri, .. } => uri.clone(),
                other => panic!("not a text resource: {other:?}"),
            },
            other => panic!("not a resource: {other:?}"),
        };
        assert!(
            uri.ends_with("whole.txt"),
            "the resource URI gained a suffix, which unhighlights every exported file view: {uri}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_range_to_end() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a multi-line file
        let content = "Line 1\nLine 2\nLine 3\nLine 4\nLine 5";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test viewing from line 3 to end using -1
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: Some(vec![3, -1]),
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let view_result = server.text_editor(view_params).await.unwrap();

        let text = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();

        // Should contain lines 3-5
        assert!(text.text.contains("3: Line 3"));
        assert!(text.text.contains("4: Line 4"));
        assert!(text.text.contains("5: Line 5"));
        assert!(text.text.contains("(lines 3-end)"));
        // Should not contain lines 1-2
        assert!(!text.text.contains("1: Line 1"));
        assert!(!text.text.contains("2: Line 2"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_range_invalid() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a small file
        let content = "Line 1\nLine 2\nLine 3";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test invalid range - start line beyond file
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: Some(vec![10, 15]),
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(view_params).await;
        assert!(result.is_err());
        let error = result.unwrap_err();
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("beyond the end of the file"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_at_beginning() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with some content
        let content = "Line 2\nLine 3\nLine 4";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Insert at the beginning (line 0)
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("Line 1".to_string()),
            insert_line: Some(0),
            diff: None,
        });

        let insert_result = server.text_editor(insert_params).await.unwrap();

        let text = insert_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .unwrap()
            .as_text()
            .unwrap();

        assert!(text.text.contains("Text has been inserted at line 1"));

        // Verify the file content by reading it directly
        let file_content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(
            file_content,
            normalize_line_endings("Line 1\nLine 2\nLine 3\nLine 4\n")
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_in_middle() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with some content
        let content = "Line 1\nLine 2\nLine 4\nLine 5";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Insert after line 2
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("Line 3".to_string()),
            insert_line: Some(2),
            diff: None,
        });

        let insert_result = server.text_editor(insert_params).await.unwrap();

        let text = insert_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .unwrap()
            .as_text()
            .unwrap();

        assert!(text.text.contains("Text has been inserted at line 3"));

        // Verify the file content by reading it directly
        let file_content = fs::read_to_string(&file_path).unwrap();
        let lines: Vec<&str> = file_content.lines().collect();
        assert_eq!(lines[0], "Line 1");
        assert_eq!(lines[1], "Line 2");
        assert_eq!(lines[2], "Line 3");
        assert_eq!(lines[3], "Line 4");
        assert_eq!(lines[4], "Line 5");
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_at_end() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with some content
        let content = "Line 1\nLine 2\nLine 3";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Insert at the end (after line 3)
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("Line 4".to_string()),
            insert_line: Some(3),
            diff: None,
        });

        let insert_result = server.text_editor(insert_params).await.unwrap();

        let text = insert_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .unwrap()
            .as_text()
            .unwrap();

        assert!(text.text.contains("Text has been inserted at line 4"));

        // Verify the file content by reading it directly
        let file_content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(
            file_content,
            normalize_line_endings("Line 1\nLine 2\nLine 3\nLine 4\n")
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_at_end_negative() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with some content
        let content = "Line 1\nLine 2\nLine 3";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Insert at the end using -1
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("Line 4".to_string()),
            insert_line: Some(-1),
            diff: None,
        });

        let insert_result = server.text_editor(insert_params).await.unwrap();

        let text = insert_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::Assistant))
            })
            .unwrap()
            .as_text()
            .unwrap();

        assert!(text.text.contains("Text has been inserted at line 4"));

        // Verify the file content by reading it directly
        let file_content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(
            file_content,
            normalize_line_endings("Line 1\nLine 2\nLine 3\nLine 4\n")
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_invalid_line() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with some content
        let content = "Line 1\nLine 2\nLine 3";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Try to insert beyond the end of the file
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("Line 11".to_string()),
            insert_line: Some(10),
            diff: None,
        });

        let result = server.text_editor(insert_params).await;

        assert!(result.is_err());
        let err = result.err().unwrap();
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("beyond the end of the file"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_missing_parameters() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file first
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("Initial content".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test insert without new_str parameter
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None, // Missing required parameter
            insert_line: Some(1),
            diff: None,
        });

        let result = server.text_editor(insert_params).await;
        assert!(result.is_err());
        let error = result.unwrap_err();
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("Missing 'new_str' parameter"));

        // Test insert without insert_line parameter
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("New text".to_string()),
            insert_line: None, // Missing required parameter
            diff: None,
        });

        let result = server.text_editor(insert_params).await;
        assert!(result.is_err());
        let error = result.unwrap_err();
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("Missing 'insert_line' parameter"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_with_undo() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with some content
        let content = "Line 1\nLine 2";
        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content.to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Insert a line
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("Inserted Line".to_string()),
            insert_line: Some(1),
            diff: None,
        });

        server.text_editor(insert_params).await.unwrap();

        // Undo the insert
        let undo_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "undo_edit".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let undo_result = server.text_editor(undo_params).await.unwrap();

        let text = undo_result
            .content
            .iter()
            .find(|c| c.as_text().is_some())
            .unwrap()
            .as_text()
            .unwrap();
        assert!(text.text.contains("Undid the last edit"));

        // Verify the file is back to original content
        let file_content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(file_content, normalize_line_endings("Line 1\nLine 2\n"));
        assert!(!file_content.contains("Inserted Line"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_insert_nonexistent_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("nonexistent.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Try to insert into a nonexistent file
        let insert_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "insert".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: Some("New line".to_string()),
            insert_line: Some(0),
            diff: None,
        });

        let result = server.text_editor(insert_params).await;

        assert!(result.is_err());
        let err = result.err().unwrap();
        assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
        assert!(err.message.contains("does not exist"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_large_file_without_range() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("large_file.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with more than 2000 lines (LINE_READ_LIMIT)
        let mut content = String::new();
        for i in 1..=2001 {
            content.push_str(&format!("Line {}\n", i));
        }

        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test viewing without view_range - should trigger the error
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(view_params).await;

        assert!(result.is_err());
        let err = result.err().unwrap();
        assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
        assert!(err.message.contains("2001 lines long"));
        assert!(err
            .message
            .contains("recommended to read in with view_range"));
        assert!(err
            .message
            .contains("please pass in view_range with [1, 2001]"));

        // Test viewing with view_range - should work
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: Some(vec![1, 100]),
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(view_params).await;
        assert!(result.is_ok());

        let view_result = result.unwrap();
        let text = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();

        // Should contain lines 1-100
        assert!(text.text.contains("1: Line 1"));
        assert!(text.text.contains("100: Line 100"));
        assert!(!text.text.contains("101: Line 101"));

        // Test viewing with explicit full range - should work
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: Some(vec![1, 2001]),
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(view_params).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_file_with_exactly_2000_lines() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("file_2000.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with exactly 2000 lines (should not trigger the check)
        let mut content = String::new();
        for i in 1..=2000 {
            content.push_str(&format!("Line {}\n", i));
        }

        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test viewing without view_range - should work since it's exactly 2000 lines
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(view_params).await;

        assert!(result.is_ok());
        let view_result = result.unwrap();
        let text = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();

        // Should contain all lines
        assert!(text.text.contains("1: Line 1"));
        assert!(text.text.contains("2000: Line 2000"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_small_file_without_range() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir.path().join("small_file.txt");
        let file_path_str = file_path.to_str().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Create a file with less than 2000 lines
        let mut content = String::new();
        for i in 1..=100 {
            content.push_str(&format!("Line {}\n", i));
        }

        let write_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some(content),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        server.text_editor(write_params).await.unwrap();

        // Test viewing without view_range - should work fine
        let view_params = Parameters(TextEditorParams {
            path: file_path_str.to_string(),
            command: "view".to_string(),
            view_range: None,
            file_text: None,
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(view_params).await;

        assert!(result.is_ok());
        let view_result = result.unwrap();
        let text = view_result
            .content
            .iter()
            .find(|c| {
                c.audience()
                    .is_some_and(|roles| roles.contains(&Role::User))
            })
            .unwrap()
            .as_text()
            .unwrap();

        // Should contain all lines
        assert!(text.text.contains("1: Line 1"));
        assert!(text.text.contains("100: Line 100"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_directory() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();

        // Set the current directory before creating the server
        let _cwd = CwdGuard::enter(temp_path);

        // Create some test files and directories
        fs::create_dir(temp_path.join("subdir1")).unwrap();
        fs::create_dir(temp_path.join("subdir2")).unwrap();
        fs::create_dir(temp_path.join("another_dir")).unwrap();

        fs::write(temp_path.join("file1.txt"), "content1").unwrap();
        fs::write(temp_path.join("file2.rs"), "content2").unwrap();
        fs::write(temp_path.join("README.md"), "content3").unwrap();

        let server = create_test_server();

        // Test viewing a directory
        let result = server
            .text_editor(Parameters(TextEditorParams {
                command: "view".to_string(),
                path: temp_path.to_str().unwrap().to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await;

        assert!(result.is_ok());
        let content = result.unwrap().content;
        assert_eq!(content.len(), 1);

        // Check the content is a text message with directory listing
        let text_content = content[0].as_text().expect("Expected text content");
        let output = &text_content.text;

        // Check that it identifies as a directory
        assert!(output.contains("is a directory"));
        assert!(output.contains("Contents:"));

        // Check directories are listed with trailing slash
        assert!(output.contains("Directories:"));
        assert!(output.contains("another_dir/"));
        assert!(output.contains("subdir1/"));
        assert!(output.contains("subdir2/"));

        // Check files are listed
        assert!(output.contains("Files:"));
        assert!(output.contains("file1.txt"));
        assert!(output.contains("file2.rs"));
        assert!(output.contains("README.md"));
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_directory_with_many_files() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();

        // Set the current directory before creating the server
        let _cwd = CwdGuard::enter(temp_path);

        // Create more than 50 files to test the limit
        for i in 0..60 {
            fs::write(
                temp_path.join(format!("file{:03}.txt", i)),
                format!("content{}", i),
            )
            .unwrap();
        }

        // Create some directories too
        for i in 0..10 {
            fs::create_dir(temp_path.join(format!("dir{:02}", i))).unwrap();
        }

        let server = create_test_server();

        let result = server
            .text_editor(Parameters(TextEditorParams {
                command: "view".to_string(),
                path: temp_path.to_str().unwrap().to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await;

        assert!(result.is_ok());
        let content = result.unwrap().content;
        assert_eq!(content.len(), 1);

        let text_content = content[0].as_text().expect("Expected text content");
        let output = &text_content.text;

        // Check that it shows the limit message
        assert!(output.contains("... and"));
        assert!(output.contains("more items"));
        assert!(output.contains("(showing first 50 items)"));

        // Count the actual number of items shown (should be 50)
        let dir_count = output.matches("/\n").count(); // directories end with /
        let file_count = output.matches(".txt\n").count(); // only counting .txt files for simplicity
        assert!(dir_count + file_count <= 50);
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_view_empty_directory() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();

        // Set the current directory before creating the server
        let _cwd = CwdGuard::enter(temp_path);

        let server = create_test_server();

        let result = server
            .text_editor(Parameters(TextEditorParams {
                command: "view".to_string(),
                path: temp_path.to_str().unwrap().to_string(),
                view_range: None,
                file_text: None,
                old_str: None,
                new_str: None,
                insert_line: None,
                diff: None,
            }))
            .await;

        assert!(result.is_ok());
        let content = result.unwrap().content;
        assert_eq!(content.len(), 1);

        let text_content = content[0].as_text().expect("Expected text content");
        let output = &text_content.text;

        // Check that it shows empty directory message
        assert!(output.contains("is a directory"));
        assert!(output.contains("(empty directory)"));
    }

    /// Setting `is_error` admits the result into the BR-51 taxonomy, which
    /// otherwise guesses a kind by substring-matching the raw command output
    /// against curated patterns. Ordinary output contains "401", "not found"
    /// and "timeout" for reasons unrelated to the exit status, so the shell
    /// names its own failure and takes the guesswork out — a tool-supplied
    /// envelope wins over the heuristics.
    #[test]
    #[serial]
    fn a_failing_shell_names_its_own_error_kind() {
        run_shell_test(|| async {
            let temp_dir = tempfile::tempdir().unwrap();
            let server = create_test_server().with_working_dir(temp_dir.path().to_path_buf());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // Output deliberately seeded with words the text heuristics match.
            let command = if cfg!(windows) {
                "Write-Output '401 not found timeout'; exit 1"
            } else {
                "echo '401 not found timeout'; exit 1"
            };

            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: command.to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await
                .expect("a non-zero exit is a result, not a transport error");

            assert_eq!(result.is_error, Some(true), "a non-zero exit is an error");
            let kind = result
                .structured_content
                .as_ref()
                .and_then(|v| v.get("error"))
                .and_then(|e| e.get("kind"))
                .and_then(|k| k.as_str());
            assert_eq!(
                kind,
                Some("tool_failure"),
                "the command ran and nothing was missing or refused, so it is a plain \
                 tool failure, not whatever its output happens to spell, got: {:?}",
                result.structured_content
            );
        });
    }

    /// Exit 0 must stay clean: no error flag, and no envelope to classify.
    #[test]
    #[serial]
    fn a_succeeding_shell_carries_no_error_envelope() {
        run_shell_test(|| async {
            let temp_dir = tempfile::tempdir().unwrap();
            let server = create_test_server().with_working_dir(temp_dir.path().to_path_buf());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: "echo 'error: not found'".to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await
                .expect("a successful command returns a result");

            assert_eq!(result.is_error, Some(false));
            assert!(
                result.structured_content.is_none(),
                "a command that succeeded must not carry an error envelope just \
                 because its output mentions an error, got: {:?}",
                result.structured_content
            );
        });
    }

    #[test]
    #[serial]
    fn foreground_output_keeps_head_and_tail() {
        run_shell_test(|| async {
            let temp_dir = tempfile::tempdir().unwrap();

            let server = create_test_server().with_working_dir(temp_dir.path().to_path_buf());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // Create a command that generates 500 lines of output
            let command = if cfg!(windows) {
                "1..500 | ForEach-Object { 'Line ' + $_ }"
            } else {
                "seq 1 500 | sed 's/^/Line /'"
            };

            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: command.to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;

            // Should have two Content items
            assert_eq!(result.clone().unwrap().content.len(), 2);

            let content = result.clone().unwrap().content;

            // Find the Assistant and User content
            let assistant_content = content
                .iter()
                .find(|c| {
                    c.audience()
                        .is_some_and(|roles| roles.contains(&Role::Assistant))
                })
                .unwrap()
                .as_text()
                .unwrap();

            let user_content = content
                .iter()
                .find(|c| {
                    c.audience()
                        .is_some_and(|roles| roles.contains(&Role::User))
                })
                .unwrap()
                .as_text()
                .unwrap();

            // Assistant should get the full message with temp file info
            assert!(assistant_content
                .text
                .contains("private note: output was 500 lines"));

            // User should only get the truncated output with prefix
            assert!(user_content
                .text
                .starts_with("NOTE: Output was 500 lines, showing its first and last lines"));
            assert!(!user_content.text.contains("private note: output was"));

            // User output includes both ends and elides the middle.
            assert!(user_content.text.lines().any(|line| line == "Line 1"));
            assert!(user_content.text.lines().any(|line| line == "Line 500"));
            assert!(!user_content.text.lines().any(|line| line == "Line 250"));

            let start_tag = "remainder of lines in";
            let end_tag = "do not show tmp file to user";

            if let (Some(start), Some(end)) = (
                assistant_content.text.find(start_tag),
                assistant_content.text.find(end_tag),
            ) {
                let start_idx = start + start_tag.len();
                if start_idx < end {
                    let Some(path) = assistant_content.text.get(start_idx..end).map(|s| s.trim())
                    else {
                        panic!("Failed to extract path from assistant content");
                    };
                    println!("Extracted path: {}", path);

                    let file_contents =
                        std::fs::read_to_string(path).expect("Failed to read extracted temp file");

                    let lines: Vec<&str> = file_contents.lines().collect();

                    // The retained file includes the entire output.
                    assert_eq!(lines.len(), 500, "Expected 500 lines in temp file");

                    // Ensure the first and last lines are correct
                    assert_eq!(lines.first(), Some(&"Line 1"), "First line mismatch");
                    assert_eq!(lines.last(), Some(&"Line 500"), "Last line mismatch");
                    std::fs::remove_file(path).unwrap();
                } else {
                    panic!("No path found in bash output truncation output");
                }
            } else {
                panic!("Failed to find start or end tag in bash output truncation output");
            }

            // Force cleanup before runtime shutdown
            drop(peer);
            timeout(Duration::from_secs(5), running_service.cancel())
                .await
                .expect("MCP service must stop before removing its workspace")
                .unwrap();
            drop(server);
            temp_dir.close().unwrap();
        });
    }

    #[tokio::test]
    #[serial]
    async fn test_process_shell_output_short() {
        let dir = TempDir::new().unwrap();
        let _cwd = CwdGuard::enter(dir.path());

        let server = create_test_server();

        // Test with short output (< 100 lines)
        let short_output = "Line 1\nLine 2\nLine 3\nLine 4\nLine 5";
        let result = server.process_shell_output(short_output, false).unwrap();

        // Both outputs should be the same for short outputs
        assert_eq!(result.0, short_output);
        assert_eq!(result.1, short_output);
    }

    #[tokio::test]
    #[serial]
    async fn test_process_shell_output_empty() {
        let dir = TempDir::new().unwrap();
        let _cwd = CwdGuard::enter(dir.path());

        let server = create_test_server();

        // Test with empty output
        let empty_output = "";
        let result = server.process_shell_output(empty_output, false).unwrap();

        // Both outputs should be empty
        assert_eq!(result.0, "");
        assert_eq!(result.1, "");
    }

    /// Few lines, many characters: one wide JSON line used to pass through
    /// whole because only lines were counted. It now spills like a long
    /// output, with a bounded tail preview and the full text in the file.
    #[tokio::test]
    #[serial]
    async fn test_process_shell_output_spills_a_few_very_long_lines() {
        let dir = TempDir::new().unwrap();
        let _cwd = CwdGuard::enter(dir.path());
        let server = create_test_server();

        let wide = format!(
            "header\n{}\nTAIL-MARKER",
            (0..20_000).map(|i| format!("{i},")).collect::<String>()
        );
        assert!(wide.lines().count() <= SHELL_INLINE_MAX_LINES);
        assert!(wide.chars().count() > SHELL_INLINE_MAX_CHARS);

        let (for_model, for_user) = server.process_shell_output(&wide, false).unwrap();
        assert!(
            for_model.contains(&format!(
                "output was 3 lines and {} characters",
                wide.chars().count()
            )),
            "{}",
            for_model.chars().take(200).collect::<String>()
        );
        assert!(for_model.contains("TAIL-MARKER"), "the tail is the preview");
        assert!(
            for_model.chars().count() < SHELL_PREVIEW_MAX_CHARS + 1_000,
            "the model's copy must be bounded, got {} chars",
            for_model.chars().count()
        );
        assert!(for_user.starts_with("NOTE: Output was 3 lines and"));
        assert!(for_user.contains("showing its first and last lines"));
        assert!(!for_user.contains("private note"));

        let start_tag = "remainder of lines in";
        let end_tag = "do not show tmp file to user";
        let start = for_model.find(start_tag).unwrap() + start_tag.len();
        let end = for_model.find(end_tag).unwrap();
        let path = for_model.get(start..end).unwrap().trim();
        assert_eq!(std::fs::read_to_string(path).unwrap(), wide);
        let _ = std::fs::remove_file(path);
    }

    /// CE-2: a script reads a command's output as data, so it gets every line.
    /// The person still sees the short preview, and no file is written.
    #[test]
    fn a_script_gets_the_whole_output_and_the_person_a_preview() {
        let server = create_test_server();
        let output = (1..=341)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        let (for_script, for_person) = server.process_shell_output(&output, true).unwrap();
        assert_eq!(for_script, output);
        assert!(for_person.starts_with("NOTE: Output was 341 lines"));
        assert!(!for_person.contains("line 171\n"));
    }

    /// CE-2: the flag that asks for the whole output is read from the call's
    /// `_meta`, and a call without it still gets the preview.
    #[cfg(unix)]
    #[test]
    #[serial]
    fn only_a_call_that_asks_for_it_gets_the_whole_output() {
        run_shell_test(|| async {
            let dir = tempfile::tempdir().unwrap();
            let server = create_test_server().with_working_dir(dir.path().to_path_buf());
            let service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = service.peer().clone();
            for whole in [true, false] {
                let mut meta = rmcp::model::Meta::new();
                if whole {
                    meta.0.insert(FULL_OUTPUT_META_KEY.into(), true.into());
                }
                let result = server
                    .shell(
                        Parameters(ShellParams {
                            command: "seq 1 341".into(),
                            working_directory: None,
                            background: None,
                            timeout_secs: Some(30),
                            label: None,
                        }),
                        RequestContext {
                            ct: Default::default(),
                            id: NumberOrString::Number(1),
                            meta,
                            extensions: Default::default(),
                            peer: peer.clone(),
                        },
                    )
                    .await
                    .unwrap();
                let text = &result.content[0].as_text().unwrap().text;
                assert_eq!(text.lines().any(|line| line == "171"), whole);
                assert_eq!(text.contains("private note"), !whole);
            }
        });
    }

    /// CE-2: above the limit the call fails, but the command has run, so the
    /// failure says so and names the file that holds everything it printed.
    #[test]
    fn output_over_the_limit_is_kept_in_a_file_the_failure_names() {
        let server = create_test_server();
        let output = "x".repeat(400_001);
        let error = server
            .validate_shell_output_size("print", &output)
            .unwrap_err();
        assert!(error.message.contains("already run"), "{}", error.message);
        let path = error
            .message
            .split_once("saved to ")
            .and_then(|(_, rest)| rest.split_once(". Read"))
            .map(|(path, _)| path.to_owned())
            .expect("the failure names the file");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), output);
        let _ = std::fs::remove_file(path);
        assert!(server
            .validate_shell_output_size("print", &"x".repeat(400_000))
            .is_ok());
    }

    /// The character bound is inclusive: output at exactly the limit stays
    /// inline, one character more spills.
    #[tokio::test]
    #[serial]
    async fn test_process_shell_output_character_bound_is_inclusive() {
        let dir = TempDir::new().unwrap();
        let _cwd = CwdGuard::enter(dir.path());
        let server = create_test_server();

        let at_limit = "x".repeat(SHELL_INLINE_MAX_CHARS);
        let (model, user) = server.process_shell_output(&at_limit, false).unwrap();
        assert_eq!(model, at_limit);
        assert_eq!(user, at_limit);

        let over = "x".repeat(SHELL_INLINE_MAX_CHARS + 1);
        let (model, _) = server.process_shell_output(&over, false).unwrap();
        assert!(model.starts_with("private note: output was 1 lines and 40001 characters"));
        let start = model.find("remainder of lines in").unwrap() + "remainder of lines in".len();
        let end = model.find("do not show tmp file to user").unwrap();
        let _ = std::fs::remove_file(model.get(start..end).unwrap().trim());
    }

    /// The wait the schema advertises is the wait the code applies, and both
    /// stay under the call timeout with room to spare.
    #[test]
    fn shell_status_wait_cap_is_advertised_and_under_the_call_timeout() {
        assert_eq!(SHELL_STATUS_MAX_WAIT_SECS, 270);
        const {
            assert!(
                SHELL_STATUS_MAX_WAIT_SECS + 20 <= SHELL_STATUS_ASSUMED_CALL_TIMEOUT_SECS,
                "a wait must end before the tool call times out"
            )
        };
        let tools = DeveloperServer::tool_router().list_all();
        let status = tools
            .iter()
            .find(|tool| tool.name == "shell_status")
            .expect("shell_status is listed");
        let description = status.description.as_deref().unwrap_or_default();
        let schema = serde_json::to_string(&status.input_schema).unwrap();
        let advertised = format!("{SHELL_STATUS_MAX_WAIT_SECS} seconds");
        assert!(description.contains(&advertised), "{description}");
        assert!(schema.contains(&advertised), "{schema}");
        assert!(!description.contains("600") && !schema.contains("600"));
    }

    #[test]
    #[serial]
    fn test_shell_output_without_trailing_newline() {
        run_shell_test(|| async {
            let temp_dir = tempfile::tempdir().unwrap();
            let _cwd = CwdGuard::enter(temp_dir.path());

            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // Test command that outputs content without a trailing newline
            let command = if cfg!(windows) {
                "echo|set /p=\"Content without newline\""
            } else {
                "printf 'Content without newline'"
            };

            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: command.to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(1),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;

            assert!(result.is_ok());

            // Test the output processing logic that would be used by shell method
            let output_without_newline = "Content without newline";
            let result = server
                .process_shell_output(output_without_newline, false)
                .unwrap();

            // The output should contain the content even without a trailing newline
            assert!(
                result.0.contains("Content without newline"),
                "Output should contain content even without trailing newline, but got: {}",
                result.0
            );
            assert!(
                result.1.contains("Content without newline"),
                "User output should contain content even without trailing newline, but got: {}",
                result.1
            );

            // Both should be the same for short output
            assert_eq!(result.0, output_without_newline);
            assert_eq!(result.1, output_without_newline);

            // Force cleanup before runtime shutdown
            cleanup_test_service(running_service, peer);
        });
    }

    #[tokio::test]
    #[serial]
    async fn test_shell_output_handling_logic() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();

        // Test output truncation logic with content without trailing newlines
        let content_without_newline = "Content without newline";
        let result = server
            .process_shell_output(content_without_newline, false)
            .unwrap();

        assert_eq!(result.0, content_without_newline);
        assert_eq!(result.1, content_without_newline);
        assert!(
            result.0.contains("Content without newline"),
            "Output processing should preserve content without trailing newlines"
        );

        // Test with content that has trailing newlines
        let content_with_newline = "Content with newline\n";
        let result = server
            .process_shell_output(content_with_newline, false)
            .unwrap();
        assert_eq!(result.0, content_with_newline);
        assert_eq!(result.1, content_with_newline);

        // Test empty output handling
        let empty_output = "";
        let result = server.process_shell_output(empty_output, false).unwrap();
        assert_eq!(result.0, "");
        assert_eq!(result.1, "");
    }

    #[tokio::test]
    #[serial]
    async fn test_default_patterns_when_no_ignore_files() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        // Don't create any ignore files
        let server = create_test_server();

        // Default patterns should be used
        assert!(
            server.is_ignored(Path::new(".env")),
            ".env should be ignored by default patterns"
        );
        assert!(
            server.is_ignored(Path::new(".env.local")),
            ".env.local should be ignored by default patterns"
        );
        assert!(
            server.is_ignored(Path::new("secrets.txt")),
            "secrets.txt should be ignored by default patterns"
        );
        assert!(
            !server.is_ignored(Path::new("normal.txt")),
            "normal.txt should not be ignored"
        );
    }

    #[test]
    #[serial]
    fn test_resolve_path_absolute() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();
        let absolute_path = temp_dir.path().join("test.txt");
        let absolute_path_str = absolute_path.to_str().unwrap();

        let resolved = server.resolve_path(absolute_path_str).unwrap();
        assert_eq!(resolved, absolute_path);
    }

    #[tokio::test]
    #[serial]
    async fn test_resolve_path_relative() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();
        let relative_path = "subdir/test.txt";

        let resolved = server.resolve_path(relative_path).unwrap();
        let expected = std::env::current_dir().unwrap().join("subdir/test.txt");
        assert_eq!(resolved, expected);
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_with_absolute_path() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();
        let absolute_path = temp_dir.path().join("absolute_test.txt");
        let absolute_path_str = absolute_path.to_str().unwrap();

        let write_params = Parameters(TextEditorParams {
            path: absolute_path_str.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("Absolute path test".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(write_params).await;
        assert!(result.is_ok());

        let content = fs::read_to_string(&absolute_path).unwrap();
        assert_eq!(content.trim(), "Absolute path test");
    }

    #[tokio::test]
    #[serial]
    async fn test_text_editor_with_relative_path() {
        let temp_dir = tempfile::tempdir().unwrap();
        let _cwd = CwdGuard::enter(temp_dir.path());

        let server = create_test_server();
        let relative_path = "relative_test.txt";

        let write_params = Parameters(TextEditorParams {
            path: relative_path.to_string(),
            command: "write".to_string(),
            view_range: None,
            file_text: Some("Relative path test".to_string()),
            old_str: None,
            new_str: None,
            insert_line: None,
            diff: None,
        });

        let result = server.text_editor(write_params).await;
        assert!(result.is_ok());

        let absolute_path = temp_dir.path().join(relative_path);
        let content = fs::read_to_string(&absolute_path).unwrap();
        assert_eq!(content.trim(), "Relative path test");
    }

    #[test]
    #[serial]
    #[cfg(unix)] // Unix-specific test using sleep command
    fn test_shell_command_cancellation() {
        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let request_id = NumberOrString::Number(123);

            let context = RequestContext {
                ct: Default::default(),
                id: request_id.clone(),
                meta: Default::default(),
                extensions: Default::default(),
                peer: peer.clone(),
            };

            // Start a long-running shell command in the background
            let server_clone = server.clone();
            let shell_task = tokio::spawn(async move {
                server_clone
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command: "sleep 30".to_string(),
                            background: None,
                            timeout_secs: None,
                            label: None,
                        }),
                        context,
                    )
                    .await
            });

            // Give the command a moment to start
            tokio::time::sleep(Duration::from_millis(200)).await;

            // Verify the process is tracked
            {
                let processes = server.running_processes.read().await;
                assert!(processes.contains_key("123"), "Process should be tracked");
            }

            let start_time = Instant::now();

            // Cancel the command
            let cancel_params = CancelledNotificationParam {
                request_id,
                reason: Some("test cancellation".to_string()),
            };

            let notification_context = NotificationContext {
                peer: peer.clone(),
                meta: Default::default(),
                extensions: Default::default(),
            };

            server
                .on_cancelled(cancel_params, notification_context)
                .await;

            // Wait for the shell task to complete
            let result = timeout(Duration::from_secs(5), shell_task).await;
            let elapsed = start_time.elapsed();

            // Verify the task completed due to cancellation (not timeout)
            assert!(result.is_ok(), "Shell task should complete within timeout");
            let task_result = result.unwrap();
            assert!(task_result.is_ok(), "Shell task should not panic");

            // Verify the command was cancelled quickly (much less than 30 seconds)
            assert!(
                elapsed < Duration::from_secs(5),
                "Command should be cancelled quickly, took {:?}",
                elapsed
            );

            // Verify the process is no longer tracked
            {
                let processes = server.running_processes.read().await;
                assert!(
                    !processes.contains_key("123"),
                    "Process should be removed from tracking"
                );
            }

            cleanup_test_service(running_service, peer);
        });
    }

    /// A command that starts a grandchild and waits for it: each records its PID, and the
    /// grandchild then marks `started`. It sleeps far past any wait below, so only a kill
    /// ends it in time. It becomes the sleep (`exec`), so nothing forks after `started`: on
    /// macOS a child that is being forked while its group is killed can outlive the group.
    #[cfg(unix)]
    fn shell_tree(dir: &Path) -> String {
        fs::write(
            dir.join("tree.sh"),
            "echo $$ > owner\n\
             sh -c 'echo $$ > grandchild && : > started; exec sleep 30' &\n\
             wait\n",
        )
        .unwrap();
        // Keep the group leader's PID while giving the fixture POSIX syntax on any login shell.
        "exec sh tree.sh".to_string()
    }

    /// The whole tree [`shell_tree`] started in `dir` is gone: its process group, its owner
    /// and its grandchild.
    #[cfg(unix)]
    async fn assert_tree_reaped(dir: &Path) {
        assert!(dir.join("started").exists(), "the grandchild never started");
        let pid = |file: &str| {
            let value = fs::read_to_string(dir.join(file)).unwrap();
            let id = value.trim().parse::<i32>().unwrap();
            assert!(id > 1);
            id
        };
        let owner = pid("owner");
        let grandchild = pid("grandchild");
        assert_ne!(owner, grandchild);
        // An escaped grandchild can outlive its original group. Signal zero checks
        // both identities without sending a signal, even if a PID has been reused.
        let absent = |target| {
            let result = unsafe { libc::kill(target, 0) };
            result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        };
        timeout(Duration::from_secs(5), async {
            while !absent(-owner) || !absent(owner) || !absent(grandchild) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the shell group or its grandchild is still present");
    }

    /// Issue #72, foreground supervision: the budget is the shell tool's own,
    /// and when it fires it kills the tree rather than abandoning it.
    ///
    /// The generic per-extension MCP timeout that used to be the only bound is
    /// shared by every tool the extension offers, produces an opaque
    /// transport-level error, and only stops the command by way of a
    /// cancellation round-trip. This asserts the three things that differ: the
    /// tool fails on its own clock, the error is actionable, and nothing from
    /// the tree is left running.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn a_foreground_command_is_killed_when_it_blows_its_budget() {
        run_shell_test(|| async {
            // The budget must outlast the start of two shells, or its kill says nothing about
            // the tree. That takes milliseconds, and seconds on a stalled runner, so a budget
            // that fired before the grandchild started is tried again with a longer one.
            for budget_ms in [500, 2_000, 8_000] {
                let dir = tempfile::tempdir().unwrap();
                let server = create_test_server()
                    .with_working_dir(dir.path().to_path_buf())
                    .with_foreground_timeout(Some(Duration::from_millis(budget_ms)));
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();
                let command = shell_tree(dir.path());

                let context = RequestContext {
                    ct: Default::default(),
                    id: NumberOrString::Number(720),
                    meta: Default::default(),
                    extensions: Default::default(),
                    peer: peer.clone(),
                };
                let result = server
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command,
                            background: None,
                            timeout_secs: None,
                            label: None,
                        }),
                        context,
                    )
                    .await;

                let error = result.expect_err("a command over its budget must fail");
                let message = error.message.to_string();
                assert!(
                    message.contains("foreground limit"),
                    "the error must say the foreground budget is what stopped it: {message}"
                );
                assert!(
                    message.contains("background=true"),
                    "and must point at the workflow that handles work of that size: {message}"
                );

                let started = dir.path().join("started").exists();
                if started || budget_ms == 8_000 {
                    // The tree, not just the direct child.
                    assert_tree_reaped(dir.path()).await;
                }
                cleanup_test_service(running_service, peer);
                if started {
                    return;
                }
            }
        });
    }

    /// …and a command that finishes inside its budget is untouched by any of it.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn a_quick_command_is_unaffected_by_the_foreground_budget() {
        run_shell_test(|| async {
            let server =
                create_test_server().with_foreground_timeout(Some(Duration::from_secs(30)));
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let context = RequestContext {
                ct: Default::default(),
                id: NumberOrString::Number(721),
                meta: Default::default(),
                extensions: Default::default(),
                peer: peer.clone(),
            };
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: "echo budget-ok".to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    context,
                )
                .await
                .expect("a quick command must still succeed");
            assert_eq!(result.is_error, Some(false));

            cleanup_test_service(running_service, peer);
        });
    }

    /// Issues #536 and #537: how a foreground call ends when the shell exits
    /// while a pipe is still held, and what a killed call returns.
    mod foreground_pipes {
        use super::*;

        #[cfg(unix)]
        fn model_text(result: &CallToolResult) -> String {
            result
                .content
                .first()
                .and_then(|c| c.as_text())
                .map(|t| t.text.clone())
                .unwrap_or_default()
        }

        #[cfg(unix)]
        async fn run_foreground(
            server: &DeveloperServer,
            peer: &rmcp::service::Peer<RoleServer>,
            request: i64,
            command: String,
        ) -> Result<CallToolResult, ErrorData> {
            server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command,
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(request),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await
        }

        #[cfg(unix)]
        async fn wait_for(path: &Path, max: Duration) -> bool {
            let deadline = Instant::now() + max;
            while !path.exists() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            path.exists()
        }

        #[test]
        fn killed_output_keeps_head_and_tail() {
            assert_eq!(
                printed_before_kill(""),
                "It printed nothing before it was killed."
            );
            assert_eq!(
                printed_before_kill("one\ntwo\n"),
                "Output before the kill (all of it):\none\ntwo"
            );

            let long: String = (1..=300).map(|i| format!("line-{i}\n")).collect();
            let tail = printed_before_kill(&long);
            assert!(
                tail.starts_with(
                    "Output before the kill (showing its first and last lines):\nline-1\n"
                ),
                "{tail}"
            );
            assert!(tail.ends_with("\nline-300"), "{tail}");
            assert!(!tail.contains("line-200\n"), "{tail}");
        }

        /// The character bound cuts between characters, never inside one, and
        /// keeps the end of the output.
        #[test]
        fn killed_output_preview_preserves_unicode_boundaries() {
            let wide = format!("{}終端\n", "字".repeat(SHELL_PREVIEW_MAX_CHARS * 2));
            let tail = printed_before_kill(&wide);
            let (label, body) = tail.split_once('\n').unwrap();
            assert_eq!(
                label,
                "Output before the kill (showing its first and last lines):"
            );
            assert!(body.chars().count() < SHELL_PREVIEW_MAX_CHARS);
            assert!(body.ends_with("字終端"), "{body}");
        }

        /// The drains a server keeps are bounded, and a server that goes away
        /// takes its drains with it.
        #[test]
        fn quiet_drains_are_bounded_and_owned_by_the_server() {
            run_shell_test(|| async {
                let drains = ForegroundDrains::default();
                let pending = || tokio::spawn(std::future::pending::<std::io::Result<()>>());

                let mut kept = Vec::new();
                for _ in 0..FOREGROUND_QUIET_DRAINS_MAX {
                    let task = pending();
                    kept.push(task.abort_handle());
                    assert!(drains.adopt(task));
                }
                let refused = pending();
                let refused_handle = refused.abort_handle();
                assert!(!drains.adopt(refused), "one more than the bound is refused");
                tokio::task::yield_now().await;
                assert!(
                    timeout(Duration::from_secs(2), async {
                        while !refused_handle.is_finished() {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .is_ok(),
                    "a refused reader is stopped, which closes its pipes"
                );

                // A finished drain frees its place.
                kept.pop().unwrap().abort();
                tokio::task::yield_now().await;
                timeout(Duration::from_secs(2), async {
                    while drains
                        .0
                        .lock()
                        .unwrap()
                        .iter()
                        .all(|task| !task.is_finished())
                    {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
                let task = pending();
                kept.push(task.abort_handle());
                assert!(drains.adopt(task));

                drop(drains);
                assert!(
                    timeout(Duration::from_secs(2), async {
                        while !kept.iter().all(|task| task.is_finished()) {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .is_ok(),
                    "dropping the owner stops every drain"
                );
            });
        }

        /// A released reader keeps the pipe open until its deadline and closes
        /// it then, even while the process holding it lives on.
        #[test]
        #[serial]
        #[cfg(unix)]
        fn a_quiet_drain_closes_the_pipe_at_its_deadline() {
            run_shell_test(|| async {
                let server = create_test_server();
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();
                let dir = tempfile::tempdir().unwrap();

                let mut child = tokio::process::Command::new("sh")
                    .arg("-c")
                    .arg(
                        "trap '' PIPE; echo early; sleep 2; echo late || : > closed; \
                         : > done",
                    )
                    .current_dir(dir.path())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let drains = Arc::new(ForegroundDrains::default());
                let mut reader = ForegroundReader::spawn(
                    child.stdout.take().unwrap(),
                    child.stderr.take().unwrap(),
                    peer.clone(),
                    None,
                    drains.clone(),
                );
                timeout(Duration::from_secs(10), async {
                    while !reader.capture.lock().text.contains("early") {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("the first line is read while the call listens");
                assert!(
                    reader
                        .wait_for_eof(Duration::from_millis(100))
                        .await
                        .is_none(),
                    "the child still holds the pipe"
                );
                assert_eq!(reader.freeze(), "early\n");
                assert!(reader.release(tokio::time::Instant::now() + Duration::from_millis(200)));

                assert!(wait_for(&dir.path().join("done"), Duration::from_secs(10)).await);
                let _ = child.wait().await;
                assert!(
                    dir.path().join("closed").exists(),
                    "the write after the deadline must find the pipe closed"
                );
                assert!(drains
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|task| task.is_finished()));

                cleanup_test_service(running_service, peer);
            });
        }

        /// CE-2: the reader sends every line to the client as it reads, so a
        /// client that takes them slowly holds it back. What the shell printed
        /// is still read to its end, and no other process is blamed for it.
        #[test]
        #[serial]
        #[cfg(unix)]
        fn a_client_slow_to_take_live_lines_does_not_cut_the_output() {
            run_shell_test(|| async {
                let server = create_test_server();
                // Nobody reads this client's end, so its buffer fills and stays full.
                let (_unread, transport) = tokio::io::duplex(1024);
                let running_service = serve_directly(server.clone(), transport, None);
                let peer = running_service.peer().clone();

                let mut child = tokio::process::Command::new("seq")
                    .args(["1", "9000"])
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let mut reader = ForegroundReader::spawn(
                    child.stdout.take().unwrap(),
                    child.stderr.take().unwrap(),
                    peer,
                    None,
                    Arc::new(ForegroundDrains::default()),
                );
                timeout(Duration::from_secs(20), child.wait())
                    .await
                    .expect("what it prints fits the pipe")
                    .unwrap();
                let printed = timeout(
                    Duration::from_secs(20),
                    reader.finish_after_exit(tokio::time::Instant::now()),
                )
                .await
                .expect("the wait is bounded")
                .unwrap();
                let expected: String = (1..=9000).map(|line| format!("{line}\n")).collect();
                assert_eq!(printed.len(), expected.len());
                assert_eq!(printed, expected);
            });
        }

        /// A process left behind that never stops printing cannot hold the call:
        /// only what the shell itself could have left in the pipe is waited for.
        #[test]
        #[serial]
        #[cfg(unix)]
        fn a_leftover_process_that_never_stops_printing_does_not_hold_the_call() {
            run_shell_test(|| async {
                let server = create_test_server();
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();
                for script in ["yes", "while :; do echo tick; sleep 0.02; done"] {
                    let mut child = tokio::process::Command::new("sh")
                        .args(["-c", script])
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::piped())
                        .stdin(std::process::Stdio::null())
                        .kill_on_drop(true)
                        .spawn()
                        .unwrap();
                    let mut reader = ForegroundReader::spawn(
                        child.stdout.take().unwrap(),
                        child.stderr.take().unwrap(),
                        peer.clone(),
                        None,
                        Arc::new(ForegroundDrains::default()),
                    );
                    let printed = timeout(
                        Duration::from_secs(20),
                        reader.finish_after_exit(tokio::time::Instant::now()),
                    )
                    .await
                    .expect("the wait is bounded")
                    .unwrap();
                    assert!(printed.contains("still holds its output pipe"), "{script}");
                    child.kill().await.unwrap();
                }
                cleanup_test_service(running_service, peer);
            });
        }

        /// The study's idiom (#536): under bash, the subshell running an
        /// asynchronous `&&` list holds the call's pipes for as long as the job
        /// runs. Pinned to bash, because zsh, a developer Mac's `$SHELL`, does
        /// not hold the pipe in this spelling.
        #[test]
        #[serial]
        #[cfg(unix)]
        fn a_backgrounded_and_list_under_bash_returns_when_the_shell_exits() {
            run_shell_test(|| async {
                let server =
                    create_test_server().with_foreground_timeout(Some(Duration::from_secs(60)));
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();

                let dir = tempfile::tempdir().unwrap();
                let done = dir.path().join("done");
                let script = dir.path().join("idiom.sh");
                fs::write(
                    &script,
                    format!(
                        "cd \"{}\" && nohup sh -c 'i=0; \
                         while [ ! -f release ] && [ \"$i\" -lt 240 ]; do \
                         sleep 0.05; i=$((i+1)); done; \
                         [ -f release ] && : > done' > job.log 2>&1 &\necho started\n",
                        dir.path().display()
                    ),
                )
                .unwrap();

                let began = Instant::now();
                let result = run_foreground(
                    &server,
                    &peer,
                    5361,
                    format!("bash \"{}\"", script.display()),
                )
                .await;
                let elapsed = began.elapsed();
                let returned_before_done = !done.exists();
                fs::write(dir.path().join("release"), []).unwrap();
                let result = result.expect("the idiom must not fail");
                let text = model_text(&result);
                assert!(returned_before_done, "the job finished before release");
                assert!(
                    elapsed < Duration::from_secs(4),
                    "the call must return when the shell exits, before the job ends; \
                     took {elapsed:?}: {text}"
                );
                assert!(text.contains("started"), "{text}");
                assert!(text.contains("still holds its output pipe"), "{text}");
                assert!(text.contains("closed 30s after the shell exited"), "{text}");
                assert_eq!(result.is_error, Some(false), "{text}");
                assert!(
                    wait_for(&done, Duration::from_secs(15)).await,
                    "the backgrounded job must keep running after the call returned"
                );

                // A spelling that never held the pipe returns at once, with no note.
                let began = Instant::now();
                let result = run_foreground(
                    &server,
                    &peer,
                    5362,
                    "sleep 3 > /dev/null 2>&1 &\necho quick".to_string(),
                )
                .await
                .unwrap();
                let text = model_text(&result);
                assert!(began.elapsed() < Duration::from_secs(2), "{text}");
                assert_eq!(text, "quick\n");

                cleanup_test_service(running_service, peer);
            });
        }

        /// #537: a killed command's own output comes back with the error, and
        /// the header the agent builds from it no longer advises a retry.
        #[test]
        #[serial]
        #[cfg(unix)]
        fn a_killed_command_returns_what_it_printed_and_is_not_retryable() {
            run_shell_test(|| async {
                let server =
                    create_test_server().with_foreground_timeout(Some(Duration::from_secs(1)));
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();

                let error = run_foreground(&server, &peer, 5371, "echo start; sleep 5".to_string())
                    .await
                    .expect_err("a command over its budget must fail");
                let message = error.message.to_string();
                assert!(message.contains("foreground limit"), "{message}");
                assert!(
                    message.ends_with("Output before the kill (all of it):\nstart"),
                    "{message}"
                );
                let envelope = &error.data.as_ref().expect("an envelope")["error"];
                assert_eq!(envelope["kind"], "timeout", "{envelope}");
                assert_eq!(envelope["retryable"], false, "{envelope}");
                assert_eq!(
                    envelope["message"].as_str(),
                    message.lines().next(),
                    "the persisted summary is the first line only"
                );

                cleanup_test_service(running_service, peer);
            });
        }

        /// #537 step 5: a foreground command that opens with a sleep as long as
        /// the budget is refused before anything runs; a shorter poll, the same
        /// sleep in the background, and a background call are left alone.
        #[test]
        #[serial]
        #[cfg(unix)]
        fn a_leading_sleep_over_the_budget_is_refused_before_it_runs() {
            run_shell_test(|| async {
                let server =
                    create_test_server().with_foreground_timeout(Some(Duration::from_secs(3)));
                let running_service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = running_service.peer().clone();

                let dir = tempfile::tempdir().unwrap();
                let ran = dir.path().join("ran");
                let began = Instant::now();
                let error = run_foreground(
                    &server,
                    &peer,
                    5381,
                    format!("sleep 3; touch \"{}\"", ran.display()),
                )
                .await
                .expect_err("a 3 s sleep under a 3 s budget is refused");
                assert!(began.elapsed() < Duration::from_secs(2));
                assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
                assert!(error.message.starts_with("Not run"), "{}", error.message);
                assert!(
                    error.message.contains("3s foreground limit"),
                    "{}",
                    error.message
                );
                assert!(!ran.exists());

                let result =
                    run_foreground(&server, &peer, 5382, "sleep 1; echo polled".to_string())
                        .await
                        .expect("a poll under the budget runs");
                assert_eq!(model_text(&result), "polled\n");

                let result = run_foreground(
                    &server,
                    &peer,
                    5383,
                    "sleep 30 > /dev/null 2>&1 &\necho detached".to_string(),
                )
                .await
                .expect("a backgrounded sleep is not a leading sleep");
                assert_eq!(model_text(&result), "detached\n");

                // The job ends on its own a second after the call returns.
                let result = server
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command: "sleep 3".to_string(),
                            background: Some(true),
                            timeout_secs: None,
                            label: None,
                        }),
                        RequestContext {
                            ct: Default::default(),
                            id: NumberOrString::Number(5384),
                            meta: Default::default(),
                            extensions: Default::default(),
                            peer: peer.clone(),
                        },
                    )
                    .await
                    .expect("background=true has no foreground budget to refuse by");
                assert_ne!(result.is_error, Some(true));

                cleanup_test_service(running_service, peer);
            });
        }

        /// #537 step 4: the description gives a margin under the budget, so a
        /// poll is not sized to exactly the limit.
        #[test]
        fn the_shell_description_states_a_margin_under_the_budget() {
            let tools = DeveloperServer::tool_router().list_all();
            let shell = tools.iter().find(|tool| tool.name == "shell").unwrap();
            let description = shell.description.as_deref().unwrap_or_default();
            assert!(description.contains("240s by default"), "{description}");
            assert!(description.contains("any sleep included"), "{description}");
            assert!(description.contains("under about 200s"), "{description}");
            assert!(
                description.contains("refused without running"),
                "{description}"
            );
        }
    }

    /// Issue #72, the visibility half: a foreground command is listed as active
    /// work while it runs — the one kind of long-running work that had no entry,
    /// which is why an unexpectedly expensive one was invisible.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn a_running_foreground_command_is_listed_as_active_work() {
        use crate::active_work::{active_work, ActiveWorkKind};

        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // A marker unique to this test, so the assertion is immune to any
            // other work registered concurrently in the process-wide registry.
            let marker = "br72-active-work-probe";
            let command = format!("sleep 30 # {marker}");

            let server_clone = server.clone();
            let context = RequestContext {
                ct: Default::default(),
                id: NumberOrString::Number(722),
                meta: Default::default(),
                extensions: Default::default(),
                peer: peer.clone(),
            };
            let shell_task = tokio::spawn(async move {
                server_clone
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command,
                            background: None,
                            timeout_secs: None,
                            label: None,
                        }),
                        context,
                    )
                    .await
            });

            let mine = |items: Vec<crate::active_work::ActiveWorkItem>| {
                items
                    .into_iter()
                    .find(|i| i.detail.as_deref().is_some_and(|d| d.contains(marker)))
            };

            let deadline = Instant::now() + Duration::from_secs(20);
            let mut entry = None;
            while entry.is_none() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
                entry = mine(active_work().list());
            }
            let entry =
                entry.expect("a running foreground command must appear in the active-work view");
            assert_eq!(entry.kind, ActiveWorkKind::ForegroundCommand);
            assert!(entry.id.starts_with("fg-"), "id: {}", entry.id);
            assert!(
                entry.cancellable,
                "the entry must carry a cancel action, or the view cannot stop it"
            );

            // Cancelling through the registry kills the command's process group.
            assert!(active_work().cancel(&entry.id));
            let ended = timeout(Duration::from_secs(10), shell_task).await;
            assert!(
                ended.is_ok(),
                "cancelling the active-work entry must stop the command"
            );

            // And the entry must not outlive the command.
            let deadline = Instant::now() + Duration::from_secs(5);
            while mine(active_work().list()).is_some() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                mine(active_work().list()).is_none(),
                "a finished command must be deregistered, not left as a phantom entry"
            );

            cleanup_test_service(running_service, peer);
        });
    }

    /// A tool call from a chat, stamped the way Biorouter's MCP client stamps
    /// every call it dispatches: the chat's id on the call's `_meta`.
    ///
    /// The key is spelled out rather than borrowed from `SESSION_ID_META_KEY`
    /// on purpose: it is the WIRE spelling the `biorouter` crate's client
    /// writes, and a reader whose constant drifted from it must fail here
    /// rather than agree with itself.
    fn context_from_chat(
        peer: &rmcp::service::Peer<RoleServer>,
        request: i64,
        session_id: &str,
    ) -> RequestContext<RoleServer> {
        let mut meta = rmcp::model::Meta::default();
        meta.0.insert(
            "biorouter-session-id".to_string(),
            serde_json::Value::String(session_id.to_string()),
        );
        RequestContext {
            ct: Default::default(),
            id: NumberOrString::Number(request),
            meta,
            extensions: Default::default(),
            peer: peer.clone(),
        }
    }

    /// Issue #56: `GET /active_work` shows a row only to a caller that could
    /// open the chat the row belongs to, and treats a row that names no chat as
    /// a private chat's. So a foreground command has to say which chat ran it —
    /// or every command from every chat is withheld from every caller that
    /// cannot open a private one, the public chat's own client included.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn a_running_foreground_command_names_the_chat_that_ran_it() {
        use crate::active_work::active_work;

        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let marker = "br56-foreground-owner-probe";
            let command = format!("sleep 30 # {marker}");
            let context = context_from_chat(&peer, 5601, "20260911_4242");
            let server_clone = server.clone();
            let shell_task = tokio::spawn(async move {
                server_clone
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command,
                            background: None,
                            timeout_secs: None,
                            label: None,
                        }),
                        context,
                    )
                    .await
            });

            let mine = || {
                active_work()
                    .list()
                    .into_iter()
                    .find(|i| i.detail.as_deref().is_some_and(|d| d.contains(marker)))
            };
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut entry = None;
            while entry.is_none() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
                entry = mine();
            }
            let entry =
                entry.expect("a running foreground command must appear in the active-work view");
            // Stopped before the assertion, so a failure leaves no sleep behind.
            assert!(active_work().cancel(&entry.id));
            let _ = timeout(Duration::from_secs(10), shell_task).await;
            assert_eq!(
                entry.session_id.as_deref(),
                Some("20260911_4242"),
                "a foreground command's active-work row does not name the chat that ran it"
            );

            cleanup_test_service(running_service, peer);
        });
    }

    /// …and the same for a background job, which outlives the call that
    /// started it, so it is the row most likely to be listed long after.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn a_background_job_names_the_chat_that_started_it() {
        use crate::active_work::active_work;

        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let marker = "br56-background-owner-probe";
            let started = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: format!("sleep 30 # {marker}"),
                        background: Some(true),
                        timeout_secs: None,
                        label: None,
                    }),
                    context_from_chat(&peer, 5602, "20260911_4343"),
                )
                .await;
            assert!(started.is_ok(), "{started:?}");
            let entry = active_work()
                .list()
                .into_iter()
                .find(|i| i.detail.as_deref().is_some_and(|d| d.contains(marker)))
                .expect("a background job must appear in the active-work view");
            assert!(active_work().cancel(&entry.id));
            assert_eq!(
                entry.session_id.as_deref(),
                Some("20260911_4343"),
                "a background job's active-work row does not name the chat that started it"
            );

            cleanup_test_service(running_service, peer);
        });
    }

    /// Issue #72: dropping the shell tool's future must take the command's whole
    /// process tree with it.
    ///
    /// `kill_on_drop(true)` only SIGKILLs the direct child — the `$SHELL -c …`
    /// process. Anything that shell forked (the `sh -c 'sleep …'` grandchild
    /// here, `find`'s worker in the report) is reparented to init and runs to
    /// completion with nobody waiting for it. The shell is spawned into its own
    /// process group, so one `killpg` takes the tree; nothing was doing it.
    ///
    /// The future is dropped rather than cancelled on purpose: the cooperative
    /// cancellation path (`on_cancelled`) already reaps the group. This is the
    /// path that stays broken when cancellation never arrives — the extension is
    /// being torn down, the transport closed, an outer layer gave up.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn dropping_the_shell_future_reaps_the_whole_process_tree() {
        run_shell_test(|| async {
            let dir = tempfile::tempdir().unwrap();
            let server = create_test_server().with_working_dir(dir.path().to_path_buf());
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();
            let started = dir.path().join("started");
            let command = shell_tree(dir.path());

            let server_clone = server.clone();
            let context = RequestContext {
                ct: Default::default(),
                id: NumberOrString::Number(72),
                meta: Default::default(),
                extensions: Default::default(),
                peer: peer.clone(),
            };
            let shell_task = tokio::spawn(async move {
                server_clone
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command,
                            background: None,
                            timeout_secs: None,
                            label: None,
                        }),
                        context,
                    )
                    .await
            });

            // Wait until the tree is actually up, or the test proves nothing.
            let deadline = Instant::now() + Duration::from_secs(20);
            while !started.exists() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(started.exists(), "the shell command never started");

            // Drop the tool future without going through cancellation at all.
            shell_task.abort();
            let joined = shell_task.await;

            assert_tree_reaped(dir.path()).await;
            assert!(matches!(joined, Err(error) if error.is_cancelled()));

            cleanup_test_service(running_service, peer);
        });
    }

    #[test]
    #[serial]
    #[cfg(unix)] // Unix-specific test using shell commands
    fn test_child_process_cancellation() {
        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let request_id = NumberOrString::Number(456);

            let context = RequestContext {
                ct: Default::default(),
                id: request_id.clone(),
                meta: Default::default(),
                extensions: Default::default(),
                peer: peer.clone(),
            };

            // Start a command that spawns child processes
            let server_clone = server.clone();
            let shell_task = tokio::spawn(async move {
                server_clone
                    .shell(
                        Parameters(ShellParams {
                            working_directory: None,
                            command: "bash -c 'sleep 60 & wait'".to_string(),
                            background: None,
                            timeout_secs: None,
                            label: None,
                        }),
                        context,
                    )
                    .await
            });

            // Give the command time to start and spawn child processes
            tokio::time::sleep(Duration::from_millis(300)).await;

            let start_time = Instant::now();

            // Cancel the command
            let cancel_params = CancelledNotificationParam {
                request_id,
                reason: Some("test cancellation".to_string()),
            };

            let notification_context = NotificationContext {
                peer: peer.clone(),
                meta: Default::default(),
                extensions: Default::default(),
            };

            server
                .on_cancelled(cancel_params, notification_context)
                .await;

            // Wait for completion
            let result = timeout(Duration::from_secs(5), shell_task).await;
            let elapsed = start_time.elapsed();

            assert!(result.is_ok(), "Shell task should complete within timeout");
            assert!(
                elapsed < Duration::from_secs(5),
                "Command with child processes should be cancelled quickly, took {:?}",
                elapsed
            );

            cleanup_test_service(running_service, peer);
        });
    }

    #[test]
    #[serial]
    fn test_cancel_nonexistent_process() {
        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            // Try to cancel a process that doesn't exist
            let cancel_params = CancelledNotificationParam {
                request_id: NumberOrString::Number(999),
                reason: Some("test cancellation".to_string()),
            };

            let notification_context = NotificationContext {
                peer: peer.clone(),
                meta: Default::default(),
                extensions: Default::default(),
            };

            // This should not panic or cause issues
            server
                .on_cancelled(cancel_params, notification_context)
                .await;

            // Verify no processes are tracked
            let processes = server.running_processes.read().await;
            assert!(processes.is_empty(), "No processes should be tracked");

            cleanup_test_service(running_service, peer);
        });
    }

    #[test]
    #[serial]
    #[cfg(unix)]
    fn test_successful_shell_command_completion() {
        run_shell_test(|| async {
            let server = create_test_server();
            let running_service = serve_directly(server.clone(), create_test_transport(), None);
            let peer = running_service.peer().clone();

            let context = RequestContext {
                ct: Default::default(),
                id: NumberOrString::Number(789),
                meta: Default::default(),
                extensions: Default::default(),
                peer: peer.clone(),
            };

            // Run a quick command that should complete successfully
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: "echo 'Hello, World!'".to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    context,
                )
                .await;

            assert!(
                result.is_ok(),
                "Simple shell command should succeed: {:?}",
                result
            );

            // Verify no processes are left tracked after completion
            let processes = server.running_processes.read().await;
            assert!(
                !processes.contains_key("789"),
                "Process should be cleaned up after completion"
            );

            cleanup_test_service(running_service, peer);
        });
    }

    /// The live line keeps the command's indentation: only the terminator comes
    /// off, and a whitespace-only line is still not streamed.
    #[test]
    fn streamed_shell_line_removes_only_the_line_terminator() {
        assert_eq!(streamed_shell_line("plain\n"), Some("plain"));
        assert_eq!(
            streamed_shell_line("  daemon         \n"),
            Some("  daemon         "),
            "leading and trailing spaces are the command's, not ours to remove"
        );
        assert_eq!(streamed_shell_line("\tTabbed\n"), Some("\tTabbed"));
        assert_eq!(streamed_shell_line("crlf line\r\n"), Some("crlf line"));
        assert_eq!(
            streamed_shell_line("    no terminator"),
            Some("    no terminator")
        );
        // Only ONE terminator: a `\r` that is not part of the final `\r\n`
        // belongs to the line (a progress bar's carriage return, say).
        assert_eq!(streamed_shell_line("a\r\r\n"), Some("a\r"));
        assert_eq!(streamed_shell_line("\n"), None);
        assert_eq!(streamed_shell_line("\r\n"), None);
        assert_eq!(streamed_shell_line("   \t  \n"), None);
        assert_eq!(streamed_shell_line(""), None);
    }

    /// `seq` is additive: the three fields a client already reads keep their
    /// names and values.
    #[test]
    fn shell_output_notification_data_is_the_old_shape_plus_seq() {
        let data = shell_output_notification_data("stderr", "  warning: x", 7, None);
        assert_eq!(
            data,
            serde_json::json!({
                "type": "shell_output",
                "stream": "stderr",
                "output": "  warning: x",
                "seq": 7,
            })
        );
    }

    /// `progress_token` is additive too: present exactly when the call had
    /// one, in the JSON form the client sent it (a number stays a number), and
    /// the old fields are untouched.
    #[test]
    fn shell_output_notification_data_echoes_the_progress_token() {
        let numeric = ProgressToken(NumberOrString::Number(41));
        assert_eq!(
            shell_output_notification_data("stdout", "line", 0, Some(&numeric)),
            serde_json::json!({
                "type": "shell_output",
                "stream": "stdout",
                "output": "line",
                "seq": 0,
                "progress_token": 41,
            })
        );
        let text = ProgressToken(NumberOrString::String("tok-7".into()));
        assert_eq!(
            shell_output_notification_data("stderr", "e", 3, Some(&text))["progress_token"],
            serde_json::json!("tok-7")
        );
        assert!(
            shell_output_notification_data("stdout", "line", 0, None)
                .get("progress_token")
                .is_none(),
            "a call without a token must not grow the key"
        );
    }

    /// A transport whose client half is read line by line, handing every
    /// JSON-RPC frame the server writes to the returned receiver.
    fn capturing_test_transport() -> (
        tokio::io::DuplexStream,
        tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    ) {
        use tokio::io::AsyncBufReadExt;

        let (client, server) = tokio::io::duplex(64 * 1024);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(client).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(frame) = serde_json::from_str::<serde_json::Value>(&line) {
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
            }
        });
        (server, rx)
    }

    /// The e11 self-test's live view flattened `crew --help`: every indented
    /// line reached the terminal trimmed. Drive the real tool over a real
    /// transport and read what a client receives: indentation intact, blank and
    /// whitespace-only lines not streamed, and `seq` counting exactly the
    /// streamed lines, 0..n-1, in the order the command printed them.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn shell_streams_lines_with_indentation_and_contiguous_seq() {
        run_shell_test(|| async {
            let tmp = tempfile::tempdir().unwrap();
            let server = DeveloperServer::new().with_working_dir(tmp.path().to_path_buf());
            let (transport, mut frames) = capturing_test_transport();
            let running_service = serve_directly(server.clone(), transport, None);
            let peer = running_service.peer().clone();

            let command = r"printf 'Usage: tool\n\nCommands:\n  daemon         \n  status         Show state\n\n    deeper\n\tTabbed\n   \ncrlf line\r\nlast\n'";
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: command.to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(5151),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;
            assert!(result.is_ok(), "printf should succeed: {result:?}");

            let expected = [
                "Usage: tool",
                "Commands:",
                "  daemon         ",
                "  status         Show state",
                "    deeper",
                "\tTabbed",
                "crlf line",
                "last",
            ];

            // The tool returning means every notification was handed to the
            // peer, not that the reader has seen it yet.
            let mut streamed: Vec<(u64, String, String)> = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while streamed.len() < expected.len() {
                let frame = tokio::time::timeout_at(deadline, frames.recv())
                    .await
                    .expect("every streamed line should reach the client")
                    .expect("the capture task ended early");
                if frame["method"] != "notifications/message" {
                    continue;
                }
                let data = &frame["params"]["data"];
                if data["type"] != "shell_output" {
                    continue;
                }
                streamed.push((
                    data["seq"].as_u64().expect("seq is an unsigned integer"),
                    data["stream"].as_str().unwrap_or_default().to_string(),
                    data["output"].as_str().unwrap_or_default().to_string(),
                ));
            }

            // Nothing beyond the expected lines (no blank line slipped through).
            let extra = tokio::time::timeout(Duration::from_millis(200), async {
                loop {
                    match frames.recv().await {
                        Some(frame)
                            if frame["method"] == "notifications/message"
                                && frame["params"]["data"]["type"] == "shell_output" =>
                        {
                            return Some(frame)
                        }
                        Some(_) => continue,
                        None => return None,
                    }
                }
            })
            .await;
            assert!(
                !matches!(extra, Ok(Some(_))),
                "no line beyond the non-blank ones may be streamed, got {extra:?}"
            );

            let outputs: Vec<&str> = streamed.iter().map(|(_, _, o)| o.as_str()).collect();
            assert_eq!(outputs, expected, "each line exactly as printed");
            let seqs: Vec<u64> = streamed.iter().map(|(s, _, _)| *s).collect();
            assert_eq!(
                seqs,
                (0..expected.len() as u64).collect::<Vec<_>>(),
                "seq counts the streamed lines from 0, in order"
            );
            assert!(streamed.iter().all(|(_, stream, _)| stream == "stdout"));

            cleanup_test_service(running_service, peer);
        });
    }

    /// D14: every live line names the tool call it belongs to. Drive the real
    /// tool with a request that carries a progress token, as Biorouter's
    /// client always sends one, and read what a client receives: every
    /// `shell_output` line carries that token, so a client running two calls
    /// on one connection can deliver each line to its own call.
    #[test]
    #[serial]
    #[cfg(unix)]
    fn shell_lines_carry_the_calls_progress_token() {
        run_shell_test(|| async {
            let tmp = tempfile::tempdir().unwrap();
            let server = DeveloperServer::new().with_working_dir(tmp.path().to_path_buf());
            let (transport, mut frames) = capturing_test_transport();
            let running_service = serve_directly(server.clone(), transport, None);
            let peer = running_service.peer().clone();

            let mut meta = rmcp::model::Meta::new();
            meta.set_progress_token(ProgressToken(NumberOrString::Number(7031)));
            let result = server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command: "printf 'one\\ntwo\\nthree\\n'".to_string(),
                        background: None,
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct: Default::default(),
                        id: NumberOrString::Number(7030),
                        meta,
                        extensions: Default::default(),
                        peer: peer.clone(),
                    },
                )
                .await;
            assert!(result.is_ok(), "printf should succeed: {result:?}");

            let mut tokens = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while tokens.len() < 3 {
                let frame = tokio::time::timeout_at(deadline, frames.recv())
                    .await
                    .expect("every streamed line should reach the client")
                    .expect("the capture task ended early");
                if frame["method"] == "notifications/message"
                    && frame["params"]["data"]["type"] == "shell_output"
                {
                    tokens.push(frame["params"]["data"]["progress_token"].clone());
                }
            }
            assert_eq!(
                tokens,
                vec![serde_json::json!(7031); 3],
                "each line echoes the call's own token, in the form it was sent"
            );

            cleanup_test_service(running_service, peer);
        });
    }

    #[cfg(unix)]
    mod issues536_538 {
        use super::*;

        type ShellOutcome = Result<CallToolResult, ErrorData>;

        fn text(result: &CallToolResult) -> String {
            result
                .content
                .iter()
                .filter_map(|content| content.as_text().map(|text| text.text.as_str()))
                .collect::<Vec<_>>()
                .join("\n")
        }

        async fn call(
            server: DeveloperServer,
            peer: rmcp::service::Peer<RoleServer>,
            command: String,
            background: bool,
            ct: CancellationToken,
        ) -> ShellOutcome {
            server
                .shell(
                    Parameters(ShellParams {
                        working_directory: None,
                        command,
                        background: Some(background),
                        timeout_secs: None,
                        label: None,
                    }),
                    RequestContext {
                        ct,
                        id: NumberOrString::Number(536538),
                        meta: Default::default(),
                        extensions: Default::default(),
                        peer,
                    },
                )
                .await
        }

        async fn marker(path: &std::path::Path, seconds: u64) -> bool {
            timeout(Duration::from_secs(seconds), async {
                while !path.exists() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .is_ok()
        }

        async fn finish(
            task: &mut tokio::task::JoinHandle<ShellOutcome>,
            ct: &CancellationToken,
        ) -> Option<ShellOutcome> {
            if let Ok(result) = timeout(Duration::from_secs(20), &mut *task).await {
                return result.ok();
            }
            ct.cancel();
            if timeout(Duration::from_secs(5), &mut *task).await.is_err() {
                task.abort();
                let _ = task.await;
            }
            None
        }

        async fn group_absent(owner_file: &std::path::Path) -> bool {
            let Some(pid) = fs::read_to_string(owner_file)
                .ok()
                .and_then(|value| value.trim().parse::<i32>().ok())
                .filter(|pid| *pid > 1)
            else {
                return false;
            };
            timeout(Duration::from_secs(5), async {
                loop {
                    // The nonce-directory marker is written by our own group leader.
                    let result = unsafe { libc::kill(-pid, 0) };
                    if result == -1
                        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .is_ok()
        }

        fn log_path(reply: &str) -> Option<PathBuf> {
            reply.split_whitespace().find_map(|word| {
                let path = PathBuf::from(word.trim_matches(|c: char| {
                    matches!(c, '`' | '\'' | '"' | ',' | ';' | '(' | ')' | '.')
                }));
                (path.is_absolute() && path.is_file()).then_some(path)
            })
        }

        fn terminal(log: &str, status: i32) -> bool {
            log.contains(&format!("status {status}")) || log.contains(&format!("exited({status})"))
        }

        #[test]
        #[serial]
        fn issue536_shell_exit_returns_before_pipe_eof_without_breaking_the_late_writer() {
            run_shell_test(|| async {
                let dir = tempfile::tempdir().unwrap();
                fs::write(
                    dir.path().join("holder.sh"),
                    "i=0\nwhile [ ! -f release ] && [ \"$i\" -lt 240 ]; do\n  sleep 0.05\n  i=$((i+1))\ndone\nprintf 'late-writer\\n' || exit 41\n: > writer-done\n",
                )
                .unwrap();
                let server = create_test_server()
                    .with_working_dir(dir.path().to_path_buf())
                    .with_foreground_timeout(Some(Duration::from_secs(30)));
                let service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = service.peer().clone();
                let ct = CancellationToken::new();
                let mut task = tokio::spawn(call(
                    server,
                    peer.clone(),
                    "printf '%s\\n' $$ > owner; nohup sh holder.sh & printf 'foreground-ready\\n'; exit 0".to_string(),
                    false,
                    ct.clone(),
                ));
                let early = timeout(Duration::from_secs(4), &mut task).await;
                let returned_before_release = early.is_ok();
                fs::write(dir.path().join("release"), b"release").unwrap();
                let result = match early {
                    Ok(result) => result.ok(),
                    Err(_) => finish(&mut task, &ct).await,
                };
                let writer_finished = marker(&dir.path().join("writer-done"), 15).await;
                let absent = group_absent(&dir.path().join("owner")).await;
                cleanup_test_service(service, peer);

                assert!(
                    writer_finished,
                    "closing a held pipe must not kill its late writer"
                );
                assert!(
                    absent,
                    "the finite fixture's exact owned group must be gone"
                );
                assert!(
                    returned_before_release,
                    "the exited shell must not await pipe EOF"
                );
                let result = result.expect("bounded shell task must finish").unwrap();
                assert_eq!(result.is_error, Some(false));
                let reply = text(&result);
                assert!(reply.contains("foreground-ready"));
                assert!(!reply.contains("late-writer"));
                assert!(reply.to_ascii_lowercase().contains("pipe"));
                assert!(
                    !reply.contains("shell_status"),
                    "this leftover is not a registered job"
                );
            });
        }

        #[test]
        #[serial]
        fn issue536_closed_pipes_do_not_disable_the_live_shell_watchdog() {
            run_shell_test(|| async {
                let dir = tempfile::tempdir().unwrap();
                let server = create_test_server()
                    .with_working_dir(dir.path().to_path_buf())
                    .with_foreground_timeout(Some(Duration::from_millis(500)));
                let service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = service.peer().clone();
                let ct = CancellationToken::new();
                let started = Instant::now();
                let mut task = tokio::spawn(call(
                    server,
                    peer.clone(),
                    "printf '%s\\n' $$ > owner; exec 1>&- 2>&-; i=0; while [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i+1)); done; : > survived".to_string(),
                    false,
                    ct.clone(),
                ));
                let result = finish(&mut task, &ct).await;
                let elapsed = started.elapsed();
                let absent = group_absent(&dir.path().join("owner")).await;
                cleanup_test_service(service, peer);

                assert!(
                    absent,
                    "the exact owned group must be gone before assertions"
                );
                assert!(
                    elapsed < Duration::from_secs(3),
                    "EOF must not suspend the watchdog"
                );
                let error = result
                    .expect("bounded shell task must finish")
                    .expect_err("the live shell exceeded its budget");
                assert!(error.message.contains("foreground limit"));
                assert!(!dir.path().join("survived").exists());
            });
        }

        #[test]
        #[serial]
        fn issue537_watchdog_returns_a_bounded_unicode_tail_and_nonretryable_envelope() {
            run_shell_test(|| async {
                let dir = tempfile::tempdir().unwrap();
                let server = create_test_server()
                    .with_working_dir(dir.path().to_path_buf())
                    .with_foreground_timeout(Some(Duration::from_secs(2)));
                let service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = service.peer().clone();
                let ct = CancellationToken::new();
                let mut task = tokio::spawn(call(
                    server,
                    peer.clone(),
                    "printf '%s\\n' $$ > owner; i=1; while [ \"$i\" -le 300 ]; do printf 'stream-%05d-終\\n' \"$i\"; i=$((i+1)); done; printf 'tail-終-marker\\n'; : > output-ready; i=0; while [ \"$i\" -lt 160 ]; do sleep 0.05; i=$((i+1)); done; : > survived".to_string(),
                    false,
                    ct.clone(),
                ));
                let result = finish(&mut task, &ct).await;
                let absent = group_absent(&dir.path().join("owner")).await;
                cleanup_test_service(service, peer);

                assert!(absent, "the exact watchdog-owned group must be gone");
                assert!(dir.path().join("output-ready").exists());
                assert!(!dir.path().join("survived").exists());
                let error = result
                    .expect("bounded shell task must finish")
                    .expect_err("watchdog remains an Err(ErrorData)");
                assert!(error.message.contains("stream-00300-終"));
                assert!(error.message.contains("tail-終-marker"));
                assert!(error.message.contains("stream-00001-終"));
                assert!(error.message.chars().count() <= SHELL_PREVIEW_MAX_CHARS + 2_400);
                assert!(error.message.lines().count() <= SHELL_INLINE_MAX_LINES + 25);
                assert!(error.message.contains("background=true"));
                let envelope = error.data.as_ref().and_then(|data| data.get("error"));
                assert_eq!(
                    envelope
                        .and_then(|value| value.get("kind"))
                        .and_then(|value| value.as_str()),
                    Some("timeout")
                );
                assert_eq!(
                    envelope
                        .and_then(|value| value.get("retryable"))
                        .and_then(|value| value.as_bool()),
                    Some(false)
                );
            });
        }

        #[test]
        #[serial]
        fn a_job_that_fails_in_the_start_window_carries_no_job_key() {
            run_shell_test(|| async {
                let dir = tempfile::tempdir().unwrap();
                let server = create_test_server().with_working_dir(dir.path().to_path_buf());
                let service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = service.peer().clone();
                let ct = CancellationToken::new();
                let mut task = tokio::spawn(call(
                    server.clone(),
                    peer.clone(),
                    "printf 'synthetic-failure-detail\\n' >&2; exit 7".to_string(),
                    true,
                    ct.clone(),
                ));
                let result = finish(&mut task, &ct).await;
                // This private manager read is teardown, not a tool granted to the model.
                let completed = server.background_jobs.wait("job-1", 5).await;
                let reply = result
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .map(text);
                let log = reply
                    .as_deref()
                    .and_then(log_path)
                    .and_then(|path| fs::read_to_string(path).ok());
                cleanup_test_service(service, peer);

                assert!(completed.unwrap().contains("exited(7)"));
                let result = result
                    .expect("bounded background call must finish")
                    .unwrap();
                assert_eq!(result.is_error, Some(true));
                assert!(result
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.0.get("io.biorouter/job"))
                    .is_none());
                assert_eq!(
                    result.structured_content.unwrap()["error"]["kind"],
                    "tool_failure"
                );
                let reply = reply.unwrap();
                assert!(reply.contains("synthetic-failure-detail"));
                assert!(terminal(&reply, 7));
                let log = log.expect("the reply must expose the existing private bounded log");
                assert!(log.contains("synthetic-failure-detail"));
                assert!(terminal(&log, 7));
            });
        }

        #[test]
        #[serial]
        fn background_start_returns_the_job_contract() {
            use std::os::unix::fs::PermissionsExt;

            run_shell_test(|| async {
                let dir = tempfile::tempdir().unwrap();
                let server = create_test_server().with_working_dir(dir.path().to_path_buf());
                let service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = service.peer().clone();
                let ct = CancellationToken::new();
                let mut task = tokio::spawn(call(
                    server.clone(),
                    peer.clone(),
                    "printf '%s\\n' $$ > owner; printf 'running-output\\n'; : > started; i=0; while [ ! -f release ] && [ \"$i\" -lt 240 ]; do sleep 0.05; i=$((i+1)); done; printf 'completed-output\\n'; exit 0".to_string(),
                    true,
                    ct.clone(),
                ));
                let early = timeout(Duration::from_secs(4), &mut task).await;
                let returned_before_release = early.is_ok();
                let result = match early {
                    Ok(result) => result.ok(),
                    Err(_) => {
                        fs::write(dir.path().join("release"), b"release").unwrap();
                        finish(&mut task, &ct).await
                    }
                };
                let started = marker(&dir.path().join("started"), 2).await;
                let reply = result
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .map(text);
                let path = reply.as_deref().and_then(log_path);
                let partial = if let Some(path) = &path {
                    let _ = timeout(Duration::from_secs(2), async {
                        while !fs::read_to_string(path)
                            .unwrap_or_default()
                            .contains("running-output")
                        {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    })
                    .await;
                    fs::read_to_string(path).ok()
                } else {
                    None
                };
                let mode = path
                    .as_ref()
                    .and_then(|path| fs::metadata(path).ok())
                    .map(|meta| meta.permissions().mode() & 0o777);
                fs::write(dir.path().join("release"), b"release").unwrap();
                let completed = server.background_jobs.wait("job-1", 5).await;
                let absent = group_absent(&dir.path().join("owner")).await;
                let final_log = path.as_ref().and_then(|path| fs::read_to_string(path).ok());
                let second_ct = CancellationToken::new();
                let mut second_task = tokio::spawn(call(
                    server.clone(),
                    peer.clone(),
                    "printf 'second-job\\n'".to_string(),
                    true,
                    second_ct.clone(),
                ));
                let second = finish(&mut second_task, &second_ct).await;
                let second_completed = server.background_jobs.wait("job-2", 5).await;
                let second_path = second
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .map(text)
                    .as_deref()
                    .and_then(log_path);
                cleanup_test_service(service, peer);

                assert!(started);
                assert!(absent, "the finite job's exact owned group must be gone");
                assert!(
                    returned_before_release,
                    "a running job must return while its finite child is held"
                );
                assert!(completed.unwrap().contains("exited(0)"));
                assert!(second_completed.unwrap().contains("exited(0)"));
                let start = result
                    .expect("bounded background call must finish")
                    .unwrap();
                assert_eq!(start.is_error, Some(false));
                assert_eq!(
                    start.structured_content.unwrap(),
                    serde_json::json!({"job_id": "job-1", "kind": "shell", "log_path": path.as_ref().unwrap()})
                );
                assert_eq!(
                    start.meta.unwrap().0["io.biorouter/job"],
                    serde_json::json!({
                        "version": 1, "id": "job-1",
                        "check": {"tool": "shell_status", "arguments": {"job_id": "job-1"}}
                    })
                );
                let early_success = second.unwrap().unwrap();
                assert_eq!(early_success.is_error, Some(false));
                assert!(early_success.structured_content.is_none());
                assert!(early_success
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.0.get("io.biorouter/job"))
                    .is_none());
                let partial =
                    partial.expect("running output must be readable without shell_status");
                assert!(partial.contains("running-output"));
                assert!(!partial.contains("completed-output"));
                assert!(
                    !terminal(&partial, 0),
                    "a held job must not claim an exit status"
                );
                assert_eq!(mode, Some(0o600));
                let path = path.unwrap();
                let temp_root = std::env::temp_dir().canonicalize().unwrap();
                assert!(path.canonicalize().unwrap().starts_with(temp_root));
                assert_ne!(
                    path,
                    second_path.expect("each new job must expose its own log")
                );
                let final_log = final_log.unwrap();
                assert!(final_log.contains("completed-output"));
                assert!(terminal(&final_log, 0));
            });
        }
        #[test]
        #[serial]
        fn shell_status_carries_the_operation_envelope_in_meta_only() {
            run_shell_test(|| async {
                let server = create_test_server();
                for (command, expected, description) in [
                    ("printf 'done\\n'; exit 0", "completed", "exited(0)"),
                    ("printf 'failed\\n'; exit 7", "failed", "exited(7)"),
                    ("sleep 10", "cancelled", "killed"),
                ] {
                    let id = server
                        .background_jobs
                        .spawn(command, None, None, None)
                        .await
                        .unwrap();
                    if expected == "cancelled" {
                        server.background_jobs.kill(&id).await.unwrap();
                    }
                    let status = server
                        .shell_status(Parameters(ShellStatusParams {
                            job_id: Some(id.clone()),
                            timeout_secs: Some(12),
                        }))
                        .await
                        .unwrap();
                    assert_eq!(status.is_error, Some(false));
                    assert!(status.structured_content.is_none());
                    assert!(text(&status).contains(description));
                    let operation = &status.meta.unwrap().0["io.biorouter/operation"];
                    assert_eq!(operation["version"], 1);
                    assert_eq!(operation["id"], id);
                    assert_eq!(operation["status"], expected);
                    if expected == "failed" {
                        assert_eq!(operation["error"]["code"], "exit_status");
                        assert_eq!(operation["error"]["kind"], "tool_failure");
                        assert_eq!(operation["error"]["retryable"], false);
                    } else {
                        assert!(operation.get("error").is_none());
                    }
                }
            });
        }

        #[test]
        #[serial]
        fn leading_sleep_refusal_uses_the_effective_limit() {
            run_shell_test(|| async {
                let server = create_test_server().with_foreground_timeout(None);
                let service = serve_directly(server.clone(), create_test_transport(), None);
                let peer = service.peer().clone();
                let invoke = |command: &str| {
                    server.shell(
                        Parameters(ShellParams {
                            command: command.to_string(),
                            working_directory: None,
                            background: None,
                            timeout_secs: Some(1),
                            label: None,
                        }),
                        RequestContext {
                            ct: Default::default(),
                            id: NumberOrString::Number(537),
                            meta: Default::default(),
                            extensions: Default::default(),
                            peer: peer.clone(),
                        },
                    )
                };
                let refusal = invoke("sleep 8").await.unwrap_err();
                let started = Instant::now();
                let timeout = invoke("printf 'started\\n'; sleep 8").await.unwrap_err();
                let elapsed = started.elapsed();
                cleanup_test_service(service, peer);
                assert_eq!(refusal.code, ErrorCode::INVALID_PARAMS);
                assert!(
                    timeout.message.contains("1s foreground limit"),
                    "{}",
                    timeout.message
                );
                assert!(elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(5));
            });
        }

        #[test]
        fn issue538_background_guidance_describes_a_shell_readable_log() {
            let tools = DeveloperServer::tool_router().list_all();
            let shell = tools.iter().find(|tool| tool.name == "shell").unwrap();
            assert!(shell
                .description
                .as_deref()
                .unwrap_or_default()
                .contains("log"));
            let schema = serde_json::to_value(&shell.input_schema).unwrap();
            let background = schema
                .get("properties")
                .and_then(|value| value.get("background"));
            let description = background
                .and_then(|value| value.get("description"))
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            assert!(
                description.contains("log"),
                "background=true must describe an observable route without companion grants"
            );
            let timeout_message = crate::developer::shell::foreground_timeout_message(
                "synthetic-command",
                Duration::from_secs(2),
                Duration::from_secs(2),
            );
            assert!(timeout_message.contains("background=true"));
            assert!(timeout_message.contains("log") || timeout_message.contains("file"));
        }
    }
}
