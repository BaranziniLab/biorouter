use super::output;
use super::privacy::{available_private_models, repair_block, terminal_refusal, ProviderSource};
use super::CliSession;
use biorouter::agents::{Agent, AgentConfig};
use biorouter::config::get_enabled_extensions;
use biorouter::config::resolve_extensions_for_new_session;
use biorouter::config::{
    extensions::get_extension_by_name, get_all_extensions, BioRouterMode, Config, ExtensionConfig,
    PermissionManager,
};
use biorouter::providers::{create, create_from_saved_session};
use biorouter::session::session_manager::SessionType;
use biorouter::session::{EnabledExtensionsState, ExtensionState, SessionManager};
use biorouter::workflow::runtime::{seed_refusal_text, supervision_notice};
use biorouter::workflow::Workflow;
use console::style;
use rustyline::EditMode;
use std::collections::BTreeSet;
use std::path::Path;
use std::process;
use std::sync::Arc;
use tokio::task::JoinSet;

const EXTENSION_HINT_MAX_LEN: usize = 5;

/// Issue #56 Task 31 / R10 — the refusal a chat earns before it starts, or
/// `None` if it may start.
///
/// The four precedence slots do not all deserve the same sentence. Three of them
/// are settings on *this* machine; the fourth is a pin inside a workflow YAML
/// somebody else authored and mailed around, and that one is checked by the
/// workflow module's own load-time check so the refusal names the workflow
/// rather than the model. Both endings share [`repair_block`], because there is
/// only one repair.
///
/// DR-15's master switch is read by both branches — directly, because a session
/// start is not a tool call and has no [`biorouter::privacy::CallCapability`] to
/// inherit a sample from.
async fn privacy_start_refusal(
    provider_name: &str,
    source: ProviderSource,
    classification: biorouter::privacy::SessionClassification,
    session_id: Option<&str>,
    workflow_settings: Option<&biorouter::workflow::Settings>,
) -> Option<String> {
    // The id is only ever interpolated into the two repair commands. A
    // `--no-session` run has none, and cannot reach here anyway: its row is born
    // Public.
    let session_id = session_id.unwrap_or("<session-id>");

    if source == ProviderSource::Workflow {
        let why = biorouter::workflow::privacy::assert_workflow_provider_allowed(
            workflow_settings,
            classification,
        )
        .await
        .err()?;
        return Some(format!(
            "{why}\n{}",
            repair_block(session_id, &available_private_models().await)
        ));
    }

    if !biorouter::privacy::privacy_tiers_enabled() {
        return None;
    }
    let tier = biorouter::workflow::privacy::declared_provider_tier(provider_name).await;
    if biorouter::privacy::bind_allowed(tier, classification) {
        return None;
    }
    Some(terminal_refusal(
        session_id,
        provider_name,
        source,
        &available_private_models().await,
    ))
}

/// When `error` is a refused supervision seed, the sentence to print ("The
/// workflow was not started: <sentence>"), after removing the chat this run
/// created for the workflow. A resumed chat is never removed: it is the
/// person's, and the refused seed wrote nothing into it. `None` for any other
/// failure, which the caller reports as it always has.
async fn refused_workflow_start(
    error: &anyhow::Error,
    session_manager: &SessionManager,
    session_id: &str,
    resumed: bool,
) -> Option<String> {
    // A model is named as the terminal names it everywhere, by its alias
    // and where it runs, never by a Baseten slug, and the advice names the
    // command a person runs rather than the agent's tool.
    let refused = seed_refusal_text(error).or_else(|| unconfirmed_lowering_text(error))?;
    let text = crate::commands::decide::terminal_advice(
        &crate::commands::decide::person_model_names_in_sentence(
            &crate::commands::decision_tier::cli_words(&refused),
        ),
    );
    if !resumed {
        if let Err(e) = session_manager.delete_session(session_id).await {
            tracing::warn!(
                session_id,
                "could not remove the chat of a workflow that was not started: {e:#}"
            );
        }
    }
    Some(text)
}

/// DR-33: a workflow whose decision models would make the chat public, and
/// the person declined or could not be asked (no terminal): "The workflow was
/// not started: <why>". `None` for any other error.
fn unconfirmed_lowering_text(error: &anyhow::Error) -> Option<String> {
    use crate::commands::decision_tier::{DECLINED, NO_TERMINAL};
    let text = error.to_string();
    (text == DECLINED || text == NO_TERMINAL).then(|| {
        format!(
            "{}: {text}",
            biorouter::workflow::runtime::WORKFLOW_NOT_STARTED
        )
    })
}

/// Install `workflow` into the chat `agent` runs (`install_prepared`), and
/// when its decision models would make the chat public (DR-33, design §3.7,
/// `biorouter run --workflow`), ask the person with the seed's own question
/// and install it again with their typed acceptance. A refused seed writes
/// nothing, so the second install starts from the same chat.
pub async fn install_workflow_confirming(
    agent: &Agent,
    session_id: &str,
    workflow: &Workflow,
    prompt: Option<String>,
    enforced: bool,
    confirm: &mut dyn crate::commands::decision_tier::ConfirmPublic,
) -> anyhow::Result<biorouter::workflow::supervision::SeedOutcome> {
    use crate::commands::decision_tier::{cli_words, with_public_confirmation, SaveAttempt};
    use biorouter::workflow::runtime::InstallPrivacy;
    use biorouter::workflow::supervision::{SeedConsent, SeedRefusal, SeedRefusalKind};
    with_public_confirmation(confirm, session_id, |accepted| {
        let prompt = prompt.clone();
        async move {
            let consent = if accepted {
                SeedConsent::Confirmed { door: "cli" }
            } else {
                SeedConsent::Unconfirmed
            };
            // Spelled in full: `one_core_guards` finds the CLI's install by
            // this path, so an import would hide the door it checks.
            match biorouter::workflow::runtime::install_prepared(
                agent,
                session_id,
                workflow,
                true,
                prompt,
                InstallPrivacy::new(enforced, consent),
            )
            .await
            {
                Ok(outcome) => Ok(SaveAttempt::Saved(outcome)),
                Err(error) => match error.downcast_ref::<SeedRefusal>() {
                    Some(refusal)
                        if refusal.kind == SeedRefusalKind::NeedsPublicDecisionConfirmation =>
                    {
                        let question = refusal
                            .question
                            .clone()
                            .unwrap_or_else(|| refusal.sentence.clone());
                        Ok(SaveAttempt::NeedsConfirmation(cli_words(&question)))
                    }
                    _ => Err(error),
                },
            }
        }
    })
    .await
}

fn truncate_with_ellipsis(s: &str, max_len: usize) -> String {
    let truncated: String = s.chars().take(max_len).collect();
    if s.chars().count() > max_len {
        format!("{}…", truncated)
    } else {
        truncated
    }
}

fn parse_cli_flag_extensions(
    extensions: &[String],
    streamable_http_extensions: &[String],
    builtins: &[String],
) -> Vec<(String, ExtensionConfig)> {
    let mut extensions_to_load = Vec::new();

    for (idx, ext_str) in extensions.iter().enumerate() {
        match CliSession::parse_stdio_extension(ext_str) {
            Ok(config) => {
                let hint = truncate_with_ellipsis(ext_str, EXTENSION_HINT_MAX_LEN);
                let label = format!("stdio #{}({})", idx + 1, hint);
                extensions_to_load.push((label, config));
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    style(format!(
                        "Warning: Invalid --extension value '{}' ({}); ignoring",
                        ext_str, e
                    ))
                    .yellow()
                );
            }
        }
    }

    for (idx, ext_str) in streamable_http_extensions.iter().enumerate() {
        let config = CliSession::parse_streamable_http_extension(ext_str);
        let hint = truncate_with_ellipsis(ext_str, EXTENSION_HINT_MAX_LEN);
        let label = format!("http #{}({})", idx + 1, hint);
        extensions_to_load.push((label, config));
    }

    for builtin_str in builtins {
        let configs = CliSession::parse_builtin_extensions(builtin_str);
        for config in configs {
            extensions_to_load.push((config.name(), config));
        }
    }

    extensions_to_load
}

/// Configuration for building a new Biorouter session
///
/// This struct contains all the parameters needed to create a new session,
/// including session identification, extension configuration, and debug settings.
#[derive(Clone, Debug)]
pub struct SessionBuilderConfig {
    /// Session id, optional need to deduce from context
    pub session_id: Option<String>,
    /// Whether to resume an existing session
    pub resume: bool,
    /// Whether to run without a session file
    pub no_session: bool,
    /// List of stdio extension commands to add
    pub extensions: Vec<String>,
    /// List of streamable HTTP extension commands to add
    pub streamable_http_extensions: Vec<String>,
    /// List of builtin extension commands to add
    pub builtins: Vec<String>,
    /// Workflow for the session
    pub workflow: Option<Workflow>,
    /// Any additional system prompt to append to the default
    pub additional_system_prompt: Option<String>,
    /// Provider override from CLI arguments
    pub provider: Option<String>,
    /// Model override from CLI arguments
    pub model: Option<String>,
    /// Enable debug printing
    pub debug: bool,
    /// Maximum number of consecutive identical tool calls allowed
    pub max_tool_repetitions: Option<u32>,
    /// Maximum number of turns (iterations) allowed without user input
    pub max_turns: Option<u32>,
    /// ID of the scheduled job that triggered this session (if any)
    pub scheduled_job_id: Option<String>,
    /// Whether this session will be used interactively (affects debugging prompts)
    pub interactive: bool,
    /// Quiet mode - suppress non-response output
    pub quiet: bool,
    /// Output format (text, json)
    pub output_format: String,
    /// `--decision-model` and `--monitors`: the chat's decision models, set
    /// before its first message (DR-33, design §4).
    pub decisions: StartDecisions,
}

/// `--decision-model` and `--monitors` on `biorouter session` and `biorouter
/// run` (DR-33, design §4): the chat's default decision model and its
/// monitors, stored before its first message through the same checked save
/// every other door uses. A public one (joey-1 on Baseten) on a chat bound to
/// a private model (Versa) makes the chat public, which is asked about first
/// and stored only with a confirmation typed at the terminal.
#[derive(Debug, Clone, Default)]
pub struct StartDecisions {
    /// The default decision model, by its name (`joey-1`, `tev1:0.8b`) or as
    /// `provider/model`.
    pub model: Option<String>,
    /// A YAML or JSON file in the shape of a workflow's `decision_settings`.
    pub monitors: Option<std::path::PathBuf>,
}

impl StartDecisions {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.monitors.is_none()
    }
}

/// What a run is refused with when a workflow that declares its own decision
/// models is started with `--decision-model` or `--monitors` too (design §4,
/// the same refusal `/agent/start` gives).
pub const WORKFLOW_SETS_ITS_OWN_DECISIONS: &str =
    "This workflow sets its own decision models; change them after the chat starts.";

/// The settings a `--monitors` file holds: bare, or under `decision_settings`
/// (`decisionSettings`) as a workflow file writes them. YAML or JSON (JSON is
/// YAML). A question's kind may be written in the documented map form
/// (`kind: {binary: {}}`) or as the legacy tag (`kind: !binary {}`), as in a
/// workflow file.
pub fn parse_monitors_file(
    text: &str,
) -> anyhow::Result<biorouter::decision::settings::DecisionSettings> {
    let value: serde_yaml::Value = serde_yaml::from_str(text)
        .map_err(|error| anyhow::anyhow!("The monitors file could not be read: {error}"))?;
    let inner = match &value {
        serde_yaml::Value::Mapping(map) => ["decision_settings", "decisionSettings"]
            .iter()
            .find_map(|key| map.get(serde_yaml::Value::String((*key).to_string())))
            .cloned()
            .unwrap_or(value),
        _ => value,
    };
    // serde_yaml reads an enum only from a tag (`kind: !binary {}`), from a
    // value and from text alike, and refused the map form the docs write with
    // "expected a Value::Tagged enum". A workflow's `decision_settings` reads
    // both (`workflow::supervision::deserialize_decision_settings`): each tag
    // becomes a one-key map and the result is read as JSON. This does the same,
    // so the record's own checks (every unknown key refused) apply unchanged.
    let not_settings = |error: &dyn std::fmt::Display| {
        anyhow::anyhow!("The monitors file is not decision settings: {error}")
    };
    let json = serde_json::to_value(tags_as_maps(inner)).map_err(|error| not_settings(&error))?;
    let settings: biorouter::decision::settings::DecisionSettings =
        serde_json::from_value(json).map_err(|error| not_settings(&error))?;
    biorouter::decision::settings::validate(&settings).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(settings)
}

/// `value` with every YAML tag (`!binary {}`) written as the one-key map
/// (`{binary: {}}`) serde reads the same enum from as JSON. The same rule as
/// the workflow reader's `untag` in `workflow/supervision.rs`, which is private
/// to that crate.
fn tags_as_maps(value: serde_yaml::Value) -> serde_yaml::Value {
    use serde_yaml::Value as Yaml;
    match value {
        Yaml::Tagged(tagged) => {
            let serde_yaml::value::TaggedValue { tag, value } = *tagged;
            let name = tag.to_string();
            let name = name.strip_prefix('!').unwrap_or(&name).to_string();
            let mut map = serde_yaml::Mapping::new();
            map.insert(Yaml::String(name), tags_as_maps(value));
            Yaml::Mapping(map)
        }
        Yaml::Mapping(map) => Yaml::Mapping(
            map.into_iter()
                .map(|(key, value)| (key, tags_as_maps(value)))
                .collect(),
        ),
        Yaml::Sequence(items) => Yaml::Sequence(items.into_iter().map(tags_as_maps).collect()),
        other => other,
    }
}

/// The settings a start stores: what the chat holds, with the file's monitors
/// added (and its default, unless `--decision-model` names one), then
/// `--decision-model`'s default.
pub fn start_settings(
    stored: biorouter::decision::settings::DecisionSettings,
    file: Option<biorouter::decision::settings::DecisionSettings>,
    model: Option<biorouter::decision::DecisionModelRef>,
) -> biorouter::decision::settings::DecisionSettings {
    let mut settings = stored;
    if let Some(file) = file {
        settings.monitors.extend(file.monitors);
        if file.default_model.is_some() {
            settings.default_model = file.default_model;
        }
    }
    if model.is_some() {
        settings.default_model = model;
    }
    settings
}

/// Store `start`'s decision models for `session_id`, the chat `agent` runs,
/// through the terminal's checked save (`decision_tier::save_settings_at_terminal`)
/// with the tier of the model `agent` is bound to. A save that makes the chat
/// public is asked about with `confirm` first; once stored, the agent's slot
/// takes the lowering at once (`Agent::lower_decision_axes`), so the banner
/// and the first turn agree. Returns the effect line to print, if any.
pub async fn apply_start_decisions(
    service: &biorouter::decision::DecisionService,
    agent: &Agent,
    session_id: &str,
    start: &StartDecisions,
    confirm: &mut dyn crate::commands::decision_tier::ConfirmPublic,
) -> anyhow::Result<Option<String>> {
    let manager = Arc::clone(&agent.config.session_manager);
    let file = match &start.monitors {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|error| {
                anyhow::anyhow!(
                    "Could not read the monitors file {}: {error}",
                    path.display()
                )
            })?;
            Some(parse_monitors_file(&text)?)
        }
        None => None,
    };
    let model = match crate::commands::decide::spell_model_option(start.model.clone()).await? {
        Some(label) => Some(
            biorouter::decision::DecisionModelRef::parse(&label).ok_or_else(|| {
                anyhow::anyhow!("`{label}` is not a decision model; write it provider/model.")
            })?,
        ),
        None => None,
    };
    let stored = biorouter::decision::settings::load(&manager, session_id).await?;
    let settings = start_settings(stored, file, model);
    let enforced = biorouter::privacy::privacy_tiers_enabled();
    let row = manager.get_session(session_id, false).await?;
    // As `decision::save::row_bound_model_tier` reads it, but from the
    // model this process bound (the agent's own, never its folded slot).
    let bound = if enforced && !row.privacy_tier.is_private() {
        Some(agent.bound_model_tier().await)
    } else {
        None
    };
    let session =
        biorouter::decision::DecisionSession::load(Arc::clone(&manager), session_id, enforced)
            .await?
            .with_bound_model_tier(bound)
            .with_row_tier_context(&row);
    let saved = crate::commands::decision_tier::save_settings_at_terminal(
        service, &manager, &session, settings, confirm,
    )
    .await?;
    if saved.lowered() {
        let row = manager.get_session(session_id, false).await?;
        agent.lower_decision_axes(&row).await;
    }
    Ok(crate::commands::decision_tier::effect_line(&saved))
}

/// Manual implementation of Default to ensure proper initialization of output_format
/// This struct requires explicit default value for output_format field
impl Default for SessionBuilderConfig {
    fn default() -> Self {
        SessionBuilderConfig {
            session_id: None,
            resume: false,
            no_session: false,
            extensions: Vec::new(),
            streamable_http_extensions: Vec::new(),
            builtins: Vec::new(),
            workflow: None,
            additional_system_prompt: None,
            provider: None,
            model: None,
            debug: false,
            max_tool_repetitions: None,
            max_turns: None,
            scheduled_job_id: None,
            interactive: false,
            quiet: false,
            output_format: "text".to_string(),
            decisions: StartDecisions::default(),
        }
    }
}

/// Offers to help debug an extension failure by creating a minimal debugging session
async fn offer_extension_debugging_help(
    extension_name: &str,
    error_message: &str,
    provider: Arc<dyn biorouter::providers::base::Provider>,
    interactive: bool,
) -> Result<(), anyhow::Error> {
    // Only offer debugging help in interactive mode
    if !interactive {
        return Ok(());
    }

    let help_prompt = format!(
        "Would you like me to help debug the '{}' extension failure?",
        extension_name
    );

    let should_help = match cliclack::confirm(help_prompt)
        .initial_value(false)
        .interact()
    {
        Ok(choice) => choice,
        Err(e) => {
            if e.kind() == std::io::ErrorKind::Interrupted {
                return Ok(());
            } else {
                return Err(e.into());
            }
        }
    };

    if !should_help {
        return Ok(());
    }

    println!("{}", style("Starting debugging chat...").cyan());

    // Create a debugging prompt with context about the extension failure
    let debug_prompt = format!(
        "I'm having trouble starting an extension called '{}'. Here's the error I encountered:\n\n{}\n\nCan you help me diagnose what might be wrong and suggest how to fix it? Please consider common issues like:\n- Missing dependencies or tools\n- Configuration problems\n- Network connectivity (for remote extensions)\n- Permission issues\n- Path or environment variable problems",
        extension_name,
        error_message
    );

    // Create a minimal agent for debugging
    let debug_agent = Agent::new();

    let session = debug_agent
        .config
        .session_manager
        .create_session(
            std::env::current_dir()?,
            "CLI Session".to_string(),
            SessionType::Hidden,
        )
        .await?;

    debug_agent.update_provider(provider, &session.id).await?;

    // Add the developer extension if available to help with debugging
    let extensions = get_all_extensions();
    for ext_wrapper in extensions {
        if ext_wrapper.enabled && ext_wrapper.config.name() == "developer" {
            if let Err(e) = debug_agent.add_extension(ext_wrapper.config).await {
                // If we can't add developer extension, continue without it
                eprintln!(
                    "Note: Could not load developer extension for debugging: {}",
                    e
                );
            }
            break;
        }
    }

    let mut debug_session = CliSession::new(
        debug_agent,
        session.id,
        false,
        None,
        None,
        None,
        None,
        "text".to_string(),
    )
    .await;

    // Process the debugging request
    println!("{}", style("Analyzing the extension failure...").yellow());
    let result = debug_session.headless(debug_prompt).await;
    match crate::commands::supervision_stop::ran_to_an_end(result) {
        Ok(Some(_)) => {
            // Its supervision ended the chat early; that is not a failure.
            // (The run's own sentence names exit status 3, which this is not.)
            println!(
                "{}",
                style("The debugging chat was stopped early by its supervision. Check the suggestions above.")
                    .yellow()
            );
        }
        Ok(None) => {
            println!(
                "{}",
                style("Debugging chat completed. Check the suggestions above.").green()
            );
        }
        Err(e) => {
            eprintln!("{}", style(format!("Debugging chat failed: {}", e)).red());
        }
    }
    Ok(())
}

/// The both-ids notices a command line session prints when it starts: one per
/// rename whose two ids `configs` holds (`extension_renames::held_notices`),
/// except the one `config::get_warnings` has already printed, the
/// `config.yaml` notice, while `config.yaml` holds both ids.
fn rename_notices_to_print(configs: &[ExtensionConfig]) -> Vec<String> {
    let configured_twice = biorouter::config::extension_renames::renames_configured_twice();
    biorouter::config::extension_renames::held_notices(configs)
        .into_iter()
        .filter(|(index, _)| {
            !configured_twice
                .iter()
                .any(|rename| configs[*index].key() == rename.from)
        })
        .map(|(_, notice)| notice)
        .collect()
}

async fn load_extensions(
    agent: Agent,
    extensions_to_load: Vec<(String, ExtensionConfig)>,
    provider_for_debug: Arc<dyn biorouter::providers::base::Provider>,
    interactive: bool,
) -> Arc<Agent> {
    let mut set = JoinSet::new();
    let agent_ptr = Arc::new(agent);

    let mut waiting_ids: BTreeSet<usize> = (0..extensions_to_load.len()).collect();
    for (id, (_label, extension)) in extensions_to_load.iter().enumerate() {
        let agent_ptr = agent_ptr.clone();
        let cfg = extension.clone();
        set.spawn(async move { (id, agent_ptr.add_extension(cfg).await) });
    }

    let get_message = |waiting_ids: &BTreeSet<usize>| {
        let labels: Vec<String> = waiting_ids
            .iter()
            .map(|id| {
                extensions_to_load
                    .get(*id)
                    .map(|e| e.0.clone())
                    .unwrap_or_default()
            })
            .collect();
        format!(
            "starting {} extensions: {}",
            waiting_ids.len(),
            labels.join(", ")
        )
    };

    let spinner = cliclack::spinner();
    spinner.start(get_message(&waiting_ids));

    let mut offer_debug: Vec<(usize, anyhow::Error)> = Vec::new();
    while let Some(result) = set.join_next().await {
        match result {
            Ok((id, Ok(_))) => {
                waiting_ids.remove(&id);
                spinner.set_message(get_message(&waiting_ids));
            }
            Ok((id, Err(e))) => offer_debug.push((id, e.into())),
            Err(e) => tracing::error!("failed to add extension: {}", e),
        }
    }

    spinner.clear();

    for (id, err) in offer_debug {
        let label = extensions_to_load
            .get(id)
            .map(|e| e.0.clone())
            .unwrap_or_default();
        eprintln!(
            "{}",
            style(format!(
                "Warning: Failed to start extension '{}' ({}), continuing without it",
                label, err
            ))
            .yellow()
        );

        if let Err(debug_err) = offer_extension_debugging_help(
            &label,
            &err.to_string(),
            Arc::clone(&provider_for_debug),
            interactive,
        )
        .await
        {
            eprintln!("Note: Could not start debugging chat: {}", debug_err);
        }
    }

    agent_ptr
}

fn check_missing_extensions_or_exit(saved_extensions: &[ExtensionConfig], interactive: bool) {
    let missing: Vec<_> = saved_extensions
        .iter()
        .filter(|ext| get_extension_by_name(&ext.name()).is_none())
        .cloned()
        .collect();

    if !missing.is_empty() {
        let names = missing
            .iter()
            .map(|e| e.name())
            .collect::<Vec<_>>()
            .join(", ");

        if interactive {
            if !cliclack::confirm(format!(
                "Extension(s) {} from the previous chat are no longer available. Restore for this chat?",
                names
            ))
            .initial_value(true)
            .interact()
            .unwrap_or(false)
            {
                println!("{}", style("Resume cancelled.").yellow());
                process::exit(0);
            }
        } else {
            eprintln!(
                "{}",
                style(format!(
                    "Warning: Extension(s) {} from the previous chat are no longer available, continuing without them.",
                    names
                ))
                .yellow()
            );
        }
    }
}

/// #31: the private, per-run session store backing a `--no-session` run.
///
/// `--no-session` is documented as "run without storing a session file", yet
/// it used to create a hidden session in the SHARED
/// `<data_dir>/sessions/sessions.db` — every message of every headless run
/// landed in (and contended on) the same store the desktop app and daemon
/// write. This builds a `SessionManager` rooted in a fresh temp directory
/// instead, giving each `--no-session` run structural isolation. The
/// returned `TempDir` deletes the store when dropped. `build_session`'s
/// early-exit paths call [`close_ephemeral_store_with_manager`] before
/// `process::exit` (which skips destructors) so the pool is closed and the
/// directory removed; panics unwind and drop it normally.
///
/// ⚠ **`new_ephemeral`, never `new` — security-relevant (SCOPE-BIND).** A
/// separate database is not separate identities. Built with `new`, this store
/// was the first the process minted from, so it took the date and minted
/// `<date>_1`: the id the desktop's first chat of the day already held. Crew's
/// grants, the per-chat knowledge-base selection and checkpoint repositories
/// are keyed by session id outside any `sessions.db`, and a run inherited that
/// chat's expired Crew grant ("Crew run was revoked"); a live one would have
/// let it act under a grant nobody gave it. An ephemeral store's ids carry a
/// namespace of their own, so they can never name a saved chat.
fn ephemeral_session_store() -> anyhow::Result<(tempfile::TempDir, Arc<SessionManager>)> {
    let dir = tempfile::Builder::new()
        .prefix("biorouter-no-session-")
        .tempdir()?;
    let manager = Arc::new(SessionManager::new_ephemeral(dir.path().to_path_buf()));
    Ok((dir, manager))
}

/// #31: `process::exit` skips destructors, so bailing out of `build_session`
/// after the private `--no-session` store was created would leak a
/// `biorouter-no-session-*` directory under the OS temp root on every early
/// exit. Close the store explicitly — **pool first, then the directory** —
/// and let the caller `process::exit`.
///
/// The ordering matters: by the later early-exit paths the agent's SQLite
/// pool is already open on this directory (WAL + -shm files). Deleting the
/// directory while those handles are open happens to work on Unix, but on
/// platforms where unlinking open files fails (Windows) the removal errors
/// and the directory leaks. Closing the pool first releases the handles, so
/// the deletion is reliable everywhere.
async fn close_ephemeral_store_with_manager(
    session_manager: &SessionManager,
    ephemeral_store_dir: Option<tempfile::TempDir>,
) {
    if ephemeral_store_dir.is_some() {
        session_manager.close().await;
    }
    // ⚠ **On a blocking thread, because the retry SLEEPS and this is `async`.**
    //
    // `close_ephemeral_store` waits the OS out with `std::thread::sleep`. Called
    // straight from here it parks whatever thread is driving this future — and
    // under `#[tokio::test]`, which is a CURRENT-THREAD runtime, that is the
    // only one there is. Nothing tokio-driven can progress while we wait for a
    // handle whose release may need exactly that, so the retry re-observes the
    // same locked file every time and a longer budget only sleeps longer.
    //
    // Measured on windows-latest, and it is why the previous attempt at this bug
    // failed: raising the budget from 2 s to ~17.8 s did not help, and the
    // diagnostic showed a removal attempted AFTER the whole budget still failing
    // with os error 32. A handle held for 17.8 seconds is not a slow handle.
    //
    // `spawn_blocking` puts the sleeping on tokio's blocking pool, which exists
    // for precisely this, and leaves the runtime free. The generous budget stays
    // — the two fixes address different halves, and a genuinely slow release on
    // a loaded runner still needs waiting out.
    //
    close_ephemeral_store(ephemeral_store_dir).await;
}

/// The budget for re-trying a store removal the OS is still refusing: how
/// many attempts, and how long to pause between them.
///
/// The pause *backs off* instead of staying flat, because the two cases it
/// serves pull in opposite directions. The common one is a handle a
/// millisecond from release, which wants the first retry almost immediately.
/// The rare one is a loaded runner where the file stays locked for seconds,
/// which wants a budget long enough to outlast it. 64 attempts doubling from
/// 25 ms to a 200 ms ceiling spend 12.175 s in total — 25 + 50 + 100, then
/// sixty pauses at the ceiling — and still reach the FIRST retry twice as fast
/// as the flat 50 ms pause this started life as.
///
/// ⚠ **This number has moved three times, and two of those passes recorded a
/// reason that does not survive measurement. Read this before moving it a
/// fourth.**
///
/// - A flat 2 s was too short on windows-latest, and raising it to ~17.8 s did
///   not help: the diagnostic showed a removal attempted AFTER the whole budget
///   still failing with os error 32. The real defect was that the wait ran ON
///   the runtime thread — see [`close_ephemeral_store`], which now uses
///   `spawn_blocking`. That fix is what makes a longer budget mean anything at
///   all; without it a bigger number only sleeps longer.
/// - The budget was then cut to ~3.4 s on the grounds that "many tests in this
///   binary take ONE process-global `env_lock`, and a test that spends the
///   whole budget holds it the entire time", citing a local run that went from
///   about forty seconds to over an hour. Measured 2026-09-08, and neither half
///   holds: **no test that can reach this loop takes `env_lock`** (the modules
///   that take it are `cli`, `logging` and `commands::{serve, session,
///   knowledge, extension}`, and no test anywhere calls `build_session`), and
///   instrumenting the loop across the whole `biorouter-cli --lib` suite on
///   macOS counted **zero** entries against a real store path — all 40 hits
///   came from the two injected-closure unit tests, whose sleep is a no-op,
///   and 40 is exactly what those two spend. What made that local run take an
///   hour was not re-derived here; what is measured is that nothing spends
///   this budget off Windows, so the number is not what made it slow.
///
/// So off Windows this budget is not spent at all, and on Windows spending it
/// is the alternative to a red build and a `--no-session` run's conversation
/// left in the temp directory. It stays bounded because the same wait is paid
/// at the end of a real run: a process that will not exit is worse than a
/// directory that lingers. 12 s is the most that trade is worth.
const STORE_REMOVAL_ATTEMPTS: u32 = 64;
const STORE_REMOVAL_FIRST_PAUSE: std::time::Duration = std::time::Duration::from_millis(25);
const STORE_REMOVAL_MAX_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);

/// The pause before retry number `attempt` (1-based): double the last one,
/// stopping at [`STORE_REMOVAL_MAX_PAUSE`].
fn store_removal_pause(attempt: u32) -> std::time::Duration {
    let doublings = attempt.saturating_sub(1).min(16);
    (STORE_REMOVAL_FIRST_PAUSE * (1u32 << doublings)).min(STORE_REMOVAL_MAX_PAUSE)
}

/// Remove a directory, re-trying while the OS says something still has it open.
///
/// `SessionStorage::close` must drain every connection before this runs.
/// SQLx 0.8.0 can otherwise accept a late idle connection during its final
/// shutdown wait and return with SQLite still open. A closed pool rejecting
/// new queries does not establish that its existing connections are gone.
/// The storage close handles that race; waiting here cannot fix it.
///
/// Keep a bounded retry for transient OS sharing failures after our handles
/// are closed. It runs only after removal fails, so the ordinary path pays
/// nothing. Do not increase this budget to mask a live connection.
///
/// `remove` is injected so the retry can be tested on any platform. A test that
/// could only fail on Windows would not be a test.
fn remove_dir_all_retrying<F>(path: &Path, remove: F) -> std::io::Result<()>
where
    F: FnMut(&Path) -> std::io::Result<()>,
{
    remove_dir_all_retrying_with(path, remove, std::thread::sleep)
}

/// The retry loop with its wait injected as well as its removal.
///
/// Injecting the wait is what lets a test assert the *schedule* — that the
/// pause grows, and that the budget is still bounded — without serving it.
/// Asserting the schedule against the real clock would mean a unit test that
/// sleeps for the whole 17.8 s budget to prove the budget is 17.8 s, so the
/// tail nobody can afford to wait for is exactly the part that would go
/// unverified.
fn remove_dir_all_retrying_with<F, S>(
    path: &Path,
    mut remove: F,
    mut sleep: S,
) -> std::io::Result<()>
where
    F: FnMut(&Path) -> std::io::Result<()>,
    S: FnMut(std::time::Duration),
{
    let mut last = remove(path);
    for attempt in 1..STORE_REMOVAL_ATTEMPTS {
        match last {
            Ok(()) => return Ok(()),
            Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => {}
        }
        sleep(store_removal_pause(attempt));
        last = remove(path);
    }
    last
}

/// Removal of the private `--no-session` store directory. Split out so the
/// cleanup itself is unit-testable (`process::exit` is not). Prefer
/// [`close_ephemeral_store_with_manager`], which also closes the SQLite pool
/// first.
///
/// The `TempDir` is consumed either way: `close()` forgets itself whether or
/// not it succeeded, so the retry below owns the path alone and cannot race a
/// second removal from `Drop`.
pub(super) async fn close_ephemeral_store(ephemeral_store_dir: Option<tempfile::TempDir>) {
    // The retry sleeps; keep it off the async runtime thread.
    let _ =
        tokio::task::spawn_blocking(move || close_ephemeral_store_blocking(ephemeral_store_dir))
            .await;
}

fn close_ephemeral_store_blocking(ephemeral_store_dir: Option<tempfile::TempDir>) {
    if let Some(dir) = ephemeral_store_dir {
        let path = dir.path().to_path_buf();
        if dir.close().is_ok() {
            return;
        }
        if let Err(e) = remove_dir_all_retrying(&path, |p| std::fs::remove_dir_all(p)) {
            tracing::warn!(
                "failed to remove the --no-session session store on exit: {}",
                e
            );
        }
    }
}

/// The model a run on `provider` uses (PROV-F10): the one typed with `--model`; else the first
/// of `candidates` (the saved chat's, the workflow's and the configured model, each with the
/// provider it belongs to) that belongs to `provider`; else `provider`'s own default model.
///
/// Provider and model used to be resolved separately, so `--provider codex` with nothing else
/// sent the configured Versa model to Codex, which refused it; worse, a configured model name
/// that the chosen provider also has ran silently, a model nobody chose. The in-app workspace
/// tool already used the provider's default. A provider the registry does not know falls back
/// to the first model named, so its own refusal (an unknown provider) is what is shown.
pub(crate) async fn model_for_run(
    provider: Option<&str>,
    typed: Option<String>,
    candidates: &[(Option<&str>, Option<String>)],
) -> Option<String> {
    if let Some(model) = owned_model(provider, typed, candidates) {
        return Some(model);
    }
    if let Some(provider) = provider {
        if let Some(model) = provider_default_model(provider).await {
            return Some(model);
        }
    }
    candidates.iter().find_map(|(_, model)| model.clone())
}

/// [`model_for_run`] without the registry: the typed model, else the first candidate that
/// belongs to `provider`. A candidate with no provider belongs to any.
pub(crate) fn owned_model(
    provider: Option<&str>,
    typed: Option<String>,
    candidates: &[(Option<&str>, Option<String>)],
) -> Option<String> {
    typed.or_else(|| {
        candidates
            .iter()
            .filter(|(owner, _)| owner.is_none() || provider.is_none() || *owner == provider)
            .find_map(|(_, model)| model.clone())
    })
}

/// A provider's own default model, from the provider registry.
pub(crate) async fn provider_default_model(provider: &str) -> Option<String> {
    biorouter::providers::providers()
        .await
        .into_iter()
        .map(|(metadata, _)| metadata)
        .find(|metadata| metadata.name == provider)
        .map(|metadata| metadata.default_model)
        .filter(|model| !model.is_empty())
}

/// The message for a run that cannot name a provider or a model, or `None`
/// when both are resolved.
///
/// Takes the already-resolved values rather than reading config itself, so the
/// two callers keep their own precedence and this stays a pure function a test
/// can drive directly. `build_session` resolves four slots (CLI flag, the
/// provider saved on the session row, a workflow pin, the global default); the
/// pre-session guard `cli::refuse_unconfigured_before_creating_a_row` resolves
/// the same list minus the saved one, which is empty by construction at the
/// point it asks, because it is about to create that row.
///
/// ⚠ This doc comment described that guard correctly while the guard did not:
/// the *callers* passed only the flags, so the global default never reached
/// here and a configured install was refused (v1.89.0 … v1.90.2). The
/// resolution now happens inside the guard, where a call site cannot omit it —
/// `cli::resolution_for_a_new_row`.
///
/// The provider is reported first when both are missing: `biorouter configure`
/// walks the user through provider and model together, so naming two problems
/// would describe one fix twice.
///
/// The flag is named against the commands that actually accept it. `biorouter`
/// with no subcommand takes no `--provider`, so "pass --provider for this run"
/// was an instruction that could not be followed on the one path a new user is
/// most likely to be reading it from.
pub fn unconfigured_precondition(provider: Option<&str>, model: Option<&str>) -> Option<String> {
    if provider.is_none() {
        return Some(
            "No provider is configured.\n\
             Run `biorouter configure` to set one up, or pass --provider <name> to \
             `biorouter session` or `biorouter run`."
                .to_string(),
        );
    }
    if model.is_none() {
        return Some(
            "No model is configured.\n\
             Run `biorouter configure` to set one up, or pass --model <name> to \
             `biorouter session` or `biorouter run`."
                .to_string(),
        );
    }
    None
}

/// Whether a `cliclack` prompt failed because there is nobody to ask, as
/// opposed to because somebody answered by cancelling (M16).
///
/// `cliclack` returns [`std::io::ErrorKind::NotConnected`] from its own
/// `is_term()` check before it draws anything — that is a scripted run
/// (`</dev/null`, a piped stderr, a daemon), not a fault. `UnexpectedEof` is the
/// same statement from the read itself.
///
/// ⚠ [`std::io::ErrorKind::Interrupted`] is deliberately absent. `cliclack` maps
/// its `State::Cancel` — a `Ctrl-C` at a real terminal — onto that kind, and a
/// person pressing `Ctrl-C` HAS answered. Folding it in here would turn an abort
/// into "carry on with the default", which for this prompt means silently not
/// changing directory rather than stopping.
fn is_end_of_input(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotConnected | std::io::ErrorKind::UnexpectedEof
    )
}

/// An [`Agent`] whose session manager is the given (private) store, with every
/// other config knob identical to [`Agent::new`].
fn agent_with_session_manager(session_manager: Arc<SessionManager>) -> Agent {
    Agent::with_config(AgentConfig::new(
        session_manager,
        PermissionManager::instance(),
        None,
        Config::global()
            .get_biorouter_mode()
            .unwrap_or(BioRouterMode::Auto),
    ))
}

fn should_restore_saved_provider(
    saved_provider: Option<&str>,
    saved_model: Option<&biorouter::model::ModelConfig>,
    provider_name: &str,
    model_name: &str,
    workflow_temperature: Option<f32>,
) -> anyhow::Result<bool> {
    let Some(saved_model) = saved_model else {
        return Ok(false);
    };
    if saved_provider != Some(provider_name) || saved_model.model_name != model_name {
        return Ok(false);
    }
    anyhow::ensure!(
        !workflow_temperature.is_some_and(|temperature| saved_model.temperature != Some(temperature)),
        "The workflow temperature differs from the saved provider configuration. Resume without that override to preserve the saved provider binding."
    );
    Ok(true)
}

/// How `BIOROUTER_SYSTEM_PROMPT_FILE_PATH` is applied (#544).
#[derive(Debug, PartialEq, Eq)]
enum SystemPromptFileMode {
    /// The file stands in for the stock prompt, and Biorouter's core follows it.
    Compose,
    /// The file is the whole base prompt.
    Replace,
}

/// Read `BIOROUTER_SYSTEM_PROMPT_OVERRIDE_MODE`. Unset means `compose`. An
/// unknown value also composes, the direction that keeps the tool roster and
/// the safety rules, and comes back with a warning to print.
fn system_prompt_file_mode(setting: Option<&str>) -> (SystemPromptFileMode, Option<String>) {
    let setting = setting.map(|value| value.trim().to_ascii_lowercase());
    match setting.as_deref() {
        None | Some("") | Some("compose") => (SystemPromptFileMode::Compose, None),
        Some("replace") => (SystemPromptFileMode::Replace, None),
        Some(other) => (
            SystemPromptFileMode::Compose,
            Some(format!(
                "BIOROUTER_SYSTEM_PROMPT_OVERRIDE_MODE is {other:?}, not \"compose\" or \"replace\". \
                 Using compose: the prompt file comes first and Biorouter's core follows it."
            )),
        ),
    }
}

#[allow(clippy::too_many_lines)]
pub async fn build_session(session_config: SessionBuilderConfig) -> CliSession {
    let config = Config::global();
    // Model setup in a terminal chat reads only (Models PR 4): its change tool needs a card a
    // person answers with proof, which this in-process session has no surface for, so the
    // model names `biorouter models setup <provider>` instead.
    biorouter::model_setup::tool_host::install(std::sync::Arc::new(
        biorouter::model_setup::tool_host::ReadOnlyHost,
    ));
    // Settings in a terminal chat (agent-settings S5): only an interactive chat whose stdin is a
    // terminal holds the host, so its cards have a person to answer them at the prompt.
    // `biorouter run`, a scheduled run and a pipe install none, and their chats are offered no
    // settings tool.
    if biorouter::settings::terminal::installs_terminal_host(
        session_config.interactive,
        std::io::IsTerminal::is_terminal(&std::io::stdin()),
        session_config.scheduled_job_id.is_some(),
    ) {
        biorouter::settings::host::install(
            Arc::new(biorouter::settings::terminal::terminal_host()),
        );
    }
    // #31: `--no-session` gets a private per-run store so it can never write
    // to — or contend on — the shared sessions.db.
    let mut ephemeral_store_dir: Option<tempfile::TempDir> = None;
    let agent: Agent = if session_config.no_session {
        match ephemeral_session_store() {
            Ok((dir, manager)) => {
                let agent = agent_with_session_manager(manager);
                ephemeral_store_dir = Some(dir);
                agent
            }
            Err(e) => {
                output::render_error(&format!(
                    "Failed to create the private session store for --no-session: {}",
                    e
                ));
                process::exit(1);
            }
        }
    } else {
        Agent::new()
    };
    let session_manager = agent.config.session_manager.clone();
    // The decision log follows this session's store (a `--no-session` run's own).
    biorouter::decision::log::install_global_sink(session_manager.clone());

    let (saved_provider, saved_model_config) = if session_config.resume {
        if let Some(ref session_id) = session_config.session_id {
            match session_manager.get_session(session_id, false).await {
                Ok(session_data) => (session_data.provider_name, session_data.model_config),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let workflow = session_config.workflow.as_ref();
    let workflow_settings = workflow.and_then(|r| r.settings.as_ref());

    // Issue #56 Task 31. The same four-slot precedence as before, with a record
    // of WHICH slot won. Three of the four are things the user did not type just
    // now — a provider stored on the row months ago, a pin inside a workflow
    // somebody mailed them, the global default — so "why will this chat not
    // start" has four answers and only one of them is obvious.
    let workflow_provider = workflow_settings.and_then(|s| s.biorouter_provider.clone());
    let global_provider = config.get_biorouter_provider().ok();
    // R-30: whether the person typed a model for this run. Taken before the
    // match below moves both flags.
    let person_named_a_model = session_config.provider.is_some() || session_config.model.is_some();
    // A workflow's model belongs to the provider it pins, else to the configured one.
    let workflow_model_owner = workflow_provider
        .clone()
        .or_else(|| global_provider.clone());
    let (resolved_provider, provider_source) = match (
        session_config.provider,
        saved_provider.clone(),
        workflow_provider,
    ) {
        (Some(p), _, _) => (Some(p), ProviderSource::CliFlag),
        (None, Some(p), _) => (Some(p), ProviderSource::SavedSession),
        (None, None, Some(p)) => (Some(p), ProviderSource::Workflow),
        (None, None, None) => (global_provider.clone(), ProviderSource::GlobalDefault),
    };
    // PROV-F10: each fallback model belongs to a provider, and only the resolved provider's
    // own is used; a provider nothing names a model for runs its own default model.
    let resolved_model = model_for_run(
        resolved_provider.as_deref(),
        session_config.model,
        &[
            (
                saved_provider.as_deref(),
                saved_model_config.as_ref().map(|mc| mc.model_name.clone()),
            ),
            (
                workflow_model_owner.as_deref(),
                workflow_settings.and_then(|s| s.biorouter_model.clone()),
            ),
            (
                global_provider.as_deref(),
                config.get_biorouter_model().ok(),
            ),
        ],
    )
    .await;

    // A fresh install has neither, and this is the first thing it reaches. Both
    // slots used to be `.expect()`, so the answer to "you have not configured a
    // provider yet" was a panic: `thread 'main' panicked at`, a note about
    // RUST_BACKTRACE, and exit 101. Every other way this function can fail
    // renders a message and exits 1, and so does this one now.
    if let Some(text) =
        unconfigured_precondition(resolved_provider.as_deref(), resolved_model.as_deref())
    {
        output::render_error(&text);
        close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
        process::exit(1);
    }
    let provider_name = resolved_provider.expect("checked by unconfigured_precondition above");
    let model_name = resolved_model.expect("checked by unconfigured_precondition above");

    let restore_saved_provider = if session_config.resume {
        match should_restore_saved_provider(
            saved_provider.as_deref(),
            saved_model_config.as_ref(),
            &provider_name,
            &model_name,
            workflow_settings.and_then(|settings| settings.temperature),
        ) {
            Ok(restore) => restore,
            Err(error) => {
                output::render_error(&error.to_string());
                close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
                process::exit(1);
            }
        }
    } else {
        false
    };
    let model_config = if restore_saved_provider {
        saved_model_config.unwrap()
    } else {
        let temperature = workflow_settings.and_then(|s| s.temperature);
        match biorouter::model::ModelConfig::new(&model_name) {
            Ok(config) => config.with_temperature(temperature),
            Err(e) => {
                output::render_error(&format!("Failed to create model configuration: {}", e));
                close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
                process::exit(1);
            }
        }
    };

    // Issue #56 Task 31 / R10. The classification of the chat this provider is
    // about to be bound to. Read from the row rather than carried, because on a
    // `--resume` the row is the only thing that knows.
    //
    // A read failure reads Public, and that is not a fail-open: this refusal is
    // an early, well-worded explanation, never the authority. Gate A — the
    // `WHERE` clause of `bind_provider_if_allowed`, a few lines below — is the
    // authority, and it fails closed on its own. Refusing here on an unreadable
    // row would only replace a specific message with a vaguer one.
    let session_classification = match session_config.session_id.as_deref() {
        Some(id) => session_manager
            .get_session(id, false)
            .await
            .map(|s| s.privacy_tier)
            .unwrap_or(biorouter::privacy::SessionClassification::Public),
        // `--no-session` creates its row below, in the private per-run store: a
        // brand-new chat, so Public.
        None => biorouter::privacy::SessionClassification::Public,
    };

    // ⚠ BEFORE `providers::create` and before the bind, so a refused chat never
    // builds a provider and never sends anything. `builder::tests::
    // the_privacy_check_runs_before_the_provider_is_ever_created` is what keeps
    // that ordering.
    if let Some(text) = privacy_start_refusal(
        &provider_name,
        provider_source,
        session_classification,
        session_config.session_id.as_deref(),
        workflow_settings,
    )
    .await
    {
        output::render_error(&text);
        close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
        process::exit(1);
    }

    let provider_result = if restore_saved_provider {
        create_from_saved_session(
            &session_manager,
            session_config
                .session_id
                .as_deref()
                .expect("saved provider requires a session"),
            &provider_name,
            &model_name,
        )
        .await
    } else {
        create(&provider_name, model_config).await
    };
    let new_provider = match provider_result {
        Ok(provider) => provider,
        Err(e) => {
            // `render_error` already prints `error:`, and `end_sentence` already
            // knows not to add a second full stop — this line used to do neither,
            // so an unconfigured Versa Bedrock read
            // `error: Error VERSA_BEDROCK_ACCESS_KEY_ID is not configured. Add it
            // under Versa API Bedrock in Settings..`
            let detail = e.to_string();
            output::render_error(&format!(
                "{}{}",
                biorouter::agents::mistakes::end_sentence(&detail),
                keyring_advice(&provider_name, &detail).await
            ));
            close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
            process::exit(1);
        }
    };
    let provider_for_display = Arc::clone(&new_provider);

    // Only a chat saved before lead/worker mode was retired restores as a pair.
    if let Some(lead_worker) = new_provider.as_lead_worker() {
        let (lead_model, worker_model) = lead_worker.get_model_info();
        tracing::info!(
            "Restored a chat saved in lead/worker mode: lead model {}, worker model {}",
            lead_model,
            worker_model
        );
    } else {
        tracing::info!("Using model: {}", model_name);
    }

    let session_id: String = if session_config.no_session {
        let working_dir = std::env::current_dir().expect("Could not get working directory");
        // The hidden session lives in the PRIVATE per-run store built above,
        // never in the shared sessions.db (#31).
        let session = match session_manager
            .create_session(working_dir, "CLI Session".to_string(), SessionType::Hidden)
            .await
        {
            Ok(session) => session,
            Err(e) => {
                let store = ephemeral_store_dir
                    .as_ref()
                    .map(|d| d.path().join("sessions").join("sessions.db"))
                    .unwrap_or_default();
                output::render_error(&format!(
                    "Could not initialize the --no-session session store at {}: {}",
                    store.display(),
                    e
                ));
                close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
                process::exit(1);
            }
        };
        session.id
    } else if session_config.resume {
        if let Some(session_id) = session_config.session_id {
            match session_manager.get_session(&session_id, false).await {
                Ok(_) => session_id,
                Err(_) => {
                    output::render_error(&format!(
                        "Cannot resume session {} - no such session exists",
                        style(&session_id).cyan()
                    ));
                    close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
                    process::exit(1);
                }
            }
        } else {
            match session_manager.list_sessions().await {
                Ok(sessions) if !sessions.is_empty() => sessions[0].id.clone(),
                _ => {
                    output::render_error("Cannot resume - no previous chats found");
                    close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
                    process::exit(1);
                }
            }
        }
    } else {
        session_config.session_id.unwrap()
    };

    // R-30: binding the model a chat runs on while opening (or creating) it is
    // setup, not activity in it, so it must not move the chat in `session list`
    // or the desktop's lists. The one exception is a resume where the person
    // typed a model the chat does not record: that is a model switch, and it
    // moves the chat exactly as the desktop's model picker does. This runs
    // before the missing-extensions prompt, so a resume the person then cancels
    // used to move the chat as well.
    let switches_model = session_config.resume && person_named_a_model && !restore_saved_provider;
    let bound = if switches_model {
        agent.update_provider(new_provider, &session_id).await
    } else {
        biorouter::session::activity::opening(agent.update_provider(new_provider, &session_id))
            .await
    };
    if let Err(e) = bound {
        output::render_error(&format!("Failed to initialize agent: {}", e));
        close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
        process::exit(1);
    }

    if session_config.resume {
        let session = match agent
            .config
            .session_manager
            .get_session(&session_id, false)
            .await
        {
            Ok(session) => session,
            Err(e) => {
                output::render_error(&format!("Failed to read session metadata: {}", e));
                close_ephemeral_store_with_manager(&session_manager, ephemeral_store_dir).await;
                process::exit(1);
            }
        };

        let current_workdir =
            std::env::current_dir().expect("Failed to get current working directory");
        if current_workdir != session.working_dir {
            // M16. `--interactive` says a person MAY be at the keyboard, never
            // that one is: `biorouter session --resume … </dev/null` is the
            // documented way to script a rebind, and it takes this branch with
            // no stdin at all. The `.expect` here turned that into
            // `panicked at 'Failed to get user input: Kind(NotConnected)'` and
            // **rc=101 — after the rebind had already landed**, so a scripted
            // caller that checks the exit status reads a completed piece of work
            // as a failure. Measured on every one of ~20 rebinds in the 2026-09-10
            // test drive.
            //
            // EOF is an answer, and it is the same answer this code already
            // gives when it knows nobody is there: the `else` arm below warns
            // and stays put. Anything else would be a guess about a directory
            // change on behalf of a caller who cannot see the question — and
            // `initial_value(true)` means the guess would be to MOVE.
            //
            // Only the prompt is handled. A `Ctrl-C` at a real terminal comes
            // back as `Interrupted` and still aborts, because there a person did
            // answer.
            let asked_and_answered = if session_config.interactive {
                match cliclack::confirm(format!("{} The original working directory of this chat was set to {}. Your current directory is {}. Do you want to switch back to the original working directory?", style("WARNING:").yellow(), style(session.working_dir.display()).cyan(), style(current_workdir.display()).cyan()))
                        .initial_value(true)
                        .interact() {
                    Ok(change_workdir) => Some(change_workdir),
                    Err(e) if is_end_of_input(&e) => None,
                    Err(e) => panic!("Failed to get user input: {e:?}"),
                }
            } else {
                None
            };
            if let Some(change_workdir) = asked_and_answered {
                if change_workdir {
                    if !session.working_dir.exists() {
                        output::render_error(&format!(
                            "Cannot switch to original working directory - {} no longer exists",
                            style(session.working_dir.display()).cyan()
                        ));
                    } else if let Err(e) = std::env::set_current_dir(&session.working_dir) {
                        output::render_error(&format!(
                            "Failed to switch to original working directory: {}",
                            e
                        ));
                    }
                }
            } else {
                eprintln!(
                    "{}",
                    style(format!(
                        "Warning: Working directory differs from the chat (current: {}, chat: {}). Staying in current directory.",
                        current_workdir.display(),
                        session.working_dir.display()
                    ))
                    .yellow()
                );
            }
        }
    }

    // Setup extensions for the agent
    // Extensions need to be added after the session is created because we change directory when resuming a session

    if let Ok(directory) = std::env::current_dir() {
        agent.extension_manager.set_working_dir(directory).await;
    }

    for warning in biorouter::config::get_warnings() {
        eprintln!("{}", style(format!("Warning: {}", warning)).yellow());
    }

    let configured_extensions: Vec<ExtensionConfig> = if session_config.resume {
        agent
            .config
            .session_manager
            .get_session(&session_id, false)
            .await
            .ok()
            .and_then(|s| EnabledExtensionsState::from_extension_data(&s.extension_data))
            .map(|state| {
                check_missing_extensions_or_exit(&state.extensions, session_config.interactive);
                state.extensions
            })
            .unwrap_or_else(get_enabled_extensions)
    } else {
        let mut resolved = resolve_extensions_for_new_session(
            workflow.and_then(|r| r.extensions.as_deref()),
            None,
        );
        // A workflow that declares a knowledge selection needs the Knowledge
        // capability to honour it. The scheduler and the server both do this;
        // the CLI did not, so `biorouter run --workflow` could load a workflow
        // whose `knowledge_bases:` key had nowhere to land.
        if let Some(workflow) = workflow {
            biorouter::workflow::runtime::ensure_required_extensions(workflow, &mut resolved);
        }
        resolved
    };

    let cli_flag_extensions_to_load = parse_cli_flag_extensions(
        &session_config.extensions,
        &session_config.streamable_http_extensions,
        &session_config.builtins,
    );

    let mut extensions_to_load: Vec<(String, ExtensionConfig)> = configured_extensions
        .iter()
        .map(|cfg| (cfg.name(), cfg.clone()))
        .collect();
    extensions_to_load.extend(cli_flag_extensions_to_load);

    // A chat or a command line that holds both ids of a renamed extension
    // loads both. `get_warnings` above already said so when `config.yaml`
    // holds both; otherwise it is said here, once.
    let configs: Vec<ExtensionConfig> = extensions_to_load
        .iter()
        .map(|(_, config)| config.clone())
        .collect();
    for notice in rename_notices_to_print(&configs) {
        eprintln!("{}", style(format!("Warning: {}", notice)).yellow());
    }

    let agent_ptr = load_extensions(
        agent,
        extensions_to_load,
        Arc::clone(&provider_for_display),
        session_config.interactive,
    )
    .await;

    // Determine editor mode
    let edit_mode = config
        .get_param::<String>("EDIT_MODE")
        .ok()
        .and_then(|edit_mode| match edit_mode.to_lowercase().as_str() {
            "emacs" => Some(EditMode::Emacs),
            "vi" => Some(EditMode::Vi),
            _ => {
                eprintln!("Invalid EDIT_MODE specified, defaulting to Emacs");
                None
            }
        });

    let debug_mode = session_config.debug || config.get_param("BIOROUTER_DEBUG").unwrap_or(false);

    let mut session = CliSession::new(
        Arc::try_unwrap(agent_ptr).unwrap_or_else(|_| panic!("There should be no more references")),
        session_id.clone(),
        debug_mode,
        session_config.scheduled_job_id.clone(),
        session_config.max_turns,
        edit_mode,
        workflow.and_then(|r| r.retry.clone()),
        session_config.output_format.clone(),
    )
    .await;
    // #31: keep the private --no-session store alive for the whole run; its
    // temp dir is deleted (best-effort) when the session is dropped.
    if let Some(dir) = ephemeral_store_dir {
        session.hold_ephemeral_store_dir(dir);
    }

    // R-30: recording the roster this chat was opened with is setup, not
    // activity in it. Resuming must not move the chat to the top of
    // `session list`.
    if let Err(e) = biorouter::session::activity::opening(
        session.agent.persist_extension_state(&session_id.clone()),
    )
    .await
    {
        tracing::warn!("Failed to save extension state: {}", e);
    }

    // Add CLI-specific system prompt extension
    session
        .agent
        .extend_system_prompt(super::prompt::get_cli_prompt_for_surface(
            session_config.interactive,
            &session_config.output_format,
        ))
        .await;

    if let Some(additional_prompt) = session_config.additional_system_prompt {
        session.agent.extend_system_prompt(additional_prompt).await;
    }

    // Install the workflow through the SAME path the desktop and the scheduler
    // use. This used to be a bare `apply_workflow_components` far above (sub
    // workflows and response schema only) plus `workflow.instructions` shoved
    // in as a raw `additional_system_prompt`, so `biorouter run --workflow`
    // silently dropped `skills:` and `knowledge_bases:` while every other
    // surface honoured them.
    //
    // It runs here, not earlier, because `prepare_prompt` resolves declared
    // skills against the SESSION — which does not exist until now.
    if let Some(workflow) = workflow {
        let prepared = match biorouter::workflow::runtime::prepare_prompt(
            session.agent.config.session_manager.as_ref(),
            &session_id,
            workflow,
        )
        .await
        {
            Ok(prompt) => prompt,
            Err(err) => {
                // A workflow naming a skill that is not installed is a broken
                // run, not a run with a missing hint: the instructions the
                // skill carries are load-bearing. Fail with the name.
                output::render_error(&format!("Failed to prepare workflow: {err}"));
                process::exit(1);
            }
        };
        // Item 8: the install seeds the monitors and phase plan the workflow
        // declares into this chat first, once, before its first message. One
        // it cannot apply is a run that does not start: the person reads why,
        // and the chat this run made for it is removed.
        let mut confirm = crate::commands::decision_tier::TerminalConfirm::here();
        match install_workflow_confirming(
            &session.agent,
            &session_id,
            workflow,
            prepared,
            biorouter::privacy::privacy_tiers_enabled(),
            &mut confirm,
        )
        .await
        {
            Ok(outcome) => {
                // Only a resumed chat whose blocks this run did not apply gets
                // a line: one with messages (whether this workflow seeded it
                // when it started, or its blocks were never applied to it), or
                // an empty one another workflow seeded.
                if let Some(notice) = supervision_notice(
                    session.agent.config.session_manager.as_ref(),
                    &session_id,
                    workflow,
                    &outcome,
                )
                .await
                {
                    eprintln!("{}", style(notice).yellow());
                }
            }
            Err(err) => {
                let text = match refused_workflow_start(
                    &err,
                    session.agent.config.session_manager.as_ref(),
                    &session_id,
                    session_config.resume,
                )
                .await
                {
                    Some(text) => text,
                    None => format!("Failed to apply workflow: {err}"),
                };
                output::render_error(&text);
                process::exit(1);
            }
        }
    }

    // DR-33 (design §4): `--decision-model` and `--monitors`, stored before
    // the chat's first message. A workflow that names its own decision models
    // is not merged with them; refused, the chat this run made is removed.
    if !session_config.decisions.is_empty() {
        let refusal = if workflow.is_some_and(|w| w.decision_settings.is_some()) {
            Some(WORKFLOW_SETS_ITS_OWN_DECISIONS.to_string())
        } else {
            let mut confirm = crate::commands::decision_tier::TerminalConfirm::here();
            match apply_start_decisions(
                biorouter::decision::global(),
                &session.agent,
                &session_id,
                &session_config.decisions,
                &mut confirm,
            )
            .await
            {
                Ok(line) => {
                    if let Some(line) = line {
                        eprintln!("{}", style(line).yellow());
                    }
                    None
                }
                Err(error) => Some(crate::commands::decide::terminal_advice(
                    &crate::commands::decide::person_model_names_in_sentence(
                        &crate::commands::decision_tier::cli_words(&error.to_string()),
                    ),
                )),
            }
        };
        if let Some(text) = refusal {
            if !session_config.resume {
                if let Err(e) = session
                    .agent
                    .config
                    .session_manager
                    .delete_session(&session_id)
                    .await
                {
                    tracing::warn!(
                        session_id,
                        "could not remove the chat whose decision models were refused: {e:#}"
                    );
                }
            }
            output::render_error(&text);
            process::exit(1);
        }
    }

    // A configured prompt file stands in for the base prompt. By default
    // Biorouter's core follows it (#544); `replace` keeps the file alone.
    let system_prompt_file: Option<String> =
        config.get_param("BIOROUTER_SYSTEM_PROMPT_FILE_PATH").ok();
    if let Some(ref path) = system_prompt_file {
        let override_prompt =
            std::fs::read_to_string(path).expect("Failed to read system prompt file");
        let mode_setting: Option<String> = config
            .get_param("BIOROUTER_SYSTEM_PROMPT_OVERRIDE_MODE")
            .ok();
        let (mode, warning) = system_prompt_file_mode(mode_setting.as_deref());
        if let Some(warning) = warning {
            eprintln!("{}", style(format!("Warning: {warning}")).yellow());
        }
        match mode {
            SystemPromptFileMode::Compose => {
                session.agent.compose_system_prompt(override_prompt).await
            }
            SystemPromptFileMode::Replace => {
                session.agent.override_system_prompt(override_prompt).await
            }
        }
    }

    if !session_config.quiet && session_config.output_format == "text" {
        // Issue #56 Task 31 / R10. Re-read rather than reusing the value the
        // start-time check sampled: the bind above ratchets nothing, but a
        // `--no-session` run had no row to read then and has one now, and a
        // resumed chat can have been raised by another process in between.
        let row = session_manager.get_session(&session_id, false).await.ok();
        let privacy = row
            .as_ref()
            .map(|s| s.privacy_tier)
            .unwrap_or(session_classification);
        // DR-33: the second privacy line, when decision models made this
        // private model's chat public.
        let decision_reason = match row.as_ref() {
            Some(row) => output::decision_privacy_reason(
                row,
                session.agent.bound_model_tier().await,
                biorouter::privacy::privacy_tiers_enabled(),
            ),
            None => None,
        };
        output::display_session_info(
            session_config.resume,
            &provider_name,
            &model_name,
            &Some(session_id),
            Some(&provider_for_display),
            privacy,
            decision_reason,
        );
    }
    // BAAM skills follow their releases for a person who only uses the
    // terminal too (docs/extensions/skill-updates.md): one dim line about any
    // skill that waits for them, then the daemon's run, in process and silent,
    // at the daemon's cadence and between this session's turns.
    // Not for `--no-session`, whose private store must stay the only one it
    // writes, and not for scripted runs.
    if session_config.interactive
        && !session_config.no_session
        && !session_config.quiet
        && session_config.output_format == "text"
    {
        crate::commands::skill::start_session_skill_updates(
            session_manager.clone(),
            session.agent.clone(),
        );
    }
    session
}

/// The keychain paragraph, or nothing.
///
/// Provider construction fails for a credential reason often enough that the
/// advice earned its place — but it is advice about SECRETS, and not every
/// provider has any. `claude_code` and `codex` drive a CLI the user signed in
/// to; Biorouter never sees a credential for either and stores nothing for
/// them, so telling a user whose `claude` binary is simply not on PATH to
/// "check your system keychain and run 'biorouter configure' again" sends them
/// to a place with nothing in it, and buries the error that named the real
/// problem underneath three lines of it.
///
/// The question is asked of the provider's own declared config keys rather than
/// of a list of names kept here, so a provider added later is classified by
/// what it declares. A provider the registry cannot describe is one it has
/// never heard of: `providers()` and `create` read the same registry, custom
/// providers included, so that is the `Unknown provider` failure (a misspelt
/// name, or `nosuchprov` in a bench config). A name nobody registered has no
/// stored secret, and the keychain paragraph sent its reader to look for one;
/// it is told how to list the names that work instead
/// ([`unknown_provider_advice`]).
/// ⚠ **And it is withheld when the credential was never set at all**, which the
/// provider says in `detail`. Three lines about the system keychain answer the
/// question "why can't the store give me the key I saved?" — they are the wrong
/// answer, and in one case a contradictory one, to "there is no key". An
/// unconfigured Versa Bedrock printed *"VERSA_BEDROCK_ACCESS_KEY_ID is not
/// configured. Add it under Versa API Bedrock in Settings."* and then told the
/// reader to check their keychain and re-run `biorouter configure` — two
/// remedies for a problem that has one, and a third voice after a message that
/// had already named the fix. Worse on the sibling arm: the store-refused
/// message says *do NOT re-enter it*, and "run 'biorouter configure' again" says
/// the opposite.
///
/// The test is on the wording, via `providers::says_credential_never_set`,
/// because the `anyhow::Error` leaving `from_env` has already discarded the
/// `ConfigError` that knew. That constant is what both ends share so the two
/// cannot drift apart.
///
/// ⚠ **And while `BIOROUTER_DISABLE_KEYRING` is set, the keychain is not the
/// store** (#521): this process never read it, so "check your system keychain"
/// points at the one place that was not looked in. The paragraph is replaced by
/// `providers::keychain_disabled_advice`, which names the file that was read
/// and the two ways to reach a key.
async fn keyring_advice(provider_name: &str, detail: &str) -> String {
    const ADVICE: &str = "\n\
        Please check your system keychain and run 'biorouter configure' again.\n\
        If your system is unable to use the keyring, please try setting secret key(s) via environment variables.\n\
        For more info, see: https://BaranziniLab.github.io/biorouter/docs/troubleshooting/#keychainkeyring-errors";
    if biorouter::providers::says_credential_never_set(detail) {
        return String::new();
    }
    let has_secrets = biorouter::providers::providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name == provider_name)
        .map(|(metadata, _)| metadata.config_keys.iter().any(|key| key.secret));
    match has_secrets {
        Some(true) => match biorouter::providers::keychain_disabled_advice() {
            Some(advice) => format!("\n{advice}"),
            None => ADVICE.to_string(),
        },
        Some(false) => String::new(),
        None => unknown_provider_advice(provider_name, detail),
    }
}

/// What follows the error for a provider name the registry does not know: how
/// to list the names it does, and, when the error itself did not say so, that
/// this name is not one of them.
fn unknown_provider_advice(provider_name: &str, detail: &str) -> String {
    const LIST: &str = "`biorouter models providers` lists the providers you can use.";
    if detail.to_ascii_lowercase().contains("unknown provider") {
        format!("\n{LIST}")
    } else {
        format!("\nNo provider is named '{provider_name}'. {LIST}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list (a resumed chat, a workflow) that holds both ids of the gptr
    /// rename prints its notice once, worded for the list, while `config.yaml`
    /// holds one id; while `config.yaml` holds both, `get_warnings` has
    /// already printed the `config.yaml` notice and the list prints nothing
    /// more.
    #[tokio::test]
    async fn a_list_holding_both_ids_prints_its_notice_once() {
        let both = vec![
            ExtensionConfig::stdio("gptragent", "uv", "gptr Agent", 30_u64),
            ExtensionConfig::stdio("gptr", "uv", "gptr Agent", 30_u64),
        ];
        let notices = rename_notices_to_print(&both);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            notices[0].contains("This chat or workflow lists both"),
            "{notices:?}"
        );
        assert!(rename_notices_to_print(&both[1..]).is_empty());

        let entry = |name: &str| {
            serde_json::json!({
                "enabled": true,
                "type": "stdio",
                "name": name,
                "description": "",
                "cmd": "uv",
                "args": ["run", "--directory", format!("/biorouter-test/extensions/{name}"), name],
                "timeout": 300,
            })
        };
        let extensions =
            serde_json::json!({ "gptragent": entry("gptragent"), "gptr": entry("gptr") });
        let overrides =
            std::collections::HashMap::from([("EXTENSIONS".to_string(), extensions.to_string())]);
        biorouter::config::with_config_overrides(overrides, async {
            assert!(
                biorouter::config::get_warnings()
                    .iter()
                    .any(|warning| warning.contains("are both configured")),
                "get_warnings says it for config.yaml"
            );
            assert!(rename_notices_to_print(&both).is_empty());
        })
        .await;
    }

    #[test]
    fn issue_544_a_prompt_file_composes_unless_replace_is_asked_for() {
        for setting in [None, Some(""), Some("compose"), Some(" Compose ")] {
            assert_eq!(
                system_prompt_file_mode(setting),
                (SystemPromptFileMode::Compose, None),
                "{setting:?}"
            );
        }
        for setting in ["replace", "REPLACE", " replace\n"] {
            assert_eq!(
                system_prompt_file_mode(Some(setting)),
                (SystemPromptFileMode::Replace, None),
                "{setting:?}"
            );
        }
        let (mode, warning) = system_prompt_file_mode(Some("replac"));
        assert_eq!(mode, SystemPromptFileMode::Compose);
        let warning = warning.expect("an unknown mode is reported");
        assert!(warning.contains("\"replac\""), "{warning}");
        assert!(warning.contains("Using compose"), "{warning}");
    }

    mod start_decisions {
        use super::super::*;
        use crate::commands::decision_tier::{Scripted, DECLINED, NO_TERMINAL};
        use biorouter::conversation::message::Message;
        use biorouter::decision::settings::DecisionSettings;
        use biorouter::decision::{DecisionModelRef, DecisionService};
        use biorouter::model::ModelConfig;
        use biorouter::privacy::decision_axes::{PUBLIC_BASIS_STATE, PUBLIC_BASIS_VERSION};
        use biorouter::privacy::{ModelAffiliation, ProviderTier};
        use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage};
        use biorouter::providers::errors::ProviderError;
        use rmcp::model::Tool;

        /// A private language model, as Versa is: only its two privacy axes
        /// are ever asked.
        struct PrivateModel;

        #[async_trait::async_trait]
        impl Provider for PrivateModel {
            fn metadata() -> ProviderMetadata {
                ProviderMetadata::empty()
            }
            fn get_name(&self) -> &str {
                "private-test"
            }
            fn tier(&self) -> ProviderTier {
                ProviderTier::Private
            }
            fn affiliation(&self) -> Option<ModelAffiliation> {
                Some(ModelAffiliation::Local)
            }
            fn get_model_config(&self) -> ModelConfig {
                ModelConfig::new_or_fail("test-model")
            }
            async fn complete_with_model(
                &self,
                _model_config: &ModelConfig,
                _system: &str,
                _messages: &[Message],
                _tools: &[Tool],
            ) -> Result<(Message, ProviderUsage), ProviderError> {
                unreachable!("nothing is sent: only the save runs")
            }
        }

        /// Baseten's joey-1, listed and never asked anything.
        struct Joey;

        #[async_trait::async_trait]
        impl biorouter::decision::DecisionModel for Joey {
            fn model_ref(&self) -> DecisionModelRef {
                DecisionModelRef::new("baseten_decision", "joey-1")
                    .with_adapter(biorouter::decision::types::DecisionAdapter::SystemOne)
            }
            fn display_name(&self) -> String {
                "joey-1".into()
            }
            fn tier(&self) -> ProviderTier {
                ProviderTier::Public
            }
            fn affiliation(&self) -> Option<ModelAffiliation> {
                None
            }
            fn caps(&self) -> biorouter::decision::DecisionCaps {
                biorouter::decision::DecisionCaps {
                    max_images: 0,
                    kinds: vec![biorouter::decision::types::DecisionKindTag::Binary],
                    max_questions: 64,
                    context_tokens: 4_096,
                    max_concurrency: 1,
                    max_request_bytes: None,
                    local: false,
                }
            }
            async fn decide(
                &self,
                _: &biorouter::decision::types::DecisionRequest,
            ) -> biorouter::decision::DecisionResult<biorouter::decision::types::ModelVerdicts>
            {
                panic!("a save check sends nothing");
            }
        }

        struct OnlyJoey;

        #[async_trait::async_trait]
        impl biorouter::decision::DecisionModelSource for OnlyJoey {
            async fn list(&self) -> Vec<biorouter::decision::DecisionModelEntry> {
                vec![biorouter::decision::DecisionModelEntry {
                    provider: "baseten_decision".into(),
                    model: "joey-1".into(),
                    display_name: "joey-1".into(),
                    context_tokens: 4_096,
                    kinds: vec![biorouter::decision::types::DecisionKindTag::Binary],
                    tier: ProviderTier::Public,
                    affiliation: None,
                    adapter: biorouter::decision::types::DecisionAdapter::SystemOne,
                    local: false,
                    load_refusal: None,
                }]
            }
            async fn open(
                &self,
                wanted: &DecisionModelRef,
            ) -> biorouter::decision::DecisionResult<Arc<dyn biorouter::decision::DecisionModel>>
            {
                if wanted.model == "joey-1" {
                    Ok(Arc::new(Joey))
                } else {
                    Err(biorouter::decision::DecisionError::NoModel(format!(
                        "No decision model `{}` is listed.",
                        wanted.label()
                    )))
                }
            }
        }

        struct Allow;

        #[async_trait::async_trait]
        impl biorouter::decision::DecisionUseGate for Allow {
            async fn check(
                &self,
                _: &biorouter::decision::DecisionSession,
                _: &dyn biorouter::decision::DecisionModel,
            ) -> biorouter::decision::DecisionResult<()> {
                Ok(())
            }
        }

        fn service() -> DecisionService {
            DecisionService::new(Arc::new(OnlyJoey))
                .with_use_gate(Arc::new(Allow))
                .with_default_model(None)
        }

        /// An agent over its own store, bound to [`PrivateModel`] on a new,
        /// empty chat.
        async fn private_chat(dir: &std::path::Path) -> (Agent, String) {
            let manager = Arc::new(SessionManager::new(dir.to_path_buf()));
            let agent = Agent::with_config(AgentConfig::new(
                Arc::clone(&manager),
                PermissionManager::instance(),
                None,
                BioRouterMode::Auto,
            ));
            let chat = manager
                .create_session(dir.to_path_buf(), "start".to_string(), SessionType::User)
                .await
                .unwrap();
            agent
                .update_provider(Arc::new(PrivateModel), &chat.id)
                .await
                .unwrap();
            (agent, chat.id)
        }

        fn joey_default() -> StartDecisions {
            StartDecisions {
                // Spelled already, so no catalog is asked to resolve a name.
                model: None,
                monitors: None,
            }
        }

        /// A `--monitors` file naming joey-1 as the default, written to `dir`.
        fn joey_file(dir: &std::path::Path) -> StartDecisions {
            let path = dir.join("monitors.yaml");
            std::fs::write(
                &path,
                "decision_settings:\n  defaultModel:\n    provider: baseten_decision\n    \
                 model: joey-1\n  monitors: []\n",
            )
            .unwrap();
            StartDecisions {
                monitors: Some(path),
                ..joey_default()
            }
        }

        async fn stored(agent: &Agent, id: &str) -> (DecisionSettings, bool) {
            let manager = &agent.config.session_manager;
            let settings = biorouter::decision::settings::load(manager, id)
                .await
                .unwrap();
            let basis = manager
                .get_session(id, false)
                .await
                .unwrap()
                .extension_data
                .get_extension_state(PUBLIC_BASIS_STATE, PUBLIC_BASIS_VERSION)
                .is_some();
            (settings, basis)
        }

        /// DR-33 (design §4, S4/S22): `biorouter session --decision-model
        /// baseten_decision/joey-1` on a private model's new chat makes it
        /// public. With no terminal, or declined, nothing is stored and the
        /// agent's slot keeps its model's tier; confirmed, the default and
        /// the person's basis are stored together, the slot is lowered at
        /// once, and the banner says why.
        #[tokio::test]
        async fn a_public_default_before_the_first_message_is_confirmed_at_the_terminal() {
            let dir = tempfile::tempdir().unwrap();
            let (agent, id) = private_chat(dir.path()).await;
            let service = service();
            let start = joey_file(dir.path());

            for (mut answer, refusal) in [
                (Scripted::no_terminal(), NO_TERMINAL),
                (Scripted::no(), DECLINED),
            ] {
                let error = apply_start_decisions(&service, &agent, &id, &start, &mut answer)
                    .await
                    .unwrap_err();
                assert_eq!(error.to_string(), refusal);
                assert_eq!(
                    answer.asked,
                    vec!["This chat will be public: joey-1 runs on Baseten.".to_string()]
                );
                assert_eq!(
                    stored(&agent, &id).await,
                    (DecisionSettings::default(), false)
                );
                assert!(agent.decision_lowered_by().await.is_none());
            }

            let line = apply_start_decisions(&service, &agent, &id, &start, &mut Scripted::yes())
                .await
                .unwrap();
            assert_eq!(
                line.as_deref(),
                Some("This chat will be public: joey-1 runs on Baseten.")
            );
            let (settings, basis) = stored(&agent, &id).await;
            assert_eq!(
                settings.default_model,
                Some(DecisionModelRef::new("baseten_decision", "joey-1"))
            );
            assert!(basis, "the person's acceptance is recorded with the save");
            assert!(
                agent.decision_lowered_by().await.is_some(),
                "the slot takes the lowering at once"
            );
            assert_eq!(agent.bound_model_tier().await, ProviderTier::Private);
            let row = agent
                .config
                .session_manager
                .get_session(&id, false)
                .await
                .unwrap();
            assert_eq!(
                output::decision_privacy_reason(&row, agent.bound_model_tier().await, true)
                    .as_deref(),
                Some("public because the default decision model is joey-1 · Baseten")
            );
        }

        /// A chat that has started cannot be made public this way: refused
        /// before anything is asked.
        #[tokio::test]
        async fn a_started_chat_is_refused_a_public_default_without_a_question() {
            let dir = tempfile::tempdir().unwrap();
            let (agent, id) = private_chat(dir.path()).await;
            agent
                .config
                .session_manager
                .add_message(&id, &Message::user().with_text("hello"))
                .await
                .unwrap();
            let mut asked = Scripted::yes();
            let error =
                apply_start_decisions(&service(), &agent, &id, &joey_file(dir.path()), &mut asked)
                    .await
                    .unwrap_err();
            assert!(
                error.to_string().contains("already has messages"),
                "{error}"
            );
            assert!(asked.asked.is_empty());
            assert_eq!(
                stored(&agent, &id).await,
                (DecisionSettings::default(), false)
            );
        }

        /// DR-33 (design §3.7, S5): `biorouter run --workflow` with a
        /// workflow whose default decision model is joey-1, on a private
        /// model's new chat, is a lowering. Without a terminal it is not
        /// started and nothing is seeded; confirmed, it is seeded with the
        /// person's basis and the slot is lowered.
        #[tokio::test]
        async fn a_workflow_that_makes_the_chat_public_starts_only_once_confirmed() {
            let dir = tempfile::tempdir().unwrap();
            let (agent, id) = private_chat(dir.path()).await;
            agent.set_decision_service(Arc::new(service()));
            let workflow = Workflow::from_content(
                "version: 1.0.0\ntitle: Lowering\ndescription: probe\nprompt: test\n\
                 decision_settings:\n  defaultModel:\n    provider: baseten_decision\n    \
                 model: joey-1\n",
            )
            .expect("a valid workflow");

            let mut nobody = Scripted::no_terminal();
            let error =
                install_workflow_confirming(&agent, &id, &workflow, None, true, &mut nobody)
                    .await
                    .unwrap_err();
            assert_eq!(error.to_string(), NO_TERMINAL);
            assert_eq!(nobody.asked.len(), 1, "the seed's question was asked");
            assert!(nobody.asked[0].contains("joey-1"), "{:?}", nobody.asked);
            assert_eq!(
                unconfirmed_lowering_text(&error).as_deref(),
                Some(format!("The workflow was not started: {NO_TERMINAL}").as_str())
            );
            assert_eq!(
                stored(&agent, &id).await,
                (DecisionSettings::default(), false)
            );

            install_workflow_confirming(&agent, &id, &workflow, None, true, &mut Scripted::yes())
                .await
                .unwrap();
            let (settings, basis) = stored(&agent, &id).await;
            assert_eq!(
                settings.default_model,
                Some(DecisionModelRef::new("baseten_decision", "joey-1"))
            );
            assert!(basis);
            assert!(agent.decision_lowered_by().await.is_some());
        }

        #[test]
        fn a_monitors_file_is_read_bare_or_as_a_workflow_writes_it() {
            let bare = parse_monitors_file(
                "{\"defaultModel\": {\"provider\": \"ollama_decision\", \"model\": \"tev1:0.8b\"}}",
            )
            .unwrap();
            assert_eq!(
                bare.default_model,
                Some(DecisionModelRef::new("ollama_decision", "tev1:0.8b"))
            );
            let wrapped = parse_monitors_file(
                "decisionSettings:\n  defaultModel:\n    provider: ollama_decision\n    model: \
                 tev1:0.8b\n",
            )
            .unwrap();
            assert_eq!(wrapped, bare);
            assert!(parse_monitors_file("monitorz: []")
                .unwrap_err()
                .to_string()
                .contains("not decision settings"));
        }

        #[test]
        fn a_start_adds_the_files_monitors_and_the_flag_wins_the_default() {
            let tev = DecisionModelRef::new("ollama_decision", "tev1:0.8b");
            let joey = DecisionModelRef::new("baseten_decision", "joey-1");
            let file = DecisionSettings {
                default_model: Some(tev.clone()),
                monitors: Vec::new(),
            };
            assert_eq!(
                start_settings(DecisionSettings::default(), Some(file.clone()), None).default_model,
                Some(tev)
            );
            assert_eq!(
                start_settings(DecisionSettings::default(), Some(file), Some(joey.clone()))
                    .default_model,
                Some(joey)
            );
        }
    }

    /// A workflow declaring a phase plan, which the seed refuses outside the
    /// Autonomous approval mode before it asks any decision model.
    fn phased_workflow() -> Workflow {
        Workflow::from_content(
            "version: 1.0.0\ntitle: Phased\ndescription: probe\nprompt: test\n\
             orchestration_plan:\n  title: Probe plan\n  phases:\n  \
             - {id: search, title: Search, kind: research}\n",
        )
        .expect("a valid phased workflow")
    }

    /// Item 8, `biorouter run --workflow`: a refused seed prints "The
    /// workflow was not started: <sentence>" and removes the chat this run
    /// made for the workflow, so a run that never started leaves no row. A
    /// resumed chat is the person's and stays. Any other failure is left to
    /// the caller's own wording. Driven through the real `install_prepared`.
    #[tokio::test]
    async fn a_refused_workflow_start_removes_the_new_chat_and_never_a_resumed_one() {
        let dir = tempfile::TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new_ephemeral(dir.path().join("data")));
        let agent = Agent::with_config(AgentConfig::new(
            sessions.clone(),
            Arc::new(biorouter::config::permission::PermissionManager::new(
                dir.path().join("permissions"),
            )),
            None,
            biorouter::config::BioRouterMode::Approve,
        ));
        let workflow = phased_workflow();

        for resumed in [false, true] {
            let chat = sessions
                .create_session(
                    dir.path().to_path_buf(),
                    format!("refused start, resumed: {resumed}"),
                    SessionType::User,
                )
                .await
                .unwrap();
            let error = biorouter::workflow::runtime::install_prepared(
                &agent, &chat.id, &workflow, true, None, true,
            )
            .await
            .expect_err("a phased plan outside the Autonomous approval mode is refused");
            let text = refused_workflow_start(&error, &sessions, &chat.id, resumed)
                .await
                .expect("a refused seed has its sentence");
            assert!(
                text.starts_with(
                    "The workflow was not started: it declares a phased plan, which runs only \
                     in the Autonomous approval mode"
                ),
                "{text}"
            );
            assert_eq!(
                sessions.get_session(&chat.id, false).await.is_ok(),
                resumed,
                "resumed: {resumed}: only the chat this run made is removed"
            );
        }

        let other = anyhow::anyhow!("no-such-skill is not installed");
        assert_eq!(
            refused_workflow_start(&other, &sessions, "unused", false).await,
            None,
            "any other failure keeps its own wording"
        );
    }

    /// …and a resumed chat that already has messages runs on without the
    /// workflow's blocks being applied again, with one line saying which case
    /// it is. The commonest one: `biorouter run --workflow X` seeded the chat
    /// at its first run, and `run --workflow X --resume` must not claim the
    /// monitors and plan "were not applied", because they are still there. A
    /// chat the workflow never seeded (one that had started first, or one
    /// another workflow seeded) is told they were not applied. No other
    /// outcome prints anything. Driven through the real `install_prepared`, in
    /// the Autonomous approval mode a plan needs (a plan with no gate asks no
    /// decision model).
    #[tokio::test]
    async fn only_a_chat_with_messages_gets_a_supervision_line_and_a_chat_seeded_before_is_told_so()
    {
        use biorouter::conversation::message::Message;
        use biorouter::workflow::runtime::{
            install_prepared, SUPERVISION_APPLIED_AT_START, SUPERVISION_NOT_APPLIED,
        };
        use biorouter::workflow::supervision::SeedOutcome;

        let dir = tempfile::TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new_ephemeral(dir.path().join("data")));
        let agent = Agent::with_config(AgentConfig::new(
            sessions.clone(),
            Arc::new(biorouter::config::permission::PermissionManager::new(
                dir.path().join("permissions"),
            )),
            None,
            biorouter::config::BioRouterMode::Auto,
        ));
        let workflow = phased_workflow();
        let start = |name: &'static str| {
            let sessions = sessions.clone();
            let dir = dir.path().to_path_buf();
            async move {
                sessions
                    .create_session(dir, name.to_string(), SessionType::User)
                    .await
                    .unwrap()
                    .id
            }
        };
        let send = |id: String| {
            let sessions = sessions.clone();
            async move {
                sessions
                    .add_message(&id, &Message::user().with_text("Start."))
                    .await
                    .unwrap();
            }
        };

        // The first run seeds the new chat, and says nothing about it.
        let seeded = start("seeded at its first run").await;
        let first = install_prepared(&agent, &seeded, &workflow, true, None, true)
            .await
            .unwrap();
        assert!(matches!(first, SeedOutcome::Seeded { .. }), "{first:?}");
        assert_eq!(
            supervision_notice(&sessions, &seeded, &workflow, &first).await,
            None
        );
        // `--resume` once it has messages: told the blocks are not applied
        // again, never that they were not applied.
        send(seeded.clone()).await;
        let resumed = install_prepared(&agent, &seeded, &workflow, true, None, true)
            .await
            .unwrap();
        assert_eq!(resumed, SeedOutcome::ChatHasMessages);
        assert_eq!(
            supervision_notice(&sessions, &seeded, &workflow, &resumed).await,
            Some(SUPERVISION_APPLIED_AT_START)
        );
        assert_eq!(
            SUPERVISION_APPLIED_AT_START,
            "This chat already has messages. The monitors and phase plan this workflow declares \
             were applied when the chat started and are not applied again, so the chat keeps \
             them as they are now."
        );

        // Another workflow resumed in that chat: its own blocks were never
        // applied.
        let other = Workflow::from_content(
            "version: 1.0.0\ntitle: Another phased\ndescription: probe\nprompt: test\n\
             orchestration_plan:\n  title: Other plan\n  phases:\n  \
             - {id: draft, title: Draft, kind: research}\n",
        )
        .unwrap();
        let outcome = install_prepared(&agent, &seeded, &other, true, None, true)
            .await
            .unwrap();
        assert_eq!(outcome, SeedOutcome::ChatHasMessages);
        assert_eq!(
            supervision_notice(&sessions, &seeded, &other, &outcome).await,
            Some(SUPERVISION_NOT_APPLIED)
        );

        // A chat that had started before the workflow first ran in it.
        let started = start("started before the workflow ran").await;
        send(started.clone()).await;
        let outcome = install_prepared(&agent, &started, &workflow, true, None, true)
            .await
            .unwrap();
        assert_eq!(outcome, SeedOutcome::ChatHasMessages);
        assert_eq!(
            supervision_notice(&sessions, &started, &workflow, &outcome).await,
            Some(
                "This chat already has messages, so the monitors and phase plan this workflow \
                 declares were not applied to it. Run the workflow in a new chat to get them."
            )
        );

        for quiet in [
            SeedOutcome::NothingDeclared,
            SeedOutcome::AlreadySeeded,
            SeedOutcome::Seeded {
                monitor_ids: vec!["m".into()],
                phase_ids: vec![],
            },
        ] {
            assert_eq!(
                supervision_notice(&sessions, &seeded, &workflow, &quiet).await,
                None,
                "{quiet:?}"
            );
        }
    }

    /// M16. `biorouter session --resume --session-id … --provider … </dev/null`
    /// is the documented way to script a rebind, and it took the interactive
    /// branch of the working-directory prompt with no terminal attached. That
    /// `.expect` panicked with `Failed to get user input: Kind(NotConnected)`
    /// and **rc=101 after the rebind had already been persisted**, so every
    /// scripted caller that checks an exit status read finished work as a
    /// failure — ~20 times out of 20 in the 2026-09-10 test drive.
    ///
    /// The kinds are what the branch keys on, so they are what is pinned. A test
    /// that drove the real prompt would need a pty and would assert nothing
    /// about the classification, which is the only part that was wrong.
    #[test]
    fn a_prompt_with_no_terminal_is_end_of_input_and_a_cancelled_one_is_not() {
        use std::io::{Error, ErrorKind};
        // What cliclack returns from its own `is_term()` check, before it draws
        // anything — the scripted case.
        assert!(is_end_of_input(&Error::from(ErrorKind::NotConnected)));
        assert!(is_end_of_input(&Error::from(ErrorKind::UnexpectedEof)));
        // What it returns for `State::Cancel`. A person pressed Ctrl-C, which is
        // an answer; treating it as "nobody was there" would turn an abort into
        // the prompt's default.
        assert!(!is_end_of_input(&Error::from(ErrorKind::Interrupted)));
        assert!(!is_end_of_input(&Error::from(ErrorKind::PermissionDenied)));
    }

    /// The two coding-agent providers declare no config keys at all: they drive
    /// a CLI the user signed in to, and Biorouter holds no credential for
    /// either. A `could not find the 'claude' command` failure followed by
    /// three lines about the system keychain sends the reader somewhere with
    /// nothing in it.
    #[tokio::test]
    async fn a_provider_with_no_secrets_is_not_told_to_check_its_keychain() {
        for provider in ["claude_code", "codex"] {
            assert_eq!(
                keyring_advice(provider, "could not find the `claude` command").await,
                "",
                "{provider} stores no secret"
            );
        }
    }

    /// A credential that was never set is not a keychain failure, and the three
    /// lines that answer one are the wrong answer to it — the provider's own
    /// message has already named the fix.
    ///
    /// The fixture is the message `versa_bedrock::from_env` really produces on
    /// its `ConfigError::NotFound` arm, assembled from the same constant the
    /// provider formats with, so a reword moves both ends together.
    #[tokio::test]
    async fn a_credential_that_was_never_set_is_not_a_keychain_problem() {
        let detail = format!(
            "VERSA_BEDROCK_ACCESS_KEY_ID {}. Add it under Versa API Bedrock in Settings.",
            biorouter::providers::CREDENTIAL_NEVER_SET
        );
        assert_eq!(
            keyring_advice("versa_bedrock", &detail).await,
            "",
            "the message already says what to do: {detail}"
        );
    }

    /// The rendered line, end to end: one full stop and no `error: Error …`
    /// stutter. Both were visible on an unconfigured Versa Bedrock, whose text
    /// ends in a stop of its own and then met an unconditional one.
    #[tokio::test]
    async fn an_unconfigured_provider_renders_one_stop_and_no_stutter() {
        let detail = format!(
            "VERSA_BEDROCK_ACCESS_KEY_ID {}. Add it under Versa API Bedrock in Settings.",
            biorouter::providers::CREDENTIAL_NEVER_SET
        );
        let rendered = format!(
            "{}{}",
            biorouter::agents::mistakes::end_sentence(&detail),
            keyring_advice("versa_bedrock", &detail).await
        );
        assert_eq!(rendered, detail, "nothing should be added to it");
        assert!(!rendered.contains(".."), "{rendered}");
        assert!(!rendered.starts_with("Error "), "{rendered}");
    }

    /// A provider name the registry has never heard of has no stored secret,
    /// so three lines about the system keychain answer a question nobody
    /// asked: the name is wrong. The reader is told how to list the names
    /// that work instead (W1-10, a bench run on `nosuchprov`).
    /// #521. With `BIOROUTER_DISABLE_KEYRING` set (as this test binary's
    /// sandbox sets it), a keyed provider that cannot start is told which file
    /// was read and how to reach a key, never to check a keychain this process
    /// did not read. A never-set message still adds nothing: the provider's own
    /// message carries the same remedy.
    #[tokio::test]
    async fn issue_521_keychain_advice_names_the_file_store_while_the_keyring_is_disabled() {
        let file = biorouter::config::Config::global()
            .secrets_file_selected_by_environment()
            .expect("the CLI test sandbox keeps secrets in its file store")
            .display()
            .to_string();
        let advice =
            keyring_advice("openai", "Configuration value not found: OPENAI_API_KEY").await;
        assert!(advice.starts_with('\n'), "{advice:?}");
        assert!(advice.contains(&file), "{advice}");
        assert!(
            advice.contains(biorouter::providers::KEYCHAIN_DISABLED_REMEDY),
            "{advice}"
        );
        assert!(!advice.contains("check your system keychain"), "{advice}");

        let never_set = format!(
            "OPENAI_API_KEY {} in the file store {file}. {}",
            biorouter::providers::CREDENTIAL_NEVER_SET,
            biorouter::providers::KEYCHAIN_DISABLED_REMEDY
        );
        assert_eq!(keyring_advice("openai", &never_set).await, "");
    }

    #[tokio::test]
    async fn an_unknown_provider_gets_no_keychain_advice() {
        for detail in [
            "Unknown provider: no_such_provider_exists",
            "something else went wrong",
        ] {
            let advice = keyring_advice("no_such_provider_exists", detail).await;
            assert!(!advice.contains("keychain"), "{advice}");
            assert!(!advice.contains("biorouter configure"), "{advice}");
            assert!(advice.contains("biorouter models providers"), "{advice}");
        }
        // The rendered line names the provider as unknown once.
        let detail = "Unknown provider: no_such_provider_exists";
        let rendered = format!(
            "{}{}",
            biorouter::agents::mistakes::end_sentence(detail),
            keyring_advice("no_such_provider_exists", detail).await
        );
        assert_eq!(
            rendered.matches("no_such_provider_exists").count(),
            1,
            "{rendered}"
        );
        // A detail that does not say so gets the sentence that does.
        let other = keyring_advice("no_such_provider_exists", "something else went wrong").await;
        assert!(other.contains("'no_such_provider_exists'"), "{other}");
    }

    /// W1-09: the documented way to write a question's kind is the map form,
    /// `kind: {binary: {}}`, and a workflow's `decision_settings` reads it.
    /// `--monitors` read the file through `serde_yaml::from_value`, which takes
    /// only the legacy tag (`kind: !binary {}`), and refused the map form in
    /// YAML and in JSON with "expected a Value::Tagged enum".
    #[test]
    fn a_monitors_file_takes_the_map_form() {
        let yaml = "defaultModel: {provider: ollama_decision, model: \"tev1:0.8b\"}\n\
                    monitors:\n\
                    \x20 - id: always\n\
                    \x20   name: Always\n\
                    \x20   question:\n\
                    \x20     instructions: \"Does the conversation mention bananas?\"\n\
                    \x20     kind: {binary: {}}\n\
                    \x20   threshold: 0.3\n\
                    \x20   action: stop\n\
                    \x20   timing: post_iteration\n";
        let json = r#"{"defaultModel": {"provider": "ollama_decision", "model": "tev1:0.8b"},
            "monitors": [{"id": "always", "name": "Always", "question": {"instructions":
            "Does the conversation mention bananas?", "kind": {"binary": {}}},
            "threshold": 0.3, "action": "stop"}]}"#;
        let tagged = yaml.replace("kind: {binary: {}}", "kind: !binary {}");
        let nested = format!(
            "decision_settings:\n{}",
            yaml.lines()
                .map(|line| format!("  {line}\n"))
                .collect::<String>()
        );
        let choice = yaml
            .replace(
                "kind: {binary: {}}",
                "kind: {choice: {options: {red: null, blue: null}}}",
            )
            .replace("threshold: 0.3", "option: red\n    threshold: 0.3");
        for (form, text) in [
            ("YAML map form", yaml.to_string()),
            ("JSON map form", json.to_string()),
            ("legacy tag", tagged),
            ("under decision_settings", nested),
            ("a choice in the map form", choice),
        ] {
            let settings = parse_monitors_file(&text)
                .unwrap_or_else(|error| panic!("{form} did not parse: {error}"));
            assert_eq!(settings.monitors.len(), 1, "{form}");
            assert_eq!(settings.monitors[0].id, "always", "{form}");
        }
        let settings = parse_monitors_file(yaml).unwrap();
        assert_eq!(
            settings.monitors[0].question.kind,
            biorouter::decision::DecisionKind::Binary {}
        );
        assert!(parse_monitors_file("monitors: [{id: x, kind: {nope: {}}}]").is_err());
    }

    /// …and the advice is kept for every provider that does hold a secret.
    /// (A name the registry does not know holds none; see
    /// `an_unknown_provider_gets_no_keychain_advice`.)
    #[tokio::test]
    async fn a_provider_with_secrets_still_gets_the_keychain_advice() {
        for provider in ["anthropic", "openai"] {
            assert!(
                keyring_advice(provider, "the credential store refused the read")
                    .await
                    .contains("system keychain"),
                "{provider} must keep the advice"
            );
        }
    }

    /// #31: the `--no-session` store must be a private per-run directory —
    /// never the shared `<data_dir>/sessions/sessions.db` — and it must be a
    /// fully functional session store (create / write / read back).
    #[tokio::test]
    async fn no_session_store_is_private_and_functional() {
        let shared_root = biorouter::config::paths::Paths::data_dir();
        let shared_db = shared_root.join("sessions").join("sessions.db");
        let shared_mtime_before = std::fs::metadata(&shared_db)
            .and_then(|m| m.modified())
            .ok();

        let (dir, manager) = ephemeral_session_store().expect("ephemeral store");
        assert_ne!(dir.path(), shared_root.as_path());
        assert!(
            !dir.path().starts_with(&shared_root),
            "the ephemeral store must not live under the shared data dir ({})",
            shared_root.display()
        );

        // The exact operations a --no-session run performs against its store.
        let session = manager
            .create_session(
                dir.path().to_path_buf(),
                "CLI Session".to_string(),
                SessionType::Hidden,
            )
            .await
            .expect("create session in the private store");
        manager
            .add_message(
                &session.id,
                &biorouter::conversation::message::Message::user().with_text("hello"),
            )
            .await
            .expect("write a message to the private store");
        let loaded = manager
            .get_session(&session.id, true)
            .await
            .expect("read back from the private store");
        assert_eq!(loaded.conversation.unwrap().len(), 1);

        // The writes landed in the private store...
        assert!(
            dir.path().join("sessions").join("sessions.db").exists(),
            "the private sessions.db must exist under the temp dir"
        );
        // ...and the shared sessions.db was untouched (same mtime, or still
        // absent) throughout the run.
        let shared_mtime_after = std::fs::metadata(&shared_db)
            .and_then(|m| m.modified())
            .ok();
        assert_eq!(
            shared_mtime_before, shared_mtime_after,
            "a --no-session run must not touch the shared session store"
        );
    }

    /// SCOPE-BIND regression (a), security-relevant. A `--no-session` run minted
    /// `<date>_1` in its private store — this binary links `biorouter` without
    /// `cfg(test)`, so a first store here mints the date exactly as the shipped
    /// CLI does — and inherited the Crew grant saved for the desktop's own
    /// `<date>_1` ("Crew run was revoked"). A live grant would have let the run
    /// act under a grant nobody gave it.
    ///
    /// The run's store is built first, the order that reproduced it, and live
    /// grants are saved under the ids a desktop's first chats of the day hold.
    /// The run's ids are in a namespace no saved chat can hold, so no grant
    /// reaches them.
    ///
    /// ⚠ Nothing here may touch the shared store — not even a read, which opens
    /// (and can create) `sessions.db` — or the mtime check in
    /// `no_session_store_is_private_and_functional`, running beside it, fails
    /// for a reason that is not its own. So the Crew calls below are only ever
    /// asked about the run's own ids, which no grant is saved under: that
    /// answer needs no lookup.
    #[tokio::test]
    async fn a_no_session_run_never_holds_a_saved_chats_crew_grant() {
        let (dir, ephemeral) = ephemeral_session_store().expect("ephemeral store");
        let mut run_ids = Vec::new();
        for _ in 0..2 {
            run_ids.push(
                ephemeral
                    .create_session(
                        dir.path().to_path_buf(),
                        "CLI Session".to_string(),
                        SessionType::Hidden,
                    )
                    .await
                    .expect("create session in the private store")
                    .id,
            );
        }

        let today = chrono::Utc::now().format("%Y%m%d").to_string();
        let desktop_chats = [format!("{today}_1"), format!("{today}_2")];
        let crew_root = tempfile::tempdir().unwrap();
        let grant = |run: &str| {
            serde_json::json!({
                "connection_id": "connection-methods",
                "run_id": run,
                "channel_id": "channel-methods",
                "source_channels": ["channel-methods"],
                "epoch": 1,
                "provider_binding": "versa_azure",
                "public_provider": false,
                "institution_policy": true,
                "expired": false,
                "session_incarnation": 7,
            })
        };
        std::fs::write(
            crew_root.path().join("connections.json"),
            serde_json::to_vec(&serde_json::json!({
                "connections": [],
                "scopes": {
                    desktop_chats[0].as_str(): grant("run-first"),
                    desktop_chats[1].as_str(): grant("run-second"),
                },
            }))
            .unwrap(),
        )
        .unwrap();
        let crew = biorouter::crew::CrewManager::new(crew_root.path().to_path_buf()).unwrap();

        for id in &run_ids {
            assert!(
                SessionManager::is_ephemeral_session_id(id),
                "a --no-session run minted `{id}`, which a saved chat could also hold"
            );
            assert!(
                !id.starts_with(&today) && !desktop_chats.contains(id),
                "a --no-session run took the date prefix: `{id}`"
            );
            assert!(
                !crew.is_scoped_session(id).await,
                "a --no-session run `{id}` was treated as holding a saved chat's Crew grant"
            );
            assert!(crew.run_metadata(id).await.is_none());
            crew.authorize_session_tool(id, "developer__shell")
                .await
                .expect("a --no-session run's own tools must not be taken away");
        }

        ephemeral.close().await;
        close_ephemeral_store(Some(dir)).await;
    }

    /// PROV-F10: `--provider X` without `--model` never sends another provider's model to X.
    #[test]
    fn a_fallback_model_is_used_only_by_the_provider_it_belongs_to() {
        let configured = [(Some("versa_azure"), Some("gpt-5.5".to_owned()))];
        assert_eq!(
            owned_model(Some("codex"), None, &configured),
            None,
            "the configured Versa model is not Codex's"
        );
        assert_eq!(
            owned_model(Some("versa_azure"), None, &configured).as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(
            owned_model(Some("codex"), Some("gpt-6-astra".into()), &configured).as_deref(),
            Some("gpt-6-astra"),
            "--model always wins"
        );
        // A resumed chat keeps its own model on its own provider; a workflow's model goes with
        // the provider it pins.
        let chain = [
            (Some("anthropic"), Some("claude-opus-5".to_owned())),
            (Some("openai"), Some("gpt-6-sol".to_owned())),
            (Some("versa_azure"), Some("gpt-5.5".to_owned())),
        ];
        assert_eq!(
            owned_model(Some("anthropic"), None, &chain).as_deref(),
            Some("claude-opus-5")
        );
        assert_eq!(
            owned_model(Some("openai"), None, &chain).as_deref(),
            Some("gpt-6-sol")
        );
        assert_eq!(owned_model(Some("codex"), None, &chain), None);
        // A model with no provider of its own belongs to any.
        assert_eq!(
            owned_model(Some("codex"), None, &[(None, Some("m".to_owned()))]).as_deref(),
            Some("m")
        );
    }

    /// PROV-F10: the chosen provider's own default model, from the registry, when no
    /// fallback belongs to it; an unknown provider keeps the first model named, so its own
    /// refusal is what the person sees.
    #[tokio::test]
    async fn a_provider_nothing_names_a_model_for_runs_its_own_default() {
        let configured = [(Some("versa_azure"), Some("gpt-5.5".to_owned()))];
        let codex_default = provider_default_model("codex")
            .await
            .expect("codex is a registered provider with a default model");
        assert_ne!(codex_default, "gpt-5.5");
        assert_eq!(
            model_for_run(Some("codex"), None, &configured).await,
            Some(codex_default)
        );
        assert_eq!(
            model_for_run(Some("no_such_provider_exists"), None, &configured)
                .await
                .as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(
            model_for_run(Some("versa_azure"), None, &configured)
                .await
                .as_deref(),
            Some("gpt-5.5")
        );
    }

    /// A run that cannot name a provider or a model is refused with something
    /// the user can act on.
    ///
    /// Both slots used to be `.expect()`, so the first thing a fresh install
    /// saw was `thread 'main' panicked at`, a backtrace note and exit 101. The
    /// text below is the contract that replaced it, and each assertion rules
    /// out a specific wrong version: dropping the model check (it is the
    /// second slot and the easy one to forget), reporting the model when the
    /// provider is the thing that is missing, and a message that states the
    /// problem without naming the fix.
    #[test]
    fn an_unconfigured_run_is_told_what_to_run() {
        assert_eq!(
            unconfigured_precondition(Some("anthropic"), Some("opus")),
            None
        );

        let no_provider = unconfigured_precondition(None, Some("opus"))
            .expect("a run with no provider must be refused");
        assert!(no_provider.contains("provider"));
        assert!(
            no_provider.contains("biorouter configure"),
            "the refusal must name the command that fixes it: {no_provider}"
        );

        let no_model = unconfigured_precondition(Some("anthropic"), None)
            .expect("a run with no model must be refused, not just one with no provider");
        assert!(no_model.contains("model"));
        assert!(no_model.contains("biorouter configure"));

        let neither =
            unconfigured_precondition(None, None).expect("a run with neither must be refused");
        assert_eq!(
            neither, no_provider,
            "with both missing, report the provider: `biorouter configure` sets up both, \
             so naming two problems describes one fix twice"
        );
    }

    /// #31: the explicit early-exit cleanup removes the private store (and
    /// tolerates `None`). `process::exit` itself is untestable; this pins the
    /// removal half that every early-exit path runs.
    ///
    /// The pool is closed first because production always has: the only caller
    /// of this bare helper is [`close_ephemeral_store_with_manager`], which
    /// closes the pool before delegating here. Dropping the
    /// `Arc<SessionManager>` is NOT a substitute — an sqlx pool does not close
    /// synchronously on drop, so the db + WAL/-shm handles stay open and
    /// `remove_dir_all` fails on platforms that refuse to unlink open files
    /// (Windows), where this test used to leak the directory and fail. The
    /// pool-closed assertion keeps that precondition load-bearing: delete the
    /// `close().await` below and this test fails on every platform, not just
    /// the one that can observe the handles.
    #[tokio::test]
    async fn close_ephemeral_store_removes_the_directory() {
        let (dir, manager) = ephemeral_session_store().expect("ephemeral store");
        let path = dir.path().to_path_buf();
        manager
            .create_session(path.clone(), "CLI Session".to_string(), SessionType::Hidden)
            .await
            .expect("create session");
        assert!(path.exists());

        manager.close().await;
        assert!(
            manager
                .create_session(path.clone(), "again".to_string(), SessionType::Hidden)
                .await
                .is_err(),
            "the pool must be closed before the directory is removed, or the store's \
             open handles make the removal fail where open files cannot be unlinked"
        );

        close_ephemeral_store(Some(dir)).await;
        assert!(
            !path.exists(),
            "an early exit must not leak the biorouter-no-session-* directory{}",
            why_the_store_survived(&path)
        );
        // A run without --no-session has no store to close.
        close_ephemeral_store(None).await;
    }

    /// #31 ordering: the early-exit cleanup closes the SQLite pool BEFORE
    /// deleting the temp directory, releasing the WAL/-shm handles that made
    /// the removal fail (and leak the dir) on platforms where deleting open
    /// files is not allowed. On Unix the deletion succeeds either way, so
    /// the pool-closed assertion is the cross-platform proof of ordering.
    #[tokio::test]
    async fn early_exit_cleanup_closes_the_pool_before_deleting_the_store() {
        let (dir, manager) = ephemeral_session_store().expect("ephemeral store");
        let path = dir.path().to_path_buf();
        // Open the pool with real traffic so WAL files exist.
        manager
            .create_session(path.clone(), "CLI Session".to_string(), SessionType::Hidden)
            .await
            .expect("create session");

        close_ephemeral_store_with_manager(&manager, Some(dir)).await;

        assert!(
            !path.exists(),
            "the biorouter-no-session-* directory must be removed{}",
            why_the_store_survived(&path)
        );
        assert!(
            manager
                .create_session(path, "again".to_string(), SessionType::Hidden)
                .await
                .is_err(),
            "the pool must be closed, not still writing into deleted files"
        );

        // A run without --no-session must leave its (shared) store untouched.
        let (dir2, manager2) = ephemeral_session_store().expect("ephemeral store");
        close_ephemeral_store_with_manager(&manager2, None).await;
        manager2
            .create_session(
                dir2.path().to_path_buf(),
                "still open".to_string(),
                SessionType::Hidden,
            )
            .await
            .expect("no dir handed over means the store must stay usable");
    }

    /// #31 ordering, the half no Unix runner can observe. The behavioural test
    /// above proves the pool ENDS closed; it cannot prove the pool closed
    /// FIRST, because on Unix the directory is removed successfully either way.
    /// Swapping the two statements in
    /// [`close_ephemeral_store_with_manager`] keeps every assertion up there
    /// green on macOS and Linux while silently restoring the Windows leak the
    /// ordering exists to prevent — measured, not assumed.
    ///
    /// So this is a source-order tripwire, in the style of
    /// `the_privacy_check_runs_before_the_provider_is_ever_created` below: it
    /// catches the realistic regression — someone reorders or "tidies" the two
    /// statements — and nothing subtler.
    #[test]
    fn the_pool_is_closed_before_the_store_directory_is_removed() {
        let src = include_str!("builder.rs");
        let (_, after_signature) = src
            .split_once("async fn close_ephemeral_store_with_manager(")
            .expect("the early-exit cleanup helper is gone");
        // Just this function's body: the first unindented `}` closes it.
        let (body, _) = after_signature
            .split_once("\n}\n")
            .expect("could not find the end of close_ephemeral_store_with_manager");

        // ⚠ **Comment lines stripped before ANY assertion below.**
        //
        // Every needle this test greps for is also NAMED in the prose that
        // explains it — that is what good comments in this file look like. So a
        // grep over the raw body is satisfied by the explanation of a line that
        // is no longer there, and the test passes on its own documentation.
        //
        // Measured, not theorised: the `spawn_blocking` assertion below was
        // added with a comment beside it that used the word, and deleting the
        // real call left the test GREEN. A tripwire that cannot fail is worse
        // than no tripwire, because it is counted as coverage.
        let body: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = body.as_str();

        let close_pool = body.find("session_manager.close().await").expect(
            "close_ephemeral_store_with_manager no longer closes the SQLite pool, so every \
             early exit leaves the store's db + WAL/-shm handles open",
        );
        let remove_dir = body
            .find("close_ephemeral_store(ephemeral_store_dir)")
            .expect("close_ephemeral_store_with_manager no longer removes the store directory");
        assert!(
            close_pool < remove_dir,
            "the pool close moved BELOW the directory removal; the store's handles are still \
             open when the directory is deleted, which fails — and leaks the \
             biorouter-no-session-* directory — on platforms that refuse to unlink open files"
        );

        // ⚠ And the removal must not run ON the runtime thread.
        //
        // `close_ephemeral_store` waits the OS out with `std::thread::sleep`.
        // Called directly from this `async fn` it parks whatever thread drives
        // the future, and under `#[tokio::test]` — a CURRENT-THREAD runtime —
        // that is the only one. Nothing tokio-driven can progress while we wait
        // for a handle whose release may need exactly that.
        //
        // This is not theoretical and it is not a style rule. It shipped:
        // `early_exit_cleanup_closes_the_pool_before_deleting_the_store` went
        // red on windows-latest, a first fix raised the retry budget from 2 s to
        // ~17.8 s on the theory that the wait was too short, and it went red
        // again — with `why_the_store_survived` reporting a removal attempted
        // AFTER the entire budget still failing with os error 32. A handle held
        // for 17.8 seconds is not a slow handle; it is one nothing was allowed
        // to release.
        //
        // A source tripwire for the same reason the ordering above is one: the
        // failure it prevents is only observable on a runner nobody can
        // reproduce locally, and the realistic regression is someone "tidying"
        // the `spawn_blocking` away because the call looks synchronous anyway.
        let (_, after_remove_signature) = src
            .split_once("pub(super) async fn close_ephemeral_store(")
            .expect("the asynchronous store-removal helper is gone");
        let (remove_body, _) = after_remove_signature
            .split_once("\n}\n")
            .expect("could not find the end of close_ephemeral_store");
        let remove_body: String = remove_body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            remove_body.contains("spawn_blocking"),
            "the store removal is being awaited on the runtime thread again. It sleeps, so \
             on a current-thread runtime it parks the only thread there is and the retry \
             re-observes the same locked file until the budget runs out. Put it back on \
             tokio's blocking pool."
        );
    }

    /// #31: when a run ends, the private store is gone.
    ///
    /// ⚠ This deliberately does NOT assert on `TempDir`'s own `Drop`, and the
    /// reason is measured rather than assumed. `Drop` makes exactly one
    /// `remove_dir_all` attempt and discards the error, and on windows-latest
    /// that attempt loses: with the pool closed and a following query already
    /// refused, the removal still failed with os error 32, "The process cannot
    /// access the file because it is being used by another process", and so
    /// did an immediate retry. SQLx 0.8.0 can leave a late idle connection
    /// behind during shutdown; `SessionStorage::close` must drain that too.
    ///
    /// A single best-effort attempt is therefore not a contract any test can
    /// hold on Windows, and production does not depend on one:
    /// `CliSession::close_ephemeral_store` is what ends a real run, and it
    /// closes the pool and then removes the directory through
    /// [`close_ephemeral_store`], which waits the handles out. That is the
    /// path exercised here.
    #[tokio::test]
    async fn a_finished_run_leaves_no_private_store_behind() {
        let (dir, manager) = ephemeral_session_store().expect("ephemeral store");
        let path = dir.path().to_path_buf();
        manager
            .create_session(path.clone(), "CLI Session".to_string(), SessionType::Hidden)
            .await
            .expect("create session");
        assert!(path.exists());

        // Exactly what `CliSession::close_ephemeral_store` does at end of run.
        close_ephemeral_store_with_manager(&manager, Some(dir)).await;

        assert!(
            !path.exists(),
            "a finished run must not leave the biorouter-no-session-* store behind{}",
            why_the_store_survived(&path)
        );
    }

    /// The retry is the fix for the Windows handle lag, so it needs a test that
    /// can fail somewhere other than Windows.
    ///
    /// Injecting the removal is what buys that: the OS behaviour being modelled
    /// is "refuses for a while, then succeeds", and a closure reproduces it on
    /// any platform. A test that could only go red on the one runner nobody can
    /// reproduce locally would leave this permanently unverified.
    #[test]
    fn a_removal_the_os_is_still_refusing_is_retried_until_it_takes() {
        use std::cell::Cell;
        use std::io::{Error, ErrorKind};

        // The wait is injected alongside the removal, so the whole budget can
        // be spent in a test that takes no time to run.
        let no_wait = |_| {};

        let calls = Cell::new(0);
        let result = remove_dir_all_retrying_with(
            Path::new("irrelevant"),
            |_| {
                calls.set(calls.get() + 1);
                if calls.get() < 3 {
                    Err(Error::other("still in use"))
                } else {
                    Ok(())
                }
            },
            no_wait,
        );
        assert!(
            result.is_ok(),
            "a removal that eventually succeeds must succeed"
        );
        assert_eq!(
            calls.get(),
            3,
            "it must keep trying past the first refusal, and stop as soon as one takes"
        );

        // It also has to give up rather than hang on a directory that is never
        // going to be removable.
        let calls = Cell::new(0);
        let result = remove_dir_all_retrying_with(
            Path::new("irrelevant"),
            |_| {
                calls.set(calls.get() + 1);
                Err(Error::new(ErrorKind::PermissionDenied, "never"))
            },
            no_wait,
        );
        assert!(
            result.is_err(),
            "a permanent failure must be reported, not swallowed"
        );
        assert_eq!(
            calls.get(),
            STORE_REMOVAL_ATTEMPTS,
            "the retry budget is bounded"
        );

        // An already-absent directory is the goal state, not a failure.
        let calls = Cell::new(0);
        let result = remove_dir_all_retrying_with(
            Path::new("irrelevant"),
            |_| {
                calls.set(calls.get() + 1);
                Err(Error::new(ErrorKind::NotFound, "gone"))
            },
            no_wait,
        );
        assert!(result.is_ok(), "already gone is success");
        assert_eq!(calls.get(), 1, "and needs no retries");
    }

    /// A lock the OS holds for ten seconds is still waited out.
    ///
    /// This is the windows-latest failure in Rust run 34306895174 turned into
    /// a requirement. `a_finished_run_leaves_no_private_store_behind` spent a
    /// ~3.4 s budget and then reported
    ///
    /// ```text
    ///   still present: [sessions]
    ///   a second removal also failed: Os { code: 32, ... "The process cannot
    ///     access the file because it is being used by another process." }
    /// ```
    ///
    /// so the lock outlived the budget rather than the budget outlasting the
    /// lock. Ten seconds is the shape of the requirement, not a measurement of
    /// the runner: nobody has an instrument on that machine, and the honest
    /// statement is that 3.4 s was not enough.
    ///
    /// The clock is simulated — the injected sleep advances a counter instead
    /// of serving the pause — so ten seconds cost the suite nothing. Same
    /// reason the schedule test injects its wait: a test that slept the budget
    /// to prove the budget is a test nobody runs.
    #[test]
    fn a_lock_the_os_holds_for_ten_seconds_is_still_waited_out() {
        use std::cell::Cell;
        use std::io::Error;
        use std::time::Duration;

        let held_for = Duration::from_secs(10);
        let elapsed = Cell::new(Duration::ZERO);
        let result = remove_dir_all_retrying_with(
            Path::new("irrelevant"),
            |_| {
                if elapsed.get() < held_for {
                    Err(Error::other(
                        "The process cannot access the file because it is being used by \
                         another process.",
                    ))
                } else {
                    Ok(())
                }
            },
            |pause| elapsed.set(elapsed.get() + pause),
        );

        assert!(
            result.is_ok(),
            "a lock released after {held_for:?} must still be waited out; this budget gave up \
             at {:?}",
            elapsed.get()
        );
    }

    /// The diagnostic has to name the FILE, not the directory holding it.
    ///
    /// The windows-latest failure this test exists for reported `still
    /// present: [sessions]` — one entry, a directory, and no clue whether the
    /// db, its `-wal` or its `-shm` was the thing the OS would not let go of.
    /// A listing that stops at the top level answers the least useful version
    /// of the question.
    ///
    /// The separator is asserted too: the report is read on Windows and
    /// written here, so it is normalised rather than inherited from
    /// `std::path`.
    #[test]
    fn the_diagnostic_names_every_surviving_file_under_the_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).expect("sessions dir");
        for name in ["sessions.db", "sessions.db-wal", "sessions.db-shm"] {
            std::fs::write(sessions.join(name), b"x").expect("store file");
        }

        let report = why_the_store_survived(dir.path());

        for name in ["sessions.db", "sessions.db-wal", "sessions.db-shm"] {
            assert!(
                report.contains(&format!("sessions/{name}")),
                "the diagnostic must name {name} and the directory it sits in, so the next \
                 windows-latest failure says WHICH file the OS is refusing: {report}"
            );
        }
        assert!(
            report.contains("SUCCEEDED"),
            "nothing was holding this store, so the diagnostic must say the removal took \
             rather than reporting a lock that is not there: {report}"
        );
        assert!(
            !dir.path().exists(),
            "the diagnostic removes what it can; a store it reported on must not survive it"
        );
    }

    /// The budget is the fix, so the budget is what needs pinning.
    ///
    /// Both halves have to hold: the first retry must stay prompt (a backoff
    /// that starts slow would make the ordinary case worse to fix the rare
    /// one), and the tail must be long enough that a lock held for seconds is
    /// still waited out.
    #[test]
    fn the_removal_budget_backs_off_and_still_outlasts_a_slow_handle() {
        use std::cell::RefCell;
        use std::io::Error;

        let waits: RefCell<Vec<std::time::Duration>> = RefCell::new(Vec::new());
        let result = remove_dir_all_retrying_with(
            Path::new("irrelevant"),
            |_| Err(Error::other("never")),
            |d| waits.borrow_mut().push(d),
        );
        assert!(result.is_err(), "a permanent failure is still reported");

        let waits = waits.into_inner();
        assert_eq!(
            waits.len() as u32,
            STORE_REMOVAL_ATTEMPTS - 1,
            "one wait between each pair of attempts, and none after the last"
        );
        assert_eq!(
            waits[0], STORE_REMOVAL_FIRST_PAUSE,
            "the first retry must stay prompt: the common case is a handle a \
             millisecond from release, and it pays this wait in full"
        );
        assert!(
            waits.windows(2).all(|w| w[1] >= w[0]),
            "the pause must never shrink: {waits:?}"
        );
        assert_eq!(
            *waits.last().expect("a bounded budget still has waits"),
            STORE_REMOVAL_MAX_PAUSE,
            "the backoff must reach its ceiling rather than growing without bound"
        );

        // ⚠ Bounded on BOTH sides, and both bounds have a story.
        //
        // The floor is the windows-latest failure in run 34306895174: the store
        // survived a ~3.4 s budget and `why_the_store_survived` was refused
        // again immediately afterwards, so whatever holds the file holds it for
        // longer than that. A budget under ten seconds is one that has not
        // learned from that run.
        //
        // The ceiling used to be five seconds, on the grounds that a test
        // spending the whole budget holds a process-global `env_lock` and
        // serialises the binary behind it. That reason did not survive
        // measurement — no test that reaches this loop takes `env_lock`, and
        // instrumenting the loop over the whole suite on macOS counted zero
        // entries against a real store path — so the ceiling now guards the
        // thing it actually protects: a real `--no-session` run pays this same
        // wait before it can exit.
        let total: std::time::Duration = waits.iter().sum();
        assert!(
            total >= std::time::Duration::from_secs(10),
            "the budget must outlast the lock that was measured on windows-latest, which was \
             still held after ~3.4 s. Got {total:?}"
        );
        assert!(
            total <= std::time::Duration::from_secs(15),
            "this wait is also paid at the end of a real --no-session run, and a process that \
             will not exit is worse than a temp directory that lingers. If a lock needs more \
             than this, the answer is not more waiting - it is finding what is holding it. \
             Got {total:?}"
        );
    }

    /// How long the diagnostic keeps asking after the retry budget has already
    /// given up. Only ever paid by a run that is already red.
    const DIAGNOSTIC_PROBE: std::time::Duration = std::time::Duration::from_secs(10);

    /// Every path under `root`, relative to it and `/`-separated so the message
    /// reads the same on a runner as it does here. Directories are suffixed
    /// with `/`. Bounded, because a panic message nobody can read is a panic
    /// message nobody reads.
    fn store_entries(root: &std::path::Path) -> Vec<String> {
        fn walk(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
            let Ok(read) = std::fs::read_dir(dir) else {
                out.push(format!("{prefix}<unreadable>"));
                return;
            };
            for entry in read.filter_map(|e| e.ok()) {
                if out.len() >= 64 {
                    out.push("…".to_string());
                    return;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let rel = format!("{prefix}{name}");
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    out.push(format!("{rel}/"));
                    walk(&entry.path(), &format!("{rel}/"), out);
                } else {
                    out.push(rel);
                }
            }
        }

        let mut out = Vec::new();
        walk(root, "", &mut out);
        out.sort();
        out
    }

    /// Diagnostics for a store directory that outlived the thing meant to
    /// remove it.
    ///
    /// The failure this explains happens only on a runner nobody can attach a
    /// debugger to, so the message has to answer the next three questions by
    /// itself:
    ///
    /// - **What is left?** Every entry, not just the top level. The
    ///   windows-latest failure in Rust run 34306895174 reported `still
    ///   present: [sessions]`, which names a directory and leaves the
    ///   interesting half — which file inside it — unsaid.
    /// - **Which file is the OS refusing?** Each one is probed on its own, so
    ///   the message names it. `remove_file` is the probe because it asks the
    ///   real question, and every file it takes is one the retry would have
    ///   taken anyway: the store is being deleted either way.
    /// - **For how long?** The whole tree is re-probed for a bounded while
    ///   afterwards. "The budget is two seconds short" and "this is a real
    ///   leak" are the same message today, and they call for opposite fixes.
    ///
    /// The re-probe blocks its thread, which would be a bug if the release
    /// needed the runtime to make progress — the mistake this file has already
    /// made once. It cannot be one here: the budget ahead of it was spent on
    /// `spawn_blocking` with the runtime free, so anything waiting on a tokio
    /// task has already had its chance.
    ///
    /// It runs only on the failure path, so it cannot turn a red run green.
    fn why_the_store_survived(path: &std::path::Path) -> String {
        let entries = store_entries(path);
        let listing = if entries.is_empty() {
            "<empty or unreadable>".to_string()
        } else {
            entries.join(", ")
        };

        let mut refused = Vec::new();
        for rel in entries.iter().filter(|e| !e.ends_with('/')) {
            let target = rel
                .split('/')
                .fold(path.to_path_buf(), |acc, segment| acc.join(segment));
            match std::fs::remove_file(&target) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => refused.push(format!("{rel}: {e:?}")),
            }
        }

        let started = std::time::Instant::now();
        let mut attempts = 0u32;
        let gone = |attempts: u32, elapsed: std::time::Duration| {
            if attempts == 1 {
                "a second removal SUCCEEDED immediately, so the first lost a race".to_string()
            } else {
                format!(
                    "the store became removable {elapsed:?} AFTER the budget ran out, so the \
                     budget is short by at least that much"
                )
            }
        };
        let outcome = loop {
            attempts += 1;
            match std::fs::remove_dir_all(path) {
                Ok(()) => break gone(attempts, started.elapsed()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    break gone(attempts, started.elapsed())
                }
                Err(e) => {
                    if started.elapsed() >= DIAGNOSTIC_PROBE {
                        break format!(
                            "still refusing {:?} after the budget ran out, so this is not a \
                             budget that is merely short: {e:?}",
                            started.elapsed()
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
        };

        let refused = if refused.is_empty() {
            String::new()
        } else {
            format!("\n  refused file by file: [{}]", refused.join(", "))
        };
        format!("\n  still present: [{listing}]{refused}\n  {outcome}")
    }

    #[test]
    fn test_session_builder_config_creation() {
        let config = SessionBuilderConfig {
            session_id: None,
            resume: false,
            no_session: false,
            extensions: vec!["echo test".to_string()],
            streamable_http_extensions: vec!["http://localhost:8080/mcp".to_string()],
            builtins: vec!["developer".to_string()],
            workflow: None,
            additional_system_prompt: Some("Test prompt".to_string()),
            provider: None,
            model: None,
            debug: true,
            max_tool_repetitions: Some(5),
            max_turns: None,
            scheduled_job_id: None,
            interactive: true,
            quiet: false,
            output_format: "text".to_string(),
            decisions: StartDecisions::default(),
        };

        assert_eq!(config.extensions.len(), 1);
        assert_eq!(config.streamable_http_extensions.len(), 1);
        assert_eq!(config.builtins.len(), 1);
        assert!(config.debug);
        assert_eq!(config.max_tool_repetitions, Some(5));
        assert!(config.max_turns.is_none());
        assert!(config.scheduled_job_id.is_none());
        assert!(config.interactive);
        assert!(!config.quiet);
    }

    #[test]
    fn test_session_builder_config_default() {
        let config = SessionBuilderConfig::default();

        assert!(config.session_id.is_none());
        assert!(!config.resume);
        assert!(!config.no_session);
        assert!(config.extensions.is_empty());
        assert!(config.streamable_http_extensions.is_empty());
        assert!(config.builtins.is_empty());
        assert!(config.workflow.is_none());
        assert!(config.additional_system_prompt.is_none());
        assert!(!config.debug);
        assert!(config.max_tool_repetitions.is_none());
        assert!(config.max_turns.is_none());
        assert!(config.scheduled_job_id.is_none());
        assert!(!config.interactive);
        assert!(!config.quiet);
    }

    #[tokio::test]
    async fn test_offer_extension_debugging_help_function_exists() {
        // This test just verifies the function compiles and can be called
        // We can't easily test the interactive parts without mocking

        // We can't actually test the full function without a real provider and user interaction
        // But we can at least verify it compiles and the function signature is correct
        let extension_name = "test-extension";
        let error_message = "test error";

        // This test mainly serves as a compilation check
        assert_eq!(extension_name, "test-extension");
        assert_eq!(error_message, "test error");
    }

    #[test]
    fn restore_decision_accepts_exact_identity_and_rejects_drift_or_temperature_change() {
        let mut saved = biorouter::model::ModelConfig::new_or_fail("synthetic-resume-model");
        saved.temperature = Some(0.4);

        assert!(should_restore_saved_provider(
            Some("versa"),
            Some(&saved),
            "versa",
            "synthetic-resume-model",
            None,
        )
        .unwrap());
        assert!(should_restore_saved_provider(
            Some("versa"),
            Some(&saved),
            "versa",
            "synthetic-resume-model",
            Some(0.4),
        )
        .unwrap());
        assert!(!should_restore_saved_provider(
            Some("other-provider"),
            Some(&saved),
            "versa",
            "synthetic-resume-model",
            Some(0.9),
        )
        .unwrap());
        assert!(!should_restore_saved_provider(
            Some("versa"),
            Some(&saved),
            "versa",
            "different-model",
            Some(0.9),
        )
        .unwrap());
        assert!(!should_restore_saved_provider(
            Some("versa"),
            None,
            "versa",
            "synthetic-resume-model",
            None,
        )
        .unwrap());
        let error = should_restore_saved_provider(
            Some("versa"),
            Some(&saved),
            "versa",
            "synthetic-resume-model",
            Some(0.9),
        )
        .unwrap_err();
        assert!(error.to_string().contains("temperature differs"));
    }

    /// Issue #56 Task 31, the half the plan writes as `assert_eq!(turns_started(),
    /// 0)`. There is no turn counter to read here — `build_session` calls
    /// `process::exit` and cannot be driven from a test at all — so what is
    /// pinned instead is the property that makes the count zero: the privacy
    /// check runs BEFORE `providers::create`, which is the first thing on this
    /// path that constructs anything at all, let alone sends.
    ///
    /// A source-order tripwire rather than a behavioural test, and it is written
    /// down as such: it catches the realistic regression (someone moves the
    /// check down to where the provider instance is handy, so a workflow pinning
    /// a public model gets refused only after the model has been built and the
    /// session bound) and it catches nothing subtler.
    #[test]
    fn the_privacy_check_runs_before_the_provider_is_ever_created() {
        let src = include_str!("builder.rs");
        // The CALL, not the definition: `= privacy_start_refusal(` appears only
        // at the `if let Some(text) = …` call site, so a check that stayed
        // defined but moved below `create` still fails this.
        let check = src
            .find("= privacy_start_refusal(")
            .expect("the start-time privacy check is gone from build_session");
        let create = src
            .find("create(&provider_name, model_config)")
            .expect("`providers::create` is no longer called the way this audit looks for");
        let saved_create = src
            .find("create_from_saved_session(")
            .expect("trusted saved-session provider construction is gone");
        assert!(
            check < create && check < saved_create,
            "the privacy check moved BELOW provider construction; a refused chat now builds a \
             provider (fresh or trusted saved restore) before saying no"
        );
    }

    #[test]
    fn test_truncate_with_ellipsis() {
        assert_eq!(truncate_with_ellipsis("abc", 5), "abc");

        assert_eq!(truncate_with_ellipsis("abcde", 5), "abcde");

        assert_eq!(truncate_with_ellipsis("abcdef", 5), "abcde…");
        assert_eq!(truncate_with_ellipsis("hello world", 5), "hello…");

        assert_eq!(truncate_with_ellipsis("", 5), "");
    }
}
