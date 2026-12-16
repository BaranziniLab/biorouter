//! `GET /icons`: every item's icon, for the app.
//!
//! One answer for every page that draws an item: every installed skill, bundle, extension, workflow
//! and application, keyed the way each page already keys its rows, and the marketplace's map for
//! what is listed but not installed. Each icon is numbers and hex colours only, the reader's own
//! output ([`biorouter::icons::sources`]): never SVG text, a file path or a data URI.
//!
//! Behind the secret-key middleware like `GET /skills/catalog`. It names no chat and no knowledge
//! base and carries only the pictures packages ship, so there is no reach gate and no proof of a
//! person.
//!
//! It answers in about 150 ms whatever is installed. What it does not reach in that time is left out
//! and the answer says `pending`, and the page asks again; a later ask is faster, because every
//! file read is cached. The marketplace's map is fetched in the background, at most once an hour,
//! and never waited on.

use std::sync::Arc;

use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use biorouter::icons::market;
use biorouter::icons::sources::{self, PackageIcons};

use crate::state::AppState;

/// Every item's icon.
///
/// Absent means the kind's plain mark, or, while `pending`, not yet known. An item's own file wins;
/// a bundle's member without one wears its bundle's; an item installed from the marketplace without
/// one wears the marketplace's.
#[utoipa::path(
    get,
    path = "/icons",
    responses(
        (status = 200, description = "Every item's icon", body = PackageIcons),
        (status = 401, description = "Unauthorized - invalid secret key"),
        (status = 500, description = "The icons could not be read"),
    )
)]
pub async fn package_icons(
    State(_state): State<Arc<AppState>>,
) -> Result<Json<PackageIcons>, (StatusCode, String)> {
    market::refresh_if_due();
    let icons = tokio::task::spawn_blocking(|| sources::collect(sources::BUDGET))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(icons))
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/icons", get(package_icons))
        .with_state(state)
}
