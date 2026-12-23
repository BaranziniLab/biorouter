//! Where Biorouter keeps its own logs, who may read them and how large they grow.
//!
//! A log says what the program did, never what a chat said: no conversation, message, tool argument
//! or tool result belongs in one, at any level the program runs at by default. Two test binaries,
//! `cli_keeps_chat_text_out_of_logs` and `daemon_keeps_chat_text_out_of_logs`, hold the command
//! line, ACP and the daemon to that. The folder is treated as sensitive all the same:
//!
//! - on macOS and Linux the folders are 0700 and the files 0600, and what an earlier version left
//!   readable by others is tightened at the next start (on Windows the profile folder's own
//!   permissions already keep other accounts out);
//! - a process that has written [`MAX_FILE_BYTES`], or has run past midnight, goes on in a new file,
//!   and removes its own oldest file past [`MAX_PROCESS_BYTES`] or [`MAX_AGE`];
//! - a day's folder is removed two weeks after its last file was opened, when a process starts;
//! - each file starts with [`FORMAT_LINE`], which a log written before 1.96.1 does not have. Such a
//!   log can hold what a chat said, so the diagnostics bundle carries none of it.
//!
//! An agent may not open the folder: see [`crate::security::session_store`].

use crate::config::paths::Paths;
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// How large one log file grows before its process goes on in the next one.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// How much one process keeps. Past it, that process removes its own oldest file, and never a file
/// another process wrote.
const MAX_PROCESS_BYTES: u64 = 100 * 1024 * 1024;

/// How long one process keeps a file it has finished, as [`cleanup_old_logs`] does a day's folder.
const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// The first line of every log file, in the form of the command line's own JSON lines. Change it when
/// what a log may hold changes, so that [`has_current_format`] tells the older files apart.
pub(crate) const FORMAT_LINE: &str = "{\"biorouter_log_format\":2}\n";

/// Was this log written under the rule at the top of this module?
pub(crate) fn has_current_format(log: &Path) -> io::Result<bool> {
    let mut first = Vec::new();
    File::open(log)?
        .take(FORMAT_LINE.len() as u64)
        .read_to_end(&mut first)?;
    Ok(first == FORMAT_LINE.as_bytes())
}

/// Filter directives for libraries whose warnings quote what they carry. Both default filters add
/// them to "everything else at WARN". `RUST_LOG` replaces the default filter, these included.
///
/// `rmcp::service` warns about each tool call that ended in an error, with the error's whole text.
/// Biorouter logs that outcome itself, without the text (target `tool_result`).
pub const LIBRARY_DIRECTIVES: &[&str] = &["rmcp::service=error"];

pub use biorouter_mcp::log_text::{json_error, task_error, yaml_error, Unreadable};

/// The kind of a failure, for a log: the first of its causes whose type tells, else `unknown`. Never
/// a word of its text, which can quote a reply, a setting or what a chat said. A failure that stops
/// what a person asked for is shown to them in its own words, and any other is only in the log.
pub fn error_kind(error: &anyhow::Error) -> String {
    error
        .chain()
        .find_map(known_kind)
        .unwrap_or_else(|| "unknown".to_owned())
}

fn known_kind(error: &(dyn std::error::Error + 'static)) -> Option<String> {
    use crate::providers::errors::ProviderError;

    if let Some(error) = error.downcast_ref::<ProviderError>() {
        Some(provider_error(error))
    } else if let Some(error) = error.downcast_ref::<crate::config::ConfigError>() {
        Some(error.for_log())
    } else if let Some(error) = error.downcast_ref::<crate::model::ConfigError>() {
        Some(error.for_log())
    } else if let Some(error) = error.downcast_ref::<crate::workflow::ParseError>() {
        Some(yaml_error(&error.error))
    } else if let Some(error) = error.downcast_ref::<reqwest::Error>() {
        Some(request_error(error))
    } else if let Some(error) = error.downcast_ref::<sqlx::Error>() {
        Some(match error {
            sqlx::Error::Database(error) => format!(
                "a database error (code {})",
                error.code().as_deref().unwrap_or("-")
            ),
            sqlx::Error::RowNotFound | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed => {
                error.to_string()
            }
            _ => "a database error".to_owned(),
        })
    } else {
        biorouter_mcp::log_text::known_kind(error)
    }
}

/// A provider's failure by its class. Its text can be the provider's whole reply.
pub fn provider_error(error: &crate::providers::errors::ProviderError) -> String {
    format!("a provider error ({})", error.kind().wire_code())
}

/// A web request's failure without its address, which can carry a key.
pub fn request_error(error: &reqwest::Error) -> String {
    if let Some(status) = error.status() {
        format!("HTTP {}", status.as_u16())
    } else if error.is_timeout() {
        "the request timed out".to_owned()
    } else if error.is_connect() {
        "the connection failed".to_owned()
    } else if error.is_decode() || error.is_body() {
        "the reply could not be read".to_owned()
    } else {
        "the request failed".to_owned()
    }
}

/// Why a prompt of the person's own could not be rendered, and where. The text of the error quotes
/// the prompt.
pub fn template_error(error: &minijinja::Error) -> String {
    match error.line() {
        Some(line) => format!("{} at line {line}", error.kind()),
        None => error.kind().to_string(),
    }
}

/// The code a web service gives for an error, from the body of its reply. The rest of the body can
/// quote the request, and a key is one word too, so a word with a digit in it is no code.
pub fn reply_code(body: &serde_json::Value) -> Option<String> {
    let code = |value: &serde_json::Value| {
        if value.is_number() {
            return Some(value.to_string());
        }
        let word = value.as_str()?;
        let is_a_code = word.parse::<u32>().is_ok()
            || (1..=64).contains(&word.len())
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '.'));
        is_a_code.then(|| word.to_owned())
    };
    [
        "/error/code",
        "/error/type",
        "/code",
        "/error_code",
        "/error",
    ]
    .iter()
    .filter_map(|place| body.pointer(place))
    .find_map(code)
}

/// A web service's refusal by its status and [`reply_code`].
pub fn refusal(status: u16, body: &serde_json::Value) -> String {
    match reply_code(body) {
        Some(code) => format!("HTTP {status} (code {code})"),
        None => format!("HTTP {status}"),
    }
}

/// Returns the directory where log files should be stored for a specific component.
/// Creates the directory structure if it doesn't exist, readable by this account alone.
///
/// # Arguments
///
/// * `component` - The component name (e.g., "cli", "server", "debug", "llm")
/// * `use_date_subdir` - Whether to create a date-based subdirectory
pub fn prepare_log_directory(component: &str, use_date_subdir: bool) -> Result<PathBuf> {
    prepare_log_directory_in(&Paths::in_state_dir("logs"), component, use_date_subdir)
}

/// [`prepare_log_directory`] under `base_log_dir` instead of the state dir's
/// `logs/`. Only the tests below call it: they pass a directory of their own
/// rather than moving `BIOROUTER_PATH_ROOT` (see `test_sandbox::in_a_process_of_its_own`).
fn prepare_log_directory_in(
    base_log_dir: &Path,
    component: &str,
    use_date_subdir: bool,
) -> Result<PathBuf> {
    if let Err(e) = cleanup_old_logs_in(base_log_dir, component) {
        tracing::warn!("Log cleanup failed: {}", e);
    }

    let component_dir = base_log_dir.join(component);

    let log_dir = if use_date_subdir {
        component_dir.join(today())
    } else {
        component_dir
    };

    create_private_dir(&log_dir)
        .with_context(|| format!("Failed to create log directory: {:?}", log_dir))?;

    Ok(log_dir)
}

pub fn cleanup_old_logs(component: &str) -> Result<()> {
    cleanup_old_logs_in(&Paths::in_state_dir("logs"), component)
}

fn cleanup_old_logs_in(base_log_dir: &Path, component: &str) -> Result<()> {
    let component_dir = base_log_dir.join(component);

    if !component_dir.exists() {
        return Ok(());
    }

    let two_weeks = SystemTime::now() - Duration::from_secs(14 * 24 * 60 * 60);
    let entries = fs::read_dir(&component_dir)?;

    for entry in entries.flatten() {
        let path = entry.path();

        if let Ok(metadata) = entry.metadata() {
            if let Ok(modified) = metadata.modified() {
                if modified < two_weeks && path.is_dir() {
                    if let Err(e) = fs::remove_dir_all(&path) {
                        tracing::warn!("Failed to clean up old log directory {:?}: {}", path, e);
                    }
                }
            }
        }
    }

    Ok(())
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Create `dir` and every missing folder above it for this account alone, and take other accounts'
/// access away from `dir` itself when it was there already.
pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    keep_to_this_account(dir).map(|_| ())
}

/// The options every log file is opened with: a new file is readable by this account alone.
pub(crate) fn private_file_options() -> OpenOptions {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Take other accounts' access to one path away. Answers whether there was any.
#[cfg(unix)]
fn keep_to_this_account(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)?.permissions().mode();
    if mode & 0o077 == 0 {
        return Ok(false);
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode & !0o077))?;
    Ok(true)
}

#[cfg(not(unix))]
fn keep_to_this_account(path: &Path) -> io::Result<bool> {
    fs::metadata(path).map(|_| false)
}

/// Take other accounts' access away from the log folder and what an earlier version left in it. The
/// files stay as they are otherwise; nothing is removed here. Answers what could not be changed.
///
/// The top folder goes first, because closing it closes everything below. A folder inside is done
/// after its files, so one that is already private was finished before and is not walked again. A
/// link inside the folder is left alone.
fn make_logs_private(logs: &Path) -> Vec<String> {
    fn tighten(path: &Path, problems: &mut Vec<String>) {
        if let Err(e) = keep_to_this_account(path) {
            problems.push(format!("{}: {e}", path.display()));
        }
    }

    fn inside(dir: &Path, problems: &mut Vec<String>) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => return problems.push(format!("{}: {e}", dir.display())),
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if !is_private(&path) {
                    inside(&path, problems);
                    tighten(&path, problems);
                }
            } else if kind.is_file() {
                tighten(&path, problems);
            }
        }
    }

    let mut problems = Vec::new();
    if cfg!(unix) && logs.exists() {
        tighten(logs, &mut problems);
        inside(logs, &mut problems);
    }
    problems
}

#[cfg(unix)]
fn is_private(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o077 == 0)
}

#[cfg(not(unix))]
fn is_private(_path: &Path) -> bool {
    true
}

/// The log file of this process, for a `tracing_subscriber` layer's writer.
///
/// `Arc<LogFile>` is a `MakeWriter`, because `&LogFile` writes. A layer hands over each line in one
/// `write`, so a line is never split between two files.
pub struct LogFile {
    state: Mutex<LogState>,
    problems: Vec<String>,
}

struct LogState {
    component_dir: PathBuf,
    /// The first file's name without `.log`; a later file adds its number.
    stem: String,
    limits: Limits,
    day: String,
    number: u32,
    file: File,
    path: PathBuf,
    written: u64,
    /// The files this process has finished, oldest first.
    finished: VecDeque<FinishedFile>,
}

struct FinishedFile {
    path: PathBuf,
    size: u64,
    at: Instant,
}

#[derive(Clone, Copy)]
struct Limits {
    file: u64,
    process: u64,
    age: Duration,
}

impl LogFile {
    /// Open this process's log for `component` ("cli" or "server"), named after the time and `name`.
    pub fn create(component: &str, name: Option<&str>) -> Result<Arc<Self>> {
        let limits = Limits {
            file: MAX_FILE_BYTES,
            process: MAX_PROCESS_BYTES,
            age: MAX_AGE,
        };
        Self::create_in(&Paths::in_state_dir("logs"), component, name, limits)
    }

    fn create_in(
        logs: &Path,
        component: &str,
        name: Option<&str>,
        limits: Limits,
    ) -> Result<Arc<Self>> {
        let problems = make_logs_private(logs);
        let dir = prepare_log_directory_in(logs, component, true)?;
        let started = chrono::Local::now().format("%Y%m%d_%H%M%S");
        let mut stem = match name {
            Some(name) => format!("{started}-{name}"),
            None => started.to_string(),
        };
        let mut path = dir.join(format!("{stem}.log"));
        let mut opened = open_new(&path);
        if matches!(&opened, Err(e) if e.kind() == io::ErrorKind::AlreadyExists) {
            // Another process of the same name started in the same second.
            stem = format!("{stem}-{}", std::process::id());
            path = dir.join(format!("{stem}.log"));
            let mut options = private_file_options();
            opened = options.create(true).append(true).open(&path).map(marked);
        }
        let file = opened.with_context(|| format!("Failed to open log file: {path:?}"))?;
        Ok(Arc::new(Self {
            state: Mutex::new(LogState {
                component_dir: logs.join(component),
                stem,
                limits,
                day: today(),
                number: 0,
                file,
                path,
                written: 0,
                finished: VecDeque::new(),
            }),
            problems,
        }))
    }

    /// Say in the log what [`LogFile::create`] could not make private. For the caller to run once
    /// its subscriber is installed; before that a warning goes nowhere.
    pub fn log_problems(&self) {
        for problem in &self.problems {
            tracing::warn!("could not keep a log to this account: {problem}");
        }
    }
}

fn open_new(path: &Path) -> io::Result<File> {
    private_file_options()
        .create_new(true)
        .append(true)
        .open(path)
        .map(marked)
}

/// Start an empty log file with [`FORMAT_LINE`]. The line is no part of what a limit counts, so a
/// line longer than a file still goes in the file that was opened for it.
fn marked(mut file: File) -> File {
    if file.metadata().is_ok_and(|metadata| metadata.len() == 0) {
        // Without the line the file reads as an older one and is left out of a bundle, which is the
        // side to err on. A full disk must not keep Biorouter from starting.
        let _ = file.write_all(FORMAT_LINE.as_bytes());
    }
    file
}

impl LogState {
    // ⚠ Nothing here may log: the caller holds this state's lock.
    fn write(&mut self, line: &[u8], today: &str) -> io::Result<()> {
        let size = line.len() as u64;
        let full = self.written > 0 && self.written.saturating_add(size) > self.limits.file;
        if full || self.day != today {
            // A folder that cannot be written keeps the current file in use, and the next line
            // tries again.
            let _ = self.start_next_file(today);
        }
        self.file.write_all(line)?;
        self.written += size;
        Ok(())
    }

    fn start_next_file(&mut self, today: &str) -> io::Result<()> {
        let dir = self.component_dir.join(today);
        create_private_dir(&dir)?;
        let (file, path) = loop {
            self.number += 1;
            let path = dir.join(format!("{}.{}.log", self.stem, self.number));
            match open_new(&path) {
                Ok(file) => break (file, path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        self.file = file;
        self.finished.push_back(FinishedFile {
            path: std::mem::replace(&mut self.path, path),
            size: self.written,
            at: Instant::now(),
        });
        self.written = 0;
        self.day = today.to_owned();
        self.remove_finished();
        Ok(())
    }
}

impl LogState {
    /// Remove this process's own oldest files past the limits, and a day's folder that leaves empty.
    fn remove_finished(&mut self) {
        while let Some(oldest) = self.finished.front() {
            // Room for the file being written counts, so the total stays under the limit as it fills.
            let total = self.finished.iter().map(|file| file.size).sum::<u64>() + self.limits.file;
            if total <= self.limits.process && oldest.at.elapsed() < self.limits.age {
                break;
            }
            let _ = fs::remove_file(&oldest.path);
            if let Some(day) = oldest.path.parent() {
                // Fails while the folder holds anything, which is what keeps it.
                let _ = fs::remove_dir(day);
            }
            self.finished.pop_front();
        }
    }
}

impl Write for &LogFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.write(line, &today())?;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// A `logs/` directory of the test's own, handed to
    /// `prepare_log_directory_in`.
    ///
    /// These tests used to point `BIOROUTER_PATH_ROOT` at a `TempDir` under the
    /// env lock and call `prepare_log_directory`. The lock ordered them against
    /// the other tests that took it and against nothing else, and the (at least)
    /// 466 tests here that resolve `Paths` without it could take that `TempDir`
    /// for their state, config and data dirs while it was held, and find it
    /// deleted afterwards (see `test_sandbox::in_a_process_of_its_own`). A directory passed
    /// in is never anyone's ambient root. The production resolution is pinned
    /// once, by `component_logs_land_where_the_diagnostics_bundle_reads`.
    fn scratch_logs() -> (TempDir, PathBuf) {
        let temp = TempDir::new().unwrap();
        let logs = temp.path().join("state").join("logs");
        (temp, logs)
    }

    /// `prepare_log_directory` puts a component's logs where the diagnostics
    /// bundle sweeps them (`logs/cli/`, `logs/server/`). Paths only, under the
    /// sandbox pin; the directory it creates is inside the sandbox.
    #[test]
    fn component_logs_land_where_the_diagnostics_bundle_reads() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let log_dir = prepare_log_directory("cli", true).unwrap();
        let swept = crate::session::DiagnosticsSources::resolve()
            .logs_dir()
            .join("cli");
        assert_eq!(
            log_dir.parent(),
            Some(swept.as_path()),
            "the CLI logs into {} but the diagnostics bundle sweeps {}",
            log_dir.display(),
            swept.display()
        );
    }

    #[test]
    fn a_failure_is_logged_by_its_kind_and_never_by_its_text() {
        use crate::config::ConfigError;
        use crate::providers::errors::ProviderError;

        let parsed = |text: &str| serde_json::from_str::<Vec<u8>>(text).unwrap_err();
        for (error, kind) in [
            (
                anyhow::Error::from(ProviderError::ServerError("zebraword".into())),
                "a provider error (server)",
            ),
            (
                anyhow::Error::from(ConfigError::from(parsed("\"zebraword\""))),
                "a value is not of the kind it should be (invalid type: string) at line 1 column 11",
            ),
            (
                anyhow::Error::from(parsed("\"zebraword\"")),
                "a value of the wrong kind at line 1 column 11",
            ),
            (
                anyhow::Error::from(sqlx::Error::ColumnDecode {
                    index: "0".into(),
                    source: Box::new(parsed("\"zebraword\"")),
                }),
                "a database error",
            ),
            (anyhow::anyhow!("zebraword"), "unknown"),
        ] {
            assert!(format!("{error:#}").contains("zebraword"), "{error:#}");
            assert_eq!(error_kind(&error), kind);
            assert_eq!(error_kind(&error.context("a zebraword")), kind);
        }
    }

    #[test]
    fn test_get_log_directory_basic_functionality() {
        let (_temp, logs) = scratch_logs();

        // Test basic directory creation without date subdirectory
        let result = prepare_log_directory_in(&logs, "cli", false);
        assert!(result.is_ok());

        let log_dir = result.unwrap();

        // Verify the directory was created and has correct structure
        assert!(log_dir.exists());
        assert!(log_dir.is_dir());

        let path_str = log_dir.to_string_lossy();
        assert!(path_str.contains("cli"));
        assert!(path_str.contains("logs"));

        // Verify we can write to the directory
        let test_file = log_dir.join("test.log");
        assert!(fs::write(&test_file, "test log content").is_ok());
        let _ = fs::remove_file(&test_file);
    }

    #[test]
    fn test_get_log_directory_with_date_subdir() {
        let (_temp, logs) = scratch_logs();

        // Test date-based subdirectory creation
        let result = prepare_log_directory_in(&logs, "server", true);
        assert!(result.is_ok());

        let log_dir = result.unwrap();

        // Verify the directory was created
        assert!(log_dir.exists());
        assert!(log_dir.is_dir());

        let path_str = log_dir.to_string_lossy();
        assert!(path_str.contains("server"));
        assert!(path_str.contains("logs"));

        // Verify date format (YYYY-MM-DD) is present
        let now = chrono::Local::now();
        let date_str = now.format("%Y-%m-%d").to_string();
        assert!(path_str.contains(&date_str));

        // Verify path structure: logs -> component -> date
        let logs_pos = path_str.find("logs").unwrap();
        let component_pos = path_str.find("server").unwrap();
        let date_pos = path_str.find(&date_str).unwrap();
        assert!(logs_pos < component_pos);
        assert!(component_pos < date_pos);
    }

    #[test]
    fn test_get_log_directory_idempotent() {
        let (_temp, logs) = scratch_logs();

        // Test that multiple calls return the same result and don't fail
        let component = "debug";

        let result1 = prepare_log_directory_in(&logs, component, false);
        assert!(result1.is_ok());
        let log_dir1 = result1.unwrap();

        let result2 = prepare_log_directory_in(&logs, component, false);
        assert!(result2.is_ok());
        let log_dir2 = result2.unwrap();

        // Both calls should return the same path and directory should exist
        assert_eq!(log_dir1, log_dir2);
        assert!(log_dir1.exists());
        assert!(log_dir2.exists());

        // Test same behavior with date subdirectories
        let result3 = prepare_log_directory_in(&logs, component, true);
        assert!(result3.is_ok());
        let log_dir3 = result3.unwrap();

        let result4 = prepare_log_directory_in(&logs, component, true);
        assert!(result4.is_ok());
        let log_dir4 = result4.unwrap();

        assert_eq!(log_dir3, log_dir4);
        assert!(log_dir3.exists());
    }

    #[test]
    fn test_get_log_directory_different_components() {
        let (_temp, logs) = scratch_logs();

        // Test that different components create different directories
        let components = ["cli", "server", "debug"];
        let mut created_dirs = Vec::new();

        for component in &components {
            let result = prepare_log_directory_in(&logs, component, false);
            assert!(result.is_ok(), "Failed for component: {}", component);

            let log_dir = result.unwrap();
            assert!(log_dir.exists());
            assert!(log_dir.to_string_lossy().contains(component));

            created_dirs.push(log_dir);
        }

        // Verify all directories are different
        for i in 0..created_dirs.len() {
            for j in i + 1..created_dirs.len() {
                assert_ne!(created_dirs[i], created_dirs[j]);
            }
        }
    }

    fn files_in(dir: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    files_in(&path)
                } else {
                    vec![path]
                }
            })
            .collect();
        files.sort();
        files
    }

    /// What was logged to a file, after the line that every file starts with.
    fn logged(file: &Path) -> String {
        let text = fs::read_to_string(file).unwrap();
        assert!(has_current_format(file).unwrap(), "{text}");
        text.strip_prefix(FORMAT_LINE).unwrap().to_owned()
    }

    /// The bundle tells a log an earlier version wrote by its first line.
    #[test]
    fn a_log_without_the_format_line_is_an_older_one() {
        let (temp, logs) = scratch_logs();
        let old = temp.path().join("old.log");
        for text in ["", "{\"level\":\"WARN\"}\n", "{\"biorouter_log"] {
            fs::write(&old, text).unwrap();
            assert!(!has_current_format(&old).unwrap(), "{text:?}");
        }
        let log = LogFile::create_in(&logs, "cli", None, small(1024, 4096)).unwrap();
        (&*log).write_all(b"a line\n").unwrap();
        assert_eq!(logged(&files_in(&logs)[0]), "a line\n");
        // The line is JSON, as the rest of a command line log is.
        serde_json::from_str::<serde_json::Value>(FORMAT_LINE).unwrap();
    }

    fn small(file: u64, process: u64) -> Limits {
        Limits {
            file,
            process,
            age: MAX_AGE,
        }
    }

    /// The folder holds what the program did in every chat, so other accounts on the computer may
    /// not read it, whatever the umask was.
    #[cfg(unix)]
    #[test]
    fn a_new_log_and_its_folders_are_this_accounts_alone() {
        use std::os::unix::fs::PermissionsExt;
        let (_temp, logs) = scratch_logs();
        let log = LogFile::create_in(&logs, "cli", None, small(1024, 4096)).unwrap();
        (&*log).write_all(b"a line\n").unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let day = logs.join("cli").join(today());
        for dir in [logs.as_path(), &logs.join("cli"), &day] {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }
        let files = files_in(&day);
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(mode(&files[0]), 0o600);
    }

    /// Logs an earlier version wrote are closed to other accounts at the next start, and stay where
    /// they are with what they hold: removing them is the person's choice.
    #[cfg(unix)]
    #[test]
    fn logs_from_an_earlier_version_are_made_private_and_kept() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let (temp, logs) = scratch_logs();
        let old_day = logs.join("server").join(today());
        fs::create_dir_all(&old_day).unwrap();
        let old = old_day.join("20260101_000000-biorouterd.log");
        fs::write(&old, "an older line\n").unwrap();
        let request = logs.join("llm_request.0.jsonl");
        fs::write(&request, "{}\n").unwrap();
        let elsewhere = temp.path().join("elsewhere.txt");
        fs::write(&elsewhere, "not a log").unwrap();
        symlink(&elsewhere, logs.join("link.log")).unwrap();
        let set = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        for dir in [logs.as_path(), &logs.join("server"), &old_day] {
            set(dir, 0o755);
        }
        for file in [&old, &request, &elsewhere] {
            set(file, 0o644);
        }

        let log = LogFile::create_in(&logs, "cli", None, small(1024, 4096)).unwrap();
        assert!(log.problems.is_empty(), "{:?}", log.problems);

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for dir in [logs.as_path(), &logs.join("server"), &old_day] {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }
        for file in [&old, &request] {
            assert_eq!(mode(file), 0o600, "{}", file.display());
        }
        assert_eq!(fs::read_to_string(&old).unwrap(), "an older line\n");
        assert_eq!(mode(&elsewhere), 0o644, "a link's target is not a log");
    }

    /// A process that logs a lot goes on in a new file and gives up its own oldest one, so its logs
    /// stay under the limit. A file it did not write is not its to remove.
    #[test]
    fn a_process_keeps_its_newest_log_files_under_the_limit() {
        let (_temp, logs) = scratch_logs();
        let day = logs.join("cli").join(today());
        fs::create_dir_all(&day).unwrap();
        let other = day.join("20200101_000000.log");
        fs::write(&other, vec![b'x'; 900]).unwrap();

        let log = LogFile::create_in(&logs, "cli", Some("acp"), small(100, 300)).unwrap();
        for number in 0..60 {
            (&*log)
                .write_all(format!("line {number:03} of the log\n").as_bytes())
                .unwrap();
        }

        assert!(other.exists(), "another process's log was removed");
        let own: Vec<PathBuf> = files_in(&day).into_iter().filter(|p| *p != other).collect();
        assert!(
            own.len() > 1,
            "the log never went on in a new file: {own:?}"
        );
        let mut total = 0;
        for file in &own {
            let text = logged(file);
            assert!(text.len() <= 100, "{}: {}", file.display(), text.len());
            assert!(
                text.ends_with('\n') && text.starts_with("line "),
                "{text:?}"
            );
            total += text.len();
        }
        assert!(total <= 300, "{total} bytes in {own:?}");
        let newest = own.iter().any(|file| logged(file).contains("line 059"));
        assert!(newest, "the newest line is the one a report needs");
    }

    /// A line longer than the limit is written whole, in a file of its own.
    #[test]
    fn a_line_longer_than_a_file_is_kept_whole() {
        let (_temp, logs) = scratch_logs();
        let log = LogFile::create_in(&logs, "cli", None, small(10, 1000)).unwrap();
        for line in [
            "short\n",
            "a line that is longer than one file\n",
            "short\n",
        ] {
            (&*log).write_all(line.as_bytes()).unwrap();
        }
        let mut texts: Vec<String> = files_in(&logs).iter().map(|file| logged(file)).collect();
        texts.sort();
        assert_eq!(
            texts,
            [
                "a line that is longer than one file\n",
                "short\n",
                "short\n"
            ]
        );
    }

    /// A daemon that runs for weeks writes each day into that day's folder. In one folder, opened on
    /// the day it started, its log would be two weeks old while it was still being written.
    #[test]
    fn a_log_goes_on_in_the_folder_of_the_next_day() {
        let (_temp, logs) = scratch_logs();
        let log = LogFile::create_in(&logs, "server", None, small(1024, 4096)).unwrap();
        (&*log).write_all(b"today\n").unwrap();
        let mut state = log.state.lock().unwrap();
        state.write(b"tomorrow\n", "2999-01-02").unwrap();
        state.write(b"still tomorrow\n", "2999-01-02").unwrap();
        let read = |day: &str| {
            let files = files_in(&logs.join("server").join(day));
            assert_eq!(files.len(), 1, "{files:?}");
            logged(&files[0])
        };
        assert_eq!(read(&today()), "today\n");
        assert_eq!(read("2999-01-02"), "tomorrow\nstill tomorrow\n");
    }

    /// A process that runs for weeks gives up its own files once they are old, and the folder of a
    /// day that leaves empty. Files it did not write stay, however old they are.
    #[test]
    fn a_long_running_process_removes_only_its_own_old_files() {
        let (_temp, logs) = scratch_logs();
        let limits = Limits {
            age: Duration::ZERO,
            ..small(1024, 1024 * 1024)
        };
        let log = LogFile::create_in(&logs, "server", None, limits).unwrap();
        let component = logs.join("server");
        let other = component.join(today()).join("another.log");
        fs::write(&other, "from another process\n").unwrap();
        let mut state = log.state.lock().unwrap();
        for day in [today().as_str(), "2999-01-02", "2999-01-03"] {
            state.write(b"a line\n", day).unwrap();
        }
        assert_eq!(
            files_in(&component),
            [other, state.path.clone()],
            "only the current file is left of this process's own"
        );
        assert!(!component.join("2999-01-02").exists());
    }

    /// The lines a plain chat does not reach: a workflow's checks, a stored result or a tool call
    /// that cannot be read, and text cleaned as a message is loaded.
    #[test]
    fn rare_log_lines_leave_out_what_they_are_about() {
        use crate::agents::retry::{execute_on_failure_command, execute_success_checks};
        use crate::agents::types::{RetryConfig, SuccessCheck};
        use crate::conversation::message::{Message, ToolRequest};
        use crate::conversation::tool_result_serde::call_tool_result;

        let captured = crate::test_tracing::Captured::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        tracing::subscriber::with_default(captured.subscriber(), || {
            let retry = RetryConfig {
                max_retries: 1,
                checks: Vec::new(),
                on_failure: None,
                timeout_seconds: Some(60),
                on_failure_timeout_seconds: Some(60),
            };
            let shell = |command: &str| {
                [SuccessCheck::Shell {
                    command: command.to_owned(),
                }]
            };
            runtime.block_on(async {
                assert!(execute_success_checks(&shell("echo zebraword"), &retry)
                    .await
                    .unwrap());
                assert!(
                    !execute_success_checks(&shell("echo zebraword && exit 3"), &retry)
                        .await
                        .unwrap()
                );
                execute_on_failure_command("echo zebraword", &retry)
                    .await
                    .unwrap();
                // The error names the command, for the chat; what the log says is written here.
                let failed = execute_on_failure_command("echo zebraword 1>&2 && exit 7", &retry)
                    .await
                    .unwrap_err();
                assert!(failed.to_string().contains("zebraword"), "{failed}");
            });

            call_tool_result::deserialize(serde_json::json!({
                "status": "success", "value": {"zebraword": "zebraword"},
            }))
            .unwrap_err();

            let malformed = ToolRequest {
                id: "call-1".to_owned(),
                tool_call: Err(rmcp::model::ErrorData::invalid_params("zebraword", None)),
                metadata: None,
                tool_meta: None,
            };
            crate::permission::permission_store::ToolPermissionStore::new()
                .check_permission(&malformed);

            // A tag character, which loading removes.
            let mut stored = serde_json::to_value(Message::user().with_text("zebraword")).unwrap();
            stored["content"][0]["text"] = serde_json::json!("zebraword\u{E0041}");
            let loaded: Message = serde_json::from_value(stored).unwrap();
            assert_eq!(loaded.as_concat_text(), "zebraword");
        });

        let text = captured.text();
        for line in [
            "Success check passed",
            "Success check failed",
            "On_failure command completed",
            "On_failure command failed",
            "Failed to deserialize call_tool_result",
            "check_permission on malformed tool request",
            "removed_count",
        ] {
            assert!(text.contains(line), "no line about {line:?} in:\n{text}");
        }
        assert!(!text.contains("zebraword"), "{text}");
    }

    /// Two processes of the same name that start in the same second keep a file each.
    #[test]
    fn two_logs_started_in_one_second_do_not_share_a_file() {
        let (_temp, logs) = scratch_logs();
        let limits = small(1024, 4096);
        let started: Vec<_> = (0..2)
            .map(|_| LogFile::create_in(&logs, "cli", None, limits).unwrap())
            .collect();
        let paths: std::collections::HashSet<PathBuf> = started
            .iter()
            .map(|log| log.state.lock().unwrap().path.clone())
            .collect();
        assert_eq!(paths.len(), started.len());
    }

    /// `text` up to the parenthesis that closes the one just before it.
    fn in_parentheses(text: &str) -> &str {
        let mut depth = 1;
        for (at, c) in text.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return text.get(..at).unwrap_or_default();
            }
        }
        panic!("no closing parenthesis: {text}");
    }

    /// The parameters of `signature` that `attribute` leaves for the span to record.
    fn recorded_parameters(attribute: &str, signature: &str) -> Vec<String> {
        if attribute.contains("skip_all") {
            return Vec::new();
        }
        let skipped: Vec<&str> = attribute
            .split_once("skip(")
            .map(|(_, rest)| in_parentheses(rest))
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .collect();
        let mut depth = 0;
        signature
            .split(|c| {
                match c {
                    '(' | '<' | '[' => depth += 1,
                    ')' | '>' | ']' => depth -= 1,
                    _ => {}
                }
                c == ',' && depth == 0
            })
            .filter_map(|parameter| {
                let name = parameter.split(':').next()?.trim();
                let name = name
                    .trim_start_matches(['&', ' '])
                    .trim_start_matches("mut ");
                (!name.is_empty() && !skipped.contains(&name)).then(|| name.to_string())
            })
            .collect()
    }

    /// Every Rust file under the `src` folder of every crate in the workspace.
    fn workspace_sources() -> Vec<PathBuf> {
        fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push(path);
                }
            }
        }

        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = Vec::new();
        for entry in fs::read_dir(crates).unwrap().flatten() {
            let src = entry.path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        files
    }

    /// `docs/security/log-files.md` and the website say that a request log holds no request and no
    /// reply, whichever model a chat uses. That is so because every provider opens its log with
    /// `RequestLog::start`, which leaves the text out; `RequestLog::start_with_tier` writes it for a
    /// public tier. A provider that needs that one changes both pages.
    #[test]
    fn no_provider_opens_a_request_log_that_holds_the_exchange() {
        // Where the two are defined, and this file, which names them.
        let not_callers = ["providers/utils.rs", "biorouter/src/logging.rs"];
        let mut without_text = 0;
        let mut callers = Vec::new();
        for file in workspace_sources() {
            if not_callers.iter().any(|known| file.ends_with(known)) {
                continue;
            }
            let text = fs::read_to_string(&file).unwrap();
            without_text += text.matches("RequestLog::start(").count();
            if text.contains("start_with_tier") {
                callers.push(file.display().to_string());
            }
        }
        assert!(
            without_text > 20,
            "found only {without_text} request logs, so the files were not read"
        );
        assert!(callers.is_empty(), "{callers:#?}");
    }

    #[test]
    fn the_span_census_reads_an_attribute_and_a_signature() {
        let signature = "&self, mut call: Call<A, B>, id: String,";
        assert!(recorded_parameters("skip_all, fields(id = %id)", signature).is_empty());
        assert!(recorded_parameters("skip(self, call, id), fields(x)", signature).is_empty());
        assert_eq!(recorded_parameters("skip(self, id)", signature), ["call"]);
        assert_eq!(recorded_parameters("", signature), ["self", "call", "id"]);
    }

    /// `#[instrument]` puts every argument it is not told to skip into the log, in full, on every
    /// line written while the function runs. So each one in the workspace skips them all, and a
    /// line that needs one names it in `fields(..)`.
    #[test]
    fn no_span_records_the_arguments_of_its_function() {
        let mut spans = 0;
        let mut recorded = Vec::new();
        for file in workspace_sources() {
            let text = fs::read_to_string(&file).unwrap();
            for marker in ["#[instrument", "#[tracing::instrument"] {
                let mut pieces = text.split(marker);
                let mut before = pieces.next().unwrap_or_default();
                for rest in pieces {
                    let line = before.rsplit('\n').next().unwrap_or_default();
                    before = rest;
                    // At the start of a line, so that text about the attribute is not one.
                    if !line.trim().is_empty() {
                        continue;
                    }
                    spans += 1;
                    let attribute = rest.strip_prefix('(').map(in_parentheses);
                    let attribute = attribute.unwrap_or_default();
                    let (_, function) = rest.split_once("fn ").unwrap();
                    let (_, signature) = function.split_once('(').unwrap();
                    let signature = in_parentheses(signature);
                    let names = recorded_parameters(attribute, signature);
                    if !names.is_empty() {
                        recorded.push(format!("{}: {names:?}", file.display()));
                    }
                }
            }
        }
        assert!(spans > 10, "found only {spans} spans");
        assert!(recorded.is_empty(), "{recorded:#?}");
    }
}
