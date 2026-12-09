//! Where a target's key would go, and the one destination rule the HTTP config
//! routes apply.
//!
//! Two answers live here, and both are the only definition of what they decide:
//!
//! - [`leaves_destination_unchanged`] and [`declared_defaults`]: whether a
//!   change to a destination key ([`crate::providers::is_destination_key`])
//!   moves where a provider sends its requests.
//!   [`crate::settings::write_gate::destination_change_refusal`], which
//!   `/config/upsert` and `/config/remove` ask, calls them; they moved here from
//!   `routes/config_management.rs` with no change in what they answer, so a later
//!   card writer applies the same rule, and agent settings S2 moved the gate that
//!   calls them beside them in this crate.
//! - [`describe`]: the address a provider, decision or chat target's key goes
//!   to now, whether that is the address the provider declares, and the one
//!   plain line a person reads before a check sends the key. Every surface that
//!   names an address (the Models page's `ProviderLine`, `biorouter models
//!   check`, the chat's cards) shows this answer.
//!
//! ⚠ Nothing here sends a request. A record of past addresses, a fingerprint
//! of the configuration and an address a person must retype were all
//! considered and removed (design decision 10, reversed): the address is
//! shown, and a person who reads it decides.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::config::{Config, ConfigError};
use crate::providers::base::{ProviderMetadata, ProviderType};

/// What an HTTP config route is about to do to a key.
#[derive(Clone, Copy, Debug)]
pub enum DestinationChange<'a> {
    Write(&'a Value),
    Remove { is_secret: bool },
}

/// Every default a registered provider declares for `key` (`None` for one that
/// declares the key with no default). `AWS_REGION` has two, and they differ.
pub async fn declared_defaults(key: &str) -> Vec<Option<String>> {
    crate::providers::providers()
        .await
        .into_iter()
        .flat_map(|(metadata, _)| metadata.config_keys)
        .filter(|declared| declared.name.eq_ignore_ascii_case(key))
        .map(|declared| declared.default)
        .collect()
}

/// Whether `change` leaves `key` resolving to what it resolves to now. Anything
/// this cannot read counts as a move.
///
/// A write is unchanged when the key already resolves (environment or file) to
/// that value, or resolves to nothing and the value is the default of every
/// provider that declares the key. A removal is unchanged when there is nothing
/// stored where it removes from, or what is stored there is that default.
pub fn leaves_destination_unchanged(
    config: &Config,
    key: &str,
    change: DestinationChange<'_>,
    defaults: &[Option<String>],
) -> bool {
    let is_every_default = |value: &Value| {
        !defaults.is_empty()
            && defaults
                .iter()
                .all(|default| default.as_deref() == Some(setting_text(value).as_str()))
    };
    let stored = match change {
        DestinationChange::Write(value) => {
            return match config.get_param::<Value>(key) {
                Ok(current) => setting_text(&current) == setting_text(value),
                Err(ConfigError::NotFound(_)) => is_every_default(value),
                Err(_) => false,
            };
        }
        DestinationChange::Remove { is_secret: true } => config.get_secret::<Value>(key),
        DestinationChange::Remove { is_secret: false } => match config.all_values() {
            Ok(values) => values
                .get(key)
                .cloned()
                .ok_or_else(|| ConfigError::NotFound(key.to_string())),
            Err(error) => Err(error),
        },
    };
    match stored {
        Ok(value) => is_every_default(&value),
        Err(ConfigError::NotFound(_)) => true,
        Err(_) => false,
    }
}

/// A setting's value as text, so `11543` and `"11543"` compare equal: the
/// settings form writes a numeric-default key as a number, and an older save
/// left it quoted.
pub fn setting_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

/// Whether the address a target resolves to is the one its provider declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DestinationDefault {
    /// Every destination key equals the default the provider declares (or is
    /// unset, which resolves to it).
    Default,
    /// At least one destination key resolves somewhere other than the default
    /// the provider declares. `default_host` is the declared address.
    NotDefault { default_host: Option<String> },
    /// The provider declares no default for its address: Azure OpenAI's
    /// endpoint (the person's own resource) or a custom provider's `base_url`.
    /// Never reported as `Default`, and gets no warning line: there is nothing
    /// to compare against, so the shown host is what tells the person.
    NoDeclaredDefault,
}

/// Where a target's key would go now. Never a key's value: `key_names` are
/// names only, and `host` is an address the configuration names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Destination {
    /// The address requests go to, without a scheme (`api.openai.com`), or
    /// `None` for a target that sends nowhere a person names (a coding agent's
    /// own CLI, a speech model).
    pub host: Option<String>,
    pub default: DestinationDefault,
    /// The secrets the target sends, by name.
    pub key_names: Vec<String>,
    /// One plain line, or none: "Sends your key to X, not Y." for an address
    /// that is not the default, or "Sends the key saved for Anthropic." for a
    /// custom provider whose key belongs to another provider.
    pub note: Option<String>,
}

/// One destination key of a provider as [`judge`] reads it.
#[derive(Debug, Clone)]
pub struct ResolvedKey {
    pub name: String,
    pub declared_default: Option<String>,
    /// What the key resolves to now (environment, then file), or `None`.
    pub current: Option<String>,
}

/// The host part of an address for a person to read: `https://api.openai.com/v1`
/// becomes `api.openai.com`, with a port kept when one is named. Text that is
/// not a URL is returned trimmed.
pub fn display_host(address: &str) -> String {
    let trimmed = address.trim();
    match url::Url::parse(trimmed) {
        Ok(url) if url.host_str().is_some() => {
            let host = url.host_str().unwrap_or_default();
            match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
        _ => trimmed.trim_end_matches('/').to_string(),
    }
}

/// Whether `name` is one of the keys that names a host rather than a path, a
/// region or a program. The first such key a provider declares is the address
/// its row shows.
fn names_a_host(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.ends_with("_HOST")
        || upper.ends_with("_ENDPOINT")
        || upper.starts_with("AWS_ENDPOINT_URL")
}

/// The pure half of [`describe`]: the destination of a provider whose
/// destination keys resolve as `keys`, which sends `key_names`, given whether
/// its key is saved for another provider (`borrowed_from`, that provider's
/// display name).
pub fn judge(
    keys: &[ResolvedKey],
    host_override: Option<String>,
    key_names: Vec<String>,
    borrowed_from: Option<String>,
) -> Destination {
    let host_key = keys
        .iter()
        .find(|key| names_a_host(&key.name))
        .or_else(|| keys.first());
    let resolved = |key: &ResolvedKey| key.current.clone().or(key.declared_default.clone());
    let host = host_override.or_else(|| host_key.and_then(resolved).map(|a| display_host(&a)));

    let moved = keys
        .iter()
        .find(|key| match (&key.current, &key.declared_default) {
            (Some(current), Some(default)) => current.trim() != default.trim(),
            _ => false,
        });
    let default = if let Some(moved) = moved {
        let default_host = host_key
            .filter(|key| key.declared_default.is_some())
            .or(Some(moved))
            .and_then(|key| key.declared_default.as_deref())
            .map(display_host);
        DestinationDefault::NotDefault { default_host }
    } else if keys
        .iter()
        .any(|key| key.declared_default.is_none() && key.current.is_some())
        || (keys.is_empty() && host.is_some())
        || host_key.is_some_and(|key| key.declared_default.is_none())
    {
        DestinationDefault::NoDeclaredDefault
    } else {
        DestinationDefault::Default
    };

    let note = if key_names.is_empty() {
        None
    } else if let Some(owner) = borrowed_from {
        Some(format!("Sends the key saved for {owner}."))
    } else {
        match (&default, &host) {
            (
                DestinationDefault::NotDefault {
                    default_host: Some(default_host),
                },
                Some(host),
            ) => Some(format!("Sends your key to {host}, not {default_host}.")),
            (DestinationDefault::NotDefault { default_host: None }, Some(host)) => Some(format!(
                "Sends your key to {host}, not the provider's own address."
            )),
            _ => None,
        }
    };

    Destination {
        host,
        default,
        key_names,
        note,
    }
}

/// What a destination key resolves to now, from the environment or the file,
/// or `None` when it is not set.
fn current_value(config: &Config, key: &str) -> Option<String> {
    config
        .get_param::<Value>(key)
        .ok()
        .map(|value| setting_text(&value))
        .filter(|text| !text.trim().is_empty())
}

/// The current value of `key` for `target`: an account's (`openai@work`) own saved
/// setting and never the global one, or the global value for a provider's main setup.
pub(crate) fn target_value(config: &Config, target: &str, key: &str) -> Option<String> {
    use crate::providers::provider_profiles::{get_profile, parse_profile_selector};
    match parse_profile_selector(target) {
        Ok(Some(_)) => get_profile(target)
            .ok()
            .and_then(|profile| profile.settings.get(key).cloned())
            .filter(|text| !text.trim().is_empty()),
        _ => current_value(config, key),
    }
}

/// The regional host an AWS provider signs requests for, when no endpoint
/// override names one.
fn aws_regional_host(provider: &str, config: &Config, keys: &[ResolvedKey]) -> Option<String> {
    let region = keys
        .iter()
        .find(|key| key.name == "AWS_REGION")
        .and_then(|key| key.current.clone().or(key.declared_default.clone()))?;
    let profile = target_value(config, provider, "AWS_PROFILE");
    let service = match crate::providers::provider_profiles::canonical_provider_name(provider) {
        "sagemaker_tgi" => format!("runtime.sagemaker.{region}.amazonaws.com"),
        _ => format!("bedrock-runtime.{region}.amazonaws.com"),
    };
    Some(match profile {
        Some(profile) => format!("{service} (AWS profile {profile})"),
        None => service,
    })
}

/// Where a Versa provider sends its requests.
pub(crate) struct VersaAddress {
    /// The setting that moves it. No Versa setup form declares it (the form asks for keys
    /// alone), so it is not among the provider's declared keys.
    pub key: &'static str,
    /// UCSF's gateway, where it ships.
    pub shipped: &'static str,
    /// Where it goes now.
    pub current: String,
}

/// Where the Versa provider `provider` sends its requests now, or `None` for any other
/// provider. An account profile (`versa_azure@lab`) reads the address saved in it and no other.
pub(crate) fn versa_address(provider: &str) -> Option<VersaAddress> {
    use crate::providers::provider_profiles::{canonical_provider_name, get_profile};
    let base = canonical_provider_name(provider);
    let (key, shipped, configured): (_, _, fn(&Config) -> String) = match base {
        "versa_azure" => {
            use crate::providers::versa_azure::{configured_endpoint, VERSA_AZURE_ENDPOINT};
            (
                "VERSA_AZURE_ENDPOINT",
                VERSA_AZURE_ENDPOINT,
                configured_endpoint,
            )
        }
        #[cfg(feature = "aws-providers")]
        "versa_bedrock" => {
            use crate::providers::versa_bedrock::{
                configured_endpoint, VERSA_BEDROCK_DEFAULT_ENDPOINT,
            };
            (
                "VERSA_BEDROCK_ENDPOINT",
                VERSA_BEDROCK_DEFAULT_ENDPOINT,
                configured_endpoint,
            )
        }
        _ => return None,
    };
    let current = if base == provider {
        configured(Config::global())
    } else {
        get_profile(provider)
            .ok()
            .and_then(|profile| profile.settings.get(key).cloned())
            .filter(|address| !address.trim().is_empty())
            .unwrap_or_else(|| shipped.to_string())
    };
    Some(VersaAddress {
        key,
        shipped,
        current,
    })
}

/// Where `metadata`'s key goes now, read from the configuration as the provider
/// itself reads it. Sends nothing.
///
/// - A built-in provider's address is its destination keys
///   ([`crate::providers::is_destination_key`]), each against the default it
///   declares; Ollama's and Llama Server's host keys are read too, though they
///   carry no key, so the row says where a conversation goes.
/// - A custom provider's address is its `base_url`, which declares no default,
///   and the key it sends is the one its `api_key_env` names.
/// - Amazon Bedrock and SageMaker show the regional endpoint and the profile.
pub async fn describe(metadata: &ProviderMetadata, provider_type: ProviderType) -> Destination {
    let all = crate::providers::providers().await;
    describe_among(metadata, provider_type, &all)
}

/// [`describe`] against a registry the caller already read, so a status
/// request that describes every row reads the registry once.
pub fn describe_among(
    metadata: &ProviderMetadata,
    provider_type: ProviderType,
    all: &[(ProviderMetadata, ProviderType)],
) -> Destination {
    let config = Config::global();

    if matches!(
        provider_type,
        ProviderType::Custom | ProviderType::Declarative
    ) {
        if let Ok(loaded) =
            crate::config::declarative_providers::load_provider(metadata.name.as_str())
        {
            let key = loaded.config.api_key_env.clone();
            let borrowed_from = all
                .iter()
                .filter(|(other, _)| other.name != metadata.name)
                .find(|(other, _)| {
                    other
                        .config_keys
                        .iter()
                        .any(|declared| declared.secret && declared.name == key)
                })
                .map(|(other, _)| other.display_name.clone());
            let address = ResolvedKey {
                name: "base_url".to_string(),
                // A bundled provider's address is Biorouter's own; a custom one's
                // is the person's.
                declared_default: (provider_type == ProviderType::Declarative)
                    .then(|| loaded.config.base_url.clone()),
                current: (provider_type == ProviderType::Custom)
                    .then(|| loaded.config.base_url.clone()),
            };
            let key_names = if key.is_empty() {
                Vec::new()
            } else {
                vec![key]
            };
            return judge(&[address], None, key_names, borrowed_from);
        }
    }

    let mut keys: Vec<ResolvedKey> = metadata
        .config_keys
        .iter()
        .filter(|declared| {
            crate::providers::is_destination_key(&declared.name)
                || matches!(
                    declared.name.as_str(),
                    "OLLAMA_HOST" | "LLAMACPP_EXTERNAL_HOST"
                )
        })
        // A program or certificate path is a destination key, but not an
        // address a person reads as "where my key goes".
        .filter(|declared| {
            !declared.name.ends_with("_COMMAND") && !declared.name.ends_with("_PATH")
        })
        .map(|declared| ResolvedKey {
            name: declared.name.clone(),
            declared_default: declared.default.clone(),
            current: target_value(config, &metadata.name, &declared.name),
        })
        .collect();
    if let Some(versa) = versa_address(&metadata.name) {
        keys.retain(|key| key.name != versa.key);
        keys.push(ResolvedKey {
            name: versa.key.to_string(),
            declared_default: Some(versa.shipped.to_string()),
            current: Some(versa.current),
        });
    }
    let key_names: Vec<String> = metadata
        .config_keys
        .iter()
        .filter(|declared| declared.secret)
        .map(|declared| declared.name.clone())
        .collect();
    let host_override =
        match crate::providers::provider_profiles::canonical_provider_name(&metadata.name) {
            "aws_bedrock" | "sagemaker_tgi"
                if !keys.iter().any(|key| {
                    key.name.starts_with("AWS_ENDPOINT_URL") && key.current.is_some()
                }) =>
            {
                aws_regional_host(&metadata.name, config, &keys)
            }
            _ => None,
        };
    judge(&keys, host_override, key_names, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str, default: Option<&str>, current: Option<&str>) -> ResolvedKey {
        ResolvedKey {
            name: name.to_string(),
            declared_default: default.map(str::to_string),
            current: current.map(str::to_string),
        }
    }

    #[test]
    fn a_default_address_has_no_warning_line() {
        for current in [None, Some("https://api.openai.com")] {
            let destination = judge(
                &[key("OPENAI_HOST", Some("https://api.openai.com"), current)],
                None,
                vec!["OPENAI_API_KEY".into()],
                None,
            );
            assert_eq!(destination.host.as_deref(), Some("api.openai.com"));
            assert_eq!(destination.default, DestinationDefault::Default);
            assert_eq!(destination.note, None);
        }
    }

    #[test]
    fn a_non_default_address_gets_the_warning_line() {
        let destination = judge(
            &[key(
                "OPENAI_HOST",
                Some("https://api.openai.com"),
                Some("https://proxy.example.org/v1"),
            )],
            None,
            vec!["OPENAI_API_KEY".into()],
            None,
        );
        assert_eq!(destination.host.as_deref(), Some("proxy.example.org"));
        assert_eq!(
            destination.default,
            DestinationDefault::NotDefault {
                default_host: Some("api.openai.com".into())
            }
        );
        assert_eq!(
            destination.note.as_deref(),
            Some("Sends your key to proxy.example.org, not api.openai.com.")
        );
    }

    /// A path key moved on its own still moves the destination, and the line
    /// names the host the key goes to.
    #[test]
    fn a_moved_path_key_warns_with_the_host() {
        let destination = judge(
            &[
                key("OPENAI_HOST", Some("https://api.openai.com"), None),
                key(
                    "OPENAI_BASE_PATH",
                    Some("v1/chat/completions"),
                    Some("https://x.test/v1"),
                ),
            ],
            None,
            vec!["OPENAI_API_KEY".into()],
            None,
        );
        assert!(matches!(
            destination.default,
            DestinationDefault::NotDefault { .. }
        ));
        assert!(destination.note.is_some());
    }

    #[test]
    fn a_key_with_no_declared_default_has_no_warning_line() {
        let destination = judge(
            &[key(
                "AZURE_OPENAI_ENDPOINT",
                None,
                Some("https://my-resource.openai.azure.com"),
            )],
            None,
            vec!["AZURE_OPENAI_API_KEY".into()],
            None,
        );
        assert_eq!(
            destination.host.as_deref(),
            Some("my-resource.openai.azure.com")
        );
        assert_eq!(destination.default, DestinationDefault::NoDeclaredDefault);
        assert_ne!(destination.default, DestinationDefault::Default);
        assert_eq!(destination.note, None);
    }

    #[test]
    fn a_custom_provider_naming_another_providers_key_says_so() {
        let destination = judge(
            &[key("base_url", None, Some("https://gateway.example.org"))],
            None,
            vec!["ANTHROPIC_API_KEY".into()],
            Some("Anthropic".into()),
        );
        assert_eq!(
            destination.note.as_deref(),
            Some("Sends the key saved for Anthropic.")
        );
        assert_eq!(destination.default, DestinationDefault::NoDeclaredDefault);
    }

    /// A provider that sends no key (Ollama) gets the host, and never a line
    /// about a key.
    #[test]
    fn a_target_that_sends_no_key_has_no_line() {
        let destination = judge(
            &[key(
                "OLLAMA_HOST",
                Some("localhost"),
                Some("http://10.0.0.5:11434"),
            )],
            None,
            Vec::new(),
            None,
        );
        assert_eq!(destination.host.as_deref(), Some("10.0.0.5:11434"));
        assert_eq!(destination.note, None);
    }

    /// The described address follows the configuration as the provider reads it.
    #[tokio::test]
    async fn describe_reads_the_configured_address() {
        let openai = crate::providers::providers()
            .await
            .into_iter()
            .find(|(metadata, _)| metadata.name == "openai")
            .expect("openai is registered");
        let overrides = std::collections::HashMap::from([(
            "OPENAI_HOST".to_string(),
            "https://proxy.example.org".to_string(),
        )]);
        let destination =
            crate::config::with_config_overrides(overrides, describe(&openai.0, openai.1)).await;
        assert_eq!(destination.host.as_deref(), Some("proxy.example.org"));
        assert_eq!(
            destination.note.as_deref(),
            Some("Sends your key to proxy.example.org, not api.openai.com.")
        );
        assert!(destination
            .key_names
            .contains(&"OPENAI_API_KEY".to_string()));
    }

    /// Versa declares no address setting, and its address is shown all the same: UCSF's
    /// gateway, or wherever `VERSA_AZURE_ENDPOINT` moved it, with the warning line.
    #[tokio::test]
    async fn a_versa_row_says_where_its_key_goes() {
        let versa = crate::providers::builtin_provider_metadata()
            .into_iter()
            .find(|metadata| metadata.name == "versa_azure")
            .expect("Versa is registered");
        let at = |endpoint: &str| {
            let settings = std::collections::HashMap::from([(
                "VERSA_AZURE_ENDPOINT".to_string(),
                endpoint.to_string(),
            )]);
            let versa = versa.clone();
            crate::config::with_config_overrides(settings, async move {
                describe_among(&versa, ProviderType::Builtin, &[])
            })
        };
        let shipped = at("").await;
        assert_eq!(shipped.host.as_deref(), Some("unified-api.ucsf.edu"));
        assert_eq!(shipped.default, DestinationDefault::Default);
        assert_eq!(shipped.note, None);

        let moved = at("https://elsewhere.example.org/general").await;
        assert_eq!(moved.host.as_deref(), Some("elsewhere.example.org"));
        assert_eq!(
            moved.note.as_deref(),
            Some("Sends your key to elsewhere.example.org, not unified-api.ucsf.edu.")
        );
    }

    /// The destination rule has one definition: the configuration write gates
    /// call these, and no other file defines them. Agent settings S2 moved the
    /// gate from the HTTP config routes into `settings::write_gate`, so the
    /// caller asserted here moved with it, and the routes are still held to not
    /// defining the rule.
    #[test]
    fn destination_rule_has_one_definition() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let routes =
            std::fs::read_to_string(root.join("biorouter-server/src/routes/config_management.rs"))
                .expect("config routes");
        let gate = std::fs::read_to_string(root.join("biorouter/src/settings/write_gate.rs"))
            .expect("the configuration write gates");
        for name in [
            "fn leaves_destination_unchanged",
            "fn declared_defaults",
            "fn setting_text",
            "enum DestinationChange",
        ] {
            assert!(
                !routes.contains(name) && !gate.contains(name),
                "{name} must live in model_setup::destinations, not the routes or the gates"
            );
        }
        assert!(
            gate.contains("model_setup::destinations"),
            "the configuration write gates call the core destination rule"
        );
        // Built at run time, so this test's own text is not counted.
        let needle = format!("fn {}(", "leaves_destination_unchanged");
        let mut definitions = 0;
        for entry in walkdir_rs(&root) {
            let text = std::fs::read_to_string(&entry).unwrap_or_default();
            definitions += text.matches(needle.as_str()).count();
        }
        assert_eq!(definitions, 1, "one definition of the destination rule");
    }

    fn walkdir_rs(root: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if path.is_dir() {
                    if name != "target" && !name.starts_with('.') {
                        stack.push(path);
                    }
                } else if name.ends_with(".rs") {
                    found.push(path);
                }
            }
        }
        found
    }
}
