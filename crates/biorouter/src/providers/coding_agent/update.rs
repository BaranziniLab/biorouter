//! Running a coding-agent CLI's own updater, after a person approved it.
//!
//! Newer models arrive with newer CLIs: the account's `model/list` is answered
//! by the CLI, so a model OpenAI or Anthropic shipped last week is invisible to
//! a CLI from last month. This is the one action that fixes it from inside
//! Biorouter.
//!
//! **Who may start it.** Every door (the Extension Manager tool, `POST
//! /coding_agents/{provider}/update`, the Settings button) asks a person first,
//! with a proof-backed approval, and none of them is offered on a `biorouter
//! serve` daemon, where no person can be proven. This module does not ask: it
//! is reached only after that answer.
//!
//! **What it runs.** The vendor's own updater, fixed per kind
//! ([`CodingAgentKind::update_args`]: `codex update`, `claude update`), on the
//! binary a turn would use. Nothing a chat or a request supplied reaches the
//! command line. Biorouter never runs a package manager on the CLI's behalf:
//! the CLI knows how it was installed.
//!
//! **How it ends.** Within [`UPDATE_TIMEOUT`], or when the caller's
//! cancellation fires (Stop, a dropped request). Either way the whole process
//! group is ended (SIGTERM, a second, then SIGKILL; `taskkill /T` on Windows),
//! so an installer the updater started does not outlive it. While it runs,
//! catalog reads of the kind spawn nothing and serve what they have; when it
//! ends, every entry of the kind is refreshed on its next read, and this
//! module reads the list once itself so the answer carries it.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use super::catalog::{self, CatalogRead};
use super::discovery::{self, CodingAgentKind};
use crate::config::search_path::SearchPaths;

/// The longest an updater may run. Generous: a native installer downloads a
/// binary of a few hundred megabytes.
pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How much of the updater's output is kept, from each stream.
const OUTPUT_CAP: usize = 64 * 1024;
/// How much of it a report carries.
const TAIL_CHARS: usize = 2_000;
/// The bound on the version requests around the update.
const VERSION_BOUND: Duration = Duration::from_secs(10);

/// What the update did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum UpdateOutcome {
    /// The updater succeeded and this binary's version line changed.
    Updated {
        #[serde(default)]
        before: Option<String>,
        after: String,
    },
    /// The updater succeeded and this binary's version line did not change:
    /// it was already current, or the updater updated another install. The
    /// exit status and the version line cannot tell those two apart, so the
    /// output tail is kept for the person to read.
    Unchanged {
        #[serde(default)]
        version: Option<String>,
        #[serde(rename = "outputTail")]
        output_tail: String,
    },
    /// The updater exited with an error. Older CLIs have no `update`
    /// subcommand and land here too.
    Failed {
        #[serde(default, rename = "exitCode")]
        exit_code: Option<i32>,
        #[serde(rename = "outputTail")]
        output_tail: String,
    },
    /// The updater ran past [`UPDATE_TIMEOUT`] and was stopped.
    TimedOut {
        #[serde(rename = "outputTail")]
        output_tail: String,
    },
    /// The caller stopped it.
    Cancelled,
    /// Another update of the same CLI is running.
    Busy,
    /// The CLI cannot be found.
    NotInstalled,
}

impl UpdateOutcome {
    pub fn succeeded(&self) -> bool {
        matches!(self, Self::Updated { .. } | Self::Unchanged { .. })
    }
}

/// What a door reports back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateReport {
    pub kind: CodingAgentKind,
    pub provider_id: String,
    pub display_name: String,
    /// The binary the updater ran as, when it was found.
    #[serde(default)]
    pub path: Option<String>,
    /// The command, as a person would type it.
    pub command: String,
    pub result: UpdateOutcome,
    /// The model list read after the update, when the CLI provides one.
    #[serde(default)]
    pub models: Option<CatalogRead>,
}

impl UpdateReport {
    /// One plain sentence for a person or a model.
    pub fn summary(&self) -> String {
        let name = &self.display_name;
        match &self.result {
            UpdateOutcome::Updated { after, .. } => format!("Updated to {after}."),
            // The exit status and the version line cannot tell "already
            // current" from "updated another copy on PATH", so say both.
            UpdateOutcome::Unchanged { version, .. } => match (version, &self.path) {
                (Some(version), Some(path)) => format!(
                    "{path} is still {version}: {name} was already up to date, or its updater \
                     changed another copy."
                ),
                (Some(version), None) => format!("{name} is still {version}."),
                _ => format!("{name}'s updater finished and reported no change."),
            },
            UpdateOutcome::Failed { .. } | UpdateOutcome::TimedOut { .. } => format!(
                "{name} could not update itself. Open the terminal and run `{}`.",
                self.command
            ),
            UpdateOutcome::Cancelled => format!("The {name} update was stopped."),
            UpdateOutcome::Busy => format!("{name} is already being updated."),
            UpdateOutcome::NotInstalled => format!("{}.", self.kind.not_installed_summary()),
        }
    }
}

#[cfg(test)]
tokio::task_local! {
    /// The binary a test's update resolves in place of the configured CLI. Only
    /// a call awaited inside its scope sees it.
    static TEST_BINARY: std::path::PathBuf;
}

/// Run `future` with every update (and the Extension Manager's update tool)
/// resolving `binary` as the CLI. A test seam: no test reaches a real CLI.
/// Unix only, like every test that uses it (their fake CLIs are shell scripts).
#[cfg(all(test, unix))]
pub(crate) async fn with_binary_for_tests<F: std::future::Future>(
    binary: std::path::PathBuf,
    future: F,
) -> F::Output {
    TEST_BINARY.scope(binary, future).await
}

fn binary_override() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Ok(binary) = TEST_BINARY.try_with(Clone::clone) {
        return Some(binary);
    }
    None
}

/// Held by every test that runs an update (they all use the Codex kind): an
/// update is process-wide per kind, so two at once would answer `Busy` and
/// mark each other's catalog entries stale. Unix only, like those tests.
#[cfg(all(test, unix))]
pub(crate) static UPDATE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The binary an update of `kind` runs: the one a turn would use.
pub fn resolve(kind: CodingAgentKind) -> Option<std::path::PathBuf> {
    binary_override().or_else(|| discovery::resolve_configured(kind))
}

/// Update `kind` with the vendor's own updater. The caller has already asked
/// a person.
pub async fn update_cli(kind: CodingAgentKind, cancel: CancellationToken) -> UpdateReport {
    update_cli_bounded(kind, UPDATE_TIMEOUT, cancel).await
}

/// [`update_cli`] with its timeout as an argument. A test seam.
#[doc(hidden)]
pub async fn update_cli_bounded(
    kind: CodingAgentKind,
    timeout: Duration,
    cancel: CancellationToken,
) -> UpdateReport {
    let mut report = UpdateReport {
        kind,
        provider_id: kind.provider_id().to_string(),
        display_name: kind.display_name().to_string(),
        path: None,
        command: kind.update_command().to_string(),
        result: UpdateOutcome::Busy,
        models: None,
    };
    let Some(guard) = catalog::begin_update(kind) else {
        return report;
    };
    let Some(exe) = resolve(kind) else {
        report.result = UpdateOutcome::NotInstalled;
        return report;
    };
    report.path = Some(exe.to_string_lossy().into_owned());

    let before = discovery::version_line(kind, &exe, None, VERSION_BOUND).await;
    let ran = run_updater(kind, &exe, timeout, &cancel).await;
    // Whatever the updater did, a version or sign-in kept from before it is
    // about a CLI that may no longer be there.
    discovery::forget_probes(kind);
    let after = discovery::version_line(kind, &exe, None, VERSION_BOUND).await;
    // Whatever the updater's own answer (a timeout can come after the new CLI
    // is in place), a different version is not the CLI a stored check read.
    if after != before {
        crate::model_setup::changed(
            &crate::model_setup::CheckTarget::chat(kind.provider_id(), None),
            "coding agent CLI updated",
        );
    }
    report.result = match ran {
        Ran::Exited {
            code: Some(0),
            tail,
        } => match after {
            Some(after) if Some(&after) != before.as_ref() => {
                UpdateOutcome::Updated { before, after }
            }
            after => UpdateOutcome::Unchanged {
                version: after.or(before),
                output_tail: tail,
            },
        },
        Ran::Exited { code, tail } => UpdateOutcome::Failed {
            exit_code: code,
            output_tail: tail,
        },
        Ran::SpawnFailed(detail) => UpdateOutcome::Failed {
            exit_code: None,
            output_tail: detail,
        },
        Ran::TimedOut { tail } => UpdateOutcome::TimedOut { output_tail: tail },
        Ran::Cancelled => UpdateOutcome::Cancelled,
    };
    // Dropping the guard marks every entry of the kind stale, so the read
    // below (and every picker after it) asks the CLI again.
    drop(guard);
    if report.result.succeeded() {
        report.models = models_after(kind).await;
    }
    report
}

async fn models_after(kind: CodingAgentKind) -> Option<CatalogRead> {
    // A test's fake binary is not what the provider would resolve.
    if binary_override().is_some() {
        return None;
    }
    let provider = crate::providers::create_with_default_model(kind.provider_id())
        .await
        .ok()?;
    provider.model_catalogue().await.ok().flatten()
}

enum Ran {
    Exited { code: Option<i32>, tail: String },
    SpawnFailed(String),
    TimedOut { tail: String },
    Cancelled,
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(reader: Option<R>) -> Vec<u8> {
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = OUTPUT_CAP.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
            }
        }
    }
    kept
}

/// The last [`TAIL_CHARS`] characters of the two streams, for a person to read.
fn tail(stdout: &[u8], stderr: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(stdout).into_owned();
    let err = String::from_utf8_lossy(stderr);
    if !err.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    let text = text.trim();
    let count = text.chars().count();
    if count <= TAIL_CHARS {
        return text.to_string();
    }
    text.chars().skip(count - TAIL_CHARS).collect()
}

async fn run_updater(
    kind: CodingAgentKind,
    exe: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Ran {
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(kind.update_args())
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // The updater may run npm or a native installer, which need the same PATH
    // a turn's child gets.
    let mut search = SearchPaths::builder().with_npm().with_node_runtimes();
    if let Some(dir) = exe.parent() {
        search = search.with_leading_dir(dir);
    }
    if let Ok(path) = search.path() {
        cmd.env("PATH", path);
    }
    // A group of its own, so ending it ends what it started.
    #[cfg(unix)]
    cmd.process_group(0);
    // LAST, after every env write: the daemon's own credentials and any API
    // key that would divert the CLI never reach the updater.
    super::env::configure_subscription_child(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => return Ran::SpawnFailed(format!("could not start the updater: {error}")),
    };
    let pid = child.id();
    let stdout = tokio::spawn(read_capped(child.stdout.take()));
    let stderr = tokio::spawn(read_capped(child.stderr.take()));

    enum End {
        Exited(Option<i32>),
        TimedOut,
        Cancelled,
    }
    let end = tokio::select! {
        status = child.wait() => End::Exited(status.ok().and_then(|status| status.code())),
        _ = tokio::time::sleep(timeout) => End::TimedOut,
        _ = cancel.cancelled() => End::Cancelled,
    };
    if !matches!(end, End::Exited(_)) {
        if let Err(error) =
            biorouter_mcp::developer::shell::kill_process_group(&mut child, pid).await
        {
            tracing::debug!("could not end the {} updater: {error}", kind.display_name());
        }
        let _ = child.wait().await;
    }
    // The readers end when every holder of the pipes is gone; a grandchild that
    // escaped the group could hold them, so they get a short bound.
    let collect = |handle: tokio::task::JoinHandle<Vec<u8>>| async move {
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    };
    let (out, err) = (collect(stdout).await, collect(stderr).await);
    let tail = tail(&out, &err);
    match end {
        End::Exited(code) => Ran::Exited { code, tail },
        End::TimedOut => Ran::TimedOut { tail },
        End::Cancelled => Ran::Cancelled,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::test_support::write_script;
    use super::*;

    #[test]
    fn the_tail_keeps_the_end_of_long_output() {
        let long = "x".repeat(TAIL_CHARS * 2) + "the end";
        let kept = tail(long.as_bytes(), b"");
        assert!(kept.ends_with("the end"));
        assert_eq!(kept.chars().count(), TAIL_CHARS);
        assert_eq!(tail(b"out\n", b"err"), "out\nerr");
    }

    #[test]
    fn a_report_says_what_happened_in_one_sentence() {
        let mut report = UpdateReport {
            kind: CodingAgentKind::Codex,
            provider_id: "codex".into(),
            display_name: "Codex".into(),
            path: None,
            command: "codex update".into(),
            result: UpdateOutcome::Updated {
                before: Some("codex-cli 0.174.0".into()),
                after: "codex-cli 0.175.0".into(),
            },
            models: None,
        };
        assert_eq!(report.summary(), "Updated to codex-cli 0.175.0.");
        report.result = UpdateOutcome::Failed {
            exit_code: Some(1),
            output_tail: String::new(),
        };
        assert_eq!(
            report.summary(),
            "Codex could not update itself. Open the terminal and run `codex update`."
        );
    }

    /// A fake CLI whose `update` runs the given shell body. `--version` is
    /// found anywhere in the arguments: a read under a Codex profile puts
    /// `-c cli_auth_credentials_store="file"` before it.
    fn fake(dir: &Path, update_body: &str) -> std::path::PathBuf {
        let exe = dir.join("codex");
        let version = dir.join("version.txt");
        std::fs::write(&version, "codex-cli 1.0.0\n").unwrap();
        write_script(
            &exe,
            &format!(
                "#!/bin/sh\nV='{}'\nD='{}'\nfor a in \"$@\"; do if [ \"$a\" = \"--version\" ]; then cat \"$V\"; exit 0; fi; done\nif [ \"$1\" = \"update\" ]; then\n{update_body}\nfi\nexit 3\n",
                version.display(),
                dir.display(),
            ),
        );
        exe
    }

    /// Whether `pid` is still running after up to two seconds: an orphaned
    /// grandchild is reaped by the system, not by this test.
    async fn alive(pid: i32) -> bool {
        for _ in 0..40 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    async fn run(dir: &Path, timeout: Duration, cancel: CancellationToken) -> Ran {
        let exe = dir.join("codex");
        run_updater(CodingAgentKind::Codex, &exe, timeout, &cancel).await
    }

    fn report_with(result: UpdateOutcome) -> UpdateReport {
        UpdateReport {
            kind: CodingAgentKind::Codex,
            provider_id: "codex".into(),
            display_name: "Codex".into(),
            path: Some("/opt/homebrew/bin/codex".into()),
            command: "codex update".into(),
            result,
            models: None,
        }
    }

    #[test]
    fn an_unchanged_binary_names_both_readings() {
        let report = report_with(UpdateOutcome::Unchanged {
            version: Some("codex-cli 0.174.0".into()),
            output_tail: String::new(),
        });
        assert_eq!(
            report.summary(),
            "/opt/homebrew/bin/codex is still codex-cli 0.174.0: Codex was already up to date, \
             or its updater changed another copy."
        );
    }

    /// `update` rewrites the fake's version and the next catalog read lists
    /// the new model at once, with no wait for the freshness window.
    #[tokio::test]
    async fn an_update_shows_the_new_list_on_the_next_read() {
        let _serial = UPDATE_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let exe = fake(
            dir.path(),
            "printf 'codex-cli 2.0.0\\n' > \"$V\"; echo updated; exit 0",
        );
        let profile = dir.path().join("native").join("update-test");
        let query = catalog::CatalogQuery {
            kind: CodingAgentKind::Codex,
            exe: exe.clone(),
            profile_home: Some(profile.clone()),
            owner_default: None,
            bundled: Vec::new(),
        };
        let row = |id: &str| catalog::CatalogModel {
            id: id.into(),
            display_name: None,
            aliases: Vec::new(),
            cli_default: false,
            upgrade: None,
            default_effort: None,
            efforts: Vec::new(),
        };
        let first = catalog::read(&query, || async {
            catalog::ReaderOutcome::Listed(vec![catalog::CatalogModel {
                id: "old".into(),
                display_name: None,
                aliases: Vec::new(),
                cli_default: false,
                upgrade: None,
                default_effort: None,
                efforts: Vec::new(),
            }])
        })
        .await;
        assert_eq!(first.ids(), ["old"]);

        let report = with_binary_for_tests(
            exe.clone(),
            update_cli_bounded(
                CodingAgentKind::Codex,
                Duration::from_secs(20),
                CancellationToken::new(),
            ),
        )
        .await;
        assert_eq!(
            report.result,
            UpdateOutcome::Updated {
                before: Some("codex-cli 1.0.0".into()),
                after: "codex-cli 2.0.0".into(),
            }
        );

        let next = catalog::read(&query, || async move {
            catalog::ReaderOutcome::Listed(vec![row("old"), row("new")])
        })
        .await;
        assert_eq!(next.source, catalog::CatalogSource::Live);
        assert_eq!(next.ids(), ["old", "new"]);
        assert_eq!(next.version_line.as_deref(), Some("codex-cli 2.0.0"));
    }

    /// A model check stored before an update read the old CLI, so an update
    /// that moves the version drops it, the default profile's and every other
    /// profile's; one that leaves the version alone drops nothing.
    #[tokio::test]
    async fn an_update_drops_the_stored_check_of_the_agent_and_its_profiles() {
        use crate::model_setup::{store::Store, CheckTarget, KeyMap};

        let _serial = UPDATE_TEST_LOCK.lock().await;
        let map = KeyMap::from_parts(Vec::new(), Default::default());
        let newest = |selector: &str| {
            let target = CheckTarget::chat(selector, None);
            Store::default().newest_change(&target.id(), &|name| map.reads(&target, name))
        };
        let selectors = ["codex", "codex@work"];
        let update = |body: &'static str| async move {
            let dir = tempfile::tempdir().unwrap();
            with_binary_for_tests(
                fake(dir.path(), body),
                update_cli_bounded(
                    CodingAgentKind::Codex,
                    Duration::from_secs(20),
                    CancellationToken::new(),
                ),
            )
            .await
        };

        let before = selectors.map(newest);
        let report = update("echo 'already up to date'; exit 0").await;
        assert!(matches!(report.result, UpdateOutcome::Unchanged { .. }));
        assert_eq!(selectors.map(newest), before, "nothing changed");

        let started = chrono::Utc::now();
        // Exit 1: the version moved all the same.
        for end in [
            "printf 'codex-cli 2.0.0\\n' > \"$V\"; exit 0",
            "printf 'codex-cli 2.0.0\\n' > \"$V\"; exit 1",
        ] {
            let floor = selectors.map(newest);
            update(end).await;
            for (selector, floor) in selectors.iter().zip(floor) {
                let changed = newest(selector);
                assert!(
                    changed > floor && changed >= Some(started),
                    "{selector} kept a check of the CLI before the update ({end})"
                );
            }
        }
        // Another agent's check is its own.
        assert!(newest("claude_code").is_none_or(|changed| changed < started));
    }

    #[tokio::test]
    async fn an_updater_that_changes_nothing_here_is_unchanged() {
        let _serial = UPDATE_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let exe = fake(dir.path(), "echo 'updated /usr/local/bin/codex'; exit 0");
        let report = with_binary_for_tests(
            exe,
            update_cli_bounded(
                CodingAgentKind::Codex,
                Duration::from_secs(20),
                CancellationToken::new(),
            ),
        )
        .await;
        match report.result {
            UpdateOutcome::Unchanged {
                version,
                output_tail,
            } => {
                assert_eq!(version.as_deref(), Some("codex-cli 1.0.0"));
                assert!(output_tail.contains("updated /usr/local/bin/codex"));
            }
            other => panic!("expected Unchanged, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_second_concurrent_update_is_busy() {
        let _serial = UPDATE_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let hold = dir.path().join("hold");
        let started = dir.path().join("started");
        std::fs::write(&hold, b"").unwrap();
        let exe = fake(
            dir.path(),
            r#"mkdir "$D/started" || exit 2
tries=0
while [ -f "$D/hold" ]; do
    [ "$tries" -lt 400 ] || exit 3
    sleep 0.05 || exit 4
    tries=$((tries + 1))
done
echo "fixture released"
exit 0"#,
        );
        let first = tokio::spawn(with_binary_for_tests(
            exe.clone(),
            update_cli_bounded(
                CodingAgentKind::Codex,
                Duration::from_secs(20),
                CancellationToken::new(),
            ),
        ));
        for _ in 0..100 {
            if started.is_dir() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let first_started = started.is_dir() && !first.is_finished();
        let second = with_binary_for_tests(
            exe,
            update_cli_bounded(
                CodingAgentKind::Codex,
                Duration::from_secs(20),
                CancellationToken::new(),
            ),
        )
        .await;
        // Observe the claim while the updater is held. Release and join it
        // before asserting, even if the second call unexpectedly ran.
        let claim_held = catalog::begin_update(CodingAgentKind::Codex).is_none();
        let release = std::fs::remove_file(hold);
        let result = first.await.unwrap().result;
        release.unwrap();

        assert!(first_started, "the first updater must reach the gate");
        assert_eq!(second.result, UpdateOutcome::Busy);
        assert!(claim_held, "the busy answer must preserve the first claim");
        assert!(result.succeeded(), "{result:?}");
        assert!(
            matches!(&result, UpdateOutcome::Unchanged { output_tail, .. }
                if output_tail.contains("fixture released")),
            "the first updater must exit successfully after release: {result:?}"
        );
        // And the finished update gives it back.
        assert!(catalog::begin_update(CodingAgentKind::Codex).is_some());
    }

    #[tokio::test]
    async fn a_failing_updater_reports_its_output_tail() {
        let dir = tempfile::tempdir().unwrap();
        fake(dir.path(), "echo 'no such subcommand' >&2; exit 2");
        match run(
            dir.path(),
            Duration::from_secs(20),
            CancellationToken::new(),
        )
        .await
        {
            Ran::Exited { code, tail } => {
                assert_eq!(code, Some(2));
                assert!(tail.contains("no such subcommand"));
            }
            _ => panic!("expected an exit"),
        }
    }

    #[tokio::test]
    async fn the_timeout_ends_the_updater_and_the_grandchild_it_started() {
        let dir = tempfile::tempdir().unwrap();
        // The grandchild writes its pid, then both sleep far past the bound.
        fake(
            dir.path(),
            "sleep 300 & echo $! > \"$D/grandchild.pid\"; echo $$ > \"$D/child.pid\"; wait",
        );
        // Long enough for a loaded machine to start the shell and write both
        // pid files before the bound fires.
        let started = std::time::Instant::now();
        let ran = run(
            dir.path(),
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await;
        assert!(matches!(ran, Ran::TimedOut { .. }));
        assert!(started.elapsed() < Duration::from_secs(60));
        for name in ["child.pid", "grandchild.pid"] {
            let pid: i32 = std::fs::read_to_string(dir.path().join(name))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(!alive(pid).await, "{name} {pid} is still running");
        }
    }

    #[tokio::test]
    async fn cancelling_ends_the_updater_and_the_grandchild_it_started() {
        let dir = tempfile::tempdir().unwrap();
        fake(
            dir.path(),
            "sleep 300 & echo $! > \"$D/grandchild.pid\"; echo $$ > \"$D/child.pid\"; wait",
        );
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        // The script writes this file last, and the shell creates it before it writes the line.
        let pid_file = dir.path().join("child.pid");
        tokio::spawn(async move {
            for _ in 0..1_000 {
                if std::fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n')) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            trigger.cancel();
        });
        let ran = run(dir.path(), Duration::from_secs(60), cancel).await;
        assert!(matches!(ran, Ran::Cancelled));
        for name in ["child.pid", "grandchild.pid"] {
            let pid: i32 = std::fs::read_to_string(dir.path().join(name))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(!alive(pid).await, "{name} {pid} is still running");
        }
    }
}
