//! Finding the figure that a call changes by its id.
//!
//! A figure keeps its data and its own look in its result's `_meta`, where no model reads them, so "make the
//! dots larger" can be `{"id": "fig-7k2m9q", "look": {…}}` instead of the whole figure again. The server that
//! draws has no chat to look in. This is the step before it: take the newest figure of that id and hand it over
//! as the [`FIGURE_SOURCE`] argument. The server does all the merging.
//!
//! **An id means a figure of this chat and no other.** The lookup takes the calling chat's id and nothing else,
//! so another chat's figure is not refused, it is not found. The stored data is the chat's own content, so a call
//! that may not read the chat (`POST /agent/call_tool` runs at a public capability) finds nothing in it either.
//!
//! A custom figure can draw from another figure's data in the same way: `"input": {"from": "fig-7k2m9q"}` is
//! replaced with that figure's stored data.

use std::collections::HashMap;
use std::sync::Arc;

use biorouter_mcp::a2ui::tools::ARTIFACT_META;
use biorouter_mcp::autovisualiser::{named_figure, FIGURE_SOURCE};
use rmcp::model::{CallToolResult, ErrorCode, ErrorData, JsonObject};
use serde_json::Value;

use super::agent::TurnCeilings;
use super::code_execution_extension::{names_figures, resource_meta};
use super::extension::ExtensionConfig;
use super::figure_looks::{self, QuickLook};
use crate::conversation::message::{Message, MessageContent};
use crate::privacy::visibility::refuse_unless_readable;
use crate::privacy::CallCapability;
use crate::providers::coding_agent::mirror::{request_execution, response_execution, Execution};
use crate::session::SessionManager;

const CODE_EXECUTION: &str = "code_execution__execute_code";

/// What each result says of the figures it holds: `{id, kind, title, source}`.
fn figures_of(result: &CallToolResult) -> impl Iterator<Item = (&str, &Value)> {
    let drawn = result.is_error != Some(true);
    result
        .content
        .iter()
        .filter(move |_| drawn)
        .filter_map(|content| resource_meta(content)?.0.get(ARTIFACT_META))
        .filter_map(|figure| Some((figure["id"].as_str()?, figure)))
}

/// The current version of every figure in a chat: the last one a figure tool drew under each id. A call that
/// failed drew none, and a call a coding agent ran for itself is not a figure tool's, whatever its name.
pub(super) fn figures_in(messages: &[Message]) -> HashMap<&str, &Value> {
    let mut ours: HashMap<&str, bool> = HashMap::new();
    let mut figures = HashMap::new();
    for content in messages.iter().flat_map(|message| &message.content) {
        match content {
            MessageContent::ToolRequest(request) => {
                let draws = request.tool_call.as_ref().is_ok_and(|call| {
                    names_figures(&call.name) || call.name.as_ref() == CODE_EXECUTION
                });
                let child = request_execution(request) == Some(Execution::Child);
                ours.insert(&request.id, draws && !child);
            }
            MessageContent::ToolResponse(response)
                if ours.get(response.id.as_str()) == Some(&true)
                    && response_execution(response) != Some(Execution::Child) =>
            {
                figures.extend(response.tool_result.iter().flat_map(figures_of));
            }
            _ => {}
        }
    }
    figures
}

/// A call that draws, on its way to the server and back.
pub(super) struct FigureCall {
    turns: Arc<TurnCeilings>,
    sessions: Arc<SessionManager>,
    session_id: String,
    /// The figure whose chosen looks this call makes part of its own, and which they are.
    chosen: Option<(String, Vec<QuickLook>)>,
}

impl FigureCall {
    /// Give a call to one of the two figure tools what it names. `None` for any other call.
    pub(super) async fn prepare(
        turns: &Arc<TurnCeilings>,
        sessions: &Arc<SessionManager>,
        session_id: &str,
        cap: CallCapability,
        config: &ExtensionConfig,
        tool: &str,
        arguments: &mut Option<JsonObject>,
    ) -> Result<Option<Self>, ErrorData> {
        if !matches!(config, ExtensionConfig::Builtin { name, .. } if name == "a2ui")
            || !matches!(tool, "render_figure" | "render_dashboard")
        {
            return Ok(None);
        }
        let mut call = Self {
            turns: Arc::clone(turns),
            sessions: Arc::clone(sessions),
            session_id: session_id.to_owned(),
            chosen: None,
        };
        let Some(arguments) = arguments else {
            return Ok(Some(call));
        };
        // Only this step says what a figure already is.
        arguments.shift_remove(FIGURE_SOURCE);
        let changes = named_figure(tool, arguments);
        let mut inputs = Vec::new();
        for (key, value) in arguments.iter_mut() {
            borrowed_inputs(key, value, &mut inputs);
        }
        let mut wanted: Vec<&str> = inputs.iter().map(|(id, _)| id.as_str()).collect();
        wanted.extend(changes.as_deref());
        if wanted.is_empty() {
            return Ok(Some(call));
        }
        let mut figures = call.find(&wanted, cap).await;

        for (id, input) in inputs {
            let data = figures
                .get(&id)
                .map(|figure| figure.pointer("/source/data"));
            let Some(Some(data)) = data else {
                let problem = match data {
                    Some(_) => format!("Figure {id} is too large to draw from by its id"),
                    None => format!("No figure {id} in this chat"),
                };
                let say = format!("{problem}; put the data itself in `input`.");
                return Err(ErrorData::new(ErrorCode::INVALID_PARAMS, say, None));
            };
            *input = data.clone();
        }
        // A figure that is not here is the server's to answer: with its data in the call, it is simply drawn.
        if let Some((id, mut figure)) = changes.and_then(|id| figures.remove_entry(&id)) {
            // Too large to keep, a figure still keeps its kind, and so the look the person chose.
            let mut source = match figure["source"].take() {
                Value::Object(source) => source,
                _ => JsonObject::from_iter([("kind".to_owned(), figure["kind"].take())]),
            };
            let quick = figure_looks::of(sessions, session_id, &id)
                .await
                .unwrap_or_default();
            quick.iter().for_each(|look| look.put_in(&mut source));
            call.chosen = (!quick.is_empty()).then_some((id, quick));
            arguments.insert(FIGURE_SOURCE.to_owned(), Value::Object(source));
        }
        Ok(Some(call))
    }

    /// The figures of these ids, each as it is now. What the running turn drew comes first: a script or a coding
    /// agent can change a figure before the result that drew it is stored.
    async fn find(&self, ids: &[&str], cap: CallCapability) -> HashMap<String, Value> {
        let (sessions, session_id) = (&self.sessions, self.session_id.as_str());
        if let Err(_private) = refuse_unless_readable(cap, sessions, session_id).await {
            return HashMap::new();
        }
        let mut found: HashMap<String, Value> = ids
            .iter()
            .filter_map(|id| Some(((*id).to_owned(), self.turns.figure(session_id, id)?)))
            .collect();
        if ids.iter().all(|id| found.contains_key(*id)) {
            return found;
        }
        match sessions.get_session(session_id, true).await {
            Ok(chat) => {
                let chat = chat.conversation.unwrap_or_default();
                let figures = figures_in(chat.messages());
                for id in ids {
                    if let Some(figure) = figures.get(id) {
                        found
                            .entry((*id).to_owned())
                            .or_insert_with(|| (*figure).clone());
                    }
                }
            }
            Err(error) => tracing::warn!("could not read a chat's figures: {error}"),
        }
        found
    }

    /// The call is back. A figure it drew for the running turn is what its id names from here on, and it now has
    /// the looks that were chosen for the one before it.
    pub(super) async fn finish(call: Option<Self>, result: &CallToolResult) {
        let Some(call) = call else { return };
        let mut drawn = false;
        for (id, figure) in figures_of(result) {
            drawn |= call.turns.keep_figure(&call.session_id, id, figure);
        }
        let Some((id, taken)) = call.chosen.filter(|_| drawn) else {
            return;
        };
        let off = figure_looks::take_off(&call.sessions, &call.session_id, &id, &taken).await;
        if let Err(error) = off {
            // The page still shows what the person chose; only the next change finds it twice.
            tracing::warn!("could not take a figure's chosen looks off: {error}");
        }
    }
}

/// Every `"input": {"from": "<id>"}` of a custom figure, which may be one of a report's. A call's nested
/// arguments can arrive as JSON in a string, so those are opened.
fn borrowed_inputs<'a>(key: &str, value: &'a mut Value, found: &mut Vec<(String, &'a mut Value)>) {
    const NESTED: [&str; 9] = [
        "data",
        "params",
        "arguments",
        "args",
        "dashboard",
        "report",
        "sections",
        "panels",
        "figure",
    ];
    if let Value::String(text) = value {
        if !NESTED.contains(&key) || !text.contains("\"from\"") {
            return;
        }
        match serde_json::from_str::<Value>(text) {
            Ok(opened @ (Value::Object(_) | Value::Array(_))) => *value = opened,
            _ => return,
        }
    }
    match value {
        Value::Array(items) => {
            for item in items {
                borrowed_inputs("", item, found);
            }
        }
        Value::Object(fields) => {
            let custom = fields.contains_key("html");
            for (key, value) in fields {
                match (custom && key == "input")
                    .then(|| borrowed(value))
                    .flatten()
                {
                    Some(id) => found.push((id, value)),
                    None => borrowed_inputs(key, value, found),
                }
            }
        }
        _ => {}
    }
}

fn borrowed(input: &Value) -> Option<String> {
    let input = input.as_object().filter(|input| input.len() == 1)?;
    named_figure(
        "render_figure",
        &JsonObject::from_iter([("id".to_owned(), input.get("from")?.clone())]),
    )
}

#[cfg(test)]
#[path = "figure_source_tests.rs"]
mod tests;
