//! TUI application state: the scrollback buffer, the input editor, scroll
//! position, status line, and the helpers that turn agent messages into styled
//! ratatui lines (with a lightweight markdown renderer).

use std::borrow::Cow;
use std::collections::VecDeque;

use biorouter::conversation::message::{Message, MessageContent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::session::a2ui;
use crate::session::completion::SLASH_COMMANDS;
use crate::session::executed_calls::{self, Part};

/// Slash commands only the TUI handles (its subagent pane). Kept out of
/// [`SLASH_COMMANDS`], which the classic CLI shares and which would then offer
/// commands it cannot run. [`App::ghost`] tries these after the shared list, so
/// a prefix both could complete still ghosts to the shared command.
pub(crate) const TUI_ONLY_SLASH_COMMANDS: &[&str] = &["/subagents", "/attach", "/decisions"];

/// Brand warm tan-brown accent (xterm-256 137 ≈ #af875f), Biorouter's light cream palette
pub const ACCENT: Color = Color::Indexed(137);
const DIM: Style = Style::new().add_modifier(Modifier::DIM);
/// Subtle slate fill behind the user's own messages so a turn the *user* sent is
/// instantly distinguishable from the agent's reply (Claude-Code-style block).
const USER_BG: Color = Color::Indexed(237);
const USER_FG: Color = Color::Indexed(252);

/// A modal asking the user to choose: a tool call's approval, or a dictionary row's review.
pub struct PermissionModal {
    /// The frame's title, before the scroll hint: [`TOOL_APPROVAL_TITLE`] or
    /// [`DICTIONARY_REVIEW_TITLE`].
    pub title: &'static str,
    pub prompt: Option<String>,
    pub options: Vec<ModalOption>,
    pub selected: usize,
    pub scroll: u16,
}

/// One option of a [`PermissionModal`]: its label, then a dim hint.
pub type ModalOption = (Cow<'static, str>, Cow<'static, str>);

/// The options of a modal whose labels are fixed text.
pub fn fixed_options(options: &[(&'static str, &'static str)]) -> Vec<ModalOption> {
    options
        .iter()
        .map(|(label, hint)| (Cow::Borrowed(*label), Cow::Borrowed(*hint)))
        .collect()
}

/// The title of a tool call's approval.
pub const TOOL_APPROVAL_TITLE: &str = "Tool approval";
/// The title of `/dictionary review`, which is not a tool approval.
pub const DICTIONARY_REVIEW_TITLE: &str = "Dictionary review";
/// How many of a turn's replies [`App::turn_replies`] keeps.
const MAX_TURN_REPLIES: usize = 8;

/// The title of the question `/compact` asks first.
pub const COMPACT_TITLE: &str = "Compact chat";

/// What category a completion entry is (drives its colored tag in the popup).
#[derive(Clone, Copy, PartialEq)]
pub enum CompletionKind {
    Command,
    Skill,
    Extension,
    Knowledge,
}

impl CompletionKind {
    pub fn tag(self) -> &'static str {
        match self {
            CompletionKind::Command => "cmd",
            CompletionKind::Skill => "skill",
            CompletionKind::Extension => "ext",
            CompletionKind::Knowledge => "kb",
        }
    }
}

/// One entry in the slash-command / reference popup.
#[derive(Clone)]
pub struct CompletionItem {
    /// Shown in the list, e.g. `/help` or `clinvar-lookup`.
    pub label: String,
    pub description: String,
    /// What replaces the input buffer when the entry is accepted.
    pub insert: String,
    /// Lowercase text the typed query is matched against.
    pub filter: String,
    pub kind: CompletionKind,
}

/// Live popup state: which catalog entries currently match, and the highlight.
pub struct Completion {
    pub matches: Vec<usize>,
    pub selected: usize,
    pub start: usize,
}

/// One-line status info shown above the input box.
#[derive(Clone, Default)]
pub struct StatusInfo {
    pub provider: String,
    pub model: String,
    pub workdir: String,
    pub skills: usize,
    pub extensions: usize,
    pub knowledge_bases: usize,
    /// Tokens used so far this session, and the model's context window.
    pub used_tokens: usize,
    pub context_limit: usize,
    /// DR-33: why this chat is public when its decision models made a private
    /// model's chat public (`public because monitor "Done" uses joey-1 ·
    /// Baseten`), shown after the model on the first line; `None` otherwise.
    pub privacy_reason: Option<String>,
    /// Whether this chat is classified private, read from its row at start
    /// and after each turn: the status line then shows a lock marker, as the
    /// classic banner's privacy row says it (W1-28).
    pub private: bool,
}

pub struct App {
    /// Rendered history, one styled line per entry (newest at the end).
    pub scrollback: Vec<Line<'static>>,
    /// Current input buffer (may contain `\n` for multi-line input).
    pub input: String,
    /// Cursor position as a byte offset into `input`.
    pub cursor: usize,
    #[cfg(feature = "dictation")]
    pub dictation: Option<crate::dictation::frontend::Frontend>,
    #[cfg(feature = "dictation")]
    pub dictation_status: Option<String>,
    #[cfg(feature = "dictation")]
    pub dictation_available: bool,
    #[cfg(feature = "dictation")]
    pub dictation_session: Option<String>,
    #[cfg(feature = "dictation")]
    pub dictation_agent: Option<std::sync::Arc<biorouter::agents::Agent>>,
    #[cfg(feature = "dictation")]
    pub dictation_state: crate::dictation::frontend::FrontendSession,
    #[cfg(feature = "dictation")]
    pub dictated_spans: Vec<crate::dictation::frontend::DictatedSpan>,
    #[cfg(feature = "dictation")]
    pub submitted_spans: VecDeque<(
        String,
        String,
        Vec<crate::dictation::frontend::DictatedSpan>,
    )>,
    #[cfg(feature = "dictation")]
    pub dictation_anchor: Option<(usize, String)>,
    /// Selection anchor as a byte offset. When it differs from `cursor`, the
    /// selected range is the byte range between them.
    pub selection_anchor: Option<usize>,
    pub mouse_selecting: bool,
    pub last_input_inner: Option<Rect>,
    pub last_input_text_width: usize,
    /// Past submissions for Up/Down recall.
    pub history: Vec<String>,
    pub hist_idx: Option<usize>,
    /// Lines scrolled up from the bottom (0 = pinned to the latest output).
    pub scroll: u16,
    pub status: StatusInfo,
    /// Active "thinking" spinner message, or `None` when idle.
    pub thinking: Option<String>,
    pub spin: usize,
    pub modal: Option<PermissionModal>,
    pub should_quit: bool,
    /// Last rendered history-viewport height, for page scrolling.
    pub last_viewport_h: u16,
    pub last_total_lines: usize,
    /// Cache of draw_history's wrapped-line total, keyed by a cheap content
    /// signature (scrollback length, viewport width, in-progress stream length).
    /// Skips the O(content) unicode re-measure on redraws where nothing changed
    /// (e.g. spinner-tick redraws during streaming). (sb_len, width, stream_len, total)
    pub(super) wrap_cache: Option<(usize, u16, usize, u16)>,
    /// Full set of completable commands / references (built once at startup).
    pub catalog: Vec<CompletionItem>,
    /// Active completion popup, recomputed as the input changes.
    pub completion: Option<Completion>,
    /// Set when the user presses Esc; suppresses the popup until the next edit.
    pub completion_dismissed: bool,
    /// Submissions typed while a response was streaming, sent in order once the
    /// current turn finishes (lets the user keep typing instead of being locked
    /// out while the agent works).
    pub queued: VecDeque<String>,
    /// Live token-streaming state: the in-progress assistant text, its response
    /// id, and the scrollback index where its preview begins — so each delta
    /// re-renders in place and the finished text commits as proper Markdown.
    pub stream_text: String,
    stream_preview: String,
    stream_projector: biorouter_mcp::a2ui::TextProjector,
    pub(super) views: a2ui::ToolCalls,
    pub stream_id: Option<String>,
    pub stream_start: Option<usize>,
    /// BR-53: set when `stream_text` grew since the preview was last rendered.
    /// A delta only appends + flags this; the expensive Markdown re-render
    /// (`render_stream_if_dirty`) is deferred to the next draw, which the reply
    /// loop caps at ~60 fps — so a fast token stream stops re-parsing the whole
    /// message on every token (O(n²) → O(n) per frame).
    pub stream_dirty: bool,
    /// Scrollback range `[start, start+len)` of the MOST RECENT tool result's
    /// preview lines. When the next tool call starts, that block is collapsed to a
    /// one-line summary so old tool output doesn't bury the conversation — only the
    /// current tool result stays expanded. `None` when there's no collapsible block
    /// (or in debug mode, where full output is kept).
    pub last_tool_result: Option<(usize, usize)>,
    /// This chat's subagents: the pane's model, visibility, focus, selection.
    pub subagents: super::subagents::SubagentPane,
    /// A subagent's chat shown read-only in place of the history, if open.
    pub child: Option<Box<super::subagents::ChildView>>,
    /// The questions a tool waits on, answered in the message box.
    pub questions: super::question::Questions,
    /// The `/decisions` overlay, while open.
    pub decisions: Option<super::decisions::DecisionsOverlay>,
    /// Decision-log rows of decision-chat replies, read before the reply is
    /// drawn so it renders as a card ([`App::push_message`]).
    pub decision_records:
        std::collections::HashMap<String, biorouter::decision::log::DecisionRecord>,
    /// Spawn requests drawn whose result has not been drawn yet, by request id.
    /// A tool response carries no tool name, so this is how a refused spawn is
    /// told from any other failure (owner decision 4). Bounded as the
    /// line-oriented renderer's list is.
    pub pending_spawn_calls: Vec<String>,
    /// `execute_code` requests drawn whose result has not been drawn yet, by
    /// request id: only such a result is read for the calls its script ran
    /// (issue #525), as the line-oriented renderer reads it.
    pub pending_execute_code_calls: Vec<String>,
    /// The letter Ctrl inserts a newline with: J, or the letter
    /// `BIOROUTER_CLI_NEWLINE_KEY` names, read once at start
    /// (`configure_newline_key` in the parent module), so the TUI and the
    /// classic REPL take the same key and a test sets it without the
    /// environment.
    pub newline_key: char,
    /// The replies this turn committed, newest last and at most
    /// [`MAX_TURN_REPLIES`], so a turn's error frame can tell whether a reply
    /// already said its failure.
    pub turn_replies: Vec<String>,
}

impl App {
    pub fn new(status: StatusInfo) -> Self {
        Self {
            scrollback: Vec::new(),
            input: String::new(),
            cursor: 0,
            #[cfg(feature = "dictation")]
            dictation: None,
            #[cfg(feature = "dictation")]
            dictation_status: None,
            #[cfg(feature = "dictation")]
            dictation_available: false,
            #[cfg(feature = "dictation")]
            dictation_session: None,
            #[cfg(feature = "dictation")]
            dictation_agent: None,
            #[cfg(feature = "dictation")]
            dictation_state: Default::default(),
            #[cfg(feature = "dictation")]
            dictated_spans: Vec::new(),
            #[cfg(feature = "dictation")]
            submitted_spans: VecDeque::new(),
            #[cfg(feature = "dictation")]
            dictation_anchor: None,
            selection_anchor: None,
            mouse_selecting: false,
            last_input_inner: None,
            last_input_text_width: 1,
            history: Vec::new(),
            hist_idx: None,
            scroll: 0,
            status,
            thinking: None,
            spin: 0,
            modal: None,
            should_quit: false,
            last_viewport_h: 0,
            last_total_lines: 0,
            wrap_cache: None,
            catalog: Vec::new(),
            completion: None,
            completion_dismissed: false,
            queued: VecDeque::new(),
            stream_text: String::new(),
            stream_preview: String::new(),
            stream_projector: Default::default(),
            views: Default::default(),
            stream_id: None,
            stream_start: None,
            stream_dirty: false,
            last_tool_result: None,
            subagents: super::subagents::SubagentPane::default(),
            child: None,
            questions: Default::default(),
            decisions: None,
            decision_records: std::collections::HashMap::new(),
            pending_spawn_calls: Vec::new(),
            pending_execute_code_calls: Vec::new(),
            newline_key: 'j',
            turn_replies: Vec::new(),
        }
    }

    // ── live token streaming ─────────────────────────────────────────────────

    /// Append a streamed assistant-text delta. The delta is only buffered and
    /// the preview marked dirty; the Markdown re-render (which reparses the whole
    /// in-progress message) is deferred to [`Self::render_stream_if_dirty`],
    /// which the reply loop drives at most ~60 fps. A new response id while one
    /// is in flight commits the prior.
    pub fn stream_delta(&mut self, id: Option<String>, delta: &str) {
        if self.stream_start.is_some() && id.is_some() && self.stream_id != id {
            self.stream_commit();
        }
        if self.stream_start.is_none() {
            self.push_blank();
            self.stream_start = Some(self.scrollback.len());
            self.stream_id = id;
            self.stream_text.clear();
            self.stream_preview.clear();
            self.stream_projector = Default::default();
        }
        self.stream_text.push_str(delta);
        self.stream_preview
            .push_str(&self.stream_projector.push(delta));
        self.stream_dirty = true;
        self.scroll = 0; // follow the latest output
    }

    /// Re-render the in-progress streamed preview as Markdown, in place, if a
    /// delta has landed since the last render. Called from `draw` so the reparse
    /// happens once per drawn frame instead of once per streamed token (a
    /// finished structure still snaps into shape as it completes). No-op when
    /// nothing is streaming or nothing changed.
    pub fn render_stream_if_dirty(&mut self) {
        if !self.stream_dirty {
            return;
        }
        self.stream_dirty = false;
        if let Some(start) = self.stream_start {
            self.scrollback.truncate(start);
            for line in md_lines(&self.stream_preview) {
                self.scrollback.push(line);
            }
        }
    }

    /// Finalize the streamed message into permanent scrollback. Returns the full
    /// text when non-empty assistant text was streamed (for the session mirror).
    pub fn stream_commit(&mut self) -> Option<String> {
        self.commit_stream_with(md_lines)
    }

    /// [`Self::stream_commit`] without the Markdown pass, for text that is
    /// an error's words rather than a reply's prose: `sk-fake-****real` is a
    /// masked key, not markup (W1-26).
    pub fn stream_commit_plain(&mut self) -> Option<String> {
        self.commit_stream_with(plain_lines)
    }

    fn commit_stream_with(&mut self, render: fn(&str) -> Vec<Line<'static>>) -> Option<String> {
        let start = self.stream_start.take()?;
        self.stream_id = None;
        self.stream_dirty = false;
        self.scrollback.truncate(start);
        let text = std::mem::take(&mut self.stream_text);
        if text.trim().is_empty() {
            return None;
        }
        self.stream_preview
            .push_str(&self.stream_projector.finish());
        for line in render(&std::mem::take(&mut self.stream_preview)) {
            self.push_line(line);
        }
        // A subagent's chat is drawn with an `App` too and is never cleared
        // per turn, so the list keeps only the newest few.
        if self.turn_replies.len() >= MAX_TURN_REPLIES {
            self.turn_replies.remove(0);
        }
        self.turn_replies.push(text.clone());
        Some(text)
    }

    pub fn set_catalog(&mut self, items: Vec<CompletionItem>) {
        self.catalog = items;
    }

    // ── completion popup ────────────────────────────────────────────────────

    pub fn completion_active(&self) -> bool {
        self.completion.is_some()
    }

    /// Recompute the popup from the current input. The popup opens whenever the
    /// buffer is a single `/`-prefixed token (no space yet); typing just `/`
    /// lists everything.
    pub fn refresh_completion(&mut self) {
        self.completion = None;
        // An answer is words, never a command.
        if self.completion_dismissed || self.questions.asking().is_some() {
            return;
        }
        let before_cursor = self.input.get(..self.cursor).unwrap_or(&self.input);
        let Some(start) = before_cursor.rfind('/') else {
            return;
        };
        if start > 0 {
            let prev = before_cursor.get(..start).unwrap_or("").chars().next_back();
            if !prev.is_some_and(|ch| ch.is_whitespace()) {
                return;
            }
        }
        let token = before_cursor.get(start..).unwrap_or("");
        if token.chars().any(|ch| ch.is_whitespace()) {
            return;
        }
        let q = token.strip_prefix('/').unwrap_or(token).to_lowercase();
        let mut matches: Vec<usize> = self
            .catalog
            .iter()
            .enumerate()
            .filter(|(_, it)| q.is_empty() || it.filter.contains(&q))
            .map(|(i, _)| i)
            .collect();
        // Prefix matches first, then by kind order, then alphabetically.
        matches.sort_by(|&a, &b| {
            let ia = &self.catalog[a];
            let ib = &self.catalog[b];
            let pa = u8::from(!ia.filter.starts_with(&q));
            let pb = u8::from(!ib.filter.starts_with(&q));
            pa.cmp(&pb)
                .then((ia.kind as u8).cmp(&(ib.kind as u8)))
                .then(ia.label.cmp(&ib.label))
        });
        if !matches.is_empty() {
            self.completion = Some(Completion {
                matches,
                selected: 0,
                start,
            });
        }
    }

    pub fn completion_move(&mut self, delta: i32) {
        if let Some(c) = &mut self.completion {
            let n = c.matches.len() as i32;
            if n > 0 {
                c.selected = (((c.selected as i32 + delta) % n + n) % n) as usize;
            }
        }
    }

    /// Apply the highlighted entry to the input buffer. Returns true if applied.
    pub fn completion_accept(&mut self) -> bool {
        let completion = self.completion.as_ref().and_then(|c| {
            let insert = c
                .matches
                .get(c.selected)
                .and_then(|&i| self.catalog.get(i))
                .map(|it| it.insert.clone())?;
            Some((c.start, insert))
        });
        if let Some((start, insert)) = completion {
            #[cfg(feature = "dictation")]
            self.dictated_spans.clear();
            self.input.replace_range(start..self.cursor, &insert);
            self.cursor = start + insert.len();
            self.completion = None;
            return true;
        }
        false
    }

    /// Whether the whole input is already, letter for letter, the slash
    /// command the popup has highlighted (`/compact` typed out). Enter then
    /// runs it, as it would with no popup open, instead of accepting the
    /// entry and asking for a second Enter.
    pub fn completion_is_typed_command(&self) -> bool {
        let Some(c) = self.completion.as_ref() else {
            return false;
        };
        c.matches
            .get(c.selected)
            .and_then(|&i| self.catalog.get(i))
            .is_some_and(|item| {
                item.kind == CompletionKind::Command && item.label == self.input.trim()
            })
    }

    pub fn dismiss_completion(&mut self) {
        self.completion = None;
        self.completion_dismissed = true;
    }

    // ── scrollback ──────────────────────────────────────────────────────────

    pub fn push_line(&mut self, line: Line<'static>) {
        self.scrollback.push(line);
        self.scroll = 0; // follow the latest output
    }

    pub fn push_blank(&mut self) {
        if !matches!(self.scrollback.last(), Some(l) if l.spans.is_empty()) {
            self.push_line(Line::default());
        }
    }

    pub fn push_raw<S: Into<String>>(&mut self, s: S, style: Style) {
        self.push_line(Line::from(Span::styled(s.into(), style)));
    }

    /// Append the user's submitted text as a left-barred, softly-shaded block so
    /// it reads as clearly the user's own turn (vs. the agent's plain reply).
    pub fn push_user(&mut self, text: &str) {
        self.push_blank();
        let bar = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);
        let body = Style::new().fg(USER_FG).bg(USER_BG);
        for raw in text.lines() {
            self.push_line(Line::from(vec![
                Span::styled("▌ ", bar),
                // Trailing space extends the shading a touch past the text.
                Span::styled(format!("{} ", raw), body),
            ]));
        }
        self.push_blank();
    }

    pub fn push_note(&mut self, text: &str) {
        self.push_line(Line::from(Span::styled(
            text.to_string(),
            Style::new().fg(Color::Yellow),
        )));
    }

    pub fn push_error(&mut self, text: &str) {
        self.push_blank();
        // Red is rare (design.md 9.14): the bold "error:" says what this is, and the
        // message keeps the terminal's own ink. A failed request is rarely an alarm.
        self.push_line(Line::from(vec![
            Span::styled("error: ", Style::new().add_modifier(Modifier::BOLD)),
            Span::raw(text.to_string()),
        ]));
    }

    /// Draw `message` as decision activity when it is some, and say whether
    /// it was. Decision activity never adds one row per call: a turn's
    /// decision marker (`metadata.decision_summary`) is one line per origin,
    /// and a decision-chat reply (`metadata.decision_id`) is a small card when
    /// its log row has been read, else (`false`) its readable text.
    fn push_decision_message(&mut self, message: &Message) -> bool {
        if let Some(marker) = &message.metadata.decision_summary {
            if !marker.items.is_empty() {
                self.push_blank();
                for line in super::decisions::marker_lines(marker) {
                    self.push_line(line);
                }
            }
            return true;
        }
        let Some(record) = message
            .metadata
            .decision_id
            .as_ref()
            .and_then(|id| self.decision_records.get(id))
            .cloned()
        else {
            return false;
        };
        self.push_blank();
        for line in super::decisions::card_lines(&record) {
            self.push_line(line);
        }
        true
    }

    /// Render an agent message into the scrollback.
    pub fn push_message(&mut self, message: &Message, debug: bool) {
        if !message.is_user_visible() || self.push_decision_message(message) {
            return;
        }
        // The message itself is JSON for the model.
        if let Some(result) = biorouter::agents::subagent_result::result_line(message) {
            // The results of one stage are one list.
            let last = self.scrollback.last().map(Line::to_string);
            if !last.is_some_and(|line| line.starts_with("Subagent ")) {
                self.push_blank();
            }
            return result.lines().for_each(|line| self.push_note(line));
        }
        let role = a2ui::tool_role(message);
        for content in a2ui::content(message) {
            match content.as_ref() {
                MessageContent::Text(t) => {
                    if !t.text.trim().is_empty() {
                        self.push_blank();
                        for line in md_lines(&t.text) {
                            self.push_line(line);
                        }
                    }
                }
                MessageContent::ToolRequest(req) => self.push_tool_request(role, req),
                MessageContent::ToolResponse(resp) => self.push_tool_response(role, resp, debug),
                MessageContent::SystemNotification(note)
                    if note.notification_type
                        == biorouter::conversation::message::SystemNotificationType::InlineMessage
                        && !note.msg.trim().is_empty() =>
                {
                    self.push_blank();
                    for line in note.msg.lines() {
                        self.push_note(line);
                    }
                }
                MessageContent::Thinking(t) => {
                    if std::env::var("BIOROUTER_CLI_SHOW_THINKING").is_ok() {
                        self.push_line(Line::from(Span::styled(
                            "thinking".to_string(),
                            DIM.add_modifier(Modifier::ITALIC),
                        )));
                        for l in t.thinking.lines() {
                            self.push_line(Line::from(Span::styled(l.to_string(), DIM)));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn push_tool_response(
        &mut self,
        role: Option<&rmcp::model::Role>,
        resp: &biorouter::conversation::message::ToolResponse,
        debug: bool,
    ) {
        let matched = self.views.take(role, resp);
        let was_spawn_call =
            crate::session::output::forget_pending_call(&mut self.pending_spawn_calls, &resp.id);
        let was_execute_code_call = crate::session::output::forget_pending_call(
            &mut self.pending_execute_code_calls,
            &resp.id,
        );
        if let Err(error) = &resp.tool_result {
            self.push_spawn_refusal_hint(was_spawn_call, &error.to_string());
        }
        if let Ok(result) = &resp.tool_result {
            // What the script really ran (issue #525), above its
            // output and outside the block the next call collapses.
            if was_execute_code_call {
                self.push_executed_calls(result, debug);
            }
            let start = self.scrollback.len();
            let mut has_artifact = false;
            let failed = result.is_error == Some(true);
            for item in a2ui::items(result, matched, |_| true) {
                let c = match item {
                    a2ui::Item::Summary(summary) => {
                        has_artifact = true;
                        for line in summary.lines() {
                            self.push_line(Line::from(Span::styled(line.to_owned(), DIM)));
                        }
                        continue;
                    }
                    a2ui::Item::Other(c) => c,
                };
                // The TUI surfaces artifact HTML and launch targets as
                // browser URLs instead of attempting an inline panel.
                if let Some(note) = crate::session::output::artifact_note_from_content(c) {
                    has_artifact = true;
                    self.push_artifact_note(&note);
                    continue;
                }
                if c.audience()
                    .is_some_and(|audience| !audience.contains(&rmcp::model::Role::User))
                {
                    continue;
                }
                if let Some(text) = c.as_text() {
                    let preview = tool_output_preview(&text.text, debug, failed);
                    for l in preview.lines() {
                        self.push_line(Line::from(Span::styled(l.to_string(), DIM)));
                    }
                }
            }
            let launch_notes = crate::session::output::app_launch_notes(result);
            has_artifact |= !launch_notes.is_empty();
            for note in launch_notes {
                self.push_artifact_note(&note);
            }
            // Remember this block so the NEXT tool call can collapse it.
            // Skip in debug (full output is intentionally kept there).
            let count = self.scrollback.len() - start;
            self.last_tool_result =
                (!debug && !has_artifact && count > 1).then_some((start, count));
        }
    }

    /// A tool call: its header and arguments. A spawn or `execute_code` call is
    /// remembered by id, because its result carries no tool name and is drawn
    /// with lines no other tool's result gets.
    fn push_tool_request(
        &mut self,
        role: Option<&rmcp::model::Role>,
        req: &biorouter::conversation::message::ToolRequest,
    ) {
        let display = self.views.request(role, req);
        if display == a2ui::RequestDisplay::Ignore {
            return;
        }
        let Ok(call) = &req.tool_call else {
            return;
        };
        if crate::session::output::is_spawn_tool_name(&call.name) {
            crate::session::output::remember_pending_call(&mut self.pending_spawn_calls, &req.id);
        }
        if executed_calls::is_execute_code_tool_name(&call.name) {
            crate::session::output::remember_pending_call(
                &mut self.pending_execute_code_calls,
                &req.id,
            );
        }
        self.push_tool_header(&call.name);
        if display == a2ui::RequestDisplay::Surface {
            return;
        }
        if let Some(args) = &call.arguments {
            // #525: the model writes these (an `execute_code` call's graph
            // labels and script among them), so they are shown as the calls
            // the script ran are: credentials withheld, control and invisible
            // characters dropped.
            let arguments = serde_json::Value::Object(args.clone()).to_string();
            match executed_calls::call_arguments(&arguments) {
                executed_calls::CallArguments::Fields(fields) => {
                    for (name, value) in fields {
                        self.push_line(Line::from(vec![
                            Span::styled(format!("    {name}: "), DIM),
                            Span::raw(truncate_lines(&value, 1)),
                        ]));
                    }
                }
                executed_calls::CallArguments::Text(text) => {
                    self.push_line(Line::from(vec![
                        Span::styled("    arguments: ".to_string(), DIM),
                        Span::raw(truncate_lines(&text, 1)),
                    ]));
                }
            }
        }
    }

    /// The calls an `execute_code` script ran, from its result's records: one
    /// line per call, or every argument in full with `debug`.
    fn push_executed_calls(&mut self, result: &rmcp::model::CallToolResult, debug: bool) {
        let Some(calls) = executed_calls::executed_calls(result) else {
            return;
        };
        for line in executed_calls::display_lines(&calls, debug) {
            let mut spans = vec![Span::raw(" ".repeat(line.indent))];
            for (part, text) in line.spans {
                let style = match part {
                    Part::Heading | Part::Note | Part::Name => DIM,
                    Part::Tool => Style::new().add_modifier(Modifier::BOLD),
                    Part::Value => Style::new(),
                };
                spans.push(Span::styled(text, style));
            }
            self.push_line(Line::from(spans));
        }
    }

    /// Owner decision 4: under a private chat's refused public subagent (DR-19)
    /// the person reads the line the desktop card and the line-oriented
    /// terminal add. This view draws no failed tool's text, so the refusal's
    /// opening sentence goes first, to say what the line is about. Neither is
    /// part of the tool result, so the model never reads them.
    fn push_spawn_refusal_hint(&mut self, was_spawn_call: bool, error_text: &str) {
        let Some(line) =
            crate::session::output::spawn_refusal_person_line(was_spawn_call, error_text)
        else {
            return;
        };
        self.push_line(Line::from(Span::styled(
            format!(
                "    {}.",
                biorouter::agents::subagent_tool::PUBLIC_CHILD_REFUSAL_OPENING
            ),
            DIM,
        )));
        self.push_note(&format!("    {line}"));
    }

    /// Collapse the previous tool result's preview into a one-line summary so the
    /// conversation stays readable as tool calls pile up (only the current result
    /// stays expanded). Adjusts the live-stream anchor if it sits after the block.
    fn collapse_last_tool_result(&mut self) {
        let Some((start, len)) = self.last_tool_result.take() else {
            return;
        };
        if len < 2 || start + len > self.scrollback.len() {
            return;
        }
        let summary = Line::from(Span::styled(
            format!("    ⋯ {len} lines of tool output collapsed (scroll up to review)"),
            DIM,
        ));
        self.scrollback
            .splice(start..start + len, std::iter::once(summary));
        if let Some(s) = self.stream_start.as_mut() {
            if *s >= start + len {
                *s -= len - 1;
            }
        }
    }

    fn push_artifact_note(&mut self, note: &crate::session::output::ArtifactNote) {
        self.push_line(Line::from(vec![
            Span::styled("◆ ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("Artifact: {}", note.title),
                Style::new().add_modifier(Modifier::BOLD),
            ),
        ]));
        if let Some(url) = &note.browser_url {
            self.push_line(Line::from(Span::styled(
                format!("    open in a browser: {url}"),
                DIM,
            )));
        }
    }

    fn push_tool_header(&mut self, name: &str) {
        // A new tool call begins → the previous tool result is now "passed";
        // collapse it so only the current result stays expanded.
        self.collapse_last_tool_result();
        let parts: Vec<&str> = name.rsplit("__").collect();
        let tool = parts.first().copied().unwrap_or("tool");
        let ns = parts
            .split_first()
            .map(|(_, s)| s.iter().rev().copied().collect::<Vec<_>>().join("__"))
            .unwrap_or_default();
        self.push_blank();
        // An explicit, accented "tool call" badge so it's unmistakable that the
        // model is invoking a tool — simple but clearly indicative.
        let mut spans = vec![
            Span::styled(
                "▸ tool call ",
                Style::new()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                tool.to_string(),
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
        ];
        if !ns.is_empty() {
            spans.push(Span::styled(format!("  · {}", ns), DIM));
        }
        self.push_line(Line::from(spans));
    }

    // ── input editing ─────────────────────────────────────────────────────

    pub fn insert_char(&mut self, c: char) {
        self.delete_selection();
        #[cfg(feature = "dictation")]
        {
            let mut encoded = [0; 4];
            self.map_dictation_edit(self.cursor, self.cursor, c.encode_utf8(&mut encoded));
        }
        self.input.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.hist_idx = None;
        self.completion_dismissed = false;
    }

    #[cfg(feature = "dictation")]
    pub fn start_dictation(&mut self) {
        if self.dictation.is_some() {
            return;
        }
        self.dictation_anchor = Some((self.cursor, self.input.clone()));
        self.dictation_status = Some(crate::dictation::messages::LINE_STARTING.to_string());
        self.dictation = Some(crate::dictation::frontend::Frontend::start(
            self.dictation_session.clone(),
            self.dictation_agent.clone(),
            self.dictation_state.clone(),
        ));
    }

    #[cfg(feature = "dictation")]
    pub fn stop_dictation(&mut self) {
        if let Some(frontend) = &self.dictation {
            frontend.stop();
        }
        self.dictation_status = Some(crate::dictation::messages::line_transcribing(0));
    }

    #[cfg(feature = "dictation")]
    pub fn retry_dictation(&mut self) {
        self.dictation_anchor = Some((self.cursor, self.input.clone()));
        self.dictation_status = Some(crate::dictation::messages::line_transcribing(0));
        self.dictation = Some(crate::dictation::frontend::Frontend::retry(
            self.dictation_session.clone(),
            self.dictation_agent.clone(),
            self.dictation_state.clone(),
        ));
    }

    #[cfg(feature = "dictation")]
    pub fn cancel_dictation(&mut self) {
        if let Some(frontend) = self.dictation.take() {
            frontend.cancel();
        }
        self.dictation_anchor = None;
        self.dictation_status = None;
    }

    #[cfg(feature = "dictation")]
    pub fn insert_transcript(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let anchor = self.dictation_anchor.take();
        let at = match anchor {
            Some((cursor, original)) if self.input == original => cursor,
            _ => self.cursor,
        };
        let (left, right) = self.input.split_at(at);
        let separator = if left.chars().next_back().is_some_and(|c| !c.is_whitespace()) {
            " "
        } else {
            ""
        };
        let left = format!("{left}{separator}");
        let right = right.to_string();
        self.map_dictation_edit(at, at, &format!("{separator}{text}"));
        self.input.insert_str(at, &format!("{separator}{text}"));
        if self.dictated_spans.len() == 16 {
            self.dictated_spans.remove(0);
        }
        self.dictated_spans.push(
            crate::dictation::frontend::DictatedSpan::new(left, text.to_string(), right)
                .at_range(at + separator.len(), at + separator.len() + text.len()),
        );
        self.cursor = at + separator.len() + text.len();
        self.selection_anchor = None;
        self.dictation_status = None;
        self.dictation = None;
        self.refresh_completion();
    }

    #[cfg(feature = "dictation")]
    pub fn stage_submission(&mut self, text: &str) {
        self.submitted_spans.push_back((
            text.to_string(),
            self.input.clone(),
            std::mem::take(&mut self.dictated_spans),
        ));
    }

    #[cfg(feature = "dictation")]
    fn map_dictation_edit(&mut self, start: usize, end: usize, inserted: &str) {
        for span in &mut self.dictated_spans {
            span.map_edit_text(start, end, inserted);
        }
    }

    #[cfg(feature = "dictation")]
    pub fn take_submission(
        &mut self,
        text: &str,
    ) -> Option<(String, Vec<crate::dictation::frontend::DictatedSpan>)> {
        match self.submitted_spans.front() {
            Some((queued, _, _)) if queued == text => self
                .submitted_spans
                .pop_front()
                .map(|(_, raw, spans)| (raw, spans)),
            _ => None,
        }
    }

    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    /// Insert pasted text at the cursor as a single edit. Embedded newlines stay
    /// literal (they do NOT submit), so multi-line pastes compose correctly.
    pub fn paste(&mut self, text: &str) {
        let clean = Self::normalize_pasted_text(text);
        self.delete_selection();
        #[cfg(feature = "dictation")]
        self.map_dictation_edit(self.cursor, self.cursor, &clean);
        self.input.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
        self.hist_idx = None;
        self.completion_dismissed = false;
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let prev = self
            .input
            .get(..self.cursor)
            .and_then(|s| s.char_indices().next_back())
            .map(|(i, _)| i)
            .unwrap_or(0);
        #[cfg(feature = "dictation")]
        self.map_dictation_edit(prev, self.cursor, "");
        self.input.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        self.hist_idx = None;
        self.completion_dismissed = false;
    }

    pub fn delete_forward(&mut self) {
        if self.delete_selection() {
            return;
        }
        let Some(c) = self.input.get(self.cursor..).and_then(|s| s.chars().next()) else {
            return;
        };
        #[cfg(feature = "dictation")]
        self.map_dictation_edit(self.cursor, self.cursor + c.len_utf8(), "");
        self.input
            .replace_range(self.cursor..self.cursor + c.len_utf8(), "");
        self.hist_idx = None;
        self.completion_dismissed = false;
    }

    pub fn move_left_extending(&mut self, extend: bool) {
        if !extend {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.clear_selection();
                return;
            }
            self.clear_selection();
        } else {
            self.ensure_selection_anchor();
        }
        if let Some((i, _)) = self
            .input
            .get(..self.cursor)
            .and_then(|s| s.char_indices().next_back())
        {
            self.cursor = i;
        }
        self.normalize_selection();
    }

    pub fn move_right_extending(&mut self, extend: bool) {
        if !extend {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.clear_selection();
                return;
            }
            self.clear_selection();
        } else {
            self.ensure_selection_anchor();
        }
        if let Some(c) = self.input.get(self.cursor..).and_then(|s| s.chars().next()) {
            self.cursor += c.len_utf8();
        }
        self.normalize_selection();
    }

    pub fn move_home_extending(&mut self, extend: bool) {
        if extend {
            self.ensure_selection_anchor();
        } else {
            self.clear_selection();
        }
        self.cursor = self
            .input
            .get(..self.cursor)
            .and_then(|s| s.rfind('\n'))
            .map(|i| i + 1)
            .unwrap_or(0);
        self.normalize_selection();
    }

    pub fn move_end_extending(&mut self, extend: bool) {
        if extend {
            self.ensure_selection_anchor();
        } else {
            self.clear_selection();
        }
        self.cursor = self
            .input
            .get(self.cursor..)
            .and_then(|s| s.find('\n'))
            .map(|i| self.cursor + i)
            .unwrap_or(self.input.len());
        self.normalize_selection();
    }

    pub fn set_cursor(&mut self, cursor: usize, extend: bool) {
        let cursor = self.snap_to_char_boundary(cursor.min(self.input.len()));
        if extend {
            self.ensure_selection_anchor();
        } else {
            self.clear_selection();
        }
        self.cursor = cursor;
        self.normalize_selection();
    }

    pub fn start_mouse_selection(&mut self, cursor: usize) {
        let cursor = self.snap_to_char_boundary(cursor.min(self.input.len()));
        self.cursor = cursor;
        self.selection_anchor = Some(cursor);
        self.mouse_selecting = true;
        self.hist_idx = None;
    }

    pub fn drag_mouse_selection(&mut self, cursor: usize) {
        if self.mouse_selecting {
            self.cursor = self.snap_to_char_boundary(cursor.min(self.input.len()));
            self.normalize_selection();
        }
    }

    pub fn finish_mouse_selection(&mut self) {
        self.mouse_selecting = false;
        self.normalize_selection();
    }

    pub fn select_all(&mut self) {
        if self.input.is_empty() {
            self.clear_selection();
            return;
        }
        self.selection_anchor = Some(0);
        self.cursor = self.input.len();
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        Some(self.input.get(start..end).unwrap_or_default().to_string())
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let selected = self.selected_text()?;
        self.delete_selection();
        Some(selected)
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        if anchor == self.cursor {
            return None;
        }
        Some(if anchor < self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        })
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        #[cfg(feature = "dictation")]
        self.map_dictation_edit(start, end, "");
        self.input.replace_range(start..end, "");
        self.cursor = start;
        self.clear_selection();
        self.hist_idx = None;
        self.completion_dismissed = false;
        true
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.mouse_selecting = false;
    }

    fn ensure_selection_anchor(&mut self) {
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(self.cursor);
        }
    }

    fn normalize_selection(&mut self) {
        if self.selection_anchor == Some(self.cursor) {
            self.selection_anchor = None;
        }
    }

    fn snap_to_char_boundary(&self, mut cursor: usize) -> usize {
        while cursor > 0 && !self.input.is_char_boundary(cursor) {
            cursor -= 1;
        }
        cursor
    }

    pub fn clear_input(&mut self) {
        self.input.clear();
        #[cfg(feature = "dictation")]
        self.dictated_spans.clear();
        self.cursor = 0;
        self.clear_selection();
        self.hist_idx = None;
        self.completion = None;
        self.completion_dismissed = false;
    }

    /// Replace the input with a value from history recall.
    pub fn set_input(&mut self, s: String) {
        #[cfg(feature = "dictation")]
        self.dictated_spans.clear();
        self.cursor = s.len();
        self.input = s;
        self.clear_selection();
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let idx = match self.hist_idx {
            Some(0) => 0,
            Some(i) => i - 1,
            None => self.history.len() - 1,
        };
        self.hist_idx = Some(idx);
        self.set_input(self.history[idx].clone());
    }

    pub fn history_next(&mut self) {
        match self.hist_idx {
            Some(i) if i + 1 < self.history.len() => {
                self.hist_idx = Some(i + 1);
                self.set_input(self.history[i + 1].clone());
            }
            Some(_) => {
                self.hist_idx = None;
                self.clear_input();
            }
            None => {}
        }
    }

    /// Inline "ghost" autofill: the dim remainder of the first slash command
    /// that the current input is a prefix of.
    pub fn ghost(&self) -> Option<&'static str> {
        let line = &self.input;
        if !line.starts_with('/') || line.contains(' ') || line.contains('\n') || line.len() < 2 {
            return None;
        }
        SLASH_COMMANDS
            .iter()
            .chain(TUI_ONLY_SLASH_COMMANDS)
            .find(|c| c.starts_with(line.as_str()) && **c != line.as_str())
            .and_then(|c| c.get(line.len()..))
    }

    pub fn accept_ghost(&mut self) {
        if let Some(g) = self.ghost() {
            #[cfg(feature = "dictation")]
            self.dictated_spans.clear();
            let g = g.to_string();
            self.delete_selection();
            self.input.push_str(&g);
            self.input.push(' ');
            self.cursor = self.input.len();
            self.clear_selection();
        }
    }

    // ── paste/drop normalization ──────────────────────────────────────────

    fn normalize_pasted_text(text: &str) -> String {
        // A CRLF is one break, and so is a lone CR: a bracketed paste from an
        // xterm-style terminal or tmux's `paste-buffer` without `-r` breaks
        // lines with CR alone, and deleting it ran the lines together (W1-23).
        let clean = text.replace("\r\n", "\n").replace('\r', "\n");
        match Self::dragged_file_paths(&clean) {
            Some(paths) => paths
                .into_iter()
                .map(|path| {
                    shlex::try_quote(&path.clone()).map_or(path, |quoted| quoted.into_owned())
                })
                .collect::<Vec<String>>()
                .join(" "),
            None => clean,
        }
    }

    fn dragged_file_paths(text: &str) -> Option<Vec<String>> {
        let lines = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect::<Vec<&str>>();
        if lines.is_empty() || !lines.iter().all(|line| line.starts_with("file://")) {
            return None;
        }

        let mut paths = Vec::with_capacity(lines.len());
        for line in lines {
            paths.push(Self::file_uri_to_path(line)?);
        }
        Some(paths)
    }

    fn file_uri_to_path(uri: &str) -> Option<String> {
        let rest = uri.strip_prefix("file://")?;
        let path = rest
            .strip_prefix("localhost/")
            .map(|local| format!("/{local}"))
            .or_else(|| rest.starts_with('/').then(|| rest.to_string()))?;
        let decoded = urlencoding::decode(&path).ok()?;
        Some(decoded.into_owned())
    }

    // ── scrolling ───────────────────────────────────────────────────────────

    pub fn scroll_up(&mut self, n: u16) {
        let max = self.max_scroll();
        self.scroll = (self.scroll + n).min(max);
    }

    pub fn scroll_down(&mut self, n: u16) {
        self.scroll = self.scroll.saturating_sub(n);
    }

    fn max_scroll(&self) -> u16 {
        (self.last_total_lines as u16).saturating_sub(self.last_viewport_h)
    }
}

// ── markdown-lite ───────────────────────────────────────────────────────────

/// Render a block of markdown text into styled lines. Supports headings,
/// bullet/numbered lists, fenced code blocks, and inline `**bold**` / `code`.
pub fn md_lines(text: &str) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut in_code = false;
    let rows: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < rows.len() {
        let raw = rows[i];
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if in_code {
            out.push(Line::from(Span::styled(
                format!("  {}", raw),
                Style::new().fg(Color::Indexed(108)),
            )));
            i += 1;
            continue;
        }
        // GFM table: a `|`-delimited header row, a `|---|` delimiter, then body
        // rows. Rendered as an aligned box-drawing table (like the GUI).
        if raw.contains('|') && i + 1 < rows.len() && is_table_delim(rows[i + 1]) {
            let mut end = i + 2;
            while end < rows.len() && rows[end].contains('|') && !rows[end].trim().is_empty() {
                end += 1;
            }
            let header = split_table_row(raw);
            let body: Vec<Vec<String>> = rows[i + 2..end]
                .iter()
                .map(|l| split_table_row(l))
                .collect();
            out.extend(render_table(&header, &body));
            i = end;
            continue;
        }
        if let Some(h) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            out.push(Line::from(Span::styled(
                h.to_string(),
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            )));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let mut spans = vec![Span::styled("  • ", Style::new().fg(ACCENT))];
            spans.extend(inline_spans(rest, Style::default()));
            out.push(Line::from(spans));
            i += 1;
            continue;
        }
        out.push(Line::from(inline_spans(raw, Style::default())));
        i += 1;
    }
    out
}

/// `text` as it was written, one unstyled line per line: no Markdown pass.
pub fn plain_lines(text: &str) -> Vec<Line<'static>> {
    text.lines()
        .map(|line| Line::from(line.to_string()))
        .collect()
}

/// Split one `| a | b |` table row into trimmed cell strings.
fn split_table_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().to_string()).collect()
}

/// True for a GFM delimiter row like `|---|:--:|` (only dashes, colons, pipes).
fn is_table_delim(line: &str) -> bool {
    let cells = split_table_row(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            !t.is_empty() && t.contains('-') && t.chars().all(|ch| ch == '-' || ch == ':')
        })
}

/// Render a parsed table as aligned box-drawing rows. Columns are sized to their
/// widest cell (capped) so the grid stays tidy; the header is accented.
fn render_table(header: &[String], body: &[Vec<String>]) -> Vec<Line<'static>> {
    let ncols = header
        .len()
        .max(body.iter().map(|r| r.len()).max().unwrap_or(0));
    if ncols == 0 {
        return Vec::new();
    }
    let mut widths = vec![0usize; ncols];
    for (c, h) in header.iter().enumerate() {
        widths[c] = widths[c].max(UnicodeWidthStr::width(h.as_str()));
    }
    for row in body {
        for (c, cell) in row.iter().enumerate() {
            if c < ncols {
                widths[c] = widths[c].max(UnicodeWidthStr::width(cell.as_str()));
            }
        }
    }
    for w in widths.iter_mut() {
        *w = (*w).clamp(1, 40);
    }

    let border = |left: &str, mid: &str, right: &str| -> Line<'static> {
        let mut s = String::from(left);
        for (c, w) in widths.iter().enumerate() {
            s.push_str(&"─".repeat(w + 2));
            s.push_str(if c + 1 < widths.len() { mid } else { right });
        }
        Line::from(Span::styled(s, DIM))
    };
    let pad = |s: &str, w: usize| -> String {
        let mut acc = String::new();
        let mut accw = 0usize;
        for ch in s.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if accw + cw > w {
                break;
            }
            acc.push(ch);
            accw += cw;
        }
        acc.push_str(&" ".repeat(w.saturating_sub(accw)));
        acc
    };
    let row_line = |cells: &[String], style: Style| -> Line<'static> {
        let mut spans = Vec::new();
        for (c, w) in widths.iter().enumerate() {
            spans.push(Span::styled("│ ", DIM));
            let cell = cells.get(c).map(|s| s.as_str()).unwrap_or("");
            spans.push(Span::styled(pad(cell, *w), style));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled("│", DIM));
        Line::from(spans)
    };

    let mut out = Vec::new();
    out.push(border("┌", "┬", "┐"));
    out.push(row_line(
        header,
        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
    ));
    out.push(border("├", "┼", "┤"));
    for row in body {
        out.push(row_line(row, Style::default()));
    }
    out.push(border("└", "┴", "┘"));
    out
}

/// Parse inline `**bold**` and `` `code` `` markers into styled spans.
fn inline_spans(s: &str, base: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '`' {
            flush(&mut buf, base, &mut spans);
            let mut code = String::new();
            for cc in chars.by_ref() {
                if cc == '`' {
                    break;
                }
                code.push(cc);
            }
            spans.push(Span::styled(
                code,
                Style::new()
                    .fg(Color::Indexed(108))
                    .add_modifier(Modifier::DIM),
            ));
        } else if c == '*' && chars.peek() == Some(&'*') {
            // Bold is `**text**`: a pair, some text, a closing pair. Anything
            // else is the characters themselves: a run of three or more (a
            // masked key reads `sk-fake-****real`) or a pair that never closes.
            // A masked key's `****` used to vanish as an empty bold.
            let mut run = 1;
            while chars.peek() == Some(&'*') {
                chars.next();
                run += 1;
            }
            let bold = (run == 2)
                .then(|| chars.clone().collect::<String>())
                .and_then(|rest| {
                    let end = rest.find("**").filter(|end| *end > 0)?;
                    rest.get(..end).map(str::to_string)
                });
            match bold {
                Some(bold) => {
                    flush(&mut buf, base, &mut spans);
                    for _ in 0..bold.chars().count() + 2 {
                        chars.next();
                    }
                    spans.push(Span::styled(bold, base.add_modifier(Modifier::BOLD)));
                }
                None => buf.push_str(&"*".repeat(run)),
            }
        } else {
            buf.push(c);
        }
    }
    flush(&mut buf, base, &mut spans);
    if spans.is_empty() {
        spans.push(Span::raw(String::new()));
    }
    spans
}

fn flush(buf: &mut String, base: Style, spans: &mut Vec<Span<'static>>) {
    if !buf.is_empty() {
        spans.push(Span::styled(std::mem::take(buf), base));
    }
}

/// What a tool result should look like in the transcript pane.
///
/// Every successful tool result arrives wrapped in the guardrail's
/// `<tool-output untrusted="true" tool="…">` frame. That frame is addressed to
/// the model, and showing it here spends the pane on machinery instead of the
/// answer.
///
/// ⚠ Display only. The frame is the prompt-injection control and must stay
/// intact on every path to a model; this is the last step before pixels.
///
/// Unwrapping happens BEFORE the truncate so the line budget is spent on real
/// output rather than on an opening tag, and `debug` only means "do not
/// truncate" here, not "show me the wire format", so it unwraps too.
///
/// A `[BIOROUTER GUARDRAIL]` warning sits ABOVE the opening tag and therefore
/// survives untouched, which is the intent: the frame is routine provenance,
/// the warning is a real finding the user needs.
///
/// A result that `failed` reads as the classic view prints it (W1-26,
/// `output::tool_result_display_text`): no header written for the model, a
/// person's line for a call that never ran, and an argument schema folded.
fn tool_output_preview(text: &str, debug: bool, failed: bool) -> String {
    let shown = crate::session::output::tool_result_display_text(text, failed);
    if debug {
        shown.into_owned()
    } else {
        truncate_lines(&shown, 12)
    }
}

fn truncate_lines(s: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    if lines.len() <= max_lines {
        s.to_string()
    } else {
        format!(
            "{}\n… (+{} lines)",
            lines[..max_lines].join("\n"),
            lines.len() - max_lines
        )
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn tui_vega_lite_link_only_without_proven_picture_support() {
        use crate::session::a2ui::fixtures::{assert_vega_lite_link_only, vega_lite_revision};

        let (request, response) = vega_lite_revision().await;
        for debug in [false, true] {
            let mut app = super::App::new(super::StatusInfo::default());
            app.push_message(&request, debug);
            app.push_message(&response, debug);
            let shown = app
                .scrollback
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            assert_vega_lite_link_only(&shown.join("\n"));
        }
    }

    fn issue525_tui_projection(request_tool: &str, debug: bool) -> String {
        use biorouter::conversation::message::Message;
        use rmcp::model::{CallToolRequestParams, CallToolResult, Meta};

        let mut app = super::App::new(super::StatusInfo::default());
        let request = Message::assistant().with_tool_request("tui-525", Ok(CallToolRequestParams {
            task: None, name: request_tool.to_owned().into(),
            arguments: Some(serde_json::json!({"tool_graph": [{"tool": "developer/shell", "description": "list files"}], "code": "// SOURCE_ONLY_TUI_525"}).as_object().unwrap().clone()),
            meta: None,
        }));
        app.push_message(&request, debug);
        let mut result = CallToolResult::success(Vec::new());
        result.meta = Some(Meta(serde_json::json!({"biorouter/tool-calls": [{"tool": "developer__shell", "args": "{\"command\":\"printf EVALUATED_ONLY_TUI_525\"}", "status": "ok", "result_bytes": 0}]}).as_object().unwrap().clone()));
        app.push_message(
            &Message::assistant().with_tool_response("tui-525", Ok(result)),
            debug,
        );
        app.scrollback
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<String>()
    }

    /// #525: the request lines are model-written too (an `execute_code`
    /// call's graph labels and script), so they get the filtering the
    /// executed-call lines get: no control or invisible character reaches the
    /// terminal, and a credential is withheld whether it is recognised by its
    /// own shape, by its key, or by a `NAME=value` line past the first.
    #[test]
    fn issue525_tui_request_lines_are_shown_as_a_person_may_read_them() {
        use biorouter::conversation::message::Message;
        use rmcp::model::CallToolRequestParams;

        let token = format!("sk-ant-{}", "Z9y8X7w6".repeat(4));
        let mut app = super::App::new(super::StatusInfo::default());
        let request = Message::assistant().with_tool_request(
            "tui-525-request",
            Ok(CallToolRequestParams {
                task: None,
                name: "code_execution__execute_code".into(),
                arguments: Some(
                    serde_json::json!({
                        "tool_graph": [{
                            "tool": "developer/shell",
                            "description": "list \u{1b}[31mfiles\u{202e}"
                        }],
                        "code": format!("await shell({{command: 'curl -H {token}'}})"),
                        "env": { "OPENAI_API_KEY": "plainvalue1234567890" },
                        "later": "first line\nexport DEPLOY_TOKEN=q9w8e7r6t5y4u3i2o1p0",
                        "\u{1b}[2Jname": "x"
                    })
                    .as_object()
                    .unwrap()
                    .clone(),
                ),
                meta: None,
            }),
        );
        app.push_message(&request, false);
        let shown = app
            .scrollback
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
        assert!(!shown.contains('\u{202e}'), "{shown:?}");
        assert!(shown.contains("list"), "{shown}");
        assert!(!shown.contains(&token), "{shown}");
        assert!(!shown.contains("Z9y8X7w6"), "{shown}");
        assert!(!shown.contains("plainvalue1234567890"), "{shown}");
        assert!(!shown.contains("q9w8e7r6t5y4u3i2o1p0"), "{shown}");
        assert!(shown.contains("[REDACTED"), "{shown}");
        assert!(shown.contains("first line"), "{shown}");
    }

    #[test]
    fn issue525_tui_shows_the_evaluated_inner_arguments() {
        for debug in [false, true] {
            let shown = issue525_tui_projection("code_execution__execute_code", debug);
            assert!(
                shown.contains("EVALUATED_ONLY_TUI_525"),
                "actual arguments missing: {shown}"
            );
        }
    }

    /// Issue #525 through the real producer: the full-screen view lists the
    /// calls the extension recorded, credential withheld, outside the block
    /// the next tool call collapses.
    #[tokio::test]
    async fn issue525_tui_lists_what_the_real_producer_ran() {
        use crate::session::executed_calls::producer::{
            evaluated_token, run_execute_code, EVALUATED_WORD,
        };
        use biorouter::conversation::message::{Message, MessageContent};

        let (request, response) = run_execute_code("tui-producer-525").await;
        for debug in [false, true] {
            let mut app = super::App::new(super::StatusInfo::default());
            let mut message = Message::assistant();
            message
                .content
                .push(MessageContent::ToolRequest(request.clone()));
            app.push_message(&message, debug);
            let mut message = Message::user();
            message
                .content
                .push(MessageContent::ToolResponse(response.clone()));
            app.push_message(&message, debug);
            // The next call collapses the previous result's output.
            app.push_message(
                &Message::assistant().with_tool_request(
                    "tui-producer-525-next",
                    Ok(rmcp::model::CallToolRequestParams {
                        task: None,
                        name: "developer__shell".into(),
                        arguments: None,
                        meta: None,
                    }),
                ),
                debug,
            );
            let shown = app
                .scrollback
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(shown.contains("executed calls (2)"), "{shown}");
            assert!(shown.contains("developer/shell"), "{shown}");
            assert!(
                shown.contains(&format!("command: test -n {EVALUATED_WORD}")),
                "debug {debug}: {shown}"
            );
            assert!(!shown.contains(&evaluated_token()), "{shown}");
            assert!(shown.contains("[REDACTED:api-token]"), "{shown}");
        }
    }

    #[test]
    fn issue525_tui_ignores_foreign_tool_call_metadata() {
        let shown = issue525_tui_projection("fixture__run", false);
        assert!(
            !shown.contains("EVALUATED_ONLY_TUI_525"),
            "foreign result was attributed as evaluated native calls: {shown}"
        );
    }

    use super::tool_output_preview;
    #[cfg(feature = "dictation")]
    use super::{App, StatusInfo};

    #[cfg(feature = "dictation")]
    #[test]
    fn retyping_only_the_final_dictated_word_keeps_one_pair_and_excludes_adjacent_append() {
        let mut app = App::new(StatusInfo::default());
        for c in "prefix ".chars() {
            app.insert_char(c);
        }
        app.insert_transcript("Query the SPOKE knowledge graph for drugs that target EPADS1.");
        for _ in 0.."EPADS1.".chars().count() {
            app.backspace();
        }
        for c in "EPAS1. later".chars() {
            app.insert_char(c);
        }
        let submitted = app.input.clone();
        assert!(submitted.ends_with("EPAS1. later"));
        app.stage_submission(&submitted);
        let (raw, spans) = app.take_submission(&submitted).expect("queued input");
        assert_eq!(raw, submitted);
        assert_eq!(spans.len(), 1);
        let observed = spans[0]
            .correction(&submitted)
            .expect("one final-word pair");
        assert_eq!(
            (observed.from.as_str(), observed.to.as_str()),
            ("EPADS1", "EPAS1")
        );
    }

    /// `/subagents` and `/attach` ghost like any other command, after the
    /// shared list: `/s` still means `/schedule`, and the shared list itself
    /// stays free of commands the classic CLI cannot run.
    #[test]
    fn the_ghost_offers_the_tui_only_subagent_commands() {
        use super::{App, StatusInfo, SLASH_COMMANDS, TUI_ONLY_SLASH_COMMANDS};

        let ghost_of = |typed: &str| {
            let mut app = App::new(StatusInfo::default());
            for c in typed.chars() {
                app.insert_char(c);
            }
            app.ghost()
        };
        assert_eq!(ghost_of("/su"), Some("bagents"));
        assert_eq!(ghost_of("/a"), Some("ttach"));
        assert_eq!(ghost_of("/attach"), None, "a complete command has no ghost");
        assert_eq!(
            ghost_of("/s"),
            Some("chedule"),
            "the shared list goes first"
        );

        let mut app = App::new(StatusInfo::default());
        for c in "/sub".chars() {
            app.insert_char(c);
        }
        app.accept_ghost();
        assert_eq!(app.input, "/subagents ");

        for command in TUI_ONLY_SLASH_COMMANDS {
            assert!(
                !SLASH_COMMANDS.contains(command),
                "{command} belongs to the TUI only"
            );
        }
    }

    /// The dictation commands sit after `/diverge`, so the ghosts people already
    /// know keep their meaning: `/d` and `/di` still mean `/diverge`, `/de` still
    /// means `/decisions`, and `/dic` reaches the dictation commands.
    #[cfg(feature = "dictation")]
    #[test]
    fn dictation_commands_leave_the_d_ghosts_alone() {
        use super::{App, StatusInfo};

        let ghost_of = |typed: &str| {
            let mut app = App::new(StatusInfo::default());
            for c in typed.chars() {
                app.insert_char(c);
            }
            app.ghost()
        };
        assert_eq!(ghost_of("/d"), Some("iverge"));
        assert_eq!(ghost_of("/di"), Some("verge"));
        assert_eq!(ghost_of("/de"), Some("cisions"));
        assert_eq!(ghost_of("/dic"), Some("tate"));
        assert_eq!(ghost_of("/dicti"), Some("onary add"));
    }

    /// The transcript pane shows what the tool said, not the envelope the
    /// guardrail wrapped it in for the model.
    ///
    /// Each assertion rules out a specific wrong version. Returning the text
    /// untouched is the bug being fixed. Unwrapping only when `debug` is off
    /// would leave the untruncated view leaking. Treating the
    /// `[BIOROUTER GUARDRAIL]` line as part of the envelope would throw away a
    /// real finding, and it is the one line here the user most needs.
    #[test]
    fn the_pane_shows_the_tool_output_not_the_guardrail_envelope() {
        let framed = "<tool-output untrusted=\"true\" tool=\"shell\">\ntotal 4\n</tool-output>";

        let shown = tool_output_preview(framed, false, false);
        assert!(
            !shown.contains("tool-output"),
            "the frame must not reach the pane: {shown}"
        );
        assert!(
            shown.contains("total 4"),
            "the real output must survive: {shown}"
        );

        let debugged = tool_output_preview(framed, true, false);
        assert!(
            !debugged.contains("tool-output"),
            "debug means do not truncate, not show the wire format: {debugged}"
        );

        let warned = format!("[BIOROUTER GUARDRAIL] looks like an injection attempt\n{framed}");
        let shown = tool_output_preview(&warned, false, false);
        assert!(
            shown.contains("[BIOROUTER GUARDRAIL]"),
            "the warning is a finding for the user and must be kept: {shown}"
        );
        assert!(
            !shown.contains("tool-output"),
            "but the frame still goes: {shown}"
        );
    }

    /// Unframing happens before the truncate, so the 12-line budget is spent on
    /// output rather than on an opening tag.
    ///
    /// Truncating first would keep 11 real lines instead of 12 and, on a result
    /// of exactly 12, would report "1 more line" for a line that is only the
    /// closing tag.
    #[test]
    fn the_line_budget_is_spent_on_output_not_on_the_frame() {
        let body: Vec<String> = (1..=12).map(|i| format!("line {i}")).collect();
        let framed = format!(
            "<tool-output untrusted=\"true\" tool=\"shell\">\n{}\n</tool-output>",
            body.join("\n")
        );
        let shown = tool_output_preview(&framed, false, false);
        assert!(
            shown.contains("line 12"),
            "all twelve real lines must fit in a twelve-line budget: {shown}"
        );
        assert!(
            !shown.contains("more line"),
            "nothing was actually truncated, so no truncation notice: {shown}"
        );
    }
}
