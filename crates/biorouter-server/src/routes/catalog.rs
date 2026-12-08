//! `GET /catalog/*` — how a client learns the extension catalogue moved (#112).
//!
//! One long poll, deliberately, rather than a second socket. Every inventory in
//! the app already refetches over HTTP; what was missing was the *signal* to do
//! it, and a parked GET delivers that with no new transport, no reconnect logic
//! of its own, and no ordering to keep in step with the session stream.
//!
//! A daemon restart is handled by the shape rather than by a special case: the
//! revision resets to 0, so a client holding a higher number sees a *lower* one
//! come back and refetches.
//!
//! A chat-scoped settings delta (`this_chat.effort`, a chat's auto-compaction or
//! usage limit) names its chat and, for a window-owned one, carries the value.
//! It is shown only to a caller `GET /sessions` would show that chat to
//! (`HttpCaller::lists_session`, on the chat's row as it is now), and a delta
//! withheld from the caller never answers the poll early (agent-settings S4). A machine-wide
//! window delta whose value is a secret or a free-form identifier (the microphone's device id)
//! is withheld the same way from a caller without private standing
//! (`settings::window::withheld_from_public`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::{extract::Query, extract::State, http::HeaderMap, routing::get, Json, Router};
use biorouter::catalog::{CatalogChanged, CatalogDelta, CatalogEvents};
use biorouter::privacy::SessionClassification;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::routes::session_reach::HttpCaller;

use crate::state::AppState;

/// The longest a poll parks before answering with "nothing yet".
///
/// Under the 30s most proxies and clients give up at, and long enough that an
/// idle app is not re-establishing a request every few seconds.
const MAX_WAIT: Duration = Duration::from_secs(25);

#[derive(Debug, Deserialize, IntoParams)]
pub struct CatalogChangesQuery {
    /// The last revision this client applied. `0` (or absent) means "tell me
    /// the current revision", which is how a fresh client establishes a
    /// baseline without a refetch.
    #[serde(default)]
    since: u64,
    /// How long to park, in milliseconds. Clamped to [`MAX_WAIT`].
    #[serde(default)]
    timeout_ms: Option<u64>,
}

/// Wait for the extension/skill catalogue to change, then say what changed.
///
/// Returns immediately when the caller is already behind. A timeout is not an
/// error: the body carries the current revision and the caller polls again.
///
/// ⚠ **`truncated` is not advisory.** It means the caller fell further behind
/// than the daemon's buffer holds, so `changes` is a partial history. Applying
/// it and believing yourself current is the stale-inventory bug this endpoint
/// exists to end, one layer down. Refetch instead.
#[utoipa::path(
    get,
    path = "/catalog/changes",
    params(CatalogChangesQuery),
    responses(
        (status = 200, description = "The catalogue delta since `since`", body = CatalogDelta),
        (status = 401, description = "Unauthorized - invalid secret key"),
    )
)]
pub async fn catalog_changes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<CatalogChangesQuery>,
) -> Json<CatalogDelta> {
    let wait = query
        .timeout_ms
        .map(Duration::from_millis)
        .unwrap_or(MAX_WAIT)
        .min(MAX_WAIT);
    let events = CatalogEvents::global();
    // Resolved once for the life of the poll. A caller admitted to a private chat is
    // admitted to every chat, so it is answered without reading a row.
    let caller = crate::routes::session_reach::http_caller(&headers).await;
    if caller.lists_session(SessionClassification::Private) {
        return Json(events.wait_for_change(query.since, wait).await);
    }
    let deadline = tokio::time::Instant::now() + wait;
    // The highest revision already looked at and found nothing for this caller in: a
    // withheld delta still moves the revision, so parking on `since` would spin.
    let mut examined = query.since;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let mut delta = events.wait_for_change(examined, left).await;
        let moved = delta.revision > examined;
        // Filtered before anything is answered, a truncated delta included: a truncated
        // delta still carries every change the buffer holds, so returning it as it came
        // would hand a caller that asks from an old revision every chat's deltas.
        delta.changes = visible_changes(&state, &caller, std::mem::take(&mut delta.changes)).await;
        // A truncated delta answers at once (the client refetches everything), as
        // `GET /sessions/changes` does. ⚠ A delta withheld from this caller does NOT answer
        // the poll: it parks on to the deadline as it would had nothing changed, so how
        // soon a poll returns says nothing about a chat the caller could not open.
        if delta.truncated
            || !delta.changes.is_empty()
            || !moved
            || tokio::time::Instant::now() >= deadline
        {
            return Json(delta);
        }
        examined = delta.revision;
    }
}

/// `changes` without the chat-scoped settings deltas of chats `caller` could not open AS
/// THEY ARE NOW, read back through the narrow row read `GET /sessions/changes` uses. A chat
/// that is gone, or a store that cannot be read, withholds its deltas (the fail-closed
/// side). A caller without private standing is also not sent a window delta whose value is a
/// secret or an identifier. An event left with nothing to say is dropped; every other event is
/// untouched.
async fn visible_changes(
    state: &AppState,
    caller: &HttpCaller,
    changes: Vec<CatalogChanged>,
) -> Vec<CatalogChanged> {
    let changes = if caller.lists_session(SessionClassification::Private) {
        changes
    } else {
        drop_emptied(changes, |delta| {
            delta.value.is_none() || !biorouter::settings::window::withheld_from_public(&delta.id)
        })
    };
    let mut named: Vec<String> = changes
        .iter()
        .flat_map(|change| change.settings.iter())
        .filter_map(|delta| delta.session_id.clone())
        .collect();
    if named.is_empty() {
        return changes;
    }
    named.sort();
    named.dedup();
    let shown: HashSet<String> = match state
        .session_manager()
        .storage()
        .session_meta_rows(&named)
        .await
    {
        Ok(rows) => rows
            .into_iter()
            .filter(|row| {
                caller.lists_session(
                    row.privacy_tier
                        .as_deref()
                        .map(SessionClassification::from_stored)
                        .unwrap_or(SessionClassification::Private),
                )
            })
            .map(|row| row.session_id)
            .collect(),
        Err(_) => HashSet::new(),
    };
    drop_emptied(changes, |delta| {
        delta
            .session_id
            .as_ref()
            .is_none_or(|chat| shown.contains(chat))
    })
}

/// `changes` keeping the settings deltas `keep` admits; an event left with nothing to say is
/// dropped, every other event is untouched.
fn drop_emptied(
    changes: Vec<CatalogChanged>,
    keep: impl Fn(&biorouter::catalog::SettingDelta) -> bool,
) -> Vec<CatalogChanged> {
    changes
        .into_iter()
        .filter_map(|mut change| {
            let had = change.settings.len();
            change.settings.retain(|delta| keep(delta));
            let emptied = had > 0
                && change.settings.is_empty()
                && change.extensions.is_empty()
                && change.skills.is_empty()
                && !change.models;
            (!emptied).then_some(change)
        })
        .collect()
}

/// The current catalogue revision, without waiting.
#[utoipa::path(
    get,
    path = "/catalog/revision",
    responses(
        (status = 200, description = "The current revision", body = CatalogDelta),
        (status = 401, description = "Unauthorized - invalid secret key"),
    )
)]
pub async fn catalog_revision(State(_state): State<Arc<AppState>>) -> Json<CatalogDelta> {
    let events = CatalogEvents::global();
    Json(CatalogDelta {
        revision: events.revision(),
        changes: Vec::new(),
        truncated: false,
        server_now_ms: biorouter::catalog::server_now_ms(),
    })
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/catalog/changes", get(catalog_changes))
        .route("/catalog/revision", get(catalog_revision))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use biorouter::catalog::{CatalogChangeReason, CatalogEntryChange, CatalogExtensionChange};
    use tower::ServiceExt;

    fn row(key: &str) -> CatalogExtensionChange {
        CatalogExtensionChange {
            key: key.to_string(),
            name: key.to_string(),
            display_name: None,
            change: CatalogEntryChange::Added,
            config: None,
            enabled: true,
            bundled_skill_ids: Vec::new(),
        }
    }

    async fn body(response: axum::response::Response) -> CatalogDelta {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn get(uri: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .header("x-secret-key", "test-secret")
            .body(Body::empty())
            .unwrap()
    }

    /// The whole contract in one pass: a client asks from 0, learns what it
    /// missed, and comes back to a quiet answer at the revision it now holds.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_catches_up_and_then_waits() {
        let app = routes(AppState::new().await.unwrap());
        let events = CatalogEvents::global();
        let before = events.revision();
        events.publish(
            CatalogChangeReason::Install,
            vec![row("bioroffice")],
            vec![],
            None,
        );

        let response = app
            .clone()
            .oneshot(get(&format!(
                "/catalog/changes?since={before}&timeout_ms=50"
            )))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let delta = body(response).await;
        assert!(delta.revision > before);
        assert!(delta
            .changes
            .iter()
            .any(|c| c.extensions.iter().any(|e| e.key == "bioroffice")));

        // Caught up: the next poll parks and answers with nothing.
        let current = delta.revision;
        let response = app
            .clone()
            .oneshot(get(&format!(
                "/catalog/changes?since={current}&timeout_ms=50"
            )))
            .await
            .unwrap();
        let delta = body(response).await;
        assert!(delta.changes.is_empty());
        assert_eq!(delta.revision, current);
    }

    /// A parked poll must not outlive a proxy's patience, whatever the caller
    /// asks for.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_over_long_timeout_is_clamped() {
        let app = routes(AppState::new().await.unwrap());
        let current = CatalogEvents::global().revision();
        let started = std::time::Instant::now();
        let response = app
            .oneshot(get(&format!(
                "/catalog/changes?since={current}&timeout_ms=40"
            )))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(started.elapsed() < MAX_WAIT, "the poll ignored its timeout");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_revision_endpoint_answers_without_parking() {
        let app = routes(AppState::new().await.unwrap());
        let started = std::time::Instant::now();
        let response = app.oneshot(get("/catalog/revision")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let delta = body(response).await;
        assert!(delta.changes.is_empty());
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
