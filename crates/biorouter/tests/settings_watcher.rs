//! Hand edits reach open windows (agent-settings design, "Hand edits").
//!
//! The daemon's config watcher stats `config.yaml` every two seconds. When the file moves under
//! it, each registry setting whose stored value moved is announced as a daemon-owned
//! `SettingDelta`, so a `biorouter configure` run or a hand edit shows in an open Settings page.
//! A change a chat makes through the settings host is announced once, by the host, with its
//! change id: the host updates the watcher's snapshot in the step it writes, so the watcher has
//! nothing left to find.
//!
//! Its own binary with `BIOROUTER_PATH_ROOT` on a temp tree: it writes `config.yaml`, and runs
//! the real watcher against the process-global catalog.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use biorouter::catalog::{
    spawn_config_watcher, CatalogChangeReason, CatalogChanged, CatalogEvents, SettingOwner,
};
use biorouter::settings::host::{ChangeAsked, SettingsHost};
use serde_json::json;

fn sandbox() -> std::path::PathBuf {
    static ROOT: OnceLock<tempfile::TempDir> = OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = tempfile::tempdir().expect("a temp dir");
        std::env::set_var("BIOROUTER_PATH_ROOT", dir.path());
        std::env::set_var("BIOROUTER_DISABLE_KEYRING", "true");
        for sub in ["config", "data", "state"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("a sandbox tree");
        }
        std::fs::write(dir.path().join("config/config.yaml"), "{}\n").expect("a config file");
        std::fs::write(dir.path().join("config/secrets.yaml"), "{}\n").expect("a secrets file");
        dir
    })
    .path()
    .join("config/config.yaml")
}

/// Every change published after `since` that names `id`, waiting up to `within` for the first.
async fn changes_naming(id: &str, since: u64, within: Duration) -> Vec<CatalogChanged> {
    let deadline = Instant::now() + within;
    loop {
        let found: Vec<CatalogChanged> = CatalogEvents::global()
            .since(since)
            .changes
            .into_iter()
            .filter(|change| change.settings.iter().any(|delta| delta.id == id))
            .collect();
        let left = deadline.saturating_duration_since(Instant::now());
        if !found.is_empty() || left.is_zero() {
            return found;
        }
        let revision = CatalogEvents::global().revision();
        CatalogEvents::global()
            .wait_for_change(revision, left.min(Duration::from_millis(500)))
            .await;
    }
}

/// ⚠ A current-thread runtime, and the hand edit written before this test first yields, so the
/// watcher's task cannot have run when the file moves: every time, the order a loaded machine
/// produces only now and then. A baseline taken inside the task read the edit as the state the
/// daemon started with and never announced it (PR #695, run 48351512137, where this test
/// slept 500 ms for the task to start and that was not enough). `spawn_config_watcher` takes
/// the baseline before it returns, so the edit lands after it.
#[tokio::test(flavor = "current_thread")]
async fn a_hand_edit_is_announced_and_a_chat_change_is_announced_once() {
    let path = sandbox();
    spawn_config_watcher();

    // A hand edit: another process writes the file.
    let since = CatalogEvents::global().revision();
    std::fs::write(&path, "BIOROUTER_MAX_TURNS: 40\n").unwrap();
    let found = changes_naming("approvals.max_turns", since, Duration::from_secs(10)).await;
    assert_eq!(
        found.len(),
        1,
        "the hand edit was not announced once: {found:?}"
    );
    assert_eq!(found[0].reason, CatalogChangeReason::Import);
    let delta = &found[0].settings[0];
    assert_eq!(delta.owner, SettingOwner::Daemon);
    assert_eq!(
        delta.value, None,
        "a daemon-owned delta never carries its value"
    );
    assert_eq!(delta.change_id, None);

    // A chat's change through the host: one event, with its change id, and the watcher, which
    // sees the file move, finds nothing left to announce. (Here the watcher can look only once
    // the host has written and recorded; a look between the two, which the daemon's threads
    // allow, is `catalog`'s `a_look_and_a_settings_write_never_interleave`.)
    let since = CatalogEvents::global().revision();
    let outcome = SettingsHost::core()
        .set(
            "settings-watcher-chat",
            &[ChangeAsked {
                id: "approvals.max_turns".to_string(),
                value: json!(25),
            }],
            &|_| false,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    // Two watch intervals and a margin.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let found = changes_naming("approvals.max_turns", since, Duration::ZERO).await;
    assert_eq!(
        found.len(),
        1,
        "a chat's change was announced more than once: {found:?}"
    );
    assert_eq!(found[0].reason, CatalogChangeReason::Settings);
    assert_eq!(
        found[0].settings[0].change_id.as_deref(),
        Some(outcome.applied[0].change_id.as_str())
    );
}
