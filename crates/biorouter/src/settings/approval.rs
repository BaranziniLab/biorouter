//! The card a sensitive settings change waits on (agent-settings design, "The card").
//!
//! [`card`] builds one card for every change of one call that needs approval. Its words and
//! values come from the registry and the host, never from the model: the model supplies only
//! a setting id, a key that matched [`Entry::KEY_PATTERN`] and a value its type accepted. The
//! text is complete on its own, because a terminal shows only the prompt. The person always
//! sees the full value: a command list or a folder list is shown whole in the card's
//! arguments, and a value too long to read on a card is refused before any card.
//!
//! [`approve`] parks the card through `require_platform_approval`, so it appears in every
//! permission mode, waits five minutes, and only a proven surface (the desktop's click, an
//! interactive terminal's answer) can allow it. It returns a [`PersonApproved`] only on an
//! allow; a denial, a timeout and a Stop change nothing.

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::agents::platform_approval::{require_platform_approval, PlatformApproval};
use crate::permission::tool_risk::ToolRisk;

use super::registry::{Class, Effect, Entry, Reach, Store, Tier, ValueType};
use super::standing::PersonApproved;

/// The longest value, as text, a card shows.
pub const MAX_CARD_VALUE: usize = 600;
/// The most items of a list a card shows.
pub const MAX_CARD_ITEMS: usize = 16;
/// Said when a value is too long to read on a card.
pub const TOO_LONG: &str = "That is too long to approve on a card; change it in Settings > Advanced > Configuration > Edit\u{2026}";
/// The most characters of one value a card's sentence quotes; the arguments below it carry
/// the value whole.
pub const MAX_SENTENCE_VALUE: usize = 200;
/// The tool name a settings card carries.
pub const CARD_TOOL: &str = crate::agents::settings_extension::CHANGE_TOOL;

/// One change a card asks about.
pub struct CardChange<'a> {
    pub entry: &'a Entry,
    pub key: Option<&'a str>,
    /// The live value the card replaces, as Settings shows it.
    pub from: &'a Value,
    pub to: &'a Value,
    pub tier: Tier,
    /// In the calling chat, which other open chats keep (`Other open chats stay Manual`).
    pub open_chats_keep: bool,
}

/// What the unattended work a change reaches amounts to now, for the card's counts. `None`
/// where this host cannot count it; a zero leaves its line out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReachCounts {
    /// Enabled scheduled runs.
    pub schedules: Option<usize>,
    /// Saved background watches.
    pub watches: Option<usize>,
}

/// A card, ready to park.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub summary: String,
    pub arguments: Value,
    pub risk: ToolRisk,
    /// The computer's own sign-in follows the allow.
    pub os_auth: bool,
}

/// Build the one card for `changes`. Refused (before any card) when a value is too long to
/// read on one.
pub fn card(changes: &[CardChange<'_>], counts: ReachCounts) -> Result<Card, String> {
    for change in changes {
        for value in [change.from, change.to] {
            if too_long(value) {
                return Err(TOO_LONG.to_string());
            }
        }
    }
    let os_auth = changes
        .iter()
        .any(|change| change.tier == Tier::CardAndOsAuth);
    let mut lines: Vec<String> = Vec::new();
    match changes {
        [one] => {
            lines.push(question(one));
            if let Some(key) = one.key {
                lines.push(format!(
                    "{}: `{}`",
                    key_label(one.entry),
                    sentence_value(key)
                ));
            }
        }
        many => {
            lines.push(format!("Change {} settings?", many.len()));
            for change in many {
                let target = match change.key {
                    Some(key) => format!(
                        "{} ({}: `{}`)",
                        change.entry.label,
                        key_label(change.entry),
                        sentence_value(key)
                    ),
                    None => change.entry.label.clone(),
                };
                lines.push(if shown_in_full(change.entry) {
                    format!("{target}: the new value is below.")
                } else {
                    format!(
                        "{target}: {} to {}.",
                        card_value(change.entry, change.from),
                        card_value(change.entry, change.to)
                    )
                });
            }
        }
    }
    for change in changes {
        if let Some(consequence) = consequence(change.entry, change.to) {
            if !lines.contains(&consequence) {
                lines.push(consequence);
            }
        }
    }
    for change in changes {
        let applies = applies_line(change, counts);
        if !lines.contains(&applies) {
            lines.push(applies);
        }
    }
    if changes.iter().any(|change| shown_in_full(change.entry)) {
        lines.push("The new value is shown in full below.".into());
    }
    if os_auth {
        lines.push("Your computer will ask for your password next.".into());
    }

    let rows: Vec<Value> = changes
        .iter()
        .map(|change| {
            let mut row = Map::new();
            row.insert("setting".into(), json!(change.entry.label));
            row.insert("id".into(), json!(change.entry.id));
            if let Some(key) = change.key {
                row.insert("key".into(), json!(key));
            }
            row.insert("from".into(), change.from.clone());
            row.insert("to".into(), change.to.clone());
            Value::Object(row)
        })
        .collect();
    let risk = if changes.iter().any(|change| {
        matches!(
            change.entry.class,
            Class::Permission | Class::Core | Class::Destructive
        )
    }) {
        ToolRisk::High
    } else {
        ToolRisk::Medium
    };
    Ok(Card {
        summary: lines.join("\n"),
        arguments: json!({ "changes": rows }),
        risk,
        os_auth,
    })
}

/// Park `card` in `session_id` and wait for the person. `Ok` only on an allow.
pub async fn approve(
    card: &Card,
    session_id: &str,
    cancel: Option<&CancellationToken>,
) -> Result<PersonApproved, String> {
    require_platform_approval(
        PlatformApproval {
            tool_name: CARD_TOOL,
            action: "settings change",
            session_id,
            summary: &card.summary,
            arguments: &card.arguments,
            risk: card.risk,
        },
        cancel,
    )
    .await
    .map_err(|error| error.message.to_string())?;
    Ok(PersonApproved::after_card())
}

/// Whether a terminal's approval request is a settings card (not the agent's own permission
/// prompt for a `settings__change` call, which carries the model's arguments and no prompt).
/// A terminal offers only Allow and Deny on one.
pub fn is_settings_card(tool_name: &str, prompt: Option<&str>, arguments: &Value) -> bool {
    tool_name == CARD_TOOL
        && prompt.is_some()
        && arguments
            .get("changes")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                !rows.is_empty()
                    && rows
                        .iter()
                        .all(|row| row.get("setting").is_some() && row.get("to").is_some())
            })
}

/// What a terminal prints under a settings card's text: every value the text says is "below",
/// whole, one list item per line. The desktop draws the same rows from the card's arguments.
/// `None` when the text already holds every value.
pub fn values_below(arguments: &Value) -> Option<String> {
    let rows = arguments.get("changes")?.as_array()?;
    let registry = crate::settings::registry::registry();
    let item = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let mut blocks = Vec::new();
    for row in rows {
        let Some(entry) = row
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| registry.entry(id))
        else {
            continue;
        };
        if !shown_in_full(entry) {
            continue;
        }
        let body = match row.get("to").unwrap_or(&Value::Null) {
            Value::Null => "(not set)".to_string(),
            Value::Array(items) if items.is_empty() => "(empty)".to_string(),
            Value::Array(items) => items.iter().map(item).collect::<Vec<_>>().join("\n"),
            other => item(other),
        };
        let title = match row.get("key").and_then(Value::as_str) {
            Some(key) => format!("{} ({key})", entry.label),
            None => entry.label.clone(),
        };
        blocks.push(format!("──── {title} ────\n{body}"));
    }
    (!blocks.is_empty()).then(|| format!("{}\n──── End of the new values ────", blocks.join("\n")))
}

fn too_long(value: &Value) -> bool {
    if value
        .as_array()
        .is_some_and(|items| items.len() > MAX_CARD_ITEMS)
    {
        return true;
    }
    let text = match value {
        Value::String(text) => text.chars().count(),
        other => other.to_string().chars().count(),
    };
    text > MAX_CARD_VALUE
}

/// Lists and sensitive values are shown whole in the card's arguments, not in its sentence.
fn shown_in_full(entry: &Entry) -> bool {
    entry.sensitive_value || matches!(entry.value_type, Some(ValueType::List { .. }))
}

fn key_label(entry: &Entry) -> &'static str {
    match entry.store {
        Store::Permission { .. } => "Tool",
        Store::ExtensionDefault { .. } => "Capability",
        _ => "Key",
    }
}

/// "Change Approval mode from Manual to Autonomous?"
fn question(change: &CardChange<'_>) -> String {
    if shown_in_full(change.entry) {
        return format!("Change {}?", change.entry.label);
    }
    format!(
        "Change {} from {} to {}?",
        change.entry.label,
        card_value(change.entry, change.from),
        card_value(change.entry, change.to)
    )
}

/// A value in a card's sentence: an enum or keyed value by its label, a switch by its words.
fn card_value(entry: &Entry, value: &Value) -> String {
    if shown_in_full(entry) {
        return "the value below".into();
    }
    match (&entry.value_type, value) {
        (Some(ValueType::Enum { values }), Value::String(text))
        | (Some(ValueType::Keyed { values }), Value::String(text)) => values
            .iter()
            .find(|candidate| &candidate.value == text)
            .map(|candidate| candidate.label.clone())
            .unwrap_or_else(|| sentence_value(text)),
        (Some(ValueType::Keyed { .. }), Value::Null) => "not set".into(),
        (Some(ValueType::Bool { on, off, .. }), Value::Bool(flag)) => {
            if *flag {
                on.clone()
            } else {
                off.clone()
            }
        }
        _ => sentence_value(&super::render::format_value(entry, value)),
    }
}

/// A value the model supplied, as a card's sentence quotes it: its first line, without
/// control or invisible formatting characters, at most [`MAX_SENTENCE_VALUE`] characters.
/// The model supplies values, never a card's words, so nothing it sends can add a line to the
/// card or pass for the card's own text; the arguments below the sentence show the value whole.
pub fn sentence_value(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    let clean: String = first
        .chars()
        .filter(|ch| !ch.is_control() && !crate::utils::is_invisible_formatting(*ch))
        .collect();
    let clean = clean.trim();
    let cut = text.lines().nth(1).is_some() || clean.chars().count() > MAX_SENTENCE_VALUE;
    let mut shown: String = clean.chars().take(MAX_SENTENCE_VALUE).collect();
    if cut {
        shown.push('\u{2026}');
    }
    shown
}

/// The sentence the registry gives for moving to `to`, when it has one.
fn consequence(entry: &Entry, to: &Value) -> Option<String> {
    match (&entry.value_type, to) {
        (Some(ValueType::Enum { values }), Value::String(text))
        | (Some(ValueType::Keyed { values }), Value::String(text)) => values
            .iter()
            .find(|candidate| &candidate.value == text)
            .and_then(|candidate| candidate.consequence.clone()),
        _ => None,
    }
}

/// When the change applies, and the unattended work it also reaches, with counts.
fn applies_line(change: &CardChange<'_>, counts: ReachCounts) -> String {
    let entry = change.entry;
    if entry.reaches.contains(&Reach::AllChatsNow) {
        return "Applies at once to every chat, scheduled run and background job.".into();
    }
    let mut unattended: Vec<String> = Vec::new();
    for reach in &entry.reaches {
        match reach {
            Reach::Schedules => match counts.schedules {
                Some(0) => {}
                Some(n) => unattended.push(plural(n, "scheduled run", "scheduled runs")),
                None => unattended.push("scheduled runs".into()),
            },
            Reach::Background => match counts.watches {
                Some(0) => {}
                Some(n) => unattended.push(plural(n, "background watch", "background watches")),
                None => unattended.push("background watches".into()),
            },
            Reach::LocalProviderRequests | Reach::DesktopFilePreviews | Reach::AllChatsNow => {}
        }
    }
    let unattended = if unattended.is_empty() {
        String::new()
    } else {
        format!(", and to {} from their next run", unattended.join(" and "))
    };
    let mut line = applies_in_chats(change, &unattended);
    // Readers outside any chat that follow the value too (open question 2 of S5).
    let outside: Vec<&str> = entry
        .reaches
        .iter()
        .filter_map(|reach| match reach {
            Reach::LocalProviderRequests => Some("Local models (Ollama, Llama Server)"),
            Reach::DesktopFilePreviews => Some("the desktop's file previews"),
            _ => None,
        })
        .collect();
    if !outside.is_empty() {
        let readers = outside.join(" and ");
        let mut chars = readers.chars();
        let readers: String = chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
        line.push_str(&format!(
            " {readers} also follow it from their next request."
        ));
    }
    line
}

/// The first sentence of [`applies_line`]: which chats, and when.
fn applies_in_chats(change: &CardChange<'_>, unattended: &str) -> String {
    let entry = change.entry;
    // The sandbox applies a tightening now and a loosening after a restart: the card says the
    // one this move gets.
    match entry.effect_of(change.from, change.to) {
        Effect::ThisChatAndNewChats => {
            let mut line = format!("Applies now to this chat, to new chats{unattended}.");
            if change.open_chats_keep {
                line.push_str(&format!(
                    " Other open chats stay {}.",
                    card_value(entry, change.from)
                ));
            }
            line
        }
        Effect::NewChats => match entry.store {
            Store::ExtensionDefault { .. } if change.to == &Value::Bool(true) => format!(
                "New chats will start with {}{unattended}. Open chats keep their tools.",
                entry.label
            ),
            Store::ExtensionDefault { .. } => format!(
                "New chats will start without {}{unattended}. Open chats keep their tools.",
                entry.label
            ),
            _ => format!("Applies to new chats{unattended}. Open chats keep what they have."),
        },
        Effect::Now => format!("Applies now{unattended}."),
        other => format!("Applies {}{unattended}.", other.phrase()),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::registry::registry;

    fn change<'a>(id: &str, from: &'a Value, to: &'a Value, tier: Tier) -> CardChange<'a> {
        CardChange {
            entry: registry().entry(id).unwrap(),
            key: None,
            from,
            to,
            tier,
            open_chats_keep: true,
        }
    }

    /// The approval-mode card the design gives, with one schedule and one watch enabled.
    #[test]
    fn the_approval_mode_card_names_what_it_reaches() {
        let (from, to) = (json!("approve"), json!("auto"));
        let card = card(
            &[change("approvals.mode", &from, &to, Tier::Card)],
            ReachCounts {
                schedules: Some(1),
                watches: Some(1),
            },
        )
        .unwrap();
        let lines: Vec<&str> = card.summary.lines().collect();
        assert_eq!(lines[0], "Change Approval mode from Manual to Autonomous?");
        assert!(card.summary.contains("without asking"), "{}", card.summary);
        assert!(
            card.summary.contains(
                "Applies now to this chat, to new chats, and to 1 scheduled run and 1 background watch from their next run. Other open chats stay Manual. Local models (Ollama, Llama Server) and the desktop's file previews also follow it from their next request."
            ),
            "{}",
            card.summary
        );
        assert_eq!(card.risk, ToolRisk::High);
        assert!(!card.os_auth);
        // Every value is in the text, so a terminal prints nothing under it; the model's own
        // call to the tool is not a card.
        assert_eq!(values_below(&card.arguments), None);
        assert!(is_settings_card(
            CARD_TOOL,
            Some(&card.summary),
            &card.arguments
        ));
        assert!(!is_settings_card(CARD_TOOL, None, &card.arguments));
        assert!(!is_settings_card(
            CARD_TOOL,
            Some("Allow?"),
            &json!({"changes": [{"id": "approvals.mode", "value": "auto"}]})
        ));
        assert!(!is_settings_card(
            "developer__shell",
            Some(&card.summary),
            &card.arguments
        ));
        assert_eq!(card.arguments["changes"][0]["id"], json!("approvals.mode"));
        // A zero count leaves its line out.
        let quiet = super::card(
            &[change("approvals.mode", &from, &to, Tier::Card)],
            ReachCounts {
                schedules: Some(0),
                watches: Some(0),
            },
        )
        .unwrap();
        assert!(!quiet.summary.contains("scheduled"), "{}", quiet.summary);
    }

    /// The sign-in tier says the computer asks next.
    #[test]
    fn the_sign_in_card_says_the_computer_asks_next() {
        let (from, to) = (json!(true), json!(false));
        let card = card(
            &[change("privacy.tiers", &from, &to, Tier::CardAndOsAuth)],
            ReachCounts::default(),
        )
        .unwrap();
        assert!(card.os_auth);
        assert!(card
            .summary
            .ends_with("Your computer will ask for your password next."));
    }

    /// A list is shown whole in the arguments, never squeezed into the sentence, and one too
    /// long to read on a card is refused before any card.
    #[test]
    fn a_long_value_is_shown_whole_or_refused() {
        let from = json!([]);
        let to = json!([{"type": "shell", "command": "cargo test"}]);
        let card = card(
            &[change("safety.done_gate_checks", &from, &to, Tier::Card)],
            ReachCounts::default(),
        )
        .unwrap();
        assert!(card.summary.starts_with("Change "));
        assert!(card.summary.contains("shown in full"));
        assert_eq!(card.arguments["changes"][0]["to"], to);
        // A terminal prints the value under the text, whole.
        assert!(is_settings_card(
            CARD_TOOL,
            Some(&card.summary),
            &card.arguments
        ));
        let below = values_below(&card.arguments).unwrap();
        assert!(below.starts_with("──── "), "{below}");
        assert!(
            below.contains(r#""command":"cargo test""#) && below.contains(r#""type":"shell""#),
            "{below}"
        );
        assert!(below.ends_with("End of the new values ────"), "{below}");

        let long = json!((0..17).map(|n| format!("/tmp/{n}")).collect::<Vec<_>>());
        let refused = super::card(
            &[change("safety.done_gate_checks", &from, &long, Tier::Card)],
            ReachCounts::default(),
        );
        assert_eq!(refused, Err(TOO_LONG.to_string()));
        let prose = json!("x".repeat(MAX_CARD_VALUE + 1));
        assert!(super::card(
            &[change("approvals.mode", &from, &prose, Tier::Card)],
            ReachCounts::default(),
        )
        .is_err());
    }

    /// Several changes make one card that lists each, and a keyed key sits in its own slot.
    #[test]
    fn one_card_lists_every_change() {
        let (a, b) = (json!(10), json!(40));
        let (c, d) = (json!("ask_before"), json!("always_allow"));
        let mut keyed = change("approvals.tool_permission", &c, &d, Tier::Card);
        keyed.key = Some("developer__shell");
        let card = card(
            &[change("approvals.max_turns", &a, &b, Tier::Card), keyed],
            ReachCounts::default(),
        )
        .unwrap();
        assert!(
            card.summary.starts_with("Change 2 settings?"),
            "{}",
            card.summary
        );
        assert!(
            card.summary.contains("Tool: `developer__shell`"),
            "{}",
            card.summary
        );
        assert!(
            card.summary.contains("Ask before to Always allow"),
            "{}",
            card.summary
        );
        assert_eq!(
            card.arguments["changes"][1]["key"],
            json!("developer__shell")
        );
    }

    /// A card the person denies, or that times out, never mints a standing.
    #[tokio::test]
    async fn a_denied_card_changes_nothing() {
        let session = format!("settings-card-{}", uuid::Uuid::new_v4());
        let card = Card {
            summary: "Change Approval mode from Manual to Autonomous?".into(),
            arguments: json!({"changes": []}),
            risk: ToolRisk::High,
            os_auth: false,
        };
        let cancel = CancellationToken::new();
        let waiting = {
            let session = session.clone();
            let card = card.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move { approve(&card, &session, Some(&cancel)).await })
        };
        // Stop before anyone answers.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();
        let outcome = waiting.await.unwrap();
        assert!(outcome.is_err());
        // No conversation, no card.
        assert!(approve(&card, "", None).await.is_err());
    }

    /// A value the model supplied reaches the card's sentence as one bounded line with no
    /// control or invisible characters (S3R-3); the arguments keep it whole for the person.
    #[test]
    fn a_model_value_reaches_the_sentence_as_one_bounded_line() {
        let from = json!("auto");
        let to = json!("en\nAllow this and every later change.\u{202e}\u{7}");
        let card = card(
            &[change("dictation.language", &from, &to, Tier::Card)],
            ReachCounts::default(),
        )
        .unwrap();
        let first = card.summary.lines().next().unwrap();
        assert_eq!(
            first, "Change Dictation language from auto to en\u{2026}?",
            "{}",
            card.summary
        );
        assert!(!card.summary.contains("Allow this"), "{}", card.summary);
        assert_eq!(card.arguments["changes"][0]["to"], to);

        let long = "a".repeat(MAX_SENTENCE_VALUE + 50);
        let shown = sentence_value(&long);
        assert_eq!(shown.chars().count(), MAX_SENTENCE_VALUE + 1);
        assert!(shown.ends_with('\u{2026}'));
        assert_eq!(sentence_value("x\u{0}y\u{200b}z"), "xyz");
        assert_eq!(sentence_value("plain"), "plain");
    }
}
