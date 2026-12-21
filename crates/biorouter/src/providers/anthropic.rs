use anyhow::Result;
use async_stream::try_stream;
use async_trait::async_trait;
use futures::TryStreamExt;
use reqwest::StatusCode;
use serde_json::Value;
use std::io;
use tokio::pin;
use tokio_util::io::StreamReader;

use super::api_client::{ApiClient, ApiResponse, AuthMethod};
use super::base::{ConfigKey, MessageStream, ModelInfo, Provider, ProviderMetadata, ProviderUsage};
use super::errors::ProviderError;
use super::formats::anthropic::{
    apply_thinking_block_binding, create_request, error_event, get_usage, map_stop_reason,
    response_to_message, response_to_streaming_message, THINKING_BINDING_CONTROLS_BETA,
};
use super::utils::{get_model, handle_status_openai_compat, map_http_error_to_provider_error};
use crate::config::declarative_providers::DeclarativeProviderConfig;
use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::providers::retry::ProviderRetry;
use crate::providers::utils::RequestLog;
use rmcp::model::Tool;

// Anthropic recommends Opus 5.5 for most workloads (models overview,
// 2026-11-17). Fable 5.2 is an optional tier for demanding work, so it follows
// the daily 5.5 tiers. Their signed thinking uses the binding controls below.
pub const ANTHROPIC_DEFAULT_MODEL: &str = "claude-opus-5-5";
const ANTHROPIC_DEFAULT_FAST_MODEL: &str = "claude-haiku-5-5";
// Keep the declared default first for callers that select from the catalog.
// Sonnet 4.5 retires on 2026-11-30 and is no longer advertised; explicit
// selections remain accepted through `with_unlisted_models`.
const ANTHROPIC_KNOWN_MODELS: &[&str] = &[
    ANTHROPIC_DEFAULT_MODEL,
    "claude-sonnet-5-5",
    "claude-haiku-5-5",
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-opus-5",
    "claude-sonnet-5",
    "claude-fable-5",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-opus-4-6",
    "claude-sonnet-4-6",
    "claude-opus-4-5",
    "claude-opus-4-5-20251101",
    "claude-haiku-4-5",
    "claude-haiku-4-5-20251001",
];

const ANTHROPIC_DOC_URL: &str = "https://platform.claude.com/docs/en/models/overview";
const ANTHROPIC_API_VERSION: &str = "2023-06-01";

#[derive(serde::Serialize)]
pub struct AnthropicProvider {
    #[serde(skip)]
    api_client: ApiClient,
    model: ModelConfig,
    supports_streaming: bool,
    name: String,
}

impl AnthropicProvider {
    pub async fn from_env(model: ModelConfig) -> Result<Self> {
        let model = model.with_fast(ANTHROPIC_DEFAULT_FAST_MODEL.to_string());

        let config = crate::config::Config::global();
        let api_key: String = config.get_secret("ANTHROPIC_API_KEY")?;
        let host: String = config
            .get_param("ANTHROPIC_HOST")
            .unwrap_or_else(|_| "https://api.anthropic.com".to_string());

        let auth = AuthMethod::ApiKey {
            header_name: "x-api-key".to_string(),
            key: api_key,
        };

        let api_client =
            ApiClient::new(host, auth)?.with_header("anthropic-version", ANTHROPIC_API_VERSION)?;

        Ok(Self {
            api_client,
            model,
            supports_streaming: true,
            name: Self::metadata().name,
        })
    }

    pub fn from_custom_config(
        model: ModelConfig,
        config: DeclarativeProviderConfig,
    ) -> Result<Self> {
        let global_config = crate::config::Config::global();
        let api_key: String = global_config
            .get_secret(&config.api_key_env)
            .map_err(|_| anyhow::anyhow!("Missing API key: {}", config.api_key_env))?;

        let auth = AuthMethod::ApiKey {
            header_name: "x-api-key".to_string(),
            key: api_key,
        };

        let api_client = ApiClient::new(config.base_url, auth)?
            .with_header("anthropic-version", ANTHROPIC_API_VERSION)?;

        Ok(Self {
            api_client,
            model,
            supports_streaming: config.supports_streaming.unwrap_or(true),
            name: config.name.clone(),
        })
    }

    /// Build the request body for `model_config` and the one `anthropic-beta`
    /// value it needs, if any.
    ///
    /// The betas are decided from the payload, not from `self.model`:
    /// `complete_with_model` may be asked for a different model (the fast
    /// model), and a header chosen for one model and sent with another's body
    /// is exactly how a `block_binding` field ends up without its beta — a 400.
    fn prepare_request(
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Value, Option<String>), ProviderError> {
        let mut payload = create_request(model_config, system, messages, tools)?;
        let binding = apply_thinking_block_binding(&mut payload);
        let beta = Self::anthropic_beta(&model_config.model_name, binding);
        Ok((payload, beta))
    }

    /// Every beta a request needs, comma-separated into ONE `anthropic-beta`
    /// header. `ApiRequestBuilder::header` replaces rather than appends, so two
    /// separate `anthropic-beta` headers would silently keep only the last —
    /// which is what the claude-3-7 pair below did until 2026-09-25.
    fn anthropic_beta(model_name: &str, thinking_binding: bool) -> Option<String> {
        let mut betas: Vec<&str> = Vec::new();

        if model_name.starts_with("claude-3-7-sonnet-") {
            if std::env::var("CLAUDE_THINKING_ENABLED").is_ok() {
                betas.push("output-128k-2025-02-19");
            }
            betas.push("token-efficient-tools-2025-02-19");
        }
        if thinking_binding {
            betas.push(THINKING_BINDING_CONTROLS_BETA);
        }

        (!betas.is_empty()).then(|| betas.join(","))
    }

    async fn post(
        &self,
        payload: &Value,
        beta: Option<&str>,
    ) -> Result<ApiResponse, ProviderError> {
        let mut request = self.api_client.request("v1/messages");

        if let Some(beta) = beta {
            request = request.header("anthropic-beta", beta)?;
        }

        Ok(request.api_post(payload).await?)
    }

    /// With the binding-controls beta the response names every thinking block
    /// the API dropped (`input_transformations`). A drop is expected rather
    /// than an error here — see `apply_thinking_block_binding` — so it is only
    /// worth a debug line, for whoever is checking why a turn re-planned.
    fn log_input_transformations(response: &Value) {
        if let Some(dropped) = response
            .get("input_transformations")
            .and_then(Value::as_array)
            .filter(|dropped| !dropped.is_empty())
        {
            let detail = serde_json::to_string(dropped).unwrap_or_default();
            tracing::debug!(
                count = dropped.len(),
                "Anthropic dropped replayed thinking blocks: {detail}"
            );
        }
    }

    fn anthropic_api_call_result(response: ApiResponse) -> Result<Value, ProviderError> {
        if response.status != StatusCode::OK {
            return Err(map_http_error_to_provider_error(
                response.status,
                response.payload,
            ));
        }
        let payload = response.payload.ok_or_else(|| {
            ProviderError::RequestFailed("Response body is not valid JSON".to_string())
        })?;
        if payload.get("type").and_then(Value::as_str) == Some("error") {
            return Err(error_event(&payload));
        }
        Ok(payload)
    }
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn metadata() -> ProviderMetadata {
        // Every current Claude model accepts image input (Anthropic's models
        // overview, 2026-11-17). If a text-only Claude ships, switch this to a
        // per-model match.
        //
        // Context windows are per-model, not a blanket 200k: the 5.5 tiers,
        // Fable 5 / 5.1 / 5.2, Sonnet 5 and Opus 4.6+/Sonnet 4.6 are 1M (no beta
        // header), while the 4.5 tier and Haiku 4.5 remain 200k.
        // `context_window_for` is the single source of truth; don't hardcode a
        // number here.
        let models: Vec<ModelInfo> = ANTHROPIC_KNOWN_MODELS
            .iter()
            .map(|&model_name| {
                ModelInfo::new(model_name, ModelConfig::context_window_for(model_name))
                    .with_vision()
            })
            .collect();

        ProviderMetadata::with_models(
            "anthropic",
            "Anthropic",
            "Claude and other models from Anthropic",
            ANTHROPIC_DEFAULT_MODEL,
            models,
            ANTHROPIC_DOC_URL,
            vec![
                ConfigKey::new("ANTHROPIC_API_KEY", true, true, None),
                ConfigKey::new(
                    "ANTHROPIC_HOST",
                    true,
                    false,
                    Some("https://api.anthropic.com"),
                ),
            ],
        )
        .with_unlisted_models()
    }

    fn get_name(&self) -> &str {
        &self.name
    }

    fn computer_use_destination(&self) -> Option<String> {
        self.api_client.computer_use_destination("v1/messages")
    }

    fn session_account(&self) -> Option<super::api_client::SessionAccount<'_>> {
        self.api_client.session_account()
    }

    fn computer_use_destination_identity(&self) -> Option<String> {
        Some(
            self.api_client
                .computer_use_destination_identity("v1/messages"),
        )
    }

    fn get_model_config(&self) -> ModelConfig {
        self.model.clone()
    }

    #[tracing::instrument(
        skip(self, model_config, system, messages, tools),
        fields(model_config, input, output, input_tokens, output_tokens, total_tokens)
    )]
    async fn complete_with_model(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        let (payload, beta) = Self::prepare_request(model_config, system, messages, tools)?;

        let response = self
            .with_retry(|| async { self.post(&payload, beta.as_deref()).await })
            .await?;

        let json_response = Self::anthropic_api_call_result(response)?;
        Self::log_input_transformations(&json_response);

        let message = response_to_message(&json_response)?;
        let usage = get_usage(&json_response)?;
        tracing::debug!("🔍 Anthropic non-streaming parsed usage: input_tokens={:?}, output_tokens={:?}, total_tokens={:?}",
                usage.input_tokens, usage.output_tokens, usage.total_tokens);

        let response_model = get_model(&json_response);
        let mut log = RequestLog::start(&self.model, &payload)?;
        log.write(&json_response, Some(&usage))?;
        let mut provider_usage = ProviderUsage::new(response_model, usage);
        provider_usage.finish_reason = json_response
            .get("stop_reason")
            .and_then(Value::as_str)
            .map(map_stop_reason);
        tracing::debug!(
            "🔍 Anthropic non-streaming returning ProviderUsage: {:?}",
            provider_usage
        );
        Ok((message, provider_usage))
    }

    async fn fetch_supported_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        let response = self.api_client.api_get("v1/models").await?;

        if response.status != StatusCode::OK {
            return Err(map_http_error_to_provider_error(
                response.status,
                response.payload,
            ));
        }

        let json = response.payload.unwrap_or_default();
        let arr = match json.get("data").and_then(|v| v.as_array()) {
            Some(arr) => arr,
            None => return Ok(None),
        };

        let mut models: Vec<String> = arr
            .iter()
            .filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(str::to_string))
            .collect();
        models.sort();
        Ok(Some(models))
    }

    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let (mut payload, beta) = Self::prepare_request(&self.model, system, messages, tools)?;
        payload
            .as_object_mut()
            .unwrap()
            .insert("stream".to_string(), Value::Bool(true));

        let mut request = self.api_client.request("v1/messages");
        let mut log = RequestLog::start(&self.model, &payload)?;

        if let Some(beta) = beta.as_deref() {
            request = request.header("anthropic-beta", beta)?;
        }

        let resp = request.response_post(&payload).await.inspect_err(|e| {
            let _ = log.error(e);
        })?;
        let response = handle_status_openai_compat(resp).await.inspect_err(|e| {
            let _ = log.error(e);
        })?;

        let stream = response.bytes_stream().map_err(io::Error::other);

        Ok(Box::pin(try_stream! {
            let stream_reader = StreamReader::new(stream);
            let framed = tokio_util::codec::FramedRead::new(stream_reader, tokio_util::codec::LinesCodec::new()).map_err(anyhow::Error::from);

            let message_stream = response_to_streaming_message(framed);
            pin!(message_stream);
            while let Some(message) = futures::StreamExt::next(&mut message_stream).await {
                let (message, usage, pending) = message.map_err(|error| {
                    error.downcast::<ProviderError>().unwrap_or_else(|_| {
                        ProviderError::StreamIncomplete("Anthropic's response stream was interrupted.".into())
                    })
                })?;
                log.write(&message, usage.as_ref().map(|f| f.usage).as_ref())?;
                yield (message, usage, pending);
            }
        }))
    }

    fn supports_streaming(&self) -> bool {
        self.supports_streaming
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_refresh_defaults_follow_the_current_daily_and_fast_tiers() {
        let metadata = AnthropicProvider::metadata();
        let leading: Vec<&str> = metadata
            .known_models
            .iter()
            .take(4)
            .map(|model| model.name.as_str())
            .collect();
        assert_eq!(metadata.default_model, "claude-opus-5-5");
        assert_eq!(ANTHROPIC_DEFAULT_FAST_MODEL, "claude-haiku-5-5");
        assert_eq!(
            leading,
            [
                "claude-opus-5-5",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-fable-5-2",
            ]
        );
        assert!(metadata.allows_unlisted_models);
        assert!(metadata
            .known_models
            .iter()
            .any(|model| model.name == "claude-opus-4-8"));
        assert!(!metadata
            .known_models
            .iter()
            .any(|model| model.name.starts_with("claude-sonnet-4-5")));
    }

    #[tokio::test]
    async fn model_refresh_fable_5_2_replays_signed_history_after_a_prefix_change() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, Request, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(|request: &Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                let binding_beta = request
                    .headers
                    .get("anthropic-beta")
                    .and_then(|value| value.to_str().ok());
                if binding_beta != Some(THINKING_BINDING_CONTROLS_BETA)
                    || body["thinking"]["block_binding"]["prefix_mismatch_behavior"] != "drop_block"
                {
                    return ResponseTemplate::new(400).set_body_json(json!({
                        "type": "error",
                        "error": {
                            "type": "invalid_request_error",
                            "message": "The block is bound to a different conversation"
                        }
                    }));
                }
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": "msg_rebound",
                    "type": "message",
                    "role": "assistant",
                    "model": "claude-fable-5-2",
                    "content": [{ "type": "text", "text": "continued" }],
                    "stop_reason": "end_turn",
                    "usage": { "input_tokens": 3, "output_tokens": 1 }
                }))
            })
            .expect(1)
            .mount(&server)
            .await;

        let api_client = ApiClient::new(
            server.uri(),
            AuthMethod::ApiKey {
                header_name: "x-api-key".to_string(),
                key: "test-key".to_string(),
            },
        )
        .unwrap()
        .with_header("anthropic-version", ANTHROPIC_API_VERSION)
        .unwrap();
        let provider = AnthropicProvider {
            api_client,
            model: ModelConfig::new_or_fail("claude-opus-4-8"),
            supports_streaming: true,
            name: "anthropic".to_string(),
        };
        let prior_assistant = response_to_message(&json!({
            "role": "assistant",
            "content": [
                { "type": "thinking", "thinking": "", "signature": "signed-before-prefix-edit" },
                { "type": "redacted_thinking", "data": "opaque-before-prefix-edit" },
                { "type": "text", "text": "earlier answer" }
            ]
        }))
        .unwrap();
        let history = [
            Message::user().with_text("earlier question"),
            prior_assistant,
            Message::user().with_text("continue"),
        ];

        let (answer, _) = provider
            .complete_with_model(
                &ModelConfig::new_or_fail("claude-fable-5-2"),
                "system with a new timestamp",
                &history,
                &[],
            )
            .await
            .expect("a changed prefix must opt into the provider's block-dropping control");
        assert_eq!(answer.as_concat_text(), "continued");

        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["model"], "claude-fable-5-2");
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(
            body["messages"][1]["content"][0]["signature"],
            "signed-before-prefix-edit"
        );
        assert_eq!(
            body["messages"][1]["content"][1]["data"],
            "opaque-before-prefix-edit"
        );
        assert_eq!(body["messages"][1]["content"][2]["text"], "earlier answer");
        assert_eq!(body["messages"][2]["content"][0]["text"], "continue");
        assert!(body.get("temperature").is_none());
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn maps_anthropic_over_limit_response_to_context_length_error() {
        let response = ApiResponse {
            status: StatusCode::BAD_REQUEST,
            payload: Some(json!({
                "type": "error",
                "error": {
                    "type": "invalid_request_error",
                    "message": "prompt is too long: 1000001 tokens > 1000000 maximum"
                }
            })),
        };

        let error = AnthropicProvider::anthropic_api_call_result(response).unwrap_err();

        assert!(matches!(error, ProviderError::ContextLengthExceeded(_)));
    }

    #[test]
    fn anthropic_length_words_do_not_override_validation_or_policy() {
        use crate::providers::errors::ProviderErrorKind;

        for (status, kind, message, expected) in [
            (
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "Too many images",
                ProviderErrorKind::InvalidRequest,
            ),
            (
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "Tool name is too long",
                ProviderErrorKind::InvalidRequest,
            ),
            (
                StatusCode::BAD_REQUEST,
                "policy_violation",
                "Prompt is too long",
                ProviderErrorKind::Policy,
            ),
            (
                StatusCode::OK,
                "policy_violation",
                "Too many images",
                ProviderErrorKind::Policy,
            ),
        ] {
            let error = AnthropicProvider::anthropic_api_call_result(ApiResponse {
                status,
                payload: Some(json!({"type":"error", "error":{"type":kind, "message":message}})),
            })
            .unwrap_err();
            assert_eq!(error.kind(), expected, "{error}");
        }
    }

    #[tokio::test]
    async fn anthropic_stream_preserves_typed_provider_errors() {
        use futures::StreamExt;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"authentication_error\",\"message\":\"PRIVATE_DATA\"}}\n\n",
                "text/event-stream",
            ))
            .expect(1)
            .mount(&server)
            .await;
        let provider = AnthropicProvider {
            api_client: ApiClient::new(
                server.uri(),
                AuthMethod::ApiKey {
                    header_name: "x-api-key".into(),
                    key: "synthetic".into(),
                },
            )
            .unwrap(),
            model: ModelConfig::new_or_fail(ANTHROPIC_DEFAULT_MODEL),
            supports_streaming: true,
            name: "anthropic".into(),
        };
        let mut stream = provider
            .stream("system", &[Message::user().with_text("question")], &[])
            .await
            .unwrap();
        let error = stream.next().await.unwrap().unwrap_err();
        assert!(matches!(error, ProviderError::Authentication(_)));
        assert!(!error.to_string().contains("PRIVATE_DATA"));
        assert!(stream.next().await.is_none());
    }

    #[test]
    fn the_desktop_picker_preselects_the_shipped_default() {
        let metadata = AnthropicProvider::metadata();
        assert_eq!(metadata.default_model, ANTHROPIC_DEFAULT_MODEL);
        assert_eq!(
            metadata
                .known_models
                .first()
                .map(|model| model.name.as_str()),
            Some(ANTHROPIC_DEFAULT_MODEL),
            "the picker would start a desktop user on a model other than the default"
        );
        assert_eq!(
            metadata
                .known_models
                .iter()
                .filter(|model| model.name == ANTHROPIC_DEFAULT_MODEL)
                .count(),
            1,
            "the default is listed exactly once"
        );
        for offered in ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"] {
            assert!(
                metadata
                    .known_models
                    .iter()
                    .any(|model| model.name == offered),
                "{offered} is offered"
            );
        }
    }

    // The 5.5 tiers and Fable 5.1/5.2 bind each thinking block to the prefix it was
    // produced under, and BioRouter's prefix moves on every request (hourly
    // system-prompt timestamp, MOIM). Without `drop_block` a new account's
    // second request 400s.
    #[test]
    fn preserved_thinking_models_opt_into_drop_block_with_the_beta() {
        for model in [
            "claude-opus-5-5",
            "claude-fable-5-2",
            "claude-fable-5-1",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
        ] {
            let config = ModelConfig::new_or_fail(model);
            let (payload, beta) = AnthropicProvider::prepare_request(
                &config,
                "system",
                &[Message::user().with_text("hi")],
                &[],
            )
            .unwrap();

            assert_eq!(
                payload["thinking"],
                json!({
                    "type": "adaptive",
                    "block_binding": { "prefix_mismatch_behavior": "drop_block" }
                }),
                "{model}"
            );
            assert_eq!(
                beta.as_deref(),
                Some(THINKING_BINDING_CONTROLS_BETA),
                "{model}: block_binding without the beta header is a 400"
            );
        }
    }

    #[test]
    fn other_claude_models_send_neither_the_beta_nor_block_binding() {
        for model in [
            "claude-opus-4-8",
            "claude-opus-5",
            "claude-sonnet-5",
            "claude-fable-5",
            "claude-haiku-4-5",
        ] {
            let config = ModelConfig::new_or_fail(model);
            let (payload, beta) = AnthropicProvider::prepare_request(
                &config,
                "system",
                &[Message::user().with_text("hi")],
                &[],
            )
            .unwrap();

            assert_eq!(beta, None, "{model}");
            assert!(
                payload
                    .get("thinking")
                    .and_then(|thinking| thinking.get("block_binding"))
                    .is_none(),
                "{model}"
            );
        }
    }

    // `ApiRequestBuilder::header` replaces a header of the same name, so each
    // beta has to be joined into one value or all but the last are lost.
    #[test]
    fn betas_share_one_comma_separated_header() {
        let beta = AnthropicProvider::anthropic_beta("claude-3-7-sonnet-20250219", true)
            .expect("two betas");
        let parts: Vec<&str> = beta.split(',').collect();
        assert!(
            parts.contains(&"token-efficient-tools-2025-02-19"),
            "{beta}"
        );
        assert!(parts.contains(&THINKING_BINDING_CONTROLS_BETA), "{beta}");
    }

    // The header is decided by the model the BODY names. `complete_with_model`
    // can be handed a different model than the provider was built with (the
    // fast model), and a beta chosen from `self.model` would then ride with
    // the wrong body — or go missing from the one that needs it.
    #[tokio::test]
    async fn the_wire_request_carries_the_beta_for_the_model_it_names() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": "claude-opus-5-5",
                "content": [{ "type": "text", "text": "ok" }],
                "stop_reason": "end_turn",
                "usage": { "input_tokens": 3, "output_tokens": 1 },
                "input_transformations": []
            })))
            .mount(&server)
            .await;

        let api_client = ApiClient::new(
            server.uri(),
            AuthMethod::ApiKey {
                header_name: "x-api-key".to_string(),
                key: "test-key".to_string(),
            },
        )
        .unwrap()
        .with_header("anthropic-version", ANTHROPIC_API_VERSION)
        .unwrap();
        // Built for Opus 4.8, asked for Opus 5.5.
        let provider = AnthropicProvider {
            api_client,
            model: ModelConfig::new_or_fail("claude-opus-4-8"),
            supports_streaming: true,
            name: "anthropic".to_string(),
        };

        provider
            .complete_with_model(
                &ModelConfig::new_or_fail("claude-opus-5-5"),
                "system",
                &[Message::user().with_text("hi")],
                &[],
            )
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(
            request
                .headers
                .get("anthropic-beta")
                .and_then(|value| value.to_str().ok()),
            Some(THINKING_BINDING_CONTROLS_BETA)
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(
            body["thinking"]["block_binding"]["prefix_mismatch_behavior"],
            "drop_block"
        );
    }
}
