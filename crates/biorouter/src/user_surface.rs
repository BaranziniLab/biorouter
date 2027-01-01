//! Whether the code running right now has a person it can put a question to.
//!
//! ⚠ **A rule, not a list.** Any MCP server can park a decision through
//! `create_elicitation`, and any tool can raise an approval, so the set of
//! calls that might need a human is unbounded and no static tool-name list can
//! express this refusal. What CAN be stated is the property of the *caller*:
//! `POST /agent/call_tool` has no admitted turn, no stream, and nothing to draw
//! a card on — so a decision raised beneath it has nowhere to go.
//!
//! Without this, such a card is inserted into a queue only the agent loop
//! drains: it parks for its whole time-to-live with nobody able to answer it,
//! and is then resurrected by the next chat turn, where it appears as a
//! question about something that happened minutes ago.
//!
//! Shaped after [`crate::session_context`]: a `task_local`, so it follows the
//! future rather than the thread, and defaults to "there is a person" — the
//! safe answer, since the cost of being wrong is a card that waits rather than
//! a decision made without anyone.

use std::sync::atomic::{AtomicBool, Ordering};

use tokio::task_local;

task_local! {
    static NO_HUMAN_SURFACE: bool;
}

/// Run `f` with no human surface: anything under it that would park a decision
/// is refused outright instead.
pub async fn without_human_surface<F>(f: F) -> F::Output
where
    F: std::future::Future,
{
    NO_HUMAN_SURFACE.scope(true, f).await
}

/// Is there no person this code could ask?
///
/// `false` outside any scope — the default is that a person exists.
pub fn no_human_surface() -> bool {
    NO_HUMAN_SURFACE.try_with(|flag| *flag).unwrap_or(false)
}

/// Capture before spawning, as [`crate::native_client::carry`] does: a detached run has nobody to
/// ask where the code that starts it has nobody.
pub fn carry<F: std::future::Future>(f: F) -> impl std::future::Future<Output = F::Output> {
    NO_HUMAN_SURFACE.scope(no_human_surface(), f)
}

/// Can a question raised here reach a person and bring the answer back?
///
/// Both halves are needed: someone to show it to, and a process that can tell a person from a
/// program, because the route that takes the answer requires that proof. A `biorouter serve` daemon
/// has no such key, so a question there would wait for its whole time and then fail.
pub fn elicitation_possible() -> bool {
    !no_human_surface() && crate::pending_user_action::user_proof_available()
}

static HOST_ENDS_QUESTIONS: AtomicBool = AtomicBool::new(false);

/// For a host that ends every question itself and tells the person it did: an ACP connection and a
/// headless terminal run. Extensions' questions are still raised there, so that those words are
/// said; nothing waits for an answer.
pub fn this_host_ends_questions() {
    HOST_ENDS_QUESTIONS.store(true, Ordering::Relaxed);
}

pub(crate) fn host_ends_questions() -> bool {
    HOST_ENDS_QUESTIONS.load(Ordering::Relaxed)
}

static HOST_IS_ACP: AtomicBool = AtomicBool::new(false);

/// For a process that serves ACP. Its client is another program, such as an editor, that shows
/// ordinary approval cards. It cannot approve a folder outside a chat's own, and nothing resumes
/// one of its chats after a turn has ended.
pub fn this_host_is_acp() {
    HOST_IS_ACP.store(true, Ordering::Relaxed);
}

pub(crate) fn host_is_acp() -> bool {
    HOST_IS_ACP.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_default_is_that_a_person_exists() {
        // ⚠ The direction of the default is the safety property. Defaulting to
        // "no human" would make every ordinary turn's approval card vanish.
        assert!(!no_human_surface());
    }

    #[tokio::test]
    async fn the_scope_covers_everything_awaited_inside_it() {
        without_human_surface(async {
            assert!(no_human_surface());
            assert!(!elicitation_possible());
            // A nested await is still inside the scope — the point of using a
            // task-local rather than a parameter.
            tokio::task::yield_now().await;
            assert!(no_human_surface());
        })
        .await;
        assert!(
            !no_human_surface(),
            "the scope must not leak past its future"
        );
    }
}
