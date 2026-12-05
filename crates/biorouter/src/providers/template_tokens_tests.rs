//! OP-P0-04: which provider instances read chat-template special tokens out of
//! message text ([`Provider::reads_chat_template_tokens_from_text`]), and that
//! every wrapper answers for what it wraps.
//!
//! The guardrail reads the property through
//! [`SpecialTokenPolicy::for_provider`] and names no provider. So a provider
//! whose server renders the chat template and tokenises the result declares it
//! itself, whatever host it reaches, and a wrapper that answered false around
//! such a provider would hand its server a control token: fail-open. Each
//! wrapper is tested around a local engine here, and around a hosted provider,
//! so an answer of true for everything does not pass either.
//!
//! Declared in `providers/mod.rs` as `#[cfg(test)] mod template_tokens_tests;`.
//! The custom provider is built the way a declarative provider file builds one,
//! under an invented name, on a host that is not this computer.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::Tool;
use uuid::Uuid;

use super::base::{Provider, ProviderMetadata, ProviderUsage};
use super::decision_bound::DecisionBoundProvider;
use super::errors::ProviderError;
use super::lead_worker::LeadWorkerProvider;
use super::ollama::OllamaProvider;
use super::profiled_provider::ProfiledProvider;
use super::provider_profiles::ProviderProfile;
use super::testprovider::TestProvider;
use crate::config::declarative_providers::{DeclarativeProviderConfig, ProviderEngine};
use crate::conversation::message::Message;
use crate::guardrails::special_tokens::SpecialTokenPolicy;
use crate::model::ModelConfig;
use crate::privacy::decision_axes::{DecisionAxes, HostLabel, LoweredBy, NameSource};

const NEUTRALIZE: SpecialTokenPolicy = SpecialTokenPolicy::NeutralizeForLocalModel;
const PRESERVE: SpecialTokenPolicy = SpecialTokenPolicy::Preserve;

/// A fixture that puts one provider inside a wrapper.
type Wrap = fn(Arc<dyn Provider>) -> Arc<dyn Provider>;

/// A custom provider on the local-model engine, named `example-local`, at a
/// host on another machine.
fn example_local() -> Arc<dyn Provider> {
    let config = DeclarativeProviderConfig {
        name: "example-local".to_string(),
        engine: ProviderEngine::Ollama,
        display_name: "Example local".to_string(),
        description: None,
        api_key_env: "NOT_USED".to_string(),
        base_url: "http://10.20.30.40:11434".to_string(),
        models: vec![],
        headers: None,
        timeout_seconds: None,
        supports_streaming: None,
    };
    Arc::new(
        OllamaProvider::from_custom_config(ModelConfig::new_or_fail("example-model"), config)
            .expect("a custom provider on the local engine must construct"),
    )
}

/// A hosted provider: it declares nothing, so it takes the trait's default.
struct ExampleHosted;

#[async_trait]
impl Provider for ExampleHosted {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }
    fn get_name(&self) -> &str {
        "example-hosted"
    }
    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("example-model")
    }
    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        _system: &str,
        _messages: &[Message],
        _tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        unreachable!("this fixture exists only to be asked what it declares")
    }
}

fn example_hosted() -> Arc<dyn Provider> {
    Arc::new(ExampleHosted)
}

fn policy(provider: &Arc<dyn Provider>) -> SpecialTokenPolicy {
    SpecialTokenPolicy::for_provider(provider.as_ref())
}

/// A decision model that lowers the chat, so `bind` installs a wrapper.
fn public_axes() -> DecisionAxes {
    DecisionAxes::public_for_test(LoweredBy {
        source: NameSource::Monitor,
        label: "Done".to_string(),
        model: "example-decision".to_string(),
        host: HostLabel::ThisComputer,
        others: 0,
    })
}

fn decision_bound(inner: Arc<dyn Provider>) -> Arc<dyn Provider> {
    let bound = DecisionBoundProvider::bind(inner, public_axes());
    assert!(
        bound.decision_bound_inner().is_some(),
        "fixture precondition: non-identity axes install the wrapper"
    );
    bound
}

fn profiled(inner: Arc<dyn Provider>) -> Arc<dyn Provider> {
    let profile = ProviderProfile {
        provider: inner.get_name().to_string(),
        alias: "lab".to_string(),
        id: Uuid::new_v4(),
        settings: BTreeMap::new(),
        configured_secrets: BTreeSet::new(),
    };
    Arc::new(ProfiledProvider::new(inner, &profile))
}

fn recording(inner: Arc<dyn Provider>) -> Arc<dyn Provider> {
    // The path is never written: nothing here completes or finishes recording.
    Arc::new(TestProvider::new_recording(
        inner,
        "never-written-template-tokens-records.json",
    ))
}

fn lead_worker(lead: Arc<dyn Provider>, worker: Arc<dyn Provider>) -> Arc<dyn Provider> {
    Arc::new(LeadWorkerProvider::new(lead, worker, Some(3)))
}

/// A custom provider on the local engine is neutralised on a host that is not
/// this computer: the server renders the template wherever it runs, and the
/// provider's name, chosen by the person who added it, decides nothing.
#[test]
fn a_custom_provider_on_a_local_engine_is_neutralised() {
    let local = example_local();
    assert!(local.reads_chat_template_tokens_from_text());
    assert_eq!(policy(&local), NEUTRALIZE);
}

/// A provider that does not declare the property keeps its bytes.
#[test]
fn a_provider_that_declares_nothing_is_preserved() {
    let hosted = example_hosted();
    assert!(!hosted.reads_chat_template_tokens_from_text());
    assert_eq!(policy(&hosted), PRESERVE);
}

/// Every wrapper answers for the provider it wraps: around a local engine it
/// is neutralised, around a hosted provider it is preserved.
#[test]
fn a_local_provider_inside_a_wrapper_is_neutralised() {
    let wrappers: [(&str, Wrap); 3] = [
        ("the decision-bound wrapper", decision_bound),
        ("a provider profile", profiled),
        ("the recording test provider", recording),
    ];
    for (wrapper, wrap) in wrappers {
        assert_eq!(policy(&wrap(example_local())), NEUTRALIZE, "{wrapper}");
        assert_eq!(policy(&wrap(example_hosted())), PRESERVE, "{wrapper}");
    }

    // Wrappers inside wrappers, as a profile under the decision-bound wrapper.
    assert_eq!(
        policy(&decision_bound(profiled(example_local()))),
        NEUTRALIZE
    );
    assert_eq!(
        policy(&decision_bound(profiled(example_hosted()))),
        PRESERVE
    );
}

/// A lead/worker pair sends a turn to either half, so it is neutralised when
/// either half's server reads template tokens.
#[test]
fn a_lead_worker_pair_is_neutralised_when_either_half_is_local() {
    for (lead, worker, expected) in [
        (example_local(), example_hosted(), NEUTRALIZE),
        (example_hosted(), example_local(), NEUTRALIZE),
        (example_local(), example_local(), NEUTRALIZE),
        (example_hosted(), example_hosted(), PRESERVE),
    ] {
        let names = format!("lead={} worker={}", lead.get_name(), worker.get_name());
        assert_eq!(policy(&lead_worker(lead, worker)), expected, "{names}");
    }
    assert_eq!(
        policy(&lead_worker(
            example_hosted(),
            decision_bound(profiled(example_local()))
        )),
        NEUTRALIZE
    );
}
