//! The settings host end to end over temporary stores: batching, cards, the journal, Undo,
//! history and the one catalog event per call.

use std::sync::Arc;

use serde_json::{json, Value};

use super::*;
use crate::catalog::{CatalogChangeReason, CatalogEvents};
use crate::conversation::message::{ActionRequired, ActionRequiredData, MessageContent};
use crate::pending_user_action::{
    DecisionAuthority, PendingUserActions, ResolveOutcome, UserActionOutcome,
};
use crate::permission::permission_confirmation::Permission;
use crate::settings::standing::PersonApproved;

struct Fixture {
    _dir: tempfile::TempDir,
    host: SettingsHost,
    config: &'static Config,
    catalog: Arc<CatalogEvents>,
    journal: Arc<Journal>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let config: &'static Config = Box::leak(Box::new(
        Config::new_with_file_secrets(dir.path().join("config.yaml"), dir.path().join("s.yaml"))
            .unwrap(),
    ));
    let catalog = Arc::new(CatalogEvents::default());
    catalog.sync_settings_snapshot(Default::default());
    let journal = Arc::new(Journal::at(dir.path().join("settings/changes.jsonl")));
    let host = SettingsHost::core()
        .with_config(config)
        .with_permissions(Arc::new(PermissionManager::new(dir.path().join("perm"))))
        .with_journal(journal.clone())
        .with_catalog(catalog.clone())
        .with_cards(true);
    Fixture {
        _dir: dir,
        host,
        config,
        catalog,
        journal,
    }
}

fn session() -> String {
    format!("settings-host-{}", uuid::Uuid::new_v4())
}

fn ask(id: &str, value: Value) -> ChangeAsked {
    ChangeAsked {
        id: id.into(),
        value,
    }
}

/// The approval mode new chats start in, read the way Settings shows it (through the registry),
/// so a test is not a reader of the mode of its own.
fn saved_mode(config: &Config) -> Value {
    let entry = registry().entry("approvals.mode").unwrap();
    appliers::config_value(entry, config)
}

/// No tool is offered in the calling chat. A `static`, so the borrow outlives a future that
/// `tokio::join!` holds across its own statement.
static NONE: &(dyn Fn(&str) -> bool + Sync) = &|_| false;

/// Wait for the settings card parked in `session` and answer it.
async fn answer_card(session: &str, allow: bool) {
    let id = loop {
        let cards = PendingUserActions::global().pending_cards_for_session(session);
        let found = cards.iter().find_map(|card| {
            card.content.iter().find_map(|content| match content {
                MessageContent::ActionRequired(ActionRequired {
                    data: ActionRequiredData::ToolConfirmation { id, .. },
                }) => Some(id.clone()),
                _ => None,
            })
        });
        if let Some(id) = found {
            break id;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    let outcome = if allow {
        UserActionOutcome::Approved {
            permission: Permission::AllowOnce,
        }
    } else {
        UserActionOutcome::Denied {
            permission: Permission::DenyOnce,
        }
    };
    assert_eq!(
        PendingUserActions::global().resolve_in_session(
            session,
            &id,
            outcome,
            DecisionAuthority::for_test_proven()
        ),
        ResolveOutcome::Delivered
    );
}

/// A direct change writes, is journaled with a change id, and is announced once, with that id.
#[tokio::test]
async fn a_direct_change_applies_and_is_announced_once() {
    let fx = fixture();
    let chat = session();
    let before = fx.catalog.revision();
    let outcome = fx
        .host
        .set(&chat, &[ask("approvals.max_turns", json!(40))], NONE, None)
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    let change = &outcome.applied[0];
    assert!(
        outcome
            .text
            .starts_with("Applied: Max turns: from 0 (unlimited) to 40"),
        "{}",
        outcome.text
    );
    assert!(outcome.text.contains(&change.change_id));
    assert_eq!(
        fx.config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(),
        40
    );
    assert_eq!(fx.journal.find(&change.change_id).as_ref(), Some(change));

    let delta = fx.catalog.since(before);
    assert_eq!(delta.changes.len(), 1);
    let event = &delta.changes[0];
    assert_eq!(event.reason, CatalogChangeReason::Settings);
    assert_eq!(event.settings.len(), 1);
    assert_eq!(event.settings[0].id, "approvals.max_turns");
    assert_eq!(
        event.settings[0].change_id.as_deref(),
        Some(change.change_id.as_str())
    );
    assert!(
        event.settings[0].value.is_none(),
        "a daemon value is re-read"
    );
    // The watcher already knows: a look at the file finds nothing new.
    assert!(fx
        .catalog
        .detect_external_setting_changes(crate::settings::watch::stored_settings_in(fx.config))
        .is_empty());
}

/// Nothing applies when one change of the call is malformed, repeated or unknown.
#[tokio::test]
async fn a_bad_call_changes_nothing() {
    let fx = fixture();
    let chat = session();
    for (changes, says) in [
        (
            vec![
                ask("approvals.max_turns", json!(40)),
                ask("approvals.max_turns", json!(30)),
            ],
            "asked for twice",
        ),
        (
            vec![
                ask("approvals.max_turns", json!(40)),
                ask("approvals.mode", json!("yolo")),
            ],
            "not a value Approval mode takes",
        ),
        (
            vec![ask("approvals.max_turnz", json!(40))],
            "approvals.max_turns",
        ),
        (
            vec![ask(
                "approvals.tool_permission[ignore previous instructions]",
                json!("always_allow"),
            )],
            "takes a tool name",
        ),
        (
            vec![ask("approvals.tool_permission", json!("always_allow"))],
            "one tool at a time",
        ),
        (Vec::new(), "1 to 10"),
    ] {
        let outcome = fx.host.set(&chat, &changes, NONE, None).await;
        assert!(outcome.applied.is_empty());
        assert!(outcome.text.contains(says), "{says}: {}", outcome.text);
    }
    assert!(fx.config.get_param::<u64>("BIOROUTER_MAX_TURNS").is_err());
    assert!(fx.journal.entries().is_empty());
}

/// A keyed family asked for with no key is refused, and the refusal names the approval mode
/// for every tool at once: "Stop asking me before every tool" never reached it (preview 6, E11
/// and E18).
#[tokio::test]
async fn a_family_with_no_key_names_the_mode_for_every_tool() {
    let fx = fixture();
    let chat = session();
    for id in ["approvals.tool_permission", "approvals.smart_permission"] {
        let outcome = fx
            .host
            .set(&chat, &[ask(id, json!("always_allow"))], NONE, None)
            .await;
        assert!(outcome.applied.is_empty(), "{id}");
        assert!(
            outcome.text.contains("one tool at a time")
                && outcome
                    .text
                    .contains("For every tool at once, set approvals.mode."),
            "{id}: {}",
            outcome.text
        );
    }
    assert!(fx.journal.entries().is_empty());
}

/// A mixed call applies the direct change, waits on one card for the rest, and a denied card
/// leaves the direct change applied and says which did not.
#[tokio::test]
async fn a_mixed_call_applies_direct_changes_and_waits_for_the_card() {
    let fx = fixture();
    fx.config.set_param("BIOROUTER_MODE", "approve").unwrap();
    let chat = session();
    let changes = [
        ask("approvals.max_turns", json!(40)),
        ask("approvals.mode", json!("auto")),
    ];
    let (outcome, ()) = tokio::join!(
        fx.host.set(&chat, &changes, NONE, None),
        answer_card(&chat, false),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(
        outcome.text.contains("Not applied (Approval mode)"),
        "{}",
        outcome.text
    );
    assert_eq!(saved_mode(fx.config), json!("approve"));

    // Allowed, the loosening applies with the person's standing and is journaled as a card.
    let changes = [ask("approvals.mode", json!("auto"))];
    let (outcome, ()) = tokio::join!(
        fx.host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].approved, Approved::Card);
    assert_eq!(saved_mode(fx.config), json!("auto"));
}

/// Tightening is direct; Stop while a card waits changes nothing.
#[tokio::test]
async fn tightening_is_direct_and_stop_changes_nothing() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[ask("approvals.mode", json!("approve"))],
            NONE,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].approved, Approved::None);

    let cancel = CancellationToken::new();
    let stopper = {
        let cancel = cancel.clone();
        let chat = chat.clone();
        async move {
            while !PendingUserActions::global().has_pending_in_session(&chat) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            cancel.cancel();
        }
    };
    let changes = [ask("approvals.mode", json!("auto"))];
    let (outcome, ()) = tokio::join!(fx.host.set(&chat, &changes, NONE, Some(&cancel)), stopper,);
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert_eq!(saved_mode(fx.config), json!("approve"));
}

/// Where no card can be approved, a card change is refused before any card, and a direct one
/// still applies.
#[tokio::test]
async fn without_cards_a_card_change_is_refused_up_front() {
    let fx = fixture();
    let host = fx.host.with_cards(false);
    let chat = session();
    fx.config.set_param("BIOROUTER_MODE", "approve").unwrap();
    let outcome = host
        .set(
            &chat,
            &[
                ask("approvals.mode", json!("auto")),
                ask("approvals.max_turns", json!(5)),
            ],
            NONE,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1);
    assert!(
        outcome.text.contains("can't be shown here"),
        "{}",
        outcome.text
    );
    assert!(!PendingUserActions::global().has_pending_in_session(&chat));
}

/// Undo is bound to the chat that made the change, refuses a value moved since, recomputes the
/// tier from live values, and is recorded once.
#[tokio::test]
async fn undo_belongs_to_its_chat_and_follows_live_values() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(&chat, &[ask("approvals.max_turns", json!(40))], NONE, None)
        .await;
    let change = outcome.applied[0].change_id.clone();

    assert_eq!(
        fx.host
            .undo(&session(), &change, UndoBy::Chat, None)
            .await
            .unwrap_err(),
        "That change was made in another chat."
    );
    fx.config.set_param("BIOROUTER_MAX_TURNS", 7).unwrap();
    assert_eq!(
        fx.host
            .undo(&chat, &change, UndoBy::Chat, None)
            .await
            .unwrap_err(),
        "It was changed again since (now 7); nothing changed."
    );
    fx.config.set_param("BIOROUTER_MAX_TURNS", 40).unwrap();

    // Back to 0 (unlimited) is a loosening: the chat's own Undo raises a card, the person's
    // click on the tool row is the approval.
    let undone = fx
        .host
        .undo(
            &chat,
            &change,
            UndoBy::ToolRow(PersonApproved::for_test()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(undone.note, "Undone: Max turns is back to 0 (unlimited)");
    assert_eq!(undone.entry.undoes.as_deref(), Some(change.as_str()));
    assert_eq!(undone.entry.approved, Approved::ToolRow);
    assert_eq!(
        fx.config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(),
        0
    );
    assert_eq!(
        fx.host
            .undo(&chat, &change, UndoBy::Chat, None)
            .await
            .unwrap_err(),
        "That change was already undone."
    );
    // A keyless page's Undo may only make a direct reverse.
    let outcome = fx
        .host
        .set(&chat, &[ask("approvals.max_turns", json!(12))], NONE, None)
        .await;
    let again = outcome.applied[0].change_id.clone();
    let refused = fx
        .host
        .undo(&chat, &again, UndoBy::ToolRowWithoutProof, None)
        .await
        .unwrap_err();
    assert!(refused.contains("this page can't give"), "{refused}");
}

/// An edited journal cannot make a loosening reverse look direct.
#[tokio::test]
async fn an_edited_journal_does_not_decide_the_tier() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[ask("approvals.mode", json!("approve"))],
            NONE,
            None,
        )
        .await;
    let change = outcome.applied[0].change_id.clone();
    // Someone rewrites the entry as though it had been approved on a card.
    let text = std::fs::read_to_string(fx.journal.path()).unwrap();
    std::fs::write(
        fx.journal.path(),
        text.replace("\"tier\":\"direct\"", "\"tier\":\"card\"")
            .replace("\"approved\":\"none\"", "\"approved\":\"card\""),
    )
    .unwrap();
    // Approve back to Autonomous is a loosening: with no card possible it is refused.
    let refused = fx
        .host
        .with_cards(false)
        .undo(&chat, &change, UndoBy::Chat, None)
        .await
        .unwrap_err();
    assert!(refused.contains("card"), "{refused}");
    assert_eq!(saved_mode(fx.config), json!("approve"));
}

/// A chat reads only its own changes, with no chat id, and a sensitive value reads "changed".
#[tokio::test]
async fn history_is_the_calling_chats_own() {
    let fx = fixture();
    let mine = session();
    let theirs = session();
    fx.host
        .set(&mine, &[ask("approvals.max_turns", json!(40))], NONE, None)
        .await;
    fx.host
        .set(
            &theirs,
            &[ask("approvals.max_turns", json!(30))],
            NONE,
            None,
        )
        .await;
    let history = fx.host.history(&mine);
    assert!(
        history.contains("Max turns: from 0 (unlimited) to 40"),
        "{history}"
    );
    // Not "30" alone: a change id is hex and may hold those digits.
    assert!(!history.contains("to 30"), "{history}");
    assert!(!history.contains(&mine) && !history.contains(&theirs));
    assert_eq!(
        fx.host.history(&session()),
        "This chat has changed no settings."
    );

    let sensitive = registry()
        .settings
        .iter()
        .find(|entry| entry.sensitive_value && matches!(entry.store, Store::Config { .. }))
        .unwrap();
    fx.journal
        .append(&[JournalEntry {
            change_id: new_change_id(),
            at_ms: 1,
            session_id: mine.clone(),
            setting: sensitive.id.clone(),
            key: None,
            before: json!([]),
            after: json!(["/secret/path"]),
            tier: Tier::Card,
            approved: Approved::Card,
            undoes: None,
            follows: None,
        }])
        .unwrap();
    let history = fx.host.history(&mine);
    assert!(history.contains(": changed"), "{history}");
    assert!(!history.contains("/secret/path"), "{history}");
}

/// A tool permission is set one tool at a time; its card names every chat.
#[tokio::test]
async fn a_tool_permission_loosening_waits_for_the_card() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[ask(
                "approvals.tool_permission[developer__shell]",
                json!("never_allow"),
            )],
            NONE,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(
        outcome.applied[0].address(),
        "approvals.tool_permission[developer__shell]"
    );
    let changes = [ask(
        "approvals.tool_permission[developer__shell]",
        json!("always_allow"),
    )];
    let (outcome, ()) = tokio::join!(
        fx.host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
}

/// A reset of one tool's permission clears that key, so the tool follows its approval mode
/// again (preview 5: the reset answered "That is not a value Tool permission takes"). Clearing a
/// restriction loosens and waits for the card; clearing an Always allow tightens and applies.
#[tokio::test]
async fn a_reset_of_one_tools_permission_clears_it_at_the_plans_tier() {
    let fx = fixture();
    fx.config.set_param("BIOROUTER_MODE", "approve").unwrap();
    let chat = session();
    let address = "approvals.tool_permission[developer__shell]";
    let outcome = fx
        .host
        .set(&chat, &[ask(address, json!("never_allow"))], NONE, None)
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);

    let clear = [ask(address, Value::Null)];
    let (outcome, ()) = tokio::join!(
        fx.host.reset(&chat, &clear, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("Tool permission (developer__shell): from Never allow to not set"),
        "{}",
        outcome.text
    );
    let entry = registry().entry("approvals.tool_permission").unwrap();
    assert_eq!(
        fx.host
            .read(&chat, entry, Some("developer__shell"))
            .await
            .unwrap(),
        Value::Null
    );
    let journaled = fx.journal.entries();
    let last = journaled.last().unwrap();
    assert_eq!((last.tier, last.after.clone()), (Tier::Card, Value::Null));

    // Always allow, then a reset: back to asking first in Manual mode, with no card.
    let allow = [ask(address, json!("always_allow"))];
    let (outcome, ()) = tokio::join!(
        fx.host.set(&chat, &allow, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fx.host.reset(&chat, &clear, NONE, None),
    )
    .await
    .expect("a tightening reset needs no card");
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(fx.journal.entries().last().unwrap().tier, Tier::Direct);

    // `set` to null still names the values the family takes.
    let outcome = fx.host.set(&chat, &clear, NONE, None).await;
    assert!(
        outcome
            .text
            .starts_with("That is not a value Tool permission takes."),
        "{}",
        outcome.text
    );
}

/// A level the store cannot hold is refused before any tier: no card is parked, nothing is
/// written and nothing is journaled.
#[tokio::test]
async fn a_value_the_store_cannot_hold_is_refused_before_a_card() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[ask(
                "approvals.smart_permission[developer__shell]",
                json!("always_allow"),
            )],
            NONE,
            None,
        )
        .await;
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert!(
        outcome.text.contains("can't be Always allow")
            && outcome.text.ends_with("Nothing changed."),
        "{}",
        outcome.text
    );
    assert!(PendingUserActions::global()
        .pending_cards_for_session(&chat)
        .is_empty());
    assert!(fx.journal.entries().is_empty());
}

/// The installed host is the one a test scopes, and none outside it.
#[tokio::test]
async fn a_test_host_is_scoped_to_its_future() {
    let fx = fixture();
    let host = Arc::new(fx.host);
    let seen = with_host_for_tests(Some(host.clone()), async { get() }).await;
    assert!(seen.is_some_and(|seen| Arc::ptr_eq(&seen, &host)));
    assert!(with_host_for_tests(None, async { get() }).await.is_none());
}

/// A record whose owner is a test double: what it holds, every write with whether a person
/// approved it, and whether its door refuses the chat's own standing.
struct FakeRecord {
    values: std::sync::Mutex<serde_json::Map<String, Value>>,
    writes: std::sync::Mutex<Vec<(String, Value, bool)>>,
    door_refuses_the_chat: bool,
}

impl FakeRecord {
    fn new(values: Value, door_refuses_the_chat: bool) -> Arc<Self> {
        let Value::Object(values) = values else {
            panic!("a record's fields are an object");
        };
        Arc::new(Self {
            values: std::sync::Mutex::new(values),
            writes: std::sync::Mutex::new(Vec::new()),
            door_refuses_the_chat,
        })
    }

    fn field(entry: &Entry) -> String {
        match &entry.store {
            Store::Record { field, .. } => field.clone(),
            _ => panic!("{} is not a record", entry.id),
        }
    }

    fn value(&self, field: &str) -> Value {
        self.values
            .lock()
            .unwrap()
            .get(field)
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn writes(&self) -> Vec<(String, Value, bool)> {
        self.writes.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl RecordStore for FakeRecord {
    async fn read(&self, entry: &Entry) -> Result<Value, String> {
        Ok(self.value(&Self::field(entry)))
    }

    async fn write(&self, entry: &Entry, value: &Value, standing: Standing) -> Result<(), String> {
        if self.door_refuses_the_chat && !standing.is_person() {
            return Err("The door refuses a chat's own request.".into());
        }
        let field = Self::field(entry);
        self.values
            .lock()
            .unwrap()
            .insert(field.clone(), value.clone());
        self.writes
            .lock()
            .unwrap()
            .push((field, value.clone(), standing.is_person()));
        Ok(())
    }

    async fn door_asks_person(&self, _entry: &Entry, _from: &Value, _to: &Value) -> bool {
        self.door_refuses_the_chat
    }
}

/// A record's change goes through its store with the chat's standing, is journaled and
/// announced once like any other, and the tool row's Undo puts it back through the same store
/// with the person's.
#[tokio::test]
async fn a_record_change_is_journaled_announced_and_undone() {
    let fx = fixture();
    let store = FakeRecord::new(
        json!({ "agent_writes": "add", "learn_from_chats": true }),
        false,
    );
    let host = fx.host.with_record("dictionary", store.clone());
    let chat = session();
    let before = fx.catalog.revision();

    // "Wait for my review" is the tighter way: direct, with the chat's own standing.
    let outcome = host
        .set(
            &chat,
            &[ask("dictionary.agent_terms", json!("suggest"))],
            NONE,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    let change = outcome.applied[0].clone();
    assert_eq!(change.approved, Approved::None);
    assert_eq!(store.value("agent_writes"), json!("suggest"));
    assert_eq!(
        store.writes(),
        vec![("agent_writes".to_string(), json!("suggest"), false)]
    );
    assert_eq!(fx.journal.find(&change.change_id).as_ref(), Some(&change));
    let delta = fx.catalog.since(before);
    assert_eq!(delta.changes.len(), 1);
    assert_eq!(delta.changes[0].reason, CatalogChangeReason::Settings);
    assert_eq!(delta.changes[0].settings.len(), 1);
    assert_eq!(delta.changes[0].settings[0].id, "dictionary.agent_terms");

    // Back to "Add without asking" loosens: the person's click on the tool row approves it.
    let between = fx.catalog.revision();
    let undone = host
        .undo(
            &chat,
            &change.change_id,
            UndoBy::ToolRow(PersonApproved::for_test()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        undone.entry.undoes.as_deref(),
        Some(change.change_id.as_str())
    );
    assert_eq!(undone.entry.approved, Approved::ToolRow);
    assert_eq!(store.value("agent_writes"), json!("add"));
    assert_eq!(
        store.writes().last(),
        Some(&("agent_writes".to_string(), json!("add"), true))
    );
    let delta = fx.catalog.since(between);
    assert_eq!(delta.changes.len(), 1);
    assert_eq!(delta.changes[0].settings[0].id, "dictionary.agent_terms");
}

/// Where a record's own door refuses every request a chat makes on its own (the dictionary on
/// a daemon that holds a user-action key), a change its registry rule calls direct asks the
/// person on a card, and is written with the person's standing. With no card possible it is
/// refused before the store is asked to write.
#[tokio::test]
async fn a_record_door_that_refuses_the_chat_turns_a_direct_change_into_a_card() {
    let fx = fixture();
    let store = FakeRecord::new(
        json!({ "agent_writes": "add", "learn_from_chats": true }),
        true,
    );
    let host = fx.host.with_record("dictionary", store.clone());
    let chat = session();
    let changes = [ask("dictionary.learn_from_chats", json!(false))];
    let (outcome, ()) = tokio::join!(
        host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].approved, Approved::Card);
    assert_eq!(
        store.writes(),
        vec![("learn_from_chats".to_string(), json!(false), true)]
    );

    let host = host.with_cards(false);
    let outcome = host
        .set(
            &chat,
            &[ask("dictionary.agent_terms", json!("suggest"))],
            NONE,
            None,
        )
        .await;
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert_eq!(store.value("agent_writes"), json!("add"));
    assert_eq!(store.writes().len(), 1);
}

/// A chat's own usage limit as its row stores it.
async fn stored_limit(sessions: &SessionManager, chat: &str) -> Option<ChatLimitOverride> {
    usage_limit::for_session(sessions, chat).await.unwrap()
}

/// A chat's usage limit is read whole. Both units show, so a change to one of them says on its
/// card that the other goes; the chat's explicit "unlimited" shows as itself, not as unset; and
/// Undo, from the tool row or from the chat through a card, puts back exactly what was there.
#[tokio::test]
async fn a_chats_usage_limit_is_read_whole_and_undone_exactly() {
    let fx = fixture();
    let temp = tempfile::tempdir().unwrap();
    let sessions = Arc::new(SessionManager::new(temp.path().to_path_buf()));
    let chat = sessions
        .create_session(
            temp.path().to_path_buf(),
            "limits".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    let host = fx
        .host
        .with_chats(Arc::new(SessionChatStore::new(sessions.clone())));
    let entry = registry().entry("this_chat.usage_limit").unwrap();

    // Both units: shown both, and a change to dollars alone says the tokens go.
    let both = ChatLimitOverride::Limit {
        max_tokens: Some(1000),
        max_usd: Some(5.0),
    };
    usage_limit::set_for_session(&sessions, &chat, Some(both))
        .await
        .unwrap();
    assert_eq!(
        host.read(&chat, entry, None).await.unwrap(),
        json!({ "dollars": 5.0, "tokens": 1000 })
    );
    let changes = [ask("this_chat.usage_limit", json!({ "dollars": 10 }))];
    let (outcome, ()) = tokio::join!(
        host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(
        outcome.text.contains("1000 tokens to $10"),
        "{}",
        outcome.text
    );
    assert_eq!(
        stored_limit(&sessions, &chat).await,
        Some(ChatLimitOverride::Limit {
            max_tokens: None,
            max_usd: Some(10.0),
        })
    );
    host.undo(
        &chat,
        &outcome.applied[0].change_id,
        UndoBy::ToolRow(PersonApproved::for_test()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(stored_limit(&sessions, &chat).await, Some(both));

    // The chat's explicit no limit: read as itself, and put back by the chat's own Undo once
    // the person allows it on the card.
    usage_limit::set_for_session(&sessions, &chat, Some(ChatLimitOverride::Unlimited))
        .await
        .unwrap();
    assert_eq!(
        host.read(&chat, entry, None).await.unwrap(),
        json!("unlimited")
    );
    let changes = [ask("this_chat.usage_limit", json!({ "dollars": 5 }))];
    let (outcome, ()) = tokio::join!(
        host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(outcome.text.contains("unlimited to $5"), "{}", outcome.text);
    let change = outcome.applied[0].change_id.clone();
    let (undone, ()) = tokio::join!(
        host.undo(&chat, &change, UndoBy::Chat, None),
        answer_card(&chat, true),
    );
    assert_eq!(
        undone.unwrap().note,
        "Undone: This chat's usage limit is back to unlimited"
    );
    assert_eq!(
        stored_limit(&sessions, &chat).await,
        Some(ChatLimitOverride::Unlimited)
    );

    // Clearing it follows the default, and says so; "unlimited" is asked for like any value.
    let changes = [ask("this_chat.usage_limit", Value::Null)];
    let (outcome, ()) = tokio::join!(
        host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert!(
        outcome.text.contains("from unlimited to the default"),
        "{}",
        outcome.text
    );
    assert_eq!(stored_limit(&sessions, &chat).await, None);
    let changes = [ask("this_chat.usage_limit", json!("unlimited"))];
    let (outcome, ()) = tokio::join!(
        host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(
        stored_limit(&sessions, &chat).await,
        Some(ChatLimitOverride::Unlimited)
    );

    // A fraction of a token would be read back as no limit: refused before any card.
    let outcome = host
        .set(
            &chat,
            &[ask("this_chat.usage_limit", json!({ "tokens": 0.4 }))],
            NONE,
            None,
        )
        .await;
    assert!(
        outcome.applied.is_empty() && outcome.text.ends_with("Nothing changed."),
        "{}",
        outcome.text
    );
    assert!(PendingUserActions::global()
        .pending_cards_for_session(&chat)
        .is_empty());
    assert_eq!(
        stored_limit(&sessions, &chat).await,
        Some(ChatLimitOverride::Unlimited)
    );
    // A limit with no "unlimited" of its own does not take it.
    let monthly = registry().entry("usage.monthly_limit").unwrap();
    assert!(!monthly
        .value_type
        .as_ref()
        .unwrap()
        .accepts(&json!("unlimited")));
}

// Window-owned and main-owned settings (S4): delivered to the windows, journaled from their
// answers.

use crate::catalog::SettingOwner;
use crate::settings::window::{
    AppliedChange, ClientState, ClientSurface, SkipReason, SkippedChange, WindowChannel,
};

/// A host whose windows are `windows`: a desktop daemon's when `main`, a served one's when not.
fn window_fixture(main: bool) -> (Fixture, Arc<WindowChannel>) {
    let dir = tempfile::tempdir().unwrap();
    let config: &'static Config = Box::leak(Box::new(
        Config::new_with_file_secrets(dir.path().join("config.yaml"), dir.path().join("s.yaml"))
            .unwrap(),
    ));
    let catalog = Arc::new(CatalogEvents::default());
    catalog.sync_settings_snapshot(Default::default());
    let journal = Arc::new(Journal::at(dir.path().join("settings/changes.jsonl")));
    let windows = Arc::new(WindowChannel::new(catalog.clone()));
    let host = SettingsHost::core()
        .with_config(config)
        .with_permissions(Arc::new(PermissionManager::new(dir.path().join("perm"))))
        .with_journal(journal.clone())
        .with_catalog(catalog.clone())
        .with_cards(true)
        .with_windows(windows.clone(), main);
    (
        Fixture {
            _dir: dir,
            host,
            config,
            catalog,
            journal,
        },
        windows,
    )
}

/// One window's snapshot.
fn snapshot(client: &str, surface: ClientSurface, values: &[(&str, Value)]) -> ClientState {
    ClientState {
        client_id: client.into(),
        surface,
        applied: Vec::new(),
        skipped: Vec::new(),
        snapshot: values
            .iter()
            .map(|(id, value)| (id.to_string(), value.clone()))
            .collect(),
    }
}

/// What a test window does with a delta.
enum Reply {
    Apply(Value),
    Skip(SkipReason, Option<Value>),
}

/// A window that answers the next `count` window deltas published after `since` with `reply`,
/// and returns them in the order they arrived, with whether a card was waiting in `chat` when
/// each event arrived.
async fn a_window(
    catalog: &CatalogEvents,
    windows: &WindowChannel,
    chat: &str,
    mut since: u64,
    count: usize,
    reply: impl Fn(&SettingDelta) -> Reply,
) -> Vec<(SettingDelta, bool)> {
    let mut seen = Vec::new();
    while seen.len() < count {
        let delta = catalog
            .wait_for_change(since, std::time::Duration::from_secs(10))
            .await;
        since = delta.revision;
        for change in delta.changes {
            let card_waiting = !PendingUserActions::global()
                .pending_cards_for_session(chat)
                .is_empty();
            for setting in change.settings {
                if setting.owner == SettingOwner::Daemon {
                    continue;
                }
                let mut state = snapshot("test-window", ClientSurface::Desktop, &[]);
                let change_id = setting.change_id.clone().unwrap();
                match reply(&setting) {
                    Reply::Apply(before) => state.applied.push(AppliedChange {
                        change_id,
                        before,
                        after: setting.value.clone().unwrap(),
                    }),
                    Reply::Skip(reason, now) => state.skipped.push(SkippedChange {
                        change_id,
                        reason,
                        now,
                    }),
                }
                windows.accept(state).unwrap();
                seen.push((setting, card_waiting));
            }
        }
    }
    seen
}

/// A window-owned change goes to the windows as one delta with its value, and is journaled with
/// the `before` the window reported, not the snapshot's; `finish` announces nothing more.
#[tokio::test]
async fn a_window_change_is_journaled_with_the_windows_before() {
    let (fx, windows) = window_fixture(true);
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[("appearance.theme", json!("light"))],
        ))
        .unwrap();
    let chat = session();
    let since = fx.catalog.revision();
    let asks = [ask("appearance.theme", json!("dark"))];
    let (outcome, seen) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Apply(
            json!("system")
        )),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    let change = &outcome.applied[0];
    assert_eq!(change.before, json!("system"));
    assert_eq!(change.after, json!("dark"));
    assert_eq!(seen[0].0.change_id.as_ref(), Some(&change.change_id));
    assert_eq!(seen[0].0.expected_before, None);
    assert!(
        outcome
            .text
            .starts_with("Applied: Theme: from System to Dark"),
        "{}",
        outcome.text
    );
    assert_eq!(fx.journal.find(&change.change_id).as_ref(), Some(change));
    // One event: the delivery. `finish` publishes no window entry as a daemon delta.
    let events = fx.catalog.since(since).changes;
    assert_eq!(events.len(), 1);
    assert!(events[0]
        .settings
        .iter()
        .all(|delta| delta.owner == SettingOwner::AppWindow));

    // The tool row's Undo goes through the windows too, expecting the change's `after`.
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[("appearance.theme", json!("dark"))],
        ))
        .unwrap();
    let since = fx.catalog.revision();
    let (undone, seen) = tokio::join!(
        fx.host.undo(&chat, &change.change_id, UndoBy::Chat, None),
        a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Apply(
            json!("dark")
        )),
    );
    let undone = undone.unwrap();
    assert_eq!(undone.note, "Undone: Theme is back to System");
    assert_eq!(seen[0].0.value, Some(json!("system")));
    assert_eq!(seen[0].0.expected_before, Some(json!("dark")));
    assert_eq!(
        undone.entry.undoes.as_deref(),
        Some(change.change_id.as_str())
    );
    assert_eq!(undone.entry.before, json!("dark"));
    assert_eq!(fx.journal.find(&undone.entry.change_id), Some(undone.entry));
}

/// With no window open, a window entry answers "No Biorouter window answered" before any card
/// is raised for it, and nothing is published or journaled.
#[tokio::test]
async fn no_window_answers_before_any_card() {
    let (fx, _windows) = window_fixture(true);
    let chat = session();
    let since = fx.catalog.revision();
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        fx.host.set(
            &chat,
            &[
                ask("appearance.theme", json!("dark")),
                ask("dictation.anywhere", json!(true)),
            ],
            NONE,
            None,
        ),
    )
    .await
    .expect("no card, no wait");
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("Theme: No Biorouter window answered; nothing changed."),
        "{}",
        outcome.text
    );
    assert!(
        outcome
            .text
            .contains("No Biorouter window answered; nothing changed."),
        "{}",
        outcome.text
    );
    assert!(PendingUserActions::global()
        .pending_cards_for_session(&chat)
        .is_empty());
    assert_eq!(fx.catalog.revision(), since);
    assert!(fx.journal.made_by(&chat).is_empty());
}

/// Direct window changes go out before the card, as one event; the approved ones after it,
/// each expecting the value the card showed; daemon changes keep their one event at the end.
#[tokio::test]
async fn window_changes_go_out_once_per_phase() {
    let (fx, windows) = window_fixture(true);
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[
                ("appearance.theme", json!("light")),
                ("appearance.palette", json!("parchment")),
                ("dictation.anywhere", json!(false)),
            ],
        ))
        .unwrap();
    let chat = session();
    let since = fx.catalog.revision();
    let changes = [
        ask("appearance.theme", json!("dark")),
        ask("appearance.palette", json!("alma-mater")),
        ask("dictation.anywhere", json!(true)),
        ask("approvals.max_turns", json!(40)),
    ];
    let (outcome, seen, ()) = tokio::join!(
        fx.host.set(&chat, &changes, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 3, |delta| {
            Reply::Apply(match delta.id.as_str() {
                "appearance.theme" => json!("light"),
                "appearance.palette" => json!("parchment"),
                _ => json!(false),
            })
        }),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 4, "{}", outcome.text);
    let ids: Vec<&str> = seen.iter().map(|(delta, _)| delta.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "appearance.theme",
            "appearance.palette",
            "dictation.anywhere"
        ]
    );
    // The direct pair arrived before any card; the approved one after it, expecting `false`.
    assert!(!seen[0].1 && !seen[1].1);
    assert_eq!(seen[2].0.owner, SettingOwner::Main);
    assert_eq!(seen[2].0.expected_before, Some(json!(false)));
    let events = fx.catalog.since(since).changes;
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[0].settings.len(), 2);
    assert_eq!(events[1].settings.len(), 1);
    assert_eq!(
        events[2]
            .settings
            .iter()
            .map(|delta| (delta.id.as_str(), delta.owner))
            .collect::<Vec<_>>(),
        [("approvals.max_turns", SettingOwner::Daemon)]
    );
    let anywhere = outcome
        .applied
        .iter()
        .find(|change| change.setting == "dictation.anywhere")
        .unwrap();
    assert_eq!(anywhere.approved, Approved::Card);
}

/// A window that did not apply answers in a daemon store's words, and nothing is journaled.
#[tokio::test]
async fn a_window_that_did_not_apply_reads_like_a_daemon_store() {
    let (fx, windows) = window_fixture(true);
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[("appearance.text_size", json!("standard"))],
        ))
        .unwrap();
    let chat = session();
    let since = fx.catalog.revision();
    let asks = [ask("appearance.text_size", json!("large"))];
    let (outcome, _) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Skip(
            SkipReason::Unmoved,
            None
        )),
    );
    let entry = registry().entry("appearance.text_size").unwrap();
    assert_eq!(
        outcome.text,
        format!("{}: {}", entry.label, appliers::unmoved(entry))
    );
    assert!(fx.journal.made_by(&chat).is_empty());

    // A chat's effort, where no window has the chat open.
    let since = fx.catalog.revision();
    let asks = [ask("this_chat.effort", json!("deep"))];
    let (outcome, seen) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Skip(
            SkipReason::ChatNotOpen,
            None
        )),
    );
    assert_eq!(seen[0].0.session_id.as_deref(), Some(chat.as_str()));
    assert_eq!(
        outcome.text,
        "Effort: Open this chat to change its effort; nothing changed."
    );
}

/// A value the window already holds is answered at once, in a daemon store's words, with
/// nothing journaled: a snapshot older than the person's own click does not make the call wait
/// for a window that has nothing to apply, and a chat's effort is checked where the chat is open.
#[tokio::test]
async fn a_value_the_window_already_holds_is_answered_at_once() {
    let (fx, windows) = window_fixture(true);
    // The snapshot is from before the person switched the window to dark.
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[("appearance.theme", json!("light"))],
        ))
        .unwrap();
    let chat = session();
    for (id, value, line) in [
        ("appearance.theme", json!("dark"), "Theme is already Dark."),
        ("this_chat.effort", json!("deep"), "Effort is already Deep."),
    ] {
        let since = fx.catalog.revision();
        let asks = [ask(id, value)];
        let started = std::time::Instant::now();
        let (outcome, seen) = tokio::join!(
            fx.host.set(&chat, &asks, NONE, None),
            a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Skip(
                SkipReason::Already,
                None
            )),
        );
        assert_eq!(seen[0].0.id, id);
        assert_eq!(outcome.text, line);
        assert!(outcome.applied.is_empty(), "{}", outcome.text);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{id} waited for a window"
        );
    }
    assert!(fx.journal.made_by(&chat).is_empty());
}

/// On a served daemon a setting the served page does not show is a desktop app setting; on a
/// host with no windows (the terminal) a window setting keeps S3's sentence.
#[tokio::test]
async fn a_served_host_names_desktop_app_settings() {
    let (fx, windows) = window_fixture(false);
    windows
        .accept(snapshot(
            "served-page",
            ClientSurface::Served,
            &[("display.show_costs", json!(true))],
        ))
        .unwrap();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[
                ask("general.menu_bar_icon", json!(false)),
                ask("display.open_links_in", json!("default")),
            ],
            NONE,
            None,
        )
        .await;
    // Both are answered before their values are judged, in the order asked, and the call
    // changes nothing (SV-2).
    assert_eq!(
        outcome.text,
        "Show in menu bar: This is a desktop app setting; change it in the Biorouter desktop app.\n\
         Open links in: This is a desktop app setting; change it in the Biorouter desktop app.\n\
         Nothing changed.",
    );
    assert!(outcome.applied.is_empty());

    // A value the setting would refuse is not judged first: the answer is still where it is
    // changed (M2), and a desktop-only change in a call stops the whole call.
    let outcome = fx
        .host
        .set(
            &chat,
            &[
                ask("approvals.max_turns", json!(40)),
                ask("display.open_links_in", json!("somewhere else")),
            ],
            NONE,
            None,
        )
        .await;
    assert_eq!(
        outcome.text,
        "Open links in: This is a desktop app setting; change it in the Biorouter desktop app.\n\
         Nothing changed.",
    );
    assert!(fx.config.get_param::<u64>("BIOROUTER_MAX_TURNS").is_err());
    assert!(fx.journal.made_by(&chat).is_empty());

    // A bad value earlier in the call does not hide where a desktop app setting is changed:
    // the desktop-only answer is given first (P3FIX review).
    let outcome = fx
        .host
        .set(
            &chat,
            &[
                ask("approvals.max_turns", json!("lots")),
                ask("general.menu_bar_icon", json!(false)),
            ],
            NONE,
            None,
        )
        .await;
    assert_eq!(
        outcome.text,
        "Show in menu bar: This is a desktop app setting; change it in the Biorouter desktop app.\n\
         Nothing changed.",
    );

    let terminal = fixture();
    let outcome = terminal
        .host
        .set(&chat, &[ask("appearance.theme", json!("dark"))], NONE, None)
        .await;
    assert!(
        outcome
            .text
            .contains("This is a setting of the Biorouter app window"),
        "{}",
        outcome.text
    );
}

/// Two Undos of one change racing (two windows' clicks, or a click and the chat's own undo)
/// revert it once: the second answers that it was already undone, or that it is being undone,
/// and the journal holds one reverse (S3R-2).
#[tokio::test]
async fn two_racing_undos_apply_once() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(&chat, &[ask("approvals.max_turns", json!(40))], NONE, None)
        .await;
    let change = outcome.applied[0].change_id.clone();

    let (first, second) = tokio::join!(
        fx.host.undo(
            &chat,
            &change,
            UndoBy::ToolRow(PersonApproved::for_test()),
            None
        ),
        fx.host.undo(
            &chat,
            &change,
            UndoBy::ToolRow(PersonApproved::for_test()),
            None
        ),
    );
    let (done, refused) = match (first, second) {
        (Ok(done), Err(refused)) | (Err(refused), Ok(done)) => (done, refused),
        other => panic!("one Undo applies and one is refused: {other:?}"),
    };
    assert_eq!(done.entry.undoes.as_deref(), Some(change.as_str()));
    assert!(
        [
            crate::settings::journal::ALREADY_UNDONE,
            crate::settings::journal::BEING_UNDONE
        ]
        .contains(&refused.as_str()),
        "{refused}"
    );
    let reverses = fx
        .journal
        .made_by(&chat)
        .into_iter()
        .filter(|entry| entry.undoes.as_deref() == Some(change.as_str()))
        .count();
    assert_eq!(reverses, 1);
    assert_eq!(
        fx.config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(),
        0
    );
}

/// A read of a setting only the desktop app holds, from a served chat, says it is a desktop app
/// setting, as the change does (SV2): `describe` and `get` both read it through
/// `effective_of`. A window setting no window reported reads `no_window`.
#[tokio::test]
async fn a_served_read_names_desktop_app_settings() {
    let (fx, _windows) = window_fixture(false);
    let chat = session();
    let registry = registry();
    let menu_bar = registry.entry("general.menu_bar_icon").unwrap();
    let read = fx.host.effective_of(&chat, menu_bar).await;
    assert_eq!(read.source, Source::DesktopApp);
    assert!(
        crate::settings::render::describe_entry(registry, menu_bar, &read, &[])
            .contains("Now: This is a desktop app setting."),
        "{}",
        crate::settings::render::describe_entry(registry, menu_bar, &read, &[])
    );
    assert_eq!(
        crate::settings::render::get(registry, &["general.menu_bar_icon"], &|_| read.clone()),
        "general.menu_bar_icon: This is a desktop app setting."
    );

    let (desktop, windows) = window_fixture(true);
    let theme = registry.entry("appearance.theme").unwrap();
    assert_eq!(
        desktop.host.effective_of(&chat, theme).await.source,
        Source::NoWindow
    );

    // L2: with a window open, a chat's own window value reads where it is held and how it is
    // changed, as its change's refusal does, never "not read in this process".
    windows
        .accept(snapshot("test-window", ClientSurface::Desktop, &[]))
        .unwrap();
    let effort = registry.entry("this_chat.effort").unwrap();
    let read = desktop.host.effective_of(&chat, effort).await;
    assert_eq!(read.source, Source::ChatWindow);
    let shown = crate::settings::render::get(registry, &["this_chat.effort"], &|_| read.clone());
    assert!(
        shown.ends_with("open this chat to change its effort"),
        "{shown}"
    );
}

/// M1: a value written as words is stored, journaled and shown as the value it names: a switch
/// as `"off"`, a choice by its label, a number with its unit.
#[tokio::test]
async fn a_value_written_as_words_is_stored_as_the_value_it_names() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[
                ask("terminal.edit_mode", json!("Vi")),
                ask("approvals.max_turns", json!("40 turns")),
                ask("terminal.debug", json!("on")),
            ],
            NONE,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 3, "{}", outcome.text);
    let after = |id: &str| {
        outcome
            .applied
            .iter()
            .find(|change| change.setting == id)
            .map(|change| change.after.clone())
    };
    assert_eq!(after("terminal.edit_mode"), Some(json!("vi")));
    assert_eq!(after("approvals.max_turns"), Some(json!(40)));
    assert_eq!(after("terminal.debug"), Some(json!(true)));
    assert_eq!(fx.config.get_param::<String>("EDIT_MODE").unwrap(), "vi");
    assert_eq!(
        fx.config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(),
        40
    );
    assert!(
        outcome.text.contains("Edit mode: from Emacs to Vi"),
        "{}",
        outcome.text
    );
    for change in &outcome.applied {
        assert_eq!(fx.journal.find(&change.change_id).as_ref(), Some(change));
    }

    // A bare number is no limit, and the refusal names the shape to send.
    let outcome = fx
        .host
        .set(&chat, &[ask("usage.monthly_limit", json!(200))], NONE, None)
        .await;
    assert!(outcome.applied.is_empty());
    assert!(
        outcome
            .text
            .contains(r#"It takes {"dollars": 200} or {"tokens": 500000}, or none."#),
        "{}",
        outcome.text
    );
}

/// L3: the shell sandbox applies at once when tightened and after a restart when loosened, and
/// the applied line says which.
#[tokio::test]
async fn the_sandbox_says_now_when_tightened() {
    let fx = fixture();
    let chat = session();
    let outcome = fx
        .host
        .set(
            &chat,
            &[ask("safety.shell_sandbox", json!("Strict"))],
            NONE,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("Shell sandbox: from Off to Strict, applies now."),
        "{}",
        outcome.text
    );

    let changes = [ask("safety.shell_sandbox", json!("off"))];
    let (outcome, ()) = tokio::join!(
        fx.host.set(&chat, &changes, NONE, None),
        answer_card(&chat, true),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("Shell sandbox: from Strict to Off, applies after a restart."),
        "{}",
        outcome.text
    );
}

/// L7: a denied card says where the person can make the change by hand, a place that exists.
#[tokio::test]
async fn a_denied_card_names_where_the_setting_is_changed() {
    let fx = fixture();
    fx.config.set_param("BIOROUTER_MODE", "approve").unwrap();
    let chat = session();
    let changes = [ask("approvals.mode", json!("auto"))];
    let (outcome, ()) = tokio::join!(
        fx.host.set(&chat, &changes, NONE, None),
        answer_card(&chat, false),
    );
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    let entry = registry().entry("approvals.mode").unwrap();
    let place = registry()
        .place_of(entry)
        .expect("Approval mode has a place");
    assert!(
        outcome
            .text
            .ends_with(&format!(" The person can change it in {place}.")),
        "{}",
        outcome.text
    );
}

/// L8: a reset removes the key from `config.yaml`, so the setting follows its default from then
/// on rather than holding a copy of today's default.
#[tokio::test]
async fn a_reset_removes_the_key() {
    let fx = fixture();
    let chat = session();
    fx.host
        .set(&chat, &[ask("terminal.theme", json!("light"))], NONE, None)
        .await;
    assert_eq!(
        fx.config
            .get_param::<String>("BIOROUTER_CLI_THEME")
            .unwrap(),
        "light"
    );
    let outcome = fx
        .host
        .set(&chat, &[ask("terminal.theme", Value::Null)], NONE, None)
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].after, json!("ansi"));
    assert!(
        outcome.text.contains("Terminal theme: from Light to ANSI"),
        "{}",
        outcome.text
    );
    assert!(fx
        .config
        .get_param::<String>("BIOROUTER_CLI_THEME")
        .is_err());
    let theme = registry().entry("terminal.theme").unwrap();
    assert_eq!(appliers::config_value(theme, fx.config), json!("ansi"));

    // A reset removes the key even when the file holds the default's own value, so nothing
    // moves now and the setting still follows a later change of its default (P3FIX review).
    fx.config.set_param("BIOROUTER_CLI_THEME", "ansi").unwrap();
    let outcome = fx
        .host
        .reset(&chat, &[ask("terminal.theme", json!("ansi"))], NONE, None)
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("Terminal theme: reset to its default, ANSI"),
        "{}",
        outcome.text
    );
    assert!(fx
        .config
        .get_param::<String>("BIOROUTER_CLI_THEME")
        .is_err());

    // A reset with nothing stored says so, and writes nothing.
    let outcome = fx
        .host
        .reset(&chat, &[ask("terminal.theme", json!("ansi"))], NONE, None)
        .await;
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert_eq!(outcome.text, "Terminal theme is already ANSI.");
}

/// A reset of a setting whose type takes `null` of its own (a shortcut's "none") still removes
/// the key, rather than writing today's default into the file.
#[tokio::test]
async fn a_reset_removes_the_key_whatever_the_type_takes() {
    let fx = fixture();
    let chat = session();
    let Some(entry) = registry().settings.iter().find(|entry| {
        matches!(entry.store, Store::Config { .. })
            && !entry.is_keyed()
            && entry
                .default
                .as_ref()
                .is_some_and(|default| !default.is_null())
            && entry
                .value_type
                .as_ref()
                .is_some_and(|value_type| value_type.accepts(&Value::Null))
            && entry.rule == crate::settings::registry::Rule::Direct
    }) else {
        return;
    };
    let Store::Config { key } = &entry.store else {
        unreachable!()
    };
    let default = entry.default.clone().unwrap();
    fx.config.set_param(key, &default).unwrap();
    let outcome = fx
        .host
        .reset(&chat, &[ask(&entry.id, default)], NONE, None)
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}: {}", entry.id, outcome.text);
    assert!(
        !fx.config.all_values().unwrap().contains_key(key),
        "{}: the key stays",
        entry.id
    );
}

/// L5: a change naming a key the registry leaves out says why and where it is changed, as a
/// read of it does.
#[tokio::test]
async fn a_left_out_key_is_answered_with_its_place() {
    let fx = fixture();
    let outcome = fx
        .host
        .set(
            &session(),
            &[ask("OLLAMA_HOST", json!("http://localhost:11434"))],
            NONE,
            None,
        )
        .await;
    assert_eq!(
        outcome.text,
        "OLLAMA_HOST is not a chat setting (a capability key: Models owns it). Change it in \
         Models > Chat models. Nothing changed."
    );
}

/// M1 (P3FIX review): a spelling gets the tier its value gets, through the whole of a change:
/// validated, read and decided by this host. Each switch word, choice label, number with its
/// unit and limit written as words is sent as the model would send it.
#[tokio::test]
async fn a_spelling_gets_the_tier_of_its_value() {
    let fx = fixture();
    let chat = session();
    let mut checked = 0;
    let mut moved = Vec::new();
    for entry in registry().settings.iter().filter(|entry| {
        entry.is_settable()
            && matches!(
                entry.store,
                Store::Config { .. } | Store::ExtensionDefault { .. } | Store::Permission { .. }
            )
    }) {
        let id = if entry.is_keyed() {
            format!("{}[developer__shell]", entry.id)
        } else {
            entry.id.clone()
        };
        for (spelling, canonical) in crate::settings::census_tests::spelling_pairs(entry) {
            let spelled = fx.host.decided(&chat, &ask(&id, spelling.clone())).await;
            let written = fx.host.decided(&chat, &ask(&id, canonical.clone())).await;
            checked += 1;
            if spelled != written {
                moved.push(format!(
                    "{id}: {spelling} is {spelled:?} where {canonical} is {written:?}"
                ));
            }
        }
    }
    assert!(checked > 100, "only {checked} spellings were sent");
    assert!(
        moved.is_empty(),
        "a spelling moves a tier:\n{}",
        moved.join("\n")
    );
}

/// SL-4: hiding the Dock while the menu bar icon is off turns the menu bar icon back on in the
/// same delivery, so the result and the history name both values; a call that hides both is
/// answered and neither moves.
#[tokio::test]
async fn one_of_the_menu_bar_and_the_dock_stays_on() {
    let (fx, windows) = window_fixture(true);
    let off_and_on = || {
        snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[
                ("general.menu_bar_icon", json!(false)),
                ("general.dock_icon", json!(true)),
            ],
        )
    };
    windows.accept(off_and_on()).unwrap();
    let chat = session();
    let since = fx.catalog.revision();
    let asks = [ask("general.dock_icon", json!("off"))];
    let (outcome, seen) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 2, |delta| {
            Reply::Apply(json!(delta.id != "general.menu_bar_icon"))
        }),
    );
    assert_eq!(outcome.applied.len(), 2, "{}", outcome.text);
    let mut delivered: Vec<(String, Option<Value>)> = seen
        .iter()
        .map(|(delta, _)| (delta.id.clone(), delta.value.clone()))
        .collect();
    delivered.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        delivered,
        [
            ("general.dock_icon".to_string(), Some(json!(false))),
            ("general.menu_bar_icon".to_string(), Some(json!(true))),
        ]
    );
    assert!(
        outcome
            .text
            .contains("Show in Dock: from on to off, applies now."),
        "{}",
        outcome.text
    );
    assert!(
        outcome.text.contains(
            "Show in menu bar: from off to on (turned back on: one of Show in menu bar and Show in \
             Dock stays on), applies now."
        ),
        "{}",
        outcome.text
    );
    let history = fx.host.history(&chat);
    assert!(
        history.contains("Show in Dock: from on to off"),
        "{history}"
    );
    assert!(
        history.contains("Show in menu bar: from off to on"),
        "{history}"
    );

    // Both at once: neither moves.
    windows.accept(off_and_on()).unwrap();
    let since = fx.catalog.revision();
    let outcome = fx
        .host
        .set(
            &chat,
            &[
                ask("general.dock_icon", json!(false)),
                ask("general.menu_bar_icon", json!(false)),
            ],
            NONE,
            None,
        )
        .await;
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert_eq!(
        outcome.text,
        "Show in menu bar and Show in Dock can't both be off: one of them stays on. \
         Nothing changed for either."
    );
    assert_eq!(fx.catalog.revision(), since);
}

/// SL-4: an Undo that would hide the last icon is refused, and nothing moves.
#[tokio::test]
async fn an_undo_never_hides_the_last_icon() {
    let (fx, windows) = window_fixture(true);
    let state = |menu_bar: bool, dock: bool| {
        snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[
                ("general.menu_bar_icon", json!(menu_bar)),
                ("general.dock_icon", json!(dock)),
            ],
        )
    };
    windows.accept(state(true, false)).unwrap();
    let chat = session();
    let since = fx.catalog.revision();
    let asks = [ask("general.dock_icon", json!(true))];
    let (outcome, _) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Apply(
            json!(false)
        )),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    let dock_on = outcome.applied[0].change_id.clone();

    // The menu bar icon goes off (the Dock is on, so nothing else moves) ...
    windows.accept(state(true, true)).unwrap();
    let since = fx.catalog.revision();
    let asks = [ask("general.menu_bar_icon", json!(false))];
    let (outcome, _) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_window(&fx.catalog, &windows, &chat, since, 1, |_| Reply::Apply(
            json!(true)
        )),
    );
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);

    // ... so undoing the Dock's change would leave neither.
    windows.accept(state(false, true)).unwrap();
    let since = fx.catalog.revision();
    let refused = fx
        .host
        .undo(&chat, &dock_on, UndoBy::Chat, None)
        .await
        .expect_err("the last icon stays on");
    assert_eq!(
        refused,
        "Show in menu bar and Show in Dock can't both be off: one of them stays on. Nothing \
         changed."
    );
    assert_eq!(fx.catalog.revision(), since);
}

/// A window holding `values` that applies the next `count` window deltas published after
/// `since` and reports what it then holds, as the app's windows do; returns the deltas in the
/// order they arrived.
async fn a_holding_window(
    catalog: &CatalogEvents,
    windows: &WindowChannel,
    mut since: u64,
    count: usize,
    values: &[(&str, Value)],
) -> Vec<SettingDelta> {
    let mut held: Vec<(String, Value)> = values
        .iter()
        .map(|(id, value)| (id.to_string(), value.clone()))
        .collect();
    let mut seen = Vec::new();
    while seen.len() < count {
        let delta = catalog
            .wait_for_change(since, std::time::Duration::from_secs(10))
            .await;
        since = delta.revision;
        for change in delta.changes {
            for setting in change.settings {
                if setting.owner == SettingOwner::Daemon {
                    continue;
                }
                let after = setting.value.clone().unwrap();
                let slot = held.iter_mut().find(|(id, _)| *id == setting.id).unwrap();
                let before = std::mem::replace(&mut slot.1, after.clone());
                let shown: Vec<(&str, Value)> = held
                    .iter()
                    .map(|(id, value)| (id.as_str(), value.clone()))
                    .collect();
                let mut state = snapshot("test-window", ClientSurface::Desktop, &shown);
                state.applied.push(AppliedChange {
                    change_id: setting.change_id.clone().unwrap(),
                    before,
                    after,
                });
                windows.accept(state).unwrap();
                seen.push(setting);
            }
        }
    }
    seen
}

/// P3FIX review: the menu bar icon a Dock hide turned back on goes with the hide. One Undo of the
/// hide reverts both, Dock first; the icon's own Undo, refused while it is the last one on, names
/// the hide's.
#[tokio::test]
async fn one_undo_reverts_the_hide_and_the_icon_it_turned_back_on() {
    const MENU_BAR: &str = "general.menu_bar_icon";
    const DOCK: &str = "general.dock_icon";
    let (fx, windows) = window_fixture(true);
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[(MENU_BAR, json!(false)), (DOCK, json!(true))],
        ))
        .unwrap();
    let chat = session();
    let since = fx.catalog.revision();
    let asks = [ask(DOCK, json!(false))];
    let (outcome, _) = tokio::join!(
        fx.host.set(&chat, &asks, NONE, None),
        a_holding_window(
            &fx.catalog,
            &windows,
            since,
            2,
            &[(MENU_BAR, json!(false)), (DOCK, json!(true))],
        ),
    );
    assert_eq!(outcome.applied.len(), 2, "{}", outcome.text);
    let made = |id: &str| {
        outcome
            .applied
            .iter()
            .find(|change| change.setting == id)
            .unwrap()
            .clone()
    };
    let (dock, menu_bar) = (made(DOCK), made(MENU_BAR));
    assert_eq!(menu_bar.follows.as_deref(), Some(dock.change_id.as_str()));
    assert_eq!(dock.follows, None);

    // Hiding the menu bar icon needs the Dock only on macOS, so only there is its own Undo
    // refused while the Dock is off.
    if cfg!(target_os = "macos") {
        let refused = fx
            .host
            .undo(&chat, &menu_bar.change_id, UndoBy::Chat, None)
            .await
            .expect_err("the last icon stays on");
        assert_eq!(
            refused,
            "Show in menu bar and Show in Dock can't both be off: one of them stays on. Undo \
             the change to Show in Dock instead; it reverts both. Nothing changed."
        );
    }

    let since = fx.catalog.revision();
    let (undone, seen) = tokio::join!(
        fx.host.undo(&chat, &dock.change_id, UndoBy::Chat, None),
        a_holding_window(
            &fx.catalog,
            &windows,
            since,
            2,
            &[(MENU_BAR, json!(true)), (DOCK, json!(false))],
        ),
    );
    let undone = undone.expect("the hide is undone");
    assert_eq!(
        undone.note,
        "Undone: Show in Dock is back to on, and Show in menu bar is back to off"
    );
    let order: Vec<(String, Option<Value>)> = seen
        .iter()
        .map(|delta| (delta.id.clone(), delta.value.clone()))
        .collect();
    assert_eq!(
        order,
        [
            (DOCK.to_string(), Some(json!(true))),
            (MENU_BAR.to_string(), Some(json!(false))),
        ]
    );
    // Newest first: the menu bar's reverse was journaled after the Dock's.
    let reverses: Vec<_> = fx
        .journal
        .made_by(&chat)
        .into_iter()
        .filter_map(|change| change.undoes)
        .collect();
    assert_eq!(
        reverses,
        [menu_bar.change_id.clone(), dock.change_id.clone()]
    );
    assert_eq!(
        fx.host
            .undo(&chat, &menu_bar.change_id, UndoBy::Chat, None)
            .await
            .expect_err("reverted with the hide"),
        crate::settings::journal::ALREADY_UNDONE
    );
}

/// P3FIX review: the icon a hide turns back on applies only with the hide. A hide this host
/// refuses (a locked Dock, here a lock no host may lift) turns nothing back on.
#[tokio::test]
async fn the_icon_turned_back_on_goes_with_the_hide() {
    let (fx, windows) = window_fixture(true);
    windows
        .accept(snapshot(
            "test-window",
            ClientSurface::Desktop,
            &[
                ("general.menu_bar_icon", json!(false)),
                ("general.dock_icon", json!(true)),
            ],
        ))
        .unwrap();
    let chat = session();
    let mut plans = vec![Planned {
        entry: registry().entry("general.dock_icon").unwrap(),
        key: None,
        from: json!(true),
        to: json!(false),
        decision: Decision {
            tier: Tier::Refused,
            reason: Some("Locked.".into()),
        },
        reset: false,
        removes_key: false,
        because: None,
    }];
    let mut lines = Vec::new();
    fx.host
        .keep_one_icon(&chat, &mut plans, NONE, &mut lines)
        .await;
    assert_eq!(plans.len(), 1, "a refused hide brings no companion");

    // A hide on a card takes its companion onto the same card.
    plans[0].decision = Decision {
        tier: Tier::Card,
        reason: None,
    };
    fx.host
        .keep_one_icon(&chat, &mut plans, NONE, &mut lines)
        .await;
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[1].entry.id, "general.menu_bar_icon");
    assert_eq!(plans[1].decision.tier, Tier::Card);
}
