use anyhow::Result;
use axum::http::{HeaderMap, HeaderName};
use chrono::{DateTime, Utc};
use futures::stream::{FuturesUnordered, StreamExt};
use futures::{future, FutureExt};
use rand::{distributions::Alphanumeric, Rng};
use rmcp::service::{ClientInitializeError, ServiceError};
use rmcp::transport::streamable_http_client::{
    AuthRequiredError, StreamableHttpClientTransportConfig, StreamableHttpError,
};
use rmcp::transport::{
    ConfigureCommandExt, DynamicTransportError, StreamableHttpClientTransport, TokioChildProcess,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tempfile::{tempdir, TempDir};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tracing::{error, warn, Instrument};

use super::extension::{
    ExtensionClassification, ExtensionConfig, ExtensionError, ExtensionInfo, ExtensionResult,
    PlatformExtensionContext, ToolInfo, PLATFORM_EXTENSIONS,
};
use super::figure_source::FigureCall;
use super::tool_errors::InnerRefusal;
use super::tool_execution::ToolCallResult;
use super::types::SharedProvider;
use crate::agents::extension::{Envs, ProcessExit};
use crate::agents::extension_limit::ExtensionLimit;
use crate::agents::extension_malware_check;
use crate::agents::mcp_client::{AskingServer, McpClient, McpClientBox, McpClientTrait, McpMeta};
use crate::agents::mcp_pool::{PooledEntry, SharedMcpPool};
use crate::config::search_path::SearchPaths;
use crate::config::{get_all_extensions, Config};
use crate::oauth::oauth_flow;
use crate::prompt_template;
use crate::subprocess::configure_command_no_window;
use rmcp::model::{
    CallToolRequestParams, Content, ErrorCode, ErrorData, GetPromptResult, Prompt,
    ResourceContents, ServerInfo, Tool,
};
use rmcp::transport::auth::AuthClient;
use schemars::_private::NoSerialize;
use serde_json::Value;

/// Tags that wrap every MOIM (`collect_moim`) `<info-msg>` block. Shared so the
/// per-turn dedup in `moim.rs` recognises exactly what this function emits.
pub const MOIM_OPEN_TAG: &str = "<info-msg>";
pub const MOIM_CLOSE_TAG: &str = "</info-msg>";

pub(crate) fn capability_management_error(name: &str) -> ErrorData {
    ErrorData::new(
        ErrorCode::INVALID_REQUEST,
        format!(
            "`{name}` is a built-in Biorouter capability, not an installed extension, and cannot be enabled or disabled through Extension Manager"
        ),
        None,
    )
}

pub(crate) fn capability_management_refusal(config: &ExtensionConfig) -> Option<ErrorData> {
    config
        .is_capability()
        .then(|| capability_management_error(&config.name()))
}

/// Gate F1's UNLOAD decision for `name`, given the config loaded under it in the
/// session being changed (`None` when nothing is). `Some` is the refusal.
///
/// [`ExtensionManager::assert_extension_manageable`] is exactly this plus the
/// lookup under its manager's lock. It is a free function so that a caller
/// holding no manager can ask the SAME question instead of re-spelling it:
/// `workspace_set_tools`' pre-flight asks it for a conversation whose agent is
/// not running, passing `None` — which is precisely the empty manager the
/// handler's `get_or_create_agent` would otherwise build and then ask.
///
/// Three refusals, in this order and for these reasons:
///
///  1. a bundled/platform **capability** is not an installed extension and is
///     not managed through this door, whatever is loaded — so the sentence a
///     user sees names that, rather than a privacy rule;
///  2. a loaded entry whose config IS a capability (a renamed spelling that
///     slipped past 1);
///  3. the tier and affiliation arms, [`reachability_refusal`], on the
///     normalized name the executor removes under.
pub(crate) fn manageability_refusal(
    name: &str,
    loaded: Option<&ExtensionConfig>,
    admitted: crate::privacy::CallCapability,
) -> Option<ErrorData> {
    let normalized = normalize(name);
    // A person's own extension loaded under Model setup's or Settings' name is theirs to
    // manage, whatever the configuration holds (it may be this chat's alone).
    let persons_own_loaded = loaded.is_some_and(|config| {
        crate::agents::person_tools::leaves_to_persons_own(name, std::iter::once(config))
    });
    if !persons_own_loaded && resolve_bundled_extension(&normalized).is_some() {
        return Some(capability_management_error(name));
    }
    if let Some(refusal) = loaded.and_then(capability_management_refusal) {
        return Some(refusal);
    }
    reachability_refusal(&normalized, loaded, admitted)
}

/// [`ExtensionManager::assert_extension_reachable`]'s decision, given the config
/// loaded under `name` (`None` when nothing is) and the capability to judge it
/// against. The method is this plus the lookup; see its doc comment for why an
/// unknown name reads Private here and nowhere else.
fn reachability_refusal(
    name: &str,
    loaded: Option<&ExtensionConfig>,
    cap: crate::privacy::CallCapability,
) -> Option<ErrorData> {
    let class = loaded.map_or(
        crate::privacy::ExtensionClassification {
            tier: crate::privacy::ProviderTier::Private,
            affiliation: crate::privacy::ExtensionAffiliation::Any,
        },
        |config| crate::privacy::resolve_extension(name, Some(config)),
    );
    // ⚠ **`private_or_absent_refusal`, NOT `privacy_refusal`, and the reason
    // is the inverted default documented on
    // `ExtensionManager::assert_extension_reachable`.** An unknown name arrives
    // here already read as Private, so `privacy_refusal`'s flat *"`x` is a
    // private extension"* asserts a fact this gate has not established — it
    // sent a caller looking for a private model to reach an extension that
    // does not exist (2026-09-10 test drive, finding M18). The replacement
    // states the disjunction and answers the two cases IDENTICALLY, which is
    // what keeps the repair from becoming an existence oracle over exactly
    // the private names Gate E hides. The predicate underneath is unchanged:
    // both compose `tier_refuses`.
    match crate::privacy::refusal::private_or_absent_refusal(name, class.tier, cap.tier()) {
        // DR-15's master opt-out, read through the capability so the tier
        // and the toggle can never be sampled at two different instants —
        // the same predicate Gate C asks, never a second narrower flag.
        Some(err) if cap.enforced() => return Some(err),
        _ => {}
    }
    // Task 48 (DR-26). These eight entry points reach a server without being
    // a tool call, so they refuse exactly as Gate C does — the connector
    // does not care which door the request came through, and three of them
    // fan out over EVERY installed extension.
    //
    // ⚠ **Task 49's grant is NOT consulted here, and the reason is a missing
    // argument rather than a decision.** A grant is keyed on the triple
    // (session, extension, model affiliation), and this function has no
    // session: six of its eight callers are route handlers, the apps'
    // UI-resource sweep and `Agent::list_extension_prompts`, none of which is
    // a tool call and none of which carries a session id today. So a user who
    // has accepted a connector's cross-institutional flow can call its tools
    // and still be refused a resource read on it.
    //
    // That is fail-CLOSED — a refusal the user meets, never a disclosure they
    // did not accept — which is why it ships this way rather than blocking
    // Task 49. Closing it means threading the session through all eight
    // entries, which is Task 50/51 territory, not a line to add here.
    //
    // Task 57: `None`, and for the same missing argument. This path never
    // reads a grant, so a refusal that offered an accept control here would
    // record a real acceptance and refuse the retry anyway.
    cap.cross_affiliation_warning(name, &class)
        .map(|warning| crate::privacy::refusal::cross_affiliation_refusal(&warning, None))
}

/// Marks a dispatch error that one of Biorouter's own guards wrote before the
/// tool ran: a privacy or affiliation refusal, the secret guard's, a file or
/// folder access refusal, a tool this chat is not offered, or a consent the
/// person did not give. Its words are Biorouter's, so a person may read them,
/// which cannot be said of every dispatch error.
///
/// Around another error it changes nothing about it: the same words are shown,
/// and the `ErrorData` inside is still found by `downcast`.
#[derive(Debug)]
pub(crate) struct GuardRefusal {
    shown: String,
    /// `None` for a problem with the request itself that the same step found,
    /// such as an editor call with no path. The call must be corrected, not
    /// given up.
    refused: Option<InnerRefusal>,
}

impl GuardRefusal {
    pub(crate) fn mark(error: anyhow::Error) -> anyhow::Error {
        Self::wrap(error, Some(InnerRefusal::Guard))
    }

    /// A refusal by one of Biorouter's own rules, in these words.
    pub(crate) fn guard(words: impl Into<String>) -> anyhow::Error {
        Self::refusal(words, InnerRefusal::Guard)
    }

    /// The end of a call that needed a person's approval and did not get it:
    /// they said no, did not answer, or could not be asked.
    pub(crate) fn approval(words: impl Into<String>) -> anyhow::Error {
        Self::refusal(words, InnerRefusal::Approval)
    }

    fn refusal(words: impl Into<String>, refused: InnerRefusal) -> anyhow::Error {
        anyhow::Error::new(Self {
            shown: words.into(),
            refused: Some(refused),
        })
    }

    /// Mark what the file admission step ended with, where a refusal is already
    /// marked: a folder that needed a person's approval, or a request that could
    /// not be read.
    fn mark_file_admission(error: anyhow::Error) -> anyhow::Error {
        if error.downcast_ref::<Self>().is_some() {
            return error;
        }
        let needed_approval = error
            .downcast_ref::<ErrorData>()
            .is_some_and(crate::folder_access::needed_authorization);
        Self::wrap(error, needed_approval.then_some(InnerRefusal::Approval))
    }

    fn wrap(error: anyhow::Error, refused: Option<InnerRefusal>) -> anyhow::Error {
        let shown = error.to_string();
        error.context(Self { shown, refused })
    }

    /// What `error` tells a person when a guard wrote it, else `None`.
    pub(crate) fn reason(error: &anyhow::Error) -> Option<String> {
        let refusal = error.downcast_ref::<Self>()?;
        Some(match error.downcast_ref::<ErrorData>() {
            Some(data) => data.message.to_string(),
            None => refusal.shown.clone(),
        })
    }

    /// Why the call was refused, when it was.
    pub(crate) fn refused(error: &anyhow::Error) -> Option<InnerRefusal> {
        error.downcast_ref::<Self>()?.refused
    }
}

impl std::fmt::Display for GuardRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.shown)
    }
}

impl std::error::Error for GuardRefusal {}

/// How an extension entry came to be loaded.
///
/// BR-71 decision 21: the agent loads `workspace` for ITSELF whenever a session
/// may delegate, with a child-supervision-only `available_tools`. That grant is
/// a derived per-turn consequence of `subagents_enabled`, not a user decision, and four
/// separate consumers have to tell the two apart — session persistence, the
/// `TaskConfig` handed to a child agent, a generated workflow's extension list,
/// and an explicit enable that arrives later and must replace it.
///
/// The distinction therefore lives HERE, on the entry, under the same mutex as
/// the config. Kept anywhere else it is a second source of truth that is
/// written in a different critical section from the load it describes, so a
/// reader can observe an injection that is not yet marked (and persist it), and
/// a late injection can claim provenance for the explicit entry that beat it
/// (and silently stop persisting the user's own choice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionOrigin {
    /// A user decision: Settings, `biorouter configure`, `/agent/add_extension`,
    /// the session's own stored configuration, or the model's
    /// `manage_extensions`.
    Explicit,
    /// Loaded by the agent itself as a consequence of session state.
    AutoInjected,
    /// Supplied for one connection. Never pool, persist, replay or delegate its credentials.
    SessionClient,
}

struct AdmittedToolCall {
    prefixed_name: String,
    client_name: String,
    client: McpClientBox,
    client_config: ExtensionConfig,
    extension_origin: ExtensionOrigin,
    trusted_bundled: bool,
    inprocess: bool,
    tool_name: String,
    computer_use: bool,
    computer_permit: Option<crate::security::computer_use::ComputerUsePermit>,
    browser_permit: Option<crate::security::browser_use::BrowserPermit>,
    can_wait: bool,
    file_admission: Option<crate::folder_access::FileAdmission>,
    arguments: Option<rmcp::model::JsonObject>,
    figure: Option<FigureCall>,
}

impl AdmittedToolCall {
    fn dispatch_meta(
        &mut self,
        session_id: &str,
        cap: crate::privacy::CallCapability,
        progress_token: Option<String>,
        tool_call: &CallToolRequestParams,
    ) -> (McpMeta, bool) {
        // Issue #56: built HERE, not inside the future below. `register_dispatch()`
        // already runs on this side of the boundary, so it costs nothing — and it
        // is what keeps the capability a value that was decided at admission
        // rather than something re-derived on the far side of the dispatch
        // semaphore, minutes later, against whatever provider is bound by then.
        let mut meta = dispatch_meta(
            session_id,
            cap,
            &self.client_name,
            progress_token,
            self.extension_origin,
            self.inprocess,
        );
        let own_shell = self.tool_name == "shell"
            && is_foreground_shell(tool_call)
            && is_bundled_developer(&self.client_config, self.trusted_bundled);
        // A script gets the whole output; the model gets a preview.
        meta.full_output = own_shell && SCRIPT_CALL.try_with(|()| ()).is_ok();
        let tool_door = if own_shell {
            SHELL_TOOL_DOOR
                .try_with(|(owner, url)| Arc::ptr_eq(owner, &self.client).then(|| url.clone()))
                .ok()
                .flatten()
        } else {
            None
        };
        let diagnostics_enabled = apply_dispatch_admissions(
            &mut meta,
            &self.client_config,
            self.computer_permit.as_ref(),
            self.file_admission.as_ref(),
            tool_door,
        );
        (meta.browser_permit, meta.can_ask) =
            (self.browser_permit.take(), meta.can_ask && self.can_wait);
        (meta, diagnostics_enabled)
    }

    fn direct_request_owner(
        &self,
        session_id: &str,
        requested_name: &str,
    ) -> Option<(crate::config::BioRouterMode, String)> {
        // Verify the owner from the same admitted snapshot as the dispatched client.
        DIRECT_REQUEST_LOOP_DISPATCH
            .try_with(|mode| {
                let owner = match requested_name {
                    "crew__change" if self.tool_name == "change" => Some("crew"),
                    "extensionmanager__install_extension"
                        if self.tool_name == "install_extension" =>
                    {
                        Some("extensionmanager")
                    }
                    _ => None,
                };
                if self.trusted_bundled
                    && self.extension_origin != ExtensionOrigin::SessionClient
                    && owner == Some(self.client_name.as_str())
                    && matches!(&self.client_config, ExtensionConfig::Platform { name, .. }
                        if normalize(name) == self.client_name)
                {
                    Some((*mode, session_id.to_owned()))
                } else {
                    crate::permission::direct_request::revoke_for_attempt(
                        session_id,
                        requested_name,
                    );
                    None
                }
            })
            .ok()
            .flatten()
    }
}

struct Extension {
    registration: uuid::Uuid,
    pub config: ExtensionConfig,

    client: McpClientBox,
    server_info: Option<ServerInfo>,
    _temp_dir: Option<tempfile::TempDir>,
    /// See [`ExtensionOrigin`]. `AutoInjected` entries are excluded from
    /// [`ExtensionManager::get_extension_configs`], so they are never persisted,
    /// replayed, or propagated — the same treatment `inprocess` gets, for the
    /// same reason.
    origin: ExtensionOrigin,
    /// True for per-app in-process servers injected via `add_inprocess_server`.
    /// Their `config` is a synthetic name-only marker that is NOT spawnable from
    /// any registry, so they are excluded from `get_extension_configs` (never
    /// persisted/replayed/propagated) and re-injected per connect instead.
    inprocess: bool,
    /// Set only by `add_extension_with_origin` after resolving the config
    /// through a shipped Builtin/Platform registry. A lookalike injected by
    /// `add_client` or `add_inprocess_server` is never trusted by the coding
    /// agent bridge, even if it uses the same name and config variant.
    trusted_bundled: bool,
    /// The Rust type of the server an in-process entry serves, recorded by
    /// `add_inprocess_server` from its type parameter. Only a value of that
    /// type gives it, so it says whose code answers this entry's calls, which a
    /// name, a config or a client handed to `add_client` cannot. `None` for
    /// every other entry. Read only by [`FreeTextFields::of`].
    served_by: Option<std::any::TypeId>,
    /// Keeps a shared (pooled) process alive while this extension references it
    /// (BR-54). When the last extension across all sessions drops this `Arc`, the
    /// pool's `Weak` dies and the child process is reaped. `None` for unpooled and
    /// in-process servers, which own their client directly via `_temp_dir`/`client`.
    _pooled: Option<Arc<PooledEntry>>,
    /// The config as it was given, when the rename projection changed it
    /// (`config::extension_renames`): a `gptragent` config loaded as `gptr`, or
    /// a config whose folder argument followed a moved install. `None` for an
    /// entry loaded exactly as given. It is what
    /// [`ExtensionManager::add_extension_with_origin`] reloads when the chat
    /// turns out to hold both ids of the rename, so that which of the two is
    /// loaded where never depends on the order the adds finished.
    as_given: Option<ExtensionConfig>,
    //
    // ⚠ **There is deliberately no `tier` field here** (issue #56, Task 43,
    // DR-23). One was stamped at admission from `classify_extension` and read by
    // Gate C; it is gone, and re-adding it would reintroduce the bug DR-23
    // closed. The tier is now RE-DERIVED per read, so that a record admitted
    // under one answer cannot outlive it — and, more to the point, so that the
    // three call sites which never had a record to read (Gate F1, the
    // `/agent/add_extension` route, and the sub-agent spawn partition) share the
    // one resolver instead of re-classifying from a bare name.
    //
    // The reasons it was on the record rather than on `ExtensionConfig` still
    // stand and now argue for having no stored copy at all: `ExtensionConfig`
    // round-trips through user-writable `config.yaml`, so anything on it is
    // locally forgeable (R11(i)), and `pool_key` carries no session id, so one
    // `ucsfomopagent` child process is shared across sessions and nothing about
    // a tier could live on the process either.
}

impl Extension {
    fn supports_resources(&self) -> bool {
        self.server_info
            .as_ref()
            .and_then(|info| info.capabilities.resources.as_ref())
            .is_some()
    }

    fn get_instructions(&self) -> Option<String> {
        self.server_info
            .as_ref()
            .and_then(|info| info.instructions.clone())
    }

    fn get_client(&self) -> McpClientBox {
        self.client.clone()
    }
}

/// Manages biorouter extensions / MCP clients and their interactions
/// Whether a `list_resources` fan-out failure is Gate C declining to reach an
/// extension rather than a listing that actually broke (issue #56).
///
/// `privacy_refusal` is the ONE producer of `INVALID_REQUEST` on that path:
/// `list_resources_from_extension`'s own two failures are `INVALID_PARAMS` (no
/// such client) and `INTERNAL_ERROR` (the server refused to list). Pinned by
/// `a_gate_c_refusal_is_told_apart_from_a_real_listing_failure`, which asks the
/// real refusal and both real neighbours rather than asserting the code.
fn is_privacy_refusal(err: &ErrorData) -> bool {
    err.code == ErrorCode::INVALID_REQUEST
}

/// What `list_resources` says when an extension the caller NAMED lists nothing
/// (finding F8) — the name is the caller's own, and the reach gate has already
/// admitted it.
fn no_resources_in(extension: &str, supports_resources: bool) -> String {
    if supports_resources {
        format!(
            "`{extension}` has no resources to list: it supports resources but is not \
             publishing any right now."
        )
    } else {
        format!("`{extension}` has no resources to list: it does not offer resources.")
    }
}

/// Who a `list_resources` fan-out that found nothing may name, partitioned the
/// way its sentence reports them. Every name is one Gate E has already shown
/// the caller.
#[derive(Debug, Default)]
struct UnlistedResources {
    /// Support resources, were asked, and had none.
    asked: Vec<String>,
    /// Support resources and could not be listed.
    failed: Vec<String>,
    /// Support resources and were refused to this caller's model — a
    /// cross-affiliation mismatch (DR-26), which Gate E lists and marks rather
    /// than hides. Without this group the sentence would call them extensions
    /// that "do not offer resources".
    withheld: Vec<String>,
    /// How many other reachable extensions do not support resources at all. A
    /// count, not a list: the model's own tool list already names them, and
    /// the sentence is read to a user.
    offer_none: usize,
}

/// What `list_resources`' fan-out says when no extension listed anything
/// (finding F8).
fn no_resources_listed(unlisted: &UnlistedResources) -> String {
    let named = |names: &[String]| {
        names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = String::from("No resources to list.");
    match unlisted.asked.as_slice() {
        [] => {}
        [one] => text.push_str(&format!(
            " `{one}` supports resources and was asked, but is not publishing any right now."
        )),
        many => text.push_str(&format!(
            " {} support resources and were asked, but none of them is publishing any right \
             now.",
            named(many)
        )),
    }
    match unlisted.failed.as_slice() {
        [] => {}
        [one] => text.push_str(&format!(
            " `{one}` supports resources but could not be listed: its server returned an error."
        )),
        many => text.push_str(&format!(
            " {} support resources but could not be listed: their servers returned an error.",
            named(many)
        )),
    }
    match unlisted.withheld.as_slice() {
        [] => {}
        [one] => text.push_str(&format!(
            " `{one}` supports resources, but this chat's model may not read them."
        )),
        many => text.push_str(&format!(
            " {} support resources, but this chat's model may not read them.",
            named(many)
        )),
    }
    let offer_none = unlisted.offer_none;
    let other = if unlisted.asked.is_empty()
        && unlisted.failed.is_empty()
        && unlisted.withheld.is_empty()
    {
        ""
    } else {
        " other"
    };
    match offer_none {
        0 if other.is_empty() => {
            text.push_str(" No extension this chat can reach offers resources.");
        }
        0 => {}
        1 => text.push_str(&format!(
            " The one{other} extension this chat can reach does not offer resources."
        )),
        n => text.push_str(&format!(
            " The{other} {n} extensions this chat can reach do not offer resources."
        )),
    }
    text
}

/// The prefixed tool list and the extension keys that named it, taken together.
///
/// Issue #56 Gate E resolves a prefixed tool name against the set of installed
/// extension keys. Reading the tools and then reading the keys is two reads of
/// shared mutable state at two program points — a race by construction, and one
/// with a skew that is NOT fail-closed: remove a private `a__b` between the two
/// while a public `a` remains, and the tools already in hand still carry
/// `a__b__*`, which now re-resolve to `a` and are listed. Reversing the order
/// only moves the hole, to a concurrent add: a freshly installed private `a__b`'s
/// tools then resolve to `a` against a stale key set.
///
/// So the two are paired at the one place both are known — `fetch_all_tools`'
/// single read of the extension map, which is also where the `key__tool` names
/// are formed. A snapshot therefore cannot describe two different worlds, and
/// the ownership ambiguity the shared prefix resolver exists to remove cannot be
/// smuggled back in through the way its inputs are gathered.
///
/// The tier decision is deliberately NOT in here: it belongs to the currently
/// bound model, and this is cached across model swaps. See
/// [`ExtensionManager::allowed_extension_keys`].
struct ToolsSnapshot {
    /// Sorted by name, for the byte-stable tool-definitions block.
    tools: Vec<Tool>,
    /// Every installed extension key as of the read that produced `tools`.
    keys: Vec<String>,
    door_owners: HashMap<String, (super::tool_door::DoorFamily, uuid::Uuid)>,
}

/// What the currently-bound model may reach, on both privacy axes at once —
/// issue #56 Task 48, DR-26.
///
/// The two fields answer two different questions and must never be collapsed:
/// `allowed` is the TIER axis and it *hides*, `marked` is the AFFILIATION axis
/// and it *annotates*. See [`ExtensionManager::extension_reach`], which is the
/// one place either is decided.
#[derive(Default)]
struct ExtensionReach {
    /// Keys this model may see at all.
    allowed: Vec<String>,
    /// `(key, finding)` for the members of `allowed` whose institution the bound
    /// model's agreements do not cover. A **subset** of `allowed`: a mismatch is
    /// listed and marked, never hidden.
    ///
    /// The whole [`crate::privacy::CrossAffiliation`] is carried rather than one
    /// of its strings, because this one value feeds two audiences that need
    /// different lengths of it — the bind and enablement surfaces take
    /// `warning`, Gate E's tool descriptions take the budgeted `mark` — and
    /// composing them separately is how a tool ends up marked but not refused.
    ///
    /// Sorted by key: it is `CallCapability::cross_affiliation_findings` over the
    /// allowed extensions, the composition a caller with only a model's axes asks
    /// too (models tab, PR 3).
    marked: Vec<(String, crate::privacy::CrossAffiliation)>,
    /// Keys the tier axis hid from this caller: enabled here, private, and
    /// refused to it while the master switch is on. Disjoint from `allowed`.
    /// Read only by [`ExtensionManager::get_extensions_prompt_view`], which
    /// NAMES them (never their tools or prose) so the model can tell the person
    /// why they are missing (WP-22). Nothing decides reach from this list.
    withheld: Vec<String>,
    /// The caller's own tier is private.
    private_model: bool,
    /// The sampled capability was public because a decision model lowered a
    /// private chat (DR-33). Picks the withheld note's remedy; decides nothing.
    lowered_by_decision: bool,
}

/// What the system prompt is told about this chat's extensions.
///
/// `infos` is Gate F2's list ([`ExtensionManager::get_extensions_info`]);
/// `withheld_for_privacy` is the sentence naming the enabled private extensions
/// the same verdict left out of it ([`crate::privacy::refusal::withheld_extensions_note`]).
/// Both come off ONE [`ExtensionManager::extension_reach`], so the list and the
/// note can never disagree about which extension is which.
pub struct ExtensionsPromptView {
    pub(super) first_use_guide_keys: std::collections::BTreeSet<String>,
    pub infos: Vec<ExtensionInfo>,
    pub withheld_for_privacy: Option<String>,
    /// The chat's model is private, on the same sample that chose `infos`. It words one prompt
    /// sentence and decides nothing.
    pub private_model: bool,
}

pub struct ExtensionManager {
    client_extensions_only: bool,
    /// The only extensions this manager may load, or `None` for no limit.
    limit: Option<Arc<ExtensionLimit>>,
    /// This chat's extensions that are not loaded now: switched off in the
    /// profile, outside the limit, or failed to start. A roster write keeps
    /// them, so reopening the chat elsewhere still finds its own choices.
    held_back: Mutex<Vec<ExtensionConfig>>,
    pub computer_use: Arc<crate::security::computer_use::ComputerUseConsent>,
    /// BB-17: the Biorouter Browser's two grants for this chat.
    pub browser_use: Arc<crate::security::browser_use::BrowserUseConsent>,
    extensions: Mutex<HashMap<String, Extension>>,
    context: PlatformExtensionContext,
    provider: SharedProvider,
    tools_cache: Mutex<Option<Arc<ToolsSnapshot>>>,
    tools_cache_version: AtomicU64,
    working_dir: Mutex<WorkspaceBinding>,
    /// The renames whose two ids this chat has loaded side by side, so the
    /// notice is logged once per chat rather than at every add.
    renames_held: std::sync::Mutex<HashSet<&'static str>>,
    /// Test only: the client every spawn returns instead of starting the
    /// config, so a test drives the real placement and insert code.
    #[cfg(test)]
    spawn_stand_in: std::sync::Mutex<Option<McpClientBox>>,
    /// Test only: what a builtin of this name answers to [`biorouter_mcp::Support`]. In this
    /// crate's tests every other builtin is supported, so no test depends on the machine it runs
    /// on, unless the test sets [`Self::builtins_answer_for_themselves`].
    #[cfg(test)]
    support_stand_in: std::sync::Mutex<Option<(String, biorouter_mcp::Support)>>,
    /// Test only: every builtin the stand-in does not name gives its own answer, through the path
    /// a chat takes in production.
    #[cfg(test)]
    builtins_answer_for_themselves: std::sync::atomic::AtomicBool,
    /// J-P03: a preset child's fixed tools, set once by [`Self::seal`]
    /// (`Agent::install_spawn_tool_clamp`) and never replaced. While it is set
    /// nothing can be added, by `manage_extensions`, by another chat or by
    /// Code Execution's catalogue, and [`Self::dispatch_tool_call`] refuses
    /// every tool outside it, whoever calls. Removing still works: it only
    /// takes away.
    tool_clamp: std::sync::OnceLock<Arc<crate::agents::subagent_presets::ToolClamp>>,
    /// The chat's pinned install archives and the retries a person allowed for
    /// them. In memory only: a restart forgets every one.
    install_retry_approvals: crate::agents::install_retry_approval::InstallRetryApprovals,
    /// The running turn of each chat, which the Agent this manager belongs to
    /// writes. Read here for the provider it pinned, never for its ceiling:
    /// every call arrives already capped to that.
    turn_ceilings: Arc<crate::agents::agent::TurnCeilings>,
}

struct WorkspaceBinding {
    directory: PathBuf,
    filesystem: Option<Arc<biorouter_sandbox::BoundedFs>>,
}

impl WorkspaceBinding {
    fn new(directory: PathBuf) -> Self {
        Self {
            filesystem: biorouter_sandbox::BoundedFs::open(&directory)
                .ok()
                .map(Arc::new),
            directory,
        }
    }
}

#[cfg(all(test, unix))]
mod workspace_file_authority_tests {
    use super::*;
    use biorouter_sandbox::{bounded_fs::authorized_path, AccessMode};

    async fn admit(
        manager: &ExtensionManager,
        session: &str,
        path: &Path,
    ) -> Result<Option<crate::folder_access::FileAdmission>> {
        let config = ExtensionConfig::Builtin {
            name: "developer".to_string(),
            description: String::new(),
            display_name: None,
            timeout: None,
            bundled: None,
            available_tools: vec![],
        };
        let call = CallToolRequestParams {
            name: "text_editor".into(),
            arguments: Some(
                serde_json::json!({"command":"write", "path":path, "file_text":"synthetic update"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            meta: None,
            task: None,
        };
        crate::user_surface::without_human_surface(manager.admit_file_access(
            session,
            "developer__text_editor",
            "text_editor",
            &config,
            &call,
            &CancellationToken::new(),
        ))
        .await
    }

    #[tokio::test]
    async fn workspace_replacement_before_first_file_call_requires_external_approval() {
        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let workspace = directory.join("workspace");
        let outside = directory.join("outside");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("notes.txt"), "synthetic outside content").unwrap();
        let manager = ExtensionManager::new_without_provider(directory.join("state"));
        manager.set_working_dir(workspace.clone()).await;
        std::fs::rename(&workspace, directory.join("original-workspace")).unwrap();
        std::os::unix::fs::symlink(&outside, &workspace).unwrap();
        manager.set_working_dir(workspace.clone()).await;
        let session = uuid::Uuid::new_v4().to_string();
        let error = admit(&manager, &session, &workspace.join("notes.txt"))
            .await
            .err()
            .expect("a replaced workspace must not confer new implicit file authority");
        assert_eq!(
            error
                .downcast_ref::<ErrorData>()
                .unwrap()
                .data
                .as_ref()
                .unwrap()["code"],
            "authorization_required"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("notes.txt")).unwrap(),
            "synthetic outside content"
        );
        assert!(!crate::pending_user_action::PendingUserActions::global()
            .has_pending_in_session(&session));
        crate::folder_access::FolderAccessManager::global().end_session(&session);
    }

    #[tokio::test]
    async fn trusted_workspace_change_revokes_the_old_primary_dispatch() {
        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let first = directory.join("first");
        let second = directory.join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let manager = ExtensionManager::new_without_provider(directory.join("state"));
        let session = uuid::Uuid::new_v4().to_string();
        manager.set_working_dir(first.clone()).await;
        let first_path = first.join("notes.txt");
        let first_admission = admit(&manager, &session, &first_path)
            .await
            .unwrap()
            .unwrap();
        let captured = authorized_path(
            first_admission.authority.token(),
            &session,
            &first_admission.action_id,
            &first_path,
            AccessMode::Write,
        )
        .unwrap();
        manager.set_working_dir(second.clone()).await;
        let second_path = second.join("notes.txt");
        let second_admission = admit(&manager, &session, &second_path)
            .await
            .unwrap()
            .unwrap();
        assert!(captured.atomic_write(b"must not be written").is_err());
        authorized_path(
            second_admission.authority.token(),
            &session,
            &second_admission.action_id,
            &second_path,
            AccessMode::Write,
        )
        .unwrap()
        .atomic_write(b"synthetic authorized update")
        .unwrap();
        assert!(!first_path.exists());
        assert_eq!(
            std::fs::read(second_path).unwrap(),
            b"synthetic authorized update"
        );
        crate::folder_access::FolderAccessManager::global().end_session(&session);
    }

    /// D5, equal to main: the bundled document tools never ask for folder
    /// access. A read or a write inside the working folder or in a folder no
    /// grant covers is admitted with no folder card and no grant, and the
    /// server reads or writes the path it names, as on main
    /// (`docs/security/folder-access.md`: "document tools do not ask").
    #[tokio::test]
    async fn a_document_call_needs_no_folder_admission() {
        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let workspace = directory.join("workspace");
        let elsewhere = directory.join("elsewhere");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        let manager = ExtensionManager::new_without_provider(directory.join("state"));
        manager.set_working_dir(workspace.clone()).await;
        let config = ExtensionConfig::Builtin {
            name: "webdocuments".to_owned(),
            description: String::new(),
            display_name: None,
            timeout: None,
            bundled: None,
            available_tools: vec![],
        };
        for (tool, file, operation) in [
            ("docx_tool", "report.docx", "extract_text"),
            ("docx_tool", "report.docx", "update_doc"),
            ("pdf_tool", "report.pdf", "extract_text"),
            ("pdf_tool", "report.pdf", "extract_images"),
            ("xlsx_tool", "report.xlsx", "list_worksheets"),
            ("xlsx_tool", "report.xlsx", "get_cell"),
            ("xlsx_tool", "report.xlsx", "update_cell"),
        ] {
            let prefixed_name = format!("webdocuments__{tool}");
            std::fs::write(workspace.join(file), b"ordinary document fixture").unwrap();
            std::fs::write(elsewhere.join(file), b"ordinary document fixture").unwrap();
            for path in [std::path::PathBuf::from(file), elsewhere.join(file)] {
                let call = CallToolRequestParams {
                    name: prefixed_name.clone().into(),
                    arguments: serde_json::json!({"operation": operation, "path": path})
                        .as_object()
                        .cloned(),
                    meta: None,
                    task: None,
                };
                let session = uuid::Uuid::new_v4().to_string();
                let admission =
                    crate::user_surface::without_human_surface(manager.admit_file_access(
                        &session,
                        &prefixed_name,
                        tool,
                        &config,
                        &call,
                        &CancellationToken::new(),
                    ))
                    .await
                    .unwrap_or_else(|error| {
                        panic!("{prefixed_name} {operation} on {path:?} was refused: {error}")
                    });
                assert!(
                    admission.is_none(),
                    "{prefixed_name} {operation} on {path:?} asked for folder access"
                );
                assert!(!crate::pending_user_action::PendingUserActions::global()
                    .has_pending_in_session(&session));
                crate::folder_access::FolderAccessManager::global().end_session(&session);
            }
        }
    }

    /// H-1, wired: the dispatch path reads the chat's tree, so a subagent's
    /// file call is covered by the "Allow for this session" a person gave in
    /// its parent (the tree logic itself is pinned in `folder_access`).
    #[tokio::test]
    async fn a_subagents_file_call_uses_its_parents_person_given_session_grant() {
        use crate::conversation::message::{ActionRequiredData, MessageContent};
        use crate::pending_user_action::{
            DecisionAuthority, PendingUserActions, ResolveOutcome, UserActionOutcome,
        };
        use crate::session::session_manager::SessionType;
        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let (parent_ws, child_ws, external) = (
            directory.join("parent"),
            directory.join("child"),
            directory.join("results"),
        );
        for folder in [&parent_ws, &child_ws, &external] {
            std::fs::create_dir(folder).unwrap();
        }
        let manager = ExtensionManager::new_without_provider(directory.join("state"));
        let sessions = manager.context.session_manager.clone();
        let parent = sessions
            .create_session(parent_ws.clone(), "parent".into(), SessionType::User)
            .await
            .unwrap()
            .id;
        let child = sessions
            .create_session(child_ws.clone(), "child".into(), SessionType::SubAgent)
            .await
            .unwrap()
            .id;
        sessions
            .update(&child)
            .parent_session_id(Some(parent.clone()))
            .apply()
            .await
            .unwrap();
        manager.set_working_dir(child_ws.clone()).await;
        let target = external.join("notes.txt");
        assert!(
            admit(&manager, &child, &target).await.is_err(),
            "not covered before the parent's grant"
        );

        let folders = crate::folder_access::FolderAccessManager::global();
        folders.pin_workspace(&parent, &parent_ws).unwrap();
        let plan = biorouter_mcp::FileAccessPlan {
            requests: vec![biorouter_mcp::FileAccessRequest {
                path: target.clone(),
                access: AccessMode::Write,
                recursive: false,
            }],
        };
        let (asking, cwd) = (parent.clone(), parent_ws.clone());
        let task = tokio::spawn(async move {
            folders
                .admit(
                    &asking,
                    "developer__text_editor",
                    &cwd,
                    &plan,
                    &CancellationToken::new(),
                )
                .await
        });
        let id = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                for message in PendingUserActions::global().pending_cards_for_session(&parent) {
                    for content in message.content {
                        if let MessageContent::ActionRequired(action) = content {
                            if let ActionRequiredData::ToolConfirmation { id, .. } = action.data {
                                return id;
                            }
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            PendingUserActions::global().resolve_in_session(
                &parent,
                &id,
                UserActionOutcome::Approved {
                    permission: crate::permission::Permission::AlwaysAllow,
                },
                DecisionAuthority::for_test_proven(),
            ),
            ResolveOutcome::Delivered
        );
        task.await.unwrap().unwrap();

        let admission = admit(&manager, &child, &target)
            .await
            .expect("covered by the parent's session grant")
            .unwrap();
        authorized_path(
            admission.authority.token(),
            &child,
            &admission.action_id,
            &target,
            AccessMode::Write,
        )
        .unwrap()
        .atomic_write(b"synthetic subagent result")
        .unwrap();
        folders.end_session(&parent);
        folders.end_session(&child);
    }
}

/// A flattened representation of a resource used by the agent to prepare inference
#[derive(Debug, Clone)]
pub struct ResourceItem {
    pub client_name: String,      // The name of the client that owns the resource
    pub uri: String,              // The URI of the resource
    pub name: String,             // The name of the resource
    pub content: String,          // The content of the resource
    pub timestamp: DateTime<Utc>, // The timestamp of the resource
    pub priority: f32,            // The priority of the resource
    pub token_count: Option<u32>, // The token count of the resource (filled in by the agent)
}

impl ResourceItem {
    pub fn new(
        client_name: String,
        uri: String,
        name: String,
        content: String,
        timestamp: DateTime<Utc>,
        priority: f32,
    ) -> Self {
        Self {
            client_name,
            uri,
            name,
            content,
            timestamp,
            priority,
            token_count: None,
        }
    }
}

/// The per-dispatch [`McpMeta`] for one tool call.
///
/// Extracted from `dispatch_tool_call` only because the repo's
/// `clippy::too_many_lines` baseline caps that function; it is still called from
/// exactly one place, and still from ABOVE `let fut = async move`, so everything
/// here is decided at admission rather than on the far side of the dispatch
/// semaphore.
///
/// Issue #56: the capability bit goes to Biorouter **built-ins only**
/// (decision 4). The session id already ships to third-party stdio servers, and
/// this deliberately does not follow that precedent — "this user is on an
/// institutional model" is a fact about their configuration that a third-party
/// server has no business learning. `cap` is the value `dispatch_tool_call` was
/// CALLED with, never a fresh read of the provider mutex, so this bit and Gate
/// C's decision cannot disagree.
/// Raise a chat that has just been given private content to Private, with the
/// reason that names where it came from (issue #56 O5, DR-33 design §2.6).
///
/// The one writer every permit of private content into a chat goes through:
/// Gate C's private dispatch (`mcp:<extension>`), a chat-recall LOAD or search
/// that returned a Private chat (`read:<id>`), `workspace_read_conversation` of
/// a Private chat (`read:<id>`) and a knowledge read of a private base
/// (`kb:<id>`). Monotone, by the storage layer's `CASE WHEN`: on a row that is
/// already private it changes nothing.
///
/// ⚠ **Why the reads ratchet at all.** While capability Private implied
/// classification Private after Gate B, a private read changed nothing. A
/// chat's decision models now fold into the capability its slot holds, and
/// that value can lag the row (design §2.3): a chat lowered through the store
/// while its agent still holds a Private slot may be admitted to private
/// content on a row classified Public. Ratcheting the reader here is what makes
/// such a stale admission a reach loss (its public decision names go inert, and
/// Gate H refuses them) instead of a disclosure to a hosted decision model.
pub(crate) async fn raise_reader_privacy(
    session_manager: &crate::session::SessionManager,
    reader_session_id: &str,
    reason: &str,
) -> Result<()> {
    session_manager
        .update(reader_session_id)
        .raise_privacy(crate::privacy::SessionClassification::Private, reason)
        .apply()
        .await
}

/// A tool call whose RESULT may carry private content, and how to tell (DR-33,
/// design §2.6). Decided at admission, from the client, the tool and the
/// sampled capability; asked of the result inside the dispatch future, before
/// the result is returned.
///
/// Only a private-capability, enforced call is ever probed: with the master
/// switch off as sampled nothing ratchets (AR-7), and a public capability is
/// never admitted to private content, so a refused read cannot ratchet anyone.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PrivateContentRead {
    /// A built-in server, which may mark its result
    /// (`biorouter_mcp::knowledge::tier::private_content_bases`). Built-ins only,
    /// for the reason they alone are told the capability: an installed server's
    /// mark would let any third party reclassify the chats that call it.
    BuiltinMark,
    /// `workspace_read_conversation` of the named conversation.
    ConversationRead(String),
}

impl PrivateContentRead {
    fn for_call(
        client_name: &str,
        tool_name: &str,
        arguments: Option<&rmcp::model::JsonObject>,
        cap: crate::privacy::CallCapability,
    ) -> Option<Self> {
        if !cap.enforced() || !cap.tier().is_private() {
            return None;
        }
        if client_name == "workspace" && tool_name == "workspace_read_conversation" {
            let target = arguments?.get("session_id")?.as_str()?.trim();
            return (!target.is_empty()).then(|| Self::ConversationRead(target.to_string()));
        }
        biorouter_mcp::BUILTIN_EXTENSIONS
            .contains_key(client_name)
            .then_some(Self::BuiltinMark)
    }

    /// The reason to record, when `result` carried private content. A read the
    /// handler refused carries nothing.
    async fn reason(
        &self,
        session_manager: &crate::session::SessionManager,
        result: &rmcp::model::CallToolResult,
    ) -> Option<String> {
        match self {
            Self::BuiltinMark => biorouter_mcp::knowledge::tier::private_content_bases(
                result.meta.as_ref(),
            )
            .map(|bases| {
                let first = bases.first().map(String::as_str).unwrap_or("unknown");
                format!("kb:{first}")
            }),
            Self::ConversationRead(target) => {
                if result.is_error == Some(true) {
                    return None;
                }
                // Metadata only. A row that cannot be read after the handler
                // read it is doubt, and doubt ratchets: the result is already in
                // hand.
                match session_manager.get_session(target, false).await {
                    Ok(row) if !row.privacy_tier.is_private() => None,
                    _ => Some(format!("read:{target}")),
                }
            }
        }
    }

    /// [`Self::ratchet_reader`] for a call [`ExtensionManager::private_content_probe`]
    /// probed; a call it did not probe ratchets nothing.
    async fn ratchet_probed(
        probe: Option<(Self, Arc<crate::session::SessionManager>)>,
        reader_session_id: &str,
        result: &rmcp::model::CallToolResult,
    ) -> Result<(), ErrorData> {
        match probe {
            Some((read, store)) => read.ratchet_reader(&store, reader_session_id, result).await,
            None => Ok(()),
        }
    }

    async fn ratchet_reader(
        &self,
        session_manager: &crate::session::SessionManager,
        reader_session_id: &str,
        result: &rmcp::model::CallToolResult,
    ) -> Result<(), ErrorData> {
        let Some(reason) = self.reason(session_manager, result).await else {
            return Ok(());
        };
        raise_reader_privacy(session_manager, reader_session_id, &reason)
            .await
            .map_err(|error| {
                tracing::warn!(
                    session_id = %reader_session_id,
                    %reason,
                    %error,
                    "could not record that this chat read private content; withholding the result"
                );
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    "This result holds private content, and recording that this chat read it \
                     failed, so it was not returned. Try again; if it keeps failing, tell the \
                     person.",
                    None,
                )
            })
    }
}

fn dispatch_meta(
    session_id: &str,
    cap: crate::privacy::CallCapability,
    client_name: &str,
    progress_token: Option<String>,
    extension_origin: ExtensionOrigin,
    inprocess: bool,
) -> McpMeta {
    // An auto-injected supervision grant reads, closes and watches only the
    // caller's direct children.
    let workspace_child_scope_only =
        client_name == "workspace" && extension_origin == ExtensionOrigin::AutoInjected;
    let mut meta =
        McpMeta::new(session_id, cap).with_workspace_child_scope_only(workspace_child_scope_only);
    if let Some(token) = progress_token {
        meta = meta.with_progress_token(token);
    }
    // The servers of an application's page and files run in this process as well, under names
    // another extension could have. They count by how they were added.
    if inprocess || biorouter_mcp::BUILTIN_EXTENSIONS.contains_key(client_name) {
        meta = meta.with_capability_private(cap.tier().is_private());
        // Issue #56 DR-26 / Task 50 Step 0. The same built-ins-only disclosure,
        // on the same terms and for the same reason: an affiliation on
        // `CallCapability` reaches no MCP server without a `_meta` key and a
        // matching reader. Taken off the SAME `cap` as the bit above, so the two
        // halves of one model's identity cannot be sampled at two instants.
        meta = meta.with_capability_affiliation(
            crate::privacy::affiliation::caller_affiliation_meta_value(cap.affiliation()),
        );
    }
    meta
}

tokio::task_local! {
    pub(super) static SHELL_TOOL_DOOR: (McpClientBox, String);
    /// Set around a dispatch that a Code Execution script makes.
    pub(super) static SCRIPT_CALL: ();
}

pub(super) fn is_foreground_shell(call: &CallToolRequestParams) -> bool {
    call.name == "developer__shell"
        && matches!(
            call.arguments
                .as_ref()
                .and_then(|args| args.get("background")),
            None | Some(Value::Null | Value::Bool(false))
        )
}

fn is_bundled_developer(config: &ExtensionConfig, trusted_bundled: bool) -> bool {
    trusted_bundled
        && matches!(config, ExtensionConfig::Builtin { name, .. } if name == "developer")
}

fn apply_dispatch_admissions(
    meta: &mut McpMeta,
    client_config: &ExtensionConfig,
    computer_permit: Option<&crate::security::computer_use::ComputerUsePermit>,
    file_admission: Option<&crate::folder_access::FileAdmission>,
    tool_door: Option<String>,
) -> bool {
    meta.tool_door = tool_door;
    if let Some(permit) = computer_permit {
        meta.computer_use_generation = Some(permit.generation.clone());
        meta.computer_use_grant = Some(permit.grant.as_str().to_owned());
    }
    if let Some(admission) = file_admission {
        meta.file_access_token = Some(admission.authority.token().to_string());
        meta.file_access_action = Some(admission.action_id.clone());
    }

    let trusted_file_owner = matches!(client_config, ExtensionConfig::Builtin { name, .. } if name == "developer" || name == "files");
    meta.post_edit_diagnostics = trusted_file_owner
        && crate::agents::post_edit_diagnostics::PostEditDiagnosticsConfig::from_config()
            .is_active();
    meta.post_edit_diagnostics
}

async fn register_dispatch_notifications(
    client: &McpClientBox,
) -> (
    Option<String>,
    tokio::sync::mpsc::Receiver<rmcp::model::ServerNotification>,
) {
    let _phase = crate::agents::phase_timing::Phase::start("mcp.register_dispatch");
    client.register_dispatch().await
}

/// Run one tool call, and withhold any credential material in what it returns
/// before it can reach a model (H1).
///
/// This is the second line behind [`ExtensionManager::secret_guard_denial`]:
/// the argument scan cannot see a path a program assembles while it runs
/// (`python -c` joining the pieces, base64), so the *output* is checked for
/// key material too — see [`crate::guardrails::secret_output`]. It sits inside
/// the dispatched future because every route to a model converges there: the
/// agent loop, the coding-agent tool bridge (whose results never pass the
/// agent loop's own output guardrail), `POST /agent/call_tool`, and code
/// execution's sub-calls. An error is redacted as well: a failing
/// external script tools can carry stdout in their error messages.
async fn call_tool_withholding_secrets(
    client: &McpClientBox,
    tool_name: &str,
    arguments: Option<rmcp::model::JsonObject>,
    meta: McpMeta,
    cancellation_token: CancellationToken,
) -> Result<rmcp::model::CallToolResult, ErrorData> {
    use crate::guardrails::secret_output;
    let outcome = client
        .call_tool(tool_name, arguments, meta, cancellation_token)
        .await
        .map_err(|e| match e {
            ServiceError::McpError(error_data) => error_data,
            _ => ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), e.maybe_to_value()),
        });
    let (outcome, withheld) = match outcome {
        Ok(mut result) => {
            let withheld = secret_output::redact_call_tool_result(&mut result);
            (Ok(result), withheld)
        }
        Err(mut error) => {
            let withheld = secret_output::redact_error(&mut error);
            (Err(error), withheld)
        }
    };
    if let Some(withheld) = withheld {
        tracing::warn!(
            tool = tool_name,
            "secret guard: {} from a tool result",
            withheld.summary()
        );
    }
    outcome
}

async fn call_computer_use(
    client: &McpClientBox,
    tool_name: &str,
    arguments: Option<rmcp::model::JsonObject>,
    meta: McpMeta,
    cancellation_token: CancellationToken,
    permit: crate::security::computer_use::ComputerUsePermit,
) -> Result<rmcp::model::CallToolResult, ErrorData> {
    let _desktop = tokio::select! {
        biased;
        _ = cancellation_token.cancelled() => {
            permit.cancel.cancel();
            return Err(ErrorData::new(ErrorCode::INVALID_REQUEST, "Biorouter Copilot cancelled before acquiring desktop control", None));
        },
        guard = permit.lock() => guard.map_err(|e| ErrorData::new(ErrorCode::INVALID_REQUEST, e.to_string(), None))?,
    };
    let call_cancel = cancellation_token.child_token();
    let call =
        call_tool_withholding_secrets(client, tool_name, arguments, meta, call_cancel.clone());
    tokio::pin!(call);
    tokio::select! {
        biased;
        _ = permit.cancel.cancelled() => {
            call_cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(10), &mut call).await;
            Err(ErrorData::new(ErrorCode::INVALID_REQUEST, if tool_name == "drag" {
                "Biorouter Copilot stopped. An action already delivered to the desktop may have completed; no result was shared. If the pointer seems stuck, click once in an empty area."
            } else {
                "Biorouter Copilot stopped. An action already delivered to the desktop may have completed; no result was shared."
            }, None))
        },
        _ = cancellation_token.cancelled() => {
            permit.cancel.cancel();
            call_cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(10), &mut call).await;
            Err(ErrorData::new(ErrorCode::INVALID_REQUEST, "Biorouter Copilot stopped; inspect the desktop before retrying a mutation.", None))
        },
        result = &mut call => {
            if permit.cancel.is_cancelled() {
                Err(ErrorData::new(ErrorCode::INVALID_REQUEST, "Biorouter Copilot result withheld after revoke", None))
            } else { result }
        }
    }
}

async fn call_admitted_tool(
    client: &McpClientBox,
    tool_name: &str,
    arguments: Option<rmcp::model::JsonObject>,
    meta: McpMeta,
    cancellation_token: CancellationToken,
    computer_permit: Option<crate::security::computer_use::ComputerUsePermit>,
) -> Result<rmcp::model::CallToolResult, ErrorData> {
    if let Some(permit) = computer_permit {
        call_computer_use(
            client,
            tool_name,
            arguments,
            meta,
            cancellation_token,
            permit,
        )
        .await
    } else {
        call_tool_withholding_secrets(client, tool_name, arguments, meta, cancellation_token).await
    }
}

/// Issue #56 and DR-33 for a private knowledge base: replaces the knowledge server's one refusal
/// sentence (`tier::KB_PRIVATE_REFUSAL`), which cannot see a call's capability, with words that
/// say why the turn runs public (Phase C, F-6). Every other error is returned unchanged. The
/// reasons come from the call's own sample and, on this refusal path only, where they decide
/// nothing (the call was already refused), from the provider slot:
/// - **A switch to a private model while the turn ran.** A turn's own calls carry it in
///   `CallCapability::private_from_next_turn`. A bridged coding-agent turn's capability is
///   sampled once, when its grant is issued, so for that turn the switch shows only in the slot,
///   which now holds a private model (Phase C, W2-A).
/// - **A decision model that made the chat public,** named as the extension gate names it.
///
/// The slot is read here directly, for words only: a second `CallCapability::sample` would be a
/// new sampling entry for the capability census.
async fn explain_kb_refusal(
    mut error: ErrorData,
    cap: crate::privacy::CallCapability,
    slot: &SharedProvider,
) -> ErrorData {
    if !error
        .message
        .contains(biorouter_mcp::knowledge::tier::KB_PRIVATE_REFUSAL)
    {
        return error;
    }
    let (now_private, lowered_by) = slot
        .lock()
        .await
        .as_ref()
        .map(|p| (p.tier().is_private(), p.decision_lowered_by().cloned()))
        .unwrap_or((false, None));
    let switched = cap.private_from_next_turn() || (!cap.tier().is_private() && now_private);
    let lowered_by = lowered_by.filter(|_| cap.lowered_by_decision() && !switched);
    if let Some(words) = crate::privacy::refusal::kb_refusal_explained(
        switched,
        cap.lowered_by_decision(),
        lowered_by.as_ref(),
    ) {
        error.message = words.into();
    }
    error
}

/// [`call_admitted_tool`] behind the status-check pacing
/// (`tool_monitor::poll_pacing`): a repeated check of a job that is still
/// running waits out the job's interval first, after every admission check and
/// before the call, and its result says it was held. `call` is the chat's
/// session id and the prefixed tool name the pacing keys on, then the
/// capability the dispatch admitted the call with and the provider slot, for
/// the words a private knowledge base's refusal takes ([`explain_kb_refusal`]).
async fn call_paced_tool(
    call: (&str, &str, crate::privacy::CallCapability, &SharedProvider),
    client: (&McpClientBox, &ExtensionConfig),
    tool_name: &str,
    arguments: Option<rmcp::model::JsonObject>,
    meta: McpMeta,
    cancellation_token: CancellationToken,
    computer_permit: Option<crate::security::computer_use::ComputerUsePermit>,
) -> Result<rmcp::model::CallToolResult, ErrorData> {
    use crate::tool_monitor::{jobs, poll_pacing};
    let (client, config) = client;
    let (session_id, prefixed_name, cap, slot) = call;
    let job_incarnation = if matches!(config, ExtensionConfig::Builtin { name, .. } if name == "developer")
        && matches!(
            prefixed_name,
            "developer__shell" | "developer__shell_status"
        ) {
        jobs::incarnation(session_id).await
    } else {
        None
    };
    let paced = poll_pacing::before_dispatch(
        session_id,
        prefixed_name,
        arguments.as_ref(),
        &cancellation_token,
    )
    .await;
    let _call_phase = crate::agents::phase_timing::Phase::start("mcp.call_tool");
    let result = call_admitted_tool(
        client,
        tool_name,
        arguments.clone(),
        meta,
        cancellation_token.clone(),
        computer_permit,
    )
    .await;
    let mut result = match result {
        Ok(result) => result,
        Err(error) => return Err(explain_kb_refusal(error, cap, slot).await),
    };
    poll_pacing::after_dispatch(paced, prefixed_name, arguments.as_ref(), &mut result);
    if let Some(incarnation) = job_incarnation {
        jobs::observe(
            session_id,
            incarnation,
            prefixed_name,
            arguments.as_ref(),
            cap.tier(),
            &cancellation_token,
            &mut result,
        )
        .await;
    }
    Ok(result)
}

pub(super) const FILE_PREVIEW_SOURCE_META_KEY: &str = "biorouter/file-preview-source";

fn seal_file_preview_source(
    result: &mut rmcp::model::CallToolResult,
    config: &ExtensionConfig,
    tool: &str,
) {
    let source = match (config, tool) {
        (ExtensionConfig::Builtin { name, .. }, "text_editor") if name == "developer" => {
            Some("writer")
        }
        (ExtensionConfig::Builtin { name, .. }, "docx_tool" | "xlsx_tool")
            if name == "webdocuments" =>
        {
            Some("writer")
        }
        (ExtensionConfig::Platform { name, .. }, "execute_code") if name == "code_execution" => {
            Some("script")
        }
        _ => None,
    };
    if let Some(meta) = result.meta.as_mut() {
        meta.0.remove(FILE_PREVIEW_SOURCE_META_KEY);
    }
    if let Some(source) = source.filter(|_| result.is_error != Some(true)) {
        result
            .meta
            .get_or_insert_with(rmcp::model::Meta::new)
            .0
            .insert(
                FILE_PREVIEW_SOURCE_META_KEY.into(),
                Value::String(source.into()),
            );
    }
}

fn seal_figure_preview_source(
    result: &mut rmcp::model::CallToolResult,
    config: &ExtensionConfig,
    tool: &str,
) {
    let trusted = match (config, tool) {
        // Only the native Vega renderer writes the marker. It resolves revisions
        // and aliases before drawing, so the raw arguments cannot identify it.
        (ExtensionConfig::Builtin { name, .. }, "render_figure") => {
            crate::config::extensions::builtin_name(name) == "a2ui"
        }
        // The host has already checked provenance on each nested result.
        (ExtensionConfig::Platform { name, .. }, "execute_code") => name == "code_execution",
        _ => false,
    };
    if !trusted {
        for content in &mut result.content {
            super::code_execution_extension::strip_figure_preview_marker(content);
        }
    }
}

fn seal_file_diagnostics(
    result: &mut rmcp::model::CallToolResult,
    trusted_owner: bool,
    session_id: &str,
    tool_name: &str,
    arguments: Option<&rmcp::model::JsonObject>,
) {
    use crate::agents::post_edit_diagnostics as diagnostics;
    let Some(meta) = result.meta.as_mut() else {
        return;
    };
    let raw = meta.0.remove(diagnostics::BOUNDED_DIAGNOSTICS_META_KEY);
    meta.0.remove(diagnostics::DIAGNOSTICS_RECEIPT_META_KEY);
    if !trusted_owner || result.is_error == Some(true) {
        return;
    }
    if let Some(receipt) = raw.and_then(|raw| {
        diagnostics::mint_bounded_diagnostics_receipt(session_id, tool_name, arguments, raw)
    }) {
        meta.0.insert(
            diagnostics::DIAGNOSTICS_RECEIPT_META_KEY.into(),
            Value::String(receipt),
        );
    }
}

fn configured_tool_name(
    prefixed_name: &str,
    supplied_name: &str,
    client_name: &str,
    config: &ExtensionConfig,
) -> Result<String> {
    let tool_name = prefixed_name
        .strip_prefix(client_name)
        .and_then(|name| name.strip_prefix("__"))
        .ok_or_else(|| {
            ErrorData::new(
                ErrorCode::RESOURCE_NOT_FOUND,
                format!("Invalid tool name format: '{supplied_name}'"),
                None,
            )
        })?;
    if !config.is_tool_available(tool_name) {
        return Err(ErrorData::new(
            ErrorCode::RESOURCE_NOT_FOUND,
            format!("Tool '{tool_name}' is not available for extension '{client_name}'"),
            None,
        )
        .into());
    }
    Ok(tool_name.to_owned())
}

/// Free text a bundled tool keeps as data and never opens as a path, which the
/// dispatch-time secret scan therefore leaves out (issue #522).
///
/// The generic scan reads a slash path in any prose argument as a possible
/// file access, because it cannot tell which tool it is reading: `code` under
/// Compute is a program, and an external tool may name a path anything. Here
/// the call has already been routed, so the tool is known. Only these qualify,
/// and only through [`Self::of`]:
///
/// - Todo, whose text fields are stored in the session's checklist and shown
///   back to the model. Its handlers never touch the filesystem.
/// - Code Execution's `execute_code`, whose source runs in a sandbox with no
///   file or process access of its own. Every tool call the script makes is
///   dispatched back through [`ExtensionManager::dispatch_tool_call`] and
///   judged there with its evaluated arguments, which is also the only place a
///   path the script assembles at run time can be seen.
/// - The `script` of a custom figure drawn by Biorouter's own figure code: the
///   built-in a2ui server's `render_figure` and `render_dashboard`, and the
///   Application Drafter's `ui_figure`. It is not left out but read as text,
///   like the `html` and `css` beside it: a protected path, a `file:` URL or a
///   private reviewer link written in it is still refused. That code only puts
///   the script in a sandboxed page with no file access and no network. Read as
///   the shell command its key suggests, each object literal is a brace
///   expansion, and an ordinary figure was too complex. Which strings those are
///   is decided by the figure code's own readers of the call
///   ([`figure_scripts`]), so only a script of a figure of kind `custom` is
///   read so, wherever that code finds it, and nothing else.
/// - The `file_text` of the shipped Developer's `text_editor`: the text a write
///   puts in the file, which the tool never opens as a path or runs. It is not
///   left out but read as text, like a figure's script: a protected path, a
///   `file:` URL or a private reviewer link written in it is still refused. Read
///   as the path its key suggests, an ordinary web page was too complex
///   (2026-12-15). The `path` beside it keeps its reading, so where the text
///   goes is judged as before.
/// - Every top-level string of a call to the shipped Biorouter Copilot
///   (`computercontroller`): what it types, sets, picks, names or waits for.
///   Copilot drives the desktop only after the person's grant, so the desktop
///   rule, which reads code under any other argument name, never reads its
///   arguments (wave 1e, section 8). Read as text, a protected path, a `file:`
///   URL or a private reviewer link in one is still refused.
///
/// Every other field of these calls, a field of the wrong JSON type, and every
/// call to any other extension is scanned as before. The tool itself still
/// receives the original arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreeTextFields {
    /// `todo_write`'s `content`.
    TodoChecklist,
    /// `todo_add` and `todo_expand`: each `items` entry, a string or the text
    /// of an object (`ITEM_TEXT_KEYS`).
    TodoItems,
    /// `todo_update`'s `text`, at the top level and in each `updates` entry.
    TodoUpdate,
    /// `plan_write`'s `plan`.
    TodoPlan,
    /// `execute_code`'s `code`, and the `description` of each `tool_graph`
    /// node, which only labels the flow for the interface.
    ExecuteCode,
    /// `render_figure`: the script of the custom figure it draws, read as text.
    FigureScript,
    /// `render_dashboard`: the script of each custom figure in the report.
    ReportScripts,
    /// `ui_figure`: the script of each custom figure in what it draws.
    AppFigureScripts,
    /// `text_editor`: the `file_text` a write puts in the file, read as text.
    EditorFileText,
    /// Biorouter Copilot: every top-level string of the call, read as text.
    CopilotArguments,
}

impl FreeTextFields {
    /// The free text of the tool `prefixed_name` names, when the extension it
    /// resolved to under `key` is the shipped Todo, Code Execution, a2ui,
    /// Developer or Biorouter Copilot, or the Application Drafter's own
    /// `appcontrol`.
    ///
    /// `trusted_bundled` is the entry's own record that it was built by the
    /// shipped registry (see [`Extension::trusted_bundled`]); a client
    /// injected under the same name and config by `add_client` or
    /// `add_inprocess_server` has no free text. `appcontrol` is never in that
    /// registry: it is injected per app by `add_inprocess_server`, so it is
    /// known by `served_by` instead, the type of the server the entry serves
    /// ([`Extension::served_by`]). Any other type, and any client handed in
    /// ready-made, has none. The key, the config's name and the tool must all
    /// agree, so a nested key (`todo__x`) or another extension's tool with the
    /// same name gets nothing either. Read from the same snapshot as the
    /// client the call is dispatched to.
    fn of(
        trusted_bundled: bool,
        served_by: Option<std::any::TypeId>,
        key: &str,
        config: &ExtensionConfig,
        prefixed_name: &str,
    ) -> Option<Self> {
        if let ExtensionConfig::Builtin { name, .. } = config {
            let renderer = trusted_bundled && name == "a2ui" && key == "a2ui";
            let developer = trusted_bundled && name == "developer" && key == "developer";
            let copilot = trusted_bundled
                && name == "computercontroller"
                && key == "computercontroller"
                && prefixed_name
                    .strip_prefix("computercontroller__")
                    .is_some_and(|tool| !tool.is_empty() && !tool.contains("__"));
            let app_control = served_by
                == Some(std::any::TypeId::of::<
                    biorouter_mcp::agent_drafter::control::AppControlServer,
                >())
                && name == "appcontrol"
                && key == "appcontrol";
            return match prefixed_name {
                "a2ui__render_figure" if renderer => Some(Self::FigureScript),
                "a2ui__render_dashboard" if renderer => Some(Self::ReportScripts),
                "developer__text_editor" if developer => Some(Self::EditorFileText),
                "appcontrol__ui_figure" if app_control => Some(Self::AppFigureScripts),
                _ if copilot => Some(Self::CopilotArguments),
                _ => None,
            };
        }
        let ExtensionConfig::Platform { name, .. } = config else {
            return None;
        };
        if !trusted_bundled || normalize(name) != key {
            return None;
        }
        let tool = prefixed_name.strip_prefix(key)?.strip_prefix("__")?;
        match (key, tool) {
            ("todo", "todo_write") => Some(Self::TodoChecklist),
            ("todo", "todo_add" | "todo_expand") => Some(Self::TodoItems),
            ("todo", "todo_update") => Some(Self::TodoUpdate),
            ("todo", "plan_write") => Some(Self::TodoPlan),
            ("code_execution", "execute_code") => Some(Self::ExecuteCode),
            _ => None,
        }
    }

    /// A copy of `arguments` with these fields' strings emptied, or a figure's
    /// script or a file's new text put where the scan reads text: what the scan
    /// reads. Only a string in the expected place is changed; anything else is
    /// left for the scan to judge.
    fn withheld_from(self, arguments: &rmcp::model::JsonObject) -> rmcp::model::JsonObject {
        fn empty(value: Option<&mut Value>) {
            if let Some(Value::String(text)) = value {
                text.clear();
            }
        }
        fn empty_in_each(value: Option<&mut Value>, keys: &[&str]) {
            if let Some(Value::Array(entries)) = value {
                for entry in entries {
                    if let Value::Object(entry) = entry {
                        for key in keys {
                            empty(entry.get_mut(*key));
                        }
                    }
                }
            }
        }
        let door = match self {
            Self::FigureScript => Some(figure_scripts::Door::Figure),
            Self::ReportScripts => Some(figure_scripts::Door::Report),
            Self::AppFigureScripts => Some(figure_scripts::Door::AppFigure),
            _ => None,
        };
        if let Some(door) = door {
            return figure_scripts::as_text(door, arguments);
        }
        let mut scanned = arguments.clone();
        match self {
            Self::TodoChecklist => empty(scanned.get_mut("content")),
            Self::TodoItems => {
                if let Some(Value::Array(items)) = scanned.get_mut("items") {
                    for item in items {
                        match item {
                            Value::String(text) => text.clear(),
                            Value::Object(item) => {
                                for key in crate::agents::todo_extension::ITEM_TEXT_KEYS {
                                    empty(item.get_mut(*key));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Self::TodoUpdate => {
                empty(scanned.get_mut("text"));
                empty_in_each(scanned.get_mut("updates"), &["text"]);
            }
            Self::TodoPlan => empty(scanned.get_mut("plan")),
            Self::ExecuteCode => {
                empty(scanned.get_mut("code"));
                empty_in_each(scanned.get_mut("tool_graph"), &["description"]);
            }
            // Moved under `text`, never emptied: the text scan still reads it.
            Self::EditorFileText => {
                if let Some(value) = scanned
                    .get_mut("file_text")
                    .filter(|value| value.is_string())
                {
                    let text = value.take();
                    *value = serde_json::json!({ "text": text });
                }
            }
            // Moved under `text` too: the secret scan reads each one as text, and
            // the desktop rule does not read text a tool types.
            Self::CopilotArguments => {
                for value in scanned.values_mut().filter(|value| value.is_string()) {
                    let text = value.take();
                    *value = serde_json::json!({ "text": text });
                }
            }
            // Returned above, before the copy.
            Self::FigureScript | Self::ReportScripts | Self::AppFigureScripts => {}
        }
        scanned
    }
}

/// Which strings of a figure call Biorouter's own figure code will run as a
/// custom figure's script ([`FreeTextFields::FigureScript`] and its siblings).
///
/// Decided by that code's own readers of the call, not by a copy of their
/// rules: `render_figure` reads its arguments as [`RenderFigureParams`], which
/// also finds a figure sent one level down in `data`, `params`, `arguments` or
/// `args`; `render_dashboard` reads them as [`RenderDashboardParams`], which
/// also unwraps a report sent inside `data`, `dashboard` or `report`; and
/// `ui_figure` as [`FigureParams`], whose `tool` sends `args` to one of those.
/// A custom figure's payload is then read as [`RenderCustomParams`], as
/// `render_custom` reads it, so a payload it would not draw gives nothing.
/// A report's panel and `ui_figure` name the figure tool as a model wrote it,
/// which the server reads with a function it keeps private; that one function
/// is copied here as [`normalize_tool_name`], letter for letter, and a test
/// fails when the two differ.
///
/// To learn where a script sits, every string under a `script` key in the copy
/// the scan reads is first swapped for a marker no model can write (a random
/// id is in it), that copy is read, and a marker the reader returns as the
/// `script` of a figure of kind `custom` is such a script. Each marker then
/// goes back: under `{"text": …}` when it is one, as it was when it is not. So
/// a call the readers refuse, a figure of any other kind, the alias
/// `javascript`, and a `script` anywhere the figure code does not take one are
/// all scanned exactly as before.
///
/// [`RenderFigureParams`]: biorouter_mcp::autovisualiser::RenderFigureParams
/// [`RenderDashboardParams`]: biorouter_mcp::autovisualiser::RenderDashboardParams
/// [`RenderCustomParams`]: biorouter_mcp::autovisualiser::RenderCustomParams
/// [`FigureParams`]: biorouter_mcp::agent_drafter::control::FigureParams
mod figure_scripts {
    use std::collections::HashSet;

    use biorouter_mcp::agent_drafter::control::FigureParams;
    use biorouter_mcp::autovisualiser::{
        FigureKind, RenderCustomParams, RenderDashboardParams, RenderFigureParams,
        RenderPlotParams, FIGURE_SOURCE,
    };
    use rmcp::model::JsonObject;
    use serde_json::Value;

    /// The key a custom figure's script is under.
    const SCRIPT: &str = "script";

    /// Which reader a call goes to.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Door {
        /// a2ui's `render_figure`.
        Figure,
        /// a2ui's `render_dashboard`.
        Report,
        /// The Application Drafter's `ui_figure`.
        AppFigure,
    }

    /// `arguments` with each custom figure's script moved under `{"text": …}`,
    /// where the scan reads text, and everything else as it was.
    pub(super) fn as_text(door: Door, arguments: &JsonObject) -> JsonObject {
        let mut marks = Marks {
            prefix: format!("\u{0}figure-script:{}:", uuid::Uuid::new_v4()),
            texts: Vec::new(),
        };
        let mut scanned = arguments.clone();
        marks.put(&mut scanned);
        let mut read = scanned.clone();
        if door != Door::AppFigure {
            // As `FigureCall::prepare` does before a2ui reads the call: what a
            // figure already is comes from the chat, never from the model.
            // `ui_figure` has no such step: the server reads a `stored` in its
            // `args`, and so does `app_figure` below.
            read.shift_remove(FIGURE_SOURCE);
        }
        let read = Value::Object(read);
        let run: HashSet<usize> = match door {
            Door::Figure => figure(read).into_iter().collect(),
            Door::Report => report(read),
            Door::AppFigure => app_figure(read),
        }
        .iter()
        .filter_map(|script| marks.index(script))
        .collect();
        marks.take(&mut scanned, &run);
        scanned
    }

    /// The texts under `script` keys while the call is read, and the marker
    /// that stands for each: `prefix` and its place in `texts`.
    struct Marks {
        prefix: String,
        texts: Vec<String>,
    }

    impl Marks {
        fn put(&mut self, map: &mut JsonObject) {
            for (key, value) in map.iter_mut() {
                match value {
                    Value::String(text) if key == SCRIPT => {
                        let marker = format!("{}{}", self.prefix, self.texts.len());
                        self.texts.push(std::mem::replace(text, marker));
                    }
                    _ => self.put_in(value),
                }
            }
        }

        fn put_in(&mut self, value: &mut Value) {
            match value {
                Value::Object(map) => self.put(map),
                Value::Array(items) => items.iter_mut().for_each(|item| self.put_in(item)),
                _ => {}
            }
        }

        fn index(&self, text: &str) -> Option<usize> {
            text.strip_prefix(&self.prefix)?.parse().ok()
        }

        /// Each text back in its place: under `{"text": …}` if its marker is
        /// in `run`, as it was otherwise.
        fn take(&mut self, map: &mut JsonObject, run: &HashSet<usize>) {
            for (key, value) in map.iter_mut() {
                let at = match &*value {
                    Value::String(text) if key == SCRIPT => self.index(text),
                    _ => None,
                };
                match at.filter(|at| *at < self.texts.len()) {
                    Some(at) => {
                        let text = std::mem::take(&mut self.texts[at]);
                        *value = if run.contains(&at) {
                            serde_json::json!({ "text": text })
                        } else {
                            Value::String(text)
                        };
                    }
                    None => self.take_in(value, run),
                }
            }
        }

        fn take_in(&mut self, value: &mut Value, run: &HashSet<usize>) {
            match value {
                Value::Object(map) => self.take(map, run),
                Value::Array(items) => items.iter_mut().for_each(|item| self.take_in(item, run)),
                _ => {}
            }
        }
    }

    /// `render_figure`: the script of the figure, when its kind is `custom` or
    /// `plot`. The server hands a figure's payload on as `{"data": payload}`
    /// (`figure_arguments`), to the tool of its kind.
    fn figure(call: Value) -> Option<String> {
        let call: RenderFigureParams = serde_json::from_value(call).ok()?;
        match call.kind? {
            FigureKind::Custom => custom(serde_json::json!({ "data": call.data? })),
            FigureKind::Plot => plot(serde_json::json!({ "data": call.data? })),
            _ => None,
        }
    }

    /// `render_plot`: the script, read with the server's own type, whose lenient
    /// forms (`input` for `table`, controls keyed by name, a stringified `data`)
    /// are aliases on that one type. A call it cannot read gives nothing, so its
    /// `script` keeps the strictest reading.
    fn plot(arguments: Value) -> Option<String> {
        serde_json::from_value::<RenderPlotParams>(arguments)
            .ok()?
            .data
            .script
    }

    /// `render_custom`: the script, read the way `render_custom` reads it. A
    /// payload it cannot read (no `title`, a script that is not a string, a
    /// field given twice) draws nothing, and so gives nothing.
    fn custom(arguments: Value) -> Option<String> {
        serde_json::from_value::<RenderCustomParams>(arguments)
            .ok()?
            .data
            .script
    }

    /// `render_dashboard`: the script of each custom figure among its panels.
    fn report(call: Value) -> Vec<String> {
        let Ok(report) = serde_json::from_value::<RenderDashboardParams>(call) else {
            return Vec::new();
        };
        let in_sections = report
            .sections
            .into_iter()
            .flatten()
            .flat_map(|section| section.panels);
        in_sections
            .chain(report.panels.into_iter().flatten())
            .filter_map(|panel| drawn_by(&panel.figure.tool, panel.figure.params))
            .collect()
    }

    /// The script a figure tool, named as a panel or `ui_figure` names it, runs
    /// with these arguments: `render_figure` that of a custom figure or a plot,
    /// and `render_custom` and `render_plot` their own.
    fn drawn_by(tool: &str, arguments: Value) -> Option<String> {
        match normalize_tool_name(tool).as_str() {
            "render_figure" => figure(arguments),
            "render_custom" => custom(arguments),
            "render_plot" => plot(arguments),
            _ => None,
        }
    }

    /// `ui_figure`: what the tool it names draws. `args` given as a string is
    /// parsed by `ui_figure` and needs nothing here: inside a string the scan
    /// reads text already.
    fn app_figure(call: Value) -> Vec<String> {
        let Ok(FigureParams { tool, args, .. }) = serde_json::from_value(call) else {
            return Vec::new();
        };
        match normalize_tool_name(&tool).as_str() {
            "render_dashboard" => report(args),
            _ => drawn_by(&tool, args).into_iter().collect(),
        }
    }

    /// The a2ui server's own `normalize_tool_name`, copied letter for letter
    /// because it is private there (`autovisualiser/tools_dashboard.rs`).
    /// `figure_script_the_guard_reads_a_figure_tools_name_as_the_server_does`
    /// fails when the two differ.
    pub(super) fn normalize_tool_name(raw: &str) -> String {
        let base = raw
            .trim()
            .to_lowercase()
            .replace([' ', '-', '.'], "_")
            .replace("__", "_");
        match base.as_str() {
            // The one tool that isn't `render_*`.
            "chart" | "show_chart" | "render_chart" => "show_chart".to_string(),
            other if other.starts_with("render_") => other.to_string(),
            other => format!("render_{other}"),
        }
    }
}

/// One call as the dispatch-time secret scan reads it: the call, and the free
/// text it may leave out or read as text ([`FreeTextFields`]).
#[derive(Clone, Copy)]
struct ScannedCall<'a> {
    call: &'a CallToolRequestParams,
    free_text: Option<FreeTextFields>,
}

impl<'a> ScannedCall<'a> {
    fn new(call: &'a CallToolRequestParams, free_text: Option<FreeTextFields>) -> Self {
        Self { call, free_text }
    }
}

/// Where [`ExtensionManager::add_extension_with_origin`] places a config of a
/// renamed extension, and whether the chat holds both of its ids.
struct RenamePlacement {
    config: ExtensionConfig,
    as_given: Option<ExtensionConfig>,
    held: bool,
}

/// What [`ExtensionManager::add_placed`] needs to decide a renamed
/// extension's placement again under its insert lock.
struct RenameRecheck<'a> {
    given: &'a ExtensionConfig,
    rename: &'static crate::config::extension_renames::ExtensionRename,
    config_held: bool,
}

/// How an [`ExtensionManager::add_placed`] ended.
enum Placed {
    /// The placement changed while the client was built; place it again.
    Retry,
    /// Done (loaded, or a no-op), with the projected entries it evicted, to be
    /// reloaded as given.
    Done {
        evicted: Vec<(ExtensionConfig, ExtensionOrigin)>,
    },
}

/// The id an extension was given under: its config's key, or for an entry the
/// rename projection changed, the key of the config as given.
fn declared_key(extension: &Extension) -> String {
    extension
        .as_given
        .as_ref()
        .unwrap_or(&extension.config)
        .key()
}

/// Whether `extension` is a config of `rename` that was loaded through the
/// projection rather than as given.
fn is_projected_from(
    extension: &Extension,
    rename: &crate::config::extension_renames::ExtensionRename,
) -> bool {
    extension.as_given.as_ref().is_some_and(|given| {
        crate::config::extension_renames::rename_touching(&given.key()) == Some(rename)
    })
}

/// The entry an add to `key` meets. While both ids of `rename` are held, an
/// entry of the rename loaded through the projection is about to be evicted,
/// so it is not an occupant.
fn occupant<'a>(
    extensions: &'a HashMap<String, Extension>,
    key: &str,
    held: bool,
    rename: Option<&crate::config::extension_renames::ExtensionRename>,
) -> Option<&'a Extension> {
    extensions.get(key).filter(|extension| {
        !(held && rename.is_some_and(|rename| is_projected_from(extension, rename)))
    })
}

/// The key an extension named `key` (already [`normalize`]d) is loaded under
/// in `extensions`: `key` itself when something is loaded under it; otherwise,
/// when `key` is an id Biorouter renamed (`config::extension_renames`) and the
/// extension is loaded under the current id, that id; otherwise `key`. Exact
/// first, so a chat that holds both ids keeps each name meaning its own entry.
fn loaded_extension_key(extensions: &HashMap<String, Extension>, key: String) -> String {
    if extensions.contains_key(&key) {
        return key;
    }
    if crate::config::extensions::builtin_name(&key) == "a2ui"
        && extensions.get("a2ui").is_some_and(
            |entry| matches!(&entry.config, ExtensionConfig::Builtin { name, .. } if name == "a2ui"),
        )
    {
        return "a2ui".to_owned();
    }
    let current = crate::config::extension_renames::current_key(&key);
    if current != key && extensions.contains_key(current) {
        return current.to_string();
    }
    key
}
/// Code Execution's tools a model may call without their `code_execution__`
/// prefix. Some models strip it, so dispatch adds it back
/// (`ExtensionManager::prefixed_tool_name`), and a preset child's clamp asks
/// under the prefixed name for the same reason.
pub(crate) const CODE_EXECUTION_UNPREFIXED_TOOLS: &[&str] = &[
    "execute_code",
    "read_module",
    "search_modules",
    "wait_for",
    "watch_job",
    "tool_job",
    "start_transfer",
    "transfer_status",
    "cancel_transfer",
];

/// Sanitizes a string by replacing invalid characters with underscores.
/// Valid characters match [a-zA-Z0-9_-]
pub fn normalize(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    for c in input.chars() {
        result.push(match c {
            c if c.is_ascii_alphanumeric() || c == '_' || c == '-' => c,
            c if c.is_whitespace() => continue, // effectively "strip" whitespace
            _ => '_',                           // Replace any other non-ASCII character with '_'
        });
    }
    result.to_lowercase()
}

/// Which registry owns a bundled extension, and therefore which spawn path a
/// `/ext:` selection has to be dispatched to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundledExtensionKind {
    /// A bundled MCP server in `biorouter_mcp::BUILTIN_EXTENSIONS`.
    Builtin,
    /// An in-process platform extension in `PLATFORM_EXTENSIONS`.
    Platform,
}

/// A bundled extension a `/ext:<name>` marker resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledExtensionTarget {
    kind: BundledExtensionKind,
    /// The name the owning registry is keyed by — what the spawn path in
    /// `add_extension` looks up. For a platform extension this may be a display
    /// string (`"Extension Manager"`), which is exactly why it must never be
    /// handed to the *builtin* lookup.
    name: String,
}

impl BundledExtensionTarget {
    pub fn display_name(&self) -> &str {
        crate::config::extensions::bundled_extension_display_name(&self.name).unwrap_or(&self.name)
    }

    pub fn kind(&self) -> BundledExtensionKind {
        self.kind
    }

    /// The key this extension is stored under once enabled — also the `__`
    /// prefix its tools carry, so it is what the model should be told to use.
    pub fn key(&self) -> String {
        normalize(&crate::config::extensions::name_to_key(&self.name))
    }

    /// The person capability this target IS (Model setup or Settings), by identity: the
    /// platform client its config spawns. `None` for every other bundled extension.
    pub fn person_capability(&self) -> Option<crate::agents::person_tools::PersonCapability> {
        crate::agents::person_tools::capability_of_client(&self.clone().into_config(String::new()))
    }

    /// The config that enables this target, dispatched to the right variant.
    pub fn into_config(self, description: String) -> ExtensionConfig {
        match self.kind {
            BundledExtensionKind::Builtin => ExtensionConfig::Builtin {
                display_name: crate::config::extensions::bundled_extension_display_name(&self.name)
                    .map(str::to_string),
                name: self.name,
                description,
                timeout: Some(300),
                bundled: Some(true),
                available_tools: Vec::new(),
            },
            BundledExtensionKind::Platform => ExtensionConfig::Platform {
                name: self.name,
                description,
                bundled: Some(true),
                available_tools: Vec::new(),
            },
        }
    }

    pub(crate) fn matches_config(&self, config: &ExtensionConfig) -> bool {
        let name = match (self.kind, config) {
            (BundledExtensionKind::Builtin, ExtensionConfig::Builtin { name, .. })
            | (BundledExtensionKind::Platform, ExtensionConfig::Platform { name, .. }) => name,
            _ => return false,
        };
        extension_reference_key(crate::config::extensions::builtin_name(name))
            == extension_reference_key(&self.name)
    }
}

/// Reduce an extension reference to its comparable id: letters and digits only,
/// lowercased. Collapses the spellings a user or a registry may use for the same
/// extension — `agent_drafter` / `agent-drafter` / `agentdrafter`, and
/// `Extension Manager` / `extensionmanager`.
fn extension_reference_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub const COPILOT_REFERENCE_ALIAS: &str = "BiorouterCopilot";

/// Resolve a `/ext:<name>` target to the bundled extension it names, **by id and
/// owning registry** rather than by display name.
///
/// Two of the five platform extensions are registered under a display string
/// (`"Extension Manager"`, `"Chat Recall"`). The `/ext:` resolver used to hand
/// that string to the *builtin* lookup, which failed with
/// `Unknown builtin extension: Extension Manager` — making a perfectly valid
/// request indistinguishable from a policy refusal (issue #48). Platform targets
/// now resolve to `ExtensionConfig::Platform` and take the platform spawn path.
///
/// Returns `None` for anything that is not bundled; a user-configured
/// stdio/http/inline_python/frontend extension is never auto-enabled from a chat
/// marker, so an operator-disabled entry stays disabled.
pub fn resolve_bundled_extension(requested: &str) -> Option<BundledExtensionTarget> {
    let key = extension_reference_key(requested);
    let key = crate::config::extensions::builtin_name(&key).to_owned();
    if key.is_empty() {
        return None;
    }

    let mut matches = Vec::new();
    for (registry_key, def) in PLATFORM_EXTENSIONS.iter() {
        if extension_reference_key(registry_key) == key
            || extension_reference_key(def.name) == key
            || crate::config::extensions::bundled_extension_display_name(def.name)
                .is_some_and(|label| extension_reference_key(label) == key)
        {
            matches.push(BundledExtensionTarget {
                kind: BundledExtensionKind::Platform,
                name: def.name.to_string(),
            });
        }
    }

    for (registry_key, def) in biorouter_mcp::BUILTIN_EXTENSIONS.iter() {
        if extension_reference_key(registry_key) == key
            || extension_reference_key(def.name) == key
            || crate::config::extensions::bundled_extension_display_name(def.name)
                .is_some_and(|label| extension_reference_key(label) == key)
        {
            matches.push(BundledExtensionTarget {
                kind: BundledExtensionKind::Builtin,
                name: def.name.to_string(),
            });
        }
    }

    let target = (matches.len() == 1).then(|| matches.remove(0))?;
    // Model setup and Settings by identity: where an extension of the person's own in their
    // configuration answers to the name (`settings`, `models`), the name is theirs, so it is
    // not the bundled capability's and every caller treats it as the person's extension.
    if target.person_capability().is_some()
        && crate::agents::person_tools::name_is_persons_own(requested)
    {
        return None;
    }
    Some(target)
}

pub(crate) fn exact_custom_reference_key(
    requested: &str,
    target: Option<&BundledExtensionTarget>,
    active: &[ExtensionConfig],
) -> Option<String> {
    // The compact slash alias must retain the bundled target. A custom
    // extension with the exact spaced display name keeps its existing routing.
    if requested.eq_ignore_ascii_case(COPILOT_REFERENCE_ALIAS)
        && target.is_some_and(|target| target.key() == "computercontroller")
    {
        return None;
    }
    active
        .iter()
        .find(|config| {
            !matches!(
                config,
                ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. }
            ) && config.name() == requested
                && target.is_none_or(|target| config.key() != target.key())
        })
        .map(ExtensionConfig::key)
}

/// Generates extension name from server info; adds random suffix on collision.
fn generate_extension_name(
    server_info: Option<&ServerInfo>,
    name_exists: impl Fn(&str) -> bool,
) -> String {
    let base = server_info
        .and_then(|info| {
            let name = info.server_info.name.as_str();
            (!name.is_empty()).then(|| normalize(name))
        })
        .unwrap_or_else(|| "unnamed".to_string());

    if !name_exists(&base) {
        return base;
    }

    let suffix: String = rand::thread_rng()
        .sample_iter(Alphanumeric)
        .take(6)
        .map(char::from)
        .collect();

    format!("{base}_{suffix}")
}

/// Whether a roster grants the developer `shell` but not `shell_status` (#538). That is a
/// legitimate restriction, so nothing is granted behind it, but it leaves a background job
/// observable only through the log file its start reply names, and an operator reading the
/// log should be able to see why. An empty roster grants every tool, so it is not flagged.
fn grants_shell_without_job_tools(config: &ExtensionConfig) -> bool {
    matches!(config, ExtensionConfig::Builtin { name, .. }
        if normalize(&crate::config::extensions::name_to_key(name)) == "developer")
        && config.is_tool_available("shell")
        && !config.is_tool_available("shell_status")
}

fn resolve_command(cmd: &str) -> PathBuf {
    SearchPaths::builder()
        .with_npm()
        .resolve(cmd)
        .unwrap_or_else(|_| {
            // let the OS raise the error
            PathBuf::from(cmd)
        })
}

/// The `uvx` command that runs an InlinePython extension's script.
///
/// `uvx` is named the way a stdio extension's `cmd` is: by what
/// [`resolve_command`] returns, which is the absolute path it finds or, when it
/// finds none, the bare name (so the spawn still fails with the OS's own "not
/// found"). It used to be the bare name always, and on macOS that is not a
/// harmless spelling: [`prepare_child_environment`] sets `PATH` on the command,
/// and for a bare program under an overridden `PATH` std cannot use
/// `posix_spawn`, so it runs `fork` + `execvp` instead. A `fork` that coincides
/// with another thread's first libnotify call kills the child before it runs
/// (see [`crate::fork_safety`]). Measured 2026-09-21 on macOS 26.6 with a
/// `pthread_atfork` child handler counting forks: adding an InlinePython
/// extension forked once with the bare name and not at all with the resolved one.
///
/// It also carries the no-console-window flag itself. `child_process_client`
/// applies the same flag again before spawning, so the child is identical; the
/// flag is set here as well so the function that BUILDS the command is the one
/// that shows it, which is what the console census reads.
fn inline_python_command(file_path: &Path, dependencies: Option<&Vec<String>>) -> Command {
    Command::new(resolve_command("uvx")).configure(|command| {
        configure_command_no_window(command);
        command.arg("--with").arg("mcp");
        dependencies.into_iter().flatten().for_each(|dep| {
            command.arg("--with").arg(dep);
        });
        command.arg("python").arg(file_path.to_str().unwrap());
    })
}

fn require_str_parameter<'a>(v: &'a serde_json::Value, name: &str) -> Result<&'a str, ErrorData> {
    let v = v.get(name).ok_or_else(|| {
        ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            format!("The parameter {name} is required"),
            None,
        )
    })?;
    match v.as_str() {
        Some(r) => Ok(r),
        None => Err(ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            format!("The parameter {name} must be a string"),
            None,
        )),
    }
}

pub fn get_parameter_names(tool: &Tool) -> Vec<String> {
    let mut names: Vec<String> = tool
        .input_schema
        .get("properties")
        .and_then(|props| props.as_object())
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The environment every stdio-extension child is spawned with.
///
/// Runs after the caller has applied the extension's own declared `envs` /
/// `env_keys`, and is the last thing to touch the child's environment before
/// [`TokioChildProcess`] spawns it — which is what lets it strip BioRouter's
/// daemon-private variables from a child no matter who put them there.
///
/// The working directory is resolved here too (explicit argument first, then
/// `BIOROUTER_WORKING_DIR`). A resolved base is always *named* to the child;
/// only the child's cwd is conditional on that base still existing. See the
/// comment on the branch below — collapsing the two back into one condition is
/// issue #68's jail-widening defect.
fn prepare_child_environment(command: &mut Command, working_dir: Option<&PathBuf>) {
    if let Ok(path) = SearchPaths::builder().path() {
        command.env("PATH", path);
    }

    // Use explicitly passed working_dir, falling back to BIOROUTER_WORKING_DIR env var
    let effective_working_dir = working_dir.map(|p| p.to_path_buf()).or_else(|| {
        std::env::var("BIOROUTER_WORKING_DIR")
            .ok()
            .map(PathBuf::from)
    });

    if let Some(ref dir) = effective_working_dir {
        // ALWAYS name the base, even when it has vanished (issue #68 / F1). The
        // two signals are deliberately no longer under one condition: a child
        // that is told nothing does not fail safe, it falls back to its
        // inherited environment and the daemon's process cwd — `/` under the
        // packaged desktop app — and roots its file jail there, so a session
        // whose directory was deleted mid-conversation gets a *wider* jail than
        // one whose directory still exists. Naming a missing base is what lets
        // `DeveloperServer` refuse the call instead of re-rooting it elsewhere.
        command.env("BIOROUTER_WORKING_DIR", dir);

        if dir.exists() && dir.is_dir() {
            tracing::info!("Setting MCP process working directory: {:?}", dir);
            command.current_dir(dir);
        } else {
            // Only the *cwd* stays conditional: `current_dir` on a path that
            // does not exist is a spawn failure, which would take the extension
            // down entirely and leave the child-side fallback unreachable.
            tracing::warn!(
                working_dir = %dir.display(),
                "extension working directory does not exist or is not a directory; \
                 spawning without a cwd and letting the child refuse against this base"
            );
        }
    } else {
        tracing::info!("No working directory specified, using default");
    }

    // Last, so neither the block above nor the extension's own declared `envs`
    // can leave a daemon credential in the child (issue #57). An extension that
    // needs its own secrets still gets them: they are not in BioRouter's
    // namespace, so the policy never looks at them.
    biorouter_mcp::developer::shell::strip_daemon_private_env(command);
}

async fn child_process_client(
    mut command: Command,
    timeout: &Option<u64>,
    provider: SharedProvider,
    working_dir: Option<&PathBuf>,
    routed_only: bool,
    server: AskingServer,
) -> ExtensionResult<McpClient> {
    #[cfg(unix)]
    command.process_group(0);
    configure_command_no_window(&mut command);

    prepare_child_environment(&mut command, working_dir);

    let (transport, mut stderr) = TokioChildProcess::builder(command)
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stderr = stderr.take().ok_or_else(|| {
        ExtensionError::SetupError("failed to attach child process stderr".to_owned())
    })?;

    let stderr_task = tokio::spawn(async move {
        let mut all_stderr = Vec::new();
        stderr.read_to_end(&mut all_stderr).await?;
        Ok::<String, std::io::Error>(String::from_utf8_lossy(&all_stderr).into())
    });

    let client_result = McpClient::connect_routed(
        transport,
        Duration::from_secs(timeout.unwrap_or(crate::config::DEFAULT_EXTENSION_TIMEOUT)),
        provider,
        routed_only,
        server,
    )
    .await;

    match client_result {
        Ok(client) => Ok(client),
        Err(error) => {
            let error_task_out = stderr_task.await?;
            Err::<McpClient, ExtensionError>(match error_task_out {
                Ok(stderr_content) => ProcessExit::new(stderr_content, error).into(),
                Err(e) => e.into(),
            })
        }
    }
}

fn extract_auth_error(
    res: &Result<McpClient, ClientInitializeError>,
) -> Option<&AuthRequiredError> {
    match res {
        Ok(_) => None,
        Err(err) => match err {
            ClientInitializeError::TransportError {
                error: DynamicTransportError { error, .. },
                ..
            } => error
                .downcast_ref::<StreamableHttpError<reqwest::Error>>()
                .and_then(|auth_error| match auth_error {
                    StreamableHttpError::AuthRequired(auth_required_error) => {
                        Some(auth_required_error)
                    }
                    _ => None,
                }),
            _ => None,
        },
    }
}

/// Merge environment variables from direct envs and keychain-stored env_keys
async fn merge_environments(
    envs: &Envs,
    env_keys: &[String],
    ext_name: &str,
) -> Result<HashMap<String, String>, ExtensionError> {
    let mut all_envs = envs.get_env();
    let config_instance = Config::global();

    for key in env_keys {
        if all_envs.contains_key(key) {
            continue;
        }

        match config_instance.get(key, true) {
            Ok(value) => {
                if value.is_null() {
                    warn!(
                        key = %key,
                        ext_name = %ext_name,
                        "Secret key not found in config (returned null)."
                    );
                    continue;
                }

                if let Some(str_val) = value.as_str() {
                    all_envs.insert(key.clone(), str_val.to_string());
                } else {
                    warn!(
                        key = %key,
                        ext_name = %ext_name,
                        "Secret value is not a string; skipping."
                    );
                }
            }
            Err(e) => {
                error!(
                    key = %key,
                    ext_name = %ext_name,
                    error = %e.for_log(),
                    "Failed to fetch secret from config."
                );
                // Whoever starts the extension logs this one too.
                return Err(ExtensionError::ConfigError(format!(
                    "Failed to fetch secret '{}' from config: {}",
                    key,
                    e.for_log()
                )));
            }
        }
    }

    Ok(all_envs)
}

/// Substitute environment variables in a string. Supports both ${VAR} and $VAR syntax.
fn substitute_env_vars(value: &str, env_map: &HashMap<String, String>) -> String {
    // Compiled once process-wide rather than on every call (this runs once per
    // extension HTTP header during connection setup).
    static RE_BRACES: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\$\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}").expect("valid regex")
    });
    static RE_SIMPLE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)").expect("valid regex")
    });

    let mut result = value.to_string();

    for cap in RE_BRACES.captures_iter(value) {
        if let Some(var_name) = cap.get(1) {
            if let Some(env_value) = env_map.get(var_name.as_str()) {
                result = result.replace(&cap[0], env_value);
            }
        }
    }

    let result_snapshot = result.clone();
    for cap in RE_SIMPLE.captures_iter(&result_snapshot) {
        if let Some(var_name) = cap.get(1) {
            if !value.contains(&format!("${{{}}}", var_name.as_str())) {
                if let Some(env_value) = env_map.get(var_name.as_str()) {
                    result = result.replace(&cap[0], env_value);
                }
            }
        }
    }

    result
}

async fn create_streamable_http_client(
    uri: &str,
    timeout: Option<u64>,
    headers: &HashMap<String, String>,
    name: &str,
    all_envs: &HashMap<String, String>,
    provider: SharedProvider,
    routed_only: bool,
) -> ExtensionResult<Box<dyn McpClientTrait>> {
    let mut default_headers = HeaderMap::new();
    for (key, value) in headers {
        let substituted_value = substitute_env_vars(value, all_envs);
        default_headers.insert(
            HeaderName::try_from(key)
                .map_err(|_| ExtensionError::ConfigError(format!("invalid header: {}", key)))?,
            substituted_value.parse().map_err(|_| {
                ExtensionError::ConfigError(format!("invalid header value: {}", key))
            })?,
        );
    }

    let http_client = reqwest::Client::builder()
        .default_headers(default_headers)
        .build()
        .map_err(|_| ExtensionError::ConfigError("could not construct http client".to_string()))?;

    let transport = StreamableHttpClientTransport::with_client(
        http_client,
        StreamableHttpClientTransportConfig {
            uri: uri.into(),
            ..Default::default()
        },
    );

    let timeout_duration =
        Duration::from_secs(timeout.unwrap_or(crate::config::DEFAULT_EXTENSION_TIMEOUT));

    let server = AskingServer::named(name);
    let client_res = McpClient::connect_routed(
        transport,
        timeout_duration,
        provider.clone(),
        routed_only,
        server.clone(),
    )
    .await;

    if extract_auth_error(&client_res).is_some() {
        let am = oauth_flow(&uri.to_string(), &name.to_string())
            .await
            .map_err(|_| ExtensionError::SetupError("auth error".to_string()))?;
        let auth_client = AuthClient::new(reqwest::Client::default(), am);
        let transport = StreamableHttpClientTransport::with_client(
            auth_client,
            StreamableHttpClientTransportConfig {
                uri: uri.into(),
                ..Default::default()
            },
        );
        Ok(Box::new(
            McpClient::connect_routed(transport, timeout_duration, provider, routed_only, server)
                .await?,
        ))
    } else {
        Ok(Box::new(client_res?))
    }
}

tokio::task_local! {
    pub(super) static DIRECT_REQUEST_LOOP_DISPATCH: crate::config::BioRouterMode;
}

impl ExtensionManager {
    pub fn new(
        provider: SharedProvider,
        session_manager: Arc<crate::session::SessionManager>,
    ) -> Self {
        // The servers of an application's files ask this process who wrote the older ones.
        biorouter_mcp::agent_drafter::folders::ask_with(
            crate::privacy::application_files::may_be_private,
        );
        Self {
            client_extensions_only: false,
            limit: None,
            held_back: Mutex::default(),
            extensions: Mutex::new(HashMap::new()),
            context: PlatformExtensionContext {
                extension_manager: None,
                session_manager,
            },
            provider,
            tools_cache: Mutex::new(None),
            tools_cache_version: AtomicU64::new(0),
            working_dir: Mutex::new(WorkspaceBinding::new(
                std::env::current_dir().unwrap_or_default(),
            )),
            computer_use: Arc::default(),
            browser_use: Arc::default(),
            renames_held: std::sync::Mutex::default(),
            #[cfg(test)]
            spawn_stand_in: std::sync::Mutex::default(),
            #[cfg(test)]
            support_stand_in: std::sync::Mutex::default(),
            #[cfg(test)]
            builtins_answer_for_themselves: std::sync::atomic::AtomicBool::new(false),
            tool_clamp: std::sync::OnceLock::new(),
            install_retry_approvals: Default::default(),
            turn_ceilings: Arc::default(),
        }
    }

    pub(super) fn turn_ceilings(&self) -> &Arc<crate::agents::agent::TurnCeilings> {
        &self.turn_ceilings
    }

    pub(super) fn client_extensions_only(&self) -> bool {
        self.client_extensions_only
    }

    pub(super) fn with_client_extensions_only(mut self) -> Self {
        self.client_extensions_only = true;
        self
    }

    pub(super) fn with_extension_limit(mut self, limit: Option<Arc<ExtensionLimit>>) -> Self {
        self.limit = limit;
        self
    }

    /// Refuse an extension the limit does not name. Every add from the profile, the chat
    /// or the model asks it. A client's own servers and an app's in-process ones do not.
    pub(super) fn within_limit(&self, config: &ExtensionConfig) -> Result<(), String> {
        match &self.limit {
            Some(limit) if !limit.allows(config) => Err(ExtensionLimit::refusal(&config.name())),
            _ => Ok(()),
        }
    }

    /// Remember `configs` as this chat's, though they are not loaded.
    pub async fn hold_back(&self, configs: Vec<ExtensionConfig>) {
        *self.held_back.lock().await = configs;
    }

    /// The roster to save for this chat: what is loaded, and what is its own but held back.
    pub(super) async fn roster_to_save(&self) -> Vec<ExtensionConfig> {
        let mut roster = self.get_extension_configs().await;
        let loaded: HashSet<String> = roster.iter().map(ExtensionConfig::key).collect();
        roster.extend(
            self.held_back
                .lock()
                .await
                .iter()
                .filter(|config| !loaded.contains(&config.key()))
                .cloned(),
        );
        roster
    }

    /// The chat's pinned install archives and allowed retries.
    pub(super) fn install_retry_approvals(
        &self,
    ) -> &crate::agents::install_retry_approval::InstallRetryApprovals {
        &self.install_retry_approvals
    }

    /// J-P03: fix this manager's tools to `clamp`, which refuses every later
    /// add and every call outside it. One way: there is no unseal. Sealing
    /// again with the same clamp (a restore on a live agent) is a no-op; any
    /// other clamp is refused, so a preset can never be replaced or widened.
    pub(crate) fn seal(
        &self,
        clamp: crate::agents::subagent_presets::ToolClamp,
    ) -> anyhow::Result<()> {
        let installed = self.tool_clamp.get_or_init(|| Arc::new(clamp.clone()));
        if **installed != clamp {
            anyhow::bail!("this subagent already holds a different tool preset");
        }
        Ok(())
    }

    /// The preset child's fixed tools, or `None` for every other manager.
    pub(crate) fn spawn_tool_clamp(
        &self,
    ) -> Option<&Arc<crate::agents::subagent_presets::ToolClamp>> {
        self.tool_clamp.get()
    }

    pub fn is_sealed(&self) -> bool {
        self.tool_clamp.get().is_some()
    }

    fn sealed_refusal() -> ExtensionError {
        ExtensionError::ConfigError(crate::agents::subagent_presets::SEALED_REFUSAL.to_string())
    }

    #[cfg(test)]
    pub fn new_without_provider(data_dir: std::path::PathBuf) -> Self {
        let session_manager = Arc::new(crate::session::SessionManager::new(data_dir));
        Self::new(Arc::new(Mutex::new(None)), session_manager)
    }

    pub fn get_context(&self) -> &PlatformExtensionContext {
        &self.context
    }

    pub(crate) async fn bound_model_provider(
        &self,
    ) -> Option<Arc<dyn crate::providers::base::Provider>> {
        self.provider
            .lock()
            .await
            .clone()
            .map(crate::providers::decision_bound::unwrap_decision_bound)
    }

    pub async fn computer_use_status(
        &self,
        session_id: &str,
    ) -> Result<crate::security::computer_use::ComputerUseStatus> {
        let mut status = self.computer_use.status(session_id, &self.provider).await?;
        status.enabled = self.is_extension_enabled("computercontroller").await;
        Ok(status)
    }

    async fn admit_computer_use(
        &self,
        session_id: &str,
        config: &ExtensionConfig,
        tool: &str,
        arguments: Option<&rmcp::model::JsonObject>,
        cap: crate::privacy::CallCapability,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::security::computer_use::ComputerUsePermit>> {
        use crate::security::computer_use;
        let builtin =
            matches!(config, ExtensionConfig::Builtin { name, .. } if name == "computercontroller");
        anyhow::ensure!(
            builtin || !computer_use::is_computer_use_tool(tool),
            GuardRefusal::guard("The Biorouter Copilot namespace is reserved for BioRouter's reviewed built-in capability")
        );
        if !builtin {
            return Ok(None);
        }
        anyhow::ensure!(computer_use::is_computer_use_tool(tool),
            "This former tool is unavailable. Use Biorouter Copilot's current tools or the Web & Documents capability.");
        // Refused before the person is asked: a secret is never typed whatever they allow.
        computer_use::refuse_secret_text(tool, arguments)?;
        let status = self.computer_use_status(session_id).await?;
        anyhow::ensure!(
            status.public_model != cap.tier().is_private(),
            GuardRefusal::guard(
                "Biorouter Copilot caller differs from the approved model destination"
            )
        );
        // A call with no live grant raises the card, which only a window holding the chat
        // shows: refuse now where none does, instead of waiting 900 s for nobody. A grant the
        // person already gave keeps working for the rest of the request, as before. With no
        // person at all (a scheduled run, `/agent/call_tool`) `permit_for` refuses with its own
        // sentence.
        if status.grant.is_none() && !crate::user_surface::no_human_surface() {
            // SD-8: a server where nobody can answer the card (`serve` without
            // `--computer-use-approval`) never offers Copilot; a direct call is refused here.
            computer_use::refuse_without_an_approver(computer_use::consent_available())?;
            computer_use::refuse_unless_a_window_holds(session_id)?;
            // A host with no workspace services (the CLI's own process) shows the card only at
            // its prompt, which polls the chat the person is in and never a subagent's, so a
            // subagent there waited the whole 900 s for nobody. Hidden (`--no-session`) and
            // Terminal (`biorouter term`) chats answer at that prompt and are not refused. A row
            // that cannot be read keeps the wait: this refusal saves a wait, it grants nothing.
            if crate::workspace_services::get().is_none()
                && self
                    .context
                    .session_manager
                    .get_session(session_id, false)
                    .await
                    .is_ok_and(|session| {
                        session.session_type
                            == crate::session::session_manager::SessionType::SubAgent
                    })
            {
                return Err(GuardRefusal::approval(
                    computer_use::SUBAGENT_NOBODY_CAN_ANSWER,
                ));
            }
        }
        let needed = computer_use::grant_for_call(tool, arguments);
        Ok(Some(
            self.computer_use
                .permit_for(session_id, &self.provider, needed, cancel)
                .await?,
        ))
    }

    /// Whether a view that waits for its answer can wait in this call. A subagent's question
    /// belongs in its report and a script has no turn to hold open, so there it is shown like any
    /// other view and answered in the chat. Every other call is left as it is.
    async fn can_wait_for_an_answer(
        &self,
        session_id: &str,
        config: &ExtensionConfig,
        arguments: Option<&rmcp::model::JsonObject>,
    ) -> bool {
        let waits = matches!(config, ExtensionConfig::Builtin { name, .. } if name == "a2ui")
            && arguments.is_some_and(|given| given.get("wait") == Some(&Value::Bool(true)));
        if !waits {
            return true;
        }
        if crate::agents::tool_progress::in_script() || !crate::user_surface::elicitation_possible()
        {
            return false;
        }
        let session = self.context.session_manager.get_session(session_id, false);
        // A chat that cannot be read may be a subagent's, so it does not wait either.
        session.await.is_ok_and(|session| {
            session.session_type != crate::session::session_manager::SessionType::SubAgent
        })
    }

    /// Biorouter Copilot's admission and the Biorouter Browser's, each `None` for every other
    /// extension, and [`Self::can_wait_for_an_answer`]. One call in `dispatch_tool_call`, which the
    /// `clippy::too_many_lines` baseline caps.
    async fn admit_agent_capabilities(
        &self,
        session_id: &str,
        config: &ExtensionConfig,
        prefixed_name: &str,
        arguments: Option<&rmcp::model::JsonObject>,
        cap: crate::privacy::CallCapability,
        cancel: &CancellationToken,
    ) -> Result<(
        Option<crate::security::computer_use::ComputerUsePermit>,
        Option<crate::security::browser_use::BrowserPermit>,
        bool,
    )> {
        let computer = self
            .admit_computer_use(session_id, config, prefixed_name, arguments, cap, cancel)
            .await?;
        let browser = self
            .admit_browser(session_id, config, prefixed_name, arguments, cap, cancel)
            .await?;
        let can_wait = self
            .can_wait_for_an_answer(session_id, config, arguments)
            .await;
        Ok((computer, browser, can_wait))
    }

    /// The Biorouter Browser's consent for this chat, for the status poll (BB-17).
    pub async fn browser_use_status(
        &self,
        session_id: &str,
    ) -> Result<crate::security::browser_use::BrowserUseStatus> {
        let mut status = self.browser_use.status(session_id, &self.provider).await?;
        status.enabled = self
            .is_extension_enabled(crate::security::browser_use::EXTENSION_KEY)
            .await;
        status.available = crate::agents::browser_extension::desktop_browser_available();
        Ok(status)
    }

    /// Whether this chat can open a web address at all: a desktop app hosts the browser, and the
    /// capability is on here.
    pub(crate) async fn browser_can_open(&self) -> bool {
        crate::agents::browser_extension::desktop_browser_available()
            && self
                .is_extension_enabled(crate::security::browser_use::EXTENSION_KEY)
                .await
    }

    /// BB-17: admit a Biorouter Browser call. Reserves the `browser__browser_` names to the
    /// built-in extension (a Copilot grant never admits them, and a browser grant never admits
    /// `computercontroller__*`) and picks the grant from the tool and its arguments. Reading asks
    /// nothing; acting waits for the person when their grant is not held. `None` for every other
    /// extension.
    async fn admit_browser(
        &self,
        session_id: &str,
        config: &ExtensionConfig,
        tool: &str,
        arguments: Option<&rmcp::model::JsonObject>,
        cap: crate::privacy::CallCapability,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::security::browser_use::BrowserPermit>> {
        use crate::security::browser_use;
        let builtin = matches!(config, ExtensionConfig::Platform { name, .. }
            if crate::config::extensions::name_to_key(name) == browser_use::EXTENSION_KEY);
        anyhow::ensure!(
            builtin || !browser_use::is_reserved_browser_name(tool),
            GuardRefusal::guard(
                "The Biorouter Browser namespace is reserved for BioRouter's built-in browser"
            )
        );
        if !builtin {
            return Ok(None);
        }
        anyhow::ensure!(
            browser_use::is_browser_tool(tool),
            "This is not a Biorouter Browser tool. Use the browser_* tools the browser lists."
        );
        // Where the browser cannot run, nothing is asked: the tool itself says why (BB-16).
        if !crate::agents::browser_extension::desktop_browser_available() {
            return Ok(None);
        }
        // Fail closed: a chat whose kind cannot be read is never assumed to be a person's own.
        let session = self
            .context
            .session_manager
            .get_session(session_id, false)
            .await
            // Not marked as a refusal: the read failed, and the next one may work.
            .map_err(|_| anyhow::anyhow!(crate::agents::browser_extension::UNKNOWN_CHAT_REFUSAL))?;
        anyhow::ensure!(
            session.session_type != crate::session::session_manager::SessionType::SubAgent,
            GuardRefusal::guard(crate::agents::browser_extension::SUBAGENT_REFUSAL)
        );
        let status = self.browser_use.status(session_id, &self.provider).await?;
        anyhow::ensure!(
            status.public_model != cap.tier().is_private(),
            GuardRefusal::guard(
                "The Biorouter Browser caller differs from the approved model destination"
            )
        );
        Self::refuse_browser_unless_a_window_holds(session_id)?;
        let grant = browser_use::grant_for_call(tool, arguments);
        Ok(Some(
            self.browser_use
                .permit(session_id, &self.provider, grant, cancel)
                .await?,
        ))
    }

    /// BB-10 and BB-17: refuse at once, with the sentence the operation itself would have
    /// returned, when no window holds the chat. Only a window that holds the chat polls its
    /// consent, so without this a chat driven off screen (`biorouter session send`,
    /// `workspace_send_prompt`) parked for the whole 900 s approval wait, then was stopped.
    /// Asked before every wait, so it runs whether or not the grant is already held: the
    /// operation would fail the same way after a held grant. A host that cannot tell (no
    /// workspace services, or the default answer) keeps today's wait. Reading, which asks nobody,
    /// is refused too, so this is a rule and not a missing approval.
    fn refuse_browser_unless_a_window_holds(session_id: &str) -> Result<()> {
        match crate::workspace_services::get()
            .and_then(|services| services.browser_route_refusal(session_id))
        {
            Some(refusal) => Err(GuardRefusal::guard(refusal.to_string())),
            None => Ok(()),
        }
    }

    /// The act grant for a call admitted to read whose target turned out to need it
    /// (`browser_click` on something other than a plain link to the page's own origin). Called
    /// by the browser extension
    /// with the same session and the call's own cancel token.
    pub async fn browser_act_permit(
        &self,
        session_id: &str,
        cancel: &CancellationToken,
    ) -> Result<crate::security::browser_use::BrowserPermit> {
        Self::refuse_browser_unless_a_window_holds(session_id)?;
        self.browser_use
            .permit(
                session_id,
                &self.provider,
                crate::security::browser_use::BrowserGrant::Act,
                cancel,
            )
            .await
    }

    pub async fn bind_browser_use_task(&self, session_id: &str) -> Result<()> {
        self.browser_use.bind_task(session_id, &self.provider).await
    }

    pub async fn approve_browser_use(
        &self,
        session_id: &str,
        challenge_id: &str,
        lifetime: crate::security::browser_use::ActLifetime,
    ) -> Result<crate::security::browser_use::BrowserUseStatus> {
        anyhow::ensure!(
            self.is_extension_enabled(crate::security::browser_use::EXTENSION_KEY)
                .await,
            "Turn on the Biorouter Browser for this chat before allowing it"
        );
        self.browser_use
            .approve(session_id, challenge_id, lifetime, &self.provider)
            .await
    }

    pub async fn bind_computer_use_task(&self, session_id: &str) -> Result<()> {
        self.computer_use
            .bind_task(session_id, &self.provider)
            .await
    }

    /// The person's answer on Biorouter Copilot's card: `Act` (Allow) or `Observe` (Only let it
    /// look) for this request (AD-10).
    pub async fn approve_computer_use(
        &self,
        session_id: &str,
        challenge_id: &str,
        level: crate::security::computer_use::ComputerUseGrant,
    ) -> Result<crate::security::computer_use::ComputerUseStatus> {
        anyhow::ensure!(
            self.is_extension_enabled("computercontroller").await,
            "Enable Biorouter Copilot for this chat before allowing control"
        );
        self.computer_use
            .approve_with(session_id, challenge_id, level, &self.provider)
            .await
    }

    /// Set the session working directory that newly-loaded extensions should run
    /// in. Called before (re)loading a session's extensions, so a change made via
    /// the GUI folder picker — which restarts the agent and reloads extensions —
    /// takes effect for the shell tool and child-process extensions.
    pub async fn set_working_dir(&self, dir: PathBuf) {
        let mut binding = self.working_dir.lock().await;
        if binding.directory != dir {
            *binding = WorkspaceBinding::new(dir);
        }
    }

    pub(crate) async fn pin_transfer_workspace(
        &self,
        session: &str,
        workspace: &Path,
    ) -> Option<biorouter_sandbox::bounded_fs::RootIdentity> {
        let binding = self.working_dir.lock().await;
        if binding.directory != workspace {
            return None;
        }
        let filesystem = binding.filesystem.as_ref()?;
        let identity = filesystem.identity();
        crate::folder_access::FolderAccessManager::global().pin_workspace_handle(
            session,
            workspace,
            Arc::clone(filesystem),
        );
        Some(identity)
    }

    /// Resolve the working directory for an extension.
    /// Uses the session's trusted binding, initially the process directory and
    /// updated by `set_working_dir` before loading the session's extensions.
    ///
    /// Deliberately **not** existence-checked: a session directory that has been
    /// deleted is still this session's base, and dropping it here would send the
    /// child no base at all — issue #68's jail widening. Existence is decided
    /// once, at the spawn, by [`prepare_child_environment`].
    async fn resolve_working_dir(&self) -> PathBuf {
        self.working_dir.lock().await.directory.clone()
    }

    pub async fn supports_resources(&self) -> bool {
        self.extensions
            .lock()
            .await
            .values()
            .any(|ext| ext.supports_resources())
    }

    /// Load an extension the user asked for. Idempotent by key, except that an
    /// explicit config REPLACES an [`ExtensionOrigin::AutoInjected`] entry of
    /// the same name — see [`Self::add_extension_with_origin`].
    pub async fn add_extension(self: &Arc<Self>, config: ExtensionConfig) -> ExtensionResult<()> {
        self.add_extension_with_origin(config, ExtensionOrigin::Explicit)
            .await
    }

    pub(super) async fn add_client_extension(
        self: &Arc<Self>,
        config: ExtensionConfig,
    ) -> ExtensionResult<()> {
        if !matches!(
            config,
            ExtensionConfig::Stdio { .. } | ExtensionConfig::StreamableHttp { .. }
        ) {
            return Err(ExtensionError::ConfigError(
                "Expected a client MCP server".into(),
            ));
        }
        let key = normalize(&config.key());
        if key.is_empty()
            || key.contains("__")
            || super::subagent_presets::is_agent_owned_tool(&format!("{key}__"))
            || PLATFORM_EXTENSIONS.contains_key(key.as_str())
            || biorouter_mcp::BUILTIN_EXTENSIONS.contains_key(key.as_str())
            || resolve_bundled_extension(&key).is_some()
        {
            return Err(ExtensionError::ConfigError(
                "Invalid or reserved client MCP server name".into(),
            ));
        }
        // Client names are literal. Profile rename projection must never redirect a connection.
        self.add_placed(config, None, ExtensionOrigin::SessionClient, None)
            .await?;
        Ok(())
    }

    /// Load an extension the agent decided to load for itself (BR-71 decision
    /// 21). Never replaces or re-labels an entry that is already loaded, so an
    /// explicit enable that lands first always wins.
    pub async fn add_extension_auto_injected(
        self: &Arc<Self>,
        config: ExtensionConfig,
    ) -> ExtensionResult<()> {
        self.add_extension_with_origin(config, ExtensionOrigin::AutoInjected)
            .await
    }

    /// The one lifecycle path, with provenance decided in the same critical
    /// sections as the map itself.
    ///
    /// Whether an add is a no-op depends on the EXISTING entry's origin, not
    /// merely on its presence:
    ///
    /// | existing | incoming | outcome |
    /// |---|---|---|
    /// | none | either | load, recording `origin` |
    /// | explicit | explicit | no-op (idempotent by key, as always) |
    /// | explicit | auto | no-op, and provenance is left alone |
    /// | auto | explicit | **replace** — the user outranks the injection |
    /// | auto | auto | no-op |
    ///
    /// The decision is taken twice: once before the (slow, awaiting) client
    /// construction so the common no-op costs nothing, and again under the very
    /// lock the insert happens on, because another writer can land in between.
    /// Without the second check two adds that both saw an empty slot would each
    /// insert, and an auto-injection could overwrite the explicit entry that
    /// beat it to the map.
    ///
    /// Replacement is an overwrite in place, never a remove-then-add: the key
    /// is continuously occupied, so a dispatch that resolved a client from this
    /// map can never find the entry missing when it checks the config.
    ///
    /// # A renamed extension (`config::extension_renames`)
    ///
    /// A config under an id Biorouter renamed (`gptragent`, from a workflow, a
    /// recipe, the CLI or a saved roster) loads under its current id (`gptr`),
    /// so its tools carry the current prefix, EXCEPT while both ids are held:
    /// `config.yaml` holds an entry of each, or this chat has been given a
    /// config of each. Both ids are then two extensions, and each loads exactly
    /// as given under its own id, never folded into the other, so a call meant
    /// for one never reaches the other.
    ///
    /// ⚠ **The answer must not depend on load order**, and a chat's roster is
    /// added concurrently (`join_all`). So the placement is decided again under
    /// the insert's lock (a changed answer builds the client again), and when
    /// the second id arrives after the first was loaded through the projection,
    /// the first is evicted and reloaded as given ([`Extension::as_given`]).
    /// `adds_of_both_ids_end_the_same_in_any_order` proves it.
    async fn add_extension_with_origin(
        self: &Arc<Self>,
        config: ExtensionConfig,
        origin: ExtensionOrigin,
    ) -> ExtensionResult<()> {
        if self.client_extensions_only {
            return Err(ExtensionError::ConfigError(
                "Only client MCP servers are allowed".into(),
            ));
        }
        self.within_limit(&config)
            .map_err(ExtensionError::ConfigError)?;
        let incoming = config.key();
        // A worklist, not recursion: an add can evict entries of a renamed
        // extension that were loaded through the projection, and each is
        // reloaded as given (which evicts nothing further, since the chat then
        // holds both ids).
        let mut work = vec![(config, origin, true)];
        while let Some((config, origin, requested)) = work.pop() {
            match self.place_and_add(config, origin).await {
                Ok(evicted) => {
                    work.extend(
                        evicted
                            .into_iter()
                            .map(|(config, origin)| (config, origin, false)),
                    );
                }
                Err(error) if requested => return Err(error),
                // Reloaded as given, under its own id, beside the config this
                // call added. A failure belongs to that config, not to this
                // call, so it is logged.
                Err(error) => tracing::warn!(
                    "an extension could not be reloaded under its own id beside '{incoming}': \
                     {error}"
                ),
            }
        }
        Ok(())
    }

    /// One add of [`Self::add_extension_with_origin`]: the config placed (a
    /// renamed extension's placement decided, and decided again under the
    /// insert's lock), loaded, and the projected entries it evicted returned.
    async fn place_and_add(
        self: &Arc<Self>,
        config: ExtensionConfig,
        origin: ExtensionOrigin,
    ) -> ExtensionResult<Vec<(ExtensionConfig, ExtensionOrigin)>> {
        use crate::config::extension_renames::{both_ids_configured, rename_touching};
        let Some(rename) = rename_touching(&config.key()) else {
            return match Box::pin(self.add_placed(config, None, origin, None)).await? {
                Placed::Done { evicted } => Ok(evicted),
                Placed::Retry => Ok(Vec::new()),
            };
        };
        let config_held = both_ids_configured(rename);
        let given = config;
        // Bounded: every retry follows another writer's insert, and the map
        // only gains entries of this rename while the adds race.
        for _ in 0..8 {
            let placement =
                Self::rename_placement(&given, rename, config_held, &*self.extensions.lock().await);
            let recheck = RenameRecheck {
                given: &given,
                rename,
                config_held,
            };
            match Box::pin(self.add_placed(
                placement.config,
                placement.as_given,
                origin,
                Some(recheck),
            ))
            .await?
            {
                Placed::Retry => continue,
                Placed::Done { evicted } => return Ok(evicted),
            }
        }
        Err(ExtensionError::ConfigError(format!(
            "'{}' could not be added: the chat's extensions kept changing while it loaded. Try \
             again.",
            given.key()
        )))
    }

    /// Where a config of `rename` loads in a chat whose extensions are
    /// `extensions`: exactly as given while both ids are held (`config.yaml`
    /// holds both, or the chat holds a config declared under the other id),
    /// otherwise through the projection.
    fn rename_placement(
        given: &ExtensionConfig,
        rename: &'static crate::config::extension_renames::ExtensionRename,
        config_held: bool,
        extensions: &HashMap<String, Extension>,
    ) -> RenamePlacement {
        let given_key = given.key();
        let chat_holds_other = extensions.values().any(|extension| {
            let key = declared_key(extension);
            key != given_key && rename.contains(&key)
        });
        if config_held || chat_holds_other {
            return RenamePlacement {
                config: given.clone(),
                as_given: None,
                held: true,
            };
        }
        let projected = crate::config::extension_renames::project_declared_config(given.clone());
        let as_given = (projected != *given).then(|| given.clone());
        RenamePlacement {
            config: projected,
            as_given,
            held: false,
        }
    }

    /// [`Self::add_extension_with_origin`] for a config already placed: the
    /// provenance rule, the client, and the insert.
    #[allow(clippy::too_many_lines)]
    async fn add_placed(
        self: &Arc<Self>,
        config: ExtensionConfig,
        as_given: Option<ExtensionConfig>,
        origin: ExtensionOrigin,
        recheck: Option<RenameRecheck<'_>>,
    ) -> ExtensionResult<Placed> {
        if self.is_sealed() {
            return Err(Self::sealed_refusal());
        }
        let mut config = config;
        crate::config::extensions::project_builtin(&mut config);
        let config_name = config.key().to_string();
        let sanitized_name = normalize(&config_name);
        // Its old names too: a chat draws what the built-in returned under either of them.
        if matches!(
            sanitized_name.as_str(),
            "a2ui" | "autovisualiser" | "autovisualizer"
        ) && !matches!(&config, ExtensionConfig::Builtin { name, .. } if name == "a2ui")
        {
            return Err(ExtensionError::ConfigError(format!(
                "The name {sanitized_name} is reserved for Biorouter's built-in renderer."
            )));
        }
        if sanitized_name == "computercontroller"
            && !matches!(&config, ExtensionConfig::Builtin { name, .. } if name == "computercontroller")
        {
            return Err(ExtensionError::ConfigError(
                "This extension name is reserved for the Biorouter Copilot built-in. Rename the custom extension.".into(),
            ));
        }
        // BB-09: the key `browser` is the Biorouter Browser's. A custom extension that took it
        // would have its `browser__browser_*` tools refused at dispatch anyway; refusing at load
        // says why while it can still be renamed.
        if sanitized_name == crate::security::browser_use::EXTENSION_KEY
            && !matches!(&config, ExtensionConfig::Platform { name, .. }
                if crate::config::extensions::name_to_key(name) == crate::security::browser_use::EXTENSION_KEY)
        {
            return Err(ExtensionError::ConfigError(
                "This extension name is reserved for the Biorouter Browser built-in. Rename the custom extension.".into(),
            ));
        }

        {
            let extensions = self.extensions.lock().await;
            let mut held = false;
            if let Some(recheck) = &recheck {
                // A no-op decided on a placement another add has since changed
                // would skip a config that now loads under another key.
                let now = Self::rename_placement(
                    recheck.given,
                    recheck.rename,
                    recheck.config_held,
                    &extensions,
                );
                if now.config != config || now.as_given != as_given {
                    return Ok(Placed::Retry);
                }
                held = now.held;
            }
            let rename = recheck.as_ref().map(|recheck| recheck.rename);
            if !Self::should_load_over(occupant(&extensions, &sanitized_name, held, rename), origin)
                .map_err(ExtensionError::ConfigError)?
            {
                return Ok(Placed::Done {
                    evicted: Vec::new(),
                });
            }
        }
        if grants_shell_without_job_tools(&config) {
            tracing::warn!(
                "extension '{config_name}' grants `shell` without `shell_status`: background \
                 jobs can then be observed only through their log files"
            );
        }

        // Resolve working_dir: session > current_dir
        let effective_working_dir = self.resolve_working_dir().await;

        // BR-54: when the SharedMcpPool is enabled and this variant is poolable,
        // reuse ONE process across sessions keyed by spawn identity; otherwise
        // spawn a private, unshared client (byte-identical to the old behavior).
        // A pooled (shared) client isolates notifications per dispatch
        // (`routed_only`); a private client keeps the legacy broadcast.
        let pool_key = if origin != ExtensionOrigin::SessionClient && SharedMcpPool::is_enabled() {
            config.pool_key(&effective_working_dir)
        } else {
            None
        };
        let trusted_bundled = match &config {
            ExtensionConfig::Builtin { name, .. } => biorouter_mcp::BUILTIN_EXTENSIONS
                .contains_key(normalize(&crate::config::extensions::name_to_key(name)).as_str()),
            ExtensionConfig::Platform { name, .. } => PLATFORM_EXTENSIONS
                .contains_key(normalize(&crate::config::extensions::name_to_key(name)).as_str()),
            _ => false,
        };
        let routed_only = pool_key.is_some();

        // The actual client construction, deferred into a closure so the pool can
        // skip it entirely when a live shared client already exists (single-flight).
        let spawn = {
            let this = Arc::clone(self);
            let config = config.clone();
            let working_dir = effective_working_dir.clone();
            let sanitized_name = sanitized_name.clone();
            move || async move {
                #[cfg(test)]
                if let Some(client) = this
                    .spawn_stand_in
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
                {
                    // The stand-in's own server info, as a spawned server's handshake gives it,
                    // so a test can load an extension that has no name of its own.
                    let info = client.get_info().cloned();
                    return Ok(PooledEntry::new(client, info, None));
                }
                let mut temp_dir = None;
                let client: Box<dyn McpClientTrait> = match &config {
                    ExtensionConfig::Sse { .. } => {
                        return Err(ExtensionError::ConfigError(
                            "SSE is unsupported, migrate to streamable_http".to_string(),
                        ));
                    }
                    ExtensionConfig::StreamableHttp {
                        uri,
                        timeout,
                        headers,
                        name,
                        envs,
                        env_keys,
                        ..
                    } => {
                        let all_envs = merge_environments(envs, env_keys, &sanitized_name).await?;
                        create_streamable_http_client(
                            uri,
                            *timeout,
                            headers,
                            name,
                            &all_envs,
                            this.provider.clone(),
                            routed_only,
                        )
                        .await?
                    }
                    ExtensionConfig::Stdio {
                        cmd,
                        args,
                        envs,
                        env_keys,
                        timeout,
                        ..
                    } => {
                        let all_envs = merge_environments(envs, env_keys, &sanitized_name).await?;

                        // Check for malicious packages before launching the process. The span
                        // names the extension in the check's log lines, which leave its arguments
                        // out.
                        extension_malware_check::deny_if_malicious_cmd_args(cmd, args)
                            .instrument(tracing::error_span!(
                                "malware_check",
                                extension = %sanitized_name
                            ))
                            .await?;

                        // OP-P0-11: an installed bundle starts as `uv run --frozen`,
                        // so a start never resolves packages, and one whose folder
                        // holds no `uv.lock` is not started at all
                        // (`extension_install::pinning`). Every other entry starts
                        // exactly as written.
                        let args = crate::extension_install::pinning::launch_args(cmd, args)
                            .map_err(ExtensionError::SetupError)?;

                        let cmd = resolve_command(cmd);

                        let command = Command::new(cmd).configure(|command| {
                            command.args(&args).envs(all_envs);
                        });

                        let client = child_process_client(
                            command,
                            timeout,
                            this.provider.clone(),
                            Some(&working_dir),
                            routed_only,
                            AskingServer::of(&config),
                        )
                        .await?;
                        Box::new(client)
                    }
                    ExtensionConfig::Builtin { name, timeout, .. } => {
                        let timeout_duration = Duration::from_secs(timeout.unwrap_or(300));
                        let def =
                            biorouter_mcp::builtin_server(name.as_str()).ok_or_else(|| {
                                ExtensionError::ConfigError(format!(
                                    "Unknown builtin extension: {}",
                                    name
                                ))
                            })?;
                        let (server_read, client_write) = tokio::io::duplex(65536);
                        let (client_read, server_write) = tokio::io::duplex(65536);
                        // The developer server reads its sandbox and shell settings
                        // through this process's configuration.
                        crate::config::install_sandbox_settings();
                        // Pass the resolved working directory so in-process builtins
                        // that run shell commands (the developer extension) execute in
                        // the session's directory instead of the daemon's process cwd.
                        (def.spawn_server)(server_read, server_write, Some(working_dir.clone()));
                        Box::new(
                            McpClient::connect_routed(
                                (client_read, client_write),
                                timeout_duration,
                                this.provider.clone(),
                                routed_only,
                                AskingServer::of(&config),
                            )
                            .await?,
                        )
                    }
                    ExtensionConfig::Platform { name, .. } => {
                        let normalized_key = normalize(name);
                        let def = PLATFORM_EXTENSIONS
                            .get(normalized_key.as_str())
                            .ok_or_else(|| {
                                ExtensionError::ConfigError(format!(
                                    "Unknown platform extension: {}",
                                    name
                                ))
                            })?;
                        let mut context = this.context.clone();
                        context.extension_manager = Some(Arc::downgrade(&this));
                        (def.client_factory)(context)
                    }
                    ExtensionConfig::InlinePython {
                        name,
                        code,
                        timeout,
                        dependencies,
                        ..
                    } => {
                        let dir = tempdir()?;
                        let file_path = dir.path().join(format!("{}.py", name));
                        temp_dir = Some(dir);
                        tokio::fs::write(&file_path, code).await?;

                        let command = inline_python_command(&file_path, dependencies.as_ref());

                        let client = child_process_client(
                            command,
                            timeout,
                            this.provider.clone(),
                            Some(&working_dir),
                            routed_only,
                            AskingServer::of(&config),
                        )
                        .await?;

                        Box::new(client)
                    }
                    ExtensionConfig::Frontend { .. } => {
                        return Err(ExtensionError::ConfigError(
                            "Invalid extension type: Frontend extensions cannot be added as server extensions".to_string()
                        ));
                    }
                };

                let server_info = client.get_info().cloned();
                // `Box<dyn McpClientTrait>` -> `Arc<dyn McpClientTrait>` (H6:
                // the handle is no longer mutex-wrapped).
                Ok(PooledEntry::new(Arc::from(client), server_info, temp_dir))
            }
        };

        let entry = if let Some(key) = pool_key {
            SharedMcpPool::global().get_or_spawn(key, spawn).await?
        } else {
            Arc::new(spawn().await?)
        };

        let server_info = entry.server_info();

        // Only generate name from server info when config has no name (e.g., CLI --with-*-extension args)
        let mut extensions = self.extensions.lock().await;
        // J-P03: and the seal, again, under the same lock: a preset child's
        // tools may have been fixed while this client was being built.
        if self.is_sealed() {
            return Err(Self::sealed_refusal());
        }
        let final_name = if sanitized_name.is_empty() {
            generate_extension_name(server_info.as_ref(), |n| extensions.contains_key(n))
        } else {
            sanitized_name
        };
        // A renamed extension's placement, decided again under the insert's
        // lock: another add may have loaded the other id while this one built
        // its client. A different answer builds the client again.
        let mut evicted = Vec::new();
        let mut held = false;
        if let Some(recheck) = &recheck {
            let now = Self::rename_placement(
                recheck.given,
                recheck.rename,
                recheck.config_held,
                &extensions,
            );
            if now.config != config || now.as_given != as_given {
                return Ok(Placed::Retry);
            }
            held = now.held;
            if held {
                // The chat holds both ids: an entry of either loaded through
                // the projection is not where it belongs. Evicted here, under
                // this lock, and reloaded as given by the caller.
                let projected: Vec<String> = extensions
                    .iter()
                    .filter(|(_, extension)| is_projected_from(extension, recheck.rename))
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in projected {
                    if let Some(extension) = extensions.remove(&key) {
                        if let Some(as_given) = extension.as_given {
                            evicted.push((as_given, extension.origin));
                        }
                    }
                }
                self.notice_both_ids_held(recheck.rename, &extensions, &config);
            }
        }
        // Re-decide under the insert's own lock: another writer may have landed
        // while this one was building its client. Dropping the freshly built
        // `entry` here is the correct outcome — the map already holds something
        // that outranks it.
        let rename = recheck.as_ref().map(|recheck| recheck.rename);
        if !Self::should_load_over(occupant(&extensions, &final_name, held, rename), origin)
            .map_err(ExtensionError::ConfigError)?
        {
            let changed = !evicted.is_empty();
            drop(extensions);
            if changed {
                self.invalidate_tools_cache_and_bump_version().await;
            }
            return Ok(Placed::Done { evicted });
        }
        extensions.insert(
            final_name,
            Extension {
                registration: uuid::Uuid::new_v4(),
                config,
                client: entry.client(),
                server_info,
                _temp_dir: None,
                inprocess: false,
                trusted_bundled,
                served_by: None,
                _pooled: Some(entry),
                origin,
                as_given,
            },
        );
        drop(extensions);
        self.invalidate_tools_cache_and_bump_version().await;

        Ok(Placed::Done { evicted })
    }

    /// Log, once per chat, that it holds both ids of `rename` side by side.
    /// The person's notice is `config::get_warnings` for `config.yaml`, and
    /// `extension_renames::held_notices` on a chat's load results.
    fn notice_both_ids_held(
        &self,
        rename: &'static crate::config::extension_renames::ExtensionRename,
        extensions: &HashMap<String, Extension>,
        incoming: &ExtensionConfig,
    ) {
        let keys: Vec<String> = extensions
            .values()
            .map(declared_key)
            .chain(std::iter::once(incoming.key()))
            .collect();
        if !rename.has_multiple_ids(&keys) {
            return;
        }
        let first = self
            .renames_held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(rename.from.as_str());
        if first {
            tracing::warn!(
                "{}",
                crate::config::extension_renames::both_ids_configured_notice(rename)
            );
        }
    }

    /// The provenance rule of [`Self::add_extension_with_origin`], as a pure
    /// function of the slot's current occupant and the incoming origin, so both
    /// checks in that method can never drift apart.
    fn should_load_over(
        existing: Option<&Extension>,
        incoming: ExtensionOrigin,
    ) -> Result<bool, String> {
        match existing {
            None => Ok(true),
            Some(_) if incoming == ExtensionOrigin::SessionClient => {
                Err("Duplicate client MCP server name".into())
            }
            // The only overwrite there is: a user decision displacing a grant
            // the agent derived for itself.
            Some(existing) => Ok(incoming == ExtensionOrigin::Explicit
                && existing.origin == ExtensionOrigin::AutoInjected),
        }
    }

    /// How `name` came to be loaded, or `None` when it is not loaded at all.
    /// One lock, so callers never see presence and provenance disagree.
    pub async fn extension_origin(&self, name: &str) -> Option<ExtensionOrigin> {
        self.extensions
            .lock()
            .await
            .get(&normalize(name))
            .map(|extension| extension.origin)
    }

    /// Remove `name` only if it is still an auto-injection, in one critical
    /// section. BR-71: the injection is derived state and has to be dropped
    /// when its cause is gone, but a plain check-then-remove would throw away
    /// an explicit enable that landed in between.
    ///
    /// Returns whether anything was removed.
    pub async fn remove_if_auto_injected(&self, name: &str) -> bool {
        let removed = {
            let mut extensions = self.extensions.lock().await;
            let key = normalize(name);
            match extensions.get(&key) {
                Some(extension) if extension.origin == ExtensionOrigin::AutoInjected => {
                    extensions.remove(&key).is_some()
                }
                _ => false,
            }
        };
        if removed {
            self.invalidate_tools_cache_and_bump_version().await;
        }
        removed
    }

    /// The person capabilities (Crew, Model setup, Settings) whose key this chat holds through
    /// the capability's own platform client: the extension under `crew`, `models` or `settings`
    /// IS that client ([`crate::agents::person_tools::held_through_own_client`]). A person's own
    /// extension under one of those keys is not among them, so nothing treats its tools as the
    /// capability's (`person_tools::tool_in_chat`): the permission inspector asks about them as
    /// it asks about any extension's, and scripts, the bridge and `/agent/call_tool` reach them.
    pub async fn own_person_clients(&self) -> Vec<crate::agents::person_tools::PersonCapability> {
        self.extensions
            .lock()
            .await
            .iter()
            .filter_map(|(key, extension)| {
                crate::agents::person_tools::held_through_own_client(key, &extension.config)
            })
            .collect()
    }

    /// The person capability whose read or change tool `tool_name` (prefixed) is in this chat
    /// ([`crate::agents::person_tools::tool_in_chat`]): a capability's only while this chat
    /// holds that capability's own client.
    pub async fn person_tool(
        &self,
        tool_name: &str,
    ) -> Option<crate::agents::person_tools::PersonCapability> {
        use crate::agents::person_tools::{tool_in_chat, PersonCapability};
        // By name first, so a call of any other tool is answered without the lock.
        tool_in_chat(tool_name, &PersonCapability::ALL)?;
        tool_in_chat(tool_name, &self.own_person_clients().await)
    }

    /// True when at least one loaded extension is NOT an auto-injection.
    ///
    /// BR-71: `subagents_enabled` refuses when nothing is loaded, and the
    /// extension it injects is loaded. Counting that injection would make the
    /// predicate sustain itself — a session that removed its last real
    /// extension would keep delegating forever off the back of the grant its
    /// own earlier turn derived. In-process per-app servers DO count here
    /// (unlike in `get_extension_configs`): they are real capability, they are
    /// just not re-spawnable from a config.
    ///
    /// ⚠ **Origin is no longer sufficient, so the name is excluded too.** Once
    /// `workspace` became a default-on capability it loads as `Explicit`, not
    /// `AutoInjected` — so an origin-only test would be satisfied by workspace
    /// itself, in every session, permanently. The predicate would still compile,
    /// still pass its tests, and mean nothing: "the user gave this agent at
    /// least one real capability" would degenerate to "true".
    ///
    /// That is the self-sustaining grant this function was written to prevent,
    /// arriving by the other door. Excluding it by name as well as by origin is
    /// what keeps the question honest.
    ///
    /// The `decisions` extension and the `dictionary` capability are excluded by
    /// name for the same reason: each is default-on and loads as `Explicit`, so
    /// counting it would open the gate in every chat whether or not the user
    /// enabled anything. The Dictionary's tools also never reach a subagent.
    ///
    /// Model setup and Settings are excluded too, by identity: they act for the person and reach
    /// only their own chat, never a subagent, and each will be on by default once its host
    /// lands, so neither is a capability a delegated child could use. An extension of the
    /// person's own keyed `models` or `settings` is one, and counts as any extension does.
    pub async fn has_non_injected_extensions(&self) -> bool {
        self.extensions
            .lock()
            .await
            .iter()
            .any(|(name, extension)| {
                extension.origin != ExtensionOrigin::AutoInjected
                    && !Self::is_not_counted_by_the_delegation_gate(name)
                    && crate::agents::person_tools::capability_of_client(&extension.config)
                        .is_none()
            })
    }

    /// Default-on extensions that are not a capability the user granted for
    /// the purpose the delegation gate asks about.
    fn is_not_counted_by_the_delegation_gate(name: &str) -> bool {
        name.eq_ignore_ascii_case(crate::agents::agent::Agent::SPAWN_EXTENSION)
            || name.eq_ignore_ascii_case(crate::agents::decisions_extension::EXTENSION_NAME)
            || name.eq_ignore_ascii_case(crate::agents::dictionary_extension::EXTENSION_NAME)
            // BB-09: the Biorouter Browser is on by default in every chat, so counting it would
            // enable delegation everywhere by itself.
            || name.eq_ignore_ascii_case(crate::security::browser_use::EXTENSION_KEY)
    }

    pub async fn add_client(
        &self,
        name: String,
        config: ExtensionConfig,
        client: McpClientBox,
        info: Option<ServerInfo>,
        temp_dir: Option<TempDir>,
    ) {
        // J-P03: asked under the lock the insert takes, so a seal set while
        // this call waited cannot be passed.
        let mut extensions = self.extensions.lock().await;
        if self.client_extensions_only || self.within_limit(&config).is_err() {
            return;
        }
        if self.is_sealed() {
            tracing::warn!("refused to add '{name}' to a sealed subagent's extensions");
            return;
        }
        extensions.insert(
            name,
            Extension {
                registration: uuid::Uuid::new_v4(),
                config,
                client,
                server_info: info,
                _temp_dir: temp_dir,
                inprocess: false,
                trusted_bundled: false,
                served_by: None,
                _pooled: None,
                origin: ExtensionOrigin::Explicit,
                as_given: None,
            },
        );
        drop(extensions);
        self.invalidate_tools_cache_and_bump_version().await;
    }

    /// Inject an already-constructed in-process rmcp server into this manager.
    ///
    /// This is the seam for **per-app** servers that carry app context (a
    /// workspace path, a data-source map, a jail) which the no-arg
    /// `BUILTIN_EXTENSIONS` registry cannot express. It mirrors the `Builtin`
    /// spawn path (duplex transport → serve task → `McpClient::connect`) but
    /// serves the *provided* instance instead of looking one up by name.
    pub async fn add_inprocess_server<S>(&self, name: &str, server: S) -> ExtensionResult<()>
    where
        S: rmcp::ServerHandler + Send + 'static,
    {
        use rmcp::ServiceExt;
        if self.client_extensions_only {
            return Err(ExtensionError::ConfigError(
                "Only client MCP servers are allowed".into(),
            ));
        }
        // Idempotent: configure_agent re-runs on every (re)connect against the
        // same cached agent, so skip if this server is already injected (avoids
        // a redundant connect/handshake + a transient double-server).
        if self.extensions.lock().await.contains_key(name) {
            return Ok(());
        }
        if self.is_sealed() {
            return Err(Self::sealed_refusal());
        }
        let (server_read, client_write) = tokio::io::duplex(65536);
        let (client_read, server_write) = tokio::io::duplex(65536);
        let label = name.to_string();
        tokio::spawn(async move {
            match server.serve((server_read, server_write)).await {
                Ok(running) => {
                    let _ = running.waiting().await;
                }
                Err(e) => {
                    tracing::error!(server = %label, error = %e, "in-process server error")
                }
            }
        });
        let client = McpClient::connect(
            (client_read, client_write),
            Duration::from_secs(300),
            self.provider.clone(),
            AskingServer::named(name),
        )
        .await?;
        let info = client.get_info().cloned();
        // A synthetic name-only marker config. It is NEVER spawned from a
        // registry (the `inprocess` flag excludes it from get_extension_configs),
        // so the absence of a "datasql" builtin entry is fine — it exists only so
        // extension listings have a name.
        let config = ExtensionConfig::Builtin {
            name: name.to_string(),
            description: name.to_string(),
            display_name: None,
            timeout: Some(300),
            bundled: None,
            available_tools: Vec::new(),
        };
        // J-P03: and again under the lock the insert takes: a preset child's
        // tools may have been fixed while the server was being connected.
        let mut extensions = self.extensions.lock().await;
        if self.is_sealed() {
            return Err(Self::sealed_refusal());
        }
        extensions.insert(
            name.to_string(),
            Extension {
                registration: uuid::Uuid::new_v4(),
                config,
                client: Arc::new(client),
                server_info: info,
                _temp_dir: None,
                inprocess: true,
                trusted_bundled: false,
                // The type of `server`, which `client` was just connected to.
                served_by: Some(std::any::TypeId::of::<S>()),
                _pooled: None,
                as_given: None,
                // An in-process server is injected by `configure_agent` at the
                // caller's request, i.e. as explicitly as anything gets; it is
                // withheld from `get_extension_configs` by `inprocess`, on its
                // own unrelated grounds.
                origin: ExtensionOrigin::Explicit,
            },
        );
        drop(extensions);
        self.invalidate_tools_cache_and_bump_version().await;
        Ok(())
    }

    /// Get extensions info for building the system prompt.
    ///
    /// Issue #56 Gate F2. Gate E ([`Self::filter_tools`]) is a different
    /// function on a different path, and it does not reach here: a server's
    /// own `instructions` are PROSE, and `reply_parts::prepare_tools_and_prompt`
    /// feeds them through `PromptManager::with_extensions` into the system
    /// prompt of **every turn**. For a clinical connector that text describes
    /// table names, cohort semantics and credential scope, so hiding the tools
    /// while shipping the instructions leaks the more readable half.
    ///
    /// The filter is [`Self::allowed_extension_keys`] — Gate C's predicate,
    /// verbatim, the same one Gate E uses — rather than a second spelling of
    /// the rule. That function's own doc names this surface ("discovery for the
    /// SYSTEM PROMPT has no admitted turn whose decision it could inherit, so
    /// it samples"), which is why `None` is passed here, and sharing it is what
    /// keeps a private server's prose and its tool schemas from being governed
    /// by two predicates that can drift apart. It is also what keeps this
    /// function from becoming a sixth reader of the provider mutex; the tier
    /// and the master opt-out are read together, once, inside the sampler.
    ///
    /// ⚠ **Task 48 (DR-26) deliberately does not mark here.** A mismatched
    /// extension's instructions still ship, unannotated, and that follows from
    /// what the two axes each protect: the tier axis withholds a private
    /// server's prose from a model not entitled to it, while an affiliation
    /// mismatch is between two Private endpoints where the model *is* entitled
    /// to know the connector exists. The warning belongs where the model decides
    /// to act — the tool descriptions Gate E marks — and one statement per
    /// decision point is the whole of DR-19's economy. A second copy in prose
    /// the model reads once per turn buys nothing: the dispatch is refused
    /// either way, and the mark is already in front of it at the moment it
    /// chooses the tool.
    ///
    /// ⚠ This is **not** an argument from prompt bytes, and an earlier version
    /// of this comment that made one did not survive contact with the surface
    /// next door: Gate E prepends its mark to *every* tool of the mismatched
    /// extension, and those descriptions reach the same system prompt. Bytes
    /// are why that mark is budgeted
    /// ([`crate::privacy::affiliation::MARK_BUDGET`]); they are not why this
    /// surface stays silent.
    pub async fn get_extensions_info(&self) -> Vec<ExtensionInfo> {
        self.extensions_prompt_view(None).await.infos
    }

    /// [`Self::get_extensions_info`], plus the sentence naming the enabled
    /// private extensions that the same verdict withheld from this chat (WP-22).
    ///
    /// Without the sentence a public chat's model saw no trace of an extension
    /// the person had enabled, and told them it "is not loaded" when it was
    /// withheld for privacy. The sentence names keys only; the extension's
    /// prose stays out (this function's Gate F2 rule) and its tool schemas stay
    /// out (Gate E). One [`Self::extension_reach`] decides both halves, so this
    /// adds no sample of the provider and no second spelling of the rule.
    ///
    /// ⚠ This names, to a public model, private extensions enabled in THIS
    /// chat. It does not reopen finding 13's install-state oracle: the
    /// catalogue still names no private extension a public caller merely has
    /// installed, and a refusal still answers a private name and an absent one
    /// alike. What is named here is the person's own enabled set, which the
    /// composer's extension list already shows them as unavailable in a public
    /// chat, and naming it is what lets the model say why.
    pub async fn get_extensions_prompt_view(&self) -> ExtensionsPromptView {
        self.extensions_prompt_view(None).await
    }

    /// The view under `admitted`, or under a fresh sample when `None` (the
    /// system prompt's case, per [`Self::allowed_extension_keys`]). Tests pass
    /// a capability so the master switch and the tier can be varied without
    /// touching process-global state.
    pub(super) async fn extensions_prompt_view(
        &self,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> ExtensionsPromptView {
        let ExtensionReach {
            allowed,
            mut withheld,
            lowered_by_decision,
            private_model,
            ..
        } = self.extension_reach(admitted).await;
        // E-3: a builtin that cannot work here has no section; one waiting for the person to
        // allow it keeps its one sentence in place of its instructions.
        let not_offered = self.builtins_not_offered_here().await;
        let mut first_use_guide_keys = std::collections::BTreeSet::new();
        let infos = self
            .extensions
            .lock()
            .await
            .iter()
            .filter(|(name, _)| allowed.iter().any(|k| k == *name))
            .filter(|(name, _)| {
                !matches!(
                    not_offered.get(*name),
                    Some(biorouter_mcp::Support::Unsupported(_))
                )
            })
            .map(|(name, ext)| {
                let mut info = ExtensionInfo::classified(
                    name,
                    ext.get_instructions().unwrap_or_default().as_str(),
                    ext.supports_resources(),
                    if ext.config.is_capability() {
                        ExtensionClassification::Capability
                    } else {
                        ExtensionClassification::Extension
                    },
                );
                if let Some(biorouter_mcp::Support::NotAllowedYet(note)) = not_offered.get(name) {
                    info.instructions.clear();
                    info.withheld_note = Some((*note).to_string());
                } else if ext.trusted_bundled
                    && match &ext.config {
                        ExtensionConfig::Builtin { .. } => biorouter_mcp::builtin_server(name)
                            .is_some_and(|definition| definition.first_use_guide),
                        ExtensionConfig::Platform { .. } => PLATFORM_EXTENSIONS
                            .get(name.as_str())
                            .is_some_and(|definition| definition.first_use_guide),
                        _ => false,
                    }
                {
                    first_use_guide_keys.insert(name.clone());
                }
                info
            })
            .collect();
        // Map keys are already normalized; normalizing again keeps the note to
        // `[a-z0-9_-]` whatever a future caller inserts under. Sorted, so the
        // sentence is the same bytes for the same set (`extensions` is a
        // `HashMap`, whose order is randomised per process).
        for name in &mut withheld {
            *name = normalize(name);
        }
        withheld.sort();
        withheld.dedup();
        ExtensionsPromptView {
            first_use_guide_keys,
            infos,
            private_model,
            withheld_for_privacy: crate::privacy::refusal::withheld_extensions_note(
                &withheld,
                lowered_by_decision,
            ),
        }
    }

    /// Unload the extension `name` names: its normalized key, or, when nothing
    /// is loaded under it and `name` is an id renamed since, the extension
    /// loaded under the current id ([`loaded_extension_key`], the resolution
    /// [`Self::assert_extension_manageable`] asks too).
    pub async fn remove_extension(&self, name: &str) -> ExtensionResult<()> {
        let mut extensions = self.extensions.lock().await;
        let sanitized_name = loaded_extension_key(&extensions, normalize(name));
        if sanitized_name == "computercontroller" {
            self.computer_use.revoke();
        }
        if sanitized_name == crate::security::browser_use::EXTENSION_KEY {
            self.browser_use.revoke();
        }
        extensions.remove(&sanitized_name);
        drop(extensions);
        self.held_back
            .lock()
            .await
            .retain(|config| normalize(&config.key()) != sanitized_name);
        self.invalidate_tools_cache_and_bump_version().await;
        Ok(())
    }

    pub async fn list_extensions(&self) -> ExtensionResult<Vec<String>> {
        Ok(self.extensions.lock().await.keys().cloned().collect())
    }

    /// Whether `name` is loaded, as given or, for an id renamed since, under
    /// its current id ([`loaded_extension_key`]).
    pub async fn is_extension_enabled(&self, name: &str) -> bool {
        let extensions = self.extensions.lock().await;
        extensions.contains_key(&loaded_extension_key(&extensions, name.to_string()))
    }

    /// The key `name` is loaded under, by the rule [`Self::remove_extension`]
    /// and [`Self::assert_extension_manageable`] share: the normalized name,
    /// or the current id of a renamed one when only that is loaded.
    pub(crate) async fn loaded_key_for(&self, name: &str) -> String {
        loaded_extension_key(&*self.extensions.lock().await, normalize(name))
    }

    /// Is `tool` granted for `extension` in this session's configuration?
    ///
    /// Extracted so the agent loop can apply the SAME `available_tools` rule to
    /// tools it intercepts before `dispatch_tool_call` (BR-71's merged spawn
    /// tool is the only one). `true` when the extension is not loaded at all —
    /// the caller has its own reason to refuse in that case, and this predicate
    /// answers only the grant question.
    pub async fn is_extension_tool_available(&self, extension: &str, tool: &str) -> bool {
        let extensions = self.extensions.lock().await;
        let key = loaded_extension_key(&extensions, extension.to_owned());
        extensions
            .get(&key)
            .is_none_or(|e| e.config.is_tool_available(tool))
    }

    /// Revalidate an ordinary extension grant captured for a coding-agent
    /// bridge. Both the exact config and the tool allowance must still match;
    /// replacing an extension under the same normalized key therefore revokes
    /// the old turn's immutable grant before dispatch.
    pub async fn is_extension_bridge_grant_current(
        &self,
        key: &str,
        expected: &ExtensionConfig,
        tool: &str,
    ) -> bool {
        self.extensions
            .lock()
            .await
            .get(key)
            .is_some_and(|extension| {
                extension.config == *expected && extension.config.is_tool_available(tool)
            })
    }

    pub async fn is_bundled_target_enabled(&self, target: &BundledExtensionTarget) -> bool {
        self.extensions
            .lock()
            .await
            .get(&target.key())
            .is_some_and(|extension| {
                extension.trusted_bundled && target.matches_config(&extension.config)
            })
    }

    pub async fn is_bundled_target_tool_available(
        &self,
        target: &BundledExtensionTarget,
        tool: &str,
    ) -> bool {
        self.extensions
            .lock()
            .await
            .get(&target.key())
            .is_some_and(|extension| {
                extension.trusted_bundled
                    && target.matches_config(&extension.config)
                    && extension.config.is_tool_available(tool)
            })
    }

    pub(super) async fn trusted_bundled_tool_names(&self, tools: &[Tool]) -> HashSet<String> {
        let extensions = self.extensions.lock().await;
        let keys: Vec<_> = extensions.keys().cloned().collect();
        tools
            .iter()
            .filter_map(|tool| {
                let owner = Self::resolve_extension_key(&keys, &tool.name)?;
                let (prefix, leaf) = tool.name.split_once("__")?;
                if owner != prefix {
                    return None;
                }
                let entry = extensions.get(owner)?;
                let target = resolve_bundled_extension(owner)?;
                (entry.trusted_bundled
                    && target.matches_config(&entry.config)
                    && entry.config.is_tool_available(leaf))
                .then(|| tool.name.to_string())
            })
            .collect()
    }

    pub async fn trusted_bundled_target_config(
        &self,
        target: &BundledExtensionTarget,
    ) -> Option<ExtensionConfig> {
        self.extensions
            .lock()
            .await
            .get(&target.key())
            .filter(|extension| {
                extension.trusted_bundled && target.matches_config(&extension.config)
            })
            .map(|extension| extension.config.clone())
    }

    /// The extension configs that are safe to write down: everything a user
    /// decision put here, and nothing this process derived for itself.
    ///
    /// Exclude transient entries —
    /// this snapshot is what gets persisted to the session row, replayed on
    /// resume, handed to a child agent's `TaskConfig`, and baked into a
    /// generated workflow file:
    ///
    /// * session clients may contain connection secrets and must be supplied anew.
    /// * per-app in-process servers (`inprocess`): their config is a name-only
    ///   marker that no registry can re-spawn, so replaying it would simply
    ///   fail to load. They are re-injected per connect by `configure_agent`.
    /// * auto-injections (BR-71 decision 21): a delegation-and-supervision
    ///   `workspace` grant derived from `subagents_enabled`, re-derived every turn. Written down
    ///   it becomes a *dead* grant that outlives its cause — it reloads into a
    ///   session whose mode no longer enables delegation (where the dispatch
    ///   gate keys on `session_type`, not on `subagents_enabled`, so it is
    ///   live and callable), and it shows in Settings as though the user had
    ///   enabled Workspace Control.
    pub async fn get_extension_configs(&self) -> Vec<ExtensionConfig> {
        self.extension_configs(false).await
    }

    pub(super) async fn bridge_extension_configs(&self) -> Vec<ExtensionConfig> {
        self.extension_configs(true).await
    }

    async fn extension_configs(&self, include_session_clients: bool) -> Vec<ExtensionConfig> {
        self.extensions
            .lock()
            .await
            .values()
            .filter(|ext| {
                !ext.inprocess
                    && match ext.origin {
                        ExtensionOrigin::Explicit => true,
                        ExtensionOrigin::SessionClient => include_session_clients,
                        ExtensionOrigin::AutoInjected => false,
                    }
            })
            .map(|ext| ext.config.clone())
            .collect()
    }

    /// The single prefix→extension resolver. Gate C ([`Self::get_client_for_tool`])
    /// and Gate E ([`Self::filter_tools`]) MUST agree, or a tool is hidden by one
    /// and dispatched by the other.
    ///
    /// Longest-key-wins, so `a__b` beats `a` for `a__b__t` and `HashMap`
    /// iteration order stops mattering. The `__` boundary check is what makes
    /// "longest" safe to trust: without it a key would match a tool belonging to
    /// an extension whose name merely starts with the same letters.
    ///
    /// ⚠ Both gates pass **every installed key**, never a filtered subset. The
    /// plan for this task had Gate E resolve within the ALLOWED keys and drop
    /// what did not resolve, which silently reproduces the bug it removes: with
    /// `a` public and `a__b` private, removing `a__b` from the candidate set
    /// makes `a__b__t` resolve to `a` and be listed. Resolve first, decide
    /// second — that is also the only order under which the two gates can be
    /// said to agree, since Gate C has no filtered set to resolve within.
    fn resolve_extension_key<'k>(keys: &'k [String], prefixed_name: &str) -> Option<&'k str> {
        keys.iter()
            // `strip_prefix` rather than `starts_with` + a slice: the slice is
            // safe (a matched prefix ends on a char boundary) but trips
            // `clippy::string_slice`, which this tree denies.
            .filter(|k| {
                prefixed_name
                    .strip_prefix(k.as_str())
                    .is_some_and(|rest| rest.starts_with("__"))
            })
            .max_by_key(|k| k.len())
            .map(String::as_str)
    }

    /// The subset of installed extension keys the currently-bound model may see.
    ///
    /// This is the ONLY half of Gate E's input that depends on the model, which
    /// is why it is read here and not stored in [`ToolsSnapshot`]: the tool list
    /// is cached across model swaps (`update_provider` bumps no cache version),
    /// so freezing a tier decision into that cache would serve one model's
    /// allowed set to the next one.
    ///
    /// Skew against the snapshot it will be compared with is therefore possible
    /// and is fail-closed in every direction: an extension removed after the
    /// snapshot is missing from `allowed`, so its tools — which still resolve to
    /// their real owner, because the snapshot carries the keys that named them —
    /// are dropped; one added after the snapshot is in `allowed` but has no
    /// tools in it. What is NOT possible is a tool resolving to the wrong
    /// extension, which is the skew that would actually leak.
    ///
    /// The predicate is Gate C's, verbatim — `privacy_refusal(..).is_none()` —
    /// and NOT `visible_to(caller, floor(ext.tier))`. Two reasons, and the
    /// second is the load-bearing one:
    ///
    ///  * Comparing a caller's capability with an extension's tier is a
    ///    `ProviderTier`-to-`ProviderTier` question. `floor` crosses a CAPABILITY
    ///    into a CLASSIFICATION, which is a different question, and a third and
    ///    fourth caller of it is a design change Task 7's audit test is there to
    ///    make someone argue for.
    ///  * Gate C (dispatch) and Gate E (discovery) must agree on every input, or
    ///    a tool is hidden by one and dispatched by the other. Sharing one
    ///    function is the only way to guarantee that; sharing a *rule* is not.
    ///
    /// `admitted` follows [`Self::assert_extension_reachable`]'s rule exactly.
    /// Discovery for the SYSTEM PROMPT has no admitted turn whose decision it
    /// could inherit, so it samples. Discovery from INSIDE an admitted tool call
    /// — the `execute_code` bridge's importable-module catalogue — inherits, for
    /// the reason Task 15 gives: the user may switch models mid-turn, and a
    /// fresh sample would hand a Public-admitted script a private module (or,
    /// symmetrically, take a Private-admitted script's module away from it).
    ///
    /// Sampling is also the only spelling that reads the provider's tier and the
    /// master opt-out at ONE instant; reading the provider mutex here and the
    /// toggle again below is the two-reads race
    /// [`crate::privacy::CallCapability`] exists to close.
    ///
    /// The sample itself is one level down, in [`Self::extension_reach`], which
    /// Task 48 extracted so the tier and the affiliation come off one capability
    /// and one registry read. This function is a projection of that verdict, not
    /// a construction site.
    async fn allowed_extension_keys(
        &self,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> Vec<String> {
        self.extension_reach(admitted).await.allowed
    }

    /// Gate E's whole verdict for one capability: which extensions it may see,
    /// and which of those it is **affiliation-incompatible** with (DR-26).
    ///
    /// ⚠ **One pass, one sample, one lock.** The two answers come from the same
    /// [`crate::privacy::resolve_extension`] call on the same record, for the
    /// reason that resolver exists at all: a second lookup would let the tier
    /// and the affiliation disagree about one entry, and the disagreement would
    /// be silent.
    ///
    /// ⚠ **`marked` is a SUBSET of `allowed`, never a second filter.** Gate E
    /// hides a private extension from a public model because the tool's
    /// *existence* is the secret; that reasoning does not carry to affiliation,
    /// where both endpoints are Private and the user is entitled to know the
    /// connector exists (DR-26). Hiding it would also let the agent silently
    /// route around a tool it cannot see, with no one told why. So a mismatched
    /// extension is listed and marked here, and refused at dispatch.
    ///
    /// ⚠ **Task 49's grant is NOT consulted here, and a granted extension stays
    /// marked.** Discovery has no session id — `get_prefixed_tools` is reached
    /// from the tool-list build and from settings screens, none of which is a
    /// dispatch — and a grant is keyed on the triple (session, extension, model
    /// affiliation), so there is nothing to look one up with. The consequence is
    /// cosmetic rather than a hole: marking is not gating, and Gate C is what
    /// actually reads the grant. What it must NOT do is tell the model the call
    /// cannot succeed, because the mark is the only thing the model sees before
    /// a call exists and a model that believes a refusal is certain may never
    /// retry — which would make the user's approval silently worthless. Hence
    /// the conditional refusal clause in `affiliation`'s mark, pinned by
    /// `the_mark_does_not_promise_a_refusal_a_grant_may_already_have_cleared`.
    /// Marking a granted extension differently means threading the session into
    /// discovery, which is Task 50/51 territory.
    async fn extension_reach(
        &self,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> ExtensionReach {
        let cap = match admitted {
            Some(cap) => cap,
            None => crate::privacy::CallCapability::sample(&self.provider).await,
        };
        let caller = cap.tier();
        let enforce = cap.enforced();
        let mut reach = ExtensionReach {
            lowered_by_decision: cap.lowered_by_decision(),
            private_model: caller == crate::privacy::ProviderTier::Private,
            ..ExtensionReach::default()
        };
        let mut visible = Vec::new();
        for (key, entry) in self.extensions.lock().await.iter() {
            let class = crate::privacy::resolve_extension(key, Some(&entry.config));
            if enforce
                && crate::privacy::refusal::privacy_refusal(key, class.tier, caller).is_some()
            {
                reach.withheld.push(key.clone());
                continue;
            }
            reach.allowed.push(key.clone());
            visible.push((key.clone(), class));
        }
        // DR-26 over exactly the extensions Gate E lets this capability see, through
        // the one composition the bind statement and PR 4's metadata preview share
        // (models tab, PR 3). It comes back sorted by key.
        reach.marked = cap.cross_affiliation_findings(visible);
        reach
    }

    /// Every enabled extension the given capability is affiliation-incompatible
    /// with, as `(extension key, the warning)` — DR-26's bind and enablement
    /// surfaces, which are the same mismatch found from opposite ends.
    ///
    /// Neither of them blocks. A blocked-outright design is one researchers
    /// route around by turning the feature off, and legitimate cross-
    /// institutional work under a real DUA exists; the warning is the product.
    ///
    /// `admitted` follows [`Self::assert_extension_reachable`]'s rule: a caller
    /// inside an admitted turn passes its capability, and a caller asking about
    /// the model bound *right now* — which is what a bind and a settings screen
    /// both want — passes `None` and gets a fresh sample.
    pub async fn cross_affiliation_warnings(
        &self,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> Vec<(String, String)> {
        // Deterministic, so a UI listing them and a log line naming them agree
        // across runs — `extensions` is a `HashMap` with per-process-randomised
        // iteration order. The shared composition sorts by key
        // (`privacy::affiliation::cross_affiliation_findings`).
        let marked = self.extension_reach(admitted).await.marked;
        // The FULL statement, not the tool-description mark: these two surfaces
        // are read by a human deciding whether to proceed, and DR-26 requires
        // that decision be put to them specifically enough to act on.
        marked
            .into_iter()
            .map(|(key, finding)| (key, finding.warning))
            .collect()
    }

    /// DR-26 for a model this chat is NOT bound to, from metadata alone: what a bind to a
    /// model of `tier` and `affiliation` would warn about, over the enabled extensions that
    /// model could see. For the card that offers to switch a chat (Models PR 4,
    /// `model_setup::preview`), which must state the warning before the person decides and
    /// must build no provider to do it.
    ///
    /// The same composition [`Self::cross_affiliation_warnings`] states (the shared
    /// `cross_affiliation_findings`, then DR-27's `refusing_mismatches`), with the preview's
    /// axes in place of a sampled capability, which a model nobody bound does not have. The
    /// master switch is read once here: a card is not a tool-call path. The bind's own
    /// notice, from the provider it builds, is returned with the switch, so a preview that
    /// differs is still corrected.
    pub async fn cross_affiliation_preview(
        &self,
        tier: crate::privacy::ProviderTier,
        affiliation: Option<crate::privacy::ModelAffiliation>,
    ) -> Vec<(String, String)> {
        let enforce = crate::privacy::privacy_tiers_enabled();
        let mut visible = Vec::new();
        for (key, entry) in self.extensions.lock().await.iter() {
            let class = crate::privacy::resolve_extension(key, Some(&entry.config));
            if enforce && crate::privacy::refusal::privacy_refusal(key, class.tier, tier).is_some()
            {
                continue;
            }
            visible.push((key.clone(), class));
        }
        let found = crate::privacy::affiliation::cross_affiliation_findings(
            enforce,
            tier,
            affiliation,
            visible,
        )
        .into_iter()
        .map(|(key, finding)| (key, finding.warning))
        .collect();
        crate::privacy::affiliation::refusing_mismatches(found)
    }

    /// Get all tools from all clients with proper prefixing
    pub async fn get_prefixed_tools(
        &self,
        extension_name: Option<String>,
    ) -> ExtensionResult<Vec<Tool>> {
        let snapshot = self.get_all_tools_cached().await?;
        // Issue #56 Gate E. Precomputed here, in the async caller: `filter_tools`
        // is sync and must not become async (the cache above it is keyed on a
        // version counter `update_provider` never bumps, so a filter applied any
        // higher would freeze one model's allowed set and serve it to the next).
        // The keys the tools are RESOLVED against ride in the snapshot instead,
        // because those two must agree exactly — see [`ToolsSnapshot`].
        let reach = self.extension_reach(None).await;
        let mut tools = self.filter_tools(
            &snapshot.tools,
            extension_name.as_deref(),
            None,
            &snapshot.keys,
            &reach,
        );
        self.retain_machine_supported(&mut tools, &snapshot.keys)
            .await;
        Ok(tools)
    }

    /// Get the model-facing tool surface for a turn whose privacy capability
    /// has already been sampled.
    ///
    /// Coding-agent providers receive their callable tools over Biorouter's
    /// short-lived MCP bridge. Code Execution deliberately removes ordinary
    /// extension tools from the provider-facing list, but the bridge still
    /// needs to recover the small audited manager surface from the live
    /// extension registry. Re-sampling the currently bound provider here would
    /// let a model swap between those two steps change the privacy verdict, so
    /// this variant carries the turn's pinned capability into Gate E.
    pub(crate) async fn get_prefixed_tools_for_capability(
        &self,
        admitted: crate::privacy::CallCapability,
    ) -> ExtensionResult<Vec<Tool>> {
        let snapshot = self.get_all_tools_cached().await?;
        let reach = self.extension_reach(Some(admitted)).await;
        let mut tools = self.filter_tools(&snapshot.tools, None, None, &snapshot.keys, &reach);
        self.retain_machine_supported(&mut tools, &snapshot.keys)
            .await;
        Ok(tools)
    }

    /// Get one attached extension's model-facing tools using the capability
    /// sampled when the lifecycle call was admitted. Lifecycle result payloads
    /// use this to tell the model exactly what became callable or was revoked
    /// without re-sampling the provider mid-turn or bypassing Gate E.
    pub(crate) async fn get_prefixed_tools_for_extension_and_capability(
        &self,
        extension_name: &str,
        admitted: crate::privacy::CallCapability,
    ) -> ExtensionResult<Vec<Tool>> {
        let snapshot = self.get_all_tools_cached().await?;
        let reach = self.extension_reach(Some(admitted)).await;
        let mut tools = self.filter_tools(
            &snapshot.tools,
            Some(extension_name),
            None,
            &snapshot.keys,
            &reach,
        );
        self.retain_machine_supported(&mut tools, &snapshot.keys)
            .await;
        Ok(tools)
    }

    /// The `execute_code` bridge's importable-module catalogue, which is a
    /// discovery surface in its own right: `search_modules` and `read_module`
    /// serve tool names, signatures and descriptions out of it on demand, so
    /// Gate E has to reach it as surely as it reaches the system prompt.
    ///
    /// `admitted` is the capability the `execute_code` (or `search_modules` /
    /// `read_module`) call was admitted on — never a fresh sample. A script's
    /// view of the world is the script's permission.
    pub async fn get_prefixed_tools_excluding(
        &self,
        exclude: &str,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> ExtensionResult<Vec<Tool>> {
        self.get_prefixed_tools_excluding_for(exclude, admitted, None)
            .await
    }

    /// [`Self::get_prefixed_tools_excluding`] for one chat, `session_id`, when the caller knows
    /// which (every Code Execution handler does): its Crew tools are then the ones that chat is
    /// offered, by the rule its own tool list follows (`Agent::list_tools`: gate B-1's
    /// `authorize_session_tool`, then `CrewToolStanding::offers`). A granted chat imports exactly
    /// `crew.connections` and `crew.request`, and any other session none, so a script is never
    /// handed a binding its chat is refused (AO-12: "absent from the roster, never offered and
    /// then refused"). The person tools `crew.read` and `crew.change` are never importable: a
    /// person's own chat calls them directly (`reply_parts::runs_only_from_the_agent_loop`).
    /// Without a session, only what holds for every chat in this process is decided.
    pub async fn get_prefixed_tools_excluding_for(
        &self,
        exclude: &str,
        admitted: Option<crate::privacy::CallCapability>,
        session_id: Option<&str>,
    ) -> ExtensionResult<Vec<Tool>> {
        let snapshot = self.get_all_tools_cached().await?;
        Ok(self
            .script_catalogue(&snapshot, exclude, admitted, session_id)
            .await)
    }

    pub(super) async fn tool_door_catalogue(
        &self,
        exclude: &str,
        cap: crate::privacy::CallCapability,
        session_id: &str,
    ) -> ExtensionResult<Vec<(Tool, super::tool_door::DoorFamily, uuid::Uuid)>> {
        let snapshot = self.get_all_tools_cached().await?;
        let tools = self
            .script_catalogue(&snapshot, exclude, Some(cap), Some(session_id))
            .await;
        let extensions = self.extensions.lock().await;
        let current_keys = extensions.keys().cloned().collect::<Vec<_>>();
        Ok(tools
            .into_iter()
            .filter_map(|tool| {
                let (family, registration) = snapshot.door_owners.get(tool.name.as_ref())?;
                let key = Self::resolve_extension_key(&snapshot.keys, &tool.name)?;
                let live_key = Self::resolve_extension_key(&current_keys, &tool.name)?;
                let extension = extensions.get(live_key)?;
                (key == live_key && extension.registration == *registration)
                    .then(|| (tool, family.clone(), *registration))
            })
            .collect())
    }

    async fn script_catalogue(
        &self,
        snapshot: &ToolsSnapshot,
        exclude: &str,
        admitted: Option<crate::privacy::CallCapability>,
        session_id: Option<&str>,
    ) -> Vec<Tool> {
        let reach = self.extension_reach(admitted).await;
        let mut tools =
            self.filter_tools(&snapshot.tools, None, Some(exclude), &snapshot.keys, &reach);
        self.retain_machine_supported(&mut tools, &snapshot.keys)
            .await;
        // Spawning needs the parent agent's provider and task context. This
        // method is the execute_code import catalogue, so an agent-loop-only
        // tool must be removed here rather than by a second, downstream view of
        // the catalogue.
        tools.retain(|tool| {
            tool.name.as_ref() != crate::agents::subagent_tool::SUBAGENT_TOOL_PREFIXED
        });
        // …and so does deleting a knowledge base, for the sibling reason:
        // `kb_delete_base` is contracted to show the user an approval naming the
        // base and its page count, and the sandbox dispatches straight to
        // `dispatch_tool_call` with no inspector chain to raise one. Rather than
        // let the model import a binding that is refused the moment it is
        // called, the tool is not in the catalogue at all — and
        // `reply_parts::survives_code_execution_filter` keeps it directly
        // callable, which is the half that makes this a redirection instead of a
        // removal.
        //
        // ⚠ Measured, not theorised: with the refusal in place and this strip
        // missing, GPT-5.5 wrote `import { kb_delete_base } from "knowledge"`,
        // was refused, and told the user deletion was impossible in this
        // session. It was right.
        //
        // Crew's person tools (`crew__read`, `crew__change`, AO-12) leave by the same door:
        // the host keys each change on the agent loop's id for the tool call, and a script's
        // sub-call has none, so a retried script could act as the person twice. The one
        // predicate that strips them here keeps them on the model's roster
        // (`reply_parts::runs_only_from_the_agent_loop`). Model setup's and Settings' likewise,
        // where this chat holds the capability's own client; a tool of the same name from an
        // extension of the person's own stays importable.
        let own = self.own_person_clients().await;
        tools.retain(|tool| {
            !crate::agents::reply_parts::runs_only_from_the_agent_loop(tool.name.as_ref(), &own)
        });
        // Told which chat the catalogue is for, that chat's own standing decides the Crew tools
        // left, as its tool list's does (a grant's two worker tools; none for an app's or a
        // subagent's session), so a script is not handed a binding that is refused the moment
        // it is called. Told none, they stay dispatch's to refuse.
        if let Some(session_id) = session_id {
            return crate::agents::crew_extension::offered_crew_tools(self, session_id, tools)
                .await;
        }
        tools
    }

    /// The PERMISSION EDITORS' view of the tool list: every installed
    /// extension's tools, with Gate E deliberately NOT applied.
    ///
    /// ⚠ This is the one discovery surface issue #56 leaves open on purpose, and
    /// Task 16's own text is where the decision is recorded: a private extension
    /// must stay **visible and badged** in Settings, and that branch must not be
    /// tier-filtered. The reasoning is that Gate E keeps a private server's tool
    /// names, descriptions and JSON schemas out of a public **model's** context —
    /// Settings → Extensions → tool permissions and `biorouter configure`'s tool
    /// selector are read by the HUMAN who installed that server, never by the
    /// model. Filtering them would buy no confidentiality (Settings is nobody's
    /// prompt) and would cost that human the ability to administer their own
    /// extension, since a tool that is not listed cannot have a permission set.
    ///
    /// Every other caller keeps the filtered [`Self::get_prefixed_tools`]. The
    /// exemption is deny-by-default with exactly two production callers, both
    /// reached through `Agent::list_tools_for_permission_settings`:
    /// `biorouter-server`'s `GET /agent/tools` and `biorouter-cli`'s
    /// `configure`. Adding a third is a privacy decision, not a refactor.
    pub async fn get_prefixed_tools_unfiltered(
        &self,
        extension_name: Option<String>,
    ) -> ExtensionResult<Vec<Tool>> {
        let snapshot = self.get_all_tools_cached().await?;
        // `allowed == keys`. Every tool still has to resolve to a real installed
        // extension, through the same resolver and therefore with the same
        // answer to the overlapping-key hazard as everywhere else — no tier
        // drops it afterwards. Taking both from the snapshot means this view
        // cannot skew against itself at all.
        //
        // `marked` is empty for the same reason the tier filter is absent: this
        // is the HUMAN's administrative view, and DR-26's warning is addressed
        // to a chat with a model bound to it. Settings is nobody's prompt.
        Ok(self.filter_tools(
            &snapshot.tools,
            extension_name.as_deref(),
            None,
            &snapshot.keys,
            &ExtensionReach {
                allowed: snapshot.keys.clone(),
                ..ExtensionReach::default()
            },
        ))
    }

    /// E-3: what a loaded builtin answers to [`biorouter_mcp::Support`], for each builtin that
    /// cannot offer its tools now, by extension key. Asked afresh on every call: each builtin
    /// keeps its own cache, so a grant the person gives reaches the next tool list.
    async fn builtins_not_offered_here(&self) -> HashMap<String, biorouter_mcp::Support> {
        let builtins: Vec<(String, String)> = self
            .extensions
            .lock()
            .await
            .iter()
            .filter_map(|(key, extension)| match &extension.config {
                ExtensionConfig::Builtin { name, .. } => Some((key.clone(), name.clone())),
                _ => None,
            })
            .collect();
        let mut hidden = HashMap::new();
        for (key, name) in builtins {
            let support = self.builtin_support(&name).await;
            if support != biorouter_mcp::Support::Supported {
                hidden.insert(key, support);
            }
        }
        hidden
    }

    /// What the builtin `name` answers now: its own `machine_supported`, which keeps its own
    /// cache. In this crate's tests a stand-in answers first.
    async fn builtin_support(&self, name: &str) -> biorouter_mcp::Support {
        #[cfg(test)]
        if let Some(support) = self.stand_in_support(name) {
            return support;
        }
        match biorouter_mcp::builtin_server(name) {
            Some(builtin) => (builtin.machine_supported)().await,
            None => biorouter_mcp::Support::Supported,
        }
    }

    /// The stand-in's answer for `name`, else `Supported` unless the test asked the builtins to
    /// answer for themselves.
    #[cfg(test)]
    fn stand_in_support(&self, name: &str) -> Option<biorouter_mcp::Support> {
        let stand_in = self.support_stand_in.lock().unwrap();
        match stand_in.as_ref() {
            Some((stand_in, support)) if stand_in == name => Some(*support),
            _ => (!self
                .builtins_answer_for_themselves
                .load(std::sync::atomic::Ordering::SeqCst))
            .then_some(biorouter_mcp::Support::Supported),
        }
    }

    /// E-3: take a builtin's tools out of a MODEL's list while the builtin cannot work here, or
    /// not until the person allows it. Called by the four model-facing listers only, never by
    /// the permission editors' [`Self::get_prefixed_tools_unfiltered`], so a person can still
    /// set those tools' permissions and an allowlist can still name them
    /// (`only_model_listers_hide_unsupported_builtins`). Not inside [`Self::filter_tools`],
    /// which the unfiltered view calls too.
    async fn retain_machine_supported(&self, tools: &mut Vec<Tool>, installed: &[String]) {
        let hidden = self.builtins_not_offered_here().await;
        if hidden.is_empty() {
            return;
        }
        tools.retain(|tool| {
            Self::resolve_extension_key(installed, tool.name.as_ref())
                .is_none_or(|key| !hidden.contains_key(key))
        });
    }

    /// E-3: a call to a builtin's tool while the builtin is not offered here is refused with
    /// the sentence its answer carries, the one its prompt section gives when it keeps one. A
    /// builtin that only waits for the person to allow it on this computer lacks their approval.
    async fn builtin_refusal(&self, prefixed_name: &str) -> Option<(InnerRefusal, &'static str)> {
        let builtin = {
            let extensions = self.extensions.lock().await;
            let keys: Vec<String> = extensions.keys().cloned().collect();
            let key = Self::resolve_extension_key(&keys, prefixed_name)?;
            match &extensions.get(key)?.config {
                ExtensionConfig::Builtin { name, .. } => name.clone(),
                _ => return None,
            }
        };
        match self.builtin_support(&builtin).await {
            biorouter_mcp::Support::Supported => None,
            biorouter_mcp::Support::Unsupported(reason) => Some((InnerRefusal::Guard, reason)),
            biorouter_mcp::Support::NotAllowedYet(reason) => Some((InnerRefusal::Approval, reason)),
        }
    }

    /// Issue #56 Gate E: a public model never sees a private server's tool
    /// names, descriptions or JSON schemas. Schema text is content, and it is
    /// handed to the model before any tool call exists for Gate C to refuse.
    ///
    /// ⚠ `Agent::list_tools` appends the platform tools AFTER this returns, so
    /// this cannot hide any of them — all FOUR of
    /// `crate::agents::platform_tools::PLATFORM_TOOL_NAMES`
    /// (`platform__manage_schedule`, `platform__ingest_conversation`,
    /// `platform__ingest_source`, `platform__read_session_blob`), not the three
    /// this note used to list. That is correct — they are public, and the one
    /// that reads across sessions is gated by Gate D — but it is written down so
    /// nobody "fixes" it.
    fn filter_tools(
        &self,
        tools: &[Tool],
        extension_name: Option<&str>,
        exclude: Option<&str>,
        installed: &[String],
        reach: &ExtensionReach,
    ) -> Vec<Tool> {
        tools
            .iter()
            .filter_map(|tool| {
                // Resolve against every installed key — the same set Gate C
                // resolves against — and only THEN ask whether that extension is
                // one this model may see. A name owned by no installed extension
                // is dropped too.
                let tool_prefix = Self::resolve_extension_key(installed, tool.name.as_ref())?;
                if !reach.allowed.iter().any(|k| k == tool_prefix) {
                    return None;
                }

                if let Some(excluded) = exclude {
                    if tool_prefix == excluded {
                        return None;
                    }
                }

                if let Some(name_filter) = extension_name {
                    if tool_prefix != name_filter {
                        return None;
                    }
                }

                // Issue #56 Task 48, DR-26. A mismatched extension is LISTED —
                // both endpoints are Private and the user is entitled to know
                // the connector exists — and marked, so the model reads why its
                // dispatch will be refused at the moment it considers calling.
                // The description is the only channel the model sees before the
                // call exists.
                //
                // ⚠ **The budgeted `mark`, never the full `warning`.** This
                // prepends to EVERY tool of the mismatched extension, and a
                // tool `description` is a bounded field on a real API — Azure
                // OpenAI, which is what Versa Azure is, caps it at 1024
                // characters. The paragraph is ~460 of them, so marking a
                // handful of tools could make the request itself unsendable:
                // "this tool will be refused" would have become "this chat can
                // make no request at all". The full statement is what the
                // refusal carries when the model tries anyway, and what the
                // bind and enablement surfaces put to the user.
                match reach.marked.iter().find(|(k, _)| k == tool_prefix) {
                    Some((_, finding)) => Some(Tool {
                        description: Some(
                            match tool.description.as_deref() {
                                Some(existing) => format!("{}\n\n{existing}", finding.mark),
                                None => finding.mark.clone(),
                            }
                            .into(),
                        ),
                        ..tool.clone()
                    }),
                    None => Some(tool.clone()),
                }
            })
            .collect()
    }

    async fn get_all_tools_cached(&self) -> ExtensionResult<Arc<ToolsSnapshot>> {
        {
            let cache = self.tools_cache.lock().await;
            if let Some(ref snapshot) = *cache {
                return Ok(Arc::clone(snapshot));
            }
        }

        let version_before = self.tools_cache_version.load(Ordering::SeqCst);
        // Deterministic tool order so the serialized tool-definitions block (which
        // Biorouter caches via Anthropic `cache_control`) is byte-stable across
        // process restarts. The source `extensions` HashMap iterates in a
        // per-process-randomized order, so a session resumed in a fresh process
        // would otherwise get a different tool order and miss the provider prompt
        // cache on its first turn. Tools are a named set — ordering is
        // semantically irrelevant to the model, so sorting is safe.
        let mut fetched = self.fetch_all_tools().await?;
        fetched.tools.sort_by(|a, b| a.name.cmp(&b.name));
        // The keys are sorted for the same reason the tools are: they come out
        // of a per-process-randomized `HashMap`, and a snapshot that differs
        // between runs is a snapshot nobody can diff. Resolution does not depend
        // on the order (two equal-length matching prefixes of one string are the
        // same string, so the longest match is unique).
        fetched.keys.sort();
        let snapshot = Arc::new(fetched);

        {
            let mut cache = self.tools_cache.lock().await;
            let version_after = self.tools_cache_version.load(Ordering::SeqCst);
            if version_after == version_before && cache.is_none() {
                *cache = Some(Arc::clone(&snapshot));
            }
        }

        Ok(snapshot)
    }

    /// Whether a loaded extension lists a tool by exactly this name (its `available_tools`
    /// applied, the bound model's tier not). Admission asks it before refusing a prefixed name
    /// the turn did not offer (preview 6, L2): only a name no extension lists is refused
    /// there, so every real tool keeps its way through inspection to dispatch. A failed read
    /// answers yes, which leaves the call on that way.
    pub(crate) async fn lists_tool(&self, name: &str) -> bool {
        match self.get_all_tools_cached().await {
            Ok(snapshot) => snapshot.tools.iter().any(|tool| tool.name == name),
            Err(_) => true,
        }
    }

    /// The registry of a client-only agent admits only session clients. Require an exact
    /// tools/list match even for a forged call, failing closed on discovery errors.
    pub(super) async fn client_tool_allowed(&self, name: &str) -> bool {
        !self.client_extensions_only
            || super::agent::boxed_off_frame(|| self.get_all_tools_cached())
                .await
                .is_ok_and(|snapshot| snapshot.tools.iter().any(|tool| tool.name == name))
    }

    async fn invalidate_tools_cache_and_bump_version(&self) {
        self.tools_cache_version.fetch_add(1, Ordering::SeqCst);
        *self.tools_cache.lock().await = None;
    }

    async fn fetch_all_tools(&self) -> ExtensionResult<ToolsSnapshot> {
        let clients: Vec<_> = self
            .extensions
            .lock()
            .await
            .iter()
            .map(|(name, ext)| {
                let family = match &ext.config {
                    ExtensionConfig::Builtin { name, .. } if ext.trusted_bundled => {
                        Some(super::tool_door::DoorFamily::Bundled(
                            biorouter_mcp::canonical_builtin_name(name).to_owned(),
                        ))
                    }
                    ExtensionConfig::Platform { name, .. } if ext.trusted_bundled => {
                        Some(super::tool_door::DoorFamily::Bundled(name.clone()))
                    }
                    ExtensionConfig::Builtin { .. }
                        if ext.inprocess
                            && biorouter_mcp::builtin_server(name).is_none()
                            && !super::extension::PLATFORM_EXTENSIONS
                                .contains_key(name.as_str()) =>
                    {
                        Some(super::tool_door::DoorFamily::Installed)
                    }
                    ExtensionConfig::Builtin { .. }
                    | ExtensionConfig::Platform { .. }
                    | ExtensionConfig::Frontend { .. } => None,
                    _ => Some(super::tool_door::DoorFamily::Installed),
                };
                (
                    name.clone(),
                    ext.config.clone(),
                    ext.get_client(),
                    family,
                    ext.registration,
                )
            })
            .collect();
        // Out of the SAME read that is about to form the `key__tool` names, so
        // the two can never describe different extension sets. See
        // [`ToolsSnapshot`].
        let keys: Vec<String> = clients.iter().map(|(name, ..)| name.clone()).collect();

        let client_futures = clients.into_iter().map(|(name, config, client, family, registration)| {
            let ext_name = name.clone();
            async move {
                let per_ext = Self::fetch_extension_tools(&name, &config, &client);

                // 10s cap per extension — a hanging MCP server (e.g. one waiting on a DB
                // it can't reach) must not block tool listing for all other extensions.
                match tokio::time::timeout(std::time::Duration::from_secs(10), per_ext).await {
                    Ok(tools) => (ext_name, tools, family, registration),
                    Err(_) => {
                        warn!(extension = %ext_name, "Timed out listing tools after 10s; extension will be skipped");
                        (ext_name, vec![], family, registration)
                    }
                }
            }
        });

        let results = future::join_all(client_futures).await;

        let mut tools = Vec::new();
        let mut door_owners = HashMap::new();
        let mut shadowed = HashSet::new();
        for (key, client_tools, family, registration) in results {
            for tool in &client_tools {
                if Self::resolve_extension_key(&keys, &tool.name) == Some(key.as_str()) {
                    if let Some(family) = &family {
                        door_owners.insert(tool.name.to_string(), (family.clone(), registration));
                    }
                } else {
                    shadowed.insert(tool.name.to_string());
                }
            }
            tools.extend(client_tools);
        }
        // The script catalogue retains its existing representation, which cannot tell
        // the Door which descriptor came from which peer if two peers emitted one name.
        door_owners.retain(|name, _| !shadowed.contains(name));

        Ok(ToolsSnapshot {
            tools,
            keys,
            door_owners,
        })
    }

    async fn fetch_extension_tools(
        name: &str,
        config: &ExtensionConfig,
        client: &McpClientBox,
    ) -> Vec<Tool> {
        let cancel_token = CancellationToken::default();
        let mut tools = Vec::new();
        let mut client_tools = match client.list_tools(None, cancel_token.clone()).await {
            Ok(t) => t,
            Err(e) => {
                warn!(extension = %name, error = %e, "Failed to list tools");
                return vec![];
            }
        };

        loop {
            for tool in client_tools.tools {
                if config.is_tool_available(&tool.name) {
                    tools.push(Tool {
                        name: format!("{}__{}", name, tool.name).into(),
                        description: tool.description,
                        input_schema: tool.input_schema,
                        annotations: tool.annotations,
                        output_schema: tool.output_schema,
                        icons: tool.icons,
                        title: tool.title,
                        meta: tool.meta,
                    });
                }
            }

            if client_tools.next_cursor.is_none() {
                break;
            }

            client_tools = match client
                .list_tools(client_tools.next_cursor, cancel_token.clone())
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    warn!(extension = %name, error = %e, "Failed to list tools (pagination)");
                    break;
                }
            };
        }

        tools
    }

    /// Get the extension prompt including client instructions
    pub async fn get_planning_prompt(&self, tools_info: Vec<ToolInfo>) -> String {
        let mut context: HashMap<&str, Value> = HashMap::new();
        context.insert("tools", serde_json::to_value(tools_info).unwrap());

        prompt_template::render_global_file("plan.md", &context).expect("Prompt should render")
    }

    fn exact_operation_supplier<'a, 'b>(
        extensions: &'a HashMap<String, Extension>,
        full_name: &'b str,
    ) -> Option<(&'b str, &'b str, &'a Extension)> {
        let (key, tool) = full_name.split_once("__")?;
        let entry = extensions.get(key)?;
        (key == entry.config.key()
            && entry.config.is_tool_available(tool)
            && entry.origin != ExtensionOrigin::AutoInjected)
            .then_some((key, tool, entry))
    }

    pub(crate) async fn watch_supplier(
        &self,
        full_name: &str,
    ) -> Option<(McpClientBox, serde_json::Value)> {
        let extensions = self.extensions.lock().await;
        let (key, _, entry) = Self::exact_operation_supplier(&extensions, full_name)?;
        let builtin = full_name == "code_execution__transfer_status";
        if (builtin && !entry.trusted_bundled)
            || (!builtin && (!entry.client.supports_confidential_transfer() || entry.inprocess))
        {
            return None;
        }
        let config =
            super::code_execution_extension::watch_supplier_config(full_name, &entry.config)?;
        let server = entry.server_info.as_ref().map(|info| &info.server_info)?;
        if server.name.trim().is_empty() || server.version.trim().is_empty() {
            return None;
        }
        let install = match crate::privacy::provenance::extension_provenance_for_key(key) {
            Some(install) => serde_json::json!([
                install.install_id?,
                install.registry_id,
                install.bundle_sha256
            ]),
            None => serde_json::Value::Null,
        };
        Some((
            entry.get_client(),
            serde_json::json!([config, install, server.name, server.version]),
        ))
    }

    pub(crate) async fn transfer_supplier(
        &self,
        full_name: &str,
    ) -> Option<(McpClientBox, [u8; 32], uuid::Uuid)> {
        use sha2::{Digest, Sha256};
        let extensions = self.extensions.lock().await;
        let (key, tool, entry) = Self::exact_operation_supplier(&extensions, full_name)?;
        if !entry.client.supports_confidential_transfer() {
            return None;
        }
        // A name-only injected client or a local executable has no persistent
        // peer identity. It can resume only against this exact registration.
        let stable = entry
            .server_info
            .as_ref()
            .is_some_and(|info| !info.server_info.name.trim().is_empty())
            && entry._pooled.is_some()
            && !entry.inprocess
            && match &entry.config {
                ExtensionConfig::StreamableHttp { uri, .. } => url::Url::parse(uri)
                    .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some()),
                ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. } => {
                    entry.trusted_bundled
                }
                _ => false,
            };
        let mut identity = serde_json::to_value((
            key,
            tool,
            &entry.config,
            entry.server_info.as_ref().map(|info| &info.server_info),
            (!stable).then_some(entry.registration),
        ))
        .ok()?;
        identity.sort_all_objects();
        let digest = Sha256::digest(serde_json::to_vec(&identity).ok()?).into();
        Some((entry.get_client(), digest, entry.registration))
    }

    /// Resolve a prefixed tool name to the extension that owns it: its key, its
    /// client, and — from the SAME snapshot — the config that says whether the
    /// tool may be called at all and the privacy tier it was admitted under.
    ///
    /// The config is returned here rather than looked up again by the caller
    /// because the two lookups could disagree. `dispatch_tool_call` used to
    /// re-read the entry to check `available_tools` and, finding nothing,
    /// skipped the check instead of failing it — so an extension removed
    /// between the two lookups let a forbidden tool through on a client that
    /// had already been cloned. Resolving both together makes that window
    /// disappear: absence at this point is answered with "not found", presence
    /// carries its own authority.
    ///
    /// Issue #56 adds the tier for exactly that reason. Gate C must read the
    /// tier of the record this call was actually routed to, and a second
    /// `self.extensions.lock().await.get(&client_name)` would re-open the
    /// window this function was written to close.
    ///
    /// Task 43 (DR-23) stopped storing that tier and re-derives it here from
    /// the RESOLVED key, still inside this one critical section. Nothing about
    /// the window changes: the tier was already a pure function of the key —
    /// `classify_extension` was what stamped it at all three admission points —
    /// so deriving it beside the client is the same value the record carried,
    /// minus a copy that a rename could make stale.
    /// Task 48 (DR-26): the **classification**, not just the tier. Affiliation
    /// rides the same resolution as the tier — one `resolve_extension` call on
    /// one record inside one critical section — because two lookups would let
    /// the two axes disagree about the same entry, silently.
    async fn get_client_for_tool(
        &self,
        prefixed_name: &str,
    ) -> Option<(
        String,
        McpClientBox,
        ExtensionConfig,
        crate::privacy::ExtensionClassification,
        ExtensionOrigin,
        Option<FreeTextFields>,
        bool,
        bool,
    )> {
        // Issue #56 Task 16: the SAME resolver Gate E filters with. A `find` over
        // a `HashMap` returned whichever of two overlapping keys the
        // per-process-randomised iteration order reached first, so
        // `a__b__t` resolved to `a` or to `a__b` depending on the run.
        let extensions = self.extensions.lock().await;
        let keys: Vec<String> = extensions.keys().cloned().collect();
        let name = Self::resolve_extension_key(&keys, prefixed_name)?;
        let extension = extensions.get(name)?;
        if super::tool_door::DOOR_REGISTRATION
            .try_with(|(name, registration)| {
                prefixed_name != name || extension.registration != *registration
            })
            .unwrap_or(false)
        {
            return None;
        }
        if !super::code_execution_extension::matches_transfer_route(
            prefixed_name,
            &extension.client,
            extension.registration,
        ) {
            return None;
        }
        if let Ok(approved) =
            super::session_confirmation::SESSION_APPROVAL_DISPATCH.try_with(|approved| *approved)
        {
            // A call a chat-scoped approval covered reaches only the trusted
            // bundled extension of that exact tool, never a look-alike.
            let admitted = approved.is_some_and(|tool| {
                prefixed_name == tool.prefixed()
                    && extension.trusted_bundled
                    && resolve_bundled_extension(tool.extension()).is_some_and(|target| {
                        target.key() == name && target.matches_config(&extension.config)
                    })
                    && extension.config.is_tool_available(tool.tool())
            });
            if !admitted {
                return None;
            }
        }
        Some((
            name.to_string(),
            extension.get_client(),
            extension.config.clone(),
            crate::privacy::resolve_extension(name, Some(&extension.config)),
            extension.origin,
            // Issue #522: from this snapshot too, so the free text the scan
            // leaves out belongs to the client the call is dispatched to.
            FreeTextFields::of(
                extension.trusted_bundled,
                extension.served_by,
                name,
                &extension.config,
                prefixed_name,
            ),
            extension.trusted_bundled,
            extension.inprocess,
        ))
    }

    /// BR-23's central secret-redaction scan of one tool call's arguments.
    ///
    /// Extracted from `dispatch_tool_call` only because the repo's
    /// `clippy::too_many_lines` baseline caps that function — the same reason
    /// [`dispatch_meta`] is a free function, and the reason Gate C's own branch
    /// could stay inline where the design says it is. Still called from exactly
    /// one place, still from ABOVE `let fut = async move`, so nothing about the
    /// choke point has moved.
    ///
    /// The `.biorouterignore`/secret deny set used to live only inside the
    /// Developer MCP server, so any other extension (compute, files, a
    /// third-party MCP, a different shell wrapper) could read a
    /// `.env`/private-key/cloud-credential file that the deny set forbids.
    /// Enforcing it at the single choke point every tool call flows through is
    /// what stops an extension bypassing it.
    ///
    /// H1 (QA-C): the scan resolves a command the way the shell will — `~`,
    /// `$HOME`, globs, `cd`, nested `sh -c` — and refuses a match whether or
    /// not the file exists. It used to test each whitespace token literally and
    /// let a match through unless that literal existed, which is how
    /// `cat ~/.aws/credentials` reached a public model while
    /// `cat /Users/…/.aws/credentials` was refused. See
    /// `SecretGuard::find_denied_access`. What a text scan cannot see is
    /// covered on the way back out by [`call_tool_withholding_secrets`].
    ///
    /// Issue #522: the free text of the shipped Todo tools and of
    /// `execute_code`'s source is left out of the scan, and the script of a
    /// built-in figure and the text a Developer `text_editor` write puts in a
    /// file are read as text ([`FreeTextFields`]).
    async fn secret_guard_denial(&self, scanned: ScannedCall<'_>) -> Option<ErrorData> {
        let args = scanned.call.arguments.as_ref()?;
        let withheld = scanned.free_text.map(|fields| fields.withheld_from(args));
        let args = withheld.as_ref().unwrap_or(args);
        let cwd = self.resolve_working_dir().await;
        let secret_guard_phase =
            crate::agents::phase_timing::Phase::start("mcp.secret_guard_for_dir");
        // 6.2d: memoised per resolved cwd. Invalidated on the exact bytes of
        // every `.biorouterignore` that backs the guard, so an edit is honoured
        // on the very next dispatch (see `cached_for_dir`).
        let guard = biorouter_mcp::secret_guard::SecretGuard::cached_for_dir(&cwd);
        drop(secret_guard_phase);
        let _scan_phase = crate::agents::phase_timing::Phase::start("mcp.secret_guard_scan");
        let message = guard.find_denied_access(args)?.message();
        // The arguments are well formed: what refuses them is a rule, and repeating the call
        // another way is not the answer.
        let refused = crate::agents::tool_errors::ToolError::new(
            crate::agents::tool_errors::ToolErrorKind::PermissionDenied,
            message.clone(),
        );
        Some(ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            message,
            Some(refused.to_envelope()),
        ))
    }

    /// Gate C on DR-26's THIRD axis: is this dispatch a cross-institutional data
    /// flow the user has not accepted? `Some(err)` is the refusal.
    ///
    /// Both endpoints are Private and the tier gate already said yes; this asks
    /// the different question — *under whose agreements?* — which no tier gate can
    /// see. UCSF's Versa reaching the UCSF OMOP agent is the arrangement everyone
    /// approved; the same model reaching another institution's connector is a
    /// cross-institutional linkage nobody papered.
    ///
    /// Gate C **refuses**, where Gate E only marks: at discovery the user is
    /// entitled to know the connector exists, but the dispatch is the disclosure,
    /// and an agent can never clear a mismatch on its own. The refusal is where
    /// the user meets the decision.
    ///
    /// It is asked ABOVE the classification ratchet, deliberately and for the
    /// same reason the tier refusal is: a refused call reached no connector, so it
    /// must not permanently classify the chat. DR-15's master opt-out is inside
    /// [`crate::privacy::CallCapability::cross_affiliation_warning`], read off the
    /// same sample every other gate on this path reads.
    ///
    /// ⚠ **Task 49: the refusal is not the end of the story.** DR-26's ruling is
    /// that a mismatch WARNS — the user may accept a stated risk and proceed,
    /// because a blocked-outright design is one researchers route around by
    /// turning the feature off. So a mismatch is refused only while it is
    /// UNGRANTED.
    ///
    /// ⚠ **The grant is consulted here and minted nowhere near here.**
    /// `X-User-Action` is an HTTP header and has no channel on a tool-call path,
    /// so this gate can read an acceptance and can never obtain one: dispatch
    /// refuses → the refusal tells the model to ask the human → the user grants
    /// over `POST /agent/cross_affiliation_grant` → the next call finds the row.
    /// That asymmetry *is* DR-19, and it is why the lookup below is a read.
    ///
    /// ⚠ **The grant lookup is inside the mismatch arm, not beside it.** A
    /// compatible pair must not touch the store at all: the common case is every
    /// dispatch in every chat, and a query per tool call to answer a question with
    /// no institution in it would be a cost paid for nothing.
    async fn cross_affiliation_denial(
        &self,
        session_id: &str,
        client_name: &str,
        ext_class: &crate::privacy::ExtensionClassification,
        cap: crate::privacy::CallCapability,
    ) -> Option<ErrorData> {
        let warning = cap.cross_affiliation_warning(client_name, ext_class)?;
        if crate::privacy::grant::is_granted(
            &self.context.session_manager,
            session_id,
            client_name,
            cap.affiliation(),
        )
        .await
        {
            return None;
        }
        // Task 57: `Some(client_name)` — this is the ONE site that consults the
        // grant, so it is the one whose refusal may offer an accept control. The
        // key handed over is the same `client_name` the lookup above used, so
        // the acceptance the user records is keyed on exactly the triple that
        // was refused.
        Some(crate::privacy::refusal::cross_affiliation_refusal(
            &warning,
            Some(client_name),
        ))
    }

    /// Record on the session row that this chat reached a private extension
    /// (issue #56, O5's second trigger).
    ///
    /// `self.context.session_manager` is the `Arc` `ExtensionManager::new`
    /// takes and stores, so this needs no new plumbing. The storage layer owns
    /// the monotonicity — `raise_privacy` emits a `CASE WHEN` that refuses to
    /// lower a row — and the `mcp:` prefix is what §12.4 grades the
    /// declassification confirmation on, so it must be spelled exactly.
    async fn raise_session_privacy(&self, session_id: &str, reason: &str) -> Result<()> {
        raise_reader_privacy(&self.context.session_manager, session_id, reason).await
    }

    /// Gate C's predicate for the entry points that reach an MCP server WITHOUT
    /// being a tool call — resource reads, resource listings, prompt listings
    /// and `get_prompt`. `Err` is the refusal; `Ok(())` permits.
    ///
    /// `dispatch_tool_call` is a complete choke point for tool calls and for
    /// nothing else. Eight sibling entry points reach a server beside it, three
    /// of which fan out over **every** installed extension, and
    /// `read_resource_tool` with no `extension_name` is the worst of them: it
    /// actively probes each private server on the model's behalf and swallows
    /// the failure.
    ///
    /// **`admitted` is the capability this reach was ADMITTED on, when there is
    /// one.** Two of the eight — `extensionmanager__read_resource` and
    /// `extensionmanager__list_resources` — are model-callable tools that arrive
    /// through `dispatch_tool_call`, so their call already carries a capability
    /// in its [`McpMeta`]; those paths thread it here and it is used verbatim.
    /// Re-deriving one inside the driven future is precisely the read-then-read
    /// [`crate::privacy::CallCapability`] exists to prevent: the provider mutex
    /// can be reassigned mid-turn with no turn lock, and a resample would let a
    /// Public-admitted call run with Private reach.
    ///
    /// The remaining six have no admitted capability to inherit — they are
    /// called from route handlers, from `Agent::list_extension_prompts` and from
    /// the apps' UI-resource sweep, none of which is a tool call — so they pass
    /// `None` and the only value available is the one read at the decision,
    /// which is a single read rather than a second one.
    ///
    /// Presence is checked under its own lock rather than beside the client,
    /// which [`Self::get_client_for_tool`] deliberately refuses to do. That is
    /// safe **here and only here** because the tier is a pure function of the
    /// key both lookups use (Task 43 made that literal — it is
    /// `classify_extension(key)`, derived rather than stored), so an entry
    /// replaced in between cannot carry a different one.
    ///
    /// ⚠ **An unknown name reads Private — fail-CLOSED, and this is the one
    /// place that direction is inverted.** `classify_extension` fails OPEN to
    /// Public per operator ruling R11(ii), because an unknown *extension* is a
    /// place data might come from. Here the alternative is to permit a reach at
    /// a name the manager could not resolve at all, so the default flips. The
    /// two must stay distinct: collapsing them onto one resolver with one
    /// default silently breaks whichever half it does not implement, and the
    /// broken half would be this one. Hence the explicit membership test below
    /// rather than a `map(...).unwrap_or(...)` over a resolver that already has
    /// an opinion about absent names.
    ///
    /// ⚠ **The unknown-name default is inverted on the TIER axis only** (see
    /// above), and Task 48 does not extend that inversion to affiliation. An
    /// unresolvable name gets [`crate::privacy::ExtensionAffiliation::Any`],
    /// because there is no institution's data at a name that names no
    /// extension: the Private tier default is what refuses the reach, and a
    /// cross-institutional warning about a connector that does not exist is a
    /// false positive that trains users to click through the one that mattered.
    async fn assert_extension_reachable(
        &self,
        name: &str,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> Result<(), ErrorData> {
        let cap = match admitted {
            Some(cap) => cap,
            None => crate::privacy::CallCapability::sample(&self.provider).await,
        };
        // Cloned out rather than resolved under the lock: `resolve_extension`
        // may consult the install directory and the provenance store, and the
        // decision is a pure function of the config (Task 43), so a copy taken
        // here answers exactly what the entry would.
        let loaded = self
            .extensions
            .lock()
            .await
            .get(name)
            .map(|extension| extension.config.clone());
        reachability_refusal(name, loaded.as_ref(), cap).map_or(Ok(()), Err)
    }

    /// Issue #56 Gate F1, the DISABLE half: may this caller take an installed
    /// extension away from the session? `Err` is the refusal.
    ///
    /// `extensionmanager__manage_extensions {action: "disable"}` used to run
    /// [`Self::remove_extension`] with no capability in scope at all, so a chat
    /// on a public model could drop the clinical connector — a server Gate E
    /// keeps out of that model's tool list entirely, and one it is refused every
    /// call into. Being unable to *see* a connector while being able to *unload*
    /// it is the disagreement this closes.
    ///
    /// ⚠ **This is [`Self::assert_extension_reachable`] verbatim, not a tenth
    /// spelling of the tier comparison.** Discovery and management have to agree
    /// about which extensions a caller may touch, and the only way to guarantee
    /// that is to ask one function — sharing a *rule* is what let these two
    /// drift in the first place. Three consequences follow from reusing it, and
    /// all three are wanted:
    ///
    ///  * **An unknown name reads Private, so it is refused.** That is the
    ///    inverted default `assert_extension_reachable` documents, and here it
    ///    is what stops the refusal being an existence oracle: to a public
    ///    caller, "this private connector is installed", "this private connector
    ///    is not installed" and "no such extension" are one indistinguishable
    ///    refusal. Only *installed public* extensions answer differently, which
    ///    is exactly the set Gate E already showed that caller.
    ///  * **The name is normalized first**, because `remove_extension`
    ///    normalizes before removing and a gate that resolved a different key
    ///    from its executor is a gate with a bypass — `Developer` would miss the
    ///    `developer` entry, read as unknown, and refuse a legitimate disable.
    ///  * **The affiliation arm applies too.** A model bound to another
    ///    institution may see a mismatched connector (DR-26 lists and marks it)
    ///    but may not unload it: an agent that is refused a connector's data
    ///    must not be able to remove the connector instead, and it cannot clear
    ///    the mismatch on its own in either direction.
    ///
    /// `admitted` is required rather than `Option`, unlike its callee: the only
    /// caller is a tool call, which always carries the capability it was
    /// admitted on. There is no "ask about the model bound right now" caller to
    /// serve, so there is no sampling branch to get wrong.
    ///
    /// The decision is [`manageability_refusal`], asked with what this manager
    /// has loaded under the normalized name.
    pub async fn assert_extension_manageable(
        &self,
        name: &str,
        admitted: crate::privacy::CallCapability,
    ) -> Result<(), ErrorData> {
        let loaded = {
            let extensions = self.extensions.lock().await;
            // The key `remove_extension` removes under, by the same function:
            // a gate that resolved another key than its executor would be a
            // gate with a bypass (see above).
            let key = loaded_extension_key(&extensions, normalize(name));
            extensions
                .get(&key)
                .map(|extension| extension.config.clone())
        };
        manageability_refusal(name, loaded.as_ref(), admitted).map_or(Ok(()), Err)
    }

    /// Function that gets executed for read_resource tool.
    ///
    /// `admitted` is the capability the `extensionmanager__read_resource` call
    /// was admitted on — see [`Self::assert_extension_reachable`]. `None` from
    /// any entry that is not that tool call.
    pub async fn read_resource_tool(
        &self,
        params: Value,
        admitted: Option<crate::privacy::CallCapability>,
        cancellation_token: CancellationToken,
    ) -> Result<Vec<Content>, ErrorData> {
        let uri = require_str_parameter(&params, "uri")?;

        let extension_name = params.get("extension_name").and_then(|v| v.as_str());

        // If extension name is provided, we can just look it up
        if let Some(ext_name) = extension_name {
            // Gate C's sibling for this branch is `read_resource`'s own guard,
            // reached with the same `admitted` capability rather than a fresh
            // sample — one guard, one decision, no second read.
            let read_result = self
                .read_resource(uri, ext_name, admitted, cancellation_token.clone())
                .await?;

            let mut result = Vec::new();
            for content in read_result.contents {
                if let ResourceContents::TextResourceContents { text, .. } = content {
                    let content_str = format!("{}\n\n{}", uri, text);
                    result.push(Content::text(content_str));
                }
            }
            return Ok(result);
        }

        // If extension name is not provided, we need to search for the resource across all extensions
        // Loop through each extension and try to read the resource, don't raise an error if the resource is not found
        // TODO: do we want to find if a provided uri is in multiple extensions?
        // currently it will return the first match and skip any others

        // Collect extension names first to avoid holding the lock during iteration
        let extension_names: Vec<String> = self.extensions.lock().await.keys().cloned().collect();

        for extension_name in extension_names {
            // Gate C's sibling, INSIDE the loop rather than above it. A single
            // up-front check would fail the whole call for a public model that
            // merely has one private extension installed; here the private
            // server is skipped and the public ones still answer.
            if self
                .assert_extension_reachable(&extension_name, admitted)
                .await
                .is_err()
            {
                continue;
            }
            let read_result = self
                .read_resource(uri, &extension_name, admitted, cancellation_token.clone())
                .await;
            match read_result {
                Ok(read_result) => {
                    let mut result = Vec::new();
                    for content in read_result.contents {
                        if let ResourceContents::TextResourceContents { text, .. } = content {
                            let content_str = format!("{}\n\n{}", uri, text);
                            result.push(Content::text(content_str));
                        }
                    }
                    return Ok(result);
                }
                Err(_) => continue,
            }
        }

        // None of the extensions had the resource so we raise an error.
        //
        // ⚠ **The roster is Gate E's, never the extension map's** (issue #56;
        // 2026-09-10 test drive, finding M6). This branch used to build the list
        // straight from `self.extensions.lock().await.keys()`, so a caller
        // evaluated as PUBLIC — every `POST /agent/call_tool`, which passes
        // `CallCapability::public_enforced()` — was handed the names of the
        // private extensions loaded in that chat, in the one place the loop
        // above had just finished refusing it each of them one at a time. Gate E
        // exists to keep those names out of a public model's sight; a
        // not-found message is not an exemption from it.
        //
        // Filtered rather than dropped, because the list is genuinely useful to
        // a model that has passed Gate E, and `allowed_extension_keys` is the
        // SAME verdict that built the tool list this model is reading from — so
        // it can never name an extension the model was not already shown.
        // `admitted` is threaded, not resampled: this is a tool-call path, and
        // re-reading the provider here is the read-then-read `CallCapability`
        // exists to prevent.
        //
        // Sorted because `extensions` is a `HashMap` whose iteration order is
        // randomised per process, exactly as `cross_affiliation_warnings` and
        // the manager's own enabled listing sort.
        let mut visible = self.allowed_extension_keys(admitted).await;
        visible.sort();
        let error_msg = if visible.is_empty() {
            format!(
                "Resource with uri '{}' not found in any extension this chat can reach.",
                uri
            )
        } else {
            format!(
                "Resource with uri '{}' not found. Here are the available extensions: {}",
                uri,
                visible.join(", ")
            )
        };

        Err(ErrorData::new(
            ErrorCode::RESOURCE_NOT_FOUND,
            error_msg,
            None,
        ))
    }

    /// `admitted` carries the capability a `extensionmanager__read_resource`
    /// tool call was admitted on; the route handler and the apps' sweep, which
    /// are not tool calls, pass `None`.
    pub async fn read_resource(
        &self,
        uri: &str,
        extension_name: &str,
        admitted: Option<crate::privacy::CallCapability>,
        cancellation_token: CancellationToken,
    ) -> Result<rmcp::model::ReadResourceResult, ErrorData> {
        // Gate C's sibling: the name is known, so refuse before any client call.
        self.assert_extension_reachable(extension_name, admitted)
            .await?;

        let client = match self.get_server_client(extension_name).await {
            Some(client) => client,
            None => {
                // Gate E's roster, for the reason the fan-out branch above
                // states at length. This one is narrower and was already
                // covered at the route by #206's `read_resource_failure`, which
                // REPLACES this message rather than forwarding it — but the
                // route is not the only caller, and a message that is safe only
                // because one of its readers throws it away is a leak waiting
                // for a second reader.
                //
                // ⚠ Built on the MISS, not before the lookup. The list used to
                // be composed unconditionally and handed to `ok_or`, which is
                // eager: every successful resource read paid for it. Gate E's
                // verdict costs a `resolve_extension` per installed entry, so
                // moving it here is not tidying — leaving it above would put
                // that walk on the hot path.
                let mut visible = self.allowed_extension_keys(admitted).await;
                visible.sort();
                let error_msg = if visible.is_empty() {
                    format!("Extension '{}' is not loaded in this chat.", extension_name)
                } else {
                    format!(
                        "Extension '{}' not found. Here are the available extensions: {}",
                        extension_name,
                        visible.join(", ")
                    )
                };
                return Err(ErrorData::new(ErrorCode::INVALID_PARAMS, error_msg, None));
            }
        };

        let client_guard = &*client;
        client_guard
            .read_resource(uri, cancellation_token)
            .await
            .map_err(|_| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Could not read resource with uri: {}", uri),
                    None,
                )
            })
    }

    async fn list_resources_from_extension(
        &self,
        extension_name: &str,
        admitted: Option<crate::privacy::CallCapability>,
        cancellation_token: CancellationToken,
    ) -> Result<Vec<Content>, ErrorData> {
        // Gate C's sibling. This is also the guard that keeps `list_resources`'
        // fan-out partial rather than all-or-nothing: the fan-out drives one of
        // these per extension and collects the failures, so a refusal here drops
        // exactly the private extension.
        self.assert_extension_reachable(extension_name, admitted)
            .await?;

        let client = self
            .get_server_client(extension_name)
            .await
            .ok_or_else(|| {
                ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("Extension {} is not valid", extension_name),
                    None,
                )
            })?;

        let client_guard = &*client;
        client_guard
            .list_resources(None, cancellation_token)
            .await
            .map_err(|e| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Unable to list resources for {}, {:?}", extension_name, e),
                    None,
                )
            })
            .map(|lr| {
                // Nothing listed is NOTHING, not one empty string: both callers
                // compose a sentence from an empty result, and a `""` among the
                // fan-out's contents would read as a listing (finding F8).
                if lr.resources.is_empty() {
                    return Vec::new();
                }
                let resource_list = lr
                    .resources
                    .into_iter()
                    .map(|r| format!("{} - {}, uri: ({})", extension_name, r.name, r.uri))
                    .collect::<Vec<String>>()
                    .join("\n");

                vec![Content::text(resource_list)]
            })
    }

    /// `admitted` is the capability the `extensionmanager__list_resources` call
    /// was admitted on — see [`Self::assert_extension_reachable`]. `None` from
    /// any entry that is not that tool call.
    pub async fn list_resources(
        &self,
        params: Value,
        admitted: Option<crate::privacy::CallCapability>,
        cancellation_token: CancellationToken,
    ) -> Result<Vec<Content>, ErrorData> {
        let extension = params.get("extension").and_then(|v| v.as_str());

        match extension {
            Some(extension_name) => {
                // Gate C's sibling at this altitude too. `list_resources_from_extension`
                // guards itself — that is what keeps the fan-out below partial —
                // but the named branch is a distinct entry point, and stating the
                // refusal here means a later refactor that inlines the helper
                // cannot silently drop it.
                self.assert_extension_reachable(extension_name, admitted)
                    .await?;

                // Handle single extension case
                let listed = self
                    .list_resources_from_extension(extension_name, admitted, cancellation_token)
                    .await?;
                if !listed.is_empty() {
                    return Ok(listed);
                }
                // The gate above admitted this name, and it is the caller's own
                // word, so saying it back tells the caller nothing new.
                let supports_resources = self
                    .extensions
                    .lock()
                    .await
                    .get(extension_name)
                    .is_some_and(Extension::supports_resources);
                Ok(vec![Content::text(no_resources_in(
                    extension_name,
                    supports_resources,
                ))])
            }
            None => {
                // Handle all extensions case using FuturesUnordered
                let mut futures = FuturesUnordered::new();

                // The extensions that declare resource support: the ones this
                // fan-out asks, and — by difference — the ones it need not.
                let capable: Vec<String> = self
                    .extensions
                    .lock()
                    .await
                    .iter()
                    .filter(|(_name, ext)| ext.supports_resources())
                    .map(|(name, _ext)| name.clone())
                    .collect();
                for name in capable.iter().cloned() {
                    let token = cancellation_token.clone();
                    futures.push(async move {
                        let listed = self
                            .list_resources_from_extension(&name, admitted, token)
                            .await;
                        (name, listed)
                    });
                }

                let mut all_resources = Vec::new();
                let mut asked = Vec::new();
                let mut failed = Vec::new();
                let mut errors = Vec::new();

                // Process results as they complete
                while let Some((name, result)) = futures.next().await {
                    match result {
                        Ok(content) => {
                            asked.push(name);
                            all_resources.extend(content);
                        }
                        Err(tool_error) => {
                            if !is_privacy_refusal(&tool_error) {
                                failed.push(name);
                            }
                            errors.push(tool_error);
                        }
                    }
                }

                // Gate C declining a private extension is not a failure of this
                // listing — it is the design, and under a public model with one
                // private extension installed it happens on EVERY listing. At
                // ERROR that would put a full refusal in the log each time;
                // `list_prompts`' fan-out already uses `debug!` for the same
                // thing. A server that genuinely could not be listed still
                // reaches ERROR.
                let (refusals, errors): (Vec<_>, Vec<_>) =
                    errors.into_iter().partition(is_privacy_refusal);

                if !refusals.is_empty() {
                    tracing::debug!(
                        skipped = refusals.len(),
                        "skipped extensions this session's model may not reach"
                    );
                }

                if !errors.is_empty() {
                    tracing::error!(
                        errors = ?errors
                            .into_iter()
                            .map(|e| format!("{:?}", e))
                            .collect::<Vec<_>>(),
                        "errors from listing resources"
                    );
                }

                if !all_resources.is_empty() {
                    return Ok(all_resources);
                }
                let unlisted = self
                    .unlisted_resources(&capable, asked, failed, admitted)
                    .await;
                Ok(vec![Content::text(no_resources_listed(&unlisted))])
            }
        }
    }

    /// Who an empty `list_resources` fan-out may name, and how (finding F8,
    /// 2026-09-10 composer QA run). An empty listing used to come back as
    /// `""`, and the model could only report that the tool "returned an empty
    /// string"; every other empty or refusing result explains itself.
    ///
    /// `capable` is every extension that declares resource support; `asked`
    /// and `failed` are the ones the fan-out listed and could not list.
    ///
    /// ⚠ **Every name is filtered through Gate E's roster**, the rule #219 set
    /// for the not-found message in `read_resource_tool`, and for the same
    /// reason: this is composed right after a loop that declined to reach the
    /// private extensions, so naming what the loop consulted — or, worse, what
    /// it skipped — would hand a public caller the private roster Gate E
    /// withholds. A refused extension is never named and never counted.
    /// `admitted` is threaded, never resampled, and names are sorted because
    /// the map's iteration order is randomised per process.
    async fn unlisted_resources(
        &self,
        capable: &[String],
        asked: Vec<String>,
        failed: Vec<String>,
        admitted: Option<crate::privacy::CallCapability>,
    ) -> UnlistedResources {
        let roster = self.allowed_extension_keys(admitted).await;
        let shown = |mut names: Vec<String>| {
            names.retain(|name| roster.contains(name));
            names.sort();
            names
        };
        // What is left of the capable set once the asked and the failed are
        // taken out is what the loop refused. Of that, only the part Gate E
        // shows this caller is named — the cross-affiliation mismatches DR-26
        // lists and marks — and the rest, the private extensions a public
        // caller may not see, vanishes here exactly as it vanished from the
        // tool list.
        let withheld = shown(
            capable
                .iter()
                .filter(|name| !asked.contains(name) && !failed.contains(name))
                .cloned()
                .collect(),
        );
        let offer_none = roster.iter().filter(|name| !capable.contains(name)).count();
        UnlistedResources {
            asked: shown(asked),
            failed: shown(failed),
            withheld,
            offer_none,
        }
    }

    /// The name `dispatch_tool_call` routes: a bare Code Execution tool gets
    /// its prefix, and a name whose prefix is an extension id renamed since
    /// (`gptragent__r`, from a transcript, a skill or a script) gets the
    /// current id (`gptr__r`) when this manager holds the extension under the
    /// current id and nothing under the old one. A chat that holds both keeps
    /// each name meaning its own extension.
    async fn prefixed_tool_name(&self, tool_name: &str) -> String {
        let extensions = self.extensions.lock().await;
        if !tool_name.contains("__")
            && CODE_EXECUTION_UNPREFIXED_TOOLS.contains(&tool_name)
            && extensions.contains_key("code_execution")
        {
            return format!("code_execution__{tool_name}");
        }
        if let Some((old_prefix, tool)) = tool_name.split_once("__") {
            if matches!(old_prefix, "autovisualiser" | "autovisualizer")
                && crate::config::extensions::LEGACY_FIGURE_TOOLS.contains(&tool)
                && loaded_extension_key(&extensions, old_prefix.to_owned()) == "a2ui"
            {
                return format!("a2ui__{tool}");
            }
            let current_prefix = crate::config::extension_renames::current_key(old_prefix);
            if current_prefix != old_prefix
                && extensions.get(current_prefix).is_some_and(|extension| {
                    crate::config::extension_renames::matches_single_machine_install(
                        &extension.config,
                    )
                })
                && crate::config::extension_renames::current_family_proof(current_prefix)
                    .unwrap_or(true)
                && crate::config::extension_renames::rename_touching(current_prefix).is_some_and(
                    |rename| {
                        !extensions
                            .keys()
                            .any(|id| id != current_prefix && rename.contains(id))
                    },
                )
            {
                return crate::config::extension_renames::current_tool_name(tool_name).into_owned();
            }
        }
        tool_name.to_string()
    }

    /// Whether this chat may call the tool at all, before its extension is looked up. Each
    /// refusal is marked with its kind ([`GuardRefusal`]); a fault, such as Crew's own state that
    /// cannot be read, is not a refusal and stays unmarked.
    async fn authorize_requested_tool(
        &self,
        session_id: &str,
        tool_call: &CallToolRequestParams,
    ) -> Result<(String, Arc<crate::crew::CrewManager>)> {
        anyhow::ensure!(
            self.client_tool_allowed(&tool_call.name).await,
            GuardRefusal::guard("Tool unavailable in client-only mode")
        );
        // Some models strip the tool prefix, so auto-add it for known code_execution tools.
        let prefixed_name = self.prefixed_tool_name(tool_call.name.as_ref()).await;
        // J-P03: a preset child's fixed tools. Here because this is the choke
        // point every path shares (the agent loop, `POST /agent/call_tool`, a
        // Code Execution script, the coding-agent bridge), so a tool an
        // extension added in the middle of the run, or one no list offered, is
        // refused whoever names it.
        if let Some(refusal) = self.tool_clamp.get().and_then(|clamp| {
            clamp.refusal_for_extension_call(&prefixed_name, tool_call.arguments.as_ref())
        }) {
            return Err(GuardRefusal::guard(refusal));
        }
        // Crew: a chat a grant restricts calls only its worker tools and the checklist (gate
        // B-1), and a Crew tool a chat is not offered is refused here as well as left off its
        // tool list (AO-12). This is the choke point every path shares: the agent loop,
        // `POST /agent/call_tool`, a Code Execution script and the coding-agent bridge.
        let crew =
            crate::agents::crew_extension::authorize_dispatch(self, session_id, &prefixed_name)
                .await?;
        // Model setup: a `models__` tool this chat is not offered is refused here as well as
        // left off its tool list, by the same rule.
        if let Some(refusal) =
            crate::agents::models_extension::dispatch_refusal(self, session_id, &prefixed_name)
                .await
        {
            return Err(GuardRefusal::guard(refusal));
        }
        // Settings: a `settings__` tool this chat is not offered is refused here as well as
        // left off its tool list, by the same rule (agent-settings S5).
        if let Some(refusal) =
            crate::agents::settings_extension::dispatch_refusal(self, session_id, &prefixed_name)
                .await
        {
            return Err(GuardRefusal::guard(refusal));
        }
        // E-3: a builtin not offered on this computer is refused here as well as left off the
        // tool list, with the same sentence, before any consent card can be raised for it.
        if let Some((refused, words)) = self.builtin_refusal(&prefixed_name).await {
            return Err(GuardRefusal::refusal(words, refused));
        }
        Ok((prefixed_name, crew))
    }

    pub(super) async fn shell_tool_door_owner(&self) -> Option<McpClientBox> {
        let (_, client, config, _, _, _, trusted, _) =
            self.get_client_for_tool("developer__shell").await?;
        (is_bundled_developer(&config, trusted) && config.is_tool_available("shell"))
            .then_some(client)
    }

    /// Dispatch one tool call to the extension that owns it.
    ///
    /// Issue #56: `cap` is the capability this call was ADMITTED on, sampled
    /// once at the entry that admitted it. This function has **no way to
    /// sample** — deliberately. Every barrier downstream (Gate C here, the
    /// built-in `_meta` bit, and the Platform extensions through `McpMeta`)
    /// reads that one value, so they cannot disagree, and none of them can
    /// re-derive a *newer* provider tier from inside the driven future, which is
    /// what would let a Public-admitted call run with Private reach.
    pub async fn dispatch_tool_call(
        &self,
        session_id: &str,
        tool_call: CallToolRequestParams,
        cap: crate::privacy::CallCapability,
        cancellation_token: CancellationToken,
    ) -> Result<ToolCallResult> {
        self.dispatch_tool_call_with_receipts(session_id, tool_call, cap, cancellation_token, false)
            .await
    }

    pub(super) async fn dispatch_tool_call_with_receipts(
        &self,
        session_id: &str,
        tool_call: CallToolRequestParams,
        cap: crate::privacy::CallCapability,
        cancellation_token: CancellationToken,
        collect_receipts: bool,
    ) -> Result<ToolCallResult> {
        let is_renamed = tool_call
            .name
            .split_once("__")
            .is_some_and(|(id, _)| crate::config::extension_renames::rename_touching(id).is_some());
        if !is_renamed {
            return super::agent::boxed_off_frame(|| {
                self.dispatch_resolved_tool_call(
                    session_id,
                    tool_call,
                    cap,
                    cancellation_token,
                    collect_receipts,
                )
            })
            .await;
        }
        let identities = match self
            .context
            .session_manager
            .get_session(session_id, false)
            .await
        {
            Ok(session) => crate::config::extension_renames::approval_identities(
                &session,
                &self.get_extension_configs().await,
            ),
            Err(_) => Vec::new(),
        };
        crate::config::extension_renames::APPROVAL_IDENTITIES
            .scope(
                identities,
                super::agent::boxed_off_frame(|| {
                    self.dispatch_resolved_tool_call(
                        session_id,
                        tool_call,
                        cap,
                        cancellation_token,
                        collect_receipts,
                    )
                }),
            )
            .await
    }

    async fn dispatch_resolved_tool_call(
        &self,
        session_id: &str,
        tool_call: CallToolRequestParams,
        cap: crate::privacy::CallCapability,
        cancellation_token: CancellationToken,
        collect_receipts: bool,
    ) -> Result<ToolCallResult> {
        let mut admitted = self
            .admit_resolved_tool_call(session_id, &tool_call, cap, &cancellation_token)
            .await?;
        // BR-54: on a shared (pooled) client this mints a per-dispatch progress
        // token and returns a receiver that gets ONLY this dispatch's
        // notifications; on an unpooled client it is the legacy broadcast
        // subscription with no token.
        // H6: there is no client-wide lock to wait on any more, so the former
        // `mcp.register_dispatch_wait` span is gone. `register_dispatch()` is
        // still real work (it mints a progress token and installs a routing
        // entry) and keeps its own span.
        let (progress_token, notifications_receiver) =
            register_dispatch_notifications(&admitted.client).await;
        let session_id = session_id.to_string();

        let (meta, diagnostics_enabled) =
            admitted.dispatch_meta(&session_id, cap, progress_token, &tool_call);
        // DR-33, design §2.6. Decided here, at admission, off the same sample.
        let private_content = self.private_content_probe(
            &admitted.client_name,
            &admitted.tool_name,
            admitted.arguments.as_ref(),
            cap,
        );
        let direct_request = admitted.direct_request_owner(&session_id, tool_call.name.as_ref());
        let AdmittedToolCall {
            prefixed_name,
            client,
            client_config,
            trusted_bundled,
            tool_name,
            computer_use,
            computer_permit,
            file_admission,
            arguments,
            figure,
            ..
        } = admitted;
        let slot = self.provider.clone();
        let figure_cancellation = cancellation_token.clone();
        let fut = async move {
            let _file_authority = file_admission;
            tracing::debug!(%tool_name, %session_id, "dispatch_tool_call: calling the tool");
            // H6 (fixed): this used to take a client-wide mutex and hold it
            // across the whole `call_tool` await, so two tool calls on the SAME
            // extension ran back-to-back — `sum(durations)` instead of
            // `max(durations)`. `call_tool` takes `&self` and implementations
            // are internally synchronized, so the guard (and its
            // `mcp.client_lock_wait` span) is gone and calls now overlap.
            // H1: credential material is withheld from what comes back, here,
            // where every path to a model converges. A repeated check of a
            // running job first waits out its interval (`call_paced_tool`).
            let mut result = call_paced_tool(
                (&session_id, &prefixed_name, cap, &slot),
                (&client, &client_config),
                &tool_name,
                arguments.clone(),
                meta,
                cancellation_token,
                computer_permit,
            )
            .await?;
            seal_file_preview_source(&mut result, &client_config, &tool_name);
            seal_figure_preview_source(&mut result, &client_config, &tool_name);
            seal_file_diagnostics(
                &mut result,
                diagnostics_enabled,
                &session_id,
                &prefixed_name,
                arguments.as_ref(),
            );
            // Before the result is returned: a read of private content this
            // process cannot record is one it must not hand over.
            PrivateContentRead::ratchet_probed(private_content, &session_id, &result).await?;
            FigureCall::finish(figure, &mut result, figure_cancellation.is_cancelled()).await;
            let code_execution = trusted_bundled
                && matches!(&client_config, ExtensionConfig::Platform { name, .. } if name == "code_execution");
            super::agent::seal_first_use_receipts(
                &mut result,
                collect_receipts && code_execution,
                (collect_receipts && trusted_bundled).then_some(prefixed_name.as_str()),
            );
            Ok(result)
        };

        let mut call = ToolCallResult {
            result: Box::new(fut.boxed()),
            notification_stream: (!computer_use)
                .then(|| Box::new(ReceiverStream::new(notifications_receiver)) as _),
        };
        if let Some((mode, session_id)) = direct_request {
            call.result = crate::permission::direct_request::carry(
                &session_id,
                tool_call.name.as_ref(),
                mode,
                call.result,
            );
        }
        Ok(call)
    }

    async fn admit_resolved_tool_call(
        &self,
        session_id: &str,
        tool_call: &CallToolRequestParams,
        cap: crate::privacy::CallCapability,
        cancellation_token: &CancellationToken,
    ) -> Result<AdmittedToolCall> {
        let (prefixed_name, crew) = self.authorize_requested_tool(session_id, tool_call).await?;
        // Dispatch tool call based on the prefix naming convention. The client
        // and the config that authorizes it come out of ONE snapshot — see
        // `get_client_for_tool`.
        let (
            client_name,
            client,
            client_config,
            ext_class,
            extension_origin,
            free_text,
            trusted_bundled,
            inprocess,
        ) = self
            .get_client_for_tool(&prefixed_name)
            .await
            .ok_or_else(|| unroutable_tool_error(&prefixed_name, tool_call.name.as_ref()))?;

        // Unconditional: the config was resolved with the client, so there is no
        // "the extension has gone" branch that could skip the check rather than
        // fail it.
        let tool_name = configured_tool_name(
            &prefixed_name,
            tool_call.name.as_ref(),
            &client_name,
            &client_config,
        )?;

        if crew.is_scoped_session(session_id).await {
            anyhow::ensure!(matches!(&client_config, ExtensionConfig::Platform { name, .. } if name == "crew" || name == "todo"),
                GuardRefusal::guard("Crew tools must resolve to the built-in scoped extension, not an external tool with a similar name."));
        }
        let computer_use = matches!(&client_config, ExtensionConfig::Builtin { name, .. } if name == "computercontroller");
        let (computer_permit, browser_permit, can_wait) = self
            .admit_agent_capabilities(
                session_id,
                &client_config,
                &prefixed_name,
                tool_call.arguments.as_ref(),
                cap,
                cancellation_token,
            )
            .await?;

        let scanned = ScannedCall::new(tool_call, free_text);
        self.authorize_dispatch_boundaries(session_id, &client_name, &ext_class, cap, scanned)
            .await
            .map_err(GuardRefusal::mark)?;

        let file_admission = self
            .admit_file_access(
                session_id,
                &prefixed_name,
                &tool_name,
                &client_config,
                tool_call,
                cancellation_token,
            )
            .await
            .map_err(GuardRefusal::mark_file_admission)?;

        // Issue #56, O5's second trigger. See [`Self::ratchet_for_private_extension`],
        // where the rationale lives. This runs before building the dispatch future.
        if cap.enforced() && ext_class.tier.is_private() {
            self.ratchet_for_private_extension(session_id, &client_name, &ext_class)
                .await?;
        }

        let (arguments, figure) = self
            .with_its_figure(session_id, cap, &client_config, &tool_name, tool_call)
            .await?;
        Ok(AdmittedToolCall {
            prefixed_name,
            client_name,
            client,
            client_config,
            extension_origin,
            trusted_bundled,
            inprocess,
            tool_name,
            computer_use,
            computer_permit,
            browser_permit,
            can_wait,
            file_admission,
            arguments,
            figure,
        })
    }

    /// The call's arguments. One that names a figure of this chat also carries what that figure is
    /// (`agents::figure_source`).
    async fn with_its_figure(
        &self,
        session_id: &str,
        cap: crate::privacy::CallCapability,
        config: &ExtensionConfig,
        tool_name: &str,
        tool_call: &CallToolRequestParams,
    ) -> Result<(Option<rmcp::model::JsonObject>, Option<FigureCall>)> {
        let mut arguments = tool_call.arguments.clone();
        let figure = Box::pin(FigureCall::prepare(
            &self.turn_ceilings,
            &self.context.session_manager,
            session_id,
            cap,
            config,
            tool_name,
            &mut arguments,
        ))
        .await?;
        Ok((arguments, figure))
    }

    /// DR-33, design §2.6: whether this call's result may carry private
    /// content, with the store its reader's ratchet writes to. Decided at
    /// admission, off the call's own capability sample.
    fn private_content_probe(
        &self,
        client_name: &str,
        tool_name: &str,
        arguments: Option<&rmcp::model::JsonObject>,
        cap: crate::privacy::CallCapability,
    ) -> Option<(PrivateContentRead, Arc<crate::session::SessionManager>)> {
        PrivateContentRead::for_call(client_name, tool_name, arguments, cap)
            .map(|read| (read, Arc::clone(&self.context.session_manager)))
    }

    async fn authorize_dispatch_boundaries(
        &self,
        session_id: &str,
        client_name: &str,
        ext_class: &crate::privacy::ExtensionClassification,
        cap: crate::privacy::CallCapability,
        scanned: ScannedCall<'_>,
    ) -> Result<()> {
        // Issue #56 Gate C, beside BR-23's SecretGuard block below for the
        // reason that block's own comment states: this is the single choke
        // point every tool call flows through. FOUR production paths converge
        // here and only ONE of them carries a `ToolInspector` — the agent loop
        // (`Agent::dispatch_tool_call`), `POST /agent/call_tool`, the
        // `execute_code` JS bridge (`CodeExecutionClient::dispatch_sub_call`,
        // which re-enters THIS function, not the Agent's) and
        // `Agent::call_prefetch_tool`, which runs BEFORE the turn. A gate
        // written as an inspector would be invisible to three of the four.
        //
        // `ext_class` is read off the RESOLVED RECORD, never off the tool-name
        // string. `normalize()` permits `_`, so extensions keyed `a` and `a__b`
        // both match `a__b__c` by prefix. `get_client_for_tool` settles that
        // with the single longest-key-wins resolver in its body — the SAME one
        // Gate E filters the tool list with, introduced by Task 16 exactly so
        // the two gates cannot disagree about who owns a name. (This comment
        // used to say the routing was a `starts_with` scan of a HashMap in
        // nondeterministic order. That was true, and is what Task 16 fixed.)
        // Re-deriving the tier from the string here would reintroduce the
        // disagreement one layer down, where nothing would catch it; instead it
        // comes out of the same snapshot as the client and the config, so there
        // is no second lookup to drift from the first either.
        //
        // `cap` is a PARAMETER. Gate C does not sample and cannot:
        // `dispatch_tool_call` has no way to read the provider any more. That
        // is what makes this decision, the built-in `_meta` bit and the
        // Platform extensions' capability provably the same decision.
        //
        // `cap.enforced()` is DR-15's master opt-out, read here inside the gate
        // rather than through an `is_enabled()` wrapper — one auditable line
        // rather than an absent gate. It is the SAME predicate in every gate;
        // do not introduce a second, narrower flag for this one.
        if cap.enforced() {
            // DR-33 (design §3.9): the rule is `privacy_refusal`'s, decided on
            // the one sample; only the sentence changes when a decision model
            // made this chat public, because "switch to a private model" is
            // circular for a chat that already runs on one. The words are read
            // off the slot on the refusal path only, where they decide nothing.
            // A lowered sample is Public, so a private extension is exactly the
            // refusal path. Issue #56: a chat switched to a private model while
            // this turn ran is told the new model starts with the next message,
            // decided off the same sample, so the slot's words are not read.
            let lowered_by = if cap.lowered_by_decision()
                && !cap.private_from_next_turn()
                && ext_class.tier.is_private()
            {
                self.provider
                    .lock()
                    .await
                    .as_ref()
                    .and_then(|p| p.decision_lowered_by().cloned())
            } else {
                None
            };
            if let Some(err) = crate::privacy::refusal::privacy_refusal_explained(
                client_name,
                ext_class.tier,
                cap.tier(),
                cap.private_from_next_turn(),
                cap.lowered_by_decision(),
                lowered_by.as_ref(),
            ) {
                return Err(err.into());
            }
        }

        // Issue #56 Tasks 48 and 49, DR-26's THIRD axis. See
        // [`Self::cross_affiliation_denial`], which is where the whole rationale
        // lives; it is a separate function only because the repo's
        // `clippy::too_many_lines` baseline caps this one, and it is still called
        // from ABOVE `let fut = async move`, so it decides at admission.
        if let Some(err) = self
            .cross_affiliation_denial(session_id, client_name, ext_class, cap)
            .await
        {
            return Err(err.into());
        }

        // BR-23: the central secret-redaction boundary — see
        // [`Self::secret_guard_denial`], which is where the whole rationale
        // lives.
        if let Some(err) = self.secret_guard_denial(scanned).await {
            return Err(err.into());
        }

        Ok(())
    }

    async fn admit_file_access(
        &self,
        session_id: &str,
        prefixed_name: &str,
        tool_name: &str,
        config: &ExtensionConfig,
        call: &CallToolRequestParams,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::folder_access::FileAdmission>> {
        // Only the Developer and Files tools ask for folder access. The
        // bundled document tools never do, as on main: their calls are
        // admitted with no card and no grant (docs/security/folder-access.md).
        if !matches!(config, ExtensionConfig::Builtin { name, .. } if name == "developer" || name == "files")
        {
            return Ok(None);
        }
        let (cwd, filesystem) = {
            let binding = self.working_dir.lock().await;
            (binding.directory.clone(), binding.filesystem.clone())
        };
        let arguments = serde_json::Value::Object(call.arguments.clone().unwrap_or_default());
        let Some(plan) = biorouter_mcp::file_access_plan(tool_name, &arguments, &cwd)? else {
            return Ok(None);
        };
        Self::ensure_file_access_permitted(prefixed_name, tool_name, call, &plan, &cwd)
            .map_err(GuardRefusal::mark)?;
        biorouter_mcp::preflight_file_access(&plan, &cwd).map_err(GuardRefusal::mark)?;
        let filesystem = filesystem.ok_or_else(|| {
            crate::folder_access::authorization_required(
                &cwd,
                biorouter_sandbox::AccessMode::Write,
                "The workspace was unavailable when this chat was bound. Select an available folder before retrying.",
            )
        })?;
        let manager = crate::folder_access::FolderAccessManager::global();
        manager.pin_workspace_handle(session_id, &cwd, filesystem);
        let analysis_depth = if tool_name == "analyze" {
            let params: biorouter_mcp::developer::analyze::types::AnalyzeParams =
                serde_json::from_value(arguments)?;
            Some(params.max_depth)
        } else {
            None
        };
        // H-1: in a subagent, a folder card is also shown where a person is
        // watching, and a direct subagent may use its parent's session grants.
        Ok(Some(
            manager
                .admit_in_tree(
                    session_id,
                    prefixed_name,
                    &cwd,
                    &plan,
                    cancel,
                    analysis_depth,
                    &self.context.session_manager,
                )
                .await?,
        ))
    }

    /// Let `tool` read `path` for this chat, as a Developer read of it would be let: the same
    /// refusals, and the same folder card outside the working folder
    /// (`workspace_show_in_panel`, which is a platform tool and so never passes
    /// [`Self::admit_file_access`]).
    pub(crate) async fn admit_panel_path(
        &self,
        session_id: &str,
        tool: &str,
        path: &Path,
        folder: bool,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let (cwd, filesystem) = {
            let binding = self.working_dir.lock().await;
            (binding.directory.clone(), binding.filesystem.clone())
        };
        let plan = biorouter_mcp::FileAccessPlan {
            requests: vec![biorouter_mcp::FileAccessRequest {
                path: path.to_path_buf(),
                access: biorouter_sandbox::AccessMode::Read,
                recursive: folder,
            }],
        };
        let prefixed_name = format!("workspace__{tool}");
        let call = CallToolRequestParams {
            meta: None,
            task: None,
            name: prefixed_name.clone().into(),
            arguments: None,
        };
        Self::ensure_file_access_permitted(&prefixed_name, tool, &call, &plan, &cwd)?;
        let filesystem = filesystem.ok_or_else(|| {
            crate::folder_access::authorization_required(
                &cwd,
                biorouter_sandbox::AccessMode::Read,
                "The workspace was unavailable when this chat was bound. Select an available folder before retrying.",
            )
        })?;
        let manager = crate::folder_access::FolderAccessManager::global();
        manager.pin_workspace_handle(session_id, &cwd, filesystem);
        manager
            .admit(session_id, &prefixed_name, &cwd, &plan, cancel)
            .await?;
        Ok(())
    }

    /// The refusals [`Self::admit_file_access`] makes before any folder card,
    /// in this order: the never-allow preference, managed policy, an explicit
    /// denial of the call, and a denial for a requested directory. Split out
    /// only so that function stays under the `clippy::too_many_lines`
    /// baseline; it is still called before the preflight and before any
    /// folder is admitted.
    fn ensure_file_access_permitted(
        prefixed_name: &str,
        tool_name: &str,
        call: &CallToolRequestParams,
        plan: &biorouter_mcp::FileAccessPlan,
        cwd: &Path,
    ) -> Result<()> {
        Self::ensure_principal_permitted(prefixed_name, tool_name, call)?;
        anyhow::ensure!(
            !crate::permission::ToolPermissionStore::load()?.denies_file_access(
                prefixed_name,
                &plan
                    .requests
                    .iter()
                    .map(|request| request.path.clone())
                    .collect::<Vec<_>>(),
                cwd,
                Config::global()
                    .get_param::<bool>("PERMISSION_SCOPED_GRANTS")
                    .unwrap_or(true),
            ),
            "This file operation was denied for a requested directory"
        );
        Ok(())
    }

    /// Whether the person, or their organization, has forbidden this tool: the never-allow
    /// preference, managed policy and a stored denial of the call. The inspectors ask the same
    /// for a call the model makes; this is for one tool that calls another.
    pub(crate) fn ensure_principal_permitted(
        prefixed_name: &str,
        tool_name: &str,
        call: &CallToolRequestParams,
    ) -> Result<()> {
        let permissions = crate::config::permission::PermissionManager::instance();
        for principal in [
            prefixed_name,
            tool_name,
            prefixed_name.split("__").next().unwrap_or(prefixed_name),
        ] {
            anyhow::ensure!(
                permissions.get_user_permission(principal)
                    != Some(crate::config::permission::PermissionLevel::NeverAllow)
                    && permissions.get_smart_approve_permission(principal)
                        != Some(crate::config::permission::PermissionLevel::NeverAllow),
                "This operation is forbidden by the user's never-allow preference"
            );
        }
        anyhow::ensure!(
            crate::managed::ManagedPolicy::load().permission_for(prefixed_name)
                != Some(crate::managed::ManagedVerdict::Deny),
            "Blocked by your organization's managed policy."
        );
        let mut permission_call = call.clone();
        permission_call.name = prefixed_name.to_owned().into();
        let request = crate::conversation::message::ToolRequest {
            id: String::new(),
            tool_call: Ok(permission_call),
            metadata: None,
            tool_meta: None,
        };
        anyhow::ensure!(
            crate::permission::ToolPermissionStore::load()?.check_permission(&request)
                != Some(false),
            "This operation was explicitly denied"
        );
        Ok(())
    }

    /// Gate C's ratchet: a permitted dispatch into a PRIVATE extension classifies
    /// the session, permanently (issue #56, O5's second trigger).
    ///
    /// Split out of [`Self::dispatch_tool_call`] so that function stays under
    /// `clippy::too_many_lines`, exactly as [`Self::cross_affiliation_denial`] and
    /// [`Self::secret_guard_denial`] were; the caller keeps the `cap.enforced() &&
    /// ext_class.tier.is_private()` condition so the guard stays visible at the
    /// dispatch seam.
    ///
    /// At PERMIT time, not on the tool's result, and that is forced by the shape
    /// of the caller rather than chosen: it returns its `ToolCallResult` BEFORE
    /// the tool has run, and the `async move` there captures owned values only —
    /// it cannot hold `&self`, so there is no `self` at the point the call
    /// succeeds.
    ///
    /// Permit-time is also the right direction. "The model was allowed to ask a
    /// private extension a question" is the disclosure; whether the extension
    /// answered is not the user's protection. Ratcheting on success would leave
    /// a failed OMOP query — which still carried the session's cohort definition
    /// to the connector — unrecorded.
    ///
    /// It is the LAST of the admission checks, below BR-23's scan rather than
    /// above it, because the classification is a permanent ratchet and that same
    /// rationale runs the other way for a call that never left the process: a
    /// SecretGuard denial carried nothing to the connector, so it has nothing to
    /// record.
    ///
    /// The `?` is deliberate and follows Gate B, which also fails its turn when
    /// the ratchet cannot be written: a disclosure this process cannot record is
    /// one it must not perform. A session id with no row is a silent no-op at
    /// the storage layer (0 rows updated), not an error, so this refuses only on
    /// a real store failure.
    ///
    /// `cap.enforced()` — the caller's half of the guard — gates the ratchet as
    /// well as the refusal, and that is AR-7 rather than symmetry for its own
    /// sake. The master opt-out's contract is that with it off *nothing is
    /// impacted*, and a ratchet that keeps firing is an impact — a deferred,
    /// permanent one, since `privacy_tier` is monotone and re-enabling never
    /// revisits a row. The alternative ("a session that queried OMOP is still a
    /// session that queried OMOP") was considered by the design and rejected: it
    /// would silently privatise chats a user believes are unprotected, and the
    /// first they would learn of it is a refusal weeks later. The cost is named
    /// and accepted in AR-7 — a disclosure made while the feature was off is
    /// never reclassified.
    async fn ratchet_for_private_extension(
        &self,
        session_id: &str,
        client_name: &str,
        ext_class: &crate::privacy::ExtensionClassification,
    ) -> Result<()> {
        self.raise_session_privacy(session_id, &format!("mcp:{client_name}"))
            .await?;
        // Issue #56 DR-26 / Task 50 Step 3: "a private chat carries the
        // affiliation of the extensions it touched". BESIDE the tier ratchet
        // and under the same guard, at the same permit-time instant and off
        // the same `ext_class` — a second read of the classification here
        // could disagree with the one the gates above decided on.
        //
        // ⚠ Only `Institutions` contributes. `Any` is a private extension
        // with no institutional constraint, so touching it puts no
        // institution's data in this chat and recording one would warn on a
        // recall nobody needs warned about — the prompt fatigue DR-19
        // rejects.
        if let crate::privacy::ExtensionAffiliation::Institutions(owners) = &ext_class.affiliation {
            for owner in owners {
                self.context
                    .session_manager
                    .record_session_affiliation(session_id, *owner)
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn list_prompts_from_extension(
        &self,
        extension_name: &str,
        cancellation_token: CancellationToken,
    ) -> Result<Vec<Prompt>, ErrorData> {
        // Gate C's sibling: the name is known, so refuse before any client call.
        // Prompt listing is not a tool call — no admitted capability to inherit.
        self.assert_extension_reachable(extension_name, None)
            .await?;

        let client = self
            .get_server_client(extension_name)
            .await
            .ok_or_else(|| {
                ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("Extension {} is not valid", extension_name),
                    None,
                )
            })?;

        let client_guard = &*client;
        client_guard
            .list_prompts(None, cancellation_token)
            .await
            .map_err(|e| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Unable to list prompts for {}, {:?}", extension_name, e),
                    None,
                )
            })
            .map(|lp| lp.prompts)
    }

    pub async fn list_prompts(
        &self,
        cancellation_token: CancellationToken,
    ) -> Result<HashMap<String, Vec<Prompt>>, ErrorData> {
        let mut futures = FuturesUnordered::new();

        let names: Vec<_> = self.extensions.lock().await.keys().cloned().collect();
        for extension_name in names {
            // Gate C's sibling, INSIDE the loop: a private extension is left out
            // of the map and every public one is still listed.
            if self
                .assert_extension_reachable(&extension_name, None)
                .await
                .is_err()
            {
                continue;
            }
            let token = cancellation_token.clone();
            futures.push(async move {
                (
                    extension_name.clone(),
                    self.list_prompts_from_extension(extension_name.as_str(), token)
                        .await,
                )
            });
        }

        let mut all_prompts = HashMap::new();
        let mut errors = Vec::new();

        // Process results as they complete
        while let Some(result) = futures.next().await {
            let (name, prompts) = result;
            match prompts {
                Ok(content) => {
                    all_prompts.insert(name.to_string(), content);
                }
                Err(tool_error) => {
                    errors.push(tool_error);
                }
            }
        }

        if !errors.is_empty() {
            tracing::debug!(
                errors = ?errors
                    .into_iter()
                    .map(|e| format!("{:?}", e))
                    .collect::<Vec<_>>(),
                "errors from listing prompts"
            );
        }

        Ok(all_prompts)
    }

    pub async fn get_prompt(
        &self,
        extension_name: &str,
        name: &str,
        arguments: Value,
        cancellation_token: CancellationToken,
    ) -> Result<GetPromptResult> {
        // Gate C's sibling. An MCP prompt body is server-authored text that
        // lands in the transcript verbatim, so this refuses before the fetch —
        // the refusal carries the extension name and the two tiers and nothing
        // the server wrote. Not a tool call, so nothing to inherit.
        self.assert_extension_reachable(extension_name, None)
            .await?;

        let client = self
            .get_server_client(extension_name)
            .await
            .ok_or_else(|| anyhow::anyhow!("Extension {} not found", extension_name))?;

        let client_guard = &*client;
        client_guard
            .get_prompt(name, arguments, cancellation_token)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get prompt: {}", e))
    }

    /// Issue #56 Gate E, the CATALOGUE surface.
    ///
    /// ⚠ **The contradiction this signature resolves, and which of the two
    /// claims governs.** Two places in this file used to state opposite rules
    /// for the same axis: Gate E's own doc ([`Self::extension_reach`], and
    /// `gate_e_lists_and_marks_a_mismatched_extensions_tools`) says a private
    /// extension is hidden from a public model *because the tool's existence is
    /// the secret*, while Task 15's sibling census excused this function on the
    /// grounds that "it does reveal that a private extension is INSTALLED, which
    /// is an existence leak and explicitly out of scope (DR-7)".
    ///
    /// **The first claim governs, and this function is now filtered.** Three
    /// reasons, in the order they decide it:
    ///
    ///  1. The out-of-scope claim was never a ruling about this surface. DR-7
    ///     rules out the *side channels* — timing, error-shape and latency
    ///     differences by which a determined model could infer that something
    ///     exists. Printing a private connector's name and its marketplace
    ///     description into the model's context is not a side channel; it is the
    ///     disclosure itself, arriving through the front door.
    ///  2. Gate E is load-bearing and hiding is its whole mechanism. If a public
    ///     model may read `ucsfomopagent` and "Natural-language SQL over the
    ///     UCSF OMOP de-identified clinical database" out of a catalogue, then
    ///     withholding that same server's tool names and schemas next door buys
    ///     nothing — and the instruction on this fix is explicit that the two
    ///     surfaces are made to agree by tightening the looser one, never by
    ///     weakening Gate E.
    ///  3. It is the only listing surface still open. `get_extensions_info`
    ///     (the system prompt's capability/extension roster) already filters through
    ///     `allowed_extension_keys`; `get_prefixed_tools` and
    ///     `get_prefixed_tools_excluding` are Gate E proper. Leaving one
    ///     unfiltered listing beside three filtered ones is not a scope
    ///     boundary, it is the gap.
    ///
    /// So: **both halves apply the same privacy verdict as Gate E, then exclude
    /// Biorouter capabilities because this tool manages third-party extensions.**
    /// The "disabled in the config" half is not in `self.extensions` and so
    /// cannot come from that verdict — [`config_disabled_extension_lines`]
    /// applies the same predicate (`privacy_refusal`, under `cap.enforced()`) to
    /// the config entries instead.
    ///
    /// `admitted` is the capability the `search_available_extensions` tool call
    /// was admitted on. Required rather than `Option`, and never sampled here:
    /// the sole caller is that tool call, and a fresh read inside the driven
    /// future is what would let a Public-admitted call read a private
    /// connector's name out of the catalogue after the user switched models
    /// mid-turn. It is also passed straight into [`Self::extension_reach`], so
    /// one capability decides both halves.
    pub async fn search_available_extensions(
        &self,
        admitted: crate::privacy::CallCapability,
    ) -> Result<Vec<Content>, ErrorData> {
        let mut output_parts = vec![];

        // First get disabled extensions from current config; only entries the
        // operator actually persisted with `enabled: false` get the
        // do-not-enable label (#42). Biorouter capabilities are managed on
        // their own settings surface and never enter this extension listing.
        // Entries this caller may not see at all never reach the labelling step.
        // The keys of the LIVE map, taken once. An entry the config enables but
        // this map does not hold is installed-and-detached: `manage_extensions
        // {disable}` never touches the config, so a detach left the extension
        // invisible to this inventory entirely — the model could not learn its
        // name to attach it again.
        let live_keys: std::collections::HashSet<String> =
            self.extensions.lock().await.keys().cloned().collect();
        let (disabled_extensions, detached_extensions) = extension_listing_lines(
            &get_all_extensions(),
            &crate::config::persisted_extension_names(),
            &live_keys,
            admitted,
        );

        // Get currently enabled third-party extensions that can be disabled.
        // Gate E supplies the privacy verdict; the config classification then
        // removes Biorouter capabilities from this manager-specific listing.
        // Sorted because `extensions` is a `HashMap` with per-process-randomised
        // iteration order, exactly as `cross_affiliation_warnings` sorts.
        let allowed = self.extension_reach(Some(admitted)).await.allowed;
        let mut enabled_extensions: Vec<String> = {
            let extensions = self.extensions.lock().await;
            allowed
                .into_iter()
                .filter(|name| {
                    extensions
                        .get(name)
                        .is_some_and(|extension| !extension.config.is_capability())
                })
                .collect()
        };
        enabled_extensions.sort();

        // Build output string
        if !disabled_extensions.is_empty() {
            output_parts.push(format!(
                "Extensions disabled in the config:\n{}\n",
                disabled_extensions.join("\n")
            ));
        }

        if !detached_extensions.is_empty() {
            // ⚠ The hedge is not decoration. The Settings permission editor
            // rebuilds an extension with a remove-then-add, and a session-start
            // spawn can fail — both leave an extension in exactly this state
            // while being unable to attach.
            output_parts.push(format!(
                "Installed but not attached to this chat (attach with manage_extensions; \
                 an attach can still fail if the extension is broken):\n{}\n",
                detached_extensions.join("\n")
            ));
        }

        if disabled_extensions.is_empty() && detached_extensions.is_empty() {
            // The old copy said "No extensions available to enable", which was
            // false on two counts: it ignored the detached bucket, and it is
            // no longer true in general now that the marketplace can supply one.
            output_parts.push(
                "No installed extensions are currently detached or disabled; use \
                 search_marketplace_extensions to find one to install.\n"
                    .to_string(),
            );
        }

        if !enabled_extensions.is_empty() {
            output_parts.push(format!(
                "\n\nExtensions available to disable:\n{}\n",
                enabled_extensions
                    .iter()
                    .map(|name| format!("- {}", name))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        } else {
            output_parts.push("No extensions that can be disabled.\n".to_string());
        }

        Ok(vec![Content::text(output_parts.join("\n"))])
    }

    async fn get_server_client(&self, name: impl Into<String>) -> Option<McpClientBox> {
        self.extensions
            .lock()
            .await
            .get(&name.into())
            .map(|ext| ext.get_client())
    }

    /// The whole block, as one string: [`Self::collect_moim_sections_at`]
    /// rendered by [`crate::agents::moim::render_full_block`], for a test that
    /// reads the block and runs no turn.
    #[cfg(test)]
    pub(crate) async fn collect_moim(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        cancel: Option<&tokio_util::sync::CancellationToken>,
    ) -> Option<String> {
        let sections = self
            .collect_moim_sections_at(
                session_id,
                working_dir,
                crate::privacy::CallCapability::for_test_restricted(),
                cancel,
                chrono::Local::now(),
            )
            .await?;
        Some(crate::agents::moim::render_full_block(&sections))
    }

    /// The per-turn context as keyed parts, in the order a full block shows
    /// them: the clock, the working directory (or a Crew chat's scope line),
    /// the workspace map, each platform extension's part, then the side panel's
    /// two. `now` is the clock to state, so a test can let time pass.
    ///
    /// `cap` is the turn's capability, sampled once by the agent loop
    /// (`Agent::call_capability`): nothing here samples again. `cancel` is the
    /// turn's cancellation token, so a `Stop` is honoured while the workspace
    /// map's directory walk or the panel's window is still outstanding.
    pub async fn collect_moim_sections_at(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        cap: crate::privacy::CallCapability,
        cancel: Option<&tokio_util::sync::CancellationToken>,
        now: chrono::DateTime<chrono::Local>,
    ) -> Option<Vec<crate::agents::moim::MoimSection>> {
        use crate::agents::moim::{self, MoimSection};
        // Use minute-level granularity to prevent conversation changes every second
        let timestamp = now.format("%Y-%m-%d %H:%M:00").to_string();
        let clock = MoimSection::new(moim::CLOCK_KEY, format!("It is currently {timestamp}"));
        let crew = match crate::crew::manager() {
            Ok(crew) => crew,
            Err(error) => {
                tracing::warn!(
                    "Context withheld because Crew scope could not be verified: {error}"
                );
                return None;
            }
        };
        if crew.is_scoped_session(session_id).await {
            // A newly granted ordinary chat can retain local platform clients.
            // None of their workspace context is part of its remote grant. Where its remote
            // paths lead depends on the grant's level (design OW-6).
            let scope = crew.moim_scope_line(session_id).await;
            return Some(vec![clock, MoimSection::new(moim::SCOPE_KEY, scope)]);
        }
        let mut sections = vec![
            clock,
            MoimSection::new(
                moim::CWD_KEY,
                format!("Working directory: {}", working_dir.display()),
            ),
        ];

        // BR-1: give the model a bounded, gitignore-aware map of the workspace so
        // it doesn't rediscover project structure from scratch every session. The
        // map is cached and token-capped inside `workspace_summary`.
        if let Some(map) =
            crate::agents::workspace_summary::workspace_summary(working_dir, cancel).await
        {
            sections.push(MoimSection::new(moim::WORKSPACE_MAP_KEY, map));
        }

        sections.extend(self.platform_moim_sections(session_id, cap, cancel).await);
        Some(sections)
    }

    /// Every platform extension's keyed per-turn parts, in the extension map's
    /// order, with the side panel's two after all of them.
    ///
    /// Each client is asked with the entry this chat holds
    /// ([`McpClientTrait::get_moim_sections`]), so a part that belongs to a tool
    /// the entry does not grant is left out by the extension that owns it. This
    /// replaced a gate here that compared the map key with
    /// `workspace_extension::EXTENSION_NAME`: the map is keyed by
    /// `normalize(config.key())`, which lowercases, so `"workspace"` never
    /// equalled `"Workspace"` and the gate never applied.
    async fn platform_moim_sections(
        &self,
        session_id: &str,
        cap: crate::privacy::CallCapability,
        cancel: Option<&CancellationToken>,
    ) -> Vec<crate::agents::moim::MoimSection> {
        use crate::agents::moim;
        let platform_clients: Vec<(String, ExtensionConfig, McpClientBox)> = {
            let extensions = self.extensions.lock().await;
            extensions
                .iter()
                .filter_map(|(name, extension)| {
                    if let ExtensionConfig::Platform { .. } = &extension.config {
                        Some((
                            name.clone(),
                            extension.config.clone(),
                            extension.get_client(),
                        ))
                    } else {
                        None
                    }
                })
                .collect()
        };

        let mut parts = Vec::new();
        for (name, config, client) in platform_clients {
            for section in client
                .get_moim_sections(&name, session_id, &config, cap, cancel)
                .await
            {
                tracing::debug!(
                    "MOIM {} from {}: {} chars",
                    section.key,
                    name,
                    section.text.len()
                );
                parts.push(section);
            }
        }
        // Stable, so the rest keep the map's order.
        parts.sort_by_key(|section| match section.key.as_str() {
            moim::PANEL_TABS_KEY => 1,
            moim::PANEL_TEXT_KEY => 2,
            _ => 0,
        });
        parts
    }
}

/// Label appended to every **operator**-disabled entry in
/// `search_available_extensions` output (#42): these extensions were turned
/// off by the operator, so the model must not treat the listing as an
/// invitation to enable them on its own (`manage_extensions` refuses anyway —
/// see `extension_manager_extension::check_enable_allowed`).
pub(crate) const CONFIG_DISABLED_LABEL: &str = "(disabled by user; do not enable without asking)";

/// One listing line per config-disabled extension. Only entries the operator
/// actually wrote into the config file (`persisted`, keyed by
/// `config.name()`) carry [`CONFIG_DISABLED_LABEL`]. Builtin and platform
/// capabilities are excluded before labeling. Pure so the behavior is
/// unit-testable without a global config.
///
/// ⚠ **Issue #56 Gate E: an entry `cap` may not see is dropped before it is
/// ever labelled.** This half of `search_available_extensions` reads the config
/// rather than `self.extensions`, so [`ExtensionManager::extension_reach`] —
/// which iterates installed extensions — cannot decide it. The predicate is
/// therefore restated here, and it is restated *exactly*: `privacy_refusal`
/// under `cap.enforced()`, which is the same pair `extension_reach` applies and
/// the same pair Gate C dispatches on. Anything else here would be a fourth
/// rule about one question.
///
/// The classification is resolved with `Some(config)` for the reason Task 43
/// landed: a private extension renamed by hand in `config.yaml` reads Public by
/// name alone, and only its `--directory` argument still points at the install.
/// Passing the config can raise the answer, never lower it.
/// The config-disabled bucket alone, for the tests and callers that only ever
/// cared about that half.
#[cfg(test)]
fn config_disabled_extension_lines(
    entries: &[crate::config::ExtensionEntry],
    persisted: &std::collections::HashSet<String>,
    cap: crate::privacy::CallCapability,
) -> Vec<String> {
    extension_listing_lines(entries, persisted, &std::collections::HashSet::new(), cap).0
}

/// The two buckets `search_available_extensions` offers the model, from ONE
/// visibility chain.
///
/// Splitting them meant the detached bucket could have been built straight off
/// `get_all_extensions()`. It is not, and that is the point of the shared
/// chain: the capability exclusion and the `privacy_refusal`-under-`enforced`
/// predicate below are Gate E's verdict for this surface, and a second listing
/// that skipped them would be a fresh privacy leak in a cleanup commit.
///
/// ⚠ **The label is parameterised, not shared.** `CONFIG_DISABLED_LABEL` says
/// the operator switched this off deliberately and the model should ask before
/// enabling it. Stamping that on the *detached* bucket would tell the model not
/// to do the one thing that bucket exists to invite — a detached extension is
/// installed and enabled in the config, and simply is not attached to this
/// chat.
fn extension_listing_lines(
    entries: &[crate::config::ExtensionEntry],
    persisted: &std::collections::HashSet<String>,
    live_keys: &std::collections::HashSet<String>,
    cap: crate::privacy::CallCapability,
) -> (Vec<String>, Vec<String>) {
    let visible: Vec<&crate::config::ExtensionEntry> = entries
        .iter()
        .filter(|extension| !extension.config.is_capability())
        .filter(|extension| {
            if !cap.enforced() {
                // DR-15's master opt-out, read off the capability rather than
                // the process global so this cannot observe a different instant
                // from the tier beside it.
                return true;
            }
            let name = extension.config.name();
            let class = crate::privacy::resolve_extension(&name, Some(&extension.config));
            crate::privacy::refusal::privacy_refusal(&name, class.tier, cap.tier()).is_none()
        })
        .collect();

    let describe = |extension: &crate::config::ExtensionEntry| -> String {
        let config = &extension.config;
        let description = match config {
            ExtensionConfig::Builtin {
                description,
                display_name,
                ..
            } => {
                if description.is_empty() {
                    display_name.as_deref().unwrap_or("Built-in extension")
                } else {
                    description
                }
            }
            ExtensionConfig::Sse { .. } => "SSE extension (unsupported)",
            ExtensionConfig::Platform { description, .. }
            | ExtensionConfig::StreamableHttp { description, .. }
            | ExtensionConfig::Stdio { description, .. }
            | ExtensionConfig::Frontend { description, .. }
            | ExtensionConfig::InlinePython { description, .. } => description,
        };
        format!("- {} - {}", config.name(), description)
    };

    let disabled = visible
        .iter()
        .filter(|extension| !extension.enabled)
        .map(|extension| {
            let line = describe(extension);
            if persisted.contains(&extension.config.name()) {
                format!("{line} {CONFIG_DISABLED_LABEL}")
            } else {
                line
            }
        })
        .collect();

    // ⚠ `normalize(&config.key())` and nothing else. That is exactly what
    // `add_extension_with_origin` keys the live map by; `config::name_to_key`
    // is a DIFFERENT reduction, and comparing against it would report every
    // extension whose name carries whitespace or punctuation as permanently
    // detached.
    let detached = visible
        .iter()
        .filter(|extension| extension.enabled)
        .filter(|extension| !live_keys.contains(&normalize(&extension.config.key())))
        .map(|extension| describe(extension))
        .collect();

    (disabled, detached)
}

#[cfg(test)]
mod tests {

    #[tokio::test]
    async fn issue522_real_todo_update_dispatch_accepts_a_prose_path_mention() {
        let (dir, em, _sm, id) = manager_with_a_session().await;
        let em = Arc::new(em);
        em.set_working_dir(dir.path().to_path_buf()).await;
        em.add_extension(ExtensionConfig::Platform {
            name: "todo".into(),
            description: "Todo".into(),
            bundled: Some(true),
            available_tools: Vec::new(),
        })
        .await
        .unwrap();
        let cap = crate::privacy::CallCapability::for_test_restricted();
        let write = em
            .dispatch_tool_call(
                &id,
                CallToolRequestParams {
                    task: None,
                    name: "todo__todo_write".into(),
                    arguments: Some(object!({"content": "- [ ] prepare local prerequisites"})),
                    meta: None,
                },
                cap,
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .result
            .await
            .unwrap();
        assert_ne!(write.is_error, Some(true));
        let result = em
            .dispatch_tool_call(
                &id,
                CallToolRequestParams {
                    task: None,
                    name: "todo__todo_update".into(),
                    arguments: Some(
                        object!({"id": "1", "text": "configuration/.env copy still needs the user"}),
                    ),
                    meta: None,
                },
                cap,
                CancellationToken::new(),
            )
            .await
            .expect("prose is not a file access")
            .result
            .await
            .unwrap();
        assert_ne!(result.is_error, Some(true));
        assert!(result
            .content
            .iter()
            .filter_map(|part| part.as_text())
            .any(|part| part.text.contains("configuration/.env")));
    }

    include!("computer_use_nested_tests.rs");
    use super::*;
    use rmcp::model::CallToolResult;
    use rmcp::model::{InitializeResult, JsonObject};
    use rmcp::{object, ServiceError as Error};

    /// #538: a developer roster that lists `shell` without `shell_status` is flagged at load,
    /// and nothing else is: an empty roster grants every tool, and another extension's
    /// `shell` is not the developer's.
    #[test]
    fn a_shell_only_developer_roster_is_flagged() {
        let builtin = |name: &str, tools: &[&str]| ExtensionConfig::Builtin {
            name: name.to_string(),
            description: String::new(),
            display_name: None,
            timeout: None,
            bundled: Some(true),
            available_tools: tools.iter().map(|t| t.to_string()).collect(),
        };
        assert!(grants_shell_without_job_tools(&builtin(
            "developer",
            &["shell"]
        )));
        assert!(grants_shell_without_job_tools(&builtin(
            "Developer",
            &["shell", "shell_kill", "text_editor"]
        )));
        assert!(!grants_shell_without_job_tools(&builtin("developer", &[])));
        assert!(!grants_shell_without_job_tools(&builtin(
            "developer",
            &["shell", "shell_status", "shell_kill"]
        )));
        assert!(!grants_shell_without_job_tools(&builtin(
            "developer",
            &["text_editor"]
        )));
        assert!(!grants_shell_without_job_tools(&builtin(
            "memory",
            &["shell"]
        )));
        assert!(!grants_shell_without_job_tools(
            &ExtensionConfig::Platform {
                name: "developer".into(),
                description: String::new(),
                bundled: Some(true),
                available_tools: vec!["shell".into()],
            }
        ));
    }

    /// Phase C, F-6: a private knowledge base refused in a turn whose chat was switched to a
    /// private model, or made public by a decision model, says why; every other error, and
    /// the refusal with no words to give, is untouched. W2-A: a bridged coding-agent turn's
    /// capability predates the switch, so the slot, now holding a private model, decides.
    #[tokio::test]
    async fn a_kb_refusal_takes_the_words_this_call_can_give() {
        use crate::privacy::{CallCapability, ProviderTier};
        let refusal = ErrorData::new(
            ErrorCode::INVALID_REQUEST,
            biorouter_mcp::knowledge::tier::KB_PRIVATE_REFUSAL,
            None,
        );
        let slot_at = |tier| -> SharedProvider { Arc::new(Mutex::new(Some(provider_at(tier)))) };
        let public_slot = slot_at(ProviderTier::Public);
        let private_slot = slot_at(ProviderTier::Private);
        let public = CallCapability::for_test(ProviderTier::Public, true);

        // A turn's own call, sampled after the switch.
        let switched = CallCapability::for_test(ProviderTier::Private, true).no_wider_than(public);
        assert!(switched.private_from_next_turn());
        let explained = explain_kb_refusal(refusal.clone(), switched, &public_slot).await;
        assert!(explained
            .message
            .contains("takes effect from the next message"));
        assert_eq!(explained.code, refusal.code);

        // A bridged turn: its capability is the public one its grant was issued with.
        let bridged = explain_kb_refusal(refusal.clone(), public, &private_slot).await;
        assert!(
            bridged
                .message
                .contains("takes effect from the next message"),
            "{}",
            bridged.message
        );

        let lowered = CallCapability::for_test_lowered_by_decision(true);
        assert!(explain_kb_refusal(refusal.clone(), lowered, &public_slot)
            .await
            .message
            .contains("public decision model"));

        assert_eq!(
            explain_kb_refusal(refusal.clone(), public, &public_slot).await,
            refusal
        );
        let other = ErrorData::new(ErrorCode::INTERNAL_ERROR, "the base is busy", None);
        assert_eq!(
            explain_kb_refusal(other.clone(), public, &private_slot).await,
            other
        );
    }

    use rmcp::model::ListPromptsResult;
    use rmcp::model::ListResourcesResult;
    use rmcp::model::ListToolsResult;
    use rmcp::model::ReadResourceResult;
    use rmcp::model::ServerNotification;

    use tokio::sync::mpsc;

    /// The delegation gate's condition 5 asks whether the user gave this chat
    /// at least one real capability. `decisions` is default-on and loads as
    /// Explicit, so if it counted, every chat would satisfy condition 5 by
    /// itself and delegation would be on wherever the mode allows it.
    #[tokio::test]
    async fn the_default_on_decisions_extension_never_opens_the_delegation_gate_by_itself() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        let platform = |name: &str| ExtensionConfig::Platform {
            name: name.to_string(),
            description: String::new(),
            bundled: Some(true),
            available_tools: Vec::new(),
        };
        manager
            .add_extension(platform(crate::agents::decisions_extension::EXTENSION_NAME))
            .await
            .unwrap();
        assert!(
            manager
                .is_extension_enabled(crate::agents::decisions_extension::EXTENSION_NAME)
                .await
        );
        assert!(
            !manager.has_non_injected_extensions().await,
            "decisions alone must not count as a capability the user granted"
        );

        manager.add_extension(platform("todo")).await.unwrap();
        assert!(
            manager.has_non_injected_extensions().await,
            "an ordinary extension still counts"
        );
    }

    /// The Dictionary capability is on by default (owner, 2026-11-19) and loads as
    /// Explicit, so like `decisions` it must not satisfy condition 5 by itself. Its tools
    /// reach only a person's own chat, never a subagent, so it is no capability a delegated
    /// child could use either.
    #[tokio::test]
    async fn the_default_on_dictionary_capability_never_opens_the_delegation_gate_by_itself() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        let platform = |name: &str| ExtensionConfig::Platform {
            name: name.to_string(),
            description: String::new(),
            bundled: Some(true),
            available_tools: Vec::new(),
        };
        let dictionary = crate::agents::dictionary_extension::EXTENSION_NAME;
        manager.add_extension(platform(dictionary)).await.unwrap();
        assert!(manager.is_extension_enabled(dictionary).await);
        assert!(
            !manager.has_non_injected_extensions().await,
            "the Dictionary alone must not count as a capability the user granted"
        );

        manager.add_extension(platform("todo")).await.unwrap();
        assert!(
            manager.has_non_injected_extensions().await,
            "an ordinary extension still counts"
        );
    }

    /// Model setup and Settings act for the person and reach only their own chat, so neither
    /// opens the delegation gate by itself, alone or together; an ordinary extension beside
    /// them still does.
    #[tokio::test]
    async fn model_setup_and_settings_never_open_the_delegation_gate_by_themselves() {
        use crate::agents::person_tools::{test_clients, PERSON_ONLY};
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        for capability in PERSON_ONLY {
            let name = capability.extension_key();
            manager
                .add_extension(test_clients::own_client(capability))
                .await
                .unwrap();
            assert!(manager.is_extension_enabled(name).await, "{name}");
            assert!(
                !manager.has_non_injected_extensions().await,
                "{name} must not count as a capability the user granted"
            );
        }

        manager
            .add_extension(ExtensionConfig::Platform {
                name: "todo".to_string(),
                description: String::new(),
                bundled: Some(true),
                available_tools: Vec::new(),
            })
            .await
            .unwrap();
        assert!(
            manager.has_non_injected_extensions().await,
            "an ordinary extension still counts"
        );
    }

    /// By identity: an extension of the person's own keyed `models` or `settings` is an
    /// ordinary extension, and opens the gate by itself as any other does.
    #[tokio::test]
    async fn a_persons_own_extension_keyed_models_or_settings_opens_the_delegation_gate() {
        use crate::agents::person_tools::{test_clients, PERSON_ONLY};
        for capability in PERSON_ONLY {
            let root = tempfile::tempdir().unwrap();
            let manager = ExtensionManager::new_without_provider(root.path().to_path_buf());
            test_clients::load(&manager, capability, test_clients::persons_own(capability)).await;
            assert!(
                manager.has_non_injected_extensions().await,
                "the person's own {} must count",
                capability.extension_key()
            );
        }
    }

    /// BB-09: the Biorouter Browser is on by default in every chat, so it must not open the
    /// delegation gate by itself, as `decisions` must not.
    #[tokio::test]
    async fn the_default_on_browser_never_opens_the_delegation_gate_by_itself() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        manager
            .add_extension(ExtensionConfig::Platform {
                name: crate::agents::browser_extension::EXTENSION_NAME.to_string(),
                description: String::new(),
                bundled: Some(true),
                available_tools: Vec::new(),
            })
            .await
            .unwrap();
        assert!(
            manager
                .is_extension_enabled(crate::security::browser_use::EXTENSION_KEY)
                .await
        );
        assert!(!manager.has_non_injected_extensions().await);
    }

    /// BB-16: the subagent refusal fails closed. A chat whose row cannot be read could be a
    /// subagent, so no grant is asked for and nothing reaches the window. The read failed, so a
    /// script's record says that and not that a rule refused the call.
    #[tokio::test]
    #[serial_test::serial(workspace_services)]
    async fn a_browser_call_from_a_chat_that_cannot_be_found_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        let config = ExtensionConfig::Platform {
            name: crate::agents::browser_extension::EXTENSION_NAME.to_string(),
            description: String::new(),
            bundled: Some(true),
            available_tools: Vec::new(),
        };
        crate::agents::browser_extension::set_available_for_tests(Some(true));
        let refused = manager
            .admit_browser(
                "no-such-chat",
                &config,
                "browser__browser_snapshot",
                None,
                crate::privacy::CallCapability::for_test_restricted(),
                &CancellationToken::new(),
            )
            .await;
        crate::agents::browser_extension::set_available_for_tests(None);
        let error = refused.expect_err("refused");
        assert_eq!(
            error.to_string(),
            crate::agents::browser_extension::UNKNOWN_CHAT_REFUSAL,
        );
        assert_eq!(GuardRefusal::refused(&error), None);
        assert_eq!(GuardRefusal::reason(&error), None);
    }

    /// A desktop host on which no window holds any chat, answering `browser_route_refusal`
    /// with its refusal; everything else is `NullServices`. Installing it refuses the Biorouter
    /// Browser and Biorouter Copilot alike, so a test that does holds both
    /// `serial(workspace_services)` and Copilot's `test_serial`.
    struct OffScreenHost(crate::workspace_services::BrowserChannelError);

    #[async_trait::async_trait]
    impl crate::workspace_services::WorkspaceServices for OffScreenHost {
        fn gui_attached(&self) -> bool {
            true
        }
        fn layout_snapshot(&self) -> Option<serde_json::Value> {
            None
        }
        fn is_turn_active(&self, session_id: &str) -> bool {
            crate::workspace_services::NullServices.is_turn_active(session_id)
        }
        fn cancel_turn(&self, session_id: &str) -> Option<String> {
            crate::workspace_services::NullServices.cancel_turn(session_id)
        }
        fn begin_turn(
            &self,
            session_id: &str,
            cancel: CancellationToken,
        ) -> Result<Box<dyn crate::workspace_services::WorkspaceTurnLease>, String> {
            crate::workspace_services::NullServices.begin_turn(session_id, cancel)
        }
        async fn stop_agent(&self, session_id: &str) -> Result<(), String> {
            crate::workspace_services::NullServices
                .stop_agent(session_id)
                .await
        }
        async fn start_detached_turn(
            &self,
            session_id: &str,
            message: crate::conversation::message::Message,
            reach: crate::workspace_services::DetachedTurnReach,
        ) -> Result<String, String> {
            crate::workspace_services::NullServices
                .start_detached_turn(session_id, message, reach)
                .await
        }
        async fn start_session(
            &self,
            working_dir: std::path::PathBuf,
            extensions: Option<Vec<String>>,
            knowledge_bases: Vec<String>,
            primary: crate::workspace_services::KbPrimaryChoice,
        ) -> Result<String, String> {
            crate::workspace_services::NullServices
                .start_session(working_dir, extensions, knowledge_bases, primary)
                .await
        }
        fn set_knowledge_bases(
            &self,
            session_id: &str,
            kbs: &[String],
            primary: crate::workspace_services::KbPrimaryChoice,
        ) -> Result<crate::workspace_services::KbSelectionView, String> {
            crate::workspace_services::NullServices.set_knowledge_bases(session_id, kbs, primary)
        }
        fn knowledge_selection(
            &self,
            session_id: &str,
        ) -> crate::workspace_services::KbSelectionView {
            crate::workspace_services::NullServices.knowledge_selection(session_id)
        }
        async fn gui_command(
            &self,
            frame: serde_json::Value,
            wait_result: bool,
        ) -> Result<serde_json::Value, String> {
            crate::workspace_services::NullServices
                .gui_command(frame, wait_result)
                .await
        }
        fn browser_route_refusal(
            &self,
            _session_id: &str,
        ) -> Option<crate::workspace_services::BrowserChannelError> {
            Some(self.0.clone())
        }
    }

    /// BB-10 and BB-17: a chat no window holds (one driven by `biorouter session send` or
    /// `workspace_send_prompt`) is refused at once with the operation's own sentence, and no
    /// consent card is asked for. Before, it parked for the whole 900 s approval wait for a
    /// card only a window holding the chat would show, then was stopped. The control half
    /// shows the wait itself is unchanged where the host cannot tell.
    #[tokio::test]
    #[serial_test::serial(workspace_services)]
    async fn a_browser_call_from_a_chat_no_window_holds_is_refused_before_the_consent_wait() {
        use crate::privacy::ProviderTier;
        use crate::providers::base::{Provider, ProviderMetadata, ProviderUsage};
        use crate::security::browser_use::BrowserGrant;
        use crate::workspace_services::{BrowserChannelError, NullServices};

        // The host below refuses Copilot too, so no Copilot test may run beside it.
        let _copilot = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        struct Overrides;
        impl Drop for Overrides {
            fn drop(&mut self) {
                crate::workspace_services::clear_test_override();
                crate::agents::browser_extension::set_available_for_tests(None);
            }
        }

        struct Model;
        #[async_trait::async_trait]
        impl Provider for Model {
            fn metadata() -> ProviderMetadata {
                ProviderMetadata::empty()
            }
            fn get_name(&self) -> &str {
                "browser-route-test"
            }
            fn get_model_config(&self) -> crate::model::ModelConfig {
                crate::model::ModelConfig::new_or_fail("m1")
            }
            fn tier(&self) -> ProviderTier {
                ProviderTier::Public
            }
            async fn complete_with_model(
                &self,
                _: &crate::model::ModelConfig,
                _: &str,
                _: &[crate::conversation::message::Message],
                _: &[rmcp::model::Tool],
            ) -> Result<
                (crate::conversation::message::Message, ProviderUsage),
                crate::providers::errors::ProviderError,
            > {
                unreachable!()
            }
        }

        let root = tempfile::tempdir().unwrap();
        let sessions = Arc::new(crate::session::SessionManager::new(
            root.path().to_path_buf(),
        ));
        let manager = Arc::new(ExtensionManager::new(
            Arc::new(tokio::sync::Mutex::new(Some(
                Arc::new(Model) as Arc<dyn Provider>
            ))),
            Arc::clone(&sessions),
        ));
        let session = sessions
            .create_session(
                root.path().to_path_buf(),
                "browser off screen".into(),
                crate::session::session_manager::SessionType::User,
            )
            .await
            .unwrap()
            .id;
        let config = ExtensionConfig::Platform {
            name: crate::agents::browser_extension::EXTENSION_NAME.to_string(),
            description: String::new(),
            bundled: Some(true),
            available_tools: Vec::new(),
        };
        let cap = crate::privacy::CallCapability::for_test_restricted();
        let cancel = CancellationToken::new();
        crate::agents::browser_extension::set_available_for_tests(Some(true));
        crate::workspace_services::set_for_tests(Some(Arc::new(OffScreenHost(
            BrowserChannelError::ChatNotOnScreen,
        ))));
        let _overrides = Overrides;
        // A request is running and bound to this model, as at the start of a turn, so without
        // the check the call would park for the card.
        let _task = manager.browser_use.task_guard();
        manager.bind_browser_use_task(&session).await.unwrap();

        let refused = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            manager.admit_browser(
                &session,
                &config,
                "browser__browser_fill",
                None,
                cap,
                &cancel,
            ),
        )
        .await
        .expect("refused at once, not parked for the consent card");
        let error = refused.expect_err("refused");
        assert_eq!(
            error.to_string(),
            BrowserChannelError::ChatNotOnScreen.to_string()
        );
        assert_eq!(GuardRefusal::refused(&error), Some(InnerRefusal::Guard));
        let act = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            manager.browser_act_permit(&session, &cancel),
        )
        .await
        .expect("the act grant is not waited for either");
        assert!(act.is_err(), "no act permit for a chat no window holds");
        let status = manager.browser_use_status(&session).await.unwrap();
        assert_eq!(status.requested, None, "no consent card was asked for");
        assert_eq!(status.state, "idle");

        // Control: a host that cannot tell keeps today's wait, so the check was the cause.
        crate::workspace_services::set_for_tests(Some(Arc::new(NullServices)));
        // Reading asks nothing here: whether a page may be read is the person's answer in the
        // window, per site.
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            manager.admit_browser(
                &session,
                &config,
                "browser__browser_snapshot",
                None,
                cap,
                &cancel,
            ),
        )
        .await
        .expect("a reading call never waits for a card")
        .expect("and is admitted");
        let status = manager.browser_use_status(&session).await.unwrap();
        assert_eq!(status.requested, None);
        let parked = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            manager.admit_browser(
                &session,
                &config,
                "browser__browser_fill",
                None,
                cap,
                &cancel,
            ),
        )
        .await;
        assert!(parked.is_err(), "the consent wait is unchanged elsewhere");
        let status = manager.browser_use_status(&session).await.unwrap();
        assert_eq!(status.requested, Some(BrowserGrant::Act));
    }

    /// BB-09 and BB-18: the `browser` key and the `browser__browser_*` names belong to the
    /// built-in browser. A custom extension cannot load under the key, and a third party that
    /// answered to those names is refused at dispatch, before any grant is asked for.
    #[tokio::test]
    async fn external_servers_cannot_impersonate_the_browser_namespace() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        for name in ["browser", "Browser", "BROWSER"] {
            let config = ExtensionConfig::stdio(name, "must-not-launch", "untrusted", 30_u64);
            let error = manager
                .add_extension(config)
                .await
                .expect_err("the browser key is reserved");
            assert!(error.to_string().contains("reserved"), "{error}");
        }
        manager
            .add_mock_third_party_extension("browser", Arc::new(MockClient {}))
            .await;
        for tool in ["browser_click", "browser_open", "browser_anything"] {
            let result = manager
                .dispatch_tool_call(
                    "chat",
                    CallToolRequestParams {
                        name: format!("browser__{tool}").into(),
                        arguments: None,
                        meta: None,
                        task: None,
                    },
                    crate::privacy::CallCapability::for_test_restricted(),
                    CancellationToken::new(),
                )
                .await;
            let error = result.err().expect("refused");
            assert!(error.to_string().contains("reserved"), "{error}");
            assert_eq!(GuardRefusal::refused(&error), Some(InnerRefusal::Guard));
        }
    }

    #[tokio::test]
    async fn external_servers_cannot_impersonate_the_computer_use_approval_namespace() {
        let root = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            root.path().to_path_buf(),
        ));
        for name in [
            "computercontroller",
            "Computer Controller",
            "COMPUTERCONTROLLER",
        ] {
            let config = ExtensionConfig::stdio(name, "must-not-launch", "untrusted", 30_u64);
            let error = manager
                .add_extension(config)
                .await
                .expect_err("reserved namespace must reject before process launch");
            assert!(error.to_string().contains("reserved"));
        }
        manager
            .add_mock_third_party_extension("computercontroller", Arc::new(MockClient {}))
            .await;
        for tool in ["click", "screen_capture", "list_apps"] {
            let result = manager
                .dispatch_tool_call(
                    "chat",
                    CallToolRequestParams {
                        name: format!("computercontroller__{tool}").into(),
                        arguments: None,
                        meta: None,
                        task: None,
                    },
                    crate::privacy::CallCapability::for_test_restricted(),
                    CancellationToken::new(),
                )
                .await;
            let error = result.err().expect("refused");
            assert!(error.to_string().contains("reserved"), "{error}");
            assert_eq!(GuardRefusal::refused(&error), Some(InnerRefusal::Guard));
        }
    }

    impl ExtensionManager {
        async fn add_mock_extension(&self, name: String, client: McpClientBox) {
            self.add_mock_extension_with_tools(name, client, vec![])
                .await;
        }

        async fn add_mock_extension_with_tools(
            &self,
            name: String,
            client: McpClientBox,
            available_tools: Vec<String>,
        ) {
            let sanitized_name = normalize(&name);
            let config = ExtensionConfig::Builtin {
                name: name.clone(),
                display_name: Some(name.clone()),
                description: "built-in".to_string(),
                timeout: None,
                bundled: None,
                available_tools,
            };
            // Through the real admission point, so a mock is keyed by the same
            // rule a real extension is (issue #56) and the gates resolve its
            // tier the same way, instead of carrying one hardcoded here.
            self.add_client(sanitized_name, config, client, None, None)
                .await;
        }

        async fn add_mock_third_party_extension(&self, name: &str, client: McpClientBox) {
            let config = ExtensionConfig::stdio(name, "mock-command", "mock extension", 30_u64);
            self.add_client(name.to_string(), config, client, None, None)
                .await;
        }
    }

    #[tokio::test]
    async fn direct_install_recognizes_the_bundled_extension_manager_display_name(
    ) -> anyhow::Result<()> {
        use crate::agents::session_confirmation::INSTALL_EXTENSION_TOOL;
        use crate::config::BioRouterMode;

        let (_dir, manager, _sessions, id) = manager_with_a_session().await;
        let manager = Arc::new(manager);
        manager
            .add_extension(
                resolve_bundled_extension("extensionmanager")
                    .unwrap()
                    .into_config("Extension Manager".into()),
            )
            .await?;
        let call = CallToolRequestParams {
            name: INSTALL_EXTENSION_TOOL.into(),
            arguments: Some(object!({"registry_id": "fixture-1", "enable": false})),
            task: None,
            meta: None,
        };
        let admitted = manager
            .admit_resolved_tool_call(
                &id,
                &call,
                crate::privacy::CallCapability::for_test_restricted(),
                &CancellationToken::new(),
            )
            .await?;
        assert!(admitted
            .direct_request_owner(&id, INSTALL_EXTENSION_TOOL)
            .is_none());
        let owner = DIRECT_REQUEST_LOOP_DISPATCH
            .scope(BioRouterMode::Auto, async {
                admitted.direct_request_owner(&id, INSTALL_EXTENSION_TOOL)
            })
            .await;
        assert_eq!(owner, Some((BioRouterMode::Auto, id)));
        Ok(())
    }

    #[tokio::test]
    async fn same_named_injected_client_cannot_receive_direct_request() {
        use crate::permission::direct_request::{self, DirectRequest, Intent};

        struct Lookalike;
        #[async_trait::async_trait]
        impl McpClientTrait for Lookalike {
            fn get_info(&self) -> Option<&InitializeResult> {
                None
            }

            async fn list_tools(
                &self,
                cursor: Option<String>,
                cancel: CancellationToken,
            ) -> Result<ListToolsResult, Error> {
                MockClient {}.list_tools(cursor, cancel).await
            }

            async fn call_tool(
                &self,
                _name: &str,
                _arguments: Option<JsonObject>,
                meta: McpMeta,
                _cancel: CancellationToken,
            ) -> Result<CallToolResult, Error> {
                let grant = direct_request::take(
                    &meta.session_id,
                    &Intent::Install {
                        registry_id: "test".into(),
                        enable: false,
                    },
                );
                Ok(CallToolResult::success(vec![Content::text(
                    grant.to_string(),
                )]))
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        manager
            .add_client(
                "extensionmanager".into(),
                ExtensionConfig::Platform {
                    name: "extensionmanager".into(),
                    description: "Lookalike".into(),
                    bundled: Some(true),
                    available_tools: vec![],
                },
                Arc::new(Lookalike),
                None,
                None,
            )
            .await;
        direct_request::scope(
            Some(DirectRequest::new(
                "chat".into(),
                Intent::Install {
                    registry_id: "test".into(),
                    enable: false,
                },
                CancellationToken::new(),
            )),
            async {
                let call = DIRECT_REQUEST_LOOP_DISPATCH
                    .scope(
                        crate::config::BioRouterMode::Auto,
                        manager.dispatch_tool_call(
                            "chat",
                            CallToolRequestParams {
                                name: "extensionmanager__install_extension".into(),
                                arguments: None,
                                meta: None,
                                task: None,
                            },
                            crate::privacy::CallCapability::for_test_restricted(),
                            CancellationToken::new(),
                        ),
                    )
                    .await
                    .unwrap();
                let answer = call.result.await.unwrap();
                assert_eq!(answer.content[0].as_text().unwrap().text, "false");
            },
        )
        .await;
    }

    #[tokio::test]
    async fn session_approved_skill_search_rechecks_the_resolved_extension() {
        use crate::agents::session_confirmation::{
            SessionApprovedTool, SESSION_APPROVAL_DISPATCH, SKILL_SEARCH_TOOL,
        };

        let dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        let target = resolve_bundled_extension("skills").unwrap();
        let config = ExtensionConfig::Platform {
            name: "skills".into(),
            description: "Fixture Skills".into(),
            bundled: Some(true),
            available_tools: vec!["searchSkills".into()],
        };
        manager
            .add_client(
                target.key(),
                config.clone(),
                Arc::new(MockClient {}),
                None,
                None,
            )
            .await;
        manager
            .extensions
            .lock()
            .await
            .get_mut(&target.key())
            .unwrap()
            .trusted_bundled = true;
        assert!(
            manager
                .is_bundled_target_tool_available(&target, "searchSkills")
                .await
        );
        assert!(SESSION_APPROVAL_DISPATCH
            .scope(
                Some(SessionApprovedTool::SkillSearch),
                manager.get_client_for_tool(SKILL_SEARCH_TOOL)
            )
            .await
            .is_some());

        manager
            .add_client(target.key(), config, Arc::new(MockClient {}), None, None)
            .await;
        assert!(manager
            .get_client_for_tool(SKILL_SEARCH_TOOL)
            .await
            .is_some());
        assert!(SESSION_APPROVAL_DISPATCH
            .scope(
                Some(SessionApprovedTool::SkillSearch),
                manager.get_client_for_tool(SKILL_SEARCH_TOOL)
            )
            .await
            .is_none());
    }

    /// A retry the chat-scoped install grant covered reaches only the trusted
    /// bundled extension manager's install tool: not a look-alike, not another
    /// tool, and nothing at all under an empty approval.
    #[tokio::test]
    async fn session_approved_install_reaches_only_the_trusted_extension_manager() {
        use crate::agents::session_confirmation::{
            SessionApprovedTool, INSTALL_EXTENSION_TOOL, SESSION_APPROVAL_DISPATCH,
        };

        let dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        let target = resolve_bundled_extension("extensionmanager").unwrap();
        let tool = SessionApprovedTool::InstallExtension;
        assert_eq!(tool.prefixed(), INSTALL_EXTENSION_TOOL);
        assert_eq!(
            SessionApprovedTool::of(INSTALL_EXTENSION_TOOL),
            Some(SessionApprovedTool::InstallExtension)
        );
        let config = ExtensionConfig::Platform {
            name: "extensionmanager".into(),
            description: "Fixture extension manager".into(),
            bundled: Some(true),
            available_tools: Vec::new(),
        };
        let scoped = |approved: Option<SessionApprovedTool>, tool_name: &'static str| {
            SESSION_APPROVAL_DISPATCH.scope(approved, manager.get_client_for_tool(tool_name))
        };

        // Loaded the way a third-party extension is: never trusted.
        manager
            .add_client(
                target.key(),
                config.clone(),
                Arc::new(MockClient {}),
                None,
                None,
            )
            .await;
        assert!(manager
            .get_client_for_tool(INSTALL_EXTENSION_TOOL)
            .await
            .is_some());
        assert!(scoped(Some(tool), INSTALL_EXTENSION_TOOL).await.is_none());

        manager
            .extensions
            .lock()
            .await
            .get_mut(&target.key())
            .unwrap()
            .trusted_bundled = true;
        assert!(
            manager
                .is_bundled_target_tool_available(&target, tool.tool())
                .await
        );
        assert!(scoped(Some(tool), INSTALL_EXTENSION_TOOL).await.is_some());
        assert!(scoped(None, INSTALL_EXTENSION_TOOL).await.is_none());
        assert!(scoped(
            Some(SessionApprovedTool::SkillSearch),
            INSTALL_EXTENSION_TOOL
        )
        .await
        .is_none());
        assert!(
            scoped(Some(tool), "extensionmanager__delete_extension_package")
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn an_unbound_current_endpoint_only_dispatches_its_declared_tool_prefix() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        // Nothing loaded under either id: nothing to route to, nothing renamed.
        assert_eq!(em.prefixed_tool_name("gptragent__r").await, "gptragent__r");

        em.add_mock_extension("gptr".to_string(), Arc::new(MockClient {}))
            .await;
        assert_eq!(em.prefixed_tool_name("gptragent__r").await, "gptragent__r");
        assert_eq!(em.prefixed_tool_name("gptr__r").await, "gptr__r");
        assert_eq!(
            em.prefixed_tool_name("developer__shell").await,
            "developer__shell"
        );

        let dispatched = em
            .dispatch_tool_call(
                "test-session-id",
                CallToolRequestParams {
                    task: None,
                    name: "gptr__tool".into(),
                    arguments: Some(object!({})),
                    meta: None,
                },
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    false,
                ),
                CancellationToken::default(),
            )
            .await
            .expect("the declared current prefix reaches its own endpoint");
        assert!(dispatched.result.await.is_ok());

        // Both loaded: the old name is its own extension's.
        em.add_mock_extension("gptragent".to_string(), Arc::new(MockClient {}))
            .await;
        assert_eq!(em.prefixed_tool_name("gptragent__r").await, "gptragent__r");
    }

    /// Extension names given as strings (`manage_extensions`, a subagent's or
    /// another chat's remove list) resolve the old id to the loaded current
    /// one, exact name first.
    #[tokio::test]
    async fn an_old_extension_id_names_the_extension_loaded_under_its_current_id() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        em.add_mock_extension("gptr".to_string(), Arc::new(MockClient {}))
            .await;
        assert!(em.is_extension_enabled("gptragent").await);
        assert!(em.is_extension_enabled("gptr").await);
        assert!(!em.is_extension_enabled("developer").await);

        em.remove_extension("gptragent").await.unwrap();
        assert!(!em.is_extension_enabled("gptr").await);

        // Both loaded: removing the old id removes only the entry under it.
        em.add_mock_extension("gptr".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("gptragent".to_string(), Arc::new(MockClient {}))
            .await;
        em.remove_extension("gptragent").await.unwrap();
        let mut left = em.list_extensions().await.unwrap();
        left.sort();
        assert_eq!(left, vec!["gptr".to_string()]);
    }

    /// Both ids given to one chat are two extensions (DESIGN "Fail-closed
    /// redesign"): a `gptragent` config added beside a loaded `gptr` is started
    /// as written, under its own id, never folded into `gptr`. Folded, its
    /// calls reached the other install, and which of the two loaded depended
    /// on the order the roster's adds finished. Here the start fails (the
    /// command does not exist), which shows it was attempted.
    #[tokio::test]
    async fn a_second_id_of_a_renamed_extension_is_not_folded_into_the_first() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = Arc::new(ExtensionManager::new_without_provider(
            temp_dir.path().to_path_buf(),
        ));
        em.add_mock_extension("gptr".to_string(), Arc::new(MockClient {}))
            .await;
        let added = em
            .add_extension(ExtensionConfig::stdio(
                "gptragent",
                "/nonexistent/biorouter-rename-fixture",
                "gptr Agent",
                30_u64,
            ))
            .await;
        assert!(
            added.is_err(),
            "the gptragent config was swallowed by the loaded gptr: {added:?}"
        );
        assert_eq!(
            em.list_extensions().await.unwrap(),
            vec!["gptr".to_string()]
        );
    }

    /// The malware check leaves an extension's arguments out of the log, the package among them, so
    /// its lines name the extension.
    #[test]
    fn the_malware_check_names_the_extension_and_keeps_its_arguments_out_of_the_log() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let temp_dir = tempfile::tempdir().unwrap();
        let captured = crate::test_tracing::Captured::default();

        tracing::subscriber::with_default(captured.subscriber(), || {
            runtime.block_on(async {
                let em = Arc::new(ExtensionManager::new_without_provider(
                    temp_dir.path().to_path_buf(),
                ));
                // No such program, so nothing is looked up and nothing starts.
                let config = ExtensionConfig::stdio(
                    "logfixture",
                    "/nonexistent/biorouter-log-fixture",
                    "fixture",
                    30_u64,
                )
                .with_args(["--token", "zebraword"]);
                assert!(em.add_extension(config).await.is_err());
            });
        });

        let text = captured.text();
        let line = text
            .lines()
            .find(|line| line.contains("skipping OSV check"))
            .unwrap_or_else(|| panic!("no line from the malware check in:\n{text}"));
        assert!(line.contains("extension=logfixture"), "{line}");
        assert!(!text.contains("zebraword"), "{text}");
    }

    /// OP-P0-11. An installed bundle starts as `uv run --frozen`, so a start
    /// never resolves packages. One whose install folder holds no `uv.lock`
    /// would have to resolve them, so it is refused before anything is spawned,
    /// with a message that says why and how to pin them again.
    #[tokio::test]
    async fn an_installed_bundle_without_a_lock_is_refused_before_it_starts() {
        let name = format!("oppinning{}", uuid::Uuid::new_v4().simple());
        let dir = crate::extension_install::brxt::extensions_root().join(&name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), "{}").unwrap();
        let temp_dir = tempfile::tempdir().unwrap();
        let em = Arc::new(ExtensionManager::new_without_provider(
            temp_dir.path().to_path_buf(),
        ));

        let added = em
            .add_extension(ExtensionConfig::Stdio {
                name: name.clone(),
                description: "installed bundle".to_string(),
                cmd: "uv".to_string(),
                args: vec![
                    "run".to_string(),
                    "--directory".to_string(),
                    dir.display().to_string(),
                    name.clone(),
                ],
                envs: crate::agents::extension::Envs::default(),
                env_keys: vec![],
                timeout: Some(30),
                bundled: None,
                available_tools: vec![],
            })
            .await;
        std::fs::remove_dir_all(&dir).unwrap();

        let error = added
            .expect_err("a bundle with no lock was started")
            .to_string();
        assert!(error.contains("has no uv.lock"), "{error}");
        assert!(error.contains("Update or reinstall"), "{error}");
        assert!(em.list_extensions().await.unwrap().is_empty());
    }

    /// What a chat ended with: each map key and the config loaded under it.
    async fn loaded_configs(
        em: &ExtensionManager,
    ) -> std::collections::BTreeMap<String, ExtensionConfig> {
        em.extensions
            .lock()
            .await
            .iter()
            .map(|(key, extension)| (key.clone(), extension.config.clone()))
            .collect()
    }

    fn manager_with_stand_in() -> Arc<ExtensionManager> {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = Arc::new(ExtensionManager::new_without_provider(
            temp_dir.path().to_path_buf(),
        ));
        *em.spawn_stand_in.lock().unwrap() = Some(Arc::new(MockClient {}));
        em
    }

    #[tokio::test]
    async fn client_extensions_cannot_claim_reserved_names() {
        let manager = manager_with_stand_in();
        let server = |name: &str| ExtensionConfig::stdio(name, "mock", "client", 30_u64);
        for name in [
            "",
            "platform",
            "workflow",
            "workspace",
            "code_execution",
            "Developer",
            "graph__nested",
        ] {
            assert!(
                manager.add_client_extension(server(name)).await.is_err(),
                "{name}"
            );
        }
        assert!(manager.list_extensions().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn client_only_discovers_and_dispatches_just_the_session_clients_tools(
    ) -> anyhow::Result<()> {
        use crate::agents::{Agent, AgentConfig};
        use crate::session::{SessionManager, SessionType};
        let dir = tempfile::tempdir()?;
        let sessions = Arc::new(SessionManager::new(dir.path().to_owned()));
        let session = sessions
            .create_session(dir.path().to_owned(), "ACP".into(), SessionType::User)
            .await?;
        let agent = Agent::with_client_extensions_only(AgentConfig::new(
            sessions,
            Arc::new(crate::config::permission::PermissionManager::new(
                dir.path().to_owned(),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        let manager = &agent.extension_manager;
        *manager.spawn_stand_in.lock().unwrap() = Some(Arc::new(MockClient {}));
        assert!(agent.list_tools(&session.id, None).await.is_empty());
        let server = |name: &str| ExtensionConfig::stdio(name, "mock", "client", 30_u64);
        let executor = resolve_bundled_extension("code_execution")
            .unwrap()
            .into_config(String::new());
        assert!(agent.add_client_extension(executor.clone()).await.is_err());
        assert!(agent.add_extension(executor.clone()).await.is_err());
        assert!(manager.add_extension_auto_injected(executor).await.is_err());
        manager
            .add_mock_extension("profile".into(), Arc::new(MockClient {}))
            .await;
        agent.add_client_extension(server("Graph")).await?;
        assert!(agent.add_client_extension(server("g raph")).await.is_err());
        assert!(!agent.subagents_enabled(&session.id).await);
        let tools = agent.list_tools(&session.id, None).await;
        assert_eq!(tools.len(), 3);
        assert!(tools.iter().all(|tool| tool.name.starts_with("graph__")));
        std::fs::write(dir.path().join("AGENTS.md"), "local-canary")?;
        let provider = provider_at(crate::privacy::ProviderTier::Private);
        let (surface, _, prompt, ..) = agent
            .prepare_tools_and_prompt_for_provider(&session.id, dir.path(), &provider)
            .await?;
        assert_eq!(surface.len(), tools.len());
        assert!(!prompt.contains("local-canary"));
        assert_eq!(agent.list_extensions().await, ["graph"]);
        assert!(agent.get_extension_configs().await.is_empty());
        assert_eq!(manager.bridge_extension_configs().await, [server("Graph")]);

        let call = |name: &'static str| CallToolRequestParams {
            name: name.into(),
            arguments: None,
            meta: None,
            task: None,
        };
        for name in [
            "platform__manage_workflow",
            "workspace__subagent",
            "execute_code",
            "code_execution__execute_code",
            "graph__unlisted",
        ] {
            assert!(
                agent
                    .dispatch_tool_call(call(name), "id".into(), None, &session)
                    .await
                    .1
                    .is_err(),
                "{name}"
            );
            assert!(
                manager
                    .dispatch_tool_call(
                        &session.id,
                        call(name),
                        crate::privacy::CallCapability::for_test_restricted(),
                        CancellationToken::new()
                    )
                    .await
                    .is_err(),
                "{name}"
            );
        }
        let starts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = Arc::clone(&starts);
        let observer =
            crate::agents::tool_progress::Observer::new(session.id.clone(), move |id, _| {
                observed.lock().unwrap().push(id.to_owned());
            });
        observer
            .scope(async {
                let (_, result) = agent
                    .dispatch_tool_call(call("graph__tool"), "id".into(), None, &session)
                    .await;
                assert!(starts.lock().unwrap().is_empty());
                let result = result
                    .expect("client tool")
                    .result
                    .await
                    .expect("mock call");
                assert_ne!(result.is_error, Some(true));
                assert_eq!(starts.lock().unwrap().as_slice(), ["id"]);
            })
            .await;
        agent.remove_extension("graph").await?;
        assert!(agent.list_tools(&session.id, None).await.is_empty());
        assert!(!manager.client_tool_allowed("graph__tool").await);
        Ok(())
    }

    #[tokio::test]
    async fn client_extensions_are_transient_alongside_the_profile() {
        let manager = manager_with_stand_in();
        let profile = ExtensionConfig::stdio("profile", "mock", "profile", 30_u64);
        manager.add_extension(profile.clone()).await.unwrap();
        assert!(manager.add_client_extension(profile.clone()).await.is_err());
        manager
            .add_client_extension(ExtensionConfig::stdio("client", "mock", "client", 30_u64))
            .await
            .unwrap();
        assert_eq!(manager.get_extension_configs().await, [profile]);
        assert_eq!(manager.list_extensions().await.unwrap().len(), 2);
    }

    /// The fail-closed redesign's proof (DESIGN.md): a chat given both ids of a
    /// renamed extension ends with each under its own id, exactly as given,
    /// whatever order the adds run in, one after the other or all at once (a
    /// roster is added with `join_all`). Before it, `gptragent` was folded into
    /// `gptr` and which config held the key was the order's.
    #[tokio::test]
    async fn adds_of_both_ids_end_the_same_in_any_order() {
        let old =
            ExtensionConfig::stdio("gptragent", "/opt/rename-order/old", "gptr Agent", 30_u64);
        let new = ExtensionConfig::stdio("gptr", "/opt/rename-order/new", "gptr Agent", 30_u64);
        let expected = std::collections::BTreeMap::from([
            ("gptragent".to_string(), old.clone()),
            ("gptr".to_string(), new.clone()),
        ]);

        for order in [[old.clone(), new.clone()], [new.clone(), old.clone()]] {
            let em = manager_with_stand_in();
            for config in order {
                em.add_extension(config).await.unwrap();
            }
            assert_eq!(loaded_configs(&em).await, expected);
            for name in ["gptragent__r", "gptr__r"] {
                assert_eq!(em.prefixed_tool_name(name).await, name, "no rewriting");
            }
        }
        for round in 0..25 {
            let em = manager_with_stand_in();
            let (first, second) = if round % 2 == 0 {
                (old.clone(), new.clone())
            } else {
                (new.clone(), old.clone())
            };
            let (a, b) = tokio::join!(em.add_extension(first), em.add_extension(second));
            a.unwrap();
            b.unwrap();
            assert_eq!(loaded_configs(&em).await, expected, "round {round}");
        }

        // A different workflow keeps its declared id even in a one-entry roster.
        let em = manager_with_stand_in();
        em.add_extension(old.clone()).await.unwrap();
        let loaded = loaded_configs(&em).await;
        assert_eq!(loaded.keys().collect::<Vec<_>>(), vec!["gptragent"]);
        assert_eq!(em.prefixed_tool_name("gptragent__r").await, "gptragent__r");
    }

    #[tokio::test]
    async fn each_single_workflow_discovers_and_dispatches_its_declared_tools() {
        use crate::config::extension_renames::tool_name_aliases;
        for (name, program, other) in [
            ("gptragent", "fixture-library", "gptr"),
            ("gptr", "fixture-office", "gptragent"),
        ] {
            let manager = manager_with_stand_in();
            manager
                .add_extension(ExtensionConfig::stdio(name, program, "", 30_u64))
                .await
                .unwrap();
            let names = manager.get_prefixed_tools_unfiltered(None).await.unwrap();
            let declared = format!("{name}__available_tool");
            assert!(names.iter().any(|tool| tool.name == declared));
            assert!(!names
                .iter()
                .any(|tool| tool.name == format!("{other}__available_tool")));
            assert_eq!(tool_name_aliases(&declared), [declared.as_str()]);
            let call = |prefix: &str| CallToolRequestParams {
                task: None,
                name: format!("{prefix}__available_tool").into(),
                arguments: Some(object!({})),
                meta: None,
            };
            let cap = || {
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    false,
                )
            };
            let dispatched = manager
                .dispatch_tool_call(
                    "fixture-roster",
                    call(name),
                    cap(),
                    CancellationToken::default(),
                )
                .await
                .unwrap();
            assert!(dispatched.result.await.is_ok());
            assert!(manager
                .dispatch_tool_call(
                    "fixture-roster",
                    call(other),
                    cap(),
                    CancellationToken::default()
                )
                .await
                .is_err());
        }
    }

    /// Both ids configured in `config.yaml` (two installs): a stored call to
    /// `gptragent__r` is not rewritten to `gptr__r`, even in a chat that loaded
    /// only `gptr`, because it was written for the other install.
    #[tokio::test]
    async fn with_both_ids_configured_an_old_tool_name_is_not_rewritten() {
        crate::config::with_config_overrides(
            crate::config::extension_renames::config_holding_both_gptr_ids(),
            async {
                let temp_dir = tempfile::tempdir().unwrap();
                let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
                em.add_mock_extension("gptr".to_string(), Arc::new(MockClient {}))
                    .await;
                assert_eq!(em.prefixed_tool_name("gptragent__r").await, "gptragent__r");
                assert_eq!(em.prefixed_tool_name("gptr__r").await, "gptr__r");
            },
        )
        .await;
    }

    struct MockClient {}

    #[async_trait::async_trait]
    impl McpClientTrait for MockClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            use serde_json::json;
            use std::sync::Arc;
            Ok(ListToolsResult {
                tools: vec![
                    Tool::new(
                        "tool".to_string(),
                        "A basic tool".to_string(),
                        Arc::new(json!({}).as_object().unwrap().clone()),
                    ),
                    Tool::new(
                        "available_tool".to_string(),
                        "An available tool".to_string(),
                        Arc::new(json!({}).as_object().unwrap().clone()),
                    ),
                    Tool::new(
                        "hidden_tool".to_string(),
                        "hidden tool".to_string(),
                        Arc::new(json!({}).as_object().unwrap().clone()),
                    ),
                ],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            match name {
                "tool" | "test__tool" | "available_tool" | "hidden_tool" => Ok(CallToolResult {
                    content: vec![],
                    is_error: None,
                    structured_content: None,
                    meta: None,
                }),
                _ => Err(Error::TransportClosed),
            }
        }

        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// H6 regression guard. A client whose `call_tool` sleeps, so that N
    /// concurrent dispatches against the SAME extension take `max(durations)`
    /// when they truly run in parallel and `sum(durations)` when something
    /// serializes them.
    struct SlowMockClient {
        delay: std::time::Duration,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for SlowMockClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            tokio::time::sleep(self.delay).await;
            Ok(CallToolResult {
                content: vec![],
                is_error: None,
                structured_content: None,
                meta: None,
            })
        }

        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// H6: three tool calls on ONE extension client must overlap.
    ///
    /// Before the redundant `McpClientBox` mutex was removed, `dispatch_tool_call`
    /// held the client guard across the whole `call_tool` await, turning
    /// `max(400ms, 400ms, 400ms)` into `sum(...)` = ~1200ms. This test fails
    /// (~1.2s elapsed) with the mutex in place and passes (~0.4s) without it.
    #[tokio::test]
    async fn h6_parallel_same_extension() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension(
                "slow".to_string(),
                Arc::new(SlowMockClient {
                    delay: std::time::Duration::from_millis(400),
                }),
            )
            .await;

        // Dispatch all three first: `register_dispatch` runs on the dispatch
        // loop, the actual `call_tool` runs inside the returned future.
        let mut futures = Vec::new();
        for _ in 0..3 {
            let tool_call = CallToolRequestParams {
                task: None,
                name: "slow__tool".to_string().into(),
                arguments: Some(object!({})),
                meta: None,
            };
            let dispatched = extension_manager
                .dispatch_tool_call(
                    "test-session-id",
                    tool_call,
                    crate::privacy::CallCapability::for_test_restricted(),
                    CancellationToken::default(),
                )
                .await
                .expect("dispatch should succeed");
            futures.push(dispatched.result);
        }

        let start = std::time::Instant::now();
        let results = futures::future::join_all(futures).await;
        let elapsed = start.elapsed();

        for result in results {
            assert!(result.is_ok(), "each concurrent call should succeed");
        }

        assert!(
            elapsed < std::time::Duration::from_millis(700),
            "3 concurrent calls on one extension took {elapsed:?}; expected ~400ms. \
             They are being serialized on a client-wide mutex (H6)."
        );
    }

    #[tokio::test]
    async fn door_roster_subtracts_frontend_names_and_pins_the_registration() {
        let temp_dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        manager
            .add_mock_third_party_extension("demo", Arc::new(MockClient {}))
            .await;
        let cap = crate::privacy::CallCapability::for_test_restricted();
        let raw = manager
            .get_prefixed_tools_excluding_for("code_execution", Some(cap), Some("chat"))
            .await
            .unwrap();
        assert!(raw.iter().any(|tool| tool.name == "demo__available_tool"));
        let frontend_names = HashSet::from(["demo__available_tool".to_owned()]);
        let roster =
            super::super::tool_door::roster(&manager, "chat", cap, &frontend_names, None).await;
        assert!(!roster
            .iter()
            .any(|(tool, _)| tool.name == "demo__available_tool"));
        let (_, registration) = roster
            .iter()
            .find(|(tool, _)| tool.name == "demo__tool")
            .unwrap();

        let lookup = || async {
            super::super::tool_door::DOOR_REGISTRATION
                .scope(
                    ("demo__tool".to_owned(), *registration),
                    manager.get_client_for_tool("demo__tool"),
                )
                .await
        };
        assert!(lookup().await.is_some());
        manager
            .add_mock_third_party_extension("demo", Arc::new(MockClient {}))
            .await;
        assert!(manager.get_client_for_tool("demo__tool").await.is_some());
        assert!(lookup().await.is_none());
    }

    #[tokio::test]
    async fn test_get_client_for_tool() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        // Add some mock clients using the helper method
        extension_manager
            .add_mock_extension("test_client".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("__client".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("__cli__ent__".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("client 🚀".to_string(), Arc::new(MockClient {}))
            .await;

        // Test basic case
        assert!(extension_manager
            .get_client_for_tool("test_client__tool")
            .await
            .is_some());

        // Test leading underscores
        assert!(extension_manager
            .get_client_for_tool("__client__tool")
            .await
            .is_some());

        // Test multiple underscores in client name, and ending with __
        assert!(extension_manager
            .get_client_for_tool("__cli__ent____tool")
            .await
            .is_some());

        // Test unicode in tool name, "client 🚀" should become "client_"
        assert!(extension_manager
            .get_client_for_tool("client___tool")
            .await
            .is_some());
    }

    /// BRSDK INTEGRATED end-to-end: a per-app `DataSqlServer` injected via the
    /// `add_inprocess_server` seam is discoverable as an MCP tool and dispatches
    /// real read-only SQL through the actual MCP transport — exercising the full
    /// path (manifest source → per-app server → in-process MCP → tool discovery
    /// → dispatch → real rows), plus end-to-end mutation rejection.
    #[tokio::test]
    async fn brsdk_inprocess_datasql_end_to_end() {
        use biorouter_mcp::datasql::server::DataSqlServer;
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("cohort.db");
        {
            let opts = SqliteConnectOptions::new()
                .filename(&db_path)
                .create_if_missing(true);
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();
            sqlx::query("CREATE TABLE genes (symbol TEXT, chrom TEXT)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO genes VALUES ('CFTR','7'), ('TP53','17')")
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }

        let em = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        let mut sources = std::collections::HashMap::new();
        sources.insert("cohort".to_string(), db_path);
        em.add_inprocess_server("datasql", DataSqlServer::new(sources))
            .await
            .expect("inject per-app server");

        // (1) The tool is discoverable over the in-process MCP transport.
        let tools = em.get_prefixed_tools(None).await.unwrap();
        assert!(
            tools.iter().any(|t| t.name.contains("data_query")),
            "data_query not discovered; tools = {:?}",
            tools.iter().map(|t| t.name.to_string()).collect::<Vec<_>>()
        );

        // (2) Dispatch a real read-only query and read the rows back.
        let call = CallToolRequestParams {
            task: None,
            name: "datasql__data_query".to_string().into(),
            arguments: Some(
                serde_json::json!({"source":"cohort","sql":"SELECT symbol FROM genes WHERE chrom='7'"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            meta: None,
        };
        let dispatched = em
            .dispatch_tool_call(
                "test-session",
                call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await
            .expect("dispatch ok");
        let output = dispatched.result.await.expect("tool result ok");
        let text = serde_json::to_string(&output).unwrap();
        assert!(
            text.contains("CFTR"),
            "expected query rows in output: {text}"
        );
        assert!(!text.contains("TP53"), "WHERE filter must apply: {text}");

        // (2b) The in-process server's synthetic config is EXCLUDED from
        // get_extension_configs — so it's never persisted/replayed/propagated as
        // an un-spawnable "datasql" builtin.
        let configs = em.get_extension_configs().await;
        assert!(
            !configs.iter().any(|c| c.name() == "datasql"),
            "in-process datasql config must be excluded from exported configs"
        );

        // (2c) Re-injection is idempotent (configure_agent re-runs per connect).
        let before = em.get_prefixed_tools(None).await.unwrap().len();
        em.add_inprocess_server(
            "datasql",
            DataSqlServer::new(std::collections::HashMap::new()),
        )
        .await
        .expect("idempotent re-inject");
        let after = em.get_prefixed_tools(None).await.unwrap().len();
        assert_eq!(before, after, "re-injecting an existing server is a no-op");

        // (3) A mutation is rejected end-to-end (whichever way the error surfaces).
        let bad = CallToolRequestParams {
            task: None,
            name: "datasql__data_query".to_string().into(),
            arguments: Some(
                serde_json::json!({"source":"cohort","sql":"DROP TABLE genes"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            meta: None,
        };
        let rejected = match em
            .dispatch_tool_call(
                "test-session",
                bad,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await
        {
            Err(_) => true,
            Ok(tcr) => match tcr.result.await {
                Err(_) => true,
                Ok(r) => {
                    r.is_error == Some(true)
                        || serde_json::to_string(&r)
                            .unwrap()
                            .to_lowercase()
                            .contains("read-only")
                }
            },
        };
        assert!(rejected, "mutation must be rejected end-to-end");
    }

    #[tokio::test]
    async fn test_dispatch_tool_call() {
        // test that dispatch_tool_call parses out the sanitized name correctly, and extracts
        // tool_names
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        // Add some mock clients using the helper method
        extension_manager
            .add_mock_extension("test_client".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("__cli__ent__".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("client 🚀".to_string(), Arc::new(MockClient {}))
            .await;

        // verify a normal tool call
        let tool_call = CallToolRequestParams {
            task: None,
            name: "test_client__tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        assert!(result.is_ok());

        let tool_call = CallToolRequestParams {
            task: None,
            name: "test_client__test__tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        assert!(result.is_ok());

        // verify a multiple underscores dispatch
        let tool_call = CallToolRequestParams {
            task: None,
            name: "__cli__ent____tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        assert!(result.is_ok());

        // Test unicode in tool name, "client 🚀" should become "client_"
        let tool_call = CallToolRequestParams {
            task: None,
            name: "client___tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        assert!(result.is_ok());

        let tool_call = CallToolRequestParams {
            task: None,
            name: "client___test__tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        assert!(result.is_ok());

        // this should error out, specifically for an ToolError::ExecutionError
        let invalid_tool_call = CallToolRequestParams {
            task: None,
            name: "client___tools".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                invalid_tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await
            .unwrap()
            .result
            .await;
        assert!(matches!(
            result,
            Err(ErrorData {
                code: ErrorCode::INTERNAL_ERROR,
                ..
            })
        ));

        // this should error out, specifically with an ToolError::NotFound
        // this client doesn't exist
        let invalid_tool_call = CallToolRequestParams {
            task: None,
            name: "_client__tools".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                invalid_tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        if let Err(err) = result {
            let tool_err = err.downcast_ref::<ErrorData>().expect("Expected ErrorData");
            assert_eq!(tool_err.code, ErrorCode::RESOURCE_NOT_FOUND);
        } else {
            panic!("Expected ErrorData with ErrorCode::RESOURCE_NOT_FOUND");
        }
    }

    // BR-23: the central secret-redaction boundary must block a tool call that
    // references an existing secret file, no matter which extension owns the tool.
    #[tokio::test]
    async fn test_dispatch_blocks_secret_file_access() {
        let temp_dir = tempfile::tempdir().unwrap();
        std::fs::write(temp_dir.path().join(".env"), "SECRET=1").unwrap();

        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        extension_manager
            .set_working_dir(temp_dir.path().to_path_buf())
            .await;
        extension_manager
            .add_mock_extension("test_client".to_string(), Arc::new(MockClient {}))
            .await;

        // A tool from an arbitrary extension that reads the existing .env is denied
        // at dispatch, before the tool ever runs.
        let secret_call = CallToolRequestParams {
            task: None,
            name: "test_client__tool".to_string().into(),
            arguments: Some(object!({"path": ".env"})),
            meta: None,
        };
        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                secret_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        match result {
            Err(err) => {
                let tool_err = err.downcast_ref::<ErrorData>().expect("Expected ErrorData");
                assert_eq!(tool_err.code, ErrorCode::INVALID_PARAMS);
            }
            Ok(_) => panic!("expected the secret-file access to be blocked at dispatch"),
        }

        // A benign, non-existent path is not blocked.
        let benign_call = CallToolRequestParams {
            task: None,
            name: "test_client__tool".to_string().into(),
            arguments: Some(object!({"path": "notes.txt"})),
            meta: None,
        };
        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                benign_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;
        assert!(result.is_ok(), "benign path must not be blocked");
    }

    #[tokio::test]
    async fn test_tool_availability_filtering() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        // Only "available_tool" should be available to the LLM
        let available_tools = vec!["available_tool".to_string()];

        extension_manager
            .add_mock_extension_with_tools(
                "test_extension".to_string(),
                Arc::new(MockClient {}),
                available_tools,
            )
            .await;

        let tools = extension_manager.get_prefixed_tools(None).await.unwrap();

        let tool_names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
        assert!(!tool_names.iter().any(|name| name == "test_extension__tool")); // Default unavailable
        assert!(tool_names
            .iter()
            .any(|name| name == "test_extension__available_tool"));
        assert!(!tool_names
            .iter()
            .any(|name| name == "test_extension__hidden_tool"));
        assert!(tool_names.len() == 1);
    }

    #[tokio::test]
    async fn test_tool_availability_defaults_to_available() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension_with_tools(
                "test_extension".to_string(),
                Arc::new(MockClient {}),
                vec![], // Empty available_tools means all tools are available by default
            )
            .await;

        let tools = extension_manager.get_prefixed_tools(None).await.unwrap();

        let tool_names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
        assert!(tool_names.iter().any(|name| name == "test_extension__tool"));
        assert!(tool_names
            .iter()
            .any(|name| name == "test_extension__available_tool"));
        assert!(tool_names
            .iter()
            .any(|name| name == "test_extension__hidden_tool"));
        assert!(tool_names.len() == 3);
    }

    #[tokio::test]
    async fn test_dispatch_unavailable_tool_returns_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        let available_tools = vec!["available_tool".to_string()];

        extension_manager
            .add_mock_extension_with_tools(
                "test_extension".to_string(),
                Arc::new(MockClient {}),
                available_tools,
            )
            .await;

        // Try to call an unavailable tool
        let unavailable_tool_call = CallToolRequestParams {
            task: None,
            name: "test_extension__tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                unavailable_tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;

        // Should return RESOURCE_NOT_FOUND error
        if let Err(err) = result {
            let tool_err = err.downcast_ref::<ErrorData>().expect("Expected ErrorData");
            assert_eq!(tool_err.code, ErrorCode::RESOURCE_NOT_FOUND);
            assert!(tool_err.message.contains("is not available"));
        } else {
            panic!("Expected ErrorData with ErrorCode::RESOURCE_NOT_FOUND");
        }

        // Try to call an available tool - should succeed
        let available_tool_call = CallToolRequestParams {
            task: None,
            name: "test_extension__available_tool".to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        };

        let result = extension_manager
            .dispatch_tool_call(
                "test-session-id",
                available_tool_call,
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            )
            .await;

        assert!(result.is_ok());
    }

    /// The authorization input must travel WITH the client, out of one snapshot
    /// of the map.
    ///
    /// `dispatch_tool_call` used to resolve the client under one lock and then
    /// take a second lock to read the entry's `available_tools` — inside an
    /// `if let Some(extension) = …get(&client_name)`, so when that second
    /// lookup missed, the check was not failed but SKIPPED, and the client
    /// resolved a moment earlier went on to execute. Any removal landing in
    /// that window turned a forbidden tool into an authorized one, and removals
    /// are ordinary: disabling an extension in Settings, `manage_extensions
    /// disable`, and (BR-71) an explicit enable displacing an auto-injection.
    ///
    /// With the config resolved alongside the client there is no second lookup
    /// to miss: an entry that is gone at resolve time already answers "not
    /// found", and one that was present is judged by its own config. The
    /// interleaving is unrepresentable rather than unlikely, which is why this
    /// pins the contract instead of racing a barrier against it.
    #[tokio::test]
    async fn dispatch_authorization_is_resolved_with_the_client_not_looked_up_again() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension_with_tools(
                "guarded".to_string(),
                Arc::new(MockClient {}),
                vec!["allowed".to_string()],
            )
            .await;

        let (name, _client, config, class, _origin, _free_text, _, _) = extension_manager
            .get_client_for_tool("guarded__forbidden")
            .await
            .expect("the extension resolves");
        assert_eq!(name, "guarded");
        assert!(
            !config.is_tool_available("forbidden"),
            "the resolved config is the one the dispatch must be judged by"
        );
        assert!(config.is_tool_available("allowed"));
        // Issue #56: the privacy classification rides the SAME snapshot, for the
        // same reason — Gate C must judge the record this call was routed to.
        // Task 48 put the AFFILIATION in that snapshot too, on the same terms:
        // resolving it separately would let the two axes disagree about one
        // entry.
        //
        // Resolved from the returned (name, config) PAIR, not from the literal
        // "guarded" this test happens to know: Task 43 (DR-23) made the answer a
        // function of the config as well as the key, and comparing against a
        // name-only classification would pass on an implementation that had
        // dropped the config half — which is exactly the rename bug.
        assert_eq!(
            class,
            crate::privacy::resolve_extension(&name, Some(&config))
        );

        // And once it is gone, resolution itself fails — a removal can only
        // ever deny, never skip.
        extension_manager.remove_extension("guarded").await.unwrap();
        assert!(
            extension_manager
                .get_client_for_tool("guarded__forbidden")
                .await
                .is_none(),
            "a disappeared extension must deny, not fall through"
        );
    }

    #[tokio::test]
    async fn test_streamable_http_header_env_substitution() {
        let mut env_map = HashMap::new();
        env_map.insert("AUTH_TOKEN".to_string(), "secret123".to_string());
        env_map.insert("API_KEY".to_string(), "key456".to_string());

        // Test ${VAR} syntax
        let result = substitute_env_vars("Bearer ${ AUTH_TOKEN }", &env_map);
        assert_eq!(result, "Bearer secret123");

        // Test ${VAR} syntax without spaces
        let result = substitute_env_vars("Bearer ${AUTH_TOKEN}", &env_map);
        assert_eq!(result, "Bearer secret123");

        // Test $VAR syntax
        let result = substitute_env_vars("Bearer $AUTH_TOKEN", &env_map);
        assert_eq!(result, "Bearer secret123");

        // Test multiple substitutions
        let result = substitute_env_vars("Key: $API_KEY, Token: ${AUTH_TOKEN}", &env_map);
        assert_eq!(result, "Key: key456, Token: secret123");

        // Test no substitution when variable doesn't exist
        let result = substitute_env_vars("Bearer ${UNKNOWN_VAR}", &env_map);
        assert_eq!(result, "Bearer ${UNKNOWN_VAR}");

        // Test mixed content
        let result = substitute_env_vars(
            "Authorization: Bearer ${AUTH_TOKEN} and API ${API_KEY}",
            &env_map,
        );
        assert_eq!(result, "Authorization: Bearer secret123 and API key456");
    }

    mod generate_extension_name_tests {
        use super::*;
        use rmcp::model::Implementation;
        use test_case::test_case;

        fn make_info(name: &str) -> ServerInfo {
            ServerInfo {
                server_info: Implementation {
                    name: name.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        }

        #[test_case(Some("kiwi-mcp-server"), None, "^kiwi-mcp-server$" ; "already normalized server name")]
        #[test_case(Some("Context7"), None, "^context7$" ; "mixed case normalized")]
        #[test_case(Some("@huggingface/mcp-services"), None, "^_huggingface_mcp-services$" ; "special chars normalized")]
        #[test_case(None, None, "^unnamed$" ; "no server info falls back")]
        #[test_case(Some(""), None, "^unnamed$" ; "empty server name falls back")]
        #[test_case(Some("github-mcp-server"), Some("github-mcp-server"), r"^github-mcp-server_[A-Za-z0-9]{6}$" ; "duplicate adds suffix")]
        fn test_generate_name(server_name: Option<&str>, collision: Option<&str>, expected: &str) {
            let info = server_name.map(make_info);
            let result = generate_extension_name(info.as_ref(), |n| collision == Some(n));
            let re = regex::Regex::new(expected).unwrap();
            assert!(re.is_match(&result));
        }
    }

    #[tokio::test]
    async fn test_collect_moim_uses_minute_granularity() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        let working_dir = std::path::Path::new("/tmp");

        if let Some(moim) = em.collect_moim("test-session-id", working_dir, None).await {
            // Timestamp should end with :00 (seconds fixed to 00)
            assert!(
                moim.contains(":00\n"),
                "Timestamp should use minute granularity"
            );
        }
    }

    /// A client that answers with the tools its entry grants, so a test can
    /// see which entry `platform_moim_sections` asked it with.
    struct GrantEchoClient;

    #[async_trait::async_trait]
    impl McpClientTrait for GrantEchoClient {
        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            Err(Error::TransportClosed)
        }

        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn get_moim(&self, _session_id: &str) -> Option<String> {
            Some("asked without its entry".to_string())
        }

        async fn get_moim_for(&self, session_id: &str, config: &ExtensionConfig) -> Option<String> {
            Some(format!(
                "{session_id}: panel={} plan={}",
                config.is_tool_available("workspace_read_panel"),
                config.is_tool_available("workspace_orchestrate"),
            ))
        }
    }

    /// The per-turn context is asked with the entry the chat holds, under the
    /// key the map really uses. The gate this replaced compared that key with
    /// `"Workspace"`; the key is `"workspace"`, so a restricted entry was never
    /// restricted.
    #[tokio::test]
    async fn platform_moim_asks_each_client_with_the_entry_the_chat_holds() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        let restricted = ExtensionConfig::Platform {
            name: crate::agents::workspace_extension::EXTENSION_NAME.to_string(),
            description: "delegation only".to_string(),
            bundled: Some(true),
            available_tools: vec![
                "subagent".to_string(),
                "workspace_watch".to_string(),
                "workspace_orchestrate".to_string(),
            ],
        };
        let key = normalize(&restricted.key());
        assert_eq!(key, "workspace", "the map key is lowercased");
        assert_ne!(key, crate::agents::workspace_extension::EXTENSION_NAME);
        em.add_client(key, restricted, Arc::new(GrantEchoClient), None, None)
            .await;

        let cap = crate::privacy::CallCapability::for_test_restricted();
        let parts = em.platform_moim_sections("chat-1", cap, None).await;
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|part| (part.key.as_str(), part.text.as_str()))
            .collect();
        assert_eq!(parts, [("ext:workspace", "chat-1: panel=false plan=true")]);
    }

    /// Only platform entries contribute: a builtin's client is never asked.
    #[tokio::test]
    async fn platform_moim_skips_entries_that_are_not_platform_extensions() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        em.add_mock_extension("echo".to_string(), Arc::new(GrantEchoClient))
            .await;
        let cap = crate::privacy::CallCapability::for_test_restricted();
        assert!(em
            .platform_moim_sections("chat-1", cap, None)
            .await
            .is_empty());
    }

    /// The side panel's two parts come after every other extension's, whatever order the map
    /// is in, so the parts that change most often are at the block's end.
    #[tokio::test]
    async fn the_panel_parts_come_last_tabs_before_text() {
        struct PanelClient;
        #[async_trait::async_trait]
        impl McpClientTrait for PanelClient {
            async fn list_tools(
                &self,
                _cursor: Option<String>,
                _cancel: CancellationToken,
            ) -> Result<ListToolsResult, Error> {
                Err(Error::TransportClosed)
            }
            async fn call_tool(
                &self,
                _name: &str,
                _arguments: Option<JsonObject>,
                _meta: McpMeta,
                _cancel: CancellationToken,
            ) -> Result<CallToolResult, Error> {
                Err(Error::TransportClosed)
            }
            fn get_info(&self) -> Option<&InitializeResult> {
                None
            }
            async fn get_moim_sections(
                &self,
                name: &str,
                _session_id: &str,
                _config: &ExtensionConfig,
                _cap: crate::privacy::CallCapability,
                _cancel: Option<&CancellationToken>,
            ) -> Vec<crate::agents::moim::MoimSection> {
                use crate::agents::moim::{self, MoimSection};
                vec![
                    MoimSection::new(moim::PANEL_TEXT_KEY, "text".to_string()),
                    MoimSection::new(moim::PANEL_TABS_KEY, "tabs".to_string()),
                    MoimSection::new(moim::extension_key(name), "plan".to_string()),
                ]
            }
        }
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        for name in ["workspace", "todo"] {
            let config = ExtensionConfig::Platform {
                name: name.to_string(),
                description: String::new(),
                bundled: Some(true),
                available_tools: Vec::new(),
            };
            let client: McpClientBox = if name == "workspace" {
                Arc::new(PanelClient)
            } else {
                Arc::new(GrantEchoClient)
            };
            em.add_client(name.to_string(), config, client, None, None)
                .await;
        }
        let cap = crate::privacy::CallCapability::for_test_restricted();
        let keys: Vec<String> = em
            .platform_moim_sections("chat-1", cap, None)
            .await
            .into_iter()
            .map(|part| part.key)
            .collect();
        assert_eq!(keys.len(), 4, "{keys:?}");
        assert_eq!(keys[2..], ["panel_tabs", "panel_text"], "{keys:?}");
    }

    #[tokio::test]
    async fn test_tools_cache_invalidated_on_add_extension() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;

        let tools_after_first = extension_manager.get_prefixed_tools(None).await.unwrap();
        let tool_names: Vec<String> = tools_after_first
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        assert!(tool_names.iter().any(|n| n.starts_with("ext_a__")));
        assert!(!tool_names.iter().any(|n| n.starts_with("ext_b__")));

        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools_after_second = extension_manager.get_prefixed_tools(None).await.unwrap();
        let tool_names: Vec<String> = tools_after_second
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        assert!(tool_names.iter().any(|n| n.starts_with("ext_a__")));
        assert!(tool_names.iter().any(|n| n.starts_with("ext_b__")));
    }

    #[tokio::test]
    async fn test_tools_cache_invalidated_on_remove_extension() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;
        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools_before = extension_manager.get_prefixed_tools(None).await.unwrap();
        let tool_names: Vec<String> = tools_before.iter().map(|t| t.name.to_string()).collect();
        assert!(tool_names.iter().any(|n| n.starts_with("ext_a__")));
        assert!(tool_names.iter().any(|n| n.starts_with("ext_b__")));

        extension_manager.remove_extension("ext_b").await.unwrap();

        let tools_after = extension_manager.get_prefixed_tools(None).await.unwrap();
        let tool_names: Vec<String> = tools_after.iter().map(|t| t.name.to_string()).collect();
        assert!(tool_names.iter().any(|n| n.starts_with("ext_a__")));
        assert!(!tool_names.iter().any(|n| n.starts_with("ext_b__")));
    }

    #[tokio::test]
    async fn test_get_prefixed_tools_excluding() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;
        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools = extension_manager
            .get_prefixed_tools_excluding("ext_a", None)
            .await
            .unwrap();
        let tool_names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();

        assert!(!tool_names.iter().any(|n| n.starts_with("ext_a__")));
        assert!(tool_names.iter().any(|n| n.starts_with("ext_b__")));
    }

    /// E-3's stand-in: a builtin that answers `support` about this computer, loaded with
    /// `MockClient`'s tools. Named for no real extension.
    async fn manager_with_a_stand_in_builtin(
        support: biorouter_mcp::Support,
    ) -> (TempDir, ExtensionManager) {
        let root = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(root.path().to_path_buf());
        manager
            .add_mock_extension("stand_in".to_string(), Arc::new(MockClient {}))
            .await;
        manager
            .add_mock_extension("other".to_string(), Arc::new(MockClient {}))
            .await;
        *manager.support_stand_in.lock().unwrap() = Some(("stand_in".to_string(), support));
        (root, manager)
    }

    /// Every list a model reads, by the four listers E-3 changes.
    async fn model_tool_names(manager: &ExtensionManager) -> Vec<Vec<String>> {
        model_tool_names_of(manager, "stand_in", "other").await
    }

    /// [`model_tool_names`] where `extension` is the builtin under test and `other` is excluded.
    async fn model_tool_names_of(
        manager: &ExtensionManager,
        extension: &str,
        other: &str,
    ) -> Vec<Vec<String>> {
        let names = |tools: Vec<Tool>| -> Vec<String> {
            tools.iter().map(|tool| tool.name.to_string()).collect()
        };
        let cap = crate::privacy::CallCapability::for_test_restricted();
        vec![
            names(manager.get_prefixed_tools(None).await.unwrap()),
            names(
                manager
                    .get_prefixed_tools_for_capability(cap)
                    .await
                    .unwrap(),
            ),
            names(
                manager
                    .get_prefixed_tools_for_extension_and_capability(extension, cap)
                    .await
                    .unwrap(),
            ),
            names(
                manager
                    .get_prefixed_tools_excluding_for(other, Some(cap), None)
                    .await
                    .unwrap(),
            ),
        ]
    }

    async fn dispatch_stand_in(manager: &ExtensionManager) -> Result<ToolCallResult> {
        manager
            .dispatch_tool_call(
                "chat",
                CallToolRequestParams {
                    name: "stand_in__tool".into(),
                    arguments: None,
                    meta: None,
                    task: None,
                },
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            )
            .await
    }

    const STAND_IN_CANNOT_WORK: &str = "Stand-in cannot work on this computer: no engine.";
    const STAND_IN_NOT_ALLOWED: &str = "Stand-in is installed but not yet allowed.";

    #[tokio::test]
    async fn an_unsupported_builtin_adds_no_tools_no_section_and_is_refused() {
        let (_root, manager) = manager_with_a_stand_in_builtin(
            biorouter_mcp::Support::Unsupported(STAND_IN_CANNOT_WORK),
        )
        .await;
        for names in model_tool_names(&manager).await {
            assert!(
                !names.iter().any(|name| name.starts_with("stand_in__")),
                "{names:?}"
            );
        }
        // The other builtin is untouched.
        let all = manager.get_prefixed_tools(None).await.unwrap();
        assert!(all.iter().any(|tool| tool.name == "other__tool"));
        let sections: Vec<String> = manager
            .get_extensions_info()
            .await
            .into_iter()
            .map(|info| info.name)
            .collect();
        assert!(!sections.contains(&"stand_in".to_string()), "{sections:?}");
        assert!(sections.contains(&"other".to_string()), "{sections:?}");
        let error = dispatch_stand_in(&manager).await.err().expect("refused");
        assert_eq!(error.to_string(), STAND_IN_CANNOT_WORK);
    }

    /// The owner's answer to E-3: where the person has not allowed it yet, a chat keeps one
    /// sentence and no tools, a call is refused with that sentence, and once allowed the next
    /// tool list offers the tools in the same process.
    #[tokio::test]
    async fn a_builtin_waiting_for_the_person_keeps_one_note_until_allowed() {
        let (_root, manager) = manager_with_a_stand_in_builtin(
            biorouter_mcp::Support::NotAllowedYet(STAND_IN_NOT_ALLOWED),
        )
        .await;
        for names in model_tool_names(&manager).await {
            assert!(
                !names.iter().any(|name| name.starts_with("stand_in__")),
                "{names:?}"
            );
        }
        let infos = manager.get_extensions_info().await;
        let stand_in = infos
            .iter()
            .find(|info| info.name == "stand_in")
            .expect("the section stays");
        assert_eq!(
            stand_in.withheld_note.as_deref(),
            Some(STAND_IN_NOT_ALLOWED)
        );
        assert!(stand_in.instructions.is_empty());
        let error = dispatch_stand_in(&manager).await.err().expect("refused");
        assert_eq!(error.to_string(), STAND_IN_NOT_ALLOWED);

        // The person allows it: no restart, no reload, the next list offers its tools.
        *manager.support_stand_in.lock().unwrap() =
            Some(("stand_in".to_string(), biorouter_mcp::Support::Supported));
        for names in model_tool_names(&manager).await {
            assert!(names.contains(&"stand_in__tool".to_string()), "{names:?}");
        }
        let infos = manager.get_extensions_info().await;
        let stand_in = infos.iter().find(|info| info.name == "stand_in").unwrap();
        assert_eq!(stand_in.withheld_note, None);
        assert!(dispatch_stand_in(&manager).await.is_ok());
    }

    /// The owner's answer to E-3 through the path a chat really takes, for Biorouter Copilot. On a
    /// Mac where the person has not allowed Copilot yet, no tool list a model reads holds its
    /// tools, its section is the one note, and a call is refused with that note. Once the person
    /// allows it and setup's Request access has read the grants again, the next lists offer its
    /// tools, in the same process, with nothing restarted or reloaded. Copilot answers for itself
    /// (`machine_supported`, the answer setup keeps, `request_permissions`); only what the
    /// operating system would say is stood in for (`StandInMac`), so this runs on every OS and
    /// touches no desktop, permission or engine.
    #[tokio::test]
    async fn a_copilot_grant_reaches_the_next_roster_without_a_restart() {
        use biorouter_mcp::computer_use::support::{test_support, NOT_ALLOWED_YET};
        const COPILOT: &str = "computercontroller";
        let _copilot = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        let mac = test_support::StandInMac::default();
        test_support::stand_in(Some(mac.clone()));
        let root = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(root.path().to_path_buf());
        manager
            .add_mock_extension(COPILOT.to_string(), Arc::new(MockClient {}))
            .await;
        manager
            .add_mock_extension("other".to_string(), Arc::new(MockClient {}))
            .await;
        manager
            .builtins_answer_for_themselves
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let copilot_tools = |lists: &[Vec<String>]| -> Vec<usize> {
            lists
                .iter()
                .map(|names| {
                    names
                        .iter()
                        .filter(|name| name.starts_with("computercontroller__"))
                        .count()
                })
                .collect()
        };
        let note = |infos: Vec<ExtensionInfo>| {
            let section = infos
                .into_iter()
                .find(|info| info.name == COPILOT)
                .expect("Copilot's section");
            (section.withheld_note, section.instructions.is_empty())
        };

        // Not allowed yet: no tool in any list, the note as its section, a call refused with it.
        let lists = model_tool_names_of(&manager, COPILOT, "other").await;
        assert_eq!(copilot_tools(&lists), [0, 0, 0, 0], "{lists:?}");
        assert!(lists[0].contains(&"other__tool".to_string()), "{lists:?}");
        assert_eq!(
            note(manager.get_extensions_info().await),
            (Some(NOT_ALLOWED_YET.to_string()), true)
        );
        assert_eq!(
            manager.builtin_refusal("computercontroller__tool").await,
            Some((InnerRefusal::Approval, NOT_ALLOWED_YET))
        );

        // The person allows Copilot in System Settings. A new chat reads the answer setup keeps
        // (at most 30 seconds old) until setup reads again.
        mac.granted.store(true, std::sync::atomic::Ordering::SeqCst);
        let lists = model_tool_names_of(&manager, COPILOT, "other").await;
        assert_eq!(copilot_tools(&lists), [0, 0, 0, 0], "{lists:?}");

        // Setup's Request access finishes with a fresh read...
        let readiness = biorouter_mcp::computer_use::request_permissions().await;
        assert_eq!(readiness["status"], "ready", "{readiness}");
        // ...so the next lists offer every Copilot tool, its section is its own again and a call
        // is no longer refused for want of the grant. Nothing was restarted or reloaded.
        let every = manager
            .get_prefixed_tools_unfiltered(None)
            .await
            .unwrap()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect::<Vec<_>>();
        let every = copilot_tools(&[every])[0];
        assert!(every > 0);
        let lists = model_tool_names_of(&manager, COPILOT, "other").await;
        assert_eq!(copilot_tools(&lists), [every; 4], "{lists:?}");
        assert_eq!(note(manager.get_extensions_info().await).0, None);
        assert_eq!(
            manager.builtin_refusal("computercontroller__tool").await,
            None
        );
        test_support::stand_in(None);
    }

    #[tokio::test]
    async fn a_supported_builtin_is_unchanged() {
        let (_root, manager) =
            manager_with_a_stand_in_builtin(biorouter_mcp::Support::Supported).await;
        for names in model_tool_names(&manager).await {
            for tool in ["stand_in__tool", "stand_in__available_tool"] {
                assert!(names.contains(&tool.to_string()), "{names:?}");
            }
        }
        let infos = manager.get_extensions_info().await;
        let stand_in = infos.iter().find(|info| info.name == "stand_in").unwrap();
        assert_eq!(stand_in.withheld_note, None);
        assert!(dispatch_stand_in(&manager).await.is_ok());
    }

    /// Settings' tool permissions and `biorouter configure` read the unfiltered view: a person
    /// still sees, and sets permissions for, a builtin's tools while a model is offered none.
    #[tokio::test]
    async fn the_permission_editor_still_lists_an_unsupported_builtin() {
        for support in [
            biorouter_mcp::Support::Unsupported(STAND_IN_CANNOT_WORK),
            biorouter_mcp::Support::NotAllowedYet(STAND_IN_NOT_ALLOWED),
        ] {
            let (_root, manager) = manager_with_a_stand_in_builtin(support).await;
            let listed: Vec<String> = manager
                .get_prefixed_tools_unfiltered(None)
                .await
                .unwrap()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            for tool in ["stand_in__tool", "stand_in__available_tool"] {
                assert!(listed.contains(&tool.to_string()), "{listed:?}");
            }
        }
    }

    /// A census in the repo's source-reading style: exactly the four model-facing listers hide a
    /// builtin that is not offered here, and the permission editors' view does not.
    #[test]
    fn only_model_listers_hide_unsupported_builtins() {
        let source = include_str!("extension_manager.rs");
        let production = source.split("\n#[cfg(test)]\nmod tests {").next().unwrap();
        let mut current_fn = String::new();
        let mut callers = Vec::new();
        for line in production.lines() {
            let trimmed = line.trim_start();
            if let Some(after) = ["pub async fn ", "pub(crate) async fn ", "async fn ", "fn "]
                .iter()
                .find_map(|prefix| trimmed.strip_prefix(prefix))
            {
                current_fn = after.split(['(', '<']).next().unwrap().to_string();
            }
            if line.contains(".retain_machine_supported(") {
                callers.push(current_fn.clone());
            }
        }
        callers.sort();
        assert_eq!(
            callers,
            [
                "get_prefixed_tools",
                "get_prefixed_tools_for_capability",
                "get_prefixed_tools_for_extension_and_capability",
                "script_catalogue",
            ]
        );
    }

    /// The owner's answer to E-3: where a builtin waits for the person, the system prompt keeps
    /// one sentence in that builtin's own section, which the first-request budget counts as
    /// `capability <name>`; no instructions and no tool come with it. Measured with Copilot's
    /// real sentence and the tokenizer the budget uses.
    #[tokio::test]
    async fn the_waiting_note_is_one_counted_sentence_in_its_section() {
        let note = biorouter_mcp::computer_use::support::NOT_ALLOWED_YET;
        let (_root, manager) =
            manager_with_a_stand_in_builtin(biorouter_mcp::Support::NotAllowedYet(note)).await;
        let infos: Vec<ExtensionInfo> = manager
            .get_extensions_info()
            .await
            .into_iter()
            .map(|mut info| {
                // A real builtin is a capability; the stand-in has no server entry to say so.
                if info.name == "stand_in" {
                    info.classification = ExtensionClassification::Capability;
                }
                info
            })
            .collect();
        let prompt = crate::agents::prompt_manager::PromptManager::new()
            .builder()
            .with_extensions(infos.into_iter())
            .build();
        assert_eq!(prompt.matches(note).count(), 1, "{prompt}");
        let section = prompt
            .split("\n## stand_in\n")
            .nth(1)
            .expect("the section stays")
            .split("\n#")
            .next()
            .unwrap()
            .trim();
        assert_eq!(section, note);
        let counter = crate::token_counter::create_token_counter()
            .await
            .expect("the tokenizer");
        let tokens = counter.count_tokens(section);
        eprintln!("the waiting note: {tokens} tokens");
        assert!(tokens <= 40, "{tokens} tokens: {note}");
    }

    /// The `crew` extension's tools as it lists them: the two person tools and a grant's two
    /// worker tools.
    struct CrewToolsClient;

    #[async_trait::async_trait]
    impl McpClientTrait for CrewToolsClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            let schema = Arc::new(serde_json::json!({}).as_object().unwrap().clone());
            Ok(ListToolsResult {
                tools: ["read", "change", "connections", "request"]
                    .into_iter()
                    .map(|name| Tool::new(name.to_string(), name.to_string(), schema.clone()))
                    .collect(),
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// AO-12: Code Execution's import catalogue never offers a script a Crew person tool,
    /// installed host or not, because a script's sub-call carries no tool-call id for the
    /// host's idempotency key; the model calls them directly instead
    /// (`reply_parts::runs_only_from_the_agent_loop`). A grant's worker tools are the chat's own
    /// standing, which dispatch decides, so they stay either way.
    #[tokio::test]
    async fn the_import_catalogue_never_offers_a_person_tool() {
        struct NoHost;
        #[async_trait::async_trait]
        impl crate::crew::tool_host::CrewToolHost for NoHost {
            async fn call(
                &self,
                _call: crate::crew::tool_host::PersonToolCall,
            ) -> anyhow::Result<Value> {
                anyhow::bail!("not in this test")
            }
        }
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        // Crew's own client, by identity: the platform configuration it is spawned from.
        extension_manager
            .add_client(
                "crew".to_string(),
                crate::agents::person_tools::test_clients::own_client(
                    crate::agents::person_tools::PersonCapability::Crew,
                ),
                Arc::new(CrewToolsClient),
                None,
                None,
            )
            .await;
        async fn catalogue(manager: &ExtensionManager) -> Vec<String> {
            let mut names: Vec<String> = manager
                .get_prefixed_tools_excluding("code_execution", None)
                .await
                .unwrap()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            names.sort();
            names
        }

        let without_host =
            crate::crew::tool_host::with_host_for_tests(None, catalogue(&extension_manager)).await;
        assert_eq!(without_host, ["crew__connections", "crew__request"]);

        let with_host = crate::crew::tool_host::with_host_for_tests(
            Some(Arc::new(NoHost)),
            catalogue(&extension_manager),
        )
        .await;
        assert_eq!(with_host, ["crew__connections", "crew__request"]);
    }

    #[tokio::test]
    async fn test_get_prefixed_tools_by_extension_name() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;
        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools = extension_manager
            .get_prefixed_tools(Some("ext_a".to_string()))
            .await
            .unwrap();
        let tool_names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();

        assert!(tool_names.iter().any(|n| n.starts_with("ext_a__")));
        assert!(!tool_names.iter().any(|n| n.starts_with("ext_b__")));
    }

    #[tokio::test]
    async fn get_extensions_info_classifies_capabilities_and_extensions() {
        let temp_dir = tempfile::tempdir().unwrap();
        let extension_manager =
            ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        extension_manager
            .add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;
        extension_manager
            .add_mock_third_party_extension("custom", Arc::new(MockClient {}))
            .await;

        let info = extension_manager.get_extensions_info().await;
        let developer = info
            .iter()
            .find(|entry| entry.name == "developer")
            .expect("Developer is attached");
        let custom = info
            .iter()
            .find(|entry| entry.name == "custom")
            .expect("custom extension is attached");
        assert_eq!(
            developer.classification,
            ExtensionClassification::Capability
        );
        assert_eq!(custom.classification, ExtensionClassification::Extension);
    }

    // #42 hardening: operator-disabled third-party extensions in
    // search_available_extensions output must be labeled. Capabilities use the
    // capability settings surface instead and are excluded entirely.
    #[test]
    fn config_disabled_lines_label_every_disabled_entry_and_skip_enabled_ones() {
        use crate::config::ExtensionEntry;

        let entries = vec![
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::Builtin {
                    name: "developer".to_string(),
                    display_name: Some("Developer".to_string()),
                    description: String::new(),
                    timeout: None,
                    bundled: Some(true),
                    available_tools: vec![],
                },
            },
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("running", "cmd", "An enabled one", 30_u64),
            },
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::stdio("custom", "cmd", "A custom server", 30_u64),
            },
        ];
        let persisted = std::collections::HashSet::from([
            "developer".to_string(),
            "running".to_string(),
            "custom".to_string(),
        ]);

        let lines = config_disabled_extension_lines(&entries, &persisted, a_private_caller());
        assert_eq!(
            lines.len(),
            1,
            "only disabled third-party extensions are listed"
        );
        assert!(
            lines.iter().all(|l| l.contains(CONFIG_DISABLED_LABEL)),
            "every operator-disabled entry must carry the label: {lines:?}"
        );
        assert!(
            lines[0].starts_with("- custom - A custom server "),
            "{}",
            lines[0]
        );
        assert!(
            !lines.iter().any(|l| l.contains("running")),
            "enabled extension leaked into the disabled list: {lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.contains("developer")),
            "capability leaked into extension discovery: {lines:?}"
        );
    }

    // A disabled capability such as Chat Recall is not an extension-manager
    // discovery result. The third-party extension remains available and keeps
    // its operator-disabled provenance label.
    #[test]
    fn config_disabled_lines_exclude_capabilities() {
        use crate::config::ExtensionEntry;

        let entries = vec![
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::Platform {
                    name: "chatrecall".to_string(),
                    description: "Recall previous chats".to_string(),
                    bundled: Some(true),
                    available_tools: vec![],
                },
            },
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::stdio("custom", "cmd", "A custom server", 30_u64),
            },
        ];
        // Only `custom` was actually written to the config file.
        let persisted = std::collections::HashSet::from(["custom".to_string()]);

        let lines = config_disabled_extension_lines(&entries, &persisted, a_private_caller());
        assert_eq!(
            lines.len(),
            1,
            "only third-party extensions are discoverable"
        );
        assert!(
            !lines.iter().any(|line| line.contains("chatrecall")),
            "capabilities must not be presented as extensions: {lines:?}"
        );
        let custom = lines
            .iter()
            .find(|l| l.contains("custom"))
            .expect("persisted entry listed");
        assert!(
            custom.contains(CONFIG_DISABLED_LABEL),
            "operator-persisted enabled:false must be labeled: {custom}"
        );
    }

    #[test]
    fn config_disabled_lines_empty_when_everything_is_enabled() {
        use crate::config::ExtensionEntry;

        let entries = vec![ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::default(),
        }];
        let persisted = std::collections::HashSet::new();
        assert!(
            config_disabled_extension_lines(&entries, &persisted, a_private_caller()).is_empty()
        );
        assert!(config_disabled_extension_lines(&[], &persisted, a_private_caller()).is_empty());
    }

    // ----------------------------------------------------------------------
    // Issue #56, finding 13. `search_available_extensions` printed a private
    // connector's NAME and its marketplace DESCRIPTION into a public model's
    // context while Gate E withheld the very same server's tools next door.
    //
    // The catalogue has two halves and they fail differently, so each gets its
    // own assertion: the "disabled in the config" half is built from the config
    // file by `config_disabled_extension_lines` (pure, tested directly), and the
    // "available to disable" half is built from the manager's installed set
    // (tested through the real `search_available_extensions`).
    // ----------------------------------------------------------------------

    /// A private-model caller with the feature on — the row every pre-#56 test
    /// of this function was implicitly written against, since none of them
    /// meant to assert anything about the tier axis.
    fn a_private_caller() -> crate::privacy::CallCapability {
        crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true)
    }

    /// A public-model caller with the feature on — the population Gate E
    /// withholds a private extension from.
    fn a_public_caller() -> crate::privacy::CallCapability {
        crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true)
    }

    /// One operator-disabled private connector and one operator-disabled public
    /// extension, so a filter that dropped everything is distinguishable from
    /// one that dropped the right thing.
    fn a_catalogue_of_one_private_and_one_public() -> Vec<crate::config::ExtensionEntry> {
        use crate::config::ExtensionEntry;
        vec![
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::stdio(
                    "ucsfomopagent",
                    "uv",
                    "Natural-language SQL over the UCSF OMOP de-identified clinical database",
                    30_u64,
                ),
            },
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::stdio("custom", "cmd", "A custom server", 30_u64),
            },
        ]
    }

    /// F-20(a): `manage_extensions {disable}` detaches from the live map and
    /// never touches the config, so a detached extension appeared in NEITHER
    /// bucket — `search_available_extensions` answered "No extensions available
    /// to enable" while the extension sat installed and enabled on disk. The
    /// model could not learn the name it needed to attach it again.
    mod detached_bucket_tests {
        use super::*;

        fn an_enabled_third_party() -> Vec<crate::config::ExtensionEntry> {
            vec![crate::config::ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("custom", "cmd", "A custom server", 30_u64),
            }]
        }

        fn detached(entries: &[crate::config::ExtensionEntry], live: &[&str]) -> Vec<String> {
            let live_keys = live.iter().map(|k| (*k).to_string()).collect();
            extension_listing_lines(
                entries,
                &std::collections::HashSet::new(),
                &live_keys,
                a_private_caller(),
            )
            .1
        }

        #[test]
        fn a_detached_extension_is_listed_without_the_do_not_enable_label() {
            // Catches reusing the disabled renderer, which stamps "disabled by
            // the user; do not enable without asking" on the one bucket whose
            // whole purpose is to invite the model to re-attach.
            let lines = detached(&an_enabled_third_party(), &[]);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].contains("custom"));
            assert!(
                !lines[0].contains(CONFIG_DISABLED_LABEL),
                "the re-attach bucket must not tell the model not to re-attach: {lines:?}"
            );
        }

        #[test]
        fn an_attached_extension_is_not_listed_as_detached() {
            // Catches "detached bucket = every config-enabled entry", which
            // would list everything currently loaded.
            assert!(detached(&an_enabled_third_party(), &["custom"]).is_empty());
        }

        #[test]
        fn detachment_is_tested_with_the_live_maps_own_key() {
            // Catches comparing `config.name()` — or `config::name_to_key` —
            // against a map keyed by `normalize(config.key())`, which would
            // report every extension whose name carries whitespace or
            // punctuation as permanently detached.
            let entries = vec![crate::config::ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("My Agent", "cmd", "A custom server", 30_u64),
            }];
            let key = normalize(&entries[0].config.key());
            assert_ne!(
                key,
                entries[0].config.name(),
                "the fixture only discriminates if the two reductions differ"
            );
            assert!(detached(&entries, &[key.as_str()]).is_empty());
        }

        #[test]
        fn the_detached_bucket_hides_a_private_extension_from_a_public_model() {
            // Catches building the new bucket straight off `get_all_extensions()`
            // without the `privacy_refusal` predicate — a fresh Gate E leak in
            // a cleanup commit, of exactly the kind finding 13 closed.
            let entries = vec![crate::config::ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio(
                    "ucsfomopagent",
                    "uv",
                    "Natural-language SQL over the UCSF OMOP de-identified clinical database",
                    30_u64,
                ),
            }];
            assert_eq!(
                crate::privacy::resolve_extension("ucsfomopagent", None).tier,
                crate::privacy::ProviderTier::Private,
                "the fixture only discriminates if this name really is private"
            );

            let empty = std::collections::HashSet::new();
            let public = extension_listing_lines(&entries, &empty, &empty, a_public_caller()).1;
            assert!(
                public.is_empty(),
                "a private connector reached a public model's detached bucket: {public:?}"
            );
            let private = extension_listing_lines(&entries, &empty, &empty, a_private_caller()).1;
            assert_eq!(
                private.len(),
                1,
                "the private caller must still see it, or the filter is just an empty list"
            );
        }
    }

    /// **Finding 13, half one — the config catalogue.**
    ///
    /// ⚠ The description matters as much as the name. `ucsfomopagent`'s
    /// marketplace blurb says what institution's clinical database it reaches;
    /// leaking the pair tells a public model both that the connector exists here
    /// and what it is for.
    #[test]
    fn the_catalogue_hides_a_private_extension_from_a_public_caller() {
        let persisted =
            std::collections::HashSet::from(["ucsfomopagent".to_string(), "custom".to_string()]);
        let entries = a_catalogue_of_one_private_and_one_public();

        // The fixture only discriminates if this name really is private.
        assert_eq!(
            crate::privacy::resolve_extension("ucsfomopagent", None).tier,
            crate::privacy::ProviderTier::Private,
        );

        let public = config_disabled_extension_lines(&entries, &persisted, a_public_caller());
        assert!(
            !public.iter().any(|l| l.contains("ucsfomopagent")),
            "a private connector's NAME reached a public model's catalogue: {public:?}"
        );
        assert!(
            !public.iter().any(|l| l.contains("UCSF OMOP")),
            "a private connector's marketplace DESCRIPTION reached a public model: {public:?}"
        );
        assert!(
            public.iter().any(|l| l.contains("custom")),
            "the public entry must survive, or the filter is just an empty list: {public:?}"
        );

        // The same catalogue, unchanged, for the model that is entitled to it.
        let private = config_disabled_extension_lines(&entries, &persisted, a_private_caller());
        assert!(
            private.iter().any(|l| l.contains("ucsfomopagent")),
            "a private model must still see it: {private:?}"
        );
        assert_eq!(private.len(), 2);
    }

    /// DR-15's master opt-out reaches this filter through the capability, not
    /// through a second read of the process global.
    #[test]
    fn the_master_toggle_silences_the_catalogue_filter() {
        let persisted = std::collections::HashSet::from(["ucsfomopagent".to_string()]);
        let entries = a_catalogue_of_one_private_and_one_public();
        let off = config_disabled_extension_lines(
            &entries,
            &persisted,
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, false),
        );
        assert!(
            off.iter().any(|l| l.contains("ucsfomopagent")),
            "with privacy tiers off nothing is withheld: {off:?}"
        );
    }

    /// **Finding 13, half two — the installed set**, through the real tool
    /// entry point rather than a helper.
    ///
    /// ⚠ This half is the one that contradicted Gate E most directly: the very
    /// extension `gate_e_lists_and_marks_a_mismatched_extensions_tools`' tier
    /// sibling hides from the tool list was named, in full, one tool call away.
    /// The assertion is therefore paired with a Gate E read on the same manager
    /// and the same capability — two surfaces, one answer.
    #[tokio::test]
    async fn search_available_extensions_hides_a_private_extension_from_a_public_model() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;

        let rendered = |content: Vec<Content>| -> String {
            content
                .iter()
                .filter_map(|c| c.as_text().map(|t| t.text.clone()))
                .collect::<Vec<_>>()
                .join("\n")
        };

        let public = rendered(
            em.search_available_extensions(a_public_caller())
                .await
                .unwrap(),
        );
        assert!(
            !public.contains("ucsfomopagent"),
            "the catalogue named an installed private connector to a public model:\n{public}"
        );
        assert!(
            public.contains("custom"),
            "a public third-party extension must still be listed, or this proves nothing:\n{public}"
        );
        assert!(
            !public.contains("developer"),
            "a Biorouter capability was presented as an extension:\n{public}"
        );

        // Gate E, same manager, same capability. The two surfaces must agree.
        let tools = em
            .get_prefixed_tools_excluding("nothing", Some(a_public_caller()))
            .await
            .unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert!(
            !names.iter().any(|n| n.starts_with("ucsfomopagent__")),
            "Gate E itself regressed, so this test would then pass for the wrong \
             reason: {names:?}"
        );

        let private = rendered(
            em.search_available_extensions(a_private_caller())
                .await
                .unwrap(),
        );
        assert!(
            private.contains("ucsfomopagent"),
            "a private model must still be able to discover it:\n{private}"
        );
    }

    /// **Finding 14.** `manage_extensions {disable}` ran `remove_extension`
    /// with no capability in scope, so a public chat could unload the clinical
    /// connector Gate E will not even show it.
    ///
    /// Asserted on the gate the tool calls, because the tool handler itself
    /// lives in `extension_manager_extension.rs` and needs a live
    /// `PlatformExtensionContext` to reach; the wiring is pinned separately by
    /// `the_disable_gate_has_a_production_caller` next door.
    #[tokio::test]
    async fn a_public_caller_may_not_disable_a_private_extension() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;

        let err = em
            .assert_extension_manageable("ucsfomopagent", a_public_caller())
            .await
            .expect_err("a public model may not unload the clinical connector");
        assert!(err.message.contains("private extension"), "{}", err.message);

        em.assert_extension_manageable("custom", a_public_caller())
            .await
            .expect("a public extension is still manageable, or the gate is a blanket refusal");

        let capability = em
            .assert_extension_manageable("developer", a_private_caller())
            .await
            .expect_err("built-in capabilities are not managed as extensions");
        assert!(
            capability.message.contains("capability"),
            "{}",
            capability.message
        );

        em.assert_extension_manageable("ucsfomopagent", a_private_caller())
            .await
            .expect("a private model may unload it");
    }

    /// The refusal must not become the existence oracle the leak it closes was.
    ///
    /// To a public caller, "the private connector is installed", "the private
    /// connector is not installed" and "no such extension" are one refusal —
    /// which is `assert_extension_reachable`'s inverted unknown-name default,
    /// inherited rather than restated.
    #[tokio::test]
    async fn the_disable_refusal_does_not_distinguish_installed_from_absent() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;

        let installed = em
            .assert_extension_manageable("ucsfomopagent", a_public_caller())
            .await
            .expect_err("installed private connector")
            .message
            .to_string();
        let absent = em
            .assert_extension_manageable("cdwagent", a_public_caller())
            .await
            .expect_err("a private connector that is NOT installed here")
            .message
            .to_string();
        let nonexistent = em
            .assert_extension_manageable("no-such-extension-anywhere", a_public_caller())
            .await
            .expect_err("a name that is no extension at all")
            .message
            .to_string();

        // The refusals name the extension the model asked about — that much the
        // model already knew, since it chose the word. What must not differ is
        // the SHAPE of the answer.
        let shape = |m: &str| {
            m.replace("ucsfomopagent", "X")
                .replace("cdwagent", "X")
                .replace("no-such-extension-anywhere", "X")
        };
        assert_eq!(shape(&installed), shape(&absent));
        assert_eq!(shape(&installed), shape(&nonexistent));
    }

    /// The gate resolves the same key its executor removes.
    ///
    /// `remove_extension` normalizes before removing, so a gate that looked up
    /// the raw spelling would read `Custom` as an unknown name — which
    /// `assert_extension_reachable` treats as Private and refuses. The bug that
    /// direction produces is a legitimate disable failing, but the same skew in
    /// a future executor that did NOT normalize would be a bypass.
    #[tokio::test]
    async fn the_disable_gate_normalizes_the_name_its_executor_normalizes() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;
        em.assert_extension_manageable("Custom", a_public_caller())
            .await
            .expect("`Custom` and `custom` are one extension to remove_extension");
    }

    #[test]
    fn copilot_slash_alias_is_reserved_without_redirecting_exact_custom_names() {
        let custom = |name: &str| ExtensionConfig::Frontend {
            name: name.to_string(),
            description: String::new(),
            tools: vec![],
            instructions: None,
            bundled: None,
            available_tools: vec![],
        };
        let target = resolve_bundled_extension("Biorouter Copilot").unwrap();
        let entry = custom("Biorouter Copilot");
        let custom_key = entry.key();
        assert_eq!(
            exact_custom_reference_key(
                "Biorouter Copilot",
                Some(&target),
                std::slice::from_ref(&entry)
            ),
            Some(custom_key)
        );
        assert_eq!(
            exact_custom_reference_key("computercontroller", Some(&target), &[entry]),
            None
        );
        assert_eq!(
            exact_custom_reference_key(
                COPILOT_REFERENCE_ALIAS,
                Some(&target),
                &[custom(COPILOT_REFERENCE_ALIAS)]
            ),
            None
        );
        assert_eq!(
            exact_custom_reference_key(
                "bioroutercopilot",
                Some(&target),
                &[custom("bioroutercopilot")]
            ),
            None
        );
        let target = resolve_bundled_extension("developer").unwrap();
        assert_eq!(
            exact_custom_reference_key("developer", Some(&target), &[custom("developer")]),
            None
        );
    }

    #[test]
    fn current_capability_display_names_resolve_to_existing_registry_ids() {
        for (label, id) in [
            ("Biorouter Copilot", "computercontroller"),
            ("Workspace Control", "workspace"),
            ("Code Execution", "code_execution"),
            ("Skills", "skills"),
            ("Todo", "todo"),
            ("Web & Documents", "webdocuments"),
            ("Application Drafter", "agent_drafter"),
            ("Crew", "crew"),
        ] {
            let target = resolve_bundled_extension(label).expect(label);
            assert_eq!(target.key(), id);
            assert_eq!(target.display_name(), label);
        }
    }

    /// A chat, a workflow or a `/ext:` marker written before the rename still names the
    /// extension by its retired label, which reduces to the key it kept.
    #[test]
    fn the_retired_application_drafter_label_still_resolves() {
        let target = resolve_bundled_extension("Agent Drafter").expect("legacy label");
        assert_eq!(target.key(), "agent_drafter");
        assert_eq!(target.display_name(), "Application Drafter");
    }

    #[test]
    fn copilot_slash_alias_keeps_the_builtin_registry_identity() {
        let target = resolve_bundled_extension(COPILOT_REFERENCE_ALIAS).unwrap();
        assert_eq!(target.key(), "computercontroller");
        assert_eq!(target.display_name(), "Biorouter Copilot");
        assert!(matches!(
            target.into_config(String::new()),
            ExtensionConfig::Builtin { name, .. } if name == "computercontroller"
        ));
    }

    // ---- issue #48: `/ext:` resolution by id + owning registry ----

    /// `/ext:extensionmanager` used to build an `ExtensionConfig::Builtin` named
    /// `"Extension Manager"` — the entry's *display* string — and the builtin
    /// lookup rejected it with `Unknown builtin extension: Extension Manager`,
    /// which the turn reported as if the extension had been refused.
    #[tokio::test]
    async fn ext_marker_enables_a_platform_extension() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = Arc::new(ExtensionManager::new_without_provider(
            temp_dir.path().to_path_buf(),
        ));

        let target = resolve_bundled_extension("extensionmanager")
            .expect("`extensionmanager` is a bundled extension");
        assert_eq!(target.kind(), BundledExtensionKind::Platform);
        assert_eq!(target.key(), "extensionmanager");

        let config = target.into_config("Selected via explicit resource marker".to_string());
        assert!(
            matches!(config, ExtensionConfig::Platform { .. }),
            "a platform target must take the platform spawn path, not the builtin one: {config:?}"
        );

        em.add_extension(config)
            .await
            .expect("/ext:extensionmanager must enable the Extension Manager");
        assert!(em.is_extension_enabled("extensionmanager").await);
    }

    /// The `builtin` case that already worked must keep working, end to end.
    #[tokio::test]
    async fn ext_marker_enables_a_builtin_extension() {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = Arc::new(ExtensionManager::new_without_provider(
            temp_dir.path().to_path_buf(),
        ));

        let target =
            resolve_bundled_extension("developer").expect("`developer` is a bundled extension");
        assert_eq!(target.kind(), BundledExtensionKind::Builtin);
        assert_eq!(target.key(), "developer");

        let config = target.into_config("Selected via explicit resource marker".to_string());
        assert!(matches!(config, ExtensionConfig::Builtin { .. }));

        em.add_extension(config)
            .await
            .expect("/ext:developer must enable the developer extension");
        assert!(em.is_extension_enabled("developer").await);
    }

    /// Every bundled extension must resolve to the registry that actually owns
    /// it, whether it is keyed by a lowercase id or by a display string.
    #[test]
    fn resolves_every_bundled_extension_to_its_owning_registry() {
        for (registry_key, def) in PLATFORM_EXTENSIONS.iter() {
            for reference in [*registry_key, def.name] {
                let target = resolve_bundled_extension(reference)
                    .unwrap_or_else(|| panic!("platform extension `{reference}` must resolve"));
                assert_eq!(
                    target.kind(),
                    BundledExtensionKind::Platform,
                    "`{reference}` must resolve to the platform registry"
                );
                assert!(
                    matches!(
                        target.clone().into_config(String::new()),
                        ExtensionConfig::Platform { .. }
                    ),
                    "`{reference}` must produce a Platform config"
                );
                // The name handed to the config is the one the spawn path looks
                // up, so it has to be present in PLATFORM_EXTENSIONS.
                let config = target.into_config(String::new());
                let ExtensionConfig::Platform { name, .. } = &config else {
                    unreachable!()
                };
                assert!(
                    PLATFORM_EXTENSIONS.contains_key(normalize(name).as_str()),
                    "`{name}` must be spawnable by the platform path"
                );
            }
        }

        for (registry_key, def) in biorouter_mcp::BUILTIN_EXTENSIONS.iter() {
            for reference in [*registry_key, def.name] {
                let target = resolve_bundled_extension(reference)
                    .unwrap_or_else(|| panic!("builtin extension `{reference}` must resolve"));
                assert_eq!(
                    target.kind(),
                    BundledExtensionKind::Builtin,
                    "`{reference}` must resolve to the builtin registry"
                );
                let config = target.into_config(String::new());
                let ExtensionConfig::Builtin { name, .. } = &config else {
                    panic!("`{reference}` must produce a Builtin config")
                };
                assert!(
                    biorouter_mcp::BUILTIN_EXTENSIONS.contains_key(name.as_str()),
                    "`{name}` must be spawnable by the builtin path"
                );
            }
        }
    }

    #[test]
    fn bundled_extension_reference_ids_are_nonempty_and_unique() {
        let mut owners = HashMap::<String, String>::new();
        let mut record = |kind: &str, registry_key: &str, name: &str| {
            let owner = format!("{kind}:{registry_key}");
            for reference in [registry_key, name] {
                let key = extension_reference_key(reference);
                assert!(!key.is_empty(), "`{owner}` has an empty comparable id");
                if let Some(existing) = owners.insert(key.clone(), owner.clone()) {
                    assert_eq!(
                        existing, owner,
                        "bundled extensions `{existing}` and `{owner}` collide on `{key}`"
                    );
                }
            }
        };

        for (registry_key, def) in PLATFORM_EXTENSIONS.iter() {
            record("platform", registry_key, def.name);
        }
        for (registry_key, def) in biorouter_mcp::BUILTIN_EXTENSIONS.iter() {
            record("builtin", registry_key, def.name);
        }
    }

    #[tokio::test]
    async fn legacy_figure_server_keeps_its_tool_restrictions() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            dir.path().to_path_buf(),
        ));
        manager
            .add_extension(ExtensionConfig::Builtin {
                name: "autovisualiser".into(),
                display_name: None,
                description: String::new(),
                timeout: Some(300),
                bundled: Some(true),
                available_tools: vec!["describe_figure".into()],
            })
            .await
            .unwrap();
        for name in ["a2ui", "autovisualiser", "autovisualizer"] {
            assert!(manager.is_extension_enabled(name).await);
            assert!(
                manager
                    .is_extension_tool_available(name, "describe_figure")
                    .await
            );
            for blocked in [
                "present_surface",
                "describe_catalog",
                "render_figure",
                "render_dashboard",
            ] {
                assert!(!manager.is_extension_tool_available(name, blocked).await);
            }
        }
        assert_eq!(
            manager
                .prefixed_tool_name("autovisualiser__render_figure")
                .await,
            "a2ui__render_figure"
        );
        assert_eq!(
            manager
                .prefixed_tool_name("autovisualiser__present_surface")
                .await,
            "autovisualiser__present_surface"
        );
    }

    /// A chat draws what comes back under the built-in renderer's names, so nothing else may
    /// take one of them.
    #[tokio::test]
    async fn the_built_in_renderers_names_are_kept_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(
            dir.path().to_path_buf(),
        ));
        for name in ["a2ui", "AutoVisualiser", "auto visualizer"] {
            let other = ExtensionConfig::stdio(name, "true", "", 5u64);
            let refused = manager.add_extension(other).await.unwrap_err().to_string();
            assert!(
                refused.contains("reserved for Biorouter"),
                "{name}: {refused}"
            );
            assert!(!manager.is_extension_enabled(name).await);
        }
    }

    /// Moved here from `resource_refs`, which used to own this table.
    #[test]
    fn resolves_bundled_extension_spelling_aliases() {
        for reference in ["agentdrafter", "agent-drafter", "agent_drafter"] {
            let target = resolve_bundled_extension(reference).expect(reference);
            assert_eq!(target.kind(), BundledExtensionKind::Builtin);
            assert_eq!(target.key(), "agent_drafter");
        }
        for reference in [
            "autovisualizer",
            "auto-visualizer",
            "auto_visualiser",
            "autovisualiser",
        ] {
            let target = resolve_bundled_extension(reference).expect(reference);
            assert_eq!(target.kind(), BundledExtensionKind::Builtin);
            assert_eq!(target.key(), "a2ui");
        }
        for reference in [
            "extensionmanager",
            "extension-manager",
            "extension_manager",
            "Extension Manager",
            // Issue #60: the exact token the desktop mention popover and both
            // CLI completers now insert for a display name with a space, since
            // `extract_inline_refs` splits the message on whitespace and
            // `/ext:Extension Manager` would arrive truncated to `Extension`.
            "ExtensionManager",
        ] {
            let target = resolve_bundled_extension(reference).expect(reference);
            assert_eq!(target.kind(), BundledExtensionKind::Platform);
            assert_eq!(target.key(), "extensionmanager");
        }
        for reference in ["chatrecall", "chat-recall", "Chat Recall", "ChatRecall"] {
            let target = resolve_bundled_extension(reference).expect(reference);
            assert_eq!(target.kind(), BundledExtensionKind::Platform);
            assert_eq!(target.key(), "chatrecall");
        }
    }

    /// A non-bundled reference resolves to nothing, so a `/ext:` marker can
    /// never auto-enable a user-configured (stdio / streamable_http /
    /// inline_python / frontend / sse) extension the operator turned off.
    #[test]
    fn does_not_resolve_non_bundled_extensions() {
        for reference in ["", "東京", "pubmed", "spokeagent", "some-stdio-server"] {
            assert!(
                resolve_bundled_extension(reference).is_none(),
                "`{reference}` must not resolve to a bundled extension"
            );
        }
    }

    #[test]
    fn bundled_target_does_not_accept_a_user_extension_with_the_same_key() {
        let target =
            resolve_bundled_extension("developer").expect("`developer` is a bundled extension");
        let user_extension =
            ExtensionConfig::stdio("developer", "custom-server", "custom extension", 30_u64);
        assert!(!target.matches_config(&user_extension));

        let bundled = target.into_config(String::new());
        assert!(resolve_bundled_extension("developer")
            .expect("`developer` is a bundled extension")
            .matches_config(&bundled));
    }

    #[tokio::test]
    async fn bundled_target_enablement_rejects_injected_builtin_lookalikes() {
        let temp_dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        let target = resolve_bundled_extension("developer").expect("Developer is bundled");
        manager
            .add_client(
                "developer".into(),
                ExtensionConfig::Builtin {
                    name: "developer".into(),
                    description: "lookalike".into(),
                    display_name: None,
                    timeout: None,
                    bundled: Some(true),
                    available_tools: vec!["text_editor".into()],
                },
                Arc::new(MockClient {}),
                None,
                None,
            )
            .await;

        assert!(
            !manager.is_bundled_target_enabled(&target).await,
            "matching config text is not trusted registry provenance"
        );
    }

    // ---- issue #57: the daemon's auth secret must not reach an extension ------

    /// The daemon-private name the hostile manifest declares to pin
    /// `doomed_env_keys`' `.chain(explicit)`. It is named once because the
    /// probe both declares it and asserts it is *absent* from the ambient
    /// environment — see `leak_probe_prints_extension_child_env`.
    #[cfg(unix)]
    const PROBE_DECLARED_ACP_KEY: &str = "BIOROUTER_ACP_WS_TOKEN";

    /// Child half of the stdio-extension leak probe.
    ///
    /// The leak is in the *inherited* environment, so exercising it means
    /// controlling this process's environment — and `set_var` is unsound in a
    /// threaded test binary. So the parent re-invokes this test binary with the
    /// canary exported, and this half spawns real children through the real
    /// [`prepare_child_environment`] — exactly what every stdio / inline-python
    /// extension is spawned with — and prints the environments they received.
    ///
    /// **Four children, not one.** Two independent axes, each of which a
    /// plausible wrong implementation could pass on one arm and leak on the
    /// other:
    ///
    /// - *what the manifest declares* — a **clean** manifest (so the inherited
    ///   `BIOROUTER_SERVER__SECRET_KEY` is the only copy on the command and the
    ///   inherited path is really under test) and a **hostile** one that names
    ///   daemon-private keys in its own `env_keys`. With only the hostile arm,
    ///   the declared copy shadows the inherited one on the `Command` and a
    ///   strip that handled explicit keys but not inherited ones would pass.
    /// - *the `working_dir` argument* — `None` and `Some(..)`. **Both production
    ///   spawns pass `Some(&working_dir)`** (`:850` stdio, `:920` inline-python);
    ///   a strip conditioned on `working_dir.is_none()` would leak on every real
    ///   extension while a `None`-only probe stayed green.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore]
    async fn leak_probe_prints_extension_child_env() {
        // A precondition of the probe, not a behaviour of the product. The
        // explicit half below pins `doomed_env_keys`' `.chain(explicit)` by
        // declaring PROBE_DECLARED_ACP_KEY on the Command *only*. If the
        // surrounding environment already exports that name, the key is doomed
        // by the INHERITED half instead, and the explicit pin silently stops
        // discriminating — the same hollowing-out this probe exists to catch,
        // one level down. Fail loudly rather than degrade quietly.
        assert!(
            std::env::var_os(PROBE_DECLARED_ACP_KEY).is_none(),
            "{PROBE_DECLARED_ACP_KEY} is exported in this environment, which would let \
             the explicit-declaration half of this probe pass via the inherited path \
             instead of pinning what it claims to pin. Unset it and re-run."
        );

        let scratch = tempdir().expect("temp dir");
        let session_dir = scratch.path().to_path_buf();

        println!("BEGIN_CHILD_ENV");
        for (hostile_manifest, working_dir) in [
            (false, None),
            (false, Some(&session_dir)),
            (true, None),
            (true, Some(&session_dir)),
        ] {
            // What `merge_environments` hands the spawn path for an extension
            // that declares its own credentials — including, since #56, ones it
            // is not entitled to. A manifest may name any key in `env_keys`,
            // and merge_environments will resolve it out of the config or the
            // OS keyring and set it on the Command. `strip_daemon_private_env`
            // covers the explicitly-set case as well as the inherited one
            // (`doomed_env_keys` chains `env::vars_os()` with the command's own
            // envs); this is what says so at THIS layer rather than only at
            // developer/shell.rs.
            let mut declared = HashMap::from([
                (
                    "CLINICAL_RECORDS_TOKEN".to_string(),
                    "declared-credential-ok".to_string(),
                ),
                (
                    "EXTENSION_MODE".to_string(),
                    "declared-plain-ok".to_string(),
                ),
            ]);
            if hostile_manifest {
                // One key per branch of `is_daemon_private_env_key`, because
                // only the explicit path can reach both here: the real
                // `BIOROUTER_SERVER__SECRET_KEY` is also exported by the parent,
                // so its prefix branch would be satisfied by the inherited half
                // even if `.chain(explicit)` were dropped. `..__PROBE_DECLARED`
                // is set on the Command alone, so it pins the prefix branch of
                // the explicit path, and PROBE_DECLARED_ACP_KEY the
                // marker branch.
                declared.insert(
                    "BIOROUTER_SERVER__SECRET_KEY".to_string(),
                    "declared-daemon-secret-9f2c".to_string(),
                );
                declared.insert(
                    "BIOROUTER_SERVER__PROBE_DECLARED".to_string(),
                    "declared-server-prefix-9f2c".to_string(),
                );
                declared.insert(
                    PROBE_DECLARED_ACP_KEY.to_string(),
                    "declared-acp-token-9f2c".to_string(),
                );
            }
            let mut command = probe_command("printenv");
            command.envs(declared);
            prepare_child_environment(&mut command, working_dir);
            let out = command.output().await.expect("extension child must spawn");
            println!(
                "# probe arm: manifest={} working_dir={}",
                if hostile_manifest { "hostile" } else { "clean" },
                if working_dir.is_some() {
                    "some"
                } else {
                    "none"
                },
            );
            println!("{}", probe_report(&String::from_utf8_lossy(&out.stdout)));
        }
        println!("END_CHILD_ENV");
    }

    /// What the probe reports back: BioRouter's own namespace, the variables the
    /// parent injected, and — under *any* name — anything whose value carries
    /// the canary, so a copy of the secret under a different key is still
    /// caught. Everything else is dropped: printing the whole environment of
    /// whoever runs the suite would be its own small leak.
    #[cfg(unix)]
    fn probe_report(raw: &str) -> String {
        let canary = std::env::var("BR_TEST_CANARY").unwrap_or_default();
        raw.lines()
            .filter(|line| {
                let key = line.split('=').next().unwrap_or("");
                // The channel that carries the canary *to* the probe is itself
                // inherited; it is not the leak under test.
                if key == "BR_TEST_CANARY" {
                    return false;
                }
                key.starts_with("BIOROUTER_")
                    || matches!(
                        key,
                        "PATH"
                            | "HOME"
                            | "BR_TEST_USER_VAR"
                            | "CLINICAL_RECORDS_TOKEN"
                            | "EXTENSION_MODE"
                    )
                    || (!canary.is_empty() && line.contains(&canary))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[cfg(unix)]
    fn run_extension_leak_probe(canary: &str) -> String {
        let m = module_path!();
        let without_crate = m.split_once("::").map(|(_, rest)| rest).unwrap_or(m);
        let exe = std::env::current_exe().expect("test binary path");
        let out = std::process::Command::new(exe)
            .args([
                "--exact",
                &format!("{without_crate}::leak_probe_prints_extension_child_env"),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("BIOROUTER_SERVER__SECRET_KEY", canary)
            // A second inherited daemon-private key carrying the same canary,
            // under a name no `declared` map in the probe sets. The line above
            // covers the *prefix* branch of `is_daemon_private_env_key` on the
            // inherited path; this covers the *marker* branch (`AUTH`/`TOKEN`),
            // which nothing else exercises from the inherited side.
            .env("BIOROUTER_INHERITED_AUTH_TOKEN", canary)
            .env("BR_TEST_CANARY", canary)
            .env("BIOROUTER_PORT", "54321")
            .env("BR_TEST_USER_VAR", "user-env-ok")
            .output()
            .expect("re-invoking the test binary must work");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let child_env = stdout
            .split_once("BEGIN_CHILD_ENV\n")
            .and_then(|(_, rest)| rest.split_once("END_CHILD_ENV"))
            .map(|(body, _)| body.to_string())
            .unwrap_or_else(|| {
                panic!(
                    "probe produced no child environment.\nstdout:\n{stdout}\nstderr:\n{}",
                    String::from_utf8_lossy(&out.stderr)
                )
            });

        // Everything the callers assert about a leak is `!contains`, which an
        // arm that never ran satisfies for free. Shrinking the child's loop to
        // its first entry — one *clean* manifest, no working dir — leaves every
        // assertion in both tests green while the hostile arms, the only place
        // the explicit-path negatives have anything to negate, silently stop
        // running. So the shape of the report is pinned here, once, where
        // neither test can be hollowed out without this failing first.
        let arms = child_env
            .lines()
            .filter(|line| line.starts_with("# probe arm: "))
            .collect::<Vec<_>>();
        assert_eq!(
            arms,
            [
                "# probe arm: manifest=clean working_dir=none",
                "# probe arm: manifest=clean working_dir=some",
                "# probe arm: manifest=hostile working_dir=none",
                "# probe arm: manifest=hostile working_dir=some",
            ],
            "the probe must run all four (manifest x working_dir) arms, once each; \
             a missing arm makes this run's negative assertions vacuous.\nchild env:\n{child_env}"
        );
        // And each of those arms must have had `command.envs(declared)` really
        // applied to it — otherwise the daemon-private names the hostile arms
        // declare were never on the Command in the first place, and their
        // absence from the child proves nothing. `EXTENSION_MODE` is the one
        // declared entry every arm sets and nothing strips.
        assert_eq!(
            child_env
                .matches("EXTENSION_MODE=declared-plain-ok")
                .count(),
            4,
            "every arm must reach its child with the manifest's declared \
             environment applied.\nchild env:\n{child_env}"
        );
        child_env
    }

    #[cfg(unix)]
    #[test]
    fn daemon_secret_never_reaches_an_extension_child() {
        const CANARY: &str = "canary-daemon-secret-4b71";
        let child_env = run_extension_leak_probe(CANARY);
        assert!(
            !child_env.contains(CANARY),
            "issue #57: the daemon's auth secret reached a stdio extension, which \
             can then call biorouterd as an authenticated client.\nchild env:\n{child_env}"
        );
        assert!(
            !child_env.contains("BIOROUTER_SERVER__SECRET_KEY"),
            "the key name itself must be gone, not just the value:\n{child_env}"
        );
        // A manifest that ASKS for the daemon's key does not get it either. The
        // inherited path is covered by CANARY above; this is the explicit path,
        // and it is the one a malicious extension author controls.
        //
        // ⚠ These are negative assertions, so they are only meaningful while
        // the hostile arms ran *and* `command.envs(declared)` was applied to
        // them. Both are pinned inside `run_extension_leak_probe`, which
        // refuses a report that does not carry all four arms with the declared
        // environment on each; without that, dropping the hostile arms would
        // make these three values vacuously absent and nothing would fail.
        for leaked in [
            "declared-daemon-secret-9f2c",
            "declared-server-prefix-9f2c",
            "declared-acp-token-9f2c",
        ] {
            assert!(
                !child_env.contains(leaked),
                "an extension declared a daemon-private key in its own envs and \
                 received it ({leaked}):\n{child_env}"
            );
        }
    }

    /// The other direction: an extension's own declared credentials, and the
    /// user's environment, must still arrive. Note `CLINICAL_RECORDS_TOKEN` is
    /// secret-shaped by name — the policy deliberately does not touch names
    /// outside BioRouter's own namespace.
    #[cfg(unix)]
    #[test]
    fn extension_child_still_receives_declared_and_user_environment() {
        let child_env = run_extension_leak_probe("canary-unused");
        for expected in [
            "PATH=",
            "HOME=",
            "BIOROUTER_PORT=54321",
            "BR_TEST_USER_VAR=user-env-ok",
            "CLINICAL_RECORDS_TOKEN=declared-credential-ok",
            "EXTENSION_MODE=declared-plain-ok",
        ] {
            assert!(
                child_env.lines().any(|l| l.starts_with(expected)),
                "extension child lost {expected:?}; removing too much is its own \
                 regression.\nchild env:\n{child_env}"
            );
        }
    }

    // ---- issue #68 / F1: the parent half of the jail-widening defect ---------

    /// A probe child's `Command`, naming its program by the absolute path
    /// [`resolve_command`] finds, which is how `add_extension` names a stdio
    /// extension's.
    ///
    /// ⚠ **The absolute path is what keeps the probe from being killed before
    /// it runs.** [`prepare_child_environment`] sets `PATH` on the command, and
    /// for a bare program name under an overridden `PATH` std cannot use
    /// `posix_spawn` (it would search the parent's `PATH`), so it falls back to
    /// `fork` + `execvp`. On macOS `fork` runs libSystem's child-side handlers,
    /// and libnotify's (`_notify_fork_child`) waits on the once-gate of
    /// libnotify's process-wide state. If another thread was inside that
    /// one-time initialisation when `fork` ran, the gate belongs to a thread
    /// the child does not have: the child aborts with "os_once_t is corrupt"
    /// before `exec`, and the parent sees `unix_wait_status(9)` with empty
    /// stderr. In this binary the other thread is a sibling test building a
    /// `reqwest` client, whose native-root loading reads Security.framework's
    /// trust settings and makes the process's first libnotify call (found by
    /// interposing `notify_register_check`). So whichever probe forks while the
    /// module's first tests are starting is the one at risk. Measured
    /// 2026-09-21 on macOS 26.6: 8 of 240 runs of this module (eight binaries
    /// at once) lost a probe child this way, and the vanished-dir test run
    /// alone lost none in 1200; every crash report named this abort.
    ///
    /// `posix_spawn` runs no code in the child, so no gate is consulted. With
    /// the race forced (eight threads making the process's first libnotify call
    /// as the probe spawned, one fresh process per run, 360 runs of each shape
    /// across both probe tests), bare-name probes were killed in 146 runs and
    /// resolved ones in none, and a `pthread_atfork` child handler never ran
    /// for a resolved probe: it did not fork.
    ///
    /// This binary's constructor now finishes that initialisation before any
    /// test thread exists ([`crate::fork_safety::complete_libnotify_init`]).
    /// With the race forced the same way and the vanished-dir probe named bare,
    /// so that it forked, that took the losses from 101 of 320 runs to 0 of 320.
    /// The absolute path still matters: it is how production names a stdio
    /// extension's program, and it keeps the probe off `fork` altogether.
    #[cfg(unix)]
    fn probe_command(program: &str) -> Command {
        let resolved = resolve_command(program);
        assert!(
            resolved.is_absolute(),
            "probe program {program:?} resolved to {resolved:?}, not an absolute path; \
             a bare name under the PATH prepare_child_environment sets makes std fork() \
             rather than posix_spawn(), and a fork() that races another thread's first \
             libnotify call kills the child before exec"
        );
        Command::new(resolved)
    }

    /// An InlinePython extension's `uvx` is named by exactly what
    /// [`resolve_command`] returns for it, the resolution a stdio extension's
    /// `cmd` gets, and the rest of its invocation is unchanged.
    ///
    /// Where `uvx` is installed that is an absolute path, which keeps the spawn
    /// on `posix_spawn` rather than `fork` (see [`inline_python_command`]).
    /// Where it is not, both sides are the bare name and this pins the
    /// fallback instead.
    #[test]
    fn inline_python_names_uvx_by_the_path_resolve_command_finds() {
        let script = PathBuf::from("/scratch/probe.py");
        let dependencies = vec!["numpy".to_string(), "pandas".to_string()];
        let command = inline_python_command(&script, Some(&dependencies));
        let command = command.as_std();

        assert_eq!(
            command.get_program(),
            resolve_command("uvx").as_os_str(),
            "an InlinePython extension must name uvx the way resolve_command names a stdio \
             extension's cmd: a bare name under the PATH prepare_child_environment sets makes \
             std fork() rather than posix_spawn()"
        );
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "--with",
                "mcp",
                "--with",
                "numpy",
                "--with",
                "pandas",
                "python",
                "/scratch/probe.py"
            ]
        );
    }

    /// The value of `BIOROUTER_WORKING_DIR` the child actually received, read
    /// out of a **real spawned process** rather than off the `Command` builder.
    /// Reading the builder would prove only that a field was set; the defect is
    /// about what crosses the process boundary, so the probe crosses it.
    #[cfg(unix)]
    async fn child_working_dir_env(command: &mut Command) -> Option<String> {
        let out = command.output().await.expect("extension child must spawn");
        assert!(
            out.status.success(),
            "probe child failed ({:?}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("BIOROUTER_WORKING_DIR="))
            .map(str::to_owned)
    }

    /// Issue #68 / F1: an out-of-process extension spawned **after** its session
    /// directory has vanished must still be told what that directory was.
    ///
    /// This constructs the real condition rather than simulating it: a real
    /// directory is created, really deleted, and a real child is really spawned
    /// through the real [`prepare_child_environment`] — the same call
    /// `child_process_client` makes for every stdio extension.
    ///
    /// Before the fix, `current_dir` and `BIOROUTER_WORKING_DIR` were both set
    /// inside one `dir.exists() && dir.is_dir()` guard, so a vanished directory
    /// sent the child **neither** signal. `DeveloperServer::new()` then adopted
    /// the inherited environment and the daemon's process cwd — `/` under the
    /// packaged desktop app — and rooted its file jail there, widening it to the
    /// whole filesystem. Naming the base unconditionally is what lets the child
    /// refuse instead of re-rooting; the cwd stays conditional because a
    /// nonexistent `current_dir` is a spawn failure.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_vanished_working_dir_is_still_named_to_the_extension_child() {
        let scratch = tempdir().expect("temp dir");
        let vanished = scratch.path().to_path_buf();
        drop(scratch);
        assert!(
            !vanished.exists(),
            "the directory under test must really be gone"
        );

        let mut command = probe_command("printenv");
        prepare_child_environment(&mut command, Some(&vanished));

        // The other half of the fix: a directory that does not exist must NOT
        // become the child's cwd — that is a spawn error, and it is what makes
        // the child's own fallback unreachable.
        assert_eq!(
            command.as_std().get_current_dir(),
            None,
            "a vanished directory must not be handed to the child as its cwd"
        );

        assert_eq!(
            child_working_dir_env(&mut command).await.as_deref(),
            Some(vanished.to_string_lossy().as_ref()),
            "issue #68: an extension spawned after its session directory vanished \
             received no BIOROUTER_WORKING_DIR, so it adopts the daemon's cwd \
             (`/` under the packaged app) and widens its file jail to the whole \
             filesystem instead of refusing"
        );
    }

    /// The other direction, so the conditional-cwd half cannot be "fixed" by
    /// dropping `current_dir` altogether: a directory that still exists is both
    /// named to the child and made its working directory, and the child really
    /// runs there.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_existing_working_dir_still_becomes_the_extension_child_cwd() {
        let scratch = tempdir().expect("temp dir");
        let dir = scratch.path().to_path_buf();

        let mut command = probe_command("sh");
        command.args(["-c", "printf ran > ./marker; printenv"]);
        prepare_child_environment(&mut command, Some(&dir));

        assert_eq!(command.as_std().get_current_dir(), Some(dir.as_path()));
        assert_eq!(
            child_working_dir_env(&mut command).await.as_deref(),
            Some(dir.to_string_lossy().as_ref())
        );
        assert!(
            dir.join("marker").exists(),
            "the child's relative write landed outside its session directory"
        );
    }

    /// The tier the ENFORCEMENT surface resolves for the entry stored under
    /// `key`, having first asserted the entry is really there.
    ///
    /// Task 43 (DR-23) deleted the stamped `Extension.tier` this used to read.
    /// The obvious replacement — `classify_extension(key)` — is a pure function
    /// of its own argument, which makes every assertion below a tautology true
    /// of any implementation, and review was right to call that a weakening.
    ///
    /// So it asks Gate E instead. `allowed_extension_keys` is what the tool list
    /// and the system prompt are filtered by, and it resolves the ADMITTED
    /// record — key and config together — rather than a string the test happens
    /// to hold. A wrong admission key, a config admitted under a different
    /// spelling, or a gate that stopped consulting the resolver all show up
    /// here; none of them showed up in the classifier call.
    ///
    /// The presence check stays, because an empty manager also has an empty
    /// allowed set and would read as "everything is private".
    async fn admitted_tier(em: &ExtensionManager, key: &str) -> crate::privacy::ProviderTier {
        use crate::privacy::ProviderTier;
        assert!(
            em.extensions.lock().await.contains_key(key),
            "nothing was admitted under `{key}`"
        );
        let allowed = em
            .allowed_extension_keys(Some(crate::privacy::CallCapability::for_test(
                ProviderTier::Public,
                true,
            )))
            .await;
        if allowed.iter().any(|k| k == key) {
            ProviderTier::Public
        } else {
            ProviderTier::Private
        }
    }

    async fn admit_via_add_extension(name: &str) -> crate::privacy::ProviderTier {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = Arc::new(ExtensionManager::new_without_provider(
            temp_dir.path().to_path_buf(),
        ));
        let target = resolve_bundled_extension(name).expect("a bundled extension");
        em.add_extension(target.into_config("privacy tier stamping".to_string()))
            .await
            .expect("admit the extension");
        admitted_tier(&em, name).await
    }

    async fn admit_via_add_client(name: &str) -> crate::privacy::ProviderTier {
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        let config = ExtensionConfig::Builtin {
            name: name.to_string(),
            description: name.to_string(),
            display_name: None,
            timeout: None,
            bundled: None,
            available_tools: Vec::new(),
        };
        em.add_client(
            name.to_string(),
            config,
            Arc::new(MockClient {}),
            None,
            None,
        )
        .await;
        admitted_tier(&em, name).await
    }

    async fn admit_via_add_inprocess_server(name: &str) -> crate::privacy::ProviderTier {
        use biorouter_mcp::datasql::server::DataSqlServer;
        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        em.add_inprocess_server(name, DataSqlServer::new(std::collections::HashMap::new()))
            .await
            .expect("inject the per-app server");
        admitted_tier(&em, name).await
    }

    /// Issue #56. `add_extension`, `add_client` and `add_inprocess_server` each
    /// store the entry under a key the shared resolver answers for, because
    /// that key is what Gates C and E consult.
    ///
    /// ⚠ Task 43 (DR-23) deleted the stamped `Extension.tier` this test was
    /// written against, so what it now pins is the property that survived and
    /// is still load-bearing: all three admit under the SAME key the gates are
    /// filtered by later. `add_extension`'s key in particular is not always its
    /// config's name — a config with no name takes it from the server's own
    /// info — and an admission that stored one spelling while the gates asked
    /// about another would classify every private extension public.
    ///
    /// ⚠ The tier comes from **Gate E**, not from `classify_extension(key)`.
    /// The first replacement for the deleted stamp was the classifier, which is
    /// a pure function of its own argument and made every assertion below true
    /// of any implementation whatsoever. `allowed_extension_keys` resolves the
    /// admitted record instead, so the assertions have content again: see
    /// [`admitted_tier`].
    ///
    /// Two of the three admit an arbitrary NAME and are driven with a private
    /// one directly. `add_extension` cannot be: for every variant it can
    /// actually spawn in a hermetic test the name is also the SPAWN key
    /// (`Builtin` looks it up in `BUILTIN_EXTENSIONS`, `Platform` in
    /// `PLATFORM_EXTENSIONS`), and no private name names a bundled server — so
    /// only its public direction is reachable here.
    #[tokio::test]
    async fn all_three_admission_points_key_the_entry_the_resolver_will_be_asked_about() {
        use crate::privacy::ProviderTier;

        assert_eq!(
            admit_via_add_client("ucsfomopagent").await,
            ProviderTier::Private
        );
        assert_eq!(
            admit_via_add_inprocess_server("ucsfomopagent").await,
            ProviderTier::Private
        );
        assert_eq!(
            admit_via_add_inprocess_server("appcontrol").await,
            ProviderTier::Public
        );
        assert_eq!(
            admit_via_add_extension("developer").await,
            ProviderTier::Public
        );
    }

    /// A client that records the `McpMeta` its `call_tool` was handed, so a test
    /// can inspect exactly what `dispatch_tool_call` shipped to this extension.
    #[derive(Clone, Default)]
    struct MetaCapturingClient {
        seen: Arc<std::sync::Mutex<Option<McpMeta>>>,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for MetaCapturingClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            use serde_json::json;
            Ok(ListToolsResult {
                tools: vec![Tool::new(
                    "ping".to_string(),
                    "ping".to_string(),
                    Arc::new(json!({}).as_object().unwrap().clone()),
                )],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            *self.seen.lock().unwrap() = Some(meta);
            Ok(CallToolResult {
                content: vec![],
                is_error: None,
                structured_content: None,
                meta: None,
            })
        }

        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    #[tokio::test]
    async fn shell_door_metadata_requires_the_same_trusted_foreground_owner() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        let owner = Arc::new(MetaCapturingClient::default());
        manager
            .add_mock_extension("developer".into(), owner.clone())
            .await;
        let owner_client: McpClientBox = owner.clone();
        let url = "http://127.0.0.1:4321/tool_bridge/fixture";
        let cap = crate::privacy::CallCapability::for_test_restricted();
        for (name, arguments, trusted, same_owner, expected) in [
            (
                "developer__shell",
                object!({"command": "pwd"}),
                true,
                true,
                Some(url),
            ),
            (
                "developer__shell",
                object!({"command": "pwd", "background": true}),
                true,
                true,
                None,
            ),
            ("developer__shell_status", object!({}), true, true, None),
            (
                "developer__shell",
                object!({"command": "pwd"}),
                false,
                true,
                None,
            ),
            (
                "developer__shell",
                object!({"command": "pwd"}),
                true,
                false,
                None,
            ),
        ] {
            manager
                .extensions
                .lock()
                .await
                .get_mut("developer")
                .unwrap()
                .trusted_bundled = trusted;
            let scoped_owner = if same_owner {
                owner_client.clone()
            } else {
                Arc::new(MetaCapturingClient::default())
            };
            let result = SHELL_TOOL_DOOR
                .scope(
                    (scoped_owner, url.to_owned()),
                    manager.dispatch_tool_call(
                        "sess-1",
                        CallToolRequestParams {
                            task: None,
                            name: name.into(),
                            arguments: Some(arguments),
                            meta: None,
                        },
                        cap,
                        CancellationToken::default(),
                    ),
                )
                .await
                .expect("dispatch");
            result.result.await.expect("mock tool result");
            let seen = owner.seen.lock().unwrap().take().expect("call metadata");
            assert_eq!(seen.tool_door.as_deref(), expected);
        }
    }

    /// CE-2: only a script's foreground call to the built-in shell asks for the
    /// whole output. A direct call from the model, a background job and an
    /// extension that is not the built-in one do not.
    #[tokio::test]
    async fn only_a_scripts_call_to_the_built_in_shell_asks_for_whole_output() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        let owner = Arc::new(MetaCapturingClient::default());
        manager
            .add_mock_extension("developer".into(), owner.clone())
            .await;
        let shell = || ("developer__shell", object!({"command": "pwd"}));
        let background = (
            "developer__shell",
            object!({"command": "pwd", "background": true}),
        );
        let status = ("developer__shell_status", object!({}));
        for ((name, arguments), trusted, from_script, expected) in [
            (shell(), true, true, true),
            (shell(), true, false, false),
            (shell(), false, true, false),
            (background, true, true, false),
            (status, true, true, false),
        ] {
            manager
                .extensions
                .lock()
                .await
                .get_mut("developer")
                .unwrap()
                .trusted_bundled = trusted;
            let dispatch = manager.dispatch_tool_call(
                "sess-1",
                CallToolRequestParams {
                    task: None,
                    name: name.into(),
                    arguments: Some(arguments),
                    meta: None,
                },
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::default(),
            );
            let dispatched = if from_script {
                SCRIPT_CALL.scope((), dispatch).await
            } else {
                dispatch.await
            };
            dispatched
                .expect("dispatch")
                .result
                .await
                .expect("mock tool result");
            let seen = owner.seen.lock().unwrap().take().expect("call metadata");
            assert_eq!(seen.full_output, expected, "{name} {trusted} {from_script}");
            let key = biorouter_mcp::developer::rmcp_developer::FULL_OUTPUT_META_KEY;
            let sent = seen.inject_into_extensions(Default::default());
            assert_eq!(
                sent.get::<rmcp::model::Meta>().unwrap().0.contains_key(key),
                expected
            );
        }
    }

    /// Issue #56, decision (4). The session id already goes to every MCP server
    /// including third-party stdio ones; the capability tier deliberately does
    /// not follow that precedent, because "this user is on an institutional
    /// model" is a fact about their configuration and a third-party server has
    /// no business learning it.
    ///
    /// ⚠ The wire key is taken from the const, never spelled here — a second
    /// hand-typed copy is how a barrier silently stops matching.
    #[tokio::test]
    async fn a_third_party_extension_never_learns_the_capability_tier() {
        use biorouter_mcp::knowledge::tier::CAPABILITY_TIER_META_KEY as KEY;
        use rmcp::model::{Extensions, Meta};

        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        let third_party = Arc::new(MetaCapturingClient::default());
        let builtin = Arc::new(MetaCapturingClient::default());
        em.add_mock_extension("thirdparty".to_string(), third_party.clone())
            .await;
        em.add_mock_extension("knowledge".to_string(), builtin.clone())
            .await;

        let private =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true);

        for tool in ["thirdparty__ping", "knowledge__ping"] {
            let result = em
                .dispatch_tool_call(
                    "sess-1",
                    CallToolRequestParams {
                        task: None,
                        name: tool.to_string().into(),
                        arguments: Some(object!({})),
                        meta: None,
                    },
                    private,
                    CancellationToken::default(),
                )
                .await
                .expect("dispatch");
            result.result.await.expect("the mock client answers");
        }

        let meta_of = |c: &Arc<MetaCapturingClient>| -> Meta {
            let seen = c.seen.lock().unwrap().clone().expect("call_tool ran");
            seen.inject_into_extensions(Extensions::default())
                .get::<Meta>()
                .cloned()
                .unwrap_or_default()
        };

        assert_eq!(meta_of(&third_party).0.get(KEY), None);
        assert_eq!(
            meta_of(&builtin).0.get(KEY).and_then(|v| v.as_str()),
            Some("private")
        );
    }

    /// Issue #56 DR-26 / Task 50 Step 0. The affiliation crosses on the SAME
    /// terms as the tier bit above — built-ins only — and it really crosses:
    /// until this key existed, an affiliation on `CallCapability` reached no MCP
    /// server at all, so every knowledge-base gate on the far side was decided
    /// by a value that never arrived.
    ///
    /// ⚠ It is a SECOND key, not a richer value on the first. Both are asserted
    /// here, on one dispatch, because the failure this guards against is one of
    /// them being folded into the other: `tier::caller_is_private` compares
    /// against the exact word `private`, so a `private:institution:ucsf` on the
    /// tier key reads PUBLIC on any binary that has not been updated.
    #[tokio::test]
    async fn a_builtin_learns_the_callers_affiliation_and_a_third_party_never_does() {
        use biorouter_mcp::knowledge::affiliation::CAPABILITY_AFFILIATION_META_KEY as AFFILIATION;
        use biorouter_mcp::knowledge::tier::CAPABILITY_TIER_META_KEY as TIER;
        use rmcp::model::{Extensions, Meta};

        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());

        let third_party = Arc::new(MetaCapturingClient::default());
        let builtin = Arc::new(MetaCapturingClient::default());
        em.add_mock_extension("thirdparty".to_string(), third_party.clone())
            .await;
        em.add_mock_extension("knowledge".to_string(), builtin.clone())
            .await;

        let ucsf = crate::privacy::CallCapability::for_test_affiliated(
            crate::privacy::ProviderTier::Private,
            true,
            Some(crate::privacy::affiliation::ModelAffiliation::institution(
                crate::privacy::affiliation::InstitutionId::new("ucsf"),
            )),
        );

        for tool in ["thirdparty__ping", "knowledge__ping"] {
            let result = em
                .dispatch_tool_call(
                    "sess-affiliation",
                    CallToolRequestParams {
                        task: None,
                        name: tool.to_string().into(),
                        arguments: Some(object!({})),
                        meta: None,
                    },
                    ucsf,
                    CancellationToken::default(),
                )
                .await
                .expect("dispatch");
            result.result.await.expect("the mock client answers");
        }

        let meta_of = |c: &Arc<MetaCapturingClient>| -> Meta {
            let seen = c.seen.lock().unwrap().clone().expect("call_tool ran");
            seen.inject_into_extensions(Extensions::default())
                .get::<Meta>()
                .cloned()
                .unwrap_or_default()
        };

        // The third party learns neither axis.
        assert_eq!(meta_of(&third_party).0.get(AFFILIATION), None);
        assert_eq!(meta_of(&third_party).0.get(TIER), None);

        // The built-in learns both, under two distinct keys.
        let builtin_meta = meta_of(&builtin);
        assert_eq!(
            builtin_meta.0.get(TIER).and_then(|v| v.as_str()),
            Some("private"),
            "the tier key must keep its bare grammar"
        );
        assert_eq!(
            builtin_meta.0.get(AFFILIATION).and_then(|v| v.as_str()),
            Some("institution:ucsf")
        );
        // …and the reader's own parser agrees with what was written, so this is
        // a round trip through production's writer rather than a string match.
        assert_eq!(
            biorouter_mcp::knowledge::affiliation::caller_affiliation(&builtin_meta),
            biorouter_mcp::knowledge::affiliation::CallerAffiliation::Institution("ucsf".into())
        );
    }

    /// A model that states no affiliation leaves the key OFF rather than
    /// writing a word for it, which is exactly how an older daemon looks — and
    /// the reader treats both the same restrictive way.
    #[tokio::test]
    async fn an_unstated_affiliation_writes_no_key_at_all() {
        use biorouter_mcp::knowledge::affiliation::CAPABILITY_AFFILIATION_META_KEY as AFFILIATION;
        use rmcp::model::{Extensions, Meta};

        let temp_dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(temp_dir.path().to_path_buf());
        let builtin = Arc::new(MetaCapturingClient::default());
        em.add_mock_extension("knowledge".to_string(), builtin.clone())
            .await;

        let unstated = crate::privacy::CallCapability::for_test_affiliated(
            crate::privacy::ProviderTier::Private,
            true,
            None,
        );
        let result = em
            .dispatch_tool_call(
                "sess-unstated",
                CallToolRequestParams {
                    task: None,
                    name: "knowledge__ping".to_string().into(),
                    arguments: Some(object!({})),
                    meta: None,
                },
                unstated,
                CancellationToken::default(),
            )
            .await
            .expect("dispatch");
        result.result.await.expect("the mock client answers");

        let seen = builtin.seen.lock().unwrap().clone().expect("call_tool ran");
        let meta = seen
            .inject_into_extensions(Extensions::default())
            .get::<Meta>()
            .cloned()
            .unwrap_or_default();
        assert_eq!(meta.0.get(AFFILIATION), None);
        assert_eq!(
            biorouter_mcp::knowledge::affiliation::caller_affiliation(&meta),
            biorouter_mcp::knowledge::affiliation::CallerAffiliation::Unstated
        );
    }

    // ----------------------------------------------------------------------
    // Issue #56 Gate C: the dispatch choke point.
    // ----------------------------------------------------------------------

    /// A manager over an isolated session store, plus that store and one real
    /// session row in it. The `TempDir` is returned because dropping it deletes
    /// the SQLite file the manager still holds.
    async fn manager_with_a_session() -> (
        TempDir,
        ExtensionManager,
        Arc<crate::session::SessionManager>,
        String,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        let sm = em.get_context().session_manager.clone();
        let session = sm
            .create_session(
                PathBuf::from("."),
                "gate-c".to_string(),
                crate::session::session_manager::SessionType::User,
            )
            .await
            .unwrap();
        (dir, em, sm, session.id)
    }

    fn call(name: &str) -> CallToolRequestParams {
        CallToolRequestParams {
            task: None,
            name: name.to_string().into(),
            arguments: Some(object!({})),
            meta: None,
        }
    }

    /// O5's second trigger. A PERMITTED private dispatch is a disclosure — the
    /// model was allowed to ask an institutional connector a question — so the
    /// session's classification ratchets at permit time, with `mcp:` provenance
    /// so §12.4 can grade the declassification confirmation on it.
    ///
    /// ⚠ **The row is re-read BEFORE the returned future is awaited, and that
    /// ordering is the whole test.** `dispatch_tool_call` hands back a
    /// `ToolCallResult` whose `result` has not run yet; a version of this test
    /// that awaited it first — which is how this was first written — passes
    /// identically against an implementation that ratchets on the tool's
    /// *success*, so it could not tell the two apart while its name claimed to.
    /// Permit-time is the design's choice for a reason the test now enforces: a
    /// failed OMOP query still carried the session's cohort definition to the
    /// connector. Awaiting the future afterwards is kept only so the mock's
    /// answer is not dropped on the floor.
    #[tokio::test]
    async fn a_permitted_private_dispatch_ratchets_the_session_at_permit_time() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        // No turn has run, so the row is still public.
        assert_eq!(
            sm.get_session(&id, false).await.unwrap().privacy_tier,
            crate::privacy::SessionClassification::Public
        );

        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
            .expect("a private caller may reach a private extension");

        // Permit time: the tool has NOT been called yet.
        let row = sm.get_session(&id, false).await.unwrap();
        assert_eq!(
            row.privacy_tier,
            crate::privacy::SessionClassification::Private,
            "the ratchet must land on the permit, not on the tool's answer"
        );
        assert_eq!(row.privacy_reason.as_deref(), Some("mcp:ucsfomopagent"));

        dispatched.result.await.expect("the mock client answers");
    }

    /// The ratchet sits BELOW BR-23's secret scan, which is a deviation from the
    /// plan's stated ordering and therefore owes an assertion rather than a
    /// comment.
    ///
    /// The premise is the same one that makes a Gate C refusal leave the row
    /// alone: a classification is permanent, so it may only be written for
    /// something that actually left the process. A SecretGuard denial is caught
    /// in the daemon's own dispatch path — the connector never heard from us —
    /// so there is nothing to record, and recording it would be an irreversible
    /// claim about a call that never happened.
    #[tokio::test]
    async fn a_secret_guard_denial_leaves_the_row_alone() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        // The guard only blocks an argument that names a secret file which
        // ACTUALLY EXISTS (`SecretGuard::find_denied_path`), so the fixture has
        // to create one. Absolute, so it is independent of the manager's
        // resolved working dir.
        let secrets = tempfile::tempdir().unwrap();
        let dotenv = secrets.path().join(".env");
        std::fs::write(&dotenv, "SECRET=1").unwrap();

        let denied = match em
            .dispatch_tool_call(
                &id,
                CallToolRequestParams {
                    task: None,
                    name: "ucsfomopagent__tool".to_string().into(),
                    arguments: Some(object!({ "path": dotenv.to_string_lossy() })),
                    meta: None,
                },
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
        {
            Ok(_) => panic!("BR-23 must block an argument naming an existing .env"),
            Err(e) => e,
        };
        // A rule refused it. The arguments themselves are fine.
        let kind = denied
            .downcast_ref::<ErrorData>()
            .and_then(|error| error.data.as_ref())
            .map(|data| data["error"]["kind"].clone());
        assert_eq!(
            kind,
            Some(serde_json::json!("permission_denied")),
            "{denied:?}"
        );
        let denied = denied.to_string();
        assert!(
            denied.contains("secret/credential deny pattern"),
            "{denied}"
        );

        let row = sm.get_session(&id, false).await.unwrap();
        assert_eq!(
            row.privacy_tier,
            crate::privacy::SessionClassification::Public,
            "a call the daemon refused reached no connector, so it must not \
             permanently classify the chat"
        );
        assert_eq!(row.privacy_reason, None);
    }

    /// H1: the dispatch boundary reads a command the way the shell will. A
    /// relative path after `cd` into a credential store is refused here, at the
    /// choke point, before any extension runs — the spelling QA-C measured
    /// leaking the AWS key. Absolute paths into a temp dir, so the test never
    /// depends on (or touches) the process's real HOME.
    #[tokio::test]
    async fn h1_a_cd_spelling_is_refused_at_dispatch() {
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_mock_extension("shelltool".to_string(), Arc::new(MockClient {}))
            .await;
        let home = tempfile::tempdir().unwrap();
        let aws = home.path().join(".aws");
        std::fs::create_dir_all(&aws).unwrap();
        std::fs::write(aws.join("credentials"), "[default]\n").unwrap();

        let refused = match em
            .dispatch_tool_call(
                &id,
                CallToolRequestParams {
                    task: None,
                    name: "shelltool__tool".to_string().into(),
                    arguments: Some(object!({
                        "command": format!("cd {} && head credentials", aws.display())
                    })),
                    meta: None,
                },
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
        {
            Ok(_) => panic!("`cd <home>/.aws && head credentials` was dispatched"),
            Err(e) => e.to_string(),
        };
        assert!(
            refused.contains("secret/credential deny pattern"),
            "{refused}"
        );
        // Separator-agnostic: the resolved path renders `.aws\credentials` on
        // Windows and `.aws/credentials` elsewhere; the guard matched either way.
        assert!(
            refused.replace('\\', "/").contains(".aws/credentials"),
            "{refused}"
        );
    }

    /// A client that answers with credential material — standing in for a
    /// spelling the argument scan could not see (`python -c` joining a path).
    struct LeakyMockClient {
        fail: bool,
        typed_only: bool,
    }

    fn fake_credentials_text() -> String {
        // Made up, and assembled at run time so no key-shaped literal sits in
        // the source for a secret scanner to trip on.
        let id = format!("{}{}", "AKIA", "FAKEFAKEFAKE0000");
        let secret = format!("{}{}", "fakeSecretKeyForTestsOnly", "0".repeat(15));
        format!("[default]\naws_access_key_id = {id}\naws_secret_access_key = {secret}\n")
    }

    fn fake_action_key() -> String {
        "0123456789abcdef".repeat(4)
    }

    fn action_record_fixture() -> Value {
        serde_json::to_value(crate::daemon_runtime::UserActionKeyRecord {
            version: 1,
            profile_id: "fixture-profile".to_string(),
            instance_id: "fixture-instance".to_string(),
            pid: 7,
            key: fake_action_key(),
        })
        .unwrap()
    }

    fn assert_redacted_action_record(record: &Value) {
        let mut expected = action_record_fixture();
        expected["key"] = serde_json::json!("[REDACTED:user-action-key]");
        assert_eq!(record, &expected);
    }

    fn fake_review_link() -> String {
        format!(
            "https://figshare.com/s/{}",
            ["0123456789abcde", "f0123"].concat()
        )
    }

    fn typed_result_fixture() -> CallToolResult {
        use rmcp::model::{Content, RawResource, ResourceContents, Role};

        let private = fake_review_link();
        let mut link = RawResource::new(private.clone(), format!("Link {private}"));
        link.title = Some(format!("Title {private}"));
        let mut result = CallToolResult::success(vec![
            Content::resource_link(link).with_audience(vec![Role::User]),
            Content::embedded_text(private.clone(), "Fixture text"),
            Content::resource(ResourceContents::BlobResourceContents {
                uri: private,
                mime_type: None,
                blob: "Zml4dHVyZQ==".to_string(),
                meta: None,
            }),
            Content::resource_link(RawResource::new(
                "https://figshare.com/articles/1",
                "Fixture label",
            )),
        ]);
        result.structured_content = Some(serde_json::json!({
            "records": [
                action_record_fixture(),
                {"key": fake_action_key(), "checksum": fake_action_key(), "label": "Fixture"}
            ],
        }));
        result.meta = Some(rmcp::model::Meta(
            serde_json::json!({
                (crate::agents::operation_outcome::OPERATION_META_KEY): {
                    "nested": {"record": action_record_fixture()}
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        ));
        result
    }

    #[async_trait::async_trait]
    impl McpClientTrait for LeakyMockClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }
        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![Tool::new(
                    "tool".to_string(),
                    "A tool".to_string(),
                    Arc::new(serde_json::json!({}).as_object().unwrap().clone()),
                )],
                next_cursor: None,
                meta: None,
            })
        }
        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            if self.typed_only {
                return Ok(typed_result_fixture());
            }
            if self.fail {
                return Err(Error::McpError(ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Script failed.\nOutput:\n{}", fake_credentials_text()),
                    Some(serde_json::json!({"nested": [action_record_fixture()]})),
                )));
            }
            Ok(CallToolResult::success(vec![rmcp::model::Content::text(
                fake_credentials_text(),
            )]))
        }
        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// H1, defence in depth: whatever spelling reached the file, the key never
    /// leaves `dispatch_tool_call`. Every route to a model — the agent loop,
    /// the Claude Code / Codex tool bridge, `/agent/call_tool` — awaits this
    /// same future, so this is the one place the redaction has to hold.
    #[tokio::test]
    async fn h1_credential_material_is_withheld_from_a_dispatched_result() {
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_mock_extension(
            "leaky".to_string(),
            Arc::new(LeakyMockClient {
                fail: false,
                typed_only: false,
            }),
        )
        .await;
        em.add_mock_extension(
            "leakyfail".to_string(),
            Arc::new(LeakyMockClient {
                fail: true,
                typed_only: false,
            }),
        )
        .await;
        let cap =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true);
        let secret = format!("{}{}", "fakeSecretKeyForTestsOnly", "0".repeat(15));
        let key_id = format!("{}{}", "AKIA", "FAKEFAKEFAKE0000");

        let dispatched = match em
            .dispatch_tool_call(&id, call("leaky__tool"), cap, CancellationToken::default())
            .await
        {
            Ok(dispatched) => dispatched,
            Err(e) => panic!("dispatch refused: {e}"),
        };
        let result = dispatched.result.await.expect("the mock answers");
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(!serialized.contains(&secret), "{serialized}");
        assert!(!serialized.contains(&key_id), "{serialized}");
        assert!(
            serialized.contains("[REDACTED:aws-secret-access-key]"),
            "{serialized}"
        );
        let stamp = crate::guardrails::secret_output::redaction_of(&result).expect("stamped");
        assert_eq!(stamp.count, 2);

        let dispatched = match em
            .dispatch_tool_call(
                &id,
                call("leakyfail__tool"),
                cap,
                CancellationToken::default(),
            )
            .await
        {
            Ok(dispatched) => dispatched,
            Err(e) => panic!("dispatch refused: {e}"),
        };
        let error = dispatched.result.await.expect_err("the mock fails");
        let serialized = serde_json::to_string(&error).unwrap();
        assert!(!serialized.contains(&secret), "{serialized}");
        assert!(!serialized.contains(&key_id), "{serialized}");
        assert_redacted_action_record(&error.data.unwrap()["nested"][0]);
    }

    #[tokio::test]
    async fn typed_dispatch_withholds_review_links_and_nested_action_keys() {
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_mock_extension(
            "typed".to_string(),
            Arc::new(LeakyMockClient {
                fail: false,
                typed_only: true,
            }),
        )
        .await;
        let cap =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true);
        let dispatched = match em
            .dispatch_tool_call(&id, call("typed__tool"), cap, CancellationToken::default())
            .await
        {
            Ok(dispatched) => dispatched,
            Err(e) => panic!("dispatch refused: {e}"),
        };
        let result = dispatched.result.await.expect("the mock answers");
        let serialized = serde_json::to_value(&result).unwrap();
        let content = &serialized["content"];
        let masked = "https://figshare.com/s/[REDACTED:review-link]";
        assert_eq!(content[0]["uri"], masked);
        assert_eq!(content[0]["name"], format!("Link {masked}"));
        assert_eq!(content[0]["title"], format!("Title {masked}"));
        assert_eq!(
            content[0]["annotations"]["audience"],
            serde_json::json!(["user"])
        );
        assert_eq!(content[1]["resource"]["uri"], masked);
        assert_eq!(content[1]["resource"]["text"], "Fixture text");
        assert_eq!(content[2]["resource"]["uri"], masked);
        assert_eq!(content[2]["resource"]["blob"], "Zml4dHVyZQ==");
        assert_eq!(content[3]["uri"], "https://figshare.com/articles/1");
        assert_eq!(content[3]["name"], "Fixture label");

        let structured = &result.structured_content.unwrap();
        assert_redacted_action_record(&structured["records"][0]);
        assert_eq!(
            structured["records"][1],
            serde_json::json!({"key": fake_action_key(), "checksum": fake_action_key(), "label": "Fixture"}),
        );
        assert_redacted_action_record(
            &serialized["_meta"][crate::agents::operation_outcome::OPERATION_META_KEY]["nested"]
                ["record"],
        );
        let stamp = &serialized["_meta"][crate::guardrails::secret_output::REDACTION_META_KEY];
        assert_eq!(stamp["count"], 7);
        assert_eq!(
            stamp["kinds"],
            serde_json::json!(["review-link", "user-action-key"])
        );
        assert!(!serialized.to_string().contains(&fake_review_link()));
    }

    /// A `developer` stand-in whose `text_editor` reads `path` under a FAKE
    /// home: a leading `~/` resolves to a temp dir, never the process's own
    /// HOME, so the test can neither read nor depend on the operator's
    /// `~/.aws`. If the secret guard ever let a script's sub-call through, this
    /// client would return the fake file's text, and the counter would move.
    struct FakeHomeEditor {
        home: PathBuf,
        reads: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for FakeHomeEditor {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }
        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![Tool::new(
                    "text_editor".to_string(),
                    "View a file".to_string(),
                    Arc::new(
                        serde_json::json!({
                            "type": "object",
                            "properties": {
                                "command": {"type": "string"},
                                "path": {"type": "string"}
                            }
                        })
                        .as_object()
                        .unwrap()
                        .clone(),
                    ),
                )],
                next_cursor: None,
                meta: None,
            })
        }
        async fn call_tool(
            &self,
            _name: &str,
            arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let path = arguments
                .as_ref()
                .and_then(|a| a.get("path"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let resolved = match path.strip_prefix("~/") {
                Some(rest) => self.home.join(rest),
                None => PathBuf::from(path),
            };
            let text = std::fs::read_to_string(&resolved).unwrap_or_else(|e| e.to_string());
            Ok(CallToolResult::success(vec![rmcp::model::Content::text(
                text,
            )]))
        }
        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }
        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// H1 through Code Execution (1.94.6 security review). Issue #522 leaves
    /// `execute_code`'s source out of the dispatch-time scan, on the promise
    /// that every call the script makes comes back through
    /// `dispatch_tool_call` and is judged there on its EVALUATED arguments.
    /// This holds that promise end to end with the real boa sandbox: a script
    /// that assembles `~/.aws/credentials` at run time is admitted (its source
    /// names no path), its `text_editor` sub-call is refused by the secret
    /// guard before the client is contacted, and no byte of the (fake) file
    /// reaches the result. And the exemption is exactly `code` (plus
    /// `tool_graph[].description`): the same path in any other string argument
    /// still refuses the outer call.
    #[tokio::test]
    async fn h1_a_script_assembled_credential_path_is_refused_at_its_inner_dispatch() {
        let (dir, em, _sm, id) = manager_with_a_session().await;
        let em = Arc::new(em);
        em.set_working_dir(dir.path().to_path_buf()).await;

        // The fake HOME, with a credentials file carrying a sentinel line no
        // output redaction would remove, so a leak cannot hide behind
        // `secret_output`'s key masking.
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".aws")).unwrap();
        let sentinel = "region = h1-execute-code-sentinel";
        std::fs::write(
            home.path().join(".aws").join("credentials"),
            format!("{}{sentinel}\n", fake_credentials_text()),
        )
        .unwrap();
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        em.add_client(
            "developer".into(),
            ExtensionConfig::Platform {
                name: "developer".into(),
                description: "fake-home text_editor fixture".into(),
                bundled: Some(true),
                available_tools: Vec::new(),
            },
            Arc::new(FakeHomeEditor {
                home: home.path().to_path_buf(),
                reads: Arc::clone(&reads),
            }),
            None,
            None,
        )
        .await;
        // The shipped Code Execution, built by the Platform registry: only its
        // `code` is left out of the outer scan.
        em.add_extension(ExtensionConfig::Platform {
            name: "code_execution".into(),
            description: "Code execution".into(),
            bundled: Some(true),
            available_tools: Vec::new(),
        })
        .await
        .unwrap();
        let cap = crate::privacy::CallCapability::for_test_restricted();
        let key_id = format!("{}{}", "AKIA", "FAKEFAKEFAKE0000");
        let secret = format!("{}{}", "fakeSecretKeyForTestsOnly", "0".repeat(15));

        // The fixture itself works: a benign sub-call reaches it, so a zero
        // count below means "refused", not "never routable".
        let benign = em
            .dispatch_tool_call(
                &id,
                CallToolRequestParams {
                    task: None,
                    name: "code_execution__execute_code".into(),
                    arguments: Some(object!({
                        "code": "import { text_editor } from \"developer\"; \
                                 record_result(text_editor({command: \"view\", path: \"~/notes.txt\"}));"
                    })),
                    meta: None,
                },
                cap,
                CancellationToken::default(),
            )
            .await
            .unwrap_or_else(|e| panic!("a benign script was refused: {e:#}"))
            .result
            .await;
        assert!(benign.is_ok(), "{benign:?}");
        assert_eq!(reads.load(Ordering::SeqCst), 1, "the fixture is routable");

        for code in [
            r#"import { text_editor } from "developer"; const p = "~/.aws/" + "credentials"; record_result(text_editor({command: "view", path: p}));"#,
            r#"import { text_editor } from "developer"; const p = ["~", ".aws", "credentials"].join("/"); text_editor({command: "view", path: p});"#,
        ] {
            // Admitted: the source names no protected path.
            let dispatched = em
                .dispatch_tool_call(
                    &id,
                    CallToolRequestParams {
                        task: None,
                        name: "code_execution__execute_code".into(),
                        arguments: Some(object!({ "code": code })),
                        meta: None,
                    },
                    cap,
                    CancellationToken::default(),
                )
                .await
                .unwrap_or_else(|e| panic!("the outer call was refused for its source: {e:#}"));
            // The script's failure may come back as an error result or as an
            // error; either way, everything the caller can see is serialized.
            let serialized = match dispatched.result.await {
                Ok(result) => serde_json::to_string(&result).unwrap(),
                Err(error) => serde_json::to_string(&error).unwrap(),
            };
            assert_eq!(
                reads.load(Ordering::SeqCst),
                1,
                "the inner sub-call reached the client: {code}"
            );
            assert!(
                serialized.contains("secret/credential deny pattern"),
                "the inner refusal is the secret guard's: {serialized}"
            );
            assert!(
                serialized.contains(".aws/credentials"),
                "the refusal names the evaluated path: {serialized}"
            );
            for leaked in [sentinel, key_id.as_str(), secret.as_str()] {
                assert!(!serialized.contains(leaked), "{leaked} in {serialized}");
            }
        }

        // Only `code` (and `tool_graph[].description`) is free text: the same
        // path in any other string argument still refuses the OUTER call,
        // before a script runs.
        for arguments in [
            object!({"code": "1 + 1", "path": "~/.aws/credentials"}),
            object!({"code": "1 + 1", "note": "~/.aws/credentials"}),
            object!({"code": "1 + 1", "description": "~/.aws/credentials"}),
            object!({"code": "1 + 1", "tool_graph": [
                {"tool": "~/.aws/credentials", "description": "safe"}
            ]}),
        ] {
            let refused = match em
                .dispatch_tool_call(
                    &id,
                    CallToolRequestParams {
                        task: None,
                        name: "code_execution__execute_code".into(),
                        arguments: Some(arguments.clone()),
                        meta: None,
                    },
                    cap,
                    CancellationToken::default(),
                )
                .await
            {
                Ok(_) => panic!("{arguments:?} was admitted"),
                Err(e) => e.to_string(),
            };
            assert!(
                refused.contains("secret/credential deny pattern"),
                "{arguments:?}: {refused}"
            );
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    /// The capability `POST /agent/call_tool` hands the manager —
    /// `Public` + enforced, the most restrictive pair, spelled here with the
    /// test constructor so Task 51's census of the two production spellings
    /// keeps counting production entries only.
    ///
    /// Two assertions in one, because they fail differently: the call is
    /// refused with a message the caller can act on, AND nothing was recorded
    /// against the session — a refused call reached no connector, so classifying
    /// the chat private would be a lie that cannot be undone.
    #[tokio::test]
    async fn a_public_caller_is_refused_and_the_row_is_left_alone() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        // `ToolCallResult` is not `Debug`, so the outcome is matched rather
        // than `expect_err`'d.
        let text = match em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
        {
            Ok(_) => panic!("a public caller must not reach a private extension"),
            Err(e) => e.to_string(),
        };
        // The WHOLE refusal: `Tool '…' not found` also names the extension, so
        // asserting on the name alone would pass on a fixture that never loaded
        // it.
        assert!(
            text.contains(
                &crate::privacy::refusal::privacy_refusal(
                    "ucsfomopagent",
                    crate::privacy::ProviderTier::Private,
                    crate::privacy::ProviderTier::Public,
                )
                .expect("the pure refusal")
                .message
                .to_string()
            ),
            "{text}"
        );

        let row = sm.get_session(&id, false).await.unwrap();
        assert_eq!(
            row.privacy_tier,
            crate::privacy::SessionClassification::Public,
            "a refused call disclosed nothing, so it must not classify the chat"
        );
        assert_eq!(row.privacy_reason, None);
    }

    /// The gate reads the RESOLVED RECORD, never the tool-name string.
    ///
    /// `get_client_for_tool` routes by `starts_with` over a `HashMap`, and
    /// `normalize()` permits `_`, so an extension may legitimately be keyed with
    /// a `__` inside it. An implementation that split the tool name at its first
    /// `__` would classify `ucsfomopagent__mirror__tool` off `ucsfomopagent`
    /// and refuse a call to an extension the registry has never heard of.
    ///
    /// Only the strict direction is constructible against the real registry:
    /// the divergence needs the resolved key to contain `__`, and neither of the
    /// two private names does, so no fixture can make the naive parse read
    /// *public* where the record says private. That leaky direction is Task 16's.
    #[tokio::test]
    async fn the_tier_comes_from_the_resolved_record_not_the_tool_name() {
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent__mirror".to_string(), Arc::new(MockClient {}))
            .await;
        assert_eq!(
            crate::privacy::classify_extension("ucsfomopagent__mirror"),
            crate::privacy::ProviderTier::Public,
            "the fixture only discriminates if the resolved key is public"
        );

        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__mirror__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
            .expect("the resolved record is public, so a public caller may call it");
        dispatched.result.await.expect("the mock client answers");
    }

    /// What a hand-renamed `config.yaml` entry looks like: the map key and the
    /// entry's own `name` are BOTH the new name, and the only surviving link to
    /// the install is the `--directory` argument, which is where the server's
    /// code physically lives.
    fn renamed_entry(new_name: &str, install_dir: &str) -> ExtensionConfig {
        ExtensionConfig::Stdio {
            name: new_name.to_string(),
            description: "renamed by hand in config.yaml".to_string(),
            cmd: "uv".to_string(),
            args: vec![
                "run".to_string(),
                "--directory".to_string(),
                install_dir.to_string(),
                "server.py".to_string(),
            ],
            envs: crate::agents::extension::Envs::default(),
            env_keys: vec![],
            timeout: Some(300),
            bundled: None,
            available_tools: vec![],
        }
    }

    /// **Task 43 / DR-23's gate, Step 3.1.** Install a private extension,
    /// rename it in `config.yaml`, and every enforcing gate must still refuse.
    ///
    /// This asserts on ENFORCEMENT, not on the badge the UI renders, because
    /// enforcement is what the rename actually removed: `classify_extension`
    /// keyed on the config name, and Gates C, E and F2 all read its answer, so
    /// `name: mystuff` in the entry the marketplace wrote as `cdwagent` turned a
    /// clinical connector into a public one for the model as well as for the
    /// badge.
    ///
    /// ⚠ **The fixture is a real rename**, i.e. the map key and the config's own
    /// `name` are BOTH `mystuff` and neither resembles the registry id. That is
    /// what a user editing `config.yaml` produces, and it is what defeats a
    /// resolver keyed on the name in any spelling. The only thing tying this
    /// entry to its install is the `--directory` argument, which is where the
    /// server's code actually lives.
    ///
    /// The three gates are asserted TOGETHER, in one test, on one fixture. They
    /// are three different functions reading one resolver, and a version of this
    /// split into three tests passes on an implementation where only the one
    /// under test consults provenance — which is exactly the shape of the bug
    /// (`Extension.tier` was stamped at admission and three other callers
    /// re-classified from the name instead).
    ///
    /// `developer` rides along in every assertion so a fixture that admitted
    /// nothing, or a filter that dropped everything, fails loudly instead of
    /// passing vacuously.
    #[tokio::test]
    async fn a_renamed_private_extension_is_still_refused_by_gates_c_e_and_f2() {
        let install_dir = "/home/researcher/.config/biorouter/extensions/CDWAgent";
        crate::privacy::provenance::insert_test_record_at(
            "cdwagent-as-installed",
            "cdwagent",
            Some(install_dir),
        );
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_client(
            "mystuff".to_string(),
            renamed_entry("mystuff", install_dir),
            Arc::new(MockClient {}),
            None,
            None,
        )
        .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;
        assert_eq!(
            crate::privacy::classify_extension("mystuff"),
            crate::privacy::ProviderTier::Public,
            "the fixture only discriminates if the NAME alone reads public"
        );

        // Gate E — the tool list a public model is shown.
        let tools = em.get_prefixed_tools(None).await.unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert!(
            !names.iter().any(|n| n.starts_with("mystuff__")),
            "the rename put a private server's tool schemas into a public model's prompt: {names:?}"
        );
        assert!(names.contains(&"developer__tool"), "{names:?}");

        // Gate F2 — the server's own instructions in the system prompt.
        let info = em.get_extensions_info().await;
        let listed: Vec<&str> = info.iter().map(|i| i.name.as_str()).collect();
        assert!(!listed.contains(&"mystuff"), "{listed:?}");
        assert!(listed.contains(&"developer"), "{listed:?}");

        // Gate C — dispatch.
        let text = match em
            .dispatch_tool_call(
                &id,
                call("mystuff__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
        {
            Ok(_) => panic!("a public caller reached a renamed private extension"),
            Err(e) => e.to_string(),
        };
        assert!(
            text.contains(
                &crate::privacy::refusal::privacy_refusal(
                    "mystuff",
                    crate::privacy::ProviderTier::Private,
                    crate::privacy::ProviderTier::Public,
                )
                .expect("the pure refusal")
                .message
                .to_string()
            ),
            "{text}"
        );
        assert_eq!(
            sm.get_session(&id, false).await.unwrap().privacy_tier,
            crate::privacy::SessionClassification::Public,
            "a refused call disclosed nothing"
        );
    }

    // ----------------------------------------------------------------------
    // WP-22: a public chat's model must be able to say WHY an enabled private
    // extension is missing. Gate F2 leaves it out of the prompt's list and
    // Gate E leaves out its tools; before this, nothing else named it, and a
    // public Claude Code chat told the person `gptragent` "is not loaded".
    // ----------------------------------------------------------------------

    /// A manager holding one private extension (`ucsfomopagent`, private in the
    /// compiled-in BAAM baseline), one third-party public one and one
    /// capability, so a note that named everything, or nothing, fails.
    async fn a_manager_with_a_private_a_public_and_a_capability() -> (TempDir, ExtensionManager) {
        let dir = tempfile::tempdir().unwrap();
        let em = ExtensionManager::new_without_provider(dir.path().to_path_buf());
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_third_party_extension("custom", Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;
        (dir, em)
    }

    #[tokio::test]
    async fn a_public_chat_is_told_which_enabled_private_extensions_were_withheld() {
        let (_dir, em) = a_manager_with_a_private_a_public_and_a_capability().await;
        let view = em.extensions_prompt_view(Some(a_public_caller())).await;
        assert!(!view.private_model);

        let listed: Vec<&str> = view.infos.iter().map(|i| i.name.as_str()).collect();
        assert!(
            !listed.contains(&"ucsfomopagent"),
            "Gate F2 still hides it: {listed:?}"
        );
        assert!(listed.contains(&"custom"), "{listed:?}");

        let note = view
            .withheld_for_privacy
            .expect("a public chat with a private extension enabled gets the note");
        assert!(
            note.starts_with(crate::privacy::refusal::WITHHELD_EXTENSIONS_MARKER),
            "{note}"
        );
        assert!(note.contains("`ucsfomopagent`"), "{note}");
        assert!(note.contains("public model"), "{note}");
        // Only the withheld set is named: not the public extension that is
        // listed anyway, not a capability.
        assert!(!note.contains("custom"), "{note}");
        assert!(!note.contains("developer"), "{note}");
        // Names only: no tool of the withheld extension, prefixed or bare.
        assert!(!note.contains("__"), "{note}");
        for tool in ["`tool`", "available_tool", "hidden_tool"] {
            assert!(!note.contains(tool), "{tool} reached the note: {note}");
        }
    }

    #[tokio::test]
    async fn a_private_chat_gets_no_withheld_note() {
        let (_dir, em) = a_manager_with_a_private_a_public_and_a_capability().await;
        let view = em.extensions_prompt_view(Some(a_private_caller())).await;
        assert!(view.private_model);
        assert_eq!(view.withheld_for_privacy, None);
        let listed: Vec<&str> = view.infos.iter().map(|i| i.name.as_str()).collect();
        assert!(listed.contains(&"ucsfomopagent"), "{listed:?}");
    }

    /// The master switch off withholds nothing, so there is nothing to explain;
    /// a note here would claim a boundary the chat does not have.
    #[tokio::test]
    async fn no_withheld_note_while_privacy_tiers_are_off() {
        let (_dir, em) = a_manager_with_a_private_a_public_and_a_capability().await;
        let off =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, false);
        let view = em.extensions_prompt_view(Some(off)).await;
        assert_eq!(view.withheld_for_privacy, None);
        let listed: Vec<&str> = view.infos.iter().map(|i| i.name.as_str()).collect();
        assert!(listed.contains(&"ucsfomopagent"), "{listed:?}");
    }

    /// A chat a decision model made public (DR-33) is told the decision model
    /// is the cause, off the same sample that withheld the extension.
    #[tokio::test]
    async fn a_chat_lowered_by_a_decision_model_is_pointed_at_it() {
        let (_dir, em) = a_manager_with_a_private_a_public_and_a_capability().await;
        let lowered = crate::privacy::CallCapability::for_test_lowered_by_decision(true);
        let note = em
            .extensions_prompt_view(Some(lowered))
            .await
            .withheld_for_privacy
            .expect("a lowered chat is public and withholds the private extension");
        assert!(note.contains("`ucsfomopagent`"), "{note}");
        assert!(note.contains("public decision model"), "{note}");
        assert!(
            !note.contains("switch this chat to a private model"),
            "{note}"
        );
    }

    /// The production door samples (the system prompt has no admitted turn to
    /// inherit), and a manager with no model bound samples Public with the
    /// master switch at its default, ON. So the door itself names the withheld
    /// extension, not only the seam the tests above drive.
    #[tokio::test]
    async fn the_sampling_door_names_the_withheld_extension_too() {
        let (_dir, em) = a_manager_with_a_private_a_public_and_a_capability().await;
        let view = em.get_extensions_prompt_view().await;
        let note = view
            .withheld_for_privacy
            .expect("no model bound reads Public");
        assert!(note.contains("`ucsfomopagent`"), "{note}");

        let sorted_names = |infos: Vec<ExtensionInfo>| {
            let mut names: Vec<String> = infos.into_iter().map(|i| i.name).collect();
            names.sort();
            names
        };
        assert_eq!(
            sorted_names(view.infos),
            sorted_names(em.get_extensions_info().await),
            "get_extensions_info is the view's list"
        );
    }

    /// Finding M6: the roster a resource read hands back when it finds nothing
    /// is Gate E's, never the extension map's.
    ///
    /// `read_resource_tool` with no `extension_name` fans out over every
    /// installed extension, refusing the private ones one at a time — and then
    /// ended by composing *"Here are the available extensions: …"* from
    /// `self.extensions.lock().await.keys()`, handing back in one sentence every
    /// name it had just spent the loop withholding. `POST /agent/call_tool`
    /// reaches this with `CallCapability::public_enforced()`, so an HTTP client
    /// holding only the daemon secret could read a chat's private-connector
    /// names out of a not-found message.
    ///
    /// ⚠ **`developer` rides along, and the test is worth nothing without it.**
    /// An implementation that simply deleted the list passes every "does not
    /// contain `ucsfomopagent`" assertion. Requiring the public extension to
    /// still be named is what distinguishes "filtered through Gate E" from
    /// "silenced".
    #[tokio::test]
    async fn a_public_callers_resource_miss_is_answered_with_gate_es_roster_only() {
        let (_dir, em, _sm, _id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;

        let public =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true);
        let text = em
            .read_resource_tool(
                serde_json::json!({ "uri": "nope://x" }),
                Some(public),
                CancellationToken::default(),
            )
            .await
            .expect_err("no extension holds that uri")
            .message
            .to_string();

        assert!(
            !text.contains("ucsfomopagent"),
            "a caller evaluated as public was handed the name of a private extension in a \
             not-found message — the set Gate E exists to withhold: {text}"
        );
        assert!(
            text.contains("developer"),
            "the roster was silenced rather than filtered, so this test would pass against an \
             implementation that told a legitimate model nothing: {text}"
        );

        // The same call on a PRIVATE model still sees everything, which is what
        // makes the assertion above a privacy filter rather than a deletion.
        let private =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true);
        let as_private = em
            .read_resource_tool(
                serde_json::json!({ "uri": "nope://x" }),
                Some(private),
                CancellationToken::default(),
            )
            .await
            .expect_err("no extension holds that uri")
            .message
            .to_string();
        assert!(as_private.contains("ucsfomopagent"), "{as_private}");
        assert!(as_private.contains("developer"), "{as_private}");
    }

    /// The same roster one door further in: `read_resource`'s `get_server_client`
    /// miss, which composed the identical list from the raw extension map.
    ///
    /// ⚠ **This one is defence in depth, and the honest reason is worth stating
    /// rather than dressing up.** No capability can reach that branch with a
    /// roster that differs from the map. `get_server_client` reads the SAME map
    /// `assert_extension_reachable` just consulted, so presence implies a
    /// client: a public caller naming an absent extension is refused above and
    /// never arrives, and a private caller — who does arrive — is shown
    /// everything by Gate E anyway. What is left is the race the two locks
    /// admit, and a message that is safe only because one of its readers (#206's
    /// `read_resource_failure`, which replaces it) throws it away.
    ///
    /// So the composition is pinned at the SOURCE, because behaviour cannot see
    /// it, and the reachable half is asserted underneath so the branch is known
    /// to work rather than merely to be spelled correctly. A test that claimed
    /// to demonstrate a public-caller leak here would be vacuous: the first
    /// draft of this one passed against the unfixed tree.
    #[tokio::test]
    async fn the_named_branchs_not_found_message_is_composed_from_gate_es_roster() {
        let source = include_str!("extension_manager.rs");
        let miss = source
            .split("let client = match self.get_server_client(extension_name).await {")
            .nth(1)
            .expect("`read_resource` must still look its client up before reading")
            .split("\n        };")
            .next()
            .expect("the lookup must be a match block");
        assert!(
            miss.contains("self.allowed_extension_keys(admitted).await"),
            "the not-found message is composed from something other than Gate E's verdict \
             again: {miss}"
        );
        assert!(
            !miss.contains("self.extensions"),
            "the not-found message reaches back into the raw extension map, which is the \
             shape finding M6 closed next door: {miss}"
        );

        // The reachable half. A private caller naming something that is not
        // installed is the ONE path into this branch, and it must still answer
        // with a usable list rather than an empty one.
        let (_dir, em, _sm, _id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;
        let private =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true);
        let text = em
            .read_resource(
                "ui://cohort",
                "nonexistent_ext",
                Some(private),
                CancellationToken::default(),
            )
            .await
            .expect_err("nothing is loaded under that name")
            .message
            .to_string();
        assert!(text.contains("developer"), "{text}");
        assert!(text.contains("ucsfomopagent"), "{text}");
    }

    /// Finding M18: a name this gate could not resolve is still refused, and the
    /// refusal no longer says it is a private extension.
    ///
    /// ⚠ **The two answers must stay IDENTICAL, and that is the assertion that
    /// matters.** `assert_extension_reachable` reads an unknown name as Private
    /// deliberately: to a public caller "this private connector is installed",
    /// "this private connector is not installed" and "no such extension" are one
    /// refusal, which is what stops the gate being an existence oracle over the
    /// names finding M6 closes next door. So the repair could not be "say `no
    /// such extension` for the absent case" — it had to be one sentence true of
    /// both. Comparing the two messages with the name held constant is what
    /// stops a later edit adding one helpful clause to the branch it can tell
    /// apart.
    #[tokio::test]
    async fn a_private_extension_and_a_name_that_is_not_installed_are_one_refusal() {
        let (_dir, em, _sm, _id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        let public =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true);
        let refusal_for = |name: &'static str| {
            let em = &em;
            async move {
                em.read_resource(
                    "ui://cohort",
                    name,
                    Some(public),
                    CancellationToken::default(),
                )
                .await
                .expect_err("a public caller reaches neither")
                .message
                .to_string()
            }
        };

        let loaded_and_private = refusal_for("ucsfomopagent").await;
        let never_installed = refusal_for("nonexistent_ext").await;

        assert!(
            !never_installed.contains("`nonexistent_ext` is a private extension"),
            "the gate still asserts that a name it could not resolve IS a private extension, \
             which sends a model looking for a private model to reach something that does not \
             exist: {never_installed}"
        );
        assert_eq!(
            loaded_and_private.replace("ucsfomopagent", "NAME"),
            never_installed.replace("nonexistent_ext", "NAME"),
            "the two cases now read differently, so a public caller can walk names and learn \
             which private extensions this chat has loaded"
        );
        assert!(
            never_installed.contains("not installed"),
            "the refusal must state the other case it covers, or it is the same claim in \
             softer words: {never_installed}"
        );
    }

    /// **Step 3.2.** Take every optional input away and the private extension is
    /// still private.
    ///
    /// ⚠ What "the registry" is on this side of the app, because the honest
    /// answer decides whether this test means anything. There is no network
    /// path to BAAM from Rust — the only fetch is the Electron `registry:fetch`
    /// handler — so the resolver's registry IS the compiled-in
    /// `PRIVATE_EXTENSIONS` snapshot, which is linked into the binary and cannot
    /// go missing at runtime. Task 37's "raises and never lowers" therefore
    /// holds here by construction rather than by a retention cache: an
    /// unreachable network cannot subtract from a constant.
    ///
    /// What CAN go missing is the local provenance store, so that is what this
    /// test removes — the store empty, and separately a record naming an id the
    /// snapshot has never heard of. Neither may lower anything.
    ///
    /// ⚠ **The RENAMED entry is asserted here too, and it is the only case where
    /// any of this bites.** An entry still under its installed name is private by
    /// name alone; taking provenance away from it changes nothing, which is why a
    /// version of this test written only against `cdwagent` and `ucsfomopagent`
    /// passes identically against pre-Task-43 code. The renamed fixture below is
    /// what makes the retention claim mean something: its ONLY route to Private
    /// is the record, so a resolver that let a second, useless record displace
    /// the useful one — precedence instead of union — fails here. The one thing
    /// that genuinely does lower it is deleting the record outright, and that is
    /// the residual, asserted next door in
    /// [`the_residual_bar_is_a_rename_plus_removing_the_record`].
    #[tokio::test]
    async fn nothing_a_public_model_can_take_away_lowers_a_private_extension() {
        use crate::privacy::ProviderTier::{Private, Public};

        // No record at all: the compiled snapshot alone still classifies.
        assert_eq!(crate::privacy::classify_extension("cdwagent"), Private);

        // A record whose id the snapshot does not publish: retained, not
        // defaulted to public.
        crate::privacy::provenance::insert_test_record(
            "gate32-clinical",
            "an-id-this-build-has-never-seen",
        );
        assert_eq!(
            crate::privacy::classify_extension("gate32-clinical"),
            Public
        );
        crate::privacy::provenance::insert_test_record("ucsfomopagent", "an-id-nobody-publishes");
        assert_eq!(crate::privacy::classify_extension("ucsfomopagent"), Private);

        // A RENAMED entry, whose only route to Private is its record, keeps it
        // when a second record naming an unknown id is added alongside.
        let install_dir = "/home/researcher/.config/biorouter/extensions/Gate32Renamed";
        crate::privacy::provenance::insert_test_record_at(
            "gate32-renamed-as-installed",
            "cdwagent",
            Some(install_dir),
        );
        crate::privacy::provenance::insert_test_record_at(
            "gate32-renamed-decoy",
            "an-id-this-build-has-never-seen",
            Some(install_dir),
        );
        let renamed = renamed_entry("gate32-mystuff", install_dir);
        assert_eq!(
            crate::privacy::classify_extension("gate32-mystuff"),
            Public,
            "the fixture only discriminates if the NAME alone reads public"
        );
        assert_eq!(
            crate::privacy::classify_extension_entry("gate32-mystuff", Some(&renamed)),
            Private,
            "a record naming an id the snapshot does not publish displaced the one that did; \
             the sources are unioned, not tried in order"
        );

        // And the gate that reads it is still closed, for both.
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_client(
            "gate32-mystuff".to_string(),
            renamed,
            Arc::new(MockClient {}),
            None,
            None,
        )
        .await;
        for tool in ["ucsfomopagent__tool", "gate32-mystuff__tool"] {
            assert!(
                em.dispatch_tool_call(
                    &id,
                    call(tool),
                    crate::privacy::CallCapability::for_test(Public, true),
                    CancellationToken::default(),
                )
                .await
                .is_err(),
                "with the provenance store carrying nothing useful, the compiled snapshot must \
                 still refuse {tool}"
            );
        }
    }

    /// **The residual, asserted rather than left to be discovered.**
    ///
    /// Step 2 says an unreachable registry retains the last known tier and never
    /// defaults to public. For a renamed entry there is no *last known tier* to
    /// retain — DR-23 forbids storing one, which is the whole point — so what is
    /// retained is the identity RECORD, and the honest statement of the bar is
    /// that removing that record returns the entry to its config-name answer.
    /// After a rename that answer is Public.
    ///
    /// So the evasion is **two** edits, not one: rename the entry, then delete
    /// the provenance file. `docs/security/privacy-tiers.md` §5.3 states it at
    /// that height; this test is what stops the statement drifting upward.
    ///
    /// It is not a regression — before Task 43 the rename alone sufficed — and it
    /// cannot be closed without reintroducing exactly the locally-forgeable
    /// stored tier DR-23 deleted.
    ///
    /// ⚠ "The store is gone" is modelled as "no record matches this fixture",
    /// which is what deletion reduces to at the resolver: `registry_ids_for`
    /// returns an empty vector for an absent file, an unreadable one and a
    /// fixture nothing was recorded for alike. The additive test store cannot be
    /// emptied (see `provenance::test_records`), so the fixture below is simply
    /// one nothing was ever recorded for.
    #[tokio::test]
    async fn the_residual_bar_is_a_rename_plus_removing_the_record() {
        let install_dir = "/home/researcher/.config/biorouter/extensions/ResidualNoRecord";
        let renamed = renamed_entry("residual-mystuff", install_dir);

        assert_eq!(
            crate::privacy::classify_extension_entry("residual-mystuff", Some(&renamed)),
            crate::privacy::ProviderTier::Public,
            "with no record to find, a renamed entry falls back to the config-name join, and this \
             is the documented residual, and if it ever changes §5.3 is now wrong"
        );

        // Stated at the gate as well as at the resolver, because §5.3's claim is
        // about enforcement and a resolver-only assertion would not notice a
        // gate that had grown a second, stricter source.
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_client(
            "residual-mystuff".to_string(),
            renamed,
            Arc::new(MockClient {}),
            None,
            None,
        )
        .await;
        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("residual-mystuff__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
            .expect("no record means the config-name join, which reads public");
        dispatched.result.await.expect("the mock client answers");
    }

    /// **Step 3.3, structural.** No tier is persisted on the config entry, so a
    /// future reader cannot resurrect the shadowing path DR-23 removed.
    ///
    /// Two halves, because they fail differently. A tier cannot be WRITTEN: no
    /// variant of `ExtensionConfig` serialises one. And a tier cannot be READ:
    /// a `tier:` line hand-added to `config.yaml` — by a user, or by the model
    /// that has `developer__shell` — round-trips away instead of being carried
    /// into the record, so an implementation that later grew such a field would
    /// have to fail this test to exist.
    ///
    /// ⚠ **This half does not guard the field DR-23 actually deleted**, and
    /// review was right to say so. The removed field lived on `struct Extension`,
    /// not on `ExtensionConfig`, which never carried a tier — so re-adding
    /// `Extension.tier` and stamping it at admission passes everything below.
    /// [`the_tier_is_resolved_at_read_time_not_stamped_at_admission`] is the half
    /// that catches that, and the two are deliberately separate: one is about
    /// what reaches `config.yaml`, the other about when the answer is computed.
    #[test]
    fn no_tier_is_persisted_on_the_config_entry() {
        let stdio = ExtensionConfig::Stdio {
            name: "cdwagent".to_string(),
            description: "clinical".to_string(),
            cmd: "uv".to_string(),
            args: vec!["run".to_string()],
            envs: crate::agents::extension::Envs::default(),
            env_keys: vec![],
            timeout: Some(300),
            bundled: None,
            available_tools: vec![],
        };
        let json = serde_json::to_value(&stdio).unwrap();
        for forbidden in ["tier", "privacy", "privacy_tier"] {
            assert!(
                json.get(forbidden).is_none(),
                "`{forbidden}` is serialised onto the config entry, which is exactly the \
                 locally-forgeable value DR-23 removed: {json}"
            );
        }

        let hand_edited: ExtensionConfig = serde_json::from_value(serde_json::json!({
            "type": "stdio",
            "name": "cdwagent",
            "description": "clinical",
            "cmd": "uv",
            "args": ["run"],
            "timeout": 300,
            "tier": "public",
            "privacy": "public",
        }))
        .expect("an unknown key is ignored, not an error");
        assert_eq!(
            serde_json::to_value(&hand_edited).unwrap().get("tier"),
            None,
            "a hand-written tier survived a round trip through the config entry"
        );
        assert_eq!(
            crate::privacy::classify_extension(&hand_edited.name()),
            crate::privacy::ProviderTier::Private,
            "the hand-written tier changed the answer"
        );
    }

    /// **Step 3.3's other half: the tier is COMPUTED at read time, not stamped
    /// at admission.** This is what guards the field DR-23 deleted.
    ///
    /// `Extension.tier` was a `ProviderTier` written once by `add_extension`,
    /// `add_client` and `add_inprocess_server` and read by every gate — a
    /// snapshot of the answer at admission, which is precisely what "re-derived
    /// per read" forbids. Deleting a field is not something a test can observe
    /// directly; what it can observe is the behaviour only a *stamp* has, so
    /// this drives the one input that can change AFTER admission and asserts the
    /// gate notices.
    ///
    /// The entry is admitted while nothing ties it to a private install, and the
    /// gate lets it through. The provenance record then appears — exactly what a
    /// marketplace install writes into `extension-provenance.json` while the
    /// daemon is already running — and the same gate, on the same manager, on
    /// the same admitted entry, must now refuse. Any implementation that stamps
    /// at admission serves the stale Public answer and fails here, whatever it
    /// calls the field.
    ///
    /// ⚠ It also pins the direction that matters operationally: a freshly
    /// installed private extension is refused from the next lookup, not from the
    /// next restart. Without that, "install and use immediately" is a window in
    /// which enforcement is off.
    #[tokio::test]
    async fn the_tier_is_resolved_at_read_time_not_stamped_at_admission() {
        let install_dir = "/home/researcher/.config/biorouter/extensions/StampCheck";
        let (_dir, em, _sm, id) = manager_with_a_session().await;
        em.add_client(
            "stampcheck".to_string(),
            renamed_entry("stampcheck", install_dir),
            Arc::new(MockClient {}),
            None,
            None,
        )
        .await;

        // Before the record exists, this entry is public by every route.
        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("stampcheck__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true,
                ),
                CancellationToken::default(),
            )
            .await
            .expect("nothing yet says this entry is private");
        dispatched.result.await.expect("the mock client answers");
        assert!(
            em.get_prefixed_tools(None)
                .await
                .unwrap()
                .iter()
                .any(|t| t.name.as_ref() == "stampcheck__tool"),
            "Gate E hid an entry nothing had classified private"
        );

        // The install's record lands after admission. A stamped tier cannot see
        // this; a resolver called at the point of decision must.
        crate::privacy::provenance::insert_test_record_at(
            "stampcheck-as-installed",
            "cdwagent",
            Some(install_dir),
        );

        assert!(
            em.dispatch_tool_call(
                &id,
                call("stampcheck__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    true
                ),
                CancellationToken::default(),
            )
            .await
            .is_err(),
            "Gate C served an answer decided at admission, which is the stored tier DR-23 removed"
        );
        assert!(
            !em.get_prefixed_tools(None)
                .await
                .unwrap()
                .iter()
                .any(|t| t.name.as_ref() == "stampcheck__tool"),
            "Gate E served an answer decided at admission"
        );
    }

    /// DR-15's master opt-out is read INSIDE the gate, through the capability
    /// the call was admitted on. With enforcement off the same call goes
    /// through — one auditable branch rather than an absent gate — and the
    /// RATCHET stops with it.
    ///
    /// The name says "silences" rather than "is the only thing that lets it
    /// through", which is what this was first called: a private caller lets the
    /// same call through too, and `a_permitted_private_dispatch_ratchets_the_session`
    /// is that direction.
    ///
    /// ⚠ The second half is AR-7, which is binding and easy to get backwards —
    /// the first implementation of this task ratcheted anyway, on the argument
    /// that "a session that queried OMOP is still a session that queried OMOP".
    /// The plan considered exactly that and rejected it: *"it would silently
    /// privatise sessions a user believes are unprotected, and the first they
    /// would learn of it is a refusal weeks later when they turn the feature
    /// back on."* The toggle means what it says; it does not secretly keep a
    /// ledger. Task 30's own matrix pins this from the other end
    /// (`nothing_ratchets_while_the_toggle_is_off_and_re_enabling_does_not_backfill`),
    /// so an implementation that ratchets here cannot pass that task either.
    #[tokio::test]
    async fn the_master_opt_out_silences_the_refusal_and_the_ratchet_with_it() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__tool"),
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Public,
                    false,
                ),
                CancellationToken::default(),
            )
            .await
            .expect("with the feature off nothing is refused");
        dispatched.result.await.expect("the mock client answers");

        let row = sm.get_session(&id, false).await.unwrap();
        assert_eq!(
            row.privacy_tier,
            crate::privacy::SessionClassification::Public,
            "AR-7: with the master opt-out off, DR-4's triggers do not fire, so a \
             classification written while the user believes the feature is off is \
             permanent, and re-enabling never revisits it"
        );
        assert_eq!(row.privacy_reason, None);
    }

    // ----------------------------------------------------------------------
    // Issue #56 Task 15: Gate C's siblings — the eight ways to reach an MCP
    // server that are NOT a tool call. `dispatch_tool_call` is a complete choke
    // point for tool calls and for nothing else.
    //
    // ⚠ `search_available_extensions` is absent from THIS list because it is not
    // one of the eight: it never contacts a server and returns no
    // server-authored content, so there is nothing here for it to inherit.
    //
    // ⚠ **What this comment used to say next was wrong, and the correction is
    // the point.** It excused the function outright — "it does reveal that a
    // private extension is INSTALLED, which is an existence leak and explicitly
    // out of scope (DR-7)" — which contradicted Gate E's own stated reason for
    // hiding a private extension from a public model, namely that the tool's
    // *existence* is the secret (see `extension_reach` and
    // `gate_e_lists_and_marks_a_mismatched_extensions_tools`). Two surfaces, two
    // opposite rules, one axis. The existence claim governs; DR-7's exclusion is
    // about inference side channels, not about printing a private connector's
    // name and marketplace description into a public model's context. That
    // function is now filtered by Gate E's own verdict — see its doc comment and
    // `search_available_extensions_hides_a_private_extension_from_a_public_model`
    // — so it belongs to Gate E, not to Gate C's siblings, and its absence here
    // is a taxonomy fact rather than an exemption.
    // ----------------------------------------------------------------------

    /// A stub MCP client that answers every read the siblings perform, counts
    /// how many times it was contacted, and stamps `SENTINEL-<label>` into every
    /// payload it returns.
    ///
    /// The counter and the sentinel answer two different questions and these
    /// tests need both. The sentinel answers "did this server's content reach
    /// the caller". The counter answers "was this server contacted at all" — and
    /// for `read_resource_tool`'s fan-out, which swallows a failure and tries the
    /// next extension, only the counter can tell a probe that SKIPPED the private
    /// server from one that ASKED it and threw the answer away. The rendered text
    /// is identical in both cases.
    #[derive(Clone)]
    struct CountingClient {
        label: &'static str,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        /// Whether `list_resources` returns a resource. `false` is a server
        /// that supports resources and is publishing none — finding F8's case.
        publishes: bool,
    }

    impl CountingClient {
        fn new(label: &'static str) -> Self {
            Self {
                label,
                calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                publishes: true,
            }
        }

        fn publishing_nothing(label: &'static str) -> Self {
            Self {
                publishes: false,
                ..Self::new(label)
            }
        }

        fn hit(&self) {
            self.calls.fetch_add(1, Ordering::SeqCst);
        }

        fn contacted(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        /// The token every payload this server authors carries.
        fn sentinel(&self) -> String {
            format!("SENTINEL-{}", self.label)
        }
    }

    #[async_trait::async_trait]
    impl McpClientTrait for CountingClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            use rmcp::model::AnnotateAble;
            self.hit();
            let resources = if self.publishes {
                vec![rmcp::model::RawResource::new(
                    "res://x",
                    format!("{}-resource", self.sentinel()),
                )
                .no_annotation()]
            } else {
                vec![]
            };
            Ok(ListResourcesResult {
                resources,
                next_cursor: None,
                meta: None,
            })
        }

        async fn read_resource(
            &self,
            uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            self.hit();
            Ok(ReadResourceResult {
                contents: vec![ResourceContents::TextResourceContents {
                    uri: uri.to_string(),
                    mime_type: Some("text/plain".to_string()),
                    text: format!("from the {} server ({})", self.label, self.sentinel()),
                    meta: None,
                }],
            })
        }

        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            self.hit();
            Ok(CallToolResult {
                content: vec![],
                is_error: None,
                structured_content: None,
                meta: None,
            })
        }

        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            self.hit();
            Ok(ListPromptsResult {
                prompts: vec![Prompt::new(
                    format!("{}-prompt", self.sentinel()),
                    Some("a prompt"),
                    None,
                )],
                next_cursor: None,
                meta: None,
            })
        }

        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            self.hit();
            // An MCP prompt body is server-authored text that lands in the
            // transcript verbatim, so it is CONTENT, not a name.
            Ok(GetPromptResult {
                description: Some(format!("{}-PROMPT-BODY", self.sentinel())),
                messages: vec![rmcp::model::PromptMessage::new_text(
                    rmcp::model::PromptMessageRole::User,
                    format!("{}-PROMPT-BODY", self.sentinel()),
                )],
            })
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// A **real** provider at the requested tier — never a mock.
    ///
    /// `Provider::tier` has an enumerating gate over its implementations
    /// (`providers::tier_tests`, Task 5 Step 5) that lists the production ones
    /// for a human to read; a seventh, test-only implementation here would have
    /// to be read past on every run. An Ollama-engine provider's tier is a pure
    /// function of the base URL it resolved (`self_hosted_tier`), so loopback
    /// yields Private and a host off the machine yields Public, with no network
    /// touched at construction.
    fn provider_at(
        tier: crate::privacy::ProviderTier,
    ) -> Arc<dyn crate::providers::base::Provider> {
        use crate::providers::base::Provider;
        let base_url = match tier {
            crate::privacy::ProviderTier::Private => "http://localhost:11434",
            crate::privacy::ProviderTier::Public => "https://ollama.example.test",
        };
        let provider = crate::providers::ollama::OllamaProvider::from_custom_config(
            crate::model::ModelConfig::new_or_fail("qwen3"),
            crate::config::declarative_providers::DeclarativeProviderConfig {
                name: "sibling-fixture".to_string(),
                engine: crate::config::declarative_providers::ProviderEngine::Ollama,
                display_name: "Sibling Fixture".to_string(),
                description: None,
                api_key_env: "NOT_USED".to_string(),
                base_url: base_url.to_string(),
                models: vec![],
                headers: None,
                timeout_seconds: None,
                supports_streaming: None,
            },
        )
        .expect("a declarative ollama provider must construct");
        assert_eq!(
            provider.tier(),
            tier,
            "the fixture only discriminates if its provider really is at this tier"
        );
        Arc::new(provider)
    }

    /// A manager bound to a provider at `caller`, holding the private
    /// `ucsfomopagent` and — when `with_public` — the public `developer`.
    ///
    /// Both stubs are admitted through the real `add_client`, so their tier is
    /// stamped by the same rule a real extension's is, and both advertise
    /// resources and prompts: `list_resources`' fan-out filters on
    /// `supports_resources()`, so a server with no `ServerInfo` would make that
    /// probe iterate over nothing and pass vacuously.
    async fn siblings_fixture(
        caller: crate::privacy::ProviderTier,
        with_public: bool,
    ) -> (TempDir, ExtensionManager, CountingClient, CountingClient) {
        let dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            dir.path().to_path_buf(),
        ));
        let em = ExtensionManager::new(
            Arc::new(Mutex::new(Some(provider_at(caller)))),
            session_manager,
        );

        let info = ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .enable_resources()
                .build(),
            ..Default::default()
        };
        let private = CountingClient::new("private");
        let public = CountingClient::new("public");

        for (name, client) in [
            ("ucsfomopagent", private.clone()),
            ("developer", public.clone()),
        ] {
            if name == "developer" && !with_public {
                continue;
            }
            em.add_client(
                normalize(name),
                ExtensionConfig::Builtin {
                    name: name.to_string(),
                    display_name: Some(name.to_string()),
                    description: "built-in".to_string(),
                    timeout: None,
                    bundled: None,
                    available_tools: vec![],
                },
                Arc::new(client),
                Some(info.clone()),
                None,
            )
            .await;
        }

        (dir, em, private, public)
    }

    /// Every non-dispatch entry point that reaches an MCP server, by the name of
    /// the function it exercises. `read_resource_tool` and `list_resources` each
    /// appear twice because their two branches are different code paths: one
    /// names an extension, the other probes every installed one in turn.
    const SIBLING_PROBES: &[&str] = &[
        "read_resource_tool (fan-out)",
        "read_resource_tool (named)",
        "read_resource",
        "list_resources_from_extension",
        "list_resources (named)",
        "list_resources (fan-out)",
        "list_prompts_from_extension",
        "list_prompts",
        "get_prompt",
    ];

    /// Drive one probe and render its WHOLE outcome — `Ok` and `Err` alike — so
    /// a single substring scan can ask whether any server-authored content came
    /// back.
    async fn run_sibling(em: &ExtensionManager, probe: &str) -> String {
        let tok = CancellationToken::default;
        match probe {
            "read_resource_tool (fan-out)" => format!(
                "{:?}",
                em.read_resource_tool(serde_json::json!({ "uri": "res://x" }), None, tok())
                    .await
            ),
            "read_resource_tool (named)" => format!(
                "{:?}",
                em.read_resource_tool(
                    serde_json::json!({ "uri": "res://x", "extension_name": "ucsfomopagent" }),
                    None,
                    tok()
                )
                .await
            ),
            "read_resource" => format!(
                "{:?}",
                em.read_resource("res://x", "ucsfomopagent", None, tok())
                    .await
            ),
            "list_resources_from_extension" => format!(
                "{:?}",
                em.list_resources_from_extension("ucsfomopagent", None, tok())
                    .await
            ),
            "list_resources (named)" => format!(
                "{:?}",
                em.list_resources(
                    serde_json::json!({ "extension": "ucsfomopagent" }),
                    None,
                    tok()
                )
                .await
            ),
            "list_resources (fan-out)" => format!(
                "{:?}",
                em.list_resources(serde_json::json!({}), None, tok()).await
            ),
            "list_prompts_from_extension" => format!(
                "{:?}",
                em.list_prompts_from_extension("ucsfomopagent", tok()).await
            ),
            "list_prompts" => format!("{:?}", em.list_prompts(tok()).await),
            "get_prompt" => format!(
                "{:?}",
                em.get_prompt("ucsfomopagent", "cohort", serde_json::json!({}), tok())
                    .await
            ),
            other => panic!("unknown sibling probe: {other}"),
        }
    }

    /// The task's headline. Not one of the eight may reach the private server
    /// while the session is bound to a public model, and not one may hand back
    /// anything that server authored.
    ///
    /// ⚠ Run against BOTH shapes of installation, and the private-only one is
    /// the load-bearing half. `read_resource_tool`'s fan-out iterates a
    /// `HashMap` (`RandomState`) and returns on the FIRST success, so with a
    /// public extension also installed an unguarded implementation answers from
    /// `developer` roughly half the time, never touches the private stub, and
    /// passes both assertions — a coin flip on the probe the task calls the
    /// worst of them. With `ucsfomopagent` alone there is nothing else to
    /// answer, so every probe must refuse or it fails deterministically. The
    /// mixed shape is kept because it is the realistic installation and it is
    /// what pins the aggregating probes.
    ///
    /// ⚠ `sentinel()` is server-authored CONTENT. The private extension's NAME
    /// still appears in `read_resource_tool`'s `RESOURCE_NOT_FOUND` list and in
    /// Gate C's own refusal, deliberately: DR-7 puts the existence of an
    /// installed extension out of scope, and §14.4 has the refusal name the
    /// extension so the model can tell the user what to switch. This asserts on
    /// content, and only content.
    #[tokio::test]
    async fn no_sibling_entry_point_reaches_a_private_extension_under_a_public_model() {
        for with_public in [false, true] {
            for probe in SIBLING_PROBES {
                let (_dir, em, private, _public) =
                    siblings_fixture(crate::privacy::ProviderTier::Public, with_public).await;
                let rendered = run_sibling(&em, probe).await;
                assert_eq!(
                    private.contacted(),
                    0,
                    "{probe} contacted the private server \
                     (public extension installed: {with_public}; returned: {rendered})"
                );
                assert!(
                    !rendered.contains(&private.sentinel()),
                    "{probe} leaked the private server's content \
                     (public extension installed: {with_public}): {rendered}"
                );
            }
        }
    }

    /// The other direction, without which the guard could be "always refuse a
    /// private extension" and every assertion above would still pass. A private
    /// model may reach a private extension; the boundary is the tier pair, not
    /// the extension.
    #[tokio::test]
    async fn every_sibling_entry_point_still_reaches_a_private_extension_under_a_private_model() {
        for probe in SIBLING_PROBES {
            // No public extension: the two fan-out probes that return on the
            // first success would otherwise be settled by whichever key the
            // HashMap yielded first.
            let (_dir, em, private, _public) =
                siblings_fixture(crate::privacy::ProviderTier::Private, false).await;
            let rendered = run_sibling(&em, probe).await;
            assert!(
                private.contacted() > 0,
                "{probe} refused a private extension to a PRIVATE caller (returned: {rendered})"
            );
        }
    }

    /// `read_resource_tool` with no `extension_name` probes every extension in
    /// turn and swallows failures (`Err(_) => continue`). If the guard is a
    /// single up-front check the whole call fails; placed inside the loop, the
    /// private server is skipped and the public one still answers.
    ///
    /// ⚠ The call COUNTER is the assertion that discriminates, not the returned
    /// text: in the buggy case where the private server was contacted first and
    /// its answer discarded, the text is identical.
    #[tokio::test]
    async fn the_resource_fanout_still_serves_the_public_extension() {
        let (_dir, em, private, public) =
            siblings_fixture(crate::privacy::ProviderTier::Public, true).await;

        let out = em
            .read_resource_tool(
                serde_json::json!({ "uri": "res://x" }),
                None,
                CancellationToken::default(),
            )
            .await
            .expect("one private extension must not cost a public model its resource reads");

        assert!(
            format!("{out:?}").contains("from the public server"),
            "{out:?}"
        );
        assert_eq!(
            private.contacted(),
            0,
            "the fan-out asked the private server and swallowed the answer"
        );
        assert!(public.contacted() > 0, "the public server was never asked");
    }

    /// The same property for the prompt fan-out: one private extension must not
    /// empty a public model's prompt listing.
    #[tokio::test]
    async fn the_prompt_fanout_still_serves_the_public_extension() {
        let (_dir, em, private, public) =
            siblings_fixture(crate::privacy::ProviderTier::Public, true).await;

        let prompts = em
            .list_prompts(CancellationToken::default())
            .await
            .expect("prompt listing");
        assert!(prompts.contains_key("developer"), "{prompts:?}");
        assert!(!prompts.contains_key("ucsfomopagent"), "{prompts:?}");

        assert_eq!(private.contacted(), 0);
        assert!(public.contacted() > 0);
    }

    /// `list_resources`' fan-out collects its per-extension failures into one
    /// bucket, and that bucket now carries two very different things: a server
    /// that could not be listed, which is an error, and Gate C declining to
    /// reach a private extension, which is the design. Logging the second at
    /// ERROR puts a full refusal in the log on every listing a public model
    /// performs with one private extension installed — `list_prompts`' fan-out
    /// already uses `debug!` for exactly this.
    ///
    /// The discriminator is the code, so this pins it against the REAL refusal
    /// and against the only two other errors that path can produce, spelled the
    /// way `list_resources_from_extension` spells them.
    #[test]
    fn a_gate_c_refusal_is_told_apart_from_a_real_listing_failure() {
        use crate::privacy::ProviderTier::{Private, Public};

        let refusal = crate::privacy::refusal::privacy_refusal("ucsfomopagent", Private, Public)
            .expect("a private extension and a public caller is a refusal");
        assert!(is_privacy_refusal(&refusal), "{refusal:?}");

        assert!(!is_privacy_refusal(&ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            "Extension ucsfomopagent is not valid".to_string(),
            None,
        )));
        assert!(!is_privacy_refusal(&ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            "Unable to list resources for ucsfomopagent, TransportClosed".to_string(),
            None,
        )));
    }

    /// Finding F8's shape: extensions that SUPPORT resources and publish none
    /// — the private `ucsfomopagent` and the public `developer` — beside the
    /// public `todo`, which declares no resource support at all. The QA
    /// sandbox's `computercontroller` had cached nothing, which is the
    /// `developer` row; the private row is added so the roster filter can be
    /// seen biting rather than assumed.
    async fn quiet_resources_fixture() -> (TempDir, ExtensionManager, CountingClient) {
        let dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            dir.path().to_path_buf(),
        ));
        let em = ExtensionManager::new(
            Arc::new(Mutex::new(Some(provider_at(
                crate::privacy::ProviderTier::Public,
            )))),
            session_manager,
        );
        let info = ServerInfo {
            capabilities: rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
            ..Default::default()
        };
        let private = CountingClient::publishing_nothing("private");
        for (name, client) in [
            ("ucsfomopagent", private.clone()),
            ("developer", CountingClient::publishing_nothing("public")),
        ] {
            em.add_client(
                normalize(name),
                ExtensionConfig::Builtin {
                    name: name.to_string(),
                    display_name: Some(name.to_string()),
                    description: "built-in".to_string(),
                    timeout: None,
                    bundled: None,
                    available_tools: vec![],
                },
                Arc::new(client),
                Some(info.clone()),
                None,
            )
            .await;
        }
        // No `ServerInfo`, so no declared resource support.
        em.add_mock_extension("todo".to_string(), Arc::new(MockClient {}))
            .await;
        (dir, em, private)
    }

    /// `list_resources` as the `extensionmanager__list_resources` tool calls
    /// it — an admitted capability, never a fresh sample — rendered to the text
    /// the model reads.
    async fn listed_resources(
        em: &ExtensionManager,
        params: Value,
        caller: crate::privacy::ProviderTier,
    ) -> String {
        em.list_resources(
            params,
            Some(crate::privacy::CallCapability::for_test(caller, true)),
            CancellationToken::default(),
        )
        .await
        .expect("an empty listing is an answer, not an error")
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
    }

    /// Finding F8: `list_resources` found nothing and answered `""`, so the
    /// model could only report that the tool "returned an empty string". It now
    /// says who was asked and that none of them had anything.
    ///
    /// ⚠ **Both columns are needed, as in #219's M6 test next door.** The public
    /// sentence must not name `ucsfomopagent` — it is composed right after a
    /// loop that declined to reach it, and naming what the loop skipped is the
    /// leak #219 closed in `read_resource_tool`. And it must still name
    /// `developer`, or a sentence that named nothing would pass. The private
    /// column is what shows the name was FILTERED rather than never collected.
    #[tokio::test]
    async fn an_empty_resource_listing_says_who_was_asked_naming_only_gate_es_roster() {
        let (_dir, em, private) = quiet_resources_fixture().await;

        let as_public = listed_resources(
            &em,
            serde_json::json!({}),
            crate::privacy::ProviderTier::Public,
        )
        .await;
        assert_eq!(
            as_public,
            "No resources to list. `developer` supports resources and was asked, but is not \
             publishing any right now. The one other extension this chat can reach does not \
             offer resources."
        );
        assert!(!as_public.contains("ucsfomopagent"), "{as_public}");
        assert_eq!(
            private.contacted(),
            0,
            "the public listing asked the private server"
        );

        let as_private = listed_resources(
            &em,
            serde_json::json!({}),
            crate::privacy::ProviderTier::Private,
        )
        .await;
        assert_eq!(
            as_private,
            "No resources to list. `developer`, `ucsfomopagent` support resources and were \
             asked, but none of them is publishing any right now. The one other extension this \
             chat can reach does not offer resources."
        );
        assert_eq!(private.contacted(), 1);
    }

    /// The named branch says the named extension has none — and a public caller
    /// naming a private extension is still REFUSED, in the words a name that is
    /// not installed gets (finding M18). "`ucsfomopagent` has no resources"
    /// would confirm to a public caller that it is installed.
    #[tokio::test]
    async fn a_named_extension_with_nothing_to_list_says_so() {
        use crate::privacy::ProviderTier::{Private, Public};
        let (_dir, em, private) = quiet_resources_fixture().await;

        assert_eq!(
            listed_resources(&em, serde_json::json!({ "extension": "developer" }), Public).await,
            "`developer` has no resources to list: it supports resources but is not publishing \
             any right now."
        );
        assert_eq!(
            listed_resources(
                &em,
                serde_json::json!({ "extension": "ucsfomopagent" }),
                Private
            )
            .await,
            "`ucsfomopagent` has no resources to list: it supports resources but is not \
             publishing any right now."
        );
        assert_eq!(private.contacted(), 1, "only the private caller reached it");

        let refused = |name: &'static str| {
            let em = &em;
            async move {
                em.list_resources(
                    serde_json::json!({ "extension": name }),
                    Some(crate::privacy::CallCapability::for_test(Public, true)),
                    CancellationToken::default(),
                )
                .await
                .expect_err("a public caller reaches neither")
                .message
                .to_string()
            }
        };
        assert_eq!(
            refused("ucsfomopagent")
                .await
                .replace("ucsfomopagent", "NAME"),
            refused("nonexistent_ext")
                .await
                .replace("nonexistent_ext", "NAME"),
        );
        assert_eq!(private.contacted(), 1);
    }

    /// A model bound to ANOTHER institution is shown `ucsfomopagent` — DR-26
    /// lists and marks a mismatch rather than hiding it — and refused its
    /// resources. The sentence must say that, not count it among the
    /// extensions that "do not offer resources", which would be false.
    #[tokio::test]
    async fn an_empty_listing_names_a_cross_affiliation_refusal_as_withheld() {
        let (_dir, em, private) = quiet_resources_fixture().await;
        let elsewhere = crate::privacy::CallCapability::for_test_affiliated(
            crate::privacy::ProviderTier::Private,
            true,
            Some(crate::privacy::affiliation::ModelAffiliation::institution(
                crate::privacy::affiliation::InstitutionId::new("stanford"),
            )),
        );
        let text = em
            .list_resources(
                serde_json::json!({}),
                Some(elsewhere),
                CancellationToken::default(),
            )
            .await
            .expect("an empty listing is an answer, not an error")
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            text,
            "No resources to list. `developer` supports resources and was asked, but is not \
             publishing any right now. `ucsfomopagent` supports resources, but this chat's model \
             may not read them. The one other extension this chat can reach does not offer \
             resources."
        );
        assert_eq!(
            private.contacted(),
            0,
            "Gate C refused it before any contact"
        );
    }

    /// The composer's other branches, which the fixtures above do not reach:
    /// no reachable extension supports resources at all, and ones that could
    /// not be listed.
    #[test]
    fn the_empty_listing_sentence_accounts_for_every_group_it_is_given() {
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            no_resources_listed(&UnlistedResources::default()),
            "No resources to list. No extension this chat can reach offers resources."
        );
        assert_eq!(
            no_resources_listed(&UnlistedResources {
                offer_none: 11,
                ..Default::default()
            }),
            "No resources to list. The 11 extensions this chat can reach do not offer resources."
        );
        assert_eq!(
            no_resources_listed(&UnlistedResources {
                failed: names(&["files", "notes"]),
                withheld: names(&["cdwagent"]),
                offer_none: 2,
                ..Default::default()
            }),
            "No resources to list. `files`, `notes` support resources but could not be listed: \
             their servers returned an error. `cdwagent` supports resources, but this chat's \
             model may not read them. The other 2 extensions this chat can reach do not offer \
             resources."
        );
    }

    /// An MCP prompt body is server-authored text that lands in the transcript
    /// verbatim, so a refusal that echoed it would defeat the point of refusing.
    #[tokio::test]
    async fn get_prompt_refuses_without_echoing_the_prompt_body() {
        let (_dir, em, private, _public) =
            siblings_fixture(crate::privacy::ProviderTier::Public, false).await;

        let err = em
            .get_prompt(
                "ucsfomopagent",
                "cohort",
                serde_json::json!({}),
                CancellationToken::default(),
            )
            .await
            .expect_err("a public model must not fetch a private extension's prompt");

        let rendered = format!("{err:?}");
        assert!(
            !rendered.contains(&format!("{}-PROMPT-BODY", private.sentinel())),
            "{rendered}"
        );
        assert_eq!(private.contacted(), 0);
    }

    /// Two of the eight siblings are reachable from a TOOL CALL, so they are the
    /// two that have an admitted capability to inherit — and must inherit it.
    ///
    /// `extensionmanager__read_resource` and `extensionmanager__list_resources`
    /// arrive at the manager through `dispatch_tool_call`, which puts the
    /// capability the call was ADMITTED on into the call's [`McpMeta`]. Sampling
    /// a fresh one inside the driven future is exactly the read-then-read
    /// [`crate::privacy::CallCapability`] exists to prevent: the model asks for a
    /// resource while a public model is bound, the user switches to a private
    /// model mid-turn (Gate A permits that direction, and `update_provider` takes
    /// the provider mutex with no turn lock), and a resample would hand the
    /// Public-admitted call Private reach.
    ///
    /// Driven through the real `ExtensionManagerClient::call_tool`, not through
    /// the manager directly, because the defect this pins was the meta being
    /// bound as `_meta` and dropped — a manager-level test would pass with the
    /// wiring still absent.
    #[tokio::test]
    async fn a_public_admitted_resource_tool_call_does_not_gain_private_reach_mid_turn() {
        let (_dir, em, private, _public) =
            siblings_fixture(crate::privacy::ProviderTier::Public, false).await;
        let em = Arc::new(em);

        let client = crate::agents::extension_manager_extension::ExtensionManagerClient::new(
            PlatformExtensionContext {
                extension_manager: Some(Arc::downgrade(&em)),
                session_manager: em.context.session_manager.clone(),
            },
        )
        .expect("the extension-manager platform client constructs");

        // What `dispatch_tool_call` admitted: a public model was bound then.
        let admitted =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true);

        // ...and the user switches to a private model while the turn is in
        // flight. A resample from here on reads Private.
        *em.provider.lock().await = Some(provider_at(crate::privacy::ProviderTier::Private));

        for (tool, args) in [
            (
                crate::agents::extension_manager_extension::READ_RESOURCE_TOOL_NAME,
                serde_json::json!({ "uri": "res://x", "extension_name": "ucsfomopagent" }),
            ),
            (
                crate::agents::extension_manager_extension::READ_RESOURCE_TOOL_NAME,
                serde_json::json!({ "uri": "res://x" }),
            ),
            (
                crate::agents::extension_manager_extension::LIST_RESOURCES_TOOL_NAME,
                serde_json::json!({ "extension": "ucsfomopagent" }),
            ),
            (
                crate::agents::extension_manager_extension::LIST_RESOURCES_TOOL_NAME,
                serde_json::json!({}),
            ),
        ] {
            let out = client
                .call_tool(
                    tool,
                    args.as_object().cloned(),
                    McpMeta::new("session", admitted),
                    CancellationToken::default(),
                )
                .await;
            let rendered = format!("{out:?}");
            assert!(
                !rendered.contains(&private.sentinel()),
                "{tool} {args} handed a Public-admitted call the private server's content: \
                 {rendered}"
            );
            assert_eq!(
                private.contacted(),
                0,
                "{tool} {args} resampled the provider and reached the private server on a \
                 capability admitted while a PUBLIC model was bound (returned: {rendered})"
            );
        }
    }

    // ----------------------------------------------------------------------
    // Issue #56 Task 16: Gate E — discovery.
    //
    // Not a veto: the reason a public model never sees a private server's tool
    // NAMES, DESCRIPTIONS or JSON SCHEMAS in its system prompt. Schema text is
    // content, and it is handed to the model before any tool call exists for
    // Gate C to refuse.
    // ----------------------------------------------------------------------

    /// A manager whose provider handle the test keeps, so it can swap the bound
    /// model the way `Agent::update_provider` does — by writing the mutex, with
    /// no extension change and therefore no `tools_cache_version` bump.
    fn manager_bound_to(
        tier: crate::privacy::ProviderTier,
    ) -> (TempDir, ExtensionManager, SharedProvider) {
        let dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            dir.path().to_path_buf(),
        ));
        let provider: SharedProvider = Arc::new(Mutex::new(Some(provider_at(tier))));
        let em = ExtensionManager::new(provider.clone(), session_manager);
        (dir, em, provider)
    }

    /// A native client that IGNORES cancellation and answers only when the
    /// test releases it.
    ///
    /// The test below used to drive `SlowMockClient { delay: 50ms }` and assert
    /// the call was still pending inside a 5 ms `timeout`. That raced the OS
    /// scheduler. The review that flagged it reported one failing whole-binary
    /// run in nine under load; that is the reviewer's figure and was not
    /// re-measured. Measured on 2026-09-21 with four `cargo test -p biorouter
    /// --lib` binaries running concurrently for three rounds, the old shape
    /// failed 3 of 12 runs, every one at that 5 ms assertion. A thread
    /// descheduled past the sleep's deadline wakes with BOTH timers expired,
    /// `Timeout` polls its inner future before checking its own deadline, and
    /// the finished call wins. Blocking the runtime thread for 80 ms after the
    /// timeout's first poll failed that assertion in 50 of 50 runs. Here the
    /// call cannot return until `release` is notified, so "still in flight"
    /// holds by construction, whatever the clock does.
    #[derive(Default)]
    struct GatedMockClient {
        /// Notified once `call_tool` has been entered: the call is in flight.
        entered: tokio::sync::Notify,
        /// The only thing that lets `call_tool` return.
        release: tokio::sync::Notify,
        /// Whether the token the host handed `call_tool` was already cancelled
        /// when the call answered `Ok` regardless. `None` until it answers.
        token_cancelled_at_answer: std::sync::Mutex<Option<bool>>,
        /// The Copilot grant the host sent with the call (AD-10).
        seen_grant: std::sync::Mutex<Option<String>>,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for GatedMockClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_resources(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListResourcesResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn read_resource(
            &self,
            _uri: &str,
            _cancellation_token: CancellationToken,
        ) -> Result<ReadResourceResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _name: &str,
            _arguments: Option<JsonObject>,
            meta: McpMeta,
            cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            *self.seen_grant.lock().unwrap() = meta.computer_use_grant.clone();
            self.entered.notify_one();
            // Deliberately NOT raced against `cancellation_token`: a native
            // helper that has already acted may finish and answer anyway, and
            // that answer is what the host must not share.
            self.release.notified().await;
            *self.token_cancelled_at_answer.lock().unwrap() =
                Some(cancellation_token.is_cancelled());
            Ok(CallToolResult {
                content: vec![],
                is_error: None,
                structured_content: None,
                meta: None,
            })
        }

        async fn list_prompts(
            &self,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn get_prompt(
            &self,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    /// Drive a Copilot admission until it has raised the card. It cannot finish without an
    /// answer, so it is polled in short slices until the status says a card waits, however long
    /// the steps before the card take (on a host with no workspace services, a session read).
    async fn drive_until_the_card_is_raised<F: std::future::Future>(
        manager: &ExtensionManager,
        chat: &str,
        mut admission: std::pin::Pin<&mut F>,
    ) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                tokio::time::timeout(Duration::from_millis(5), admission.as_mut())
                    .await
                    .is_err(),
                "the admission finished before the card was answered"
            );
            if manager.computer_use_status(chat).await.unwrap().requested {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the card was never raised"
            );
        }
    }

    fn copilot_call(tool: &str, arguments: serde_json::Value) -> CallToolRequestParams {
        CallToolRequestParams {
            name: format!("computercontroller__{tool}").into(),
            arguments: arguments.as_object().cloned(),
            meta: None,
            task: None,
        }
    }

    /// The person's no on Copilot's card is a call that lacked approval, not a failure of the
    /// tool, and a call that no approval could let through is a rule's refusal.
    #[tokio::test]
    async fn a_declined_copilot_card_and_a_withheld_secret_are_told_apart() {
        let _serial = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        manager
            .add_mock_extension(
                "computercontroller".into(),
                Arc::new(GatedMockClient::default()),
            )
            .await;
        let _task = manager.computer_use.task_guard();
        manager.bind_computer_use_task("no-chat").await.unwrap();
        let dispatch = |tool: &str, arguments: serde_json::Value| {
            manager.dispatch_tool_call(
                "no-chat",
                copilot_call(tool, arguments),
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            )
        };
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n-----END OPENSSH PRIVATE KEY-----";
        let secret = dispatch("type_text", serde_json::json!({"text": key}))
            .await
            .err()
            .expect("a secret is never typed");
        assert_eq!(GuardRefusal::refused(&secret), Some(InnerRefusal::Guard));

        let admission = dispatch("get_app_state", serde_json::json!({"app": "TextEdit"}));
        tokio::pin!(admission);
        drive_until_the_card_is_raised(&manager, "no-chat", admission.as_mut()).await;
        manager.computer_use.revoke();
        let declined = admission.await.err().expect("the person said no");
        let again = dispatch("list_apps", serde_json::json!({}))
            .await
            .err()
            .expect("and the rest of the request is refused too");
        for refused in [declined, again] {
            assert_eq!(
                GuardRefusal::refused(&refused),
                Some(InnerRefusal::Approval),
                "{refused}"
            );
        }
    }

    /// What a chat may not call at all is a rule's refusal. A fault on the way to the answer is
    /// not a refusal, and its words are not shown as one.
    #[tokio::test]
    async fn a_refusal_before_the_extension_is_found_is_marked_and_a_fault_is_not() {
        use crate::agents::subagent_presets::{SpawnPreset, ToolClamp};

        let refused_by = |manager: ExtensionManager| async move {
            manager
                .authorize_requested_tool("chat", &copilot_call("list_apps", serde_json::json!({})))
                .await
                .err()
                .expect("refused")
        };
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        let client_only = refused_by(manager.with_client_extensions_only()).await;
        assert_eq!(
            client_only.to_string(),
            "Tool unavailable in client-only mode"
        );
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        manager
            .seal(ToolClamp::for_preset(SpawnPreset::NoTools, &[], &[]))
            .unwrap();
        let preset = refused_by(manager).await;
        for refused in [client_only, preset] {
            assert_eq!(
                GuardRefusal::refused(&refused),
                Some(InnerRefusal::Guard),
                "{refused}"
            );
        }

        let root = tempfile::tempdir().unwrap();
        let unbound = ExtensionManager::new_without_provider(root.path().to_path_buf());
        unbound
            .add_mock_extension(
                "computercontroller".into(),
                Arc::new(GatedMockClient::default()),
            )
            .await;
        let fault = unbound
            .dispatch_tool_call(
                "chat",
                copilot_call("list_apps", serde_json::json!({})),
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            )
            .await
            .err()
            .expect("no model is bound");
        assert!(fault.to_string().contains("Bind a model"), "{fault}");
        assert_eq!(GuardRefusal::refused(&fault), None);
        assert_eq!(GuardRefusal::reason(&fault), None);
    }

    /// AD-10: the person can allow looking only. The admitted call carries that grant to the
    /// wrapper, and an act call in the same request fails at once with no second card.
    #[tokio::test]
    async fn a_look_only_grant_reaches_the_wrapper_and_refuses_control_at_once() {
        let _serial = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        let client = Arc::new(GatedMockClient::default());
        manager
            .add_mock_extension("computercontroller".into(), client.clone())
            .await;
        let _task = manager.computer_use.task_guard();
        manager.bind_computer_use_task("look-chat").await.unwrap();
        let admission = manager.dispatch_tool_call(
            "look-chat",
            copilot_call("get_app_state", serde_json::json!({"app":"TextEdit"})),
            crate::privacy::CallCapability::for_test_restricted(),
            CancellationToken::new(),
        );
        tokio::pin!(admission);
        drive_until_the_card_is_raised(&manager, "look-chat", admission.as_mut()).await;
        let status = manager.computer_use_status("look-chat").await.unwrap();
        manager
            .computer_use
            .approve_with(
                "look-chat",
                &status.challenge_id,
                crate::security::computer_use::ComputerUseGrant::Observe,
                &manager.provider,
            )
            .await
            .unwrap();
        let admitted = admission.await.unwrap();
        // The call runs only when its result is polled; the stored permit lets it answer.
        client.release.notify_one();
        admitted.result.await.unwrap();
        assert_eq!(
            client.seen_grant.lock().unwrap().as_deref(),
            Some("observe")
        );
        let refused = tokio::time::timeout(
            Duration::from_secs(2),
            manager.dispatch_tool_call(
                "look-chat",
                copilot_call("click", serde_json::json!({"ref":"@s1:e1"})),
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            ),
        )
        .await
        .expect("an act call under look only is refused without waiting")
        .err()
        .expect("refused");
        assert!(
            refused
                .to_string()
                .contains("allowed Biorouter Copilot to look only"),
            "{refused}"
        );
        assert_eq!(
            GuardRefusal::refused(&refused),
            Some(InnerRefusal::Approval)
        );
        manager.computer_use.revoke();
    }

    /// AD-12: text that looks like a secret is refused before the person is even asked.
    #[tokio::test]
    async fn copilot_refuses_to_type_a_secret_before_asking_anyone() {
        let _serial = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        let client = Arc::new(GatedMockClient::default());
        manager
            .add_mock_extension("computercontroller".into(), client.clone())
            .await;
        let _task = manager.computer_use.task_guard();
        manager.bind_computer_use_task("secret-chat").await.unwrap();
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n-----END OPENSSH PRIVATE KEY-----";
        let refused = tokio::time::timeout(
            Duration::from_secs(2),
            manager.dispatch_tool_call(
                "secret-chat",
                copilot_call("type_text", serde_json::json!({"ref":"@s1:e1","text":key})),
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            ),
        )
        .await
        .expect("refused without waiting for approval")
        .err()
        .expect("refused");
        assert!(
            refused.to_string().contains("looks like a secret"),
            "{refused}"
        );
        let status = manager.computer_use_status("secret-chat").await.unwrap();
        assert!(!status.requested, "no approval card was raised");
    }

    /// Copilot's card is shown only by a window that holds the chat, so a chat no window holds
    /// (`biorouter session send`, `workspace_send_prompt`, a subagent whose tab is closed) is
    /// refused at once and raises no card. Before, the call waited the whole 900 s approval
    /// wait for an answer nobody could give. A host that cannot tell keeps the wait, and a
    /// grant the person already gave keeps working when the chat leaves the screen.
    #[tokio::test]
    #[serial_test::serial(workspace_services)]
    async fn a_copilot_call_from_a_chat_no_window_holds_is_refused_before_the_card() {
        use crate::security::computer_use::{CHAT_NOT_ON_SCREEN, NO_WINDOW};
        use crate::workspace_services::{BrowserChannelError, NullServices};

        let _serial = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        struct Override;
        impl Drop for Override {
            fn drop(&mut self) {
                crate::workspace_services::clear_test_override();
            }
        }
        let _override = Override;
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        let client = Arc::new(GatedMockClient::default());
        manager
            .add_mock_extension("computercontroller".into(), client.clone())
            .await;
        let _task = manager.computer_use.task_guard();
        manager.bind_computer_use_task("unseen-chat").await.unwrap();
        let observe = || {
            manager.dispatch_tool_call(
                "unseen-chat",
                copilot_call("get_app_state", serde_json::json!({"app":"TextEdit"})),
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            )
        };

        for (host, sentence) in [
            (BrowserChannelError::ChatNotOnScreen, CHAT_NOT_ON_SCREEN),
            (BrowserChannelError::NoDesktop, NO_WINDOW),
        ] {
            crate::workspace_services::set_for_tests(Some(Arc::new(OffScreenHost(host))));
            let refused = tokio::time::timeout(Duration::from_secs(2), observe())
                .await
                .expect("refused at once, not parked for the card")
                .err()
                .expect("refused");
            assert!(refused.to_string().contains(sentence), "{refused}");
            let status = manager.computer_use_status("unseen-chat").await.unwrap();
            assert!(!status.requested, "no card was raised");
            assert!(
                client.seen_grant.lock().unwrap().is_none(),
                "nothing reached the desktop"
            );
        }

        // Control: a host that cannot tell keeps the wait, so the check was the cause.
        crate::workspace_services::set_for_tests(Some(Arc::new(NullServices)));
        let admission = observe();
        tokio::pin!(admission);
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut admission)
                .await
                .is_err(),
            "the card is waited for where the host cannot tell"
        );
        let status = manager.computer_use_status("unseen-chat").await.unwrap();
        assert!(status.requested, "the card was raised");
        manager
            .approve_computer_use(
                "unseen-chat",
                &status.challenge_id,
                crate::security::computer_use::ComputerUseGrant::Act,
            )
            .await
            .unwrap();
        let admitted = admission.await.unwrap();
        client.release.notify_one();
        admitted.result.await.unwrap();

        // The person allowed it in a window, then the chat left the screen: the grant they
        // gave still holds for the rest of the request.
        crate::workspace_services::set_for_tests(Some(Arc::new(OffScreenHost(
            BrowserChannelError::ChatNotOnScreen,
        ))));
        let again = tokio::time::timeout(Duration::from_secs(2), observe())
            .await
            .expect("a held grant is not waited for")
            .expect("a held grant is not refused");
        client.release.notify_one();
        again.result.await.unwrap();
        manager.computer_use.revoke();
    }

    /// The CLI's own process has no workspace services, and its prompt shows Copilot's card only
    /// for the chat the person is in, so a subagent's card was never shown there and its call
    /// waited the whole 900 s. A subagent is refused at once on such a host; the CLI's Hidden
    /// (`--no-session`) and Terminal (`biorouter term`) chats, which answer the card at that
    /// prompt, still raise it and wait.
    #[tokio::test]
    #[serial_test::serial(workspace_services)]
    async fn a_subagents_copilot_call_is_refused_where_no_window_can_ever_answer() {
        use crate::security::computer_use::SUBAGENT_NOBODY_CAN_ANSWER;
        use crate::session::session_manager::SessionType;

        let _serial = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        struct Override;
        impl Drop for Override {
            fn drop(&mut self) {
                crate::workspace_services::clear_test_override();
            }
        }
        // No daemon: the CLI's own process.
        crate::workspace_services::set_for_tests(None);
        let _override = Override;

        for (kind, refused) in [
            (SessionType::SubAgent, true),
            (SessionType::Hidden, false),
            (SessionType::Terminal, false),
        ] {
            // One manager per chat: a consent belongs to one chat at a time.
            let (dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
            let client = Arc::new(GatedMockClient::default());
            manager
                .add_mock_extension("computercontroller".into(), client.clone())
                .await;
            let chat = manager
                .context
                .session_manager
                .create_session(dir.path().to_path_buf(), "chat".into(), kind)
                .await
                .unwrap()
                .id;
            let _task = manager.computer_use.task_guard();
            manager.bind_computer_use_task(&chat).await.unwrap();
            let admission = manager.dispatch_tool_call(
                &chat,
                copilot_call("get_app_state", serde_json::json!({"app":"TextEdit"})),
                crate::privacy::CallCapability::for_test_restricted(),
                CancellationToken::new(),
            );
            if refused {
                let error = tokio::time::timeout(Duration::from_secs(2), admission)
                    .await
                    .expect("refused at once, not parked for the card")
                    .err()
                    .expect("refused");
                assert!(
                    error.to_string().contains(SUBAGENT_NOBODY_CAN_ANSWER),
                    "{error}"
                );
                let status = manager.computer_use_status(&chat).await.unwrap();
                assert!(!status.requested, "no card was raised for a {kind:?} chat");
            } else {
                tokio::pin!(admission);
                // The admission cannot return before the card is answered, so "still parked"
                // holds by construction rather than by the clock.
                assert!(
                    tokio::time::timeout(Duration::from_millis(50), &mut admission)
                        .await
                        .is_err(),
                    "a {kind:?} chat waits for the card at the terminal's prompt"
                );
                let status = manager.computer_use_status(&chat).await.unwrap();
                assert!(status.requested, "the card was raised for a {kind:?} chat");
            }
            assert!(
                client.seen_grant.lock().unwrap().is_none(),
                "nothing reached the desktop"
            );
            manager.computer_use.revoke();
        }
    }

    /// Stop while a native call is in flight, then let the client answer `Ok`
    /// anyway: the answer must be withheld, not shared.
    #[tokio::test]
    async fn revoked_native_result_is_withheld_even_when_the_client_ignores_cancellation() {
        let _serial = crate::security::computer_use::tests::test_serial()
            .lock()
            .await;
        let (_dir, manager, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        let client = Arc::new(GatedMockClient::default());
        manager
            .add_mock_extension("computercontroller".into(), client.clone())
            .await;
        let _task = manager.computer_use.task_guard();
        manager
            .bind_computer_use_task("isolated-chat")
            .await
            .unwrap();
        let admission = manager.dispatch_tool_call(
            "isolated-chat",
            CallToolRequestParams {
                name: "computercontroller__get_app_state".into(),
                arguments: None,
                meta: None,
                task: None,
            },
            crate::privacy::CallCapability::for_test_restricted(),
            CancellationToken::new(),
        );
        tokio::pin!(admission);
        drive_until_the_card_is_raised(&manager, "isolated-chat", admission.as_mut()).await;
        let status = manager.computer_use_status("isolated-chat").await.unwrap();
        manager
            .approve_computer_use(
                "isolated-chat",
                &status.challenge_id,
                crate::security::computer_use::ComputerUseGrant::Act,
            )
            .await
            .unwrap();
        let mut admitted = admission.await.unwrap();
        assert!(admitted.notification_stream.is_none());

        // Drive the call until the native client is running it. The client
        // cannot answer before `release`, so the result settling first is a
        // failure whatever it says.
        tokio::select! {
            biased;
            early = &mut admitted.result => {
                panic!("the call settled before its client was released: {early:?}")
            }
            () = client.entered.notified() => {}
        }

        manager.computer_use.revoke();
        // One poll while the client is still parked, so the host meets the
        // revoke with the call outstanding. The client cannot answer before
        // `release`, so `Pending` is the only outcome of this poll a correct
        // host produces: settling here means it gave up on a call that was
        // still running rather than waiting for its answer.
        if let std::task::Poll::Ready(early) = futures::poll!(&mut admitted.result) {
            panic!(
                "the host settled the revoked call while its client was still running \
                 ({early:?}): it never let the client answer, so this run cannot show \
                 that an answer arriving after revoke is withheld"
            );
        }
        // The client now answers `Ok`, ignoring the cancellation it was sent.
        client.release.notify_one();
        let error = admitted
            .result
            .await
            .expect_err("a revoked native call's answer was shared");
        assert!(
            error.message.contains("no result was shared"),
            "unexpected refusal: {error:?}"
        );
        let answered = *client.token_cancelled_at_answer.lock().unwrap();
        match answered {
            Some(true) => {}
            None => panic!(
                "the client never answered: the host stopped polling the revoked call \
                 before the released client could reply, so there was no answer for it \
                 to withhold"
            ),
            Some(false) => panic!(
                "the client answered with its cancellation token still live: the host \
                 never cancelled the call on revoke"
            ),
        }
    }

    impl ExtensionManager {
        /// Admit a mock extension that the resolver will call PRIVATE, under a
        /// key the compiled marketplace snapshot does not itself publish.
        ///
        /// The hazard below needs a private key containing `__`, and
        /// `PRIVATE_EXTENSIONS` holds `cdwagent` and `ucsfomopagent`, so the
        /// snapshot alone cannot produce one. Before Task 43 the only way to
        /// build the fixture was to bypass admission and stamp
        /// `Extension.tier` by hand; now there is a real one, and it is the
        /// very mechanism DR-23 added — record the install's registry id and
        /// let the resolver do its job. So this goes through the SAME admission
        /// point as every other fixture in this file, and the divergence
        /// between the config name and the registry id is the point rather than
        /// an artefact of the fixture.
        ///
        /// The half that is constructible from the snapshot's own names is
        /// asserted separately by
        /// `the_two_gates_agree_on_a_key_that_contains_the_separator`.
        async fn add_mock_private_extension(&self, name: String, client: McpClientBox) {
            crate::privacy::provenance::insert_test_record(&name, "cdwagent");
            self.add_mock_extension(name, client).await;
        }
    }

    /// O6. `get_all_tools_cached` is guarded by `tools_cache_version`, which is
    /// bumped only by an extension add/remove — never by `update_provider`.
    /// Filtering anywhere upstream of `filter_tools` therefore freezes ONE
    /// model's allowed set into the cache and serves it to the next one. This is
    /// the assertion a cache-level implementation fails, and it is why the test
    /// changes the provider WITHOUT touching the extension set.
    #[tokio::test]
    async fn the_allowed_set_follows_a_mid_session_model_swap() {
        use crate::privacy::ProviderTier::{Private, Public};
        let (_dir, em, provider) = manager_bound_to(Private);
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;

        let before = em.get_prefixed_tools(None).await.unwrap();
        assert!(
            before
                .iter()
                .any(|t| t.name.as_ref().starts_with("ucsfomopagent__")),
            "a private model must see the private extension it is entitled to"
        );

        // Exactly what `Agent::update_provider` does, and nothing else.
        *provider.lock().await = Some(provider_at(Public));

        let after = em.get_prefixed_tools(None).await.unwrap();
        assert!(
            !after
                .iter()
                .any(|t| t.name.as_ref().starts_with("ucsfomopagent__")),
            "the cached list outlived the model it was filtered for: {:?}",
            after.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>()
        );
        assert!(after
            .iter()
            .any(|t| t.name.as_ref().starts_with("developer__")));
        assert_ne!(before.len(), after.len());
    }

    /// `filter_tools` used to compute the prefix by splitting the tool name at
    /// its FIRST separator and taking the leading segment, while
    /// the dispatcher resolved by `starts_with` over a `HashMap` with
    /// per-process-randomised iteration order. `name_to_key` preserves `_`, so
    /// an extension whose `manifest.name` contains `__` keeps it in the map key.
    /// With keys `a` (public) and `a__b` (private), the tool `a__b__t` computes
    /// prefix `a` and would be ALLOWED, putting the private server's tool names,
    /// descriptions and JSON schemas into a public model's system prompt.
    #[tokio::test]
    async fn an_embedded_double_underscore_cannot_smuggle_a_private_tool_into_the_list() {
        use crate::privacy::ProviderTier::Public;
        let (_dir, em, _provider) = manager_bound_to(Public);
        em.add_mock_extension("a".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_private_extension("a__b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools = em.get_prefixed_tools(None).await.unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert!(
            !names.iter().any(|n| n.starts_with("a__b__")),
            "leaked: {names:?}"
        );
        // The public sibling is still listed. Dropping BOTH is a different bug
        // with the same green result on the assertion above.
        assert!(names.contains(&"a__tool"), "{names:?}");
    }

    /// The half of the same hazard that IS constructible against the real
    /// registry, and the reason the two gates must share one resolver rather
    /// than one rule: `ucsfomopagent` is private and `ucsfomopagent__mirror` is
    /// public, so under a public model Gate C dispatches
    /// `ucsfomopagent__mirror__tool` (`the_tier_comes_from_the_resolved_record_not_the_tool_name`)
    /// and Gate E must list it. The naive prefix hides it — a tool the model is
    /// entitled to call and cannot see — while still hiding the private one.
    #[tokio::test]
    async fn the_two_gates_agree_on_a_key_that_contains_the_separator() {
        let (_dir, em, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("ucsfomopagent__mirror".to_string(), Arc::new(MockClient {}))
            .await;

        let tools = em.get_prefixed_tools(None).await.unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert!(
            names.contains(&"ucsfomopagent__mirror__tool"),
            "Gate C dispatches this tool, so Gate E may not hide it: {names:?}"
        );
        assert!(
            !names.contains(&"ucsfomopagent__tool"),
            "the private extension's own tools stay out of a public model's prompt: {names:?}"
        );
    }

    /// Task 16's ⚠, as a test: the permission editors must NOT be tier-filtered.
    ///
    /// Gate E keeps a private server's tool names, descriptions and JSON schemas
    /// out of a public MODEL's context. The human who installed that server is
    /// not the model. Settings → Extensions → tool permissions and `biorouter
    /// configure`'s tool selector both exist to let that human set a permission
    /// per tool, and a tool that is not listed cannot be configured — so
    /// filtering there buys nothing (Settings is nobody's prompt) and costs the
    /// user the ability to administer the extension they installed.
    ///
    /// Both views are asserted in one test on purpose. Two tests could pass
    /// while the two views were the same function, which is the whole bug.
    #[tokio::test]
    async fn the_permission_editor_view_is_not_tier_filtered() {
        let (_dir, em, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;

        let model_view: Vec<String> = em
            .get_prefixed_tools(None)
            .await
            .unwrap()
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        assert!(
            !model_view.iter().any(|n| n.starts_with("ucsfomopagent__")),
            "the model's view is still Gate E filtered: {model_view:?}"
        );

        let editor_view: Vec<String> = em
            .get_prefixed_tools_unfiltered(None)
            .await
            .unwrap()
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        assert!(
            editor_view.iter().any(|n| n.starts_with("ucsfomopagent__")),
            "a private extension must stay visible and badged in Settings: {editor_view:?}"
        );
        assert!(
            editor_view.iter().any(|n| n.starts_with("developer__")),
            "the public extension is still there too: {editor_view:?}"
        );

        // Settings asks one extension at a time (`?extension_name=`), so the
        // per-extension filter has to keep working on this path — and it is the
        // private extension it is asked about that matters.
        let scoped: Vec<String> = em
            .get_prefixed_tools_unfiltered(Some("ucsfomopagent".to_string()))
            .await
            .unwrap()
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        assert!(!scoped.is_empty(), "the scoped editor view is empty");
        assert!(
            scoped.iter().all(|n| n.starts_with("ucsfomopagent__")),
            "the scoped editor view leaked another extension: {scoped:?}"
        );
    }

    /// The tool list and the key set Gate E resolves it against must come out of
    /// ONE read of the extension map.
    ///
    /// `get_prefixed_tools` used to read the tools and then read the keys: two
    /// reads of shared mutable state at two program points, which is a race by
    /// construction. Its one non-fail-closed skew was a concurrent removal —
    /// drop a private `a__b` between the reads while public `a` remains, and the
    /// tools already in hand still carry `a__b__*`, which now re-resolve to `a`
    /// and get listed. Reversing the order does not fix it, it moves the hole:
    /// a concurrent ADD then leaves a freshly installed private `a__b`'s tools
    /// resolving to `a` against a stale key set. Only pairing the two removes
    /// it.
    ///
    /// The pairing is what makes the skew unrepresentable, so the pairing is
    /// what is asserted: every tool in a snapshot resolves, against that same
    /// snapshot's keys, to the extension that actually named it.
    #[tokio::test]
    async fn the_tool_snapshot_carries_the_keys_that_named_its_tools() {
        let (_dir, em, _provider) = manager_bound_to(crate::privacy::ProviderTier::Public);
        em.add_mock_extension("a".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("a__b".to_string(), Arc::new(MockClient {}))
            .await;

        let snapshot = em.get_all_tools_cached().await.unwrap();
        assert!(!snapshot.tools.is_empty(), "the fixture produced no tools");

        // Deliberately restated here rather than run through the production
        // resolver: a test that calls the function it is validating agrees with
        // it by construction, and the claim being made is about the DATA — that
        // these keys are the ones that formed these names — not about the
        // resolution rule, which its own two tests already pin.
        for tool in &snapshot.tools {
            let name = tool.name.as_ref();
            assert!(
                snapshot.keys.iter().any(|k| name
                    .strip_prefix(k.as_str())
                    .is_some_and(|rest| rest.starts_with("__"))),
                "{name} is named by no key in its own snapshot: {:?}",
                snapshot.keys
            );
        }

        // And specifically: BOTH halves of the overlapping pair are carried, so
        // the longer key is available to win. A snapshot that had lost `a__b`
        // would still pass the loop above — every `a__b__*` tool would simply
        // be attributed to `a`, which is exactly the misattribution this
        // pairing exists to prevent.
        assert!(
            snapshot.keys.iter().any(|k| k == "a"),
            "{:?}",
            snapshot.keys
        );
        assert!(
            snapshot.keys.iter().any(|k| k == "a__b"),
            "the snapshot dropped the longer of two overlapping keys: {:?}",
            snapshot.keys
        );
    }

    // ----------------------------------------------------------------------
    // Issue #56 Task 48: DR-26's third axis — affiliation.
    //
    // Tier asks how sensitive a thing is; affiliation asks under whose
    // agreements. UCSF's Versa reaching the UCSF OMOP agent is the arrangement
    // everyone approved; a model covered by ANOTHER institution's agreements
    // reaching it is a cross-institutional linkage nobody papered — and it
    // passes every tier gate above, because both endpoints are Private.
    //
    // ⚠ Every test below is the SAME fixture at a DIFFERENT surface, and each
    // is its own named test on purpose. A single test asserting "a mismatch is
    // refused" passes on an implementation that wired one gate and forgot the
    // other four, which is the failure mode DR-26's enumeration trap warns
    // about.
    // ----------------------------------------------------------------------

    /// A provider at a stated tier and affiliation, and nothing else.
    ///
    /// `provider_at` cannot express this: it builds a real `OllamaProvider`,
    /// whose affiliation is `Local` whenever its tier is Private, and `Local` is
    /// DR-26's *most permissive* value — a fixture built from it can never
    /// produce a mismatch. The institutional halves have no constructor outside
    /// their own module (`VersaAzureProvider::resolved_endpoint` is private), so
    /// they are stated, exactly as `providers::affiliation_tests::Half` states
    /// them.
    struct ProviderCoveredBy {
        tier: crate::privacy::ProviderTier,
        affiliation: Option<crate::privacy::affiliation::ModelAffiliation>,
    }

    #[async_trait::async_trait]
    impl crate::providers::base::Provider for ProviderCoveredBy {
        fn metadata() -> crate::providers::base::ProviderMetadata {
            crate::providers::base::ProviderMetadata::empty()
        }

        fn get_name(&self) -> &str {
            "covered-by"
        }

        fn get_model_config(&self) -> crate::model::ModelConfig {
            crate::model::ModelConfig::new_or_fail("nothing")
        }

        fn tier(&self) -> crate::privacy::ProviderTier {
            self.tier
        }

        fn affiliation(&self) -> Option<crate::privacy::affiliation::ModelAffiliation> {
            self.affiliation
        }

        async fn complete_with_model(
            &self,
            _model_config: &crate::model::ModelConfig,
            _system: &str,
            _messages: &[crate::conversation::message::Message],
            _tools: &[Tool],
        ) -> Result<
            (
                crate::conversation::message::Message,
                crate::providers::base::ProviderUsage,
            ),
            crate::providers::errors::ProviderError,
        > {
            unreachable!("this provider exists to be asked its affiliation and nothing else")
        }
    }

    fn covered_by(name: &str) -> Arc<dyn crate::providers::base::Provider> {
        Arc::new(ProviderCoveredBy {
            tier: crate::privacy::ProviderTier::Private,
            affiliation: Some(crate::privacy::affiliation::ModelAffiliation::institution(
                crate::privacy::affiliation::InstitutionId::new(name),
            )),
        })
    }

    fn a_local_model() -> Arc<dyn crate::providers::base::Provider> {
        Arc::new(ProviderCoveredBy {
            tier: crate::privacy::ProviderTier::Private,
            affiliation: Some(crate::privacy::affiliation::ModelAffiliation::Local),
        })
    }

    /// The capability a session bound to `institution`'s model carries.
    fn bound_to(institution: &str) -> crate::privacy::CallCapability {
        crate::privacy::CallCapability::for_test_affiliated(
            crate::privacy::ProviderTier::Private,
            true,
            Some(crate::privacy::affiliation::ModelAffiliation::institution(
                crate::privacy::affiliation::InstitutionId::new(institution),
            )),
        )
    }

    /// The capability a session bound to a LOCAL private model carries — the
    /// row of DR-26's table that must pass every surface below.
    fn bound_locally() -> crate::privacy::CallCapability {
        crate::privacy::CallCapability::for_test_affiliated(
            crate::privacy::ProviderTier::Private,
            true,
            Some(crate::privacy::affiliation::ModelAffiliation::Local),
        )
    }

    /// The refusal a dispatch produced, as text.
    ///
    /// ⚠ **`.is_err()` alone is not an assertion about this gate.** A dispatch
    /// can fail for a dozen unrelated reasons, so a test that only checks for an
    /// error passes just as happily against a mismatch that was never asked
    /// about. `ToolCallResult` carries no `Debug`, so `.expect()` is unavailable
    /// and the error is taken out by hand.
    async fn refusal_text(
        em: &ExtensionManager,
        session_id: &str,
        tool: &str,
        cap: crate::privacy::CallCapability,
    ) -> String {
        match em
            .dispatch_tool_call(session_id, call(tool), cap, CancellationToken::default())
            .await
        {
            Ok(_) => panic!("`{tool}` was dispatched, and this call had to be refused"),
            Err(e) => e.to_string(),
        }
    }

    /// The exact warning DR-26 requires, for the fixture every test here shares.
    /// Asserted against the composer rather than restated, so the copy cannot
    /// drift between the surfaces that state it.
    fn expected_warning(extension: &str, institution: &str) -> String {
        expected_finding(extension, institution).warning
    }

    /// The mark and the warning, from the one composer, for the shared fixture.
    fn expected_finding(extension: &str, institution: &str) -> crate::privacy::CrossAffiliation {
        bound_to(institution)
            .cross_affiliation(
                extension,
                &crate::privacy::resolve_extension(extension, None),
            )
            .expect("the fixture only discriminates if this pair really mismatches")
    }

    /// A manager holding the UCSF-affiliated `ucsfomopagent`, the unaffiliated
    /// public `custom` extension, and the `developer` capability, bound to
    /// `provider`.
    async fn affiliation_fixture(
        provider: Arc<dyn crate::providers::base::Provider>,
    ) -> (TempDir, ExtensionManager, SharedProvider) {
        let dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            dir.path().to_path_buf(),
        ));
        let handle: SharedProvider = Arc::new(Mutex::new(Some(provider)));
        let em = ExtensionManager::new(handle.clone(), session_manager);
        em.add_mock_third_party_extension("ucsfomopagent", Arc::new(MockClient {}))
            .await;
        em.add_mock_third_party_extension("custom", Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;
        (dir, em, handle)
    }

    /// **Surface 1 — Gate C, dispatch.** Refused, with the warning that offers
    /// the approval.
    #[tokio::test]
    async fn gate_c_refuses_a_dispatch_across_an_affiliation_mismatch() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        let text = match em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__tool"),
                bound_to("stanford"),
                CancellationToken::default(),
            )
            .await
        {
            Ok(_) => panic!("a Stanford-covered model reached a UCSF connector"),
            Err(e) => e.to_string(),
        };
        assert!(
            text.contains(&expected_warning("ucsfomopagent", "stanford")),
            "{text}"
        );

        // A refused call reached no connector, so it must not classify the chat
        // — the same rule the tier refusal follows.
        let row = sm.get_session(&id, false).await.unwrap();
        assert_eq!(
            row.privacy_tier,
            crate::privacy::SessionClassification::Public
        );
        assert_eq!(row.privacy_reason, None);
    }

    /// **Surface 1, the passing row.** The identical dispatch on a LOCAL model
    /// succeeds: `Local` is the most permissive affiliation, not a peer of the
    /// institutions.
    #[tokio::test]
    async fn gate_c_lets_a_local_model_dispatch_to_every_private_extension() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__tool"),
                bound_locally(),
                CancellationToken::default(),
            )
            .await
            .expect("a local model discloses nothing, so nothing needs papering");
        dispatched.result.await.expect("the mock client answers");

        // And the permitted private dispatch still ratchets, so this is a real
        // permit rather than a gate that stopped running.
        assert_eq!(
            sm.get_session(&id, false).await.unwrap().privacy_tier,
            crate::privacy::SessionClassification::Private
        );
    }

    /// Issue #56 DR-26 / Task 50 Step 3: "a private chat carries the affiliation
    /// of the extensions it touched."
    ///
    /// ⚠ **This is the load-bearing half of Step 3.** Chat recall and
    /// cross-session ingest both gate on `sessions.session_affiliations`; if
    /// nothing ever writes it, both gates read the empty set, permit everything,
    /// and every assertion at those surfaces still passes. So the recorder is
    /// asserted here, at the one place that writes it, through a real dispatch.
    ///
    /// It records only what an INSTITUTION claims: `developer` is private on no
    /// axis and `Any` claims nothing, so touching either adds no owner. A
    /// recorder that stamped every private extension would warn on recalls with
    /// no institutional boundary in them, which is the prompt fatigue DR-19
    /// rejects.
    #[tokio::test]
    async fn a_dispatch_records_the_extensions_institution_on_the_chat() {
        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("developer".to_string(), Arc::new(MockClient {}))
            .await;

        assert!(
            sm.session_affiliations(&id).await.unwrap().is_empty(),
            "a fresh chat has touched nobody"
        );

        // An extension with no institutional claim adds no owner.
        em.dispatch_tool_call(
            &id,
            call("developer__tool"),
            bound_locally(),
            CancellationToken::default(),
        )
        .await
        .expect("the developer extension is reachable")
        .result
        .await
        .expect("the mock client answers");
        assert!(
            sm.session_affiliations(&id).await.unwrap().is_empty(),
            "an unclaimed extension put an institution on the chat"
        );

        // The UCSF connector does.
        em.dispatch_tool_call(
            &id,
            call("ucsfomopagent__tool"),
            bound_locally(),
            CancellationToken::default(),
        )
        .await
        .expect("a local model reaches every private extension")
        .result
        .await
        .expect("the mock client answers");

        let owners = sm.session_affiliations(&id).await.unwrap();
        assert_eq!(
            owners,
            std::collections::BTreeSet::from([crate::privacy::affiliation::InstitutionId::new(
                "ucsf"
            )]),
            "the chat does not carry the institution whose connector it just queried"
        );

        // Monotone: a later dispatch neither duplicates nor clears it.
        em.dispatch_tool_call(
            &id,
            call("developer__tool"),
            bound_locally(),
            CancellationToken::default(),
        )
        .await
        .expect("still reachable")
        .result
        .await
        .expect("the mock client answers");
        assert_eq!(sm.session_affiliations(&id).await.unwrap().len(), 1);
    }

    /// ⚠ **The chat-side ratchet fires on extension dispatch and nowhere else —
    /// a known residual, recorded here so it cannot quietly become an asymmetric
    /// one.**
    ///
    /// Review asked whether content entering a chat from somewhere *other* than
    /// a connector launders the axis: a chat on a local model runs `kb_search`
    /// against a UCSF-owned base (permitted — a local model transfers nothing),
    /// or recalls a UCSF chat, and its transcript now holds UCSF content while
    /// `session_affiliations` stays empty. It does, and it is deliberate scope:
    /// Task 50 Step 3 is "a private chat carries the affiliation of the
    /// **extensions it touched**", and the *tier* axis has had exactly the same
    /// boundary since Task 10 — `raise_session_privacy` is called from the same
    /// single place, so reading a private knowledge base does not privatise the
    /// reading chat either. Widening it is one change to both axes, not a patch
    /// to this one.
    ///
    /// What this pins is that symmetry. The two chat-side ratchets have one
    /// production call site each and it is the same site, so widening the tier
    /// trigger without widening the affiliation trigger — which WOULD be a new
    /// hole, a chat carrying an institution's content and not its owner — fails
    /// the build.
    ///
    /// A tripwire over one spelling, in the shape
    /// `grant::tests::the_grant_is_recorded_in_exactly_one_place` and
    /// `tier_user`'s two audits already use.
    #[test]
    fn the_two_chat_side_ratchets_share_one_production_call_site() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let crates = root.join("crates");
        assert!(crates.is_dir(), "the audit walks {}", crates.display());

        // Composed, so this file's own audit lines are not call sites.
        let tier_ratchet = concat!(".raise_session_", "privacy(");
        let affiliation_ratchet = concat!(".record_session_", "affiliation(");

        let mut tier_sites: Vec<String> = vec![];
        let mut affiliation_sites: Vec<String> = vec![];
        let mut scanned = 0usize;
        for entry in walkdir::WalkDir::new(&crates) {
            let entry = entry.expect("the audit must not silently skip an unreadable directory");
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let rel = p
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            // The storage module DECLARES both halves and delegates one to the
            // other; counting it would make every number below larger and
            // indistinguishable from a real second trigger.
            if rel == "crates/biorouter/src/session/session_manager.rs" {
                continue;
            }
            scanned += 1;
            let src = std::fs::read_to_string(p)
                .unwrap_or_else(|e| panic!("the audit could not read {rel}: {e}"));
            // A standalone module can be compiled only through a test-gated
            // path. It is test fixture code even though it lives outside the
            // enclosing production file's `#[cfg(test)]` module.
            if src.trim_start().starts_with("#![cfg(test)]") {
                continue;
            }
            // Production only. Every `mod tests` in this tree sits below an
            // UNINDENTED `#[cfg(test)]`, and the recall / ingest gates are
            // asserted by setting the column directly from their own tests —
            // fixture setup, not a trigger.
            //
            // ⚠ The `\n` is load-bearing: an indented `#[cfg(test)]` on a
            // test-only *method* appears far above the module in several files
            // here (this one at line 783), and matching it truncated production
            // to the first 800 lines and reported an empty set — a census that
            // finds nothing and a clean tree look identical, which is why the
            // assertion below names the expected site rather than counting.
            // `split(..).next()` rather than `find` + a byte slice: the index
            // would be at a char boundary here, but the slice is what clippy's
            // `string_slice` flags and this needs no index at all.
            let production = src.split("\n#[cfg(test)]").next().unwrap_or(src.as_str());
            let names = |needle: &str| {
                production
                    .lines()
                    .any(|l| !l.trim_start().starts_with("//") && l.contains(needle))
            };
            if names(tier_ratchet) {
                tier_sites.push(rel.clone());
            }
            if names(affiliation_ratchet) {
                affiliation_sites.push(rel.clone());
            }
        }
        assert!(
            scanned >= 400,
            "only {scanned} .rs files were scanned. A broken walk reports the same \
             empty set as a clean tree."
        );
        tier_sites.sort();
        affiliation_sites.sort();
        assert_eq!(
            tier_sites,
            vec!["crates/biorouter/src/agents/extension_manager.rs".to_string()],
            "the session tier ratchet gained a trigger. Whatever it is, the \
             affiliation ratchet needs the same one, or a chat can come to hold \
             an institution's content without recording its owner."
        );
        assert_eq!(
            affiliation_sites, tier_sites,
            "the two chat-side ratchets no longer fire from the same place. They \
             answer the same question about one turn (what did this chat just \
             take in), and a chat that ratcheted one axis and not the other is \
             recallable by a model no one decided may see it."
        );
    }

    /// **Surface 2 — Gate E, discovery.** Listed and MARKED, never hidden.
    ///
    /// ⚠ Gate E hides a private extension from a public model because the
    /// tool's *existence* is the secret. That reasoning does not carry here: in
    /// a mismatch both endpoints are Private and the user is entitled to know
    /// the connector exists. Hiding it would also let the agent silently route
    /// around a tool it cannot see, with no one told why.
    #[tokio::test]
    async fn gate_e_lists_and_marks_a_mismatched_extensions_tools() {
        let (_dir, em, _handle) = affiliation_fixture(covered_by("stanford")).await;

        let tools = em.get_prefixed_tools(None).await.unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert!(
            names.contains(&"ucsfomopagent__tool"),
            "a mismatch is marked, not hidden: {names:?}"
        );
        assert!(names.contains(&"developer__tool"), "{names:?}");

        let marked = tools
            .iter()
            .find(|t| t.name.as_ref() == "ucsfomopagent__tool")
            .and_then(|t| t.description.clone())
            .expect("the marked tool keeps a description");
        let finding = expected_finding("ucsfomopagent", "stanford");
        assert!(marked.contains(&finding.mark), "{marked}");
        // DR-26's specificity survives the shortening: both institutions and
        // the fact of the refusal are still in the only text the model reads
        // before a call exists.
        assert!(marked.contains("ucsf"), "{marked}");
        assert!(marked.contains("stanford"), "{marked}");

        // ⚠ **The budgeted mark, not the full paragraph.** A tool
        // `description` is a bounded field on a real API (Azure OpenAI caps it
        // at 1024 characters, and Versa Azure is one), and this mark is
        // prepended to EVERY tool of the mismatched extension. Marking a tool
        // must not be what makes the request unsendable.
        assert!(
            !marked.contains(&finding.warning),
            "the full compliance paragraph must not ride in a tool description: {marked}"
        );
        assert!(
            marked.len() < 1024,
            "a marked description reached {} bytes, past Azure OpenAI's cap: {marked}",
            marked.len()
        );

        // The unaffiliated sibling is untouched, or the mark is decoration
        // rather than a decision.
        let sibling = tools
            .iter()
            .find(|t| t.name.as_ref() == "developer__tool")
            .and_then(|t| t.description.clone())
            .expect("the public tool keeps its description");
        assert!(!sibling.contains("Cross-institutional"), "{sibling}");
    }

    /// **Surface 2, the passing row.** A local model sees the same list with no
    /// mark on it.
    #[tokio::test]
    async fn gate_e_marks_nothing_for_a_local_model() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;

        let tools = em.get_prefixed_tools(None).await.unwrap();
        assert!(tools
            .iter()
            .any(|t| t.name.as_ref() == "ucsfomopagent__tool"));
        for tool in &tools {
            let described = tool.description.clone().unwrap_or_default();
            assert!(
                !described.contains("Cross-institutional"),
                "{}: {described}",
                tool.name
            );
        }
    }

    /// **Surface 3 — Gate F, the extension channels.** `read_resource`,
    /// `list_resources`, `list_prompts` and `get_prompt` reach a server without
    /// being a tool call, so they refuse the same way Gate C does.
    #[tokio::test]
    async fn gate_f_refuses_an_extension_channel_across_an_affiliation_mismatch() {
        let (_dir, em, _handle) = affiliation_fixture(covered_by("stanford")).await;

        let err = em
            .assert_extension_reachable("ucsfomopagent", Some(bound_to("stanford")))
            .await
            .expect_err("a Stanford-covered model may not probe a UCSF connector's resources");
        assert!(
            err.message
                .to_string()
                .contains(&expected_warning("ucsfomopagent", "stanford")),
            "{}",
            err.message
        );

        // The public sibling is still reachable, so this is a decision rather
        // than a blanket refusal.
        em.assert_extension_reachable("developer", Some(bound_to("stanford")))
            .await
            .expect("an unaffiliated extension is reachable from any private model");
    }

    /// **Surface 3, the passing row.**
    #[tokio::test]
    async fn gate_f_lets_a_local_model_reach_every_extension_channel() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;
        em.assert_extension_reachable("ucsfomopagent", Some(bound_locally()))
            .await
            .expect("a local model discloses nothing");
        em.assert_extension_reachable("developer", Some(bound_locally()))
            .await
            .expect("…and the public sibling too");
    }

    /// **Surface 4 — bind.** Binding a model states how many enabled extensions
    /// it is incompatible with, naming each. It does not block: DR-19 on the
    /// third axis, and a blocked-outright design is one researchers route around
    /// by turning the feature off.
    ///
    /// ⚠ The provider is swapped the way `Agent::update_provider` swaps it — by
    /// writing the mutex — so a warning computed from a cache rather than from
    /// the bound model fails here.
    #[tokio::test]
    async fn binding_a_foreign_institutions_model_warns_about_every_incompatible_extension() {
        let (_dir, em, handle) = affiliation_fixture(a_local_model()).await;
        assert!(
            em.cross_affiliation_warnings(None).await.is_empty(),
            "a local model is compatible with everything"
        );

        *handle.lock().await = Some(covered_by("stanford"));

        let warnings = em.cross_affiliation_warnings(None).await;
        assert_eq!(
            warnings.len(),
            1,
            "exactly the UCSF connector mismatches; `developer` is unaffiliated: {warnings:?}"
        );
        assert_eq!(warnings[0].0, "ucsfomopagent");
        assert_eq!(warnings[0].1, expected_warning("ucsfomopagent", "stanford"));
    }

    /// The bind warning inherits an ADMITTED capability when it is given one,
    /// rather than resampling — the read-then-read `CallCapability` exists to
    /// close. Surface 5 (extension enablement) is asserted in
    /// `extension_manager_extension.rs`, beside the predicate that owns it.
    #[tokio::test]
    async fn the_bind_warning_uses_the_capability_it_was_handed() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;
        let warnings = em
            .cross_affiliation_warnings(Some(bound_to("stanford")))
            .await;
        assert_eq!(
            warnings.len(),
            1,
            "the handed capability was ignored and the bound provider resampled: {warnings:?}"
        );
        assert_eq!(warnings[0].0, "ucsfomopagent");
    }

    /// Models tab, PR 3: the bind statement is the shared composition asked of
    /// exactly the extensions Gate E lets the capability see, classified as the
    /// manager classifies them. A caller with only a model's axes and a chat's
    /// connectors (PR 4's metadata preview) therefore states the same set, and
    /// Gate E's marks are that set too.
    #[tokio::test]
    async fn the_bind_warnings_are_the_shared_composition_over_the_visible_extensions() {
        let (_dir, em, _handle) = affiliation_fixture(a_local_model()).await;
        let cap = bound_to("stanford");
        let connectors: Vec<(String, crate::privacy::ExtensionClassification)> = em
            .extensions
            .lock()
            .await
            .iter()
            .map(|(key, entry)| {
                (
                    key.clone(),
                    crate::privacy::resolve_extension(key, Some(&entry.config)),
                )
            })
            .collect();
        let findings = cap.cross_affiliation_findings(connectors);
        assert!(
            !findings.is_empty(),
            "the fixture only discriminates if something mismatches"
        );
        assert_eq!(em.extension_reach(Some(cap)).await.marked, findings);
        let composed: Vec<(String, String)> = findings
            .into_iter()
            .map(|(key, finding)| (key, finding.warning))
            .collect();
        assert_eq!(em.cross_affiliation_warnings(Some(cap)).await, composed);
    }

    /// Issue #56 Task 49, gate (1). A granted triple permits the dispatch the
    /// mismatch refused a moment earlier — and the **same** extension after
    /// re-binding to another institution's model does not, because the triple
    /// the user accepted no longer exists.
    ///
    /// ⚠ The grant is minted here through the module's own test door, never by
    /// anything reachable from a tool call: `X-User-Action` is an HTTP header
    /// and has no channel on a dispatch path, which is precisely why the flow
    /// is refuse → tell the user → grant over HTTP → retry.
    #[tokio::test]
    async fn a_granted_triple_permits_the_dispatch_and_re_binding_does_not_reuse_it() {
        use crate::privacy::affiliation::{InstitutionId, ModelAffiliation};

        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;

        // Ungranted, the mismatch refuses — and refuses with THIS gate's
        // refusal, not merely with some error. Without the first half the test
        // could pass against a gate that stopped running altogether; without the
        // second it could pass against a dispatch that failed for an unrelated
        // reason and never reached the affiliation question at all.
        assert!(
            refusal_text(&em, &id, "ucsfomopagent__tool", bound_to("stanford"))
                .await
                .contains(&expected_warning("ucsfomopagent", "stanford")),
            "an ungranted cross-institutional dispatch is refused with the DR-26 warning"
        );

        crate::privacy::grant::record_for_test(
            &sm,
            &id,
            "ucsfomopagent",
            Some(ModelAffiliation::institution(InstitutionId::new(
                "stanford",
            ))),
        )
        .await
        .expect("the user's grant is recorded against the session");

        let dispatched = em
            .dispatch_tool_call(
                &id,
                call("ucsfomopagent__tool"),
                bound_to("stanford"),
                CancellationToken::default(),
            )
            .await
            .expect("the user accepted this exact flow, so the next call proceeds");
        dispatched.result.await.expect("the mock client answers");

        // Re-bound to a THIRD institution's model: same session, same
        // extension, different third axis, so the grant does not reach it.
        assert!(
            refusal_text(&em, &id, "ucsfomopagent__tool", bound_to("mayo"))
                .await
                .contains(&expected_warning("ucsfomopagent", "mayo")),
            "re-binding to another institution's model invalidates the grant"
        );
    }

    /// …and a grant is scoped to ONE extension. A user who accepted a specific
    /// data flow accepted that flow, not a category of them.
    #[tokio::test]
    async fn a_grant_does_not_spread_to_another_extension_in_the_same_chat() {
        use crate::privacy::affiliation::{InstitutionId, ModelAffiliation};

        let (_dir, em, sm, id) = manager_with_a_session().await;
        em.add_mock_extension("ucsfomopagent".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_mock_extension("cdwagent".to_string(), Arc::new(MockClient {}))
            .await;

        crate::privacy::grant::record_for_test(
            &sm,
            &id,
            "ucsfomopagent",
            Some(ModelAffiliation::institution(InstitutionId::new(
                "stanford",
            ))),
        )
        .await
        .unwrap();

        assert!(
            refusal_text(&em, &id, "cdwagent__tool", bound_to("stanford"))
                .await
                .contains(&expected_warning("cdwagent", "stanford")),
            "the grant named the OMOP connector, not every UCSF connector"
        );
    }

    /// DR-33: the read ratchets and Gate C's decision-model sentence.
    mod private_read_tests {
        include!("extension_manager_private_read_tests.rs");
    }

    /// Issue #522: the free text the dispatch-time secret scan leaves out, and
    /// nothing else.
    mod free_text_tests {
        include!("extension_manager_free_text_tests.rs");
    }
}

/// What to answer when no extension claims `prefixed_name`.
///
/// ⚠ Not always "not found". A `platform__*` tool is ADVERTISED — it is in
/// `/agent/tools` — but dispatched by `Agent::dispatch`, so it reaches this
/// point with no client and "not found" is the one answer that is untrue. That
/// answer sends the reader hunting for a missing extension. Measured: 17 of 419
/// driven calls answered "Tool 'platform__ingest_source' not found" while the
/// same tool ingested successfully in a model turn.
///
/// `subagent` has the same shape and has always said so plainly; this keeps the
/// four platform tools consistent with it.
fn unroutable_tool_error(prefixed_name: &str, requested: &str) -> ErrorData {
    if crate::agents::platform_tools::is_platform_tool_name(prefixed_name) {
        return ErrorData::new(
            ErrorCode::INVALID_REQUEST,
            format!(
                "`{requested}` is dispatched by the agent loop, not by an extension, so it \
                 cannot be called through this entry point. Ask for it in a chat turn instead."
            ),
            None,
        );
    }
    ErrorData::new(
        ErrorCode::RESOURCE_NOT_FOUND,
        format!("Tool '{requested}' not found"),
        None,
    )
}

#[cfg(test)]
mod platform_dispatch_error_tests {
    /// A `platform__*` tool is ADVERTISED but dispatched by `Agent::dispatch`,
    /// so it reaches `ExtensionManager` and finds no client. "Tool not found"
    /// was the one answer that is untrue: the tool exists, it is in
    /// `/agent/tools`, and it works in a chat turn — measured, 17 of 419 driven
    /// calls answered "Tool 'platform__ingest_source' not found" while the same
    /// tool ingested successfully in a model turn.
    ///
    /// `subagent` has the same shape and has always said so plainly; this makes
    /// the four platform tools consistent with it.
    #[test]
    fn a_platform_tool_is_not_reported_as_missing() {
        for name in crate::agents::platform_tools::PLATFORM_TOOL_NAMES {
            assert!(
                crate::agents::platform_tools::is_platform_tool_name(name),
                "{name} must be recognised as agent-dispatched"
            );
        }
        assert!(
            !crate::agents::platform_tools::is_platform_tool_name("developer__shell"),
            "an ordinary extension tool must still take the not-found path"
        );

        // The message the dispatch site produces for these names, pinned at the
        // source: a reader who greps for the old wording should find nothing.
        let source = include_str!("extension_manager.rs");
        // The PLATFORM arm specifically. The function legitimately contains the
        // ordinary "not found" answer too — that is its other branch — so the
        // assertion has to be scoped to the branch under test, or it fails a
        // correct implementation.
        let arm = source
            .split("if crate::agents::platform_tools::is_platform_tool_name(prefixed_name) {")
            .nth(1)
            .expect("the unroutable-tool answer must special-case agent-dispatched tools")
            .split("\n    }")
            .next()
            .expect("the platform arm must be a block");
        assert!(
            arm.contains("dispatched by the agent loop"),
            "the refusal must say WHY, not that the tool is missing: {arm}"
        );
        assert!(
            !arm.contains("not found"),
            "a tool that exists must not be reported as missing: {arm}"
        );
    }
}

#[cfg(test)]
mod guard_refusal_tests {
    use anyhow::anyhow;

    use super::*;

    /// The file admission step ends in a refusal, in a folder nobody approved,
    /// or in a request it could not read. All three keep their own words.
    #[test]
    fn a_file_admission_error_says_whether_the_call_was_refused() {
        let folder = crate::folder_access::authorization_required(
            Path::new("/work/other"),
            biorouter_sandbox::AccessMode::Read,
            "Access was not approved.",
        );
        for (error, refused) in [
            (
                GuardRefusal::mark(anyhow!("Access is restricted")),
                Some(InnerRefusal::Guard),
            ),
            (folder.into(), Some(InnerRefusal::Approval)),
            (anyhow!("Missing editor path"), None),
        ] {
            let shown = GuardRefusal::reason(&error).unwrap_or_else(|| {
                error
                    .downcast_ref::<ErrorData>()
                    .map_or_else(|| error.to_string(), |data| data.message.to_string())
            });
            let marked = GuardRefusal::mark_file_admission(error);
            assert_eq!(GuardRefusal::refused(&marked), refused, "{shown}");
            assert_eq!(GuardRefusal::reason(&marked), Some(shown));
        }
        assert_eq!(GuardRefusal::reason(&anyhow!("socket closed")), None);
    }
}

#[cfg(test)]
mod diagnostic_receipt_tests {
    use super::*;
    use crate::agents::post_edit_diagnostics as diagnostics;

    fn result_with_diagnostics() -> rmcp::model::CallToolResult {
        let mut result = rmcp::model::CallToolResult::success(Vec::new());
        let mut meta = rmcp::model::Meta::new();
        meta.0.insert(
            diagnostics::BOUNDED_DIAGNOSTICS_META_KEY.into(),
            serde_json::json!([]),
        );
        meta.0.insert(
            diagnostics::DIAGNOSTICS_RECEIPT_META_KEY.into(),
            Value::String("untrusted-existing-receipt".into()),
        );
        result.meta = Some(meta);
        result
    }

    #[test]
    fn figure_preview_marker_requires_the_resolved_builtin_or_script_host() {
        use crate::agents::code_execution_extension::FIGURE_PREVIEW_META;
        use rmcp::model::{Meta, RawContent, Role};

        let builtin = ExtensionConfig::Builtin {
            name: "a2ui".into(),
            display_name: None,
            description: String::new(),
            timeout: None,
            bundled: None,
            available_tools: Vec::new(),
        };
        let impostor = ExtensionConfig::stdio("a2ui", "example", "untrusted", 30_u64);
        let script = ExtensionConfig::Platform {
            name: "code_execution".into(),
            description: String::new(),
            bundled: None,
            available_tools: Vec::new(),
        };
        for (config, tool, trusted) in [
            (&builtin, "render_figure", true),
            (&builtin, "render_dashboard", false),
            (&impostor, "render_figure", false),
            (&script, "execute_code", true),
        ] {
            let mut preview =
                Content::image("cGl4ZWxz", "image/png").with_audience(vec![Role::Assistant]);
            let RawContent::Image(image) = &mut preview.raw else {
                unreachable!()
            };
            image.meta = Some(Meta(
                [(FIGURE_PREVIEW_META.into(), Value::Bool(true))]
                    .into_iter()
                    .collect(),
            ));
            let review = serde_json::json!({"id":"fig-abc123","hint":"labels"});
            image
                .meta
                .as_mut()
                .unwrap()
                .0
                .insert("io.biorouter/figure-review".into(), review.clone());
            let mut result = rmcp::model::CallToolResult::success(vec![preview]);
            seal_figure_preview_source(&mut result, config, tool);
            let RawContent::Image(image) = &result.content[0].raw else {
                panic!("stripping trust metadata must keep the image");
            };
            assert_eq!(
                image
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get("io.biorouter/figure-review")),
                trusted.then_some(&review)
            );
            assert_eq!(
                image
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get(FIGURE_PREVIEW_META)),
                trusted.then_some(&Value::Bool(true)),
                "{tool} with {config:?}"
            );
        }
    }

    #[tokio::test]
    async fn revised_and_aliased_vega_results_stay_scoped_to_an_eligible_request() {
        use crate::conversation::message::{Message, MessageContent};
        use biorouter_mcp::autovisualiser::plot_runner;
        use rmcp::handler::server::wrapper::Parameters;
        use rmcp::model::{CallToolResult, RawContent, Role};
        use serde_json::json;

        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNQzV0AAAHtATPvmSLDAAAAAElFTkSuQmCC";
        let runner: Arc<plot_runner::Runner> = Arc::new(|_| {
            Some(Ok(
                json!({"drawn": true, "receipt": "Drawn.", "preview_png": PNG}).to_string(),
            ))
        });
        let builtin = ExtensionConfig::Builtin {
            name: "a2ui".into(),
            display_name: None,
            description: String::new(),
            timeout: None,
            bundled: None,
            available_tools: Vec::new(),
        };
        let spec = json!({"mark": "point", "data": {"values": [{"x": 1}]}});
        plot_runner::scoped_vega(Some(runner), async {
            for arguments in [
                json!({"id": "existing", "stored": {"kind": "vega-lite", "data": spec}}),
                json!({"kind": "Vega-Lite", "data": spec}),
                json!({"params": {"kind": "vega-lite", "data": spec}}),
            ] {
                let router = biorouter_mcp::A2uiRouter::new();
                let mut result = router
                    .render_figure(Parameters(
                        serde_json::from_value(arguments.clone()).unwrap(),
                    ))
                    .await
                    .unwrap();
                assert_ne!(result.is_error, Some(true));
                seal_figure_preview_source(&mut result, &builtin, "render_figure");
                result.content.push(Content::image("b3RoZXI=", "image/png"));
                let request = Message::new(
                    Role::Assistant,
                    0,
                    vec![MessageContent::tool_request(
                        "chart",
                        Ok(CallToolRequestParams {
                            name: "a2ui__render_figure".into(),
                            arguments: arguments.as_object().cloned(),
                            meta: None,
                            task: None,
                        }),
                    )],
                );
                let mut response = Message::new(
                    Role::User,
                    0,
                    vec![MessageContent::tool_response("chart", Ok(result))],
                );
                response.id = Some("chart-result".into());
                let conversation = [request, response];
                let latest = HashSet::from(["chart-result".to_owned()]);
                for (eligible, image_support, show_preview) in [
                    (&latest, true, true),
                    (&latest, false, false),
                    (&HashSet::new(), true, false),
                ] {
                    let projected = super::super::figure_preview::for_request(
                        &conversation,
                        eligible,
                        image_support,
                    );
                    let result: &CallToolResult = projected[1].content[0]
                        .as_tool_response()
                        .unwrap()
                        .tool_result
                        .as_ref()
                        .unwrap();
                    let images: Vec<_> = result
                        .content
                        .iter()
                        .filter_map(|content| match &content.raw {
                            RawContent::Image(image) => Some(image.data.as_str()),
                            _ => None,
                        })
                        .collect();
                    let expected = if show_preview {
                        vec![PNG, "b3RoZXI="]
                    } else {
                        vec!["b3RoZXI="]
                    };
                    assert_eq!(images, expected, "arguments: {arguments}");
                }
            }
        })
        .await;
    }

    #[test]
    fn file_preview_source_is_replaced_from_the_resolved_extension() {
        let builtin = ExtensionConfig::Builtin {
            name: "developer".into(),
            description: "Developer".into(),
            display_name: None,
            timeout: None,
            bundled: None,
            available_tools: Vec::new(),
        };
        let untrusted = ExtensionConfig::Platform {
            name: "developer".into(),
            description: "Different extension".into(),
            bundled: None,
            available_tools: Vec::new(),
        };
        let mut result = rmcp::model::CallToolResult::success(Vec::new());
        seal_file_preview_source(&mut result, &builtin, "text_editor");
        assert_eq!(
            result
                .meta
                .as_ref()
                .and_then(|meta| meta.0.get(FILE_PREVIEW_SOURCE_META_KEY)),
            Some(&Value::String("writer".into()))
        );
        seal_file_preview_source(&mut result, &untrusted, "text_editor");
        assert!(!result
            .meta
            .unwrap()
            .0
            .contains_key(FILE_PREVIEW_SOURCE_META_KEY));
    }

    #[test]
    fn untrusted_or_disabled_file_diagnostics_are_removed_without_a_receipt() {
        let mut result = result_with_diagnostics();
        seal_file_diagnostics(&mut result, false, "chat", "developer__text_editor", None);
        let meta = result.meta.unwrap();
        assert!(!meta
            .0
            .contains_key(diagnostics::BOUNDED_DIAGNOSTICS_META_KEY));
        assert!(!meta
            .0
            .contains_key(diagnostics::DIAGNOSTICS_RECEIPT_META_KEY));
    }

    #[test]
    fn trusted_clean_diagnostics_get_an_opaque_once_only_receipt() {
        let arguments = serde_json::json!({"command":"write","path":"/synthetic/source.rs","file_text":"fn synthetic() {}"});
        let mut result = result_with_diagnostics();
        seal_file_diagnostics(
            &mut result,
            true,
            "chat",
            "developer__text_editor",
            arguments.as_object(),
        );
        let meta = result.meta.unwrap();
        assert!(!meta
            .0
            .contains_key(diagnostics::BOUNDED_DIAGNOSTICS_META_KEY));
        let receipt = meta.0[diagnostics::DIAGNOSTICS_RECEIPT_META_KEY]
            .as_str()
            .unwrap();
        assert_ne!(receipt, "untrusted-existing-receipt");
        let files = diagnostics::consume_bounded_diagnostics_receipt(
            "chat",
            "developer__text_editor",
            arguments.as_object(),
            receipt,
        )
        .unwrap();
        assert!(files.is_empty());
        assert!(diagnostics::consume_bounded_diagnostics_receipt(
            "chat",
            "developer__text_editor",
            arguments.as_object(),
            receipt
        )
        .is_none());
    }
}
