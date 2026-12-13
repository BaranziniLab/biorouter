//! Settings in a process with no daemon around it (agent-settings S5): the host an interactive
//! terminal chat installs (`biorouter session`, classic and TUI) and the one ACP's stdio server
//! installs.
//!
//! Both are [`SettingsHost::core`] over this process's own `config.yaml`, capability defaults and
//! `permission.yaml`, with the shared journal. Neither holds a record store (usage, privacy,
//! dictionary, dictation history) or a window channel, so a change to one of those answers where
//! it is changed instead of waiting on anything.
//!
//! - The terminal's host raises cards, which the terminal's approval prompt answers (Allow or
//!   Deny), and asks the system sign-in for the changes that need it. It counts the enabled
//!   scheduled runs from `schedule.json`, read only, and when that file cannot be read the card
//!   says "scheduled runs" with no count. It is installed only for an interactive chat whose
//!   stdin is a terminal: `biorouter run`, a scheduled run and a pipe install none, so their
//!   chats are offered no settings tool.
//! - ACP's host raises no card (decision O-8): an ACP client changes a cosmetic setting or
//!   tightens a safeguard, and every change that needs the person answers with where to make it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;

use super::approval::ReachCounts;
use super::host::{SettingsHost, Surroundings};
use crate::config::BioRouterMode;

/// The approval mode a terminal chat's own change set, waiting for the session to follow it
/// ([`take_chat_mode`]). The agent's mode changes only through `Agent::set_mode`, which the
/// terminal session calls.
static PENDING_MODE: Mutex<Option<(String, BioRouterMode)>> = Mutex::new(None);

/// What a terminal host knows of its surroundings.
pub struct TerminalSurroundings {
    /// `schedule.json`, when its path is known.
    schedule_file: Option<PathBuf>,
}

impl TerminalSurroundings {
    /// The surroundings of this machine's terminal.
    pub fn standard() -> Self {
        // The path the scheduler uses, without its `create_dir_all`: counting creates nothing.
        Self {
            schedule_file: Some(crate::config::paths::Paths::data_dir().join("schedule.json")),
        }
    }

    /// Surroundings that read the schedule file at `path`.
    pub fn with_schedule_file(path: PathBuf) -> Self {
        Self {
            schedule_file: Some(path),
        }
    }
}

#[async_trait]
impl Surroundings for TerminalSurroundings {
    async fn reach_counts(&self) -> ReachCounts {
        ReachCounts {
            schedules: self.schedule_file.as_deref().and_then(enabled_schedules),
            // A terminal reads no other chat's saved watches; the card names them without a
            // count.
            watches: None,
        }
    }

    async fn set_chat_mode(&self, session_id: &str, mode: BioRouterMode) {
        *PENDING_MODE.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((session_id.to_string(), mode));
    }
}

/// The approval mode `session_id`'s own settings change set, once: the terminal session passes
/// it to `Agent::set_mode` at its next event or prompt. A change another chat made is left for
/// that chat.
pub fn take_chat_mode(session_id: &str) -> Option<BioRouterMode> {
    let mut pending = PENDING_MODE.lock().unwrap_or_else(PoisonError::into_inner);
    match pending.as_ref() {
        Some((session, _)) if session == session_id => pending.take().map(|(_, mode)| mode),
        _ => None,
    }
}

/// How many scheduled runs `schedule.json` at `path` holds that are not paused, read without
/// writing anything. `Some(0)` when the file does not exist; `None` when it cannot be read or
/// parsed, so the card names scheduled runs without a count rather than a wrong one.
pub fn enabled_schedules(path: &Path) -> Option<usize> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(0),
        Err(_) => return None,
    };
    if text.trim().is_empty() {
        return Some(0);
    }
    let jobs: Vec<crate::scheduler::ScheduledJob> = serde_json::from_str(&text).ok()?;
    Some(jobs.iter().filter(|job| !job.paused).count())
}

/// Whether a CLI session installs the terminal's host: an interactive chat whose stdin is a
/// terminal, and not a scheduled run.
pub fn installs_terminal_host(interactive: bool, stdin_is_terminal: bool, scheduled: bool) -> bool {
    interactive && stdin_is_terminal && !scheduled
}

/// The host an interactive terminal chat installs.
pub fn terminal_host() -> SettingsHost {
    SettingsHost::core()
        .with_cards(true)
        .with_os_auth(true)
        .with_surroundings(Arc::new(TerminalSurroundings::standard()))
}

/// The host ACP's stdio server installs: no cards (O-8).
pub fn acp_host() -> SettingsHost {
    SettingsHost::core().with_acp(true).with_cards(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_interactive_chat_at_a_terminal_installs_the_host() {
        assert!(installs_terminal_host(true, true, false));
        for (interactive, terminal, scheduled) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
            (false, false, false),
        ] {
            assert!(
                !installs_terminal_host(interactive, terminal, scheduled),
                "{interactive} {terminal} {scheduled}"
            );
        }
    }

    /// The count comes from the file alone, paused runs left out; a file that cannot be read
    /// gives no count, so the card says "scheduled runs" with none.
    #[test]
    fn the_terminal_counts_enabled_schedules_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedule.json");
        assert_eq!(enabled_schedules(&path), Some(0));
        let job = |id: &str, paused: bool| {
            serde_json::json!({
                "id": id,
                "source": "/tmp/flow.yaml",
                "cron": "0 0 * * * *",
                "last_run": null,
                "paused": paused,
            })
        };
        std::fs::write(
            &path,
            serde_json::to_string(&vec![job("a", false), job("b", true), job("c", false)]).unwrap(),
        )
        .unwrap();
        assert_eq!(enabled_schedules(&path), Some(2));
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(enabled_schedules(&path), None);
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            vec!["schedule.json"],
            "the count wrote beside the file"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[tokio::test]
    async fn the_card_names_scheduled_runs_with_a_count_or_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedule.json");
        std::fs::write(&path, "[]").unwrap();
        let counts = TerminalSurroundings::with_schedule_file(path.clone())
            .reach_counts()
            .await;
        assert_eq!(counts.schedules, Some(0));
        assert_eq!(counts.watches, None);
        std::fs::write(&path, "nonsense").unwrap();
        let counts = TerminalSurroundings::with_schedule_file(path)
            .reach_counts()
            .await;
        assert_eq!(counts.schedules, None);
    }

    /// A terminal chat follows its own mode change once; another chat's is left for it.
    #[tokio::test]
    async fn the_chat_that_changed_the_mode_follows_it_once() {
        let surroundings = TerminalSurroundings::with_schedule_file(PathBuf::new());
        surroundings
            .set_chat_mode("chat-a", BioRouterMode::Approve)
            .await;
        assert_eq!(take_chat_mode("chat-b"), None);
        assert_eq!(take_chat_mode("chat-a"), Some(BioRouterMode::Approve));
        assert_eq!(take_chat_mode("chat-a"), None);
    }
}
