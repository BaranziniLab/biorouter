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

pub(crate) use promote::memory_enabled_for;
pub use promote::scan_and_draft;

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
        if scan_and_draft(
            &manager,
            provider,
            Trigger::FirstTurn { session_id },
            cancel,
        )
        .await
        .is_err()
        {
            tracing::warn!("First-turn memory scan failed");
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
