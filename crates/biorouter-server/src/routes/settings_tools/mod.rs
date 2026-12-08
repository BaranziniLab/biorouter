//! The daemon's settings host (agent-settings design, "Hosts").
//!
//! [`install`] builds the one [`SettingsHost`] this daemon's chats and the tool row's Undo route
//! share: the core stores (`config.yaml`, capability defaults, `permission.yaml`), the calling
//! chat's own state on the session row, and what only the daemon knows: how many scheduled runs
//! and background watches an approval-mode change reaches, and the live agent of the calling
//! chat, which follows a new approval mode at once (decision O-4).
//!
//! Its `config.yaml` writes pass the configuration routes' whole refusal chain
//! ([`RouteConfigGate`]), in the routes' order and with their sentences, and the records other
//! services own are reached through their owners behind their own doors: the privacy master
//! switch and the mixing policy in the core ([`SettingsHost::with_privacy_records`]), the usage
//! limits, the dictionary and the dictation history here ([`records`]). Window-owned and
//! main-owned settings reach the app's windows through one [`WindowChannel`] (S4), which the
//! windows answer on `PUT /settings/client-state`.
//!
//! Nothing here offers a tool to a model. The settings capability (S5) calls this host.

pub mod records;

use std::sync::Arc;

use async_trait::async_trait;
use biorouter::catalog::CatalogEvents;
use biorouter::config::BioRouterMode;
use biorouter::session::SessionManager;
use biorouter::settings::appliers::RouteConfigGate;
use biorouter::settings::approval::ReachCounts;
use biorouter::settings::host::{self, SessionChatStore, SettingsHost, Surroundings};
use biorouter::settings::window::WindowChannel;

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

/// The host for this daemon. `main` says the windows are the desktop app's, with a main
/// process behind them; a `biorouter serve` daemon passes `false` (its windows are browser
/// pages).
pub fn host(state: Arc<AppState>, main: bool) -> SettingsHost {
    SettingsHost::core()
        .with_config_gate(Arc::new(RouteConfigGate))
        .with_privacy_records()
        .with_record(records::USAGE, Arc::new(records::UsageRecord))
        .with_record(records::DICTIONARY, Arc::new(records::DictionaryRecord))
        .with_record(
            records::DICTATION_HISTORY,
            Arc::new(records::DictationHistoryRecord),
        )
        .with_chats(Arc::new(SessionChatStore::new(Arc::new(
            SessionManager::instance(),
        ))))
        .with_surroundings(Arc::new(DaemonSurroundings::new(state)))
        .with_windows(
            Arc::new(WindowChannel::new(CatalogEvents::global().clone())),
            main,
        )
}

/// Publish this daemon's settings host. Called once at startup, beside Crew's and Model
/// setup's; `main` is false on a `biorouter serve` daemon (`serve_ui` set).
pub fn install(state: Arc<AppState>, main: bool) {
    host::install(Arc::new(host(state, main)));
}
