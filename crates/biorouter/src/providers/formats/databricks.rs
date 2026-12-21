use crate::conversation::has_google_native_replay_content;
use crate::conversation::message::{Message, MessageContent};
use crate::model::ModelConfig;
use crate::providers::formats::anthropic as anthropic_format;
use crate::providers::formats::audience;
use crate::providers::formats::google as gemini_schema;
use crate::providers::formats::openai as openai_format;
use crate::providers::utils::{
    convert_image, implicit_image_path, is_valid_function_name, load_image_file, safely_parse_json,
    sanitize_function_name, ImageFormat,
};
use anyhow::{anyhow, Error};
use rmcp::model::{
    object, AnnotateAble, CallToolRequestParams, Content, ErrorCode, ErrorData, RawContent,
    ResourceContents, Role, Tool,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::borrow::Cow;

#[derive(Serialize)]
struct DatabricksMessage {
    content: Value,
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

fn format_text_content(
    message: &Message,
    text: &str,
    image_format: &ImageFormat,
) -> (Vec<Value>, bool) {
    let mut items = vec![json!({"type": "text", "text": text})];
    let has_image = if let Some(path) = implicit_image_path(message, text) {
        if let Ok(image) = load_image_file(path) {
            items.push(convert_image(&image, image_format));
        }
        true
    } else {
        false
    };
    (items, has_image)
}

fn format_tool_response(
    response: &crate::conversation::message::ToolResponse,
    image_format: &ImageFormat,
) -> Vec<DatabricksMessage> {
    let mut result = Vec::new();

    match &response.tool_result {
        Ok(call_result) => {
            let abridged: Vec<_> = call_result
                .content
                .iter()
                // Send only what the tool addressed to the model.
                .filter(|c| audience::is_for_model(c))
                .map(|c| c.raw.clone())
                .collect();

            let mut tool_content = Vec::new();
            let mut image_messages = Vec::new();

            for content in abridged {
                match content {
                    RawContent::Image(image) => {
                        tool_content.push(Content::text(
                            "This tool result included an image that is uploaded in the next message.",
                        ));
                        image_messages.push(DatabricksMessage {
                            role: "user".to_string(),
                            content: [convert_image(&image.no_annotation(), image_format)].into(),
                            tool_calls: None,
                            tool_call_id: None,
                        });
                    }
                    RawContent::Resource(resource) => {
                        let text = match &resource.resource {
                            ResourceContents::TextResourceContents { text, .. } => text.clone(),
                            _ => String::new(),
                        };
                        tool_content.push(Content::text(text));
                    }
                    _ => tool_content.push(content.no_annotation()),
                }
            }

            let tool_response_content: Value = json!(tool_content
                .iter()
                .filter_map(|c| c.as_text().map(|t| t.text.clone()))
                .collect::<Vec<String>>()
                .join(" "));

            result.push(DatabricksMessage {
                content: tool_response_content,
                role: "tool".to_string(),
                tool_call_id: Some(response.id.clone()),
                tool_calls: None,
            });
            result.extend(image_messages);
        }
        Err(e) => {
            result.push(DatabricksMessage {
                role: "tool".to_string(),
                content: format!(
                    "The tool call returned the following error:\n{}",
                    super::tool_error_text(e)
                )
                .into(),
                tool_call_id: Some(response.id.clone()),
                tool_calls: None,
            });
        }
    }

    result
}

/// Convert internal Message format to Databricks' API message specification
///   Databricks is mostly OpenAI compatible, but has some differences (reasoning type, etc)
///   some openai compatible endpoints use the anthropic image spec at the content level
///   even though the message structure is otherwise following openai, the enum switches this
#[allow(clippy::too_many_lines)]
fn format_messages(messages: &[Message], image_format: &ImageFormat) -> Vec<DatabricksMessage> {
    let mut result = Vec::new();
    for message in messages.iter().filter(|m| m.is_agent_visible()) {
        let google_native = has_google_native_replay_content(message);
        let mut converted = DatabricksMessage {
            content: Value::Null,
            role: match message.role {
                Role::User => "user".to_string(),
                Role::Assistant => "assistant".to_string(),
            },
            tool_calls: None,
            tool_call_id: None,
        };

        let mut content_array = Vec::new();
        let mut has_tool_calls = false;
        let mut has_multiple_content = false;

        for content in &message.content {
            match content {
                MessageContent::Text(text) => {
                    if !super::is_blank_text(&text.text) {
                        let (items, multi) = format_text_content(message, &text.text, image_format);
                        content_array.extend(items);
                        has_multiple_content |= multi;
                    }
                }
                MessageContent::Thinking(_) | MessageContent::RedactedThinking(_)
                    if google_native => {}
                MessageContent::Thinking(content) => {
                    has_multiple_content = true;
                    content_array.push(json!({
                        "type": "reasoning",
                        "summary": [{
                            "type": "summary_text",
                            "text": content.thinking,
                            "signature": content.signature
                        }]
                    }));
                }
                MessageContent::RedactedThinking(content) => {
                    has_multiple_content = true;
                    content_array.push(json!({
                        "type": "reasoning",
                        "summary": [{"type": "summary_encrypted_text", "data": content.data}]
                    }));
                }
                MessageContent::ToolRequest(request) => {
                    has_tool_calls = true;
                    match &request.tool_call {
                        Ok(tool_call) => {
                            let sanitized_name = sanitize_function_name(&tool_call.name);
                            let arguments_str = tool_call
                                .arguments
                                .as_ref()
                                .map(|args| {
                                    serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string())
                                })
                                .unwrap_or_else(|| "{}".to_string());

                            converted.tool_calls.get_or_insert_default().push(json!({
                                "id": request.id,
                                "type": "function",
                                "function": {"name": sanitized_name, "arguments": arguments_str}
                            }));
                        }
                        Err(e) => {
                            let text = format!("Error: {}", super::tool_error_text(e));
                            content_array.push(json!({"type": "text", "text": text}));
                        }
                    }
                }
                MessageContent::ToolResponse(response) => {
                    result.extend(format_tool_response(response, image_format));
                }
                MessageContent::Image(image) => {
                    content_array.push(convert_image(image, image_format));
                }
                MessageContent::FrontendToolRequest(req) => {
                    let text = match &req.tool_call {
                        Ok(tool_call) => format!(
                            "Frontend tool request: {} ({})",
                            tool_call.name,
                            serde_json::to_string_pretty(&tool_call.arguments).unwrap()
                        ),
                        Err(e) => {
                            format!("Frontend tool request error: {}", super::tool_error_text(e))
                        }
                    };
                    content_array.push(json!({"type": "text", "text": text}));
                }
                MessageContent::SystemNotification(_)
                | MessageContent::ToolConfirmationRequest(_)
                | MessageContent::ActionRequired(_) => {}
            }
        }

        if !content_array.is_empty() {
            converted.content = if content_array.len() == 1
                && !has_multiple_content
                && content_array[0]["type"] == "text"
            {
                json!(content_array[0]["text"])
            } else {
                json!(content_array)
            };
        }

        if !content_array.is_empty() || has_tool_calls {
            result.push(converted);
        }
    }

    result
}

pub fn format_tools(tools: &[Tool], model_name: &str) -> anyhow::Result<Vec<Value>> {
    let mut tool_names = std::collections::HashSet::new();
    let mut result = Vec::new();

    let is_gemini = model_name.contains("gemini");

    for tool in tools {
        if !tool_names.insert(&tool.name) {
            return Err(anyhow!("Duplicate tool name: {}", tool.name));
        }

        let parameters = if is_gemini {
            gemini_schema::process_map(tool.input_schema.as_ref(), None)
        } else {
            json!(tool.input_schema)
        };

        result.push(json!({
            "type": "function",
            "function": {
                "name": tool.name,
                "description": tool.description,
                "parameters": parameters,
            }
        }));
    }

    Ok(result)
}

/// Convert Databricks' API response to internal Message format
#[allow(clippy::too_many_lines)]
pub fn response_to_message(response: &Value) -> anyhow::Result<Message> {
    let original = &response["choices"][0]["message"];
    let mut content = Vec::new();

    // Handle array-based content
    if let Some(content_array) = original.get("content").and_then(|c| c.as_array()) {
        for content_item in content_array {
            match content_item.get("type").and_then(|t| t.as_str()) {
                Some("text") => {
                    if let Some(text) = content_item.get("text").and_then(|t| t.as_str()) {
                        content.push(MessageContent::text(text));
                    }
                }
                Some("reasoning") => {
                    if let Some(summary_array) =
                        content_item.get("summary").and_then(|s| s.as_array())
                    {
                        for summary in summary_array {
                            match summary.get("type").and_then(|t| t.as_str()) {
                                Some("summary_text") => {
                                    let text = summary
                                        .get("text")
                                        .and_then(|t| t.as_str())
                                        .unwrap_or_default();
                                    let signature = summary
                                        .get("signature")
                                        .and_then(|s| s.as_str())
                                        .unwrap_or_default();
                                    content.push(MessageContent::thinking(text, signature));
                                }
                                Some("summary_encrypted_text") => {
                                    if let Some(data) = summary.get("data").and_then(|d| d.as_str())
                                    {
                                        content.push(MessageContent::redacted_thinking(data));
                                    }
                                }
                                _ => continue,
                            }
                        }
                    }
                }
                _ => continue,
            }
        }
    } else if let Some(text) = original.get("content").and_then(|t| t.as_str()) {
        // Handle legacy single string content
        content.push(MessageContent::text(text));
    }

    // Handle tool calls
    if let Some(tool_calls) = original.get("tool_calls") {
        if let Some(tool_calls_array) = tool_calls.as_array() {
            for tool_call in tool_calls_array {
                let id = tool_call["id"].as_str().unwrap_or_default().to_string();
                let function_name = tool_call["function"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();

                // Get the raw arguments string from the LLM.
                let arguments_str = tool_call["function"]["arguments"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();

                // If arguments_str is empty, default to an empty JSON object string.
                let arguments_str = if arguments_str.is_empty() {
                    "{}".to_string()
                } else {
                    arguments_str
                };

                if !is_valid_function_name(&function_name) {
                    let error = ErrorData {
                        code: ErrorCode::INVALID_REQUEST,
                        message: Cow::from(format!(
                            "The provided function name '{}' had invalid characters, it must match this regex [a-zA-Z0-9_-]+",
                            function_name
                        )),
                        data: None,
                    };
                    content.push(MessageContent::tool_request(id, Err(error)));
                } else {
                    match safely_parse_json(&arguments_str) {
                        Ok(params) => {
                            content.push(MessageContent::tool_request(
                                id,
                                Ok(CallToolRequestParams {
                                    task: None,
                                    name: function_name.into(),
                                    arguments: Some(object(params)),
                                    meta: None,
                                }),
                            ));
                        }
                        Err(e) => {
                            let error = ErrorData {
                                code: ErrorCode::INVALID_PARAMS,
                                message: Cow::from(format!(
                                    "Could not interpret tool use parameters for id {}: {}. Raw arguments: '{}'",
                                    id, e, arguments_str
                                )),
                                data: None,
                            };
                            content.push(MessageContent::tool_request(id, Err(error)));
                        }
                    }
                }
            }
        }
    }

    Ok(Message::new(
        Role::Assistant,
        chrono::Utc::now().timestamp(),
        content,
    ))
}

/// Check if the model name indicates a Claude/Anthropic model that supports cache control.
fn is_claude_model(model_name: &str) -> bool {
    model_name.contains("claude")
}

/// The upstream model id behind a serving-endpoint name, lower-cased: the
/// `databricks-` prefix of a Databricks-hosted pay-per-token endpoint
/// (`databricks-gpt-5-5`) or the `biorouter-` prefix of an endpoint an
/// operator named after this app, removed.
fn upstream_model_id(model_name: &str) -> String {
    let lower = model_name.to_ascii_lowercase();
    lower
        .strip_prefix("databricks-")
        .or_else(|| lower.strip_prefix("biorouter-"))
        .unwrap_or(&lower)
        .to_string()
}

/// OpenAI reasoning models: o1, o3, and every GPT-5.x and GPT-6 model, under
/// any of the endpoint spellings above. They always reason, take
/// `reasoning_effort`, and reject a custom `temperature` — Databricks lists
/// every GPT-5.x and GPT-6 endpoint as "Reasoning only" (query-reason-models,
/// read 2026-09-25).
///
/// This used to test `starts_with("gpt-5")` on the raw endpoint name, which
/// no Databricks-hosted endpoint satisfies (they are all `databricks-gpt-…`)
/// and which knew nothing of GPT-6, so every GPT endpoint in the catalog was
/// sent a user-set temperature and no reasoning effort.
fn is_openai_reasoning_model(model_name: &str) -> bool {
    let id = upstream_model_id(model_name);
    id.starts_with("o1")
        || id.starts_with("o3")
        || id.starts_with("gpt-5")
        || id.starts_with("gpt-6")
}

/// Add Anthropic-style cache_control fields to the request payload for Claude models.
/// This enables prompt caching to reduce costs when using Claude via Databricks.
///
/// Cache control is added to:
/// - The system message
/// - The last two user messages (for incremental caching across turns)
/// - The last tool definition (so all tools are cached as a single prefix)
pub fn apply_cache_control_for_claude(payload: &mut Value) {
    if let Some(messages_spec) = payload
        .as_object_mut()
        .and_then(|obj| obj.get_mut("messages"))
        .and_then(|messages| messages.as_array_mut())
    {
        // Add cache_control to the last two user messages for incremental caching.
        // The last message gets cached so future turns can read from it.
        // The second-to-last user message is also cached to read from the previous cache.
        let mut user_count = 0;
        for message in messages_spec.iter_mut().rev() {
            if message.get("role") == Some(&json!("user")) {
                if let Some(content) = message.get_mut("content") {
                    if let Some(content_str) = content.as_str() {
                        *content = json!([{
                            "type": "text",
                            "text": content_str,
                            "cache_control": { "type": "ephemeral" }
                        }]);
                    } else if let Some(content_array) = content.as_array_mut() {
                        // Content is already an array, add cache_control to the last element
                        if let Some(last_content) = content_array.last_mut() {
                            if let Some(obj) = last_content.as_object_mut() {
                                obj.insert(
                                    "cache_control".to_string(),
                                    json!({ "type": "ephemeral" }),
                                );
                            }
                        }
                    }
                }
                user_count += 1;
                if user_count >= 2 {
                    break;
                }
            }
        }

        // Add cache_control to the system message
        if let Some(system_message) = messages_spec
            .iter_mut()
            .find(|msg| msg.get("role") == Some(&json!("system")))
        {
            if let Some(content) = system_message.get_mut("content") {
                if let Some(content_str) = content.as_str() {
                    *system_message = json!({
                        "role": "system",
                        "content": [{
                            "type": "text",
                            "text": content_str,
                            "cache_control": { "type": "ephemeral" }
                        }]
                    });
                }
            }
        }
    }

    // Add cache_control to the last tool definition
    if let Some(tools_spec) = payload
        .as_object_mut()
        .and_then(|obj| obj.get_mut("tools"))
        .and_then(|tools| tools.as_array_mut())
    {
        if let Some(last_tool) = tools_spec.last_mut() {
            if let Some(function) = last_tool.get_mut("function") {
                if let Some(obj) = function.as_object_mut() {
                    obj.insert("cache_control".to_string(), json!({ "type": "ephemeral" }));
                }
            }
        }
    }
}

/// Validates and fixes tool schemas to ensure they have proper parameter structure.
/// If parameters exist, ensures they have properties and required fields, or removes parameters entirely.
pub fn validate_tool_schemas(tools: &mut [Value]) {
    for tool in tools.iter_mut() {
        if let Some(function) = tool.get_mut("function") {
            if let Some(parameters) = function.get_mut("parameters") {
                if parameters.is_object() {
                    ensure_valid_json_schema(parameters);
                }
            }
        }
    }
}

/// Ensures that the given JSON value follows the expected JSON Schema structure.
fn ensure_valid_json_schema(schema: &mut Value) {
    if let Some(params_obj) = schema.as_object_mut() {
        // Check if this is meant to be an object type schema
        let is_object_type = params_obj
            .get("type")
            .and_then(|t| t.as_str())
            .is_none_or(|t| t == "object"); // Default to true if no type is specified

        // Only apply full schema validation to object types
        if is_object_type {
            // Ensure required fields exist with default values
            params_obj.entry("properties").or_insert_with(|| json!({}));
            params_obj.entry("required").or_insert_with(|| json!([]));
            params_obj.entry("type").or_insert_with(|| json!("object"));

            // Recursively validate properties if it exists
            if let Some(properties) = params_obj.get_mut("properties") {
                if let Some(properties_obj) = properties.as_object_mut() {
                    for (_key, prop) in properties_obj.iter_mut() {
                        if prop.is_object()
                            && prop.get("type").and_then(|t| t.as_str()) == Some("object")
                        {
                            ensure_valid_json_schema(prop);
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
pub fn create_request(
    model_config: &ModelConfig,
    system: &str,
    messages: &[Message],
    tools: &[Tool],
    image_format: &ImageFormat,
) -> anyhow::Result<Value, Error> {
    if model_config.model_name.starts_with("o1-mini") {
        return Err(anyhow!(
            "o1-mini model is not currently supported since biorouter uses tool calling and o1-mini does not support it. Please use o1 or o3 models instead."
        ));
    }

    let model_name = model_config.model_name.to_string();
    let is_openai_reasoning_model = is_openai_reasoning_model(&model_name);
    // Can be biorouter- or databricks- prefixed.
    let is_claude_sonnet =
        model_name.contains("claude-3-7-sonnet") || model_name.contains("claude-4-sonnet");

    // No custom sampling for models that reject it: OpenAI reasoning models,
    // and the models that 400 on any non-default `temperature`/`top_p`/`top_k`
    // — Claude 4.7 and later (Anthropic's deprecations page; Databricks repeats
    // it for Sonnet 5, 2026-09-25) and Kimi K3. That second set is the one
    // gate every OpenAI-shaped builder asks, so it is not re-spelled here.
    // `top_p` and `top_k` are never sent from here at all.
    let sends_temperature = !is_openai_reasoning_model
        && !openai_format::model_rejects_sampling_params(&model_config.model_name);
    // A reasoning model's output cap is `max_completion_tokens` in OpenAI's
    // own API, which a directly named or `biorouter-` external-model endpoint
    // passes through. Databricks-hosted endpoints document only `max_tokens` —
    // the chat request reference lists no other cap, and its own GPT-5.1
    // example sends `max_tokens` (api-reference and query-reason-models, read
    // 2026-09-25) — so those keep it.
    let uses_max_completion_tokens = is_openai_reasoning_model
        && !model_config
            .model_name
            .to_ascii_lowercase()
            .starts_with("databricks-");

    // Only extract reasoning effort for OpenAI reasoning models
    let (model_name, reasoning_effort) = if is_openai_reasoning_model {
        let parts: Vec<&str> = model_config.model_name.split('-').collect();
        let last_part = parts.last().unwrap();

        match *last_part {
            "low" | "medium" | "high" => {
                let base_name = parts[..parts.len() - 1].join("-");
                (base_name, Some(last_part.to_string()))
            }
            _ => (
                model_config.model_name.to_string(),
                Some("medium".to_string()),
            ),
        }
    } else {
        // Every other model: the name as is, and no reasoning effort
        (model_config.model_name.to_string(), None)
    };

    let system_message = DatabricksMessage {
        role: "system".to_string(),
        content: system.into(),
        tool_calls: None,
        tool_call_id: None,
    };

    // `format_messages` replays every thinking block with its signature. Claude
    // Opus 5.5 and Fable 5.1 bind a block to the prefix it was produced under,
    // and BioRouter changes that prefix on every request (the per-call MOIM
    // block, the hourly system-prompt timestamp — see
    // `formats::anthropic::uses_preserved_thinking`), so wherever Anthropic
    // enforces the binding (by default for accounts created on or after
    // 2026-08-31) every replayed block is a 400. This request carries no
    // `block_binding` to ask for `drop_block`, so strip them all, as Bedrock
    // and Vertex do; text and tool calls stay.
    //
    // And a Claude model on Databricks never gets an UNSIGNED block: those are
    // another provider's thinking (a local Ollama or Llama Server model earlier
    // in the chat), which `format_messages` would send as a `reasoning` item
    // with an empty signature that Claude refuses. Other Databricks models keep
    // receiving what they always did, including their own unsigned reasoning.
    let stripped;
    let messages = if anthropic_format::uses_preserved_thinking(&model_config.model_name) {
        stripped = anthropic_format::without_replayed_thinking(messages);
        stripped.as_slice()
    } else if anthropic_format::requires_signed_thinking(&model_config.model_name)
        && messages.iter().any(anthropic_format::has_unsigned_thinking)
    {
        stripped = anthropic_format::without_unsigned_thinking(messages);
        stripped.as_slice()
    } else {
        messages
    };

    let messages_spec = format_messages(messages, image_format);
    let mut tools_spec = if !tools.is_empty() {
        format_tools(tools, &model_config.model_name)?
    } else {
        vec![]
    };

    // Validate tool schemas
    validate_tool_schemas(&mut tools_spec);

    let mut messages_array = vec![system_message];
    messages_array.extend(messages_spec);

    let mut payload = json!({
        "model": model_name,
        "messages": messages_array
    });

    if let Some(effort) = reasoning_effort {
        payload
            .as_object_mut()
            .unwrap()
            .insert("reasoning_effort".to_string(), json!(effort));
    }

    if !tools_spec.is_empty() {
        payload
            .as_object_mut()
            .unwrap()
            .insert("tools".to_string(), json!(tools_spec));
    }

    let is_thinking_enabled = std::env::var("CLAUDE_THINKING_ENABLED").is_ok();
    if is_claude_sonnet && is_thinking_enabled {
        // Minimum budget_tokens is 1024
        let budget_tokens = std::env::var("CLAUDE_THINKING_BUDGET")
            .unwrap_or_else(|_| "16000".to_string())
            .parse()
            .unwrap_or(16000);

        // For Claude models with thinking enabled, we need to add max_tokens + budget_tokens
        // Default to 8192 (Claude max output) + budget if not specified
        let max_completion_tokens = model_config.max_tokens.unwrap_or(8192);
        payload.as_object_mut().unwrap().insert(
            "max_tokens".to_string(),
            json!(max_completion_tokens + budget_tokens),
        );

        payload.as_object_mut().unwrap().insert(
            "thinking".to_string(),
            json!({
                "type": "enabled",
                "budget_tokens": budget_tokens
            }),
        );

        payload
            .as_object_mut()
            .unwrap()
            .insert("temperature".to_string(), json!(2));
    } else {
        if sends_temperature {
            if let Some(temp) = model_config.temperature {
                payload
                    .as_object_mut()
                    .unwrap()
                    .insert("temperature".to_string(), json!(temp));
            }
        }

        if let Some(tokens) = model_config.max_tokens {
            let key = if uses_max_completion_tokens {
                "max_completion_tokens"
            } else {
                "max_tokens"
            };
            payload
                .as_object_mut()
                .unwrap()
                .insert(key.to_string(), json!(tokens));
        }
    }

    // Apply cache control for Claude models to enable prompt caching
    if is_claude_model(&model_config.model_name) {
        apply_cache_control_for_claude(&mut payload);
    }

    // Add request_params to the payload (e.g., anthropic_beta for extended context)
    if let Some(params) = &model_config.request_params {
        if let Some(obj) = payload.as_object_mut() {
            for (key, value) in params {
                obj.insert(key.clone(), value.clone());
            }
        }
    }

    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::Message;
    use rmcp::model::CallToolResult;
    use rmcp::object;
    use serde_json::json;

    fn google_native_foreign_fixture(tool_origin: bool) -> Message {
        let mut parts = vec![serde_json::json!({
            "text": "GOOGLE-PRIVATE-THOUGHT",
            "thought": true,
            "thoughtSignature": "GOOGLE-PRIVATE-SIGNATURE"
        })];
        parts.push(if tool_origin {
            serde_json::json!({"functionCall": {"id": "google-native-call", "name": "read", "args": {"path": "synthetic.txt"}}})
        } else {
            serde_json::json!({"text": "visible native answer"})
        });
        let mut message = crate::providers::formats::google::response_to_message_for_model(
            serde_json::json!({"candidates": [{"content": {"role": "model", "parts": parts}}]}),
            "gemini-4-hydrogen",
        )
        .unwrap();
        if tool_origin {
            message = message.with_text("visible native answer");
        }
        message.with_redacted_thinking("R09PR0xFLVJFREFDVEVE")
    }

    fn google_native_foreign_signed_control() -> Message {
        let mut message = Message::assistant()
            .with_text("visible signed control")
            .with_thinking("OWN-SIGNED-THOUGHT", "OWN-SIGNED-SIGNATURE")
            .with_redacted_thinking("T1dOLVJFREFDVEVE");
        if let MessageContent::Text(text) = &mut message.content[0] {
            text.meta = Some(rmcp::model::Meta(
                serde_json::json!({
                    "mistral_content_provider": "mistral",
                    "mistral_content": [{"type": "text", "text": "visible signed control"}]
                })
                .as_object()
                .unwrap()
                .clone(),
            ));
        }
        message
    }

    #[test]
    fn google_native_foreign_databricks_omits_native_reasoning() {
        for tool_origin in [false, true] {
            let message = google_native_foreign_fixture(tool_origin);
            let before = message.clone();
            let serialized = serde_json::to_string(&format_messages(
                std::slice::from_ref(&message),
                &ImageFormat::OpenAi,
            ))
            .unwrap();

            assert!(serialized.contains("visible native answer"));
            assert!(!serialized.contains("GOOGLE-PRIVATE-THOUGHT"));
            assert!(!serialized.contains("GOOGLE-PRIVATE-SIGNATURE"));
            assert!(!serialized.contains("R09PR0xFLVJFREFDVEVE"));

            assert_eq!(
                message, before,
                "outbound projection must not mutate durable history"
            );
        }
    }

    #[test]
    fn google_native_foreign_databricks_keeps_non_google_signed_reasoning() {
        let serialized = serde_json::to_string(&format_messages(
            &[google_native_foreign_signed_control()],
            &ImageFormat::OpenAi,
        ))
        .unwrap();
        assert!(serialized.contains("OWN-SIGNED-THOUGHT"));
        assert!(serialized.contains("OWN-SIGNED-SIGNATURE"));
        assert!(serialized.contains("T1dOLVJFREFDVEVE"));
    }

    const OPENAI_TOOL_USE_RESPONSE: &str = r#"{
        "choices": [{
            "role": "assistant",
            "message": {
                "tool_calls": [{
                    "id": "1",
                    "function": {
                        "name": "example_fn",
                        "arguments": "{\"param\": \"value\"}"
                    }
                }]
            }
        }],
        "usage": {
            "input_tokens": 10,
            "output_tokens": 25,
            "total_tokens": 35
        }
    }"#;

    #[test]
    fn test_format_messages() -> anyhow::Result<()> {
        let message = Message::user().with_text("Hello");
        let spec = format_messages(&[message], &ImageFormat::OpenAi);

        assert_eq!(spec.len(), 1);
        assert_eq!(spec[0].role, "user");
        assert_eq!(spec[0].content, "Hello");
        Ok(())
    }

    #[test]
    fn test_format_tools() -> anyhow::Result<()> {
        let tool = Tool::new(
            "test_tool",
            "A test tool",
            object!({
                "$schema": "http://json-schema.org/draft-07/schema#",
                "type": "object",
                "properties": {
                    "input": {
                        "type": "string",
                        "description": "Test parameter"
                    }
                },
                "required": ["input"]
            }),
        );

        let spec = format_tools(std::slice::from_ref(&tool), "gpt-4o")?;
        assert_eq!(
            spec[0]["function"]["parameters"]["$schema"],
            "http://json-schema.org/draft-07/schema#"
        );

        let spec = format_tools(std::slice::from_ref(&tool), "gemini-2-5-flash")?;
        assert!(spec[0]["function"]["parameters"].get("$schema").is_none());
        assert_eq!(spec[0]["function"]["parameters"]["type"], "object");

        let spec = format_tools(&[tool], "databricks-gemini-3-pro")?;
        assert!(spec[0]["function"]["parameters"].get("$schema").is_none());
        assert_eq!(spec[0]["function"]["parameters"]["type"], "object");

        Ok(())
    }

    #[test]
    fn test_format_messages_complex() -> anyhow::Result<()> {
        let mut messages = vec![
            Message::assistant().with_text("Hello!"),
            Message::user().with_text("How are you?"),
            Message::assistant().with_tool_request(
                "tool1",
                Ok(CallToolRequestParams {
                    task: None,
                    name: "example".into(),
                    arguments: Some(object!({"param1": "value1"})),
                    meta: None,
                }),
            ),
        ];

        let tool_id = if let MessageContent::ToolRequest(request) = &messages[2].content[0] {
            &request.id
        } else {
            panic!("should be tool request");
        };

        messages.push(Message::user().with_tool_response(
            tool_id,
            Ok(CallToolResult {
                content: vec![Content::text("Result")],
                structured_content: None,
                is_error: Some(false),
                meta: None,
            }),
        ));

        let as_value =
            serde_json::to_value(format_messages(&messages, &ImageFormat::OpenAi)).unwrap();
        let spec = as_value.as_array().unwrap();

        assert_eq!(spec.len(), 4);
        assert_eq!(spec[0]["role"], "assistant");
        assert_eq!(spec[0]["content"], "Hello!");
        assert_eq!(spec[1]["role"], "user");
        assert_eq!(spec[1]["content"], "How are you?");
        assert_eq!(spec[2]["role"], "assistant");
        assert!(spec[2]["tool_calls"].is_array());
        assert_eq!(spec[3]["role"], "tool");
        assert_eq!(spec[3]["content"], "Result");
        assert_eq!(spec[3]["tool_call_id"], spec[2]["tool_calls"][0]["id"]);

        Ok(())
    }

    #[test]
    fn test_format_messages_multiple_content() -> anyhow::Result<()> {
        let mut messages = vec![Message::assistant().with_tool_request(
            "tool1",
            Ok(CallToolRequestParams {
                task: None,
                name: "example".into(),
                arguments: Some(object!({"param1": "value1"})),
                meta: None,
            }),
        )];

        let tool_id = if let MessageContent::ToolRequest(request) = &messages[0].content[0] {
            &request.id
        } else {
            panic!("should be tool request");
        };

        messages.push(Message::user().with_tool_response(
            tool_id,
            Ok(CallToolResult {
                content: vec![Content::text("Result")],
                structured_content: None,
                is_error: Some(false),
                meta: None,
            }),
        ));

        let as_value =
            serde_json::to_value(format_messages(&messages, &ImageFormat::OpenAi)).unwrap();
        let spec = as_value.as_array().unwrap();

        assert_eq!(spec.len(), 2);
        assert_eq!(spec[0]["role"], "assistant");
        assert!(spec[0]["tool_calls"].is_array());
        assert_eq!(spec[1]["role"], "tool");
        assert_eq!(spec[1]["content"], "Result");
        assert_eq!(spec[1]["tool_call_id"], spec[0]["tool_calls"][0]["id"]);

        Ok(())
    }

    /// Every audience case, through the real Databricks formatter.
    ///
    /// Same fixture and same expectation as the OpenAI, Google and Bedrock
    /// tests, because the four now share one predicate.
    #[test]
    fn tool_result_blocks_reach_the_model_by_audience() {
        let message = Message::user().with_tool_response(
            "call-1",
            Ok(CallToolResult {
                content: crate::providers::formats::audience::every_audience_case(),
                structured_content: None,
                is_error: Some(false),
                meta: None,
            }),
        );

        let spec = format_messages(&[message], &ImageFormat::OpenAi);
        let sent = spec[0].content.as_str().expect("tool content is a string");

        assert_eq!(
            sent,
            crate::providers::formats::audience::MODEL_VISIBLE.join(" "),
            "the Databricks tool message must carry exactly the model-addressed blocks"
        );
        for withheld in crate::providers::formats::audience::MODEL_HIDDEN {
            assert!(!sent.contains(withheld), "{withheld} reached the model");
        }
    }

    #[test]
    fn test_format_tools_duplicate() -> anyhow::Result<()> {
        let tool1 = Tool::new(
            "test_tool",
            "Test tool",
            object!({
                "type": "object",
                "properties": {
                    "input": {
                        "type": "string",
                        "description": "Test parameter"
                    }
                },
                "required": ["input"]
            }),
        );

        let tool2 = Tool::new(
            "test_tool",
            "Test tool",
            object!({
                "type": "object",
                "properties": {
                    "input": {
                        "type": "string",
                        "description": "Test parameter"
                    }
                },
                "required": ["input"]
            }),
        );

        let result = format_tools(&[tool1, tool2], "gpt-4o");
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Duplicate tool name"));

        Ok(())
    }

    #[test]
    fn test_format_messages_with_image_path() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let png_path = temp_dir.path().join("test.png");
        let png_data = [
            0x89, 0x50, 0x4E, 0x47, // PNG magic number
            0x0D, 0x0A, 0x1A, 0x0A, // PNG header
            0x00, 0x00, 0x00, 0x0D, // Rest of fake PNG data
        ];
        std::fs::write(&png_path, png_data)?;
        let png_path_str = png_path.to_str().unwrap();

        // Create message with image path
        let message = Message::user().with_text(format!("Here is an image: {}", png_path_str));
        let as_value = serde_json::to_value(format_messages(
            std::slice::from_ref(&message),
            &ImageFormat::OpenAi,
        ))?;
        let spec = as_value.as_array().unwrap();

        let record = message
            .with_text(" \n")
            .with_harness_provenance(crate::conversation::message::ProvenanceKind::HarnessRecovery);
        let recovered = format_messages(&[record], &ImageFormat::OpenAi);
        assert_eq!(recovered.len(), 1);
        assert_eq!(
            recovered[0].content,
            format!("Here is an image: {png_path_str}")
        );

        assert_eq!(spec.len(), 1);
        assert_eq!(spec[0]["role"], "user");

        // Content should be an array with text and image
        let content = spec[0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "text");
        assert!(content[0]["text"].as_str().unwrap().contains(png_path_str));
        assert_eq!(content[1]["type"], "image_url");
        assert!(content[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));

        Ok(())
    }

    #[test]
    fn test_response_to_message_text() -> anyhow::Result<()> {
        let response = json!({
            "choices": [{
                "role": "assistant",
                "message": {
                    "content": "Hello from John Cena!"
                }
            }],
            "usage": {
                "input_tokens": 10,
                "output_tokens": 25,
                "total_tokens": 35
            }
        });

        let message = response_to_message(&response)?;
        assert_eq!(message.content.len(), 1);
        if let MessageContent::Text(text) = &message.content[0] {
            assert_eq!(text.text, "Hello from John Cena!");
        } else {
            panic!("Expected Text content");
        }
        assert!(matches!(message.role, Role::Assistant));

        Ok(())
    }

    #[test]
    fn test_response_to_message_valid_toolrequest() -> anyhow::Result<()> {
        let response: Value = serde_json::from_str(OPENAI_TOOL_USE_RESPONSE)?;
        let message = response_to_message(&response)?;

        assert_eq!(message.content.len(), 1);
        if let MessageContent::ToolRequest(request) = &message.content[0] {
            let tool_call = request.tool_call.as_ref().unwrap();
            assert_eq!(tool_call.name, "example_fn");
            assert_eq!(tool_call.arguments, Some(object!({"param": "value"})));
        } else {
            panic!("Expected ToolRequest content");
        }

        Ok(())
    }

    #[test]
    fn test_response_to_message_invalid_func_name() -> anyhow::Result<()> {
        let mut response: Value = serde_json::from_str(OPENAI_TOOL_USE_RESPONSE)?;
        response["choices"][0]["message"]["tool_calls"][0]["function"]["name"] =
            json!("invalid fn");

        let message = response_to_message(&response)?;

        if let MessageContent::ToolRequest(request) = &message.content[0] {
            match &request.tool_call {
                Err(ErrorData {
                    code: ErrorCode::INVALID_REQUEST,
                    message: msg,
                    data: None,
                }) => {
                    assert!(msg.starts_with("The provided function name"));
                }
                _ => panic!("Expected ToolNotFound error"),
            }
        } else {
            panic!("Expected ToolRequest content");
        }

        Ok(())
    }

    #[test]
    fn test_response_to_message_json_decode_error() -> anyhow::Result<()> {
        let mut response: Value = serde_json::from_str(OPENAI_TOOL_USE_RESPONSE)?;
        response["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] =
            json!("invalid json {");

        let message = response_to_message(&response)?;

        if let MessageContent::ToolRequest(request) = &message.content[0] {
            match &request.tool_call {
                Err(ErrorData {
                    code: ErrorCode::INVALID_PARAMS,
                    message: msg,
                    data: None,
                }) => {
                    assert!(msg.starts_with("Could not interpret tool use parameters"));
                }
                _ => panic!("Expected InvalidParameters error"),
            }
        } else {
            panic!("Expected ToolRequest content");
        }

        Ok(())
    }

    #[test]
    fn test_response_to_message_empty_argument() -> anyhow::Result<()> {
        let mut response: Value = serde_json::from_str(OPENAI_TOOL_USE_RESPONSE)?;
        response["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] =
            serde_json::Value::String("".to_string());

        let message = response_to_message(&response)?;

        if let MessageContent::ToolRequest(request) = &message.content[0] {
            let tool_call = request.tool_call.as_ref().unwrap();
            assert_eq!(tool_call.name, "example_fn");
            assert_eq!(tool_call.arguments, Some(object!({})));
        } else {
            panic!("Expected ToolRequest content");
        }

        Ok(())
    }

    #[test]
    fn test_create_request_gpt_4o() -> anyhow::Result<()> {
        // Test default medium reasoning effort for O3 model
        let model_config = ModelConfig {
            model_name: "gpt-4o".to_string(),
            context_limit: Some(4096),
            temperature: None,
            max_tokens: Some(1024),
            toolshim: false,
            toolshim_model: None,
            fast_model: None,
            request_params: None,
            reasoning_effort: None,
        };
        let request = create_request(&model_config, "system", &[], &[], &ImageFormat::OpenAi)?;
        let obj = request.as_object().unwrap();
        let expected = json!({
            "model": "gpt-4o",
            "messages": [
                {
                    "role": "system",
                    "content": "system"
                }
            ],
            "max_tokens": 1024
        });

        for (key, value) in expected.as_object().unwrap() {
            assert_eq!(obj.get(key).unwrap(), value);
        }

        Ok(())
    }

    #[test]
    fn test_create_request_reasoning_effort() -> anyhow::Result<()> {
        let model_config = ModelConfig {
            model_name: "o3-mini-high".to_string(),
            context_limit: Some(4096),
            temperature: None,
            max_tokens: Some(1024),
            toolshim: false,
            toolshim_model: None,
            fast_model: None,
            request_params: None,
            reasoning_effort: None,
        };
        let request = create_request(&model_config, "system", &[], &[], &ImageFormat::OpenAi)?;
        assert_eq!(request["reasoning_effort"], "high");
        Ok(())
    }

    #[test]
    fn test_response_to_message_claude_thinking() -> anyhow::Result<()> {
        let response = json!({
            "model": "us.anthropic.claude-3-7-sonnet-20250219-v1:0",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": [
                        {
                            "type": "reasoning",
                            "summary": [
                                {
                                    "type": "summary_text",
                                    "text": "Test thinking content",
                                    "signature": "test-signature"
                                }
                            ]
                        },
                        {
                            "type": "text",
                            "text": "Regular text content"
                        }
                    ]
                },
                "index": 0,
                "finish_reason": "stop"
            }]
        });

        let message = response_to_message(&response)?;
        assert_eq!(message.content.len(), 2);

        if let MessageContent::Thinking(thinking) = &message.content[0] {
            assert_eq!(thinking.thinking, "Test thinking content");
            assert_eq!(thinking.signature, "test-signature");
        } else {
            panic!("Expected Thinking content");
        }

        if let MessageContent::Text(text) = &message.content[1] {
            assert_eq!(text.text, "Regular text content");
        } else {
            panic!("Expected Text content");
        }

        Ok(())
    }

    #[test]
    fn test_response_to_message_claude_encrypted_thinking() -> anyhow::Result<()> {
        let response = json!({
            "model": "claude-3-7-sonnet-20250219",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": [
                        {
                            "type": "reasoning",
                            "summary": [
                                {
                                    "type": "summary_encrypted_text",
                                    "data": "E23sQFCkYIARgCKkATCHitsdf327Ber3v4NYUq2"
                                }
                            ]
                        },
                        {
                            "type": "text",
                            "text": "Regular text content"
                        }
                    ]
                },
                "index": 0,
                "finish_reason": "stop"
            }]
        });

        let message = response_to_message(&response)?;
        assert_eq!(message.content.len(), 2);

        if let MessageContent::RedactedThinking(redacted) = &message.content[0] {
            assert_eq!(redacted.data, "E23sQFCkYIARgCKkATCHitsdf327Ber3v4NYUq2");
        } else {
            panic!("Expected RedactedThinking content");
        }

        if let MessageContent::Text(text) = &message.content[1] {
            assert_eq!(text.text, "Regular text content");
        } else {
            panic!("Expected Text content");
        }

        Ok(())
    }

    #[test]
    fn test_format_messages_tool_request_with_none_arguments() -> anyhow::Result<()> {
        // Test that tool calls with None arguments are formatted as "{}" string
        let message = Message::assistant().with_tool_request(
            "tool1",
            Ok(CallToolRequestParams {
                task: None,
                name: "test_tool".into(),
                arguments: None, // This is the key case the fix addresses
                meta: None,
            }),
        );

        let spec = format_messages(&[message], &ImageFormat::OpenAi);
        let as_value = serde_json::to_value(spec)?;
        let spec_array = as_value.as_array().unwrap();

        assert_eq!(spec_array.len(), 1);
        assert_eq!(spec_array[0]["role"], "assistant");
        assert!(spec_array[0]["tool_calls"].is_array());

        let tool_call = &spec_array[0]["tool_calls"][0];
        assert_eq!(tool_call["id"], "tool1");
        assert_eq!(tool_call["type"], "function");
        assert_eq!(tool_call["function"]["name"], "test_tool");
        // This should be the string "{}", not null
        assert_eq!(tool_call["function"]["arguments"], "{}");

        Ok(())
    }

    #[test]
    fn test_format_messages_tool_request_with_some_arguments() -> anyhow::Result<()> {
        // Test that tool calls with Some arguments are properly JSON-serialized
        let message = Message::assistant().with_tool_request(
            "tool1",
            Ok(CallToolRequestParams {
                task: None,
                name: "test_tool".into(),
                arguments: Some(object!({"param": "value", "number": 42})),
                meta: None,
            }),
        );

        let spec = format_messages(&[message], &ImageFormat::OpenAi);
        let as_value = serde_json::to_value(spec)?;
        let spec_array = as_value.as_array().unwrap();

        assert_eq!(spec_array.len(), 1);
        assert_eq!(spec_array[0]["role"], "assistant");
        assert!(spec_array[0]["tool_calls"].is_array());

        let tool_call = &spec_array[0]["tool_calls"][0];
        assert_eq!(tool_call["id"], "tool1");
        assert_eq!(tool_call["type"], "function");
        assert_eq!(tool_call["function"]["name"], "test_tool");
        // This should be a JSON string representation
        let args_str = tool_call["function"]["arguments"].as_str().unwrap();
        let parsed_args: Value = serde_json::from_str(args_str)?;
        assert_eq!(parsed_args["param"], "value");
        assert_eq!(parsed_args["number"], 42);

        Ok(())
    }

    #[test]
    fn test_is_claude_model() {
        assert!(is_claude_model("databricks-claude-sonnet-4"));
        assert!(is_claude_model("databricks-claude-3-7-sonnet"));
        assert!(is_claude_model("claude-sonnet-4"));
        assert!(is_claude_model("biorouter-claude-sonnet"));
        assert!(!is_claude_model("gpt-4o"));
        assert!(!is_claude_model("gemini-2-5-flash"));
        assert!(!is_claude_model("databricks-meta-llama-3-3-70b"));
    }

    #[test]
    fn test_apply_cache_control_for_claude_system_message() -> anyhow::Result<()> {
        let mut payload = json!({
            "model": "databricks-claude-sonnet-4",
            "messages": [
                {
                    "role": "system",
                    "content": "You are a helpful assistant."
                },
                {
                    "role": "user",
                    "content": "Hello"
                }
            ]
        });

        apply_cache_control_for_claude(&mut payload);

        let messages = payload["messages"].as_array().unwrap();
        let system_msg = &messages[0];

        // System message content should be converted to array with cache_control
        assert!(system_msg["content"].is_array());
        let content = system_msg["content"].as_array().unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "You are a helpful assistant.");
        assert_eq!(content[0]["cache_control"]["type"], "ephemeral");

        Ok(())
    }

    #[test]
    fn test_apply_cache_control_for_claude_user_messages() -> anyhow::Result<()> {
        let mut payload = json!({
            "model": "databricks-claude-sonnet-4",
            "messages": [
                {
                    "role": "system",
                    "content": "You are helpful"
                },
                {
                    "role": "user",
                    "content": "First question"
                },
                {
                    "role": "assistant",
                    "content": "First answer"
                },
                {
                    "role": "user",
                    "content": "Second question"
                },
                {
                    "role": "assistant",
                    "content": "Second answer"
                },
                {
                    "role": "user",
                    "content": "Third question"
                }
            ]
        });

        apply_cache_control_for_claude(&mut payload);

        let messages = payload["messages"].as_array().unwrap();

        // First user message should NOT have cache_control (only last 2)
        let first_user = &messages[1];
        assert_eq!(first_user["content"], "First question");

        // Second-to-last user message should have cache_control
        let second_user = &messages[3];
        assert!(second_user["content"].is_array());
        assert_eq!(
            second_user["content"][0]["cache_control"]["type"],
            "ephemeral"
        );

        // Last user message should have cache_control
        let last_user = &messages[5];
        assert!(last_user["content"].is_array());
        assert_eq!(
            last_user["content"][0]["cache_control"]["type"],
            "ephemeral"
        );

        Ok(())
    }

    #[test]
    fn test_apply_cache_control_for_claude_tools() -> anyhow::Result<()> {
        let mut payload = json!({
            "model": "databricks-claude-sonnet-4",
            "messages": [
                {
                    "role": "system",
                    "content": "You are helpful"
                }
            ],
            "tools": [
                {
                    "type": "function",
                    "function": {
                        "name": "tool1",
                        "description": "First tool"
                    }
                },
                {
                    "type": "function",
                    "function": {
                        "name": "tool2",
                        "description": "Second tool"
                    }
                }
            ]
        });

        apply_cache_control_for_claude(&mut payload);

        let tools = payload["tools"].as_array().unwrap();

        // First tool should NOT have cache_control
        assert!(tools[0]["function"].get("cache_control").is_none());

        // Last tool should have cache_control
        assert_eq!(tools[1]["function"]["cache_control"]["type"], "ephemeral");

        Ok(())
    }

    #[test]
    fn test_create_request_claude_has_cache_control() -> anyhow::Result<()> {
        let model_config = ModelConfig {
            model_name: "databricks-claude-sonnet-4".to_string(),
            context_limit: Some(200000),
            temperature: None,
            max_tokens: Some(8192),
            toolshim: false,
            toolshim_model: None,
            fast_model: None,
            request_params: None,
            reasoning_effort: None,
        };

        let messages = vec![
            Message::user().with_text("Hello"),
            Message::assistant().with_text("Hi there!"),
            Message::user().with_text("How are you?"),
        ];

        let tool = Tool::new(
            "test_tool",
            "A test tool",
            object!({
                "type": "object",
                "properties": {}
            }),
        );

        let request = create_request(
            &model_config,
            "You are helpful",
            &messages,
            &[tool],
            &ImageFormat::OpenAi,
        )?;

        // Verify system message has cache_control
        let messages_arr = request["messages"].as_array().unwrap();
        let system_msg = &messages_arr[0];
        assert!(system_msg["content"].is_array());
        assert_eq!(
            system_msg["content"][0]["cache_control"]["type"],
            "ephemeral"
        );

        // Verify last tool has cache_control
        let tools = request["tools"].as_array().unwrap();
        assert_eq!(tools[0]["function"]["cache_control"]["type"], "ephemeral");

        Ok(())
    }

    #[test]
    fn test_create_request_non_claude_no_cache_control() -> anyhow::Result<()> {
        let model_config = ModelConfig {
            model_name: "gpt-4o".to_string(),
            context_limit: Some(128000),
            temperature: None,
            max_tokens: Some(4096),
            toolshim: false,
            toolshim_model: None,
            fast_model: None,
            request_params: None,
            reasoning_effort: None,
        };

        let messages = vec![Message::user().with_text("Hello")];

        let tool = Tool::new(
            "test_tool",
            "A test tool",
            object!({
                "type": "object",
                "properties": {}
            }),
        );

        let request = create_request(
            &model_config,
            "You are helpful",
            &messages,
            &[tool],
            &ImageFormat::OpenAi,
        )?;

        // Verify system message does NOT have cache_control (it's a plain string)
        let messages_arr = request["messages"].as_array().unwrap();
        let system_msg = &messages_arr[0];
        assert!(system_msg["content"].is_string());

        // Verify tool does NOT have cache_control
        let tools = request["tools"].as_array().unwrap();
        assert!(tools[0]["function"].get("cache_control").is_none());

        Ok(())
    }

    fn sampled_model(name: &str) -> ModelConfig {
        ModelConfig {
            model_name: name.to_string(),
            context_limit: Some(128_000),
            temperature: Some(0.7),
            max_tokens: Some(1024),
            toolshim: false,
            toolshim_model: None,
            fast_model: None,
            request_params: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn openai_reasoning_detection_covers_every_endpoint_spelling() {
        for name in [
            "gpt-5",
            "biorouter-gpt-5",
            "databricks-gpt-5-5",
            "databricks-gpt-5-5-pro",
            "databricks-gpt-5-4-mini",
            "databricks-gpt-5-6-terra",
            "databricks-gpt-6-astra",
            "databricks-gpt-6-sol",
            "databricks-gpt-6-luna",
            "gpt-6-sol",
            "biorouter-gpt-6-luna",
            "DATABRICKS-GPT-6-ASTRA",
            "o3-mini",
            "biorouter-o1",
        ] {
            assert!(
                is_openai_reasoning_model(name),
                "{name} is a reasoning model"
            );
        }
        for name in [
            "gpt-4o",
            "databricks-gpt-oss-120b",
            "databricks-claude-sonnet-4-6",
            "databricks-gemini-3-5-flash",
            "databricks-meta-llama-3-3-70b-instruct",
        ] {
            assert!(!is_openai_reasoning_model(name), "{name} is not");
        }
    }

    /// Databricks-hosted GPT-5.x / GPT-6 endpoints get a reasoning effort and
    /// no temperature, and keep the `max_tokens` cap Databricks documents.
    #[test]
    fn databricks_gpt_reasoning_endpoints_drop_temperature() -> anyhow::Result<()> {
        for name in [
            "databricks-gpt-5-5",
            "databricks-gpt-5-6-sol",
            "databricks-gpt-6-astra",
            "databricks-gpt-6-luna",
        ] {
            let request = create_request(
                &sampled_model(name),
                "system",
                &[],
                &[],
                &ImageFormat::OpenAi,
            )?;
            assert!(request.get("temperature").is_none(), "{name}: {request}");
            assert_eq!(request["reasoning_effort"], "medium", "{name}");
            assert_eq!(request["max_tokens"], 1024, "{name}");
            assert!(request.get("max_completion_tokens").is_none(), "{name}");
            assert_eq!(request["model"], name);
        }
        Ok(())
    }

    /// An endpoint named straight after the OpenAI model keeps OpenAI's own
    /// reasoning-model cap, `max_completion_tokens`.
    #[test]
    fn external_gpt_endpoints_use_max_completion_tokens() -> anyhow::Result<()> {
        for name in ["gpt-6-sol", "biorouter-gpt-5"] {
            let request = create_request(
                &sampled_model(name),
                "system",
                &[],
                &[],
                &ImageFormat::OpenAi,
            )?;
            assert!(request.get("temperature").is_none(), "{name}");
            assert_eq!(request["max_completion_tokens"], 1024, "{name}");
            assert!(request.get("max_tokens").is_none(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn non_reasoning_endpoints_keep_sampling() -> anyhow::Result<()> {
        for name in [
            "databricks-gpt-oss-120b",
            "databricks-claude-sonnet-4-6",
            "databricks-claude-opus-4-6",
            "databricks-gemini-3-5-flash",
        ] {
            let request = create_request(
                &sampled_model(name),
                "system",
                &[],
                &[],
                &ImageFormat::OpenAi,
            )?;
            let temperature = request["temperature"].as_f64().expect("temperature sent");
            assert!((temperature - 0.7).abs() < 1e-6, "{name}");
            assert_eq!(request["max_tokens"], 1024, "{name}");
            assert!(request.get("reasoning_effort").is_none(), "{name}");
        }
        Ok(())
    }

    /// Claude 4.7 and later — Opus 4.7/4.8, Opus 5/5.5, Sonnet 5, Fable 5/5.1 —
    /// and Kimi K3 return 400 for a non-default temperature, top_p or top_k.
    #[test]
    fn adaptive_only_claude_endpoints_get_no_sampling_params() -> anyhow::Result<()> {
        for name in [
            "databricks-claude-sonnet-5",
            "databricks-claude-opus-5",
            "databricks-claude-fable-5",
            "databricks-claude-opus-4-8",
            "databricks-claude-opus-4-7",
            "databricks-claude-opus-5-5",
            "databricks-claude-fable-5-1",
            "biorouter-claude-opus-5-5",
            "databricks-kimi-k3",
        ] {
            assert!(openai_format::model_rejects_sampling_params(name), "{name}");
            let request = create_request(
                &sampled_model(name),
                "system",
                &[],
                &[],
                &ImageFormat::OpenAi,
            )?;
            for key in ["temperature", "top_p", "top_k"] {
                assert!(request.get(key).is_none(), "{name}: {key} in {request}");
            }
            assert!(request.get("reasoning_effort").is_none(), "{name}");
            assert_eq!(request["max_tokens"], 1024, "{name}");
        }
        for name in [
            "databricks-claude-sonnet-4-6",
            "databricks-claude-opus-4-6",
            "databricks-claude-haiku-4-5",
            "databricks-gpt-5-5",
            "databricks-gemini-3-8-flash",
        ] {
            assert!(
                !openai_format::model_rejects_sampling_params(name),
                "{name}"
            );
        }
        Ok(())
    }

    /// A conversation whose assistant turns carry signed thinking: one beside
    /// text, one beside a tool call, one that is thinking alone.
    fn conversation_with_signed_thinking() -> Vec<Message> {
        vec![
            Message::user().with_text("first question"),
            Message::assistant()
                .with_thinking("reasoning one", "SIG-ONE")
                .with_text("first answer"),
            Message::user().with_text("second question"),
            Message::assistant()
                .with_thinking("reasoning two", "SIG-TWO")
                .with_redacted_thinking("REDACTED-TWO")
                .with_tool_request(
                    "tool1",
                    Ok(CallToolRequestParams {
                        task: None,
                        name: "example".into(),
                        arguments: Some(object!({"param1": "value1"})),
                        meta: None,
                    }),
                ),
            Message::user().with_tool_response(
                "tool1",
                Ok(CallToolResult {
                    content: vec![Content::text("Result")],
                    structured_content: None,
                    is_error: Some(false),
                    meta: None,
                }),
            ),
            Message::assistant().with_thinking("reasoning three", "SIG-THREE"),
            Message::assistant().with_text("second answer"),
        ]
    }

    /// A Claude endpoint never receives another provider's UNSIGNED thinking
    /// (a local model earlier in the chat) as a `reasoning` item with an empty
    /// signature, which Claude refuses; its own signed reasoning still
    /// replays. A non-Claude endpoint is unchanged.
    #[test]
    fn claude_endpoints_get_no_unsigned_reasoning() -> anyhow::Result<()> {
        let messages = vec![
            Message::user().with_text("first"),
            Message::assistant().with_thinking("LOCAL-THOUGHT-ONLY", ""),
            Message::assistant()
                .with_thinking("LOCAL-THOUGHT", "")
                .with_text("first answer"),
            Message::user().with_text("second"),
            Message::assistant()
                .with_thinking("claude reasoning", "SIG-CLAUDE")
                .with_text("second answer"),
            Message::user().with_text("third"),
        ];
        let request = create_request(
            &sampled_model("databricks-claude-sonnet-4-6"),
            "system",
            &messages,
            &[],
            &ImageFormat::OpenAi,
        )?;
        let body = request.to_string();
        assert!(!body.contains("LOCAL-THOUGHT"), "{body}");
        assert!(body.contains("SIG-CLAUDE") && body.contains("claude reasoning"));
        let roles: Vec<&str> = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(
            roles,
            ["system", "user", "assistant", "user", "assistant", "user"]
        );

        let other = create_request(
            &sampled_model("databricks-gpt-oss-120b"),
            "system",
            &messages,
            &[],
            &ImageFormat::OpenAi,
        )?
        .to_string();
        assert!(
            other.contains("LOCAL-THOUGHT"),
            "unchanged off Claude: {other}"
        );
        Ok(())
    }

    /// Opus 5.5 and Fable 5.1 bind each thinking block to its prefix, which
    /// BioRouter changes on every request, so no replayed block may reach
    /// them; the text and the tool call around each block still do.
    #[test]
    fn preserved_thinking_endpoints_get_no_replayed_thinking() -> anyhow::Result<()> {
        let messages = conversation_with_signed_thinking();
        for name in [
            "databricks-claude-opus-5-5",
            "databricks-claude-fable-5-1",
            "biorouter-claude-opus-5.5",
        ] {
            let request = create_request(
                &sampled_model(name),
                "system",
                &messages,
                &[],
                &ImageFormat::OpenAi,
            )?;
            let body = request.to_string();
            for replayed in [
                "SIG-ONE",
                "SIG-TWO",
                "SIG-THREE",
                "REDACTED-TWO",
                "reasoning one",
                "\"reasoning\"",
            ] {
                assert!(!body.contains(replayed), "{name}: {replayed} in {body}");
            }
            let sent = request["messages"].as_array().unwrap();
            let roles: Vec<&str> = sent.iter().map(|m| m["role"].as_str().unwrap()).collect();
            // The thinking-only turn is gone; every other turn keeps its place.
            assert_eq!(
                roles,
                [
                    "system",
                    "user",
                    "assistant",
                    "user",
                    "assistant",
                    "tool",
                    "assistant"
                ],
                "{name}"
            );
            assert!(body.contains("first answer"), "{name}");
            assert!(body.contains("second answer"), "{name}");
            assert_eq!(sent[4]["tool_calls"][0]["id"], "tool1", "{name}");
        }
        Ok(())
    }

    /// Claude models without the prefix check — Opus 5 among them — keep
    /// their replayed reasoning and its signature.
    #[test]
    fn other_claude_endpoints_still_replay_thinking() -> anyhow::Result<()> {
        let messages = conversation_with_signed_thinking();
        for name in ["databricks-claude-opus-5", "databricks-claude-sonnet-4-6"] {
            let request = create_request(
                &sampled_model(name),
                "system",
                &messages,
                &[],
                &ImageFormat::OpenAi,
            )?;
            let body = request.to_string();
            for replayed in ["SIG-ONE", "SIG-TWO", "SIG-THREE", "REDACTED-TWO"] {
                assert!(body.contains(replayed), "{name}: {replayed} missing");
            }
        }
        Ok(())
    }
}
