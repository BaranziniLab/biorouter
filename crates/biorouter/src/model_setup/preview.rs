//! What a model would be, read from metadata alone, for every card that names one: the
//! `switch_chat` card, the `set_default`, `set_worker` and `set_crew_task_model` cards, and
//! each target of a `check` card (Models design, safety review 3, DR-26). The card states this
//! tier, never the provider's declared one, so a cloud tag on a local provider reads Public.
//!
//! ⚠ **Metadata only.** [`preview_axes`] builds no provider, sends nothing and samples no
//! `CallCapability`: drawing a card can never reach a network. It reads the provider's
//! declared tier and institutions, Ollama's cloud-tag rule, and whether the configured address
//! is the provider's own. Where that cannot settle the tier (an address that is not the
//! provider's default, so a gateway's own check might say otherwise), it answers Public, the
//! stricter answer, and says the tier is confirmed when the chat switches; the bind's own
//! DR-26 notice is returned with the switch, so any difference is still shown.
//! `privacy_guard_wiring.rs` names this function as building no provider.

use crate::privacy::{ModelAffiliation, ProviderTier};
use crate::providers::base::{ProviderMetadata, ProviderType};

/// A model's tier and institutions, as a card previews them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewAxes {
    pub tier: ProviderTier,
    pub affiliation: Option<ModelAffiliation>,
    /// The preview could not settle the tier from metadata, so it shows Public; the switch
    /// confirms it.
    pub confirmed_on_switch: bool,
    /// An Ollama cloud tag: Ollama forwards it to ollama.com, so it is Public whatever the
    /// provider declares. A card says so, because its provider line would otherwise read as
    /// the local provider it reaches first.
    pub cloud_model: bool,
}

/// The preview for `model` on `metadata`'s provider. See the module header.
pub fn preview_axes(
    metadata: &ProviderMetadata,
    provider_type: ProviderType,
    model: &str,
    destination: &super::destinations::Destination,
) -> PreviewAxes {
    let public = |confirmed_on_switch, cloud_model| PreviewAxes {
        tier: ProviderTier::Public,
        affiliation: None,
        confirmed_on_switch,
        cloud_model,
    };
    if metadata.tier != ProviderTier::Private {
        return public(false, false);
    }
    if metadata.name == "ollama" && crate::providers::utils::is_ollama_cloud_model(model) {
        return public(false, true);
    }
    if matches!(
        destination.default,
        super::destinations::DestinationDefault::NotDefault { .. }
    ) && !matches!(
        provider_type,
        ProviderType::Custom | ProviderType::Declarative
    ) {
        return public(true, false);
    }
    let affiliation =
        if metadata.runs_locally && metadata.institutions.is_empty() {
            Some(ModelAffiliation::Local)
        } else {
            ModelAffiliation::institutions(metadata.institutions.iter().map(|institution| {
                crate::privacy::affiliation::InstitutionId::new(&institution.id)
            }))
        };
    PreviewAxes {
        tier: ProviderTier::Private,
        affiliation,
        confirmed_on_switch: false,
        cloud_model: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_setup::destinations::{Destination, DestinationDefault};

    fn destination(default: DestinationDefault) -> Destination {
        Destination {
            host: Some("example.org".to_string()),
            default,
            key_names: Vec::new(),
            note: None,
        }
    }

    fn private(name: &str) -> ProviderMetadata {
        let mut metadata = ProviderMetadata::empty();
        metadata.name = name.to_string();
        metadata.tier = ProviderTier::Private;
        metadata
    }

    #[test]
    fn an_uncached_ollama_cloud_tag_previews_as_public() {
        let mut metadata = private("ollama");
        metadata.runs_locally = true;
        let axes = preview_axes(
            &metadata,
            ProviderType::Builtin,
            "gpt-oss:120b-cloud",
            &destination(DestinationDefault::Default),
        );
        assert_eq!(axes.tier, ProviderTier::Public);
        assert!(axes.cloud_model, "the card says why a cloud tag is public");
        assert!(!axes.confirmed_on_switch);
        let local = preview_axes(
            &metadata,
            ProviderType::Builtin,
            "qwen3.8:27b",
            &destination(DestinationDefault::Default),
        );
        assert_eq!(local.tier, ProviderTier::Private);
        assert_eq!(local.affiliation, Some(ModelAffiliation::Local));
        assert!(!local.cloud_model);
    }

    #[test]
    fn a_moved_address_previews_as_public_until_the_switch_confirms_it() {
        let axes = preview_axes(
            &private("versa_azure"),
            ProviderType::Builtin,
            "gpt-5.5",
            &destination(DestinationDefault::NotDefault {
                default_host: Some("versa.ucsf.edu".to_string()),
            }),
        );
        assert_eq!(axes.tier, ProviderTier::Public);
        assert!(axes.confirmed_on_switch);
        assert!(!axes.cloud_model);
    }

    #[test]
    fn a_public_provider_previews_public() {
        let mut metadata = ProviderMetadata::empty();
        metadata.name = "openai".to_string();
        metadata.tier = ProviderTier::Public;
        let axes = preview_axes(
            &metadata,
            ProviderType::Builtin,
            "gpt-6",
            &destination(DestinationDefault::Default),
        );
        assert_eq!(axes.tier, ProviderTier::Public);
        assert_eq!(axes.affiliation, None);
        assert!(!axes.confirmed_on_switch);
    }
}
