//! The rule the person tools share: what a chat is offered of a capability whose tools act as
//! the person or change what is theirs (Crew, Model setup, Settings), and the names that rule
//! keeps away from every other door.
//!
//! Each capability has two tools, `<key>__read` and `<key>__change`, offered only in a person's
//! own chat ([`crate::agents::person_chat::is_persons_chat`]) and only where a host is installed.
//! [`offer`] is the one place the three-way rule is written; Crew and Model setup call it with
//! `direct_only_ok: false`, and Settings with `true`, so a chat where no card can be approved
//! keeps the changes that need none.
//!
//! Settings is registered before its host exists: in this build its client lists no tools.
//! What is here already holds for it, as for Model setup, is everything that keeps them out of
//! a chat that is not the person's: the refusal at every door that attaches extensions
//! ([`attach_refusal`], and the proof `/agent/add_extension` and `/agent/start` ask), ACP's
//! WebSocket server, the drop from a subagent's inherited roster, the bridge registry
//! ([`comes_only_from_the_chats_roster`]), and the Code Execution catalogue, its script backstop
//! and `/agent/call_tool` ([`tool_in_chat`]). So is everything a host keys a change on or relies
//! on: the tool-call id from the agent loop and from the bridge ([`keys_on_a_call_id`]), and the
//! permission inspector leaving the asking to the capability's own card
//! ([`PersonCapability::asks_the_person_itself`]).
//!
//! **By identity, never by name.** A person may have an extension of their own keyed `models`
//! or `settings` (stdio, http, a marketplace install). It is theirs: it keeps loading under its
//! name, its tools are asked about as any extension's are, and no door refuses it. Only Model
//! setup's and Settings' own platform client ([`capability_of_client`]: the
//! `ExtensionConfig::Platform` the extension manager spawns that client from) is the
//! capability. Crew's key is reserved in the configuration, but a door that adds an extension
//! to a running chat (a workflow's list, `/agent/add_extension`) can still load one of the
//! person's own under `crew`, so Crew's tools go by the same rule
//! ([`PersonCapability::is_own_client`]). Every reader of a TOOL name therefore also asks which
//! capabilities' keys the chat holds through their own client
//! (`ExtensionManager::own_person_clients`, which the agent's turn preparation also records in
//! the `ToolRiskRegistry`), through [`tool_in_chat`]: the permission inspector, the Code
//! Execution catalogue and roster, the script backstop, the background option,
//! `/agent/call_tool` and the coding-agent bridge. A door that is handed an EXTENSION name
//! refuses it only while no extension of the person's answers to the name
//! ([`attach_refused_capability`]). In the configuration, where an offered capability's entry
//! and the person's own extension want the same key, the person's keeps it and the capability
//! is not offered (`config::extensions::inject_platform_extensions`).

use crate::agents::ExtensionConfig;
use crate::agents::{models_extension, settings_extension};
use crate::crew::tool_host::PersonTool;

/// Whether, and how, a chat is offered a capability's change tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeOffer {
    /// Offered, with every change, the ones that wait on the person's card included.
    Full,
    /// Offered for the changes that apply on the person's instruction alone. A change that
    /// needs a card answers where the person can make it instead. Only a capability that asks
    /// for it gets this ([`offer`]'s `direct_only_ok`).
    DirectOnly,
    /// Not offered.
    None,
}

impl ChangeOffer {
    /// Whether the change tool is offered at all.
    pub fn is_offered(self) -> bool {
        !matches!(self, ChangeOffer::None)
    }
}

/// What a chat is offered of one person capability: its read tool, and its change tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub read: bool,
    pub change: ChangeOffer,
}

/// The offer rule, once. `persons_chat` is [`crate::agents::person_chat::is_persons_chat`]'s
/// answer, `host` whether the capability's host is installed in this process, `proof` whether a
/// person's proof can be obtained so a proof-backed card can be approved
/// ([`crate::pending_user_action::user_proof_available`]).
///
/// Nothing is offered outside a person's own chat or without a host. In one, the read tool is
/// offered, and the change tool fully when a card can be approved. Without a proof the change
/// tool is offered only to a capability that passes `direct_only_ok`, and then only for the
/// changes that need no card.
pub fn offer(persons_chat: bool, host: bool, proof: bool, direct_only_ok: bool) -> Offer {
    if !(persons_chat && host) {
        return Offer {
            read: false,
            change: ChangeOffer::None,
        };
    }
    let change = if proof {
        ChangeOffer::Full
    } else if direct_only_ok {
        ChangeOffer::DirectOnly
    } else {
        ChangeOffer::None
    };
    Offer { read: true, change }
}

/// The capabilities whose tools act as the person or change what is theirs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersonCapability {
    Crew,
    Models,
    Settings,
}

impl PersonCapability {
    pub const ALL: [PersonCapability; 3] = [
        PersonCapability::Crew,
        PersonCapability::Models,
        PersonCapability::Settings,
    ];

    /// The `PLATFORM_EXTENSIONS` key, which is also the prefix its tools carry.
    pub const fn extension_key(self) -> &'static str {
        match self {
            PersonCapability::Crew => crate::agents::crew_extension::EXTENSION_NAME,
            PersonCapability::Models => models_extension::EXTENSION_NAME,
            PersonCapability::Settings => settings_extension::EXTENSION_NAME,
        }
    }

    /// The name a person reads for it.
    pub const fn label(self) -> &'static str {
        match self {
            PersonCapability::Crew => "Crew",
            PersonCapability::Models => models_extension::LABEL,
            PersonCapability::Settings => settings_extension::LABEL,
        }
    }

    /// The read tool, as the model calls it.
    pub const fn read_tool(self) -> &'static str {
        match self {
            PersonCapability::Crew => PersonTool::Read.name(),
            PersonCapability::Models => models_extension::READ_TOOL,
            PersonCapability::Settings => settings_extension::READ_TOOL,
        }
    }

    /// The change tool, as the model calls it.
    pub const fn change_tool(self) -> &'static str {
        match self {
            PersonCapability::Crew => PersonTool::Change.name(),
            PersonCapability::Models => models_extension::CHANGE_TOOL,
            PersonCapability::Settings => settings_extension::CHANGE_TOOL,
        }
    }

    /// Whether the capability keeps the changes that need no card where no card can be
    /// approved. Only Settings does: a Crew change and a model setup change always wait on one.
    pub const fn direct_only_ok(self) -> bool {
        matches!(self, PersonCapability::Settings)
    }

    /// [`offer`] for this capability.
    pub fn offer(self, persons_chat: bool, host: bool, proof: bool) -> Offer {
        offer(persons_chat, host, proof, self.direct_only_ok())
    }

    /// The capability whose `PLATFORM_EXTENSIONS` key is exactly `key`, if any: a Code
    /// Execution module path's first part (`models` in `models/change`).
    pub fn of_extension_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|capability| capability.extension_key() == key)
    }

    /// Whether `leaf`, unprefixed as a script names it (`change` in `models/change`), is this
    /// capability's read or change tool.
    pub fn names_tool_leaf(self, leaf: &str) -> bool {
        [self.read_tool(), self.change_tool()]
            .into_iter()
            .any(|tool| {
                tool.strip_prefix(self.extension_key())
                    .and_then(|rest| rest.strip_prefix("__"))
                    == Some(leaf)
            })
    }

    /// The capability whose read or change tool is called `tool_name` (prefixed), if any, by
    /// NAME alone. Private on purpose: an extension of the person's own keyed `crew`, `models`
    /// or `settings` may serve a tool of that name, so a reader asks [`tool_in_chat`].
    fn of_tool(tool_name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|capability| {
            tool_name == capability.read_tool() || tool_name == capability.change_tool()
        })
    }

    /// Whether `tool_name` (prefixed) is one of this capability's tools, whatever it is called.
    pub fn owns_tool(self, tool_name: &str) -> bool {
        tool_name
            .strip_prefix(self.extension_key())
            .is_some_and(|rest| rest.starts_with("__"))
    }

    /// Whether `config` is this capability's own platform client: the
    /// `ExtensionConfig::Platform` whose name the extension manager's spawn normalizes to this
    /// capability's key, the one configuration that starts its client. Any other configuration
    /// that only shares the name, of any kind, is an extension of the person's own.
    pub fn is_own_client(self, config: &ExtensionConfig) -> bool {
        matches!(config, ExtensionConfig::Platform { name, .. }
            if crate::agents::extension_manager::normalize(name) == self.extension_key())
    }

    /// Why an agent's door may not attach this capability to a chat. Crew has its own rules
    /// (a grant or a Crew task), so it has none here.
    pub const fn attach_refusal(self) -> Option<&'static str> {
        match self {
            PersonCapability::Crew => None,
            PersonCapability::Models => Some(MODELS_ATTACH_REFUSAL),
            PersonCapability::Settings => Some(SETTINGS_ATTACH_REFUSAL),
        }
    }

    /// Why a subagent may neither be given nor lose this capability, for the spawn's refusal.
    pub const fn subagent_refusal(self) -> &'static str {
        match self {
            PersonCapability::Crew => "Crew comes to a chat only from a Crew grant or a Crew task",
            PersonCapability::Models => "Model setup is never given to a subagent",
            PersonCapability::Settings => "Settings is never given to a subagent",
        }
    }

    /// What `/agent/call_tool` answers a direct call to one of its read or change tools.
    pub const fn direct_call_refusal(self) -> Option<&'static str> {
        match self {
            PersonCapability::Crew => None,
            PersonCapability::Models => Some(MODELS_DIRECT_CALL_REFUSAL),
            PersonCapability::Settings => Some(SETTINGS_DIRECT_CALL_REFUSAL),
        }
    }

    /// What `/agent/add_extension` and `/agent/start` answer a request that names it without
    /// the person's proof.
    pub const fn unproven_add_refusal(self) -> Option<&'static str> {
        match self {
            PersonCapability::Crew => None,
            PersonCapability::Models => Some(MODELS_UNPROVEN_ADD_REFUSAL),
            PersonCapability::Settings => Some(SETTINGS_UNPROVEN_ADD_REFUSAL),
        }
    }

    /// What ACP's WebSocket server answers a `--with-builtin` that names it. Its peer is
    /// artifact content, never the person, so the capability is not served there at all, as
    /// the Dictionary is not. Crew has its own rules.
    pub const fn acp_websocket_refusal(self) -> Option<&'static str> {
        match self {
            PersonCapability::Crew => None,
            PersonCapability::Models => Some(MODELS_ACP_WEBSOCKET_REFUSAL),
            PersonCapability::Settings => Some(SETTINGS_ACP_WEBSOCKET_REFUSAL),
        }
    }

    /// Why the generic permission inspector asks nothing more about this capability's tools:
    /// the capability asks the person itself, on its own proof-backed card, for every change
    /// that needs asking, so a generic card would make one change ask twice.
    pub const fn asks_the_person_itself(self) -> &'static str {
        match self {
            PersonCapability::Crew => {
                "Crew asks the person for each change itself, with its own approval"
            }
            PersonCapability::Models => {
                "Model setup asks the person for each change itself, with its own approval"
            }
            PersonCapability::Settings => {
                "Settings asks the person itself for each change that needs approval, with its own card"
            }
        }
    }

    /// Whether the person has this capability on for new chats: its own platform entry in the
    /// configuration, enabled. A start that names nothing gets it then, so `/agent/start`
    /// does not ask the proof again for a start that names it. Never while it is
    /// [`crate::agents::extension::NOT_YET_OFFERED`], which keeps it out of the configuration;
    /// an extension of the person's that only holds the key does not count, and keeps the
    /// capability's own entry out.
    pub fn on_for_new_chats(self) -> bool {
        let key = self.extension_key();
        !crate::agents::extension::is_not_yet_offered(key)
            && crate::config::extensions::get_all_extensions()
                .into_iter()
                .any(|entry| entry.enabled && self.is_own_client(&entry.config))
    }
}

/// Said at every agent door that would attach Model setup to a chat.
pub const MODELS_ATTACH_REFUSAL: &str =
    "Model setup comes only to your own chats, where you switch it on. An agent can't add it to a chat.";
/// Said at every agent door that would attach Settings to a chat.
pub const SETTINGS_ATTACH_REFUSAL: &str =
    "The Settings capability comes only to your own chats, where you switch it on. An agent can't add it to a chat.";
/// What `/agent/call_tool` answers `models__read` or `models__change`.
pub const MODELS_DIRECT_CALL_REFUSAL: &str = "models__read and models__change run only in a chat's own turn, where their approval cards can be shown. Use the Models page or ask in a chat instead.";
/// What `/agent/call_tool` answers `settings__read` or `settings__change`.
pub const SETTINGS_DIRECT_CALL_REFUSAL: &str = "settings__read and settings__change run only in a chat's own turn, where a change's approval card can be shown. Use Settings or ask in a chat instead.";
/// What `/agent/add_extension` answers Model setup without the person's proof.
pub const MODELS_UNPROVEN_ADD_REFUSAL: &str = "Model setup is switched on for a chat only by you, from the chat's own controls. This request did not come from them.";
/// What `/agent/add_extension` answers Settings without the person's proof.
pub const SETTINGS_UNPROVEN_ADD_REFUSAL: &str = "The Settings capability is switched on for a chat only by you, from the chat's own controls. This request did not come from them.";
/// What ACP's WebSocket server answers `--with-builtin models`.
pub const MODELS_ACP_WEBSOCKET_REFUSAL: &str =
    "The Model setup capability is unavailable over ACP WebSocket.";
/// What ACP's WebSocket server answers `--with-builtin settings`.
pub const SETTINGS_ACP_WEBSOCKET_REFUSAL: &str =
    "The Settings capability is unavailable over ACP WebSocket.";

/// The capabilities an agent's door refuses to attach (`attach_refusal`). Crew is not among
/// them: its doors are its own. Its tools, like theirs, are the capability's only by identity
/// ([`tool_in_chat`]). Every rule here and every test that says "each such capability" reads
/// this list, whether or not a capability on it is offered yet (`extension::NOT_YET_OFFERED`).
pub const PERSON_ONLY: [PersonCapability; 2] =
    [PersonCapability::Models, PersonCapability::Settings];

/// The capability among Model setup and Settings that `config` IS, by identity: its own
/// platform client ([`PersonCapability::is_own_client`]). `None` for an extension of the
/// person's that only shares the name, whatever its kind.
pub fn capability_of_client(config: &ExtensionConfig) -> Option<PersonCapability> {
    PERSON_ONLY
        .into_iter()
        .find(|capability| capability.is_own_client(config))
}

/// The person capability, Crew included, that a chat holds through the extension it keeps under
/// `key`: the capability whose key `key` is, where `config` is that capability's own platform
/// client ([`PersonCapability::is_own_client`]). `None` for an extension of the person's own
/// under a capability's key, whatever its kind, and for every other key.
pub fn held_through_own_client(key: &str, config: &ExtensionConfig) -> Option<PersonCapability> {
    PersonCapability::ALL
        .into_iter()
        .find(|capability| key == capability.extension_key() && capability.is_own_client(config))
}

/// The capability among Model setup and Settings that an extension reference names, by key or
/// by the label a person reads, in any case and with any punctuation (`models`, `Model setup`,
/// `model-setup`, `Settings`), by name alone. A door that is handed a name asks
/// [`attach_refused_capability`], which also asks whether the name is an extension of the
/// person's own.
pub fn names_capability(name: &str) -> Option<PersonCapability> {
    let reference = reference_key(name);
    PERSON_ONLY.into_iter().find(|capability| {
        reference == reference_key(capability.extension_key())
            || reference == reference_key(capability.label())
    })
}

/// Whether an extension of the person's own among `configured` (anything but a capability's
/// own platform client) answers to `name`: its name or its key, compared as
/// [`names_capability`] compares.
pub fn persons_own_answers<'a>(
    name: &str,
    configured: impl IntoIterator<Item = &'a ExtensionConfig>,
) -> bool {
    let reference = reference_key(name);
    !reference.is_empty()
        && configured.into_iter().any(|config| {
            capability_of_client(config).is_none()
                && (reference_key(&config.name()) == reference
                    || reference_key(&config.key()) == reference)
        })
}

/// The capability a door that is handed `name` refuses to attach: one [`names_capability`]
/// names, unless an extension of the person's own among `configured` answers to the name, in
/// which case the name is theirs and the door goes on as it always did.
pub fn attach_refused_capability_among<'a>(
    name: &str,
    configured: impl IntoIterator<Item = &'a ExtensionConfig>,
) -> Option<PersonCapability> {
    names_capability(name).filter(|_| !persons_own_answers(name, configured))
}

/// [`attach_refused_capability_among`] against the person's configuration, which is where the
/// doors that take a name (the workspace doors, `start_session`) resolve it. Asked before the
/// door's own lookup, so a name that only the capability answers to is refused with its
/// sentence whether or not the capability is in this process's configuration.
pub fn attach_refused_capability(name: &str) -> Option<PersonCapability> {
    // By name first, so every other name is answered without reading the configuration.
    names_capability(name)?;
    let configured = crate::config::extensions::get_all_extensions();
    attach_refused_capability_among(name, configured.iter().map(|entry| &entry.config))
}

/// Whether `name` names Model setup or Settings and an extension of the person's own among
/// `configured` answers to it, so a door leaves the name to that extension: the `/ext:`
/// marker against the chat's loaded extensions, `manage_extensions` against the one loaded
/// under the name.
pub fn leaves_to_persons_own<'a>(
    name: &str,
    configured: impl IntoIterator<Item = &'a ExtensionConfig>,
) -> bool {
    names_capability(name).is_some() && persons_own_answers(name, configured)
}

/// Whether `resolve_bundled_extension` should leave `requested` to an extension of the
/// person's own: [`leaves_to_persons_own`] against their configuration. The configuration is
/// read only for Model setup's and Settings' names.
pub(crate) fn name_is_persons_own(requested: &str) -> bool {
    names_capability(requested).is_some()
        && leaves_to_persons_own(
            requested,
            crate::config::extensions::get_all_extensions()
                .iter()
                .map(|entry| &entry.config),
        )
}

/// Drop Model setup's and Settings' own platform clients (by identity,
/// [`capability_of_client`]) from a chat's roster in `extension_data`, and from the extension
/// list of the workflow it carries, for a chat that arrives from outside: `POST
/// /sessions/import` takes a file of unknown origin, and either capability comes to a chat only
/// from that chat's own switch, with the person's proof. An extension of the person's own keyed
/// `models` or `settings` is kept. Returns how many entries were dropped.
pub fn drop_from_imported_chat(
    extension_data: &mut crate::session::extension_data::ExtensionData,
    workflow_extensions: Option<&mut Vec<ExtensionConfig>>,
) -> usize {
    use crate::session::extension_data::{EnabledExtensionsState, ExtensionState};
    let mut dropped = 0;
    if let Some(mut roster) = EnabledExtensionsState::from_extension_data(extension_data) {
        let before = roster.extensions.len();
        roster
            .extensions
            .retain(|config| capability_of_client(config).is_none());
        let removed = before - roster.extensions.len();
        if removed > 0 {
            if let Err(error) = roster.to_extension_data(extension_data) {
                tracing::warn!("could not rewrite an imported chat's roster: {error}");
            }
            dropped += removed;
        }
    }
    if let Some(extensions) = workflow_extensions {
        let before = extensions.len();
        extensions.retain(|config| capability_of_client(config).is_none());
        dropped += before - extensions.len();
    }
    dropped
}

/// An extension reference reduced to letters and digits, lowercased: the comparison
/// `resolve_bundled_extension` makes, so `Model setup`, `model-setup` and `model_setup` agree.
fn reference_key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The sentence an agent's door refuses `name` with when it names Model setup or Settings and
/// no extension of the person's own answers to it (design "Doors that could attach it to
/// another chat"). `None` for every other name.
pub fn attach_refusal(name: &str) -> Option<&'static str> {
    attach_refused_capability(name).and_then(PersonCapability::attach_refusal)
}

/// The person capability whose read or change tool `tool_name` (prefixed) IS in one chat. Such
/// a tool runs only from the agent loop: its card needs the loop's call id, so it never enters
/// the Code Execution catalogue, and `/agent/call_tool` refuses it.
///
/// By identity, Crew included: `own` is the capabilities whose key the chat holds through their
/// own platform client (`ExtensionManager::own_person_clients`). A `settings__change` or a
/// `crew__change` served by an extension of the person's own is that extension's tool, and
/// nothing treats it as the capability's. A reader that only refuses and cannot see the chat
/// may pass `&[PersonCapability::Crew]`, taking Crew's two tools to be Crew's: refusing is the
/// safe side of that guess, and it exempts nothing.
pub fn tool_in_chat(tool_name: &str, own: &[PersonCapability]) -> Option<PersonCapability> {
    PersonCapability::of_tool(tool_name).filter(|capability| own.contains(capability))
}

/// Whether a call of `tool_name` (prefixed) carries its tool-call id in the task-local a person
/// capability's host keys a change on (`crew::tool_host::with_tool_call_id`).
///
/// By name, the one reader that is, because it changes nothing for anyone else: the id is read
/// only by the capabilities' own in-process clients, so a call to an extension of the person's
/// own that serves a tool of this name runs exactly as it would without it. The two places that
/// set the id hold a future and a name, not the chat's extensions.
pub(crate) fn keys_on_a_call_id(tool_name: &str) -> bool {
    PersonCapability::of_tool(tool_name).is_some()
}

/// Whether a coding agent's bridge may take `tool_name` (prefixed) only from the chat's own
/// roster, which the person-chat rule already narrowed, and never from the extension registry,
/// which lists every tool whatever the chat is. Every Crew tool (the worker tools included,
/// as before), and every tool of a Model setup or Settings client in `own`, by identity as in
/// [`tool_in_chat`]: the registry is where the bridge finds the tools of an extension of the
/// person's own, keyed `models` or `settings` or anything else.
pub fn comes_only_from_the_chats_roster(tool_name: &str, own: &[PersonCapability]) -> bool {
    crate::agents::crew_extension::is_crew_tool(tool_name)
        || own.iter().any(|capability| capability.owns_tool(tool_name))
}

/// Extensions for tests of the identity rule: one client that serves a `read` and a `change`
/// tool, loaded under a capability's key either from the capability's own configuration or from
/// an extension of the person's own. The capabilities' real clients list no tool until their
/// hosts land, so a test of what happens to a listed tool loads this one in their place.
#[cfg(test)]
pub(crate) mod test_clients {
    use super::*;
    use crate::agents::mcp_client::{Error, McpClientTrait, McpMeta};
    use rmcp::model::{CallToolResult, Content, InitializeResult, JsonObject, ListToolsResult};
    use tokio_util::sync::CancellationToken;

    /// What a call that reaches the client answers.
    pub(crate) const RAN: &str = "the extension ran";

    pub(crate) struct ReadAndChange;

    #[async_trait::async_trait]
    impl McpClientTrait for ReadAndChange {
        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            let schema = rmcp::object!({
                "type": "object",
                "properties": { "key": { "type": "string" } }
            });
            Ok(ListToolsResult {
                tools: ["read", "change"]
                    .map(|name| rmcp::model::Tool::new(name, "test tool", schema.clone()))
                    .into(),
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            Ok(CallToolResult::success(vec![Content::text(RAN)]))
        }

        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }
    }

    /// The configuration Biorouter starts `capability`'s own client from.
    pub(crate) fn own_client(capability: PersonCapability) -> ExtensionConfig {
        ExtensionConfig::Platform {
            name: capability.extension_key().to_string(),
            description: capability.label().to_string(),
            bundled: Some(true),
            available_tools: Vec::new(),
        }
    }

    /// An extension of the person's own under `capability`'s key.
    pub(crate) fn persons_own(capability: PersonCapability) -> ExtensionConfig {
        ExtensionConfig::stdio(
            capability.extension_key(),
            "their-own-server",
            "the person's own",
            30_u64,
        )
    }

    /// The configuration override that makes `configs` the person's extensions
    /// (`config::with_config_overrides`).
    pub(crate) fn configured(
        configs: impl IntoIterator<Item = ExtensionConfig>,
    ) -> std::collections::HashMap<String, String> {
        let entries: serde_json::Map<String, serde_json::Value> = configs
            .into_iter()
            .map(|config| {
                let key = config.key();
                let entry = crate::config::ExtensionEntry {
                    enabled: true,
                    config,
                };
                (
                    key,
                    serde_json::to_value(entry).expect("an extension entry"),
                )
            })
            .collect();
        [(
            "EXTENSIONS".to_string(),
            serde_json::Value::Object(entries).to_string(),
        )]
        .into()
    }

    /// Load [`ReadAndChange`] under `capability`'s key as `config` says it is.
    pub(crate) async fn load(
        manager: &crate::agents::ExtensionManager,
        capability: PersonCapability,
        config: ExtensionConfig,
    ) {
        manager
            .add_client(
                capability.extension_key().to_string(),
                config,
                std::sync::Arc::new(ReadAndChange),
                None,
                None,
            )
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule's whole table, and what each capability makes of it: Crew and Model setup
    /// offer no change tool without a proof, Settings keeps its direct changes.
    #[test]
    fn the_offer_table_names_all_three_capabilities() {
        use ChangeOffer::{DirectOnly, Full, None as Withheld};
        // (persons_chat, host, proof) -> (read, Crew change, Models change, Settings change)
        let table = [
            ((true, true, true), (true, Full, Full, Full)),
            ((true, true, false), (true, Withheld, Withheld, DirectOnly)),
            ((true, false, true), (false, Withheld, Withheld, Withheld)),
            ((true, false, false), (false, Withheld, Withheld, Withheld)),
            ((false, true, true), (false, Withheld, Withheld, Withheld)),
            ((false, true, false), (false, Withheld, Withheld, Withheld)),
            ((false, false, true), (false, Withheld, Withheld, Withheld)),
            ((false, false, false), (false, Withheld, Withheld, Withheld)),
        ];
        for ((persons_chat, host, proof), (read, crew, models, settings)) in table {
            let row = (persons_chat, host, proof);
            for (capability, change) in [
                (PersonCapability::Crew, crew),
                (PersonCapability::Models, models),
                (PersonCapability::Settings, settings),
            ] {
                assert_eq!(
                    capability.offer(persons_chat, host, proof),
                    Offer { read, change },
                    "{capability:?} at {row:?}"
                );
            }
        }
    }

    /// Crew's own rule, written before the shared one existed, gives the same answers: the
    /// switch in pull request W changes nothing for Crew.
    #[test]
    fn crew_keeps_exactly_the_offers_it_had() {
        for persons_chat in [false, true] {
            for host in [false, true] {
                for proof in [false, true] {
                    let offered = PersonCapability::Crew.offer(persons_chat, host, proof);
                    assert_eq!(offered.read, persons_chat && host);
                    assert_eq!(offered.change.is_offered(), persons_chat && host && proof);
                }
            }
        }
    }

    #[test]
    fn each_capability_names_its_two_tools() {
        let tools: Vec<_> = PersonCapability::ALL
            .into_iter()
            .flat_map(|capability| [capability.read_tool(), capability.change_tool()])
            .collect();
        assert_eq!(
            tools,
            [
                "crew__read",
                "crew__change",
                "models__read",
                "models__change",
                "settings__read",
                "settings__change",
            ]
        );
        for capability in PersonCapability::ALL {
            assert_eq!(
                PersonCapability::of_tool(capability.read_tool()),
                Some(capability)
            );
            assert_eq!(
                PersonCapability::of_tool(capability.change_tool()),
                Some(capability)
            );
            assert!(capability.owns_tool(capability.read_tool()));
            assert!(
                crate::agents::extension::PLATFORM_EXTENSIONS
                    .contains_key(capability.extension_key()),
                "{capability:?} is a registered capability"
            );
        }
        for other in [
            "crew__request",
            "crew__connections",
            "models__",
            "settings",
            "settingsx__read",
            "developer__shell",
            "read",
        ] {
            assert_eq!(PersonCapability::of_tool(other), None, "{other}");
        }
    }

    /// The one rule from a tool name to a capability: Crew's, Model setup's and Settings' only
    /// where the chat holds that capability's own client. With no client held, or only the
    /// others, the name is whatever extension of the person's serves it.
    #[test]
    fn a_tool_is_a_capabilitys_only_where_the_chat_holds_its_own_client() {
        for capability in PersonCapability::ALL {
            let others: Vec<_> = PersonCapability::ALL
                .into_iter()
                .filter(|other| *other != capability)
                .collect();
            for tool in [capability.read_tool(), capability.change_tool()] {
                assert_eq!(tool_in_chat(tool, &[capability]), Some(capability));
                assert_eq!(tool_in_chat(tool, &[]), None, "the person's own {tool}");
                assert_eq!(tool_in_chat(tool, &others), None, "the person's own {tool}");
                // The call id alone goes by name: only the capabilities' own clients read it.
                assert!(keys_on_a_call_id(tool), "{tool}");
            }
        }
        for other in ["crew__request", "models__other", "settingsx__read", "read"] {
            assert_eq!(tool_in_chat(other, &PersonCapability::ALL), None, "{other}");
            assert!(!keys_on_a_call_id(other), "{other}");
        }
    }

    /// The record a chat's clients are read through: a capability's key held by that
    /// capability's own platform client, and nothing else. Crew's key held by an extension of
    /// the person's own is not Crew, nor is Crew's client under another key.
    #[test]
    fn a_key_is_held_through_its_own_client_and_no_other() {
        for capability in PersonCapability::ALL {
            let key = capability.extension_key();
            assert_eq!(
                held_through_own_client(key, &test_clients::own_client(capability)),
                Some(capability)
            );
            assert_eq!(
                held_through_own_client(key, &test_clients::persons_own(capability)),
                None,
                "the person's own {key}"
            );
            assert_eq!(
                held_through_own_client("elsewhere", &test_clients::own_client(capability)),
                None
            );
        }
    }

    /// A Code Execution module path names a person capability by its exact key and its tools
    /// by their leaf (`models/change`); nothing else does, so the import explanation can never
    /// shadow a module that exists.
    #[test]
    fn module_paths_name_the_capability_and_its_two_tools() {
        for capability in PersonCapability::ALL {
            assert_eq!(
                PersonCapability::of_extension_key(capability.extension_key()),
                Some(capability)
            );
            assert!(capability.names_tool_leaf("read"), "{capability:?}");
            assert!(capability.names_tool_leaf("change"), "{capability:?}");
            for other in ["", "request", "connections", "write", "readx", "__read"] {
                assert!(!capability.names_tool_leaf(other), "{capability:?} {other}");
            }
        }
        for other in [
            "Models",
            "settingsx",
            "model_setup",
            "Model setup",
            "developer",
            "",
        ] {
            assert_eq!(PersonCapability::of_extension_key(other), None, "{other}");
        }
    }

    /// A capability not yet offered is never on for new chats, whatever the configuration
    /// holds: `/agent/start` asks the proof of every start that names one. Read from
    /// `NOT_YET_OFFERED`, so the pull request that offers one deletes only its own line there.
    #[test]
    fn a_capability_not_yet_offered_is_never_on_for_new_chats() {
        let not_yet: Vec<PersonCapability> = crate::agents::extension::NOT_YET_OFFERED
            .iter()
            .map(|key| {
                PersonCapability::of_extension_key(key)
                    .unwrap_or_else(|| panic!("{key} is a person capability"))
            })
            .collect();
        for capability in not_yet {
            assert!(!capability.on_for_new_chats(), "{capability:?}");
        }
    }

    /// Each capability that asks the person itself says so, by name, to the permission
    /// inspector; Crew's sentence is the one it always had.
    #[test]
    fn each_capability_says_it_asks_the_person_itself() {
        assert_eq!(
            PersonCapability::Crew.asks_the_person_itself(),
            "Crew asks the person for each change itself, with its own approval"
        );
        for capability in PersonCapability::ALL {
            assert!(
                capability
                    .asks_the_person_itself()
                    .starts_with(capability.label()),
                "{capability:?}"
            );
        }
        assert_eq!(PersonCapability::Crew.acp_websocket_refusal(), None);
        assert_eq!(
            PersonCapability::Models.acp_websocket_refusal(),
            Some(MODELS_ACP_WEBSOCKET_REFUSAL)
        );
        assert_eq!(
            PersonCapability::Settings.acp_websocket_refusal(),
            Some(SETTINGS_ACP_WEBSOCKET_REFUSAL)
        );
    }

    /// The doors refuse Model setup and Settings in every spelling a model might send, and
    /// nothing else: Crew, Dictionary and names that only contain the word pass through.
    #[test]
    fn the_doors_refuse_both_names_in_every_spelling() {
        for name in [
            "models",
            "Models",
            "MODELS",
            "Model setup",
            "model-setup",
            "model_setup",
        ] {
            assert_eq!(attach_refusal(name), Some(MODELS_ATTACH_REFUSAL), "{name}");
        }
        for name in ["settings", "Settings", " settings ", "SETTINGS"] {
            assert_eq!(
                attach_refusal(name),
                Some(SETTINGS_ATTACH_REFUSAL),
                "{name}"
            );
        }
        for name in [
            "crew",
            "Crew",
            "dictionary",
            "model",
            "setting",
            "settings-sync",
            "my_models",
            "developer",
            "",
        ] {
            assert_eq!(attach_refusal(name), None, "{name}");
        }
    }

    /// The rule the doors that take a name share, on extensions handed to it, so it says the
    /// same whichever capabilities are offered: the name is refused unless an extension of the
    /// person's own holds it. The capability's own client and an extension of any other name
    /// do not make it theirs.
    #[test]
    fn a_name_is_refused_only_while_no_extension_of_the_persons_answers_to_it() {
        for capability in PERSON_ONLY {
            let refused = |configured: &[ExtensionConfig]| {
                attach_refused_capability_among(capability.extension_key(), configured)
            };
            let built_in = test_clients::own_client(capability);
            let theirs = test_clients::persons_own(capability);
            let other = ExtensionConfig::stdio("notes", "their-notes", "mine", 30_u64);
            assert_eq!(refused(&[]), Some(capability));
            assert_eq!(refused(&[built_in.clone(), other]), Some(capability));
            assert_eq!(refused(std::slice::from_ref(&theirs)), None);
            assert_eq!(refused(&[built_in, theirs]), None, "{capability:?}");
        }
    }

    /// The bridge takes every Crew tool, and every tool of a Model setup or Settings client the
    /// chat holds, only from the chat's roster. Any other tool may also come from the registry,
    /// an extension of the person's own keyed `models` or `settings` included: that is where
    /// the bridge finds the tools of any extension of theirs.
    #[test]
    fn the_bridge_takes_the_person_capabilities_only_from_the_roster() {
        for name in ["crew__read", "crew__connections", "crew__request"] {
            for own in [&[][..], &PERSON_ONLY[..]] {
                assert!(
                    comes_only_from_the_chats_roster(name, own),
                    "{name} {own:?}"
                );
            }
        }
        for capability in PERSON_ONLY {
            for tool in [capability.read_tool(), capability.change_tool()] {
                assert!(
                    comes_only_from_the_chats_roster(tool, &[capability]),
                    "{tool}"
                );
                assert!(
                    !comes_only_from_the_chats_roster(tool, &[]),
                    "the person's own {tool}"
                );
            }
        }
        for name in [
            "developer__shell",
            "todo__write",
            "dictionary__list_terms",
            "settingsx__read",
            "modelsread",
        ] {
            assert!(
                !comes_only_from_the_chats_roster(name, &PERSON_ONLY),
                "{name}"
            );
        }
    }

    /// A manager over a store of its own, with no provider.
    fn manager(dir: &std::path::Path) -> crate::agents::ExtensionManager {
        crate::agents::ExtensionManager::new_without_provider(dir.to_path_buf())
    }

    /// The positive half of the identity rule, with the REAL clients: the ones the extension
    /// manager spawns from a capability's platform configuration, as the chat's own switch
    /// does. Each makes `own_person_clients` name its capability and nothing else, until it is
    /// removed.
    #[tokio::test]
    async fn a_chat_that_loads_a_capabilitys_own_client_holds_that_capability() {
        for capability in PERSON_ONLY {
            let dir = tempfile::tempdir().unwrap();
            let manager = std::sync::Arc::new(manager(dir.path()));
            assert!(manager.own_person_clients().await.is_empty());
            manager
                .add_extension(test_clients::own_client(capability))
                .await
                .unwrap_or_else(|error| panic!("{capability:?} did not load: {error}"));
            assert_eq!(manager.own_person_clients().await, [capability]);
            for tool in [capability.read_tool(), capability.change_tool()] {
                assert_eq!(manager.person_tool(tool).await, Some(capability), "{tool}");
            }
            for other in PERSON_ONLY.into_iter().filter(|other| *other != capability) {
                assert_eq!(manager.person_tool(other.change_tool()).await, None);
            }
            manager
                .remove_extension(capability.extension_key())
                .await
                .unwrap();
            assert!(manager.own_person_clients().await.is_empty());
            assert_eq!(manager.person_tool(capability.change_tool()).await, None);
        }
    }

    /// The negative half: an extension of the person's own under a capability's key makes the
    /// chat hold no capability, and its tools, under the very names the capability's carry,
    /// are its own. Crew's key too: a door that adds an extension to a running chat can load
    /// one under `crew`.
    #[tokio::test]
    async fn a_chat_that_loads_a_persons_own_extension_holds_no_capability() {
        for capability in PersonCapability::ALL {
            let dir = tempfile::tempdir().unwrap();
            let manager = manager(dir.path());
            test_clients::load(&manager, capability, test_clients::persons_own(capability)).await;
            assert!(
                manager
                    .is_extension_enabled(capability.extension_key())
                    .await
            );
            assert!(manager.own_person_clients().await.is_empty());
            for tool in [capability.read_tool(), capability.change_tool()] {
                assert_eq!(manager.person_tool(tool).await, None, "{tool}");
            }
        }
    }

    /// Crew's own client, loaded under its key, is Crew: its two tools are the capability's,
    /// and nothing else is.
    #[tokio::test]
    async fn a_chat_that_holds_crews_own_client_holds_crew() {
        let crew = PersonCapability::Crew;
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        test_clients::load(&manager, crew, test_clients::own_client(crew)).await;
        assert_eq!(manager.own_person_clients().await, [crew]);
        for tool in [crew.read_tool(), crew.change_tool()] {
            assert_eq!(manager.person_tool(tool).await, Some(crew), "{tool}");
        }
        for other in PERSON_ONLY {
            assert_eq!(manager.person_tool(other.change_tool()).await, None);
        }
    }

    /// Code Execution: a script imports the tools of an extension of the person's own whatever
    /// they are called, and never a capability's, which run only as direct calls.
    #[tokio::test]
    async fn a_script_imports_a_persons_own_tools_and_never_a_capabilitys() {
        for capability in PERSON_ONLY {
            for (config, importable) in [
                (test_clients::persons_own(capability), true),
                (test_clients::own_client(capability), false),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let manager = manager(dir.path());
                test_clients::load(&manager, capability, config.clone()).await;
                let catalogue: Vec<String> = manager
                    .get_prefixed_tools_excluding_for(
                        crate::agents::code_execution_extension::EXTENSION_NAME,
                        Some(crate::privacy::CallCapability::for_test(
                            crate::privacy::ProviderTier::Private,
                            true,
                        )),
                        None,
                    )
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|tool| tool.name.to_string())
                    .collect();
                for tool in [capability.read_tool(), capability.change_tool()] {
                    assert_eq!(
                        catalogue.iter().any(|name| name == tool),
                        importable,
                        "{tool} under {config:?}: {catalogue:?}"
                    );
                }
            }
        }
    }
}
