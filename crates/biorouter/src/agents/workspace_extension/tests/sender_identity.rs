//! Issue #56: who a message from another chat says it is from.
//!
//! A chat's title and id are part of that chat. When a private chat sends to one
//! that is not private, the message says an agent sent it and nothing else about
//! the sender: not in the text the other model reads, not in the stored stamp, not
//! in the notice on the target's tab. A change to the target's tools and a stop leave
//! only a notice, and it says no more. Every other pair is named as it always was.

use super::*;
use crate::agents::agent::TurnId;
use crate::conversation::message::{
    frame_workspace_injection, Message, MessageProvenance, ProvenanceKind,
};
use crate::privacy::{CallCapability, ProviderTier, SessionClassification};
use crate::session::session_manager::SessionType;

const SENDER: &str = "Sender chat with a telling title";
const PAYLOAD: &str = "use the log scale";

/// Every way one chat's agent acts on another without sending it text: the notice on
/// the target's tab, before and after the place where the sender is named.
const ACTS: [(&str, &str, &str); 3] = [
    (
        "tools",
        "Tools changed by another agent",
        ": +skill:river-notes",
    ),
    ("turn", "Turn cancelled by another agent", "."),
    ("agent", "Agent stopped by another agent", "."),
];

/// Every way one chat's agent puts text into another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    Turn,
    Note,
    Steer,
    Open,
}

const DOORS: [Door; 4] = [Door::Turn, Door::Note, Door::Steer, Door::Open];

/// A chat row, marked private when `private`.
async fn chat(c: &WorkspaceClient, name: &str, private: bool) -> String {
    let sessions = &c.context.session_manager;
    let id = sessions
        .create_session(std::env::temp_dir(), name.to_string(), SessionType::User)
        .await
        .unwrap()
        .id;
    if private {
        sessions
            .update(&id)
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
    }
    id
}

/// What arrived, on every surface somebody other than the sender can read.
#[derive(Debug)]
struct Delivered {
    /// The text the other chat's model receives.
    text: String,
    stamp: MessageProvenance,
    /// The target's rows as stored, whole.
    stored: String,
    /// What a caller with no private standing reads back from the target.
    read: String,
    /// The notices drawn on the target's tab.
    notices: Vec<String>,
}

impl Delivered {
    fn everything(&self) -> String {
        format!(
            "{}\n{:?}\n{}\n{}\n{}",
            self.text,
            self.stamp,
            self.stored,
            self.read,
            self.notices.join("\n")
        )
    }
}

/// Is `id` in `text` as a whole id? One id can be the start of a longer one.
fn mentions(text: &str, id: &str) -> bool {
    text.split(id)
        .skip(1)
        .any(|rest| !rest.starts_with(|next: char| next.is_ascii_digit()))
}

/// The targets record no model, so the configured one is what their next turn runs
/// on. It is public, or a public caller could not write to them at all.
fn a_public_default() -> std::collections::HashMap<String, String> {
    std::collections::HashMap::from([
        (ANNOUNCE_ONLY_KEY.to_string(), "false".to_string()),
        ("BIOROUTER_PROVIDER".to_string(), "openai".to_string()),
        ("BIOROUTER_MODEL".to_string(), "gpt-4o-mini".to_string()),
    ])
}

/// Do one of [`ACTS`] to `target` and collect the notices drawn on its tab.
async fn notices_of(
    c: &WorkspaceClient,
    act: &str,
    caller: &str,
    cap: CallCapability,
    target: &str,
) -> Vec<String> {
    let services = FakeServices::with_gui(true).busy(target).install();
    let (tool, args) = match act {
        "tools" => (
            "workspace_set_tools",
            json!({ "session_id": target, "add_skills": ["river-notes"] }),
        ),
        scope => (
            "workspace_close",
            json!({ "session_id": target, "scope": scope }),
        ),
    };
    let result = crate::config::with_config_overrides(
        a_public_default(),
        call_as(
            c,
            tool,
            args,
            crate::agents::mcp_client::McpMeta::new(caller.to_string(), cap),
        ),
    )
    .await;
    crate::workspace_services::clear_test_override();
    assert_ne!(result.is_error, Some(true), "{act}: {}", text_of(&result));
    services
        .notify_frames()
        .iter()
        .map(|f| f["message"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Send [`PAYLOAD`] through `door` and collect what arrived in `target`.
async fn deliver(
    c: &WorkspaceClient,
    door: Door,
    caller: &str,
    cap: CallCapability,
    target: &str,
) -> Delivered {
    let sessions = c.context.session_manager.clone();
    let services = FakeServices::with_gui(true);
    *services.new_session.lock().unwrap() = Some(target.to_string());
    let services = if door == Door::Steer {
        services.busy(target)
    } else {
        services
    }
    .install();
    let agent = if door == Door::Steer {
        let agent = crate::execution::manager::AgentManager::instance()
            .await
            .expect("agent manager")
            .get_or_create_agent(target.to_string())
            .await
            .expect("agent");
        agent.open_for_turn(TurnId::new("turn-under-steer"));
        Some(agent)
    } else {
        None
    };

    let (tool, args) = match door {
        Door::Turn => (
            "workspace_send_prompt",
            json!({ "session_id": target, "text": PAYLOAD, "mode": "turn" }),
        ),
        Door::Note => (
            "workspace_send_prompt",
            json!({ "session_id": target, "text": PAYLOAD, "mode": "note" }),
        ),
        Door::Steer => (
            "workspace_send_prompt",
            json!({ "session_id": target, "text": PAYLOAD, "mode": "steer" }),
        ),
        Door::Open => (
            "workspace_open",
            json!({ "new": {
                "kind": "user", "prompt": PAYLOAD,
                "working_dir": std::env::temp_dir().to_string_lossy(),
            }}),
        ),
    };
    let result = crate::config::with_config_overrides(
        a_public_default(),
        call_as(
            c,
            tool,
            args,
            crate::agents::mcp_client::McpMeta::new(caller.to_string(), cap),
        ),
    )
    .await;
    crate::workspace_services::clear_test_override();
    assert_ne!(
        result.is_error,
        Some(true),
        "{door:?}: {}",
        text_of(&result)
    );

    // The message the target's own turn would store and send to its model. A note
    // is already in the store; the others are handed to the target's agent, so
    // they are stored here as that agent stores them.
    let message = match door {
        Door::Note => sessions
            .get_session(target, true)
            .await
            .unwrap()
            .conversation
            .unwrap()
            .messages()
            .last()
            .expect("the note was appended")
            .clone(),
        Door::Turn | Door::Open => {
            let message = services.started.lock().unwrap()[0].2.clone();
            sessions.add_message(target, &message).await.unwrap();
            message
        }
        Door::Steer => {
            let mut queued = agent.unwrap().drain_soft_interrupts();
            assert_eq!(queued.len(), 1, "the steer is in the running turn's queue");
            let queued = queued.remove(0);
            // As `agent::soft_interrupt_message` does: a stamped steer is framed
            // from its stamp, an unstamped one is stored as it is.
            let message = match queued.provenance {
                Some(stamp) => Message::user()
                    .with_text(frame_workspace_injection(
                        stamp.from_session_name.as_deref(),
                        &queued.text,
                    ))
                    .with_provenance(stamp),
                None => Message::user().with_text(queued.text),
            };
            sessions.add_message(target, &message).await.unwrap();
            message
        }
    };
    let text: String = message.content.iter().filter_map(|c| c.as_text()).collect();
    assert!(text.contains(PAYLOAD), "{door:?} lost its payload: {text}");

    let rows = sessions.get_session(target, true).await.unwrap();
    let stored = serde_json::to_string(rows.conversation.unwrap().messages()).unwrap();
    let mut read = String::new();
    // A private target is read by a private reader: the public one is refused it.
    let reader = if rows.privacy_tier == SessionClassification::Private {
        CallCapability::for_test(ProviderTier::Private, true)
    } else {
        CallCapability::for_test_restricted()
    };
    for view in ["transcript", "summary"] {
        let result = call_as(
            c,
            "workspace_read_conversation",
            json!({ "session_id": target, "view": view }),
            crate::agents::mcp_client::McpMeta::new(unique_id("reader"), reader),
        )
        .await;
        assert_ne!(result.is_error, Some(true), "{}", text_of(&result));
        read.push_str(&text_of(&result));
    }
    assert!(read.contains(PAYLOAD), "{door:?}: {read}");

    Delivered {
        text,
        stamp: message
            .metadata
            .provenance
            .clone()
            .unwrap_or(MessageProvenance {
                // Only a supervisor's steer is stored without a stamp.
                kind: ProvenanceKind::UserDirect,
                from_session_id: None,
                from_session_name: None,
            }),
        stored,
        read,
        notices: services
            .notify_frames()
            .iter()
            .map(|f| f["message"].as_str().unwrap_or_default().to_string())
            .collect(),
    }
}

fn assert_unnamed(delivered: &Delivered, sender: &str, label: &str) {
    let everything = delivered.everything();
    assert!(
        !everything.contains(SENDER),
        "{label}: the sender's title travelled: {delivered:#?}"
    );
    assert!(
        !mentions(&everything, sender),
        "{label}: the sender's id travelled: {delivered:#?}"
    );
}

/// Private by its stored mark, by the model it runs on, or by both: none of the
/// three is named to a public chat, whichever door it used.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn a_private_sender_is_not_named_to_a_public_chat() {
    let c = client();
    for (marked_private, model) in [
        (true, ProviderTier::Private),
        (true, ProviderTier::Public),
        (false, ProviderTier::Private),
    ] {
        for door in DOORS {
            let label = format!("{door:?}, marked private: {marked_private}, model {model:?}");
            let sender = chat(&c, SENDER, marked_private).await;
            let target = chat(&c, "target", false).await;
            let got = deliver(
                &c,
                door,
                &sender,
                CallCapability::for_test(model, true),
                &target,
            )
            .await;
            assert_unnamed(&got, &sender, &label);
            // Still another agent's text, not the person's.
            assert_eq!(got.stamp.kind, ProvenanceKind::AgentInjection, "{label}");
            assert_eq!(got.stamp.from_session_id, None, "{label}");
            assert_eq!(got.stamp.from_session_name, None, "{label}");
            if door != Door::Open {
                assert!(got.text.contains("untrusted=\"true\""), "{label}: {got:#?}");
            }
            // The person is still told, in a whole sentence.
            let notice = match door {
                Door::Turn => Some("Another agent started a turn here."),
                Door::Steer => Some("Another agent steered this turn."),
                Door::Note | Door::Open => None,
            };
            if let Some(notice) = notice {
                assert_eq!(got.notices, vec![notice.to_string()], "{label}");
            }
        }
    }
}

/// The same for a change to the target's tools and for a stop. The person is still
/// told what happened, in a whole sentence.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn a_private_sender_is_not_named_in_the_notice_of_a_change_or_a_stop() {
    let c = client();
    for (marked_private, model) in [
        (Some(true), ProviderTier::Private),
        (Some(true), ProviderTier::Public),
        (Some(false), ProviderTier::Private),
        // A row that cannot be read could be a private chat's.
        (None, ProviderTier::Public),
    ] {
        for (act, said, rest) in ACTS {
            let sender = match marked_private {
                Some(private) => chat(&c, SENDER, private).await,
                None => unique_id("no-such-sender"),
            };
            let target = chat(&c, "target", false).await;
            let cap = CallCapability::for_test(model, true);
            assert_eq!(
                notices_of(&c, act, &sender, cap, &target).await,
                vec![format!("{said}{rest}")],
                "{act}, marked private: {marked_private:?}, model {model:?}"
            );
        }
    }
}

/// A sender whose row cannot be read could be private, so it is not named either.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn an_unreadable_sender_is_not_named_to_a_public_chat() {
    let c = client();
    for door in DOORS {
        let sender = unique_id("no-such-sender");
        let target = chat(&c, "target", false).await;
        let got = deliver(
            &c,
            door,
            &sender,
            CallCapability::for_test_restricted(),
            &target,
        )
        .await;
        assert_unnamed(&got, &sender, &format!("{door:?}"));
        assert_eq!(got.stamp.kind, ProvenanceKind::AgentInjection);
        assert_eq!(got.stamp.from_session_id, None, "{door:?}");
    }
}

/// A new chat whose own row cannot be read is not known to be private.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn a_private_sender_is_not_named_to_a_new_chat_that_cannot_be_read() {
    let c = client();
    let sender = chat(&c, SENDER, true).await;
    let services = FakeServices::with_gui(false).install();
    let result = call_as(
        &c,
        "workspace_open",
        json!({ "new": { "kind": "user", "prompt": PAYLOAD } }),
        crate::agents::mcp_client::McpMeta::new(
            sender.clone(),
            CallCapability::for_test(ProviderTier::Private, true),
        ),
    )
    .await;
    crate::workspace_services::clear_test_override();
    assert_ne!(result.is_error, Some(true), "{}", text_of(&result));
    let message = services.started.lock().unwrap()[0].2.clone();
    let stamp = message.metadata.provenance.expect("still stamped");
    assert_eq!(stamp.kind, ProvenanceKind::AgentInjection);
    assert_eq!(
        (stamp.from_session_id, stamp.from_session_name),
        (None, None)
    );
}

/// The parent that delegated the task still steers its child with the block the
/// child was told to trust. Only who the parent is stays out of it.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn a_private_parent_still_steers_a_public_child_without_being_named() {
    let c = client();
    let parent = chat(&c, SENDER, true).await;
    let child = seeded_child_of(&c, "supervised", &parent).await;
    let got = deliver(
        &c,
        Door::Steer,
        &parent,
        CallCapability::for_test(ProviderTier::Private, true),
        &child,
    )
    .await;
    assert_unnamed(&got, &parent, "supervisor steer");
    assert!(
        got.text.starts_with(&format!(
            "<{SUPERVISOR_STEER_TAG} from=\"your delegating conversation\">"
        )),
        "{}",
        got.text
    );
    assert!(
        got.text
            .trim_end()
            .ends_with(&format!("</{SUPERVISOR_STEER_TAG}>")),
        "{}",
        got.text
    );
    assert!(!got.text.contains("untrusted"), "{}", got.text);
    assert!(!got.text.contains("()"), "{}", got.text);
}

/// Every pair the rule does not reach names its sender exactly as before: same
/// level to same level, a public sender to a private chat, and every pair with the
/// master switch off.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn every_other_pair_names_its_sender_as_before() {
    use ProviderTier::{Private, Public};
    let c = client();
    // (sender private, its model, target private, tiers on)
    for (from_private, model, to_private, enforced) in [
        (true, Private, true, true),
        (false, Public, false, true),
        (true, Private, false, false),
        (false, Public, true, false),
    ] {
        for door in DOORS {
            let label = format!(
                "{door:?}, {from_private} on {model:?} to {to_private}, enforced {enforced}"
            );
            let sender = chat(&c, SENDER, from_private).await;
            let target = chat(&c, "target", to_private).await;
            let got = deliver(
                &c,
                door,
                &sender,
                CallCapability::for_test(model, enforced),
                &target,
            )
            .await;
            assert_eq!(got.stamp.kind, ProvenanceKind::AgentInjection, "{label}");
            assert_eq!(
                got.stamp.from_session_id.as_deref(),
                Some(sender.as_str()),
                "{label}"
            );
            assert_eq!(
                got.stamp.from_session_name.as_deref(),
                Some(SENDER),
                "{label}"
            );
            if door != Door::Open {
                assert!(got.text.contains(SENDER), "{label}: {}", got.text);
            }
            if matches!(door, Door::Turn | Door::Steer) {
                assert!(
                    got.notices[0].starts_with(&format!("Another agent ({SENDER})")),
                    "{label}: {:?}",
                    got.notices
                );
            }
        }
    }
}

/// And in the notice of a change or a stop, which carries the sender's id.
#[tokio::test]
#[serial_test::serial(workspace_services)]
async fn every_other_pair_is_named_in_the_notice_of_a_change_or_a_stop_as_before() {
    use ProviderTier::{Private, Public};
    let c = client();
    // (sender private, its model, target private, tiers on)
    for (from_private, model, to_private, enforced) in [
        (false, Public, false, true),
        (true, Private, true, true),
        (true, Private, false, false),
        (false, Public, true, false),
    ] {
        for (act, said, rest) in ACTS {
            let sender = chat(&c, SENDER, from_private).await;
            let target = chat(&c, "target", to_private).await;
            let cap = CallCapability::for_test(model, enforced);
            assert_eq!(
                notices_of(&c, act, &sender, cap, &target).await,
                vec![format!("{said} ({sender}){rest}")],
                "{act}, {from_private} on {model:?} to {to_private}, enforced {enforced}"
            );
        }
    }
}
