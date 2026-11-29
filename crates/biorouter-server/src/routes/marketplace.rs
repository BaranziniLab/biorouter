//! `GET /marketplace/credits`: the BAAM catalog's credit lines, for the app.
//!
//! The renderer shows one credit line for every BAAM skill and extension it
//! draws, in the BAAM page's own words. The words come from `credits.json`,
//! which the daemon reads through the registry's fetcher, cache and fallback
//! ([`biorouter::marketplace_credits`]); this route hands over what it kept.
//!
//! Behind the secret-key middleware like every API route. It names no chat and
//! no knowledge base and carries only text the website publishes to anyone, so
//! there is no reach gate and no proof of a person. A renderer that meets a
//! daemon without this route (an older one) gets a 404 and uses the copy
//! bundled with it (`components/baam/credits.ts`).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use biorouter::marketplace::MarketplaceCatalogSource;
#[cfg(not(test))]
use biorouter::marketplace_credits::load_marketplace_credits;
use biorouter::marketplace_credits::{CreditsError, MarketplaceCreditLine, MarketplaceCreditsLoad};
use serde::Serialize;
use utoipa::ToSchema;

use crate::state::AppState;

/// Where the credits on screen came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum MarketplaceCreditsSource {
    /// Fetched from the website just now.
    Live,
    /// The last copy that was fetched and read successfully.
    LastGood,
    /// The copy compiled into this daemon.
    Embedded,
}

impl From<MarketplaceCatalogSource> for MarketplaceCreditsSource {
    fn from(source: MarketplaceCatalogSource) -> Self {
        match source {
            MarketplaceCatalogSource::Live => Self::Live,
            MarketplaceCatalogSource::LastGood => Self::LastGood,
            MarketplaceCatalogSource::Embedded => Self::Embedded,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarketplaceCreditsResponse {
    pub source: MarketplaceCreditsSource,
    /// The curator line, once.
    pub curated_by: String,
    /// By registry id.
    pub extensions: BTreeMap<String, MarketplaceCreditLine>,
    /// By registry id.
    pub skills: BTreeMap<String, MarketplaceCreditLine>,
}

/// The credit line of every BAAM skill and extension.
///
/// Live when the website answered with a valid file, else the last good copy,
/// else the copy built into this daemon, so it answers even offline.
#[utoipa::path(
    get,
    path = "/marketplace/credits",
    responses(
        (status = 200, description = "The BAAM catalog's credit lines", body = MarketplaceCreditsResponse),
        (status = 401, description = "Unauthorized - invalid secret key"),
        (status = 500, description = "No valid credits, not even the built-in copy"),
    )
)]
pub async fn marketplace_credits(
    State(_state): State<Arc<AppState>>,
) -> Result<Json<MarketplaceCreditsResponse>, (StatusCode, String)> {
    let loaded = load()
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(response(loaded)))
}

/// What the route serves: the live credits, else the last good copy, else the built-in one.
#[cfg(not(test))]
async fn load() -> Result<MarketplaceCreditsLoad, CreditsError> {
    load_marketplace_credits().await
}

/// A unit test of this crate reaches no network: the route serves the copy compiled into the
/// binary, so the router-level test below checks the wiring and the secret-key gate, and
/// `biorouter::marketplace_credits`'s own tests cover the live, cached and built-in loads.
#[cfg(test)]
async fn load() -> Result<MarketplaceCreditsLoad, CreditsError> {
    Ok(MarketplaceCreditsLoad {
        credits: biorouter::marketplace_credits::MarketplaceCredits::embedded()?,
        source: MarketplaceCatalogSource::Embedded,
    })
}

fn response(loaded: MarketplaceCreditsLoad) -> MarketplaceCreditsResponse {
    MarketplaceCreditsResponse {
        source: loaded.source.into(),
        curated_by: loaded.credits.curated_by,
        extensions: loaded.credits.extensions,
        skills: loaded.credits.skills,
    }
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/marketplace/credits", get(marketplace_credits))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::marketplace_credits::MarketplaceCredits;

    /// The wire shape the renderer's `readCreditsResponse` reads: camelCase
    /// keys, a camelCase source, kebab-case origins, and no origin key when
    /// the file named none.
    #[test]
    fn the_response_is_the_shape_the_renderer_reads() {
        let credits = MarketplaceCredits::embedded().unwrap();
        let body = serde_json::to_value(response(MarketplaceCreditsLoad {
            credits,
            source: MarketplaceCatalogSource::LastGood,
        }))
        .unwrap();
        assert_eq!(body["source"], "lastGood");
        assert_eq!(
            body["curatedBy"],
            "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
        );
        assert_eq!(body["extensions"]["cdwagent"]["origin"], "in-house");
        assert_eq!(
            body["extensions"]["cdwagent"]["line"],
            "Made by the Baranzini Lab (Wanjun Gu, UCSF)."
        );
        assert_eq!(body["skills"]["phi-deidentification"]["origin"], "adapted");
    }

    /// The route as the daemon serves it: merged by `routes::configure` and behind the
    /// secret-key middleware `commands/agent.rs` wraps every API route in. Dropping the
    /// `.merge` line, or the route moving outside the gate, passes every test of `response`.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_route_is_wired_behind_the_secret_key_and_answers_in_camel_case() {
        use axum::{body::Body, http::Request, middleware};
        use tower::ServiceExt;

        const SECRET: &str = "the-daemons-secret-key";
        let app = crate::routes::configure(AppState::new().await.unwrap(), SECRET.to_string())
            .layer(middleware::from_fn_with_state(
                SECRET.to_string(),
                biorouter_server::auth::check_token,
            ));
        let request = |secret: Option<&str>| {
            let mut builder = Request::builder().uri("/marketplace/credits");
            if let Some(secret) = secret {
                builder = builder.header("X-Secret-Key", secret);
            }
            builder.body(Body::empty()).unwrap()
        };

        for refused in [None, Some("not-the-secret")] {
            let response = app.clone().oneshot(request(refused)).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{refused:?}");
        }

        let response = app.oneshot(request(Some(SECRET))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["source"], "embedded");
        assert_eq!(
            body["curatedBy"],
            "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
        );
        assert!(body.get("curated_by").is_none(), "camelCase only: {body}");
        assert_eq!(body["extensions"]["cdwagent"]["origin"], "in-house");
        assert_eq!(
            body["skills"]["phi-deidentification"]["line"],
            "Adapted from medsci-skills by Aperivue (MIT)."
        );
    }

    #[test]
    fn every_source_has_its_wire_name() {
        for (source, name) in [
            (MarketplaceCatalogSource::Live, "live"),
            (MarketplaceCatalogSource::LastGood, "lastGood"),
            (MarketplaceCatalogSource::Embedded, "embedded"),
        ] {
            assert_eq!(
                serde_json::to_value(MarketplaceCreditsSource::from(source)).unwrap(),
                name
            );
        }
    }
}
