//! The person's lasting choice, and the marks beside it, as separate processes see them: two
//! [`StayConnected`] on one folder hold their own copies and their own handles on the lock.

use super::stay_connected::*;
use super::{devices::DeviceWatch, ClusterMode, Connection, CrewManager, Registry};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const VERIFIED: &str = "41414141-4141-4141-8141-414141414141";
const MEMBER: &str = "42424242-4242-4242-8242-424242424242";
const NEVER_VERIFIED: &str = "43434343-4343-4343-8343-434343434343";

fn connection(id: &str, node_id: Option<&str>) -> Connection {
    Connection {
        id: id.into(),
        node_id: node_id.map(str::to_owned),
        name: format!("connection {id}"),
        ssh_target: "crew@example.invalid".into(),
        port: None,
        identity_file: None,
        proxy_jump: None,
        socket_path: "/tmp/stay-connected.sock".into(),
        owner_uid: 10001,
        workspace_id: id.into(),
        workspace_public_key: "11".repeat(32),
        remote_root: None,
        remote_execution: false,
        remote_access: Default::default(),
        cluster_connection_id: format!("cluster-{id}"),
        mode: ClusterMode::Public,
        institution_id: None,
        policy_epoch: 1,
        status: "disconnected".into(),
        last_error: None,
        device_id: "22".repeat(32),
        public_key: "33".repeat(32),
    }
}

/// A profile an earlier Biorouter saved: one connection this computer verified, one of those
/// that also answered it as a member, and one that never connected.
fn older_profile() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry {
        connections: vec![
            connection(VERIFIED, Some("7e")),
            connection(MEMBER, Some("7f")),
            connection(NEVER_VERIFIED, None),
        ],
        seen_devices: [(MEMBER.to_owned(), DeviceWatch::default())].into(),
        ..Registry::default()
    };
    CrewManager::new(dir.path().to_path_buf())
        .unwrap()
        .persist(&registry)
        .unwrap();
    dir
}

fn open(dir: &TempDir) -> StayConnected {
    StayConnected::new(dir.path().to_path_buf())
}

/// The file as it is on disk.
fn on_disk(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(dir.join(FILE)).unwrap()).unwrap()
}

#[test]
fn an_upgraded_profile_wants_only_verified_connections() {
    let profile = older_profile();
    let store = open(&profile);
    store.upgrade().unwrap();
    let saved = store.read();
    assert!(saved.wants(VERIFIED));
    assert!(saved.wants(MEMBER));
    assert!(!saved.wants(NEVER_VERIFIED));
    // Only the connection that saw its workspace's devices has answered as a member.
    assert!(!saved.connections[VERIFIED].member);
    assert!(saved.connections[MEMBER].member);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in [FILE, "stay-connected.lock"] {
            let mode = fs::metadata(profile.path().join(name)).unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o600, "{name}");
        }
    }

    // Once only: a Disconnect made since is not undone by another upgrade.
    store.choose(VERIFIED, Change::Unwant).unwrap();
    let next = open(&profile);
    next.upgrade().unwrap();
    assert!(!next.read().wants(VERIFIED));
    assert!(next.read().wants(MEMBER));
}

/// The terminal can be the first to write the file, before any service has started.
#[test]
fn the_first_choice_upgrades_the_other_connections_too() {
    let profile = older_profile();
    open(&profile).choose(MEMBER, Change::Unwant).unwrap();
    let saved = open(&profile).read();
    assert!(!saved.wants(MEMBER));
    assert!(saved.wants(VERIFIED));
    assert!(!saved.wants(NEVER_VERIFIED));
}

#[test]
fn a_connection_without_an_entry_is_not_wanted() {
    let profile = older_profile();
    let store = open(&profile);
    store.upgrade().unwrap();
    // An older Biorouter saves a verified connection later on, and records no choice for it.
    const LATER: &str = "44444444-4444-4444-8444-444444444444";
    let manager = CrewManager::new(profile.path().to_path_buf()).unwrap();
    let mut registry: Registry =
        serde_json::from_slice(&fs::read(profile.path().join("connections.json")).unwrap())
            .unwrap();
    registry.connections.push(connection(LATER, Some("80")));
    manager.persist(&registry).unwrap();
    for store in [&store, &open(&profile)] {
        store.upgrade().unwrap();
        assert!(!store.read().wants(LATER));
        assert!(store.read().wants(VERIFIED));
    }
    store.choose(LATER, Change::Want).unwrap();
    assert!(open(&profile).read().wants(LATER));
}

/// Not JSON, and a file of a later version, which may say what this build cannot read.
const UNREADABLE: [&[u8]; 2] = [
    b"{\"version\": 1, \"connections\": {",
    br#"{"version": 2, "connections": {"41414141-4141-4141-8141-414141414141": {"wanted": true}}}"#,
];

/// The copies kept of a choice file that could not be read.
fn set_aside(profile: &Path) -> Vec<Vec<u8>> {
    fs::read_dir(profile)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().contains("json.unreadable-"))
        .map(|path| fs::read(path).unwrap())
        .collect()
}

#[test]
fn an_unreadable_choice_file_dials_nobody() {
    for bytes in UNREADABLE {
        let profile = older_profile();
        fs::write(profile.path().join(FILE), bytes).unwrap();
        let store = open(&profile);
        assert!(store.upgrade().is_err());
        assert!(store.change(|_| ()).is_err(), "no dial can be recorded");
        assert!(store.read().connections.is_empty());
        // Only the person's own word on a connection replaces it.
        assert!(store.choose(MEMBER, Change::Member).is_err());
        assert_eq!(fs::read(profile.path().join(FILE)).unwrap(), bytes);

        // The person's Connect starts a new file: that one is wanted and no other is.
        let store = open(&profile);
        store.choose(VERIFIED, Change::Want).unwrap();
        for store in [&store, &open(&profile)] {
            assert!(store.read().wants(VERIFIED));
            assert!(!store.read().wants(MEMBER));
            assert!(!store.read().wants(NEVER_VERIFIED));
        }
        assert_eq!(
            on_disk(profile.path())["connections"][MEMBER]["wanted"],
            false
        );
        // What could not be read is still there for whoever can.
        assert_eq!(set_aside(profile.path()), [bytes]);
    }
}

/// The file wants nobody as it is, so nothing connects again by itself, and "it may connect
/// again when Biorouter restarts" would be wrong.
#[test]
fn a_disconnect_beside_an_unreadable_choice_file_is_saved() {
    for bytes in UNREADABLE {
        let profile = older_profile();
        fs::write(profile.path().join(FILE), bytes).unwrap();
        let store = open(&profile);
        store.choose(MEMBER, Change::Unwant).unwrap();
        assert!(!store.has_unsaved());
        let connections = on_disk(profile.path())["connections"].clone();
        for id in [MEMBER, VERIFIED, NEVER_VERIFIED] {
            assert!(!open(&profile).read().wants(id));
            assert_eq!(connections[id]["wanted"], false);
        }
        assert_eq!(set_aside(profile.path()), [bytes]);
    }
}

#[tokio::test]
async fn an_older_program_saving_the_registry_keeps_every_choice() {
    let profile = older_profile();
    let store = open(&profile);
    store.choose(VERIFIED, Change::Unwant).unwrap();
    store.choose(NEVER_VERIFIED, Change::Want).unwrap();
    let before = on_disk(profile.path());
    // Any save of `connections.json`: nothing there names the choices, as in an older version.
    CrewManager::new(profile.path().to_path_buf())
        .unwrap()
        .update_registry(|registry| {
            registry.connections[0].name = "renamed by an older Biorouter".into();
            Ok(())
        })
        .await
        .unwrap();
    let registry = fs::read_to_string(profile.path().join("connections.json")).unwrap();
    assert!(registry.contains("renamed by an older Biorouter"));
    assert!(!registry.contains("wanted"));
    assert_eq!(on_disk(profile.path()), before);
    let saved = open(&profile).read();
    assert!(!saved.wants(VERIFIED));
    assert!(saved.wants(MEMBER));
    assert!(saved.wants(NEVER_VERIFIED));
}

#[test]
fn a_choice_in_one_process_is_seen_by_the_other() {
    let profile = older_profile();
    let (here, there) = (open(&profile), open(&profile));
    here.upgrade().unwrap();
    assert!(there.read().wants(VERIFIED));
    here.choose(VERIFIED, Change::Unwant).unwrap();
    assert!(!there.read().wants(VERIFIED));
    // Neither writes the other's change away.
    let end = |saved: &mut Saved| {
        let choice = saved.connections.get_mut(MEMBER).unwrap();
        assert!(choice.member);
        choice.end(Ended::Membership);
    };
    there.change(end).unwrap();
    let saved = here.read();
    assert!(!saved.wants(VERIFIED));
    assert!(!saved.wants(MEMBER));
    assert_eq!(saved.connections[MEMBER].ended, Some(Ended::Membership));
    // What it was accepted for before says nothing about a membership that ended.
    there.choose(MEMBER, Change::Member).unwrap();
    assert!(!here.read().was_member(MEMBER));
    // The person's own Connect is what brings an ended one back.
    here.choose(MEMBER, Change::Want).unwrap();
    assert!(there.read().wants(MEMBER));
    assert_eq!(there.read().connections[MEMBER].ended, None);
    here.choose(NEVER_VERIFIED, Change::Member).unwrap();
    let saved = there.read();
    assert!(saved.was_member(NEVER_VERIFIED));
    assert!(
        !saved.wants(NEVER_VERIFIED),
        "only the person's own action makes it so"
    );
    // Nothing is kept about a connection that is gone.
    here.choose("removed", Change::Member).unwrap();
    assert!(!there.read().connections.contains_key("removed"));
}

#[test]
fn a_removed_connection_loses_its_entry_only_once_the_registry_let_it_go() {
    let profile = older_profile();
    let store = open(&profile);
    // The removal could not be saved: the connection is still there, and stays off.
    store.choose(VERIFIED, Change::Forget).unwrap();
    assert_eq!(
        on_disk(profile.path())["connections"][VERIFIED]["wanted"],
        false
    );
    CrewManager::new(profile.path().to_path_buf())
        .unwrap()
        .persist(&Registry {
            connections: vec![connection(MEMBER, Some("7f"))],
            ..Registry::default()
        })
        .unwrap();
    store.choose(VERIFIED, Change::Forget).unwrap();
    assert!(on_disk(profile.path())["connections"][VERIFIED].is_null());
    assert!(store.read().wants(MEMBER));
}

/// A choice that cannot be saved still holds in this process, and is saved as soon as it can be.
#[test]
fn an_unsaved_choice_holds_here_and_is_saved_later() {
    let profile = older_profile();
    let store = open(&profile);
    store.upgrade().unwrap();
    // Another Biorouter process holds the lock for longer than this one waits.
    let held = fs::OpenOptions::new()
        .write(true)
        .open(profile.path().join("stay-connected.lock"))
        .unwrap();
    held.lock().unwrap();
    let began = std::time::Instant::now();
    assert!(store.choose(VERIFIED, Change::Unwant).is_err());
    assert!(began.elapsed() >= std::time::Duration::from_secs(2));
    assert!(!store.read().wants(VERIFIED));
    assert!(open(&profile).read().wants(VERIFIED));
    drop(held);
    assert!(store.has_unsaved());
    store.change(|_| ()).unwrap();
    assert!(!store.has_unsaved());
    assert!(!open(&profile).read().wants(VERIFIED));
    // Saved once: a later choice made elsewhere is not overwritten by the old one.
    open(&profile).choose(VERIFIED, Change::Want).unwrap();
    store.change(|_| ()).unwrap();
    assert!(store.read().wants(VERIFIED));
}

/// A clock that was set back leaves times in the file that are still to come. They keep nobody
/// from choosing.
#[test]
fn a_choice_with_a_time_ahead_of_the_clock_overtakes_nothing() {
    let profile = older_profile();
    let choices = open(&profile);
    let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    choices.choose_as_of(VERIFIED, Change::Want, ahead).unwrap();
    choices.choose(VERIFIED, Change::Unwant).unwrap();
    assert!(!open(&profile).read().wants(VERIFIED));
}

/// An old choice that could not be saved does not bring back a connection that was removed
/// since, in another process.
#[test]
fn an_unsaved_choice_never_brings_a_removed_connection_back() {
    let profile = older_profile();
    let (here, there) = (open(&profile), open(&profile));
    here.upgrade().unwrap();
    let lock = profile.path().join("stay-connected.lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    here.choose(VERIFIED, Change::Want).unwrap_err();
    fs::remove_dir(&lock).unwrap();
    CrewManager::new(profile.path().to_path_buf())
        .unwrap()
        .persist(&Registry::default())
        .unwrap();
    there.choose(VERIFIED, Change::Forget).unwrap();
    assert!(!here.read().wants(VERIFIED));
    here.change(|_| ()).unwrap();
    assert!(!open(&profile).read().connections.contains_key(VERIFIED));
}

/// Of two choices the later one holds, also when the earlier one is the one saved last.
#[test]
fn an_old_unsaved_choice_never_undoes_a_later_one() {
    let profile = older_profile();
    let (here, there) = (open(&profile), open(&profile));
    here.upgrade().unwrap();
    // A folder where the lock file goes: nothing can be saved.
    let lock = profile.path().join("stay-connected.lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    here.choose(VERIFIED, Change::Want).unwrap_err();
    here.choose(MEMBER, Change::Unwant).unwrap_err();
    here.choose(NEVER_VERIFIED, Change::Want).unwrap_err();
    let saved = here.read();
    assert!(saved.wants(VERIFIED) && !saved.wants(MEMBER) && saved.wants(NEVER_VERIFIED));

    // The person changes their mind in another process, which can save again.
    fs::remove_dir(&lock).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    there.choose(VERIFIED, Change::Unwant).unwrap();
    there.choose(MEMBER, Change::Want).unwrap();
    // A workspace that let this account go later than the Connect did so for good.
    let ended = |saved: &mut Saved| {
        let choice = saved.connections.get_mut(NEVER_VERIFIED).unwrap();
        choice.end(Ended::Membership);
    };
    there.change(ended).unwrap();
    let hold = |saved: &Saved| {
        assert!(!saved.wants(VERIFIED), "disconnected since");
        assert!(saved.wants(MEMBER), "connected since");
        assert!(!saved.wants(NEVER_VERIFIED), "ended since");
    };
    hold(&here.read());
    here.change(|_| ()).unwrap();
    assert!(!here.has_unsaved());
    hold(&here.read());
    hold(&open(&profile).read());
}

#[test]
fn a_mark_and_a_time_ahead_of_the_clock_are_brought_up_to_now() {
    let mut saved = Saved::default();
    saved.mark(["gate", "lab"], 1_000);
    assert!(saved.logins["gate"].is_dialling(1_000));
    assert!(saved.logins["lab"].is_dialling(1_060));
    // Still running: nothing is counted yet.
    saved.catch_up(1_060);
    assert_eq!(saved.logins["lab"].silent, 0);
    // The service that made it is gone.
    saved.catch_up(1_061);
    for login in ["gate", "lab"] {
        let login = &saved.logins[login];
        assert_eq!((login.silent, login.silent_at), (1, Some(1_000)));
        assert_eq!(login.dialing, None);
    }

    // A newer mark is another service's, and is not taken back with an older one.
    saved.mark(["lab"], 2_000);
    saved.unmark(["lab"], 1_000);
    assert!(saved.logins["lab"].is_dialling(2_000));
    saved.unmark(["lab"], 2_000);
    assert_eq!(saved.logins["lab"].dialing, None);
    // Its own, after a clock that was set back brought it to now.
    saved.mark(["lab"], 2_000);
    saved.catch_up(1_990);
    saved.unmark(["lab"], 2_000);
    assert_eq!(saved.logins["lab"].dialing, None);

    // The clock was set back: no wait may last until it is there again.
    saved.mark(["lab"], 9_000);
    let login = saved.logins.get_mut("lab").unwrap();
    login.refused_at = vec![8_000, 100];
    login.silent_at = Some(8_500);
    let server = saved.servers.entry("host".into()).or_default();
    server.closed_at = vec![8_000];
    server.key_worked_at = Some(8_000);
    saved.catch_up(500);
    let login = &saved.logins["lab"];
    assert_eq!(login.refused_at, vec![500, 100]);
    assert_eq!(login.silent_at, Some(500));
    assert_eq!(login.dialing, Some(500));
    let server = &saved.servers["host"];
    assert_eq!(server.closed_at, vec![500]);
    assert_eq!(server.key_worked_at, Some(500));
}
