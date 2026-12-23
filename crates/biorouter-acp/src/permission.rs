//! An approval card over ACP: what it shows, which answers it offers, and what the chat says when
//! an answer cannot be used.

use crate::progress::{CardEnd, Rows};
use crate::server::format_tool_name;
use biorouter::agents::{Agent, ConfirmationOutcome};
use biorouter::guardrails::secret_output::redact_text;
use biorouter::pending_user_action::{DecisionAuthority, PendingUserActions};
use biorouter::permission::permission_confirmation::PrincipalType;
use biorouter::permission::{Permission, PermissionConfirmation};
use sacp::schema::{
    PermissionOption, PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    SessionId, ToolCallId, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use sacp::{AgentToClient, JrConnectionCx};
use serde_json::{Map, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

const MAX_REASON_CHARS: usize = 160;

pub(crate) struct Card {
    pub(crate) id: String,
    pub(crate) tool: String,
    pub(crate) arguments: Map<String, Value>,
    /// Why Biorouter asks, when a check raised the card. A card without one is the person's own
    /// permission setting asking.
    pub(crate) prompt: Option<String>,
}

/// The reason on one line, for the title of the card. The lines around it name the rule and
/// repeat what the buttons do.
fn reason(prompt: &str) -> Option<String> {
    let line = prompt
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .find(|line| {
            !["🔒", "Rule:", "Finding ID:", "Approve it to continue"]
                .iter()
                .any(|start| line.starts_with(start))
        })
        .or_else(|| prompt.lines().map(str::trim).find(|line| !line.is_empty()))?;
    let line = line.trim_start_matches("🔒").trim();
    let line = line.strip_prefix("Reason:").unwrap_or(line).trim();
    let line = redact_text(line).map_or_else(|| line.to_owned(), |(shown, _)| shown);
    if line.chars().count() <= MAX_REASON_CHARS {
        return (!line.is_empty()).then_some(line);
    }
    let cut: String = line.chars().take(MAX_REASON_CHARS).collect();
    let end = cut.rfind(' ').unwrap_or(cut.len());
    Some(format!("{}…", cut.split_at(end).0.trim_end()))
}

/// The input as a client can draw it line by line. A client that finds a list or an object among
/// the values prints all of it as one line of JSON, which hides the line breaks of a script.
/// Credentials are withheld; the request itself still carries the exact input.
fn readable(arguments: &Map<String, Value>) -> Value {
    Value::Object(
        arguments
            .iter()
            .map(|(name, value)| {
                let shown = match value {
                    Value::Number(_) | Value::Bool(_) => value.clone(),
                    Value::String(text) => withheld(text.clone()),
                    other => withheld(
                        serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
                    ),
                };
                (name.clone(), shown)
            })
            .collect(),
    )
}

fn withheld(text: String) -> Value {
    Value::from(redact_text(&text).map_or(text, |(shown, _)| shown))
}

/// The answers a card takes. A card raised by a check asks about this one call, so it takes no
/// lasting answer, as in the desktop app.
fn choices(tool: &str, checked: bool) -> Vec<PermissionOption> {
    let once = [
        (PermissionOptionKind::AllowOnce, "Allow once".to_owned()),
        (PermissionOptionKind::RejectOnce, "Decline".to_owned()),
    ];
    let lasting = [
        (
            PermissionOptionKind::AllowAlways,
            format!("Always allow {tool} (all chats)"),
        ),
        (
            PermissionOptionKind::RejectAlways,
            format!("Never allow {tool} (all chats)"),
        ),
    ];
    once.into_iter()
        .chain(lasting.into_iter().filter(|_| !checked))
        .map(|(kind, name)| PermissionOption::new(id(kind), name, kind))
        .collect()
}

/// The id of a choice is the name of its kind, which clients already know.
fn id(kind: PermissionOptionKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .expect("a permission kind is a string")
}

/// The decision in a client's answer. `None` when the answer is not one the card offered.
fn decision(
    outcome: &RequestPermissionOutcome,
    offered: &[PermissionOption],
) -> Option<Permission> {
    match outcome {
        RequestPermissionOutcome::Cancelled => Some(Permission::Cancel),
        RequestPermissionOutcome::Selected(selected) => offered
            .iter()
            .find(|option| option.option_id == selected.option_id)
            .and_then(|option| match option.kind {
                PermissionOptionKind::AllowAlways => Some(Permission::AlwaysAllow),
                PermissionOptionKind::AllowOnce => Some(Permission::AllowOnce),
                PermissionOptionKind::RejectOnce => Some(Permission::DenyOnce),
                PermissionOptionKind::RejectAlways => Some(Permission::AlwaysDeny),
                _ => None,
            }),
        _ => None,
    }
}

/// How the card reads afterwards, and what the chat says when the answer did not count.
fn settled(
    name: &str,
    given: Option<Permission>,
    outcome: ConfirmationOutcome,
) -> (CardEnd, Option<String>) {
    let Some(given) = given else {
        return (
            CardEnd::Dismissed,
            Some(format!(
                "Biorouter did not recognize the answer to its approval request, so it did not run {name}."
            )),
        );
    };
    match (outcome, given) {
        (ConfirmationOutcome::Unproven, _) => (CardEnd::Declined, Some(needs_the_app(name))),
        (ConfirmationOutcome::Unknown, Permission::Cancel) => (CardEnd::Dismissed, None),
        (ConfirmationOutcome::Unknown, _) => (
            CardEnd::Expired,
            Some(format!(
                "The approval request for {name} had already closed, so your answer was not used."
            )),
        ),
        (ConfirmationOutcome::Delivered, Permission::AlwaysAllow | Permission::AllowOnce) => {
            (CardEnd::Allowed, None)
        }
        (
            ConfirmationOutcome::Delivered,
            Permission::DenyOnce | Permission::AlwaysDeny | Permission::DenyUnanswered,
        ) => (CardEnd::Declined, None),
        (ConfirmationOutcome::Delivered, Permission::Cancel) => (CardEnd::Dismissed, None),
    }
}

fn needs_the_app(name: &str) -> String {
    format!(
        "Biorouter did not run {name}. It needs an approval that only the Biorouter desktop app can take."
    )
}

/// Answer the card `id`. The protocol cannot tell an editor's click from an automatic answer, so
/// no answer here claims that a person acted.
async fn answer(
    agent: &Agent,
    session: &SessionId,
    id: &str,
    given: Permission,
) -> ConfirmationOutcome {
    agent
        .handle_confirmation_for_session(
            &session.0,
            id.to_owned(),
            PermissionConfirmation {
                principal_type: PrincipalType::Tool,
                permission: given,
            },
            DecisionAuthority::unproven(),
        )
        .await
}

/// Refuse a call that this client cannot allow. No person declined it, so the model is
/// not told that one did.
async fn refuse(agent: &Agent, session: &SessionId, card_id: &str) {
    answer(agent, session, card_id, Permission::DenyUnanswered).await;
}

/// Show the card and answer Biorouter with the client's choice when it comes.
pub(crate) fn ask(
    agent: Arc<Agent>,
    session: &SessionId,
    card: Card,
    rows: Rows,
    cancel: CancellationToken,
    cx: &JrConnectionCx<AgentToClient>,
) -> Result<(), sacp::Error> {
    let session = session.clone();
    let Card {
        id: card_id,
        tool,
        arguments,
        prompt,
    } = card;
    let name = format_tool_name(&tool);
    let pending = PendingUserActions::global();
    // The queue keeps a card that already closed.
    if pending.has_ended(&card_id) {
        debug!(card_id, "not showing an approval card that already closed");
        return Ok(());
    }
    if pending.requires_user_proof_in_session(&session.0, &card_id) {
        // Allow could never work here, so nothing is asked.
        return cx.spawn(async move {
            refuse(&agent, &session, &card_id).await;
            rows.say(&needs_the_app(&name));
            Ok(())
        });
    }

    let reason = prompt.as_deref().and_then(reason);
    let asks = match &reason {
        Some(reason) => format!("Needs approval: {name}. {reason}"),
        None => format!("Needs approval: {name}"),
    };
    // Progress uses the provider's call ID. A decision always goes back to this one card, even
    // if that call ID is reused. A step inside a script has no call of its own.
    let row = rows.open_card(
        &card_id,
        agent.confirmation_tool_request_id(&card_id),
        name.clone(),
        asks.clone(),
        readable(&arguments),
    );
    let options = choices(&name, prompt.is_some());
    let mut fields = ToolCallUpdateFields::new()
        .title(asks)
        .kind(ToolKind::default())
        .status(ToolCallStatus::Pending)
        .raw_input(Value::Object(arguments));
    if let Some(prompt) = prompt {
        fields = fields.content(vec![crate::tool_view::text_block(prompt)]);
    }
    let request = RequestPermissionRequest::new(
        session.clone(),
        ToolCallUpdate::new(ToolCallId::new(row), fields),
        options.clone(),
    );
    cx.send_request(request)
        .on_receiving_result(move |result| async move {
            let (given, answered) = match &result {
                Ok(response) => (decision(&response.outcome, &options), true),
                Err(error) => {
                    // Its data is what the client sent back.
                    warn!(code = ?error.code, "the client could not answer an approval request");
                    (Some(Permission::Cancel), false)
                }
            };
            let outcome = answer(
                &agent,
                &session,
                &card_id,
                given.clone().unwrap_or(Permission::Cancel),
            )
            .await;
            if outcome == ConfirmationOutcome::Unproven {
                // The card would otherwise stay open with no answer that can close it.
                refuse(&agent, &session, &card_id).await;
            }
            let (end, notice) = settled(&name, given, outcome);
            rows.close_card(&card_id, end);
            let notice = notice.or_else(|| {
                (!answered).then(|| {
                    format!(
                        "This client could not show an approval request, so Biorouter did not run {name}."
                    )
                })
            });
            // After a Stop the client closes its cards itself, and there is nothing to report.
            if let Some(notice) = notice.filter(|_| !cancel.is_cancelled()) {
                warn!(%name, "an approval answer was not used");
                rows.say(&notice);
            }
            Ok(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sacp::schema::SelectedPermissionOutcome;
    use serde_json::json;

    fn selected(id: &str) -> RequestPermissionOutcome {
        RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id.to_owned()))
    }

    /// Biorouter refuses here for want of a person, so the call must not end as one that
    /// a person declined.
    #[tokio::test]
    async fn a_refusal_of_the_connection_itself_is_no_persons_no() {
        use biorouter::pending_user_action::{
            ToolApprovalRequest, UserActionOutcome, UserActionRequest,
        };
        let session = SessionId::new(format!("acp-refuse-{}", std::process::id()));
        let parked = PendingUserActions::global().park(
            Some(&session.0),
            None,
            UserActionRequest::ToolApproval(ToolApprovalRequest {
                tool_name: "skills__removeSkillPackage".into(),
                arguments: Map::new(),
                prompt: None,
                risk: None,
                preview: None,
                requires_user_proof: true,
            }),
        );
        refuse(&Agent::new(), &session, parked.id()).await;
        let outcome = parked.wait(std::time::Duration::from_secs(5), None).await;
        let UserActionOutcome::Denied { permission } = outcome else {
            panic!("the call must be refused: {outcome:?}");
        };
        assert!(!permission.is_a_persons_no(), "{permission:?}");
        // The person's own choice in the client is one.
        assert!(decision(&selected("reject_once"), &choices("a", false))
            .is_some_and(|permission| permission.is_a_persons_no()));
    }

    #[test]
    fn the_title_gives_the_reason_and_not_the_rule() {
        for (prompt, expected) in [
            (
                "🔒 Security policy: this command requires approval.\nReason: It reads a protected file\nRule: r1\nFinding ID: SEC-1",
                Some("It reads a protected file"),
            ),
            (
                "🔒 Sensitive system operation in Fully-Automatic mode.\nWrites outside the project\nApprove it to continue, or deny it.",
                Some("Writes outside the project"),
            ),
            ("🔒 Only a heading", Some("Only a heading")),
            ("  \n", None),
        ] {
            assert_eq!(reason(prompt).as_deref(), expected, "{prompt}");
        }
        let long = reason(&"word ".repeat(100)).unwrap();
        assert!(long.ends_with("word…") && long.chars().count() <= MAX_REASON_CHARS + 1);
    }

    #[test]
    fn the_card_shows_a_script_with_its_line_breaks() {
        let shown = readable(
            json!({"code": "a();\nb();", "timeout": 30, "graph": [{"tool": "x"}], "none": null})
                .as_object()
                .unwrap(),
        );
        assert_eq!(shown["code"], "a();\nb();");
        assert_eq!(shown["timeout"], 30);
        assert!(shown
            .as_object()
            .unwrap()
            .values()
            .all(|value| value.is_string() || value.is_number() || value.is_boolean()));
    }

    #[test]
    fn a_card_from_a_check_takes_no_lasting_answer() {
        let ids = |checked| -> Vec<String> {
            choices("Developer: Shell", checked)
                .iter()
                .map(|option| option.option_id.0.to_string())
                .collect()
        };
        assert_eq!(ids(true), ["allow_once", "reject_once"]);
        assert_eq!(
            ids(false),
            ["allow_once", "reject_once", "allow_always", "reject_always"]
        );
        assert!(choices("Developer: Shell", false)
            .iter()
            .any(|option| option.name == "Always allow Developer: Shell (all chats)"));
    }

    #[test]
    fn only_an_offered_answer_counts() {
        let offered = choices("Shell", true);
        assert_eq!(
            decision(&selected("allow_once"), &offered),
            Some(Permission::AllowOnce)
        );
        assert_eq!(decision(&selected("allow_always"), &offered), None);
        assert_eq!(decision(&selected("yes"), &offered), None);
        assert_eq!(
            decision(&RequestPermissionOutcome::Cancelled, &offered),
            Some(Permission::Cancel)
        );
    }

    #[test]
    fn an_answer_that_did_not_count_is_said() {
        use ConfirmationOutcome::{Delivered, Unknown, Unproven};
        let said = |given, outcome| settled("Shell", given, outcome).1;
        assert!(said(None, Delivered).unwrap().contains("did not run Shell"));
        assert!(said(Some(Permission::AllowOnce), Unknown)
            .unwrap()
            .contains("your answer was not used"));
        assert!(said(Some(Permission::AllowOnce), Unproven)
            .unwrap()
            .contains("desktop app"));
        assert_eq!(said(Some(Permission::Cancel), Unknown), None);
        for (given, end) in [
            (Permission::AllowOnce, CardEnd::Allowed),
            (Permission::AlwaysDeny, CardEnd::Declined),
            (Permission::Cancel, CardEnd::Dismissed),
        ] {
            assert_eq!(settled("Shell", Some(given), Delivered), (end, None));
        }
    }
}
