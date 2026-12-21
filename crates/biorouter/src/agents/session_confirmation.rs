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
pub(super) const INSTALL_EXTENSION_TOOL: &str = "extensionmanager__install_extension";

/// The calls a chat-scoped approval may cover, each tied to the trusted bundled
/// extension that serves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionApprovedTool {
    /// An exact read-only search of the installed skills (#594).
    SkillSearch,
    /// A retry of one digest-pinned marketplace install (#594 follow-up).
    InstallExtension,
}

impl SessionApprovedTool {
    pub(super) fn of(prefixed: &str) -> Option<Self> {
        [Self::SkillSearch, Self::InstallExtension]
            .into_iter()
            .find(|tool| tool.prefixed() == prefixed)
    }

    pub(super) fn prefixed(self) -> &'static str {
        match self {
            Self::SkillSearch => SKILL_SEARCH_TOOL,
            Self::InstallExtension => INSTALL_EXTENSION_TOOL,
        }
    }

    /// The bundled extension that must serve the call.
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::SkillSearch => "skills",
            Self::InstallExtension => "extensionmanager",
        }
    }

    /// The tool's own name inside that extension.
    pub(super) fn tool(self) -> &'static str {
        match self {
            Self::SkillSearch => "searchSkills",
            Self::InstallExtension => {
                super::extension_manager_extension::INSTALL_EXTENSION_TOOL_NAME
            }
        }
    }
}

tokio::task_local! {
    /// Set around the dispatch of a call a chat-scoped approval covered. The
    /// call resolves only to the trusted bundled extension of that tool; `None`
    /// resolves nothing.
    pub(super) static SESSION_APPROVAL_DISPATCH: Option<SessionApprovedTool>;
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
        if !only_the_plain_permission_ask(request_id, inspections) {
            return None;
        }
        Self::exact(tool, arguments)
    }
}

/// Whether the permission inspector's plain ask is the only ask on this call.
/// A managed ask, an always-confirm rule, a finding or a deny is never covered
/// by a chat-scoped approval.
pub(super) fn only_the_plain_permission_ask(
    request_id: &str,
    inspections: &[InspectionResult],
) -> bool {
    let mut asks = inspections.iter().filter(|result| {
        result.tool_request_id == request_id
            && !matches!(
                result.action,
                InspectionAction::Allow | InspectionAction::Warn
            )
    });
    let Some(ask) = asks.next() else {
        return false;
    };
    asks.next().is_none()
        && ask.inspector_name == "permission"
        && ask.action == InspectionAction::RequireApproval(None)
}

/// One chat incarnation. A grant made in it never reaches a chat that reuses
/// its id after a delete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SessionKey {
    pub(super) id: String,
    pub(super) incarnation: i64,
}

impl SessionKey {
    /// The chat's current incarnation, or `None` when it has no known one.
    pub(super) async fn current(
        sessions: &crate::session::SessionManager,
        session_id: &str,
    ) -> Option<Self> {
        let incarnation = sessions
            .session_incarnation(session_id)
            .await
            .ok()
            .flatten()
            .filter(|incarnation| *incarnation != 0)?;
        Some(Self {
            id: session_id.to_owned(),
            incarnation,
        })
    }
}

/// Whether a chat-scoped approval may exist for this chat at all: a person's
/// own top-level chat, on a surface where a person can be asked.
pub(super) fn may_hold_session_approvals(session: &Session) -> bool {
    session.session_type == SessionType::User
        && session.parent_session_id.is_none()
        && !crate::user_surface::no_human_surface()
}

struct Prompt {
    card_id: String,
    session: SessionKey,
    search: SkillSearch,
    cancellation: CancellationToken,
    approved: bool,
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
        SessionKey::current(&self.config.session_manager, session_id).await
    }

    pub(super) async fn prepare_session_approval(
        &self,
        session: &Session,
        expected_incarnation: Option<i64>,
        card_id: &str,
        token: Uuid,
        search: SkillSearch,
        cancellation: Option<&CancellationToken>,
    ) -> SessionApproval {
        if !may_hold_session_approvals(session) {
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
                card_id: card_id.to_owned(),
                session,
                search,
                cancellation: cancellation.clone(),
                approved: false,
            },
        );
        SessionApproval::Offer(token)
    }

    pub(super) fn finish_session_approval_prompt(&self, token: Uuid, received: bool) {
        if let Ok(mut state) = self.session_confirmations.lock() {
            if let Some(prompt) = state.pending.remove(&token) {
                if received && prompt.approved && !prompt.cancellation.is_cancelled() {
                    state.grant(prompt.session, prompt.search);
                }
            }
        }
    }

    pub fn revoke_session_approvals(&self, session_id: &str) {
        if let Ok(mut state) = self.session_confirmations.lock() {
            state.revoke(session_id);
        }
        self.extension_manager
            .install_retry_approvals()
            .revoke(session_id);
    }

    /// The admission that lets the ordinary card for this `install_extension`
    /// call, the tool request `request_id`, be skipped: the person allowed
    /// retries of an archive for the same registry entry and operation in this
    /// chat incarnation. `None` asks as before. The admission covers this one
    /// attempt on this turn, and the caller carries it on this request's own
    /// dispatch; it is the only thing that lets the extension skip its own card
    /// under the grant. The extension then checks the whole binding and the
    /// archive itself, and asks again on any change.
    pub(super) async fn reuse_install_retry_approval(
        &self,
        session: &Session,
        expected_incarnation: Option<i64>,
        call: &super::install_retry_approval::InstallRetryCall,
        request_id: &str,
        cancellation: Option<&CancellationToken>,
    ) -> Option<super::install_retry_approval::InstallRetryAdmission> {
        if !may_hold_session_approvals(session) {
            return None;
        }
        let turn = cancellation.filter(|turn| !turn.is_cancelled())?;
        let tool = SessionApprovedTool::InstallExtension;
        // As a search's grant needs the search graded `Low`, this one needs the
        // install graded this turn as the trusted extension declares it. A tool
        // graded otherwise, or not offered this turn (`Unknown`), asks as before.
        if self.tool_risks.risk_for(tool.prefixed())
            != super::extension_manager_extension::INSTALL_EXTENSION_RISK
        {
            return None;
        }
        let manager = super::extension_manager::resolve_bundled_extension(tool.extension())?;
        if !self
            .extension_manager
            .is_bundled_target_tool_available(&manager, tool.tool())
            .await
        {
            return None;
        }
        let key = self.session_key(&session.id).await?;
        if Some(key.incarnation) != expected_incarnation {
            return None;
        }
        self.extension_manager
            .install_retry_approvals()
            .admit(&key, call, request_id, turn)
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
        let Some(prompt) = state.pending.get_mut(&token) else {
            drop(state);
            // Not a search prompt: perhaps an install card offering retries of
            // one pinned archive. It is held to the same proof and incarnation.
            return self
                .extension_manager
                .install_retry_approvals()
                .approve_offer(
                    crate::pending_user_action::PendingUserActions::global(),
                    &session,
                    &token,
                    authority,
                )
                .unwrap_or(ConfirmationOutcome::Unknown);
        };
        if prompt.session != session || prompt.cancellation.is_cancelled() {
            return ConfirmationOutcome::Unproven;
        }
        // A successful send can still be discarded by a dropped stream. Keep
        // the grant provisional until this exact wait receives the decision.
        let outcome = self.deliver_registered_confirmation(
            &prompt.card_id,
            token,
            PermissionConfirmation {
                principal_type: principal,
                permission: Permission::AllowOnce,
            },
        );
        if outcome == ConfirmationOutcome::Delivered {
            prompt.approved = true;
        }
        outcome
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
            let (decision, token) =
                agent.register_confirmation_channel(request_id, request_id, None);
            agent.session_confirmations.lock().unwrap().pending.insert(
                token,
                Prompt {
                    card_id: request_id.into(),
                    session: root_key.clone(),
                    search: search.clone(),
                    cancellation: CancellationToken::new(),
                    approved: false,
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
        assert!(
            !agent
                .session_confirmations
                .lock()
                .unwrap()
                .has_grant(&root_key, &search),
            "an unread answer cannot grant reuse"
        );
        assert_eq!(
            decision.try_recv().unwrap().permission,
            Permission::AllowOnce
        );
        agent.finish_session_approval_prompt(Uuid::parse_str(&token).unwrap(), true);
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
        let (mut current, current_token) = park("reused-request");
        assert_eq!(
            approve(&root.id, &old_token, proven).await,
            ConfirmationOutcome::Unknown
        );
        assert!(matches!(current.try_recv(), Err(TryRecvError::Empty)));

        agent.finish_session_approval_prompt(Uuid::parse_str(&old_token).unwrap(), false);
        assert!(agent
            .session_confirmations
            .lock()
            .unwrap()
            .pending
            .contains_key(&Uuid::parse_str(&current_token).unwrap()));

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

    /// "Allow for this session" on a pinned install card reaches the extension
    /// manager's offer through the same door and proof rule as a search
    /// approval, and Stop or the agent's removal ends the install grant too.
    #[tokio::test]
    async fn install_retry_offers_use_the_same_door_proof_and_revocation() {
        use super::super::install_retry_approval::{fixture_call, fixture_scope, InstallApproval};
        use crate::agents::agent::AgentConfig;
        use crate::config::{permission::PermissionManager, BioRouterMode};
        use crate::execution::manager::AgentManager;
        use crate::extension_install::{InstallReport, InstallState};
        use crate::pending_user_action::{
            DecisionAuthority, PendingUserActions, ToolApprovalRequest, UserActionRequest,
        };
        use crate::session::SessionManager;
        use std::sync::Arc;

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
        let chat = sessions
            .create_session(
                dir.path().into(),
                "Install retry fixture chat".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let key = agent.session_key(&chat.id).await.unwrap();
        let approvals = agent.extension_manager.install_retry_approvals();
        let scope = fixture_scope(dir.path());
        let failed = InstallReport {
            install_id: "install-fixture".into(),
            state: InstallState::Failed {
                reason: "inert failure".into(),
            },
            extension_name: None,
            display_name: None,
            configured_keys: Vec::new(),
            skills: Vec::new(),
            enabled: false,
            operator_pinned_off: false,
            archive_sha256: Some("cd".repeat(32)),
            dependencies_unpinned: false,
            registry_notice: None,
        };
        let offer = || {
            let (_, first) = approvals.plan(&key, scope.clone());
            approvals.settle(&first, &failed, false);
            let (_, ticket) = approvals.plan(&key, scope.clone());
            let token = Uuid::new_v4();
            assert!(approvals.offer(token, &ticket, &CancellationToken::new()));
            let parked = PendingUserActions::global().park_offering_session_approval(
                &chat.id,
                UserActionRequest::ToolApproval(ToolApprovalRequest {
                    tool_name: "install_extension".into(),
                    arguments: JsonObject::new(),
                    prompt: None,
                    risk: None,
                    preview: None,
                    requires_user_proof: true,
                }),
                &token.to_string(),
            );
            (token.to_string(), parked)
        };
        let approve = |token: String, authority| {
            let agent = agent.clone();
            let chat = chat.id.clone();
            async move {
                agent
                    .approve_tool_for_session(&chat, &token, PrincipalType::Tool, authority)
                    .await
            }
        };

        let (token, parked) = offer();
        assert_eq!(
            approve(token.clone(), DecisionAuthority::unproven()).await,
            ConfirmationOutcome::Unproven
        );
        assert!(PendingUserActions::global().is_pending(parked.id()));
        assert_eq!(
            approve(token.clone(), DecisionAuthority::for_test_proven()).await,
            ConfirmationOutcome::Delivered
        );
        assert!(!PendingUserActions::global().is_pending(parked.id()));
        assert!(approvals.has_grant_for_call(&key, &fixture_call()));
        // Stop: the cancel route revokes every chat-scoped approval.
        agent.revoke_session_approvals(&chat.id);
        assert!(!approvals.has_grant_for_call(&key, &fixture_call()));
        assert_eq!(
            approvals.plan(&key, scope.clone()).0,
            InstallApproval::Fresh
        );

        // The agent's removal (a stopped or deleted chat) ends it the same way.
        let (token, _parked) = offer();
        assert_eq!(
            approve(token, DecisionAuthority::for_test_proven()).await,
            ConfirmationOutcome::Delivered
        );
        assert!(approvals.has_grant_for_call(&key, &fixture_call()));
        let manager = AgentManager::new(
            sessions.clone(),
            dir.path().join("schedule.json"),
            dir.path().join("config"),
            None,
        )
        .await
        .unwrap();
        manager.register_agent(chat.id.clone(), agent.clone()).await;
        manager.remove_session(&chat.id).await.unwrap();
        assert!(!approvals.has_grant_for_call(&key, &fixture_call()));
    }

    /// The ordinary tool card for an install is skipped only for the call a
    /// standing retry grant names, in the same chat incarnation, on a live
    /// turn of a person's own chat, while the trusted bundled extension
    /// manager serves the tool. Everything else asks as before.
    #[tokio::test]
    async fn the_ordinary_install_card_is_skipped_only_for_a_granted_call() {
        use super::super::extension_manager::resolve_bundled_extension;
        use super::super::extension_manager_extension::InstallExtensionParams;
        use super::super::install_retry_approval::{
            fixture_call, fixture_scope, InstallRetryAdmission, InstallRetryCall,
        };
        use crate::agents::agent::AgentConfig;
        use crate::config::{permission::PermissionManager, BioRouterMode};
        use crate::extension_install::{InstallReport, InstallState};
        use crate::pending_user_action::{
            DecisionAuthority, PendingUserActions, ToolApprovalRequest, UserActionRequest,
        };
        use crate::session::SessionManager;
        use std::sync::Arc;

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
        let chat = sessions
            .create_session(
                dir.path().into(),
                "Install reuse fixture chat".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let key = agent.session_key(&chat.id).await.unwrap();

        // A standing grant for the fixture install, made through the door.
        let approvals = agent.extension_manager.install_retry_approvals();
        let scope = fixture_scope(dir.path());
        let (_, first) = approvals.plan(&key, scope.clone());
        approvals.settle(
            &first,
            &InstallReport {
                install_id: "install-fixture".into(),
                state: InstallState::Failed {
                    reason: "inert failure".into(),
                },
                extension_name: None,
                display_name: None,
                configured_keys: Vec::new(),
                skills: Vec::new(),
                enabled: false,
                operator_pinned_off: false,
                archive_sha256: Some("ef".repeat(32)),
                dependencies_unpinned: false,
                registry_notice: None,
            },
            false,
        );
        let (_, ticket) = approvals.plan(&key, scope);
        let token = Uuid::new_v4();
        assert!(approvals.offer(token, &ticket, &CancellationToken::new()));
        let _parked = PendingUserActions::global().park_offering_session_approval(
            &chat.id,
            UserActionRequest::ToolApproval(ToolApprovalRequest {
                tool_name: "install_extension".into(),
                arguments: JsonObject::new(),
                prompt: None,
                risk: None,
                preview: None,
                requires_user_proof: true,
            }),
            &token.to_string(),
        );
        assert_eq!(
            agent
                .approve_tool_for_session(
                    &chat.id,
                    &token.to_string(),
                    PrincipalType::Tool,
                    DecisionAuthority::for_test_proven()
                )
                .await,
            ConfirmationOutcome::Delivered
        );

        let live = CancellationToken::new();
        let reused = |session: Session,
                      incarnation: Option<i64>,
                      call: InstallRetryCall,
                      cancellation: Option<CancellationToken>| {
            let agent = agent.clone();
            async move {
                agent
                    .reuse_install_retry_approval(
                        &session,
                        incarnation,
                        &call,
                        "request-a",
                        cancellation.as_ref(),
                    )
                    .await
                    .is_some()
            }
        };
        // What the extension finds, asked from inside a dispatch that holds
        // `admission`, or from anywhere else when it holds none.
        let spend = |admission: Option<InstallRetryAdmission>| {
            let key = key.clone();
            async move {
                let take = async { InstallRetryAdmission::take(&key, &fixture_call()) };
                match admission {
                    Some(admission) => admission.scope(take).await,
                    None => take.await,
                }
            }
        };

        // This turn's grade for the install tool: as its annotations grade it,
        // or as a look-alike that admits to destroying something would be.
        let grade = |destructive: bool| {
            agent
                .tool_risks
                .refresh_from_tools(&[rmcp::model::Tool::new(
                    INSTALL_EXTENSION_TOOL,
                    "Install fixture",
                    JsonObject::new(),
                )
                .annotate(rmcp::model::ToolAnnotations {
                    title: None,
                    read_only_hint: Some(false),
                    destructive_hint: Some(destructive),
                    idempotent_hint: None,
                    open_world_hint: None,
                })]);
        };
        grade(false);

        // Not while the trusted extension manager is absent.
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );
        agent
            .add_extension(
                resolve_bundled_extension("extensionmanager")
                    .unwrap()
                    .into_config("Extension Manager".into()),
            )
            .await
            .unwrap();
        assert!(
            reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );
        // A skipped card admits that request's attempt, and only its own
        // dispatch can spend it: nothing is stored for another door.
        let admission = agent
            .reuse_install_retry_approval(
                &chat,
                Some(key.incarnation),
                &fixture_call(),
                "request-a",
                Some(&live),
            )
            .await
            .expect("the granted call is admitted");
        assert_eq!(admission.request_id(), "request-a");
        assert!(!spend(None).await);
        assert!(spend(Some(admission)).await);
        assert!(!spend(None).await);

        // Not while this turn grades the install otherwise, or not at all (a
        // turn that never offered the tool).
        grade(true);
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );
        agent.tool_risks.refresh_from_tools(&[]);
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );
        // The extension manager's own roster grades its install as declared.
        let roster = agent
            .extension_manager
            .get_prefixed_tools(None)
            .await
            .unwrap();
        assert!(roster
            .iter()
            .any(|tool| tool.name == INSTALL_EXTENSION_TOOL));
        agent.tool_risks.refresh_from_tools(&roster);
        assert_eq!(
            agent.tool_risks.risk_for(INSTALL_EXTENSION_TOOL),
            super::super::extension_manager_extension::INSTALL_EXTENSION_RISK
        );
        assert!(
            reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );

        // Not for the other operation, another incarnation, a stopped turn or
        // no turn at all.
        let other_operation = InstallRetryCall::of(&InstallExtensionParams {
            registry_id: "retry-fixture".into(),
            enable: false,
        });
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation),
                other_operation,
                Some(live.clone())
            )
            .await
        );
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation + 1),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );
        assert!(!reused(chat.clone(), None, fixture_call(), Some(live.clone())).await);
        let stopped = CancellationToken::new();
        stopped.cancel();
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(stopped)
            )
            .await
        );
        assert!(!reused(chat.clone(), Some(key.incarnation), fixture_call(), None).await);

        // Not in a chat that may not hold chat-scoped approvals.
        let mut subagent = chat.clone();
        subagent.session_type = SessionType::SubAgent;
        assert!(
            !reused(
                subagent,
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );
        let mut child = chat.clone();
        child.parent_session_id = Some("parent-fixture".into());
        assert!(
            !reused(
                child,
                Some(key.incarnation),
                fixture_call(),
                Some(live.clone())
            )
            .await
        );

        // None of the refusals above, nor the reuses before them, left
        // anything outside a dispatch to spend.
        assert!(!spend(None).await);

        // Stop revokes the grant, then stops the turn: an admission made
        // before it spends nothing.
        let stopping = CancellationToken::new();
        let admission = agent
            .reuse_install_retry_approval(
                &chat,
                Some(key.incarnation),
                &fixture_call(),
                "request-b",
                Some(&stopping),
            )
            .await
            .expect("the granted call is admitted");
        agent.revoke_session_approvals(&chat.id);
        stopping.cancel();
        assert!(!spend(Some(admission)).await);
        assert!(
            !reused(
                chat.clone(),
                Some(key.incarnation),
                fixture_call(),
                Some(live)
            )
            .await
        );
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

    /// The tool loop guards its install skip three ways (no ask for a person
    /// alone, no prompt of the card's own, no delegation), and none of the three
    /// can be isolated by a behavioural test, because the skip already implies
    /// each one. A person-only ask or a prompt of the card's own is a second
    /// ask beside the plain permission ask, so `InstallRetryCall::ordinary_prompt`
    /// names no call. A delegated ask needs a parent chat, which
    /// `may_hold_session_approvals`, the first check in
    /// `reuse_install_retry_approval`, refuses. This proves both implications
    /// over every combination of the asks a call can carry, so the guards in
    /// `tool_execution.rs` are defence in depth: removing one changes no
    /// outcome, and the census below is what keeps them in place.
    #[test]
    #[allow(clippy::string_slice)] // every index comes from `find`: a char boundary
    fn each_install_guard_in_the_tool_loop_is_implied_by_the_skip() {
        use super::super::install_retry_approval::{fixture_call, InstallRetryCall};
        use crate::tool_inspection::{
            approval_prompt_for_request, approval_requires_a_human,
            NON_DELEGABLE_APPROVAL_INSPECTORS,
        };

        let arguments = object!({"registry_id": "retry-fixture", "enable": true});
        let on = |request: &str, name: &str, action: InspectionAction| InspectionResult {
            tool_request_id: request.into(),
            ..inspection(name, action)
        };
        let mut asks = vec![
            on(
                "request-a",
                "permission",
                InspectionAction::RequireApproval(None),
            ),
            on(
                "request-a",
                "permission",
                InspectionAction::RequireApproval(Some("Always confirm".into())),
            ),
            on("request-a", "permission", InspectionAction::Allow),
            on("request-a", "loop_guard", InspectionAction::Warn),
            on("request-a", "permission", InspectionAction::Deny),
            on(
                "request-b",
                "managed",
                InspectionAction::RequireApproval(None),
            ),
        ];
        for name in NON_DELEGABLE_APPROVAL_INSPECTORS {
            asks.push(on(
                "request-a",
                name,
                InspectionAction::RequireApproval(None),
            ));
            asks.push(on(
                "request-a",
                name,
                InspectionAction::RequireApproval(Some(format!("{name} asks"))),
            ));
        }
        assert!(asks.len() < 20, "the subsets below are enumerated whole");

        let (mut guarded, mut skippable) = (0, 0);
        for subset in 0..1u32 << asks.len() {
            let results: Vec<InspectionResult> = asks
                .iter()
                .enumerate()
                .filter(|(bit, _)| subset & (1 << bit) != 0)
                .map(|(_, ask)| ask.clone())
                .collect();
            let call = InstallRetryCall::ordinary_prompt(
                INSTALL_EXTENSION_TOOL,
                &arguments,
                "request-a",
                &results,
            );
            if approval_requires_a_human("request-a", &results)
                || approval_prompt_for_request("request-a", &results).is_some()
            {
                guarded += 1;
                assert_eq!(call, None, "a guarded call reached the skip: {results:?}");
            } else if call.is_some() {
                skippable += 1;
                assert_eq!(call, Some(fixture_call()));
            }
        }
        // Neither side of the implication is empty.
        assert!(guarded > 0 && skippable > 0);

        // Delegation: only a chat with a parent delegates its asks, and no such
        // chat, nor a subagent's, may hold a chat-scoped approval.
        let person = Session {
            session_type: SessionType::User,
            ..Session::default()
        };
        assert!(may_hold_session_approvals(&person));
        let delegated = Session {
            parent_session_id: Some("parent".into()),
            ..person.clone()
        };
        assert!(!may_hold_session_approvals(&delegated));
        let subagent = Session {
            session_type: SessionType::SubAgent,
            ..person
        };
        assert!(!may_hold_session_approvals(&subagent));
        let relay = include_str!("approval_relay.rs");
        let begin = relay
            .find("pub async fn begin_delegated_approval(")
            .expect("the delegation walk");
        let body = &relay[begin..];
        let parentless = body
            .find("if session.parent_session_id.is_none() {\n        return Delegation::NotDelegated;")
            .expect("a chat with no parent never delegates");
        for outcome in [
            "Delegation::DecidedByAncestor(",
            "Delegation::AwaitingHuman {",
        ] {
            assert!(parentless < body.find(outcome).expect("a delegated outcome"));
        }
    }

    /// The census that keeps the install skip behind its guards, since no
    /// behavioural test can (see above). It reads `tool_execution.rs` up to its
    /// first test module and anchors on names, not layout: one call of
    /// `reuse_install_retry_approval`, reached only through
    /// `InstallRetryCall::ordinary_prompt` inside the arm that names all three
    /// guards, each bound once before it, and admitting this request alone;
    /// one dispatch under the session-approval scope after it; and the
    /// admission carried on that dispatch's own result the moment it returns.
    /// A new call site, a dropped guard, a dispatch outside the scope or an
    /// admission that outlives its dispatch fails here; reformatting does not.
    /// The tool-loop tests in `extension_manager_extension` exercise the skip,
    /// and the extension honours a grant only inside the dispatch the skip
    /// admitted.
    #[test]
    #[allow(clippy::string_slice)] // every index comes from `find`: a char boundary
    fn the_tool_loop_skips_an_install_card_only_through_its_guards() {
        // Whitespace never decides a match, so rustfmt cannot break the census.
        fn flat(text: &str) -> String {
            text.chars()
                .filter(|character| !character.is_whitespace())
                .collect()
        }
        let file = include_str!("tool_execution.rs");
        let source = &file[..file.find("\n#[cfg(test)]").expect("a test module")];
        let once = |marker: &str| {
            assert_eq!(
                source.matches(marker).count(),
                1,
                "tool_execution.rs must hold this exactly once outside its tests: {marker}"
            );
            source.find(marker).unwrap()
        };
        let opens = |at: usize, prefix: &str| flat(&source[at..]).starts_with(&flat(prefix));

        // Each guard is bound once, from this request, before the skip.
        let requires_a_human = once("let requires_a_human =");
        let security_message = once("let security_message =");
        let delegation = once("let delegation =");
        let decision = once("let install_admission = match session_approval {");
        let ordinary = once("InstallRetryCall::ordinary_prompt(");
        let reuse = once(".reuse_install_retry_approval(");
        let reused = once("let session_approval = match install_admission {");
        assert!(opens(
            requires_a_human,
            "let requires_a_human = crate::tool_inspection::approval_requires_a_human(&request.id, inspection_results"
        ));
        assert!(opens(
            security_message,
            "let security_message = crate::tool_inspection::approval_prompt_for_request(&request.id, inspection_results"
        ));
        assert!(opens(
            delegation,
            "let delegation = crate::agents::approval_relay::begin_delegated_approval_for_prompt(self, request, session, inspection_results, &card_id, Some(confirmation_token)"
        ));
        assert!(
            requires_a_human < decision && security_message < decision && delegation < decision
        );
        // The skill search's decision and the install's skip, and no other
        // binding.
        assert_eq!(source.matches("let session_approval =").count(), 2);

        // The install skip is one arm that requires all three guards, and it
        // is the only way to the install's reuse, which admits this request.
        // Only an admission skips the card.
        assert!(decision < ordinary && ordinary < reuse && reuse < reused);
        assert!(opens(
            decision,
            "let install_admission = match session_approval {
                SessionApproval::Ineligible
                    if !requires_a_human
                        && security_message.is_none()
                        && matches!(delegation, crate::agents::approval_relay::Delegation::NotDelegated) =>
                {
                    match InstallRetryCall::ordinary_prompt(&tool_call.name, &arguments, &request.id, inspection_results) {
                        Some(call) => self.reuse_install_retry_approval(session, session_incarnation, &call, &request.id,"
        ));
        assert!(opens(
            reused,
            "let session_approval = match install_admission {
                Some(_) => SessionApproval::Reused,
                None => session_approval,
            };"
        ));

        // A call the skip covered is dispatched only inside the scope that
        // resolves it to the trusted bundled extension alone.
        let dispatch = once("let dispatch =");
        assert!(opens(
            dispatch,
            "let dispatch = self.dispatch_model_tool_call(
                tool_call.clone(), request.id.clone(), cancellation_token.clone(), session, true
            );"
        ));
        assert_eq!(
            source.matches("SESSION_APPROVAL_DISPATCH").count(),
            2,
            "its import and its one scope"
        );
        assert!(source.find("SESSION_APPROVAL_DISPATCH").unwrap() < requires_a_human);
        let scoped = dispatch
            + source[dispatch..]
                .find("SESSION_APPROVAL_DISPATCH")
                .expect("the scope after the dispatch");
        assert!(reused < dispatch);
        assert!(flat(&source[dispatch..scoped]).contains(&flat(
            "if matches!(session_approval, SessionApproval::Ineligible) { dispatch.await } else {"
        )));
        assert!(opens(
            scoped,
            "SESSION_APPROVAL_DISPATCH.scope(SessionApprovedTool::of(&tool_call.name), dispatch)"
        ));

        // The admission rides that one dispatch's own result, put there the
        // moment the dispatch returns, and is never stored: a refused dispatch
        // drops it, and its result ends it.
        let carried = once("let tool_result = match install_admission {");
        assert_eq!(
            flat(&source[scoped..carried]),
            flat("SESSION_APPROVAL_DISPATCH.scope(SessionApprovedTool::of(&tool_call.name), dispatch).await };")
        );
        assert!(opens(
            carried,
            "let tool_result = match install_admission {
                Some(admission) => admission.carry(tool_result),
                None => tool_result,
            };"
        ));
        assert_eq!(
            source.matches("install_admission").count(),
            3,
            "made, read for the skip, carried"
        );
    }
}

#[cfg(test)]
#[path = "approval_retirement_tests.rs"]
mod approval_retirement_tests;
