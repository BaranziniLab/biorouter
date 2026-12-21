pub mod anthropic;
pub mod audience;
#[cfg(feature = "aws-providers")]
pub mod bedrock;
pub(crate) mod claude_images;
pub mod databricks;
pub mod gcpvertexai;
pub mod google;
pub mod ollama;
pub mod openai;
pub mod openai_responses;
pub mod openrouter;
pub mod snowflake;
pub mod text_tool_calls;

use crate::conversation::message::MessageContent;
use rmcp::model::ErrorData;

/// Whether a text block holds nothing a model can read: it is empty, or only
/// whitespace.
///
/// Providers refuse such a block outright. Bedrock answers "text content
/// blocks must be non-empty" or "The text field in the ContentBlock object ...
/// is blank", and the Claude API refuses a block with no non-whitespace text.
/// The block stays in the stored chat, so one of them failed every later
/// request in that chat, Retry included. Every format leaves it out instead,
/// which is also what lets a chat already stored this way go on by itself.
pub fn is_blank_text(text: &str) -> bool {
    text.trim().is_empty()
}

/// Whether `content` is for the person and never for a model: a question
/// card or an approval card ([`MessageContent::ActionRequired`], which also
/// carries a question's answer, and the older
/// [`MessageContent::ToolConfirmationRequest`]).
///
/// A waiting question keeps its card and its answer as rows the model's side
/// of the chat can see, so a reload can draw the card and compaction can read
/// it. What the model learns of the answer comes back in the tool's own result.
/// No format sends these rows, and none may turn one into an empty block: that
/// is how a finished waiting question used to break the chat on Bedrock.
pub fn is_for_the_person_only(content: &MessageContent) -> bool {
    matches!(
        content,
        MessageContent::ActionRequired(_) | MessageContent::ToolConfirmationRequest(_)
    )
}

/// Whether a format sends nothing of `content`: [`is_for_the_person_only`], or
/// a text block that [`is_blank_text`].
pub fn is_never_sent(content: &MessageContent) -> bool {
    is_for_the_person_only(content)
        || matches!(content, MessageContent::Text(text) if is_blank_text(&text.text))
}

/// What a model reads for a failed tool call, or for a tool request that could
/// not be used: the error's own sentence.
///
/// `ErrorData`'s `Display` writes the JSON-RPC code in front of the message and
/// the `data` payload after it. So a refusal written to be read as it stands
/// ("This chat is running on a public model, so ...") reached the model as
/// "Error: -32602: This chat ...", and an unparseable call carried its internal
/// `biorouterToolCallFailure` tag along. The code and the data are wire
/// details. Every format renders a tool error through this, never through
/// `Display`, so the model reads the same words whichever provider it runs on.
///
/// A message with nothing in it gets a plain sentence, so the model is never
/// handed an empty error.
pub fn tool_error_text(error: &ErrorData) -> String {
    let said = error.message.trim();
    if said.is_empty() {
        "The tool call failed without saying why.".to_string()
    } else {
        said.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::tool_error_text;
    use rmcp::model::{ErrorCode, ErrorData};
    use serde_json::json;

    #[test]
    fn unsigned_chat_call_ids_pair_missing_ids_through_replay() -> anyhow::Result<()> {
        use super::{databricks, openai};
        use crate::conversation::message::{Message, MessageContent};
        use crate::conversation::{fix_conversation, Conversation};
        use crate::model::ModelConfig;
        use crate::providers::utils::ImageFormat;
        use rmcp::model::{CallToolResult, Content};

        let function = json!({"name":"inspect","arguments":"{}"});
        let response = json!({"choices":[{"finish_reason":"tool_calls","message":{
            "content":null,"tool_calls":[{"function":function},{"id":null,"function":function},
            {"id":"supplied","function":function}]
        }}]});
        for decode in [openai::response_to_message, databricks::response_to_message] {
            let reply = decode(&response)?;
            let mut results = Message::user();
            let mut ids = Vec::new();
            for call in reply
                .content
                .iter()
                .filter_map(MessageContent::as_tool_request)
            {
                assert!(call.tool_call.is_ok());
                assert!(!call.id.is_empty() && !ids.contains(&call.id));
                ids.push(call.id.clone());
                results = results.with_tool_response(
                    call.id.clone(),
                    Ok(CallToolResult::success(vec![Content::text("done")])),
                );
            }
            assert_eq!(ids.len(), 3);
            assert_eq!(ids[2], "supplied");
            let (history, issues) = fix_conversation(Conversation::new_unvalidated([
                Message::user().with_text("Inspect"),
                reply,
                results,
            ]));
            assert!(issues.is_empty(), "{issues:?}");
            let model = ModelConfig::new_or_fail("gpt-4o");
            let messages = history.messages();
            let format = &ImageFormat::OpenAi;
            for payload in [
                openai::create_request(&model, "system", messages, &[], format, false)?,
                databricks::create_request(&model, "system", messages, &[], format)?,
            ] {
                let wire = payload["messages"].as_array().unwrap();
                assert_eq!(wire.len(), 6);
                for (i, id) in ids.iter().enumerate() {
                    assert_eq!(wire[2]["tool_calls"][i]["id"], id.as_str());
                    assert_eq!(wire[3 + i]["tool_call_id"], id.as_str());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn unsigned_chat_call_ids_preserve_collisions_and_provider_blocks() -> anyhow::Result<()> {
        let function = json!({"name":"inspect","arguments":"{}"});
        let mut response = json!({"choices":[{"message":{
            "tool_calls":[{"id":"same","function":function},{"id":"same","function":function}]
        }}]});
        for decode in [
            super::openai::response_to_message,
            super::databricks::response_to_message,
        ] {
            let reply = decode(&response)?;
            for item in reply.content {
                assert_eq!(item.as_tool_request().unwrap().id, "same");
            }
        }
        let message = &mut response["choices"][0]["message"];
        message["tool_calls"] = json!([{"function":function}]);
        message["content"] = json!([{"type":"reasoning","summary":[
            {"type":"summary_text","text":"summary","signature":"signed"}
        ]}]);
        for decode in [
            super::openai::response_to_message,
            super::databricks::response_to_message,
        ] {
            let reply = decode(&response)?;
            let call = reply.content.last().unwrap().as_tool_request().unwrap();
            assert!(call.id.is_empty());
        }
        Ok(())
    }

    #[test]
    fn unsigned_chat_call_arguments_reject_explicit_non_objects() -> anyhow::Result<()> {
        for arguments in [
            json!(null),
            json!(false),
            json!(7),
            json!([]),
            json!("null"),
            json!("false"),
            json!("7"),
            json!("[]"),
            json!(r#""text""#),
            json!(r#"{"private_marker":"#),
        ] {
            let response = json!({"choices":[{"message":{"tool_calls":[
                {"id":"keep","function":{"name":"inspect","arguments":arguments}}
            ]}}]});
            for decode in [
                super::openai::response_to_message,
                super::databricks::response_to_message,
            ] {
                let reply = decode(&response)?;
                let call = reply.content[0].as_tool_request().unwrap();
                assert_eq!(call.id, "keep");
                let error = call.tool_call.as_ref().unwrap_err();
                assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
                assert!(!error.message.contains("private_marker"));
            }
        }
        Ok(())
    }

    #[test]
    fn unsigned_chat_call_arguments_preserve_objects_and_parameterless_calls() -> anyhow::Result<()>
    {
        let response = json!({"choices":[{"message":{"tool_calls":[
            {"id":"empty","function":{"name":"list","arguments":""}},
            {"id":"omitted","function":{"name":"list"}},
            {"id":"inline","function":{"name":"inspect","arguments":{"value":5}}},
            {"id":"encoded","function":{"name":"inspect","arguments":r#"{"value":5}"#}},
            {"id":"newline","function":{"name":"inspect","arguments":"{\"value\":\"a\nb\"}"}}
        ]}}]});
        for decode in [
            super::openai::response_to_message,
            super::databricks::response_to_message,
        ] {
            let reply = decode(&response)?;
            let args: Vec<_> = reply
                .content
                .iter()
                .map(|item| {
                    let call = item.as_tool_request().unwrap().tool_call.as_ref().unwrap();
                    json!(call.arguments)
                })
                .collect();
            assert_eq!(
                args,
                [
                    json!({}),
                    json!({}),
                    json!({"value":5}),
                    json!({"value":5}),
                    json!({"value":"a\nb"})
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn unsigned_chat_call_failed_finishes_withhold_calls() -> anyhow::Result<()> {
        for finish in ["length", "error", "unknown"] {
            let response = json!({"choices":[{"finish_reason":finish,"message":{
                "content":"Partial text","tool_calls":[
                    {"id":"explicit","function":{"name":"inspect","arguments":{"value":5}}}
                ]
            }}]});
            for decode in [
                super::openai::response_to_message,
                super::databricks::response_to_message,
            ] {
                let reply = decode(&response)?;
                assert_eq!(reply.as_concat_text(), "Partial text");
                assert!(reply
                    .content
                    .iter()
                    .all(|part| part.as_tool_request().is_none()));
            }
        }
        Ok(())
    }

    #[test]
    fn unsigned_chat_call_filtered_finishes_are_nonrecoverable() {
        use crate::providers::errors::{ProviderError, ProviderErrorKind};

        for finish in ["content_filter", "guardrail_intervened"] {
            let response = json!({"choices":[{"finish_reason":finish,"message":{
                "tool_calls":[{"id":"explicit","function":{"name":"inspect","arguments":{"value":5}}}]
            }}]});
            for decode in [
                super::openai::response_to_message,
                super::databricks::response_to_message,
            ] {
                let error = ProviderError::from(decode(&response).unwrap_err());
                assert_eq!(error.kind(), ProviderErrorKind::Policy);
                assert!(!crate::providers::retry::should_retry(&error));
                assert!(!crate::agents::mistakes::is_recoverable(&error));
            }
        }
    }
    /// A stored chat with blank text blocks in it: whitespace before a tool
    /// call, an empty model turn, and a whitespace block ahead of the person's
    /// words. Every format must leave each blank block out, so a chat stored
    /// this way goes on with its next message.
    mod blank_text {
        use crate::conversation::message::{Message, MessageContent};
        use crate::model::ModelConfig;
        use crate::providers::formats;
        use crate::providers::utils::ImageFormat;
        use rmcp::model::{object, CallToolRequestParams, CallToolResult, Content};
        use serde_json::{json, Value};

        const NEXT: &str = "Say hi in three words.";

        fn stored() -> Vec<Message> {
            vec![
                Message::user().with_text("Which assay should I run first?"),
                Message::assistant().with_text("   ").with_tool_request(
                    "call-1",
                    Ok(CallToolRequestParams {
                        task: None,
                        name: "a2ui__present_surface".into(),
                        arguments: Some(object(json!({"wait": true}))),
                        meta: None,
                    }),
                ),
                Message::user().with_tool_response(
                    "call-1",
                    Ok(CallToolResult {
                        content: vec![Content::text("ATAC-seq")],
                        structured_content: None,
                        is_error: Some(false),
                        meta: None,
                    }),
                ),
                // An empty model turn.
                Message::assistant().with_text(""),
                Message::user().with_text("\n\t ").with_text(NEXT),
            ]
        }

        /// Every text the request carries, wherever the format puts it: a
        /// `text` field, or a message's `content` string (not a tool result's,
        /// and not the empty string some formats send beside tool calls).
        fn texts(value: &Value, found: &mut Vec<String>) {
            match value {
                Value::Object(map) => {
                    if let Some(Value::String(text)) = map.get("text") {
                        found.push(text.clone());
                    }
                    if let Some(Value::String(content)) = map.get("content") {
                        let is_tool = map.get("role").and_then(Value::as_str) == Some("tool")
                            || map.get("type").and_then(Value::as_str) == Some("tool_result");
                        let beside_calls = map
                            .get("tool_calls")
                            .and_then(Value::as_array)
                            .is_some_and(|calls| !calls.is_empty());
                        let not_a_text = is_tool || (beside_calls && content.is_empty());
                        if !not_a_text {
                            found.push(content.clone());
                        }
                    }
                    if let Some(parts) = map.get("parts") {
                        assert!(
                            parts.as_array().is_some_and(|parts| !parts.is_empty()),
                            "a turn with no parts: {value}"
                        );
                    }
                    map.values().for_each(|value| texts(value, found));
                }
                Value::Array(items) => items.iter().for_each(|item| texts(item, found)),
                _ => {}
            }
        }

        fn assert_no_blank_text(format: &str, request: Value) {
            let mut found = Vec::new();
            texts(&request, &mut found);
            for text in &found {
                assert!(
                    !formats::is_blank_text(text),
                    "{format} sends a blank text block: {request}"
                );
                assert_eq!(
                    text.trim(),
                    text,
                    "{format} joined a blank block into a text: {request}"
                );
            }
            assert!(
                found.iter().any(|text| text == NEXT),
                "{format} still sends the person's words: {request}"
            );
        }

        #[test]
        fn every_format_leaves_out_a_blank_text_block() {
            let messages = stored();
            assert_no_blank_text(
                "anthropic",
                json!(formats::anthropic::format_messages(&messages)),
            );
            assert_no_blank_text(
                "openai",
                json!(formats::openai::format_messages(
                    &messages,
                    &ImageFormat::OpenAi
                )),
            );
            assert_no_blank_text(
                "openai responses",
                formats::openai_responses::create_responses_request(
                    &ModelConfig::new_or_fail("gpt-5.5"),
                    "system",
                    &messages,
                    &[],
                )
                .unwrap(),
            );
            assert_no_blank_text("google", json!(formats::google::format_messages(&messages)));
            assert_no_blank_text(
                "databricks",
                formats::databricks::create_request(
                    &ModelConfig::new_or_fail("databricks-meta-llama-3-3-70b-instruct"),
                    "system",
                    &messages,
                    &[],
                    &ImageFormat::OpenAi,
                )
                .unwrap(),
            );
            assert_no_blank_text(
                "snowflake",
                json!(formats::snowflake::format_messages(&messages)),
            );
            for calls_without_text in [false, true] {
                assert_no_blank_text(
                    "ollama",
                    json!(formats::ollama::format_messages(
                        &messages,
                        false,
                        calls_without_text
                    )),
                );
            }
        }

        /// Bedrock refuses a blank `Text` block, and Converse requires the
        /// roles to alternate, so the empty model turn is left out and the two
        /// user turns it separated are joined.
        #[cfg(feature = "aws-providers")]
        #[test]
        fn bedrock_leaves_out_a_blank_text_block() {
            use aws_sdk_bedrockruntime::types as bedrock;
            for model in [
                "us.anthropic.claude-opus-5-5",
                "us.anthropic.claude-sonnet-4-6",
                "amazon.nova-pro-v1:0",
            ] {
                let sent = formats::bedrock::to_bedrock_messages(model, &stored()).unwrap();
                let roles: Vec<_> = sent.iter().map(|m| m.role().clone()).collect();
                assert_eq!(
                    roles,
                    [
                        bedrock::ConversationRole::User,
                        bedrock::ConversationRole::Assistant,
                        bedrock::ConversationRole::User,
                    ],
                    "{model}"
                );
                for message in &sent {
                    assert!(!message.content().is_empty(), "{model}");
                    for block in message.content() {
                        if let bedrock::ContentBlock::Text(text) = block {
                            assert!(!formats::is_blank_text(text), "{model}: {sent:?}");
                        }
                    }
                }
                assert!(
                    matches!(sent[2].content().last(), Some(bedrock::ContentBlock::Text(text)) if text == NEXT),
                    "{model}: {sent:?}"
                );
            }
        }

        #[test]
        fn a_card_or_blank_text_is_never_sent() {
            assert!(formats::is_never_sent(&MessageContent::text("")));
            assert!(formats::is_never_sent(&MessageContent::text(" \n\t")));
            assert!(!formats::is_never_sent(&MessageContent::text(" a ")));
            assert!(formats::is_never_sent(
                &MessageContent::action_required_elicitation_response("q", json!(null))
            ));
        }

        const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";

        /// Two tool results with blank text inside them: one beside an image
        /// and real words, and one that holds only blank text.
        fn blank_inside_tool_results() -> Vec<Message> {
            let call = |id: &str| {
                Message::assistant().with_tool_request(
                    id,
                    Ok(CallToolRequestParams {
                        task: None,
                        name: "developer__screen".into(),
                        arguments: Some(object(json!({}))),
                        meta: None,
                    }),
                )
            };
            let result = |id: &str, content: Vec<Content>| {
                Message::user().with_tool_response(
                    id,
                    Ok(CallToolResult {
                        content,
                        structured_content: None,
                        is_error: Some(false),
                        meta: None,
                    }),
                )
            };
            vec![
                Message::user().with_text("Show me the screen."),
                call("call-1"),
                result(
                    "call-1",
                    vec![
                        Content::text(""),
                        Content::image(PIXEL, "image/png"),
                        Content::text(" \n\t"),
                        Content::text("ATAC-seq"),
                    ],
                ),
                call("call-2"),
                result("call-2", vec![Content::text("   ")]),
                Message::user().with_text(NEXT),
            ]
        }

        /// A blank text block inside a tool result is refused as one anywhere
        /// else is. Anthropic sends a tool result that carries an image as a
        /// list of blocks, and leaves the blank ones out of it.
        #[test]
        fn anthropic_leaves_out_a_blank_text_block_inside_a_tool_result() {
            let sent = json!(formats::anthropic::format_messages(
                &blank_inside_tool_results()
            ));
            let mut found = Vec::new();
            texts(&sent, &mut found);
            for text in &found {
                assert!(!formats::is_blank_text(text), "{sent}");
            }
            assert!(found.iter().any(|text| text == "ATAC-seq"), "{sent}");
        }

        /// Bedrock sends every tool result as a list of blocks. Blank text is
        /// left out of it, and a result left with nothing says so in words
        /// rather than going out empty.
        #[cfg(feature = "aws-providers")]
        #[test]
        fn bedrock_leaves_out_a_blank_text_block_inside_a_tool_result() {
            use aws_sdk_bedrockruntime::types as bedrock;
            let sent = formats::bedrock::to_bedrock_messages(
                "us.anthropic.claude-opus-5-5",
                &blank_inside_tool_results(),
            )
            .unwrap();
            let results: Vec<&bedrock::ToolResultBlock> = sent
                .iter()
                .flat_map(|message| message.content())
                .filter_map(|block| match block {
                    bedrock::ContentBlock::ToolResult(result) => Some(result),
                    _ => None,
                })
                .collect();
            assert_eq!(results.len(), 2, "{sent:?}");
            let texts = |result: &bedrock::ToolResultBlock| -> Vec<String> {
                result
                    .content()
                    .iter()
                    .filter_map(|block| block.as_text().ok().cloned())
                    .collect()
            };
            for result in results.iter().copied() {
                assert!(!result.content().is_empty(), "{sent:?}");
                for text in texts(result) {
                    assert!(!formats::is_blank_text(&text), "{sent:?}");
                }
            }
            assert_eq!(texts(results[0]), ["ATAC-seq"]);
            assert!(results[0]
                .content()
                .iter()
                .any(|block| matches!(block, bedrock::ToolResultContentBlock::Image(_))));
            assert_eq!(
                texts(results[1]),
                [formats::bedrock::TOOL_RESULT_WITH_NOTHING_TO_READ]
            );
        }
    }

    #[test]
    fn a_tool_error_reads_as_its_own_sentence() {
        let sentence = "This chat is running on a public model, so it cannot delegate to a \
                        private one.";
        let refused = ErrorData::new(ErrorCode::INVALID_PARAMS, sentence.to_string(), None);
        assert_eq!(tool_error_text(&refused), sentence);
        assert!(
            refused.to_string().starts_with("-32602: "),
            "Display still carries the code"
        );

        let tagged = ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            "Could not interpret tool use parameters".to_string(),
            Some(json!({"biorouterToolCallFailure": "invalid_arguments"})),
        );
        assert_eq!(
            tool_error_text(&tagged),
            "Could not interpret tool use parameters"
        );
    }

    #[test]
    fn an_empty_tool_error_still_says_something() {
        for empty in ["", "   ", "\n"] {
            let error = ErrorData::new(ErrorCode::INTERNAL_ERROR, empty.to_string(), None);
            assert_eq!(
                tool_error_text(&error),
                "The tool call failed without saying why."
            );
        }
    }
}
