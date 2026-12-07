//! The daemon's settings host (agent-settings design, "Hosts").
//!
//! [`install`] builds the one [`SettingsHost`] this daemon's chats and the tool row's Undo route
//! share: the core stores (`config.yaml`, capability defaults, `permission.yaml`), the calling
//! chat's own state on the session row, and what only the daemon knows: how many scheduled runs
//! and background watches an approval-mode change reaches, and the live agent of the calling
//! chat, which follows a new approval mode at once (decision O-4). The records other services
//! own (privacy, mixing, usage, dictionary, dictation history) are registered once their doors'
//! bodies take a standing (S2); until then the tier rule says they are changed in Settings.
//!
//! Nothing here offers a tool to a model. The settings capability (S5) calls this host.

use std::sync::Arc;

use async_trait::async_trait;
use biorouter::config::BioRouterMode;
use biorouter::session::SessionManager;
use biorouter::settings::approval::ReachCounts;
use biorouter::settings::host::{self, SessionChatStore, SettingsHost, Surroundings};

use crate::state::AppState;

/// What the daemon knows around a settings change.
pub struct DaemonSurroundings {
    state: Arc<AppState>,
}

impl DaemonSurroundings {
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }
}

#[async_trait]
impl Surroundings for DaemonSurroundings {
    async fn reach_counts(&self) -> ReachCounts {
        let schedules = self
            .state
            .scheduler()
            .list_scheduled_jobs()
            .await
            .iter()
            .filter(|job| !job.paused)
            .count();
        let watches = biorouter::agents::saved_watch_count(self.state.session_manager())
            .await
            .ok();
        ReachCounts {
            schedules: Some(schedules),
            watches,
        }
    }

    async fn set_chat_mode(&self, session_id: &str, mode: BioRouterMode) {
        if let Some(agent) = self.state.peek_agent(session_id).await {
            agent.set_mode(mode);
        }
    }
}

/// The host for this daemon.
pub fn host(state: Arc<AppState>) -> SettingsHost {
    SettingsHost::core()
        .with_chats(Arc::new(SessionChatStore::new(Arc::new(
            SessionManager::instance(),
        ))))
        .with_surroundings(Arc::new(DaemonSurroundings::new(state)))
}

/// Publish this daemon's settings host. Called once at startup, beside Crew's and Model
/// setup's.
pub fn install(state: Arc<AppState>) {
    host::install(Arc::new(host(state)));
}
