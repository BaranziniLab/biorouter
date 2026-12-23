use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

use super::api_client::{ApiClient, AuthMethod, AuthProvider};
use super::base::{
    ConfigKey, MessageStream, ModelInfo, Provider, ProviderMetadata, ProviderUsage, Usage,
};
use super::embedding::EmbeddingCapable;
use super::errors::ProviderError;
use super::formats::databricks::{create_request, response_to_message};
use super::oauth;
use super::retry::ProviderRetry;
use super::utils::{
    get_model, handle_response_openai_compat, map_http_error_to_provider_error,
    stream_openai_compat, ImageFormat, RequestLog,
};
use crate::config::ConfigError;
use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::providers::formats::openai::get_usage;
use crate::providers::retry::{
    RetryConfig, DEFAULT_BACKOFF_MULTIPLIER, DEFAULT_INITIAL_RETRY_INTERVAL_MS,
    DEFAULT_MAX_RETRIES, DEFAULT_MAX_RETRY_INTERVAL_MS,
};
use rmcp::model::Tool;
use serde_json::json;

const DEFAULT_CLIENT_ID: &str = "databricks-cli";
const DEFAULT_REDIRECT_URL: &str = "http://localhost";
const DEFAULT_SCOPES: &[&str] = &["all-apis", "offline_access"];
const DEFAULT_TIMEOUT_SECS: u64 = 600;

// Verified against the Databricks Foundation Model APIs supported-models page
// (June 2026, refreshed 2026-09-25). Removed retired pay-per-token endpoints:
// claude-3-7-sonnet (Apr 12, 2026), meta-llama-3-1-405b-instruct (Feb 15,
// 2026), dbrx-instruct (Apr 30, 2025), and gemini-2-5-pro / gemini-2-5-flash,
// which retire on Oct 2, 2026 (Databricks names Gemini 3.1 Pro and 3.5 Flash as
// the replacements).
//
// The daily default follows the hosted Claude flagship. Workspace endpoint,
// region and cross-geo permissions remain the user's existing configuration.
pub const DATABRICKS_DEFAULT_MODEL: &str = "databricks-claude-opus-5-5";
const DATABRICKS_DEFAULT_FAST_MODEL: &str = "databricks-gemini-3-5-flash";
// Databricks documents 5.5 tool calling on OpenAI-compatible pay-per-token
// endpoints (2026-11-11). Native reasoning controls and structured output still
// need Messages; this adapter sends neither thinking controls nor response_format.
// Unity-Gateway-only Fable 5.2 / Carbon / Hydrogen are not invocation endpoints.
pub const DATABRICKS_KNOWN_MODELS: &[&str] = &[
    DATABRICKS_DEFAULT_MODEL,
    "databricks-claude-sonnet-5-5",
    "databricks-claude-haiku-5-5",
    "databricks-claude-sonnet-4-6",
    // Claude
    "databricks-claude-sonnet-5",
    "databricks-claude-opus-5",
    "databricks-claude-fable-5",
    "databricks-claude-opus-4-8",
    "databricks-claude-opus-4-7",
    "databricks-claude-opus-4-6",
    "databricks-claude-opus-4-5",
    "databricks-claude-sonnet-4-5",
    "databricks-claude-haiku-4-5",
    // OpenAI hosted endpoints; the unsuffixed GPT-6 Terra does not exist.
    "databricks-gpt-6-1-sol",
    "databricks-gpt-6-1-terra",
    "databricks-gpt-6-astra",
    "databricks-gpt-6-sol",
    "databricks-gpt-6-luna",
    "databricks-gpt-5-6-sol",
    "databricks-gpt-5-6-terra",
    "databricks-gpt-5-6-luna",
    "databricks-gpt-5-5",
    "databricks-gpt-5-5-pro",
    "databricks-gpt-5-4",
    "databricks-gpt-5-4-mini",
    "databricks-gpt-5-4-nano",
    // Google
    "databricks-gemini-3-8-flash",
    "databricks-gemini-3-7-flash",
    "databricks-gemini-3-6-flash",
    "databricks-gemini-3-5-flash",
    "databricks-gemini-3-5-flash-lite",
    "databricks-gemini-3-1-pro",
    "databricks-gemini-3-1-flash-lite",
    "databricks-gemini-3-flash",
    // Meta
    "databricks-meta-llama-3-3-70b-instruct",
    "databricks-llama-4-maverick",
];

/// The listed endpoints that take image input, per the supported-models page's
/// input column (2026-09-25). `databricks-claude-fable-5` is NOT here:
/// Databricks lists it as text-only even though Anthropic's own Fable 5 takes
/// images, and it is Databricks' endpoint that receives the request. Llama 3.3
/// 70B is text-only too.
const DATABRICKS_VISION_MODELS: &[&str] = &[
    "databricks-claude-opus-5-5",
    "databricks-claude-haiku-5-5",
    "databricks-gpt-6-1-sol",
    "databricks-gpt-6-1-terra",
    "databricks-claude-sonnet-4-6",
    "databricks-claude-sonnet-5",
    "databricks-claude-opus-5",
    "databricks-claude-opus-4-8",
    "databricks-claude-opus-4-7",
    "databricks-claude-opus-4-6",
    "databricks-claude-opus-4-5",
    "databricks-claude-sonnet-4-5",
    "databricks-claude-haiku-4-5",
    "databricks-gpt-6-astra",
    "databricks-gpt-6-sol",
    "databricks-gpt-6-luna",
    "databricks-gpt-5-6-sol",
    "databricks-gpt-5-6-terra",
    "databricks-gpt-5-6-luna",
    "databricks-gpt-5-5",
    "databricks-gpt-5-5-pro",
    "databricks-gpt-5-4",
    "databricks-gpt-5-4-mini",
    "databricks-gpt-5-4-nano",
    "databricks-gemini-3-8-flash",
    "databricks-gemini-3-7-flash",
    "databricks-gemini-3-6-flash",
    "databricks-gemini-3-5-flash",
    "databricks-gemini-3-5-flash-lite",
    "databricks-gemini-3-1-pro",
    "databricks-gemini-3-1-flash-lite",
    "databricks-gemini-3-flash",
    "databricks-llama-4-maverick",
];

pub const DATABRICKS_DOC_URL: &str =
    "https://docs.databricks.com/aws/en/machine-learning/foundation-model-apis/supported-models";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DatabricksAuth {
    Token(String),
    OAuth {
        host: String,
        client_id: String,
        redirect_url: String,
        scopes: Vec<String>,
    },
}

impl DatabricksAuth {
    pub fn oauth(host: String) -> Self {
        Self::OAuth {
            host,
            client_id: DEFAULT_CLIENT_ID.to_string(),
            redirect_url: DEFAULT_REDIRECT_URL.to_string(),
            scopes: DEFAULT_SCOPES.iter().map(|s| s.to_string()).collect(),
        }
    }

    pub fn token(token: String) -> Self {
        Self::Token(token)
    }
}

struct DatabricksAuthProvider {
    auth: DatabricksAuth,
}

#[async_trait]
impl AuthProvider for DatabricksAuthProvider {
    async fn get_auth_header(&self) -> Result<(String, String)> {
        let token = match &self.auth {
            DatabricksAuth::Token(token) => token.clone(),
            DatabricksAuth::OAuth {
                host,
                client_id,
                redirect_url,
                scopes,
            } => oauth::get_oauth_token_async(host, client_id, redirect_url, scopes).await?,
        };
        Ok(("Authorization".to_string(), format!("Bearer {}", token)))
    }
}

#[derive(Debug, serde::Serialize)]
pub struct DatabricksProvider {
    #[serde(skip)]
    api_client: ApiClient,
    auth: DatabricksAuth,
    model: ModelConfig,
    image_format: ImageFormat,
    #[serde(skip)]
    retry_config: RetryConfig,
    #[serde(skip)]
    name: String,
}

impl DatabricksProvider {
    pub async fn from_env(model: ModelConfig) -> Result<Self> {
        let config = crate::config::Config::global();

        let mut host: Result<String, ConfigError> = config.get_param("DATABRICKS_HOST");
        if host.is_err() {
            host = config.get_secret("DATABRICKS_HOST")
        }

        if host.is_err() {
            return Err(ConfigError::NotFound(
                "Did not find DATABRICKS_HOST in either config file or keyring".to_string(),
            )
            .into());
        }

        let host = host?;
        let retry_config = Self::load_retry_config(config);

        let auth = if let Ok(api_key) = config.get_secret("DATABRICKS_TOKEN") {
            DatabricksAuth::token(api_key)
        } else {
            DatabricksAuth::oauth(host.clone())
        };

        let auth_method =
            AuthMethod::Custom(Box::new(DatabricksAuthProvider { auth: auth.clone() }));

        let api_client =
            ApiClient::with_timeout(host, auth_method, Duration::from_secs(DEFAULT_TIMEOUT_SECS))?;

        // Create the provider without the fast model first
        let mut provider = Self {
            api_client,
            auth,
            model: model.clone(),
            image_format: ImageFormat::OpenAi,
            retry_config,
            name: Self::metadata().name,
        };

        // Check if the default fast model exists in the workspace
        let model_with_fast = if let Ok(Some(models)) = provider.fetch_supported_models().await {
            if models.contains(&DATABRICKS_DEFAULT_FAST_MODEL.to_string()) {
                tracing::debug!(
                    "Found {} in Databricks workspace, setting as fast model",
                    DATABRICKS_DEFAULT_FAST_MODEL
                );
                model.with_fast(DATABRICKS_DEFAULT_FAST_MODEL.to_string())
            } else {
                tracing::debug!(
                    "{} not found in Databricks workspace, not setting fast model",
                    DATABRICKS_DEFAULT_FAST_MODEL
                );
                model
            }
        } else {
            tracing::debug!("Could not fetch Databricks models, not setting fast model");
            model
        };

        provider.model = model_with_fast;
        Ok(provider)
    }

    fn load_retry_config(config: &crate::config::Config) -> RetryConfig {
        let max_retries = config
            .get_param("DATABRICKS_MAX_RETRIES")
            .ok()
            .and_then(|v: String| v.parse::<usize>().ok())
            .unwrap_or(DEFAULT_MAX_RETRIES);

        let initial_interval_ms = config
            .get_param("DATABRICKS_INITIAL_RETRY_INTERVAL_MS")
            .ok()
            .and_then(|v: String| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_INITIAL_RETRY_INTERVAL_MS);

        let backoff_multiplier = config
            .get_param("DATABRICKS_BACKOFF_MULTIPLIER")
            .ok()
            .and_then(|v: String| v.parse::<f64>().ok())
            .unwrap_or(DEFAULT_BACKOFF_MULTIPLIER);

        let max_interval_ms = config
            .get_param("DATABRICKS_MAX_RETRY_INTERVAL_MS")
            .ok()
            .and_then(|v: String| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_MAX_RETRY_INTERVAL_MS);

        RetryConfig {
            max_retries,
            initial_interval_ms,
            backoff_multiplier,
            max_interval_ms,
        }
    }

    pub fn from_params(host: String, api_key: String, model: ModelConfig) -> Result<Self> {
        let auth = DatabricksAuth::token(api_key);
        let auth_method =
            AuthMethod::Custom(Box::new(DatabricksAuthProvider { auth: auth.clone() }));

        let api_client = ApiClient::with_timeout(host, auth_method, Duration::from_secs(600))?;

        Ok(Self {
            api_client,
            auth,
            model,
            image_format: ImageFormat::OpenAi,
            retry_config: RetryConfig::default(),
            name: Self::metadata().name,
        })
    }

    fn get_endpoint_path(&self, model_name: &str, is_embedding: bool) -> String {
        if is_embedding {
            "serving-endpoints/text-embedding-3-small/invocations".to_string()
        } else {
            format!("serving-endpoints/{}/invocations", model_name)
        }
    }

    async fn post(&self, payload: Value, model_name: Option<&str>) -> Result<Value, ProviderError> {
        let is_embedding = payload.get("input").is_some() && payload.get("messages").is_none();
        let model_to_use = model_name.unwrap_or(&self.model.model_name);
        let path = self.get_endpoint_path(model_to_use, is_embedding);

        let response = self.api_client.response_post(&path, &payload).await?;
        handle_response_openai_compat(response).await
    }
}

#[async_trait]
impl Provider for DatabricksProvider {
    fn metadata() -> ProviderMetadata {
        let models: Vec<ModelInfo> = DATABRICKS_KNOWN_MODELS
            .iter()
            .map(|&name| {
                let info = ModelInfo::new(name, ModelConfig::new_or_fail(name).context_limit());
                if DATABRICKS_VISION_MODELS.contains(&name) {
                    info.with_vision()
                } else {
                    info
                }
            })
            .collect();

        ProviderMetadata::with_models(
            "databricks",
            "Databricks",
            "Models on Databricks AI Gateway",
            DATABRICKS_DEFAULT_MODEL,
            models,
            DATABRICKS_DOC_URL,
            vec![
                ConfigKey::new("DATABRICKS_HOST", true, false, None),
                ConfigKey::new("DATABRICKS_TOKEN", false, true, None),
            ],
        )
        .with_unlisted_models()
    }

    fn get_name(&self) -> &str {
        &self.name
    }

    fn retry_config(&self) -> RetryConfig {
        self.retry_config.clone()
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
        let mut payload =
            create_request(model_config, system, messages, tools, &self.image_format)?;
        payload
            .as_object_mut()
            .expect("payload should have model key")
            .remove("model");

        let mut log = RequestLog::start(&self.model, &payload)?;

        let response = self
            .with_retry(|| self.post(payload.clone(), Some(&model_config.model_name)))
            .await?;

        let message = response_to_message(&response)?;
        let usage = response.get("usage").map(get_usage).unwrap_or_else(|| {
            tracing::debug!("Failed to get usage data");
            Usage::default()
        });
        let response_model = get_model(&response);
        log.write(&response, Some(&usage))?;

        Ok((message, ProviderUsage::new(response_model, usage)))
    }

    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let model_config = self.model.clone();

        let mut payload =
            create_request(&model_config, system, messages, tools, &self.image_format)?;
        payload
            .as_object_mut()
            .expect("payload should have model key")
            .remove("model");

        payload
            .as_object_mut()
            .unwrap()
            .insert("stream".to_string(), Value::Bool(true));

        let path = self.get_endpoint_path(&model_config.model_name, false);
        let mut log = RequestLog::start(&self.model, &payload)?;
        let response = self
            .with_retry(|| async {
                let resp = self.api_client.response_post(&path, &payload).await?;
                if !resp.status().is_success() {
                    let status = resp.status();
                    let error_text = resp.text().await.unwrap_or_default();

                    // Parse as JSON if possible to pass to map_http_error_to_provider_error
                    let json_payload = serde_json::from_str::<Value>(&error_text).ok();
                    return Err(map_http_error_to_provider_error(status, json_payload));
                }
                Ok(resp)
            })
            .await
            .inspect_err(|e| {
                let _ = log.error(e);
            })?;

        stream_openai_compat(response, log)
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_embeddings(&self) -> bool {
        true
    }

    async fn create_embeddings(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>, ProviderError> {
        EmbeddingCapable::create_embeddings(self, texts)
            .await
            .map_err(|e| ProviderError::ExecutionError(e.to_string()))
    }

    async fn fetch_supported_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        let response = match self
            .api_client
            .response_get("api/2.0/serving-endpoints")
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                tracing::warn!(
                    "Failed to fetch Databricks models: {}",
                    crate::logging::error_kind(&e)
                );
                return Ok(None);
            }
        };

        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.json().await.unwrap_or_default();
            tracing::warn!(
                "Failed to fetch Databricks models: {}",
                crate::logging::refusal(status, &body)
            );
            return Ok(None);
        }

        let json: Value = match response.json().await {
            Ok(json) => json,
            Err(e) => {
                tracing::warn!(
                    "Failed to parse Databricks API response: {}",
                    crate::logging::request_error(&e)
                );
                return Ok(None);
            }
        };

        let endpoints = match json.get("endpoints").and_then(|v| v.as_array()) {
            Some(endpoints) => endpoints,
            None => {
                tracing::warn!(
                    "Unexpected response format from Databricks API: missing 'endpoints' array"
                );
                return Ok(None);
            }
        };

        let models: Vec<String> = endpoints
            .iter()
            .filter_map(|endpoint| {
                endpoint
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(|name| name.to_string())
            })
            .collect();

        if models.is_empty() {
            Ok(None)
        } else {
            Ok(Some(models))
        }
    }
}

#[async_trait]
impl EmbeddingCapable for DatabricksProvider {
    async fn create_embeddings(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(vec![]);
        }

        let request = json!({
            "input": texts,
        });

        let response = self.with_retry(|| self.post(request.clone(), None)).await?;

        let embeddings = response["data"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Invalid response format: missing data array"))?
            .iter()
            .map(|item| {
                item["embedding"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("Invalid embedding format"))?
                    .iter()
                    .map(|v| v.as_f64().map(|f| f as f32))
                    .collect::<Option<Vec<f32>>>()
                    .ok_or_else(|| anyhow::anyhow!("Invalid embedding values"))
            })
            .collect::<Result<Vec<Vec<f32>>>>()?;

        Ok(embeddings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_model_list_is_logged_by_its_status_and_code() {
        let text = crate::test_tracing::logged_when_the_model_list_is_refused(|host| {
            let model = ModelConfig::new_or_fail(DATABRICKS_DEFAULT_MODEL);
            DatabricksProvider::from_params(host, "fixture".into(), model).unwrap()
        });
        for why in ["HTTP 403 (code no_access)\n", "HTTP 502\n"] {
            let line = format!("Failed to fetch Databricks models: {why}");
            assert!(text.contains(&line), "no {line:?} in:\n{text}");
        }
    }

    #[test]
    fn default_model_is_listed_first() {
        let metadata = DatabricksProvider::metadata();
        assert_eq!(metadata.default_model, DATABRICKS_DEFAULT_MODEL);
        // The model switcher preselects entry 0, so it must be the default.
        assert_eq!(metadata.known_models[0].name, DATABRICKS_DEFAULT_MODEL);
        assert!(DATABRICKS_KNOWN_MODELS.contains(&DATABRICKS_DEFAULT_FAST_MODEL));
    }

    #[test]
    fn catalog_carries_the_september_2026_lineup_and_drops_retirements() {
        for added in [
            "databricks-claude-opus-5",
            "databricks-claude-sonnet-5",
            "databricks-gpt-6-astra",
            "databricks-gpt-6-sol",
            "databricks-gpt-6-luna",
            "databricks-gpt-5-6-sol",
            "databricks-gpt-5-6-terra",
            "databricks-gpt-5-6-luna",
            "databricks-gemini-3-8-flash",
            "databricks-gemini-3-7-flash",
            "databricks-gemini-3-6-flash",
            "databricks-gemini-3-5-flash-lite",
        ] {
            assert!(DATABRICKS_KNOWN_MODELS.contains(&added), "{added} listed");
            assert!(
                DATABRICKS_VISION_MODELS.contains(&added),
                "{added} takes images"
            );
        }

        // Gemini 2.5 retired Oct 2, 2026. Fable remains off this adapter
        // pending its own hosted protocol checks. GPT-6 Terra does not exist.
        for absent in [
            "databricks-gemini-2-5-pro",
            "databricks-gemini-2-5-flash",
            "databricks-claude-fable-5-1",
            "databricks-gpt-6-terra",
        ] {
            assert!(
                !DATABRICKS_KNOWN_MODELS.contains(&absent),
                "{absent} not listed"
            );
        }

        // Every vision entry names a listed model, so the two lists cannot
        // drift apart silently.
        for vision in DATABRICKS_VISION_MODELS {
            assert!(DATABRICKS_KNOWN_MODELS.contains(vision), "{vision} listed");
        }
    }

    #[test]
    fn vision_follows_databricks_not_the_upstream_vendor() {
        let metadata = DatabricksProvider::metadata();
        let find = |name: &str| {
            metadata
                .known_models
                .iter()
                .find(|m| m.name == name)
                .unwrap_or_else(|| panic!("{name} listed"))
                .clone()
        };

        // Databricks lists Fable 5 as text-only.
        assert_eq!(find("databricks-claude-fable-5").supports_vision, None);
        assert_eq!(
            find("databricks-meta-llama-3-3-70b-instruct").supports_vision,
            None
        );
        for name in ["databricks-claude-sonnet-5", "databricks-gpt-6-astra"] {
            let info = find(name);
            assert_eq!(info.supports_vision, Some(true), "{name}");
            assert!(info
                .supported_input_mime_types
                .as_ref()
                .is_some_and(|mimes| mimes.iter().any(|m| m == "image/png")));
        }
    }

    #[test]
    fn doc_link_points_at_the_supported_models_page() {
        assert_eq!(
            DatabricksProvider::metadata().model_doc_link,
            "https://docs.databricks.com/aws/en/machine-learning/foundation-model-apis/supported-models"
        );
    }
}

#[cfg(test)]
mod hosted_refresh_tests {
    use super::*;
    use crate::conversation::message::MessageContent;
    use rmcp::model::{CallToolResult, Content};

    #[test]
    fn hosted_refresh_databricks_catalogue_respects_hosted_vision_and_endpoint_scope() {
        let metadata = DatabricksProvider::metadata();
        assert_eq!(metadata.default_model, "databricks-claude-opus-5-5");
        let names: Vec<_> = metadata
            .known_models
            .iter()
            .take(3)
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "databricks-claude-opus-5-5",
                "databricks-claude-sonnet-5-5",
                "databricks-claude-haiku-5-5"
            ]
        );
        for (name, vision) in [
            ("databricks-claude-opus-5-5", Some(true)),
            ("databricks-claude-sonnet-5-5", None),
            ("databricks-claude-haiku-5-5", Some(true)),
            ("databricks-gpt-6-1-sol", Some(true)),
            ("databricks-gpt-6-1-terra", Some(true)),
        ] {
            assert_eq!(
                metadata
                    .known_models
                    .iter()
                    .find(|m| m.name == name)
                    .unwrap()
                    .supports_vision,
                vision,
                "{name}"
            );
        }
        for unavailable in [
            "system.ai.gemini-4-carbon",
            "databricks-gemini-4-carbon",
            "system.ai.gemini-4-hydrogen",
            "databricks-claude-fable-5-2",
        ] {
            assert!(
                !DATABRICKS_KNOWN_MODELS.contains(&unavailable),
                "{unavailable} needs another endpoint"
            );
        }
    }

    #[test]
    fn hosted_refresh_databricks_claude_55_tool_history_is_openai_compatible() {
        let tool: Tool = serde_json::from_value(json!({"name":"lookup","description":"Look up a record","inputSchema":{"type":"object","properties":{}}})).unwrap();
        let response = json!({"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"lookup","arguments":"{}"}}]}}]});
        let assistant = response_to_message(&response).unwrap();
        assert!(assistant
            .content
            .iter()
            .any(|c| matches!(c, MessageContent::ToolRequest(_))));
        let history = vec![
            Message::user().with_text("look up record"),
            assistant,
            Message::user().with_tool_response(
                "call-1",
                Ok(CallToolResult::success(vec![Content::text("found")])),
            ),
        ];
        for name in [
            "databricks-claude-opus-5-5",
            "databricks-claude-sonnet-5-5",
            "databricks-claude-haiku-5-5",
            "databricks-gpt-6-1-sol",
            "databricks-gpt-6-1-terra",
        ] {
            let config = ModelConfig::new_or_fail(name)
                .with_temperature(Some(0.0))
                .with_max_tokens(Some(1024));
            let payload = create_request(
                &config,
                "system",
                &history,
                std::slice::from_ref(&tool),
                &ImageFormat::OpenAi,
            )
            .unwrap();
            assert_eq!(
                payload["messages"][2]["tool_calls"][0]["id"], "call-1",
                "{name}"
            );
            assert_eq!(payload["messages"][3]["role"], "tool", "{name}");
            assert_eq!(payload["messages"][3]["tool_call_id"], "call-1", "{name}");
            assert_eq!(payload["messages"][3]["content"], "found", "{name}");
            assert_eq!(payload["max_tokens"], 1024, "{name}");
            assert!(payload.get("temperature").is_none(), "{name}");
            assert!(payload.get("response_format").is_none(), "{name}");
        }
    }
}
