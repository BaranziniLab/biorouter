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

use std::future::Future;

use super::{decision_axes, ProviderTier};
use crate::agents::agent::{row_names_another_binding, Agent};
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
    if decision_axes::from_row(row).lowers(ProviderTier::Private) {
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

/// The tier of a model known only by name, from its provider's metadata. Nothing
/// is built and nothing is contacted.
async fn recorded_model_is_public(provider: Option<&str>, model: Option<&str>) -> bool {
    let config = crate::config::Config::global();
    let provider = provider
        .map(str::to_string)
        .or_else(|| config.get_biorouter_provider().ok());
    let model = model
        .map(str::to_string)
        .or_else(|| config.get_biorouter_model().ok());
    let (Some(provider), Some(model)) = (provider, model) else {
        return false;
    };
    crate::providers::providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name == provider)
        .is_some_and(|(metadata, kind)| {
            crate::model_setup::preview::preview_axes(&metadata, kind, &model).tier
                == ProviderTier::Public
        })
}

tokio::task_local! {
    static PUBLIC_ONLY: ();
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
