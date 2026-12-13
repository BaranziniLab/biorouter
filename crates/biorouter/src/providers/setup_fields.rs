//! One list of setup fields per provider, owned by the daemon.
//!
//! The first setup and a second account used to be two forms over two key lists: the
//! renderer kept its own default and placeholder tables, the Versa card its own
//! constants, and a profile's key list carried bolted-on keys with no defaults. So a
//! second Versa account asked for an endpoint the first setup never showed, empty.
//!
//! Now [`first_setup_fields_for`] is what the first setup asks and [`account_fields_for`] is
//! what a second account of the same provider asks: the same fields, in the same
//! places, with the same defaults, minus what an account cannot hold and plus two
//! documented replacements ([`ACCOUNT_DIFFERENCES`]). Every surface reads one of them:
//! the providers listing (which annotates each declared key with its place and
//! placeholder), `GET /config/setup_fields/{target}`, the account dialog, the CLI and
//! the chat's credential card.

use super::base::{ConfigKey, ProviderMetadata, ProviderType};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a field holds, which decides how it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// Masked, and never served back.
    Secret,
    /// Where the provider sends its requests; shown in clear with the address line.
    Address,
    /// Any other setting, shown in clear.
    Setting,
}

/// Where a field sits in the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldPlace {
    /// Above the fold: a required field with no default.
    Main,
    /// Behind "Advanced", prefilled where a default exists. When no field is Main, the
    /// form shows these open, as the first setup always has.
    Advanced,
    /// Sealed for an account but never asked: a value here is a trap in a form.
    Hidden,
}

/// One field of a provider's setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetupField {
    pub key: String,
    pub kind: FieldKind,
    pub required: bool,
    pub place: FieldPlace,
    /// Filled in as a value, not a placeholder.
    pub default: Option<String>,
    /// A hint only, never saved.
    pub placeholder: Option<String>,
    /// The provider builds the same request with the key unset as with its default, so
    /// an account leaves the default implicit (decision P-3).
    pub runtime_default: bool,
}

/// Hints for a value only the person knows, moved from the renderer. Shown in the empty
/// field and never saved. A value that names one person's resource belongs here, never
/// in a default: the Azure endpoint used to default to UCSF's gateway, which sent a
/// non-UCSF user's key and transcript to UCSF.
const PLACEHOLDERS: &[(&str, &str, &str)] = &[
    (
        "azure_openai",
        "AZURE_OPENAI_ENDPOINT",
        "https://<your-resource>.openai.azure.com",
    ),
    // A llama-server Biorouter does not manage stays private only on this machine:
    // `llamacpp`'s tier demotes a non-loopback host to Public (W2-PRV-13).
    (
        "llamacpp",
        "LLAMACPP_EXTERNAL_HOST",
        "http://127.0.0.1:8080",
    ),
];

/// The keys whose provider falls back to the declared default when the key is unset,
/// each read in the provider's own `from_env` (`get_param(..).unwrap_or(default)` or the
/// module's resolver). `every_runtime_default_builds_the_same_request_unset` holds
/// each read site to its default and builds the providers it can both ways. A key
/// with a default that is not listed is saved explicitly.
const RUNTIME_DEFAULTS: &[(&str, &str)] = &[
    ("openai", "OPENAI_HOST"),
    ("openai", "OPENAI_BASE_PATH"),
    ("openai", "OPENAI_TIMEOUT"),
    ("anthropic", "ANTHROPIC_HOST"),
    ("azure_openai", "AZURE_OPENAI_API_VERSION"),
    ("aws_bedrock", "AWS_PROFILE"),
    ("aws_bedrock", "AWS_REGION"),
    ("versa_azure", "VERSA_AZURE_ENDPOINT"),
    ("versa_azure", "VERSA_AZURE_API_VERSION"),
    ("versa_bedrock", "VERSA_BEDROCK_ENDPOINT"),
    ("versa_bedrock", "VERSA_BEDROCK_REGION"),
];

/// Keys that must be sealed for an account but never asked. `versa_azure` posts each
/// model to its own deployment, so a deployment name pins EVERY model to one deployment
/// while the chat still shows the model it selected; the first setup calls it "that
/// trap" and has no box for it.
const HIDDEN: &[(&str, &str)] = &[("versa_azure", "VERSA_AZURE_DEPLOYMENT_NAME")];

/// The closed list of ways a second account asks differently from the first setup,
/// each with its reason. `account_fields_match_first_setup` compares the two lists and
/// allows exactly these.
pub const ACCOUNT_DIFFERENCES: &[(&str, &str, &str)] = &[
    (
        "azure_openai",
        "AZURE_OPENAI_API_KEY",
        "A second account needs its own key; the Azure CLI sign-in belongs to your first account.",
    ),
    (
        "databricks",
        "DATABRICKS_TOKEN",
        "A second account needs its own key; the browser sign-in belongs to your first account.",
    ),
    (
        "aws_bedrock",
        "AWS_BEARER_TOKEN_BEDROCK",
        "An account may sign with a Bedrock API key instead of its AWS profile.",
    ),
    (
        "aws_bedrock",
        "AWS_ENDPOINT_URL_BEDROCK_RUNTIME",
        "An account may name its own Bedrock endpoint; the first account reads the AWS settings.",
    ),
];

/// The line a form shows for a documented difference, if `provider` has one.
pub fn account_difference_line(provider: &str) -> Option<&'static str> {
    ACCOUNT_DIFFERENCES
        .iter()
        .find(|(name, _, _)| *name == provider)
        .map(|(_, _, line)| *line)
}

fn lookup<'a>(table: &'a [(&str, &str, &str)], provider: &str, key: &str) -> Option<&'a str> {
    table
        .iter()
        .find(|(name, field, _)| *name == provider && *field == key)
        .map(|(_, _, value)| *value)
}

fn listed(table: &[(&str, &str)], provider: &str, key: &str) -> bool {
    table
        .iter()
        .any(|(name, field)| *name == provider && *field == key)
}

/// Whether `key` names where a provider sends its requests.
pub fn names_an_address(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    super::is_destination_key(&upper)
        || ["_HOST", "_ENDPOINT", "_BASE_URL", "_API_URL", "_URL"]
            .iter()
            .any(|suffix| upper.ends_with(suffix))
        || upper.starts_with("AWS_ENDPOINT_URL")
}

/// The fields a provider reads but does not declare, which its first setup has always
/// asked under Advanced. Their defaults come from the provider module's own constants.
fn undeclared_fields(provider: &str) -> Vec<(&'static str, Option<String>)> {
    match provider {
        "versa_azure" => vec![
            (
                "VERSA_AZURE_ENDPOINT",
                Some(super::versa_azure::VERSA_AZURE_ENDPOINT.to_string()),
            ),
            (
                "VERSA_AZURE_API_VERSION",
                Some(super::versa_azure::VERSA_AZURE_API_VERSION.to_string()),
            ),
            ("VERSA_AZURE_DEPLOYMENT_NAME", None),
        ],
        #[cfg(feature = "aws-providers")]
        "versa_bedrock" => vec![
            (
                "VERSA_BEDROCK_ENDPOINT",
                Some(super::versa_bedrock::VERSA_BEDROCK_DEFAULT_ENDPOINT.to_string()),
            ),
            (
                "VERSA_BEDROCK_REGION",
                Some(super::versa_bedrock::VERSA_BEDROCK_DEFAULT_REGION.to_string()),
            ),
        ],
        _ => Vec::new(),
    }
}

/// The first setup's placement rule, the one rule both forms use: a required field with
/// no default goes in Main; a field listed in [`HIDDEN`] is Hidden; everything else,
/// optional secrets included, goes under Advanced. A required field that has a default
/// goes under Advanced too (decision P-7), so both forms ask for the key only.
fn place_of(provider: &str, key: &str, required: bool, default: Option<&str>) -> FieldPlace {
    if listed(HIDDEN, provider, key) {
        FieldPlace::Hidden
    } else if required && default.is_none() {
        FieldPlace::Main
    } else {
        FieldPlace::Advanced
    }
}

fn field(
    provider: &str,
    key: &str,
    secret: bool,
    required: bool,
    default: Option<String>,
) -> SetupField {
    let default = default.filter(|value| !value.is_empty());
    SetupField {
        key: key.to_string(),
        kind: if secret {
            FieldKind::Secret
        } else if names_an_address(key) {
            FieldKind::Address
        } else {
            FieldKind::Setting
        },
        required,
        place: place_of(provider, key, required, default.as_deref()),
        placeholder: lookup(PLACEHOLDERS, provider, key).map(str::to_string),
        runtime_default: default.is_some() && !secret && listed(RUNTIME_DEFAULTS, provider, key),
        default,
    }
}

fn from_key(provider: &str, key: &ConfigKey) -> SetupField {
    field(
        provider,
        &key.name,
        key.secret,
        key.required,
        key.default.clone(),
    )
}

/// What the first setup of `provider` asks: its declared keys, then the fields it reads
/// without declaring them (Versa's endpoint and version), each placed by the one rule.
pub fn first_setup_fields_for(provider: &str, keys: &[ConfigKey]) -> Vec<SetupField> {
    let mut fields: Vec<SetupField> = keys.iter().map(|key| from_key(provider, key)).collect();
    for (key, default) in undeclared_fields(provider) {
        if !fields.iter().any(|field| field.key == key) {
            fields.push(field(provider, key, false, false, default));
        }
    }
    fields
}

/// What a second account of `metadata`'s provider asks, or `None` when the provider
/// cannot hold accounts (it runs locally, it is a decision model, or nothing in it is a
/// credential an account could own).
///
/// It is [`first_setup_fields_for`], minus what an account cannot hold (OAuth sign-ins
/// and reserved keys) and plus [`ACCOUNT_DIFFERENCES`]. A coding agent's account holds
/// no field: it signs in inside its own folder.
pub fn account_fields_for(
    metadata: &ProviderMetadata,
    provider_type: ProviderType,
) -> Option<Vec<SetupField>> {
    let provider = metadata.name.as_str();
    if metadata.runs_locally || super::decision::chat::is_decision_chat_provider(provider) {
        return None;
    }
    if matches!(
        provider_type,
        ProviderType::Custom | ProviderType::Declarative
    ) {
        let fields: Vec<SetupField> = metadata
            .config_keys
            .iter()
            .filter(|key| key.required && key.secret && !key.oauth_flow)
            .map(|key| from_key(provider, key))
            .collect();
        return (!fields.is_empty()).then_some(fields);
    }
    if super::coding_agent::discovery::CodingAgentKind::from_provider_id(provider).is_some() {
        return Some(Vec::new());
    }
    let mut fields: Vec<SetupField> = metadata
        .config_keys
        .iter()
        .filter(|key| {
            !key.oauth_flow && !super::provider_profiles::is_reserved_profile_key(&key.name)
        })
        .map(|key| from_key(provider, key))
        .collect();
    for (key, default) in undeclared_fields(provider) {
        if !fields.iter().any(|field| field.key == key) {
            fields.push(field(provider, key, false, false, default));
        }
    }
    match provider {
        "aws_bedrock" => {
            for key in [
                "AWS_BEARER_TOKEN_BEDROCK",
                "AWS_ENDPOINT_URL_BEDROCK_RUNTIME",
            ] {
                if !fields.iter().any(|field| field.key == key) {
                    let secret = key == "AWS_BEARER_TOKEN_BEDROCK";
                    fields.push(field(provider, key, secret, false, None));
                }
            }
        }
        "azure_openai" | "databricks" => {
            let secret = fields
                .iter_mut()
                .find(|field| field.kind == FieldKind::Secret)?;
            secret.required = true;
            secret.default = None;
            secret.runtime_default = false;
            secret.place = FieldPlace::Main;
        }
        _ => {}
    }
    fields
        .iter()
        .any(|field| field.kind == FieldKind::Secret)
        .then_some(fields)
}

/// The key list an account's scope seals: every account field, Hidden included, as a
/// [`ConfigKey`]. A runtime default is declared without its value, so the sealed scope
/// reads "not set" for it and the provider uses its own compiled default.
pub fn account_config_keys(fields: &[SetupField]) -> Vec<ConfigKey> {
    fields
        .iter()
        .map(|field| {
            let mut key = ConfigKey::new(
                &field.key,
                field.required,
                field.kind == FieldKind::Secret,
                field.default.as_deref(),
            );
            key.placeholder = field.placeholder.clone();
            key.place = Some(field.place);
            key
        })
        .collect()
}

/// `metadata`'s declared keys annotated with the first setup's place and placeholder,
/// followed by the undeclared fields the first setup asks (never a Hidden one), so the
/// first setup form, the Configure dialog and `biorouter configure` read one list.
pub fn annotate_first_setup(metadata: &mut ProviderMetadata) {
    let fields = first_setup_fields_for(&metadata.name, &metadata.config_keys);
    for field in fields {
        if let Some(key) = metadata
            .config_keys
            .iter_mut()
            .find(|key| key.name == field.key)
        {
            key.place = Some(field.place);
            key.placeholder = field.placeholder;
        } else if field.place != FieldPlace::Hidden {
            let mut key = ConfigKey::new(&field.key, false, false, field.default.as_deref());
            key.place = Some(field.place);
            key.placeholder = field.placeholder;
            metadata.config_keys.push(key);
        }
    }
}

/// Whether `value` is `key`'s implicit default for `provider`: saving it would only pin
/// today's default into the account, so the account leaves it unset (decision P-3).
pub fn is_implicit_default(fields: &[SetupField], key: &str, value: &str) -> bool {
    fields.iter().any(|field| {
        field.key == key && field.runtime_default && field.default.as_deref() == Some(value.trim())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(name: &str, keys: Vec<ConfigKey>) -> ProviderMetadata {
        let mut metadata = ProviderMetadata::empty();
        metadata.name = name.to_string();
        metadata.config_keys = keys;
        metadata
    }

    async fn registered(name: &str) -> (ProviderMetadata, ProviderType) {
        crate::providers::providers()
            .await
            .into_iter()
            .find(|(metadata, _)| metadata.name == name)
            .unwrap_or_else(|| panic!("{name} is registered"))
    }

    fn mains(fields: &[SetupField]) -> Vec<&str> {
        fields
            .iter()
            .filter(|field| field.place == FieldPlace::Main)
            .map(|field| field.key.as_str())
            .collect()
    }

    #[tokio::test]
    async fn account_fields_match_first_setup() {
        let all = crate::providers::providers().await;
        for (metadata, kind) in all.iter().filter(|(m, _)| !m.name.contains('@')) {
            let Some(account) = account_fields_for(metadata, *kind) else {
                continue;
            };
            if crate::providers::coding_agent::discovery::CodingAgentKind::from_provider_id(
                &metadata.name,
            )
            .is_some()
                || matches!(kind, ProviderType::Custom | ProviderType::Declarative)
            {
                continue;
            }
            let first = first_setup_fields_for(&metadata.name, &metadata.config_keys);
            for field in &account {
                let differs = ACCOUNT_DIFFERENCES
                    .iter()
                    .any(|(provider, key, _)| *provider == metadata.name && *key == field.key);
                if differs {
                    continue;
                }
                let same = first
                    .iter()
                    .find(|other| other.key == field.key)
                    .unwrap_or_else(|| {
                        panic!("{}: {} is not in the first setup", metadata.name, field.key)
                    });
                assert_eq!(same, field, "{}: {} differs", metadata.name, field.key);
            }
            for field in first.iter().filter(|field| {
                !metadata
                    .config_keys
                    .iter()
                    .any(|key| key.name == field.key && key.oauth_flow)
            }) {
                assert!(
                    account.iter().any(|other| other.key == field.key),
                    "{}: the account does not ask {}",
                    metadata.name,
                    field.key
                );
            }
        }
    }

    #[tokio::test]
    async fn a_second_versa_account_asks_only_for_the_key() {
        let (azure, kind) = registered("versa_azure").await;
        let fields = account_fields_for(&azure, kind).unwrap();
        assert_eq!(mains(&fields), vec!["VERSA_AZURE_API_KEY"]);
        let deployment = fields
            .iter()
            .find(|field| field.key == "VERSA_AZURE_DEPLOYMENT_NAME")
            .expect("the deployment is sealed");
        assert_eq!(deployment.place, FieldPlace::Hidden);
        let endpoint = fields
            .iter()
            .find(|field| field.key == "VERSA_AZURE_ENDPOINT")
            .unwrap();
        assert_eq!(endpoint.place, FieldPlace::Advanced);
        assert_eq!(endpoint.kind, FieldKind::Address);
        assert_eq!(
            endpoint.default.as_deref(),
            Some(crate::providers::versa_azure::VERSA_AZURE_ENDPOINT)
        );
        assert!(account_config_keys(&fields)
            .iter()
            .any(|key| key.name == "VERSA_AZURE_DEPLOYMENT_NAME"));

        #[cfg(feature = "aws-providers")]
        {
            let (bedrock, kind) = registered("versa_bedrock").await;
            let fields = account_fields_for(&bedrock, kind).unwrap();
            assert_eq!(
                mains(&fields),
                vec![
                    "VERSA_BEDROCK_ACCESS_KEY_ID",
                    "VERSA_BEDROCK_SECRET_ACCESS_KEY"
                ]
            );
        }
    }

    #[tokio::test]
    async fn openai_and_anthropic_accounts_ask_only_for_the_key() {
        for (name, key) in [
            ("openai", "OPENAI_API_KEY"),
            ("anthropic", "ANTHROPIC_API_KEY"),
        ] {
            let (metadata, kind) = registered(name).await;
            let fields = account_fields_for(&metadata, kind).unwrap();
            assert_eq!(mains(&fields), vec![key], "{name}");
            let first = first_setup_fields_for(name, &metadata.config_keys);
            assert_eq!(mains(&first), vec![key], "{name}'s first setup");
        }
    }

    #[test]
    fn placement_follows_the_first_setup_fold() {
        let openai = metadata(
            "openai",
            vec![
                ConfigKey::new("OPENAI_API_KEY", true, true, None),
                ConfigKey::new("OPENAI_HOST", true, false, Some("https://api.openai.com")),
                ConfigKey::new("OPENAI_CUSTOM_HEADERS", false, true, None),
            ],
        );
        for fields in [
            first_setup_fields_for("openai", &openai.config_keys),
            account_fields_for(&openai, ProviderType::Builtin).unwrap(),
        ] {
            let headers = fields
                .iter()
                .find(|field| field.key == "OPENAI_CUSTOM_HEADERS")
                .unwrap();
            assert_eq!(headers.place, FieldPlace::Advanced);
            let host = fields
                .iter()
                .find(|field| field.key == "OPENAI_HOST")
                .unwrap();
            assert_eq!(host.place, FieldPlace::Advanced, "P-7");
            assert!(host.runtime_default);
        }
    }

    #[tokio::test]
    async fn aws_bedrock_accounts_show_every_field_open() {
        let (metadata, kind) = registered("aws_bedrock").await;
        let fields = account_fields_for(&metadata, kind).unwrap();
        assert!(
            mains(&fields).is_empty(),
            "nothing is required without a default"
        );
        for key in [
            "AWS_PROFILE",
            "AWS_REGION",
            "AWS_BEARER_TOKEN_BEDROCK",
            "AWS_ENDPOINT_URL_BEDROCK_RUNTIME",
        ] {
            assert!(fields.iter().any(|field| field.key == key), "{key}");
        }
        let profile = fields
            .iter()
            .find(|field| field.key == "AWS_PROFILE")
            .unwrap();
        assert_eq!(profile.default.as_deref(), Some("default"));
    }

    #[test]
    fn the_versa_defaults_come_from_the_provider_constants() {
        let source = include_str!("setup_fields.rs");
        let body = source.split("#[cfg(test)]").next().unwrap();
        for literal in [
            "unified-api.ucsf.edu",
            "2025-01-01-preview",
            "\"us-west-2\"",
        ] {
            assert!(
                !body.contains(literal),
                "{literal} is copied here; read it from the provider module"
            );
        }
    }

    #[test]
    fn implicit_defaults_are_only_runtime_defaults() {
        let fields = first_setup_fields_for(
            "openai",
            &[
                ConfigKey::new("OPENAI_HOST", true, false, Some("https://api.openai.com")),
                ConfigKey::new("OPENAI_ORGANIZATION", false, false, Some("org")),
            ],
        );
        assert!(is_implicit_default(
            &fields,
            "OPENAI_HOST",
            "https://api.openai.com"
        ));
        assert!(!is_implicit_default(
            &fields,
            "OPENAI_HOST",
            "https://other.example.com"
        ));
        assert!(!is_implicit_default(&fields, "OPENAI_ORGANIZATION", "org"));
    }

    #[test]
    fn annotating_adds_versa_fields_but_never_a_hidden_one() {
        let mut versa = metadata(
            "versa_azure",
            vec![ConfigKey::new("VERSA_AZURE_API_KEY", true, true, None)],
        );
        annotate_first_setup(&mut versa);
        let names: Vec<_> = versa
            .config_keys
            .iter()
            .map(|key| key.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "VERSA_AZURE_API_KEY",
                "VERSA_AZURE_ENDPOINT",
                "VERSA_AZURE_API_VERSION"
            ]
        );
        assert_eq!(versa.config_keys[0].place, Some(FieldPlace::Main));
        assert_eq!(versa.config_keys[1].place, Some(FieldPlace::Advanced));
        assert!(!versa.config_keys[1].required);
    }

    /// The production part of a provider module: everything before its test module.
    fn production(source: &str) -> &str {
        let end = ["#[cfg(test)]\nmod ", "\nmod tests"]
            .iter()
            .filter_map(|marker| source.find(marker))
            .min()
            .unwrap_or(source.len());
        source.get(..end).unwrap_or(source)
    }

    /// Where `provider` reads its runtime defaults. An AWS Bedrock account is built only
    /// by `for_account`; the first setup's branch hands an unset key to the SDK.
    fn read_sites(provider: &str) -> &'static str {
        match provider {
            "openai" => production(include_str!("openai.rs")),
            "anthropic" => production(include_str!("anthropic.rs")),
            "azure_openai" => production(include_str!("azure.rs")),
            "versa_azure" => production(include_str!("versa_azure.rs")),
            "versa_bedrock" => production(include_str!("versa_bedrock.rs")),
            "aws_bedrock" => include_str!("bedrock.rs")
                .split_once("async fn for_account(")
                .and_then(|(_, rest)| rest.split_once("fn with_client("))
                .map(|(body, _)| body)
                .expect("bedrock.rs builds an account in for_account"),
            other => panic!("no read site listed for {other}"),
        }
    }

    /// Every key in [`RUNTIME_DEFAULTS`] falls back, where the provider reads it, to
    /// exactly the default the setup shows: the same literal, or a constant holding it.
    /// The providers whose built form shows the request (`Debug` over the API client)
    /// are also built with the key unset and with the default, and must be equal.
    #[tokio::test]
    async fn every_runtime_default_builds_the_same_request_unset() {
        for (provider, key) in RUNTIME_DEFAULTS {
            let Some((metadata, _)) = crate::providers::providers()
                .await
                .into_iter()
                .find(|(metadata, _)| metadata.name == *provider)
            else {
                continue; // a provider this build leaves out (a feature off)
            };
            let fields = first_setup_fields_for(provider, &metadata.config_keys);
            let field = fields
                .iter()
                .find(|field| field.key == *key)
                .unwrap_or_else(|| panic!("{provider} shows {key}"));
            assert!(field.runtime_default, "{provider} {key}");
            let default = field
                .default
                .clone()
                .expect("a runtime default has a value");
            let source = read_sites(provider);
            let constants: Vec<&str> = source
                .lines()
                .filter_map(|line| {
                    let rest = line.trim().strip_prefix("pub const ").or_else(|| {
                        line.trim()
                            .strip_prefix("pub(crate) const ")
                            .or_else(|| line.trim().strip_prefix("const "))
                    })?;
                    let (name, value) = rest.split_once(": &str = ")?;
                    (value.trim_end_matches(';') == format!("\"{default}\"")).then_some(name)
                })
                .collect();
            let lines: Vec<&str> = source.lines().collect();
            let reads: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter(|(_, line)| {
                    line.contains("get_param") && line.contains(&format!("\"{key}\""))
                })
                .map(|(at, _)| at)
                .collect();
            assert!(!reads.is_empty(), "{provider} reads {key}");
            for at in reads {
                let window = lines[at.saturating_sub(3)..(at + 7).min(lines.len())].join("\n");
                let falls_back = window.contains(&format!("\"{default}\""))
                    || window.contains(&format!("unwrap_or({default})"))
                    || constants.iter().any(|name| window.contains(name));
                assert!(
                    falls_back,
                    "{provider} reads {key} at line {} without falling back to {default}",
                    at + 1
                );
            }
        }

        use crate::providers::provider_profiles::{
            delete_profile, save_profile, with_candidate_profile_config,
        };
        use std::collections::BTreeMap;
        for (provider, secrets) in [
            ("openai", vec![("OPENAI_API_KEY", "sk-example")]),
            (
                "azure_openai",
                vec![
                    ("AZURE_OPENAI_API_KEY", "example-key"),
                    ("AZURE_OPENAI_ENDPOINT", "https://example.openai.azure.com"),
                    ("AZURE_OPENAI_DEPLOYMENT_NAME", "example-deployment"),
                ],
            ),
        ] {
            let keys = crate::providers::provider_profile_metadata(provider)
                .await
                .unwrap()
                .config_keys;
            let saved = save_profile(
                provider,
                "runtime-default-test",
                &keys,
                secrets
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.to_string()))
                    .collect(),
            )
            .unwrap()
            .selector();
            let fields = first_setup_fields_for(provider, &keys);
            // One model for both builds: `ModelConfig` reads the environment when it is made,
            // and another test may change it between two builds.
            let model = crate::model::ModelConfig::new_or_fail("gpt-4o");
            for field in fields.iter().filter(|field| field.runtime_default) {
                let build = |typed: BTreeMap<String, String>| {
                    let keys = keys.clone();
                    let saved = saved.clone();
                    let model = model.clone();
                    async move {
                        with_candidate_profile_config(
                            provider,
                            Some(&saved),
                            typed,
                            &keys,
                            true,
                            async {
                                match provider {
                                    "openai" => format!(
                                        "{:?}",
                                        super::super::openai::OpenAiProvider::from_env(model)
                                            .await
                                            .unwrap()
                                    ),
                                    _ => format!(
                                        "{:?}",
                                        super::super::azure::AzureProvider::from_env(model)
                                            .await
                                            .unwrap()
                                    ),
                                }
                            },
                        )
                        .await
                        .unwrap()
                    }
                };
                let unset = build(BTreeMap::new()).await;
                let with_default =
                    build([(field.key.clone(), field.default.clone().unwrap())].into()).await;
                assert_eq!(unset, with_default, "{provider} {}", field.key);
            }
            delete_profile(&saved).unwrap();
        }
    }
}
