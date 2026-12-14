//! A stopped reply may drop the stream at the card's yield. Nothing promises
//! that the confirmation wait or the statements after it will ever be polled.

use super::*;
use crate::agents::approval_relay::{self as relay, AskId, AskKey, ResolveOutcome};
use crate::agents::extension_manager::resolve_bundled_extension;
use crate::agents::{AgentConfig, AgentEvent};
use crate::config::{BioRouterMode, PermissionManager};
use crate::conversation::message::{
    ActionRequired, ActionRequiredData, Message, MessageContent, ToolRequest,
};
use crate::hooks::{HooksConfig, HooksManager};
use crate::pending_user_action::{CardEnded, CardEnding, DecisionAuthority, PendingUserActions};
use crate::session::SessionManager;
use crate::session_events::{subscribe, SessionBusEvent};
use futures::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

async fn fixture(dir: &std::path::Path, kind: SessionType) -> (Agent, Session) {
    let sessions = Arc::new(SessionManager::new(dir.join("sessions")));
    let mut agent = Agent::with_config(
        AgentConfig::new(
            Arc::clone(&sessions),
            Arc::new(PermissionManager::new(dir.join("permissions"))),
            None,
            BioRouterMode::Approve,
        )
        .with_project_hooks(false),
    );
    agent.hooks_manager = Arc::new(HooksManager::with_config(
        HooksConfig::default(),
        false,
        Arc::clone(&agent.provider),
    ));
    agent
        .extension_manager
        .set_working_dir(dir.to_owned())
        .await;
    let session = sessions
        .create_session(dir.to_owned(), "Approval fixture".into(), kind)
        .await
        .unwrap();
    (agent, session)
}

fn request(tool: &'static str) -> ToolRequest {
    ToolRequest {
        id: Uuid::new_v4().to_string(),
        tool_call: Ok(rmcp::model::CallToolRequestParams {
            name: tool.into(),
            arguments: Some(rmcp::object!({"query": "retirement fixture"})),
            task: None,
            meta: None,
        }),
        metadata: None,
        tool_meta: None,
    }
}

enum Card {
    SessionOffer { id: String, token: String },
    Delegated(AskId),
}

enum Exit {
    Drop,
    Stop,
    ParentDenies,
}

async fn drop_at_card(agent: &Agent, chat: &Session, call: &ToolRequest) -> Card {
    exercise_card(agent, chat, call, Exit::Drop).await
}

async fn exercise_card(agent: &Agent, chat: &Session, call: &ToolRequest, exit: Exit) -> Card {
    let registry = PendingUserActions::global();
    let mut endings = registry.subscribe_card_endings();
    let cancel = CancellationToken::new();
    let mut observer = chat.parent_session_id.as_deref().map(subscribe);
    let incarnation = agent
        .config
        .session_manager
        .session_incarnation(&chat.id)
        .await
        .unwrap();
    let inspections = [InspectionResult {
        tool_request_id: call.id.clone(),
        inspector_name: "permission".into(),
        action: InspectionAction::RequireApproval(None),
        reason: String::new(),
        confidence: 1.0,
        finding_id: None,
    }];
    let queued = Arc::new(Mutex::new(Vec::new()));
    let responses = HashMap::from([(call.id.clone(), Arc::new(Mutex::new(Message::user())))]);
    let mut stream = agent.handle_approval_tool_requests(
        std::slice::from_ref(call),
        Arc::clone(&queued),
        &responses,
        Some(cancel.clone()),
        chat,
        incarnation,
        &inspections,
    );
    let card = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the approval must reach a person")
        .expect("the request must not skip approval")
        .unwrap();
    assert!(card.is_user_visible() && !card.is_agent_visible());
    let [MessageContent::ActionRequired(ActionRequired {
        data:
            ActionRequiredData::ToolConfirmation {
                id,
                session_approval_token,
                ..
            },
    })] = card.content.as_slice()
    else {
        panic!("expected one tool confirmation");
    };
    assert!(agent.has_pending_confirmation(id));
    let posted = if let Some(parent) = observer.as_mut() {
        let SessionBusEvent::Agent(AgentEvent::Message(copy)) = parent.try_recv().unwrap() else {
            panic!("expected the parent to see the same approval");
        };
        assert_eq!(copy.content, card.content);
        assert!(session_approval_token.is_none());
        let ask = relay::lookup(id, chat.parent_session_id.as_deref().unwrap()).unwrap();
        assert_eq!(relay::lookup(id, &chat.id).as_ref(), Some(&ask));
        Card::Delegated(ask)
    } else {
        let token = Uuid::parse_str(session_approval_token.as_ref().unwrap()).unwrap();
        assert!(agent
            .session_confirmations
            .lock()
            .unwrap()
            .pending
            .contains_key(&token));
        assert_ne!(id, &token.to_string());
        Card::SessionOffer {
            id: id.clone(),
            token: token.to_string(),
        }
    };

    assert_ne!(id, &call.id);
    assert!(!registry.has_ended(id));
    let ending = match exit {
        // No cancellation signal, drain, further poll or manual cleanup.
        Exit::Drop => {
            assert!(!cancel.is_cancelled());
            CardEnding::Withdrawn
        }
        Exit::Stop => {
            cancel.cancel();
            CardEnding::Withdrawn
        }
        Exit::ParentDenies => {
            let parent = chat.parent_session_id.as_deref().unwrap();
            let route = relay::lookup_route(id, parent).unwrap();
            let ResolveOutcome::Resolved { decision, .. } =
                route.resolve(Permission::DenyOnce, parent)
            else {
                panic!("a current parent decision must be routed");
            };
            assert_eq!(
                route
                    .deliver(
                        agent,
                        PermissionConfirmation {
                            principal_type: PrincipalType::Tool,
                            permission: decision
                        },
                        DecisionAuthority::for_test_proven(),
                    )
                    .await,
                ConfirmationOutcome::Delivered,
            );
            CardEnding::Answered
        }
    };
    if !matches!(exit, Exit::Drop) {
        assert!(tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the waiter must retire before the next tool")
            .is_none());
    }
    drop(stream);
    assert!(registry.has_ended(id));
    let observed: Vec<_> = std::iter::from_fn(|| endings.try_recv().ok())
        .filter(|end| &end.id == id || end.id == call.id)
        .collect();
    let expected: Vec<_> = std::iter::once(&chat.id)
        .chain(&chat.parent_session_id)
        .map(|session_id| CardEnded {
            session_id: session_id.clone(),
            id: id.clone(),
            ending,
        })
        .collect();
    assert_eq!(observed, expected, "one end per visible copy, by card ID");
    assert!(queued.try_lock().unwrap().is_empty());
    posted
}

#[tokio::test]
#[serial_test::serial]
async fn dropped_card_retires_sender_and_session_offer_before_a_late_allow() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, chat) = fixture(dir.path(), SessionType::User).await;
    // Only the trusted read-only search is eligible for the session offer.
    // List its actual annotations but never poll a tool execution future.
    agent
        .add_extension(
            resolve_bundled_extension("skills")
                .unwrap()
                .into_config("Skills".into()),
        )
        .await
        .unwrap();
    let roster = agent
        .extension_manager
        .get_prefixed_tools(None)
        .await
        .unwrap();
    agent.tool_risks.refresh_from_tools(&roster);

    let first = request(SKILL_SEARCH_TOOL);
    let Card::SessionOffer { id, token } = drop_at_card(&agent, &chat, &first).await else {
        panic!("expected a session offer");
    };
    let sender_live = agent.has_pending_confirmation(&id);
    let offer_live = !agent
        .session_confirmations
        .lock()
        .unwrap()
        .pending
        .is_empty();
    let late = agent
        .approve_tool_for_session(
            &chat.id,
            &token,
            PrincipalType::Tool,
            DecisionAuthority::for_test_proven(),
        )
        .await;

    assert_eq!(late, ConfirmationOutcome::Unknown);
    assert!(agent
        .session_confirmations
        .lock()
        .unwrap()
        .grants
        .is_empty());
    assert_eq!(
        agent
            .config
            .permission_manager
            .get_user_permission(SKILL_SEARCH_TOOL),
        None
    );
    assert_eq!(
        (sender_live, offer_live),
        (false, false),
        "drop must retire both entries before a late click can consume them"
    );

    let retry = request(SKILL_SEARCH_TOOL);
    let Card::SessionOffer {
        id: next,
        token: fresh,
    } = drop_at_card(&agent, &chat, &retry).await
    else {
        panic!("expected a fresh session offer");
    };
    assert_ne!(fresh, token);
    assert_ne!(next, id);
    assert!(!agent.has_pending_confirmation(&next));
    assert!(agent
        .session_confirmations
        .lock()
        .unwrap()
        .pending
        .is_empty());
}

#[tokio::test]
#[serial_test::serial]
async fn dropped_delegated_card_retires_both_surfaces_without_a_tree_grant() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, mut chat) = fixture(dir.path(), SessionType::SubAgent).await;
    // An absent ancestor cannot decide. The subscribed parent receives the
    // second card, and there is no extension registered for this probe.
    let parent = format!("absent-ancestor-{}", Uuid::new_v4());
    chat.parent_session_id = Some(parent.clone());
    const PROBE: &str = "retirementprobe__never_run";
    let first = request(PROBE);
    let key = AskKey::for_request(&first).unwrap();
    let working_dir = chat.working_dir.to_string_lossy();
    let Card::Delegated(ask) = drop_at_card(&agent, &chat, &first).await else {
        panic!("expected a delegated approval");
    };
    let sender_live = agent.has_pending_confirmation(&ask.request_id);
    let child_live = relay::lookup(&ask.request_id, &chat.id).is_some();
    let parent_live = relay::lookup(&ask.request_id, &parent).is_some();

    // The route can hold an AskId across an await for the origin agent.
    // Even that already-routed click must find nothing after stream drop.
    let late = relay::resolve(&ask, Permission::AllowOnce, &parent);
    if let ResolveOutcome::Resolved { decision, .. } = &late {
        let delivered = agent
            .handle_confirmation_for_session(
                &chat.id,
                ask.request_id.clone(),
                PermissionConfirmation {
                    principal_type: PrincipalType::Tool,
                    permission: decision.clone(),
                },
                DecisionAuthority::for_test_proven(),
            )
            .await;
        assert_eq!(delivered, ConfirmationOutcome::Unknown);
    }
    assert_eq!(
        relay::remembered(&parent, &working_dir, &key),
        None,
        "a stale parent click must not authorize the next identical call"
    );
    assert_eq!(late, ResolveOutcome::Unknown);
    assert_eq!(
        (sender_live, child_live, parent_live),
        (false, false, false)
    );
    assert_eq!(
        agent.config.permission_manager.get_user_permission(PROBE),
        None
    );

    let retry = request(PROBE);
    assert_eq!(AskKey::for_request(&retry), Some(key));
    let Card::Delegated(next) = drop_at_card(&agent, &chat, &retry).await else {
        panic!("expected a fresh delegated approval");
    };
    assert_ne!(next.request_id, ask.request_id);
    assert!(!agent.has_pending_confirmation(&next.request_id));
    assert!(relay::lookup(&next.request_id, &chat.id).is_none());
    assert!(relay::lookup(&next.request_id, &parent).is_none());
}

#[tokio::test]
#[serial_test::serial]
async fn a_stop_and_a_later_parent_answer_end_only_their_own_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, mut chat) = fixture(dir.path(), SessionType::SubAgent).await;
    chat.parent_session_id = Some(format!("observer-{}", Uuid::new_v4()));
    let call = request("retirementprobe__never_run");
    let Card::Delegated(first) = exercise_card(&agent, &chat, &call, Exit::Stop).await else {
        panic!("expected a delegated approval");
    };
    let Card::Delegated(next) = exercise_card(&agent, &chat, &call, Exit::ParentDenies).await
    else {
        panic!("a stopped request cannot authorize its retry");
    };
    assert_ne!(first.request_id, next.request_id);
}
