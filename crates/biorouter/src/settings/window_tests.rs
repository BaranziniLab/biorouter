//! The window channel on its own: delivery, answers, skips, snapshots and what a report may
//! name.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::settings::appliers;

fn channel() -> (Arc<CatalogEvents>, WindowChannel) {
    let catalog = Arc::new(CatalogEvents::default());
    let channel = WindowChannel::new(catalog.clone());
    (catalog, channel)
}

fn entry(id: &str) -> &'static Entry {
    registry().entry(id).unwrap()
}

fn report(client: &str) -> ClientState {
    ClientState {
        client_id: client.into(),
        surface: ClientSurface::Desktop,
        applied: Vec::new(),
        skipped: Vec::new(),
        snapshot: BTreeMap::new(),
    }
}

fn with_snapshot(client: &str, values: &[(&str, Value)]) -> ClientState {
    let mut state = report(client);
    state.snapshot = values
        .iter()
        .map(|(id, value)| (id.to_string(), value.clone()))
        .collect();
    state
}

fn applied(client: &str, change_id: &str, before: Value, after: Value) -> ClientState {
    let mut state = report(client);
    state.applied.push(AppliedChange {
        change_id: change_id.into(),
        before,
        after,
    });
    state
}

fn skipped(client: &str, change_id: &str, reason: SkipReason, now: Option<Value>) -> ClientState {
    let mut state = report(client);
    state.skipped.push(SkippedChange {
        change_id: change_id.into(),
        reason,
        now,
    });
    state
}

/// The settings deltas published after `since`, once there are some.
async fn published(catalog: &CatalogEvents, since: u64) -> Vec<SettingDelta> {
    let delta = catalog
        .wait_for_change(since, Duration::from_secs(10))
        .await;
    delta
        .changes
        .into_iter()
        .flat_map(|change| change.settings)
        .collect()
}

/// A window-owned change goes out with its value, group, change id and an expiry four seconds
/// ahead, and the first window that applied it answers, with its `before`; a second ack is
/// ignored.
#[tokio::test]
async fn delivery_resolves_on_the_first_ack_and_ignores_a_second() {
    let (catalog, channel) = channel();
    let since = catalog.revision();
    let delta = window_delta(entry("appearance.theme"), json!("dark"), None, None).unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        let deltas = published(&catalog, since).await;
        assert_eq!(deltas.len(), 1);
        let sent = &deltas[0];
        assert_eq!(sent.owner, SettingOwner::AppWindow);
        assert_eq!(sent.group.as_deref(), Some("appearance"));
        assert_eq!(sent.value, Some(json!("dark")));
        assert_eq!(sent.session_id, None);
        let expires = sent.expires_at_ms.unwrap();
        let now = server_now_ms();
        assert!(expires > now && expires <= now + 4_000, "{expires} {now}");
        channel
            .accept(applied(
                "window-one",
                &change_id,
                json!("light"),
                json!("dark"),
            ))
            .unwrap();
        channel
            .accept(applied(
                "window-two",
                &change_id,
                json!("system"),
                json!("dark"),
            ))
            .unwrap();
    };
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta.clone()], None), windows);
    assert_eq!(
        answers,
        vec![(
            change_id.clone(),
            WindowAnswer::Applied {
                before: json!("light"),
                after: json!("dark")
            }
        )]
    );
    // Finished: a late ack and `chat_of` find nothing.
    channel
        .accept(applied(
            "window-one",
            &change_id,
            json!("dark"),
            json!("dark"),
        ))
        .unwrap();
    assert_eq!(channel.chat_of(&change_id), None);
}

/// An ack that names a change the channel never issued, or one whose `after` is not the value
/// asked for, resolves nothing; with no other answer the change waits out and answers that no
/// window answered.
#[tokio::test(start_paused = true)]
async fn an_unknown_or_wrong_ack_resolves_nothing_and_the_wait_ends_no_window() {
    let (catalog, channel) = channel();
    let since = catalog.revision();
    let delta = window_delta(entry("layout.sidebar_width"), json!(300), None, None).unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        channel
            .accept(applied(
                "window-one",
                "c00000000000000000000000000000000",
                json!(288),
                json!(300),
            ))
            .unwrap();
        channel
            .accept(applied("window-one", &change_id, json!(288), json!(299)))
            .unwrap();
        // Before a value the entry cannot hold is not an answer either.
        channel
            .accept(applied("window-one", &change_id, json!("wide"), json!(300)))
            .unwrap();
    };
    let started = tokio::time::Instant::now();
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(answers, vec![(change_id, WindowAnswer::NoWindow)]);
    assert_eq!(started.elapsed(), WAIT);
}

/// A skip answers a change only once every open window has spoken: a window without the chat
/// open does not speak for one that has it.
#[tokio::test]
async fn a_skip_answers_once_every_open_window_answered() {
    let (catalog, channel) = channel();
    channel
        .accept(with_snapshot(
            "window-one",
            &[("appearance.theme", json!("light"))],
        ))
        .unwrap();
    channel
        .accept(with_snapshot(
            "window-two",
            &[("appearance.theme", json!("light"))],
        ))
        .unwrap();

    // One window lacks the chat, the other applies: the apply answers.
    let since = catalog.revision();
    let delta = window_delta(
        entry("this_chat.effort"),
        json!("deep"),
        None,
        Some("chat-a"),
    )
    .unwrap();
    assert_eq!(delta.session_id.as_deref(), Some("chat-a"));
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        assert_eq!(channel.chat_of(&change_id).as_deref(), Some("chat-a"));
        channel
            .accept(skipped(
                "window-one",
                &change_id,
                SkipReason::ChatNotOpen,
                None,
            ))
            .unwrap();
        assert_eq!(channel.chat_of(&change_id).as_deref(), Some("chat-a"));
        channel
            .accept(applied(
                "window-two",
                &change_id,
                json!("normal"),
                json!("deep"),
            ))
            .unwrap();
    };
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert!(
        matches!(answers[0].1, WindowAnswer::Applied { .. }),
        "{answers:?}"
    );

    // Neither has the chat open: answered as soon as both said so, not after five seconds.
    let since = catalog.revision();
    let delta = window_delta(
        entry("this_chat.effort"),
        json!("deep"),
        None,
        Some("chat-b"),
    )
    .unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        for client in ["window-one", "window-two"] {
            channel
                .accept(skipped(client, &change_id, SkipReason::ChatNotOpen, None))
                .unwrap();
        }
    };
    let started = std::time::Instant::now();
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(answers[0].1, WindowAnswer::ChatNotOpen);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        answer_text(entry("this_chat.effort"), &WindowAnswer::ChatNotOpen).unwrap(),
        "Open this chat to change its effort; nothing changed."
    );
}

/// A window that already holds the value answers it: alone, at once rather than after the
/// five-second wait; beside a window without the chat open, for the chat; and never ahead of a
/// window that applied it.
#[tokio::test]
async fn a_window_that_already_holds_the_value_answers_it() {
    let (catalog, channel) = channel();
    channel
        .accept(with_snapshot(
            "window-one",
            &[("appearance.theme", json!("light"))],
        ))
        .unwrap();

    // The only window already shows dark (its snapshot was older than the person's click).
    let since = catalog.revision();
    let delta = window_delta(entry("appearance.theme"), json!("dark"), None, None).unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        channel
            .accept(skipped("window-one", &change_id, SkipReason::Already, None))
            .unwrap();
    };
    let started = std::time::Instant::now();
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(
        answers,
        vec![(
            change_id,
            WindowAnswer::Already {
                value: json!("dark")
            }
        )]
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        answer_text(entry("appearance.theme"), &answers[0].1).unwrap(),
        "It is already Dark; nothing changed."
    );

    // A chat's effort: the window with the chat open holds it, the other lacks the chat.
    channel
        .accept(with_snapshot(
            "window-two",
            &[("appearance.theme", json!("dark"))],
        ))
        .unwrap();
    let since = catalog.revision();
    let delta = window_delta(
        entry("this_chat.effort"),
        json!("deep"),
        None,
        Some("chat-a"),
    )
    .unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        channel
            .accept(skipped(
                "window-one",
                &change_id,
                SkipReason::ChatNotOpen,
                None,
            ))
            .unwrap();
        channel
            .accept(skipped("window-two", &change_id, SkipReason::Already, None))
            .unwrap();
    };
    let started = std::time::Instant::now();
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(
        answers[0].1,
        WindowAnswer::Already {
            value: json!("deep")
        }
    );
    assert!(started.elapsed() < Duration::from_secs(2));

    // One window already shows it because another just wrote it: the writer still answers.
    let since = catalog.revision();
    let delta = window_delta(entry("display.show_costs"), json!(false), None, None).unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        channel
            .accept(skipped("window-one", &change_id, SkipReason::Already, None))
            .unwrap();
        channel
            .accept(applied("window-two", &change_id, json!(true), json!(false)))
            .unwrap();
    };
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(
        answers[0].1,
        WindowAnswer::Applied {
            before: json!(true),
            after: json!(false)
        }
    );
}

/// A window's skip reads like a daemon store's refusal: a moved value and an unmoved one use
/// `appliers::moved` and `appliers::unmoved`.
#[tokio::test]
async fn skipped_reasons_read_like_a_daemon_store() {
    let (catalog, channel) = channel();
    let palette = entry("appearance.palette");
    for (reason, now, expected) in [
        (
            SkipReason::Moved,
            Some(json!("roche-limit")),
            appliers::moved(palette, &json!("roche-limit")),
        ),
        (SkipReason::Unmoved, None, appliers::unmoved(palette)),
        (SkipReason::Refused, None, WINDOW_REFUSED.to_string()),
    ] {
        let since = catalog.revision();
        let delta =
            window_delta(palette, json!("alma-mater"), Some(json!("parchment")), None).unwrap();
        assert_eq!(delta.expected_before, Some(json!("parchment")));
        let change_id = delta.change_id.clone().unwrap();
        let windows = async {
            published(&catalog, since).await;
            channel
                .accept(skipped("window-one", &change_id, reason, now.clone()))
                .unwrap();
        };
        let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
        assert_eq!(answer_text(palette, &answers[0].1).unwrap(), expected);
    }
    assert_eq!(
        answer_text(palette, &WindowAnswer::NoWindow).unwrap(),
        NO_WINDOW
    );
}

/// Stop before any window answered says so; nothing waits on afterwards.
#[tokio::test]
async fn stop_ends_the_wait() {
    let (_catalog, channel) = channel();
    let delta = window_delta(entry("display.show_costs"), json!(false), None, None).unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let answers = channel.deliver(vec![delta], Some(&cancel)).await;
    assert_eq!(
        answers,
        vec![(change_id.clone(), WindowAnswer::Refused(STOPPED.into()))]
    );
    assert_eq!(channel.chat_of(&change_id), None);
}

/// A delta the channel cannot issue (no change id, a daemon-owned setting, a chat-scoped one
/// with no chat) answers at once and is not published.
#[tokio::test]
async fn a_delta_no_window_owns_is_refused_unpublished() {
    let (catalog, channel) = channel();
    let since = catalog.revision();
    let mut no_id = window_delta(entry("appearance.theme"), json!("dark"), None, None).unwrap();
    no_id.change_id = None;
    let daemon = SettingDelta::daemon("approvals.max_turns", Some(new_change_id()));
    let mut no_chat =
        window_delta(entry("this_chat.effort"), json!("deep"), None, Some("chat")).unwrap();
    no_chat.session_id = None;
    let answers = channel.deliver(vec![no_id, daemon, no_chat], None).await;
    assert_eq!(answers.len(), 3);
    assert!(answers
        .iter()
        .all(|(_, answer)| *answer == WindowAnswer::Refused(WINDOW_REFUSED.into())));
    assert_eq!(catalog.revision(), since);
    assert!(window_delta(entry("approvals.max_turns"), json!(3), None, None).is_none());
}

/// `value` answers from the freshest snapshot within a minute, with its age; after a minute of
/// silence there is no window.
#[tokio::test(start_paused = true)]
async fn value_answers_from_the_freshest_snapshot_with_its_age() {
    let (_catalog, channel) = channel();
    assert!(!channel.has_fresh_window());
    assert_eq!(channel.value("appearance.theme"), None);
    channel
        .accept(with_snapshot(
            "window-one",
            &[("appearance.theme", json!("dark"))],
        ))
        .unwrap();
    tokio::time::advance(Duration::from_secs(10)).await;
    assert_eq!(
        channel.value("appearance.theme"),
        Some((json!("dark"), Duration::from_secs(10)))
    );
    channel
        .accept(with_snapshot(
            "window-two",
            &[
                ("appearance.theme", json!("light")),
                // A value the entry cannot hold is dropped, not stored.
                ("layout.sidebar_width", json!(9_000)),
            ],
        ))
        .unwrap();
    assert_eq!(
        channel.value("appearance.theme"),
        Some((json!("light"), Duration::ZERO))
    );
    assert_eq!(channel.value("layout.sidebar_width"), None);
    tokio::time::advance(FRESH + Duration::from_secs(1)).await;
    assert!(!channel.has_fresh_window());
    assert_eq!(channel.value("appearance.theme"), None);
}

/// A report may not name a sensitive value, a setting only the person changes, a held one, a
/// chat's own, an unknown id, or carry a malformed client id; the whole report is refused.
#[test]
fn a_report_naming_what_a_window_may_not_report_is_refused() {
    let (_catalog, channel) = channel();
    for id in [
        "general.external_server_url",
        "general.external_server_secret",
        "general.external_server_user_action",
        "general.external_server",
        "display.tool_call_details",
        "this_chat.effort",
        "approvals.max_turns",
        "no.such_setting",
    ] {
        assert_eq!(
            channel.accept(with_snapshot("window-one", &[(id, json!(true))])),
            Err("A client snapshot names a setting a window may not report."),
            "{id}"
        );
        assert!(!reportable_id(id), "{id}");
    }
    assert!(!channel.has_fresh_window());
    for client in ["short", "has space in it", &"x".repeat(65)] {
        assert!(channel.accept(report(client)).is_err(), "{client}");
    }
    let mut big = report("window-one");
    big.applied = (0..33)
        .map(|_| AppliedChange {
            change_id: new_change_id(),
            before: Value::Null,
            after: Value::Null,
        })
        .collect();
    assert_eq!(channel.accept(big), Err("That report is too large."));
}

fn reportable_id(id: &str) -> bool {
    registry().entry(id).is_some_and(reportable)
}

/// Every reportable entry a window may name is window-owned or main-owned, and the generated
/// snapshot of the renderer can carry each of them.
#[test]
fn reportable_entries_are_the_window_and_main_values() {
    let ids: Vec<&str> = registry()
        .settings
        .iter()
        .filter(|entry| reportable(entry))
        .map(|entry| entry.id.as_str())
        .collect();
    assert!(ids.contains(&"appearance.theme"));
    assert!(ids.contains(&"general.menu_bar_icon"));
    assert!(!ids.contains(&"this_chat.effort"));
    assert!(!ids
        .iter()
        .any(|id| id.starts_with("general.external_server")));
}

/// A browser page has no main process: its snapshot's main values are dropped and its ack of a
/// main-owned change counts for nothing.
#[tokio::test(start_paused = true)]
async fn a_served_page_cannot_speak_for_main() {
    let (catalog, channel) = channel();
    let mut state = with_snapshot(
        "served-page",
        &[
            ("general.menu_bar_icon", json!(true)),
            ("appearance.theme", json!("dark")),
        ],
    );
    state.surface = ClientSurface::Served;
    channel.accept(state).unwrap();
    assert_eq!(channel.value("general.menu_bar_icon"), None);
    assert_eq!(
        channel.value("appearance.theme").map(|(value, _)| value),
        Some(json!("dark"))
    );

    let since = catalog.revision();
    let delta = window_delta(entry("general.prevent_sleep"), json!(true), None, None).unwrap();
    assert_eq!(delta.owner, SettingOwner::Main);
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        let mut ack = applied("served-page", &change_id, json!(false), json!(true));
        ack.surface = ClientSurface::Served;
        channel.accept(ack).unwrap();
    };
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(answers[0].1, WindowAnswer::NoWindow);
}

/// A moved value of `null` (the window holds the setting unset) is a value, kept apart from an
/// absent `now`: it parses as `Some(null)` and answers as moved, not as a refusal (S4 review).
#[tokio::test]
async fn a_moved_value_of_null_reads_as_moved() {
    let parsed: SkippedChange = serde_json::from_value(json!({
        "changeId": "c0", "reason": "moved", "now": null
    }))
    .unwrap();
    assert_eq!(parsed.now, Some(Value::Null));
    let absent: SkippedChange =
        serde_json::from_value(json!({"changeId": "c0", "reason": "moved"})).unwrap();
    assert_eq!(absent.now, None);

    let (catalog, channel) = channel();
    let palette = entry("appearance.palette");
    let since = catalog.revision();
    let delta = window_delta(palette, json!("alma-mater"), Some(json!("parchment")), None).unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        let report: ClientState = serde_json::from_value(json!({
            "clientId": "window-one",
            "surface": "desktop",
            "skipped": [{"changeId": change_id, "reason": "moved", "now": null}],
        }))
        .unwrap();
        channel.accept(report).unwrap();
    };
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(answers[0].1, WindowAnswer::Moved { now: Value::Null });
    assert_eq!(
        answer_text(palette, &answers[0].1).unwrap(),
        appliers::moved(palette, &Value::Null)
    );
}

/// A window whose answer the route dropped (it does not reach the change's chat) is not waited
/// on: the window that does reach the chat decides the change at once, well before the
/// deadline (S4 review).
#[tokio::test]
async fn a_window_excused_from_a_chat_is_not_waited_on() {
    let catalog = Arc::new(CatalogEvents::default());
    let channel = WindowChannel::with_timing(
        catalog.clone(),
        Timing {
            wait: Duration::from_secs(30),
            ..Timing::default()
        },
    );
    // Two windows are open.
    channel.accept(with_snapshot("window-one", &[])).unwrap();
    channel.accept(with_snapshot("window-two", &[])).unwrap();
    let since = catalog.revision();
    let delta = window_delta(
        entry("this_chat.effort"),
        json!("deep"),
        None,
        Some("chat-a"),
    )
    .unwrap();
    let change_id = delta.change_id.clone().unwrap();
    let windows = async {
        published(&catalog, since).await;
        // Window one cannot reach chat-a: the route dropped its answer and excuses it.
        channel
            .accept_excusing(report("window-one"), std::slice::from_ref(&change_id))
            .unwrap();
        channel
            .accept(skipped(
                "window-two",
                &change_id,
                SkipReason::ChatNotOpen,
                None,
            ))
            .unwrap();
    };
    let started = std::time::Instant::now();
    let (answers, ()) = tokio::join!(channel.deliver(vec![delta], None), windows);
    assert_eq!(answers[0].1, WindowAnswer::ChatNotOpen);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}
