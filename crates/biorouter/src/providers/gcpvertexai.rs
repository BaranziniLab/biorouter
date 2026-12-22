use std::io;
use std::time::Duration;

use anyhow::Result;
use async_stream::try_stream;
use async_trait::async_trait;
use futures::StreamExt;
use futures::TryStreamExt;
use once_cell::sync::Lazy;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use tokio::time::sleep;
use tokio_util::io::StreamReader;
use url::Url;

use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::providers::base::{
    ConfigKey, MessageStream, ModelInfo, Provider, ProviderMetadata, ProviderUsage,
};

use crate::providers::errors::ProviderError;
use crate::providers::formats::gcpvertexai::{
    create_request, create_streaming_request, get_usage, response_to_message,
    response_to_streaming_message, GcpLocation, ModelProvider, RequestContext, DEFAULT_MODEL,
    EU_MULTI_REGION, GLOBAL_LOCATION, KNOWN_MODELS, MULTI_REGION_LOCATIONS, US_MULTI_REGION,
};
use crate::providers::gcpauth::GcpAuth;
use crate::providers::retry::RetryConfig;
use crate::providers::utils::RequestLog;
use rmcp::model::Tool;

/// Base URL for GCP Vertex AI documentation
const GCP_VERTEX_AI_DOC_URL: &str = "https://cloud.google.com/vertex-ai";
/// Default timeout for API requests in seconds
const DEFAULT_TIMEOUT_SECS: u64 = 600;
/// Default initial interval for retry (in milliseconds)
const DEFAULT_INITIAL_RETRY_INTERVAL_MS: u64 = 5000;
/// Default maximum number of retries
const DEFAULT_MAX_RETRIES: usize = 6;
/// Default retry backoff multiplier
const DEFAULT_BACKOFF_MULTIPLIER: f64 = 2.0;
/// Default maximum interval for retry (in milliseconds)
const DEFAULT_MAX_RETRY_INTERVAL_MS: u64 = 320_000;
/// Status code for Anthropic's API overloaded error (529)
static STATUS_API_OVERLOADED: Lazy<StatusCode> =
    Lazy::new(|| StatusCode::from_u16(529).expect("Valid status code 529 for API_OVERLOADED"));

fn rate_limit_error_message(response_text: &str) -> String {
    let cite = "See https://cloud.google.com/vertex-ai/generative-ai/docs/error-code-429";
    if response_text.contains("Exceeded the Provisioned Throughput") {
        format!("Exceeded the Provisioned Throughput: {cite}")
    } else {
        format!("Pay-as-you-go resource exhausted: {cite}")
    }
}

const OVERLOADED_ERROR_MSG: &str =
    "Vertex AI Provider API is temporarily overloaded. This is similar to a rate limit \
     error but indicates backend processing capacity issues.";

/// The Vertex API host that serves `location`.
///
/// Only single regions follow the `{region}-aiplatform.googleapis.com`
/// pattern. The global endpoint is the bare `aiplatform.googleapis.com` —
/// `global-aiplatform.googleapis.com` does not exist (measured 2026-09-25: 404
/// against the documented host's 401) — and the multi-regions have their own
/// `aiplatform.{us,eu}.rep.googleapis.com` hosts (Anthropic's "Claude on
/// Vertex AI" endpoint docs). Before this, `GCP_LOCATION=global` produced the
/// non-existent host, so no configuration could reach a global-only model.
fn vertex_host(location: &str) -> String {
    if location == GLOBAL_LOCATION {
        "https://aiplatform.googleapis.com".to_string()
    } else if MULTI_REGION_LOCATIONS.contains(&location) {
        format!("https://aiplatform.{location}.rep.googleapis.com")
    } else {
        format!("https://{location}-aiplatform.googleapis.com")
    }
}

/// Whether `location` keeps a request inside the geography the user chose.
/// Only the `us` / `eu` multi-regions state a geography; a single region or
/// `global` promises nothing, so anything is inside it.
fn in_configured_geography(configured: &str, location: &str) -> bool {
    match configured {
        EU_MULTI_REGION => location == EU_MULTI_REGION || location.starts_with("europe-"),
        US_MULTI_REGION => location == US_MULTI_REGION || location.starts_with("us-"),
        _ => true,
    }
}

fn build_vertex_url(
    host: &str,
    configured_location: &str,
    project_id: &str,
    model_name: &str,
    provider: ModelProvider,
    target_location: &str,
    streaming: bool,
) -> Result<Url, GcpVertexAIError> {
    let host_url = if configured_location == target_location {
        host.to_string()
    } else {
        vertex_host(target_location)
    };

    let base_url =
        Url::parse(&host_url).map_err(|e| GcpVertexAIError::InvalidUrl(e.to_string()))?;

    let endpoint = match (&provider, streaming) {
        (ModelProvider::Anthropic, true) => "streamRawPredict",
        (ModelProvider::Anthropic, false) => "rawPredict",
        (ModelProvider::Google, true) => "streamGenerateContent",
        (ModelProvider::Google, false) => "generateContent",
        (ModelProvider::MaaS(_), true) => "streamGenerateContent",
        (ModelProvider::MaaS(_), false) => "generateContent",
    };

    let path = format!(
        "v1/projects/{}/locations/{}/publishers/{}/models/{}:{}",
        project_id,
        target_location,
        provider.as_str(),
        model_name,
        endpoint
    );

    let mut url = base_url
        .join(&path)
        .map_err(|e| GcpVertexAIError::InvalidUrl(e.to_string()))?;

    if streaming && !matches!(provider, ModelProvider::Anthropic) {
        url.set_query(Some("alt=sse"));
    }

    Ok(url)
}

/// Represents errors specific to GCP Vertex AI operations.
#[derive(Debug, thiserror::Error)]
enum GcpVertexAIError {
    /// Error when URL construction fails
    #[error("Invalid URL configuration: {0}")]
    InvalidUrl(String),

    /// Error during GCP authentication
    #[error("Authentication error: {0}")]
    AuthError(String),
}

/// Provider implementation for Google Cloud Platform's Vertex AI service.
///
/// This provider enables interaction with various AI models hosted on GCP Vertex AI,
/// including Claude and Gemini model families. It handles authentication, request routing,
/// and response processing for the Vertex AI API endpoints.
#[derive(Debug, serde::Serialize)]
pub struct GcpVertexAIProvider {
    /// HTTP client for making API requests
    #[serde(skip)]
    client: Client,
    /// GCP authentication handler
    #[serde(skip)]
    auth: GcpAuth,
    /// Base URL for the Vertex AI API
    host: String,
    /// GCP project identifier
    project_id: String,
    /// GCP region for model deployment
    location: String,
    /// Configuration for the specific model being used
    model: ModelConfig,
    /// Retry configuration for handling rate limit errors
    #[serde(skip)]
    retry_config: RetryConfig,
    #[serde(skip)]
    name: String,
}

impl GcpVertexAIProvider {
    /// Creates a new provider instance from environment configuration.
    ///
    /// This is a convenience method that initializes the provider using
    /// environment variables and default settings.
    ///
    /// # Arguments
    /// * `model` - Configuration for the model to be used
    pub async fn from_env(model: ModelConfig) -> Result<Self> {
        let config = crate::config::Config::global();
        let project_id = config.get_param("GCP_PROJECT_ID")?;
        let location = Self::determine_location(config)?;
        let host = vertex_host(&location);

        let client = Client::builder()
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS))
            .build()?;

        let auth = GcpAuth::new().await?;

        // Load optional retry configuration from environment
        let retry_config = Self::load_retry_config(config);

        Ok(Self {
            client,
            auth,
            host,
            project_id,
            location,
            model,
            retry_config,
            name: Self::metadata().name,
        })
    }

    /// Loads retry configuration from environment variables or uses defaults.
    fn load_retry_config(config: &crate::config::Config) -> RetryConfig {
        // Load max retries for 429 rate limit errors
        let max_retries = config
            .get_param("GCP_MAX_RETRIES")
            .ok()
            .and_then(|v: String| v.parse::<usize>().ok())
            .unwrap_or(DEFAULT_MAX_RETRIES);

        let initial_interval_ms = config
            .get_param("GCP_INITIAL_RETRY_INTERVAL_MS")
            .ok()
            .and_then(|v: String| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_INITIAL_RETRY_INTERVAL_MS);

        let backoff_multiplier = config
            .get_param("GCP_BACKOFF_MULTIPLIER")
            .ok()
            .and_then(|v: String| v.parse::<f64>().ok())
            .unwrap_or(DEFAULT_BACKOFF_MULTIPLIER);

        let max_interval_ms = config
            .get_param("GCP_MAX_RETRY_INTERVAL_MS")
            .ok()
            .and_then(|v: String| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_MAX_RETRY_INTERVAL_MS);

        RetryConfig::new(
            max_retries,
            initial_interval_ms,
            backoff_multiplier,
            max_interval_ms,
        )
    }

    /// Determines the configured GCP location for model deployment.
    ///
    /// Location is determined in the following order:
    /// 1. Custom location from GCP_LOCATION environment variable — a region,
    ///    `global`, or the `us` / `eu` multi-region
    /// 2. Default location (Iowa, us-central1)
    ///
    /// This is where a regional model's request goes. A model Vertex serves
    /// only at global or multi-region is routed per request instead; see
    /// `GcpVertexAIModel::preferred_location`.
    fn determine_location(config: &crate::config::Config) -> Result<String> {
        Ok(config
            .get_param("GCP_LOCATION")
            .ok()
            .filter(|location: &String| !location.trim().is_empty())
            .unwrap_or_else(|| GcpLocation::Iowa.to_string()))
    }

    /// Retrieves an authentication token for API requests.
    async fn get_auth_header(&self) -> Result<String, GcpVertexAIError> {
        self.auth
            .get_token()
            .await
            .map(|token| format!("Bearer {}", token.token_value))
            .map_err(|e| GcpVertexAIError::AuthError(e.to_string()))
    }

    /// The URL for `context`'s model at `location`. The model comes from the
    /// request context, not `self.model`: `complete_with_model` may be asked
    /// for a different model than the provider was built with, and the URL is
    /// what names the model on Vertex (the Claude body carries none).
    fn build_request_url(
        &self,
        context: &RequestContext,
        location: &str,
        streaming: bool,
    ) -> Result<Url, GcpVertexAIError> {
        build_vertex_url(
            &self.host,
            &self.location,
            &self.project_id,
            &context.model.to_string(),
            context.provider(),
            location,
            streaming,
        )
    }

    /// Where to send `context`'s request first, and where to retry if that
    /// fails — `None` when there is nowhere else to try. See
    /// `GcpVertexAIModel::preferred_location` for why a model can be routed
    /// away from the configured location before any request is made.
    ///
    /// With the `us` / `eu` multi-region configured there is never a fallback
    /// outside that geography: honouring that choice is what keeps the
    /// request there, and the fallback fires on any non-auth error (a 400 or a
    /// 500 as much as a 404), so it would resend the whole conversation to the
    /// global endpoint or a US region. ⚠ Until 2026-09-25 only a multi-region
    /// MODEL was held to this; a regional one (Claude Sonnet 4.6, Gemini 2.x,
    /// MaaS) kept its us-east5 / us-central1 fallback under `eu`, and since
    /// `eu` does not serve those models, every turn went to the US. A single
    /// region or `global` keeps the old fallback.
    fn route(configured_location: &str, context: &RequestContext) -> (String, Option<String>) {
        let primary = context.model.preferred_location(configured_location);
        let fallback = context.model.known_location().to_string();
        let fallback = (fallback != primary
            && in_configured_geography(configured_location, &fallback))
        .then_some(fallback);
        (primary, fallback)
    }

    async fn send_request_with_retry(
        &self,
        url: Url,
        payload: &Value,
    ) -> Result<reqwest::Response, ProviderError> {
        let mut rate_limit_attempts = 0;
        let mut overloaded_attempts = 0;
        let mut last_error = None;
        let max_retries = self.retry_config.max_retries;

        loop {
            if rate_limit_attempts > max_retries && overloaded_attempts > max_retries {
                return Err(
                    last_error.unwrap_or_else(|| ProviderError::RateLimitExceeded {
                        details: format!("Exceeded maximum retry attempts ({max_retries})"),
                        retry_delay: None,
                    }),
                );
            }

            let auth_header = self
                .get_auth_header()
                .await
                .map_err(|e| ProviderError::Authentication(e.to_string()))?;

            let response = self
                .client
                .post(url.clone())
                .json(payload)
                .header("Authorization", auth_header)
                .send()
                .await
                .map_err(|e| ProviderError::RequestFailed(e.to_string()))?;

            let status = response.status();

            if status == StatusCode::TOO_MANY_REQUESTS {
                rate_limit_attempts += 1;
                if rate_limit_attempts > max_retries {
                    return Err(
                        last_error.unwrap_or_else(|| ProviderError::RateLimitExceeded {
                            details: format!("Exceeded max retries ({max_retries}) for 429"),
                            retry_delay: None,
                        }),
                    );
                }
                let msg = rate_limit_error_message(&response.text().await.unwrap_or_default());
                tracing::warn!("429 (attempt {rate_limit_attempts}/{max_retries}): {msg}");
                last_error = Some(ProviderError::RateLimitExceeded {
                    details: msg,
                    retry_delay: None,
                });
                sleep(self.retry_config.delay_for_attempt(rate_limit_attempts)).await;
            } else if status == *STATUS_API_OVERLOADED {
                overloaded_attempts += 1;
                if overloaded_attempts > max_retries {
                    return Err(
                        last_error.unwrap_or_else(|| ProviderError::RateLimitExceeded {
                            details: format!("Exceeded max retries ({max_retries}) for 529"),
                            retry_delay: None,
                        }),
                    );
                }
                tracing::warn!(
                    "529 (attempt {overloaded_attempts}/{max_retries}): {OVERLOADED_ERROR_MSG}"
                );
                last_error = Some(ProviderError::RateLimitExceeded {
                    details: OVERLOADED_ERROR_MSG.to_string(),
                    retry_delay: None,
                });
                sleep(self.retry_config.delay_for_attempt(overloaded_attempts)).await;
            } else if status == StatusCode::OK {
                return Ok(response);
            } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                return Err(ProviderError::Authentication(format!(
                    "Authentication failed with status: {status}"
                )));
            } else {
                let response_text = response.text().await.unwrap_or_default();
                let body = serde_json::from_str(&response_text).unwrap_or_default();
                tracing::warn!(
                    "Vertex AI refused a request: {}",
                    crate::logging::refusal(status.as_u16(), &body)
                );
                return Err(ProviderError::RequestFailed(format!(
                    "Request failed with status {status}: {response_text}"
                )));
            }
        }
    }

    async fn post_with_location(
        &self,
        payload: &Value,
        context: &RequestContext,
        location: &str,
    ) -> Result<Value, ProviderError> {
        let url = self
            .build_request_url(context, location, false)
            .map_err(|e| ProviderError::RequestFailed(e.to_string()))?;

        let response = self.send_request_with_retry(url, payload).await?;

        response
            .json::<Value>()
            .await
            .map_err(|e| ProviderError::RequestFailed(format!("Failed to parse response: {e}")))
    }

    async fn post(
        &self,
        payload: &Value,
        context: &RequestContext,
    ) -> Result<Value, ProviderError> {
        let (primary, fallback) = Self::route(&self.location, context);
        let result = self.post_with_location(payload, context, &primary).await;

        match (&result, fallback) {
            (Err(ProviderError::RequestFailed(_)), Some(fallback)) => {
                let model_name = context.model.to_string();
                tracing::warn!(
                    "Trying known location {fallback} for {model_name} instead of {primary}"
                );
                self.post_with_location(payload, context, &fallback).await
            }
            _ => result,
        }
    }

    async fn post_stream_with_location(
        &self,
        payload: &Value,
        context: &RequestContext,
        location: &str,
    ) -> Result<reqwest::Response, ProviderError> {
        let url = self
            .build_request_url(context, location, true)
            .map_err(|e| ProviderError::RequestFailed(e.to_string()))?;

        self.send_request_with_retry(url, payload).await
    }

    async fn post_stream(
        &self,
        payload: &Value,
        context: &RequestContext,
    ) -> Result<reqwest::Response, ProviderError> {
        let (primary, fallback) = Self::route(&self.location, context);
        let result = self
            .post_stream_with_location(payload, context, &primary)
            .await;

        match (&result, fallback) {
            (Err(ProviderError::RequestFailed(_)), Some(fallback)) => {
                let model_name = context.model.to_string();
                tracing::warn!(
                    "Trying known location {fallback} for {model_name} instead of {primary}"
                );
                self.post_stream_with_location(payload, context, &fallback)
                    .await
            }
            _ => result,
        }
    }

    async fn filter_by_org_policy(&self, models: Vec<String>) -> Vec<String> {
        let Ok(auth_header) = self.get_auth_header().await else {
            tracing::debug!("Could not get auth header for org policy check, returning all models");
            return models;
        };

        let url = format!(
            "https://cloudresourcemanager.googleapis.com/v1/projects/{}:getEffectiveOrgPolicy",
            self.project_id
        );

        let payload = serde_json::json!({
            "constraint": "constraints/vertexai.allowedModels"
        });

        let response = match self
            .client
            .post(&url)
            .header("Authorization", &auth_header)
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(
                    "Failed to fetch org policy: {}, returning all models",
                    crate::logging::request_error(&e)
                );
                return models;
            }
        };

        let json = match response.json::<Value>().await {
            Ok(j) => j,
            Err(e) => {
                tracing::debug!(
                    "Failed to parse org policy response: {}, returning all models",
                    crate::logging::request_error(&e)
                );
                return models;
            }
        };

        let allowed_patterns: Vec<String> = json
            .get("listPolicy")
            .and_then(|lp| lp.get("allowedValues"))
            .and_then(|av| av.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();

        if allowed_patterns.is_empty() {
            return models;
        }

        models
            .into_iter()
            .filter(|model| Self::is_model_allowed(model, &allowed_patterns))
            .collect()
    }

    fn is_model_allowed(model: &str, allowed_patterns: &[String]) -> bool {
        let publisher = if model.starts_with("claude-") {
            "anthropic"
        } else if model.starts_with("gemini-") {
            "google"
        } else {
            return true;
        };

        for pattern in allowed_patterns {
            if pattern.contains(&format!("publishers/{publisher}/models/*")) {
                return true;
            }

            let pattern_model = pattern
                .split("/models/")
                .nth(1)
                .map(|s| s.trim_end_matches(":predict").trim_end_matches(":*"));

            if let Some(pattern_model) = pattern_model {
                if model == pattern_model || model.starts_with(&format!("{pattern_model}@")) {
                    return true;
                }
            }
        }

        false
    }
}

#[async_trait]
impl Provider for GcpVertexAIProvider {
    fn metadata() -> ProviderMetadata
    where
        Self: Sized,
    {
        let models: Vec<ModelInfo> = KNOWN_MODELS
            .iter()
            .map(|&name| {
                ModelInfo::new(name, ModelConfig::new_or_fail(name).context_limit()).with_vision()
            })
            .collect();

        ProviderMetadata::with_models(
            "gcp_vertex_ai",
            "GCP Vertex AI",
            "Access variety of AI models such as Claude, Gemini through Vertex AI",
            DEFAULT_MODEL,
            models,
            GCP_VERTEX_AI_DOC_URL,
            vec![
                ConfigKey::new("GCP_PROJECT_ID", true, false, None),
                ConfigKey::new(
                    "GCP_LOCATION",
                    true,
                    false,
                    Some(&GcpLocation::Iowa.to_string()),
                ),
                ConfigKey::new(
                    "GCP_MAX_RETRIES",
                    false,
                    false,
                    Some(&DEFAULT_MAX_RETRIES.to_string()),
                ),
                ConfigKey::new(
                    "GCP_INITIAL_RETRY_INTERVAL_MS",
                    false,
                    false,
                    Some(&DEFAULT_INITIAL_RETRY_INTERVAL_MS.to_string()),
                ),
                ConfigKey::new(
                    "GCP_BACKOFF_MULTIPLIER",
                    false,
                    false,
                    Some(&DEFAULT_BACKOFF_MULTIPLIER.to_string()),
                ),
                ConfigKey::new(
                    "GCP_MAX_RETRY_INTERVAL_MS",
                    false,
                    false,
                    Some(&DEFAULT_MAX_RETRY_INTERVAL_MS.to_string()),
                ),
            ],
        )
        .with_unlisted_models()
    }

    fn get_name(&self) -> &str {
        &self.name
    }

    /// Completes a model interaction by sending a request and processing the response.
    ///
    /// # Arguments
    /// * `system` - System prompt or context
    /// * `messages` - Array of previous messages in the conversation
    /// * `tools` - Array of available tools for the model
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
        // Create request and context
        let (request, context) = create_request(model_config, system, messages, tools)?;
        let mut log = RequestLog::start(model_config, &request)?;

        // Send request and process response
        let response = self.post(&request, &context).await.inspect_err(|e| {
            let _ = log.error(e);
        })?;
        let usage = get_usage(&response, &context)?;

        log.write(&response, Some(&usage))?;

        // Convert response to message
        let message = response_to_message(response, context)?;
        let provider_usage = ProviderUsage::new(model_config.model_name.clone(), usage);

        Ok((message, provider_usage))
    }

    /// Returns the current model configuration.
    fn get_model_config(&self) -> ModelConfig {
        self.model.clone()
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let model_config = self.get_model_config();
        let (mut request, context) =
            create_streaming_request(&model_config, system, messages, tools)?;

        if matches!(context.provider(), ModelProvider::Anthropic) {
            if let Some(obj) = request.as_object_mut() {
                obj.insert("stream".to_string(), Value::Bool(true));
            }
        }

        let mut log = RequestLog::start(&model_config, &request)?;

        let response = self
            .post_stream(&request, &context)
            .await
            .inspect_err(|e| {
                let _ = log.error(e);
            })?;

        let stream = response.bytes_stream().map_err(io::Error::other);

        let context_clone = context.clone();
        Ok(Box::pin(try_stream! {
            let stream_reader = StreamReader::new(stream);
            let framed = tokio_util::codec::FramedRead::new(
                stream_reader,
                tokio_util::codec::LinesCodec::new(),
            )
            .map_err(anyhow::Error::from);

            let mut message_stream = response_to_streaming_message(framed, &context_clone);

            while let Some(message) = message_stream.next().await {
                let (message, usage, pending) = message
                    .map_err(|e| ProviderError::RequestFailed(format!("Stream decode error: {}", e)))?;
                log.write(&message, usage.as_ref().map(|u| &u.usage))?;
                yield (message, usage, pending);
            }
        }))
    }

    async fn fetch_supported_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        let models: Vec<String> = KNOWN_MODELS.iter().map(|s| s.to_string()).collect();
        let filtered = self.filter_by_org_policy(models).await;
        Ok(Some(filtered))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    #[test]
    fn test_retry_config_delay_calculation() {
        let config = RetryConfig::new(5, 1000, 2.0, 32000);

        // First attempt has no delay
        let delay0 = config.delay_for_attempt(0);
        assert_eq!(delay0.as_millis(), 0);

        // First retry should be around initial_interval with jitter
        let delay1 = config.delay_for_attempt(1);
        assert!(delay1.as_millis() >= 800 && delay1.as_millis() <= 1200);

        // Second retry should be around initial_interval * multiplier^1 with jitter
        let delay2 = config.delay_for_attempt(2);
        assert!(delay2.as_millis() >= 1600 && delay2.as_millis() <= 2400);

        // Check that max interval is respected
        let delay10 = config.delay_for_attempt(10);
        assert!(delay10.as_millis() <= 38400); // max_interval_ms * 1.2 (max jitter)
    }

    #[test]
    fn test_status_overloaded_code() {
        // Test that we correctly handle the 529 status code

        // Verify the custom status code is created correctly
        assert_eq!(STATUS_API_OVERLOADED.as_u16(), 529);

        // This is not a standard HTTP status code, so it's classified as server error
        assert!(STATUS_API_OVERLOADED.is_server_error());

        // Should be different from TOO_MANY_REQUESTS (429)
        assert_ne!(*STATUS_API_OVERLOADED, StatusCode::TOO_MANY_REQUESTS);

        // Should be different from SERVICE_UNAVAILABLE (503)
        assert_ne!(*STATUS_API_OVERLOADED, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn test_model_provider_conversion() {
        assert_eq!(ModelProvider::Anthropic.as_str(), "anthropic".to_string());
        assert_eq!(ModelProvider::Google.as_str(), "google".to_string());
        assert_eq!(
            ModelProvider::MaaS("qwen".to_string()).as_str(),
            "qwen".to_string()
        );
    }

    #[test]
    fn test_build_vertex_url_endpoints() {
        let anthropic_url = build_vertex_url(
            "https://us-east5-aiplatform.googleapis.com",
            "us-east5",
            "test-project",
            "claude-sonnet-4@20250514",
            ModelProvider::Anthropic,
            "us-east5",
            false,
        )
        .unwrap();
        assert!(anthropic_url.as_str().contains(":rawPredict"));

        let anthropic_stream = build_vertex_url(
            "https://us-east5-aiplatform.googleapis.com",
            "us-east5",
            "test-project",
            "claude-sonnet-4@20250514",
            ModelProvider::Anthropic,
            "us-east5",
            true,
        )
        .unwrap();
        assert!(anthropic_stream.as_str().contains(":streamRawPredict"));
        assert!(anthropic_stream.query().is_none());

        let google_stream = build_vertex_url(
            "https://us-central1-aiplatform.googleapis.com",
            "us-central1",
            "test-project",
            "gemini-2.5-flash",
            ModelProvider::Google,
            "us-central1",
            true,
        )
        .unwrap();
        assert!(google_stream.as_str().contains(":streamGenerateContent"));
        assert_eq!(google_stream.query(), Some("alt=sse"));
    }

    #[test]
    fn test_build_vertex_url_location_replacement() {
        let url = build_vertex_url(
            "https://us-east5-aiplatform.googleapis.com",
            "us-east5",
            "test-project",
            "claude-sonnet-4@20250514",
            ModelProvider::Anthropic,
            "europe-west1",
            false,
        )
        .unwrap();

        assert!(url
            .as_str()
            .contains("europe-west1-aiplatform.googleapis.com"));
        assert!(url.as_str().contains("locations/europe-west1"));
    }

    #[test]
    fn test_provider_metadata() {
        let metadata = GcpVertexAIProvider::metadata();
        assert!(!metadata.known_models.is_empty());
        assert_eq!(metadata.default_model, "gemini-4-hydrogen");
        // The UI auto-selects the first entry on a provider switch.
        assert_eq!(metadata.known_models[0].name, metadata.default_model);
        assert_eq!(metadata.config_keys.len(), 6);
        assert!(metadata.allows_unlisted_models);
    }

    #[test]
    fn retired_and_invalid_vertex_ids_are_not_advertised() {
        let names: Vec<String> = GcpVertexAIProvider::metadata()
            .known_models
            .into_iter()
            .map(|model| model.name)
            .collect();
        for gone in [
            "gemini-3-pro",
            "gemini-3.1-pro",
            "gemini-2.5-pro",
            "gemini-2.5-flash",
            "gemini-2.5-flash-lite",
        ] {
            assert!(!names.iter().any(|name| name == gone), "{gone}");
        }
        assert!(names.iter().any(|name| name == "gemini-3.1-pro-preview"));
    }

    #[test]
    fn vertex_host_knows_global_and_multi_region_hosts() {
        assert_eq!(vertex_host("global"), "https://aiplatform.googleapis.com");
        assert_eq!(
            vertex_host("us"),
            "https://aiplatform.us.rep.googleapis.com"
        );
        assert_eq!(
            vertex_host("eu"),
            "https://aiplatform.eu.rep.googleapis.com"
        );
        assert_eq!(
            vertex_host("us-central1"),
            "https://us-central1-aiplatform.googleapis.com"
        );
    }

    #[test]
    fn global_target_uses_the_global_host_and_location() {
        let url = build_vertex_url(
            &vertex_host("us-central1"),
            "us-central1",
            "test-project",
            "gemini-3.8-flash",
            ModelProvider::Google,
            "global",
            false,
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "https://aiplatform.googleapis.com/v1/projects/test-project/locations/global/\
             publishers/google/models/gemini-3.8-flash:generateContent"
        );
    }

    fn provider_bound_to(model: &str, location: &str) -> GcpVertexAIProvider {
        GcpVertexAIProvider {
            client: Client::new(),
            auth: GcpAuth::for_test(),
            host: vertex_host(location),
            project_id: "test-project".to_string(),
            location: location.to_string(),
            model: ModelConfig::new_or_fail(model),
            retry_config: RetryConfig::new(0, 1, 1.0, 1),
            name: "gcp_vertex_ai".to_string(),
        }
    }

    /// What the service says of a refused request can quote the request.
    #[test]
    fn a_refused_request_is_logged_by_its_status_and_code() {
        use serde_json::json;
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let lines = ["refused a request: HTTP 400 (code 400)"];
        crate::test_tracing::unmarked_after(&lines, async {
            let server = MockServer::start().await;
            let refusal = json!({"error": {"code": 400, "message": "zebraword"}});
            let token = json!({"access_token": "t", "token_type": "Bearer", "expires_in": 3600});
            for (at, status, body) in [("/token", 200, token), ("/refused", 400, refusal)] {
                Mock::given(path(at))
                    .respond_with(ResponseTemplate::new(status).set_body_json(body))
                    .mount(&server)
                    .await;
            }
            let provider = GcpVertexAIProvider {
                auth: GcpAuth::for_test_at(&server.uri()),
                ..provider_bound_to("gemini-3.8-flash", "us-central1")
            };
            let url = Url::parse(&format!("{}/refused", server.uri())).unwrap();
            let refused = provider.send_request_with_retry(url, &json!({})).await;
            assert!(refused.unwrap_err().to_string().contains("zebraword"));
        });
    }

    /// The URL is what names the model on Vertex (a Claude body carries
    /// none), so `complete_with_model` / `complete_fast` asking for a model
    /// other than the bound one must get that model's URL. It used to be
    /// built from `self.model`, which posted a fast-model Claude request to
    /// the chat model's path — a 404 that `complete_fast` then quietly fell
    /// back from on every call.
    #[test]
    fn request_url_names_the_requested_model_not_the_bound_one() {
        let provider = provider_bound_to("gemini-3.8-flash", "us-central1");
        let context = RequestContext::new("claude-opus-5-5").unwrap();
        let (primary, _) = GcpVertexAIProvider::route(&provider.location, &context);
        let url = provider
            .build_request_url(&context, &primary, false)
            .unwrap();

        assert_eq!(
            url.as_str(),
            "https://aiplatform.googleapis.com/v1/projects/test-project/locations/global/\
             publishers/anthropic/models/claude-opus-5-5:rawPredict"
        );
        assert!(!url.as_str().contains("gemini-3.8-flash"));
    }

    fn route_for(configured: &str, model: &str) -> (String, Option<String>) {
        GcpVertexAIProvider::route(configured, &RequestContext::new(model).unwrap())
    }

    // The default GCP_LOCATION (us-central1) serves none of the Gemini 3.x
    // models, the default among them, and none of the Claude 5.x models. They
    // go straight to global rather than failing at us-central1 first.
    #[test]
    fn models_no_region_serves_route_to_global_from_the_default_location() {
        for model in [
            DEFAULT_MODEL,
            "gemini-3.5-flash",
            "gemini-3.1-pro-preview",
            "claude-opus-5-5",
            "claude-fable-5-1",
            "claude-opus-4-8",
            // Vertex lists Opus 4.7 at global + us/eu only, like 4.8.
            "claude-opus-4-7",
        ] {
            assert_eq!(
                route_for("us-central1", model),
                ("global".to_string(), None),
                "{model}"
            );
        }
    }

    // Regional models keep exactly the old behaviour: the configured region
    // first, the family's known region as the fallback.
    #[test]
    fn regional_models_keep_the_configured_location_and_old_fallback() {
        assert_eq!(
            route_for("us-central1", "claude-opus-4-6"),
            ("us-central1".to_string(), Some("us-east5".to_string()))
        );
        assert_eq!(
            route_for("us-central1", "claude-sonnet-4-6"),
            ("us-central1".to_string(), Some("us-east5".to_string()))
        );
        assert_eq!(
            route_for("us-east5", "claude-sonnet-4-5@20250929"),
            ("us-east5".to_string(), None)
        );
        assert_eq!(
            route_for("europe-west1", "gemini-2.5-flash"),
            ("europe-west1".to_string(), Some("us-central1".to_string()))
        );
    }

    // A user who chose a multi-region for data residency keeps it where the
    // model is served there, with NO fallback to global: the fallback fires on
    // any non-auth error and would resend the conversation outside that
    // geography. A global-only preview still has to go global (the docs say
    // so). A regional model the multi-region does not serve goes to a single
    // region inside it.
    #[test]
    fn a_configured_multi_region_is_honoured_where_the_model_is_served() {
        assert_eq!(
            route_for("eu", "gemini-3.8-flash"),
            ("eu".to_string(), None)
        );
        assert_eq!(route_for("us", "claude-opus-5-5"), ("us".to_string(), None));
        assert_eq!(route_for("eu", "claude-opus-4-7"), ("eu".to_string(), None));
        assert_eq!(
            route_for("us", "claude-sonnet-4-6"),
            ("us-east5".to_string(), None)
        );
        assert_eq!(
            route_for("us", "gemini-2.5-flash"),
            ("us-central1".to_string(), None)
        );
        assert_eq!(
            route_for("eu", "gemini-3-flash-preview"),
            ("global".to_string(), None)
        );
        assert_eq!(
            route_for("global", "claude-sonnet-5"),
            ("global".to_string(), None)
        );
    }

    // `GCP_LOCATION=eu` is a residency choice, and the docs say requests stay
    // in that geography. A regional model is not served at the `eu`
    // multi-region, so it used to fail there on every turn and fall back to
    // us-east5 / us-central1 with the whole conversation. Now it goes to
    // europe-west1 (listed by every regional Claude and Gemini page), and no
    // slot of any `eu` route names a US location or `global` — except the
    // global-only previews, whose primary the docs disclose.
    #[test]
    fn an_eu_configuration_never_routes_a_regional_model_to_the_us() {
        for model in [
            "claude-sonnet-4-6",
            "claude-opus-4-6",
            "claude-haiku-4-5@20251001",
            "claude-sonnet-4-5@20250929",
            "claude-opus-4-5@20251101",
            "gemini-2.5-flash",
        ] {
            assert_eq!(
                route_for("eu", model),
                ("europe-west1".to_string(), None),
                "{model}"
            );
        }
        // A MaaS model keeps the multi-region and surfaces its own error
        // rather than retrying in Iowa.
        assert_eq!(
            route_for("eu", "mistral-large-maas"),
            ("eu".to_string(), None)
        );

        for model in KNOWN_MODELS
            .iter()
            .copied()
            .chain(["gemini-2.5-flash", "mistral-large-maas"])
            .filter(|model| !model.contains("-preview"))
        {
            let (primary, fallback) = route_for("eu", model);
            for location in std::iter::once(primary).chain(fallback) {
                assert!(
                    location == "eu" || location.starts_with("europe-"),
                    "{model} routed to {location} under GCP_LOCATION=eu"
                );
            }
        }
    }

    #[test]
    fn a_us_configuration_never_routes_outside_the_us() {
        for model in KNOWN_MODELS
            .iter()
            .copied()
            .chain(["gemini-2.5-flash", "mistral-large-maas"])
            .filter(|model| !model.contains("-preview"))
        {
            let (primary, fallback) = route_for("us", model);
            for location in std::iter::once(primary).chain(fallback) {
                assert!(
                    location == "us" || location.starts_with("us-"),
                    "{model} routed to {location} under GCP_LOCATION=us"
                );
            }
        }
    }
}

#[cfg(test)]
mod hosted_refresh_tests {
    use super::*;

    #[test]
    fn hosted_refresh_vertex_daily_model_and_partner_catalogue_are_available_routes() {
        let metadata = GcpVertexAIProvider::metadata();
        assert_eq!(metadata.default_model, "gemini-4-hydrogen");
        assert_eq!(metadata.known_models[0].name, metadata.default_model);
        for name in [
            "gemini-4-argon",
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
        ] {
            assert!(
                metadata.known_models.iter().any(|m| m.name == name),
                "{name}"
            );
        }
        for gated in ["gemini-4-carbon", "claude-fable-5-2"] {
            assert!(
                !metadata.known_models.iter().any(|m| m.name == gated),
                "{gated}"
            );
        }
    }
}
