use super::executed_calls::{self, is_execute_code_tool_name, DisplayLine, Part};
use anstream::println;
use bat::WrappingMode;
use biorouter::config::Config;
use biorouter::conversation::message::{
    ActionRequiredData, Message, MessageContent, ToolRequest, ToolResponse,
};
use biorouter::utils::{safe_truncate, sanitize_untrusted_label};
use console::{measure_text_width, style, Color, Term};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use rmcp::model::{CallToolRequestParams, JsonObject, PromptArgument, ResourceContents};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{Error, IsTerminal, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Biorouter warm tan-brown accent (xterm-256 137 ≈ #af875f), Biorouter's light cream palette
/// the closest 256-color match to the desktop brand coral `#cf6d47`).
///
/// Per the Biorouter design language the accent is used *sparingly* — the input
/// prompt, section rules, and active indicators — never for general decoration.
pub const ACCENT: Color = Color::Color256(137);

/// Width of the terminal in columns, falling back to 80 when it can't be probed.
fn term_width() -> usize {
    Term::stdout()
        .size_checked()
        .map(|(_h, w)| w as usize)
        .unwrap_or(80)
}

/// Format a token count compactly for status lines: `1234 → "1.2k"`, `2_000_000 → "2.0M"`.
fn human_count(n: usize) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Print a left-aligned section rule that fills the terminal width:
///
/// ```text
/// ── name  namespace ──────────────────────────────
/// ```
///
/// `name` is rendered bold and `namespace` (when present) dim. The leading
/// `── ` ticks carry the brand accent. Width is clamped so it stays tidy on
/// both narrow and ultra-wide terminals.
fn print_section_rule(name: &str, namespace: &str) {
    let width = term_width().clamp(24, 100);
    let prefix = "── ";
    // Track the visible (un-styled) width so the trailing dashes land flush.
    let mut visible = measure_text_width(prefix) + measure_text_width(name) + 1;
    let ns_segment = if namespace.is_empty() {
        String::new()
    } else {
        visible += measure_text_width(namespace) + 1;
        format!("{} ", style(namespace).dim())
    };
    let fill = width.saturating_sub(visible).max(3);
    println!();
    println!(
        "{}{} {}{}",
        style(prefix).fg(ACCENT),
        style(name).bold(),
        ns_segment,
        style("─".repeat(fill)).dim(),
    );
}

// Re-export theme for use in main
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
    Ansi,
}

impl Theme {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Theme::Light => "GitHub",
            Theme::Dark => "zenburn",
            Theme::Ansi => "base16",
        }
    }

    fn from_config_str(val: &str) -> Self {
        if val.eq_ignore_ascii_case("light") {
            Theme::Light
        } else if val.eq_ignore_ascii_case("ansi") {
            Theme::Ansi
        } else {
            Theme::Dark
        }
    }

    fn as_config_string(&self) -> String {
        match self {
            Theme::Light => "light".to_string(),
            Theme::Dark => "dark".to_string(),
            Theme::Ansi => "ansi".to_string(),
        }
    }
}

/// The theme the configuration names: the environment's `BIOROUTER_CLI_THEME` first, then
/// `config.yaml`, then ANSI.
fn configured_theme() -> Theme {
    std::env::var("BIOROUTER_CLI_THEME")
        .ok()
        .map(|val| Theme::from_config_str(&val))
        .or_else(|| {
            Config::global()
                .get_param::<String>("BIOROUTER_CLI_THEME")
                .ok()
                .map(|val| Theme::from_config_str(&val))
        })
        .unwrap_or(Theme::Ansi)
}

thread_local! {
    static CURRENT_THEME: RefCell<Theme> = RefCell::new(configured_theme());
    /// The configured theme as last read, so a re-read changes the theme only when the
    /// configuration changed, and a theme `/t` could not save stays for this chat.
    static CONFIGURED_THEME: RefCell<Option<Theme>> = const { RefCell::new(None) };
    static SHOW_FULL_TOOL_OUTPUT: RefCell<bool> = const { RefCell::new(false) };
}

/// Re-read the classic CLI's display settings at a prompt (agent-settings S5), so a change a
/// settings tool or another window saved shows from the next reply. The tool-output floor and
/// the cost line are read where they are used, so only the theme is held here.
pub fn reload_display_settings() {
    let configured = configured_theme();
    let changed = CONFIGURED_THEME.with(|last| {
        let mut last = last.borrow_mut();
        let changed = last.is_some_and(|last| last != configured);
        *last = Some(configured);
        changed
    });
    if changed {
        CURRENT_THEME.with(|t| *t.borrow_mut() = configured);
    }
}

/// Set the theme for this chat and save it. A failed save is said, and the theme still
/// applies to this chat.
pub fn set_theme(theme: Theme) {
    CURRENT_THEME.with(|t| *t.borrow_mut() = theme);
    match Config::global().set_param("BIOROUTER_CLI_THEME", theme.as_config_string()) {
        Ok(()) => CONFIGURED_THEME.with(|last| *last.borrow_mut() = Some(theme)),
        Err(e) => eprintln!(
            "The theme applies to this chat, but it could not be saved for the next one: {e}"
        ),
    }
}

pub fn get_theme() -> Theme {
    CURRENT_THEME.with(|t| *t.borrow())
}

pub fn toggle_full_tool_output() -> bool {
    SHOW_FULL_TOOL_OUTPUT.with(|s| {
        let mut val = s.borrow_mut();
        *val = !*val;
        *val
    })
}

pub fn get_show_full_tool_output() -> bool {
    SHOW_FULL_TOOL_OUTPUT.with(|s| *s.borrow())
}

// Simple wrapper around spinner to manage its state
#[derive(Default)]
pub struct ThinkingIndicator {
    spinner: Option<cliclack::ProgressBar>,
}

impl ThinkingIndicator {
    pub fn show(&mut self) {
        let spinner = cliclack::spinner();
        if Config::global()
            .get_param("RANDOM_THINKING_MESSAGES")
            .unwrap_or(true)
        {
            spinner.start(format!(
                "{}...",
                super::thinking::get_random_thinking_message()
            ));
        } else {
            spinner.start("Thinking...");
        }
        self.spinner = Some(spinner);
    }

    pub fn hide(&mut self) {
        if let Some(spinner) = self.spinner.take() {
            spinner.stop("");
        }
    }

    pub fn is_shown(&self) -> bool {
        self.spinner.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct PromptInfo {
    pub name: String,
    pub description: Option<String>,
    pub arguments: Option<Vec<PromptArgument>>,
    pub extension: Option<String>,
}

// Global thinking indicator
thread_local! {
    static THINKING: RefCell<ThinkingIndicator> = RefCell::new(ThinkingIndicator::default());
}

pub fn show_thinking() {
    if std::io::stdout().is_terminal() {
        THINKING.with(|t| t.borrow_mut().show());
    }
}

pub fn hide_thinking() {
    if std::io::stdout().is_terminal() {
        THINKING.with(|t| t.borrow_mut().hide());
    }
}

pub fn is_showing_thinking() -> bool {
    THINKING.with(|t| t.borrow().is_shown())
}

pub fn set_thinking_message(s: &String) {
    if std::io::stdout().is_terminal() {
        THINKING.with(|t| {
            if let Some(spinner) = t.borrow_mut().spinner.as_mut() {
                spinner.set_message(s);
            }
        });
    }
}

/// What a turn's decision marker prints in place of its content: ONE line per
/// origin, never one per call (they can number in the thousands); whether a
/// monitor fired is in its counts. `biorouter session decisions` lists the
/// calls themselves. `None` for a message that is not a marker, which prints
/// its content instead.
fn decision_marker_lines(message: &Message) -> Option<Vec<String>> {
    let marker = message.metadata.decision_summary.as_ref()?;
    Some(
        marker
            .items
            .iter()
            .map(|item| {
                format!(
                    "◇ {}",
                    crate::commands::session_decisions::marker_text(item)
                )
            })
            .collect(),
    )
}

/// The marker's lines as printed, starting on a line of their own: a reply
/// streamed before them can end without a newline, and the marker ran on from
/// its last word ("…cohort size: 1.◇ Monitor"). `mid_line` is whether the
/// last thing printed left the cursor after text ([`ASSISTANT_TEXT_MID_LINE`]);
/// only then is a newline put first, so a reply that ended its own line, or
/// a turn that streamed no text, is not followed by a blank line.
pub fn decision_marker_block(lines: &[String], mid_line: bool) -> String {
    let lines = lines.join("\n");
    if mid_line {
        format!("\n{lines}")
    } else {
        lines
    }
}

/// Whether the last assistant text printed left the cursor after text rather
/// than at the start of a line. Process-wide, as stdout is: the turn's chunks can
/// be rendered from any runtime thread. Every other branch of
/// [`render_message`] ends its output with a newline and clears it.
static ASSISTANT_TEXT_MID_LINE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Where printing `text` leaves the cursor: `Some(true)` after text,
/// `Some(false)` at the start of a line, `None` for empty text, which leaves
/// it where it was.
fn ends_mid_line(text: &str) -> Option<bool> {
    text.chars().last().map(|last| last != '\n')
}

fn note_printed(text: &str) {
    if let Some(mid_line) = ends_mid_line(text) {
        ASSISTANT_TEXT_MID_LINE.store(mid_line, std::sync::atomic::Ordering::Relaxed);
    }
}

fn note_line_ended() {
    ASSISTANT_TEXT_MID_LINE.store(false, std::sync::atomic::Ordering::Relaxed);
}

pub fn render_message(message: &Message, debug: bool) {
    render_message_with_calls(message, debug, &mut super::a2ui::ToolCalls::default());
}

fn render_action_required(data: &ActionRequiredData) {
    match data {
        ActionRequiredData::ToolConfirmation { tool_name, .. } => {
            println!("action_required(tool_confirmation): {}", tool_name)
        }
        ActionRequiredData::Elicitation { message, .. } => {
            println!("action_required(elicitation): {}", message)
        }
        ActionRequiredData::ElicitationResponse { id, .. } => {
            println!("action_required(elicitation_response): {}", id)
        }
        // #107: key names only. A credential card carries no value —
        // the trusted surface writes them straight to the keyring — and
        // this line reaches a terminal that may be piped or logged.
        ActionRequiredData::SecretRequest { prompt, keys, .. } => {
            println!(
                "action_required(secret_request): {prompt} [{}]",
                keys.iter()
                    .map(|k| k.key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        // The step's kind only: this line reaches a terminal that may be piped or
        // logged, and the card is the person's to take in its own window.
        ActionRequiredData::CrewStep { step, .. } => {
            println!("action_required(crew_step): {}", step.kind())
        }
        ActionRequiredData::ModelStep { step, .. } => {
            println!(
                "action_required(model_step): {} {}",
                step.kind(),
                step.subject()
            )
        }
    }
}

pub(super) fn render_message_with_calls(
    message: &Message,
    debug: bool,
    views: &mut super::a2ui::ToolCalls,
) {
    if !message.is_user_visible() {
        return;
    }
    let theme = get_theme();

    // A marker's notice text says the same thing in a sentence; only the
    // per-origin lines are printed. A subagent's result is JSON for the model;
    // only how it ended is printed.
    let result = || biorouter::agents::subagent_result::result_line(message);
    if let Some(lines) = decision_marker_lines(message).or_else(|| Some(vec![result()?])) {
        let mid_line = ASSISTANT_TEXT_MID_LINE.load(std::sync::atomic::Ordering::Relaxed);
        println!("{}", style(decision_marker_block(&lines, mid_line)).dim());
        note_line_ended();
        let _ = std::io::stdout().flush();
        return;
    }

    let role = super::a2ui::tool_role(message);
    for content in super::a2ui::content(message) {
        match content.as_ref() {
            MessageContent::ActionRequired(action) => render_action_required(&action.data),
            MessageContent::Text(text) => print_markdown(&text.text, theme),
            MessageContent::ToolRequest(req) => {
                if views.request(role, req) != super::a2ui::RequestDisplay::Ignore {
                    render_tool_request(req, theme, debug)
                }
            }
            MessageContent::ToolResponse(resp) => {
                render_tool_response(resp, theme, debug, views.take(role, resp))
            }
            MessageContent::Image(image) => {
                // Show a compact placeholder, not the full base64 blob (which can
                // be megabytes and floods the terminal). `data` is base64, so the
                // decoded size is ~3/4 of its length.
                let approx_bytes = image.data.len() * 3 / 4;
                println!(
                    "{}",
                    style(format!(
                        "[Image: {}, ~{} bytes]",
                        image.mime_type, approx_bytes
                    ))
                    .dim()
                );
            }
            MessageContent::Thinking(thinking) => {
                if std::env::var("BIOROUTER_CLI_SHOW_THINKING").is_ok()
                    && std::io::stdout().is_terminal()
                {
                    println!("\n{}", style("Thinking:").dim().italic());
                    print_markdown(&thinking.thinking, theme);
                }
            }
            MessageContent::RedactedThinking(_) => {
                // For redacted thinking, print thinking was redacted
                println!("\n{}", style("Thinking:").dim().italic());
                print_markdown("Thinking was redacted", theme);
            }
            MessageContent::SystemNotification(notification) => {
                use biorouter::conversation::message::SystemNotificationType;

                match notification.notification_type {
                    SystemNotificationType::ThinkingMessage => {
                        show_thinking();
                        set_thinking_message(&notification.msg);
                    }
                    SystemNotificationType::InlineMessage => {
                        println!("\n{}", style(&notification.msg).yellow());
                    }
                }
            }
            _ => {
                println!("WARNING: Message content type could not be rendered");
            }
        }
        // Text notes where it left the cursor itself; a thinking spinner
        // prints nothing; every other branch ends its output with a newline.
        let printed_a_line = match content.as_ref() {
            MessageContent::Text(_) | MessageContent::Thinking(_) => false,
            MessageContent::SystemNotification(notification) => !matches!(
                notification.notification_type,
                biorouter::conversation::message::SystemNotificationType::ThinkingMessage
            ),
            _ => true,
        };
        if printed_a_line {
            note_line_ended();
        }
    }

    let _ = std::io::stdout().flush();
}

pub fn render_text(text: &str, color: Option<Color>, dim: bool) {
    render_text_no_newlines(format!("\n{}\n\n", text).as_str(), color, dim);
}

pub fn render_text_no_newlines(text: &str, color: Option<Color>, dim: bool) {
    if !std::io::stdout().is_terminal() {
        println!("{}", text);
        return;
    }
    let mut styled_text = style(text);
    if dim {
        styled_text = styled_text.dim();
    }
    if let Some(color) = color {
        styled_text = styled_text.fg(color);
    }
    print!("{}", styled_text);
}

pub fn render_enter_plan_mode() {
    println!(
        "\n{} {}\n",
        style("Entering plan mode.").bold(),
        style("You can provide instructions to create a plan and then act on it. To exit early, type /endplan")

            .dim()
    );
}

pub fn render_act_on_plan() {
    println!(
        "\n{}\n",
        style("Exiting plan mode and acting on the above plan").bold(),
    );
}

pub fn render_exit_plan_mode() {
    println!("\n{}\n", style("Exiting plan mode.").bold());
}

pub fn biorouter_mode_message(text: &str) {
    println!("\n{}", style(text).yellow(),);
}

fn render_tool_request(req: &ToolRequest, theme: Theme, debug: bool) {
    if let Ok(call) = &req.tool_call {
        if is_execute_code_tool_name(&call.name) {
            note_execute_code_call(&req.id);
        }
    }
    match &req.tool_call {
        Ok(call) => match call.name.to_string().as_str() {
            "developer__text_editor" => render_text_editor_request(call, debug),
            "developer__shell" => render_shell_request(call, debug),
            "code_execution__execute_code" | "execute_code" => {
                render_execute_code_request(call, debug)
            }
            // BR-71: the spawn tool is advertised by the workspace extension
            // now, so the name that reaches the transcript is normally the
            // PREFIXED one. The bare form still arrives from prefix-stripping
            // models (dispatch tolerates both — `is_spawn_tool_call`), so both
            // must render as a delegation rather than falling through to the
            // generic "tool with arguments" card.
            name if is_spawn_tool_name(name) => {
                note_spawn_call(&req.id);
                render_subagent_request(call, debug)
            }
            "todo__write" => render_todo_request(call, debug),
            name if super::a2ui::is_tool(name) => print_tool_header(call),
            _ => render_default_request(call, debug),
        },
        Err(e) => print_markdown_source(&e.to_string(), theme),
    }
}

/// Default for `BIOROUTER_CLI_MIN_PRIORITY`, the floor a tool result's
/// annotated priority must reach to be printed.
///
/// ⚠ 0.0, and it has to be, because higher means quieter and nothing in this
/// repo emits much. The only production values are 0.2 (`text_editor`) and 0.0
/// (`developer`, `analyze`), so any floor above 0.2 silences every tool result
/// there is and the classic renderer prints nothing at all.
///
/// It read 0.5 from the initial commit until it was measured, which is exactly
/// that: a renderer that showed no tool output in its default configuration.
/// Both `docs/configuration/environment-variables.md` and
/// `docs/configuration/config-file-reference.md` documented 0.0 the whole time,
/// so the code was the side that disagreed with everything else.
/// `the_documented_default_is_the_one_the_code_uses` keeps the three in step.
pub(crate) const DEFAULT_CLI_MIN_PRIORITY: f32 = 0.0;

/// Whether a tool-result content item is printed.
///
/// Pulled out of [`render_tool_response`] so the rule can be tested. The
/// renderer writes through `bat` to the real stdout and returns nothing, so
/// while the decision lived inline there was no way to assert it, which is how
/// a floor that hid every tool result went unnoticed.
///
/// Two clauses, and they answer different questions. An annotated priority
/// below the floor is the user asking for less. A MISSING priority is not a
/// quiet result, it is an unannotated one, and those stay hidden outside debug
/// because that is where raw protocol chatter arrives.
fn content_clears_priority_gate(priority: Option<f32>, min_priority: f32, debug: bool) -> bool {
    match priority {
        Some(priority) => priority >= min_priority,
        None => debug,
    }
}

fn render_tool_response(resp: &ToolResponse, theme: Theme, debug: bool, matched: bool) {
    let config = Config::global();
    let was_spawn_call = take_spawn_call(&resp.id);
    let was_execute_code_call = take_execute_code_call(&resp.id);

    match &resp.tool_result {
        Ok(result) => {
            // What an `execute_code` script really ran (issue #525), ahead of
            // its output: the request showed only the model's own labels.
            if was_execute_code_call {
                if let Some(calls) = executed_calls::executed_calls(result) {
                    let full = debug || get_show_full_tool_output();
                    print_display_lines(&executed_calls::display_lines(&calls, full));
                }
            }
            let min_priority = config
                .get_param::<f32>("BIOROUTER_CLI_MIN_PRIORITY")
                .ok()
                .unwrap_or(DEFAULT_CLI_MIN_PRIORITY);

            for item in super::a2ui::items(result, matched, |p| {
                content_clears_priority_gate(p, min_priority, debug)
            }) {
                let content = match item {
                    super::a2ui::Item::Summary(summary) => {
                        println!("{summary}");
                        continue;
                    }
                    super::a2ui::Item::Other(content) => content,
                };
                // A terminal can't render inline artifact HTML, so surface a
                // browser-safe target before the normal text priority filter.
                if let Some(note) = artifact_note_from_content(content) {
                    render_artifact_note(&note);
                    continue;
                }

                if let Some(audience) = content.audience() {
                    if !audience.contains(&rmcp::model::Role::User) {
                        continue;
                    }
                }

                if !content_clears_priority_gate(content.priority(), min_priority, debug) {
                    continue;
                }

                if debug {
                    println!("{:#?}", content);
                } else if let Some(text) = content.as_text() {
                    // Every successful tool result reaches here wrapped in the
                    // guardrail's `<tool-output untrusted="true" …>` frame. That
                    // frame is addressed to the model, and printing it at a
                    // terminal shows the user machinery instead of their answer.
                    //
                    // ⚠ Display only. The frame is the prompt-injection control,
                    // so it must still be intact everywhere the content heads for
                    // a model. The `{:#?}` branch above is a structural dump for
                    // debugging and is deliberately left raw.
                    //
                    // A `[BIOROUTER GUARDRAIL]` warning sits ABOVE the opening
                    // tag and survives this, which is the point: the frame is
                    // provenance and routine, the warning is a real finding the
                    // user should see.
                    //
                    // A failed result also loses what was written only for the
                    // model (W1-26, [`failed_result_text`]), as in the TUI.
                    let unframed =
                        biorouter::guardrails::tool_output_display::unframe_tool_output(&text.text);
                    let shown = if result.is_error == Some(true) {
                        failed_result_text(&unframed)
                    } else {
                        std::borrow::Cow::Borrowed(unframed.as_ref())
                    };
                    print_markdown_source(&shown, theme);
                }
            }
            for note in app_launch_notes(result) {
                render_artifact_note(&note);
            }
        }
        Err(e) => {
            let shown = failed_call_text(e);
            let text = tool_result_display_text(&shown, true);
            print_markdown_source(&text, theme);
            if let Some(line) = spawn_refusal_person_line(was_spawn_call, &text) {
                if !text.ends_with('\n') {
                    println!();
                }
                println!("{line}");
            }
        }
    }
}

/// What a person reads of a tool result's text, in the classic view and the
/// full-screen one alike (W1-26). The guardrail's frame comes off (see
/// `unframe_tool_output`), and for a result that `failed` three more steps
/// apply, in order:
///
/// 1. The taxonomy's header, the line written for the model in front of a
///    failure, comes off ([`without_tool_error_header`]).
/// 2. A result Biorouter wrote to the model for a call that never ran (the
///    person declined or stopped it, or its approval expired) becomes the line
///    the person reads for that ([`agent_written_result_line`]).
/// 3. A JSON Schema a refusal quotes to the model is folded to one phrase
///    ([`fold_argument_schemas`]).
///
/// A result that did not fail is the tool's answer and keeps its words, even
/// one that is a schema.
///
/// ⚠ Display only, like the frame: what the model reads is the stored result.
///
/// [`without_tool_error_header`]: biorouter::agents::tool_errors::without_tool_error_header
pub(crate) fn tool_result_display_text(text: &str, failed: bool) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let unframed = biorouter::guardrails::tool_output_display::unframe_tool_output(text);
    if !failed {
        return unframed;
    }
    match unframed {
        Cow::Borrowed(inner) => failed_result_text(inner),
        Cow::Owned(inner) => Cow::Owned(failed_result_text(&inner).into_owned()),
    }
}

/// Steps 1 to 3 of [`tool_result_display_text`], for text already unframed.
fn failed_result_text(text: &str) -> std::borrow::Cow<'_, str> {
    let text = biorouter::agents::tool_errors::without_tool_error_header(text);
    match agent_written_result_line(text) {
        Some(line) => line,
        None => fold_argument_schemas(text),
    }
}

/// The opening words of each result Biorouter writes to the model for a call
/// that never ran (the constants in `agents/tool_execution.rs`, a module this
/// crate cannot import). `an_agent_written_tool_result_reads_as_a_person_line`
/// holds them to the constants, so a reworded constant fails that test rather
/// than reaching the transcript raw.
const AGENT_DECLINED: &str = "The user has declined to run this tool.";
const AGENT_NOT_ALLOWED: &str = "Nobody allowed this tool call, so it was not run.";
const AGENT_CANCELLED: &str = "The user cancelled this turn before deciding on this tool call";
const AGENT_CANCELLED_MID_RUN: &str =
    "The user cancelled this turn while the tool call was still running";
const AGENT_EXPIRED: &str =
    "The permission prompt for this tool call expired before the user answered it";
/// #543: a call that needed approval in a run with nobody to ask.
const AGENT_UNATTENDED: &str =
    "This tool call was not run: it needs a person's approval, and nobody can be asked";
/// What a hook's denial adds after [`AGENT_NOT_ALLOWED`]'s text, and after
/// [`AGENT_DECLINED`]'s in a chat saved by an older version.
const HOOK_FEEDBACK: &str = "\n\nHook feedback:";

/// What the person reads for a call they declined.
pub(crate) const PERSON_DECLINED: &str = "You declined this tool call, so it did not run.";
pub(crate) const PERSON_NOT_ALLOWED: &str = "Nobody allowed this tool call, so it did not run.";
/// What the person reads for a call they stopped the turn before deciding on.
pub(crate) const PERSON_CANCELLED: &str =
    "You stopped the turn before deciding on this tool call, so it did not run.";
/// What the person reads for a call that was running when they stopped the turn.
pub(crate) const PERSON_CANCELLED_MID_RUN: &str =
    "You stopped the turn while this tool call ran. It may have partly finished.";
/// What the person reads for a call that needed approval in a run nobody could
/// answer (a `biorouter run` without `-s`, say).
pub(crate) const PERSON_UNATTENDED: &str =
    "This tool call needs approval, and nobody could be asked in this run, so it did not run.";

/// The person's line for a result Biorouter wrote to the model instead of a
/// tool's answer, or None for any other text. An expired approval reads as the
/// prompt and `biorouter session send` say it ([`super::APPROVAL_EXPIRED`]).
fn agent_written_result_line(text: &str) -> Option<std::borrow::Cow<'static, str>> {
    use std::borrow::Cow;
    let text = text.trim();
    let by_a_person = text.starts_with(AGENT_DECLINED);
    if by_a_person || text.starts_with(AGENT_NOT_ALLOWED) {
        return Some(match text.split_once(HOOK_FEEDBACK) {
            Some((_, reason)) if !reason.trim().is_empty() => Cow::Owned(format!(
                "A hook declined this tool call, so it did not run: {}",
                reason.trim()
            )),
            _ if by_a_person => Cow::Borrowed(PERSON_DECLINED),
            _ => Cow::Borrowed(PERSON_NOT_ALLOWED),
        });
    }
    let line = if text.starts_with(AGENT_CANCELLED_MID_RUN) {
        PERSON_CANCELLED_MID_RUN
    } else if text.starts_with(AGENT_CANCELLED) {
        PERSON_CANCELLED
    } else if text.starts_with(AGENT_EXPIRED) {
        super::APPROVAL_EXPIRED
    } else if text.starts_with(AGENT_UNATTENDED) {
        PERSON_UNATTENDED
    } else {
        return None;
    };
    Some(Cow::Borrowed(line))
}

/// Shown in place of a JSON Schema a failed result quotes for the model.
pub(crate) const SCHEMA_FOLDED: &str = "(argument schema folded)";

/// `text` with each JSON Schema that ends a line folded to [`SCHEMA_FOLDED`].
/// A refused or invalid call can come back carrying the tool's whole input
/// schema for the model to correct its call against, one JSON line that wraps
/// to a dozen rows (the /bug run's `ShellParams`).
fn fold_argument_schemas(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("\"properties\"") && !text.contains("\"$schema\"") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut folded = false;
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| match fold_schema_in_line(line) {
            Some(line) => {
                folded = true;
                line
            }
            None => line.to_string(),
        })
        .collect();
    if folded {
        std::borrow::Cow::Owned(lines.join("\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// `line` with the JSON Schema that ends it folded, or None when it ends in no
/// schema. The schema starts at the line's first `{`.
fn fold_schema_in_line(line: &str) -> Option<String> {
    let (before, json) = line.split_at_checked(line.find('{')?)?;
    let value: Value = serde_json::from_str(json.trim_end()).ok()?;
    is_json_schema(&value).then(|| format!("{before}{SCHEMA_FOLDED}"))
}

/// An object that names its JSON Schema dialect, or describes an object's
/// properties the way a tool's input schema does.
fn is_json_schema(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.contains_key("$schema")
        || object.get("type").and_then(Value::as_str) == Some("object")
            && object.get("properties").is_some_and(Value::is_object)
}

/// What the person reads of a failed call, as the desktop card shows it (`failedCallText` in
/// `ToolCallWithResponse.tsx`). The error's display is `<code>: <message>(<data>)`, so a refused
/// subagent printed "-32602: [tool_error …] …" (Phase C, the "Plain errors" item). The
/// message alone is shown when the data holds only what Biorouter added. Otherwise the whole
/// display is kept, because data a tool sent itself may explain the failure. The caller then
/// takes the taxonomy's header off.
fn failed_call_text(error: &rmcp::model::ErrorData) -> String {
    const BIOROUTER_ERROR_DATA_KEYS: [&str; 2] = ["error", "biorouterToolExecution"];
    let only_ours = match &error.data {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::Object(fields)) => fields
            .keys()
            .all(|key| BIOROUTER_ERROR_DATA_KEYS.contains(&key.as_str())),
        Some(_) => false,
    };
    if only_ours && !error.message.trim().is_empty() {
        error.message.to_string()
    } else {
        error.to_string()
    }
}

/// The spawn calls this terminal has shown and whose result it has not shown
/// yet, by request id. A tool response carries no tool name, so this is how
/// [`render_tool_response`] knows a failure is the spawn tool's: any tool can
/// print DR-19's words, and the person-only line is true only under Biorouter's
/// own refusal. Process-wide, as stdout is: the turn's messages can be rendered
/// from any runtime thread. Bounded, because a call whose result never arrives
/// (a cancelled turn) would otherwise stay for the life of the process.
static PENDING_SPAWN_CALLS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// How many shown calls of one kind a list holds whose result has not been shown.
const MAX_PENDING_CALLS: usize = 64;

fn note_spawn_call(request_id: &str) {
    remember_pending_call(
        &mut PENDING_SPAWN_CALLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        request_id,
    );
}

/// Whether `request_id` was a spawn call this terminal showed, forgetting it.
fn take_spawn_call(request_id: &str) -> bool {
    forget_pending_call(
        &mut PENDING_SPAWN_CALLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        request_id,
    )
}

/// The `execute_code` calls this terminal has shown and whose result it has
/// not shown yet, by request id, kept as [`PENDING_SPAWN_CALLS`] is. Only the
/// result of one of these is read for the calls its script ran (issue #525):
/// any tool can put a `biorouter/tool-calls` key in its own result meta, and
/// only code execution's records say what ran.
static PENDING_EXECUTE_CODE_CALLS: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());

fn note_execute_code_call(request_id: &str) {
    remember_pending_call(
        &mut PENDING_EXECUTE_CODE_CALLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        request_id,
    );
}

/// Whether `request_id` was an `execute_code` call this terminal showed,
/// forgetting it, so a result drawn twice lists its calls once.
fn take_execute_code_call(request_id: &str) -> bool {
    forget_pending_call(
        &mut PENDING_EXECUTE_CODE_CALLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        request_id,
    )
}

/// Whether `name` is the spawn tool, in either spelling: prefixed by the
/// workspace extension (BR-71), or bare from a prefix-stripping model.
pub(crate) fn is_spawn_tool_name(name: &str) -> bool {
    use biorouter::agents::subagent_tool::{SUBAGENT_TOOL_NAME, SUBAGENT_TOOL_PREFIXED};
    name == SUBAGENT_TOOL_PREFIXED || name == SUBAGENT_TOOL_NAME
}

/// Remember a shown request (a spawn, an `execute_code`), oldest dropped past
/// [`MAX_PENDING_CALLS`]. The full-screen view keeps lists of its own and calls
/// this too.
pub(crate) fn remember_pending_call(pending: &mut Vec<String>, request_id: &str) {
    if pending.iter().any(|id| id == request_id) {
        return;
    }
    if pending.len() >= MAX_PENDING_CALLS {
        pending.remove(0);
    }
    pending.push(request_id.to_string());
}

/// Whether `request_id` is in `pending`, removing it.
pub(crate) fn forget_pending_call(pending: &mut Vec<String>, request_id: &str) -> bool {
    match pending.iter().position(|id| id == request_id) {
        Some(at) => {
            pending.remove(at);
            true
        }
        None => false,
    }
}

/// Owner decision 4 (2026-11-12): the one line printed under a private chat's
/// refused public subagent (DR-19), for the person at the terminal, the same
/// line the desktop card adds. It is never part of the tool result, so the
/// model never reads it; this only prints it. `None` for any other failure,
/// and for any tool but the spawn tool, whatever its error says. The
/// full-screen view (`tui::app`) shows the same line.
pub(crate) fn spawn_refusal_person_line(
    was_spawn_call: bool,
    error_text: &str,
) -> Option<&'static str> {
    if !was_spawn_call {
        return None;
    }
    biorouter::agents::subagent_tool::person_only_spawn_refusal_hint(error_text)
}

/// A user-facing summary of an artifact resource or browser link emitted by a tool.
pub struct ArtifactNote {
    /// Human title derived from the `ui://` URI (e.g. "Volcano Plot").
    pub title: String,
    /// Where a standalone HTML copy was saved, if the artifact was HTML.
    pub saved_path: Option<std::path::PathBuf>,
    /// A browser-safe URL the terminal can expose as a clickable target.
    pub browser_url: Option<String>,
}

/// Text-only clients can name an older figure without decoding or writing its HTML.
pub(super) fn legacy_title(content: &rmcp::model::Content) -> Option<String> {
    if content
        .audience()
        .is_some_and(|roles| !roles.contains(&rmcp::model::Role::User))
    {
        return None;
    }
    let resource = &content.as_resource()?.resource;
    let (uri, mime_type) = match resource {
        ResourceContents::TextResourceContents { uri, mime_type, .. }
        | ResourceContents::BlobResourceContents { uri, mime_type, .. } => (uri, mime_type),
    };
    if !is_html_mime(mime_type.as_deref()?) {
        return None;
    }
    Some(sanitize_artifact_title(&figure_title(
        resource,
        title_from_ui_uri(uri)?,
    )))
}

/// A figure says its own title; its address only says its kind.
fn figure_title(resource: &ResourceContents, from_uri: String) -> String {
    let (ResourceContents::TextResourceContents { meta, .. }
    | ResourceContents::BlobResourceContents { meta, .. }) = resource;
    meta.as_ref()
        .and_then(|meta| meta.0.get(biorouter_mcp::a2ui::tools::ARTIFACT_META))
        .and_then(|figure| figure.get("title")?.as_str())
        .filter(|title| !title.trim().is_empty())
        .map_or(from_uri, str::to_owned)
}

/// Extract an [`ArtifactNote`] from a `ui://` resource or browser-safe resource
/// link. Shared by the classic renderer and TUI so both surface artifacts
/// identically.
pub fn artifact_note_from_content(content: &rmcp::model::Content) -> Option<ArtifactNote> {
    use rmcp::model::RawContent;

    if content
        .audience()
        .is_some_and(|audience| !audience.contains(&rmcp::model::Role::User))
    {
        return None;
    }

    if let RawContent::ResourceLink(link) = &content.raw {
        let browser_url = external_browser_url(&link.uri)?;
        let title = link
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| link.name.clone());
        return Some(ArtifactNote {
            title: sanitize_artifact_title(&title),
            saved_path: None,
            browser_url: Some(browser_url),
        });
    }

    let resource = content.as_resource()?;
    let linked_url = uri_list_browser_url(&resource.resource);
    let (uri, html) = match &resource.resource {
        ResourceContents::BlobResourceContents {
            uri,
            mime_type,
            blob,
            ..
        } => {
            let html = if mime_type.as_deref().is_some_and(is_html_mime)
                && blob.len() <= MAX_ENCODED_ARTIFACT_BYTES
            {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD
                    .decode(blob)
                    .ok()
                    .filter(|bytes| bytes.len() <= MAX_ARTIFACT_HTML_BYTES)
                    .and_then(|bytes| String::from_utf8(bytes).ok())
            } else {
                None
            };
            (uri.clone(), html)
        }
        ResourceContents::TextResourceContents {
            uri,
            mime_type,
            text,
            ..
        } => {
            let html = (mime_type.as_deref().is_some_and(is_html_mime)
                && text.len() <= MAX_ARTIFACT_HTML_BYTES)
                .then(|| text.clone());
            (uri.clone(), html)
        }
    };

    if let Some(browser_url) = external_browser_url(&uri) {
        let title = sanitize_artifact_title(&title_from_external_url(&browser_url));
        return Some(ArtifactNote {
            title,
            saved_path: None,
            browser_url: Some(browser_url),
        });
    }
    if !uri.starts_with("ui://") {
        return None;
    }
    if uri.len() > MAX_BROWSER_URL_BYTES {
        return None;
    }

    let title = sanitize_artifact_title(&figure_title(
        &resource.resource,
        title_from_ui_uri(&uri).unwrap_or_else(|| "Artifact".to_string()),
    ));
    let saved_path = html.and_then(|h| save_artifact_html(&uri, &h));
    let browser_url = saved_path
        .as_ref()
        .and_then(|path| url::Url::from_file_path(path).ok())
        .map(|url| url.to_string());
    Some(ArtifactNote {
        title,
        saved_path,
        browser_url: linked_url.or(browser_url),
    })
}

const MAX_ARTIFACT_HTML_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENCODED_ARTIFACT_BYTES: usize = (MAX_ARTIFACT_HTML_BYTES * 4 / 3) + 4;
const MAX_BROWSER_URL_BYTES: usize = 8 * 1024;
const MAX_URI_LIST_BYTES: usize = 64 * 1024;
const MAX_ENCODED_URI_LIST_BYTES: usize = (MAX_URI_LIST_BYTES * 4 / 3) + 4;
const MAX_APP_LAUNCH_NOTES: usize = 64;
const MAX_ARTIFACT_TITLE_CHARS: usize = 256;

fn is_html_mime(mime_type: &str) -> bool {
    matches!(
        mime_type.split(';').next().map(str::trim),
        Some(value)
            if value.eq_ignore_ascii_case("text/html")
                || value.eq_ignore_ascii_case("application/xhtml+xml")
    )
}

fn is_uri_list_mime(mime_type: &str) -> bool {
    mime_type
        .split(';')
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/uri-list"))
}

fn uri_list_browser_url(resource: &ResourceContents) -> Option<String> {
    let text = match resource {
        ResourceContents::TextResourceContents {
            mime_type, text, ..
        } if mime_type.as_deref().is_some_and(is_uri_list_mime)
            && text.len() <= MAX_URI_LIST_BYTES =>
        {
            text.clone()
        }
        ResourceContents::BlobResourceContents {
            mime_type, blob, ..
        } if mime_type.as_deref().is_some_and(is_uri_list_mime)
            && blob.len() <= MAX_ENCODED_URI_LIST_BYTES =>
        {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(blob)
                .ok()?;
            if bytes.len() > MAX_URI_LIST_BYTES {
                return None;
            }
            String::from_utf8(bytes).ok()?
        }
        _ => return None,
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(url) = external_browser_url(line) {
            return Some(url);
        }
    }
    None
}

fn external_browser_url(uri: &str) -> Option<String> {
    if uri.len() > MAX_BROWSER_URL_BYTES {
        return None;
    }
    let url = url::Url::parse(uri).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

/// A terminal-safe artifact title.
///
/// The drop set itself lives in [`sanitize_untrusted_label`] — the workspace's
/// single definition — because the preview panel needs the identical treatment
/// for the titles a *website* chooses, and two copies of a filter like this
/// drift until only one of them still covers the class that matters.
fn sanitize_artifact_title(title: &str) -> String {
    let sanitized = sanitize_untrusted_label(title, MAX_ARTIFACT_TITLE_CHARS);
    if sanitized.is_empty() {
        "Artifact".to_string()
    } else {
        sanitized
    }
}

fn title_from_external_url(uri: &str) -> String {
    url::Url::parse(uri)
        .ok()
        .and_then(|url| {
            url.path_segments()?
                .rfind(|segment| !segment.is_empty())
                .map(str::to_string)
                .or_else(|| url.host_str().map(str::to_string))
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Artifact link".to_string())
}

/// Extract live Application Drafter launch targets from result metadata. A normal
/// `launch_app` result uses one path; `execute_code` can aggregate several.
pub fn app_launch_notes(result: &rmcp::model::CallToolResult) -> Vec<ArtifactNote> {
    let Some(meta) = &result.meta else {
        return Vec::new();
    };
    let mut paths = meta
        .0
        .get("biorouter/app-paths")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .take(MAX_APP_LAUNCH_NOTES)
        .map(str::to_string)
        .collect::<Vec<_>>();
    if let Some(path) = meta
        .0
        .get("biorouter/app-path")
        .and_then(serde_json::Value::as_str)
    {
        paths.push(path.to_string());
    }
    paths.sort();
    paths.dedup();
    paths.truncate(MAX_APP_LAUNCH_NOTES);
    let linked_urls = result
        .content
        .iter()
        .filter(|content| {
            content
                .audience()
                .is_none_or(|audience| audience.contains(&rmcp::model::Role::User))
        })
        .filter_map(|content| match &content.raw {
            rmcp::model::RawContent::ResourceLink(link) => external_browser_url(&link.uri),
            _ => None,
        })
        .collect::<HashSet<_>>();

    paths
        .into_iter()
        .filter_map(|path| {
            let id = path.strip_prefix("/apps/")?.strip_suffix('/')?;
            biorouter_mcp::agent_drafter::store::validate_artifact_id(id).ok()?;
            let browser_url = app_browser_url(&path);
            if linked_urls.contains(&browser_url) {
                return None;
            }
            Some(ArtifactNote {
                title: format!("App: {id}"),
                saved_path: None,
                browser_url: Some(browser_url),
            })
        })
        .collect()
}

fn app_browser_url(path: &str) -> String {
    if let Some(base) = std::env::var("BIOROUTER_APP_BASE_URL")
        .ok()
        .and_then(|base| url::Url::parse(base.trim()).ok())
        .filter(|base| {
            matches!(base.scheme(), "http" | "https")
                && base.host_str().is_some()
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none()
        })
    {
        return format!("{}{}", base.as_str().trim_end_matches('/'), path);
    }
    let port = std::env::var("BIOROUTER_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(3000);
    format!("http://127.0.0.1:{port}{path}")
}

/// Derive a human title from a `ui://host/path` URI, mirroring the desktop's
/// `titleFromResourceUri`: title-case the path segments (e.g. `ui://volcano/plot`
/// → "Volcano Plot", `ui://dashboard/omics-summary` → "Dashboard Omics Summary").
fn title_from_ui_uri(uri: &str) -> Option<String> {
    if uri.len() > MAX_BROWSER_URL_BYTES {
        return None;
    }
    let rest = uri.strip_prefix("ui://")?;
    // Drop any query string / fragment before splitting the path.
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let parts: Vec<String> = rest
        .split('/')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| p.replace(['-', '_'], " "))
        .collect();
    if parts.is_empty() {
        return None;
    }
    let title = parts
        .iter()
        .flat_map(|p| p.split_whitespace())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

/// Save a standalone HTML artifact to a temp dir so a terminal user can open it
/// in a browser. Best-effort: returns None on any IO error.
fn save_artifact_html(_uri: &str, html: &str) -> Option<std::path::PathBuf> {
    use std::io::Write;

    if html.len() > MAX_ARTIFACT_HTML_BYTES {
        return None;
    }
    // Older charts reference pinned libraries by CDN URL. Substitute vendored
    // bytes before sandboxing, without granting the frame network access.
    let offline = biorouter_mcp::autovisualiser::inline_pinned_cdn_assets(html);
    if offline.len() > MAX_ARTIFACT_HTML_BYTES {
        return None;
    }
    let mut file = tempfile::Builder::new()
        .prefix("biorouter-artifact-")
        .suffix(".html")
        .tempfile()
        .ok()?;
    let html = wrap_artifact_for_browser(&offline);
    file.write_all(html.as_bytes()).ok()?;
    let (_file, path) = file.keep().ok()?;
    Some(path)
}

/// The policy a saved figure runs under: `default-src 'none'` with grants for
/// inline scripts and styles and `data:`/`blob:` assets, and nothing that
/// reaches the network, navigates, submits or nests a frame. The same list as
/// the desktop's `ARTIFACT_POLICY` (`ui/desktop/src/utils/artifactSecurity.ts`).
const ARTIFACT_POLICY: [&str; 13] = [
    "default-src 'none'",
    "script-src 'unsafe-inline' 'unsafe-eval' blob:",
    "style-src 'unsafe-inline'",
    "img-src data: blob:",
    "connect-src 'none'",
    "font-src data:",
    "frame-src 'none'",
    "worker-src blob:",
    "media-src data: blob:",
    "navigate-to 'none'",
    "form-action 'none'",
    "base-uri 'none'",
    "object-src 'none'",
];

/// The figure's own policy, written into its head.
fn artifact_browser_csp() -> String {
    ARTIFACT_POLICY.join("; ")
}

/// The policy of the page that holds the figure in a `srcdoc` frame.
///
/// It must grant everything the figure's policy grants, which is why it is
/// derived rather than written: a `srcdoc` document enforces its parent's policy
/// as well as its own, so a grant missing here is a grant the figure loses. The
/// hand-written `default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'`
/// this used to carry blocked every script in every saved figure. The figure
/// stays contained by its own identical policy and by the frame's sandbox (no
/// `allow-same-origin`, no `allow-top-navigation`); this page runs no script of
/// its own. The one difference is `frame-src`, because this page embeds a frame.
fn artifact_wrapper_csp() -> String {
    ARTIFACT_POLICY
        .iter()
        .map(|directive| {
            if *directive == "frame-src 'none'" {
                "frame-src 'self'"
            } else {
                directive
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// A Content-Security-Policy meta for `policy`. A plain string, not a raw one:
/// `r#"... content="#` ends the raw string at the attribute's opening quote,
/// which is how every saved figure once shipped with an unquoted policy that a
/// browser reads as a bare `default-src`.
fn csp_meta(policy: &str) -> String {
    format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{policy}\">")
}

fn inject_artifact_browser_csp(html: &str) -> String {
    let meta = csp_meta(&artifact_browser_csp());
    let meta = meta.as_str();

    let lower = html.to_ascii_lowercase();
    if let Some(html_start) = find_start_tag(&lower, "html") {
        let Some(prefix) = lower.get(..html_start) else {
            return format!("<head>{meta}</head>{html}");
        };
        if !is_document_preamble(prefix) {
            return format!("<head>{meta}</head>{html}");
        }
        if let Some(relative_end) = lower.get(html_start..).and_then(|tail| tail.find('>')) {
            let insert_at = html_start + relative_end + 1;
            let Some(remainder) = lower.get(insert_at..) else {
                return format!("<head>{meta}</head>{html}");
            };
            let whitespace = remainder.len() - remainder.trim_start().len();
            let head_start = insert_at + whitespace;
            if lower
                .get(head_start..)
                .is_some_and(|tail| find_start_tag(tail, "head") == Some(0))
            {
                if let Some(relative_end) = lower.get(head_start..).and_then(|tail| tail.find('>'))
                {
                    let head_end = head_start + relative_end + 1;
                    if let Some(secured) = insert_html_at(html, head_end, meta) {
                        return secured;
                    }
                }
            }
            if let Some(secured) = insert_html_at(html, insert_at, &format!("<head>{meta}</head>"))
            {
                return secured;
            }
        }
    }
    if let Some(head_start) = find_start_tag(&lower, "head") {
        if lower
            .get(..head_start)
            .is_some_and(|prefix| prefix.trim().is_empty())
        {
            if let Some(relative_end) = lower.get(head_start..).and_then(|tail| tail.find('>')) {
                let insert_at = head_start + relative_end + 1;
                if let Some(secured) = insert_html_at(html, insert_at, meta) {
                    return secured;
                }
            }
        }
    }
    format!("<head>{meta}</head>{html}")
}

fn insert_html_at(html: &str, index: usize, fragment: &str) -> Option<String> {
    let prefix = html.get(..index)?;
    let suffix = html.get(index..)?;
    let mut result = String::with_capacity(html.len() + fragment.len());
    result.push_str(prefix);
    result.push_str(fragment);
    result.push_str(suffix);
    Some(result)
}

fn wrap_artifact_for_browser(html: &str) -> String {
    let secured = inject_artifact_browser_csp(html);
    let srcdoc = secured
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\0', "\u{fffd}");
    format!(
        concat!(
            "<!doctype html><html><head><meta charset=\"utf-8\">",
            "{}",
            "<style>html,body,iframe{{width:100%;height:100%;margin:0;border:0;overflow:hidden}}",
            "body{{background:#fff}}</style></head><body>",
            "<iframe name=\"biorouter-artifact-preview\" title=\"Biorouter artifact preview\" ",
            "credentialless referrerpolicy=\"no-referrer\" ",
            "sandbox=\"allow-scripts allow-downloads\" ",
            "srcdoc=\"{}\"></iframe></body></html>"
        ),
        csp_meta(&artifact_wrapper_csp()),
        srcdoc
    )
}

fn is_document_preamble(prefix: &str) -> bool {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return true;
    }
    prefix
        .strip_prefix("<!doctype")
        .and_then(|doctype| doctype.find('>').and_then(|end| doctype.get(end + 1..)))
        .is_some_and(|remainder| remainder.trim().is_empty())
}

fn find_start_tag(html: &str, tag: &str) -> Option<usize> {
    let needle = format!("<{tag}");
    html.match_indices(&needle).find_map(|(offset, _)| {
        html.as_bytes()
            .get(offset + needle.len())
            .is_some_and(|byte| *byte == b'>' || byte.is_ascii_whitespace())
            .then_some(offset)
    })
}

/// Print the titled artifact signal (classic path).
fn render_artifact_note(note: &ArtifactNote) {
    println!(
        "\n  {} {}",
        style("◆").fg(ACCENT),
        style(format!("Artifact: {}", note.title)).bold()
    );
    match &note.browser_url {
        Some(url) => println!(
            "    {} {}",
            style("open in a browser:").dim(),
            style(url).fg(ACCENT)
        ),
        None => println!(
            "    {}",
            style("(no browser-safe preview URL was provided)").dim()
        ),
    }
}

pub fn render_error(message: &str) {
    // stderr, not stdout: error prose printed to stdout corrupts
    // `--output-format json`, whose document is the ONLY thing stdout may
    // carry (#31/#41 — the reporter's JSON file contained this prose).
    eprintln!("\n  {} {}\n", style("error:").red().bold(), message);
}

pub fn render_prompts(prompts: &HashMap<String, Vec<String>>) {
    println!();
    for (extension, prompts) in prompts {
        println!(" {}", style(extension));
        for prompt in prompts {
            println!("  - {}", style(prompt).cyan());
        }
    }
    println!();
}

pub fn render_prompt_info(info: &PromptInfo) {
    println!();
    if let Some(ext) = &info.extension {
        println!(" {}: {}", style("Extension"), ext);
    }
    println!(" Prompt: {}", style(&info.name).cyan().bold());
    if let Some(desc) = &info.description {
        println!("\n {}", desc);
    }
    render_arguments(info);
    println!();
}

fn render_arguments(info: &PromptInfo) {
    if let Some(args) = &info.arguments {
        println!("\n Arguments:");
        for arg in args {
            let required = arg.required.unwrap_or(false);
            let req_str = if required {
                style("(required)").red()
            } else {
                style("(optional)").dim()
            };

            println!(
                "  {} {} {}",
                style(&arg.name).yellow(),
                req_str,
                arg.description.as_deref().unwrap_or("")
            );
        }
    }
}

pub fn render_extension_success(name: &str) {
    println!();
    println!("  {} extension `{}`", style("added"), style(name).cyan(),);
    println!();
}

pub fn render_extension_error(name: &str, error: &str) {
    println!();
    println!(
        "  {} to add extension {}",
        style("failed").red(),
        style(name).red()
    );
    println!();
    println!("{}", style(error).dim());
    println!();
}

pub fn render_diverge_success(new_session_id: &str) {
    println!();
    println!(
        "  {} chat into a new window (session ID {})",
        style("diverged"),
        style(new_session_id).cyan()
    );
    println!(
        "  {}",
        style("the original chat is unchanged, keep chatting here").dim()
    );
    println!();
}

pub fn render_diverge_open_failed(new_session_id: &str, url: &str, error: &str) {
    println!();
    println!(
        "  {} the diverged chat (session ID {}) but couldn't open a window",
        style("created").yellow(),
        style(new_session_id).cyan()
    );
    println!("  {} {}", style("reason:").dim(), style(error).dim());
    println!(
        "  {} open Biorouter and run this link manually:",
        style("tip:").dim()
    );
    println!("  {}", style(url).cyan());
    println!();
}

pub fn render_builtin_success(names: &str) {
    println!();
    println!(
        "  {} builtin{}: {}",
        style("added"),
        if names.contains(',') { "s" } else { "" },
        style(names).cyan()
    );
    println!();
}

pub fn render_builtin_error(names: &str, error: &str) {
    println!();
    println!(
        "  {} to add builtin{}: {}",
        style("failed").red(),
        if names.contains(',') { "s" } else { "" },
        style(names).red()
    );
    println!();
    println!("{}", style(error).dim());
    println!();
}

fn render_text_editor_request(call: &CallToolRequestParams, debug: bool) {
    print_tool_header(call);

    // Print path first with special formatting
    if let Some(args) = &call.arguments {
        if let Some(Value::String(path)) = args.get("path") {
            println!(
                "{}: {}",
                style("path").dim(),
                style(shorten_path(path, debug))
            );
        }

        // Print other arguments normally, excluding path
        if let Some(args) = &call.arguments {
            let mut other_args = serde_json::Map::new();
            for (k, v) in args {
                if k != "path" {
                    other_args.insert(k.clone(), v.clone());
                }
            }
            if !other_args.is_empty() {
                print_params(&Some(other_args), 0, debug);
            }
        }
    }
    println!();
}

fn render_shell_request(call: &CallToolRequestParams, debug: bool) {
    print_tool_header(call);
    print_params(&call.arguments, 0, debug);
    println!();
}

fn render_execute_code_request(call: &CallToolRequestParams, debug: bool) {
    let tool_graph = call
        .arguments
        .as_ref()
        .and_then(|args| args.get("tool_graph"))
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty());

    let Some(tool_graph) = tool_graph else {
        return render_default_request(call, debug);
    };

    let count = tool_graph.len();
    let plural = if count == 1 { "" } else { "s" };
    print_section_rule(&format!("{} tool call{}", count, plural), "execute_code");

    for (i, node) in tool_graph.iter().filter_map(Value::as_object).enumerate() {
        // #525: the model's own words, shown as the calls the script ran are.
        let tool = executed_calls::person_safe_text(
            node.get("tool")
                .and_then(Value::as_str)
                .unwrap_or("unknown"),
        );
        let desc = executed_calls::person_safe_text(
            node.get("description")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let deps: Vec<_> = node
            .get("depends_on")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .map(|d| (d + 1).to_string())
            .collect();
        let deps_str = if deps.is_empty() {
            String::new()
        } else {
            format!(" (uses {})", deps.join(", "))
        };
        println!(
            "  {}. {}: {}{}",
            style(i + 1).dim(),
            style(tool).cyan(),
            style(desc),
            style(deps_str).dim()
        );
    }
    // The labels above are the model's own words. What the script really runs
    // is listed under its result; with `--debug` (or the full tool output
    // toggle) the script itself is shown here too, before it runs.
    if debug || get_show_full_tool_output() {
        if let Some(code) = call
            .arguments
            .as_ref()
            .and_then(|args| args.get("code"))
            .and_then(Value::as_str)
        {
            print_display_lines(&executed_calls::script_source_lines(code));
        }
    }
    println!();
}

/// Print the lines of an `execute_code` block (`executed_calls`), styled as
/// the rest of a tool call is: names and counts dim, tools as the graph's.
fn print_display_lines(lines: &[DisplayLine]) {
    for line in lines {
        let mut text = " ".repeat(line.indent);
        for (part, span) in &line.spans {
            let styled = match part {
                Part::Heading | Part::Note | Part::Name => style(span).dim(),
                Part::Tool => style(span).cyan(),
                Part::Value => style(span),
            };
            text.push_str(&styled.to_string());
        }
        println!("{text}");
    }
}

fn render_subagent_request(call: &CallToolRequestParams, debug: bool) {
    print_tool_header(call);

    if let Some(args) = &call.arguments {
        if let Some(Value::String(subworkflow)) = args.get("subworkflow") {
            println!(
                "{}: {}",
                style("subworkflow").dim(),
                style(subworkflow).cyan()
            );
        }

        if let Some(Value::String(instructions)) = args.get("instructions") {
            let display = if instructions.len() > 100 && !debug {
                safe_truncate(instructions, 100)
            } else {
                instructions.clone()
            };
            println!("{}: {}", style("instructions").dim(), style(display));
        }

        if let Some(Value::Object(params)) = args.get("parameters") {
            println!("{}:", style("parameters").dim());
            print_params(&Some(params.clone()), 1, debug);
        }

        let skip_keys = ["subworkflow", "instructions", "parameters"];
        let mut other_args = serde_json::Map::new();
        for (k, v) in args {
            if !skip_keys.contains(&k.as_str()) {
                other_args.insert(k.clone(), v.clone());
            }
        }
        if !other_args.is_empty() {
            print_params(&Some(other_args), 0, debug);
        }
    }

    println!();
}

fn render_todo_request(call: &CallToolRequestParams, _debug: bool) {
    print_tool_header(call);

    if let Some(args) = &call.arguments {
        if let Some(Value::String(content)) = args.get("content") {
            println!("{}: {}", style("content").dim(), style(content));
        }
    }
    println!();
}

fn render_default_request(call: &CallToolRequestParams, debug: bool) {
    print_tool_header(call);
    print_params(&call.arguments, 0, debug);
    println!();
}

// Helper functions

fn print_tool_header(call: &CallToolRequestParams) {
    let parts: Vec<_> = call.name.rsplit("__").collect();
    let name = parts.first().copied().unwrap_or("unknown");
    let namespace = parts
        .split_first()
        .map(|(_, s)| s.iter().rev().copied().collect::<Vec<_>>().join("__"))
        .unwrap_or_default();
    // A clear, accented "tool call" badge so it's unmistakable that the model is
    // invoking a tool — simple but distinctly indicative.
    println!();
    let ns = if namespace.is_empty() {
        String::new()
    } else {
        format!("  {}", style(format!("· {}", namespace)).dim())
    };
    println!(
        "{} {}{}",
        style(" ▸ tool call ").black().on_color256(137).bold(),
        style(name).fg(ACCENT).bold(),
        ns,
    );
}

// Respect NO_COLOR, as https://crates.io/crates/console already does
pub fn env_no_color() -> bool {
    // if NO_COLOR is defined at all disable colors
    std::env::var_os("NO_COLOR").is_none()
}

/// Render assistant markdown into styled terminal output: headings, bold,
/// tables, blockquotes, lists, links, and syntax-highlighted code blocks
/// (see `session::markdown`). Falls back to raw text when not on a TTY.
fn print_markdown(content: &str, theme: Theme) {
    if std::io::stdout().is_terminal() {
        let width = term_width().clamp(40, 100);
        let rendered = super::markdown::render_markdown(content, theme, width);
        print!("{rendered}");
        note_printed(&console::strip_ansi_codes(&rendered));
    } else {
        print!("{}", content);
        note_printed(content);
    }
}

/// Print text as syntax-highlighted *markdown source* via bat. Used for tool
/// output, which is data — re-flowing or re-styling it the way assistant
/// prose is rendered could distort file contents, paths, or logs.
fn print_markdown_source(content: &str, theme: Theme) {
    if std::io::stdout().is_terminal() {
        bat::PrettyPrinter::new()
            .input(bat::Input::from_bytes(content.as_bytes()))
            .theme(theme.as_str())
            .colored_output(env_no_color())
            .language("Markdown")
            .wrapping_mode(WrappingMode::NoWrapping(true))
            .print()
            .unwrap();
    } else {
        print!("{}", content);
    }
}

const INDENT: &str = "    ";

fn print_value_with_prefix(prefix: &String, value: &Value, debug: bool) {
    let prefix_width = measure_text_width(prefix.as_str());
    print!("{}", prefix);
    print_value(value, debug, prefix_width)
}

fn print_value(value: &Value, debug: bool, reserve_width: usize) {
    let max_width = Term::stdout()
        .size_checked()
        .map(|(_h, w)| (w as usize).saturating_sub(reserve_width));
    let show_full = get_show_full_tool_output();
    let formatted = match value {
        Value::String(s) => match (max_width, debug || show_full) {
            (Some(w), false) if s.len() > w => style(safe_truncate(s, w)),
            _ => style(s.to_string()),
        },
        Value::Number(n) => style(n.to_string()).yellow(),
        Value::Bool(b) => style(b.to_string()).yellow(),
        Value::Null => style("null".to_string()).dim(),
        _ => unreachable!(),
    };
    println!("{}", formatted);
}

fn print_params(value: &Option<JsonObject>, depth: usize, debug: bool) {
    let indent = INDENT.repeat(depth);

    if let Some(json_object) = value {
        for (key, val) in json_object.iter() {
            match val {
                Value::Object(obj) => {
                    println!("{}{}:", indent, style(key).dim());
                    print_params(&Some(obj.clone()), depth + 1, debug);
                }
                Value::Array(arr) => {
                    // Check if all items are simple values (not objects or arrays)
                    let all_simple = arr.iter().all(|item| {
                        matches!(
                            item,
                            Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null
                        )
                    });

                    if all_simple {
                        // Render inline for simple arrays, truncation will be handled by print_value if needed
                        let values: Vec<String> = arr
                            .iter()
                            .map(|item| match item {
                                Value::String(s) => s.clone(),
                                Value::Number(n) => n.to_string(),
                                Value::Bool(b) => b.to_string(),
                                Value::Null => "null".to_string(),
                                _ => unreachable!(),
                            })
                            .collect();
                        let joined_values = values.join(", ");
                        print_value_with_prefix(
                            &format!("{}{}: ", indent, style(key).dim()),
                            &Value::String(joined_values),
                            debug,
                        );
                    } else {
                        // Use the original multi-line format for complex arrays
                        println!("{}{}:", indent, style(key).dim());
                        for item in arr.iter() {
                            if let Value::Object(obj) = item {
                                println!("{}{}- ", indent, INDENT);
                                print_params(&Some(obj.clone()), depth + 2, debug);
                            } else {
                                println!("{}{}- {}", indent, INDENT, item);
                            }
                        }
                    }
                }
                _ => {
                    print_value_with_prefix(
                        &format!("{}{}: ", indent, style(key).dim()),
                        val,
                        debug,
                    );
                }
            }
        }
    }
}

fn shorten_path(path: &str, debug: bool) -> String {
    let home = etcetera::home_dir().ok();
    shorten_path_with_home(path, debug, home.as_deref())
}

fn shorten_path_with_home(path: &str, debug: bool, home: Option<&Path>) -> String {
    // In debug mode, return the full path
    if debug {
        return path.to_string();
    }

    let path = Path::new(path);

    // First try to convert to ~ if it's in home directory
    let path_str = if let Some(home) = home {
        if let Ok(stripped) = path.strip_prefix(home) {
            format!("~/{}", stripped.display())
        } else {
            path.display().to_string()
        }
    } else {
        path.display().to_string()
    };

    // If path is already short enough, return as is
    if path_str.len() <= 60 {
        return path_str;
    }

    let parts: Vec<_> = path_str.split('/').collect();

    // Keep the leading component plus the last few components in FULL, collapsing
    // only the middle into a single ellipsis. This preserves the readable
    // in-project path (…/project/src/module/file.rs) instead of abbreviating each
    // directory to a single letter (…/p/s/m/file.rs), which made it hard to tell
    // which file was being touched.
    const TAIL: usize = 4;
    if parts.len() <= TAIL + 2 {
        return path_str;
    }

    let mut shortened = vec![parts[0].to_string(), "…".to_string()];
    shortened.extend(parts[parts.len() - TAIL..].iter().map(|s| s.to_string()));
    shortened.join("/")
}

// Session display functions
/// The banner's `model` row: a Baseten decision model by its alias
/// (`joey-1`), as every other terminal surface names it, any other model by
/// its id.
fn banner_model(provider: &str, model: &str) -> String {
    crate::commands::decide::model_name(provider, model)
}

/// DR-33 (design §5): why this chat is public when its decision models made it
/// so, for the banner's privacy row and the terminal UI's header; `None` when
/// they did not (the chat's model is public, nothing public is named, or the
/// chat is private), and whenever privacy tiers are off (`enforced`, sampled
/// by the caller), when no notice about tiers is shown.
///
/// `bound_model_tier` is the tier of the model itself
/// (`Agent::bound_model_tier`), never the slot's: the question is whether the
/// decision models lowered a private model's chat. Read from the stored row,
/// the one record every process agrees on, so the banner says what the next
/// turn's Gate B will compute.
pub fn decision_privacy_reason(
    row: &biorouter::session::Session,
    bound_model_tier: biorouter::privacy::ProviderTier,
    enforced: bool,
) -> Option<String> {
    if !enforced {
        return None;
    }
    let axes = biorouter::privacy::decision_axes::from_row(row);
    if !axes.lowers(bound_model_tier) {
        return None;
    }
    axes.lowered_by().map(super::privacy::decision_reason)
}

#[allow(clippy::too_many_arguments)]
pub fn display_session_info(
    resume: bool,
    provider: &str,
    model: &str,
    session_id: &Option<String>,
    provider_instance: Option<&Arc<dyn biorouter::providers::base::Provider>>,
    // Issue #56 Task 31 / R10. The tier is a property of the CHAT, not of the
    // provider row above it: a public model bound to a private chat is exactly
    // the state the banner has to make visible, and reading it off
    // `provider_instance` would report the model's tier instead and say
    // "Private" for the one case that matters.
    privacy: biorouter::privacy::SessionClassification,
    // DR-33: [`decision_privacy_reason`], when decision models made the chat
    // public.
    decision_reason: Option<String>,
) {
    let headline = if resume {
        "resuming chat"
    } else if session_id.is_none() {
        "running without session"
    } else {
        "starting chat"
    };

    // Helper to print one aligned `label   value` row under the headline.
    let row = |label: &str, value: String| {
        println!(
            "    {:<9} {}",
            style(label).dim(),
            style(value).cyan().dim()
        );
    };

    println!("  {} {}", style("▌").fg(ACCENT), style(headline).bold());

    // A chat saved in the retired lead/worker mode still restores as a pair and
    // shows both models; every other chat shows a single model row.
    match provider_instance.and_then(|p| p.as_lead_worker()) {
        Some(lead_worker) => {
            let (lead_model, worker_model) = lead_worker.get_model_info();
            row("provider", provider.to_string());
            row("lead", lead_model);
            row("worker", worker_model);
        }
        None => {
            row("provider", provider.to_string());
            row("model", banner_model(provider, model));
        }
    }

    if let Some(id) = session_id {
        row("session", id.clone());
    }

    row(
        "privacy",
        format!("{} (at start)", super::privacy::tier_row(privacy)),
    );
    if let Some(reason) = decision_reason {
        row("", reason);
    }

    row(
        "workdir",
        std::env::current_dir().unwrap().display().to_string(),
    );

    // Surface the primary knowledge base — the base a `--kb`-less write lands
    // in — so chat-side knowledge tools have visible context.
    if let Ok(svc) = biorouter::knowledge::service::KnowledgeService::new_default() {
        if let Some(kb) = primary_kb_row(&svc, session_id) {
            row("knowledge", kb);
        }
    }
}

/// The `knowledge` row of the session banner: the base a `--kb`-less write
/// lands in **for this session**.
///
/// This used to pass `None` — the machine-wide pointer — even though the
/// session id was right there. A session can pin its own primary, and the
/// agent's `kb_*` tools resolve `primary_for_session(session_id)`, so the
/// banner announced one base while the very next KB-less write went to
/// another. `primary_for_session` is the only correct resolver: it knows the
/// difference between "this session never chose" (inherit the machine
/// pointer) and "this session explicitly has none" (show nothing).
fn primary_kb_row(
    svc: &biorouter::knowledge::service::KnowledgeService,
    session_id: &Option<String>,
) -> Option<String> {
    svc.primary_for_session(session_id.as_deref())
        .ok()
        .flatten()
}

/// Small, simple "Biorouter" wordmark banner (3 lines), rendered in the brand
/// coral at the top of the greeting.
pub(crate) const BIOROUTER_ASCII: &[&str] = &[
    "█▀▄ █ █▀█ █▀▄ █▀█ █ █ ▀█▀ █▀▀ █▀▄",
    "█▀▄ █ █ █ █▀▄ █ █ █ █  █  █▀▀ █▀▄",
    "▀▀  ▀ ▀▀▀ ▀ ▀ ▀▀▀ ▀▀▀  ▀  ▀▀▀ ▀ ▀",
];

pub fn display_greeting() {
    if !std::io::stdout().is_terminal() {
        println!(
            "\nBiorouter is running! Enter your instructions, or try asking what Biorouter can do.\n"
        );
        return;
    }

    println!();
    for line in BIOROUTER_ASCII {
        println!("  {}", style(line).fg(ACCENT).bold());
    }
    println!();
    println!(
        "  {}",
        style("Biorouter: integrated biomedical research environment").bold()
    );
    println!(
        "  {}",
        style("Enter your instructions, or type /help for commands").dim()
    );
    println!();
}

/// Display context window usage with both current and session totals
pub fn display_context_usage(total_tokens: usize, context_limit: usize) {
    use console::style;

    if context_limit == 0 {
        println!("Context: Error - context limit is zero");
        return;
    }

    // Calculate percentage used with bounds checking
    let percentage =
        (((total_tokens as f64 / context_limit as f64) * 100.0).round() as usize).min(100);

    // Render a contiguous meter bar:  ████████░░░░░░░░░░░░
    let bar_width = 20;
    let filled_cells =
        (((percentage as f64 / 100.0) * bar_width as f64).round() as usize).min(bar_width);
    let empty_cells = bar_width - filled_cells;

    // The filled portion carries a load-based color (a usage gauge, so green→red
    // semantics rather than the brand accent); the track stays dim.
    let filled = "█".repeat(filled_cells);
    let colored_fill = if percentage < 50 {
        style(filled)
    } else if percentage < 85 {
        style(filled).yellow()
    } else {
        style(filled).red()
    };
    let bar = format!(
        "{}{}{}{}",
        style("▕").dim(),
        colored_fill,
        style("░".repeat(empty_cells)).dim(),
        style("▏").dim(),
    );

    // Print a sparse, dim status line:  Context ▕████████░░░░░░░░░░░░▏ 37%  ·  74.2k / 200k
    println!(
        "{}  {} {}  {}  {}",
        style("Context").dim(),
        bar,
        style(format!("{}%", percentage)).dim(),
        style("·").dim(),
        style(format!(
            "{} / {}",
            human_count(total_tokens),
            human_count(context_limit)
        ))
        .dim(),
    );
}

/// Display cost information, if price data is available.
pub fn display_cost_usage(provider: &str, model: &str, input_tokens: usize, output_tokens: usize) {
    // Priced by the shared estimator (provider overrides, then the canonical
    // catalog), so the CLI's cost line, the server's `/config/pricing` and the
    // BR-35 per-reply dollar budget can never disagree about what a turn cost.
    if let Some(cost) = biorouter::providers::pricing::estimate_cost_usd(
        provider,
        model,
        input_tokens as u64,
        output_tokens as u64,
    ) {
        use console::style;
        eprintln!(
            "Cost: {} USD ({} tokens: in {}, out {})",
            style(format!("${:.4}", cost)).cyan(),
            input_tokens + output_tokens,
            input_tokens,
            output_tokens
        );
    }
}

pub struct McpSpinners {
    bars: HashMap<String, ProgressBar>,
    log_spinner: Option<ProgressBar>,

    multi_bar: MultiProgress,
}

impl Default for McpSpinners {
    fn default() -> Self {
        Self::new()
    }
}

impl McpSpinners {
    pub fn new() -> Self {
        McpSpinners {
            bars: HashMap::new(),
            log_spinner: None,
            multi_bar: MultiProgress::new(),
        }
    }

    pub fn log(&mut self, message: &str) {
        let spinner = self.log_spinner.get_or_insert_with(|| {
            let bar = self.multi_bar.add(
                ProgressBar::new_spinner()
                    .with_style(
                        ProgressStyle::with_template("{spinner:.green} {msg}")
                            .unwrap()
                            .tick_chars("⠋⠙⠚⠛⠓⠒⠊⠉"),
                    )
                    .with_message(message.to_string()),
            );
            bar.enable_steady_tick(Duration::from_millis(100));
            bar
        });

        spinner.set_message(message.to_string());
    }

    pub fn update(&mut self, token: &str, value: f64, total: Option<f64>, message: Option<&str>) {
        let bar = self.bars.entry(token.to_string()).or_insert_with(|| {
            if let Some(total) = total {
                self.multi_bar.add(
                    ProgressBar::new((total * 100_f64) as u64).with_style(
                        ProgressStyle::with_template("[{elapsed}] {bar:40} {pos:>3}/{len:3} {msg}")
                            .unwrap(),
                    ),
                )
            } else {
                self.multi_bar.add(ProgressBar::new_spinner())
            }
        });
        bar.set_position((value * 100_f64) as u64);
        if let Some(msg) = message {
            bar.set_message(msg.to_string());
        }
    }

    pub fn hide(&mut self) -> Result<(), Error> {
        self.bars.iter_mut().for_each(|(_, bar)| {
            bar.disable_steady_tick();
        });
        if let Some(spinner) = self.log_spinner.as_mut() {
            spinner.disable_steady_tick();
        }
        self.multi_bar.clear()
    }
}

/// Render a full sample of the CLI's visual surfaces to stdout. Used by the
/// `preview_tui` example to eyeball the styling without a live session.
pub fn preview() {
    display_greeting();

    // Session info (single-model variant; no provider instance needed).
    let sid = Some("ab12cd34-ef56".to_string());
    display_session_info(
        false,
        "versa_azure",
        "gpt-5.2",
        &sid,
        None,
        biorouter::privacy::SessionClassification::Private,
        None,
    );
    display_session_info(
        false,
        "versa_azure",
        "gpt-5.5",
        &sid,
        None,
        biorouter::privacy::SessionClassification::Public,
        Some("public because monitor \"Done\" uses joey-1 · Baseten".to_string()),
    );

    // Section rules for a few representative tools.
    print_section_rule("text_editor", "developer");
    println!(
        "{}: {}",
        style("path").dim(),
        style("~/Desktop/biorouter/crates/biorouter-cli/src/session/output.rs")
    );
    print_section_rule("shell", "developer");
    println!(
        "{}: {}",
        style("command").dim(),
        style("cargo test -p biorouter-cli")
    );
    print_section_rule("3 tool calls", "execute_code");

    // Context meter at a few load levels.
    println!();
    display_context_usage(41_000, 200_000);
    display_context_usage(128_000, 200_000);
    display_context_usage(188_000, 200_000);

    // Task execution block.
    println!();
    println!("{}", super::task_execution_display::preview_block());

    // Status messages.
    render_extension_success("knowledge");
    render_error("could not reach provider endpoint (timeout)");
}

#[cfg(test)]
mod tests {

    /// The classic CLI re-reads its theme at each prompt (agent-settings S5): a theme a settings
    /// tool saved shows from the next reply, and a theme `/t` set stays until the configuration
    /// changes again.
    #[test]
    #[serial_test::serial]
    fn the_classic_cli_rereads_its_theme_at_the_prompt() {
        if std::env::var("BIOROUTER_CLI_THEME").is_ok() {
            // The environment pins the theme, which is what a re-read keeps.
            return;
        }
        let config = Config::global();
        let original = config.get_param::<String>("BIOROUTER_CLI_THEME").ok();
        super::reload_display_settings();
        config.set_param("BIOROUTER_CLI_THEME", "light").unwrap();
        super::reload_display_settings();
        assert_eq!(super::get_theme(), super::Theme::Light);
        config.set_param("BIOROUTER_CLI_THEME", "dark").unwrap();
        super::reload_display_settings();
        assert_eq!(super::get_theme(), super::Theme::Dark);
        super::set_theme(super::Theme::Ansi);
        super::reload_display_settings();
        assert_eq!(super::get_theme(), super::Theme::Ansi);
        match original {
            Some(value) => config.set_param("BIOROUTER_CLI_THEME", value).unwrap(),
            None => {
                let _ = config.delete("BIOROUTER_CLI_THEME");
            }
        }
    }

    // must skip lane_b_renderer_capture_child; each child invokes that exact helper.
    fn lane_b_capture_renderer(case: &str) -> String {
        capture_renderer_child(
            "session::output::tests::lane_b_renderer_capture_child",
            "BIOROUTER_LANE_B_RENDER_CASE",
            case,
        )
    }

    /// What the child test `child` prints for `case` (passed in `case_var`), its
    /// colours stripped. The renderers print to the real stdout, so a child
    /// process is the seam that captures them.
    fn capture_renderer_child(child: &str, case_var: &str, case: &str) -> String {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", child, "--nocapture", "--test-threads=1"])
            .env(case_var, case)
            .env("BIOROUTER_CLI_MIN_PRIORITY", "0")
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "renderer child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout =
            String::from_utf8(output.stdout).expect("renderer stdout must stay valid UTF-8");
        assert!(
            stdout.contains("test result: ok. 1 passed"),
            "child did not run exactly one helper: {stdout}"
        );
        console::strip_ansi_codes(&stdout).into_owned()
    }

    #[test]
    fn classic_a2ui_capture_child() {
        let Ok(case) = std::env::var("BIOROUTER_A2UI_RENDER_CASE") else {
            return;
        };
        let (request, response) = crate::session::a2ui::fixtures::tool_pair();
        let prose = Message::assistant().with_text(crate::session::a2ui::fixtures::fenced());
        let mut views = crate::session::a2ui::ToolCalls::default();
        let forged = crate::session::a2ui::fixtures::forged_pair();
        let subagent = crate::session::a2ui::fixtures::subagent_result(Some("Which fruit tree?"));
        for message in [prose, subagent, forged, request, response] {
            render_message_with_calls(&message, case == "debug", &mut views);
        }
    }

    #[test]
    fn classic_a2ui_portions_are_readable_when_piped_even_in_debug() {
        for case in ["text", "debug"] {
            let shown = capture_renderer_child(
                "session::output::tests::classic_a2ui_capture_child",
                "BIOROUTER_A2UI_RENDER_CASE",
                case,
            );
            assert_eq!(shown.matches("Which fruit?").count(), 2, "{shown}");
            assert!(shown.contains("Literal user text"));
            assert!(shown.contains("Express result"));
            assert!(!shown.contains("createSurface") && !shown.contains("root = Text"));
            let subagent = "\nSubagent stopped to ask: part 1\nWhich fruit tree?\n";
            assert!(shown.contains(subagent), "{shown}");
            assert!(!shown.contains("workspace-injection"), "{shown}");
        }
    }

    #[tokio::test]
    async fn classic_vega_lite_link_only_capture_child() {
        let Ok(case) = std::env::var("BIOROUTER_VEGA_LITE_RENDER_CASE") else {
            return;
        };
        let (request, response) = crate::session::a2ui::fixtures::vega_lite_revision().await;
        let mut views = crate::session::a2ui::ToolCalls::default();
        for message in [request, response] {
            render_message_with_calls(&message, case == "debug", &mut views);
        }
    }

    #[test]
    fn classic_vega_lite_link_only_when_piped() {
        for case in ["normal", "debug"] {
            let shown = capture_renderer_child(
                "session::output::tests::classic_vega_lite_link_only_capture_child",
                "BIOROUTER_VEGA_LITE_RENDER_CASE",
                case,
            );
            crate::session::a2ui::fixtures::assert_vega_lite_link_only(&shown);
        }
    }

    #[test]
    fn issue525_only_matching_pending_requests_can_show_call_records() {
        for case in ["wrong-response-id", "unsolicited-meta"] {
            let shown = lane_b_capture_renderer(case);
            assert!(!shown.contains("EVALUATED_ONLY_525"), "{case}: {shown}");
        }
        let shown = lane_b_capture_renderer("repeated-response");
        assert_eq!(shown.matches("EVALUATED_ONLY_525").count(), 1, "{shown}");
    }

    #[test]
    fn issue525_omitted_calls_are_named_and_malformed_records_are_skipped() {
        let shown = lane_b_capture_renderer("dropped-meta");
        assert!(shown.contains("EVALUATED_ONLY_525"), "{shown}");
        assert!(shown.contains("5 additional calls not recorded"), "{shown}");
        assert!(!shown.contains("SHOULD_NOT_RENDER_525"), "{shown}");
    }

    /// Issue #525 through the real producer: an `execute_code` call the
    /// extension really ran, drawn as `biorouter run` draws it.
    #[tokio::test]
    async fn issue525_producer_capture_child() {
        let Ok(case) = std::env::var("BIOROUTER_ISSUE525_PRODUCER_CASE") else {
            return;
        };
        let (request, response) =
            super::executed_calls::producer::run_execute_code("producer-525").await;
        let debug = case == "debug";
        render_tool_request(&request, Theme::Ansi, debug);
        render_tool_response(&response, Theme::Ansi, debug, false);
    }

    #[test]
    fn issue525_the_transcript_lists_what_the_real_producer_ran() {
        use super::executed_calls::producer::{evaluated_token, EVALUATED_WORD, LABEL};
        for case in ["default", "debug"] {
            let shown = capture_renderer_child(
                "session::output::tests::issue525_producer_capture_child",
                "BIOROUTER_ISSUE525_PRODUCER_CASE",
                case,
            );
            assert!(shown.contains(LABEL), "{case}: the graph heading: {shown}");
            assert!(shown.contains("executed calls (2)"), "{case}: {shown}");
            assert!(shown.contains("developer/shell"), "{case}: {shown}");
            assert!(
                shown.contains(&format!("command: test -n {EVALUATED_WORD}")),
                "{case}: the evaluated command: {shown}"
            );
            assert!(
                !shown.contains(&evaluated_token()),
                "{case}: a credential the script assembled reached the terminal: {shown}"
            );
            assert!(shown.contains("[REDACTED:api-token]"), "{case}: {shown}");
        }
    }

    #[test]
    fn lane_b_renderer_capture_child() {
        let Ok(case) = std::env::var("BIOROUTER_LANE_B_RENDER_CASE") else {
            return;
        };
        let debug = case.ends_with("-debug");
        let graph = if case == "empty-graph" {
            serde_json::json!([])
        } else {
            serde_json::json!([{"tool": "developer/shell", "description": "list files"}])
        };
        let request_name = if case == "foreign-meta" {
            "developer__shell"
        } else {
            "code_execution__execute_code"
        };
        let request = ToolRequest {
            id: "lane-b-render-525".into(),
            tool_call: Ok(CallToolRequestParams {
                task: None, name: request_name.into(),
                arguments: Some(serde_json::json!({"tool_graph": graph, "code": "// SOURCE_ONLY_525; actual arguments exist only in result metadata"}).as_object().unwrap().clone()),
                meta: None,
            }),
            metadata: None, tool_meta: None,
        };
        if case != "unsolicited-meta" {
            render_tool_request(&request, Theme::Ansi, debug);
        }
        if case == "empty-graph" {
            return;
        }
        let args = match case.as_str() {
            "long-default" | "long-debug" => serde_json::to_string(
                &serde_json::json!({"command": format!("printf {}TAIL_525", "🧬".repeat(256))}),
            )
            .unwrap(),
            "redaction-debug" => serde_json::to_string(
                &serde_json::json!({"command": format!("printf sk-proj-{}", "Y".repeat(40))}),
            )
            .unwrap(),
            "malformed-meta" => "{\"command\":\"printf ACTUAL_TRUNCATED_525…".into(),
            _ => serde_json::to_string(
                &serde_json::json!({"command": "printf EVALUATED_ONLY_525 && uname -a"}),
            )
            .unwrap(),
        };
        let mut result = CallToolResult::success(Vec::new());
        result.meta = Some(Meta(
            serde_json::json!({"biorouter/tool-calls": [{
                "tool": "developer__shell", "args": args, "status": "ok", "result_bytes": 0
            }]})
            .as_object()
            .unwrap()
            .clone(),
        ));
        if case == "dropped-meta" {
            let meta = result.meta.as_mut().unwrap();
            meta.insert("biorouter/tool-calls-dropped".into(), serde_json::json!(5));
            meta.get_mut("biorouter/tool-calls")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .extend([
                    serde_json::json!({"tool": "bad", "args": 7, "status": "ok"}),
                    serde_json::json!({"tool": "bad", "args": "SHOULD_NOT_RENDER_525"}),
                ]);
        }
        let response = ToolResponse {
            id: if case == "wrong-response-id" {
                "unrelated-response-525".into()
            } else {
                request.id
            },
            tool_result: Ok(result),
            metadata: None,
        };
        let before = response.tool_result.as_ref().unwrap().meta.clone();
        render_tool_response(&response, Theme::Ansi, debug, false);
        assert_eq!(response.tool_result.as_ref().unwrap().meta, before);
        if case == "repeated-response" {
            render_tool_response(&response, Theme::Ansi, debug, false);
        }
    }

    #[test]
    fn issue525_transcript_uses_evaluated_meta_not_only_graph_label() {
        let shown = lane_b_capture_renderer("evaluated");
        assert!(
            shown.contains("list files"),
            "existing graph heading disappeared: {shown}"
        );
        assert!(
            shown.contains("developer"),
            "real tool name missing: {shown}"
        );
        assert!(
            shown.contains("EVALUATED_ONLY_525"),
            "actual evaluated command missing: {shown}"
        );
        assert!(
            shown.contains("uname -a"),
            "compound command missing: {shown}"
        );
    }

    #[test]
    fn issue525_default_truncates_utf8_and_debug_shows_recorded_tail() {
        let compact = lane_b_capture_renderer("long-default");
        let debug = lane_b_capture_renderer("long-debug");
        assert!(
            compact.contains("printf"),
            "evaluated arguments absent: {compact}"
        );
        assert!(
            !compact.contains("TAIL_525"),
            "default display did not truncate"
        );
        assert!(
            debug.contains("TAIL_525"),
            "debug must show the complete recorded arguments"
        );
        assert!(debug.contains('🧬'));
    }

    #[test]
    fn issue525_existing_token_redaction_applies_even_in_debug() {
        let shown = lane_b_capture_renderer("redaction-debug");
        assert!(
            shown.contains("REDACTED"),
            "the existing redactor was not used: {shown}"
        );
        assert!(!shown.contains(&format!("sk-proj-{}", "Y".repeat(40))));
    }

    #[test]
    fn issue525_empty_graph_keeps_the_default_request_fallback() {
        let shown = lane_b_capture_renderer("empty-graph");
        assert!(
            shown.contains("SOURCE_ONLY_525"),
            "empty graph no longer uses the default renderer: {shown}"
        );
    }

    #[test]
    fn issue525_foreign_result_meta_is_not_executed_call_evidence() {
        let shown = lane_b_capture_renderer("foreign-meta");
        assert!(
            !shown.contains("EVALUATED_ONLY_525"),
            "another tool's metadata was shown as native executed calls: {shown}"
        );
    }

    #[test]
    fn issue525_truncated_args_remain_visible_without_json_parse_panics() {
        let shown = lane_b_capture_renderer("malformed-meta");
        assert!(
            shown.contains("ACTUAL_TRUNCATED_525"),
            "truncated producer args were silently dropped: {shown}"
        );
    }

    use super::*;
    use base64::Engine as _;
    use rmcp::model::{CallToolResult, Content, Meta, RawResource, ResourceContents};

    /// A Public row whose default decision model is Baseten's joey-1, with
    /// the person's basis when `basis`.
    fn lowered_row(basis: bool) -> biorouter::session::Session {
        use biorouter::decision::settings::{
            DecisionSettings, DECISION_SETTINGS_STATE, DECISION_SETTINGS_VERSION,
        };
        use biorouter::privacy::decision_axes::{
            BasisAuthor, PublicBasis, PUBLIC_BASIS_STATE, PUBLIC_BASIS_VERSION,
        };
        let mut row = biorouter::session::Session {
            id: "20261110_1".to_string(),
            ..Default::default()
        };
        let settings = DecisionSettings {
            default_model: Some(biorouter::decision::DecisionModelRef::new(
                "baseten_decision",
                "joey-1",
            )),
            monitors: Vec::new(),
        };
        row.extension_data.set_extension_state(
            DECISION_SETTINGS_STATE,
            DECISION_SETTINGS_VERSION,
            serde_json::to_value(&settings).unwrap(),
        );
        if basis {
            let record = PublicBasis::new(
                &row.id,
                BasisAuthor::Person,
                "cli",
                vec!["baseten_decision/joey-1".to_string()],
            );
            row.extension_data.set_extension_state(
                PUBLIC_BASIS_STATE,
                PUBLIC_BASIS_VERSION,
                serde_json::to_value(&record).unwrap(),
            );
        }
        row
    }

    /// DR-33 (design §5): the banner says why a private model's chat is
    /// public, and only then: not for a public model's chat, not for a public
    /// name nobody accepted (no basis, so it lowers nothing), not for a chat
    /// that is private, and not with privacy tiers off.
    #[test]
    fn the_banner_says_why_decision_models_made_a_private_models_chat_public() {
        use biorouter::privacy::{ProviderTier, SessionClassification};
        assert_eq!(
            decision_privacy_reason(&lowered_row(true), ProviderTier::Private, true).as_deref(),
            Some("public because the default decision model is joey-1 · Baseten")
        );
        assert_eq!(
            decision_privacy_reason(&lowered_row(true), ProviderTier::Public, true),
            None,
            "a public model's chat is public by its model"
        );
        assert_eq!(
            decision_privacy_reason(&lowered_row(false), ProviderTier::Private, true),
            None,
            "a public name with no basis lowers nothing"
        );
        let mut private = lowered_row(true);
        private.privacy_tier = SessionClassification::Private;
        assert_eq!(
            decision_privacy_reason(&private, ProviderTier::Private, true),
            None,
            "a private chat's names are inert"
        );
        assert_eq!(
            decision_privacy_reason(&lowered_row(true), ProviderTier::Private, false),
            None,
            "no tier notice with privacy tiers off"
        );
    }

    #[test]
    fn the_banner_names_a_baseten_decision_model_by_its_alias() {
        assert_eq!(
            banner_model(
                "baseten_decision",
                "decision-models/baseten-mammoth-27b-latest"
            ),
            "mammoth-1"
        );
        assert_eq!(banner_model("ollama_decision", "tev1:0.8b"), "tev1:0.8b");
        assert_eq!(banner_model("openai", "gpt-6-sol"), "gpt-6-sol");
    }

    /// The classic CLI prints a turn's decision marker as one dim line per
    /// origin, on a line of its own, and nothing of the notice's own
    /// sentence; any other message prints its content.
    #[test]
    fn a_decision_marker_prints_one_line_per_origin_and_nothing_else() {
        use biorouter::decision::log::{DecisionTurnMarker, DecisionTurnMarkerItem};
        use biorouter::decision::DecisionOrigin;
        let item = |origin, label: &str, count, fired| DecisionTurnMarkerItem {
            origin,
            origin_id: None,
            label: label.to_string(),
            count,
            calls: count,
            passed: 0,
            failed: count,
            errors: 0,
            last_pass_probability: None,
            fired,
        };
        let mut marker = Message::assistant().with_text(
            "Decision models: monitor 'Form reached' checked 18 times, fired; decide: 600 chunks",
        );
        marker.metadata.decision_summary = Some(DecisionTurnMarker {
            turn_id: "t1".into(),
            items: vec![
                item(DecisionOrigin::Monitor, "Form reached", 18, true),
                item(DecisionOrigin::Tool, "decide", 600, false),
            ],
        });
        let lines = decision_marker_lines(&marker).expect("a marker prints its own lines");
        assert_eq!(
            lines.len(),
            2,
            "one line per origin, not per call: {lines:?}"
        );
        assert!(lines.iter().all(|line| line.starts_with("◇ ")), "{lines:?}");
        // R1: a monitor's checks are "quiet" (or "fired"), never "failed",
        // and the fired flag is not said a second time after its counts.
        assert_eq!(
            lines[0],
            "◇ Monitor 'Form reached': 18 checks this turn · 18 quiet"
        );
        assert!(!lines[1].contains("fired"), "{}", lines[1]);
        assert!(!lines.join(" ").contains("failed"), "{lines:?}");
        // D-1: the block starts on its own line, never on the reply's last.
        assert_eq!(
            decision_marker_block(&lines, true),
            format!("\n{}\n{}", lines[0], lines[1])
        );
        // ...and adds no blank line when the reply already ended its line.
        assert_eq!(
            decision_marker_block(&lines, false),
            format!("{}\n{}", lines[0], lines[1])
        );
        assert_eq!(ends_mid_line("cohort size: 1."), Some(true));
        assert_eq!(ends_mid_line("cohort size: 1.\n"), Some(false));
        assert_eq!(ends_mid_line(""), None, "empty text moves nothing");
        assert!(
            lines.iter().all(|line| !line.contains("Decision models:")),
            "the notice's sentence is not printed as well: {lines:?}"
        );
        assert_eq!(
            decision_marker_lines(&Message::assistant().with_text("Hello.")),
            None
        );
    }

    /// The default floor shows the tool output that tools actually produce.
    ///
    /// ⚠ The first assertion is the bug: the floor was 0.5, and the only
    /// priorities emitted anywhere in this repo are 0.2 (`text_editor`) and 0.0
    /// (`developer`, `analyze`). Every one of them is below 0.5, so the gate
    /// rejected all of them and the classic renderer printed nothing in its
    /// default configuration. Restore 0.5 and this fails.
    ///
    /// The rest pin what must NOT change while fixing that: a raised floor
    /// still filters, and an unannotated result is still hidden outside debug.
    /// Turning the second clause into "show anything without a priority" would
    /// spill raw protocol chatter into the transcript, and a floor of 0.0 makes
    /// that mistake easy to reach for.
    #[test]
    fn the_default_priority_floor_shows_real_tool_output() {
        for emitted in [0.0_f32, 0.2] {
            assert!(
                content_clears_priority_gate(Some(emitted), DEFAULT_CLI_MIN_PRIORITY, false),
                "priority {emitted} is a value tools really emit and must be shown by default"
            );
        }

        assert!(
            !content_clears_priority_gate(Some(0.2), 0.5, false),
            "a floor the user raised must still filter"
        );

        assert!(
            !content_clears_priority_gate(None, DEFAULT_CLI_MIN_PRIORITY, false),
            "an unannotated result stays hidden outside debug, floor or no floor"
        );
        assert!(
            content_clears_priority_gate(None, DEFAULT_CLI_MIN_PRIORITY, true),
            "and visible in debug"
        );
    }

    /// The code default and the two documented defaults are one number.
    ///
    /// They disagreed for the entire life of the file, and nothing noticed
    /// because a default is only wrong in its effects. Read the value out of
    /// both tables rather than restating it here, so this fails whichever side
    /// moves.
    #[test]
    fn the_documented_default_is_the_one_the_code_uses() {
        for (doc, text) in [
            (
                "docs/configuration/environment-variables.md",
                include_str!("../../../../docs/configuration/environment-variables.md"),
            ),
            (
                "docs/configuration/config-file-reference.md",
                include_str!("../../../../docs/configuration/config-file-reference.md"),
            ),
        ] {
            let row = text
                .lines()
                .find(|l| l.contains("BIOROUTER_CLI_MIN_PRIORITY"))
                .unwrap_or_else(|| panic!("{doc} no longer documents BIOROUTER_CLI_MIN_PRIORITY"));
            let documented = row
                .split('|')
                .map(str::trim)
                .filter_map(|cell| cell.parse::<f32>().ok())
                .next()
                .unwrap_or_else(|| panic!("{doc}: no numeric default in its row: {row}"));
            assert_eq!(
                documented, DEFAULT_CLI_MIN_PRIORITY,
                "{doc} documents {documented} but the code uses {DEFAULT_CLI_MIN_PRIORITY}"
            );
        }
    }

    /// The classic renderer prints the tool's output, not the guardrail's
    /// envelope around it.
    ///
    /// ⚠ A source check, because this path cannot be observed from a test:
    /// `render_tool_response` writes through `print_markdown_source`, which
    /// hands the text to `bat` and out to the real stdout. There is no seam to
    /// capture and no value returned, so the alternative to reading the source
    /// is asserting nothing at all.
    ///
    /// What it pins is the realistic regression: the display branch going back
    /// to printing `text.text` straight. It deliberately does NOT require the
    /// `{:#?}` debug branch to unwrap, which is a structural dump for
    /// diagnosis and is meant to show the wire format.
    #[test]
    fn the_classic_renderer_unframes_tool_output_before_printing_it() {
        let src = include_str!("output.rs");
        let (_, body) = src
            .split_once("fn render_tool_response(")
            .expect("render_tool_response is gone");
        let (body, _) = body
            .split_once("\n}\n")
            .expect("could not find the end of render_tool_response");

        assert!(
            body.contains("unframe_tool_output"),
            "render_tool_response no longer strips the guardrail frame, so every tool result \
             prints its `<tool-output untrusted=...>` envelope at the terminal"
        );
        assert!(
            !body.contains("print_markdown_source(&text.text"),
            "the display branch is printing the framed text directly again; it must pass \
             through unframe_tool_output first"
        );
    }

    fn embedded_html(uri: &str, mime_type: &str, html: &str) -> Content {
        Content::resource(ResourceContents::BlobResourceContents {
            uri: uri.to_string(),
            mime_type: Some(mime_type.to_string()),
            blob: base64::engine::general_purpose::STANDARD.encode(html),
            meta: None,
        })
    }

    #[test]
    fn test_title_from_ui_uri() {
        // Auto Visualiser chart URIs → titled artifacts (mirrors the desktop).
        assert_eq!(
            title_from_ui_uri("ui://volcano/plot").as_deref(),
            Some("Volcano Plot")
        );
        assert_eq!(
            title_from_ui_uri("ui://line/chart").as_deref(),
            Some("Line Chart")
        );
        // Dashboard slugs are hyphen/underscore separated and title-cased.
        assert_eq!(
            title_from_ui_uri("ui://dashboard/omics-summary").as_deref(),
            Some("Dashboard Omics Summary")
        );
        assert_eq!(
            title_from_ui_uri("ui://report/qc_report").as_deref(),
            Some("Report Qc Report")
        );
        // Query/fragment segments are ignored.
        assert_eq!(
            title_from_ui_uri("ui://bar/chart?v=2#top").as_deref(),
            Some("Bar Chart")
        );
        // Not a ui:// URI, or empty → None.
        assert_eq!(title_from_ui_uri("file:///tmp/x.html"), None);
        assert_eq!(title_from_ui_uri("ui://"), None);
    }

    #[test]
    fn historical_figure_uses_the_local_library_in_a_sandbox() {
        let html = concat!(
            "<html><head><script src=\"https://cdn.jsdelivr.net/npm/chart.js@4.5.0/dist/chart.umd.min.js\" ",
            "crossorigin=\"anonymous\"></script>\n</head><body></body></html>"
        );
        let content = embedded_html("ui://line/chart", "text/html", html);
        assert_eq!(legacy_title(&content).as_deref(), Some("Line Chart"));
        let path = artifact_note_from_content(&content)
            .unwrap()
            .saved_path
            .unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(saved.len() > 100_000);
        assert!(!saved.contains("cdn.jsdelivr.net/npm/chart.js@4.5.0"));
        assert!(saved.contains("connect-src 'none'"));
        assert!(saved.contains("sandbox=\"allow-scripts allow-downloads\""));
    }

    #[test]
    fn ui_html_artifact_is_saved_as_a_browser_url() {
        let html = "<!doctype html><title>Safe preview</title>";
        let content = embedded_html("ui://chart/safe-preview", "text/html; charset=utf-8", html);
        let note = artifact_note_from_content(&content).expect("artifact note");

        assert_eq!(note.title, "Chart Safe Preview");
        let path = note.saved_path.expect("saved HTML path");
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains(html));
        assert!(saved.contains("Content-Security-Policy"));
        assert!(saved.contains("connect-src 'none'"));
        assert!(saved.contains("navigate-to 'none'"));
        assert!(saved.contains("sandbox=\"allow-scripts allow-downloads\""));
        assert!(saved.contains("credentialless referrerpolicy=\"no-referrer\""));
        assert!(!saved.contains("allow-same-origin"));
        assert_eq!(
            note.browser_url.as_deref(),
            url::Url::from_file_path(&path)
                .ok()
                .map(|url| url.to_string())
                .as_deref()
        );
        assert!(
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(
                    |name| name.starts_with("biorouter-artifact-") && name.ends_with(".html")
                )
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_figure_is_listed_under_its_own_title() {
        let mut content = embedded_html("ui://boxplot/chart", "text/html", "<p>plot</p>");
        assert_eq!(legacy_title(&content).as_deref(), Some("Boxplot Chart"));
        for (title, shown) in [
            (
                serde_json::json!("Expression by stage"),
                "Expression by stage",
            ),
            (serde_json::json!("Red \u{1b}[31mtitle"), "Red [31mtitle"),
            (serde_json::json!("  "), "Boxplot Chart"),
            (serde_json::json!(3), "Boxplot Chart"),
        ] {
            if let rmcp::model::RawContent::Resource(embedded) = &mut content.raw {
                let (ResourceContents::TextResourceContents { meta, .. }
                | ResourceContents::BlobResourceContents { meta, .. }) = &mut embedded.resource;
                *meta = serde_json::from_value(serde_json::json!({
                    "biorouter/artifact": { "id": "fig-7k2m9q", "kind": "boxplot", "title": title }
                }))
                .unwrap();
            }
            assert_eq!(legacy_title(&content).as_deref(), Some(shown));
            let note = artifact_note_from_content(&content).expect("artifact note");
            assert_eq!(note.title, shown);
            std::fs::remove_file(note.saved_path.unwrap()).unwrap();
        }
    }

    #[test]
    fn unsafe_or_non_html_artifacts_are_not_written() {
        let plain = embedded_html(
            "ui://chart/not-html",
            "text/plain",
            "<script>bad()</script>",
        );
        let note = artifact_note_from_content(&plain).expect("ui artifact note");
        assert!(note.saved_path.is_none());
        assert!(note.browser_url.is_none());

        let malformed = Content::resource(ResourceContents::BlobResourceContents {
            uri: "ui://chart/malformed".to_string(),
            mime_type: Some("text/html".to_string()),
            blob: "not-base64".to_string(),
            meta: None,
        });
        let note = artifact_note_from_content(&malformed).expect("ui artifact note");
        assert!(note.saved_path.is_none());

        let assistant_only = embedded_html(
            "ui://chart/private",
            "text/html",
            "<p>assistant-only detail</p>",
        )
        .with_audience(vec![rmcp::model::Role::Assistant]);
        assert!(artifact_note_from_content(&assistant_only).is_none());

        let oversized_uri = embedded_html(
            &format!("ui://chart/{}", "x".repeat(MAX_BROWSER_URL_BYTES)),
            "text/html",
            "<p>too long</p>",
        );
        assert!(artifact_note_from_content(&oversized_uri).is_none());
    }

    #[test]
    fn browser_resource_links_are_exposed_but_unsafe_schemes_are_rejected() {
        let mut resource = RawResource::new("https://example.test/report.html", "report");
        resource.title = Some("Study report".to_string());
        let note = artifact_note_from_content(&Content::resource_link(resource)).unwrap();
        assert_eq!(note.title, "Study report");
        assert_eq!(
            note.browser_url.as_deref(),
            Some("https://example.test/report.html")
        );

        let resource = RawResource::new("javascript:alert(1)", "unsafe");
        assert!(artifact_note_from_content(&Content::resource_link(resource)).is_none());

        let resource = RawResource::new("file:///etc/passwd", "local file");
        assert!(artifact_note_from_content(&Content::resource_link(resource)).is_none());

        let resource = RawResource::new("https://user:secret@example.test/report", "credentials");
        assert!(artifact_note_from_content(&Content::resource_link(resource)).is_none());

        let resource = RawResource::new(
            format!("https://example.test/{}", "x".repeat(MAX_BROWSER_URL_BYTES)),
            "oversized",
        );
        assert!(artifact_note_from_content(&Content::resource_link(resource)).is_none());

        let mut resource = RawResource::new("https://example.test/report", "report");
        resource.title = Some("Safe\u{1b}]8;;https://evil.test\u{7}spoof\u{202e}".to_string());
        let note = artifact_note_from_content(&Content::resource_link(resource)).unwrap();
        assert_eq!(note.title, "Safe]8;;https://evil.testspoof");
    }

    #[test]
    fn uri_list_artifacts_expose_the_first_safe_browser_url() {
        let content = Content::resource(ResourceContents::TextResourceContents {
            uri: "ui://report/published".to_string(),
            mime_type: Some("text/uri-list; charset=utf-8".to_string()),
            text: "# generated report\njavascript:alert(1)\nhttps://example.test/report.html\n"
                .to_string(),
            meta: None,
        });
        let note = artifact_note_from_content(&content).expect("artifact note");

        assert_eq!(note.title, "Report Published");
        assert!(note.saved_path.is_none());
        assert_eq!(
            note.browser_url.as_deref(),
            Some("https://example.test/report.html")
        );
    }

    #[test]
    fn app_launch_metadata_becomes_terminal_links() {
        let mut result = CallToolResult::success(vec![]);
        result.meta = Some(Meta(
            serde_json::from_value(serde_json::json!({
                "biorouter/app-path": "/apps/direct/",
                "biorouter/app-paths": ["/apps/nested/", "/apps/direct/", "/apps/../escape/"]
            }))
            .unwrap(),
        ));

        let notes = app_launch_notes(&result);
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().any(|note| {
            note.title == "App: direct"
                && note
                    .browser_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("/apps/direct/"))
        }));
        assert!(notes.iter().any(|note| note.title == "App: nested"));
    }

    #[test]
    fn app_launch_metadata_does_not_duplicate_a_resource_link() {
        let mut result = CallToolResult::success(vec![Content::resource_link(RawResource::new(
            "http://127.0.0.1:3000/apps/direct/",
            "direct app",
        ))]);
        result.meta = Some(Meta(
            serde_json::from_value(serde_json::json!({
                "biorouter/app-path": "/apps/direct/"
            }))
            .unwrap(),
        ));

        assert!(app_launch_notes(&result).is_empty());

        result.content = vec![Content::resource_link(RawResource::new(
            "https://example.test/apps/direct/",
            "unrelated external app",
        ))];
        assert_eq!(app_launch_notes(&result).len(), 1);

        result.content = vec![Content::resource_link(RawResource::new(
            "http://127.0.0.1:3000/apps/direct/",
            "assistant-only app link",
        ))
        .with_audience(vec![rmcp::model::Role::Assistant])];
        assert_eq!(app_launch_notes(&result).len(), 1);
    }

    #[test]
    fn csp_injection_does_not_treat_header_as_head() {
        let html = "<html><header>Title</header><main>Preview</main></html>";
        let secured = inject_artifact_browser_csp(html);

        assert!(secured.starts_with("<html><head><meta "));
        assert!(secured.contains("</head><header>"));
    }

    #[test]
    fn csp_injection_precedes_content_before_a_late_head() {
        let html = "<script>window.ran=true</script><head><title>Late</title></head>";
        let secured = inject_artifact_browser_csp(html);

        assert!(secured.starts_with("<head><meta "));
        assert!(
            secured.find("Content-Security-Policy").unwrap() < secured.find("<script>").unwrap()
        );
    }

    #[test]
    fn csp_injection_preserves_unicode_around_insertion_points() {
        for (html, marker) in [
            (
                r#"<!doctype html><html><head data-title="Résumé"><title>東京</title></head></html>"#,
                "Résumé",
            ),
            ("<html>é<head><title>Preview</title></head></html>", "é"),
            (
                "Предисловие<head><title>Preview</title></head>",
                "Предисловие",
            ),
        ] {
            let secured = inject_artifact_browser_csp(html);

            assert!(secured.contains("Content-Security-Policy"));
            assert!(secured.contains(marker));
        }
    }

    #[test]
    fn browser_wrapper_escapes_srcdoc_and_blocks_top_navigation() {
        let wrapped = wrap_artifact_for_browser(
            r#"<script>top.location='https://example.test/?a=1&b="break"'</script>"#,
        );

        assert!(wrapped.contains("&amp;"));
        assert!(wrapped.contains("&quot;break&quot;"));
        assert!(wrapped.contains("name=\"biorouter-artifact-preview\""));
        assert!(wrapped.contains("sandbox=\"allow-scripts allow-downloads\""));
        assert!(!wrapped.contains("allow-top-navigation"));
        assert!(!wrapped.contains("allow-same-origin"));
    }

    /// The `content` of the first Content-Security-Policy meta in `document`,
    /// read the way an HTML parser reads an attribute: a quoted value runs to its
    /// closing quote, an unquoted one stops at the first space or `>`.
    fn csp_meta_content(document: &str) -> Option<String> {
        let start = document.find("<meta http-equiv=\"Content-Security-Policy\"")?;
        let value = document.get(start..)?.split_once("content=")?.1;
        match value.chars().next()? {
            quote @ ('"' | '\'') => value
                .get(1..)?
                .split_once(quote)
                .map(|(policy, _)| policy.to_string()),
            _ => value
                .split(|c: char| c.is_ascii_whitespace() || c == '>')
                .next()
                .map(str::to_string),
        }
    }

    fn csp_directives(policy: &str) -> Vec<String> {
        policy.split("; ").map(str::to_string).collect()
    }

    /// A figure saved by `biorouter run`, `session` or the TUI opened blank in
    /// every browser: the attribute's opening quote was never written, so the
    /// browser read the policy as a bare `default-src` and blocked every inline
    /// script and style. A test that only looked for the header's name passed.
    #[test]
    fn the_saved_figure_csp_attribute_is_quoted() {
        let secured = inject_artifact_browser_csp(
            "<!doctype html><html><head><title>Figure</title></head><body></body></html>",
        );

        let policy = csp_meta_content(&secured).expect("a CSP meta in the figure");
        assert!(policy.starts_with("default-src 'none'; "), "{policy}");
        assert!(policy.contains("script-src 'unsafe-inline'"), "{policy}");
        assert_eq!(
            secured,
            concat!(
                "<!doctype html><html><head>",
                "<meta http-equiv=\"Content-Security-Policy\" content=\"",
                "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:; ",
                "style-src 'unsafe-inline'; img-src data: blob:; connect-src 'none'; ",
                "font-src data:; frame-src 'none'; worker-src blob:; media-src data: blob:; ",
                "navigate-to 'none'; form-action 'none'; base-uri 'none'; object-src 'none'\">",
                "<title>Figure</title></head><body></body></html>"
            )
        );
    }

    /// A `srcdoc` document enforces its parent's policy as well as its own, so a
    /// grant the wrapper lacks is a grant the figure loses. The wrapper's
    /// hand-written `default-src 'none'; style-src 'unsafe-inline'; frame-src
    /// 'self'` kept every figure blank even with the figure's own policy quoted
    /// (measured in Chromium, 2026-11-17). The desktop wrapper had the same bug
    /// and pins the same rule in `artifactSecurity.test.ts`.
    #[test]
    fn the_wrapper_grants_everything_the_saved_figure_is_granted() {
        let wrapped =
            wrap_artifact_for_browser("<!doctype html><html><head></head><body></body></html>");

        let wrapper = csp_meta_content(&wrapped).expect("the wrapper's own CSP");
        let srcdoc = wrapped
            .split_once("srcdoc=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(escaped, _)| escaped.replace("&quot;", "\"").replace("&amp;", "&"))
            .expect("the figure's srcdoc");
        let figure = csp_meta_content(&srcdoc).expect("the figure's CSP");

        let wrapper = csp_directives(&wrapper);
        let figure = csp_directives(&figure);
        let missing: Vec<&String> = figure
            .iter()
            .filter(|d| !wrapper.contains(d) && !d.starts_with("frame-src"))
            .collect();
        assert!(missing.is_empty(), "the wrapper revokes {missing:?}");
        let wrapper_only: Vec<&String> = wrapper.iter().filter(|d| !figure.contains(d)).collect();
        assert_eq!(wrapper_only, ["frame-src 'self'"]);
        for policy in [&wrapper, &figure] {
            assert!(policy.iter().any(|d| d == "default-src 'none'"));
            assert!(policy.iter().any(|d| d == "connect-src 'none'"));
            assert!(policy
                .iter()
                .all(|d| !d.contains("http") && !d.contains('*')));
        }
    }

    #[test]
    fn test_short_paths_unchanged() {
        assert_eq!(shorten_path("/usr/bin", false), "/usr/bin");
        assert_eq!(shorten_path("/a/b/c", false), "/a/b/c");
        assert_eq!(shorten_path("file.txt", false), "file.txt");
    }

    #[test]
    fn test_debug_mode_returns_full_path() {
        assert_eq!(
            shorten_path("/very/long/path/that/would/normally/be/shortened", true),
            "/very/long/path/that/would/normally/be/shortened"
        );
    }

    #[test]
    fn test_home_directory_conversion() {
        let home = Path::new("root").join("testuser");
        let path_in_home = home.join("documents").join("file.txt");

        assert_eq!(
            shorten_path_with_home(path_in_home.to_str().unwrap(), false, Some(&home)),
            format!("~/{}", Path::new("documents").join("file.txt").display())
        );

        let sibling_path = Path::new("root")
            .join("testuser2")
            .join("documents")
            .join("file.txt");
        assert_eq!(
            shorten_path_with_home(sibling_path.to_str().unwrap(), false, Some(&home)),
            sibling_path.display().to_string()
        );
    }

    #[test]
    fn test_toggle_full_tool_output() {
        let initial = get_show_full_tool_output();

        let after_first_toggle = toggle_full_tool_output();
        assert_eq!(after_first_toggle, !initial);
        assert_eq!(get_show_full_tool_output(), after_first_toggle);

        let after_second_toggle = toggle_full_tool_output();
        assert_eq!(after_second_toggle, initial);
        assert_eq!(get_show_full_tool_output(), initial);
    }

    /// The banner must name the base *this session* writes to. A session can
    /// pin its own primary — the agent's `kb_*` tools resolve
    /// `primary_for_session(session_id)` — so reading the machine-wide pointer
    /// here announced one base while the agent silently wrote to another.
    #[test]
    fn the_knowledge_row_names_this_session_s_primary_not_the_machine_s(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use biorouter::knowledge::service::KnowledgeService;

        let tmp = tempfile::TempDir::new()?;
        let svc = KnowledgeService::new(tmp.path().to_path_buf());
        svc.create_base("machine-kb", "Machine", None)?;
        svc.create_base("session-kb", "Session", None)?;
        svc.set_primary_persisted(Some("machine-kb"))?;
        svc.set_primary_for_session("s1", Some("session-kb"))?;

        assert_eq!(
            primary_kb_row(&svc, &Some("s1".to_string())).as_deref(),
            Some("session-kb")
        );
        // No session (`biorouter run` without one) still falls back to the
        // machine-wide pointer, and a session that never chose inherits it.
        assert_eq!(primary_kb_row(&svc, &None).as_deref(), Some("machine-kb"));
        assert_eq!(
            primary_kb_row(&svc, &Some("s2".to_string())).as_deref(),
            Some("machine-kb")
        );
        Ok(())
    }

    #[test]
    fn test_long_path_shortening() {
        // Long paths collapse the middle to a single ellipsis but keep the last
        // few components (the in-project path) in full, so it's clear which file
        // is being touched.
        assert_eq!(
            shorten_path(
                "/vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv/long/path/with/many/components/file.txt",
                false
            ),
            "/…/with/many/components/file.txt"
        );
    }

    /// The refusal a private chat gets for a public subagent (DR-19), as the
    /// terminal prints an `ErrorData`.
    fn spawn_refusal_text() -> String {
        rmcp::model::ErrorData::new(
            rmcp::model::ErrorCode::INVALID_REQUEST,
            biorouter::privacy::PrivacyRefusal::spawn_downgrade(
                biorouter::privacy::ProviderTier::Public,
            )
            .to_string(),
            None,
        )
        .to_string()
    }

    /// Owner decision 4: under the spawn tool's DR-19 refusal the person reads
    /// the desktop card's one line, and under nothing else.
    #[test]
    fn a_refused_public_subagent_tells_the_person_what_to_do() {
        let refusal = spawn_refusal_text();
        assert_eq!(
            spawn_refusal_person_line(true, &refusal),
            Some(biorouter::agents::subagent_tool::MAKE_CHAT_PUBLIC_FROM_HISTORY)
        );
        assert_eq!(
            spawn_refusal_person_line(false, &refusal),
            None,
            "another tool that prints DR-19's words is not the spawn tool's refusal"
        );
        assert_eq!(
            spawn_refusal_person_line(true, "-32600: the subagent cap was reached"),
            None
        );
    }

    /// The "Plain errors" item (Phase C): a refused subagent printed "-32602: [tool_error
    /// kind=invalid_args …] The arguments were rejected. …" before its refusal. The person
    /// reads the refusal alone, as the desktop card shows it: no protocol code and no header
    /// with its advice to the agent. Data a tool sent itself keeps the whole display.
    #[test]
    fn a_failed_call_prints_its_words_without_the_code_or_the_header() {
        use biorouter::agents::tool_errors::without_tool_error_header;
        let refusal = biorouter::privacy::PrivacyRefusal::spawn_downgrade(
            biorouter::privacy::ProviderTier::Public,
        )
        .to_string();
        let annotated = format!(
            "[tool_error kind=invalid_args retryable=false] The arguments were rejected. Fix \
             the call itself; the same arguments will fail again.\n{refusal}"
        );
        let ours = rmcp::model::ErrorData::new(
            rmcp::model::ErrorCode::INVALID_PARAMS,
            annotated.clone(),
            Some(serde_json::json!({ "biorouterToolExecution": { "kind": "invalid_args" } })),
        );
        let shown = failed_call_text(&ours);
        assert_eq!(without_tool_error_header(&shown), refusal);
        assert!(!without_tool_error_header(&shown).contains("-32602"));
        assert!(spawn_refusal_person_line(true, without_tool_error_header(&shown)).is_some());

        let theirs = rmcp::model::ErrorData::new(
            rmcp::model::ErrorCode::INTERNAL_ERROR,
            "the server failed",
            Some(serde_json::json!({ "detail": "disk full" })),
        );
        assert!(failed_call_text(&theirs).contains("disk full"));
    }

    /// A tool response carries no tool name, so the terminal remembers which
    /// requests it showed were spawns, and forgets each once its result is
    /// shown.
    #[test]
    fn the_terminal_remembers_a_spawn_request_until_its_result() {
        let spawn = "output-test-spawn-call";
        let other = "output-test-shell-call";
        let call = |name: &str| {
            Ok(CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_string().into(),
                arguments: Some(serde_json::Map::new()),
            })
        };
        let pending = |id: &str| {
            PENDING_SPAWN_CALLS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .any(|held| held == id)
        };
        render_message(
            &Message::assistant().with_tool_request(spawn, call("workspace__subagent")),
            false,
        );
        render_message(
            &Message::assistant().with_tool_request(other, call("developer__shell")),
            false,
        );
        assert!(pending(spawn), "the spawn request was not remembered");
        assert!(!pending(other), "a shell call is not a spawn");
        render_message(
            &Message::user().with_tool_response(
                spawn,
                Err(rmcp::model::ErrorData::new(
                    rmcp::model::ErrorCode::INVALID_REQUEST,
                    spawn_refusal_text(),
                    None,
                )),
            ),
            false,
        );
        assert!(
            !pending(spawn),
            "the spawn's result was shown, so the request is forgotten"
        );

        note_spawn_call("output-test-pending");
        assert!(take_spawn_call("output-test-pending"));
        assert!(!take_spawn_call("output-test-pending"));
    }

    /// A spawn whose result never arrives is dropped once enough newer ones
    /// wait, oldest first. On a list of its own: the process-wide one is
    /// shared with the test above.
    #[test]
    fn pending_spawn_calls_are_bounded() {
        let mut pending = Vec::new();
        for n in 0..=MAX_PENDING_CALLS {
            remember_pending_call(&mut pending, &format!("call-{n}"));
        }
        remember_pending_call(&mut pending, "call-1");
        assert_eq!(pending.len(), MAX_PENDING_CALLS);
        assert!(
            !forget_pending_call(&mut pending, "call-0"),
            "the oldest goes first"
        );
        assert!(forget_pending_call(&mut pending, "call-1"));
        assert!(!forget_pending_call(&mut pending, "call-1"));
        assert!(forget_pending_call(
            &mut pending,
            &format!("call-{MAX_PENDING_CALLS}")
        ));
    }
    /// A `const NAME: &str = "…";` from `agents/tool_execution.rs`, as the
    /// compiler reads it (a `\` at a line's end joins the next line). The
    /// module is private to the core crate, so this is how a test here holds
    /// the person lines to the real words.
    fn agent_constant(name: &str) -> String {
        let source = include_str!("../../../biorouter/src/agents/tool_execution.rs");
        let start = format!(" const {name}: &str =");
        let body = source
            .split_once(start.as_str())
            .and_then(|(_, rest)| rest.trim_start().strip_prefix('"'))
            .and_then(|rest| rest.split_once("\";"))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{name} is not in tool_execution.rs"));
        let mut text = String::new();
        let mut lines = body.split('\n');
        if let Some(first) = lines.next() {
            text.push_str(first.strip_suffix('\\').unwrap_or(first));
        }
        for line in lines {
            let line = line.trim_start();
            text.push_str(line.strip_suffix('\\').unwrap_or(line));
        }
        text.replace("\\n", "\n")
    }

    /// W1-26. What Biorouter wrote to the model in place of a result that
    /// never came reads as one plain line for the person, a failure loses the
    /// header written for the model, and an argument schema is folded. Each
    /// agent text is the real constant, so a reworded constant fails here
    /// instead of reaching the transcript raw again.
    #[test]
    fn an_agent_written_tool_result_reads_as_a_person_line() {
        let by_a_person = agent_constant("PERSON_DECLINED_START");
        let by_a_person =
            format!("{by_a_person} developer__shell with \"echo Hook feedback: x\". Do not do it.");
        assert_eq!(
            tool_result_display_text(&by_a_person, true),
            PERSON_DECLINED
        );

        let declined = agent_constant("DECLINED_RESPONSE");
        assert_eq!(
            tool_result_display_text(&declined, true),
            PERSON_NOT_ALLOWED
        );

        // The second is what an older version wrote, in chats that are still opened.
        let older = "The user has declined to run this tool. DO NOT attempt to call this tool \
                     again.";
        assert_eq!(tool_result_display_text(older, true), PERSON_DECLINED);
        for declined in [declined.as_str(), older] {
            let hooked = format!("{declined}\n\nHook feedback: writes under /etc are blocked");
            let shown = tool_result_display_text(&hooked, true);
            assert!(shown.contains("writes under /etc are blocked"), "{shown}");
            assert!(shown.starts_with("A hook"), "{shown}");
            assert!(!shown.contains("DO NOT"), "{shown}");
        }

        for (name, line) in [
            ("CANCELLED_RESPONSE", PERSON_CANCELLED),
            ("CANCELLED_MID_RUN_RESPONSE", PERSON_CANCELLED_MID_RUN),
            ("EXPIRED_RESPONSE", super::super::APPROVAL_EXPIRED),
            ("UNATTENDED_APPROVAL_RESPONSE", PERSON_UNATTENDED),
        ] {
            let text = agent_constant(name);
            assert_eq!(tool_result_display_text(&text, true), line, "{name}");
            // Annotated by the taxonomy first, the same line.
            let annotated = format!(
                "[tool_error kind=permission_denied retryable=false] Do not retry.\n{text}"
            );
            assert_eq!(tool_result_display_text(&annotated, true), line, "{name}");
        }

        let failed = "[tool_error kind=tool_failure retryable=false] The tool ran and reported \
                      a failure. Read the message and address its cause.\nError: cat: /x: No \
                      such file or directory";
        assert_eq!(
            tool_result_display_text(failed, true),
            "Error: cat: /x: No such file or directory"
        );

        let schema = "`developer__shell` was refused: you did not approve it.\n\nThis tool's \
                      input schema was not in your prompt when you called it. The input schema \
                      is: {\"type\":\"object\",\"properties\":{\"command\":{\"description\":\
                      \"The command string\",\"type\":\"string\"}},\"required\":[\"command\"],\
                      \"$schema\":\"https://json-schema.org/draft/2020-12/schema\",\"title\":\
                      \"ShellParams\"}\nIf your input does not match this schema, correct it.";
        let shown = tool_result_display_text(schema, true);
        assert!(shown.contains("refused: you did not approve it"), "{shown}");
        assert!(!shown.contains("$schema"), "{shown}");
        assert!(!shown.contains("\"properties\""), "{shown}");
        assert!(shown.contains(SCHEMA_FOLDED), "{shown}");

        assert_eq!(
            tool_result_display_text(schema, false),
            schema,
            "a result that did not fail is the tool's answer, schema and all"
        );
        assert_eq!(
            tool_result_display_text(&declined, false),
            declined,
            "only a failed result is Biorouter's"
        );

        let ordinary = "total 4\n-rw-r--r-- notes.md";
        assert_eq!(tool_result_display_text(ordinary, true), ordinary);
        let json = "{\"rows\":3,\"type\":\"object\"}";
        assert_eq!(
            tool_result_display_text(json, true),
            json,
            "a JSON result that is no schema is the tool's answer"
        );
    }
}
