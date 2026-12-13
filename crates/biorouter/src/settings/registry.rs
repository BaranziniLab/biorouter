//! The settings registry: `registry.json`, parsed once into typed structs.
//!
//! `registry.json` is the only hand-edited file. Every kind, class, store and rule is a
//! serde enum here, and every struct denies unknown fields, so a typo in the JSON fails
//! `cargo test -p biorouter --lib settings::` rather than reading as a setting nobody can
//! change. [`Registry::problems`] holds the rules serde cannot (census 1).
//!
//! Nothing here writes a setting. [`Entry::static_tier`] answers the parts of the tier
//! rule that depend only on the entry and the two values; the live parts (whether the
//! named tool is offered, an environment shadow, a lock, ACP) are added by
//! `settings::policy::tier_for` when the write path lands.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The registry source, compiled into the binary.
pub const REGISTRY_JSON: &str = include_str!("registry.json");

static REGISTRY: Lazy<Registry> = Lazy::new(|| {
    serde_json::from_str(REGISTRY_JSON)
        .unwrap_or_else(|error| panic!("settings/registry.json does not parse: {error}"))
});

/// The registry, parsed once. `registry_parses_and_every_entry_is_complete` holds that it
/// parses, so the panic above is a build defect, never a runtime state.
pub fn registry() -> &'static Registry {
    &REGISTRY
}

/// Entries per page of `describe {area}`, and the size above which an area lists its groups
/// first.
pub const PAGE_SIZE: usize = 25;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub version: u32,
    pub areas: Vec<AreaInfo>,
    pub groups: Vec<GroupInfo>,
    /// Section path table: a `resolveSettingsDeepLink` key to the path a person follows.
    pub sections: BTreeMap<String, String>,
    pub settings: Vec<Entry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AreaInfo {
    pub id: Area,
    pub label: String,
    pub summary: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInfo {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    Appearance,
    Layout,
    Display,
    General,
    Approvals,
    Safety,
    Capabilities,
    Contexts,
    AppSdk,
    Dictation,
    Dictionary,
    Usage,
    Privacy,
    ThisChat,
    Terminal,
    Advanced,
    /// Pointer and person entries for what other capabilities own. Searchable, never
    /// listed by `describe {}`.
    Elsewhere,
}

impl Area {
    pub fn as_str(self) -> &'static str {
        match self {
            Area::Appearance => "appearance",
            Area::Layout => "layout",
            Area::Display => "display",
            Area::General => "general",
            Area::Approvals => "approvals",
            Area::Safety => "safety",
            Area::Capabilities => "capabilities",
            Area::Contexts => "contexts",
            Area::AppSdk => "app_sdk",
            Area::Dictation => "dictation",
            Area::Dictionary => "dictionary",
            Area::Usage => "usage",
            Area::Privacy => "privacy",
            Area::ThisChat => "this_chat",
            Area::Terminal => "terminal",
            Area::Advanced => "advanced",
            Area::Elsewhere => "elsewhere",
        }
    }

    pub fn is_hidden(self) -> bool {
        self == Area::Elsewhere
    }
}

/// One setting, or one pointer to the place a setting lives.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// `area.name`; added, never renamed.
    pub id: String,
    pub area: Area,
    /// The group an entry of a large area is listed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub label: String,
    pub help: String,
    /// The person's words for `search`, paraphrases included.
    pub words: Vec<String>,
    /// Absent for entries the agent never sets (pointers, person entries, refused ones).
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub value_type: Option<ValueType>,
    /// What `reset` writes. `null` is a real value for a limit (no limit) or a shortcut
    /// (none); absent means the entry holds no value the agent can write.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub default: Option<Value>,
    pub store: Store,
    pub scope: Scope,
    pub effect: Effect,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reaches: Vec<Reach>,
    pub class: Class,
    pub rule: Rule,
    pub surfaces: Vec<Surface>,
    /// Where Settings shows it: a `resolveSettingsDeepLink` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<Ui>,
    /// Where it lives when that is not a Settings section ("The composer's model menu").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Keyed families only: where valid keys come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<KeysSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locks: Vec<Lock>,
    /// The model reads "set" or "not set", never the value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sensitive_value: bool,
    /// Listed and searchable, never settable, until the named check passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
}

/// Keeps `"default": null` apart from an absent `default`.
fn present<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ValueType {
    Enum {
        values: Vec<EnumValue>,
    },
    Bool {
        on: String,
        off: String,
        /// What a value does that its name does not say ("off hides nothing"), shown after
        /// the values wherever they are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Int {
        min: i64,
        max: i64,
        unit: String,
        example: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zero_means: Option<String>,
    },
    Number {
        min: f64,
        max: f64,
        unit: String,
        example: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zero_means: Option<String>,
        /// Which way the range runs, where the number alone does not say ("higher hides
        /// more"): shown after the range wherever the range is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Accepted as Settings shows it (80) and stored as the owner stores it (0.8).
    Percent {
        min: f64,
        max: f64,
        stored_as: PercentStorage,
        example: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zero_means: Option<String>,
    },
    /// A short validated string; never free prose.
    Text {
        pattern: String,
        example: String,
    },
    /// A key combination, or none.
    Shortcut,
    List {
        item: ListItem,
        max_items: usize,
    },
    /// A spending limit in dollars, tokens or both (`{"dollars": 5, "tokens": 1000}`), or none
    /// (`null`).
    Limit {
        units: Vec<LimitUnit>,
        /// Also takes [`UNLIMITED`]: no limit here even where a default sets one, so `null`
        /// then means "follow the default" (a chat's own usage limit).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unlimited: bool,
    },
    /// A family addressed as `id[key]`, each key holding one of `values`.
    Keyed {
        values: Vec<EnumValue>,
    },
}

impl ValueType {
    pub fn kind(&self) -> &'static str {
        match self {
            ValueType::Enum { .. } => "enum",
            ValueType::Bool { .. } => "bool",
            ValueType::Int { .. } => "int",
            ValueType::Number { .. } => "number",
            ValueType::Percent { .. } => "percent",
            ValueType::Text { .. } => "text",
            ValueType::Shortcut => "shortcut",
            ValueType::List { .. } => "list",
            ValueType::Limit { .. } => "limit",
            ValueType::Keyed { .. } => "keyed",
        }
    }

    fn is_numeric(&self) -> bool {
        matches!(
            self,
            ValueType::Int { .. } | ValueType::Number { .. } | ValueType::Percent { .. }
        )
    }

    /// Whether `value` is one this type accepts, as the model would send it.
    pub fn accepts(&self, value: &Value) -> bool {
        match self {
            ValueType::Enum { values } => value
                .as_str()
                .is_some_and(|text| values.iter().any(|candidate| candidate.value == text)),
            ValueType::Bool { .. } => value.is_boolean(),
            ValueType::Int { min, max, .. } => value
                .as_i64()
                .is_some_and(|number| (*min..=*max).contains(&number)),
            ValueType::Number { min, max, .. } | ValueType::Percent { min, max, .. } => value
                .as_f64()
                .is_some_and(|number| number >= *min && number <= *max),
            ValueType::Text { pattern, .. } => value.as_str().is_some_and(|text| {
                Regex::new(pattern).is_ok_and(|compiled| compiled.is_match(text))
            }),
            ValueType::Shortcut => value.is_null() || value.as_str().is_some_and(is_shortcut),
            ValueType::List { max_items, item } => value.as_array().is_some_and(|items| {
                items.len() <= *max_items && items.iter().all(|entry| item.accepts_value(entry))
            }),
            ValueType::Limit { units, unlimited } => {
                value.is_null()
                    || (*unlimited && value.as_str() == Some(UNLIMITED))
                    || value.as_object().is_some_and(|object| {
                        // Keys are unique, so every key known means each unit at most once.
                        !object.is_empty()
                            && object.iter().all(|(unit, amount)| {
                                units.iter().any(|known| known.as_str() == unit)
                                    && amount
                                        .as_f64()
                                        .is_some_and(|number| number.is_finite() && number > 0.0)
                            })
                    })
            }
            ValueType::Keyed { values } => value
                .as_str()
                .is_some_and(|text| values.iter().any(|candidate| candidate.value == text)),
        }
    }

    /// The value a spelling names, for the words the search, describe and refusal lines show:
    /// `"on"` or `"Off"` (or the type's own on and off labels) for a switch, a value's label
    /// (`"Off"`, `"Automatic"`) for a choice, `"80%"` or `"30 seconds"` for a number, the word
    /// that means zero (`"unlimited"`), `"none"` for an empty shortcut, list or limit, and
    /// `"$200"`, `"200 dollars"`, `"200 USD"` or `"500000 tokens"` for a limit. Anything else
    /// comes back unchanged for [`ValueType::accepts`] to judge, so a bare number is still not
    /// a limit.
    ///
    /// A spelling names exactly the value its canonical form names, so the value that is
    /// stored, compared, journaled and tiered is the canonical one, and the tier a change gets
    /// never depends on how it was spelled (`a_spelling_names_its_value`, and the host's
    /// `a_spelling_gets_the_tier_of_its_value`).
    pub fn normalize(&self, value: &Value) -> Value {
        match (self, value) {
            // A whole number sent as `30.0` is the integer 30.
            (ValueType::Int { .. }, Value::Number(number)) if number.as_i64().is_none() => number
                .as_f64()
                .and_then(whole_number)
                .map(Value::from)
                .unwrap_or_else(|| value.clone()),
            (_, Value::String(text)) => self.normalize_text(text).unwrap_or_else(|| value.clone()),
            _ => value.clone(),
        }
    }

    fn normalize_text(&self, text: &str) -> Option<Value> {
        let folded = text.trim().to_lowercase();
        let none = matches!(folded.as_str(), "none" | "null");
        match self {
            ValueType::Enum { values } | ValueType::Keyed { values } => {
                if values.iter().any(|candidate| candidate.value == text) {
                    return None;
                }
                values
                    .iter()
                    .find(|candidate| candidate.value.to_lowercase() == folded)
                    .or_else(|| {
                        values
                            .iter()
                            .find(|candidate| candidate.label.to_lowercase() == folded)
                    })
                    .map(|candidate| Value::String(candidate.value.clone()))
            }
            ValueType::Bool { on, off, .. } => {
                if ON_WORDS.contains(&folded.as_str()) || folded == on.to_lowercase() {
                    Some(Value::Bool(true))
                } else if OFF_WORDS.contains(&folded.as_str()) || folded == off.to_lowercase() {
                    Some(Value::Bool(false))
                } else {
                    None
                }
            }
            ValueType::Int {
                unit, zero_means, ..
            } => {
                if names_zero(&folded, zero_means.as_deref()) {
                    return Some(Value::from(0));
                }
                amount(strip_unit(&folded, unit))
                    .and_then(whole_number)
                    .map(Value::from)
            }
            ValueType::Number {
                unit, zero_means, ..
            } => {
                if names_zero(&folded, zero_means.as_deref()) {
                    return Some(number_value(0.0));
                }
                amount(strip_unit(&folded, unit)).map(number_value)
            }
            ValueType::Percent { zero_means, .. } => {
                if names_zero(&folded, zero_means.as_deref()) {
                    return Some(number_value(0.0));
                }
                let bare = folded
                    .strip_suffix('%')
                    .or_else(|| folded.strip_suffix("percent"))
                    .unwrap_or(&folded)
                    .trim();
                amount(bare).map(number_value)
            }
            ValueType::Text { .. } => None,
            ValueType::Shortcut => (none || folded.is_empty()).then_some(Value::Null),
            ValueType::List { .. } => none.then(|| Value::Array(Vec::new())),
            ValueType::Limit { units, unlimited } => {
                if none {
                    return Some(Value::Null);
                }
                if *unlimited && folded == UNLIMITED {
                    return Some(Value::String(UNLIMITED.into()));
                }
                limit_of(&folded, units)
            }
        }
    }
}

/// What a switch's "on" is called besides its own label.
const ON_WORDS: &[&str] = &["on", "true", "yes", "enabled", "enable"];
/// What a switch's "off" is called besides its own label.
const OFF_WORDS: &[&str] = &["off", "false", "no", "disabled", "disable"];

/// The words a switch takes for on and for off: the shared words, then its own labels.
pub fn switch_words(on: &str, off: &str) -> (Vec<String>, Vec<String>) {
    let words = |shared: &[&str], label: &str| {
        let mut words: Vec<String> = shared.iter().map(|word| word.to_string()).collect();
        words.push(label.to_lowercase());
        words
    };
    (words(ON_WORDS, on), words(OFF_WORDS, off))
}

/// Whether `folded` is the word a numeric type gives zero (`"unlimited"`, `"the default"` or
/// just `"default"`).
fn names_zero(folded: &str, zero_means: Option<&str>) -> bool {
    zero_means.is_some_and(|meaning| {
        let meaning = meaning.to_lowercase();
        folded == meaning || Some(folded) == meaning.strip_prefix("the ")
    })
}

/// `"30 seconds"` as `"30"`, for a type whose unit is seconds (or second).
fn strip_unit<'t>(folded: &'t str, unit: &str) -> &'t str {
    let unit = unit.to_lowercase();
    if unit.is_empty() {
        return folded;
    }
    let singular = unit.strip_suffix('s').unwrap_or(&unit);
    folded
        .strip_suffix(unit.as_str())
        .or_else(|| folded.strip_suffix(singular))
        .map(str::trim_end)
        .unwrap_or(folded)
}

/// A plain decimal (`200`, `0.5`, `-1`), or one with thousands separators (`1,000`, `500,000`).
/// A comma anywhere else is refused rather than read as a decimal point.
fn amount(text: &str) -> Option<f64> {
    static PLAIN: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^-?\d+(\.\d+)?$").expect("the plain amount pattern"));
    static GROUPED: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^\d{1,3}(,\d{3})+(\.\d+)?$").expect("the grouped amount pattern")
    });
    let text = text.trim();
    if PLAIN.is_match(text) {
        text.parse().ok()
    } else if GROUPED.is_match(text) {
        text.replace(',', "").parse().ok()
    } else {
        None
    }
}

fn whole_number(number: f64) -> Option<i64> {
    (number.is_finite() && number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0)
        .then_some(number as i64)
}

/// A number as the model would write it: `200`, not `200.0`, when it is whole.
fn number_value(number: f64) -> Value {
    match whole_number(number) {
        Some(whole) => Value::from(whole),
        None => Value::from(number),
    }
}

/// `"$200"`, `"200 dollars"`, `"200 usd"` or `"500000 tokens"` (folded) as a limit of the
/// units `units` lists, or several joined by `and`. A bare number names no unit, so it is none.
fn limit_of(folded: &str, units: &[LimitUnit]) -> Option<Value> {
    let mut limit = serde_json::Map::new();
    for part in folded.split(" and ") {
        let part = part.trim();
        let (unit, number) = if let Some(rest) = part.strip_prefix('$') {
            (LimitUnit::Dollars, rest.trim())
        } else if let Some(rest) = ["dollars", "dollar", "usd"]
            .iter()
            .find_map(|word| part.strip_suffix(word))
        {
            (LimitUnit::Dollars, rest.trim())
        } else if let Some(rest) = ["tokens", "token"]
            .iter()
            .find_map(|word| part.strip_suffix(word))
        {
            (LimitUnit::Tokens, rest.trim())
        } else {
            return None;
        };
        if !units.contains(&unit) || limit.contains_key(unit.as_str()) {
            return None;
        }
        limit.insert(unit.as_str().into(), number_value(amount(number)?));
    }
    Some(Value::Object(limit))
}

/// `Command+Shift+D`, `Control+Alt+Space`: modifiers then one key, joined by `+`.
fn is_shortcut(text: &str) -> bool {
    static SHORTCUT: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^((Command|Cmd|Control|Ctrl|Alt|Option|Shift|Super|CommandOrControl)\+)+[A-Za-z0-9]{1,6}$|^F[0-9]{1,2}$")
            .expect("the shortcut pattern compiles")
    });
    SHORTCUT.is_match(text)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnumValue {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Said on the card when a change moves to this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consequence: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PercentStorage {
    /// 80 is stored as 0.8.
    Fraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListItem {
    Command,
    Path,
    FileName,
    /// One done gate check, an object the done gate reads as
    /// [`SuccessCheck`](crate::agents::types::SuccessCheck): `{"type": "shell", "command": …}`,
    /// `output_contains` (`command`, `substring`), `file_exists` or `file_non_empty` (`path`),
    /// or `json_schema` (`path`, `schema`).
    SuccessCheck,
}

impl ListItem {
    /// Whether one list item has this kind's shape. A command, path or file name is a string
    /// ([`ListItem::accepts`]); a success check is an object that deserializes as the done gate
    /// reads it, carries no field its kind does not have, and whose command, path and text are
    /// each one line.
    pub fn accepts_value(self, item: &Value) -> bool {
        match self {
            ListItem::SuccessCheck => accepts_success_check(item),
            _ => item.as_str().is_some_and(|text| self.accepts(text)),
        }
    }

    /// Whether one item has this kind's shape, so a list cannot hold prose: a file name is one
    /// name with no folder, space or control character; a path or a command is one line. None
    /// may be blank. Paths and commands are `sensitive_value` (census), so the model never reads
    /// one back. A success check is an object, never a string.
    pub fn accepts(self, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        match self {
            ListItem::SuccessCheck => false,
            ListItem::FileName => {
                text.len() <= 128
                    && text != "."
                    && text != ".."
                    && !text.chars().any(|character| {
                        matches!(character, '/' | '\\')
                            || character.is_whitespace()
                            || character.is_control()
                    })
            }
            ListItem::Path | ListItem::Command => {
                text.len() <= 4096 && !text.chars().any(char::is_control)
            }
        }
    }
}

/// One done gate check as `done_gate.rs` reads `BIOROUTER_DONE_GATE_CHECKS`
/// (`get_param::<Vec<SuccessCheck>>`): it must deserialize, name only its kind's fields (serde
/// would ignore an extra one, so prose could ride along), and keep its command, path and
/// substring to one line, as a command list's item is. A JSON schema is an object.
fn accepts_success_check(item: &Value) -> bool {
    use crate::agents::types::SuccessCheck;

    let Some(object) = item.as_object() else {
        return false;
    };
    let Ok(check) = serde_json::from_value::<SuccessCheck>(item.clone()) else {
        return false;
    };
    let Ok(Value::Object(canonical)) = serde_json::to_value(&check) else {
        return false;
    };
    let fields = |map: &serde_json::Map<String, Value>| -> BTreeSet<String> {
        map.keys().filter(|key| *key != "type").cloned().collect()
    };
    if fields(object) != fields(&canonical) {
        return false;
    }
    let line = |text: &str| ListItem::Command.accepts(text);
    match &check {
        SuccessCheck::Shell { command } => line(command),
        SuccessCheck::OutputContains { command, substring } => line(command) && line(substring),
        SuccessCheck::FileExists { path } | SuccessCheck::FileNonEmpty { path } => {
            ListItem::Path.accepts(path)
        }
        SuccessCheck::JsonSchema { path, schema } => {
            ListItem::Path.accepts(path) && schema.is_object()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitUnit {
    Dollars,
    Tokens,
}

/// A `limit` that opts in with `unlimited` also takes this: no limit, whatever a default says.
pub const UNLIMITED: &str = "unlimited";

impl LimitUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            LimitUnit::Dollars => "dollars",
            LimitUnit::Tokens => "tokens",
        }
    }
}

/// Where a value lives and which owner writes it.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Store {
    /// A `config.yaml` key, read through `Config::get_param`.
    Config { key: String },
    /// A built-in capability's default for new chats, in `config.yaml`'s `extensions`.
    ExtensionDefault { key: String },
    /// `permission.yaml`, one level per tool.
    Permission { family: PermissionFamily },
    /// A record its own service owns (privacy switch, mixing, usage, dictionary,
    /// dictation history). `key` is the configuration key the record replaced or mirrors,
    /// so census 2 sees it registered.
    Record {
        record: String,
        field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    /// The calling chat's own state.
    Chat { field: String },
    /// A preference the app's windows own (local storage, session storage or a cookie).
    /// `key` may hold `{session}` for a chat-scoped preference.
    AppWindow {
        key: String,
        group: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        storage: Option<WindowStorage>,
    },
    /// A file the desktop's main process owns.
    Main {
        file: String,
        field: String,
        group: String,
    },
    /// Owned elsewhere: the answer names the tool or the place.
    Pointer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
    },
    /// Read only from the environment a process starts with.
    Env { key: String },
    /// Not a stored value: an act only the person does.
    Action,
}

impl Store {
    pub fn kind(&self) -> &'static str {
        match self {
            Store::Config { .. } => "config",
            Store::ExtensionDefault { .. } => "extension_default",
            Store::Permission { .. } => "permission",
            Store::Record { .. } => "record",
            Store::Chat { .. } => "chat",
            Store::AppWindow { .. } => "app_window",
            Store::Main { .. } => "main",
            Store::Pointer { .. } => "pointer",
            Store::Env { .. } => "env",
            Store::Action => "action",
        }
    }

    /// The configuration or environment key this store reads, for census 2.
    pub fn config_key(&self) -> Option<&str> {
        match self {
            Store::Config { key } | Store::Env { key } => Some(key),
            Store::Record { key, .. } => key.as_deref(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionFamily {
    Tool,
    Smart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowStorage {
    Local,
    Session,
    Cookie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Machine,
    AppWindow,
    Chat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Now,
    NextTurn,
    ThisChatAndNewChats,
    NewChats,
    NewWindows,
    NextSession,
    Restart,
    /// A tighter value applies at once and a looser one after a restart: the shell sandbox,
    /// whose engine pins the loosest value it first read (`SandboxPin` in the developer
    /// server). [`Entry::effect_of`] names the one a move gets.
    RestartToLoosen,
}

impl Effect {
    /// The words every answer uses for when a change applies.
    pub fn phrase(self) -> &'static str {
        match self {
            Effect::Now => "now",
            Effect::NextTurn => "from the next turn",
            Effect::ThisChatAndNewChats => "this chat and new chats",
            Effect::NewChats => "new chats",
            Effect::NewWindows => "new windows",
            Effect::NextSession => "the next terminal session",
            Effect::Restart => "after a restart",
            Effect::RestartToLoosen => "now when tightened, after a restart when loosened",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    Schedules,
    Background,
    /// Ollama and Llama Server read the value at each request.
    LocalProviderRequests,
    /// The desktop reads the value to decide which files a preview may open (`main.ts`,
    /// `readBiorouterMode`).
    DesktopFilePreviews,
    AllChatsNow,
}

impl Reach {
    pub fn phrase(self) -> &'static str {
        match self {
            Reach::Schedules => "scheduled runs",
            Reach::Background => "background work",
            Reach::LocalProviderRequests => "local model requests",
            Reach::DesktopFilePreviews => "the desktop's file previews",
            Reach::AllChatsNow => "every chat at once",
        }
    }
}

/// How sensitive a setting is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum Class {
    /// Colour, size, layout, order.
    #[serde(rename = "C")]
    Cosmetic,
    /// Convenience or behaviour with no privacy, spend or permission effect.
    #[serde(rename = "V")]
    Convenience,
    /// Widens what runs without the person, or acts outside the chat.
    #[serde(rename = "P")]
    Permission,
    /// A cap on turns, tool calls, time, tokens or money.
    #[serde(rename = "$")]
    Cap,
    /// Privacy or security core: weakens a safeguard or moves data further.
    #[serde(rename = "X")]
    Core,
    /// Deletes, resets or imports.
    #[serde(rename = "D")]
    Destructive,
}

impl Class {
    pub fn letter(self) -> &'static str {
        match self {
            Class::Cosmetic => "C",
            Class::Convenience => "V",
            Class::Permission => "P",
            Class::Cap => "$",
            Class::Core => "X",
            Class::Destructive => "D",
        }
    }

    /// P, $, X and D: never plainly direct (census 6).
    pub fn is_sensitive(self) -> bool {
        matches!(
            self,
            Class::Permission | Class::Cap | Class::Core | Class::Destructive
        )
    }
}

/// The input to the tier rule.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    Direct,
    Card,
    /// Every change needs the card (commands, paths).
    AnyChange,
    CardAndOsAuth,
    Person,
    Delegated,
    Refused {
        reason: String,
    },
    /// Loosening takes `loosen` (default card); tightening takes `tighten` (default direct).
    ByDirection {
        direction: Direction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loosen: Option<Tier>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tighten: Option<Tier>,
    },
}

/// Which way is looser.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// A higher number is looser (a raised cap); zero meaning "unlimited" is loosest.
    Higher,
    /// A lower number is looser.
    Lower,
    /// Enum values, safest first.
    Order(Vec<String>),
    /// The boolean value that widens.
    Looser(bool),
}

/// Who may make a change, weakest gate first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Direct,
    Card,
    CardAndOsAuth,
    Delegated,
    Person,
    Refused,
}

impl Tier {
    /// How much the tier asks of the person; "at least" in the golden table compares this.
    pub fn rank(self) -> u8 {
        match self {
            Tier::Direct => 0,
            Tier::Card => 1,
            Tier::CardAndOsAuth => 2,
            Tier::Delegated | Tier::Person => 3,
            Tier::Refused => 4,
        }
    }

    pub fn at_least(self, floor: Tier) -> bool {
        self.rank() >= floor.rank()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Desktop,
    Served,
    Terminal,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ui {
    pub section: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeysSource {
    /// The calling chat's live tool roster.
    Tools,
    /// The registry's built-in capability keys.
    Capabilities,
    /// The nine context ids.
    Contexts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum Lock {
    #[serde(rename = "managed:permissions")]
    ManagedPermissions,
    #[serde(rename = "managed:dictation")]
    ManagedDictation,
    #[serde(rename = "host_managed")]
    HostManaged,
    #[serde(rename = "managed:hooks")]
    ManagedHooks,
}

/// Which way a change moves along an entry's direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Looser,
    Tighter,
    Same,
    /// The entry has no direction (or a value is not on it).
    Unordered,
}

impl Entry {
    /// The keyed key in an `id[key]` address must match this.
    pub const KEY_PATTERN: &'static str = r"^[a-z0-9_]+(__[a-z0-9_]+)?$";

    pub fn is_keyed(&self) -> bool {
        matches!(self.value_type, Some(ValueType::Keyed { .. }))
    }

    /// The agent may hold a value for it: not a pointer, a person act, an environment read
    /// or a held row.
    pub fn is_settable(&self) -> bool {
        self.value_type.is_some()
            && self.held.is_none()
            && !matches!(
                self.rule,
                Rule::Person | Rule::Delegated | Rule::Refused { .. }
            )
            && !matches!(
                self.store,
                Store::Pointer { .. } | Store::Env { .. } | Store::Action
            )
    }

    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    /// The labels of an enum or keyed entry's values, for search.
    pub fn value_labels(&self) -> Vec<(&str, &str)> {
        match &self.value_type {
            Some(ValueType::Enum { values }) | Some(ValueType::Keyed { values }) => values
                .iter()
                .map(|value| (value.value.as_str(), value.label.as_str()))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Compare a move from `from` to `to` along the entry's direction. `Value::Null` is
    /// "unset".
    pub fn movement(&self, from: &Value, to: &Value) -> Movement {
        let Rule::ByDirection { direction, .. } = &self.rule else {
            return Movement::Unordered;
        };
        if from == to {
            return Movement::Same;
        }
        match direction {
            Direction::Looser(looser) => match (from.as_bool(), to.as_bool()) {
                (Some(_), Some(target)) if target == *looser => Movement::Looser,
                (Some(_), Some(_)) => Movement::Tighter,
                _ => Movement::Unordered,
            },
            Direction::Order(order) => {
                let position = |value: &Value| {
                    value
                        .as_str()
                        .and_then(|text| order.iter().position(|item| item == text))
                };
                match (position(from), position(to)) {
                    (Some(a), Some(b)) if b > a => Movement::Looser,
                    (Some(a), Some(b)) if b < a => Movement::Tighter,
                    (Some(_), Some(_)) => Movement::Same,
                    _ => Movement::Unordered,
                }
            }
            Direction::Higher | Direction::Lower => {
                let unlimited = self.zero_is_unlimited();
                // Zero meaning something else ("the provider's own limit") is off the line:
                // nobody can say whether it is looser, so it is asked.
                let zero_is_special = self.zero_means().is_some() && !unlimited;
                let looseness = |value: &Value| -> Option<f64> {
                    if value.is_null() {
                        // Unset means unlimited where zero does; otherwise unknown.
                        return unlimited.then_some(f64::INFINITY);
                    }
                    let number = value.as_f64()?;
                    if number == 0.0 {
                        if unlimited {
                            return Some(f64::INFINITY);
                        }
                        if zero_is_special {
                            return None;
                        }
                    }
                    Some(match direction {
                        Direction::Higher => number,
                        _ => -number,
                    })
                };
                match (looseness(from), looseness(to)) {
                    (Some(a), Some(b)) if b > a => Movement::Looser,
                    (Some(a), Some(b)) if b < a => Movement::Tighter,
                    (Some(_), Some(_)) => Movement::Same,
                    _ => Movement::Unordered,
                }
            }
        }
    }

    /// When a move from `from` to `to` applies: the entry's effect, with
    /// [`Effect::RestartToLoosen`] resolved to now for a tightening and after a restart for
    /// anything else.
    pub fn effect_of(&self, from: &Value, to: &Value) -> Effect {
        match self.effect {
            Effect::RestartToLoosen if self.movement(from, to) == Movement::Tighter => Effect::Now,
            Effect::RestartToLoosen => Effect::Restart,
            effect => effect,
        }
    }

    /// What zero means for a numeric entry, when it means something other than zero.
    pub fn zero_means(&self) -> Option<&str> {
        match &self.value_type {
            Some(ValueType::Int { zero_means, .. })
            | Some(ValueType::Number { zero_means, .. })
            | Some(ValueType::Percent { zero_means, .. }) => zero_means.as_deref(),
            _ => None,
        }
    }

    fn zero_is_unlimited(&self) -> bool {
        // "off" for a stop rule and "unlimited" for a cap both remove the limit.
        matches!(
            self.zero_means(),
            Some("unlimited") | Some("off") | Some("no ceiling")
        ) && matches!(
            self.rule,
            Rule::ByDirection {
                direction: Direction::Higher,
                ..
            }
        )
    }

    /// The tier the entry and the two values decide on their own: rule steps 1 to 7 with no
    /// live state. `settings::policy::tier_for` adds the rest (an absent tool, an environment
    /// shadow, a lock, ACP).
    pub fn static_tier(&self, from: &Value, to: &Value) -> Tier {
        if let Store::Pointer { tool, .. } = &self.store {
            return if tool.is_some() {
                Tier::Delegated
            } else {
                Tier::Person
            };
        }
        if matches!(self.store, Store::Env { .. }) || self.held.is_some() {
            return Tier::Refused;
        }
        match &self.rule {
            Rule::Refused { .. } => Tier::Refused,
            Rule::Person => Tier::Person,
            Rule::Delegated => Tier::Delegated,
            _ if self.class == Class::Destructive => Tier::Person,
            Rule::CardAndOsAuth => Tier::CardAndOsAuth,
            Rule::Card | Rule::AnyChange => Tier::Card,
            Rule::ByDirection {
                loosen, tighten, ..
            } => match self.movement(from, to) {
                Movement::Looser => loosen.unwrap_or(Tier::Card),
                Movement::Tighter => tighten.unwrap_or(Tier::Direct),
                Movement::Same => Tier::Direct,
                // Off the direction (an unset value with no unlimited meaning): ask.
                Movement::Unordered => loosen.unwrap_or(Tier::Card),
            },
            Rule::Direct => Tier::Direct,
        }
    }
}

impl Registry {
    pub fn entry(&self, id: &str) -> Option<&Entry> {
        let id = match id {
            "capabilities.autovisualiser" | "capabilities.autovisualizer" => "capabilities.a2ui",
            _ => id,
        };
        self.settings.iter().find(|entry| entry.id == id)
    }

    pub fn entries_in(&self, area: Area) -> impl Iterator<Item = &Entry> {
        self.settings.iter().filter(move |entry| entry.area == area)
    }

    pub fn area_info(&self, area: Area) -> Option<&AreaInfo> {
        self.areas.iter().find(|info| info.id == area)
    }

    pub fn group_label(&self, group: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|info| info.id == group)
            .map(|info| info.label.as_str())
    }

    /// "Settings > Chats > Approval mode" for an entry shown in Settings, else its `place`.
    pub fn place_of<'a>(&'a self, entry: &'a Entry) -> Option<&'a str> {
        entry
            .ui
            .as_ref()
            .and_then(|ui| self.sections.get(&ui.section))
            .map(String::as_str)
            .or(entry.place.as_deref())
    }

    /// Every configuration or environment key the registry reads.
    pub fn config_keys(&self) -> BTreeSet<&str> {
        self.settings
            .iter()
            .filter_map(|entry| entry.store.config_key())
            .collect()
    }

    /// Every rule serde cannot hold (census 1). Empty when the registry is complete.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut seen = HashSet::new();
        let id_shape = Regex::new(r"^[a-z][a-z_]*\.[a-z][a-z0-9_]*$").expect("id pattern");
        let groups: HashSet<&str> = self.groups.iter().map(|group| group.id.as_str()).collect();
        let listed_areas: HashSet<Area> = self.areas.iter().map(|info| info.id).collect();

        for info in &self.areas {
            if self.entries_in(info.id).next().is_none() {
                problems.push(format!("area {} has no entry", info.id.as_str()));
            }
        }

        for entry in &self.settings {
            let id = entry.id.as_str();
            let mut say = |problem: String| problems.push(format!("{id}: {problem}"));
            if !seen.insert(id) {
                say("a second entry has this id".into());
            }
            if !id_shape.is_match(id) {
                say("the id is not `area.name` in lowercase".into());
            }
            if id.split('.').next() != Some(entry.area.as_str()) {
                say(format!(
                    "the id does not start with its area `{}`",
                    entry.area.as_str()
                ));
            }
            if !listed_areas.contains(&entry.area) {
                say("its area is not in the area list".into());
            }
            if entry.label.trim().is_empty() {
                say("no label".into());
            }
            if !entry.help.trim().ends_with('.') || entry.help.trim().len() < 10 {
                say("the help is not a sentence".into());
            }
            if entry.words.is_empty() || entry.words.iter().any(|word| word.trim().is_empty()) {
                say("no search words".into());
            }
            if entry.words.iter().any(|word| *word != word.to_lowercase()) {
                say("search words are lowercase".into());
            }
            if entry.surfaces.is_empty() {
                say("no surface".into());
            }
            if let Some(group) = &entry.group {
                if !groups.contains(group.as_str()) {
                    say(format!("group `{group}` is not in the group list"));
                }
            }
            if let Some(ui) = &entry.ui {
                if !self.sections.contains_key(&ui.section) {
                    say(format!(
                        "ui section `{}` is not in the section table",
                        ui.section
                    ));
                }
            }
            if entry.ui.is_none() && entry.place.is_none() && entry.area != Area::Elsewhere {
                // Every setting the person can reach names where; advanced and environment
                // tunables have no Settings control and say so through their store.
                let no_control = matches!(entry.store, Store::Config { .. } | Store::Env { .. });
                if !no_control {
                    say("names no place (ui or place)".into());
                }
            }
            problems_of_type(entry, &mut say);
            problems_of_rule(entry, &mut say);
            problems_of_store(entry, &mut say);
        }

        // An area over a page lists its groups first, so every entry needs one.
        for info in &self.areas {
            if info.id.is_hidden() {
                continue;
            }
            let entries: Vec<&Entry> = self.entries_in(info.id).collect();
            if entries.len() > PAGE_SIZE {
                for entry in &entries {
                    if entry.group.is_none() {
                        problems.push(format!(
                            "{}: area {} has more than {PAGE_SIZE} entries, so each needs a group",
                            entry.id,
                            info.id.as_str()
                        ));
                    }
                }
                let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
                for entry in &entries {
                    if let Some(group) = entry.group() {
                        *counts.entry(group).or_default() += 1;
                    }
                }
                for (group, count) in counts {
                    if count > PAGE_SIZE {
                        problems.push(format!("group {group} has {count} entries, over a page"));
                    }
                }
            }
        }
        problems
    }
}

fn problems_of_type(entry: &Entry, say: &mut impl FnMut(String)) {
    let Some(value_type) = &entry.value_type else {
        if entry.is_keyed() || entry.keys.is_some() {
            say("`keys` names a source but the entry has no keyed type".into());
        }
        let needs_type = !matches!(
            entry.rule,
            Rule::Person | Rule::Delegated | Rule::Refused { .. }
        );
        if needs_type {
            say("a settable entry needs a type".into());
        }
        if entry.default.is_some() {
            say("a default with no type".into());
        }
        return;
    };
    match value_type {
        ValueType::Enum { values } | ValueType::Keyed { values } => {
            let mut seen = HashSet::new();
            if values.len() < 2 {
                say("an enum needs at least two values".into());
            }
            for value in values {
                if value.label.trim().is_empty() {
                    say(format!("value `{}` has no label", value.value));
                }
                if !seen.insert(value.value.as_str()) {
                    say(format!("value `{}` is listed twice", value.value));
                }
            }
        }
        ValueType::Int {
            min,
            max,
            unit,
            example,
            ..
        } => {
            if min > max || !(min..=max).contains(&example) || unit.trim().is_empty() {
                say("an int needs min <= example <= max and a unit".into());
            }
        }
        ValueType::Number {
            min,
            max,
            unit,
            example,
            ..
        } => {
            if min > max || example < min || example > max || unit.trim().is_empty() {
                say("a number needs min <= example <= max and a unit".into());
            }
        }
        ValueType::Percent {
            min, max, example, ..
        } => {
            if min > max || example < min || example > max || *max > 100.0 || *min < 0.0 {
                say("a percent needs 0 <= min <= example <= max <= 100".into());
            }
        }
        ValueType::Text { pattern, example } => match Regex::new(pattern) {
            Ok(compiled) => {
                if !pattern.starts_with('^') || !pattern.ends_with('$') {
                    say("a text pattern is anchored at both ends".into());
                }
                if !compiled.is_match(example) {
                    say(format!(
                        "the example `{example}` does not match the pattern"
                    ));
                }
            }
            Err(error) => say(format!("the text pattern does not compile: {error}")),
        },
        ValueType::List { max_items, .. } => {
            if *max_items == 0 {
                say("a list needs max_items".into());
            }
        }
        ValueType::Limit { units, .. } => {
            if units.is_empty() {
                say("a limit needs units".into());
            }
        }
        ValueType::Bool { on, off, .. } => {
            if on.trim().is_empty() || off.trim().is_empty() {
                say("a bool names both values".into());
            }
        }
        ValueType::Shortcut => {}
    }
    if entry.is_keyed() != entry.keys.is_some() {
        say("a keyed family names its `keys` source, and only a keyed family does".into());
    }
    match &entry.default {
        None if !entry.is_keyed() => say("a typed entry needs a default".into()),
        Some(default) if !value_type.accepts(default) => {
            say(format!("the default {default} is not a valid value"))
        }
        _ => {}
    }
}

fn problems_of_rule(entry: &Entry, say: &mut impl FnMut(String)) {
    if let Rule::ByDirection {
        direction,
        loosen,
        tighten,
    } = &entry.rule
    {
        let fits = match (direction, &entry.value_type) {
            (Direction::Looser(_), Some(ValueType::Bool { .. })) => true,
            (Direction::Order(order), Some(ValueType::Enum { values }))
            | (Direction::Order(order), Some(ValueType::Keyed { values })) => {
                let listed: BTreeSet<&str> = values.iter().map(|v| v.value.as_str()).collect();
                let ordered: BTreeSet<&str> = order.iter().map(String::as_str).collect();
                listed == ordered && order.len() == values.len()
            }
            (Direction::Higher | Direction::Lower, Some(value_type)) => value_type.is_numeric(),
            _ => false,
        };
        if !fits {
            say("the direction does not fit the type".into());
        }
        for tier in [loosen, tighten].into_iter().flatten() {
            if matches!(tier, Tier::Delegated | Tier::Person | Tier::Refused) {
                say("a direction's tiers are direct, card or card_and_os_auth".into());
            }
        }
        if let (Some(loosen), Some(tighten)) = (loosen, tighten) {
            if tighten.rank() > loosen.rank() {
                say("tightening asks more than loosening".into());
            }
        }
    }
    if matches!(entry.rule, Rule::Delegated)
        && !matches!(entry.store, Store::Pointer { tool: Some(_), .. })
    {
        say("a delegated entry is a pointer naming its tool".into());
    }
    if entry.held.is_some() && entry.class.is_sensitive() {
        say("only a non-sensitive row may be held".into());
    }
}

fn problems_of_store(entry: &Entry, say: &mut impl FnMut(String)) {
    match &entry.store {
        Store::Pointer { tool, .. } => {
            if entry.area != Area::Elsewhere {
                say("pointers live in the elsewhere area".into());
            }
            let expected = if tool.is_some() {
                Rule::Delegated
            } else {
                Rule::Person
            };
            if entry.rule != expected {
                say("a pointer with a tool is delegated, one without is person".into());
            }
        }
        Store::Env { key } => {
            if !matches!(entry.rule, Rule::Refused { .. }) {
                say(format!("environment key {key} can only be refused"));
            }
        }
        Store::Action => {
            if entry.rule != Rule::Person {
                say("an action is the person's".into());
            }
        }
        Store::AppWindow { key, .. } => {
            let chat_key = key.contains("{session}");
            if chat_key != (entry.scope == Scope::Chat) {
                say("a window key holds {session} exactly when the scope is chat".into());
            }
            if !chat_key && entry.scope != Scope::AppWindow {
                say("a window preference has app_window scope".into());
            }
        }
        Store::Main { .. } => {
            if entry.scope == Scope::Chat {
                say("main's files are not per chat".into());
            }
        }
        Store::Chat { .. } => {
            if entry.scope != Scope::Chat {
                say("a chat store has chat scope".into());
            }
        }
        Store::Permission { .. } => {
            if !entry.is_keyed() {
                say("a permission store is a keyed family".into());
            }
        }
        Store::Config { key } | Store::ExtensionDefault { key } => {
            if key.trim().is_empty() {
                say("an empty key".into());
            }
            if entry.scope != Scope::Machine {
                say("a configuration key is machine-wide".into());
            }
        }
        Store::Record { .. } => {}
    }
}
