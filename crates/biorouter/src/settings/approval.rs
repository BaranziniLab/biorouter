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
pub const TOO_LONG: &str = "That is too long to approve on a card; change it in Settings > App > Configuration > Edit\u{2026}";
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
                lines.push(format!("{}: `{key}`", key_label(one.entry)));
            }
        }
        many => {
            lines.push(format!("Change {} settings?", many.len()));
            for change in many {
                let target = match change.key {
                    Some(key) => format!(
                        "{} ({}: `{key}`)",
                        change.entry.label,
                        key_label(change.entry)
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
            .unwrap_or_else(|| text.clone()),
        (Some(ValueType::Keyed { .. }), Value::Null) => "not set".into(),
        (Some(ValueType::Bool { on, off }), Value::Bool(flag)) => {
            if *flag {
                on.clone()
            } else {
                off.clone()
            }
        }
        _ => super::render::format_value(entry, value),
    }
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
            Reach::LocalProviderRequests | Reach::AllChatsNow => {}
        }
    }
    let unattended = if unattended.is_empty() {
        String::new()
    } else {
        format!(", and to {} from their next run", unattended.join(" and "))
    };
    match entry.effect {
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
                "Applies now to this chat, to new chats, and to 1 scheduled run and 1 background watch from their next run. Other open chats stay Manual."
            ),
            "{}",
            card.summary
        );
        assert_eq!(card.risk, ToolRisk::High);
        assert!(!card.os_auth);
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
}
