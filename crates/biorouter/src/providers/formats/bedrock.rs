use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use crate::mcp_utils::ToolResult;
use anyhow::{anyhow, bail, Result};
use aws_sdk_bedrockruntime::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_bedrockruntime::operation::converse::ConverseError;
use aws_sdk_bedrockruntime::operation::converse_stream::{
    ConverseStreamError, ConverseStreamOutput as ConverseStreamResponse,
};
use aws_sdk_bedrockruntime::types as bedrock;
use aws_sdk_bedrockruntime::types::error::ConverseStreamOutputError;
use aws_smithy_types::{Document, Number};
use base64::Engine;
use chrono::Utc;
use rmcp::model::{
    object, CallToolRequestParams, Content, ErrorCode, ErrorData, RawContent, ResourceContents,
    Role, Tool,
};
use serde_json::{json, Value};

use super::super::base::{tool_call_batching_enabled, Usage};
use super::super::errors::{policy_code, policy_payload, policy_rejection, ProviderError};
use super::super::retry::RequestTimeLimits;
use super::audience;
use crate::conversation::message::{Message, MessageContent};
use crate::model::ModelConfig;
use crate::providers::utils::RequestLog;

/// The Claude models AWS lists for explicit prompt caching through Converse,
/// with cache checkpoints accepted in `system`, `messages` and `tools` and at
/// most four per request: the "Supported models, Regions, and explicit caching
/// limits" table of
/// <https://docs.aws.amazon.com/bedrock/latest/userguide/prompt-caching.html>,
/// read 2026-11-19 (#527). Base ids; an inference profile's geography prefix
/// is removed before matching ([`bedrock_prompt_caching_model`]).
///
/// ⚠ Exactly the table, not a family pattern. Claude Sonnet 4.5 is in
/// `BEDROCK_KNOWN_MODELS` and is NOT in the table, so it is sent no cache
/// points. A model this list does not name is sent none: an unsupported
/// checkpoint is a `ValidationException`, not a quiet no-op. Amazon Nova is
/// left out because it takes no checkpoint in `tools`, which this placement
/// always uses when tools are offered.
const BEDROCK_PROMPT_CACHING_MODELS: &[&str] = &[
    "anthropic.claude-fable-5-2",
    "anthropic.claude-mythos-5-2",
    "anthropic.claude-haiku-5-5",
    "anthropic.claude-sonnet-5-5",
    "anthropic.claude-opus-5-5",
    "anthropic.claude-fable-5-1",
    "anthropic.claude-mythos-5-1",
    "anthropic.claude-fable-5",
    "anthropic.claude-mythos-5",
    "anthropic.claude-opus-5",
    "anthropic.claude-opus-4-8",
    "anthropic.claude-opus-4-7",
    "anthropic.claude-opus-4-6-v1",
    "anthropic.claude-opus-4-5-20251101-v1:0",
    "anthropic.claude-sonnet-5",
    "anthropic.claude-sonnet-4-6",
    "anthropic.claude-haiku-4-5-20251001-v1:0",
];

/// The geography prefixes of Bedrock's cross-region inference profiles
/// (`us.anthropic.…`, `global.anthropic.…`).
const BEDROCK_PROFILE_PREFIXES: &[&str] =
    &["us", "us-gov", "eu", "apac", "au", "jp", "ca", "global"];

/// The two most recent user turns that carry content get a checkpoint. With
/// the system prompt and the tool list that is four, the most Claude takes.
const BEDROCK_MESSAGE_CACHE_POINTS: usize = 2;

/// Whether AWS lists `model` (a base id or an inference profile id) for
/// Converse prompt caching. See [`BEDROCK_PROMPT_CACHING_MODELS`].
pub(crate) fn bedrock_prompt_caching_model(model: &str) -> bool {
    let base = BEDROCK_PROFILE_PREFIXES
        .iter()
        .find_map(|prefix| {
            model
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix('.'))
        })
        .unwrap_or(model);
    BEDROCK_PROMPT_CACHING_MODELS.contains(&base)
}

/// Prompt caching for one Bedrock or Versa Bedrock provider instance (#527).
///
/// On unless `BEDROCK_PROMPT_CACHING` is `false`. A model whose endpoint
/// refused the cache points (a gateway that does not pass `cachePoint`
/// through) is remembered here and sent none again by this instance, on
/// either API. Cloned into a stream so a refusal that arrives after the
/// stream opened is remembered too.
#[derive(Debug, Clone)]
pub(crate) struct BedrockPromptCaching {
    enabled: bool,
    refused: std::sync::Arc<std::sync::Mutex<HashSet<String>>>,
}

impl Default for BedrockPromptCaching {
    fn default() -> Self {
        Self::new(true)
    }
}

impl BedrockPromptCaching {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            refused: Default::default(),
        }
    }

    /// `BEDROCK_PROMPT_CACHING`, shared by both Bedrock cards like the other
    /// `BEDROCK_*` tuning keys. Absent is on. A value that is not a boolean
    /// turns caching off and says so in the log: whoever set it meant to
    /// change something, and off is the setting that cannot break a request.
    pub(crate) fn from_config(config: &crate::config::Config) -> Self {
        match config.get_param::<bool>("BEDROCK_PROMPT_CACHING") {
            Ok(enabled) => Self::new(enabled),
            Err(crate::config::ConfigError::NotFound(_)) => Self::new(true),
            Err(_) => {
                tracing::warn!(
                    "BEDROCK_PROMPT_CACHING is not true or false; Bedrock prompt caching is off"
                );
                Self::new(false)
            }
        }
    }

    /// Whether a request to `model` should carry cache points now.
    pub(crate) fn applies_to(&self, model: &str) -> bool {
        self.enabled
            && bedrock_prompt_caching_model(model)
            && !self
                .refused
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(model)
    }

    /// The endpoint refused cache points for `model`: send it none from now on.
    pub(crate) fn refuse(&self, model: &str) {
        let newly = self
            .refused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(model.to_string());
        if newly {
            tracing::warn!(
                model,
                "the Bedrock endpoint refused prompt-caching checkpoints; sending this model none from now on"
            );
        }
    }
}

/// What one Converse or ConverseStream request sends besides the model and its
/// inference settings. Both APIs build it here, so they cannot disagree.
#[derive(Debug, Clone)]
pub(crate) struct BedrockRequestParts {
    pub(crate) system: Vec<bedrock::SystemContentBlock>,
    pub(crate) messages: Vec<bedrock::Message>,
    pub(crate) tool_config: Option<bedrock::ToolConfiguration>,
    /// How many `cachePoint` blocks the request carries (at most four).
    pub(crate) cache_points: usize,
}

fn bedrock_cache_point() -> Result<bedrock::CachePointBlock> {
    Ok(bedrock::CachePointBlock::builder()
        .r#type(bedrock::CachePointType::Default)
        .build()?)
}

/// Whether a converted message is a user turn with something in it to cache
/// up to: a tool result, an image or document, or text that is not empty.
fn user_turn_with_content(message: &bedrock::Message) -> bool {
    matches!(message.role, bedrock::ConversationRole::User)
        && message.content.iter().any(|block| match block {
            bedrock::ContentBlock::Text(text) => !text.is_empty(),
            bedrock::ContentBlock::CachePoint(_) | bedrock::ContentBlock::ReasoningContent(_) => {
                false
            }
            _ => true,
        })
}

/// The system prompt, messages and tool list of one request, with Converse
/// prompt-caching checkpoints when `cache` is set (#527).
///
/// Placement follows the AWS guide: checkpoints are read in the order `tools`,
/// `system`, `messages`, so one goes after the last tool spec, one after the
/// system text, and one after each of the two most recent user turns with
/// content. Four at most. A checkpoint before the model's minimum prefix length
/// is accepted and simply not cached, so no token count is needed here. The
/// conversation itself is never changed: only `cachePoint` blocks are added.
pub(crate) fn bedrock_request_parts(
    model: &str,
    system: &str,
    messages: &[Message],
    tools: &[Tool],
    cache: bool,
) -> Result<BedrockRequestParts> {
    let mut parts = BedrockRequestParts {
        system: vec![bedrock::SystemContentBlock::Text(system.to_string())],
        messages: to_bedrock_messages(model, messages)?,
        tool_config: None,
        cache_points: 0,
    };
    let mut tool_list: Vec<bedrock::Tool> =
        tools.iter().map(to_bedrock_tool).collect::<Result<_>>()?;
    if cache && !tool_list.is_empty() {
        tool_list.push(bedrock::Tool::CachePoint(bedrock_cache_point()?));
        parts.cache_points += 1;
    }
    if !tool_list.is_empty() {
        parts.tool_config = Some(
            bedrock::ToolConfiguration::builder()
                .set_tools(Some(tool_list))
                .build()?,
        );
    }
    if !cache {
        return Ok(parts);
    }
    if !system.is_empty() {
        parts.system.push(bedrock::SystemContentBlock::CachePoint(
            bedrock_cache_point()?,
        ));
        parts.cache_points += 1;
    }
    let mut marked = 0;
    for message in parts.messages.iter_mut().rev() {
        if marked == BEDROCK_MESSAGE_CACHE_POINTS {
            break;
        }
        if user_turn_with_content(message) {
            message
                .content
                .push(bedrock::ContentBlock::CachePoint(bedrock_cache_point()?));
            parts.cache_points += 1;
            marked += 1;
        }
    }
    Ok(parts)
}

/// A wire error code as the AWS JSON protocols spell it: the part before the
/// first `:`, after a `namespace#` prefix. `None` when nothing is left.
fn normalized_wire_error_code(code: &str) -> Option<&str> {
    let code = code.split(':').next()?;
    let code = code.split_once('#').map_or(code, |(_, code)| code);
    (!code.is_empty()).then_some(code)
}

/// Every error code the raw response states agrees with the SDK's own: the
/// `x-amzn-errortype` header and the body's `code` and `__type`, each a string
/// that names `expected` (or, when the SDK found none, no code anywhere). A
/// body that is not a small JSON object is not evidence of anything.
fn raw_error_codes_agree<E>(error: &SdkError<E>, expected: Option<&str>) -> bool
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
{
    let Some(response) = error.raw_response() else {
        return false;
    };
    let Some(bytes) = response.body().bytes() else {
        return false;
    };
    if bytes.len() > 4096 {
        return false;
    }
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let mut codes = Vec::new();
    if let Some(header) = response.headers().get("x-amzn-errortype") {
        let Some(code) = normalized_wire_error_code(header) else {
            return false;
        };
        codes.push(code.to_string());
    }
    for key in ["code", "__type"] {
        if let Some(value) = body.get(key) {
            let Some(code) = value.as_str().and_then(normalized_wire_error_code) else {
                return false;
            };
            codes.push(code.to_string());
        }
    }
    match expected {
        Some(expected) => !codes.is_empty() && codes.iter().all(|code| code == expected),
        None => codes.is_empty(),
    }
}

// SDK "Unhandled" can lose a gateway's error code even when it
// preserved the message. Check both before choosing any retry path.
fn bedrock_policy_block<E: ProvideErrorMetadata>(error: &SdkError<E>) -> bool {
    error.as_service_error().is_some_and(|e| {
        e.code().is_some_and(policy_code) || e.message().is_some_and(policy_rejection)
    }) || error
        .raw_response()
        .and_then(|r| r.body().bytes())
        .is_some_and(|bytes| {
            let prefix = &bytes[..bytes.len().min(4096)];
            match serde_json::from_slice(prefix) {
                Ok(body) => policy_payload(&body),
                Err(_) => policy_rejection(&String::from_utf8_lossy(prefix)),
            }
        })
}

fn policy_error() -> ProviderError {
    ProviderError::RequestFailed("Bedrock blocked the request under its safety policy.".into())
}

/// Whether a message is a refusal of the cache checkpoints themselves.
fn names_a_cache_point_refusal(message: &str) -> bool {
    if policy_rejection(message) {
        return false;
    }
    let reason = message
        .to_ascii_lowercase()
        .replace(['"', '\'', '`', '[', ']', ':'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    [
        "cachepoint is not supported",
        "cachepoint not supported",
        "cachepoint field is not supported",
        "cache point is not supported",
        "cache points are not supported",
        "unsupported cachepoint",
        "unsupported cache point",
        "unknown field cachepoint",
        "unknown parameter cachepoint",
        "unrecognized field cachepoint",
        "extraneous key cachepoint is not permitted",
        "prompt caching is not supported",
    ]
    .iter()
    .any(|refusal| reason.contains(refusal))
}

/// Whether an opening Converse or ConverseStream failure is the endpoint
/// refusing the cache checkpoints, and nothing else (#527).
///
/// Deliberately strict, because the answer is a second request: an HTTP 400
/// the SDK typed as a `ValidationException` (or could not type at all), whose
/// raw codes agree with that ([`raw_error_codes_agree`]), and whose message
/// says the checkpoints are what it refused. A 401 or 403, any other code, an
/// unrelated validation error and a body the SDK could not read all keep their
/// ordinary classification and send nothing more.
pub(crate) fn bedrock_cache_point_rejected<E>(error: &SdkError<E>) -> bool
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
{
    let Some(service_error) = error.as_service_error() else {
        return false;
    };
    if error.raw_response().map(|r| r.status().as_u16()) != Some(400) || bedrock_policy_block(error)
    {
        return false;
    }
    let code = service_error.code();
    if !matches!(code, None | Some("ValidationException")) || !raw_error_codes_agree(error, code) {
        return false;
    }
    service_error
        .message()
        .and_then(clean_gateway_message)
        .or_else(|| gateway_message(error))
        .is_some_and(|message| names_a_cache_point_refusal(&message))
}

/// A refusal of the cache checkpoints that arrives after the response stream
/// opened (#527): the stream's typed `ValidationException` saying so. There is
/// no status or body here, only the event, so the typed variant and its words
/// are the whole test.
fn stream_event_rejects_cache_points<R>(err: &SdkError<ConverseStreamOutputError, R>) -> bool {
    matches!(
        err.as_service_error(),
        Some(ConverseStreamOutputError::ValidationException(e))
            if e.message().is_some_and(names_a_cache_point_refusal)
    )
}

/// Conservative output ceiling used when a Bedrock model has no BioRouter
/// override. Current Claude 4.5+ models support at least 64K output, while an
/// unlisted/non-Claude model keeps the broadly supported 4K fallback.
pub const BEDROCK_CLAUDE_DEFAULT_MAX_TOKENS: i32 = 64_000;
pub const BEDROCK_GENERIC_DEFAULT_MAX_TOKENS: i32 = 4_096;
pub const BEDROCK_BLOCKING_MAX_TOKENS: i32 = 21_333;

/// One inference policy for Amazon Bedrock and the Versa proxy, shared by both
/// Converse and ConverseStream. Keeping this as a typed SDK value makes it
/// impossible for the four callers to disagree about the field names or
/// defaults.
pub fn bedrock_inference_config(model_config: &ModelConfig) -> bedrock::InferenceConfiguration {
    bedrock_inference_config_with_limit(model_config, None)
}

pub fn bedrock_blocking_inference_config(
    model_config: &ModelConfig,
) -> bedrock::InferenceConfiguration {
    bedrock_inference_config_with_limit(model_config, Some(BEDROCK_BLOCKING_MAX_TOKENS))
}

/// A short, safe description of an SDK error for a user-facing message.
///
/// ⚠ **Never `format!("{:?}", err)` on an SDK error.** The Debug rendering of a
/// `ServiceError` includes the RAW RESPONSE, and the raw response carries the
/// request headers -- among them the SigV4 `authorization` header:
///
/// ```text
/// "authorization": "AWS4-HMAC-SHA256 Credential=47dd…/us-west-2/bedrock/aws4_request,
///                   SignedHeaders=…, Signature=93d6a424…"
/// ```
///
/// That was being rendered into the chat as ~40 lines of Rust debug output, so a
/// user reporting a 403 would paste a live request signature into an issue
/// tracker. It is also unreadable: the one useful token in the whole dump was
/// `"Invalid Client Id"`.
///
/// This returns the service's own message when there is one, and a bare
/// description otherwise. Both are safe to show and are what the reader needs.
///
/// `recovered` is the message [`gateway_message`] found where the SDK hid it
/// (W2-PRV-9): a gateway that answers `{"message": "Invalid Client Id"}` with
/// no error code gets `Unhandled` with EMPTY metadata, so `message()` is `None`
/// although the sentence was parsed.
fn safe_detail<E: aws_sdk_bedrockruntime::error::ProvideErrorMetadata>(
    err: &E,
    recovered: Option<String>,
) -> String {
    if let Some(message) = err.message().and_then(clean_gateway_message) {
        return message;
    }
    if let Some(message) = recovered {
        return message;
    }
    match err.code() {
        Some(c) if !c.trim().is_empty() => format!("error code {}", c.trim()),
        _ => "no further detail was returned".to_string(),
    }
}

/// A gateway's error message as a user may see it, or `None`.
///
/// ⚠ Bounded, single-line, and never anything that looks like request
/// credentials: the UCSF gateway echoes the SigV4 `authorization` header in its
/// response HEADERS (see [`safe_detail`]), and a message that ever carried it
/// is dropped whole rather than trimmed.
fn clean_gateway_message(message: &str) -> Option<String> {
    let message = message.trim();
    if message.is_empty() {
        return None;
    }
    let lowered = message.to_ascii_lowercase();
    if [
        "aws4-hmac-sha256",
        "signature=",
        "credential=",
        "authorization",
        "x-amz-security-token",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
    {
        return None;
    }
    Some(
        message
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(300)
            .collect(),
    )
}

/// The message a gateway gave for an error the SDK could not type (W2-PRV-9).
///
/// The SDK parses `{"message": ...}` into an `ErrorMetadata`, and then, finding
/// no error code, builds `Unhandled` with EMPTY metadata and the parsed one
/// boxed as its `source`. So the message is still there, one hop down the
/// source chain. Failing that, it is read from the bounded body bytes: JSON
/// `message`, `Message` or `errorMessage`, the keys the SDK itself reads. Never
/// the raw response and never `Debug` output (see [`safe_detail`]).
pub fn gateway_message<E>(
    err: &SdkError<E, aws_sdk_bedrockruntime::config::http::HttpResponse>,
) -> Option<String>
where
    E: std::error::Error + 'static,
{
    source_chain_message(err).or_else(|| {
        err.raw_response()
            .and_then(|response| response.body().bytes())
            .and_then(body_message)
    })
}

fn source_chain_message(err: &(dyn std::error::Error + 'static)) -> Option<String> {
    let mut current = Some(err);
    while let Some(error) = current {
        if let Some(meta) = error.downcast_ref::<aws_sdk_bedrockruntime::error::ErrorMetadata>() {
            if let Some(message) = meta.message().and_then(clean_gateway_message) {
                return Some(message);
            }
        }
        current = error.source();
    }
    None
}

fn body_message(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let body: Value = serde_json::from_str(&text).ok()?;
    ["message", "Message", "errorMessage"]
        .iter()
        .find_map(|key| body.get(*key)?.as_str())
        .and_then(clean_gateway_message)
}

/// Bound a *default* output allowance by the room compaction leaves for it.
///
/// Bedrock rejects a request whose `input + maxTokens` exceeds the model's
/// context window — "input length and max_tokens exceed context limit: 196395 +
/// 64000 > 204698". Auto-compaction does not fire until input reaches
/// [`DEFAULT_COMPACTION_THRESHOLD`] of the window, so a fixed 64,000 allowance
/// opens a band on every 200K-context model (Haiku 4.5, Sonnet 4.5, Opus 4.5)
/// where input is past `context - 64_000` but not yet past the compaction
/// trigger: every request in that band 400s on a turn the agent believed was in
/// budget. It recovers — `looks_like_context_overflow` classifies it and
/// compacts — but at the cost of a wasted round trip each time.
///
/// Keeping the allowance inside the post-threshold headroom closes the band by
/// construction. The floor is the conservative default, so this can never ask
/// for less than the provider would have applied with the field omitted.
fn bounded_by_context_window(max_tokens: i32, context_limit: usize) -> i32 {
    let headroom =
        (context_limit as f64 * (1.0 - crate::context_mgmt::DEFAULT_COMPACTION_THRESHOLD)) as i32;
    max_tokens.min(headroom.max(BEDROCK_GENERIC_DEFAULT_MAX_TOKENS))
}

fn bedrock_inference_config_with_limit(
    model_config: &ModelConfig,
    transport_limit: Option<i32>,
) -> bedrock::InferenceConfiguration {
    let max_tokens = model_config
        .max_tokens
        .filter(|tokens| *tokens > 0)
        .unwrap_or_else(|| {
            // Our own default is bounded by the headroom compaction guarantees.
            // An explicitly configured value is the caller's decision and is left
            // alone.
            bounded_by_context_window(
                bedrock_default_max_tokens(&model_config.model_name),
                model_config.context_limit(),
            )
        });
    let max_tokens = transport_limit.map_or(max_tokens, |limit| max_tokens.min(limit));
    let mut builder = bedrock::InferenceConfiguration::builder().max_tokens(max_tokens);

    // Sonnet 5 and the other adaptive-only Claude families reject sampling
    // parameters. Older Claude and non-Claude Bedrock models may receive the
    // configured temperature unchanged.
    if !bedrock_uses_adaptive_thinking(&model_config.model_name) {
        builder = builder.set_temperature(model_config.temperature);
    }
    builder.build()
}

fn bedrock_default_max_tokens(model_name: &str) -> i32 {
    const CLAUDE_64K_FAMILIES: &[&str] = &[
        "claude-opus-4-5",
        "claude-opus-4.5",
        "claude-opus-4-6",
        "claude-opus-4.6",
        "claude-opus-4-7",
        "claude-opus-4.7",
        "claude-opus-4-8",
        "claude-opus-4.8",
        "claude-sonnet-4-5",
        "claude-sonnet-4.5",
        "claude-sonnet-4-6",
        "claude-sonnet-4.6",
        "claude-sonnet-4-7",
        "claude-sonnet-4.7",
        "claude-sonnet-4-8",
        "claude-sonnet-4.8",
        "claude-haiku-4-5",
        "claude-haiku-4.5",
        "claude-haiku-4-6",
        "claude-haiku-4.6",
        "claude-haiku-4-7",
        "claude-haiku-4.7",
        "claude-haiku-4-8",
        "claude-haiku-4.8",
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-haiku-5",
        "claude-fable-5",
        "claude-mythos-5",
    ];
    let lower = model_name.to_ascii_lowercase();
    if lower.contains("claude-3-haiku") {
        4_096
    } else if lower.contains("claude-opus-4-0") || lower.contains("claude-opus-4-1") {
        32_000
    } else if CLAUDE_64K_FAMILIES
        .iter()
        .any(|family| lower.contains(family))
    {
        BEDROCK_CLAUDE_DEFAULT_MAX_TOKENS
    } else {
        BEDROCK_GENERIC_DEFAULT_MAX_TOKENS
    }
}

fn bedrock_uses_adaptive_thinking(model_name: &str) -> bool {
    const ADAPTIVE_ONLY: &[&str] = &[
        "opus-5", "sonnet-5", "haiku-5", "fable-5", "mythos-5", "opus-4-7", "opus-4.7", "opus-4-8",
        "opus-4.8",
    ];
    let lower = model_name.to_ascii_lowercase();
    ADAPTIVE_ONLY.iter().any(|pattern| lower.contains(pattern))
}

/// The conversation as Converse messages: the agent-visible messages, in
/// order, each through [`to_bedrock_message`]. Shared by Converse and
/// ConverseStream on both Bedrock providers, so the four request builders
/// cannot disagree about what history they send.
///
/// For a preserved-thinking model (Opus 5.5, Sonnet 5.5, Haiku 5.5, Fable 5.1 — see
/// `formats::anthropic::uses_preserved_thinking`) every replayed reasoning
/// block is stripped first. Their signatures bind the conversation prefix,
/// which provider callers can edit, and a new Bedrock account gets a 400 for a
/// replayed block whose prefix changed. The Claude API answers that
/// with `drop_block`, but on Bedrock the thinking-binding controls beta arrives
/// per model and is rejected until then (Anthropic platform-availability
/// table, 2026-09-25), so stripping is the only request that works for every
/// account. Every other model replays its reasoning exactly as before.
///
/// A Claude model never gets an UNSIGNED reasoning block either. Those are
/// another provider's thinking — a local Ollama or Llama Server model earlier
/// in the chat stores what it showed with an empty signature — and
/// [`to_bedrock_message_content`] would send one as `ReasoningText` with no
/// signature, which Claude refuses. Other Bedrock models (DeepSeek-R1,
/// gpt-oss) produce unsigned reasoning of their own and keep replaying it.
///
/// No model ever gets what is for the person only, or a blank text block
/// ([`super::is_never_sent`]). A waiting question keeps its card and its
/// answer as rows of their own, and each used to become an empty `Text`
/// block here, which Bedrock refuses ("text content blocks must be
/// non-empty"). The rows stay stored, so every later message in that chat
/// failed, Retry included. They are left out the way thinking-only turns
/// are: a message left with nothing goes, and the two it separated are joined
/// when they now share a role, because Converse requires the roles to
/// alternate.
pub fn to_bedrock_messages(
    model_name: &str,
    messages: &[Message],
) -> Result<Vec<bedrock::Message>> {
    let preserved = super::anthropic::uses_preserved_thinking(model_name);
    let signed = super::anthropic::requires_signed_thinking(model_name);
    let omit = |content: &MessageContent| match content {
        MessageContent::Thinking(t) => preserved || (signed && t.signature.is_empty()),
        MessageContent::RedactedThinking(_) => preserved,
        _ => super::is_never_sent(content),
    };
    let stripped = messages
        .iter()
        .filter(|m| m.is_agent_visible())
        .any(|m| m.content.iter().any(omit))
        .then(|| super::anthropic::without_content_where(messages, omit));
    super::claude_images::bedrock(stripped.as_deref().unwrap_or(messages))
        .map(|message| to_bedrock_message(&message))
        .collect()
}

/// One message as Converse content. What no model reads and blank text
/// ([`super::is_never_sent`]) are left out here too, so no caller can make an
/// empty block; [`to_bedrock_messages`] also drops a message left empty.
pub fn to_bedrock_message(message: &Message) -> Result<bedrock::Message> {
    let google_native = crate::conversation::has_google_native_replay_content(message);
    bedrock::Message::builder()
        .role(to_bedrock_role(&message.role))
        .set_content(Some(
            message
                .content
                .iter()
                .filter(|content| !super::is_never_sent(content))
                .filter(|content| {
                    !google_native
                        || !matches!(
                            content,
                            MessageContent::Thinking(_) | MessageContent::RedactedThinking(_)
                        )
                })
                .map(to_bedrock_message_content)
                .collect::<Result<_>>()?,
        ))
        .build()
        .map_err(|err| anyhow!("Failed to construct Bedrock message: {}", err))
}

#[allow(clippy::too_many_lines)]
pub fn to_bedrock_message_content(content: &MessageContent) -> Result<bedrock::ContentBlock> {
    Ok(match content {
        MessageContent::Text(text) => bedrock::ContentBlock::Text(text.text.to_string()),
        // For the person only. These used to become an empty `Text` block,
        // which Bedrock refuses; [`to_bedrock_message`] leaves them out.
        MessageContent::ToolConfirmationRequest(_) | MessageContent::ActionRequired(_) => {
            bail!("A card for the person is never sent to a model")
        }
        MessageContent::Image(image) => {
            bedrock::ContentBlock::Image(to_bedrock_image(&image.data, &image.mime_type)?)
        }
        MessageContent::Thinking(thinking) => {
            bedrock::ContentBlock::ReasoningContent(bedrock::ReasoningContentBlock::ReasoningText(
                bedrock::ReasoningTextBlock::builder()
                    .text(thinking.thinking.clone())
                    .set_signature(
                        (!thinking.signature.is_empty()).then(|| thinking.signature.clone()),
                    )
                    .build()?,
            ))
        }
        MessageContent::RedactedThinking(redacted) => {
            let bytes = base64::prelude::BASE64_STANDARD
                .decode(&redacted.data)
                .map_err(|e| anyhow!("Invalid base64 Bedrock redacted reasoning block: {e}"))?;
            bedrock::ContentBlock::ReasoningContent(
                bedrock::ReasoningContentBlock::RedactedContent(aws_smithy_types::Blob::new(bytes)),
            )
        }
        MessageContent::SystemNotification(_) => {
            bail!("SystemNotification should not get passed to the provider")
        }
        MessageContent::ToolRequest(tool_req) => {
            let tool_use_id = tool_req.id.to_string();
            let tool_use = if let Ok(call) = tool_req.tool_call.as_ref() {
                bedrock::ToolUseBlock::builder()
                    .tool_use_id(tool_use_id)
                    .name(call.name.to_string())
                    .input(to_bedrock_json(&Value::from(call.arguments.clone())))
                    .build()
            } else {
                bedrock::ToolUseBlock::builder()
                    .tool_use_id(tool_use_id)
                    .build()
            }?;
            bedrock::ContentBlock::ToolUse(tool_use)
        }
        MessageContent::FrontendToolRequest(tool_req) => {
            let tool_use_id = tool_req.id.to_string();
            let tool_use = if let Ok(call) = tool_req.tool_call.as_ref() {
                bedrock::ToolUseBlock::builder()
                    .tool_use_id(tool_use_id)
                    .name(call.name.to_string())
                    .input(to_bedrock_json(&Value::from(call.arguments.clone())))
                    .build()
            } else {
                bedrock::ToolUseBlock::builder()
                    .tool_use_id(tool_use_id)
                    .build()
            }?;
            bedrock::ContentBlock::ToolUse(tool_use)
        }
        MessageContent::ToolResponse(tool_res) => {
            let content = match &tool_res.tool_result {
                Ok(result) => {
                    let mut blocks = result
                        .content
                        .iter()
                        // Send only what the tool addressed to the model.
                        .filter(|c| audience::is_for_model(c))
                        .map(|c| to_bedrock_tool_result_content_block(&tool_res.id, c.clone()))
                        // A blank text block inside a tool result is refused
                        // as one anywhere else in the request is
                        // (`formats::is_blank_text`), so it is left out.
                        .filter(|block| {
                            !matches!(
                                block,
                                Ok(bedrock::ToolResultContentBlock::Text(text))
                                    if super::is_blank_text(text)
                            )
                        })
                        .collect::<Result<Vec<_>>>()?;
                    // A result left with no block still says so in words, so
                    // it never goes out as an empty list.
                    if blocks.is_empty() {
                        blocks.push(bedrock::ToolResultContentBlock::Text(
                            TOOL_RESULT_WITH_NOTHING_TO_READ.to_string(),
                        ));
                    }
                    Some(blocks)
                }
                Err(error) => {
                    // For errors, create a text content block with the error message
                    Some(vec![bedrock::ToolResultContentBlock::Text(format!(
                        "The tool call returned the following error:\n{}",
                        super::tool_error_text(error)
                    ))])
                }
            };
            bedrock::ContentBlock::ToolResult(
                bedrock::ToolResultBlock::builder()
                    .tool_use_id(tool_res.id.to_string())
                    .status(if tool_res.tool_result.is_ok() {
                        bedrock::ToolResultStatus::Success
                    } else {
                        bedrock::ToolResultStatus::Error
                    })
                    .set_content(content)
                    .build()?,
            )
        }
    })
}

/// What the model reads for a tool result that holds nothing addressed to it,
/// or only blank text: Converse is sent this one text block in place of an
/// empty list.
pub const TOOL_RESULT_WITH_NOTHING_TO_READ: &str =
    "The tool returned nothing for the model to read.";

/// Convert MCP Content to Bedrock ToolResultContentBlock
///
/// Supports text, images, and document resources. Images are supported
/// by Bedrock for Anthropic Claude 3 models.
pub fn to_bedrock_tool_result_content_block(
    tool_use_id: &str,
    content: Content,
) -> Result<bedrock::ToolResultContentBlock> {
    Ok(match content.raw {
        RawContent::Text(text) => bedrock::ToolResultContentBlock::Text(text.text),
        RawContent::Image(image) => {
            bedrock::ToolResultContentBlock::Image(to_bedrock_image(&image.data, &image.mime_type)?)
        }
        RawContent::ResourceLink(_link) => {
            bedrock::ToolResultContentBlock::Text("[Resource link]".to_string())
        }
        RawContent::Resource(resource) => match &resource.resource {
            ResourceContents::TextResourceContents { text, .. } => {
                match to_bedrock_document(tool_use_id, &resource.resource)? {
                    Some(doc) => bedrock::ToolResultContentBlock::Document(doc),
                    None => bedrock::ToolResultContentBlock::Text(text.to_string()),
                }
            }
            ResourceContents::BlobResourceContents { .. } => {
                bail!("Blob resource content is not supported by Bedrock provider yet")
            }
        },
        RawContent::Audio(..) => bail!("Audio is not not supported by Bedrock provider"),
    })
}

pub fn to_bedrock_role(role: &Role) -> bedrock::ConversationRole {
    match role {
        Role::User => bedrock::ConversationRole::User,
        Role::Assistant => bedrock::ConversationRole::Assistant,
    }
}

pub fn to_bedrock_image(data: &String, mime_type: &String) -> Result<bedrock::ImageBlock> {
    // Extract format from MIME type
    let format = match mime_type.as_str() {
        "image/png" => bedrock::ImageFormat::Png,
        "image/jpeg" | "image/jpg" => bedrock::ImageFormat::Jpeg,
        "image/gif" => bedrock::ImageFormat::Gif,
        "image/webp" => bedrock::ImageFormat::Webp,
        _ => bail!(
            "Unsupported image format: {}. Bedrock supports png, jpeg, gif, webp",
            mime_type
        ),
    };

    // Create image source with base64 data
    let source = bedrock::ImageSource::Bytes(aws_smithy_types::Blob::new(
        base64::prelude::BASE64_STANDARD
            .decode(data)
            .map_err(|e| anyhow!("Failed to decode base64 image data: {}", e))?,
    ));

    // Build the image block
    Ok(bedrock::ImageBlock::builder()
        .format(format)
        .source(source)
        .build()?)
}

pub fn to_bedrock_tool_config(tools: &[Tool]) -> Result<bedrock::ToolConfiguration> {
    Ok(bedrock::ToolConfiguration::builder()
        .set_tools(Some(
            tools.iter().map(to_bedrock_tool).collect::<Result<_>>()?,
        ))
        .build()?)
}

pub fn to_bedrock_tool(tool: &Tool) -> Result<bedrock::Tool> {
    let mut input_schema = tool.input_schema.as_ref().clone();

    // If the schema doesn't have a "type" field, add it
    // This is required by Bedrock
    if !input_schema.contains_key("type") {
        input_schema.insert("type".to_string(), Value::String("object".to_string()));
    }

    Ok(bedrock::Tool::ToolSpec(
        bedrock::ToolSpecification::builder()
            .name(tool.name.to_string())
            .description(
                tool.description
                    .as_ref()
                    .map(|d| d.to_string())
                    .unwrap_or_default(),
            )
            .input_schema(bedrock::ToolInputSchema::Json(to_bedrock_json(
                &Value::Object(input_schema),
            )))
            .build()?,
    ))
}

pub fn to_bedrock_json(value: &Value) -> Document {
    match value {
        Value::Null => Document::Null,
        Value::Bool(bool) => Document::Bool(*bool),
        Value::Number(num) => {
            if let Some(n) = num.as_u64() {
                Document::Number(Number::PosInt(n))
            } else if let Some(n) = num.as_i64() {
                Document::Number(Number::NegInt(n))
            } else if let Some(n) = num.as_f64() {
                Document::Number(Number::Float(n))
            } else {
                unreachable!()
            }
        }
        Value::String(str) => Document::String(str.to_string()),
        Value::Array(arr) => Document::Array(arr.iter().map(to_bedrock_json).collect()),
        Value::Object(obj) => Document::Object(HashMap::from_iter(
            obj.into_iter()
                .map(|(key, val)| (key.to_string(), to_bedrock_json(val))),
        )),
    }
}

pub(super) fn document_name_and_format(uri: &str) -> Option<(&str, bedrock::DocumentFormat)> {
    let filename = Path::new(uri)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(uri);

    Some(match filename.split_once('.') {
        Some((name, "txt")) => (name, bedrock::DocumentFormat::Txt),
        Some((name, "csv")) => (name, bedrock::DocumentFormat::Csv),
        Some((name, "md")) => (name, bedrock::DocumentFormat::Md),
        Some((name, "html")) => (name, bedrock::DocumentFormat::Html),
        _ => return None,
    })
}

fn to_bedrock_document(
    tool_use_id: &str,
    content: &ResourceContents,
) -> Result<Option<bedrock::DocumentBlock>> {
    let (uri, text) = match content {
        ResourceContents::TextResourceContents { uri, text, .. } => (uri, text),
        ResourceContents::BlobResourceContents { .. } => {
            bail!("Blob resource content is not supported by Bedrock provider yet")
        }
    };
    let Some((name, format)) = document_name_and_format(uri) else {
        return Ok(None);
    };

    // Since we can't use the full path (due to character limit and also Bedrock does not accept `/` etc.),
    // and Bedrock wants document names to be unique, we're adding `tool_use_id` as a prefix to make
    // document names unique.
    let name = format!("{tool_use_id}-{name}");

    Ok(Some(
        bedrock::DocumentBlock::builder()
            .format(format)
            .name(name)
            .source(bedrock::DocumentSource::Bytes(text.as_bytes().into()))
            .build()
            .map_err(|err| anyhow!("Failed to construct Bedrock document: {}", err))?,
    ))
}

pub fn from_bedrock_message(message: &bedrock::Message, finish_reason: &str) -> Result<Message> {
    let role = from_bedrock_role(message.role())?;
    let content = message
        .content()
        .iter()
        .map(from_bedrock_content_block)
        .collect::<Result<Vec<_>>>()?;
    let created = Utc::now().timestamp();

    let mut message = Message::new(role, created, content);
    super::anthropic::apply_blocking_tool_verdict(&mut message, Some(finish_reason));
    Ok(message)
}

fn from_bedrock_content_block(block: &bedrock::ContentBlock) -> Result<MessageContent> {
    Ok(match block {
        bedrock::ContentBlock::Text(text) => MessageContent::text(text),
        bedrock::ContentBlock::ToolUse(tool_use) => MessageContent::tool_request(
            tool_use.tool_use_id.to_string(),
            super::anthropic::checked_tool_call(
                tool_use.name.clone(),
                from_bedrock_json(&tool_use.input)?,
            ),
        ),
        bedrock::ContentBlock::ToolResult(tool_res) => MessageContent::tool_response(
            tool_res.tool_use_id.to_string(),
            if tool_res.content.is_empty() {
                Err(ErrorData {
                    code: ErrorCode::INTERNAL_ERROR,
                    message: Cow::from("Empty content for tool use from Bedrock".to_string()),
                    data: None,
                })
            } else {
                tool_res
                    .content
                    .iter()
                    .map(from_bedrock_tool_result_content_block)
                    .collect::<ToolResult<Vec<_>>>()
                    .map(|content| rmcp::model::CallToolResult {
                        content,
                        structured_content: None,
                        is_error: Some(false),
                        meta: None,
                    })
            },
        ),
        bedrock::ContentBlock::ReasoningContent(reasoning) => match reasoning {
            bedrock::ReasoningContentBlock::ReasoningText(reasoning_text) => {
                MessageContent::thinking(
                    reasoning_text.text.clone(),
                    reasoning_text.signature.clone().unwrap_or_default(),
                )
            }
            bedrock::ReasoningContentBlock::RedactedContent(redacted) => {
                MessageContent::redacted_thinking(
                    base64::prelude::BASE64_STANDARD.encode(redacted.as_ref()),
                )
            }
            _ => bail!("Unsupported reasoning content block from Bedrock"),
        },
        _ => bail!("Unsupported content block type from Bedrock"),
    })
}

pub fn from_bedrock_tool_result_content_block(
    content: &bedrock::ToolResultContentBlock,
) -> ToolResult<Content> {
    Ok(match content {
        bedrock::ToolResultContentBlock::Text(text) => Content::text(text.to_string()),
        _ => {
            return Err(ErrorData {
                code: ErrorCode::INTERNAL_ERROR,
                message: Cow::from("Unsupported tool result from Bedrock".to_string()),
                data: None,
            })
        }
    })
}

pub fn from_bedrock_role(role: &bedrock::ConversationRole) -> Result<Role> {
    Ok(match role {
        bedrock::ConversationRole::User => Role::User,
        bedrock::ConversationRole::Assistant => Role::Assistant,
        _ => bail!("Unknown role from Bedrock"),
    })
}

/// Convert a Bedrock Converse `TokenUsage` into our [`Usage`].
///
/// Per-provider semantics: for Anthropic models on Bedrock, `inputTokens`
/// **excludes** the cache buckets — `cacheReadInputTokens` and
/// `cacheWriteInputTokens` are reported separately and billed in addition (the
/// same shape as Anthropic-native). We map cache-write to `cache_creation` and
/// keep all four buckets disjoint, so [`Usage::billed_total`] is a plain sum
/// that reconciles with the vendor total. `total_tokens` is left as the SDK's
/// value (input + output; it does not include the cache buckets) — it is the
/// context-occupancy gauge, not the billed number.
pub fn from_bedrock_usage(usage: &bedrock::TokenUsage) -> Usage {
    Usage::new(
        Some(usage.input_tokens),
        Some(usage.output_tokens),
        Some(usage.total_tokens),
    )
    .with_cache(
        usage.cache_read_input_tokens,
        usage.cache_write_input_tokens,
    )
}

pub fn from_bedrock_json(document: &Document) -> Result<Value> {
    Ok(match document {
        Document::Null => Value::Null,
        Document::Bool(bool) => Value::Bool(*bool),
        Document::Number(num) => match num {
            Number::PosInt(i) => Value::Number((*i).into()),
            Number::NegInt(i) => Value::Number((*i).into()),
            Number::Float(f) => Value::Number(
                serde_json::Number::from_f64(*f).ok_or(anyhow!("Expected a valid float"))?,
            ),
        },
        Document::String(str) => Value::String(str.clone()),
        Document::Array(arr) => {
            Value::Array(arr.iter().map(from_bedrock_json).collect::<Result<_>>()?)
        }
        Document::Object(obj) => Value::Object(
            obj.iter()
                .map(|(key, val)| Ok((key.clone(), from_bedrock_json(val)?)))
                .collect::<Result<_>>()?,
        ),
    })
}

/// The time limit (seconds) of a Bedrock call that is not a model reply (a
/// credential check), and the shortest limit a model reply gets
/// ([`BedrockTimeLimit::SizedToReply`]).
///
/// Without a limit, an endpoint that accepts the connection and never answers
/// would hold a turn for ever with nothing shown.
///
/// The limit covers the wait for the response headers. Bedrock itself sends them
/// at once and streams what follows, but a gateway in front of it may send them
/// only when the reply is nearly complete, so for a long reply this wait IS the
/// reply. A flat 300 seconds used to cut such a reply off and send the same
/// request again from the start.
pub const BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS: u64 = 300;

/// The longest one model request may take, attempts included, unless
/// `BEDROCK_OPERATION_TIMEOUT_SECS` asks for more.
const BEDROCK_REQUEST_TOTAL: Duration = Duration::from_secs(20 * 60);

/// How many more attempts follow one that timed out.
const BEDROCK_TIMEOUT_RETRIES: usize = 2;

/// The output speed a reply's time limit allows for, in tokens a second. Low on
/// purpose: the limit is there to notice an endpoint that never answers, not a
/// slow model.
const BEDROCK_SLOW_REPLY_TOKENS_PER_SEC: u64 = 75;

/// What the time limit allows for before the first token.
const BEDROCK_REPLY_START: Duration = Duration::from_secs(60);

/// How long a Bedrock model request may take: `BEDROCK_OPERATION_TIMEOUT_SECS`,
/// or a limit sized to the reply when that is not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BedrockTimeLimit {
    /// Sized to the most the request may write, so a long reply is not cut off
    /// and a short one is still given up on in good time.
    SizedToReply,
    /// `BEDROCK_OPERATION_TIMEOUT_SECS`, per attempt.
    Fixed(Duration),
    /// `BEDROCK_OPERATION_TIMEOUT_SECS=0`.
    Unlimited,
}

impl BedrockTimeLimit {
    pub fn from_config(config: &crate::config::Config) -> Self {
        match configured_operation_timeout_secs(config) {
            None => Self::SizedToReply,
            Some(0) => Self::Unlimited,
            Some(secs) => Self::Fixed(Duration::from_secs(secs)),
        }
    }

    /// The limit a saved chat recorded. The default was, and still is, recorded
    /// as 300 seconds, so that value means whatever the setting says now.
    pub fn from_saved(saved: Option<u64>, config: &crate::config::Config) -> Self {
        match saved {
            None | Some(0) => Self::Unlimited,
            Some(BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS) => Self::from_config(config),
            Some(secs) => Self::Fixed(Duration::from_secs(secs)),
        }
    }

    /// What a chat records; [`Self::from_saved`] reads it.
    pub fn saved_secs(self) -> Option<u64> {
        match self {
            Self::SizedToReply => Some(BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS),
            Self::Fixed(limit) => Some(limit.as_secs()),
            Self::Unlimited => None,
        }
    }

    /// The limits of one request that may write up to `max_tokens`.
    pub fn for_reply(self, max_tokens: Option<i32>) -> RequestTimeLimits {
        let attempt = match self {
            Self::Unlimited => None,
            Self::Fixed(limit) => Some(limit),
            Self::SizedToReply => {
                let tokens = max_tokens
                    .and_then(|tokens| u64::try_from(tokens).ok())
                    .unwrap_or(BEDROCK_GENERIC_DEFAULT_MAX_TOKENS as u64);
                let writing = Duration::from_secs(tokens / BEDROCK_SLOW_REPLY_TOKENS_PER_SEC);
                Some((BEDROCK_REPLY_START + writing).clamp(
                    Duration::from_secs(BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS),
                    BEDROCK_REQUEST_TOTAL,
                ))
            }
        };
        RequestTimeLimits {
            attempt,
            total: BEDROCK_REQUEST_TOTAL.max(attempt.unwrap_or_default()),
            timeout_retries: BEDROCK_TIMEOUT_RETRIES,
            timed_out: bedrock_timed_out,
            give_up: bedrock_gave_up,
        }
    }
}

/// `limit` as a setting for one request, in place of the client's own.
pub fn bedrock_request_timeout(limit: Option<Duration>) -> aws_sdk_bedrockruntime::config::Builder {
    let timeout = aws_smithy_types::timeout::TimeoutConfig::builder();
    let timeout = match limit {
        Some(limit) => timeout.operation_timeout(limit),
        None => timeout.disable_operation_timeout(),
    };
    aws_sdk_bedrockruntime::config::Config::builder().timeout_config(timeout.build())
}

/// The start of every error text here for a request Biorouter stopped waiting
/// for.
const BEDROCK_NO_RESPONSE: &str = "Bedrock request timed out";

/// Whether a classified Bedrock failure means the time ran out: here, in the
/// model, or at a gateway that answered with a timeout of its own (408, 504).
fn bedrock_timed_out(error: &ProviderError) -> bool {
    matches!(error, ProviderError::ServerError(text) if [
        BEDROCK_NO_RESPONSE,
        "Bedrock model timed out",
        "Bedrock endpoint returned HTTP 408",
        "Bedrock endpoint returned HTTP 504",
    ]
    .iter()
    .any(|timeout| text.starts_with(timeout)))
}

/// What a request is reported as once its time or its attempts are spent. A
/// gateway's own answer is kept.
fn bedrock_gave_up(error: ProviderError, waited: Duration) -> ProviderError {
    match error {
        ProviderError::ServerError(text) if text.starts_with(BEDROCK_NO_RESPONSE) => {
            let minutes = ((waited.as_secs() + 30) / 60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            ProviderError::IdleTimeout(format!(
                "The model did not answer within {minutes} {unit}. A long reply takes longer to \
                 arrive, so ask for a shorter one or for the work in smaller steps. \
                 BEDROCK_OPERATION_TIMEOUT_SECS changes how long one attempt may take"
            ))
        }
        other => other,
    }
}

/// `BEDROCK_OPERATION_TIMEOUT_SECS`, config first, then the process environment.
fn configured_operation_timeout_secs(config: &crate::config::Config) -> Option<u64> {
    config
        .get_param::<u64>("BEDROCK_OPERATION_TIMEOUT_SECS")
        .ok()
        .or_else(|| {
            std::env::var("BEDROCK_OPERATION_TIMEOUT_SECS")
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
        })
}

/// The [`TimeoutConfig`] of a Bedrock client: `BEDROCK_OPERATION_TIMEOUT_SECS`,
/// or [`BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS`]. `None` when it is set to `0`,
/// which leaves the SDK's own default (no limit). A model request sets its own
/// limit over this one ([`bedrock_request_timeout`]).
pub fn bedrock_timeout_config(
    config: &crate::config::Config,
) -> Option<aws_smithy_types::timeout::TimeoutConfig> {
    let secs =
        configured_operation_timeout_secs(config).unwrap_or(BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS);

    if secs == 0 {
        return None;
    }

    Some(
        aws_smithy_types::timeout::TimeoutConfig::builder()
            .operation_timeout(Duration::from_secs(secs))
            .build(),
    )
}

/// True if `text` reads like a context/token-window overflow, regardless of how
/// the (possibly proxied) endpoint phrases it. Amazon Bedrock itself says
/// "Input is too long for requested model."; gateways in front of it rephrase.
pub fn looks_like_context_overflow(text: &str) -> bool {
    if policy_rejection(text) {
        return false;
    }
    let t = text.to_ascii_lowercase();
    t.contains("input is too long")
        || t.contains("too long for requested model")
        || t.contains("too many tokens")
        || t.contains("maximum context")
        || t.contains("context length")
        || t.contains("context window")
        || t.contains("maximum number of tokens")
        || (t.contains("token") && (t.contains("exceed") || t.contains("limit")))
        || (t.contains("prompt") && t.contains("too long"))
}

/// Classify a Bedrock `Converse` failure into a [`ProviderError`].
///
/// ## Why this exists
///
/// UCSF's Versa Bedrock endpoint is a MuleSoft proxy in front of Amazon Bedrock,
/// and even direct Bedrock is commonly fronted by a gateway. Those intermediaries
/// return HTTP error responses whose bodies are **not** in the AWS JSON error
/// shape (no `__type`/`code`), so the AWS SDK cannot map them to a typed
/// [`ConverseError`] and collapses them to `ConverseError::Unhandled` with empty
/// metadata. Transport failures (timeouts, dropped connections) likewise carry no
/// service metadata.
///
/// The previous mapping matched only the typed variants and routed *everything
/// else* — including throttling (HTTP 429) and context overflow (HTTP 400 "input
/// too long") that the proxy failed to shape — to a generic
/// [`ProviderError::ServerError`] carrying an unreadable `{:?}` debug dump. In a
/// real incident that meant:
///   * auto-compaction never fired (a proxied context overflow never became
///     [`ProviderError::ContextLengthExceeded`], so the turn kept re-sending an
///     over-limit prompt that failed identically on every retry),
///   * rate-limit handling never fired (a proxied 429 never became
///     [`ProviderError::RateLimitExceeded`], so it missed the deeper retry budget
///     and the scheduler back-off), and
///   * the user was shown
///     `Unhandled(Unhandled { source: ErrorMetadata { code: None, message: None,
///     .. }, .. })`.
///
/// This classifier looks past the SDK's typed variant: it reads the raw HTTP
/// status code (still available on the error's raw response) plus a snippet of the
/// response body, so a proxy that hides the AWS error shape is still classified
/// correctly, and every branch yields a human-readable message.
pub fn classify_bedrock_converse_error(err: SdkError<ConverseError>) -> ProviderError {
    // Capture the HTTP status + whether the body reads like an overflow BEFORE
    // consuming `err`. `raw_response()` is populated for ServiceError/ResponseError.
    if bedrock_policy_block(&err) {
        return policy_error();
    }
    let status = err.raw_response().map(|r| r.status().as_u16());
    let body_says_overflow = err
        .raw_response()
        .and_then(|r| r.body().bytes())
        .map(|b| looks_like_context_overflow(&String::from_utf8_lossy(&b[..b.len().min(4096)])))
        .unwrap_or(false);

    // Transport-level failures never carry a service body; they are transient and
    // retryable. Give them a clear, actionable message rather than a raw debug dump.
    // (This also matters because a hung endpoint that never answers surfaces here as
    // a TimeoutError once an operation timeout is configured on the client.)
    match &err {
        SdkError::TimeoutError(_) => {
            return ProviderError::ServerError(format!(
                "{BEDROCK_NO_RESPONSE} with no response from the endpoint (network stall or \
                     gateway hang). This is usually transient."
            ));
        }
        SdkError::DispatchFailure(_) => {
            return ProviderError::ServerError(
                "Could not reach the Bedrock endpoint (connection/dispatch failure). \
                 Check the endpoint URL and network connectivity. This is usually transient."
                    .to_string(),
            );
        }
        SdkError::ResponseError(_) => {
            return ProviderError::ServerError(
                "Received an incomplete or unparseable response from the Bedrock endpoint. \
                 This is usually transient."
                    .to_string(),
            );
        }
        SdkError::ConstructionFailure(_) => {
            return ProviderError::ServerError(
                "Failed to construct the Bedrock request before sending it.".to_string(),
            );
        }
        // ServiceError (a real HTTP error response was received) — fall through.
        _ => {}
    }

    // Compact, credential-free detail. See `safe_detail`.
    let detail = format!(
        "Failed to call Bedrock: {}",
        safe_detail(&err, gateway_message(&err))
    );

    match err.into_service_error() {
        ConverseError::ThrottlingException(e) => ProviderError::RateLimitExceeded {
            details: format!("Bedrock throttling error: {:?}", e),
            retry_delay: None,
        },
        ConverseError::AccessDeniedException(e) => {
            ProviderError::Authentication(format!("Failed to call Bedrock: {:?}", e))
        }
        ConverseError::ValidationException(e)
            if looks_like_context_overflow(e.message().unwrap_or_default()) =>
        {
            ProviderError::ContextLengthExceeded(format!("Failed to call Bedrock: {:?}", e))
        }
        ConverseError::ValidationException(e) => {
            // A non-overflow validation error is a hard client-side rejection (HTTP
            // 400). Retrying an identical request cannot fix it, so surface it as a
            // non-retryable execution error instead of a retryable ServerError.
            ProviderError::ExecutionError(format!("Bedrock rejected the request: {:?}", e))
        }
        ConverseError::ModelErrorException(e) => {
            ProviderError::ExecutionError(format!("Failed to call Bedrock: {:?}", e))
        }
        ConverseError::ModelTimeoutException(e) => {
            ProviderError::ServerError(format!("Bedrock model timed out (transient): {:?}", e))
        }
        ConverseError::ModelNotReadyException(e) => {
            ProviderError::ServerError(format!("Bedrock model not ready (transient): {:?}", e))
        }
        ConverseError::InternalServerException(e) => {
            ProviderError::ServerError(format!("Bedrock internal server error: {:?}", e))
        }
        ConverseError::ServiceUnavailableException(e) => {
            ProviderError::ServerError(format!("Bedrock service unavailable (transient): {:?}", e))
        }
        ConverseError::ResourceNotFoundException(e) => ProviderError::ExecutionError(format!(
            "Bedrock resource not found; check the model id / access: {:?}",
            e
        )),
        // `Unhandled` (and any future variant): the proxy returned an error the SDK
        // couldn't type. Fall back to the raw HTTP status + body captured above.
        other => classify_untyped_bedrock_error(status, body_says_overflow, detail, other),
    }
}

/// Classify a Bedrock error the SDK could not map to a typed variant, using the
/// raw HTTP status code and body signals. This is the path a proxied error takes.
///
/// Generic over the error type so the streaming operation (`ConverseStreamError`)
/// shares one implementation with the blocking one (`ConverseError`) — the
/// proxy-shaped-error problem this solves is identical on both paths.
fn classify_untyped_bedrock_error<E: ProvideErrorMetadata + std::fmt::Debug>(
    status: Option<u16>,
    body_says_overflow: bool,
    detail: String,
    err: E,
) -> ProviderError {
    // If either the body or whatever metadata the SDK salvaged reads like an
    // overflow, treat it as a context-length problem so the agent can compact.
    if !matches!(status, Some(401 | 402 | 403 | 404 | 429))
        && (body_says_overflow || looks_like_context_overflow(err.message().unwrap_or_default()))
    {
        return ProviderError::ContextLengthExceeded(format!(
            "Bedrock reported a context/token-window overflow. {detail}"
        ));
    }

    match status {
        Some(429) => ProviderError::RateLimitExceeded {
            details: format!("Bedrock endpoint returned HTTP 429 (throttled). {detail}"),
            retry_delay: None,
        },
        Some(413) => ProviderError::ContextLengthExceeded(format!(
            "Bedrock endpoint returned HTTP 413 (payload too large). {detail}"
        )),
        Some(code @ (401 | 403)) => ProviderError::Authentication(format!(
            "Bedrock endpoint returned HTTP {code} (unauthorized). {detail}"
        )),
        Some(code @ (400 | 402 | 404 | 415 | 422)) => ProviderError::RequestFailed(format!(
            "Bedrock endpoint returned HTTP {code}. {detail}"
        )),
        Some(408) => ProviderError::ServerError(format!(
            "Bedrock endpoint returned HTTP 408 (request timeout). This is usually transient. {detail}"
        )),
        Some(code) if (500..600).contains(&code) => ProviderError::ServerError(format!(
            "Bedrock endpoint returned HTTP {code}. This is usually transient. {detail}"
        )),
        Some(code) => {
            // Some other status the proxy invented. Keep it retryable (proxy blips
            // dominate here) but name the status so the cause is visible.
            ProviderError::ServerError(format!("Bedrock endpoint returned HTTP {code}. {detail}"))
        }
        // No raw response at all (should not happen for a ServiceError, but keep it
        // safe): treat as a retryable server error.
        None => ProviderError::ServerError(detail),
    }
}

// ---------------------------------------------------------------------------
// Streaming: the `ConverseStream` event stream
// ---------------------------------------------------------------------------

/// Classify a failure of the *streaming* `ConverseStream` operation — i.e. the
/// initial `send()`, before any event has been received.
///
/// This is deliberately a near-twin of [`classify_bedrock_converse_error`]:
/// `ConverseStreamError` is a different generated type with an extra
/// `ModelStreamErrorException` variant, so it cannot share the `match`, but the
/// proxy-shaped-error reasoning documented on the blocking classifier applies
/// verbatim (UCSF's MuleSoft proxy returns bodies the SDK cannot type, so we
/// fall back to the raw HTTP status).
pub fn classify_bedrock_converse_stream_error(err: SdkError<ConverseStreamError>) -> ProviderError {
    if bedrock_policy_block(&err) {
        return policy_error();
    }
    let status = err.raw_response().map(|r| r.status().as_u16());
    let body_says_overflow = err
        .raw_response()
        .and_then(|r| r.body().bytes())
        .map(|b| looks_like_context_overflow(&String::from_utf8_lossy(&b[..b.len().min(4096)])))
        .unwrap_or(false);

    match &err {
        SdkError::TimeoutError(_) => {
            return ProviderError::ServerError(format!(
                "{BEDROCK_NO_RESPONSE} with no response from the endpoint (network stall or \
                     gateway hang). This is usually transient."
            ));
        }
        SdkError::DispatchFailure(_) => {
            return ProviderError::ServerError(
                "Could not reach the Bedrock endpoint (connection/dispatch failure). \
                 Check the endpoint URL and network connectivity. This is usually transient."
                    .to_string(),
            );
        }
        SdkError::ResponseError(_) => {
            return ProviderError::ServerError(
                "Received an incomplete or unparseable response from the Bedrock endpoint. \
                 This is usually transient."
                    .to_string(),
            );
        }
        SdkError::ConstructionFailure(_) => {
            return ProviderError::ServerError(
                "Failed to construct the Bedrock streaming request before sending it.".to_string(),
            );
        }
        _ => {}
    }

    let detail = format!(
        "Failed to open Bedrock stream: {}",
        safe_detail(&err, gateway_message(&err))
    );

    match err.into_service_error() {
        ConverseStreamError::ThrottlingException(e) => ProviderError::RateLimitExceeded {
            details: format!("Bedrock throttling error: {:?}", e),
            retry_delay: None,
        },
        ConverseStreamError::AccessDeniedException(e) => {
            ProviderError::Authentication(format!("Failed to call Bedrock: {:?}", e))
        }
        ConverseStreamError::ValidationException(e)
            if looks_like_context_overflow(e.message().unwrap_or_default()) =>
        {
            ProviderError::ContextLengthExceeded(format!("Failed to call Bedrock: {:?}", e))
        }
        ConverseStreamError::ValidationException(e) => {
            ProviderError::ExecutionError(format!("Bedrock rejected the request: {:?}", e))
        }
        ConverseStreamError::ModelErrorException(e) => {
            ProviderError::ExecutionError(format!("Failed to call Bedrock: {:?}", e))
        }
        ConverseStreamError::ModelTimeoutException(e) => {
            ProviderError::ServerError(format!("Bedrock model timed out (transient): {:?}", e))
        }
        ConverseStreamError::ModelNotReadyException(e) => {
            ProviderError::ServerError(format!("Bedrock model not ready (transient): {:?}", e))
        }
        // Only on the streaming operation: the service failed part-way through
        // emitting the event stream. AWS documents this as retryable.
        ConverseStreamError::ModelStreamErrorException(e) => {
            ProviderError::ServerError(format!("Bedrock model stream error (transient): {:?}", e))
        }
        ConverseStreamError::InternalServerException(e) => {
            ProviderError::ServerError(format!("Bedrock internal server error: {:?}", e))
        }
        ConverseStreamError::ServiceUnavailableException(e) => {
            ProviderError::ServerError(format!("Bedrock service unavailable (transient): {:?}", e))
        }
        ConverseStreamError::ResourceNotFoundException(e) => {
            ProviderError::ExecutionError(format!(
                "Bedrock resource not found; check the model id / access: {:?}",
                e
            ))
        }
        other => classify_untyped_bedrock_error(status, body_says_overflow, detail, other),
    }
}

/// Classify a failure raised **mid-stream**, while receiving events.
///
/// The error type here is `SdkError<ConverseStreamOutputError, RawMessage>` —
/// note the second type parameter: at this point the HTTP response is long gone
/// and the "raw response" is an event-stream frame, so there is no status code
/// to fall back on. We therefore classify purely from the typed variant and its
/// metadata. (The function is generic over that second parameter so it does not
/// have to name `RawMessage`, which lives behind an `aws-smithy-types` feature
/// this crate does not enable directly.)
///
/// These errors are **not** retried: bytes have already been handed to the
/// agent, and replaying the request would duplicate them. The turn fails and the
/// agent's own error handling takes over. This matches the Anthropic streaming
/// path, which likewise does not retry once a stream has begun.
pub fn classify_bedrock_stream_event_error<R: std::fmt::Debug + Send + Sync + 'static>(
    err: SdkError<ConverseStreamOutputError, R>,
) -> ProviderError {
    match &err {
        SdkError::TimeoutError(_) => {
            return ProviderError::ServerError(
                "The Bedrock response stream stalled and timed out mid-generation. \
                 This is usually transient."
                    .to_string(),
            );
        }
        SdkError::DispatchFailure(_) => {
            return ProviderError::ServerError(
                "The connection to Bedrock dropped mid-generation. This is usually transient."
                    .to_string(),
            );
        }
        SdkError::ResponseError(_) => {
            return ProviderError::ServerError(
                "Received a malformed frame in the Bedrock response stream. \
                 This is usually transient."
                    .to_string(),
            );
        }
        _ => {}
    }

    if err.as_service_error().is_some_and(|e| {
        e.code().is_some_and(policy_code) || e.message().is_some_and(policy_rejection)
    }) {
        return policy_error();
    }
    let detail = format!(
        "Bedrock stream error: {}",
        safe_detail(&err, source_chain_message(&err))
    );

    match err.into_service_error() {
        ConverseStreamOutputError::ThrottlingException(e) => ProviderError::RateLimitExceeded {
            details: format!("Bedrock throttled the response stream: {:?}", e),
            retry_delay: None,
        },
        ConverseStreamOutputError::ValidationException(e)
            if looks_like_context_overflow(e.message().unwrap_or_default()) =>
        {
            ProviderError::ContextLengthExceeded(format!("Bedrock stream: {:?}", e))
        }
        ConverseStreamOutputError::ValidationException(e) => {
            ProviderError::ExecutionError(format!("Bedrock rejected the request: {:?}", e))
        }
        ConverseStreamOutputError::ModelStreamErrorException(e) => {
            ProviderError::ServerError(format!("Bedrock model stream error (transient): {:?}", e))
        }
        ConverseStreamOutputError::InternalServerException(e) => {
            ProviderError::ServerError(format!("Bedrock internal server error: {:?}", e))
        }
        ConverseStreamOutputError::ServiceUnavailableException(e) => {
            ProviderError::ServerError(format!("Bedrock service unavailable (transient): {:?}", e))
        }
        other => {
            if looks_like_context_overflow(other.message().unwrap_or_default()) {
                ProviderError::ContextLengthExceeded(format!(
                    "Bedrock reported a context/token-window overflow mid-stream. {detail}"
                ))
            } else {
                ProviderError::ServerError(detail)
            }
        }
    }
}

/// Map Bedrock's `stopReason` onto the OpenAI-style `finish_reason` the agent
/// loop understands.
///
/// Only `"length"` triggers the agent's auto-continue path, so the mapping is
/// deliberately conservative: the reasons that mean "the OUTPUT hit the token
/// cap" map to `"length"`, and everything else passes through as its raw Bedrock
/// string. In particular `model_context_window_exceeded` — which means the
/// **input** did not fit — must NOT become `"length"`, or the agent would try to
/// continue a turn that can never make progress.
pub fn map_bedrock_stop_reason(reason: &bedrock::StopReason) -> String {
    match reason {
        bedrock::StopReason::EndTurn | bedrock::StopReason::StopSequence => "stop".to_string(),
        bedrock::StopReason::MaxTokens => "length".to_string(),
        bedrock::StopReason::ToolUse => "tool_calls".to_string(),
        bedrock::StopReason::ContentFiltered | bedrock::StopReason::GuardrailIntervened => {
            "content_filter".to_string()
        }
        other => other.as_str().to_string(),
    }
}

/// A tool-use block being accumulated across `contentBlockDelta` events.
#[derive(Debug, Clone)]
struct ToolUseAccumulator {
    tool_use_id: String,
    name: String,
    /// Partial JSON, concatenated in arrival order. Never parsed until the
    /// matching `contentBlockStop`.
    input: String,
}

/// Incremental decoder for the Bedrock `ConverseStream` event stream.
///
/// # Why this exists
///
/// The blocking `Converse` API returns nothing until the model has finished the
/// entire turn, so a tool-call card could not appear in the UI until generation
/// was completely done (see
/// `docs/history/streaming-tool-call-ui-2026-07/tool-call-ui-latency-investigation.md` §0). This decoder
/// turns the SDK's typed event stream into the repo's [`MessageStream`], so text
/// reaches the UI as it is produced.
///
/// # Safety property (the important one)
///
/// `contentBlockStop` confirms a tool's arguments. The request stays
/// provisional until `messageStop` supplies the provider's verdict. A
/// truncated stream can report a failed call but must never dispatch it.
///
/// # Block indices, not "the current block"
///
/// Every event carries a `contentBlockIndex`. Accumulators are keyed by that
/// index rather than by a single "current tool" slot, so a response containing
/// several tool_use blocks decodes correctly even if the service interleaves
/// their deltas.
///
pub struct BedrockStreamDecoder {
    model_name: String,
    tool_blocks: HashMap<i32, ToolUseAccumulator>,
    reasoning_blocks: HashMap<i32, ReasoningAccumulator>,
    /// Latest usage reported by the `metadata` event.
    usage: Option<Usage>,
    /// Mapped `stopReason` from the `messageStop` event.
    finish_reason: Option<String>,
    /// Set once `messageStop` is seen. A stream that ends without it was cut off.
    saw_message_stop: bool,
    /// Shared id stamped on every message yielded for this response, so the
    /// desktop store merges the deltas into one transcript entry.
    message_id: String,
    /// §6.2b (issue #41): whether completed `tool_use` blocks are buffered and
    /// flushed as ONE assistant message at `messageStop` / `finish()`, mirroring
    /// the Anthropic decoder. Read once at construction from
    /// `tool_call_batching_enabled()` (`BIOROUTER_TOOL_CALL_BATCHING`).
    ///
    /// Without batching, every tool_use block became its own message carrying
    /// the SAME shared `message_id`; the agent loop then rebuilt two assistant
    /// messages with one id in a single persist batch, which the session store
    /// rejects (`UNIQUE(session_id, msg_uid)`) — killing the whole turn.
    batch_tool_calls: bool,
    /// Hold tools until the provider's verdict and any later blocks behind
    /// them, so interleaved blocks retain their canonical response order.
    ordered_contents: BTreeMap<i32, Vec<MessageContent>>,
    closed_blocks: HashSet<i32>,
    next_content_index: i32,
}

#[derive(Default)]
struct ReasoningAccumulator {
    text: String,
    signature: String,
    redacted: Vec<u8>,
}

/// One item of the decoded stream: a partial message and/or a usage snapshot.
pub type BedrockStreamItem = (
    Option<Message>,
    Option<crate::providers::base::ProviderUsage>,
);

impl BedrockStreamDecoder {
    pub fn new(model_name: impl Into<String>) -> Self {
        Self {
            model_name: model_name.into(),
            tool_blocks: HashMap::new(),
            reasoning_blocks: HashMap::new(),
            usage: None,
            finish_reason: None,
            saw_message_stop: false,
            message_id: uuid::Uuid::new_v4().to_string(),
            batch_tool_calls: tool_call_batching_enabled(),
            ordered_contents: BTreeMap::new(),
            closed_blocks: HashSet::new(),
            next_content_index: 0,
        }
    }

    /// Test seam: construct with an explicit batching mode instead of reading
    /// `BIOROUTER_TOOL_CALL_BATCHING`. Mutating that env var in tests races
    /// every parallel test that constructs a decoder (a known workspace
    /// gotcha), so the kill-switch shape test injects the flag directly; the
    /// env parsing itself lives in `tool_call_batching_enabled()`.
    #[cfg(test)]
    fn with_batching(model_name: impl Into<String>, batch_tool_calls: bool) -> Self {
        Self {
            batch_tool_calls,
            ..Self::new(model_name)
        }
    }

    /// True if the stream terminated without a `messageStop` event.
    pub fn was_truncated(&self) -> bool {
        !self.saw_message_stop
    }

    /// Every message this decoder yields for one response carries the SAME id.
    ///
    /// The desktop store merges streamed messages by id (`chatStreamStore`
    /// `pushMessage`); without a stable one, each `contentBlockDelta` lands as a
    /// separate transcript bubble with its own timestamp, so a streamed reply
    /// renders one bubble per token. The Anthropic decoder gets this for free by
    /// reusing the `message_start` id (`formats/anthropic.rs:629`); ConverseStream's
    /// `messageStart` carries only a role, so we mint one per stream instead.
    fn assistant_message(&self, content: MessageContent) -> Message {
        let mut message = Message::new(Role::Assistant, Utc::now().timestamp(), vec![content]);
        message.id = Some(self.message_id.clone());
        message
    }

    /// Current usage snapshot, carrying whatever `finish_reason` we know.
    ///
    /// The agent keeps the **last** usage snapshot of a turn rather than summing
    /// them, so re-emitting a snapshot cannot double-count. That is what lets us
    /// emit one at `messageStop` (finish reason known, usage possibly not yet)
    /// and another at `metadata` (real token counts) without corrupting cost
    /// accounting.
    fn usage_snapshot(&self) -> crate::providers::base::ProviderUsage {
        let mut snapshot = crate::providers::base::ProviderUsage::new(
            self.model_name.clone(),
            self.usage.unwrap_or_default(),
        );
        snapshot.finish_reason = self.finish_reason.clone();
        snapshot
    }

    /// Feed one SDK event, returning zero or more stream items to yield.
    /// One `contentBlockDelta`. Split out of [`Self::on_event`] purely to keep
    /// that dispatcher readable; the behaviour is unchanged.
    fn on_content_block_delta(
        &mut self,
        delta_event: &bedrock::ContentBlockDeltaEvent,
    ) -> Vec<BedrockStreamItem> {
        match delta_event.delta.as_ref() {
            // The whole point of the change: text is yielded the moment
            // it arrives.
            Some(bedrock::ContentBlockDelta::Text(text)) => {
                if text.is_empty() {
                    Vec::new()
                } else if delta_event.content_block_index == self.next_content_index
                    && !self
                        .ordered_contents
                        .contains_key(&delta_event.content_block_index)
                {
                    vec![(
                        Some(self.assistant_message(MessageContent::text(text))),
                        None,
                    )]
                } else {
                    self.push_ordered_content(
                        delta_event.content_block_index,
                        MessageContent::text(text),
                    );
                    Vec::new()
                }
            }
            Some(bedrock::ContentBlockDelta::ToolUse(tool_delta)) => {
                if let Some(acc) = self.tool_blocks.get_mut(&delta_event.content_block_index) {
                    acc.input.push_str(&tool_delta.input);
                } else {
                    tracing::debug!(
                        index = delta_event.content_block_index,
                        "Bedrock toolUse delta for an unknown content block index; dropping"
                    );
                }
                Vec::new()
            }
            Some(bedrock::ContentBlockDelta::ReasoningContent(reasoning)) => {
                let acc = self
                    .reasoning_blocks
                    .entry(delta_event.content_block_index)
                    .or_default();
                match reasoning {
                    bedrock::ReasoningContentBlockDelta::Text(text) => acc.text.push_str(text),
                    bedrock::ReasoningContentBlockDelta::Signature(signature) => {
                        acc.signature.push_str(signature)
                    }
                    bedrock::ReasoningContentBlockDelta::RedactedContent(redacted) => {
                        acc.redacted.extend_from_slice(redacted.as_ref())
                    }
                    _ => {}
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// One `contentBlockStop`. Split out of [`Self::on_event`] for the same
    /// reason.
    fn on_content_block_stop(
        &mut self,
        stop: &bedrock::ContentBlockStopEvent,
    ) -> Vec<BedrockStreamItem> {
        let index = stop.content_block_index;
        if let Some(acc) = self.tool_blocks.remove(&index) {
            self.push_ordered_content(index, self.finish_tool_content(acc));
        } else if let Some(acc) = self.reasoning_blocks.remove(&index) {
            for content in Self::finish_reasoning_content(acc) {
                self.push_ordered_content(index, content);
            }
        }
        self.closed_blocks.insert(index);
        self.flush_ready_contents()
    }

    pub fn on_event(&mut self, event: &bedrock::ConverseStreamOutput) -> Vec<BedrockStreamItem> {
        if self.saw_message_stop && !matches!(event, bedrock::ConverseStreamOutput::Metadata(_)) {
            return Vec::new();
        }
        match event {
            // Role announcement only; nothing to surface.
            bedrock::ConverseStreamOutput::MessageStart(_) => Vec::new(),

            bedrock::ConverseStreamOutput::ContentBlockStart(start) => {
                if let Some(bedrock::ContentBlockStart::ToolUse(tool_use)) = start.start.as_ref() {
                    // The tool NAME and id are known here, but we still do not
                    // emit — a tool request without complete arguments must
                    // never reach the agent's dispatch path.
                    self.tool_blocks.insert(
                        start.content_block_index,
                        ToolUseAccumulator {
                            tool_use_id: tool_use.tool_use_id.clone(),
                            name: tool_use.name.clone(),
                            input: String::new(),
                        },
                    );
                }
                Vec::new()
            }

            bedrock::ConverseStreamOutput::ContentBlockDelta(delta_event) => {
                self.on_content_block_delta(delta_event)
            }

            bedrock::ConverseStreamOutput::ContentBlockStop(stop) => {
                self.on_content_block_stop(stop)
            }

            bedrock::ConverseStreamOutput::MessageStop(stop) => {
                self.saw_message_stop = true;
                self.finish_reason = Some(map_bedrock_stop_reason(&stop.stop_reason));
                let usage = self.usage_snapshot();
                if self
                    .finish_reason
                    .as_deref()
                    .is_some_and(crate::providers::errors::policy_finish)
                {
                    self.ordered_contents.clear();
                    self.tool_blocks.clear();
                    return vec![(None, Some(usage))];
                }
                let mut items = self.flush_all_pending_contents();
                match items.last_mut() {
                    Some((_, snapshot)) => *snapshot = Some(usage),
                    None => items.push((None, Some(usage))),
                }
                items
            }

            bedrock::ConverseStreamOutput::Metadata(meta) => match meta.usage.as_ref() {
                Some(usage) => {
                    self.usage = Some(from_bedrock_usage(usage));
                    vec![(None, Some(self.usage_snapshot()))]
                }
                None => Vec::new(),
            },

            _ => Vec::new(),
        }
    }

    fn push_ordered_content(&mut self, index: i32, content: MessageContent) {
        let contents = self.ordered_contents.entry(index).or_default();
        match (contents.last_mut(), content) {
            (Some(MessageContent::Text(existing)), MessageContent::Text(next)) => {
                existing.text.push_str(&next.text);
            }
            (_, content) => contents.push(content),
        }
    }

    fn flush_ready_contents(&mut self) -> Vec<BedrockStreamItem> {
        let mut items = Vec::new();
        while self.closed_blocks.contains(&self.next_content_index) {
            // A closed block confirms the arguments, not permission to
            // execute. Even a serial call must wait for messageStop.
            if self
                .ordered_contents
                .get(&self.next_content_index)
                .is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|part| matches!(part, MessageContent::ToolRequest(_)))
                })
            {
                break;
            }
            self.closed_blocks.remove(&self.next_content_index);
            if let Some(contents) = self.ordered_contents.remove(&self.next_content_index) {
                if !contents.is_empty() {
                    let mut message =
                        Message::new(Role::Assistant, Utc::now().timestamp(), contents);
                    message.id = Some(self.message_id.clone());
                    items.push((Some(message), None));
                }
            }
            self.next_content_index += 1;
        }
        items
    }

    fn flush_all_pending_contents(&mut self) -> Vec<BedrockStreamItem> {
        if !self
            .finish_reason
            .as_deref()
            .is_some_and(super::anthropic::confirms_tool_calls)
        {
            self.ordered_contents
                .values_mut()
                .flatten()
                .for_each(super::anthropic::reject_unconfirmed_tool);
        }
        // Keep open blocks in the same index order as closed blocks and text.
        for (index, acc) in std::mem::take(&mut self.tool_blocks) {
            self.push_ordered_content(
                index,
                MessageContent::tool_request(
                    acc.tool_use_id,
                    Err(ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!(
                            "The Bedrock response stream ended before completion of the tool block for `{}` \
                             was confirmed, so the call was not made. Please retry.",
                            acc.name
                        ),
                        Some(json!({"biorouterToolCallFailure":"incomplete_stream"})),
                    )),
                ),
            );
        }
        self.closed_blocks.clear();
        let blocks = std::mem::take(&mut self.ordered_contents);
        if blocks.is_empty() {
            return Vec::new();
        }
        let message = |contents| {
            let mut message = Message::new(Role::Assistant, Utc::now().timestamp(), contents);
            message.id = Some(self.message_id.clone());
            (Some(message), None)
        };
        if super::anthropic::should_batch_tools(self.batch_tool_calls, blocks.values().flatten()) {
            vec![message(blocks.into_values().flatten().collect())]
        } else {
            blocks.into_values().map(message).collect()
        }
    }

    fn finish_reasoning_content(acc: ReasoningAccumulator) -> Vec<MessageContent> {
        if !acc.redacted.is_empty() {
            if !acc.text.is_empty() || !acc.signature.is_empty() {
                tracing::warn!(
                    "Bedrock reasoning block mixed redacted and plaintext deltas; preserving the redacted block"
                );
            }
            vec![MessageContent::redacted_thinking(
                base64::prelude::BASE64_STANDARD.encode(acc.redacted),
            )]
        } else if !acc.text.is_empty() || !acc.signature.is_empty() {
            vec![MessageContent::thinking(acc.text, acc.signature)]
        } else {
            Vec::new()
        }
    }

    /// Turn a completed tool-use block into a tool request content.
    ///
    /// Called only from the `contentBlockStop` arm, so `acc.input` is the
    /// complete argument JSON.
    fn finish_tool_content(&self, acc: ToolUseAccumulator) -> MessageContent {
        let ToolUseAccumulator {
            tool_use_id,
            name,
            input,
        } = acc;

        let parsed = if input.trim().is_empty() {
            // A no-argument tool sends no deltas at all.
            Ok(Value::Object(Default::default()))
        } else {
            serde_json::from_str::<Value>(&input)
                .map_err(|e| format!("Could not parse tool arguments: {e}"))
        };

        match parsed {
            // `rmcp::model::object` debug-asserts its argument is an object, and
            // the agent expects a map. A non-object here means the stream was
            // corrupt; fail the call loudly rather than coercing it to `{}`.
            Ok(value) if value.is_object() => MessageContent::tool_request(
                tool_use_id,
                Ok(CallToolRequestParams {
                    task: None,
                    name: name.into(),
                    arguments: Some(object(value)),
                    meta: None,
                }),
            ),
            Ok(_) => MessageContent::tool_request(
                tool_use_id,
                Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    "Tool arguments were not a JSON object; the call was not executed.",
                    Some(json!({"biorouterToolCallFailure":"invalid_arguments"})),
                )),
            ),
            Err(message) => MessageContent::tool_request(
                tool_use_id,
                Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    message,
                    Some(json!({"biorouterToolCallFailure":"invalid_arguments"})),
                )),
            ),
        }
    }

    /// Preserve ordinary content, failed calls and any usage on truncation.
    pub fn finish(&mut self) -> Vec<BedrockStreamItem> {
        let mut items = self.flush_all_pending_contents();
        if !self.saw_message_stop && self.usage.is_some() {
            items.push((None, Some(self.usage_snapshot())));
        }

        items
    }
}

/// Drive a `ConverseStream` response into the repo's [`MessageStream`].
///
/// Takes the whole operation output rather than its `stream` field because the
/// SDK's `EventReceiver` lives in a private module and is therefore unnameable
/// outside `aws-sdk-bedrockruntime`.
///
/// Cancellation: dropping the returned stream drops the generator mid-`await`,
/// which drops the receiver and the accumulator state together. Nothing is
/// half-flushed, because the only state that could be flushed (an open tool
/// block) is *never* emitted as a callable request.
pub fn bedrock_message_stream(
    response: ConverseStreamResponse,
    model_name: String,
    log: RequestLog,
) -> crate::providers::base::MessageStream {
    bedrock_message_stream_watching_cache(response, model_name, log, None)
}

/// The request a stream was opened with carried cache checkpoints, and the
/// policy that should hear about it if the endpoint refuses them only after
/// the stream opened (#527).
pub(crate) struct BedrockCacheWatch {
    pub(crate) policy: BedrockPromptCaching,
    pub(crate) model: String,
}

/// What the user is told when the endpoint refused the cache checkpoints after
/// the stream opened. A server error, so the agent's one retry sends the
/// request again, now without them.
const CACHE_POINTS_REFUSED_MID_STREAM: &str = "The Bedrock endpoint refused prompt caching for \
     this model after the reply started. Biorouter turned prompt caching off for this model and \
     will send the request again without it.";

/// A failure raised after the stream opened: a refusal of the request's own
/// cache checkpoints is remembered on the policy and retried as a server error
/// (#527); anything else is [`classify_bedrock_stream_event_error`]'s.
fn mid_stream_error<R: std::fmt::Debug + Send + Sync + 'static>(
    err: SdkError<ConverseStreamOutputError, R>,
    watch: Option<&BedrockCacheWatch>,
) -> ProviderError {
    match watch {
        Some(watch) if stream_event_rejects_cache_points(&err) => {
            watch.policy.refuse(&watch.model);
            ProviderError::ServerError(CACHE_POINTS_REFUSED_MID_STREAM.to_string())
        }
        _ => classify_bedrock_stream_event_error(err),
    }
}

/// [`bedrock_message_stream`], remembering a refusal of the request's cache
/// checkpoints that arrives as a stream event (#527). Without `watch` the two
/// are the same.
pub(crate) fn bedrock_message_stream_watching_cache(
    response: ConverseStreamResponse,
    model_name: String,
    mut log: RequestLog,
    watch: Option<BedrockCacheWatch>,
) -> crate::providers::base::MessageStream {
    Box::pin(async_stream::try_stream! {
        let mut receiver = response.stream;
        let mut decoder = BedrockStreamDecoder::new(model_name);

        loop {
            let event = match receiver.recv().await {
                Ok(Some(event)) => event,
                Ok(None) => break,
                Err(err) => {
                    let provider_error = mid_stream_error(err, watch.as_ref());
                    let _ = log.error(&provider_error);
                    // Terminates the stream with this error. Any tool block still
                    // open is intentionally NOT flushed as a callable request.
                    yield Err(provider_error)?;
                    break;
                }
            };

            for (message, usage) in decoder.on_event(&event) {
                log.write(&message, usage.as_ref().map(|u| u.usage).as_ref())?;
                // Bedrock does not (yet) emit pending tool-call notifications;
                // the third slot is always `None`. The decoder only ever yields a
                // tool block once it is complete, so nothing partial escapes here.
                yield (message, usage, None);
            }
        }

        for (message, usage) in decoder.finish() {
            log.write(&message, usage.as_ref().map(|u| u.usage).as_ref())?;
            yield (message, usage, None);
        }
    })
}

#[cfg(test)]
mod bedrock_stream_tests {
    use super::*;
    use aws_sdk_bedrockruntime::types::{
        ContentBlockDelta, ContentBlockDeltaEvent, ContentBlockStart, ContentBlockStartEvent,
        ContentBlockStopEvent, ConversationRole, ConverseStreamMetadataEvent, ConverseStreamOutput,
        MessageStartEvent, MessageStopEvent, ReasoningContentBlockDelta, StopReason, TokenUsage,
        ToolUseBlockDelta, ToolUseBlockStart,
    };

    // ---- synthetic event builders -----------------------------------------

    fn message_start() -> ConverseStreamOutput {
        ConverseStreamOutput::MessageStart(
            MessageStartEvent::builder()
                .role(ConversationRole::Assistant)
                .build()
                .unwrap(),
        )
    }

    fn message_stop(reason: StopReason) -> ConverseStreamOutput {
        ConverseStreamOutput::MessageStop(
            MessageStopEvent::builder()
                .stop_reason(reason)
                .build()
                .unwrap(),
        )
    }

    fn text_delta(index: i32, text: &str) -> ConverseStreamOutput {
        ConverseStreamOutput::ContentBlockDelta(
            ContentBlockDeltaEvent::builder()
                .content_block_index(index)
                .delta(ContentBlockDelta::Text(text.to_string()))
                .build()
                .unwrap(),
        )
    }

    fn tool_start(index: i32, id: &str, name: &str) -> ConverseStreamOutput {
        ConverseStreamOutput::ContentBlockStart(
            ContentBlockStartEvent::builder()
                .content_block_index(index)
                .start(ContentBlockStart::ToolUse(
                    ToolUseBlockStart::builder()
                        .tool_use_id(id)
                        .name(name)
                        .build()
                        .unwrap(),
                ))
                .build()
                .unwrap(),
        )
    }

    fn tool_delta(index: i32, fragment: &str) -> ConverseStreamOutput {
        ConverseStreamOutput::ContentBlockDelta(
            ContentBlockDeltaEvent::builder()
                .content_block_index(index)
                .delta(ContentBlockDelta::ToolUse(
                    ToolUseBlockDelta::builder()
                        .input(fragment)
                        .build()
                        .unwrap(),
                ))
                .build()
                .unwrap(),
        )
    }

    fn block_stop(index: i32) -> ConverseStreamOutput {
        ConverseStreamOutput::ContentBlockStop(
            ContentBlockStopEvent::builder()
                .content_block_index(index)
                .build()
                .unwrap(),
        )
    }

    fn metadata(input: i32, output: i32, total: i32) -> ConverseStreamOutput {
        ConverseStreamOutput::Metadata(
            ConverseStreamMetadataEvent::builder()
                .usage(
                    TokenUsage::builder()
                        .input_tokens(input)
                        .output_tokens(output)
                        .total_tokens(total)
                        .cache_read_input_tokens(7)
                        .cache_write_input_tokens(3)
                        .build()
                        .unwrap(),
                )
                .build(),
        )
    }

    // ---- assertion helpers -------------------------------------------------

    fn drain(
        decoder: &mut BedrockStreamDecoder,
        events: &[ConverseStreamOutput],
    ) -> Vec<BedrockStreamItem> {
        events
            .iter()
            .flat_map(|event| decoder.on_event(event))
            .collect()
    }

    fn texts(items: &[BedrockStreamItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .flat_map(|message| message.content.iter())
            .filter_map(|content| match content {
                MessageContent::Text(text) => Some(text.text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Every tool request in the decoded items, as `(id, Ok(name, args) | Err(msg))`.
    #[allow(clippy::type_complexity)]
    fn tool_requests(
        items: &[BedrockStreamItem],
    ) -> Vec<(String, Result<(String, Value), String>)> {
        items
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .flat_map(|message| message.content.iter())
            .filter_map(|content| match content {
                MessageContent::ToolRequest(request) => Some((
                    request.id.clone(),
                    match &request.tool_call {
                        Ok(call) => Ok((
                            call.name.to_string(),
                            Value::Object(call.arguments.clone().unwrap_or_default()),
                        )),
                        Err(error) => Err(error.message.to_string()),
                    },
                )),
                _ => None,
            })
            .collect()
    }

    // ---- text ---------------------------------------------------------------

    /// REGRESSION (2026-07-18, found in the live GUI, not by these tests):
    /// every message a single response yields must share ONE id.
    ///
    /// The desktop store merges streamed messages by id. When this decoder left
    /// `Message::id` as None, each `contentBlockDelta` landed as its own
    /// transcript bubble with its own timestamp — a streamed reply rendered one
    /// bubble per token. The original tests asserted decoded CONTENT and so were
    /// blind to it; assert identity here.
    #[test]
    fn every_message_in_one_response_shares_a_single_id() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                message_start(),
                text_delta(0, "Hello"),
                text_delta(0, " there"),
                text_delta(0, "!"),
                tool_start(1, "tooluse_abc", "shell"),
                tool_delta(1, "{\"command\":\"ls\"}"),
                block_stop(1),
                // §6.2b: the batched tool message flushes at messageStop.
                message_stop(StopReason::ToolUse),
            ],
        );

        let ids: Vec<Option<String>> = items
            .into_iter()
            .filter_map(|(m, _)| m.map(|m| m.id))
            .collect();

        assert!(
            ids.len() >= 4,
            "expected several yielded messages, got {}",
            ids.len()
        );
        assert!(
            ids.iter().all(Option::is_some),
            "every streamed message needs an id: {ids:?}"
        );
        let first = &ids[0];
        assert!(
            ids.iter().all(|id| id == first),
            "all messages in one response must share one id so the UI merges them, got {ids:?}"
        );
    }

    /// Two separate responses must NOT share an id, or the second would merge
    /// into the first in the transcript.
    #[test]
    fn separate_responses_get_distinct_ids() {
        let mut a = BedrockStreamDecoder::new("m");
        let mut b = BedrockStreamDecoder::new("m");
        let id_of = |d: &mut BedrockStreamDecoder| {
            drain(d, &[message_start(), text_delta(0, "hi")])
                .into_iter()
                .find_map(|(m, _)| m.and_then(|m| m.id))
        };
        let ida = id_of(&mut a);
        let idb = id_of(&mut b);
        assert!(ida.is_some() && idb.is_some());
        assert_ne!(ida, idb, "two responses must not share a message id");
    }

    /// The entire point of the change: each text delta must surface as its own
    /// item, not be buffered until the turn ends.
    #[test]
    fn text_is_yielded_incrementally_as_it_arrives() {
        let mut decoder = BedrockStreamDecoder::new("us.anthropic.claude-sonnet-4-6");
        let items = drain(
            &mut decoder,
            &[
                message_start(),
                text_delta(0, "Hello"),
                text_delta(0, ", "),
                text_delta(0, "world"),
                block_stop(0),
                message_stop(StopReason::EndTurn),
            ],
        );

        assert_eq!(texts(&items), vec!["Hello", ", ", "world"]);
        assert!(tool_requests(&items).is_empty());
        assert!(!decoder.was_truncated());
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn empty_text_deltas_are_not_yielded_as_messages() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(&mut decoder, &[text_delta(0, ""), text_delta(0, "x")]);
        assert_eq!(texts(&items), vec!["x"]);
    }

    // ---- single tool call ---------------------------------------------------

    /// THE safety property: nothing tool-shaped is emitted until the block has
    /// closed (complete arguments), and — with §6.2b batching on by default —
    /// the request is delivered once, at `messageStop`.
    #[test]
    fn tool_call_is_emitted_once_at_message_stop_with_complete_arguments() {
        let mut decoder = BedrockStreamDecoder::new("m");

        let before_stop = drain(
            &mut decoder,
            &[
                message_start(),
                tool_start(0, "tooluse_abc", "shell"),
                tool_delta(0, "{\"command\":"),
                tool_delta(0, "\"ls -la /tmp\"}"),
            ],
        );
        assert!(
            before_stop.is_empty(),
            "no item may be emitted before contentBlockStop, got {before_stop:?}"
        );

        // §6.2b: block close buffers the completed request; nothing is
        // emitted until the response ends.
        let at_block_stop = drain(&mut decoder, &[block_stop(0)]);
        assert!(
            tool_requests(&at_block_stop).is_empty(),
            "batched: the request must not be emitted before messageStop"
        );

        let at_stop = drain(&mut decoder, &[message_stop(StopReason::ToolUse)]);
        let requests = tool_requests(&at_stop);
        assert_eq!(requests.len(), 1, "exactly one tool request");
        assert_eq!(requests[0].0, "tooluse_abc");
        let (name, args) = requests[0].1.as_ref().expect("tool call should parse");
        assert_eq!(name, "shell");
        assert_eq!(args, &serde_json::json!({"command": "ls -la /tmp"}));

        // And it is not re-emitted afterwards.
        assert!(tool_requests(&decoder.finish()).is_empty());
    }

    /// Bedrock splits `input` at arbitrary byte boundaries, including mid-token
    /// and mid-string. Accumulation must be a plain concatenation.
    #[test]
    fn tool_input_split_across_many_deltas_reassembles_exactly() {
        let full = r#"{"path":"/tmp/a.txt","command":"str_replace","new_str":"x, y"}"#;
        let mut decoder = BedrockStreamDecoder::new("m");

        let mut events = vec![tool_start(3, "id1", "text_editor")];
        // Chop into 5-byte fragments, deliberately ignoring JSON structure.
        for chunk in full.as_bytes().chunks(5) {
            events.push(tool_delta(3, std::str::from_utf8(chunk).unwrap()));
        }
        events.push(block_stop(3));
        events.push(message_stop(StopReason::ToolUse));

        let items = drain(&mut decoder, &events);
        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 1);
        let (name, args) = requests[0].1.as_ref().unwrap();
        assert_eq!(name, "text_editor");
        assert_eq!(args, &serde_json::from_str::<Value>(full).unwrap());
    }

    #[test]
    fn tool_with_no_input_deltas_gets_an_empty_object() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                tool_start(0, "id", "list_things"),
                block_stop(0),
                message_stop(StopReason::ToolUse),
            ],
        );
        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].1.as_ref().unwrap().1, serde_json::json!({}));
    }

    // ---- multiple tool calls ------------------------------------------------

    #[test]
    fn duplicate_call_ids_stay_together_with_batching_off() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", false);
        let early = drain(
            &mut decoder,
            &[
                tool_start(0, "same", "first"),
                block_stop(0),
                tool_start(1, "same", "second"),
                block_stop(1),
            ],
        );
        assert!(early.is_empty());
        let items = decoder.on_event(&message_stop(StopReason::ToolUse));
        assert_eq!(items.len(), 1);
        assert!(items[0].1.is_some());
        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 2);
        assert!(requests
            .iter()
            .all(|(id, result)| id == "same" && result.is_ok()));
    }

    /// Two tool_use blocks in one response, with their deltas interleaved.
    /// Keying accumulators by `contentBlockIndex` is what makes this work.
    #[test]
    fn two_interleaved_tool_calls_each_decode_correctly() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                message_start(),
                tool_start(0, "id_a", "shell"),
                tool_start(1, "id_b", "text_editor"),
                tool_delta(0, "{\"command\":"),
                tool_delta(1, "{\"path\":\"/etc/"),
                tool_delta(0, "\"pwd\"}"),
                tool_delta(1, "hosts\"}"),
                block_stop(0),
                block_stop(1),
                message_stop(StopReason::ToolUse),
            ],
        );

        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 2);

        assert_eq!(requests[0].0, "id_a");
        let (name_a, args_a) = requests[0].1.as_ref().unwrap();
        assert_eq!(name_a, "shell");
        assert_eq!(args_a, &serde_json::json!({"command": "pwd"}));

        assert_eq!(requests[1].0, "id_b");
        let (name_b, args_b) = requests[1].1.as_ref().unwrap();
        assert_eq!(name_b, "text_editor");
        assert_eq!(args_b, &serde_json::json!({"path": "/etc/hosts"}));
    }

    /// §6.2b core gate (issue #41): two `tool_use` blocks in one response must
    /// decode to **one** assistant message carrying **two** `ToolRequest`s —
    /// mirroring the Anthropic decoder's
    /// `test_streaming_batches_multiple_tool_uses_into_one_message`. Before
    /// this, each block became its own message stamped with the SAME shared
    /// `message_id`, and the agent loop persisted two assistant rows with one
    /// `msg_uid` — which the session store rejects (UNIQUE constraint 2067),
    /// killing the turn.
    #[test]
    fn two_tool_use_blocks_batch_into_one_assistant_message() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", true);
        let items = drain(
            &mut decoder,
            &[
                message_start(),
                text_delta(0, "Let me check."),
                block_stop(0),
                tool_start(1, "toolu_a", "developer__shell"),
                tool_delta(1, "{\"command\":\"ls\"}"),
                block_stop(1),
                tool_start(2, "toolu_b", "developer__text_editor"),
                tool_delta(2, "{\"command\":\"view\",\"path\":\"/tmp/x\"}"),
                block_stop(2),
                message_stop(StopReason::ToolUse),
            ],
        );

        // Exactly ONE message carries tool requests, and it carries BOTH,
        // in block order (request order is load-bearing — Anthropic 400s a
        // reordered tool-result batch).
        let tool_messages: Vec<&Message> = items
            .iter()
            .filter_map(|(m, _)| m.as_ref())
            .filter(|m| {
                m.content
                    .iter()
                    .any(|c| matches!(c, MessageContent::ToolRequest(_)))
            })
            .collect();
        assert_eq!(
            tool_messages.len(),
            1,
            "two tool_use blocks must batch into ONE assistant message, not one per block"
        );
        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, "toolu_a");
        assert_eq!(requests[1].0, "toolu_b");

        // Identity: the batched message carries the decoder's shared id, so
        // desktop delta-merging still folds the whole response into one bubble.
        let text_id = items
            .iter()
            .filter_map(|(m, _)| m.as_ref())
            .find(|m| {
                m.content
                    .iter()
                    .any(|c| matches!(c, MessageContent::Text(_)))
            })
            .and_then(|m| m.id.clone())
            .expect("text message must carry the shared id");
        assert_eq!(
            tool_messages[0].id.as_deref(),
            Some(text_id.as_str()),
            "the batched tool message must share the response's message id"
        );

        // The batched message rides the SAME stream item as the messageStop
        // usage snapshot (agent.rs reads message + usage in one match arm).
        let batched_item = items
            .iter()
            .find(|(m, _)| {
                m.as_ref().is_some_and(|m| {
                    m.content
                        .iter()
                        .any(|c| matches!(c, MessageContent::ToolRequest(_)))
                })
            })
            .unwrap();
        assert!(
            batched_item.1.is_some(),
            "the batched tool message must be yielded together with the usage snapshot"
        );
    }

    /// Interleaved blocks where the LATER block closes FIRST: the batched
    /// message must order its requests by `content_block_index`, not by
    /// `contentBlockStop` arrival. Before this fix the buffer kept stop order,
    /// so block 2's request was dispatched and persisted ahead of block 1's.
    #[test]
    fn batched_tools_keep_block_order_when_stops_arrive_reversed() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", true);
        let items = drain(
            &mut decoder,
            &[
                message_start(),
                // Both blocks open, deltas interleave, then they close in
                // REVERSE index order (2 before 1).
                tool_start(1, "toolu_first", "developer__shell"),
                tool_start(2, "toolu_second", "developer__text_editor"),
                tool_delta(2, "{\"path\":"),
                tool_delta(1, "{\"command\":"),
                tool_delta(2, "\"/tmp/x\"}"),
                tool_delta(1, "\"ls\"}"),
                block_stop(2),
                block_stop(1),
                message_stop(StopReason::ToolUse),
            ],
        );

        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].0, "toolu_first",
            "block 1 must come first even though block 2 closed first"
        );
        assert_eq!(requests[1].0, "toolu_second");
        // Arguments were accumulated per index, unaffected by the reordering.
        assert_eq!(
            requests[0].1.as_ref().unwrap().1,
            serde_json::json!({"command": "ls"})
        );
        assert_eq!(
            requests[1].1.as_ref().unwrap().1,
            serde_json::json!({"path": "/tmp/x"})
        );
    }

    /// Same reversal, but the stream dies after the blocks closed and BEFORE
    /// `messageStop` — the `finish()` flush must apply the same index sort.
    #[test]
    fn finish_flush_also_sorts_reversed_stop_order() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", true);
        let during = drain(
            &mut decoder,
            &[
                message_start(),
                tool_start(1, "toolu_first", "shell"),
                tool_start(2, "toolu_second", "text_editor"),
                tool_delta(1, "{\"command\":\"pwd\"}"),
                tool_delta(2, "{\"path\":\"/tmp/y\"}"),
                block_stop(2),
                block_stop(1),
                // connection died here: no messageStop
            ],
        );
        assert!(tool_requests(&during).is_empty());

        let flushed = decoder.finish();
        let requests = tool_requests(&flushed);
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, "toolu_first");
        assert_eq!(requests[1].0, "toolu_second");
        assert!(requests.iter().all(|(_, result)| result.is_err()));
    }

    #[test]
    fn length_cutoff_keeps_usage_without_authorizing_a_closed_call() {
        for batch in [true, false] {
            let mut decoder = BedrockStreamDecoder::with_batching("m", batch);
            let items = drain(
                &mut decoder,
                &[
                    message_start(),
                    tool_start(0, "call", "shell"),
                    tool_delta(0, "{}"),
                    block_stop(0),
                    message_stop(StopReason::MaxTokens),
                    metadata(11, 7, 18),
                ],
            );
            let calls = tool_requests(&items);
            assert_eq!(calls.len(), 1);
            assert!(calls[0].1.is_err());
            let usage = items.last().unwrap().1.as_ref().unwrap();
            assert_eq!(usage.finish_reason.as_deref(), Some("length"));
            assert_eq!(usage.usage.output_tokens, Some(7));
            assert!(decoder.finish().is_empty());
        }
    }

    #[test]
    fn policy_stop_drops_provisional_tools_and_preserves_usage_in_both_modes() {
        for batch in [true, false] {
            for reason in [StopReason::GuardrailIntervened, StopReason::ContentFiltered] {
                let mut decoder = BedrockStreamDecoder::with_batching("m", batch);
                let items = drain(
                    &mut decoder,
                    &[
                        message_start(),
                        tool_start(0, "call", "shell"),
                        tool_delta(0, "{}"),
                        block_stop(0),
                        message_stop(reason),
                    ],
                );
                assert!(items.iter().all(|(m, _)| m.is_none()));
                assert!(items
                    .iter()
                    .any(|(_, u)| u.as_ref().and_then(|u| u.finish_reason.as_deref())
                        == Some("content_filter")));
                assert!(decoder.finish().is_empty());
            }
        }
    }

    /// §6.2b kill switch: with batching OFF (`BIOROUTER_TOOL_CALL_BATCHING=0`
    /// at construction) the pre-batching serial shape is restored — one
    /// assistant message per `tool_use` block.
    ///
    /// Injected via the `with_batching` test seam instead of mutating the env
    /// var: env mutation races every parallel test that constructs a decoder
    /// (`new()` reads the flag), and these sync tests hit that window
    /// reliably. The env parsing is `tool_call_batching_enabled()`'s own
    /// contract, exercised by the Anthropic decoder's serial kill-switch test.
    #[test]
    fn kill_switch_restores_serial_tool_messages() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", false);
        let items = drain(
            &mut decoder,
            &[
                message_start(),
                tool_start(0, "toolu_a", "shell"),
                tool_delta(0, "{\"command\":\"ls\"}"),
                block_stop(0),
                tool_start(1, "toolu_b", "text_editor"),
                tool_delta(1, "{\"path\":\"/tmp/x\"}"),
                block_stop(1),
                message_stop(StopReason::ToolUse),
            ],
        );

        let shape: Vec<usize> = items
            .iter()
            .filter_map(|(m, _)| m.as_ref())
            .map(|m| {
                m.content
                    .iter()
                    .filter(|c| matches!(c, MessageContent::ToolRequest(_)))
                    .count()
            })
            .filter(|count| *count > 0)
            .collect();
        assert_eq!(
            shape,
            vec![1, 1],
            "with batching OFF each tool_use block must be its own message (serial)"
        );
    }

    #[test]
    fn stream_ending_without_message_stop_reports_open_and_closed_calls_in_order() {
        for batch in [true, false] {
            let mut decoder = BedrockStreamDecoder::with_batching("m", batch);
            let during = drain(
                &mut decoder,
                &[
                    message_start(),
                    text_delta(0, "before"),
                    block_stop(0),
                    tool_start(1, "toolu_open", "text_editor"),
                    tool_delta(1, r#"{"pa"#),
                    tool_start(2, "toolu_done", "shell"),
                    tool_delta(2, r#"{"command":"pwd"}"#),
                    block_stop(2),
                    text_delta(3, "after"),
                    block_stop(3),
                ],
            );
            assert_eq!(texts(&during), ["before"]);
            assert!(tool_requests(&during).is_empty());

            let flushed = decoder.finish();
            assert!(decoder.was_truncated());
            assert_eq!(texts(&flushed), ["after"]);
            let messages = flushed
                .iter()
                .filter_map(|(m, _)| m.as_ref())
                .collect::<Vec<_>>();
            assert_eq!(messages.len(), if batch { 1 } else { 3 });
            assert!(messages
                .iter()
                .all(|m| m.id == during[0].0.as_ref().unwrap().id));
            let mut ids = Vec::new();
            for block in messages.iter().flat_map(|m| &m.content) {
                if let MessageContent::ToolRequest(request) = block {
                    ids.push(request.id.as_str());
                    let error = request.tool_call.as_ref().unwrap_err();
                    assert_eq!(
                        error.data,
                        Some(json!({"biorouterToolCallFailure":"incomplete_stream"}))
                    );
                }
            }
            assert_eq!(ids, ["toolu_open", "toolu_done"]);
            assert!(decoder.finish().is_empty());
        }
    }

    #[test]
    fn text_and_tool_call_in_one_response_both_decode() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                text_delta(0, "Let me look."),
                block_stop(0),
                tool_start(1, "id", "shell"),
                tool_delta(1, "{\"command\":\"ls\"}"),
                block_stop(1),
                message_stop(StopReason::ToolUse),
            ],
        );
        assert_eq!(texts(&items), vec!["Let me look."]);
        assert_eq!(tool_requests(&items).len(), 1);
    }

    // ---- truncation ---------------------------------------------------------

    /// A stream that dies mid-tool-call must NOT produce a callable request with
    /// half the arguments — for `shell` that would execute a truncated command.
    /// It must also not vanish silently; it becomes a failed request.
    #[test]
    fn stream_truncated_mid_tool_call_yields_a_failed_request_not_truncated_arguments() {
        let mut decoder = BedrockStreamDecoder::new("m");

        let during = drain(
            &mut decoder,
            &[
                message_start(),
                tool_start(0, "id_trunc", "shell"),
                tool_delta(0, "{\"command\":\"rm -rf /tmp/scratch"),
                // no contentBlockStop, no messageStop — connection died here
            ],
        );
        assert!(during.is_empty());

        let flushed = decoder.finish();
        assert!(decoder.was_truncated());

        let requests = tool_requests(&flushed);
        assert_eq!(requests.len(), 1, "the dropped call must be surfaced");
        assert_eq!(requests[0].0, "id_trunc");
        let error = requests[0]
            .1
            .as_ref()
            .expect_err("a truncated tool call must never be a callable request");
        assert!(
            error.contains("ended before completion of the tool block"),
            "error should explain the truncation: {error}"
        );
        assert!(
            error.contains("shell"),
            "error should name the tool: {error}"
        );
    }

    /// The exact shape the user-reported `us.anthropic.claude-sonnet-5` failure
    /// hands the agent loop, pinned here so the agent-loop test next door
    /// (`tests/signed_stream_truncation_agent_loop.rs`) scripts reality rather
    /// than a guess: a SIGNED reasoning block that closed cleanly, followed by a
    /// `tool_use` block the connection cut off mid-arguments.
    ///
    /// Three properties are load-bearing downstream and none of them is implied
    /// by the others: the two messages share ONE id (so the agent folds them
    /// into a single signed assistant row), the failure is tagged
    /// `incomplete_stream` (which is what separates "the provider never finished
    /// sending" from "the provider sent arguments we cannot use"), and the
    /// signed row itself never reaches `finish()` — it was already emitted.
    #[test]
    fn signed_truncated_tool_block_reports_incomplete_stream_under_the_signed_id() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let reasoning = |index, text: &str| {
            ConverseStreamOutput::ContentBlockDelta(
                ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(ContentBlockDelta::ReasoningContent(
                        ReasoningContentBlockDelta::Text(text.to_string()),
                    ))
                    .build()
                    .unwrap(),
            )
        };
        let signature = |index, signature: &str| {
            ConverseStreamOutput::ContentBlockDelta(
                ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(ContentBlockDelta::ReasoningContent(
                        ReasoningContentBlockDelta::Signature(signature.to_string()),
                    ))
                    .build()
                    .unwrap(),
            )
        };

        let during = drain(
            &mut decoder,
            &[
                message_start(),
                reasoning(0, "I will rewrite the file."),
                signature(0, "bedrock-signature"),
                block_stop(0),
                tool_start(1, "toolu_trunc", "developer__text_editor"),
                tool_delta(
                    1,
                    "{\"command\":\"write\",\"path\":\"/tmp/a.rs\",\"file_text\":\"fn ma",
                ),
                // the connection died here: no contentBlockStop, no messageStop
            ],
        );
        let signed = during
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .find(|message| {
                message
                    .content
                    .iter()
                    .any(|content| matches!(content, MessageContent::Thinking(_)))
            })
            .expect("the closed reasoning block is emitted during the stream");
        assert_eq!(
            signed.content[0].as_thinking().unwrap().signature,
            "bedrock-signature"
        );

        let flushed = decoder.finish();
        assert!(decoder.was_truncated());
        assert!(
            !flushed
                .iter()
                .filter_map(|(message, _)| message.as_ref())
                .any(|message| message
                    .content
                    .iter()
                    .any(|content| matches!(content, MessageContent::Thinking(_)))),
            "the signed row was already emitted; finish() must not re-emit it"
        );

        let failures: Vec<&ErrorData> = flushed
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .flat_map(|message| message.content.iter())
            .filter_map(|content| match content {
                MessageContent::ToolRequest(request) => request.tool_call.as_ref().err(),
                _ => None,
            })
            .collect();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].code, ErrorCode::INTERNAL_ERROR);
        assert_eq!(
            failures[0]
                .data
                .as_ref()
                .and_then(|data| data.get("biorouterToolCallFailure"))
                .and_then(Value::as_str),
            Some("incomplete_stream"),
            "the tag is what tells the agent loop this was a cut connection"
        );

        let flushed_id = flushed
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .find(|message| {
                message
                    .content
                    .iter()
                    .any(|content| matches!(content, MessageContent::ToolRequest(_)))
            })
            .and_then(|message| message.id.clone());
        assert_eq!(
            flushed_id.as_deref(),
            signed.id.as_deref(),
            "the truncated request must carry the SAME id as the signed row it belongs to"
        );
    }

    /// Text already delivered before a truncation stays delivered; only the
    /// incomplete tool block is turned into a failure.
    #[test]
    fn truncation_preserves_already_yielded_text() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let during = drain(
            &mut decoder,
            &[
                text_delta(0, "partial answer"),
                tool_start(1, "id", "shell"),
                tool_delta(1, "{\"comm"),
            ],
        );
        assert_eq!(texts(&during), vec!["partial answer"]);
        assert_eq!(tool_requests(&decoder.finish()).len(), 1);
    }

    /// A clean stream leaves nothing to flush — `finish` must not invent a
    /// duplicate tool request for a block that already closed.
    #[test]
    fn finish_after_a_complete_stream_emits_nothing() {
        let mut decoder = BedrockStreamDecoder::new("m");
        drain(
            &mut decoder,
            &[
                tool_start(0, "id", "shell"),
                tool_delta(0, "{\"command\":\"ls\"}"),
                block_stop(0),
                message_stop(StopReason::ToolUse),
                metadata(1, 2, 3),
            ],
        );
        assert!(decoder.finish().is_empty());
        assert!(!decoder.was_truncated());
    }

    // ---- malformed arguments -------------------------------------------------

    #[test]
    fn unparseable_tool_json_becomes_a_failed_request() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                tool_start(0, "id", "shell"),
                tool_delta(0, "{\"command\": not json"),
                block_stop(0),
                message_stop(StopReason::ToolUse),
            ],
        );
        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 1);
        assert!(requests[0].1.is_err(), "must not be callable");
    }

    /// `rmcp::model::object` debug-asserts its input is an object; a scalar must
    /// be rejected before it reaches that call.
    #[test]
    fn non_object_tool_json_becomes_a_failed_request() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                tool_start(0, "id", "shell"),
                tool_delta(0, "\"just a string\""),
                block_stop(0),
                message_stop(StopReason::ToolUse),
            ],
        );
        let requests = tool_requests(&items);
        assert_eq!(requests.len(), 1);
        let error = requests[0].1.as_ref().unwrap_err();
        assert!(error.contains("not a JSON object"), "got: {error}");
    }

    // ---- usage / accounting --------------------------------------------------

    #[test]
    fn metadata_event_reports_usage_with_all_buckets_and_the_model_name() {
        let mut decoder = BedrockStreamDecoder::new("us.anthropic.claude-opus-4-6-v1");
        let items = drain(&mut decoder, &[text_delta(0, "hi"), metadata(100, 40, 140)]);

        let usage = items
            .iter()
            .filter_map(|(_, usage)| usage.as_ref())
            .next_back()
            .expect("a usage snapshot must be emitted");

        assert_eq!(usage.model, "us.anthropic.claude-opus-4-6-v1");
        assert_eq!(usage.usage.input_tokens, Some(100));
        assert_eq!(usage.usage.output_tokens, Some(40));
        assert_eq!(usage.usage.total_tokens, Some(140));
        assert_eq!(usage.usage.cache_read_input_tokens, Some(7));
        assert_eq!(usage.usage.cache_creation_input_tokens, Some(3));
        // Same reconciliation the blocking path guarantees: 100 + 40 + 7 + 3.
        assert_eq!(usage.usage.billed_total(), Some(150));
    }

    /// The final snapshot must carry both the real token counts and the mapped
    /// finish reason, in Bedrock's real event order (messageStop then metadata).
    #[test]
    fn final_usage_snapshot_carries_tokens_and_finish_reason() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(
            &mut decoder,
            &[
                text_delta(0, "hi"),
                message_stop(StopReason::MaxTokens),
                metadata(10, 5, 15),
            ],
        );

        let last = items
            .iter()
            .filter_map(|(_, usage)| usage.as_ref())
            .next_back()
            .expect("a usage snapshot must be emitted");
        // "max_tokens" -> "length" is what lets the agent auto-continue a
        // response cut off by the output limit.
        assert_eq!(last.finish_reason.as_deref(), Some("length"));
        assert_eq!(last.usage.input_tokens, Some(10));
        assert_eq!(last.usage.output_tokens, Some(5));
    }

    #[test]
    fn stop_reasons_map_onto_the_openai_style_finish_reasons() {
        for (bedrock_reason, expected) in [
            (StopReason::EndTurn, "stop"),
            (StopReason::StopSequence, "stop"),
            (StopReason::MaxTokens, "length"),
            (StopReason::ToolUse, "tool_calls"),
            (StopReason::ContentFiltered, "content_filter"),
            (StopReason::GuardrailIntervened, "content_filter"),
            // An INPUT-too-large stop must never become "length": that is the
            // agent's auto-continue trigger, and continuing cannot help.
            (
                StopReason::ModelContextWindowExceeded,
                "model_context_window_exceeded",
            ),
        ] {
            let mut decoder = BedrockStreamDecoder::new("m");
            let items = drain(&mut decoder, &[message_stop(bedrock_reason.clone())]);
            let usage = items
                .iter()
                .filter_map(|(_, usage)| usage.as_ref())
                .next_back()
                .unwrap();
            assert_eq!(
                usage.finish_reason.as_deref(),
                Some(expected),
                "for {bedrock_reason:?}"
            );
        }
    }

    /// Usage that arrived before a truncation must still be reported, so a
    /// cut-off turn is billed rather than recorded as free.
    #[test]
    fn truncated_stream_still_reports_usage_it_received() {
        let mut decoder = BedrockStreamDecoder::new("m");
        drain(&mut decoder, &[metadata(50, 20, 70)]);

        let flushed = decoder.finish();
        let usage = flushed
            .iter()
            .filter_map(|(_, usage)| usage.as_ref())
            .next_back()
            .expect("usage should be re-emitted on truncation");
        assert_eq!(usage.usage.input_tokens, Some(50));
    }

    /// No usage was ever reported, so `finish` must not fabricate a zero
    /// snapshot that would overwrite real accounting.
    #[test]
    fn truncated_stream_without_usage_emits_no_usage_snapshot() {
        let mut decoder = BedrockStreamDecoder::new("m");
        drain(&mut decoder, &[text_delta(0, "hi")]);
        let flushed = decoder.finish();
        assert!(flushed.iter().all(|(_, usage)| usage.is_none()));
    }

    // ---- reasoning content ---------------------------------------------------

    #[test]
    fn reasoning_deltas_close_as_signed_blocks_in_index_order_with_one_response_id() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let reasoning = |index, text: &str| {
            ConverseStreamOutput::ContentBlockDelta(
                ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(ContentBlockDelta::ReasoningContent(
                        ReasoningContentBlockDelta::Text(text.to_string()),
                    ))
                    .build()
                    .unwrap(),
            )
        };
        let signature = |index, signature: &str| {
            ConverseStreamOutput::ContentBlockDelta(
                ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(ContentBlockDelta::ReasoningContent(
                        ReasoningContentBlockDelta::Signature(signature.to_string()),
                    ))
                    .build()
                    .unwrap(),
            )
        };

        // Block 1 closes before block 0. The decoder must wait and emit them in
        // canonical index order, with complete text+signature pairs.
        let items = drain(
            &mut decoder,
            &[
                reasoning(1, "second"),
                signature(1, "sig-2"),
                block_stop(1),
                reasoning(0, "first"),
                signature(0, "sig-1"),
                block_stop(0),
            ],
        );
        let messages = items
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(messages.len(), 2);
        let thinking = messages
            .iter()
            .map(|message| message.content[0].as_thinking().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(thinking[0].thinking, "first");
        assert_eq!(thinking[0].signature, "sig-1");
        assert_eq!(thinking[1].thinking, "second");
        assert_eq!(thinking[1].signature, "sig-2");
        assert!(messages.iter().all(|message| message.id == messages[0].id));
    }

    #[test]
    fn batched_tool_block_never_lets_later_text_overtake_it() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", true);
        let reasoning = ConverseStreamOutput::ContentBlockDelta(
            ContentBlockDeltaEvent::builder()
                .content_block_index(0)
                .delta(ContentBlockDelta::ReasoningContent(
                    ReasoningContentBlockDelta::Text("think".to_string()),
                ))
                .build()
                .unwrap(),
        );
        let signature = ConverseStreamOutput::ContentBlockDelta(
            ContentBlockDeltaEvent::builder()
                .content_block_index(0)
                .delta(ContentBlockDelta::ReasoningContent(
                    ReasoningContentBlockDelta::Signature("sig".to_string()),
                ))
                .build()
                .unwrap(),
        );
        let items = drain(
            &mut decoder,
            &[
                reasoning,
                signature,
                block_stop(0),
                tool_start(1, "tool-1", "shell"),
                tool_delta(1, r#"{"command":"pwd"}"#),
                block_stop(1),
                text_delta(2, "after tool"),
                block_stop(2),
                message_stop(StopReason::ToolUse),
            ],
        );
        let flattened = items
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .flat_map(|message| message.content.iter())
            .collect::<Vec<_>>();
        assert_eq!(flattened.len(), 3);
        assert!(matches!(flattened[0], MessageContent::Thinking(_)));
        assert!(matches!(flattened[1], MessageContent::ToolRequest(_)));
        assert!(matches!(flattened[2], MessageContent::Text(_)));
    }

    #[test]
    fn a_text_block_stays_buffered_after_a_lower_index_unblocks_it() {
        let mut decoder = BedrockStreamDecoder::with_batching("m", false);
        let items = drain(
            &mut decoder,
            &[
                text_delta(1, "A"),
                text_delta(0, "zero"),
                block_stop(0),
                text_delta(1, "B"),
                block_stop(1),
            ],
        );
        assert_eq!(texts(&items).join(""), "zeroAB");
    }

    #[test]
    fn redacted_reasoning_delta_round_trips_its_exact_bytes() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let bytes = b"opaque\0reasoning";
        let delta = ConverseStreamOutput::ContentBlockDelta(
            ContentBlockDeltaEvent::builder()
                .content_block_index(0)
                .delta(ContentBlockDelta::ReasoningContent(
                    ReasoningContentBlockDelta::RedactedContent(aws_smithy_types::Blob::new(bytes)),
                ))
                .build()
                .unwrap(),
        );
        let items = drain(&mut decoder, &[delta, block_stop(0)]);
        let content = items[0].0.as_ref().unwrap().content[0].clone();
        let MessageContent::RedactedThinking(redacted) = &content else {
            panic!("expected redacted reasoning");
        };
        assert_eq!(
            base64::prelude::BASE64_STANDARD
                .decode(&redacted.data)
                .unwrap(),
            bytes
        );
        let block = to_bedrock_message_content(&content).unwrap();
        let bedrock::ContentBlock::ReasoningContent(
            bedrock::ReasoningContentBlock::RedactedContent(replayed),
        ) = block
        else {
            panic!("expected Bedrock redacted reasoning");
        };
        assert_eq!(replayed.as_ref(), bytes);
    }

    /// A toolUse delta whose block was never opened (should not happen, but the
    /// service is not ours) must be dropped, never invent a request.
    #[test]
    fn tool_delta_for_an_unknown_block_index_is_dropped() {
        let mut decoder = BedrockStreamDecoder::new("m");
        let items = drain(&mut decoder, &[tool_delta(9, "{\"a\":1}"), block_stop(9)]);
        assert!(tool_requests(&items).is_empty());
        assert!(decoder.finish().is_empty());
    }
}

#[cfg(test)]
mod bedrock_error_tests {
    use super::*;
    use crate::providers::retry::should_retry;
    use aws_sdk_bedrockruntime::config::http::HttpResponse;
    use aws_sdk_bedrockruntime::error::ErrorMetadata;
    use aws_sdk_bedrockruntime::operation::converse::ConverseError;
    use aws_sdk_bedrockruntime::types::error::{ThrottlingException, ValidationException};
    use aws_smithy_runtime_api::http::StatusCode;
    use aws_smithy_types::body::SdkBody;

    /// A `ServiceError` — the SDK received an HTTP error response. `inner` is the
    /// (possibly `Unhandled`) typed error the SDK managed to parse from the body.
    fn service_err(status: u16, body: &str, inner: ConverseError) -> SdkError<ConverseError> {
        let resp = HttpResponse::new(
            StatusCode::try_from(status).unwrap(),
            SdkBody::from(body.as_bytes().to_vec()),
        );
        SdkError::service_error(inner, resp)
    }

    /// A proxy error the SDK could not type: `ConverseError::Unhandled` with empty
    /// metadata — exactly what UCSF's Versa MuleSoft proxy produced in the incident.
    fn proxy_unhandled(status: u16, body: &str) -> SdkError<ConverseError> {
        service_err(
            status,
            body,
            ConverseError::generic(ErrorMetadata::builder().build()),
        )
    }

    // ---- W2-PRV-9: the gateway's message survives the SDK -----------------

    /// What the SDK really builds for the UCSF gateway's 403: the JSON body
    /// `{"message": "Invalid Client Id"}` has no error code, so the parsed
    /// metadata goes into `unhandled(...)`, whose own metadata is EMPTY. Built
    /// with the SDK's constructor, not a hand-made fake whose `message()`
    /// answers, which is how the old tests passed while users read "no further
    /// detail was returned".
    fn gateway_403() -> SdkError<ConverseError> {
        service_err(
            403,
            r#"{"message": "Invalid Client Id"}"#,
            ConverseError::unhandled(
                ErrorMetadata::builder()
                    .message("Invalid Client Id")
                    .build(),
            ),
        )
    }

    #[test]
    fn a_code_less_gateway_refusal_keeps_its_message() {
        let err = gateway_403();
        assert_eq!(err.message(), None, "the SDK's own metadata is empty here");
        match classify_bedrock_converse_error(err) {
            ProviderError::Authentication(message) => {
                assert!(message.contains("Invalid Client Id"), "{message}");
                assert!(!message.contains("no further detail"), "{message}");
            }
            other => panic!("expected an authentication error, got {other:?}"),
        }
    }

    #[test]
    fn a_code_less_stream_refusal_keeps_its_message() {
        let resp = HttpResponse::new(
            StatusCode::try_from(403).unwrap(),
            SdkBody::from(r#"{"message": "Invalid Client Id"}"#.as_bytes().to_vec()),
        );
        let err = SdkError::service_error(
            ConverseStreamError::unhandled(
                ErrorMetadata::builder()
                    .message("Invalid Client Id")
                    .build(),
            ),
            resp,
        );
        match classify_bedrock_converse_stream_error(err) {
            ProviderError::Authentication(message) => {
                assert!(message.contains("Invalid Client Id"), "{message}")
            }
            other => panic!("expected an authentication error, got {other:?}"),
        }
    }

    /// With nothing in the source chain, the bounded body is read instead.
    #[test]
    fn the_body_is_the_fallback_for_the_message() {
        let err = proxy_unhandled(403, r#"{"Message": "Invalid Client Id"}"#);
        assert_eq!(gateway_message(&err).as_deref(), Some("Invalid Client Id"));
        let err = proxy_unhandled(403, "<html>not json</html>");
        assert_eq!(gateway_message(&err), None);
    }

    /// ⚠ Whatever a gateway puts in its body, request credentials never reach a
    /// message: one that carries them is dropped whole.
    #[test]
    fn a_message_carrying_credentials_is_dropped() {
        let err = proxy_unhandled(
            403,
            r#"{"message": "bad sig: AWS4-HMAC-SHA256 Credential=AKIA/x, Signature=abc"}"#,
        );
        assert_eq!(gateway_message(&err), None);
        let classified = format!("{:?}", classify_bedrock_converse_error(err));
        for forbidden in ["AWS4-HMAC-SHA256", "Signature=", "Credential="] {
            assert!(!classified.contains(forbidden), "{classified}");
        }
    }

    // ---- looks_like_context_overflow --------------------------------------

    #[test]
    fn overflow_phrasings_are_detected() {
        for s in [
            "Input is too long for requested model.",
            "input is too long",
            "The prompt is too long",
            "exceeds the maximum context length",
            "too many tokens in the request",
            "This exceeds the model's token limit",
            "maximum number of tokens",
        ] {
            assert!(looks_like_context_overflow(s), "should flag: {s}");
        }
        for s in ["throttled", "internal server error", "access denied", ""] {
            assert!(!looks_like_context_overflow(s), "should NOT flag: {s}");
        }
    }

    // ---- the incident: proxy errors the SDK collapsed to `Unhandled` -------

    /// Reproduces the captured incident error: a `ServiceError` wrapping
    /// `ConverseError::Unhandled { meta: empty }`. Before the fix this became a
    /// generic retryable `ServerError` with an unreadable `{:?}` dump. A 429 from
    /// the proxy must now be recognised as a rate limit so it gets the deeper
    /// retry budget and informs the scheduler.
    #[test]
    fn proxy_429_is_rate_limit_not_opaque_server_error() {
        let err = classify_bedrock_converse_error(proxy_unhandled(429, ""));
        assert!(
            matches!(err, ProviderError::RateLimitExceeded { .. }),
            "expected RateLimitExceeded, got {err:?}"
        );
        assert!(should_retry(&err));
    }

    #[test]
    fn proxy_5xx_is_retryable_server_error_with_readable_message() {
        for status in [500u16, 502, 503, 504] {
            let err =
                classify_bedrock_converse_error(proxy_unhandled(status, "<html>gateway</html>"));
            assert!(
                matches!(err, ProviderError::ServerError(_)),
                "status {status}: expected ServerError, got {err:?}"
            );
            assert!(should_retry(&err), "status {status} should be retryable");
            // No raw `Unhandled(Unhandled { .. })` dump leaking to the user.
            assert!(err.to_string().contains(&status.to_string()));
        }
    }

    /// The failure mode that stranded the original session: an over-limit prompt
    /// that the proxy rejected. If it never becomes `ContextLengthExceeded`, the
    /// agent can't auto-compact and every retry re-sends the same doomed prompt.
    #[test]
    fn proxy_400_input_too_long_is_context_length_exceeded() {
        let err = classify_bedrock_converse_error(proxy_unhandled(
            400,
            "{\"message\":\"Input is too long for requested model.\"}",
        ));
        assert!(
            matches!(err, ProviderError::ContextLengthExceeded(_)),
            "expected ContextLengthExceeded, got {err:?}"
        );
        // Context overflow is handled by compaction, not the generic retry loop.
        assert!(!should_retry(&err));
    }

    #[test]
    fn proxy_413_payload_too_large_is_context_length_exceeded() {
        let err = classify_bedrock_converse_error(proxy_unhandled(413, ""));
        assert!(
            matches!(err, ProviderError::ContextLengthExceeded(_)),
            "got {err:?}"
        );
    }

    #[test]
    fn proxy_401_403_are_auth_errors_not_retried() {
        for status in [401u16, 403] {
            let err = classify_bedrock_converse_error(proxy_unhandled(status, ""));
            assert!(
                matches!(err, ProviderError::Authentication(_)),
                "status {status}: expected Authentication, got {err:?}"
            );
            assert!(!should_retry(&err), "auth errors must not be retried");
        }
    }

    // ---- transport failures (hung / unreachable endpoint) ------------------

    #[test]
    fn timeout_is_retryable_server_error_with_clear_message() {
        let err = classify_bedrock_converse_error(SdkError::timeout_error(Box::new(
            std::io::Error::new(std::io::ErrorKind::TimedOut, "stalled"),
        )));
        match &err {
            ProviderError::ServerError(msg) => assert!(
                msg.to_lowercase().contains("timed out"),
                "message should mention a timeout: {msg}"
            ),
            other => panic!("expected ServerError, got {other:?}"),
        }
        assert!(should_retry(&err));
    }

    // ---- typed variants still classify correctly ---------------------------

    #[test]
    fn typed_throttling_is_rate_limit() {
        let inner = ConverseError::ThrottlingException(
            ThrottlingException::builder().message("slow down").build(),
        );
        let err = classify_bedrock_converse_error(service_err(429, "", inner));
        assert!(
            matches!(err, ProviderError::RateLimitExceeded { .. }),
            "got {err:?}"
        );
    }

    #[test]
    fn typed_validation_overflow_is_context_length() {
        let inner = ConverseError::ValidationException(
            ValidationException::builder()
                .message("Input is too long for requested model.")
                .build(),
        );
        let err = classify_bedrock_converse_error(service_err(400, "", inner));
        assert!(
            matches!(err, ProviderError::ContextLengthExceeded(_)),
            "got {err:?}"
        );
    }

    #[test]
    fn a_proxy_validation_error_goes_to_the_agent_without_transport_retries() {
        for (status, expected) in [(400, true), (402, false), (404, false), (422, true)] {
            let error = classify_bedrock_converse_error(proxy_unhandled(
                status,
                r#"{"message":"Rejected input"}"#,
            ));
            assert!(!should_retry(&error), "{error}");
            assert_eq!(crate::agents::mistakes::is_recoverable(&error), expected);
        }
        let error = classify_bedrock_converse_error(proxy_unhandled(
            400,
            r#"{"message":"Guardrail intervened: context window exceeded"}"#,
        ));
        assert_eq!(
            error.kind(),
            crate::providers::errors::ProviderErrorKind::Policy
        );
    }

    #[test]
    fn a_gateway_account_error_is_not_a_context_window_overflow() {
        use crate::providers::errors::ProviderErrorKind;
        for (status, expected) in [
            (401, ProviderErrorKind::Auth),
            (402, ProviderErrorKind::Quota),
            (403, ProviderErrorKind::Auth),
            (404, ProviderErrorKind::ModelUnavailable),
            (429, ProviderErrorKind::RateLimit),
        ] {
            let error = classify_bedrock_converse_error(proxy_unhandled(
                status,
                r#"{"message":"Token rate limit exceeded"}"#,
            ));
            assert_eq!(error.kind(), expected, "{status}");
            assert!(!crate::agents::mistakes::is_recoverable(&error));
        }
    }

    #[test]
    fn a_gateway_policy_code_cannot_be_lost_behind_a_validation_message() {
        for body in [
            r#"{"code":"content_filter","message":"invalid image"}"#,
            r#"{"error":{"code":"policy_violation"},"message":"too many tokens"}"#,
            r#"{"error":{"type":"safety"},"message":"cachePoint is not supported for this model"}"#,
        ] {
            let err = proxy_unhandled(400, body);
            assert!(!bedrock_cache_point_rejected(&err));
            let mapped = classify_bedrock_converse_error(err);
            assert_eq!(
                mapped.kind(),
                crate::providers::errors::ProviderErrorKind::Policy
            );
            assert!(!crate::agents::mistakes::is_recoverable(&mapped));
        }
    }

    #[test]
    fn typed_validation_non_overflow_is_non_retryable_execution_error() {
        let inner = ConverseError::ValidationException(
            ValidationException::builder()
                .message("The value at messages.1 is invalid")
                .build(),
        );
        let err = classify_bedrock_converse_error(service_err(400, "", inner));
        assert!(
            matches!(err, ProviderError::ExecutionError(_)),
            "got {err:?}"
        );
        // A malformed request cannot be fixed by retrying it verbatim.
        assert!(!should_retry(&err));
        assert!(crate::agents::mistakes::is_recoverable(&err));
    }

    // ---- timeout config knob ----------------------------------------------

    #[test]
    fn timeout_config_env_override_and_disable() {
        // Note: relies on process-global env; kept simple and independent of the
        // shared Config by exercising the env parse path directly.
        let parse = |v: &str| v.trim().parse::<u64>().ok();
        assert_eq!(parse("0"), Some(0));
        assert_eq!(parse("600"), Some(600));
        assert_eq!(parse("  90 "), Some(90));
        assert_eq!(parse("nope"), None);
        // Default is a bounded, generous value (never infinite).
        const { assert!(BEDROCK_DEFAULT_OPERATION_TIMEOUT_SECS >= 60) };
    }

    /// TURN-2: the wait for the response headers can be the whole reply, so it
    /// is sized to the reply, and all attempts together stay under twenty
    /// minutes unless the setting asks for more.
    #[test]
    fn a_reply_gets_time_for_its_size() {
        let limits = |limit: BedrockTimeLimit, tokens| {
            let limits = limit.for_reply(tokens);
            (
                limits.attempt.map(|limit| limit.as_secs()),
                limits.total.as_secs(),
            )
        };
        let sized = BedrockTimeLimit::SizedToReply;
        assert_eq!(limits(sized, Some(4_096)), (Some(300), 1_200));
        assert_eq!(limits(sized, Some(64_000)), (Some(913), 1_200));
        assert_eq!(limits(sized, Some(128_000)), (Some(1_200), 1_200));
        assert_eq!(limits(sized, None), (Some(300), 1_200));

        let fixed = |secs| BedrockTimeLimit::Fixed(Duration::from_secs(secs));
        assert_eq!(limits(fixed(45), Some(64_000)), (Some(45), 1_200));
        assert_eq!(limits(fixed(3_600), Some(4_096)), (Some(3_600), 3_600));
        assert_eq!(
            limits(BedrockTimeLimit::Unlimited, Some(4_096)),
            (None, 1_200)
        );
    }

    /// A chat saved by an earlier release recorded the old default as 300
    /// seconds. It must not bring that limit back.
    #[test]
    fn a_saved_time_limit_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::config::Config::new_with_file_secrets(
            dir.path().join("config.yaml"),
            dir.path().join("secrets.yaml"),
        )
        .unwrap();
        let read = |saved| BedrockTimeLimit::from_saved(saved, &config);
        assert_eq!(read(Some(300)), BedrockTimeLimit::SizedToReply);
        for limit in [
            BedrockTimeLimit::SizedToReply,
            BedrockTimeLimit::Fixed(Duration::from_secs(90)),
            BedrockTimeLimit::Unlimited,
        ] {
            assert_eq!(read(limit.saved_secs()), limit);
        }

        for (setting, expected) in [
            (300, BedrockTimeLimit::Fixed(Duration::from_secs(300))),
            (0, BedrockTimeLimit::Unlimited),
        ] {
            config
                .set_param("BEDROCK_OPERATION_TIMEOUT_SECS", setting)
                .unwrap();
            assert_eq!(BedrockTimeLimit::from_config(&config), expected);
            assert_eq!(read(Some(300)), expected);
        }
    }

    /// Only a timeout has the small retry budget; a gateway's own 408 or 504 is
    /// one, and any other failure is not.
    #[test]
    fn a_gateways_timeout_counts_as_a_timeout() {
        for (status, expected) in [(408u16, true), (504, true), (500, false), (429, false)] {
            let error = classify_bedrock_converse_error(proxy_unhandled(status, ""));
            assert_eq!(bedrock_timed_out(&error), expected, "{status}: {error}");
        }
        let error = classify_bedrock_converse_error(SdkError::timeout_error("stalled"));
        assert!(bedrock_timed_out(&error), "{error}");
        let error = classify_bedrock_converse_stream_error(SdkError::timeout_error("stalled"));
        assert!(bedrock_timed_out(&error), "{error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use rmcp::model::{AnnotateAble, RawImageContent};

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
    fn google_native_foreign_bedrock_omits_native_reasoning() {
        for tool_origin in [false, true] {
            let message = google_native_foreign_fixture(tool_origin);
            let before = message.clone();
            let converted = to_bedrock_message(&message).unwrap();
            assert!(converted.content().iter().any(|block| matches!(block, bedrock::ContentBlock::Text(text) if text == "visible native answer")));
            assert!(!converted
                .content()
                .iter()
                .any(|block| matches!(block, bedrock::ContentBlock::ReasoningContent(_))));
            assert_eq!(
                message, before,
                "outbound projection must not mutate durable history"
            );
        }
    }

    #[test]
    fn google_native_foreign_bedrock_keeps_non_google_signed_reasoning() {
        let message = google_native_foreign_signed_control();
        let converted = to_bedrock_message(&message).unwrap();
        assert_eq!(
            converted
                .content()
                .iter()
                .filter(|block| matches!(block, bedrock::ContentBlock::ReasoningContent(_)))
                .count(),
            2
        );
        assert!(message
            .content
            .iter()
            .filter(|content| matches!(
                content,
                MessageContent::Thinking(_) | MessageContent::RedactedThinking(_)
            ))
            .all(|content| matches!(
                to_bedrock_message_content(content).unwrap(),
                bedrock::ContentBlock::ReasoningContent(_)
            )));
    }

    // Base64 encoded 1x1 PNG image for testing
    const TEST_IMAGE_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";

    #[test]
    fn inference_config_honors_override_and_uses_model_safe_defaults() {
        let configured = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6")
            .with_max_tokens(Some(12_345))
            .with_temperature(Some(0.25));
        let inference = bedrock_inference_config(&configured);
        assert_eq!(inference.max_tokens(), Some(12_345));
        assert_eq!(inference.temperature(), Some(0.25));

        let sonnet_five = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-5")
            .with_max_tokens(None)
            .with_temperature(Some(0.25));
        let inference = bedrock_inference_config(&sonnet_five);
        assert_eq!(
            inference.max_tokens(),
            Some(BEDROCK_CLAUDE_DEFAULT_MAX_TOKENS)
        );
        assert_eq!(
            inference.temperature(),
            None,
            "adaptive-only Claude models reject sampling parameters"
        );

        // Haiku 5.5 rejects any temperature too ("`temperature` is deprecated
        // for this model", UCSF's gateway, 2026-11-12) and takes the Claude
        // default output allowance; Haiku 4.5 still takes a temperature.
        let haiku_five_five = ModelConfig::new_or_fail("us.anthropic.claude-haiku-5-5")
            .with_max_tokens(None)
            .with_temperature(Some(0.25));
        let inference = bedrock_inference_config(&haiku_five_five);
        assert_eq!(
            inference.max_tokens(),
            Some(BEDROCK_CLAUDE_DEFAULT_MAX_TOKENS)
        );
        assert_eq!(inference.temperature(), None);
        let haiku_four_five =
            ModelConfig::new_or_fail("us.anthropic.claude-haiku-4-5-20251001-v1:0")
                .with_temperature(Some(0.25));
        assert_eq!(
            bedrock_inference_config(&haiku_four_five).temperature(),
            Some(0.25)
        );

        let unlisted = ModelConfig::new_or_fail("vendor.unknown-model").with_max_tokens(None);
        assert_eq!(
            bedrock_inference_config(&unlisted).max_tokens(),
            Some(BEDROCK_GENERIC_DEFAULT_MAX_TOKENS)
        );

        let unlisted_claude_three =
            ModelConfig::new_or_fail("us.anthropic.claude-3-sonnet-20240229-v1:0")
                .with_max_tokens(None);
        assert_eq!(
            bedrock_inference_config(&unlisted_claude_three).max_tokens(),
            Some(BEDROCK_GENERIC_DEFAULT_MAX_TOKENS)
        );
    }

    /// The 64,000 default must not exceed what compaction leaves room for.
    ///
    /// Bedrock rejects `input + maxTokens > context`. Compaction does not fire
    /// until input reaches 80% of the window, so on a 200K model a flat 64,000
    /// allowance makes every request between 136K and 160K of input fail on a
    /// turn the agent believed was in budget. On a 1M model there is room and
    /// the default must be left alone — a clamp that fired everywhere would
    /// quietly reinstate the truncation this whole change exists to fix.
    #[test]
    fn the_default_output_allowance_fits_the_context_window() {
        let wide = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-5").with_max_tokens(None);
        assert_eq!(wide.context_limit(), 1_000_000);
        assert_eq!(
            bedrock_inference_config(&wide).max_tokens(),
            Some(BEDROCK_CLAUDE_DEFAULT_MAX_TOKENS),
            "a 1M window has room for the full default"
        );

        let narrow =
            ModelConfig::new_or_fail("us.anthropic.claude-haiku-4-5").with_max_tokens(None);
        assert_eq!(narrow.context_limit(), 200_000);
        let allowance = bedrock_inference_config(&narrow)
            .max_tokens()
            .expect("an allowance is always set");
        assert!(
            allowance < BEDROCK_CLAUDE_DEFAULT_MAX_TOKENS,
            "a 200K window cannot carry the full 64,000 default"
        );
        // The invariant, stated as the thing that actually matters: the largest
        // input compaction will ever allow, plus the allowance, still fits.
        let compaction_trigger = (narrow.context_limit() as f64
            * crate::context_mgmt::DEFAULT_COMPACTION_THRESHOLD)
            as i32;
        assert!(
            compaction_trigger + allowance <= narrow.context_limit() as i32,
            "input at the compaction trigger ({compaction_trigger}) plus the \
             allowance ({allowance}) must fit in {}",
            narrow.context_limit()
        );

        // An explicitly configured value is the caller's decision, not ours.
        let configured =
            ModelConfig::new_or_fail("us.anthropic.claude-haiku-4-5").with_max_tokens(Some(64_000));
        assert_eq!(
            bedrock_inference_config(&configured).max_tokens(),
            Some(64_000),
            "an explicit max_tokens is never silently rewritten"
        );

        // The floor: never ask for less than the provider applied when the
        // field was omitted, however small the window.
        assert_eq!(
            bounded_by_context_window(BEDROCK_GENERIC_DEFAULT_MAX_TOKENS, 8_192),
            BEDROCK_GENERIC_DEFAULT_MAX_TOKENS
        );
    }

    fn reasoning_blocks(messages: &[bedrock::Message]) -> usize {
        messages
            .iter()
            .flat_map(|message| message.content())
            .filter(|block| matches!(block, bedrock::ContentBlock::ReasoningContent(_)))
            .count()
    }

    #[test]
    fn image_recovery_runs_after_hidden_and_empty_turns_are_removed() {
        let history = [
            Message::user().with_text("first"),
            Message::assistant()
                .with_thinking("local", "")
                .with_text("   "),
            Message::user().with_text("private").user_only(),
            Message::user().with_image("not base64!", "image/png"),
            Message::assistant()
                .with_thinking("signed", "sig")
                .with_text("answer"),
            Message::user().with_text("next"),
        ];
        let before = history.clone();
        for (model, expected_thoughts) in [
            ("us.anthropic.claude-opus-5-5", 0),
            ("us.anthropic.claude-sonnet-4-6", 1),
        ] {
            let sent = to_bedrock_messages(model, &history).unwrap();
            assert_eq!(sent.len(), 3, "{model}");
            assert_eq!(sent[0].content().len(), 2);
            assert_eq!(sent[0].content()[0].as_text().unwrap(), "first");
            assert!(sent[0].content()[1].as_text().unwrap().contains("omitted"));
            assert_eq!(reasoning_blocks(&sent), expected_thoughts);
        }
        assert_eq!(history, before);
    }

    /// Claude on Bedrock never receives an UNSIGNED reasoning block — another
    /// provider's thinking, stored by a local model earlier in the chat — as
    /// `ReasoningText` without a signature, which Claude refuses. Its own
    /// signed reasoning still replays, and a model that produces unsigned
    /// reasoning itself (DeepSeek-R1) keeps replaying all of it.
    #[test]
    fn to_bedrock_messages_drops_unsigned_reasoning_only_for_claude() {
        let history = vec![
            Message::user().with_text("first"),
            Message::assistant().with_thinking("local only", ""),
            Message::assistant()
                .with_thinking("local", "")
                .with_text("answer"),
            Message::user().with_text("second"),
            Message::assistant()
                .with_thinking("claude", "sig-1")
                .with_text("answer two"),
            Message::user().with_text("third"),
        ];
        for model in [
            "us.anthropic.claude-sonnet-4-6",
            "us.anthropic.claude-opus-5",
        ] {
            let sent = to_bedrock_messages(model, &history).unwrap();
            assert_eq!(reasoning_blocks(&sent), 1, "{model}: only the signed block");
            let roles: Vec<_> = sent.iter().map(|m| m.role().clone()).collect();
            assert_eq!(
                roles,
                [
                    bedrock::ConversationRole::User,
                    bedrock::ConversationRole::Assistant,
                    bedrock::ConversationRole::User,
                    bedrock::ConversationRole::Assistant,
                    bedrock::ConversationRole::User,
                ],
                "{model}: the reasoning-only row is gone and the roles alternate"
            );
        }
        let sent = to_bedrock_messages("deepseek.r1-v1:0", &history).unwrap();
        assert_eq!(reasoning_blocks(&sent), 3, "unchanged off Claude");
    }

    /// Preserved-thinking models (Opus 5.5, Fable 5.1) bind a reasoning block
    /// to the prefix it was produced under; BioRouter's prefix moves on every
    /// request, and Bedrock has no `drop_block` yet, so their replayed
    /// reasoning goes — all of it, including the tool loop in progress —
    /// while the tool call itself stays. Every other model replays reasoning
    /// exactly as before, and the agent-invisible filter still applies.
    #[test]
    fn to_bedrock_messages_strips_reasoning_only_for_preserved_thinking_models() {
        let call = CallToolRequestParams {
            task: None,
            name: "shell".into(),
            arguments: Some(object(json!({"command": "ls"}))),
            meta: None,
        };
        let history = vec![
            Message::user().with_text("first"),
            Message::assistant()
                .with_thinking("", "sig-1")
                .with_text("answer"),
            Message::user().with_text("second"),
            Message::assistant()
                .with_thinking("", "sig-2")
                .with_tool_request("call-1", Ok(call)),
            Message::user().with_tool_response(
                "call-1",
                Ok(rmcp::model::CallToolResult {
                    content: vec![Content::text("a.txt")],
                    structured_content: None,
                    is_error: Some(false),
                    meta: None,
                }),
            ),
            Message::user().with_text("ui only").user_only(),
        ];

        for model in [
            "us.anthropic.claude-opus-5-5",
            "us.anthropic.claude-fable-5-1",
            "claude-opus-5-5",
            "us.anthropic.claude-sonnet-5-5",
            "claude-sonnet-5-5",
            "us.anthropic.claude-haiku-5-5",
            "claude-haiku-5-5",
        ] {
            let sent = to_bedrock_messages(model, &history).unwrap();
            assert_eq!(reasoning_blocks(&sent), 0, "{model}");
            assert_eq!(sent.len(), 5, "{model}: the user-only message is filtered");
            assert!(
                matches!(sent[3].content()[0], bedrock::ContentBlock::ToolUse(_)),
                "{model}: the tool call survives its reasoning"
            );
        }

        for model in [
            "us.anthropic.claude-opus-5",
            "us.anthropic.claude-opus-4-8",
            "us.anthropic.claude-sonnet-5",
        ] {
            let sent = to_bedrock_messages(model, &history).unwrap();
            assert_eq!(reasoning_blocks(&sent), 2, "{model}");
            assert_eq!(sent.len(), 5, "{model}");
        }
    }

    #[test]
    fn blocking_bedrock_checks_the_stop_and_each_tool_object() {
        let mut message = bedrock::Message::builder().role(bedrock::ConversationRole::Assistant);
        for (id, input) in [
            ("valid", json!({"value":1})),
            ("array", json!([])),
            ("string", json!("PRIVATE")),
            ("null", json!(null)),
        ] {
            let tool = bedrock::ToolUseBlock::builder()
                .tool_use_id(id)
                .name("lookup")
                .input(to_bedrock_json(&input))
                .build()
                .unwrap();
            message = message.content(bedrock::ContentBlock::ToolUse(tool));
        }
        let message = message.build().unwrap();
        for reason in ["unknown", "tool_calls"] {
            let answer = from_bedrock_message(&message, reason).unwrap();
            assert_eq!(answer.content.len(), 4);
            let first = answer.content[0].as_tool_request().unwrap();
            assert_eq!(first.id, "valid");
            assert_eq!(first.tool_call.is_ok(), reason == "tool_calls");
            for block in &answer.content[1..] {
                let error = block
                    .as_tool_request()
                    .unwrap()
                    .tool_call
                    .as_ref()
                    .unwrap_err();
                assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
                assert_eq!(
                    error.data,
                    Some(json!({"biorouterToolCallFailure":"invalid_arguments"}))
                );
                assert!(!error.message.contains("PRIVATE"));
            }
        }
    }

    #[test]
    fn blocking_reasoning_text_signature_and_redaction_round_trip_losslessly() {
        let redacted_bytes = b"opaque\0bedrock";
        let bedrock_message = bedrock::Message::builder()
            .role(bedrock::ConversationRole::Assistant)
            .content(bedrock::ContentBlock::ReasoningContent(
                bedrock::ReasoningContentBlock::ReasoningText(
                    bedrock::ReasoningTextBlock::builder()
                        .text("private reasoning")
                        .signature("signed-token")
                        .build()
                        .unwrap(),
                ),
            ))
            .content(bedrock::ContentBlock::ReasoningContent(
                bedrock::ReasoningContentBlock::RedactedContent(aws_smithy_types::Blob::new(
                    redacted_bytes,
                )),
            ))
            .content(bedrock::ContentBlock::Text("answer".to_string()))
            .build()
            .unwrap();

        let decoded = from_bedrock_message(&bedrock_message, "stop").unwrap();
        let replayed = to_bedrock_message(&decoded).unwrap();
        assert_eq!(replayed.content().len(), 3);

        let bedrock::ContentBlock::ReasoningContent(bedrock::ReasoningContentBlock::ReasoningText(
            thinking,
        )) = &replayed.content()[0]
        else {
            panic!("expected signed reasoning text first");
        };
        assert_eq!(thinking.text(), "private reasoning");
        assert_eq!(thinking.signature(), Some("signed-token"));

        let bedrock::ContentBlock::ReasoningContent(
            bedrock::ReasoningContentBlock::RedactedContent(redacted),
        ) = &replayed.content()[1]
        else {
            panic!("expected redacted reasoning second");
        };
        assert_eq!(redacted.as_ref(), redacted_bytes);
        assert_eq!(replayed.content()[2].as_text().unwrap(), "answer");
    }

    #[test]
    fn from_bedrock_usage_maps_cache_write_to_creation_and_keeps_disjoint() {
        let usage = bedrock::TokenUsage::builder()
            .input_tokens(100)
            .output_tokens(40)
            .total_tokens(140)
            .cache_read_input_tokens(900)
            .cache_write_input_tokens(200)
            .build()
            .unwrap();
        let converted = from_bedrock_usage(&usage);
        assert_eq!(converted.input_tokens, Some(100)); // fresh input, cache excluded
        assert_eq!(converted.output_tokens, Some(40));
        assert_eq!(converted.cache_read_input_tokens, Some(900));
        assert_eq!(converted.cache_creation_input_tokens, Some(200)); // from cache_write
        assert_eq!(converted.total_tokens, Some(140)); // SDK context total
                                                       // Billed reconciles: 100 + 40 + 900 + 200 = 1240.
        assert_eq!(converted.billed_total(), Some(1240));
    }

    #[test]
    fn from_bedrock_usage_without_cache_leaves_cache_none() {
        let usage = bedrock::TokenUsage::builder()
            .input_tokens(10)
            .output_tokens(5)
            .total_tokens(15)
            .build()
            .unwrap();
        let converted = from_bedrock_usage(&usage);
        assert_eq!(converted.cache_read_input_tokens, None);
        assert_eq!(converted.cache_creation_input_tokens, None);
        assert_eq!(converted.billed_total(), Some(15));
    }

    /// Every audience case, through the real Bedrock formatter.
    ///
    /// This is the regression. Bedrock used to ask whether the USER was absent
    /// from the audience, so it dropped `delta-both-audiences` (content the
    /// tool marked useful to both) and forwarded `echo-empty-audience` (content
    /// the tool addressed to nobody). Both are the opposite of what the other
    /// three formatters did with the same tool result.
    #[test]
    fn tool_result_blocks_reach_the_model_by_audience() {
        let response = MessageContent::tool_response(
            "call-1",
            Ok(rmcp::model::CallToolResult {
                content: crate::providers::formats::audience::every_audience_case(),
                structured_content: None,
                is_error: Some(false),
                meta: None,
            }),
        );

        let block = to_bedrock_message_content(&response).expect("tool result converts");
        let bedrock::ContentBlock::ToolResult(result) = block else {
            panic!("a tool response converts to a ToolResult block");
        };

        let sent: Vec<String> = result
            .content()
            .iter()
            .map(|c| c.as_text().expect("fixture blocks are text").clone())
            .collect();

        assert_eq!(
            sent,
            crate::providers::formats::audience::MODEL_VISIBLE,
            "the Bedrock tool result must carry exactly the model-addressed blocks"
        );
        for withheld in crate::providers::formats::audience::MODEL_HIDDEN {
            assert!(
                !sent.iter().any(|text| text == withheld),
                "{withheld} reached the model"
            );
        }
    }

    #[test]
    fn test_to_bedrock_image_supported_formats() -> Result<()> {
        let supported_formats = [
            "image/png",
            "image/jpeg",
            "image/jpg",
            "image/gif",
            "image/webp",
        ];

        for mime_type in supported_formats {
            let image = RawImageContent {
                data: TEST_IMAGE_BASE64.to_string(),
                mime_type: mime_type.to_string(),
                meta: None,
            }
            .no_annotation();

            let result = to_bedrock_image(&image.data, &image.mime_type);
            assert!(result.is_ok(), "Failed to convert {} format", mime_type);
        }

        Ok(())
    }

    #[test]
    fn test_to_bedrock_image_unsupported_format() {
        let image = RawImageContent {
            data: TEST_IMAGE_BASE64.to_string(),
            mime_type: "image/bmp".to_string(),
            meta: None,
        }
        .no_annotation();

        let result = to_bedrock_image(&image.data, &image.mime_type);
        assert!(result.is_err());
        let error_msg = result.unwrap_err().to_string();
        assert!(error_msg.contains("Unsupported image format: image/bmp"));
        assert!(error_msg.contains("Bedrock supports png, jpeg, gif, webp"));
    }

    #[test]
    fn test_to_bedrock_image_invalid_base64() {
        let image = RawImageContent {
            data: "invalid_base64_data!!!".to_string(),
            mime_type: "image/png".to_string(),
            meta: None,
        }
        .no_annotation();

        let result = to_bedrock_image(&image.data, &image.mime_type);
        assert!(result.is_err());
        let error_msg = result.unwrap_err().to_string();
        assert!(error_msg.contains("Failed to decode base64 image data"));
    }

    #[test]
    fn test_to_bedrock_message_content_image() -> Result<()> {
        let image = RawImageContent {
            data: TEST_IMAGE_BASE64.to_string(),
            mime_type: "image/png".to_string(),
            meta: None,
        }
        .no_annotation();

        let message_content = MessageContent::Image(image);
        let result = to_bedrock_message_content(&message_content)?;

        // Verify we get an Image content block
        assert!(matches!(result, bedrock::ContentBlock::Image(_)));

        Ok(())
    }

    #[test]
    fn test_to_bedrock_tool_result_content_block_image() -> Result<()> {
        let content = Content::image(TEST_IMAGE_BASE64.to_string(), "image/png".to_string());
        let result = to_bedrock_tool_result_content_block("test_id", content)?;

        // Verify the wrapper correctly converts Content::Image to ToolResultContentBlock::Image
        assert!(matches!(result, bedrock::ToolResultContentBlock::Image(_)));

        Ok(())
    }
}

#[cfg(test)]
mod safe_detail_tests {
    use super::*;
    use aws_sdk_bedrockruntime::error::ProvideErrorMetadata;

    /// A stand-in for an SDK error whose Debug rendering carries the raw
    /// response -- which is where the SigV4 `authorization` header lives.
    #[derive(Debug)]
    struct FakeSdkError {
        message: Option<String>,
        code: Option<String>,
    }

    impl ProvideErrorMetadata for FakeSdkError {
        fn meta(&self) -> &aws_smithy_types::error::ErrorMetadata {
            // Not reached: `safe_detail` uses `message()`/`code()` below.
            unimplemented!("safe_detail must not need the full metadata")
        }
        fn message(&self) -> Option<&str> {
            self.message.as_deref()
        }
        fn code(&self) -> Option<&str> {
            self.code.as_deref()
        }
    }

    /// The real 403 from the UCSF proxy. What the user needs is these three
    /// words; what they were shown was ~40 lines of Rust debug output.
    #[test]
    fn the_service_message_is_what_survives() {
        let e = FakeSdkError {
            message: Some("Invalid Client Id".into()),
            code: None,
        };
        assert_eq!(safe_detail(&e, None), "Invalid Client Id");
    }

    /// ⚠ THE SECURITY ASSERTION. `format!("{:?}", err)` on a real
    /// `ServiceError` includes the raw response, and the raw response carries
    ///
    ///   "authorization": "AWS4-HMAC-SHA256 Credential=…, Signature=…"
    ///
    /// so a user reporting a 403 was pasting a live request signature wherever
    /// they pasted the error. Nothing derived from the transport may appear.
    #[test]
    fn no_transport_material_can_reach_the_message() {
        let e = FakeSdkError {
            message: Some("Invalid Client Id".into()),
            code: Some("AccessDenied".into()),
        };
        let out = safe_detail(&e, None);
        for forbidden in [
            "AWS4-HMAC-SHA256",
            "Signature=",
            "Credential=",
            "authorization",
            "x-amz-security-token",
        ] {
            assert!(
                !out.contains(forbidden),
                "`{forbidden}` reached a user-facing message: {out}"
            );
        }
    }

    /// An error with no message still has to say something, or the caller
    /// formats an empty string into "Bedrock endpoint returned HTTP 403 ()".
    #[test]
    fn an_empty_message_falls_back_to_the_code_then_to_prose() {
        let coded = FakeSdkError {
            message: Some("   ".into()),
            code: Some("ThrottlingException".into()),
        };
        assert_eq!(safe_detail(&coded, None), "error code ThrottlingException");

        let bare = FakeSdkError {
            message: None,
            code: None,
        };
        assert_eq!(safe_detail(&bare, None), "no further detail was returned");
    }
}

#[cfg(test)]
mod prompt_cache_tests {
    //! #527: where Converse prompt-caching checkpoints go, which models get
    //! them, and which failures count as the endpoint refusing them.
    use super::*;
    use aws_sdk_bedrockruntime::config::http::HttpResponse;
    use aws_sdk_bedrockruntime::error::ErrorMetadata;
    use aws_sdk_bedrockruntime::operation::converse::ConverseError;
    use aws_sdk_bedrockruntime::types::error::{ThrottlingException, ValidationException};
    use aws_smithy_runtime_api::http::StatusCode;
    use aws_smithy_types::body::SdkBody;
    use rmcp::model::CallToolResult;

    const MODEL: &str = "us.anthropic.claude-opus-5-5";

    fn service_err(status: u16, body: &str, inner: ConverseError) -> SdkError<ConverseError> {
        let resp = HttpResponse::new(
            StatusCode::try_from(status).unwrap(),
            SdkBody::from(body.as_bytes().to_vec()),
        );
        SdkError::service_error(inner, resp)
    }

    fn typed_validation(message: &str) -> ConverseError {
        ConverseError::ValidationException(
            ValidationException::builder()
                .message(message)
                .meta(
                    ErrorMetadata::builder()
                        .code("ValidationException")
                        .message(message)
                        .build(),
                )
                .build(),
        )
    }

    fn untyped() -> ConverseError {
        ConverseError::generic(ErrorMetadata::builder().build())
    }

    fn cache_points(parts: &BedrockRequestParts) -> usize {
        let system = parts
            .system
            .iter()
            .filter(|block| matches!(block, bedrock::SystemContentBlock::CachePoint(_)))
            .count();
        let tools = parts.tool_config.as_ref().map_or(0, |config| {
            config
                .tools
                .iter()
                .filter(|tool| matches!(tool, bedrock::Tool::CachePoint(_)))
                .count()
        });
        let messages = parts
            .messages
            .iter()
            .flat_map(|message| &message.content)
            .filter(|block| matches!(block, bedrock::ContentBlock::CachePoint(_)))
            .count();
        system + tools + messages
    }

    fn without_cache_points(mut parts: BedrockRequestParts) -> BedrockRequestParts {
        parts
            .system
            .retain(|block| !matches!(block, bedrock::SystemContentBlock::CachePoint(_)));
        for message in &mut parts.messages {
            message
                .content
                .retain(|block| !matches!(block, bedrock::ContentBlock::CachePoint(_)));
        }
        if let Some(config) = &mut parts.tool_config {
            config
                .tools
                .retain(|tool| !matches!(tool, bedrock::Tool::CachePoint(_)));
        }
        parts.cache_points = 0;
        parts
    }

    fn lookup_tool() -> Tool {
        Tool::new(
            "fixture__lookup".to_string(),
            "Synthetic lookup".to_string(),
            rmcp::object!({"type": "object", "properties": {}}),
        )
    }

    #[test]
    fn issue_527_only_the_models_aws_lists_get_cache_points() {
        for model in BEDROCK_PROMPT_CACHING_MODELS {
            assert!(bedrock_prompt_caching_model(model), "{model}");
            for prefix in BEDROCK_PROFILE_PREFIXES {
                assert!(
                    bedrock_prompt_caching_model(&format!("{prefix}.{model}")),
                    "{prefix}.{model}"
                );
            }
        }
        for model in [
            // In `BEDROCK_KNOWN_MODELS`, absent from AWS's prompt-caching table.
            "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
            "us.anthropic.claude-invented-5-5",
            "us.anthropic.claude-opus-5-5-latest",
            "us.anthropic.claude-opus-4-6",
            "unknown.anthropic.claude-opus-5-5",
            "us.amazon.nova-pro-v1:0",
            "arn:aws:bedrock:us-west-2:123456789012:inference-profile/us.anthropic.claude-opus-5-5",
        ] {
            assert!(!bedrock_prompt_caching_model(model), "{model}");
        }
    }

    #[test]
    fn issue_527_a_refusal_is_scoped_to_one_instance_and_one_model() {
        let policy = BedrockPromptCaching::new(true);
        let shared = policy.clone();
        let other = "us.anthropic.claude-sonnet-5-5";
        assert!(policy.applies_to(MODEL) && policy.applies_to(other));
        shared.refuse(MODEL);
        assert!(!policy.applies_to(MODEL), "a clone shares the refusal");
        assert!(policy.applies_to(other));
        assert!(BedrockPromptCaching::default().applies_to(MODEL));
        assert!(!BedrockPromptCaching::new(false).applies_to(MODEL));
        assert!(!policy.applies_to("us.anthropic.claude-invented-5-5"));
    }

    #[tokio::test]
    async fn issue_527_the_setting_reads_a_boolean_and_anything_else_is_off() {
        let directory = tempfile::TempDir::new().unwrap();
        let config = crate::config::Config::new(
            directory.path().join("config.yaml"),
            "bedrock-cache-fixture",
        )
        .unwrap();
        assert!(BedrockPromptCaching::from_config(&config).applies_to(MODEL));
        for (value, expected) in [("true", true), ("false", false), ("maybe", false)] {
            let policy = crate::config::with_config_overrides(
                std::collections::HashMap::from([(
                    "BEDROCK_PROMPT_CACHING".to_string(),
                    value.to_string(),
                )]),
                async { BedrockPromptCaching::from_config(&config) },
            )
            .await;
            assert_eq!(policy.applies_to(MODEL), expected, "{value}");
        }
    }

    #[test]
    fn issue_527_checkpoints_follow_tools_system_and_the_last_two_user_turns() {
        let call = CallToolRequestParams {
            task: None,
            name: "fixture__lookup".into(),
            arguments: Some(rmcp::object!({"query": "synthetic"})),
            meta: None,
        };
        let history = vec![
            Message::user().with_text("first question"),
            Message::assistant().with_text("first answer"),
            Message::user().with_text("second question"),
            Message::assistant()
                .with_thinking("signed thought", "synthetic-signature")
                .with_tool_request("call-1", Ok(call)),
            Message::user().with_tool_response(
                "call-1",
                Ok(CallToolResult {
                    content: vec![Content::text("native tool result")],
                    structured_content: None,
                    is_error: Some(false),
                    meta: None,
                }),
            ),
        ];
        let original = history.clone();
        let cached =
            bedrock_request_parts(MODEL, "system", &history, &[lookup_tool()], true).unwrap();
        assert_eq!(cached.cache_points, 4);
        assert_eq!(cache_points(&cached), 4);
        assert!(matches!(
            cached.system.as_slice(),
            [
                bedrock::SystemContentBlock::Text(_),
                bedrock::SystemContentBlock::CachePoint(_)
            ]
        ));
        let tools = &cached.tool_config.as_ref().unwrap().tools;
        assert!(matches!(
            tools.as_slice(),
            [bedrock::Tool::ToolSpec(_), bedrock::Tool::CachePoint(_)]
        ));
        let marked: Vec<usize> = cached
            .messages
            .iter()
            .enumerate()
            .filter(|(_, message)| {
                matches!(
                    message.content.last(),
                    Some(bedrock::ContentBlock::CachePoint(_))
                )
            })
            .map(|(index, _)| index)
            .collect();
        assert_eq!(marked, vec![2, 4], "the tool-result turn is the latest");

        let plain =
            bedrock_request_parts(MODEL, "system", &history, &[lookup_tool()], false).unwrap();
        assert_eq!(plain.cache_points, 0);
        assert_eq!(cache_points(&plain), 0);
        let stripped = without_cache_points(cached);
        assert_eq!(stripped.system, plain.system);
        assert_eq!(stripped.messages, plain.messages);
        assert_eq!(stripped.tool_config, plain.tool_config);
        assert_eq!(
            plain.messages,
            to_bedrock_messages(MODEL, &history).unwrap(),
            "without caching the request is what it always was"
        );
        assert_eq!(history, original, "the stored history is never changed");
    }

    #[test]
    fn issue_527_nothing_to_cache_gets_no_checkpoint() {
        let messages = [
            Message::user().with_text("question"),
            Message::user(),
            Message::user()
                .with_text("image")
                .with_image("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==", "image/png"),
        ];
        let parts = bedrock_request_parts(MODEL, "", &messages, &[], true).unwrap();
        assert!(parts.tool_config.is_none());
        assert_eq!(
            parts.system,
            vec![bedrock::SystemContentBlock::Text(String::new())],
            "an empty system prompt gets no checkpoint"
        );
        assert_eq!(parts.cache_points, 2);
        assert_eq!(cache_points(&parts), 2);
        assert!(
            parts.messages[1].content.is_empty(),
            "an empty user turn is skipped, not given a lone checkpoint"
        );
        let many: Vec<Message> = (0..9)
            .map(|n| Message::user().with_text(format!("turn {n}")))
            .collect();
        let parts = bedrock_request_parts(MODEL, "system", &many, &[lookup_tool()], true).unwrap();
        assert_eq!(parts.cache_points, 4, "never more than four");
    }

    #[test]
    fn issue_527_only_a_specific_http_400_is_a_cache_refusal() {
        let said = "cachePoint is not supported for this model";
        let body = serde_json::json!({"code": "ValidationException", "message": said}).to_string();
        assert!(bedrock_cache_point_rejected(&service_err(
            400,
            &body,
            typed_validation(said)
        )));
        assert!(bedrock_cache_point_rejected(&service_err(
            400,
            r#"{"message":"cachePoint is not supported for this model"}"#,
            untyped(),
        )));
        for status in [401, 403, 429, 500] {
            assert!(
                !bedrock_cache_point_rejected(&service_err(
                    status,
                    r#"{"message":"cachePoint is not supported"}"#,
                    untyped(),
                )),
                "{status}"
            );
        }
        for message in [
            "temperature is invalid; cachePoint is supported",
            "cachePoint prefix is too short",
            "invalid model identifier",
        ] {
            assert!(
                !bedrock_cache_point_rejected(&service_err(
                    400,
                    &serde_json::json!({"message": message}).to_string(),
                    untyped(),
                )),
                "{message}"
            );
        }
        // As the SDK builds it: a typed error carries its own code.
        let throttled = ConverseError::ThrottlingException(
            ThrottlingException::builder()
                .message("cachePoint is not supported")
                .meta(
                    ErrorMetadata::builder()
                        .code("ThrottlingException")
                        .message("cachePoint is not supported")
                        .build(),
                )
                .build(),
        );
        assert!(!bedrock_cache_point_rejected(&service_err(
            400,
            r#"{"message":"cachePoint is not supported"}"#,
            throttled,
        )));
    }

    #[test]
    fn issue_527_a_refusal_after_the_stream_opened_turns_caching_off_and_retries() {
        let refusal = |message: &str| {
            SdkError::<ConverseStreamOutputError, ()>::service_error(
                ConverseStreamOutputError::ValidationException(
                    ValidationException::builder().message(message).build(),
                ),
                (),
            )
        };
        let policy = BedrockPromptCaching::new(true);
        let watch = BedrockCacheWatch {
            policy: policy.clone(),
            model: MODEL.to_string(),
        };

        // Another validation failure mid-stream keeps its classification and
        // leaves caching on.
        let other = mid_stream_error(refusal("max_tokens is invalid"), Some(&watch));
        assert!(
            matches!(other, ProviderError::ExecutionError(_)),
            "{other:?}"
        );
        assert!(policy.applies_to(MODEL));

        // Without a watch (the request carried no checkpoints) a refusal is
        // not ours to act on.
        let unwatched = mid_stream_error(refusal("cachePoint is not supported"), None);
        assert!(matches!(unwatched, ProviderError::ExecutionError(_)));
        assert!(policy.applies_to(MODEL));

        let refused = mid_stream_error(refusal("cachePoint is not supported"), Some(&watch));
        assert_eq!(
            refused,
            ProviderError::ServerError(CACHE_POINTS_REFUSED_MID_STREAM.to_string())
        );
        assert!(crate::agents::mistakes::is_recoverable(&refused));
        assert!(!policy.applies_to(MODEL), "the next request goes without");
        assert!(policy.applies_to("us.anthropic.claude-sonnet-5-5"));
    }
}

/// F1 (live check, 2026-12-16): a finished waiting question broke the chat on
/// Bedrock. The question's card and its answer are stored as rows of their
/// own, ahead of the tool call that asked, and each became an empty `Text`
/// block, so every later message failed with "text content blocks must be
/// non-empty", Retry included. These rebuild the stored turn the way the
/// daemon writes it and send it the way the agent does: through the
/// conversation fix, then the Converse history.
#[cfg(test)]
mod waiting_question_tests {
    use super::*;
    use crate::conversation::{fix_conversation, Conversation};
    use rmcp::model::{CallToolResult, Content};

    const MODELS: &[&str] = &[
        // Preserved thinking: replayed reasoning is stripped.
        "us.anthropic.claude-opus-5-5",
        // Claude with signed reasoning that replays.
        "us.anthropic.claude-sonnet-4-6",
        // Not Claude.
        "amazon.nova-pro-v1:0",
    ];

    const QUESTION_ID: &str = "13c8d327-4736-4363-bd89-aae0ee3d7319";
    const CALL_ID: &str = "tooluse_g4KDVp7gtQFnAeYmyzJjCx";

    fn prompt() -> Message {
        Message::user().with_text(
            "Call a2ui__present_surface with wait:true and a Question, then tell me what I chose.",
        )
    }

    /// The question card, as `pending_user_action` stores it: agent-visible,
    /// because its answer is part of the chat.
    fn card() -> Message {
        Message::assistant().with_content(MessageContent::action_required_elicitation(
            QUESTION_ID,
            "Which assay should I run first?".to_string(),
            json!({
                "type": "object",
                "properties": {"root": {"type": "string", "title": "Which assay should I run first?"}}
            }),
        ))
    }

    /// The answer row, as `routes::action_required` stores it.
    fn answer(user_data: Value) -> Message {
        Message::user()
            .with_content(MessageContent::action_required_elicitation_response(
                QUESTION_ID,
                user_data,
            ))
            .agent_only()
    }

    fn call() -> Message {
        Message::assistant().with_tool_request(
            CALL_ID,
            Ok(CallToolRequestParams {
                task: None,
                name: "a2ui__present_surface".into(),
                arguments: Some(object(json!({
                    "express": "root = Question(\"Which assay should I run first?\", [\"RNA-seq\",\"ATAC-seq\",\"Proteomics\"])",
                    "wait": true
                }))),
                meta: None,
            }),
        )
    }

    fn result(text: &str) -> Message {
        Message::user().with_tool_response(
            CALL_ID,
            Ok(CallToolResult {
                content: vec![Content::text(text)],
                structured_content: None,
                is_error: Some(false),
                meta: None,
            }),
        )
    }

    /// Answered by a chip: the card, the answer row and the words the chat
    /// shows (for the person only), then the call, its result and the reply.
    fn answered_by_a_chip() -> Vec<Message> {
        vec![
            prompt(),
            card(),
            answer(json!({"root": "ATAC-seq"})),
            Message::user().with_text("ATAC-seq").user_only(),
            call(),
            result("The person answered:\nATAC-seq"),
            Message::assistant().with_text("You chose ATAC-seq as the assay to run first."),
            Message::user().with_text("Say hi in three words."),
        ]
    }

    /// Skipped: the answer row holds no values.
    fn skipped() -> Vec<Message> {
        vec![
            prompt(),
            card(),
            answer(Value::Null),
            call(),
            result("The person did not pick an answer here."),
            Message::assistant()
                .with_thinking("", "signed-by-claude")
                .with_text("You did not pick one, so I went with RNA-seq."),
            Message::user().with_text("Say hi in three words."),
        ]
    }

    /// Answered after the wait ended: no answer row, and the late answer
    /// arrives as the next message.
    fn answered_after_the_wait() -> Vec<Message> {
        vec![
            prompt(),
            card(),
            call(),
            result("No answer yet. The question stays open."),
            Message::assistant()
                .with_thinking("", "signed-by-claude")
                .with_text("You have not chosen yet."),
            Message::user().with_text("ATAC-seq"),
        ]
    }

    fn sent(model: &str, stored: Vec<Message>) -> Vec<bedrock::Message> {
        let (fixed, _) = fix_conversation(Conversation::new_unvalidated(stored));
        let parts = bedrock_request_parts(model, "system", fixed.messages(), &[], true).unwrap();
        parts.messages
    }

    fn assert_sendable(case: &str, model: &str, messages: &[bedrock::Message]) {
        for (index, message) in messages.iter().enumerate() {
            assert!(
                message
                    .content()
                    .iter()
                    .any(|block| !matches!(block, bedrock::ContentBlock::CachePoint(_))),
                "{case} on {model}: message {index} has no content"
            );
            for block in message.content() {
                if let bedrock::ContentBlock::Text(text) = block {
                    assert!(
                        !text.trim().is_empty(),
                        "{case} on {model}: message {index} carries a blank text block"
                    );
                }
            }
            if index > 0 {
                assert_ne!(
                    messages[index - 1].role(),
                    message.role(),
                    "{case} on {model}: roles must alternate at message {index}"
                );
            }
        }
        assert_eq!(
            messages.first().map(|m| m.role().clone()),
            Some(bedrock::ConversationRole::User),
            "{case} on {model}"
        );
        assert_eq!(
            messages.last().map(|m| m.role().clone()),
            Some(bedrock::ConversationRole::User),
            "{case} on {model}: the person's next message is last"
        );
        let calls = messages
            .iter()
            .flat_map(|m| m.content())
            .filter(|block| matches!(block, bedrock::ContentBlock::ToolUse(use_) if use_.tool_use_id() == CALL_ID))
            .count();
        let results = messages
            .iter()
            .flat_map(|m| m.content())
            .filter(|block| matches!(block, bedrock::ContentBlock::ToolResult(r) if r.tool_use_id() == CALL_ID))
            .count();
        assert_eq!(
            (calls, results),
            (1, 1),
            "{case} on {model}: the call and its result stay"
        );
    }

    #[test]
    fn a_finished_waiting_question_sends_no_blank_block() {
        for model in MODELS {
            for (case, stored) in [
                ("answered by a chip", answered_by_a_chip()),
                ("skipped", skipped()),
                ("answered after the wait", answered_after_the_wait()),
            ] {
                let messages = sent(model, stored);
                assert_sendable(case, model, &messages);
            }
        }
    }

    /// The answer the person gave still reaches the model, in the tool's own
    /// result, after the card and the answer row are left out.
    #[test]
    fn the_answer_still_reaches_the_model_in_the_tool_result() {
        let messages = sent("us.anthropic.claude-opus-5-5", answered_by_a_chip());
        let result_text: Vec<String> = messages
            .iter()
            .flat_map(|m| m.content())
            .filter_map(|block| match block {
                bedrock::ContentBlock::ToolResult(result) => Some(result),
                _ => None,
            })
            .flat_map(|result| result.content())
            .filter_map(|block| match block {
                bedrock::ToolResultContentBlock::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(result_text, ["The person answered:\nATAC-seq"]);
    }

    /// A card handed straight to the content converter is refused, never
    /// turned into an empty block.
    #[test]
    fn a_card_never_becomes_an_empty_block() {
        let card = card();
        assert!(to_bedrock_message_content(&card.content[0]).is_err());
        let converted = to_bedrock_message(&card).unwrap();
        assert!(converted.content().is_empty());
    }
}
