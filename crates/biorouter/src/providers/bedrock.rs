use super::base::{ConfigKey, ModelInfo, Provider, ProviderMetadata, ProviderUsage};
use super::errors::ProviderError;
use super::retry::{ProviderRetry, RetryConfig};
use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::providers::utils::RequestLog;
use anyhow::Result;
use async_trait::async_trait;
use aws_sdk_bedrockruntime::config::{ProvideCredentials, Region, Token};
use aws_sdk_bedrockruntime::{types as bedrock, Client};
use rmcp::model::Tool;
use std::time::Duration;

use aws_sdk_bedrockruntime::operation::converse_stream::ConverseStreamOutput as ConverseStreamResponse;

use super::base::MessageStream;
// Import the migrated helper functions from providers/formats/bedrock.rs
use super::formats::bedrock::{
    bedrock_blocking_inference_config, bedrock_cache_point_rejected, bedrock_inference_config,
    bedrock_message_stream_watching_cache, bedrock_request_parts, bedrock_request_timeout,
    classify_bedrock_converse_error, classify_bedrock_converse_stream_error, from_bedrock_message,
    from_bedrock_usage, map_bedrock_stop_reason, BedrockCacheWatch, BedrockPromptCaching,
    BedrockRequestParts, BedrockTimeLimit,
};

pub const BEDROCK_DOC_LINK: &str =
    "https://docs.aws.amazon.com/bedrock/latest/userguide/models-supported.html";

pub const BEDROCK_DEFAULT_MODEL: &str = "us.anthropic.claude-opus-5-5";
// Verified against the AWS Bedrock model cards + lifecycle page (2026-09-25).
// Every id is a `us.` geo cross-region inference profile. The id shape follows
// the model generation, not a rule: Opus 4.7 and everything newer (and Sonnet
// 4.6) are un-suffixed, Opus 4.6 alone is `-v1`, and the 4.5 generation keeps
// its dated `-v1:0` id. Removed earlier: claude-sonnet-4-20250514 (Bedrock
// Legacy since Apr 2026, EOL 2026-10-14) and claude-opus-4-1 (Legacy since
// 2026-07-08).
//
// The capable daily default and first picker entry agree. Account and region
// entitlements still determine which inference profiles can be called.
//
// Not listed although Active on Bedrock: `us.anthropic.claude-opus-4-7` and
// `us.anthropic.claude-fable-5`. Opus 4.8 and Fable 5.1 supersede them at the
// same price and 1M window. `model.rs` still sizes both for an id typed
// through "Enter a model not listed", so its `us.anthropic.claude-opus-4-7`
// row is deliberate, not an orphan.
pub const BEDROCK_KNOWN_MODELS: &[&str] = &[
    // Claude Opus 5.5 (Bedrock launch 2026-09-22, 1M context, 128K output).
    // Its reasoning blocks are bound to the conversation prefix, so
    // `to_bedrock_messages` strips them from the history it replays.
    "us.anthropic.claude-opus-5-5",
    // Claude Sonnet 5.5 and Haiku 5.5 (1M context, 128K output). Same
    // preserved-thinking handling, and neither takes a temperature. Both ids
    // answered through UCSF's Versa Bedrock gateway on 2026-11-12, which
    // forwards AWS's own ids, so these spellings are AWS's.
    "us.anthropic.claude-sonnet-5-5",
    "us.anthropic.claude-haiku-5-5",
    // Claude Fable 5.1 (2026-09-01, 1M). Same preserved-thinking handling.
    // The AWS account must set Bedrock's data-retention mode to `aws_review`
    // or every request fails, and it runs blocking cyber/life-science
    // classifiers that end a turn with stop_reason `refusal`.
    "us.anthropic.claude-fable-5-1",
    // Claude Opus 5 (2026-07-24, 1M)
    "us.anthropic.claude-opus-5",
    // Claude Sonnet 5 / Opus 4.8
    "us.anthropic.claude-sonnet-5",
    "us.anthropic.claude-opus-4-8",
    // Claude Sonnet 4.6 (1M context)
    "us.anthropic.claude-sonnet-4-6",
    // Claude Opus 4.6 (1M context)
    "us.anthropic.claude-opus-4-6-v1",
    // Claude Opus 4.5 (Nov 2025 versioned ID, 200K)
    "us.anthropic.claude-opus-4-5-20251101-v1:0",
    // Claude Sonnet 4.5 (Sep 2025 versioned ID, 200K)
    "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
    // Claude Haiku 4.5 (Oct 2025 versioned ID, 200K)
    "us.anthropic.claude-haiku-4-5-20251001-v1:0",
];

pub const BEDROCK_DEFAULT_MAX_RETRIES: usize = 6;
pub const BEDROCK_DEFAULT_INITIAL_RETRY_INTERVAL_MS: u64 = 2000;
pub const BEDROCK_DEFAULT_BACKOFF_MULTIPLIER: f64 = 2.0;
pub const BEDROCK_DEFAULT_MAX_RETRY_INTERVAL_MS: u64 = 120_000;

/// The AWS profile files an account's profile is read from: this computer's (the
/// SDK's own locations), or given contents in a test.
struct AccountProfileFiles {
    config: Option<String>,
    credentials: Option<String>,
    given: bool,
}

impl AccountProfileFiles {
    fn of_this_computer() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let read = |variable: &str, fallback: std::path::PathBuf| {
            let path = std::env::var_os(variable)
                .map(std::path::PathBuf::from)
                .unwrap_or(fallback);
            std::fs::read_to_string(path).ok()
        };
        Self {
            config: read("AWS_CONFIG_FILE", home.join(".aws").join("config")),
            credentials: read(
                "AWS_SHARED_CREDENTIALS_FILE",
                home.join(".aws").join("credentials"),
            ),
            given: false,
        }
    }

    #[cfg(test)]
    fn given(config: &str, credentials: &str) -> Self {
        Self {
            config: Some(config.to_string()),
            credentials: Some(credentials.to_string()),
            given: true,
        }
    }

    #[allow(deprecated)]
    fn sdk_files(&self) -> Option<aws_config::profile::profile_file::ProfileFiles> {
        use aws_config::profile::profile_file::{ProfileFileKind, ProfileFiles};
        if !self.given {
            return None;
        }
        Some(
            ProfileFiles::builder()
                .include_default_config_file(false)
                .include_default_credentials_file(false)
                .with_contents(
                    ProfileFileKind::Config,
                    self.config.clone().unwrap_or_default(),
                )
                .with_contents(
                    ProfileFileKind::Credentials,
                    self.credentials.clone().unwrap_or_default(),
                )
                .build(),
        )
    }

    /// The `credential_source` the profile, or a profile it names as its
    /// `source_profile`, takes its credentials from, if any.
    fn credential_source(&self, profile: &str) -> Option<String> {
        let mut name = profile.to_string();
        for _ in 0..8 {
            let config = self.config.as_deref().map(|text| {
                let header = if name == "default" {
                    "default".to_string()
                } else {
                    format!("profile {name}")
                };
                ini_section(text, &header)
            });
            let credentials = self
                .credentials
                .as_deref()
                .map(|text| ini_section(text, &name));
            let lookup = |key: &str| {
                config
                    .as_ref()
                    .and_then(|section| section.get(key).cloned())
                    .or_else(|| {
                        credentials
                            .as_ref()
                            .and_then(|section| section.get(key).cloned())
                    })
            };
            if let Some(source) = lookup("credential_source") {
                return Some(source);
            }
            match lookup("source_profile") {
                Some(next) if next != name => name = next,
                _ => return None,
            }
        }
        None
    }
}

/// The keys of one `[header]` section of an AWS profile file, lower-cased.
fn ini_section(text: &str, header: &str) -> std::collections::HashMap<String, String> {
    let mut inside = false;
    let mut keys = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            inside = name.split_whitespace().collect::<Vec<_>>().join(" ") == header;
            continue;
        }
        if inside {
            if let Some((key, value)) = line.split_once('=') {
                keys.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
    }
    keys
}

#[derive(Debug, serde::Serialize)]
pub struct BedrockProvider {
    #[serde(skip)]
    client: Client,
    model: ModelConfig,
    #[serde(skip)]
    retry_config: RetryConfig,
    #[serde(skip)]
    name: String,
    /// Converse prompt caching (#527): which models get cache checkpoints,
    /// and which ones this endpoint refused them for.
    #[serde(skip)]
    prompt_caching: BedrockPromptCaching,
    /// How long a model request may wait for its reply.
    #[serde(skip)]
    time_limit: BedrockTimeLimit,
}

impl BedrockProvider {
    pub async fn from_env(model: ModelConfig) -> Result<Self> {
        let config = crate::config::Config::global();
        if super::provider_profiles::profile_config_is_active() {
            return Self::for_account(model, config, None).await;
        }

        // The `AWS_*` keys BioRouter's own stores hold, read WITHOUT touching the
        // process environment.
        //
        // ⚠ This used to be a closure over `config.all_values()` and
        // `config.all_secrets()` that called `std::env::set_var` on every `AWS_`
        // key. `all_secrets()` is the keyring, so the closure exported the user's
        // real `AWS_SECRET_ACCESS_KEY` — and every process spawned afterwards
        // inherits the environment, the agent's own `developer__shell` included.
        // A chat on a public model could read the credential straight out of it.
        // `set_var` is also unsound in a multi-threaded process, which is why
        // Rust 2024 made it `unsafe`. The settings now reach the SDK through the
        // client builder instead; see `providers::aws_stored_settings` for the
        // precedence rule it preserves (the store still beats the environment).
        let stored = crate::providers::aws_stored_settings::StoredAwsSettings::read(config);

        // ⚠ `AWS_ENDPOINT_URL_BEDROCK` is not an endpoint for this provider. The
        // AWS SDK aims Bedrock Runtime at `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`,
        // from the environment, or from `config.yaml` through the `stored.apply`
        // below, or at an AWS profile's `services` section; that is how a VPC
        // endpoint or a proxy is meant to be set. `AWS_ENDPOINT_URL_BEDROCK` is
        // the name the SDK derives for a different service, the Bedrock control
        // plane.
        //
        // This used to promote it to `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`, added
        // on 2026-04-12 for configs and setup scripts that used the short name,
        // a month before Versa Bedrock existed. But every Biorouter surface that
        // has written that key wrote it for Versa Bedrock: its onboarding card on
        // every connect, its Settings form on every save, `biorouter configure`
        // when asked to. So once Versa was set up, the promotion made UCSF's
        // gateway THIS provider's endpoint, and the user's own AWS-signed
        // requests went there and were refused. Versa reads its own
        // `VERSA_BEDROCK_ENDPOINT` now, but installs keep the old key, so it has
        // to be ignored here, not merely left unwritten (2026-09-11).

        // Use load_defaults() which supports AWS SSO, profiles, and environment variables
        let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());

        if let Ok(profile_name) = config.get_param::<String>("AWS_PROFILE") {
            if !profile_name.is_empty() {
                loader = loader.profile_name(&profile_name);
            }
        }

        // Check for AWS_REGION configuration
        if let Ok(region) = config.get_param::<String>("AWS_REGION") {
            if !region.is_empty() {
                loader = loader.region(aws_config::Region::new(region));
            }
        }

        // Bound a hung/stalled endpoint so a turn can't wait forever (see
        // `bedrock_timeout_config`). Without this, an endpoint that accepts the
        // connection but never answers freezes the agent with no error.
        if let Some(timeout_config) = super::formats::bedrock::bedrock_timeout_config(config) {
            loader = loader.timeout_config(timeout_config);
        }

        // LAST, so the store still outranks the environment the way the export
        // did: `set_var` overwrote, and an explicit value on the loader beats
        // what the SDK would have read for itself. A store holding nothing sets
        // nothing, and the SDK's own chain (env, SSO, profile, IMDS) runs
        // untouched — two rows in `bedrock_namespace_tests` depend on that.
        //
        // `AWS_ENDPOINT_URL_BEDROCK_RUNTIME` is this service's variable, per the
        // note above; `AWS_ENDPOINT_URL` is the SDK's cross-service fallback.
        // Named by service, not by key, so both are keys `destination_keys`
        // classifies and `/config/upsert` gates.
        let loader = stored.apply(
            loader,
            "BedrockStoredSettings",
            crate::providers::aws_stored_settings::AwsService::BedrockRuntime,
        );

        let sdk_config = loader.load().await;

        // Validate credentials or return error back up
        sdk_config
            .credentials_provider()
            .ok_or_else(|| anyhow::anyhow!("No AWS credentials provider configured"))?
            .provide_credentials()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to load AWS credentials: {}. Make sure to run 'aws sso login --profile <your-profile>' if using SSO", e))?;

        Ok(Self::with_client(model, Client::new(&sdk_config), config))
    }

    /// An account's own client (decision P-5). Its credentials are the account's alone:
    ///
    /// - with a Bedrock API key, the bearer client;
    /// - otherwise an explicit profile-file credentials provider for the account's
    ///   `AWS_PROFILE` (SSO and `credential_process` work as the person's profile file
    ///   declares them), its region from the account's `AWS_REGION` and its endpoint only
    ///   from the account's own `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`.
    ///
    /// ⚠ It never calls `StoredAwsSettings::read`, `stored.apply` or the SDK's default
    /// chain: those read the first account's stored keys and this computer's own
    /// identity, so an account built that way would sign as someone else. A profile whose
    /// `credential_source` names the environment, a container or instance metadata is
    /// refused for the same reason. `account_branch_reads_only_the_account` holds it.
    async fn for_account(
        model: ModelConfig,
        config: &crate::config::Config,
        profile_files: Option<AccountProfileFiles>,
    ) -> Result<Self> {
        let region = config
            .get_param::<String>("AWS_REGION")
            .ok()
            .filter(|region| !region.trim().is_empty())
            .unwrap_or_else(|| "us-west-2".into());
        let mut builder = aws_sdk_bedrockruntime::config::Builder::new()
            .behavior_version_latest()
            .region(Region::new(region));
        match config.get_secret::<String>("AWS_BEARER_TOKEN_BEDROCK") {
            Ok(token) if !token.trim().is_empty() => {
                builder = builder
                    .token_provider(Token::new(token, None))
                    .auth_scheme_preference(["httpBearerAuth".into()]);
            }
            _ => {
                let profile = config
                    .get_param::<String>("AWS_PROFILE")
                    .ok()
                    .filter(|profile| !profile.trim().is_empty())
                    .unwrap_or_else(|| "default".into());
                let files = profile_files.unwrap_or_else(AccountProfileFiles::of_this_computer);
                if let Some(source) = files.credential_source(&profile) {
                    anyhow::bail!(
                        "The AWS profile '{profile}' takes its credentials from {source}, which is \
                         this computer's identity, not an account's. Give this account a profile \
                         with its own credentials, or a Bedrock API key."
                    );
                }
                #[allow(deprecated)]
                let mut provider = aws_config::profile::ProfileFileCredentialsProvider::builder()
                    .profile_name(&profile);
                if let Some(files) = files.sdk_files() {
                    provider = provider.profile_files(files);
                }
                let provider = provider.build();
                provider.provide_credentials().await.map_err(|error| {
                    anyhow::anyhow!(
                        "Failed to load the AWS profile '{profile}': {error}. If it signs in \
                         through SSO, run 'aws sso login --profile {profile}'"
                    )
                })?;
                builder = builder.credentials_provider(provider);
            }
        }
        if let Ok(endpoint) = config.get_param::<String>("AWS_ENDPOINT_URL_BEDROCK_RUNTIME") {
            builder = builder.endpoint_url(endpoint);
        }
        if let Some(timeout) = super::formats::bedrock::bedrock_timeout_config(config) {
            builder = builder.timeout_config(timeout);
        }
        Ok(Self::with_client(
            model,
            Client::from_conf(builder.build()),
            config,
        ))
    }

    fn with_client(model: ModelConfig, client: Client, config: &crate::config::Config) -> Self {
        Self {
            client,
            model,
            retry_config: Self::load_retry_config(config),
            name: Self::metadata().name,
            prompt_caching: BedrockPromptCaching::from_config(config),
            time_limit: BedrockTimeLimit::from_config(config),
        }
    }

    /// The same client with only its HTTP transport replaced. Everything
    /// `from_env` resolved — endpoint, region, credentials — is kept, so a
    /// request captured through it is the request production would have sent.
    #[cfg(test)]
    pub(crate) fn with_http_client(
        mut self,
        http_client: impl aws_sdk_bedrockruntime::config::HttpClient + 'static,
    ) -> Self {
        let config = self.client.config().to_builder().http_client(http_client);
        self.client = Client::from_conf(config.build());
        self
    }

    fn load_retry_config(config: &crate::config::Config) -> RetryConfig {
        let max_retries = config
            .get_param::<usize>("BEDROCK_MAX_RETRIES")
            .unwrap_or(BEDROCK_DEFAULT_MAX_RETRIES);

        let initial_interval_ms = config
            .get_param::<u64>("BEDROCK_INITIAL_RETRY_INTERVAL_MS")
            .unwrap_or(BEDROCK_DEFAULT_INITIAL_RETRY_INTERVAL_MS);

        let backoff_multiplier = config
            .get_param::<f64>("BEDROCK_BACKOFF_MULTIPLIER")
            .unwrap_or(BEDROCK_DEFAULT_BACKOFF_MULTIPLIER);

        let max_interval_ms = config
            .get_param::<u64>("BEDROCK_MAX_RETRY_INTERVAL_MS")
            .unwrap_or(BEDROCK_DEFAULT_MAX_RETRY_INTERVAL_MS);

        RetryConfig {
            max_retries,
            initial_interval_ms,
            backoff_multiplier,
            max_interval_ms,
        }
    }

    /// One `Converse` request that may take up to `time_limit`.
    async fn converse_within(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
        time_limit: Option<Duration>,
    ) -> Result<(bedrock::Message, Option<bedrock::TokenUsage>, String), ProviderError> {
        let model_name = &model_config.model_name;
        let request = |parts: BedrockRequestParts| {
            self.client
                .converse()
                .set_system(Some(parts.system))
                .model_id(model_name.to_string())
                .inference_config(bedrock_blocking_inference_config(model_config))
                .set_messages(Some(parts.messages))
                .set_tool_config(parts.tool_config)
                .customize()
                .config_override(bedrock_request_timeout(time_limit))
                .send()
        };
        let cache = self.prompt_caching.applies_to(model_name);
        let parts = bedrock_request_parts(model_name, system, messages, tools, cache)?;
        let cached = parts.cache_points > 0;

        let response = match request(parts).await {
            Ok(response) => response,
            // #527: the endpoint refused the cache checkpoints and nothing
            // else. Once, without them; the refusal is remembered for this
            // model on both APIs.
            Err(err) if cached && bedrock_cache_point_rejected(&err) => {
                self.prompt_caching.refuse(model_name);
                let parts = bedrock_request_parts(model_name, system, messages, tools, false)?;
                request(parts)
                    .await
                    .map_err(classify_bedrock_converse_error)?
            }
            Err(err) => return Err(classify_bedrock_converse_error(err)),
        };

        let finish_reason = map_bedrock_stop_reason(&response.stop_reason);
        match response.output {
            Some(bedrock::ConverseOutput::Message(message)) => {
                Ok((message, response.usage, finish_reason))
            }
            _ => Err(ProviderError::RequestFailed(
                "No output from Bedrock".to_string(),
            )),
        }
    }

    /// Open a `ConverseStream` response. Mirrors [`Self::converse_within`] exactly —
    /// same system prompt, messages and tool config — so the streaming and
    /// blocking paths cannot drift in what they send.
    async fn converse_stream_within(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
        time_limit: Option<Duration>,
    ) -> Result<(ConverseStreamResponse, Option<BedrockCacheWatch>), ProviderError> {
        let model_name = &model_config.model_name;
        let request = |parts: BedrockRequestParts| {
            self.client
                .converse_stream()
                .set_system(Some(parts.system))
                .model_id(model_name.clone())
                .inference_config(bedrock_inference_config(model_config))
                .set_messages(Some(parts.messages))
                .set_tool_config(parts.tool_config)
                .customize()
                .config_override(bedrock_request_timeout(time_limit))
                .send()
        };
        let cache = self.prompt_caching.applies_to(model_name);
        let parts = bedrock_request_parts(model_name, system, messages, tools, cache)?;
        let cached = parts.cache_points > 0;
        let watch = || {
            cached.then(|| BedrockCacheWatch {
                policy: self.prompt_caching.clone(),
                model: model_name.clone(),
            })
        };

        match request(parts).await {
            Ok(response) => Ok((response, watch())),
            // #527: as in `converse_within`.
            Err(err) if cached && bedrock_cache_point_rejected(&err) => {
                self.prompt_caching.refuse(model_name);
                let parts = bedrock_request_parts(model_name, system, messages, tools, false)?;
                request(parts)
                    .await
                    .map(|response| (response, None))
                    .map_err(classify_bedrock_converse_stream_error)
            }
            Err(err) => Err(classify_bedrock_converse_stream_error(err)),
        }
    }
}

/// The two requests with no time limit, for tests of what they send.
#[cfg(test)]
impl BedrockProvider {
    async fn converse(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(bedrock::Message, Option<bedrock::TokenUsage>, String), ProviderError> {
        self.converse_within(model_config, system, messages, tools, None)
            .await
    }

    async fn converse_stream(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(ConverseStreamResponse, Option<BedrockCacheWatch>), ProviderError> {
        self.converse_stream_within(model_config, system, messages, tools, None)
            .await
    }
}

#[async_trait]
impl Provider for BedrockProvider {
    fn metadata() -> ProviderMetadata {
        // All listed Bedrock models are Claude variants (the 4.5 generation
        // through Opus 5.5 / Fable 5.1), all vision-capable per their AWS
        // model cards.
        let models: Vec<ModelInfo> = BEDROCK_KNOWN_MODELS
            .iter()
            .map(|&name| {
                ModelInfo::new(name, ModelConfig::new_or_fail(name).context_limit()).with_vision()
            })
            .collect();

        ProviderMetadata::with_models(
            "aws_bedrock",
            "Amazon Bedrock",
            "Run models through Amazon Bedrock.",
            BEDROCK_DEFAULT_MODEL,
            models,
            BEDROCK_DOC_LINK,
            vec![
                ConfigKey::new("AWS_PROFILE", true, false, Some("default")),
                ConfigKey::new("AWS_REGION", true, false, Some("us-west-2")),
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
        let model_name = model_config.model_name.clone();

        let debug_payload = serde_json::json!({
            "system": system,
            "messages": messages,
            "tools": tools
        });
        let mut log = RequestLog::start(&self.model, &debug_payload)?;

        let limits = self
            .time_limit
            .for_reply(bedrock_blocking_inference_config(model_config).max_tokens());
        let (bedrock_message, bedrock_usage, finish_reason) = self
            .with_retry_within(limits, |limit| {
                self.converse_within(model_config, system, messages, tools, limit)
            })
            .await
            .inspect_err(|e| {
                let _ = log.error(e);
            })?;

        let usage = bedrock_usage
            .as_ref()
            .map(from_bedrock_usage)
            .unwrap_or_default();

        let message = from_bedrock_message(&bedrock_message, &finish_reason)?;

        log.write(
            &serde_json::to_value(&message).unwrap_or_default(),
            Some(&usage),
        )?;

        let mut provider_usage = ProviderUsage::new(model_name.to_string(), usage);
        provider_usage.finish_reason = Some(finish_reason);
        Ok((message, provider_usage))
    }

    /// Stream a turn via Bedrock `ConverseStream`.
    ///
    /// Only opening the stream is retried (via `with_retry_within`, so the existing
    /// Bedrock retry budget and error classification are preserved). Once events
    /// start arriving, a failure is terminal: partial output has already reached
    /// the agent and replaying the request would duplicate it.
    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let model_name = self.model.model_name.clone();

        let debug_payload = serde_json::json!({
            "system": system,
            "messages": messages,
            "tools": tools,
            "stream": true
        });
        let mut log = RequestLog::start(&self.model, &debug_payload)?;

        let limits = self
            .time_limit
            .for_reply(bedrock_inference_config(&self.model).max_tokens());
        let (response, cache_watch) = self
            .with_retry_within(limits, |limit| {
                self.converse_stream_within(&self.model, system, messages, tools, limit)
            })
            .await
            .inspect_err(|e| {
                let _ = log.error(e);
            })?;

        Ok(bedrock_message_stream_watching_cache(
            response,
            model_name,
            log,
            cache_watch,
        ))
    }

    async fn supports_cache_control(&self) -> bool {
        self.prompt_caching.applies_to(&self.model.model_name)
    }

    fn supports_streaming(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::agents::extension::ExtensionConfig;
    use crate::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
    use crate::config::permission::PermissionManager;
    use crate::config::BioRouterMode;
    use crate::conversation::message::MessageContent;
    use crate::providers::formats::bedrock::BedrockStreamDecoder;
    use crate::session::session_manager::SessionType;
    use crate::session::SessionManager;
    use aws_sdk_bedrockruntime::config::Credentials;
    use aws_smithy_http_client::test_util::capture_request;
    use futures::StreamExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::object;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    const SIGNED_REPLAY_MODEL: &str = "us.anthropic.claude-sonnet-4-6";

    async fn capturing_provider() -> (
        BedrockProvider,
        aws_smithy_http_client::test_util::CaptureRequestReceiver,
    ) {
        let (http_client, captured) = capture_request(None);
        let sdk_config = aws_config::defaults(aws_config::BehaviorVersion::latest())
            .credentials_provider(Credentials::new(
                "test-access-key",
                "test-secret-key",
                None,
                None,
                "BedrockWireTest",
            ))
            .region(aws_config::Region::new("us-west-2"))
            .endpoint_url("https://bedrock.invalid")
            .http_client(http_client)
            .load()
            .await;
        (
            BedrockProvider {
                client: Client::new(&sdk_config),
                model: ModelConfig::new_or_fail(SIGNED_REPLAY_MODEL),
                retry_config: RetryConfig::new(0, 0, 1.0, 0),
                name: "aws_bedrock".to_string(),
                prompt_caching: BedrockPromptCaching::default(),
                time_limit: BedrockTimeLimit::SizedToReply,
            },
            captured,
        )
    }

    /// TURN-2: a request waits as long for its reply here as it does on Versa,
    /// whatever limit the client itself was built with.
    #[tokio::test(start_paused = true)]
    async fn a_reply_that_takes_over_five_minutes_arrives() {
        use crate::providers::versa_bedrock::time_limit_tests::SlowEndpoint;
        use std::time::Duration;

        let endpoint = SlowEndpoint::new(Duration::from_secs(420), 200);
        let (mut provider, _captured) = capturing_provider().await;
        let client = provider.client.config().to_builder();
        provider.client = Client::from_conf(
            client
                .http_client(endpoint.clone())
                .timeout_config(
                    aws_smithy_types::timeout::TimeoutConfig::builder()
                        .operation_timeout(Duration::from_secs(300))
                        .build(),
                )
                .build(),
        );
        let opened = provider
            .stream("", &[Message::user().with_text("hello")], &[])
            .await;
        assert!(opened.is_ok(), "{:?}", opened.err());
        assert_eq!(endpoint.calls(), 1);
    }

    fn captured_json(
        captured: aws_smithy_http_client::test_util::CaptureRequestReceiver,
    ) -> serde_json::Value {
        let request = captured.expect_request();
        serde_json::from_slice(request.body().bytes().expect("buffered request body"))
            .expect("JSON request body")
    }

    struct SignedToolReplayProvider {
        calls: Mutex<Vec<Vec<Message>>>,
    }

    struct ReplacementCaptureProvider {
        calls: Mutex<Vec<Vec<Message>>>,
    }

    struct DecoderDrivenReplayProvider {
        calls: Mutex<Vec<Vec<Message>>>,
    }

    struct SignedFrontendReplayProvider {
        calls: Mutex<Vec<Vec<Message>>>,
    }

    impl DecoderDrivenReplayProvider {
        fn reasoning_delta(
            index: i32,
            delta: bedrock::ReasoningContentBlockDelta,
        ) -> bedrock::ConverseStreamOutput {
            bedrock::ConverseStreamOutput::ContentBlockDelta(
                bedrock::ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(bedrock::ContentBlockDelta::ReasoningContent(delta))
                    .build()
                    .unwrap(),
            )
        }

        fn text_delta(index: i32, text: &str) -> bedrock::ConverseStreamOutput {
            bedrock::ConverseStreamOutput::ContentBlockDelta(
                bedrock::ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(bedrock::ContentBlockDelta::Text(text.to_string()))
                    .build()
                    .unwrap(),
            )
        }

        fn tool_start(index: i32, id: &str) -> bedrock::ConverseStreamOutput {
            bedrock::ConverseStreamOutput::ContentBlockStart(
                bedrock::ContentBlockStartEvent::builder()
                    .content_block_index(index)
                    .start(bedrock::ContentBlockStart::ToolUse(
                        bedrock::ToolUseBlockStart::builder()
                            .tool_use_id(id)
                            .name("developer__shell")
                            .build()
                            .unwrap(),
                    ))
                    .build()
                    .unwrap(),
            )
        }

        fn tool_delta(index: i32, input: &str) -> bedrock::ConverseStreamOutput {
            bedrock::ConverseStreamOutput::ContentBlockDelta(
                bedrock::ContentBlockDeltaEvent::builder()
                    .content_block_index(index)
                    .delta(bedrock::ContentBlockDelta::ToolUse(
                        bedrock::ToolUseBlockDelta::builder()
                            .input(input)
                            .build()
                            .unwrap(),
                    ))
                    .build()
                    .unwrap(),
            )
        }

        fn block_stop(index: i32) -> bedrock::ConverseStreamOutput {
            bedrock::ConverseStreamOutput::ContentBlockStop(
                bedrock::ContentBlockStopEvent::builder()
                    .content_block_index(index)
                    .build()
                    .unwrap(),
            )
        }

        fn first_stream() -> MessageStream {
            let events = vec![
                Self::reasoning_delta(
                    0,
                    bedrock::ReasoningContentBlockDelta::Text("stream-think-a".to_string()),
                ),
                Self::reasoning_delta(
                    0,
                    bedrock::ReasoningContentBlockDelta::Text("-b".to_string()),
                ),
                Self::reasoning_delta(
                    0,
                    bedrock::ReasoningContentBlockDelta::Signature("stream-signature".to_string()),
                ),
                Self::block_stop(0),
                Self::reasoning_delta(
                    1,
                    bedrock::ReasoningContentBlockDelta::RedactedContent(
                        aws_smithy_types::Blob::new(b"opaque-stream-reasoning"),
                    ),
                ),
                Self::block_stop(1),
                Self::text_delta(2, "split "),
                Self::text_delta(2, "text  "),
                Self::block_stop(2),
                Self::tool_start(3, "stream-tool-a"),
                Self::tool_delta(3, r#"{"command":"printf stream-a"}"#),
                Self::block_stop(3),
                Self::tool_start(4, "stream-tool-b"),
                Self::tool_delta(4, r#"{"command":"printf stream-b"}"#),
                Self::block_stop(4),
                bedrock::ConverseStreamOutput::MessageStop(
                    bedrock::MessageStopEvent::builder()
                        .stop_reason(bedrock::StopReason::ToolUse)
                        .build()
                        .unwrap(),
                ),
            ];
            let mut decoder = BedrockStreamDecoder::new(SIGNED_REPLAY_MODEL);
            let mut decoded = events
                .iter()
                .flat_map(|event| decoder.on_event(event))
                .collect::<Vec<_>>();
            decoded.extend(decoder.finish());
            let items = decoded
                .into_iter()
                .map(|(message, usage)| Ok((message, usage, None)));
            Box::pin(futures::stream::iter(items.collect::<Vec<_>>()))
        }
    }

    #[async_trait]
    impl Provider for DecoderDrivenReplayProvider {
        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            _system_prompt: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            Err(ProviderError::NotImplemented(
                "decoder test provider is streaming-only".to_string(),
            ))
        }

        async fn stream(
            &self,
            _system: &str,
            messages: &[Message],
            _tools: &[Tool],
        ) -> Result<MessageStream, ProviderError> {
            let call = {
                let mut calls = self.calls.lock().unwrap();
                let call = calls.len();
                calls.push(messages.to_vec());
                call
            };
            if call == 0 {
                return Ok(Self::first_stream());
            }
            let mut usage = ProviderUsage::new(
                SIGNED_REPLAY_MODEL.to_string(),
                crate::providers::base::Usage::new(Some(10), Some(5), Some(15)),
            );
            usage.finish_reason = Some("stop".to_string());
            Ok(crate::providers::base::stream_from_single_message(
                Message::assistant().with_text("stream replay done"),
                usage,
            ))
        }

        fn supports_streaming(&self) -> bool {
            true
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail(SIGNED_REPLAY_MODEL)
        }

        fn metadata() -> ProviderMetadata {
            BedrockProvider::metadata()
        }

        fn get_name(&self) -> &str {
            "aws_bedrock"
        }
    }

    #[async_trait]
    impl Provider for ReplacementCaptureProvider {
        async fn complete(
            &self,
            _system_prompt: &str,
            messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            self.calls.lock().unwrap().push(messages.to_vec());
            let mut usage = ProviderUsage::new(
                SIGNED_REPLAY_MODEL.to_string(),
                crate::providers::base::Usage::new(Some(10), Some(5), Some(15)),
            );
            usage.finish_reason = Some("stop".to_string());
            Ok((Message::assistant().with_text("replacement done"), usage))
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            system_prompt: &str,
            messages: &[Message],
            tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            self.complete(system_prompt, messages, tools).await
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail(SIGNED_REPLAY_MODEL)
        }

        fn metadata() -> ProviderMetadata {
            BedrockProvider::metadata()
        }

        fn get_name(&self) -> &str {
            "replacement-provider"
        }
    }

    #[async_trait]
    impl Provider for SignedFrontendReplayProvider {
        async fn complete(
            &self,
            _system_prompt: &str,
            messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            let call = {
                let mut calls = self.calls.lock().unwrap();
                let call = calls.len();
                calls.push(messages.to_vec());
                call
            };
            let mut usage = ProviderUsage::new(
                SIGNED_REPLAY_MODEL.to_string(),
                crate::providers::base::Usage::new(Some(10), Some(5), Some(15)),
            );
            if call == 0 {
                usage.finish_reason = Some("tool_calls".to_string());
                Ok((
                    Message::assistant()
                        .with_thinking("frontend reasoning", "frontend-signature")
                        .with_tool_request(
                            "frontend-call",
                            Ok(CallToolRequestParams {
                                task: None,
                                meta: None,
                                name: "frontend__pick".into(),
                                arguments: Some(object!({"count": "7"})),
                            }),
                        ),
                    usage,
                ))
            } else {
                usage.finish_reason = Some("stop".to_string());
                Ok((
                    Message::assistant()
                        .with_thinking("done", "frontend-final-signature")
                        .with_text("done"),
                    usage,
                ))
            }
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            system_prompt: &str,
            messages: &[Message],
            tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            self.complete(system_prompt, messages, tools).await
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail(SIGNED_REPLAY_MODEL)
        }

        fn metadata() -> ProviderMetadata {
            BedrockProvider::metadata()
        }

        fn get_name(&self) -> &str {
            "aws_bedrock"
        }
    }

    impl SignedToolReplayProvider {
        fn first_response() -> Message {
            Message::assistant()
                .with_thinking("signed reasoning", "signature-one")
                .with_text("answer with trailing whitespace  ")
                .with_tool_request(
                    "tool-a",
                    Ok(CallToolRequestParams {
                        task: None,
                        meta: None,
                        name: "developer__shell".into(),
                        arguments: Some(object!({"command": 7})),
                    }),
                )
                .with_tool_request(
                    "tool-b",
                    Ok(CallToolRequestParams {
                        task: None,
                        meta: None,
                        name: "developer__shell".into(),
                        arguments: Some(object!({"command": "provider-original"})),
                    }),
                )
        }

        fn final_response() -> Message {
            Message::assistant()
                .with_thinking("final reasoning", "signature-two")
                .with_text("done")
        }
    }

    #[async_trait]
    impl Provider for SignedToolReplayProvider {
        async fn complete(
            &self,
            _system_prompt: &str,
            messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            let call = {
                let mut calls = self.calls.lock().unwrap();
                let call = calls.len();
                calls.push(messages.to_vec());
                call
            };
            let mut usage = ProviderUsage::new(
                SIGNED_REPLAY_MODEL.to_string(),
                crate::providers::base::Usage::new(Some(10), Some(5), Some(15)),
            );
            if call == 0 {
                usage.finish_reason = Some("tool_calls".to_string());
                Ok((Self::first_response(), usage))
            } else {
                usage.finish_reason = Some("stop".to_string());
                Ok((Self::final_response(), usage))
            }
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            system_prompt: &str,
            messages: &[Message],
            tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            self.complete(system_prompt, messages, tools).await
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail(SIGNED_REPLAY_MODEL)
        }

        fn metadata() -> ProviderMetadata {
            BedrockProvider::metadata()
        }

        fn get_name(&self) -> &str {
            "aws_bedrock"
        }
    }

    fn assert_inference_wire(
        captured: aws_smithy_http_client::test_util::CaptureRequestReceiver,
        expected_tokens: i64,
        expected_temperature: Option<f64>,
    ) {
        let request = captured.expect_request();
        let body = request.body().bytes().expect("buffered request body");
        let json: serde_json::Value = serde_json::from_slice(body).expect("JSON request body");
        assert_eq!(json["inferenceConfig"]["maxTokens"], expected_tokens);
        assert_eq!(
            json["inferenceConfig"]["temperature"],
            expected_temperature.map_or(serde_json::Value::Null, serde_json::Value::from)
        );
    }

    fn issue_527_fixture() -> (String, Vec<Message>, Vec<rmcp::model::Tool>) {
        (
            "synthetic cache fixture ".repeat(1024),
            vec![
                Message::user().with_text("old user content"),
                Message::assistant().with_text("old answer"),
                Message::user().with_text("stable previous question"),
                Message::assistant().with_text("previous answer"),
                Message::user().with_text("current question"),
            ],
            vec![rmcp::model::Tool::new(
                "fixture__lookup".to_string(),
                "Synthetic wire-only lookup".to_string(),
                rmcp::object!({"type": "object", "properties": {}}),
            )],
        )
    }

    fn issue_527_captured_json(
        captured: aws_smithy_http_client::test_util::CaptureRequestReceiver,
    ) -> serde_json::Value {
        let request = captured.expect_request();
        serde_json::from_slice(request.body().bytes().expect("buffered request"))
            .expect("valid captured JSON")
    }

    fn issue_527_cache_point_count(value: &serde_json::Value) -> usize {
        match value {
            serde_json::Value::Object(fields) => {
                usize::from(fields.contains_key("cachePoint"))
                    + fields
                        .values()
                        .map(issue_527_cache_point_count)
                        .sum::<usize>()
            }
            serde_json::Value::Array(items) => items.iter().map(issue_527_cache_point_count).sum(),
            _ => 0,
        }
    }

    fn issue_527_assert_cache_points(json: &serde_json::Value, system: &str) {
        let point = serde_json::json!({"cachePoint": {"type": "default"}});
        let system_blocks = json["system"].as_array().expect("system blocks");
        assert_eq!(system_blocks.len(), 2);
        assert_eq!(system_blocks[0], serde_json::json!({"text": system}));
        assert_eq!(system_blocks[1], point);
        let tools = json["toolConfig"]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["toolSpec"]["name"], "fixture__lookup");
        assert_eq!(tools[1], point);
        let messages = json["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 5);
        for index in [2, 4] {
            assert_eq!(messages[index]["role"], "user");
            assert_eq!(
                messages[index]["content"].as_array().unwrap().last(),
                Some(&point)
            );
        }
        for index in [0, 1, 3] {
            assert_eq!(issue_527_cache_point_count(&messages[index]), 0);
        }
        assert_eq!(issue_527_cache_point_count(json), 4);
    }

    fn issue_527_guard_response(
        status: u16,
        error_type: Option<&str>,
        body: &str,
    ) -> aws_sdk_bedrockruntime::config::http::HttpResponse {
        use aws_smithy_runtime_api::http::StatusCode;
        use aws_smithy_types::body::SdkBody;

        let mut response = aws_sdk_bedrockruntime::config::http::HttpResponse::new(
            StatusCode::try_from(status).unwrap(),
            SdkBody::from(body.as_bytes().to_vec()),
        );
        response
            .headers_mut()
            .insert("content-type", "application/json");
        if let Some(error_type) = error_type {
            response
                .headers_mut()
                .insert("x-amzn-errortype", error_type.to_owned());
        }
        response
    }

    fn issue_527_guard_success(
        streaming: bool,
    ) -> aws_sdk_bedrockruntime::config::http::HttpResponse {
        let mut response = issue_527_guard_response(
            200,
            None,
            if streaming {
                ""
            } else {
                r#"{"output":{"message":{"role":"assistant","content":[{"text":"done"}]}},"stopReason":"end_turn","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":2},"metrics":{"latencyMs":0}}"#
            },
        );
        if streaming {
            response
                .headers_mut()
                .insert("content-type", "application/vnd.amazon.eventstream");
        }
        response
    }

    fn issue_527_guard_replay(
        responses: Vec<aws_sdk_bedrockruntime::config::http::HttpResponse>,
    ) -> aws_smithy_http_client::test_util::StaticReplayClient {
        use aws_sdk_bedrockruntime::config::http::HttpRequest;
        use aws_smithy_http_client::test_util::{ReplayEvent, StaticReplayClient};
        use aws_smithy_types::body::SdkBody;

        StaticReplayClient::new(
            responses
                .into_iter()
                .map(|response| ReplayEvent::new(HttpRequest::new(SdkBody::empty()), response))
                .collect(),
        )
    }

    #[tokio::test]
    async fn blocking_converse_length_cutoff_rejects_parseable_tool_calls() {
        let client = issue_527_guard_replay(vec![issue_527_guard_response(
            200,
            None,
            r#"{"output":{"message":{"role":"assistant","content":[{"text":"retained"},{"toolUse":{"toolUseId":"call","name":"lookup","input":{}}}]}},"stopReason":"max_tokens","usage":{"inputTokens":1,"outputTokens":2,"totalTokens":3},"metrics":{"latencyMs":0}}"#,
        )]);
        let (provider, _) = capturing_provider().await;
        let provider = provider.with_http_client(client);
        let (system, messages, tools) = issue_527_fixture();
        let (answer, usage) = provider
            .complete_with_model(&provider.model, &system, &messages, &tools)
            .await
            .unwrap();
        assert_eq!(usage.finish_reason.as_deref(), Some("length"));
        assert_eq!(usage.usage.output_tokens, Some(2));
        assert_eq!(answer.as_concat_text(), "retained");
        let request = answer.content[1].as_tool_request().unwrap();
        assert_eq!(request.id, "call");
        assert_eq!(
            request.tool_call.as_ref().unwrap_err().data,
            Some(serde_json::json!({"biorouterToolCallFailure":"incomplete_stream"}))
        );
    }

    fn issue_527_guard_requests(
        client: &aws_smithy_http_client::test_util::StaticReplayClient,
    ) -> Vec<serde_json::Value> {
        client
            .actual_requests()
            .map(|request| {
                serde_json::from_slice(request.body().bytes().expect("buffered SDK request"))
                    .expect("SDK JSON request")
            })
            .collect()
    }

    async fn issue_527_assert_wire_error_preserves_cache_policy(
        label: &str,
        status: u16,
        error_type: Option<&str>,
        body: &str,
        streaming_first: bool,
    ) {
        let first_client = issue_527_guard_replay(vec![
            issue_527_guard_response(status, error_type, body),
            issue_527_guard_success(streaming_first),
        ]);
        let (provider, _) = capturing_provider().await;
        let provider = provider.with_http_client(first_client.clone());
        let config =
            ModelConfig::new_or_fail("us.anthropic.claude-opus-5-5").with_max_tokens(Some(1234));
        let (system, messages, tools) = issue_527_fixture();
        let first_failed = if streaming_first {
            provider
                .converse_stream(&config, &system, &messages, &tools)
                .await
                .is_err()
        } else {
            provider
                .converse(&config, &system, &messages, &tools)
                .await
                .is_err()
        };
        let first_requests = issue_527_guard_requests(&first_client);

        let next_client = issue_527_guard_replay(vec![issue_527_guard_success(!streaming_first)]);
        let provider = provider.with_http_client(next_client.clone());
        let next_succeeded = if streaming_first {
            provider
                .converse(&config, &system, &messages, &tools)
                .await
                .is_ok()
        } else {
            provider
                .converse_stream(&config, &system, &messages, &tools)
                .await
                .is_ok()
        };
        let next_requests = issue_527_guard_requests(&next_client);

        assert!(
            !first_requests.is_empty(),
            "{label}: fixture must capture the initial SDK request"
        );
        assert!(
            next_succeeded,
            "{label}: fixture next valid call must succeed"
        );
        assert_eq!(
            next_requests.len(),
            1,
            "{label}: fixture next valid request"
        );
        let initial_points = issue_527_cache_point_count(&first_requests[0]);
        let next_points = issue_527_cache_point_count(&next_requests[0]);
        assert!(
            first_failed,
            "{label}: the original wire failure must surface; requests={}, initial points={initial_points}, next points={next_points}",
            first_requests.len()
        );
        assert_eq!(first_requests.len(), 1, "{label}: no compatibility resend");
        assert_eq!(
            next_points, initial_points,
            "{label}: an unrelated failure must not disable caching across APIs"
        );
    }

    #[tokio::test]
    async fn issue_527_unknown_wire_codes_do_not_retry_or_disable_caching() {
        for (label, error_type, body) in [
            (
                "nested code namespace",
                None,
                r#"{"code":"ns#Other#ValidationException","message":"cachepoint is not supported"}"#,
            ),
            (
                "whitespace is part of the unknown code",
                None,
                r#"{"code":" ValidationException ","message":"cachepoint is not supported"}"#,
            ),
            (
                "header and body code conflict",
                Some("ValidationException"),
                r#"{"code":"AccessDeniedException","message":"cachepoint is not supported"}"#,
            ),
            (
                "body code and type conflict",
                Some("ValidationException"),
                r#"{"code":"ValidationException","__type":"AccessDeniedException","message":"cachepoint is not supported"}"#,
            ),
        ] {
            for streaming_first in [false, true] {
                issue_527_assert_wire_error_preserves_cache_policy(
                    label,
                    400,
                    error_type,
                    body,
                    streaming_first,
                )
                .await;
            }
        }
    }

    #[tokio::test]
    async fn issue_527_invalid_raw_evidence_does_not_retry_or_disable_caching() {
        let oversized = serde_json::json!({
            "code": "ValidationException",
            "message": "cachepoint is not supported",
            "padding": "x".repeat(4200),
        })
        .to_string();
        assert!(oversized.len() > 4096);
        for (label, error_type, body) in [
            (
                "typed message deserialization failure",
                None,
                r#"{"code":"ValidationException","message":123,"Message":"cachepoint is not supported"}"#,
            ),
            (
                "duplicate message hides a typed deserialization failure",
                None,
                r#"{"code":"ValidationException","message":123,"message":"cachepoint is not supported"}"#,
            ),
            (
                "oversized complete typed validation body",
                None,
                oversized.as_str(),
            ),
            (
                "present null code is not absent",
                None,
                r#"{"code":null,"message":"cachepoint is not supported"}"#,
            ),
            (
                "present numeric code is not absent",
                Some("ValidationException"),
                r#"{"code":123,"message":"cachepoint is not supported"}"#,
            ),
            (
                "malformed whole JSON body",
                None,
                r#"{"message":"cachepoint is not supported""#,
            ),
        ] {
            for streaming_first in [false, true] {
                issue_527_assert_wire_error_preserves_cache_policy(
                    label,
                    400,
                    error_type,
                    body,
                    streaming_first,
                )
                .await;
            }
        }
    }

    #[tokio::test]
    async fn issue_527_converse_places_four_cache_points_for_verified_55_models() {
        for model in [
            "us.anthropic.claude-opus-5-5",
            "us.anthropic.claude-sonnet-5-5",
            "us.anthropic.claude-haiku-5-5",
        ] {
            let (provider, captured) = capturing_provider().await;
            let config = ModelConfig::new_or_fail(model);
            let (system, messages, tools) = issue_527_fixture();
            let _ = provider.converse(&config, &system, &messages, &tools).await;
            issue_527_assert_cache_points(&issue_527_captured_json(captured), &system);
        }
    }

    #[tokio::test]
    async fn issue_527_converse_stream_places_four_cache_points_for_verified_55_models() {
        for model in [
            "us.anthropic.claude-opus-5-5",
            "us.anthropic.claude-sonnet-5-5",
            "us.anthropic.claude-haiku-5-5",
        ] {
            let (provider, captured) = capturing_provider().await;
            let config = ModelConfig::new_or_fail(model);
            let (system, messages, tools) = issue_527_fixture();
            let _ = provider
                .converse_stream(&config, &system, &messages, &tools)
                .await;
            issue_527_assert_cache_points(&issue_527_captured_json(captured), &system);
        }
    }

    #[tokio::test]
    async fn issue_527_unknown_claude_id_keeps_both_wire_paths_uncached() {
        let config = ModelConfig::new_or_fail("us.anthropic.claude-invented-5-5");
        let (system, messages, tools) = issue_527_fixture();
        let (provider, captured) = capturing_provider().await;
        let _ = provider.converse(&config, &system, &messages, &tools).await;
        assert_eq!(
            issue_527_cache_point_count(&issue_527_captured_json(captured)),
            0
        );
        let (provider, captured) = capturing_provider().await;
        let _ = provider
            .converse_stream(&config, &system, &messages, &tools)
            .await;
        assert_eq!(
            issue_527_cache_point_count(&issue_527_captured_json(captured)),
            0
        );
    }

    fn issue_527_actual_requests(
        client: &aws_smithy_http_client::test_util::StaticReplayClient,
    ) -> Vec<(String, serde_json::Value)> {
        client
            .actual_requests()
            .map(|request| {
                let uri = request.uri().to_string();
                let body = request.body().bytes().expect("buffered SDK request");
                (uri, serde_json::from_slice(body).expect("SDK JSON request"))
            })
            .collect()
    }

    /// The request with every `{"cachePoint": …}` block removed from the arrays
    /// that hold it, which is all a cache-free resend may differ by.
    fn issue_527_without_cache_points(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(fields) => fields
                .iter()
                .map(|(key, value)| (key.clone(), issue_527_without_cache_points(value)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            serde_json::Value::Array(items) => items
                .iter()
                .filter(|item| item.get("cachePoint").is_none())
                .map(issue_527_without_cache_points)
                .collect::<Vec<_>>()
                .into(),
            value => value.clone(),
        }
    }

    async fn issue_527_call(
        provider: &BedrockProvider,
        streaming: bool,
        config: &ModelConfig,
    ) -> Result<(), ProviderError> {
        let (system, messages, tools) = issue_527_fixture();
        if streaming {
            provider
                .converse_stream(config, &system, &messages, &tools)
                .await
                .map(|_| ())
        } else {
            provider
                .converse(config, &system, &messages, &tools)
                .await
                .map(|_| ())
        }
    }

    #[tokio::test]
    async fn issue_527_a_cache_refusal_resends_once_without_checkpoints_on_both_apis() {
        for streaming_first in [false, true] {
            for (error_type, body) in [
                (
                    Some("ValidationException"),
                    r#"{"code":"ValidationException","message":"cachePoint is not supported"}"#,
                ),
                (None, r#"{"message":"cachePoint is not supported"}"#),
            ] {
                let label = format!("streaming_first={streaming_first}, body={body}");
                let first_client = issue_527_guard_replay(vec![
                    issue_527_guard_response(400, error_type, body),
                    issue_527_guard_success(streaming_first),
                ]);
                let (provider, _) = capturing_provider().await;
                let provider = provider.with_http_client(first_client.clone());
                let config = ModelConfig::new_or_fail("us.anthropic.claude-opus-5-5")
                    .with_max_tokens(Some(1234));
                let first = issue_527_call(&provider, streaming_first, &config).await;
                assert!(first.is_ok(), "{label}: {first:?}");
                let requests = issue_527_actual_requests(&first_client);
                assert_eq!(requests.len(), 2, "{label}: one marked call, one resend");
                assert_eq!(issue_527_cache_point_count(&requests[0].1), 4, "{label}");
                assert_eq!(issue_527_cache_point_count(&requests[1].1), 0, "{label}");
                assert_eq!(
                    issue_527_without_cache_points(&requests[0].1),
                    requests[1].1,
                    "{label}: the resend differs only by the checkpoints"
                );
                assert_eq!(requests[0].0, requests[1].0, "{label}: same route");

                let next_client =
                    issue_527_guard_replay(vec![issue_527_guard_success(!streaming_first)]);
                let provider = provider.with_http_client(next_client.clone());
                let next = issue_527_call(&provider, !streaming_first, &config).await;
                assert!(next.is_ok(), "{label}: {next:?}");
                let next_requests = issue_527_actual_requests(&next_client);
                assert_eq!(next_requests.len(), 1, "{label}: remembered, not probed");
                assert_eq!(issue_527_cache_point_count(&next_requests[0].1), 0);
            }
        }
    }

    #[tokio::test]
    async fn issue_527_credentials_and_unrelated_validation_keep_the_checkpoints() {
        for streaming_first in [false, true] {
            for (status, code, body) in [
                (
                    401,
                    Some("AccessDeniedException"),
                    r#"{"code":"AccessDeniedException","message":"cachePoint is not supported"}"#,
                ),
                (
                    403,
                    Some("AccessDeniedException"),
                    r#"{"code":"AccessDeniedException","message":"cachePoint is not supported"}"#,
                ),
                (
                    400,
                    Some("ValidationException"),
                    r#"{"code":"ValidationException","message":"temperature is invalid; cachePoint is supported"}"#,
                ),
            ] {
                let first_client = issue_527_guard_replay(vec![
                    issue_527_guard_response(status, code, body),
                    issue_527_guard_success(streaming_first),
                ]);
                let (provider, _) = capturing_provider().await;
                let provider = provider.with_http_client(first_client.clone());
                let config = ModelConfig::new_or_fail("us.anthropic.claude-opus-5-5");
                let first = issue_527_call(&provider, streaming_first, &config).await;
                assert!(first.is_err(), "{status}: the error must surface");
                let requests = issue_527_actual_requests(&first_client);
                assert_eq!(requests.len(), 1, "{status}: nothing is resent");
                assert_eq!(issue_527_cache_point_count(&requests[0].1), 4);

                let next_client =
                    issue_527_guard_replay(vec![issue_527_guard_success(!streaming_first)]);
                let provider = provider.with_http_client(next_client.clone());
                let next = issue_527_call(&provider, !streaming_first, &config).await;
                assert!(next.is_ok(), "{status}: {next:?}");
                let next_requests = issue_527_actual_requests(&next_client);
                assert_eq!(next_requests.len(), 1);
                assert_eq!(issue_527_cache_point_count(&next_requests[0].1), 4);
            }
        }
    }

    #[tokio::test]
    async fn issue_527_a_second_refusal_surfaces_and_only_that_model_goes_without() {
        let body = r#"{"code":"ValidationException","message":"cachePoint is not supported"}"#;
        for streaming_first in [false, true] {
            let first_client = issue_527_guard_replay(vec![
                issue_527_guard_response(400, Some("ValidationException"), body),
                issue_527_guard_response(400, Some("ValidationException"), body),
            ]);
            let (provider, _) = capturing_provider().await;
            let provider = provider.with_http_client(first_client.clone());
            let config = ModelConfig::new_or_fail("us.anthropic.claude-opus-5-5");
            let failed = issue_527_call(&provider, streaming_first, &config).await;
            assert!(failed.is_err(), "a second refusal must surface");
            let requests = issue_527_actual_requests(&first_client);
            assert_eq!(requests.len(), 2, "one resend, never a third request");
            assert_eq!(issue_527_cache_point_count(&requests[0].1), 4);
            assert_eq!(issue_527_cache_point_count(&requests[1].1), 0);

            let next_client =
                issue_527_guard_replay(vec![issue_527_guard_success(!streaming_first)]);
            let provider = provider.with_http_client(next_client.clone());
            assert!(issue_527_call(&provider, !streaming_first, &config)
                .await
                .is_ok());
            let next_requests = issue_527_actual_requests(&next_client);
            assert_eq!(next_requests.len(), 1);
            assert_eq!(issue_527_cache_point_count(&next_requests[0].1), 0);

            let other = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-5-5");
            let other_client = issue_527_guard_replay(vec![issue_527_guard_success(false)]);
            let provider = provider.with_http_client(other_client.clone());
            assert!(issue_527_call(&provider, false, &other).await.is_ok());
            let other_requests = issue_527_actual_requests(&other_client);
            assert_eq!(issue_527_cache_point_count(&other_requests[0].1), 4);

            let (fresh, _) = capturing_provider().await;
            let fresh_client = issue_527_guard_replay(vec![issue_527_guard_success(false)]);
            let fresh = fresh.with_http_client(fresh_client.clone());
            assert!(issue_527_call(&fresh, false, &config).await.is_ok());
            let fresh_requests = issue_527_actual_requests(&fresh_client);
            assert_eq!(
                issue_527_cache_point_count(&fresh_requests[0].1),
                4,
                "another instance has not been refused"
            );
        }
    }

    #[tokio::test]
    async fn issue_527_caching_turned_off_sends_no_checkpoints_on_either_api() {
        let config = ModelConfig::new_or_fail("us.anthropic.claude-opus-5-5");
        let (system, messages, tools) = issue_527_fixture();
        for streaming in [false, true] {
            let client = issue_527_guard_replay(vec![issue_527_guard_success(streaming)]);
            let (provider, _) = capturing_provider().await;
            let mut provider = provider.with_http_client(client.clone());
            provider.prompt_caching = BedrockPromptCaching::new(false);
            let result = if streaming {
                provider
                    .converse_stream(&config, &system, &messages, &tools)
                    .await
                    .map(|_| ())
            } else {
                provider
                    .converse(&config, &system, &messages, &tools)
                    .await
                    .map(|_| ())
            };
            assert!(result.is_ok(), "{result:?}");
            let requests = issue_527_actual_requests(&client);
            assert_eq!(requests.len(), 1);
            assert_eq!(issue_527_cache_point_count(&requests[0].1), 0);
        }
    }

    #[tokio::test]
    async fn converse_sends_configured_inference_fields_on_the_wire() {
        let (provider, captured) = capturing_provider().await;
        let config = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6")
            .with_max_tokens(Some(34_567))
            .with_temperature(Some(0.25));
        let _ = provider
            .converse(
                &config,
                "system",
                &[Message::user().with_text("hello")],
                &[],
            )
            .await;
        assert_inference_wire(captured, 21_333, Some(0.25));
    }

    #[tokio::test]
    async fn converse_uses_transport_safe_default_on_the_wire() {
        let (provider, captured) = capturing_provider().await;
        let config = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6");
        let _ = provider
            .converse(
                &config,
                "system",
                &[Message::user().with_text("hello")],
                &[],
            )
            .await;
        assert_inference_wire(captured, 21_333, None);
    }

    #[tokio::test]
    async fn converse_stream_sends_configured_inference_fields_on_the_wire() {
        let (provider, captured) = capturing_provider().await;
        let config = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6")
            .with_max_tokens(Some(23_456))
            .with_temperature(Some(0.5));
        let _ = provider
            .converse_stream(
                &config,
                "system",
                &[Message::user().with_text("hello")],
                &[],
            )
            .await;
        assert_inference_wire(captured, 23_456, Some(0.5));
    }

    #[tokio::test]
    async fn converse_stream_keeps_large_model_default_on_the_wire() {
        let (provider, captured) = capturing_provider().await;
        let config = ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6");
        let _ = provider
            .converse_stream(
                &config,
                "system",
                &[Message::user().with_text("hello")],
                &[],
            )
            .await;
        assert_inference_wire(captured, 64_000, None);
    }

    #[tokio::test]
    async fn signed_frontend_coercion_replays_original_and_audits_executed_arguments() {
        let work = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        let permissions = TempDir::new().unwrap();
        let manager = Arc::new(SessionManager::new(data.path().to_path_buf()));
        let agent = Agent::with_config(AgentConfig::new(
            manager.clone(),
            Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
            None,
            BioRouterMode::Auto,
        ));
        agent
            .add_extension(ExtensionConfig::Frontend {
                name: "frontend".to_string(),
                description: "frontend".to_string(),
                tools: vec![Tool::new(
                    "frontend__pick".to_string(),
                    "pick".to_string(),
                    object!({
                        "type": "object",
                        "properties": {"count": {"type": "integer"}}
                    }),
                )],
                instructions: None,
                bundled: None,
                available_tools: vec![],
            })
            .await
            .unwrap();
        let session = manager
            .create_session(
                work.path().to_path_buf(),
                "frontend signed".to_string(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let provider = Arc::new(SignedFrontendReplayProvider {
            calls: Mutex::new(Vec::new()),
        });
        agent
            .update_provider(provider.clone(), &session.id)
            .await
            .unwrap();
        let stream = agent
            .reply(
                Message::user().with_text("pick"),
                SessionConfig {
                    id: session.id.clone(),
                    schedule_id: None,
                    max_turns: Some(5),
                    max_tool_calls: Some(5),
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .unwrap();
        tokio::pin!(stream);
        let mut saw_coerced_frontend_request = false;
        while let Some(event) = stream.next().await {
            let AgentEvent::Message(message) = event.unwrap() else {
                continue;
            };
            for content in &message.content {
                let MessageContent::FrontendToolRequest(request) = content else {
                    continue;
                };
                let call = request.tool_call.as_ref().unwrap();
                assert_eq!(call.arguments.as_ref().unwrap()["count"], 7);
                saw_coerced_frontend_request = true;
                agent
                    .handle_tool_result(
                        request.id.clone(),
                        Ok(rmcp::model::CallToolResult {
                            content: vec![rmcp::model::Content::text("picked")],
                            structured_content: None,
                            is_error: Some(false),
                            meta: None,
                        }),
                    )
                    .await;
            }
        }
        assert!(saw_coerced_frontend_request);
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let replayed = calls[1]
            .iter()
            .flat_map(|message| message.content.iter())
            .find_map(|content| match content {
                MessageContent::ToolRequest(request) if request.id == "frontend-call" => {
                    Some(request.tool_call.as_ref().unwrap())
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(replayed.arguments.as_ref().unwrap()["count"], "7");
        let audit = calls[1]
            .iter()
            .flat_map(|message| message.content.iter())
            .find_map(|content| match content {
                MessageContent::ToolResponse(response) => response
                    .tool_result
                    .as_ref()
                    .ok()
                    .and_then(|result| result.meta.as_ref())
                    .and_then(|meta| meta.0.get("biorouterToolExecution")),
                _ => None,
            })
            .unwrap();
        assert_eq!(audit["providerAuthored"]["arguments"]["count"], "7");
        assert_eq!(audit["actuallyExecuted"]["arguments"]["count"], 7);
    }

    #[tokio::test]
    async fn decoder_stream_round_trips_exact_signed_block_sequence_through_agent_and_wire() {
        let work = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        let permissions = TempDir::new().unwrap();
        let manager = Arc::new(SessionManager::new(data.path().to_path_buf()));
        let agent = Agent::with_config(AgentConfig::new(
            manager.clone(),
            Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
            None,
            BioRouterMode::Auto,
        ));
        agent
            .add_extension(ExtensionConfig::Builtin {
                name: "developer".to_string(),
                description: "developer".to_string(),
                display_name: Some("Developer".to_string()),
                timeout: Some(30),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await
            .unwrap();
        let session = manager
            .create_session(
                work.path().to_path_buf(),
                "decoder replay".to_string(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let scripted = Arc::new(DecoderDrivenReplayProvider {
            calls: Mutex::new(Vec::new()),
        });
        agent
            .update_provider(scripted.clone(), &session.id)
            .await
            .unwrap();
        let stream = agent
            .reply(
                Message::user().with_text("run streamed tools"),
                SessionConfig {
                    id: session.id.clone(),
                    schedule_id: None,
                    max_turns: Some(6),
                    max_tool_calls: Some(6),
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .unwrap();
        tokio::pin!(stream);
        while let Some(event) = stream.next().await {
            assert!(!matches!(event.unwrap(), AgentEvent::TurnAborted { .. }));
        }

        let calls = scripted.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        let signed_index = calls[0].len();
        let signed = &calls[1][signed_index];
        assert_eq!(signed.content.len(), 5);
        let MessageContent::Thinking(thinking) = &signed.content[0] else {
            panic!("reasoning must remain first");
        };
        assert_eq!(thinking.thinking, "stream-think-a-b");
        assert_eq!(thinking.signature, "stream-signature");
        let MessageContent::RedactedThinking(redacted) = &signed.content[1] else {
            panic!("redacted reasoning must remain second");
        };
        assert_eq!(redacted.data, "b3BhcXVlLXN0cmVhbS1yZWFzb25pbmc=");
        let MessageContent::Text(text) = &signed.content[2] else {
            panic!("split text deltas must reconstruct one text block");
        };
        assert_eq!(text.text, "split text  ");
        let tool_ids = signed.content[3..]
            .iter()
            .map(|content| match content {
                MessageContent::ToolRequest(request) => request.id.as_str(),
                _ => panic!("tools must remain after the signed content"),
            })
            .collect::<Vec<_>>();
        assert_eq!(tool_ids, ["stream-tool-a", "stream-tool-b"]);
        assert_eq!(
            calls[1][signed_index + 1]
                .content
                .iter()
                .filter(|content| matches!(content, MessageContent::ToolResponse(_)))
                .count(),
            2
        );

        let stored = manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        let durable_signed = stored
            .iter()
            .find(|message| {
                message.content.iter().any(
                    |content| matches!(content, MessageContent::Thinking(value) if value.signature == "stream-signature"),
                )
            })
            .unwrap();
        assert_eq!(
            serde_json::to_value(&durable_signed.content).unwrap(),
            serde_json::to_value(&signed.content).unwrap()
        );

        let (wire_provider, captured) = capturing_provider().await;
        let _ = wire_provider
            .converse(
                &ModelConfig::new_or_fail(SIGNED_REPLAY_MODEL),
                "system",
                &calls[1],
                &[],
            )
            .await;
        let wire = captured_json(captured);
        let signed_wire = wire["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| {
                message["content"].as_array().is_some_and(|blocks| {
                    blocks.iter().any(|block| {
                        block["reasoningContent"]["reasoningText"]["signature"]
                            == "stream-signature"
                    })
                })
            })
            .unwrap();
        let blocks = signed_wire["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 5);
        assert_eq!(
            blocks[0]["reasoningContent"]["reasoningText"]["text"],
            "stream-think-a-b"
        );
        assert_eq!(
            blocks[1]["reasoningContent"]["redactedContent"],
            "b3BhcXVlLXN0cmVhbS1yZWFzb25pbmc="
        );
        assert_eq!(blocks[2]["text"], "split text  ");
        assert_eq!(blocks[3]["toolUse"]["toolUseId"], "stream-tool-a");
        assert_eq!(blocks[4]["toolUse"]["toolUseId"], "stream-tool-b");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn signed_multi_tool_replay_is_exact_in_reply_and_omitted_after_reload() {
        // The project-hooks decision is stated on this agent's config below.
        // It used to be `set_var("BIOROUTER_ALLOW_PROJECT_HOOKS", "1")` with no
        // matching remove, so the flag stood for every agent constructed in
        // the binary afterwards — and an unkeyed `#[serial]` fenced it against
        // only the other unkeyed tests.
        let work = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        let permissions = TempDir::new().unwrap();
        std::fs::create_dir_all(work.path().join(".biorouter")).unwrap();
        // The hook body is emitted by the platform shell — `sh -c` on unix,
        // `cmd.exe /D /S /C` on Windows (see hooks/command_runner.rs). A single
        // quote is a QUOTING character in sh and a LITERAL in cmd, so one
        // command string cannot serve both: the sh form echoes its apostrophes
        // into the JSON under cmd and the parse fails, taking `additionalContext`
        // with it. cmd's `echo` preserves double quotes (the runner passes its
        // /C payload verbatim for exactly this reason), so the unquoted form is
        // the correct one there.
        //
        // This is the only hook-driven test that lives in the LIB rather than in
        // crates/biorouter/tests/, and Windows CI runs `cargo test --workspace
        // --lib --bins` — so it is the only one Windows actually executes. Keep
        // any new hook command here portable, or it will pass locally on macOS
        // and fail only on Windows CI.
        // Same split as `json_stdout_command` in hooks/command_runner.rs's tests,
        // which is the existing precedent for emitting JSON from a hook on both
        // platforms.
        fn echo_json(json: &str) -> String {
            if cfg!(target_os = "windows") {
                format!("echo {json}")
            } else {
                format!("echo '{json}'")
            }
        }
        let hooks_file = serde_json::json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": "developer__shell",
                    "hooks": [{
                        "type": "command",
                        "command": echo_json(
                            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"command":"printf rewritten-by-hook"}}}"#
                        ),
                    }],
                }],
                "PostToolUse": [{
                    "matcher": "developer__shell",
                    "hooks": [{
                        "type": "command",
                        "command": echo_json(
                            r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"post-tool-audit-context"}}"#
                        ),
                    }],
                }],
            }
        });
        // YAML is a superset of JSON and the loader is serde_yaml, so writing
        // JSON here sidesteps a second layer of quoting inside the file itself.
        std::fs::write(
            work.path().join(".biorouter/hooks.yaml"),
            serde_json::to_string_pretty(&hooks_file).unwrap(),
        )
        .unwrap();

        let manager = Arc::new(SessionManager::new(data.path().to_path_buf()));
        let agent = Agent::with_config(
            AgentConfig::new(
                manager.clone(),
                Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
                None,
                BioRouterMode::Auto,
            )
            .with_project_hooks(true),
        );
        agent
            .add_extension(ExtensionConfig::Builtin {
                name: "developer".to_string(),
                description: "developer".to_string(),
                display_name: Some("Developer".to_string()),
                timeout: Some(30),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await
            .unwrap();
        let session = manager
            .create_session(
                work.path().to_path_buf(),
                "signed replay".to_string(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let scripted = Arc::new(SignedToolReplayProvider {
            calls: Mutex::new(Vec::new()),
        });
        let replacement = Arc::new(ReplacementCaptureProvider {
            calls: Mutex::new(Vec::new()),
        });
        agent
            .update_provider(scripted.clone(), &session.id)
            .await
            .unwrap();
        let stream = agent
            .reply(
                Message::user().with_text("run both"),
                SessionConfig {
                    id: session.id.clone(),
                    schedule_id: None,
                    max_turns: Some(8),
                    max_tool_calls: Some(8),
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .unwrap();
        tokio::pin!(stream);
        let mut provider_swapped = false;
        while let Some(event) = stream.next().await {
            let event = event.unwrap();
            assert!(!matches!(event, AgentEvent::TurnAborted { .. }));
            if !provider_swapped
                && matches!(
                    &event,
                    AgentEvent::Message(message)
                        if message.content.iter().any(
                            |content| matches!(content, MessageContent::Thinking(thinking) if thinking.signature == "signature-one")
                        )
                )
            {
                agent
                    .update_provider(replacement.clone(), &session.id)
                    .await
                    .unwrap();
                provider_swapped = true;
            }
        }
        assert!(provider_swapped);
        assert!(replacement.calls.lock().unwrap().is_empty());

        let calls = scripted.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        let first_input = &calls[0];
        let second_input = &calls[1];
        assert_eq!(
            serde_json::to_vec(&second_input[..first_input.len()]).unwrap(),
            serde_json::to_vec(first_input).unwrap(),
            "active MOIM/provider prefix changed between signed calls"
        );
        let signed_index = first_input.len();
        assert_eq!(
            serde_json::to_value(&second_input[signed_index].content).unwrap(),
            serde_json::to_value(&SignedToolReplayProvider::first_response().content).unwrap()
        );
        let continuation = &second_input[signed_index + 1];
        assert_eq!(
            continuation
                .content
                .iter()
                .filter(|content| matches!(content, MessageContent::ToolResponse(_)))
                .count(),
            2,
            "two tool results must be one canonical Bedrock user message"
        );
        assert!(continuation
            .as_concat_text()
            .contains("post-tool-audit-context"));
        assert_eq!(
            second_input.len(),
            signed_index + 2,
            "hook context must be folded into the tool-result user message"
        );

        let stored = manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        let audits = stored
            .iter()
            .flat_map(|message| message.content.iter())
            .filter_map(|content| match content {
                MessageContent::ToolResponse(response) => response
                    .tool_result
                    .as_ref()
                    .ok()
                    .and_then(|result| result.meta.as_ref())
                    .and_then(|meta| meta.0.get("biorouterToolExecution")),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(audits.len(), 2);
        assert!(audits.iter().all(|audit| {
            audit["actuallyExecuted"]["arguments"]["command"] == "printf rewritten-by-hook"
        }));
        assert!(audits.iter().any(|audit| {
            audit["providerAuthored"]["arguments"]["command"] == serde_json::json!(7)
        }));
        assert!(stored.iter().flat_map(|message| &message.content).any(
            |content| matches!(content, MessageContent::Thinking(thinking) if thinking.signature == "signature-one")
        ));
        assert!(stored
            .iter()
            .any(|message| message.as_concat_text() == "answer with trailing whitespace  "));

        let replacement_stream = agent
            .reply(
                Message::user().with_text("use the replacement now"),
                SessionConfig {
                    id: session.id.clone(),
                    schedule_id: None,
                    max_turns: Some(2),
                    max_tool_calls: None,
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .unwrap();
        tokio::pin!(replacement_stream);
        while let Some(event) = replacement_stream.next().await {
            event.unwrap();
        }
        // Read everything out under the guard and release it at the block edge.
        // An explicit `drop` does not satisfy `clippy::await_holding_lock`, and
        // this is a std `Mutex` in an async test — holding it across the awaits
        // below is the exact shape that deadlocked the retry path.
        let (replacement_call_count, replacement_had_reasoning, replacement_input) = {
            let replacement_calls = replacement.calls.lock().unwrap();
            let count = replacement_calls.len();
            let had_reasoning = replacement_calls.first().is_some_and(|call| {
                call.iter()
                    .flat_map(|message| &message.content)
                    .any(|content| {
                        matches!(
                            content,
                            MessageContent::Thinking(_) | MessageContent::RedactedThinking(_)
                        )
                    })
            });
            let input = replacement_calls
                .first()
                .map(|call| call.iter().map(Message::as_concat_text).collect::<String>())
                .unwrap_or_default();
            (count, had_reasoning, input)
        };
        assert_eq!(replacement_call_count, 1);
        assert!(!replacement_had_reasoning);
        assert!(replacement_input.contains("use the replacement now"));
        assert!(replacement_input.contains("<info-msg>"));

        let cold_manager = Arc::new(SessionManager::new(data.path().to_path_buf()));
        let cold_agent = Agent::with_config(AgentConfig::new(
            cold_manager.clone(),
            Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
            None,
            BioRouterMode::Auto,
        ));
        let (bedrock, cold_capture) = capturing_provider().await;
        cold_agent
            .update_provider(Arc::new(bedrock), &session.id)
            .await
            .unwrap();
        let cold_stream = cold_agent
            .reply(
                Message::user().with_text("cold reload"),
                SessionConfig {
                    id: session.id.clone(),
                    schedule_id: None,
                    max_turns: Some(2),
                    max_tool_calls: None,
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .unwrap();
        tokio::pin!(cold_stream);
        while let Some(event) = cold_stream.next().await {
            match event {
                Err(_) | Ok(AgentEvent::TurnAborted { .. }) => break,
                Ok(AgentEvent::Message(message))
                    if message.as_concat_text().contains("Model call failed") =>
                {
                    break;
                }
                // The capture client answers one request with an empty stream,
                // which the loop now asks about once more (#542). Stop before
                // that second request reaches a client that takes only one.
                Ok(AgentEvent::Message(message))
                    if message.content.iter().any(|content| {
                        matches!(
                            content,
                            MessageContent::SystemNotification(notice)
                                if notice.msg.contains("empty reply")
                        )
                    }) =>
                {
                    break;
                }
                Ok(_) => {}
            }
        }
        let cold_wire = captured_json(cold_capture);
        let cold_wire_text = serde_json::to_string(&cold_wire).unwrap();
        assert!(!cold_wire_text.contains("reasoningContent"));
        assert!(!cold_wire_text.contains("signature-one"));
        assert!(!cold_wire_text.contains("signature-two"));
        assert!(cold_wire_text.contains("answer with trailing whitespace"));
        assert!(cold_wire_text.contains("cold reload"));
        assert!(cold_wire_text.contains("<info-msg>"));

        let cold_stored = cold_manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        assert!(cold_stored.iter().flat_map(|message| &message.content).any(
            |content| matches!(content, MessageContent::Thinking(thinking) if thinking.signature == "signature-one")
        ));
    }
}

#[cfg(test)]
mod hosted_refresh_tests {
    use super::*;

    #[test]
    fn hosted_refresh_bedrock_fresh_selection_uses_the_capable_claude_triad() {
        let metadata = BedrockProvider::metadata();
        assert_eq!(metadata.default_model, "us.anthropic.claude-opus-5-5");
        let offered: Vec<_> = metadata
            .known_models
            .iter()
            .take(3)
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(
            offered,
            [
                "us.anthropic.claude-opus-5-5",
                "us.anthropic.claude-sonnet-5-5",
                "us.anthropic.claude-haiku-5-5"
            ]
        );
    }
}

#[cfg(test)]
mod account_tests {
    use super::*;
    use crate::config::Config;
    use std::collections::BTreeMap;

    const ACCOUNT_KEY_ID: &str = "AKIAACCOUNTEXAMPLE01";

    fn account_keys() -> Vec<ConfigKey> {
        vec![
            ConfigKey::new("AWS_PROFILE", true, false, Some("default")),
            ConfigKey::new("AWS_REGION", true, false, Some("us-west-2")),
            ConfigKey::new("AWS_BEARER_TOKEN_BEDROCK", false, true, None),
            ConfigKey::new("AWS_ENDPOINT_URL_BEDROCK_RUNTIME", false, false, None),
        ]
    }

    async fn build(profile: &str, files: AccountProfileFiles) -> Result<BedrockProvider> {
        let typed: BTreeMap<String, String> =
            [("AWS_PROFILE".to_string(), profile.to_string())].into();
        super::super::provider_profiles::with_candidate_profile_config(
            "aws_bedrock",
            None,
            typed,
            &account_keys(),
            false,
            async {
                BedrockProvider::for_account(
                    ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6"),
                    Config::global(),
                    Some(files),
                )
                .await
            },
        )
        .await
        .expect("the candidate scope opens")
    }

    #[tokio::test]
    async fn a_bedrock_account_signs_with_its_own_aws_profile() {
        let credentials = format!(
            "[default]\naws_access_key_id = AKIADEFAULTSENTINEL0\naws_secret_access_key = default-secret\n\
             [lab]\naws_access_key_id = {ACCOUNT_KEY_ID}\naws_secret_access_key = account-secret\n"
        );
        let provider = build("lab", AccountProfileFiles::given("", &credentials))
            .await
            .expect("the account builds");
        // The request the account sends is what proves who signs it: the client's
        // `credentials_provider()` getter is deprecated and always answers `None`.
        let (http_client, captured) = aws_smithy_http_client::test_util::capture_request(None);
        let provider = provider.with_http_client(http_client);
        let messages = [Message::user().with_text("Which account signs this?")];
        let _ = provider
            .converse(
                &ModelConfig::new_or_fail("us.anthropic.claude-sonnet-4-6"),
                "",
                &messages,
                &[],
            )
            .await;
        let request = captured.expect_request();
        let authorization = request
            .headers()
            .get("authorization")
            .expect("the request is signed");
        assert!(
            authorization.contains(&format!("Credential={ACCOUNT_KEY_ID}/")),
            "signed by another identity: {authorization}"
        );
    }

    #[tokio::test]
    async fn a_bedrock_account_refuses_a_credential_source_profile() {
        for (config, profile) in [
            (
                "[profile lab]\nrole_arn = arn:aws:iam::123456789012:role/example\ncredential_source = Environment\n",
                "lab",
            ),
            (
                "[profile lab]\nrole_arn = arn:aws:iam::123456789012:role/example\nsource_profile = base\n\
                 [profile base]\ncredential_source = Ec2InstanceMetadata\n",
                "lab",
            ),
            ("[default]\ncredential_source = EcsContainer\n", "default"),
        ] {
            let Err(error) = build(profile, AccountProfileFiles::given(config, "")).await else {
                panic!("a credential_source profile is refused");
            };
            assert!(
                error.to_string().contains("this computer's identity"),
                "{error}"
            );
        }
    }

    #[test]
    fn account_branch_reads_only_the_account() {
        let body = include_str!("bedrock.rs")
            .split_once("async fn for_account(")
            .and_then(|(_, rest)| rest.split_once("fn with_client("))
            .map(|(body, _)| body)
            .expect("the account branch");
        for forbidden in [
            "all_values",
            "all_secrets",
            "aws_config::defaults",
            "StoredAwsSettings",
            "std::env::var",
        ] {
            assert!(
                !body.contains(forbidden),
                "the account branch reads {forbidden}"
            );
        }
    }

    /// The census P-8 leaves room for: no path that builds an account reads the whole
    /// store (`all_values`, `all_secrets`), the first account's AWS settings, or the
    /// SDK's default credential chain. Each listed exception says why it is not an
    /// account path.
    #[tokio::test]
    async fn no_account_path_reads_an_undeclared_credential_source() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/providers");
        const WHOLE_STORE_READERS: &[(&str, &str)] = &[
            (
                "readiness.rs",
                "asks whether a key is saved; builds no provider",
            ),
            (
                "aws_stored_settings.rs",
                "the first account's AWS reader; see bedrock.rs",
            ),
            (
                "bedrock.rs",
                "the main branch only; for_account returns before it",
            ),
            ("sagemaker_tgi.rs", "admits no accounts (asserted below)"),
        ];
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if !name.ends_with(".rs") || name.contains("test") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let end = ["#[cfg(test)]\nmod ", "#[cfg(test)]\n#[path", "\nmod tests"]
                .iter()
                .filter_map(|marker| source.find(marker))
                .min()
                .unwrap_or(source.len());
            let code = source.get(..end).unwrap_or(source.as_str());
            let excused = WHOLE_STORE_READERS.iter().any(|(file, _)| *file == name);
            // Each pattern is written without its call parentheses, so this census does not
            // read as a whole-store read to `destination_keys`'s own scan of this file.
            for pattern in [".all_values", ".all_secrets", "StoredAwsSettings::read"] {
                assert!(
                    excused || !code.contains(&format!("{pattern}(")),
                    "{name} reads {pattern} on a path an account may take"
                );
            }
            for (at, _) in code.match_indices("aws_config::defaults(") {
                if matches!(name.as_str(), "bedrock.rs" | "sagemaker_tgi.rs") {
                    continue;
                }
                let next: String = code.get(at..).unwrap_or_default().lines().take(3).collect();
                assert!(
                    next.contains(".credentials_provider("),
                    "{name} loads the SDK's default credential chain"
                );
            }
            checked += 1;
        }
        assert!(checked > 20, "the census read the provider modules");
        let (sagemaker, kind) = crate::providers::providers()
            .await
            .into_iter()
            .find(|(metadata, _)| metadata.name == "sagemaker_tgi")
            .expect("SageMaker is registered");
        assert!(
            super::super::setup_fields::account_fields_for(&sagemaker, kind).is_none(),
            "SageMaker admits accounts, so its AWS reads need an account branch"
        );
    }
}
