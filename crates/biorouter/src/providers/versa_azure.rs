use anyhow::Result;
use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;

use super::api_client::{ApiClient, AuthMethod, AuthProvider};
use super::azureauth::{AuthError, AzureAuth};
use super::base::{
    ConfigKey, MessageStream, ModelInfo, Provider, ProviderMetadata, ProviderUsage, Usage,
};
use super::errors::ProviderError;
use super::formats::openai::{
    content_filter_block_in_completion, create_request, get_usage, response_to_message,
};
use super::formats::openai_responses::{
    create_responses_request, get_responses_usage, responses_api_to_message, stream_responses_api,
    ResponsesApiResponse,
};
use super::provider_binding::{
    model_without_restore_marker, ProviderRestoreBinding, SecretFreeEndpoint,
    VersaAzureCredentialSource,
};
use super::retry::ProviderRetry;
use super::utils::{
    azure_chat_completions_path as build_chat_completions_path, get_model,
    handle_response_azure_openai, handle_status_azure_openai, stream_openai_compat, ImageFormat,
};
use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::privacy::ProviderTier;
use crate::providers::utils::RequestLog;
use rmcp::model::Tool;

pub const VERSA_AZURE_ENDPOINT: &str = "https://unified-api.ucsf.edu/general";
/// The model a fresh Versa Azure chat starts on.
///
/// ⚠ A MODEL, not a deployment. This constant used to be `VERSA_AZURE_DEPLOYMENT`
/// and every request posted to it, whatever model the chat named — so choosing
/// any of the other eight models changed the label, the context gauge and the
/// cost basis while `gpt-5.5` kept answering (2026-09-10 QA run, finding F1).
/// A request now posts to the deployment [`VERSA_AZURE_DEPLOYMENTS`] maps its
/// own model to.
///
/// GPT-5.6 Sol after 1.92.1 (changed 2026-10-07); `gpt-5.5-2026-04-24` was the
/// default through 1.92.1 and is still offered. Sol is the top tier of GPT-5.6,
/// the newest family UCSF deploys, and it was measured before it was made the
/// default. On 2026-10-05 it answered blocking and streamed tool loops on the
/// Responses route at reasoning effort Deep and Quick; its 922,000-token input
/// limit matches the 1,050,000 window `MODEL_CONTEXT_WINDOWS` carries;
/// `check_credentials`' Chat Completions probe on its deployment answered 401
/// for a wrong key and 400 `empty_array` for a right one; and 6 of 6 CLI agent
/// loops, plus 3 of 3 with the packaged 1.92.1 binary, gave the right final
/// answer. So a new chat's first turn takes the Responses route (see
/// [`takes_the_responses_route`]).
///
/// ⚠ It must stay the FIRST row of [`VERSA_AZURE_DEPLOYMENTS`]: the desktop
/// picker auto-selects `known_models[0]` when a user switches provider
/// (SwitchModelModal `findFirstAvailableModel`), not this constant, so a
/// default anywhere else would give a new Versa configuration one model and a
/// provider switch another. `the_default_is_gpt_5_6_sol_and_offered_first`
/// pins it.
pub const VERSA_AZURE_DEFAULT_MODEL: &str = "gpt-5.6-sol-2026-07-09";
/// The `api-version` of the Chat Completions route. The Responses route
/// ([`VERSA_AZURE_RESPONSES_PATH`]) takes none.
pub const VERSA_AZURE_API_VERSION: &str = "2025-01-01-preview";
pub const VERSA_AZURE_DOC_URL: &str = "http://biorouter.ucsf.edu/docs";

/// Azure OpenAI's v1 Responses route at the UCSF gateway, relative to the
/// endpoint: the route a request for a model [`takes_the_responses_route`]
/// posts to, on the same host, with the same `api-key` header.
///
/// The same route the public `azure_openai` provider takes, with the same
/// shape: no `api-version` query, and the DEPLOYMENT name as the body's
/// `model`, because the path names no deployment. Measured 2026-10-05 against
/// all three gpt-5.6 deployments: a POST here carrying a function tool,
/// `reasoning.effort` and `store: false` answered 200 with a `function_call`,
/// blocking and streamed, echoing the deployment name as `model` and
/// reporting usage on the terminal `response.completed` event. The dated form
/// (`openai/responses?api-version=`) answered 404 on 2026-09-25.
const VERSA_AZURE_RESPONSES_PATH: &str = "openai/v1/responses";

/// Every model this provider offers, paired with the Azure deployment that
/// serves it at the UCSF gateway. `metadata()` advertises exactly these models,
/// and a request for one of them posts to exactly this deployment. The only
/// other models a request can reach are the retiring ones in
/// [`VERSA_AZURE_RETIRING_DEPLOYMENTS`], which are routed but never offered.
///
/// Measured, not inferred. The gateway has no listing endpoint —
/// `GET openai/deployments` and `GET openai/models` both answer 405 — so every
/// deployment is sent a one-shot completion, and each answered 200 with its own
/// name as `model`. The names are the full dated ids: the short aliases
/// (`gpt-5.5`, `gpt-4.1`, `gpt-4o`) are all `DeploymentNotFound`.
///
///   * 2026-09-11: the first probe. Each deployment was also sent a prompt just
///     over its `MODEL_CONTEXT_WINDOWS` entry, and every refusal named that
///     window — for the gpt-5 family as an INPUT limit, the window less the
///     128k reserved for output — so the registry needed no change.
///   * 2026-09-25: all nine deployments offered until then answered 200 again,
///     and so did `gpt-5-mini-2025-08-07` and `gpt-5-nano-2025-08-07`, which are
///     offered from this date (400,000 tokens each, the window Azure publishes
///     for both, echoing their own names as `model`). Every GPT-6 and GPT-5.6
///     name answered 404
///     `DeploymentNotFound`, dated and bare alike — `gpt-6-astra-2026-09-03` and
///     `-09-04`, `gpt-6-sol-2026-09-22`, `gpt-6-luna-2026-09-22`,
///     `gpt-5.6-{sol,terra,luna}-2026-07-09`, `gpt-6-{astra,sol,luna}`,
///     `gpt-5.6-{sol,terra,luna}` — under api-versions 2025-01-01-preview,
///     2025-04-01-preview and 2026-06-01-preview. So did `gpt-5.4-2026-03-05`
///     and `gpt-5.1-2025-11-13`. Neither family was deployed then.
///   * 2026-10-05, after UCSF announced the three GPT-5.6 deployments
///     (2026-10-01): `gpt-5.6-sol-2026-07-09`, `gpt-5.6-terra-2026-07-09` and
///     `gpt-5.6-luna-2026-07-09` answered 200, each echoing its own name, and
///     are offered from this date. Each refused a 1,060,000-token prompt with
///     "Input tokens exceed the configured limit of 922000 tokens": the
///     1,050,000 window `MODEL_CONTEXT_WINDOWS` already carries, less 128k for
///     output. The eight rows offered until then and the three retiring ones
///     answered 200 again. Every GPT-6 name still answered 404
///     `DeploymentNotFound` (`gpt-6-sol-2026-09-22`, `gpt-6-luna-2026-09-22`,
///     `gpt-6-astra-2026-09-03`), as did the bare `gpt-5.6` and `gpt-5.6-sol`,
///     `gpt-5.4-2026-03-05`, `gpt-5.1-2025-11-13`, `gpt-4.1-nano-2025-04-14`
///     and `o3-2025-04-16`; `gpt-4o-mini-2024-07-18` answered 400
///     `BadRequestForDependentService`.
///
/// Re-probe before adding a row: a mapped model the gateway does not serve
/// fails every turn.
///
/// ⚠ A GPT-5.6 or GPT-6 row is served from a different ROUTE, not only a
/// different deployment. On Chat Completions neither family can combine
/// function tools with reasoning: measured 2026-10-05, a gpt-5.6 deployment
/// sent function tools and `reasoning_effort` answered 400 "Function tools
/// with reasoning_effort are not supported for this model in
/// /v1/chat/completions. To use function tools, use /v1/responses or set
/// reasoning_effort to 'none'", on the dated and the v1 chat route alike, and
/// BioRouter sends tools on nearly every turn. So a request for either family
/// posts to [`VERSA_AZURE_RESPONSES_PATH`] instead (see
/// [`takes_the_responses_route`]); every other row stays on Chat Completions,
/// which the gateway serves correctly for them.
///
/// The authoritative list lives on the login-gated UCSF wiki ("Models,
/// deployments, and API endpoints in UCSF Versa"). o1-2024-12-17 and
/// o3-mini-2025-01-31 were removed earlier (Deprecated on Azure, now retiring
/// 2026-11-19) and still answered on 2026-10-05; they stay removed.
///
/// The ORDER is what the pickers show, and the first row is what the desktop
/// selects on a provider switch: [`VERSA_AZURE_DEFAULT_MODEL`] first, then the
/// rest of GPT-5.6, then gpt-5.5 (the default through 1.92.1), then the older
/// rows newest first.
pub const VERSA_AZURE_DEPLOYMENTS: &[(&str, &str)] = &[
    // GPT-5.6, version 2026-07-09: deployed at UCSF 2026-10-01. Responses route.
    // Sol is the default model and must stay the first row (see
    // `VERSA_AZURE_DEFAULT_MODEL`).
    ("gpt-5.6-sol-2026-07-09", "gpt-5.6-sol-2026-07-09"),
    ("gpt-5.6-terra-2026-07-09", "gpt-5.6-terra-2026-07-09"),
    // Before `agents/moim.rs` opened every `<info-msg>` block with its
    // preamble, luna often answered that block instead of the task after a
    // tool call (2026-10-05: 5 of 17 CLI runs gave the shell result, the rest
    // were empty or "Ready."/"Noted."; Chat Completions did no better). The
    // preamble's doc comment has the measurement that brought it to 35 of 36.
    ("gpt-5.6-luna-2026-07-09", "gpt-5.6-luna-2026-07-09"),
    // The default model through 1.92.1. Chat Completions route.
    ("gpt-5.5-2026-04-24", "gpt-5.5-2026-04-24"),
    ("gpt-5.4-mini-2026-03-17", "gpt-5.4-mini-2026-03-17"),
    ("gpt-5.4-nano-2026-03-17", "gpt-5.4-nano-2026-03-17"),
    ("gpt-5.2-2025-12-11", "gpt-5.2-2025-12-11"),
    ("gpt-5-2025-08-07", "gpt-5-2025-08-07"),
    ("gpt-5-mini-2025-08-07", "gpt-5-mini-2025-08-07"),
    ("gpt-5-nano-2025-08-07", "gpt-5-nano-2025-08-07"),
    ("gpt-4o-2024-11-20", "gpt-4o-2024-11-20"),
];

/// Deployments that are still ROUTED but no longer OFFERED: Azure moved each
/// model to lifecycle "Deprecated" — no new deployments, existing ones served
/// until the retirement date given here (Microsoft Learn, "Model retirement
/// schedule", updated 2026-09-23). All three answered 200 at the gateway on
/// 2026-09-25 and again on 2026-10-05.
///
/// ⚠ Deleting a row here instead would break every chat already bound to it:
/// the provider refuses a model with no deployment before sending anything
/// (see [`no_deployment_error`]). So `metadata()` never reads this table and
/// [`deployment_for_model`] does, until the retirement date — from that day
/// the model is refused locally, with the list of models to switch to, rather
/// than sent to a deployment that is gone or that Azure has auto-upgraded to
/// a different model.
///
/// ⚠ Never remove a row, even after its date. Past the date a row no longer
/// routes (that stops by itself), but it still does two jobs:
/// [`is_catalog_deployment`] reads it, so a session row that stored this
/// deployment while the model routed is not mistaken for an override that
/// would pin EVERY model in that chat — a subagent's and a fast model's
/// included — to a retired deployment; and [`no_deployment_error`] reads it to
/// name the retirement. This sentence used to say "Remove a row once its date
/// has passed", which would have reopened F1 for every chat bound to one of
/// these models. `every_deployment_ever_routed_stays_a_non_override` pins it.
///
/// `(model, deployment, retires on)`, the date as `YYYY-MM-DD`.
pub const VERSA_AZURE_RETIRING_DEPLOYMENTS: &[(&str, &str, &str)] = &[
    // Replacement named by Azure and by UCSF's 2026-10-01 notice:
    // gpt-5.6-terra, deployed at UCSF since 2026-10-01 and offered above.
    ("o4-mini-2025-04-16", "o4-mini-2025-04-16", "2026-11-19"),
    // No replacement named yet.
    ("gpt-4.1-2025-04-14", "gpt-4.1-2025-04-14", "2027-04-14"),
    (
        "gpt-4.1-mini-2025-04-14",
        "gpt-4.1-mini-2025-04-14",
        "2027-04-14",
    ),
];

/// The deployment the UCSF gateway serves `model` from, if the catalog knows one
/// — an offered model, or a retiring one before its retirement date.
pub fn deployment_for_model(model: &str) -> Option<&'static str> {
    deployment_for_model_on(model, chrono::Utc::now().date_naive())
}

/// [`deployment_for_model`] as of `today`, so the retirement cut-off can be
/// tested without waiting for it.
fn deployment_for_model_on(model: &str, today: chrono::NaiveDate) -> Option<&'static str> {
    if let Some((_, deployment)) = VERSA_AZURE_DEPLOYMENTS
        .iter()
        .find(|(name, _)| *name == model)
    {
        return Some(deployment);
    }
    VERSA_AZURE_RETIRING_DEPLOYMENTS
        .iter()
        .find(|(name, _, _)| *name == model)
        .filter(|(_, _, retires)| {
            // A date that does not parse keeps routing: the table is a
            // constant, and a test pins every row's date as parseable.
            chrono::NaiveDate::parse_from_str(retires, "%Y-%m-%d")
                .ok()
                .is_none_or(|retires| today < retires)
        })
        .map(|(_, deployment, _)| *deployment)
}

/// Whether `value` names a deployment this catalog routes to — offered or
/// retiring, and whatever the date. A retired deployment is still one the
/// catalog knew, so a stored binding or a persisted setting that names it must
/// never turn into an override that would pin every model to it.
fn is_catalog_deployment(value: &str) -> bool {
    VERSA_AZURE_DEPLOYMENTS
        .iter()
        .any(|(_, deployment)| *deployment == value)
        || VERSA_AZURE_RETIRING_DEPLOYMENTS
            .iter()
            .any(|(_, deployment, _)| *deployment == value)
}

/// What a restore binding stores in `deployment` for a model no deployment
/// serves, so a restored chat refuses it exactly as the live one did.
///
/// ⚠ A marker inside the existing `deployment: String`, not an `Option`, because
/// the binding is format v1 and has shipped (1.89.x–1.90.x): a changed shape is
/// a row those builds cannot parse, and a failed restore is a 500 on resume —
/// the chat would not open at all. The marker passes `validate_path_component`,
/// names what it means when someone reads the row, and a build that predates
/// this change posts to it and gets the gateway's `DeploymentNotFound`
/// (measured 2026-09-11) — a failed turn, never an answer from another
/// deployment.
const NO_DEPLOYMENT_ROUTE: &str =
    "no-versa-deployment-serves-this-model.biorouter-refuses-to-send-the-turn";

/// The deployment override `value` amounts to, if any.
///
/// Judges BOTH sources of one — a configured `VERSA_AZURE_DEPLOYMENT_NAME` and
/// the `deployment` a session's restore binding stored — so a live provider and
/// a restored one cannot disagree about whether an override is in force.
///
/// ⚠ A value that names a CATALOG deployment is not an override, and the fix
/// turns on it:
///
///   * Nobody chose it. From 2026-09-03 to 2026-09-11 the onboarding card
///     upserted `VERSA_AZURE_DEPLOYMENT_NAME` with gpt-5.5-2026-04-24, the
///     shipped default then, on every connect; it writes no deployment now,
///     but the installs it onboarded still carry that value. Honouring it
///     would pin every one of them to gpt-5.5 — F1 again, in exactly the
///     installs the QA sandbox did not have. So gpt-5.5 must stay a
///     non-override even after it leaves the catalog
///     (`only_a_deployment_the_catalog_does_not_know_is_an_override` pins it).
///   * It is what every stored binding says. Before this change `deployment`
///     was the fixed default whatever the model, and a subagent's model override
///     still rewrites the binding's model without touching its route
///     (`subagent_tool.rs`). Re-deriving a catalog value from the model is what
///     heals those rows instead of carrying the wrong route forward.
///   * It adds nothing. Choosing that model reaches that deployment honestly;
///     an override can only make some other model's label point at it.
///
/// What is left is the real escape hatch: a deployment the catalog does not
/// know, which then serves every request.
///
/// A row written by a build that still read the public `azure_openai` card's
/// `AZURE_OPENAI_DEPLOYMENT_NAME` may carry that card's deployment here, and
/// nothing in the row tells it from a chosen one — so it is honoured like one
/// until the chat's model is picked again, which rebuilds through `from_env`.
fn explicit_override(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (!value.is_empty() && value != NO_DEPLOYMENT_ROUTE && !is_catalog_deployment(value))
        .then(|| value.to_string())
}

/// The route a restore binding stores, and the one place that decides it: the
/// override if one is in force, else the model's catalog deployment, else
/// [`NO_DEPLOYMENT_ROUTE`]. [`explicit_override`] reads it back.
fn stored_route(deployment_override: Option<&str>, model: &str) -> String {
    deployment_override
        .or_else(|| deployment_for_model(model))
        .unwrap_or(NO_DEPLOYMENT_ROUTE)
        .to_string()
}

/// The refusal for a model no deployment serves, raised before the payload is
/// built — so nothing is logged and nothing leaves the machine.
///
/// `RequestFailed` whose text says "deployment not found", which
/// `ProviderError::kind` classifies as `ModelUnavailable`: not transient, so the
/// turn stops on the first attempt instead of retrying a request that can never
/// succeed, and the desktop titles it "Model unavailable".
///
/// It offers only the ADVERTISED models: a retiring one is not a choice to
/// move a chat onto, and a model refused because its retirement date passed
/// says so.
fn no_deployment_error(model: &str) -> ProviderError {
    let available = VERSA_AZURE_DEPLOYMENTS
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ");
    let retired = VERSA_AZURE_RETIRING_DEPLOYMENTS
        .iter()
        .find(|(name, _, _)| *name == model)
        .map(|(_, _, retires)| format!(" Azure retired `{model}` on {retires}."))
        .unwrap_or_default();
    ProviderError::RequestFailed(format!(
        "no Versa deployment for model `{model}` (Azure deployment not found, so nothing \
         was sent).{retired} Available: {available}. Choose one of those models."
    ))
}

/// T3-SH-3 — the Versa gateway's answer to [`VersaAzureProvider::check_credentials`]'s
/// probe, read as a refusal of the key (`Some`, in the gateway's words) or as
/// anything else (`None`).
///
/// A 401 is always the credential: the gateway answers a key it does not know
/// with `{"error": "Invalid client id or secret"}` before it looks at the
/// request. A 403 is the credential only in those words
/// ([`super::names_a_rejected_credential`]); otherwise it is something a valid
/// key can meet too, and a check that refused it would roll a working key back.
fn versa_gateway_credential_refusal(status: reqwest::StatusCode, body: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let said = parsed.as_ref().and_then(|value| {
        value
            .get("error")
            .and_then(|error| error.as_str().or_else(|| error.get("message")?.as_str()))
            .or_else(|| value.get("message")?.as_str())
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .map(str::to_string)
    });
    match status {
        reqwest::StatusCode::UNAUTHORIZED => {
            Some(said.unwrap_or_else(|| "the gateway answered 401 Unauthorized".to_string()))
        }
        reqwest::StatusCode::FORBIDDEN => {
            said.filter(|message| super::names_a_rejected_credential(message))
        }
        _ => None,
    }
}

/// Whether a request for `model` posts to [`VERSA_AZURE_RESPONSES_PATH`]
/// rather than to its deployment's Chat Completions path: GPT-5.6 and GPT-6,
/// the two families that cannot combine function tools with reasoning on Chat
/// Completions (see the ⚠ note on [`VERSA_AZURE_DEPLOYMENTS`]).
///
/// Decided by the model the REQUEST names, as the deployment is: a chat's fast
/// model can be on the other route than the chat's own. With a deployment
/// override in force it is still the model that decides, because the override
/// says where a request goes, not what serves it.
///
/// ⚠ Not `formats::openai::model_uses_responses_api`, which the public
/// `azure_openai` provider routes by: that also matches gpt-5.4, gpt-5.5 and
/// o4-mini, which this gateway serves correctly over Chat Completions
/// (measured with function tools and reasoning effort, 2026-09-25), and moving
/// them would change the route of every chat already bound to gpt-5.5, the
/// default through 1.92.1.
/// GPT-6 is here although no GPT-6 deployment exists at the gateway yet
/// (2026-10-05), so the day one is added it takes the route it needs.
fn takes_the_responses_route(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.starts_with("gpt-5.6") || model.starts_with("gpt-6")
}

/// Which wire format a request is sent and answered in. The decoder must match
/// the route: a Responses stream is typed `response.*` events, not Chat
/// Completions chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    ChatCompletions,
    Responses,
}

impl Route {
    fn for_model(model: &str) -> Self {
        if takes_the_responses_route(model) {
            Route::Responses
        } else {
            Route::ChatCompletions
        }
    }
}

/// One request, ready to post: the route it takes, the path, and the body.
#[derive(Debug)]
struct PreparedRequest {
    route: Route,
    path: String,
    payload: Value,
}

fn versa_azure_model_supports_vision(name: &str) -> bool {
    // `gpt-6` too, although no GPT-6 deployment exists at the gateway yet
    // (2026-10-05): Azure lists text + image input for all three GPT-6 models,
    // so the day one is added it is advertised correctly.
    !name.contains("codex")
        && (name.starts_with("gpt-6")
            || name.starts_with("gpt-5")
            || name.starts_with("gpt-4.1")
            || name.starts_with("gpt-4o")
            || name.starts_with("o3")
            || name.starts_with("o4"))
}

#[derive(Debug)]
pub struct VersaAzureProvider {
    api_client: ApiClient,
    /// A deployment EVERY request posts to, whatever model it names — the
    /// operator's escape hatch for a deployment the catalog does not know yet.
    /// `None`, the normal case: each request posts to the deployment its own
    /// model maps to (see [`explicit_override`] for what can set it).
    deployment_override: Option<String>,
    api_version: String,
    model: ModelConfig,
    name: String,
    /// The endpoint this instance resolved at construction. `tier()` reads it,
    /// never the provider's name — `VERSA_AZURE_ENDPOINT` is user-writable, so
    /// an instance can resolve somewhere that is not the UCSF gateway.
    resolved_endpoint: String,
    credential_source: VersaAzureCredentialSource,
}

impl Serialize for VersaAzureProvider {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("VersaAzureProvider", 2)?;
        state.serialize_field(
            "deployment_name",
            &stored_route(self.deployment_override.as_deref(), &self.model.model_name),
        )?;
        state.serialize_field("api_version", &self.api_version)?;
        state.end()
    }
}

struct VersaAzureAuthProvider {
    auth: AzureAuth,
}

#[async_trait]
impl AuthProvider for VersaAzureAuthProvider {
    fn session_account(&self) -> Option<super::api_client::SessionAccount<'_>> {
        match self.auth.credential_type() {
            super::azureauth::AzureCredentials::ApiKey(key) => {
                Some(super::api_client::SessionAccount::api_key("api-key", key))
            }
            super::azureauth::AzureCredentials::DefaultCredential => None,
        }
    }

    async fn get_auth_header(&self) -> Result<(String, String)> {
        let auth_token = self
            .auth
            .get_token()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get authentication token: {}", e))?;

        match self.auth.credential_type() {
            super::azureauth::AzureCredentials::ApiKey(_) => {
                Ok(("api-key".to_string(), auth_token.token_value))
            }
            super::azureauth::AzureCredentials::DefaultCredential => Ok((
                "Authorization".to_string(),
                format!("Bearer {}", auth_token.token_value),
            )),
        }
    }
}

/// Resolve one override: this provider's own key, else the shipped UCSF
/// default. There is no third source — see `from_env` for the one there was.
///
/// A blank stored value is treated as absent -- writing an empty string into
/// the box in Advanced means "use the default", not "point at nowhere".
fn resolve_override(fallback: &str, own: Option<String>) -> String {
    own.filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// The endpoint `config` sends Versa's requests to: `VERSA_AZURE_ENDPOINT`, or UCSF's gateway.
/// `from_env` and a card's tier preview (`model_setup::preview`) both ask this, so a card and
/// the instance a chat is bound to cannot read two addresses.
pub(crate) fn configured_endpoint(config: &crate::config::Config) -> String {
    resolve_override(
        VERSA_AZURE_ENDPOINT,
        config.get_param::<String>("VERSA_AZURE_ENDPOINT").ok(),
    )
}

/// What to say when the store refused to read a configured `VERSA_AZURE_API_KEY`. It names
/// the store that refused, as `providers::read_provider_credential` does: the file
/// `BIOROUTER_DISABLE_KEYRING` selected, where Keychain advice would send the person to a
/// store that was never asked, or the credential store, where a macOS Keychain grant bound to
/// the build's signature is the usual cause. Both say the Azure CLI was not tried instead.
/// The key's value is never part of it.
fn key_read_refusal(
    config: &crate::config::Config,
    error: &crate::config::ConfigError,
) -> anyhow::Error {
    const NO_CLI_FALLBACK: &str = "Biorouter did NOT silently fall back to the Azure CLI, \
                                   because this provider signs in with the API key.";
    match config.secrets_file_selected_by_environment() {
        Some(file) => anyhow::anyhow!(
            "Could not read VERSA_AZURE_API_KEY from the file store {}: {error}\n\n\
             The key appears to be configured, so this is the store refusing the read \
             rather than a missing key. {NO_CLI_FALLBACK}",
            file.display()
        ),
        None => anyhow::anyhow!(
            "Could not read VERSA_AZURE_API_KEY from the credential store: {error}\n\n\
             The key appears to be configured, so this is the store refusing the \
             read rather than a missing key. On macOS a Keychain grant is tied to \
             the application's signature, so a newly installed or re-signed build \
             asks for permission again -- answer the prompt with \u{201c}Always \
             Allow\u{201d}. {NO_CLI_FALLBACK}"
        ),
    }
}

impl VersaAzureProvider {
    pub async fn from_env(model: ModelConfig) -> Result<Self> {
        let config = crate::config::Config::global();

        // Overrides are read from this provider's OWN namespace, and nowhere
        // else.
        //
        // ⚠ `AZURE_OPENAI_ENDPOINT` and its two siblings belong to the public
        // `azure_openai` card — `check_provider_configured` reads them to decide
        // whether that card says Configured — and sharing them went wrong in
        // both directions. Onboarding WROTE them on Versa's behalf, so
        // connecting UCSF's PRIVATE Versa lit up the PUBLIC Azure OpenAI card as
        // configured; that is why these `VERSA_AZURE_*` keys exist
        // (2026-09-03). And Versa went on READING them as a fallback, so
        // whatever that card was set up with steered Versa: a company Azure
        // resource's endpoint received every Versa request — the transcript,
        // with `VERSA_AZURE_API_KEY` in its `api-key` header — refused the key,
        // and the instance turned Public. Its deployment and API version rode
        // along. The fallback is gone (2026-09-11).
        //
        // Every Versa setup form prefilled the endpoint constant, so an endpoint
        // this drops was either typed over the prefill or carried in from the
        // public card — the bug itself. The API version is the exception: the
        // onboarding card of 2026-05-30 to 2026-07-02 prefilled `2024-10-21`
        // into the legacy key, and those installs now send the shipped version
        // every other install sends.
        //
        // ⚠ Every key below is a STRING LITERAL passed straight to `get_param`,
        // and it has to stay that way. `privacy::config_keys` scans this file for
        // literal-keyed `get_param` calls to build the list of keys that move a
        // provider's tier, and a key assembled at runtime — even one as innocent
        // as an `|own, legacy|` closure parameter — is invisible to that scan.
        // The first draft of the 2026-09-03 namespacing did exactly that and
        // took three keys off the privacy surface without anyone deciding to;
        // two tests in that module caught it.
        let endpoint = configured_endpoint(config);
        // There is no shipped default deployment any more: the model picks it.
        // What the configuration names is a CANDIDATE override, and
        // `explicit_override` decides whether it is one — which is what keeps
        // the gpt-5.5-2026-04-24 the onboarding card persisted (2026-09-03 to
        // 2026-09-11; it writes no deployment now) from pinning every model.
        //
        // ⚠ Versa's OWN key, and no fallback. `AZURE_OPENAI_DEPLOYMENT_NAME`
        // used to be read after it, and it is not Versa's to read: it is the
        // one key the public `azure_openai` card requires and ships no default
        // for, so it names a deployment on whatever Azure resource the user set
        // THAT card up with (`my-gpt4o`, or `gpt-4o` — Azure's habit of naming a
        // deployment after its model). The catalog knows no such name, so it
        // became an override serving every Versa request: DeploymentNotFound on
        // each turn, or — where it is a real UCSF deployment the catalog does
        // not offer — a silent answer from the wrong model. The fallback was
        // kept for installs whose pre-2026-09-03 Versa forms wrote that key,
        // and those forms prefilled catalog deployments, which are not
        // overrides; only a value someone typed over the prefill is dropped.
        let configured_deployment = config
            .get_param::<String>("VERSA_AZURE_DEPLOYMENT_NAME")
            .unwrap_or_default();
        let deployment_override = explicit_override(Some(&configured_deployment));
        match &deployment_override {
            Some(deployment) => tracing::info!(
                deployment = %deployment,
                "Versa Azure: a configured deployment override is in force; every request \
                 posts to it, whatever model the chat selected"
            ),
            None if !configured_deployment.trim().is_empty() => tracing::debug!(
                configured = %configured_deployment.trim(),
                "Versa Azure: the configured deployment is one the catalog already maps to a \
                 model, so it is not an override; each model posts to its own deployment"
            ),
            None => {}
        }
        let api_version = resolve_override(
            VERSA_AZURE_API_VERSION,
            config.get_param::<String>("VERSA_AZURE_API_VERSION").ok(),
        );

        // ⚠ `.ok()` here used to discard the REASON the key was unavailable, and
        // that is what produced the field report
        //
        //     Failed to get authentication token: Token exchange failed:
        //     Failed to execute Azure CLI: No such file or directory (os error 2)
        //
        // from a user who had a perfectly good `VERSA_AZURE_API_KEY`. Two very
        // different situations collapsed into one:
        //
        //   * no key configured        -> falling back to the Azure CLI is right
        //   * the key could not be READ -> falling back is wrong, and the CLI
        //     error names a tool the user never configured and does not have
        //
        // The second happens on macOS whenever the credential store refuses the
        // read: a Keychain ACL grant is bound to the binary's signature, so a
        // freshly signed build asks again, and a prompt nobody answers (or a
        // locked keychain) fails the read. This provider is "API Key only" --
        // its own description says so -- so a failed read must be reported, not
        // routed around.
        let credential_source = match config.get_secret::<String>("VERSA_AZURE_API_KEY") {
            Ok(key) if !key.trim().is_empty() => VersaAzureCredentialSource::ApiKey,
            // Configured but blank, or genuinely absent: the Azure CLI is the
            // documented alternative and the user may well intend it.
            Ok(_) | Err(crate::config::ConfigError::NotFound(_)) => {
                VersaAzureCredentialSource::AzureCli
            }
            // Anything else is the store failing, not the key being absent.
            Err(error) => return Err(key_read_refusal(config, &error)),
        };

        Self::build(
            model,
            SecretFreeEndpoint::new(endpoint)?,
            deployment_override,
            api_version,
            credential_source,
        )
    }

    /// Rebuild the provider a restore binding describes.
    ///
    /// `deployment` is the route the binding stored (see [`stored_route`]), and
    /// it is read back through [`explicit_override`] — the rule `from_env`
    /// applies to configuration — rather than trusted as the deployment to post
    /// to. That is what makes a row the old code wrote (a catalog deployment
    /// beside a DIFFERENT model) post to its own model's deployment now, instead
    /// of carrying the wrong route forward forever.
    ///
    /// Never fails for want of a deployment: a model none serves is refused per
    /// request, before anything is sent. Failing here would fail the restore,
    /// and a failed restore is a chat that will not open.
    pub(crate) fn from_resolved(
        model: ModelConfig,
        endpoint: SecretFreeEndpoint,
        deployment: String,
        api_version: String,
        credential_source: VersaAzureCredentialSource,
    ) -> Result<Self> {
        Self::build(
            model,
            endpoint,
            explicit_override(Some(&deployment)),
            api_version,
            credential_source,
        )
    }

    fn build(
        model: ModelConfig,
        endpoint: SecretFreeEndpoint,
        deployment_override: Option<String>,
        api_version: String,
        credential_source: VersaAzureCredentialSource,
    ) -> Result<Self> {
        let binding = ProviderRestoreBinding::VersaAzure {
            model: model.clone(),
            endpoint: endpoint.clone(),
            deployment: stored_route(deployment_override.as_deref(), &model.model_name),
            api_version: api_version.clone(),
            credential_source,
        };
        binding.validate()?;

        let config = crate::config::Config::global();
        let api_key = match credential_source {
            VersaAzureCredentialSource::ApiKey => {
                // Not a blanket "not configured": a key the store refused to
                // hand over is there, and must not be re-entered (see
                // `read_provider_credential`, and #521 for the file store).
                let key = super::read_provider_credential(config, "VERSA_AZURE_API_KEY", None)?;
                anyhow::ensure!(!key.trim().is_empty(), "VERSA_AZURE_API_KEY is empty");
                Some(key)
            }
            VersaAzureCredentialSource::AzureCli => None,
        };
        let auth = AzureAuth::new(api_key).map_err(|e| match e {
            AuthError::Credentials(msg) => anyhow::anyhow!("Credentials error: {}", msg),
            AuthError::TokenExchange(msg) => anyhow::anyhow!("Token exchange error: {}", msg),
        })?;

        let auth_provider = VersaAzureAuthProvider { auth };
        let api_client = ApiClient::new(
            endpoint.as_str().to_string(),
            AuthMethod::Custom(Box::new(auth_provider)),
        )?;

        Ok(Self {
            api_client,
            deployment_override,
            api_version,
            model,
            name: Self::metadata().name,
            resolved_endpoint: endpoint.into_string(),
            credential_source,
        })
    }

    /// The deployment a request for `model` posts to: the override if one is in
    /// force, else the deployment the catalog maps `model` to.
    ///
    /// It takes the model the REQUEST names, not the one this provider was built
    /// with, because they differ: `complete_fast` sends the fast model through
    /// `complete_with_model`, and it used to land on the main deployment too.
    fn deployment_for(&self, model: &str) -> Result<&str, ProviderError> {
        match &self.deployment_override {
            Some(deployment) => Ok(deployment),
            None => deployment_for_model(model).ok_or_else(|| no_deployment_error(model)),
        }
    }

    /// The Chat Completions path of `model`'s deployment, whatever route a
    /// request for it takes: the credential probe posts here for every model.
    /// Requests get their path from [`Self::prepare_request`], which builds
    /// this same path from the same deployment for a Chat Completions model.
    fn chat_completions_path(&self, model: &str) -> Result<String, ProviderError> {
        Ok(build_chat_completions_path(
            self.deployment_for(model)?,
            &self.api_version,
        ))
    }

    /// A blocking request on either route. Its status is read by the shared
    /// Azure reading (`handle_status_azure_openai`), so a prompt Azure's content
    /// filter refused reads as a policy block naming the flagged categories,
    /// the same words the `azure_openai` provider says.
    async fn post(&self, path: &str, payload: &Value) -> Result<Value, ProviderError> {
        let response = self.api_client.response_post(path, payload).await?;
        handle_response_azure_openai(response).await
    }

    /// The route, path and body of one request for `model_config`, shared by
    /// the blocking and streaming paths so they cannot drift.
    ///
    /// The deployment is resolved FIRST, before the payload exists, on both
    /// routes: a model no deployment serves is refused here, so nothing is
    /// logged and nothing is sent.
    fn prepare_request(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
        for_streaming: bool,
    ) -> Result<PreparedRequest, ProviderError> {
        let deployment = self.deployment_for(&model_config.model_name)?;
        match Route::for_model(&model_config.model_name) {
            Route::Responses => {
                let mut payload = create_responses_request(model_config, system, messages, tools)?;
                // ⚠ The DEPLOYMENT, not the model name: the v1 route has no
                // deployment in its path, so this field is the only thing that
                // tells Azure which deployment to run. With an override in
                // force it is the override, exactly as on Chat Completions.
                payload["model"] = Value::String(deployment.to_string());
                if for_streaming {
                    // Responses reports usage on its terminal
                    // `response.completed` event unasked; there is no
                    // `stream_options` to set.
                    payload["stream"] = Value::Bool(true);
                }
                Ok(PreparedRequest {
                    route: Route::Responses,
                    path: VERSA_AZURE_RESPONSES_PATH.to_string(),
                    payload,
                })
            }
            Route::ChatCompletions => {
                // `for_streaming = true` sets both `stream: true` and
                // `stream_options: {"include_usage": true}`, which is what makes
                // Azure OpenAI emit a final usage-bearing chunk. Without it,
                // usage/cost tracking silently reports zeros on this path.
                let payload = create_request(
                    model_config,
                    system,
                    messages,
                    tools,
                    &ImageFormat::OpenAi,
                    for_streaming,
                )?;
                Ok(PreparedRequest {
                    route: Route::ChatCompletions,
                    path: build_chat_completions_path(deployment, &self.api_version),
                    payload,
                })
            }
        }
    }

    /// The exact request `stream()` posts. Extracted so a test can assert on
    /// the payload the *provider* builds rather than on `create_request`'s
    /// output — the `for_streaming = true` argument below is the whole change,
    /// and a test that calls `create_request` directly re-supplies that
    /// argument itself and so cannot detect it being flipped here.
    fn build_stream_request(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<PreparedRequest, ProviderError> {
        self.prepare_request(&self.model, system, messages, tools, true)
    }
}

#[async_trait]
impl Provider for VersaAzureProvider {
    fn metadata() -> ProviderMetadata {
        let models = VERSA_AZURE_DEPLOYMENTS
            .iter()
            .map(|&(name, _)| {
                let info = ModelInfo::new(name, ModelConfig::new_or_fail(name).context_limit());
                if versa_azure_model_supports_vision(name) {
                    info.with_vision()
                } else {
                    info
                }
            })
            .collect();

        ProviderMetadata::with_models(
            "versa_azure",
            "Versa API Azure",
            "UCSF ChatGPT via Azure OpenAI. API Key only; endpoint and deployment are pre-configured.",
            VERSA_AZURE_DEFAULT_MODEL,
            models,
            VERSA_AZURE_DOC_URL,
            // ⚠ The API key, and NOTHING else. This provider's own description
            // says "endpoint and deployment are pre-configured", and declaring
            // them here contradicted it with a user-visible consequence.
            //
            // `AZURE_OPENAI_ENDPOINT` / `_DEPLOYMENT_NAME` / `_API_VERSION` are
            // the generic Azure provider's namespace, and
            // `AZURE_OPENAI_DEPLOYMENT_NAME` is the ONE key `azure_openai`
            // requires without a default — i.e. the key its
            // `check_provider_configured` turns on. The setup form persists a
            // declared key's default (DefaultProviderSetupForm seeds it as a
            // value; DefaultSubmitHandler submits it), so configuring UCSF's
            // PRIVATE Versa lit up the PUBLIC, COMMERCIAL "Azure OpenAI" card as
            // Configured — pointing at the UCSF endpoint while carrying the
            // weaker Public tier. Reported from the field.
            //
            // Removing them costs nothing: an install that sets nothing still
            // gets the UCSF gateway, because `from_env` falls back to the
            // `VERSA_AZURE_*` constants, and an operator overrides through
            // Versa's own `VERSA_AZURE_*` keys (see `from_env`).
            vec![ConfigKey::new("VERSA_AZURE_API_KEY", true, true, None)],
        )
        // ⚠ No `with_unlisted_models()`, which this provider used to declare. A
        // model the catalog does not map has no deployment and is refused
        // before it is sent, so "Enter a model not listed..." could only offer
        // a choice that fails — or, with an override in force, one that changes
        // nothing but the label.
        //
        // The shipped endpoint is the UCSF gateway, so a default install is
        // Private. An instance that resolved elsewhere says so itself, below.
        .with_tier(ProviderTier::Private)
        // The type-level half of the same claim, for the surfaces that must
        // name the institution BEFORE anything is configured — see
        // `ProviderMetadata::institutions`. `affiliation()` below is the
        // instance answer and outranks it wherever the daemon resolved one.
        .with_institution(super::UCSF_INSTITUTION)
    }

    fn get_name(&self) -> &str {
        &self.name
    }

    fn supports_figure_preview(&self) -> bool {
        let model = &self.model.model_name;
        !self.model.toolshim
            && !self.uses_tool_bridge()
            && self.deployment_override.is_none()
            && self.resolved_endpoint.trim_end_matches('/') == VERSA_AZURE_ENDPOINT
            && deployment_for_model(model).is_some()
            && versa_azure_model_supports_vision(model)
            && (Route::for_model(model) == Route::Responses
                || matches!(
                    self.api_version.as_str(),
                    VERSA_AZURE_API_VERSION | "2024-10-21"
                ))
    }

    fn computer_use_destination(&self) -> Option<String> {
        super::base::computer_use_destination_origin(&self.resolved_endpoint)
    }

    fn session_account(&self) -> Option<super::api_client::SessionAccount<'_>> {
        self.api_client.session_account()
    }

    fn computer_use_destination_identity(&self) -> Option<String> {
        Some(super::base::computer_use_destination_digest(
            &self.resolved_endpoint,
        ))
    }

    fn restore_binding(&self) -> ProviderRestoreBinding {
        ProviderRestoreBinding::VersaAzure {
            model: model_without_restore_marker(self.model.clone()),
            endpoint: SecretFreeEndpoint::new(self.resolved_endpoint.clone())
                .expect("resolved Versa Azure endpoint must remain valid"),
            // Decided afresh on every call — the override if one is in force,
            // else THIS model's deployment — so a rebind can never leave a route
            // behind that names some other model's deployment.
            deployment: stored_route(self.deployment_override.as_deref(), &self.model.model_name),
            api_version: self.api_version.clone(),
            credential_source: self.credential_source,
        }
    }

    fn tier(&self) -> ProviderTier {
        crate::providers::ucsf_gateway_tier(&self.resolved_endpoint)
    }

    /// DR-26: `Institution("ucsf")` — decided by the **same** resolved endpoint
    /// as the tier above, through the same host check, so the two can never
    /// disagree about a repointed instance.
    fn affiliation(&self) -> Option<crate::privacy::affiliation::ModelAffiliation> {
        crate::providers::ucsf_gateway_affiliation(&self.resolved_endpoint)
    }

    fn get_model_config(&self) -> ModelConfig {
        self.model.clone()
    }

    #[tracing::instrument(
        skip(self, model_config, system, messages, tools),
        fields(model_config, input, output, input_tokens, output_tokens, total_tokens)
    )]
    async fn complete_with_model(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        // First, before the payload exists: a model no deployment serves is
        // refused inside `prepare_request`, so nothing is logged and nothing is
        // sent. The route follows the model THIS request names, which for
        // `complete_fast` is the fast model, not the chat's.
        let PreparedRequest {
            route,
            path,
            payload,
        } = self.prepare_request(model_config, system, messages, tools, false)?;
        let mut log = RequestLog::start(model_config, &payload)?;
        let response = self
            .with_retry(|| async {
                let payload_clone = payload.clone();
                self.post(&path, &payload_clone).await
            })
            .await
            .inspect_err(|e| {
                let _ = log.provider_error(e);
            })?;

        let (message, usage, response_model) = match route {
            Route::Responses => {
                let responses_api_response: ResponsesApiResponse =
                    serde_json::from_value(response.clone()).map_err(|e| {
                        ProviderError::ExecutionError(format!(
                            "Failed to parse responses API response: {}",
                            e
                        ))
                    })?;
                (
                    responses_api_to_message(&responses_api_response)?,
                    get_responses_usage(&responses_api_response),
                    responses_api_response.model.clone(),
                )
            }
            Route::ChatCompletions => {
                // A reply the filter blocked arrives as a 200 with an empty
                // message; read as a reply it was an empty answer that named
                // nothing. It is the stream's block, in the stream's words,
                // and is not retried.
                if let Some(block) = content_filter_block_in_completion(&response) {
                    let _ = log.provider_error(&block);
                    return Err(block);
                }
                let usage = response.get("usage").map(get_usage).unwrap_or_else(|| {
                    tracing::debug!("Failed to get usage data");
                    Usage::default()
                });
                (response_to_message(&response)?, usage, get_model(&response))
            }
        };
        log.write(&response, Some(&usage))?;
        Ok((message, ProviderUsage::new(response_model, usage)))
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_restart_steering(&self) -> bool {
        true
    }

    /// T3-SH-3. Versa has no model listing, so the default check sent nothing
    /// and a wrong key was saved over the working one and shown Configured.
    ///
    /// The probe is a chat request with no messages. The gateway checks the key
    /// before it forwards anything, so a wrong key is refused (401) and a right
    /// one reaches Azure, which rejects the empty request (400) without running
    /// the model: nothing is generated and nothing is billed. Measured against
    /// the UCSF gateway on 2026-09-28: a wrong key got 401 `Invalid client id or
    /// secret` in 0.2 s, the real key got 400 `empty_array` in 0.6 s.
    ///
    /// It stays on the Chat Completions path for a model that otherwise takes
    /// the Responses route: the gateway judges the key before the route, and
    /// the deployment still rejects the empty request unrun. Measured
    /// 2026-10-05 on `gpt-5.6-sol-2026-07-09` and `gpt-5.6-luna-2026-07-09`: a
    /// wrong key got 401 `Invalid client id or secret` in 0.2 s, the real key
    /// 400 `empty_array` in 0.8 s.
    async fn check_credentials(&self) -> Result<(), ProviderError> {
        // The route of the model this instance was built for, or of the default
        // model when that one has no deployment: the key is the gateway's
        // question, not the deployment's. Either way it is the deployment's
        // Chat Completions path, the default's included: gpt-5.6-sol's answered
        // the probe like gpt-5.5's (measured 2026-10-05, above).
        let path = self
            .chat_completions_path(&self.model.model_name)
            .or_else(|_| self.chat_completions_path(VERSA_AZURE_DEFAULT_MODEL))?;
        let response = self
            .api_client
            .response_post(&path, &serde_json::json!({ "messages": [] }))
            .await?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let body = response.text().await.unwrap_or_default();
        match versa_gateway_credential_refusal(status, &body) {
            Some(reason) => Err(ProviderError::Authentication(reason)),
            None => Ok(()),
        }
    }

    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        // Same order as `complete_with_model`: refuse before anything is built.
        let PreparedRequest {
            route,
            path,
            payload,
        } = self.build_stream_request(system, messages, tools)?;
        let mut log = RequestLog::start(&self.model, &payload)?;

        let response = self
            .with_retry(|| async {
                let resp = self.api_client.response_post(&path, &payload).await?;
                handle_status_azure_openai(resp).await
            })
            .await
            .inspect_err(|e| {
                let _ = log.provider_error(e);
            })?;

        // The decoder must match the route.
        match route {
            Route::Responses => Ok(stream_responses_api(response, log)),
            Route::ChatCompletions => stream_openai_compat(response, log),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// That the public card's keys are never read is asserted where it can be
    /// seen — on a real `from_env` in `routing_tests` — not here.
    #[test]
    fn an_override_is_versas_own_key_or_the_default() {
        assert_eq!(resolve_override("default", Some("own".into())), "own");
        // Nothing stored: the shipped UCSF default, which is why onboarding never
        // needed to write these keys at all.
        assert_eq!(resolve_override("default", None), "default");
        // Blank is absent, not "point at nowhere".
        assert_eq!(resolve_override("default", Some("   ".into())), "default");
    }

    /// A refused read of the key names the store that refused it. While
    /// `BIOROUTER_DISABLE_KEYRING` selects the file store, Keychain advice would send the
    /// person to a store that was never asked; with the credential store, it is the usual
    /// cause and stays. Neither says the Azure CLI was tried, and neither holds the key.
    #[test]
    fn a_refused_key_read_names_the_store_that_refused_it() {
        use crate::config::{Config, ConfigError};
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let secrets = directory.path().join("secrets.yaml");
        let file =
            Config::new_with_file_secrets(directory.path().join("file.yaml"), &secrets).unwrap();
        let _env = env_lock::lock_env([("BIOROUTER_DISABLE_KEYRING", Some("1"))]);
        file.set_secret("VERSA_AZURE_API_KEY", &"synthetic-versa-value")
            .unwrap();
        // The file store refuses every read: its path is now a directory.
        std::fs::remove_file(&secrets).unwrap();
        std::fs::create_dir(&secrets).unwrap();
        file.invalidate_secrets_cache();
        let error = file
            .get_secret::<String>("VERSA_AZURE_API_KEY")
            .expect_err("a directory cannot be read as the secrets file");
        assert!(!matches!(error, ConfigError::NotFound(_)), "{error:?}");
        let refused = key_read_refusal(&file, &error).to_string();
        assert!(
            refused.starts_with("Could not read VERSA_AZURE_API_KEY from the file store"),
            "{refused}"
        );
        assert!(
            refused.contains(&secrets.display().to_string()),
            "{refused}"
        );
        assert!(!refused.contains("Keychain"), "{refused}");
        assert!(refused.contains("did NOT silently fall back to the Azure CLI"));
        assert!(!refused.contains("synthetic-versa-value"), "{refused}");

        // The credential store: the Keychain advice is the point.
        let keyring =
            Config::new(directory.path().join("keyring.yaml"), "synthetic-versa").unwrap();
        let refused = key_read_refusal(
            &keyring,
            &ConfigError::DeserializeError("synthetic refusal".into()),
        )
        .to_string();
        assert!(
            refused.starts_with("Could not read VERSA_AZURE_API_KEY from the credential store"),
            "{refused}"
        );
        assert!(refused.contains("Keychain"), "{refused}");
        assert!(refused.contains("did NOT silently fall back to the Azure CLI"));
    }

    use crate::providers::api_client::AuthMethod;
    use crate::providers::formats::openai::create_request;

    /// A catalog model on the Chat Completions route, named outright. The
    /// payload, path and probe tests below exercise that route, and they used
    /// to reach it through `VERSA_AZURE_DEFAULT_MODEL`; since the default
    /// became gpt-5.6-sol, which takes the Responses route, following the
    /// constant would have moved them off the route they exist to test.
    /// gpt-5.5 was the default through 1.92.1, so it is also the model most
    /// existing chats are bound to.
    pub(super) const CHAT_COMPLETIONS_MODEL: &str = "gpt-5.5-2026-04-24";

    /// A provider wired exactly like `from_env` builds one, minus the global
    /// config lookup. The point is that the assertions below run against a real
    /// `VersaAzureProvider`, so they gate `stream()`'s own code rather than
    /// re-asserting what `create_request` does when the test hands it the same
    /// arguments. Bound to [`CHAT_COMPLETIONS_MODEL`]; a test that needs
    /// another model sets `model` on the result.
    fn test_provider() -> VersaAzureProvider {
        let api_client = ApiClient::new(
            VERSA_AZURE_ENDPOINT.to_string(),
            AuthMethod::ApiKey {
                header_name: "api-key".to_string(),
                key: "test-key".to_string(),
            },
        )
        .expect("api client builds");

        VersaAzureProvider {
            api_client,
            deployment_override: None,
            api_version: VERSA_AZURE_API_VERSION.to_string(),
            model: ModelConfig::new_or_fail(CHAT_COMPLETIONS_MODEL),
            name: "versa_azure".to_string(),
            resolved_endpoint: VERSA_AZURE_ENDPOINT.to_string(),
            credential_source: VersaAzureCredentialSource::ApiKey,
        }
    }

    #[test]
    fn figure_preview_capability_requires_a_known_serving_binding() {
        let mut provider = test_provider();
        for model in [CHAT_COMPLETIONS_MODEL, VERSA_AZURE_DEFAULT_MODEL] {
            provider.model = ModelConfig::new_or_fail(model);
            let binding: &dyn Provider = &provider;
            assert!(binding.supports_figure_preview(), "{model}");
        }

        provider.model.toolshim = true;
        assert!(!provider.supports_figure_preview());
        provider.model.toolshim = false;

        provider.deployment_override = Some("uncatalogued-deployment".to_owned());
        assert!(!provider.supports_figure_preview());
        provider.deployment_override = None;

        provider.resolved_endpoint = "https://other.example/general".to_owned();
        assert!(!provider.supports_figure_preview());
        provider.resolved_endpoint = VERSA_AZURE_ENDPOINT.to_owned();

        provider.model = ModelConfig::new_or_fail("gpt-5-unknown-deployment");
        assert!(!provider.supports_figure_preview());

        provider.model = ModelConfig::new_or_fail(CHAT_COMPLETIONS_MODEL);
        provider.api_version = "2024-10-21".to_owned();
        assert!(provider.supports_figure_preview());
        provider.api_version = "2020-01-01".to_owned();
        assert!(!provider.supports_figure_preview());
    }

    #[test]
    fn figure_preview_appears_only_after_all_tool_replies_on_both_azure_routes() {
        use rmcp::model::{CallToolRequestParams, CallToolResult, Content, ResourceContents, Role};

        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aZ1sAAAAASUVORK5CYII=";
        let question = Message::user().with_text("draw a chart");
        let request = |name: &str| {
            Ok(CallToolRequestParams {
                task: None,
                name: name.to_owned().into(),
                arguments: None,
                meta: None,
            })
        };
        let calls = Message::assistant()
            .with_tool_request("figure-call", request("render_figure"))
            .with_tool_request("other-call", request("other_tool"));
        let answer = |id: &str, content: Vec<Content>| {
            Message::user().with_tool_response(
                id,
                Ok(CallToolResult {
                    content,
                    structured_content: None,
                    is_error: Some(false),
                    meta: None,
                }),
            )
        };
        let result = answer(
            "figure-call",
            vec![
                Content::resource(ResourceContents::TextResourceContents {
                    uri: "ui://figure/1".to_owned(),
                    mime_type: Some("text/html".to_owned()),
                    text: "<html>private-card-markup</html>".to_owned(),
                    meta: None,
                })
                .with_audience(vec![Role::User]),
                Content::text("figure-1 receipt"),
                Content::image(PNG, "image/png").with_audience(vec![Role::Assistant]),
                Content::image("private-user-image", "image/png").with_audience(vec![Role::User]),
            ],
        );
        let other = answer("other-call", vec![Content::text("other receipt")]);
        let messages = [question.clone(), calls, result, other];
        let data_url = format!("data:image/png;base64,{PNG}");
        for (model, responses) in [
            (CHAT_COMPLETIONS_MODEL, false),
            ("gpt-5.6-sol-2026-07-09", true),
        ] {
            let mut provider = test_provider();
            provider.model = ModelConfig::new_or_fail(model);
            let first = provider
                .build_stream_request("", std::slice::from_ref(&question), &[])
                .unwrap();
            assert!(!first.payload.to_string().contains("data:image"));

            let next = provider.build_stream_request("", &messages, &[]).unwrap();
            let serialized = next.payload.to_string();
            assert!(!serialized.contains("private-card-markup"));
            assert!(!serialized.contains("private-user-image"));
            assert_eq!(serialized.matches(&data_url).count(), 1);
            let items = next.payload[if responses { "input" } else { "messages" }]
                .as_array()
                .unwrap();
            let id = if responses { "call_id" } else { "tool_call_id" };
            let outputs = &items[items.len() - 3..];
            assert_eq!(outputs[0][id], "figure-call");
            assert_eq!(outputs[1][id], "other-call");
            assert_eq!(outputs[2]["role"], "user");
            let receipt = if responses { "output" } else { "content" };
            assert!(outputs[0][receipt]
                .as_str()
                .unwrap()
                .contains("figure-1 receipt"));
            let image = &outputs[2]["content"][0];
            let encoded = if responses {
                &image["image_url"]
            } else {
                &image["image_url"]["url"]
            };
            assert_eq!(encoded.as_str(), Some(data_url.as_str()));
        }
    }

    /// Task 5 rule 2, **wired** — not just the predicate behind it.
    ///
    /// `providers::ucsf_gateway_tier` is unit-tested on its own in
    /// `tier_tests.rs`, but a test of the predicate alone cannot see whether
    /// this provider calls it, or hands it the right field. Replace the body of
    /// `tier()` with an unconditional `Private`, or point it at a field that is
    /// not the resolved endpoint, and every one of those tests still passes.
    /// This one does not: `VERSA_AZURE_ENDPOINT` is user-writable config, so a
    /// `tier()` that ignores the endpoint hands a private badge to a provider
    /// posting transcripts wherever that config points.
    #[test]
    fn tier_follows_the_endpoint_this_instance_resolved() {
        let shipped = test_provider();
        assert_eq!(shipped.resolved_endpoint, VERSA_AZURE_ENDPOINT);
        assert_eq!(shipped.tier(), ProviderTier::Private);

        let mut elsewhere = test_provider();
        elsewhere.resolved_endpoint = "https://evil.example.com/general".to_string();
        // Same name, same metadata, same everything a name-keyed rule can see.
        assert_eq!(elsewhere.get_name(), shipped.get_name());
        assert_eq!(
            VersaAzureProvider::metadata().tier,
            ProviderTier::Private,
            "the type-level claim is still Private; only the instance demotes"
        );
        assert_eq!(elsewhere.tier(), ProviderTier::Public);
    }

    /// DR-26 (Task 46) rule, **wired** — the same argument as the tier test
    /// above, for the third axis.
    ///
    /// `providers::ucsf_gateway_affiliation` is unit-tested on its own in
    /// `affiliation_tests.rs`, but that cannot see whether this provider calls
    /// it or hands it the right field. Returning an unconditional
    /// `Institution("ucsf")` here — or keying it on `get_name()`, which is the
    /// obvious implementation — passes every one of those tests and hands a UCSF
    /// badge to an instance posting prompts wherever the user's
    /// `VERSA_AZURE_ENDPOINT` points.
    #[test]
    fn affiliation_follows_the_endpoint_this_instance_resolved() {
        use crate::privacy::affiliation::{InstitutionId, ModelAffiliation};

        let shipped = test_provider();
        assert_eq!(
            shipped.affiliation(),
            Some(ModelAffiliation::institution(InstitutionId::new("ucsf")))
        );

        let mut elsewhere = test_provider();
        elsewhere.resolved_endpoint = "https://evil.example.com/general".to_string();
        assert_eq!(elsewhere.get_name(), shipped.get_name());
        assert_eq!(
            elsewhere.affiliation(),
            None,
            "an instance that lost Private must lose `ucsf` with it"
        );
    }

    /// The **type-level** half, which is what a catalog can group by before
    /// anything is configured. `GET /config/providers` resolves the instance
    /// affiliation above only for a CONFIGURED provider, so on a fresh machine
    /// this metadata claim is the only thing that can name the institution.
    ///
    /// ⚠ It is deliberately weaker than `affiliation()`: it says where this
    /// provider SHIPS pointed, so a repointed instance still carries `ucsf`
    /// here while the test above proves `affiliation()` correctly drops it.
    /// A surface must prefer the instance answer wherever the daemon resolved
    /// one — see `ProviderMetadata::institutions`.
    #[test]
    fn the_shipped_metadata_names_the_institution_for_an_unconfigured_row() {
        let institutions = VersaAzureProvider::metadata().institutions.clone();
        assert_eq!(institutions.len(), 1);
        assert_eq!(institutions[0].id, "ucsf");
        assert_eq!(institutions[0].display_name.as_deref(), Some("UCSF"));
    }

    #[test]
    fn restore_binding_keeps_the_exact_route_and_auth_mode_without_the_api_key() {
        let provider = test_provider();
        let encoded = serde_json::to_value(provider.restore_binding()).unwrap();
        assert_eq!(encoded["kind"], "versa_azure");
        assert_eq!(encoded["endpoint"], VERSA_AZURE_ENDPOINT);
        assert_eq!(
            encoded["deployment"],
            deployment_for_model(CHAT_COMPLETIONS_MODEL).unwrap()
        );
        assert_eq!(encoded["api_version"], VERSA_AZURE_API_VERSION);
        assert_eq!(encoded["credential_source"], "api_key");
        assert!(!encoded.to_string().contains("test-key"));
    }

    #[tokio::test]
    async fn exact_credential_mode_never_switches_during_restore() {
        use std::collections::HashMap;

        let endpoint = || SecretFreeEndpoint::new(VERSA_AZURE_ENDPOINT.into()).unwrap();
        let missing = crate::config::with_config_overrides(
            HashMap::from([("VERSA_AZURE_API_KEY".into(), String::new())]),
            async {
                VersaAzureProvider::from_resolved(
                    ModelConfig::new_or_fail(VERSA_AZURE_DEFAULT_MODEL),
                    endpoint(),
                    VERSA_AZURE_DEFAULT_MODEL.into(),
                    VERSA_AZURE_API_VERSION.into(),
                    VersaAzureCredentialSource::ApiKey,
                )
            },
        )
        .await;
        assert!(
            missing.is_err(),
            "API-key mode must fail closed on an empty key"
        );

        let cli = crate::config::with_config_overrides(
            HashMap::from([(
                "VERSA_AZURE_API_KEY".into(),
                "new-key-that-must-not-change-mode".into(),
            )]),
            async {
                VersaAzureProvider::from_resolved(
                    ModelConfig::new_or_fail(VERSA_AZURE_DEFAULT_MODEL),
                    endpoint(),
                    VERSA_AZURE_DEFAULT_MODEL.into(),
                    VERSA_AZURE_API_VERSION.into(),
                    VersaAzureCredentialSource::AzureCli,
                )
            },
        )
        .await
        .unwrap();
        let encoded = serde_json::to_string(&cli.restore_binding()).unwrap();
        assert!(encoded.contains("azure_cli"));
        assert!(!encoded.contains("new-key-that-must-not-change-mode"));
    }

    /// The regression this file exists for: `stream()` must build a *streaming*
    /// payload. Flipping `for_streaming` to false in `build_stream_payload`
    /// sends a non-streaming body down a streaming-decoding path, which fails
    /// at the first chunk with "Failed to parse streaming chunk" and breaks
    /// every turn on this provider. Asserting on `create_request` directly
    /// cannot catch that, because the test supplies the flag itself.
    #[test]
    fn provider_stream_payload_opts_into_streaming_with_usage() {
        let provider = test_provider();
        let request = provider
            .build_stream_request("sys", &[], &[])
            .expect("streaming payload builds");
        assert_eq!(request.route, Route::ChatCompletions);
        assert_eq!(
            request.path,
            "openai/deployments/gpt-5.5-2026-04-24/chat/completions?api-version=2025-01-01-preview"
        );
        let payload = request.payload;

        assert_eq!(
            payload["stream"],
            serde_json::json!(true),
            "stream() must request a streamed response"
        );
        assert_eq!(
            payload["stream_options"]["include_usage"],
            serde_json::json!(true),
            "Azure needs stream_options.include_usage or usage/cost tracking breaks"
        );
    }

    /// A gpt-5.6 chat streams a Responses body to the v1 route, naming its
    /// deployment as `model`. Built by the provider, for the same reason as the
    /// test above: a test that called `create_responses_request` itself could
    /// not see the provider forgetting `stream` or the deployment.
    #[test]
    fn a_gpt_5_6_stream_request_is_a_responses_body_addressed_to_its_deployment() {
        for (model, deployment) in [
            ("gpt-5.6-sol-2026-07-09", "gpt-5.6-sol-2026-07-09"),
            ("gpt-5.6-terra-2026-07-09", "gpt-5.6-terra-2026-07-09"),
            ("gpt-5.6-luna-2026-07-09", "gpt-5.6-luna-2026-07-09"),
        ] {
            let mut provider = test_provider();
            provider.model = ModelConfig::new_or_fail(model);
            let request = provider
                .build_stream_request("sys", &[], &[])
                .expect("streaming payload builds");

            assert_eq!(request.route, Route::Responses, "{model}");
            assert_eq!(request.path, "openai/v1/responses", "{model}");
            let payload = request.payload;
            assert_eq!(payload["model"], deployment, "{model}");
            assert_eq!(payload["stream"], serde_json::json!(true), "{model}");
            assert_eq!(payload["store"], serde_json::json!(false), "{model}");
            assert!(payload["input"].is_array(), "{model}");
            assert!(
                payload.get("messages").is_none(),
                "{model}: a Chat Completions body"
            );
            assert!(
                payload.get("stream_options").is_none(),
                "{model}: Responses has no stream_options; usage arrives on response.completed"
            );
        }
    }

    /// `stream()` and `complete()` must post to the same deployment path, and
    /// `supports_streaming()` must stay true — it is hardcoded, so if it were
    /// removed the provider would quietly fall back to blocking generation and
    /// the latency win this change exists for would vanish with a green suite.
    #[test]
    fn provider_streams_posts_and_advertises_restart_steering() {
        let provider = test_provider();

        assert!(
            provider.supports_streaming(),
            "versa_azure must advertise streaming; without it the agent takes the \
             blocking complete() path and tool cards only appear at end of generation"
        );
        assert!(!provider.supports_live_steering());
        assert!(
            provider.supports_restart_steering(),
            "Versa Azure cannot inject into a running HTTP response, so a queued steer must restart it"
        );
        assert_eq!(
            provider
                .chat_completions_path(&provider.model.model_name)
                .unwrap(),
            "openai/deployments/gpt-5.5-2026-04-24/chat/completions?api-version=2025-01-01-preview"
        );
    }

    /// The Azure deployment path is shared by `complete` and `stream`; if these
    /// ever drift, streaming silently 404s while completion keeps working.
    #[test]
    fn chat_completions_path_is_azure_deployment_shaped() {
        let path = build_chat_completions_path("gpt-5.5-2026-04-24", "2025-01-01-preview");
        assert_eq!(
            path,
            "openai/deployments/gpt-5.5-2026-04-24/chat/completions?api-version=2025-01-01-preview"
        );
        assert!(
            !path.starts_with("chat/completions"),
            "versa_azure must not post to the plain OpenAI path"
        );
    }

    /// Guards the real trap: Azure only reports token usage on a streamed
    /// response when `stream_options.include_usage` is set.
    #[test]
    fn streaming_payload_sets_stream_and_usage_options() {
        let model = ModelConfig::new_or_fail(CHAT_COMPLETIONS_MODEL);
        let payload = create_request(&model, "sys", &[], &[], &ImageFormat::OpenAi, true)
            .expect("streaming request should build");

        assert_eq!(payload["stream"], serde_json::json!(true));
        assert_eq!(
            payload["stream_options"]["include_usage"],
            serde_json::json!(true),
            "Azure needs stream_options.include_usage or usage/cost tracking breaks"
        );
    }

    #[test]
    fn non_streaming_payload_does_not_set_stream() {
        let model = ModelConfig::new_or_fail(CHAT_COMPLETIONS_MODEL);
        let payload = create_request(&model, "sys", &[], &[], &ImageFormat::OpenAi, false)
            .expect("request should build");

        assert!(payload.get("stream").is_none());
        assert!(payload.get("stream_options").is_none());
    }

    /// The map the requests are routed by IS the measured snapshot, and the
    /// default model is on it.
    #[test]
    fn the_deployment_map_is_the_measured_snapshot() {
        assert_eq!(VERSA_AZURE_DEPLOYMENTS, super::routing_tests::MEASURED);
        assert_eq!(
            VERSA_AZURE_RETIRING_DEPLOYMENTS,
            super::routing_tests::MEASURED_RETIRING
        );
        for (model, deployment) in VERSA_AZURE_DEPLOYMENTS {
            assert_eq!(deployment_for_model(model), Some(*deployment));
        }
        assert!(deployment_for_model(VERSA_AZURE_DEFAULT_MODEL).is_some());
        assert_eq!(deployment_for_model("gpt-4.1-bogus-qa-probe"), None);
        // The short aliases are DeploymentNotFound at the gateway (measured).
        for alias in ["gpt-5.5", "gpt-4.1", "gpt-4o"] {
            assert_eq!(deployment_for_model(alias), None, "{alias}");
        }
        // Nothing GPT-6 is deployed, and GPT-5.6 only under its dated names
        // (measured 2026-10-05: all of these 404 `DeploymentNotFound`).
        for absent in [
            "gpt-6-sol-2026-09-22",
            "gpt-6-luna-2026-09-22",
            "gpt-6-astra-2026-09-03",
            "gpt-5.6",
            "gpt-5.6-sol",
        ] {
            assert_eq!(deployment_for_model(absent), None, "{absent}");
        }
    }

    /// The default is gpt-5.6-sol, and it is the first row offered: the desktop
    /// picker selects `known_models[0]` on a provider switch, not the default,
    /// so the two must agree. The first four rows are the GPT-5.6 tiers, then
    /// gpt-5.5, the default through 1.92.1.
    #[test]
    fn the_default_is_gpt_5_6_sol_and_offered_first() {
        assert_eq!(VERSA_AZURE_DEFAULT_MODEL, "gpt-5.6-sol-2026-07-09");
        assert_eq!(VERSA_AZURE_DEPLOYMENTS[0].0, VERSA_AZURE_DEFAULT_MODEL);
        let first_four: Vec<&str> = VERSA_AZURE_DEPLOYMENTS
            .iter()
            .take(4)
            .map(|(model, _)| *model)
            .collect();
        assert_eq!(
            first_four,
            [
                "gpt-5.6-sol-2026-07-09",
                "gpt-5.6-terra-2026-07-09",
                "gpt-5.6-luna-2026-07-09",
                "gpt-5.5-2026-04-24",
            ]
        );

        // What the pickers read is `metadata()`, so check it there too.
        let metadata = VersaAzureProvider::metadata();
        assert_eq!(metadata.default_model, VERSA_AZURE_DEFAULT_MODEL);
        assert_eq!(
            metadata.known_models[0].name, metadata.default_model,
            "the desktop would select another model than the default on a provider switch"
        );

        // A fresh chat on the default takes the Responses route, posting to its
        // own deployment.
        assert_eq!(
            deployment_for_model(VERSA_AZURE_DEFAULT_MODEL),
            Some("gpt-5.6-sol-2026-07-09")
        );
        assert_eq!(
            Route::for_model(VERSA_AZURE_DEFAULT_MODEL),
            Route::Responses
        );
    }

    /// The default model's own streaming request, built by the provider: a
    /// Responses body on the v1 route naming sol's deployment. The Chat
    /// Completions twin of this test is
    /// `provider_stream_payload_opts_into_streaming_with_usage`.
    #[test]
    fn the_default_models_stream_request_takes_the_responses_route() {
        let mut provider = test_provider();
        provider.model = ModelConfig::new_or_fail(VERSA_AZURE_DEFAULT_MODEL);
        let request = provider
            .build_stream_request("sys", &[], &[])
            .expect("streaming payload builds");
        assert_eq!(request.route, Route::Responses);
        assert_eq!(request.path, VERSA_AZURE_RESPONSES_PATH);
        assert_eq!(request.payload["model"], "gpt-5.6-sol-2026-07-09");
        assert_eq!(request.payload["stream"], serde_json::json!(true));
        assert!(request.payload.get("stream_options").is_none());
    }

    /// A model may not be both offered and retiring — it would be advertised
    /// while a date silently stopped routing it — and every retirement date
    /// must parse, or [`deployment_for_model_on`] would route it forever.
    #[test]
    fn the_retiring_table_is_disjoint_from_the_offered_one_and_dated() {
        for (model, deployment, retires) in VERSA_AZURE_RETIRING_DEPLOYMENTS {
            assert!(
                !VERSA_AZURE_DEPLOYMENTS
                    .iter()
                    .any(|(name, routed)| name == model || routed == deployment),
                "{model} is both offered and retiring"
            );
            assert!(
                chrono::NaiveDate::parse_from_str(retires, "%Y-%m-%d").is_ok(),
                "{model}: retirement date `{retires}` does not parse"
            );
        }
    }

    /// `biorouter configure` runs the same model check as a chat, so the refusal
    /// must not tell someone at the configure prompt to switch "this chat".
    #[test]
    fn the_no_deployment_refusal_names_no_chat() {
        let refusal = no_deployment_error("gpt-4.1-bogus-qa-probe").to_string();
        assert!(!refusal.contains("chat"), "{refusal}");
        assert!(
            refusal.ends_with("Choose one of those models."),
            "{refusal}"
        );
    }

    /// Both halves of a retiring deployment: routed until its retirement date,
    /// and never advertised — not by `metadata()`, and not as a model to move a
    /// chat onto when another one is refused.
    #[test]
    fn a_retiring_deployment_is_routed_but_never_offered() {
        let before = chrono::NaiveDate::from_ymd_opt(2026, 9, 25).unwrap();
        let advertised: Vec<String> = VersaAzureProvider::metadata()
            .known_models
            .into_iter()
            .map(|model| model.name)
            .collect();
        let refusal = no_deployment_error("gpt-4.1-bogus-qa-probe").to_string();
        for (model, deployment, _) in VERSA_AZURE_RETIRING_DEPLOYMENTS {
            assert_eq!(
                deployment_for_model_on(model, before),
                Some(*deployment),
                "a chat bound to {model} before its retirement stopped routing"
            );
            assert!(
                !advertised.iter().any(|name| name == model),
                "{model} is Deprecated on Azure and must not be offered"
            );
            assert!(
                !refusal.contains(model),
                "the refusal offered retiring {model}: {refusal}"
            );
            // Still a catalog deployment, so a persisted setting naming it can
            // never become an override that pins every model to it.
            assert_eq!(explicit_override(Some(deployment)), None, "{deployment}");
        }
    }

    /// From its retirement date a model is refused locally, with the models to
    /// switch to and the date it went, instead of being sent to a deployment
    /// that is gone or that Azure auto-upgraded to a different model. The day
    /// before, it still routes.
    #[test]
    fn a_retiring_deployment_stops_routing_on_its_retirement_date() {
        for (model, deployment, retires) in VERSA_AZURE_RETIRING_DEPLOYMENTS {
            let retires = chrono::NaiveDate::parse_from_str(retires, "%Y-%m-%d").unwrap();
            let eve = retires.pred_opt().unwrap();
            assert_eq!(deployment_for_model_on(model, eve), Some(*deployment));
            assert_eq!(deployment_for_model_on(model, retires), None, "{model}");
            assert_eq!(
                deployment_for_model_on(model, retires.succ_opt().unwrap()),
                None,
                "{model}"
            );

            let refusal = no_deployment_error(model).to_string();
            assert!(
                refusal.contains(&format!("Azure retired `{model}` on {retires}")),
                "{refusal}"
            );
            assert!(refusal.contains(VERSA_AZURE_DEFAULT_MODEL), "{refusal}");
        }
        // An offered model has no date and routes whatever the day.
        let far = chrono::NaiveDate::from_ymd_opt(2099, 1, 1).unwrap();
        assert_eq!(
            deployment_for_model_on(VERSA_AZURE_DEFAULT_MODEL, far),
            Some(VERSA_AZURE_DEFAULT_MODEL)
        );
    }

    /// Every deployment a shipped build ever stored as a chat's route, written
    /// out literally rather than read back from either table — so deleting a
    /// row (as the retiring table's doc once told maintainers to, after its
    /// date) fails here instead of turning the stored value into an override
    /// that pins every model in a reopened chat to that deployment.
    #[test]
    fn every_deployment_ever_routed_stays_a_non_override() {
        for shipped in [
            "gpt-5.5-2026-04-24",
            "gpt-5.4-mini-2026-03-17",
            "gpt-5.4-nano-2026-03-17",
            "gpt-5.2-2025-12-11",
            "gpt-5-2025-08-07",
            "gpt-5-mini-2025-08-07",
            "gpt-5-nano-2025-08-07",
            "gpt-4o-2024-11-20",
            // Offered from faf525961 (2026-09-11); retiring since 2026-09-25.
            "o4-mini-2025-04-16",
            "gpt-4.1-2025-04-14",
            "gpt-4.1-mini-2025-04-14",
            // Offered from 2026-10-05.
            "gpt-5.6-sol-2026-07-09",
            "gpt-5.6-terra-2026-07-09",
            "gpt-5.6-luna-2026-07-09",
        ] {
            assert_eq!(
                explicit_override(Some(shipped)),
                None,
                "{shipped} was stored as a route by a shipped build; keep recognising it"
            );
        }
    }

    /// Every catalog row, offered and retiring, as `(model, deployment)`.
    fn every_row() -> impl Iterator<Item = (&'static str, &'static str)> {
        VERSA_AZURE_DEPLOYMENTS
            .iter()
            .map(|(model, deployment)| (*model, *deployment))
            .chain(
                VERSA_AZURE_RETIRING_DEPLOYMENTS
                    .iter()
                    .map(|(model, deployment, _)| (*model, *deployment)),
            )
    }

    /// The ⚠ note on `VERSA_AZURE_DEPLOYMENTS`, enforced: GPT-6 and GPT-5.6
    /// refuse function tools combined with `reasoning_effort` on Chat
    /// Completions (measured 2026-10-05 on gpt-5.6), so every row of either
    /// family must take the Responses route, and every other row must stay on
    /// the Chat Completions route the gateway serves it correctly over. The
    /// routing tests' mock accepts any body, so only this can catch a row on
    /// the wrong route.
    ///
    /// The route is decided by the MODEL, so a row whose deployment belongs to
    /// a Responses family must have a model of that family too, or its
    /// requests would reach that deployment over Chat Completions.
    #[test]
    fn every_row_takes_the_route_its_family_needs() {
        for (model, deployment) in every_row() {
            let family_needs_responses = {
                let name = model.to_ascii_lowercase();
                name.starts_with("gpt-6") || name.starts_with("gpt-5.6")
            };
            let expected = if family_needs_responses {
                Route::Responses
            } else {
                Route::ChatCompletions
            };
            assert_eq!(Route::for_model(model), expected, "{model}");
            assert_eq!(
                Route::for_model(deployment),
                expected,
                "{model} posts to deployment `{deployment}`, which needs the other route"
            );
        }
    }

    /// The same rule, written out row by row, so a catalog change has to name
    /// the route it gives each model. Unlike `azure_openai`, gpt-5.5, gpt-5.4
    /// and o4-mini stay on Chat Completions: `model_uses_responses_api` routes
    /// them to Responses, and this provider deliberately does not ask it.
    #[test]
    fn each_catalog_model_takes_the_route_pinned_here() {
        let responses = [
            "gpt-5.6-sol-2026-07-09",
            "gpt-5.6-terra-2026-07-09",
            "gpt-5.6-luna-2026-07-09",
        ];
        let chat_completions = [
            "gpt-5.5-2026-04-24",
            "gpt-5.4-mini-2026-03-17",
            "gpt-5.4-nano-2026-03-17",
            "gpt-5.2-2025-12-11",
            "gpt-5-2025-08-07",
            "gpt-5-mini-2025-08-07",
            "gpt-5-nano-2025-08-07",
            "gpt-4o-2024-11-20",
            "o4-mini-2025-04-16",
            "gpt-4.1-2025-04-14",
            "gpt-4.1-mini-2025-04-14",
        ];
        for (model, _) in every_row() {
            assert!(
                responses.contains(&model) || chat_completions.contains(&model),
                "{model} is in the catalog but its route is not pinned here"
            );
        }
        for model in responses {
            assert!(deployment_for_model(model).is_some(), "{model}");
            assert_eq!(Route::for_model(model), Route::Responses, "{model}");
        }
        for model in chat_completions {
            assert!(every_row().any(|(name, _)| name == model), "{model}");
            assert_eq!(Route::for_model(model), Route::ChatCompletions, "{model}");
        }
        // The divergence from the public provider's predicate is deliberate.
        for model in [
            "gpt-5.5-2026-04-24",
            "gpt-5.4-mini-2026-03-17",
            "o4-mini-2025-04-16",
        ] {
            assert!(
                crate::providers::formats::openai::model_uses_responses_api(model),
                "{model}: if the shared predicate stops matching, this pin proves nothing"
            );
            assert_eq!(Route::for_model(model), Route::ChatCompletions, "{model}");
        }
        // A GPT-6 deployment, the day one exists, takes the route it needs.
        for model in [
            "gpt-6-sol-2026-09-22",
            "gpt-6-luna-2026-09-22",
            "GPT-6-astra",
        ] {
            assert_eq!(Route::for_model(model), Route::Responses, "{model}");
        }
    }

    /// The new rows are offered with their measured window, images, and a
    /// price, so a gpt-5.6 chat shows its gauge and its cost.
    #[test]
    fn the_gpt_5_6_rows_are_sized_and_priced() {
        // metadata() sizes each model through ModelConfig::context_limit(),
        // which honours BIOROUTER_CONTEXT_LIMIT; other tests in this binary set
        // it process-wide under env_lock, so a window assertion must hold it.
        let _guard = env_lock::lock_env([
            ("BIOROUTER_CONTEXT_LIMIT", None::<&str>),
            ("BIOROUTER_PREDEFINED_MODELS", None::<&str>),
        ]);
        let metadata = VersaAzureProvider::metadata();
        for (model, input, output) in [
            ("gpt-5.6-sol-2026-07-09", 4.0, 20.0),
            ("gpt-5.6-terra-2026-07-09", 2.0, 12.0),
            ("gpt-5.6-luna-2026-07-09", 0.20, 1.20),
        ] {
            let info = metadata
                .known_models
                .iter()
                .find(|info| info.name == model)
                .unwrap_or_else(|| panic!("{model} is not offered"));
            assert_eq!(info.context_limit, 1_050_000, "{model}");
            assert_eq!(
                info.supports_vision,
                Some(true),
                "{model} takes image input"
            );
            let pricing = crate::providers::pricing::provider_model_pricing("versa_azure", model)
                .unwrap_or_else(|| panic!("versa_azure/{model} must be priced"));
            assert!(
                (pricing.input_token_cost - input / 1_000_000.0).abs() < 1e-15,
                "{model} input {}",
                pricing.input_token_cost
            );
            assert!(
                (pricing.output_token_cost - output / 1_000_000.0).abs() < 1e-15,
                "{model} output {}",
                pricing.output_token_cost
            );
        }
    }

    #[test]
    fn only_a_deployment_the_catalog_does_not_know_is_an_override() {
        assert_eq!(explicit_override(None), None);
        assert_eq!(explicit_override(Some("")), None);
        assert_eq!(explicit_override(Some("   ")), None);
        assert_eq!(explicit_override(Some(NO_DEPLOYMENT_ROUTE)), None);
        for (_, deployment) in VERSA_AZURE_DEPLOYMENTS {
            assert_eq!(
                explicit_override(Some(deployment)),
                None,
                "{deployment} is a catalog deployment; the model picks it, an override cannot"
            );
        }
        assert_eq!(
            explicit_override(Some(" ucsf-preview-deployment ")).as_deref(),
            Some("ucsf-preview-deployment")
        );
        assert!(!is_catalog_deployment(NO_DEPLOYMENT_ROUTE));

        // Every default a setup surface ever persisted must stay a non-override:
        // the onboarding card wrote gpt-5.5 into `VERSA_AZURE_DEPLOYMENT_NAME`,
        // and a session row written by a build that still read the legacy
        // `AZURE_OPENAI_DEPLOYMENT_NAME` stored that key's default as its route.
        // Today each is a catalog deployment, which is the only reason it is
        // ignored — so trimming one from the catalog would silently turn it into
        // an override and pin every chat that carries it. If this fails after a
        // trim, keep recognising the value (a retired-defaults list beside the
        // catalog) rather than editing it out of this test.
        for shipped_default in [
            // Provider default 2026-05-07 .. 2026-07-02.
            "gpt-5.2-2025-12-11",
            // Provider default 2026-07-02 .. 1.92.1, and the onboarding card's.
            "gpt-5.5-2026-04-24",
            // Provider default after 1.92.1. No setup form writes a deployment
            // any more, but every chat bound to it stores it as its route.
            "gpt-5.6-sol-2026-07-09",
        ] {
            assert_eq!(
                explicit_override(Some(shipped_default)),
                None,
                "{shipped_default} was persisted by a setup form nobody chose it in"
            );
        }
    }

    /// A model no deployment serves still needs a VALID binding: `build`
    /// validates it, and a binding that fails validation is a restore that
    /// fails — a chat that will not open. Through the exact envelope a session
    /// row stores, and back, the refusal survives.
    #[tokio::test]
    async fn an_unmapped_models_refusal_survives_the_session_row() {
        use crate::providers::provider_binding::PersistedStandaloneProviderBinding;
        use std::collections::HashMap;

        let unmapped = "gpt-4.1-bogus-qa-probe";
        let endpoint = || SecretFreeEndpoint::new(VERSA_AZURE_ENDPOINT.into()).unwrap();
        let restored = crate::config::with_config_overrides(
            HashMap::from([("VERSA_AZURE_API_KEY".into(), "test-key".into())]),
            async {
                let bound = VersaAzureProvider::build(
                    ModelConfig::new_or_fail(unmapped),
                    endpoint(),
                    None,
                    VERSA_AZURE_API_VERSION.into(),
                    VersaAzureCredentialSource::ApiKey,
                )
                .expect("binding a model no deployment serves must not fail");
                let binding = bound.restore_binding();
                assert_eq!(
                    serde_json::to_value(&binding).unwrap()["deployment"],
                    NO_DEPLOYMENT_ROUTE
                );
                let row =
                    crate::providers::persisted_model_config_from_binding("versa_azure", binding)
                        .expect("the marker must pass the binding's own validation");
                let ProviderRestoreBinding::VersaAzure {
                    model,
                    endpoint,
                    deployment,
                    api_version,
                    credential_source,
                } = PersistedStandaloneProviderBinding::from_model_config(&row)
                    .unwrap()
                    .expect("a Versa row carries its exact route")
                    .into_binding("versa_azure")
                    .unwrap()
                else {
                    panic!("a Versa binding came back as another provider's");
                };
                VersaAzureProvider::from_resolved(
                    model,
                    endpoint,
                    deployment,
                    api_version,
                    credential_source,
                )
                .unwrap()
            },
        )
        .await;
        let error = restored
            .chat_completions_path(unmapped)
            .expect_err("the restored chat forgot that this model has no deployment");
        assert!(error.to_string().contains("no Versa deployment for model"));
    }

    /// `subagent_tool.rs` gives a child another model by rewriting only the
    /// binding's MODEL, leaving the parent's route in place. Through the factory
    /// path the child really takes, it must still post to its own model's
    /// deployment.
    #[tokio::test]
    async fn a_binding_whose_model_was_rewritten_follows_the_new_model() {
        use std::collections::HashMap;

        crate::config::with_config_overrides(
            HashMap::from([("VERSA_AZURE_API_KEY".into(), "test-key".into())]),
            async {
                let parent = VersaAzureProvider::from_resolved(
                    ModelConfig::new_or_fail(VERSA_AZURE_DEFAULT_MODEL),
                    SecretFreeEndpoint::new(VERSA_AZURE_ENDPOINT.into()).unwrap(),
                    VERSA_AZURE_DEFAULT_MODEL.into(),
                    VERSA_AZURE_API_VERSION.into(),
                    VersaAzureCredentialSource::ApiKey,
                )
                .unwrap();
                let mut binding = parent.restore_binding();
                binding.model_mut().model_name = "gpt-4o-2024-11-20".into();
                let row =
                    crate::providers::persisted_model_config_from_binding("versa_azure", binding)
                        .unwrap();
                let child = crate::providers::create_from_persisted("versa_azure", row)
                    .await
                    .unwrap();
                assert_eq!(child.get_model_config().model_name, "gpt-4o-2024-11-20");
                assert_eq!(
                    serde_json::to_value(child.restore_binding()).unwrap()["deployment"],
                    "gpt-4o-2024-11-20",
                    "the child kept its parent's deployment"
                );
            },
        )
        .await;
    }
}

#[cfg(test)]
mod shared_namespace_tests {
    use super::*;

    /// Configuring UCSF's PRIVATE Versa must not configure the PUBLIC Azure card.
    ///
    /// Reported from the field: setting up "Versa API Azure" made "Azure OpenAI"
    /// — public, commercial, explicitly not HIPAA-compliant — show a green
    /// Configured check. The mechanism was a shared config namespace:
    ///
    ///   * `azure_openai` requires `AZURE_OPENAI_DEPLOYMENT_NAME`, and it is the
    ///     ONE required key it declares WITHOUT a default, so
    ///     `check_provider_configured` turns on precisely that key.
    ///   * `versa_azure` used to declare the same key (plus ENDPOINT and
    ///     API_VERSION) with UCSF defaults, and the setup form persists a
    ///     declared key's default — `DefaultProviderSetupForm` seeds it as a
    ///     value and `DefaultSubmitHandler` submits it.
    ///
    /// So one provider's setup silently satisfied another's configured-check,
    /// and the other was the weaker tier. This asserts the rule that prevents
    /// it, rather than the single key that happened to leak.
    #[test]
    fn versa_azure_declares_no_key_that_belongs_to_the_public_azure_provider() {
        let versa = VersaAzureProvider::metadata();
        let public = crate::providers::azure::AzureProvider::metadata();

        let public_required_without_default: Vec<&str> = public
            .config_keys
            .iter()
            .filter(|key| key.required && key.default.is_none())
            .map(|key| key.name.as_str())
            .collect();
        assert!(
            !public_required_without_default.is_empty(),
            "if the public provider stops having a deciding key this test is \
             vacuous — re-derive it rather than deleting it"
        );

        for key in &versa.config_keys {
            assert!(
                !public_required_without_default.contains(&key.name.as_str()),
                "versa_azure declares `{}`, which is what flips the PUBLIC \
                 azure_openai provider to Configured. Two providers must not \
                 share a config namespace when one of them is a different \
                 privacy tier.",
                key.name
            );
        }
    }

    /// …and the endpoint still resolves, because the provider falls back to its
    /// own constants rather than to a persisted key.
    #[test]
    fn dropping_the_shared_keys_does_not_change_where_versa_points() {
        assert_eq!(VERSA_AZURE_ENDPOINT, "https://unified-api.ucsf.edu/general");
        let versa = VersaAzureProvider::metadata();
        assert_eq!(
            versa.config_keys.len(),
            1,
            "the API key, and nothing else — the description says endpoint and \
             deployment are pre-configured"
        );
        assert_eq!(versa.config_keys[0].name, "VERSA_AZURE_API_KEY");
    }
}

/// F1 of the 2026-09-10 QA run: the model a chat names must be the model that
/// answers, or the turn must fail and say so. It was neither — every request
/// posted to gpt-5.5's deployment, and a model that does not exist at all
/// completed a turn normally.
///
/// Each provider here is built the way production builds it, through
/// `from_env` or `from_resolved`, and only its HTTP client is then pointed at a
/// local stand-in, so every assertion is on the path a real request took. (Both
/// constructors insist on an HTTPS endpoint, which a local server cannot offer;
/// re-aiming the client is the one liberty taken.)
#[cfg(test)]
mod routing_tests {
    use super::*;
    use crate::providers::errors::ProviderErrorKind;
    use std::collections::HashMap;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// The offered catalog as measured on 2026-10-05 (see
    /// `VERSA_AZURE_DEPLOYMENTS`), written out rather than read back from the
    /// constant, so changing the catalog is a deliberate edit here as well —
    /// re-probe the gateway first.
    ///
    /// In the offered order, which is part of the snapshot: the default first.
    pub(super) const MEASURED: &[(&str, &str)] = &[
        ("gpt-5.6-sol-2026-07-09", "gpt-5.6-sol-2026-07-09"),
        ("gpt-5.6-terra-2026-07-09", "gpt-5.6-terra-2026-07-09"),
        ("gpt-5.6-luna-2026-07-09", "gpt-5.6-luna-2026-07-09"),
        ("gpt-5.5-2026-04-24", "gpt-5.5-2026-04-24"),
        ("gpt-5.4-mini-2026-03-17", "gpt-5.4-mini-2026-03-17"),
        ("gpt-5.4-nano-2026-03-17", "gpt-5.4-nano-2026-03-17"),
        ("gpt-5.2-2025-12-11", "gpt-5.2-2025-12-11"),
        ("gpt-5-2025-08-07", "gpt-5-2025-08-07"),
        ("gpt-5-mini-2025-08-07", "gpt-5-mini-2025-08-07"),
        ("gpt-5-nano-2025-08-07", "gpt-5-nano-2025-08-07"),
        ("gpt-4o-2024-11-20", "gpt-4o-2024-11-20"),
    ];

    /// The deployments that answered on 2026-09-25 and 2026-10-05 but are
    /// Deprecated on Azure (see `VERSA_AZURE_RETIRING_DEPLOYMENTS`), with their
    /// retirement dates.
    pub(super) const MEASURED_RETIRING: &[(&str, &str, &str)] = &[
        ("o4-mini-2025-04-16", "o4-mini-2025-04-16", "2026-11-19"),
        ("gpt-4.1-2025-04-14", "gpt-4.1-2025-04-14", "2027-04-14"),
        (
            "gpt-4.1-mini-2025-04-14",
            "gpt-4.1-mini-2025-04-14",
            "2027-04-14",
        ),
    ];

    /// The QA run's own probe: a deployment that does not exist.
    const UNMAPPED: &str = "gpt-4.1-bogus-qa-probe";

    /// Where the Responses route lands on the stand-in.
    const RESPONSES_PATH: &str = "/openai/v1/responses";

    /// A stand-in gateway. It answers every completion with the deployment the
    /// request named as `model` (in the path on Chat Completions, in the body
    /// on Responses), which is what the real one does (measured on both routes,
    /// the second on 2026-10-05), and what `token_events.model_id` ends up
    /// recording.
    async fn gateway() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|request: &Request| {
                if request.url.path() == RESPONSES_PATH {
                    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                    return responses_answer(&body);
                }
                let deployment = request.url.path().split('/').nth(3).unwrap_or_default();
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": "chatcmpl-routing-test",
                    "object": "chat.completion",
                    "created": 0,
                    "model": deployment,
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": "ready"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                }))
            })
            .mount(&server)
            .await;
        server
    }

    /// The gateway's answer on the Responses route, in the shape measured on
    /// 2026-10-05: the body's `model` echoed back, a `function_call` when tools
    /// were offered (what all three gpt-5.6 deployments returned for a
    /// tool-bearing prompt), and usage on the response. When streamed, usage
    /// is on the terminal `response.completed` event.
    fn responses_answer(body: &Value) -> ResponseTemplate {
        let output = match body["tools"][0]["name"].as_str() {
            Some(tool) => serde_json::json!([{
                "type": "function_call",
                "id": "fc_routing_test",
                "call_id": "call_routing_test",
                "status": "completed",
                "name": tool,
                "arguments": "{\"id\":\"42\"}"
            }]),
            None => serde_json::json!([{
                "type": "message",
                "id": "msg_routing_test",
                "status": "completed",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "ready"}]
            }]),
        };
        let response = serde_json::json!({
            "id": "resp_routing_test",
            "object": "response",
            "created_at": 1,
            "status": "completed",
            "model": body["model"],
            "output": output,
            "usage": {"input_tokens": 7, "output_tokens": 2, "total_tokens": 9}
        });
        if body["stream"] != true {
            return ResponseTemplate::new(200).set_body_json(response);
        }
        let frames = [
            serde_json::json!({
                "type": "response.output_text.delta",
                "sequence_number": 1,
                "item_id": "msg_routing_test",
                "output_index": 0,
                "content_index": 0,
                "delta": "ready"
            }),
            serde_json::json!({
                "type": "response.completed",
                "sequence_number": 2,
                "response": {
                    "id": "resp_routing_test",
                    "object": "response",
                    "created_at": 1,
                    "status": "completed",
                    "model": body["model"],
                    "output": [{
                        "type": "message",
                        "id": "msg_routing_test",
                        "status": "completed",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": "ready"}]
                    }],
                    "usage": {"input_tokens": 7, "output_tokens": 2, "total_tokens": 9}
                }
            }),
        ];
        let sse: String = frames
            .iter()
            .map(|frame| format!("data: {frame}\n\n"))
            .collect();
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(sse)
    }

    /// Where each request went: its path on Chat Completions, and on Responses,
    /// whose path names no deployment, the path and the deployment its body
    /// named. One list pins both routes.
    async fn requested_routes(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .map(|request| {
                let path = request.url.path();
                if path == RESPONSES_PATH {
                    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                    format!(
                        "{path} model={}",
                        body["model"].as_str().unwrap_or_default()
                    )
                } else {
                    path.to_string()
                }
            })
            .collect()
    }

    /// What [`requested_routes`] records for a request for `model` posted to
    /// `deployment`.
    fn route_to(model: &str, deployment: &str) -> String {
        match Route::for_model(model) {
            Route::Responses => format!("{RESPONSES_PATH} model={deployment}"),
            Route::ChatCompletions => path_of(deployment),
        }
    }

    async fn requested_paths(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .map(|request| request.url.path().to_string())
            .collect()
    }

    /// The `api-version` each request carried, in order.
    async fn requested_api_versions(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter_map(|request| {
                request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "api-version")
                    .map(|(_, version)| version.into_owned())
            })
            .collect()
    }

    fn path_of(deployment: &str) -> String {
        format!("/openai/deployments/{deployment}/chat/completions")
    }

    fn aimed_at(mut provider: VersaAzureProvider, server: &MockServer) -> VersaAzureProvider {
        provider.api_client = ApiClient::new(
            server.uri(),
            AuthMethod::ApiKey {
                header_name: "api-key".to_string(),
                key: "test-key".to_string(),
            },
        )
        .expect("api client builds");
        provider
    }

    /// A key, Versa's deployment key as given, and its other two override keys
    /// blank — blank is absent — so the machine running the suite cannot leak
    /// its own configuration into what is being measured. Plus the public
    /// `azure_openai` card's deployment key as given, which `from_env` must not
    /// read; the tests that set it are how that is known.
    fn config(deployment: &str, public_deployment: &str) -> HashMap<String, String> {
        HashMap::from([
            ("VERSA_AZURE_API_KEY".into(), "test-key".into()),
            ("VERSA_AZURE_ENDPOINT".into(), String::new()),
            ("VERSA_AZURE_API_VERSION".into(), String::new()),
            ("VERSA_AZURE_DEPLOYMENT_NAME".into(), deployment.into()),
            (
                "AZURE_OPENAI_DEPLOYMENT_NAME".into(),
                public_deployment.into(),
            ),
        ])
    }

    async fn bound(model: &str, overrides: HashMap<String, String>) -> VersaAzureProvider {
        crate::config::with_config_overrides(
            overrides,
            VersaAzureProvider::from_env(ModelConfig::new_or_fail(model)),
        )
        .await
        .unwrap_or_else(|e| panic!("binding {model} must never fail for want of a route: {e}"))
    }

    /// A provider rebuilt from a restore binding that stored `deployment`.
    async fn restored(model: &str, deployment: &str) -> VersaAzureProvider {
        crate::config::with_config_overrides(config("", ""), async {
            VersaAzureProvider::from_resolved(
                ModelConfig::new_or_fail(model),
                SecretFreeEndpoint::new(VERSA_AZURE_ENDPOINT.into()).unwrap(),
                deployment.into(),
                VERSA_AZURE_API_VERSION.into(),
                VersaAzureCredentialSource::ApiKey,
            )
        })
        .await
        .unwrap_or_else(|e| panic!("a restore of {model} must never fail for want of a route: {e}"))
    }

    fn prompt() -> Vec<Message> {
        vec![Message::user().with_text("Reply with the single word ready.")]
    }

    /// The model the stand-in says answered — what `token_events.model_id` would
    /// record.
    async fn answered_by(provider: &VersaAzureProvider) -> Result<String, ProviderError> {
        provider
            .complete("system", &prompt(), &[])
            .await
            .map(|(_, usage)| usage.model)
    }

    #[tokio::test]
    async fn each_catalog_model_posts_to_its_own_deployment() {
        let server = gateway().await;
        for (model, _) in MEASURED {
            let provider = aimed_at(bound(model, config("", "")).await, &server);
            let answered = answered_by(&provider)
                .await
                .unwrap_or_else(|e| panic!("{model}: {e}"));
            assert_eq!(
                answered, *model,
                "the chat named {model}; another deployment answered"
            );
        }
        let expected: Vec<String> = MEASURED.iter().map(|(m, d)| route_to(m, d)).collect();
        assert_eq!(requested_routes(&server).await, expected);
        // Both routes are in the catalog, so the line above pins each of them.
        assert!(expected
            .iter()
            .any(|route| route.starts_with(RESPONSES_PATH)));
        assert!(expected
            .iter()
            .any(|route| !route.starts_with(RESPONSES_PATH)));
    }

    /// A chat bound to a retiring model — live or reopened from its session row
    /// — still reaches its own deployment until the retirement date, and is
    /// refused without a request from that date on. Which half a row takes
    /// depends on today's date, so the assertion follows the same clock the
    /// provider reads: this test never starts failing on a calendar date.
    #[tokio::test]
    async fn a_chat_bound_to_a_retiring_model_keeps_routing_until_retirement() {
        let today = chrono::Utc::now().date_naive();
        for (model, deployment, retires) in MEASURED_RETIRING {
            let server = gateway().await;
            let routed = today < chrono::NaiveDate::parse_from_str(retires, "%Y-%m-%d").unwrap();
            let live = aimed_at(bound(model, config("", "")).await, &server);
            let reopened = aimed_at(restored(model, deployment).await, &server);
            for provider in [&live, &reopened] {
                let answered = answered_by(provider).await;
                if routed {
                    assert_eq!(answered.unwrap(), *model, "{model} before {retires}");
                } else {
                    let error = answered.expect_err("a retired model was sent");
                    assert_eq!(error.kind(), ProviderErrorKind::ModelUnavailable);
                }
            }
            let expected = if routed {
                vec![path_of(deployment); 2]
            } else {
                Vec::new()
            };
            assert_eq!(requested_paths(&server).await, expected, "{model}");
            // The route a reopened chat stores is its own deployment while it
            // routes — never another model's, and never an override.
            if routed {
                assert_eq!(
                    serde_json::to_value(live.restore_binding()).unwrap()["deployment"],
                    *deployment
                );
            }
        }
    }

    /// `complete_fast` hands the FAST model to `complete_with_model`, so the
    /// deployment has to follow the model a request names, not the one the chat
    /// was bound to. It used to land on the chat's deployment too.
    #[tokio::test]
    async fn a_request_posts_to_the_deployment_of_the_model_it_names() {
        let server = gateway().await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let (_, usage) = provider
            .complete_with_model(
                &ModelConfig::new_or_fail("gpt-5.4-mini-2026-03-17"),
                "system",
                &prompt(),
                &[],
            )
            .await
            .unwrap();
        assert_eq!(usage.model, "gpt-5.4-mini-2026-03-17");
        assert_eq!(
            requested_paths(&server).await,
            vec![path_of("gpt-5.4-mini-2026-03-17")]
        );
    }

    fn lookup_tool() -> Tool {
        Tool::new(
            "lookup_record",
            "Look up a record",
            serde_json::json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            })
            .as_object()
            .unwrap()
            .clone(),
        )
    }

    async fn last_request(server: &MockServer) -> Request {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .pop()
            .expect("the stand-in saw a request")
    }

    fn body_of(request: &Request) -> Value {
        serde_json::from_slice(&request.body).unwrap()
    }

    fn text_of(message: &Message) -> String {
        message
            .content
            .iter()
            .filter_map(|content| content.as_text())
            .collect()
    }

    /// The combination Chat Completions refuses for gpt-5.6 (function tools
    /// with reasoning effort, measured 400 on 2026-10-05) goes to the v1
    /// Responses route instead: no `api-version`, the deployment as `model`,
    /// the same `api-key` header, and the tool call decoded from the answer.
    #[tokio::test]
    async fn a_gpt_5_6_model_posts_to_v1_responses_with_its_deployment_as_model() {
        use crate::agents::effort::ReasoningEffort;

        let responses_rows: Vec<_> = MEASURED
            .iter()
            .filter(|(model, _)| Route::for_model(model) == Route::Responses)
            .collect();
        assert_eq!(responses_rows.len(), 3, "sol, terra and luna");
        for (model, deployment) in responses_rows {
            let server = gateway().await;
            let mut provider = aimed_at(bound(model, config("", "")).await, &server);
            provider.model = provider
                .model
                .clone()
                .with_temperature(Some(0.4))
                .with_max_tokens(Some(4096))
                .with_reasoning_effort(Some(ReasoningEffort::Deep));

            let (message, usage) = provider
                .complete("system", &prompt(), &[lookup_tool()])
                .await
                .unwrap_or_else(|e| panic!("{model}: {e}"));
            let call = message
                .content
                .iter()
                .find_map(|content| match content {
                    crate::conversation::message::MessageContent::ToolRequest(request) => {
                        request.tool_call.as_ref().ok()
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{model}: the function call was lost"));
            assert_eq!(call.name, "lookup_record", "{model}");
            assert_eq!(usage.model, *deployment, "{model}");
            assert_eq!(usage.usage.total_tokens, Some(9), "{model}");

            let request = last_request(&server).await;
            assert_eq!(request.url.path(), RESPONSES_PATH, "{model}");
            assert_eq!(
                request.url.query(),
                None,
                "{model}: the v1 route takes no api-version"
            );
            assert_eq!(
                request
                    .headers
                    .get("api-key")
                    .and_then(|value| value.to_str().ok()),
                Some("test-key"),
                "{model}"
            );
            let sent = body_of(&request);
            assert_eq!(
                sent["model"], *deployment,
                "{model}: the v1 route names the deployment in the body"
            );
            assert!(sent.get("messages").is_none(), "{model}");
            assert!(sent["input"].is_array(), "{model}");
            assert_eq!(sent["store"], false, "{model}");
            assert_eq!(sent["tools"][0]["type"], "function", "{model}");
            assert_eq!(sent["tools"][0]["name"], "lookup_record", "{model}");
            assert_eq!(sent["reasoning"]["effort"], "high", "{model}");
            assert_eq!(sent["max_output_tokens"], 4096, "{model}");
            assert!(
                sent.get("temperature").is_none(),
                "{model}: a reasoning model refuses temperature"
            );
            assert!(sent.get("reasoning_effort").is_none(), "{model}");
            assert!(sent.get("stream").is_none(), "{model}");
        }
    }

    /// The same turn on gpt-5.5 and gpt-5.4-mini stays on Chat Completions
    /// (their deployment's path, the `api-version`, a top-level
    /// `reasoning_effort`), because the gateway serves them correctly there.
    #[tokio::test]
    async fn gpt_5_5_and_gpt_5_4_stay_on_chat_completions_with_tools_and_effort() {
        use crate::agents::effort::ReasoningEffort;

        for model in ["gpt-5.5-2026-04-24", "gpt-5.4-mini-2026-03-17"] {
            let server = gateway().await;
            let mut provider = aimed_at(bound(model, config("", "")).await, &server);
            provider.model = provider
                .model
                .clone()
                .with_reasoning_effort(Some(ReasoningEffort::Deep));
            provider
                .complete("system", &prompt(), &[lookup_tool()])
                .await
                .unwrap_or_else(|e| panic!("{model}: {e}"));

            let request = last_request(&server).await;
            assert_eq!(request.url.path(), path_of(model));
            assert_eq!(
                request.url.query(),
                Some("api-version=2025-01-01-preview"),
                "{model}"
            );
            let sent = body_of(&request);
            assert!(sent["messages"].is_array(), "{model}");
            assert!(sent.get("input").is_none(), "{model}");
            assert_eq!(sent["tools"][0]["function"]["name"], "lookup_record");
            assert_eq!(sent["reasoning_effort"], "high", "{model}");
        }
    }

    /// Streamed, a gpt-5.6 turn posts to v1 Responses and is decoded as a
    /// Responses stream: its text arrives, and the usage comes from the
    /// terminal `response.completed` event, since Responses has no
    /// `stream_options` to ask for it with.
    #[tokio::test]
    async fn a_gpt_5_6_model_streams_from_v1_responses() {
        use futures::TryStreamExt;

        let server = gateway().await;
        let provider = aimed_at(
            bound("gpt-5.6-terra-2026-07-09", config("", "")).await,
            &server,
        );
        let items = provider
            .stream("system", &prompt(), &[lookup_tool()])
            .await
            .expect("the Responses route streams")
            .try_collect::<Vec<_>>()
            .await
            .expect("the stream decodes as Responses events");
        let streamed: String = items
            .iter()
            .filter_map(|(message, _, _)| message.as_ref())
            .map(text_of)
            .collect();
        assert!(streamed.contains("ready"), "streamed {streamed:?}");
        let usage = items
            .iter()
            .find_map(|(_, usage, _)| usage.as_ref())
            .expect("response.completed carries the usage");
        assert_eq!(usage.usage.total_tokens, Some(9));
        assert_eq!(usage.model, "gpt-5.6-terra-2026-07-09");

        let request = last_request(&server).await;
        assert_eq!(request.url.path(), RESPONSES_PATH);
        assert_eq!(request.url.query(), None);
        let sent = body_of(&request);
        assert_eq!(sent["model"], "gpt-5.6-terra-2026-07-09");
        assert_eq!(sent["stream"], true);
        assert!(sent.get("stream_options").is_none());
        assert_eq!(sent["tools"][0]["name"], "lookup_record");
    }

    /// The route follows the model a REQUEST names, as the deployment does:
    /// `complete_fast` hands the fast model to `complete_with_model`, and a
    /// chat's fast model can be on the other route than the chat's own. Both
    /// directions.
    #[tokio::test]
    async fn the_fast_model_takes_its_own_route() {
        let server = gateway().await;
        let chat_completions_chat =
            aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let (_, usage) = chat_completions_chat
            .complete_with_model(
                &ModelConfig::new_or_fail("gpt-5.6-luna-2026-07-09"),
                "system",
                &prompt(),
                &[],
            )
            .await
            .unwrap();
        assert_eq!(usage.model, "gpt-5.6-luna-2026-07-09");

        let responses_chat = aimed_at(
            bound("gpt-5.6-sol-2026-07-09", config("", "")).await,
            &server,
        );
        let (_, usage) = responses_chat
            .complete_with_model(
                &ModelConfig::new_or_fail("gpt-5.4-mini-2026-03-17"),
                "system",
                &prompt(),
                &[],
            )
            .await
            .unwrap();
        assert_eq!(usage.model, "gpt-5.4-mini-2026-03-17");

        assert_eq!(
            requested_routes(&server).await,
            vec![
                format!("{RESPONSES_PATH} model=gpt-5.6-luna-2026-07-09"),
                path_of("gpt-5.4-mini-2026-03-17"),
            ]
        );
        let versions = requested_api_versions(&server).await;
        assert_eq!(
            versions,
            vec![VERSA_AZURE_API_VERSION],
            "only the Chat Completions request carries an api-version"
        );
    }

    /// A Responses-family model the catalog does not map is refused exactly as
    /// any other: before the payload is built, on every path, with nothing
    /// sent. The bare `gpt-5.6` and the GPT-6 ids are `DeploymentNotFound` at
    /// the gateway (measured 2026-10-05).
    #[tokio::test]
    async fn an_unmapped_responses_family_model_is_refused_before_anything_is_sent() {
        let server = gateway().await;
        for unmapped in ["gpt-5.6", "gpt-5.6-sol", "gpt-6-sol-2026-09-22"] {
            let provider = aimed_at(bound(unmapped, config("", "")).await, &server);
            let completed = answered_by(&provider)
                .await
                .expect_err("a model no deployment serves was answered");
            let streamed = match provider.stream("system", &prompt(), &[]).await {
                Ok(_) => panic!("{unmapped}: a model no deployment serves was streamed"),
                Err(error) => error,
            };
            let fast = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server)
                .complete_with_model(
                    &ModelConfig::new_or_fail(unmapped),
                    "system",
                    &prompt(),
                    &[],
                )
                .await
                .expect_err("a fast model no deployment serves was answered");
            for error in [&completed, &streamed, &fast] {
                let text = error.to_string();
                assert!(
                    text.contains(&format!("no Versa deployment for model `{unmapped}`")),
                    "{text}"
                );
                assert_eq!(error.kind(), ProviderErrorKind::ModelUnavailable, "{text}");
            }
        }
        assert!(
            requested_paths(&server).await.is_empty(),
            "a refused turn reached the gateway"
        );
    }

    /// An override in force serves a gpt-5.6 model too, and on the route the
    /// MODEL needs: v1 Responses, with the override as the body's `model`. A
    /// Chat Completions model under the same override posts to the override's
    /// Chat Completions path. Live and reopened, blocking and streamed.
    #[tokio::test]
    async fn an_override_in_force_carries_a_gpt_5_6_request_on_the_responses_route() {
        use futures::TryStreamExt;

        let server = gateway().await;
        let custom = "ucsf-preview-deployment";
        let live = aimed_at(
            bound("gpt-5.6-sol-2026-07-09", config(custom, "")).await,
            &server,
        );
        assert_eq!(answered_by(&live).await.unwrap(), custom);
        live.stream("system", &prompt(), &[])
            .await
            .unwrap()
            .try_collect::<Vec<_>>()
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(live.restore_binding()).unwrap()["deployment"],
            custom
        );
        let reopened = aimed_at(restored("gpt-5.6-sol-2026-07-09", custom).await, &server);
        assert_eq!(answered_by(&reopened).await.unwrap(), custom);
        let chat_completions = aimed_at(
            bound("gpt-4o-2024-11-20", config(custom, "")).await,
            &server,
        );
        assert_eq!(answered_by(&chat_completions).await.unwrap(), custom);

        let responses = format!("{RESPONSES_PATH} model={custom}");
        assert_eq!(
            requested_routes(&server).await,
            vec![
                responses.clone(),
                responses.clone(),
                responses,
                path_of(custom)
            ]
        );
    }

    #[tokio::test]
    async fn native_tool_function_envelopes_survive_multi_turn_streaming_http_requests() {
        use rmcp::model::{CallToolRequestParams, CallToolResult, Content};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string("data: [DONE]\n\n"),
            )
            .mount(&server)
            .await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let mut tools = biorouter_mcp::computer_use::contract::tools();
        for tool in &mut tools {
            tool.name = format!("computercontroller__{}", tool.name).into();
        }
        tools.extend(
            crate::agents::platform_tools::PlatformToolGates {
                scheduler: false,
                knowledge: false,
                session_blobs: false,
                workflows: true,
                bug_report: true,
                can_ask_a_person: true,
            }
            .tools(None),
        );
        let mut messages = vec![Message::user().with_text("Use only the synthetic fixture")];
        for turn in 0..=17 {
            let stream = provider
                .stream("Synthetic fixture only", &messages, &tools)
                .await
                .unwrap();
            drop(stream);
            if turn < 17 {
                let id = format!("fixture-{turn}");
                messages.push(Message::assistant().with_tool_request(
                    &id,
                    Ok(CallToolRequestParams {
                        name: "computercontroller__get_app_state".into(),
                        arguments: Some(rmcp::object!({"app":"Synthetic Fixture"})),
                        meta: None,
                        task: None,
                    }),
                ));
                messages.push(Message::user().with_tool_response(
                    &id,
                    Ok(CallToolResult::success(vec![
                        Content::text("Synthetic fixture state"),
                        Content::image("iVBORw0KGgo=", "image/png"),
                    ])),
                ));
            }
        }
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 18);
        for (turn, request) in requests.iter().enumerate() {
            let payload: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(payload["stream"], true);
            let sent = payload["tools"].as_array().unwrap();
            assert_eq!(sent.len(), tools.len());
            for (index, (envelope, tool)) in sent.iter().zip(&tools).enumerate() {
                assert_eq!(envelope["type"], "function", "turn {turn}, tool {index}");
                assert_eq!(
                    envelope["function"]["name"],
                    tool.name.as_ref(),
                    "turn {turn}, tool {index}"
                );
                assert!(envelope["function"]["parameters"].is_object());
                assert_eq!(envelope.as_object().unwrap().len(), 2);
            }
            assert!(!payload["messages"].as_array().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn reasoning_effort_requests_keep_the_selected_model_and_supported_parameters() {
        use crate::agents::effort::ReasoningEffort;
        use futures::TryStreamExt;

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|request: &Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                if body["stream"] == true {
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"ready\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
                } else {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "model":body["model"],
                        "choices":[{"message":{"role":"assistant","content":"ready"}}],
                        "usage":{"total_tokens":2}
                    }))
                }
            })
            .mount(&server)
            .await;
        let tools = vec![Tool::new(
            "test_tool",
            "A test tool",
            serde_json::json!({"type":"object","properties":{}})
                .as_object()
                .unwrap()
                .clone(),
        )];
        for model in [
            "gpt-5.5-2026-04-24",
            "gpt-5.4-mini-2026-03-17",
            "gpt-4o-2024-11-20",
        ] {
            for (effort, expected) in [
                (ReasoningEffort::Quick, "low"),
                (ReasoningEffort::Normal, "medium"),
                (ReasoningEffort::Deep, "high"),
            ] {
                let mut provider = aimed_at(bound(model, config("", "")).await, &server);
                provider.model = effort.apply_to_model(provider.model);
                provider
                    .complete("system", &prompt(), &tools)
                    .await
                    .unwrap();
                provider
                    .stream("system", &prompt(), &tools)
                    .await
                    .unwrap()
                    .try_collect::<Vec<_>>()
                    .await
                    .unwrap();
                let requests = server.received_requests().await.unwrap();
                for request in requests.iter().rev().take(2) {
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    assert_eq!(request.url.path(), path_of(model));
                    assert_eq!(body["model"], model);
                    assert_eq!(body["tools"][0]["function"]["name"], "test_tool");
                    if model.starts_with("gpt-5") {
                        assert_eq!(body["reasoning_effort"], expected);
                        assert!(body.get("temperature").is_none());
                        assert_eq!(body["messages"][0]["role"], "developer");
                    } else {
                        assert!(body.get("reasoning_effort").is_none());
                        if effort == ReasoningEffort::Quick {
                            assert_eq!(body["temperature"], 0.0);
                        }
                    }
                }
            }
        }
    }

    /// Azure marks a reply whose content filter failed to run with an
    /// `error` inside the choice's filter result, and still sends the reply.
    /// Measured on this gateway on 2026-11-11 (gpt-5.5, 3 of 7 harmless
    /// requests): the annotation rode the text chunks from the third on, to a
    /// `finish_reason` of `stop`. Biorouter used to end the turn on it as
    /// "Provider content filter failed", retry, and meet it again.
    #[tokio::test]
    async fn a_failed_content_filter_annotation_delivers_the_whole_reply() {
        use futures::StreamExt;

        let not_run = |text: &str, finish: &str| {
            format!(
                "data: {{\"id\":\"chatcmpl-x\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-5.5-2026-04-24\",\"choices\":[{{\"index\":0,\"finish_reason\":{finish},\"delta\":{{\"content\":\"{text}\"}},\"content_filter_result\":{{\"error\":{{\"code\":\"content_filter_error\",\"message\":\"SECRET_PROVIDER_PAYLOAD\"}}}},\"content_filter_results\":{{}}}}]}}\n\n"
            )
        };
        let body = [
            "data: {\"id\":\"\",\"object\":\"\",\"created\":0,\"model\":\"\",\"choices\":[],\"prompt_filter_results\":[{\"prompt_index\":0,\"content_filter_results\":{}}]}\n\n".to_string(),
            "data: {\"id\":\"chatcmpl-x\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-5.5-2026-04-24\",\"choices\":[{\"index\":0,\"finish_reason\":null,\"delta\":{\"role\":\"assistant\",\"content\":\"Blue\"},\"content_filter_results\":{}}]}\n\n".to_string(),
            not_run(" sky", "null"),
            not_run(".", "null"),
            not_run("", "\"stop\""),
            "data: [DONE]\n\n".to_string(),
        ]
        .concat();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let mut stream = provider.stream("system", &prompt(), &[]).await.unwrap();
        let mut text = String::new();
        while let Some(item) = stream.next().await {
            let (message, _, _) = item.expect("a failed filter does not end the reply");
            if let Some(message) = message {
                text.push_str(&message.as_concat_text());
            }
        }
        assert_eq!(text, "Blue sky.");
    }

    /// A real block is still fatal, says which categories in plain words, and
    /// carries nothing else the provider wrote.
    #[tokio::test]
    async fn a_content_filter_block_is_a_policy_error_naming_its_categories() {
        use futures::StreamExt;

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string("data: {\"choices\":[{\"index\":0,\"finish_reason\":\"content_filter\",\"content_filter_results\":{\"violence\":{\"filtered\":true,\"severity\":\"high\"},\"SECRET_PROVIDER_PAYLOAD\":{\"filtered\":false}}}]}\n\n"))
            .mount(&server)
            .await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let mut stream = provider.stream("system", &prompt(), &[]).await.unwrap();
        let error = stream.next().await.unwrap().unwrap_err();
        assert_eq!(error.kind(), ProviderErrorKind::Policy);
        assert!(!crate::agents::mistakes::is_recoverable(&error));
        let text = error.to_string();
        assert!(
            text.contains("Azure's content filter blocked this reply (flagged: violence)."),
            "{text}"
        );
        assert!(!text.contains("Stream decode error"));
        assert!(!text.contains("SECRET_PROVIDER_PAYLOAD"));
        assert!(stream.next().await.is_none());
    }

    /// Azure's refusal of a filtered prompt, as its documentation shows it
    /// ("Scenario 3"), with the verdict under `innererror`.
    fn filtered_prompt_refusal() -> ResponseTemplate {
        ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": {
                "message": "SECRET_PROVIDER_PARAGRAPH The response was filtered due to the prompt triggering Azure OpenAI's content management policy.",
                "type": null,
                "param": "prompt",
                "code": "content_filter",
                "status": 400,
                "innererror": {
                    "code": "ResponsibleAIPolicyViolation",
                    "content_filter_result": {
                        "hate": {"filtered": false, "severity": "safe"},
                        "jailbreak": {"filtered": true, "detected": true},
                        "violence": {"filtered": true, "severity": "high"}
                    }
                }
            }
        }))
    }

    fn assert_a_named_block_of_the_request(error: &ProviderError) {
        assert_eq!(error.kind(), ProviderErrorKind::Policy, "{error:?}");
        assert!(!crate::agents::mistakes::is_recoverable(error));
        let text = error.to_string();
        assert_eq!(
            text,
            "Request failed: Azure's content filter blocked this request (flagged: jailbreak, \
             violence). Revise the request or contact your provider administrator."
        );
        assert!(!text.contains("SECRET_PROVIDER_PARAGRAPH"));
        assert!(!text.contains("Bad request"));
    }

    /// A prompt Azure's filter blocks is an HTTP 400 on every route, streaming
    /// or not. It names the flagged categories in plain words, carries none of
    /// Azure's paragraph, and is sent exactly once: the same prompt is filtered
    /// the same way. It used to read "Bad request (400): The response was
    /// filtered due to the prompt triggering…", naming no category.
    #[tokio::test]
    async fn a_filtered_prompt_is_a_policy_block_naming_its_categories_and_not_retried() {
        for model in ["gpt-5.5-2026-04-24", "gpt-5.6-sol-2026-07-09"] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(filtered_prompt_refusal())
                .mount(&server)
                .await;
            let provider = aimed_at(bound(model, config("", "")).await, &server);

            let error = match provider.stream("system", &prompt(), &[]).await {
                Err(error) => error,
                Ok(_) => panic!("{model}: a filtered prompt never streams"),
            };
            assert_a_named_block_of_the_request(&error);
            assert_eq!(
                requested_paths(&server).await.len(),
                1,
                "{model}: sent once"
            );

            let error = answered_by(&provider)
                .await
                .expect_err("a filtered prompt never answers");
            assert_a_named_block_of_the_request(&error);
            assert_eq!(
                requested_paths(&server).await.len(),
                2,
                "{model}: sent once more"
            );
        }
    }

    /// Any other 400 keeps the reading it always had.
    #[tokio::test]
    async fn another_400_is_still_a_bad_request() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": {"code": "invalid_value", "message": "Unsupported parameter: 'temperature'."}
            })))
            .mount(&server)
            .await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let error = match provider.stream("system", &prompt(), &[]).await {
            Err(error) => error,
            Ok(_) => panic!("a 400 never streams"),
        };
        assert_eq!(
            error.to_string(),
            "Request failed: Bad request (400): Unsupported parameter: 'temperature'."
        );
        assert_eq!(error.kind(), ProviderErrorKind::InvalidRequest);
    }

    /// A reply Azure's filter blocked WITHOUT streaming (a title, a decision
    /// model, `complete_fast`) is a 200 with an empty message and
    /// `finish_reason: "content_filter"`. It is the stream's block, named the
    /// same way and sent once, not an empty answer.
    #[tokio::test]
    async fn a_completion_blocked_by_the_filter_is_a_named_policy_block_sent_once() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "chatcmpl-cf",
                "object": "chat.completion",
                "model": "gpt-5.5-2026-04-24",
                "choices": [{
                    "index": 0,
                    "finish_reason": "content_filter",
                    "message": {"role": "assistant"},
                    "content_filter_results": {
                        "self_harm": {"filtered": true, "severity": "medium"},
                        "SECRET_PROVIDER_PAYLOAD": {"filtered": false}
                    }
                }],
                "usage": {"prompt_tokens": 9, "completion_tokens": 0, "total_tokens": 9}
            })))
            .mount(&server)
            .await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let error = answered_by(&provider)
            .await
            .expect_err("a blocked reply is not an answer");
        assert_eq!(error.kind(), ProviderErrorKind::Policy, "{error:?}");
        assert!(!crate::agents::mistakes::is_recoverable(&error));
        assert_eq!(
            error.to_string(),
            "Request failed: Azure's content filter blocked this reply (flagged: self harm). \
             Revise the request or contact your provider administrator."
        );
        assert!(!error.to_string().contains("SECRET_PROVIDER_PAYLOAD"));
        assert_eq!(requested_paths(&server).await.len(), 1, "sent once");
    }

    /// A non-streamed reply whose filter failed to run is still the reply.
    #[tokio::test]
    async fn a_completion_whose_filter_did_not_run_is_the_reply() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "chatcmpl-nf",
                "object": "chat.completion",
                "model": "gpt-5.5-2026-04-24",
                "choices": [{
                    "index": 0,
                    "finish_reason": "stop",
                    "message": {"role": "assistant", "content": "ready"},
                    "content_filter_result": {
                        "error": {"code": "content_filter_error", "message": "The contents are not filtered"}
                    },
                    "content_filter_results": {}
                }],
                "usage": {"prompt_tokens": 9, "completion_tokens": 1, "total_tokens": 10}
            })))
            .mount(&server)
            .await;
        let provider = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        let (message, _) = provider
            .complete("system", &prompt(), &[])
            .await
            .expect("a failed filter does not end the reply");
        assert_eq!(message.as_concat_text(), "ready");
    }

    /// A gpt-5.6 chat that outgrows the window must compact, as a gpt-5.5 chat
    /// does. On the Responses route the gateway says so inside a 200 stream
    /// (frames as measured 2026-10-05 with a 1,060,000-token prompt to
    /// gpt-5.6-luna, long bodies trimmed), and the reply loop's compaction arm
    /// matches `ContextLengthExceeded` and nothing else. Decoded generically,
    /// the turn stopped with the provider's error object dumped into it.
    #[tokio::test]
    async fn a_gpt_5_6_stream_over_the_window_is_a_context_length_error() {
        use futures::StreamExt;

        const SAID: &str = "Your input exceeds the context window of this model. Please \
                            adjust your input and try again.";
        let frames = [
            serde_json::json!({"type": "response.created", "sequence_number": 0, "response": {
                "id": "resp_overflow", "object": "response", "created_at": 1,
                "status": "in_progress", "model": "gpt-5.6-luna-2026-07-09", "output": []}}),
            serde_json::json!({"type": "response.in_progress", "sequence_number": 1, "response": {
                "id": "resp_overflow", "object": "response", "created_at": 1,
                "status": "in_progress", "model": "gpt-5.6-luna-2026-07-09", "output": []}}),
            serde_json::json!({"type": "error", "sequence_number": 2, "error": {
                "type": "invalid_request_error", "code": "context_length_exceeded",
                "message": SAID, "param": "input"}}),
            serde_json::json!({"type": "response.failed", "sequence_number": 3, "response": {
                "id": "resp_overflow", "object": "response", "created_at": 1,
                "status": "failed", "model": "gpt-5.6-luna-2026-07-09", "output": [],
                "error": {"code": "context_length_exceeded", "message": SAID}}}),
        ];
        let sse: String = frames
            .iter()
            .map(|frame| {
                format!(
                    "event: {}\ndata: {frame}\n\n",
                    frame["type"].as_str().unwrap()
                )
            })
            .collect();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = aimed_at(
            bound("gpt-5.6-luna-2026-07-09", config("", "")).await,
            &server,
        );
        let mut stream = provider
            .stream("system", &prompt(), &[])
            .await
            .expect("the gateway answered 200");
        let error = stream
            .next()
            .await
            .expect("the stream yields its failure")
            .expect_err("the stream failed");
        assert_eq!(
            error,
            ProviderError::ContextLengthExceeded(SAID.to_string())
        );
        assert!(stream.next().await.is_none());
        assert_eq!(last_request(&server).await.url.path(), RESPONSES_PATH);
    }

    /// The QA probe itself. Refused readably, and NOTHING reaches the gateway —
    /// where it used to complete normally on gpt-5.5.
    #[tokio::test]
    async fn an_unmapped_model_is_refused_before_any_request_is_sent() {
        let server = gateway().await;
        let provider = aimed_at(bound(UNMAPPED, config("", "")).await, &server);

        let completed = answered_by(&provider)
            .await
            .expect_err("a model no deployment serves was answered");
        let streamed = match provider.stream("system", &prompt(), &[]).await {
            Ok(_) => panic!("a model no deployment serves was streamed"),
            Err(error) => error,
        };
        for error in [&completed, &streamed] {
            let text = error.to_string();
            assert!(
                text.contains(&format!("no Versa deployment for model `{UNMAPPED}`")),
                "{text}"
            );
            for (model, _) in MEASURED {
                assert!(
                    text.contains(model),
                    "the refusal must offer {model}: {text}"
                );
            }
            assert_eq!(error.kind(), ProviderErrorKind::ModelUnavailable, "{text}");
            assert!(
                !crate::agents::mistakes::is_recoverable(error),
                "a retry can never succeed, so the turn must stop on the first one: {text}"
            );
        }
        assert!(
            requested_paths(&server).await.is_empty(),
            "a refused turn reached the gateway"
        );

        // Positive control: the same stand-in DOES see a catalog model, so the
        // silence above is the refusal and not a server nobody could reach.
        let control = aimed_at(bound("gpt-5.5-2026-04-24", config("", "")).await, &server);
        answered_by(&control).await.unwrap();
        assert_eq!(
            requested_paths(&server).await,
            vec![path_of("gpt-5.5-2026-04-24")]
        );
    }

    /// From 2026-09-03 to 2026-09-11 the onboarding card upserted
    /// `VERSA_AZURE_DEPLOYMENT_NAME` with gpt-5.5-2026-04-24, the shipped
    /// default then, on every connect (it writes no deployment now), and until
    /// 2026-09-03 the setup form wrote the legacy key with the default of its
    /// day. Neither was a choice, so neither may pin the chat to one model.
    #[tokio::test]
    async fn a_persisted_default_deployment_does_not_pin_the_model() {
        let server = gateway().await;
        for overrides in [
            config("gpt-5.5-2026-04-24", ""),
            config("", "gpt-5.2-2025-12-11"),
            config("gpt-5.5-2026-04-24", "gpt-5.2-2025-12-11"),
        ] {
            let provider = aimed_at(bound("gpt-4o-2024-11-20", overrides).await, &server);
            assert_eq!(answered_by(&provider).await.unwrap(), "gpt-4o-2024-11-20");
        }
        // Nor is one of them licence to answer a model no deployment serves.
        let probe = aimed_at(
            bound(UNMAPPED, config("gpt-5.5-2026-04-24", "")).await,
            &server,
        );
        assert!(answered_by(&probe).await.is_err());
        assert_eq!(
            requested_paths(&server).await,
            vec![path_of("gpt-4o-2024-11-20"); 3]
        );
    }

    /// `AZURE_OPENAI_DEPLOYMENT_NAME` belongs to the PUBLIC `azure_openai`
    /// provider: it is the one key that card requires and ships no default for,
    /// so whoever set it up typed a deployment on THEIR Azure resource into it.
    /// Versa used to read it as a fallback, and a name the catalog does not know
    /// then served every Versa request. None of these may route one — each
    /// fails differently at the real gateway, so each is here. A catalog name in
    /// that key was never an override; for those see
    /// `a_persisted_default_deployment_does_not_pin_the_model`.
    #[tokio::test]
    async fn the_public_azure_cards_deployment_never_routes_a_versa_request() {
        let server = gateway().await;
        let public_deployments = [
            // A company deployment: DeploymentNotFound on every Versa turn.
            "my-gpt4o",
            // Azure's habit of naming a deployment after its model. The short
            // aliases are DeploymentNotFound at the gateway (measured).
            "gpt-4o",
            // A real UCSF deployment the catalog does not offer: the gateway
            // ANSWERS, so the wrong model replies and nothing says so — F1.
            // (Answered on 2026-09-11. This row named gpt-5-mini until that
            // was offered on 2026-09-25.)
            "o3-mini-2025-01-31",
        ];
        for public_deployment in public_deployments {
            let chat = aimed_at(
                bound("gpt-4o-2024-11-20", config("", public_deployment)).await,
                &server,
            );
            let answered = answered_by(&chat).await.unwrap();
            assert_eq!(
                requested_paths(&server).await.pop().unwrap_or_default(),
                path_of("gpt-4o-2024-11-20"),
                "the public azure_openai card's deployment `{public_deployment}` routed a \
                 Versa request for gpt-4o-2024-11-20"
            );
            assert_eq!(answered, "gpt-4o-2024-11-20");
            // The route a reopened chat reuses is the model's own too, so the
            // other card's value cannot be persisted into the session row.
            assert_eq!(
                serde_json::to_value(chat.restore_binding()).unwrap()["deployment"],
                "gpt-4o-2024-11-20",
                "`{public_deployment}` was written into the restore binding"
            );

            // Nor may it rescue a model no deployment serves.
            let probe = aimed_at(
                bound(UNMAPPED, config("", public_deployment)).await,
                &server,
            );
            assert!(
                answered_by(&probe).await.is_err(),
                "`{public_deployment}` answered for a model no Versa deployment serves"
            );
        }
        assert_eq!(
            requested_paths(&server).await,
            vec![path_of("gpt-4o-2024-11-20"); public_deployments.len()]
        );
    }

    /// The public card's other two keys. Wherever `VERSA_AZURE_ENDPOINT` was
    /// blank, its endpoint used to become Versa's, so a company's Azure
    /// resource received every Versa request — the transcript, with
    /// `VERSA_AZURE_API_KEY` in its `api-key` header — refused the key, and the
    /// instance turned Public. Its API version rode along on every request to
    /// the gateway.
    #[tokio::test]
    async fn the_public_azure_cards_endpoint_and_api_version_never_reach_versa() {
        let server = gateway().await;
        let mut public_card = config("", "my-gpt4o");
        public_card.insert(
            "AZURE_OPENAI_ENDPOINT".into(),
            "https://contoso.openai.azure.com".into(),
        );
        // Azure's GA version — and what Versa's own onboarding card wrote into
        // this key from 2026-05-30 to 2026-07-02, which is why it is this one.
        public_card.insert("AZURE_OPENAI_API_VERSION".into(), "2024-10-21".into());

        let chat = bound("gpt-4o-2024-11-20", public_card).await;
        let binding = serde_json::to_value(chat.restore_binding()).unwrap();
        assert_eq!(
            (&binding["endpoint"], chat.tier(), &binding["api_version"]),
            (
                &serde_json::json!(VERSA_AZURE_ENDPOINT),
                ProviderTier::Private,
                &serde_json::json!(VERSA_AZURE_API_VERSION),
            ),
            "the public azure_openai card's endpoint or API version reached a Versa chat"
        );

        // And on the wire: the version the gateway was actually sent.
        answered_by(&aimed_at(chat, &server)).await.unwrap();
        assert_eq!(
            requested_api_versions(&server).await,
            vec![VERSA_AZURE_API_VERSION]
        );
    }

    /// Every row written before this change stores gpt-5.5's deployment,
    /// whatever its model — the QA run read exactly that off a rebound chat. A
    /// restore must re-derive the route from the model, not carry it forward.
    #[tokio::test]
    async fn a_row_written_before_this_change_posts_to_its_own_models_deployment() {
        let server = gateway().await;
        let rebound = aimed_at(
            restored("gpt-4o-2024-11-20", "gpt-5.5-2026-04-24").await,
            &server,
        );
        assert_eq!(answered_by(&rebound).await.unwrap(), "gpt-4o-2024-11-20");
        assert_eq!(
            serde_json::to_value(rebound.restore_binding()).unwrap()["deployment"],
            "gpt-4o-2024-11-20",
            "the stale route was carried into the next binding"
        );

        let probe = aimed_at(restored(UNMAPPED, "gpt-5.5-2026-04-24").await, &server);
        assert!(
            answered_by(&probe).await.is_err(),
            "the QA probe's own row still answers from gpt-5.5"
        );
        assert_eq!(
            requested_paths(&server).await,
            vec![path_of("gpt-4o-2024-11-20")]
        );
    }

    /// The escape hatch survives: a deployment the catalog does not know serves
    /// every request, whatever the model names, and it survives a restore.
    #[tokio::test]
    async fn an_explicit_override_still_wins_for_every_model() {
        let server = gateway().await;
        let custom = "ucsf-preview-deployment";

        let live = aimed_at(
            bound("gpt-4o-2024-11-20", config(custom, "")).await,
            &server,
        );
        assert_eq!(answered_by(&live).await.unwrap(), custom);
        // Versa's own key is the one way to set it, and the public card's key
        // naming some other deployment does not compete with it.
        let beside_public = aimed_at(
            bound("gpt-4o-2024-11-20", config(custom, "my-gpt4o")).await,
            &server,
        );
        assert_eq!(answered_by(&beside_public).await.unwrap(), custom);
        // An override is the operator saying where requests go, so it serves a
        // model the catalog does not list as well.
        let unlisted = aimed_at(bound(UNMAPPED, config(custom, "")).await, &server);
        assert_eq!(answered_by(&unlisted).await.unwrap(), custom);

        let binding = serde_json::to_value(live.restore_binding()).unwrap();
        assert_eq!(binding["deployment"], custom);
        let restored = aimed_at(restored("gpt-4o-2024-11-20", custom).await, &server);
        assert_eq!(answered_by(&restored).await.unwrap(), custom);
        assert_eq!(requested_paths(&server).await, vec![path_of(custom); 4]);
    }

    /// The advertised catalog is exactly the measured one, and nothing outside
    /// it can be chosen.
    #[test]
    fn the_advertised_catalog_is_exactly_the_measured_deployments() {
        let metadata = VersaAzureProvider::metadata();
        let advertised: Vec<&str> = metadata
            .known_models
            .iter()
            .map(|model| model.name.as_str())
            .collect();
        let measured: Vec<&str> = MEASURED.iter().map(|(model, _)| *model).collect();
        assert_eq!(
            advertised, measured,
            "the advertised catalog changed; re-probe the gateway and update MEASURED"
        );
        assert_eq!(metadata.default_model, "gpt-5.6-sol-2026-07-09");
        assert_eq!(
            measured.first(),
            Some(&metadata.default_model.as_str()),
            "the default must be the first model offered"
        );
        assert!(
            !metadata.allows_unlisted_models,
            "\"Enter a model not listed...\" would offer a model that can only be refused"
        );
        // A retiring model is routed, so a chat bound to it still needs its own
        // window even though no picker offers it.
        let retiring = MEASURED_RETIRING.iter().map(|(model, _, _)| *model);
        for model in measured.into_iter().chain(retiring) {
            assert!(
                ModelConfig::has_declared_context_window(model),
                "{model} has no MODEL_CONTEXT_WINDOWS entry of its own"
            );
        }
    }

    /// T3-SH-3. A stand-in gateway answering the credential probe the way the
    /// UCSF one was measured to (2026-09-28), and what it received, for an
    /// instance bound to a Chat Completions model
    /// ([`super::tests::CHAT_COMPLETIONS_MODEL`], the model those measurements
    /// were taken on). The default model's probe has its own tests below.
    async fn probed(
        status: u16,
        body: serde_json::Value,
    ) -> (Result<(), ProviderError>, Vec<Request>) {
        probed_as(super::tests::CHAT_COMPLETIONS_MODEL, status, body).await
    }

    /// [`probed`], for an instance bound to `model`.
    async fn probed_as(
        model: &str,
        status: u16,
        body: serde_json::Value,
    ) -> (Result<(), ProviderError>, Vec<Request>) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        let provider = aimed_at(bound(model, config("", "")).await, &server);
        let outcome = provider.check_credentials().await;
        (
            outcome,
            server.received_requests().await.unwrap_or_default(),
        )
    }

    /// A gpt-5.6 instance's credential check stays on its deployment's Chat
    /// Completions path, although its turns take the Responses route: the
    /// gateway answered there exactly as for gpt-5.5 (measured 2026-10-05: a
    /// wrong key 401 `Invalid client id or secret`, the real key 400
    /// `empty_array`), so the probe still tells one key from the other and
    /// still generates nothing.
    #[tokio::test]
    async fn a_gpt_5_6_instance_probes_its_key_on_the_chat_completions_path() {
        let model = "gpt-5.6-sol-2026-07-09";
        let (outcome, requests) = probed_as(
            model,
            401,
            serde_json::json!({"error": "Invalid client id or secret"}),
        )
        .await;
        assert!(
            matches!(outcome, Err(ProviderError::Authentication(ref reason)) if reason == "Invalid client id or secret"),
            "{outcome:?}"
        );
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url.path(), path_of(model));
        let sent: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(sent, serde_json::json!({"messages": []}));

        let (outcome, _) = probed_as(
            model,
            400,
            serde_json::json!({"error": {"message": "Invalid 'messages': empty array.", "code": "empty_array"}}),
        )
        .await;
        assert!(outcome.is_ok(), "{outcome:?}");
    }

    /// The probe a new Versa configuration sends, and the fallback for an
    /// instance whose own model has no deployment: the DEFAULT model's
    /// deployment, on its Chat Completions path, whatever route the default's
    /// turns take. Follows the constant, so it holds for whichever model is
    /// the default; the measurement behind it for gpt-5.6-sol is on
    /// `a_gpt_5_6_instance_probes_its_key_on_the_chat_completions_path`.
    #[tokio::test]
    async fn the_default_and_an_unmapped_model_probe_the_defaults_chat_completions_path() {
        let refused = || serde_json::json!({"error": "Invalid client id or secret"});
        for model in [VERSA_AZURE_DEFAULT_MODEL, UNMAPPED] {
            let (outcome, requests) = probed_as(model, 401, refused()).await;
            assert!(
                matches!(outcome, Err(ProviderError::Authentication(_))),
                "{model}: {outcome:?}"
            );
            assert_eq!(requests.len(), 1, "{model}");
            assert_eq!(
                requests[0].url.path(),
                path_of(deployment_for_model(VERSA_AZURE_DEFAULT_MODEL).unwrap()),
                "{model}"
            );
            assert_ne!(requests[0].url.path(), RESPONSES_PATH, "{model}");
            assert_eq!(
                requests[0]
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "api-version")
                    .map(|(_, version)| version.into_owned())
                    .as_deref(),
                Some(VERSA_AZURE_API_VERSION),
                "{model}"
            );
        }
    }

    #[tokio::test]
    async fn a_key_the_gateway_does_not_know_is_refused_in_its_words() {
        let (outcome, requests) = probed(
            401,
            serde_json::json!({"error": "Invalid client id or secret"}),
        )
        .await;
        match outcome {
            Err(ProviderError::Authentication(reason)) => {
                assert_eq!(reason, "Invalid client id or secret")
            }
            other => panic!("a 401 is the key being refused, got {other:?}"),
        }
        // One request, to the model's own deployment, asking for nothing to be
        // generated: an empty message list, which Azure rejects unrun.
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].url.path(),
            path_of(super::tests::CHAT_COMPLETIONS_MODEL)
        );
        let sent: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(sent, serde_json::json!({"messages": []}));
    }

    #[tokio::test]
    async fn a_key_the_gateway_forwards_is_accepted_whatever_azure_says_next() {
        // What the real key got: the gateway let it through and Azure refused
        // the empty request. That says the key is good.
        let (outcome, _) = probed(
            400,
            serde_json::json!({"error": {"message": "Invalid 'messages': empty array.", "code": "empty_array"}}),
        )
        .await;
        assert!(outcome.is_ok(), "{outcome:?}");
        for status in [404, 429, 500, 503] {
            let (outcome, _) =
                probed(status, serde_json::json!({"error": {"message": "busy"}})).await;
            assert!(
                outcome.is_ok(),
                "{status} says nothing about the key: {outcome:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_403_refuses_only_when_it_names_the_credential() {
        // A 403 a valid key can meet too (a network rule, a policy) must never
        // roll a working key back.
        let (outcome, _) = probed(
            403,
            serde_json::json!({"error": {"message": "Access denied due to Virtual Network/Firewall rules."}}),
        )
        .await;
        assert!(outcome.is_ok(), "{outcome:?}");
        let (outcome, _) = probed(
            403,
            serde_json::json!({"error": "Invalid client id or secret"}),
        )
        .await;
        assert!(
            matches!(outcome, Err(ProviderError::Authentication(_))),
            "{outcome:?}"
        );
    }

    #[tokio::test]
    async fn a_gateway_that_cannot_be_reached_says_nothing_about_the_key() {
        // A port nothing listens on. Not a dropped MockServer: wiremock hands a
        // dropped server back to its pool, still listening, and the probe would
        // land in whichever test took it next.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let uri = format!("http://127.0.0.1:{port}");
        let mut provider = bound(VERSA_AZURE_DEFAULT_MODEL, config("", "")).await;
        provider.api_client = ApiClient::new(
            uri,
            AuthMethod::ApiKey {
                header_name: "api-key".to_string(),
                key: "test-key".to_string(),
            },
        )
        .unwrap();
        let outcome = provider.check_credentials().await;
        assert!(
            !matches!(outcome, Err(ProviderError::Authentication(_))),
            "a network failure is not a refusal: {outcome:?}"
        );
    }
}
