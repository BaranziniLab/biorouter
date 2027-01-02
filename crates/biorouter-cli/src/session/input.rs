use super::completion::BioRouterCompleter;
use anyhow::Result;
use biorouter::config::Config;
use rustyline::Editor;
#[cfg(feature = "dictation")]
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub enum InputResult {
    Message(String),
    Exit,
    AddExtension(String),
    AddBuiltin(String),
    ToggleTheme,
    SelectTheme(String),
    Retry,
    BioRouterMode(String),
    /// A bare `/mode`: print the current mode and the names `/mode <name>` takes.
    ShowMode,
    /// A command only the full-screen chat runs (`/decisions`, `/subagents`, `/attach`):
    /// print the one line [`tui_only_note`] writes, and spend no model turn.
    TuiOnly(&'static str),
    /// `/model`, answered here and never sent to the model (see [`model_command`]).
    Model(ModelCommand),
    Plan(PlanCommandOptions),
    EndPlan,
    Clear,
    Workflow(Option<String>),
    Compact,
    ToggleFullToolOutput,
    /// Branch the current conversation into a brand-new session (full history
    /// preserved) and open it in a fresh Biorouter desktop window. An optional
    /// name is given to the new branch.
    Diverge(Option<String>),
    /// Rename the current session.
    Rename(String),
    FolderAccess(String),
    #[cfg(feature = "dictation")]
    Dictate {
        left: String,
        right: String,
    },
    #[cfg(feature = "dictation")]
    DictateRetry,
    #[cfg(feature = "dictation")]
    DictateStatus,
    #[cfg(feature = "dictation")]
    DictateInstall(Option<String>),
    #[cfg(feature = "dictation")]
    DictionaryAdd(String),
    #[cfg(feature = "dictation")]
    DictionaryReview,
    /// `/dictionary scan`: find words in the person's recent chats (owner, 2026-11-13).
    #[cfg(feature = "dictation")]
    DictionaryScan,
}

/// What a `/model` asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelCommand {
    /// A bare `/model`: the chat's model, by its display name.
    Show,
    /// `/model <anything>`: a running terminal chat cannot switch, so say how to.
    Switch,
}

#[derive(Debug)]
pub struct PlanCommandOptions {
    pub message_text: String,
}

struct CtrlCHandler;

#[cfg(feature = "dictation")]
struct DictateHandler(Arc<Mutex<Option<(String, String)>>>);

#[cfg(feature = "dictation")]
impl rustyline::ConditionalEventHandler for DictateHandler {
    fn handle(
        &self,
        _event: &rustyline::Event,
        _n: usize,
        _positive: bool,
        ctx: &rustyline::EventContext,
    ) -> Option<rustyline::Cmd> {
        let line = ctx.line();
        let pos = ctx.pos().min(line.len());
        let pos = (0..=pos)
            .rev()
            .find(|&n| line.is_char_boundary(n))
            .unwrap_or(0);
        let (left, right) = line.split_at(pos);
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((left.to_string(), right.to_string()));
        Some(rustyline::Cmd::Interrupt)
    }
}

impl rustyline::ConditionalEventHandler for CtrlCHandler {
    /// Handle Ctrl+C to clear the line if text is entered, otherwise exit the session.
    fn handle(
        &self,
        _event: &rustyline::Event,
        _n: usize,
        _positive: bool,
        ctx: &rustyline::EventContext,
    ) -> Option<rustyline::Cmd> {
        if !ctx.line().is_empty() {
            Some(rustyline::Cmd::Kill(rustyline::Movement::WholeBuffer))
        } else {
            Some(rustyline::Cmd::Interrupt)
        }
    }
}

pub fn get_newline_key() -> char {
    Config::global()
        .get_param::<String>("BIOROUTER_CLI_NEWLINE_KEY")
        .ok()
        .and_then(|s| s.chars().next())
        .map(|c| c.to_ascii_lowercase())
        .unwrap_or('j')
}

#[cfg(feature = "dictation")]
pub fn dictation_key() -> Option<char> {
    let key = std::env::var("BIOROUTER_CLI_DICTATION_KEY").unwrap_or_else(|_| "t".into());
    let key = key.chars().next()?.to_ascii_lowercase();
    key.is_ascii_alphabetic().then_some(key)
}

#[cfg(not(feature = "dictation"))]
pub fn get_input(
    editor: &mut Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
) -> Result<InputResult> {
    get_input_with_initial(editor, None)
}

pub fn get_input_with_initial(
    editor: &mut Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
    initial: Option<(&str, &str)>,
) -> Result<InputResult> {
    let newline_key = get_newline_key();
    editor.bind_sequence(
        rustyline::KeyEvent(
            rustyline::KeyCode::Char(newline_key),
            rustyline::Modifiers::CTRL,
        ),
        rustyline::EventHandler::Simple(rustyline::Cmd::Newline),
    );

    #[cfg(feature = "dictation")]
    let dictated = Arc::new(Mutex::new(None));
    #[cfg(feature = "dictation")]
    if let Some(key) = dictation_key() {
        if key != newline_key {
            editor.bind_sequence(
                rustyline::KeyEvent(rustyline::KeyCode::Char(key), rustyline::Modifiers::CTRL),
                rustyline::EventHandler::Conditional(Box::new(DictateHandler(Arc::clone(
                    &dictated,
                )))),
            );
        }
    }

    editor.bind_sequence(
        rustyline::KeyEvent(rustyline::KeyCode::Char('c'), rustyline::Modifiers::CTRL),
        rustyline::EventHandler::Conditional(Box::new(CtrlCHandler)),
    );

    let prompt = get_input_prompt_string();

    let input = match editor.readline_with_initial(&prompt, initial.unwrap_or(("", ""))) {
        Ok(text) => text,
        Err(e) => match e {
            rustyline::error::ReadlineError::Interrupted => {
                #[cfg(feature = "dictation")]
                if let Some((left, right)) =
                    dictated.lock().unwrap_or_else(|e| e.into_inner()).take()
                {
                    return Ok(InputResult::Dictate { left, right });
                }
                return Ok(InputResult::Exit);
            }
            rustyline::error::ReadlineError::Eof => return Ok(InputResult::Exit),
            _ => return Err(e.into()),
        },
    };

    // Add valid input to history (history saving to file is handled in the Session::interactive method)
    if !input.trim().is_empty() {
        editor.add_history_entry(input.as_str())?;
    }

    // Handle non-slash commands first
    if !input.starts_with('/') {
        let trimmed = input.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("exit")
            || trimmed.eq_ignore_ascii_case("quit")
        {
            return Ok(if trimmed.is_empty() {
                InputResult::Retry
            } else {
                InputResult::Exit
            });
        }
        return Ok(InputResult::Message(trimmed.to_string()));
    }

    // Handle slash commands
    match handle_slash_command(&input) {
        Some(result) => Ok(result),
        None => Ok(InputResult::Message(input.trim().to_string())),
    }
}

fn handle_slash_command(input: &str) -> Option<InputResult> {
    let input = input.trim();

    // Command prefix constants
    const CMD_EXTENSION: &str = "/extension ";
    const CMD_BUILTIN: &str = "/builtin ";
    const CMD_MODE: &str = "/mode ";
    const CMD_PLAN: &str = "/plan";
    const CMD_ENDPLAN: &str = "/endplan";
    const CMD_CLEAR: &str = "/clear";
    const CMD_WORKFLOW: &str = "/workflow";
    const CMD_COMPACT: &str = "/compact";
    const CMD_SUMMARIZE_DEPRECATED: &str = "/summarize";

    #[cfg(feature = "dictation")]
    if let Some(result) = dictation_slash_command(input) {
        return Some(result);
    }

    if let Some(command) = tui_only_command(input) {
        return Some(InputResult::TuiOnly(command));
    }

    if let Some(command) = model_command(input) {
        return Some(InputResult::Model(command));
    }

    match input {
        "/mode" => Some(InputResult::ShowMode),
        s if s == "/folder-access" || s.starts_with("/folder-access ") => {
            Some(InputResult::FolderAccess(
                s.strip_prefix("/folder-access")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            ))
        }
        "/exit" | "/quit" => Some(InputResult::Exit),
        "/?" | "/help" => {
            print_help();
            Some(InputResult::Retry)
        }
        "/t" => Some(InputResult::ToggleTheme),
        s if s.starts_with("/t ") => {
            let t = s
                .strip_prefix("/t ")
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            if ["light", "dark", "ansi"].contains(&t.as_str()) {
                Some(InputResult::SelectTheme(t))
            } else {
                println!(
                    "Theme Unavailable: {} Available themes are: light, dark, ansi",
                    t
                );
                Some(InputResult::Retry)
            }
        }
        s if s.starts_with(CMD_EXTENSION) => Some(InputResult::AddExtension(
            s.get(CMD_EXTENSION.len()..).unwrap_or("").to_string(),
        )),
        s if s.starts_with(CMD_BUILTIN) => Some(InputResult::AddBuiltin(
            s.get(CMD_BUILTIN.len()..).unwrap_or("").to_string(),
        )),
        s if s.starts_with(CMD_MODE) => Some(InputResult::BioRouterMode(
            s.get(CMD_MODE.len()..).unwrap_or("").trim().to_string(),
        )),
        s if s == CMD_PLAN || s.starts_with("/plan ") => {
            parse_plan_command(s.get(CMD_PLAN.len()..).unwrap_or("").trim().to_string())
        }
        s if s == CMD_ENDPLAN => Some(InputResult::EndPlan),
        s if s == CMD_CLEAR => Some(InputResult::Clear),
        "/diverge" => Some(InputResult::Diverge(None)),
        s if s.starts_with("/diverge ") => {
            let name = s.strip_prefix("/diverge ").unwrap_or("").trim();
            Some(InputResult::Diverge(
                (!name.is_empty()).then(|| name.to_string()),
            ))
        }
        s if s == "/rename" || s.starts_with("/rename ") => {
            let name = s.strip_prefix("/rename").unwrap_or("").trim();
            if name.is_empty() {
                println!("{}", console::style("Usage: /rename <new name>").yellow());
                Some(InputResult::Retry)
            } else {
                Some(InputResult::Rename(name.to_string()))
            }
        }
        s if s == CMD_WORKFLOW || s.starts_with("/workflow ") => parse_workflow_command(s),
        s if s == CMD_COMPACT => Some(InputResult::Compact),
        s if s == CMD_SUMMARIZE_DEPRECATED => {
            println!("{}", console::style("Note: /summarize has been renamed to /compact and will be removed in a future release.").yellow());
            Some(InputResult::Compact)
        }
        "/r" => Some(InputResult::ToggleFullToolOutput),
        _ => None,
    }
}

/// The names `/mode <name>` takes, in the order `/help` and every mode message list them.
pub(super) const MODE_NAMES: &str = "auto, approve, chat, smart_approve";

/// What a bare `/mode` prints: the mode `/mode <name>` last set, and the names it takes.
pub(super) fn mode_status_line(mode: biorouter::config::BioRouterMode) -> String {
    use biorouter::config::BioRouterMode;
    let name = match mode {
        BioRouterMode::Auto => "auto",
        BioRouterMode::Approve => "approve",
        BioRouterMode::SmartApprove => "smart_approve",
        BioRouterMode::Chat => "chat",
    };
    format!("Mode: {name}. Change it with /mode <name>: {MODE_NAMES}.")
}

/// The slash commands only the full-screen chat runs, which is the TUI's
/// `TUI_ONLY_SLASH_COMMANDS` (`tui/app.rs`), each with the terminal command that
/// does its job for a chat, if one can. The classic REPL used to send these to the
/// model, which spent a turn inventing an answer.
const TUI_ONLY_COMMANDS: &[(&str, &str)] = &[
    ("/decisions", "biorouter session decisions"),
    ("/subagents", "biorouter session subagents"),
    // A classic chat's subagents run in this process, so nothing outside it can
    // attach to one; the list is what another terminal can show.
    ("/attach", "biorouter session subagents"),
];

/// `command` (one of [`TUI_ONLY_COMMANDS`]) with what follows it, as typed.
fn tui_only_command(input: &str) -> Option<&'static str> {
    TUI_ONLY_COMMANDS.iter().find_map(|&(command, _)| {
        let rest = input.strip_prefix(command)?;
        (rest.is_empty() || rest.starts_with(' ')).then_some(command)
    })
}

/// The one line the classic REPL prints for a full-screen-only `command` in chat `session_id`.
pub(super) fn tui_only_note(command: &str, session_id: &str) -> String {
    let only = format!("{command} works in the full-screen chat only.");
    match TUI_ONLY_COMMANDS.iter().find(|(name, _)| *name == command) {
        Some((_, route)) => format!("{only} From another terminal: {route} {session_id}"),
        None => only,
    }
}

/// `/model` as typed (`input` already trimmed): bare, it asks for the chat's
/// model; with anything after it, to switch. A longer word (`/models`) is not
/// `/model`. Both views answer it themselves and never send it to the model,
/// which used to write a switch confirmation of its own (rq2-074).
pub(super) fn model_command(input: &str) -> Option<ModelCommand> {
    let rest = input.strip_prefix("/model")?;
    if rest.is_empty() {
        Some(ModelCommand::Show)
    } else if rest.starts_with(char::is_whitespace) {
        Some(ModelCommand::Switch)
    } else {
        None
    }
}

/// How a terminal chat changes its model. Not while it runs: the resume door
/// binds the model, and it checks the new model against the chat's privacy
/// tier on the way. `saved` is false for a `--no-session` chat, which is never
/// stored and so cannot be resumed.
fn model_change_route(session_id: &str, saved: bool) -> String {
    if saved {
        format!(
            "To use another model, exit and run: biorouter session --resume --session-id \
             {session_id} --provider <provider> --model <model>"
        )
    } else {
        "To use another model, exit and start a chat with: biorouter session --provider \
         <provider> --model <model>"
            .to_string()
    }
}

/// What a bare `/model` prints: the chat's model by its display name (and its
/// provider's, when the catalog has one), then how to use another. `None` when
/// no model is bound.
pub(super) fn model_status_line(
    model: Option<(&str, Option<&str>)>,
    session_id: &str,
    saved: bool,
) -> String {
    let named = match model {
        Some((model, Some(provider))) => format!("{model} ({provider})"),
        Some((model, None)) => model.to_string(),
        None => "none yet".to_string(),
    };
    format!("Model: {named}. {}", model_change_route(session_id, saved))
}

/// What `/model <anything>` prints, as one line.
pub(super) fn model_switch_note(session_id: &str, saved: bool) -> String {
    format!(
        "A running terminal chat cannot switch its model. {}",
        model_change_route(session_id, saved)
    )
}

/// The `/dictate` and `/dictionary` commands, checked before every other slash command.
/// `input` is already trimmed; `None` means it is none of them.
#[cfg(feature = "dictation")]
fn dictation_slash_command(input: &str) -> Option<InputResult> {
    match input {
        "/dictate" => Some(InputResult::Dictate {
            left: String::new(),
            right: String::new(),
        }),
        "/dictate status" => Some(InputResult::DictateStatus),
        "/dictate retry" => Some(InputResult::DictateRetry),
        s if s == "/dictate install" || s.starts_with("/dictate install ") => {
            let model = s
                .strip_prefix("/dictate install")
                .unwrap_or_default()
                .trim();
            Some(InputResult::DictateInstall(
                (!model.is_empty()).then(|| model.to_string()),
            ))
        }
        s if s.starts_with("/dictionary add ") => Some(InputResult::DictionaryAdd(
            s.strip_prefix("/dictionary add ")
                .unwrap_or_default()
                .trim()
                .to_string(),
        )),
        "/dictionary review" => Some(InputResult::DictionaryReview),
        "/dictionary scan" => Some(InputResult::DictionaryScan),
        _ => None,
    }
}

fn parse_workflow_command(s: &str) -> Option<InputResult> {
    const CMD_WORKFLOW: &str = "/workflow";

    if s == CMD_WORKFLOW {
        // No filepath provided, use default
        return Some(InputResult::Workflow(None));
    }

    // Extract the filepath from the command
    let filepath = s.get(CMD_WORKFLOW.len()..).unwrap_or("").trim();

    if filepath.is_empty() {
        return Some(InputResult::Workflow(None));
    }

    // Validate that the filepath ends with .yaml
    if !filepath.to_lowercase().ends_with(".yaml") {
        println!("{}", console::style("Filepath must end with .yaml").red());
        return Some(InputResult::Retry);
    }

    // Return the filepath for validation in the handler
    Some(InputResult::Workflow(Some(filepath.to_string())))
}

fn parse_plan_command(input: String) -> Option<InputResult> {
    let options = PlanCommandOptions {
        message_text: input.trim().to_string(),
    };

    Some(InputResult::Plan(options))
}

/// Generates the input prompt string for the CLI interface.
fn get_input_prompt_string() -> String {
    // The brand warm tan-brown accent (xterm-256 137 ≈ #af875f), Biorouter's light cream palette
    const ACCENT: console::Color = console::Color::Color256(137);
    if cfg!(target_os = "windows") {
        "Biorouter> ".to_string()
    } else {
        format!(
            "{} {} ",
            console::style("Biorouter").fg(ACCENT).bold(),
            console::style("❯").fg(ACCENT)
        )
    }
}

/// `/help`'s table: (command, description) pairs rendered as two aligned
/// columns. Hand-written rather than generated from `list_commands()` because
/// most rows are classic-CLI-only, so a test pins the agent commands into it.
const HELP_ROWS: &[(&str, &str)] = &[
    #[cfg(feature = "dictation")]
    (
        "/dictate",
        "Record into this message; Enter sends only after insertion",
    ),
    #[cfg(feature = "dictation")]
    (
        "/dictate status, /dictate retry",
        "Show dictation state or retry a failed recording",
    ),
    #[cfg(feature = "dictation")]
    (
        "/dictate install [MODEL]",
        "Install a speech model after confirmation",
    ),
    #[cfg(feature = "dictation")]
    ("/dictionary add <term>", "Add a term from this chat"),
    #[cfg(feature = "dictation")]
    ("/dictionary review", "Review suggested dictionary terms"),
    #[cfg(feature = "dictation")]
    ("/dictionary scan", "Find words in your recent chats"),
    (
        "/folder-access [revoke <id>]",
        "List or revoke this chat's additional folder grants",
    ),
    ("/exit, /quit", "Exit the chat"),
    ("/t", "Toggle Light / Dark / Ansi theme"),
    ("/t <name>", "Set theme directly (light, dark, ansi)"),
    ("/r", "Toggle full (untruncated) tool output"),
    (
        "/extension <cmd>",
        "Add a stdio extension (ENV1=val1 command args…)",
    ),
    (
        "/builtin <names>",
        "Add builtin extensions by name (comma-separated)",
    ),
    (
        "/mode [name]",
        "Show the mode, or set it: auto, approve, chat, smart_approve",
    ),
    ("/model", "Show this chat's model, and how to use another"),
    (
        "/plan [message]",
        "Enter plan mode, then optionally act on the plan",
    ),
    ("/endplan", "Exit plan mode, return to normal mode"),
    ("/workflow [file.yaml]", "Save the chat as a workflow"),
    ("/compact", "Compact the chat to reclaim context"),
    ("/clear", "Clear the current chat history"),
    (
        "/diverge [name]",
        "Diverge this chat into a new Biorouter window (keeps full history)",
    ),
    ("/rename <name>", "Rename the current chat"),
    (
        "/goal <condition>",
        "Keep working until the condition is met (/goal clear to stop)",
    ),
    (
        "/loop <interval> <prompt>",
        "Run a prompt on an interval, e.g. /loop 5m … (/loop stop <id>)",
    ),
    (
        "/schedule <spec> <prompt>",
        "Schedule a recurring prompt: 5m, @daily, or a quoted cron",
    ),
    (
        "/effort quick|normal|deep",
        "Set how hard the model thinks (no argument shows it)",
    ),
    (
        "/multiplex <task>",
        "Split a large task among subagents that work in stages",
    ),
    (
        "/bug [description]",
        "Report a Biorouter bug: investigate, draft, you approve the text",
    ),
    ("/help, /?", "Show this help message"),
];

fn print_help() {
    use console::{style, Color};
    const ACCENT: Color = Color::Color256(137);

    let commands = HELP_ROWS;
    let width = commands.iter().map(|(c, _)| c.len()).max().unwrap_or(0);

    println!();
    println!("  {} {}", style("▌").fg(ACCENT), style("Commands").bold());
    for (cmd, desc) in commands {
        println!(
            "    {:<width$}   {}",
            style(cmd).fg(ACCENT),
            style(desc).dim(),
            width = width
        );
    }

    let newline_key = get_newline_key().to_ascii_uppercase();
    let nav: &[(&str, &str)] = &[
        ("Ctrl+C", "Clear the current line, or exit when empty"),
        (
            "Ctrl+_KEY_",
            "Insert a newline (set via BIOROUTER_CLI_NEWLINE_KEY)",
        ),
        (
            "Tab",
            "Complete slash commands and routed resource references",
        ),
        ("↑ / ↓", "Navigate command history"),
    ];

    println!();
    println!("  {} {}", style("▌").fg(ACCENT), style("Navigation").bold());
    for (key, desc) in nav {
        let key = key.replace("_KEY_", &newline_key.to_string());
        println!(
            "    {:<width$}   {}",
            style(key).fg(ACCENT),
            style(desc).dim(),
            width = width
        );
    }

    // Pointers to the shell-level management subcommands (run outside a session).
    let shell: &[(&str, &str)] = &[
        (
            "biorouter knowledge",
            "Manage knowledge bases: ingest, lint, query",
        ),
        (
            "biorouter extension",
            "Install extensions from .brxt bundles",
        ),
        ("biorouter skill", "Install skills from .zip files"),
        (
            "biorouter workflow",
            "Install and run workflows (.json / .yaml)",
        ),
        ("biorouter models", "Inspect and set the provider / model"),
        ("biorouter schedule", "Manage scheduled jobs"),
    ];
    println!();
    println!(
        "  {} {} {}",
        style("▌").fg(ACCENT),
        style("Shell commands").bold(),
        style("(run from your terminal)").dim()
    );
    let shell_width = shell.iter().map(|(c, _)| c.len()).max().unwrap_or(0);
    for (cmd, desc) in shell {
        println!(
            "    {:<shell_width$}   {}",
            style(cmd).fg(ACCENT),
            style(desc).dim(),
            shell_width = shell_width
        );
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handle_slash_command() {
        // Test exit commands
        assert!(matches!(
            handle_slash_command("/exit"),
            Some(InputResult::Exit)
        ));
        assert!(matches!(
            handle_slash_command("/quit"),
            Some(InputResult::Exit)
        ));

        // Test help commands
        assert!(matches!(
            handle_slash_command("/help"),
            Some(InputResult::Retry)
        ));
        assert!(matches!(
            handle_slash_command("/?"),
            Some(InputResult::Retry)
        ));

        // Test theme toggle
        assert!(matches!(
            handle_slash_command("/t"),
            Some(InputResult::ToggleTheme)
        ));

        // Test full tool output toggle
        assert!(matches!(
            handle_slash_command("/r"),
            Some(InputResult::ToggleFullToolOutput)
        ));

        // Test extension command
        if let Some(InputResult::AddExtension(cmd)) = handle_slash_command("/extension foo bar") {
            assert_eq!(cmd, "foo bar");
        } else {
            panic!("Expected AddExtension");
        }

        // Test builtin command
        if let Some(InputResult::AddBuiltin(names)) = handle_slash_command("/builtin dev,git") {
            assert_eq!(names, "dev,git");
        } else {
            panic!("Expected AddBuiltin");
        }

        // Test diverge command
        assert!(matches!(
            handle_slash_command("/diverge"),
            Some(InputResult::Diverge(None))
        ));
        assert!(matches!(
            handle_slash_command("  /diverge  "),
            Some(InputResult::Diverge(None))
        ));
        assert!(handle_slash_command("/divergent").is_none());
        // A trailing argument names the new branch.
        if let Some(InputResult::Diverge(name)) = handle_slash_command("/diverge now") {
            assert_eq!(name, Some("now".to_string()));
        } else {
            panic!("Expected Diverge with a name");
        }

        // Test rename command
        if let Some(InputResult::Rename(name)) = handle_slash_command("/rename my chat") {
            assert_eq!(name, "my chat");
        } else {
            panic!("Expected Rename");
        }
        assert!(matches!(
            handle_slash_command("/rename   "),
            Some(InputResult::Retry)
        ));

        // Test unknown commands
        assert!(handle_slash_command("/unknown").is_none());
    }

    #[test]
    fn test_diverge_is_in_completion_registry() {
        // Keep the parser and the autocomplete list in sync.
        assert!(super::super::completion::SLASH_COMMANDS.contains(&"/diverge"));
    }

    #[test]
    fn agent_commands_fall_through_to_the_agent() {
        // No local arm: `execute_command` handles these, and a parser arm here
        // would stop the text from ever reaching it.
        for input in [
            "/bug",
            "/bug x",
            "/bug the chart panel is blank",
            "/effort deep",
        ] {
            assert!(handle_slash_command(input).is_none(), "{input}");
        }
    }

    #[test]
    fn help_lists_every_agent_command() {
        for def in biorouter::agents::execute_commands::list_commands() {
            let command = format!("/{}", def.name);
            assert!(
                HELP_ROWS.iter().any(|(row, _)| row
                    .split([' ', ','])
                    .next()
                    .is_some_and(|first| first == command)),
                "/help does not list {command}"
            );
        }
    }

    // Test whitespace handling
    #[test]
    fn test_whitespace_handling() {
        // Leading/trailing whitespace in extension command
        if let Some(InputResult::AddExtension(cmd)) = handle_slash_command("  /extension foo bar  ")
        {
            assert_eq!(cmd, "foo bar");
        } else {
            panic!("Expected AddExtension");
        }

        // Leading/trailing whitespace in builtin command
        if let Some(InputResult::AddBuiltin(names)) = handle_slash_command("  /builtin dev,git  ") {
            assert_eq!(names, "dev,git");
        } else {
            panic!("Expected AddBuiltin");
        }
    }

    #[test]
    fn test_plan_mode() {
        // Test plan mode with no text
        let result = handle_slash_command("/plan");
        assert!(result.is_some());

        // Test plan mode with text
        let result = handle_slash_command("/plan hello world");
        assert!(result.is_some());
        let options = result.unwrap();
        match options {
            InputResult::Plan(options) => {
                assert_eq!(options.message_text, "hello world");
            }
            _ => panic!("Expected Plan"),
        }
    }

    #[test]
    fn test_workflow_command() {
        // Test workflow with no filepath
        if let Some(InputResult::Workflow(filepath)) = handle_slash_command("/workflow") {
            assert!(filepath.is_none());
        } else {
            panic!("Expected Workflow");
        }

        // Test workflow with filepath
        if let Some(InputResult::Workflow(filepath)) =
            handle_slash_command("/workflow /path/to/file.yaml")
        {
            assert_eq!(filepath, Some("/path/to/file.yaml".to_string()));
        } else {
            panic!("Expected workflow with filepath");
        }

        // Test workflow with invalid extension
        let result = handle_slash_command("/workflow /path/to/file.txt");
        assert!(matches!(result, Some(InputResult::Retry)));
    }

    #[test]
    fn test_get_input_prompt_string() {
        let prompt = get_input_prompt_string();

        // Prompt should always end with a space
        assert!(prompt.ends_with(" "));

        // Prompt should contain the brand label
        assert!(prompt.contains("Biorouter"));

        // On Windows, prompt should be plain text without ANSI codes
        #[cfg(target_os = "windows")]
        {
            assert_eq!(prompt, "Biorouter> ");
            // Ensure no ANSI escape sequences
            assert!(!prompt.contains("\x1b["));
        }

        // On non-Windows, prompt behavior depends on terminal capabilities
        #[cfg(not(target_os = "windows"))]
        {
            // In CI environments, console crate may strip ANSI codes
            let is_ci = std::env::var("CI").is_ok();

            if is_ci {
                // In CI, just verify basic structure - console crate handles ANSI detection
                assert!(prompt.len() >= "Biorouter> ".len());
            } else {
                // In interactive terminals, expect styling to be applied
                // Note: This may still vary based on terminal capabilities
                assert!(prompt.len() >= "Biorouter> ".len());

                // If ANSI codes are present, they should be valid 256-color/bold sequences
                if prompt.contains("\x1b[") {
                    assert!(prompt.contains("38") || prompt.contains("1"));
                }
            }
        }
    }
    #[test]
    fn command_prefixes_do_not_capture_other_slash_names() {
        assert!(handle_slash_command("/planet").is_none());
        assert!(handle_slash_command("/workflow-analysis.yaml").is_none());
    }

    /// W1-24: `CMD_MODE` is `"/mode "`, so a bare `/mode` matched no arm, reached the
    /// model, and the model invented an answer ("standard CLI chat mode" in approve).
    #[test]
    fn a_bare_mode_is_not_sent_to_the_model() {
        for input in ["/mode", "  /mode  "] {
            assert!(
                matches!(handle_slash_command(input), Some(InputResult::ShowMode)),
                "{input:?} must be answered here"
            );
        }
        // A name still sets the mode, and a longer word is not `/mode`.
        assert!(matches!(
            handle_slash_command("/mode approve"),
            Some(InputResult::BioRouterMode(mode)) if mode == "approve"
        ));
        assert!(matches!(
            handle_slash_command("/mode   chat"),
            Some(InputResult::BioRouterMode(mode)) if mode == "chat"
        ));
        assert!(handle_slash_command("/modes").is_none());

        let line = mode_status_line(biorouter::config::BioRouterMode::Approve);
        assert_eq!(
            line,
            "Mode: approve. Change it with /mode <name>: auto, approve, chat, smart_approve."
        );
        assert_eq!(
            mode_status_line(biorouter::config::BioRouterMode::SmartApprove),
            "Mode: smart_approve. Change it with /mode <name>: auto, approve, chat, smart_approve."
        );
    }

    /// W1-24: `/decisions` (and the other full-screen-only commands) had no classic arm, so
    /// they too went to the model. They answer with one line naming the terminal command.
    #[test]
    fn decisions_in_classic_is_not_sent_to_the_model() {
        for (input, command) in [
            ("/decisions", "/decisions"),
            ("/subagents", "/subagents"),
            ("/subagents list", "/subagents"),
            ("/attach 2", "/attach"),
        ] {
            assert!(
                matches!(handle_slash_command(input), Some(InputResult::TuiOnly(c)) if c == command),
                "{input:?} must be answered here"
            );
        }
        assert!(handle_slash_command("/decisionsx").is_none());

        let note = tui_only_note("/decisions", "20261116_3");
        assert_eq!(
            note,
            "/decisions works in the full-screen chat only. From another terminal: biorouter session decisions 20261116_3"
        );
        assert_eq!(note.lines().count(), 1);
        assert!(tui_only_note("/attach", "20261116_3")
            .ends_with("biorouter session subagents 20261116_3"));
    }

    /// rq2-074/075 (PV-01): the classic REPL had no `/model` arm, so `/model claude_code
    /// claude-haiku-5-5` went to the chat's own model as a prompt, and that model wrote "Model
    /// switched to claude_code/claude-haiku-5-5" itself. Nothing had switched, but the line
    /// read as if a private chat now ran on a public model. `/model` is answered here: bare,
    /// with the chat's model; with anything after it, with the one route that switches (the
    /// resume door, which runs the privacy bind gate).
    #[test]
    fn a_model_command_is_not_sent_to_the_model() {
        for input in ["/model", "  /model  "] {
            assert!(
                matches!(
                    handle_slash_command(input),
                    Some(InputResult::Model(ModelCommand::Show))
                ),
                "{input:?} must be answered here"
            );
        }
        for input in [
            "/model claude_code claude-haiku-5-5",
            "/model   gpt-5.5",
            "/model claude_code/claude-haiku-5-5",
        ] {
            assert!(
                matches!(
                    handle_slash_command(input),
                    Some(InputResult::Model(ModelCommand::Switch))
                ),
                "{input:?} must be answered here"
            );
        }
        // A longer word is not `/model`, and `/mode` keeps its own arms.
        assert!(handle_slash_command("/models").is_none());
        assert!(handle_slash_command("/modelx claude").is_none());
        assert!(matches!(
            handle_slash_command("/mode"),
            Some(InputResult::ShowMode)
        ));
        assert!(matches!(
            handle_slash_command("/mode approve"),
            Some(InputResult::BioRouterMode(mode)) if mode == "approve"
        ));

        let route = "To use another model, exit and run: biorouter session --resume \
                     --session-id 20261116_3 --provider <provider> --model <model>";
        let switch = model_switch_note("20261116_3", true);
        assert_eq!(
            switch,
            format!("A running terminal chat cannot switch its model. {route}")
        );
        assert_eq!(switch.lines().count(), 1);
        assert_eq!(
            model_status_line(
                Some(("Claude Haiku 5.5", Some("Amazon Bedrock"))),
                "20261116_3",
                true
            ),
            format!("Model: Claude Haiku 5.5 (Amazon Bedrock). {route}")
        );
        assert_eq!(
            model_status_line(Some(("GPT-5.5", None)), "20261116_3", true),
            format!("Model: GPT-5.5. {route}")
        );
        // A `--no-session` chat is never stored, so nothing can resume it.
        assert_eq!(
            model_switch_note("20261116_3", false),
            "A running terminal chat cannot switch its model. To use another model, exit and \
             start a chat with: biorouter session --provider <provider> --model <model>"
        );
        assert!(model_status_line(None, "20261116_3", true).starts_with("Model: none yet. "));

        assert!(super::super::completion::SLASH_COMMANDS.contains(&"/model"));
        assert!(HELP_ROWS
            .iter()
            .any(|(row, _)| row.split(' ').next() == Some("/model")));
    }

    #[cfg(feature = "dictation")]
    #[test]
    fn terminal_dictation_retry_and_session_add_are_local_commands() {
        assert!(matches!(
            handle_slash_command("/dictate retry"),
            Some(InputResult::DictateRetry)
        ));
        assert!(
            matches!(handle_slash_command("/dictionary add EPAS1"), Some(InputResult::DictionaryAdd(term)) if term == "EPAS1")
        );
        assert!(matches!(
            handle_slash_command("/dictionary scan"),
            Some(InputResult::DictionaryScan)
        ));
    }
}
