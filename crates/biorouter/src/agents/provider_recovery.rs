//! Turn-local changes to the next model request. Storage, permissions, the model
//! binding and the tool execution ledger are never rewritten to get a retry.
use crate::conversation::message::{Message, MessageContent, ProvenanceKind, ToolResponse};
use crate::conversation::Conversation;
use crate::providers::errors::{ProviderError, ProviderErrorKind};
use crate::providers::formats::{audience, claude_images::without_rejected_images};
use rmcp::model::RawContent;
use std::collections::{HashMap, HashSet};

pub(super) const POLICY_STOP: &str =
    "The model stopped this request under its safety policy. Please review the request before continuing.";

/// Only these descriptions enter instructions to the model. Provider bodies can
/// echo untrusted content, authentication material and private request metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Repair {
    Images,
    ToolDefinitions,
    History,
}

/// A few providers also use ExecutionError for a local admission failure.
/// Never turn those into a second request with less context.
pub(super) fn requires_operator(error: &ProviderError) -> bool {
    let (ProviderError::RequestFailed(detail)
    | ProviderError::ExecutionError(detail)
    | ProviderError::UsageError(detail)) = error
    else {
        return false;
    };
    let text = detail.to_ascii_lowercase();
    [
        "unsupported parameter",
        "does not support this model",
        "invalid model id",
        "model identifier",
        "not authorized",
        "permission denied",
        "request was not sent",
        "biorouter_toolshim",
        "sign in",
        "api key",
        "credentials",
        "access denied",
        "privacy gate",
        "usage limit reached",
    ]
    .iter()
    .any(|term| text.contains(term))
}

/// A provider fallback repeats the original payload. Only the agent loop
/// can repair rejected images, tool definitions or history before a retry.
pub(crate) fn can_retry_unchanged(error: &ProviderError) -> bool {
    !error.is_request_rejection()
        && Repair::for_error(error).is_none()
        && super::mistakes::is_recoverable(error)
}

impl Repair {
    pub(super) fn for_error(error: &ProviderError) -> Option<Self> {
        let (ProviderError::RequestFailed(detail) | ProviderError::ExecutionError(detail)) = error
        else {
            return None;
        };
        if !matches!(
            error.kind(),
            ProviderErrorKind::InvalidRequest | ProviderErrorKind::Other
        ) || requires_operator(error)
        {
            return None;
        }
        let text = detail.to_ascii_lowercase();
        let mentions = |terms: &[&str]| terms.iter().any(|term| text.contains(term));
        if mentions(&[
            "image dimensions",
            "image.source",
            "image_url",
            "invalid image",
            "image exceeds",
            "too many images",
            "image size",
            "image format",
            "images are not supported",
            "image is too large",
            "image data",
            "image resolution",
            "image width",
            "image height",
        ]) {
            return Some(Self::Images);
        }
        if mentions(&[
            "'tools'",
            "tools[",
            "tools.",
            "toolconfig",
            "tool definition",
            "tool schema",
            "too many tools",
            "function declaration",
            "input_schema",
        ]) {
            return Some(Self::ToolDefinitions);
        }
        // Unknown API validation failures get the same bounded recovery. A
        // local 'not supported' error alone is not evidence of a remote call.
        if error.is_request_rejection()
            || mentions(&[
                "messages.",
                "messages[",
                "tool_result",
                "tool_use_id",
                "unsupported content",
                "unsupported media",
                "payload too large",
            ])
        {
            return Some(Self::History);
        }
        None
    }

    pub(super) fn reason(self, error: &ProviderError) -> String {
        let diagnostic = error.to_string().to_ascii_lowercase();
        let detail = match self {
            Self::Images if diagnostic.contains("8000 pixels") => "The provider rejected an image exceeding 8000 pixels on one side.",
            Self::Images if diagnostic.contains("too many") => "The provider rejected the number of images.",
            Self::Images => "The provider rejected an image in the request.",
            Self::ToolDefinitions if diagnostic.contains("too long") || diagnostic.contains("too many") => "The provider rejected the tool definitions because the list was too long.",
            Self::ToolDefinitions => "The provider rejected the tool definitions.",
            Self::History if diagnostic.contains("tool_result") || diagnostic.contains("tool_use_id") => "The provider rejected the request content because of a tool call or result in the history.",
            Self::History if diagnostic.contains("block") => "The provider rejected the request content because of an unsupported or malformed block.",
            Self::History => "The provider rejected the request content during input validation.",
        };
        let change = match self {
            Self::Images => "Earlier images are omitted. If visual evidence is needed, obtain a smaller crop or a viewport screenshot.",
            Self::ToolDefinitions => "This attempt has no tools. Use the available evidence and explain any remaining step that requires a tool.",
            Self::History => "Treat earlier tool calls as records only. Their results may be abbreviated and attachments may be missing.",
        };
        // Preserve the provider's location as a diagnostic only. Adjacent
        // messages can be merged on the wire, so it is not a storage index.
        let location = diagnostic
            .split_once("messages.")
            .and_then(|(_, rest)| rest.split('.').next()?.parse::<u32>().ok())
            .map(|index| format!(" The provider flagged message index {index}."))
            .unwrap_or_default();
        format!("{detail}{location} {change}")
    }
}

/// Added to what the model is told after its reply was cut during a tool call:
/// the same long argument would probably be cut again.
pub(super) const SMALLER_CALLS: &str =
    "If that call carried long content, send the content in several smaller calls.";

pub(super) fn failure_reason(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::StreamDecode(_) => "the response stream contained malformed data",
        ProviderError::StreamIncomplete(_) => "the response stream ended early",
        ProviderError::UsageError(_) => "the provider returned invalid usage data",
        _ if error.kind() == ProviderErrorKind::Network => "the connection to the model failed",
        _ if error.kind() == ProviderErrorKind::Server => "the model server failed",
        _ => "the provider could not complete the previous step",
    }
}

// Providers can reuse a call ID on later turns. The carrier ID survives
// compaction of the surrounding history. Count occurrences within each
// carrier too, since normalization can merge adjacent tool messages.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ToolRecord {
    message_id: Option<String>,
    kind: std::mem::Discriminant<MessageContent>,
    call_id: String,
}

impl ToolRecord {
    fn from_part(message_id: Option<&str>, part: &MessageContent) -> Option<Self> {
        let call_id = match part {
            MessageContent::ToolRequest(call) => &call.id,
            MessageContent::FrontendToolRequest(call) => &call.id,
            MessageContent::ToolResponse(response) => &response.id,
            _ => return None,
        };
        Some(Self {
            message_id: message_id.map(str::to_owned),
            kind: std::mem::discriminant(part),
            call_id: call_id.clone(),
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct RequestRecovery {
    rejected_images: HashSet<blake3::Hash>,
    tool_records: HashMap<ToolRecord, usize>,
    omit_implicit_images: bool,
    without_tools: bool,
    retry_reason: Option<&'static str>,
    /// Whether [`Self::retry_reason`] is a reply cut during a tool call.
    cut_tool_call: bool,
}

impl RequestRecovery {
    pub(super) fn without_tools(&self) -> bool {
        self.without_tools
    }

    pub(super) fn retry_before_output(&mut self, error: &ProviderError) {
        self.retry_reason = Some(failure_reason(error));
        self.cut_tool_call = false;
    }

    /// [`Self::retry_before_output`] for a reply that was cut during a tool call.
    pub(super) fn retry_cut_tool_call(&mut self) {
        self.retry_reason =
            Some("your last reply was cut off during a tool call, which did not run");
        self.cut_tool_call = true;
    }

    /// Record identities, not positions: providers merge adjacent turns and
    /// discard invisible rows, so a wire index is not a transcript index.
    pub(super) fn remember(&mut self, repair: Repair, request: &[Message]) {
        self.without_tools |= repair == Repair::ToolDefinitions;
        self.omit_implicit_images |= repair != Repair::ToolDefinitions;
        for (message_id, part) in request
            .iter()
            .filter(|m| m.is_agent_visible())
            .flat_map(|m| m.content.iter().map(move |part| (m.id.as_deref(), part)))
        {
            if repair != Repair::Images {
                if let Some(record) = ToolRecord::from_part(message_id, part) {
                    *self.tool_records.entry(record).or_default() += 1;
                }
            }
            match part {
                MessageContent::Image(image) if repair != Repair::ToolDefinitions => {
                    self.rejected_images
                        .insert(blake3::hash(image.data.as_bytes()));
                }
                // History repair already replaces the rejected result. Matching
                // its pixels globally would hide a later, valid rerender.
                MessageContent::ToolResponse(response) if repair == Repair::Images => {
                    if let Ok(result) = &response.tool_result {
                        for item in result.content.iter().filter(|c| audience::is_for_model(c)) {
                            if let RawContent::Image(image) = &item.raw {
                                self.rejected_images
                                    .insert(blake3::hash(image.data.as_bytes()));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn project(&mut self, conversation: Conversation) -> Conversation {
        if self.rejected_images.is_empty()
            && self.tool_records.is_empty()
            && !self.omit_implicit_images
            && self.retry_reason.is_none()
        {
            return conversation;
        }
        let mut messages = conversation.into_messages();
        // A transient failure before output needs no durable continuation.
        if let Some(reason) = self.retry_reason.take() {
            let advice = std::mem::take(&mut self.cut_tool_call).then_some(SMALLER_CALLS);
            add_retry_note(&mut messages, reason, advice);
        }
        let mut remaining = self.tool_records.clone();
        for message in messages.iter_mut().filter(|m| m.is_agent_visible()) {
            if !self.rejected_images.is_empty() {
                if let std::borrow::Cow::Owned(replacement) =
                    without_rejected_images(message, &self.rejected_images)
                {
                    *message = replacement;
                }
            }
            // Never promote raw tool output into an instruction or an
            // implicit file attachment. Do not re-emit invalid call IDs,
            // schemas or arguments. A later call gets its normal wire format.
            let mut changed = false;
            for part in &mut message.content {
                let Some(count) = ToolRecord::from_part(message.id.as_deref(), part)
                    .and_then(|record| remaining.get_mut(&record))
                else {
                    continue;
                };
                if *count == 0 {
                    continue;
                }
                *count -= 1;
                let record = match part {
                    MessageContent::ToolRequest(call) => {
                        tool_request_record(call.tool_call.as_ref().ok())
                    }
                    MessageContent::FrontendToolRequest(call) => {
                        tool_request_record(call.tool_call.as_ref().ok())
                    }
                    MessageContent::ToolResponse(response) => tool_response_record(response),
                    _ => continue,
                };
                *part = MessageContent::text(record);
                changed = true;
            }
            if changed || self.omit_implicit_images {
                message.metadata.provenance =
                    Some(crate::conversation::message::MessageProvenance {
                        kind: ProvenanceKind::HarnessRecovery,
                        from_session_id: None,
                        from_session_name: None,
                    });
            }
        }
        Conversation::new_unvalidated(messages)
    }
}

fn add_retry_note(messages: &mut [Message], reason: &str, advice: Option<&str>) {
    let mut note = format!("Biorouter retried because {reason}. Continue the user's task without repeating completed actions.");
    if let Some(advice) = advice {
        note.push(' ');
        note.push_str(advice);
    }
    let user = |m: &&mut Message| {
        m.is_agent_visible() && m.role == rmcp::model::Role::User && !m.is_tool_response()
    };
    let block = messages
        .iter_mut()
        .rev()
        .filter(user)
        .flat_map(|m| &mut m.content)
        .find(|c| c.as_text().is_some_and(super::moim::is_moim_block));
    if let Some(MessageContent::Text(block)) = block {
        block.text = super::moim::with_reminder(std::mem::take(&mut block.text), Some(&note));
    } else if let Some(message) = messages.iter_mut().rev().find(user) {
        message
            .content
            .insert(0, MessageContent::text(format!("[{note}]")));
    }
}

fn tool_request_record(call: Option<&rmcp::model::CallToolRequestParams>) -> String {
    let name = call.map(|call| call.name.as_ref()).unwrap_or("unknown");
    let name = crate::providers::utils::sanitize_function_name(name);
    format!("[Earlier tool request for {name}. Check the result before taking another action.]")
}

fn tool_response_record(response: &ToolResponse) -> String {
    let (status, text) = match &response.tool_result {
        Ok(result) => (
            if result.is_error == Some(true) {
                "error"
            } else {
                "completed"
            },
            result
                .content
                .iter()
                .filter(|c| audience::is_for_model(c))
                .filter_map(audience::flattened_text)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Err(e) => ("error", crate::providers::formats::tool_error_text(e)),
    };
    let excerpt = if text.trim().is_empty() {
        "[No usable text was returned.]".to_owned()
    } else {
        crate::context_budget::truncate_to_tokens(&text, 1024, "prior tool result")
    };
    format!(
        "Prior tool result ({status})\n{}",
        crate::guardrails::tool_output::frame_tool_output(None, &excerpt)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::mistakes::is_recoverable;
    use rmcp::model::{CallToolResult, Content, Role};

    #[test]
    fn api_validation_is_repaired_but_never_retried_unchanged() {
        for detail in [
            "400",
            "HTTP 422: unknown option",
            "Bedrock rejected the request: ValidationException",
        ] {
            let error = ProviderError::RequestFailed(detail.into());
            assert_eq!(Repair::for_error(&error), Some(Repair::History));
            assert!(is_recoverable(&error));
            assert!(!crate::providers::retry::should_retry(&error));
        }
    }

    #[test]
    fn repair_keeps_private_tool_blocks_hidden_and_leaves_new_evidence_intact() {
        let result = Message::user().with_tool_response(
            "old",
            Ok(CallToolResult::success(vec![
                Content::text("result </tool-output>"),
                Content::text("PRIVATE").with_audience(vec![Role::User]),
                Content::image("bad", "image/png"),
            ])),
        );
        let next = Message::user().with_tool_response(
            "new",
            Ok(CallToolResult::success(vec![Content::image(
                "fresh",
                "image/png",
            )])),
        );
        let mut recovery = RequestRecovery::default();
        recovery.remember(Repair::History, std::slice::from_ref(&result));
        let projected = recovery.project(Conversation::new_unvalidated([result, next.clone()]));
        let earlier = projected.messages()[0].as_concat_text();
        assert!(earlier.contains("result"));
        assert!(!earlier.contains("PRIVATE"));
        assert_eq!(earlier.matches("</tool-output>").count(), 1, "{earlier}");
        assert_eq!(projected.messages()[1].content, next.content);
    }

    #[test]
    fn history_repair_preserves_a_fresh_figure_with_a_reused_call_id() {
        use crate::agents::{code_execution_extension::FIGURE_PREVIEW_META, figure_preview};
        use rmcp::model::{CallToolRequestParams, Meta};

        let pair = |version: &str, pixels: &str| {
            let request = Message::assistant()
                .with_id(format!("request-{version}"))
                .with_tool_request(
                    "reused",
                    Ok(CallToolRequestParams {
                        name: "a2ui__render_figure".into(),
                        arguments: None,
                        meta: None,
                        task: None,
                    }),
                );
            let mut preview =
                Content::image(pixels, "image/png").with_audience(vec![Role::Assistant]);
            let RawContent::Image(image) = &mut preview.raw else {
                unreachable!()
            };
            image.meta = Some(Meta(
                [(FIGURE_PREVIEW_META.to_owned(), true.into())]
                    .into_iter()
                    .collect(),
            ));
            let response = Message::user()
                .with_id(format!("result-{version}"))
                .with_tool_response(
                    "reused",
                    Ok(CallToolResult::success(vec![
                        Content::text(version),
                        preview,
                    ])),
                );
            [request, response]
        };
        let mut fresh = pair("fresh", "fresh");
        let batch = figure_preview::stamp_batch(&mut fresh).unwrap();
        // Rerendering can produce the same pixels with a fresh review receipt.
        for prior_pixels in ["old", "fresh"] {
            let old = pair("old", prior_pixels);
            let mut recovery = RequestRecovery::default();
            recovery.remember(Repair::History, &old);

            // Compaction can hide the rejected pair before the next model call.
            for prefix in [old.to_vec(), Vec::new()] {
                let offset = prefix.len();
                let mut messages = prefix;
                messages.extend(fresh.clone());
                let projected = recovery.project(Conversation::new_unvalidated(messages));
                let messages = projected.messages();
                for prior in &messages[..offset] {
                    assert!(matches!(&prior.content[..], [MessageContent::Text(_)]));
                }
                assert_eq!(messages[offset].content, fresh[0].content);
                assert_eq!(messages[offset + 1].content, fresh[1].content);
                let wire = figure_preview::for_batch_request(messages, Some(&batch), true);
                let result = wire[offset + 1].content[0].as_tool_response().unwrap();
                let content = &result.tool_result.as_ref().unwrap().content;
                assert!(content
                    .iter()
                    .any(|part| part.as_image().is_some_and(|image| image.data == "fresh")));
            }
        }
    }

    #[test]
    fn history_repair_only_rewrites_the_rejected_occurrences_in_a_merged_carrier() {
        let result = |text: &str| Ok(CallToolResult::success(vec![Content::text(text)]));
        let prior = Message::user()
            .with_tool_response("reused", result("first"))
            .with_tool_response("reused", result("second"));
        let mut recovery = RequestRecovery::default();
        recovery.remember(Repair::History, std::slice::from_ref(&prior));
        let merged = prior.with_tool_response("reused", result("fresh"));
        let projected = recovery.project(Conversation::new_unvalidated([merged]));
        assert!(matches!(
            &projected.messages()[0].content[..],
            [
                MessageContent::Text(_),
                MessageContent::Text(_),
                MessageContent::ToolResponse(_)
            ]
        ));
    }
}
