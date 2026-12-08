//! The three records whose owners live in this daemon (agent-settings design, "Hosts" and
//! "Stores and appliers"; agent settings S3, Part B): the usage limits, the dictionary's
//! settings and the dictation history's switches.
//!
//! Each store writes through the one function its route calls once it has read who asks and a
//! valid body (lifted out of the routes in S2), so a chat's change passes exactly the gate the
//! person's own request passes:
//!
//! * the usage limits: [`usage::write_usage_limits`], with the [`WriteStanding`] a settings change
//!   carries ([`WriteStanding::from_settings`]);
//! * the dictionary: [`dictionary::write_dictionary_settings`], and the dictation history:
//!   [`dictation_history::write_dictation_history_settings`], each with the
//!   [`session_reach::settings_caller`] for the change's
//!   standing. The chat's own request is a caller holding only the daemon secret, never one
//!   with a private standing it lacks; a change the person approved on a card carries the
//!   person's proof.
//!
//! Where a door refuses everything the chat asks on its own (the dictionary and the history on
//! a daemon that holds a user-action key), [`RecordStore::door_asks_person`] says so, and the
//! tier rule turns a change its registry rule calls direct into a card (design step 6).

use async_trait::async_trait;
use axum::http::StatusCode;
use biorouter::config::usage::{LimitChange, UsageLimits, UsageLimitsUpdate};
use biorouter::settings::host::RecordStore;
use biorouter::settings::registry::{Entry, Store, ValueType};
use biorouter::settings::standing::Standing;
use biorouter::settings::write_gate::{WriteStanding, USAGE_LIMITS_NEED_USER};
use serde_json::{Map, Value};

// The owners' writers and the caller they are handed are named by their module paths, never
// imported by name, so the census in `privacy_guard_wiring.rs` reads each call as the one in
// its enclosing function.
use crate::routes::dictation_history::{self, DictationHistorySettingsRequest};
use crate::routes::dictionary::{self, DictionaryAgentWrites, DictionarySettingsRequest};
use crate::routes::session_reach::{self, DictionaryWrite, HistoryWrite};
use crate::routes::usage;

/// The registry's name for the usage limits' record.
pub const USAGE: &str = "usage";
/// The registry's name for the dictionary's settings.
pub const DICTIONARY: &str = "dictionary";
/// The registry's name for the dictation history's switches.
pub const DICTATION_HISTORY: &str = "dictation_history";

/// The records this module's stores answer for, by the registry's name. A test holds it to
/// the registry: every record the registry names is registered on the daemon's host.
pub const DAEMON_RECORDS: [&str; 3] = [USAGE, DICTIONARY, DICTATION_HISTORY];

fn field(entry: &Entry) -> Result<&str, String> {
    match &entry.store {
        Store::Record { field, .. } => Ok(field.as_str()),
        _ => Err(format!("{} is not kept in a record.", entry.label)),
    }
}

/// Whether `to` turns on a switch that `from` holds off: the raise a door names.
fn turns_on(from: &Value, to: &Value) -> bool {
    to.as_bool() == Some(true) && from.as_bool() != Some(true)
}

// ── the usage limits ─────────────────────────────────────────────────────────────────

/// The monthly limit (`usage.monthly_limit`) and the default limit per chat
/// (`usage.chat_default_limit`), as the `limit` type shows them: the units that are set, or
/// none.
pub struct UsageRecord;

/// One limit as Settings shows it: `{"dollars": …, "tokens": …}` with the units that are set
/// (a missing, zero or negative value is unlimited, as the reply loop reads it), or `Null`.
fn limit_shown(tokens: Option<i64>, dollars: Option<f64>) -> Value {
    let mut shown = Map::new();
    if let Some(dollars) = dollars.filter(|value| value.is_finite() && *value > 0.0) {
        shown.insert("dollars".into(), Value::from(dollars));
    }
    if let Some(tokens) = tokens.filter(|value| *value > 0) {
        shown.insert("tokens".into(), Value::from(tokens));
    }
    if shown.is_empty() {
        Value::Null
    } else {
        Value::Object(shown)
    }
}

/// The change one limit asks for: the units it names are set, every other unit is cleared,
/// and none clears both. The registry has already checked the value's shape.
fn limit_change(
    entry: &Entry,
    value: &Value,
) -> Result<(LimitChange<i64>, LimitChange<f64>), String> {
    let wrong = || {
        format!(
            "{} takes {}.",
            entry.label,
            biorouter::settings::render::limit_shape_of(entry)
        )
    };
    match value {
        Value::Null => Ok((LimitChange::Clear, LimitChange::Clear)),
        Value::Object(units) => {
            if units
                .keys()
                .any(|unit| unit != "dollars" && unit != "tokens")
            {
                return Err(wrong());
            }
            let tokens = match units.get("tokens") {
                None => LimitChange::Clear,
                Some(amount) => match amount.as_f64() {
                    // A token limit is a count: a fraction is refused, never stored rounded and
                    // then reported as a value that did not move.
                    Some(amount) if amount.is_finite() && amount.fract() != 0.0 => {
                        return Err(format!(
                            "{} counts whole tokens, such as {{\"tokens\": 500000}}.",
                            entry.label
                        ))
                    }
                    Some(amount) if amount.is_finite() && amount >= 1.0 => {
                        LimitChange::Set(amount as i64)
                    }
                    _ => return Err(wrong()),
                },
            };
            let dollars = match units.get("dollars") {
                None => LimitChange::Clear,
                Some(amount) => match amount.as_f64() {
                    Some(amount) if amount.is_finite() && amount > 0.0 => LimitChange::Set(amount),
                    _ => return Err(wrong()),
                },
            };
            Ok((tokens, dollars))
        }
        _ => Err(wrong()),
    }
}

#[async_trait]
impl RecordStore for UsageRecord {
    async fn read(&self, entry: &Entry) -> Result<Value, String> {
        let limits = UsageLimits::load();
        match field(entry)? {
            "monthly" => Ok(limit_shown(
                limits.monthly_token_limit,
                limits.monthly_dollar_limit,
            )),
            "default_session" => Ok(limit_shown(
                limits.default_session_token_limit,
                limits.default_session_dollar_limit,
            )),
            _ => Err("That setting is not read here.".into()),
        }
    }

    async fn write(&self, entry: &Entry, value: &Value, standing: Standing) -> Result<(), String> {
        let (tokens, dollars) = limit_change(entry, value)?;
        let update = match field(entry)? {
            "monthly" => UsageLimitsUpdate {
                monthly_token_limit: tokens,
                monthly_dollar_limit: dollars,
                ..UsageLimitsUpdate::default()
            },
            "default_session" => UsageLimitsUpdate {
                default_session_token_limit: tokens,
                default_session_dollar_limit: dollars,
                ..UsageLimitsUpdate::default()
            },
            _ => return Err("That setting is not written here.".into()),
        };
        match usage::write_usage_limits(&WriteStanding::from_settings(standing), &update) {
            Ok(_) => Ok(()),
            // The route answers a bare 403 here; the sentence is the one the configuration
            // routes give for the same section.
            Err(StatusCode::FORBIDDEN) => Err(USAGE_LIMITS_NEED_USER.to_string()),
            Err(_) => Err("The usage limits could not be saved; nothing changed.".into()),
        }
    }

    /// The limits are a spending control: their door refuses every write without the
    /// person's proof, whichever way it moves.
    async fn door_asks_person(&self, _entry: &Entry, _from: &Value, _to: &Value) -> bool {
        !WriteStanding::from_settings(Standing::Agent).is_user_action()
    }
}

// ── the dictionary ───────────────────────────────────────────────────────────────────

/// **Agent's terms** (`dictionary.agent_terms`) and **Suggest words from my messages**
/// (`dictionary.learn_from_chats`).
pub struct DictionaryRecord;

impl DictionaryRecord {
    /// The option a move raises, as the dictionary's door names it, or `None` when it lowers
    /// or stays. A value off the setting's order counts as a raise.
    fn raising(entry: &Entry, from: &Value, to: &Value) -> Option<String> {
        match field(entry).ok()? {
            "agent_writes" => {
                let order = match entry.value_type.as_ref() {
                    Some(ValueType::Enum { values }) => values
                        .iter()
                        .map(|value| value.value.as_str())
                        .collect::<Vec<_>>(),
                    _ => Vec::new(),
                };
                let rank = |value: &Value| {
                    value
                        .as_str()
                        .and_then(|value| order.iter().position(|v| *v == value))
                };
                match (rank(from), rank(to)) {
                    (Some(from), Some(to)) if to <= from => None,
                    _ => Some(format!(
                        "--agent-writes {}",
                        to.as_str().unwrap_or_default()
                    )),
                }
            }
            "learn_from_chats" => turns_on(from, to).then(|| "--learn-from-chats on".to_string()),
            _ => None,
        }
    }
}

#[async_trait]
impl RecordStore for DictionaryRecord {
    async fn read(&self, entry: &Entry) -> Result<Value, String> {
        let settings =
            dictionary::settings_answer(&session_reach::settings_caller(Standing::Agent))
                .await
                .map_err(|error| refusal_sentence(entry, error.body.message))?;
        match field(entry)? {
            "learn_from_chats" => Ok(Value::Bool(settings.learn_from_chats)),
            "agent_writes" => serde_json::to_value(settings.agent_writes)
                .map_err(|_| "That setting could not be read.".to_string()),
            _ => Err("That setting is not read here.".into()),
        }
    }

    async fn write(&self, entry: &Entry, value: &Value, standing: Standing) -> Result<(), String> {
        let request = match field(entry)? {
            "learn_from_chats" => DictionarySettingsRequest {
                learn_from_chats: Some(
                    value
                        .as_bool()
                        .ok_or_else(|| format!("{} is on or off.", entry.label))?,
                ),
                ..DictionarySettingsRequest::default()
            },
            "agent_writes" => DictionarySettingsRequest {
                agent_writes: Some(
                    serde_json::from_value::<DictionaryAgentWrites>(value.clone())
                        .map_err(|_| format!("{} can't be {value}.", entry.label))?,
                ),
                ..DictionarySettingsRequest::default()
            },
            _ => return Err("That setting is not written here.".into()),
        };
        dictionary::write_dictionary_settings(&session_reach::settings_caller(standing), request)
            .await
            .map(|_| ())
            .map_err(|error| refusal_sentence(entry, error.body.message))
    }

    async fn door_asks_person(&self, entry: &Entry, from: &Value, to: &Value) -> bool {
        let raising = Self::raising(entry, from, to);
        session_reach::settings_caller(Standing::Agent)
            .authorizes_dictionary_write(&DictionaryWrite::Settings { raising }, None)
            .is_err()
    }
}

// ── the dictation history ────────────────────────────────────────────────────────────

/// **Dictation history** (`dictation.history`) and **Save new dictations as public**
/// (`dictation.public_by_default`).
pub struct DictationHistoryRecord;

impl DictationHistoryRecord {
    /// The option a move raises, as the history's door names it, or `None`.
    fn raising(entry: &Entry, from: &Value, to: &Value) -> Option<String> {
        if !turns_on(from, to) {
            return None;
        }
        match field(entry).ok()? {
            "keep_history" => Some("--keep on".to_string()),
            "public_by_default" => Some("--public-by-default on".to_string()),
            _ => None,
        }
    }
}

#[async_trait]
impl RecordStore for DictationHistoryRecord {
    async fn read(&self, entry: &Entry) -> Result<Value, String> {
        let settings =
            dictation_history::settings_answer(&session_reach::settings_caller(Standing::Agent))
                .await
                .map_err(|refusal| refusal_sentence(entry, refusal.message))?;
        match field(entry)? {
            "keep_history" => Ok(Value::Bool(settings.keep_history)),
            "public_by_default" => Ok(Value::Bool(settings.public_by_default)),
            _ => Err("That setting is not read here.".into()),
        }
    }

    async fn write(&self, entry: &Entry, value: &Value, standing: Standing) -> Result<(), String> {
        let on = value
            .as_bool()
            .ok_or_else(|| format!("{} is on or off.", entry.label))?;
        let request = match field(entry)? {
            "keep_history" => DictationHistorySettingsRequest {
                keep_history: Some(on),
                ..DictationHistorySettingsRequest::default()
            },
            "public_by_default" => DictationHistorySettingsRequest {
                public_by_default: Some(on),
                ..DictationHistorySettingsRequest::default()
            },
            _ => return Err("That setting is not written here.".into()),
        };
        dictation_history::write_dictation_history_settings(
            &session_reach::settings_caller(standing),
            request,
        )
        .await
        .map(|_| ())
        .map_err(|refusal| refusal_sentence(entry, refusal.message))
    }

    async fn door_asks_person(&self, entry: &Entry, from: &Value, to: &Value) -> bool {
        let raising = Self::raising(entry, from, to);
        session_reach::settings_caller(Standing::Agent)
            .authorizes_dictation_history_write(&HistoryWrite::Settings { raising }, None)
            .is_err()
    }
}

/// The door's own sentence, or one that names the setting when the door gave none.
fn refusal_sentence(entry: &Entry, message: String) -> String {
    if message.trim().is_empty() {
        format!("{} could not be changed; nothing changed.", entry.label)
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::settings::registry::registry;
    use serde_json::json;

    fn entry(id: &str) -> &'static Entry {
        registry().entry(id).unwrap()
    }

    /// Every record the registry names is one this daemon or the core answers for, so no
    /// record entry is left to the tier rule's "changed in Settings".
    #[test]
    fn every_registry_record_has_a_store() {
        let core = [
            biorouter::settings::records::PRIVACY_MASTER_SWITCH,
            biorouter::settings::records::PRIVACY_MIXING,
        ];
        for entry in &registry().settings {
            if let Store::Record { record, .. } = &entry.store {
                assert!(
                    DAEMON_RECORDS.contains(&record.as_str()) || core.contains(&record.as_str()),
                    "{} names the record {record}, which no store answers for",
                    entry.id
                );
            }
        }
    }

    /// A limit is shown with the units that are set, and written as the units it names.
    #[test]
    fn a_limit_reads_and_writes_by_its_units() {
        assert_eq!(limit_shown(None, None), Value::Null);
        assert_eq!(limit_shown(Some(0), Some(-1.0)), Value::Null);
        assert_eq!(limit_shown(None, Some(5.0)), json!({ "dollars": 5.0 }));
        assert_eq!(
            limit_shown(Some(1000), Some(5.0)),
            json!({ "dollars": 5.0, "tokens": 1000 })
        );
        let monthly = entry("usage.monthly_limit");
        assert_eq!(
            limit_change(monthly, &json!({ "dollars": 5 })).unwrap(),
            (LimitChange::Clear, LimitChange::Set(5.0))
        );
        assert_eq!(
            limit_change(monthly, &json!({ "tokens": 1000 })).unwrap(),
            (LimitChange::Set(1000), LimitChange::Clear)
        );
        assert_eq!(
            limit_change(monthly, &Value::Null).unwrap(),
            (LimitChange::Clear, LimitChange::Clear)
        );
        assert!(limit_change(monthly, &json!({ "euros": 5 })).is_err());
        // A fraction of a token is refused with the unit, never stored rounded (S3R-4).
        let fraction = limit_change(monthly, &json!({ "tokens": 1500.5 })).unwrap_err();
        assert!(fraction.contains("whole tokens"), "{fraction}");
        assert!(matches!(
            limit_change(monthly, &json!({ "tokens": 1500.0 })).unwrap(),
            (LimitChange::Set(1500), LimitChange::Clear)
        ));
        assert!(limit_change(monthly, &json!({ "dollars": 0 })).is_err());
        assert!(limit_change(monthly, &json!("lots")).is_err());
    }

    /// The raise each door names, for the moves the tier rule asks it about.
    #[test]
    fn the_raise_is_named_as_each_door_names_it() {
        let agent_terms = entry("dictionary.agent_terms");
        assert_eq!(
            DictionaryRecord::raising(agent_terms, &json!("suggest"), &json!("add")),
            Some("--agent-writes add".to_string())
        );
        assert_eq!(
            DictionaryRecord::raising(agent_terms, &json!("add"), &json!("suggest")),
            None
        );
        let learn = entry("dictionary.learn_from_chats");
        assert_eq!(
            DictionaryRecord::raising(learn, &json!(false), &json!(true)),
            Some("--learn-from-chats on".to_string())
        );
        assert_eq!(
            DictionaryRecord::raising(learn, &json!(true), &json!(false)),
            None
        );
        let history = entry("dictation.history");
        assert_eq!(
            DictationHistoryRecord::raising(history, &json!(false), &json!(true)),
            Some("--keep on".to_string())
        );
        let public = entry("dictation.public_by_default");
        assert_eq!(
            DictationHistoryRecord::raising(public, &json!(false), &json!(true)),
            Some("--public-by-default on".to_string())
        );
        assert_eq!(
            DictationHistoryRecord::raising(public, &json!(true), &json!(false)),
            None
        );
    }
}
