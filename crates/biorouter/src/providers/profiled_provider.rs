use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::Tool;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::base::{
    LeadWorkerProviderTrait, MessageStream, Provider, ProviderMetadata, ProviderSteerReceiver,
    ProviderUsage,
};
use super::errors::ProviderError;
use super::provider_binding::ProviderRestoreBinding;
use super::provider_profiles::ProviderProfile;
use super::retry::RetryConfig;
use crate::conversation::{message::Message, Conversation};
use crate::model::ModelConfig;
use crate::privacy::{affiliation::ModelAffiliation, decision_axes::LoweredBy, ProviderTier};

/// Keeps the selected account in the session identity while the adapter remains
/// the authority on capabilities, privacy, and the resolved destination.
pub(super) struct ProfiledProvider {
    inner: Arc<dyn Provider>,
    selector: String,
    profile_id: Uuid,
    settings_digest: String,
}

impl ProfiledProvider {
    pub(super) fn new(inner: Arc<dyn Provider>, profile: &ProviderProfile) -> Self {
        Self {
            inner,
            selector: profile.selector(),
            profile_id: profile.id,
            settings_digest: settings_digest(profile),
        }
    }
}

pub(super) fn settings_digest(profile: &ProviderProfile) -> String {
    let mut digest = Sha256::new();
    for (key, value) in &profile.settings {
        for part in [key, value] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
    }
    format!("{:x}", digest.finalize())
}

pub(super) fn destination_digest(provider: &dyn Provider) -> Option<String> {
    provider
        .computer_use_destination_identity()
        .or_else(|| provider.computer_use_destination())
        .map(|value| format!("{:x}", Sha256::digest(value.as_bytes())))
}

#[async_trait]
impl Provider for ProfiledProvider {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        &self.selector
    }

    fn computer_use_destination(&self) -> Option<String> {
        self.inner.computer_use_destination()
    }

    fn computer_use_destination_identity(&self) -> Option<String> {
        self.inner.computer_use_destination_identity()
    }

    fn restore_binding(&self) -> ProviderRestoreBinding {
        ProviderRestoreBinding::Profile {
            selector: self.selector.clone(),
            profile_id: self.profile_id,
            settings_digest: self.settings_digest.clone(),
            destination_digest: destination_digest(self.inner.as_ref()),
            provider: Box::new(self.inner.restore_binding()),
        }
    }

    fn tier(&self) -> ProviderTier {
        self.inner.tier()
    }

    fn affiliation(&self) -> Option<ModelAffiliation> {
        self.inner.affiliation()
    }

    fn decision_bound_inner(&self) -> Option<Arc<dyn Provider>> {
        self.inner.decision_bound_inner()
    }

    fn decision_lowered_by(&self) -> Option<&LoweredBy> {
        self.inner.decision_lowered_by()
    }

    fn uses_tool_bridge(&self) -> bool {
        self.inner.uses_tool_bridge()
    }

    fn uses_tool_bridge_for_tool_surface(&self) -> bool {
        self.inner.uses_tool_bridge_for_tool_surface()
    }

    fn reads_chat_template_tokens_from_text(&self) -> bool {
        self.inner.reads_chat_template_tokens_from_text()
    }

    async fn complete_with_model(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.inner
            .complete_with_model(model_config, system, messages, tools)
            .await
    }

    async fn complete(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.inner.complete(system, messages, tools).await
    }

    async fn complete_fast(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.inner.complete_fast(system, messages, tools).await
    }

    fn get_model_config(&self) -> ModelConfig {
        self.inner.get_model_config()
    }

    fn retry_config(&self) -> RetryConfig {
        self.inner.retry_config()
    }

    async fn validate_readiness(&self) -> Result<(), ProviderError> {
        self.inner.validate_readiness().await
    }

    async fn fetch_supported_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        self.inner.fetch_supported_models().await
    }

    async fn check_credentials(&self) -> Result<(), ProviderError> {
        self.inner.check_credentials().await
    }

    async fn model_catalogue(
        &self,
    ) -> Result<Option<super::coding_agent::catalog::CatalogRead>, ProviderError> {
        self.inner.model_catalogue().await
    }

    async fn fetch_recommended_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        self.inner.fetch_recommended_models().await
    }

    async fn map_to_canonical_model(
        &self,
        provider_model: &str,
    ) -> Result<Option<String>, ProviderError> {
        self.inner.map_to_canonical_model(provider_model).await
    }

    fn supports_embeddings(&self) -> bool {
        self.inner.supports_embeddings()
    }

    async fn supports_cache_control(&self) -> bool {
        self.inner.supports_cache_control().await
    }

    async fn create_embeddings(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>, ProviderError> {
        self.inner.create_embeddings(texts).await
    }

    fn as_lead_worker(&self) -> Option<&dyn LeadWorkerProviderTrait> {
        self.inner.as_lead_worker()
    }

    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        self.inner.stream(system, messages, tools).await
    }

    async fn stream_with_steering(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
        steering: ProviderSteerReceiver,
    ) -> Result<MessageStream, ProviderError> {
        self.inner
            .stream_with_steering(system, messages, tools, steering)
            .await
    }

    fn supports_streaming(&self) -> bool {
        self.inner.supports_streaming()
    }

    fn supports_live_steering(&self) -> bool {
        self.inner.supports_live_steering()
    }

    fn supports_restart_steering(&self) -> bool {
        self.inner.supports_restart_steering()
    }

    fn supports_tool_calls(&self) -> bool {
        self.inner.supports_tool_calls()
    }

    fn get_active_model_name(&self) -> String {
        self.inner.get_active_model_name()
    }

    fn get_initial_user_messages(&self, messages: &Conversation) -> Vec<String> {
        self.inner.get_initial_user_messages(messages)
    }

    async fn generate_session_name(
        &self,
        messages: &Conversation,
    ) -> Result<String, ProviderError> {
        self.inner.generate_session_name(messages).await
    }

    fn create_session_name_prompt(&self, context: &[String]) -> String {
        self.inner.create_session_name_prompt(context)
    }

    async fn configure_oauth(&self) -> Result<(), ProviderError> {
        self.inner.configure_oauth().await
    }
}
