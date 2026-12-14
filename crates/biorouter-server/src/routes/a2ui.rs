//! Authenticated, read-only discovery. Assistant surfaces remain ordinary message content.
//! A renderer action is draft material, never a request to resolve a pending user action.

use std::sync::LazyLock;

use axum::{http::StatusCode, routing::get, Json, Router};
use biorouter_mcp::a2ui::{agent_capabilities, CATALOG_JSON, MIME};
use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct A2uiDiscovery {
    /// A2UI agent_capabilities.json, keyed by protocol version.
    #[schema(value_type = Object)]
    a2ui_agent_capabilities: Value,
    /// Built-in catalog_definition.json. Its ID is an identifier, not a URL to fetch.
    #[schema(value_type = Object)]
    catalog: Value,
    /// Media type of an embedded A2UI resource in a tool response.
    mime_type: &'static str,
}

static DISCOVERY: LazyLock<Result<A2uiDiscovery, serde_json::Error>> = LazyLock::new(|| {
    Ok(A2uiDiscovery {
        a2ui_agent_capabilities: agent_capabilities(),
        catalog: serde_json::from_str(CATALOG_JSON)?,
        mime_type: MIME,
    })
});

/// Discover this daemon's A2UI agent capabilities and local component catalog.
///
/// This describes the wire format, not the active chat's tools or permissions.
/// The daemon accepts neither uploaded catalogs nor renderer actions here.
#[utoipa::path(
    get,
    path = "/a2ui",
    responses(
        (status = 200, description = "Supported A2UI protocol and built-in catalog", body = A2uiDiscovery),
        (status = 401, description = "Unauthorized"),
        (status = 500, description = "Invalid built-in catalog")
    ),
    security(("api_key" = []))
)]
pub async fn get_a2ui() -> Result<Json<&'static A2uiDiscovery>, StatusCode> {
    DISCOVERY
        .as_ref()
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub fn routes() -> Router {
    Router::new().route("/a2ui", get(get_a2ui))
}
