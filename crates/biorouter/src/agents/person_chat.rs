//! Whether a chat is a person's own chat: the one question Crew, Models and Settings ask
//! before they offer a tool that acts as the person or changes what is theirs.
//!
//! Moved here unchanged from Crew (`crew_extension::is_persons_chat`, AO-12), so the three
//! capabilities share one rule rather than three copies that could drift apart. What a
//! capability then offers in such a chat is [`crate::agents::person_tools::offer`].

use crate::agents::extension_manager::ExtensionManager;
use crate::session::{session_manager::SessionType, SessionManager};

/// The in-process server every app's agent with a page carries (`routes/apps.rs`).
pub(crate) const APP_CONTROL_EXTENSION: &str = "appcontrol";
/// The daemon names every app's chat `app:<app id>` and every worker profile's
/// `app:<app id>:<profile>`; the desktop's `chatKindOf` reads it the same way.
pub(crate) const APP_SESSION_NAME_PREFIX: &str = "app:";

/// Whether `session_id` is a person's own chat (AO-12): a `SessionType::User` chat that is not
/// an app's. Fails closed: a chat whose row or extensions cannot be read is not one.
///
/// An app's chat is recognised three ways, because none alone is durable: the daemon's name
/// for it (`app:…`, which the auto-namer can replace after the first turn), the mark or the key
/// on its row (absent when an older page sent no client id) and the app-control server its agent
/// carries (absent from an app that turned its page control off). Apps cannot arm a platform
/// capability in the first place (`app_platform_tools`), so this is a second fence.
///
/// A coding agent's child (Claude Code, Codex) reaching the tools over the bridge is asked the
/// same question and nothing more (owner ruling D3): in the person's own chat it may read and
/// change as they can, each change on their proof-backed card, and a read still takes the
/// bridge's capability, which for both coding agents is Public. In an app's chat or a subagent
/// it is refused, as any model there is.
pub(crate) async fn is_persons_chat(
    sessions: &SessionManager,
    extensions: Option<&ExtensionManager>,
    session_id: &str,
) -> bool {
    let Some(extensions) = extensions else {
        return false;
    };
    if extensions.is_extension_enabled(APP_CONTROL_EXTENSION).await {
        return false;
    }
    sessions
        .get_session(session_id, false)
        .await
        .is_ok_and(|session| {
            session.session_type == SessionType::User
                && !session.name.starts_with(APP_SESSION_NAME_PREFIX)
                && !crate::privacy::next_turn::is_of_an_application(&session)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::{ExtensionConfig, PlatformExtensionContext};
    use std::sync::Arc;

    /// A manager with a store of its own, and a chat of `session_type` named `name` in it.
    async fn chat(
        session_type: SessionType,
        name: &str,
    ) -> (tempfile::TempDir, Arc<ExtensionManager>, String) {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            dir.path().to_path_buf(),
        ));
        let session = manager
            .get_context()
            .session_manager
            .create_session(dir.path().to_path_buf(), name.to_owned(), session_type)
            .await
            .unwrap();
        (dir, manager, session.id)
    }

    /// Load a server under the app-control name, as `configure_agent` injects it into an
    /// app's agent. Its body is irrelevant: only the name is asked.
    async fn carry_app_control(manager: &Arc<ExtensionManager>) {
        let context = PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(manager)),
            session_manager: manager.get_context().session_manager.clone(),
        };
        let config = ExtensionConfig::Platform {
            name: APP_CONTROL_EXTENSION.to_owned(),
            description: String::new(),
            bundled: None,
            available_tools: Vec::new(),
        };
        manager
            .add_client(
                APP_CONTROL_EXTENSION.to_owned(),
                config,
                Arc::new(crate::agents::settings_extension::SettingsClient::new(
                    context,
                )),
                None,
                None,
            )
            .await;
        assert!(manager.is_extension_enabled(APP_CONTROL_EXTENSION).await);
    }

    async fn asked(manager: &Arc<ExtensionManager>, session_id: &str) -> bool {
        is_persons_chat(
            &manager.get_context().session_manager,
            Some(manager.as_ref()),
            session_id,
        )
        .await
    }

    /// The person's own chat is the one kind that answers yes: a `User` chat, whatever its
    /// name, so long as the name is not an app's.
    #[tokio::test]
    async fn a_users_own_chat_is_a_persons_chat() {
        for name in ["A chat", "New session", "apps I like", "application notes"] {
            let (_dir, manager, id) = chat(SessionType::User, name).await;
            assert!(asked(&manager, &id).await, "{name}");
        }
    }

    /// Every other kind answers no, and each for its own reason: no person is present
    /// (subagent, scheduled run, hidden session), the desktop's terminal dock is not a chat
    /// with tools, and an app's page could author the request.
    #[tokio::test]
    async fn no_other_session_is_a_persons_chat() {
        for (session_type, name) in [
            (SessionType::SubAgent, "A subagent"),
            (SessionType::Scheduled, "A scheduled run"),
            (SessionType::Hidden, "A hidden session"),
            (SessionType::Terminal, "A terminal"),
            (SessionType::User, "app:lab-notebook"),
            (SessionType::User, "app:lab-notebook:critic"),
        ] {
            let (_dir, manager, id) = chat(session_type, name).await;
            assert!(!asked(&manager, &id).await, "{session_type:?} {name}");
        }
    }

    /// A decision chat (a decision model bound as the chat's main model) is the person's own
    /// chat: the rule asks whose chat it is, never which model it is bound to. It has no tool
    /// loop (`Agent::reply` answers it with one decision), so no capability tool is offered or
    /// called there whatever this answers. Pinned so the pull request that turns Model setup
    /// or Settings on decides what such a chat lists, dispatches and hosts (design "Which
    /// chats", S5).
    #[tokio::test]
    async fn a_decision_chat_is_a_persons_chat() {
        let (_dir, manager, id) = chat(SessionType::User, "A decision chat").await;
        manager
            .get_context()
            .session_manager
            .update(&id)
            .provider_name(crate::providers::decision::chat::DECISION_CHAT_PROVIDERS[0])
            .apply()
            .await
            .unwrap();
        let row = manager
            .get_context()
            .session_manager
            .get_session(&id, false)
            .await
            .unwrap();
        assert!(crate::providers::decision::chat::is_decision_chat_provider(
            row.provider_name.as_deref().unwrap()
        ));
        assert!(asked(&manager, &id).await);
    }

    /// A non-interactive run answers by its kind, not by whether anyone is watching. A
    /// scheduled run (`SessionType::Scheduled`) is not a person's chat. The CLI's `biorouter
    /// run` and a detached `workspace_open {new: {prompt}}` turn make a `User` chat, which is:
    /// nobody may be at the keyboard, and what stops a change there is its proof-backed card,
    /// which no one can answer. Pinned so S5 and Models pull request 4 decide, per kind, what
    /// such a run lists, dispatches and hosts.
    #[tokio::test]
    async fn a_non_interactive_run_answers_by_its_kind() {
        let (_dir, manager, id) = chat(SessionType::Scheduled, "A scheduled run").await;
        assert!(!asked(&manager, &id).await);
        for name in ["CLI Session", "A detached workspace turn"] {
            let (_dir, manager, id) = chat(SessionType::User, name).await;
            assert!(asked(&manager, &id).await, "{name}");
        }
    }

    // A Crew-scoped chat is a `User` chat, so this rule alone answers yes for it; every reader
    // asks the Crew scope beside it (`crew_tool_standing`, `CrewManager::authorize_session_tool`),
    // which refuses Model setup's and Settings' tools there. That case needs Crew's registry
    // fixtures and lives with them: `crew::freshness_tests::
    // a_crew_scoped_chat_is_a_persons_chat_whose_scope_refuses_the_person_capabilities`.

    /// An app's chat the auto-namer renamed still carries the app-control server, and that is
    /// enough: the name alone is not durable.
    #[tokio::test]
    async fn a_renamed_app_chat_is_recognised_by_its_app_control_server() {
        let (_dir, manager, id) = chat(SessionType::User, "Plate reader analysis").await;
        assert!(asked(&manager, &id).await);
        carry_app_control(&manager).await;
        assert!(!asked(&manager, &id).await);
    }

    /// The page was not opened since the auto-namer gave the chat a title, so nothing is loaded and
    /// the row has no mark. Its key still says that it is an app's.
    #[tokio::test]
    async fn a_renamed_app_chat_is_recognised_by_its_key() {
        let (dir, manager, _) = chat(SessionType::User, "A chat").await;
        let sessions = manager.get_context().session_manager.clone();
        let (app, _) = sessions
            .get_or_create_by_external_key(
                "app:lab-notebook:c-1",
                dir.path().to_path_buf(),
                "app:lab-notebook".to_owned(),
                SessionType::User,
            )
            .await
            .unwrap();
        let title = sessions
            .update(&app.id)
            .system_generated_name("Plate reader analysis");
        title.apply().await.unwrap();
        assert!(!asked(&manager, &app.id).await);
        // A copy has no page, so it is the person's.
        let copy = sessions.copy_session(&app.id, "A copy".to_owned()).await;
        assert!(asked(&manager, &copy.unwrap().id).await);
    }

    /// Fails closed: a chat whose row cannot be read, and a caller that holds no extension
    /// manager, are not a person's chat.
    #[tokio::test]
    async fn an_unreadable_chat_is_not_a_persons_chat() {
        let (_dir, manager, id) = chat(SessionType::User, "A chat").await;
        assert!(!asked(&manager, "no-such-chat").await);
        assert!(
            !is_persons_chat(&manager.get_context().session_manager, None, &id).await,
            "without an extension manager the app-control check cannot be made"
        );
    }
}
