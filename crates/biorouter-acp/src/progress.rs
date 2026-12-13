use crate::server::format_tool_name;
use biorouter::agents::tool_progress::Observer;
use biorouter::conversation::message::{MessageContent, ToolRequest};
use biorouter::guardrails::secret_output::redact_text;
use sacp::schema::{
    SessionId, SessionNotification, SessionUpdate, ToolCall, ToolCallId, ToolCallStatus,
    ToolCallUpdate, ToolCallUpdateFields,
};
use sacp::{AgentToClient, JrConnectionCx};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

fn title(request: &ToolRequest) -> String {
    match &request.tool_call {
        Ok(call) => format_tool_name(&call.name),
        Err(_) => "Error".into(),
    }
}

pub(crate) fn pending(request: &ToolRequest) -> ToolCall {
    let call = ToolCall::new(ToolCallId::new(request.id.clone()), title(request))
        .status(ToolCallStatus::Pending);
    match &request.tool_call {
        Ok(params) => call.raw_input(preview(params.arguments.as_ref())),
        Err(_) => call,
    }
}

// Extensions define arbitrary keys and values. Never echo free-form payloads,
// script bodies, shell commands, headers or unrecognized fields. The fixed
// field list also bounds work on very wide requests.
fn preview(arguments: Option<&Map<String, Value>>) -> Value {
    let mut result = Map::new();
    if let Some(arguments) = arguments {
        for key in [
            "query", "q", "search", "path", "label", "limit", "offset", "page", "count",
        ] {
            let Some(value) = arguments.get(key) else {
                continue;
            };
            let safe = match (key, value) {
                ("query" | "q" | "search" | "path" | "label", Value::String(text)) => {
                    safe_text(text)
                }
                ("limit" | "offset" | "page" | "count", Value::Number(n)) => n.is_u64(),
                _ => false,
            };
            result.insert(
                key.to_owned(),
                if safe {
                    value.clone()
                } else {
                    Value::from("[redacted]")
                },
            );
        }
    }
    Value::Object(result)
}

fn safe_text(text: &str) -> bool {
    if text.len() > 256
        || !text
            .chars()
            .all(|c| c.is_alphanumeric() || " -_.,/()".contains(c))
        || text.split([' ', '/', '.', ',']).any(|word| word.len() > 24)
    {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    ![
        "token",
        "bearer",
        "secret",
        "password",
        "passwd",
        "credential",
        "auth",
        "cookie",
        "private key",
        "api key",
        "api_key",
        "api-key",
        "apikey",
        "sk-",
        "ghp_",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
        && redact_text(text).is_none()
}

struct Active {
    calls: HashMap<String, String>,
    send: Box<dyn Fn(ToolCallUpdate) + Send + Sync>,
}

impl Active {
    fn update(&self, id: &str, nested: Option<&str>) {
        let Some(parent) = self.calls.get(id) else {
            return;
        };
        let title = match nested {
            Some(tool) => format!("{parent} › {}", format_tool_name(tool)),
            None => parent.clone(),
        };
        (self.send)(ToolCallUpdate::new(
            ToolCallId::new(id.to_owned()),
            ToolCallUpdateFields::new()
                .status(ToolCallStatus::InProgress)
                .title(title),
        ));
    }
}

pub(crate) struct Progress {
    active: Arc<Mutex<Active>>,
    observer: Observer,
}

impl Progress {
    pub(crate) fn new(session: SessionId, cx: JrConnectionCx<AgentToClient>) -> Self {
        Self::with_sender(session.to_string(), move |update| {
            // The connection may already be closed when cancellation drops the stream.
            let _ = cx.send_notification(SessionNotification::new(
                session.clone(),
                SessionUpdate::ToolCallUpdate(update),
            ));
        })
    }

    fn with_sender(session: String, send: impl Fn(ToolCallUpdate) + Send + Sync + 'static) -> Self {
        let active = Arc::new(Mutex::new(Active {
            calls: HashMap::new(),
            send: Box::new(send),
        }));
        let target = Arc::clone(&active);
        let observer = Observer::new(session, move |id, nested| {
            target.lock().unwrap().update(id, nested);
        });
        Self { active, observer }
    }

    pub(crate) async fn scope<F: Future>(&self, future: F) -> F::Output {
        self.observer.scope(future).await
    }

    pub(crate) fn observe(&self, content: &MessageContent) {
        match content {
            MessageContent::ToolRequest(request) => {
                self.active
                    .lock()
                    .unwrap()
                    .calls
                    .insert(request.id.clone(), title(request));
            }
            MessageContent::ToolResponse(response) => {
                self.active.lock().unwrap().calls.remove(&response.id);
            }
            _ => {}
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        // A spawned script may still wind down after cancellation. Drain under
        // the same lock as update() so no late start can reopen a finished ID.
        let mut active = self.active.lock().unwrap();
        for id in std::mem::take(&mut active.calls).into_keys() {
            (active.send)(ToolCallUpdate::new(
                ToolCallId::new(id),
                ToolCallUpdateFields::new().status(ToolCallStatus::Failed),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{CallToolRequestParams, CallToolResult};
    use serde_json::json;

    fn request(id: &str) -> MessageContent {
        MessageContent::tool_request(
            id,
            Ok(CallToolRequestParams {
                name: "demo__search".into(),
                task: None,
                meta: None,
                arguments: json!({"query": "human genome", "token": "sensitive", "limit": 10})
                    .as_object()
                    .cloned(),
            }),
        )
    }

    #[test]
    fn pending_includes_safe_arguments_without_altering_permission_input() {
        let MessageContent::ToolRequest(req) = request("one") else {
            unreachable!()
        };
        let wire = serde_json::to_value(pending(&req)).unwrap();
        // The schema omits the default pending status on the wire.
        let received: ToolCall = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(received.status, ToolCallStatus::Pending);
        assert_eq!(
            wire["rawInput"],
            json!({"query": "human genome", "limit": 10})
        );
        assert_eq!(
            req.tool_call.unwrap().arguments.unwrap()["token"],
            "sensitive"
        );
    }

    #[test]
    fn previews_bound_input_and_withhold_nested_or_embedded_credentials() {
        for text in [
            "x".repeat(10000),
            "Bearer abc".into(),
            "https://u:p@host/".into(),
            "api_key=example".into(),
            "sk-short".into(),
        ] {
            let args = json!({"query": text, "path": {"secret": "sensitive"}, "code": "sensitive",
                "Authorization": "sensitive", "limit": [1,2], "page": 1});
            assert_eq!(
                preview(args.as_object()),
                json!({"query":"[redacted]", "path":"[redacted]", "limit":"[redacted]", "page":1})
            );
        }
    }

    #[test]
    fn cancellation_closes_only_unanswered_calls_and_blocks_late_updates() {
        let (tx, rx) = std::sync::mpsc::channel();
        let progress = Progress::with_sender("session".into(), move |event| {
            tx.send(serde_json::to_value(event).unwrap()).unwrap();
        });
        let active = Arc::clone(&progress.active);
        progress.observe(&request("denied"));
        progress.observe(&MessageContent::tool_response(
            "denied",
            Ok(CallToolResult::error(vec![])),
        ));
        progress.observe(&request("running"));
        assert!(rx.try_recv().is_err());
        active.lock().unwrap().update("running", None);
        active.lock().unwrap().update("running", Some("demo__read"));
        drop(progress);
        active.lock().unwrap().update("running", None);
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|event| event["toolCallId"] == "running"));
        assert_eq!(events[0]["status"], "in_progress");
        assert_eq!(events[1]["title"], "Demo: Search › Demo: Read");
        assert_eq!(events[2]["status"], "failed");
    }
}
