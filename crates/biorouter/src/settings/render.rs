//! The text the model reads: one line per setting, pages of 25, one setting in full.
//!
//! Every list uses one line per setting, each field after the value named, so a tier word is
//! never read as a value:
//!
//! ```text
//! appearance.theme | Theme = system | values: light, dark, system | change: direct
//! approvals.mode | Approval mode = auto | values: chat, approve, smart_approve, auto | change: looser (toward auto) needs approval; this chat and new chats
//! elsewhere.default_model | Default model | change: use models__change set_default
//! ```
//!
//! The budgets the tests hold: a page under 700 tokens, `describe {id}` under 260,
//! `describe {}` under 300 and `get` of 16 under 600. Text comes from the registry and the
//! value reader only; nothing the model sent is echoed back except a refused id.

use serde_json::{json, Value};

use super::effective::{Effective, Source};
use super::registry::{
    Area, Class, Direction, Entry, LimitUnit, Registry, Rule, Store, Tier, ValueType, PAGE_SIZE,
    UNLIMITED,
};
use super::search::{nearest_ids, SearchResult, CHAT_DEFAULTS, MODE_ONLY};

/// How a value is read for rendering: the daemon passes its effective reader, tests pass a
/// fixed table.
pub type Reader<'r> = dyn Fn(&Entry) -> Effective + 'r;

/// How one key of a keyed family is read for a line: its level, or `None` where it is unset or
/// not read here.
pub type KeyReader<'r> = dyn Fn(&Entry, &str) -> Option<String> + 'r;

/// No key read: every key's line says `not set`.
pub fn no_key_levels(_entry: &Entry, _key: &str) -> Option<String> {
    None
}

/// The key a keyed family's line puts in its address when no key matched: the family is set
/// one tool at a time, never as a whole (preview 7, strong E04).
pub const ANY_TOOL: &str = "<tool>";

/// Whether a tool (prefixed, `models__change`) is offered in the calling chat: a setting owned
/// by another capability names its tool only where the chat has it, and the person's place
/// otherwise, as its tier does (E17).
pub type Offered<'r> = dyn Fn(&str) -> bool + Sync + 'r;

/// Every tool offered: the text a pointer reads wherever its tool exists.
pub fn every_tool(_tool: &str) -> bool {
    true
}

/// The calling chat, as its answers are written for it: the tools it is offered, and whether it
/// runs over ACP, which takes cosmetic changes and tightening only (decision O-8), so a line
/// says what a change can do there (L6).
#[derive(Clone, Copy)]
pub struct Reach<'r> {
    pub offered: &'r Offered<'r>,
    pub acp: bool,
}

impl<'r> Reach<'r> {
    /// A chat offered the tools `offered` says, not over ACP.
    pub fn offered(offered: &'r Offered<'r>) -> Self {
        Self {
            offered,
            acp: false,
        }
    }
}

/// Every tool offered, not over ACP.
pub fn everywhere() -> Reach<'static> {
    Reach::offered(&every_tool)
}

/// Why a value is not shown: the sentence for a source that carries none. A chat's own value
/// that the window with the chat open holds reads the sentence a change gets where no window
/// has the chat open (L2), so the model neither guesses it nor gives up on it.
pub fn unread_text(entry: &Entry, source: Source) -> String {
    match source {
        Source::NoWindow => "no Biorouter window reported it in the last minute".into(),
        Source::DesktopApp => super::policy::DESKTOP_APP_SETTING.into(),
        Source::ChatWindow => format!(
            "held by the window that has this chat open; if no window has it open, open this \
             chat to change its {}",
            entry.label.to_lowercase()
        ),
        _ => "not read in this process".into(),
    }
}

/// A value as the model reads it, or `None` when this process cannot read it.
pub fn value_text(entry: &Entry, effective: &Effective) -> Option<String> {
    let value = match (&effective.value, effective.source) {
        (_, Source::NoValue | Source::NoWindow | Source::DesktopApp | Source::ChatWindow) => {
            return None
        }
        (None, Source::NotReadHere) => return None,
        (None, _) => Value::Null,
        (Some(value), _) => value.clone(),
    };
    if entry.sensitive_value {
        let set = match &value {
            Value::Null => false,
            Value::String(text) => !text.trim().is_empty(),
            Value::Array(items) => !items.is_empty(),
            _ => true,
        };
        return Some(if set { "set" } else { "not set" }.into());
    }
    Some(format_value(entry, &value))
}

pub(crate) fn format_value(entry: &Entry, value: &Value) -> String {
    match (&entry.value_type, value) {
        (Some(ValueType::Bool { .. }), Value::Bool(on)) => if *on { "on" } else { "off" }.into(),
        (Some(ValueType::Percent { .. }), Value::Number(number)) => format!("{number}%"),
        // Where `unlimited` is its own value, `null` follows the default rather than lifting it.
        (
            Some(ValueType::Limit {
                unlimited: true, ..
            }),
            Value::Null,
        ) => "the default".into(),
        (Some(ValueType::Limit { .. }), Value::Null) => "none".into(),
        (Some(ValueType::Limit { .. }), Value::Object(object)) => object
            .iter()
            .map(|(unit, amount)| match unit.as_str() {
                "dollars" => format!("${amount}"),
                _ => format!("{amount} {unit}"),
            })
            .collect::<Vec<_>>()
            .join(", "),
        (Some(ValueType::Shortcut), Value::Null) => "none".into(),
        (Some(ValueType::List { .. }), Value::Array(items)) if items.is_empty() => "none".into(),
        (Some(ValueType::List { .. }), Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| item.to_string())
            })
            .collect::<Vec<_>>()
            .join(", "),
        (Some(ValueType::Int { zero_means, .. }), Value::Number(number))
        | (Some(ValueType::Number { zero_means, .. }), Value::Number(number))
            if number.as_f64() == Some(0.0) =>
        {
            match zero_means {
                Some(meaning) => format!("0 ({meaning})"),
                None => "0".into(),
            }
        }
        (_, Value::String(text)) => text.clone(),
        (_, Value::Null) => "not set".into(),
        (_, other) => other.to_string(),
    }
}

/// The values a setting takes, in a few words.
pub fn values_text(entry: &Entry) -> Option<String> {
    let text = match entry.value_type.as_ref()? {
        ValueType::Enum { values } => values
            .iter()
            .map(|value| value.value.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        ValueType::Keyed { values } => format!(
            "per key: {}",
            values
                .iter()
                .map(|value| value.value.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ValueType::Bool { note: None, .. } => "on, off".into(),
        ValueType::Bool {
            note: Some(note), ..
        } => format!("on, off ({note})"),
        ValueType::Int {
            min,
            max,
            unit,
            zero_means,
            ..
        } => range_text(
            &min.to_string(),
            &max.to_string(),
            unit,
            zero_means.as_deref(),
            None,
        ),
        ValueType::Number {
            min,
            max,
            unit,
            zero_means,
            note,
            ..
        } => range_text(
            &min.to_string(),
            &max.to_string(),
            unit,
            zero_means.as_deref(),
            note.as_deref(),
        ),
        ValueType::Percent {
            min,
            max,
            zero_means,
            ..
        } => range_text(
            &min.to_string(),
            &format!("{max}%"),
            "",
            zero_means.as_deref(),
            None,
        ),
        ValueType::Text { example, .. } => format!("text like {example}"),
        ValueType::Shortcut => "a key combination, or none".into(),
        ValueType::List { item, .. } => match item {
            super::registry::ListItem::Command => "a list of commands".into(),
            super::registry::ListItem::Path => "a list of folders".into(),
            super::registry::ListItem::FileName => "a list of file names".into(),
            super::registry::ListItem::SuccessCheck => concat!(
                "a list of checks, each one of {\"type\": \"shell\", \"command\"}, ",
                "{\"type\": \"output_contains\", \"command\", \"substring\"}, ",
                "{\"type\": \"file_exists\", \"path\"}, ",
                "{\"type\": \"file_non_empty\", \"path\"} or ",
                "{\"type\": \"json_schema\", \"path\", \"schema\"}"
            )
            .into(),
        },
        ValueType::Limit { units, unlimited } => limit_shape(units, *unlimited),
    };
    Some(text)
}

/// The shape a limit takes, with an example per unit: `{"dollars": 200} or
/// {"tokens": 500000}, or none`, and `"unlimited"` where the limit takes it. One text for the
/// search and describe lines, the refusal and each owner's own refusal (E16): a bare number
/// names no unit, so only the shape says what to send.
pub fn limit_shape(units: &[LimitUnit], unlimited: bool) -> String {
    let examples = units
        .iter()
        .map(|unit| match unit {
            LimitUnit::Dollars => r#"{"dollars": 200}"#,
            LimitUnit::Tokens => r#"{"tokens": 500000}"#,
        })
        .collect::<Vec<_>>()
        .join(" or ");
    if unlimited {
        format!("{examples}, \"{UNLIMITED}\", or none to follow the default")
    } else {
        format!("{examples}, or none")
    }
}

/// [`limit_shape`] for a limit entry; every limit takes dollars and tokens unless it says.
pub fn limit_shape_of(entry: &Entry) -> String {
    match &entry.value_type {
        Some(ValueType::Limit { units, unlimited }) => limit_shape(units, *unlimited),
        _ => limit_shape(&[LimitUnit::Dollars, LimitUnit::Tokens], false),
    }
}

/// `0 to 1 priority, higher hides more`: the range, what 0 means, and which way it runs.
fn range_text(
    min: &str,
    max: &str,
    unit: &str,
    zero_means: Option<&str>,
    note: Option<&str>,
) -> String {
    let unit = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    let mut text = format!("{min} to {max}{unit}");
    if let Some(meaning) = zero_means {
        text.push_str(&format!(", 0 {meaning}"));
    }
    if let Some(note) = note {
        text.push_str(&format!(", {note}"));
    }
    text
}

/// The words for a value on a direction: `on`, `off`, or the value itself.
fn direction_value(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}

fn tier_phrase(tier: Tier) -> &'static str {
    match tier {
        Tier::Direct => "is direct",
        Tier::Card => "needs approval",
        Tier::CardAndOsAuth => "needs approval and your computer's sign-in",
        Tier::Delegated | Tier::Person => "is the person's",
        Tier::Refused => "is refused",
    }
}

/// How a change is approved, as one clause, where every tool is offered.
pub fn approval_text(registry: &Registry, entry: &Entry) -> String {
    approval_text_in(registry, entry, everywhere())
}

/// Where an ACP chat changes what it may not: the app or a desktop chat (`ACP_REFUSAL`).
const ACP_ELSEWHERE: &str = "only in the Biorouter app or a desktop chat";

/// What an ACP chat may change of a setting that is not cosmetic: the tightening direction at
/// once, nothing else (decision O-8). A capability switched off is a tightening.
fn acp_clause(entry: &Entry) -> String {
    let tighter = match (&entry.store, &entry.rule) {
        (Store::ExtensionDefault { .. }, _) => Some("off".to_string()),
        (
            _,
            Rule::ByDirection {
                direction, tighten, ..
            },
        ) if tighten.unwrap_or(Tier::Direct) == Tier::Direct => Some(match direction {
            Direction::Looser(value) => direction_value(!*value).to_string(),
            Direction::Order(order) => match order.first() {
                Some(first) => format!("tighter (toward {first})"),
                None => "tighter".into(),
            },
            Direction::Higher if entry.zero_means().is_some() => "lowering, not to 0".into(),
            Direction::Higher => "lowering".into(),
            Direction::Lower => "raising".into(),
        }),
        _ => None,
    };
    match tighter {
        Some(tighter) => format!("{tighter} is direct; the other way {ACP_ELSEWHERE}"),
        None => ACP_ELSEWHERE.to_string(),
    }
}

/// How a change is approved, as one clause, in the chat `reach` describes: a pointer whose tool
/// the chat lacks is the person's, at its place, and an ACP chat reads what ACP takes.
pub fn approval_text_in(registry: &Registry, entry: &Entry, reach: Reach<'_>) -> String {
    if entry.held.is_some() {
        return "not settable yet".into();
    }
    let place = registry.place_of(entry).unwrap_or("Settings");
    let clause = match (&entry.store, &entry.rule) {
        (
            Store::Pointer {
                tool: Some(tool),
                action,
            },
            _,
        ) if (reach.offered)(tool) => {
            return match action {
                Some(action) => format!("use {tool} {action}"),
                None => format!("use {tool}"),
            };
        }
        // A pointer with no tool, or one whose tool this chat is not offered, is the person's.
        (Store::Pointer { .. }, _) | (_, Rule::Person) => {
            return format!("only the person, in {place}");
        }
        (_, Rule::Refused { .. }) | (Store::Env { .. }, _) => {
            return format!(
                "refused: {}",
                super::policy::refusal_reason(entry).unwrap_or_default()
            );
        }
        (_, Rule::Delegated) => return "owned by another tool".into(),
        _ if reach.acp
            && (entry.class != Class::Cosmetic || !matches!(entry.rule, Rule::Direct)) =>
        {
            acp_clause(entry)
        }
        (_, Rule::Direct) => "direct".to_string(),
        (_, Rule::Card) => "needs approval".to_string(),
        (_, Rule::AnyChange) => "any change needs approval".to_string(),
        (_, Rule::CardAndOsAuth) => "needs approval and your computer's sign-in".to_string(),
        (
            _,
            Rule::ByDirection {
                direction,
                loosen,
                tighten,
            },
        ) => {
            let looser = match direction {
                Direction::Looser(value) => direction_value(*value).to_string(),
                Direction::Order(order) => match order.last() {
                    Some(last) => format!("looser (toward {last})"),
                    None => "looser".into(),
                },
                Direction::Higher => {
                    if entry.zero_means().is_some() {
                        "raising or 0".into()
                    } else {
                        "raising".into()
                    }
                }
                Direction::Lower => "lowering".into(),
            };
            let loosen = loosen.unwrap_or(Tier::Card);
            let tighten = tighten.unwrap_or(Tier::Direct);
            if tighten == Tier::Direct {
                format!("{looser} {}", tier_phrase(loosen))
            } else {
                format!(
                    "{looser} {}; the other way {}",
                    tier_phrase(loosen),
                    tier_phrase(tighten)
                )
            }
        }
    };
    match entry.effect.phrase() {
        "now" => clause,
        effect => format!("{clause}; {effect}"),
    }
}

/// One line for one setting.
pub fn line(registry: &Registry, entry: &Entry, effective: &Effective) -> String {
    line_for(
        registry,
        entry,
        &[],
        effective,
        &no_key_levels,
        everywhere(),
    )
}

/// The most keys a keyed family's search line names, its best key included; the rest are
/// counted.
const KEYS_NAMED: usize = 4;

/// Where a setting applies, when its id alone does not say: a [`MODE_ONLY`] family's mode, and
/// this chat's own value with the default every chat starts from ([`CHAT_DEFAULTS`]), which a
/// model set for "compact chats" with the default listed first (preview 7, weak E06).
pub fn scope_text(entry: &Entry) -> Option<String> {
    if let Some(family) = MODE_ONLY.iter().find(|family| family.id == entry.id) {
        return Some(family.scope.to_string());
    }
    CHAT_DEFAULTS
        .iter()
        .find(|(chat, _)| *chat == entry.id)
        .map(|(_, default)| format!("only this chat; for every chat use {default}"))
}

/// The values field of a line: `values: a, b`, or `values per key: a, b` for a keyed family.
fn values_field(values: &str) -> String {
    match values.strip_prefix("per key: ") {
        Some(levels) => format!("values per key: {levels}"),
        None => format!("values: {values}"),
    }
}

/// One line for `entry`. A keyed family is one line however many of the chat's tools a search
/// matched (preview 6, E11), led by its best key's address and level, `id[key] | Label = level`,
/// with the other keys after it; with no key matched its address is `id[<tool>]`. A family line
/// that showed only its id read as one setting for every tool, and a retry wrote both families
/// (preview 7, strong E04).
fn line_for(
    registry: &Registry,
    entry: &Entry,
    keys: &[String],
    effective: &Effective,
    key_level: &KeyReader<'_>,
    reach: Reach<'_>,
) -> String {
    let keyed = entry.is_keyed();
    let (address, value) = match (keyed, keys.first()) {
        (true, Some(key)) => (
            format!("{}[{key}]", entry.id),
            Some(key_level(entry, key).unwrap_or_else(|| "not set".into())),
        ),
        (true, None) => (format!("{}[{ANY_TOOL}]", entry.id), None),
        (false, _) => (entry.id.clone(), value_text(entry, effective)),
    };
    let mut parts = Vec::with_capacity(6);
    match value {
        Some(value) => parts.push(format!("{address} | {} = {value}", entry.label)),
        None => parts.push(format!("{address} | {}", entry.label)),
    }
    if let Some(scope) = scope_text(entry) {
        parts.push(format!("scope: {scope}"));
    }
    if let [_, others @ ..] = keys {
        if !others.is_empty() {
            let shown = others.len().min(KEYS_NAMED - 1);
            let named = others[..shown].join(", ");
            parts.push(match others.len() - shown {
                0 => format!("also matches: {named}"),
                more => format!("also matches: {named} and {more} more"),
            });
        }
    }
    if entry.is_settable() || entry.held.is_some() {
        if let Some(values) = values_text(entry) {
            parts.push(values_field(&values));
        }
    }
    parts.push(format!(
        "change: {}",
        approval_text_in(registry, entry, reach)
    ));
    parts.join(" | ")
}

/// `describe {}`: the actions and the areas with a count each.
pub fn describe_root(registry: &Registry) -> String {
    let mut out = vec![
        "Biorouter settings by area. describe {area} lists an area, describe {id} shows one setting, search {query} finds one, get {ids} reads values.".to_string(),
    ];
    for info in registry.areas.iter().filter(|info| !info.id.is_hidden()) {
        let count = registry.entries_in(info.id).count();
        out.push(format!("{} ({count}): {}", info.id.as_str(), info.summary));
    }
    out.push(
        "Models, extensions, skills, knowledge, schedules and Crew have their own tools; search names the one."
            .into(),
    );
    out.join("\n")
}

/// `describe {area}`, `{area, group}` and `{area, page}`, where every tool is offered.
pub fn describe_area(
    registry: &Registry,
    area: Area,
    group: Option<&str>,
    page: usize,
    read: &Reader<'_>,
) -> Result<String, String> {
    describe_area_in(registry, area, group, page, read, everywhere())
}

/// [`describe_area`] in the chat `reach` describes.
pub fn describe_area_in(
    registry: &Registry,
    area: Area,
    group: Option<&str>,
    page: usize,
    read: &Reader<'_>,
    reach: Reach<'_>,
) -> Result<String, String> {
    let info = registry
        .area_info(area)
        .ok_or_else(|| format!("No area `{}`.", area.as_str()))?;
    let all: Vec<&Entry> = registry.entries_in(area).collect();
    let grouped = all.len() > PAGE_SIZE && all.iter().all(|entry| entry.group.is_some());

    if grouped && group.is_none() {
        if page > 1 {
            return Err(format!(
                "{} lists its groups first; describe {{area: \"{}\", group}} pages one.",
                info.label,
                area.as_str()
            ));
        }
        let mut groups: Vec<(&str, usize)> = Vec::new();
        for entry in &all {
            let name = entry.group().unwrap_or_default();
            match groups.iter_mut().find(|(seen, _)| *seen == name) {
                Some((_, count)) => *count += 1,
                None => groups.push((name, 1)),
            }
        }
        let mut out = vec![format!(
            "{} has {} settings in groups; describe {{area: \"{}\", group}} lists one:",
            info.label,
            all.len(),
            area.as_str()
        )];
        for (name, count) in groups {
            let label = registry.group_label(name).unwrap_or(name);
            out.push(format!("{name} ({count}): {label}"));
        }
        return Ok(out.join("\n"));
    }

    let selected: Vec<&Entry> = match group {
        Some(name) => {
            let in_group: Vec<&Entry> = all
                .iter()
                .copied()
                .filter(|entry| entry.group() == Some(name))
                .collect();
            if in_group.is_empty() {
                let known: Vec<&str> = {
                    let mut names: Vec<&str> = all.iter().filter_map(|e| e.group()).collect();
                    names.dedup();
                    names
                };
                return Err(if known.is_empty() {
                    format!("{} has no groups.", info.label)
                } else {
                    format!(
                        "No group `{name}` in {}. Groups: {}.",
                        area.as_str(),
                        known.join(", ")
                    )
                });
            }
            in_group
        }
        None => all,
    };
    let pages = selected.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.max(1);
    if page > pages {
        return Err(format!(
            "{} has {pages} page{}.",
            info.label,
            if pages == 1 { "" } else { "s" }
        ));
    }
    let title = match group {
        Some(name) => format!(
            "{} > {}",
            info.label,
            registry.group_label(name).unwrap_or(name)
        ),
        None => info.label.clone(),
    };
    let mut out = vec![if pages > 1 {
        format!("{title}, page {page} of {pages}:")
    } else {
        format!("{title}:")
    }];
    for entry in selected.iter().skip((page - 1) * PAGE_SIZE).take(PAGE_SIZE) {
        out.push(line_for(
            registry,
            entry,
            &[],
            &read(entry),
            &no_key_levels,
            reach,
        ));
    }
    Ok(out.join("\n"))
}

/// One example `set` payload for a settable entry.
pub fn example_payload(entry: &Entry) -> Option<String> {
    let value: Value = match entry.value_type.as_ref()? {
        ValueType::Enum { values } | ValueType::Keyed { values } => {
            let default = entry.default.as_ref().and_then(Value::as_str);
            let pick = values
                .iter()
                .map(|value| value.value.as_str())
                .find(|value| Some(*value) != default)
                .unwrap_or(values[0].value.as_str());
            json!(pick)
        }
        ValueType::Bool { .. } => json!(!entry
            .default
            .as_ref()
            .and_then(Value::as_bool)
            .unwrap_or(false)),
        ValueType::Int { example, .. } => json!(example),
        ValueType::Number { example, .. } | ValueType::Percent { example, .. } => json!(example),
        ValueType::Text { example, .. } => json!(example),
        ValueType::Shortcut => json!("CommandOrControl+Shift+D"),
        ValueType::List { item, .. } => match item {
            super::registry::ListItem::Command => json!(["cargo test"]),
            super::registry::ListItem::Path => json!(["/opt/tools/bin"]),
            super::registry::ListItem::FileName => json!([".biorouterhints", "AGENTS.md"]),
            super::registry::ListItem::SuccessCheck => {
                json!([{"type": "shell", "command": "cargo test"}])
            }
        },
        ValueType::Limit { .. } => json!({"dollars": 50}),
    };
    let id = if entry.is_keyed() {
        format!("{}[developer__shell]", entry.id)
    } else {
        entry.id.clone()
    };
    Some(json!({"changes": [{"id": id, "value": value}]}).to_string())
}

/// `describe {id}`: everything about one setting. `keys` are a keyed family's valid keys with
/// their current level, as the caller read them. Every tool is offered.
pub fn describe_entry(
    registry: &Registry,
    entry: &Entry,
    effective: &Effective,
    keys: &[(String, Option<String>)],
) -> String {
    describe_entry_in(registry, entry, effective, keys, everywhere())
}

/// [`describe_entry`] in the chat `reach` describes.
pub fn describe_entry_in(
    registry: &Registry,
    entry: &Entry,
    effective: &Effective,
    keys: &[(String, Option<String>)],
    reach: Reach<'_>,
) -> String {
    let place = registry
        .place_of(entry)
        .unwrap_or("no Settings control (configuration only)");
    let mut out = vec![format!("{} ({}) | {place}", entry.label, entry.id)];
    out.push(entry.help.clone());

    if entry.is_settable() || entry.held.is_some() {
        let now = match value_text(entry, effective) {
            // A keyed family holds a level per tool, listed under Keys.
            _ if entry.is_keyed() => "Now: one level per tool, under Keys.".to_string(),
            Some(value) => format!("Now: {value} ({}).", effective.source.as_str()),
            None => format!(
                "Now: {}.",
                unread_text(entry, effective.source).trim_end_matches('.')
            ),
        };
        let default = entry
            .default
            .as_ref()
            .map(|default| {
                if entry.sensitive_value {
                    "not set".to_string()
                } else {
                    format_value(entry, default)
                }
            })
            .map(|text| format!(" Default: {text}."))
            .unwrap_or_default();
        out.push(format!("{now}{default}"));
        match &entry.value_type {
            Some(ValueType::Enum { values }) | Some(ValueType::Keyed { values }) => {
                let listed: Vec<String> = values
                    .iter()
                    .map(|value| match &value.note {
                        Some(note) => format!("{} ({}: {note})", value.value, value.label),
                        None => format!("{} ({})", value.value, value.label),
                    })
                    .collect();
                out.push(format!("Values: {}.", listed.join(", ")));
            }
            Some(_) => {
                if let Some(values) = values_text(entry) {
                    out.push(format!("Values: {values}."));
                }
            }
            None => {}
        }
        if let Some(payload) = example_payload(entry) {
            out.push(format!("Example: set {payload}"));
        }
    } else if let Some(value) = value_text(entry, effective) {
        out.push(format!("Now: {value} ({}).", effective.source.as_str()));
    }

    out.push(format!(
        "Change: {}.",
        approval_text_in(registry, entry, reach)
    ));
    if !entry.reaches.is_empty() {
        let reaches: Vec<&str> = entry.reaches.iter().map(|reach| reach.phrase()).collect();
        out.push(format!("Also reaches: {}.", reaches.join(", ")));
    }
    if !entry.locks.is_empty() {
        out.push("An administrator's policy can lock it.".into());
    }
    if let Some(held) = &entry.held {
        out.push(format!("Held: {held}"));
    }
    if entry.is_keyed() {
        let shown: Vec<String> = keys
            .iter()
            .take(PAGE_SIZE)
            .map(|(key, level)| match level {
                Some(level) => format!("{key}={level}"),
                None => key.clone(),
            })
            .collect();
        if keys.is_empty() {
            out.push("Keys: none in this chat.".into());
        } else {
            out.push(format!(
                "Keys ({} of {}): {}.",
                shown.len(),
                keys.len(),
                shown.join(", ")
            ));
        }
    }
    out.join("\n")
}

/// `get {ids}`: one line per id, unknown ids answered with the nearest. Every tool is offered.
pub fn get(registry: &Registry, ids: &[&str], read: &Reader<'_>) -> String {
    get_in(registry, ids, read, everywhere())
}

/// [`get`] in the chat `reach` describes. A setting with no value (a pointer, an act) reads
/// as its line does.
pub fn get_in(registry: &Registry, ids: &[&str], read: &Reader<'_>, reach: Reach<'_>) -> String {
    ids.iter()
        .map(|id| match registry.entry(id) {
            Some(entry) => match value_text(entry, &read(entry)) {
                Some(value) => format!("{id} = {value} ({})", read(entry).source.as_str()),
                None => match &entry.store {
                    Store::Pointer { .. } | Store::Action => {
                        line_for(registry, entry, &[], &read(entry), &no_key_levels, reach)
                    }
                    _ => format!("{id}: {}", unread_text(entry, read(entry).source)),
                },
            },
            None => unknown_id(registry, id),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// "No setting `x`. Did you mean a, b, c?"
pub fn unknown_id(registry: &Registry, id: &str) -> String {
    let near = nearest_ids(registry, id);
    let shown: String = id.chars().take(80).collect();
    if near.is_empty() {
        format!("No setting `{shown}`. describe {{}} lists the areas.")
    } else {
        format!("No setting `{shown}`. Did you mean {}?", near.join(", "))
    }
}

/// The answer to a search, where every tool is offered and no key is read.
pub fn search_answer(
    registry: &Registry,
    query: &str,
    result: &SearchResult<'_>,
    read: &Reader<'_>,
) -> String {
    search_answer_in(registry, query, result, read, &no_key_levels, everywhere())
}

/// [`search_answer`] in the chat `reach` describes, each keyed family's best key read through
/// `key_level`.
pub fn search_answer_in(
    registry: &Registry,
    query: &str,
    result: &SearchResult<'_>,
    read: &Reader<'_>,
    key_level: &KeyReader<'_>,
    reach: Reach<'_>,
) -> String {
    if result.hits.is_empty() {
        let areas: Vec<&str> = result
            .closest_areas
            .iter()
            .map(|area| area.as_str())
            .collect();
        let shown: String = query.chars().take(80).collect();
        return format!(
            "No setting matches `{shown}`. Closest areas: {}; describe {{area}} lists one.",
            areas.join(", ")
        );
    }
    let mut lines: Vec<String> = result
        .hits
        .iter()
        .map(|hit| {
            let mut text = line_for(
                registry,
                hit.entry,
                &hit.keys,
                &read(hit.entry),
                key_level,
                reach,
            );
            if let Some(value) = hit.value {
                text.push_str(&format!(" | matches {value}"));
            }
            text
        })
        .collect();
    if let Some(more) = more_line(result) {
        lines.push(more);
    }
    lines.join("\n")
}

/// The line after a search that cut at eight: how many more settings matched and how to list
/// them. Without it a bare "terminal" read as the whole area, eight of its thirteen settings
/// (preview 6, E19).
fn more_line(result: &SearchResult<'_>) -> Option<String> {
    let more = result
        .total
        .checked_sub(result.hits.len())
        .filter(|&more| more > 0)?;
    let counted = if more == 1 {
        "1 more setting matches".to_string()
    } else {
        format!("{more} more settings match")
    };
    let areas: Vec<&str> = result.more_in.iter().map(|area| area.as_str()).collect();
    Some(match areas.as_slice() {
        [] => format!("{counted}; a longer query narrows the search."),
        [area] => format!("{counted} in {area}; describe {{\"area\": \"{area}\"}} lists them."),
        [rest @ .., last] => format!(
            "{counted} in {} and {last}; describe {{area}} lists one.",
            rest.join(", ")
        ),
    })
}
