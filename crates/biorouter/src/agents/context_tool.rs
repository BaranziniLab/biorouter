use std::sync::OnceLock;

use rmcp::model::{CallToolResult, Content, Tool};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tiktoken_rs::CoreBPE;

use crate::context_mgmt::{
    elision::ToolResultListing,
    pins::{select_pins, PinLimits},
    ContextUsage,
};
use crate::conversation::Conversation;

pub(super) const CONTEXT_TOOL_NAME: &str = "context";
const MAX_NOTE_TOKENS: usize = 2_000;
const MAX_PIN_IDS: usize = 32;

pub(super) fn context_tool() -> Tool {
    let schema = json!({
        "type": "object",
        "required": ["action"],
        "additionalProperties": false,
        "properties": {
            "action": {"type": "string", "enum": ["status", "compact", "pin", "unpin", "drop"]},
            "notes": {"type": "string", "description": "Optional keep-notes for compact."},
            "note": {"type": "string", "description": "Working note for pin."},
            "id": {"type": "string", "description": "Working note ID for unpin."},
            "result_id": {"type": "string", "description": "Tool call ID for drop."}
        }
    });
    Tool::new(
        CONTEXT_TOOL_NAME.to_owned(),
        "Check this chat's context usage (status), summarize older turns (compact), preserve or release a working note (pin, unpin), or save an earlier tool result outside the window (drop). Changes queue until the current tool batch is persisted.".to_owned(),
        schema.as_object().unwrap().clone(),
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ContextAction {
    Compact { notes: Option<String> },
    Pin { note: String },
    Unpin { id: String },
    Drop { result_id: String },
}

pub(super) struct PendingContextAction {
    pub(super) call_id: String,
    pub(super) action: ContextAction,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status {},
    Compact { notes: Option<String> },
    Pin { note: String },
    Unpin { id: String },
    Drop { result_id: String },
}

fn validate_note(note: &str) -> Result<(), &'static str> {
    static TOKENIZER: OnceLock<Option<CoreBPE>> = OnceLock::new();
    // Reject oversized bytes before tokenization to bound the work on hostile input.
    if note.len() > MAX_NOTE_TOKENS * 16 {
        return Err("Notes must be at most 2,000 tokens and 32,000 bytes.");
    }
    let tokenizer = TOKENIZER
        .get_or_init(|| tiktoken_rs::o200k_base().ok())
        .as_ref()
        .ok_or("Could not check the note length.")?;
    if tokenizer.encode_ordinary(note).len() > MAX_NOTE_TOKENS {
        return Err("Notes must be at most 2,000 tokens.");
    }
    Ok(())
}

fn parse(arguments: Option<&Map<String, Value>>) -> Result<Option<ContextAction>, &'static str> {
    let arguments = arguments.ok_or("Provide a context action.")?;
    let request = serde_json::from_value(Value::Object(arguments.clone()))
        .map_err(|_| "Invalid fields for this context action.")?;
    let action = match request {
        Request::Status {} => return Ok(None),
        Request::Compact { notes } => {
            if let Some(notes) = &notes {
                validate_note(notes)?;
            }
            ContextAction::Compact { notes }
        }
        Request::Pin { note } => {
            if note.trim().is_empty() {
                return Err("Provide a nonblank working note to pin.");
            }
            validate_note(&note)?;
            ContextAction::Pin { note }
        }
        Request::Unpin { id } if !id.trim().is_empty() => ContextAction::Unpin { id },
        Request::Drop { result_id } if !result_id.trim().is_empty() => {
            ContextAction::Drop { result_id }
        }
        Request::Unpin { .. } | Request::Drop { .. } => return Err("Provide a nonblank ID."),
    };
    Ok(Some(action))
}

pub(super) struct ContextStatus {
    pub(super) usage: ContextUsage,
    pub(super) results: Option<ToolResultListing>,
    pub(super) pin_ids: Vec<String>,
}

pub(super) fn context_pin_ids(conversation: &Conversation, context_limit: usize) -> Vec<String> {
    let messages = conversation.messages();
    let selected = select_pins(messages, PinLimits::from_config(context_limit));
    messages
        .iter()
        .enumerate()
        .filter(|(index, _)| selected.is_honoured(*index))
        .filter_map(|(_, message)| message.context_pin_id().map(str::to_owned))
        .collect()
}

impl ContextStatus {
    fn render(&self) -> Value {
        let usage = &self.usage;
        let results = self.results.as_ref().map(|results| {
            let saved = results
                .elided
                .iter()
                .map(|(id, result)| {
                    json!({
                        "result_id": id,
                        "path": result.path,
                        "chars": result.chars,
                        "lines": result.lines,
                    })
                })
                .collect::<Vec<_>>();
            json!({
                "eligible_ids": results.eligible,
                "omitted_eligible": results.omitted_eligible,
                "saved_outside_window": saved,
                "omitted_saved": results.omitted_elided,
            })
        });
        let pin_start = self.pin_ids.len().saturating_sub(MAX_PIN_IDS);
        json!({
            "used_tokens": usage.used,
            "limit_tokens": usage.limit,
            "trigger_tokens": usage.trigger,
            "estimated": usage.estimated,
            "fixed_over_trigger": usage.fixed_over_trigger,
            "estimated_tokens_by_source": {
                "system": usage.system_tokens,
                "tools": usage.tools_tokens,
                "conversation": usage.conversation_tokens,
            },
            "tool_results": results,
            "pin_ids": &self.pin_ids[pin_start..],
            "omitted_pins": pin_start,
        })
    }
}

pub(super) fn dispatch(
    status: &ContextStatus,
    pending: &mut Vec<PendingContextAction>,
    call_id: &str,
    arguments: Option<&Map<String, Value>>,
) -> CallToolResult {
    match parse(arguments) {
        Ok(Some(action)) => {
            pending.push(PendingContextAction {
                call_id: call_id.to_owned(),
                action,
            });
            CallToolResult::success(vec![Content::text("Queued.")])
        }
        Ok(None) => CallToolResult::success(vec![Content::text(status.render().to_string())]),
        Err(error) => CallToolResult::error(vec![Content::text(error)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::Message;

    #[test]
    fn rejects_extra_fields_blank_notes_and_oversize() {
        for input in [
            json!({"action":"status", "session":"other"}),
            json!({"action":"pin", "note":" \n "}),
            json!({"action":"compact", "notes":42}),
            json!({"action":"pin", "note":" word".repeat(2001)}),
            json!({"action":"drop", "result_id":"  "}),
        ] {
            assert!(parse(input.as_object()).is_err());
        }
    }

    fn status() -> ContextStatus {
        ContextStatus {
            usage: ContextUsage {
                used: 13,
                limit: 100,
                trigger: Some(80),
                fixed_over_trigger: false,
                estimated: true,
                system_tokens: 5,
                tools_tokens: 3,
                conversation_tokens: 5,
            },
            results: None,
            pin_ids: vec![],
        }
    }

    #[test]
    fn status_has_no_side_effect_and_actions_queue_in_order() {
        let status = status();
        let mut pending = Vec::new();
        for (id, input) in [
            ("a", json!({"action":"pin", "note":"keep this"})),
            ("b", json!({"action":"status"})),
            ("c", json!({"action":"drop", "result_id":"one"})),
        ] {
            let result = dispatch(&status, &mut pending, id, input.as_object());
            assert_ne!(result.is_error, Some(true));
        }
        assert_eq!(
            pending
                .iter()
                .map(|item| item.call_id.as_str())
                .collect::<Vec<_>>(),
            ["a", "c"]
        );
    }

    #[test]
    fn status_lists_saved_sizes_without_result_text() {
        use crate::context_mgmt::elision::ElidedResult;

        let mut status = status();
        status.results = Some(ToolResultListing {
            eligible: vec!["earlier".to_owned()],
            elided: [(
                "saved".to_owned(),
                ElidedResult {
                    tool: "tool".to_owned(),
                    path: "output/saved".to_owned(),
                    chars: 123,
                    lines: 7,
                    head: "private result text".to_owned(),
                    is_error: false,
                },
            )]
            .into(),
            omitted_eligible: 2,
            omitted_elided: 3,
        });
        let rendered = status.render();
        assert_eq!(
            rendered["tool_results"]["saved_outside_window"][0]["chars"],
            123
        );
        assert_eq!(rendered["tool_results"]["omitted_saved"], 3);
        assert!(!rendered.to_string().contains("private result text"));
    }

    #[test]
    fn pin_marker_round_trips_and_plain_pins_have_no_id() {
        let plain = Message::assistant().with_text("working note").pinned();
        assert_eq!(plain.context_pin_id(), None);
        let marked = plain.with_context_pin_id("host-id".to_owned());
        let mut restored: Message =
            serde_json::from_value(serde_json::to_value(marked).unwrap()).unwrap();
        assert_eq!(restored.context_pin_id(), Some("host-id"));
        restored.metadata = restored.metadata.with_unpinned();
        assert_eq!(restored.context_pin_id(), None);
    }
}
