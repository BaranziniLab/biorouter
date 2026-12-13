//! What a model would be, read from metadata alone, for every card that names one: the
//! `switch_chat` card, the `set_default`, `set_worker` and `set_crew_task_model` cards, and
//! each target of a `check` card (Models design, safety review 3, DR-26). The card states this
//! tier, never the provider's declared one, so a cloud tag on a local provider reads Public,
//! and so does Versa sent to another host.
//!
//! ⚠ **Metadata only.** [`preview_axes`] builds no provider, sends nothing and samples no
//! `CallCapability`: drawing a card can never reach a network. It resolves the configured
//! address with the function the provider's own constructor calls, and asks the predicate the
//! provider's own `tier()` and `affiliation()` ask, so what a card says is what the bind finds.
//! `the_preview_axes_match_the_built_instance` builds every provider and holds the two equal.
//! The bind's own DR-26 notice is returned with a switch, so a difference (an address that
//! changed after the card) is still shown.

use crate::config::declarative_providers::{self, ProviderEngine};
use crate::config::Config;
use crate::privacy::{ModelAffiliation, ProviderTier};
use crate::providers::base::{ProviderMetadata, ProviderType};
use crate::providers::decision::chat::{declared_axes, DecisionChatKind};
use crate::providers::decision::{LLAMACPP_DECISION_PROVIDER, OLLAMA_DECISION_PROVIDER};
use crate::providers::{
    self_hosted_affiliation, self_hosted_tier, ucsf_gateway_affiliation, ucsf_gateway_tier,
};

/// A model's tier and institutions, as a card previews them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewAxes {
    pub tier: ProviderTier,
    pub affiliation: Option<ModelAffiliation>,
    /// The provider is private at its own address and public at the one configured now. A card
    /// says so, because the provider's name would otherwise read as private.
    pub moved_address: bool,
    /// An Ollama cloud model: Ollama forwards it to ollama.com, so it is Public whatever the
    /// provider declares. A card says so, because its provider line would otherwise read as
    /// the local provider it reaches first.
    pub cloud_model: bool,
}

impl PreviewAxes {
    /// A model its provider's address decides.
    fn at_an_address(tier: ProviderTier, affiliation: Option<ModelAffiliation>) -> Self {
        Self {
            tier,
            affiliation,
            moved_address: tier == ProviderTier::Public,
            cloud_model: false,
        }
    }

    /// A model that is public wherever its provider is configured to send it.
    fn public() -> Self {
        Self {
            tier: ProviderTier::Public,
            affiliation: None,
            moved_address: false,
            cloud_model: false,
        }
    }

    /// A model on an Ollama server. `base` is `None` when the address cannot be read, in which
    /// case no provider can be built there either.
    fn on_ollama(base: Option<url::Url>, model: &str) -> Self {
        let Some(base) = base else {
            return Self::at_an_address(ProviderTier::Public, None);
        };
        if crate::providers::ollama::remote_origin_at(base.as_str(), model).is_some() {
            return Self {
                cloud_model: true,
                ..Self::public()
            };
        }
        Self::at_an_address(
            self_hosted_tier(base.as_str()),
            self_hosted_affiliation(base.as_str()),
        )
    }
}

/// The preview for `model` on `metadata`'s provider. See the module header.
pub fn preview_axes(
    metadata: &ProviderMetadata,
    provider_type: ProviderType,
    model: &str,
) -> PreviewAxes {
    if matches!(
        provider_type,
        ProviderType::Custom | ProviderType::Declarative
    ) {
        // Only an Ollama-engine file can be private: the instance reads the tier off its own
        // `base_url`, whatever name the file took.
        return match declarative_providers::load_provider(&metadata.name) {
            Ok(loaded) if matches!(loaded.config.engine, ProviderEngine::Ollama) => {
                let base =
                    crate::providers::ollama::resolve_custom_base_url(&loaded.config.base_url);
                PreviewAxes {
                    // The person's own file has no other address to have moved from.
                    moved_address: false,
                    ..PreviewAxes::on_ollama(base.ok(), model)
                }
            }
            _ => PreviewAxes::public(),
        };
    }
    if metadata.tier != ProviderTier::Private {
        return PreviewAxes::public();
    }
    if let Some(versa) = super::destinations::versa_address(&metadata.name) {
        return PreviewAxes::at_an_address(
            ucsf_gateway_tier(&versa.current),
            ucsf_gateway_affiliation(&versa.current),
        );
    }
    match metadata.name.as_str() {
        "ollama" => PreviewAxes::on_ollama(
            crate::providers::decision::catalog::ollama_base_url().ok(),
            model,
        ),
        "llamacpp" => {
            match crate::providers::llamacpp::configured_external_base(Config::global()) {
                Ok(None) => {
                    PreviewAxes::at_an_address(ProviderTier::Private, Some(ModelAffiliation::Local))
                }
                Ok(Some(base)) => PreviewAxes::at_an_address(
                    self_hosted_tier(base.as_str()),
                    self_hosted_affiliation(base.as_str()),
                ),
                Err(_) => PreviewAxes::at_an_address(ProviderTier::Public, None),
            }
        }
        OLLAMA_DECISION_PROVIDER => {
            let (tier, affiliation) = declared_axes(DecisionChatKind::Ollama, model);
            let cloud_model = crate::providers::utils::is_ollama_cloud_model(model);
            let axes = PreviewAxes::at_an_address(tier, affiliation);
            PreviewAxes {
                cloud_model,
                moved_address: axes.moved_address && !cloud_model,
                ..axes
            }
        }
        // The bundled decision server is always on this computer: it never reads
        // `LLAMACPP_EXTERNAL_HOST`, so no address can move it.
        LLAMACPP_DECISION_PROVIDER => {
            let (tier, affiliation) = declared_axes(DecisionChatKind::LlamaServer, model);
            PreviewAxes {
                tier,
                affiliation,
                moved_address: false,
                cloud_model: false,
            }
        }
        // A private provider this does not know how to place: the stricter answer.
        // `the_preview_axes_match_the_built_instance` fails until it is added above.
        _ => PreviewAxes::public(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::with_config_overrides;
    use crate::model::ModelConfig;
    use std::collections::HashMap;

    /// A server on another machine. TEST-NET-2: nothing here sends it anything.
    const ELSEWHERE: &str = "http://198.51.100.7:11434";
    const UCSF: &str = "https://unified-api.ucsf.edu/general";

    fn builtin(name: &str) -> ProviderMetadata {
        crate::providers::builtin_provider_metadata()
            .into_iter()
            .find(|metadata| metadata.name == name)
            .unwrap_or_else(|| panic!("{name} is registered"))
    }

    /// The preview of a built-in provider's model under `settings`.
    async fn previewed(provider: &str, model: &str, settings: &[(&str, &str)]) -> PreviewAxes {
        let settings = settings
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        with_config_overrides(settings, async {
            preview_axes(&builtin(provider), ProviderType::Builtin, model)
        })
        .await
    }

    #[tokio::test]
    async fn an_uncached_ollama_cloud_tag_previews_as_public() {
        let here = [("OLLAMA_HOST", "localhost")];
        let cloud = previewed("ollama", "gpt-oss:120b-cloud", &here).await;
        assert_eq!(cloud.tier, ProviderTier::Public);
        assert_eq!(cloud.affiliation, None);
        assert!(cloud.cloud_model, "the card says why a cloud tag is public");
        assert!(!cloud.moved_address);

        let local = previewed("ollama", "qwen3.8:27b", &here).await;
        assert_eq!(local.tier, ProviderTier::Private);
        assert_eq!(local.affiliation, Some(ModelAffiliation::Local));
        assert!(!local.cloud_model && !local.moved_address);
    }

    #[tokio::test]
    async fn a_moved_address_previews_as_public_and_says_it_is_the_address() {
        for (provider, model, setting, address) in [
            ("ollama", "qwen3.8:27b", "OLLAMA_HOST", ELSEWHERE),
            (
                "llamacpp",
                "qwen3.8-27b",
                "LLAMACPP_EXTERNAL_HOST",
                ELSEWHERE,
            ),
            (
                "versa_azure",
                "gpt-5.5",
                "VERSA_AZURE_ENDPOINT",
                "https://elsewhere.example.org/general",
            ),
        ] {
            let axes = previewed(provider, model, &[(setting, address)]).await;
            assert_eq!(axes.tier, ProviderTier::Public, "{provider}");
            assert_eq!(axes.affiliation, None, "{provider}");
            assert!(axes.moved_address, "{provider}");
            assert!(!axes.cloud_model, "{provider}");
        }
    }

    #[tokio::test]
    async fn a_public_provider_previews_public() {
        let axes = previewed("openai", "gpt-6", &[("OPENAI_HOST", "http://localhost:1")]).await;
        assert_eq!(axes, PreviewAxes::public());
    }

    /// A custom provider file may take a built-in's name. It is still the person's file, so it
    /// never reads as the built-in it shadows.
    #[test]
    fn a_custom_file_that_takes_a_private_providers_name_previews_public() {
        let axes = preview_axes(&builtin("versa_azure"), ProviderType::Custom, "gpt-5.5");
        assert_eq!(axes, PreviewAxes::public());
    }

    /// Everything a provider's constructor asks for, so every provider in the catalog builds:
    /// a throwaway value for each key and address it declares without a default, and a program
    /// for each coding agent.
    fn fixture_settings(
        catalog: &[(ProviderMetadata, ProviderType)],
        program: &std::path::Path,
    ) -> HashMap<String, String> {
        let mut settings = HashMap::new();
        for key in catalog
            .iter()
            .flat_map(|(metadata, _)| &metadata.config_keys)
        {
            let value = if key.name.ends_with("_COMMAND") {
                program.to_string_lossy().into_owned()
            } else if key.default.is_some() && !key.secret {
                continue;
            } else if key.name.ends_with("_HOST") || key.name.ends_with("_ENDPOINT") {
                "https://provider.example.org".to_string()
            } else {
                "fixture".to_string()
            };
            settings.insert(key.name.to_uppercase(), value);
        }
        for (name, value) in [
            ("OLLAMA_HOST", "localhost"),
            ("LLAMACPP_EXTERNAL_HOST", ""),
            ("VERSA_AZURE_ENDPOINT", ""),
            ("VERSA_BEDROCK_ENDPOINT", ""),
            ("GCP_LOCATION", "us-central1"),
            ("LITELLM_TIMEOUT", "60"),
            ("OLLAMA_NUM_CTX", "65536"),
        ] {
            settings.insert(name.to_string(), value.to_string());
        }
        // Settings a provider reads as a number or a list, and works without.
        for name in [
            "OLLAMA_TIMEOUT",
            "LLAMACPP_TIMEOUT",
            "LLAMACPP_CONTEXT_SIZE",
            "LLAMACPP_PARALLEL",
            "LLAMACPP_EXTRA_ARGS",
            "LLAMACPP_STARTUP_TIMEOUT",
        ] {
            settings.remove(name);
        }
        settings
    }

    /// What the preview says of `model` on `name`, and what the provider built for it says of
    /// itself, under the same settings.
    async fn both(
        name: &str,
        model: &str,
        base: &HashMap<String, String>,
        moved: &[(&str, &str)],
    ) -> Result<
        (
            (ProviderTier, Option<ModelAffiliation>),
            (ProviderTier, Option<ModelAffiliation>),
        ),
        String,
    > {
        let mut settings = base.clone();
        for (key, value) in moved {
            settings.insert(key.to_string(), value.to_string());
        }
        with_config_overrides(settings, async {
            let (metadata, provider_type) = crate::providers::providers()
                .await
                .into_iter()
                .find(|(metadata, _)| metadata.name == name)
                .ok_or_else(|| format!("{name} is not in the catalog"))?;
            let preview = preview_axes(&metadata, provider_type, model);
            // A stated window, so a decision provider does not ask its server for one.
            let config = ModelConfig::new(model)
                .map_err(|error| format!("{name}: {error}"))?
                .with_context_limit(Some(65_536));
            let built = crate::providers::create(name, config)
                .await
                .map_err(|error| format!("{name} could not be built: {error:#}"))?;
            Ok((
                (preview.tier, preview.affiliation),
                (built.tier(), built.affiliation()),
            ))
        })
        .await
    }

    /// Safety review 3: what a card says a model is, is what the provider built for it says.
    /// Every provider in the catalog is built (built-in, bundled, custom and an account
    /// profile), and then every way a private one can stop being private: an Ollama cloud tag,
    /// a cloud model under a local name, and an address that moved.
    ///
    /// In a process of its own: it names a credentials file and an AWS key in the environment,
    /// and saves a provider file and an account profile.
    #[test]
    fn the_preview_axes_match_the_built_instance() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let files = tempfile::tempdir().expect("a folder for the fixtures");
        let google = files.path().join("google.json");
        std::fs::write(
            &google,
            r#"{"type":"authorized_user","client_id":"fixture","client_secret":"fixture","refresh_token":"fixture","token_uri":"http://127.0.0.1:9/token"}"#,
        )
        .expect("the Google credentials fixture");
        let program = files.path().join("agent-cli.exe");
        std::fs::write(&program, "never run").expect("the coding agent fixture");
        let nothing = files.path().join("nothing");
        let _env = env_lock::lock_env([
            (
                "GOOGLE_APPLICATION_CREDENTIALS",
                Some(google.to_string_lossy().into_owned()),
            ),
            ("AWS_ACCESS_KEY_ID", Some("fixture".to_string())),
            ("AWS_SECRET_ACCESS_KEY", Some("fixture".to_string())),
            ("AWS_EC2_METADATA_DISABLED", Some("true".to_string())),
            ("AWS_PROFILE", None),
            (
                "AWS_CONFIG_FILE",
                Some(nothing.to_string_lossy().into_owned()),
            ),
            (
                "AWS_SHARED_CREDENTIALS_FILE",
                Some(nothing.to_string_lossy().into_owned()),
            ),
        ]);

        let custom = declarative_providers::custom_providers_dir();
        std::fs::create_dir_all(&custom).expect("the custom providers folder");
        for (name, engine, base_url) in [
            ("custom_ollama_here", "ollama", "http://localhost:11434"),
            ("custom_ollama_elsewhere", "ollama", ELSEWHERE),
            // UCSF's own address, in a file anyone can write: never private.
            ("custom_openai_at_ucsf", "openai", UCSF),
        ] {
            std::fs::write(
                custom.join(format!("{name}.json")),
                serde_json::json!({
                    "name": name,
                    "engine": engine,
                    "display_name": name,
                    "api_key_env": "CUSTOM_FIXTURE_KEY",
                    "base_url": base_url,
                    "models": [],
                })
                .to_string(),
            )
            .expect("a custom provider file");
        }

        tokio::runtime::Runtime::new()
            .expect("a runtime")
            .block_on(async {
                let versa = crate::providers::provider_profile_metadata("versa_azure")
                    .await
                    .expect("Versa takes account profiles");
                for (alias, endpoint) in [
                    ("gateway", None),
                    ("moved", Some("https://elsewhere.example.org/general")),
                ] {
                    let mut values = std::collections::BTreeMap::from([(
                        "VERSA_AZURE_API_KEY".to_string(),
                        "fixture".to_string(),
                    )]);
                    if let Some(endpoint) = endpoint {
                        values.insert("VERSA_AZURE_ENDPOINT".to_string(), endpoint.to_string());
                    }
                    crate::providers::provider_profiles::save_profile(
                        "versa_azure",
                        alias,
                        &versa.config_keys,
                        values,
                    )
                    .expect("an account profile");
                }

                let catalog = crate::providers::providers().await;
                let settings = fixture_settings(&catalog, &program);
                let mut wrong = Vec::new();
                let mut private = Vec::new();
                for (metadata, _) in &catalog {
                    let model = if metadata.default_model.is_empty() {
                        "fixture-model"
                    } else {
                        metadata.default_model.as_str()
                    };
                    match both(&metadata.name, model, &settings, &[]).await {
                        Ok((preview, built)) if preview == built => {
                            if built.0 == ProviderTier::Private {
                                private.push(metadata.name.clone());
                            }
                        }
                        Ok((preview, built)) => wrong.push(format!(
                            "{}: the card says {preview:?}, the provider {built:?}",
                            metadata.name
                        )),
                        Err(error) => wrong.push(error),
                    }
                }
                assert!(wrong.is_empty(), "{wrong:#?}");
                // The control: the fixture really built the private ones as private, so the
                // comparison above was not a list of publics.
                private.sort();
                let mut expected = vec![
                    "custom_ollama_here",
                    "llamacpp",
                    "llamacpp_decision",
                    "ollama",
                    "ollama_decision",
                    "versa_azure",
                    "versa_azure@gateway",
                ];
                if cfg!(feature = "aws-providers") {
                    expected.push("versa_bedrock");
                }
                assert_eq!(private, expected);

                // Every way a private provider stops being private, and the moves that do not.
                let renamed = "my-model:latest";
                crate::providers::ollama::serve_remotely_for_test(
                    crate::providers::decision::catalog::ollama_base_url()
                        .expect("the default Ollama")
                        .as_str(),
                    renamed,
                );
                use ProviderTier::{Private, Public};
                let mut cases = vec![
                    // Ollama's cloud models: by tag, and by what the server said of a copy.
                    ("ollama", "gpt-oss:120b-cloud", None, Public),
                    ("ollama", "glm-4.6:cloud", None, Public),
                    ("ollama", renamed, None, Public),
                    ("ollama_decision", "gpt-oss:120b-cloud", None, Public),
                    ("custom_ollama_here", "gpt-oss:120b-cloud", None, Public),
                    // An address on another machine.
                    (
                        "ollama",
                        "qwen3.8:27b",
                        Some(("OLLAMA_HOST", ELSEWHERE)),
                        Public,
                    ),
                    (
                        "ollama",
                        "qwen3.8:27b",
                        Some(("OLLAMA_HOST", "0.0.0.0")),
                        Public,
                    ),
                    (
                        "ollama_decision",
                        "tev1:0.8b",
                        Some(("OLLAMA_HOST", ELSEWHERE)),
                        Public,
                    ),
                    (
                        "llamacpp",
                        "qwen3.8-27b",
                        Some(("LLAMACPP_EXTERNAL_HOST", ELSEWHERE)),
                        Public,
                    ),
                    // The decision instance never reads the chat server's external host.
                    (
                        "llamacpp_decision",
                        "clef-27b",
                        Some(("LLAMACPP_EXTERNAL_HOST", ELSEWHERE)),
                        Private,
                    ),
                    (
                        "versa_azure",
                        "gpt-5.5",
                        Some(("VERSA_AZURE_ENDPOINT", "https://elsewhere.example.org")),
                        Public,
                    ),
                    ("versa_azure@moved", "gpt-5.5", None, Public),
                    // A profile reads its own address, never the one saved for the provider.
                    (
                        "versa_azure@gateway",
                        "gpt-5.5",
                        Some(("VERSA_AZURE_ENDPOINT", "https://elsewhere.example.org")),
                        Private,
                    ),
                    // Still this machine, and still UCSF's gateway.
                    (
                        "ollama",
                        "qwen3.8:27b",
                        Some(("OLLAMA_HOST", "http://127.0.0.1:11999")),
                        Private,
                    ),
                    (
                        "llamacpp",
                        "qwen3.8-27b",
                        Some(("LLAMACPP_EXTERNAL_HOST", "localhost:8080")),
                        Private,
                    ),
                    (
                        "versa_azure",
                        "gpt-5.5",
                        Some(("VERSA_AZURE_ENDPOINT", "https://unified-api.ucsf.edu/other")),
                        Private,
                    ),
                    // UCSF's address on the public Azure card carries no agreement.
                    (
                        "azure_openai",
                        "gpt-4o",
                        Some(("AZURE_OPENAI_ENDPOINT", UCSF)),
                        Public,
                    ),
                ];
                if cfg!(feature = "aws-providers") {
                    cases.push((
                        "versa_bedrock",
                        "us.anthropic.claude-opus-5-v1:0",
                        Some(("VERSA_BEDROCK_ENDPOINT", "https://elsewhere.example.org")),
                        Public,
                    ));
                }
                for (name, model, moved, tier) in cases {
                    let moved: Vec<_> = moved.into_iter().collect();
                    let (preview, built) = both(name, model, &settings, &moved)
                        .await
                        .unwrap_or_else(|error| panic!("{model}, {moved:?}: {error}"));
                    assert_eq!(preview, built, "{name} {model} {moved:?}");
                    assert_eq!(built.0, tier, "{name} {model} {moved:?}");
                }
            });
    }
}
