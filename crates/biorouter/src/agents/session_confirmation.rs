use std::collections::{HashMap, HashSet};

use rmcp::model::JsonObject;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::permission::permission_confirmation::PrincipalType;
use crate::permission::{Permission, PermissionConfirmation};
use crate::session::session_manager::SessionType;
use crate::session::Session;
use crate::tool_inspection::{InspectionAction, InspectionResult};

use super::agent::{Agent, ConfirmationOutcome};

pub(super) const SKILL_SEARCH_TOOL: &str = "skills__searchSkills";

tokio::task_local! {
    pub(super) static SESSION_APPROVAL_DISPATCH: ();
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct SkillSearch {
    query: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl SkillSearch {
    fn exact(tool: &str, arguments: &JsonObject) -> Option<Self> {
        if tool != SKILL_SEARCH_TOOL {
            return None;
        }
        let mut search = Self {
            query: None,
            offset: None,
            limit: None,
        };
        for (key, value) in arguments {
            match key.as_str() {
                "query" => {
                    let query = value.as_str()?;
                    if query.len() > 1024 {
                        return None;
                    }
                    search.query = Some(query.to_owned());
                }
                "offset" => search.offset = Some(usize::try_from(value.as_u64()?).ok()?),
                "limit" => search.limit = Some(usize::try_from(value.as_u64()?).ok()?),
                _ => return None,
            }
        }
        Some(search)
    }

    pub(super) fn ordinary_prompt(
        tool: &str,
        arguments: &JsonObject,
        request_id: &str,
        inspections: &[InspectionResult],
    ) -> Option<Self> {
        let mut asks = inspections.iter().filter(|result| {
            result.tool_request_id == request_id
                && !matches!(
                    result.action,
                    InspectionAction::Allow | InspectionAction::Warn
                )
        });
        let ask = asks.next()?;
        if asks.next().is_some()
            || ask.inspector_name != "permission"
            || ask.action != InspectionAction::RequireApproval(None)
        {
            return None;
        }
        Self::exact(tool, arguments)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct SessionKey {
    id: String,
    incarnation: i64,
}

struct Prompt {
    request_id: String,
    session: SessionKey,
    search: SkillSearch,
    cancellation: CancellationToken,
}

#[derive(Default)]
pub(super) struct SessionConfirmations {
    pending: HashMap<Uuid, Prompt>,
    grants: HashMap<String, (i64, HashSet<SkillSearch>)>,
}

impl SessionConfirmations {
    fn has_grant(&self, session: &SessionKey, search: &SkillSearch) -> bool {
        self.grants
            .get(&session.id)
            .is_some_and(|(incarnation, grants)| {
                *incarnation == session.incarnation && grants.contains(search)
            })
    }

    fn grant(&mut self, session: SessionKey, search: SkillSearch) {
        let (incarnation, grants) = self.grants.entry(session.id).or_default();
        if *incarnation != session.incarnation {
            *incarnation = session.incarnation;
            grants.clear();
        }
        // Each search required its own proven decision. Stop, session disposal
        // or a new incarnation ends the grant, so later choices do not evict it.
        grants.insert(search);
    }

    fn revoke(&mut self, session_id: &str) {
        self.grants.remove(session_id);
        self.pending
            .retain(|_, prompt| prompt.session.id != session_id);
    }
}

pub(super) enum SessionApproval {
    Ineligible,
    Offer(Uuid),
    Reused,
}

impl Agent {
    async fn session_key(&self, session_id: &str) -> Option<SessionKey> {
        let incarnation = self
            .config
            .session_manager
            .session_incarnation(session_id)
            .await
            .ok()
            .flatten()
            .filter(|incarnation| *incarnation != 0)?;
        Some(SessionKey {
            id: session_id.to_owned(),
            incarnation,
        })
    }

    pub(super) async fn prepare_session_approval(
        &self,
        session: &Session,
        expected_incarnation: Option<i64>,
        request_id: &str,
        token: Uuid,
        search: SkillSearch,
        cancellation: Option<&CancellationToken>,
    ) -> SessionApproval {
        if session.session_type != SessionType::User
            || session.parent_session_id.is_some()
            || crate::user_surface::no_human_surface()
        {
            return SessionApproval::Ineligible;
        }
        let Some(cancellation) = cancellation else {
            return SessionApproval::Ineligible;
        };
        let Some(skills) = super::extension_manager::resolve_bundled_extension("skills") else {
            return SessionApproval::Ineligible;
        };
        if !self
            .extension_manager
            .is_bundled_target_tool_available(&skills, "searchSkills")
            .await
        {
            return SessionApproval::Ineligible;
        }
        let Some(session) = self.session_key(&session.id).await else {
            return SessionApproval::Ineligible;
        };
        let Ok(mut state) = self.session_confirmations.lock() else {
            return SessionApproval::Ineligible;
        };
        if Some(session.incarnation) != expected_incarnation || cancellation.is_cancelled() {
            return SessionApproval::Ineligible;
        }
        if state.has_grant(&session, &search) {
            return SessionApproval::Reused;
        }
        state.pending.insert(
            token,
            Prompt {
                request_id: request_id.to_owned(),
                session,
                search,
                cancellation: cancellation.clone(),
            },
        );
        SessionApproval::Offer(token)
    }

    pub(super) fn forget_session_approval_prompt(&self, request_id: &str) {
        if let Ok(mut state) = self.session_confirmations.lock() {
            state
                .pending
                .retain(|_, prompt| prompt.request_id != request_id);
        }
    }

    pub fn revoke_session_approvals(&self, session_id: &str) {
        if let Ok(mut state) = self.session_confirmations.lock() {
            state.revoke(session_id);
        }
    }

    pub async fn approve_tool_for_session(
        &self,
        session_id: &str,
        token: &str,
        principal: PrincipalType,
        authority: crate::pending_user_action::DecisionAuthority,
    ) -> ConfirmationOutcome {
        if principal != PrincipalType::Tool || !authority.is_proven_person() {
            return ConfirmationOutcome::Unproven;
        }
        let Ok(token) = Uuid::parse_str(token) else {
            return ConfirmationOutcome::Unknown;
        };
        let Some(session) = self.session_key(session_id).await else {
            return ConfirmationOutcome::Unknown;
        };
        let Ok(mut state) = self.session_confirmations.lock() else {
            return ConfirmationOutcome::Unknown;
        };
        let Some(prompt) = state.pending.get(&token) else {
            return ConfirmationOutcome::Unknown;
        };
        if prompt.session != session || prompt.cancellation.is_cancelled() {
            return ConfirmationOutcome::Unproven;
        }
        let Some(sender) = self
            .pending_confirmations
            .lock()
            .ok()
            .and_then(|mut pending| {
                if pending.get(&prompt.request_id)?.token != token {
                    return None;
                }
                pending
                    .remove(&prompt.request_id)
                    .map(|pending| pending.sender)
            })
        else {
            return ConfirmationOutcome::Unknown;
        };
        let Some(prompt) = state.pending.remove(&token) else {
            return ConfirmationOutcome::Unknown;
        };
        // The current request consumes only a one-call decision. A reusable
        // grant is kept in memory and never passed to the persistent store.
        if sender
            .send(PermissionConfirmation {
                principal_type: principal,
                permission: Permission::AllowOnce,
            })
            .is_err()
        {
            return ConfirmationOutcome::Unknown;
        }
        state.grant(prompt.session, prompt.search);
        ConfirmationOutcome::Delivered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::object;

    fn inspection(name: &str, action: InspectionAction) -> InspectionResult {
        InspectionResult {
            tool_request_id: "request-a".into(),
            action,
            reason: String::new(),
            confidence: 1.0,
            inspector_name: name.into(),
            finding_id: None,
        }
    }

    #[test]
    fn only_the_ordinary_permission_ask_can_offer_session_approval() {
        let args = object!({"query": "example"});
        let offer = |results: &[InspectionResult]| {
            SkillSearch::ordinary_prompt(SKILL_SEARCH_TOOL, &args, "request-a", results).is_some()
        };
        let ordinary = inspection("permission", InspectionAction::RequireApproval(None));
        assert!(offer(std::slice::from_ref(&ordinary)));
        assert!(!offer(&[]));
        assert!(!offer(&[
            ordinary.clone(),
            inspection("managed", InspectionAction::RequireApproval(None)),
        ]));
        assert!(!offer(&[
            ordinary,
            inspection("managed", InspectionAction::Deny)
        ]));
        assert!(!offer(&[inspection(
            "permission",
            InspectionAction::RequireApproval(Some("Always confirm".into())),
        )]));
    }

    #[tokio::test]
    async fn live_session_approval_checks_proof_origin_and_lifecycle() {
        use crate::agents::agent::AgentConfig;
        use crate::config::{permission::PermissionManager, BioRouterMode};
        use crate::execution::manager::AgentManager;
        use crate::pending_user_action::DecisionAuthority;
        use crate::session::SessionManager;
        use std::sync::Arc;
        use tokio::sync::oneshot::error::TryRecvError;

        let dir = tempfile::tempdir().unwrap();
        let sessions = Arc::new(SessionManager::new(dir.path().join("store")));
        let agent = Arc::new(Agent::with_config(
            AgentConfig::new(
                sessions.clone(),
                Arc::new(PermissionManager::new(dir.path().join("permissions"))),
                None,
                BioRouterMode::Approve,
            )
            .with_project_hooks(false),
        ));
        let root = sessions
            .create_session(
                dir.path().into(),
                "First fixture chat".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let other = sessions
            .create_session(
                dir.path().into(),
                "Second fixture chat".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let root_key = agent.session_key(&root.id).await.unwrap();
        let other_key = agent.session_key(&other.id).await.unwrap();
        let search = SkillSearch::exact(SKILL_SEARCH_TOOL, &object!({"query": "example"})).unwrap();

        let park = |request_id: &str| {
            let (decision, token) = agent.register_confirmation_channel(request_id);
            agent.session_confirmations.lock().unwrap().pending.insert(
                token,
                Prompt {
                    request_id: request_id.into(),
                    session: root_key.clone(),
                    search: search.clone(),
                    cancellation: CancellationToken::new(),
                },
            );
            (decision, token.to_string())
        };
        let (mut decision, token) = park("first");
        let proven = DecisionAuthority::for_test_proven();
        let approve = |session, token, authority| {
            agent.approve_tool_for_session(session, token, PrincipalType::Tool, authority)
        };
        assert_eq!(
            approve(&root.id, &token, DecisionAuthority::unproven()).await,
            ConfirmationOutcome::Unproven
        );
        assert_eq!(
            approve(&other.id, &token, proven).await,
            ConfirmationOutcome::Unproven
        );
        assert!(matches!(decision.try_recv(), Err(TryRecvError::Empty)));
        assert!(!agent
            .session_confirmations
            .lock()
            .unwrap()
            .has_grant(&root_key, &search));

        assert_eq!(
            approve(&root.id, &token, proven).await,
            ConfirmationOutcome::Delivered
        );
        assert_eq!(
            decision.try_recv().unwrap().permission,
            Permission::AllowOnce
        );
        assert_eq!(
            approve(&root.id, &token, proven).await,
            ConfirmationOutcome::Unknown
        );
        {
            let grants = agent.session_confirmations.lock().unwrap();
            assert!(grants.has_grant(&root_key, &search));
            assert!(!grants.has_grant(&other_key, &search));
        }

        assert!(agent
            .config
            .permission_manager
            .get_user_permission(SKILL_SEARCH_TOOL)
            .is_none());
        let (_superseded, old_token) = park("reused-request");
        let (mut current, _current_token) = park("reused-request");
        assert_eq!(
            approve(&root.id, &old_token, proven).await,
            ConfirmationOutcome::Unknown
        );
        assert!(matches!(current.try_recv(), Err(TryRecvError::Empty)));

        let (mut pending_at_stop, stopped_token) = park("stopped");
        let manager = AgentManager::new(
            sessions.clone(),
            dir.path().join("schedule.json"),
            dir.path().join("config"),
            None,
        )
        .await
        .unwrap();
        manager.register_agent(root.id.clone(), agent.clone()).await;
        manager.remove_session(&root.id).await.unwrap();
        assert_eq!(
            approve(&root.id, &stopped_token, proven).await,
            ConfirmationOutcome::Unknown
        );
        assert!(matches!(
            pending_at_stop.try_recv(),
            Err(TryRecvError::Empty)
        ));
        assert!(!agent
            .session_confirmations
            .lock()
            .unwrap()
            .has_grant(&root_key, &search));

        let (mut pending_at_delete, deleted_token) = park("deleted");
        sessions.delete_session(&root.id).await.unwrap();
        assert!(agent.session_key(&root.id).await.is_none());
        assert_eq!(
            approve(&root.id, &deleted_token, proven).await,
            ConfirmationOutcome::Unknown
        );
        assert!(matches!(
            pending_at_delete.try_recv(),
            Err(TryRecvError::Empty)
        ));
    }

    #[test]
    fn grants_match_exact_skill_search_session_and_incarnation_until_revoked() {
        let exact = SkillSearch::exact(
            "skills__searchSkills",
            &object!({"query": "example", "limit": 3}),
        )
        .unwrap();
        let reordered = SkillSearch::exact(
            "skills__searchSkills",
            &object!({"limit": 3, "query": "example"}),
        )
        .unwrap();
        let other_query = SkillSearch::exact(
            "skills__searchSkills",
            &object!({"query": "other", "limit": 3}),
        )
        .unwrap();
        let other_page = SkillSearch::exact(
            "skills__searchSkills",
            &object!({"query": "example", "limit": 4}),
        )
        .unwrap();
        assert!(SkillSearch::exact(
            "skills__loadSkill",
            &object!({"query": "example", "limit": 3})
        )
        .is_none());
        assert!(
            SkillSearch::exact("skills__searchSkills", &object!({"unexpected": true})).is_none()
        );
        assert!(SkillSearch::exact("skills__searchSkills", &object!({"limit": -1})).is_none());
        let session = SessionKey {
            id: "synthetic-a".into(),
            incarnation: 1,
        };
        let another = SessionKey {
            id: "synthetic-b".into(),
            incarnation: 1,
        };
        let reused = SessionKey {
            id: session.id.clone(),
            incarnation: 2,
        };
        let mut state = SessionConfirmations::default();
        assert!(!state.has_grant(&session, &exact));
        state.grant(session.clone(), exact);
        assert!(state.has_grant(&session, &reordered));
        for limit in 100..150 {
            let new_search =
                SkillSearch::exact(SKILL_SEARCH_TOOL, &object!({"limit": limit})).unwrap();
            state.grant(session.clone(), new_search);
        }
        assert!(state.has_grant(&session, &reordered));
        assert!(!state.has_grant(&session, &other_query));
        assert!(!state.has_grant(&session, &other_page));
        assert!(!state.has_grant(&another, &reordered));
        assert!(!state.has_grant(&reused, &reordered));
        state.revoke(&session.id);
        assert!(!state.has_grant(&session, &reordered));
    }
}
