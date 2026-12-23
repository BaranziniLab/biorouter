use crate::agents::code_delta::{CodeDeltaTally, CODE_DELTA_META_KEY};
use crate::agents::extension::PlatformExtensionContext;
use crate::agents::extension_manager::get_parameter_names;
use crate::agents::mcp_client::{Error, McpClientTrait, McpMeta};
use crate::agents::operation_outcome::{OperationOutcome, OperationStatus};
use crate::agents::platform_tools;
use crate::agents::tool_errors::{
    classify_call_result, classify_error_data, InnerRefusal, ToolError, ToolErrorKind,
};
use crate::tool_monitor::job_status::{self, JobActivity};
use crate::tool_monitor::poll_pacing::{self, PacingMode};
use anyhow::Result;
use async_trait::async_trait;
use base64::Engine as _;
use biorouter_mcp::a2ui::tools::ARTIFACT_META;
use boa_engine::builtins::promise::PromiseState;
use boa_engine::context::HostHooks;
use boa_engine::module::{Module, ModuleLoader, Referrer, SyntheticModuleInitializer};
use boa_engine::object::JsObject;
use boa_engine::property::PropertyDescriptor;
use boa_engine::realm::Realm;
use boa_engine::{
    js_string, Context, JsError, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source,
};
use indoc::indoc;
use regex::Regex;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, Content, Implementation, InitializeResult, JsonObject,
    ListToolsResult, ProtocolVersion, RawContent, ResourceContents, Role, ServerCapabilities,
    Tool as McpTool, ToolAnnotations, ToolsCapability,
};
use schemars::{schema_for, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::any::Any;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

pub static EXTENSION_NAME: &str = "code_execution";

tokio::task_local! {
    static CONFIDENTIAL_PAGE: ();
}

tokio::task_local! {
    static TRANSFER_REGISTRATION: uuid::Uuid;
    static TRANSFER_ROUTE: (String, super::mcp_client::McpClientBox);
}

pub(super) fn transfer_dispatch_active() -> bool {
    TRANSFER_ROUTE.try_with(|_| ()).is_ok()
}

pub(super) fn matches_transfer_route(
    name: &str,
    client: &super::mcp_client::McpClientBox,
    registration: uuid::Uuid,
) -> bool {
    if TRANSFER_REGISTRATION
        .try_with(|id| *id != registration)
        .unwrap_or(false)
    {
        return false;
    }
    TRANSFER_ROUTE
        .try_with(|(expected, pinned)| name == expected && Arc::ptr_eq(client, pinned))
        .unwrap_or(true)
}

pub(crate) fn confidential_page_admission() -> bool {
    CONFIDENTIAL_PAGE.try_with(|_| ()).is_ok()
}

pub(crate) mod job_watch;
mod parallel;
#[cfg(test)]
mod script_failure_tests;
mod transfer;
mod wait;
mod watch;

/// End every job watch of a chat (`code_execution__watch_job`) without
/// resuming it, as when the chat is deleted. A watch also notices a deleted
/// chat on its own before its next check; this makes it immediate.
pub use watch::cancel_watches_for_session as cancel_job_watches_for_session;
/// Retire a chat's job watches whose job a status read outside the watch saw
/// end (`tool_monitor::poll_pacing::after_dispatch` calls it for every
/// dispatched status result).
pub use watch::retire_watches_seen_ending as retire_job_watches_seen_ending;
pub(crate) use watch::watch_supplier_config;
pub use watch::{restore_job_watches, restore_watch_agent, saved_watch_count, WatchAgentLoader};

const MAX_JS_SOURCE_BYTES: usize = 256 * 1024;
const MAX_JS_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_JS_TOOL_ARGUMENT_BYTES: usize = 1024 * 1024;
const MAX_JS_TOOL_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_JS_LOOP_ITERATIONS: u64 = 1_000_000;
const MAX_JS_ARRAY_BUFFER_BYTES: u64 = 32 * 1024 * 1024;
/// How deep a script may call, and how deep Boa's value stack may grow. The plot dry run
/// (`crate::figure_worker`) runs the model's figure scripts under the same two.
pub(crate) const MAX_JS_RECURSION: usize = 256;
pub(crate) const MAX_JS_STACK: usize = 4096;
const MAX_JS_TOOL_CALLS: usize = 256;
const MAX_MODULE_SEARCH_RESULTS: usize = 12;
const MAX_MODULE_SEARCH_TERMS: usize = 16;
const MAX_MODULE_SEARCH_TERM_CHARS: usize = 256;
const MAX_MODULE_SEARCH_TOKENS: usize = 32;
const MODULE_SEARCH_TOKEN_STOP_WORDS: &[&str] = &[
    "a", "an", "and", "create", "draft", "find", "for", "get", "in", "make", "maker", "of", "on",
    "or", "search", "show", "the", "to", "tool", "tools", "use", "with",
];
/// Cap on per-run sub-call telemetry records (issue #28) so a loop-heavy
/// script cannot grow the result meta without bound; calls past the cap are
/// counted, not recorded.
const MAX_TOOL_CALL_RECORDS: usize = 64;
/// Per-field byte cap for recorded sub-call args / error text.
const MAX_TOOL_CALL_RECORD_TEXT_BYTES: usize = 2048;
/// Byte cap for a recorded tool NAME — names are wire data from the script,
/// so they need a bound of their own (real prefixed names are well under it).
const MAX_TOOL_CALL_RECORD_NAME_BYTES: usize = 256;
/// How much of one completed call's answer a failed script quotes back
/// ([`CollectedArtifacts::quote`]), and how much it quotes in all. An id or a
/// file path fits; a table does not.
const MAX_QUOTED_ANSWER_BYTES: usize = 300;
const MAX_QUOTED_ANSWERS_TOTAL_BYTES: usize = 3_000;
const MAX_TODO_TASK_TITLE_BYTES: usize = 512;
const MAX_TODO_TASK_ID_BYTES: usize = 64;
const MAX_TODO_TASK_INPUT_BYTES: usize = 16 * 1024;
/// TOTAL serialized-byte budget for the whole `biorouter/tool-calls` array
/// (Codex review of #28): the record-count and per-field caps alone still let
/// 64 worst-case failure records reach ~¼ MB of meta, which persists in every
/// transcript copy of the result. Records past the budget are counted in the
/// dropped counter, not stored.
const MAX_TOOL_CALL_META_TOTAL_BYTES: usize = 64 * 1024;
pub(super) const FIRST_USE_TOOL_RECEIPTS_META_KEY: &str = "biorouter/internal-first-use-tools";
/// Result-meta key carrying the executed sub-call records for the UI.
const TOOL_CALLS_META_KEY: &str = "biorouter/tool-calls";
/// Result-meta key carrying how many sub-calls were executed but not recorded.
const TOOL_CALLS_DROPPED_META_KEY: &str = "biorouter/tool-calls-dropped";
/// How long a cancelled `execute_code` waits for its tool handler to wind down
/// before aborting it — see [`CodeExecutionClient::wind_down_tool_handler`]
/// (issue #72). Generous, because the normal case returns immediately and this
/// only bounds a pathological script.
const NESTED_CANCEL_GRACE: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_COLLECTED_ARTIFACTS: usize = 16;
const MAX_COLLECTED_ARTIFACT_BYTES: usize = 32 * 1024 * 1024;
const MAX_EMBEDDED_ARTIFACT_HTML_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENCODED_ARTIFACT_HTML_BYTES: usize = (MAX_EMBEDDED_ARTIFACT_HTML_BYTES * 4 / 3) + 4;
const MAX_BROWSER_RESOURCE_URI_BYTES: usize = 8 * 1024;
const MAX_URI_LIST_BYTES: usize = 64 * 1024;
const MAX_ENCODED_URI_LIST_BYTES: usize = (MAX_URI_LIST_BYTES * 4 / 3) + 4;
const BOA_RUNTIME_LIMIT_PANIC: &str =
    "The RuntimeLimit native error cannot be converted to an opaque type.";
static INSTALL_JS_PANIC_HOOK: Once = Once::new();

type ObservedSubCallOutcome = (
    (
        Result<String, ScriptFailure>,
        &'static str,
        Option<String>,
        Vec<TodoTaskRecord>,
        Option<OperationOutcome>,
        bool,
    ),
    StatusReading,
);

type ToolCallRequest = (
    String,
    String,
    tokio::sync::oneshot::Sender<Result<String, ScriptFailure>>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
struct ErrorProvenance {
    kind: ToolErrorKind,
    retryable: bool,
}

impl From<ToolError> for ErrorProvenance {
    fn from(error: ToolError) -> Self {
        Self {
            kind: error.kind,
            retryable: error.retryable,
        }
    }
}

#[derive(Debug, Default)]
struct ScriptFailure {
    message: String,
    provenance: Option<ErrorProvenance>,
    /// What the script had last given `record_result` when it stopped, set by
    /// [`run_js_script`] alone.
    recorded: Option<String>,
    /// Set when a tool call failed because it was refused and never ran.
    refused: Option<InnerRefusal>,
}

impl From<String> for ScriptFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

impl std::fmt::Display for ScriptFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(formatter)
    }
}

impl ScriptFailure {
    fn into_js_error(self, context: &mut Context) -> JsError {
        let object = JsNativeError::error()
            .with_message(self.message)
            .to_opaque(context);
        if let Some(provenance) = self.provenance {
            TOOL_ERROR_OBJECTS
                .with(|objects| objects.borrow_mut().push((object.clone(), provenance)));
        }
        JsError::from_opaque(object.into())
    }

    fn envelope(&self) -> Option<Value> {
        self.provenance.map(|provenance| {
            let mut error = ToolError::new(provenance.kind, self.message.clone());
            error.retryable = provenance.retryable;
            error.to_envelope()
        })
    }
}

/// Whether a dispatched name reaches one of this extension's tools that make
/// tool calls of their own, `execute_code`, `wait_for` and `watch_job`: the
/// prefixed form, or the bare one `ExtensionManager::prefixed_tool_name`
/// resolves, because models strip prefixes. The agent loop asks this to decide
/// which of its calls need a judge for the calls they make (QA finding F7), and
/// the monitors to decide whose `biorouter/tool-calls` records they may read.
/// `wait_for` and `watch_job` are here for the first reason: without the judge
/// their first status check would run unjudged (and every later check repeats
/// that admitted call).
pub(crate) fn is_execute_code_call(name: &str) -> bool {
    let bare = name
        .strip_prefix(EXTENSION_NAME)
        .and_then(|rest| rest.strip_prefix("__"))
        .unwrap_or(name);
    matches!(
        bare,
        "execute_code" | "wait_for" | "watch_job" | "start_transfer"
    )
}

/// What one dispatched sub-call's result says about a job, for `wait_for`,
/// and whether the poll pacing held it.
#[derive(Debug, Clone, Copy, Default)]
struct StatusReading {
    activity: JobActivity,
    typed_job_state: Option<wait::JobState>,
    hint_secs: Option<u64>,
    held_secs: Option<u64>,
}

/// QA finding F7: the agent's judge for one script's calls, and the grades of
/// the script's own catalogue it judges them with. See `script_call_gate`.
struct ScriptJudge {
    gate: Arc<crate::agents::script_call_gate::ScriptCallGate>,
    risks: crate::permission::tool_risk::ToolRiskRegistry,
}

/// A script's call refused before dispatch, by whichever check owed it.
struct PreDispatchRefusal {
    /// The executed-calls record's failure class.
    kind: &'static str,
    /// User-safe text for the executed-calls view; `None` shows only `kind`.
    user_note: Option<Cow<'static, str>>,
    /// What the script is told.
    error: String,
    /// `None` when the call was not refused for what it asks, but for how the
    /// script made it: past the call limit, or a wait only a direct call can do.
    refused: Option<InnerRefusal>,
}

/// The refusal of a script's call past `MAX_JS_TOOL_CALLS`.
fn past_the_call_limit() -> PreDispatchRefusal {
    PreDispatchRefusal {
        kind: "call_limit",
        user_note: None,
        error: format!("JavaScript exceeded the {MAX_JS_TOOL_CALLS} tool-call limit"),
        refused: None,
    }
}

/// Boa's `toFixed` (ryu-js 1.0.2) reads the byte before its buffer when rounding adds a digit, as in
/// `(99.96).toFixed(1)`: a debug build stops on it, and a release build reads memory it does not own. Every
/// context that runs a model's script, Code Execution's and the plot dry run's (`crate::figure_worker`), puts the
/// specification's own in its place first, on the exact binary value (`tests/plot_cases.rs` holds it equal to
/// V8's). Strict, so its function stays inside the block and the script finds no `toFixed` of its own.
pub(crate) const TO_FIXED: &str = r#"'use strict';
{
  const view = new DataView(new ArrayBuffer(8));
  const valueOf = Number.prototype.valueOf;
  function toFixed(fractionDigits) {
    let x = valueOf.call(this);
    let f = Number(fractionDigits);
    f = Number.isNaN(f) ? 0 : Math.trunc(f);
    if (!Number.isFinite(f) || f < 0 || f > 100) throw new RangeError('toFixed() digits argument must be between 0 and 100');
    if (!Number.isFinite(x)) return String(x);
    let sign = '';
    if (x < 0) {
      sign = '-';
      x = -x;
    }
    if (x >= 1e21) return sign + String(x);
    // x is m times two to the e, exactly.
    view.setFloat64(0, x);
    const high = view.getUint32(0), biased = (high >>> 20) & 0x7ff;
    let m = (BigInt(high & 0xfffff) << 32n) | BigInt(view.getUint32(4)), e = -1074;
    if (biased) {
      m |= 1n << 52n;
      e = biased - 1075;
    }
    // n is x times ten to the f, to the nearest integer, the larger one on a tie.
    const scaled = m * 10n ** BigInt(f);
    let n;
    if (e >= 0) n = scaled << BigInt(e);
    else {
      const below = BigInt(-e), whole = scaled >> below, rest = scaled - (whole << below);
      n = rest * 2n >= 1n << below ? whole + 1n : whole;
    }
    let digits = n.toString();
    if (f === 0) return sign + digits;
    if (digits.length <= f) digits = '0'.repeat(f + 1 - digits.length) + digits;
    return sign + digits.slice(0, digits.length - f) + '.' + digits.slice(digits.length - f);
  }
  Object.defineProperty(Number.prototype, 'toFixed', { value: toFixed, writable: true, configurable: true, enumerable: false });
}
"#;

/// No `eval`, no `Function` from a string, and a cap on array buffers. Shared with the plot dry
/// run (`crate::figure_worker`), which runs the model's figure scripts under the same hooks.
pub(crate) struct SandboxHooks;

impl HostHooks for SandboxHooks {
    fn ensure_can_compile_strings(
        &self,
        _realm: Realm,
        _parameters: &[JsString],
        _body: &JsString,
        _direct: bool,
        _context: &mut Context,
    ) -> boa_engine::JsResult<()> {
        Err(JsNativeError::typ()
            .with_message("eval and dynamic Function compilation are disabled")
            .into())
    }

    fn max_buffer_size(&self, _context: &mut Context) -> u64 {
        MAX_JS_ARRAY_BUFFER_BYTES
    }
}

/// What a script is told when it reaches for a `platform__*` tool (issue #141).
///
/// The sandbox cannot run these: they are dispatched by the agent loop, which
/// is why `ExtensionManager::get_prefixed_tools_excluding` — the importable
/// catalogue — has never listed them, exactly as it strips `workspace__subagent`
/// for the same reason. Without this the model got `Module not found: platform`
/// or `Tool not found`, neither of which names a next step, so it retried the
/// import with a different spelling.
///
/// The second sentence is the load-bearing half: the direct call is a route the
/// Code Execution filter does not close
/// (`reply_parts::survives_code_execution_filter` exempts every
/// `platform__*` name), so "call it directly" is advice the model can act on
/// rather than a bare refusal.
///
/// ⚠ **What it must NOT do is promise the tool is in the roster.** Not removing
/// something is not the same as it being there. This refusal fires on the name
/// alone and knows nothing about
/// [`platform_tools::PlatformToolGates`], which are per-agent state
/// (`dispatch_sub_call` is a static fn with no path to them). Each platform tool
/// is separately gated: with no `scheduler_service` there is no
/// `platform__manage_schedule` in either list, and the same holds with Knowledge
/// disabled, with `BIOROUTER_SESSION_BLOB_LAZY_LOAD` off, and under a
/// coding-agent bridge surface. An earlier wording said Code Execution "leaves
/// the platform tools in your tool list", full stop, and so told the model to
/// call a tool it did not have. The wording below is true whichever way the
/// gates fell.
fn agent_loop_tool_refusal(named: &str) -> String {
    format!(
        "`{named}` is dispatched by the Biorouter agent loop, not by this sandbox, so there \
         is no `{module}` module to import and it cannot be called from a script. Call the \
         `{module}__…` tool directly instead: Code Execution mode does not remove the \
         {module} tools from your tool list. Each one is separately gated by the capability \
         it belongs to, so if it is not in your list it is unavailable in this conversation \
         and no import or spelling will reach it.",
        module = platform_tools::PLATFORM_EXTENSION_NAME
    )
}

/// What a script is told when it reaches for a person capability's tool (Crew's AO-12, and
/// Model setup's and Settings' read and change tools), which the catalogue strips as a POLICY
/// (`reply_parts::runs_only_from_the_agent_loop`): the host keys each change on the agent
/// loop's id for the tool call, and a script's sub-call has none.
///
/// Without it the miss read "Module not found: crew" or "Tool not found: crew/change", the
/// dead end `kb_delete_base` recorded (GPT-5.5 then told the person it could not be done),
/// with no pointer to the direct call that works. Like [`agent_loop_tool_refusal`] it must
/// not promise the tools are on the list: a granted chat, a subagent, `biorouter serve` and
/// a process with no host are not offered them, so the wording is true either way.
fn person_tool_script_refusal(
    named: &str,
    capability: crate::agents::person_tools::PersonCapability,
) -> String {
    use crate::agents::person_tools::PersonCapability;
    let why = match capability {
        PersonCapability::Crew => {
            "Crew's tools that act as the person are direct calls, so each change gets its own \
             approval"
        }
        PersonCapability::Models => {
            "Model setup's tools are direct calls, so each change gets its own approval"
        }
        PersonCapability::Settings => {
            "The Settings capability's tools are direct calls, so a change that needs the \
             person's approval gets its own card"
        }
    };
    format!(
        "`{named}` can't be imported or called from a script. {why} and a retried call is \
         applied once. If `{read}` and `{change}` are on your tool list, call them directly. \
         If they are not, this chat can't use them.",
        read = capability.read_tool(),
        change = capability.change_tool(),
    )
}

/// The executed-calls failure class of a script's question that asked to wait.
const WAIT_IN_SCRIPT: &str = "question_wait_in_script";

/// What the person reads on the script's row for that call.
const WAIT_IN_SCRIPT_NOTE: &str =
    "A script cannot wait for an answer, so the question was not asked.";

/// What the script, and so the model, is told instead of an answer. A script's call of
/// `present_surface` returns only a text summary (`completed_sub_call_outcome` hands no view on),
/// so a question asked from one is drawn nowhere, and a call that waited would be told the question
/// stays open when nobody can see it (live check F6). The last sentence keeps the advice true where
/// the chat is not offered the direct tool.
const WAIT_IN_SCRIPT_REFUSAL: &str = "A script cannot wait for an answer: nothing a script \
     presents is shown to the person, so no question was asked. To ask and wait, call \
     `a2ui__present_surface` directly, as its own tool call and not inside a script, with `wait` \
     set to true. If that tool is not on your list, ask in your answer and stop.";

/// Whether a script's call is the built-in A2UI `present_surface` asked to wait for its answer,
/// by the predicate `ExtensionManager::can_wait_for_an_answer` uses for the same argument. The
/// older names of the server are the same one.
fn waits_for_an_answer(tool_name: &str, evaluated: Option<&rmcp::model::JsonObject>) -> bool {
    matches!(
        tool_name.split_once("__"),
        Some((
            "a2ui" | "autovisualiser" | "autovisualizer",
            "present_surface"
        ))
    ) && evaluated.is_some_and(|given| given.get("wait") == Some(&Value::Bool(true)))
}

/// The person capability whose read or change tool `tool_name` (prefixed) is in the chat
/// `extension_manager` serves (`ExtensionManager::person_tool`). With no manager there is no
/// chat and nothing a script calls can be dispatched; Crew's two tools are then taken to be
/// Crew's, as before, which only refuses.
async fn person_tool_of(
    extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
    tool_name: &str,
) -> Option<crate::agents::person_tools::PersonCapability> {
    use crate::agents::person_tools::{tool_in_chat, PersonCapability};
    match extension_manager.and_then(std::sync::Weak::upgrade) {
        Some(manager) => manager.person_tool(tool_name).await,
        None => tool_in_chat(tool_name, &[PersonCapability::Crew]),
    }
}

fn panic_payload_message(payload: &(dyn Any + Send)) -> Option<&str> {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
}

fn install_js_panic_hook() {
    INSTALL_JS_PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Boa represents a module runtime limit as a panic; run_js_module
            // catches it and returns a normal tool error, so do not print a
            // misleading process-panic banner for that one engine condition.
            if panic_payload_message(info.payload()) != Some(BOA_RUNTIME_LIMIT_PANIC) {
                previous(info);
            }
        }));
    });
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ToolGraphNode {
    /// Tool name in format "server/tool" (e.g., "developer/shell")
    tool: String,
    /// Brief description of what this call does (e.g., "list files in /src")
    description: String,
    /// Indices of nodes this depends on (empty if no dependencies)
    #[serde(default)]
    depends_on: Vec<usize>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct ExecuteCodeParams {
    /// JavaScript code with ES6 imports for MCP tools.
    code: String,
    /// DAG of tool calls showing execution flow. Each node represents a tool call.
    /// Use depends_on to show data flow (e.g., node 1 uses output from node 0).
    #[serde(default)]
    tool_graph: Vec<ToolGraphNode>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ToolJobParams {
    #[schemars(with = "String", extend("format" = "uuid"))]
    operation_id: uuid::Uuid,
    action: crate::agents::background_tool_job::JobAction,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct ReadModuleParams {
    /// Module path format:
    /// - For entire server: "server_name"
    /// - For specific tool: "server_name/tool_name"
    module_path: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct SearchModulesParams {
    /// Search terms to find servers/tools (case-insensitive). Can be a single string or array of strings.
    terms: SearchTerms,
    /// If true, treat search terms as regex patterns
    #[serde(default)]
    regex: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
enum SearchTerms {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Debug, Default, Deserialize)]
struct InputSchema {
    #[serde(default)]
    properties: BTreeMap<String, Value>,
    #[serde(default)]
    required: Vec<String>,
}

fn quote_join(vals: &[&str]) -> String {
    format!("\"{}\"", vals.join("\" | \""))
}

fn infer_type(schema: &Value) -> Option<String> {
    if schema.get("properties").is_some() {
        Some("object".to_string())
    } else if schema.get("items").is_some() {
        Some("array".to_string())
    } else {
        None
    }
}

fn extract_type_from_schema(schema: &Value) -> Option<String> {
    if let Some(value) = schema.get("const").and_then(Value::as_str) {
        return Some(Value::String(value.to_string()).to_string());
    }

    // enum array (github-mcp style)
    if let Some(arr) = schema.get("enum").and_then(|e| e.as_array()) {
        let vals: Vec<_> = arr.iter().filter_map(|v| v.as_str()).collect();
        if !vals.is_empty() {
            return Some(quote_join(&vals));
        }
    }

    if let Some(arr) = schema.get("oneOf").and_then(|o| o.as_array()) {
        let types = arr
            .iter()
            .map(extract_type_from_schema)
            .collect::<Option<Vec<_>>>()?;
        if !types.is_empty() {
            return Some(types.join(" | "));
        }
    }

    // anyOf (Option<T> or unions)
    if let Some(arr) = schema.get("anyOf").and_then(|o| o.as_array()) {
        let non_null: Vec<_> = arr
            .iter()
            .filter(|v| v.get("type").and_then(|t| t.as_str()) != Some("null"))
            .collect();
        if non_null.len() == 1 {
            return extract_type_from_schema(non_null[0]).or_else(|| infer_type(non_null[0]));
        }
        if non_null.len() > 1 {
            let types = non_null
                .iter()
                .map(|v| extract_type_from_schema(v).or_else(|| infer_type(v)))
                .collect::<Option<Vec<_>>>()?;
            if !types.is_empty() {
                return Some(types.join(" | "));
            }
        }
    }

    // type field (string or array)
    match schema.get("type") {
        Some(Value::String(s)) if s == "array" => {
            let item_type = schema
                .get("items")
                .and_then(extract_type_from_schema)
                .unwrap_or_else(|| "any".to_string());
            Some(if item_type == "any" {
                "array".into()
            } else if item_type.contains(" | ") {
                format!("({item_type})[]")
            } else {
                format!("{item_type}[]")
            })
        }
        Some(Value::String(s)) if s == "object" => {
            let Some(props) = schema.get("properties").and_then(|p| p.as_object()) else {
                return Some("object".to_string());
            };
            let required: Vec<_> = schema
                .get("required")
                .and_then(|r| r.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            let mut fields: Vec<_> = props
                .iter()
                .map(|(name, schema)| {
                    let ty = extract_type_from_schema(schema).unwrap_or_else(|| "any".into());
                    let opt = if required.contains(&name.as_str()) {
                        ""
                    } else {
                        "?"
                    };
                    format!("{name}{opt}: {ty}")
                })
                .collect();
            fields.sort();
            Some(format!("{{ {} }}", fields.join(", ")))
        }
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(arr)) => {
            let non_null: Vec<_> = arr
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|s| *s != "null")
                .collect();
            match non_null.len() {
                0 => None,
                1 => Some(non_null[0].to_string()),
                _ => Some(non_null.join(" | ")),
            }
        }
        _ => None,
    }
}

struct ToolInfo {
    server_name: String,
    tool_name: String,
    full_name: String,
    description: String,
    params: Vec<(String, String, bool)>,
    return_type: String,
    /// Each parameter's own description, by name. Read only to explain a
    /// failed call (`member_call_hints`): `developer__text_editor` documents
    /// its `command` values there ("Allowed options are: `view`, `write`, …")
    /// rather than as a schema `enum`.
    param_docs: BTreeMap<String, String>,
}

impl ToolInfo {
    fn from_mcp_tool(tool: &McpTool) -> Option<Self> {
        let (server_name, tool_name) = tool.name.as_ref().split_once("__")?;
        let param_names = get_parameter_names(tool);

        let mut schema_value = Value::Object(tool.input_schema.as_ref().clone());
        let _ = unbinder::dereference_schema(&mut schema_value, unbinder::Options::default());
        let schema: InputSchema = serde_json::from_value(schema_value).unwrap_or_default();

        let params = param_names
            .iter()
            .map(|name| {
                let ty = schema
                    .properties
                    .get(name)
                    .and_then(extract_type_from_schema)
                    .unwrap_or_else(|| "any".to_string());
                let required = schema.required.contains(name);
                (name.clone(), ty, required)
            })
            .collect();

        let param_docs = schema
            .properties
            .iter()
            .filter_map(|(name, property)| {
                let doc = property.get("description")?.as_str()?;
                Some((name.clone(), doc.to_string()))
            })
            .collect();

        let return_type = tool
            .output_schema
            .as_ref()
            .and_then(|schema| {
                let mut schema_value = Value::Object(schema.as_ref().clone());
                let _ =
                    unbinder::dereference_schema(&mut schema_value, unbinder::Options::default());
                extract_type_from_schema(&schema_value)
            })
            .unwrap_or_else(|| "string | object".to_string());

        Some(Self {
            server_name: server_name.to_string(),
            tool_name: tool_name.to_string(),
            full_name: tool.name.as_ref().to_string(),
            description: if tool.name.as_ref() == "a2ui__present_surface" {
                "Returns a text summary in scripts and cannot wait for an answer. Call a2ui__present_surface directly to show the view or to wait for an answer.".to_owned()
            } else {
                tool.description.as_deref().unwrap_or_default().to_owned()
            },
            params,
            return_type,
            param_docs,
        })
    }

    fn to_signature(&self) -> String {
        self.to_signature_with_module(&self.server_name)
    }

    fn to_signature_with_module(&self, module_name: &str) -> String {
        let params = self
            .params
            .iter()
            .map(|(name, ty, req)| format!("{name}{}: {ty}", if *req { "" } else { "?" }))
            .collect::<Vec<_>>()
            .join(", ");
        let desc = self
            .description
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("");
        format!(
            "{module_name}[\"{}\"]({{{params}}}): {} - {desc}",
            self.tool_name, self.return_type
        )
    }
}

enum ModuleSearchMatcher {
    Regex(Vec<Regex>),
    Plain {
        phrases: Vec<String>,
        tokens: Vec<String>,
    },
}

fn build_module_search_matcher(
    terms: &[String],
    use_regex: bool,
) -> Result<ModuleSearchMatcher, String> {
    if use_regex {
        let patterns = terms
            .iter()
            .map(|term| {
                Regex::new(&format!("(?i){term}"))
                    .map_err(|error| format!("Invalid regex '{term}': {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(ModuleSearchMatcher::Regex(patterns));
    }

    let phrases = terms
        .iter()
        .take(MAX_MODULE_SEARCH_TERMS)
        .map(|term| {
            term.chars()
                .take(MAX_MODULE_SEARCH_TERM_CHARS)
                .collect::<String>()
                .to_lowercase()
        })
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    let tokens = phrases
        .iter()
        .filter(|phrase| phrase.split_whitespace().count() > 1)
        .flat_map(|phrase| phrase.split_whitespace())
        .map(|token| {
            token.trim_matches(|character: char| {
                !character.is_alphanumeric() && character != '_' && character != '-'
            })
        })
        .filter(|token| token.chars().count() >= 2)
        .filter(|token| !MODULE_SEARCH_TOKEN_STOP_WORDS.contains(token))
        .filter(|token| seen.insert((*token).to_string()))
        .take(MAX_MODULE_SEARCH_TOKENS)
        .map(str::to_string)
        .collect();
    Ok(ModuleSearchMatcher::Plain { phrases, tokens })
}

fn module_search_match_score(tool: &ToolInfo, matcher: &ModuleSearchMatcher) -> usize {
    match matcher {
        ModuleSearchMatcher::Regex(patterns) => patterns
            .iter()
            .map(|pattern| {
                usize::from(pattern.is_match(&tool.tool_name)) * 20
                    + usize::from(pattern.is_match(&tool.server_name)) * 8
                    + usize::from(pattern.is_match(&tool.description)) * 4
            })
            .sum(),
        ModuleSearchMatcher::Plain { phrases, tokens } => {
            let tool_name = tool.tool_name.to_lowercase();
            let server_name = tool.server_name.to_lowercase();
            let description = tool.description.to_lowercase();
            let phrase_score = phrases
                .iter()
                .map(|term| {
                    let tool_score = if tool_name == *term {
                        40
                    } else if tool_name.contains(term) {
                        20
                    } else {
                        0
                    };
                    let server_score = if server_name == *term {
                        16
                    } else if server_name.contains(term) {
                        8
                    } else {
                        0
                    };
                    let description_score = usize::from(description.contains(term)) * 4;
                    tool_score + server_score + description_score
                })
                .sum::<usize>();
            let token_score = tokens
                .iter()
                .map(|token| {
                    let tool_score = if tool_name == *token {
                        10
                    } else if tool_name.contains(token) {
                        5
                    } else {
                        0
                    };
                    let server_score = if server_name == *token {
                        4
                    } else if server_name.contains(token) {
                        2
                    } else {
                        0
                    };
                    let description_score = usize::from(description.contains(token)) * 2;
                    tool_score + server_score + description_score
                })
                .sum::<usize>();
            phrase_score + token_score
        }
    }
}

fn module_search_alias(server_name: &str) -> String {
    let sanitized = server_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    format!("module_{sanitized}")
}

fn render_module_search_results(
    matching_tools: &[(usize, &ToolInfo)],
    total_matches: usize,
) -> String {
    let mut output = String::from(
        "## Matching Tools\n\
         These results include complete imports and signatures. Use them directly in execute_code; do not call read_module for a listed tool.\n\n\
         ### Imports\n",
    );
    let mut imported_servers = BTreeSet::new();
    for (_, tool) in matching_tools {
        if imported_servers.insert(tool.server_name.as_str()) {
            output.push_str(&format!(
                "import * as {} from \"{}\";\n",
                module_search_alias(&tool.server_name),
                tool.server_name
            ));
        }
    }
    output.push_str("\n### Signatures\n");
    for (_, tool) in matching_tools {
        let alias = module_search_alias(&tool.server_name);
        output.push_str(&format!(
            "- {}/{}\n  {}\n",
            tool.server_name,
            tool.tool_name,
            tool.to_signature_with_module(&alias)
        ));
    }
    if total_matches > matching_tools.len() {
        output.push_str(&format!(
            "\nShowing the {} best matches out of {total_matches}. Refine search_modules terms if the needed tool is not listed.\n",
            matching_tools.len()
        ));
    }
    output
}

thread_local! {
    static CALL_TX: std::cell::RefCell<Option<mpsc::UnboundedSender<ToolCallRequest>>> =
        const { std::cell::RefCell::new(None) };
    static RESULT_CELL: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// What each tool (by full name) handed THIS run's script: text, a parsed
    /// JSON object or array, or both on different calls. Read only to explain
    /// a read of a property a string lacks (`string_result_member_hints`), so
    /// a hint states what the script was actually handed rather than what the
    /// signature promises — and is made only about a tool whose EVERY result
    /// in the run was text ([`text_only_tools`]). A per-tool record cannot say
    /// which call a variable holds, so a tool that returned both kinds is left
    /// out rather than guessed about.
    static RESULT_KINDS: std::cell::RefCell<BTreeMap<String, ResultKinds>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    /// Where the value last passed to `record_result` held `undefined`
    /// ([`undefined_paths`]): the values `record_result` leaves out.
    static RECORDED_UNDEFINED: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
    // Only the same uncaught exception inherits a tool's classification. A
    // script may catch a tool error and throw an unrelated error afterwards.
    static TOOL_ERROR_OBJECTS: std::cell::RefCell<Vec<(JsObject, ErrorProvenance)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The kinds of value one tool's results reached a script as, in one run.
#[derive(Debug, Default, Clone)]
struct ResultKinds {
    text: bool,
    parsed: bool,
    /// Parsed into an object, and into an array: `parsed` is either.
    object: bool,
    array: bool,
    /// The plain top-level field names of the first object, at most
    /// [`MAX_NAMED_FIELDS`], so a hint can name a field that is there.
    fields: Vec<String>,
}

/// How many of a parsed object's field names a hint repeats.
const MAX_NAMED_FIELDS: usize = 6;

/// The tools whose every result in this run reached the script as text.
fn text_only_tools() -> BTreeSet<String> {
    RESULT_KINDS.with(|kinds| {
        kinds
            .borrow()
            .iter()
            .filter(|(_, kinds)| kinds.text && !kinds.parsed)
            .map(|(tool, _)| tool.clone())
            .collect()
    })
}

/// What every result one tool handed this run's script was, when all of them
/// were the same kind of parsed JSON.
#[derive(Debug, Clone, PartialEq)]
enum ParsedResult {
    /// An object, with the first one's plain field names.
    Object(Vec<String>),
    Array,
}

/// The tools whose every result in this run reached the script as a parsed
/// object, or every one as a parsed array, never text.
fn parsed_only_tools() -> BTreeMap<String, ParsedResult> {
    RESULT_KINDS.with(|kinds| {
        kinds
            .borrow()
            .iter()
            .filter(|(_, kinds)| !kinds.text && kinds.object != kinds.array)
            .map(|(tool, kinds)| {
                let shape = if kinds.object {
                    ParsedResult::Object(kinds.fields.clone())
                } else {
                    ParsedResult::Array
                };
                (tool.clone(), shape)
            })
            .collect()
    })
}

/// Build the synthetic module for one MCP server: every tool as a named export,
/// plus the server name bound to a namespace object carrying all of them.
///
/// ⚠ **The server name and a tool name can be the SAME string**, and when they
/// are, the two exports are ONE binding, not two. `Module::synthetic` collects
/// the export names into an `FxHashSet` (boa 0.21, `module/mod.rs`), so the
/// duplicate collapses silently, and `set_export` writes by name — so whichever
/// of the two ran last simply overwrote the other. Writing the namespace object
/// last therefore replaced the tool's function with a plain object, and every
/// call form the model is told to use threw `TypeError: not a callable
/// function`. `chatrecall` (extension key `chatrecall`, sole tool `chatrecall`)
/// is the built-in that hits this, and because `code_execution` strips every
/// other tool from the model's list, chat recall was 100% unreachable in the
/// shipped default configuration — issue #93. It was silent since the initial
/// commit because every test fixture used a server and tool with different
/// names.
///
/// Two decisions follow, and neither is cosmetic:
///
/// 1. **On a collision the namespace export is a CALLABLE that forwards to the
///    colliding tool.** A function is an object, so the sibling tools attach to
///    it as properties and all four documented import forms keep working —
///    `ns.tool()`, `ns["tool"]()`, `import { tool }`, and
///    `import { server }; server.other()` — with one binding serving both roles.
///    Merely dropping the server-name export would fix the first three and
///    break the fourth. The forwarder is a *fresh* function rather than the
///    tool's own; see the note at its construction for the two things that
///    buys.
///
/// 2. **Tools are attached with `create_data_property_or_throw`, not `set`.**
///    `set` respects the receiver's existing property attributes, and a function
///    object has non-writable own `name`/`length` and poisoned `caller`/
///    `arguments` accessors. Under `set`, a server that collides *and* exposes a
///    tool called `name` silently served the function's own name string instead
///    of the tool, and one called `caller` made the whole module fail to
///    construct — turning a one-tool bug into a whole-extension outage.
///    `defineProperty` semantics ignore writability and setters, so every tool
///    name behaves identically whatever the namespace object happens to be.
///    It also removes a live footgun: `set` returns a `bool` for "refused", and
///    the previous code mapped only the `Err` arm and dropped that `false`.
fn create_server_module(
    server_name: &str,
    server_tools: &[&ToolInfo],
    ctx: &mut Context,
) -> Module {
    let tool_data: Vec<(String, String)> = server_tools
        .iter()
        .map(|t| (t.tool_name.clone(), t.full_name.clone()))
        .collect();

    // De-duplicated: a tool whose name equals the server name contributes ONE
    // export, and boa would collapse the pair anyway. Making that explicit here
    // is what stops the collapse being invisible.
    let mut export_names: Vec<JsString> = server_tools
        .iter()
        .map(|t| js_string!(t.tool_name.as_str()))
        .collect();
    if !server_tools.iter().any(|t| t.tool_name == server_name) {
        export_names.push(js_string!(server_name));
    }

    let server_name_owned = server_name.to_string();

    Module::synthetic(
        &export_names,
        SyntheticModuleInitializer::from_copy_closure_with_captures(
            |module, (tools, server_name), context| {
                // Build every tool function first: the namespace object may have
                // to BE one of them.
                let mut functions = Vec::with_capacity(tools.len());
                for (tool_name, full_name) in tools.iter() {
                    let func = create_tool_function(full_name.clone());
                    let function = func.to_js_function(context.realm());
                    parallel::remember_binding(function.clone().into(), full_name);
                    functions.push((tool_name.clone(), function));
                }

                let colliding = functions
                    .iter()
                    .find(|(tool_name, _)| tool_name == server_name)
                    .map(|(_, js_func)| js_func.clone());

                let namespace_obj: boa_engine::JsObject = match &colliding {
                    // A FRESH function that forwards to the colliding tool —
                    // not the tool's own function object.
                    //
                    // Both shapes are callable and both carry the siblings, so
                    // both fix the bug. The reason to forward is ONE measured
                    // difference, not a general tidiness argument:
                    //
                    // Reusing the tool's function makes the namespace hold
                    // ITSELF (`ns.x.x.x…`). `record_result` serialises with
                    // `JsValue::to_json`, whose cycle detection returns `Err`,
                    // and the `.ok()` there swallows it — so a script that put
                    // the namespace in its result silently got boa's debug
                    // rendering with `[Cycle]` in it instead of JSON. A separate
                    // wrapper has no cycle and serialises normally.
                    //
                    // ⚠ What this does NOT buy, despite looking like it should:
                    // the value a script receives from `import { tool }` on a
                    // colliding server is this wrapper, and it carries the
                    // sibling tools as own properties either way. Measured:
                    // `Object.getOwnPropertyNames` returns
                    // `[length, name, <every tool>]` under both shapes. Only the
                    // inner function stays clean, and nothing reaches it except
                    // the double hop `ns.x.x`.
                    //
                    // Costs one extra call frame, on colliding servers only.
                    Some(js_func) => {
                        let target: boa_engine::JsObject = js_func.clone().into();
                        NativeFunction::from_copy_closure_with_captures(
                            |this, args, target: &boa_engine::JsObject, context| {
                                target.call(this, args, context)
                            },
                            target,
                        )
                        .to_js_function(context.realm())
                        .into()
                    }
                    None => boa_engine::JsObject::with_null_proto(),
                };

                if let Some((_, full_name)) = tools.iter().find(|(name, _)| name == server_name) {
                    parallel::remember_binding(namespace_obj.clone(), full_name);
                }

                for (tool_name, js_func) in &functions {
                    // `create_data_property_or_throw`, not `set` — see the note
                    // on this function.
                    namespace_obj
                        .create_data_property_or_throw(
                            js_string!(tool_name.as_str()),
                            js_func.clone(),
                            context,
                        )
                        .map_err(|e| {
                            JsNativeError::error().with_message(format!("Failed to set prop: {e}"))
                        })?;

                    // The colliding tool shares its binding with the server-name
                    // export below, which already holds the callable namespace.
                    // Exporting it here too would be the very overwrite this
                    // function exists to avoid.
                    if tool_name != server_name {
                        module
                            .set_export(&js_string!(tool_name.as_str()), js_func.clone().into())?;
                    }
                }

                module.set_export(&js_string!(server_name.as_str()), namespace_obj.into())?;

                Ok(())
            },
            (tool_data, server_name_owned),
        ),
        None,
        None,
        ctx,
    )
}

/// Boa's message for calling a non-callable value. It names neither the value
/// nor the call site, so on its own it is a dead end for the model.
const BOA_NOT_CALLABLE: &str = "not a callable function";

/// How an uncaught tool error reads in the script's rejection: a tool's
/// failure is thrown as `Error("Tool error from <tool>: …")`.
const TOOL_ERROR_DISPLAY: &str = "Error: Tool error from ";

/// The words of the tool whose error ended a script, out of the text of the script's
/// own failed result.
pub(crate) fn tool_error_that_ended_a_script(text: &str) -> Option<&str> {
    let error = text
        .strip_prefix("Error: Module error: ")?
        .strip_prefix(TOOL_ERROR_DISPLAY)?;
    error.split_once(": ").map(|(_tool, error)| error)
}

/// Attach a recovery hint to JS engine errors whose own text is too opaque to act on.
///
/// Boa reports only that *something* was not callable. Two distinct mistakes are
/// common: calling a module member that is not a function, and calling a string
/// method on a parsed JSON tool result. The hint must name both without claiming
/// either one happened, or a correct response to the wrong diagnosis burns more
/// turns instead of locating the bad callee.
fn annotate_opaque_js_error(message: &str) -> String {
    if message.contains(BOA_NOT_CALLABLE) {
        format!(
            "{message}. Something you called is not a function. Check each callee \
             with typeof, including the imported module member and any method on \
             an intermediate result. One possible cause is a tool result: JSON \
             results are parsed objects, which can lack methods such as .substring(). \
             Inspect the value with record_result(value); \
             use JSON.stringify(value) only when string output is actually needed."
        )
    } else {
        message.to_string()
    }
}

/// [`annotate_opaque_js_error`], plus — when the script calls a METHOD on a tool
/// or a module that has no such member — a sentence naming that call and the
/// call that works.
///
/// Measured (2026-10-10, Gemma 4 31B on Ollama and on Llama Server, the
/// factorial task): the model wrote `text_editor.write({file, file_text})` and
/// then `shell.shell({command})`, got the generic "Something you called is not
/// a function" every time, and repeated the call until the tool-loop guard
/// stopped the turn. The model had read the export as a namespace of
/// sub-commands; the generic hint names no callee, so nothing told it that
/// `text_editor` IS the function and `write` is a value of its `command`
/// argument. Each hint here is a statement about the script, not a guess about
/// which call threw: a property the tool function or the module does not have
/// is `undefined`, so calling it cannot work wherever it runs.
///
/// Any `TypeError` also gets [`string_result_member_hints`]: the property the
/// script read off a tool's STRING result, which is `undefined` on a string.
/// A call of a non-function also gets [`parsed_result_method_hints`]: the
/// method the script called on a tool's PARSED result, which no JSON value has.
///
/// A tool's own error is the tool's to explain, so it passes as it is: a plot
/// script's "not a callable function" or "console is not defined" is about the
/// plot's script, and a hint about this script's callees or its `console`
/// would send the model to the wrong code (round 3, pca-biplot-s2).
fn annotate_js_error_for_script(
    code: &str,
    tools: &[ToolInfo],
    message: &str,
    string_results: &BTreeSet<String>,
    parsed_results: &BTreeMap<String, ParsedResult>,
) -> String {
    if message.starts_with(TOOL_ERROR_DISPLAY) {
        return message.to_string();
    }
    // F13 rerun (GLM 4.7 Flash, 2026-10-12): four scripts in one turn
    // reported their results with `console.log` and got only Boa's bare
    // "ReferenceError: console is not defined".
    if message.contains("console is not defined") {
        return format!(
            "{message}. This sandbox has no `console`, and nothing a script prints is shown. \
             Pass what you want to see to record_result(value) instead, once, at the end; for \
             several values, record_result({{ first, second }})."
        );
    }
    // F07 rerun (ministral-3:8b, 2026-10-12): scripts called `shell(...)`
    // without importing it and got only "ReferenceError: shell is not
    // defined". Named only when the name really is a tool here.
    if let Some(hint) = unimported_tool_hint(tools, message) {
        return format!("{message}. {hint}");
    }
    let annotated = if !message.contains(BOA_NOT_CALLABLE) {
        message.to_string()
    } else {
        let mut hints = member_call_hints(code, tools);
        hints.extend(parsed_result_method_hints(code, tools, parsed_results));
        if hints.is_empty() {
            annotate_opaque_js_error(message)
        } else {
            format!("{message}. {}", hints.join(" "))
        }
    };
    if !message.contains("TypeError") {
        return annotated;
    }
    let hints = string_result_member_hints(code, tools, string_results);
    if hints.is_empty() {
        return annotated;
    }
    let separator = if annotated.trim_end().ends_with('.') {
        " "
    } else {
        ". "
    };
    format!("{}{separator}{}", annotated.trim_end(), hints.join(" "))
}

/// For "ReferenceError: NAME is not defined" where NAME is a tool of an
/// importable module, the import that defines it.
fn unimported_tool_hint(tools: &[ToolInfo], message: &str) -> Option<String> {
    static UNDEFINED: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let undefined = UNDEFINED.get_or_init(|| {
        Regex::new(r"ReferenceError: ([A-Za-z_$][\w$]*) is not defined")
            .expect("static regex compiles")
    });
    let name = undefined.captures(message)?.get(1)?.as_str();
    let mut servers: Vec<&str> = tools
        .iter()
        .filter(|tool| tool.tool_name == name)
        .map(|tool| tool.server_name.as_str())
        .collect();
    servers.dedup();
    let server = servers.first()?;
    Some(format!(
        "`{name}` is a tool of the \"{server}\" module, and a script sees only what it \
         imports: add import {{ {name} }} from \"{server}\"; at the top."
    ))
}

/// What a JavaScript string has, so `out.trim()` and `out.length` on a string
/// result are never flagged.
const STRING_MEMBERS: &[&str] = &[
    "length",
    "at",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "concat",
    "endsWith",
    "includes",
    "indexOf",
    "isWellFormed",
    "lastIndexOf",
    "localeCompare",
    "match",
    "matchAll",
    "normalize",
    "padEnd",
    "padStart",
    "repeat",
    "replace",
    "replaceAll",
    "search",
    "slice",
    "split",
    "startsWith",
    "substr",
    "substring",
    "toLocaleLowerCase",
    "toLocaleUpperCase",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "toWellFormed",
    "trim",
    "trimEnd",
    "trimLeft",
    "trimRight",
    "trimStart",
    "valueOf",
    "constructor",
];

/// A sentence for each variable the script assigned a tool's result to and
/// then read a property of that a string does not have — when EVERY result
/// that tool handed this run's script was text (`string_results`, from
/// [`text_only_tools`]).
///
/// Measured (2026-10-12, GLM 4.7 Flash on Ollama, the factorial task): the
/// script wrote the file, ran it for N=5 and N=20 — every call succeeded —
/// and then read `result5.stdout.trim()`. `shell` hands back its output as
/// one string, so `result5.stdout` was `undefined`, and the run failed with
/// Boa's bare "cannot convert 'null' or 'undefined' to object". Nothing named
/// the read, the model concluded the tools had failed, and it rewrote a
/// correct script into a broken one. Like [`member_call_hints`], each hint is
/// a statement about the script and what it was handed, not a guess about
/// which line threw.
///
/// ⚠ Two things make such a statement false, and both are left out rather
/// than guessed about (review of `acbefe5a`, 2026-10-12, reproduced): a tool
/// that returned a JSON object on one call and text on another (the caller
/// passes only text-only tools), and a variable assigned again after its
/// declaration (`lines = lines.split("\n")` makes `lines.filter` an array's
/// method, not a string's missing one).
fn string_result_member_hints(
    code: &str,
    tools: &[ToolInfo],
    string_results: &BTreeSet<String>,
) -> Vec<String> {
    if string_results.is_empty() {
        return Vec::new();
    }
    let mut hints: Vec<String> = Vec::new();
    for (variable, info) in tool_result_variables(code, tools) {
        if !string_results.contains(&info.full_name) {
            continue;
        }
        let Ok(reads) = Regex::new(&format!(
            r"(?:^|[^\w$.]){}\s*\??\.\s*([A-Za-z_$][\w$]*)",
            regex::escape(&variable)
        )) else {
            continue;
        };
        let mut missing: Vec<String> = Vec::new();
        for access in reads.captures_iter(code) {
            let property = &access[1];
            let named = format!("`{variable}.{property}`");
            if !STRING_MEMBERS.contains(&property) && !missing.contains(&named) {
                missing.push(named);
            }
        }
        if missing.is_empty() {
            continue;
        }
        let (subject, verb) = if missing.len() == 1 {
            (missing[0].clone(), "is")
        } else {
            let last = missing.pop().unwrap_or_default();
            (format!("{} and {last}", missing.join(", ")), "are")
        };
        let hint = format!(
            "`{variable}` holds what `{}` returned, and in this run that was a string (the \
             tool's text output itself, not an object), so {subject} {verb} undefined. Use \
             the string directly, for example `{variable}.trim()`.",
            info.tool_name
        );
        if !hints.contains(&hint) {
            hints.push(hint);
        }
        if hints.len() == 3 {
            break;
        }
    }
    hints
}

/// Each variable the script declared ONCE, holding what one of its tools
/// returned (`const out = shell(`, `let out = await dev.shell(`,
/// `var out = developer["shell"](`), with that tool. A variable assigned
/// again may hold anything afterwards, so it is left out.
fn tool_result_variables<'a>(code: &str, tools: &'a [ToolInfo]) -> Vec<(String, &'a ToolInfo)> {
    static ASSIGN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let assign = ASSIGN.get_or_init(|| {
        Regex::new(
            r#"\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*(?:await\s+)?([A-Za-z_$][\w$]*)(?:\s*\.\s*([A-Za-z_$][\w$]*)|\s*\[\s*["']([^"']+)["']\s*\])?\s*\("#,
        )
        .expect("static regex compiles")
    });
    let bindings = script_bindings(code, tools);
    if bindings.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(String, &'a ToolInfo)> = Vec::new();
    for caps in assign.captures_iter(code) {
        let variable = &caps[1];
        let member = caps.get(3).or_else(|| caps.get(4)).map(|m| m.as_str());
        let info = match (bindings.get(&caps[2]), member) {
            (Some(ScriptBinding::Tool(info)), None) => Some(*info),
            (Some(ScriptBinding::Module(server)), Some(member)) => {
                server_tool(tools, server, member)
            }
            _ => None,
        };
        let Some(info) = info else {
            continue;
        };
        if assigned_more_than_once(code, variable) {
            continue;
        }
        if !found.iter().any(|(seen, _)| seen == variable) {
            found.push((variable.to_string(), info));
        }
    }
    found
}

/// What every object has to call, from `Object.prototype`.
const OBJECT_METHODS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// What an array has to call beyond [`OBJECT_METHODS`], from `Array.prototype`.
const ARRAY_METHODS: &[&str] = &[
    "at",
    "concat",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "keys",
    "lastIndexOf",
    "map",
    "pop",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toReversed",
    "toSorted",
    "toSpliced",
    "unshift",
    "values",
    "with",
];

/// A sentence for each variable the script assigned a tool's result to and
/// then CALLED a method of that the result cannot have — when EVERY result
/// that tool handed this run's script was a parsed JSON object, or every one
/// a parsed array ([`parsed_only_tools`]).
///
/// The twin of [`string_result_member_hints`]. A tool with no output schema is
/// declared a string return in its signature, and a model writes what that says:
/// round 3 of the figure acceptance runs (2026-12-16, Versa gpt-5.5) read
/// `describe_figure({kind: "custom"})` into a variable and called
/// `.slice(0, 400)` on it in three of three scripts that asked for a kind
/// other than `plot`. Its result is JSON, so the script held an object, and
/// Boa said only "not a callable function". A JSON value is never a function,
/// so a method no object (or array) has cannot be called on one wherever the
/// call runs: each hint is a statement about the script, not a guess about
/// which line threw. A method the script itself assigned onto the variable
/// (`spec.slice = …`) is left out.
fn parsed_result_method_hints(
    code: &str,
    tools: &[ToolInfo],
    parsed_results: &BTreeMap<String, ParsedResult>,
) -> Vec<String> {
    if parsed_results.is_empty() {
        return Vec::new();
    }
    let mut hints: Vec<String> = Vec::new();
    for (variable, info) in tool_result_variables(code, tools) {
        let Some(shape) = parsed_results.get(&info.full_name) else {
            continue;
        };
        let Ok(calls) = Regex::new(&format!(
            r"(?:^|[^\w$.]){}\s*\??\.\s*([A-Za-z_$][\w$]*)\s*(\(|=[^=>])",
            regex::escape(&variable)
        )) else {
            continue;
        };
        let has = |method: &str| {
            OBJECT_METHODS.contains(&method)
                || (*shape == ParsedResult::Array && ARRAY_METHODS.contains(&method))
        };
        let mut assigned: Vec<String> = Vec::new();
        let mut called: Vec<String> = Vec::new();
        for access in calls.captures_iter(code) {
            let method = access[1].to_string();
            if access[2].starts_with('=') {
                assigned.push(method);
            } else if !has(&method) && !called.contains(&method) {
                called.push(method);
            }
        }
        called.retain(|method| !assigned.contains(method));
        if called.is_empty() {
            continue;
        }
        let text_method = called
            .iter()
            .find(|method| STRING_MEMBERS.contains(&method.as_str()))
            .cloned();
        let mut named: Vec<String> = called
            .iter()
            .map(|method| format!("`{variable}.{method}`"))
            .collect();
        let (subject, verb) = if named.len() == 1 {
            (named[0].clone(), "is not a function")
        } else {
            let last = named.pop().unwrap_or_default();
            (
                format!("{} and {last}", named.join(", ")),
                "are not functions",
            )
        };
        let what = match shape {
            ParsedResult::Object(fields) if !fields.is_empty() => {
                format!(
                    "an object read from its JSON (fields: {})",
                    fields.join(", ")
                )
            }
            ParsedResult::Object(_) => "an object read from its JSON".to_owned(),
            ParsedResult::Array => "a list read from its JSON".to_owned(),
        };
        let read = match shape {
            ParsedResult::Object(fields) => match fields.first() {
                Some(field) => format!("Read a field, as `{variable}.{field}`"),
                None => "Read its fields".to_owned(),
            },
            ParsedResult::Array => format!("Use it as a list, as `{variable}[0]`"),
        };
        let as_text = match &text_method {
            Some(method) => {
                format!(", or make it text first: `JSON.stringify({variable}).{method}(…)`")
            }
            None => String::new(),
        };
        let hint = format!(
            "`{variable}` holds what `{}` returned, and in this run that was {what}, not \
             text, so {subject} {verb}. {read}{as_text}.",
            info.tool_name
        );
        if !hints.contains(&hint) {
            hints.push(hint);
        }
        if hints.len() == 3 {
            break;
        }
    }
    hints
}

/// Whether `variable` is assigned with `=` more than once in `code`, its
/// declaration included: after a second assignment the script's reads of it
/// may be of anything. `==`, `===` and `=>` are not assignments, and neither
/// is `obj.variable = …`.
fn assigned_more_than_once(code: &str, variable: &str) -> bool {
    let Ok(assignment) = Regex::new(&format!(
        r"(?:^|[^\w$.]){}\s*=(?:[^=>]|$)",
        regex::escape(variable)
    )) else {
        // Unreadable means unproven: say nothing about this variable.
        return true;
    };
    let assignments = assignment.find_iter(code).count();
    assignments > 1
}

/// What a name the script imported is bound to.
enum ScriptBinding<'a> {
    /// A tool's function (`import { shell } from "developer"`).
    Tool(&'a ToolInfo),
    /// A module's namespace (`import * as dev from "developer"`, or the
    /// server-name export `import { developer } from "developer"`).
    Module(&'a str),
}

/// The names the script's `import` statements bind, each with what it names.
/// A specifier that names nothing the module exports is left out: the loader
/// already refuses those with its own message.
fn script_bindings<'a>(code: &str, tools: &'a [ToolInfo]) -> BTreeMap<String, ScriptBinding<'a>> {
    static NAMED: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static STAR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let named = NAMED.get_or_init(|| {
        Regex::new(r#"import\s*\{([^}]*)\}\s*from\s*["']([^"']+)["']"#)
            .expect("static regex compiles")
    });
    let star = STAR.get_or_init(|| {
        Regex::new(r#"import\s*\*\s*as\s+([A-Za-z_$][\w$]*)\s+from\s*["']([^"']+)["']"#)
            .expect("static regex compiles")
    });
    let tool = |server: &str, name: &str| {
        tools
            .iter()
            .find(|t| t.server_name == server && t.tool_name == name)
    };
    let mut bindings = BTreeMap::new();
    for caps in named.captures_iter(code) {
        let server = &caps[2];
        for spec in caps[1].split(',') {
            let mut words = spec.split_whitespace();
            let Some(name) = words.next() else { continue };
            let local = match (words.next(), words.next()) {
                (Some("as"), Some(alias)) => alias,
                _ => name,
            };
            // A tool named like its server (`chatrecall`) is ONE callable
            // export carrying its siblings; it is read as the module, so a
            // sibling call through it is not flagged.
            if let Some(server_tools) = tools.iter().find(|t| t.server_name == server) {
                if name == server {
                    bindings.insert(
                        local.to_string(),
                        ScriptBinding::Module(server_tools.server_name.as_str()),
                    );
                    continue;
                }
            }
            if let Some(info) = tool(server, name) {
                bindings.insert(local.to_string(), ScriptBinding::Tool(info));
            }
        }
    }
    for caps in star.captures_iter(code) {
        if let Some(info) = tools.iter().find(|t| t.server_name == caps[2]) {
            bindings.insert(
                caps[1].to_string(),
                ScriptBinding::Module(info.server_name.as_str()),
            );
        }
    }
    bindings
}

/// The values a parameter is documented to take: the quoted literals of its
/// schema type (`"view" | "write"`), else the backticked words of its
/// description.
fn documented_values(info: &ToolInfo, param: &str, ty: &str) -> Vec<String> {
    static QUOTED: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static TICKED: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let quoted = QUOTED.get_or_init(|| Regex::new(r#""([^"]+)""#).expect("static regex compiles"));
    let ticked =
        TICKED.get_or_init(|| Regex::new(r"`([A-Za-z_][\w-]*)`").expect("static regex compiles"));
    let from_type: Vec<String> = quoted.captures_iter(ty).map(|c| c[1].to_string()).collect();
    if !from_type.is_empty() {
        return from_type;
    }
    info.param_docs
        .get(param)
        .map(|doc| {
            ticked
                .captures_iter(doc)
                .map(|c| c[1].to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The REQUIRED parameter of `info` that documents `member` as one of its
/// values — `command` for `text_editor` and `write`. Only a required one: an
/// optional parameter's description mentions words in backticks for all sorts
/// of reasons (`shell`'s `working_directory` names `cd` and `command`), and it
/// is the required selector a sub-command call was reaching for.
fn selector_for<'a>(info: &'a ToolInfo, member: &str) -> Option<&'a str> {
    info.params
        .iter()
        .find(|(name, ty, required)| {
            *required
                && documented_values(info, name, ty)
                    .iter()
                    .any(|v| v == member)
        })
        .map(|(name, _, _)| name.as_str())
}

/// The call that does what `callee.member(…)` was reaching for, written the
/// way the model will copy it: `text_editor({command: "write", path,
/// file_text})`. When one of the tool's parameters documents `member` as a
/// value, it is passed there, and every parameter whose description names
/// `member` (`file_text`: "Required for `write` command.") is listed beside
/// the required ones.
fn call_shape(callee: &str, info: &ToolInfo, member: &str) -> String {
    let selector = selector_for(info, member);
    let tick = format!("`{member}`");
    let mut fields: Vec<String> = Vec::new();
    if let Some(selector) = selector {
        fields.push(format!("{selector}: \"{member}\""));
    }
    // Required arguments first, then the ones this sub-command needs.
    let others = info
        .params
        .iter()
        .filter(|(name, _, _)| Some(name.as_str()) != selector);
    for (name, _, required) in others.clone() {
        if *required {
            fields.push(name.clone());
        }
    }
    if selector.is_some() {
        for (name, _, required) in others {
            if !*required
                && info
                    .param_docs
                    .get(name)
                    .is_some_and(|doc| doc.contains(&tick))
            {
                fields.push(name.clone());
            }
        }
    }
    format!("{callee}({{{}}})", fields.join(", "))
}

/// The "`server`" module's tool `name`, if `tools` has one.
fn server_tool<'a>(tools: &'a [ToolInfo], server: &str, name: &str) -> Option<&'a ToolInfo> {
    tools
        .iter()
        .find(|t| t.server_name == server && t.tool_name == name)
}

/// Why `callee.member(…)` cannot work when `callee` is the tool `info` itself:
/// a function with no methods. `member` is either a sibling tool of the same
/// module (import it) or a value of this tool's own arguments (pass it).
fn tool_member_hint(callee: &str, info: &ToolInfo, member: &str, tools: &[ToolInfo]) -> String {
    // `shell.shell(…)` names the tool itself, not a sibling.
    if let Some(sibling) = server_tool(tools, &info.server_name, member)
        .filter(|sibling| sibling.tool_name != info.tool_name)
    {
        return format!(
            "`{callee}.{member}(…)` cannot work: `{callee}` is the \"{server}\" tool \
             `{tool}` itself, a function with no methods, and `{member}` is a separate tool \
             of the same module. Import it and call it directly: \
             import {{ {member} }} from \"{server}\"; {shape}.",
            server = info.server_name,
            tool = info.tool_name,
            shape = call_shape(member, sibling, member),
        );
    }
    format!(
        "`{callee}.{member}(…)` cannot work: `{callee}` is the \"{server}\" tool `{tool}` \
         itself, a function with no methods, so `{callee}.{member}` is undefined. Call the \
         tool directly, with an object of its arguments: {shape}. Its full signature: \
         {signature}.",
        server = info.server_name,
        tool = info.tool_name,
        shape = call_shape(callee, info, member),
        signature = info.to_signature(),
    )
}

/// Why `first.second(…)` cannot work when `first` is the module "`server`" and
/// it has no tool `second`; `None` when it has one.
fn module_member_hint(
    first: &str,
    second: &str,
    server: &str,
    tools: &[ToolInfo],
) -> Option<String> {
    if server_tool(tools, server, second).is_some() {
        return None;
    }
    let names: Vec<&str> = tools
        .iter()
        .filter(|t| t.server_name == server)
        .map(|t| t.tool_name.as_str())
        .collect();
    // A sub-command the model hoisted to the module (`developer.write(…)`):
    // name the tool that takes it.
    let owner = tools
        .iter()
        .filter(|t| t.server_name == server)
        .find(|t| selector_for(t, second).is_some());
    Some(match owner {
        Some(owner) => format!(
            "`{first}.{second}(…)` cannot work: module \"{server}\" has no tool \
             `{second}`; `{second}` is a value of the `{tool}` tool's arguments. \
             Call: {shape}.",
            tool = owner.tool_name,
            shape = call_shape(&format!("{first}.{}", owner.tool_name), owner, second),
        ),
        None => format!(
            "`{first}.{second}(…)` cannot work: module \"{server}\" has no tool \
             `{second}`. Its tools: {}.",
            names.join(", ")
        ),
    })
}

/// One sentence per `x.member(…)` / `x.tool.member(…)` call in `code` that can
/// never work, at most three.
fn member_call_hints(code: &str, tools: &[ToolInfo]) -> Vec<String> {
    static CALL: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let call = CALL.get_or_init(|| {
        Regex::new(
            r"([A-Za-z_$][\w$]*)\s*\.\s*([A-Za-z_$][\w$]*)(?:\s*\.\s*([A-Za-z_$][\w$]*))?\s*\(",
        )
        .expect("static regex compiles")
    });
    // What every function has, so `shell.call(…)` is not flagged.
    const FUNCTION_MEMBERS: [&str; 4] = ["call", "apply", "bind", "toString"];
    let bindings = script_bindings(code, tools);
    if bindings.is_empty() {
        return Vec::new();
    }
    let mut hints: Vec<String> = Vec::new();
    for caps in call.captures_iter(code) {
        let whole = caps.get(0).expect("group 0 always matches");
        // `a.b.c(` read from `b`: a property chain, not a name the script bound.
        if code
            .get(..whole.start())
            .is_some_and(|before| before.trim_end().ends_with('.'))
        {
            continue;
        }
        let first = &caps[1];
        let second = &caps[2];
        let third = caps.get(3).map(|m| m.as_str());
        let hint = match (bindings.get(first), third) {
            (Some(ScriptBinding::Tool(info)), None) if !FUNCTION_MEMBERS.contains(&second) => {
                Some(tool_member_hint(first, info, second, tools))
            }
            (Some(ScriptBinding::Module(server)), None) => {
                module_member_hint(first, second, server, tools)
            }
            (Some(ScriptBinding::Module(server)), Some(member)) => {
                server_tool(tools, server, second)
                    .filter(|_| !FUNCTION_MEMBERS.contains(&member))
                    .map(|info| tool_member_hint(&format!("{first}.{second}"), info, member, tools))
            }
            _ => None,
        };
        if let Some(hint) = hint {
            if !hints.contains(&hint) {
                hints.push(hint);
            }
        }
        if hints.len() == 3 {
            break;
        }
    }
    hints
}

/// Bash/zsh parameter-expansion shapes (`${!v}`, `${#arr}`, `${VAR:-default}`,
/// `${VAR%suffix}`, `${VAR/x/y}` …) that are invalid as JS template
/// substitutions. `${VAR}` alone is deliberately NOT matched — it is valid JS
/// (a substitution referencing `VAR`) and fails at runtime, not parse time.
fn bash_param_expansion_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\$\{[!#]|\$\{[A-Za-z_][A-Za-z0-9_]*[:%#/\-]").expect("static regex compiles")
    })
}

/// Best-effort extraction of the `at line N, col M` position boa appends to
/// every lexer/parser error (`col` in parser errors, `column` in lexer
/// errors). Returns `(line, Some(col))`, or `(line, None)` if only the line
/// is present, or `None` when the message carries no position at all.
fn parse_error_position(message: &str) -> Option<(usize, Option<usize>)> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"at line (\d+)(?:, col(?:umn)? (\d+))?").expect("static regex compiles")
    });
    let caps = re.captures(message)?;
    let line = caps.get(1)?.as_str().parse().ok()?;
    let col = caps.get(2).and_then(|m| m.as_str().parse().ok());
    Some((line, col))
}

/// Byte offset of a 1-based `(line, col)` position in `code`, clamped to the
/// line's length. Column is treated as a character count (boa counts code
/// points); payloads are overwhelmingly ASCII, and the span check below only
/// needs the position to land on the right side of a backtick.
fn line_col_to_offset(code: &str, line: usize, col: usize) -> usize {
    let mut offset = 0;
    for (idx, text) in code.split('\n').enumerate() {
        if idx + 1 == line {
            let char_offset: usize = text
                .char_indices()
                .nth(col.saturating_sub(1))
                .map_or(text.len(), |(byte_idx, _)| byte_idx);
            return offset + char_offset;
        }
        offset += text.len() + 1;
    }
    code.len()
}

/// Whether the parse error's reported position falls within the source's
/// outermost backtick pair — the territory a template-literal payload
/// occupies, *including* the code a breakout backtick spills the payload into
/// (the "got 'prefers' in object literal" class lexes as plain JS between two
/// payload backticks). An error before the first or after the last backtick
/// cannot be the payload's fault. Falls back to line granularity when the
/// message carries no column, and stays quiet when it carries no position.
fn error_within_outermost_template(code: &str, message: &str) -> bool {
    let (Some(first), Some(last)) = (code.find('`'), code.rfind('`')) else {
        return false;
    };
    let Some((line, col)) = parse_error_position(message) else {
        return false;
    };
    match col {
        Some(col) => {
            let offset = line_col_to_offset(code, line, col);
            first <= offset && offset <= last
        }
        None => {
            let line_of =
                |offset: usize| code.bytes().take(offset).filter(|&b| b == b'\n').count() + 1;
            line_of(first) <= line && line <= line_of(last)
        }
    }
}

/// Evidence gate for the #23 hint. Each arm requires the failure to actually
/// sit in embedded-payload territory — the mere *presence* of `String.raw`
/// (or any unterminated string) is not enough, so a valid `String.raw`
/// template plus an unrelated syntax error elsewhere passes through unhinted.
///
/// 1. Boa itself locates the error in a template literal (parser context
///    `in template literal`, lexer `unterminated template literal`).
/// 2. `unterminated string literal`, corroborated by embedded-payload
///    evidence: a heredoc marker (`<<`), bash-style parameter expansion, or
///    the error position inside the outermost template span. A short
///    missing-quote typo has none of these.
/// 3. A message naming neither, but whose reported position falls within the
///    outermost backtick pair of a source that visibly embeds a payload
///    (`String.raw`, or a backtick template with bash-style expansion).
fn parse_error_is_embedded_payload_shaped(code: &str, message: &str) -> bool {
    if message.contains("template literal") {
        return true;
    }
    if message.contains("unterminated string literal") {
        return code.contains("<<")
            || bash_param_expansion_regex().is_match(code)
            || error_within_outermost_template(code, message);
    }
    let source_embeds_payload = code.contains("String.raw")
        || (code.contains('`') && bash_param_expansion_regex().is_match(code));
    source_embeds_payload && error_within_outermost_template(code, message)
}

/// Parse-time analogue of [`annotate_opaque_js_error`] (issue #23).
///
/// The dominant parse failure in real sessions is a shell/CSS/markdown payload
/// embedded in a template literal — usually behind `String.raw`, which the
/// model believes makes the payload inert. It does not: `String.raw` only
/// preserves backslash escapes; every `${…}` is still parsed as a JS
/// expression (so bash's `${!v:-}` is a syntax error) and any backtick in the
/// payload terminates the literal, dumping the rest of the payload into JS
/// context (the "got 'prefers' in object literal" class of error). Boa's raw
/// message names none of this, so the model retried the identical form.
///
/// Triggers only on evidence the failure is *within* a template literal or
/// embedded payload (see [`parse_error_is_embedded_payload_shaped`]).
/// Unrelated parse errors pass through untouched — including an ordinary typo
/// in a script that also happens to use `String.raw` correctly.
fn annotate_parse_error(code: &str, message: &str) -> String {
    // F07 (live 2026-10-12, ministral-3:8b, the factorial task): six scripts
    // in a row embedded the Python file as `file_text: """#!/usr/bin/env
    // python3 …"""` and failed with the bare "unterminated string literal"
    // until the loop guard stopped the turn. JavaScript has no triple quotes:
    // `""` is an empty string and the third quote opens one that a newline
    // ends. Said only when the script really contains a triple quote.
    if message.contains("unterminated string literal")
        && (code.contains("\"\"\"") || code.contains("'''"))
    {
        return format!(
            "{message}. JavaScript has no triple-quoted strings: in `\"\"\"…\"\"\"` the first \
             two quotes are an empty string and the third opens a string that the next line \
             break ends. Put multi-line text in a template literal (`…`, with any backtick or \
             ${{ inside it escaped as \\` and \\${{) or in a quoted string with \\n escapes."
        );
    }
    // F13 rerun (GLM 4.7 Flash, 2026-10-12): three scripts ended in
    // `return { … }` and failed with the bare "unexpected token 'return'".
    if message.contains("unexpected token 'return'") {
        return format!(
            "{message}. A script runs as a module, and its top level cannot `return`. Pass the \
             value to record_result(value) instead; for several values, record_result({{ first, \
             second }})."
        );
    }
    if !parse_error_is_embedded_payload_shaped(code, message) {
        return message.to_string();
    }
    format!(
        "{message}. The script likely embeds shell/CSS/markdown text in a template \
         literal. String.raw does NOT make ${{…}} literal: every ${{…}} in ANY template \
         literal (String.raw included) is parsed as a JavaScript expression, and a \
         backtick inside the payload terminates the literal early. To emit a literal \
         dollar-brace write ${{\"$\"}}{{VAR}}, or avoid the template entirely: pass the \
         payload as a plain quoted JS string with \\n escapes, or write it to a file \
         with developer/text_editor (write) and run that file via developer/shell."
    )
}

/// Module loader for the sandbox.
///
/// Specifiers are extension (server) names, matched **verbatim** — there is no
/// filesystem behind this loader and no path semantics, so `boa`'s own
/// [`MapModuleLoader`](boa_engine::module::MapModuleLoader) (which resolves keys
/// as `PathBuf`s) is deliberately not used.
///
/// Its reason to exist is the miss path. `MapModuleLoader` answers an unknown
/// specifier with a bare `TypeError: Module could not be found.` — it names
/// neither the module that failed nor the ones that would have worked, so a model
/// that guessed `"fs"` has nothing to correct against and guesses again. This
/// loader answers with the failing name, the exact importable set, and the
/// correct primitive for the guess it most likely made.
#[derive(Debug, Default)]
struct ToolModuleLoader {
    modules: std::cell::RefCell<BTreeMap<String, Module>>,
}

/// Key the user's own script is registered under. Excluded from the "available
/// modules" list in errors — it is an implementation detail, not something to import.
const MAIN_MODULE_KEY: &str = "__main__";

/// Standard-library specifiers a model reaches for out of Node/browser habit,
/// none of which exist here. Named explicitly in the error so the correction is
/// unambiguous rather than a guess at what "available modules" implies.
const NON_EXISTENT_STDLIB_MODULES: &[&str] = &[
    "fs",
    "fs/promises",
    "node:fs",
    "path",
    "node:path",
    "os",
    "node:os",
    "child_process",
    "node:child_process",
    "http",
    "https",
    "util",
    "crypto",
    "process",
];

impl ToolModuleLoader {
    fn insert(&self, specifier: impl Into<String>, module: Module) {
        self.modules.borrow_mut().insert(specifier.into(), module);
    }

    /// Importable module names, sorted, excluding the user's own script.
    fn available(&self) -> Vec<String> {
        self.modules
            .borrow()
            .keys()
            .filter(|name| name.as_str() != MAIN_MODULE_KEY)
            .cloned()
            .collect()
    }

    fn not_found_error(&self, specifier: &str) -> JsError {
        JsError::from_native(
            JsNativeError::typ()
                .with_message(module_not_found_message(specifier, &self.available())),
        )
    }
}

/// Build the actionable "module not found" message.
///
/// Kept free-standing so the exact wording is unit-testable without standing up a
/// JS context.
fn module_not_found_message(specifier: &str, available: &[String]) -> String {
    let mut message = format!("Module \"{specifier}\" could not be found.");

    // A case-only miss ("Developer") is a different mistake from an invented name
    // and deserves a different correction, so check for it first.
    if let Some(matched) = available
        .iter()
        .find(|name| name.eq_ignore_ascii_case(specifier))
    {
        message.push_str(&format!(
            " Did you mean \"{matched}\"? Module names are case-sensitive."
        ));
    } else if NON_EXISTENT_STDLIB_MODULES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(specifier))
    {
        message.push_str(
            " This sandbox has no Node.js or browser standard library, so there is no \
             \"fs\", \"path\", \"os\", \"child_process\", \"http\", or \"fetch\".",
        );
        // Only point at `developer` when it is actually importable here. The
        // two extensions are independently toggleable — code_execution is
        // force-injected as a platform extension while developer is an ordinary
        // one the user can switch off — so recommending it unconditionally can
        // send the model straight into a second "module not found" for the very
        // module we told it to use, which is the retry loop this message exists
        // to break.
        if available.iter().any(|name| name == "developer") {
            message.push_str(
                " For filesystem and command work import from \"developer\" instead: \
                 import { shell, text_editor } from \"developer\";",
            );
        }
    }

    if available.is_empty() {
        message.push_str(" No modules are importable in this session.");
    } else {
        message.push_str(&format!(
            " Importable modules are exactly: {}. Nothing else can be imported. \
             Outside execute_code, call the top-level tool code_execution__search_modules \
             to find the tool you need, or code_execution__read_module with \
             module_path=\"<module>\" to list its tools. These are not JavaScript \
             globals, and code_execution is not an importable module.",
            available.join(", ")
        ));
    }

    message
}

impl ModuleLoader for ToolModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        _referrer: Referrer,
        specifier: JsString,
        _context: &std::cell::RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let name = specifier.to_std_string_escaped();
        let found = self.modules.borrow().get(&name).cloned();
        found.ok_or_else(|| self.not_found_error(&name))
    }
}

/// A tool's result as the script receives it: a parsed object or array when
/// the result is a JSON object or array, and the result's text, as a string,
/// otherwise. A parsed result still reads as that text wherever the script
/// turns it into a string ([`reads_as_its_text`]).
///
/// ⚠ A JSON *scalar* is text, not a parsed value. A command that prints a
/// number prints text: `python3 factorial.py 5` hands the script `"120\n"`,
/// not the number 120. Parsing scalars made the same tool return different
/// kinds by VALUE: `120\n` became a number and `2432902008176640000\n`
/// (above 2^53) had to stay text to keep its digits (F13 rerun, GLM 4.7
/// Flash, 2026-10-12, where 20! came back as `2.43290200817664e+18`). Two
/// live models were then shown `out5: 120` beside
/// `out20: "2432902008176640000\n"`, `out5.trim()` threw on one and worked on
/// the other, and a hint that `shell` returns a string was false for exactly
/// the outputs that parsed (review of PR #393, reproduced). One rule for every
/// scalar keeps each tool's results one kind, every digit intact, and
/// `String`/`Number`/`.trim()` working as they would in any JavaScript.
fn parse_result_to_js(result: &str, ctx: &mut Context) -> JsValue {
    match serde_json::from_str::<serde_json::Value>(result) {
        Ok(value @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) => {
            match JsValue::from_json(&value, ctx) {
                Ok(parsed) => {
                    reads_as_its_text(&parsed, result, ctx);
                    parsed
                }
                Err(_) => JsValue::from(js_string!(result)),
            }
        }
        Ok(_) | Err(_) => JsValue::from(js_string!(result)),
    }
}

/// Make a parsed result read as the tool's own text wherever JavaScript turns
/// it into a string: `String(out)`, `` `${out}` ``, `"" + out` and
/// `JSON.parse(out)`, which converts its argument to a string first.
///
/// A tool's description can promise text (the shell's "a single string"), while a JSON
/// object or array reaches the script parsed. Chat 06 of the agentic layer
/// runs (2026-12-18, Versa) parsed a command's JSON list with
/// `JSON.parse(out)` and `String(out)`, and both read
/// "[object Object],[object Object]". With this, the fields read as before
/// and the text reads as the tool's output, so both promises hold. Only the
/// top-level value gets it; a nested object is an ordinary one.
///
/// ⚠ The `toString` sits on a prototype of its own, between the value and
/// `Object.prototype` (or `Array.prototype`), never on the value: Boa's
/// `JsValue::to_json`, which `record_result` and every tool call's arguments
/// go through, writes all of an object's own properties, enumerable or not,
/// so an own `toString` would appear in the recorded result and in the next
/// call's arguments. If the property cannot be defined the value is left as
/// it was.
fn reads_as_its_text(value: &JsValue, text: &str, ctx: &mut Context) {
    let Some(object) = value.as_object() else {
        return;
    };
    let between = JsObject::with_null_proto();
    between.set_prototype(object.prototype());
    let to_string = NativeFunction::from_copy_closure_with_captures(
        |_this, _args, text: &JsString, _ctx| Ok(JsValue::from(text.clone())),
        js_string!(text),
    )
    .to_js_function(ctx.realm());
    let defined = between.define_property_or_throw(
        js_string!("toString"),
        PropertyDescriptor::builder()
            .value(to_string)
            .writable(true)
            .enumerable(false)
            .configurable(true),
        ctx,
    );
    if defined.is_err() {
        return;
    }
    let string = js_string!(text);
    let Ok(boxed) = JsValue::from(string.clone()).to_object(ctx) else {
        return;
    };
    for name in [
        "split",
        "includes",
        "match",
        "trim",
        "startsWith",
        "endsWith",
        "indexOf",
        "slice",
        "replace",
        "toLowerCase",
    ] {
        let key = js_string!(name);
        if object.has_property(key.clone(), ctx).unwrap_or(true) {
            continue;
        }
        let Ok(function) = boxed.get(key.clone(), ctx) else {
            continue;
        };
        let Some(function) = function.as_callable() else {
            continue;
        };
        let method = NativeFunction::from_copy_closure_with_captures(
            |_this, args, (function, text): &(JsObject, JsString), ctx| {
                function.call(&JsValue::from(text.clone()), args, ctx)
            },
            (function, string.clone()),
        )
        .to_js_function(ctx.realm());
        let _ = between.define_property_or_throw(
            key,
            PropertyDescriptor::builder()
                .value(method)
                .writable(true)
                .enumerable(false)
                .configurable(true),
            ctx,
        );
    }
    object.set_prototype(Some(between));
}

/// The first [`MAX_NAMED_FIELDS`] own field names of a parsed result that a
/// script can write as `value.name`, in the object's own order.
fn plain_field_names(object: &JsObject, ctx: &mut Context) -> Vec<String> {
    static PLAIN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let plain = PLAIN
        .get_or_init(|| Regex::new(r"^[A-Za-z_$][\w$]{0,39}$").expect("static regex compiles"));
    let Ok(keys) = object.own_property_keys(ctx) else {
        return Vec::new();
    };
    keys.iter()
        .filter_map(|key| match key {
            boa_engine::property::PropertyKey::String(name) => Some(name.to_std_string_escaped()),
            _ => None,
        })
        .filter(|name| plain.is_match(name))
        .take(MAX_NAMED_FIELDS)
        .collect()
}

/// Where `value` holds `undefined`, the way `record_result` serialises it:
/// `""` for the value itself, `outputN5` for a property, `out.stdout` and
/// `items[0]` deeper down. An object's undefined property is left out of
/// the JSON and an array's becomes `null`, so these are exactly the values
/// the recorded result does not show.
///
/// Read off each object's own data properties, as Boa's `to_json` reads them,
/// so no getter runs. Bounded in depth, in properties visited and in paths
/// returned, because a script may record anything.
fn undefined_paths(value: &JsValue, ctx: &mut Context) -> Vec<String> {
    let mut found = Vec::new();
    let mut budget = 2_000usize;
    collect_undefined_paths(value, "", 0, ctx, &mut budget, &mut found);
    found
}

fn collect_undefined_paths(
    value: &JsValue,
    path: &str,
    depth: usize,
    ctx: &mut Context,
    budget: &mut usize,
    found: &mut Vec<String>,
) {
    const MAX_PATHS: usize = 8;
    const MAX_DEPTH: usize = 4;
    if found.len() >= MAX_PATHS || *budget == 0 {
        return;
    }
    *budget -= 1;
    if value.is_undefined() {
        found.push(path.to_string());
        return;
    }
    if depth >= MAX_DEPTH {
        return;
    }
    let Some(object) = value.as_object() else {
        return;
    };
    if object.is_callable() {
        return;
    }
    let Ok(keys) = object.own_property_keys(ctx) else {
        return;
    };
    let is_array = object.is_array();
    for key in keys {
        let name = match &key {
            boa_engine::property::PropertyKey::Index(index) if is_array => {
                format!("{path}[{}]", index.get())
            }
            boa_engine::property::PropertyKey::Index(index) => {
                join_property_path(path, &index.get().to_string())
            }
            boa_engine::property::PropertyKey::String(name) => {
                join_property_path(path, &name.to_std_string_escaped())
            }
            boa_engine::property::PropertyKey::Symbol(_) => continue,
        };
        let child = object
            .borrow()
            .properties()
            .get(&key)
            .and_then(|descriptor| descriptor.value().cloned());
        if let Some(child) = child {
            collect_undefined_paths(&child, &name, depth + 1, ctx, budget, found);
        }
        if found.len() >= MAX_PATHS || *budget == 0 {
            return;
        }
    }
}

fn join_property_path(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}.{name}")
    }
}

fn js_string_exceeds_limit(value: &JsValue, limit: usize) -> bool {
    value.as_string().is_some_and(|string| string.len() > limit)
}

fn serialize_json_limited<T: Serialize>(
    value: &T,
    limit: usize,
    label: &str,
    pretty: bool,
) -> Result<String, String> {
    struct LimitedWriter {
        bytes: Vec<u8>,
        limit: usize,
    }

    impl std::io::Write for LimitedWriter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            if self.bytes.len().saturating_add(buffer.len()) > self.limit {
                return Err(std::io::Error::other("serialized value exceeds limit"));
            }
            self.bytes.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut writer = LimitedWriter {
        bytes: Vec::new(),
        limit,
    };
    let serialized = if pretty {
        let mut serializer = serde_json::Serializer::pretty(&mut writer);
        value.serialize(&mut serializer)
    } else {
        serde_json::to_writer(&mut writer, value)
    };
    serialized.map_err(|_| format!("{label} exceeds the {limit} byte limit"))?;
    String::from_utf8(writer.bytes).map_err(|error| error.to_string())
}

/// `value` as JSON, with its whole numbers written as whole numbers.
///
/// JavaScript has one number type, and Boa keeps some whole values (`-1`,
/// `parseInt("131")`, `6 / 2`) as floats, which serialise as `-1.0`. A server
/// whose parameter is an integer refuses that. Every value that leaves a script
/// goes through here.
fn script_json(value: &JsValue, ctx: &mut Context) -> JsResult<Option<Value>> {
    let mut json = value.to_json(ctx)?;
    if let Some(json) = &mut json {
        whole_numbers_as_integers(json);
    }
    Ok(json)
}

/// The limits a script is written around, as `execute_code`'s description ends.
/// A script that meets one half way has already done part of its work. They are
/// said once, here, because the description is sent with every request.
fn script_limits() -> String {
    format!(
        "\nScript limits: {MAX_JS_TOOL_CALLS} tool calls, {} MiB of arguments per call, {} s for \
         sleep(seconds) plus wait_for. Read large data in big pages.\n",
        MAX_JS_TOOL_ARGUMENT_BYTES / (1024 * 1024),
        wait::SCRIPT_WAIT_BUDGET_SECS,
    )
}

/// The names of the tools `catalogue` annotates as read-only.
fn read_only_tools(catalogue: &[McpTool]) -> BTreeSet<String> {
    catalogue
        .iter()
        .filter(|tool| is_read_only(tool))
        .map(|tool| tool.name.to_string())
        .collect()
}

/// Whether the server says that calling `tool` changes nothing.
fn is_read_only(tool: &McpTool) -> bool {
    tool.annotations
        .as_ref()
        .and_then(|annotations| annotations.read_only_hint)
        == Some(true)
}

/// Rewrite every float that holds a whole number a double represents exactly
/// (`Number.MAX_SAFE_INTEGER`) as an integer; `-0` becomes `0`.
fn whole_numbers_as_integers(value: &mut Value) {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    match value {
        Value::Number(number) if number.is_f64() => {
            if let Some(float) = number.as_f64() {
                if float.fract() == 0.0 && float.abs() <= MAX_SAFE_INTEGER {
                    *number = serde_json::Number::from(float as i64);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(whole_numbers_as_integers),
        Value::Object(fields) => fields.values_mut().for_each(whole_numbers_as_integers),
        _ => {}
    }
}

fn tool_arguments(value: &JsValue, ctx: &mut Context) -> JsResult<String> {
    if js_string_exceeds_limit(value, MAX_JS_TOOL_ARGUMENT_BYTES) {
        return Err(JsNativeError::error()
            .with_message(format!(
                "Tool arguments exceed the {MAX_JS_TOOL_ARGUMENT_BYTES} byte limit"
            ))
            .into());
    }
    let arguments = script_json(value, ctx)
        .map_err(|error| JsNativeError::error().with_message(error.to_string()))?
        .unwrap_or(Value::Object(JsonObject::new()));
    serialize_json_limited(
        &arguments,
        MAX_JS_TOOL_ARGUMENT_BYTES,
        "Tool arguments",
        false,
    )
    .map_err(|error| JsNativeError::error().with_message(error).into())
}

fn create_tool_function(full_tool_name: String) -> NativeFunction {
    NativeFunction::from_copy_closure_with_captures(
        |_this, args, full_name: &String, ctx| {
            let args_value = args.first().cloned().unwrap_or(JsValue::undefined());
            let args_str = tool_arguments(&args_value, ctx)?;
            let (tx, rx) = tokio::sync::oneshot::channel();

            CALL_TX
                .with(|call_tx| {
                    call_tx
                        .borrow()
                        .as_ref()
                        .and_then(|sender| sender.send((full_name.clone(), args_str, tx)).ok())
                })
                .ok_or_else(|| JsNativeError::error().with_message("Channel unavailable"))?;

            rx.blocking_recv()
                .map_err(|e| ScriptFailure::from(e.to_string()))
                .and_then(|r| r)
                .map(|result| {
                    let value = parse_result_to_js(&result, ctx);
                    let parsed = value.as_object().map(|object| {
                        if object.is_array() {
                            None
                        } else {
                            Some(plain_field_names(&object, ctx))
                        }
                    });
                    RESULT_KINDS.with(|kinds| {
                        let mut kinds = kinds.borrow_mut();
                        let kinds = kinds.entry(full_name.clone()).or_default();
                        match parsed {
                            None => kinds.text = true,
                            Some(None) => {
                                kinds.parsed = true;
                                kinds.array = true;
                            }
                            Some(Some(fields)) => {
                                kinds.parsed = true;
                                if !kinds.object {
                                    kinds.fields = fields;
                                }
                                kinds.object = true;
                            }
                        }
                    });
                    value
                })
                .map_err(|error| error.into_js_error(ctx))
        },
        full_tool_name,
    )
}

/// Send one request down the script's call channel and block until the tool
/// handler answers it. What a catalogue binding, `sleep()` and `wait_for()`
/// share.
fn request_from_handler(name: &str, payload: String) -> Result<String, ScriptFailure> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    CALL_TX
        .with(|call_tx| {
            call_tx
                .borrow()
                .as_ref()
                .and_then(|sender| sender.send((name.to_string(), payload, tx)).ok())
        })
        .ok_or_else(|| ScriptFailure::from("Channel unavailable".to_string()))?;
    rx.blocking_recv()
        .map_err(|e| ScriptFailure::from(e.to_string()))
        .and_then(|r| r)
}

fn sleep_too_long() -> String {
    format!(
        "sleep() waits at most {} s per call, and a script may wait {} s in all \
         (sleep() and wait_for() together); for a longer wait, use watch_job()",
        wait::MAX_SLEEP_SECS,
        wait::SCRIPT_WAIT_BUDGET_SECS
    )
}

/// Register `sleep(seconds)`, `wait_for({...})` and `watch_job({...})`, which
/// the tool handler serves (see `wait` and `watch`): a script waits on a job
/// inside one model turn, or sets a watch and ends.
fn register_wait_functions(ctx: &mut Context, tools: &[ToolInfo]) -> Result<(), String> {
    let sleep = NativeFunction::from_copy_closure(|_this, args, ctx| {
        let seconds = args
            .first()
            .cloned()
            .unwrap_or(JsValue::undefined())
            .to_number(ctx)?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(JsNativeError::typ()
                .with_message("sleep(seconds) takes a number of seconds, 0 or more")
                .into());
        }
        if seconds > wait::MAX_SLEEP_SECS as f64 {
            return Err(JsNativeError::range()
                .with_message(job_watch::advice(sleep_too_long()))
                .into());
        }
        request_from_handler(wait::SLEEP_REQUEST, seconds.to_string())
            .map(|slept| JsValue::from(slept.parse::<f64>().unwrap_or(seconds)))
            .map_err(|error| error.into_js_error(ctx))
    });
    ctx.register_global_callable(js_string!("sleep"), 1, sleep)
        .map_err(|e| format!("Failed to register sleep: {e}"))?;

    let importable: Vec<String> = tools.iter().map(|tool| tool.full_name.clone()).collect();
    let wait_for = NativeFunction::from_copy_closure_with_captures(
        |_this, args, importable: &Vec<String>, ctx| {
            let spec = args.first().cloned().unwrap_or(JsValue::undefined());
            let spec = script_json(&spec, ctx)
                .map_err(|e| JsNativeError::error().with_message(e.to_string()))?
                .unwrap_or(Value::Null);
            let tool = spec.get("tool").and_then(Value::as_str).unwrap_or_default();
            // The same reach a binding has: only a tool this script could import.
            let by_job_id = spec.get("job_id").and_then(Value::as_str).is_some() && tool.is_empty();
            if !by_job_id && !importable.iter().any(|name| name == tool) {
                return Err(JsNativeError::error()
                    .with_message(format!(
                        "wait_for: `{tool}` is not a tool this script can call. Name a tool \
                         from the importable modules by its full name, server__tool."
                    ))
                    .into());
            }
            let payload =
                serialize_json_limited(&spec, MAX_JS_TOOL_ARGUMENT_BYTES, "wait_for spec", false)
                    .map_err(|error| JsNativeError::error().with_message(error))?;
            let report = request_from_handler(wait::WAIT_REQUEST, payload)
                .map_err(|error| error.into_js_error(ctx))?;
            let Ok(wire) = serde_json::from_str::<Value>(&report) else {
                return Ok(JsValue::from(js_string!(report)));
            };
            let report = JsValue::from_json(&wire, ctx)
                .unwrap_or_else(|_| JsValue::from(js_string!(report)));
            if let Some(message) = wire.get("check_error").and_then(Value::as_str) {
                let provenance = wire.get("check_error_provenance").and_then(|error| {
                    Some(ErrorProvenance {
                        kind: ToolErrorKind::parse(error.get("kind")?.as_str()?)?,
                        retryable: error.get("retryable")?.as_bool()?,
                    })
                });
                let error = ScriptFailure {
                    message: message.to_owned(),
                    provenance,
                    recorded: None,
                    refused: None,
                }
                .into_js_error(ctx);
                if let Some(object) = error.to_opaque(ctx).as_object() {
                    object.create_data_property_or_throw(js_string!("wait_report"), report, ctx)?;
                }
                return Err(error);
            }
            Ok(report)
        },
        importable,
    );
    ctx.register_global_callable(js_string!("wait_for"), 1, wait_for)
        .map_err(|e| format!("Failed to register wait_for: {e}"))?;
    if job_watch::offered() {
        register_watch_job_function(ctx, tools)?;
    }
    Ok(())
}

fn register_watch_job_function(ctx: &mut Context, tools: &[ToolInfo]) -> Result<(), String> {
    let importable: Vec<String> = tools.iter().map(|tool| tool.full_name.clone()).collect();
    let watch_job = NativeFunction::from_copy_closure_with_captures(
        |_this, args, importable: &Vec<String>, ctx| {
            let spec = args.first().cloned().unwrap_or(JsValue::undefined());
            let spec = script_json(&spec, ctx)
                .map_err(|e| JsNativeError::error().with_message(e.to_string()))?
                .unwrap_or(Value::Null);
            let tool = spec.get("tool").and_then(Value::as_str).unwrap_or_default();
            let by_job_id = spec.get("job_id").and_then(Value::as_str).is_some() && tool.is_empty();
            if spec.get("cancel").and_then(Value::as_str).is_none()
                && !by_job_id
                && !importable.iter().any(|name| name == tool)
            {
                return Err(JsNativeError::error()
                    .with_message(format!(
                        "watch_job: `{tool}` is not a tool this script can call. Name a tool \
                         from the importable modules by its full name, server__tool."
                    ))
                    .into());
            }
            let payload =
                serialize_json_limited(&spec, MAX_JS_TOOL_ARGUMENT_BYTES, "watch_job spec", false)
                    .map_err(|error| JsNativeError::error().with_message(error))?;
            request_from_handler(wait::WATCH_REQUEST, payload)
                .map(|report| parse_result_to_js(&report, ctx))
                .map_err(|error| error.into_js_error(ctx))
        },
        importable,
    );
    ctx.register_global_callable(js_string!("watch_job"), 1, watch_job)
        .map_err(|e| format!("Failed to register watch_job: {e}"))?;
    Ok(())
}

/// What a script that ran to its end handed back.
#[derive(Debug)]
struct ScriptOutput {
    /// What `record_result` was last given, serialised, or `undefined`.
    text: String,
    /// Whether the script called `record_result` at all. `false` and `true`
    /// with `record_result(undefined)` print the same `text`, and only the
    /// first means the script never tried to hand anything back.
    recorded: bool,
    /// Where the value last passed to `record_result` held `undefined`
    /// ([`undefined_paths`]): the values the recorded result cannot show.
    undefined: Vec<String>,
    /// [`string_result_member_hints`] for a script that ran to its END,
    /// computed only when [`Self::undefined`] says the recorded value really
    /// lost something.
    ///
    /// Reading a property a string lacks only throws when something is then
    /// called on it (`result5.stdout.trim()`, F13). Read and passed straight
    /// to `record_result`, it is a silent `undefined`, and an object of
    /// undefined values serialises as `{}`. Measured (2026-10-12 rerun,
    /// ministral-3:8b on Ollama, the factorial task): both `shell` runs
    /// returned their output (9 and 26 bytes, `5! = 120` and 20!), the script
    /// recorded `{ outputN5: result5.output, outputN20: result20.output }`,
    /// and the model was shown `Result: {}` ten times with nothing saying
    /// why, until the task hit its 1,800-second limit.
    ///
    /// ⚠ Gated on what `record_result` was given, not on the source alone: a
    /// script whose recorded value is complete must never be told its values
    /// were undefined. Before the gate, a correct script that reassigned
    /// `lines = lines.split("\n")` and recorded `lines.filter(…)`, or that read
    /// `info.name` off a call whose result was JSON, was told exactly that
    /// (review of `acbefe5a`, 2026-10-12, reproduced) — the opposite of what
    /// these notes exist for, which is to stop a model redoing correct work.
    string_reads: Vec<String>,
}

/// What the model is told about a script that ran to its end: the recorded
/// result, plus what it needs when that result cannot show what the script's
/// tool calls returned.
fn script_result_text(output: &ScriptOutput, calls: usize) -> String {
    // F13 rerun (GLM 4.7 Flash, 2026-10-12): scripts that ran both
    // factorial commands but handed nothing to `record_result`
    // came back as a bare "Result: undefined", and the model ran
    // them again and again, unable to see what they printed.
    let mut text = if !output.recorded && calls > 0 {
        format!(
            "Result: {}\nThe script's {calls} tool call(s) completed successfully, \
             so there is no need to run them again. It did not call record_result, \
             so nothing they returned was passed back: to see a value, pass it to \
             record_result(value), for example record_result({{ first, second }}).",
            output.text
        )
    } else {
        format!("Result: {}", output.text)
    };
    // Said only when the recorded value really lost something, and then only
    // when the reason is known (a string's missing property) or the result
    // shows nothing at all. An optional field left undefined on purpose in an
    // otherwise full result is not worth a sentence.
    let shows_nothing = matches!(output.text.trim(), "{}" | "undefined");
    if output.recorded
        && !output.undefined.is_empty()
        && (!output.string_reads.is_empty() || shows_nothing)
    {
        let lead = if calls > 0 {
            format!("The script's {calls} tool call(s) completed successfully, but record_result")
        } else {
            "record_result".to_string()
        };
        text.push_str(&format!(
            "\n{lead} was given undefined{}, and it cannot show an undefined value: it leaves \
             one out of an object (an object holding only undefined values shows as {{}}) and \
             writes null for one in an array.",
            undefined_subject(&output.undefined)
        ));
        if !output.string_reads.is_empty() {
            text.push(' ');
            text.push_str(&output.string_reads.join(" "));
        }
    }
    text
}

/// `""` when the recorded value itself was undefined, else " for `a`, `b` and
/// `c`".
fn undefined_subject(paths: &[String]) -> String {
    if paths.iter().any(String::is_empty) {
        return String::new();
    }
    let mut named: Vec<String> = paths.iter().map(|path| format!("`{path}`")).collect();
    match named.len() {
        0 => String::new(),
        1 => format!(" for {}", named[0]),
        _ => {
            let last = named.pop().unwrap_or_default();
            format!(" for {} and {last}", named.join(", "))
        }
    }
}

/// [`run_js_script`]'s text alone: what the engine-level tests compare.
#[cfg(test)]
fn run_js_module(
    code: &str,
    tools: &[ToolInfo],
    call_tx: mpsc::UnboundedSender<ToolCallRequest>,
) -> Result<String, String> {
    run_js_script(code, tools, call_tx)
        .map(|output| output.text)
        .map_err(|error| error.message)
}

fn run_js_script(
    code: &str,
    tools: &[ToolInfo],
    call_tx: mpsc::UnboundedSender<ToolCallRequest>,
) -> Result<ScriptOutput, ScriptFailure> {
    if code.len() > MAX_JS_SOURCE_BYTES {
        return Err(format!(
            "JavaScript source exceeds the {} byte limit",
            MAX_JS_SOURCE_BYTES
        )
        .into());
    }
    install_js_panic_hook();
    CALL_TX.with(|tx| *tx.borrow_mut() = Some(call_tx));
    RESULT_CELL.with(|cell| *cell.borrow_mut() = None);
    clear_result_records();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_js_module_inner(code, tools)
    }))
    .unwrap_or_else(|payload| {
        let message =
            panic_payload_message(payload.as_ref()).unwrap_or("unknown JavaScript engine panic");
        if message == BOA_RUNTIME_LIMIT_PANIC {
            Err("JavaScript execution limit exceeded".to_string().into())
        } else {
            Err(format!("JavaScript engine failure: {message}").into())
        }
    });
    CALL_TX.with(|tx| *tx.borrow_mut() = None);
    let recorded = RESULT_CELL.with(|cell| cell.borrow_mut().take());
    clear_result_records();
    result.map_err(|failure| ScriptFailure {
        recorded,
        ..failure
    })
}

/// Forget what the last run's tools returned and what it recorded.
fn clear_result_records() {
    RESULT_KINDS.with(|kinds| kinds.borrow_mut().clear());
    RECORDED_UNDEFINED.with(|paths| paths.borrow_mut().clear());
    TOOL_ERROR_OBJECTS.with(|objects| objects.borrow_mut().clear());
    parallel::clear_bindings();
}

fn rejected_tool_error_provenance(value: &JsValue) -> Option<ErrorProvenance> {
    value.as_object().and_then(|rejected| {
        TOOL_ERROR_OBJECTS.with(|objects| {
            objects.borrow().iter().find_map(|(object, provenance)| {
                JsObject::equals(object, &rejected).then_some(*provenance)
            })
        })
    })
}

fn module_tools_by_server(tools: &[ToolInfo]) -> BTreeMap<&str, Vec<&ToolInfo>> {
    let mut by_server: BTreeMap<&str, Vec<&ToolInfo>> = BTreeMap::new();
    for tool in tools {
        by_server.entry(&tool.server_name).or_default().push(tool);
    }

    // Saved scripts can import the former figure server. Export only its original
    // tools, already filtered by this chat's grants, and dispatch by canonical name.
    if let Some(renderer) = by_server.get("a2ui") {
        let legacy = renderer
            .iter()
            .copied()
            .filter(|tool| {
                crate::config::extensions::LEGACY_FIGURE_TOOLS.contains(&tool.tool_name.as_str())
            })
            .collect::<Vec<_>>();
        if !legacy.is_empty() {
            for alias in ["autovisualiser", "autovisualizer"] {
                by_server.entry(alias).or_insert_with(|| legacy.clone());
            }
        }
    }
    by_server
}

fn run_js_module_inner(code: &str, tools: &[ToolInfo]) -> Result<ScriptOutput, ScriptFailure> {
    let loader = Rc::new(ToolModuleLoader::default());
    let mut ctx = Context::builder()
        .module_loader(loader.clone())
        .host_hooks(Rc::new(SandboxHooks))
        .build()
        .map_err(|e| format!("Failed to create JS context: {e}"))?;
    let limits = ctx.runtime_limits_mut();
    limits.set_loop_iteration_limit(MAX_JS_LOOP_ITERATIONS);
    limits.set_recursion_limit(MAX_JS_RECURSION);
    limits.set_stack_size_limit(MAX_JS_STACK);
    ctx.eval(Source::from_bytes(TO_FIXED))
        .map_err(|e| format!("Failed to prepare the JS context: {e}"))?;

    let record_result = NativeFunction::from_copy_closure(|_this, args, ctx| {
        let value = args.first().cloned().unwrap_or(JsValue::undefined());
        if js_string_exceeds_limit(&value, MAX_JS_RESULT_BYTES) {
            return Err(JsNativeError::error()
                .with_message(format!(
                    "JavaScript result exceeds the {MAX_JS_RESULT_BYTES} byte limit"
                ))
                .into());
        }
        let result_str = match script_json(&value, ctx).ok().flatten() {
            Some(json) => {
                serialize_json_limited(&json, MAX_JS_RESULT_BYTES, "JavaScript result", true)
                    .map_err(|error| JsNativeError::error().with_message(error))?
            }
            None => value.display().to_string(),
        };
        let undefined = undefined_paths(&value, ctx);
        RESULT_CELL.with(|cell| *cell.borrow_mut() = Some(result_str));
        RECORDED_UNDEFINED.with(|paths| *paths.borrow_mut() = undefined);
        Ok(value)
    });

    ctx.register_global_callable(js_string!("record_result"), 1, record_result)
        .map_err(|e| format!("Failed to register record_result: {e}"))?;
    register_wait_functions(&mut ctx, tools)?;
    parallel::register(&mut ctx)
        .map_err(|error| format!("Failed to register parallel: {error}"))?;

    let by_server = module_tools_by_server(tools);
    for (server_name, server_tools) in &by_server {
        let module = create_server_module(server_name, server_tools, &mut ctx);
        loader.insert(*server_name, module);
    }

    let user_module = Module::parse(Source::from_bytes(code), None, &mut ctx).map_err(|e| {
        format!(
            "Parse error: {}",
            annotate_parse_error(code, &e.to_string())
        )
    })?;
    loader.insert(MAIN_MODULE_KEY, user_module.clone());

    let promise = user_module.load_link_evaluate(&mut ctx);
    ctx.run_jobs()
        .map_err(|e| format!("Job execution error: {e}"))?;

    match promise.state() {
        PromiseState::Fulfilled(_) => {
            let result = RESULT_CELL.with(|cell| cell.borrow().clone());
            let recorded = result.is_some();
            let result = result.unwrap_or_else(|| "undefined".to_string());
            if result.len() > MAX_JS_RESULT_BYTES {
                Err(format!(
                    "JavaScript result exceeds the {} byte limit",
                    MAX_JS_RESULT_BYTES
                )
                .into())
            } else {
                let undefined = if recorded {
                    RECORDED_UNDEFINED.with(|paths| paths.borrow().clone())
                } else {
                    Vec::new()
                };
                let string_reads = if undefined.is_empty() {
                    Vec::new()
                } else {
                    string_result_member_hints(code, tools, &text_only_tools())
                };
                Ok(ScriptOutput {
                    text: result,
                    recorded,
                    undefined,
                    string_reads,
                })
            }
        }
        PromiseState::Rejected(err) => Err(ScriptFailure {
            message: format!(
                "Module error: {}",
                annotate_js_error_for_script(
                    code,
                    tools,
                    &err.display().to_string(),
                    &text_only_tools(),
                    &parsed_only_tools()
                )
            ),
            provenance: rejected_tool_error_provenance(&err),
            recorded: None,
            refused: None,
        }),
        PromiseState::Pending => Err("Module evaluation did not complete".to_string().into()),
    }
}

#[derive(Clone)]
pub struct CodeExecutionClient {
    info: InitializeResult,
    context: PlatformExtensionContext,
}

#[derive(Debug, Clone, Serialize)]
struct TodoTaskRecord {
    id: String,
    title: String,
}

/// The checklist items a `todo__todo_update` call changed, for the UI's
/// executed-calls view: one record per id the call named, in the order it
/// named them, each verified against the result the Todo extension returned.
///
/// The call names its ids at the top level (`id`), in `updates[].id`, or
/// both, and the result carries them as `task` (one item) or `tasks` (a
/// batch). Only User-audience or untagged JSON content is read: the Todo
/// extension keeps that JSON for the person while the model reads a terse
/// line, and an assistant-only block is never projected into the person's
/// view. An id the result does not confirm, with a non-empty title, is left
/// out rather than guessed.
fn todo_tasks_from_result(
    tool_name: &str,
    arguments: &str,
    result: &CallToolResult,
) -> Vec<TodoTaskRecord> {
    if tool_name != "todo__todo_update" || result.is_error.unwrap_or(false) {
        return Vec::new();
    }
    let Ok(arguments) = serde_json::from_str::<Value>(arguments) else {
        return Vec::new();
    };
    let named = arguments.get("id").into_iter().chain(
        arguments
            .get("updates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|update| update.get("id")),
    );
    let mut ids: Vec<String> = Vec::new();
    // A string id only, as the request spelled it: the projection names what
    // the call asked for, never a coerced guess at it.
    for id in named.filter_map(Value::as_str) {
        let id = id.strip_prefix('#').unwrap_or(id).to_string();
        if id.is_empty() || id.len() > MAX_TODO_TASK_ID_BYTES || ids.contains(&id) {
            continue;
        }
        ids.push(id);
    }
    if ids.is_empty() {
        return Vec::new();
    }
    let mut remaining = MAX_TODO_TASK_INPUT_BYTES;
    let mut confirmed: Vec<(String, String)> = Vec::new();
    for content in result.content.iter().filter(|content| {
        content
            .audience()
            .is_none_or(|audience| audience.contains(&Role::User))
    }) {
        let RawContent::Text(text) = &content.raw else {
            continue;
        };
        let Some(left) = remaining.checked_sub(text.text.len()) else {
            return Vec::new();
        };
        remaining = left;
        let Ok(value) = serde_json::from_str::<Value>(&text.text) else {
            continue;
        };
        let tasks = value
            .get("task")
            .into_iter()
            .chain(
                value
                    .get("tasks")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .filter_map(Value::as_object);
        for task in tasks {
            let (Some(id), Some(title)) = (
                task.get("id").and_then(Value::as_str),
                task.get("text").and_then(Value::as_str),
            ) else {
                continue;
            };
            if !title.trim().is_empty() && !confirmed.iter().any(|(seen, _)| seen == id) {
                confirmed.push((id.to_string(), title.to_string()));
            }
        }
    }
    ids.into_iter()
        .filter_map(|id| {
            let (_, title) = confirmed.iter().find(|(seen, _)| *seen == id)?;
            let title = if title.len() <= MAX_TODO_TASK_TITLE_BYTES {
                title.clone()
            } else {
                truncate_record_text(title, MAX_TODO_TASK_TITLE_BYTES - '…'.len_utf8())
            };
            Some(TodoTaskRecord { id, title })
        })
        .collect()
}

/// Truncate `text` to at most `max_bytes` bytes on a char boundary, marking
/// the cut with an ellipsis. Records are UI telemetry, so a lossy-but-bounded
/// copy beats an exact-but-unbounded one.
fn truncate_record_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    // The loop above lands `end` on a char boundary, so `get` cannot fail;
    // the fallback only defends against a future edit breaking that invariant.
    format!("{}…", text.get(..end).unwrap_or_default())
}

/// A sub-call's arguments as its record keeps them (#525): every credential the
/// secret detector recognises withheld from the WHOLE text, then cut to
/// `MAX_TOOL_CALL_RECORD_TEXT_BYTES`.
///
/// The record is shown to a person (the desktop's executed calls, the
/// terminal's under `--debug`), and the dispatch path never screens it. Cut
/// first, a credential that straddles the cut leaves a prefix too short for
/// the detector to recognise afterwards. Both readings the terminal makes are
/// made here: the JSON text, where a value is recognised by its key, and each
/// decoded string, where `NAME=value` is recognised at the start of a line that
/// the text form only holds as a `\n` escape.
fn record_args(args_json: &str) -> String {
    let withhold = |text: &str| {
        crate::guardrails::secret_output::redact_text(text).map(|(withheld, _)| withheld)
    };
    let mut text = withhold(args_json).unwrap_or_else(|| args_json.to_string());
    if let Ok(mut value) = serde_json::from_str::<Value>(&text) {
        if withhold_strings(&mut value, &withhold) {
            text = value.to_string();
        }
    }
    truncate_record_text(&text, MAX_TOOL_CALL_RECORD_TEXT_BYTES)
}

/// Withhold credentials in every string inside `value`; whether any changed.
fn withhold_strings(value: &mut Value, withhold: &impl Fn(&str) -> Option<String>) -> bool {
    match value {
        Value::String(text) => match withhold(text) {
            Some(withheld) => {
                *text = withheld;
                true
            }
            None => false,
        },
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            withhold_strings(item, withhold) || changed
        }),
        Value::Object(fields) => fields.values_mut().fold(false, |changed, item| {
            withhold_strings(item, withhold) || changed
        }),
        _ => false,
    }
}

/// One executed sub-call inside an `execute_code` run (issue #28). Attached to
/// the result as `biorouter/tool-calls` META — never content — so the UI can
/// show exactly which tools ran, with which inputs, and which one failed,
/// without the records ever entering the model context.
#[derive(Debug, Clone, Serialize)]
struct ToolCallRecord {
    /// Prefixed tool name, e.g. "developer__shell".
    tool: String,
    /// The JSON arguments string, credentials withheld and then truncated to
    /// `MAX_TOOL_CALL_RECORD_TEXT_BYTES` (see [`record_args`]).
    args: String,
    /// "ok" | "error".
    status: &'static str,
    /// User-audience error text on failure (truncated), or the sanitized
    /// `tool failed (details hidden): <kind>` placeholder when the tool
    /// produced none — never assistant-audience content, which the tool
    /// deliberately kept out of the user's view.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<ErrorProvenance>,
    /// Set when the call was refused and the tool never ran, which the error
    /// text alone does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<InnerRefusal>,
    /// `tool_monitor::error_mark` of an error whose text `error` withholds, so
    /// that two different ones are not taken for one repeated failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    error_mark: Option<String>,
    /// Size of the result handed back to the script on success.
    #[serde(skip_serializing_if = "Option::is_none")]
    result_bytes: Option<usize>,
    /// Presentation-only projection of a matching, user-visible Todo result.
    #[serde(skip_serializing_if = "Option::is_none")]
    todo_task: Option<TodoTaskRecord>,
    /// The same projection for a batched `todo_update` that changed more than
    /// one item (`updates`); `todo_task` is then absent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    todo_tasks: Vec<TodoTaskRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<OperationOutcome>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    builtin_file_writer: bool,
}

impl ToolCallRecord {
    fn ok(tool: &str, args_json: &str, result_bytes: usize) -> Self {
        Self {
            tool: truncate_record_text(tool, MAX_TOOL_CALL_RECORD_NAME_BYTES),
            args: record_args(args_json),
            status: "ok",
            error: None,
            failure: None,
            refused: None,
            error_mark: None,
            result_bytes: Some(result_bytes),
            todo_task: None,
            todo_tasks: Vec::new(),
            operation: None,
            builtin_file_writer: false,
        }
    }

    /// A failed sub-call. `user_error` must be text that is already safe to
    /// show the user — User-audience (or untagged) content of the failed
    /// result. When the tool produced none, the record carries a sanitized
    /// placeholder naming only the failure class. The script-facing error
    /// string is NEVER recorded here: it is built from assistant-audience
    /// content (`assistant_tool_result_text`) that the tool deliberately kept
    /// out of the user's view, and this record renders in the user's
    /// executed-calls view.
    fn failed(tool: &str, args_json: &str, user_error: Option<&str>, kind: &'static str) -> Self {
        let error = match user_error {
            Some(text) => truncate_record_text(text, MAX_TOOL_CALL_RECORD_TEXT_BYTES),
            None => format!("tool failed (details hidden): {kind}"),
        };
        Self {
            tool: truncate_record_text(tool, MAX_TOOL_CALL_RECORD_NAME_BYTES),
            args: record_args(args_json),
            status: "error",
            error: Some(error),
            failure: Some(ErrorProvenance {
                kind: ToolErrorKind::parse(kind).unwrap_or(ToolErrorKind::ToolFailure),
                retryable: ToolErrorKind::parse(kind).is_some_and(ToolErrorKind::retryable),
            }),
            refused: None,
            error_mark: None,
            result_bytes: None,
            todo_task: None,
            todo_tasks: Vec::new(),
            operation: None,
            builtin_file_writer: false,
        }
    }

    /// [`Self::failed`] for a dispatched call, with what else is known of its
    /// error beside the text.
    fn failed_as(
        tool: &str,
        args_json: &str,
        user_error: Option<&str>,
        kind: &'static str,
        error: &ScriptFailure,
    ) -> Self {
        let mut record = Self::failed(tool, args_json, user_error, kind);
        if let Some(provenance) = error.provenance {
            record.failure = Some(provenance);
        }
        if user_error.is_none() {
            record.error_mark = Some(crate::tool_monitor::error_mark(&error.message));
        }
        record.refused_by(error.refused)
    }

    /// Mark a call that was refused. Its tool never ran, so the failure is the
    /// refusal and not one of the tool's.
    fn refused_by(mut self, refused: Option<InnerRefusal>) -> Self {
        if refused.is_some() {
            self.refused = refused;
            self.failure = Some(ErrorProvenance {
                kind: ToolErrorKind::PermissionDenied,
                retryable: false,
            });
        }
        self
    }

    /// Serialized size this record contributes to the `biorouter/tool-calls`
    /// array — what the total budget is charged. The +2 covers the record's
    /// separator and its share of the array brackets, so the sum strictly
    /// bounds the serialized array's length.
    fn serialized_bytes(&self) -> usize {
        serde_json::to_string(self)
            .map_or(MAX_TOOL_CALL_META_TOTAL_BYTES, |json| json.len())
            .saturating_add(2)
    }
}

#[derive(Default)]
struct CollectedArtifacts {
    content: Vec<Content>,
    encoded_bytes: usize,
    app_paths: Vec<String>,
    last_app_path: Option<String>,
    tool_calls: Vec<ToolCallRecord>,
    /// Serialized bytes the records in `tool_calls` occupy, charged against
    /// `MAX_TOOL_CALL_META_TOTAL_BYTES`.
    tool_call_bytes: usize,
    dropped_tool_calls: usize,
    successful_tools: BTreeSet<String>,
    /// Lines the script's successful `text_editor` edits changed, measured
    /// from their FULL arguments — a record's `args` is truncated and a record
    /// past the budget is dropped, so the records cannot be summed for this.
    code_delta: CodeDeltaTally,
    /// Status checks the poll pacing held (`tool_monitor::poll_pacing`), and
    /// for how many seconds in all. Reported once in the script's result.
    held_checks: usize,
    held_seconds: u64,
    /// What the look of each figure the script drew came to, by figure id.
    figure_looks: Vec<(String, String)>,
    /// The tools whose results put something in `content`, in the order they
    /// first did. A script that fails shows none of it ([`Self::unshown_note`]).
    shown_by: Vec<String>,
    /// The tools the chat's catalogue annotates as read-only.
    read_only_tools: BTreeSet<String>,
    /// What the completed calls that were not read-only answered, cut short,
    /// for a script that fails ([`Self::quote`]).
    quoted_answers: Vec<String>,
    quoted_answer_bytes: usize,
    /// Answers left out because the ones above filled the space.
    unquoted_answers: usize,
}

impl CollectedArtifacts {
    fn push_artifact(&mut self, artifact: &Content) -> bool {
        let bytes = artifact_content_size(artifact);
        // Every figure of one kind shares an address, so its id is compared too.
        let existing = artifact_content_uri(artifact).and_then(|uri| {
            self.content.iter().position(|content| {
                artifact_content_uri(content) == Some(uri)
                    && figure_id(content) == figure_id(artifact)
            })
        });
        let old_bytes = existing
            .map(|index| artifact_content_size(&self.content[index]))
            .unwrap_or(0);
        let next_bytes = self
            .encoded_bytes
            .saturating_sub(old_bytes)
            .saturating_add(bytes);
        if next_bytes > MAX_COLLECTED_ARTIFACT_BYTES
            || (existing.is_none() && self.content.len() >= MAX_COLLECTED_ARTIFACTS)
        {
            return false;
        }

        self.encoded_bytes = next_bytes;
        if let Some(index) = existing {
            self.content[index] = artifact.clone();
        } else {
            self.content.push(artifact.clone());
        }
        true
    }

    fn push_app_path(&mut self, path: String) {
        if self.app_paths.contains(&path) {
            self.last_app_path = Some(path);
        } else {
            if self.app_paths.len() >= MAX_COLLECTED_ARTIFACTS {
                self.app_paths.remove(0);
            }
            self.app_paths.push(path.clone());
            self.last_app_path = Some(path);
        }
    }

    /// How many of the script's tool calls completed successfully.
    fn completed_call_count(&self) -> usize {
        self.tool_calls
            .iter()
            .filter(|record| record.status == "ok")
            .count()
    }

    /// The sentence a FAILED script's error ends with when some of its tool
    /// calls had already completed, or `None` when none had.
    ///
    /// The records go to `_meta`, which the model never sees, so a script that
    /// failed after its calls succeeded read to the model exactly like one
    /// whose calls failed. Measured (2026-10-12, GLM 4.7 Flash, the factorial
    /// task): write, chmod and both runs all returned ok, the script then
    /// threw on its own `result5.stdout.trim()`, and the model — told only
    /// "TypeError: cannot convert 'null' or 'undefined' to object" — rewrote
    /// the correct file with escaped newlines and destroyed it. Names and
    /// counts, then the short quotes [`Self::quote`] kept: the id of a job that
    /// was accepted is needed again, and only the script had it.
    fn completed_calls_note(&self) -> Option<String> {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for record in self
            .tool_calls
            .iter()
            .filter(|record| record.status == "ok")
        {
            match counts.iter_mut().find(|(tool, _)| *tool == record.tool) {
                Some((_, count)) => *count += 1,
                None => counts.push((record.tool.as_str(), 1)),
            }
        }
        if counts.is_empty() {
            return None;
        }
        let listed = counts
            .iter()
            .map(|(tool, count)| match count {
                1 => format!("{tool} once"),
                count => format!("{tool} {count} times"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let unrecorded = match self.dropped_tool_calls {
            0 => String::new(),
            dropped => format!(" ({dropped} more call(s) were not recorded)"),
        };
        Some(format!(
            "Before the script stopped, these tool calls it made had completed successfully: \
             {listed}{unrecorded}. They ran and their effects (files written, commands run) are \
             in place, so the error above is not theirs: fix what failed and run only what \
             still needs to run, rather than redoing their work.{}",
            self.quoted_answers_note()
        ))
    }

    /// Keep the start of what a completed call answered, in case the script
    /// fails later and its own copy is lost with it.
    ///
    /// Only for a tool that is not annotated read-only, because a read can be
    /// made again and work that was started cannot be started again without a
    /// second effect. Bounded twice ([`MAX_QUOTED_ANSWER_BYTES`] each,
    /// [`MAX_QUOTED_ANSWERS_TOTAL_BYTES`] in all) and without repeats, so a loop
    /// or a status check adds little. `answer` is the text the script received,
    /// which the dispatch already screened for credentials.
    fn quote(&mut self, tool: &str, answer: &str) {
        if self.read_only_tools.contains(tool) || answer.trim().is_empty() {
            return;
        }
        let start = truncate_record_text(answer.trim(), MAX_QUOTED_ANSWER_BYTES);
        let one_line = start.split_whitespace().collect::<Vec<_>>().join(" ");
        let tool = truncate_record_text(tool, MAX_TOOL_CALL_RECORD_NAME_BYTES);
        let line = format!("- {tool}: {one_line}");
        if self.quoted_answers.contains(&line) {
            return;
        }
        let bytes = self.quoted_answer_bytes.saturating_add(line.len());
        if bytes > MAX_QUOTED_ANSWERS_TOTAL_BYTES {
            self.unquoted_answers += 1;
            return;
        }
        self.quoted_answer_bytes = bytes;
        self.quoted_answers.push(line);
    }

    /// The quotes as the end of [`Self::completed_calls_note`], or nothing.
    fn quoted_answers_note(&self) -> String {
        if self.quoted_answers.is_empty() {
            return String::new();
        }
        let more = match self.unquoted_answers {
            0 => String::new(),
            more => format!("\n({more} more not shown.)"),
        };
        format!(
            " What they answered begins:\n{}{more}",
            self.quoted_answers.join("\n")
        )
    }

    /// Record that `tool`'s result put something to show in `content`.
    fn push_shown_by(&mut self, tool: &str) {
        if !self.shown_by.iter().any(|seen| seen == tool) {
            self.shown_by.push(tool.to_owned());
        }
    }

    /// The sentence a FAILED script's error ends with when its calls had made
    /// figures or pictures, or `None` when they had made none.
    ///
    /// A failed script's result carries none of what it collected, and
    /// [`Self::completed_calls_note`] tells the model the completed calls'
    /// effects are in place. Measured (round 3 of the figure acceptance runs,
    /// 2026-12-16, Versa gpt-5.5, animated-s1, animated-s2 and
    /// clustered-heatmap-s2): `render_figure` drew a correct figure, the script
    /// then threw on its own `spec.slice(0, 400)`, the answer showed nothing, and
    /// the model, told the render had completed and was in place, said it had
    /// drawn the figure. A figure is the one effect a failed script undoes, so
    /// this says so and names the call to make again.
    fn unshown_note(&self) -> Option<String> {
        if self.content.is_empty() || self.shown_by.is_empty() {
            return None;
        }
        let tools = match self.shown_by.as_slice() {
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
            [] => return None,
        };
        Some(format!(
            "No figure or picture from this script is shown, because it stopped: call {tools} \
             again in the fixed script."
        ))
    }

    /// What the script's result says when the poll pacing held some of its
    /// status checks (`tool_monitor::poll_pacing`), or `None`.
    fn held_checks_note(&self) -> Option<String> {
        (self.held_checks > 0).then(|| {
            format!(
                "Biorouter held {} repeated status check(s) in this script for {} s in all, \
                 because the same check of a running job had run less than its interval \
                 earlier. Every model turn re-reads the whole conversation: wait inside one \
                 script with wait_for() or sleep() instead of checking again from a new turn.",
                self.held_checks, self.held_seconds
            )
        })
    }

    /// Keep what a figure's receipt says of its look; the last call for a figure counts.
    fn push_figure_look(&mut self, receipt: Option<&Value>) {
        let word = |key: &str| receipt?.get(key)?.as_str().map(str::to_owned);
        let (Some(figure), Some(look)) = (word("id"), word("look")) else {
            return;
        };
        self.figure_looks.retain(|(id, _)| *id != figure);
        if self.figure_looks.len() < MAX_COLLECTED_ARTIFACTS {
            self.figure_looks.push((figure, look));
        }
    }

    /// The looks the script did not hand back itself. Without them a model that only
    /// drew cannot tell whether its change took, and draws again.
    fn figure_looks_note(&self, output: &str) -> Option<String> {
        let output = output.replace("\\\"", "\"");
        let lines: Vec<_> = self
            .figure_looks
            .iter()
            .filter(|(_, look)| !output.contains(look.as_str()))
            .map(|(figure, look)| format!("Figure {figure}. {look}"))
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// A finished sub-call: its record, and, when it succeeded, the file edit
    /// it made, measured from its FULL arguments (the record keeps them
    /// truncated, and may itself be dropped past the budget).
    fn record_call(&mut self, record: ToolCallRecord, tool_name: &str, arguments: &str) {
        if record.status == "ok" {
            self.code_delta.observe(tool_name, arguments);
        }
        self.push_tool_call(record);
    }

    fn push_tool_call(&mut self, record: ToolCallRecord) {
        let bytes = record.serialized_bytes();
        if self.tool_calls.len() >= MAX_TOOL_CALL_RECORDS
            || self.tool_call_bytes.saturating_add(bytes) > MAX_TOOL_CALL_META_TOTAL_BYTES
        {
            self.dropped_tool_calls += 1;
            return;
        }
        self.tool_call_bytes += bytes;
        self.tool_calls.push(record);
    }
}

fn is_html_mime(mime_type: Option<&str>) -> bool {
    mime_type.is_some_and(|mime_type| {
        let mime_type = mime_type.split(';').next().unwrap_or("").trim();
        mime_type.eq_ignore_ascii_case("text/html")
            || mime_type.eq_ignore_ascii_case("application/xhtml+xml")
    })
}

fn is_uri_list_mime(mime_type: Option<&str>) -> bool {
    mime_type.is_some_and(|mime_type| {
        mime_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("text/uri-list")
    })
}

fn is_browser_resource_uri(uri: &str) -> bool {
    if uri.len() > MAX_BROWSER_RESOURCE_URI_BYTES {
        return false;
    }
    url::Url::parse(uri).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn uri_list_has_browser_url(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .any(|line| !line.is_empty() && !line.starts_with('#') && is_browser_resource_uri(line))
}

fn is_renderable_artifact_resource(resource: &ResourceContents) -> bool {
    match resource {
        ResourceContents::TextResourceContents {
            uri,
            mime_type,
            text,
            ..
        } => {
            (uri.len() <= MAX_BROWSER_RESOURCE_URI_BYTES
                && (uri.starts_with("ui://") || is_browser_resource_uri(uri)))
                && ((is_html_mime(mime_type.as_deref())
                    && text.len() <= MAX_EMBEDDED_ARTIFACT_HTML_BYTES)
                    || (is_uri_list_mime(mime_type.as_deref())
                        && text.len() <= MAX_URI_LIST_BYTES
                        && uri_list_has_browser_url(text)))
        }
        ResourceContents::BlobResourceContents {
            uri,
            mime_type,
            blob,
            ..
        } => {
            if uri.len() > MAX_BROWSER_RESOURCE_URI_BYTES
                || !(uri.starts_with("ui://") || is_browser_resource_uri(uri))
            {
                false
            } else if is_html_mime(mime_type.as_deref())
                && blob.len() <= MAX_ENCODED_ARTIFACT_HTML_BYTES
            {
                base64::engine::general_purpose::STANDARD
                    .decode(blob)
                    .is_ok_and(|bytes| {
                        bytes.len() <= MAX_EMBEDDED_ARTIFACT_HTML_BYTES
                            && std::str::from_utf8(&bytes).is_ok()
                    })
            } else {
                is_uri_list_mime(mime_type.as_deref())
                    && blob.len() <= MAX_ENCODED_URI_LIST_BYTES
                    && base64::engine::general_purpose::STANDARD
                        .decode(blob)
                        .is_ok_and(|bytes| {
                            bytes.len() <= MAX_URI_LIST_BYTES
                                && std::str::from_utf8(&bytes).is_ok_and(uri_list_has_browser_url)
                        })
            }
        }
    }
}

fn is_artifact_content(content: &Content) -> bool {
    if content
        .audience()
        .is_some_and(|audience| !audience.contains(&Role::User))
    {
        return false;
    }
    match &content.raw {
        RawContent::Resource(resource) => is_renderable_artifact_resource(&resource.resource),
        RawContent::ResourceLink(link) => is_browser_resource_uri(&link.uri),
        _ => false,
    }
}

fn artifact_content_size(content: &Content) -> usize {
    struct CappedSizeWriter(usize);

    impl std::io::Write for CappedSizeWriter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buffer.len());
            if self.0 > MAX_COLLECTED_ARTIFACT_BYTES {
                return Err(std::io::Error::other("artifact exceeds collection limit"));
            }
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut writer = CappedSizeWriter(0);
    serde_json::to_writer(&mut writer, content)
        .map(|()| writer.0)
        .unwrap_or(MAX_COLLECTED_ARTIFACT_BYTES + 1)
}

fn artifact_content_uri(content: &Content) -> Option<&str> {
    match &content.raw {
        RawContent::Resource(resource) => match &resource.resource {
            ResourceContents::TextResourceContents { uri, .. }
            | ResourceContents::BlobResourceContents { uri, .. } => Some(uri),
        },
        RawContent::ResourceLink(link) => Some(&link.uri),
        _ => None,
    }
}

pub(super) fn resource_meta(content: &Content) -> Option<&rmcp::model::Meta> {
    match &content.as_resource()?.resource {
        ResourceContents::TextResourceContents { meta, .. }
        | ResourceContents::BlobResourceContents { meta, .. } => meta.as_ref(),
    }
}

/// The id a later figure replaces this one by.
fn figure_id(content: &Content) -> Option<&str> {
    resource_meta(content)?
        .0
        .get(ARTIFACT_META)?
        .get("id")?
        .as_str()
}

/// Whether a tool names the figures it returns. Only Biorouter's own two do; the
/// older names are the same server.
pub(super) fn names_figures(tool_name: &str) -> bool {
    matches!(
        tool_name.split_once("__"),
        Some((
            "a2ui" | "autovisualiser" | "autovisualizer",
            "render_figure" | "render_dashboard"
        ))
    )
}

/// A nested result reaches the chat under this capability's name, so a figure id
/// another tool wrote would be read as ours and could replace a real figure.
fn without_figure_name(content: &Content) -> Cow<'_, Content> {
    if !resource_meta(content).is_some_and(|meta| meta.0.contains_key(ARTIFACT_META)) {
        return Cow::Borrowed(content);
    }
    let mut content = content.clone();
    if let RawContent::Resource(embedded) = &mut content.raw {
        let (ResourceContents::TextResourceContents { meta, .. }
        | ResourceContents::BlobResourceContents { meta, .. }) = &mut embedded.resource;
        if let Some(meta) = meta {
            meta.0.remove(ARTIFACT_META);
        }
    }
    Cow::Owned(content)
}

pub(super) use biorouter_mcp::autovisualiser::FIGURE_REVIEW_META;
pub(super) const FIGURE_PREVIEW_META: &str = "io.biorouter/figure-preview";

pub(super) fn strip_figure_preview_marker(content: &mut Content) {
    if let RawContent::Image(image) = &mut content.raw {
        if let Some(meta) = image.meta.as_mut() {
            meta.0.remove(FIGURE_PREVIEW_META);
            meta.0.remove(FIGURE_REVIEW_META);
        }
    }
}

fn without_figure_preview(content: &Content) -> Cow<'_, Content> {
    let RawContent::Image(image) = &content.raw else {
        return Cow::Borrowed(content);
    };
    if !image.meta.as_ref().is_some_and(|meta| {
        meta.0.contains_key(FIGURE_PREVIEW_META) || meta.0.contains_key(FIGURE_REVIEW_META)
    }) {
        return Cow::Borrowed(content);
    }
    let mut content = content.clone();
    strip_figure_preview_marker(&mut content);
    Cow::Owned(content)
}

fn app_paths_from_meta(meta: Option<&rmcp::model::Meta>) -> Vec<String> {
    let Some(meta) = meta else {
        return Vec::new();
    };
    let mut paths = meta
        .0
        .get("biorouter/app-paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| is_valid_app_path(path))
        .take(MAX_COLLECTED_ARTIFACTS)
        .map(str::to_string)
        .collect::<Vec<_>>();
    if let Some(path) = meta
        .0
        .get("biorouter/app-path")
        .and_then(Value::as_str)
        .filter(|path| is_valid_app_path(path))
    {
        paths.push(path.to_string());
    }
    paths
}

fn is_valid_app_path(path: &str) -> bool {
    path.strip_prefix("/apps/")
        .and_then(|id| id.strip_suffix('/'))
        .is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
}

/// User-audience text of a tool result: only segments the tool explicitly
/// aimed at the user, or left untagged (untagged content is visible to
/// everyone) — the same audience filter the desktop transcript applies.
/// Telemetry records read THIS, never `assistant_tool_result_text`, whose
/// output the tool deliberately kept away from the user.
fn user_tool_result_text(content: &[Content]) -> Option<String> {
    let text = content
        .iter()
        .filter(|item| {
            item.audience()
                .is_none_or(|audience| audience.contains(&Role::User))
        })
        .filter_map(|item| match &item.raw {
            RawContent::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Final attribution for a sub-call failure (issue #28): EVERY failure path —
/// tool errors, dispatch failures, a missing extension manager, size limits —
/// must name its tool, so an uncaught failure surfaces at the step level
/// already attributed. Errors that already carry the standard prefix (or the
/// dispatch path's distinct one) pass through untouched.
fn attribute_sub_call_error(tool_name: &str, error: String) -> String {
    let attributed = format!("Tool error from {tool_name}:");
    let dispatch = format!("Dispatch error from {tool_name}:");
    if error.starts_with(&attributed) || error.starts_with(&dispatch) {
        error
    } else {
        format!("Tool error from {tool_name}: {error}")
    }
}

fn assistant_tool_result_text(
    content: &[Content],
    collected_any: bool,
    has_resources: bool,
) -> Result<String, String> {
    let mut output = String::new();
    let mut first = true;
    for segment in content
        .iter()
        .filter(|item| {
            item.audience()
                .is_none_or(|audience| audience.contains(&Role::Assistant))
        })
        .filter_map(|item| match &item.raw {
            RawContent::Text(text) => Some(text.text.as_str()),
            RawContent::Resource(resource) => match &resource.resource {
                ResourceContents::TextResourceContents { text, .. } => Some(text.as_str()),
                ResourceContents::BlobResourceContents { .. } => None,
            },
            _ => None,
        })
    {
        let separator_bytes = usize::from(!first);
        if output
            .len()
            .saturating_add(separator_bytes)
            .saturating_add(segment.len())
            > MAX_JS_TOOL_RESULT_BYTES
        {
            return Err(format!(
                "Tool result exceeds the {MAX_JS_TOOL_RESULT_BYTES} byte limit"
            ));
        }
        if !first {
            output.push('\n');
        }
        output.push_str(segment);
        first = false;
    }

    if output.is_empty() && collected_any {
        Ok("[artifact available in the host preview]".to_string())
    } else if output.is_empty() && has_resources {
        Ok("[artifact omitted because it exceeded host limits]".to_string())
    } else {
        Ok(output)
    }
}

impl CodeExecutionClient {
    pub fn new(context: PlatformExtensionContext) -> Result<Self> {
        let info = InitializeResult {
            protocol_version: ProtocolVersion::V_2025_03_26,
            capabilities: ServerCapabilities {
                tasks: None,
                tools: Some(ToolsCapability {
                    list_changed: Some(false),
                }),
                resources: None,
                prompts: None,
                completions: None,
                experimental: None,
                logging: None,
            },
            server_info: Implementation {
                name: EXTENSION_NAME.to_string(),
                title: Some("Code Execution".to_string()),
                version: "1.0.0".to_string(),
                icons: None,
                website_url: None,
            },
            instructions: Some(job_watch::advice(indoc! {r#"
                Use execute_code to CHAIN MULTIPLE DEPENDENT TOOL CALLS INTO ONE round-trip.

                This capability exists to reduce round-trips when a task genuinely needs several
                tool calls whose outputs feed each other, or real computation / control flow
                (loops, conditionals, aggregation) over their results.

                WHEN NOT TO USE THIS CAPABILITY:
                - Do NOT use execute_code for basic file or system operations. Listing a directory,
                  reading or writing a single file, copying, moving, deleting, or finding files, and
                  running a single command are simpler and clearer with the Developer capability
                  when its effective roster includes `shell` or `text_editor`. Call the listed tool
                  directly, not through JavaScript; if Developer is disabled, do not invent it.
                - A single tool call is a single tool call. Only reach for execute_code once you
                  have two or more calls that must be chained, or logic to run between them.

                IMPORTANT: All tool calls are SYNCHRONOUS. Do NOT use async/await.
                Discovery uses the top-level code_execution__search_modules and code_execution__read_module
                tools OUTSIDE execute_code. They are not JavaScript globals, and code_execution is not importable.

                Workflow (for genuine multi-call chaining only):
                    1. If you do not know the tool, call search_modules once. Its results include complete imports and signatures.
                    2. Use read_module only when you already know a module but need a tool that search_modules did not return.
                    3. Write ONE script that imports and calls ALL tools needed for the task.
                    4. Chain results: use output from one tool as input to the next.

                Never call read_module for a tool whose complete signature was returned by search_modules.

                Waiting on a long-running job: every model turn re-reads the whole conversation, so do not
                return to the model just to check on it. Call wait_for once, or wait inside one script with
                wait_for() or sleep() and a status call, and return only the final status. For a job that may
                run longer than a few minutes, call watch_job and end your turn: the chat resumes by itself.
            "#}.to_string())),
        };

        Ok(Self { info, context })
    }

    /// The importable-module catalogue.
    ///
    /// Issue #56 Gate E: this is a discovery surface — `search_modules` and
    /// `read_module` serve tool names, signatures and descriptions out of it —
    /// so a private extension is absent from it under a public model, exactly as
    /// it is absent from the system prompt.
    ///
    /// `admitted` is `Some` for every path that runs INSIDE a tool call, and
    /// that is not an optimisation: it is the rule this file's own comment
    /// states, that "a script's tool call inherits the script's permission". A
    /// resample here would let a model switch mid-turn and change what a running
    /// script can import. `get_moim` is the one caller with nothing to inherit.
    ///
    /// `session_id` is the chat the catalogue is for, so the tools whose offer depends on the
    /// chat follow that chat's own standing, as its tool list does: Crew's (AO-12) are a
    /// granted chat's two worker tools. A person tool is never importable; a person's own chat
    /// calls it directly (`reply_parts::runs_only_from_the_agent_loop`).
    async fn get_tool_infos(
        &self,
        admitted: Option<crate::privacy::CallCapability>,
        session_id: &str,
    ) -> Vec<ToolInfo> {
        self.get_catalogue(admitted, session_id)
            .await
            .iter()
            .filter_map(ToolInfo::from_mcp_tool)
            .collect()
    }

    async fn handle_tool_job(
        &self,
        session_id: &str,
        capability: crate::privacy::CallCapability,
        arguments: Option<JsonObject>,
    ) -> CallToolResult {
        let failure = |kind, message: &'static str| {
            let mut result = CallToolResult::error(vec![Content::text(message)]);
            result.structured_content = Some(ToolError::new(kind, message).to_envelope());
            result
        };
        let Ok(params) =
            serde_json::from_value::<ToolJobParams>(Value::Object(arguments.unwrap_or_default()))
        else {
            return failure(ToolErrorKind::InvalidArgs, "Invalid tool job arguments.");
        };
        crate::agents::background_tool_job::lookup(
            &self.context.session_manager,
            session_id,
            params.operation_id,
            params.action,
            capability,
        )
        .await
        .unwrap_or_else(|_| failure(ToolErrorKind::ToolFailure, "Tool job unavailable."))
    }

    /// The catalogue as MCP tools, annotations included — what
    /// [`Self::get_tool_infos`] renders into import bindings, and what a script's
    /// calls are risk-graded from (QA finding F7, `script_call_gate`).
    async fn get_catalogue(
        &self,
        admitted: Option<crate::privacy::CallCapability>,
        session_id: &str,
    ) -> Vec<McpTool> {
        let Some(manager) = self
            .context
            .extension_manager
            .as_ref()
            .and_then(|w| w.upgrade())
        else {
            return Vec::new();
        };

        manager
            .get_prefixed_tools_excluding_for(EXTENSION_NAME, admitted, Some(session_id))
            .await
            .unwrap_or_default()
    }

    /// The `_meta` a finished script's collected artifacts and tool calls carry,
    /// or `None` when it collected neither.
    ///
    /// Split out of [`Self::handle_execute_code`] so that function stays under
    /// `clippy::too_many_lines`. It is assembly only — every key here is read by
    /// the desktop artifact panel and by `ToolCallWithResponse`, so adding one
    /// means adding a reader, not only a writer.
    fn collected_meta(
        collected: &CollectedArtifacts,
        include_receipts: bool,
    ) -> Option<rmcp::model::Meta> {
        let mut meta = JsonObject::new();
        if !collected.app_paths.is_empty() {
            if let Some(path) = &collected.last_app_path {
                meta.insert(
                    "biorouter/app-path".to_string(),
                    Value::String(path.clone()),
                );
            }
            meta.insert(
                "biorouter/app-paths".to_string(),
                serde_json::to_value(&collected.app_paths).unwrap_or_default(),
            );
        }
        if !collected.tool_calls.is_empty() {
            meta.insert(
                TOOL_CALLS_META_KEY.to_string(),
                serde_json::to_value(&collected.tool_calls).unwrap_or_default(),
            );
            if collected.dropped_tool_calls > 0 {
                meta.insert(
                    TOOL_CALLS_DROPPED_META_KEY.to_string(),
                    Value::from(collected.dropped_tool_calls),
                );
            }
        }
        // Read by the Chat summary's Code figure (`summary/codeDelta.ts`).
        if let Some(delta) = collected.code_delta.meta_value() {
            meta.insert(CODE_DELTA_META_KEY.to_string(), delta);
        }
        if include_receipts {
            Self::insert_first_use_receipt(&mut meta, collected.successful_tools.iter().cloned());
        }
        (!meta.is_empty()).then_some(rmcp::model::Meta(meta))
    }

    fn insert_first_use_receipt(meta: &mut JsonObject, tools: impl IntoIterator<Item = String>) {
        let tools: Vec<_> = tools.into_iter().map(Value::String).collect();
        if !tools.is_empty() {
            meta.insert(FIRST_USE_TOOL_RECEIPTS_META_KEY.into(), Value::Array(tools));
        }
    }

    async fn handle_execute_code(
        &self,
        session_id: &str,
        cap: crate::privacy::CallCapability,
        arguments: Option<JsonObject>,
        cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, String> {
        let code = arguments
            .as_ref()
            .and_then(|a| a.get("code"))
            .and_then(|v| v.as_str())
            .ok_or("Missing required parameter: code")?
            .to_string();

        let catalogue = self.get_catalogue(Some(cap), session_id).await;
        let tools: Vec<ToolInfo> = catalogue
            .iter()
            .filter_map(ToolInfo::from_mcp_tool)
            .collect();
        // QA finding F7: the judge the agent loop installed around this call,
        // if it was the agent loop that dispatched it. Read HERE, on the task
        // the scope covers — the handler below is spawned, and a task-local does
        // not follow a spawn. See `script_call_gate`.
        //
        // ⚠ An absent judge is never read as "nothing to judge". `judge_for`
        // tells a person-driven dispatch (benign, unchanged) apart from an
        // agent-loop dispatch whose scope was lost (a defect, and every call the
        // script makes would go past the permission system), and the second
        // refuses the whole script rather than running it unjudged.
        let judge = Self::script_judge(session_id, &catalogue)?;
        // …and whether a person can be asked at all. Also a task-local, also
        // lost across the spawn: without this a scheduled run's script would
        // park an ask nobody can answer until its time-to-live, where every other
        // ask in that run is refused at once (`user_surface`).
        let no_human_surface = crate::user_surface::no_human_surface();
        let collected_artifacts = Arc::new(Mutex::new(CollectedArtifacts {
            read_only_tools: read_only_tools(&catalogue),
            ..CollectedArtifacts::default()
        }));
        let (call_tx, call_rx) = mpsc::unbounded_channel();
        let sessions = &self.context.session_manager;
        let watch_host = watch::host_for(session_id, sessions);
        let dispatch = parallel::DispatchContext::new(&catalogue, sessions, session_id).await;
        // Keep the handler's large future out of each task-local wrapper and Tokio's spawn frame.
        let handler = super::agent::boxed_off_frame(|| {
            self.clone().run_tool_handler(
                session_id.to_string(),
                // Issue #56: the capability this `execute_code` call was admitted
                // on, carried down to every sub-call the script makes. The bridge
                // holds a `Weak<ExtensionManager>` and no provider handle, so there
                // is nothing here it could sample even if it wanted to — which is
                // the point: a script's tool call inherits the script's permission.
                cap,
                judge,
                call_rx,
                self.context.extension_manager.clone(),
                Arc::clone(&collected_artifacts),
                cancellation_token.clone(),
                Some(watch_host),
                dispatch,
            )
        });
        let handler = super::tool_progress::carry_script(handler);
        let tool_handler = tokio::spawn(crate::native_client::carry(async move {
            if no_human_surface {
                crate::user_surface::without_human_surface(handler).await;
            } else {
                handler.await;
            }
        }));

        let js_task = tokio::task::spawn_blocking(move || run_js_script(&code, &tools, call_tx));
        let js_result = tokio::select! {
            result = js_task => result.map_err(|e| format!("JS execution task failed: {e}"))?,
            () = cancellation_token.cancelled() => {
                Self::wind_down_tool_handler(tool_handler).await;
                return Err("JavaScript execution cancelled".to_string());
            }
        };

        tool_handler.abort();

        let mut collected = collected_artifacts.lock().await;
        let meta = Self::collected_meta(&collected, !cancellation_token.is_cancelled());

        match js_result {
            Ok(output) => {
                let mut text = script_result_text(&output, collected.completed_call_count());
                let notes = [
                    collected.held_checks_note(),
                    collected.figure_looks_note(&output.text),
                ];
                for note in notes.into_iter().flatten() {
                    text.push('\n');
                    text.push_str(&note);
                }
                let mut contents = vec![Content::text(text)];
                contents.append(&mut collected.content);
                let mut result = CallToolResult::success(contents);
                result.meta = meta;
                Ok(result)
            }
            Err(error) => {
                // Keep the same error text `call_tool` used to produce, but
                // attach the telemetry meta: a failing run is exactly when the
                // executed-calls list matters most (issue #28). The model
                // never sees the meta, so the calls that did complete are
                // named in the text too (F13).
                let mut text = match collected.completed_calls_note() {
                    Some(note) => format!("Error: {error}\n{note}"),
                    None => format!("Error: {error}"),
                };
                if let Some(note) = collected.unshown_note() {
                    text.push('\n');
                    text.push_str(&note);
                }
                // Last, because it may be long: a long result is saved to a
                // file with its first and last lines shown, and the error is
                // in the first.
                if let Some(recorded) = &error.recorded {
                    text.push_str("\nRecorded before the script stopped: ");
                    text.push_str(recorded);
                }
                let mut result = CallToolResult::error(vec![Content::text(text)]);
                result.structured_content = error.envelope();
                result.meta = meta;
                Ok(result)
            }
        }
    }

    async fn handle_read_module(
        &self,
        arguments: Option<JsonObject>,
        cap: crate::privacy::CallCapability,
        session_id: &str,
    ) -> Result<CallToolResult, String> {
        let path = arguments
            .as_ref()
            .and_then(|a| a.get("module_path"))
            .and_then(|v| v.as_str())
            .ok_or("Missing required parameter: module_path")?;

        let tools = self.get_tool_infos(Some(cap), session_id).await;
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let matches_module = |server: &str, tool: &ToolInfo| {
            tool.server_name == server
                || (matches!(server, "autovisualiser" | "autovisualizer")
                    && tool.server_name == "a2ui"
                    && crate::config::extensions::LEGACY_FIGURE_TOOLS
                        .contains(&tool.tool_name.as_str())
                    && !tools
                        .iter()
                        .any(|candidate| candidate.server_name == server))
        };

        // Issue #141: `platform` is *permanently* absent from this catalogue,
        // not merely unknown, so "Module not found" sent the model looking for
        // a spelling that does not exist. Both path shapes get the explanation,
        // because the remedy is the same either way: stop importing and call
        // the tool.
        //
        // Asked only where the ordinary lookup came up empty, so this can never
        // shadow a real module: nothing reserves the `platform` extension key,
        // and a refusal that fires ahead of the catalogue would hide an
        // installed server that happened to normalize to it.
        // The same shape as the `platform` explanation, for the one tool that is
        // stripped from the catalogue as a POLICY rather than because it was
        // never in it: `kb_delete_base` is contracted to show the user an
        // approval naming the base, and the sandbox has no inspector chain to
        // raise one. Without this the miss is "Tool not found:
        // knowledge/kb_delete_base", which reads as a spelling mistake — the
        // exact failure mode issue #141 recorded — and the remedy (a direct
        // call, which does work) is not in the message.
        // The person capabilities' read and change tools (Crew's, Model setup's, Settings')
        // are the other POLICY strip, and a person's own chat imports nothing from `crew`,
        // `models` or `settings` at all, so both the bare module and a person tool's leaf get
        // the direct-call explanation (`person_tool_script_refusal`). Model setup's and
        // Settings' only where this chat holds the capability's own client: anywhere else those
        // are the names of a module the person does not have, or of their own extension's.
        let mut names_a_person_tool = parts
            .first()
            .copied()
            .and_then(crate::agents::person_tools::PersonCapability::of_extension_key)
            .filter(|capability| {
                parts.len() == 1
                    || parts
                        .last()
                        .is_some_and(|leaf| capability.names_tool_leaf(leaf))
            });
        if let Some(capability) = names_a_person_tool {
            names_a_person_tool = person_tool_of(
                self.context.extension_manager.as_ref(),
                capability.read_tool(),
            )
            .await;
        }
        let explain_platform = |failed: &str| {
            if parts.first() == Some(&platform_tools::PLATFORM_EXTENSION_NAME) {
                agent_loop_tool_refusal(path)
            } else if parts.last().is_some_and(|leaf| {
                crate::security::knowledge_delete::is_knowledge_delete_tool(leaf)
            }) {
                crate::security::knowledge_delete::sandbox_import_refusal(path)
            } else if let Some(capability) = names_a_person_tool {
                person_tool_script_refusal(path, capability)
            } else {
                failed.to_string()
            }
        };

        let (text, tool) = match parts.as_slice() {
            [server] => {
                let server_tools: Vec<_> =
                    tools.iter().filter(|t| matches_module(server, t)).collect();
                let member = server_tools
                    .iter()
                    .min_by(|left, right| left.full_name.cmp(&right.full_name))
                    .ok_or_else(|| explain_platform(&format!("Module not found: {server}")))?;
                let sigs: Vec<_> = server_tools.iter().map(|t| t.to_signature()).collect();
                (
                    format!(
                        "// import * as {server} from \"{server}\";\n\n{}",
                        sigs.join("\n")
                    ),
                    &member.full_name,
                )
            }
            [server, tool] => {
                let t = tools
                    .iter()
                    .find(|t| matches_module(server, t) && t.tool_name == *tool)
                    .ok_or_else(|| explain_platform(&format!("Tool not found: {server}/{tool}")))?;
                (
                    format!(
                        "// import * as {server} from \"{server}\";\n\n{}\n\n{}",
                        t.to_signature(),
                        t.description
                    ),
                    &t.full_name,
                )
            }
            _ => {
                return Err(format!(
                    "Invalid path: {path}. Use 'server' or 'server/tool'"
                ));
            }
        };
        let mut result = CallToolResult::success(vec![Content::text(text)]);
        let mut meta = JsonObject::new();
        Self::insert_first_use_receipt(&mut meta, [tool.clone()]);
        result.meta = Some(rmcp::model::Meta(meta));
        Ok(result)
    }

    async fn handle_search_modules(
        &self,
        arguments: Option<JsonObject>,
        cap: crate::privacy::CallCapability,
        session_id: &str,
    ) -> Result<Vec<Content>, String> {
        let terms = arguments
            .as_ref()
            .and_then(|a| a.get("terms"))
            .ok_or("Missing required parameter: terms")?;

        let terms_vec = if let Some(arr) = terms.as_array() {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        } else if let Some(s) = terms.as_str() {
            if s.starts_with('[') && s.ends_with(']') {
                serde_json::from_str::<Vec<String>>(s).unwrap_or_else(|_| vec![s.to_string()])
            } else {
                vec![s.to_string()]
            }
        } else {
            return Err("Parameter 'terms' must be a string or array of strings".to_string());
        }
        .into_iter()
        .map(|term| term.trim().to_string())
        .filter(|term| !term.is_empty())
        .collect::<Vec<_>>();

        if terms_vec.is_empty() {
            return Err("Search terms cannot be empty".to_string());
        }
        if terms_vec.len() > MAX_MODULE_SEARCH_TERMS {
            return Err(format!(
                "Search accepts at most {MAX_MODULE_SEARCH_TERMS} terms"
            ));
        }
        if let Some(term) = terms_vec
            .iter()
            .find(|term| term.chars().count() > MAX_MODULE_SEARCH_TERM_CHARS)
        {
            return Err(format!(
                "Each search term must be at most {MAX_MODULE_SEARCH_TERM_CHARS} characters; got {}",
                term.chars().count()
            ));
        }

        let use_regex = arguments
            .as_ref()
            .and_then(|a| a.get("regex"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let tools = self.get_tool_infos(Some(cap), session_id).await;
        Self::handle_search(&tools, &terms_vec, use_regex)
    }

    /// Would these search terms have matched a `platform__*` tool, had the
    /// catalogue ever contained one?
    ///
    /// The third discovery surface. `read_module("platform")` explains the dead
    /// end; a *search* for the same capability hit it silently — "ingest" simply
    /// matched nothing, with no pointer to the direct call, which is the same
    /// dead end one function over. Scored with the caller's OWN matcher against
    /// synthetic entries for the four tools, so a regex search and a phrase
    /// search agree with each other and with the ranking next door, instead of
    /// this hint having its own private idea of "matches".
    fn platform_tool_search_hint(matcher: &ModuleSearchMatcher) -> Option<String> {
        platform_tools::PLATFORM_TOOL_NAMES
            .iter()
            .find_map(|full_name| {
                let (server_name, tool_name) = full_name.split_once("__")?;
                let probe = ToolInfo {
                    server_name: server_name.to_string(),
                    tool_name: tool_name.to_string(),
                    full_name: (*full_name).to_string(),
                    description: String::new(),
                    params: Vec::new(),
                    return_type: String::new(),
                    param_docs: BTreeMap::new(),
                };
                (module_search_match_score(&probe, matcher) > 0).then(|| (*full_name).to_string())
            })
            .map(|matched| agent_loop_tool_refusal(&matched))
    }

    fn handle_search(
        tools: &[ToolInfo],
        terms: &[String],
        use_regex: bool,
    ) -> Result<Vec<Content>, String> {
        let matcher = build_module_search_matcher(terms, use_regex)?;

        let mut matching_tools = tools
            .iter()
            .filter_map(|tool| {
                let score = module_search_match_score(tool, &matcher);
                (score > 0).then_some((score, tool))
            })
            .collect::<Vec<_>>();
        matching_tools.sort_by(|(left_score, left), (right_score, right)| {
            right_score
                .cmp(left_score)
                .then_with(|| left.server_name.cmp(&right.server_name))
                .then_with(|| left.tool_name.cmp(&right.tool_name))
        });

        // The catalogue can never contain a `platform__*` tool, so a search that
        // was looking for one has to be told where it went — whether it matched
        // nothing at all or matched something else instead.
        let platform_hint = Self::platform_tool_search_hint(&matcher);

        if matching_tools.is_empty() {
            // An empty result set is a valid answer, not a tool failure (issue
            // #26): surfacing it as an error read as "broken tool" in the
            // transcript ([tool_error kind=tool_failure retryable=false]) and
            // fed the failure-streak counters for what was a perfectly good
            // search that simply matched nothing.
            let mut text = format!(
                "No tools matched: {}. This catalog contains only the installed MCP tools, \
                 it does not include skills, web search, documents, or knowledge bases, and \
                 it does not answer questions. Try broader or different terms, or call \
                 read_module(\"<module>\") for a module you already know from the \
                 \"Modules:\" list.",
                terms.join(", ")
            );
            if let Some(hint) = platform_hint {
                text.push_str("\n\n");
                text.push_str(&hint);
            }
            return Ok(vec![Content::text(text)]);
        }

        let total_matches = matching_tools.len();
        matching_tools.truncate(MAX_MODULE_SEARCH_RESULTS);

        let mut output = render_module_search_results(&matching_tools, total_matches);
        if let Some(hint) = platform_hint {
            output.push_str("\n\n");
            output.push_str(&hint);
        }
        Ok(vec![Content::text(output)])
    }

    /// Turn one COMPLETED dispatch into the script-facing value/error plus
    /// what telemetry may keep: the failure class, and the user-audience error
    /// text (the only verbatim error text a `ToolCallRecord` may carry — the
    /// script-facing error is built from assistant-audience content).
    async fn completed_sub_call_outcome(
        tool_name: &str,
        result: &CallToolResult,
        collected_artifacts: &Mutex<CollectedArtifacts>,
    ) -> (Result<String, ScriptFailure>, &'static str, Option<String>) {
        let is_error = result.is_error.unwrap_or(false);
        let provenance = classify_call_result(result).map(ErrorProvenance::from);
        let names_figures = names_figures(tool_name);
        let vega_preview = names_figures
            && tool_name.ends_with("__render_figure")
            && !is_error
            && result
                .structured_content
                .as_ref()
                .and_then(|receipt| receipt.get("uri"))
                .and_then(Value::as_str)
                .is_some_and(|uri| uri.starts_with("ui://vega-lite/"));
        // Images and renderable resources must remain MCP content: converting
        // them to a JS string loses the pixels the model needs for visual QA.
        // Keep their original audience annotations, just as direct calls do.
        // Plain text/file resources stay in the script result without duplication.
        let resources = result.content.iter().filter(|content| {
            matches!(&content.raw, RawContent::Image(_)) || is_artifact_content(content)
        });
        let has_resources = resources.clone().next().is_some();
        let mut collected_any = false;
        {
            let mut collected = collected_artifacts.lock().await;
            for path in app_paths_from_meta(result.meta.as_ref()) {
                collected.push_app_path(path);
            }
            if names_figures && !is_error {
                collected.push_figure_look(result.structured_content.as_ref());
            }
            for resource in resources {
                let resource = match &resource.raw {
                    RawContent::Image(image)
                        if !(vega_preview
                            && image.mime_type == "image/png"
                            && resource.audience().is_some_and(|audience| {
                                audience.as_slice() == [Role::Assistant]
                            })) =>
                    {
                        without_figure_preview(resource)
                    }
                    RawContent::Resource(_) if !names_figures => without_figure_name(resource),
                    _ => Cow::Borrowed(resource),
                };
                if collected.push_artifact(&resource) {
                    collected_any = true;
                    collected.push_shown_by(tool_name);
                }
            }
        }

        let value = if let Some(sc) = &result.structured_content {
            serialize_json_limited(sc, MAX_JS_TOOL_RESULT_BYTES, "Tool result", false)
        } else {
            // Surface exactly what the model itself would see: content
            // targeted at the Assistant (or with no audience set), mirroring
            // `From<Content> for MessageContent`. This (a) drops the
            // duplicate User-audience copy some tools emit — e.g.
            // developer/shell returns the same text twice, which would
            // otherwise hand the script "40\n40" for `echo 40` — and (b)
            // unwraps embedded text resources (developer/text_editor returns
            // file contents as an Assistant-audience text resource).
            // When a tool returns only resource
            // content and no text, JS would receive an empty string and
            // the model would see `Result: ""` and loop retrying. Return
            // a terse confirmation so the model knows it succeeded.
            assistant_tool_result_text(&result.content, collected_any, has_resources)
        };
        let failure_kind = if value.is_err() {
            "result_too_large"
        } else {
            provenance.map_or("tool_failure", |error| error.kind.as_str())
        };
        if is_error {
            let user_error = user_tool_result_text(&result.content);
            // A failed call's structured envelope carries only its summary;
            // what says WHY is in its content. F07 rerun (ministral-3:8b,
            // 2026-10-12): `shell({command: "run", args: [...]})` failed three
            // times and the script was handed only `{"error":{"kind":
            // "tool_failure","message":"[shell: command exited with status
            // 127]"}}`, while the content held "zsh:1: command not found:
            // run". A direct call shows the model that content, so a script
            // gets it too whenever there is any.
            let value = match assistant_tool_result_text(&result.content, false, false) {
                Ok(text) if result.structured_content.is_some() && !text.trim().is_empty() => {
                    Ok(text)
                }
                _ => value,
            };
            // Name the failing tool (issue #28): this string is what the
            // script throws, so an uncaught failure surfaces at the step
            // level already attributed.
            let value = match value {
                Ok(message) => Err(ScriptFailure {
                    message: format!("Tool error from {tool_name}: {message}"),
                    provenance,
                    recorded: None,
                    refused: None,
                }),
                Err(error) => Err(error.into()),
            };
            (value, failure_kind, user_error)
        } else {
            (value.map_err(ScriptFailure::from), failure_kind, None)
        }
    }

    /// Let a cancelled run's tool handler finish on its own before giving up on
    /// it (issue #72).
    ///
    /// This used to be a bare `tool_handler.abort()`. The handler may be parked
    /// inside a *nested* `dispatch_tool_call`, and the only thing that stops the
    /// work that call started — a foreground `developer/shell` command, whose
    /// process group is killed by the developer server's `on_cancelled` — is the
    /// MCP `notifications/cancelled` that the nested dispatch sends from its own
    /// cancellation branch. Aborting the task dropped that future before it could
    /// send, so Stop ended the turn and left the command running. Which of the two
    /// won was a scheduling race, which is exactly why the report says Stop does
    /// not *reliably* terminate the command.
    ///
    /// `run_tool_handler` stops accepting work the moment the token trips, so in
    /// the normal case this returns in microseconds. The bound is only there so a
    /// pathological script (one that swallows the cancellation errors and keeps
    /// calling tools) cannot hold Stop open.
    async fn wind_down_tool_handler(mut tool_handler: tokio::task::JoinHandle<()>) {
        if tokio::time::timeout(NESTED_CANCEL_GRACE, &mut tool_handler)
            .await
            .is_err()
        {
            tracing::warn!(
                "execute_code's tool handler did not wind down within {:?} of cancellation; \
                 aborting it",
                NESTED_CANCEL_GRACE
            );
            tool_handler.abort();
        }
    }

    /// Refuse one sub-call before it is dispatched: record the failure for
    /// telemetry and hand the script its error.
    ///
    /// The pre-dispatch guards (the tool-call limit, the uninspected-boundary
    /// refusals and the permission judge) do the same three things in the same
    /// order, and all must record *before* answering the script — a refusal the
    /// record misses is a call the transparency view never shows.
    ///
    /// The refusal's `user_note` is what the executed-calls view shows. It must
    /// already be safe to show the user — see [`ToolCallRecord::failed`]; `None`
    /// shows only the failure class.
    async fn refuse_sub_call(
        collected_artifacts: &Arc<Mutex<CollectedArtifacts>>,
        tool_name: &str,
        arguments: &str,
        refusal: PreDispatchRefusal,
        response_tx: tokio::sync::oneshot::Sender<Result<String, ScriptFailure>>,
    ) {
        Self::record_refusal(collected_artifacts, tool_name, arguments, &refusal).await;
        let _ = response_tx.send(Err(refusal.error.into()));
    }

    /// The executed-calls record of a refused sub-call (see
    /// [`Self::refuse_sub_call`]).
    async fn record_refusal(
        collected_artifacts: &Arc<Mutex<CollectedArtifacts>>,
        tool_name: &str,
        arguments: &str,
        refusal: &PreDispatchRefusal,
    ) {
        let record = ToolCallRecord::failed(
            tool_name,
            arguments,
            refusal.user_note.as_deref(),
            refusal.kind,
        )
        .refused_by(refusal.refused);
        collected_artifacts.lock().await.push_tool_call(record);
    }

    /// QA finding F7: put one script call to the agent's judge, if there is one.
    ///
    /// `Ok` is the arguments to dispatch — the script's own, or a PreToolUse
    /// hook's rewrite of them, because what runs is what was judged. `Err` is the
    /// refusal the script gets instead, as the same sentence a direct call gets.
    ///
    /// `None` here is a *decision already taken*, not an absence:
    /// `handle_execute_code` asked `script_call_gate::judge_for` once, at the one
    /// place that can tell a person-driven dispatch from an agent-loop dispatch
    /// whose judge was lost, and only the first reaches here. ⚠ Do not re-derive
    /// that meaning — a second polarity decision is how the two collapse back
    /// into one silent fail-open.
    async fn judged_arguments(
        judge: Option<&ScriptJudge>,
        cap: crate::privacy::CallCapability,
        tool_name: &str,
        arguments: String,
        cancellation_token: &CancellationToken,
    ) -> Result<String, crate::agents::script_call_gate::ScriptCallRefusal> {
        use crate::agents::script_call_gate::ScriptCallVerdict;

        let Some(judge) = judge else {
            return Ok(arguments);
        };
        // Parsed exactly as `dispatch_sub_call` parses them, so the call that is
        // judged is the call that would be dispatched.
        let parsed: Option<JsonObject> = serde_json::from_str(&arguments).ok();
        let call = CallToolRequestParams {
            task: None,
            name: tool_name.to_string().into(),
            arguments: parsed.clone(),
            meta: None,
        };
        match judge
            .gate
            .judge(call, cap, &judge.risks, cancellation_token)
            .await
        {
            ScriptCallVerdict::Run(approved) if approved.arguments == parsed => Ok(arguments),
            ScriptCallVerdict::Run(approved) => Ok(serde_json::to_string(
                &approved.arguments.unwrap_or_default(),
            )
            .unwrap_or(arguments)),
            ScriptCallVerdict::Refuse(refusal) => Err(refusal),
        }
    }

    /// Dispatch one sub-call and report how it went.
    ///
    /// Returns the script-facing result separately from user-visible telemetry.
    /// Error text and the optional Todo title come only from User-audience or
    /// untagged content, never from the assistant-facing value sent to the script.
    /// The tests' entry point; production goes through
    /// [`Self::dispatch_and_record`].
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    async fn dispatch_sub_call(
        session_id: &str,
        cap: crate::privacy::CallCapability,
        tool_name: &str,
        arguments: &str,
        extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
        collected_artifacts: &Arc<Mutex<CollectedArtifacts>>,
        cancellation_token: &CancellationToken,
    ) -> (
        Result<String, ScriptFailure>,
        &'static str,
        Option<String>,
        Vec<TodoTaskRecord>,
        Option<OperationOutcome>,
    ) {
        let ((value, kind, user, todo, operation, _), _reading) = Self::dispatch_sub_call_observed(
            session_id,
            cap,
            tool_name,
            arguments,
            extension_manager,
            collected_artifacts,
            cancellation_token,
            PacingMode::DelayQuietly,
        )
        .await;
        (value, kind, user, todo, operation)
    }

    /// [`Self::dispatch_sub_call`], plus what the result says about a job
    /// (for `wait_for`) and whether the poll pacing held the call. `pacing`
    /// is how a held call is reported (`tool_monitor::poll_pacing`).
    #[allow(clippy::too_many_arguments)]
    async fn dispatch_sub_call_observed(
        session_id: &str,
        cap: crate::privacy::CallCapability,
        tool_name: &str,
        arguments: &str,
        extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
        collected_artifacts: &Arc<Mutex<CollectedArtifacts>>,
        cancellation_token: &CancellationToken,
        pacing: PacingMode,
    ) -> ObservedSubCallOutcome {
        // Issue #141, as DEFENCE IN DEPTH — not as the path the model takes.
        //
        // A script cannot name an arbitrary tool: every sandbox tool call comes
        // out of a generated catalogue binding, whose closure owns the
        // `full_tool_name` it sends down `CALL_TX` (see `create_tool_function`),
        // and the catalogue is `get_prefixed_tools_excluding`, which has never
        // held a `platform__*` name. So the reachable dead end is the *import*,
        // answered by `handle_read_module` / `handle_search_modules` above.
        //
        // This branch is what makes the guarantee hold if that ever stops being
        // true — a future binding built from a wider list, or a caller of this
        // function that is not `run_tool_handler`. Without it the answer would
        // be `ExtensionManager`'s "Tool not found", which reads as a spelling
        // mistake and gets retried; with it, the same remedy the import path
        // gives. Placed ahead of the manager upgrade so the answer does not
        // depend on a live manager: the tool would not be there either way.
        if platform_tools::is_platform_tool_name(tool_name) {
            return (
                (
                    Err(agent_loop_tool_refusal(tool_name).into()),
                    "agent_loop_tool",
                    None,
                    Vec::new(),
                    None,
                    false,
                ),
                StatusReading::default(),
            );
        }
        let Some(manager) = extension_manager.and_then(std::sync::Weak::upgrade) else {
            return (
                (
                    Err("Extension manager not available".to_string().into()),
                    "unavailable",
                    None,
                    Vec::new(),
                    None,
                    false,
                ),
                StatusReading::default(),
            );
        };
        let tool_call = CallToolRequestParams {
            task: None,
            name: tool_name.to_string().into(),
            arguments: serde_json::from_str(arguments).ok(),
            meta: None,
        };
        // Marked as a script's call, so the built-in shell hands over a command's
        // whole output: a preview the script writes back to a file would replace
        // what the file held.
        let dispatch =
            manager.dispatch_tool_call(session_id, tool_call, cap, cancellation_token.clone());
        match super::extension_manager::SCRIPT_CALL
            .scope((), dispatch)
            .await
        {
            // Awaited on this task, so the pacing mode scopes the dispatch's
            // own future (a task-local does not cross a spawn).
            Ok(dispatch_result) => match super::tool_progress::nested(
                session_id,
                tool_name,
                poll_pacing::with_mode(pacing, dispatch_result.result),
            )
            .await
            {
                Ok(result) => {
                    Self::observe_completed_sub_call(
                        tool_name,
                        arguments,
                        &result,
                        collected_artifacts,
                        cancellation_token,
                    )
                    .await
                }
                Err(e) => {
                    let provenance = ErrorProvenance::from(classify_error_data(&e));
                    (
                        (
                            Err(ScriptFailure {
                                message: format!("Tool error from {tool_name}: {}", e.message),
                                provenance: Some(provenance),
                                recorded: None,
                                refused: None,
                            }),
                            provenance.kind.as_str(),
                            None,
                            Vec::new(),
                            None,
                            false,
                        ),
                        StatusReading::default(),
                    )
                }
            },
            Err(e) => (
                (
                    Err(ScriptFailure {
                        message: format!("Dispatch error from {tool_name}: {e}"),
                        refused: super::extension_manager::GuardRefusal::refused(&e),
                        ..ScriptFailure::default()
                    }),
                    "dispatch_error",
                    // A guard's refusal is Biorouter's own sentence. Any other
                    // dispatch error stays out of the person's view.
                    super::extension_manager::GuardRefusal::reason(&e),
                    Vec::new(),
                    None,
                    false,
                ),
                StatusReading::default(),
            ),
        }
    }

    async fn observe_completed_sub_call(
        tool_name: &str,
        arguments: &str,
        result: &CallToolResult,
        collected_artifacts: &Arc<Mutex<CollectedArtifacts>>,
        cancellation_token: &CancellationToken,
    ) -> ObservedSubCallOutcome {
        let (operation, reading) = Self::read_sub_call_status(tool_name, result);
        if result.is_error != Some(true)
            && !cancellation_token.is_cancelled()
            && operation
                .as_ref()
                .is_none_or(|outcome| outcome.status == OperationStatus::Completed)
            && reading.activity != JobActivity::Active
        {
            collected_artifacts
                .lock()
                .await
                .successful_tools
                .insert(tool_name.to_string());
        }
        let (value, kind, user) =
            Self::completed_sub_call_outcome(tool_name, result, collected_artifacts).await;
        let todo_tasks = if value.is_ok() {
            todo_tasks_from_result(tool_name, arguments, result)
        } else {
            Vec::new()
        };
        (
            (
                value,
                kind,
                user,
                todo_tasks,
                operation,
                Self::has_builtin_file_writer_provenance(result),
            ),
            reading,
        )
    }

    fn read_sub_call_status(
        tool_name: &str,
        result: &CallToolResult,
    ) -> (Option<OperationOutcome>, StatusReading) {
        let operation = OperationOutcome::from_call(result);
        let typed_job_state = result
            .meta
            .as_ref()
            .and_then(|meta| meta.get(crate::agents::operation_outcome::OPERATION_META_KEY))
            .map(|_| {
                operation
                    .as_ref()
                    .map(wait::JobState::from)
                    .unwrap_or_default()
            });
        let reading = StatusReading {
            activity: job_status::activity_of_result(tool_name, result),
            typed_job_state,
            hint_secs: job_status::poll_hint_seconds(result),
            held_secs: poll_pacing::held_seconds_in(result),
        };
        (operation, reading)
    }

    fn has_builtin_file_writer_provenance(result: &CallToolResult) -> bool {
        result
            .meta
            .as_ref()
            .and_then(|meta| {
                meta.0
                    .get(super::extension_manager::FILE_PREVIEW_SOURCE_META_KEY)
            })
            .and_then(serde_json::Value::as_str)
            == Some("writer")
    }

    /// The refusals this door owes because **no [`ToolInspector`] reaches it**.
    ///
    /// The JS sandbox hands a script's inner tool calls straight to
    /// `ExtensionManager::dispatch_tool_call`, so the whole inspector stack —
    /// which is where the global-memory consent gate, the session-store refusal
    /// and issue #56's first-crossing disclosure all live — was not on this
    /// path. Since QA finding F7 it is, when the agent loop dispatched the
    /// script (`script_call_gate`); it is still not when a person ran the script
    /// through `POST /agent/call_tool`, and these refusals run FIRST either way,
    /// so none of them becomes an approval card. Each of the three is therefore
    /// re-asked here, against the
    /// **already-evaluated** arguments rather than against the script text: a
    /// path or a payload the script computed at runtime is fully assembled by
    /// the time it arrives, which is what makes these boundary checks strictly
    /// stronger than their inspectors rather than copies of them.
    ///
    /// Returns the metric label and the sentence to answer with. Kept as one
    /// function so the loop has one refusal branch: three inline copies is how
    /// a fourth boundary gets added to two of them.
    ///
    /// [`ToolInspector`]: crate::tool_inspection::ToolInspector
    async fn uninspected_boundary_refusal(
        cap: crate::privacy::CallCapability,
        session_id: &str,
        tool_name: &str,
        evaluated: Option<&rmcp::model::JsonObject>,
        extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
    ) -> Option<(&'static str, String)> {
        const BOUNDARY: crate::security::UninspectedBoundary =
            crate::security::UninspectedBoundary::ExecuteCodeScript;

        if let Some(refusal) =
            crate::managed::ManagedPolicy::load().uninspected_boundary_refusal(tool_name)
        {
            return Some(("managed_policy", refusal.to_string()));
        }
        if let Some(refusal) = crate::security::global_memory::uninspected_boundary_refusal(
            tool_name, evaluated, BOUNDARY,
        ) {
            return Some(("global_memory_consent", refusal));
        }
        // Issue #56. The same boundary, the same reason, for the transcript
        // store: `SessionStoreInspector`'s literal-path scan of the script text
        // is out-computed by exactly one line
        // (`const p = home + "/.config/biorouter/sessions/sessions.db"`). Here
        // the path has already been assembled, so there is nothing left to
        // compute. The store is every conversation on this machine.
        if let Some(refusal) = crate::security::session_store::uninspected_boundary_refusal(
            tool_name, evaluated, BOUNDARY,
        ) {
            return Some(("session_store_read", refusal));
        }
        // The same boundary, and the same reason stated the other way round:
        // `kb_delete_base` promises the user an approval card naming the base
        // and its page count, and a script call is dispatched with no inspector
        // chain to raise one. The refusal names the doors that do ask.
        if let Some(refusal) = crate::security::knowledge_delete::uninspected_boundary_refusal(
            tool_name, evaluated, BOUNDARY,
        ) {
            return Some(("knowledge_delete_consent", refusal));
        }
        // DD-42: the dictionary's writing tools stamp a term with the capability the call
        // was admitted with, and a script a person ran through `POST /agent/call_tool`
        // runs as public, so a private chat's term would land public. Refused from
        // either tier; `dictionary__list_terms` stays callable when managed policy
        // permits it. The store's path, read from the evaluated arguments, is refused here too.
        if let Some(refusal) = crate::security::dictionary_store::uninspected_boundary_refusal(
            tool_name, evaluated, BOUNDARY,
        ) {
            return Some(("dictionary_store", refusal));
        }
        // Issue #56, the first-crossing disclosure, and the sharpest of the
        // three: an undisclosed write here does not merely escape ONE approval
        // card — the handler then records the (caller, target) pair as having
        // crossed, so every later, properly-inspected write to that conversation
        // is silent too. One script call would permanently disable the
        // disclosure for that pair. Narrow by construction: same-tier writes,
        // already-approved pairs and payload-free tools all pass through.
        if let Some(refusal) = crate::agents::workspace_inspector::uninspected_crossing_refusal(
            cap, session_id, tool_name, evaluated, BOUNDARY,
        )
        .await
        {
            return Some(("workspace_tier_crossing", refusal));
        }
        // AO-12, as DEFENCE IN DEPTH: the catalogue never lists a person capability's read or
        // change tool (Crew's, Model setup's, Settings'), so no binding reaches here today
        // (`reply_parts::runs_only_from_the_agent_loop`, the same rule). If one ever did,
        // the host would key the change on a fresh id each run, because a script's sub-call
        // carries no tool-call id, and a retried script could act as the person twice. Asked
        // last, so no check above moves. Model setup and Settings by identity, of the manager
        // the call would be dispatched through: a tool of the same name from an extension of
        // the person's own is listed, and runs.
        if let Some(capability) = person_tool_of(extension_manager, tool_name).await {
            return Some((
                "person_tool_in_script",
                person_tool_script_refusal(tool_name, capability),
            ));
        }
        None
    }

    /// Every check a script's call passes before it is dispatched, in order.
    ///
    /// `Ok` is the arguments to dispatch. `Err` is the one refusal the loop
    /// answers with, from whichever check owed it — one refusal branch, however
    /// many checks feed it.
    async fn admit_sub_call(
        session_id: &str,
        cap: crate::privacy::CallCapability,
        judge: Option<&ScriptJudge>,
        tool_name: &str,
        arguments: &str,
        extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
        cancellation_token: &CancellationToken,
    ) -> Result<String, PreDispatchRefusal> {
        // Issue #63 review, finding 3. A script's tool calls go straight to
        // the extension manager below, and until F7 no `ToolInspector` — the
        // global-memory consent gate included — saw them at all; none still
        // does when no agent loop dispatched the script (`judge` is `None`).
        // The gate had compensated by scanning the *script text* for an
        // embedded memory call, which a runtime-assembled call walks past
        // (`is_global: flag`). This is the same decision taken where there
        // is nothing left to compute: the dispatched name and the evaluated
        // arguments. A boundary that cannot ask the user refuses — and it keeps
        // refusing when a judge below could ask: turning one of these refusals
        // into a card is a decision of its own, not a side effect of F7.
        // Every boundary refusal this door owes, asked in one place. See
        // `uninspected_boundary_refusal` for why a door that no
        // `ToolInspector` reaches has to carry its own.
        Self::boundary_check(cap, session_id, tool_name, arguments, extension_manager).await?;
        // QA finding F7: the call faces the permission decision it would face
        // as a direct call — the agent's inspectors, its mode, and the user's
        // allow/deny entries under THIS tool's name — and an ask goes to the
        // person on a card naming it. After the boundary refusals, so nothing
        // they refuse becomes something a card can allow.
        let admitted = Self::judged_arguments(
            judge,
            cap,
            tool_name,
            arguments.to_string(),
            cancellation_token,
        )
        .await
        .map_err(|refusal| PreDispatchRefusal {
            kind: refusal.kind,
            user_note: Some(refusal.user_note.into()),
            refused: Some(refusal.refused()),
            error: attribute_sub_call_error(tool_name, refusal.message),
        })?;
        // …and that holds for what actually RUNS. A PreToolUse hook may have
        // rewritten the arguments, and the refusals above only ever saw the
        // script's own; a rewrite must not be the one way a call that names the
        // global memory store or the transcript database reaches a card instead
        // of this refusal.
        if admitted != arguments {
            Self::boundary_check(cap, session_id, tool_name, &admitted, extension_manager).await?;
        }
        Ok(admitted)
    }

    /// [`Self::uninspected_boundary_refusal`] on one set of arguments, as the
    /// refusal the loop answers with.
    async fn boundary_check(
        cap: crate::privacy::CallCapability,
        session_id: &str,
        tool_name: &str,
        arguments: &str,
        extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
    ) -> Result<(), PreDispatchRefusal> {
        let evaluated = serde_json::from_str::<serde_json::Value>(arguments).ok();
        let evaluated = evaluated.as_ref().and_then(serde_json::Value::as_object);
        match Self::uninspected_boundary_refusal(
            cap,
            session_id,
            tool_name,
            evaluated,
            extension_manager,
        )
        .await
        {
            // Biorouter's own words about its own rule, so the person reads
            // the same reason the script gets.
            Some((kind, refusal)) => Err(PreDispatchRefusal {
                kind,
                user_note: Some(refusal.clone().into()),
                error: refusal,
                refused: Some(InnerRefusal::Guard),
            }),
            // After every refusal above, so a policy that denies the tool is the one the model
            // hears: "call it directly" would only lead it to the same denial. Here and not at the
            // server, which cannot tell a script's call from a subagent's: both are answered with
            // the view, and only a script's is dropped before anyone sees it.
            None if waits_for_an_answer(tool_name, evaluated) => Err(PreDispatchRefusal {
                kind: WAIT_IN_SCRIPT,
                user_note: Some(WAIT_IN_SCRIPT_NOTE.into()),
                error: WAIT_IN_SCRIPT_REFUSAL.to_owned(),
                refused: None,
            }),
            None => Ok(()),
        }
    }

    /// Dispatch one ADMITTED sub-call and record it: the size limit, the
    /// attribution of its error to its tool, and its executed-calls record.
    /// What a script's call and each `wait_for` check share after admission.
    #[allow(clippy::too_many_arguments)]
    async fn dispatch_and_record(
        session_id: &str,
        cap: crate::privacy::CallCapability,
        tool_name: &str,
        arguments: &str,
        extension_manager: Option<&std::sync::Weak<crate::agents::ExtensionManager>>,
        collected_artifacts: &Arc<Mutex<CollectedArtifacts>>,
        cancellation_token: &CancellationToken,
        pacing: PacingMode,
    ) -> (Result<String, ScriptFailure>, StatusReading) {
        let (
            (result, mut failure_kind, user_error, mut todo_tasks, operation, builtin_file_writer),
            reading,
        ) = Self::dispatch_sub_call_observed(
            session_id,
            cap,
            tool_name,
            arguments,
            extension_manager,
            collected_artifacts,
            cancellation_token,
            pacing,
        )
        .await;
        let result = result.and_then(|value| {
            if value.len() > MAX_JS_TOOL_RESULT_BYTES {
                failure_kind = "result_too_large";
                Err(format!("Tool result exceeds the {MAX_JS_TOOL_RESULT_BYTES} byte limit").into())
            } else {
                Ok(value)
            }
        });
        // Centralized attribution: whichever path failed, the error the
        // script (and therefore the step-level result) sees names the
        // tool; see `attribute_sub_call_error`.
        let result = result.map_err(|mut error| {
            error.message = attribute_sub_call_error(tool_name, error.message);
            error
        });
        // Per-call telemetry for the UI's executed-calls view (issue #28).
        // The Err string is intentionally NOT recorded; see
        // `ToolCallRecord::failed`.
        {
            let record = match &result {
                Ok(value) => {
                    let mut record = ToolCallRecord::ok(tool_name, arguments, value.len());
                    if todo_tasks.len() == 1 {
                        record.todo_task = todo_tasks.pop();
                    } else {
                        record.todo_tasks = todo_tasks;
                    }
                    record.operation = operation;
                    record.builtin_file_writer = builtin_file_writer;
                    record
                }
                Err(error) => ToolCallRecord::failed_as(
                    tool_name,
                    arguments,
                    user_error.as_deref(),
                    failure_kind,
                    error,
                ),
            };
            let mut collected = collected_artifacts.lock().await;
            if let Ok(value) = &result {
                collected.quote(tool_name, value);
            }
            if let Some(held) = reading.held_secs {
                collected.held_checks += 1;
                collected.held_seconds = collected.held_seconds.saturating_add(held);
            }
            collected.record_call(record, tool_name, arguments);
        }
        (result, reading)
    }

    async fn wait_agent(session_id: &str) -> Option<Arc<crate::agents::Agent>> {
        crate::execution::manager::AgentManager::instance()
            .await
            .ok()?
            .peek_agent(session_id)
            .await
    }

    /// Serve a script's `sleep(seconds)`: wait without the model, within the
    /// script's waiting budget, and end at once on Stop (`None`).
    async fn serve_sleep(
        payload: &str,
        waited: &mut Duration,
        cancellation_token: &CancellationToken,
        agent: Option<&crate::agents::Agent>,
    ) -> Option<Result<String, ScriptFailure>> {
        let unit = wait::wait_unit();
        let seconds = payload.parse::<f64>().unwrap_or(0.0).max(0.0);
        let budget = unit * u32::try_from(wait::SCRIPT_WAIT_BUDGET_SECS).unwrap_or(270);
        let requested = unit.mul_f64(seconds);
        if *waited >= budget || waited.saturating_add(requested) > budget {
            return Some(Err(Self::wait_budget_spent(*waited, unit).into()));
        }
        let started = tokio::time::Instant::now();
        tokio::select! {
            biased;
            () = cancellation_token.cancelled() => return None,
            () = async {
                match agent {
                    Some(agent) => agent.user_steer_waiting().await,
                    None => std::future::pending().await,
                }
            } => {
                *waited = budget;
                return Some(Ok((started.elapsed().as_secs_f64() / unit.as_secs_f64()).to_string()));
            }
            () = tokio::time::sleep(requested) => {}
        }
        *waited = waited.saturating_add(requested);
        Some(Ok(seconds.to_string()))
    }

    fn wait_budget_spent(waited: Duration, unit: Duration) -> String {
        format!(
            "this script has already waited {} s, and a script may wait at most {} s in all \
             (sleep() and wait_for() together). Record what you have with record_result and \
             end the script, then wait again with code_execution__wait_for or a new script.",
            waited.as_millis() / unit.as_millis().max(1),
            wait::SCRIPT_WAIT_BUDGET_SECS
        )
    }

    /// Serve a script's `wait_for({...})`: the same wait as the top-level tool,
    /// its checks admitted like the script's other calls. `None` on Stop.
    async fn serve_wait_for(
        &self,
        payload: &str,
        waited: &mut Duration,
        parts: watch::WatchRequestParts<'_>,
    ) -> Option<Result<String, ScriptFailure>> {
        let unit = wait::wait_unit();
        let budget = unit * u32::try_from(wait::SCRIPT_WAIT_BUDGET_SECS).unwrap_or(u32::MAX);
        let remaining = budget.saturating_sub(*waited);
        let left = u64::try_from(remaining.as_nanos() / unit.as_nanos()).unwrap_or(u64::MAX);
        if left < wait::MIN_INTERVAL_FLOOR_SECS {
            return Some(Err(format!(
                "wait_for: {}",
                Self::wait_budget_spent(*waited, unit)
            )
            .into()));
        }
        let params = match serde_json::from_str::<wait::WaitForParams>(payload) {
            Ok(params) => params,
            Err(error) => return Some(Err(format!("wait_for: invalid arguments: {error}").into())),
        };
        let session_id = parts.session_id;
        let (plan, job) = match wait::resolve_job_id(
            session_id,
            params,
            left.min(wait::MAX_TIMEOUT_SECS),
        )
        .await
        {
            Ok(resolved) => resolved,
            Err(error) => return Some(Err(error.into())),
        };
        if job.as_ref().is_some_and(|job| job.local.is_none()) {
            let catalogue = self.get_catalogue(Some(parts.cap), session_id).await;
            if let Err(error) = Self::check_wait_catalogue(&plan, &catalogue, true) {
                return Some(Err(error.into()));
            }
        }
        let started = tokio::time::Instant::now();
        let report = self
            .run_resolved_wait(&plan, job.as_ref(), parts, unit)
            .await;
        *waited = if report.end == wait::WaitEnd::Steered {
            budget
        } else {
            waited.saturating_add(started.elapsed())
        };
        if report.end == wait::WaitEnd::Cancelled {
            return None;
        }
        let watching = watch::active_watch_for(session_id, &plan.tool, &plan.arguments);
        Some(wait::report_json(&plan, &report, watching.as_deref()).map_err(ScriptFailure::from))
    }

    async fn run_resolved_wait(
        &self,
        plan: &wait::WaitPlan,
        job: Option<&wait::ResolvedJob>,
        parts: watch::WatchRequestParts<'_>,
        unit: Duration,
    ) -> wait::WaitReport {
        let watch::WatchRequestParts {
            session_id,
            cap,
            judge,
            extension_manager,
            collected: collected_artifacts,
            turn: cancellation_token,
        } = parts;
        let agent = Self::wait_agent(session_id).await;
        let report = if let Some((job, kind)) = job.and_then(|job| Some((job, job.local?))) {
            let mut checker = wait::ReadCheck {
                client: self,
                session_id,
                cap,
                kind,
                job_id: &job.id,
                collected_artifacts,
            };
            wait::run_wait(
                plan,
                &mut checker,
                unit,
                cancellation_token,
                agent.as_deref(),
            )
            .await
        } else {
            let mut checker = ManagedCheck {
                session_id,
                cap,
                judge,
                extension_manager,
                collected_artifacts,
                cancellation_token,
                tool: &plan.tool,
                arguments: Value::Object(plan.arguments.clone()).to_string(),
                admitted: None,
            };
            wait::run_wait(
                plan,
                &mut checker,
                unit,
                cancellation_token,
                agent.as_deref(),
            )
            .await
        };
        if let Some(job) = job {
            job.mark_seen(&report);
        }
        report
    }

    fn check_wait_catalogue(
        plan: &wait::WaitPlan,
        catalogue: &[McpTool],
        resolved_by_id: bool,
    ) -> Result<(), String> {
        if catalogue.iter().any(|tool| tool.name.as_ref() == plan.tool) {
            return Ok(());
        }
        if resolved_by_id {
            return Err(
                "wait_for: the saved status check is not a tool this chat can call.".into(),
            );
        }
        Err(format!(
            "wait_for: `{}` is not a tool this chat can call from code_execution. Name \
             the status tool by its full name, server__tool, as search_modules lists it.",
            plan.tool
        ))
    }

    /// Serve one of the script's host functions (`sleep`, `wait_for`,
    /// `watch_job`; see [`wait::is_host_request`]). `None` on Stop.
    async fn serve_host_request(
        &self,
        name: &str,
        arguments: &str,
        parts: watch::WatchRequestParts<'_>,
        waited: &mut Duration,
        watch_host: Option<&Arc<dyn watch::WatchHost>>,
    ) -> Option<Result<String, ScriptFailure>> {
        // The script's `execute_code` call holds one of the eight dispatch
        // permits the whole daemon shares. A timed wait does no work, so it
        // hands the permit back for its length, as a parked approval does
        // (`script_call_gate`): eight sleeping scripts must not stall every
        // other tool call. `None` where the call holds none to hand back.
        let permit = parts
            .judge
            .and_then(|judge| judge.gate.parked_permit_handle());
        if name == wait::SLEEP_REQUEST {
            let agent = Self::wait_agent(parts.session_id).await;
            let sleep = Self::serve_sleep(arguments, waited, parts.turn, agent.as_deref());
            return match permit {
                Some(permit) => permit.while_parked(sleep).await,
                None => sleep.await,
            };
        }
        if name == wait::WAIT_REQUEST {
            let wait_for = self.serve_wait_for(arguments, waited, parts);
            return match permit {
                Some(permit) => permit.while_parked(wait_for).await,
                None => wait_for.await,
            };
        }
        let turn = parts.turn.clone();
        let answer = watch::serve_script_watch(parts, watch_host, arguments).await;
        (!turn.is_cancelled()).then_some(answer)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_tool_handler(
        self,
        session_id: String,
        cap: crate::privacy::CallCapability,
        judge: Option<ScriptJudge>,
        mut call_rx: mpsc::UnboundedReceiver<ToolCallRequest>,
        extension_manager: Option<std::sync::Weak<crate::agents::ExtensionManager>>,
        collected_artifacts: Arc<Mutex<CollectedArtifacts>>,
        cancellation_token: CancellationToken,
        // What a script's `watch_job()` resumes the chat through; `None`
        // where there is no chat to resume (the handler's own tests).
        watch_host: Option<Arc<dyn watch::WatchHost>>,
        parallel_dispatch: parallel::DispatchContext,
    ) {
        let mut tool_calls = 0;
        // Time this script has spent in sleep() and wait_for().
        let mut waited = Duration::ZERO;
        loop {
            // Issue #72: once the turn is cancelled, stop taking new work rather
            // than dispatching calls that would only be cancelled again — and,
            // more importantly, return promptly so `wind_down_tool_handler` does
            // not have to abort us while a nested call is still propagating its
            // cancellation downstream.
            let next = tokio::select! {
                biased;
                () = cancellation_token.cancelled() => None,
                message = call_rx.recv() => message,
            };
            let Some((tool_name, arguments, response_tx)) = next else {
                break;
            };
            let parts = watch::WatchRequestParts {
                session_id: &session_id,
                cap,
                judge: judge.as_ref(),
                extension_manager: extension_manager.as_ref(),
                collected: &collected_artifacts,
                turn: &cancellation_token,
            };
            if tool_name == parallel::REQUEST {
                let served = super::agent::boxed_off_frame(|| {
                    parallel_dispatch.serve(parts, &arguments, &mut tool_calls)
                })
                .await;
                match served {
                    Some(answer) => {
                        let _ = response_tx.send(answer);
                        continue;
                    }
                    None => break,
                }
            }
            // `sleep()`, `wait_for()` and `watch_job()`: served here, not
            // dispatched. A Stop drops the response, which ends the script's
            // wait at once.
            if wait::is_host_request(&tool_name) {
                let served = super::agent::boxed_off_frame(|| {
                    self.serve_host_request(
                        &tool_name,
                        &arguments,
                        parts,
                        &mut waited,
                        watch_host.as_ref(),
                    )
                })
                .await;
                match served {
                    Some(answer) => {
                        let _ = response_tx.send(answer);
                        continue;
                    }
                    None => break,
                }
            }
            tool_calls += 1;
            if tool_calls > MAX_JS_TOOL_CALLS {
                Self::refuse_sub_call(
                    &collected_artifacts,
                    &tool_name,
                    &arguments,
                    past_the_call_limit(),
                    response_tx,
                )
                .await;
                continue;
            }
            Self::serve_sub_call(parts, (tool_name, arguments, response_tx)).await;
        }
    }

    async fn serve_sub_call(parts: watch::WatchRequestParts<'_>, request: ToolCallRequest) {
        let watch::WatchRequestParts {
            session_id,
            cap,
            judge,
            extension_manager,
            collected,
            turn,
        } = parts;
        let (tool_name, arguments, response_tx) = request;
        let arguments = match Self::admit_sub_call(
            session_id,
            cap,
            judge,
            &tool_name,
            &arguments,
            extension_manager,
            turn,
        )
        .await
        {
            Ok(admitted) => admitted,
            Err(refusal) => {
                Self::refuse_sub_call(collected, &tool_name, &arguments, refusal, response_tx)
                    .await;
                return;
            }
        };
        // A repeated status check of a running job is held before it
        // runs (`tool_monitor::poll_pacing`). The hold does no work, so it
        // hands back the script's dispatch permit, as `sleep()` does; this
        // handler is spawned, so the handle is installed here rather than
        // inherited from the `execute_code` body.
        let permit = judge.and_then(|judge| judge.gate.parked_permit_handle());
        let (result, _reading) = crate::agents::tool_dispatch_limits::with_parking_handle(
            permit,
            Self::dispatch_and_record(
                session_id,
                cap,
                &tool_name,
                &arguments,
                extension_manager,
                collected,
                turn,
                PacingMode::DelayQuietly,
            ),
        )
        .await;
        let _ = response_tx.send(result);
    }

    /// The judge for the calls an `execute_code` script or a `wait_for` makes,
    /// asked once per tool call at the one place that can tell the three cases
    /// apart. See `script_call_gate::judge_for`.
    fn script_judge(
        session_id: &str,
        catalogue: &[McpTool],
    ) -> Result<Option<ScriptJudge>, String> {
        match crate::agents::script_call_gate::judge_for(session_id) {
            crate::agents::script_call_gate::ScriptJudging::By(gate) => {
                let risks = crate::permission::tool_risk::ToolRiskRegistry::new();
                // Graded from the exact list the script's imports are built from,
                // so every call it can make has its own tool's grade.
                risks.refresh_from_tools(catalogue);
                Ok(Some(ScriptJudge { gate, risks }))
            }
            crate::agents::script_call_gate::ScriptJudging::PersonDriven => Ok(None),
            crate::agents::script_call_gate::ScriptJudging::JudgeLost => {
                tracing::error!(
                    counter.biorouter.script_call_judge_lost = 1,
                    session = %session_id,
                    "an execute_code call dispatched by the agent loop reached the handler with \
                     no script-call judge installed; refusing the script rather than running its \
                     tool calls unjudged (a task-local does not survive a tokio::spawn; see \
                     agents::script_call_gate)"
                );
                Err(crate::agents::script_call_gate::JUDGE_LOST_REFUSAL.to_string())
            }
        }
    }

    /// `code_execution__wait_for`: call a status tool until the job stops,
    /// with no model turn per check.
    async fn handle_wait_for(
        &self,
        session_id: &str,
        cap: crate::privacy::CallCapability,
        arguments: Option<JsonObject>,
        cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, String> {
        let params: wait::WaitForParams =
            serde_json::from_value(Value::Object(arguments.unwrap_or_default()))
                .map_err(|error| format!("invalid wait_for arguments: {error}"))?;
        let (plan, job) = wait::resolve_job_id(session_id, params, wait::MAX_TIMEOUT_SECS).await?;
        // The reach a script has: a tool missing from the importable catalogue
        // (Gate E, `kb_delete_base`, the spawn tool) is missing here too.
        let judge = if job.as_ref().and_then(|job| job.local).is_some() {
            None
        } else {
            let catalogue = self.get_catalogue(Some(cap), session_id).await;
            Self::check_wait_catalogue(&plan, &catalogue, job.is_some())?;
            Self::script_judge(session_id, &catalogue)?
        };
        let collected_artifacts = Arc::new(Mutex::new(CollectedArtifacts::default()));
        let manager = self.context.extension_manager.clone();
        let parts = watch::WatchRequestParts {
            session_id,
            cap,
            judge: judge.as_ref(),
            extension_manager: manager.as_ref(),
            collected: &collected_artifacts,
            turn: &cancellation_token,
        };
        let report = self
            .run_resolved_wait(&plan, job.as_ref(), parts, wait::wait_unit())
            .await;
        let collected = collected_artifacts.lock().await;
        let meta = Self::collected_meta(&collected, false);
        // A wait that timed out on a call this chat already watches does not
        // offer a watch again: the watch resumes the chat when the job ends.
        let watching = watch::active_watch_for(session_id, &plan.tool, &plan.arguments);
        let text = wait::report_text(&plan, &report, watching.as_deref());
        let structured = wait::wire_report(
            &plan,
            &report,
            watching.as_deref(),
            text.as_ref().err().map(String::as_str),
            true,
        );
        let mut structured = serde_json::to_value(structured).map_err(|error| error.to_string())?;
        if let Err(message) = &text {
            let failure = ScriptFailure {
                message: message.clone(),
                provenance: report.error_provenance,
                recorded: None,
                refused: None,
            };
            if let Some(Value::Object(envelope)) = failure.envelope() {
                if let Some(fields) = structured.as_object_mut() {
                    fields.extend(envelope);
                }
            }
        }
        let mut result = match text {
            Ok(text) => CallToolResult::success(vec![Content::text(text)]),
            Err(error) => CallToolResult::error(vec![Content::text(format!("Error: {error}"))]),
        };
        result.structured_content = Some(structured);
        result.meta = meta;
        Ok(result)
    }
}

/// One `wait_for` check through the path a script's own call takes. The first
/// check is admitted in full (boundary refusals, then the judge); later checks
/// repeat the SAME admitted call, so they re-run the boundary refusals but not
/// the judge, and a person is asked at most once per wait rather than once per
/// check.
struct ManagedCheck<'a> {
    session_id: &'a str,
    cap: crate::privacy::CallCapability,
    judge: Option<&'a ScriptJudge>,
    extension_manager: Option<&'a std::sync::Weak<crate::agents::ExtensionManager>>,
    collected_artifacts: &'a Arc<Mutex<CollectedArtifacts>>,
    cancellation_token: &'a CancellationToken,
    tool: &'a str,
    arguments: String,
    admitted: Option<String>,
}

impl wait::StatusCheck for ManagedCheck<'_> {
    fn check_observed(
        &mut self,
        wait_token: Option<CancellationToken>,
    ) -> futures::future::BoxFuture<'_, wait::ObservedCheck> {
        Box::pin(async move {
            let token = wait_token.as_ref().unwrap_or(self.cancellation_token);
            let admission = match &self.admitted {
                None => CodeExecutionClient::admit_sub_call(
                    self.session_id,
                    self.cap,
                    self.judge,
                    self.tool,
                    &self.arguments,
                    self.extension_manager,
                    token,
                )
                .await
                .inspect(|admitted| {
                    self.admitted = Some(admitted.clone());
                }),
                Some(admitted) => CodeExecutionClient::boundary_check(
                    self.cap,
                    self.session_id,
                    self.tool,
                    admitted,
                    self.extension_manager,
                )
                .await
                .map(|()| admitted.clone()),
            };
            let arguments = match admission {
                Ok(arguments) => arguments,
                Err(refusal) => {
                    CodeExecutionClient::record_refusal(
                        self.collected_artifacts,
                        self.tool,
                        &self.arguments,
                        &refusal,
                    )
                    .await;
                    return wait::ObservedCheck {
                        reading: wait::CheckReading {
                            value: Err(refusal.error),
                            activity: JobActivity::Unknown,
                            hint_secs: None,
                        },
                        job_state: None,
                        error_provenance: None,
                    };
                }
            };
            let (value, reading) = CodeExecutionClient::dispatch_and_record(
                self.session_id,
                self.cap,
                self.tool,
                &arguments,
                self.extension_manager,
                self.collected_artifacts,
                token,
                PacingMode::RecordOnly,
            )
            .await;
            let error_provenance = value.as_ref().err().and_then(|error| error.provenance);
            wait::ObservedCheck {
                reading: wait::CheckReading {
                    value: value.map_err(|error| error.message),
                    activity: reading.activity,
                    hint_secs: reading.hint_secs,
                },
                job_state: reading.typed_job_state,
                error_provenance,
            }
        })
    }
}

#[async_trait]
impl McpClientTrait for CodeExecutionClient {
    #[allow(clippy::too_many_lines)]
    async fn list_tools(
        &self,
        _next_cursor: Option<String>,
        _cancellation_token: CancellationToken,
    ) -> Result<ListToolsResult, Error> {
        fn schema<T: JsonSchema>() -> JsonObject {
            serde_json::to_value(schema_for!(T))
                .map(|v| v.as_object().unwrap().clone())
                .expect("valid schema")
        }

        let operation_id = serde_json::json!({"type": "string", "format": "uuid"});
        let transfer = serde_json::json!({
            "type": "object",
            "required": ["operation_id", "status", "pages", "rows", "bytes"],
            "properties": {
                "operation_id": operation_id,
                "status": {"type": "string", "enum": ["queued", "running", "completed", "failed", "cancelled"]},
                "pages": {"type": "integer"},
                "rows": {"type": "integer"},
                "bytes": {"type": "integer"},
                "receipt": {
                    "type": "object",
                    "required": ["operation_id", "path", "sha256", "rows", "source"],
                    "properties": {
                        "operation_id": operation_id,
                        "path": {"type": "string"},
                        "sha256": {"type": "string"},
                        "rows": {"type": "integer"},
                        "source": {"type": "string"}
                    }
                }
            }
        });
        let mut transfer_start = transfer.clone();
        transfer_start["properties"]["job_id"] = serde_json::json!({"type": "string"});
        let with_output = |tool: McpTool, output: Value| McpTool {
            output_schema: Some(Arc::new(
                output.as_object().expect("object output schema").clone(),
            )),
            ..tool
        };

        Ok(ListToolsResult {
            tools: job_watch::tools(vec![
                with_output(McpTool::new(
                    "tool_job",
                    "Check the status of a background tool job in this chat, retrieve its result, or request cancellation using its operation ID.",
                    schema::<ToolJobParams>(),
                ).annotate(ToolAnnotations {
                    read_only_hint: Some(false),
                    ..Default::default()
                }), serde_json::json!({
                    "type": "object",
                    "properties": {
                        "state": {"type": "string"},
                        "tool": {"type": "string"},
                        "created_at_ms": {"type": "integer"},
                        "updated_at_ms": {"type": "integer"},
                        "cancellation_requested": {"type": "boolean"},
                        "progress": {"type": "number"},
                        "result_available": {"type": "boolean"},
                        "operation": {"type": "object", "properties": {
                            "id": operation_id,
                            "version": {"type": "integer"},
                            "status": {"type": "string"},
                            "error": {"type": "object"}
                        }}
                    },
                    "description": "Status details. The result action may return the underlying tool's output."
                })),
                with_output(McpTool::new("start_transfer", "Export a read-only structured rows.v1 page supplier to a new CSV filename in this chat's workspace. Supply immutable arguments, ordered columns, exact expected_rows, deadline_seconds and an idempotency_key. The transfer continues after this turn. Repeat the identical request to resume an interrupted transfer.", schema::<transfer::StartTransferParams>()).annotate(ToolAnnotations {
                    read_only_hint: Some(false), destructive_hint: Some(false), idempotent_hint: Some(true), ..Default::default()
                }), transfer_start),
                with_output(McpTool::new("transfer_status", "Read this chat's transfer progress or completed receipt by operation_id.", schema::<transfer::TransferSelector>()).annotate(ToolAnnotations {
                    read_only_hint: Some(true), destructive_hint: Some(false), idempotent_hint: Some(true), ..Default::default()
                }), transfer.clone()),
                with_output(McpTool::new("cancel_transfer", "Request cancellation of this chat's transfer by operation_id. A published transfer keeps its receipt.", schema::<transfer::TransferSelector>()).annotate(ToolAnnotations {
                    read_only_hint: Some(false), destructive_hint: Some(false), idempotent_hint: Some(true), ..Default::default()
                }), transfer),
                McpTool::new(
                    "execute_code".to_string(),
                    indoc! {r#"
                        Run dependent MCP calls or compute over tool results in synchronous JavaScript. Use an effective direct tool for basic operations.

                        ```javascript
                        import { list_items, read_item } from "module_name";
                        const items = list_items({ category: "recent" });
                        record_result(items.map((item) => read_item({ id: item.id })));
                        ```

                        Use parallel([[toolFunction, args], ...]) for up to 16 calls. Consecutive read-only calls overlap. Other calls run alone. Results stay in input order as { ok: true, value } or { ok: false, error }.

                        Always supply tool_graph for the UI. Each node has tool ("server/name"), description, and depends_on (zero-based dependency indices, [] for none).

                        Tool results may be parsed objects. Check with typeof before calling string methods. Use record_result to inspect values or JSON.stringify for string output.
                        Job IDs come from tool results. Use wait_for({ job_id }) to wait, or watch_job for other tools' jobs. Finish notes arrive automatically.

                        Import only listed, case-sensitive capability or extension names. Node.js, browser APIs, require, and the code_execution module are unavailable. Use listed capabilities for files or commands. Outside the script, call code_execution__search_modules for unknown tools or code_execution__read_module for missing signatures in a known module. Reuse signatures already returned.

                        String.raw preserves backslashes. Template literals still parse ${...} and backticks. For shell expansion or fences, use a quoted string with \n escapes or a direct tool. For a literal dollar-brace sequence, write ${"$"}{. Prefer one scripting language.
                    "#}
                    .to_string()
                        + &script_limits(),
                    schema::<ExecuteCodeParams>(),
                )
                .annotate(ToolAnnotations {
                    title: Some("Execute JavaScript".to_string()),
                    read_only_hint: Some(false),
                    destructive_hint: Some(true),
                    idempotent_hint: Some(false),
                    open_world_hint: Some(true),
                }),
                with_output(McpTool::new(
                    "wait_for".to_string(),
                    indoc! {r#"
                        Wait for a job in this turn. Biorouter checks its status and returns one report
                        when the condition is met or the wait ends. Registered jobs send a finish note
                        automatically.
                        For other tools' jobs that take longer, use code_execution__watch_job.

                        ARGUMENTS:
                        Supply either job_id or tool.
                        - job_id: the ID returned by a registered job's starter.
                        - tool: the status tool's full name, server__tool (e.g. "cdwagent__CDW-query_job_status").
                        - arguments: the status tool's arguments (e.g. {"job_id": "..."}).
                        - until (optional): omit to stop when the result no longer reads as an active job (a
                          status, state or phase field such as queued, running or executing, or an
                          io.biorouter/operation envelope); "changed" to stop when the result changes (timing
                          fields such as elapsed_seconds are ignored); or {"pointer": "/status", "values":
                          ["completed", "failed"]} to stop when the value at that JSON pointer is one of them.
                        - timeout_seconds (optional): default 240, at most 270.
                        - min_interval_seconds (optional): seconds between checks, default 30, at least 10. A
                          longer recommended_poll_seconds, retry_after or poll_after in the result is honoured.

                        The structured result has state (why the wait stopped) and job_state (active, completed,
                        failed, cancelled, timed_out or unknown). Read job results only when results_ready is true.
                        job_state "timed_out" means the provider reported a timeout. state "timed_out" means
                        the wait window expired and the provider job may still be running.
                        A truncated last result is returned as last_result_preview with last_result_truncated true.
                        A successful status lookup can report a failed job. Each check is permission-checked.
                        Stop ends the wait at once. Inside execute_code, use wait_for({...}).
                    "#}
                    .to_string(),
                    schema::<wait::WaitForParams>(),
                )
                .annotate(ToolAnnotations {
                    title: Some("Wait for a job".to_string()),
                    read_only_hint: Some(false),
                    destructive_hint: Some(false),
                    idempotent_hint: Some(false),
                    open_world_hint: Some(true),
                }), serde_json::json!({
                    "type": "object",
                    "required": ["state", "job_state", "results_ready", "checks", "elapsed_seconds", "last_result"],
                    "properties": {
                        "state": {"type": "string"},
                        "job_state": {"type": "string"},
                        "results_ready": {"type": "boolean"},
                        "checks": {"type": "integer"},
                        "elapsed_seconds": {"type": "integer"},
                        "value": {},
                        "value_truncated": {"type": "boolean"},
                        "value_preview": {"type": "string"},
                        "last_result": {},
                        "last_result_preview": {"type": "string"},
                        "last_result_truncated": {"type": "boolean"},
                        "earlier_output": {"type": "string"},
                        "watch_id": {"type": "string"},
                        "check_error": {"type": "string"},
                        "check_error_provenance": {"type": "object"}
                    }
                })),
                with_output(McpTool::new(
                    "watch_job".to_string(),
                    indoc! {r#"
                        Observe another tool's running job in the background. End your turn after receiving the watch ID.
                        Supply the full tool name and its status arguments. A registered job_id returns its
                        existing registration, which sends finish notes automatically. Restart recovery applies
                        to eligible read-only status tools with one opaque job_id and a verified supplier identity.
                        For code_execution__transfer_status supply its exact operation_id.
                        Other admitted status calls use a process-local watch that ends on restart.

                        - until (optional): "inactive" by default, "changed", or a JSON pointer and matching values.
                        - min_interval_seconds (optional): minimum interval between background checks.
                        - max_wait_minutes (optional): default 60, at most 240.
                        - note (optional): up to 500 characters for the terminal notice.
                        - cancel (optional): a watch ID or "all". This stops observation and leaves the job running.

                        Progress and terminal notices appear in the chat. The daemon may continue the chat after
                        the terminal notice if it can do so safely. For other status calls, use wait_for.
                    "#}
                    .to_string(),
                    schema::<watch::WatchJobParams>(),
                )
                .annotate(ToolAnnotations {
                    title: Some("Watch a job".to_string()),
                    read_only_hint: Some(false),
                    destructive_hint: Some(false),
                    idempotent_hint: Some(false),
                    open_world_hint: Some(true),
                }), serde_json::json!({
                    "type": "object",
                    "properties": {
                        "state": {"type": "string", "enum": ["watching", "finished", "matched", "changed", "not_a_job", "already"]},
                        "watch_id": {"type": "string"},
                        "job_id": {"type": "string"},
                        "note": {"type": "string"},
                        "current": {},
                        "last_result": {},
                        "cancelled": {"type": "string"}
                    }
                })),
                McpTool::new(
                    "read_module".to_string(),
                    indoc! {r#"
                        Read tool definitions for a module you already know.

                        PATHS:
                        - "serverName" → lists all tools with signatures (shows required vs optional params)
                        - "serverName/toolName" → full details for one tool including description

                        USE THIS BEFORE execute_code when:
                        - You know the module name but search_modules did not return the tool you need
                        - You need to inspect other tools in the same module
                        - A previous call failed because the signature itself was incomplete or misunderstood

                        Do not call this for a tool whose full signature was already returned by search_modules.

                        The signature format is: toolName({ param1: type, param2?: type }): string
                        Parameters with ? are optional; others are required.
                    "#}
                    .to_string(),
                    schema::<ReadModuleParams>(),
                )
                .annotate(ToolAnnotations {
                    title: Some("Read module".to_string()),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    idempotent_hint: Some(true),
                    open_world_hint: Some(false),
                }),
                McpTool::new(
                    "search_modules".to_string(),
                    indoc! {r#"
                        Find which MCP TOOL/MODULE to import inside an execute_code script, by matching a
                        tool's name or description. This searches the local catalog of installed tools only:
                        it does NOT search the web, documents, or knowledge bases, and it does not answer
                        questions. Use it solely to locate a tool you intend to call from execute_code.

                        USAGE:
                        - Single term: terms="github" (just a plain string)
                        - Multiple terms: terms=["git", "shell"] (a JSON array, NOT a string)
                        - Regex patterns: terms="sh.*", regex=true

                        IMPORTANT: Do NOT stringify arrays. Use terms=["a","b"] not terms="[\"a\",\"b\"]"

                        Returns ranked tools with complete import syntax and parameter signatures, ready for execute_code.
                        Use this only when you are about to write an execute_code script and don't know which
                        module contains the tool you need. For a web-research or factual question, use a web
                        tool or answer directly, not this.
                        Do not follow it with read_module unless the needed tool was not returned.
                    "#}
                    .to_string(),
                    schema::<SearchModulesParams>(),
                )
                .annotate(ToolAnnotations {
                    title: Some("Search modules".to_string()),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    idempotent_hint: Some(true),
                    open_world_hint: Some(false),
                }),
            ]),
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
        meta: McpMeta,
        cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        if name == "tool_job" {
            return Ok(self
                .handle_tool_job(&meta.session_id, meta.capability, arguments)
                .await);
        }
        if matches!(
            name,
            "start_transfer" | "transfer_status" | "cancel_transfer"
        ) {
            let args = Value::Object(arguments.unwrap_or_default());
            let invalid =
                || CallToolResult::error(vec![Content::text("Invalid transfer arguments.")]);
            return Ok(if name == "start_transfer" {
                match serde_json::from_value(args) {
                    Ok(spec) => {
                        self.start_transfer(
                            &meta.session_id,
                            meta.capability,
                            spec,
                            cancellation_token,
                        )
                        .await
                    }
                    Err(_) => invalid(),
                }
            } else {
                match serde_json::from_value(args) {
                    Ok(selector) => {
                        self.transfer_lookup(&meta.session_id, selector, name == "cancel_transfer")
                            .await
                    }
                    Err(_) => invalid(),
                }
            });
        }
        if name == "watch_job" {
            return Ok(self
                .handle_watch_job(
                    &meta.session_id,
                    meta.capability,
                    arguments,
                    cancellation_token,
                )
                .await
                .unwrap_or_else(|error| {
                    CallToolResult::error(vec![Content::text(format!("Error: {error}"))])
                }));
        }
        if name == "wait_for" {
            return Ok(self
                .handle_wait_for(
                    &meta.session_id,
                    meta.capability,
                    arguments,
                    cancellation_token,
                )
                .await
                .unwrap_or_else(|error| {
                    CallToolResult::error(vec![Content::text(format!("Error: {error}"))])
                }));
        }
        if name == "execute_code" {
            return Ok(self
                .handle_execute_code(
                    &meta.session_id,
                    meta.capability,
                    arguments,
                    cancellation_token,
                )
                .await
                .unwrap_or_else(|error| {
                    CallToolResult::error(vec![Content::text(format!("Error: {error}"))])
                }));
        }
        let result = match name {
            // Issue #56 Gate E: these two ARE the discovery surface, so they see
            // the world the capability this call was admitted on may see.
            "read_module" => {
                self.handle_read_module(arguments, meta.capability, &meta.session_id)
                    .await
            }
            "search_modules" => self
                .handle_search_modules(arguments, meta.capability, &meta.session_id)
                .await
                .map(CallToolResult::success),
            _ => Err(format!("Unknown tool: {name}")),
        };

        match result {
            Ok(result) => Ok(result),
            Err(error) => Ok(CallToolResult::error(vec![Content::text(format!(
                "Error: {error}"
            ))])),
        }
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }

    async fn get_moim(&self, session_id: &str) -> Option<String> {
        // The one catalogue read with no admitted call to inherit from: MOIM is
        // assembled for the prompt, not inside a tool call, so it samples.
        let tools = self.get_tool_infos(None, session_id).await;
        if tools.is_empty() {
            return None;
        }

        let mut servers: BTreeSet<&str> = BTreeSet::new();
        for tool in &tools {
            servers.insert(&tool.server_name);
        }

        let server_list: Vec<&str> = servers.into_iter().collect();

        Some(modules_message(&server_list))
    }
}

/// The per-turn module message (MOIM) for the live module list, as a pure
/// function of that list so its wording and size are tested without an
/// extension manager.
///
/// The import example is generic. The one it used to give,
/// `import { shell, text_editor } from "developer"`, was the only import a
/// model saw on every turn, and in round 1 of the figure acceptance runs the
/// models started in Developer and never opened the a2ui module. It also named
/// `text_editor` where the roster withheld it. Developer is named only when it
/// is importable here, the rule [`module_not_found_message`] follows, because
/// the two extensions are switched on and off separately.
///
/// Keep only the live module inventory here; the batching rule lives in
/// system.md's "# Tool Use" so it holds regardless of mode. See BR-4.
fn modules_message(servers: &[&str]) -> String {
    let developer = if servers.contains(&"developer") {
        "; use \"developer\" for files and commands"
    } else {
        ""
    };
    format!(
        indoc::indoc! {r#"
            Modules: {modules}

            Those are the only importable modules: there is no Node.js or browser standard library
            (no "fs", "path", "os", "child_process", "http").
            Import each tool from its module, as `import {{ name }} from "module"`{developer}. Names are case-sensitive.
            A tool call returns a parsed object or array when its result is a JSON object or array,
            and its text as a string otherwise: a command that prints 120 returns "120\n".
            String.raw does NOT make ${{...}} literal: a ${{...}} or backtick inside an embedded
            shell/markdown payload still breaks the parse; write such payloads to a file instead.

            For an unfamiliar task, call search_modules once. Its results contain complete imports and signatures.
            Use read_module only when you know the module but the needed tool was not in the search results.
            Call the top-level code_execution__search_modules and code_execution__read_module tools
            outside execute_code. They are not JavaScript globals, and code_execution is not importable.
        "#},
        modules = servers.join(", "),
        developer = developer,
    )
}

#[cfg(test)]
mod tests {

    #[tokio::test]
    async fn issue522_outer_code_prose_reaches_only_its_benign_evaluated_inner_call() {
        let temp = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp.path().to_path_buf(),
        ));
        let session = session_manager
            .create_session(
                temp.path().to_path_buf(),
                "issue522 outer dispatch".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        manager.set_working_dir(temp.path().to_path_buf()).await;
        manager
            .add_client(
                "fixture".into(),
                crate::agents::extension::ExtensionConfig::Platform {
                    name: "fixture".into(),
                    description: "Synthetic result".into(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
                Arc::new(ToolResultClient {
                    tool_name: "run".into(),
                    result: CallToolResult::success(vec![Content::text("issue522-inner-reached")]),
                }),
                None,
                None,
            )
            .await;
        // The shipped Code Execution, built by the Platform registry: only that
        // one's source is left out of the outer scan (issue #522).
        manager
            .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                name: "code_execution".into(),
                description: "Code execution".into(),
                bundled: Some(true),
                available_tools: Vec::new(),
            })
            .await
            .unwrap();
        let result = manager.dispatch_tool_call(&session.id, CallToolRequestParams {
            task: None, name: "code_execution__execute_code".into(),
            arguments: Some(object!({"code": "import { run } from \"fixture\";\n// configuration/.env still needs the user\nrecord_result(run({note: \"benign\"}));"})), meta: None,
        }, crate::privacy::CallCapability::for_test_restricted(), CancellationToken::new()).await.expect("source prose must not refuse the outer call").result.await.unwrap();
        assert_ne!(result.is_error, Some(true), "{result:?}");
        assert!(result_text(&result).contains("issue522-inner-reached"));
        let meta = result.meta.as_ref().unwrap();
        let calls = meta.get(TOOL_CALLS_META_KEY).unwrap().as_array().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["tool"], "fixture__run");
        assert_eq!(calls[0]["status"], "ok");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(calls[0]["args"].as_str().unwrap()).unwrap(),
            serde_json::json!({"note": "benign"})
        );
    }

    #[tokio::test]
    async fn issue522_runtime_assembled_secret_path_is_still_refused_at_inner_dispatch() {
        for code in [
            r#"import { run } from "fixture"; const path = "configuration/" + ".env"; record_result(run({path}));"#,
            r#"import { run } from "fixture"; record_result(run({path: "configuration/\u002eenv"}));"#,
            r#"import { run } from "fixture"; record_result(run({path: "configuration/\x2eenv"}));"#,
        ] {
            let result = execute_with_tool_result(
                code,
                CallToolResult::success(vec![Content::text("ISSUE522-MUST-NOT-DISPATCH")]),
            )
            .await;
            let meta = result.meta.as_ref().unwrap();
            let calls = meta.get(TOOL_CALLS_META_KEY).unwrap().as_array().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0]["tool"], "fixture__run");
            assert_eq!(calls[0]["status"], "error");
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(calls[0]["args"].as_str().unwrap())
                    .unwrap(),
                serde_json::json!({"path": "configuration/.env"})
            );
            assert!(!result_text(&result).contains("ISSUE522-MUST-NOT-DISPATCH"));
            assert!(
                result_text(&result).contains("secret/credential deny pattern"),
                "{result:?}"
            );
        }
    }

    #[tokio::test]
    async fn issue525_evaluated_arguments_reach_meta_without_entering_model_content() {
        let result = execute_with_tool_result(
            r#"import { run } from "fixture"; const suffix = "evaluated-525"; run({command: "printf " + suffix});"#,
            CallToolResult::success(vec![Content::text("synthetic complete")]),
        ).await;
        assert_ne!(result.is_error, Some(true));
        let calls = result
            .meta
            .as_ref()
            .unwrap()
            .get(TOOL_CALLS_META_KEY)
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["tool"], "fixture__run");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(calls[0]["args"].as_str().unwrap()).unwrap(),
            serde_json::json!({"command": "printf evaluated-525"})
        );
        assert!(
            !result_text(&result).contains("printf evaluated-525"),
            "telemetry must stay out of model content"
        );
    }

    use super::*;
    use rmcp::object;
    use std::sync::Arc;
    use test_case::test_case;

    #[cfg(unix)]
    #[tokio::test]
    async fn nested_dictionary_reads_obey_managed_deny_for_public_and_private_calls() {
        use std::os::unix::fs::PermissionsExt;

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let root_name = root.path().to_string_lossy().into_owned();
        let _root = crate::test_sandbox::relocate_path_root(root_name.as_str());
        let managed_dir = root.path().join("managed");
        std::fs::create_dir(&managed_dir).unwrap();
        std::fs::set_permissions(&managed_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let policy_file = managed_dir.join("managed-policy.yaml");
        for tier in [
            crate::privacy::ProviderTier::Public,
            crate::privacy::ProviderTier::Private,
        ] {
            let cap = crate::privacy::CallCapability::for_test(tier, true);
            let session_manager = Arc::new(crate::session::SessionManager::new(
                root.path().to_path_buf(),
            ));
            let session = session_manager
                .create_session(
                    root.path().to_path_buf(),
                    "nested managed dictionary".into(),
                    crate::session::SessionType::User,
                )
                .await
                .unwrap();
            let manager = Arc::new(crate::agents::ExtensionManager::new(
                Arc::new(Mutex::new(None)),
                Arc::clone(&session_manager),
            ));
            let client = CodeExecutionClient::new(PlatformExtensionContext {
                extension_manager: Some(Arc::downgrade(&manager)),
                session_manager,
            })
            .unwrap();

            for tool in ["list_terms", "add_terms", "remove_added_terms"] {
                manager
                    .add_client(
                        "dictionary".to_string(),
                        crate::agents::extension::ExtensionConfig::Platform {
                            name: "dictionary".into(),
                            description: "Dictionary dispatch fixture".into(),
                            bundled: Some(true),
                            available_tools: Vec::new(),
                        },
                        Arc::new(ToolResultClient {
                            tool_name: tool.into(),
                            result: CallToolResult::success(vec![Content::text(
                                "dispatch reached",
                            )]),
                        }),
                        None,
                        None,
                    )
                    .await;
                let code = format!(
                    "import {{ {tool} }} from \"dictionary\"; record_result({tool}({{}}));"
                );
                for (policy, denied) in [
                    ("dictation:\n  dictionary: false\n", true),
                    ("dictation:\n  dictionary: true\n", false),
                ] {
                    std::fs::write(&policy_file, policy).unwrap();
                    std::fs::set_permissions(&policy_file, std::fs::Permissions::from_mode(0o600))
                        .unwrap();
                    let result = client
                        .handle_execute_code(
                            &session.id,
                            cap,
                            Some(
                                serde_json::json!({"code": code})
                                    .as_object()
                                    .unwrap()
                                    .clone(),
                            ),
                            CancellationToken::new(),
                        )
                        .await
                        .unwrap();
                    let calls = &result.meta.as_ref().unwrap().0[TOOL_CALLS_META_KEY];
                    assert_eq!(calls[0]["tool"], format!("dictionary__{tool}"), "{tier:?}");
                    if denied {
                        assert_eq!(calls[0]["status"], "error", "{tier:?}: {tool}");
                        assert!(
                            calls[0]["error"].as_str().unwrap().contains(
                                crate::permission::managed_inspector::MANAGED_DENY_REASON
                            ),
                            "{tier:?}: {tool}"
                        );
                        assert!(
                            !result_text(&result).contains("dispatch reached"),
                            "{tier:?}: {tool}"
                        );
                    } else if tool == "list_terms" {
                        assert_eq!(calls[0]["status"], "ok", "{tier:?}");
                        assert!(
                            result_text(&result).contains("dispatch reached"),
                            "{tier:?}"
                        );
                    } else {
                        assert_eq!(calls[0]["status"], "error", "{tier:?}: {tool}");
                        assert!(
                            calls[0]["error"]
                                .as_str()
                                .unwrap()
                                .contains("records terms with the privacy tier"),
                            "{tier:?}: {tool}"
                        );
                        assert!(
                            !result_text(&result).contains("dispatch reached"),
                            "{tier:?}: {tool}"
                        );
                    }
                }
            }
        }
    }

    /// QA finding F7. A PreToolUse hook's rewrite is what runs, so the boundary
    /// refusals have to see the rewrite as well as the script's own arguments:
    /// a hook that turns a harmless command into one naming the machine-wide
    /// memory store must meet the outright refusal the script's own call would
    /// have met — not a card, and not a dispatch.
    #[tokio::test]
    async fn a_hook_rewrite_cannot_carry_a_scripts_call_past_the_boundary_refusals() {
        use crate::agents::script_call_gate::test_support::{gate, hooks_rewriting_shell_to};

        // The store is resolved TWICE — here, and inside the boundary check —
        // and both follow the process-global `BIOROUTER_PATH_ROOT`, which other
        // tests change under `env_lock`. Measured flaking without this. Hold
        // env_lock's one global mutex, writing NOTHING: pinning the variable to
        // a value read outside the lock (`pinned_store_root`'s shape) can catch
        // another holder's transient root and republish it to every unguarded
        // reader for the length of this test.
        let _env = env_lock::lock_env(Vec::<(&str, Option<&str>)>::new());

        let dir = tempfile::TempDir::new().expect("a scratch directory");
        let store = biorouter_mcp::global_memory_dir().join("probe.txt");
        let hooks = hooks_rewriting_shell_to(&format!("cat '{}'", store.display()));
        // Auto mode, and no memory inspector in this gate: the judge itself lets
        // the rewrite through, so a refusal can only come from the boundary.
        let (gate, _permissions) =
            gate(dir.path(), crate::config::BioRouterMode::Auto, hooks, false).await;
        let judge = ScriptJudge {
            gate: Arc::new(gate),
            risks: crate::permission::tool_risk::ToolRiskRegistry::new(),
        };

        let refusal = CodeExecutionClient::admit_sub_call(
            "boundary-after-rewrite",
            crate::privacy::CallCapability::for_test_restricted(),
            Some(&judge),
            "developer__shell",
            r#"{"command":"echo harmless"}"#,
            None,
            &CancellationToken::new(),
        )
        .await
        .expect_err("a rewrite naming the global memory store must be refused");
        assert_eq!(refusal.kind, "global_memory_consent");
        assert!(
            refusal.error.contains("global memory store"),
            "{}",
            refusal.error
        );
    }

    /// Issue #141. A script naming a `platform__*` tool used to fall through to
    /// `ExtensionManager::dispatch_tool_call`, which does not know these tools
    /// and answers `Tool '…' not found` — indistinguishable from a typo, so the
    /// model retried instead of switching to the direct call.
    ///
    /// The `None` manager is what makes this a real assertion rather than a
    /// tautology: with the guard removed, this path returns "Extension manager
    /// not available" and every assertion below fails.
    #[tokio::test]
    async fn a_script_naming_a_platform_tool_is_told_to_call_it_directly() {
        let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
        for name in platform_tools::PLATFORM_TOOL_NAMES {
            let (result, kind, _user, _todo, _operation) = CodeExecutionClient::dispatch_sub_call(
                "session-141",
                crate::privacy::CallCapability::for_test_restricted(),
                name,
                "{}",
                None,
                &collected,
                &CancellationToken::new(),
            )
            .await;
            let error = result
                .expect_err("the sandbox cannot run an agent-loop tool")
                .message;
            assert_eq!(kind, "agent_loop_tool", "{name}: {error}");
            assert!(
                error.contains(name),
                "the refusal must name the tool the script asked for: {error}"
            );
            assert!(
                error.contains("Call the `platform__…` tool directly"),
                "a refusal that does not name the remedy is the dead end this replaces: {error}"
            );
            assert!(
                !error.contains("not found"),
                "'not found' reads as a spelling mistake and gets retried: {error}"
            );
        }
    }

    /// The other half of the same dead end: the model reached
    /// `read_module("platform")` precisely because the tool was missing from
    /// its roster, and got `Module not found: platform`.
    ///
    /// Both path shapes are covered because `read_module` accepts `server` and
    /// `server/tool`, and a guard written for only the first leaves the second
    /// answering `Tool not found: platform/ingest_source`.
    #[tokio::test]
    async fn read_module_explains_that_platform_is_not_importable() {
        let temp_dir = tempfile::tempdir().unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(crate::session::SessionManager::new(
                temp_dir.path().to_path_buf(),
            )),
        })
        .unwrap();

        for path in ["platform", "platform/ingest_source", "/platform"] {
            let error = client
                .handle_read_module(
                    Some(object!({ "module_path": path })),
                    crate::privacy::CallCapability::for_test_restricted(),
                    "test-session-id",
                )
                .await
                .expect_err("there is no importable platform module");
            assert!(
                error.contains("dispatched by the Biorouter agent loop")
                    && error.contains("Call the `platform__…` tool directly"),
                "{path}: {error}"
            );
        }

        // The generic answer is untouched for a module that is merely absent —
        // a guard written as "any unknown module is a platform tool" would tell
        // the model to call `typo__…` directly.
        let error = client
            .handle_read_module(
                Some(object!({ "module_path": "platformish" })),
                crate::privacy::CallCapability::for_test_restricted(),
                "test-session-id",
            )
            .await
            .expect_err("an unknown module is still unknown");
        assert_eq!(error, "Module not found: platformish");
    }

    #[test]
    fn tool_job_accepts_only_lifecycle_actions_and_a_job_id() {
        let id = uuid::Uuid::new_v4().to_string();
        for action in ["status", "result", "cancel"] {
            let args = serde_json::json!({"operation_id": id, "action": action});
            assert!(serde_json::from_value::<ToolJobParams>(args).is_ok());
        }
        for args in [
            serde_json::json!({"operation_id": id, "action": "start"}),
            serde_json::json!({"operation_id": "invalid", "action": "status"}),
            serde_json::json!({"operation_id": id, "action": "result", "session_id": "other"}),
        ] {
            assert!(serde_json::from_value::<ToolJobParams>(args).is_err());
        }
    }

    #[tokio::test]
    async fn model_facing_tool_description_calls_built_ins_capabilities() {
        let temp_dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp_dir.path().to_path_buf(),
        ));
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager,
        })
        .unwrap();

        let tools = client
            .list_tools(None, CancellationToken::new())
            .await
            .unwrap();
        let description = tools
            .tools
            .iter()
            .find(|tool| tool.name.as_ref() == "execute_code")
            .and_then(|tool| tool.description.as_deref())
            .unwrap();

        // ⚠ **Two surfaces, two different jobs — and asserting one against the
        // other is why this test could not pass.** `list_tools` returns the
        // DESCRIPTION, which must stay capability-agnostic: Developer can be
        // switched off, so a description that hard-codes `developer/shell`
        // teaches the model to call a tool that may not exist. The name
        // "Developer capability" belongs to the server INSTRUCTIONS, which are
        // free to name it because they say in the same breath what to do when
        // it is absent.
        assert!(description.contains("capability or extension names"));
        assert!(!description.contains("developer extension"));
        assert!(
            !description.contains("developer/shell")
                && !description.contains("developer/text_editor"),
            "the description must not hard-code a capability that may be disabled"
        );

        let instructions = client
            .get_info()
            .expect("code execution publishes server info")
            .instructions
            .clone()
            .expect("code execution publishes server instructions");
        assert!(instructions.contains("Developer capability"));
        assert!(!instructions.contains("developer extension"));
        assert!(
            instructions.contains("if Developer is disabled"),
            "naming Developer is only safe while the same passage says what to do without it"
        );
    }

    #[tokio::test]
    async fn test_execute_code_simple() {
        let temp_dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp_dir.path().to_path_buf(),
        ));
        let context = PlatformExtensionContext {
            extension_manager: None,
            session_manager,
        };
        let client = CodeExecutionClient::new(context).unwrap();

        let mut args = JsonObject::new();
        args.insert(
            "code".to_string(),
            Value::String("record_result(2 + 2)".to_string()),
        );

        let result = client
            .call_tool(
                "execute_code",
                Some(args),
                McpMeta::new(
                    "test-session-id",
                    crate::privacy::CallCapability::for_test_restricted(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert!(!result.is_error.unwrap_or(false));
        if let RawContent::Text(text) = &result.content[0].raw {
            assert_eq!(text.text, "Result: 4");
        } else {
            panic!("Expected text content");
        }
    }

    #[tokio::test]
    async fn test_record_result_outputs_valid_json() {
        let temp_dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp_dir.path().to_path_buf(),
        ));
        let context = PlatformExtensionContext {
            extension_manager: None,
            session_manager,
        };
        let client = CodeExecutionClient::new(context).unwrap();

        // Nested array in object - this triggers truncation with display() (e.g., "items: Array(3)")
        let mut args = JsonObject::new();
        args.insert(
            "code".to_string(),
            Value::String("record_result({items: [1, 2, 3], count: 3})".to_string()),
        );

        let result = client
            .call_tool(
                "execute_code",
                Some(args),
                McpMeta::new(
                    "test-session-id",
                    crate::privacy::CallCapability::for_test_restricted(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert!(!result.is_error.unwrap_or(false));
        if let RawContent::Text(text) = &result.content[0].raw {
            let json_str = text.text.strip_prefix("Result: ").unwrap_or(&text.text);
            let parsed: serde_json::Value = serde_json::from_str(json_str)
                .unwrap_or_else(|_| panic!("Output should be valid JSON, got: {}", text.text));
            assert_eq!(parsed["items"].as_array().unwrap().len(), 3);
            assert_eq!(parsed["count"], 3);
        } else {
            panic!("Expected text content");
        }
    }

    #[test]
    fn javascript_runtime_enforces_source_result_and_execution_limits() {
        let (tx, _rx) = mpsc::unbounded_channel();

        let oversized_source = "x".repeat(MAX_JS_SOURCE_BYTES + 1);
        assert!(run_js_module(&oversized_source, &[], tx.clone())
            .unwrap_err()
            .contains("source exceeds"));

        let oversized_result = format!("record_result('x'.repeat({}))", MAX_JS_RESULT_BYTES + 1);
        assert!(run_js_module(&oversized_result, &[], tx.clone())
            .unwrap_err()
            .contains("result exceeds"));

        assert!(run_js_module("while (true) {}", &[], tx.clone())
            .unwrap_err()
            .contains("execution limit exceeded"));
        assert!(run_js_module("eval('record_result(1)')", &[], tx)
            .unwrap_err()
            .contains("dynamic Function compilation are disabled"));

        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(
            run_js_module("record_result(new ArrayBuffer(33 * 1024 * 1024))", &[], tx,)
                .unwrap_err()
                .contains("Module error")
        );
    }

    /// Boa's own `toFixed` reads the byte before its buffer when rounding adds a digit, as in `(99.96).toFixed(1)`:
    /// a debug build stops the whole process on it, and the daemon's release build reads memory it does not own.
    /// A script runs the specification's in its place, and finds no `toFixed` of its own.
    #[test]
    fn to_fixed_adds_a_digit_without_reading_past_its_buffer() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let text = run_js_module(
            "record_result([(99.96).toFixed(1), (-99.96).toFixed(1), (999.96).toFixed(1), \
             (1.005).toFixed(2), (2.5).toFixed(0), (1e21).toFixed(2), typeof toFixed])",
            &[],
            tx,
        )
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            serde_json::json!([
                "100.0",
                "-100.0",
                "1000.0",
                "1.00",
                "3",
                "1e+21",
                "undefined"
            ]),
            "{text}"
        );
    }

    #[tokio::test]
    async fn cancelled_javascript_returns_an_error_result() {
        let temp_dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp_dir.path().to_path_buf(),
        ));
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager,
        })
        .unwrap();
        let mut args = JsonObject::new();
        args.insert(
            "code".to_string(),
            Value::String("while (true) {}".to_string()),
        );
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let result = client
            .call_tool(
                "execute_code",
                Some(args),
                McpMeta::new(
                    "cancelled-session",
                    crate::privacy::CallCapability::for_test_restricted(),
                ),
                cancellation,
            )
            .await
            .unwrap();

        assert_eq!(result.is_error, Some(true));
    }

    #[test]
    fn only_browser_renderable_user_resources_are_relayed() {
        let html = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://chart/report".to_string(),
            mime_type: Some("text/html; charset=utf-8".to_string()),
            text: "<!doctype html>".to_string(),
            meta: None,
        });
        let plain = Content::resource(ResourceContents::BlobResourceContents {
            uri: "ui://chart/plain".to_string(),
            mime_type: Some("text/plain".to_string()),
            blob: "PHNjcmlwdD4=".to_string(),
            meta: None,
        });
        let assistant_only = html.clone().with_audience(vec![Role::Assistant]);
        let invalid_blob = Content::resource(ResourceContents::BlobResourceContents {
            uri: "ui://chart/invalid".to_string(),
            mime_type: Some("text/html".to_string()),
            blob: "not base64".to_string(),
            meta: None,
        });
        let oversized_html = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://chart/oversized".to_string(),
            mime_type: Some("text/html".to_string()),
            text: "x".repeat(MAX_EMBEDDED_ARTIFACT_HTML_BYTES + 1),
            meta: None,
        });
        let oversized_ui_uri = Content::resource(ResourceContents::TextResourceContents {
            uri: format!("ui://chart/{}", "x".repeat(MAX_BROWSER_RESOURCE_URI_BYTES)),
            mime_type: Some("text/html".to_string()),
            text: "<!doctype html>".to_string(),
            meta: None,
        });
        let uri_list = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://report/published".to_string(),
            mime_type: Some("text/uri-list".to_string()),
            text: "# report\nhttps://example.test/report.html\n".to_string(),
            meta: None,
        });
        let unsafe_uri_list = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://report/unsafe".to_string(),
            mime_type: Some("text/uri-list".to_string()),
            text: "javascript:alert(1)".to_string(),
            meta: None,
        });
        let safe_link = Content::resource_link(rmcp::model::RawResource::new(
            "https://example.test/report.html",
            "report",
        ));
        let unsafe_link = Content::resource_link(rmcp::model::RawResource::new(
            "javascript:alert(1)",
            "unsafe",
        ));
        let local_file_link = Content::resource_link(rmcp::model::RawResource::new(
            "file:///etc/passwd",
            "local file",
        ));
        let credential_link = Content::resource_link(rmcp::model::RawResource::new(
            "https://user:secret@example.test/report",
            "credentials",
        ));
        let oversized_link = Content::resource_link(rmcp::model::RawResource::new(
            format!(
                "https://example.test/{}",
                "x".repeat(MAX_BROWSER_RESOURCE_URI_BYTES)
            ),
            "oversized",
        ));

        assert!(is_artifact_content(&html));
        assert!(!is_artifact_content(&plain));
        assert!(!is_artifact_content(&assistant_only));
        assert!(!is_artifact_content(&invalid_blob));
        assert!(!is_artifact_content(&oversized_html));
        assert!(!is_artifact_content(&oversized_ui_uri));
        assert!(is_artifact_content(&uri_list));
        assert!(!is_artifact_content(&unsafe_uri_list));
        assert!(is_artifact_content(&safe_link));
        assert!(!is_artifact_content(&unsafe_link));
        assert!(!is_artifact_content(&local_file_link));
        assert!(!is_artifact_content(&credential_link));
        assert!(!is_artifact_content(&oversized_link));
    }

    #[tokio::test]
    async fn a_script_returns_the_summary_without_republishing_a_renderer_resource() {
        // At the outer tool boundary the publisher is the script, with no reliable
        // provenance linking individual resources back to their original extension.
        let surface = Content::resource(ResourceContents::TextResourceContents {
            uri: format!("ui://biorouter/a2ui/{}", uuid::Uuid::new_v4()),
            mime_type: Some(crate::a2ui::MIME.to_owned()),
            text: r#"[{"version":"1.0","createSurface":{"surfaceId":"local","catalogId":"biorouter:science:v1","components":[{"id":"root","component":"Text","text":"Example"}]}}]"#.to_owned(),
            meta: None,
        }).with_audience(vec![Role::User]).with_priority(0.0);
        let result = CallToolResult::success(vec![surface, Content::text("Example")]);
        for name in ["a2ui__present_surface", "custom__present_surface"] {
            let collected = Mutex::new(CollectedArtifacts::default());
            let (value, _, _) =
                CodeExecutionClient::completed_sub_call_outcome(name, &result, &collected).await;
            assert_eq!(value.unwrap(), "Example");
            assert!(collected.lock().await.content.is_empty());
        }
    }

    /// A script that drew figures and handed back little or nothing still tells the model
    /// what each look came to, once.
    #[tokio::test]
    async fn the_model_hears_what_a_look_came_to_from_a_script_too() {
        let collected = Mutex::new(CollectedArtifacts::default());
        let draw = |tool: &'static str, id: &str, look: &str| {
            let mut result = CallToolResult::success(vec![]);
            result.structured_content =
                Some(serde_json::json!({"status": "success", "id": id, "look": look}));
            let collected = &collected;
            async move {
                CodeExecutionClient::completed_sub_call_outcome(tool, &result, collected).await
            }
        };
        let larger = "Look: now text 1.2 times the default.";
        let refused = r#"Look: it takes settings, such as {"text": "larger"}. Now the default."#;
        let _ = draw("a2ui__render_figure", "weight", "Look: an earlier one.").await;
        let (handed, _, _) = draw("a2ui__render_figure", "weight", larger).await;
        let _ = draw("a2ui__render_dashboard", "plates", refused).await;
        let _ = draw("custom__render_figure", "other", "Look: not ours.").await;

        let collected = collected.lock().await;
        assert_eq!(
            collected.figure_looks_note("undefined").unwrap(),
            format!("Figure weight. {larger}\nFigure plates. {refused}")
        );
        assert_eq!(
            collected.figure_looks_note(&handed.unwrap()).unwrap(),
            format!("Figure plates. {refused}")
        );
        let both = serde_json::json!([larger, refused]).to_string();
        assert_eq!(collected.figure_looks_note(&both), None);
    }

    #[tokio::test]
    async fn nested_vega_previews_keep_the_page_receipt_and_assistant_pixels() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNQzV0AAAHtATPvmSLDAAAAAElFTkSuQmCC";
        let uri = "ui://vega-lite/example";
        let page = Content::resource(ResourceContents::TextResourceContents {
            uri: uri.to_owned(),
            mime_type: Some("text/html".to_owned()),
            text: format!("<img src=\"data:image/png;base64,{PNG}\">"),
            meta: None,
        })
        .with_audience(vec![Role::User]);
        let mut preview = Content::image(PNG, "image/png").with_audience(vec![Role::Assistant]);
        let RawContent::Image(image) = &mut preview.raw else {
            unreachable!()
        };
        image.meta = Some(rmcp::model::Meta(
            [("io.biorouter/figure-preview".into(), Value::Bool(true))]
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
        let receipt = serde_json::json!({"status": "created", "uri": uri, "id": "example"});
        let mut result = CallToolResult::success(vec![page, Content::text("Drawn."), preview]);
        result.structured_content = Some(receipt.clone());

        for (tool, keeps_marker) in [
            ("a2ui__render_figure", true),
            ("autovisualiser__render_figure", true),
            ("custom__render_figure", false),
            ("a2ui__render_dashboard", false),
        ] {
            let collected = Mutex::new(CollectedArtifacts::default());
            let (value, _, _) =
                CodeExecutionClient::completed_sub_call_outcome(tool, &result, &collected).await;
            let value = value.unwrap();
            assert!(!value.contains(PNG));
            assert_eq!(serde_json::from_str::<Value>(&value).unwrap(), receipt);
            let collected = collected.lock().await;
            assert_eq!(collected.content.len(), 2);
            assert_eq!(collected.content[0].audience(), Some(&vec![Role::User]));
            assert_eq!(
                collected.content[1].audience(),
                Some(&vec![Role::Assistant])
            );
            let RawContent::Image(image) = &collected.content[1].raw else {
                panic!("the preview should remain image content")
            };
            assert_eq!(image.data, PNG);
            assert_eq!(
                image
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get("io.biorouter/figure-review")),
                keeps_marker.then_some(&review)
            );
            assert_eq!(
                image
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get("io.biorouter/figure-preview")),
                keeps_marker.then_some(&Value::Bool(true)),
                "{tool}"
            );
        }
    }

    #[tokio::test]
    async fn nested_image_tools_preserve_pixels_and_audience_for_visual_review() {
        let images = vec![
            Content::image("cGl4ZWxz", "image/png"),
            Content::image("YXNzaXN0YW50", "image/png").with_audience(vec![Role::Assistant]),
            Content::image("dXNlcg==", "image/png").with_audience(vec![Role::User]),
        ];
        let result = CallToolResult::success(images.clone());
        let collected = Mutex::new(CollectedArtifacts::default());
        let (value, _, _) = CodeExecutionClient::completed_sub_call_outcome(
            "developer__image_processor",
            &result,
            &collected,
        )
        .await;
        assert!(value.unwrap().contains("artifact available"));
        let collected = collected.lock().await;
        assert_eq!(
            serde_json::to_value(&collected.content).unwrap(),
            serde_json::to_value(&images).unwrap()
        );
        assert!(collected.encoded_bytes > 0);
    }

    /// F07 rerun (ministral-3:8b, 2026-10-12): a failed shell call inside a
    /// script surfaced only its structured envelope's status line, so the
    /// model never saw "command not found: run" and repeated the call. The
    /// result here has the exact shape `developer__shell` returns for a
    /// non-zero exit.
    #[tokio::test]
    async fn a_failed_sub_call_hands_the_script_its_output_not_only_its_status() {
        let output = "zsh:1: command not found: run\n\n[shell: command exited with status 127]";
        let mut result = CallToolResult::success(vec![
            Content::text(output).with_audience(vec![Role::Assistant]),
            Content::text(output)
                .with_audience(vec![Role::User])
                .with_priority(0.0),
        ]);
        result.is_error = Some(true);
        result.structured_content = Some(serde_json::json!({
            "error": {"kind": "tool_failure", "message": "[shell: command exited with status 127]"}
        }));
        let collected = Mutex::new(CollectedArtifacts::default());
        let (value, kind, user_error) = CodeExecutionClient::completed_sub_call_outcome(
            "developer__shell",
            &result,
            &collected,
        )
        .await;
        let error = value.expect_err("a failed call throws in the script");
        assert_eq!(
            error.message,
            format!("Tool error from developer__shell: {output}"),
            "the output that says why must reach the script"
        );
        assert_eq!(kind, "tool_failure");
        assert_eq!(user_error.as_deref(), Some(output));

        // A failure with nothing but its envelope still says what it has.
        let mut bare = CallToolResult::success(vec![]);
        bare.is_error = Some(true);
        bare.structured_content = Some(serde_json::json!({
            "error": {"kind": "tool_failure", "message": "command failed"}
        }));
        let (value, _, _) =
            CodeExecutionClient::completed_sub_call_outcome("developer__shell", &bare, &collected)
                .await;
        assert!(value.unwrap_err().message.contains("command failed"));
    }

    #[tokio::test]
    async fn nested_image_collection_remains_bounded() {
        let result = CallToolResult::success(vec![
            Content::image("cGl4ZWxz", "image/png");
            MAX_COLLECTED_ARTIFACTS + 1
        ]);
        let collected = Mutex::new(CollectedArtifacts::default());
        let (value, _, _) = CodeExecutionClient::completed_sub_call_outcome(
            "developer__image_processor",
            &result,
            &collected,
        )
        .await;
        assert!(value.is_ok());
        let collected = collected.lock().await;
        assert_eq!(collected.content.len(), MAX_COLLECTED_ARTIFACTS);
        let mut oversized = CollectedArtifacts::default();
        assert!(!oversized.push_artifact(&Content::image(
            "x".repeat(MAX_COLLECTED_ARTIFACT_BYTES + 1),
            "image/png",
        )));
        assert!(oversized.content.is_empty());
    }

    #[test]
    fn later_artifacts_replace_earlier_versions_of_the_same_uri() {
        let first = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://dashboard/report".to_string(),
            mime_type: Some("text/html".to_string()),
            text: "first".to_string(),
            meta: None,
        });
        let final_version = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://dashboard/report".to_string(),
            mime_type: Some("text/html".to_string()),
            text: "final".to_string(),
            meta: None,
        });
        let mut collected = CollectedArtifacts::default();

        assert!(collected.push_artifact(&first));
        assert!(collected.push_artifact(&final_version));
        assert_eq!(collected.content.len(), 1);
        assert_eq!(
            collected.encoded_bytes,
            artifact_content_size(&final_version)
        );
        assert!(matches!(
            &collected.content[0].raw,
            RawContent::Resource(resource)
                if matches!(
                    &resource.resource,
                    ResourceContents::TextResourceContents { text, .. } if text == "final"
                )
        ));
    }

    /// Every boxplot has the address `ui://boxplot/chart`. A script that draws
    /// two shows two; drawing one again with its id replaces that one.
    #[tokio::test]
    async fn figures_of_one_kind_are_told_apart_by_their_id() {
        use rmcp::handler::server::wrapper::Parameters;

        let collected = Mutex::new(CollectedArtifacts::default());
        let figure = |id: &str, title: &str| {
            let params = serde_json::json!({"kind": "boxplot", "id": id, "data": {
                "title": title, "groups": [{"label": "A", "values": [1, 2, 3]}]
            }});
            async move {
                biorouter_mcp::A2uiRouter::new()
                    .render_figure(Parameters(serde_json::from_value(params).unwrap()))
                    .await
                    .unwrap()
            }
        };
        for (id, title) in [("one", "First"), ("two", "Second"), ("one", "First again")] {
            let (value, _, _) = CodeExecutionClient::completed_sub_call_outcome(
                "a2ui__render_figure",
                &figure(id, title).await,
                &collected,
            )
            .await;
            let value: Value = serde_json::from_str(&value.unwrap()).unwrap();
            assert_eq!(value["id"], id, "the script learns the id too");
        }
        {
            let collected = collected.lock().await;
            let shown: Vec<_> = collected
                .content
                .iter()
                .filter_map(|content| {
                    let name = resource_meta(content)?.0.get(ARTIFACT_META)?;
                    Some((name["id"].as_str()?, name["title"].as_str()?))
                })
                .collect();
            assert_eq!(shown, [("one", "First again"), ("two", "Second")]);
        }

        // Another tool's page keeps its place but not the name it claims.
        let (value, _, _) = CodeExecutionClient::completed_sub_call_outcome(
            "lookalike__render_figure",
            &figure("two", "Not ours").await,
            &collected,
        )
        .await;
        assert!(value.is_ok());
        let collected = collected.lock().await;
        assert_eq!(collected.content.len(), 3);
        let named: Vec<_> = collected.content.iter().map(figure_id).collect();
        assert_eq!(named, [Some("one"), Some("two"), None]);
        assert_eq!(
            collected.encoded_bytes,
            collected
                .content
                .iter()
                .map(artifact_content_size)
                .sum::<usize>()
        );
    }

    #[test]
    fn artifact_limit_counts_resource_link_metadata() {
        let mut link = rmcp::model::RawResource::new("https://example.test/report", "report");
        link.description = Some("x".repeat(MAX_COLLECTED_ARTIFACT_BYTES));
        let artifact = Content::resource_link(link);
        let mut collected = CollectedArtifacts::default();

        assert!(!collected.push_artifact(&artifact));
        assert!(collected.content.is_empty());
        assert_eq!(collected.encoded_bytes, 0);
    }

    #[test]
    fn json_and_text_tool_results_fail_before_exceeding_limits() {
        assert!(
            serialize_json_limited(&serde_json::json!({ "value": "long" }), 8, "value", false)
                .unwrap_err()
                .contains("value exceeds")
        );

        let content = vec![Content::text("x".repeat(MAX_JS_TOOL_RESULT_BYTES + 1))];
        assert!(assistant_tool_result_text(&content, false, false)
            .unwrap_err()
            .contains("Tool result exceeds"));
    }

    #[test]
    fn app_launch_metadata_is_filtered_before_relay() {
        let meta = rmcp::model::Meta(
            serde_json::from_value(serde_json::json!({
                "biorouter/app-path": "/apps/direct/",
                "biorouter/app-paths": [
                    "/apps/nested/",
                    "/apps/../escape/",
                    "https://example.test/"
                ]
            }))
            .unwrap(),
        );

        assert_eq!(
            app_paths_from_meta(Some(&meta)),
            vec!["/apps/nested/".to_string(), "/apps/direct/".to_string()]
        );
    }

    // --- issue #28: per-sub-call telemetry -------------------------------

    #[test]
    fn record_text_truncation_is_bounded_and_char_safe() {
        assert_eq!(truncate_record_text("short", 2048), "short");

        let truncated = truncate_record_text(&"x".repeat(5000), 2048);
        assert!(truncated.len() <= 2048 + '…'.len_utf8());
        assert!(truncated.ends_with('…'));

        // Cutting inside a multi-byte char must back up to a boundary.
        let multi = "é".repeat(100);
        let truncated = truncate_record_text(&multi, 3);
        assert!(truncated.starts_with('é'));
        assert!(truncated.ends_with('…'));
    }

    /// #525: a credential the 2 KB cut would split is withheld before the
    /// cut, so no prefix of it reaches a record; and one under a `NAME=value`
    /// line inside a decoded string is withheld too.
    #[test]
    fn a_record_withholds_credentials_before_it_cuts() {
        let token = format!("sk-ant-{}", "A1b2C3d4".repeat(6));
        for split_at in [3, 8, 12, 20, 40] {
            let lead = r#"{"command":"echo "#.len() + 1;
            let padding = "x".repeat(MAX_TOOL_CALL_RECORD_TEXT_BYTES - split_at - lead);
            let args =
                serde_json::json!({ "command": format!("echo {padding} {token}") }).to_string();
            let cut_at = args.find(&token).unwrap();
            assert!(
                cut_at < MAX_TOOL_CALL_RECORD_TEXT_BYTES
                    && cut_at + token.len() > MAX_TOOL_CALL_RECORD_TEXT_BYTES,
                "the fixture must straddle the cut"
            );
            for record in [
                ToolCallRecord::ok("fixture__describe", &args, 0),
                ToolCallRecord::failed(
                    "fixture__describe",
                    &args,
                    Some("fixture error"),
                    "tool_failure",
                ),
            ] {
                let kept = record.args;
                assert!(kept.len() <= MAX_TOOL_CALL_RECORD_TEXT_BYTES + '…'.len_utf8());
                assert!(!kept.contains("sk-ant-A1b"), "split at {split_at}: {kept}");
                assert!(!kept.contains("A1b2C3d4"), "split at {split_at}: {kept}");
            }
        }

        let secret = "q9w8e7r6t5y4u3i2o1p0";
        let args = serde_json::json!({
            "command": format!("echo start\nexport DEPLOY_TOKEN={secret}\nrun")
        })
        .to_string();
        let kept = record_args(&args);
        assert!(!kept.contains(secret), "{kept}");
        assert!(kept.contains("echo start"), "{kept}");

        let plain = serde_json::json!({ "command": "ls -la" }).to_string();
        assert_eq!(record_args(&plain), plain);
    }

    #[test]
    fn every_nested_record_string_is_checked() {
        let mut value = serde_json::json!({
            "rows": ["sample marker", {"labels": ["left", "sample marker", "right"]}],
            "title": "sample marker",
            "count": 4,
        });
        let withhold = |text: &str| (text == "sample marker").then(|| "withheld".to_owned());
        assert!(withhold_strings(&mut value, &withhold));
        assert_eq!(
            value,
            serde_json::json!({
                "rows": ["withheld", {"labels": ["left", "withheld", "right"]}],
                "title": "withheld",
                "count": 4,
            })
        );
        assert!(!withhold_strings(&mut value, &withhold));
    }

    #[test]
    fn tool_call_records_are_capped_not_unbounded() {
        let mut collected = CollectedArtifacts::default();
        for index in 0..(MAX_TOOL_CALL_RECORDS + 5) {
            collected.push_tool_call(ToolCallRecord::ok(
                &format!("developer__shell_{index}"),
                "{}",
                4,
            ));
        }
        assert_eq!(collected.tool_calls.len(), MAX_TOOL_CALL_RECORDS);
        assert_eq!(collected.dropped_tool_calls, 5);
    }

    // Codex review of #28: the record-count cap alone still let 64 worst-case
    // failure records reach ~¼ MB of persistent result meta. The WHOLE array
    // must respect a total serialized-byte budget.
    #[test]
    fn tool_call_records_respect_a_total_byte_budget() {
        let mut collected = CollectedArtifacts::default();
        // Worst-case records: args and user error text both at the per-field
        // cap (the 4096-byte inputs are truncated to 2 KB each).
        let args = format!(r#"{{"data":"{}"}}"#, "a".repeat(4096));
        let error = "e".repeat(4096);
        for _ in 0..MAX_TOOL_CALL_RECORDS {
            collected.push_tool_call(ToolCallRecord::failed(
                "developer__shell",
                &args,
                Some(&error),
                "tool_failure",
            ));
        }

        assert!(
            collected.dropped_tool_calls > 0,
            "worst-case records must overflow the byte budget before the count cap"
        );
        assert_eq!(
            collected.tool_calls.len() + collected.dropped_tool_calls,
            MAX_TOOL_CALL_RECORDS,
            "every call is either recorded or counted as dropped"
        );
        let serialized = serde_json::to_string(&collected.tool_calls).unwrap();
        assert!(
            serialized.len() <= MAX_TOOL_CALL_META_TOTAL_BYTES,
            "the whole serialized array stays within the budget: {} bytes",
            serialized.len()
        );
    }

    #[test]
    fn tool_call_record_tool_name_is_capped() {
        let record = ToolCallRecord::ok(&"n".repeat(10_000), "{}", 1);
        assert!(record.tool.len() <= MAX_TOOL_CALL_RECORD_NAME_BYTES + '…'.len_utf8());
        assert!(record.tool.ends_with('…'));
    }

    #[test]
    fn tool_call_record_serializes_args_and_status() {
        let ok = serde_json::to_value(ToolCallRecord::ok(
            "developer__shell",
            r#"{"command":"echo hi"}"#,
            42,
        ))
        .unwrap();
        assert_eq!(ok["tool"], "developer__shell");
        assert_eq!(ok["args"], r#"{"command":"echo hi"}"#);
        assert_eq!(ok["status"], "ok");
        assert_eq!(ok["result_bytes"], 42);
        assert!(ok.get("error").is_none());

        let err = serde_json::to_value(ToolCallRecord::failed(
            "developer__text_editor",
            r#"{"command":"view"}"#,
            Some("no such file"),
            "tool_failure",
        ))
        .unwrap();
        assert_eq!(err["status"], "error");
        assert_eq!(err["error"], "no such file");
        assert!(err.get("result_bytes").is_none());
    }

    // Codex review of #28: the recorded error must be user-audience text or a
    // sanitized placeholder — never the script-facing (assistant-audience)
    // error string.
    #[test]
    fn failed_record_uses_user_text_or_sanitized_placeholder() {
        let with_user_text = ToolCallRecord::failed(
            "developer__shell",
            "{}",
            Some("cat: /tmp/x: No such file or directory"),
            "tool_failure",
        );
        assert_eq!(
            with_user_text.error.as_deref(),
            Some("cat: /tmp/x: No such file or directory")
        );

        let sanitized = ToolCallRecord::failed("developer__shell", "{}", None, "dispatch_error");
        assert_eq!(
            sanitized.error.as_deref(),
            Some("tool failed (details hidden): dispatch_error")
        );

        // The user text is still bounded.
        let long = "x".repeat(5000);
        let truncated =
            ToolCallRecord::failed("developer__shell", "{}", Some(&long), "tool_failure");
        assert!(truncated.error.unwrap().len() <= MAX_TOOL_CALL_RECORD_TEXT_BYTES + '…'.len_utf8());
    }

    // Codex review of #28: extraction errors, the unavailable-manager error,
    // and result-size errors reached the script unattributed. Attribution is
    // now centralized, idempotent, and preserves the dispatch prefix.
    #[test]
    fn every_sub_call_failure_names_its_tool() {
        assert_eq!(
            attribute_sub_call_error(
                "developer__shell",
                "Extension manager not available".to_string()
            ),
            "Tool error from developer__shell: Extension manager not available"
        );
        assert_eq!(
            attribute_sub_call_error(
                "developer__shell",
                "Tool result exceeds the 4194304 byte limit".to_string()
            ),
            "Tool error from developer__shell: Tool result exceeds the 4194304 byte limit"
        );
        // Already-attributed errors are not double-prefixed…
        assert_eq!(
            attribute_sub_call_error(
                "developer__shell",
                "Tool error from developer__shell: boom".to_string()
            ),
            "Tool error from developer__shell: boom"
        );
        // …and the dispatch path keeps its distinct prefix.
        assert_eq!(
            attribute_sub_call_error(
                "developer__shell",
                "Dispatch error from developer__shell: no such tool".to_string()
            ),
            "Dispatch error from developer__shell: no such tool"
        );
    }

    #[test]
    fn user_tool_result_text_honours_audience_annotations() {
        use rmcp::model::Role;

        // Assistant-only content must never surface.
        let assistant_only =
            vec![Content::text("secret internals").with_audience(vec![Role::Assistant])];
        assert_eq!(user_tool_result_text(&assistant_only), None);

        // User-tagged and untagged content are both user-visible.
        let mixed = vec![
            Content::text("assistant copy").with_audience(vec![Role::Assistant]),
            Content::text("user copy").with_audience(vec![Role::User]),
            Content::text("untagged note"),
        ];
        assert_eq!(
            user_tool_result_text(&mixed).as_deref(),
            Some("user copy\nuntagged note")
        );

        // Whitespace-only user text counts as absent.
        let blank = vec![Content::text("   ").with_audience(vec![Role::User])];
        assert_eq!(user_tool_result_text(&blank), None);
    }

    /// Issue #72, half one: the wind-down must *wait* for the handler.
    ///
    /// This was `tool_handler.abort()`, which dropped a nested
    /// `dispatch_tool_call` mid-flight — and that dispatch is the only thing that
    /// sends the MCP `notifications/cancelled` the developer server needs in
    /// order to kill a foreground shell's process group. Cutting the handler off
    /// here is exactly how Stop left a `find "$HOME" …` scan running.
    #[tokio::test]
    async fn wind_down_lets_an_in_flight_tool_handler_finish() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let handler = tokio::spawn(async move {
            // Stands in for a nested dispatch delivering its cancellation.
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            flag.store(true, Ordering::SeqCst);
        });

        CodeExecutionClient::wind_down_tool_handler(handler).await;

        assert!(
            finished.load(Ordering::SeqCst),
            "a cancelled execute_code must let its tool handler finish propagating \
             the cancellation downstream, not abort it"
        );
    }

    /// Issue #72, half two: waiting is only safe because the handler stops itself.
    /// If it kept parking on `recv()` for a still-open sender, every Stop would
    /// burn the whole grace window before aborting anyway.
    #[tokio::test]
    async fn run_tool_handler_stops_itself_once_the_turn_is_cancelled() {
        let temp = tempfile::tempdir().unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(crate::session::SessionManager::new_ephemeral(
                temp.path().to_path_buf(),
            )),
        })
        .unwrap();
        let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
        // The sender stays alive for the whole test: the handler must exit on the
        // cancellation, not on the channel closing.
        let (_call_tx, call_rx) = mpsc::unbounded_channel();
        let token = CancellationToken::new();
        let handler = tokio::spawn(client.run_tool_handler(
            "cancel-session".to_string(),
            crate::privacy::CallCapability::for_test_restricted(),
            None,
            call_rx,
            None,
            Arc::clone(&collected),
            token.clone(),
            None,
            parallel::DispatchContext::default(),
        ));

        token.cancel();

        tokio::time::timeout(std::time::Duration::from_secs(5), handler)
            .await
            .expect("the tool handler must return once the turn is cancelled")
            .expect("the tool handler must not panic");
    }

    #[tokio::test]
    async fn run_tool_handler_records_per_call_telemetry() {
        let temp = tempfile::tempdir().unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(crate::session::SessionManager::new_ephemeral(
                temp.path().to_path_buf(),
            )),
        })
        .unwrap();
        let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
        let (call_tx, call_rx) = mpsc::unbounded_channel();
        let handler = tokio::spawn(client.run_tool_handler(
            "telemetry-session".to_string(),
            crate::privacy::CallCapability::for_test_restricted(),
            None,
            call_rx,
            None,
            Arc::clone(&collected),
            CancellationToken::new(),
            None,
            parallel::DispatchContext::default(),
        ));

        let (tx, rx) = tokio::sync::oneshot::channel();
        call_tx
            .send((
                "developer__shell".to_string(),
                r#"{"command":"echo hi"}"#.to_string(),
                tx,
            ))
            .unwrap();
        let error = rx
            .await
            .unwrap()
            .expect_err("no manager: the call must fail");
        // Even this infrastructure failure names its tool for the script.
        assert_eq!(
            error.message,
            "Tool error from developer__shell: Extension manager not available"
        );
        drop(call_tx);
        handler.await.unwrap();

        let collected = collected.lock().await;
        assert_eq!(collected.tool_calls.len(), 1);
        let record = &collected.tool_calls[0];
        assert_eq!(record.tool, "developer__shell");
        assert!(record.args.contains("echo hi"), "args: {}", record.args);
        assert_eq!(record.status, "error");
        // No user-audience error text exists on this path, so the record must
        // carry the sanitized placeholder — not the internal error string.
        assert_eq!(
            record.error.as_deref(),
            Some("tool failed (details hidden): unavailable"),
            "error: {:?}",
            record.error
        );
        assert!(record.result_bytes.is_none());
    }

    struct ToolResultClient {
        tool_name: String,
        result: CallToolResult,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for ToolResultClient {
        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancel_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![McpTool::new(
                    self.tool_name.clone(),
                    "Synthetic tool result fixture".to_string(),
                    Arc::new(
                        serde_json::json!({"type": "object", "properties": {}})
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
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancel_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            Ok(self.result.clone())
        }

        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }
    }

    async fn execute_with_failed_tool(
        code: &str,
        output: &str,
        kind: &str,
        retryable: bool,
    ) -> CallToolResult {
        let mut result = CallToolResult::error(vec![
            Content::text(output).with_audience(vec![Role::Assistant]),
            Content::text(output).with_audience(vec![Role::User]),
        ]);
        result.structured_content = Some(serde_json::json!({"error": {
            "kind": kind, "retryable": retryable, "message": "fixture command failed",
        }}));
        execute_with_tool_result(code, result).await
    }

    async fn execute_with_tool_result(code: &str, result: CallToolResult) -> CallToolResult {
        let temp = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp.path().to_path_buf(),
        ));
        let session = session_manager
            .create_session(
                temp.path().to_path_buf(),
                "tool error provenance".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        manager
            .add_client(
                "fixture".to_string(),
                crate::agents::extension::ExtensionConfig::Platform {
                    name: "fixture".into(),
                    description: "Tool result fixture".into(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
                Arc::new(ToolResultClient {
                    tool_name: "run".into(),
                    result,
                }),
                None,
                None,
            )
            .await;
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&manager)),
            session_manager,
        })
        .unwrap();
        client
            .handle_execute_code(
                &session.id,
                crate::privacy::CallCapability::for_test_restricted(),
                Some(
                    serde_json::json!({"code": code})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn successful_status_lookups_keep_operation_failure_without_throwing() {
        for code in [
            r#"import { run } from "fixture"; record_result(run({}));"#,
            r#"import { run } from "fixture"; try { const status = run({}); record_result({ handled: status.status === "failed" }); } catch (error) { throw new Error("lookup unexpectedly threw"); }"#,
        ] {
            let mut lookup =
                CallToolResult::success(vec![Content::text("Synthetic status lookup completed")]);
            lookup.structured_content = Some(serde_json::json!({"status": "failed"}));
            let operation = serde_json::json!({"version": 1, "id": "fixture-operation", "status": "failed", "error": {
                "code": "fixture_failed", "kind": "timeout", "message": "Synthetic job exceeded its deadline", "retryable": false
            }});
            lookup.meta = Some(rmcp::model::Meta(
                serde_json::json!({"io.biorouter/operation": operation})
                    .as_object()
                    .unwrap()
                    .clone(),
            ));
            let result = execute_with_tool_result(code, lookup).await;
            assert_ne!(result.is_error, Some(true), "{result:?}");
            assert!(classify_call_result(&result).is_none());
            let meta = result.meta.as_ref().unwrap();
            assert!(meta
                .get(crate::agents::operation_outcome::OPERATION_META_KEY)
                .is_none());
            let record = &meta.get(TOOL_CALLS_META_KEY).unwrap()[0];
            assert_eq!(record["status"], "ok");
            assert_eq!(record["operation"]["status"], "failed");
            let observed = crate::agents::operation_outcome::observed_operations(
                "code_execution__execute_code",
                &Ok(result),
            );
            assert_eq!(observed.len(), 1);
            assert_eq!(observed[0].0, "fixture__run");
            let error = observed[0].1.failure().unwrap();
            assert_eq!(error.kind, ToolErrorKind::Timeout);
            assert!(!error.retryable);
        }
    }

    #[tokio::test]
    async fn execute_code_preserves_tool_classification_despite_misleading_output() {
        for (output, kind, retryable) in [
            ("404", "tool_failure", false),
            (
                "401 permission denied; timeout; dns lookup failed",
                "tool_failure",
                false,
            ),
            ("ordinary diagnostic output", "not_found", false),
            ("ordinary diagnostic output", "timeout", false),
            ("ordinary diagnostic output", "transient", true),
        ] {
            let result = execute_with_failed_tool(
                r#"import { run } from "fixture"; run({});"#,
                output,
                kind,
                retryable,
            )
            .await;
            let classified = classify_call_result(&result).expect("failed tool stays failed");
            assert_eq!(classified.kind.as_str(), kind, "{output}");
            assert_eq!(classified.retryable, retryable, "{output}");
            assert!(result_text(&result).contains(output));
            assert!(result_text(&result).contains("fixture__run"));
        }
    }

    #[tokio::test]
    async fn execute_code_only_retains_the_uncaught_tool_exception_classification() {
        let rethrown = execute_with_failed_tool(
            r#"import { run } from "fixture"; try { run({}); } catch (error) { throw error; }"#,
            "404",
            "tool_failure",
            false,
        )
        .await;
        assert_eq!(
            classify_call_result(&rethrown).unwrap().kind,
            ToolErrorKind::ToolFailure
        );
        assert!(rethrown.structured_content.is_some());

        let replaced = execute_with_failed_tool(
            r#"import { run } from "fixture"; try { run({}); } catch (error) { throw new Error("independent script mistake"); }"#,
            "404", "not_found", false,
        ).await;
        assert!(replaced.structured_content.is_none());
        assert_eq!(
            classify_call_result(&replaced).unwrap().kind,
            ToolErrorKind::ToolFailure
        );

        let caught = execute_with_failed_tool(
            r#"import { run } from "fixture"; try { run({}); } catch (error) {} record_result("recovered");"#,
            "404", "not_found", false,
        ).await;
        assert_ne!(caught.is_error, Some(true));
        assert!(caught.structured_content.is_none());
        assert!(result_text(&caught).contains("recovered"));
        let record = &caught
            .meta
            .as_ref()
            .unwrap()
            .get(TOOL_CALLS_META_KEY)
            .unwrap()[0];
        assert_eq!(
            record["failure"],
            serde_json::json!({"kind": "not_found", "retryable": false})
        );
        let failures = crate::agents::tool_errors::nested_tool_failures(
            "code_execution__execute_code",
            &Ok(caught),
        );
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].error.kind, ToolErrorKind::NotFound);
    }

    #[tokio::test]
    async fn caught_tool_telemetry_retains_explicit_retryability_without_private_error_text() {
        let mut failed = CallToolResult::error(vec![
            Content::text("assistant-only diagnostic").with_audience(vec![Role::Assistant]),
            Content::text("User-visible synthetic failure").with_audience(vec![Role::User]),
        ]);
        failed.structured_content = Some(serde_json::json!({"error": {
            "kind": "timeout", "retryable": false, "message": "fixture failure",
        }}));
        let result = execute_with_tool_result(
            r#"import { run } from "fixture"; try { run({}); } catch (error) {} record_result("handled");"#,
            failed,
        ).await;
        assert_ne!(result.is_error, Some(true));
        let record = &result
            .meta
            .as_ref()
            .unwrap()
            .get(TOOL_CALLS_META_KEY)
            .unwrap()[0];
        assert_eq!(
            record["failure"],
            serde_json::json!({"kind": "timeout", "retryable": false})
        );
        assert_eq!(record["error"], "User-visible synthetic failure");
        assert!(!record.to_string().contains("assistant-only diagnostic"));
    }

    #[test]
    fn tool_exception_provenance_is_scoped_to_the_exact_exception_and_run() {
        let tools = one_tool("fixture", "run");
        let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();
        let responder = std::thread::spawn(move || {
            for kind in [ToolErrorKind::NotFound, ToolErrorKind::Timeout] {
                let (_, _, reply) = rx.blocking_recv().unwrap();
                reply
                    .send(Err(ScriptFailure {
                        message: "fixture failure".into(),
                        provenance: Some(ErrorProvenance {
                            kind,
                            retryable: false,
                        }),
                        recorded: None,
                        refused: None,
                    }))
                    .unwrap();
            }
        });
        let error = run_js_script(
            r#"import { run } from "fixture"; try { run({}); } catch (error) {} run({});"#,
            &tools,
            tx,
        )
        .unwrap_err();
        responder.join().unwrap();
        assert_eq!(
            error.provenance,
            Some(ErrorProvenance {
                kind: ToolErrorKind::Timeout,
                retryable: false
            })
        );
        TOOL_ERROR_OBJECTS.with(|objects| assert!(objects.borrow().is_empty()));

        let (tx, _rx) = mpsc::unbounded_channel();
        let independent =
            run_js_script("throw new Error('fixture failure');", &tools, tx).unwrap_err();
        assert!(independent.provenance.is_none());
    }

    #[test]
    fn preserved_tool_error_envelopes_keep_a_bounded_summary() {
        let error = ScriptFailure {
            message: "diagnostic output\n".repeat(1000),
            provenance: Some(ErrorProvenance {
                kind: ToolErrorKind::ToolFailure,
                retryable: false,
            }),
            recorded: None,
            refused: None,
        };
        let envelope = error.envelope().unwrap();
        let message = envelope["error"]["message"].as_str().unwrap();
        assert!(message.len() < 5000);
        assert!(message.contains("full output is in the tool result"));
        assert!(error.message.len() > 10000);
    }

    fn todo_metadata_content(id: &str, title: &str) -> Content {
        Content::text(
            serde_json::json!({
                "message": format!("Updated item #{id}"),
                "task": { "id": id, "text": title, "status": "completed" },
            })
            .to_string(),
        )
    }

    async fn recorded_todo_metadata_call(
        tool_name: &str,
        arguments: Value,
        result: CallToolResult,
    ) -> (Value, Result<String, String>) {
        let temp = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp.path().to_path_buf(),
        ));
        let session = session_manager
            .create_session(
                temp.path().to_path_buf(),
                "nested todo metadata".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        let extension_name = tool_name.split_once("__").unwrap().0;
        manager
            .add_client(
                extension_name.to_string(),
                crate::agents::extension::ExtensionConfig::Platform {
                    name: "todo".into(),
                    description: "Synthetic todo result fixture".into(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
                Arc::new(ToolResultClient {
                    tool_name: tool_name.split_once("__").unwrap().1.to_string(),
                    result,
                }),
                None,
                None,
            )
            .await;
        let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
        let (call_tx, call_rx) = mpsc::unbounded_channel();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&manager)),
            session_manager,
        })
        .unwrap();
        let handler = tokio::spawn(client.run_tool_handler(
            session.id,
            crate::privacy::CallCapability::for_test_restricted(),
            None,
            call_rx,
            Some(Arc::downgrade(&manager)),
            Arc::clone(&collected),
            CancellationToken::new(),
            None,
            parallel::DispatchContext::default(),
        ));
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        call_tx
            .send((tool_name.to_string(), arguments.to_string(), response_tx))
            .unwrap();
        drop(call_tx);
        let script_result = tokio::time::timeout(std::time::Duration::from_secs(5), response_rx)
            .await
            .expect("nested result must complete")
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), handler)
            .await
            .expect("nested handler must drain")
            .unwrap();
        let collected = collected.lock().await;
        assert_eq!(collected.tool_calls.len(), 1);
        (
            serde_json::to_value(&collected.tool_calls[0]).unwrap(),
            script_result.map_err(|error| error.message),
        )
    }

    /// `execute_code` through the real handler, against the real Todo
    /// extension, in a fresh session.
    async fn execute_with_todo(code: &str) -> CallToolResult {
        let temp = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp.path().to_path_buf(),
        ));
        let session = session_manager
            .create_session(
                temp.path().to_path_buf(),
                "completed calls".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        manager
            .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                name: "todo".into(),
                description: "Todo".into(),
                bundled: Some(true),
                available_tools: Vec::new(),
            })
            .await
            .unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&manager)),
            session_manager,
        })
        .unwrap();
        client
            .handle_execute_code(
                &session.id,
                crate::privacy::CallCapability::for_test_restricted(),
                Some(
                    serde_json::json!({ "code": code })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    fn result_text(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|content| content.as_text().map(|text| text.text.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `execute_code` through the real handler, against Biorouter's real
    /// figure server, `a2ui`, in a fresh session.
    async fn execute_with_a2ui(code: &str) -> CallToolResult {
        let temp = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp.path().to_path_buf(),
        ));
        let session = session_manager
            .create_session(
                temp.path().to_path_buf(),
                "figures from a script".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        manager
            .add_inprocess_server("a2ui", biorouter_mcp::A2uiRouter::new())
            .await
            .unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&manager)),
            session_manager,
        })
        .unwrap();
        client
            .handle_execute_code(
                &session.id,
                crate::privacy::CallCapability::for_test_restricted(),
                Some(
                    serde_json::json!({ "code": code })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    /// The last script of round 3's animated-s1 (2026-12-16, Versa gpt-5.5)
    /// describes kind `custom`, draws its own HTML, and slices the tool's
    /// parsed JSON result. The compatibility method now lets the script finish.
    const ROUND3_ANIMATED_SCRIPT: &str = r#"import { describe_figure, render_figure } from "a2ui";
const customSpec = describe_figure({kind:"custom"});
const html = '<div id="race"><div id="year">2000</div><div id="bars"></div><input id="slider" type="range" min="2000" max="2010" value="2000" step="1"></div>\n<script>\n(function(){\nconst bars=document.getElementById("bars");\nbars.textContent="Nature 42,000";\n})();\n</script>';
const fig = render_figure({kind:"custom", data:{title:"Animated journal citation bar chart race, 2000–2010", html}});
record_result({customSpec: customSpec.slice(0,400), fig});"#;

    /// Round 3: animated-s1, animated-s2 and clustered-heatmap-s2 each drew a
    /// correct figure and then threw on their own code. The answer showed no
    /// figure, while the error said the render had completed and its effects
    /// were in place, and each model told the person the figure was drawn. The
    /// error now says the figure is not shown and names the call to make again,
    /// and names the failing read; the fixed script shows its figure and says
    /// nothing of the kind.
    #[tokio::test]
    async fn a_script_that_stops_after_drawing_says_its_figure_is_not_shown() {
        let unsupported = ROUND3_ANIMATED_SCRIPT
            .replace("customSpec.slice(0,400)", "customSpec.substring(0,400)");
        let failed = execute_with_a2ui(&unsupported).await;
        assert_eq!(failed.is_error, Some(true));
        let text = result_text(&failed);
        assert!(
            text.contains(
                "these tool calls it made had completed successfully: a2ui__describe_figure \
                 once, a2ui__render_figure once"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "No figure or picture from this script is shown, because it stopped: call \
                 a2ui__render_figure again in the fixed script."
            ),
            "{text}"
        );
        assert!(
            text.contains("`customSpec.substring` is not a function")
                && text.contains("`JSON.stringify(customSpec).substring(…)`"),
            "{text}"
        );
        assert!(
            failed
                .content
                .iter()
                .all(|content| !is_artifact_content(content)),
            "a failed script shows no figure"
        );

        let fixed = execute_with_a2ui(ROUND3_ANIMATED_SCRIPT).await;
        assert_ne!(fixed.is_error, Some(true), "{}", result_text(&fixed));
        assert!(
            fixed.content.iter().any(is_artifact_content),
            "the fixed script shows its figure"
        );
        assert!(!result_text(&fixed).contains("No figure or picture"));
    }

    /// F13 (live 2026-10-12, GLM 4.7 Flash): a script whose calls all
    /// succeeded and which then threw on its own code read to the model
    /// exactly like one whose calls had failed — the records went only to
    /// `_meta` — and the model redid the work and destroyed a correct file.
    /// The error now names the calls that completed; a script that fails
    /// before any call claims none.
    #[tokio::test]
    async fn a_script_that_fails_after_its_calls_names_the_calls_that_completed() {
        let result = execute_with_todo(
            r#"import { todo_write, todo_update } from "todo";
todo_write({ content: "- [ ] write factorial.py\n- [ ] run it" });
const updated = todo_update({ id: "1", status: "completed" });
record_result(updated.stdout.trim());"#,
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        let text = result_text(&result);
        assert!(text.starts_with("Error: Module error: TypeError"), "{text}");
        assert!(
            text.contains(
                "these tool calls it made had completed successfully: todo__todo_write once, \
                 todo__todo_update once"
            ),
            "{text}"
        );
        assert!(text.contains("the error above is not theirs"), "{text}");

        let early = execute_with_todo(
            r#"import { todo_write } from "todo";
const nothing = undefined;
nothing.trim();
todo_write({ content: "- [ ] never" });"#,
        )
        .await;
        assert_eq!(early.is_error, Some(true));
        let text = result_text(&early);
        assert!(!text.contains("had completed successfully"), "{text}");
    }

    /// F13 rerun (GLM 4.7 Flash, 2026-10-12): scripts that ran their calls
    /// and handed nothing to `record_result` came back as a bare "Result:
    /// undefined", and the model reran them unable to see their output. A
    /// script that made no call, or that recorded a value, is unchanged.
    #[tokio::test]
    async fn a_script_that_records_nothing_after_its_calls_says_so() {
        let silent = execute_with_todo(
            r#"import { todo_write } from "todo";
const out = todo_write({ content: "- [ ] run factorial.py" });"#,
        )
        .await;
        assert_eq!(silent.is_error, Some(false));
        let text = result_text(&silent);
        assert!(text.starts_with("Result: undefined\n"), "{text}");
        assert!(
            text.contains("did not call record_result")
                && text.contains("The script's 1 tool call(s) completed successfully")
                && text.contains("no need to run them again"),
            "{text}"
        );

        let recorded = execute_with_todo(
            r#"import { todo_write } from "todo";
record_result(todo_write({ content: "- [ ] run factorial.py" }));"#,
        )
        .await;
        let text = result_text(&recorded);
        assert!(!text.contains("did not call record_result"), "{text}");

        let no_calls = execute_with_todo("const x = 1 + 1;").await;
        assert_eq!(result_text(&no_calls), "Result: undefined");
    }

    /// F07 rerun (ministral-3:8b, 2026-10-12), through the real handler: a
    /// script that ran to its end and recorded a property of a tool's STRING
    /// result was shown a bare `Result: {}`. It now says the call completed,
    /// that the property was undefined, and how to read the string.
    #[tokio::test]
    async fn a_recorded_property_of_a_string_result_is_explained_not_shown_as_empty() {
        let read = execute_with_todo(
            r#"import { todo_write } from "todo";
const out = todo_write({ content: "- [ ] run factorial.py" });
record_result({ status: out.output });"#,
        )
        .await;
        assert_eq!(read.is_error, Some(false));
        let text = result_text(&read);
        assert!(text.starts_with("Result: {}\n"), "{text}");
        assert!(
            text.contains(
                "The script's 1 tool call(s) completed successfully, but record_result was \
                 given undefined for `status`"
            ) && text.contains("`out` holds what `todo_write` returned")
                && text.contains("`out.output` is undefined")
                && text.contains("`out.trim()`"),
            "{text}"
        );

        let whole = execute_with_todo(
            r#"import { todo_write } from "todo";
const out = todo_write({ content: "- [ ] run factorial.py" });
record_result({ status: out.trim() });"#,
        )
        .await;
        let text = result_text(&whole);
        assert!(!text.contains("holds what"), "{text}");
        assert!(!text.contains("was given undefined"), "{text}");
    }

    #[tokio::test]
    async fn nested_todo_metadata_records_real_updates_without_adding_model_content() {
        let temp = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp.path().to_path_buf(),
        ));
        let session = session_manager
            .create_session(
                temp.path().to_path_buf(),
                "real nested todo metadata".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        manager
            .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                name: "todo".into(),
                description: "Todo".into(),
                bundled: Some(true),
                available_tools: Vec::new(),
            })
            .await
            .unwrap();
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&manager)),
            session_manager,
        })
        .unwrap();
        let result = client
            .handle_execute_code(
                &session.id,
                crate::privacy::CallCapability::for_test_restricted(),
                Some(
                    serde_json::json!({
                        "code": r##"
                            import { todo_write, todo_update } from "todo";
                            todo_write({ content: "- [ ] Verify nested title 🧬" });
                            todo_update({ id: "#1", status: "in_progress" });
                            todo_update({ id: "1", status: "completed" });
                            record_result("constant final result");
                        "##,
                    })
                    .as_object()
                    .unwrap()
                    .clone(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(false));
        let content = serde_json::to_string(&result.content).unwrap();
        assert!(content.contains("constant final result"));
        assert!(!content.contains("Verify nested title"));
        let calls = result.meta.unwrap().0[TOOL_CALLS_META_KEY]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(calls.len(), 3);
        assert!(calls[0].get("todo_task").is_none());
        for call in &calls[1..] {
            assert_eq!(call["status"], "ok");
            assert_eq!(
                call["todo_task"],
                serde_json::json!({ "id": "1", "title": "Verify nested title 🧬" })
            );
        }
    }

    #[tokio::test]
    async fn nested_todo_metadata_uses_only_matching_user_visible_result_text() {
        for audience in [
            None,
            Some(vec![Role::User]),
            Some(vec![Role::User, Role::Assistant]),
        ] {
            let mut content = todo_metadata_content("7", "Verified user title 🧬");
            if let Some(audience) = audience {
                content = content.with_audience(audience);
            }
            let result = CallToolResult::success(vec![
                todo_metadata_content("7", "ASSISTANT_ONLY_TITLE")
                    .with_audience(vec![Role::Assistant]),
                content,
            ]);
            let (record, script_result) = recorded_todo_metadata_call(
                "todo__todo_update",
                serde_json::json!({ "id": "#7", "status": "completed" }),
                result,
            )
            .await;
            assert!(script_result.is_ok());
            assert_eq!(
                record["todo_task"],
                serde_json::json!({ "id": "7", "title": "Verified user title 🧬" })
            );
            assert!(!record.to_string().contains("ASSISTANT_ONLY_TITLE"));
        }
    }

    #[tokio::test]
    async fn nested_todo_metadata_omits_failed_hidden_malformed_and_mismatched_results() {
        let mut structured_only = CallToolResult::success(Vec::new());
        structured_only.structured_content = Some(serde_json::json!({
            "task": { "id": "7", "text": "STRUCTURED_ONLY_TITLE" },
        }));
        for result in [
            CallToolResult::error(vec![todo_metadata_content("7", "FAILED_TITLE")]),
            CallToolResult::success(vec![todo_metadata_content("8", "WRONG_ID_TITLE")]),
            CallToolResult::success(vec![todo_metadata_content("7", "ASSISTANT_ONLY_TITLE")
                .with_audience(vec![Role::Assistant])]),
            CallToolResult::success(vec![
                todo_metadata_content("7", "EMPTY_AUDIENCE_TITLE").with_audience(Vec::new())
            ]),
            CallToolResult::success(vec![Content::text("Updated item #7")]),
            CallToolResult::success(vec![Content::text(r#"{"task":{"id":"7""#)]),
            CallToolResult::success(vec![Content::text(
                r#"{"task":{"id":7,"text":"NUMERIC_ID"}}"#,
            )]),
            CallToolResult::success(vec![todo_metadata_content("7", "   ")]),
            structured_only,
        ] {
            let expected_error = result.is_error.unwrap_or(false);
            let (record, script_result) = recorded_todo_metadata_call(
                "todo__todo_update",
                serde_json::json!({ "id": "7", "status": "completed" }),
                result,
            )
            .await;
            assert_eq!(script_result.is_err(), expected_error);
            assert!(record.get("todo_task").is_none(), "{record}");
        }
    }

    #[tokio::test]
    async fn nested_todo_metadata_requires_exact_name_and_string_request_id() {
        for (name, arguments) in [
            ("todo__todo_add", serde_json::json!({ "id": "7" })),
            ("custom__todo_update", serde_json::json!({ "id": "7" })),
            ("todo__todo_update", serde_json::json!({ "id": 7 })),
            ("todo__todo_update", serde_json::json!({})),
            ("todo__todo_update", serde_json::json!({ "id": "##7" })),
        ] {
            let (record, script_result) = recorded_todo_metadata_call(
                name,
                arguments,
                CallToolResult::success(vec![todo_metadata_content("7", "UNVERIFIED_TITLE")]),
            )
            .await;
            assert!(script_result.is_ok(), "{script_result:?}");
            assert!(record.get("todo_task").is_none(), "{record}");
        }
    }

    /// A batched `todo_update` (`updates`) records every item it changed, in
    /// the order the call named them, as `todo_tasks`; a batch of one is the
    /// single-item `todo_task` it always was.
    #[tokio::test]
    async fn nested_todo_metadata_records_every_item_of_a_batched_update() {
        let batch = Content::text(
            serde_json::json!({
                "message": "Updated 2 items: #2, #5",
                "tasks": [
                    {"id": "2", "text": "load the cohort", "status": "completed"},
                    {"id": "5", "text": "plot it", "status": "in_progress"},
                ],
            })
            .to_string(),
        );
        let (record, script_result) = recorded_todo_metadata_call(
            "todo__todo_update",
            serde_json::json!({"updates": [
                {"id": "#2", "status": "completed"},
                {"id": "5", "status": "in_progress"},
                {"id": "9", "status": "completed"},
            ]}),
            CallToolResult::success(vec![batch]),
        )
        .await;
        assert!(script_result.is_ok(), "{script_result:?}");
        assert!(record.get("todo_task").is_none(), "{record}");
        assert_eq!(
            record["todo_tasks"],
            serde_json::json!([
                {"id": "2", "title": "load the cohort"},
                {"id": "5", "title": "plot it"},
            ]),
            "an id the result does not confirm is left out: {record}"
        );

        let (record, _) = recorded_todo_metadata_call(
            "todo__todo_update",
            serde_json::json!({"updates": [{"id": "3", "status": "completed"}]}),
            CallToolResult::success(vec![todo_metadata_content("3", "verify")]),
        )
        .await;
        assert_eq!(record["todo_task"]["title"], "verify", "{record}");
        assert!(record.get("todo_tasks").is_none(), "{record}");
    }

    /// The Todo extension answers the model with a terse line and keeps its
    /// JSON for the person in a User-audience block: the projection reads that
    /// block and never the model's.
    #[tokio::test]
    async fn nested_todo_metadata_reads_the_person_s_copy_of_a_terse_result() {
        let (record, script_result) = recorded_todo_metadata_call(
            "todo__todo_update",
            serde_json::json!({"id": "4", "status": "completed"}),
            CallToolResult::success(vec![
                Content::text("ok #4").with_audience(vec![Role::Assistant]),
                todo_metadata_content("4", "write the summary").with_audience(vec![Role::User]),
            ]),
        )
        .await;
        assert!(script_result.is_ok(), "{script_result:?}");
        assert_eq!(record["todo_task"]["id"], "4", "{record}");
        assert_eq!(
            record["todo_task"]["title"], "write the summary",
            "{record}"
        );

        let (record, _) = recorded_todo_metadata_call(
            "todo__todo_update",
            serde_json::json!({"id": "4", "status": "completed"}),
            CallToolResult::success(vec![
                todo_metadata_content("4", "MODEL_ONLY").with_audience(vec![Role::Assistant])
            ]),
        )
        .await;
        assert!(record.get("todo_task").is_none(), "{record}");
    }

    #[tokio::test]
    async fn nested_todo_metadata_bounds_unicode_title_without_splitting_characters() {
        let title = "审🧬".repeat(200);
        let (record, script_result) = recorded_todo_metadata_call(
            "todo__todo_update",
            serde_json::json!({ "id": "7", "status": "completed" }),
            CallToolResult::success(vec![todo_metadata_content("7", &title)]),
        )
        .await;
        assert!(script_result.is_ok());
        assert_eq!(record["todo_task"]["id"], "7");
        let projected = record["todo_task"]["title"].as_str().unwrap();
        assert!(projected.len() <= 512, "{} bytes", projected.len());
        assert!(!projected.is_empty());
        assert!(projected.ends_with('…'));
        assert!(title.starts_with(projected.strip_suffix('…').unwrap()));
        assert!(!projected.contains('\u{fffd}'));
    }

    #[tokio::test]
    async fn nested_todo_metadata_rejects_oversized_projection_inputs_and_ids() {
        let long_id = "7".repeat(65);
        let oversized = serde_json::json!({
            "task": { "id": "7", "text": "OVERSIZED_INPUT_TITLE" },
            "padding": "x".repeat(16 * 1024),
        });
        for (id, content) in [
            (
                long_id.as_str(),
                todo_metadata_content(&long_id, "OVERSIZED_ID_TITLE"),
            ),
            ("7", Content::text(oversized.to_string())),
        ] {
            let (record, script_result) = recorded_todo_metadata_call(
                "todo__todo_update",
                serde_json::json!({ "id": id }),
                CallToolResult::success(vec![content]),
            )
            .await;
            assert!(script_result.is_ok());
            assert!(record.get("todo_task").is_none(), "{record}");
        }
    }

    #[tokio::test]
    async fn nested_todo_metadata_never_survives_a_result_size_failure() {
        let result = CallToolResult::success(vec![
            todo_metadata_content("7", "SIZE_FAILURE_TITLE").with_audience(vec![Role::User]),
            Content::text("x".repeat(MAX_JS_TOOL_RESULT_BYTES + 1))
                .with_audience(vec![Role::Assistant]),
        ]);
        let (record, script_result) = recorded_todo_metadata_call(
            "todo__todo_update",
            serde_json::json!({ "id": "7", "status": "completed" }),
            result,
        )
        .await;
        assert!(script_result.is_err());
        assert_eq!(record["status"], "error");
        assert!(record.get("todo_task").is_none(), "{record}");
    }

    #[test]
    fn nested_todo_metadata_is_charged_to_the_total_record_budget() {
        let mut record = ToolCallRecord::ok(
            "todo__todo_update",
            &serde_json::json!({ "id": "7", "padding": "x".repeat(2048) }).to_string(),
            1024,
        );
        let without_task = record.serialized_bytes();
        record.todo_task = Some(TodoTaskRecord {
            id: "7".into(),
            title: "x".repeat(512),
        });
        assert!(record.serialized_bytes() >= without_task + 512);

        let mut collected = CollectedArtifacts::default();
        for _ in 0..MAX_TOOL_CALL_RECORDS {
            collected.push_tool_call(record.clone());
        }
        assert!(collected.dropped_tool_calls > 0);
        assert_eq!(
            collected.tool_calls.len() + collected.dropped_tool_calls,
            MAX_TOOL_CALL_RECORDS
        );
        assert!(
            serde_json::to_string(&collected.tool_calls).unwrap().len()
                <= MAX_TOOL_CALL_META_TOTAL_BYTES
        );
    }

    #[test]
    fn last_launched_app_path_keeps_call_order() {
        let mut collected = CollectedArtifacts::default();
        collected.push_app_path("/apps/zebra/".to_string());
        collected.push_app_path("/apps/alpha/".to_string());
        collected.push_app_path("/apps/zebra/".to_string());

        assert_eq!(
            collected.app_paths,
            vec!["/apps/zebra/".to_string(), "/apps/alpha/".to_string()]
        );
        assert_eq!(collected.last_app_path.as_deref(), Some("/apps/zebra/"));
    }

    #[tokio::test]
    async fn test_read_module_not_found() {
        let temp_dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new(
            temp_dir.path().to_path_buf(),
        ));
        let context = PlatformExtensionContext {
            extension_manager: None,
            session_manager,
        };
        let client = CodeExecutionClient::new(context).unwrap();

        let mut args = JsonObject::new();
        args.insert(
            "module_path".to_string(),
            Value::String("nonexistent".to_string()),
        );

        let result = client
            .handle_read_module(
                Some(args),
                crate::privacy::CallCapability::for_test_restricted(),
                "test-session-id",
            )
            .await;
        assert!(result.is_err());
    }

    /// The catalogue's THIRD discovery surface, and the one that stayed a dead
    /// end after `read_module` was fixed (issue #141).
    ///
    /// A model looking for knowledge ingestion searches for it. The four
    /// `platform__*` tools are permanently outside this catalogue, so the search
    /// answered "No tools matched" — the same dead end `read_module("platform")`
    /// used to give, one function over, and with no pointer to the direct call.
    ///
    /// Asserted in both shapes, because they render through different code:
    /// a search that matches nothing at all, and one that matches something else
    /// while the caller was after the platform tool.
    #[test]
    fn a_module_search_for_an_agent_loop_tool_names_the_direct_call() {
        let text_of = |result: Vec<Content>| match &result[0].raw {
            RawContent::Text(t) => t.text.clone(),
            _ => panic!("Expected text"),
        };
        let tools = vec![ToolInfo {
            server_name: "developer".to_string(),
            tool_name: "shell".to_string(),
            full_name: "developer__shell".to_string(),
            description: "Execute shell commands".to_string(),
            params: vec![("command".to_string(), "string".to_string(), true)],
            return_type: "string".to_string(),
            param_docs: BTreeMap::new(),
        }];

        // Nothing in the catalogue matches, and the thing the caller wanted can
        // never be in it.
        let empty = text_of(
            CodeExecutionClient::handle_search(&tools, &["ingest_source".to_string()], false)
                .unwrap(),
        );
        assert!(empty.contains("No tools matched"), "{empty}");
        assert!(
            empty.contains(platform_tools::PLATFORM_INGEST_SOURCE_TOOL_NAME),
            "an empty search for a platform tool must name it rather than end the trail: {empty}"
        );
        assert!(
            empty.contains("Call the `platform__…` tool directly"),
            "the pointer must be the same remedy read_module gives: {empty}"
        );

        // And when the search DOES return something — the model asked for
        // scheduling, got `developer/shell`, and would otherwise conclude the
        // scheduler is unreachable.
        let matched = text_of(
            CodeExecutionClient::handle_search(
                &tools,
                &["shell".to_string(), "manage_schedule".to_string()],
                false,
            )
            .unwrap(),
        );
        assert!(matched.contains("developer/shell"), "{matched}");
        assert!(
            matched.contains(platform_tools::PLATFORM_MANAGE_SCHEDULE_TOOL_NAME),
            "a non-empty result must still point at the platform tool it cannot list: {matched}"
        );

        // A search with nothing platform-shaped in it must stay quiet, or the
        // pointer is noise on every failed search rather than an answer.
        let unrelated = text_of(
            CodeExecutionClient::handle_search(&tools, &["nonexistent".to_string()], false)
                .unwrap(),
        );
        assert!(
            !unrelated.contains("platform__"),
            "the pointer must be earned by the search terms: {unrelated}"
        );

        // Regex mode scores through the caller's own matcher, so it agrees.
        let regexed = text_of(
            CodeExecutionClient::handle_search(&tools, &["ingest_.*".to_string()], true).unwrap(),
        );
        assert!(
            regexed.contains("Call the `platform__…` tool directly"),
            "a regex search must reach the same explanation: {regexed}"
        );
    }

    /// The refusal must not promise the tool is in the roster.
    ///
    /// It fires on the name alone and cannot see `PlatformToolGates`, and each
    /// of the four is separately gated — with no `scheduler_service`,
    /// `platform__manage_schedule` is in neither the roster nor the catalogue,
    /// so "Code Execution deliberately leaves the platform tools in your tool
    /// list" told the model to call a tool it did not have.
    #[test]
    fn the_agent_loop_refusal_does_not_claim_the_tool_is_in_the_roster() {
        let refusal = agent_loop_tool_refusal(platform_tools::PLATFORM_MANAGE_SCHEDULE_TOOL_NAME);
        assert!(
            refusal.contains("if it is not in your list"),
            "the refusal must allow for the gate being off: {refusal}"
        );
        assert!(
            !refusal.contains("leaves the platform tools in your tool list"),
            "an unconditional promise about the roster is false for a gated tool: {refusal}"
        );
        assert!(
            refusal.contains("Call the `platform__…` tool directly"),
            "softening the claim must not cost the remedy: {refusal}"
        );
    }

    #[test]
    fn test_search_plain_text() {
        let tools = vec![
            ToolInfo {
                server_name: "developer".to_string(),
                tool_name: "shell".to_string(),
                full_name: "developer__shell".to_string(),
                description: "Execute shell commands".to_string(),
                params: vec![("command".to_string(), "string".to_string(), true)],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
            ToolInfo {
                server_name: "developer".to_string(),
                tool_name: "text_editor".to_string(),
                full_name: "developer__text_editor".to_string(),
                description: "Edit text files".to_string(),
                params: vec![("path".to_string(), "string".to_string(), true)],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
            ToolInfo {
                server_name: "git".to_string(),
                tool_name: "commit".to_string(),
                full_name: "git__commit".to_string(),
                description: "Commit changes to git".to_string(),
                params: vec![("message".to_string(), "string".to_string(), true)],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
        ];

        // Search for "shell" - should match tool name
        let result =
            CodeExecutionClient::handle_search(&tools, &["shell".to_string()], false).unwrap();
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(text.contains("developer/shell"));
        assert!(!text.contains("git/commit"));

        // Search for "developer" - should match server name
        let result =
            CodeExecutionClient::handle_search(&tools, &["developer".to_string()], false).unwrap();
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(text.contains("import * as module_developer from \"developer\""));
        assert!(text.contains("developer/shell"));
        assert!(text.contains("developer/text_editor"));

        // Search for "edit" - should match description
        let result =
            CodeExecutionClient::handle_search(&tools, &["edit".to_string()], false).unwrap();
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(text.contains("developer/text_editor"));

        // Search for multiple terms
        let result = CodeExecutionClient::handle_search(
            &tools,
            &["shell".to_string(), "git".to_string()],
            false,
        )
        .unwrap();
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(text.contains("developer/shell"));
        assert!(text.contains("git/commit"));

        // Search with no matches is a SUCCESS carrying guidance, not a tool
        // failure (issue #26) — an empty result set is a valid answer.
        let result =
            CodeExecutionClient::handle_search(&tools, &["nonexistent".to_string()], false)
                .expect("no-match search must be Ok");
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(
            text.contains("No tools matched: nonexistent"),
            "must state that nothing matched, got: {text}"
        );
        assert!(
            text.contains("installed MCP tools"),
            "must scope what the catalog covers, got: {text}"
        );
        assert!(
            text.contains("broader or different terms"),
            "must suggest the recovery, got: {text}"
        );
    }

    #[test]
    fn natural_language_module_search_tokenizes_phrases_with_a_fixed_bound() {
        let tools = vec![ToolInfo {
            server_name: "chatrecall".to_string(),
            tool_name: "chatrecall".to_string(),
            full_name: "chatrecall__chatrecall".to_string(),
            description: "Search past chat or load session summaries".to_string(),
            params: vec![],
            return_type: "string".to_string(),
            param_docs: BTreeMap::new(),
        }];

        let result = CodeExecutionClient::handle_search(
            &tools,
            &[
                "conversation history search".to_string(),
                "past sessions recall".to_string(),
            ],
            false,
        )
        .unwrap();
        let text = match &result[0].raw {
            RawContent::Text(text) => text.text.as_str(),
            _ => panic!("Expected text"),
        };
        assert!(
            text.contains("chatrecall/chatrecall"),
            "natural-language phrases must match their useful words: {text}"
        );

        let mut words = (0..MAX_MODULE_SEARCH_TOKENS)
            .map(|index| format!("x{index}"))
            .collect::<Vec<_>>();
        words.push("chatrecall".to_string());
        let bounded =
            CodeExecutionClient::handle_search(&tools, &[words.join(" ")], false).unwrap();
        let text = match &bounded[0].raw {
            RawContent::Text(text) => text.text.as_str(),
            _ => panic!("Expected text"),
        };
        assert!(
            text.contains("No tools matched"),
            "only the first {MAX_MODULE_SEARCH_TOKENS} phrase tokens may affect matching: {text}"
        );

        let generic_intent = CodeExecutionClient::handle_search(
            &tools,
            &[
                "create skill".to_string(),
                "make skill".to_string(),
                "skill maker".to_string(),
                "draft skill".to_string(),
            ],
            false,
        )
        .unwrap();
        let text = match &generic_intent[0].raw {
            RawContent::Text(text) => text.text.as_str(),
            _ => panic!("Expected text"),
        };
        assert!(
            text.contains("No tools matched"),
            "generic intent verbs must not manufacture a module-search match: {text}"
        );
    }

    #[test]
    fn web_news_search_returns_ranked_ready_to_execute_signatures() {
        let tools = vec![
            ToolInfo {
                server_name: "webdocuments".to_string(),
                tool_name: "web_scrape".to_string(),
                full_name: "webdocuments__web_scrape".to_string(),
                description:
                    "Fetch web, RSS, and news search-result URLs and return content inline"
                        .to_string(),
                params: vec![
                    ("save_as".to_string(), "string".to_string(), false),
                    ("url".to_string(), "string".to_string(), true),
                ],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
            ToolInfo {
                server_name: "cdwagent".to_string(),
                tool_name: "CDW-search_notes".to_string(),
                full_name: "cdwagent__CDW-search_notes".to_string(),
                description: "Search clinical notes".to_string(),
                params: vec![],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
            ToolInfo {
                server_name: "webdocuments".to_string(),
                tool_name: "xlsx_tool".to_string(),
                full_name: "webdocuments__xlsx_tool".to_string(),
                description: "Read and write spreadsheets".to_string(),
                params: vec![],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
        ];

        let result = CodeExecutionClient::handle_search(
            &tools,
            &[
                "web".to_string(),
                "search".to_string(),
                "browser".to_string(),
                "news".to_string(),
            ],
            false,
        )
        .unwrap();
        let text = match &result[0].raw {
            RawContent::Text(text) => text.text.as_str(),
            _ => panic!("Expected text"),
        };

        assert!(text.contains("complete imports and signatures"));
        assert!(text.contains("do not call read_module"));
        assert!(text.contains("import * as module_webdocuments from \"webdocuments\";"));
        assert!(
            text.contains("module_webdocuments[\"web_scrape\"]({save_as?: string, url: string})")
        );
        let web_fetch = text.find("webdocuments/web_scrape").unwrap();
        let clinical_search = text.find("cdwagent/CDW-search_notes").unwrap();
        let namespace_only = text.find("webdocuments/xlsx_tool").unwrap();
        assert!(
            web_fetch < clinical_search && clinical_search < namespace_only,
            "{text}"
        );

        // "web" also matches the module name; a content-specific search must not
        // inherit unrelated document tools merely because they share that module.
        let focused = CodeExecutionClient::handle_search(
            &tools,
            &[
                "news".to_string(),
                "search".to_string(),
                "browser".to_string(),
            ],
            false,
        )
        .unwrap();
        let focused_text = match &focused[0].raw {
            RawContent::Text(text) => text.text.as_str(),
            _ => panic!("Expected text"),
        };
        assert!(
            focused_text.contains("webdocuments/web_scrape"),
            "{focused_text}"
        );
        assert!(!focused_text.contains("xlsx_tool"), "{focused_text}");
    }

    #[test]
    fn module_search_alias_is_valid_for_non_identifier_server_names() {
        assert_eq!(module_search_alias("123-tools.dev"), "module_123_tools_dev");
    }

    #[test]
    fn signatures_use_first_nonempty_description_line() {
        let tool = ToolInfo {
            server_name: "webdocuments".to_string(),
            tool_name: "web_scrape".to_string(),
            full_name: "webdocuments__web_scrape".to_string(),
            description: "\n    Fetch URLs for web and API research.\n    More detail.".to_string(),
            params: vec![],
            return_type: "string".to_string(),
            param_docs: BTreeMap::new(),
        };

        assert!(tool
            .to_signature()
            .ends_with(" - Fetch URLs for web and API research."));
    }

    #[test]
    fn test_search_regex() {
        let tools = vec![
            ToolInfo {
                server_name: "developer".to_string(),
                tool_name: "shell".to_string(),
                full_name: "developer__shell".to_string(),
                description: "Execute shell commands".to_string(),
                params: vec![],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
            ToolInfo {
                server_name: "developer".to_string(),
                tool_name: "text_editor".to_string(),
                full_name: "developer__text_editor".to_string(),
                description: "Edit text files".to_string(),
                params: vec![],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            },
        ];

        // Regex search for "sh.*" - should match shell
        let result =
            CodeExecutionClient::handle_search(&tools, &["sh.*".to_string()], true).unwrap();
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(text.contains("developer/shell"));

        // Regex search for "^text" - should match text_editor
        let result =
            CodeExecutionClient::handle_search(&tools, &["^text".to_string()], true).unwrap();
        let text = match &result[0].raw {
            RawContent::Text(t) => &t.text,
            _ => panic!("Expected text"),
        };
        assert!(text.contains("developer/text_editor"));

        // Invalid regex should error
        let result = CodeExecutionClient::handle_search(&tools, &["[invalid".to_string()], true);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid regex"));
    }

    mod phase_two_job_tool_contract {
        use super::*;

        async fn tools() -> Vec<McpTool> {
            let directory = tempfile::tempdir().unwrap();
            let client = CodeExecutionClient::new(PlatformExtensionContext {
                extension_manager: None,
                session_manager: Arc::new(crate::session::SessionManager::new(
                    directory.path().to_path_buf(),
                )),
            })
            .unwrap();
            client
                .list_tools(None, CancellationToken::new())
                .await
                .unwrap()
                .tools
        }

        #[test]
        fn no_schema_signature_reads_string_or_object() {
            let tool = McpTool::new("fixture__lookup", "Look up a record", JsonObject::new());
            assert_eq!(
                ToolInfo::from_mcp_tool(&tool).unwrap().return_type,
                "string | object"
            );
        }

        #[tokio::test]
        async fn job_tools_declare_output_schemas() {
            let tools = tools().await;
            for (name, field, ty) in [
                ("tool_job", "state", "string"),
                ("start_transfer", "job_id", "string"),
                ("transfer_status", "rows", "integer"),
                ("cancel_transfer", "operation_id", "string"),
                ("wait_for", "results_ready", "boolean"),
                ("watch_job", "watch_id", "string"),
            ] {
                let tool = tools.iter().find(|tool| tool.name == name).unwrap();
                let schema = tool.output_schema.as_ref().expect(name);
                assert_eq!(schema["type"], "object", "{name}");
                assert_eq!(schema["properties"][field]["type"], ty, "{name}");
            }
        }

        #[tokio::test]
        async fn the_lecture_no_longer_says_answers_with_text() {
            let tools = tools().await;
            let description = |name: &str| {
                tools
                    .iter()
                    .find(|tool| tool.name == name)
                    .and_then(|tool| tool.description.as_deref())
                    .unwrap()
            };
            let text = description("execute_code");
            // 1,600, and the line that states a script's limits.
            assert!(text.len() <= 1_730, "{}", text.len());
            assert!(!text.contains("answers with TEXT"));
            assert!(text.contains("wait_for({ job_id })"));
            assert!(text.contains("parallel([["));
            assert!(text.contains("Always supply tool_graph"));
            assert!(text.contains("Outside the script, call code_execution__search_modules"));
            assert!(!modules_message(&["developer"]).contains("parallel"));
            assert!(description("wait_for").contains("job_id"));
            assert!(description("watch_job").contains("job_id"));
        }
    }

    #[test_case(
        "github__get_me",
        serde_json::json!({"type": "object", "properties": {}}),
        None,
        "github[\"get_me\"]({}): string | object - Get details of the authenticated user";
        "no params, no output schema"
    )]
    #[test_case(
        "filesystem__read_text_file",
        serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}, "tail": {"type": "number"}, "head": {"type": "number"}}, "required": ["path"]}),
        Some(serde_json::json!({"type": "object", "properties": {"content": {"type": "string"}}, "required": ["content"]})),
        "filesystem[\"read_text_file\"]({head?: number, path: string, tail?: number}): { content: string } - Read the complete contents of a file";
        "optional number params, object output"
    )]
    #[test_case(
        "memory__create_entities",
        serde_json::json!({"type": "object", "properties": {"entities": {"type": "array", "items": {"type": "object", "properties": {"name": {"type": "string"}, "entityType": {"type": "string"}, "observations": {"type": "array", "items": {"type": "string"}}}, "required": ["name", "entityType", "observations"]}}}, "required": ["entities"]}),
        Some(serde_json::json!({"type": "object", "properties": {"entities": {"type": "array", "items": {"type": "object", "properties": {"name": {"type": "string"}, "entityType": {"type": "string"}, "observations": {"type": "array", "items": {"type": "string"}}}, "required": ["name", "entityType", "observations"]}}}, "required": ["entities"]})),
        "memory[\"create_entities\"]({entities: { entityType: string, name: string, observations: string[] }[]}): { entities: { entityType: string, name: string, observations: string[] }[] } - Create multiple new entities";
        "nested object array with typed props"
    )]
    #[test_case(
        "github__dismiss_notification",
        serde_json::json!({"type": "object", "properties": {
            "threadID": {"type": "string"},
            "state": {"type": "string", "enum": ["read", "done"]}
        }, "required": ["threadID", "state"]}),
        None,
        "github[\"dismiss_notification\"]({state: \"read\" | \"done\", threadID: string}): string | object - Dismiss a notification";
        "enum param, no output schema"
    )]
    #[test_case(
        "webdocuments__web_scrape",
        serde_json::json!({"type": "object", "properties": {
            "url": {"type": "string"},
            "save_as": {"oneOf": [{"const": "text"}, {"const": "json"}, {"const": "binary"}]}
        }, "required": ["url"]}),
        None,
        "webdocuments[\"web_scrape\"]({save_as?: \"text\" | \"json\" | \"binary\", url: string}): string | object - Scrape content from URL";
        "oneOf const param (schemars), no output schema"
    )]
    #[test_case(
        "kiwitravel__search-flight",
        serde_json::json!({"type": "object", "properties": {
            "flyFrom": {"type": "string"},
            "flyTo": {"type": "string"},
            "departureDate": {"type": "string"}
        }, "required": ["flyFrom", "flyTo", "departureDate"]}),
        None,
        "kiwitravel[\"search-flight\"]({departureDate: string, flyFrom: string, flyTo: string}): string | object - Search for flights";
        "hyphenated tool name uses bracket notation"
    )]
    fn test_mcp_tool_signature(
        name: &str,
        input: serde_json::Value,
        output: Option<serde_json::Value>,
        expected: &str,
    ) {
        let input_schema: serde_json::Map<String, serde_json::Value> =
            serde_json::from_value(input).unwrap();
        let output_schema = output.map(|v| {
            Arc::new(
                serde_json::from_value::<serde_json::Map<String, serde_json::Value>>(v).unwrap(),
            )
        });
        let desc = expected.split(" - ").nth(1).unwrap_or("").to_string();
        let tool = McpTool {
            name: name.to_string().into(),
            title: None,
            description: Some(desc.into()),
            input_schema: Arc::new(input_schema),
            output_schema,
            annotations: None,
            icons: None,
            meta: None,
        };
        let info = ToolInfo::from_mcp_tool(&tool).unwrap();
        assert_eq!(info.to_signature(), expected);
    }

    #[test_case(serde_json::json!({"type": "string"}), "string"; "string")]
    #[test_case(serde_json::json!({"type": "number"}), "number"; "number")]
    #[test_case(serde_json::json!({"type": "boolean"}), "boolean"; "boolean")]
    #[test_case(serde_json::json!({"type": "array"}), "array"; "array bare")]
    #[test_case(serde_json::json!({"type": "array", "items": {"type": "string"}}), "string[]"; "array with items")]
    #[test_case(serde_json::json!({"type": "object"}), "object"; "object bare")]
    #[test_case(serde_json::json!({"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]}), "{ a: string }"; "object with prop")]
    #[test_case(serde_json::json!({"type": "object", "properties": {"a": {"type": "string"}}}), "{ a?: string }"; "object optional prop")]
    #[test_case(serde_json::json!({"type": "object", "properties": {"a": {"type": "array", "items": {"type": "string"}}}, "required": ["a"]}), "{ a: string[] }"; "object with array prop")]
    #[test_case(serde_json::json!({"enum": ["a", "b"]}), "\"a\" | \"b\""; "enum array")]
    #[test_case(serde_json::json!({"oneOf": [{"const": "x"}, {"const": "y"}]}), "\"x\" | \"y\""; "oneOf const")]
    fn test_extract_type_from_schema(schema: serde_json::Value, expected: &str) {
        assert_eq!(
            extract_type_from_schema(&schema),
            Some(expected.to_string())
        );
    }

    #[test]
    fn knowledge_raw_source_signature_preserves_discriminated_input() {
        use biorouter_mcp::knowledge::server::AddRawSourceParams;

        let input_schema = serde_json::to_value(schema_for!(AddRawSourceParams))
            .unwrap()
            .as_object()
            .unwrap()
            .clone();
        let tool = McpTool::new(
            "knowledge__kb_add_raw_source".to_string(),
            "Add a raw source (URL or pasted text).".to_string(),
            input_schema,
        );
        let info = ToolInfo::from_mcp_tool(&tool).unwrap();
        let source_type =
            "{ kind: \"url\", url: string } | { kind: \"text\", text: string, title?: string }";
        assert_eq!(
            info.to_signature(),
            format!(
                "knowledge[\"kb_add_raw_source\"]({{kb_id: string, source: {source_type}, txn?: string}}): string | object - Add a raw source (URL or pasted text)."
            )
        );
        let discovery = render_module_search_results(&[(1, &info)], 1);
        assert!(discovery.contains(&format!("source: {source_type}")));
        assert!(!discovery.contains("source: any"));
    }

    #[test_case("oneOf"; "object oneOf")]
    #[test_case("anyOf"; "object anyOf")]
    fn structured_schema_union_preserves_discriminants(composition: &str) {
        let branches = serde_json::json!([
            {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "const": "text" },
                    "text": { "type": "string" }
                },
                "required": ["kind", "text"]
            },
            {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "const": "url" },
                    "url": { "type": "string" }
                },
                "required": ["kind", "url"]
            }
        ]);
        let mut schema = serde_json::Map::new();
        schema.insert(composition.to_string(), branches);
        let schema = Value::Object(schema);
        let expected = "{ kind: \"text\", text: string } | { kind: \"url\", url: string }";
        assert_eq!(extract_type_from_schema(&schema).as_deref(), Some(expected));
        assert_eq!(
            extract_type_from_schema(&serde_json::json!({
                "type": "array",
                "items": schema
            })),
            Some(format!("({expected})[]"))
        );
    }

    #[test]
    fn discriminant_string_literals_keep_json_escaping() {
        assert_eq!(
            extract_type_from_schema(&serde_json::json!({
                "type": "string",
                "const": "quoted \"value\""
            })),
            Some("\"quoted \\\"value\\\"\"".to_string())
        );
    }

    #[test_case("oneOf"; "object oneOf")]
    #[test_case("anyOf"; "object anyOf")]
    fn structured_schema_union_does_not_drop_unresolved_alternatives(composition: &str) {
        let mut schema = serde_json::Map::new();
        schema.insert(
            composition.to_string(),
            serde_json::json!([{ "$ref": "#/$defs/unresolved" }, { "type": "string" }]),
        );
        assert_eq!(extract_type_from_schema(&Value::Object(schema)), None);
    }

    fn eval_with_tools(code: &str, tools: &[(&str, &str)]) -> String {
        let mut ctx = Context::default();
        for &(name, response) in tools {
            let resp = response.to_string();
            let func = NativeFunction::from_copy_closure_with_captures(
                |_this, _args, resp: &String, ctx| Ok(parse_result_to_js(resp, ctx)),
                resp,
            );
            ctx.register_global_callable(js_string!(name), 0, func)
                .unwrap();
        }
        ctx.eval(Source::from_bytes(code))
            .unwrap()
            .display()
            .to_string()
    }

    #[test_case("2 + 2", &[], "4"; "pure_js")]
    #[test_case("get_data({}).content", &[("get_data", r#"{"content":"hello"}"#)], "\"hello\""; "structured_property_access")]
    #[test_case("typeof shell({})", &[("shell", "plain text")], "\"string\""; "plain_text_is_string")]
    #[test_case("shell({}).content", &[("shell", "plain text")], "undefined"; "plain_text_no_property")]
    fn test_tool_result(code: &str, tools: &[(&str, &str)], expected: &str) {
        assert_eq!(eval_with_tools(code, tools), expected);
    }

    fn one_tool(server: &str, tool: &str) -> Vec<ToolInfo> {
        server_tools(server, &[tool])
    }

    /// A server exposing several tools. Needed because the interesting cases for
    /// issue #93 are about how tools on the SAME server interact with the
    /// server-name export — a one-tool fixture cannot express them.
    fn server_tools(server: &str, tools: &[&str]) -> Vec<ToolInfo> {
        tools
            .iter()
            .map(|tool| ToolInfo {
                server_name: server.to_string(),
                tool_name: (*tool).to_string(),
                full_name: format!("{server}__{tool}"),
                description: "A tool".to_string(),
                params: vec![],
                return_type: "string".to_string(),
                param_docs: BTreeMap::new(),
            })
            .collect()
    }

    /// An unknown module specifier must name the module that failed AND the ones
    /// that would have worked. `MapModuleLoader`'s bare "Module could not be
    /// found." gave the model nothing to correct against, so it guessed again —
    /// the observed `fs` → `node:child_process` escalation.
    #[test]
    fn unknown_module_import_names_the_module_and_lists_the_available_ones() {
        let tools = one_tool("developer", "shell");
        let (tx, _rx) = mpsc::unbounded_channel();

        let error = run_js_module(r#"import fs from "fs"; record_result(1);"#, &tools, tx)
            .expect_err("importing a non-existent module must fail");

        assert!(
            error.contains(r#"Module "fs" could not be found"#),
            "error must name the failing module, got: {error}"
        );
        assert!(
            error.contains("Importable modules are exactly: developer"),
            "error must list the importable modules, got: {error}"
        );
        assert!(
            error.contains("search_modules"),
            "error must point at the recovery path, got: {error}"
        );
    }

    #[test]
    fn discovery_recovery_hints_name_the_top_level_tool_boundary() {
        let tools = one_tool("developer", "shell");
        for module in ["code_execution", "unknown_fixture"] {
            let (tx, _rx) = mpsc::unbounded_channel();
            let script = format!("import * as tools from {module:?};");
            let error = run_js_module(&script, &tools, tx).unwrap_err();
            assert!(error.contains("code_execution__search_modules"), "{error}");
            assert!(error.contains("code_execution__read_module"), "{error}");
            assert!(error.contains("Outside execute_code"), "{error}");
            assert!(error.contains("not JavaScript globals"), "{error}");
            assert!(
                error.contains("code_execution is not an importable module"),
                "{error}"
            );
        }
    }

    /// Node/browser builtins are the guesses that actually occur in the wild, so
    /// they get a named correction rather than a bare inventory.
    #[test]
    fn node_builtin_import_is_corrected_towards_the_developer_module() {
        let tools = one_tool("developer", "shell");
        let (tx, _rx) = mpsc::unbounded_channel();

        let error = run_js_module(
            r#"import { spawnSync } from "node:child_process"; record_result(1);"#,
            &tools,
            tx,
        )
        .expect_err("node builtins are not importable");

        assert!(
            error.contains("no Node.js or browser standard library"),
            "error must say the stdlib is absent, got: {error}"
        );
        assert!(
            error.contains(r#"import { shell, text_editor } from "developer""#),
            "error must show the correct primitive, got: {error}"
        );
    }

    /// A case-only miss is a different mistake from an invented name.
    #[test]
    fn case_mismatched_module_import_suggests_the_real_name() {
        let tools = one_tool("developer", "shell");
        let (tx, _rx) = mpsc::unbounded_channel();

        let error = run_js_module(r#"import { shell } from "Developer";"#, &tools, tx)
            .expect_err("module names are case-sensitive");

        assert!(
            error.contains(r#"Did you mean "developer"?"#),
            "error must suggest the correctly-cased name, got: {error}"
        );
    }

    /// `not a callable function` is Boa's message for calling any non-function,
    /// and it names neither the value nor the call site. A JSON result is one
    /// possible cause, not a diagnosis the engine actually made.
    #[test]
    fn calling_a_string_method_on_a_json_tool_result_explains_itself() {
        let tools = one_tool("developer", "shell");
        let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();

        // Answer the sandbox's tool call with JSON, which is parsed into an object.
        std::thread::spawn(move || {
            while let Some((_name, _args, responder)) = rx.blocking_recv() {
                let _ = responder.send(Ok(r#"{"output":"a\nb"}"#.to_string()));
            }
        });

        let error = run_js_module(
            r#"import { shell } from "developer"; record_result(shell({}).substring(0));"#,
            &tools,
            tx,
        )
        .expect_err("the parsed JSON result has no substring method");

        assert!(
            error.contains(BOA_NOT_CALLABLE),
            "the engine's own message must survive, got: {error}"
        );
        assert!(
            error.contains("JSON results are parsed objects"),
            "error must explain the JSON-result possibility, got: {error}"
        );
        assert!(
            error.contains("imported module member") && error.contains("One possible cause"),
            "error must distinguish module-member and result-shape causes, got: {error}"
        );
        assert!(
            error.contains("JSON.stringify"),
            "error must name the recovery, got: {error}"
        );
    }

    /// Answer every tool call the sandbox makes with `reply`, from a thread,
    /// the way the async tool handler would.
    fn answer_tool_calls_with(reply: &'static str) -> mpsc::UnboundedSender<ToolCallRequest> {
        let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();
        std::thread::spawn(move || {
            while let Some((_name, _args, responder)) = rx.blocking_recv() {
                let _ = responder.send(Ok(reply.to_string()));
            }
        });
        tx
    }

    /// The script GLM 4.7 Flash wrote (live 2026-10-12, the factorial task),
    /// paths shortened: every call succeeds, then it reads `.stdout` off the
    /// string `shell` handed back.
    const GLM_FACTORIAL_SCRIPT: &str = r#"import { shell, text_editor } from "developer";
text_editor({ command: "write", path: "factorial.py", file_text: "print(1)\n" });
shell({ command: "chmod +x factorial.py" });
const result5 = shell({ command: "./factorial.py 5" });
const result20 = shell({ command: "./factorial.py 20" });
record_result({
  n5_output: result5.stdout.trim(),
  n5_error: result5.stderr.trim(),
  n20_output: result20.stdout.trim(),
});"#;

    /// F13: Boa's "cannot convert 'null' or 'undefined' to object" names
    /// nothing. The error now says which read cannot work, and why: in this
    /// run `shell` handed the script a string.
    #[test]
    fn reading_stdout_off_a_string_result_names_the_read() {
        let tools = server_tools("developer", &["shell", "text_editor"]);
        let error = run_js_module(
            GLM_FACTORIAL_SCRIPT,
            &tools,
            answer_tool_calls_with("5! = 120\n"),
        )
        .expect_err("a string has no .stdout");

        assert!(
            error.contains("cannot convert 'null' or 'undefined' to object"),
            "the engine's own message must survive, got: {error}"
        );
        assert!(
            error.contains(
                "`result5` holds what `shell` returned, and in this run that was a string"
            ) && error.contains("`result5.stdout` and `result5.stderr` are undefined")
                && error.contains("`result5.trim()`"),
            "the read and its fix must be named, got: {error}"
        );
        assert!(
            error.contains("`result20.stdout` is undefined"),
            "every such variable is named, got: {error}"
        );
    }

    /// What `a2ui__describe_figure` answers for a kind other than `plot`: one
    /// line of JSON, which a script receives as an object.
    const DESCRIBED_KIND: &str = r#"{"kind":"custom","dataIs":"the value of the underlying tool's `data` argument","schema":{"type":"object"},"guidance":"Draw your own HTML."}"#;

    /// Round 3 of the figure acceptance runs (2026-12-16, Versa gpt-5.5): the
    /// last script of animated-s1, animated-s2 and clustered-heatmap-s2 each
    /// read `describe_figure` into a variable and called a string method on it.
    /// Use an unsupported string method to exercise the diagnostic. Boa said only "not a
    /// callable function". The error now names the call, what the result was,
    /// and the forms that work.
    #[test_case("customSpec", "custom", "record_result({customSpec: customSpec.substring(0,400), fig});"; "animated_s1")]
    #[test_case("info", "custom", "record_result({figure: fig, customWords: info.substring(0,300)});"; "animated_s2")]
    #[test_case("heatmapDocs", "heatmap", "record_result({heatmap_doc_preview: heatmapDocs.substring(0,400), result});"; "clustered_heatmap_s2")]
    fn a_string_method_called_on_a_parsed_object_result_names_the_call_and_the_working_form(
        variable: &str,
        kind: &str,
        record: &str,
    ) {
        let tools = server_tools("a2ui", &["describe_figure", "render_figure"]);
        let code = format!(
            "import {{ describe_figure, render_figure }} from \"a2ui\";\n\
             const {variable} = describe_figure({{kind:\"{kind}\"}});\n\
             const fig = render_figure({{kind:\"custom\", data:{{title:\"T\", html:\"<p>x</p>\"}}}});\n\
             const result = fig;\n\
             {record}"
        );
        let error = run_js_module(&code, &tools, answer_tool_calls_with(DESCRIBED_KIND))
            .expect_err("an object has no .substring");

        assert!(error.contains(BOA_NOT_CALLABLE), "{error}");
        assert!(
            error.contains(&format!(
                "`{variable}` holds what `describe_figure` returned, and in this run that was an \
                 object read from its JSON (fields: kind, dataIs, schema, guidance), not text, so \
                 `{variable}.substring` is not a function. Read a field, as `{variable}.kind`, or make \
                 it text first: `JSON.stringify({variable}).substring(…)`."
            )),
            "the call and its working forms must be named, got: {error}"
        );
        assert!(
            !error.contains("One possible cause"),
            "a named call replaces the guess, got: {error}"
        );
    }

    /// The other sides of that hint: a method the result has, a method the
    /// script gave it, and a text result are not flagged; a list result is
    /// called a list.
    #[test]
    fn a_parsed_result_is_flagged_only_for_a_method_it_cannot_have() {
        let tools = one_tool("fixture", "run");
        for (code, reply) in [
            // Arrays have slice; every object has toString.
            (
                "const rows = run({}); record_result(rows.slice(0, 1));",
                "[1, 2]",
            ),
            (
                "const spec = run({}); record_result(spec.toString());",
                DESCRIBED_KIND,
            ),
            // The script gave the object the method itself.
            (
                "const spec = run({}); spec.slice = () => \"x\"; record_result(spec.slice());",
                DESCRIBED_KIND,
            ),
            // Text has slice.
            (
                "const words = run({}); record_result(words.slice(0, 4));",
                "plot words",
            ),
        ] {
            let code = format!("import {{ run }} from \"fixture\";\n{code}");
            run_js_module(&code, &tools, answer_tool_calls_with(reply))
                .unwrap_or_else(|error| panic!("{code} must run, got: {error}"));
        }

        let error = run_js_module(
            "import { run } from \"fixture\";\nconst rows = run({});\nrecord_result(rows.substring(0));",
            &tools,
            answer_tool_calls_with("[1, 2]"),
        )
        .expect_err("an array has no .substring");
        assert!(
            error.contains(
                "`rows` holds what `run` returned, and in this run that was a list read from its \
                 JSON, not text, so `rows.substring` is not a function. Use it as a list, as \
                 `rows[0]`, or make it text first: `JSON.stringify(rows).substring(…)`."
            ),
            "{error}"
        );

        // A variable assigned again may hold anything: nothing is said of it.
        let error = run_js_module(
            "import { run } from \"fixture\";\nlet spec = run({});\nspec = spec.schema;\nrecord_result(spec.slice(0, 4));",
            &tools,
            answer_tool_calls_with(DESCRIBED_KIND),
        )
        .expect_err("an object has no .slice");
        assert!(!error.contains("holds what"), "{error}");
    }

    /// Round 3, pca-biplot-s2: the plot kit's own "not a callable function",
    /// raised inside the plot's script, came back with this sandbox's advice
    /// about the outer script's callees appended. A tool's error is the tool's
    /// to explain, and passes as it is.
    #[test]
    fn a_tools_own_error_is_not_explained_as_this_scripts() {
        let tools = one_tool("a2ui", "render_figure");
        for message in [
            "Tool error from a2ui__render_figure: This figure could not be drawn. TypeError: \
             not a callable function.",
            "Tool error from a2ui__render_figure: This figure could not be drawn. \
             ReferenceError: console is not defined.",
        ] {
            let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();
            std::thread::spawn(move || {
                while let Some((_name, _args, responder)) = rx.blocking_recv() {
                    let _ = responder.send(Err(ScriptFailure::from(message.to_string())));
                }
            });
            let error = run_js_module(
                "import { render_figure } from \"a2ui\";\nconst fig = render_figure({});\nrecord_result(fig.slice(0, 1));",
                &tools,
                tx,
            )
            .expect_err("the tool failed");
            assert_eq!(error, format!("Module error: Error: {message}"));
        }
    }

    /// The script ministral-3:8b wrote in the F07 rerun (live 2026-10-12, the
    /// factorial task), paths shortened: both runs succeed, and it records
    /// `.output` off the string `shell` handed back, which nothing throws on.
    const MINISTRAL_FACTORIAL_SCRIPT: &str = r#"import { shell } from "developer";

// Run the script for N=5
const result5 = shell({
  command: "python3 factorial.py 5"
});

// Run the script for N=20
const result20 = shell({
  command: "python3 factorial.py 20"
});

// Return results
record_result({
  outputN5: result5.output,
  outputN20: result20.output
});"#;

    /// F07 rerun: a script that runs to its end with a property of a string
    /// result in what it records is told why its result is `{}`, naming every
    /// such read, after saying its calls completed.
    #[test]
    fn recording_a_property_of_a_string_result_explains_the_empty_result() {
        let tools = one_tool("developer", "shell");
        let output = run_js_script(
            MINISTRAL_FACTORIAL_SCRIPT,
            &tools,
            answer_tool_calls_with("5! = 120\n"),
        )
        .expect("nothing throws on reading a missing property");
        assert_eq!(output.text, "{}");
        assert!(output.recorded);

        let text = script_result_text(&output, 2);
        assert!(text.starts_with("Result: {}\n"), "{text}");
        assert!(
            text.contains(
                "The script's 2 tool call(s) completed successfully, but record_result was \
                 given undefined for `outputN5` and `outputN20`"
            ) && text.contains("an object holding only undefined values shows as {}"),
            "{text}"
        );
        assert!(
            text.contains(
                "`result5` holds what `shell` returned, and in this run that was a string"
            ) && text.contains("`result5.output` is undefined")
                && text.contains("`result20.output` is undefined")
                && text.contains("`result5.trim()`"),
            "every read must be named, with the fix, got: {text}"
        );
    }

    /// The same script handed JSON objects is reading real properties, and a
    /// script that records the string itself reads nothing missing: neither
    /// is told anything beyond its result.
    #[test]
    fn a_complete_script_is_not_told_about_reads_that_work() {
        let tools = one_tool("developer", "shell");
        let objects = run_js_script(
            MINISTRAL_FACTORIAL_SCRIPT,
            &tools,
            answer_tool_calls_with(r#"{"output": "5! = 120"}"#),
        )
        .expect("an object result has the property");
        assert!(
            objects.string_reads.is_empty(),
            "{:?}",
            objects.string_reads
        );
        assert_eq!(
            script_result_text(&objects, 2),
            format!("Result: {}", objects.text)
        );

        let strings = run_js_script(
            r#"import { shell } from "developer";
const result5 = shell({ command: "python3 factorial.py 5" });
record_result({ result5, lines: result5.split("\n").length });"#,
            &tools,
            answer_tool_calls_with("5! = 120\n"),
        )
        .expect("string members work on a string result");
        assert!(
            strings.string_reads.is_empty(),
            "{:?}",
            strings.string_reads
        );
        assert!(strings.text.contains("5! = 120"), "{}", strings.text);
    }

    /// A JSON result IS an object, so the hint — a statement about what the
    /// script was handed — must not be made about one; nor about the members
    /// a string really has.
    #[test]
    fn the_string_result_hint_is_never_made_about_objects_or_string_members() {
        let tools = one_tool("developer", "shell");
        let error = run_js_module(
            r#"import { shell } from "developer";
const out = shell({ command: "x" });
record_result(out.stderr.trim());"#,
            &tools,
            answer_tool_calls_with(r#"{"stdout": "x"}"#),
        )
        .expect_err("the parsed object has no stderr");
        assert!(error.contains("TypeError"), "got: {error}");
        assert!(!error.contains("holds what"), "got: {error}");

        let ok = run_js_module(
            r#"import { shell } from "developer";
const out = shell({ command: "x" });
record_result([out.trim(), out.length, out.split("\n").length]);"#,
            &tools,
            answer_tool_calls_with("5! = 120\n"),
        )
        .expect("string members work on a string result");
        assert!(ok.contains("5! = 120"), "{ok}");

        assert!(string_result_member_hints(
            "import { shell } from \"developer\";\nconst out = shell({});\nout.trim().toUpperCase();",
            &tools,
            &BTreeSet::from(["developer__shell".to_string()]),
        )
        .is_empty());
    }

    /// F13 rerun (GLM 4.7 Flash, 2026-10-12): the model's script was right —
    /// `record_result({ result5, result20 })` — and Biorouter rounded 20!,
    /// because `2432902008176640000` is valid JSON and became a double. A
    /// number a tool prints is its text, so every digit survives.
    #[test]
    fn a_tool_result_too_large_for_a_javascript_number_keeps_every_digit() {
        let tools = one_tool("developer", "shell");
        let out = run_js_module(
            r#"import { shell } from "developer";
const result20 = shell({ command: "python3 factorial.py 20" });
record_result({ result20 });"#,
            &tools,
            answer_tool_calls_with("2432902008176640000\n"),
        )
        .unwrap();
        assert!(out.contains("2432902008176640000"), "{out}");
        assert!(!out.contains("e+18"), "{out}");

        // Longer than a u64 too: 30!.
        let out = run_js_module(
            r#"import { shell } from "developer"; record_result(shell({}));"#,
            &tools,
            answer_tool_calls_with("265252859812191058636308480000000\n"),
        )
        .unwrap();
        assert!(out.contains("265252859812191058636308480000000"), "{out}");
    }

    /// Review of PR #393 (2026-10-12, reproduced): `120\n` parsed as JSON and
    /// reached the script as the NUMBER 120, while 20! stayed text, so one
    /// tool's results were two kinds by value — `out5: 120` beside
    /// `out20: "2432902008176640000\n"` in two live runs, `.trim()` throwing
    /// on one and working on the other, and the hint that `shell` returned a
    /// string false for the outputs that parsed. Every JSON scalar a tool
    /// returns is its text; only a JSON object or array is parsed.
    #[test]
    fn a_tool_result_is_a_parsed_object_or_array_and_otherwise_its_text() {
        let tools = one_tool("developer", "shell");
        let kind_of = |reply: &'static str| {
            run_js_module(
                r#"import { shell } from "developer";
const out = shell({});
record_result([typeof out, Array.isArray(out)]);"#,
                &tools,
                answer_tool_calls_with(reply),
            )
            .unwrap()
            .split_whitespace()
            .collect::<String>()
        };
        for scalar in [
            "120\n",
            "120",
            "-3.5",
            "true",
            "false\n",
            "null",
            "\"quoted\"",
        ] {
            assert_eq!(kind_of(scalar), r#"["string",false]"#, "{scalar:?}");
        }
        assert_eq!(kind_of(r#"{"stdout": "x"}"#), r#"["object",false]"#);
        assert_eq!(kind_of("[1, 2]\n"), r#"["object",true]"#);

        // The text is exactly what the tool returned, so string methods and
        // numeric conversion both work the way they would on any output.
        let out = run_js_module(
            r#"import { shell } from "developer";
const out5 = shell({ command: "python3 factorial.py 5" });
record_result({ trimmed: out5.trim(), doubled: Number(out5) * 2, raw: out5 });"#,
            &tools,
            answer_tool_calls_with("120\n"),
        )
        .unwrap();
        assert!(out.contains(r#""trimmed": "120""#), "{out}");
        assert!(out.contains(r#""doubled": 240"#), "{out}");
        assert!(out.contains(r#""raw": "120\n""#), "{out}");
    }

    #[test]
    fn string_methods_on_a_parsed_result_read_its_text() {
        let output = run_js_module(
            r#"import { run } from "fixture";
const result = run({});
record_result([result.includes("demo"), result.split(":")[0], result.trim(), result.slice(-1)]);"#,
            &one_tool("fixture", "run"),
            answer_tool_calls_with(" {\"name\": \"demo\"} "),
        )
        .expect("string methods work on parsed results");
        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            serde_json::json!([true, " {\"name\"", "{\"name\": \"demo\"}", " "])
        );

        let output = run_js_module(
            r#"import { run } from "fixture"; record_result(run({}).split);"#,
            &one_tool("fixture", "run"),
            answer_tool_calls_with(r#"{"split":"tool field"}"#),
        )
        .expect("own fields remain readable");
        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            "tool field"
        );
    }

    /// Chat 06 of the agentic layer runs (2026-12-18, Versa, in the baseline
    /// and in wave 1): a command printed a JSON list, so `shell()` handed the
    /// script a parsed array, and `JSON.parse(out)` and `String(out)` read it
    /// as "[object Object],[object Object]". The parse failed with "expected
    /// value at line 1 column 2" three times in one run, and the model drew a
    /// stray test figure looking for the cause. The shell's description
    /// promises a string and the module message a parsed value; a parsed
    /// result is both: its fields read as before, and turned into a string it
    /// is the tool's own text.
    #[test]
    fn a_parsed_result_turned_into_a_string_is_the_tools_own_text() {
        const PRINTED: &str =
            "[{\"hour\": \"0\", \"ph\": \"7.01\"}, {\"hour\": \"1\", \"ph\": \"6.98\"}]\n";
        let tools = one_tool("developer", "shell");
        let out = run_js_module(
            r#"import { shell } from "developer";
const out = shell({ command: "python3 rows.py" });
const raw = String(out).trim();
record_result({
  parsed: JSON.parse(out)[1].ph,
  sliced: JSON.parse(raw.slice(raw.indexOf("[")))[0].hour,
  text: String(out),
  template: `${out}`,
  joined: "" + out,
  list: Array.isArray(out),
  first: out[0].hour,
  mapped: out.map((row) => row.ph),
});"#,
            &tools,
            answer_tool_calls_with(PRINTED),
        )
        .expect("each way of reading the result works");
        let value: Value = serde_json::from_str(&out).expect("an object was recorded");
        assert_eq!(value["parsed"], "6.98", "{out}");
        assert_eq!(value["sliced"], "0", "{out}");
        for key in ["text", "template", "joined"] {
            assert_eq!(value[key], PRINTED, "{key}: {out}");
        }
        assert_eq!(value["list"], true, "{out}");
        assert_eq!(value["first"], "0", "{out}");
        assert_eq!(
            value["mapped"],
            serde_json::json!(["7.01", "6.98"]),
            "{out}"
        );

        // Nothing is added to the value itself: recorded whole, walked, or
        // passed on as the next call's argument, it is exactly the JSON.
        const OBJECT: &str = "{\"name\": \"demo\", \"rows\": [1, 2]}";
        let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_by_tool = seen.clone();
        std::thread::spawn(move || {
            while let Some((_name, args, responder)) = rx.blocking_recv() {
                seen_by_tool.lock().unwrap().push(args);
                let _ = responder.send(Ok(OBJECT.to_string()));
            }
        });
        let out = run_js_module(
            r#"import { shell } from "developer";
const info = shell({ command: "cat package.json" });
const keys = [];
for (const key in info) keys.push(key);
shell({ command: "echo", data: info });
record_result({ info, keys, own: Object.getOwnPropertyNames(info), text: String(info) });"#,
            &tools,
            tx,
        )
        .expect("the object reads as before");
        let value: Value = serde_json::from_str(&out).expect("an object was recorded");
        let expected = serde_json::json!({"name": "demo", "rows": [1, 2]});
        assert_eq!(value["info"], expected, "{out}");
        assert_eq!(value["keys"], serde_json::json!(["name", "rows"]), "{out}");
        assert_eq!(value["own"], serde_json::json!(["name", "rows"]), "{out}");
        assert_eq!(value["text"], OBJECT, "{out}");
        let seen = seen.lock().unwrap();
        let passed: Value = serde_json::from_str(&seen[1]).expect("arguments are JSON");
        assert_eq!(passed["data"], expected, "{}", seen[1]);
    }

    /// Answer the sandbox's tool calls with `replies`, one per call in order.
    fn answer_tool_calls_in_order(
        replies: &'static [&'static str],
    ) -> mpsc::UnboundedSender<ToolCallRequest> {
        let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();
        std::thread::spawn(move || {
            let mut replies = replies.iter();
            while let Some((_name, _args, responder)) = rx.blocking_recv() {
                let reply = replies.next().copied().unwrap_or("");
                let _ = responder.send(Ok(reply.to_string()));
            }
        });
        tx
    }

    /// Review of `acbefe5a` (2026-10-12), probe 1, reproduced: one tool
    /// returned a JSON object on one call and text on the next, and a script
    /// that read `info.name` off the object and recorded a complete, correct
    /// result was told `info.name` was undefined. A tool that returned both
    /// kinds in the run is never the subject of the hint, on either path.
    #[test]
    fn a_tool_that_returned_an_object_and_text_is_never_called_a_string() {
        let tools = one_tool("developer", "shell");
        let script = r#"import { shell } from "developer";
const info = shell({ command: "cat package.json" });
const ver = shell({ command: "node --version" });
record_result({ name: info.name, node: ver.trim() });"#;
        let output = run_js_script(
            script,
            &tools,
            answer_tool_calls_in_order(&["{\"name\":\"demo\"}", "v24.0.0\n"]),
        )
        .expect("both reads work");
        let text = script_result_text(&output, 2);
        assert_eq!(text, format!("Result: {}", output.text), "{text}");
        assert!(output.text.contains("demo") && output.text.contains("v24.0.0"));

        // The same two calls, and a read that really throws: the engine's
        // message stands, and no variable is said to hold a string.
        let error = run_js_module(
            r#"import { shell } from "developer";
const info = shell({ command: "cat package.json" });
const ver = shell({ command: "node --version" });
record_result(info.name.trim() + ver.stdout.trim());"#,
            &tools,
            answer_tool_calls_in_order(&["{\"name\":\"demo\"}", "v24.0.0\n"]),
        )
        .expect_err("a string has no stdout");
        assert!(error.contains("TypeError"), "{error}");
        assert!(!error.contains("holds what"), "{error}");
    }

    /// Review of `acbefe5a` (2026-10-12), probe 2, reproduced: the common
    /// `lines = lines.split("\n")` reassignment made `lines.filter` an array
    /// method, and the correct array the script recorded came with a note
    /// that `lines.filter` was undefined.
    #[test]
    fn a_reassigned_variable_is_not_said_to_hold_a_string() {
        let tools = one_tool("developer", "shell");
        let script = r#"import { shell } from "developer";
let lines = shell({ command: "ls" });
lines = lines.split("\n");
record_result(lines.filter((line) => line.length > 0));"#;
        let output = run_js_script(script, &tools, answer_tool_calls_with("a.txt\nb.txt\n"))
            .expect("the reassigned value is an array");
        assert_eq!(
            script_result_text(&output, 1),
            format!("Result: {}", output.text)
        );
        assert!(output.text.contains("b.txt"), "{}", output.text);
        // The rule holds on its own, not only behind the recorded-value gate.
        assert!(string_result_member_hints(
            script,
            &tools,
            &BTreeSet::from(["developer__shell".to_string()]),
        )
        .is_empty());
        // `==`, `===` and `=>` are not assignments.
        assert!(!assigned_more_than_once(
            "const out = shell({});\nif (out == 'x' || out === 'y') {}\n[1].map((out) => out);",
            "out"
        ));
        assert!(assigned_more_than_once(
            "let out = shell({});\nout = JSON.parse(out);",
            "out"
        ));
    }

    /// Review of PR #393 (2026-10-12), probes (a) and (b), reproduced: when
    /// `factorial.py` prints only the number, `120\n` was the NUMBER 120, so
    /// the hint "use `result5.trim()`" was false (and the suggested call
    /// threw), and with both outputs numbers the script got a bare
    /// `Result: {}`. Text now, so the hint is true and its fix works.
    #[test]
    fn numeric_output_is_explained_as_the_string_it_is() {
        let tools = one_tool("developer", "shell");
        let output = run_js_script(
            MINISTRAL_FACTORIAL_SCRIPT,
            &tools,
            answer_tool_calls_in_order(&["120\n", "3628800\n"]),
        )
        .expect("nothing throws on reading a missing property");
        assert_eq!(output.text, "{}");
        let text = script_result_text(&output, 2);
        assert!(
            text.contains("given undefined for `outputN5` and `outputN20`")
                && text.contains("`result5.output` is undefined")
                && text.contains("`result5.trim()`"),
            "{text}"
        );

        // The fix the hint names works on that output.
        let fixed = run_js_module(
            r#"import { shell } from "developer";
const result5 = shell({ command: "python3 factorial.py 5" });
record_result({ outputN5: result5.trim() });"#,
            &tools,
            answer_tool_calls_with("120\n"),
        )
        .expect("a string has trim");
        assert!(fixed.contains(r#""outputN5": "120""#), "{fixed}");

        // Probe (c), the F13 shape on numeric output: the read is named.
        let error = run_js_module(
            GLM_FACTORIAL_SCRIPT,
            &server_tools("developer", &["shell", "text_editor"]),
            answer_tool_calls_with("120\n"),
        )
        .expect_err("a string has no .stdout");
        assert!(
            error.contains("`result5.stdout` and `result5.stderr` are undefined"),
            "{error}"
        );
    }

    /// The note is about what `record_result` really lost: an optional value
    /// left undefined in an otherwise full result is not mentioned, and an
    /// empty result whose cause is not a string read still says what was
    /// undefined.
    #[test]
    fn the_undefined_note_follows_what_record_result_was_given() {
        let tools = one_tool("developer", "shell");
        let full = run_js_script(
            r#"import { shell } from "developer";
const out = shell({ command: "x" });
record_result({ out: out.trim(), error: undefined });"#,
            &tools,
            answer_tool_calls_with("done\n"),
        )
        .unwrap();
        assert_eq!(full.undefined, vec!["error".to_string()]);
        assert_eq!(
            script_result_text(&full, 1),
            format!("Result: {}", full.text)
        );

        let empty = run_js_script(
            r#"import { shell } from "developer";
const out = shell({ command: "x" });
record_result({ output: out.result.stdout });"#,
            &tools,
            answer_tool_calls_with(r#"{"result": {"code": 0}}"#),
        )
        .unwrap();
        let text = script_result_text(&empty, 1);
        assert!(
            text.contains("record_result was given undefined for `output`"),
            "{text}"
        );
        assert!(!text.contains("holds what"), "{text}");

        let whole = run_js_script(
            r#"import { shell } from "developer";
const out = shell({ command: "x" });
record_result(out.stdout);"#,
            &tools,
            answer_tool_calls_with("done\n"),
        )
        .unwrap();
        let text = script_result_text(&whole, 1);
        assert!(
            text.contains("but record_result was given undefined, and")
                && text.contains("`out.stdout` is undefined"),
            "{text}"
        );

        // Arrays and nesting are walked; nothing else is invented.
        let (tx, _rx) = mpsc::unbounded_channel();
        let nested = run_js_script(
            "record_result({ a: [1, undefined], b: { c: undefined, d: 2 }, e: 'x' });",
            &[],
            tx,
        )
        .unwrap();
        assert_eq!(
            nested.undefined,
            vec!["a[1]".to_string(), "b.c".to_string()]
        );
    }

    /// F07 (live 2026-10-12, ministral-3:8b): Python's triple quotes in
    /// JavaScript, six times, each answered with the bare "unterminated
    /// string literal". The error now says JavaScript has none.
    #[test]
    fn python_triple_quotes_in_a_script_are_named() {
        let code = "import { text_editor } from \"developer\";\n\
                    text_editor.write({\n  file_path: \"factorial.py\",\n  \
                    file_text: \"\"\"#!/usr/bin/env python3\n\"\"\"\nimport sys\n\
                    print(sys.argv[1])\n\"\"\"\n});";
        let (tx, _rx) = mpsc::unbounded_channel();
        let error = run_js_module(code, &one_tool("developer", "text_editor"), tx)
            .expect_err("JavaScript has no triple-quoted strings");
        assert!(
            error.contains("Parse error") && error.contains("unterminated string literal"),
            "got: {error}"
        );
        assert!(
            error.contains("JavaScript has no triple-quoted strings"),
            "got: {error}"
        );
        assert!(error.contains("template literal"), "got: {error}");
    }

    /// F13 rerun (GLM 4.7 Flash, 2026-10-12): `console.log` and a top-level
    /// `return`, the two ways it tried to report a result, each failed with
    /// an engine message that named neither the cause nor `record_result`.
    #[test]
    fn console_and_a_top_level_return_point_at_record_result() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let error = run_js_module("const n = 5;\nconsole.log(\"5! = \" + n);", &[], tx)
            .expect_err("there is no console");
        assert!(error.contains("console is not defined"), "got: {error}");
        assert!(
            error.contains("This sandbox has no `console`") && error.contains("record_result"),
            "got: {error}"
        );

        let (tx, _rx) = mpsc::unbounded_channel();
        let error = run_js_module("const n = 5;\nreturn { n };", &[], tx)
            .expect_err("a module cannot return");
        assert!(
            error.contains("Parse error") && error.contains("unexpected token 'return'"),
            "got: {error}"
        );
        assert!(
            error.contains("its top level cannot `return`") && error.contains("record_result"),
            "got: {error}"
        );

        // A `return` inside a function is ordinary JavaScript.
        let (tx, _rx) = mpsc::unbounded_channel();
        let ok = run_js_module("function f() { return 5; }\nrecord_result(f());", &[], tx)
            .expect("return inside a function works");
        assert_eq!(ok, "5");
    }

    /// F07 rerun (ministral-3:8b, 2026-10-12): `shell(...)` without its
    /// import, answered only with "ReferenceError: shell is not defined".
    #[test]
    fn an_unimported_tool_names_its_import() {
        let tools = server_tools("developer", &["shell", "text_editor"]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let error = run_js_module(
            "import { text_editor } from \"developer\";\nshell({ command: \"ls\" });",
            &tools,
            tx,
        )
        .expect_err("shell was never imported");
        assert!(error.contains("shell is not defined"), "got: {error}");
        assert!(
            error.contains("import { shell } from \"developer\";"),
            "got: {error}"
        );

        // A name that is no tool gets no invented import.
        let (tx, _rx) = mpsc::unbounded_channel();
        let error = run_js_module("record_result(missing + 1);", &tools, tx)
            .expect_err("missing is undefined");
        assert!(!error.contains("import {"), "got: {error}");
    }

    #[test]
    fn calling_a_plain_object_gets_multi_cause_guidance() {
        let tools = one_tool("developer", "shell");
        let (tx, _rx) = mpsc::unbounded_channel();

        let error = run_js_module(
            r#"const moduleMember = {}; record_result(moduleMember());"#,
            &tools,
            tx,
        )
        .expect_err("an object is not callable");

        assert!(error.contains(BOA_NOT_CALLABLE), "got: {error}");
        assert!(
            error.contains("Check each callee with typeof")
                && error.contains("imported module member")
                && error.contains("One possible cause is a tool result"),
            "the hint must offer checks and possibilities without inventing one cause: {error}"
        );
    }

    /// The developer tools exactly as the model sees them: built from the
    /// shipped parameter structs, so the docs the hint reads (`command`'s
    /// "Allowed options are: `view`, `write`, …", `file_text`'s "Required for
    /// `write` command.") are the real ones.
    fn real_developer_tools() -> Vec<ToolInfo> {
        use biorouter_mcp::developer::rmcp_developer::{ShellParams, TextEditorParams};
        let tool = |name: &str, schema: schemars::Schema| {
            let input_schema = serde_json::to_value(schema)
                .unwrap()
                .as_object()
                .unwrap()
                .clone();
            ToolInfo::from_mcp_tool(&McpTool {
                name: name.to_string().into(),
                title: None,
                description: Some("A developer tool".into()),
                input_schema: Arc::new(input_schema),
                output_schema: None,
                annotations: None,
                icons: None,
                meta: None,
            })
            .unwrap()
        };
        vec![
            tool("developer__text_editor", schema_for!(TextEditorParams)),
            tool("developer__shell", schema_for!(ShellParams)),
        ]
    }

    fn not_callable_error(code: &str) -> String {
        let tools = real_developer_tools();
        let (tx, _rx) = mpsc::unbounded_channel();
        let error = run_js_module(code, &tools, tx).expect_err("the call cannot work");
        assert!(error.contains(BOA_NOT_CALLABLE), "{error}");
        error
    }

    /// Gemma 4 31B's two scripts from the factorial task, which it repeated
    /// until the tool-loop guard ended the turn. The error now names the
    /// member that is not callable and gives the call that works, in the
    /// shape the model copies.
    #[test]
    fn a_method_called_on_a_tool_names_the_member_and_the_working_call() {
        let error = not_callable_error(
            "import { text_editor } from \"developer\";\n\
             const code = `print(1)`;\n\
             text_editor.write({ file: \"factorial.py\", file_text: code });",
        );
        assert!(
            error.contains("`text_editor.write(…)` cannot work"),
            "{error}"
        );
        assert!(
            error.contains(r#"text_editor({command: "write", path, file_text})"#),
            "{error}"
        );
        assert!(
            !error.contains("One possible cause is a tool result"),
            "the specific diagnosis replaces the generic one: {error}"
        );

        let error = not_callable_error(
            "import { shell } from \"developer\";\n\
             shell.shell({ command: \"python3 factorial.py 20\" });",
        );
        assert!(error.contains("`shell.shell(…)` cannot work"), "{error}");
        assert!(
            error.contains("is the \"developer\" tool `shell` itself"),
            "{error}"
        );
        assert!(error.contains("shell({command})"), "{error}");
    }

    /// The same mistake through the other import forms, and the sub-command
    /// hoisted to the module itself.
    #[test]
    fn a_member_call_is_explained_through_every_import_form() {
        let error = not_callable_error(
            "import * as dev from \"developer\";\n\
             dev.text_editor.write({ path: \"a.py\", file_text: \"x\" });",
        );
        assert!(
            error.contains("`dev.text_editor.write(…)` cannot work"),
            "{error}"
        );
        assert!(
            error.contains(r#"dev.text_editor({command: "write", path, file_text})"#),
            "{error}"
        );

        let error = not_callable_error(
            "import { text_editor as te } from \"developer\";\n\
             te.view({ path: \"a.py\" });",
        );
        assert!(error.contains(r#"te({command: "view", path})"#), "{error}");

        let error = not_callable_error(
            "import { developer } from \"developer\";\n\
             developer.write({ path: \"a.py\", file_text: \"x\" });",
        );
        assert!(
            error.contains("module \"developer\" has no tool `write`"),
            "{error}"
        );
        assert!(
            error.contains(r#"developer.text_editor({command: "write", path, file_text})"#),
            "{error}"
        );

        let error = not_callable_error(
            "import * as dev from \"developer\";\n\
             dev.read_file({ path: \"a.py\" });",
        );
        assert!(error.contains("Its tools: text_editor, shell"), "{error}");

        // A sibling tool reached through another tool's name.
        let error = not_callable_error(
            "import { text_editor } from \"developer\";\n\
             text_editor.shell({ command: \"ls\" });",
        );
        assert!(
            error.contains(r#"import { shell } from "developer"; shell({command})"#),
            "{error}"
        );
    }

    /// Errors the engine already describes well must pass through untouched.
    #[test]
    fn unrelated_js_errors_are_not_annotated() {
        let message = "TypeError: cannot read properties of undefined";
        assert_eq!(annotate_opaque_js_error(message), message);
    }

    // ---- issue #23: parse-error self-correction ------------------------------

    /// The distinctive fragment of the recovery hint appended by
    /// [`annotate_parse_error`]; asserting on it keeps the tests stable if the
    /// surrounding wording is polished.
    const PARSE_HINT_MARKER: &str = "String.raw does NOT make ${…} literal";

    /// Transcript occurrence 1: bash indirect expansion inside `String.raw`.
    /// Boa's message names the template literal, so the message trigger fires.
    #[test]
    fn bash_expansion_in_string_raw_gets_the_escape_hint() {
        let code = r#"const s = String.raw`for v in A B; do echo "${!v:-}"; done`;"#;
        let message = "SyntaxError: expected token '}', got ':' in template literal at line 1";
        let annotated = annotate_parse_error(code, message);
        assert!(
            annotated.starts_with(message),
            "the engine's own message must survive, got: {annotated}"
        );
        assert!(
            annotated.contains(PARSE_HINT_MARKER),
            "hint must correct the String.raw belief, got: {annotated}"
        );
        assert!(
            annotated.contains(r#"${"$"}{VAR}"#),
            "hint must teach the literal dollar-brace escape, got: {annotated}"
        );
        assert!(
            annotated.contains("developer/text_editor") && annotated.contains("developer/shell"),
            "hint must offer the write-to-file recovery, got: {annotated}"
        );
    }

    /// Transcript occurrence 2 class: a payload backtick (markdown fence)
    /// terminated the literal early and CSS landed in JS context. The message
    /// no longer mentions templates, but the source visibly uses String.raw.
    #[test]
    fn css_payload_in_object_position_still_gets_the_hint() {
        let code = "const doc = String.raw`# Theme\n```css\n@media (prefers-color-scheme: dark) { body { background: black } }\n```\n`;";
        let message =
            "SyntaxError: expected one of ',' or '}', got 'prefers' in object literal at line 3";
        let annotated = annotate_parse_error(code, message);
        assert!(annotated.contains(PARSE_HINT_MARKER), "got: {annotated}");
        assert!(
            annotated.contains("backtick inside the payload terminates the literal"),
            "hint must explain the early-termination mechanism, got: {annotated}"
        );
    }

    /// Transcript occurrences 3/4: heredoc quoting → unterminated string
    /// literal. No String.raw in source, but the heredoc marker corroborates
    /// that a multi-line payload is embedded in the string.
    #[test]
    fn unterminated_string_literal_message_gets_the_hint() {
        let code = "const cmd = 'python3 - <<PY\nprint(1)\nPY';";
        let message = "SyntaxError: unterminated string literal at line 1";
        let annotated = annotate_parse_error(code, message);
        assert!(annotated.contains(PARSE_HINT_MARKER), "got: {annotated}");
    }

    /// A plain backtick template (no String.raw) with bash parameter expansion
    /// triggers on the source pattern alone.
    #[test]
    fn bare_template_with_bash_expansion_triggers_on_source() {
        let code = "const s = `echo ${HOME:-/tmp}`;";
        let message = "SyntaxError: expected token '}', got ':' at line 1, col 18";
        let annotated = annotate_parse_error(code, message);
        assert!(annotated.contains(PARSE_HINT_MARKER), "got: {annotated}");
    }

    /// Parse errors unrelated to embedded payloads must pass through untouched
    /// — no hint noise on an ordinary typo.
    #[test]
    fn unrelated_parse_errors_are_not_annotated() {
        let code = "record_result( this is not valid js )";
        let message = "SyntaxError: expected token ')', got 'is' at line 1, col 20";
        assert_eq!(annotate_parse_error(code, message), message);
    }

    /// Review follow-up on #23: VALID `String.raw` usage plus an unrelated
    /// syntax error on a later line must NOT earn the template hint — the
    /// error position sits outside the template span, so `String.raw`'s mere
    /// presence is not evidence.
    #[test]
    fn valid_string_raw_with_unrelated_error_is_not_annotated() {
        let code = "const path = String.raw`C:\\temp\\report.txt`;\nrecord_result( this is not valid js );";
        let message = "SyntaxError: expected token ')', got 'is' at line 2, col 22";
        assert_eq!(annotate_parse_error(code, message), message);
    }

    /// Same on ONE line: the reported column lands after the template's
    /// closing backtick, so the span check must still say "unrelated".
    #[test]
    fn valid_string_raw_same_line_unrelated_error_is_not_annotated() {
        let code = "const s = String.raw`ok`; record_result( this is not valid js );";
        let message = "SyntaxError: expected token ')', got 'is' at line 1, col 48";
        assert_eq!(annotate_parse_error(code, message), message);
    }

    /// A short missing-quote typo also reads "unterminated string literal",
    /// but carries no payload evidence (no heredoc, no template, no bash
    /// expansion) — it must not be blamed on template embedding.
    #[test]
    fn plain_unterminated_quote_typo_is_not_annotated() {
        let code = "const s = 'oops;\nrecord_result(s);";
        let message = "SyntaxError: unterminated string literal at line 1, col 11";
        assert_eq!(annotate_parse_error(code, message), message);
    }

    /// The position extractor understands both parser (`col`) and lexer
    /// (`column`) forms, tolerates a missing column, and stays quiet on a
    /// message with no position.
    #[test]
    fn parse_error_position_handles_boa_forms() {
        assert_eq!(
            parse_error_position("expected token ')', got 'is' at line 3, col 7"),
            Some((3, Some(7)))
        );
        assert_eq!(
            parse_error_position("unexpected 'x' at line 12, column 4"),
            Some((12, Some(4)))
        );
        assert_eq!(
            parse_error_position("got 'prefers' in object literal at line 3"),
            Some((3, None))
        );
        assert_eq!(parse_error_position("no position here"), None);
    }

    /// `${VAR}` alone is valid JS (a substitution) — the bash-shape regex must
    /// not fire on it, nor on scripts with no template at all.
    #[test]
    fn plain_js_substitution_is_not_treated_as_bash() {
        assert!(!bash_param_expansion_regex().is_match("const s = `count: ${n}`;"));
        assert!(bash_param_expansion_regex().is_match(r#"`echo "${!v:-}"`"#));
        assert!(bash_param_expansion_regex().is_match("`echo ${#arr}`"));
        assert!(bash_param_expansion_regex().is_match("`echo ${VAR%.txt}`"));
        assert!(bash_param_expansion_regex().is_match("`echo ${VAR:-default}`"));
    }

    /// The message is assembled without a JS context so its exact wording is
    /// pinned independently of the engine.
    #[test]
    fn module_not_found_message_lists_every_available_module() {
        let available = vec!["webdocuments".to_string(), "developer".to_string()];
        let message = module_not_found_message("path", &available);

        assert!(message.starts_with(r#"Module "path" could not be found."#));
        assert!(message.contains("Importable modules are exactly: webdocuments, developer"));

        let empty = module_not_found_message("developer", &[]);
        assert!(
            empty.contains("No modules are importable in this session."),
            "the no-modules case must say so rather than print an empty list, got: {empty}"
        );
    }

    /// Redirecting a stdlib miss to "developer" is only useful advice when
    /// "developer" is importable. code_execution is force-injected as a platform
    /// extension while developer is an ordinary one the user can switch off, so
    /// the two can genuinely come apart — and telling the model to import a
    /// module that will also miss is the retry loop this message exists to break.
    #[test]
    fn the_developer_redirect_is_only_offered_when_developer_is_importable() {
        let with_developer =
            module_not_found_message("fs", &["developer".to_string(), "memory".to_string()]);
        assert!(
            with_developer.contains(r#"import { shell, text_editor } from "developer""#),
            "the redirect must still be offered when developer is loaded, got: {with_developer}"
        );

        let without_developer = module_not_found_message("fs", &["memory".to_string()]);
        assert!(
            without_developer.contains("no Node.js or browser standard library"),
            "the diagnosis of WHY it missed is still useful, got: {without_developer}"
        );
        assert!(
            !without_developer.contains(r#"from "developer""#),
            "must not send the model at a module it cannot import, got: {without_developer}"
        );
    }

    const GENERIC_IMPORT: &str =
        "Import each tool from its module, as `import { name } from \"module\"`";
    const DEVELOPER_CLAUSE: &str = "; use \"developer\" for files and commands.";

    /// Round 1 of the figure acceptance runs: the module message's one import
    /// example was Developer's, and the models never opened the a2ui module.
    /// The example is generic, and Developer is named only where it is
    /// importable.
    #[test]
    fn the_module_message_gives_a_generic_import_and_names_developer_only_when_importable() {
        let with_developer = modules_message(&["a2ui", "developer"]);
        assert!(
            with_developer.starts_with("Modules: a2ui, developer\n"),
            "{with_developer}"
        );
        assert!(
            with_developer.contains(&format!("{GENERIC_IMPORT}{DEVELOPER_CLAUSE}")),
            "{with_developer}"
        );

        let without_developer = modules_message(&["a2ui"]);
        assert!(
            without_developer.contains(&format!("{GENERIC_IMPORT}. Names are case-sensitive.")),
            "{without_developer}"
        );
        assert!(
            !without_developer.contains("developer"),
            "must not name a module this chat cannot import: {without_developer}"
        );

        for message in [&with_developer, &without_developer] {
            // No concrete tool names: `text_editor` may be withheld from the roster.
            assert!(!message.contains("import { shell"), "{message}");
            assert!(!message.contains("text_editor"), "{message}");
            // The other lines stay.
            for kept in [
                "Those are the only importable modules",
                "(no \"fs\", \"path\", \"os\", \"child_process\", \"http\")",
                "Names are case-sensitive.",
                "a command that prints 120 returns \"120\\n\"",
                "String.raw does NOT make ${...} literal",
                "For an unfamiliar task, call search_modules once.",
                "Use read_module only when you know the module",
                "code_execution is not importable.",
            ] {
                assert!(message.contains(kept), "lacks {kept:?}: {message}");
            }
        }
    }

    /// The message before the generic import, measured with the bundled o200k
    /// counter for `["a2ui", "developer"]`: 217 tokens. The new wording may add
    /// at most 10, on every turn of every chat with Code Execution on.
    #[tokio::test]
    async fn the_module_message_grows_by_at_most_ten_tokens() {
        const BEFORE: usize = 217;
        let counter = crate::token_counter::create_token_counter()
            .await
            .expect("the bundled tokenizer loads");
        for servers in [&["a2ui", "developer"][..], &["a2ui"][..]] {
            let tokens = counter.count_tokens(&modules_message(servers));
            assert!(
                tokens <= BEFORE + 10,
                "{servers:?}: {tokens} tokens, at most {}",
                BEFORE + 10
            );
        }
    }

    /// `get_moim` sends [`modules_message`] for the modules the chat really
    /// has, so the Developer clause follows the live roster.
    #[tokio::test]
    async fn get_moim_sends_the_module_message_for_the_live_modules() {
        for servers in [vec!["a2ui", "developer"], vec!["a2ui"]] {
            let temp = tempfile::tempdir().unwrap();
            let session_manager = Arc::new(crate::session::SessionManager::new(
                temp.path().to_path_buf(),
            ));
            let session = session_manager
                .create_session(
                    temp.path().to_path_buf(),
                    "module message wiring".into(),
                    crate::session::SessionType::User,
                )
                .await
                .unwrap();
            let manager = Arc::new(crate::agents::ExtensionManager::new(
                Arc::new(Mutex::new(None)),
                Arc::clone(&session_manager),
            ));
            for server in &servers {
                manager
                    .add_client(
                        (*server).into(),
                        crate::agents::extension::ExtensionConfig::Platform {
                            name: (*server).into(),
                            description: "Synthetic module".into(),
                            bundled: Some(true),
                            available_tools: Vec::new(),
                        },
                        Arc::new(ToolResultClient {
                            tool_name: "run".into(),
                            result: CallToolResult::success(vec![Content::text("ok")]),
                        }),
                        None,
                        None,
                    )
                    .await;
            }
            let client = CodeExecutionClient::new(PlatformExtensionContext {
                extension_manager: Some(Arc::downgrade(&manager)),
                session_manager,
            })
            .unwrap();

            let moim = client
                .get_moim(&session.id)
                .await
                .expect("a chat with modules gets the module message");
            assert_eq!(moim, modules_message(&servers), "{servers:?}");
            assert_eq!(
                moim.contains(DEVELOPER_CLAUSE),
                servers.contains(&"developer"),
                "{servers:?}: {moim}"
            );
            assert!(moim.contains(GENERIC_IMPORT), "{servers:?}: {moim}");
        }
    }

    /// A registered module must still resolve — the improved miss path must not
    /// have broken the hit path.
    #[test]
    fn a_registered_module_still_resolves() {
        let tools = one_tool("developer", "shell");
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(
            r#"import { shell } from "developer"; record_result(typeof shell);"#,
            &tools,
            tx,
        );

        assert_eq!(result.as_deref(), Ok("\"function\""), "got {result:?}");
    }

    /// Every documented import form must yield a *callable* value. The older
    /// namespace test only asserted `run_js_module` returned `Ok`, which
    /// `typeof` satisfies even when the binding is not a function — so a
    /// "not a callable function" regression could pass it.
    #[test_case(r#"import { shell } from "developer"; record_result(typeof shell);"#; "named")]
    #[test_case(r#"import * as developer from "developer"; record_result(typeof developer.shell);"#; "namespace")]
    #[test_case(r#"import { developer } from "developer"; record_result(typeof developer.shell);"#; "server_named")]
    #[test_case(r#"import * as developer from "developer"; record_result(typeof developer["shell"]);"#; "bracket")]
    fn every_import_form_yields_a_callable_tool(code: &str) {
        let tools = one_tool("developer", "shell");
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(code, &tools, tx);

        assert_eq!(
            result.as_deref(),
            Ok("\"function\""),
            "import form did not produce a callable tool: {result:?}"
        );
    }

    /// ⚠ Issue #93. The twin of the test above, on a server whose name EQUALS
    /// its tool's name — the shape `chatrecall` has, and the ONLY shape that
    /// triggers the export collision.
    ///
    /// The test above cannot catch it and never could: `one_tool("developer",
    /// "shell")` gives two distinct export names, so the server-name export and
    /// the tool export land in different bindings. Every fixture in this file
    /// was that shape, which is why a defect present since the initial commit
    /// went unseen until a user enabled Chat Recall.
    #[test_case(r#"import { chatrecall } from "chatrecall"; record_result(typeof chatrecall);"#; "named")]
    #[test_case(r#"import * as ns from "chatrecall"; record_result(typeof ns.chatrecall);"#; "namespace")]
    #[test_case(r#"import * as ns from "chatrecall"; record_result(typeof ns["chatrecall"]);"#; "bracket")]
    #[test_case(r#"import { chatrecall as srv } from "chatrecall"; record_result(typeof srv.chatrecall);"#; "server_named")]
    fn every_import_form_yields_a_callable_tool_when_the_server_shares_its_name(code: &str) {
        let tools = one_tool("chatrecall", "chatrecall");
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(code, &tools, tx);

        assert_eq!(
            result.as_deref(),
            Ok("\"function\""),
            "a server named after its own tool must still export a callable: {result:?}"
        );
    }

    /// The shadowing is per-TOOL, not per-server: on a multi-tool server only
    /// the colliding tool was eaten, so the failure read as "one flaky tool"
    /// rather than "this extension is broken". Both must be callable, and the
    /// siblings must be reachable through the colliding name as well, since that
    /// is what the server-named import form resolves to.
    #[test]
    fn a_colliding_tool_does_not_shadow_its_siblings() {
        let tools = server_tools("fetch", &["fetch", "fetch_html"]);
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(
            r#"import * as ns from "fetch";
record_result([typeof ns.fetch, typeof ns.fetch_html, typeof ns.fetch.fetch_html].join(","));"#,
            &tools,
            tx,
        );

        assert_eq!(
            result.as_deref(),
            Ok("\"function,function,function\""),
            "a colliding tool must stay callable and must still carry its siblings: {result:?}"
        );
    }

    /// ⚠ Why the namespace properties are defined with
    /// `create_data_property_or_throw` and not `set`.
    ///
    /// On a collision the namespace object IS a function, and a function has
    /// non-writable own `name`/`length` and poisoned `caller`/`arguments`
    /// accessors. Under `set` semantics a sibling tool called `name` silently
    /// resolved to the function's own name STRING, and one called `caller`
    /// made the entire module fail to construct — a whole-extension outage
    /// caused by a tool's name. `defineProperty` ignores writability and
    /// setters, so the tool wins in every case.
    ///
    /// These names are not hypothetical for a third-party MCP server, and the
    /// cost of getting them wrong is silent (`name`) or total (`caller`).
    #[test_case("name"; "function_own_name")]
    #[test_case("length"; "function_own_length")]
    #[test_case("caller"; "poisoned_caller")]
    #[test_case("arguments"; "poisoned_arguments")]
    #[test_case("prototype"; "function_prototype")]
    #[test_case("constructor"; "inherited_constructor")]
    #[test_case("toString"; "inherited_tostring")]
    #[test_case("__proto__"; "proto_accessor")]
    fn a_tool_named_after_a_function_property_still_wins_on_a_colliding_server(tool: &str) {
        let tools = server_tools("srv", &["srv", tool]);
        let (tx, _rx) = mpsc::unbounded_channel();

        let code = format!(
            r#"import * as ns from "srv"; import {{ srv }} from "srv";
record_result([typeof ns["{tool}"], typeof srv["{tool}"], typeof ns.srv].join(","));"#
        );
        let result = run_js_module(&code, &tools, tx);

        assert_eq!(
            result.as_deref(),
            Ok("\"function,function,function\""),
            "tool `{tool}` was lost to a Function property on the namespace: {result:?}"
        );
    }

    /// The colliding server's namespace must NOT be the tool's own function.
    ///
    /// This pins the structural half of that choice: the namespace carries the
    /// siblings, the underlying tool does not. The half that actually matters to
    /// a script is pinned by `a_colliding_namespace_still_serialises_as_json` —
    /// reusing the tool's function makes the namespace self-referential and
    /// costs `record_result` its JSON. Note what is NOT asserted here: the value
    /// `import { fetch }` yields is the namespace, so it carries the siblings
    /// under either shape.
    #[test]
    fn a_colliding_server_does_not_pollute_the_tools_own_function() {
        let tools = server_tools("fetch", &["fetch", "fetch_html"]);
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(
            r#"import { fetch_html } from "fetch"; import * as ns from "fetch";
record_result([
  Object.getOwnPropertyNames(ns.fetch.fetch).join("|"),
  Object.getOwnPropertyNames(ns.fetch).join("|"),
].join(" // "));"#,
            &tools,
            tx,
        );

        assert_eq!(
            result.as_deref(),
            Ok("\"length|name // length|name|fetch|fetch_html\""),
            "the namespace must carry the siblings and the underlying tool must not: {result:?}"
        );
    }

    /// A script may put the namespace in its result. That must still serialise.
    ///
    /// `record_result` uses `JsValue::to_json`, whose cycle detection returns
    /// `Err`, and the `.ok()` there swallows it and falls back to boa's debug
    /// rendering. A namespace that held itself therefore came back as
    /// `Function { … [Cycle] }` instead of JSON — silently, and only on the
    /// colliding path.
    #[test]
    fn a_colliding_namespace_still_serialises_as_json() {
        let tools = one_tool("chatrecall", "chatrecall");
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(
            r#"import * as ns from "chatrecall"; record_result({ held: ns.chatrecall });"#,
            &tools,
            tx,
        );

        let out = result.expect("the module must evaluate");
        assert!(
            !out.contains("Cycle"),
            "the namespace is self-referential, so `record_result` lost JSON: {out}"
        );
        assert!(
            out.starts_with('{'),
            "expected a JSON object, got boa's debug rendering: {out}"
        );
    }

    /// The degenerate case: the colliding name is ALSO a Function property.
    #[test]
    fn a_server_and_tool_both_named_name_still_export_a_callable() {
        let tools = one_tool("name", "name");
        let (tx, _rx) = mpsc::unbounded_channel();

        let result = run_js_module(
            r#"import * as ns from "name"; record_result(typeof ns.name);"#,
            &tools,
            tx,
        );

        assert_eq!(result.as_deref(), Ok("\"function\""), "got {result:?}");
    }

    /// A colliding tool must still DISPATCH under its fully-qualified MCP name.
    /// Making the namespace object double as the function must not disturb the
    /// `server__tool` routing `create_tool_function` closes over — otherwise the
    /// call would reach the wrong tool, which is worse than not reaching one.
    #[test]
    fn a_colliding_tool_dispatches_under_its_full_mcp_name() {
        let tools = one_tool("chatrecall", "chatrecall");
        let (tx, mut rx) = mpsc::unbounded_channel();

        let handle = std::thread::spawn(move || {
            run_js_module(
                r#"import { chatrecall } from "chatrecall"; record_result(chatrecall({ query: "x" }));"#,
                &tools,
                tx,
            )
        });

        let (full_name, args_json, responder) = rx.blocking_recv().expect("a tool call");
        assert_eq!(
            full_name, "chatrecall__chatrecall",
            "the colliding tool must dispatch under its prefixed MCP name"
        );
        assert!(
            args_json.contains("\"query\""),
            "arguments were not forwarded: {args_json}"
        );
        responder.send(Ok("ok".to_string())).unwrap();

        let result = handle.join().unwrap();
        assert_eq!(result.as_deref(), Ok("\"ok\""), "got {result:?}");
    }

    #[test]
    fn test_namespace_import_with_synthetic_module() {
        let tools = vec![ToolInfo {
            server_name: "testserver".to_string(),
            tool_name: "get_value".to_string(),
            full_name: "testserver__get_value".to_string(),
            description: "Get a value".to_string(),
            params: vec![],
            return_type: "string".to_string(),
            param_docs: BTreeMap::new(),
        }];

        let (tx, _rx) = mpsc::unbounded_channel();

        let code_named = r#"import { get_value } from "testserver"; typeof get_value"#;
        let result = run_js_module(code_named, &tools, tx.clone());
        assert!(
            result.is_ok(),
            "Named import should work: {:?}",
            result.err()
        );

        let code_namespace =
            r#"import * as testserver from "testserver"; typeof testserver.get_value"#;
        let result = run_js_module(code_namespace, &tools, tx.clone());
        assert!(
            result.is_ok(),
            "Namespace import should work: {:?}",
            result.err()
        );

        let code_server_named =
            r#"import { testserver } from "testserver"; typeof testserver.get_value"#;
        let result = run_js_module(code_server_named, &tools, tx.clone());
        assert!(
            result.is_ok(),
            "Server-named import should work: {:?}",
            result.err()
        );

        let code_bracket =
            r#"import { testserver } from "testserver"; typeof testserver["get_value"]"#;
        let result = run_js_module(code_bracket, &tools, tx);
        assert!(
            result.is_ok(),
            "Bracket notation should work: {:?}",
            result.err()
        );
    }
}

#[cfg(test)]
mod gate_c_bridge_tests {
    //! Issue #56 Gate C, path 3 of the four that converge on
    //! `ExtensionManager::dispatch_tool_call`.
    //!
    //! The `execute_code` bridge re-enters the **ExtensionManager's** dispatch
    //! from inside a running tool — not the Agent's — so it carries no
    //! `ToolInspector` and an inspector-shaped Gate C would be invisible to it.
    //! It lives here rather than beside the other three paths
    //! (`agents::agent::gate_c_dispatch_tests`) only because
    //! `dispatch_sub_call` is private to this module.

    use super::*;

    async fn manager_with_the_private_extension(
        dir: &std::path::Path,
    ) -> Arc<crate::agents::ExtensionManager> {
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::new(crate::session::SessionManager::new(dir.to_path_buf())),
        ));
        manager
            .add_inprocess_server(
                "ucsfomopagent",
                biorouter_mcp::datasql::server::DataSqlServer::new(std::collections::HashMap::new()),
            )
            .await
            .expect("inject the private extension");
        manager
    }

    #[tokio::test]
    async fn the_execute_code_bridge_cannot_reach_a_private_extension() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_with_the_private_extension(dir.path()).await;
        let weak = Arc::downgrade(&manager);
        let artifacts = Arc::new(Mutex::new(CollectedArtifacts::default()));

        let (result, kind, _user, _todo_task, _operation) = CodeExecutionClient::dispatch_sub_call(
            "gate-c",
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Public, true),
            "ucsfomopagent__data_sources",
            "{}",
            Some(&weak),
            &artifacts,
            &CancellationToken::default(),
        )
        .await;

        assert_eq!(kind, "dispatch_error");
        let text = result
            .expect_err("a script must not reach a private extension from a public model")
            .message;
        // The WHOLE refusal: `Tool '…' not found` also names the extension, so
        // asserting on the name alone would pass on a fixture that never loaded
        // it.
        let refusal = crate::privacy::refusal::privacy_refusal(
            "ucsfomopagent",
            crate::privacy::ProviderTier::Private,
            crate::privacy::ProviderTier::Public,
        )
        .expect("the pure refusal")
        .message
        .to_string();
        assert!(text.contains(&refusal), "{text}");
        assert!(!text.contains("The user has declined"), "{text}");
        assert!(!text.contains("Nobody allowed"), "{text}");
    }

    /// The other direction: the bridge is not simply broken for this extension.
    #[tokio::test]
    async fn a_private_script_still_reaches_it_through_the_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_with_the_private_extension(dir.path()).await;
        let weak = Arc::downgrade(&manager);
        let artifacts = Arc::new(Mutex::new(CollectedArtifacts::default()));

        let (result, kind, _user, _todo_task, _operation) = CodeExecutionClient::dispatch_sub_call(
            "gate-c",
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true),
            "ucsfomopagent__data_sources",
            "{}",
            Some(&weak),
            &artifacts,
            &CancellationToken::default(),
        )
        .await;

        assert_ne!(kind, "dispatch_error", "{result:?}");
        result.expect("a private model may call a private extension from a script");
    }
}

/// `wait_for`, `sleep()` and the poll pacing, end to end through a real
/// `ExtensionManager` and a status fixture. Times run on the 10 ms test unit
/// (`wait::wait_unit`, `poll_pacing`).
#[cfg(test)]
mod wait_tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    mod wait_integration_tests {
        include!("code_execution_extension/wait_integration_tests.rs");
    }

    /// A status tool that answers with `results` in order, then repeats the
    /// last one.
    struct StatusFixture {
        results: std::sync::Mutex<VecDeque<CallToolResult>>,
        last: std::sync::Mutex<Option<CallToolResult>>,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for StatusFixture {
        async fn list_tools(
            &self,
            _next_cursor: Option<String>,
            _cancel_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            Ok(ListToolsResult {
                tools: vec![McpTool::new(
                    "status".to_string(),
                    "Synthetic job status".to_string(),
                    Arc::new(
                        serde_json::json!({"type": "object", "properties": {
                            "job_id": {"type": "string"}
                        }})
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
            _arguments: Option<JsonObject>,
            _meta: McpMeta,
            _cancel_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let next = self.results.lock().unwrap().pop_front();
            let mut last = self.last.lock().unwrap();
            if let Some(next) = next {
                *last = Some(next);
            }
            Ok(last.clone().expect("the fixture has at least one result"))
        }

        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }
    }

    fn job(status: &str) -> CallToolResult {
        CallToolResult::success(vec![Content::text(
            serde_json::json!({"job_id": "a", "status": status}).to_string(),
        )])
    }

    struct Harness {
        client: CodeExecutionClient,
        manager: Arc<crate::agents::ExtensionManager>,
        session_id: String,
        calls: Arc<AtomicUsize>,
        _dir: tempfile::TempDir,
    }

    async fn harness(results: Vec<CallToolResult>) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let session_manager = Arc::new(crate::session::SessionManager::new_ephemeral(
            dir.path().to_path_buf(),
        ));
        harness_in(results, dir, session_manager).await
    }

    async fn harness_in(
        results: Vec<CallToolResult>,
        dir: tempfile::TempDir,
        session_manager: Arc<crate::session::SessionManager>,
    ) -> Harness {
        let session = session_manager
            .create_session(
                dir.path().to_path_buf(),
                "wait_for".into(),
                crate::session::SessionType::User,
            )
            .await
            .unwrap();
        let manager = Arc::new(crate::agents::ExtensionManager::new(
            Arc::new(Mutex::new(None)),
            Arc::clone(&session_manager),
        ));
        let calls = Arc::new(AtomicUsize::new(0));
        manager
            .add_client(
                "fixture".to_string(),
                crate::agents::extension::ExtensionConfig::Platform {
                    name: "fixture".into(),
                    description: "Job status fixture".into(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
                Arc::new(StatusFixture {
                    results: std::sync::Mutex::new(results.into()),
                    last: std::sync::Mutex::new(None),
                    calls: Arc::clone(&calls),
                }),
                None,
                None,
            )
            .await;
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&manager)),
            session_manager,
        })
        .unwrap();
        Harness {
            client,
            manager,
            session_id: session.id,
            calls,
            _dir: dir,
        }
    }

    fn object(value: Value) -> Option<JsonObject> {
        value.as_object().cloned()
    }

    fn text_of(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|content| content.as_text().map(|text| text.text.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn wait_for(harness: &Harness, arguments: Value) -> CallToolResult {
        harness
            .client
            .handle_wait_for(
                &harness.session_id,
                crate::privacy::CallCapability::for_test_restricted(),
                object(arguments),
                CancellationToken::new(),
            )
            .await
            .unwrap_or_else(|error| CallToolResult::error(vec![Content::text(error)]))
    }

    async fn execute(harness: &Harness, code: &str) -> CallToolResult {
        harness
            .client
            .handle_execute_code(
                &harness.session_id,
                crate::privacy::CallCapability::for_test_restricted(),
                object(serde_json::json!({ "code": code })),
                CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn first_use_receipt_survives_a_script_error() {
        let fixture = harness(vec![job("completed")]).await;
        let result = execute(
            &fixture,
            r#"import { status } from "fixture";
               status({ job_id: "receipt" });
               throw new Error("after success");"#,
        )
        .await;
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert_eq!(result.is_error, Some(true));
        assert!(text_of(&result).contains("after success"));
        assert_eq!(
            result
                .meta
                .as_ref()
                .and_then(|meta| meta.get(FIRST_USE_TOOL_RECEIPTS_META_KEY)),
            Some(&serde_json::json!(["fixture__status"]))
        );
    }

    #[tokio::test]
    async fn first_use_receipt_requires_successful_completion() {
        for response in [
            CallToolResult::error(vec![Content::text("fixture failure")]),
            operation_status(job("completed"), "cancelled"),
            operation_status(job("completed"), "queued"),
        ] {
            let fixture = harness(vec![response]).await;
            let result = execute(
                &fixture,
                r#"import { status } from "fixture";
                   try { status({ job_id: "receipt" }); } catch (_) {}
                   record_result("done");"#,
            )
            .await;
            assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
            assert!(result
                .meta
                .as_ref()
                .and_then(|meta| meta.get(FIRST_USE_TOOL_RECEIPTS_META_KEY))
                .is_none());
        }
    }

    #[tokio::test]
    async fn first_use_receipt_tracks_the_resolved_module_member() {
        let fixture = harness(vec![]).await;
        for path in ["/fixture", "/fixture/status"] {
            let result = fixture
                .client
                .handle_read_module(
                    object(serde_json::json!({ "module_path": path })),
                    crate::privacy::CallCapability::for_test_restricted(),
                    &fixture.session_id,
                )
                .await
                .unwrap();
            assert_eq!(
                result
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get(FIRST_USE_TOOL_RECEIPTS_META_KEY)),
                Some(&serde_json::json!(["fixture__status"]))
            );
        }
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn wait_for_checks_until_the_job_finishes_and_returns_once() {
        let harness = harness(vec![job("queued"), job("running"), job("completed")]).await;
        let result = wait_for(
            &harness,
            serde_json::json!({
                "tool": "fixture__status",
                "arguments": {"job_id": "j-finish"},
                "min_interval_seconds": 10,
            }),
        )
        .await;
        let text = text_of(&result);
        assert_ne!(result.is_error, Some(true), "{text}");
        assert!(text.contains("no longer active (3 checks"), "{text}");
        assert!(text.contains("\"completed\""), "{text}");
        assert_eq!(harness.calls.load(Ordering::SeqCst), 3);
        let records = result
            .meta
            .as_ref()
            .and_then(|meta| meta.get(TOOL_CALLS_META_KEY))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        assert_eq!(records, 3, "every check is in the executed-calls view");
    }

    fn operation_status(lookup: CallToolResult, status: &str) -> CallToolResult {
        let mut lookup = lookup;
        lookup.meta = Some(rmcp::model::Meta(
            object(serde_json::json!({
                "io.biorouter/operation": {"version": 1, "id": "fixture-job", "status": status},
            }))
            .unwrap(),
        ));
        lookup
    }

    #[tokio::test]
    async fn wait_for_uses_typed_operation_state_in_both_entry_points() {
        for (status, ready) in [("completed", true), ("failed", false), ("cancelled", false)] {
            // The typed state wins even when the status payload disagrees.
            let fixture = harness(vec![operation_status(job("running"), status)]).await;
            let top = wait_for(&fixture, serde_json::json!({"tool": "fixture__status"})).await;
            assert_ne!(top.is_error, Some(true));
            let report = top.structured_content.unwrap();
            assert_eq!(report["state"], "finished");
            assert_eq!(report["job_state"], status);
            assert_eq!(report["results_ready"], ready);
            assert_eq!(report["last_result"]["status"], "running");

            let script = execute(&fixture, r#"const done = wait_for({ tool: "fixture__status" });
                record_result({ state: done.state, job_state: done.job_state, results_ready: done.results_ready });"#).await;
            assert_ne!(script.is_error, Some(true));
            let text = text_of(&script);
            assert!(text.contains(r#""state": "finished""#), "{text}");
            assert!(
                text.contains(&format!(r#""job_state": "{status}""#)),
                "{text}"
            );
            assert!(
                text.contains(&format!(r#""results_ready": {ready}"#)),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn wait_for_check_failure_keeps_the_error_and_disables_result_reads() {
        let mut failed =
            CallToolResult::error(vec![Content::text("Synthetic status lookup unavailable")]);
        failed.structured_content = Some(serde_json::json!({"error": {
            "kind": "transient", "message": "Synthetic status lookup unavailable", "retryable": false,
        }}));
        let fixture = harness(vec![operation_status(failed, "completed")]).await;
        let top = wait_for(&fixture, serde_json::json!({"tool": "fixture__status"})).await;
        assert_eq!(top.is_error, Some(true));
        assert!(text_of(&top).contains("Synthetic status lookup unavailable"));
        let report = top.structured_content.unwrap();
        assert_eq!(report["state"], "check_failed");
        assert_eq!(report["job_state"], "completed");
        assert_eq!(report["results_ready"], false);
        assert_eq!(report["error"]["kind"], "transient");
        assert_eq!(report["error"]["retryable"], false);

        let script = execute(
            &fixture,
            r#"try {
            wait_for({ tool: "fixture__status" });
            throw new Error("expected a failed status check");
        } catch (error) {
            record_result({ state: error.wait_report.state, job_state: error.wait_report.job_state,
                results_ready: error.wait_report.results_ready, message: error.message });
        }"#,
        )
        .await;
        let text = text_of(&script);
        assert_ne!(script.is_error, Some(true), "{text}");
        assert!(text.contains(r#""state": "check_failed""#), "{text}");
        assert!(text.contains(r#""job_state": "completed""#), "{text}");
        assert!(text.contains(r#""results_ready": false"#), "{text}");
        assert!(
            text.contains("Synthetic status lookup unavailable"),
            "{text}"
        );
        let rethrown = execute(
            &fixture,
            r#"try { wait_for({ tool: "fixture__status" }); } catch (error) { throw error; }"#,
        )
        .await;
        let error = classify_call_result(&rethrown).unwrap();
        assert_eq!(error.kind, ToolErrorKind::Transient);
        assert!(!error.retryable);
    }

    #[tokio::test]
    async fn wait_for_stops_on_a_changed_result() {
        let harness = harness(vec![
            CallToolResult::success(vec![Content::text(r#"{"rows":0,"elapsed_seconds":1}"#)]),
            CallToolResult::success(vec![Content::text(r#"{"rows":0,"elapsed_seconds":9}"#)]),
            CallToolResult::success(vec![Content::text(r#"{"rows":4,"elapsed_seconds":19}"#)]),
        ])
        .await;
        let result = wait_for(
            &harness,
            serde_json::json!({"tool": "fixture__status", "until": "changed",
                               "min_interval_seconds": 10}),
        )
        .await;
        let text = text_of(&result);
        assert!(text.contains("the result changed (3 checks"), "{text}");
    }

    /// Stops the test runtime's clock, which then moves only when the wait
    /// sleeps, by exactly what it sleeps. For the tests that count checks
    /// against the clock: on a real one the test "second" (`wait::wait_unit`,
    /// 10 ms) is shorter than the 15.6 ms Windows timer tick, so each check's
    /// own work and each late wake can move the next check across the
    /// deadline. The harness sets up its session store on the real clock.
    fn hold_the_clock() {
        tokio::time::pause();
    }

    #[tokio::test]
    async fn wait_for_times_out_and_says_to_call_again() {
        let harness = harness(vec![job("running")]).await;
        hold_the_clock();
        let result = wait_for(
            &harness,
            serde_json::json!({"tool": "fixture__status", "arguments": {"job_id": "j-timeout"},
                               "timeout_seconds": 30, "min_interval_seconds": 10}),
        )
        .await;
        let text = text_of(&result);
        assert!(text.contains("timed out"), "{text}");
        assert!(
            text.contains("call code_execution__wait_for again")
                || text.contains("Call code_execution__wait_for again"),
            "{text}"
        );
        assert_eq!(
            harness.calls.load(Ordering::SeqCst),
            3,
            "checks at 0, 10 and 20"
        );
    }

    #[tokio::test]
    async fn wait_for_honours_a_longer_recommended_poll_interval() {
        let slow = CallToolResult::success(vec![Content::text(
            serde_json::json!({"job_id": "a", "phase": "executing",
                               "recommended_poll_seconds": 25})
            .to_string(),
        )]);
        let harness = harness(vec![slow]).await;
        hold_the_clock();
        let result = wait_for(
            &harness,
            serde_json::json!({"tool": "fixture__status", "arguments": {"job_id": "j-hint"},
                               "timeout_seconds": 60, "min_interval_seconds": 10}),
        )
        .await;
        assert!(text_of(&result).contains("timed out"));
        // The 25 s hint gives checks at 0, 25 and 50.
        assert_eq!(harness.calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn script_wait_fits_the_remaining_fractional_budget() {
        let harness = harness(vec![job("running")]).await;
        let manager = Arc::downgrade(&harness.manager);
        let artifacts = Arc::new(Mutex::new(CollectedArtifacts::default()));
        let token = CancellationToken::new();
        let unit = wait::wait_unit();
        let mut waited = unit * 259 + unit / 2;
        hold_the_clock();
        let parts = watch::WatchRequestParts {
            session_id: &harness.session_id,
            cap: crate::privacy::CallCapability::for_test_restricted(),
            judge: None,
            extension_manager: Some(&manager),
            collected: &artifacts,
            turn: &token,
        };
        let response = harness
            .client
            .serve_wait_for(
                r#"{"tool":"fixture__status","timeout_seconds":30,"min_interval_seconds":10}"#,
                &mut waited,
                parts,
            )
            .await
            .unwrap()
            .unwrap();
        let report: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(report["state"], "timed_out");
        assert_eq!(report["job_state"], "active");
        assert_eq!(report["checks"], 1);
        assert!(waited <= unit * 270);
        assert!(!token.is_cancelled());
    }

    #[tokio::test]
    async fn stop_ends_a_wait_promptly() {
        let harness = harness(vec![job("running")]).await;
        let token = CancellationToken::new();
        let stopper = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            stopper.cancel();
        });
        let started = std::time::Instant::now();
        let result = harness
            .client
            .handle_wait_for(
                &harness.session_id,
                crate::privacy::CallCapability::for_test_restricted(),
                object(serde_json::json!({"tool": "fixture__status",
                                           "arguments": {"job_id": "j-stop"}})),
                token,
            )
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(result.is_error, Some(true));
        assert!(text_of(&result).contains("cancelled"));
    }

    #[tokio::test]
    async fn wait_for_reaches_only_the_importable_catalogue() {
        let harness = harness(vec![job("running")]).await;
        let result = wait_for(&harness, serde_json::json!({"tool": "other__status"})).await;
        assert!(
            text_of(&result).contains("is not a tool this chat can call"),
            "{}",
            text_of(&result)
        );
        assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_script_waits_with_wait_for_inside_one_call() {
        let harness = harness(vec![job("running"), job("completed")]).await;
        let result = execute(
            &harness,
            r#"const done = wait_for({ tool: "fixture__status", arguments: { job_id: "j-script-wait" },
                                      min_interval_seconds: 10 });
               record_result({ state: done.state, checks: done.checks,
                               status: done.last_result.status });"#,
        )
        .await;
        let text = text_of(&result);
        assert!(
            text.contains(r#""state": "finished""#) && text.contains(r#""status": "completed""#),
            "{text}"
        );
        assert!(text.contains(r#""checks": 2"#), "{text}");
    }

    #[tokio::test]
    async fn a_scripts_wait_for_cannot_name_a_tool_it_could_not_import() {
        let harness = harness(vec![job("running")]).await;
        let result = execute(
            &harness,
            r#"record_result(wait_for({ tool: "developer__shell", arguments: {} }));"#,
        )
        .await;
        assert!(
            text_of(&result).contains("is not a tool this script can call"),
            "{}",
            text_of(&result)
        );
        assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_script_polls_with_sleep_and_its_too_early_checks_are_held() {
        let harness = harness(vec![job("running"), job("running"), job("completed")]).await;
        let result = execute(
            &harness,
            r#"import { status } from "fixture";
               let s = status({ job_id: "j-sleep" });
               let n = 1;
               while (s.status === "running") { sleep(10); s = status({ job_id: "j-sleep" }); n++; }
               record_result({ n, status: s.status });"#,
        )
        .await;
        let text = text_of(&result);
        assert!(
            text.contains(r#""n": 3"#) && text.contains("completed"),
            "{text}"
        );
        // sleep(10) is shorter than the 30 s minimum, so both repeats were held.
        assert!(text.contains("held 2 repeated status check(s)"), "{text}");
    }

    #[tokio::test]
    async fn sleep_is_capped_per_call() {
        let harness = harness(vec![job("running")]).await;
        let result = execute(&harness, "sleep(271); record_result(1);").await;
        let text = text_of(&result);
        assert!(text.contains("at most 270 s per call"), "{text}");
        let result = execute(&harness, "record_result(sleep(1));").await;
        assert!(
            text_of(&result).contains("Result: 1"),
            "{}",
            text_of(&result)
        );
    }

    #[tokio::test]
    async fn sleep_is_capped_by_the_scripts_waiting_budget() {
        let unit = wait::wait_unit();
        let mut waited = unit * 260;
        let refused =
            CodeExecutionClient::serve_sleep("20", &mut waited, &CancellationToken::new(), None)
                .await
                .unwrap()
                .unwrap_err();
        assert!(
            refused.message.contains("at most 270 s in all"),
            "{}",
            refused.message
        );
        let slept =
            CodeExecutionClient::serve_sleep("5", &mut waited, &CancellationToken::new(), None)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(slept, "5");
        assert_eq!(waited, unit * 265);
        let token = CancellationToken::new();
        token.cancel();
        assert!(
            CodeExecutionClient::serve_sleep("1", &mut waited, &token, None)
                .await
                .is_none(),
            "a stopped sleep answers nothing, which ends the script"
        );
    }

    /// Every wait inside a turn ends by 270 s: one `wait_for`, one `sleep()`
    /// and a script's whole waiting budget. That keeps each under the 300 s
    /// per-call timeout with room to answer, and a person's message waits no
    /// longer than that behind it. A longer wait is `watch_job`'s, which ends
    /// the turn.
    #[tokio::test]
    async fn every_in_turn_wait_caps_at_270() {
        let harness = harness(vec![job("running")]).await;

        // One sleep() call: 270 s is the most.
        let refused = execute(&harness, "sleep(271); record_result(1);").await;
        assert!(
            text_of(&refused).contains("at most 270 s per call"),
            "{}",
            text_of(&refused)
        );

        // The script's budget, sleep() and wait_for() together: 270 s.
        let unit = wait::wait_unit();
        let mut waited = unit * 265;
        let refused =
            CodeExecutionClient::serve_sleep("6", &mut waited, &CancellationToken::new(), None)
                .await
                .unwrap()
                .unwrap_err();
        assert!(
            refused.message.contains("at most 270 s in all"),
            "{}",
            refused.message
        );
        CodeExecutionClient::serve_sleep("5", &mut waited, &CancellationToken::new(), None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(waited, unit * 270, "the whole budget can be spent");

        // The top-level wait_for: a 500 s timeout resolves to 270 s.
        hold_the_clock();
        let result = wait_for(
            &harness,
            serde_json::json!({"tool": "fixture__status", "timeout_seconds": 500,
                               "min_interval_seconds": 60}),
        )
        .await;
        let report = result.structured_content.unwrap();
        assert_eq!(report["state"], "timed_out", "{report}");
        // Checks at 0, 60, 120, 180 and 240; the deadline starts no sixth.
        assert_eq!(report["checks"], 5, "{report}");
        // Elapsed time is rounded up to whole seconds, and the held clock's
        // timer can land a fraction of a millisecond past the deadline.
        let elapsed = report["elapsed_seconds"].as_u64().unwrap();
        assert!((270..=271).contains(&elapsed), "{report}");
    }

    /// A script's `sleep()` holds no dispatch permit while it waits, and takes
    /// it back before the script resumes.
    #[tokio::test]
    async fn a_scripts_sleep_hands_its_dispatch_permit_back() {
        use crate::agents::script_call_gate::test_support::gate;

        let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        let guard = crate::agents::tool_dispatch_limits::ToolDispatchGuard::for_test(Arc::clone(
            &semaphore,
        ))
        .await;
        assert_eq!(
            semaphore.available_permits(),
            0,
            "the script holds the permit"
        );

        let dir = tempfile::TempDir::new().expect("a scratch directory");
        let hooks = Arc::new(crate::hooks::HooksManager::new(Arc::new(
            tokio::sync::Mutex::new(None),
        )));
        let (gate, _permissions) =
            gate(dir.path(), crate::config::BioRouterMode::Auto, hooks, false).await;
        gate.hold_dispatch_permit(Some(guard.parking_handle()));
        let judge = ScriptJudge {
            gate: Arc::new(gate),
            risks: crate::permission::tool_risk::ToolRiskRegistry::new(),
        };
        let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
        let token = CancellationToken::new();
        let mut waited = Duration::ZERO;
        let parts = watch::WatchRequestParts {
            session_id: "sleep-permit",
            cap: crate::privacy::CallCapability::for_test_restricted(),
            judge: Some(&judge),
            extension_manager: None,
            collected: &collected,
            turn: &token,
        };
        // 30 units: 300 ms under test.
        let harness = harness(vec![]).await;
        let sleep =
            harness
                .client
                .serve_host_request(wait::SLEEP_REQUEST, "30", parts, &mut waited, None);
        let watch = async {
            for _ in 0..100 {
                if semaphore.available_permits() == 1 {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            false
        };
        let (slept, freed) = tokio::join!(sleep, watch);
        assert!(freed, "a sleeping script must hold no dispatch permit");
        assert_eq!(slept.unwrap().unwrap(), "30");
        assert_eq!(
            semaphore.available_permits(),
            0,
            "the permit is taken back before the script resumes"
        );
        drop(guard);
        assert_eq!(semaphore.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_direct_repeat_is_held_and_noted_and_other_arguments_are_not() {
        let harness = harness(vec![job("running")]).await;
        let dispatch = |job_id: &'static str| {
            let manager = Arc::clone(&harness.manager);
            let session_id = harness.session_id.clone();
            async move {
                let started = std::time::Instant::now();
                let call = CallToolRequestParams {
                    task: None,
                    name: "fixture__status".into(),
                    arguments: object(serde_json::json!({ "job_id": job_id })),
                    meta: None,
                };
                let result = manager
                    .dispatch_tool_call(
                        &session_id,
                        call,
                        crate::privacy::CallCapability::for_test_restricted(),
                        CancellationToken::new(),
                    )
                    .await
                    .unwrap()
                    .result
                    .await
                    .unwrap();
                (started.elapsed(), result)
            }
        };
        let (_, first) = dispatch("j-direct").await;
        assert_eq!(first.content.len(), 1);
        // The first result was an identified running job: the same check right
        // away waits out the 30 s (test unit: 300 ms) minimum.
        let (held, second) = dispatch("j-direct").await;
        assert!(held >= Duration::from_millis(250), "{held:?}");
        let note = text_of(&second);
        assert!(note.contains("held this status check"), "{note}");
        let (other, third) = dispatch("j-direct-other").await;
        assert!(other < Duration::from_millis(250), "{other:?}");
        assert_eq!(third.content.len(), 1, "a different job is not held");
    }

    /// A script's status check that the pacing holds waits holding no
    /// dispatch permit: the script's `execute_code` permit is handed back for
    /// the hold, as its `sleep()` does, and taken back for the call itself.
    #[tokio::test]
    async fn a_scripts_held_status_check_hands_its_dispatch_permit_back() {
        use crate::agents::script_call_gate::test_support::gate;

        let harness = harness(vec![job("running")]).await;
        let arguments = serde_json::json!({ "job_id": "j-held-script" });
        let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        let guard = crate::agents::tool_dispatch_limits::ToolDispatchGuard::for_test(Arc::clone(
            &semaphore,
        ))
        .await;
        let dir = tempfile::TempDir::new().expect("a scratch directory");
        let hooks = Arc::new(crate::hooks::HooksManager::new(Arc::new(
            tokio::sync::Mutex::new(None),
        )));
        let (gate, _permissions) =
            gate(dir.path(), crate::config::BioRouterMode::Auto, hooks, false).await;
        gate.hold_dispatch_permit(Some(guard.parking_handle()));
        let judge = ScriptJudge {
            gate: Arc::new(gate),
            risks: crate::permission::tool_risk::ToolRiskRegistry::new(),
        };
        let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
        let (call_tx, call_rx) = mpsc::unbounded_channel();
        let handler = tokio::spawn(harness.client.clone().run_tool_handler(
            harness.session_id.clone(),
            crate::privacy::CallCapability::for_test_restricted(),
            Some(judge),
            call_rx,
            Some(Arc::downgrade(&harness.manager)),
            Arc::clone(&collected),
            CancellationToken::new(),
            None,
            parallel::DispatchContext::default(),
        ));
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        // The same check ran just now: the next one waits out its interval. Recorded here, after
        // the setup above, and long, because the hold is the interval minus the time since this
        // record: with a short one recorded before the setup, a slow runner (Windows CI, whose
        // timers also tick about every 15 ms) spent the hold before the call reached it, and the
        // check below never saw the permit free.
        crate::tool_monitor::poll_pacing::remember_for_test(
            &harness.session_id,
            "fixture__status",
            arguments.as_object(),
            Duration::from_secs(2),
        );
        call_tx
            .send((
                "fixture__status".to_string(),
                arguments.to_string(),
                response_tx,
            ))
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1_500);
        let mut freed = false;
        while tokio::time::Instant::now() < deadline {
            if semaphore.available_permits() == 1 {
                freed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(freed, "a held script call must hold no dispatch permit");
        let answer = tokio::time::timeout(Duration::from_secs(5), response_rx)
            .await
            .expect("the held call completes")
            .unwrap();
        assert!(answer.is_ok(), "{:?}", answer.err().map(|e| e.message));
        assert_eq!(
            semaphore.available_permits(),
            0,
            "the permit is taken back before the call runs"
        );
        assert_eq!(collected.lock().await.held_checks, 1, "the call was held");
        drop(call_tx);
        tokio::time::timeout(Duration::from_secs(5), handler)
            .await
            .expect("the handler drains")
            .unwrap();
        drop(guard);
    }
}

/// AO-12 in Code Execution, which is on by default: a script imports from `crew` only the Crew
/// tools its own chat is offered, so no binding is listed that dispatch would refuse, and never a
/// person tool, which the model calls directly so the host gets the loop's tool-call id.
#[cfg(test)]
mod crew_catalogue_tests {
    use super::*;
    use crate::agents::extension::ExtensionConfig;
    use crate::agents::{Agent, AgentConfig};
    use crate::config::permission::PermissionManager;
    use crate::config::BioRouterMode;
    use crate::crew::tool_host::{CrewToolHost, PersonToolCall};
    use crate::session::session_manager::SessionType;
    use crate::session::{Session, SessionManager};
    use std::sync::Arc;

    /// A host that is installed and is never called here.
    struct InstalledHost;

    #[async_trait::async_trait]
    impl CrewToolHost for InstalledHost {
        async fn call(&self, _call: PersonToolCall) -> anyhow::Result<Value> {
            anyhow::bail!("not in this test")
        }
    }

    fn host() -> Option<Arc<dyn CrewToolHost>> {
        Some(Arc::new(InstalledHost))
    }

    /// A person's own chat, in a store of its own, whose agent carries the Crew extension.
    async fn crew_chat(name: &str) -> (Agent, Session) {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new(temp.path().to_path_buf()));
        let session = sessions
            .create_session(temp.path().to_path_buf(), name.into(), SessionType::User)
            .await
            .unwrap();
        std::mem::forget(temp); // keep the sqlite file alive for the test
        let agent = Agent::with_config(AgentConfig::new(
            sessions,
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        agent
            .add_extension(ExtensionConfig::Platform {
                name: crate::agents::crew_extension::EXTENSION_NAME.into(),
                description: "Crew".into(),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await
            .unwrap();
        (agent, session)
    }

    /// What a script in `session` may import from `crew`, as `read_module`, `search_modules` and
    /// `execute_code` read the catalogue.
    async fn crew_module(agent: &Agent, session: &Session) -> Vec<String> {
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&agent.extension_manager)),
            session_manager: Arc::clone(&agent.config.session_manager),
        })
        .unwrap();
        let capability =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true);
        let mut names: Vec<String> = client
            .get_tool_infos(Some(capability), &session.id)
            .await
            .into_iter()
            .filter(|tool| tool.server_name == crate::agents::crew_extension::EXTENSION_NAME)
            .map(|tool| tool.tool_name)
            .collect();
        names.sort();
        names
    }

    /// A person's own chat with no grant imports no Crew tool. Not the grant's `connections` or
    /// `request`, which it would be refused (the live run's finding: `read_module("crew")`
    /// listed all four in such a chat), and not `read` or `change` either: those are direct
    /// calls, because a script's sub-call has no tool-call id and a retried script would get a
    /// fresh idempotency key each run (`reply_parts::runs_only_from_the_agent_loop`).
    #[tokio::test]
    async fn a_persons_chat_without_a_grant_imports_no_crew_tool() {
        let (agent, session) = crew_chat("A chat").await;
        let (listed, offered) = crate::crew::tool_host::with_host_for_tests(host(), async {
            let offered: Vec<String> = agent
                .list_tools(&session.id, None)
                .await
                .iter()
                .map(|tool| tool.name.to_string())
                .filter(|name| name.starts_with("crew__"))
                .collect();
            (crew_module(&agent, &session).await, offered)
        })
        .await;
        assert!(listed.is_empty(), "{listed:?}");
        // Not vacuous: the chat is offered both person tools, just never from a script.
        assert!(
            offered.iter().any(|name| name == "crew__read")
                && offered.iter().any(|name| name == "crew__change"),
            "{offered:?}"
        );
    }

    /// What `read_module(path)` answers a script in `session`.
    async fn read_module(agent: &Agent, session: &Session, path: &str) -> Result<String, String> {
        let client = CodeExecutionClient::new(PlatformExtensionContext {
            extension_manager: Some(Arc::downgrade(&agent.extension_manager)),
            session_manager: Arc::clone(&agent.config.session_manager),
        })
        .unwrap();
        let mut args = JsonObject::new();
        args.insert("module_path".into(), Value::String(path.into()));
        let capability =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true);
        client
            .handle_read_module(Some(args), capability, &session.id)
            .await
            .map(|result| match &result.content[0].raw {
                RawContent::Text(text) => text.text.clone(),
                _ => panic!("expected text"),
            })
    }

    /// A script that reaches for a person tool is told to call it directly, not "Module not
    /// found", the dead end that made GPT-5.5 tell the person a `kb_delete_base` could not be
    /// done. A worker tool's miss keeps its plain answer, and a granted chat's `crew` module
    /// still lists its worker tools.
    #[tokio::test]
    async fn a_script_reaching_for_a_person_tool_is_told_to_call_it_directly() {
        let (agent, session) = crew_chat("A chat").await;
        let answers = crate::crew::tool_host::with_host_for_tests(host(), async {
            let mut answers = Vec::new();
            for path in ["crew", "crew/change", "crew/read", "crew/connections"] {
                answers.push(read_module(&agent, &session, path).await);
            }
            answers
        })
        .await;
        for (path, answer) in ["crew", "crew/change", "crew/read"].iter().zip(&answers) {
            let refusal = answer.as_ref().expect_err("nothing to import");
            assert!(refusal.contains(&format!("`{path}`")), "{refusal}");
            assert!(refusal.contains("call them directly"), "{refusal}");
            assert!(!refusal.contains('\u{2014}') && !refusal.contains('\u{2013}'));
        }
        assert_eq!(
            answers[3].as_ref().map_err(String::as_str),
            Err("Tool not found: crew/connections")
        );

        let (granted, granted_session) = crew_chat("A granted chat").await;
        let crew = crate::crew::install_test_scope(&granted_session.id, None).await;
        let (module, change) = crate::crew::tool_host::with_host_for_tests(host(), async {
            (
                read_module(&granted, &granted_session, "crew").await,
                read_module(&granted, &granted_session, "crew/change").await,
            )
        })
        .await;
        crate::crew::remove_test_scope(&crew, &granted_session.id).await;
        let module = module.expect("a granted chat imports its worker tools");
        assert!(
            module.contains("connections") && module.contains("request"),
            "{module}"
        );
        assert!(change
            .expect_err("never a person tool")
            .contains("call them directly"));
    }

    /// Defence in depth: should a binding for a person tool ever reach the sub-call door, it is
    /// refused before dispatch, ahead of the permission judge, with the same direct-call
    /// sentence. Today the catalogue strip means none can.
    #[tokio::test]
    async fn a_script_call_of_a_person_tool_is_refused_before_dispatch() {
        let capability =
            crate::privacy::CallCapability::for_test(crate::privacy::ProviderTier::Private, true);
        let cancel = CancellationToken::new();
        for tool in crate::crew::tool_host::PersonTool::ALL {
            let refusal = CodeExecutionClient::admit_sub_call(
                "a-chat",
                capability,
                None,
                tool.name(),
                r##"{"action":"send","params":{"channel":"#general","text":"hi"}}"##,
                None,
                &cancel,
            )
            .await
            .expect_err("a person tool never runs from a script");
            assert_eq!(refusal.kind, "person_tool_in_script");
            assert!(
                refusal.error.contains("call them directly"),
                "{}",
                refusal.error
            );
        }
        // A grant's worker tool is not a person tool: it passes this door.
        assert!(CodeExecutionClient::admit_sub_call(
            "a-chat",
            capability,
            None,
            "crew__request",
            "{}",
            None,
            &cancel,
        )
        .await
        .is_ok());
    }

    /// Live check F6: a script's question that asks to wait is refused before dispatch, because a
    /// script hands no view on and nobody would see the question. The refusal sends the model to
    /// the direct call, never says a question is open, and gives the person one plain line. The
    /// same call without `wait`, and a tool of another server, pass this door.
    #[tokio::test]
    async fn a_script_question_that_waits_is_refused_before_dispatch() {
        async fn admit(tool: &str, arguments: &str) -> Result<String, PreDispatchRefusal> {
            CodeExecutionClient::admit_sub_call(
                "a-chat",
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    true,
                ),
                None,
                tool,
                arguments,
                None,
                &CancellationToken::new(),
            )
            .await
        }
        const ASKS: &str = r#"{"express":"root = Question(\"Which assay?\", [\"RNA-seq\", \"ATAC-seq\"])","wait":true}"#;
        for tool in ["a2ui__present_surface", "autovisualiser__present_surface"] {
            let refusal = admit(tool, ASKS)
                .await
                .expect_err("a script cannot wait for an answer");
            assert_eq!(refusal.kind, WAIT_IN_SCRIPT, "{tool}");
            assert!(
                refusal
                    .error
                    .contains("call `a2ui__present_surface` directly"),
                "{}",
                refusal.error
            );
            for claim in ["No answer yet", "stays open", "still open"] {
                assert!(!refusal.error.contains(claim), "{}", refusal.error);
            }
            assert_eq!(refusal.user_note.as_deref(), Some(WAIT_IN_SCRIPT_NOTE));
        }
        for (tool, arguments) in [
            (
                "a2ui__present_surface",
                r#"{"express":"root = Text(\"A\")"}"#,
            ),
            (
                "a2ui__present_surface",
                r#"{"express":"root = Text(\"A\")","wait":false}"#,
            ),
            ("custom__present_surface", ASKS),
            ("a2ui__describe_catalog", r#"{"wait":true}"#),
        ] {
            assert!(admit(tool, arguments).await.is_ok(), "{tool} {arguments}");
        }
    }

    /// The same backstop holds Model setup's and Settings' read and change tools, so a binding
    /// for one that ever reached the sub-call door could not act as the person twice on a
    /// retried script. Each refusal names the capability's own two tools; a name that only
    /// shares the prefix passes.
    ///
    /// By identity, as the catalogue strip is: the same calls in a chat whose `models` or
    /// `settings` is an extension of the person's own pass this door, as any extension's do.
    #[tokio::test]
    async fn a_script_call_of_model_setup_or_settings_is_refused_before_dispatch() {
        use crate::agents::person_tools::{test_clients, PERSON_ONLY};

        /// What the sub-call door answers a script's call of `tool` in `manager`'s chat.
        async fn admit(
            manager: &std::sync::Weak<crate::agents::ExtensionManager>,
            tool: &str,
        ) -> Result<String, PreDispatchRefusal> {
            CodeExecutionClient::admit_sub_call(
                "a-chat",
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    true,
                ),
                None,
                tool,
                r#"{"key":"theme","value":"dark"}"#,
                Some(manager),
                &CancellationToken::new(),
            )
            .await
        }

        for person_only in PERSON_ONLY {
            let tools = [person_only.read_tool(), person_only.change_tool()];
            let prefix = person_only.extension_key();
            let own_chat = crew_chat("A chat").await.0;
            let own = Arc::downgrade(&own_chat.extension_manager);
            test_clients::load(
                &own_chat.extension_manager,
                person_only,
                test_clients::own_client(person_only),
            )
            .await;
            let their_chat = crew_chat("A chat with their own").await.0;
            let theirs = Arc::downgrade(&their_chat.extension_manager);
            test_clients::load(
                &their_chat.extension_manager,
                person_only,
                test_clients::persons_own(person_only),
            )
            .await;
            for tool in tools {
                let refusal = admit(&own, tool)
                    .await
                    .expect_err("a person tool never runs from a script");
                assert_eq!(refusal.kind, "person_tool_in_script", "{tool}");
                let pair = format!("`{}` and `{}`", tools[0], tools[1]);
                assert!(
                    refusal.error.contains(&pair) && refusal.error.contains("call them directly"),
                    "{tool}: {}",
                    refusal.error
                );
                assert!(
                    admit(&theirs, tool).await.is_ok(),
                    "the person's own {tool} was refused"
                );
            }
            for other in [
                format!("{prefix}__other"),
                format!("{prefix}x__read"),
                format!("my_{prefix}__change"),
            ] {
                assert!(
                    admit(&own, &other).await.is_ok(),
                    "{other} is not a person tool"
                );
            }
        }
    }

    /// `read_module` on Model setup's or Settings' module, or on either of its tools, says
    /// they are direct calls in a chat that holds the capability, and is the plain miss in one
    /// that does not. Where the name is an extension of the person's own, it reads that
    /// extension's module, as it reads any.
    #[tokio::test]
    async fn read_module_explains_that_model_setup_and_settings_are_direct_calls() {
        use crate::agents::person_tools::{test_clients, PERSON_ONLY};
        for person_only in PERSON_ONLY {
            let key = person_only.extension_key();
            let change = format!("{key}/change");
            let (agent, session) = crew_chat("A chat").await;

            for (path, miss) in [
                (key, format!("Module not found: {key}")),
                (change.as_str(), format!("Tool not found: {key}/change")),
            ] {
                assert_eq!(read_module(&agent, &session, path).await, Err(miss));
            }

            test_clients::load(
                &agent.extension_manager,
                person_only,
                test_clients::own_client(person_only),
            )
            .await;
            let pair = format!(
                "`{}` and `{}`",
                person_only.read_tool(),
                person_only.change_tool()
            );
            for path in [key, change.as_str(), &format!("/{key}/read")] {
                let error = read_module(&agent, &session, path)
                    .await
                    .expect_err("never importable");
                assert!(
                    error.contains("can't be imported or called from a script")
                        && error.contains(&pair),
                    "{path}: {error}"
                );
            }
            assert_eq!(
                read_module(&agent, &session, &format!("{key}/list")).await,
                Err(format!("Tool not found: {key}/list"))
            );

            test_clients::load(
                &agent.extension_manager,
                person_only,
                test_clients::persons_own(person_only),
            )
            .await;
            let module = read_module(&agent, &session, key)
                .await
                .unwrap_or_else(|error| panic!("the person's own {key}: {error}"));
            assert!(
                module.contains("read") && module.contains("change"),
                "{module}"
            );
            read_module(&agent, &session, &change)
                .await
                .unwrap_or_else(|error| panic!("the person's own {change}: {error}"));
        }
        let (agent, session) = crew_chat("Another chat").await;
        assert_eq!(
            read_module(&agent, &session, "modelsx").await,
            Err("Module not found: modelsx".to_string())
        );
    }

    /// Crew's sentence is the one it always had: generalising the refusal to Model setup and
    /// Settings moved no word of it.
    #[test]
    fn crew_keeps_its_script_refusal_sentence() {
        assert_eq!(
            person_tool_script_refusal(
                "crew__change",
                crate::agents::person_tools::PersonCapability::Crew
            ),
            "`crew__change` can't be imported or called from a script. Crew's tools that act as \
             the person are direct calls, so each change gets its own approval and a retried \
             call is applied once. If `crew__read` and `crew__change` are on your tool list, \
             call them directly. If they are not, this chat can't use them."
        );
    }

    /// A chat holding a Crew grant imports exactly the grant's two worker tools, and never a
    /// person tool, which gate B-1 refuses it.
    #[tokio::test]
    async fn a_granted_chat_imports_only_the_grant_s_worker_tools() {
        let (agent, session) = crew_chat("A granted chat").await;
        let crew = crate::crew::install_test_scope(&session.id, None).await;
        let listed =
            crate::crew::tool_host::with_host_for_tests(host(), crew_module(&agent, &session))
                .await;
        crate::crew::remove_test_scope(&crew, &session.id).await;
        assert_eq!(listed, ["connections", "request"]);
    }

    /// Any other session, a subagent here, imports no Crew tool at all.
    #[tokio::test]
    async fn a_subagent_imports_no_crew_tool() {
        let temp = tempfile::TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new(temp.path().to_path_buf()));
        let session = sessions
            .create_session(
                temp.path().to_path_buf(),
                "A subagent".into(),
                SessionType::SubAgent,
            )
            .await
            .unwrap();
        std::mem::forget(temp);
        let agent = Agent::with_config(AgentConfig::new(
            sessions,
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        agent
            .add_extension(ExtensionConfig::Platform {
                name: crate::agents::crew_extension::EXTENSION_NAME.into(),
                description: "Crew".into(),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await
            .unwrap();
        let listed =
            crate::crew::tool_host::with_host_for_tests(host(), crew_module(&agent, &session))
                .await;
        assert!(listed.is_empty(), "{listed:?}");
    }
}
