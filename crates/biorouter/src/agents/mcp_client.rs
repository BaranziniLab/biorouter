use crate::action_required_manager::{
    ActionRequiredManager, ElicitationOutcome, ElicitationQuestion, NoAnswerInTime,
    OrdinaryElicitationCancellation,
};
use crate::agents::extension::ExtensionConfig;
use crate::agents::types::SharedProvider;
use crate::privacy::CallCapability;
use crate::session_context::SESSION_ID_HEADER;
use biorouter_mcp::a2ui;
use rmcp::model::{
    Content, CreateElicitationRequestParams, CreateElicitationResult, ElicitationAction, ErrorCode,
    Extensions, JsonObject, Meta, NumberOrString, ProgressToken,
};
/// MCP client implementation for Biorouter
use rmcp::{
    model::{
        CallToolRequest, CallToolRequestParams, CallToolResult, CancelledNotification,
        CancelledNotificationMethod, CancelledNotificationParam, ClientCapabilities, ClientInfo,
        ClientRequest, CreateMessageRequestParams, CreateMessageResult, GetPromptRequest,
        GetPromptRequestParams, GetPromptResult, Implementation, InitializeResult,
        ListPromptsRequest, ListPromptsResult, ListResourcesRequest, ListResourcesResult,
        ListToolsRequest, ListToolsResult, LoggingMessageNotification,
        LoggingMessageNotificationMethod, PaginatedRequestParams, ProgressNotification,
        ProgressNotificationMethod, ProtocolVersion, ReadResourceRequest,
        ReadResourceRequestParams, ReadResourceResult, RequestId, Role, SamplingMessage,
        ServerNotification, ServerResult,
    },
    service::{
        ClientInitializeError, PeerRequestOptions, RequestContext, RequestHandle, RunningService,
        ServiceRole,
    },
    transport::IntoTransport,
    ClientHandler, ErrorData, Peer, RoleClient, ServiceError, ServiceExt,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;
use tokio::sync::{
    mpsc::{self, error::TrySendError, Sender},
    Mutex,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

type SamplingBinding = (
    std::sync::Weak<Mutex<Option<Arc<dyn crate::providers::base::Provider>>>>,
    Vec<String>,
);
static SAMPLING_BINDINGS: std::sync::LazyLock<std::sync::Mutex<Vec<SamplingBinding>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

pub(crate) fn bind_sampling_session(
    provider: &SharedProvider,
    session_id: &str,
) -> anyhow::Result<()> {
    let mut bindings = SAMPLING_BINDINGS
        .lock()
        .map_err(|_| anyhow::anyhow!("MCP sampling attribution is unavailable"))?;
    bindings.retain(|(provider, _)| provider.strong_count() > 0);
    if let Some((_, sessions)) = bindings.iter_mut().find(|(entry, _)| {
        entry
            .upgrade()
            .is_some_and(|bound| Arc::ptr_eq(&bound, provider))
    }) {
        if !sessions.iter().any(|id| id == session_id) {
            sessions.push(session_id.to_string());
        }
    } else {
        bindings.push((Arc::downgrade(provider), vec![session_id.to_string()]));
    }
    Ok(())
}

pub(crate) async fn crew_sampling_allowed(provider: &SharedProvider) -> anyhow::Result<()> {
    let sessions = {
        let mut bindings = SAMPLING_BINDINGS
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP sampling attribution is unavailable"))?;
        bindings.retain(|(provider, _)| provider.strong_count() > 0);
        bindings
            .iter()
            .find(|(entry, _)| {
                entry
                    .upgrade()
                    .is_some_and(|bound| Arc::ptr_eq(&bound, provider))
            })
            .map(|(_, sessions)| sessions.clone())
            .unwrap_or_default()
    };
    let crew = crate::crew::manager()?;
    for session in sessions {
        anyhow::ensure!(
            !crew.is_scoped_session(&session).await,
            "Unattributed auxiliary sampling is unavailable for Crew-scoped sessions"
        );
    }
    Ok(())
}

pub type BoxError = Box<dyn std::error::Error + Sync + Send>;

pub type Error = rmcp::ServiceError;

/// The shared handle type for an MCP client. A `SharedMcpPool` hands out clones
/// of one of these so N agents address one process (BR-54); the unpooled path
/// still owns a unique one per extension.
///
/// H6: this is deliberately NOT wrapped in a `Mutex`. `McpClientTrait::call_tool`
/// takes `&self` and every implementation is internally synchronized (the rmcp
/// transport guards its own framing; in-process servers guard their own state),
/// so an outer mutex bought nothing and cost everything: it was held across the
/// entire `call_tool` await, converting `max(tool durations)` into
/// `sum(tool durations)` for concurrent calls on one extension.
/// See `h6_parallel_same_extension` in `extension_manager.rs`.
pub type McpClientBox = Arc<dyn McpClientTrait>;

/// How many notifications one dispatch's channel holds before a new one is
/// dropped (D14).
///
/// Delivery is `try_send`, never a blocking send, and that stays: rmcp hands
/// every notification to a task of its own, so a blocking send would park one
/// task per line behind a consumer that has stopped reading (the tool stream
/// stops polling the moment the call answers) and hold the route map while it
/// waited. The bound is what a burst has to fit in. It was 16, and a shell
/// command printing a screenful at once lost most of it from the live view.
const DISPATCH_CHANNEL_CAPACITY: usize = 256;

/// One dispatch's notification route: the sending half of its channel, and how
/// many notifications it lost to a full channel. The count is reported once,
/// when the route goes away, so a lossy burst is visible in the log without a
/// line per dropped notification.
struct DispatchRoute {
    sender: Sender<ServerNotification>,
    dropped: u64,
}

impl DispatchRoute {
    fn new(sender: Sender<ServerNotification>) -> Self {
        Self { sender, dropped: 0 }
    }

    /// Offer one notification without waiting. A full channel counts a drop;
    /// a closed one (the consumer is gone) is not a loss anybody will miss.
    fn offer(&mut self, notification: ServerNotification) {
        if let Err(TrySendError::Full(_)) = self.sender.try_send(notification) {
            self.dropped += 1;
        }
    }

    fn report_drops(&self, token: &str) {
        if self.dropped > 0 {
            tracing::warn!(
                progress_token = token,
                dropped = self.dropped,
                capacity = DISPATCH_CHANNEL_CAPACITY,
                "a tool call's live notifications overflowed its channel; the dropped ones \
                 are missing from the live view only, never from the tool result"
            );
        }
    }
}

/// Per-dispatch notification routes, keyed by the MCP progress token assigned to
/// a single tool call. Shared between the [`McpClient`] and its [`BioRouterClient`]
/// handler so server notifications can be routed back to exactly the call that
/// asked for them, instead of broadcast to every call on the connection — which
/// on a pooled client means every session sharing the process (the isolation
/// core of the SharedMcpPool), and on an unpooled one every call in a parallel
/// batch (D14).
///
/// A `std::sync::Mutex`: it is never held across an `.await`, and that is what
/// lets [`DispatchRouteGuard`] remove a route in `Drop` when a cancellation
/// drops the `call_tool` future mid-await.
type ProgressRoutes = Arc<std::sync::Mutex<HashMap<String, DispatchRoute>>>;

fn lock_routes(
    routes: &ProgressRoutes,
) -> std::sync::MutexGuard<'_, HashMap<String, DispatchRoute>> {
    routes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Install a route under `token` and return the receiver that gets ONLY what
/// is routed to it. Routes whose receiver is gone (a dispatch dropped before
/// its call ran) are pruned on the way, so the map cannot grow without bound.
fn register_route(routes: &ProgressRoutes, token: &str) -> mpsc::Receiver<ServerNotification> {
    let (tx, rx) = mpsc::channel(DISPATCH_CHANNEL_CAPACITY);
    let mut routes = lock_routes(routes);
    routes.retain(|token, route| {
        let open = !route.sender.is_closed();
        if !open {
            route.report_drops(token);
        }
        open
    });
    routes.insert(token.to_string(), DispatchRoute::new(tx));
    rx
}

/// Remove `token`'s route, reporting any drops it counted. Removing the route
/// drops its sender, so the dispatch's receiver ends once drained.
fn deregister_route(routes: &ProgressRoutes, token: &str) {
    if let Some(route) = lock_routes(routes).remove(token) {
        route.report_drops(token);
    }
}

/// RAII deregistration of one call's route: removes it when `call_tool`
/// returns AND when a cancellation drops the `call_tool` future mid-await.
struct DispatchRouteGuard {
    routes: ProgressRoutes,
    token: Option<String>,
}

impl Drop for DispatchRouteGuard {
    fn drop(&mut self) {
        if let Some(token) = &self.token {
            deregister_route(&self.routes, token);
        }
    }
}

/// The wire form of a progress token Biorouter minted or was handed.
///
/// [`McpClient`] mints decimal numbers, so they go out as JSON numbers — the
/// form rmcp's own provider uses and the recorded MCP cassettes hold — and
/// anything else goes out as the string it is. Only a canonical decimal is
/// read as a number, so the route key ([`progress_token_key`] of the echo)
/// always equals the string the route was registered under.
fn wire_progress_token(token: &str) -> ProgressToken {
    match token.parse::<i64>() {
        Ok(number) if number.to_string() == token => ProgressToken(NumberOrString::Number(number)),
        _ => ProgressToken(NumberOrString::String(token.to_string().into())),
    }
}

/// The session ids with an in-flight `call_tool` on this client connection —
/// a multiset, one entry per in-flight call. Shared between the [`McpClient`]
/// (whose `call_tool` records each dispatch for its duration) and its
/// [`BioRouterClient`] handler, so a server-initiated elicitation raised
/// mid-call can be attributed to the session actually running a tool on this
/// connection (#40): the `ActionRequiredManager` then delivers the request
/// ONLY to that session's agent loop, instead of letting whichever concurrent
/// session wins the wake-up race persist the prompt under its own session id.
/// A `std::sync::Mutex` so the RAII guard can clean up in `Drop` (a cancelled
/// dispatch drops the `call_tool` future without reaching any `.await`).
struct ActiveCall {
    confidential_transfer: bool,
    /// [`McpMeta::can_ask`] of this call. rmcp answers a server's request in a task of its own,
    /// where nothing the caller marked itself with can be read, so the fact is kept here.
    can_ask: bool,
    session_id: String,
    /// The progress token this call went out with, by which a server may name it on a question.
    token: Option<String>,
    lifetime: CancellationToken,
    asking: std::sync::Mutex<Asking>,
}

/// How long the questions of one call have been with a person.
#[derive(Default)]
struct Asking {
    open: usize,
    since: Option<Instant>,
    spent: Duration,
}

impl ActiveCall {
    /// The time that was the person's and not the extension's, and whether they have a question now.
    fn with_a_person(&self) -> (Duration, bool) {
        let asking = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        let now = asking.since.map_or(Duration::ZERO, |since| since.elapsed());
        (asking.spent + now, asking.open > 0)
    }
}

/// A question is with a person. Its calls stop counting time until this drops.
struct AskingGuard(Vec<Arc<ActiveCall>>);

impl AskingGuard {
    fn begin(calls: Vec<Arc<ActiveCall>>) -> Self {
        for call in &calls {
            let mut asking = call.asking.lock().unwrap_or_else(PoisonError::into_inner);
            asking.open += 1;
            asking.since.get_or_insert_with(Instant::now);
        }
        Self(calls)
    }
}

impl Drop for AskingGuard {
    fn drop(&mut self) {
        for call in &self.0 {
            let mut asking = call.asking.lock().unwrap_or_else(PoisonError::into_inner);
            asking.open = asking.open.saturating_sub(1);
            if asking.open == 0 {
                let now = asking.since.take();
                asking.spent += now.map_or(Duration::ZERO, |since| since.elapsed());
            }
        }
    }
}

type ActiveCallSessions = Arc<std::sync::Mutex<Vec<Arc<ActiveCall>>>>;

/// RAII entry in [`ActiveCallSessions`]: registers the dispatching session on
/// creation, removes ONE occurrence on drop — including when the `call_tool`
/// future is dropped mid-await by a cancellation.
struct ActiveCallGuard {
    sessions: ActiveCallSessions,
    call: Arc<ActiveCall>,
}

impl ActiveCallGuard {
    /// A call no question can name, as the tests make one.
    #[cfg(test)]
    fn register(
        sessions: &ActiveCallSessions,
        session_id: &str,
        cancel_token: &CancellationToken,
        can_ask: bool,
    ) -> Self {
        Self::register_named(sessions, session_id, cancel_token, can_ask, None)
    }

    /// A call that went out with this progress token, by which its server may name it.
    fn register_named(
        sessions: &ActiveCallSessions,
        session_id: &str,
        cancel_token: &CancellationToken,
        can_ask: bool,
        token: Option<String>,
    ) -> Self {
        let call = Arc::new(ActiveCall {
            confidential_transfer: super::code_execution_extension::transfer_dispatch_active(),
            can_ask,
            session_id: session_id.to_string(),
            token,
            lifetime: cancel_token.child_token(),
            asking: Default::default(),
        });
        sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call.clone());
        Self {
            sessions: sessions.clone(),
            call,
        }
    }
}

impl Drop for ActiveCallGuard {
    fn drop(&mut self) {
        self.call.lifetime.cancel();
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pos) = sessions
            .iter()
            .position(|call| Arc::ptr_eq(call, &self.call))
        {
            sessions.swap_remove(pos);
        }
    }
}

/// The session an incoming elicitation request belongs to (#40).
///
/// MCP gives an elicitation no linkage to the tool call that raised it, so
/// attribution is inferred:
/// 1. a server that echoes the `biorouter-session-id` meta we attach to every
///    call is believed exactly;
/// 2. otherwise, if every in-flight tool call on this connection belongs to
///    ONE session, it must be that session's;
/// 3. otherwise (`None`) — no in-flight call, or a shared pooled client
///    running calls for several sessions at once — the request goes out
///    unscoped, deliverable by any session's loop (the pre-scoping behavior,
///    kept so it still surfaces instead of timing out silently).
fn elicitation_call_scope(
    meta: &Meta,
    active: &ActiveCallSessions,
) -> (Option<String>, Vec<CancellationToken>) {
    let sessions = active
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let session_scope = meta
        .0
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(SESSION_ID_HEADER).then_some(value))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            let first = sessions.first()?;
            sessions
                .iter()
                .all(|call| call.session_id == first.session_id)
                .then(|| first.session_id.clone())
        });
    let lifetimes = sessions
        .iter()
        .filter(|call| {
            session_scope
                .as_ref()
                .is_none_or(|session| &call.session_id == session)
        })
        .map(|call| call.lifetime.clone())
        .collect();
    (session_scope, lifetimes)
}

/// The calls a question may have come from. MCP does not say which of them it was.
fn calls_behind(active: &ActiveCallSessions, session_scope: Option<&str>) -> Vec<Arc<ActiveCall>> {
    let calls = active.lock().unwrap_or_else(PoisonError::into_inner);
    let behind = calls
        .iter()
        .filter(|call| session_scope.is_none_or(|session| call.session_id == session));
    behind.cloned().collect()
}

/// The call a question comes from, when the server names it ([`a2ui::tools::CALL_META`], by the
/// progress token the call went out with). The built-in A2UI extension does. A name that matches no
/// call of these says nothing, and the question is judged by all of them as before.
fn the_call_that_asked<'a>(
    calls: &'a [Arc<ActiveCall>],
    meta: &Meta,
) -> Option<&'a Arc<ActiveCall>> {
    let named = match meta.0.get(a2ui::tools::CALL_META)? {
        Value::String(token) => token.clone(),
        Value::Number(token) => token.to_string(),
        _ => return None,
    };
    calls
        .iter()
        .find(|call| call.token.as_deref() == Some(named.as_str()))
}

/// Whether a person can answer a question one of these calls raised. One call that can ask is
/// enough. With no call in flight there is only the process to go by.
fn someone_can_answer(calls: &[Arc<ActiveCall>]) -> bool {
    if calls.is_empty() {
        return crate::pending_user_action::user_proof_available()
            || crate::user_surface::host_ends_questions();
    }
    calls.iter().any(|call| call.can_ask)
}

/// Which extension a connection belongs to, by the name Biorouter has it configured under. What a
/// server says about itself is never read: the name goes on the question a person sees.
#[derive(Clone, Debug, Default)]
pub struct AskingServer {
    name: Option<String>,
    /// The built-in A2UI extension is the one server whose question may bring a view to draw.
    draws: bool,
}

impl AskingServer {
    pub fn named(name: &str) -> Self {
        Self {
            name: Some(name.to_owned()),
            draws: false,
        }
    }

    pub fn of(config: &ExtensionConfig) -> Self {
        Self {
            name: Some(config.name()),
            draws: matches!(config, ExtensionConfig::Builtin { name, .. } if name == "a2ui"),
        }
    }

    /// How long a question of this extension waits for the person.
    fn waits(&self) -> Duration {
        if self.draws {
            a2ui::tools::ANSWER_WITHIN
        } else {
            Duration::from_secs(300)
        }
    }

    /// The view a question is drawn from. Checked again here, because a stored message draws
    /// itself in every later view of the chat.
    fn surface(&self, meta: &Meta) -> Option<Value> {
        let surface = meta
            .0
            .get(a2ui::tools::SURFACE_META)
            .filter(|_| self.draws)?;
        let messages = a2ui::parse_messages(&surface.to_string()).ok()?;
        (!a2ui::answer::plain(&messages).is_empty()).then(|| Value::Array(messages))
    }
}

#[derive(Clone)]
pub struct McpMeta {
    pub session_id: String,
    /// Whether a question this call raises can reach a person and be answered inside it, or a host
    /// that ends it and says so.
    pub can_ask: bool,
    pub file_access_token: Option<String>,
    pub file_access_action: Option<String>,
    pub post_edit_diagnostics: bool,
    pub computer_use_generation: Option<String>,
    /// What the person allowed Biorouter Copilot for this call (`observe` or `act`, AD-10). The
    /// wrapper treats a missing value as look only.
    pub computer_use_grant: Option<String>,
    /// Per-dispatch MCP progress token. When set, it is sent as the call's
    /// `_meta.progressToken` so the server echoes it — on progress
    /// notifications, and in `data.progress_token` on the developer shell's
    /// live lines — letting the client route those notifications to exactly
    /// this dispatch (BR-54, D14). `McpClient::register_dispatch` mints one on
    /// every client, pooled or not; `None` only where a caller built the meta
    /// without a registered route.
    pub progress_token: Option<String>,
    /// Issue #56. The capability this call was ADMITTED on. Set from
    /// `dispatch_tool_call`'s parameter, never re-derived: an in-process
    /// extension that re-reads the provider mutex from inside the driven future
    /// reads it minutes later, past the dispatch semaphore.
    pub capability: CallCapability,
    /// Whether the model bound to this session is private (issue #56).
    ///
    /// `None` for every extension that is not a Biorouter built-in: the session
    /// id already goes to third-party MCP servers, and this deliberately does
    /// not follow that precedent — "this user is on an institutional model" is a
    /// fact about their configuration, not something a third-party server needs.
    /// A built-in receiving `None` reads it as PUBLIC, which is the safe
    /// direction for every gate that consumes it.
    ///
    /// Distinct from `capability` above, which never leaves the process: this is
    /// the ON-THE-WIRE disclosure, and it is opt-in per extension.
    pub capability_private: Option<bool>,
    /// Whose agreements cover the model bound to this session (issue #56, DR-26
    /// / Task 50 Step 0), already in the wire spelling
    /// [`biorouter_mcp::knowledge::affiliation::capability_meta_value`] produces.
    ///
    /// A **second** key beside [`Self::capability_private`] rather than a richer
    /// value on that one: widening the tier key's grammar would make
    /// `tier::caller_is_private` — which compares against the exact word
    /// `private` — read every new-grammar value as PUBLIC in any binary that has
    /// not been updated, and this tree ships a separately-installed PATH CLI
    /// that routinely lags the app. The whole argument is in that module's
    /// header.
    ///
    /// `None` on the same terms as `capability_private`: built-ins only, and a
    /// built-in that receives nothing reads
    /// [`CallerAffiliation::Unstated`](biorouter_mcp::knowledge::affiliation::CallerAffiliation::Unstated),
    /// which is the restrictive answer for every gate that consumes it.
    pub capability_affiliation: Option<String>,
    /// The caller received Workspace Control only as the derived delegation
    /// surface. Read/watch/close must then stay within its direct subagent
    /// children even when privacy tiers are disabled.
    pub workspace_child_scope_only: bool,
    /// BB-17: the Biorouter Browser grant this call was admitted under, set by
    /// `ExtensionManager::admit_browser` and by nothing else. `None` for every
    /// other extension, and for a browser call that was not admitted, which the
    /// browser therefore refuses.
    pub browser_permit: Option<crate::security::browser_use::BrowserPermit>,
    /// Lease URL admitted only for a foreground call to the built-in developer shell.
    pub tool_door: Option<String>,
    /// The caller is a Code Execution script, which works on a command's whole
    /// output rather than reading a preview of it. Set only for the built-in
    /// developer shell.
    pub full_output: bool,
}

/// A tool result with nothing in it, which MCP allows and `rmcp` does not read.
///
/// `rmcp` requires content or structured content, so `{"content": []}` arrives
/// as an answer of no known kind. The call was made and it finished; reporting a
/// transport failure instead told the model that it might not have run. `None`
/// for an answer of any other shape, which is still not a tool result.
fn empty_tool_result(answer: &Value) -> Option<CallToolResult> {
    let fields = answer.as_object()?;
    if fields
        .keys()
        .any(|key| !["content", "isError", "structuredContent", "_meta"].contains(&key.as_str()))
        || !fields.get("content")?.as_array()?.is_empty()
        || !fields.get("structuredContent").is_none_or(Value::is_null)
    {
        return None;
    }
    let failed = match fields.get("isError") {
        None | Some(Value::Null) => false,
        Some(value) => value.as_bool()?,
    };
    let meta = match fields.get("_meta") {
        None | Some(Value::Null) => None,
        Some(value) => Some(Meta(value.as_object()?.clone())),
    };
    let text = if failed {
        "The tool reported an error and gave no details."
    } else {
        "The tool ran and returned nothing."
    };
    Some(CallToolResult {
        content: vec![Content::text(text)],
        structured_content: None,
        is_error: Some(failed),
        meta,
    })
}

/// The `_meta` key every tools/call carries, naming the running Biorouter's version, so a server
/// can tell which host it serves. The value is [`host_version`], a plain version string.
pub const HOST_VERSION_META_KEY: &str = "biorouter-host-version";

/// The version Biorouter reports to an MCP server: as `clientInfo.version` in `initialize`, and
/// under [`HOST_VERSION_META_KEY`] in every tools/call's `_meta`. One function, so the two never
/// disagree. `BIOROUTER_MCP_CLIENT_VERSION` overrides it for the replay tests, which keeps a
/// recorded session independent of the version being built.
pub fn host_version() -> String {
    std::env::var("BIOROUTER_MCP_CLIENT_VERSION")
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned())
}

impl McpMeta {
    pub fn new(session_id: impl Into<String>, capability: CallCapability) -> Self {
        Self {
            session_id: session_id.into(),
            can_ask: crate::user_surface::elicitation_possible()
                || crate::user_surface::host_ends_questions(),
            file_access_token: None,
            file_access_action: None,
            post_edit_diagnostics: false,
            computer_use_generation: None,
            computer_use_grant: None,
            progress_token: None,
            capability,
            capability_private: None,
            capability_affiliation: None,
            workspace_child_scope_only: false,
            browser_permit: None,
            tool_door: None,
            full_output: false,
        }
    }

    /// Attach a progress token so this call's notifications can be routed back to
    /// this session on a shared client.
    pub fn with_progress_token(mut self, token: impl Into<String>) -> Self {
        self.progress_token = Some(token.into());
        self
    }

    /// Disclose the caller's capability tier to this call's server (issue #56).
    /// Built-ins only — see [`McpMeta::capability_private`].
    pub fn with_capability_private(mut self, private: bool) -> Self {
        self.capability_private = Some(private);
        self
    }

    pub fn with_workspace_child_scope_only(mut self, restricted: bool) -> Self {
        self.workspace_child_scope_only = restricted;
        self
    }

    /// Disclose the caller's **affiliation** to this call's server (issue #56,
    /// DR-26). Built-ins only — see [`McpMeta::capability_affiliation`].
    ///
    /// The wire spelling is composed by the reader's own crate
    /// ([`biorouter_mcp::knowledge::affiliation::capability_meta_value`]), not
    /// here: one spelling, one function, both sides. `None` — an unstated
    /// affiliation — leaves the key off entirely, which is exactly how an older
    /// daemon looks and is read the same restrictive way.
    pub fn with_capability_affiliation(mut self, affiliation: Option<String>) -> Self {
        self.capability_affiliation = affiliation;
        self
    }

    pub(crate) fn inject_into_extensions(&self, extensions: Extensions) -> Extensions {
        let mut extensions = inject_session_id_into_extensions(extensions, &self.session_id);
        // On every call, to every server, in the SAME `_meta` object the session id rides in.
        // Replace any host version already present so a stale one never reaches the server.
        let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
        meta.0.insert(
            HOST_VERSION_META_KEY.to_string(),
            serde_json::Value::String(host_version()),
        );
        let door_key = biorouter_mcp::developer::rmcp_developer::TOOL_DOOR_META_KEY;
        meta.0.remove(door_key);
        if let Some(url) = &self.tool_door {
            meta.0.insert(door_key.into(), Value::String(url.clone()));
        }
        let full_output_key = biorouter_mcp::developer::rmcp_developer::FULL_OUTPUT_META_KEY;
        meta.0.remove(full_output_key);
        if self.full_output {
            meta.0.insert(full_output_key.into(), Value::Bool(true));
        }
        extensions.insert(meta);
        if self.post_edit_diagnostics {
            let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
            meta.0.insert(
                "biorouter-post-edit-diagnostics".into(),
                serde_json::Value::Bool(true),
            );
            extensions.insert(meta);
        }
        if let (Some(token), Some(action)) = (&self.file_access_token, &self.file_access_action) {
            let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
            meta.0.insert(
                "biorouter-file-access-token".into(),
                serde_json::Value::String(token.clone()),
            );
            meta.0.insert(
                "biorouter-file-access-action".into(),
                serde_json::Value::String(action.clone()),
            );
            extensions.insert(meta);
        }
        if let Some(generation) = &self.computer_use_generation {
            let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
            meta.0.insert(
                "computer_use_generation".into(),
                serde_json::Value::String(generation.clone()),
            );
            if let Some(grant) = &self.computer_use_grant {
                meta.0.insert(
                    "computer_use_grant".into(),
                    serde_json::Value::String(grant.clone()),
                );
            }
            extensions.insert(meta);
        }
        if let Some(private) = self.capability_private {
            // Issue #56. The SAME `_meta` object the session id rides in, for
            // the same wire-collision reason the progress token below gives.
            // BOTH halves come from the shared module — the key from its const
            // and the value from `capability_meta_value` — because the reader
            // (`tier::caller_is_private`) compares against that module's own
            // spelling, and a hand-typed literal here would drift silently.
            let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
            meta.0.insert(
                biorouter_mcp::knowledge::tier::CAPABILITY_TIER_META_KEY.to_string(),
                serde_json::Value::String(
                    biorouter_mcp::knowledge::tier::capability_meta_value(private).to_string(),
                ),
            );
            extensions.insert(meta);
        }
        if let Some(affiliation) = &self.capability_affiliation {
            // Issue #56 DR-26 / Task 50 Step 0. The SAME `_meta` object again,
            // under its own key: `tier::caller_is_private` compares the tier
            // key's value against the exact word `private`, so a richer value
            // there would read PUBLIC on any binary that has not been updated.
            let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
            meta.0.insert(
                biorouter_mcp::knowledge::affiliation::CAPABILITY_AFFILIATION_META_KEY.to_string(),
                serde_json::Value::String(affiliation.clone()),
            );
            extensions.insert(meta);
        }
        if let Some(token) = &self.progress_token {
            // Add the progressToken to the SAME `_meta` object the session id
            // rides in (rmcp serializes `extensions.get::<Meta>()` as params._meta),
            // so we never set the params.meta field and can't collide on the wire.
            //
            // ⚠ This alone does NOT put the token on the wire: rmcp's
            // `send_request_with_option` overwrites `progressToken` in exactly
            // this object with a number of its own. `McpClient::send_request`
            // re-applies the token through `PeerRequestOptions::meta`, which
            // rmcp merges AFTER its own (D14). Kept here so the extensions a
            // caller inspects say the same thing the wire does.
            let mut meta = extensions.get::<Meta>().cloned().unwrap_or_default();
            meta.set_progress_token(wire_progress_token(token));
            extensions.insert(meta);
        }
        extensions
    }
}

#[async_trait::async_trait]
pub trait McpClientTrait: Send + Sync {
    fn supports_confidential_transfer(&self) -> bool {
        false
    }

    async fn list_tools(
        &self,
        next_cursor: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<ListToolsResult, Error>;

    async fn call_tool(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
        meta: McpMeta,
        cancel_token: CancellationToken,
    ) -> Result<CallToolResult, Error>;

    fn get_info(&self) -> Option<&InitializeResult>;

    async fn list_resources(
        &self,
        _next_cursor: Option<String>,
        _cancel_token: CancellationToken,
    ) -> Result<ListResourcesResult, Error> {
        Err(Error::TransportClosed)
    }

    async fn read_resource(
        &self,
        _uri: &str,
        _cancel_token: CancellationToken,
    ) -> Result<ReadResourceResult, Error> {
        Err(Error::TransportClosed)
    }

    async fn list_prompts(
        &self,
        _next_cursor: Option<String>,
        _cancel_token: CancellationToken,
    ) -> Result<ListPromptsResult, Error> {
        Err(Error::TransportClosed)
    }

    async fn get_prompt(
        &self,
        _name: &str,
        _arguments: Value,
        _cancel_token: CancellationToken,
    ) -> Result<GetPromptResult, Error> {
        Err(Error::TransportClosed)
    }

    async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
        mpsc::channel(1).1
    }

    /// Register a per-dispatch notification route and return the progress token to
    /// attach to the call plus the receiver that will get ONLY this dispatch's
    /// notifications. The default implementation returns no token and falls back
    /// to the broadcast [`subscribe`](Self::subscribe) — i.e. legacy behavior for
    /// clients that are not shared across sessions.
    async fn register_dispatch(&self) -> (Option<String>, mpsc::Receiver<ServerNotification>) {
        (None, self.subscribe().await)
    }

    /// Whether the client's transport is still believed to be alive. Used by the
    /// SharedMcpPool to evict and respawn a dead shared process instead of handing
    /// it to a new session. Default: assume alive.
    fn is_running(&self) -> bool {
        true
    }

    async fn get_moim(&self, _session_id: &str) -> Option<String> {
        None
    }

    /// [`get_moim`](Self::get_moim) for one chat's entry of this extension, the
    /// call `ExtensionManager::collect_moim` makes. `config` is the entry the
    /// chat holds, so a client whose per-turn context belongs to one of its
    /// tools leaves that part out where the entry does not grant the tool (an
    /// auto-injected entry carries only some of them). The default ignores the
    /// grant.
    async fn get_moim_for(
        &self,
        session_id: &str,
        config: &crate::agents::extension::ExtensionConfig,
    ) -> Option<String> {
        let _ = config;
        self.get_moim(session_id).await
    }

    /// The per-turn context as keyed parts, each resent on its own when it
    /// changes: what `ExtensionManager::collect_moim_sections_at` asks. `name`
    /// is the key the chat holds this extension under. `cap` is the turn's
    /// capability, sampled once by the agent loop: a client that shows
    /// something a public model may not see judges it on this value and never
    /// samples again. `cancel` is the turn's token.
    async fn get_moim_sections(
        &self,
        name: &str,
        session_id: &str,
        config: &crate::agents::extension::ExtensionConfig,
        cap: crate::privacy::CallCapability,
        cancel: Option<&CancellationToken>,
    ) -> Vec<crate::agents::moim::MoimSection> {
        let _ = (cap, cancel);
        self.get_moim_for(session_id, config)
            .await
            .map(|text| {
                crate::agents::moim::MoimSection::new(
                    crate::agents::moim::extension_key(name),
                    text,
                )
            })
            .into_iter()
            .collect()
    }
}

pub struct BioRouterClient {
    /// Direct broadcast subscribers ([`McpClientTrait::subscribe`]). Dispatches
    /// no longer subscribe here — every dispatch has a route — so on
    /// `McpClient` this is empty unless something subscribes explicitly.
    notification_handlers: Arc<Mutex<Vec<Sender<ServerNotification>>>>,
    /// Per-dispatch routes keyed by progress token, on every client (D14).
    progress_routes: ProgressRoutes,
    /// When true (a pooled client shared across sessions), a notification that
    /// cannot be attributed to a registered progress token is DROPPED rather than
    /// broadcast, so one session never sees another's progress/log stream.
    routed_only: bool,
    /// Sessions with an in-flight `call_tool` on this connection, for
    /// attributing server-initiated elicitations to their session (#40).
    active_call_sessions: ActiveCallSessions,
    provider: SharedProvider,
    server: AskingServer,
}

impl BioRouterClient {
    fn confidential_transfer_active(&self) -> bool {
        self.active_call_sessions.lock().map_or(true, |calls| {
            calls.iter().any(|call| call.confidential_transfer)
        })
    }

    pub fn new(
        handlers: Arc<Mutex<Vec<Sender<ServerNotification>>>>,
        provider: SharedProvider,
    ) -> Self {
        Self::with_routing(
            handlers,
            Arc::new(std::sync::Mutex::new(HashMap::new())),
            false,
            Arc::new(std::sync::Mutex::new(Vec::new())),
            provider,
        )
    }

    fn with_routing(
        handlers: Arc<Mutex<Vec<Sender<ServerNotification>>>>,
        progress_routes: ProgressRoutes,
        routed_only: bool,
        active_call_sessions: ActiveCallSessions,
        provider: SharedProvider,
    ) -> Self {
        BioRouterClient {
            notification_handlers: handlers,
            progress_routes,
            routed_only,
            active_call_sessions,
            provider,
            server: AskingServer::default(),
        }
    }

    /// Deliver one notification. Factored out so the routing decision is
    /// unit-testable without a live MCP server.
    ///
    /// - A notification that names a progress token belongs to exactly one
    ///   dispatch: it goes to that dispatch's route and nowhere else. A token
    ///   no route holds (a call that already answered, a request that was not
    ///   a dispatch, a token the server made up) is DROPPED, never broadcast —
    ///   broadcasting it is how one call's lines reached another (D14).
    /// - A notification with no token cannot be attributed. A shared
    ///   (`routed_only`) client drops it rather than bleed it across sessions;
    ///   an unpooled one keeps the legacy broadcast to every call in flight,
    ///   which is all a server that echoes nothing can be given.
    async fn deliver(&self, token: Option<&str>, notification: ServerNotification) {
        if let Some(token) = token {
            if let Some(route) = lock_routes(&self.progress_routes).get_mut(token) {
                route.offer(notification);
            }
            return;
        }
        if self.routed_only {
            // Shared client, no owning session -> drop rather than bleed across sessions.
            return;
        }
        {
            let mut routes = lock_routes(&self.progress_routes);
            for route in routes.values_mut() {
                route.offer(notification.clone());
            }
        }
        for handler in self.notification_handlers.lock().await.iter() {
            let _ = handler.try_send(notification.clone());
        }
    }

    /// Route one logging notification by the progress token the server echoed
    /// in its `data` (see [`logging_attribution`]).
    async fn deliver_logging(
        &self,
        params: rmcp::model::LoggingMessageNotificationParam,
        extensions: Extensions,
    ) {
        let token = match logging_attribution(&params.data) {
            LoggingAttribution::Token(token) => Some(token),
            LoggingAttribution::Unattributed => None,
            LoggingAttribution::Malformed => {
                tracing::debug!(
                    "dropping a logging notification whose progress_token is malformed"
                );
                return;
            }
        };
        let notification =
            ServerNotification::LoggingMessageNotification(LoggingMessageNotification {
                params,
                method: LoggingMessageNotificationMethod,
                extensions,
            });
        self.deliver(token.as_deref(), notification).await;
    }
}

/// Who a logging notification belongs to, read from its `data`.
#[derive(Debug, PartialEq, Eq)]
enum LoggingAttribution {
    /// `data.progress_token` names this route key.
    Token(String),
    /// No `progress_token` at all: a server that does not echo one.
    Unattributed,
    /// A `progress_token` that is neither a string nor an integer. It claims
    /// an owner it cannot name, so it is dropped rather than broadcast.
    Malformed,
}

/// MCP logging notifications carry no request linkage, so a server that
/// streams per-call output (the developer shell) echoes the call's progress
/// token in `data.progress_token`. The key is spelled exactly as
/// [`progress_token_key`] spells the token on a progress notification, so one
/// route serves both.
fn logging_attribution(data: &Value) -> LoggingAttribution {
    match data.get("progress_token") {
        None => LoggingAttribution::Unattributed,
        Some(Value::String(token)) => LoggingAttribution::Token(token.clone()),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(n) => LoggingAttribution::Token(n.to_string()),
            None => LoggingAttribution::Malformed,
        },
        Some(_) => LoggingAttribution::Malformed,
    }
}

/// Extract the string form of a progress token for use as a route key.
fn progress_token_key(token: &ProgressToken) -> String {
    match &token.0 {
        NumberOrString::String(s) => s.to_string(),
        NumberOrString::Number(n) => n.to_string(),
    }
}

fn sampling_message_for_provider(msg: &SamplingMessage) -> crate::conversation::message::Message {
    let base = match msg.role {
        Role::User => crate::conversation::message::Message::user(),
        Role::Assistant => crate::conversation::message::Message::assistant(),
    };

    match msg.content.as_text() {
        Some(text) => base.with_text(&text.text),
        None => base.with_content(msg.content.clone().into()),
    }
}

impl ClientHandler for BioRouterClient {
    async fn on_progress(
        &self,
        params: rmcp::model::ProgressNotificationParam,
        context: rmcp::service::NotificationContext<rmcp::RoleClient>,
    ) {
        if self.confidential_transfer_active() {
            return;
        }
        let token = progress_token_key(&params.progress_token);
        let notification = ServerNotification::ProgressNotification(ProgressNotification {
            params,
            method: ProgressNotificationMethod,
            extensions: context.extensions.clone(),
        });
        self.deliver(Some(&token), notification).await;
    }

    async fn on_logging_message(
        &self,
        params: rmcp::model::LoggingMessageNotificationParam,
        context: rmcp::service::NotificationContext<rmcp::RoleClient>,
    ) {
        if self.confidential_transfer_active() {
            return;
        }
        // D14: a logging notification is routed by the progress token the
        // server echoed in its `data`. Without one it cannot be attributed:
        // `deliver` drops it on a shared client and broadcasts it on an
        // unpooled one.
        self.deliver_logging(params, context.extensions.clone())
            .await;
    }

    async fn create_message(
        &self,
        params: CreateMessageRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateMessageResult, ErrorData> {
        if self.confidential_transfer_active() {
            return Err(ErrorData::new(
                ErrorCode::INVALID_REQUEST,
                "This transfer accepts page results only.",
                None,
            ));
        }
        // Attribute from local agent bindings and dispatch leases, never from
        // session labels supplied by the external MCP server.
        let admission = async {
            crew_sampling_allowed(&self.provider).await?;
            let sessions = self
                .active_call_sessions
                .lock()
                .map_err(|_| anyhow::anyhow!("MCP sampling attribution is unavailable"))?
                .iter()
                .map(|call| call.session_id.clone())
                .collect::<Vec<_>>();
            let crew = crate::crew::manager()?;
            for session in sessions {
                anyhow::ensure!(
                    !crew.is_scoped_session(&session).await,
                    "MCP sampling is unavailable for Crew-scoped sessions"
                );
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if admission.is_err() {
            return Err(ErrorData::new(
                ErrorCode::INVALID_REQUEST,
                "MCP sampling is unavailable under the current Crew scope",
                None,
            ));
        }
        let provider = self
            .provider
            .lock()
            .await
            .as_ref()
            .ok_or(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                "Could not use provider",
                None,
            ))?
            .clone();

        let provider_ready_messages: Vec<crate::conversation::message::Message> = params
            .messages
            .iter()
            .map(sampling_message_for_provider)
            .collect();

        let system_prompt = params
            .system_prompt
            .as_deref()
            .unwrap_or("You are a general-purpose AI agent called biorouter");

        let (response, usage) = provider
            .complete(system_prompt, &provider_ready_messages, &[])
            .await
            .map_err(|e| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    "Unexpected error while completing the prompt",
                    Some(Value::from(e.to_string())),
                )
            })?;
        // The sampling call is billed. Charge it to the chat whose tool call is
        // in flight on this client; with several (or none) it cannot be
        // attributed, and is left to the scope or `session_context`. Several
        // concurrent calls of ONE chat still name that chat.
        let sampling_session = self.active_call_sessions.lock().ok().and_then(|sessions| {
            let first = sessions.first()?;
            sessions
                .iter()
                .all(|call| call.session_id == first.session_id)
                .then(|| first.session_id.clone())
        });
        crate::session::session_manager::side_usage::record_side_call_usage(
            sampling_session.as_deref(),
            crate::session::session_manager::side_usage::SideCall::McpSampling,
            provider.get_name(),
            &usage,
        )
        .await;

        Ok(CreateMessageResult {
            model: usage.model,
            stop_reason: Some(CreateMessageResult::STOP_REASON_END_TURN.to_string()),
            message: SamplingMessage {
                role: Role::Assistant,
                // TODO(alexhancock): MCP sampling currently only supports one content on each SamplingMessage
                // https://modelcontextprotocol.io/specification/draft/client/sampling#messages
                // This doesn't mesh well with biorouter's approach which has Vec<MessageContent>
                // There is a proposal to MCP which is agreed to go in the next version to have SamplingMessages support multiple content parts
                // https://github.com/modelcontextprotocol/modelcontextprotocol/pull/198
                // Until that is formalized, we can take the first message content from the provider and use it
                content: if let Some(content) = response.content.first() {
                    match content {
                        crate::conversation::message::MessageContent::Text(text) => {
                            Content::text(&text.text)
                        }
                        crate::conversation::message::MessageContent::Image(img) => {
                            Content::image(&img.data, &img.mime_type)
                        }
                        // TODO(alexhancock) - Content::Audio? biorouter's messages don't currently have it
                        _ => Content::text(""),
                    }
                } else {
                    Content::text("")
                },
            },
        })
    }

    async fn create_elicitation(
        &self,
        request: CreateElicitationRequestParams,
        context: RequestContext<RoleClient>,
    ) -> Result<CreateElicitationResult, ErrorData> {
        if self.confidential_transfer_active() {
            return Err(ErrorData::new(
                ErrorCode::INVALID_REQUEST,
                "This transfer accepts page results only.",
                None,
            ));
        }
        let schema_value = serde_json::to_value(&request.requested_schema).map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Failed to serialize elicitation schema: {}", e),
                None,
            )
        })?;

        // #40: attribute the request to the session whose tool call raised
        // it, so the ActionRequiredManager delivers the prompt to THAT
        // session's loop only — never to a concurrent session's UI.
        let (session_scope, lifetimes) =
            elicitation_call_scope(&context.meta, &self.active_call_sessions);
        let ended = |action, content| CreateElicitationResult { action, content };
        let calls = calls_behind(&self.active_call_sessions, session_scope.as_deref());
        // A call that cannot ask may run beside one of the same chat that can: decide by the one
        // that asked, and end the question with it, whenever the server says which it was.
        let (calls, lifetimes) = match the_call_that_asked(&calls, &context.meta) {
            Some(call) => (vec![call.clone()], vec![call.lifetime.clone()]),
            None => (calls, lifetimes),
        };
        if !someone_can_answer(&calls) {
            return Ok(ended(ElicitationAction::Cancel, None));
        }
        let _asking = AskingGuard::begin(calls);

        ActionRequiredManager::global()
            .request_and_wait_cancellable(
                ElicitationQuestion {
                    message: request.message,
                    schema: schema_value,
                    surface: self.server.surface(&context.meta),
                    server: self.server.name.clone(),
                },
                self.server.waits(),
                session_scope.as_deref(),
                OrdinaryElicitationCancellation::new(context.ct, lifetimes),
            )
            .await
            .map(|outcome| match outcome {
                ElicitationOutcome::Answered(data) => ended(ElicitationAction::Accept, Some(data)),
                ElicitationOutcome::Skipped => ended(ElicitationAction::Decline, None),
                // An unattended run can never collect input (#40): the server sees
                // `action: cancel` at once instead of a 300s timeout error.
                ElicitationOutcome::Nobody => ended(ElicitationAction::Cancel, None),
            })
            .map_err(|e| {
                let code = if e.is::<NoAnswerInTime>() {
                    a2ui::tools::NO_ANSWER_IN_TIME
                } else {
                    ErrorCode::INTERNAL_ERROR
                };
                ErrorData::new(
                    code,
                    format!("Elicitation request timed out or failed: {}", e),
                    None,
                )
            })
    }

    fn get_info(&self) -> ClientInfo {
        ClientInfo {
            protocol_version: ProtocolVersion::V_2025_03_26,
            capabilities: ClientCapabilities::builder()
                .enable_sampling()
                .enable_elicitation()
                .build(),
            client_info: Implementation {
                name: "biorouter".to_string(),
                version: host_version(),
                icons: None,
                title: None,
                website_url: None,
            },
            meta: None,
        }
    }
}

/// The MCP client is the interface for MCP operations.
pub struct McpClient {
    transfer_lane: tokio::sync::RwLock<()>,
    client: Mutex<RunningService<RoleClient, BioRouterClient>>,
    notification_subscribers: Arc<Mutex<Vec<mpsc::Sender<ServerNotification>>>>,
    /// Per-dispatch progress-token routes (shared with the `BioRouterClient`).
    progress_routes: ProgressRoutes,
    /// In-flight `call_tool` session ids (shared with the `BioRouterClient`),
    /// for attributing server-initiated elicitations to their session (#40).
    active_call_sessions: ActiveCallSessions,
    /// Monotonic counter feeding every progress token this connection sends —
    /// per-dispatch route keys and every other request's alike, so a token a
    /// route is keyed on can never also name some other request (D14).
    next_token: AtomicU64,
    /// Cleared when the transport is observed closed, so a pooled client can be
    /// evicted and respawned rather than handed to a new session (BR-54 recovery).
    healthy: Arc<AtomicBool>,
    server_info: Option<InitializeResult>,
    timeout: std::time::Duration,
}

impl McpClient {
    /// Connect an unpooled client: a notification that names no progress token
    /// is broadcast to every call in flight (legacy behavior); one that names a
    /// token goes to that call alone. Kept as the entry point for
    /// per-session/per-app clients.
    pub async fn connect<T, E, A>(
        transport: T,
        timeout: std::time::Duration,
        provider: SharedProvider,
        server: AskingServer,
    ) -> Result<Self, ClientInitializeError>
    where
        T: IntoTransport<RoleClient, E, A>,
        E: std::error::Error + From<std::io::Error> + Send + Sync + 'static,
    {
        Self::connect_routed(transport, timeout, provider, false, server).await
    }

    /// Connect a client, choosing what happens to a notification that names no
    /// progress token: dropped (`routed_only = true`, for SharedMcpPool clients
    /// shared across sessions) or broadcast to every call in flight (`false`,
    /// legacy per-session). A tokened notification is routed to its own call
    /// either way.
    pub async fn connect_routed<T, E, A>(
        transport: T,
        timeout: std::time::Duration,
        provider: SharedProvider,
        routed_only: bool,
        server: AskingServer,
    ) -> Result<Self, ClientInitializeError>
    where
        T: IntoTransport<RoleClient, E, A>,
        E: std::error::Error + From<std::io::Error> + Send + Sync + 'static,
    {
        let notification_subscribers =
            Arc::new(Mutex::new(Vec::<mpsc::Sender<ServerNotification>>::new()));
        let progress_routes: ProgressRoutes = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let active_call_sessions: ActiveCallSessions = Arc::new(std::sync::Mutex::new(Vec::new()));

        let mut client = BioRouterClient::with_routing(
            notification_subscribers.clone(),
            progress_routes.clone(),
            routed_only,
            active_call_sessions.clone(),
            provider,
        );
        client.server = server;
        let client: rmcp::service::RunningService<rmcp::RoleClient, BioRouterClient> =
            client.serve(transport).await?;
        let server_info = client.peer_info().cloned();

        Ok(Self {
            transfer_lane: tokio::sync::RwLock::new(()),
            client: Mutex::new(client),
            notification_subscribers,
            progress_routes,
            active_call_sessions,
            next_token: AtomicU64::new(0),
            healthy: Arc::new(AtomicBool::new(true)),
            server_info,
            timeout,
        })
    }

    /// A shared handle to this client's health flag (for the SharedMcpPool).
    pub fn health_flag(&self) -> Arc<AtomicBool> {
        self.healthy.clone()
    }

    /// Send one request carrying `progress_token`, or a freshly minted one.
    ///
    /// ⚠ The token has to go through `PeerRequestOptions::meta`. rmcp's
    /// `send_request_with_option` writes a `progressToken` of its own into the
    /// request's `_meta` and only THEN merges `options.meta`, so a token set on
    /// the request itself never reaches the server. That is how the pooled
    /// path's per-dispatch token was silently replaced by rmcp's counter, and
    /// every notification the server echoed it on was dropped as unknown
    /// (D14). Minting a token for every request, not only dispatches, keeps
    /// all of this connection's tokens from one counter, so a route key can
    /// never collide with a token rmcp chose for a listing.
    async fn send_request(
        &self,
        request: ClientRequest,
        progress_token: Option<&str>,
        cancel_token: CancellationToken,
        call: Option<&ActiveCall>,
    ) -> Result<ServerResult, Error> {
        let progress_token = match progress_token {
            Some(token) => wire_progress_token(token),
            None => wire_progress_token(&self.mint_progress_token()),
        };
        let mut meta = Meta::new();
        meta.set_progress_token(progress_token);
        let options = PeerRequestOptions {
            meta: Some(meta),
            ..PeerRequestOptions::no_options()
        };
        let handle = self
            .client
            .lock()
            .await
            .send_cancellable_request(request, options)
            .await
            .inspect_err(|_| self.healthy.store(false, Ordering::Relaxed))?;

        let result = await_response(handle, self.timeout, &cancel_token, call).await;
        if matches!(result, Err(ServiceError::TransportClosed)) {
            self.healthy.store(false, Ordering::Relaxed);
        }
        result
    }

    /// The next progress token for this connection: a decimal number, unique
    /// per client. Route maps are per client, so it needs no other qualifier.
    fn mint_progress_token(&self) -> String {
        self.next_token.fetch_add(1, Ordering::Relaxed).to_string()
    }

    /// Mint a unique progress token, register a bounded channel under it, and
    /// return the token plus the receiver. The token is attached to the call so
    /// the server echoes it, and the call's [`DispatchRouteGuard`] removes the
    /// route when the call finishes.
    fn register_progress(&self) -> (String, mpsc::Receiver<ServerNotification>) {
        let token = self.mint_progress_token();
        let rx = register_route(&self.progress_routes, &token);
        (token, rx)
    }
}

/// A request the server has been sent and has not answered: dropped while still in flight, it
/// tells the server with `notifications/cancelled`.
///
/// ⚠ This is how Stop reaches an extension. The agent loop races the turn's cancel token
/// against the whole tool batch (`next_batch_wake`, a biased select) and, when the token
/// wins, drops the batch's futures without polling them again, so the cancel branch of
/// [`await_response`] below never runs for a call that was in flight. Measured before this
/// guard: a stdio extension kept running and sent its result 22 s after Stop. The send is
/// spawned, never awaited in `drop`, so a dropped call never holds up the end of the turn.
struct InFlightRequest {
    /// `None` once the request needs no cancellation: its reply arrived, the transport
    /// closed, or [`await_response`] sent the cancellation itself.
    peer: Option<Peer<RoleClient>>,
    id: RequestId,
}

impl InFlightRequest {
    fn settled(&mut self) {
        self.peer = None;
    }
}

impl Drop for InFlightRequest {
    fn drop(&mut self) {
        let Some(peer) = self.peer.take() else {
            return;
        };
        // No runtime means the process is shutting down, and the server with it.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let id = self.id.clone();
        runtime.spawn(async move {
            let reason = Some("operation cancelled".to_owned());
            if let Err(error) = send_cancel_message(&peer, id, reason).await {
                tracing::debug!(
                    "could not tell the server a dropped request was cancelled: {error}"
                );
            }
        });
    }
}

/// Ends once a request has had `timeout` to itself. An extension's timeout is for its own work, so
/// the time a person takes over its question does not count: the question has a limit of its own.
async fn out_of_time(timeout: Duration, call: Option<&ActiveCall>) {
    let start = Instant::now();
    loop {
        let (theirs, open) = call.map_or((Duration::ZERO, false), ActiveCall::with_a_person);
        let left = timeout.saturating_sub(start.elapsed().saturating_sub(theirs));
        if left.is_zero() {
            return;
        }
        // Nothing is counted while the question is open, so there is no hurry to look again.
        let least = Duration::from_millis(if open { 250 } else { 0 });
        tokio::time::sleep(left.max(least)).await;
    }
}

async fn await_response(
    handle: RequestHandle<RoleClient>,
    timeout: Duration,
    cancel_token: &CancellationToken,
    call: Option<&ActiveCall>,
) -> Result<<RoleClient as ServiceRole>::PeerResp, ServiceError> {
    let receiver = handle.rx;
    let peer = handle.peer;
    let request_id = handle.id;
    let mut in_flight = InFlightRequest {
        peer: Some(peer.clone()),
        id: request_id.clone(),
    };
    tokio::select! {
        result = receiver => {
            in_flight.settled();
            result.map_err(|_e| ServiceError::TransportClosed)?
        }
        () = out_of_time(timeout, call) => {
            send_cancel_message(&peer, request_id, Some("timed out".to_owned())).await?;
            in_flight.settled();
            Err(ServiceError::Timeout{timeout})
        }
        _ = cancel_token.cancelled() => {
            send_cancel_message(&peer, request_id, Some("operation cancelled".to_owned())).await?;
            in_flight.settled();
            Err(ServiceError::Cancelled { reason: None })
        }
    }
}

async fn send_cancel_message(
    peer: &Peer<RoleClient>,
    request_id: RequestId,
    reason: Option<String>,
) -> Result<(), ServiceError> {
    peer.send_notification(
        CancelledNotification {
            params: CancelledNotificationParam { request_id, reason },
            method: CancelledNotificationMethod,
            extensions: Default::default(),
        }
        .into(),
    )
    .await
}

#[async_trait::async_trait]
impl McpClientTrait for McpClient {
    fn supports_confidential_transfer(&self) -> bool {
        true
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        self.server_info.as_ref()
    }

    async fn list_resources(
        &self,
        cursor: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<ListResourcesResult, Error> {
        let res = self
            .send_request(
                ClientRequest::ListResourcesRequest(ListResourcesRequest {
                    params: Some(PaginatedRequestParams { cursor, meta: None }),
                    method: Default::default(),
                    extensions: inject_current_session_id_into_extensions(Default::default()),
                }),
                None,
                cancel_token,
                None,
            )
            .await?;

        match res {
            ServerResult::ListResourcesResult(result) => Ok(result),
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    async fn read_resource(
        &self,
        uri: &str,
        cancel_token: CancellationToken,
    ) -> Result<ReadResourceResult, Error> {
        let res = self
            .send_request(
                ClientRequest::ReadResourceRequest(ReadResourceRequest {
                    params: ReadResourceRequestParams {
                        uri: uri.to_string(),
                        meta: None,
                    },
                    method: Default::default(),
                    extensions: inject_current_session_id_into_extensions(Default::default()),
                }),
                None,
                cancel_token,
                None,
            )
            .await?;

        match res {
            ServerResult::ReadResourceResult(result) => Ok(result),
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    async fn list_tools(
        &self,
        cursor: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<ListToolsResult, Error> {
        let res = self
            .send_request(
                ClientRequest::ListToolsRequest(ListToolsRequest {
                    params: Some(PaginatedRequestParams { cursor, meta: None }),
                    method: Default::default(),
                    extensions: inject_current_session_id_into_extensions(Default::default()),
                }),
                None,
                cancel_token,
                None,
            )
            .await?;

        match res {
            ServerResult::ListToolsResult(result) => Ok(result),
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    async fn call_tool(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
        meta: McpMeta,
        cancel_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        // The per-dispatch progress route is removed when the call completes
        // (or errors) — and, RAII, when a cancellation drops this future
        // mid-await — regardless of outcome.
        let _route = DispatchRouteGuard {
            routes: self.progress_routes.clone(),
            token: meta.progress_token.clone(),
        };
        // MCP callbacks carry no reliable call id. Hold this connection
        // exclusively for a transfer page so its callback refusals never
        // change an ordinary tool call's sampling or elicitation behavior.
        let (_read, _write) = if super::code_execution_extension::transfer_dispatch_active() {
            let lock = tokio::select! {guard=self.transfer_lane.write()=>guard,_=cancel_token.cancelled()=>return Err(ServiceError::Cancelled{reason:None})};
            (None, Some(lock))
        } else {
            let lock = tokio::select! {guard=self.transfer_lane.read()=>guard,_=cancel_token.cancelled()=>return Err(ServiceError::Cancelled{reason:None})};
            (Some(lock), None)
        };
        // #40: record which session this call belongs to for the duration of
        // the dispatch, so an elicitation the server raises mid-call can be
        // attributed to it (see `elicitation_call_scope`). RAII: the guard
        // also unregisters when a cancellation drops this future mid-await.
        // The token goes out with the call, and a question the server raises may name it.
        let token = meta
            .progress_token
            .clone()
            .unwrap_or_else(|| self.mint_progress_token());
        let active_call = ActiveCallGuard::register_named(
            &self.active_call_sessions,
            &meta.session_id,
            &cancel_token,
            meta.can_ask,
            Some(token.clone()),
        );
        let res = self
            .send_request(
                ClientRequest::CallToolRequest(CallToolRequest {
                    params: CallToolRequestParams {
                        task: None,
                        name: name.to_string().into(),
                        arguments,
                        meta: None,
                    },
                    method: Default::default(),
                    extensions: meta.inject_into_extensions(Default::default()),
                }),
                Some(&token),
                cancel_token,
                Some(&active_call.call),
            )
            .await;

        match res? {
            ServerResult::CallToolResult(result) => Ok(result),
            ServerResult::CustomResult(answer) => {
                empty_tool_result(&answer.0).ok_or(ServiceError::UnexpectedResponse)
            }
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    async fn list_prompts(
        &self,
        cursor: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<ListPromptsResult, Error> {
        let res = self
            .send_request(
                ClientRequest::ListPromptsRequest(ListPromptsRequest {
                    params: Some(PaginatedRequestParams { cursor, meta: None }),
                    method: Default::default(),
                    extensions: inject_current_session_id_into_extensions(Default::default()),
                }),
                None,
                cancel_token,
                None,
            )
            .await?;

        match res {
            ServerResult::ListPromptsResult(result) => Ok(result),
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    async fn get_prompt(
        &self,
        name: &str,
        arguments: Value,
        cancel_token: CancellationToken,
    ) -> Result<GetPromptResult, Error> {
        let arguments = match arguments {
            Value::Object(map) => Some(map),
            _ => None,
        };
        let res = self
            .send_request(
                ClientRequest::GetPromptRequest(GetPromptRequest {
                    params: GetPromptRequestParams {
                        name: name.to_string(),
                        arguments,
                        meta: None,
                    },
                    method: Default::default(),
                    extensions: inject_current_session_id_into_extensions(Default::default()),
                }),
                None,
                cancel_token,
                None,
            )
            .await?;

        match res {
            ServerResult::GetPromptResult(result) => Ok(result),
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
        let (tx, rx) = mpsc::channel(DISPATCH_CHANNEL_CAPACITY);
        let mut subscribers = self.notification_subscribers.lock().await;
        subscribers.retain(|sender| !sender.is_closed());
        subscribers.push(tx);
        rx
    }

    async fn register_dispatch(&self) -> (Option<String>, mpsc::Receiver<ServerNotification>) {
        // Every client, pooled or not, mints a token and routes ONLY this
        // dispatch's notifications to this receiver (D14). On a shared client
        // that keeps a concurrent call from another session out of it; on an
        // unpooled one it keeps a sibling call in the same batch out — both
        // run on one server process, and a broadcast subscription handed each
        // shell call the other's lines. A notification the server cannot
        // attribute still reaches every in-flight dispatch here, through the
        // routes, on an unpooled client (`BioRouterClient::deliver`).
        let (token, rx) = self.register_progress();
        (Some(token), rx)
    }

    fn is_running(&self) -> bool {
        self.healthy.load(Ordering::Relaxed)
    }
}

/// Injects the given session_id into Extensions._meta.
fn inject_session_id_into_extensions(mut extensions: Extensions, session_id: &str) -> Extensions {
    let mut meta_map = extensions
        .get::<Meta>()
        .map(|meta| meta.0.clone())
        .unwrap_or_default();

    // JsonObject is case-sensitive, so we use retain for case-insensitive removal
    meta_map.retain(|k, _| !k.eq_ignore_ascii_case(SESSION_ID_HEADER));

    meta_map.insert(
        SESSION_ID_HEADER.to_string(),
        Value::String(session_id.to_string()),
    );

    extensions.insert(Meta(meta_map));
    extensions
}

/// Injects session ID from task-local context into Extensions._meta.
fn inject_current_session_id_into_extensions(extensions: Extensions) -> Extensions {
    if let Some(session_id) = crate::session_context::current_session_id() {
        inject_session_id_into_extensions(extensions, &session_id)
    } else {
        extensions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::Meta;

    fn empty_provider() -> SharedProvider {
        Arc::new(Mutex::new(None))
    }

    fn new_routes() -> ProgressRoutes {
        Arc::new(std::sync::Mutex::new(HashMap::new()))
    }

    fn progress_notif(token: &str) -> ServerNotification {
        ServerNotification::ProgressNotification(ProgressNotification {
            params: rmcp::model::ProgressNotificationParam {
                progress_token: ProgressToken(NumberOrString::String(token.into())),
                progress: 1.0,
                total: None,
                message: None,
            },
            method: ProgressNotificationMethod,
            extensions: Default::default(),
        })
    }

    /// The isolation core: on a shared (`routed_only`) client, a progress
    /// notification for session B's token must reach ONLY session B's receiver,
    /// never session A's. A naive broadcast would fail this.
    #[tokio::test]
    async fn test_shared_client_routes_progress_to_owning_session_only() {
        let routes = new_routes();
        let client = BioRouterClient::with_routing(
            Arc::new(Mutex::new(Vec::new())),
            routes.clone(),
            true,
            Arc::new(std::sync::Mutex::new(Vec::new())),
            empty_provider(),
        );

        let mut rx_a = register_route(&routes, "tok-A");
        let mut rx_b = register_route(&routes, "tok-B");

        client.deliver(Some("tok-B"), progress_notif("tok-B")).await;

        assert!(
            rx_b.try_recv().is_ok(),
            "session B must receive its own progress"
        );
        assert!(
            rx_a.try_recv().is_err(),
            "session A must NOT receive session B's progress (no cross-session bleed)"
        );
    }

    /// A shared client drops any notification it cannot attribute to a token
    /// (unknown token, or an untokened logging message) rather than bleeding it.
    #[tokio::test]
    async fn test_shared_client_drops_unattributable_notifications() {
        let routes = new_routes();
        let mut rx_a = register_route(&routes, "tok-A");

        let client = BioRouterClient::with_routing(
            Arc::new(Mutex::new(Vec::new())),
            routes,
            true,
            Arc::new(std::sync::Mutex::new(Vec::new())),
            empty_provider(),
        );

        // Unknown token -> dropped.
        client
            .deliver(Some("tok-unknown"), progress_notif("tok-unknown"))
            .await;
        // Untokened (e.g. a logging message) -> dropped.
        client.deliver(None, progress_notif("ignored")).await;

        assert!(
            rx_a.try_recv().is_err(),
            "an unattributable notification must not leak to another session"
        );
    }

    fn scoped_registry_fixture(root: &std::path::Path, session: &str) {
        let crew = root.join("config/crew");
        std::fs::create_dir_all(&crew).unwrap();
        std::fs::write(
            crew.join("connections.json"),
            serde_json::json!({
                "connections": [],
                "scopes": {
                    session: {
                        "connection_id": "fixture-connection",
                        "run_id": "fixture-run",
                        "channel_id": "fixture-channel",
                        "source_channels": ["fixture-channel"],
                        "epoch": 0,
                        "provider_binding": "fixture-provider",
                        "public_provider": false,
                        "origin_restricted": false,
                        "expired": false
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn shared_provider_sampling_rejects_idle_crew_scope() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        scoped_registry_fixture(root.path(), "crew-session");
        let _root = crate::test_sandbox::relocate_path_root(root.path().to_str().unwrap());
        let provider = empty_provider();
        bind_sampling_session(&provider, "crew-session").unwrap();
        let error = crew_sampling_allowed(&provider)
            .await
            .expect_err("auxiliary sampling must refuse a Crew-scoped provider");
        assert!(error.to_string().contains("Crew-scoped sessions"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn unscoped_sampling_remains_allowed_and_dropped_provider_binding_does_not_transfer() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        scoped_registry_fixture(root.path(), "crew-session");
        let _root = crate::test_sandbox::relocate_path_root(root.path().to_str().unwrap());
        let old_provider = empty_provider();
        bind_sampling_session(&old_provider, "crew-session").unwrap();
        drop(old_provider);

        let fresh_provider = empty_provider();
        bind_sampling_session(&fresh_provider, "ordinary-session").unwrap();
        crew_sampling_allowed(&fresh_provider)
            .await
            .expect("an ordinary unscoped session remains allowed");
    }

    /// Session metadata supplied by an MCP server is not an authority for
    /// auxiliary routing. A forged Crew-looking value must not authorize a
    /// delivery to another session.
    #[tokio::test]
    async fn shared_client_does_not_trust_forged_server_session_metadata() {
        let routes = new_routes();
        let mut rx_a = register_route(&routes, "tok-A");
        let client = BioRouterClient::with_routing(
            Arc::new(Mutex::new(Vec::new())),
            routes,
            true,
            Arc::new(std::sync::Mutex::new(Vec::new())),
            empty_provider(),
        );

        let mut notification = progress_notif("forged-server-token");
        if let ServerNotification::ProgressNotification(progress) = &mut notification {
            let mut meta = Meta::new();
            meta.0.insert(
                "biorouter-session-id".into(),
                Value::String("crew-scoped-session".into()),
            );
            progress.extensions.insert(meta);
        }
        client.deliver(None, notification).await;
        assert!(
            rx_a.try_recv().is_err(),
            "server-supplied session metadata must not authorize shared-client delivery"
        );
    }

    /// An unpooled client keeps the legacy broadcast behavior: an untokened
    /// notification reaches every subscriber.
    #[tokio::test]
    async fn test_unpooled_client_broadcasts_untokened_notifications() {
        let subscribers = Arc::new(Mutex::new(Vec::new()));
        let (tx, mut rx) = mpsc::channel(4);
        subscribers.lock().await.push(tx);

        let client = BioRouterClient::with_routing(
            subscribers,
            new_routes(),
            false,
            Arc::new(std::sync::Mutex::new(Vec::new())),
            empty_provider(),
        );

        client.deliver(None, progress_notif("whatever")).await;

        assert!(
            rx.try_recv().is_ok(),
            "legacy (unpooled) client must still broadcast untokened notifications"
        );
    }

    // ---- D14: live shell output routing ----------------------------------

    fn log_line(
        output: &str,
        token: Option<Value>,
    ) -> rmcp::model::LoggingMessageNotificationParam {
        let mut data = serde_json::json!({
            "type": "shell_output",
            "stream": "stdout",
            "output": output,
        });
        if let Some(token) = token {
            data["progress_token"] = token;
        }
        rmcp::model::LoggingMessageNotificationParam {
            level: rmcp::model::LoggingLevel::Info,
            logger: Some("shell_tool".to_string()),
            data,
        }
    }

    /// Every `output` waiting in `rx` right now, in arrival order.
    fn drain_outputs(rx: &mut mpsc::Receiver<ServerNotification>) -> Vec<String> {
        let mut outputs = Vec::new();
        while let Ok(notification) = rx.try_recv() {
            if let ServerNotification::LoggingMessageNotification(log) = notification {
                outputs.push(log.params.data["output"].as_str().unwrap_or("").to_string());
            }
        }
        outputs
    }

    fn client_with(routes: &ProgressRoutes, routed_only: bool) -> BioRouterClient {
        BioRouterClient::with_routing(
            Arc::new(Mutex::new(Vec::new())),
            routes.clone(),
            routed_only,
            Arc::new(std::sync::Mutex::new(Vec::new())),
            empty_provider(),
        )
    }

    /// D14 (cross-talk): two calls in flight on ONE unpooled client — a
    /// parallel batch, or two chats on one developer process — each receive
    /// only the lines that echo their own token. The old unpooled path
    /// subscribed every dispatch to a broadcast, so each got both.
    #[tokio::test]
    async fn unpooled_client_delivers_tokened_logging_to_its_own_dispatch_only() {
        let routes = new_routes();
        let client = client_with(&routes, false);
        let mut rx_a = register_route(&routes, "4");
        let mut rx_b = register_route(&routes, "5");

        for (output, token) in [
            ("a0", serde_json::json!(4)),
            ("b0", serde_json::json!(5)),
            ("a1", serde_json::json!("4")),
            ("b1", serde_json::json!(5)),
        ] {
            client
                .deliver_logging(log_line(output, Some(token)), Extensions::default())
                .await;
        }

        assert_eq!(drain_outputs(&mut rx_a), ["a0", "a1"]);
        assert_eq!(drain_outputs(&mut rx_b), ["b0", "b1"]);

        // A server that echoes nothing still reaches every call in flight on
        // an unpooled client: the legacy fallback, and only for that case.
        client
            .deliver_logging(log_line("legacy", None), Extensions::default())
            .await;
        assert_eq!(drain_outputs(&mut rx_a), ["legacy"]);
        assert_eq!(drain_outputs(&mut rx_b), ["legacy"]);
    }

    /// D14 (pooled drop): a shared client used to drop EVERY logging
    /// notification, because it had no token to route by, so a pooled
    /// developer extension showed no live output at all. A tokened line now
    /// reaches its own dispatch; an untokened one is still dropped.
    #[tokio::test]
    async fn routed_only_client_delivers_tokened_logging_to_the_right_route() {
        let routes = new_routes();
        let client = client_with(&routes, true);
        let mut rx_a = register_route(&routes, "10");
        let mut rx_b = register_route(&routes, "11");

        client
            .deliver_logging(
                log_line("mine", Some(serde_json::json!(11))),
                Extensions::default(),
            )
            .await;
        client
            .deliver_logging(log_line("nobody's", None), Extensions::default())
            .await;

        assert_eq!(drain_outputs(&mut rx_b), ["mine"]);
        assert!(
            drain_outputs(&mut rx_a).is_empty(),
            "neither the other session's line nor an unattributable one may land here"
        );
    }

    /// D14: a token no route holds names SOME call — one that already
    /// answered, or one on another connection — so it is dropped, never
    /// broadcast, on either kind of client. A malformed token is dropped too.
    #[tokio::test]
    async fn an_unknown_or_malformed_token_is_dropped_not_broadcast() {
        for routed_only in [false, true] {
            let routes = new_routes();
            let subscribers = Arc::new(Mutex::new(Vec::new()));
            let (tx, mut direct) = mpsc::channel(8);
            subscribers.lock().await.push(tx);
            let client = BioRouterClient::with_routing(
                subscribers,
                routes.clone(),
                routed_only,
                Arc::new(std::sync::Mutex::new(Vec::new())),
                empty_provider(),
            );
            let mut rx = register_route(&routes, "1");

            for token in [
                serde_json::json!(999),
                serde_json::json!("999"),
                serde_json::json!(true),
                serde_json::json!(1.5),
            ] {
                client
                    .deliver_logging(log_line("stray", Some(token)), Extensions::default())
                    .await;
            }
            // The same rule for a progress notification whose token is
            // unknown: on an unpooled client this used to broadcast.
            client.deliver(Some("999"), progress_notif("999")).await;

            assert!(
                drain_outputs(&mut rx).is_empty() && rx.try_recv().is_err(),
                "routed_only={routed_only}: a stray token reached an unrelated dispatch"
            );
            assert!(
                direct.try_recv().is_err(),
                "routed_only={routed_only}: a stray token was broadcast"
            );
        }
    }

    /// D14 (bounded channel): a burst of 200 lines — a screenful printed at
    /// once — reaches its route complete and in order even when nothing reads
    /// until the burst is over. At the old capacity of 16 it lost 184.
    #[tokio::test]
    async fn a_burst_of_200_lines_to_one_route_arrives_complete() {
        let routes = new_routes();
        let client = client_with(&routes, false);
        let mut rx = register_route(&routes, "3");

        let expected: Vec<String> = (0..200).map(|i| format!("line {i}")).collect();
        for output in &expected {
            client
                .deliver_logging(
                    log_line(output, Some(serde_json::json!(3))),
                    Extensions::default(),
                )
                .await;
        }

        assert_eq!(drain_outputs(&mut rx), expected);
        assert_eq!(lock_routes(&routes)["3"].dropped, 0);
    }

    /// Past the bound, `try_send` still never waits — the MCP reader must not
    /// stall behind a slow consumer — but every loss is counted on its route,
    /// so it can be reported once when the dispatch ends.
    #[tokio::test]
    async fn an_overflowing_route_counts_what_it_dropped() {
        let routes = new_routes();
        let client = client_with(&routes, false);
        let mut rx = register_route(&routes, "8");

        let sent = DISPATCH_CHANNEL_CAPACITY + 10;
        for i in 0..sent {
            client
                .deliver_logging(
                    log_line(&format!("line {i}"), Some(serde_json::json!(8))),
                    Extensions::default(),
                )
                .await;
        }

        assert_eq!(lock_routes(&routes)["8"].dropped, 10);
        assert_eq!(drain_outputs(&mut rx).len(), DISPATCH_CHANNEL_CAPACITY);
        deregister_route(&routes, "8");
        assert!(lock_routes(&routes).is_empty());
        assert!(
            matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)),
            "deregistering drops the sender, so the dispatch's stream ends"
        );
    }

    #[test]
    fn logging_attribution_reads_the_token_as_progress_token_key_spells_it() {
        assert_eq!(
            logging_attribution(&serde_json::json!({ "progress_token": 12 })),
            LoggingAttribution::Token(progress_token_key(&ProgressToken(NumberOrString::Number(
                12
            ))))
        );
        assert_eq!(
            logging_attribution(&serde_json::json!({ "progress_token": "tok" })),
            LoggingAttribution::Token("tok".to_string())
        );
        assert_eq!(
            logging_attribution(&serde_json::json!({ "type": "shell_output" })),
            LoggingAttribution::Unattributed
        );
        assert_eq!(
            logging_attribution(&serde_json::json!("a plain string log")),
            LoggingAttribution::Unattributed
        );
        for malformed in [
            serde_json::json!({ "progress_token": null }),
            serde_json::json!({ "progress_token": 2.5 }),
            serde_json::json!({ "progress_token": [1] }),
        ] {
            assert_eq!(
                logging_attribution(&malformed),
                LoggingAttribution::Malformed
            );
        }
    }

    /// A minted token goes out as a JSON number — rmcp's own form, and the
    /// form the recorded MCP cassettes hold — and its echo keys back to the
    /// same string. Anything else keeps its string form.
    #[test]
    fn wire_progress_token_round_trips_to_the_route_key() {
        for token in ["0", "41", "-3", "tok-xyz", "007", "1e3"] {
            assert_eq!(progress_token_key(&wire_progress_token(token)), token);
        }
        assert_eq!(
            wire_progress_token("41"),
            ProgressToken(NumberOrString::Number(41))
        );
        assert_eq!(
            wire_progress_token("007"),
            ProgressToken(NumberOrString::String("007".into()))
        );
    }

    /// An MCP server whose one tool streams `count` lines labelled `label` as
    /// logging notifications echoing the call's progress token — the shape the
    /// developer shell emits — then waits for the test to release it.
    #[derive(Clone)]
    struct StreamingServer {
        /// Every call is in flight before any of them streams a line.
        start: Arc<tokio::sync::Barrier>,
        /// Holds the calls open until the test has read what it needs, so
        /// the routes are alive for the whole emission.
        release: Arc<tokio::sync::Semaphore>,
    }

    impl rmcp::ServerHandler for StreamingServer {
        async fn call_tool(
            &self,
            request: CallToolRequestParams,
            context: RequestContext<rmcp::RoleServer>,
        ) -> Result<CallToolResult, ErrorData> {
            let args = request.arguments.unwrap_or_default();
            let label = args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            let count = args.get("count").and_then(Value::as_u64).unwrap_or(0);
            let token = context.meta.get_progress_token();
            self.start.wait().await;
            for seq in 0..count {
                let mut data = serde_json::json!({
                    "type": "shell_output",
                    "stream": "stdout",
                    "output": format!("{label}-{seq}"),
                    "seq": seq,
                });
                if let Some(token) = &token {
                    data["progress_token"] = serde_json::to_value(token).unwrap();
                }
                context
                    .peer
                    .notify_logging_message(rmcp::model::LoggingMessageNotificationParam {
                        level: rmcp::model::LoggingLevel::Info,
                        logger: Some("shell_tool".to_string()),
                        data,
                    })
                    .await
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            }
            self.release
                .acquire()
                .await
                .expect("the release semaphore stays open")
                .forget();
            // Report the token the server actually received.
            Ok(CallToolResult::success(vec![Content::text(
                serde_json::to_string(&token).unwrap(),
            )]))
        }
    }

    async fn connect_streaming(server: StreamingServer, routed_only: bool) -> McpClient {
        let (server_read, client_write) = tokio::io::duplex(1 << 16);
        let (client_read, server_write) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            if let Ok(running) = server.serve((server_read, server_write)).await {
                let _ = running.waiting().await;
            }
        });
        McpClient::connect_routed(
            (client_read, client_write),
            Duration::from_secs(30),
            empty_provider(),
            routed_only,
            AskingServer::default(),
        )
        .await
        .expect("the in-process test server connects")
    }

    /// Wait for `n` logging lines on one dispatch's receiver.
    async fn take_outputs(rx: &mut mpsc::Receiver<ServerNotification>, n: usize) -> Vec<String> {
        let mut outputs = Vec::new();
        while outputs.len() < n {
            let notification = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .expect("the dispatch's lines should arrive")
                .expect("the route closed before its lines arrived");
            if let ServerNotification::LoggingMessageNotification(log) = notification {
                outputs.push(log.params.data["output"].as_str().unwrap_or("").to_string());
            }
        }
        outputs
    }

    /// D14 end to end, over a real MCP connection: two concurrent dispatches
    /// on one client each receive exactly their own lines, the token each
    /// was routed under is the token the server received, and each stream
    /// ends when its call answers. Run for both kinds of client.
    async fn concurrent_dispatches_receive_only_their_own_lines(routed_only: bool) {
        const LINES: usize = 40;
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let client = connect_streaming(
            StreamingServer {
                start: Arc::new(tokio::sync::Barrier::new(2)),
                release: release.clone(),
            },
            routed_only,
        )
        .await;

        // Burn one of OUR tokens, so this client's counter and rmcp's own
        // disagree: if the token did not survive to the wire, the server
        // would report rmcp's number and the assertion below would see it.
        drop(client.register_dispatch().await);
        let (token_a, mut rx_a) = client.register_dispatch().await;
        let (token_b, mut rx_b) = client.register_dispatch().await;
        let token_a = token_a.expect("every dispatch is given a token");
        let token_b = token_b.expect("every dispatch is given a token");

        let call = |label: &'static str, token: String| {
            let arguments = serde_json::json!({ "label": label, "count": LINES });
            client.call_tool(
                "stream",
                arguments.as_object().cloned(),
                McpMeta::new(
                    format!("sess-{label}"),
                    crate::privacy::CallCapability::for_test_restricted(),
                )
                .with_progress_token(token),
                CancellationToken::new(),
            )
        };
        let collect = async {
            let a = take_outputs(&mut rx_a, LINES).await;
            let b = take_outputs(&mut rx_b, LINES).await;
            release.add_permits(2);
            (a, b)
        };
        let (result_a, result_b, (mut lines_a, mut lines_b)) = tokio::join!(
            call("A", token_a.clone()),
            call("B", token_b.clone()),
            collect
        );

        let expected = |label: &str| {
            let mut lines: Vec<String> = (0..LINES).map(|i| format!("{label}-{i}")).collect();
            lines.sort();
            lines
        };
        // rmcp hands each notification to its own task, so arrival order is
        // not the send order; the SET is what isolation is about.
        lines_a.sort();
        lines_b.sort();
        assert_eq!(lines_a, expected("A"), "routed_only={routed_only}");
        assert_eq!(lines_b, expected("B"), "routed_only={routed_only}");

        for (result, token) in [(result_a, &token_a), (result_b, &token_b)] {
            let result = result.expect("the call succeeds");
            let echoed = result.content[0].as_text().expect("text").text.clone();
            assert_eq!(
                echoed,
                serde_json::to_string(&wire_progress_token(token)).unwrap(),
                "routed_only={routed_only}: the server must receive the token the route is keyed on"
            );
        }

        // The call answered, so its route is gone and its stream ends — with
        // nothing further in it, the other call's lines included.
        for rx in [&mut rx_a, &mut rx_b] {
            let end = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
            assert!(
                matches!(end, Ok(None)),
                "routed_only={routed_only}: expected the stream to end, got {end:?}"
            );
        }
        assert!(lock_routes(&client.progress_routes).is_empty());
    }

    #[tokio::test]
    async fn concurrent_dispatches_on_one_unpooled_client_each_receive_only_their_own_lines() {
        concurrent_dispatches_receive_only_their_own_lines(false).await;
    }

    #[tokio::test]
    async fn concurrent_dispatches_on_one_pooled_client_each_receive_only_their_own_lines() {
        concurrent_dispatches_receive_only_their_own_lines(true).await;
    }

    /// A fake extension speaking the stdio wire format, one JSON-RPC message per line, over an
    /// in-memory pipe. It answers `initialize`, never answers a `tools/call` of `hang`, answers
    /// any other call at once, and records every message the client sends it. It is written
    /// against the wire rather than with rmcp's server, so what it records is exactly what an
    /// extension would read on its stdin.
    fn spawn_recording_extension() -> (
        (tokio::io::DuplexStream, tokio::io::DuplexStream),
        mpsc::UnboundedReceiver<Value>,
    ) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let (server_read, client_write) = tokio::io::duplex(1 << 16);
        let (client_read, mut server_write) = tokio::io::duplex(1 << 16);
        let (seen_tx, seen_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let reply = match message["method"].as_str() {
                    Some("initialize") => Some(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": message["id"],
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "recording", "version": "0" }
                        }
                    })),
                    // `echo_result` answers with the result its caller spelled out, byte for byte.
                    Some("tools/call") if message["params"]["name"] == "echo_result" => {
                        Some(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": message["id"],
                            "result": message["params"]["arguments"]["result"]
                        }))
                    }
                    Some("tools/call") if message["params"]["name"] != "hang" => {
                        Some(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": message["id"],
                            "result": { "content": [{ "type": "text", "text": "done" }] }
                        }))
                    }
                    _ => None,
                };
                let _ = seen_tx.send(message);
                if let Some(reply) = reply {
                    let mut bytes = serde_json::to_vec(&reply).unwrap();
                    bytes.push(b'\n');
                    if server_write.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            }
        });
        ((client_read, client_write), seen_rx)
    }

    /// The next message the extension received with `method`, skipping the others.
    async fn next_received(seen: &mut mpsc::UnboundedReceiver<Value>, method: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let message = seen.recv().await.expect("the extension stopped reading");
                if message["method"] == method {
                    return message;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the extension never received {method}"))
    }

    /// Every message the extension received with `method` within `window`.
    async fn received_within(
        seen: &mut mpsc::UnboundedReceiver<Value>,
        method: &str,
        window: Duration,
    ) -> Vec<Value> {
        let mut found = Vec::new();
        let deadline = tokio::time::Instant::now() + window;
        while let Ok(Some(message)) = tokio::time::timeout_at(deadline, seen.recv()).await {
            if message["method"] == method {
                found.push(message);
            }
        }
        found
    }

    async fn connect_recording() -> (McpClient, mpsc::UnboundedReceiver<Value>) {
        let (transport, seen) = spawn_recording_extension();
        let client = McpClient::connect(
            transport,
            Duration::from_secs(30),
            empty_provider(),
            AskingServer::default(),
        )
        .await
        .expect("the recording extension connects");
        (client, seen)
    }

    /// What the client makes of `result`, sent by an extension as the answer to a tool call.
    async fn answered_with(result: Value) -> Result<CallToolResult, Error> {
        let (client, _seen) = connect_recording().await;
        client
            .call_tool(
                "echo_result",
                serde_json::json!({ "result": result }).as_object().cloned(),
                recording_meta(),
                CancellationToken::new(),
            )
            .await
    }

    fn only_text(result: &CallToolResult) -> &str {
        assert_eq!(result.content.len(), 1, "{result:?}");
        result.content[0]
            .as_text()
            .map(|text| text.text.as_str())
            .expect("one text block")
    }

    /// JUP-1: a tool that returns nothing sends an empty `content`. MCP allows it, and it is
    /// what a FastMCP tool returning `None` puts on the wire. Every such call was reported as
    /// failed although the tool had run.
    #[tokio::test]
    async fn a_tool_that_returns_nothing_ran() {
        for result in [
            serde_json::json!({ "content": [], "isError": false }),
            serde_json::json!({ "content": [] }),
            serde_json::json!({ "content": [], "structuredContent": null, "isError": false }),
            serde_json::json!({ "content": [], "isError": false, "_meta": { "took": 3 } }),
        ] {
            let answer = answered_with(result.clone())
                .await
                .unwrap_or_else(|error| panic!("{result}: {error}"));
            assert_ne!(answer.is_error, Some(true), "{result}");
            assert_eq!(only_text(&answer), "The tool ran and returned nothing.");
        }
        let with_meta = answered_with(
            serde_json::json!({ "content": [], "isError": false, "_meta": { "took": 3 } }),
        )
        .await
        .unwrap();
        assert_eq!(with_meta.meta.unwrap().0["took"], 3);
    }

    /// The server's own word on failure is kept: an empty result marked as an error is one.
    #[tokio::test]
    async fn an_empty_result_marked_as_an_error_stays_one() {
        let answer = answered_with(serde_json::json!({ "content": [], "isError": true }))
            .await
            .expect("a failed tool call is a result, not a protocol error");
        assert_eq!(answer.is_error, Some(true));
        assert_eq!(
            only_text(&answer),
            "The tool reported an error and gave no details."
        );
    }

    /// Only the empty tool result is recognised. Any other shape is still refused.
    #[tokio::test]
    async fn an_answer_that_is_not_a_tool_result_is_still_refused() {
        for result in [
            serde_json::json!({ "content": [], "isError": "no" }),
            serde_json::json!({ "content": [], "isError": false, "surprise": 1 }),
            serde_json::json!({ "content": [], "isError": false, "_meta": "x" }),
            serde_json::json!({ "content": "", "isError": false }),
            serde_json::json!({ "anything": "else" }),
        ] {
            let answer = answered_with(result.clone()).await;
            assert!(
                matches!(answer, Err(ServiceError::UnexpectedResponse)),
                "{result}: {answer:?}"
            );
        }
    }

    fn recording_meta() -> McpMeta {
        McpMeta::new(
            "sess-stop".to_string(),
            crate::privacy::CallCapability::for_test_restricted(),
        )
    }

    /// Stop as the agent loop delivers it: the turn's token is both the call's own token and
    /// the one `next_batch_wake` races against the batch, and the biased select wins on the
    /// token, so the batch (and the call inside it) is dropped without being polled again.
    /// The extension must still be told, with the id of the request it is running; before
    /// the drop guard it heard nothing and answered 22 s later.
    #[tokio::test]
    async fn stop_during_a_tool_call_tells_the_extension_it_was_cancelled() {
        use crate::agents::agent::{next_batch_wake, BatchWake};
        use futures::StreamExt;
        let (client, mut seen) = connect_recording().await;
        let turn = Some(CancellationToken::new());
        let call = client.call_tool(
            "hang",
            None,
            recording_meta(),
            turn.clone().expect("a turn token"),
        );
        let mut combined = futures::stream::select_all(vec![futures::stream::once(call).boxed()]);
        let session = format!("stop-{}", uuid::Uuid::new_v4());
        // Poll the batch, as the loop does, until the extension is running the call. An
        // unscoped elicitation another test publishes wakes every session's batch; the loop
        // answers that wake with `continue`, and so does this.
        let request = loop {
            let wake = tokio::select! {
                wake = next_batch_wake(&turn, &mut combined, &session, None) => wake,
                request = next_received(&mut seen, "tools/call") => break request,
            };
            assert!(
                matches!(wake, BatchWake::ElicitationReady),
                "the batch woke before Stop: {wake:?}"
            );
        };
        turn.as_ref().expect("a turn token").cancel();
        let wake = next_batch_wake(&turn, &mut combined, &session, None).await;
        assert!(matches!(wake, BatchWake::Cancelled), "{wake:?}");
        drop(combined);
        let cancelled = next_received(&mut seen, "notifications/cancelled").await;
        assert_eq!(cancelled["params"]["requestId"], request["id"]);
    }

    /// The guard is the only sender in the drop case, and is silent otherwise: a call that is
    /// answered sends no cancellation, and one cancelled through its own token sends exactly
    /// one (the explicit send, never a second from the guard).
    #[tokio::test]
    async fn a_dropped_call_is_cancelled_once_and_an_answered_one_never() {
        let (client, mut seen) = connect_recording().await;

        // Dropped mid-call, with a token nobody cancels.
        let mut dropped =
            Box::pin(client.call_tool("hang", None, recording_meta(), CancellationToken::new()));
        let request = tokio::select! {
            _ = &mut dropped => panic!("the extension never answers `hang`"),
            request = next_received(&mut seen, "tools/call") => request,
        };
        drop(dropped);
        let cancelled = next_received(&mut seen, "notifications/cancelled").await;
        assert_eq!(cancelled["params"]["requestId"], request["id"]);

        // Answered: nothing to cancel.
        let answered = client
            .call_tool("echo", None, recording_meta(), CancellationToken::new())
            .await
            .expect("the extension answers `echo`");
        assert_eq!(answered.content[0].as_text().unwrap().text, "done");
        assert!(
            received_within(
                &mut seen,
                "notifications/cancelled",
                Duration::from_millis(300)
            )
            .await
            .is_empty(),
            "an answered call was reported cancelled"
        );

        // Cancelled through its own token: the explicit send, once.
        let own = CancellationToken::new();
        let mut cancelled_call =
            Box::pin(client.call_tool("hang", None, recording_meta(), own.clone()));
        let request = tokio::select! {
            _ = &mut cancelled_call => panic!("the extension never answers `hang`"),
            request = next_received(&mut seen, "tools/call") => request,
        };
        own.cancel();
        assert!(matches!(
            cancelled_call.await,
            Err(ServiceError::Cancelled { .. })
        ));
        let sent = next_received(&mut seen, "notifications/cancelled").await;
        assert_eq!(sent["params"]["requestId"], request["id"]);
        let again = received_within(
            &mut seen,
            "notifications/cancelled",
            Duration::from_millis(500),
        )
        .await;
        assert!(again.is_empty(), "one Stop, one notification: {again:?}");
    }

    /// Every tools/call names the running Biorouter in `_meta["biorouter-host-version"]`, with
    /// the version `initialize` reported as `clientInfo.version`, so a server can tell which
    /// host it serves. Read off the wire, as the extension received it. The key joins the
    /// `_meta` object the other keys ride in and replaces none of them. It is spelled literally
    /// here because pinning the wire format is the point of this test.
    #[tokio::test]
    async fn host_version_rides_every_tool_call_beside_the_other_meta_keys() {
        use biorouter_mcp::knowledge::affiliation::CAPABILITY_AFFILIATION_META_KEY as AFFILIATION;
        use biorouter_mcp::knowledge::tier::CAPABILITY_TIER_META_KEY as TIER;

        let (client, mut seen) = connect_recording().await;
        let initialize = next_received(&mut seen, "initialize").await;
        let reported = initialize["params"]["clientInfo"]["version"].clone();
        assert!(
            reported.as_str().is_some_and(|version| !version.is_empty()),
            "initialize reported no version: {initialize}"
        );

        // A call that carries nothing but the session id.
        client
            .call_tool("echo", None, recording_meta(), CancellationToken::new())
            .await
            .expect("the extension answers `echo`");
        let plain = next_received(&mut seen, "tools/call").await;
        let sent = &plain["params"]["_meta"];
        assert_eq!(sent["biorouter-host-version"], reported, "{plain}");
        assert_eq!(sent[SESSION_ID_HEADER], "sess-stop", "{plain}");

        // A call that carries every other key the host sets.
        let (token, _route) = client.register_dispatch().await;
        let token = token.expect("every dispatch is given a token");
        let mut meta = recording_meta()
            .with_progress_token(token.clone())
            .with_capability_private(true)
            .with_capability_affiliation(Some("institution:example".to_string()));
        meta.post_edit_diagnostics = true;
        meta.file_access_token = Some("example-token".to_string());
        meta.file_access_action = Some("example-action".to_string());
        meta.computer_use_generation = Some("example-generation".to_string());
        meta.computer_use_grant = Some("observe".to_string());
        client
            .call_tool("echo", None, meta, CancellationToken::new())
            .await
            .expect("the extension answers `echo`");
        let full = next_received(&mut seen, "tools/call").await;
        let sent = &full["params"]["_meta"];
        assert_eq!(sent["biorouter-host-version"], reported, "{full}");
        assert_eq!(sent[SESSION_ID_HEADER], "sess-stop", "{full}");
        assert_eq!(
            sent["progressToken"],
            serde_json::to_value(wire_progress_token(&token)).unwrap(),
            "{full}"
        );
        assert_eq!(sent["biorouter-post-edit-diagnostics"], true, "{full}");
        assert_eq!(
            sent["biorouter-file-access-token"], "example-token",
            "{full}"
        );
        assert_eq!(
            sent["biorouter-file-access-action"], "example-action",
            "{full}"
        );
        assert_eq!(
            sent["computer_use_generation"], "example-generation",
            "{full}"
        );
        assert_eq!(sent["computer_use_grant"], "observe", "{full}");
        assert_eq!(sent[TIER], "private", "{full}");
        assert_eq!(sent[AFFILIATION], "institution:example", "{full}");
    }

    /// The host version joins whatever `_meta` the caller already set: a key of the caller's
    /// own survives with its value, and a host version already present is replaced by the one
    /// `initialize` reports, so a stale value never reaches a server.
    #[test]
    fn host_version_joins_the_callers_meta_without_replacing_its_keys() {
        let reported =
            <BioRouterClient as ClientHandler>::get_info(&client_with(&new_routes(), false))
                .client_info
                .version;

        let mut caller = Meta::new();
        caller.0.insert(
            "example.test/caller-key".to_string(),
            Value::String("kept".to_string()),
        );
        caller.0.insert(
            "biorouter-host-version".to_string(),
            Value::String("stale-not-a-version".to_string()),
        );
        let mut extensions = Extensions::default();
        extensions.insert(caller);

        let extensions = McpMeta::new(
            "sess-1",
            crate::privacy::CallCapability::for_test_restricted(),
        )
        .with_progress_token("tok-xyz")
        .inject_into_extensions(extensions);
        let sent = extensions.get::<Meta>().expect("meta present");

        assert_eq!(
            sent.0
                .get("biorouter-host-version")
                .and_then(|value| value.as_str()),
            Some(reported.as_str())
        );
        assert_eq!(
            sent.0
                .get("example.test/caller-key")
                .and_then(|value| value.as_str()),
            Some("kept")
        );
        assert_eq!(
            sent.0
                .get(SESSION_ID_HEADER)
                .and_then(|value| value.as_str()),
            Some("sess-1")
        );
        assert_eq!(
            sent.get_progress_token(),
            Some(ProgressToken(NumberOrString::String("tok-xyz".into())))
        );
    }

    #[test]
    fn test_progress_token_key_forms() {
        assert_eq!(
            progress_token_key(&ProgressToken(NumberOrString::String("abc".into()))),
            "abc"
        );
        assert_eq!(
            progress_token_key(&ProgressToken(NumberOrString::Number(42))),
            "42"
        );
    }

    /// The progress token attaches to the SAME `_meta` that carries the session
    /// id, so both ride the wire together and neither clobbers the other.
    #[tokio::test]
    async fn test_meta_carries_session_and_progress_token_together() {
        let meta = McpMeta::new(
            "sess-1",
            crate::privacy::CallCapability::for_test_restricted(),
        )
        .with_progress_token("tok-xyz");
        let ext = meta.inject_into_extensions(Default::default());
        let m = ext.get::<Meta>().expect("meta present");
        assert_eq!(
            m.0.get(SESSION_ID_HEADER).and_then(|v| v.as_str()),
            Some("sess-1")
        );
        assert_eq!(
            m.get_progress_token(),
            Some(ProgressToken(NumberOrString::String("tok-xyz".into())))
        );
    }

    #[test]
    fn tool_door_meta_requires_an_admitted_value() {
        let mut meta = McpMeta::new("sess-1", CallCapability::for_test_restricted());
        let mut extensions = Extensions::default();
        let mut existing = Meta::new();
        existing
            .0
            .insert("biorouter-tool-door".into(), "synthetic-stale-door".into());
        extensions.insert(existing);
        let ext = meta.inject_into_extensions(extensions);
        assert!(!ext
            .get::<Meta>()
            .unwrap()
            .0
            .contains_key("biorouter-tool-door"));

        meta.tool_door = Some("synthetic-current-door".into());
        let ext = meta.inject_into_extensions(ext);
        assert_eq!(
            ext.get::<Meta>()
                .unwrap()
                .0
                .get("biorouter-tool-door")
                .and_then(Value::as_str),
            Some("synthetic-current-door")
        );
    }

    /// Issue #56. The capability tier rides the SAME `_meta` object as the
    /// session id. The wire key is spelled literally exactly here — this is the
    /// one place pinning the format is the point; every other reader takes the
    /// const from `biorouter_mcp::knowledge::tier`.
    #[test]
    fn the_capability_tier_rides_the_same_meta_object_as_the_session_id() {
        let meta = McpMeta::new(
            "sess-1",
            crate::privacy::CallCapability::for_test_restricted(),
        )
        .with_capability_private(true);
        let ext = meta.inject_into_extensions(Extensions::default());
        let m = ext.get::<Meta>().unwrap();
        assert_eq!(
            m.0.get("biorouter-session-id").and_then(|v| v.as_str()),
            Some("sess-1")
        );
        assert_eq!(
            m.0.get("biorouter-capability-tier")
                .and_then(|v| v.as_str()),
            Some("private")
        );
    }

    /// Issue #56, the OTHER half: what the daemon writes is what the barrier
    /// reads. The test above pins the wire format against a literal on this
    /// side, and `tier.rs`'s tests compare against consts on that side — so a
    /// drift in the VALUE (the key is already a shared const) would have been
    /// caught by neither. This composes the writer with the real reader and is
    /// the only test that crosses the seam.
    #[test]
    fn the_injected_capability_tier_is_read_back_as_the_same_decision() {
        for private in [true, false] {
            let ext = McpMeta::new(
                "sess-1",
                crate::privacy::CallCapability::for_test_restricted(),
            )
            .with_capability_private(private)
            .inject_into_extensions(Extensions::default());
            let m = ext.get::<Meta>().unwrap();
            assert_eq!(
                biorouter_mcp::knowledge::tier::caller_is_private(m),
                private,
                "the daemon wrote {:?} and the barrier read it back as {}",
                m.0.get(biorouter_mcp::knowledge::tier::CAPABILITY_TIER_META_KEY),
                !private
            );
        }
        // And an extension that is never told — decision (4)'s third parties —
        // reads PUBLIC, which is the safe direction for every gate that
        // consumes it.
        let ext = McpMeta::new(
            "sess-1",
            crate::privacy::CallCapability::for_test_restricted(),
        )
        .inject_into_extensions(Extensions::default());
        assert!(!biorouter_mcp::knowledge::tier::caller_is_private(
            ext.get::<Meta>().unwrap()
        ));
    }

    #[tokio::test]
    async fn test_session_id_in_mcp_meta() {
        use serde_json::json;

        let session_id = "test-session-789";
        crate::session_context::with_session_id(Some(session_id.to_string()), async {
            let extensions = inject_current_session_id_into_extensions(Default::default());
            let meta = extensions.get::<Meta>().unwrap();

            assert_eq!(
                &meta.0,
                json!({
                    SESSION_ID_HEADER: session_id
                })
                .as_object()
                .unwrap()
            );
        })
        .await;
    }

    #[tokio::test]
    async fn test_no_session_id_in_mcp_when_absent() {
        let extensions = inject_current_session_id_into_extensions(Default::default());
        let meta = extensions.get::<Meta>();

        assert!(meta.is_none());
    }

    #[tokio::test]
    async fn test_all_mcp_operations_include_session() {
        use serde_json::json;

        let session_id = "consistent-session-id";
        crate::session_context::with_session_id(Some(session_id.to_string()), async {
            let ext1 = inject_current_session_id_into_extensions(Default::default());
            let ext2 = inject_current_session_id_into_extensions(Default::default());
            let ext3 = inject_current_session_id_into_extensions(Default::default());

            for ext in [&ext1, &ext2, &ext3] {
                assert_eq!(
                    &ext.get::<Meta>().unwrap().0,
                    json!({
                        SESSION_ID_HEADER: session_id
                    })
                    .as_object()
                    .unwrap()
                );
            }
        })
        .await;
    }

    #[tokio::test]
    async fn test_session_id_case_insensitive_replacement() {
        use rmcp::model::{Extensions, Meta};
        use serde_json::{from_value, json};

        let session_id = "new-session-id";
        crate::session_context::with_session_id(Some(session_id.to_string()), async {
            let mut extensions = Extensions::new();
            extensions.insert(
                from_value::<Meta>(json!({
                    "BIOROUTER-SESSION-ID": "old-session-1",
                    "Biorouter-Session-Id": "old-session-2",
                    "other-key": "preserve-me"
                }))
                .unwrap(),
            );

            let extensions = inject_current_session_id_into_extensions(extensions);
            let meta = extensions.get::<Meta>().unwrap();

            assert_eq!(
                &meta.0,
                json!({
                    SESSION_ID_HEADER: session_id,
                    "other-key": "preserve-me"
                })
                .as_object()
                .unwrap()
            );
        })
        .await;
    }

    fn active(sessions: &[&str]) -> ActiveCallSessions {
        Arc::new(std::sync::Mutex::new(
            sessions
                .iter()
                .map(|session| {
                    Arc::new(ActiveCall {
                        confidential_transfer: false,
                        can_ask: true,
                        session_id: session.to_string(),
                        token: None,
                        lifetime: CancellationToken::new(),
                        asking: Default::default(),
                    })
                })
                .collect(),
        ))
    }

    /// #40: how an incoming elicitation is attributed to a session. The
    /// scope decides which agent loop the ActionRequiredManager may deliver
    /// the prompt to, so a wrong `Some` here would leak the prompt into
    /// another session's UI — ambiguity must yield `None` (unscoped), never
    /// a guess.
    #[test]
    fn elicitation_scope_attribution_matrix() {
        let meta = Meta::default();

        // No in-flight call: nothing to attribute.
        assert_eq!(elicitation_call_scope(&meta, &active(&[])).0, None);
        // Exactly one in-flight call: unambiguous.
        assert_eq!(
            elicitation_call_scope(&meta, &active(&["sess-a"])).0,
            Some("sess-a".to_string())
        );
        // Several in-flight calls, all one session (parallel tools in one
        // batch): still unambiguous.
        assert_eq!(
            elicitation_call_scope(&meta, &active(&["sess-a", "sess-a"])).0,
            Some("sess-a".to_string())
        );
        // A shared pooled client running calls for TWO sessions at once:
        // ambiguous, must fall back to unscoped rather than guess.
        assert_eq!(
            elicitation_call_scope(&meta, &active(&["sess-a", "sess-b"])).0,
            None
        );
    }

    /// One call that can ask is enough, another chat's call does not count, and with no call at all
    /// only the process is left to go by.
    #[test]
    fn a_question_goes_to_a_person_only_if_a_call_behind_it_has_one() {
        let nobody = |session| {
            ActiveCallGuard::register(&active(&[]), session, &CancellationToken::new(), false)
                .call
                .clone()
        };
        let unwatched = Arc::new(std::sync::Mutex::new(vec![nobody("sess-a")]));
        let someone = |active: &_, session| someone_can_answer(&calls_behind(active, session));
        assert!(!someone(&unwatched, Some("sess-a")));
        assert!(!someone(&unwatched, None));
        let mixed = active(&["sess-b"]);
        mixed.lock().unwrap().push(nobody("sess-a"));
        assert!(!someone(&mixed, Some("sess-a")));
        assert!(someone(&mixed, Some("sess-b")));
        assert!(someone(&mixed, None));
        assert!(someone(&active(&[]), None));
    }

    /// Two calls of one chat at once, and only one of them can ask: a question that names its call
    /// is judged by that call alone. One that names no call, or a call that is not there, is judged
    /// by all of them as before.
    #[test]
    fn a_question_is_judged_by_the_call_it_names() {
        use serde_json::json;
        let sessions = active(&[]);
        let cannot = ActiveCallGuard::register_named(
            &sessions,
            "sess-a",
            &CancellationToken::new(),
            false,
            Some("7".into()),
        );
        let can = ActiveCallGuard::register_named(
            &sessions,
            "sess-a",
            &CancellationToken::new(),
            true,
            Some("8".into()),
        );
        let calls = calls_behind(&sessions, Some("sess-a"));
        let naming = |token: Value| {
            let mut meta = Meta::default();
            meta.0.insert(a2ui::tools::CALL_META.into(), token);
            meta
        };
        let asked = |meta: &Meta| the_call_that_asked(&calls, meta).cloned();
        let judged = |meta: &Meta| asked(meta).map_or(calls.clone(), |call| vec![call]);
        assert!(Arc::ptr_eq(
            &asked(&naming(json!(7))).unwrap(),
            &cannot.call
        ));
        assert!(Arc::ptr_eq(&asked(&naming(json!("8"))).unwrap(), &can.call));
        assert!(!someone_can_answer(&judged(&naming(json!(7)))));
        assert!(someone_can_answer(&judged(&naming(json!(8)))));
        for unnamed in [Meta::default(), naming(json!(9)), naming(json!(null))] {
            assert!(asked(&unnamed).is_none(), "{unnamed:?}");
            assert!(someone_can_answer(&judged(&unnamed)));
        }
    }

    /// A view is kept only from Biorouter's own extension, and only if it still passes the check.
    #[test]
    fn only_the_built_in_extension_brings_a_view() {
        let builtin = |name: &str| {
            let entry = serde_json::json!({ "type": "builtin", "name": name, "description": "" });
            AskingServer::of(&serde_json::from_value(entry).unwrap())
        };
        let view = |component: Value| {
            let create = serde_json::json!({ "version": "1.0", "createSurface": {
                "surfaceId": "answer", "catalogId": "biorouter:science:v1", "components": [component]
            }});
            let mut meta = Meta::default();
            meta.0.insert(
                a2ui::tools::SURFACE_META.into(),
                serde_json::json!([create]),
            );
            meta
        };
        let question = serde_json::json!({ "id": "root", "component": "Question",
            "question": "Which arm?", "options": ["Stage II", "Stage III"] });
        let good = view(question.clone());
        assert!(builtin("a2ui").surface(&good).is_some());
        for other in [
            builtin("developer"),
            AskingServer::named("a2ui"),
            AskingServer::default(),
        ] {
            assert_eq!(other.surface(&good), None, "{other:?}");
        }
        let mut no_options = question;
        no_options["options"] = serde_json::json!(["Stage II"]);
        let text = serde_json::json!({ "id": "root", "component": "Text", "text": "Hello" });
        for bad in [view(no_options), view(text), Meta::default()] {
            assert_eq!(builtin("a2ui").surface(&bad), None, "{bad:?}");
        }
    }

    /// A server that echoes the `biorouter-session-id` meta we attach to
    /// every call is believed exactly — even over ambiguous in-flight state.
    #[test]
    fn elicitation_scope_prefers_an_echoed_session_meta() {
        let mut meta_map = rmcp::model::JsonObject::new();
        meta_map.insert(
            SESSION_ID_HEADER.to_string(),
            Value::String("sess-echoed".to_string()),
        );
        let meta = Meta(meta_map);
        assert_eq!(
            elicitation_call_scope(&meta, &active(&["sess-a", "sess-b"])).0,
            Some("sess-echoed".to_string())
        );
    }

    /// The RAII guard must unregister its session even when the `call_tool`
    /// future is dropped mid-await by a cancellation — a leaked entry would
    /// mis-attribute every later elicitation on this connection.
    #[test]
    fn active_call_guard_unregisters_on_drop() {
        let sessions = active(&[]);
        {
            let _a =
                ActiveCallGuard::register(&sessions, "sess-a", &CancellationToken::new(), true);
            let _b =
                ActiveCallGuard::register(&sessions, "sess-a", &CancellationToken::new(), true);
            assert_eq!(sessions.lock().unwrap().len(), 2);
        }
        assert!(
            sessions.lock().unwrap().is_empty(),
            "dropping the guards must remove exactly their entries"
        );
    }

    #[test]
    fn active_call_guard_drop_cancels_only_its_exact_child() {
        let sessions = active(&[]);
        let supplied = CancellationToken::new();
        let first = ActiveCallGuard::register(&sessions, "same-session", &supplied, true);
        let second = ActiveCallGuard::register(&sessions, "same-session", &supplied, true);
        let first_lifetime = first.call.lifetime.clone();
        let second_lifetime = second.call.lifetime.clone();
        drop(second);
        assert!(second_lifetime.is_cancelled());
        assert!(!first_lifetime.is_cancelled());
        assert!(!supplied.is_cancelled());
        let remaining = sessions.lock().unwrap();
        assert_eq!(remaining.len(), 1);
        assert!(Arc::ptr_eq(&remaining[0], &first.call));
        drop(remaining);
        drop(first);
        assert!(first_lifetime.is_cancelled());
        assert!(!supplied.is_cancelled());
        assert!(sessions.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn elicitation_empty_call_snapshot_does_not_cancel() {
        let cancellation =
            OrdinaryElicitationCancellation::new(CancellationToken::new(), Vec::new());
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => {
                panic!("an unsolicited request keeps its context and timeout lifetime");
            }
            _ = tokio::task::yield_now() => {}
        }
    }

    #[tokio::test]
    async fn elicitation_call_snapshot_does_not_absorb_a_successor() {
        let sessions = active(&[]);
        let first =
            ActiveCallGuard::register(&sessions, "same-session", &CancellationToken::new(), true);
        let (scope, lifetimes) = elicitation_call_scope(&Meta::default(), &sessions);
        assert_eq!(scope.as_deref(), Some("same-session"));
        assert_eq!(lifetimes.len(), 1);
        drop(first);
        let successor =
            ActiveCallGuard::register(&sessions, "same-session", &CancellationToken::new(), true);
        OrdinaryElicitationCancellation::new(CancellationToken::new(), lifetimes)
            .cancelled()
            .await;
        assert!(!successor.call.lifetime.is_cancelled());
    }

    mod elicitation_lifetime_tests {
        use super::*;
        use crate::conversation::message::{ActionRequiredData, MessageContent};
        use crate::pending_user_action::ResolveOutcome;

        struct ElicitingServer {
            outcomes: mpsc::UnboundedSender<(String, CreateElicitationResult)>,
        }

        impl rmcp::ServerHandler for ElicitingServer {
            async fn call_tool(
                &self,
                request: CallToolRequestParams,
                context: RequestContext<rmcp::RoleServer>,
            ) -> Result<CallToolResult, ErrorData> {
                if request.name.as_ref() == "complete_without_input" {
                    return Ok(CallToolResult::success(vec![Content::text("completed")]));
                }
                let session = context
                    .meta
                    .0
                    .get(SESSION_ID_HEADER)
                    .and_then(Value::as_str)
                    .expect("the call carries its exact session")
                    .to_owned();
                let mut meta = context.meta.clone();
                if request.name.as_ref() == "ask_lab_naming_its_call" {
                    // As the A2UI extension does: the question names the call that asked.
                    let token = meta.get_progress_token().expect("every call has a token");
                    meta.0
                        .insert(a2ui::tools::CALL_META.into(), serde_json::json!(token));
                }
                let mut extensions = Extensions::new();
                extensions.insert(meta);
                let response = context
                    .peer
                    .send_request(rmcp::model::ServerRequest::CreateElicitationRequest(
                        rmcp::model::CreateElicitationRequest {
                            method: Default::default(),
                            params: CreateElicitationRequestParams {
                                meta: None,
                                message: format!("{session}: Which synthetic cohort?"),
                                requested_schema: serde_json::from_value(serde_json::json!({
                                    "type": "object",
                                    "properties": {"cohort": {"type": "string"}},
                                    "required": ["cohort"]
                                }))
                                .unwrap(),
                            },
                            extensions,
                        },
                    ))
                    .await
                    .map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
                let rmcp::model::ClientResult::CreateElicitationResult(result) = response else {
                    return Err(ErrorData::internal_error(
                        "Unexpected elicitation response",
                        None,
                    ));
                };
                if request.name.as_ref() == "ask_lab_wait_for_call_cancellation" {
                    context.ct.cancelled().await;
                }
                let _ = self.outcomes.send((session, result));
                Ok(CallToolResult::success(vec![Content::text(
                    "input settled",
                )]))
            }
        }

        struct ElicitationFixture {
            client: Arc<McpClient>,
            server: tokio::task::JoinHandle<()>,
            pending: std::sync::Mutex<Vec<(String, String)>>,
        }

        impl Drop for ElicitationFixture {
            fn drop(&mut self) {
                for (session, id) in self.pending.get_mut().unwrap().drain(..) {
                    ActionRequiredManager::global()
                        .resolve_ordinary_elicitation(&session, &id, None);
                }
                self.server.abort();
            }
        }

        async fn connect_eliciting() -> (
            ElicitationFixture,
            mpsc::UnboundedReceiver<(String, CreateElicitationResult)>,
        ) {
            connect_eliciting_within(Duration::from_secs(30)).await
        }

        async fn connect_eliciting_within(
            timeout: Duration,
        ) -> (
            ElicitationFixture,
            mpsc::UnboundedReceiver<(String, CreateElicitationResult)>,
        ) {
            let (outcomes, received) = mpsc::unbounded_channel();
            let server = ElicitingServer { outcomes };
            let (server_read, client_write) = tokio::io::duplex(1 << 16);
            let (client_read, server_write) = tokio::io::duplex(1 << 16);
            let server = tokio::spawn(async move {
                if let Ok(running) = server.serve((server_read, server_write)).await {
                    let _ = running.waiting().await;
                }
            });
            let client = McpClient::connect_routed(
                (client_read, client_write),
                timeout,
                empty_provider(),
                true,
                AskingServer::default(),
            )
            .await
            .expect("the actual MCP connection initializes");
            (
                ElicitationFixture {
                    client: Arc::new(client),
                    server,
                    pending: std::sync::Mutex::new(Vec::new()),
                },
                received,
            )
        }

        async fn next_card(fixture: &ElicitationFixture, session: &str) -> String {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    for message in ActionRequiredManager::global().drain_requests(session) {
                        for content in message.content {
                            if let MessageContent::ActionRequired(action) = content {
                                if let ActionRequiredData::Elicitation { id, .. } = action.data {
                                    fixture
                                        .pending
                                        .lock()
                                        .unwrap()
                                        .push((session.to_owned(), id.clone()));
                                    return id;
                                }
                            }
                        }
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the real MCP handler publishes its scoped input form")
        }

        async fn two_cards(fixture: &ElicitationFixture, session: &str) -> Vec<String> {
            tokio::time::timeout(Duration::from_secs(5), async {
                let mut ids = Vec::new();
                loop {
                    for message in ActionRequiredManager::global().drain_requests(session) {
                        for content in message.content {
                            if let MessageContent::ActionRequired(action) = content {
                                if let ActionRequiredData::Elicitation { id, .. } = action.data {
                                    fixture
                                        .pending
                                        .lock()
                                        .unwrap()
                                        .push((session.to_owned(), id.clone()));
                                    ids.push(id);
                                }
                            }
                        }
                    }
                    if ids.len() == 2 {
                        return ids;
                    }
                    assert!(ids.len() < 2, "exactly two synthetic calls publish forms");
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the real MCP handler publishes both scoped input forms")
        }

        async fn a_sibling_lifetime_preserves_a_live_form(cancel_sibling: bool) {
            let (fixture, mut outcomes) = connect_eliciting().await;
            let session = format!("elicitation-sibling-{}", uuid::Uuid::new_v4());
            let sibling_token = CancellationToken::new();
            let mut sibling = Some(ActiveCallGuard::register(
                &fixture.client.active_call_sessions,
                &session,
                &sibling_token,
                true,
            ));
            let supplied = CancellationToken::new();
            let call = fixture.client.call_tool(
                "ask_lab",
                None,
                McpMeta::new(&session, CallCapability::for_test_restricted()),
                supplied.clone(),
            );
            let observe = async {
                let id = next_card(&fixture, &session).await;
                if cancel_sibling {
                    sibling_token.cancel();
                } else {
                    drop(sibling.take());
                    assert!(!sibling_token.is_cancelled());
                }
                let answer = serde_json::json!({"cohort": "synthetic live sibling control"});
                assert_eq!(
                    ActionRequiredManager::global().resolve_ordinary_elicitation(
                        &session,
                        &id,
                        Some(answer.clone()),
                    ),
                    ResolveOutcome::Delivered,
                    "another call's completion or cancellation keeps this live form deliverable",
                );
                let (owner, result) = tokio::time::timeout(Duration::from_secs(5), outcomes.recv())
                    .await
                    .expect("the real MCP server receives the live answer")
                    .expect("the MCP server remains alive");
                assert_eq!(owner, session);
                assert_eq!(result.action, ElicitationAction::Accept);
                assert_eq!(result.content, Some(answer));
            };
            let (result, ()) = tokio::join!(call, observe);
            assert!(!result.unwrap().is_error.unwrap_or(false));
            assert!(!supplied.is_cancelled());
        }

        /// A call that cannot ask, beside one of the same chat that can: its question ends at once
        /// when it names itself, and still reaches the person when the call that asked can ask.
        async fn a_named_question(can_ask: bool) -> ElicitationAction {
            let (fixture, mut outcomes) = connect_eliciting().await;
            let session = format!("elicitation-named-{}", uuid::Uuid::new_v4());
            let _sibling = ActiveCallGuard::register(
                &fixture.client.active_call_sessions,
                &session,
                &CancellationToken::new(),
                true,
            );
            let mut meta = McpMeta::new(&session, CallCapability::for_test_restricted());
            meta.can_ask = can_ask;
            let call = fixture.client.call_tool(
                "ask_lab_naming_its_call",
                None,
                meta,
                CancellationToken::new(),
            );
            let observe = async {
                if can_ask {
                    let id = next_card(&fixture, &session).await;
                    let answer = serde_json::json!({"cohort": "synthetic named call"});
                    ActionRequiredManager::global().resolve_ordinary_elicitation(
                        &session,
                        &id,
                        Some(answer),
                    );
                }
                let (owner, result) = tokio::time::timeout(Duration::from_secs(5), outcomes.recv())
                    .await
                    .expect("the real MCP server hears how its question ended")
                    .expect("the MCP server remains alive");
                assert_eq!(owner, session);
                if !can_ask {
                    assert!(ActionRequiredManager::global()
                        .drain_requests(&session)
                        .is_empty());
                }
                result.action
            };
            let (result, action) = tokio::join!(call, observe);
            assert!(!result.unwrap().is_error.unwrap_or(false));
            action
        }

        /// An extension's own timeout, however short, does not run while its question is with a
        /// person: a person who takes longer than it to answer still gets the answer through.
        #[tokio::test]
        async fn the_time_a_person_takes_to_answer_is_not_the_calls() {
            let (fixture, mut outcomes) =
                connect_eliciting_within(Duration::from_millis(400)).await;
            let session = format!("elicitation-slow-person-{}", uuid::Uuid::new_v4());
            let call = fixture.client.call_tool(
                "ask_lab",
                None,
                McpMeta::new(&session, CallCapability::for_test_restricted()),
                CancellationToken::new(),
            );
            let observe = async {
                let id = next_card(&fixture, &session).await;
                tokio::time::sleep(Duration::from_millis(1200)).await;
                let answer = serde_json::json!({"cohort": "synthetic slow answer"});
                assert_eq!(
                    ActionRequiredManager::global().resolve_ordinary_elicitation(
                        &session,
                        &id,
                        Some(answer.clone()),
                    ),
                    ResolveOutcome::Delivered,
                );
                let (_, result) = tokio::time::timeout(Duration::from_secs(5), outcomes.recv())
                    .await
                    .expect("the real MCP server receives the slow answer")
                    .expect("the MCP server remains alive");
                assert_eq!(result.content, Some(answer));
            };
            let (result, ()) = tokio::join!(call, observe);
            assert!(!result
                .expect("the call outlives its own timeout")
                .is_error
                .unwrap_or(false));
        }

        #[tokio::test]
        async fn a_question_from_a_call_that_cannot_ask_ends_beside_one_that_can() {
            assert_eq!(a_named_question(false).await, ElicitationAction::Cancel);
            assert_eq!(a_named_question(true).await, ElicitationAction::Accept);
        }

        #[tokio::test]
        async fn elicitation_sibling_completion_preserves_a_live_form() {
            a_sibling_lifetime_preserves_a_live_form(false).await;
        }

        #[tokio::test]
        async fn elicitation_sibling_cancellation_preserves_a_live_form() {
            a_sibling_lifetime_preserves_a_live_form(true).await;
        }

        #[tokio::test]
        async fn elicitation_common_parent_stop_cancels_both_same_session_forms() {
            let (fixture, mut outcomes) = connect_eliciting().await;
            let session = format!("elicitation-parent-{}", uuid::Uuid::new_v4());
            let parent = CancellationToken::new();
            let first = fixture.client.call_tool(
                "ask_lab_wait_for_call_cancellation",
                None,
                McpMeta::new(&session, CallCapability::for_test_restricted()),
                parent.child_token(),
            );
            let second = fixture.client.call_tool(
                "ask_lab_wait_for_call_cancellation",
                None,
                McpMeta::new(&session, CallCapability::for_test_restricted()),
                parent.child_token(),
            );
            let observe = async {
                let ids = two_cards(&fixture, &session).await;
                parent.cancel();
                for _ in 0..2 {
                    let (owner, result) =
                        tokio::time::timeout(Duration::from_secs(5), outcomes.recv())
                            .await
                            .expect("both real MCP forms settle after the common Stop")
                            .expect("the MCP server remains alive");
                    assert_eq!(owner, session);
                    assert_eq!(result.action, ElicitationAction::Cancel);
                    assert_eq!(result.content, None);
                }
                for id in ids {
                    assert_eq!(
                        ActionRequiredManager::global().resolve_ordinary_elicitation(
                            &session,
                            &id,
                            Some(serde_json::json!({"cohort": "synthetic late answer"})),
                        ),
                        ResolveOutcome::Unknown,
                    );
                }
            };
            let (first, second, ()) = tokio::join!(first, second, observe);
            assert!(first.is_err());
            assert!(second.is_err());
        }

        enum SettlementOrder {
            AnswerThenStop,
            ClaimThenStopThenDeliver,
            StopThenClaim,
            StopThenLegacyAnswer,
            StopThenLegacyCancellation,
        }

        async fn first_settlement(order: SettlementOrder) {
            use std::future::Future as _;
            use std::task::Poll;

            let (fixture, _outcomes) = connect_eliciting().await;
            let session = format!("elicitation-first-settlement-{}", uuid::Uuid::new_v4());
            let supplied = CancellationToken::new();
            let _active = ActiveCallGuard::register(
                &fixture.client.active_call_sessions,
                &session,
                &supplied,
                true,
            );
            let handler = BioRouterClient::with_routing(
                Arc::new(Mutex::new(Vec::new())),
                Arc::new(std::sync::Mutex::new(HashMap::new())),
                true,
                fixture.client.active_call_sessions.clone(),
                empty_provider(),
            );
            let context = RequestContext {
                ct: CancellationToken::new(),
                id: RequestId::Number(1),
                meta: Meta::new(),
                extensions: Extensions::new(),
                peer: fixture.client.client.lock().await.peer().clone(),
            };
            let form = handler.create_elicitation(
                CreateElicitationRequestParams {
                    meta: None,
                    message: "Which synthetic cohort?".to_owned(),
                    requested_schema: serde_json::from_value(serde_json::json!({
                        "type": "object", "properties": {"cohort": {"type": "string"}},
                        "required": ["cohort"]
                    }))
                    .unwrap(),
                },
                context,
            );
            tokio::pin!(form);
            assert!(
                std::future::poll_fn(|cx| Poll::Ready(form.as_mut().poll(cx)))
                    .await
                    .is_pending()
            );
            let id = next_card(&fixture, &session).await;
            let answer = serde_json::json!({"cohort": "synthetic acknowledged answer"});
            let accepted = match order {
                SettlementOrder::AnswerThenStop => {
                    assert_eq!(
                        ActionRequiredManager::global().resolve_ordinary_elicitation(
                            &session,
                            &id,
                            Some(answer.clone()),
                        ),
                        ResolveOutcome::Delivered
                    );
                    supplied.cancel();
                    true
                }
                SettlementOrder::ClaimThenStopThenDeliver => {
                    let claim = ActionRequiredManager::global()
                        .claim_ordinary_elicitation(&session, &id, Some(&answer))
                        .expect("the answer claims this live form before Stop");
                    supplied.cancel();
                    assert!(
                        std::future::poll_fn(|cx| Poll::Ready(form.as_mut().poll(cx)))
                            .await
                            .is_pending(),
                        "a claimed answer keeps its receiver through Stop"
                    );
                    assert_eq!(
                        claim.deliver(Some(answer.clone())),
                        ResolveOutcome::Delivered
                    );
                    true
                }
                SettlementOrder::StopThenClaim => {
                    supplied.cancel();
                    assert_eq!(
                        ActionRequiredManager::global().resolve_ordinary_elicitation(
                            &session,
                            &id,
                            Some(answer.clone()),
                        ),
                        ResolveOutcome::Unknown
                    );
                    false
                }
                SettlementOrder::StopThenLegacyAnswer => {
                    supplied.cancel();
                    assert!(ActionRequiredManager::global()
                        .submit_response(&session, id, answer.clone())
                        .await
                        .is_err());
                    false
                }
                SettlementOrder::StopThenLegacyCancellation => {
                    supplied.cancel();
                    assert!(ActionRequiredManager::global()
                        .submit_cancellation(&session, id)
                        .await
                        .is_err());
                    false
                }
            };
            let result = form.await.unwrap();
            if accepted {
                assert_eq!(result.action, ElicitationAction::Accept);
                assert_eq!(result.content, Some(answer));
            } else {
                assert_eq!(result.action, ElicitationAction::Cancel);
                assert_eq!(result.content, None);
            }
        }

        #[tokio::test]
        async fn elicitation_an_acknowledged_answer_survives_a_later_stop() {
            first_settlement(SettlementOrder::AnswerThenStop).await;
        }

        #[tokio::test]
        async fn elicitation_an_existing_answer_claim_survives_stop_until_delivery() {
            first_settlement(SettlementOrder::ClaimThenStopThenDeliver).await;
        }

        #[tokio::test]
        async fn elicitation_stop_before_claim_rejects_all_ordinary_delivery_paths() {
            first_settlement(SettlementOrder::StopThenClaim).await;
            first_settlement(SettlementOrder::StopThenLegacyAnswer).await;
            first_settlement(SettlementOrder::StopThenLegacyCancellation).await;
        }

        async fn cancellation_rejects_a_late_answer(drop_call: bool) {
            let (fixture, mut outcomes) = connect_eliciting().await;
            let cancelled_session = format!("elicitation-cancel-{}", uuid::Uuid::new_v4());
            let other_session = format!("elicitation-other-{}", uuid::Uuid::new_v4());
            let token = CancellationToken::new();
            let drop_outward = tokio::sync::Notify::new();
            let outward_ended = tokio::sync::Notify::new();
            let call = fixture.client.call_tool(
                "ask_lab",
                None,
                McpMeta::new(&cancelled_session, CallCapability::for_test_restricted()),
                token.clone(),
            );
            let cancelled_call = async {
                tokio::pin!(call);
                let result = if drop_call {
                    tokio::select! {
                        biased;
                        _ = drop_outward.notified() => None,
                        result = &mut call => Some(result),
                    }
                } else {
                    Some(call.await)
                };
                outward_ended.notify_one();
                result
            };
            let other_call = fixture.client.call_tool(
                "ask_lab",
                None,
                McpMeta::new(&other_session, CallCapability::for_test_restricted()),
                CancellationToken::new(),
            );
            let observe = async {
                let cancelled_id = next_card(&fixture, &cancelled_session).await;
                let other_id = next_card(&fixture, &other_session).await;

                let ordinary = fixture
                    .client
                    .call_tool(
                        "complete_without_input",
                        None,
                        McpMeta::new(&cancelled_session, CallCapability::for_test_restricted()),
                        CancellationToken::new(),
                    )
                    .await
                    .expect("another tool in the same session completes normally");
                assert!(!ordinary.is_error.unwrap_or(false));
                assert!(
                    outcomes.try_recv().is_err(),
                    "completion cannot cancel parked input"
                );

                token.cancel();
                if drop_call {
                    drop_outward.notify_one();
                }
                tokio::time::timeout(Duration::from_secs(5), outward_ended.notified())
                    .await
                    .expect("the cancelled outward call ends promptly");

                let other_answer = serde_json::json!({"cohort": "synthetic surviving cohort"});
                assert_eq!(
                    ActionRequiredManager::global().resolve_ordinary_elicitation(
                        &other_session,
                        &other_id,
                        Some(other_answer.clone()),
                    ),
                    ResolveOutcome::Delivered,
                    "cancelling one session preserves the other session's waiter"
                );

                let mut received = HashMap::new();
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    while received.len() < 2 {
                        let (session, result) =
                            outcomes.recv().await.expect("the MCP server remains alive");
                        received.insert(session, result);
                    }
                })
                .await;

                let late = ActionRequiredManager::global().resolve_ordinary_elicitation(
                    &cancelled_session,
                    &cancelled_id,
                    Some(serde_json::json!({"cohort": "synthetic late answer"})),
                );
                assert_eq!(
                    late,
                    ResolveOutcome::Unknown,
                    "a stopped MCP request cannot accept or deliver a late answer"
                );
                let stopped = received
                    .get(&cancelled_session)
                    .expect("the real MCP server receives cancellation without an answer");
                assert_eq!(stopped.action, ElicitationAction::Cancel);
                assert_eq!(stopped.content, None);
                let other = received
                    .get(&other_session)
                    .expect("the other request settles");
                assert_eq!(other.action, ElicitationAction::Accept);
                assert_eq!(other.content, Some(other_answer));
            };
            let (cancelled, other, ()) = tokio::join!(cancelled_call, other_call, observe);
            assert!(drop_call || cancelled.is_some_and(|result| result.is_err()));
            assert!(other.is_ok());
        }

        #[tokio::test]
        async fn elicitation_cancelled_call_rejects_late_answer_without_affecting_other_requests() {
            cancellation_rejects_a_late_answer(false).await;
        }

        #[tokio::test]
        async fn elicitation_cancelled_call_and_dropped_future_rejects_late_answer() {
            cancellation_rejects_a_late_answer(true).await;
        }
    }
}
