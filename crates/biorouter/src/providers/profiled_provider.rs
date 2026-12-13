use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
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
    /// "Claude Code (Lab)": what an error that is about this account names it by.
    display_name: String,
}

impl ProfiledProvider {
    /// `provider_display` is the provider's own display name; the account's name (else its
    /// slug) is read from the stored names, outside the settings digest, so a rename never
    /// fails a restore.
    pub(super) fn new(
        inner: Arc<dyn Provider>,
        profile: &ProviderProfile,
        provider_display: &str,
    ) -> Self {
        let label = super::provider_profiles::account_names().label(profile);
        Self {
            inner,
            selector: profile.selector(),
            profile_id: profile.id,
            settings_digest: settings_digest(profile),
            display_name: super::provider_profiles::account_display_name(provider_display, &label),
        }
    }

    fn name_error(&self, error: ProviderError) -> ProviderError {
        name_provider_error(&self.display_name, error)
    }

    fn name_stream(&self, stream: MessageStream) -> MessageStream {
        let display_name = self.display_name.clone();
        Box::pin(
            stream.map(move |item| item.map_err(|error| name_provider_error(&display_name, error))),
        )
    }
}

/// `details` led by the account it is about, once: "Claude Code (Lab): You've hit your limit".
pub(super) fn named_details(display_name: &str, details: &str) -> String {
    let lead = format!("{display_name}: ");
    if details.starts_with(&lead) {
        details.to_string()
    } else {
        format!("{lead}{details}")
    }
}

/// A rate limit or a refused sign-in names the account it is about, so with two accounts of
/// one provider the person can tell which one hit its limit. Other errors are about the
/// request, not the account, and pass unchanged.
pub(super) fn name_provider_error(display_name: &str, error: ProviderError) -> ProviderError {
    match error {
        ProviderError::Authentication(details) => {
            ProviderError::Authentication(named_details(display_name, &details))
        }
        ProviderError::RateLimitExceeded {
            details,
            retry_delay,
        } => ProviderError::RateLimitExceeded {
            details: named_details(display_name, &details),
            retry_delay,
        },
        other => other,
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

    fn session_account(&self) -> Option<super::api_client::SessionAccount<'_>> {
        self.inner.session_account()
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
            .map_err(|error| self.name_error(error))
    }

    async fn complete(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.inner
            .complete(system, messages, tools)
            .await
            .map_err(|error| self.name_error(error))
    }

    async fn complete_fast(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.inner
            .complete_fast(system, messages, tools)
            .await
            .map_err(|error| self.name_error(error))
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
        match self.inner.stream(system, messages, tools).await {
            Ok(stream) => Ok(self.name_stream(stream)),
            Err(error) => Err(self.name_error(error)),
        }
    }

    async fn stream_with_steering(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
        steering: ProviderSteerReceiver,
    ) -> Result<MessageStream, ProviderError> {
        match self
            .inner
            .stream_with_steering(system, messages, tools, steering)
            .await
        {
            Ok(stream) => Ok(self.name_stream(stream)),
            Err(error) => Err(self.name_error(error)),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A provider that refuses every request, blocking and streamed, the way a vendor does when
    /// the account is out of its limit or signed out.
    struct Refusing {
        model: ModelConfig,
        rate_limit: bool,
    }

    impl Refusing {
        fn error(&self) -> ProviderError {
            if self.rate_limit {
                ProviderError::RateLimitExceeded {
                    details: "You've hit your limit".to_string(),
                    retry_delay: None,
                }
            } else {
                ProviderError::Authentication("Not signed in".to_string())
            }
        }
    }

    #[async_trait]
    impl Provider for Refusing {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::empty()
        }

        fn get_name(&self) -> &str {
            "claude_code"
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            Err(self.error())
        }

        fn get_model_config(&self) -> ModelConfig {
            self.model.clone()
        }

        async fn stream(
            &self,
            _system: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> Result<MessageStream, ProviderError> {
            Ok(Box::pin(futures::stream::iter(vec![Err(self.error())])))
        }
    }

    fn details(error: ProviderError) -> String {
        match error {
            ProviderError::Authentication(details)
            | ProviderError::RateLimitExceeded { details, .. } => details,
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn fixed_provider_resume_rejects_a_new_key_under_the_same_profile() {
        use crate::agents::{Agent, AgentConfig};
        use crate::config::{permission::PermissionManager, BioRouterMode};
        use crate::providers::api_client::{ApiClient, AuthMethod};
        use crate::providers::openai::OpenAiProvider;
        use crate::session::{session_manager::FixedProviderHost, SessionManager, SessionType};
        let profile = ProviderProfile {
            provider: "openai".into(),
            alias: "lab".into(),
            id: Uuid::new_v4(),
            settings: BTreeMap::new(),
            configured_secrets: BTreeSet::new(),
        };
        let build = |key: &str| {
            let client = ApiClient::new(
                "http://127.0.0.1:1".into(),
                AuthMethod::BearerToken(key.into()),
            )
            .unwrap();
            let inner = Arc::new(OpenAiProvider::new(
                client,
                ModelConfig::new_or_fail("gpt-4.1"),
            ));
            FixedProviderHost::new(Arc::new(ProfiledProvider::new(inner, &profile, "OpenAI")))
        };
        let original = build("first-key");
        let replacement = build("other-key");
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(SessionManager::new(dir.path().into()));
        let agent = Agent::with_config(AgentConfig::new(
            manager.clone(),
            Arc::new(PermissionManager::new(dir.path().into())),
            None,
            BioRouterMode::Auto,
        ));
        let chat = manager
            .create_session(dir.path().into(), "fixed".into(), SessionType::User)
            .await
            .unwrap();
        let incarnation = manager
            .session_incarnation(&chat.id)
            .await
            .unwrap()
            .unwrap();
        agent
            .bind_fixed_provider(&original, &chat, incarnation)
            .await
            .unwrap();
        let saved = manager
            .session_for_fixed_provider(&chat.id, incarnation, false, &original)
            .await
            .unwrap()
            .unwrap();
        assert!(saved
            .matches_provider(replacement.instance.as_ref())
            .unwrap());
        assert!(manager
            .session_for_fixed_provider(&chat.id, incarnation, false, &replacement)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn profiled_errors_name_the_account() {
        let profile = ProviderProfile {
            provider: "claude_code".to_string(),
            alias: "lab".to_string(),
            id: Uuid::new_v4(),
            settings: BTreeMap::new(),
            configured_secrets: BTreeSet::new(),
        };
        for rate_limit in [true, false] {
            let inner = Arc::new(Refusing {
                model: ModelConfig::new_or_fail("test-model"),
                rate_limit,
            });
            let provider = ProfiledProvider::new(inner, &profile, "Claude Code");
            let blocking = provider.complete("", &[], &[]).await.unwrap_err();
            let expected = if rate_limit {
                "Claude Code (lab): You've hit your limit"
            } else {
                "Claude Code (lab): Not signed in"
            };
            assert_eq!(details(blocking), expected);
            let fast = provider.complete_fast("", &[], &[]).await.unwrap_err();
            assert_eq!(details(fast), expected);
            let mut stream = provider.stream("", &[], &[]).await.unwrap();
            let streamed = stream.next().await.unwrap().unwrap_err();
            assert_eq!(details(streamed), expected);
        }
    }

    #[test]
    fn only_account_errors_are_named_and_never_twice() {
        let named = name_provider_error(
            "Claude Code (lab)",
            ProviderError::Authentication("Claude Code (lab): Not signed in".to_string()),
        );
        assert_eq!(details(named), "Claude Code (lab): Not signed in");
        let context = ProviderError::ContextLengthExceeded("too long".to_string());
        assert_eq!(
            name_provider_error("Claude Code (lab)", context),
            ProviderError::ContextLengthExceeded("too long".to_string())
        );
    }
}
