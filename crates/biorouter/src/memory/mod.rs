use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::conversation::message::Message;
use crate::providers::base::Provider;
use crate::session::session_manager::{SessionManager, SessionType};

pub mod actions;
pub(crate) mod approved;
pub(crate) mod digest;
mod promote;
pub mod review;

pub use promote::scan_and_draft;
pub(crate) use promote::{can_draft, memory_enabled_for};

/// Shown on the Daily Meditation schedule. Fixed text, like every reason here: a schedule's
/// last error is listed to callers who may not see the chats or the model.
pub(crate) const MODEL_CANNOT_DRAFT: &str =
    "Daily Meditation cannot draft memory suggestions with Claude Code, Codex or a saved lead \
     and worker setup, so choose an API or local model for new chats on the Models page.";
pub(crate) const KNOWLEDGE_OFF: &str =
    "Memory suggestions need Knowledge, which is off for new chats, so this run examined no \
     chats. Turn on New chats on the Knowledge page.";
pub(crate) const SCAN_RUNNING: &str =
    "Another scan for memory suggestions was already running, so this run examined no chats.";
pub(crate) const OVER_LIMIT: &str =
    "The request to the model would pass a usage limit, so this run prepared no memory \
     suggestions. Raise or lift the limit in Settings → Usage and cost.";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Project(PathBuf),
    User,
}

#[derive(Clone, Debug)]
pub enum Trigger {
    FirstTurn { session_id: String },
    Nightly { session_id: String },
}

impl Trigger {
    pub fn session_id(&self) -> &str {
        match self {
            Self::FirstTurn { session_id } | Self::Nightly { session_id } => session_id,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanCounts {
    pub examined: usize,
    pub drafted: usize,
    /// Why the scan could not draft from any chat, as a sentence for the person.
    pub not_scanned: Option<&'static str>,
}

impl ScanCounts {
    pub(crate) fn not_scanned(reason: &'static str) -> Self {
        Self {
            not_scanned: Some(reason),
            ..Self::default()
        }
    }

    /// What the chat of a scheduled scan says it did. It names the desktop app because a scan
    /// also runs under `biorouter serve` and in the terminal, where nobody can review.
    pub(crate) fn report(&self) -> String {
        if let Some(reason) = self.not_scanned {
            return reason.to_owned();
        }
        let chats = match self.examined {
            0 => {
                return "There were no more chats to examine. The next run starts again from the \
                        oldest chat."
                    .to_owned()
            }
            1 => "1 chat".to_owned(),
            count => format!("{count} chats"),
        };
        match self.drafted {
            0 => format!("Examined {chats} and prepared no memory suggestions."),
            1 => format!(
                "Examined {chats} and prepared 1 memory suggestion. Review it in the desktop app \
                 under Settings → Advanced → Memory."
            ),
            count => format!(
                "Examined {chats} and prepared {count} memory suggestions. Review them in the \
                 desktop app under Settings → Advanced → Memory."
            ),
        }
    }
}

#[cfg(test)]
mod report_tests {
    use super::*;

    #[test]
    fn a_scan_report_says_what_was_done_or_why_nothing_was() {
        let counts = |examined, drafted| ScanCounts {
            examined,
            drafted,
            not_scanned: None,
        };
        for (counts, expected) in [
            (
                counts(1, 1),
                "Examined 1 chat and prepared 1 memory suggestion. Review it in the desktop app \
                 under Settings → Advanced → Memory.",
            ),
            (
                counts(15, 2),
                "Examined 15 chats and prepared 2 memory suggestions. Review them in the desktop \
                 app under Settings → Advanced → Memory.",
            ),
            (
                counts(15, 0),
                "Examined 15 chats and prepared no memory suggestions.",
            ),
            (
                counts(0, 0),
                "There were no more chats to examine. The next run starts again from the oldest \
                 chat.",
            ),
            (
                ScanCounts::not_scanned(MODEL_CANNOT_DRAFT),
                MODEL_CANNOT_DRAFT,
            ),
        ] {
            assert_eq!(counts.report(), expected);
        }
    }

    /// Knowledge has its switch on its own page, not in the Settings list of capabilities.
    #[test]
    fn a_reason_names_the_place_its_setting_is_in() {
        let registry = crate::settings::registry();
        let place = |id| registry.place_of(registry.entry(id).unwrap()).unwrap();

        let (page, switch) = place("capabilities.knowledge").split_once(" > ").unwrap();
        let sentence = format!("Turn on {switch} on the {page} page.");
        assert!(KNOWLEDGE_OFF.ends_with(&sentence), "{KNOWLEDGE_OFF}");

        let settings = place("usage.monthly_limit").replace(" > ", " → ");
        assert!(OVER_LIMIT.contains(&settings), "{OVER_LIMIT}");
    }
}

#[cfg(test)]
mod first_turn_tests {
    use super::*;

    #[test]
    fn first_turn_requires_one_visible_user_message_in_a_user_chat() {
        let user = Message::user().with_text("First");
        let internal = Message::user().with_text("Hook context").agent_only();
        assert!(is_first_turn(
            SessionType::User,
            &[user.clone(), internal.clone()]
        ));
        assert!(!is_first_turn(SessionType::User, &[internal]));
        assert!(!is_first_turn(
            SessionType::Scheduled,
            std::slice::from_ref(&user)
        ));
        assert!(!is_first_turn(SessionType::User, &[user.clone(), user]));
    }
}

pub(crate) fn is_first_turn(session_type: SessionType, messages: &[Message]) -> bool {
    session_type == SessionType::User
        && messages
            .iter()
            .filter(|message| message.role == rmcp::model::Role::User && message.is_user_visible())
            .take(2)
            .count()
            == 1
}

pub(crate) fn start_first_turn_scan(
    manager: Arc<SessionManager>,
    provider: Arc<dyn Provider>,
    session_id: String,
    cancel: CancellationToken,
) {
    if cancel.is_cancelled() {
        return;
    }
    tokio::spawn(async move {
        if let Err(reason) = scan_and_draft(
            &manager,
            provider,
            Trigger::FirstTurn { session_id },
            cancel,
        )
        .await
        {
            tracing::warn!("First-turn memory scan failed: {reason}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::Scope;

    #[test]
    fn project_scope_requires_a_real_directory() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let file = project.join("file");
        std::fs::write(&file, "").unwrap();

        assert_eq!(
            Scope::project(&project.join("..").join("project")).unwrap(),
            Scope::Project(project.canonicalize().unwrap())
        );
        assert!(Scope::project(&file).is_err());
        assert!(Scope::project(&project.join("missing")).is_err());
        assert!(Scope::project(std::path::Path::new(".")).is_err());
    }

    #[test]
    fn project_scope_keeps_same_basename_projects_separate() {
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let left = left.path().join("project");
        let right = right.path().join("project");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();

        assert_ne!(
            Scope::project(&left).unwrap(),
            Scope::project(&right).unwrap()
        );
    }
}

impl Scope {
    pub fn project(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Project directory must be absolute",
            ));
        }
        let canonical = path.canonicalize()?;
        if !canonical.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Project path is not a directory",
            ));
        }
        Ok(Self::Project(canonical))
    }
}
