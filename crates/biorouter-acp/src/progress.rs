//! What a running turn tells its client about the work under way: which tool runs inside a call,
//! which approval card is open, and how long nothing has arrived.
//!
//! Everything here is live. None of it is stored, and `session/load` replays none of it.

use crate::server::format_tool_name;
use biorouter::agents::tool_progress::Observer;
use biorouter::conversation::message::{
    Message, MessageContent, SystemNotificationType, ToolRequest,
};
use biorouter::guardrails::secret_output::redact_text;
use futures::{Stream, StreamExt};
use sacp::schema::{
    SessionId, SessionNotification, SessionUpdate, ToolCall, ToolCallId, ToolCallStatus,
    ToolCallUpdate, ToolCallUpdateFields,
};
use sacp::{AgentToClient, JrConnectionCx};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// A call's title names a new inner tool at most this often, so a script that makes hundreds of
/// fast calls does not send hundreds of updates.
const INNER_TITLE_EVERY: Duration = Duration::from_secs(1);
/// How long a call keeps the name of an inner tool that has ended before it shows its own again.
const INNER_TITLE_RESTS: Duration = Duration::from_secs(2);
/// How long nothing arrives before a line says what the turn waits for. The line then counts
/// in the same steps.
const WAITING_STEP: Duration = Duration::from_secs(60);

pub(crate) fn title(request: &ToolRequest) -> String {
    match &request.tool_call {
        Ok(call) => format_tool_name(&call.name),
        Err(_) => "Tool call not accepted".into(),
    }
}

/// The first message of a call. One the model sent badly is over already: nothing runs it, and
/// often nothing answers it. What the provider said about it can hold its input, so the words are
/// Biorouter's own.
pub(crate) fn pending(request: &ToolRequest) -> ToolCall {
    let call = ToolCall::new(ToolCallId::new(request.id.clone()), title(request))
        .status(ToolCallStatus::Pending)
        .kind(crate::tool_view::kind(request))
        .locations(crate::tool_view::named_file(request));
    let Ok(params) = &request.tool_call else {
        return call
            .status(ToolCallStatus::Failed)
            .content(vec![crate::tool_view::text_block(
                "The model's tool call was not valid, so nothing ran.",
            )]);
    };
    // An empty preview is left out. A client that keeps the first input it is given would
    // otherwise hold on to `{}` and draw an approval card without what it asks about.
    match preview(params.arguments.as_ref()) {
        shown if shown.is_empty() => call,
        shown => call.raw_input(Value::Object(shown)),
    }
}

// Extensions define arbitrary keys and values. Never echo free-form payloads,
// script bodies, shell commands, headers or unrecognized fields. The fixed
// field list also bounds work on very wide requests. An approval card is the one
// place a client gets the whole input (`permission.rs`).
fn preview(arguments: Option<&Map<String, Value>>) -> Map<String, Value> {
    let mut result = Map::new();
    if let Some(arguments) = arguments {
        for key in [
            "query", "q", "search", "path", "label", "limit", "offset", "page", "count",
        ] {
            let Some(value) = arguments.get(key) else {
                continue;
            };
            let safe = match (key, value) {
                ("path", Value::String(path)) => crate::tool_view::is_plain_path(path),
                ("query" | "q" | "search" | "label", Value::String(text)) => safe_text(text),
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
    result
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

/// A tool call the client was shown and that has not answered yet.
struct Call {
    title: String,
    /// The title the client shows now.
    shown: String,
    started: bool,
    /// When an inner tool was last named.
    named_at: Option<Instant>,
    /// A title held back, and when it may be sent.
    next: Option<(String, Instant)>,
}

impl Call {
    /// Sent with every update. Clients are told to read a missing status as pending.
    fn status(&self) -> ToolCallStatus {
        if self.started {
            ToolCallStatus::InProgress
        } else {
            ToolCallStatus::Pending
        }
    }
}

/// An approval card the client is showing.
struct OpenCard {
    /// The row the card is drawn on: the call it asks about, or one of its own.
    row: String,
    title: String,
    /// Whether the row exists only for this card. The step inside a script that needs approval
    /// has no tool call of its own.
    own_row: bool,
    opened: Instant,
}

/// How an approval card ended, as its row reads afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardEnd {
    Allowed,
    Declined,
    /// Closed without a decision.
    Dismissed,
    Expired,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitingFor {
    Model,
    Approval,
}

impl WaitingFor {
    fn line(self, waited: Duration, over: bool) -> String {
        let verb = if over { "Waited" } else { "Waiting" };
        let what = match self {
            Self::Model => "the model",
            Self::Approval => "your approval",
        };
        format!("{verb} for {what} ({})", minutes(waited))
    }
}

fn minutes(time: Duration) -> String {
    let total = time.as_secs() / 60;
    match (total / 60, total % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// The waiting line on screen: one row whose title counts.
struct WaitingLine {
    id: String,
    what: WaitingFor,
    since: Instant,
    shown: String,
}

struct Active {
    calls: HashMap<String, Call>,
    cards: HashMap<String, OpenCard>,
    /// When the client was last shown something.
    last_shown: Instant,
    waiting: Option<WaitingLine>,
    /// The turn has ended and shows nothing more.
    over: bool,
    send: Box<dyn Fn(SessionUpdate) + Send + Sync>,
}

impl Active {
    fn update(&self, id: &str, fields: ToolCallUpdateFields) {
        (self.send)(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
            ToolCallId::new(id.to_owned()),
            fields,
        )));
    }

    /// The call started (`None`), a tool started inside it, or that tool ended (`None` again).
    fn ran(&mut self, id: &str, inner: Option<&str>, now: Instant) {
        let Some(call) = self.calls.get_mut(id) else {
            return;
        };
        let first = !std::mem::replace(&mut call.started, true);
        let wanted = match inner {
            Some(tool) => format!("{} › {}", call.title, format_tool_name(tool)),
            None => call.title.clone(),
        };
        if first {
            call.shown.clone_from(&call.title);
            let title = call.title.clone();
            self.update(id, in_progress(title));
            if inner.is_none() {
                return;
            }
        }
        let call = self.calls.get_mut(id).expect("looked up above");
        if wanted == call.shown {
            call.next = None;
            return;
        }
        let rested = call.named_at.map_or(now, |at| at + INNER_TITLE_EVERY);
        let due = match inner {
            Some(_) => rested,
            None => rested.max(now + INNER_TITLE_RESTS),
        };
        call.next = Some((wanted, due));
        self.send_due_titles(now);
    }

    fn send_due_titles(&mut self, now: Instant) {
        let mut due = Vec::new();
        for (id, call) in &mut self.calls {
            if call.next.as_ref().is_some_and(|(_, at)| *at <= now) {
                let (title, _) = call.next.take().expect("checked above");
                call.shown.clone_from(&title);
                call.named_at = Some(now);
                due.push((id.clone(), title));
            }
        }
        for (id, title) in due {
            self.update(&id, in_progress(title));
        }
    }

    /// What the turn waits for, and since when. Nothing while a tool runs: its own row says so.
    fn waits_for(&self) -> Option<(WaitingFor, Instant)> {
        if let Some(opened) = self.cards.values().map(|card| card.opened).min() {
            return Some((WaitingFor::Approval, opened));
        }
        self.calls
            .is_empty()
            .then_some((WaitingFor::Model, self.last_shown))
    }

    fn tick(&mut self, now: Instant) {
        self.send_due_titles(now);
        let waits = self
            .waits_for()
            .filter(|(_, since)| now.duration_since(*since) >= WAITING_STEP);
        let current = self.waiting.as_ref().map(|line| (line.what, line.since));
        if current != waits {
            self.end_waiting(now);
        }
        let Some((what, since)) = waits else {
            return;
        };
        let text = what.line(now.duration_since(since), false);
        match &mut self.waiting {
            Some(line) if line.shown == text => {}
            Some(line) => {
                line.shown.clone_from(&text);
                let id = line.id.clone();
                self.update(&id, in_progress(text));
            }
            None => {
                let id = format!("waiting-{:016x}", rand::random::<u64>());
                (self.send)(SessionUpdate::ToolCall(
                    ToolCall::new(ToolCallId::new(id.clone()), text.clone())
                        .status(ToolCallStatus::InProgress),
                ));
                self.waiting = Some(WaitingLine {
                    id,
                    what,
                    since,
                    shown: text,
                });
            }
        }
    }

    fn end_waiting(&mut self, now: Instant) {
        if let Some(line) = self.waiting.take() {
            self.update(
                &line.id,
                ToolCallUpdateFields::new()
                    .status(ToolCallStatus::Completed)
                    .title(line.what.line(now.duration_since(line.since), true)),
            );
        }
    }

    /// The client was shown something, so nothing is being waited for any more.
    fn shown(&mut self, now: Instant) {
        self.end_waiting(now);
        self.last_shown = now;
    }

    /// When there is something to send next, if nothing else happens first.
    fn next_wake(&self, now: Instant) -> Option<Instant> {
        let waiting = self.waits_for().map(|(_, since)| {
            let steps = now.duration_since(since).as_secs() / WAITING_STEP.as_secs() + 1;
            since + WAITING_STEP * u32::try_from(steps).unwrap_or(u32::MAX)
        });
        self.calls
            .values()
            .filter_map(|call| call.next.as_ref().map(|(_, at)| *at))
            .chain(waiting)
            .min()
    }

    fn close_card(&mut self, id: &str, end: CardEnd, now: Instant) {
        let Some(card) = self.cards.remove(id) else {
            return;
        };
        self.shown(now);
        if card.own_row {
            let (status, word) = match end {
                CardEnd::Allowed => (ToolCallStatus::Completed, "Allowed"),
                CardEnd::Declined => (ToolCallStatus::Failed, "Declined"),
                CardEnd::Dismissed => (ToolCallStatus::Failed, "Not run"),
                CardEnd::Expired => (ToolCallStatus::Failed, "Expired"),
            };
            self.update(
                &card.row,
                ToolCallUpdateFields::new()
                    .status(status)
                    .title(format!("{word}: {}", card.title)),
            );
        } else if let Some(call) = self.calls.get_mut(&card.row) {
            call.shown.clone_from(&call.title);
            let fields = ToolCallUpdateFields::new().status(call.status());
            self.update(&card.row, fields.title(card.title));
        }
    }
}

fn in_progress(title: String) -> ToolCallUpdateFields {
    ToolCallUpdateFields::new()
        .status(ToolCallStatus::InProgress)
        .title(title)
}

/// A handle on the turn's live view that an answer arriving later can hold. Once the turn has
/// ended it does nothing.
#[derive(Clone)]
pub(crate) struct Rows {
    active: Arc<Mutex<Active>>,
    changed: Arc<Notify>,
}

impl Rows {
    fn lock(&self) -> MutexGuard<'_, Active> {
        self.active.lock().unwrap()
    }

    /// Show that `id` waits for a decision, with the whole input it asks about. `call` is the tool
    /// call the card belongs to, if the client was told of one. Returns the row to ask on.
    pub(crate) fn open_card(
        &self,
        id: &str,
        call: Option<String>,
        title: String,
        asks: String,
        input: Value,
    ) -> String {
        let now = Instant::now();
        let mut active = self.lock();
        let status = call
            .as_ref()
            .and_then(|id| active.calls.get(id))
            .map(Call::status);
        let own_row = status.is_none();
        let row = call.unwrap_or_else(|| id.to_owned());
        if active.over {
            return row;
        }
        active.shown(now);
        if own_row {
            (active.send)(SessionUpdate::ToolCall(
                ToolCall::new(ToolCallId::new(row.clone()), asks)
                    .status(ToolCallStatus::Pending)
                    .raw_input(input),
            ));
        } else {
            active.update(
                &row,
                ToolCallUpdateFields::new()
                    .status(status)
                    .title(asks)
                    .raw_input(input),
            );
        }
        active.cards.insert(
            id.to_owned(),
            OpenCard {
                row: row.clone(),
                title,
                own_row,
                opened: now,
            },
        );
        drop(active);
        self.changed.notify_one();
        row
    }

    pub(crate) fn close_card(&self, id: &str, end: CardEnd) {
        self.lock().close_card(id, end, Instant::now());
        self.changed.notify_one();
    }

    /// Tell the person something Biorouter did or did not do, on a line of its own.
    pub(crate) fn say(&self, text: &str) {
        let mut active = self.lock();
        if !active.over {
            active.shown(Instant::now());
            (active.send)(crate::turn_end::line(text));
        }
    }

    /// These calls were taken back by the model's side and will never answer.
    pub(crate) fn retract(&self, ids: &[String]) {
        let mut active = self.lock();
        for id in ids {
            if active.calls.remove(id).is_some() {
                active.update(
                    id,
                    ToolCallUpdateFields::new().status(ToolCallStatus::Failed),
                );
            }
        }
    }
}

pub(crate) struct Progress {
    rows: Rows,
    observer: Observer,
}

impl Progress {
    pub(crate) fn new(session: SessionId, cx: JrConnectionCx<AgentToClient>) -> Self {
        Self::with_sender(session.to_string(), move |update| {
            // The connection may already be closed when cancellation drops the stream.
            let _ = cx.send_notification(SessionNotification::new(session.clone(), update));
        })
    }

    pub(crate) fn with_sender(
        session: String,
        send: impl Fn(SessionUpdate) + Send + Sync + 'static,
    ) -> Self {
        let rows = Rows {
            active: Arc::new(Mutex::new(Active {
                calls: HashMap::new(),
                cards: HashMap::new(),
                last_shown: Instant::now(),
                waiting: None,
                over: false,
                send: Box::new(send),
            })),
            changed: Arc::default(),
        };
        let target = rows.clone();
        let observer = Observer::new(session, move |id, inner| {
            target.lock().ran(id, inner, Instant::now());
            target.changed.notify_one();
        });
        Self { rows, observer }
    }

    pub(crate) fn rows(&self) -> Rows {
        self.rows.clone()
    }

    /// The turn's next event. While it is awaited, a held title and the waiting line go out on
    /// time. After a cancel nothing more does.
    pub(crate) async fn next<S: Stream + Unpin>(
        &self,
        stream: &mut S,
        cancel: &CancellationToken,
    ) -> Option<S::Item> {
        let event = self.observer.scope(stream.next());
        tokio::pin!(event);
        loop {
            let wake = self.rows.lock().next_wake(Instant::now());
            let due = async {
                match wake {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                event = &mut event => return event,
                () = due, if !cancel.is_cancelled() => {
                    if !cancel.is_cancelled() {
                        self.rows.lock().tick(Instant::now());
                    }
                }
                () = self.rows.changed.notified() => {}
            }
        }
    }

    pub(crate) fn observe(&self, message: &Message, content: &MessageContent) {
        let now = Instant::now();
        let mut active = self.rows.lock();
        let shown = match content {
            MessageContent::ToolRequest(request) if request.tool_call.is_err() => true,
            MessageContent::ToolRequest(request) => {
                let title = title(request);
                active
                    .calls
                    .entry(request.id.clone())
                    .or_insert_with(|| Call {
                        shown: title.clone(),
                        title,
                        started: false,
                        named_at: None,
                        next: None,
                    });
                true
            }
            MessageContent::ToolResponse(response) => {
                active.calls.remove(&response.id);
                // The answer ends the card on this row too, however it was given.
                active
                    .cards
                    .retain(|_, card| card.own_row || card.row != response.id);
                true
            }
            MessageContent::Text(text) => !text.text.trim().is_empty(),
            MessageContent::Thinking(thinking) => !thinking.thinking.trim().is_empty(),
            // A passing notice ("retrying") is not shown here, so the wait goes on.
            MessageContent::SystemNotification(note) => {
                note.notification_type == SystemNotificationType::InlineMessage
            }
            _ => false,
        };
        if shown && message.is_user_visible() {
            active.shown(now);
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        // A spawned script may still wind down after cancellation. Drain under
        // the same lock as `ran` so no late start can reopen a finished ID.
        let mut active = self.rows.lock();
        active.end_waiting(Instant::now());
        active.over = true;
        let failed = || ToolCallUpdateFields::new().status(ToolCallStatus::Failed);
        for (_, card) in std::mem::take(&mut active.cards) {
            let title = if card.own_row {
                format!("Not run: {}", card.title)
            } else {
                active.calls.remove(&card.row);
                card.title
            };
            active.update(&card.row, failed().title(title));
        }
        for id in std::mem::take(&mut active.calls).into_keys() {
            active.update(&id, failed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;
    use rmcp::model::{CallToolRequestParams, CallToolResult};
    use serde_json::json;
    use std::sync::mpsc::Receiver;

    fn call(id: &str, name: &str, arguments: Value) -> MessageContent {
        MessageContent::tool_request(
            id,
            Ok(CallToolRequestParams {
                name: name.to_owned().into(),
                task: None,
                meta: None,
                arguments: arguments.as_object().cloned(),
            }),
        )
    }

    fn request(id: &str) -> MessageContent {
        call(
            id,
            "demo__search",
            json!({"query": "human genome", "token": "sensitive", "limit": 10}),
        )
    }

    fn answered(id: &str) -> MessageContent {
        MessageContent::tool_response(id, Ok(CallToolResult::error(vec![])))
    }

    fn announced(content: &MessageContent) -> Value {
        let MessageContent::ToolRequest(request) = content else {
            unreachable!()
        };
        serde_json::to_value(pending(request)).unwrap()
    }

    fn progress() -> (Progress, Receiver<Value>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let progress = Progress::with_sender("session".into(), move |event| {
            // A test may drop its receiver before the turn.
            let _ = tx.send(serde_json::to_value(event).unwrap());
        });
        (progress, rx)
    }

    fn observe(progress: &Progress, content: &MessageContent) {
        progress.observe(&Message::assistant(), content);
    }

    /// Let `time` pass with nothing arriving.
    async fn wait(progress: &Progress, time: Duration) {
        let mut nothing = stream::pending::<()>();
        let cancel = CancellationToken::new();
        assert!(
            tokio::time::timeout(time, progress.next(&mut nothing, &cancel))
                .await
                .is_err()
        );
    }

    fn titles(rx: &Receiver<Value>) -> Vec<String> {
        rx.try_iter()
            .filter_map(|event| event["title"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn pending_includes_safe_arguments_without_altering_permission_input() {
        let content = request("one");
        let wire = announced(&content);
        // The schema omits the default pending status on the wire.
        let received: ToolCall = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(received.status, ToolCallStatus::Pending);
        assert_eq!(
            wire["rawInput"],
            json!({"query": "human genome", "limit": 10})
        );
        let MessageContent::ToolRequest(req) = content else {
            unreachable!()
        };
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
                    .as_object()
                    .cloned()
                    .unwrap()
            );
        }
    }

    #[test]
    fn a_path_is_shown_whole_and_input_with_nothing_to_show_is_left_out() {
        let path = "/work/a project/tokenized_measurements_of_the_long_run_2026.csv";
        let wire = announced(&call(
            "one",
            "developer__text_editor",
            json!({"command": "write", "path": path, "file_text": "private words"}),
        ));
        assert_eq!(wire["rawInput"], json!({"path": path}));
        assert_eq!(wire["locations"], json!([{"path": path}]));
        assert_eq!(wire["kind"], "edit");
        assert!(!wire.to_string().contains("private words"));
        // `{}` would be the input a client keeps for the whole call.
        let wire = announced(&call(
            "two",
            "code_execution__execute_code",
            json!({"code": "1"}),
        ));
        assert!(wire.get("rawInput").is_none(), "{wire}");
    }

    #[test]
    fn cancellation_closes_only_unanswered_calls_and_blocks_late_updates() {
        let (progress, rx) = progress();
        let rows = progress.rows();
        let now = Instant::now();
        observe(&progress, &request("denied"));
        observe(&progress, &answered("denied"));
        observe(&progress, &request("running"));
        assert!(rx.try_recv().is_err());
        rows.lock().ran("running", None, now);
        rows.lock().ran("running", Some("demo__read"), now);
        drop(progress);
        rows.lock().ran("running", None, now);
        rows.say("late");
        rows.open_card("late", None, "Late".into(), "Late".into(), json!({}));
        rows.close_card("late", CardEnd::Allowed);
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 3, "{events:?}");
        assert!(events.iter().all(|event| event["toolCallId"] == "running"));
        assert_eq!(events[0]["status"], "in_progress");
        assert_eq!(events[1]["title"], "Demo: Search › Demo: Read");
        assert_eq!(events[2]["status"], "failed");
    }

    #[tokio::test(start_paused = true)]
    async fn many_fast_inner_calls_send_few_titles_and_end_on_the_calls_own() {
        let (progress, rx) = progress();
        observe(&progress, &request("one"));
        progress.rows.lock().ran("one", None, Instant::now());
        for n in 0..300 {
            let tool = if n % 2 == 0 {
                "demo__read"
            } else {
                "demo__write"
            };
            progress.rows.lock().ran("one", Some(tool), Instant::now());
            progress.rows.lock().ran("one", None, Instant::now());
            wait(&progress, Duration::from_millis(10)).await;
        }
        wait(&progress, Duration::from_secs(5)).await;
        let titles = titles(&rx);
        assert!(titles.len() <= 7, "{titles:?}");
        assert!(titles.contains(&"Demo: Search › Demo: Read".to_owned()));
        assert_eq!(titles.last().unwrap(), "Demo: Search");
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_model_gets_one_line_that_counts_and_closes_when_something_arrives() {
        let (progress, rx) = progress();
        wait(&progress, Duration::from_secs(59)).await;
        assert!(rx.try_recv().is_err());
        wait(&progress, Duration::from_secs(130)).await;
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events[0]["sessionUpdate"], "tool_call");
        assert_eq!(events[0]["title"], "Waiting for the model (1 min)");
        assert_eq!(events[0]["status"], "in_progress");
        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(events[2]["title"], "Waiting for the model (3 min)");
        assert_eq!(events[2]["status"], "in_progress");
        assert!(events
            .iter()
            .all(|event| event["toolCallId"] == events[0]["toolCallId"]));

        // A blank piece of text shows nothing, so the wait goes on.
        observe(&progress, &MessageContent::text("\n"));
        assert!(rx.try_recv().is_err());
        observe(&progress, &MessageContent::text("An answer"));
        let closed: Vec<_> = rx.try_iter().collect();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0]["status"], "completed");
        assert_eq!(closed[0]["title"], "Waited for the model (3 min)");
        wait(&progress, Duration::from_secs(59)).await;
        assert!(rx.try_recv().is_err(), "the wait counts from the answer");
    }

    /// Nothing answers a call the model sent badly, so it must not count as one that runs.
    #[tokio::test(start_paused = true)]
    async fn a_call_that_was_not_accepted_does_not_hide_the_wait_after_it() {
        let (progress, rx) = progress();
        let error = rmcp::model::ErrorData::invalid_params("bad", None);
        let rejected = MessageContent::tool_request("one", Err(error));
        assert_eq!(announced(&rejected)["status"], "failed");
        observe(&progress, &rejected);
        wait(&progress, Duration::from_secs(61)).await;
        assert_eq!(titles(&rx), ["Waiting for the model (1 min)"]);
        drop(progress);
        assert!(rx.try_iter().all(|event| event["toolCallId"] != "one"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_tool_and_a_stopped_turn_get_no_waiting_line() {
        let (progress, rx) = progress();
        observe(&progress, &request("one"));
        wait(&progress, Duration::from_secs(600)).await;
        assert!(rx.try_recv().is_err(), "the tool's own row says it runs");
        observe(&progress, &answered("one"));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut nothing = stream::pending::<()>();
        assert!(tokio::time::timeout(
            Duration::from_secs(600),
            progress.next(&mut nothing, &cancel)
        )
        .await
        .is_err());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_card_waits_for_the_person_and_shows_its_whole_input() {
        let (progress, rx) = progress();
        let rows = progress.rows();
        observe(&progress, &request("one"));
        let row = rows.open_card(
            "card",
            Some("one".into()),
            "Demo: Search".into(),
            "Needs approval: Demo: Search. It looks outside".into(),
            json!({"query": "all of it"}),
        );
        assert_eq!(row, "one");
        let asked: Vec<_> = rx.try_iter().collect();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0]["sessionUpdate"], "tool_call_update");
        assert_eq!(
            asked[0]["title"],
            "Needs approval: Demo: Search. It looks outside"
        );
        assert_eq!(asked[0]["rawInput"], json!({"query": "all of it"}));
        assert_eq!(asked[0]["status"], "pending");

        wait(&progress, Duration::from_secs(61 * 60)).await;
        let last = titles(&rx).pop().unwrap();
        assert_eq!(last, "Waiting for your approval (1 h 1 min)");
        rows.close_card("card", CardEnd::Allowed);
        assert_eq!(
            titles(&rx),
            ["Waited for your approval (1 h 1 min)", "Demo: Search"]
        );
        rows.close_card("card", CardEnd::Declined);
        assert!(rx.try_recv().is_err(), "a card closes once");
    }

    #[test]
    fn a_step_inside_a_script_gets_a_row_that_says_how_its_card_ended() {
        for (end, status, title) in [
            (CardEnd::Allowed, "completed", "Allowed: Demo: Write"),
            (CardEnd::Declined, "failed", "Declined: Demo: Write"),
            (CardEnd::Expired, "failed", "Expired: Demo: Write"),
        ] {
            let (progress, rx) = progress();
            let rows = progress.rows();
            let input = json!({"path": "a"});
            let row = rows.open_card("card", None, "Demo: Write".into(), "Asks".into(), input);
            assert_eq!(row, "card");
            rows.close_card("card", end);
            let events: Vec<_> = rx.try_iter().collect();
            assert_eq!(events[0]["sessionUpdate"], "tool_call");
            assert_eq!(events[0]["rawInput"], json!({"path": "a"}));
            assert_eq!(events[1]["status"], status);
            assert_eq!(events[1]["title"], title);
            drop(progress);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_turn_that_ends_closes_its_open_cards() {
        let (progress, rx) = progress();
        let rows = progress.rows();
        observe(&progress, &request("one"));
        rows.open_card(
            "a",
            Some("one".into()),
            "Search".into(),
            "Asks".into(),
            json!({}),
        );
        rows.open_card("b", None, "Write".into(), "Asks".into(), json!({}));
        let _ = rx.try_iter().count();
        drop(progress);
        let mut closed: Vec<_> = rx
            .try_iter()
            .map(|event| (event["title"].clone(), event["status"].clone()))
            .collect();
        closed.sort_by_key(|(title, _)| title.to_string());
        assert_eq!(
            closed,
            [
                (json!("Not run: Write"), json!("failed")),
                (json!("Search"), json!("failed"))
            ]
        );
    }

    #[test]
    fn calls_the_model_took_back_are_closed() {
        let (progress, rx) = progress();
        observe(&progress, &request("one"));
        progress.rows().retract(&["one".into(), "unknown".into()]);
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["status"], "failed");
    }
}
