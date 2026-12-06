use super::base::{ModelInfo, Provider, ProviderMetadata, ProviderType};
use crate::config::DeclarativeProviderConfig;
use crate::model::ModelConfig;
use anyhow::Result;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::sync::Arc;

type ProviderConstructor =
    Arc<dyn Fn(ModelConfig) -> BoxFuture<'static, Result<Arc<dyn Provider>>> + Send + Sync>;

#[derive(Clone)]
pub struct ProviderEntry {
    pub(crate) metadata: ProviderMetadata,
    pub(crate) constructor: ProviderConstructor,
    pub(crate) provider_type: ProviderType,
}

impl ProviderEntry {
    pub async fn create_with_default_model(&self) -> Result<Arc<dyn Provider>> {
        let default_model = &self.metadata.default_model;
        let model_config = ModelConfig::new(default_model.as_str())?;
        (self.constructor)(model_config).await
    }
}

#[derive(Default)]
pub struct ProviderRegistry {
    pub(crate) entries: HashMap<String, ProviderEntry>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub fn register<P, F>(&mut self, constructor: F, preferred: bool)
    where
        P: Provider + 'static,
        F: Fn(ModelConfig) -> BoxFuture<'static, Result<P>> + Send + Sync + 'static,
    {
        let metadata = P::metadata();
        let name = metadata.name.clone();

        self.entries.insert(
            name,
            ProviderEntry {
                metadata,
                constructor: Arc::new(move |model| {
                    let fut = constructor(model);
                    Box::pin(async move {
                        let provider = fut.await?;
                        Ok(Arc::new(provider) as Arc<dyn Provider>)
                    })
                }),
                provider_type: if preferred {
                    ProviderType::Preferred
                } else {
                    ProviderType::Builtin
                },
            },
        );
    }

    pub fn register_with_name<P, F>(
        &mut self,
        config: &DeclarativeProviderConfig,
        provider_type: ProviderType,
        constructor: F,
    ) where
        P: Provider + 'static,
        F: Fn(ModelConfig) -> Result<P> + Send + Sync + 'static,
    {
        let base_metadata = P::metadata();
        let description = config
            .description
            .clone()
            .unwrap_or_else(|| format!("Custom {} provider", config.display_name));
        let default_model = config
            .models
            .first()
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let known_models: Vec<ModelInfo> = config
            .models
            .iter()
            .map(|m| ModelInfo {
                name: m.name.clone(),
                context_limit: m.context_limit,
                input_token_cost: m.input_token_cost,
                output_token_cost: m.output_token_cost,
                currency: m.currency.clone(),
                supports_cache_control: Some(m.supports_cache_control.unwrap_or(false)),
                supports_vision: m.supports_vision,
                supported_input_mime_types: m.supported_input_mime_types.clone(),
            })
            .collect();

        let mut config_keys = base_metadata.config_keys.clone();

        if let Some(api_key_index) = config_keys
            .iter()
            .position(|key| key.required && key.secret)
        {
            config_keys[api_key_index] =
                super::base::ConfigKey::new(&config.api_key_env, true, true, None);
        }

        let custom_metadata = ProviderMetadata {
            name: config.name.clone(),
            display_name: config.display_name.clone(),
            description,
            default_model,
            known_models,
            model_doc_link: base_metadata.model_doc_link,
            config_keys,
            allows_unlisted_models: true,
            // NOT inherited from `base_metadata`. This is the declarative path:
            // the engine's built-in metadata claims a tier for the endpoint the
            // *built-in* ships with, while this entry points wherever a JSON
            // file in `custom_providers/` says — and registers under whatever
            // name it says, built-ins included. Defaulting keeps a writable
            // file from minting a Private badge; the instance still computes
            // its own tier from the base URL it resolved.
            tier: crate::privacy::ProviderTier::default(),
            runs_locally: false,
            institutions: Vec::new(),
            live_model_catalogue: false,
        };

        self.entries.insert(
            config.name.clone(),
            ProviderEntry {
                metadata: custom_metadata,
                constructor: Arc::new(move |model| {
                    let result = constructor(model);
                    Box::pin(async move {
                        let provider = result?;
                        Ok(Arc::new(provider) as Arc<dyn Provider>)
                    })
                }),
                provider_type,
            },
        );
    }

    pub fn with_providers<F>(mut self, setup: F) -> Self
    where
        F: FnOnce(&mut Self),
    {
        setup(&mut self);
        self
    }

    pub async fn create(&self, name: &str, model: ModelConfig) -> Result<Arc<dyn Provider>> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("Unknown provider: {}", name))?;

        (entry.constructor)(model).await
    }

    /// Every registered provider, in ONE stable order: private providers before
    /// public ones, then by display name (case-insensitively), then by id.
    ///
    /// ⚠ The registry is a `HashMap`, and this used to be its `.values()`
    /// order, which Rust randomises per process: three daemons on the same
    /// binary listed three different orders, so the model picker, which keeps
    /// `GET /config/providers`'s order, rearranged itself on every restart
    /// (W2-PRV-13). Every list downstream starts from this one.
    pub fn all_metadata_with_types(&self) -> Vec<(ProviderMetadata, ProviderType)> {
        let mut all: Vec<(ProviderMetadata, ProviderType)> = self
            .entries
            .values()
            .map(|e| (e.metadata.clone(), e.provider_type))
            .collect();
        all.sort_by_cached_key(|(metadata, _)| {
            (
                !metadata.tier.is_private(),
                metadata.display_name.to_lowercase(),
                metadata.name.clone(),
            )
        });
        all
    }

    pub fn remove_custom_providers(&mut self) {
        self.entries.retain(|name, _| !name.starts_with("custom_"));
    }
}

#[cfg(test)]
mod tests {
    /// W2-PRV-13: the listing is sorted, not `HashMap` order, so it is the same
    /// in every process: private providers first, then by display name.
    #[test]
    fn every_listing_comes_in_one_stable_order() {
        let all = crate::providers::factory::builtin_provider_metadata();
        let keys: Vec<(bool, String, String)> = all
            .iter()
            .map(|metadata| {
                (
                    !metadata.tier.is_private(),
                    metadata.display_name.to_lowercase(),
                    metadata.name.clone(),
                )
            })
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(
            keys, sorted,
            "the registry listing is not in its stable order"
        );
        assert!(
            all.first()
                .is_some_and(|metadata| metadata.tier.is_private()),
            "a private provider leads the list"
        );
        assert!(
            all.len() > 3,
            "the scan read too few providers to mean anything"
        );
    }
}
