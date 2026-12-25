//! What a chat's next turn runs with, for a caller that would start it from
//! outside the chat (issue #56).
//!
//! A chat's stored mark says what the chat holds. It is raised when a private
//! model runs a turn there, not when that model is chosen, so a chat can be
//! marked public while its next turn would run with private capability. A caller
//! that can reach only public work may not start such a turn, or change such a
//! chat, so the gates on those writes ask [`next_turn_is_public`] beside the mark.
//!
//! It is a prediction, so it fails closed: no answer is "not public". The turn
//! asks once more as it samples its model ([`public_only`]).

use std::cell::RefCell;
use std::future::Future;
use std::sync::Arc;

use biorouter_mcp::agent_drafter::store::Manifest;

use super::{decision_axes, ProviderTier};
use crate::agents::agent::{row_names_another_binding, Agent};
use crate::providers::base::Provider;
use crate::session::Session;

/// Whether the next turn of the chat `row` describes would run with public
/// capability. `live` is the chat's live agent, when this process holds one.
///
/// The model that counts is the live binding, else the one the row records, else
/// the configured default, which is what an unbound chat is given. A live binding
/// that is private counts even when the row names another model: the rebind to the
/// row's model can fail, and then the live one runs.
///
/// A chat a person made public by a decision model (DR-33), and a public chat's
/// own subagent, run every turn with public capability whatever their model.
/// That is read from the row and not from the live slot, because the slot takes
/// the row's decision models at the bind and as a turn starts, so between turns
/// it can be behind the row.
pub async fn next_turn_is_public(row: &Session, live: Option<&Agent>) -> bool {
    if is_kept_public(row) {
        return true;
    }
    if let Some(agent) = live {
        if let Some(bound) = agent.bound_model_provider().await {
            if bound.tier().is_private() {
                return false;
            }
            if !row_names_another_binding(row, bound.as_ref()) {
                return true;
            }
        }
    }
    recorded_model_is_public(
        row.provider_name.as_deref(),
        row.model_config
            .as_ref()
            .map(|config| config.model_name.as_str()),
    )
    .await
}

/// Whether the chat `row` describes runs every turn with public capability, whatever its model.
fn is_kept_public(row: &Session) -> bool {
    decision_axes::from_row(row).lowers(ProviderTier::Private)
}

/// Whether a turn of the chat `row` describes runs with private capability on `model`.
pub fn is_private_on(row: &Session, model: &dyn Provider) -> bool {
    model.tier().is_private() && !is_kept_public(row)
}

/// [`next_turn_is_public`] for a chat that does not exist yet: whether the
/// configured default model is public.
pub async fn default_model_is_public() -> bool {
    recorded_model_is_public(None, None).await
}

/// Whether the chat `row` describes has no model to run a turn on: none is bound,
/// recorded or configured.
///
/// [`next_turn_is_public`] is false there, since it has no answer. A caller that
/// starts the turn under [`public_only`] may treat such a chat as public: the turn
/// ends saying that no provider is set, and Gate B ends it if a private one was
/// set in the meantime.
pub async fn has_no_model(row: &Session, live: Option<&Agent>) -> bool {
    let bound = match live {
        Some(agent) => agent.bound_model_provider().await.is_some(),
        None => false,
    };
    !bound
        && row.provider_name.is_none()
        && crate::config::Config::global()
            .get_biorouter_provider()
            .is_err()
}

/// Whether the model the chat `row` records runs with private capability there, for one that
/// cannot be built now: its key is missing, say, or its program is. `None` when Biorouter does
/// not know its provider any more, so that nobody can tell.
pub async fn recorded_model_is_private(row: &Session) -> Option<bool> {
    if is_kept_public(row) {
        return Some(false);
    }
    let model = row.model_config.as_ref();
    let model = model.map(|config| config.model_name.as_str());
    let tier = recorded_tier(Some(row.provider_name.as_deref()?), model).await?;
    Some(tier.is_private())
}

async fn recorded_model_is_public(provider: Option<&str>, model: Option<&str>) -> bool {
    recorded_tier(provider, model).await == Some(ProviderTier::Public)
}

/// The tier of a model known only by name, from its provider's metadata. Nothing
/// is built and nothing is contacted. `None` when no provider has that name.
async fn recorded_tier(provider: Option<&str>, model: Option<&str>) -> Option<ProviderTier> {
    let config = crate::config::Config::global();
    let provider = provider
        .map(str::to_string)
        .or_else(|| config.get_biorouter_provider().ok())?;
    let model = model
        .map(str::to_string)
        .or_else(|| config.get_biorouter_model().ok())?;
    let known = crate::providers::providers().await;
    let (metadata, kind) = known
        .into_iter()
        .find(|(metadata, _)| metadata.name == provider)?;
    Some(crate::model_setup::preview::preview_axes(&metadata, kind, &model).tier)
}

tokio::task_local! {
    static PUBLIC_ONLY: ();
    static TURN_MODEL: RefCell<Option<Arc<dyn Provider>>>;
}

/// Open a turn that may run only as a public one: `opening` is the
/// `Agent::reply` call, and Gate B, which runs inside it, ends the turn when the
/// model it samples is private.
///
/// The scope is the opening alone. A message the person adds to the same turn
/// later is theirs, and is not under it.
pub async fn public_only<F: Future>(opening: F) -> F::Output {
    PUBLIC_ONLY.scope((), opening).await
}

/// Whether the turn being opened here may run only as a public one.
pub(crate) fn is_public_only() -> bool {
    PUBLIC_ONLY.try_with(|()| ()).is_ok()
}

/// Open a turn that runs on `model` and on nothing else, whatever the chat's row
/// names: `opening` is the `Agent::reply` call. The model is the turn's alone.
/// The row keeps the one it names, and the agent has it back when the turn's
/// stream is dropped.
///
/// The caller judged `model` for this turn. Gate B refuses the turn when the
/// chat's own mark does not admit it, and puts no other model in its place.
pub async fn on_model<F: Future>(model: Arc<dyn Provider>, opening: F) -> F::Output {
    TURN_MODEL.scope(RefCell::new(Some(model)), opening).await
}

/// The model the turn being opened here was started on, for the one that asks
/// first. A turn that opens another one inside its own opening does not pass it on.
pub(crate) fn take_turn_model() -> Option<Arc<dyn Provider>> {
    TURN_MODEL
        .try_with(|model| model.borrow_mut().take())
        .ok()
        .flatten()
}

/// The mark the daemon writes on every chat of an application, in its
/// `extension_data`: the key and the version.
pub const APPLICATION_MARK: (&str, &str) = ("brsdk_app", "1");

/// What the daemon records on such a chat about its conversation: the key and the version. `chat`
/// in it is the id of the chat it was written on.
pub const PLACE_RECORD: (&str, &str) = ("brsdk_place", "1");

/// What the daemon's key and its name for a chat of an application begin with. The id of the
/// application follows.
const OF_AN_APPLICATION: &str = "app:";

/// Whether `said` is `name`, or goes on after it with a colon. An id has no colon in it, so
/// "notes" is not "notes-2". What a browser chose as its client id comes last and can have any.
fn begins_with(said: &str, name: &str) -> bool {
    said.strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// The mark of `row`, `<id>[:<app_uid>]`. A chat from before the mark has its key instead, which
/// nothing changes: `<id>[:<app_uid>]:<client>[:<profile>]`.
fn marked_or_keyed(row: &Session) -> Option<&str> {
    let (key, version) = APPLICATION_MARK;
    let mark = row.extension_data.get_extension_state(key, version);
    let key = row.external_key.as_deref();
    mark.and_then(|mark| mark.as_str())
        .or_else(|| key?.strip_prefix(OF_AN_APPLICATION))
}

/// The daemon's name for a chat of an application, `<id>[:<profile>]`, until a title replaces it.
/// A chat has nothing else when its page sent no client id.
fn named(row: &Session) -> Option<&str> {
    row.name.strip_prefix(OF_AN_APPLICATION)
}

/// Whether `row` is a chat of `app`, and not of one that had the same id before.
pub fn is_a_chat_of(row: &Session, app: &Manifest) -> bool {
    match marked_or_keyed(row) {
        Some(said) => begins_with(said, &app.scope()),
        None => named(row).is_some_and(|said| begins_with(said, &app.id)),
    }
}

/// Whether `row`, a chat that used a tool of an application, can be a chat of `app`. It is asked
/// where a wrong no shows private files to a public model, so a chat of one that had the same id
/// before counts, and one that does not say whose it is.
pub(super) fn can_be_a_chat_of(row: &Session, app: &Manifest) -> bool {
    let said = marked_or_keyed(row).or_else(|| named(row));
    said.is_none_or(|said| begins_with(said, &app.id))
}

/// Whether `row` is a chat of an application. The model of its turn holds until
/// the turn ends, because the page and the other chats of the application were
/// judged by it. A copy or a branch of such a chat has its marks and no page: it
/// is an ordinary chat. One of a chat without the record, whose page was not
/// opened since the record exists or only with the master switch off, looks like
/// the original and is held too. A chat from before the marks has a key, which a
/// copy does not.
pub fn is_of_an_application(row: &Session) -> bool {
    let recorded = |(key, version)| row.extension_data.get_extension_state(key, version);
    let key = row.external_key.as_deref();
    key.is_some_and(|key| key.starts_with(OF_AN_APPLICATION))
        || recorded(APPLICATION_MARK).is_some()
            && recorded(PLACE_RECORD).is_none_or(|place| place["chat"] == row.id.as_str())
}
