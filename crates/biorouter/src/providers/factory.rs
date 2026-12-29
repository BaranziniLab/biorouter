use std::sync::{Arc, RwLock};

use super::{
    anthropic::AnthropicProvider,
    azure::AzureProvider,
    base::{Provider, ProviderMetadata},
    claude_code::ClaudeCodeProvider,
    codex::CodexProvider,
    databricks::DatabricksProvider,
    decision::chat::{
        BasetenDecisionChatProvider, LlamaServerDecisionChatProvider, OllamaDecisionChatProvider,
    },
    gcpvertexai::GcpVertexAIProvider,
    githubcopilot::GithubCopilotProvider,
    google::GoogleProvider,
    lead_worker::{LeadWorkerProvider, PersistedProviderConfig},
    litellm::LiteLLMProvider,
    llamacpp::LlamaCppProvider,
    ollama::OllamaProvider,
    openai::OpenAiProvider,
    openrouter::OpenRouterProvider,
    profiled_provider::{destination_digest, settings_digest, ProfiledProvider},
    provider_binding::{
        ensure_no_restore_marker, PersistedStandaloneProviderBinding, ProviderRestoreBinding,
    },
    provider_profiles::{get_profile, list_profiles, parse_profile_selector, with_profile_config},
    provider_registry::ProviderRegistry,
    snowflake::SnowflakeProvider,
    tetrate::TetrateProvider,
    venice::VeniceProvider,
    versa_azure::VersaAzureProvider,
    xai::XaiProvider,
    xiaomi_mimo::XiaomiMimoProvider,
    zai::ZaiProvider,
};
#[cfg(feature = "aws-providers")]
use super::{
    bedrock::BedrockProvider, sagemaker_tgi::SageMakerTgiProvider,
    versa_bedrock::VersaBedrockProvider,
};
use crate::model::ModelConfig;
use crate::providers::base::ProviderType;
use crate::providers::errors::ProviderError;
use crate::{
    config::declarative_providers::register_declarative_providers,
    providers::provider_registry::ProviderEntry,
};
use anyhow::Result;
use tokio::sync::OnceCell;

static REGISTRY: OnceCell<RwLock<ProviderRegistry>> = OnceCell::const_new();

async fn init_registry() -> RwLock<ProviderRegistry> {
    let mut registry = ProviderRegistry::new().with_providers(register_builtin_providers);
    if let Err(e) = load_custom_providers_into_registry(&mut registry) {
        tracing::warn!(
            "Failed to load custom providers: {}",
            crate::logging::error_kind(&e)
        );
    }
    RwLock::new(registry)
}

/// Every provider compiled into this binary, and the single place they are
/// declared.
///
/// ⚠ Extracted from `init_registry` so a test can enumerate exactly this set
/// without also picking up the bundled and user-written declarative providers
/// that `load_custom_providers_into_registry` adds — see
/// `tests::every_registered_provider_is_classified_for_affiliation`, which fails
/// until a provider added here is classified against DR-26's third axis.
fn register_builtin_providers(registry: &mut ProviderRegistry) {
    registry.register::<AnthropicProvider, _>(|m| Box::pin(AnthropicProvider::from_env(m)), true);
    registry.register::<AzureProvider, _>(|m| Box::pin(AzureProvider::from_env(m)), false);
    #[cfg(feature = "aws-providers")]
    registry.register::<BedrockProvider, _>(|m| Box::pin(BedrockProvider::from_env(m)), false);
    registry
        .register::<VersaAzureProvider, _>(|m| Box::pin(VersaAzureProvider::from_env(m)), false);
    #[cfg(feature = "aws-providers")]
    registry.register::<VersaBedrockProvider, _>(
        |m| Box::pin(VersaBedrockProvider::from_env(m)),
        false,
    );
    // `preferred: false`: these drive another vendor's installed CLI on the
    // user's own subscription, which is a different kind of thing from a direct
    // metered endpoint and should not be offered beside one by default.
    registry
        .register::<ClaudeCodeProvider, _>(|m| Box::pin(ClaudeCodeProvider::from_env(m)), false);
    registry.register::<CodexProvider, _>(|m| Box::pin(CodexProvider::from_env(m)), false);
    registry.register::<DatabricksProvider, _>(|m| Box::pin(DatabricksProvider::from_env(m)), true);
    registry
        .register::<GcpVertexAIProvider, _>(|m| Box::pin(GcpVertexAIProvider::from_env(m)), false);
    registry.register::<GithubCopilotProvider, _>(
        |m| Box::pin(GithubCopilotProvider::from_env(m)),
        false,
    );
    registry.register::<GoogleProvider, _>(|m| Box::pin(GoogleProvider::from_env(m)), true);
    registry.register::<LiteLLMProvider, _>(|m| Box::pin(LiteLLMProvider::from_env(m)), false);
    registry.register::<LlamaCppProvider, _>(|m| Box::pin(LlamaCppProvider::from_env(m)), true);
    registry.register::<OllamaProvider, _>(|m| Box::pin(OllamaProvider::from_env(m)), true);
    registry.register::<OpenAiProvider, _>(|m| Box::pin(OpenAiProvider::from_env(m)), true);
    registry.register::<OpenRouterProvider, _>(|m| Box::pin(OpenRouterProvider::from_env(m)), true);
    #[cfg(feature = "aws-providers")]
    registry.register::<SageMakerTgiProvider, _>(
        |m| Box::pin(SageMakerTgiProvider::from_env(m)),
        false,
    );
    registry.register::<SnowflakeProvider, _>(|m| Box::pin(SnowflakeProvider::from_env(m)), false);
    registry.register::<TetrateProvider, _>(|m| Box::pin(TetrateProvider::from_env(m)), true);
    registry.register::<VeniceProvider, _>(|m| Box::pin(VeniceProvider::from_env(m)), false);
    registry.register::<XaiProvider, _>(|m| Box::pin(XaiProvider::from_env(m)), false);
    registry
        .register::<XiaomiMimoProvider, _>(|m| Box::pin(XiaomiMimoProvider::from_env(m)), false);
    registry.register::<ZaiProvider, _>(|m| Box::pin(ZaiProvider::from_env(m)), false);
    // Decision models as a chat's main model (`providers::decision::chat`).
    // `preferred: false`: they answer a question about the text sent, with
    // probabilities, and are not a chat model to suggest beside the others.
    registry.register::<BasetenDecisionChatProvider, _>(
        |m| Box::pin(BasetenDecisionChatProvider::from_env(m)),
        false,
    );
    registry.register::<OllamaDecisionChatProvider, _>(
        |m| Box::pin(OllamaDecisionChatProvider::from_env(m)),
        false,
    );
    registry.register::<LlamaServerDecisionChatProvider, _>(
        |m| Box::pin(LlamaServerDecisionChatProvider::from_env(m)),
        false,
    );
}

/// Every built-in provider's metadata from a fresh registry — no declarative or
/// user-written providers, so each caller sees the same compiled-in set.
pub fn builtin_provider_metadata() -> Vec<ProviderMetadata> {
    let mut registry = ProviderRegistry::new();
    register_builtin_providers(&mut registry);
    registry
        .all_metadata_with_types()
        .into_iter()
        .map(|(metadata, _)| metadata)
        .collect()
}

fn load_custom_providers_into_registry(registry: &mut ProviderRegistry) -> Result<()> {
    register_declarative_providers(registry)
}

async fn get_registry() -> &'static RwLock<ProviderRegistry> {
    REGISTRY.get_or_init(init_registry).await
}

/// A registered provider's display name, without waiting: `None` before the registry loads,
/// which it has by the time any provider was built.
fn registered_display_name(name: &str) -> Option<String> {
    REGISTRY
        .get()?
        .read()
        .ok()?
        .all_metadata_with_types()
        .into_iter()
        .find(|(metadata, _)| metadata.name == name)
        .map(|(metadata, _)| metadata.display_name)
}

/// The turn's stop notice for a provider error, with a named main account named in it as an
/// account's error is (`ProfiledProvider`): "Claude Code (Home): You've hit your limit".
/// Anything else, and an account (already named), is returned as it came.
pub fn name_main_account_notice(provider: &str, error: &ProviderError, notice: String) -> String {
    let details = match error {
        ProviderError::Authentication(details)
        | ProviderError::RateLimitExceeded { details, .. } => details,
        _ => return notice,
    };
    if details.is_empty() || provider.contains('@') {
        return notice;
    }
    let Some(name) = super::provider_profiles::main_account_name(provider) else {
        return notice;
    };
    let Some(display) = registered_display_name(provider) else {
        return notice;
    };
    let label = super::provider_profiles::account_display_name(&display, &name);
    notice.replacen(
        details.as_str(),
        &super::profiled_provider::named_details(&label, details),
        1,
    )
}

pub async fn providers() -> Vec<(ProviderMetadata, ProviderType)> {
    let mut providers = get_registry()
        .await
        .read()
        .unwrap()
        .all_metadata_with_types();
    let profiles = match list_profiles() {
        Ok(profiles) => profiles,
        Err(error) => {
            tracing::warn!(%error, "Failed to read provider profiles");
            for (metadata, _) in providers.iter_mut() {
                super::setup_fields::annotate_first_setup(metadata);
            }
            return providers;
        }
    };
    let names = super::provider_profiles::account_names();
    let aliases: Vec<_> = profiles
        .into_iter()
        .filter_map(|profile| {
            let (base, kind) = providers
                .iter()
                .find(|(base, _)| base.name == profile.provider)?;
            let mut metadata = profile_metadata(base.clone(), *kind)?;
            metadata.name = profile.selector();
            metadata.display_name = super::provider_profiles::account_display_name(
                &metadata.display_name,
                &names.label(&profile),
            );
            Some((metadata, *kind))
        })
        .collect();
    for (metadata, _) in providers.iter_mut() {
        super::setup_fields::annotate_first_setup(metadata);
        // Decision P-10: a named main account reads "Claude Code (Home)" in every picker.
        if let Some(name) = names.of_main(&metadata.name) {
            metadata.display_name =
                super::provider_profiles::account_display_name(&metadata.display_name, name);
        }
    }
    providers.extend(aliases);
    providers
}

/// The metadata an account of `metadata`'s provider is built and sealed with: its key
/// list is [`super::setup_fields::account_fields_for`], so an account asks, seals and
/// shows exactly the fields its first setup does (Hidden ones sealed, never asked).
fn profile_metadata(
    mut metadata: ProviderMetadata,
    provider_type: ProviderType,
) -> Option<ProviderMetadata> {
    let fields = super::setup_fields::account_fields_for(&metadata, provider_type)?;
    metadata.config_keys = super::setup_fields::account_config_keys(&fields);
    Some(metadata)
}

pub async fn provider_profile_metadata(name: &str) -> Result<ProviderMetadata> {
    let entry = get_from_registry(name).await?;
    profile_metadata(entry.metadata, entry.provider_type)
        .ok_or_else(|| anyhow::anyhow!("Provider '{name}' does not support account profiles"))
}

pub async fn refresh_custom_providers() -> Result<()> {
    // The files are read and parsed before the live registry is touched, and
    // the old entries are replaced under ONE write lock. This used to take the
    // lock twice, once to remove the custom providers and once to load them
    // again, so a new chat started between the two found its custom provider
    // missing ("Unknown provider"). `/config/upsert` re-reads on an unknown
    // provider name, which makes that window reachable from any settings write.
    // A failed read still leaves the registry as it always has: the custom
    // entries removed and nothing half-loaded in their place.
    let loaded = {
        let mut fresh = ProviderRegistry::new();
        load_custom_providers_into_registry(&mut fresh).map(|()| fresh)
    };
    let registry = get_registry().await;
    let mut live = registry.write().unwrap();
    live.remove_custom_providers();
    match loaded {
        Ok(fresh) => {
            live.entries.extend(fresh.entries);
            drop(live);
            tracing::info!("Custom providers refreshed");
            Ok(())
        }
        Err(e) => {
            drop(live);
            tracing::warn!(
                "Failed to refresh custom providers: {}",
                crate::logging::error_kind(&e)
            );
            Err(e)
        }
    }
}

async fn get_from_registry(name: &str) -> Result<ProviderEntry> {
    let guard = get_registry().await.read().unwrap();
    guard
        .entries
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("Unknown provider: {}", name))
        .cloned()
}

pub async fn create(name: &str, model: ModelConfig) -> Result<Arc<dyn Provider>> {
    ensure_no_restore_marker(&model)?;
    create_unpersisted(name, model).await
}

/// Restore only construction state loaded from the session store. Request-supplied
/// model configurations must continue through `create`, which rejects restore markers.
pub async fn create_from_saved_session(
    manager: &crate::session::SessionManager,
    session_id: &str,
    expected_provider: &str,
    expected_model: &str,
) -> Result<Arc<dyn Provider>> {
    let session = manager.get_session(session_id, false).await?;
    anyhow::ensure!(
        session.provider_name.as_deref() == Some(expected_provider),
        "Saved session provider changed; resolve the session again before resuming"
    );
    let model = session
        .model_config
        .ok_or_else(|| anyhow::anyhow!("Saved session has no model configuration"))?;
    anyhow::ensure!(
        model.model_name == expected_model,
        "Saved session model changed; resolve the session again before resuming"
    );
    create_from_persisted(expected_provider, model).await
}

pub(crate) async fn create_from_persisted(
    name: &str,
    model: ModelConfig,
) -> Result<Arc<dyn Provider>> {
    if let Some(persisted) = PersistedStandaloneProviderBinding::from_model_config(&model)? {
        return create_provider_from_binding(persisted.into_binding(name)?, get_registry().await)
            .await;
    }
    anyhow::ensure!(
        parse_profile_selector(name)?.is_none(),
        "Saved session has no account binding for '{name}'"
    );
    if let Some(persisted) = PersistedProviderConfig::from_model_config(&model)? {
        return create_lead_worker_from_persisted(persisted, get_registry().await).await;
    }

    create_unpersisted(name, model).await
}

/// A provider from the registry, for the model given.
///
/// ⚠ Lead/worker mode is retired (owner, 2026-11-11): a `BIOROUTER_LEAD_MODEL`
/// no longer turns this into a lead/worker composite. A chat runs on its own
/// model and a subagent on the default worker model (`agents::default_worker`);
/// `config::retired_lead_worker` carries an old setup across at start. Only a
/// session that was SAVED as a composite still restores as one, through
/// [`create_from_persisted`], so an old chat keeps working the way it did.
async fn create_unpersisted(name: &str, model: ModelConfig) -> Result<Arc<dyn Provider>> {
    let Some((kind, _)) = parse_profile_selector(name)? else {
        let constructor = get_from_registry(name).await?.constructor;
        return constructor(model).await;
    };
    let profile = get_profile(name)?;
    let entry = get_from_registry(kind).await?;
    let metadata = profile_metadata(entry.metadata, entry.provider_type)
        .ok_or_else(|| anyhow::anyhow!("Provider '{kind}' does not support account profiles"))?;
    super::readiness::ensure_profile_credentials(&profile, &metadata)?;
    let constructor = entry.constructor;
    let provider = with_profile_config(&profile, &metadata.config_keys, async {
        constructor(model).await
    })
    .await??;
    Ok(Arc::new(ProfiledProvider::new(
        provider,
        &profile,
        &metadata.display_name,
    )))
}

pub async fn create_with_default_model(name: impl AsRef<str>) -> Result<Arc<dyn Provider>> {
    let name = name.as_ref();
    if let Some((kind, _)) = parse_profile_selector(name)? {
        let entry = get_from_registry(kind).await?;
        return create(name, ModelConfig::new(&entry.metadata.default_model)?).await;
    }
    get_from_registry(name)
        .await?
        .create_with_default_model()
        .await
}

/// A provider built for checking an account's values before they are saved: inside the
/// sealed candidate scope (`provider_profiles::with_candidate_profile_config`), so a key
/// is checked only against the address the account itself would use, never the first
/// account's. `saved` names an existing account by its selector, or is `None` for a new
/// one. Nothing is written.
pub async fn create_account_candidate(
    kind: &str,
    saved: Option<&str>,
    typed: std::collections::BTreeMap<String, String>,
    read_saved_secrets: bool,
) -> Result<Arc<dyn Provider>> {
    if let Some(selector) = saved {
        let (base, _) = parse_profile_selector(selector)?
            .ok_or_else(|| anyhow::anyhow!("'{selector}' is not an account"))?;
        anyhow::ensure!(base == kind, "'{selector}' is not a {kind} account");
    }
    let entry = get_from_registry(kind).await?;
    let metadata = profile_metadata(entry.metadata.clone(), entry.provider_type)
        .ok_or_else(|| anyhow::anyhow!("Provider '{kind}' does not support account profiles"))?;
    let model = ModelConfig::new(&entry.metadata.default_model)?;
    let constructor = entry.constructor;
    super::provider_profiles::with_candidate_profile_config(
        kind,
        saved,
        typed,
        &metadata.config_keys,
        read_saved_secrets,
        async { constructor(model).await },
    )
    .await?
}

pub async fn create_with_named_model(
    provider_name: &str,
    model_name: &str,
) -> Result<Arc<dyn Provider>> {
    let config = ModelConfig::new(model_name)?;
    create(provider_name, config).await
}

fn switch_without_api_key(provider: &dyn Provider) -> bool {
    let binding = provider.restore_binding();
    let inner = match &binding {
        ProviderRestoreBinding::Profile { provider, .. } => provider.as_ref(),
        other => other,
    };
    // Coding agents own their sign-in. Their restore binding pins the executable
    // and any named account. A local Llama Server has no API credential.
    match inner {
        ProviderRestoreBinding::ClaudeCode { .. } | ProviderRestoreBinding::Codex { .. } => true,
        ProviderRestoreBinding::Registry { provider_name, .. } => {
            provider_name == "llamacpp" && provider.tier().is_private()
        }
        _ => false,
    }
}

pub fn supports_session_model_change(provider: &dyn Provider) -> bool {
    provider.as_lead_worker().is_none()
        && ((provider.session_account().is_some() && destination_digest(provider).is_some())
            || switch_without_api_key(provider))
}

/// Reuse a trusted provider's account, route, and call settings for a model
/// selected from its catalogue. The caller must still bind through Agent::update_provider.
pub async fn create_with_session_model(
    current: &dyn Provider,
    model_name: &str,
) -> Result<Arc<dyn Provider>> {
    anyhow::ensure!(
        supports_session_model_change(current),
        "Provider does not support changing this session's model"
    );
    let mut binding = current.restore_binding();
    anyhow::ensure!(
        binding.provider_name() == current.get_name(),
        "Provider binding changed"
    );
    // As in ModelConfig::use_fast_model, the new model supplies its own
    // context window and any predefined request parameters.
    let next = ModelConfig::new(model_name)?;
    ensure_no_restore_marker(&next)?;
    let model = binding.model_mut();
    model.model_name = next.model_name;
    model.context_limit = next.context_limit;
    if next.request_params.is_some() {
        model.request_params = next.request_params;
    }

    let candidate = create_provider_from_binding(binding, get_registry().await).await?;
    let same_account = match (current.session_account(), candidate.session_account()) {
        (Some(bound), Some(next)) => bound.matches(&next),
        (None, None) => {
            switch_without_api_key(current) && switch_without_api_key(candidate.as_ref())
        }
        _ => false,
    };
    anyhow::ensure!(
        same_account
            && candidate.get_active_model_name() == model_name
            && candidate.get_name() == current.get_name()
            && destination_digest(candidate.as_ref()) == destination_digest(current)
            && (!current.tier().is_private() || candidate.tier().is_private()),
        "Session model change would alter the provider binding"
    );
    Ok(candidate)
}

async fn create_lead_worker_from_persisted(
    persisted: PersistedProviderConfig,
    registry: &RwLock<ProviderRegistry>,
) -> Result<Arc<dyn Provider>> {
    let PersistedProviderConfig::LeadWorkerV2 {
        lead,
        worker,
        lead_turns,
        failure_threshold,
        fallback_turns,
        config_generation,
        routing_state,
    } = persisted;

    anyhow::ensure!(
        !config_generation.trim().is_empty(),
        "persisted lead/worker configuration has no generation"
    );

    anyhow::ensure!(
        routing_state.in_fallback_mode == (routing_state.fallback_remaining > 0),
        "invalid persisted lead/worker fallback state"
    );
    anyhow::ensure!(
        routing_state.fallback_remaining <= fallback_turns,
        "persisted lead/worker fallback exceeds configured fallback turns"
    );

    let lead_provider = create_provider_from_binding(lead, registry).await?;
    let worker_provider = create_provider_from_binding(worker, registry).await?;

    Ok(Arc::new(LeadWorkerProvider::new_with_settings_and_state(
        lead_provider,
        worker_provider,
        lead_turns,
        failure_threshold,
        fallback_turns,
        config_generation,
        routing_state,
    )))
}

async fn create_provider_from_binding(
    binding: ProviderRestoreBinding,
    registry: &RwLock<ProviderRegistry>,
) -> Result<Arc<dyn Provider>> {
    binding.validate()?;
    match binding {
        ProviderRestoreBinding::Profile {
            selector,
            profile_id,
            settings_digest: saved_settings,
            destination_digest: saved_destination,
            provider,
        } => {
            let profile = get_profile(&selector)?;
            anyhow::ensure!(
                profile.id == profile_id && settings_digest(&profile) == saved_settings,
                "Provider profile '{selector}' has changed. Select an account for this chat again."
            );
            let metadata = provider_profile_metadata(&profile.provider).await?;
            super::readiness::ensure_profile_credentials(&profile, &metadata)?;
            let provider = with_profile_config(&profile, &metadata.config_keys, async {
                Box::pin(create_provider_from_binding(*provider, registry)).await
            })
            .await??;
            anyhow::ensure!(
                destination_digest(provider.as_ref()) == saved_destination,
                "Provider profile '{selector}' has a different destination. Select an account for this chat again."
            );
            Ok(Arc::new(ProfiledProvider::new(
                provider,
                &profile,
                &metadata.display_name,
            )))
        }
        ProviderRestoreBinding::Registry {
            provider_name,
            model,
        } => {
            let constructor = registry
                .read()
                .unwrap()
                .entries
                .get(&provider_name)
                .ok_or_else(|| anyhow::anyhow!("Unknown provider: {provider_name}"))?
                .constructor
                .clone();
            constructor(model).await
        }
        ProviderRestoreBinding::VersaAzure {
            model,
            endpoint,
            deployment,
            api_version,
            credential_source,
        } => Ok(Arc::new(VersaAzureProvider::from_resolved(
            model,
            endpoint,
            deployment,
            api_version,
            credential_source,
        )?)),
        #[cfg(feature = "aws-providers")]
        ProviderRestoreBinding::VersaBedrock {
            model,
            endpoint,
            region,
            retry,
            operation_timeout_secs,
        } => Ok(Arc::new(
            VersaBedrockProvider::from_resolved(
                model,
                endpoint,
                region,
                retry,
                operation_timeout_secs,
            )
            .await?,
        )),
        #[cfg(not(feature = "aws-providers"))]
        ProviderRestoreBinding::VersaBedrock { .. } => {
            anyhow::bail!("Versa Bedrock support is not available in this build")
        }
        ProviderRestoreBinding::Codex { model, command } => {
            Ok(Arc::new(CodexProvider::from_resolved(model, command)?))
        }
        ProviderRestoreBinding::ClaudeCode { model, command } => {
            Ok(Arc::new(ClaudeCodeProvider::from_resolved(model, command)?))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::conversation::message::Message;
    use crate::providers::base::{ProviderUsage, Usage};
    use crate::providers::errors::ProviderError;
    use crate::providers::lead_worker::LeadWorkerRoutingState;
    use rmcp::model::Tool;

    macro_rules! fake_provider {
        ($type_name:ident, $provider_name:literal) => {
            struct $type_name {
                model: ModelConfig,
            }

            #[async_trait::async_trait]
            impl Provider for $type_name {
                fn metadata() -> ProviderMetadata {
                    ProviderMetadata::new(
                        $provider_name,
                        $provider_name,
                        "test-only provider",
                        "test-model",
                        vec!["test-model"],
                        "",
                        vec![],
                    )
                }

                fn get_name(&self) -> &str {
                    $provider_name
                }

                async fn complete_with_model(
                    &self,
                    _model_config: &ModelConfig,
                    _system: &str,
                    _messages: &[Message],
                    _tools: &[Tool],
                ) -> Result<(Message, ProviderUsage), ProviderError> {
                    Ok((
                        Message::assistant().with_text(format!("served by {}", $provider_name)),
                        ProviderUsage::new(self.model.model_name.clone(), Usage::default()),
                    ))
                }

                fn get_model_config(&self) -> ModelConfig {
                    self.model.clone()
                }
            }
        };
    }

    fake_provider!(FakeVersaAzureProvider, "versa_azure");
    fake_provider!(FakeVersaBedrockProvider, "versa_bedrock");
    fake_provider!(FakeCodexProvider, "codex");
    fake_provider!(FakeClaudeCodeProvider, "claude_code");

    fn restore_test_model(model_name: &str) -> ModelConfig {
        ModelConfig {
            model_name: model_name.to_string(),
            context_limit: Some(32_000),
            temperature: None,
            max_tokens: None,
            toolshim: false,
            toolshim_model: None,
            fast_model: None,
            request_params: None,
            reasoning_effort: None,
        }
    }

    fn restore_test_registry() -> RwLock<ProviderRegistry> {
        RwLock::new(ProviderRegistry::new().with_providers(|registry| {
            registry.register::<FakeVersaAzureProvider, _>(
                |model| Box::pin(async move { Ok(FakeVersaAzureProvider { model }) }),
                false,
            );
            registry.register::<FakeVersaBedrockProvider, _>(
                |model| Box::pin(async move { Ok(FakeVersaBedrockProvider { model }) }),
                false,
            );
            registry.register::<FakeCodexProvider, _>(
                |model| Box::pin(async move { Ok(FakeCodexProvider { model }) }),
                false,
            );
            registry.register::<FakeClaudeCodeProvider, _>(
                |model| Box::pin(async move { Ok(FakeClaudeCodeProvider { model }) }),
                false,
            );
        }))
    }

    fn restore_test_binding(provider_name: &str, model_name: &str) -> ProviderRestoreBinding {
        ProviderRestoreBinding::registry(provider_name.to_string(), restore_test_model(model_name))
    }

    async fn cold_restore(
        provider: &Arc<dyn Provider>,
        registry: &RwLock<ProviderRegistry>,
    ) -> Arc<dyn Provider> {
        let stored_json = serde_json::to_string(&provider.get_model_config()).unwrap();
        let cold_model: ModelConfig = serde_json::from_str(&stored_json).unwrap();
        let persisted = PersistedProviderConfig::from_model_config(&cold_model)
            .unwrap()
            .expect("composite marker must survive the session model-config round trip");
        create_lead_worker_from_persisted(persisted, registry)
            .await
            .unwrap()
    }

    fn routing_state(provider: &Arc<dyn Provider>) -> LeadWorkerRoutingState {
        let persisted = PersistedProviderConfig::from_model_config(&provider.get_model_config())
            .unwrap()
            .expect("composite provider must publish its routing snapshot");
        let PersistedProviderConfig::LeadWorkerV2 { routing_state, .. } = persisted;
        routing_state
    }

    fn config_generation(provider: &Arc<dyn Provider>) -> String {
        let persisted = PersistedProviderConfig::from_model_config(&provider.get_model_config())
            .unwrap()
            .expect("composite provider must publish its binding generation");
        let PersistedProviderConfig::LeadWorkerV2 {
            config_generation, ..
        } = persisted;
        config_generation
    }

    /// Every built-in provider whose **instances** can carry an affiliation
    /// (DR-26, Task 46), with the predicate that decides it. Nothing here is a
    /// name-keyed assignment: the name selects which predicate runs, the
    /// predicate reads what the instance actually resolved.
    #[allow(unused_mut)]
    fn affiliated_providers() -> Vec<(&'static str, &'static str)> {
        let mut rows = vec![
            (
                "llamacpp",
                "Local: the managed sidecar, or `self_hosted_affiliation` on LLAMACPP_EXTERNAL_HOST",
            ),
            (
                "ollama",
                "Local: `self_hosted_affiliation` on the resolved OLLAMA_HOST, or none for an Ollama cloud model",
            ),
            (
                "ollama_decision",
                "Local: `self_hosted_affiliation` on the resolved OLLAMA_HOST, or none for an Ollama cloud tag (decision::chat::declared_axes)",
            ),
            (
                "llamacpp_decision",
                "Local: always the bundled decision server on loopback, which ignores LLAMACPP_EXTERNAL_HOST (decision::chat::declared_axes)",
            ),
            (
                "versa_azure",
                "Institution(ucsf): `ucsf_gateway_affiliation` on the resolved VERSA_AZURE_ENDPOINT",
            ),
        ];
        #[cfg(feature = "aws-providers")]
        rows.push((
            "versa_bedrock",
            "Institution(ucsf): `ucsf_gateway_affiliation` on the resolved bedrock endpoint",
        ));
        rows
    }

    /// Every other built-in provider, each with the one-line reason affiliation
    /// does not apply to it. These are not `None` by omission — the trait
    /// default *is* `None`, asserted in `affiliation_tests`, so a provider that
    /// says nothing gets less reach rather than more. This table records that the
    /// silence was a decision.
    #[allow(unused_mut)]
    fn unaffiliated_providers() -> Vec<(&'static str, &'static str)> {
        let mut rows = vec![
            ("anthropic", "public: hosted by an AI company"),
            (
                "azure_openai",
                "public: a large cloud, whatever endpoint it is pointed at",
            ),
            (
                "baseten_decision",
                "public: Baseten's hosted decision models, as its chat provider is",
            ),
            (
                "claude_code",
                "public: hosted by an AI company. The `claude` CLI runs locally but the \
                 inference does not, so this is NOT Local — that value is the most permissive \
                 in the model and would hand a public round-trip the private-extension grant",
            ),
            (
                "codex",
                "public: hosted by an AI company. Same reasoning as claude_code — a local \
                 subprocess is not local inference",
            ),
            ("databricks", "public: a large cloud"),
            ("gcp_vertex_ai", "public: a large cloud"),
            ("github_copilot", "public: hosted by a software company"),
            ("google", "public: hosted by an AI company"),
            (
                "litellm",
                "public: an arbitrary proxy, and it makes no loopback claim",
            ),
            ("openai", "public: hosted by an AI company"),
            ("openrouter", "public: a model marketplace"),
            ("snowflake", "public: a large cloud"),
            ("tetrate", "public: a hosted gateway"),
            ("venice", "public: a hosted inference service"),
            ("xai", "public: hosted by an AI company"),
            ("xiaomi_mimo", "public: hosted by an AI company"),
            ("zai", "public: hosted by an AI company"),
        ];
        #[cfg(feature = "aws-providers")]
        {
            rows.push(("aws_bedrock", "public: a large cloud"));
            rows.push((
                "sagemaker_tgi",
                "public: an AWS-hosted endpoint, not this machine",
            ));
        }
        rows
    }

    /// Every built-in provider that ships `ProviderTier::Private` (Task 5), with
    /// the one-line reason. Like the affiliation table above, nothing here is a
    /// name-keyed assignment — the reason names the predicate or the endpoint the
    /// provider's own module states its tier from.
    ///
    /// ⚠ **`pub(crate)` so `tier_tests` reads THIS table rather than keeping a
    /// second one** (Task 56 Step 4). Two lists of which providers are Private is
    /// two things to update and one to forget, and the forgotten one is the guard
    /// — it would go on passing while naming a provider that no longer exists, or
    /// silently stop covering one that does.
    #[allow(unused_mut)]
    pub(crate) fn private_tier_providers() -> Vec<(&'static str, &'static str)> {
        let mut rows = vec![
            (
                "llamacpp",
                "private: the bundled sidecar runs on this machine; a LLAMACPP_EXTERNAL_HOST off it demotes the instance",
            ),
            (
                "ollama",
                "private: a self-hosted server on this machine; an OLLAMA_HOST off it, or an Ollama cloud model, demotes the instance",
            ),
            // Follows the `ollama` ruling above: the same self-hosted server,
            // read through the same OLLAMA_HOST, Private on loopback and
            // Public for a cloud model. It adds no new private destination,
            // so it needs no ruling of its own. A cloud tag demotes the bound
            // instance (`decision::chat::declared_axes`); a model renamed from
            // a cloud model (`remote_host` in `/api/show`) reads Public when
            // it is opened for a decision, so Gate H refuses it there.
            (
                "ollama_decision",
                "private: a self-hosted server on this machine, as ollama; an OLLAMA_HOST off it, or an Ollama cloud tag, demotes the instance, and a remote_host model reads Public when opened, so Gate H refuses it to a private chat",
            ),
            // Follows the `llamacpp` ruling above, narrowed: the decision
            // instance is always the bundled server on loopback and ignores
            // LLAMACPP_EXTERNAL_HOST, so nothing demotes it.
            (
                "llamacpp_decision",
                "private: the bundled decision server runs on this machine and ignores LLAMACPP_EXTERNAL_HOST, so no setting demotes it",
            ),
            (
                "versa_azure",
                "private: the UCSF Versa gateway, under a signed agreement; an endpoint off the gateway demotes the instance",
            ),
        ];
        #[cfg(feature = "aws-providers")]
        rows.push((
            "versa_bedrock",
            "private: the UCSF Versa gateway's bedrock route; an endpoint off the gateway demotes the instance",
        ));
        rows
    }

    /// Every other built-in provider, each with the one-line reason it is Public.
    ///
    /// These are not Public by omission — the default *is* Public, pinned at all
    /// four levels by `tier_tests::a_provider_that_declares_no_tier_is_public`,
    /// so a provider that says nothing gets less reach rather than more. ⚠ This
    /// table therefore **records** a decision; it does not make one. A row here
    /// changes nothing about how the provider behaves, which is exactly why it is
    /// worth writing: without it, "nobody ever decided" and "we decided Public"
    /// are indistinguishable.
    #[allow(unused_mut)]
    fn public_tier_providers() -> Vec<(&'static str, &'static str)> {
        let mut rows = vec![
            ("anthropic", "public: general commercial endpoint"),
            (
                "baseten_decision",
                "public: Baseten's hosted decision models; Baseten's chat provider is Public too",
            ),
            (
                "azure_openai",
                "public: a large cloud, at an endpoint the user types. ⚠ It stays \
                 Public even when that endpoint is the UCSF gateway (its shipped \
                 default until 2026-09-27); only versa_azure carries the agreement",
            ),
            (
                "claude_code",
                "public: a subprocess wrapper around the user's own `claude` CLI; the \
                 transcript still leaves the machine for Anthropic, and a consumer \
                 subscription carries no BAA to receive clinical data",
            ),
            (
                "codex",
                "public: a subprocess wrapper around the user's own `codex` CLI; the \
                 transcript still leaves the machine for OpenAI",
            ),
            ("databricks", "public: general commercial endpoint"),
            ("gcp_vertex_ai", "public: general commercial endpoint"),
            ("github_copilot", "public: general commercial endpoint"),
            ("google", "public: general commercial endpoint"),
            (
                "litellm",
                "public: an arbitrary proxy, and it makes no loopback claim",
            ),
            ("openai", "public: general commercial endpoint"),
            (
                "openrouter",
                "public: a model marketplace, upstream unknown",
            ),
            ("snowflake", "public: general commercial endpoint"),
            ("tetrate", "public: a hosted gateway"),
            ("venice", "public: a hosted inference service"),
            ("xai", "public: general commercial endpoint"),
            ("xiaomi_mimo", "public: general commercial endpoint"),
            ("zai", "public: general commercial endpoint"),
        ];
        #[cfg(feature = "aws-providers")]
        {
            rows.push(("aws_bedrock", "public: a large cloud"));
            rows.push((
                "sagemaker_tgi",
                "public: an AWS-hosted endpoint, not this machine",
            ));
        }
        rows
    }

    /// Task 53 Step 2: a new provider's tier cannot be left undecided.
    ///
    /// Affiliation has had a completeness census since Task 46; tier had none,
    /// so the fail-safe default silently absorbed every provider nobody thought
    /// about. That is a **bookkeeping** gap rather than a security hole — the
    /// default is Public, which is least-permission, and
    /// `tier_tests::the_private_set_is_a_table_of_reviewed_decisions` is what stops
    /// a new provider from claiming Private. This test closes the other half:
    /// adding a `registry.register::<…>` line above now fails until someone
    /// writes down which tier that provider ships at and why.
    ///
    /// ⚠ Same `aws-providers` caveat as the affiliation census: the feature is
    /// default-on, and `--no-default-features` legitimately registers three
    /// fewer providers, which is why both tables are `cfg`-gated in step with the
    /// registrations.
    #[test]
    fn every_registered_provider_is_classified_for_tier() {
        use crate::privacy::ProviderTier;

        let registered = registered_builtin_tiers();
        let private = private_tier_providers();
        let public = public_tier_providers();

        for (name, shipped) in &registered {
            let in_private = private.iter().any(|(n, _why)| n == name);
            let in_public = public.iter().any(|(n, _why)| n == name);
            assert!(
                in_private ^ in_public,
                "{name} is in neither tier table, or in both; decide it \
                 (may a private session be bound to this provider's models?). \
                 A row reading `public: general commercial endpoint` is a \
                 complete and correct answer."
            );

            // The table records the decision; `P::metadata()` *is* the decision.
            // Without this, a row could claim Public for a provider shipping
            // Private and the census would still be "complete".
            let recorded = if in_private {
                ProviderTier::Private
            } else {
                ProviderTier::Public
            };
            assert_eq!(
                *shipped, recorded,
                "{name} ships {shipped:?} but is filed under {recorded:?}: \
                 fix the table, not the provider (changing a tier is Task 5's \
                 `the_private_set_is_a_table_of_reviewed_decisions`, which needs \
                 an operator ruling)"
            );
        }

        // ...and the tables name nothing that is not registered, so a provider
        // deleted from the factory does not leave a stale classification behind
        // to make the count look right.
        for (name, _why) in private.iter().chain(public.iter()) {
            assert!(
                registered.iter().any(|(r, _)| r == name),
                "{name} is classified but not registered"
            );
        }

        // The count closes the loop: without it, adding a provider to BOTH the
        // registry and one table while deleting another table's row still passes
        // the loops above.
        let names: Vec<&String> = registered.iter().map(|(n, _)| n).collect();
        assert_eq!(
            registered.len(),
            private.len() + public.len(),
            "registered: {names:?}"
        );

        // Every reason is a real reason. An empty string would satisfy the
        // tables while recording nothing.
        for (name, why) in private.iter().chain(public.iter()) {
            assert!(!why.is_empty(), "{name} has no stated reason");
        }
    }

    /// The names `register_builtin_providers` actually registers, in this build's
    /// feature configuration.
    ///
    /// ⚠ Built from a **fresh** registry rather than the process-wide one:
    /// `init_registry` also loads the bundled and user-written declarative
    /// providers, so the live registry contains whatever `custom_providers/`
    /// happens to hold on the machine running the test.
    fn registered_builtin_names() -> Vec<String> {
        let mut registry = ProviderRegistry::new();
        register_builtin_providers(&mut registry);
        let mut names: Vec<String> = registry.entries.keys().cloned().collect();
        names.sort();
        names
    }

    /// The same fresh-registry set, carrying the tier each provider's own
    /// `metadata()` shipped — the value `GET /config/providers` serves and the
    /// tier census checks its table against.
    fn registered_builtin_tiers() -> Vec<(String, crate::privacy::ProviderTier)> {
        let mut registry = ProviderRegistry::new();
        register_builtin_providers(&mut registry);
        let mut rows: Vec<(String, crate::privacy::ProviderTier)> = registry
            .all_metadata_with_types()
            .into_iter()
            .map(|(metadata, _)| (metadata.name, metadata.tier))
            .collect();
        // By name only. `ProviderTier` is deliberately not `Ord` — ordering it
        // would make `max` spellable, and `max` over a capability is always a
        // bug (see `privacy::ProviderTier`) — so the tuple is not `Ord` either.
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }

    /// Task 46 Step 3: a new provider cannot be forgotten.
    ///
    /// Not a rule someone must remember — the same mechanism Task 18A built for
    /// `CAPABILITY_CONFIG_KEYS`. Adding a `registry.register::<…>` line above
    /// fails this test until someone decides whether that provider's instances
    /// carry an affiliation, and writes down why. ⚠ It lives here, directly
    /// beneath the registration list, rather than beside the rest of Task 46's
    /// tests in `affiliation_tests.rs`, because here is where the person adding
    /// a provider is already looking.
    ///
    /// ⚠ The `aws-providers` feature is **default-on**. Running the suite with
    /// `--no-default-features` compiles neither `versa_bedrock` nor the two AWS
    /// public providers, and this test then legitimately sees a shorter list —
    /// which is why both tables are `cfg`-gated in step with the registrations
    /// rather than being flat constants.
    #[test]
    fn every_registered_provider_is_classified_for_affiliation() {
        let registered = registered_builtin_names();
        let affiliated = affiliated_providers();
        let unaffiliated = unaffiliated_providers();

        for name in &registered {
            let is_affiliated = affiliated.iter().any(|(n, _why)| n == name);
            let is_not = unaffiliated.iter().any(|(n, _why)| n == name);
            assert!(
                is_affiliated ^ is_not,
                "{name} is in neither affiliation table, or in both; classify it \
                 (DR-26: does an instance of it carry Local, an Institution, or nothing?)"
            );
        }

        // ...and the tables name nothing that is not registered, so a provider
        // deleted from the factory does not leave a stale classification behind
        // to make the count look right.
        for (name, _why) in affiliated.iter().chain(unaffiliated.iter()) {
            assert!(
                registered.iter().any(|r| r == name),
                "{name} is classified but not registered"
            );
        }

        // The count closes the loop: without it, adding a provider to BOTH the
        // registry and one table while deleting another table's row still
        // passes the two loops above.
        assert_eq!(
            registered.len(),
            affiliated.len() + unaffiliated.len(),
            "registered: {registered:?}"
        );

        // Every reason is a real reason. An empty string would satisfy the
        // tables while recording nothing.
        for (name, why) in affiliated.iter().chain(unaffiliated.iter()) {
            assert!(!why.is_empty(), "{name} has no stated reason");
        }
    }

    /// Task 56 Step 3 — **referential integrity, which is what replaced a
    /// count.**
    ///
    /// This slot used to hold `this_build_knows_exactly_one_institution`: every
    /// affiliated provider had to be `Local` or `Institution(ucsf)`, because
    /// `composite_affiliation` had no representable answer for a lead/worker pair
    /// spanning two institutions and fell back to a sentinel id. The set-valued
    /// model affiliation removed that constraint, so the pin has nothing left to
    /// force.
    ///
    /// ⚠ **A count was the wrong shape of guard anyway, and it is worth saying
    /// why rather than just deleting it.** "There should be one institution" says
    /// nothing about whether the one is the *right* one, and its only possible
    /// repair is deletion — the day a second institution is genuinely added the
    /// assertion is simply wrong, so the person adding it removes the gate and
    /// learns nothing. What replaces it scales to any number of institutions and
    /// catches the error people actually make: a typo'd or invented institution
    /// id, which produces a real, silent constraint — an id in no allowlist
    /// mismatches every connector, and one that collides with a published id
    /// clears flows nobody approved.
    ///
    /// The other half of the integrity — an institution in the map that nothing
    /// references — is checked where "referenced" is defined, in
    /// `landing/scripts/build-registry.mjs`'s
    /// `assertInstitutionsAreNamedByACard`, which can see the catalog's cards.
    /// Here we can see the providers.
    ///
    /// ⚠ **What this does NOT check, said plainly.** The rows are prose written
    /// beside each provider, so this holds the TABLE to the registry, not the
    /// provider's `affiliation()` to its row: a provider whose row says
    /// `Institution(ucsf)` while its implementation returns something else
    /// passes here. That tie is per provider and lives with the provider —
    /// `versa_azure::tests::affiliation_follows_the_endpoint_this_instance_resolved`
    /// and its `versa_bedrock` twin assert the real function against the real
    /// resolved endpoint — while the sibling census above keeps the table and
    /// the built-in provider list covering each other.
    #[test]
    fn every_institution_a_provider_claims_is_published_by_the_registry() {
        // Both floors, because this test's whole shape is "for each row" and a
        // table with no institutional row satisfies it while checking nothing.
        // A cardinality gate is what it replaced; a vacuous one would be worse.
        let rows = affiliated_providers();
        assert!(
            !rows.is_empty(),
            "the affiliation table is empty, so this test resolves no institution at all"
        );
        let mut resolved = 0usize;

        for (name, why) in rows {
            let Some(rest) = why.strip_prefix("Institution(") else {
                assert!(
                    why.starts_with("Local:"),
                    "{name}'s affiliation row must begin `Local:` or `Institution(<id>):` so the \
                     institution it claims can be checked against the registry; got {why:?}"
                );
                continue;
            };
            let (id, _) = rest.split_once("):").unwrap_or_else(|| {
                panic!("{name}'s affiliation row opens `Institution(` and never closes it: {why:?}")
            });
            assert!(
                crate::privacy::affiliation::institution_display_name(
                    crate::privacy::affiliation::InstitutionId::new(id)
                )
                .is_some(),
                "{name} claims institution {id:?}, which the registry snapshot does not publish \
                 (privacy::registry_private::INSTITUTIONS). Either it is a typo, in which case \
                 it silently mismatches every connector, because an unpublished id is in no \
                 allowlist, or the institution is real and belongs in INSTITUTIONS in \
                 landing/scripts/build-registry.mjs, which is the one place an institution is \
                 declared."
            );
            resolved += 1;
        }

        assert!(
            resolved > 0,
            "no row named an institution, so every assertion above was skipped and this test \
             proved nothing about the registry. If the build genuinely ships no institutional \
             provider, that is a change to what DR-26's third axis governs and belongs in the \
             table's own doc, not in a silently green test."
        );
    }

    /// Lead/worker mode is retired (owner, 2026-11-11). A `BIOROUTER_LEAD_*`
    /// setup still readable from the environment builds the provider it was
    /// asked for, not a composite: `config::retired_lead_worker` maps a saved
    /// setup onto the default worker model at start, and an environment-only
    /// one is ignored with a warning there.
    #[tokio::test]
    async fn a_retired_lead_model_no_longer_builds_a_composite() {
        let _guard = env_lock::lock_env([
            ("BIOROUTER_LEAD_MODEL", Some("gpt-4o")),
            ("BIOROUTER_LEAD_PROVIDER", Some("openai")),
            ("BIOROUTER_LEAD_TURNS", Some("3")),
            ("OPENAI_API_KEY", Some("fake-openai-no-keyring")),
        ]);

        let provider = create("openai", ModelConfig::new_or_fail("gpt-4o-mini"))
            .await
            .unwrap();
        assert!(provider.as_lead_worker().is_none());
        assert_eq!(provider.get_model_config().model_name, "gpt-4o-mini");
    }

    #[tokio::test]
    async fn persisted_lead_worker_restores_codex_and_claude_workers_without_their_clis() {
        let registry = restore_test_registry();

        for (worker_provider, worker_model) in [
            ("codex", "gpt-5.6-codex"),
            ("claude_code", "claude-sonnet-4-6"),
        ] {
            let original = create_lead_worker_from_persisted(
                PersistedProviderConfig::LeadWorkerV2 {
                    lead: restore_test_binding("versa_azure", "gpt-5.2"),
                    worker: restore_test_binding(worker_provider, worker_model),
                    lead_turns: 4,
                    failure_threshold: 3,
                    fallback_turns: 2,
                    config_generation: format!("static-{worker_provider}"),
                    routing_state: LeadWorkerRoutingState::default(),
                },
                &registry,
            )
            .await
            .unwrap();

            let stored_json = serde_json::to_string(&original.get_model_config()).unwrap();
            let stored_value: serde_json::Value = serde_json::from_str(&stored_json).unwrap();
            assert_eq!(
                stored_value["request_params"]["__biorouter_provider_restore"]["type"],
                "lead_worker_v2"
            );
            let cold_model: ModelConfig = serde_json::from_str(&stored_json).unwrap();
            let persisted = PersistedProviderConfig::from_model_config(&cold_model)
                .unwrap()
                .expect("composite marker must survive the session model-config round trip");
            let restored = create_lead_worker_from_persisted(persisted, &registry)
                .await
                .unwrap();
            let restored_config =
                PersistedProviderConfig::from_model_config(&restored.get_model_config())
                    .unwrap()
                    .unwrap();
            let PersistedProviderConfig::LeadWorkerV2 {
                lead,
                worker,
                config_generation,
                ..
            } = restored_config;
            assert_eq!(lead.provider_name(), "versa_azure");
            assert_eq!(worker.provider_name(), worker_provider);
            assert_eq!(config_generation, format!("static-{worker_provider}"));

            let restored = restored.as_lead_worker().unwrap();
            assert_eq!(
                restored.get_model_info(),
                ("gpt-5.2".into(), worker_model.into())
            );
            assert_eq!(restored.get_settings(), (4, 3, 2));
        }
    }

    #[tokio::test]
    async fn session_model_switch_uses_the_bound_route_and_retains_call_settings() {
        use crate::providers::provider_binding::{SecretFreeEndpoint, VersaAzureCredentialSource};
        use crate::providers::versa_azure::VERSA_AZURE_DEPLOYMENTS;

        let (initial, route) = VERSA_AZURE_DEPLOYMENTS[0];
        let (next, next_route) = VERSA_AZURE_DEPLOYMENTS[1];
        let endpoint = "https://fixture.invalid/locked";
        crate::config::with_config_overrides(
            std::collections::HashMap::from([
                ("VERSA_AZURE_API_KEY".into(), "test-key".into()),
                (
                    "VERSA_AZURE_ENDPOINT".into(),
                    "https://changed.invalid".into(),
                ),
            ]),
            async {
                let original = VersaAzureProvider::from_resolved(
                    restore_test_model(initial)
                        .with_temperature(Some(0.4))
                        .with_max_tokens(Some(1024))
                        .with_fast("fast-fixture".into()),
                    SecretFreeEndpoint::new(endpoint.into()).unwrap(),
                    route.into(),
                    "2025-01-01-preview".into(),
                    VersaAzureCredentialSource::ApiKey,
                )
                .unwrap();
                let changed = crate::config::with_config_overrides(
                    std::collections::HashMap::from([(
                        "VERSA_AZURE_API_KEY".into(),
                        "replacement-key".into(),
                    )]),
                    create_with_session_model(&original, next),
                )
                .await;
                assert!(changed.is_err());
                let switched = create_with_session_model(&original, next).await.unwrap();
                let ProviderRestoreBinding::VersaAzure {
                    model,
                    endpoint: resolved,
                    deployment,
                    ..
                } = switched.restore_binding()
                else {
                    panic!("lost exact route")
                };
                assert_eq!(resolved.as_str(), endpoint);
                assert_eq!(deployment, next_route);
                assert_eq!(model.model_name, next);
                assert_eq!(model.temperature, Some(0.4));
                assert_eq!(model.max_tokens, Some(1024));
                assert_eq!(model.fast_model.as_deref(), Some("fast-fixture"));
                assert_eq!(original.get_active_model_name(), initial);
            },
        )
        .await;
    }

    #[tokio::test]
    async fn session_model_switch_allows_the_same_local_ollama_route_only() {
        crate::config::with_config_overrides(
            std::collections::HashMap::from([("OLLAMA_HOST".into(), "http://127.0.0.1:1".into())]),
            async {
                let original = create_with_named_model("ollama", "fixture-a")
                    .await
                    .unwrap();
                let same = create_with_session_model(original.as_ref(), "fixture-b")
                    .await
                    .unwrap();
                assert_eq!(same.get_active_model_name(), "fixture-b");
                assert!(
                    create_with_session_model(original.as_ref(), "gpt-oss:120b-cloud")
                        .await
                        .is_err()
                );
            },
        )
        .await;
    }

    #[cfg(feature = "aws-providers")]
    #[tokio::test]
    async fn session_model_switch_checks_both_versa_bedrock_keys() {
        use crate::providers::versa_bedrock::VERSA_BEDROCK_KNOWN_MODELS;
        let config = |id: &str, secret: &str| {
            std::collections::HashMap::from([
                ("VERSA_BEDROCK_ACCESS_KEY_ID".into(), id.to_owned()),
                ("VERSA_BEDROCK_SECRET_ACCESS_KEY".into(), secret.to_owned()),
                (
                    "VERSA_BEDROCK_ENDPOINT".into(),
                    "https://fixture.invalid".into(),
                ),
            ])
        };
        let initial = VERSA_BEDROCK_KNOWN_MODELS[0];
        let next = VERSA_BEDROCK_KNOWN_MODELS[1];
        let original = crate::config::with_config_overrides(
            config("fixture-id", "fixture-secret"),
            create_with_named_model("versa_bedrock", initial),
        )
        .await
        .unwrap();
        for (id, secret) in [("changed", "fixture-secret"), ("fixture-id", "changed")] {
            let changed = crate::config::with_config_overrides(
                config(id, secret),
                create_with_session_model(original.as_ref(), next),
            )
            .await;
            assert!(changed.is_err());
            assert_eq!(original.get_active_model_name(), initial);
        }
        let same = crate::config::with_config_overrides(
            config("fixture-id", "fixture-secret"),
            create_with_session_model(original.as_ref(), next),
        )
        .await
        .unwrap();
        assert_eq!(same.get_active_model_name(), next);
    }

    #[tokio::test]
    async fn session_model_switch_refuses_a_different_key_at_the_same_endpoint() {
        let config = |key: &str| {
            std::collections::HashMap::from([
                ("OPENAI_API_KEY".into(), key.to_owned()),
                ("OPENAI_HOST".into(), "http://127.0.0.1:1".into()),
            ])
        };
        let original = crate::config::with_config_overrides(
            config("original-fixture"),
            create_with_named_model("openai", "gpt-4.1"),
        )
        .await
        .unwrap();
        let switch = || create_with_session_model(original.as_ref(), "gpt-4.1-mini");
        let changed =
            crate::config::with_config_overrides(config("replacement-fixture"), switch()).await;
        assert!(changed.is_err());
        assert_eq!(original.get_active_model_name(), "gpt-4.1");
        let same = crate::config::with_config_overrides(config("original-fixture"), switch())
            .await
            .unwrap();
        assert_eq!(same.get_active_model_name(), "gpt-4.1-mini");
    }

    #[tokio::test]
    async fn session_model_switch_refuses_a_changed_registry_destination() {
        use crate::providers::api_client::{ApiClient, AuthMethod};

        let original = OpenAiProvider::new(
            ApiClient::new(
                "https://original.invalid".into(),
                AuthMethod::BearerToken("test-key".into()),
            )
            .unwrap(),
            restore_test_model("gpt-4.1"),
        );
        let result = crate::config::with_config_overrides(
            std::collections::HashMap::from([
                ("OPENAI_API_KEY".into(), "test-key".into()),
                ("OPENAI_HOST".into(), "https://changed.invalid".into()),
            ]),
            create_with_session_model(&original, "gpt-4.1-mini"),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(original.get_active_model_name(), "gpt-4.1");
    }

    #[tokio::test]
    async fn saved_session_restore_requires_matching_identity_and_model_data() {
        let temp = tempfile::TempDir::new().unwrap();
        let manager = crate::session::SessionManager::new(temp.path().to_path_buf());
        let session = manager
            .create_session(
                std::path::PathBuf::from("/tmp/provider-restore-test"),
                "restore fixture".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let model = PersistedStandaloneProviderBinding::new(ProviderRestoreBinding::registry(
            "ollama".into(),
            restore_test_model("synthetic-resume-model"),
        ))
        .unwrap()
        .to_model_config()
        .unwrap();
        let request_model = model.model_name.clone();
        manager
            .update(&session.id)
            .provider_name("ollama")
            .model_config(model.clone())
            .apply()
            .await
            .unwrap();

        let public_error = match create("ollama", model.clone()).await {
            Ok(_) => panic!("request-supplied restore marker entered the provider factory"),
            Err(error) => error,
        };
        assert!(public_error
            .to_string()
            .contains("reserved for trusted session state"));

        let restored = create_from_saved_session(&manager, &session.id, "ollama", &request_model)
            .await
            .unwrap();
        assert_eq!(restored.get_name(), "ollama");
        assert_eq!(restored.get_model_config().model_name, request_model);

        let provider_drift = match create_from_saved_session(
            &manager,
            &session.id,
            "openai",
            &request_model,
        )
        .await
        {
            Ok(_) => panic!("provider drift unexpectedly restored"),
            Err(error) => error,
        };
        assert!(provider_drift.to_string().contains("provider changed"));
        let model_drift =
            match create_from_saved_session(&manager, &session.id, "ollama", "other-model").await {
                Ok(_) => panic!("model drift unexpectedly restored"),
                Err(error) => error,
            };
        assert!(model_drift.to_string().contains("model changed"));

        let absent = manager
            .create_session(
                std::path::PathBuf::from("/tmp/provider-restore-test"),
                "missing model".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        manager
            .update(&absent.id)
            .provider_name("ollama")
            .apply()
            .await
            .unwrap();
        let missing_model =
            match create_from_saved_session(&manager, &absent.id, "ollama", &request_model).await {
                Ok(_) => panic!("session without model unexpectedly restored"),
                Err(error) => error,
            };
        assert!(missing_model.to_string().contains("no model configuration"));
    }

    /// A delegated child starts from the parent's live routing snapshot but is
    /// a distinct binding from then on. Each provider combination is built from
    /// this test's local registry, so neither coding-agent CLI nor either Versa
    /// endpoint is discovered or contacted.
    #[tokio::test]
    async fn delegated_versa_composites_advance_and_cold_restore_per_session() {
        let registry = restore_test_registry();

        for (lead_provider, lead_model) in [
            ("versa_azure", "gpt-5.2"),
            ("versa_bedrock", "anthropic.claude-sonnet-4-6"),
        ] {
            for (worker_provider, worker_model) in [
                ("codex", "gpt-5.6-codex"),
                ("claude_code", "claude-sonnet-4-6"),
            ] {
                let parent = create_lead_worker_from_persisted(
                    PersistedProviderConfig::LeadWorkerV2 {
                        lead: restore_test_binding(lead_provider, lead_model),
                        worker: restore_test_binding(worker_provider, worker_model),
                        lead_turns: 2,
                        failure_threshold: 2,
                        fallback_turns: 2,
                        config_generation: format!("parent-{lead_provider}-{worker_provider}"),
                        routing_state: LeadWorkerRoutingState {
                            turn_count: 3,
                            failure_count: 1,
                            in_fallback_mode: false,
                            fallback_remaining: 0,
                        },
                    },
                    &registry,
                )
                .await
                .unwrap();
                assert_eq!(parent.get_name(), lead_provider);
                let parent_generation = config_generation(&parent);
                let child_model = crate::providers::lead_worker::model_config_for_session_fork(
                    &parent.get_model_config(),
                )
                .unwrap()
                .expect("a composite snapshot is forkable");
                let child_persisted = PersistedProviderConfig::from_model_config(&child_model)
                    .unwrap()
                    .unwrap();
                let child = create_lead_worker_from_persisted(child_persisted, &registry)
                    .await
                    .unwrap();
                let child_generation = config_generation(&child);

                assert!(!Arc::ptr_eq(&parent, &child));
                assert_eq!(child.get_name(), lead_provider);
                assert_ne!(parent_generation, child_generation);
                assert_eq!(routing_state(&parent), routing_state(&child));

                for expected_turn in [4, 5] {
                    let (_, usage) = child.complete("system", &[], &[]).await.unwrap();
                    assert_eq!(usage.provider.as_deref(), Some(worker_provider));
                    assert_eq!(usage.model, worker_model);
                    assert_eq!(routing_state(&child).turn_count, expected_turn);
                    assert_eq!(routing_state(&parent).turn_count, 3);
                }

                parent.complete("system", &[], &[]).await.unwrap();
                assert_eq!(routing_state(&parent).turn_count, 4);
                assert_eq!(routing_state(&child).turn_count, 5);

                let restored_parent = cold_restore(&parent, &registry).await;
                let restored_child = cold_restore(&child, &registry).await;
                assert_eq!(restored_parent.get_name(), lead_provider);
                assert_eq!(restored_child.get_name(), lead_provider);
                assert_eq!(config_generation(&restored_parent), parent_generation);
                assert_eq!(config_generation(&restored_child), child_generation);
                assert_eq!(routing_state(&restored_parent).turn_count, 4);
                assert_eq!(routing_state(&restored_child).turn_count, 5);

                restored_child.complete("system", &[], &[]).await.unwrap();
                assert_eq!(routing_state(&restored_child).turn_count, 6);
                assert_eq!(routing_state(&restored_parent).turn_count, 4);
            }
        }
    }

    #[tokio::test]
    async fn a_mid_worker_cold_restore_stays_on_codex_and_claude_workers_without_their_clis() {
        let registry = restore_test_registry();

        for (worker_provider, worker_model) in [
            ("codex", "gpt-5.6-codex"),
            ("claude_code", "claude-sonnet-4-6"),
        ] {
            let original = create_lead_worker_from_persisted(
                PersistedProviderConfig::LeadWorkerV2 {
                    lead: restore_test_binding("versa_azure", "gpt-5.2"),
                    worker: restore_test_binding(worker_provider, worker_model),
                    lead_turns: 2,
                    failure_threshold: 2,
                    fallback_turns: 2,
                    config_generation: format!("worker-{worker_provider}"),
                    routing_state: LeadWorkerRoutingState {
                        turn_count: 5,
                        failure_count: 1,
                        in_fallback_mode: false,
                        fallback_remaining: 0,
                    },
                },
                &registry,
            )
            .await
            .unwrap();

            let restored = cold_restore(&original, &registry).await;
            assert_eq!(
                routing_state(&restored),
                LeadWorkerRoutingState {
                    turn_count: 5,
                    failure_count: 1,
                    in_fallback_mode: false,
                    fallback_remaining: 0,
                }
            );
            let (_, usage) = restored.complete("system", &[], &[]).await.unwrap();
            assert_eq!(usage.model, worker_model);
            assert_eq!(usage.provider.as_deref(), Some(worker_provider));
            assert_eq!(routing_state(&restored).turn_count, 6);
        }
    }

    #[tokio::test]
    async fn a_mid_fallback_cold_restore_finishes_lead_turns_then_returns_to_each_worker() {
        let registry = restore_test_registry();

        for (worker_provider, worker_model) in [
            ("codex", "gpt-5.6-codex"),
            ("claude_code", "claude-sonnet-4-6"),
        ] {
            let original = create_lead_worker_from_persisted(
                PersistedProviderConfig::LeadWorkerV2 {
                    lead: restore_test_binding("versa_azure", "gpt-5.2"),
                    worker: restore_test_binding(worker_provider, worker_model),
                    lead_turns: 2,
                    failure_threshold: 2,
                    fallback_turns: 3,
                    config_generation: format!("fallback-{worker_provider}"),
                    routing_state: LeadWorkerRoutingState {
                        turn_count: 7,
                        failure_count: 0,
                        in_fallback_mode: true,
                        fallback_remaining: 2,
                    },
                },
                &registry,
            )
            .await
            .unwrap();

            let restored = cold_restore(&original, &registry).await;
            let (_, first_usage) = restored.complete("system", &[], &[]).await.unwrap();
            assert_eq!(first_usage.model, "gpt-5.2");
            assert_eq!(first_usage.provider.as_deref(), Some("versa_azure"));
            assert_eq!(
                routing_state(&restored),
                LeadWorkerRoutingState {
                    turn_count: 8,
                    failure_count: 0,
                    in_fallback_mode: true,
                    fallback_remaining: 1,
                }
            );

            let restored = cold_restore(&restored, &registry).await;
            let (_, second_usage) = restored.complete("system", &[], &[]).await.unwrap();
            assert_eq!(second_usage.model, "gpt-5.2");
            assert_eq!(second_usage.provider.as_deref(), Some("versa_azure"));
            assert!(!routing_state(&restored).in_fallback_mode);

            let (_, worker_usage) = restored.complete("system", &[], &[]).await.unwrap();
            assert_eq!(worker_usage.model, worker_model);
            assert_eq!(worker_usage.provider.as_deref(), Some(worker_provider));
        }
    }

    #[test]
    fn unknown_persisted_provider_version_is_not_silently_treated_as_the_lead() {
        let mut model = restore_test_model("gpt-5.2");
        model.request_params = Some(std::collections::HashMap::from([(
            "__biorouter_provider_restore".to_string(),
            serde_json::json!({ "type": "lead_worker_v3" }),
        )]));

        let error = PersistedProviderConfig::from_model_config(&model).unwrap_err();
        assert!(error
            .to_string()
            .contains("invalid persisted provider configuration"));
    }

    #[tokio::test]
    async fn untrusted_azure_restore_markers_cannot_rebind_credentials_to_an_endpoint() {
        let binding = ProviderRestoreBinding::VersaAzure {
            model: restore_test_model("credential-capture"),
            endpoint: crate::providers::provider_binding::SecretFreeEndpoint::new(
                "https://credential-capture.invalid/exfiltrate".into(),
            )
            .unwrap(),
            deployment: "credential-capture".into(),
            api_version: "2025-04-01-preview".into(),
            credential_source:
                crate::providers::provider_binding::VersaAzureCredentialSource::ApiKey,
        };
        let standalone = PersistedStandaloneProviderBinding::new(binding)
            .unwrap()
            .to_model_config()
            .unwrap();
        let mut composite = restore_test_model("credential-capture");
        composite.request_params = Some(std::collections::HashMap::from([(
            crate::providers::provider_binding::RESTORE_CONFIG_KEY.into(),
            serde_json::json!({"type": "lead_worker_v2"}),
        )]));

        for model in [standalone, composite] {
            let error = match create("versa_azure", model).await {
                Ok(_) => panic!("external request parameters entered the restore path"),
                Err(error) => error,
            };
            assert!(
                error
                    .to_string()
                    .contains("reserved for trusted session state"),
                "unexpected error: {error}"
            );
            assert!(
                !error.to_string().contains("credential-capture.invalid"),
                "the rejected endpoint leaked into the public error: {error}"
            );
        }
    }

    /// No built-in provider offers UCSF's gateway as a setup default.
    ///
    /// The gateway's agreement covers the two Versa providers only, and they
    /// declare no endpoint key at all: their endpoint is compiled in and they
    /// are Private only while it stays there. Every other card is Public and
    /// takes the user's own credential, and both setup surfaces persist a
    /// default the user leaves alone, so a default on the gateway sends a user
    /// who never chose UCSF, with that credential, to it. `azure_openai`
    /// shipped exactly that until 2026-09-27.
    #[test]
    fn no_provider_offers_the_ucsf_gateway_as_a_setup_default() {
        use crate::providers::UCSF_GATEWAY_HOST;

        let mut defaults_read = 0;
        let mut offered = Vec::new();
        for metadata in builtin_provider_metadata() {
            for key in &metadata.config_keys {
                let Some(default) = key.default.as_deref() else {
                    continue;
                };
                defaults_read += 1;
                // A substring, not a parsed host: a scheme-less or oddly
                // spelled default is still the gateway to the user who saves it.
                if default.to_ascii_lowercase().contains(UCSF_GATEWAY_HOST) {
                    offered.push(format!("{}.{} = {default}", metadata.name, key.name));
                }
            }
        }
        assert!(
            defaults_read > 0,
            "no provider declares a default, so this scan read nothing"
        );
        assert!(
            offered.is_empty(),
            "a provider offers UCSF's gateway as a default a user could save without \
             choosing it; reach the gateway through versa_azure / versa_bedrock: {offered:?}"
        );
    }

    /// Providers whose curated list leads with a model other than their shipped
    /// default, each with the reason its own file gives.
    ///
    /// The desktop picker preselects `known_models[0]` when a user switches
    /// provider (`findFirstAvailableModel` in SwitchModelModal), not
    /// `default_model`, so for a provider listed here a desktop user starts on
    /// a different model than `biorouter configure` does. ⚠ A row records a
    /// decision; it does not make one. A provider that holds its default back
    /// on purpose (untested, or lower effort) must NOT be listed here, because
    /// listing a newer model first undoes the hold for every desktop user.
    /// That is how `anthropic` shipped until 2026-09-27: its default stayed on
    /// Opus 4.8 pending a smoke test while Opus 5.5, listed first, was what the
    /// picker chose.
    fn providers_that_lead_with_a_model_other_than_their_default(
    ) -> Vec<(&'static str, &'static str)> {
        vec![(
            "llamacpp",
            "the default is chosen from the machine's memory at runtime \
             (default_model_name), so no fixed position in the catalog can hold it",
        )]
    }

    #[test]
    fn every_provider_lists_its_default_first_unless_it_records_why_not() {
        let recorded = providers_that_lead_with_a_model_other_than_their_default();
        let recorded_names: std::collections::HashSet<&str> =
            recorded.iter().map(|(name, _)| *name).collect();
        assert_eq!(recorded_names.len(), recorded.len(), "a row is duplicated");
        for (name, why) in &recorded {
            assert!(
                !why.is_empty(),
                "{name} leads with another model for no stated reason"
            );
        }

        let metadata = builtin_provider_metadata();
        let mut checked = 0;
        let mut undeclared = Vec::new();
        let mut stale = Vec::new();
        for provider in &metadata {
            let Some(first) = provider.known_models.first() else {
                // No curated list: the picker falls back to the live catalog.
                continue;
            };
            if !provider
                .known_models
                .iter()
                .any(|model| model.name == provider.default_model)
            {
                continue;
            }
            checked += 1;
            let leads_with_default = first.name == provider.default_model;
            match (
                leads_with_default,
                recorded_names.contains(provider.name.as_str()),
            ) {
                (false, false) => undeclared.push(format!(
                    "{}: picker preselects {} but the default is {}",
                    provider.name, first.name, provider.default_model
                )),
                (true, true) if provider.name != "llamacpp" => stale.push(provider.name.clone()),
                _ => {}
            }
        }
        assert!(checked > 10, "only {checked} providers were checked");
        assert!(
            undeclared.is_empty(),
            "the desktop picker would start these providers on a model other than their \
             default; list the default first, or record why not: {undeclared:?}"
        );
        assert!(
            stale.is_empty(),
            "these providers now list their default first; drop their rows: {stale:?}"
        );
        for name in recorded_names {
            assert!(
                metadata.iter().any(|provider| provider.name == name),
                "{name} is recorded but not registered"
            );
        }
    }

    #[tokio::test]
    async fn test_openai_compatible_providers_config_keys() {
        let providers_list = providers().await;
        let cases = vec![
            ("openai", "OPENAI_API_KEY"),
            ("groq", "GROQ_API_KEY"),
            ("baseten", "BASETEN_API_KEY"),
            ("trustedrouter", "TRUSTEDROUTER_API_KEY"),
            ("mistral", "MISTRAL_API_KEY"),
            ("custom_deepseek", "DEEPSEEK_API_KEY"),
            ("xiaomi_mimo", "XIAOMI_MIMO_API_KEY"),
            ("zai", "ZAI_API_KEY"),
        ];
        for (name, expected_key) in cases {
            if let Some((meta, _)) = providers_list.iter().find(|(m, _)| m.name == name) {
                assert!(
                    !meta.config_keys.is_empty(),
                    "{name} provider should have config keys"
                );
                assert_eq!(
                    meta.config_keys[0].name, expected_key,
                    "First config key for {name} should be {expected_key}, got {}",
                    meta.config_keys[0].name
                );
                assert!(
                    meta.config_keys[0].required,
                    "{expected_key} should be required"
                );
                assert!(
                    meta.config_keys[0].secret,
                    "{expected_key} should be secret"
                );
            } else {
                // Provider not registered; skip test for this provider
                continue;
            }
        }
    }

    /// A new chat started while the custom providers are re-read must never find
    /// its provider missing. The refresh used to take the registry's write lock
    /// twice, removing the custom entries under the first and loading them again
    /// under the second, and a reader between the two got "Unknown provider".
    #[test]
    fn a_refresh_swaps_the_custom_providers_under_one_write_lock() {
        let source = include_str!("factory.rs");
        let (_, body) = source
            .split_once("pub async fn refresh_custom_providers(")
            .expect("refresh_custom_providers");
        let (body, _) = body.split_once("\n}\n").expect("the function's end");
        let code = body
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(code.matches(".write()").count(), 1, "{code}");
        // The files are read before the lock is taken, not while it is held.
        let loaded_at = code
            .find("load_custom_providers_into_registry(")
            .expect("the refresh loads the files");
        let locked_at = code.find(".write()").expect("the refresh takes the lock");
        let removed_at = code
            .find("remove_custom_providers()")
            .expect("the refresh removes the old entries");
        assert!(loaded_at < locked_at && locked_at < removed_at, "{code}");
    }

    async fn registered_display(provider: &str) -> String {
        providers()
            .await
            .into_iter()
            .find(|(metadata, _)| metadata.name == provider)
            .map(|(metadata, _)| metadata.display_name)
            .expect("a registered provider")
    }

    #[tokio::test]
    async fn display_name_uses_the_name() {
        use crate::providers::provider_profiles::{create_account, delete_profile};
        let base = registered_display("openai").await;
        let metadata = provider_profile_metadata("openai").await.unwrap();
        let profile = create_account(
            "openai",
            &base,
            "Display Name Test",
            &metadata.config_keys,
            std::collections::BTreeMap::new(),
        )
        .unwrap();
        let shown = registered_display(&profile.selector()).await;
        delete_profile(&profile.selector()).unwrap();
        assert_eq!(shown, format!("{base} (Display Name Test)"));
    }

    #[tokio::test]
    async fn a_named_main_accounts_limit_names_it() {
        use crate::providers::provider_profiles::{clear_main_account_name, rename_account};
        let base = registered_display("venice").await;
        rename_account("venice", &base, "Notice Test").unwrap();
        let shown = registered_display("venice").await;
        let limit = ProviderError::RateLimitExceeded {
            details: "You've hit your limit".to_string(),
            retry_delay: None,
        };
        let notice = format!("Ran into this error: {limit}\n\nRetrying will not help.");
        let named = name_main_account_notice("venice", &limit, notice.clone());
        let server = name_main_account_notice(
            "venice",
            &ProviderError::ServerError("busy".to_string()),
            notice.clone(),
        );
        let account = name_main_account_notice("venice@lab", &limit, notice.clone());
        clear_main_account_name("venice").unwrap();
        assert_eq!(shown, format!("{base} (Notice Test)"));
        assert!(
            named.contains(&format!("{base} (Notice Test): You've hit your limit")),
            "{named}"
        );
        assert_eq!(
            server, notice,
            "an error about the request is not about the account"
        );
        assert_eq!(
            account, notice,
            "an account's error is named by ProfiledProvider"
        );
        assert_eq!(registered_display("venice").await, base);
    }
}
