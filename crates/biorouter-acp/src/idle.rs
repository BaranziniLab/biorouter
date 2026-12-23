//! Closing the extensions of a chat nobody has used for a while. Each one is a program that runs
//! as long as its chat is open, and a notebook server can stay up for days.
//!
//! The chat stays open to its client. Its next message starts the extensions again, with the
//! model, folder, approval mode and extensions the chat had.

use crate::server::BioRouterAcpAgent;
use biorouter::agents::Agent;
use biorouter::pending_user_action::PendingUserActions;
use std::sync::Weak;
use std::time::Duration;
use tokio::time::Instant;

pub(crate) const AFTER: Duration = Duration::from_secs(30 * 60);

/// When a chat was last used.
pub(crate) struct Used {
    at: Instant,
    /// A job outlived the last turn. Its result is with the shell that ran it, so the chat keeps
    /// its extensions until a later turn ends with nothing running.
    left_work: bool,
}

impl Default for Used {
    fn default() -> Self {
        Self {
            at: Instant::now(),
            left_work: false,
        }
    }
}

impl Used {
    pub(crate) fn turn_ended(&mut self, chat: &str) {
        *self = Self {
            at: Instant::now(),
            left_work: has_work(chat),
        };
    }

    pub(crate) fn may_close(&self, chat: &str, agent: &Agent, after: Duration) -> bool {
        self.at.elapsed() >= after
            && !self.left_work
            && !has_work(chat)
            && !PendingUserActions::global().has_pending_in_session(chat)
            && !agent.runs_a_scheduler()
    }
}

fn has_work(chat: &str) -> bool {
    biorouter_mcp::active_work::active_work()
        .list()
        .iter()
        .any(|item| item.session_id.as_deref() == Some(chat))
}

/// Look now and then, for as long as the server runs.
pub(crate) async fn watch(server: Weak<BioRouterAcpAgent>, after: Duration) {
    let every = (after / 4).clamp(Duration::from_millis(20), Duration::from_secs(60));
    loop {
        tokio::time::sleep(every).await;
        let Some(server) = server.upgrade() else {
            return;
        };
        server.close_idle_chats(after).await;
    }
}
