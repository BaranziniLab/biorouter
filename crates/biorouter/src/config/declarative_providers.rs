use crate::config::paths::Paths;
use crate::config::Config;
use crate::providers::anthropic::AnthropicProvider;
use crate::providers::base::{ModelInfo, ProviderType};
use crate::providers::ollama::OllamaProvider;
use crate::providers::openai::OpenAiProvider;
use anyhow::Result;
use include_dir::{include_dir, Dir};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use utoipa::ToSchema;

static FIXED_PROVIDERS: Dir = include_dir!("$CARGO_MANIFEST_DIR/src/providers/declarative");

pub fn custom_providers_dir() -> std::path::PathBuf {
    Paths::config_dir().join("custom_providers")
}

/// Where custom provider `id` is defined. An id that would name a file outside
/// the custom providers folder is refused rather than joined.
fn custom_provider_definition_path(id: &str) -> Result<std::path::PathBuf> {
    if id.is_empty()
        || id
            .chars()
            .any(|character| matches!(character, '/' | '\\' | ':'))
    {
        anyhow::bail!("Invalid custom provider id");
    }
    Ok(custom_providers_dir().join(format!("{}.json", id)))
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProviderEngine {
    OpenAI,
    Ollama,
    Anthropic,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeclarativeProviderConfig {
    pub name: String,
    pub engine: ProviderEngine,
    pub display_name: String,
    pub description: Option<String>,
    pub api_key_env: String,
    pub base_url: String,
    pub models: Vec<ModelInfo>,
    pub headers: Option<HashMap<String, String>>,
    pub timeout_seconds: Option<u64>,
    pub supports_streaming: Option<bool>,
}

impl DeclarativeProviderConfig {
    pub fn id(&self) -> &str {
        &self.name
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    pub fn models(&self) -> &[ModelInfo] {
        &self.models
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoadedProvider {
    pub config: DeclarativeProviderConfig,
    pub is_editable: bool,
}

static ID_GENERATION_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
// Acquired before Config's writer mutex in both provider mutations and extension
// credential purging, so a new provider cannot acquire a key between its sharing
// check and deletion. Raw edits by other processes remain outside these locks.
pub(super) static PROVIDER_CREDENTIAL_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

pub fn generate_id(display_name: &str) -> String {
    let _guard = ID_GENERATION_LOCK.lock().unwrap();

    let normalized = display_name.to_lowercase().replace(' ', "_");
    let base_id = format!("custom_{}", normalized);

    let custom_dir = custom_providers_dir();
    let mut candidate_id = base_id.clone();
    let mut counter = 1;

    while custom_dir.join(format!("{}.json", candidate_id)).exists() {
        candidate_id = format!("{}_{}", base_id, counter);
        counter += 1;
    }

    candidate_id
}

pub fn generate_api_key_name(id: &str) -> String {
    format!("{}_API_KEY", id.to_uppercase())
}

pub fn create_custom_provider(
    engine: &str,
    display_name: String,
    api_url: String,
    api_key: String,
    models: Vec<String>,
    supports_streaming: Option<bool>,
    headers: Option<HashMap<String, String>>,
) -> Result<DeclarativeProviderConfig> {
    let _credential_guard = PROVIDER_CREDENTIAL_LOCK.lock().unwrap();
    let id = generate_id(&display_name);
    let file_path = custom_provider_definition_path(&id)?;
    let api_key_name = generate_api_key_name(&id);
    let provider_config = DeclarativeProviderConfig {
        name: id.clone(),
        engine: engine_named(engine)?,
        display_name: display_name.clone(),
        description: Some(format!("Custom {} provider", display_name)),
        api_key_env: api_key_name.clone(),
        base_url: api_url,
        models: models
            .into_iter()
            .map(|name| ModelInfo::new(name, 128000))
            .collect(),
        headers,
        timeout_seconds: None,
        supports_streaming,
    };
    let json_content = serde_json::to_vec_pretty(&provider_config)?;
    Config::global().commit_custom_provider(
        &file_path,
        None,
        Some(&json_content),
        Some((&api_key_name, &api_key)),
    )?;
    Ok(provider_config)
}

/// An update of a declarative or custom provider, prepared before anything is
/// written: `candidate` is the provider the update would register (what a typed
/// key is checked against), and the definition file is remembered as it was
/// read. [`update_custom_provider`] writes only if that file is still the same
/// when it commits, so a check never approves a provider that has since changed.
#[derive(Clone)]
pub struct CheckedProviderUpdate {
    pub candidate: DeclarativeProviderConfig,
    /// The editable definition's bytes as read; `None` for a bundled provider,
    /// which has no file to edit.
    saved_definition: Option<Vec<u8>>,
}

/// Write a provider update prepared by [`checked_provider_update`]. Its engine
/// and URL are the candidate's, the ones a typed key was checked against. A
/// blank `api_key` keeps the saved key and never reads or writes the secret
/// store; a new key and the definition are committed together, and a failure
/// puts back the saved key and definition (see `Config::commit_custom_provider`).
pub fn update_custom_provider(
    id: &str,
    display_name: String,
    api_key: String,
    models: Vec<String>,
    supports_streaming: Option<bool>,
    checked: CheckedProviderUpdate,
) -> Result<()> {
    let file_path = custom_provider_definition_path(id)?;
    let editable = checked.saved_definition.is_some();
    let mut updated_config = checked.candidate;
    if editable {
        updated_config.name = id.to_string();
        updated_config.display_name = display_name;
        updated_config.models = models
            .into_iter()
            .map(|name| ModelInfo::new(name, 128000))
            .collect();
        updated_config.supports_streaming = supports_streaming;
    }
    let replacement = if editable {
        Some(serde_json::to_vec_pretty(&updated_config)?)
    } else {
        None
    };
    let secret =
        (!api_key.is_empty()).then_some((updated_config.api_key_env.as_str(), api_key.as_str()));
    let _credential_guard = PROVIDER_CREDENTIAL_LOCK.lock().unwrap();
    Config::global().commit_custom_provider(
        &file_path,
        checked.saved_definition.as_deref(),
        replacement.as_deref(),
        secret,
    )?;
    Ok(())
}

fn engine_named(engine: &str) -> Result<ProviderEngine> {
    match engine {
        "openai_compatible" => Ok(ProviderEngine::OpenAI),
        "anthropic_compatible" => Ok(ProviderEngine::Anthropic),
        "ollama_compatible" => Ok(ProviderEngine::Ollama),
        _ => Err(anyhow::anyhow!("Invalid provider type: {}", engine)),
    }
}

/// T3-SH-3 — the provider a creation would register, for checking the key typed
/// with it before anything is written. See [`typed_key_rejection`].
pub fn config_for_new_provider(
    engine: &str,
    display_name: String,
    api_url: String,
    models: Vec<String>,
    supports_streaming: Option<bool>,
    headers: Option<HashMap<String, String>>,
) -> Result<DeclarativeProviderConfig> {
    Ok(DeclarativeProviderConfig {
        name: "custom_key_check".to_string(),
        engine: engine_named(engine)?,
        description: None,
        display_name,
        api_key_env: TYPED_KEY_CHECK_ENV.to_string(),
        base_url: api_url,
        models: models
            .into_iter()
            .map(|name| ModelInfo::new(name, 128000))
            .collect(),
        headers,
        timeout_seconds: None,
        supports_streaming,
    })
}

/// T3-SH-3 — the provider `update_custom_provider` would leave registered under
/// `id`: the saved one, with the typed URL and engine when it is editable (a
/// bundled provider such as Groq keeps its own). Its saved headers go with it,
/// exactly as they would with the next chat.
pub fn config_for_updated_provider(
    id: &str,
    engine: &str,
    api_url: String,
) -> Result<DeclarativeProviderConfig> {
    checked_provider_update(id, engine, api_url).map(|checked| checked.candidate)
}

/// Read provider `id` and prepare its update with `engine` and `api_url` (see
/// [`CheckedProviderUpdate`]). An editable provider takes both; a bundled one
/// keeps its own. An invalid engine is refused here, before any write.
pub fn checked_provider_update(
    id: &str,
    engine: &str,
    api_url: String,
) -> Result<CheckedProviderUpdate> {
    let file_path = custom_provider_definition_path(id)?;
    if file_path.exists() {
        let saved_definition = std::fs::read(&file_path)?;
        let mut candidate: DeclarativeProviderConfig = serde_json::from_slice(&saved_definition)?;
        candidate.engine = engine_named(engine)?;
        candidate.base_url = api_url;
        return Ok(CheckedProviderUpdate {
            candidate,
            saved_definition: Some(saved_definition),
        });
    }

    let loaded = load_provider(id)?;
    Ok(CheckedProviderUpdate {
        candidate: loaded.config,
        saved_definition: None,
    })
}

/// The name the typed key is handed to a key check under, so a check never
/// reads a saved key (see [`typed_key_rejection`]).
const TYPED_KEY_CHECK_ENV: &str = "BIOROUTER_TYPED_KEY_CHECK";

/// T3-SH-3 — the provider's refusal of `api_key`, in its own words, or `None`
/// when it accepted the key or said nothing about it.
///
/// A declarative provider's key used to be saved with no check at all, so a
/// made-up Groq key was stored over the working one and the provider shown
/// Configured, although api.groq.com refuses it. The provider is built the way
/// the registry builds it (`from_custom_config`), with the typed key and
/// nothing saved in its place, and asked with `Provider::check_credentials` (an
/// OpenAI- or Anthropic-compatible server's model listing). Only an
/// authentication failure is a refusal: a provider that cannot be built, a
/// network failure or a slow server says nothing about the key, and `timeout`
/// bounds the wait. Nothing is written.
pub async fn typed_key_rejection(
    mut config: DeclarativeProviderConfig,
    api_key: &str,
    timeout: std::time::Duration,
) -> Option<String> {
    use crate::providers::base::Provider;
    use crate::providers::errors::ProviderError;

    config.api_key_env = TYPED_KEY_CHECK_ENV.to_string();
    let model = config
        .models
        .first()
        .map(|model| model.name.clone())
        .unwrap_or_else(|| "default".to_string());
    let Ok(model) = crate::model::ModelConfig::new(&model) else {
        return None;
    };
    // A JSON string literal, as `/config/check_provider` passes a typed secret,
    // so an all-digit key stays a string on every read path.
    let typed = serde_json::to_string(api_key).unwrap_or_default();
    let overrides = HashMap::from([(TYPED_KEY_CHECK_ENV.to_string(), typed)]);
    let check = crate::config::with_config_overrides(overrides, async move {
        let provider: Box<dyn Provider> = match config.engine {
            ProviderEngine::OpenAI => {
                Box::new(OpenAiProvider::from_custom_config(model, config).ok()?)
            }
            ProviderEngine::Anthropic => {
                Box::new(AnthropicProvider::from_custom_config(model, config).ok()?)
            }
            ProviderEngine::Ollama => {
                Box::new(OllamaProvider::from_custom_config(model, config).ok()?)
            }
        };
        match provider.check_credentials().await {
            Err(ProviderError::Authentication(reason)) => Some(reason.trim().to_string()),
            _ => None,
        }
    });
    tokio::time::timeout(timeout, check).await.ok().flatten()
}

pub fn remove_custom_provider(id: &str) -> Result<()> {
    let _credential_guard = PROVIDER_CREDENTIAL_LOCK.lock().unwrap();
    let config = Config::global();
    let api_key_name = generate_api_key_name(id);
    let _ = config.delete_secret(&api_key_name);

    let custom_providers_dir = custom_providers_dir();
    let file_path = custom_providers_dir.join(format!("{}.json", id));

    if file_path.exists() {
        std::fs::remove_file(file_path)?;
    }

    Ok(())
}

pub fn load_provider(id: &str) -> Result<LoadedProvider> {
    let custom_file_path = custom_providers_dir().join(format!("{}.json", id));

    if custom_file_path.exists() {
        let content = std::fs::read_to_string(&custom_file_path)?;
        let config: DeclarativeProviderConfig = serde_json::from_str(&content)?;
        return Ok(LoadedProvider {
            config,
            is_editable: true,
        });
    }

    for file in FIXED_PROVIDERS.files() {
        if file.path().extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }

        let content = file
            .contents_utf8()
            .ok_or_else(|| anyhow::anyhow!("Failed to read file as UTF-8: {:?}", file.path()))?;

        let config: DeclarativeProviderConfig = serde_json::from_str(content)?;
        if config.name == id {
            return Ok(LoadedProvider {
                config,
                is_editable: false,
            });
        }
    }

    Err(anyhow::anyhow!("Provider not found: {}", id))
}
pub fn load_custom_providers(dir: &Path) -> Result<Vec<DeclarativeProviderConfig>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }

    std::fs::read_dir(dir)?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "json").then_some(path)
        })
        .map(|path| {
            let content = std::fs::read_to_string(&path)?;
            serde_json::from_str(&content).map_err(|e| {
                // The parser's error stays the cause: the log takes the place from it.
                let failed = format!("Failed to parse {}: {e}", path.display());
                anyhow::Error::new(e).context(failed)
            })
        })
        .collect()
}

fn load_fixed_providers() -> Result<Vec<DeclarativeProviderConfig>> {
    let mut res = Vec::new();
    for file in FIXED_PROVIDERS.files() {
        if file.path().extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }

        let content = file
            .contents_utf8()
            .ok_or_else(|| anyhow::anyhow!("Failed to read file as UTF-8: {:?}", file.path()))?;

        let config: DeclarativeProviderConfig = serde_json::from_str(content)?;
        res.push(config)
    }

    Ok(res)
}

/// The models a bundled declarative provider ships in its JSON, before any
/// live catalog is merged in.
#[cfg(test)]
pub(crate) fn bundled_models(provider: &str) -> Vec<crate::providers::base::ModelInfo> {
    load_fixed_providers()
        .expect("bundled declarative providers must parse")
        .into_iter()
        .find(|config| config.name == provider)
        .map(|config| config.models)
        .unwrap_or_default()
}

/// Read every declarative credential reference without relying on the cached
/// registry, which may predate a provider configuration edit.
pub fn credential_references() -> Result<Vec<(String, String)>> {
    let mut providers: Vec<DeclarativeProviderConfig> = Vec::new();
    let directory = custom_providers_dir();
    match std::fs::read_dir(directory) {
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                if path.extension().and_then(|extension| extension.to_str()) == Some("json") {
                    providers.push(serde_json::from_str(&std::fs::read_to_string(path)?)?);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    providers.extend(load_fixed_providers()?);
    Ok(providers
        .into_iter()
        .map(|provider| (provider.api_key_env, provider.name))
        .collect())
}

pub fn register_declarative_providers(
    registry: &mut crate::providers::provider_registry::ProviderRegistry,
) -> Result<()> {
    let dir = custom_providers_dir();
    let custom_providers = load_custom_providers(&dir)?;
    let fixed_providers = load_fixed_providers()?;
    for mut config in fixed_providers {
        // A bundled provider with a live catalog (Baseten) registers the
        // catalog's models; `refresh_custom_providers` re-runs this when the
        // daemon fetches a new one.
        config.models = crate::providers::live_catalog::merged_models(&config.name, config.models);
        register_declarative_provider(registry, config, ProviderType::Declarative);
    }

    for config in custom_providers {
        register_declarative_provider(registry, config, ProviderType::Custom);
    }

    Ok(())
}

pub fn register_declarative_provider(
    registry: &mut crate::providers::provider_registry::ProviderRegistry,
    config: DeclarativeProviderConfig,
    provider_type: ProviderType,
) {
    let config_clone = config.clone();

    match config.engine {
        ProviderEngine::OpenAI => {
            registry.register_with_name::<OpenAiProvider, _>(
                &config,
                provider_type,
                move |model| OpenAiProvider::from_custom_config(model, config_clone.clone()),
            );
        }
        ProviderEngine::Ollama => {
            registry.register_with_name::<OllamaProvider, _>(
                &config,
                provider_type,
                move |model| OllamaProvider::from_custom_config(model, config_clone.clone()),
            );
        }
        ProviderEngine::Anthropic => {
            registry.register_with_name::<AnthropicProvider, _>(
                &config,
                provider_type,
                move |model| AnthropicProvider::from_custom_config(model, config_clone.clone()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A malformed JSON in `providers/declarative/` fails
    /// `load_fixed_providers` wholesale, silently dropping every fixed
    /// provider — this test is the guard that keeps the bundled set parsing.
    #[test]
    fn fixed_providers_parse_and_include_moonshot() {
        let providers = load_fixed_providers().expect("bundled declarative providers must parse");

        let moonshot = providers
            .iter()
            .find(|p| p.name == "moonshot")
            .expect("moonshot.json is bundled");
        assert!(matches!(moonshot.engine, ProviderEngine::OpenAI));
        assert_eq!(moonshot.display_name, "Moonshot AI (Kimi)");
        assert_eq!(moonshot.api_key_env, "MOONSHOT_API_KEY");
        assert_eq!(moonshot.base_url, "https://api.moonshot.ai/v1");
        assert_eq!(moonshot.supports_streaming, Some(true));

        // K3.1 Pro is the daily default; native-platform limits and rates
        // remain distinct from hosted Kimi routes (platform.kimi.ai, 2026-11-17).
        let names: Vec<&str> = moonshot.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "kimi-k3.1-pro",
                "kimi-k3.1-pro-highspeed",
                "kimi-k3",
                "kimi-k2.7-code",
                "kimi-k2.7-code-highspeed",
                "kimi-k2.6"
            ]
        );

        // Real token costs so pricing flows from provider metadata
        // (pricing_from_provider_metadata) with no pricing.rs entry.
        // Direct-platform K3.1 Pro rates are $2/$10 and highspeed $4/$20
        // per MTok; older cards retain their existing rates.
        for model in &moonshot.models {
            let want_context = match model.name.as_str() {
                "kimi-k3.1-pro" | "kimi-k3.1-pro-highspeed" => 1_000_000,
                "kimi-k3" => 1_048_576,
                _ => 262_144,
            };
            assert_eq!(model.context_limit, want_context, "{}", model.name);
            let input = model.input_token_cost.expect("input cost set");
            let output = model.output_token_cost.expect("output cost set");
            let (want_in, want_out) = match model.name.as_str() {
                "kimi-k3.1-pro" => (2.00 / 1_000_000.0, 10.00 / 1_000_000.0),
                "kimi-k3.1-pro-highspeed" => (4.00 / 1_000_000.0, 20.00 / 1_000_000.0),
                "kimi-k3" => (3.00 / 1_000_000.0, 15.00 / 1_000_000.0),
                "kimi-k2.7-code-highspeed" => (1.90 / 1_000_000.0, 8.00 / 1_000_000.0),
                _ => (0.95 / 1_000_000.0, 4.00 / 1_000_000.0),
            };
            assert!((input - want_in).abs() < 1e-15, "{}", model.name);
            assert!((output - want_out).abs() < 1e-15, "{}", model.name);

            // Vision: per Moonshot's platform docs ("Use the Kimi Vision
            // Model", platform.kimi.ai, verified 2026-07 and again
            // 2026-09-25), kimi-k2.6 and kimi-k2.7-code accept image input in
            // png/jpeg/webp/gif, K3 takes image and video, and
            // kimi-k2.7-code-highspeed is listed under "Multi-modal Model".
            // Without this declaration the metadata reports None and the
            // desktop rejects image attachments.
            assert_eq!(
                model.supports_vision,
                Some(true),
                "{}: must declare vision",
                model.name
            );
            let mimes = model
                .supported_input_mime_types
                .as_ref()
                .unwrap_or_else(|| panic!("{}: image MIME types declared", model.name));
            for mime in ["image/png", "image/jpeg", "image/webp", "image/gif"] {
                assert!(mimes.contains(&mime.to_string()), "{}: {mime}", model.name);
            }
        }
    }

    /// The sync pricing table (`providers::pricing`, used by the CLI cost
    /// line and `/config/pricing`) and this declarative metadata (preferred
    /// by the async resolved path) must agree for every model EITHER side
    /// ships — a drift silently forks cost reports between the two paths.
    ///
    /// Bidirectional and full-field: every JSON model must be priced
    /// identically on the sync path (rates, currency, cache rates, context),
    /// and every sync-table entry must still exist in the JSON — so removing
    /// or repricing a model on one side only, or forking the currency,
    /// fails here instead of shipping divergent prices.
    #[test]
    fn moonshot_sync_pricing_matches_declarative_metadata() {
        let names: Vec<&str> = crate::providers::pricing::MOONSHOT_SYNC_PRICING
            .iter()
            .map(|row| row.0)
            .collect();
        assert_sync_pricing_matches_declarative_metadata("moonshot", &names);
    }

    #[test]
    fn baseten_sync_pricing_matches_declarative_metadata() {
        let names: Vec<&str> = crate::providers::pricing::BASETEN_SYNC_PRICING
            .iter()
            .map(|row| row.0)
            .collect();
        assert_sync_pricing_matches_declarative_metadata("baseten", &names);
    }

    /// The body of the two guards above. The sync path lowercases the model
    /// id before lookup, so a sync row matches its JSON model case-blind
    /// (Baseten's ids are mixed-case, and the API needs them that way).
    fn assert_sync_pricing_matches_declarative_metadata(provider: &str, sync_names: &[&str]) {
        let providers = load_fixed_providers().expect("bundled declarative providers must parse");
        let bundled = providers
            .iter()
            .find(|p| p.name == provider)
            .unwrap_or_else(|| panic!("{provider}.json is bundled"));

        assert!(!bundled.models.is_empty());
        // Direction 1: every JSON model is priced on the sync path with the
        // exact same full pricing record.
        for model in &bundled.models {
            let sync = crate::providers::pricing::provider_model_pricing(provider, &model.name)
                .unwrap_or_else(|| panic!("{} must be priced on the sync path too", model.name));
            let meta_in = model.input_token_cost.expect("input cost set");
            let meta_out = model.output_token_cost.expect("output cost set");
            assert!(
                (sync.input_token_cost - meta_in).abs() < 1e-15,
                "{}: sync input {} != metadata {}",
                model.name,
                sync.input_token_cost,
                meta_in
            );
            assert!(
                (sync.output_token_cost - meta_out).abs() < 1e-15,
                "{}: sync output {} != metadata {}",
                model.name,
                sync.output_token_cost,
                meta_out
            );
            assert_eq!(
                sync.currency,
                model.currency.clone().unwrap_or_else(|| "$".to_string()),
                "{}: the two paths must bill in the same currency",
                model.name
            );
            // The JSON has no cache fields; the async path takes them from
            // the sync table once the rates above agree. Resolve it the way
            // that path does, and the two must land on the same cache rates —
            // otherwise cached-turn costs fork between the two paths.
            let resolved = crate::providers::pricing::with_cache_rates_from(
                crate::providers::pricing::ProviderModelPricing {
                    input_token_cost: meta_in,
                    output_token_cost: meta_out,
                    cache_read_cost: None,
                    cache_write_cost: None,
                    currency: model.currency.clone().unwrap_or_else(|| "$".to_string()),
                    context_length: u32::try_from(model.context_limit).ok(),
                },
                Some(&sync),
            );
            assert_eq!(
                (resolved.cache_read_cost, resolved.cache_write_cost),
                (sync.cache_read_cost, sync.cache_write_cost),
                "{}: the async path must carry the sync path's cache rates",
                model.name
            );
            assert_eq!(
                sync.context_length,
                u32::try_from(model.context_limit).ok(),
                "{}",
                model.name
            );
        }

        // Direction 2: every sync-table entry still exists in the JSON.
        // Removing a model from the JSON while the hardcoded table keeps
        // pricing it would leave the sync path serving a phantom model.
        for &name in sync_names {
            assert!(
                bundled
                    .models
                    .iter()
                    .any(|m| m.name.eq_ignore_ascii_case(name)),
                "{name}: priced in the {provider} sync table but missing from \
                 {provider}.json; remove it from the sync table or restore it in the JSON"
            );
        }
    }

    /// `display_name` is what the provider catalog PRINTS, so a note-to-self
    /// left in one ships to every user. `groq.json` carried
    /// `"display_name": "Groq (d)"` — a leftover marker (the other four
    /// bundled providers are clean), and the Public tab of the catalog listed
    /// **"Groq (d)"** through at least v1.90.2.
    ///
    /// The shape is what is banned, not the one string: a trailing
    /// parenthesised **single letter** is a marker, never a name. Real
    /// parentheses in a display name are words and stay legal — `Moonshot AI
    /// (Kimi)` is the bundled proof, and it is asserted here so a future
    /// tightening of this rule has to notice it.
    #[test]
    fn no_bundled_display_name_carries_a_single_letter_marker() {
        let providers = load_fixed_providers().expect("bundled declarative providers must parse");
        assert!(
            providers.len() >= 5,
            "expected the bundled set to load; got {}",
            providers.len()
        );

        for provider in &providers {
            let name = provider.display_name.trim();
            assert!(
                !name.is_empty(),
                "{}: display_name must not be empty",
                provider.name
            );
            // `rsplit_once`, not an index: slicing a `&str` by a byte offset can
            // split a multi-byte character, which is what `clippy::string_slice`
            // is there to stop. A display name is user-visible text and can hold
            // any character at all.
            if let Some(inner) = name
                .strip_suffix(')')
                .and_then(|rest| rest.rsplit_once('(').map(|(_, inner)| inner))
            {
                assert!(
                    inner.chars().count() != 1,
                    "{}: display_name {name:?} ends in a parenthesised single letter — that is a \
                     leftover marker, not a name (groq.json shipped \"Groq (d)\")",
                    provider.name
                );
            }
        }

        // The two ends of the rule, pinned by name so neither can drift.
        let groq = providers
            .iter()
            .find(|p| p.name == "groq")
            .expect("groq.json is bundled");
        assert_eq!(groq.display_name, "Groq");
        let moonshot = providers
            .iter()
            .find(|p| p.name == "moonshot")
            .expect("moonshot.json is bundled");
        assert_eq!(
            moonshot.display_name, "Moonshot AI (Kimi)",
            "a multi-letter parenthetical is a name, not a marker, and stays legal"
        );
    }

    fn bundled(providers: &[DeclarativeProviderConfig], name: &str) -> Vec<String> {
        providers
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name}.json is bundled"))
            .models
            .iter()
            .map(|m| m.name.clone())
            .collect()
    }

    /// The bundled catalogs as of the 2026-09-25 refresh. The first entry is
    /// the provider's default (`register_with_name` takes `models.first()`),
    /// and the desktop's model switcher preselects it too, so the order is
    /// load-bearing, not cosmetic.
    ///
    /// Every id retired upstream is named with its date, because a retired id
    /// that stays listed is worse than a missing one: the picker offers it and
    /// the first request fails.
    #[test]
    fn bundled_catalogs_list_current_models_default_first() {
        let providers = load_fixed_providers().expect("bundled declarative providers must parse");

        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                // Baseten Model APIs (overview/pricing, read 2026-11-17). GLM
                // 5.3 remains Baseten's quickstart model. Left out:
                // Beam rejects any multi-turn request whose assistant turns
                // lack `reasoning_content`, which only Moonshot replays, and
                // SID-1's 32,768-token window is smaller than Biorouter's own
                // instructions plus tool schemas.
                "baseten",
                &[
                    "zai-org/GLM-5.3",
                    "zai-org/GLM-5.3-Fast",
                    "zai-org/GLM-5.3-Flash",
                    "moonshotai/Kimi-K3.1-Pro",
                    "moonshotai/Kimi-K3",
                    "deepseek-ai/DeepSeek-V4.1-Flash",
                    "deepseek-ai/DeepSeek-V4.1-Flash-1017",
                    "deepseek-ai/DeepSeek-V4-Pro-0813",
                    "meta-models/muse-spark-open",
                    "nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B",
                    "nvidia/NVIDIA-Nemotron-3-Ultra-550B-A55B",
                    "openai/gpt-oss-120b",
                ],
                &["reflection/Beam-1.0", "sid/sid-1"],
            ),
            (
                // deepseek-flash is DeepSeek-V4.1-Flash (GA 2026-09-10), the id
                // DeepSeek tells users to adopt. deepseek-chat and
                // deepseek-reasoner were discontinued 2026-07-24; V4-Flash was
                // retired 2026-09-10 and its name is only temporarily routed to
                // V4.1-Flash (api-docs.deepseek.com, read 2026-09-24).
                "custom_deepseek",
                &["deepseek-flash", "deepseek-v4-pro"],
                &["deepseek-chat", "deepseek-reasoner", "deepseek-v4-flash"],
            ),
            (
                // groq/compound and compound-mini were decommissioned
                // 2026-09-21; both Llama models shut down for free and
                // developer tiers on 2026-08-16 and are enterprise-only now.
                // qwen/qwen3.8-27b (preview) replaces qwen/qwen3.6-27b.
                "groq",
                &[
                    "openai/gpt-oss-120b",
                    "qwen/qwen3.8-27b",
                    "openai/gpt-oss-20b",
                    "openai/gpt-oss-safeguard-20b",
                ],
                &[
                    "groq/compound",
                    "groq/compound-mini",
                    "llama-3.1-8b-instant",
                    "llama-3.3-70b-versatile",
                ],
            ),
            (
                // Mercury 3 is the current chat model. Inception stops API
                // requests after 2026-12-28; the provider description discloses it.
                "inception",
                &["mercury-3", "mercury-2.5", "mercury-2"],
                &[
                    "mercury-coder",
                    "mercury-decide",
                    "mercury-edit-2",
                    "mercury-voice",
                ],
            ),
            (
                // Large 4 leads current selections. Medium 3.5 remains the
                // replacement for retired Medium 3.1, Devstral 2 and Magistral.
                "mistral",
                &[
                    "mistral-large-4",
                    "mistral-medium-3-5",
                    "mistral-large-2512",
                    "mistral-small-2603",
                    "ministral-14b-2512",
                    "ministral-8b-2512",
                    "ministral-3b-2512",
                    "mistral-medium-latest",
                    "codestral-2508",
                ],
                &[
                    "mistral-medium-2508",
                    "devstral-2512",
                    "magistral-medium-2509",
                ],
            ),
            (
                "moonshot",
                &[
                    "kimi-k3.1-pro",
                    "kimi-k3.1-pro-highspeed",
                    "kimi-k3",
                    "kimi-k2.7-code",
                    "kimi-k2.7-code-highspeed",
                    "kimi-k2.6",
                ],
                &["kimi-k2.5"],
            ),
            (
                // Ids from TrustedRouter's public `/v1/models` (read
                // 2026-12-29). GPT-6 and Gemini 3+ are left out until a tool
                // call through them is checked on Chat Completions.
                "trustedrouter",
                &[
                    "z-ai/glm-5.3",
                    "trustedrouter/confidential",
                    "moonshotai/kimi-k3.1-pro",
                    "moonshotai/kimi-k3",
                    "deepseek/deepseek-v4.1-flash",
                    "deepseek/deepseek-v4-pro",
                    "qwen/qwen3-coder-next",
                    "openai/gpt-oss-120b",
                    "anthropic/claude-opus-5.5",
                    "anthropic/claude-sonnet-5.5",
                    "anthropic/claude-haiku-5.5",
                ],
                &[],
            ),
        ];

        for (provider, want, retired) in cases {
            let names = bundled(&providers, provider);
            assert_eq!(names, *want, "{provider}: catalog or default drifted");
            for id in *retired {
                assert!(
                    !names.iter().any(|n| n == id),
                    "{provider}: {id} is retired upstream and must not be offered"
                );
            }
        }

        // Each bundled window must be the registry's own entry for that id —
        // not an approximation, and not one inherited from a substring
        // pattern. `tests/context_windows.rs` checks the same thing across
        // every provider; this keeps the failure next to the JSON.
        for provider in &providers {
            for model in &provider.models {
                assert!(
                    crate::model::ModelConfig::has_declared_context_window(&model.name),
                    "{}/{}: no MODEL_CONTEXT_WINDOWS entry",
                    provider.name,
                    model.name
                );
                assert_eq!(
                    model.context_limit,
                    crate::model::ModelConfig::context_window_for(&model.name),
                    "{}/{}",
                    provider.name,
                    model.name
                );
            }
        }
    }

    /// Which bundled models take images, per each vendor's own model page
    /// (read 2026-09-24/25). A model left out of this table must not claim
    /// vision, and one in it must declare the MIME types the desktop uses to
    /// accept an attachment — `supports_vision` alone leaves the picker to
    /// guess.
    #[test]
    fn bundled_vision_declarations_follow_vendor_docs() {
        let providers = load_fixed_providers().expect("bundled declarative providers must parse");

        let vision: &[(&str, &str)] = &[
            // Baseten's `/v1/models` lists `image` in these models'
            // `input_modalities`; DeepSeek V4 Pro, Nemotron Ultra and GPT OSS
            // 120B are text-only there.
            ("baseten", "zai-org/GLM-5.3"),
            ("baseten", "zai-org/GLM-5.3-Fast"),
            ("baseten", "zai-org/GLM-5.3-Flash"),
            ("baseten", "moonshotai/Kimi-K3.1-Pro"),
            ("baseten", "moonshotai/Kimi-K3"),
            ("baseten", "deepseek-ai/DeepSeek-V4.1-Flash"),
            ("baseten", "deepseek-ai/DeepSeek-V4.1-Flash-1017"),
            ("baseten", "meta-models/muse-spark-open"),
            ("baseten", "nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B"),
            // DeepSeek's pricing table lists vision for deepseek-flash and
            // "Not supported" for deepseek-v4-pro.
            ("custom_deepseek", "deepseek-flash"),
            // Groq: text plus up to 3 images per request.
            ("groq", "qwen/qwen3.8-27b"),
            // Mistral documents these as multimodal; codestral-2508 is
            // text-only. mistral-medium-latest is an alias of Medium 3.5.
            ("mistral", "mistral-large-4"),
            ("mistral", "mistral-medium-3-5"),
            ("mistral", "mistral-large-2512"),
            ("mistral", "mistral-small-2603"),
            ("mistral", "ministral-14b-2512"),
            ("mistral", "ministral-8b-2512"),
            ("mistral", "ministral-3b-2512"),
            ("mistral", "mistral-medium-latest"),
            ("moonshot", "kimi-k3.1-pro"),
            ("moonshot", "kimi-k3.1-pro-highspeed"),
            ("moonshot", "kimi-k3"),
            ("moonshot", "kimi-k2.7-code"),
            ("moonshot", "kimi-k2.7-code-highspeed"),
            ("moonshot", "kimi-k2.6"),
            // TrustedRouter: `image` in `input_modalities` on `/v1/models`.
            // GLM 5.3 lists it too, but few of its routes take images.
            ("trustedrouter", "moonshotai/kimi-k3.1-pro"),
            ("trustedrouter", "moonshotai/kimi-k3"),
            ("trustedrouter", "deepseek/deepseek-v4.1-flash"),
            ("trustedrouter", "anthropic/claude-opus-5.5"),
            ("trustedrouter", "anthropic/claude-sonnet-5.5"),
            ("trustedrouter", "anthropic/claude-haiku-5.5"),
        ];

        for provider in &providers {
            for model in &provider.models {
                let expected = vision
                    .iter()
                    .any(|(p, m)| *p == provider.name && *m == model.name);
                if expected {
                    assert_eq!(
                        model.supports_vision,
                        Some(true),
                        "{}/{} takes images",
                        provider.name,
                        model.name
                    );
                    let mimes = model
                        .supported_input_mime_types
                        .as_ref()
                        .unwrap_or_else(|| {
                            panic!(
                                "{}/{}: image MIME types declared",
                                provider.name, model.name
                            )
                        });
                    for mime in ["image/png", "image/jpeg"] {
                        assert!(
                            mimes.iter().any(|m| m == mime),
                            "{}/{}: {mime}",
                            provider.name,
                            model.name
                        );
                    }
                } else {
                    assert_ne!(
                        model.supports_vision,
                        Some(true),
                        "{}/{} is text-only",
                        provider.name,
                        model.name
                    );
                }
            }
        }
    }

    /// Kimi K3 fixes `temperature` at 1.0 and `top_p` at 0.95 and rejects any
    /// other value; thinking is always on and `reasoning_effort` takes only
    /// low/high/max (platform.kimi.ai, read 2026-09-25). The OpenAI engine this
    /// provider runs on CAN carry a temperature — Quick effort fills 0.0 when
    /// nothing is pinned, and `BIOROUTER_TEMPERATURE` or a provider preset pins
    /// one — and `formats::openai::model_rejects_sampling_params` is what drops
    /// it for K3 whatever its source. `top_p`/`top_k` are never sent, and K3 is
    /// not a `reasoning_effort` model on this engine.
    ///
    /// ⚠ This comment used to say the engine sends `temperature` only when the
    /// operator set `BIOROUTER_TEMPERATURE`, and the test built only the
    /// default request, so it exercised neither the Quick path nor the gate —
    /// the gate could be removed with this test still green while every Quick
    /// turn on K3 got a 400. It now drives the default, Quick and a pinned
    /// temperature through the id this catalog ships.
    #[test]
    fn kimi_k3_default_request_sends_no_sampling_overrides() {
        use crate::agents::effort::ReasoningEffort;
        use crate::model::ModelConfig;

        let default = ModelConfig::new_or_fail("kimi-k3").with_temperature(None);
        let quick = ReasoningEffort::Quick.apply_to_model(default.clone());
        assert!(quick.temperature.is_some(), "Quick fills a temperature");
        let pinned = ModelConfig::new_or_fail("kimi-k3").with_temperature(Some(0.7));

        for (label, model) in [("default", default), ("quick", quick), ("pinned", pinned)] {
            let payload = crate::providers::formats::openai::create_request(
                &model,
                "system",
                &[],
                &[],
                &crate::providers::utils::ImageFormat::OpenAi,
                true,
            )
            .expect("request builds");

            assert_eq!(payload["model"], "kimi-k3");
            for key in ["temperature", "top_p", "top_k", "reasoning_effort"] {
                assert!(
                    payload.get(key).is_none(),
                    "{label}: kimi-k3 rejects a non-default {key}; got {payload}"
                );
            }
        }
    }

    /// T3-SH-3: a declarative provider's key was saved with no check, so a
    /// made-up Groq key replaced the working one and showed Configured.
    mod typed_key_check {
        use super::*;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

        /// Groq's bundled entry, pointed at `server`.
        fn groq_at(server: &MockServer) -> DeclarativeProviderConfig {
            let mut config = load_provider("groq").expect("groq is bundled").config;
            config.base_url = format!("{}/openai/v1/chat/completions", server.uri());
            config
        }

        #[tokio::test]
        async fn a_key_the_provider_refuses_is_named_in_its_words() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/openai/v1/models"))
                .and(header("authorization", "Bearer gsk_wrong"))
                .respond_with(
                    ResponseTemplate::new(401).set_body_json(
                        serde_json::json!({"error": {"message": "Invalid API Key"}}),
                    ),
                )
                .expect(1)
                .mount(&server)
                .await;
            let refusal = typed_key_rejection(groq_at(&server), "gsk_wrong", WAIT)
                .await
                .expect("a key the provider refuses is refused");
            assert!(refusal.contains("Invalid API Key"), "{refusal}");
        }

        #[tokio::test]
        async fn a_key_the_provider_accepts_passes() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/openai/v1/models"))
                .and(header("authorization", "Bearer 1234567890"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(
                        serde_json::json!({"data": [{"id": "openai/gpt-oss-120b"}]}),
                    ),
                )
                .expect(1)
                .mount(&server)
                .await;
            // All digits, as typed: the check must send exactly this, not a
            // number and not a quoted string.
            assert_eq!(
                typed_key_rejection(groq_at(&server), "1234567890", WAIT).await,
                None
            );
        }

        #[tokio::test]
        async fn a_provider_that_does_not_answer_says_nothing_about_the_key() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(503))
                .mount(&server)
                .await;
            assert_eq!(
                typed_key_rejection(groq_at(&server), "gsk_any", WAIT).await,
                None
            );

            let slow = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(
                    ResponseTemplate::new(401).set_delay(std::time::Duration::from_secs(3)),
                )
                .mount(&slow)
                .await;
            assert_eq!(
                typed_key_rejection(
                    groq_at(&slow),
                    "gsk_any",
                    std::time::Duration::from_millis(200)
                )
                .await,
                None,
                "an answer that comes too late is no answer"
            );
        }

        #[test]
        fn an_update_of_a_bundled_provider_keeps_its_own_url() {
            let config = config_for_updated_provider(
                "groq",
                "anthropic_compatible",
                "https://elsewhere.example".into(),
            )
            .expect("groq loads");
            assert_eq!(
                config.base_url,
                "https://api.groq.com/openai/v1/chat/completions"
            );
            assert!(matches!(config.engine, ProviderEngine::OpenAI));
        }
    }

    #[test]
    fn a_provider_file_that_does_not_parse_stays_out_of_the_log() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mine.json"), r#"{"models": "zebraword"}"#).unwrap();
        let error = load_custom_providers(dir.path()).unwrap_err();
        assert!(error.to_string().contains("zebraword"), "{error}");
        assert_eq!(
            crate::logging::error_kind(&error),
            "a value of the wrong kind at line 1 column 22"
        );
    }
}
