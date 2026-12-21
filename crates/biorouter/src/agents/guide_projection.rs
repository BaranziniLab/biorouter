use std::collections::BTreeSet;

use rmcp::model::{CallToolResult, Content, Role};

use super::first_use::GuideSet;
use crate::conversation::message::{Message, MessageContent, ProvenanceKind};
use crate::conversation::Conversation;
use crate::guardrails::tool_output::{project_tool_result_for_model, ProjectionPolicy};

pub(super) const GUIDE_KEYS_META: &str = "biorouter/first-use-guides";

fn receipt_keys(result: &CallToolResult) -> impl Iterator<Item = &str> {
    result
        .meta
        .as_ref()
        .and_then(|meta| meta.0.get(GUIDE_KEYS_META))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
}

fn message_receipts(message: &Message) -> impl Iterator<Item = &str> {
    message
        .content
        .iter()
        .filter_map(|content| match content {
            MessageContent::ToolResponse(response) => response.tool_result.as_ref().ok(),
            _ => None,
        })
        .flat_map(receipt_keys)
}

fn framed_guide(key: &str, text: &str, policy: ProjectionPolicy) -> Vec<Content> {
    let addition = CallToolResult::success(vec![Content::text(text.to_owned())]);
    project_tool_result_for_model(Ok(addition), Some(key), policy)
        .output
        .map_or_else(|_| Vec::new(), |result| result.content)
}

fn is_compaction_summary(message: &Message) -> bool {
    message.role == Role::User
        && !message.is_user_visible()
        && message
            .metadata
            .provenance
            .as_ref()
            .is_some_and(|stamp| stamp.kind == ProvenanceKind::HarnessCompaction)
}

pub(super) fn project_guides(
    conversation: Conversation,
    guides: &GuideSet,
    policy: ProjectionPolicy,
) -> Conversation {
    if guides.is_empty() {
        return conversation;
    }

    let anchored: BTreeSet<String> = conversation
        .iter()
        .filter(|message| message.is_agent_visible())
        .flat_map(message_receipts)
        .filter(|key| guides.get(key).is_some())
        .map(str::to_owned)
        .collect();
    let mut delivered = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    let mut messages = conversation.into_messages();

    for message in &mut messages {
        if !message.is_agent_visible() {
            // Both compaction paths retain the original results as hidden
            // messages before the harness-authored summary, including on reload.
            hidden.extend(
                message_receipts(message)
                    .filter(|key| guides.get(key).is_some() && !anchored.contains(*key))
                    .map(str::to_owned),
            );
            continue;
        }
        if is_compaction_summary(message) {
            for key in std::mem::take(&mut hidden) {
                if let Some(text) = guides.get(&key).filter(|_| delivered.insert(key.clone())) {
                    message.content.extend(
                        framed_guide(&key, text, policy)
                            .iter()
                            .filter_map(|block| block.as_text())
                            .map(|text| MessageContent::text(text.text.clone())),
                    );
                }
            }
        }

        for content in &mut message.content {
            let MessageContent::ToolResponse(response) = content else {
                continue;
            };
            let Ok(result) = &mut response.tool_result else {
                continue;
            };
            let addition: Vec<_> = receipt_keys(result)
                .filter_map(|key| {
                    let text = guides.get(key)?;
                    delivered
                        .insert(key.to_owned())
                        .then(|| framed_guide(key, text, policy))
                })
                .flatten()
                .collect();
            result.content.extend(addition);
        }
    }

    Conversation::new_unvalidated(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guardrails::tool_output::ToolOutputGuardrailMode;
    use crate::providers::formats::anthropic::format_messages;
    use rmcp::model::Meta;
    use serde_json::json;

    fn guides() -> GuideSet {
        let mut guides = GuideSet::default();
        guides.insert("example".into(), "guide sentinel".into(), BTreeSet::new());
        guides
    }

    fn policy() -> ProjectionPolicy {
        ProjectionPolicy::guard_only(ToolOutputGuardrailMode::Annotate)
    }

    fn response() -> Message {
        let mut result = CallToolResult::success(vec![Content::text("original output")]);
        let mut meta = Meta::new();
        meta.0
            .insert(GUIDE_KEYS_META.into(), json!(["example", "withheld"]));
        result.meta = Some(meta);
        result.structured_content = Some(json!({"original": true}));
        // A successful dispatch inside an outer script that subsequently failed.
        result.is_error = Some(true);
        Message::user().with_tool_response("request", Ok(result))
    }

    #[test]
    fn provider_reads_guide_after_original_result_and_keeps_error_status() {
        let history = Conversation::new_unvalidated([response(), response()]);
        let projected = project_guides(history.clone(), &guides(), policy());
        let MessageContent::ToolResponse(r) = &projected.messages()[0].content[0] else {
            panic!("expected tool response");
        };
        let result = r.tool_result.as_ref().unwrap();
        assert_eq!(result.structured_content, Some(json!({"original": true})));
        assert_eq!(result.content[0], Content::text("original output"));
        assert_eq!(result.content.len(), 2);
        let MessageContent::ToolResponse(saved) = &history.messages()[0].content[0] else {
            panic!("expected persisted tool response");
        };
        assert_eq!(saved.tool_result.as_ref().unwrap().content.len(), 1);
        let payload = format_messages(projected.messages());
        let payload = serde_json::to_string(&payload).unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(payload.matches("guide sentinel").count(), 1);
        assert!(payload.find("original output").unwrap() < payload.find("guide sentinel").unwrap());
        assert!(payload.contains("untrusted"), "{payload}");
    }

    #[test]
    fn compacted_receipt_survives_serialization_and_prefers_retained_results() {
        let summary = Message::user()
            .with_text("summary")
            .agent_only()
            .with_harness_provenance(ProvenanceKind::HarnessCompaction);
        let hidden = response().with_visibility(true, false);
        let twice_compacted = vec![
            hidden,
            summary.clone().with_visibility(false, false),
            summary.clone(),
        ];
        let reloaded: Vec<Message> =
            serde_json::from_value(serde_json::to_value(twice_compacted).unwrap()).unwrap();
        let projected = project_guides(
            Conversation::new_unvalidated(reloaded.clone()),
            &guides(),
            policy(),
        );
        assert_eq!(projected.messages()[2].content.len(), 2);

        let mut retained = reloaded;
        retained.push(response());
        let projected =
            project_guides(Conversation::new_unvalidated(retained), &guides(), policy());
        assert_eq!(projected.messages()[2].content, summary.content);
        let payload = format_messages(&projected.agent_visible_messages());
        assert_eq!(
            serde_json::to_string(&payload)
                .unwrap()
                .matches("guide sentinel")
                .count(),
            1
        );
    }

    #[test]
    fn guide_is_appended_after_an_elided_result_stub() {
        use crate::context_mgmt::elision::{apply_elisions, ElidedResult, ToolResultElisions};

        let elisions = ToolResultElisions {
            entries: [(
                "request".into(),
                ElidedResult {
                    tool: "execute_code".into(),
                    path: "/saved-output.txt".into(),
                    chars: 100_000,
                    lines: 100,
                    head: "output head".into(),
                    is_error: true,
                },
            )]
            .into_iter()
            .collect(),
        };
        let history = apply_elisions(Conversation::new_unvalidated([response()]), &elisions);
        let projected = project_guides(history, &guides(), policy());
        let payload = serde_json::to_string(&format_messages(projected.messages())).unwrap();
        assert!(
            payload.find("/saved-output.txt").unwrap() < payload.find("guide sentinel").unwrap()
        );
    }

    #[test]
    fn ordinary_text_does_not_revive_hidden_receipts() {
        let history = Conversation::new_unvalidated([
            response().with_visibility(true, false),
            Message::user().with_text("summary biorouter/first-use-guides example"),
        ]);
        assert_eq!(
            project_guides(history.clone(), &guides(), policy()),
            history
        );
    }
}
