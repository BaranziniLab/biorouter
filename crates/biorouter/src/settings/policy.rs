//! The one function that decides how a settings change is approved (agent-settings design,
//! "The rule").
//!
//! [`tier_for`] takes the registry entry, the live value the applier read at the start of the
//! call (`from`), the value asked for (`to`) and what this process can do ([`Process`]), and
//! answers a [`Decision`]: direct, a card, a card and the computer's sign-in, the person in
//! Settings, delegated to another capability's tool, or refused with a reason. First match
//! wins, in the design's order:
//!
//! 1. owned elsewhere (a pointer): delegated to its tool when that tool is offered here, else
//!    the person;
//! 2. cannot take effect here: an environment read, a held row, a refused entry, a key the
//!    environment shadows now, a store this host does not write;
//! 3. locked by the administrator;
//! 4. the door needs more than a click (the person's own rule, class D, an act, a capability
//!    or destination key);
//! 5. to 7. the entry's own rule and the direction of the change ([`Entry::static_tier`]),
//!    with the per-tool permission rule for an unset level, and a direct change of a record
//!    whose own door would refuse the chat this move asking a card instead (step 6, "in each
//!    direction the door gates": [`Process::door_asks_person`]);
//! 8. ACP: cosmetic changes and tightening only;
//! 9. everything else is direct.
//!
//! Card tiers are refused where no card can be approved (a keyless served page, ACP), and the
//! computer's sign-in where it cannot be raised on this host.
//!
//! The journal's tier is never an input: Undo calls this with the live value and the
//! journaled `before`, so an edited journal cannot make a loosening reverse look direct.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::config::{BioRouterMode, EnvShadow};
use crate::privacy::is_capability_key;
use crate::providers::destination_keys::is_destination_key;

use super::registry::{Class, Entry, Lock, Movement, Registry, Rule, Store, Surface, Tier};

/// The stores a settings host writes. A store the host lacks answers step 2.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreSet {
    pub config: bool,
    pub extension_default: bool,
    pub permission: bool,
    pub chat: bool,
    /// The records this host's services own (`privacy_master_switch`, `usage`, ...).
    pub records: BTreeSet<String>,
    /// A channel to the app's windows.
    pub app_window: bool,
    /// A channel to the desktop's main process.
    pub main: bool,
}

impl StoreSet {
    /// Every daemon-owned store the core host in `biorouter` writes on its own.
    pub fn core() -> Self {
        Self {
            config: true,
            extension_default: true,
            permission: true,
            chat: true,
            ..Self::default()
        }
    }

    /// Whether this host writes `store`.
    pub fn writes(&self, store: &Store) -> bool {
        match store {
            Store::Config { .. } => self.config,
            Store::ExtensionDefault { .. } => self.extension_default,
            Store::Permission { .. } => self.permission,
            Store::Chat { .. } => self.chat,
            Store::Record { record, .. } => self.records.contains(record),
            Store::AppWindow { .. } => self.app_window,
            Store::Main { .. } => self.main,
            Store::Pointer { .. } | Store::Env { .. } | Store::Action => false,
        }
    }
}

/// What this process can do for the calling chat. Built by the host for each call.
pub struct Process<'a> {
    /// The stores the installed host writes.
    pub stores: &'a StoreSet,
    /// A proof-backed card can be approved here (the daemon holds a user-action key, or an
    /// interactive terminal answers).
    pub cards: bool,
    /// The computer's own sign-in can be raised here.
    pub os_auth: bool,
    /// The chat runs through ACP (Jupyter AI): cosmetic changes and tightening only.
    pub acp: bool,
    /// The approval mode in force, for a tool permission that is unset.
    pub mode: BioRouterMode,
    /// Whether `tool` (prefixed, `models__change`) is offered in the calling chat.
    pub offered_tool: &'a dyn Fn(&str) -> bool,
    /// What wins over `config.yaml` for a key now ([`crate::config::Config::env_shadow`]).
    pub shadow: &'a dyn Fn(&str) -> Option<EnvShadow>,
    /// Whether an administrator's lock holds this entry (for a keyed family, this key).
    pub locked: &'a dyn Fn(Lock, Option<&str>) -> bool,
    /// Whether the record's own door, asked now, would refuse the chat's own standing this
    /// move (`RecordStore::door_asks_person`). The dictionary and the dictation history ask
    /// the user-action proof for every write on a daemon that holds a key and only for a raise
    /// on one that holds none, so a lowering their registry rule calls direct is a card where
    /// their door gates it. `false` for every other store.
    pub door_asks_person: bool,
    /// The host runs on a `biorouter serve` daemon: its windows are browser pages, so a
    /// window-owned or main-owned setting the served page does not show is a desktop app
    /// setting there.
    pub served: bool,
}

/// How a change is approved, and the sentence that says why when it is not applied here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub tier: Tier,
    /// Said to the model and the person for every tier but direct and card: where to go, which
    /// tool to use, or why it cannot be done.
    pub reason: Option<String>,
}

impl Decision {
    fn of(tier: Tier) -> Self {
        Self { tier, reason: None }
    }

    fn because(tier: Tier, reason: impl Into<String>) -> Self {
        Self {
            tier,
            reason: Some(reason.into()),
        }
    }
}

/// Said in ACP for anything but a cosmetic change or a tightening (decision O-8).
pub const ACP_REFUSAL: &str = "Change it in the Biorouter app or a desktop chat.";
/// Said for a lock an administrator holds.
pub const LOCKED: &str = "Your administrator sets this.";

/// The tier for moving `entry` (one key of it, for a keyed family) from `from` to `to`.
/// `Value::Null` is "unset".
pub fn tier_for(
    registry: &Registry,
    entry: &Entry,
    key: Option<&str>,
    from: &Value,
    to: &Value,
    process: &Process<'_>,
) -> Decision {
    let place = registry.place_of(entry).unwrap_or("Settings");
    let person = || Decision::because(Tier::Person, format!("Only you can do this: {place}."));

    // 1. Owned elsewhere.
    if let Store::Pointer { tool, action } = &entry.store {
        if let Some(tool) = tool {
            if (process.offered_tool)(tool) {
                let how = match action {
                    Some(action) => format!("Use {tool} {action}."),
                    None => format!("Use {tool}."),
                };
                return Decision::because(Tier::Delegated, how);
            }
        }
        return person();
    }

    // 2. Cannot take effect here.
    if let Some(check) = &entry.held {
        return Decision::because(
            Tier::Refused,
            format!("This setting can't be changed from a chat until {check}."),
        );
    }
    if let Some(reason) = refusal_reason(entry) {
        return Decision::because(Tier::Refused, reason);
    }
    if let Store::Config { key } = &entry.store {
        if let Some(shadow) = (process.shadow)(key) {
            let wins = match shadow {
                EnvShadow::Environment => "in the environment Biorouter started with",
                EnvShadow::ProviderProfile => "by a provider profile",
                EnvShadow::TaskOverride => "for this task",
            };
            return Decision::because(
                Tier::Refused,
                format!("{key} is set {wins}, which wins over Settings, so a change here would not take effect."),
            );
        }
    }
    // An act or an entry only the person changes answers step 4 with its place instead.
    let persons = matches!(entry.store, Store::Action)
        || matches!(entry.rule, Rule::Person | Rule::Delegated)
        || entry.class == Class::Destructive;
    let desktop_only = process.served
        && matches!(entry.store, Store::AppWindow { .. } | Store::Main { .. })
        && !entry.surfaces.contains(&Surface::Served);
    if !persons && (desktop_only || !process.stores.writes(&entry.store)) {
        return Decision::because(Tier::Refused, missing_store(entry, place, process.served));
    }

    // 3. Locked.
    if entry.locks.iter().any(|lock| (process.locked)(*lock, key)) {
        return Decision::because(Tier::Refused, LOCKED);
    }

    // 4. The door needs more than a click.
    let core_key = match &entry.store {
        Store::Config { key } => is_capability_key(key) || is_destination_key(key),
        _ => false,
    };
    if matches!(entry.rule, Rule::Person | Rule::Delegated)
        || entry.class == Class::Destructive
        || matches!(entry.store, Store::Action)
        || core_key
    {
        return person();
    }

    // 5 to 7. The entry's rule and the direction of the change.
    let tier = match (&entry.store, from.is_null() || to.is_null()) {
        (Store::Permission { .. }, true) => permission_tier(entry, from, to, process.mode),
        _ => entry.static_tier(from, to),
    };
    // Step 6 again, for a door whose answer depends on the daemon: a chat is never weaker than
    // its door, so a move the door gates is a card here too.
    let tier = match (tier, &entry.store) {
        (Tier::Direct, Store::Record { .. }) if process.door_asks_person => Tier::Card,
        (tier, _) => tier,
    };
    match tier {
        Tier::Card | Tier::CardAndOsAuth => return card_here(tier, process, place),
        Tier::Person | Tier::Delegated => return person(),
        Tier::Refused => {
            return Decision::because(Tier::Refused, format!("Change it in {place}."));
        }
        Tier::Direct => {}
    }

    // 8. ACP keeps cosmetic changes and tightening. A capability switched off is a tightening:
    // new chats start with fewer tools (L6).
    let tightens = matches!(entry.movement(from, to), Movement::Tighter | Movement::Same)
        || (matches!(entry.store, Store::ExtensionDefault { .. }) && *to == Value::Bool(false));
    if process.acp && entry.class != Class::Cosmetic && !tightens {
        return Decision::because(Tier::Refused, ACP_REFUSAL);
    }

    // 9. Everything else.
    Decision::of(Tier::Direct)
}

/// A card tier (steps 5 to 7) where this process can meet it, or the refusal that says why it
/// cannot: ACP takes no card, a keyless served page cannot show one, and a host that cannot
/// raise the computer's sign-in cannot meet a card that needs it.
fn card_here(tier: Tier, process: &Process<'_>, place: &str) -> Decision {
    if process.acp {
        return Decision::because(Tier::Refused, ACP_REFUSAL);
    }
    if !process.cards {
        return Decision::because(
            Tier::Refused,
            format!(
                "This needs your approval on a card, which can't be shown here. Change it in {place}."
            ),
        );
    }
    if tier == Tier::CardAndOsAuth && !process.os_auth {
        return Decision::because(
            Tier::Refused,
            format!(
                "This needs your computer's sign-in, which can't be asked for here. Change it in {place} on the computer Biorouter runs on."
            ),
        );
    }
    Decision::of(tier)
}

/// The sentence a served page's chat reads for a setting only the desktop app holds.
pub const DESKTOP_APP_SETTING: &str = "This is a desktop app setting.";
/// The answer a served page's chat gets for changing one (SV-2): where it is changed, in a
/// sentence the host follows with "Nothing changed."
pub const DESKTOP_APP_CHANGE: &str =
    "This is a desktop app setting; change it in the Biorouter desktop app.";

/// Why an entry can never be changed from a chat, for its tier and its approval line: an
/// environment read names its variable (derived from the store, so no entry can leave it out),
/// and a refused entry gives its own reason. `None` for every other entry.
pub fn refusal_reason(entry: &Entry) -> Option<String> {
    match (&entry.store, &entry.rule) {
        (Store::Env { key }, Rule::Refused { reason }) => {
            Some(format!("{} Set {key} there.", reason.trim_end()))
        }
        (Store::Env { key }, _) => Some(format!(
            "{key} is read from the environment Biorouter starts with; set it there."
        )),
        (_, Rule::Refused { reason }) => Some(reason.clone()),
        _ => None,
    }
}

/// Where a setting is changed when this host lacks its store, or, on a served daemon, when the
/// served page does not hold it.
fn missing_store(entry: &Entry, place: &str, served: bool) -> String {
    match &entry.store {
        Store::AppWindow { .. } | Store::Main { .. } if served => DESKTOP_APP_SETTING.into(),
        Store::AppWindow { .. } | Store::Main { .. } => format!(
            "This is a setting of the Biorouter app window; change it in {place} or ask in a desktop chat."
        ),
        _ => format!(
            "This is changed in the Biorouter app or in a chat on its daemon: {place}."
        ),
    }
}

/// The per-tool rule for a permission level that is unset on one side (design, rule step 7).
///
/// An unset level is whatever the permission inspector applies now under the approval mode.
/// Moving from unset: `always_allow` is always looser, `never_allow` always tighter, and
/// `ask_before` looser only where the inspector would refuse the tool (Chat mode, which runs
/// none). Moving to unset (an Undo back to no choice) is judged against the loosest level the
/// mode could apply, so clearing a restriction is never mistaken for a tightening.
fn permission_tier(entry: &Entry, from: &Value, to: &Value, mode: BioRouterMode) -> Tier {
    let loosen = match &entry.rule {
        Rule::ByDirection {
            loosen: Some(loosen),
            ..
        } => *loosen,
        _ => Tier::Card,
    };
    let level = |value: &Value| value.as_str().map(str::to_string);
    let unset_from = match mode {
        BioRouterMode::Chat => "never_allow",
        _ => "ask_before",
    };
    let unset_to = match mode {
        BioRouterMode::Chat => "never_allow",
        BioRouterMode::Approve => "ask_before",
        BioRouterMode::SmartApprove | BioRouterMode::Auto => "always_allow",
    };
    let from = level(from).unwrap_or_else(|| unset_from.to_string());
    let to = level(to).unwrap_or_else(|| unset_to.to_string());
    match entry.movement(&Value::String(from), &Value::String(to)) {
        Movement::Looser | Movement::Unordered => loosen,
        Movement::Tighter | Movement::Same => Tier::Direct,
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// A process that can do everything: every store, cards, the sign-in, every tool offered,
    /// nothing shadowed or locked.
    pub fn everything() -> StoreSet {
        StoreSet {
            config: true,
            extension_default: true,
            permission: true,
            chat: true,
            records: [
                "privacy_master_switch",
                "privacy_mixing",
                "usage",
                "dictionary",
                "dictation_history",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            app_window: true,
            main: true,
        }
    }

    pub fn process(stores: &StoreSet) -> Process<'_> {
        Process {
            stores,
            cards: true,
            os_auth: true,
            acp: false,
            mode: BioRouterMode::Approve,
            offered_tool: &|_| true,
            shadow: &|_| None,
            locked: &|_, _| false,
            door_asks_person: false,
            served: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::settings::registry::registry;
    use serde_json::json;

    fn tier(id: &str, from: Value, to: Value) -> Tier {
        tier_with(id, None, from, to, &process(&everything()))
    }

    fn tier_with(id: &str, key: Option<&str>, from: Value, to: Value, process: &Process) -> Tier {
        let registry = registry();
        let entry = registry
            .entry(id)
            .unwrap_or_else(|| panic!("no entry {id}"));
        tier_for(registry, entry, key, &from, &to, process).tier
    }

    /// The approval mode in both directions: toward Autonomous asks, toward Chat does not.
    #[test]
    fn the_approval_mode_asks_only_to_loosen() {
        assert_eq!(
            tier("approvals.mode", json!("approve"), json!("auto")),
            Tier::Card
        );
        assert_eq!(
            tier("approvals.mode", json!("auto"), json!("chat")),
            Tier::Direct
        );
        assert_eq!(
            tier("approvals.mode", json!("auto"), json!("auto")),
            Tier::Direct
        );
    }

    /// Privacy tiers: on is direct (O-2), off is a card and the sign-in (O-1). Mixing asks a
    /// card to tighten and the sign-in to loosen.
    #[test]
    fn privacy_follows_its_doors() {
        assert_eq!(
            tier("privacy.tiers", json!(false), json!(true)),
            Tier::Direct
        );
        assert_eq!(
            tier("privacy.tiers", json!(true), json!(false)),
            Tier::CardAndOsAuth
        );
        assert_eq!(
            tier("privacy.mixing", json!("standard"), json!("strict")),
            Tier::Card
        );
        assert_eq!(
            tier("privacy.mixing", json!("standard"), json!("open")),
            Tier::CardAndOsAuth
        );
    }

    /// Capabilities are direct both ways (O-3), except that turning the dictionary on keeps
    /// its card.
    #[test]
    fn capabilities_are_direct_except_turning_the_dictionary_on() {
        assert_eq!(
            tier("capabilities.developer", json!(false), json!(true)),
            Tier::Direct
        );
        assert_eq!(
            tier("capabilities.developer", json!(true), json!(false)),
            Tier::Direct
        );
        assert_eq!(
            tier("capabilities.dictionary", json!(false), json!(true)),
            Tier::Card
        );
        assert_eq!(
            tier("capabilities.dictionary", json!(true), json!(false)),
            Tier::Direct
        );
    }

    /// Usage limits and a chat's usage limit ask in both directions: their doors ask the proof.
    #[test]
    fn usage_limits_always_ask() {
        for id in [
            "usage.monthly_limit",
            "usage.chat_default_limit",
            "this_chat.usage_limit",
        ] {
            assert_eq!(
                tier(id, Value::Null, json!({"dollars": 5})),
                Tier::Card,
                "{id}"
            );
            assert_eq!(
                tier(id, json!({"dollars": 5}), Value::Null),
                Tier::Card,
                "{id}"
            );
        }
    }

    /// A cap: lowering is direct, raising or switching off asks.
    #[test]
    fn a_cap_asks_only_to_raise() {
        assert_eq!(
            tier("approvals.max_turns", json!(40), json!(10)),
            Tier::Direct
        );
        assert_eq!(
            tier("approvals.max_turns", json!(10), json!(40)),
            Tier::Card
        );
    }

    /// A pointer is delegated to its tool when the chat is offered it, else the person's.
    #[test]
    fn a_pointer_goes_to_its_tool_or_to_the_person() {
        let stores = everything();
        let mut process = process(&stores);
        assert_eq!(
            tier_with(
                "elsewhere.default_model",
                None,
                Value::Null,
                Value::Null,
                &process
            ),
            Tier::Delegated
        );
        process.offered_tool = &|_| false;
        let registry = registry();
        let entry = registry.entry("elsewhere.default_model").unwrap();
        let decision = tier_for(registry, entry, None, &Value::Null, &Value::Null, &process);
        assert_eq!(decision.tier, Tier::Person);
        assert!(decision.reason.unwrap().starts_with("Only you can do this"));
    }

    /// An environment shadow, a missing store and a lock refuse with their own sentence.
    #[test]
    fn what_cannot_take_effect_here_is_refused_with_the_reason() {
        let stores = everything();
        let mut shadowed = process(&stores);
        shadowed.shadow = &|key| (key == "BIOROUTER_MAX_TURNS").then_some(EnvShadow::Environment);
        let registry = registry();
        let entry = registry.entry("approvals.max_turns").unwrap();
        let decision = tier_for(registry, entry, None, &json!(10), &json!(5), &shadowed);
        assert_eq!(decision.tier, Tier::Refused);
        assert!(decision.reason.unwrap().contains("environment"));

        let core = StoreSet::core();
        let in_process = process(&core);
        let entry = registry.entry("usage.monthly_limit").unwrap();
        let decision = tier_for(
            registry,
            entry,
            None,
            &Value::Null,
            &json!({"dollars": 5}),
            &in_process,
        );
        assert_eq!(decision.tier, Tier::Refused);
        assert!(decision.reason.unwrap().contains("Biorouter app"));

        let mut locked = process(&stores);
        locked.locked =
            &|lock, key| lock == Lock::ManagedPermissions && key == Some("developer__shell");
        assert_eq!(
            tier_with(
                "approvals.tool_permission",
                Some("developer__shell"),
                json!("ask_before"),
                json!("never_allow"),
                &locked
            ),
            Tier::Refused
        );
        assert_eq!(
            tier_with(
                "approvals.tool_permission",
                Some("developer__text_editor"),
                json!("ask_before"),
                json!("never_allow"),
                &locked
            ),
            Tier::Direct
        );
    }

    /// The per-tool rule for an unset level (design, rule step 7).
    #[test]
    fn an_unset_tool_permission_follows_the_per_tool_rule() {
        let stores = everything();
        let id = "approvals.tool_permission";
        let key = Some("developer__shell");
        let approve = process(&stores);
        assert_eq!(
            tier_with(id, key, Value::Null, json!("always_allow"), &approve),
            Tier::Card
        );
        assert_eq!(
            tier_with(id, key, Value::Null, json!("never_allow"), &approve),
            Tier::Direct
        );
        assert_eq!(
            tier_with(id, key, Value::Null, json!("ask_before"), &approve),
            Tier::Direct
        );
        let mut chat = process(&stores);
        chat.mode = BioRouterMode::Chat;
        assert_eq!(
            tier_with(id, key, Value::Null, json!("ask_before"), &chat),
            Tier::Card
        );
        // Back to unset from a restriction loosens where the mode would allow the tool.
        let mut auto = process(&stores);
        auto.mode = BioRouterMode::Auto;
        assert_eq!(
            tier_with(id, key, json!("never_allow"), Value::Null, &auto),
            Tier::Card
        );
        assert_eq!(
            tier_with(id, key, json!("always_allow"), Value::Null, &auto),
            Tier::Direct
        );
    }

    /// Where no card can be approved, every card tier is refused before any card; where the
    /// sign-in cannot be raised, that tier is.
    #[test]
    fn a_card_is_refused_where_it_cannot_be_approved() {
        let stores = everything();
        let mut keyless = process(&stores);
        keyless.cards = false;
        assert_eq!(
            tier_with(
                "approvals.mode",
                None,
                json!("approve"),
                json!("auto"),
                &keyless
            ),
            Tier::Refused
        );
        assert_eq!(
            tier_with(
                "approvals.mode",
                None,
                json!("auto"),
                json!("approve"),
                &keyless
            ),
            Tier::Direct
        );
        let mut no_sign_in = process(&stores);
        no_sign_in.os_auth = false;
        assert_eq!(
            tier_with(
                "privacy.tiers",
                None,
                json!(true),
                json!(false),
                &no_sign_in
            ),
            Tier::Refused
        );
    }

    /// ACP (O-8): a cosmetic change and a tightening apply; a loosening, a card and a change
    /// with no direction are refused.
    #[test]
    fn acp_keeps_cosmetic_changes_and_tightening() {
        let stores = everything();
        let mut acp = process(&stores);
        acp.acp = true;
        assert_eq!(
            tier_with(
                "appearance.theme",
                None,
                json!("light"),
                json!("dark"),
                &acp
            ),
            Tier::Direct
        );
        assert_eq!(
            tier_with("approvals.max_turns", None, json!(40), json!(10), &acp),
            Tier::Direct
        );
        assert_eq!(
            tier_with("approvals.max_turns", None, json!(10), json!(40), &acp),
            Tier::Refused
        );
        assert_eq!(
            tier_with(
                "capabilities.developer",
                None,
                json!(false),
                json!(true),
                &acp
            ),
            Tier::Refused
        );
    }

    /// Step 6 for a record whose door gates a lowering too (the dictionary and the dictation
    /// history on a daemon that holds a key): the direct lowering asks a card, a raise stays a
    /// card, and where no card can be shown the lowering is refused before any card.
    #[test]
    fn a_record_door_that_gates_a_lowering_turns_it_into_a_card() {
        let stores = everything();
        let mut gated = process(&stores);
        gated.door_asks_person = true;
        for (id, from, to) in [
            ("dictionary.learn_from_chats", json!(true), json!(false)),
            ("dictionary.agent_terms", json!("add"), json!("suggest")),
            ("dictation.history", json!(true), json!(false)),
            ("dictation.public_by_default", json!(true), json!(false)),
        ] {
            assert_eq!(tier(id, from.clone(), to.clone()), Tier::Direct, "{id}");
            assert_eq!(
                tier_with(id, None, from.clone(), to.clone(), &gated),
                Tier::Card,
                "{id}"
            );
            assert_eq!(
                tier_with(id, None, to.clone(), from.clone(), &gated),
                Tier::Card,
                "{id} raised"
            );
            let mut keyless = process(&stores);
            keyless.door_asks_person = true;
            keyless.cards = false;
            assert_eq!(
                tier_with(id, None, from, to, &keyless),
                Tier::Refused,
                "{id}"
            );
        }
        // A config entry never asks its door this way: its gate is the configuration chain.
        assert_eq!(
            tier_with("approvals.max_turns", None, json!(40), json!(10), &gated),
            Tier::Direct
        );
    }

    /// A key Model setup owns, or one that names where data goes, is the person's whatever
    /// the entry claims: the door asks for more than a click.
    #[test]
    fn a_capability_or_destination_key_is_the_persons() {
        let registry = registry();
        let stores = everything();
        let process = process(&stores);
        for entry in &registry.settings {
            let Store::Config { key } = &entry.store else {
                continue;
            };
            if !(is_capability_key(key) || is_destination_key(key)) {
                continue;
            }
            let value = entry.default.clone().unwrap_or(Value::Null);
            let decision = tier_for(registry, entry, None, &Value::Null, &value, &process);
            assert!(
                decision.tier.at_least(Tier::Person),
                "{} came out {:?}",
                entry.id,
                decision.tier
            );
        }
    }
}
