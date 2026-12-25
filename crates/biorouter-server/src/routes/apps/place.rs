//! One conversation of an application is one place.
//!
//! Its main chat, the chats of its profiles, the pages that show it and the state they share have
//! one level, public or private. The place is private when its own mark says so, or the row of one
//! of its chats. The mark is stored before private text is shown to a page or an agent, and it
//! stays: a person who makes a chat public frees that chat's words, and not the page, which other
//! chats have written on.
//!
//! Private text comes in only under one lock, the turn lock of the main chat, and a turn of the
//! page on a public model needs that lock and a public place ([`Place::start`]). So the two never
//! meet, and nobody has to list the ways text can take from a page into a turn. A turn from
//! elsewhere (`/reply` in the desktop) holds the same lock and reaches the page only through its
//! tools, which ask the place at every call ([`Place::gate`]).
//!
//! Nothing here remembers a level. Every door reads the store. With the privacy levels switched
//! off, what is left is the lock and the model a turn is held on.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};

use anyhow::{anyhow, Context, Result};
use biorouter::agents::{Agent, AgentEvent, SessionConfig};
use biorouter::conversation::message::Message;
use biorouter::privacy::{next_turn, privacy_tiers_enabled, SessionClassification};
use biorouter::session::{Session, SessionManager};
use biorouter_mcp::agent_drafter::control::{ConsultRequest, PageCall, PageGate, UiBridge};
use biorouter_mcp::agent_drafter::folders::Folders;
use biorouter_mcp::agent_drafter::store::Manifest;
use biorouter_mcp::knowledge::{caller::KbCaller, service::KnowledgeService, tier};
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::app_provider_bind::AppProvider;
use crate::state::{AppState, TurnGuard};

const PLACE_KEY: &str = next_turn::PLACE_RECORD.0;
const PLACE_VER: &str = next_turn::PLACE_RECORD.1;

pub(super) const BUSY: &str = "This conversation is busy in another window, so nothing was sent. \
     Finish there, then try again.";
pub(super) const WAITING: &str =
    "Another answer is still being written. This one starts when it is done.";
const NOT_STORED: &str = "Biorouter could not save the privacy level, so nothing was sent.";
const MODEL_IS_GONE: &str = "The model of this conversation is not set up any more, so Biorouter \
     cannot tell whether the conversation holds private text. Start a new conversation, or open \
     this one in Biorouter, choose a model, then reload the page. If it may hold private text, \
     choose a private model.";
const MAIN_IS_PUBLIC: &str = "This conversation holds private text and the main agent uses a \
     public model, so it no longer answers here. Start a new conversation, or open this one in \
     Biorouter and choose a private model.";
const BASE_WHILE_PUBLIC: &str = "A public model is answering, so the private base was not read. \
     Try again later.";
const BASE_WHILE_BUSY: &str =
    "This conversation is busy, so the private base was not read. Try again later.";
const BASE_NEEDS_A_PRIVATE_MODEL: &str = "This knowledge base is private and the main agent uses \
     a public model, so the page cannot use the base. To use it here, give the main agent a \
     private model.";
const BASE_NEEDS_A_MODEL: &str = "This knowledge base is private and the main agent has no model \
     that Biorouter can use, so the page cannot use the base. Open this conversation in Biorouter, \
     choose a private model, then try again.";
const BASE_NOT_USED: &str = "the knowledge base was not used";
pub(super) const MODEL_STAYS_PRIVATE: &str = "This conversation holds private text, so its model \
     was not changed to a public one. Start a new conversation to use that model.";
pub(super) const MODEL_STAYS_PUBLIC: &str = "This conversation is on a public model, so the page \
     cannot change it to a private one. To use a private model, open this conversation in \
     Biorouter and choose it there.";
const PAGE_IS_PRIVATE: &str = "The page of this application holds private text and this model is \
     public, so the page was not used.";
/// What was not done when a chat was deleted before its turn, and while it answered.
pub(super) const NOTHING_SENT: &str = "nothing was sent";
const ANSWER_STOPPED: &str = "the answer was stopped";
const NOT_OF_THIS_PAGE: &str =
    "Only an agent that is answering this page can use it, so nothing was changed.";

fn profile_is_public(profile: &str) -> Notice {
    let text = format!(
        "This conversation holds private text and \"{profile}\" uses a public model, so nothing \
         was sent. To use it, give it a private model and start a new conversation."
    );
    Notice {
        text,
        lasting: false,
        new_conversation: true,
    }
}

/// What the page says when it opens on a public main agent and `profiles` have private models.
pub(super) fn once_it_answered(profiles: &[&str]) -> Notice {
    let who = profiles.join("\" or \"");
    let text = format!(
        "Once \"{who}\" has answered on its private model, the main agent stops in this \
         conversation, because its model is public. To use both, ask Biorouter in a chat to give \
         the main agent a private model, then start a new conversation."
    );
    Notice {
        text,
        lasting: true,
        new_conversation: false,
    }
}

/// What the page says of a public main agent in a private conversation.
pub(super) fn main_is_public() -> Notice {
    Notice {
        text: MAIN_IS_PUBLIC.to_string(),
        lasting: true,
        new_conversation: true,
    }
}

/// What the page of an older conversation says when nobody can tell what its model was.
fn model_is_gone() -> Notice {
    Notice {
        text: MODEL_IS_GONE.to_string(),
        lasting: true,
        new_conversation: true,
    }
}

fn cannot_answer_without_a_model(profile: Option<&str>) -> String {
    let who = profile.map_or_else(
        || "The main agent".to_string(),
        |profile| format!("\"{profile}\""),
    );
    format!(
        "{who} has no model that Biorouter can use, so nothing was sent. Choose a model in \
         Biorouter, then try again."
    )
}

fn not_on_one_level(profile: &str, asker_is_private: bool) -> String {
    let (its, this) = if asker_is_private {
        ("public", "private")
    } else {
        ("private", "public")
    };
    format!(
        "\"{profile}\" is on a {its} model and this answer on a {this} one, so it was not asked."
    )
}

/// The files a public conversation does not see.
const OWN_FILES: &str =
    "Private conversations have their own files, which are not shown here. To add files here, ask \
     Biorouter in a chat on a public model.";

/// How long a notice with a button stays on the page.
const TIME_FOR_A_BUTTON: u64 = 15_000;

/// What the page tells its person, beside an answer or in place of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Notice {
    pub(super) text: String,
    /// It stays until the person closes it. Once in a load of the page is enough.
    lasting: bool,
    /// It has a button that starts a new conversation.
    new_conversation: bool,
}

impl From<String> for Notice {
    fn from(text: String) -> Self {
        Self {
            text,
            lasting: false,
            new_conversation: false,
        }
    }
}

impl From<&str> for Notice {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl Notice {
    /// The `notify` frame, which every SDK draws. An older one leaves out the button.
    pub(super) async fn frame(&self, load: &SeatOfLoad) -> serde_json::Value {
        self.drawn(self.lasting && self.is_new_to(load).await)
    }

    pub(super) fn drawn(&self, lasting: bool) -> serde_json::Value {
        let mut frame = super::notice("warn", &self.text);
        if self.new_conversation {
            frame["button"] = "new_conversation".into();
            frame["timeoutMs"] = TIME_FOR_A_BUTTON.into();
        }
        if lasting {
            frame["timeoutMs"] = 0.into();
        }
        frame
    }

    /// Whether this load of the page is told it for the first time.
    pub(super) async fn is_new_to(&self, load: &SeatOfLoad) -> bool {
        match load.lock().await.as_mut() {
            Some(seat) => seat.told.insert(self.text.clone()),
            None => true,
        }
    }
}

/// What a chat of an application records about its place.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    /// The main chat of the place.
    main: String,
    /// The chat this was written on. A copy of a chat has the record of the original, and is in
    /// no place.
    chat: String,
    /// The private mark. Only the main chat's counts.
    #[serde(default)]
    private: bool,
    /// The chat of each profile, on the main chat only.
    #[serde(default)]
    profiles: BTreeMap<String, String>,
    /// Whether the level of a conversation from before the mark was asked ([`Place::open`]).
    #[serde(default)]
    opened: bool,
}

impl Record {
    fn parse(stored: Option<&serde_json::Value>, chat: &str) -> Option<Self> {
        stored
            .and_then(|stored| serde_json::from_value::<Self>(stored.clone()).ok())
            .filter(|record| record.chat == chat)
    }

    fn of(row: &Session) -> Option<Self> {
        Self::parse(
            row.extension_data.get_extension_state(PLACE_KEY, PLACE_VER),
            &row.id,
        )
    }
}

/// Whether the row of a main chat carries the private mark of its place.
pub(super) fn is_marked(row: &Session) -> bool {
    Record::of(row).is_some_and(|record| record.private)
}

/// Whether the page of the application's main agent holds private text, by what its row records.
pub(super) async fn keeps_private_text(agent: &Agent, main: &str) -> bool {
    let row = agent.config.session_manager.get_session(main, false).await;
    privacy_tiers_enabled() && row.is_ok_and(|row| is_marked(&row))
}

async fn change_record(
    sessions: &SessionManager,
    chat: &str,
    change: impl FnOnce(&mut Record) + Send,
) -> Result<()> {
    let id = chat.to_string();
    sessions
        .update_extension_state(chat, PLACE_KEY, PLACE_VER, move |stored| {
            let mut record = Record::parse(stored, &id).unwrap_or_else(|| Record {
                main: id.clone(),
                chat: id.clone(),
                ..Record::default()
            });
            change(&mut record);
            Ok(serde_json::to_value(record)?)
        })
        .await?
        .map(|_| ())
        .ok_or_else(|| anyhow!("the conversation is gone"))
}

/// The conversation of an application whose main chat is `main`.
#[derive(Clone)]
pub(super) struct Place {
    state: Arc<AppState>,
    main: Arc<str>,
}

/// The turn lock of the main chat, and of the profile's chat when a profile answers.
pub(super) struct Locks {
    main: TurnGuard,
    profile: Option<TurnGuard>,
}

impl Locks {
    /// Whether one of the chats is being deleted. Its row can still be there.
    fn chat_is_being_deleted(&self) -> bool {
        let locks = std::iter::once(&self.main).chain(&self.profile);
        locks
            .map(|lock| lock.stop_record())
            .any(|stop| stop.chat_is_being_deleted())
    }
}

impl Place {
    pub(super) fn new(state: &Arc<AppState>, main: &str) -> Self {
        Self {
            state: Arc::clone(state),
            main: main.into(),
        }
    }

    fn sessions(&self) -> &SessionManager {
        self.state.session_manager()
    }

    /// Whether the row of `chat` was deleted. A store that does not answer says nothing about it.
    async fn is_gone(&self, chat: &str) -> bool {
        matches!(self.sessions().session_incarnation(chat).await, Ok(None))
    }

    /// What the page is told when the conversation was deleted while the page was open, and what
    /// was not done because of it. A chat that is gone names no model either, so this is asked
    /// before anybody is told to choose one.
    pub(super) async fn if_deleted(&self, not_done: &str) -> Option<String> {
        self.is_gone(&self.main).await.then(|| {
            format!(
                "This conversation was deleted, so {not_done}. Reload the page to start a new one."
            )
        })
    }

    /// The same for the chat of a profile.
    async fn if_chat_deleted(&self, profile: &str, chat: &str, not_done: &str) -> Option<String> {
        self.is_gone(chat).await.then(|| {
            format!(
                "The chat of \"{profile}\" was deleted, so {not_done}. Reload the page to go on."
            )
        })
    }

    /// Whether the place is private now. A row that says so is remembered in the mark, so that
    /// making the chat public later does not free the page.
    pub(super) async fn is_private(&self) -> Result<bool> {
        if !privacy_tiers_enabled() {
            return Ok(false);
        }
        let row = self.sessions().get_session(&self.main, false).await?;
        let record = Record::of(&row).unwrap_or_default();
        if record.private {
            return Ok(true);
        }
        let mut private = row.privacy_tier.is_private();
        for chat in record.profiles.values() {
            if private {
                break;
            }
            // A deleted chat has no level any more. One that cannot be read is an error.
            if self.sessions().session_incarnation(chat).await?.is_some() {
                let row = self.sessions().get_session(chat, false).await?;
                private = row.privacy_tier.is_private()
                    && Record::of(&row).is_some_and(|record| *record.main == *self.main);
            }
        }
        if private {
            self.mark().await?;
        }
        Ok(private)
    }

    async fn mark(&self) -> Result<()> {
        change_record(self.sessions(), &self.main, |record| record.private = true).await
    }

    /// Classify `chat` private, unless it is.
    async fn raise(&self, chat: &str, reason: &str) -> Result<()> {
        let row = self.sessions().get_session(chat, false).await?;
        if row.privacy_tier.is_private() {
            return Ok(());
        }
        self.sessions()
            .update(chat)
            .raise_privacy(SessionClassification::Private, reason)
            .apply()
            .await
    }

    /// The chat `profile` has in this place, if it has one.
    pub(super) async fn profile_chat(&self, profile: &str) -> Option<Session> {
        let row = self.sessions().get_session(&self.main, false).await.ok()?;
        let chat = Record::of(&row)?.profiles.remove(profile)?;
        let row = self.sessions().get_session(&chat, false).await.ok()?;
        Record::of(&row)
            .is_some_and(|record| *record.main == *self.main)
            .then_some(row)
    }

    /// Whether `chat` can become one of this place: it is of no other conversation.
    pub(super) fn can_take(&self, chat: &Session) -> bool {
        Record::of(chat).is_none_or(|record| *record.main == *self.main)
    }

    /// Make `chat` the chat of `profile` in this place.
    pub(super) async fn join(&self, profile: &str, chat: &str) -> Result<()> {
        let main = self.main.to_string();
        change_record(self.sessions(), chat, move |record| record.main = main).await?;
        let (profile, chat) = (profile.to_string(), chat.to_string());
        change_record(self.sessions(), &self.main, move |record| {
            record.profiles.insert(profile, chat);
        })
        .await
    }

    /// Decide the level of a conversation from before the mark, once, before anything of it is
    /// shown. It is private when one of its rows is, or when its page saved a state and
    /// `private_model` says that the main agent's own model is private: such a page may have read
    /// a private base without a turn. The main chat becomes private with the place. When the model
    /// is unknown the page does not open, and nothing is stored: the mark would stay for good.
    /// `profile_keys` is what the keys of its profile chats begin with. The chat is recorded as one
    /// of the application's here too.
    pub(super) async fn open(
        &self,
        manifest: &Manifest,
        is_new: bool,
        profile_keys: Option<String>,
        saved_state: bool,
        private_model: impl std::future::Future<Output = Option<bool>>,
        longest: std::time::Duration,
    ) -> Result<(), Notice> {
        // Opening a page is not activity in its chat (R-30).
        biorouter::session::activity::opening(super::on_the_heap(|| {
            self.open_inner(manifest, is_new, profile_keys, saved_state, private_model, longest)
        }))
            .await
            .map_err(|e| {
                warn!(session = %self.main, "the conversation was not opened: {}", biorouter::logging::error_kind(&e));
                NOT_STORED.into()
            })
            .and_then(|refused| refused.map_or(Ok(()), Err))
    }

    /// Why it was not opened, if it was not.
    async fn open_inner(
        &self,
        manifest: &Manifest,
        is_new: bool,
        profile_keys: Option<String>,
        saved_state: bool,
        private_model: impl std::future::Future<Output = Option<bool>>,
        longest: std::time::Duration,
    ) -> Result<Option<Notice>> {
        super::record_app_owner(&self.state, &self.main, manifest).await;
        if !privacy_tiers_enabled() {
            return Ok(None);
        }
        let row = self.sessions().get_session(&self.main, false).await?;
        if !is_new && !Record::of(&row).is_some_and(|record| record.opened) {
            let started = std::time::Instant::now();
            let _locks = loop {
                match self.try_lock(None, &CancellationToken::new()) {
                    Some(locks) => break locks,
                    None if started.elapsed() >= longest => return Ok(Some(BUSY.into())),
                    None => tokio::time::sleep(LOOK_AGAIN).await,
                }
            };
            let of_a_profile = match profile_keys {
                Some(keys) => {
                    self.sessions()
                        .has_private_chat_with_key_prefix(&keys)
                        .await?
                }
                None => false,
            };
            let private = if of_a_profile || row.privacy_tier.is_private() {
                Some(true)
            } else if saved_state {
                private_model.await
            } else {
                Some(false)
            };
            match private {
                // The main chat too, as after a private turn ([`Self::start`]): it can hold what
                // the page showed, and it is also read and answered without the page.
                Some(true) => {
                    let reason = format!("app:{}", manifest.id);
                    self.raise(&self.main, &reason).await?;
                    self.mark().await?;
                }
                Some(false) => {}
                None => return Ok(Some(model_is_gone())),
            }
            change_record(self.sessions(), &self.main, |record| record.opened = true).await?;
        } else if is_new {
            change_record(self.sessions(), &self.main, |record| record.opened = true).await?;
        }
        self.is_private().await?;
        Ok(None)
    }

    /// Take the lock of the place, and of `profile_chat`: both or none. `cancel` is what a stop
    /// from elsewhere cancels.
    pub(super) fn try_lock(
        &self,
        profile_chat: Option<&str>,
        cancel: &CancellationToken,
    ) -> Option<Locks> {
        let lock = |chat: &str| {
            self.state
                .try_begin_turn_idempotent(chat, cancel.clone(), None)
                .ok()
        };
        let mut locks = Locks {
            main: lock(&self.main)?,
            profile: None,
        };
        if let Some(chat) = profile_chat {
            locks.profile = Some(lock(chat)?);
        }
        Some(locks)
    }

    /// Add the lock of `profile_chat` to a lock of the place. Gives both back when it is held.
    pub(super) fn with_profile(
        &self,
        mut locks: Locks,
        profile_chat: &str,
        cancel: &CancellationToken,
    ) -> Option<Locks> {
        if locks.profile.is_none() {
            locks.profile = Some(
                self.state
                    .try_begin_turn_idempotent(profile_chat, cancel.clone(), None)
                    .ok()?,
            );
        }
        Some(locks)
    }

    /// Start one turn of the page: judge it by the model it runs on, before anything of the page
    /// is read into it. `profile` is the profile that answers, in `chat`, or none for the main
    /// agent. The error is what the page is told.
    pub(super) async fn start(
        &self,
        locks: Locks,
        chat: &str,
        profile: Option<&str>,
        model: Option<AppProvider>,
        bridge: &UiBridge,
        cancel: CancellationToken,
    ) -> Result<(Turn, UnboundedReceiver<ConsultRequest>), Notice> {
        if let Some(profile) = profile {
            if let Some(why) = self.if_chat_deleted(profile, chat, NOTHING_SENT).await {
                return Err(why.into());
            }
        }
        let model = model.ok_or_else(|| cannot_answer_without_a_model(profile))?;
        let not_stored = |e: anyhow::Error| {
            warn!(session = %self.main, "a turn of an application did not start: {}", biorouter::logging::error_kind(&e));
            Notice::from(NOT_STORED)
        };
        let private = self.runs_private(chat, &model).await.map_err(not_stored)?;
        // Before the place is asked. A private base looks at the place first and at the turn that
        // runs afterwards ([`KbDoor::take`]), so one of the two sees the other.
        let running = [self.note(&self.main, private), self.note(chat, private)];
        if private {
            self.mark().await.map_err(not_stored)?;
            self.raise(&self.main, &turn_reason(&model))
                .await
                .map_err(not_stored)?;
        } else if self.is_private().await.map_err(not_stored)? {
            return Err(profile.map_or_else(main_is_public, profile_is_public));
        }
        bridge.clear_evidence();
        let consults = bridge.set_consult_handler();
        let turn = Turn {
            running: Some(running),
            place: self.clone(),
            chat: chat.to_string(),
            model,
            private,
            cancel,
            bridge: bridge.clone(),
            finished: false,
            locks: Some(locks),
        };
        Ok((turn, consults))
    }

    /// What a public conversation says at its opening when private ones have written files.
    /// `main` is the model of its main agent: on a private one it has these files as well.
    pub(super) async fn notice_of_its_files(
        &self,
        manifest: &Manifest,
        main: Option<&AppProvider>,
    ) -> Option<Notice> {
        if self.runs_private(&self.main, main?).await.ok()? {
            return None;
        }
        let has = &manifest.agent.as_ref()?.capabilities;
        let reads = has.files.is_some() || has.data.is_some() || has.compute.is_some();
        let app = super::store().artifact_dir(&manifest.id).ok()?;
        if !reads || self.is_private().await.ok()? || !Folders::of(app).are_apart_by_now().await {
            return None;
        }
        Some(Notice {
            text: OWN_FILES.to_string(),
            lasting: true,
            new_conversation: false,
        })
    }

    /// Whether a turn of `chat` on `model` runs with private capability. Always false with the
    /// privacy levels switched off.
    pub(super) async fn runs_private(&self, chat: &str, model: &AppProvider) -> Result<bool> {
        if !privacy_tiers_enabled() {
            return Ok(false);
        }
        let row = self.sessions().get_session(chat, false).await?;
        Ok(model.is_private_in(&row))
    }

    /// `chat` answers the page until the note is dropped.
    fn note(&self, chat: &str, private: bool) -> Note {
        let turns = Arc::clone(&self.state.app_turns);
        turns
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(chat.to_string(), private);
        Note {
            turns,
            chat: chat.to_string(),
        }
    }

    /// The level of the turn of this page that runs right now, if one does.
    fn running(&self, chat: &str) -> Option<bool> {
        self.state
            .app_turns
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(chat)
            .copied()
    }

    /// What every call of a tool of the page asks. A call answers on the level of the place: a
    /// private one marks the place first, and a public one gets nothing from a private page.
    pub(super) fn gate(&self) -> PageGate {
        let state = Arc::downgrade(&self.state);
        let main = Arc::clone(&self.main);
        Arc::new(move |call| {
            let place = state.upgrade().map(|state| Self {
                state,
                main: Arc::clone(&main),
            });
            Box::pin(async move {
                match place {
                    Some(place) => place.admit(call).await,
                    None => Err(NOT_OF_THIS_PAGE.to_string()),
                }
            })
        })
    }

    async fn admit(&self, call: PageCall) -> Result<(), String> {
        if !privacy_tiers_enabled() {
            return Ok(());
        }
        let (Some(chat), Some(private)) = (call.chat, call.private) else {
            return Err(NOT_OF_THIS_PAGE.to_string());
        };
        if *chat != *self.main && self.running(&chat).is_none() {
            return Err(NOT_OF_THIS_PAGE.to_string());
        }
        let level = async {
            let place = self.is_private().await?;
            if private && !place {
                self.mark().await?;
            }
            Ok::<_, anyhow::Error>(place)
        };
        match level.await {
            Ok(true) if !private => Err(PAGE_IS_PRIVATE.to_string()),
            Ok(_) => Ok(()),
            Err(e) => {
                warn!(session = %self.main, "a tool of the page was refused: {}", biorouter::logging::error_kind(&e));
                Err(NOT_STORED.to_string())
            }
        }
    }
}

fn turn_reason(model: &AppProvider) -> String {
    format!("turn:{}", model.name())
}

/// A chat answers a page right now ([`AppState::app_turns`]).
struct Note {
    turns: Arc<Mutex<HashMap<String, bool>>>,
    chat: String,
}

impl Drop for Note {
    fn drop(&mut self) {
        self.turns
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.chat);
    }
}

/// How often a waiting turn looks at the lock again.
pub(super) const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(100);

/// How long a turn waits for the deletion that stopped it. One that failed leaves the chat.
const LONGEST_DELETION: std::time::Duration = std::time::Duration::from_secs(5);

/// One turn of the page. It holds the place's lock, and the model it was judged by.
///
/// ⚠ Declare it before the stream of the turn, so that the stream is dropped first.
pub(super) struct Turn {
    running: Option<[Note; 2]>,
    place: Place,
    chat: String,
    model: AppProvider,
    private: bool,
    pub(super) cancel: CancellationToken,
    bridge: UiBridge,
    finished: bool,
    locks: Option<Locks>,
}

impl Turn {
    /// The model the turn runs on.
    pub(super) fn model(&self) -> &AppProvider {
        &self.model
    }

    /// Who reads and writes a knowledge base while this turn runs.
    pub(super) fn reader(&self) -> KbCaller {
        self.model.reader(self.private)
    }

    /// Give `message` to the agent of the turn, on the model the turn was judged by.
    pub(super) async fn reply<'a>(
        &self,
        agent: &'a Agent,
        message: Message,
        max_turns: u32,
    ) -> Result<BoxStream<'a, Result<AgentEvent>>> {
        let config = SessionConfig {
            id: self.chat.clone(),
            schedule_id: None,
            max_turns: Some(max_turns),
            max_tool_calls: None,
            budget: None,
            retry_config: None,
            reasoning_effort: None,
        };
        self.model
            .for_one_turn(agent.reply(message, config, Some(self.cancel.clone())))
            .await
    }

    /// Let `profile` answer a question of this turn, in `chat` on `model`. It has to be on the
    /// level of the turn: a public one would be told what a private page holds, and the answer of
    /// a private one would reach a public model. The error is what the asking agent is told.
    pub(super) async fn consult<F: std::future::Future>(
        &self,
        profile: &str,
        chat: &str,
        model: Option<AppProvider>,
        answer: F,
    ) -> Result<F::Output, String> {
        let gone = self.place.if_chat_deleted(profile, chat, NOTHING_SENT);
        if let Some(why) = gone.await {
            return Err(why);
        }
        let model = model.ok_or_else(|| cannot_answer_without_a_model(Some(profile)))?;
        let private = self.place.runs_private(chat, &model).await.map_err(|e| {
            warn!(session = %chat, "a profile was not asked: {}", biorouter::logging::error_kind(&e));
            NOT_STORED.to_string()
        })?;
        if private != self.private {
            return Err(not_on_one_level(profile, self.private));
        }
        let _running = self.place.note(chat, private);
        Ok(model.for_one_turn(answer).await)
    }

    /// What the page is told when a chat of this turn was deleted while it answered: the answer
    /// ends there, and would look like one without words. `profile` is the one that answers. The
    /// stop comes before the row goes, so a deletion that has begun is waited for.
    pub(super) async fn if_deleted_meanwhile(&self, profile: Option<&str>) -> Option<String> {
        let asked = std::time::Instant::now();
        loop {
            let mut why = self.place.if_deleted(ANSWER_STOPPED).await;
            if let (None, Some(profile)) = (&why, profile) {
                let gone = self
                    .place
                    .if_chat_deleted(profile, &self.chat, ANSWER_STOPPED);
                why = gone.await;
            }
            let goes = self
                .locks
                .as_ref()
                .is_some_and(Locks::chat_is_being_deleted);
            if why.is_some() || !goes || asked.elapsed() >= LONGEST_DELETION {
                return why;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// End the turn, after what the page keeps of it was saved. A chat a person made public while
    /// a private model answered in it is private again: the answer is in it.
    pub(super) async fn finish(mut self) {
        if self.private {
            raise_again(&self.place, &self.chat, &turn_reason(&self.model)).await;
        }
        // Not before: the page can go away during that wait, and then the drop does it.
        self.finished = true;
    }
}

async fn raise_again(place: &Place, chat: &str, reason: &str) {
    for chat in [&*place.main, chat] {
        if let Err(e) = place.raise(chat, reason).await {
            warn!(session = %chat, "a chat was not classified again: {}", biorouter::logging::error_kind(&e));
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.bridge.clear_consult_handler();
        let _ = self.bridge.take_pending_output();
        if self.finished || !self.private {
            return;
        }
        // The page went away in the middle. The lock is kept until the rows are written, and with
        // it the note: the agent would still take words for this answer, and nobody reads them.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (place, chat, running, locks) = (
                self.place.clone(),
                std::mem::take(&mut self.chat),
                self.running.take(),
                self.locks.take(),
            );
            let reason = turn_reason(&self.model);
            runtime.spawn(async move {
                raise_again(&place, &chat, &reason).await;
                drop(running);
                drop(locks);
            });
        }
    }
}

/// The door between the page and a knowledge base.
pub(super) struct KbDoor {
    pub(super) place: Place,
    /// The model of the turn this page runs right now, if it runs one.
    pub(super) running: Option<KbCaller>,
    /// The main agent's own model, if it has one.
    pub(super) own: Option<KbCaller>,
}

impl KbDoor {
    /// Without a model the main agent reads and writes as a public one.
    fn own(&self) -> KbCaller {
        self.own.clone().unwrap_or_else(KbCaller::restricted)
    }

    /// Whether the base may be read and written here at all: by the agent that answers right now
    /// or by the main agent. A person reads the refusal on the page, so a public model gets
    /// other words than the ones an agent is told.
    pub(super) async fn reaches(&self, root: &std::path::Path, base: &str) -> Result<()> {
        let running = self.running.as_ref();
        if running.is_some_and(|running| running.can_reach(root, base)) {
            return Ok(());
        }
        let Err(refused) = self.own().assert_reachable(root, base) else {
            return Ok(());
        };
        Err(match &self.own {
            Some(own) if own.is_private() => refused,
            Some(_) => anyhow!(BASE_NEEDS_A_PRIVATE_MODEL),
            None => anyhow!(self
                .place
                .if_deleted(BASE_NOT_USED)
                .await
                .unwrap_or_else(|| BASE_NEEDS_A_MODEL.to_string())),
        })
    }

    /// Read a base for the page. The text of a private base makes the place private first, and is
    /// refused while a turn that may be on a public model runs.
    pub(super) async fn read(
        &self,
        knowledge: &KnowledgeService,
        base: &str,
        op: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let read = super::run_kb_read(knowledge, base, op, params).await?;
        // After the read, on the level the base has now.
        self.reaches(knowledge.root(), base)
            .await
            .map_err(|e| e.to_string())?;
        if privacy_tiers_enabled() && tier::is_private(knowledge.root(), base) {
            self.take(base).await?;
        }
        Ok(read)
    }

    async fn take(&self, base: &str) -> Result<(), String> {
        let not_stored = |e: anyhow::Error| {
            warn!(session = %self.place.main, "a private base was not read: {}", biorouter::logging::error_kind(&e));
            NOT_STORED.to_string()
        };
        if let Some(why) = self.place.if_deleted(BASE_NOT_USED).await {
            return Err(why);
        }
        if self.place.is_private().await.map_err(not_stored)? {
            // It can have become private while a public model answers, which still asks the page.
            return match self.place.running(&self.place.main) {
                Some(false) => Err(BASE_WHILE_PUBLIC.to_string()),
                _ => Ok(()),
            };
        }
        let Some(_locks) = self.place.try_lock(None, &CancellationToken::new()) else {
            return Err(match self.place.running(&self.place.main) {
                Some(false) => BASE_WHILE_PUBLIC,
                _ => BASE_WHILE_BUSY,
            }
            .to_string());
        };
        self.place.mark().await.map_err(not_stored)?;
        self.place
            .raise(&self.place.main, &format!("kb:{base}"))
            .await
            .map_err(not_stored)
    }

    /// Record who a save into `base` comes from, before it is written: everything the page holds
    /// may be in it. It is private when the place is, or the main agent's own model, or the model
    /// that answers right now.
    pub(super) async fn records_the_writer(
        &self,
        knowledge: &KnowledgeService,
        base: &str,
    ) -> Result<()> {
        if let Some(why) = self.place.if_deleted(BASE_NOT_USED).await {
            return Err(anyhow!(why));
        }
        let running = self.running.as_ref().filter(|running| running.is_private());
        let writer = running.cloned().unwrap_or_else(|| self.own());
        let private = writer.is_private() || self.place.is_private().await.context(NOT_STORED)?;
        knowledge
            .raise_tier_and_affiliation_async(base, private, writer.affiliation())
            .await
    }
}

/// How many loads of pages are remembered. A page whose load was dropped asks for a reload, as it
/// does after a restart.
const MAX_LOADS: usize = 1000;

/// The conversation of one load of a page, chosen by its first connection. Later connections of
/// the same load go on in it, whatever client id they send.
#[derive(Debug, Clone)]
pub(super) struct Seat {
    pub(super) chat: String,
    pub(super) client_id: Option<String>,
    /// The lasting notices this load has shown.
    pub(super) told: std::collections::HashSet<String>,
}

pub(super) type SeatOfLoad = Arc<tokio::sync::Mutex<Option<Seat>>>;

struct Load {
    app_id: String,
    value: String,
    seat: SeatOfLoad,
}

static LOADS: LazyLock<Mutex<VecDeque<Load>>> = LazyLock::new(Mutex::default);

fn loads() -> std::sync::MutexGuard<'static, VecDeque<Load>> {
    LOADS.lock().unwrap_or_else(|p| p.into_inner())
}

/// The token of one load of an application's page: the application's own token and a value of this
/// load. A page sends it back as it is, so an older SDK does too.
pub(super) fn token_of_a_load(app_id: &str, app_token: &str) -> String {
    let value = hex::encode(rand::random::<[u8; 16]>());
    let token = format!("{app_token}-{value}");
    let mut loads = loads();
    while loads.len() >= MAX_LOADS {
        loads.pop_front();
    }
    loads.push_back(Load {
        app_id: app_id.to_string(),
        value,
        seat: SeatOfLoad::default(),
    });
    token
}

/// The application's part of a page token.
pub(super) fn app_part(token: Option<&str>) -> Option<&str> {
    token.map(|token| token.split_once('-').map_or(token, |(app, _)| app))
}

/// The load a page token belongs to, when this daemon served it.
pub(super) fn load_of(app_id: &str, token: Option<&str>) -> Option<SeatOfLoad> {
    let (_, value) = token?.split_once('-')?;
    loads()
        .iter()
        .find(|load| load.app_id == app_id && crate::routes::secret_matches(value, &load.value))
        .map(|load| Arc::clone(&load.seat))
}

/// Forget the loads of a deleted application.
pub(super) fn forget_loads(app_id: &str) {
    loads().retain(|load| load.app_id != app_id);
}

/// Whether `chat` is one of the chats of the place this load shows.
pub(super) async fn shows(state: &Arc<AppState>, seat: &SeatOfLoad, chat: &str) -> bool {
    let Some(main) = seat.lock().await.as_ref().map(|seat| seat.chat.clone()) else {
        return false;
    };
    if main == chat {
        return true;
    }
    match state.session_manager().get_session(chat, false).await {
        Ok(row) => Record::of(&row).is_some_and(|record| record.main == main),
        Err(_) => false,
    }
}

/// The conversation this load shows, once its first connection has chosen one.
pub(super) async fn place_of(state: &Arc<AppState>, seat: &SeatOfLoad) -> Option<Place> {
    let seat = seat.lock().await;
    seat.as_ref().map(|seat| Place::new(state, &seat.chat))
}

/// Whether a page may go on in this chat after its connection was lost.
pub(super) fn may_go_on_in(row: &Session) -> bool {
    next_turn::is_of_an_application(row)
}

#[cfg(test)]
mod tests {
    use super::super::app_provider_bind::adopt_for_test;
    use super::super::tests::privacy_task24::{is_kept_public, tiered};
    use super::*;
    use crate::state::CancelledBy;
    use biorouter::privacy::ProviderTier;
    use biorouter::session::SessionType;
    use biorouter_mcp::agent_drafter::control::{EvidenceEntry, EvidenceStatus};
    use biorouter_mcp::knowledge::affiliation::{CallerAffiliation, KbAffiliation};
    use std::time::Duration;

    const SHORT: Duration = Duration::from_millis(250);

    fn a_public_model() -> Option<AppProvider> {
        Some(adopt_for_test(tiered("anthropic", ProviderTier::Public)))
    }

    fn a_private_model() -> Option<AppProvider> {
        Some(adopt_for_test(tiered("versa_azure", ProviderTier::Private)))
    }

    fn reader(private: bool) -> KbCaller {
        KbCaller::new(private, Default::default())
    }

    /// A conversation with no turn yet, and its page.
    async fn a_place() -> (Place, UiBridge) {
        let state = AppState::new().await.unwrap();
        let place = Place::new(&state, &a_chat(&state).await);
        place.open_as(true, Some(false)).await.unwrap();
        (place, UiBridge::new())
    }

    async fn a_chat(state: &Arc<AppState>) -> String {
        let sessions = state.session_manager();
        let dir = std::env::temp_dir();
        let row = sessions.create_session(dir, "app:place".into(), SessionType::User);
        row.await.unwrap().id
    }

    fn the_manifest() -> Manifest {
        serde_json::from_value(serde_json::json!({
            "id": "place", "title": "", "kind": "static", "entry": "index.html",
            "created_at": 0, "updated_at": 0,
        }))
        .unwrap()
    }

    impl Place {
        async fn open_as(&self, is_new: bool, private_model: Option<bool>) -> Result<(), Notice> {
            let model = async move { private_model };
            self.open(&the_manifest(), is_new, None, true, model, SHORT)
                .await
        }

        async fn row(&self) -> Session {
            let row = self.sessions().get_session(&self.main, false).await;
            row.unwrap()
        }

        /// The row of the main chat is private, and so is the mark, which stays when a person
        /// makes the chat public. Read before anything asks the place, which adds the mark.
        async fn says_so_twice(&self) {
            let row = self.row().await;
            assert!(row.privacy_tier.is_private(), "the row");
            assert!(is_marked(&row), "the mark");
        }

        /// One turn of the main agent, from its lock to its end.
        async fn turn(&self, bridge: &UiBridge, model: Option<AppProvider>) -> Result<(), Notice> {
            let cancel = CancellationToken::new();
            let locks = self.try_lock(None, &cancel).unwrap();
            let started = self
                .start(locks, &self.main, None, model, bridge, cancel)
                .await;
            started?.0.finish().await;
            Ok(())
        }
    }

    /// Whichever comes first, a turn on a public model and the text of a private base are never
    /// in the place together.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_public_turn_and_a_private_base_never_meet() {
        for round in 0..40 {
            let (place, bridge) = a_place().await;
            let door = KbDoor {
                place: place.clone(),
                running: None,
                own: Some(reader(true)),
            };
            let starts = async {
                if round % 4 == 1 {
                    tokio::time::sleep(Duration::from_micros(200 * round)).await;
                }
                let cancel = CancellationToken::new();
                let locks = place.try_lock(None, &cancel)?;
                let model = a_public_model();
                let started = place.start(locks, &place.main, None, model, &bridge, cancel);
                started.await.ok()
            };
            let takes = async {
                if round % 2 == 0 {
                    tokio::task::yield_now().await;
                }
                door.take("base").await
            };
            let (turn, taken) = tokio::join!(starts, takes);
            assert!(turn.is_none() || taken.is_err(), "round {round}");
            if taken.is_ok() {
                place.says_so_twice().await;
            }
            drop(turn);
            // The other one gets its turn, and the rule holds again.
            let public = place.turn(&bridge, a_public_model()).await;
            assert_eq!(public.is_err(), taken.is_ok(), "round {round}");
            door.take("base").await.unwrap();
            place.says_so_twice().await;
        }
    }

    /// A chat somebody else raised makes the place private, and the page remembers it.
    #[tokio::test]
    async fn the_level_of_any_chat_is_the_level_of_the_place() {
        let (place, bridge) = a_place().await;
        let critic = a_chat(&place.state).await;
        place.join("critic", &critic).await.unwrap();
        assert!(!place.is_private().await.unwrap());
        place.raise(&critic, "mcp:chart").await.unwrap();
        let refused = place.turn(&bridge, a_public_model()).await.unwrap_err();
        assert_eq!(refused.text, MAIN_IS_PUBLIC);
        assert_eq!(place.profile_chat("critic").await.unwrap().id, critic);
        // Its row is gone with the chat. What it left on the page is not.
        place.sessions().delete_session(&critic).await.unwrap();
        assert!(place.is_private().await.unwrap());
        assert!(place.profile_chat("critic").await.is_none());
    }

    /// A deleted profile chat that was public has no level, and is no error.
    #[tokio::test]
    async fn a_deleted_profile_chat_does_not_block_the_place() {
        let (place, bridge) = a_place().await;
        let critic = a_chat(&place.state).await;
        place.join("critic", &critic).await.unwrap();
        place.sessions().delete_session(&critic).await.unwrap();
        place.turn(&bridge, a_public_model()).await.unwrap();
    }

    /// A page that opens shows what the conversation holds, so it keeps the level of that moment.
    #[tokio::test]
    async fn a_page_remembers_the_level_it_was_opened_on() {
        let (place, _) = a_place().await;
        place.raise(&place.main, "mcp:chart").await.unwrap();
        place.open_as(false, Some(false)).await.unwrap();
        place.says_so_twice().await;
    }

    /// A chat is in one place. One that is recorded elsewhere too, or an ordinary chat that got
    /// the id of a deleted one, does not count where it only once was.
    #[tokio::test]
    async fn a_profile_chat_is_in_one_place() {
        let (place, _) = a_place().await;
        let next = Place::new(&place.state, &a_chat(&place.state).await);
        let critic = a_chat(&place.state).await;
        place.join("critic", &critic).await.unwrap();
        next.join("critic", &critic).await.unwrap();
        place.raise(&critic, "mcp:chart").await.unwrap();
        assert!(next.is_private().await.unwrap());
        assert_eq!(next.profile_chat("critic").await.unwrap().id, critic);
        assert!(!place.is_private().await.unwrap());
        assert!(place.profile_chat("critic").await.is_none());
    }

    /// A public decision model keeps its chat public on a private model, so its turns are public
    /// ones here as well.
    #[tokio::test]
    async fn a_chat_that_is_kept_public_answers_as_a_public_one() {
        let (place, bridge) = a_place().await;
        is_kept_public(place.sessions(), &place.main).await;
        place.turn(&bridge, a_private_model()).await.unwrap();
        assert!(!place.is_private().await.unwrap());
    }

    /// A copy of a chat has the record of the original, and is in no place.
    #[tokio::test]
    async fn a_copy_of_a_chat_does_not_count() {
        let (place, _) = a_place().await;
        place.mark().await.unwrap();
        let record = place.row().await.extension_data;
        let copy = a_chat(&place.state).await;
        let written = place.sessions().update_extension_data(&copy, |data| {
            *data = record;
            Ok(())
        });
        written.await.unwrap().unwrap();
        let copy = Place::new(&place.state, &copy);
        assert!(!copy.is_private().await.unwrap());
        assert!(!is_marked(&copy.row().await));
        assert!(!shows(&place.state, &a_seat(&place), &copy.main).await);
        assert!(shows(&place.state, &a_seat(&place), &place.main).await);
    }

    fn a_seat(place: &Place) -> SeatOfLoad {
        Arc::new(tokio::sync::Mutex::new(Some(Seat {
            chat: place.main.to_string(),
            client_id: None,
            told: Default::default(),
        })))
    }

    /// A conversation from before the mark, whose page has a saved state: private when the main
    /// agent's own model is, asked once, and after the turn that runs.
    #[tokio::test]
    async fn an_older_conversation_is_asked_once() {
        let state = AppState::new().await.unwrap();
        for private in [false, true] {
            let place = Place::new(&state, &a_chat(&state).await);
            let running = place.try_lock(None, &CancellationToken::new()).unwrap();
            let refused = place.open_as(false, Some(private)).await.unwrap_err();
            assert_eq!(refused.text, BUSY);
            drop(running);
            place.open_as(false, Some(private)).await.unwrap();
            assert_eq!(place.is_private().await.unwrap(), private);
            assert_eq!(place.row().await.privacy_tier.is_private(), private);
            // The answer is stored: another model later does not change it.
            place.open_as(false, Some(!private)).await.unwrap();
            assert_eq!(place.is_private().await.unwrap(), private);
        }
    }

    /// Nobody knows whether the model was private. That is not asked of a chat that is private
    /// itself, and nothing is stored of any other one.
    #[tokio::test]
    async fn an_older_conversation_of_an_unknown_model_does_not_open() {
        let state = AppState::new().await.unwrap();
        let place = Place::new(&state, &a_chat(&state).await);
        let refused = place.open_as(false, None).await.unwrap_err();
        assert_eq!(refused, model_is_gone());
        let record = Record::of(&place.row().await).unwrap_or_default();
        assert!(!record.opened && !record.private, "{record:?}");
        place.raise(&place.main, "mcp:chart").await.unwrap();
        place.open_as(false, None).await.unwrap();
        place.says_so_twice().await;
    }

    /// The same when one of its profiles has a private chat. The place does not know the chat
    /// yet: Biorouter 1.96.0 or earlier found it by its key.
    #[tokio::test]
    async fn an_older_conversation_with_a_private_profile_is_private() {
        let state = AppState::new().await.unwrap();
        for private in [false, true] {
            let place = Place::new(&state, &a_chat(&state).await);
            let keys = format!("app:place:{}:", place.main);
            let key = format!("{keys}critic");
            let dir = std::env::temp_dir();
            let critic = state.session_manager().get_or_create_by_external_key(
                &key,
                dir,
                "app:place".into(),
                SessionType::User,
            );
            let (critic, _) = critic.await.unwrap();
            if private {
                place.raise(&critic.id, "turn:versa_azure").await.unwrap();
            }
            let model = async { Some(false) };
            let manifest = the_manifest();
            let opened = place.open(&manifest, false, Some(keys), true, model, SHORT);
            opened.await.unwrap();
            let row = place.row().await;
            assert_eq!(is_marked(&row), private);
            // Its words are private too, not only its page.
            assert_eq!(row.privacy_tier.is_private(), private);
        }
    }

    /// The questions of an answer end with it: nobody listens for a profile, and the result a
    /// page waited for is not given by a later answer. What a profile missed before is not
    /// missing for ever.
    #[tokio::test]
    async fn a_turn_takes_its_questions_along() {
        let (place, bridge) = a_place().await;
        bridge.record_evidence(EvidenceEntry {
            profile: "critic".into(),
            status: EvidenceStatus::InsufficientData,
            missing: vec!["the cohort".into()],
        });
        let cancel = CancellationToken::new();
        let locks = place.try_lock(None, &cancel).unwrap();
        let started = place.start(locks, &place.main, None, a_public_model(), &bridge, cancel);
        let (turn, consults) = started.await.unwrap();
        assert!(bridge.evidence().is_empty());
        bridge.set_pending_output("the-call".into(), None);
        assert!(!consults.is_closed());
        drop(turn);
        assert!(consults.is_closed());
        assert!(bridge.take_pending_output().is_none());
    }

    /// Deleting a chat stops its answer first and takes the row a moment later. The turn waits for
    /// that and says it. After any other stop the chat is there.
    #[tokio::test]
    async fn a_turn_says_that_its_chat_was_deleted_meanwhile() {
        for by in [CancelledBy::Person, CancelledBy::Deletion] {
            let (place, bridge) = a_place().await;
            let cancel = CancellationToken::new();
            let locks = place.try_lock(None, &cancel).unwrap();
            let model = a_private_model();
            let turn = place.start(locks, &place.main, None, model, &bridge, cancel.clone());
            let (turn, _consults) = turn.await.unwrap();
            place.state.cancel_turn_waitable(&place.main, None, by);
            assert!(cancel.is_cancelled());
            let deletes = async {
                if by == CancelledBy::Deletion {
                    tokio::time::sleep(LOOK_AGAIN / 2).await;
                    place.sessions().delete_session(&place.main).await.unwrap();
                }
            };
            let (why, ()) = tokio::join!(turn.if_deleted_meanwhile(None), deletes);
            let says = why.is_some_and(|why| why.contains("deleted, so the answer was stopped"));
            assert_eq!(says, by == CancelledBy::Deletion);
        }
    }

    /// The page's tools answer an agent of the place that says what it runs on.
    #[tokio::test]
    async fn the_tools_of_the_page_ask_the_place() {
        let (place, _) = a_place().await;
        let gate = place.gate();
        let call = |chat: &str, private| PageCall {
            chat: Some(chat.to_string()),
            private,
        };
        assert_eq!(
            gate(PageCall::default()).await.unwrap_err(),
            NOT_OF_THIS_PAGE
        );
        let main = &place.main;
        assert_eq!(gate(call(main, None)).await.unwrap_err(), NOT_OF_THIS_PAGE);
        let critic = a_chat(&place.state).await;
        place.join("critic", &critic).await.unwrap();
        // A profile outside a turn of the page: a message of the desktop into its chat.
        let outside = gate(call(&critic, Some(true))).await.unwrap_err();
        assert_eq!(outside, NOT_OF_THIS_PAGE);
        gate(call(main, Some(false))).await.unwrap();
        assert!(!place.is_private().await.unwrap());
        {
            let _running = place.note(&critic, true);
            gate(call(&critic, Some(true))).await.unwrap();
        }
        assert!(place.is_private().await.unwrap());
        gate(call(main, Some(true))).await.unwrap();
        let public = gate(call(main, Some(false))).await.unwrap_err();
        assert_eq!(public, PAGE_IS_PRIVATE);
    }

    /// The page goes away in the middle of a private answer, or while the turn ends. The chats
    /// that hold the answer are private before anything else starts in them.
    #[tokio::test]
    async fn a_turn_that_is_dropped_classifies_its_chats() {
        for at_its_end in [false, true] {
            a_dropped_turn_classifies_its_chats(at_its_end).await;
        }
    }

    async fn a_dropped_turn_classifies_its_chats(at_its_end: bool) {
        let (place, bridge) = a_place().await;
        let critic = a_chat(&place.state).await;
        place.join("critic", &critic).await.unwrap();
        let cancel = CancellationToken::new();
        let locks = place.try_lock(Some(&critic), &cancel).unwrap();
        let model = a_private_model();
        let turn = place.start(locks, &critic, Some("critic"), model, &bridge, cancel);
        let (turn, _consults) = turn.await.unwrap();
        place.says_so_twice().await;
        assert_eq!(place.running(&critic), Some(true));
        if at_its_end {
            let mut ending = Box::pin(turn.finish());
            assert!(futures::poll!(&mut ending).is_pending());
        } else {
            drop(turn);
        }
        assert_eq!(place.running(&critic), Some(true));
        let ended = async {
            while place
                .try_lock(Some(&critic), &CancellationToken::new())
                .is_none()
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), ended)
            .await
            .expect("the locks are given back");
        assert_eq!(place.running(&critic), None);
        assert!(place.row().await.privacy_tier.is_private());
        let critic = place.profile_chat("critic").await.unwrap();
        assert!(critic.privacy_tier.is_private());
    }

    /// While a turn runs, a base that is private is refused with the reason, and one that a
    /// private conversation saves into becomes private.
    #[tokio::test]
    async fn a_base_follows_the_place() {
        let (place, bridge) = a_place().await;
        let root = tempfile::TempDir::new().unwrap();
        let knowledge = KnowledgeService::new(root.path().to_path_buf());
        knowledge.create_base("notes", "notes", None).unwrap();
        let door = |running: Option<bool>, own: bool| KbDoor {
            place: place.clone(),
            running: running.map(reader),
            own: Some(reader(own)),
        };
        let cancel = CancellationToken::new();
        let locks = place.try_lock(None, &cancel).unwrap();
        assert_eq!(
            door(None, true).take("notes").await.unwrap_err(),
            BASE_WHILE_BUSY
        );
        let started = place
            .start(locks, &place.main, None, a_public_model(), &bridge, cancel)
            .await
            .unwrap();
        assert_eq!(
            door(None, true).take("notes").await.unwrap_err(),
            BASE_WHILE_PUBLIC
        );
        // A chat of the conversation became private meanwhile. The turn is still a public one,
        // and it can still ask the person or the page.
        place.mark().await.unwrap();
        assert_eq!(
            door(None, true).take("notes").await.unwrap_err(),
            BASE_WHILE_PUBLIC
        );
        started.0.finish().await;
        door(None, true).take("notes").await.unwrap();

        // The words a person reads on the page, for the one agent that has none of the bases.
        tier::raise_unlocked(root.path(), "notes", true).unwrap();
        let shut = door(None, false).reaches(root.path(), "notes").await;
        let shut = shut.unwrap_err();
        assert_eq!(shut.to_string(), BASE_NEEDS_A_PRIVATE_MODEL);
        // The same when it became private only while it was read.
        let read = door(None, false)
            .read(&knowledge, "notes", "history", &serde_json::json!({}))
            .await;
        assert_eq!(read.unwrap_err(), BASE_NEEDS_A_PRIVATE_MODEL);
        door(Some(true), false)
            .reaches(root.path(), "notes")
            .await
            .unwrap();

        // Without a model a person is told to choose one, unless the conversation is gone.
        let without_a_model = || KbDoor {
            own: None,
            ..door(None, false)
        };
        let shut = without_a_model().reaches(root.path(), "notes").await;
        assert_eq!(shut.unwrap_err().to_string(), BASE_NEEDS_A_MODEL);
        place.sessions().delete_session(&place.main).await.unwrap();
        let gone = place.if_deleted(BASE_NOT_USED).await.unwrap();
        let shut = without_a_model().reaches(root.path(), "notes").await;
        assert_eq!(shut.unwrap_err().to_string(), gone);
        // It was deleted while the base was read, or before something is saved into the base.
        assert_eq!(door(None, true).take("notes").await.unwrap_err(), gone);
        let saved = door(None, true)
            .records_the_writer(&knowledge, "notes")
            .await;
        assert_eq!(saved.unwrap_err().to_string(), gone);
    }

    /// A base takes the level and the institution of everything the page may hold.
    #[tokio::test]
    async fn a_base_records_who_wrote_into_it() {
        let (place, _) = a_place().await;
        let root = tempfile::TempDir::new().unwrap();
        let knowledge = KnowledgeService::new(root.path().to_path_buf());
        for base in ["public", "running", "page"] {
            knowledge.create_base(base, base, None).unwrap();
        }
        let saves = |running: Option<KbCaller>, base: &'static str| {
            let door = KbDoor {
                place: place.clone(),
                running,
                own: Some(reader(false)),
            };
            let knowledge = &knowledge;
            async move { door.records_the_writer(knowledge, base).await.unwrap() }
        };
        saves(Some(reader(false)), "public").await;
        assert!(!tier::is_private(root.path(), "public"));
        // A profile answers on the model of an institution, beside a public main agent.
        let ucsf = CallerAffiliation::Institution("ucsf".to_string());
        saves(Some(KbCaller::new(true, ucsf)), "running").await;
        assert!(tier::is_private(root.path(), "running"));
        assert_eq!(
            tier::affiliation(root.path(), "running"),
            KbAffiliation::Owners(["ucsf".to_string()].into())
        );
        // Nothing answers, and the page holds private text.
        place.mark().await.unwrap();
        saves(None, "page").await;
        assert!(tier::is_private(root.path(), "page"));
    }

    /// With the levels switched off nothing is refused and nothing is marked. One turn at a time
    /// stays.
    #[tokio::test]
    async fn with_the_levels_off_only_the_lock_is_left() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (place, bridge) = a_place().await;
        place.mark().await.unwrap();
        biorouter_mcp::privacy_toggle::set_privacy_tiers_enabled(false);
        let cancel = CancellationToken::new();
        let locks = place.try_lock(None, &cancel).unwrap();
        assert!(place.try_lock(None, &cancel).is_none());
        let started = place
            .start(locks, &place.main, None, a_public_model(), &bridge, cancel)
            .await
            .unwrap();
        place.gate()(PageCall::default()).await.unwrap();
        started.0.finish().await;
        place.turn(&bridge, a_private_model()).await.unwrap();
        assert!(!place.row().await.privacy_tier.is_private());
    }

    /// Nothing in the routes gives a turn to an agent, or reads a base for a page, but through
    /// the place. [`super::super::run_bounded_turn`] is the answer to a consult, and its one
    /// caller hands it to [`Turn::consult`].
    #[test]
    fn a_turn_and_a_read_go_through_the_place() {
        let source = include_str!("../apps.rs");
        let (production, _) = source.split_once("\nmod tests {").unwrap();
        let count = |needle: &str| {
            production
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .map(|line| line.matches(needle).count())
                .sum::<usize>()
        };
        // `Turn::reply` on the page's own turn, and the reply inside `run_bounded_turn`.
        assert_eq!(count(".reply("), 2);
        assert_eq!(count(".reply(&turn_agent"), 1);
        assert_eq!(count("run_bounded_turn("), 2);
        assert_eq!(count("asking.consult("), 1);
        assert_eq!(count("run_kb_read("), 1, "its definition");
    }
}
