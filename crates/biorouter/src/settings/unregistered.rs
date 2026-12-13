//! Configuration and environment keys the code names that the registry deliberately does not
//! list, each with its reason. Census 2 (`every_config_key_the_code_reads_is_registered`)
//! requires every key it finds to be registered or here: a key read directly or through a
//! helper that forwards it, and any whole string literal in Biorouter's own namespaces
//! (`BIOROUTER_`, `LLAMACPP_`, `OLLAMA_` and the approval prefixes), which also catches a few
//! names Biorouter only sets for a process it starts.
//!
//! A key here is not settable from a chat (unknown keys are refused, decision O-6); the
//! person can still edit `config.yaml` in Settings > Advanced > Configuration. A chat that names one
//! reads why and, for Models' keys, where it is changed ([`answer`]). A pattern ending in `*`
//! matches every key with that prefix.

/// Models owns these (`models__change`, the Models page); `elsewhere.*` pointers name the door.
const MODELS: &str = "Models owns it: models__change or the Models page";
/// Where a provider connects, or how its requests retry.
const PROVIDER: &str =
    "a provider connection key: Models owns it, and destination keys are the person's";
const SECRET: &str = "a secret: never a registry entry";
const LAUNCH: &str = "a launch or process key set by whoever starts Biorouter";
const TEST: &str = "test-only";
const DIAGNOSTIC: &str = "an internal timing or diagnostic knob with no user meaning";
const SECTION: &str = "a configuration section another capability owns";
const DEAD: &str = "its section is not mounted (inventory F6)";
const RECORD: &str =
    "a migration or activation record Biorouter keeps for itself, not a preference";
const CHILD_ENV: &str =
    "a variable Biorouter sets for a hook or child process it starts; it never reads it";

pub const UNREGISTERED_CONFIG_KEYS: &[(&str, &str)] = &[
    // Models.
    ("BIOROUTER_PROVIDER", MODELS),
    ("BIOROUTER_MODEL", MODELS),
    ("BIOROUTER_CONTEXT_LIMIT", MODELS),
    ("BIOROUTER_MAX_TOKENS", MODELS),
    ("BIOROUTER_TEMPERATURE", MODELS),
    ("BIOROUTER_PREDEFINED_MODELS", MODELS),
    ("BIOROUTER_TOOLSHIM", MODELS),
    ("BIOROUTER_TOOLSHIM_OLLAMA_MODEL", MODELS),
    ("BIOROUTER_EMBEDDING_MODEL", MODELS),
    ("BIOROUTER_EDITOR_HOST", MODELS),
    ("BIOROUTER_EDITOR_MODEL", MODELS),
    ("BIOROUTER_PLANNER_MODEL", MODELS),
    ("BIOROUTER_PLANNER_PROVIDER", MODELS),
    ("BIOROUTER_PLANNER_CONTEXT_LIMIT", MODELS),
    ("BIOROUTER_DECISION_MODEL", MODELS),
    ("BIOROUTER_DECISION_PROVIDER", MODELS),
    ("BIOROUTER_WORKER_MODEL", MODELS),
    ("BIOROUTER_WORKER_PROVIDER", MODELS),
    ("BIOROUTER_WORKER_CONTEXT_LIMIT", MODELS),
    ("CREW_TASK_MODEL", MODELS),
    (
        "BIOROUTER_LEAD_*",
        "retired lead and worker keys, carried across once at start",
    ),
    (
        "BIOROUTER_RUN_EFFORT",
        "a terminal run's own flag, not a stored preference",
    ),
    ("BIOROUTER_DICTATION_MODEL", MODELS),
    (
        "BIOROUTER_DICTATION_MODELS_DIR",
        "the speech models folder: the person's, in Models > Speech models",
    ),
    ("CLAUDE_THINKING_*", MODELS),
    ("LLAMACPP_EXTERNAL_HOST", "a capability key: Models owns it"),
    (
        "LLAMACPP_EXTRA_ARGS",
        "free-form server flags the person types; Models owns it",
    ),
    ("OLLAMA_HOST", "a capability key: Models owns it"),
    (
        "OLLAMA_MODELS",
        "Ollama's own model store, read from its environment",
    ),
    ("BASETEN_DECISION_HOST", PROVIDER),
    // Provider connections.
    ("ANTHROPIC_*", PROVIDER),
    ("AWS_*", PROVIDER),
    ("AZURE_OPENAI_*", PROVIDER),
    ("BEDROCK_*", PROVIDER),
    ("DATABRICKS_*", PROVIDER),
    ("GCP_*", PROVIDER),
    ("GOOGLE_*", PROVIDER),
    ("LITELLM_*", PROVIDER),
    ("OPENAI_*", PROVIDER),
    ("OPENROUTER_*", PROVIDER),
    ("SAGEMAKER_*", PROVIDER),
    ("SNOWFLAKE_*", PROVIDER),
    ("TETRATE_*", PROVIDER),
    ("VENICE_*", PROVIDER),
    ("VERSA_AZURE_*", PROVIDER),
    ("VERSA_BEDROCK_*", PROVIDER),
    ("XAI_*", PROVIDER),
    ("XIAOMI_MIMO_*", PROVIDER),
    ("ZAI_*", PROVIDER),
    (
        "OSV_ENDPOINT",
        "a destination: where extension malware checks are sent",
    ),
    // Secrets.
    ("BIOROUTER_EDITOR_API_KEY", SECRET),
    ("LLAMACPP_HF_TOKEN", SECRET),
    ("BIOROUTER_ACP_WS_TOKEN", SECRET),
    ("BIOROUTER_BROWSER_TOKEN", SECRET),
    ("BIOROUTER_SERVER__SECRET_KEY", SECRET),
    // Launch and process keys.
    ("BIOROUTER_PORT", LAUNCH),
    ("BIOROUTER_HOST", LAUNCH),
    // Named here, never set: `test_sandbox`'s relocation scan pins this exact line as a
    // name-only listing (`NAME_ONLY_LISTINGS`), so keep it as written.
    ("BIOROUTER_PATH_ROOT", LAUNCH),
    ("BIOROUTER_SERVE_*", LAUNCH),
    ("BIOROUTER_PUBLIC_URL", LAUNCH),
    ("BIOROUTER_RENDERER_ORIGIN", LAUNCH),
    ("BIOROUTER_USER_ACTION_EXPECTED", LAUNCH),
    (
        "BIOROUTER_ALLOW_PUBLIC_DECISION_MODELS",
        "a serve flag (SD-16)",
    ),
    ("BIOROUTER_SHARED_DAEMON", LAUNCH),
    // The daemon's server namespace: the secret above is the one row read as a secret; the
    // desktop's legacy `envToggles` set `BIOROUTER_SERVER__MEMORY` and
    // `BIOROUTER_SERVER__COMPUTER_CONTROLLER` in the daemon's environment at launch.
    ("BIOROUTER_SERVER__*", LAUNCH),
    ("BIOROUTER_DAEMON_STARTUP_LOG", LAUNCH),
    (
        "BIOROUTER_DISABLE_KEYRING",
        "where secrets are stored, chosen when Biorouter starts",
    ),
    ("BIOROUTER_SESSION_ID", LAUNCH),
    ("BIOROUTER_HOOK_EVENT", CHILD_ENV),
    ("BIOROUTER_PROJECT_DIR", CHILD_ENV),
    ("BIOROUTER_WORKING_DIR", LAUNCH),
    ("BIOROUTER_TERMINAL", LAUNCH),
    ("BIOROUTER_ACP_CLIENT", LAUNCH),
    ("BIOROUTER_APP_BASE_URL", LAUNCH),
    ("BIOROUTER_DESKTOP_BROWSER", LAUNCH),
    ("BIOROUTER_DESKTOP_MAIN_PID", LAUNCH),
    ("BIOROUTER_COMPUTER_USE_DIR", LAUNCH),
    ("BIOROUTER_ESBUILD_BIN", LAUNCH),
    ("BIOROUTER_DEVELOPER_RUN_DIR", LAUNCH),
    ("BIOROUTER_DEV_PROFILE_ROOT", LAUNCH),
    ("BIOROUTER_CREW_BROKER_DIR", LAUNCH),
    ("BIOROUTER_CREW_JOB_ID", LAUNCH),
    ("BIOROUTER_KNOWLEDGE_DIR", LAUNCH),
    ("BIOROUTER_SKILLS_DIR", LAUNCH),
    (
        "BIOROUTER_AUTOVIS_CDN",
        "set by the desktop when it starts the server",
    ),
    ("BIOROUTER_MCP_CLIENT_VERSION", LAUNCH),
    ("BIOROUTER_WORKER_STACK_SIZE", LAUNCH),
    ("BIOROUTER_BLOCKING_STARTUP", LAUNCH),
    ("BIOROUTER_DICTATION_WORKER", LAUNCH),
    ("BIOROUTER_DICTATION_BROWSER_INSTALL", LAUNCH),
    ("BIOROUTER_DICTATION_RECORDER", LAUNCH),
    (
        "BIOROUTER_DICTATION_MODEL_MIRROR",
        "a destination: where speech models download from",
    ),
    ("BIOROUTER_WORKFLOW_PATH", LAUNCH),
    ("BIOROUTER_WORKFLOW_SCAN_WORKING_DIR", LAUNCH),
    (
        "BIOROUTER_WORKFLOW_GITHUB_REPO",
        "a destination: where shared workflows come from",
    ),
    (
        "BIOROUTER_BUG_REPORT_REPO",
        "a destination: where bug reports are filed",
    ),
    ("BIOROUTER_AUTHPROMPT_APP", LAUNCH),
    ("BIOROUTER_TYPED_KEY_CHECK", LAUNCH),
    (
        "BIOROUTER_PRIVACY_TIERS_RECORD",
        "the privacy switch record's location; privacy.tiers is the setting",
    ),
    ("BIOROUTER_APP_SMOKE", TEST),
    // Tests.
    ("BIOROUTER_DICTATION_TEST_*", TEST),
    ("BIOROUTER_DICTATION_CAPTURE_TEST_SOURCE", TEST),
    ("BIOROUTER_DICTATION_MEASURE_BONUS", TEST),
    ("BIOROUTER_PRIVACY_TEST_AUTH", TEST),
    ("BIOROUTER_TEST_*", TEST),
    ("BIOROUTER_PROVIDER_SKIP_BACKOFF", TEST),
    // Internal knobs.
    ("BIOROUTER_SSE_COALESCE_MS", DIAGNOSTIC),
    ("BIOROUTER_CONTINUATION_LEASE_TTL_MS", DIAGNOSTIC),
    ("BIOROUTER_TURN_ORPHAN_TIMEOUT_MS", DIAGNOSTIC),
    ("BIOROUTER_PHASE_TIMING", DIAGNOSTIC),
    ("BIOROUTER_DEBUG_ALLOC", DIAGNOSTIC),
    ("BIOROUTER_AUTOVIS_DEBUG", DIAGNOSTIC),
    ("BIOROUTER_SHARED_MCP_POOL", "an experiment, off by default"),
    (
        "BIOROUTER_APPS_CATALOG_STRICT",
        "an escape hatch for build machines with no knowledge bases",
    ),
    (
        "BIOROUTER_APP_CONSULT_TIMEOUT_S",
        "an operations override; an application's profile sets its own deadline",
    ),
    // Sections and dead plumbing.
    ("experiments", SECTION),
    (
        "extensions",
        "Extension Manager owns it; capability defaults are capabilities.*",
    ),
    ("hooks", SECTION),
    ("slash_commands", SECTION),
    ("computer_use_capabilities_version", RECORD),
    ("dictation_dictionary_activation_version", RECORD),
    ("extension_rename_survivors", RECORD),
    ("BIOROUTER_ONBOARDING_SKIPPED", RECORD),
    ("BIOROUTER_TUNNEL", DEAD),
    ("BIOROUTER_TUNNEL_WORKER_URL", DEAD),
    ("tunnel_auto_start", DEAD),
];

/// Where Models' own keys are changed.
const MODELS_PLACE: &str = "Models > Chat models";

/// What a chat reads when it names a key the registry leaves out (`OLLAMA_HOST`): that it is
/// not a chat setting, why, and where it is changed when another page owns it, so the model
/// sends the person to a place that exists rather than guessing one (S2-5). `None` for anything
/// that is not such a key. Matched as written and upper-cased, so `ollama_host` is found too.
pub fn answer(asked: &str) -> Option<String> {
    let key = asked.trim().trim_matches('`');
    let shaped = key.contains('_')
        && key.len() <= 128
        && key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !shaped {
        return None;
    }
    let (key, reason) = [key.to_string(), key.to_ascii_uppercase()]
        .into_iter()
        .find_map(|key| unregistered_reason(&key).map(|reason| (key, reason)))?;
    // A reason that names its own place (`Models > Speech models`) says it already.
    let place = (!reason.contains(" > ")
        && (reason.contains("Models owns it") || reason == PROVIDER))
        .then_some(MODELS_PLACE);
    Some(match place {
        Some(place) => format!("{key} is not a chat setting ({reason}). Change it in {place}."),
        None => format!("{key} is not a chat setting ({reason})."),
    })
}

/// [`answer`] for the first left-out key a search query names among its words.
pub fn named_in(query: &str) -> Option<String> {
    query
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .find_map(answer)
}

/// The reason a key is left out, if it is.
pub fn unregistered_reason(key: &str) -> Option<&'static str> {
    UNREGISTERED_CONFIG_KEYS
        .iter()
        .find(|(pattern, _)| match pattern.strip_suffix('*') {
            Some(prefix) => key.starts_with(prefix),
            None => *pattern == key,
        })
        .map(|(_, reason)| *reason)
}
