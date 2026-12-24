//! Which connections the person wants kept up, and what their servers have already refused.
//!
//! Crew dials wanted connections by itself, so two things must outlive the process: the person's
//! last word on each connection (a Disconnect holds after a restart), and how often a server has
//! already refused a sign-in (a restart must not start that count again, or a server's own
//! lockout would follow). Both are in `stay-connected.json`, beside `connections.json` and never
//! in it: an older Biorouter drops a field it does not know when it saves the registry, and a new
//! field of a `Connection` would change what every grant is bound to.
//!
//! **No entry means not wanted.** The one exception is the first time the file is written, when
//! nothing yet says what the person wants: every connection this computer once verified is taken
//! as wanted. A file that cannot be read wants nobody, because a Disconnect may be in it.
//!
//! Reads never take the lock and never wait. Writes do, for at most [`LOCK_WAIT`], so call them
//! off the runtime's own threads. No lock is held while anything is dialled.

use super::freshness::{self, FileStamp};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

pub(super) const FILE: &str = "stay-connected.json";
const LOCK_FILE: &str = "stay-connected.lock";
/// Held by the one service on this profile that connects by itself, for as long as it runs.
const KEEPER_LOCK_FILE: &str = "keeper.lock";
const REGISTRY_FILE: &str = "connections.json";
/// Raised when an older build could no longer keep the file's meaning. A file of another version
/// is one this build cannot read.
const VERSION: u32 = 1;
/// How long a write waits for another Biorouter process to finish its own.
const LOCK_WAIT: Duration = Duration::from_secs(2);
/// A dial takes at most 45 s, so an older mark is from a service that ended in the middle of one.
const MARK_LIVES: u64 = 60;

/// Why a connection is over until the person connects it again.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Ended {
    Membership,
    WorkspaceDeleted,
}

/// What is kept for one connection. Times here and below are Unix seconds, but for `said_ms`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Choice {
    pub(super) wanted: bool,
    /// The workspace has answered this device as a member, so a later refusal of the device means
    /// that the membership ended, not that a join is still open.
    pub(super) member: bool,
    pub(super) ended: Option<Ended>,
    /// When it was last connected: the most recent one is dialled first.
    pub(super) up_at: Option<u64>,
    /// When the last word on `wanted` and `ended` was said, in Unix milliseconds. A choice from
    /// before it says nothing any more, however late it is saved.
    pub(super) said_ms: u64,
}

impl Choice {
    /// The workspace no longer has this account, or is gone.
    pub(super) fn end(&mut self, why: Ended) {
        self.ended = Some(why);
        self.said_ms = unix_ms(SystemTime::now());
        if why == Ended::Membership {
            // It has to join again, and until then a refusal is that of a computer that joins.
            self.member = false;
        }
    }
}

/// What is kept for one login: a server with the account and key files used there.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Login {
    /// Sign-ins the server refused with nobody at the computer.
    pub(super) refused_at: Vec<u64>,
    /// Tries in a row that never answered. Each may have asked the person for something.
    pub(super) silent: u32,
    pub(super) silent_at: Option<u64>,
    /// When a try began that has not ended yet, in this process or another.
    pub(super) dialing: Option<u64>,
}

/// What is kept for one server, whoever signs in there: a resolved host and port.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Server {
    /// Connections that ended before the sign-in.
    pub(super) closed_at: Vec<u64>,
    /// Refused sign-ins of every login there. A server that counts them counts by address, so a
    /// login that was edited and starts clean must not start this count again.
    pub(super) refused_at: Vec<u64>,
    /// When a key alone was last enough there, with the person at the computer. What was refused
    /// before that is no reason to wait for them any more.
    pub(super) key_worked_at: Option<u64>,
    /// The address its last sign-in was answered from.
    pub(super) address: Option<IpAddr>,
}

/// The whole file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Saved {
    version: u32,
    #[serde(default)]
    pub(super) connections: BTreeMap<String, Choice>,
    #[serde(default)]
    pub(super) logins: BTreeMap<String, Login>,
    #[serde(default)]
    pub(super) servers: BTreeMap<String, Server>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            version: VERSION,
            connections: BTreeMap::new(),
            logins: BTreeMap::new(),
            servers: BTreeMap::new(),
        }
    }
}

impl Login {
    /// One more try that never answered, begun at `at`.
    pub(super) fn count_silence(&mut self, at: u64) {
        self.silent = self.silent.saturating_add(1);
        self.silent_at = Some(at);
    }

    /// Whether a try that began in this or another process may still be running.
    pub(super) fn is_dialling(&self, now: u64) -> bool {
        self.dialing
            .is_some_and(|at| now.saturating_sub(at) <= MARK_LIVES)
    }
}

impl Saved {
    /// Whether the person wants `id` connected. No entry is a no.
    pub(super) fn wants(&self, id: &str) -> bool {
        self.connections
            .get(id)
            .is_some_and(|choice| choice.wanted && choice.ended.is_none())
    }

    /// Whether the workspace of `id` ever answered this device as a member.
    pub(super) fn was_member(&self, id: &str) -> bool {
        self.connections.get(id).is_some_and(|choice| choice.member)
    }

    /// Record that a try over `logins` begins at `now`.
    pub(super) fn mark<'a>(&mut self, logins: impl IntoIterator<Item = &'a str>, now: u64) {
        for login in logins {
            self.logins.entry(login.into()).or_default().dialing = Some(now);
        }
    }

    /// Take back the marks a try left at `at`. A newer mark belongs to another service; an older
    /// one is this try's, brought back by a clock that was set back meanwhile.
    pub(super) fn unmark<'a>(&mut self, logins: impl IntoIterator<Item = &'a str>, at: u64) {
        for login in logins {
            if let Some(login) = self.logins.get_mut(login) {
                login.dialing = login.dialing.filter(|mark| *mark > at);
            }
        }
    }

    /// Bring what a crash or a changed clock left behind up to `now`: a mark too old to be a
    /// running try counts as one silence, and a time in the future becomes now, or its wait
    /// would last until the clock is there again.
    pub(super) fn catch_up(&mut self, now: u64) {
        for login in self.logins.values_mut() {
            for at in login
                .refused_at
                .iter_mut()
                .chain(&mut login.silent_at)
                .chain(&mut login.dialing)
            {
                *at = now.min(*at);
            }
            if !login.is_dialling(now) {
                if let Some(at) = login.dialing.take() {
                    login.count_silence(at);
                }
            }
        }
        for server in self.servers.values_mut() {
            for at in server
                .closed_at
                .iter_mut()
                .chain(&mut server.refused_at)
                .chain(&mut server.key_worked_at)
            {
                *at = now.min(*at);
            }
        }
    }

    fn apply(&mut self, choice: &Unsaved, in_registry: bool) {
        let Unsaved {
            ref id, change, at, ..
        } = *choice;
        if change == Change::Forget && !in_registry {
            self.connections.remove(id);
            return;
        }
        let overtaken = match self.connections.get(id) {
            // A later time than now is from a clock that was set back, and overtakes nothing.
            Some(kept) => (at + 1..=unix_ms(SystemTime::now())).contains(&kept.said_ms),
            // Removed since, in another process.
            None => choice.known,
        };
        if overtaken {
            return;
        }
        if change == Change::Member {
            // Only while there still is something to be a member with.
            let choice = self.connections.get_mut(id);
            if let Some(choice) = choice.filter(|choice| choice.ended.is_none()) {
                choice.member = true;
            }
            return;
        }
        let choice = self.connections.entry(id.into()).or_default();
        choice.said_ms = at;
        // A removal the registry could not save leaves the connection there, and off.
        choice.wanted = change == Change::Want;
        if choice.wanted {
            choice.ended = None;
        }
    }
}

/// What a person's action, or its result, changes for one connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    /// The person connected or signed in.
    Want,
    /// The person disconnected, or is removing it.
    Unwant,
    /// The workspace answered this device as a member.
    Member,
    /// It was removed: the entry goes once the registry no longer holds the connection.
    Forget,
}

/// `stay-connected.json` in one profile, as this process sees it.
pub(super) struct StayConnected {
    dir: PathBuf,
    here: Mutex<Here>,
    /// Held through each write, so this process's writes are made one after another without
    /// keeping a read waiting for the file lock.
    writing: Mutex<()>,
}

/// This process's copy.
struct Here {
    /// The file's stamp when it was last read; the outer `None` before the first look.
    stamp: Option<Option<FileStamp>>,
    /// What the file says; empty while there is none or it cannot be read.
    file: Arc<Saved>,
    /// Choices made here that could not be saved yet, oldest first. They hold here meanwhile,
    /// each until a later one is saved elsewhere.
    unsaved: Vec<Unsaved>,
}

#[derive(Clone)]
struct Unsaved {
    id: String,
    change: Change,
    /// When it was made, in Unix milliseconds.
    at: u64,
    /// Whether anything was kept for the connection then.
    known: bool,
}

/// What a write finds in the file.
enum Found {
    Nothing,
    Read(Saved),
    Unreadable(Vec<u8>),
}

impl StayConnected {
    /// The file in Crew's settings folder `dir`. Nothing is read or written yet.
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            here: Mutex::new(Here {
                stamp: None,
                file: Arc::default(),
                unsaved: Vec::new(),
            }),
            writing: Mutex::new(()),
        }
    }

    /// What is saved now, with this process's unsaved choices on top. It wants nobody while the
    /// file is missing or cannot be read. Never waits for the file lock.
    pub(super) fn read(&self) -> Arc<Saved> {
        let mut here = self.here();
        // Taken first: a file replaced after it is then read again, never missed.
        let stamp = freshness::file_stamp(&self.dir.join(FILE)).ok();
        if stamp.is_none() || here.stamp != stamp {
            here.stamp = stamp;
            here.file = match self.load() {
                Ok(Found::Read(saved)) => Arc::new(saved),
                Ok(Found::Nothing | Found::Unreadable(_)) | Err(_) => Arc::default(),
            };
        }
        if here.unsaved.is_empty() {
            return here.file.clone();
        }
        let mut saved = Saved::clone(&here.file);
        for choice in &here.unsaved {
            saved.apply(choice, true);
        }
        Arc::new(saved)
    }

    /// Write the file if this profile has none yet, wanting every connection this computer has
    /// verified. A profile with no connection gets no file.
    pub(super) fn upgrade(&self) -> Result<()> {
        self.write(|_| ())
    }

    /// Record `change` for connection `id`. An error means that it holds in this process only:
    /// it is tried again with every later write.
    pub(super) fn choose(&self, id: &str, change: Change) -> Result<()> {
        self.choose_as_of(id, change, SystemTime::now())
    }

    /// [`Self::choose`] for a choice the person made at `at`. One made since stands.
    pub(super) fn choose_as_of(&self, id: &str, change: Change, at: SystemTime) -> Result<()> {
        let choice = Unsaved {
            id: id.into(),
            change,
            at: unix_ms(at),
            known: self.read().connections.contains_key(id),
        };
        self.here().unsaved.push(choice);
        self.write(|_| ())
    }

    /// Whether a choice made here still has to be saved. Any write saves it.
    pub(super) fn has_unsaved(&self) -> bool {
        !self.here().unsaved.is_empty()
    }

    /// Change what is kept for logins and servers, on the file as it is now. Nothing is kept
    /// here when it cannot be saved.
    pub(super) fn change<R>(&self, edit: impl FnOnce(&mut Saved) -> R) -> Result<R> {
        self.write(edit)
    }

    fn here(&self) -> MutexGuard<'_, Here> {
        self.here.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write<R>(&self, edit: impl FnOnce(&mut Saved) -> R) -> Result<R> {
        let _one_at_a_time = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let _lock = self.lock()?;
        let unsaved = self.here().unsaved.clone();
        let found = self.load()?;
        let registry = || -> Result<super::Registry> {
            let loaded = freshness::load(&self.dir.join(REGISTRY_FILE))?;
            ensure!(
                loaded.unreadable.is_none(),
                "Crew's saved connections can't be read"
            );
            Ok(loaded.registry)
        };
        let (before, mut saved) = match found {
            Found::Read(saved) => (Some(saved.clone()), saved),
            Found::Nothing => (None, first_choices(&registry()?)),
            Found::Unreadable(bytes) => {
                // Only what the person says themselves is enough to start over without what the
                // file may hold. No connection is wanted then but the one they connect.
                ensure!(
                    unsaved.iter().any(|choice| choice.change != Change::Member),
                    "Crew's saved choices can't be read"
                );
                self.set_aside(&bytes)?;
                (None, no_choices(&registry().unwrap_or_default()))
            }
        };
        for choice in &unsaved {
            let in_registry = choice.change == Change::Forget
                && registry()?.connections.iter().any(|c| c.id == choice.id);
            saved.apply(choice, in_registry);
        }
        let out = edit(&mut saved);
        let nothing_to_save = before.is_none() && saved == Saved::default();
        if before.as_ref() != Some(&saved) && !nothing_to_save {
            replace_file(&self.dir.join(FILE), &serde_json::to_vec(&saved)?)?;
        }
        let mut here = self.here();
        here.stamp = freshness::file_stamp(&self.dir.join(FILE)).ok();
        here.file = Arc::new(saved);
        // A choice made while this was written waits for its own write.
        here.unsaved.drain(..unsaved.len());
        Ok(out)
    }

    fn load(&self) -> Result<Found> {
        let bytes = match std::fs::read(self.dir.join(FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Found::Nothing)
            }
            Err(error) => return Err(error).context("couldn't read Crew's saved choices"),
        };
        Ok(match serde_json::from_slice::<Saved>(&bytes) {
            Ok(saved) if saved.version == VERSION => Found::Read(saved),
            _ => Found::Unreadable(bytes),
        })
    }

    /// Keep a copy of a file that cannot be read. A copy, not a rename: with no file there at
    /// all, a crash before the new one is written would make the next start take every
    /// connection as wanted again.
    fn set_aside(&self, bytes: &[u8]) -> Result<()> {
        // Named by its contents, so trying again never makes a second copy.
        let digest = super::hex(&Sha256::digest(bytes)[..6]);
        replace_file(&self.dir.join(format!("{FILE}.unreadable-{digest}")), bytes)
    }

    /// The right to connect by itself, for one process on this profile at a time and until the
    /// file is dropped. `None` while another has it. Does not wait.
    pub(super) fn lock_keeping(&self) -> Result<Option<std::fs::File>> {
        let file = self.open_lock(KEEPER_LOCK_FILE)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn open_lock(&self, name: &str) -> Result<std::fs::File> {
        private_directory(&self.dir)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        Ok(options.open(self.dir.join(name))?)
    }

    /// The lock that orders writes across every process on this profile, released on drop.
    fn lock(&self) -> Result<std::fs::File> {
        let file = self.open_lock(LOCK_FILE)?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    bail!("another Biorouter process is saving Crew's choices")
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }
}

fn unix_ms(at: SystemTime) -> u64 {
    let since_1970 = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since_1970.as_millis()).unwrap_or(u64::MAX)
}

/// Write one file in Crew's settings folder, atomically and durably: half a file would want
/// nobody.
pub(super) fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().context("Crew's settings folder is missing")?;
    private_directory(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// Crew's settings folder: private, and never a symbolic link.
fn private_directory(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    ensure!(
        !std::fs::symlink_metadata(dir)?.file_type().is_symlink(),
        "Crew's settings folder must not be a symlink"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What the first file says. Nothing recorded an earlier Disconnect, so every connection this
/// computer has verified is taken as wanted: one quiet connect that the person can end for good.
fn first_choices(registry: &super::Registry) -> Saved {
    let mut saved = Saved::default();
    for connection in &registry.connections {
        saved.connections.insert(
            connection.id.clone(),
            Choice {
                wanted: connection.node_id.is_some(),
                // Its devices were listed here, which only a member is shown.
                member: registry.seen_devices.contains_key(&connection.id),
                ..Choice::default()
            },
        );
    }
    saved
}

/// Every connection, none of them wanted.
fn no_choices(registry: &super::Registry) -> Saved {
    let mut saved = first_choices(registry);
    for choice in saved.connections.values_mut() {
        choice.wanted = false;
    }
    saved
}
