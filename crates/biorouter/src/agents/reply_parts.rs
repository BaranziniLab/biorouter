use super::first_use::GuideSet;
use super::tool_families::FamilyProjection;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_stream::try_stream;
use futures::stream::StreamExt;
use serde_json::{json, Value};
use tracing::debug;

use super::super::agents::Agent;
use super::cache_keepalive;
use crate::conversation::message::{Message, MessageContent, ToolRequest};
use crate::conversation::Conversation;
use crate::providers::base::{
    stream_from_single_message, MessageStream, Provider, ProviderSteerReceiver, ProviderUsage,
};
use crate::providers::errors::ProviderError;
use crate::providers::toolshim::{
    convert_tool_messages_to_text, interpret_tool_requests_from_text,
    modify_system_prompt_for_tool_json, OllamaInterpreter, ToolInterpreter,
};

use crate::agents::code_execution_extension::EXTENSION_NAME as CODE_EXECUTION_EXTENSION;
use crate::agents::final_output_tool::FINAL_OUTPUT_TOOL_NAME;
use crate::agents::person_tools::PersonCapability;
use crate::agents::subagent_tool::{SUBAGENT_TOOL_NAME, SUBAGENT_TOOL_PREFIXED};
use crate::session::SessionType;

const SUBAGENT_STEERING_INSTRUCTIONS: &str = "A human can send a new user message directly into this subagent while it is running. At the next safe boundary, the newest direct user message supersedes any conflicting earlier task instruction. Act on it immediately before continuing prior work; do not merely record it or finish the old task first.";
use crate::session::session_manager::UsageLedgerEntry;
use rmcp::model::{CallToolRequestParams, ErrorCode, ErrorData, Tool};

/// The inspector name on the refusal [`offered_tool_for_name`] writes for a bare
/// tool name that names no offered tool, or more than one. It is not a
/// registered inspector: the refusal is decided when the model's calls are first
/// matched against the tools this turn offered, and it joins the inspection
/// results only so the denial path writes it like any other refusal.
pub(crate) const OFFERED_ROSTER_INSPECTOR_NAME: &str = "offered_roster";

/// How many offered tool names the refusal for an unknown bare name lists.
const UNKNOWN_NAME_LISTED_TOOLS: usize = 20;

/// What a model's tool name means against the tools this turn offered.
#[derive(Debug)]
pub(crate) enum OfferedToolName<'a> {
    /// The tool offered under exactly this name, or, for a bare name (no `__`),
    /// the one offered tool whose name ends in `__<name>`.
    Offered(&'a Tool),
    /// Not resolved here: a name with an extension prefix that no offered tool
    /// carries, or the bare spawn tool, which has its own refusals. Dispatch
    /// decides, as it always has.
    Unresolved,
    /// A bare name that matches no offered tool, or more than one. Never run;
    /// the text is what the model is told, and it names only offered tools.
    Refused(String),
}

/// Match a model's tool name against the tools this turn offered (#545).
///
/// Models that know only the unprefixed tool names (`shell` for
/// `developer__shell`) used to get "Tool 'shell' not found" and nothing to pick
/// from. A bare name that ends exactly one offered tool's name is that tool, and
/// is renamed BEFORE inspection, so managed policy, hooks and permissions judge
/// the name that will run. A bare name that matches none or several is refused
/// with the offered names it could mean.
///
/// ⚠ `tools` must be the roster this turn OFFERED (Gate E filtered, Code
/// Execution narrowed, the toolshim's roster when the native one is empty), never
/// the extension manager's full roster: the refusal lists names, and a hidden
/// private server's tool names must never reach a public model.
///
/// A name whose extension prefix is an id Biorouter renamed since
/// (`gptragent__r`, read from a transcript, a skill or a workflow) is the
/// renamed tool (`gptr__r`) when, and only when, this turn offered that tool
/// ([`crate::config::extension_renames::current_tool_name`]). It is resolved
/// here, before inspection, for the same reason a bare name is (I5).
pub(crate) fn offered_tool_for_name<'a>(tools: &'a [Tool], name: &str) -> OfferedToolName<'a> {
    if let Some(tool) = tools.iter().find(|tool| tool.name == name) {
        return OfferedToolName::Offered(tool);
    }
    if let Some(tool) = offered_renamed_tool(tools, name) {
        return OfferedToolName::Offered(tool);
    }
    if name.contains("__") {
        return OfferedToolName::Unresolved;
    }
    let suffix = format!("__{name}");
    let matches: Vec<&Tool> = tools
        .iter()
        .filter(|tool| tool.name.ends_with(suffix.as_str()))
        .collect();
    match matches.as_slice() {
        [tool] => OfferedToolName::Offered(tool),
        [] if crate::agents::agent::is_spawn_tool_call(name) => OfferedToolName::Unresolved,
        [] => OfferedToolName::Refused(unknown_bare_name_refusal(name, tools)),
        several => OfferedToolName::Refused(format!(
            "`{name}` matches more than one tool offered for this turn, so the call was not \
             run. Call one of them by its full name: {}.",
            quoted_tool_names(several.iter().map(|tool| tool.name.as_ref()))
        )),
    }
}

/// The offered tool `name` means after an extension rename, if `name` carries a
/// renamed extension's old id and the tool under its current name is offered.
/// Never anything outside `tools`.
///
/// Not while both ids are held: `current_tool_name` leaves the name alone
/// while `config.yaml` holds both, and a chat that offers any tool under the
/// old id holds that extension too, so the old name is its own tool there and
/// never one of the other install's.
fn offered_renamed_tool<'a>(tools: &'a [Tool], name: &str) -> Option<&'a Tool> {
    let current = crate::config::extension_renames::current_tool_name(name);
    let (target, _) = current.split_once("__")?;
    if current == name
        || !crate::config::extension_renames::current_family_proof(target).unwrap_or(false)
    {
        return None;
    }
    let rename = crate::config::extension_renames::rename_touching(target)?;
    if tools.iter().any(|tool| {
        tool.name
            .split_once("__")
            .is_some_and(|(id, _)| id != target && rename.contains(id))
    }) {
        return None;
    }
    tools.iter().find(|tool| tool.name == current.as_ref())
}

const SCRIPT_TOOL: &str = "code_execution__execute_code";

/// Added to that refusal while scripts are on offer: the roster leaves out the
/// tools only a script can import. No name is given, because this function sees
/// the offered roster alone.
const SCRIPT_ONLY_TOOLS_HINT: &str = " Some tools can be called only from a script: the \
     `Tools:` lines name them and the module to import them from inside \
     `code_execution__execute_code`.";

/// The refusal for a bare name no offered tool ends in, listing up to
/// [`UNKNOWN_NAME_LISTED_TOOLS`] offered names, closest first.
fn unknown_bare_name_refusal(name: &str, tools: &[Tool]) -> String {
    match offered_names_listing(name, tools) {
        Some(listing) => {
            let scripts = if tools.iter().any(|tool| tool.name == SCRIPT_TOOL) {
                SCRIPT_ONLY_TOOLS_HINT
            } else {
                ""
            };
            format!(
                "No tool named `{name}` is offered for this turn, so the call was not run. \
                 {listing}{scripts}"
            )
        }
        None => {
            format!("No tool named `{name}` is offered for this turn, so the call was not run.")
        }
    }
}

/// "Tools offered for this turn include …" for a name nobody offered: up to
/// [`UNKNOWN_NAME_LISTED_TOOLS`] names from `tools` (the roster this turn
/// offered, never a wider one), closest to `name` first, then the tools of the
/// extension it names, then roster order. `None` when nothing was offered.
fn offered_names_listing(name: &str, tools: &[Tool]) -> Option<String> {
    if tools.is_empty() {
        return None;
    }
    // Close first: `developer_shell` reads as `developer__shell`, `shell_status`
    // or `status` sits beside `developer__shell_status`, and `developer__shel`
    // beside `developer__shell`.
    let wanted = name.to_ascii_lowercase();
    let (wanted_prefix, wanted_bare) = match wanted.rsplit_once("__") {
        Some((prefix, bare)) => (Some(prefix), bare),
        None => (None, wanted.as_str()),
    };
    let close = |tool: &Tool| {
        let full = tool.name.to_ascii_lowercase();
        let bare = full
            .rsplit_once("__")
            .map_or(full.as_str(), |(_, bare)| bare);
        full.replace("__", "_") == wanted.replace("__", "_")
            || (!bare.is_empty()
                && !wanted_bare.is_empty()
                && (bare.contains(wanted_bare) || wanted_bare.contains(bare)))
    };
    let same_extension = |tool: &Tool| {
        wanted_prefix.is_some_and(|prefix| {
            tool.name
                .to_ascii_lowercase()
                .rsplit_once("__")
                .is_some_and(|(owner, _)| owner == prefix)
        })
    };
    let mut ranked: Vec<&Tool> = tools.iter().collect();
    ranked.sort_by_key(|tool| (!close(tool), !same_extension(tool)));
    let listed = quoted_tool_names(
        ranked
            .iter()
            .take(UNKNOWN_NAME_LISTED_TOOLS)
            .map(|tool| tool.name.as_ref()),
    );
    let more = tools.len().saturating_sub(UNKNOWN_NAME_LISTED_TOOLS);
    let more = if more > 0 {
        format!(" (and {more} more)")
    } else {
        String::new()
    };
    Some(format!(
        "Tools offered for this turn include {listed}{more}. Call a tool by its full name."
    ))
}

/// The refusal for a prefixed name nobody offered whose extension this turn DID offer
/// (preview 6, L2): `settings__search`, the search action of `settings__read` called as a tool,
/// raised an approval card with risk unknown for a tool that does not exist. Such a name is
/// refused at admission like an unknown bare name, naming the tools that extension offers and
/// the actions each takes. `None` for a name this turn offered or renamed, a bare name, and a
/// name whose extension offered nothing here (an extension enabled in the same reply is routed
/// by dispatch, as before). The caller also leaves alone every name some extension really
/// lists, and every name the agent loop routes itself, so no real tool skips its inspection.
///
/// ⚠ `tools` is the roster this turn offered: the refusal names only those tools.
fn unknown_tool_of_an_offered_extension(name: &str, tools: &[Tool]) -> Option<String> {
    if !matches!(
        offered_tool_for_name(tools, name),
        OfferedToolName::Unresolved
    ) {
        return None;
    }
    let (owner, _) = name.split_once("__")?;
    let siblings: Vec<&Tool> = tools
        .iter()
        .filter(|tool| {
            tool.name
                .split_once("__")
                .is_some_and(|(prefix, _)| prefix == owner)
        })
        .collect();
    if siblings.is_empty() {
        return None;
    }
    let listed = siblings
        .iter()
        .take(UNKNOWN_NAME_LISTED_TOOLS)
        .map(|tool| match tool_actions(tool) {
            Some(actions) => format!("`{}` (action: {actions})", tool.name),
            None => format!("`{}`", tool.name),
        })
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "No tool named `{name}` is offered for this turn, so the call was not run. \
         `{owner}` offers {listed}. Call one of them by its full name."
    ))
}

/// The values a tool's `action` argument takes, when its schema lists them.
fn tool_actions(tool: &Tool) -> Option<String> {
    let actions = tool
        .input_schema
        .get("properties")?
        .get("action")?
        .get("enum")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    (!actions.is_empty()).then(|| actions.join(", "))
}

/// What a not-found answer for a prefixed name nobody offered (`developer__shel`)
/// gets appended (#545), so it lists real names as the bare-name refusal does.
/// The call still goes to dispatch, which may route a name the roster did not
/// list (a frontend or platform tool, an extension enabled this turn); the hint
/// is added only when dispatch answers that no such tool exists.
fn unoffered_prefixed_name_hint(name: &str, tools: &[Tool]) -> Option<String> {
    if !name.contains("__")
        || tools.iter().any(|tool| tool.name == name)
        || offered_renamed_tool(tools, name).is_some()
    {
        return None;
    }
    let listing = offered_names_listing(name, tools)?;
    Some(format!(
        "No tool named `{name}` is offered for this turn. {listing}"
    ))
}

/// Whether a failed call's error says its tool does not exist: the extension
/// manager's `Tool '…' not found`, or an MCP server's `tool not found`.
pub(crate) fn is_tool_not_found_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("tool") && message.contains("not found")
}

/// `req` as it will be inspected and run: renamed to the offered tool it means,
/// its arguments coerced to that tool's schema and the tool's `_meta` attached.
/// A bare name that means no offered tool, or several, is left as written and
/// its refusal is added to `admission_denials`.
fn offered_request(
    req: &ToolRequest,
    tools: &[Tool],
    unknown_names: &HashMap<String, String>,
    admission_denials: &mut Vec<crate::tool_inspection::InspectionResult>,
    unresolved_name_hints: &mut HashMap<String, String>,
) -> ToolRequest {
    let mut coerced_req = req.clone();
    if let Ok(ref mut tool_call) = coerced_req.tool_call {
        // A name no extension lists, of an extension this turn offered: refused here, with
        // no card (preview 6, L2).
        if let Some(reason) = unknown_names.get(tool_call.name.as_ref()) {
            admission_denials.push(crate::tool_inspection::InspectionResult {
                tool_request_id: req.id.clone(),
                action: crate::tool_inspection::InspectionAction::Deny,
                reason: reason.clone(),
                confidence: 1.0,
                inspector_name: OFFERED_ROSTER_INSPECTOR_NAME.to_string(),
                finding_id: None,
            });
            return coerced_req;
        }
        if let Some(hint) = unoffered_prefixed_name_hint(tool_call.name.as_ref(), tools) {
            unresolved_name_hints.insert(req.id.clone(), hint);
        }
        match offered_tool_for_name(tools, tool_call.name.as_ref()) {
            OfferedToolName::Offered(tool) => {
                // The provider-authored name stays in the raw response, so the
                // execution audit records both.
                // A prefixed request keeps its declared identity until dispatch checks the
                // live roster again. Bare shorthand still acquires the offered tool's prefix.
                if !tool_call.name.contains("__") {
                    tool_call.name = tool.name.clone();
                }
                let schema_value = Value::Object(tool.input_schema.as_ref().clone());
                tool_call.arguments =
                    coerce_tool_arguments(tool_call.arguments.clone(), &schema_value);

                if let Some(ref meta) = tool.meta {
                    coerced_req.tool_meta = serde_json::to_value(meta).ok();
                }
            }
            OfferedToolName::Unresolved => {}
            OfferedToolName::Refused(reason) => {
                admission_denials.push(crate::tool_inspection::InspectionResult {
                    tool_request_id: req.id.clone(),
                    action: crate::tool_inspection::InspectionAction::Deny,
                    reason,
                    confidence: 1.0,
                    inspector_name: OFFERED_ROSTER_INSPECTOR_NAME.to_string(),
                    finding_id: None,
                });
            }
        }
    }
    coerced_req
}

fn quoted_tool_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn attach_skill_inventory(
    extensions_info: &mut [crate::agents::extension::ExtensionInfo],
    inventory: &str,
) -> bool {
    let Some(skills) = extensions_info.iter_mut().find(|info| {
        info.classification == crate::agents::extension::ExtensionClassification::Capability
            && info.name.eq_ignore_ascii_case("skills")
    }) else {
        return false;
    };
    if !inventory.is_empty() {
        skills.instructions.push_str("\n\n");
        skills.instructions.push_str(inventory);
    }
    true
}

pub(super) fn attach_effective_tool_rosters(
    extensions_info: &mut [crate::agents::extension::ExtensionInfo],
    available_tools: &[Tool],
    directly_callable_tools: &[Tool],
) {
    let browser_offered = browser_tools_offered(available_tools);
    for info in extensions_info {
        info.tool_roster_known = true;
        let prefix = format!("{}__", info.name);
        info.available_tools = available_tools
            .iter()
            .filter_map(|tool| tool.name.strip_prefix(&prefix).map(str::to_string))
            .collect();
        info.directly_callable_tools = directly_callable_tools
            .iter()
            .filter_map(|tool| tool.name.strip_prefix(&prefix).map(str::to_string))
            .collect();
        info.available_tools.sort();
        info.directly_callable_tools.sort();

        // ⚠ **`info.name` is the manager's map KEY, not the extension's declared
        // name.** `get_extensions_info` yields the normalized key, so Workspace
        // arrives as `workspace` while `EXTENSION_NAME` is the literal
        // `"Workspace"` — the comparison could never be true and this whole
        // branch was dead, leaving the full Workspace instructions in the prompt
        // even when only the delegation tools were callable. Code Execution's
        // constant happens to be already-normalized (`code_execution`), which is
        // exactly why the same bug next door does not show.
        if info.classification == crate::agents::extension::ExtensionClassification::Capability
            && info.name
                == crate::config::extensions::name_to_key(
                    crate::agents::workspace_extension::EXTENSION_NAME,
                )
            && !info
                .available_tools
                .iter()
                .any(|tool| tool == "workspace_open")
        {
            info.instructions = "Workspace delegation-only mode. Use only the exact effective roster above to spawn, inspect, steer, watch, or close work. Panel control, opening arbitrary conversations, and changing another conversation's tools are unavailable unless their tools are explicitly listed.".to_string();
        }
        if info.classification == crate::agents::extension::ExtensionClassification::Capability
            && info.name == CODE_EXECUTION_EXTENSION
            && !info
                .available_tools
                .iter()
                .any(|tool| tool == "execute_code")
        {
            info.instructions = "Code Execution is restricted to the effective inspection tools above. Do not run code or hide other direct tools unless `execute_code` is present.".to_string();
        }
        // Same idiom, third capability. Skills' prose names seven operations,
        // and `get_extensions_info` — which is what puts that prose in EVERY
        // turn's system prompt — is filtered by `allowed_extension_keys` and
        // never by the conversation's effective roster. An application
        // agent is granted `searchSkills` + `loadSkill` and read instructions
        // for five more that answer with a refusal.
        //
        // Unlike the two above this one does not swap in a fixed sentence: the
        // narrowed prose is generated from the roster, so it stays correct for
        // any subset rather than for the one subset somebody thought of. The
        // full-roster case is rebuilt from the same table and is byte-identical
        // to the static text, so the arm is a no-op wherever nothing was taken
        // away — which is why it is not gated on a marker tool.
        //
        // `available_tools`, not `directly_callable_tools`: Code Execution
        // narrowing is not a loss of capability (the tools stay reachable from
        // a script) and must not rewrite this prose.
        if info.classification == crate::agents::extension::ExtensionClassification::Capability
            && info.name
                == crate::config::extensions::name_to_key(
                    crate::agents::skills_extension::EXTENSION_NAME,
                )
        {
            info.instructions =
                crate::agents::skills_extension::instructions_for_operations(&info.available_tools);
        }
        // AD-16: Copilot's instructions send web pages to the Biorouter Browser's tools, which
        // this roster may not offer (a subagent, a scheduled run, the CLI, `serve`, a chat that
        // switched the browser off). Worded for the roster, as the arms above are.
        if info.name == COPILOT_EXTENSION_KEY {
            info.instructions = biorouter_mcp::computer_use::contract::routing_for_roster(
                &info.instructions,
                browser_offered,
            );
        }
    }
}

/// Biorouter Copilot's extension key, kept from its legacy name for saved configuration.
const COPILOT_EXTENSION_KEY: &str = "computercontroller";

fn browser_tools_offered(tools: &[Tool]) -> bool {
    tools
        .iter()
        .any(|tool| crate::security::browser_use::is_reserved_browser_name(&tool.name))
}

/// AD-16 for the tool list itself: Copilot's `get_app_state` description points at
/// `browser_open`. Worded for the roster the model is given, so a roster with no browser tool
/// does not name one. Pass the whole roster, never one extension's slice.
pub(crate) fn route_copilot_for_roster(tools: &mut [Tool]) {
    let browser_offered = browser_tools_offered(tools);
    let prefix = format!("{COPILOT_EXTENSION_KEY}__");
    for tool in tools
        .iter_mut()
        .filter(|tool| tool.name.starts_with(&prefix))
    {
        let routed = tool.description.as_deref().map(|description| {
            biorouter_mcp::computer_use::contract::routing_for_roster(description, browser_offered)
        });
        if let Some(routed) = routed {
            if tool.description.as_deref() != Some(routed.as_str()) {
                tool.description = Some(routed.into());
            }
        }
    }
}

pub(super) fn add_core_platform_capability(
    extensions_info: &mut Vec<crate::agents::extension::ExtensionInfo>,
    tools: &[Tool],
) {
    if tools.iter().any(|tool| tool.name.starts_with("platform__"))
        && !extensions_info.iter().any(|info| info.name == "platform")
    {
        extensions_info.push(crate::agents::extension::ExtensionInfo::capability(
            "platform",
            "Core Biorouter operations supplied by the current application session. Use only the exact effective roster; knowledge ingestion appears here only while Knowledge is enabled.",
            false,
        ));
    }
}

fn coerce_value(s: &str, schema: &Value) -> Value {
    let type_str = schema.get("type");

    match type_str {
        Some(Value::String(t)) => match t.as_str() {
            "number" | "integer" => try_coerce_number(s),
            "boolean" => try_coerce_boolean(s),
            _ => Value::String(s.to_string()),
        },
        Some(Value::Array(types)) => {
            // Try each type in order
            for t in types {
                if let Value::String(type_name) = t {
                    match type_name.as_str() {
                        "number" | "integer" if s.parse::<f64>().is_ok() => {
                            return try_coerce_number(s)
                        }
                        "boolean" if matches!(s.to_lowercase().as_str(), "true" | "false") => {
                            return try_coerce_boolean(s)
                        }
                        _ => continue,
                    }
                }
            }
            Value::String(s.to_string())
        }
        _ => Value::String(s.to_string()),
    }
}

fn try_coerce_number(s: &str) -> Value {
    if let Ok(n) = s.parse::<f64>() {
        if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
            json!(n as i64)
        } else {
            json!(n)
        }
    } else {
        Value::String(s.to_string())
    }
}

fn try_coerce_boolean(s: &str) -> Value {
    match s.to_lowercase().as_str() {
        "true" => json!(true),
        "false" => json!(false),
        _ => Value::String(s.to_string()),
    }
}

pub(super) fn coerce_tool_arguments(
    arguments: Option<serde_json::Map<String, Value>>,
    tool_schema: &Value,
) -> Option<serde_json::Map<String, Value>> {
    let args = arguments?;

    let properties = tool_schema.get("properties").and_then(|p| p.as_object())?;

    let mut coerced = serde_json::Map::new();

    for (key, value) in args.iter() {
        let coerced_value =
            if let (Value::String(s), Some(prop_schema)) = (value, properties.get(key)) {
                coerce_value(s, prop_schema)
            } else {
                value.clone()
            };
        coerced.insert(key.clone(), coerced_value);
    }

    Some(coerced)
}

/// Survives the code-execution tool filter?
///
/// When the `code_execution` extension is active the model is meant to reach
/// ordinary tools by *writing code*, so the tool list collapses to
/// `code_execution__*`. The exemptions below are the tools code cannot express.
///
/// ⚠ **The premise of the whole filter is that a dropped tool is still
/// reachable by writing code.** Anything the JS catalogue cannot list must be
/// exempted here or it becomes reachable from NOWHERE. The catalogue is
/// [`ExtensionManager::get_prefixed_tools_excluding`], so the question this
/// predicate has to answer for is "is this tool in **that catalogue**".
///
/// That is NOT the same question as "is this tool in the `ExtensionManager`",
/// and reading it that way is how the class stayed open after issue #141 was
/// closed for one family. Four families are absent from the catalogue, and only
/// one of them for the reason "not in the manager":
///
/// * the `platform__*` tools — dispatched by [`Agent::dispatch_tool_call`] and
///   in no extension at all. Dropping them left `platform.ingest_source`
///   answering `Module not found: platform` with no direct call to fall back to
///   (issue #141): it cost the chat knowledge ingestion, scheduler management,
///   and BR-7's recovery path for an offloaded tool result, whose stub tells the
///   model to call `platform__read_session_blob`.
/// * `workflow__final_output` — pushed onto the roster by
///   [`Agent::list_tools_for`] from the Agent's own `final_output_tool`, and
///   dispatched by the agent loop. `code_execution` is `default_enabled: true`,
///   so without this exemption a workflow armed with `response.json_schema` has
///   no way at all to emit its structured output.
/// * the frontend tools — held in `Agent::frontend_tools`, appended in
///   [`Agent::prepare_model_tool_surface`] and executed by the interface, so
///   they are neither importable nor dispatchable from the sandbox. They are the
///   one dynamic family, which is why this predicate has to be *told* their
///   names rather than recognising them by shape.
/// * `workspace__subagent` — the one family that IS in the manager: the
///   catalogue builder strips it on the way out, for the same reason it is
///   exempted here.
///
/// The catalogue also strips, as a POLICY, the tools a script may not run
/// ([`runs_only_from_the_agent_loop`]: `kb_delete_base` and Crew's person
/// tools), and this keeps them by asking the same predicate.
///
/// The remaining `workspace__*` tools are in the catalogue and exempted anyway,
/// because operating the daemon and the GUI from inside the sandbox is not what
/// that surface is for. That is deliberate and safe: an exemption may be a
/// SUPERSET of the rule, and only a shortfall reaches nowhere. The guard that
/// pins the shortfall direction end-to-end is
/// `every_tool_absent_from_the_code_execution_catalogue_stays_directly_callable`
/// below.
///
/// The five Todo tools are the second superset exemption: in the catalogue AND
/// kept, for a reason about models rather than plumbing. A planning tool that
/// is reachable only by writing JavaScript inside `execute_code` is one a model
/// does not reach for — measured in the 2026-09-10 composer QA run, where the
/// collapsed roster had 18 tools, no `todo__*`, and the model built a checklist
/// exactly once, when told to. They are cheap structural calls, the same class
/// as the platform tools, and the planning gate (`agents::planning_gate`)
/// points a multi-step turn at `todo__todo_write` by name, which only works if
/// the model can call it.
///
/// Both name forms of the spawn tool are kept — models strip prefixes.
///
/// [`ExtensionManager::get_prefixed_tools_excluding`]: crate::agents::ExtensionManager::get_prefixed_tools_excluding
/// [`Agent::dispatch_tool_call`]: crate::agents::Agent
/// [`Agent::list_tools_for`]: crate::agents::Agent
/// [`Agent::prepare_model_tool_surface`]: crate::agents::Agent
pub(crate) fn survives_code_execution_filter(
    tool_name: &str,
    code_exec_prefix: &str,
    frontend_tool_names: &HashSet<String>,
) -> bool {
    tool_name.starts_with(code_exec_prefix)
        || crate::security::computer_use::is_computer_use_tool(tool_name)
        // BB-09: like Copilot's, the browser's tools stay direct, so their per-call grants and
        // visible driving are never hidden inside a script.
        || crate::security::browser_use::is_browser_tool(tool_name)
        || tool_name == SUBAGENT_TOOL_NAME
        || tool_name == SUBAGENT_TOOL_PREFIXED
        // Nested scripts always refuse Dictionary writes because they bypass the
        // tool inspector. A configured Dictionary therefore needs its direct tools.
        || matches!(
            tool_name,
            "dictionary__add_terms"
                | "dictionary__list_terms"
                | "dictionary__remove_added_terms"
        )
        // Nested global-memory access is refused; direct calls retain inspection.
        || matches!(
            tool_name,
            "memory__retrieve_memories"
                | "memory__remember_memory"
                | "memory__remove_memory_category"
                | "memory__remove_specific_memory"
        )
        // BR-40's separate poll tool used to need its own clause here, so a
        // model that spawned a background child could still collect it. BR-71
        // decision 23 deleted that tool: collecting a background child is now
        // `workspace_watch` / `workspace_read_conversation` / `workspace_close`,
        // which the `workspace__` prefix below already exempts.
        || tool_name.starts_with("workspace__")
        // The predicate, not a second hand-written list: `code_execution`'s
        // refusal path asks the same question, so a fifth platform tool is
        // covered by both the day it is added.
        || crate::agents::platform_tools::is_platform_tool_name(tool_name)
        // The one constant the workflow's structured-output tool is built from,
        // for the same reason.
        || tool_name == FINAL_OUTPUT_TOOL_NAME
        // Sampled by the caller from `Agent::frontend_tools` — there is no name
        // shape to test, because a frontend tool is named by whichever client
        // registered it.
        || frontend_tool_names.contains(tool_name)
        // The tools the sandbox may not RUN, as opposed to the ones it cannot
        // reach: `kb_delete_base` and Crew's two person tools. The catalogue
        // strips them (`ExtensionManager::get_prefixed_tools_excluding_for`)
        // and this keeps them directly callable, by the one predicate, so the
        // pair cannot drift into "dropped from the catalogue, dropped from the
        // roster" — the state that reaches nowhere, and the state
        // `kb_delete_base` shipped in for exactly one live run. What holds in
        // every chat: the caller, which knows which capabilities' own clients
        // this one holds, adds theirs by the same predicate. Crew's two are
        // taken to be Crew's here, as before: that only keeps a tool of the
        // same name on the roster, where the permission inspector still asks
        // about an extension of the person's own by identity.
        || runs_only_from_the_agent_loop(tool_name, &[PersonCapability::Crew])
        // The checklist: exact names, never a `todo__` prefix — see
        // `TODO_TOOL_NAMES` for why the prefix is not the builtin's to claim.
        || crate::agents::todo_extension::is_todo_tool_name(tool_name)
        // The decision tools: exact names. Called from a script, `decide`'s
        // nested question shape is flattened to `questions: object` in the
        // module signature, so a model guessed field names and failed until it
        // read the module (measured live), and the call left no `decide` card
        // in the transcript, only a script run. Directly callable, the model
        // sees the full schema and the batch summary card is drawn.
        || crate::agents::decisions_extension::is_decision_tool_name(tool_name)
        // A2UI's view tool, for the same reason. A script's call returns a text summary and draws
        // nothing, so a question asked from one could never be answered, and its `wait` is
        // refused there with "call it directly" (live check F6). Directly callable, the view is
        // drawn and a waiting question holds the turn for its answer.
        || tool_name == A2UI_VIEW_TOOL
        // The two everyday file and command tools, by exact name. A model reaches for them on
        // nearly every task, and a script around each call costs a round of JavaScript for one
        // command. They stay in the catalogue too, so a script can still import them. Their job
        // tools (`shell_status`, `shell_kill`) stay in scripts.
        || DIRECT_FILE_AND_COMMAND_TOOLS.contains(&tool_name)
}

/// The one A2UI tool a chat in Code Execution mode keeps on its roster.
const A2UI_VIEW_TOOL: &str = "a2ui__present_surface";

/// The Developer tools a chat in Code Execution mode keeps on its roster as well as in the
/// script catalogue.
const DIRECT_FILE_AND_COMMAND_TOOLS: [&str; 2] = ["developer__shell", "developer__text_editor"];

/// The tools a Code Execution script may never call, which the model therefore calls
/// directly. ONE predicate answers both lists:
/// [`ExtensionManager::get_prefixed_tools_excluding_for`] strips these from the script
/// catalogue, and [`survives_code_execution_filter`] keeps them on the model's roster. A tool
/// stripped from the first and not kept by the second reaches nowhere.
///
/// * `kb_delete_base`: deleting a knowledge base shows the person an approval naming the base
///   first, and a script's call is dispatched with no inspector chain to raise it.
/// * Crew's person tools, `crew__read` and `crew__change` (AO-12): the host keys each change
///   on the agent loop's id for the tool call (the daemon's `idempotency_key`), so a retried
///   call is applied once. A script's sub-call carries no such id, so every run of a retried
///   script would get a fresh key and could act as the person twice (post one message twice).
///   Called directly, the change also draws its own row and card rather than an
///   `execute_code` row.
/// * Model setup's and Settings' tools, `models__read`, `models__change`, `settings__read` and
///   `settings__change`, for the same reason as Crew's: a card needs the agent loop's call id.
///   The read tools join for simplicity, since scripting them gains nothing. By identity: only
///   where the capability is in `own`, the ones whose key the chat holds through their own
///   client (`ExtensionManager::own_person_clients`). A tool of one of those names served by an
///   extension of the person's own is importable into a script as any extension's is.
///
/// [`ExtensionManager::get_prefixed_tools_excluding_for`]: crate::agents::ExtensionManager::get_prefixed_tools_excluding_for
pub(crate) fn runs_only_from_the_agent_loop(tool_name: &str, own: &[PersonCapability]) -> bool {
    if tool_name == super::context_tool::CONTEXT_TOOL_NAME {
        return true;
    }
    crate::security::knowledge_delete::is_knowledge_delete_tool(tool_name)
        || crate::agents::person_tools::tool_in_chat(tool_name, own).is_some()
}

/// The names among `tools` that only the agent loop may run in a chat holding the clients `own`,
/// which the background option is therefore never put on.
pub(crate) fn names_run_only_from_the_agent_loop(
    tools: &[Tool],
    own: &[PersonCapability],
) -> HashSet<String> {
    tools
        .iter()
        .filter(|tool| runs_only_from_the_agent_loop(&tool.name, own))
        .map(|tool| tool.name.to_string())
        .collect()
}

fn code_execution_mode_is_active(loaded: bool, tools: &[Tool]) -> bool {
    loaded
        && tools
            .iter()
            .any(|tool| tool.name == format!("{CODE_EXECUTION_EXTENSION}__execute_code"))
}

/// Add the optional checklist `todo` field to the workhorse tools' schemas
/// (`todo_extension::TODO_SIDECAR_TOOLS`), so progress rides on a call the
/// model is making anyway instead of costing a request of its own.
///
/// Only while the checklist tools are on this roster: without them there is no
/// checklist to update, and the field would invite updates nothing applies. A
/// schema that already declares a `todo` property is left alone, because then
/// the field is the tool's and the host must not take it. The agent strips the
/// field before dispatch and applies it after
/// (`todo_extension::take_todo_sidecar` / `apply_todo_sidecar`).
///
/// The field is the same on every request, so it stays inside the cached
/// prefix: its cost is the schema text, under 200 tokens per listed tool.
///
/// Returns whether the host's field is on at least one schema afterwards. The
/// system prompt tells the model to use the field only then
/// (`SystemPromptBuilder::with_todo_sidecar`): a bridge surface, a roster
/// without the checklist tools, or one without any workhorse tool has no
/// field, and a prompt naming one invites updates nothing applies.
pub(crate) fn add_todo_sidecar(tools: &mut [Tool]) -> bool {
    if !tools
        .iter()
        .any(|tool| crate::agents::todo_extension::is_todo_tool_name(&tool.name))
    {
        return false;
    }
    let schema = crate::agents::todo_extension::todo_sidecar_schema();
    let mut offered = false;
    for tool in tools.iter_mut() {
        if !crate::agents::todo_extension::tool_takes_todo_sidecar(&tool.name) {
            continue;
        }
        let mut input_schema = (*tool.input_schema).clone();
        let properties = input_schema
            .entry("properties")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let Some(properties) = properties.as_object_mut() else {
            continue;
        };
        match properties.get(crate::agents::todo_extension::TODO_SIDECAR_FIELD) {
            // The host's, from an earlier pass.
            Some(existing) if *existing == schema => {
                offered = true;
                continue;
            }
            // The tool's own: not the host's to take.
            Some(_) => continue,
            None => {}
        }
        properties.insert(
            crate::agents::todo_extension::TODO_SIDECAR_FIELD.to_string(),
            schema.clone(),
        );
        tool.input_schema = Arc::new(input_schema);
        offered = true;
    }
    offered
}

/// Does this call carry a checklist sidecar the host should take before
/// dispatch? Only for the tools whose schema got one from
/// [`add_todo_sidecar`].
pub(crate) fn call_has_todo_sidecar(
    tool_name: &str,
    arguments: Option<&rmcp::model::JsonObject>,
) -> bool {
    crate::agents::todo_extension::tool_takes_todo_sidecar(tool_name)
        && arguments.is_some_and(|args| {
            args.get(crate::agents::todo_extension::TODO_SIDECAR_FIELD)
                .is_some_and(|value| !value.is_null())
        })
}

pub(crate) const BACKGROUND_FIELD: &str = "_biorouter_background";
pub(crate) const TOOL_JOB: &str = "code_execution__tool_job";

pub(crate) async fn background_control_available(
    manager: &super::extension_manager::ExtensionManager,
) -> bool {
    let Some(target) =
        super::extension_manager::resolve_bundled_extension(CODE_EXECUTION_EXTENSION)
    else {
        return false;
    };
    crate::workspace_services::get().is_some()
        && manager
            .is_bundled_target_tool_available(&target, "tool_job")
            .await
}

/// Whether a call of `tool_name` may be started in the background, as far as its name says in
/// every chat. Crew's two person tools are taken to be Crew's here, which only refuses. Model
/// setup's and Settings' own tools may not either, which depends on the chat
/// (`ExtensionManager::person_tool`): every caller asks that as well.
pub(crate) fn can_request_background(tool_name: &str) -> bool {
    if super::session_extensions::tool_catalog_mutation(tool_name).is_some()
        || super::subagent_presets::is_agent_owned_tool(tool_name)
        || runs_only_from_the_agent_loop(tool_name, &[PersonCapability::Crew])
    {
        return false;
    }
    if tool_name == "execute_code" {
        return true;
    }
    let Some((namespace, action)) = tool_name.split_once("__") else {
        return false;
    };
    match namespace {
        "browser" | "computercontroller" => false,
        "code_execution" => action == "execute_code",
        "workspace" => !matches!(
            action,
            "subagent"
                | "workspace_read_panel"
                | "workspace_show_in_panel"
                | "workspace_watch"
                | "workspace_send_prompt"
        ),
        _ => true,
    }
}

/// Put the background option on every tool that may run in the background, `excluded` aside:
/// the interface's frontend tools, and the ones only this chat's agent loop may run
/// ([`names_run_only_from_the_agent_loop`]).
///
/// A tool whose own schema already has a `background` parameter runs itself in the background,
/// so it keeps that one way and gets no second one from the host.
pub(crate) fn add_background_option(
    tools: &mut [Tool],
    excluded: &HashSet<String>,
) -> HashSet<String> {
    if !tools.iter().any(|tool| tool.name == TOOL_JOB) {
        return HashSet::new();
    }
    let mut offered = HashSet::new();
    for tool in tools {
        if excluded.contains(tool.name.as_ref())
            || !can_request_background(&tool.name)
            || declares_its_own_background(tool)
        {
            continue;
        }
        let mut schema = (*tool.input_schema).clone();
        let Some(properties) = schema
            .entry("properties")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
        else {
            continue;
        };
        if properties.contains_key(BACKGROUND_FIELD) {
            continue;
        }
        properties.insert(
            BACKGROUND_FIELD.into(),
            serde_json::json!({
                "type": "boolean",
                "description": "Set true for a script or tool call that may run for a while so the chat can continue. Returns a job ID. Use the tool job operation to check status, read the result or cancel."
            }),
        );
        tool.input_schema = Arc::new(schema);
        offered.insert(tool.name.to_string());
    }
    offered
}

/// The parameter a tool declares when it can run itself in the background.
const OWN_BACKGROUND_PARAMETER: &str = "background";

/// Does `tool`'s input schema declare its own `background` parameter?
fn declares_its_own_background(tool: &Tool) -> bool {
    tool.input_schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key(OWN_BACKGROUND_PARAMETER))
}

pub(crate) fn take_background_option(call: &mut CallToolRequestParams) -> Result<bool, ErrorData> {
    match call
        .arguments
        .as_mut()
        .and_then(|arguments| arguments.remove(BACKGROUND_FIELD))
    {
        None => Ok(false),
        Some(Value::Bool(background)) => Ok(background),
        Some(_) => Err(ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            "The background option must be a boolean",
            None,
        )),
    }
}

#[cfg(test)]
mod background_option_tests {
    use super::*;

    #[test]
    fn background_option_preserves_the_original_tool_contract() {
        let original = Arc::new(serde_json::Map::from_iter([
            ("type".into(), serde_json::json!("object")),
            ("additionalProperties".into(), serde_json::json!(false)),
        ]));
        let mut tools = vec![
            Tool::new("fixture__one_shot", "one-shot call", Arc::clone(&original)),
            Tool::new(
                "fixture__ask_frontend",
                "frontend call",
                Arc::clone(&original),
            ),
            Tool::new(
                "code_execution__execute_code",
                "script",
                Arc::clone(&original),
            ),
        ];
        let frontends = HashSet::from(["fixture__ask_frontend".to_owned()]);
        assert!(add_background_option(&mut tools, &frontends).is_empty());
        assert_eq!(tools[0].input_schema, original);

        tools.push(Tool::new(TOOL_JOB, "job actions", Arc::clone(&original)));
        let extension_schema = Arc::new(serde_json::Map::from_iter([(
            "properties".into(),
            json!({ (BACKGROUND_FIELD): { "type": "string" } }),
        )]));
        tools.push(Tool::new(
            "fixture__has_same_field",
            "tool-owned field",
            Arc::clone(&extension_schema),
        ));
        tools.push(Tool::new(
            "extensionmanager__manage_extensions",
            "change the catalog",
            Arc::clone(&original),
        ));
        assert_eq!(
            add_background_option(&mut tools, &frontends),
            HashSet::from([
                "fixture__one_shot".to_owned(),
                "code_execution__execute_code".to_owned(),
            ])
        );
        for index in [0, 2] {
            assert_eq!(
                tools[index].input_schema["properties"][BACKGROUND_FIELD]["type"],
                "boolean"
            );
            assert_eq!(tools[index].input_schema["additionalProperties"], false);
        }
        assert_eq!(tools[1].input_schema, original);
        assert_eq!(tools[3].input_schema, original);
        assert_eq!(tools[4].input_schema, extension_schema);
        assert_eq!(tools[5].input_schema, original);
    }

    /// A tool that can already run itself in the background keeps that one way: the host adds
    /// no second background option beside its own `background` parameter. Generic: it reads
    /// the schema, never the tool's name.
    #[test]
    fn a_tool_with_its_own_background_parameter_gets_no_second_one() {
        let plain = Arc::new(serde_json::Map::from_iter([(
            "type".into(),
            serde_json::json!("object"),
        )]));
        let own = Arc::new(serde_json::Map::from_iter([
            ("type".into(), serde_json::json!("object")),
            (
                "properties".into(),
                json!({ "command": { "type": "string" }, "background": { "type": "boolean" } }),
            ),
        ]));
        let mut tools = vec![
            Tool::new("fixture__runs_itself", "own background", Arc::clone(&own)),
            Tool::new("fixture__one_shot", "one-shot call", Arc::clone(&plain)),
            Tool::new(TOOL_JOB, "job actions", Arc::clone(&plain)),
        ];
        assert_eq!(
            add_background_option(&mut tools, &HashSet::new()),
            HashSet::from(["fixture__one_shot".to_owned()])
        );
        assert_eq!(tools[0].input_schema, own, "its own schema is untouched");
        assert!(tools[0].input_schema["properties"]
            .get(BACKGROUND_FIELD)
            .is_none());
        assert_eq!(
            tools[1].input_schema["properties"][BACKGROUND_FIELD]["type"],
            "boolean"
        );
    }

    #[test]
    fn consuming_the_background_option_leaves_tool_arguments_intact() {
        let mut call = CallToolRequestParams {
            name: "fixture__one_shot".into(),
            arguments: json!({ (BACKGROUND_FIELD): true, "value": 42 })
                .as_object()
                .cloned(),
            task: None,
            meta: None,
        };
        assert!(take_background_option(&mut call).unwrap());
        assert!(!take_background_option(&mut call).unwrap());
        assert_eq!(
            serde_json::to_value(call.arguments).unwrap(),
            json!({ "value": 42 })
        );
    }
}

pub(super) type PreparedReplyTools = (
    Vec<Tool>,
    Vec<Tool>,
    String,
    Option<crate::agents::agent::CodingAgentBridgePlan>,
    GuideSet,
    Arc<FamilyProjection>,
);

struct PreparedModelToolSurface {
    projection: Arc<FamilyProjection>,
    directly_callable_tools: Vec<Tool>,
    available_tools: Vec<Tool>,
    bridge_plan: Option<crate::agents::agent::CodingAgentBridgePlan>,
    bridge_replaces_tool_surface: bool,
    code_execution_active: bool,
    /// [`add_todo_sidecar`] put the checklist field on at least one tool.
    todo_sidecar_offered: bool,
    /// Which of Model setup's and Settings' keys this surface holds through the capability's
    /// own client (`ExtensionManager::own_person_clients`).
    own_person_clients: Vec<PersonCapability>,
}

/// What the toolshim has seen of one streamed reply.
///
/// OLL-09: the interpreter used to run once PER STREAMED ITEM — one HTTP round
/// trip to a second model per token, each seeing one token — so a call written
/// across many deltas was never seen whole, and the shim could not work on any
/// streaming provider. The reply is now assembled here and interpreted once,
/// after the stream ends.
#[derive(Default)]
struct ToolshimReply {
    text: String,
    /// The streamed message id, so the recovered calls fold into the same
    /// assistant message (`Conversation::push` merges same-id items) exactly as
    /// a natively decoded text-then-call reply does.
    message_id: Option<String>,
    /// The provider already returned a structured call: nothing to interpret.
    native_call: bool,
}

impl ToolshimReply {
    fn observe(&mut self, message: &Message) {
        self.native_call |= message.is_tool_call();
        for content in &message.content {
            if let MessageContent::Text(text) = content {
                self.text.push_str(&text.text);
            }
        }
        if message.id.is_some() {
            self.message_id.clone_from(&message.id);
        }
    }

    /// The recovered calls as one message, or `None` when there are none — or
    /// when the interpreter failed.
    ///
    /// ⚠ A failure here is NOT the reply's failure. This runs after every text
    /// item has been yielded, so the user already holds the whole answer. As an
    /// `Err` it was a recoverable `ExecutionError`, and the mistake ladder
    /// (BR-66) regenerated the ENTIRE reply — minutes on a local 27B — failed
    /// the same way, and ended the turn as failed with the answer shown twice.
    /// The reply is kept as the text it is, which is what a chat without the
    /// shim shows; the misconfigurations that make an interpreter fail every
    /// time are refused before the model is asked
    /// ([`OllamaInterpreter::ensure_ready`]). Logged as metadata only: the
    /// error can quote the reply.
    async fn interpret<T: ToolInterpreter + Sync>(
        &self,
        interpreter: &T,
        toolshim_tools: &[Tool],
    ) -> Option<Message> {
        if self.native_call {
            return None;
        }
        // The requests as the toolshim built them, not re-minted here: a call
        // the text grammar recovered carries the `recovered_from_text` marker
        // in its metadata (G9), and rebuilding it from bare call params, as
        // this did while the toolshim had only an interpreter model, would
        // silently strip it.
        let requests = match interpret_tool_requests_from_text(
            interpreter,
            &self.text,
            toolshim_tools,
        )
        .await
        {
            Ok(requests) => requests,
            Err(e) => {
                tracing::warn!(
                    error_type = e.telemetry_type(),
                    error_kind = ?e.kind(),
                    reply_bytes = self.text.len(),
                    "tool interpreter failed after the reply streamed; the reply is kept as \
                     text and no tool call was recovered from it"
                );
                return None;
            }
        };
        if requests.is_empty() {
            return None;
        }
        let mut message = Message::assistant();
        for request in requests {
            message = message.with_content(request);
        }
        if let Some(id) = &self.message_id {
            message = message.with_id(id.clone());
        }
        Some(message)
    }
}

/// Unsigned thinking held back until the reasoning phase it belongs to ends,
/// then handed on as ONE block.
///
/// The local decoders hand thinking on while it streams — the native Ollama
/// one and the OpenAI-compatible one used for Llama Server each yield a batch
/// every 250 ms (`formats::openai::THINKING_FLUSH_INTERVAL`) — and Codex yields
/// one message per reasoning delta. No client merges those (measured
/// 2026-10-10), and each one made two of them worse:
///
/// - the desktop renders no `thinking` item at all, while every Message frame
///   moves `lastMessageAt`, so the "Thinking · 0:42" elapsed chip (shown from
///   2 s) and the 45 s "still working" nudge never appeared during a minute
///   of thinking that used to show both;
/// - the interactive CLI hides its spinner on every message
///   (`session/mod.rs`), so the first batch, 250 ms in, left the terminal
///   looking hung until the answer; with `BIOROUTER_CLI_SHOW_THINKING` it
///   printed a "Thinking:" header over every 400-byte fragment.
///
/// Held here, the decoders stay live and every client sees what it already
/// understands: one block per phase, just before the answer or tool call it
/// led to. ⚠ Delete this hold once the desktop and the CLI merge same-id
/// thinking items into one block (and stop treating a thinking-only message as
/// the end of "Thinking"); then the batches become live progress with no
/// decoder change.
///
/// Signed thinking is never held: its signature covers exactly one block
/// (Anthropic, Bedrock), and those providers send it whole anyway. Nor is a
/// message that carries anything besides unsigned thinking; it ends the phase.
/// The cost: a stream dropped mid-phase (the turn cancelled, or restarted for
/// a steer) drops the held thinking too, unshown and unstored. Only thinking
/// that had not yet led to anything is lost; a failure the stream reports
/// itself still gets it out first.
#[derive(Default)]
struct HeldThinking {
    message: Option<Message>,
}

impl HeldThinking {
    /// Whether `message` is nothing but unsigned thinking — the only shape held.
    fn holds(message: &Message) -> bool {
        !message.content.is_empty()
            && message.content.iter().all(
                |content| matches!(content, MessageContent::Thinking(t) if t.signature.is_empty()),
            )
    }

    /// Hold `message` (which [`Self::holds`]), joined onto what is already
    /// held for the same reply. A different reply's thinking — Codex gives each
    /// reasoning item its own id — cannot be joined, so the block held for the
    /// earlier one comes back to be yielded first.
    fn hold(&mut self, message: Message) -> Option<Message> {
        let text: String = message
            .content
            .iter()
            .filter_map(|content| match content {
                MessageContent::Thinking(thinking) => Some(thinking.thinking.as_str()),
                _ => None,
            })
            .collect();
        if let Some(held) = self.message.as_mut().filter(|held| held.id == message.id) {
            if let Some(MessageContent::Thinking(block)) = held.content.first_mut() {
                block.thinking.push_str(&text);
            }
            return None;
        }
        let mut fresh = message;
        fresh.content = vec![MessageContent::thinking(text, "")];
        self.message.replace(fresh).and_then(Self::non_empty)
    }

    /// The held block, if any: the phase it belongs to has ended.
    fn release(&mut self) -> Option<Message> {
        self.message.take().and_then(Self::non_empty)
    }

    fn non_empty(message: Message) -> Option<Message> {
        let empty = matches!(
            message.content.first(),
            Some(MessageContent::Thinking(block)) if block.thinking.is_empty()
        );
        (!empty).then_some(message)
    }
}

/// The provider's stream as the agent loop receives it: unsigned thinking held
/// to one block per phase ([`HeldThinking`]), the toolshim watching the reply
/// and interpreting it once at the end, and the EXHAUSTED timing marker.
///
/// Split out of [`Agent::stream_response_from_provider`] so the request
/// plumbing and what is done to each item read separately.
/// Watches a reply for the one shape that leaves a person reading JSON where an
/// answer should be: a WHOLE reply of tool calls written as text, in a turn
/// that offered tools and made no call. Nothing in it ran, and before this
/// nothing said so.
///
/// Diagnostics 20261006_2: llama3.1:8b, in a Code Execution chat, answered
/// three requests with `text_editor`, `shell` and `agent_drafter` calls
/// written as JSON. None names a tool that chat offered, so the provider
/// neither recovered them nor asked the model again, and each turn ended on the
/// JSON. The person gave up and asked for code to run by hand. The calls are
/// never run from here either; the person is only told.
#[derive(Default)]
struct UnrunCallWatch {
    text: String,
    called: bool,
}

impl UnrunCallWatch {
    fn observe(&mut self, message: &Message) {
        self.called |= message.content.iter().any(|content| {
            matches!(
                content,
                MessageContent::ToolRequest(_) | MessageContent::FrontendToolRequest(_)
            )
        });
        for content in &message.content {
            if let MessageContent::Text(text) = content {
                self.text.push_str(&text.text);
            }
        }
    }

    /// The notice for a finished reply, when it needs one.
    fn notice(&self) -> Option<Message> {
        if self.called {
            return None;
        }
        let names = crate::providers::formats::text_tool_calls::whole_reply_call_names(&self.text)?;
        Some(unrun_call_notice(&names))
    }
}

/// What the person reads under a reply that is only tool calls written as
/// text. User-only: the model never sees it.
fn unrun_call_notice(names: &[String]) -> Message {
    const SHOWN: usize = 3;
    let mut quoted: Vec<String> = names
        .iter()
        .take(SHOWN)
        .map(|name| format!("'{name}'"))
        .collect();
    if names.len() > SHOWN {
        quoted.push(format!("{} more", names.len() - SHOWN));
    }
    let what = match quoted.as_slice() {
        [one] => format!("a call to {one}"),
        [first, second] => format!("calls to {first} and {second}"),
        [init @ .., last] => format!("calls to {} and {last}", init.join(", ")),
        [] => "a tool call".to_string(),
    };
    Message::assistant()
        .with_system_notification(
            crate::conversation::message::SystemNotificationType::InlineMessage,
            format!(
                "Nothing ran: this reply is {what} written as text, not a tool call Biorouter \
                 can run. Smaller local models often do this. A larger model, or fewer \
                 extensions turned on in this chat, may help."
            ),
        )
        .user_only()
}

async fn open_provider_stream(
    provider: &dyn Provider,
    system_prompt: &str,
    messages: &[Message],
    tools: &[Tool],
    steering: Option<ProviderSteerReceiver>,
    streaming: bool,
    stream_open_start: std::time::Instant,
) -> Result<MessageStream, ProviderError> {
    // Capture errors during stream creation and return them as part of the stream
    // so they can be handled by the existing error handling logic in the agent
    // Marker semantics (deliberately explicit — the previous names were
    // actively misleading, see the Stage 0 note in
    // `docs/history/streaming-tool-call-ui-2026-07/tool-call-ui-latency-investigation.md` §4.4).
    //
    // `provider.stream()` returns as soon as the response *headers* arrive;
    // token generation happens later, while the returned stream is polled.
    // So the OPEN -> OPENED span is request-serialize + connect + TTFB
    // ONLY, and is NOT comparable to the non-streaming pair below, which
    // brackets an entire blocking generation. Three distinct spans:
    //
    //   OPEN      -> OPENED     : connect + TTFB
    //   OPENED    -> EXHAUSTED  : generation (tokens streaming back)
    //   OPEN      -> EXHAUSTED  : total
    //
    // The OPENED -> EXHAUSTED == generation identity holds ONLY on the
    // streaming path. The non-streaming branch below funnels its single
    // completed message through `stream_from_single_message` into the same
    // `try_stream!`, so it also emits EXHAUSTED — but never an OPENED, and
    // its EXHAUSTED total is the same span FULL_GENERATION_END already
    // reported. Every marker therefore carries `streaming=<bool>` so a log
    // that mixes both paths (which a single session does — see the
    // investigation, §0) can be partitioned without inferring anything from
    // line adjacency. Pair OPENED with EXHAUSTED only within streaming=true.
    if streaming {
        debug!(streaming, "WAITING_LLM_STREAM_OPEN");
        let result = match steering {
            Some(steering) => {
                provider
                    .stream_with_steering(system_prompt, messages, tools, steering)
                    .await
            }
            None => provider.stream(system_prompt, messages, tools).await,
        };
        debug!(
            streaming,
            open_ms = stream_open_start.elapsed().as_millis() as u64,
            "WAITING_LLM_STREAM_OPENED"
        );
        result
    } else {
        // Non-streaming: this pair brackets the FULL generation (request +
        // connect + all tokens), unlike the streaming OPEN/OPENED pair.
        debug!(streaming, "WAITING_LLM_FULL_GENERATION_START");
        let complete_result = provider.complete(system_prompt, messages, tools).await;
        debug!(
            streaming,
            total_ms = stream_open_start.elapsed().as_millis() as u64,
            "WAITING_LLM_FULL_GENERATION_END"
        );

        match complete_result {
            Ok((message, usage)) => Ok(stream_from_single_message(message, usage)),
            Err(e) => Err(e),
        }
    }
}

fn agent_facing_stream(
    mut stream: MessageStream,
    toolshim_interpreter: Option<OllamaInterpreter>,
    toolshim_tools: Vec<Tool>,
    tools_offered: bool,
    streaming: bool,
    stream_open_start: std::time::Instant,
    cache_request: Option<cache_keepalive::Request>,
) -> MessageStream {
    Box::pin(try_stream! {
        let mut cache_usage = None;
        let mut toolshim_reply = ToolshimReply::default();
        let mut held_thinking = HeldThinking::default();
        let mut unrun_calls = UnrunCallWatch::default();
        while let Some(result) = stream.next().await {
            let (message, usage, pending) = match result {
                Ok(item) => item,
                Err(e) => {
                    // What the model thought before the failure is still
                    // shown, as it was while the decoders' batches went
                    // straight through.
                    if let Some(thinking) = held_thinking.release() {
                        yield (Some(thinking), None, None);
                    }
                    Err(e)?
                }
            };

            // Store the model information in the global store
            if let Some(usage) = usage.as_ref() {
                crate::providers::base::set_current_model(&usage.model);
                if usage.usage.cache_read_input_tokens.is_some()
                    || usage.usage.cache_creation_input_tokens.is_some()
                {
                    cache_usage = Some(usage.usage);
                }
            }

            // A refusal ends generation, including toolshim interpretation.
            // Only final accounting is allowed to follow a filter verdict.
            if usage.as_ref().and_then(|u| u.finish_reason.as_deref()).is_some_and(crate::providers::errors::policy_finish) {
                yield (None, usage, None);
                while let Some(Ok((_, usage, _))) = stream.next().await {
                    if usage.is_some() {
                        yield (None, usage, None);
                    }
                }
                return;
            }

            // The toolshim only WATCHES while the reply streams; the text
            // still reaches the user token by token.
            if let (Some(message), Some(_)) = (message.as_ref(), toolshim_interpreter.as_ref()) {
                toolshim_reply.observe(message);
            }
            if let (Some(message), true) = (message.as_ref(), tools_offered) {
                unrun_calls.observe(message);
            }

            // Thinking waits for the end of its phase; see `HeldThinking`.
            let message = match message {
                Some(thinking) if HeldThinking::holds(&thinking) => {
                    if let Some(earlier) = held_thinking.hold(thinking) {
                        yield (Some(earlier), None, None);
                    }
                    if usage.is_none() && pending.is_none() {
                        continue;
                    }
                    None
                }
                other => other,
            };
            // Anything else ends the phase: the held block goes first, so
            // it still lands before the output it led to.
            if let Some(thinking) = held_thinking.release() {
                yield (Some(thinking), None, None);
            }

            // `pending` is a display-only tool-call notification. It travels
            // its own slot, never becoming a `Message`, so it can never be
            // dispatched. Forwarded verbatim to the agent loop.
            yield (message, usage, pending);
        }
        // A reply that only thought.
        if let Some(thinking) = held_thinking.release() {
            yield (Some(thinking), None, None);
        }

        // One interpretation of the whole reply, after it ended. The calls
        // arrive as one more message under the reply's id — the shape a
        // provider's own text-then-call stream has.
        if let Some(interpreter) = toolshim_interpreter.as_ref() {
            if let Some(calls) = toolshim_reply.interpret(interpreter, &toolshim_tools).await {
                unrun_calls.observe(&calls);
                yield (Some(calls), None, None);
            }
        }

        // Last, after any call the toolshim found: a reply that is nothing but
        // calls written as text, none of which ran, gets one line saying so.
        if let Some(notice) = unrun_calls.notice() {
            yield (Some(notice), None, None);
        }

        if let (Some(request), Some(usage)) = (cache_request, cache_usage) {
            request.finished(usage);
        }

        // The stream is drained: generation is genuinely finished. This is
        // the marker the old instrumentation lacked entirely, which is why
        // generation time was invisible and prior investigations attributed
        // the whole model wait to the (tiny) stream-open span.
        //
        // Emitted on BOTH paths — on the non-streaming path this is a
        // one-element stream and the total duplicates FULL_GENERATION_END.
        // `streaming` is what makes the two distinguishable; it also lets a
        // report count OPENED vs EXHAUSTED per path, which is how a turn
        // aborted before the stream drained (no EXHAUSTED) shows up.
        debug!(
            streaming,
            total_ms = stream_open_start.elapsed().as_millis() as u64,
            "WAITING_LLM_STREAM_EXHAUSTED"
        );
    })
}

fn offers_context_tool(
    variant: crate::agents::prompt_manager::PromptVariant,
    bridge: bool,
    toolshim: bool,
    client_only: bool,
    allowed_name: bool,
) -> bool {
    variant == crate::agents::prompt_manager::PromptVariant::Default
        && !bridge
        && !toolshim
        && !client_only
        && allowed_name
}

impl Agent {
    async fn prepare_model_tool_surface(
        &self,
        session_id: &str,
        provider: &Arc<dyn Provider>,
    ) -> PreparedModelToolSurface {
        let mut tools = self.list_tools(session_id, None).await;

        let frontend_tools = self.frontend_tools.lock().await;
        // J-P03: `list_tools` applied a preset child's clamp already, and a
        // Frontend tool joins after it, so it is asked here too. A preset child
        // holds none today (`Agent::add_extension` refuses one once the clamp
        // is set, and `is_frontend_tool` answers no for an unclamped name, so
        // a call to one is routed to dispatch, which refuses it), so this only
        // keeps "offered its fixed tools and nothing else" from depending on
        // that.
        let clamp = self.spawn_tool_clamp();
        tools.extend(
            frontend_tools
                .values()
                .filter(|frontend| clamp.is_none_or(|clamp| clamp.offers(&frontend.tool.name)))
                .map(|frontend| frontend.tool.clone()),
        );
        // Sampled from the SAME lock guard that just supplied the tools, so the
        // Code Execution filter below can never disagree with the list it is
        // filtering about which names are frontend ones.
        let frontend_tool_names: HashSet<String> = frontend_tools.keys().cloned().collect();
        drop(frontend_tools);

        let own_person_clients = self.extension_manager.own_person_clients().await;
        let code_execution_loaded = self
            .extension_manager
            .is_extension_enabled(CODE_EXECUTION_EXTENSION)
            .await;
        let available_tools = tools.clone();
        let bridge_plan = self
            .prepare_coding_agent_bridge_plan(session_id, provider, &available_tools)
            .await;
        let bridge_replaces_tool_surface = provider.uses_tool_bridge_for_tool_surface();
        let active_bridge_plan = bridge_replaces_tool_surface.then(|| {
            bridge_plan
                .as_ref()
                .expect("a bridge-backed provider always has a bridge plan")
        });
        let code_execution_active = !bridge_replaces_tool_surface
            && code_execution_mode_is_active(code_execution_loaded, &available_tools);
        if let Some(plan) = active_bridge_plan {
            tools.clone_from(&plan.tools);
        } else if code_execution_active {
            use crate::permission::direct_request::{pending_install, INSTALL_EXTENSION};

            // A script cannot carry a desktop request. Only a pending install
            // needs its own direct route alongside the usual script catalogue.
            let direct_install = pending_install(session_id)
                && self.mode() == crate::config::BioRouterMode::Auto
                && !frontend_tool_names.contains(INSTALL_EXTENSION)
                && self
                    .extension_manager
                    .trusted_bundled_tool_names(&tools)
                    .await
                    .contains(INSTALL_EXTENSION);
            let code_exec_prefix = format!("{CODE_EXECUTION_EXTENSION}__");
            tools.retain(|tool| {
                survives_code_execution_filter(&tool.name, &code_exec_prefix, &frontend_tool_names)
                    || runs_only_from_the_agent_loop(&tool.name, &own_person_clients)
                    || (direct_install && tool.name == INSTALL_EXTENSION)
            });
        }

        let context_name = super::context_tool::CONTEXT_TOOL_NAME;
        let model_config = provider.get_model_config();
        let variant = crate::agents::prompt_manager::PromptVariant::select(
            provider.get_name(),
            &model_config.model_name,
            crate::providers::utils::runs_on_this_machine(provider.as_ref()),
        );
        if offers_context_tool(
            variant,
            provider.uses_tool_bridge(),
            model_config.toolshim,
            self.extension_manager.client_extensions_only(),
            self.context_tool_allowed(session_id).await
                && !available_tools.iter().any(|tool| tool.name == context_name),
        ) {
            tools.push(super::context_tool::context_tool());
        }

        // Stable ordering preserves multi-session prompt caching.
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        // Not on a bridge surface: a coding agent's calls reach tools through
        // the relay, never through the agent's dispatch that strips the field.
        let todo_sidecar_offered = active_bridge_plan.is_none() && add_todo_sidecar(&mut tools);
        if active_bridge_plan.is_none()
            && tools.iter().any(|tool| tool.name == TOOL_JOB)
            && background_control_available(&self.extension_manager).await
        {
            let mut excluded = names_run_only_from_the_agent_loop(&tools, &own_person_clients);
            excluded.extend(frontend_tool_names.iter().cloned());
            add_background_option(&mut tools, &excluded);
        }

        // A no_tools child has no families to project. Keep the original
        // call and ID so its preset can refuse it before inspection instead
        // of asking the model to retry with different JSON.
        let project_families = !bridge_replaces_tool_surface && self.no_tools_clamp().is_none();
        let trusted_tools = if project_families {
            self.extension_manager
                .trusted_bundled_tool_names(&tools)
                .await
        } else {
            HashSet::new()
        };
        let projection = Arc::new(FamilyProjection::new(
            &tools,
            |name| trusted_tools.contains(name) && !frontend_tool_names.contains(name),
            project_families,
        ));
        PreparedModelToolSurface {
            projection,
            directly_callable_tools: tools,
            available_tools,
            bridge_plan,
            bridge_replaces_tool_surface,
            code_execution_active,
            todo_sidecar_offered,
            own_person_clients,
        }
    }

    /// Number of tools advertised directly to the model bound to this session.
    ///
    /// This is the final model-facing surface: privacy filtering, frontend
    /// tools, Code Execution narrowing, and coding-agent bridge replacement have
    /// all been applied. The permission editor intentionally uses a different,
    /// unfiltered route so a human can still administer hidden private tools.
    pub async fn callable_tool_count(&self, session_id: &str) -> Result<usize> {
        let provider = self.provider().await?;
        let surface = self.prepare_model_tool_surface(session_id, &provider).await;
        Ok(surface.projection.tools().len())
    }

    pub async fn prepare_tools_and_prompt(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
    ) -> Result<(Vec<Tool>, Vec<Tool>, String)> {
        let provider = self.provider().await?;
        let (tools, _, system_prompt, _, _, projection) = self
            .prepare_tools_and_prompt_for_provider(session_id, working_dir, &provider)
            .await?;
        let wire_tools = projection.tools().to_vec();
        if tools.is_empty() {
            Ok((tools, wire_tools, system_prompt))
        } else {
            Ok((wire_tools, Vec::new(), system_prompt))
        }
    }

    async fn prepare_extension_prompt(
        &self,
        session_id: &str,
        prompt_tools: &[Tool],
        tools: &[Tool],
        bridge_replaces_tool_surface: bool,
        code_execution_active: bool,
    ) -> Result<(
        Vec<crate::agents::extension::ExtensionInfo>,
        Option<String>,
        bool,
        GuideSet,
    )> {
        // Prepare system prompt. The view's note names the enabled private
        // extensions the privacy gates withheld from this public chat, so the
        // model can tell the person why rather than call them "not loaded"
        // (WP-22); it rides the system prompt for every provider, the
        // coding-agent bridge's included.
        let extensions_view = self.extension_manager.get_extensions_prompt_view().await;
        let privacy_withheld_note = extensions_view.withheld_for_privacy;
        let private_model = extensions_view.private_model;
        let mut extensions_info = extensions_view.infos;
        add_core_platform_capability(&mut extensions_info, prompt_tools);
        attach_effective_tool_rosters(&mut extensions_info, prompt_tools, tools);
        if bridge_replaces_tool_surface {
            // A capability the bridge withholds on purpose says why, rather
            // than reading as loaded with nothing to call.
            crate::agents::agent::note_capabilities_withheld_from_the_bridge(&mut extensions_info);
        }
        let guides = GuideSet::extract(
            &extensions_view.first_use_guide_keys,
            &mut extensions_info,
            !bridge_replaces_tool_surface,
            code_execution_active,
        );
        if let Some(info) = extensions_info.iter().find(|info| {
            info.classification == crate::agents::extension::ExtensionClassification::Capability
                && info.name.eq_ignore_ascii_case("skills")
                && !info.available_tools.is_empty()
        }) {
            let inventory =
                crate::agents::skills_extension::session_skill_inventory_for_operations(
                    self.config.session_manager.as_ref(),
                    session_id,
                    &info.available_tools,
                    (prompt_tools.iter().chain(tools)).any(|tool| {
                        tool.name == crate::agents::subagent_tool::SUBAGENT_TOOL_PREFIXED
                    }),
                )
                .await?;
            attach_skill_inventory(&mut extensions_info, &inventory);
        }
        Ok((
            extensions_info,
            privacy_withheld_note,
            private_model,
            guides,
        ))
    }

    pub(super) async fn prepare_tools_and_prompt_for_provider(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        provider: &Arc<dyn Provider>,
    ) -> Result<PreparedReplyTools> {
        let surface = self.prepare_model_tool_surface(session_id, provider).await;
        // Only actual turn preparation may replace shared execution policy.
        // Read-only consumers such as the callable-count route must not change
        // how an already-running turn grades or approves a tool call.
        // Which of Model setup's and Settings' keys this surface holds through the
        // capability's own client, so the permission inspector leaves their tools to the
        // capability by identity and asks about a person's own same-named extension.
        self.tool_risks.refresh_from_tools_held_by(
            &surface.directly_callable_tools,
            &surface.own_person_clients,
        );
        let model_config = provider.get_model_config();

        // BR-3: pick the system-prompt variant for this provider/model so small
        // local models get extra scaffolding while strong models stay lean.
        // The instance's own answer to "does inference run on this machine",
        // not its registry name: a declarative `ollama_compatible` provider
        // registers under any name and must be prompted like `ollama` (OLL-20).
        let runs_on_this_machine = crate::providers::utils::runs_on_this_machine(provider.as_ref());
        let prompt_variant = crate::agents::prompt_manager::PromptVariant::select(
            provider.get_name(),
            &model_config.model_name,
            runs_on_this_machine,
        );

        self.render_reply_tools(
            session_id,
            working_dir,
            surface,
            prompt_variant,
            model_config.toolshim,
        )
        .await
    }

    /// An invalid roster can be repeated in the prompt, first-use guides and
    /// toolshim schemas. Rebuild from an empty surface without changing shared
    /// permission state or dropping the chat's privacy and scope instructions.
    pub(super) async fn prepare_text_only_reply(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
    ) -> Result<PreparedReplyTools> {
        self.render_reply_tools(
            session_id,
            working_dir,
            PreparedModelToolSurface {
                projection: Arc::new(FamilyProjection::new(&[], |_| false, false)),
                directly_callable_tools: vec![],
                available_tools: vec![],
                bridge_plan: None,
                bridge_replaces_tool_surface: false,
                code_execution_active: false,
                todo_sidecar_offered: false,
                own_person_clients: vec![],
            },
            crate::agents::prompt_manager::PromptVariant::Default,
            false,
        )
        .await
    }

    async fn render_reply_tools(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        surface: PreparedModelToolSurface,
        prompt_variant: crate::agents::prompt_manager::PromptVariant,
        toolshim: bool,
    ) -> Result<PreparedReplyTools> {
        let projection = surface.projection;
        let mut tools = surface.directly_callable_tools;
        let effective_tools = surface.available_tools;
        let bridge_plan = surface.bridge_plan;
        let bridge_replaces_tool_surface = surface.bridge_replaces_tool_surface;
        let code_execution_active = surface.code_execution_active;
        let todo_sidecar_offered = surface.todo_sidecar_offered;
        let active_bridge_plan = if bridge_replaces_tool_surface {
            Some(
                bridge_plan
                    .as_ref()
                    .expect("a bridge-backed provider always has a bridge plan"),
            )
        } else {
            None
        };

        let prompt_tools = active_bridge_plan
            .map_or_else(|| effective_tools.as_slice(), |plan| plan.tools.as_slice());
        let (extensions_info, privacy_withheld_note, private_model, guides) = self
            .prepare_extension_prompt(
                session_id,
                prompt_tools,
                &tools,
                bridge_replaces_tool_surface,
                code_execution_active,
            )
            .await?;

        let is_subagent = matches!(
            self.config
                .session_manager
                .get_session(session_id, false)
                .await
                .ok()
                .map(|session| session.session_type),
            Some(SessionType::SubAgent)
        );
        // The same predicate, over the same roster, that decides whether the
        // turn enforces anything (`Agent::begin_planning_turn`) — so the prompt
        // can never describe a gate this turn does not run. Read before the
        // toolshim branch below empties `tools`.
        // One sample of the approval mode for this whole build, so the gate the
        // prompt describes and the mode it names cannot straddle a change.
        let biorouter_mode = self.config.biorouter_mode.get();
        let checklist_enforcement = crate::agents::planning_gate::enforcement_applies(
            biorouter_mode,
            is_subagent,
            bridge_replaces_tool_surface,
            tools.iter().map(|tool| tool.name.as_ref()),
        );

        let prompt_manager = self.prompt_manager.lock().await;
        let enable_subagents = match active_bridge_plan {
            Some(plan) => plan.delegation_available,
            None => !tools.is_empty() && self.subagents_enabled(session_id).await,
        };
        let crew_scoped = crate::crew::manager()?.is_scoped_session(session_id).await;
        let builder = prompt_manager
            .builder()
            .with_extensions(extensions_info.into_iter())
            .with_tool_families(&projection)
            .with_privacy_withheld_note(privacy_withheld_note)
            .with_private_model(private_model)
            .with_frontend_instructions(if tools.is_empty() {
                None
            } else {
                self.frontend_instructions.lock().await.clone()
            })
            .with_code_execution_mode(code_execution_active)
            .with_checklist_enforcement(checklist_enforcement)
            .with_todo_sidecar(todo_sidecar_offered)
            .with_enable_subagents(enable_subagents)
            .with_prompt_variant(prompt_variant)
            .with_context_available(
                tools
                    .iter()
                    .any(|tool| tool.name == super::context_tool::CONTEXT_TOOL_NAME),
            )
            .with_biorouter_mode(biorouter_mode);
        let mut system_prompt = if crew_scoped || self.extension_manager.client_extensions_only() {
            builder.build()
        } else {
            builder.with_hints(working_dir).build()
        };

        if is_subagent {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(SUBAGENT_STEERING_INSTRUCTIONS);
        }

        let mut toolshim_tools = vec![];
        if toolshim && !tools.is_empty() {
            system_prompt = modify_system_prompt_for_tool_json(&system_prompt, projection.tools());
            toolshim_tools = std::mem::take(&mut tools);
        }

        Ok((
            tools,
            toolshim_tools,
            system_prompt,
            bridge_plan,
            guides,
            projection,
        ))
    }

    /// Stream a response from the LLM provider.
    /// Handles toolshim transformations if needed
    pub(crate) async fn stream_response_from_provider(
        provider: Arc<dyn Provider>,
        system_prompt: &str,
        messages: &[Message],
        projection: Arc<FamilyProjection>,
        steering: Option<ProviderSteerReceiver>,
        cache_chat: Option<cache_keepalive::Chat>,
    ) -> Result<MessageStream, ProviderError> {
        let config = provider.get_model_config();
        let (tools, toolshim_tools) = if config.toolshim {
            (&[][..], projection.tools())
        } else {
            (projection.tools(), &[][..])
        };
        let cache_request = match cache_chat {
            Some(chat) => Some(
                cache_keepalive::begin_cache_request(
                    chat,
                    provider.clone(),
                    config.clone(),
                    system_prompt,
                    messages,
                    tools,
                )
                .await,
            ),
            None => None,
        };

        // The toolshim interpreter is built and checked BEFORE the model is
        // asked anything. Building it is where a non-local OLLAMA_HOST or an
        // Ollama cloud model is refused (OLL-10), and `ensure_ready` is where a
        // missing Ollama or an unpulled interpreter model is: refused here, the
        // misconfiguration costs a sentence rather than a whole generation
        // regenerated and thrown away at the end.
        let toolshim_interpreter = if !toolshim_tools.is_empty() {
            let ready = match OllamaInterpreter::for_model(&config) {
                Ok(interpreter) => interpreter.ensure_ready().await.map(|()| interpreter),
                Err(e) => Err(e),
            };
            match ready {
                Ok(interpreter) => Some(interpreter),
                // In the stream, like every other creation-time failure below,
                // so the agent's own error handling reports it.
                Err(e) => return Ok(Box::pin(futures::stream::once(async move { Err(e) }))),
            }
        } else {
            None
        };

        // Convert tool messages to text if toolshim is enabled
        let messages_for_provider = if config.toolshim {
            convert_tool_messages_to_text(messages)
        } else {
            Conversation::new_unvalidated(messages.to_vec())
        };

        // Clone owned data to move into the async stream
        let system_prompt = system_prompt.to_owned();
        let tools = tools.to_owned();
        let toolshim_tools = toolshim_tools.to_owned();
        let provider = provider.clone();

        let streaming = provider.supports_streaming();
        let stream_open_start = std::time::Instant::now();
        let stream_result = open_provider_stream(
            provider.as_ref(),
            &system_prompt,
            messages_for_provider.messages(),
            &tools,
            steering,
            streaming,
            stream_open_start,
        )
        .await;

        // If there was an error creating the stream, return a stream that yields that error
        let stream = match stream_result {
            Ok(s) => s,
            Err(e) => {
                // Return a stream that immediately yields the error
                // This allows the error to be caught by existing error handling in agent.rs
                return Ok(Box::pin(try_stream! {
                    yield Err(e)?;
                }));
            }
        };

        let tools_offered = !tools.is_empty() || !toolshim_tools.is_empty();
        Ok(agent_facing_stream(
            stream,
            toolshim_interpreter,
            toolshim_tools,
            tools_offered,
            streaming,
            stream_open_start,
            cache_request,
        )
        .map(move |mut item| {
            if let Ok((Some(message), _, _)) = &mut item {
                projection.resolve_message(message);
            }
            item
        })
        .boxed())
    }

    /// The tool names in `response` that no extension lists, under the prefix of an extension
    /// this turn offered, each with its refusal (preview 6, L2). A name the agent loop routes
    /// itself (the spawn tool, a platform or frontend tool, the final output) is never one:
    /// dispatch decides those, as it always has.
    async fn unknown_names_of_offered_extensions(
        &self,
        response: &Message,
        tools: &[Tool],
    ) -> HashMap<String, String> {
        let mut unknown_names: HashMap<String, String> = HashMap::new();
        for content in &response.content {
            let MessageContent::ToolRequest(req) = content else {
                continue;
            };
            let Ok(tool_call) = &req.tool_call else {
                continue;
            };
            let name = tool_call.name.as_ref();
            if unknown_names.contains_key(name)
                || crate::agents::agent::is_spawn_tool_call(name)
                || crate::agents::platform_tools::is_platform_tool_name(name)
                || name == FINAL_OUTPUT_TOOL_NAME
            {
                continue;
            }
            let Some(refusal) = unknown_tool_of_an_offered_extension(name, tools) else {
                continue;
            };
            if self.is_frontend_tool(name).await || self.extension_manager.lists_tool(name).await {
                continue;
            }
            unknown_names.insert(name.to_string(), refusal);
        }
        unknown_names
    }

    /// Categorize tool requests from the response into different types
    /// Returns:
    /// - frontend_requests: Tool requests that should be handled by the frontend
    /// - other_requests: All other tool requests (including requests to enable extensions)
    /// - filtered_message: The original message with frontend tool requests removed
    /// - admission_denials: refusals for bare names that match no offered tool or
    ///   several (#545), and for a name no extension lists under an offered
    ///   extension's prefix (preview 6, L2), for the inspection results; their
    ///   requests stay in `other_requests` so the denial path answers them
    ///
    /// `tools` is the roster this turn offered (see [`offered_tool_for_name`]).
    pub(crate) async fn categorize_tool_requests(
        &self,
        response: &Message,
        tools: &[Tool],
    ) -> (
        Vec<ToolRequest>,
        Vec<ToolRequest>,
        Message,
        Vec<crate::tool_inspection::InspectionResult>,
        HashMap<String, String>,
    ) {
        let unknown_names = self
            .unknown_names_of_offered_extensions(response, tools)
            .await;

        // First collect all tool requests with the offered name and coercion applied
        let mut admission_denials = Vec::new();
        let mut unresolved_name_hints = HashMap::new();
        let tool_requests: Vec<ToolRequest> = response
            .content
            .iter()
            .filter_map(|content| {
                if let MessageContent::ToolRequest(req) = content {
                    Some(offered_request(
                        req,
                        tools,
                        &unknown_names,
                        &mut admission_denials,
                        &mut unresolved_name_hints,
                    ))
                } else {
                    None
                }
            })
            .collect();

        // A refused name is answered by the denial path, never by a frontend.
        let refused: HashSet<&str> = admission_denials
            .iter()
            .map(|denial| denial.tool_request_id.as_str())
            .collect();

        // Create a filtered message with frontend tool requests removed
        let mut filtered_content = Vec::new();
        let mut tool_request_index = 0;

        for content in &response.content {
            match content {
                MessageContent::ToolRequest(_) => {
                    if tool_request_index < tool_requests.len() {
                        let coerced_req = &tool_requests[tool_request_index];
                        tool_request_index += 1;

                        let should_include = if refused.contains(coerced_req.id.as_str()) {
                            true
                        } else if let Ok(tool_call) = &coerced_req.tool_call {
                            !self.is_frontend_tool(&tool_call.name).await
                        } else {
                            true
                        };

                        if should_include {
                            filtered_content.push(MessageContent::ToolRequest(coerced_req.clone()));
                        }
                    }
                }
                _ => {
                    filtered_content.push(content.clone());
                }
            }
        }

        let mut filtered_message =
            Message::new(response.role.clone(), response.created, filtered_content);

        // Preserve the ID if it exists
        if let Some(id) = response.id.clone() {
            filtered_message = filtered_message.with_id(id);
        }
        // And who the message is for: this copy is the one the client is
        // shown live, and a user-only notice (`UnrunCallWatch`) streamed as
        // visible to the model while its stored row said otherwise.
        filtered_message.metadata = response.metadata.clone();

        // Categorize tool requests
        let mut frontend_requests = Vec::new();
        let mut other_requests = Vec::new();

        for request in tool_requests {
            if refused.contains(request.id.as_str()) {
                other_requests.push(request);
            } else if let Ok(tool_call) = &request.tool_call {
                if self.is_frontend_tool(&tool_call.name).await {
                    frontend_requests.push(request);
                } else {
                    other_requests.push(request);
                }
            } else {
                // If there's an error in the tool call, add it to other_requests
                other_requests.push(request);
            }
        }

        (
            frontend_requests,
            other_requests,
            filtered_message,
            admission_denials,
            unresolved_name_hints,
        )
    }

    pub(crate) async fn update_session_metrics(
        &self,
        session_config: &crate::agents::types::SessionConfig,
        usage: &ProviderUsage,
        is_compaction_usage: bool,
        event_key: &str,
    ) -> Result<()> {
        let provider_name = match usage.provider.clone() {
            Some(provider) => Some(provider),
            None => self
                .provider()
                .await
                .ok()
                .map(|provider| provider.get_name().to_string()),
        };
        apply_session_metrics(
            &self.config.session_manager,
            session_config,
            usage,
            is_compaction_usage,
            event_key,
            provider_name,
        )
        .await
    }

    /// [`apply_compaction_metrics`] for this agent: one row per summarization
    /// request, the gauge from the kept one only when the compaction `applied`.
    pub(crate) async fn update_compaction_metrics(
        &self,
        session_config: &crate::agents::types::SessionConfig,
        usage: &crate::context_mgmt::CompactionUsage,
        applied: bool,
        event_key: &str,
    ) -> Result<()> {
        let provider_name = self
            .provider()
            .await
            .ok()
            .map(|provider| provider.get_name().to_string());
        apply_compaction_metrics(
            &self.config.session_manager,
            session_config,
            usage,
            applied,
            event_key,
            provider_name,
        )
        .await
    }
}

/// Record a compaction's usage, one ledger row per summarization request
/// ([`crate::context_mgmt::CompactionUsage`]), so each is priced at its own
/// prompt size. When the compaction was `applied`, the last request (the kept
/// summary) also sets the context gauge; the others only add spend. The first
/// row takes `event_key`, later ones `event_key:<n>`.
pub(crate) async fn apply_compaction_metrics(
    manager: &crate::session::SessionManager,
    session_config: &crate::agents::types::SessionConfig,
    usage: &crate::context_mgmt::CompactionUsage,
    applied: bool,
    event_key: &str,
    provider_name: Option<String>,
) -> Result<()> {
    let last = usage.requests().len().saturating_sub(1);
    for (i, request) in usage.requests().iter().enumerate() {
        let key = compaction_event_key(event_key, i);
        let provider = request.provider.clone().or_else(|| provider_name.clone());
        apply_session_metrics(
            manager,
            session_config,
            request,
            applied && i == last,
            &key,
            provider,
        )
        .await?;
    }
    Ok(())
}

fn compaction_event_key(event_key: &str, index: usize) -> String {
    if index == 0 {
        event_key.to_string()
    } else {
        format!("{event_key}:{index}")
    }
}

pub(crate) async fn apply_session_metrics(
    manager: &crate::session::SessionManager,
    session_config: &crate::agents::types::SessionConfig,
    usage: &ProviderUsage,
    is_compaction_usage: bool,
    event_key: &str,
    provider_name: Option<String>,
) -> Result<()> {
    let session_id = session_config.id.as_str();
    let (current_total, current_input, current_output) = if is_compaction_usage {
        let new_input = usage.usage.output_tokens;
        (new_input, new_input, None)
    } else {
        (
            usage.usage.total_tokens,
            usage.usage.input_tokens,
            usage.usage.output_tokens,
        )
    };

    let billed_total = usage.usage.billed_total();
    if billed_total.is_some() || usage.usage.total_tokens.is_some() {
        manager
            .apply_usage_event(UsageLedgerEntry {
                event_key: event_key.to_string(),
                session_id: session_id.to_string(),
                schedule_id: session_config.schedule_id.clone(),
                current_total_tokens: current_total,
                current_input_tokens: current_input,
                current_output_tokens: current_output,
                billed_total_tokens: billed_total,
                input_tokens: usage.usage.input_tokens,
                output_tokens: usage.usage.output_tokens,
                model_id: Some(usage.model.clone()),
                provider: provider_name,
                cache_read_tokens: Some(usage.usage.cache_read_input_tokens.unwrap_or(0)),
                cache_creation_tokens: Some(usage.usage.cache_creation_input_tokens.unwrap_or(0)),
            })
            .await?;
    } else {
        manager
            .update(session_id)
            .schedule_id(session_config.schedule_id.clone())
            .apply()
            .await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::Message;
    use crate::model::ModelConfig;
    use crate::providers::base::{Provider, ProviderUsage, Usage};
    use crate::providers::errors::ProviderError;
    use async_trait::async_trait;
    use rmcp::{
        handler::server::router::tool::ToolRouter, object, tool, tool_handler, tool_router,
    };

    #[test]
    fn context_tool_requires_the_default_direct_agent_surface() {
        use crate::agents::prompt_manager::PromptVariant::{Default, SmallLocal};

        assert!(offers_context_tool(Default, false, false, false, true));
        assert!(!offers_context_tool(SmallLocal, false, false, false, true));
        assert!(!offers_context_tool(Default, true, false, false, true));
        assert!(!offers_context_tool(Default, false, true, false, true));
        assert!(!offers_context_tool(Default, false, false, true, true));
        assert!(!offers_context_tool(Default, false, false, false, false));
    }

    #[derive(Clone)]
    struct MockProvider {
        model_config: ModelConfig,
    }

    #[async_trait]
    impl Provider for MockProvider {
        fn metadata() -> crate::providers::base::ProviderMetadata {
            crate::providers::base::ProviderMetadata::empty()
        }

        fn get_name(&self) -> &str {
            "mock"
        }

        fn get_model_config(&self) -> ModelConfig {
            self.model_config.clone()
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> anyhow::Result<(Message, ProviderUsage), ProviderError> {
            Ok((
                Message::assistant().with_text("ok"),
                ProviderUsage::new("mock".to_string(), Usage::default()),
            ))
        }
    }

    #[tokio::test]
    async fn crew_prompt_omits_local_hints_while_ordinary_prompt_keeps_them() -> anyhow::Result<()>
    {
        let working_dir = tempfile::tempdir()?;
        let canary = format!("prompt-local-context-canary-{}", uuid::Uuid::new_v4());
        std::fs::write(working_dir.path().join("AGENTS.md"), &canary)?;
        let store = tempfile::tempdir()?;
        let session_manager = Arc::new(crate::session::SessionManager::new(
            store.path().to_path_buf(),
        ));
        let crew_session = session_manager
            .create_session(
                working_dir.path().to_path_buf(),
                "crew-prompt-context".into(),
                SessionType::User,
            )
            .await?;
        let ordinary_session = session_manager
            .create_session(
                working_dir.path().to_path_buf(),
                "ordinary-prompt-context".into(),
                SessionType::User,
            )
            .await?;
        let provider: Arc<dyn Provider> = Arc::new(MockProvider {
            model_config: ModelConfig::new("test-model")?,
        });
        let manager =
            crate::crew::install_test_scope(&crew_session.id, Some(provider.as_ref())).await;
        let agent = Agent::with_config(crate::agents::AgentConfig::new(
            session_manager,
            Arc::new(crate::config::permission::PermissionManager::new(
                store.path().to_path_buf(),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));

        let (_tools, _toolshim_tools, crew_prompt, ..) = agent
            .prepare_tools_and_prompt_for_provider(&crew_session.id, working_dir.path(), &provider)
            .await?;
        assert!(
            !crew_prompt.contains(&canary),
            "Crew prompt leaked AGENTS.md: {crew_prompt}"
        );

        let (tools, shim_tools, prompt, bridge, guides, projection) = agent
            .prepare_text_only_reply(&crew_session.id, working_dir.path())
            .await?;
        assert!(!prompt.contains(&canary));
        assert!(tools.is_empty() && shim_tools.is_empty() && projection.tools().is_empty());
        assert!(bridge.is_none() && guides.is_empty());

        crate::crew::remove_test_scope(&manager, &crew_session.id).await;
        let (_tools, _toolshim_tools, ordinary_prompt, ..) = agent
            .prepare_tools_and_prompt_for_provider(
                &ordinary_session.id,
                working_dir.path(),
                &provider,
            )
            .await?;
        assert!(
            ordinary_prompt.contains(&canary),
            "ordinary prompt lost AGENTS.md: {ordinary_prompt}"
        );
        let (_, _, prompt, ..) = agent
            .prepare_text_only_reply(&ordinary_session.id, working_dir.path())
            .await?;
        assert!(prompt.contains(&canary));
        Ok(())
    }

    #[test]
    fn live_skill_inventory_attaches_only_to_the_enabled_skills_capability() {
        use crate::agents::extension::{ExtensionClassification, ExtensionInfo};

        let mut enabled = vec![ExtensionInfo::capability("skills", "static", false)];
        assert!(attach_skill_inventory(&mut enabled, "live generation 2"));
        assert_eq!(enabled[0].instructions, "static\n\nlive generation 2");

        let mut installed_extension = vec![ExtensionInfo::classified(
            "skills",
            "third party",
            false,
            ExtensionClassification::Extension,
        )];
        assert!(!attach_skill_inventory(
            &mut installed_extension,
            "must not attach"
        ));
        assert_eq!(installed_extension[0].instructions, "third party");
    }

    #[test]
    fn effective_tool_rosters_distinguish_module_access_from_direct_calls() {
        use crate::agents::extension::ExtensionInfo;

        let mut entries = vec![ExtensionInfo::capability("developer", "guidance", false)];
        let available = vec![
            Tool::new("developer__shell", "shell", object!({"type": "object"})),
            Tool::new(
                "developer__text_editor",
                "editor",
                object!({"type": "object"}),
            ),
        ];
        let direct = vec![available[0].clone()];

        attach_effective_tool_rosters(&mut entries, &available, &direct);
        assert_eq!(entries[0].available_tools, ["shell", "text_editor"]);
        assert_eq!(entries[0].directly_callable_tools, ["shell"]);

        let platform = vec![Tool::new(
            "platform__ingest_conversation".to_string(),
            "ingest".to_string(),
            object!({"type": "object"}),
        )];
        add_core_platform_capability(&mut entries, &platform);
        attach_effective_tool_rosters(&mut entries, &platform, &platform);
        let core = entries.iter().find(|info| info.name == "platform").unwrap();
        assert_eq!(core.available_tools, ["ingest_conversation"]);
        assert_eq!(core.directly_callable_tools, ["ingest_conversation"]);
    }

    /// The narrowed instruction blocks fire on the manager's map KEY, which is
    /// not the extension's declared name. Workspace declares `"Workspace"` and
    /// is keyed `workspace`, so the comparison was never true and the full
    /// instructions shipped even with only the delegation tools callable.
    ///
    /// Asserted for BOTH capabilities that narrow, and in both directions —
    /// Code Execution's constant is already normalized, so testing only it
    /// would have passed while Workspace stayed dead.
    #[test]
    fn a_narrowed_capability_is_matched_by_its_map_key_not_its_declared_name() {
        use crate::agents::extension::ExtensionInfo;

        let narrowed = |key: &str, tool: &str| {
            let mut entries = vec![ExtensionInfo::capability(key, "FULL GUIDANCE", false)];
            let tools = vec![Tool::new(
                format!("{key}__{tool}"),
                "t",
                object!({"type": "object"}),
            )];
            attach_effective_tool_rosters(&mut entries, &tools, &tools);
            entries.remove(0).instructions
        };

        // `workspace_open` absent -> delegation-only.
        assert!(narrowed("workspace", "subagent").contains("delegation-only"));
        // `workspace_open` present -> the full block survives.
        assert_eq!(narrowed("workspace", "workspace_open"), "FULL GUIDANCE");

        assert!(narrowed("code_execution", "read_module").contains("restricted to the effective"));
        assert_eq!(narrowed("code_execution", "execute_code"), "FULL GUIDANCE");

        // And the declared name is genuinely not the key, so the guard is not
        // vacuous.
        assert_ne!(
            crate::agents::workspace_extension::EXTENSION_NAME,
            crate::config::extensions::name_to_key(
                crate::agents::workspace_extension::EXTENSION_NAME
            )
        );
    }

    /// The Skills capability's prose is narrowed to the conversation's own
    /// roster.
    ///
    /// `get_extensions_info` — which is what puts that prose in the system
    /// prompt of every turn — is filtered by `allowed_extension_keys` and never
    /// by `available_tools`, so an application agent granted
    /// `searchSkills` + `loadSkill` read instructions for five more operations
    /// and called tools that answer with a refusal. Nothing else catches it:
    /// the roster is correct, the dispatch is correct, and only the prompt lies.
    /// AD-16: Copilot's instructions and its `get_app_state` description send web pages to the
    /// Biorouter Browser's tools. Where the roster offers none (a subagent, a scheduled run, the
    /// CLI, `serve`, a chat that switched the browser off), both say the same rule without
    /// naming them; where it offers them, both are unchanged.
    #[test]
    fn copilot_names_browser_tools_only_where_the_roster_offers_them() {
        use crate::agents::extension::ExtensionInfo;
        use biorouter_mcp::computer_use::contract;

        let copilot_tools = || {
            contract::tools()
                .into_iter()
                .map(|mut tool| {
                    tool.name = format!("computercontroller__{}", tool.name).into();
                    tool
                })
                .collect::<Vec<Tool>>()
        };
        let browser = Tool::new("browser__browser_open", "open", object!({"type": "object"}));
        let prose = |tools: &[Tool]| {
            let mut entries = vec![ExtensionInfo::capability(
                "computercontroller",
                &contract::instructions(),
                false,
            )];
            attach_effective_tool_rosters(&mut entries, tools, tools);
            entries.remove(0).instructions
        };
        let description = |tools: &[Tool]| {
            let mut tools = tools.to_vec();
            route_copilot_for_roster(&mut tools);
            tools
                .into_iter()
                .find(|tool| tool.name == "computercontroller__get_app_state")
                .and_then(|tool| tool.description)
                .unwrap()
                .to_string()
        };

        let without = copilot_tools();
        let mut with = copilot_tools();
        with.push(browser);
        assert!(!prose(&without).contains("browser_"), "{}", prose(&without));
        assert!(prose(&without).contains(contract::ROUTING_SENTENCE_WITHOUT_BROWSER));
        assert!(!description(&without).contains("browser_"));
        assert_eq!(prose(&with), contract::instructions());
        assert!(description(&with).contains("for a web page use browser_open"));
        assert!(description(&with).contains(contract::ROUTING_SENTENCE));
    }

    #[test]
    fn the_skills_capability_advertises_only_the_operations_this_conversation_can_call() {
        use crate::agents::extension::ExtensionInfo;

        const ALL: [&str; 9] = [
            "searchSkills",
            "loadSkill",
            "searchMarketplaceSkills",
            "installMarketplaceSkill",
            "importSkillPackage",
            "removeSkillPackage",
            "setSkillEnabled",
            "checkSkillUpdates",
            "updateSkills",
        ];
        let prose = |granted: &[&str]| {
            let mut entries = vec![ExtensionInfo::capability("skills", "FULL GUIDANCE", false)];
            let tools: Vec<Tool> = granted
                .iter()
                .map(|name| {
                    Tool::new(
                        format!("skills__{name}"),
                        "t",
                        object!({ "type": "object" }),
                    )
                })
                .collect();
            attach_effective_tool_rosters(&mut entries, &tools, &tools);
            entries.remove(0).instructions
        };

        // The app-agent grant (`APP_SKILLS_TOOLS`).
        let app = prose(&["searchSkills", "loadSkill"]);
        assert!(app.contains("searchSkills"), "{app}");
        assert!(app.contains("loadSkill"), "{app}");
        for refused in &ALL[2..] {
            assert!(
                !app.contains(refused),
                "the prompt must not teach `{refused}`, which this conversation cannot call: {app}"
            );
        }
        assert!(
            !app.contains("desktop approval"),
            "the approval sentence describes a click no granted operation can reach: {app}"
        );

        // Nothing taken away: the full prose survives intact, so the arm cannot
        // quietly shrink an ordinary chat's instructions.
        let full = prose(&ALL);
        for op in ALL {
            assert!(
                full.contains(op),
                "the full roster must keep `{op}`: {full}"
            );
        }
        assert!(full.contains("desktop approval"), "{full}");
        assert!(!full.contains("about-biorouter"), "{full}");

        // And a roster with nothing on it says so rather than listing seven
        // operations that all refuse.
        let none = prose(&[]);
        for op in ALL {
            assert!(!none.contains(op), "{none}");
        }
        assert!(
            none.contains("none of its operations are callable"),
            "{none}"
        );
    }

    /// Two routes describe ONE model-facing surface: the read-only count
    /// (`callable_tool_count`, behind `GET /agent/callable_tool_count`) and the
    /// turn's own preparation. They must agree — and the count route must not
    /// grade, because grading replaces the execution policy a running turn
    /// approves against.
    ///
    /// ⚠ Both reads resolve the platform gates independently
    /// (`Agent::platform_tool_gates`), and one of those gates —
    /// `session_blobs` — is `message_blobs::lazy_load_enabled()`, a LIVE read
    /// of the config layer, which resolves `BIOROUTER_SESSION_BLOB_LAZY_LOAD`
    /// from the process environment. So this test's surface used to be
    /// whatever the binary's other tests had left in the environment at each of
    /// the two instants, and CI caught it: `left: 4, right: 5`, the fifth tool
    /// being `platform__read_session_blob`, which appeared between the two
    /// reads because a concurrent `#[serial]` test had just parked the flag.
    ///
    /// The gate is therefore an INPUT here, stated once as a task-local config
    /// override — invisible to every other test, so it needs no lock and gives
    /// none — and the expected roster is derived from a single sample of the
    /// same gates rather than from a hard-coded number. A tool that appears
    /// from somewhere else now names itself instead of moving a count by one.
    #[tokio::test]
    async fn callable_count_is_pure_while_turn_prep_grades_sorted_frontend_tools(
    ) -> anyhow::Result<()> {
        let overrides = std::collections::HashMap::from([(
            "BIOROUTER_SESSION_BLOB_LAZY_LOAD".to_string(),
            "true".to_string(),
        )]);
        crate::config::with_config_overrides(overrides, async {
            let agent = crate::agents::Agent::new();

            let session = agent
                .config
                .session_manager
                .create_session(
                    std::path::PathBuf::default(),
                    "test-prepare-tools".to_string(),
                    SessionType::Hidden,
                )
                .await?;

            let model_config = ModelConfig::new("test-model").unwrap();
            let provider = std::sync::Arc::new(MockProvider { model_config });
            agent.update_provider(provider, &session.id).await?;

            // Add unsorted frontend tools
            let frontend_tools = vec![
                Tool::new(
                    "frontend__z_tool".to_string(),
                    "Z tool".to_string(),
                    object!({ "type": "object", "properties": { } }),
                ),
                Tool::new(
                    "frontend__a_tool".to_string(),
                    "A tool".to_string(),
                    object!({ "type": "object", "properties": { } }),
                ),
            ];

            agent
                .add_extension(crate::agents::extension::ExtensionConfig::Frontend {
                    name: "frontend".to_string(),
                    description: "desc".to_string(),
                    tools: frontend_tools,
                    instructions: None,
                    bundled: None,
                    available_tools: vec![],
                })
                .await
                .unwrap();

            // The whole roster this agent may advertise, stated rather than
            // inherited: the two frontend tools registered above, plus whatever the
            // platform gates open — sampled ONCE, here, from the same accessor both
            // routes use.
            let mut expected: Vec<String> = agent
                .platform_tool_gates()
                .await
                .tools(None)
                .into_iter()
                .map(|tool| tool.name.to_string())
                .chain([
                    super::super::context_tool::CONTEXT_TOOL_NAME.to_string(),
                    "frontend__a_tool".to_string(),
                    "frontend__z_tool".to_string(),
                ])
                .collect();
            expected.sort();
            assert!(
                expected.contains(&"platform__read_session_blob".to_string()),
                "the override above must reach the gates, else this test is back to \
             reading the ambient environment: {expected:?}"
            );

            let working_dir = std::env::current_dir()?;
            assert!(agent.tool_risks.is_empty());
            let callable_count = agent.callable_tool_count(&session.id).await?;
            assert_eq!(
                callable_count,
                expected.len(),
                "the count route must report the model-facing surface"
            );
            assert!(
                agent.tool_risks.is_empty(),
                "a read-only count request mutated the shared risk registry"
            );

            let (tools, _toolshim_tools, _system_prompt) = agent
                .prepare_tools_and_prompt(&session.id, &working_dir)
                .await?;
            assert_eq!(callable_count, tools.len());
            assert_eq!(agent.tool_risks.len(), tools.len());

            // Sorted ascending, and exactly the roster named above — a stable order
            // is what preserves multi-session prompt caching.
            let names: Vec<String> = tools.iter().map(|t| t.name.clone().into_owned()).collect();
            assert_eq!(names, expected);

            Ok(())
        })
        .await
    }

    /// J-P03: a Frontend tool joins the model's surface after `list_tools`
    /// has applied a preset child's clamp, so the surface asks the clamp
    /// itself. Here the Frontend config is in place before the clamp (a preset
    /// child never holds one: `Agent::add_extension` refuses it once the
    /// clamp is set), and the clamp, computed from the tools the child was
    /// listed, does not hold it.
    #[tokio::test]
    async fn a_preset_childs_surface_offers_no_frontend_tool_outside_its_clamp(
    ) -> anyhow::Result<()> {
        use crate::agents::subagent_presets::{SpawnPreset, ToolClamp};
        let agent = crate::agents::Agent::new();
        let session = agent
            .config
            .session_manager
            .create_session(
                std::path::PathBuf::default(),
                format!("preset-frontend-{}", uuid::Uuid::new_v4()),
                SessionType::SubAgent,
            )
            .await?;
        agent
            .update_provider(
                Arc::new(MockProvider {
                    model_config: ModelConfig::new("test-model").unwrap(),
                }),
                &session.id,
            )
            .await?;
        agent
            .add_extension(crate::agents::extension::ExtensionConfig::Frontend {
                name: "page".to_string(),
                description: "desc".to_string(),
                tools: vec![Tool::new(
                    "page__click".to_string(),
                    "Click".to_string(),
                    object!({ "type": "object", "properties": { } }),
                )],
                instructions: None,
                bundled: None,
                available_tools: vec![],
            })
            .await?;
        let names = |tools: &[Tool]| -> Vec<String> {
            tools.iter().map(|t| t.name.clone().into_owned()).collect()
        };
        let (before, _, _) = agent
            .prepare_tools_and_prompt(&session.id, &std::env::current_dir()?)
            .await?;
        assert!(
            names(&before).contains(&"page__click".to_string()),
            "an unclamped agent offers its Frontend tool: {:?}",
            names(&before)
        );
        assert!(agent.is_frontend_tool("page__click").await);

        let listed = agent.list_tools(&session.id, None).await;
        let clamp = ToolClamp::for_preset(
            SpawnPreset::OnlyExtensions,
            &listed,
            &agent.get_extension_configs().await,
        );
        assert!(!clamp.offers("page__click"));
        agent.install_spawn_tool_clamp(clamp)?;
        let (after, _, _) = agent
            .prepare_tools_and_prompt(&session.id, &std::env::current_dir()?)
            .await?;
        assert!(
            !names(&after).contains(&"page__click".to_string()),
            "a preset child's surface holds only clamped tools: {:?}",
            names(&after)
        );
        assert_eq!(agent.callable_tool_count(&session.id).await?, after.len());
        // And a call to it is not handed to the frontend, which no clamp
        // check is on: it takes the ordinary route, where dispatch refuses it.
        assert!(
            !agent.is_frontend_tool("page__click").await,
            "a preset child routes no unclamped call to the frontend"
        );
        Ok(())
    }

    #[tokio::test]
    async fn subagent_prompt_makes_the_latest_direct_human_message_authoritative(
    ) -> anyhow::Result<()> {
        let agent = crate::agents::Agent::new();
        let session = agent
            .config
            .session_manager
            .create_session(
                std::path::PathBuf::default(),
                format!("steerable-subagent-{}", uuid::Uuid::new_v4()),
                SessionType::SubAgent,
            )
            .await?;
        agent
            .update_provider(
                Arc::new(MockProvider {
                    model_config: ModelConfig::new("test-model").unwrap(),
                }),
                &session.id,
            )
            .await?;

        let (_, _, system_prompt) = agent
            .prepare_tools_and_prompt(&session.id, std::path::Path::new("."))
            .await?;

        assert!(system_prompt.contains(SUBAGENT_STEERING_INSTRUCTIONS));
        assert!(system_prompt.contains("supersedes any conflicting earlier task instruction"));
        Ok(())
    }

    /// Prompt-cache stability: the system text and the tools array come FIRST
    /// in every request, so a byte that moves between two requests of the
    /// same chat makes the second re-read the whole conversation at the
    /// fresh-input price (Versa, 2026-11: one changed clock line took cached
    /// tokens from 26,694 to 0). Two consecutive turns, with every platform
    /// extension loaded and the chat changing in between the way a turn
    /// changes it (messages stored, the checklist written, the clock moving),
    /// must render an identical prompt and identical tools. Serial with the tests that set the
    /// workspace services override: whether a tool gets the host's background option reads that
    /// process-global slot, so a neighbour setting it between the two turns would change a tool.
    #[tokio::test]
    #[serial_test::serial(workspace_services)]
    async fn two_consecutive_turns_send_an_identical_system_prompt_and_tools() -> anyhow::Result<()>
    {
        use crate::agents::extension::{ExtensionConfig, PLATFORM_EXTENSIONS};

        let dir = tempfile::tempdir()?;
        let agent = crate::agents::Agent::with_config(crate::agents::AgentConfig::new(
            Arc::new(crate::session::SessionManager::new(
                dir.path().to_path_buf(),
            )),
            Arc::new(crate::config::permission::PermissionManager::new(
                dir.path().to_path_buf(),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        let session = agent
            .config
            .session_manager
            .create_session(
                dir.path().to_path_buf(),
                "cache-stable".to_string(),
                SessionType::User,
            )
            .await?;
        agent
            .update_provider(
                Arc::new(MockProvider {
                    model_config: ModelConfig::new("test-model").unwrap(),
                }),
                &session.id,
            )
            .await?;
        let mut names: Vec<&&str> = PLATFORM_EXTENSIONS.keys().collect();
        names.sort();
        let mut loaded = Vec::new();
        for name in names {
            let def = &PLATFORM_EXTENSIONS[*name];
            let added = agent
                .extension_manager
                .add_extension(ExtensionConfig::Platform {
                    name: name.to_string(),
                    description: def.description.to_string(),
                    bundled: None,
                    available_tools: Vec::new(),
                })
                .await;
            if added.is_ok() {
                loaded.push(name.to_string());
            }
        }
        assert!(
            loaded.len() >= 5,
            "most platform extensions load in a test: {loaded:?}"
        );

        let first = agent
            .prepare_tools_and_prompt(&session.id, dir.path())
            .await?;

        // What a turn does to the chat between two requests.
        let sm = &agent.config.session_manager;
        sm.add_message(&session.id, &Message::user().with_text("count the rows"))
            .await?;
        sm.add_message(
            &session.id,
            &Message::assistant().with_text("There are 12."),
        )
        .await?;
        sm.update_extension_state(&session.id, "todo", "v1", |_| {
            Ok(serde_json::json!({"tasks": [{"id": 1, "text": "count", "status": "completed"}]}))
        })
        .await?;
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

        let second = agent
            .prepare_tools_and_prompt(&session.id, dir.path())
            .await?;

        if first.2 != second.2 {
            let at = first
                .2
                .char_indices()
                .zip(second.2.chars())
                .find(|((_, a), b)| a != b)
                .map(|((i, _), _)| i)
                .unwrap_or(first.2.len().min(second.2.len()));
            let from = at.saturating_sub(120);
            let window = |text: &str| -> String {
                text.char_indices()
                    .filter(|(i, _)| *i >= from && *i < at + 200)
                    .map(|(_, c)| c)
                    .collect()
            };
            panic!(
                "the system prompt changed between turns at byte {at}:\n--- first\n{}\n--- second\n{}",
                window(&first.2),
                window(&second.2),
            );
        }
        let encode = |tools: &[rmcp::model::Tool]| -> Vec<String> {
            tools
                .iter()
                .map(|t| serde_json::to_string(t).unwrap())
                .collect()
        };
        let (a, b) = (encode(&first.0), encode(&second.0));
        assert_eq!(a.len(), b.len(), "the tool list changed size between turns");
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x, y, "a tool changed between turns");
        }
        assert_eq!(
            crate::context_mgmt::prompt_fingerprint::fingerprint(&first.2, &first.0),
            crate::context_mgmt::prompt_fingerprint::fingerprint(&second.2, &second.0),
        );
        Ok(())
    }

    #[test]
    fn the_code_execution_filter_keeps_the_prefixed_spawn_tool_and_workspace_tools() {
        let prefix = format!("{CODE_EXECUTION_EXTENSION}__");
        let frontend: HashSet<String> = ["ui__pick_a_file".to_string()].into_iter().collect();
        let no_frontend = HashSet::new();
        // Kept: the sandbox itself …
        assert!(survives_code_execution_filter(
            &format!("{prefix}execute_code"),
            &prefix,
            &no_frontend
        ));
        // … both spellings of the spawn tool — a filter that knows only the
        // bare name deletes delegation from every default session …
        assert!(survives_code_execution_filter(
            "subagent",
            &prefix,
            &no_frontend
        ));
        assert!(survives_code_execution_filter(
            "workspace__subagent",
            &prefix,
            &no_frontend
        ));
        // … and the whole workspace surface, or enabling Workspace Control
        // silently does nothing in the default configuration.
        assert!(survives_code_execution_filter(
            "workspace__workspace_list",
            &prefix,
            &no_frontend
        ));
        assert!(survives_code_execution_filter(
            "workspace__workspace_send_prompt",
            &prefix,
            &no_frontend
        ));
        // … every Agent-dispatched platform tool, which no script can import
        // (issue #141). Asserted HERE, beside the rest of the filter, so an
        // editor of this predicate sees the case rather than having to know
        // that `agent.rs` holds a separate test about it.
        for name in crate::agents::platform_tools::PLATFORM_TOOL_NAMES {
            assert!(
                survives_code_execution_filter(name, &prefix, &no_frontend),
                "{name} is dispatched by the agent loop and is in no importable module"
            );
        }
        // … the workflow structured-output tool, or a workflow with a
        // `response.json_schema` has no way to emit its result at all …
        assert!(survives_code_execution_filter(
            FINAL_OUTPUT_TOOL_NAME,
            &prefix,
            &no_frontend
        ));
        // … and whatever the interface registered as a frontend tool, which is
        // the one family with no name shape to test.
        assert!(survives_code_execution_filter(
            "ui__pick_a_file",
            &prefix,
            &frontend
        ));
        assert!(!survives_code_execution_filter(
            "ui__pick_a_file",
            &prefix,
            &no_frontend
        ));
        for name in [
            "dictionary__add_terms",
            "dictionary__list_terms",
            "dictionary__remove_added_terms",
        ] {
            assert!(survives_code_execution_filter(name, &prefix, &no_frontend));
        }
        assert!(!survives_code_execution_filter(
            "dictionary__unexpected_tool",
            &prefix,
            &no_frontend
        ));
        // … the decision tools, by exact name: from a script `decide`'s
        // nested question shape is only `questions: object`, and its batch
        // card never reaches the transcript …
        assert!(survives_code_execution_filter(
            crate::agents::decisions_extension::DECIDE_TOOL_NAME,
            &prefix,
            &no_frontend
        ));
        assert!(survives_code_execution_filter(
            crate::agents::decisions_extension::DECISION_MODELS_TOOL_NAME,
            &prefix,
            &no_frontend
        ));
        assert!(!survives_code_execution_filter(
            "decisions__something_else",
            &prefix,
            &no_frontend
        ));
        // … and A2UI's view tool, whose view a script never draws, so a question can be asked
        // and waited on (live check F6). The figure tools stay in scripts.
        assert!(survives_code_execution_filter(
            "a2ui__present_surface",
            &prefix,
            &no_frontend
        ));
        for name in ["a2ui__render_figure", "a2ui__describe_catalog"] {
            assert!(!survives_code_execution_filter(name, &prefix, &no_frontend));
        }
        // Dropped: everything the model is supposed to reach through code, the shell's job
        // tools included.
        assert!(!survives_code_execution_filter(
            "developer__shell_status",
            &prefix,
            &no_frontend
        ));
        assert!(!survives_code_execution_filter(
            "memory__remember",
            &prefix,
            &no_frontend
        ));
    }

    #[test]
    fn memory_bridge_code_execution_keeps_only_the_builtin_memory_tools_direct() {
        let prefix = format!("{CODE_EXECUTION_EXTENSION}__");
        let no_frontend = HashSet::new();
        for name in [
            "memory__retrieve_memories",
            "memory__remember_memory",
            "memory__remove_memory_category",
            "memory__remove_specific_memory",
        ] {
            assert!(
                survives_code_execution_filter(name, &prefix, &no_frontend),
                "{name} must remain callable so global-memory consent can run"
            );
        }
        for name in [
            "memory__unexpected_tool",
            "memory__remember",
            "memory_extension__remember_memory",
            "third_party__remember_memory",
        ] {
            assert!(!survives_code_execution_filter(name, &prefix, &no_frontend));
        }
    }

    /// The checklist stays a direct call in Code Execution mode. Before this,
    /// `todo__*` collapsed into the JS catalogue with everything else and a
    /// model reached it only by scripting — which it did once, when told to.
    #[test]
    fn the_code_execution_filter_keeps_every_todo_tool_directly_callable() {
        let prefix = format!("{CODE_EXECUTION_EXTENSION}__");
        let no_frontend = HashSet::new();
        for name in crate::agents::todo_extension::TODO_TOOL_NAMES {
            assert!(
                survives_code_execution_filter(name, &prefix, &no_frontend),
                "{name} is a cheap structural call the planning gate points at by name, so \
                 Code Execution mode must keep it directly callable"
            );
        }
        // Exact names, not a prefix: a third-party server keyed `todo` gets no
        // exemption from sharing the builtin's key.
        assert!(!survives_code_execution_filter(
            "todo__some_other_tool",
            &prefix,
            &no_frontend
        ));
    }

    /// AO-12: Crew's two person tools stay direct calls in Code Execution mode, by the same
    /// predicate that strips them from the script catalogue. The grant's worker tools are not
    /// person tools: a granted chat still reaches them from a script.
    #[test]
    fn the_code_execution_filter_keeps_the_person_tools_directly_callable() {
        let prefix = format!("{CODE_EXECUTION_EXTENSION}__");
        let no_frontend = HashSet::new();
        for tool in crate::crew::tool_host::PersonTool::ALL {
            assert!(
                runs_only_from_the_agent_loop(tool.name(), &[PersonCapability::Crew]),
                "{}",
                tool.name()
            );
            // By identity: a chat whose `crew` key is an extension of the person's own may run
            // its tool of the same name from a script.
            assert!(
                !runs_only_from_the_agent_loop(tool.name(), &[]),
                "{}",
                tool.name()
            );
            assert!(
                survives_code_execution_filter(tool.name(), &prefix, &no_frontend),
                "{} is never importable, so it must stay a direct call",
                tool.name()
            );
        }
        for name in ["crew__connections", "crew__request", "crew__something_else"] {
            assert!(!runs_only_from_the_agent_loop(name, &[]), "{name}");
            assert!(
                !survives_code_execution_filter(name, &prefix, &no_frontend),
                "{name}"
            );
        }
        // The knowledge base deletion keeps its place in the same predicate.
        assert!(runs_only_from_the_agent_loop(
            "knowledge__kb_delete_base",
            &[]
        ));
        assert!(!runs_only_from_the_agent_loop("knowledge__kb_search", &[]));
    }

    /// Model setup's and Settings' tools are never importable into a Code Execution script,
    /// and so stay direct calls, by the same predicate as Crew's person tools; a call of one is
    /// never started in the background either. By identity: where the chat does not hold the
    /// capability's own client the names are an extension's of the person's own, and are
    /// reached from a script and in the background as any extension's are.
    #[test]
    fn only_a_capabilitys_own_tools_are_held_to_the_agent_loop() {
        use crate::agents::person_tools::PERSON_ONLY;
        for capability in PERSON_ONLY {
            let names = [capability.read_tool(), capability.change_tool()];
            let tools: Vec<Tool> = names
                .iter()
                .map(|name| Tool::new(name.to_string(), "test tool", serde_json::Map::new()))
                .collect();
            for name in names {
                assert!(runs_only_from_the_agent_loop(name, &[capability]), "{name}");
                assert!(!runs_only_from_the_agent_loop(name, &[]), "{name}");
                assert!(can_request_background(name), "{name}: the chat decides");
            }
            assert_eq!(
                names_run_only_from_the_agent_loop(&tools, &[capability]).len(),
                tools.len()
            );
            assert!(names_run_only_from_the_agent_loop(&tools, &[]).is_empty());

            for (own, offered) in [(&[capability][..], 0), (&[][..], names.len())] {
                let mut surface = tools.clone();
                surface.push(Tool::new(TOOL_JOB, "job actions", serde_json::Map::new()));
                let excluded = names_run_only_from_the_agent_loop(&surface, own);
                assert_eq!(
                    add_background_option(&mut surface, &excluded).len(),
                    offered,
                    "{capability:?} held: {own:?}"
                );
            }
        }
        for name in ["models__other", "settings__other", "settingsx__read"] {
            assert!(!runs_only_from_the_agent_loop(name, &PERSON_ONLY), "{name}");
        }
    }

    /// The same at the model's own roster, through turn preparation, in a chat with Code
    /// Execution on: a capability's tools stay direct calls, while a person's own extension
    /// under the same key is reached from a script, as any extension's tools are there.
    ///
    /// And it feeds the permission inspector: the turn records the capability whose own client
    /// the chat holds, so the inspector leaves that capability's tools to its own card, and
    /// records nothing for the person's own extension, which the inspector asks about. The
    /// record follows the chat: a turn after the client is gone clears it.
    ///
    /// Model setup's host stands in here, one that makes changes, and a settings host beside it:
    /// without them a chat is not offered their tools at all
    /// (`models_extension::offered_models_tools`, `Agent::offered_settings_tools`).
    #[tokio::test]
    async fn turn_preparation_tells_a_capability_from_a_persons_own_extension() {
        use crate::model_setup::tool_host::{with_host_for_tests, ModelSetupHost, ModelsToolCall};

        struct ChangesHost;

        #[async_trait::async_trait]
        impl ModelSetupHost for ChangesHost {
            fn changes(&self) -> bool {
                true
            }

            async fn call(&self, _call: ModelsToolCall) -> anyhow::Result<serde_json::Value> {
                anyhow::bail!("this test calls no tool")
            }
        }

        // Settings likewise needs its host, one that can show a card.
        let settings = crate::agents::settings_extension::tests::host_fixture(true);
        with_host_for_tests(
            Some(Arc::new(ChangesHost)),
            crate::settings::host::with_host_for_tests(
                Some(settings.host.clone()),
                Box::pin(tells_a_capability_from_a_persons_own_extension()),
            ),
        )
        .await;
    }

    async fn tells_a_capability_from_a_persons_own_extension() {
        use crate::agents::extension::ExtensionConfig;
        use crate::agents::person_tools::{test_clients, PERSON_ONLY};

        for capability in PERSON_ONLY {
            for (config, own) in [
                (test_clients::own_client(capability), true),
                (test_clients::persons_own(capability), false),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let (agent, session) = chat_with_code_execution(dir.path()).await;
                test_clients::load(&agent.extension_manager, capability, config).await;
                let (tools, _, _) = agent
                    .prepare_tools_and_prompt(&session.id, dir.path())
                    .await
                    .unwrap();
                for tool in [capability.read_tool(), capability.change_tool()] {
                    assert_eq!(
                        tools.iter().any(|offered| offered.name == tool),
                        own,
                        "{tool} as a direct call"
                    );
                    assert_eq!(
                        agent.tool_risks.person_tool(tool),
                        own.then_some(capability),
                        "{tool} as the inspector reads it"
                    );
                }

                agent
                    .extension_manager
                    .remove_extension(capability.extension_key())
                    .await
                    .unwrap();
                agent
                    .prepare_tools_and_prompt(&session.id, dir.path())
                    .await
                    .unwrap();
                assert_eq!(
                    agent.tool_risks.person_tool(capability.change_tool()),
                    None,
                    "{capability:?} is gone"
                );
            }

            // The real client, spawned the way the chat's own switch spawns it: what Models pull
            // request 4 turned on, and S5 will.
            let dir = tempfile::tempdir().unwrap();
            let (agent, session) = chat_with_code_execution(dir.path()).await;
            let real: ExtensionConfig = test_clients::own_client(capability);
            agent.extension_manager.add_extension(real).await.unwrap();
            agent
                .prepare_tools_and_prompt(&session.id, dir.path())
                .await
                .unwrap();
            for tool in [capability.read_tool(), capability.change_tool()] {
                assert_eq!(agent.tool_risks.person_tool(tool), Some(capability));
            }
        }
    }

    /// A person's own chat, in a store of its own, with a model bound and Code Execution on.
    async fn chat_with_code_execution(
        dir: &std::path::Path,
    ) -> (crate::agents::Agent, crate::session::Session) {
        let agent = crate::agents::Agent::with_config(crate::agents::AgentConfig::new(
            Arc::new(crate::session::SessionManager::new(dir.to_path_buf())),
            Arc::new(crate::config::permission::PermissionManager::new(
                dir.to_path_buf(),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        let session = agent
            .config
            .session_manager
            .create_session(dir.to_path_buf(), "person tools".into(), SessionType::User)
            .await
            .unwrap();
        agent
            .update_provider(
                Arc::new(MockProvider {
                    model_config: ModelConfig::new("test-model").unwrap(),
                }),
                &session.id,
            )
            .await
            .unwrap();
        agent
            .extension_manager
            .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                name: CODE_EXECUTION_EXTENSION.to_string(),
                description: "Code Execution".to_string(),
                bundled: Some(true),
                available_tools: Vec::new(),
            })
            .await
            .unwrap();
        (agent, session)
    }

    #[tokio::test]
    async fn code_execution_offers_direct_baam_install_only_for_one_matching_request(
    ) -> anyhow::Result<()> {
        use crate::agents::session_confirmation::INSTALL_EXTENSION_TOOL;
        use crate::permission::direct_request::{self, DirectRequest, Intent};
        use tokio_util::sync::CancellationToken;

        let dir = tempfile::tempdir()?;
        let (agent, session) = chat_with_code_execution(dir.path()).await;
        agent
            .add_extension(
                crate::agents::extension_manager::resolve_bundled_extension("extensionmanager")
                    .unwrap()
                    .into_config("Extension Manager".into()),
            )
            .await?;
        let provider = agent.provider().await?;
        let prepare = || agent.prepare_model_tool_surface(&session.id, &provider);
        let has_installer =
            |tools: &[Tool]| tools.iter().any(|tool| tool.name == INSTALL_EXTENSION_TOOL);
        let ordinary = prepare().await;
        assert!(ordinary.code_execution_active);
        assert!(has_installer(&ordinary.available_tools));
        assert!(!has_installer(ordinary.projection.tools()));

        let install = "Install fixture-1 from BAAM";
        for (id, text, expected) in [
            ("other", install, false),
            (session.id.as_str(), "Launch Crew", false),
            (
                session.id.as_str(),
                "Install BAAM extension fixture-1 and enable",
                false,
            ),
            (session.id.as_str(), install, true),
        ] {
            let request = DirectRequest::new(
                id.to_owned(),
                Intent::parse(text).unwrap(),
                CancellationToken::new(),
            );
            direct_request::scope(Some(request), async {
                let surface = prepare().await;
                assert!(surface.code_execution_active);
                assert_eq!(has_installer(surface.projection.tools()), expected);
                assert_eq!(has_installer(&surface.directly_callable_tools), expected);
                direct_request::revoke();
                assert!(!has_installer(prepare().await.projection.tools()));
            })
            .await;
        }
        Ok(())
    }

    /// A Crew host that records, for each call, the base of the key the daemon's host applies
    /// a change under (`crew_tools::idempotency_key`): the agent loop's id for the tool call,
    /// or a fresh one when the call has none, as a script's sub-call has none.
    #[derive(Default)]
    struct KeyRecordingHost {
        keys: std::sync::Mutex<Vec<String>>,
        from_the_loop: std::sync::Mutex<Vec<bool>>,
    }

    #[async_trait]
    impl crate::crew::tool_host::CrewToolHost for KeyRecordingHost {
        async fn call(
            &self,
            call: crate::crew::tool_host::PersonToolCall,
        ) -> anyhow::Result<serde_json::Value> {
            self.from_the_loop
                .lock()
                .unwrap()
                .push(call.tool_call_id.is_some());
            let key = call
                .tool_call_id
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            self.keys.lock().unwrap().push(key);
            Ok(json!({ "ran": call.action }))
        }
    }

    /// A person's own chat with Crew, Code Execution and Todo loaded, in a store of its own.
    async fn a_code_execution_crew_chat() -> anyhow::Result<(Agent, crate::session::Session)> {
        let store = tempfile::TempDir::new()?;
        let sessions = Arc::new(crate::session::SessionManager::new(
            store.path().to_path_buf(),
        ));
        let session = sessions
            .create_session(
                store.path().to_path_buf(),
                "A chat".into(),
                SessionType::User,
            )
            .await?;
        std::mem::forget(store); // keep the sqlite file alive for the test
        let agent = Agent::with_config(crate::agents::AgentConfig::new(
            sessions,
            crate::config::permission::PermissionManager::instance(),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        for name in [
            crate::agents::crew_extension::EXTENSION_NAME,
            CODE_EXECUTION_EXTENSION,
            "todo",
        ] {
            agent
                .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                    name: name.into(),
                    description: name.into(),
                    bundled: Some(true),
                    available_tools: vec![],
                })
                .await?;
        }
        Ok((agent, session))
    }

    /// WI-6: with Code Execution on (the default), the person tools are on the model's roster
    /// and absent from the script catalogue, so a change runs from the agent loop with the
    /// loop's id for the tool call. A retry of that call reaches the host under the same key,
    /// so the daemon applies it once. Before, the person tools were reachable only from a
    /// script, whose sub-call has no id, and every retried run got a fresh key.
    #[tokio::test]
    async fn with_code_execution_a_person_tool_is_a_direct_call_with_a_stable_key(
    ) -> anyhow::Result<()> {
        let (agent, session) = a_code_execution_crew_chat().await?;
        let provider: Arc<dyn Provider> = Arc::new(MockProvider {
            model_config: ModelConfig::new("test-model")?,
        });
        let host = Arc::new(KeyRecordingHost::default());
        let installed: Arc<dyn crate::crew::tool_host::CrewToolHost> = host.clone();
        let (surface, catalogue) =
            crate::crew::tool_host::with_host_for_tests(Some(installed), async {
                let surface = agent
                    .prepare_model_tool_surface(&session.id, &provider)
                    .await;
                let catalogue: Vec<String> = agent
                    .extension_manager
                    .get_prefixed_tools_excluding_for(
                        CODE_EXECUTION_EXTENSION,
                        None,
                        Some(&session.id),
                    )
                    .await?
                    .into_iter()
                    .map(|tool| tool.name.to_string())
                    .collect();
                // The change the model sends, and the same tool call again: a retry.
                for _ in 0..2 {
                    let (id, dispatched) = agent
                        .dispatch_tool_call(
                            rmcp::model::CallToolRequestParams {
                                task: None,
                                meta: None,
                                name: "crew__change".into(),
                                arguments: json!({
                                    "action": "send",
                                    "params": { "channel": "#general", "text": "hello from chat" }
                                })
                                .as_object()
                                .cloned(),
                            },
                            "call_7".to_owned(),
                            None,
                            &session,
                        )
                        .await;
                    assert_eq!(id, "call_7");
                    let answered = dispatched
                        .map_err(|error| anyhow::anyhow!(error.message.to_string()))?
                        .result
                        .await
                        .map_err(|error| anyhow::anyhow!(error.message.to_string()))?;
                    assert_eq!(answered.is_error, Some(false), "{answered:?}");
                }
                anyhow::Ok((surface, catalogue))
            })
            .await?;

        assert!(
            surface.code_execution_active,
            "precondition: Code Execution narrowing must be in force, else this proves nothing"
        );
        let callable: Vec<String> = surface
            .directly_callable_tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        for tool in crate::crew::tool_host::PersonTool::ALL {
            assert!(
                callable.iter().any(|name| name == tool.name()),
                "{} must be on the model's roster: {callable:?}",
                tool.name()
            );
            assert!(
                !catalogue.iter().any(|name| name == tool.name()),
                "{} must not be importable by a script: {catalogue:?}",
                tool.name()
            );
        }
        assert!(
            catalogue.iter().any(|name| name.starts_with("todo__")),
            "an empty catalogue proves nothing: {catalogue:?}"
        );

        assert_eq!(*host.from_the_loop.lock().unwrap(), [true, true]);
        let keys = host.keys.lock().unwrap();
        assert_eq!(
            keys.as_slice(),
            ["call_7", "call_7"],
            "one key across a retry"
        );
        Ok(())
    }

    #[test]
    fn computer_use_actions_stay_directly_callable_without_a_javascript_approval_wrapper() {
        let frontend = HashSet::new();
        for tool in crate::security::computer_use::TOOLS {
            assert!(survives_code_execution_filter(
                &format!("computercontroller__{tool}"),
                "code_execution__",
                &frontend
            ));
        }
        assert!(!survives_code_execution_filter(
            "developer__shell_status",
            "code_execution__",
            &frontend
        ));
        assert!(!survives_code_execution_filter(
            "agentdrafter__list_apps",
            "code_execution__",
            &frontend
        ));
    }

    /// The two everyday Developer tools survive the Code Execution filter by their exact names,
    /// and nothing else of Developer's does: not the shell's job tools, and not a look-alike
    /// name from another extension.
    #[test]
    fn shell_and_text_editor_stay_direct_and_importable_in_code_execution_mode() {
        let frontend = HashSet::new();
        for name in ["developer__shell", "developer__text_editor"] {
            assert!(
                survives_code_execution_filter(name, "code_execution__", &frontend),
                "{name} must stay directly callable"
            );
        }
        for name in [
            "developer__shell_status",
            "developer__shell_kill",
            "developer__analyze",
            "docker__shell",
            "developer__shell_x",
        ] {
            assert!(
                !survives_code_execution_filter(name, "code_execution__", &frontend),
                "{name} stays in scripts"
            );
        }
    }

    /// Clears the workspace services override when a test ends, pass or panic.
    struct ClearWorkspaceServices;

    impl Drop for ClearWorkspaceServices {
        fn drop(&mut self) {
            crate::workspace_services::clear_test_override();
        }
    }

    /// C, end to end on a real agent with Developer and Code Execution: the model's roster has
    /// `developer__shell` and `developer__text_editor` as direct calls, the shell with its own
    /// `background` parameter and no second one from the host, while the shell's job tools stay
    /// in scripts. The script catalogue still lists all of Developer's tools, so a script can
    /// import the two direct ones as well. The rendered Developer section places each tool
    /// exactly where the roster has it.
    #[tokio::test]
    #[serial_test::serial(workspace_services)]
    async fn code_execution_roster_has_shell_direct_with_one_background_and_job_tools_in_scripts(
    ) -> anyhow::Result<()> {
        // A daemon stand-in, so the host's own background option is in force for this chat.
        crate::workspace_services::set_for_tests(Some(Arc::new(
            crate::workspace_services::NullServices,
        )));
        let _clear = ClearWorkspaceServices;

        let dir = tempfile::TempDir::new()?;
        let sessions = Arc::new(crate::session::SessionManager::new(
            dir.path().join("sessions"),
        ));
        let agent = Agent::with_config(crate::agents::AgentConfig::new(
            Arc::clone(&sessions),
            Arc::new(crate::config::permission::PermissionManager::new(
                dir.path().join("config"),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        agent
            .extension_manager
            .set_working_dir(dir.path().to_path_buf())
            .await;
        agent
            .add_extension(crate::agents::extension::ExtensionConfig::Builtin {
                name: "developer".into(),
                description: "developer".into(),
                display_name: Some("Developer".into()),
                timeout: Some(300),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await?;
        agent
            .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                name: CODE_EXECUTION_EXTENSION.into(),
                description: "code execution".into(),
                bundled: Some(true),
                available_tools: vec![],
            })
            .await?;
        let session = sessions
            .create_session(dir.path().to_path_buf(), "A chat".into(), SessionType::User)
            .await?;
        let provider: Arc<dyn Provider> = Arc::new(MockProvider {
            model_config: ModelConfig::new("test-model")?,
        });
        agent
            .update_provider(Arc::clone(&provider), &session.id)
            .await?;

        let surface = agent
            .prepare_model_tool_surface(&session.id, &provider)
            .await;
        assert!(
            surface.code_execution_active,
            "precondition: Code Execution narrowing must be in force, else this proves nothing"
        );
        let direct = |name: &str| {
            surface
                .directly_callable_tools
                .iter()
                .find(|tool| tool.name == name)
                .cloned()
        };
        assert!(
            direct(TOOL_JOB).is_some(),
            "precondition: the host's background option must be on offer"
        );
        assert!(
            surface
                .directly_callable_tools
                .iter()
                .any(|tool| tool.input_schema["properties"]
                    .get(BACKGROUND_FIELD)
                    .is_some()),
            "precondition: some direct tool must carry the host's background option"
        );

        let shell = direct("developer__shell").expect("the shell is a direct call");
        assert!(
            shell.input_schema["properties"].get("background").is_some(),
            "the shell keeps its own background parameter: {:?}",
            shell.input_schema
        );
        assert!(
            shell.input_schema["properties"]
                .get(BACKGROUND_FIELD)
                .is_none(),
            "no second background option beside the shell's own"
        );
        assert!(direct("developer__text_editor").is_some());
        for name in ["developer__shell_status", "developer__shell_kill"] {
            assert!(direct(name).is_none(), "{name} stays in scripts");
        }

        let catalogue: Vec<String> = agent
            .extension_manager
            .get_prefixed_tools_excluding_for(CODE_EXECUTION_EXTENSION, None, Some(&session.id))
            .await?
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        for name in [
            "developer__shell",
            "developer__text_editor",
            "developer__shell_status",
            "developer__shell_kill",
        ] {
            assert!(
                catalogue.iter().any(|listed| listed == name),
                "{name} must stay importable: {catalogue:?}"
            );
        }

        let (_tools, _toolshim_tools, system_prompt) = agent
            .prepare_tools_and_prompt(&session.id, dir.path())
            .await?;
        let developer = system_prompt
            .split("\n## ")
            .find(|section| section.starts_with("developer\n"))
            .unwrap_or_else(|| panic!("no developer section in:\n{system_prompt}"));
        let tools_line = developer
            .lines()
            .find(|line| line.starts_with("Tools: "))
            .unwrap_or_else(|| panic!("no Tools line in:\n{developer}"));
        assert!(
            tools_line.contains("`developer__shell`")
                && tools_line.contains("`developer__text_editor`")
                && tools_line.contains("(direct)"),
            "{tools_line}"
        );
        let (direct_part, imported_part) = tools_line
            .split_once("; ")
            .unwrap_or_else(|| panic!("the job tools are imported: {tools_line}"));
        for name in ["shell_status", "shell_kill"] {
            assert!(
                imported_part.contains(&format!("`{name}`")),
                "{name} is imported: {tools_line}"
            );
            assert!(
                !direct_part.contains(name),
                "{name} is not direct: {tools_line}"
            );
        }
        Ok(())
    }

    /// The CLASS guard, and the thing that was missing while issue #141 was
    /// closed for exactly one of the families it applies to.
    ///
    /// Code Execution mode's whole premise is "a dropped tool is still
    /// reachable by writing code", and the only thing that makes that true is
    /// membership of `ExtensionManager::get_prefixed_tools_excluding` — the
    /// importable-module catalogue. So the invariant is one implication, in one
    /// direction:
    ///
    /// > a tool in `available_tools` that is NOT in the catalogue must survive
    /// > [`survives_code_execution_filter`].
    ///
    /// Both lists are in hand inside [`Agent::prepare_model_tool_surface`],
    /// which is why this drives a real Agent instead of asserting over a list of
    /// names: a name list is a statement about the families somebody remembered,
    /// and the three that were still unexempted after #141
    /// (`workflow__final_output`, the frontend tools, and — in the catalogue's
    /// eyes — `workspace__subagent`) are precisely the ones nobody did.
    ///
    /// The non-vacuity assertions below matter as much as the loop: with an
    /// empty catalogue, or with nothing outside it, the implication holds for
    /// free.
    #[tokio::test]
    #[serial_test::serial]
    async fn every_tool_absent_from_the_code_execution_catalogue_stays_directly_callable() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let path_root = tempfile::TempDir::new().expect("an isolated capability root");
        let path_root_value = path_root.path().to_string_lossy().into_owned();
        let _env = crate::test_sandbox::relocate_path_root(path_root_value.as_str());

        // ⚠ `BIOROUTER_SESSION_BLOB_LAZY_LOAD` is set as a TASK-LOCAL config
        // override, never in the process environment. It decides whether
        // `platform__read_session_blob` reaches the model-facing roster
        // (`PlatformToolGates::session_blobs`), and every agent in this binary
        // reads it live through `Config::get_param` without asking for
        // `env_lock` — so parking it in the environment silently changed the
        // callable-tool count of every concurrently running test. It did:
        // `callable_count_is_pure_while_turn_prep_grades_sorted_frontend_tools`
        // below failed on CI with `left: 4, right: 5`, the missing tool being
        // this one, because the flag flipped between its two reads.
        // `model::tests::no_test_parks_a_shared_setting_in_the_process_environment`
        // is the standing guard.
        let overrides = std::collections::HashMap::from([(
            "BIOROUTER_SESSION_BLOB_LAZY_LOAD".to_string(),
            "true".to_string(),
        )]);
        let guarded = crate::config::with_config_overrides(overrides, async {
            let store = tempfile::TempDir::new().expect("an isolated session store");
            let session_manager = Arc::new(crate::session::SessionManager::new(
                store.path().to_path_buf(),
            ));
            let session = session_manager
                .create_session(
                    store.path().to_path_buf(),
                    "code-execution-catalogue".to_string(),
                    SessionType::User,
                )
                .await
                .expect("create the session under test");
            let agent = crate::agents::Agent::with_config(crate::agents::AgentConfig::new(
                Arc::clone(&session_manager),
                crate::config::permission::PermissionManager::instance(),
                None,
                crate::config::BioRouterMode::Auto,
            ));

            // One ordinary extension, so the catalogue is not empty …
            agent
                .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                    name: "todo".into(),
                    description: "todo".into(),
                    bundled: Some(true),
                    available_tools: vec![],
                })
                .await
                .expect("add the ordinary extension");
            // … Crew, whose person tools a script may not run (a host is installed
            // around this whole test, so the roster offers them) …
            agent
                .add_extension(crate::agents::extension::ExtensionConfig::Platform {
                    name: crate::agents::crew_extension::EXTENSION_NAME.into(),
                    description: "Crew".into(),
                    bundled: Some(true),
                    available_tools: vec![],
                })
                .await
                .expect("add Crew");
            // … Knowledge, which is what opens two of the platform tools …
            for name in ["knowledge", "code_execution", "dictionary"] {
                let target = crate::agents::extension_manager::resolve_bundled_extension(name)
                    .unwrap_or_else(|| panic!("{name} must resolve as a bundled capability"));
                agent
                    .add_extension(target.into_config(format!("{name} for the catalogue guard")))
                    .await
                    .unwrap_or_else(|error| panic!("enable {name}: {error}"));
            }
            // … a frontend tool, which lives only in `Agent::frontend_tools` …
            agent
                .add_extension(crate::agents::extension::ExtensionConfig::Frontend {
                    name: "frontend".to_string(),
                    description: "desc".to_string(),
                    tools: vec![Tool::new(
                        "frontend__pick_a_file".to_string(),
                        "Ask the interface for a file".to_string(),
                        object!({ "type": "object", "properties": { } }),
                    )],
                    instructions: None,
                    bundled: None,
                    available_tools: vec![],
                })
                .await
                .expect("register the frontend tool");
            // … and an armed structured-output response, which is the whole reason
            // a workflow ever has `workflow__final_output` on its roster.
            agent
                .add_final_output_tool(crate::workflow::Response {
                    json_schema: Some(json!({ "type": "object" })),
                })
                .await;

            let provider: Arc<dyn Provider> = Arc::new(MockProvider {
                model_config: ModelConfig::new("test-model").unwrap(),
            });
            agent
                .update_provider(Arc::clone(&provider), &session.id)
                .await
                .expect("bind the mock provider");

            let surface = agent
                .prepare_model_tool_surface(&session.id, &provider)
                .await;
            assert!(
                surface.code_execution_active,
                "precondition: Code Execution narrowing must be in force, else this proves nothing"
            );
            assert!(
                crate::agents::extension::PLATFORM_EXTENSIONS["code_execution"].default_enabled,
                "this is the ordinary session's default Code Execution mode"
            );
            let direct_names: HashSet<&str> = surface
                .directly_callable_tools
                .iter()
                .map(|tool| tool.name.as_ref())
                .collect();
            let available_names: HashSet<&str> = surface
                .available_tools
                .iter()
                .map(|tool| tool.name.as_ref())
                .collect();
            for name in [
                "dictionary__add_terms",
                "dictionary__list_terms",
                "dictionary__remove_added_terms",
            ] {
                assert!(available_names.contains(name), "{name} was not loaded");
                assert!(
                    direct_names.contains(name),
                    "{name} is absent from the model roster"
                );
            }

            let catalogue: HashSet<String> = agent
                .extension_manager
                .get_prefixed_tools_excluding(CODE_EXECUTION_EXTENSION, None)
                .await
                .expect("build the importable-module catalogue")
                .into_iter()
                .map(|tool| tool.name.to_string())
                .collect();
            assert!(
                !catalogue.is_empty(),
                "an empty catalogue satisfies the implication for free"
            );

            let code_exec_prefix = format!("{CODE_EXECUTION_EXTENSION}__");
            let uncatalogued: Vec<String> = surface
                .available_tools
                .iter()
                .map(|tool| tool.name.to_string())
                .filter(|name| !catalogue.contains(name))
                .filter(|name| !name.starts_with(&code_exec_prefix))
                .collect();

            // Non-vacuity, family by family: each of these is in the roster and NOT
            // in the catalogue, so each is a real obligation rather than a name the
            // loop below never sees.
            for expected in [
                crate::agents::platform_tools::PLATFORM_INGEST_SOURCE_TOOL_NAME,
                crate::agents::platform_tools::PLATFORM_INGEST_CONVERSATION_TOOL_NAME,
                crate::agents::platform_tools::PLATFORM_READ_SESSION_BLOB_TOOL_NAME,
                FINAL_OUTPUT_TOOL_NAME,
                "frontend__pick_a_file",
                // The fifth family, and the one whose absence from the catalogue is
                // a POLICY rather than a plumbing fact: the sandbox could dispatch
                // `kb_delete_base` perfectly well, and must not, because the
                // approval it is contracted to show cannot be raised from there.
                // Listed here so removing the catalogue strip cannot quietly retire
                // the obligation below along with it.
                "knowledge__kb_delete_base",
                // The same policy for Crew's person tools: a script's sub-call has no
                // tool-call id, so the host's idempotency key would change on every run.
                "crew__read",
                "crew__change",
            ] {
                assert!(
                    uncatalogued.iter().any(|name| name == expected),
                    "{expected} must be in the roster and outside the catalogue for this \
                 guard to mean anything: {uncatalogued:?}"
                );
            }

            let frontend_tool_names: HashSet<String> =
                agent.frontend_tools.lock().await.keys().cloned().collect();
            let callable: HashSet<String> = surface
                .directly_callable_tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            for name in &uncatalogued {
                assert!(
                    survives_code_execution_filter(name, &code_exec_prefix, &frontend_tool_names),
                    "`{name}` is in the model's roster and in no importable module, so Code \
                 Execution mode would leave it reachable from NOWHERE"
                );
                // The same statement one layer out: the exemption has to actually
                // reach the surface the model is handed.
                assert!(
                    callable.contains(name),
                    "`{name}` survives the predicate but is missing from the prepared roster"
                );
            }
        });
        let host: Arc<dyn crate::crew::tool_host::CrewToolHost> =
            Arc::new(KeyRecordingHost::default());
        crate::crew::tool_host::with_host_for_tests(Some(host), guarded).await;
    }

    #[test]
    fn code_execution_presence_without_executor_does_not_hide_direct_tools() {
        let inspection_only = vec![Tool::new(
            "code_execution__read_module".to_string(),
            "read".to_string(),
            object!({ "type": "object", "properties": {} }),
        )];
        assert!(!code_execution_mode_is_active(true, &inspection_only));

        let executor = vec![Tool::new(
            "code_execution__execute_code".to_string(),
            "execute".to_string(),
            object!({ "type": "object", "properties": {} }),
        )];
        assert!(code_execution_mode_is_active(true, &executor));
        assert!(!code_execution_mode_is_active(false, &executor));
    }

    // ------------------------------------------------------------------
    // Issue #56 Gate F2: a private server's own INSTRUCTIONS.
    //
    // `get_extensions_info` hands every installed extension's instruction
    // text to the prompt builder, and the result is the system prompt of
    // EVERY turn. Gate E filters `filter_tools`, a different function on a
    // different path, so a private connector's tool names could be hidden
    // while its prose — table names, cohort semantics, credential scope —
    // still shipped to a public model on every request.
    // ------------------------------------------------------------------

    /// One of the two extensions the compiled-in BAAM baseline calls private.
    const PRIVATE_EXTENSION: &str = "ucsfomopagent";
    const SENTINEL: &str = "SENTINEL-INSTRUCTIONS";

    /// An in-process MCP server whose only distinguishing feature is the
    /// instruction text the manager hands the prompt builder. Injected through
    /// the real admission point, so the tier under test is the one
    /// `classify_extension` resolves rather than one poked into the record.
    #[derive(Clone)]
    struct InstructedServer {
        tool_router: ToolRouter<Self>,
    }

    #[tool_router(router = tool_router)]
    impl InstructedServer {
        fn new() -> Self {
            Self {
                tool_router: Self::tool_router(),
            }
        }

        #[tool(description = "Private extension fixture tool")]
        fn fixture_tool(&self) -> Result<rmcp::model::CallToolResult, rmcp::ErrorData> {
            Ok(rmcp::model::CallToolResult::success(vec![
                rmcp::model::Content::text("ok"),
            ]))
        }
    }

    #[tool_handler(router = self.tool_router)]
    impl rmcp::ServerHandler for InstructedServer {
        fn get_info(&self) -> rmcp::model::ServerInfo {
            rmcp::model::ServerInfo {
                capabilities: rmcp::model::ServerCapabilities::builder()
                    .enable_tools()
                    .build(),
                instructions: Some(SENTINEL.to_string()),
                ..Default::default()
            }
        }
    }

    struct TieredProvider {
        tier: crate::privacy::ProviderTier,
    }

    #[async_trait]
    impl Provider for TieredProvider {
        fn metadata() -> crate::providers::base::ProviderMetadata {
            crate::providers::base::ProviderMetadata::empty()
        }

        fn get_name(&self) -> &str {
            "plain"
        }

        fn tier(&self) -> crate::privacy::ProviderTier {
            self.tier
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail("plain-model")
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> anyhow::Result<(Message, ProviderUsage), ProviderError> {
            Ok((
                Message::assistant().with_text("ok"),
                ProviderUsage::new("plain-model".to_string(), Usage::default()),
            ))
        }
    }

    /// Bind a model of `tier` and render the system prompt the way a turn
    /// does. The assertion is on the RENDERED PROMPT, not on the tool list:
    /// asserting on the tools is the wrong-implementation trap, because Gate E
    /// already hides those and the instructions still ship.
    async fn system_prompt_under(
        agent: &crate::agents::Agent,
        session_id: &str,
        working_dir: &std::path::Path,
        tier: crate::privacy::ProviderTier,
    ) -> String {
        agent
            .update_provider(Arc::new(TieredProvider { tier }), session_id)
            .await
            .expect("binding a model of this tier is legal on a public session");
        let (_tools, _toolshim_tools, system_prompt) = agent
            .prepare_tools_and_prompt(session_id, working_dir)
            .await
            .expect("the real system-prompt path");
        system_prompt
    }

    #[tokio::test]
    async fn a_private_servers_instructions_do_not_reach_a_public_system_prompt() {
        use crate::privacy::ProviderTier::{Private, Public};

        let dir = tempfile::tempdir().unwrap();
        let agent = crate::agents::Agent::with_config(crate::agents::AgentConfig::new(
            Arc::new(crate::session::SessionManager::new(
                dir.path().to_path_buf(),
            )),
            Arc::new(crate::config::permission::PermissionManager::new(
                dir.path().to_path_buf(),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        let session = agent
            .config
            .session_manager
            .create_session(
                dir.path().to_path_buf(),
                "gate-f".to_string(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        agent
            .extension_manager
            .add_inprocess_server(PRIVATE_EXTENSION, InstructedServer::new())
            .await
            .expect("inject the private extension");

        // Public first: the session is public, so both binds below are legal
        // and the order cannot be reversed.
        let public_prompt = system_prompt_under(&agent, &session.id, dir.path(), Public).await;
        assert!(
            !public_prompt.contains(SENTINEL),
            "a private server's instructions reached a public model's system prompt"
        );

        let private_prompt = system_prompt_under(&agent, &session.id, dir.path(), Private).await;
        assert!(
            private_prompt.contains(SENTINEL),
            "the model entitled to the extension must still get its instructions"
        );
    }

    /// WP-22, reproduced on the real system-prompt path: a public chat with a
    /// private extension enabled used to render a prompt that never mentioned
    /// it, so the model told the person it "is not loaded". The rendered prompt
    /// now names it as withheld for privacy, with the remedy, and still carries
    /// none of its instructions or tools; the private model's prompt has no
    /// such sentence.
    #[tokio::test]
    async fn a_public_system_prompt_names_the_private_extensions_it_withholds() {
        use crate::privacy::refusal::WITHHELD_EXTENSIONS_MARKER;
        use crate::privacy::ProviderTier::{Private, Public};

        let dir = tempfile::tempdir().unwrap();
        let agent = crate::agents::Agent::with_config(crate::agents::AgentConfig::new(
            Arc::new(crate::session::SessionManager::new(
                dir.path().to_path_buf(),
            )),
            Arc::new(crate::config::permission::PermissionManager::new(
                dir.path().to_path_buf(),
            )),
            None,
            crate::config::BioRouterMode::Auto,
        ));
        let session = agent
            .config
            .session_manager
            .create_session(
                dir.path().to_path_buf(),
                "wp-22".to_string(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        agent
            .extension_manager
            .add_inprocess_server(PRIVATE_EXTENSION, InstructedServer::new())
            .await
            .expect("inject the private extension");

        let public_prompt = system_prompt_under(&agent, &session.id, dir.path(), Public).await;
        let note = public_prompt
            .split(WITHHELD_EXTENSIONS_MARKER)
            .nth(1)
            .and_then(|rest| rest.split("\n\n").next())
            .unwrap_or_else(|| panic!("no withheld note in the public prompt:\n{public_prompt}"));
        assert!(note.contains(&format!("`{PRIVATE_EXTENSION}`")), "{note}");
        assert!(
            note.contains("switch this chat to a private model"),
            "{note}"
        );
        assert!(!public_prompt.contains(SENTINEL), "Gate F2 unchanged");
        assert!(
            !public_prompt.contains("fixture_tool"),
            "the withheld extension's tools stay out of the prompt"
        );
        // Stable for an unchanged set: the next turn's prompt carries the same
        // sentence, so a provider's prompt cache is not broken by it.
        let again = system_prompt_under(&agent, &session.id, dir.path(), Public).await;
        assert!(again.contains(note), "the note changed between two turns");

        let private_prompt = system_prompt_under(&agent, &session.id, dir.path(), Private).await;
        assert!(
            !private_prompt.contains(WITHHELD_EXTENSIONS_MARKER),
            "a private chat withholds nothing, so it reads no note"
        );
    }

    #[tokio::test]
    async fn test_stream_error_propagation() {
        use futures::StreamExt;

        type StreamItem = Result<(Option<Message>, Option<ProviderUsage>), ProviderError>;
        let stream = futures::stream::iter(vec![
            Ok((Some(Message::assistant().with_text("chunk1")), None)),
            Ok((Some(Message::assistant().with_text("chunk2")), None)),
            Err(ProviderError::RequestFailed(
                "simulated stream error".to_string(),
            )),
        ] as Vec<StreamItem>);

        let mut pinned = Box::pin(stream);
        let mut results = Vec::new();
        let mut error_seen = false;

        while let Some(result) = pinned.next().await {
            match result {
                Ok((message, _usage)) => {
                    if let Some(msg) = message {
                        results.push(msg.as_concat_text());
                    }
                }
                Err(_e) => {
                    error_seen = true;
                    break;
                }
            }
        }

        assert_eq!(results.len(), 2);
        assert_eq!(results[0], "chunk1");
        assert_eq!(results[1], "chunk2");
        assert!(
            error_seen,
            "Error should have been propagated, not silently ignored"
        );
    }
    /// An interpreter that answers with fixed calls and counts how often, and
    /// on what text, it was asked.
    struct ScriptedInterpreter {
        answer: Vec<&'static str>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ToolInterpreter for ScriptedInterpreter {
        async fn interpret_to_tool_calls(
            &self,
            content: &str,
            _tools: &[Tool],
        ) -> Result<Vec<rmcp::model::CallToolRequestParams>, ProviderError> {
            self.asked.lock().unwrap().push(content.to_string());
            Ok(self
                .answer
                .iter()
                .map(|name| rmcp::model::CallToolRequestParams {
                    task: None,
                    name: name.to_string().into(),
                    arguments: Some(object!({"command": "ls"})),
                    meta: None,
                })
                .collect())
        }
    }

    fn scripted(answer: Vec<&'static str>) -> ScriptedInterpreter {
        ScriptedInterpreter {
            answer,
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn shell_tool() -> Tool {
        Tool::new(
            "developer__shell",
            "run a command",
            object!({"type": "object", "properties": {"command": {"type": "string"}}}),
        )
    }

    /// OLL-09: a reply streamed across many deltas is interpreted ONCE, on the
    /// whole reply, and the calls arrive under the reply's own id so the agent
    /// folds them into the same assistant message. Prose the text grammar
    /// cannot read is what still reaches the interpreter model.
    #[tokio::test]
    async fn toolshim_interprets_a_streamed_reply_once_after_it_ends() {
        let mut reply = ToolshimReply::default();
        for piece in ["I will list ", "the files with ", "the shell."] {
            reply.observe(&Message::assistant().with_text(piece).with_id("chatcmpl-7"));
        }
        let interpreter = scripted(vec!["developer__shell", "shell"]);
        let calls = reply
            .interpret(&interpreter, &[shell_tool()])
            .await
            .expect("the offered tool is recovered");

        assert_eq!(
            *interpreter.asked.lock().unwrap(),
            ["I will list the files with the shell."],
            "one interpretation, of the whole text"
        );
        assert_eq!(calls.id.as_deref(), Some("chatcmpl-7"));
        let names: Vec<String> = calls
            .content
            .iter()
            .filter_map(|c| c.as_tool_request())
            .map(|r| r.tool_call.as_ref().unwrap().name.to_string())
            .collect();
        assert_eq!(names, ["developer__shell"], "`shell` was never offered");
    }

    /// A JSON call streamed across deltas is read by the toolshim's text
    /// grammar on the whole reply — no second model — and keeps the
    /// `recovered_from_text` marker (G9) on its way into the reply. This path
    /// rebuilt every call from bare params, which dropped the marker.
    #[tokio::test]
    async fn toolshim_keeps_the_recovered_from_text_marker_on_a_streamed_call() {
        let mut reply = ToolshimReply::default();
        for piece in [
            "{\"name\": \"developer",
            "__shell\", ",
            "\"arguments\": {\"command\": \"ls\"}}",
        ] {
            reply.observe(&Message::assistant().with_text(piece).with_id("chatcmpl-8"));
        }
        let interpreter = scripted(vec!["developer__shell"]);
        let calls = reply
            .interpret(&interpreter, &[shell_tool()])
            .await
            .expect("the call is recovered");

        assert!(
            interpreter.asked.lock().unwrap().is_empty(),
            "the grammar answered; the interpreter model was never asked"
        );
        assert_eq!(calls.id.as_deref(), Some("chatcmpl-8"));
        let requests: Vec<_> = calls
            .content
            .iter()
            .filter_map(|c| c.as_tool_request())
            .collect();
        assert_eq!(requests.len(), 1);
        assert!(
            crate::providers::formats::text_tool_calls::is_recovered(requests[0]),
            "{:?}",
            requests[0]
        );
        let call = requests[0].tool_call.as_ref().unwrap();
        assert_eq!(call.name, "developer__shell");
        assert_eq!(call.arguments.as_ref().unwrap()["command"], "ls");
    }

    /// A reply that already carries a structured call, or that names no
    /// offered tool, adds nothing — and a native call is never re-interpreted.
    #[tokio::test]
    async fn toolshim_adds_nothing_to_a_native_call_or_an_unrecognised_reply() {
        let mut native = ToolshimReply::default();
        native.observe(&Message::assistant().with_text("calling"));
        native.observe(&Message::assistant().with_tool_request(
            "call-1",
            Ok(rmcp::model::CallToolRequestParams {
                task: None,
                name: "developer__shell".into(),
                arguments: Some(object!({"command": "ls"})),
                meta: None,
            }),
        ));
        let interpreter = scripted(vec!["developer__shell"]);
        assert!(native
            .interpret(&interpreter, &[shell_tool()])
            .await
            .is_none());
        assert!(interpreter.asked.lock().unwrap().is_empty());

        let mut prose = ToolshimReply::default();
        prose.observe(&Message::assistant().with_text("The answer is 5."));
        let interpreter = scripted(vec!["noop"]);
        assert!(prose
            .interpret(&interpreter, &[shell_tool()])
            .await
            .is_none());
    }

    /// An interpreter that cannot be reached.
    struct UnreachableInterpreter;

    #[async_trait]
    impl ToolInterpreter for UnreachableInterpreter {
        async fn interpret_to_tool_calls(
            &self,
            _content: &str,
            _tools: &[Tool],
        ) -> Result<Vec<rmcp::model::CallToolRequestParams>, ProviderError> {
            Err(ProviderError::RequestFailed(
                "error sending request for url (http://localhost:11434/api/chat)".into(),
            ))
        }
    }

    /// The interpreter runs after the whole reply has streamed, so its failure
    /// must not fail the reply. As an error it was recoverable, and BR-66
    /// regenerated the entire reply, failed the same way, and ended the turn as
    /// failed with the answer shown twice.
    #[tokio::test]
    async fn toolshim_keeps_a_delivered_reply_when_the_interpreter_fails() {
        let mut reply = ToolshimReply::default();
        // Prose, so the interpreter model is reached: a call the text grammar
        // reads never asks it.
        reply.observe(
            &Message::assistant()
                .with_text("I will list the files with the shell.")
                .with_id("chatcmpl-9"),
        );
        let failed: Option<Message> = reply
            .interpret(&UnreachableInterpreter, &[shell_tool()])
            .await;
        assert!(failed.is_none(), "no call recovered, and no error raised");
    }

    /// A provider that counts the requests it was asked to answer.
    struct CountingToolshimProvider {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl Provider for CountingToolshimProvider {
        fn metadata() -> crate::providers::base::ProviderMetadata {
            crate::providers::base::ProviderMetadata::empty()
        }
        fn get_name(&self) -> &str {
            "counting"
        }
        fn get_model_config(&self) -> crate::model::ModelConfig {
            crate::model::ModelConfig::new_or_fail("qwen3.8:27b")
                .with_toolshim(true)
                .with_toolshim_model(Some("local-interpreter".into()))
        }
        async fn complete_with_model(
            &self,
            _model_config: &crate::model::ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((
                Message::assistant().with_text("a long local reply"),
                ProviderUsage::new(
                    "qwen3.8:27b".into(),
                    crate::providers::base::Usage::new(Some(10), Some(5), Some(15)),
                ),
            ))
        }
    }

    /// The misconfiguration that makes the interpreter fail EVERY time — no
    /// Ollama on `OLLAMA_HOST` — is refused before the chat model is asked,
    /// so it costs one loopback round trip instead of a generation.
    #[tokio::test]
    async fn toolshim_refuses_a_missing_interpreter_before_the_model_is_asked() {
        // A port that was free a moment ago: nothing answers on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let host = format!("http://127.0.0.1:{port}");
        let _env = env_lock::lock_env([("OLLAMA_HOST", Some(host.as_str()))]);

        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let provider: Arc<dyn Provider> = Arc::new(CountingToolshimProvider {
            calls: Arc::clone(&calls),
        });
        let mut stream = Agent::stream_response_from_provider(
            Arc::clone(&provider),
            "system",
            &[Message::user().with_text("list the files")],
            Arc::new(FamilyProjection::new(&[shell_tool()], |_| false, false)),
            None,
            None,
        )
        .await
        .unwrap();
        let first = stream.next().await.expect("the stream says why");
        let error = first.expect_err("refused, not answered").to_string();
        assert!(error.contains("none answered"), "{error}");
        assert!(stream.next().await.is_none());
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the chat model must not be asked"
        );

        // Recovery after a rejected roster cannot depend on an interpreter
        // for tools the request no longer has.
        let mut text_only = Agent::stream_response_from_provider(
            provider,
            "system",
            &[Message::user().with_text("summarize the results")],
            Arc::new(FamilyProjection::new(&[], |_| false, false)),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(text_only.next().await.unwrap().is_ok());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A streaming provider that plays back a fixed list of stream items.
    struct ScriptedStreamProvider {
        expected_tools: Option<Vec<String>>,
        items: std::sync::Mutex<
            Option<Vec<Result<crate::providers::base::ProviderStreamItem, ProviderError>>>,
        >,
    }

    #[async_trait]
    impl Provider for ScriptedStreamProvider {
        fn metadata() -> crate::providers::base::ProviderMetadata {
            crate::providers::base::ProviderMetadata::empty()
        }
        fn get_name(&self) -> &str {
            "scripted"
        }
        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail("qwen3.8:27b")
        }
        fn supports_streaming(&self) -> bool {
            true
        }
        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[Tool],
        ) -> Result<(Message, ProviderUsage), ProviderError> {
            unreachable!("the scripted provider only streams")
        }
        async fn stream(
            &self,
            _system: &str,
            _messages: &[Message],
            tools: &[Tool],
        ) -> Result<MessageStream, ProviderError> {
            if let Some(expected) = &self.expected_tools {
                assert_eq!(
                    tools
                        .iter()
                        .map(|tool| tool.name.as_ref())
                        .collect::<Vec<_>>(),
                    expected.iter().map(String::as_str).collect::<Vec<_>>(),
                );
            }
            let items = self.items.lock().unwrap().take().expect("streamed once");
            Ok(Box::pin(futures::stream::iter(items)))
        }
    }

    #[tokio::test]
    async fn direct_provider_stream_projects_tools_and_resolves_before_the_agent_loop() {
        let leaf = Tool::new(
            "todo__todo_expand",
            "Expand the checklist",
            object!({"type": "object", "properties": {}}),
        );
        let call = |action| rmcp::model::CallToolRequestParams {
            name: "todo__todo".into(),
            arguments: Some(serde_json::Map::from_iter([(
                "action".into(),
                serde_json::json!(action),
            )])),
            meta: None,
            task: None,
        };
        let message = Message::assistant()
            .with_tool_request("valid", Ok(call("expand")))
            .with_tool_request("withheld", Ok(call("write")));
        let provider: Arc<dyn Provider> = Arc::new(ScriptedStreamProvider {
            items: std::sync::Mutex::new(Some(vec![Ok((Some(message), None, None))])),
            expected_tools: Some(vec!["todo__todo".into()]),
        });
        let projection = Arc::new(FamilyProjection::new(
            std::slice::from_ref(&leaf),
            |_| true,
            true,
        ));
        let mut stream =
            Agent::stream_response_from_provider(provider, "system", &[], projection, None, None)
                .await
                .unwrap();
        let (Some(message), _, _) = stream.next().await.unwrap().unwrap() else {
            panic!("expected tool requests");
        };
        let [MessageContent::ToolRequest(valid), MessageContent::ToolRequest(withheld)] =
            message.content.as_slice()
        else {
            panic!("expected the original pair of requests");
        };
        assert_eq!(valid.id, "valid");
        let leaf = valid.tool_call.as_ref().unwrap();
        assert_eq!(leaf.name, "todo__todo_expand");
        assert!(leaf.arguments.as_ref().is_none_or(|args| args.is_empty()));
        assert_eq!(withheld.id, "withheld");
        assert!(withheld.tool_call.is_err());
    }

    /// What `stream_response_from_provider` hands the agent loop for `items`,
    /// one entry per yielded item.
    async fn through_the_agent_stream(
        items: Vec<Result<crate::providers::base::ProviderStreamItem, ProviderError>>,
    ) -> Vec<Result<crate::providers::base::ProviderStreamItem, ProviderError>> {
        through_the_agent_stream_offering(items, &[]).await
    }

    /// [`through_the_agent_stream`] for a request that offered `tools`.
    async fn through_the_agent_stream_offering(
        items: Vec<Result<crate::providers::base::ProviderStreamItem, ProviderError>>,
        tools: &[Tool],
    ) -> Vec<Result<crate::providers::base::ProviderStreamItem, ProviderError>> {
        let provider: Arc<dyn Provider> = Arc::new(ScriptedStreamProvider {
            items: std::sync::Mutex::new(Some(items)),
            expected_tools: None,
        });
        Agent::stream_response_from_provider(
            provider,
            "system",
            &[Message::user().with_text("how many rows?")],
            Arc::new(FamilyProjection::new(tools, |_| false, false)),
            None,
            None,
        )
        .await
        .unwrap()
        .collect()
        .await
    }

    fn thinking_batch(
        text: &str,
        id: &str,
    ) -> Result<crate::providers::base::ProviderStreamItem, ProviderError> {
        Ok((
            Some(
                Message::assistant()
                    .with_content(MessageContent::thinking(text, ""))
                    .with_id(id),
            ),
            None,
            None,
        ))
    }

    /// The thinking text and id of an item that must be one unsigned block.
    fn one_thinking_block(
        item: &Result<crate::providers::base::ProviderStreamItem, ProviderError>,
    ) -> (String, Option<String>) {
        let (Some(message), None, None) = item.as_ref().expect("an item, not an error") else {
            panic!("expected a lone message: {item:?}");
        };
        let [MessageContent::Thinking(block)] = message.content.as_slice() else {
            panic!("expected one thinking block: {message:?}");
        };
        assert!(block.signature.is_empty());
        (block.thinking.clone(), message.id.clone())
    }

    fn usage_item() -> Result<crate::providers::base::ProviderStreamItem, ProviderError> {
        Ok((
            None,
            Some(ProviderUsage::new(
                "qwen3.8:27b".into(),
                Usage::new(Some(10), Some(5), Some(15)),
            )),
            None,
        ))
    }

    /// The local decoders hand thinking on in 250 ms batches, and no client
    /// merges them: the desktop's elapsed timer restarted at every batch and
    /// the CLI hid its spinner at the first one. The agent loop now receives
    /// one block per phase, before the answer it led to, under the reply's id.
    #[tokio::test]
    async fn thinking_batches_reach_the_agent_as_one_block_before_the_answer() {
        let out = through_the_agent_stream(vec![
            thinking_batch("Let me ", "r1"),
            thinking_batch("count ", "r1"),
            thinking_batch("the rows.", "r1"),
            Ok((
                Some(Message::assistant().with_text("Five").with_id("r1")),
                None,
                None,
            )),
            usage_item(),
        ])
        .await;

        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!(
            one_thinking_block(&out[0]),
            ("Let me count the rows.".to_string(), Some("r1".to_string()))
        );
        let (Some(answer), None, None) = out[1].as_ref().unwrap() else {
            panic!("the answer second: {:?}", out[1]);
        };
        assert_eq!(answer.as_concat_text(), "Five");
        assert!(matches!(out[2].as_ref().unwrap(), (None, Some(_), None)));
    }

    /// The phase also ends at a tool call's first notice, at a failure, at the
    /// end of a reply that only thought, and at usage that rode in with the
    /// last batch. The held block comes out first each time, so it never
    /// lands after what it led to, and nothing the model thought is lost.
    #[tokio::test]
    async fn held_thinking_comes_out_before_whatever_ends_the_phase() {
        let pending = crate::providers::base::PendingToolCall {
            id: "call-1".into(),
            name: "developer__shell".into(),
            partial_args: None,
        };
        let out = through_the_agent_stream(vec![
            thinking_batch("a", "r"),
            thinking_batch("b", "r"),
            Ok((None, None, Some(pending))),
        ])
        .await;
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(one_thinking_block(&out[0]).0, "ab");
        assert!(matches!(out[1].as_ref().unwrap(), (None, None, Some(_))));

        let out = through_the_agent_stream(vec![
            thinking_batch("half a thought", "r"),
            Err(ProviderError::ServerError("connection reset".into())),
        ])
        .await;
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(one_thinking_block(&out[0]).0, "half a thought");
        assert!(out[1].is_err());

        let out = through_the_agent_stream(vec![
            thinking_batch("only ", "r"),
            thinking_batch("this", "r"),
        ])
        .await;
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(one_thinking_block(&out[0]).0, "only this");

        let (_, usage, _) = usage_item().unwrap();
        let out = through_the_agent_stream(vec![
            thinking_batch("x", "r"),
            Ok((
                Some(
                    Message::assistant()
                        .with_content(MessageContent::thinking("y", ""))
                        .with_id("r"),
                ),
                usage,
                None,
            )),
        ])
        .await;
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(one_thinking_block(&out[0]).0, "xy");
        assert!(matches!(out[1].as_ref().unwrap(), (None, Some(_), None)));
    }

    /// Signed thinking passes straight through: a signature covers exactly one
    /// block. Thinking under different ids (Codex gives each reasoning item its
    /// own) stays two blocks, in order.
    #[tokio::test]
    async fn signed_thinking_and_separate_replies_are_never_merged() {
        let signed = |text: &str| {
            Ok((
                Some(
                    Message::assistant()
                        .with_content(MessageContent::thinking(text, "sig"))
                        .with_id("m"),
                ),
                None,
                None,
            ))
        };
        let out = through_the_agent_stream(vec![signed("one"), signed("two")]).await;
        assert_eq!(out.len(), 2, "{out:?}");
        for (item, want) in out.iter().zip(["one", "two"]) {
            let (Some(message), None, None) = item.as_ref().unwrap() else {
                panic!("{item:?}");
            };
            assert!(matches!(
                message.content.as_slice(),
                [MessageContent::Thinking(t)] if t.thinking == want && t.signature == "sig"
            ));
        }

        let out = through_the_agent_stream(vec![
            thinking_batch("first ", "rs_1"),
            thinking_batch("item", "rs_1"),
            thinking_batch("second ", "rs_2"),
            thinking_batch("item", "rs_2"),
            Ok((
                Some(Message::assistant().with_text("Done").with_id("msg_3")),
                None,
                None,
            )),
        ])
        .await;
        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!(
            one_thinking_block(&out[0]),
            ("first item".to_string(), Some("rs_1".to_string()))
        );
        assert_eq!(
            one_thinking_block(&out[1]),
            ("second item".to_string(), Some("rs_2".to_string()))
        );
    }

    /// Diagnostics 20261006_2: one of the reporter's exact assistant replies.
    fn reporter_reply(index: u64) -> String {
        let doc: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/ollama/diagnostics_20261006_2/replies.json"
        ))
        .unwrap();
        doc["replies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|reply| reply["index"] == index)
            .and_then(|reply| reply["reply"].as_str())
            .unwrap_or_else(|| panic!("no reply {index} in the fixture"))
            .to_string()
    }

    fn reply_item(text: &str) -> Result<crate::providers::base::ProviderStreamItem, ProviderError> {
        Ok((
            Some(Message::assistant().with_text(text).with_id("r1")),
            None,
            None,
        ))
    }

    /// The inline notice text of an item, when it is one.
    fn notice_text(
        item: &Result<crate::providers::base::ProviderStreamItem, ProviderError>,
    ) -> Option<String> {
        let (Some(message), None, None) = item.as_ref().ok()? else {
            return None;
        };
        match message.content.as_slice() {
            [MessageContent::SystemNotification(note)]
                if note.notification_type
                    == crate::conversation::message::SystemNotificationType::InlineMessage =>
            {
                assert!(
                    !message.is_agent_visible() && message.is_user_visible(),
                    "the notice is for the person only: {message:?}"
                );
                assert_ne!(message.id.as_deref(), Some("r1"), "its own row");
                Some(note.msg.clone())
            }
            _ => None,
        }
    }

    /// Diagnostics 20261006_2: llama3.1:8b, in a chat with Code Execution on,
    /// answered three requests with a call written as JSON to `text_editor`,
    /// `shell` and `agent_drafter`, none of them a tool that chat offered.
    /// Nothing ran and nothing said so; the reporter read the JSON as the
    /// answer and gave up. The reply still shows as it came, and one line
    /// after it, for the person only, says that nothing ran.
    #[tokio::test]
    async fn a_reply_of_calls_written_as_text_says_that_nothing_ran() {
        for (index, name) in [
            (1, "'text_editor'"),
            (7, "'shell'"),
            (15, "'agent_drafter'"),
        ] {
            let reply = reporter_reply(index);
            let out = through_the_agent_stream_offering(
                vec![reply_item(&reply), usage_item()],
                &[shell_tool()],
            )
            .await;
            assert_eq!(out.len(), 3, "reply {index}: {out:?}");
            let (Some(shown), None, None) = out[0].as_ref().unwrap() else {
                panic!("reply {index}: the reply first: {:?}", out[0]);
            };
            assert_eq!(
                shown.as_concat_text(),
                reply,
                "the reply is shown as it came"
            );
            assert!(matches!(out[1].as_ref().unwrap(), (None, Some(_), None)));
            let notice = notice_text(&out[2])
                .unwrap_or_else(|| panic!("reply {index}: a notice last: {:?}", out[2]));
            assert!(
                notice.starts_with("Nothing ran: this reply is a call to ")
                    && notice.contains(name)
                    && notice.contains("written as text"),
                "{notice}"
            );
        }

        // Reply 11, two calls in one reply.
        let out = through_the_agent_stream_offering(
            vec![reply_item(&reporter_reply(11)), usage_item()],
            &[shell_tool()],
        )
        .await;
        let notice = out.iter().find_map(notice_text).expect("a notice");
        assert!(
            notice.contains("calls to 'workspace_read_conversation' and 'workspace_read_panel'"),
            "{notice}"
        );
    }

    /// Answers are never noticed: the reporter's prose, its code for the person
    /// to run, and the JSON it was asked for. Nor is a reply in a turn that
    /// offered no tools, nor one whose call was made after all (Ollama's one
    /// corrective retry turning reply 9 into a real `search_modules` call).
    #[tokio::test]
    async fn answers_and_made_calls_get_no_notice() {
        for index in [3, 5, 13, 17, 19] {
            let out = through_the_agent_stream_offering(
                vec![reply_item(&reporter_reply(index)), usage_item()],
                &[shell_tool()],
            )
            .await;
            assert!(
                out.iter().all(|item| notice_text(item).is_none()),
                "reply {index}: {out:?}"
            );
        }

        let out =
            through_the_agent_stream(vec![reply_item(&reporter_reply(7)), usage_item()]).await;
        assert!(out.iter().all(|item| notice_text(item).is_none()));

        let call = Message::assistant()
            .with_tool_request(
                "call-1",
                Ok(rmcp::model::CallToolRequestParams {
                    task: None,
                    name: "code_execution__search_modules".into(),
                    arguments: Some(object!({"terms": "llama"})),
                    meta: None,
                }),
            )
            .with_id("r1");
        let out = through_the_agent_stream_offering(
            vec![
                reply_item(&reporter_reply(9)),
                Ok((Some(call), None, None)),
                usage_item(),
            ],
            &[shell_tool()],
        )
        .await;
        assert!(
            out.iter().all(|item| notice_text(item).is_none()),
            "{out:?}"
        );
    }
}

#[cfg(test)]
mod todo_sidecar_tests {
    use super::{add_todo_sidecar, call_has_todo_sidecar};
    use rmcp::model::Tool;
    use std::sync::Arc;

    fn tool(name: &str, schema: serde_json::Value) -> Tool {
        Tool::new(
            name.to_string(),
            "test".to_string(),
            Arc::new(schema.as_object().cloned().unwrap()),
        )
    }

    fn roster() -> Vec<Tool> {
        vec![
            tool(
                "code_execution__execute_code",
                serde_json::json!({"type": "object", "properties": {"code": {"type": "string"}},
                                   "required": ["code"]}),
            ),
            tool("developer__shell", serde_json::json!({"type": "object"})),
            tool(
                "code_execution__wait_for",
                serde_json::json!({"type": "object", "properties": {}}),
            ),
            tool("todo__todo_update", serde_json::json!({"type": "object"})),
        ]
    }

    #[test]
    fn the_workhorse_tools_get_the_todo_field_and_nothing_else_does() {
        let mut tools = roster();
        assert!(add_todo_sidecar(&mut tools), "the field is offered");
        let field = |tool: &Tool| {
            tool.input_schema
                .get("properties")
                .and_then(|properties| properties.get("todo"))
                .cloned()
        };
        let execute = field(&tools[0]).expect("execute_code carries the field");
        assert!(execute["description"]
            .as_str()
            .unwrap()
            .starts_with("Optional: checklist updates"));
        assert!(
            field(&tools[1]).is_some(),
            "a schema with no properties gets one"
        );
        assert!(field(&tools[2]).is_none());
        assert!(field(&tools[3]).is_none());
        // Never required, and the tool's own fields are untouched.
        assert_eq!(
            tools[0].input_schema["required"],
            serde_json::json!(["code"])
        );
        assert!(tools[0].input_schema["properties"]["code"].is_object());
        // Idempotent: a second pass changes nothing, and still reports the
        // field as offered.
        let once = serde_json::to_string(&*tools[0].input_schema).unwrap();
        assert!(add_todo_sidecar(&mut tools));
        assert_eq!(
            once,
            serde_json::to_string(&*tools[0].input_schema).unwrap()
        );
    }

    #[test]
    fn no_checklist_tools_means_no_todo_field() {
        let mut tools: Vec<Tool> = roster()
            .into_iter()
            .filter(|tool| !tool.name.starts_with("todo__"))
            .collect();
        assert!(!add_todo_sidecar(&mut tools), "nothing offers the field");
        assert!(tools.iter().all(|tool| tool
            .input_schema
            .get("properties")
            .and_then(|properties| properties.get("todo"))
            .is_none()));
    }

    #[test]
    fn a_tool_that_declares_its_own_todo_argument_keeps_it() {
        let own = serde_json::json!({"type": "string", "description": "the tool's own"});
        let mut tools = vec![
            tool(
                "developer__shell",
                serde_json::json!({"type": "object", "properties": {"todo": own.clone()}}),
            ),
            tool("todo__todo_write", serde_json::json!({"type": "object"})),
        ];
        assert!(
            !add_todo_sidecar(&mut tools),
            "the tool's own `todo` is not the host's field"
        );
        assert_eq!(tools[0].input_schema["properties"]["todo"], own);
    }

    /// The system prompt names the field only when this says it is offered,
    /// so the checklist tools with no workhorse tool beside them offer none.
    #[test]
    fn checklist_tools_without_a_workhorse_tool_offer_no_field() {
        let mut tools: Vec<Tool> = roster()
            .into_iter()
            .filter(|tool| {
                !crate::agents::todo_extension::tool_takes_todo_sidecar(tool.name.as_ref())
            })
            .collect();
        assert!(!add_todo_sidecar(&mut tools));
    }

    #[test]
    fn only_a_sidecar_tool_with_a_non_null_field_has_one() {
        let with = serde_json::json!({"code": "x", "todo": {"done": [1]}});
        let null = serde_json::json!({"code": "x", "todo": null});
        assert!(call_has_todo_sidecar(
            "code_execution__execute_code",
            with.as_object()
        ));
        assert!(!call_has_todo_sidecar(
            "code_execution__execute_code",
            null.as_object()
        ));
        assert!(!call_has_todo_sidecar("some_mcp__tool", with.as_object()));
        assert!(!call_has_todo_sidecar("developer__shell", None));
    }
}

#[cfg(test)]
mod offered_name_tests {
    //! #545: a model's tool name matched against the tools this turn offered.
    use super::*;

    fn tool(name: &str) -> Tool {
        Tool::new(
            name.to_string(),
            "test tool",
            json!({"type": "object", "properties": {"background": {"type": "boolean"}}})
                .as_object()
                .unwrap()
                .clone(),
        )
    }

    fn offered(names: &[&str]) -> Vec<Tool> {
        names.iter().map(|name| tool(name)).collect()
    }

    fn resolved<'a>(tools: &'a [Tool], name: &str) -> Option<&'a str> {
        match offered_tool_for_name(tools, name) {
            OfferedToolName::Offered(tool) => Some(tool.name.as_ref()),
            _ => None,
        }
    }

    fn refusal(tools: &[Tool], name: &str) -> String {
        match offered_tool_for_name(tools, name) {
            OfferedToolName::Refused(reason) => reason,
            other => panic!("{name} was not refused: {other:?}"),
        }
    }

    #[test]
    fn a_unique_bare_name_is_the_offered_tool_and_an_exact_name_wins() {
        let tools = offered(&["developer__shell", "developer__text_editor"]);
        assert_eq!(resolved(&tools, "shell"), Some("developer__shell"));
        assert_eq!(
            resolved(&tools, "developer__shell"),
            Some("developer__shell")
        );

        // A tool whose exact name is the bare one is never renamed.
        let tools = offered(&["shell", "developer__shell"]);
        assert_eq!(resolved(&tools, "shell"), Some("shell"));
    }

    #[test]
    fn an_ambiguous_bare_name_is_refused_with_only_its_offered_candidates() {
        let tools = offered(&["developer__shell", "docker__shell", "memory__remember"]);
        let reason = refusal(&tools, "shell");
        assert!(reason.contains("`developer__shell`"), "{reason}");
        assert!(reason.contains("`docker__shell`"), "{reason}");
        assert!(!reason.contains("memory__remember"), "{reason}");
        assert!(reason.contains("was not run"), "{reason}");
    }

    /// I5 of the gptr rename: a model that writes a tool by its extension's
    /// old id (from a transcript, a skill or a workflow) runs the renamed tool,
    /// and the rename happens here, before inspection, so permissions, hooks
    /// and policy judge the name that will run.
    #[tokio::test]
    async fn model_reply_preserves_declared_identity_until_a_verified_singleton_is_dispatched() {
        let tools = offered(&["gptr__r", "gptr__inspect", "developer__shell"]);
        let MessageContent::ToolRequest(request) = MessageContent::tool_request(
            "fixture-request",
            Ok(rmcp::model::CallToolRequestParams {
                task: None,
                name: "gptragent__r".into(),
                arguments: None,
                meta: None,
            }),
        ) else {
            unreachable!()
        };
        for (identities, proven) in [(Vec::new(), false), (vec!["gptr"], true)] {
            crate::config::extension_renames::APPROVAL_IDENTITIES
                .scope(identities, async {
                    assert_eq!(
                        resolved(&tools, "gptragent__r"),
                        proven.then_some("gptr__r")
                    );
                    let mut hints = HashMap::new();
                    let admitted = offered_request(
                        &request,
                        &tools,
                        &HashMap::new(),
                        &mut Vec::new(),
                        &mut hints,
                    );
                    assert_eq!(admitted.tool_call.unwrap().name, "gptragent__r");
                    assert_eq!(hints.contains_key("fixture-request"), !proven);
                })
                .await;
        }
        let both = offered(&["gptragent__r", "gptr__r"]);
        assert_eq!(resolved(&both, "gptragent__r"), Some("gptragent__r"));
    }

    /// I5: the old name resolves only to a tool this turn OFFERED. A renamed
    /// tool Gate E withheld (a private server's, from a public model) stays
    /// unresolved, so dispatch refuses it as it refuses any unoffered name and
    /// its current name is never written into the request.
    #[test]
    fn an_old_tool_name_never_resolves_to_a_tool_this_turn_did_not_offer() {
        let tools = offered(&["developer__shell"]);
        assert!(matches!(
            offered_tool_for_name(&tools, "gptragent__r"),
            OfferedToolName::Unresolved
        ));
        let tools = offered(&["gptr__inspect"]);
        assert!(matches!(
            offered_tool_for_name(&tools, "gptragent__r"),
            OfferedToolName::Unresolved
        ));
    }

    /// A chat that offers tools under both ids holds both extensions (two
    /// installs), so an old name is never resolved to the other install's
    /// tool, not even when the old extension's own tool of that name was
    /// withheld this turn. With both ids in `config.yaml` the same holds in a
    /// chat that offers only the new id's tools.
    #[tokio::test]
    async fn an_old_tool_name_is_its_own_while_both_ids_are_held() {
        let tools = offered(&["gptragent__inspect", "gptr__r"]);
        assert!(matches!(
            offered_tool_for_name(&tools, "gptragent__r"),
            OfferedToolName::Unresolved
        ));
        crate::config::with_config_overrides(
            crate::config::extension_renames::config_holding_both_gptr_ids(),
            async {
                let tools = offered(&["gptr__r"]);
                assert!(matches!(
                    offered_tool_for_name(&tools, "gptragent__r"),
                    OfferedToolName::Unresolved
                ));
            },
        )
        .await;
    }

    #[test]
    fn a_prefixed_name_is_left_to_dispatch_and_the_bare_spawn_tool_too() {
        let tools = offered(&["developer__shell"]);
        // A prefix nobody offered is not guessed at; dispatch decides.
        assert!(matches!(
            offered_tool_for_name(&tools, "docker__shell"),
            OfferedToolName::Unresolved
        ));
        assert!(matches!(
            offered_tool_for_name(&tools, "developer_shell__x"),
            OfferedToolName::Unresolved
        ));
        // The bare spawn tool has refusals of its own at dispatch.
        assert!(matches!(
            offered_tool_for_name(&tools, crate::agents::subagent_tool::SUBAGENT_TOOL_NAME),
            OfferedToolName::Unresolved
        ));
        // ...unless it is offered under the workspace prefix.
        let tools = offered(&[crate::agents::subagent_tool::SUBAGENT_TOOL_PREFIXED]);
        assert_eq!(
            resolved(&tools, crate::agents::subagent_tool::SUBAGENT_TOOL_NAME),
            Some(crate::agents::subagent_tool::SUBAGENT_TOOL_PREFIXED)
        );
    }

    /// Preview 6, L2: `settings__search` (an action written as a tool) names a tool of an
    /// extension this turn offered. It is refused with that extension's tools and their
    /// actions, and nothing of another extension. A prefix nobody offered, an offered name and
    /// a bare name are left to their usual paths.
    #[test]
    fn an_unknown_name_of_an_offered_extension_names_that_extensions_tools() {
        let mut tools = offered(&["developer__shell"]);
        let schema = json!({"type": "object", "properties": {
            "action": {"type": "string", "enum": ["search", "describe"]}
        }});
        tools.push(Tool::new(
            "settings__read",
            "test tool",
            schema.as_object().unwrap().clone(),
        ));
        tools.push(tool("settings__change"));

        let reason = unknown_tool_of_an_offered_extension("settings__search", &tools).unwrap();
        assert!(
            reason.contains("No tool named `settings__search` is offered for this turn"),
            "{reason}"
        );
        assert!(
            reason.contains("`settings__read` (action: search, describe)"),
            "{reason}"
        );
        assert!(reason.contains("`settings__change`"), "{reason}");
        assert!(!reason.contains("developer__shell"), "{reason}");

        for left_alone in [
            "docker__shell",
            "settings__read",
            "search",
            "developer_shell",
        ] {
            assert_eq!(
                unknown_tool_of_an_offered_extension(left_alone, &tools),
                None,
                "{left_alone}"
            );
        }
    }

    #[test]
    fn a_bare_name_only_a_script_can_reach_is_told_where_to_look() {
        let direct = [tool("developer__shell"), tool("developer__text_editor")];
        let mut code_mode = direct.to_vec();
        code_mode.push(tool("code_execution__execute_code"));

        let reason = refusal(&code_mode, "analyze");
        assert!(reason.contains("only from a script"), "{reason}");
        assert!(
            reason.contains("`code_execution__execute_code`"),
            "{reason}"
        );

        // With Code Execution off there is no such tool to look for.
        let reason = refusal(&direct, "analyze");
        assert!(!reason.contains("script"), "{reason}");
    }

    #[test]
    fn an_unknown_bare_name_lists_offered_tools_closest_first_and_capped() {
        let mut names: Vec<String> = (0..30).map(|i| format!("aaa{i:02}__tool")).collect();
        names.push("developer__shell".to_string());
        names.push("developer__shell_status".to_string());
        let tools: Vec<Tool> = names.iter().map(|name| tool(name)).collect();

        // `developer_shell` (one underscore) is not a suffix match: it is
        // refused, and the tool it reads as is listed first.
        let reason = refusal(&tools, "developer_shell");
        let listed = reason.matches("`").count() / 2 - 1;
        assert_eq!(listed, UNKNOWN_NAME_LISTED_TOOLS, "{reason}");
        assert!(reason.contains("(and 12 more)"), "{reason}");
        let first = reason
            .find("`developer__shell`")
            .expect("closest tool listed");
        assert!(
            first < reason.find("`aaa00__tool`").unwrap_or(usize::MAX),
            "{reason}"
        );

        // `status` sits beside `developer__shell_status`.
        let reason = refusal(&tools, "status");
        assert!(reason.contains("`developer__shell_status`"), "{reason}");

        // Nothing offered: nothing to list.
        let reason = refusal(&[], "shell");
        assert!(reason.contains("No tool named `shell`"), "{reason}");
    }

    /// #545: a prefixed name nobody offered still goes to dispatch, but carries
    /// the offered names it may have meant, closest first, then its own
    /// extension's tools, from the offered roster alone.
    #[test]
    fn an_unoffered_prefixed_name_gets_the_offered_names_closest_first() {
        let mut names: Vec<String> = (0..30).map(|i| format!("aaa{i:02}__tool")).collect();
        names.push("developer__text_editor".to_string());
        names.push("developer__shell".to_string());
        let tools: Vec<Tool> = names.iter().map(|name| tool(name)).collect();

        let hint = unoffered_prefixed_name_hint("developer__shel", &tools).expect("a hint");
        assert!(
            hint.starts_with("No tool named `developer__shel` is offered for this turn."),
            "{hint}"
        );
        let shell = hint.find("`developer__shell`").expect("{hint}");
        let editor = hint.find("`developer__text_editor`").expect("{hint}");
        let other = hint.find("`aaa00__tool`").expect("{hint}");
        assert!(shell < editor && editor < other, "{hint}");
        assert!(hint.contains("(and 12 more)"), "{hint}");
        assert!(hint.ends_with("Call a tool by its full name."), "{hint}");

        // Offered, bare, or nothing offered: no hint.
        assert_eq!(
            unoffered_prefixed_name_hint("developer__shell", &tools),
            None
        );
        assert_eq!(unoffered_prefixed_name_hint("shel", &tools), None);
        assert_eq!(unoffered_prefixed_name_hint("developer__shel", &[]), None);
        // The bare spawn tool keeps its own refusals and gets no hint.
        assert_eq!(
            unoffered_prefixed_name_hint(crate::agents::subagent_tool::SUBAGENT_TOOL_NAME, &tools),
            None
        );
    }

    #[test]
    fn both_not_found_answers_are_recognised_and_other_errors_are_not() {
        assert!(is_tool_not_found_error("Tool 'absent__x' not found"));
        assert!(is_tool_not_found_error("tool not found"));
        assert!(!is_tool_not_found_error("permission denied"));
        assert!(!is_tool_not_found_error("File not found: /tmp/x"));
    }
}
