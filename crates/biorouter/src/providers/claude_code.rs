//! The **Claude Code** provider: drives the user's own `claude` CLI on the
//! user's own Claude subscription.
//!
//! # Why the CLI and not the Agent SDK
//!
//! This looks like the sort of thing that ought to use `@anthropic-ai/claude-agent-sdk`,
//! and it deliberately does not. Anthropic's own documentation settles it:
//!
//! * The headless page is titled *"Run Claude Code programmatically"* and states
//!   that it "covers using the Agent SDK via the CLI (`claude -p`)" — `-p` **is**
//!   the SDK's CLI form, not a lesser path around it.
//! * The SDK overview: "The SDK is available as a library for Python and
//!   TypeScript only. To drive the same agent loop from another language, run the
//!   CLI as a subprocess with the `-p` flag and `--output-format json`." Biorouter
//!   is Rust, so this is the documented route.
//! * The SDK would actively be worse here. Its overview directs third-party
//!   developers to *API key* authentication, its use is governed by Anthropic's
//!   Commercial Terms, and it is only a wrapper that spawns this same binary
//!   anyway — the npm package ships nothing but `bin/claude.exe`. Nothing about it
//!   unlocks subscription usage.
//!
//! Subscription billing is confirmed by Anthropic's own help centre, which names
//! `claude -p` as drawing from the plan's usage limits.
//!
//! # The flags that are not optional
//!
//! Four of the arguments below are load-bearing and were each established by
//! measurement, not preference:
//!
//! * `--setting-sources ""` — without it a `-p` session **executes the hooks in
//!   the working directory's `.claude/settings.json`**, because `-p` shows no
//!   workspace-trust dialog. Tested against a hostile fixture: without this flag
//!   the fixture's `SessionStart` hook ran.
//!
//!   ⚠ This used to say "Biorouter sets the child's cwd to the session's working
//!   directory". It does not, and never has — nothing on this path calls
//!   `Command::current_dir`, so the child inherits BIOROUTER's process cwd. The
//!   sentence was written from the pre-BR-54 world, where each window ran its
//!   own daemon; today one shared daemon starts at `os.homedir()`. The doc page
//!   copied this comment, so both said the same wrong thing.
//!
//!   The flag is still load-bearing, and the CLI is why: a `-p` run started from
//!   a hostile checkout executes that checkout's hooks. On the desktop path the
//!   file within range is the user's own `~/.claude/settings.json` instead —
//!   narrower than the old sentence implied, not harmless.
//! * `--strict-mcp-config` — without it the child connects the MCP servers in the
//!   user's own configuration. Measured: a bare run showed the developer's
//!   personal clinical-database server as `connected` inside a child Biorouter
//!   thought it was fully isolating. `--tools ""` does *not* cover this; it
//!   suppresses built-ins only.
//! * `--tools ""` (`--tools ToolSearch` when the turn has a bridge, so the CLI
//!   can defer the bridged schemas; see `base_args`) — the child's own
//!   Read/Edit/Bash are switched off. A tool the
//!   child runs itself is invisible to Biorouter's inspectors, permission modes,
//!   `.biorouterignore` and vault. Biorouter's own tools reach it over MCP
//!   instead, where Biorouter's dispatcher executes them and every existing gate
//!   still fires.
//! * `--system-prompt` — replaces Claude Code's default prompt with Biorouter's.
//!   Besides being correct, it is a 16x saving: the default prompt measured 25,022
//!   tokens per call, and Biorouter's measured 1,527.
//!
//! `--bare` must **never** be passed. It is documented as never reading OAuth
//! credentials or the system keychain, which is precisely the credential this
//! provider exists to use. It is also documented as becoming the default for `-p`
//! in a future release, which would silently break subscription billing — hence
//! [`assert_subscription_auth`], which fails loudly rather than quietly billing an
//! API account.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use rmcp::model::{Role, Tool};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::base::{
    ConfigKey, MessageStream, ModelInfo, PendingToolCall, Provider, ProviderMetadata,
    ProviderSteerReceiver, ProviderSteerRequest, ProviderStreamItem, ProviderUsage,
};
use super::coding_agent::catalog::{self, CatalogModel, CatalogQuery, CatalogRead};
use super::coding_agent::{
    self, bridge, claude_stream, discovery, effort, env as agent_env, mirror, transcript,
    CodingAgentKind,
};
use super::errors::ProviderError;
use super::provider_binding::{AbsoluteCommandPath, ProviderRestoreBinding};
use crate::config::search_path::SearchPaths;
use crate::conversation::message::{Message, MessageContent};
use crate::model::ModelConfig;

mod model_list;

const KIND: CodingAgentKind = CodingAgentKind::ClaudeCode;

/// Concrete model ids rather than the CLI's `sonnet`/`opus` aliases.
///
/// The aliases are nicer — they track the current model in each family, and a
/// pinned id rots (the previously pinned `claude-sonnet-4-20250514` was retired
/// while it sat in this file). They are still not what is advertised, for two
/// reasons that outweigh it:
///
/// 1. `tests/context_windows.rs` requires every advertised model to have its own
///    entry in `MODEL_CONTEXT_WINDOWS`, and an alias has none — so `sonnet` would
///    silently take the 128k default and the settings UI would display a wrong
///    window for a 1M model.
/// 2. Adding `"sonnet"` and `"opus"` to that table would put two very short
///    substrings into a globally-served pattern list, where any *future* model id
///    containing them but lacking its own exact entry would inherit this window.
///    That is safe only because `get_all_model_limits` happens to sort
///    longest-first, which nothing pins as an invariant.
///
/// `with_unlisted_models` still lets a user type `sonnet` by hand, and the CLI
/// accepts both spellings — verified against `claude` 2.1.235.
///
/// # Why Opus 5.5 is the default
///
/// It is Claude Code's own default. Anthropic's model-config page
/// (https://code.claude.com/docs/en/model-config, checked 2026-11-17) makes
/// Opus 5.5 the default for Pro, Max, Ultra, Team, Enterprise and API accounts. The
/// 2.1.280 changelog entry is "Added Claude Opus 5.5 (claude-opus-5-5), now
/// the default Opus model", and from 2.1.280 the CLI's baked alias map resolves
/// `opus` to `claude-opus-5-5` (2.1.266 and 2.1.275 still resolve it to
/// `claude-opus-5`). The operator's own `~/.claude/settings.json` says
/// `opus[1m]`, which lands on the same model.
///
/// It replaced `claude-fable-5-1`, which was the default until 2026-09-25 on
/// the grounds that it was the flagship and the operator's choice. Only the
/// first still holds: the same page still calls the Fable models "the most
/// capable models in Claude Code". What moved the default is cost. The page
/// says Fable is not the account-type default on any plan, that Fable usage
/// can bill to usage credits rather than to plan limits depending on plan and
/// seat tier, and that under `-p` (which is how this provider drives the CLI)
/// Claude Code never shows the consent prompt and bills those credits without
/// asking. A subscription provider should not start every new chat on the
/// model most likely to spend credits the user did not choose to spend.
/// Fable stays in the picker for anyone who picks it.
///
/// Since 2026-12-05 the picker is the CLI's own list (`model_list`), and this
/// constant is Biorouter's choice of which listed model leads it: it leads
/// whenever the list has it, and it is the CLI's own default too (the row
/// whose `value` is `default` resolves to it on 2.1.323 and 2.1.337).
///
/// ⚠ It needs **`claude` 2.1.280 or newer** ("Opus 5.5 requires Claude Code
/// v2.1.280 or later", same page). Measured 2026-09-25: 2.1.280 knows the id,
/// while 2.1.266 (this machine's PATH copy) and 2.1.275 both print
/// `[claude-code:unrecognized_model] {"model":"claude-opus-5-5",…}`. The
/// refusal an older CLI then gets from the API could not be captured, because
/// the probe CLI was signed out; its documented shape (error code
/// `claude_code_version_too_old`) is the one Fable 5.1 produced on 2.1.235:
///
/// > 400 Claude Code 2.1.235 does not support this model; version **2.1.251**
/// > or newer is required. Run 'claude update', or update the Claude desktop
/// > app, then try again.
///
/// That failure is *actionable* — Biorouter surfaces the vendor sentence
/// verbatim, naming the installed version and the fix — which is why a default
/// that requires a current CLI is acceptable rather than a trap.
pub const CLAUDE_CODE_DEFAULT_MODEL: &str = "claude-opus-5-5";

pub const CLAUDE_CODE_DOC_URL: &str = "https://code.claude.com/docs/en/headless";

/// Ids that are deliberately NOT offered but are still real, so a saved chat
/// or a typed name keeps running and a failure on one is not called a typo.
///
/// Two kinds. `claude-fable-5-1`, `claude-sonnet-5` and `claude-haiku-4-5`
/// left the picker on 2026-12-05 because the Claude Code CLI no longer offers
/// them: neither 2.1.323 nor 2.1.337 lists them, signed in or out. Anthropic
/// still serves all three, the CLI still runs them when asked by name, a chat
/// bound to one keeps its model, and each keeps its registry window. The rest
/// are older ids Anthropic's model overview labels "Legacy (still available)"
/// (read 2026-09-25); `claude-opus-5`, `claude-fable-5` and
/// `claude-sonnet-4-6` were in the picker before that.
///
/// `unknown_model_hint` stays silent for these. Without the list, dropping an
/// id from the picker would have turned every later failure on it (a rate
/// limit, a dropped connection) into "probably a typo", which sends the reader
/// after the wrong thing. Exact ids only, and short on purpose: this is not a
/// second catalog. Remove an id once Anthropic retires it, because from then
/// on the hint's pointer to the current lineup is the right advice.
const CLAUDE_CODE_LEGACY_MODELS: &[&str] = &[
    "claude-fable-5-1",
    "claude-sonnet-5",
    "claude-haiku-4-5",
    "claude-opus-5",
    "claude-fable-5",
    "claude-sonnet-4-6",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-opus-4-6",
    "claude-opus-4-5",
    "claude-sonnet-4-5",
];

/// The window an id gets when the registry has no row of its own for it: a
/// model the CLI lists before Biorouter has heard of it. Cautious on purpose
/// (decision 3 of the live-model design): every current Claude model has at
/// least this, and the global default (128,000) would undersell all of them.
const UNLISTED_CONTEXT_WINDOW: usize = 200_000;

/// The ids Claude Code runs at a smaller window than the shared
/// `MODEL_CONTEXT_WINDOWS` registry gives them. The registry is keyed by bare
/// id and shared with the Anthropic API, Bedrock and Databricks providers,
/// which serve these ids at their full window, so this provider states its
/// own, as Codex does with `CODEX_CONTEXT_WINDOW`. Read through
/// [`claude_code_context_window`].
///
/// Measured 2026-12-06 on `claude` 2.1.337, signed in to a Max plan, with the
/// CLI's own `get_context_usage` control request: started with a turn's
/// isolation flags and `--model <id>`, sent `initialize` and then
/// `get_context_usage`, and no prompt, so nothing reached the model and no
/// usage was spent. The CLI answers with the window it compacts at
/// (`rawMaxTokens`). As controls, it gave the 200,000 a real turn's
/// `modelUsage` reported for a plain `claude-sonnet-4-6` on 2026-09-08, and
/// the 1,000,000 real turns reported for `claude-sonnet-5-5` and
/// `claude-haiku-5-5` on 2026-11-12.
///
/// * `claude-sonnet-4-6` and `claude-opus-4-6`: the CLI states 200,000 for the
///   plain id and 1,000,000 only for the `[1m]` value, which can bill usage
///   credits.
/// * `claude-fable-5-2`: the CLI states 1,000,000 for the plain id too, and
///   this is still a cautious 200,000 until one real turn measures it
///   (decision 3 of the live-model design). The CLI's own picker runs Fable as
///   `claude-fable-5-2[1m]`, BioRouter sends the plain id so that nothing bills
///   usage credits by surprise, and the CLI reports 200,000 for any larger
///   window once the account's long-context credits are blocked (read from the
///   code of 2.1.337), so the statement alone does not show what a plain Fable
///   turn gets. The turn could not run on 2026-12-06: the account's weekly
///   limit refused it (HTTP 429). `claude_code_model_list_live`'s turn test
///   measures it; raise this entry only when that test reports 1,000,000 for
///   `claude-fable-5-2`.
///
/// Every entry is below the registry's window, which a test holds, so this
/// table can only make compaction come sooner, never later.
const CLAUDE_CODE_WINDOWS: &[(&str, usize)] = &[
    ("claude-fable-5-2", 200_000),
    ("claude-sonnet-4-6", 200_000),
    ("claude-opus-4-6", 200_000),
];

/// The window Claude Code runs `id` at: its row in [`CLAUDE_CODE_WINDOWS`],
/// else the registry's, else [`UNLISTED_CONTEXT_WINDOW`].
///
/// An id written with the CLI's `[1m]` suffix asks the CLI for the model's
/// million-token context (the CLI states 1,000,000 for every `[1m]` value it
/// was asked about), so it takes the registry's window for the id before the
/// suffix, never this table's lower one. That spelling is only ever typed by a
/// person: the picker lists plain ids.
pub fn claude_code_context_window(id: &str) -> usize {
    let id = id.trim();
    if let Some(base) = without_one_million_suffix(id) {
        return ModelConfig::registry_context_window(base).unwrap_or(UNLISTED_CONTEXT_WINDOW);
    }
    CLAUDE_CODE_WINDOWS
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, window)| *window)
        .or_else(|| ModelConfig::registry_context_window(id))
        .unwrap_or(UNLISTED_CONTEXT_WINDOW)
}

/// `id` without the CLI's `[1m]` suffix, or `None` when it has none.
fn without_one_million_suffix(id: &str) -> Option<&str> {
    id.strip_suffix("[1m]").or_else(|| id.strip_suffix("[1M]"))
}

/// Biorouter's built-in Claude Code list: id, display name, and the CLI's own
/// names for it, in the CLI's order.
///
/// Served only when the CLI has never answered for this binary and profile
/// (`catalog`): the CLI's own `initialize` answer is the authority, read by
/// `model_list`. These rows are that answer from `claude` 2.1.337 signed in
/// and 2.1.323 and 2.1.337 signed out (2026-12-05), merged by resolved id; the
/// fixtures under `tests/fixtures/coding_agent/claude/` are the same answers
/// with nothing but `models` kept, and a test holds the two together. Every
/// row lists the effort levels `low` to `max`. Fable is second because the CLI
/// lists it second; a new chat starts on the first row, the default.
///
/// Refresh this table from a new release with the steps in
/// `docs/providers/coding-agents/how-it-works.md`.
const BUNDLED_MODELS: &[(&str, &str, &[&str])] = &[
    ("claude-opus-5-5", "Opus", &["default", "opus"]),
    (
        "claude-fable-5-2",
        "Fable",
        &["claude-fable-5-2[1m]", "fable"],
    ),
    ("claude-sonnet-5-5", "Sonnet", &["sonnet"]),
    ("claude-haiku-5-5", "Haiku", &["haiku"]),
];

/// The bundled list in the catalog's shape.
pub fn bundled_catalog() -> Vec<CatalogModel> {
    BUNDLED_MODELS
        .iter()
        .map(|(id, name, aliases)| CatalogModel {
            id: id.to_string(),
            display_name: Some(name.to_string()),
            aliases: aliases.iter().map(|alias| alias.to_string()).collect(),
            cli_default: *id == CLAUDE_CODE_DEFAULT_MODEL,
            upgrade: None,
            default_effort: None,
            efforts: model_list::CLI_EFFORTS
                .iter()
                .map(|effort| effort.to_string())
                .collect(),
        })
        .collect()
}

/// The sentence inside a refusal, for the catalog's `detail`.
fn refusal_text(error: ProviderError) -> String {
    match error {
        ProviderError::Authentication(message) | ProviderError::ExecutionError(message) => message,
        other => other.to_string(),
    }
}

/// The sentence to append to a failed turn when the model name is the likely
/// cause. Codex's twin, `codex::unknown_model_hint`, and written to the same
/// rules; read that one for the reasoning about hinting on the failure path
/// rather than refusing before the call.
///
/// The case for it is *stronger* here than next door: `claude --model X -p`
/// **accepts an unknown id and merely warns** on stderr,
///
///   [claude-code:unrecognized_model] {"model":"X","query_source":"sdk"}
///
/// (the shape 2.1.266, 2.1.275 and 2.1.280 print, measured 2026-09-25; older
/// CLIs wrote a sentence instead, and nothing in Biorouter parses either), so
/// a typo neither fails loudly nor gets a pointer. When the turn does then
/// end badly, nothing in the message names the model, and the frame above it
/// invites a retry that cannot come true.
///
/// `listed` is what the CLI offers this binary (the cached answer, else the
/// bundled list), and a name matches a row by its id or by one of the CLI's
/// own names for it (`opus`). A model the CLI's list lacks may be newer than
/// the installed CLI, so the hint also says how to update it.
///
/// ⚠ **Only ever additive to text the vendor already produced.** It never
/// replaces a real explanation, and it is empty for a listed model or a
/// recognized legacy one (`CLAUDE_CODE_LEGACY_MODELS`), so a genuine outage on
/// a known id reads exactly as it did before.
fn unknown_model_hint(model: &str, listed: &[CatalogModel]) -> String {
    let model = model.trim();
    if model.is_empty()
        || listed.iter().any(|row| row.answers_to(model))
        || CLAUDE_CODE_LEGACY_MODELS.contains(&model)
    {
        return String::new();
    }
    let names: Vec<&str> = listed.iter().map(|row| row.id.as_str()).collect();
    format!(
        ", and `{model}` is not one of the models Claude Code lists ({}). `claude` accepts \
         an unrecognized name with only a warning, so a typo fails here rather than at the \
         point it was made. If the model is newer than this Claude Code, ask Biorouter to \
         update Claude Code, or run `claude update`",
        names.join(", ")
    )
}

/// What `command` lists for `profile_home` without waiting: the catalog's
/// entry for this binary, else the bundled list.
fn listed_for(command: &Path, profile_home: Option<&Path>) -> Vec<CatalogModel> {
    catalog::cached_models(KIND, command, profile_home)
        .filter(|models| !models.is_empty())
        .unwrap_or_else(bundled_catalog)
}

/// The failure hint for `model` on this binary and profile. A non-empty hint
/// also marks the catalog stale for it, so the next read asks the CLI again:
/// a model the list lacks may be one the CLI has learned since.
fn hint_for(command: &Path, profile_home: Option<&Path>, model: &str) -> String {
    let hint = unknown_model_hint(model, &listed_for(command, profile_home));
    if !hint.is_empty() {
        catalog::invalidate_for(KIND, profile_home);
    }
    hint
}

/// The effort level to send when `wanted` is asked of a row that lists
/// `efforts`, or `None` to send none.
///
/// A row that lists no level (the CLI said `supportsEffort: false`) gets none,
/// because the CLI would accept the flag with only a warning. A listed level is
/// sent as asked. Otherwise the highest listed level not above `wanted` is
/// sent, else the lowest listed one: `Deep` (`max`) takes the row's highest,
/// `Quick` (`low`) its lowest, and `Normal` (`high`) the highest at or below
/// `high`. Levels outside the CLI's ladder are never guessed at.
fn clamp_effort(wanted: &str, efforts: &[String]) -> Option<String> {
    if efforts.is_empty() {
        return None;
    }
    if efforts.iter().any(|level| level == wanted) {
        return Some(wanted.to_string());
    }
    let rank = |level: &str| {
        model_list::CLI_EFFORTS
            .iter()
            .position(|known| *known == level)
    };
    let wanted_rank = rank(wanted)?;
    let mut ranked: Vec<(usize, &String)> = efforts
        .iter()
        .filter_map(|level| rank(level).map(|position| (position, level)))
        .collect();
    ranked.sort_by_key(|(position, _)| *position);
    ranked
        .iter()
        .rev()
        .find(|(position, _)| *position <= wanted_rank)
        .or_else(|| ranked.first())
        .map(|(_, level)| level.to_string())
}

/// The `PATH` a Claude Code child gets: the CLI's own folder first (an npm
/// global install puts `node` beside it), then npm's and the version managers'
/// folders a GUI child never inherits. Shared by a turn and a model-list read.
fn child_search_path(command: &Path) -> Option<std::ffi::OsString> {
    let mut search = SearchPaths::builder().with_npm().with_node_runtimes();
    if let Some(dir) = command.parent() {
        search = search.with_leading_dir(dir);
    }
    search.path().ok()
}

/// The bundled list as `ProviderMetadata::known_models`, each with its
/// measured context window.
///
/// `ProviderMetadata::with_models` is used rather than `::new` because `::new`
/// hard-codes `supports_vision: None` (see `base.rs`), and every current Claude
/// model takes image input, which Anthropic states for every current model:
/// recording a known fact as unknown is its own defect.
///
/// These are concrete ids rather than the CLI's `sonnet`/`opus` aliases (see
/// `CLAUDE_CODE_DEFAULT_MODEL` above on why), each with its own exact
/// `MODEL_CONTEXT_WINDOWS` entry. Each declares the window this provider runs
/// it at ([`claude_code_context_window`]), and `tests/context_windows.rs` pins
/// each declared window to that function.
fn known_models() -> Vec<ModelInfo> {
    // The evidence for each window, and it is not all the same kind:
    //
    //   * `claude-opus-5-5` (the default), 1,000,000: on 2026-12-06 the
    //     signed-in `claude` 2.1.337 stated 1,000,000 for the plain id through
    //     its `get_context_usage` control request (no prompt; see
    //     `CLAUDE_CODE_WINDOWS` for the method and its controls), and the CLI's
    //     own picker runs this plain id for both `default` and `opus`. Its
    //     baked model catalog gives a native 1,000,000, as does
    //     https://platform.claude.com/docs/en/models/opus-5-5/overview. The one
    //     real turn decision 3 asks for was refused by the account's weekly
    //     limit (HTTP 429) that day; `claude_code_model_list_live`'s turn test
    //     reads its `modelUsage.contextWindow` and fails unless it equals this
    //     provider's window.
    //   * 2026-11-12, a real one-turn completion per id on the owner's
    //     signed-in `claude` 2.1.321, run with a clean environment so the
    //     subscription answered: `claude-sonnet-5-5` and `claude-haiku-5-5`
    //     each reported `contextWindow` 1,000,000 and `maxOutputTokens`
    //     128,000 in `modelUsage`, with no `unrecognized_model` warning (the
    //     control, `claude-not-a-model-9`, drew one). The CLI stated the same
    //     1,000,000 for both on 2026-12-06.
    //   * `claude-fable-5-2`, a cautious 200,000 until a real turn measures it,
    //     although the CLI states 1,000,000 and Anthropic's model overview
    //     documents 1,000,000; `CLAUDE_CODE_WINDOWS` says why.
    //
    // ⚠ Each model has its own CLI floor, and an older CLI gets the vendor's
    // `claude_code_version_too_old` 400, which is surfaced verbatim so it reads
    // as "update the CLI", not as a Biorouter fault (see
    // `CLAUDE_CODE_DEFAULT_MODEL`). From the model-config page on 2026-11-17:
    //   claude-opus-5-5   2.1.280  (the default, so the floor that matters)
    //   claude-fable-5-2  2.1.321
    //   claude-sonnet-5-5 2.1.284
    //   claude-haiku-5-5  2.1.293
    // A CLI that does not offer a model also leaves it out of its own list,
    // so the picker follows the installed CLI.
    //
    // ⚠ `claude --model X -p` ACCEPTS an unknown id and merely warns, so "it
    // ran" proves nothing on its own, and "it was recognized" proves only that
    // the CLI knows the NAME: the check is catalog-family based, and a retired
    // id such as `claude-3-7-sonnet-latest` still passes it.
    //
    // Ids that used to be here and why they left:
    //
    //   * `claude-fable-5-1`, `claude-sonnet-5`, `claude-haiku-4-5`: removed
    //     2026-12-05, because the CLI no longer lists them. They are legacy
    //     ids now (`CLAUDE_CODE_LEGACY_MODELS`).
    //   * `claude-opus-5`, removed 2026-09-25: superseded at the same tier by
    //     Opus 5.5, and the CLI's `opus` alias moved off it in 2.1.280.
    //   * `claude-fable-5`: superseded at the same tier by Fable 5.1.
    //   * `claude-sonnet-4-6`: the 1,000,000 this list declared for it was a
    //     live **defect**. A bare `claude-sonnet-4-6` runs at **200,000** on
    //     this plan (measured); its 1M window needs the `[1m]` suffix plus usage
    //     credits. `MODEL_CONTEXT_WINDOWS` still declares 1,000,000 for it,
    //     because the anthropic, Bedrock and Databricks providers serve that id
    //     at 1M. Since 2026-12-06 this provider states its own 200,000 for it
    //     (`CLAUDE_CODE_WINDOWS`), so a hand-typed `claude-sonnet-4-6` is sized
    //     as the CLI runs it.
    BUNDLED_MODELS
        .iter()
        .map(|(id, ..)| ModelInfo::new(*id, claude_code_context_window(id)).with_vision())
        .collect()
}

#[derive(Debug, serde::Serialize)]
pub struct ClaudeCodeProvider {
    command: PathBuf,
    model: ModelConfig,
    #[serde(skip)]
    profile_home: Option<PathBuf>,
    #[serde(skip)]
    name: String,
    /// A shorter bound for the model-list read, set only by tests.
    #[serde(skip)]
    list_bound: Option<Duration>,
}

impl ClaudeCodeProvider {
    pub async fn from_env(model: ModelConfig) -> Result<Self> {
        // Resolution only — a few stat calls. Nothing here may spawn a process:
        // `GET /config/providers` constructs every configured provider under a
        // 3-second timeout to sample tier and affiliation, so a probe here would
        // stall the whole settings page.
        let configured = discovery::configured_command(KIND);
        let command = discovery::resolve_binary(KIND, configured.as_deref()).ok_or_else(|| {
            anyhow::anyhow!(
                "could not find the `{}` command. Install it with:\n    {}\n\nIf it is installed \
                 somewhere Biorouter does not search (nvm, volta, bun, asdf), set {} to its full \
                 path.",
                KIND.default_command(),
                KIND.install_hint(),
                KIND.command_config_key(),
            )
        })?;

        Self::from_resolved(model, AbsoluteCommandPath::resolve(command)?)
    }

    pub(crate) fn from_resolved(model: ModelConfig, command: AbsoluteCommandPath) -> Result<Self> {
        let command = AbsoluteCommandPath::new(command.into_path_buf())?.into_path_buf();
        Ok(Self {
            command,
            model,
            profile_home: super::provider_profiles::active_native_home(),
            name: KIND.provider_id().to_string(),
            list_bound: None,
        })
    }

    /// Construct a provider pointed at an arbitrary binary, for tests.
    ///
    /// Exists so an integration test can drive the real `stream()` against a
    /// fake `claude` that replays recorded frames — the only way to test the
    /// whole chain (argv construction, spawn, routing, decoding, mirroring)
    /// rather than its pieces. `from_env` cannot serve that purpose: it resolves
    /// the user's actual CLI.
    #[doc(hidden)]
    pub fn for_tests(command: PathBuf, model: &str) -> Self {
        Self {
            command,
            model: ModelConfig::new(model).expect("a valid test model"),
            profile_home: None,
            name: KIND.provider_id().to_string(),
            list_bound: None,
        }
    }

    /// Shorten the bound of the model-list read, so a test of a CLI that never
    /// answers does not wait the full twelve seconds.
    #[doc(hidden)]
    pub fn with_list_bound_for_tests(mut self, bound: Duration) -> Self {
        self.list_bound = Some(bound);
        self
    }

    fn catalog_query(&self) -> CatalogQuery {
        CatalogQuery {
            kind: KIND,
            exe: self.command.clone(),
            profile_home: self.profile_home.clone(),
            owner_default: Some(CLAUDE_CODE_DEFAULT_MODEL.to_string()),
            bundled: bundled_catalog(),
        }
    }

    /// One read of the shared catalog for this binary and profile. The reader
    /// (`model_list`) asks the CLI for its list and never sends a prompt.
    pub async fn read_catalog(&self) -> CatalogRead {
        let target = model_list::ListingTarget {
            command: self.command.clone(),
            profile_home: self.profile_home.clone(),
            list_bound: self.list_bound,
        };
        catalog::read(&self.catalog_query(), move || target.read()).await
    }

    /// What this binary offers, without waiting: the catalog's entry for it,
    /// else the bundled list. Used where a turn needs a row (effort, window, a
    /// failure's hint) and must not spawn.
    fn listed_models(&self) -> Vec<CatalogModel> {
        listed_for(&self.command, self.profile_home.as_deref())
    }

    /// The listed row `name` names, as its id or as one of the CLI's own names
    /// for it.
    fn model_row(&self, name: &str) -> Option<CatalogModel> {
        let name = name.trim();
        self.listed_models()
            .into_iter()
            .find(|row| row.answers_to(name))
    }

    /// `model`, sized to the window Claude Code runs it at unless the person
    /// pinned one. Codex's `with_codex_window`, for this provider.
    ///
    /// A limit that differs from the model's registry window came from the
    /// person (`BIOROUTER_CONTEXT_LIMIT`, a predefined model) and is kept.
    /// Otherwise a typed alias (`opus`) is looked up as its row's id and
    /// [`claude_code_context_window`] decides: this provider's own window for
    /// the id, else the id's registry row, else [`UNLISTED_CONTEXT_WINDOW`] for
    /// an id the registry has no row for (a model newer than this build), never
    /// the global default or a family pattern. A name written with `[1m]` is
    /// sized as written, not as its row, because the suffix is what asks the
    /// CLI for the larger window.
    fn with_claude_window(&self, mut model: ModelConfig) -> ModelConfig {
        let name = model.model_name.trim().to_string();
        let pinned = model
            .context_limit
            .is_some_and(|limit| limit != ModelConfig::context_window_for(&name));
        if !pinned {
            let id = if without_one_million_suffix(&name).is_some() {
                name
            } else {
                self.model_row(&name).map(|row| row.id).unwrap_or(name)
            };
            model.context_limit = Some(claude_code_context_window(&id));
        }
        model
    }

    /// The `--effort` value for a turn on `model_config`, or `None` to send
    /// none. `effort::claude_effort` picks the rung; the model's row then
    /// decides whether the CLI takes it, because the CLI accepts an unknown
    /// level with only a warning and falls back silently. See
    /// [`clamp_effort`].
    fn effort_for(&self, model_config: &ModelConfig) -> Option<String> {
        let wanted = effort::claude_effort(model_config.reasoning_effort);
        match self.model_row(&model_config.model_name) {
            Some(row) => clamp_effort(wanted, &row.efforts),
            None => Some(wanted.to_string()),
        }
    }

    /// The failure hint for `model`, against what this binary lists; see
    /// [`hint_for`].
    fn failure_hint(&self, model: &str) -> String {
        self.turn_binary().hint(model)
    }

    fn turn_binary(&self) -> TurnBinary {
        TurnBinary {
            command: self.command.clone(),
            profile_home: self.profile_home.clone(),
        }
    }

    /// The arguments shared by every invocation.
    ///
    /// `output_format` is the only axis that varies: `json` for a single blocking
    /// result, `stream-json` for the streaming path.
    fn base_args(
        &self,
        model_config: &ModelConfig,
        system: &str,
        output_format: &str,
        mcp_config: Option<&std::path::Path>,
        system_prompt_file: Option<&std::path::Path>,
    ) -> Vec<String> {
        let mut args: Vec<String> = vec!["-p".into()];

        // Isolation. See the module header — both of these are security-relevant
        // and neither is a substitute for the other.
        args.push("--setting-sources".into());
        args.push(String::new());
        args.push("--strict-mcp-config".into());

        // The child's own agentic tools are off. Biorouter's tools arrive over
        // MCP, where Biorouter executes them behind its own gates.
        //
        // ⚠ With one exception when a bridge exists: `ToolSearch`, which is
        // what lets Claude Code DEFER the bridge's tool schemas and load each
        // one when the model reaches for it. `--tools ""` removes it, and the
        // CLI then puts every bridged schema in every request: measured
        // 2026-10-18 on claude 2.1.296 with the default Biorouter roster (77
        // tools, 123 KB of JSON), the first request of a fresh chat was 76,560
        // tokens on Opus 5.5 and 31,001 with `ToolSearch` kept — what Versa's
        // API path sends for the same chat. It reads only the schemas of tools
        // the child already holds and executes nothing, so the child's
        // capabilities are unchanged. Its calls are swallowed before the mirror
        // (`claude_stream`, rule 7). Without a bridge there is nothing to defer.
        args.push("--tools".into());
        args.push(if mcp_config.is_some() {
            claude_stream::CHILD_SCHEMA_LOADER.to_string()
        } else {
            String::new()
        });

        // Biorouter's own tools, when this turn has a bridge. `--strict-mcp-config`
        // above means this is the *only* MCP server the child sees, so the set is
        // exactly the session's tool surface and nothing of the user's own.
        //
        // `bypassPermissions` looks alarming and is the correct mode here: with
        // built-ins off, the only tools that exist are Biorouter's, and each one is
        // inspected and permission-checked on Biorouter's side of the bridge before
        // it runs. Leaving the child to prompt instead would stall the turn, since
        // a `-p` session has nobody to ask.
        if let Some(path) = mcp_config {
            args.push("--mcp-config".into());
            args.push(path.to_string_lossy().into_owned());
            args.push("--permission-mode".into());
            args.push("bypassPermissions".into());
        }

        // Biorouter's system prompt replaces Claude Code's, rather than being
        // appended to it.
        //
        // The tools note is appended for the same reason it is on the Codex
        // side: a coding-agent child arrives with native tools Biorouter
        // deliberately switches off, and naming the real ones is cheaper than
        // letting the model discover the disabled ones by failing.
        //
        // ⚠ Two spellings, one meaning. Windows caps a command line at 32,767
        // characters, and a realistic prompt plus this notice exceeds it — so
        // above `SYSTEM_PROMPT_ARGV_LIMIT` the caller has written the same text
        // to a file and hands us its path instead. See `system_prompt_file`.
        match system_prompt_file {
            Some(path) => {
                args.push("--system-prompt-file".into());
                args.push(path.to_string_lossy().into_owned());
            }
            None => {
                args.push("--system-prompt".into());
                args.push(full_system_prompt(system));
            }
        }

        // Sessions are Biorouter's to persist. Letting the CLI also write them
        // would leave a second, divergent transcript on disk that no Biorouter
        // control governs.
        args.push("--no-session-persistence".into());

        args.push("--output-format".into());
        args.push(output_format.into());

        let model = model_config.model_name.trim();
        if !model.is_empty() {
            args.push("--model".into());
            args.push(model.to_string());
        }

        // BR-63: the turn's reasoning effort, on the CLI's own ladder rather than
        // the OpenAI-family low/high pair — `coding_agent::effort` owns the table
        // and the reasoning.
        //
        // Emitted for the default too: `Normal` (which arrives as `None`) maps
        // to `high`, so a turn from a user who never touched `/effort` asks
        // for more reasoning than the model would have chosen.
        //
        // Clamped to the model's row (`effort_for`): a row that takes no
        // effort gets no flag, and a level the row does not list is moved to
        // one it does, because the CLI accepts an unknown level with only a
        // warning and falls back silently.
        if let Some(level) = self.effort_for(model_config) {
            args.push("--effort".into());
            args.push(level);
        }

        args
    }

    /// Build the child process. Returns it unspawned so both paths share exactly
    /// one construction site.
    fn command_for(
        &self,
        model_config: &ModelConfig,
        system: &str,
        output_format: &str,
        mcp_config: Option<&std::path::Path>,
        system_prompt_file: Option<&std::path::Path>,
    ) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.command);
        cmd.args(self.base_args(
            model_config,
            system,
            output_format,
            mcp_config,
            system_prompt_file,
        ));

        // The child shells out to git, ripgrep and node on its own account, so
        // handing it the resolved absolute path is not enough — it needs the
        // augmented PATH too. Two of the four deleted CLI providers did this and
        // two did not; the two that did not were the ones that failed under the
        // GUI's truncated PATH.
        //
        // ⚠ `node` is the one that decides whether the child runs at all where
        // the CLI is installed as a Node script rather than a native binary —
        // the Codex provider fails outright on exactly that, exiting 127 before
        // it opens stdout. `claude` is a native binary on some installs and an
        // npm shim on others, so it gets the same treatment: the CLI's own
        // directory first (an npm global install puts `node` beside it), then
        // the version managers a GUI child never inherits, because it does not
        // run a shell profile.
        if let Some(path) = child_search_path(&self.command) {
            cmd.env("PATH", path);
        }

        // Pinned rather than inherited: a user's own `ENABLE_TOOL_SEARCH=false`
        // (or an `auto:N` threshold above the roster's share of the window)
        // would put every bridged schema back into every request. See the
        // `--tools` comment in `base_args`.
        if mcp_config.is_some() {
            cmd.env("ENABLE_TOOL_SEARCH", "true");
        }
        if let Some(home) = &self.profile_home {
            agent_env::select_native_profile(&mut cmd, KIND, home);
        }

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // LAST, after every arg and env. Both scrubs write the same env map that
        // `.env()` writes, so a later `.env()` would re-admit what they removed —
        // for the daemon scrub that means `BIOROUTER_SERVER__SECRET_KEY`, which
        // would make this child a fully authenticated client of Biorouter's own
        // REST API (issue #57).
        agent_env::configure_subscription_child(&mut cmd);
        cmd
    }

    fn completion_command(
        &self,
        model_config: &ModelConfig,
        system: &str,
        mcp_config: Option<&std::path::Path>,
        system_prompt_file: Option<&std::path::Path>,
        prompt: &transcript::Prompt,
    ) -> tokio::process::Command {
        let multimodal = !prompt.images.is_empty();
        let mut cmd = self.command_for(
            model_config,
            system,
            if multimodal { "stream-json" } else { "json" },
            mcp_config,
            system_prompt_file,
        );
        if multimodal {
            cmd.arg("--input-format");
            cmd.arg("stream-json");
            cmd.arg("--verbose");
        }
        cmd
    }

    /// Refuse to continue if the run is not actually on the subscription.
    ///
    /// `system/init` reports `apiKeySource`, which is `"none"` under subscription
    /// auth. The scrub in [`agent_env`] should already have made anything else
    /// impossible, so reaching this is a real defect — a settings-file
    /// `apiKeyHelper` (which outranks the OAuth token), or a future release
    /// flipping `-p` to `--bare`. Either way the correct response is to stop,
    /// because the alternative is billing an account the user did not choose.
    fn assert_subscription_auth(source: Option<&str>) -> Result<(), ProviderError> {
        match source {
            None | Some("none") => Ok(()),
            Some(other) => Err(ProviderError::Authentication(format!(
                "This run would have been billed to {other} rather than to your Claude \
                 subscription, so it was stopped.\n\nBiorouter removes API credentials from the \
                 environment it starts `claude` in, so something outside the environment is \
                 supplying one — most likely an `apiKeyHelper` in a Claude Code settings file, \
                 which outranks subscription sign-in."
            ))),
        }
    }

    /// Map a `system/api_retry` error category, or a nonzero exit, onto a typed
    /// provider error.
    ///
    /// Typing this matters: every one of the deleted CLI providers collapsed all
    /// failures into `RequestFailed`, so the retry layer could not tell a
    /// credential problem it must not retry from a blip it should.
    fn classify(category: Option<&str>, detail: String) -> ProviderError {
        match category {
            Some("authentication_failed") | Some("oauth_org_not_allowed") => {
                ProviderError::Authentication(detail)
            }
            Some("rate_limit") => ProviderError::RateLimitExceeded {
                details: detail,
                retry_delay: None,
            },
            Some("billing_error") => ProviderError::Authentication(detail),
            Some("overloaded") | Some("server_error") => ProviderError::ServerError(detail),
            Some("max_output_tokens") => ProviderError::ContextLengthExceeded(detail),
            Some("model_not_found") | Some("invalid_request") => {
                ProviderError::RequestFailed(detail)
            }
            _ => ProviderError::RequestFailed(detail),
        }
    }

    /// Run one turn and return every stdout line, plus stderr.
    ///
    /// stderr is drained **concurrently** with stdout. All four deleted providers
    /// piped stderr and never read it, which threw away the CLI's own diagnostic
    /// on every failure and could deadlock a child that wrote more than the pipe
    /// buffer to it.
    async fn run(
        &self,
        mut cmd: tokio::process::Command,
        prompt: &transcript::Prompt,
    ) -> Result<(Vec<String>, String, std::process::ExitStatus), ProviderError> {
        // ⚠ `kill_on_drop`, because a cancelled turn drops this future rather
        // than unwinding it. `drive_stream`'s hard-cancellation escape breaks
        // out of its `select!` while the provider call is still pending, the
        // stream is dropped, and every explicit reap below is skipped. Without
        // this the vendor CLI keeps running detached, holding the user's
        // subscription credential and burning their quota on an answer nobody
        // will read - and on the Codex path it also keeps the app-server port.
        // The default is false, which is why this has to be said out loud.
        cmd.kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            ProviderError::ExecutionError(format!(
                "could not start `{}`: {e}",
                self.command.display()
            ))
        })?;

        // The prompt goes on stdin, never in argv. A flattened conversation can
        // be far larger than the platform's argv limit, and the deleted provider
        // put the whole thing in a single `-p` argument.
        if let Some(mut stdin) = child.stdin.take() {
            let bytes = encode_claude_completion_input(prompt)?;
            tokio::spawn(async move {
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            });
        }

        let stdout = child.stdout.take().ok_or_else(|| {
            ProviderError::ExecutionError("could not capture claude stdout".into())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            ProviderError::ExecutionError("could not capture claude stderr".into())
        })?;

        let stdout_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            let mut out = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    out.push(line);
                }
            }
            out
        });
        let stderr_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut out = String::new();
            while let Ok(Some(line)) = lines.next_line().await {
                out.push_str(&line);
                out.push('\n');
            }
            out
        });

        let waited = coding_agent::await_turn(child.wait(), coding_agent::turn_timeout()).await;
        let status = match waited {
            Ok(Ok(status)) => status,
            Ok(Err(e)) => {
                return Err(ProviderError::ExecutionError(format!(
                    "waiting for `claude` failed: {e}"
                )))
            }
            Err(elapsed) => {
                let _ = child.start_kill();
                return Err(ProviderError::ExecutionError(format!(
                    "`claude` did not finish within {}s and was stopped",
                    elapsed.duration().as_secs()
                )));
            }
        };

        let lines = stdout_task.await.unwrap_or_default();
        let errors = stderr_task.await.unwrap_or_default();
        Ok((lines, errors, status))
    }

    /// Parse the result object emitted by either JSON output mode.
    fn parse_result_object(
        &self,
        model: &str,
        lines: &[String],
        stderr: &str,
        status: std::process::ExitStatus,
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        // `system/init` may precede the result object when the CLI emits startup
        // frames, so scan rather than assuming a single line.
        let mut result: Option<Value> = None;
        let mut api_key_source: Option<String> = None;
        let mut retry_category: Option<String> = None;

        for line in lines {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match v.get("type").and_then(Value::as_str) {
                Some("system") => match v.get("subtype").and_then(Value::as_str) {
                    Some("init") => {
                        api_key_source = v
                            .get("apiKeySource")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    Some("api_retry") => {
                        retry_category = v.get("error").and_then(Value::as_str).map(str::to_string);
                    }
                    _ => {}
                },
                Some("result") => result = Some(v),
                _ => {}
            }
        }

        Self::assert_subscription_auth(api_key_source.as_deref())?;

        let Some(result) = result else {
            let detail = if stderr.trim().is_empty() {
                format!("`claude` produced no result (exit {:?})", status.code())
            } else {
                format!(
                    "`claude` produced no result (exit {:?}): {}",
                    status.code(),
                    stderr.trim()
                )
            };
            return Err(Self::classify(retry_category.as_deref(), detail));
        };

        if result.get("is_error").and_then(Value::as_bool) == Some(true) {
            // Through `unwrap_json_error`, exactly as `claude_stream`'s terminal
            // frame is: `result` carries the vendor's own text, usually a
            // sentence but sometimes the upstream API's JSON body verbatim.
            // Unwrapping is a no-op on the sentence and is what keeps the
            // envelope out of the chat. Both surfaces read it the same way, so
            // a streamed turn and a blocking one cannot say different things
            // about the same failure.
            let detail = result
                .get("result")
                .and_then(Value::as_str)
                .map(super::coding_agent::unwrap_json_error)
                .or_else(|| Some(stderr.trim().to_string()))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "`claude` reported an error".into());
            let detail = format!("{detail}{}", self.failure_hint(model));
            let category = result
                .get("subtype")
                .and_then(Value::as_str)
                .or(retry_category.as_deref());
            return Err(Self::classify(category, detail));
        }

        let text = result
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if text.trim().is_empty() {
            return Err(ProviderError::RequestFailed(format!(
                "`claude` returned an empty response{}",
                self.failure_hint(model)
            )));
        }

        // The blocking path sees no per-request frames, so the gauge comes from
        // the frame alone; see `claude_stream::terminal_usage` for why it is
        // not the `result.usage` sum.
        let usage = claude_stream::terminal_usage(&result, None);
        let message = Message::new(
            Role::Assistant,
            chrono::Utc::now().timestamp(),
            vec![MessageContent::text(text)],
        );

        // The provider field must be set, or the usage row is attributed by model
        // name and `canonical_model_pricing` invents a per-token price for a run
        // that billed a subscription — the exact failure
        // `pricing::blocks_fallback_pricing` exists to prevent, reached by a
        // different route.
        let mut provider_usage = ProviderUsage::new(model.to_string(), usage);
        provider_usage.provider = Some(KIND.provider_id().to_string());
        Ok((message, provider_usage))
    }
}

/// Write this turn's bridge configuration to a private file, if there is a bridge.
///
/// A file rather than an inline `--mcp-config` JSON string, even though the CLI
/// accepts both: the URL carries the turn's capability nonce, and argv is readable
/// by any process running as the same user. `NamedTempFile` creates it 0600.
///
/// Forward whatever the Anthropic decoder can produce **without waiting**.
///
/// Called immediately before a tool card is emitted, so the prose that preceded
/// the call is already in the transcript when the card lands. `now_or_never`
/// rather than `await` is the whole point: the decoder's stream only ends when
/// its input channel closes, so awaiting it here would deadlock the reader
/// against a child that has not finished the turn. An item the decoder is not
/// ready to yield is simply picked up at the next flush point, which delays it
/// but cannot reorder it.
///
/// Returns `false` once the consumer has dropped the stream, which is the
/// reader's signal to stop and let the child be reaped.
fn drain_ready<S>(
    decoded: &mut std::pin::Pin<Box<S>>,
    out: &tokio::sync::mpsc::UnboundedSender<Result<ProviderStreamItem, ProviderError>>,
) -> bool
where
    S: futures::Stream<Item = anyhow::Result<ProviderStreamItem>>,
{
    use futures::FutureExt;
    while let Some(ready) = futures::StreamExt::next(decoded).now_or_never() {
        let Some(item) = ready else {
            // The decoder ended; nothing further will come from it.
            return true;
        };
        let item = item.map_err(|e| ProviderError::RequestFailed(e.to_string()));
        if out.send(item).is_err() {
            return false;
        }
    }
    true
}

/// Accumulated arguments for one in-flight tool call, plus the throttle that
/// decides when the growing preview is worth another frame.
///
/// ⚠ **Never emit one of these per delta.** Anthropic sends an
/// `input_json_delta` every few tokens, and each notification carries the whole
/// argument string accumulated so far — so a per-delta emit is quadratic in the
/// argument size. A bridged `text_editor` write of a 60 KB file would push tens
/// of megabytes through an unbounded channel and out over SSE, to redraw a
/// preview the card truncates anyway. The shared Anthropic decoder throttles for
/// exactly this reason (`formats/anthropic.rs`), and this mirrors its policy so
/// the two paths cost the same.
#[derive(Default)]
struct PendingArgs {
    /// The display name, remembered from `content_block_start`.
    ///
    /// Carried on EVERY preview, not just the first. The shared Anthropic
    /// decoder does the same (`formats/anthropic.rs` repeats `name.clone()` on
    /// each throttled update), and a consumer that renders each notification as
    /// a line — the CLI does, as `[tool] <name> …` — prints a blank one without
    /// it. Measured against a live turn: three `[tool]  …` lines with no name.
    name: String,
    text: String,
    /// Length at the last emit, for the size trigger.
    emitted_len: usize,
    /// When the last emit happened, for the time trigger. `None` until the
    /// first, so the first delta always produces a preview.
    emitted_at: Option<std::time::Instant>,
}

impl PendingArgs {
    /// The snapshot to send now, or `None` if it is too soon.
    fn take_due_snapshot(&mut self) -> Option<String> {
        let due_by_size = self.text.len().saturating_sub(self.emitted_len) >= PENDING_ARGS_CHARS;
        let due_by_time = self
            .emitted_at
            .map(|t| t.elapsed() >= PENDING_ARGS_INTERVAL)
            .unwrap_or(true);
        if !due_by_size && !due_by_time {
            return None;
        }
        self.emitted_len = self.text.len();
        self.emitted_at = Some(std::time::Instant::now());
        Some(self.text.clone())
    }
}

/// Minimum wall-clock gap between two partial-argument previews for one call.
const PENDING_ARGS_INTERVAL: Duration = Duration::from_millis(200);
/// …or this many newly accumulated characters, whichever comes first.
const PENDING_ARGS_CHARS: usize = 200;

/// Turn one diverted `tool_use` event into what the GUI draws.
///
/// The lifecycle mirrors an API provider's exactly, which is the point — the
/// same `ToolCallWithResponse` card, the same status progression:
///
/// * `Opened` → a `PendingToolCall`, so the skeleton card appears the moment the
///   tool's name is known, before its arguments have finished arriving;
/// * `ArgsDelta` → the same pending card with the arguments so far;
/// * `Call` → the authoritative **marked** `ToolRequest`, which replaces the
///   skeleton (the store matches on the call id) and shows the card as running;
/// * `Result` → the **marked** `ToolResponse`, which settles the card green or
///   red and fills in what the tool returned.
///
/// Every message minted here is marked [`mirror::Execution::Bridged`]: the call
/// reached Biorouter over the tool bridge and ran behind its inspectors,
/// permission mode, `.biorouterignore`, vault and privacy Gate C. The mark is
/// what stops the agent loop dispatching it a second time.
///
/// `bridge_url` is this turn's bridge, whose grant kept Biorouter's own result
/// for each call: the `Result` arm stores that rather than Claude Code's echo,
/// which has lost every annotation (QA-E F4 — see
/// [`mirror::stored_bridged_result`]).
fn emit_tool_event(
    event: claude_stream::ToolBlockEvent,
    partial_args: &mut std::collections::HashMap<String, PendingArgs>,
    out: &tokio::sync::mpsc::UnboundedSender<Result<ProviderStreamItem, ProviderError>>,
    bridge_url: Option<&str>,
) -> bool {
    let send = |item: ProviderStreamItem| out.send(Ok(item)).is_ok();

    match event {
        claude_stream::ToolBlockEvent::Opened { id, name, .. } => {
            let display = mirror::display_tool_name(&name).to_string();
            partial_args.insert(
                id.clone(),
                PendingArgs {
                    name: display.clone(),
                    ..PendingArgs::default()
                },
            );
            send((
                None,
                None,
                Some(PendingToolCall {
                    id,
                    name: display,
                    partial_args: None,
                }),
            ))
        }
        claude_stream::ToolBlockEvent::ArgsDelta {
            id, partial_json, ..
        } => {
            let buffered = partial_args.entry(id.clone()).or_default();
            buffered.text.push_str(&partial_json);
            // Throttled, never per delta — see `PendingArgs`.
            let name = buffered.name.clone();
            match buffered.take_due_snapshot() {
                Some(snapshot) => send((
                    None,
                    None,
                    Some(PendingToolCall {
                        id,
                        name,
                        partial_args: Some(snapshot),
                    }),
                )),
                None => true,
            }
        }
        claude_stream::ToolBlockEvent::Closed { .. } => true,
        claude_stream::ToolBlockEvent::Call { calls, .. } => {
            for call in calls {
                partial_args.remove(&call.id);
                let message = mirror::request_message(
                    &call.id,
                    &call.name,
                    call.input,
                    mirror::Execution::Bridged,
                );
                if !send((Some(message), None, None)) {
                    return false;
                }
            }
            true
        }
        claude_stream::ToolBlockEvent::Result { results } => {
            for result in results {
                let message = match mirror::stored_bridged_result(
                    bridge_url,
                    &result.tool_use_id,
                    &result.content,
                    result.is_error,
                ) {
                    Some(recorded) => mirror::response_message_with_result(
                        &result.tool_use_id,
                        recorded,
                        mirror::Execution::Bridged,
                    ),
                    None => mirror::response_message(
                        &result.tool_use_id,
                        mirror::content_from_value(&result.content),
                        result.is_error,
                        mirror::Execution::Bridged,
                    ),
                };
                if !send((Some(message), None, None)) {
                    return false;
                }
            }
            true
        }
    }
}

/// The binary and profile a turn ran on.
#[derive(Clone, Debug)]
struct TurnBinary {
    command: PathBuf,
    profile_home: Option<PathBuf>,
}

impl TurnBinary {
    /// The failure hint for `model`; see [`hint_for`].
    fn hint(&self, model: &str) -> String {
        hint_for(&self.command, self.profile_home.as_deref(), model)
    }

    /// A turn that failed on its account marks this binary's model list stale,
    /// so the next read asks the CLI again rather than serve a list from
    /// before a sign-out or a plan change.
    fn after_turn(&self, outcome: Result<(), &ProviderError>) {
        if matches!(outcome, Err(ProviderError::Authentication(_))) {
            catalog::invalidate_for(KIND, self.profile_home.as_deref());
        }
    }
}

/// Everything the stdout pump owns for the length of one turn.
///
/// A struct rather than six positional arguments because every one of these
/// is load-bearing for a *different* reason, and a positional list invites
/// dropping one: the child must be owned here so aborting the task reaps it,
/// and the bridge config file must be owned here because dropping the
/// `NamedTempFile` deletes the MCP configuration out from under a child that
/// is still starting.
struct PumpInputs {
    child: tokio::process::Child,
    bridge_config: Option<tempfile::NamedTempFile>,
    /// Owned here for the same reason as `bridge_config`: the child reads the
    /// system prompt from this path after it starts, and dropping the
    /// `NamedTempFile` would delete it out from under that read.
    system_prompt_file: Option<tempfile::NamedTempFile>,
    stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
    stderr_task: tokio::task::JoinHandle<String>,
    initial_prompt: transcript::Prompt,
    steering: Option<ProviderSteerReceiver>,
    model_name: String,
    /// Which binary and profile ran the turn, for a failure's model hint and
    /// for marking that binary's model list stale when the turn fails on its
    /// account or its model.
    turn_binary: TurnBinary,
    /// Captured when the stream is built: the task-local is gone by the time
    /// this task reads frames.
    bridge_url: Option<String>,
    out_tx: tokio::sync::mpsc::UnboundedSender<Result<ProviderStreamItem, ProviderError>>,
}

enum ClaudePumpInput {
    Output(std::io::Result<Option<String>>),
    Steer(Option<ProviderSteerRequest>),
    Timeout(Duration),
}

async fn next_claude_pump_input(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    steering: &mut Option<ProviderSteerReceiver>,
    deadline: Option<(tokio::time::Instant, Duration)>,
) -> ClaudePumpInput {
    tokio::select! {
        line = lines.next_line() => ClaudePumpInput::Output(line),
        request = async {
            match steering.as_mut() {
                Some(steering) => steering.recv().await,
                None => std::future::pending().await,
            }
        } => ClaudePumpInput::Steer(request),
        duration = async {
            match deadline {
                Some((deadline, duration)) => {
                    tokio::time::sleep_until(deadline).await;
                    duration
                }
                None => std::future::pending().await,
            }
        } => ClaudePumpInput::Timeout(duration),
    }
}

async fn write_claude_user_message(
    stdin: &mut tokio::process::ChildStdin,
    text: &str,
) -> Result<(), ProviderError> {
    write_claude_line(stdin, encode_claude_user_message(serde_json::json!(text))?).await
}

fn encode_claude_prompt(prompt: &transcript::Prompt) -> Result<Vec<u8>, ProviderError> {
    let content = if prompt.images.is_empty() {
        serde_json::json!(prompt.text)
    } else {
        let mut content = vec![serde_json::json!({ "type": "text", "text": prompt.text })];
        content.extend(prompt.images.iter().map(|image| {
            serde_json::json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": image.mime_type,
                    "data": image.data,
                }
            })
        }));
        Value::Array(content)
    };
    encode_claude_user_message(content)
}

fn encode_claude_completion_input(prompt: &transcript::Prompt) -> Result<Vec<u8>, ProviderError> {
    if prompt.images.is_empty() {
        return Ok(prompt.text.as_bytes().to_vec());
    }
    encode_claude_prompt(prompt)
}

fn encode_claude_user_message(content: Value) -> Result<Vec<u8>, ProviderError> {
    let message = serde_json::json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": content,
        },
        "parent_tool_use_id": null,
    });
    let mut line = serde_json::to_vec(&message)
        .map_err(|e| ProviderError::ExecutionError(format!("encoding Claude input failed: {e}")))?;
    line.push(b'\n');
    Ok(line)
}

async fn write_claude_line(
    stdin: &mut tokio::process::ChildStdin,
    line: Vec<u8>,
) -> Result<(), ProviderError> {
    stdin.write_all(&line).await.map_err(|e| {
        ProviderError::ExecutionError(format!("writing to the running `claude` turn failed: {e}"))
    })?;
    stdin.flush().await.map_err(|e| {
        ProviderError::ExecutionError(format!("flushing the running `claude` turn failed: {e}"))
    })
}

enum ClaudeLineOutcome {
    Line(String),
    Continue,
    Stop,
    SteerWritten(ProviderSteerRequest),
    Failure {
        error: ProviderError,
        kill_child: bool,
    },
}

async fn next_claude_line(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    steering: &mut Option<ProviderSteerReceiver>,
    stdin: &mut tokio::process::ChildStdin,
    deadline: Option<(tokio::time::Instant, Duration)>,
) -> ClaudeLineOutcome {
    match next_claude_pump_input(lines, steering, deadline).await {
        ClaudePumpInput::Timeout(duration) => ClaudeLineOutcome::Failure {
            error: ProviderError::ExecutionError(format!(
                "`claude` did not finish within {}s and was stopped",
                duration.as_secs()
            )),
            kill_child: true,
        },
        ClaudePumpInput::Output(Ok(Some(line))) => ClaudeLineOutcome::Line(line),
        ClaudePumpInput::Output(Ok(None)) => ClaudeLineOutcome::Stop,
        ClaudePumpInput::Output(Err(error)) => ClaudeLineOutcome::Failure {
            error: ProviderError::ExecutionError(format!(
                "reading `claude` output failed: {error}"
            )),
            kill_child: false,
        },
        ClaudePumpInput::Steer(None) => {
            *steering = None;
            ClaudeLineOutcome::Continue
        }
        ClaudePumpInput::Steer(Some(request)) => {
            match write_claude_user_message(stdin, request.text()).await {
                Ok(()) => ClaudeLineOutcome::SteerWritten(request),
                Err(error) => {
                    let detail = error.to_string();
                    request.reject(error);
                    ClaudeLineOutcome::Failure {
                        error: ProviderError::ExecutionError(detail),
                        kill_child: true,
                    }
                }
            }
        }
    }
}

enum ClaudeFrameOutcome {
    Continue,
    ConsumerClosed,
    Terminal(Result<ProviderUsage, ProviderError>),
    RejectAuthentication(ProviderError),
}

fn route_claude_frame<S>(
    frame: claude_stream::RoutedFrame,
    line_tx: &tokio::sync::mpsc::UnboundedSender<anyhow::Result<String>>,
    decoded: &mut std::pin::Pin<Box<S>>,
    partial_args: &mut std::collections::HashMap<String, PendingArgs>,
    model_name: &str,
    out_tx: &tokio::sync::mpsc::UnboundedSender<Result<ProviderStreamItem, ProviderError>>,
    bridge_url: Option<&str>,
) -> ClaudeFrameOutcome
where
    S: futures::Stream<Item = anyhow::Result<ProviderStreamItem>>,
{
    match frame {
        claude_stream::RoutedFrame::AnthropicEvent(data) => {
            if line_tx.send(Ok(data)).is_err() || !drain_ready(decoded, out_tx) {
                ClaudeFrameOutcome::ConsumerClosed
            } else {
                ClaudeFrameOutcome::Continue
            }
        }
        claude_stream::RoutedFrame::Tool(event) => {
            // Everything the decoder already produced belongs before this card.
            if !drain_ready(decoded, out_tx)
                || !emit_tool_event(event, partial_args, out_tx, bridge_url)
            {
                ClaudeFrameOutcome::ConsumerClosed
            } else {
                ClaudeFrameOutcome::Continue
            }
        }
        claude_stream::RoutedFrame::Init { api_key_source } => {
            match ClaudeCodeProvider::assert_subscription_auth(api_key_source.as_deref()) {
                Ok(()) => ClaudeFrameOutcome::Continue,
                Err(error) => ClaudeFrameOutcome::RejectAuthentication(error),
            }
        }
        claude_stream::RoutedFrame::UserReplay(_) => ClaudeFrameOutcome::Continue,
        claude_stream::RoutedFrame::Terminal(frame) => {
            let terminal = match frame.error {
                Some(err) => Err(ClaudeCodeProvider::classify(
                    err.category.as_deref(),
                    err.detail,
                )),
                None => {
                    let mut usage = ProviderUsage::new(model_name.to_string(), frame.usage);
                    usage.provider = Some(KIND.provider_id().to_string());
                    // The terminal frame owns the finish reason. Inner requests
                    // may report `max_tokens`, but the child already handled
                    // their continuation; propagating one would make Biorouter
                    // launch another whole child turn after this one completed.
                    usage.finish_reason = Some("stop".to_string());
                    Ok(usage)
                }
            };
            ClaudeFrameOutcome::Terminal(terminal)
        }
        claude_stream::RoutedFrame::Ignored => ClaudeFrameOutcome::Continue,
    }
}

enum ClaudeLoopOutcome {
    Continue,
    Stop(Option<Result<ProviderUsage, ProviderError>>),
    Kill(ProviderError),
}

struct ClaudeFrameContext<'a, S> {
    pending_steers: &'a mut std::collections::VecDeque<ProviderSteerRequest>,
    line_tx: &'a tokio::sync::mpsc::UnboundedSender<anyhow::Result<String>>,
    decoded: &'a mut std::pin::Pin<Box<S>>,
    partial_args: &'a mut std::collections::HashMap<String, PendingArgs>,
    model_name: &'a str,
    out_tx: &'a tokio::sync::mpsc::UnboundedSender<Result<ProviderStreamItem, ProviderError>>,
    completed_usage: &'a mut Option<ProviderUsage>,
    bridge_url: Option<&'a str>,
}

fn apply_claude_frame<S>(
    frame: claude_stream::RoutedFrame,
    context: &mut ClaudeFrameContext<'_, S>,
) -> ClaudeLoopOutcome
where
    S: futures::Stream<Item = anyhow::Result<ProviderStreamItem>>,
{
    if let claude_stream::RoutedFrame::UserReplay(text) = &frame {
        if context
            .pending_steers
            .front()
            .is_some_and(|request| request.text() == text)
        {
            if let Some(request) = context.pending_steers.pop_front() {
                request.acknowledge();
            }
        }
        return ClaudeLoopOutcome::Continue;
    }

    match route_claude_frame(
        frame,
        context.line_tx,
        context.decoded,
        context.partial_args,
        context.model_name,
        context.out_tx,
        context.bridge_url,
    ) {
        ClaudeFrameOutcome::Continue => ClaudeLoopOutcome::Continue,
        ClaudeFrameOutcome::ConsumerClosed => ClaudeLoopOutcome::Stop(None),
        ClaudeFrameOutcome::Terminal(Ok(usage)) => {
            *context.completed_usage = Some(match context.completed_usage.take() {
                Some(previous) => {
                    // A steered run bills every `result`, but its context is the
                    // latest one's: `combine_with` adds `total_tokens` too, which
                    // would put two whole contexts on the gauge.
                    let mut combined = previous.combine_with(&usage);
                    combined.usage.total_tokens = usage.usage.total_tokens;
                    combined
                }
                None => usage,
            });
            // D15: the turn is over at a `result` once every steer written into it
            // has been replayed — NOT after one `result` per steer. Measured on
            // `claude` 2.1.266 (2026-09-14): a steer written while the model is
            // generating plain text is queued, and the CLI answers it as its OWN
            // turn with its own `result` (replay lands after the first result);
            // but a steer written while a tool is running is FOLDED into the
            // running turn — replayed beside the tool result — and the CLI
            // emits exactly ONE `result`. Counting one per steer waited forever
            // for a second `result` from a CLI that was waiting on stdin, and
            // the turn hung with the composer spinning (`turn_timeout` is
            // opt-in). An unreplayed steer at a `result` is still owed its own
            // turn, which the first case shows arrives.
            if context.pending_steers.is_empty() {
                ClaudeLoopOutcome::Stop(context.completed_usage.take().map(Ok))
            } else {
                ClaudeLoopOutcome::Continue
            }
        }
        ClaudeFrameOutcome::Terminal(Err(error)) => ClaudeLoopOutcome::Stop(Some(Err(error))),
        ClaudeFrameOutcome::RejectAuthentication(error) => ClaudeLoopOutcome::Kill(error),
    }
}

/// Read the child's stdout to the end of the turn, emitting stream items.
///
/// Owns the child, so aborting this task drops it and `kill_on_drop(true)`
/// reaps it — which is how a cancelled turn stops a `claude` that would
/// otherwise keep spending the user's own subscription quota.
async fn pump_claude_stdout(inputs: PumpInputs) {
    let PumpInputs {
        child,
        bridge_config,
        system_prompt_file,
        mut stdin,
        stdout,
        stderr_task,
        initial_prompt,
        mut steering,
        model_name,
        turn_binary,
        bridge_url,
        out_tx,
    } = inputs;
    let (line_tx, line_rx) = tokio::sync::mpsc::unbounded_channel::<anyhow::Result<String>>();
    // Moved in so they live exactly as long as the read loop: the child
    // (rule 2) and the bridge config file, whose deletion on drop would
    // pull the MCP configuration out from under a child that is still
    // starting.
    let _bridge_config = bridge_config;
    // Same rule: the child reads `--system-prompt-file` after it starts.
    let _system_prompt_file = system_prompt_file;
    let mut child = child;
    let mut router = claude_stream::ClaudeStreamRouter::new();
    let mut lines = BufReader::new(stdout).lines();
    let mut decoded = Box::pin(
        crate::providers::formats::anthropic::response_to_streaming_message(
            tokio_stream::wrappers::UnboundedReceiverStream::new(line_rx),
        ),
    );
    // Partial arguments per in-flight call, so the skeleton card can show them
    // arriving — with the throttle that makes showing them affordable. See
    // `PendingArgs`.
    let mut partial_args: std::collections::HashMap<String, PendingArgs> =
        std::collections::HashMap::new();

    let deadline = coding_agent::turn_timeout()
        .map(|duration| (tokio::time::Instant::now() + duration, duration));
    let mut terminal: Option<Result<ProviderUsage, ProviderError>> = None;
    let mut completed_usage: Option<ProviderUsage> = None;
    let mut pending_steers = std::collections::VecDeque::new();

    let initial_line = encode_claude_prompt(&initial_prompt);
    if let Err(error) = match initial_line {
        Ok(line) => write_claude_line(&mut stdin, line).await,
        Err(error) => Err(error),
    } {
        let _ = child.start_kill();
        let _ = out_tx.send(Err(error));
        return;
    }

    loop {
        let line = match next_claude_line(&mut lines, &mut steering, &mut stdin, deadline).await {
            ClaudeLineOutcome::Line(line) => line,
            ClaudeLineOutcome::Continue => continue,
            ClaudeLineOutcome::Stop => break,
            ClaudeLineOutcome::SteerWritten(request) => {
                pending_steers.push_back(request);
                continue;
            }
            ClaudeLineOutcome::Failure { error, kill_child } => {
                if kill_child {
                    let _ = child.start_kill();
                }
                terminal = Some(Err(error));
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }

        let mut context = ClaudeFrameContext {
            pending_steers: &mut pending_steers,
            line_tx: &line_tx,
            decoded: &mut decoded,
            partial_args: &mut partial_args,
            model_name: &model_name,
            out_tx: &out_tx,
            completed_usage: &mut completed_usage,
            bridge_url: bridge_url.as_deref(),
        };
        match apply_claude_frame(router.push_line(&line), &mut context) {
            ClaudeLoopOutcome::Continue => {}
            ClaudeLoopOutcome::Stop(result) => {
                terminal = result;
                break;
            }
            ClaudeLoopOutcome::Kill(error) => {
                let _ = child.start_kill();
                terminal = Some(Err(error));
                break;
            }
        }
    }

    drop(stdin);

    // Closing the line channel ends the decoder stream; draining it to
    // completion is what flushes any text still buffered inside it.
    drop(line_tx);
    while let Some(item) = futures::StreamExt::next(&mut decoded).await {
        let item = item.map_err(|e| ProviderError::RequestFailed(e.to_string()));
        if out_tx.send(item).is_err() {
            return;
        }
    }

    // The authoritative usage (and any failure) goes last, so it is the
    // snapshot the agent keeps.
    let terminal = resolve_terminal(terminal, stderr_task, &turn_binary, &model_name).await;
    turn_binary.after_turn(terminal.as_ref().map(|_| ()));
    let _ = out_tx.send(terminal.map(|usage| (None, Some(usage), None)));
}

/// Settle what the turn ended as, once the child's stdout has closed.
///
/// Split out so the pump stays under the per-function line budget the repo
/// enforces (`scripts/clippy-lint.sh` runs a `too_many_lines` baseline, and the
/// fix for growing past it is to extract rather than to widen the baseline).
async fn resolve_terminal(
    terminal: Option<Result<ProviderUsage, ProviderError>>,
    stderr_task: tokio::task::JoinHandle<String>,
    turn_binary: &TurnBinary,
    model: &str,
) -> Result<ProviderUsage, ProviderError> {
    match terminal {
        Some(terminal) => terminal,
        // stdout closed without a `result` frame. stderr is the only explanation
        // a silent child leaves behind, so it is worth waiting for here — and
        // only here, because on every other path it would just delay the answer.
        None => {
            let detail = stderr_task.await.unwrap_or_default();
            let detail = detail.trim();
            let base = if detail.is_empty() {
                "`claude` produced no result".to_string()
            } else {
                format!("`claude` produced no result: {detail}")
            };
            // The most anonymous failure this provider has — a child that said
            // nothing at all — so it is the one that most needs the model named.
            Err(ProviderError::RequestFailed(format!(
                "{base}{}",
                turn_binary.hint(model)
            )))
        }
    }
}

/// `Ok(None)` means this turn has no bridge — a CLI process with no HTTP server, or
/// an agent that did not establish one. The child then runs with no tools at all,
/// which is the correct degradation rather than an error.
/// The exact text Claude Code receives as its system prompt.
///
/// One definition, because it must be byte-identical whether it travels in
/// `argv` or in a file — otherwise the two transports would quietly configure
/// the child differently and only the large-prompt path would carry the notice.
fn full_system_prompt(system: &str) -> String {
    format!(
        "{system}{}",
        coding_agent::native_tools_notice(bridge::active_bridge_url().as_deref())
    )
}

/// Above this many characters, the system prompt travels in a file instead of
/// in `argv`.
///
/// ⚠ **Windows caps a whole command line at 32,767 characters** (`CreateProcess`
/// `lpCommandLine`), and a failure reads `The filename or extension is too long.
/// (os error 206)` — which names neither the argument nor the real limit. A
/// realistic system prompt plus the native-tools notice passes that on a session
/// with a normal number of tools loaded, so `--system-prompt` in `argv` is not
/// merely fragile there, it is unusable.
///
/// The threshold sits well below the cap because the prompt is only part of the
/// line: the model name, the MCP config path, the isolation flags and the
/// tools notice all share the budget.
const SYSTEM_PROMPT_ARGV_LIMIT: usize = 8_192;

/// Should this system prompt travel in a file rather than in `argv`?
///
/// ⚠ Deliberately **not** "always use the file". `--system-prompt-file` is a
/// newer flag than `--system-prompt`, so a user on an older `claude` would get
/// "unknown option" on every turn — trading a bug that bites large prompts for
/// one that bites all of them. Below the threshold the long-proven inline form
/// is kept; above it, `argv` would fail anyway, so the file is strictly better.
///
/// Off Windows the cap is `ARG_MAX`, which is megabytes, so nothing changes
/// there.
fn system_prompt_goes_in_a_file(system: &str) -> bool {
    cfg!(windows) && system.len() > SYSTEM_PROMPT_ARGV_LIMIT
}

/// Write the system prompt to a temp file when it is too large for `argv`.
///
/// Owned by the caller for exactly as long as the child runs — dropping a
/// `NamedTempFile` deletes it, and a child that has not read it yet then starts
/// without a system prompt. This is the same rule, and the same failure, as
/// [`bridge_mcp_config`].
fn system_prompt_file(system: &str) -> Result<Option<tempfile::NamedTempFile>, ProviderError> {
    if !system_prompt_goes_in_a_file(system) {
        return Ok(None);
    }
    let mut file = tempfile::Builder::new()
        .prefix("biorouter-system-")
        .suffix(".txt")
        .tempfile()
        .map_err(|e| {
            ProviderError::ExecutionError(format!("could not write the system prompt: {e}"))
        })?;
    use std::io::Write;
    file.write_all(system.as_bytes()).map_err(|e| {
        ProviderError::ExecutionError(format!("could not write the system prompt: {e}"))
    })?;
    file.flush().map_err(|e| {
        ProviderError::ExecutionError(format!("could not write the system prompt: {e}"))
    })?;
    Ok(Some(file))
}

fn bridge_mcp_config() -> Result<Option<tempfile::NamedTempFile>, ProviderError> {
    let Some(url) = bridge::active_bridge_url() else {
        return Ok(None);
    };
    // #110: `timeout` is the per-server **millisecond** hard wall clock Claude
    // Code applies to one `tools/call`. Its default killed every bridged call at
    // ~60 s, which turned `workspace_watch`'s then advertised 600-second wait — and
    // any other slow Biorouter tool — into "The operation timed out": a
    // transport failure the model may retry, rather than the partial answer the
    // handler was about to return. The CLI's own help is explicit that progress
    // notifications do not extend it, so raising it is the only lever.
    let body = serde_json::json!({
        "mcpServers": {
            "biorouter": {
                "type": "http",
                "url": url,
                "timeout": bridge::child_tool_call_timeout_millis(),
            }
        }
    });

    let mut file = tempfile::Builder::new()
        .prefix("biorouter-bridge-")
        .suffix(".json")
        .tempfile()
        .map_err(|e| {
            ProviderError::ExecutionError(format!("could not write the tool bridge config: {e}"))
        })?;
    use std::io::Write;
    file.write_all(body.to_string().as_bytes()).map_err(|e| {
        ProviderError::ExecutionError(format!("could not write the tool bridge config: {e}"))
    })?;
    file.flush().map_err(|e| {
        ProviderError::ExecutionError(format!("could not write the tool bridge config: {e}"))
    })?;
    Ok(Some(file))
}

impl ClaudeCodeProvider {
    async fn stream_inner(
        &self,
        system: &str,
        messages: &[Message],
        steering: Option<ProviderSteerReceiver>,
    ) -> Result<MessageStream, ProviderError> {
        let prompt = transcript::flatten_with_images(messages).ok_or_else(|| {
            ProviderError::RequestFailed(
                "there is no user message for `claude` to answer".to_string(),
            )
        })?;

        let bridge_config = bridge_mcp_config()?;
        let bridge_url = bridge::active_bridge_url();
        let model_config = self.model.clone();
        let model_name = model_config.model_name.clone();

        // Held for the child's lifetime beside `bridge_config`, and for the same
        // reason: dropping a `NamedTempFile` deletes it, and a child that has
        // not read it yet would start with no system prompt at all.
        let system_file = system_prompt_file(&full_system_prompt(system))?;

        let mut cmd = self.command_for(
            &model_config,
            system,
            "stream-json",
            bridge_config.as_ref().map(|f| f.path()),
            system_file.as_ref().map(|f| f.path()),
        );
        cmd.arg("--input-format");
        cmd.arg("stream-json");
        cmd.arg("--include-partial-messages");
        cmd.arg("--verbose");
        if steering.is_some() {
            cmd.arg("--replay-user-messages");
        }
        cmd.kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|e| {
            ProviderError::ExecutionError(format!(
                "could not start `{}`: {e}",
                self.command.display()
            ))
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            ProviderError::ExecutionError("could not capture claude stdin".into())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            ProviderError::ExecutionError("could not capture claude stdout".into())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            ProviderError::ExecutionError("could not capture claude stderr".into())
        })?;

        let stderr_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut out = String::new();
            while let Ok(Some(line)) = lines.next_line().await {
                out.push_str(&line);
                out.push('\n');
            }
            out
        });

        let (out_tx, out_rx) =
            tokio::sync::mpsc::unbounded_channel::<Result<ProviderStreamItem, ProviderError>>();
        let reader = tokio::spawn(pump_claude_stdout(PumpInputs {
            child,
            bridge_config,
            system_prompt_file: system_file,
            stdin,
            stdout,
            stderr_task,
            initial_prompt: prompt,
            steering,
            model_name,
            turn_binary: self.turn_binary(),
            bridge_url,
            out_tx,
        }));

        let guard = coding_agent::AbortOnDrop(reader.abort_handle());
        let stream = async_stream::try_stream! {
            let _guard = guard;
            let mut out_rx = out_rx;
            while let Some(item) = out_rx.recv().await {
                yield item?;
            }
        };

        Ok(Box::pin(stream))
    }
}

#[async_trait]
impl Provider for ClaudeCodeProvider {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::with_models(
            KIND.provider_id(),
            KIND.display_name(),
            "Uses the Claude subscription you are already signed in to, through your own \
             installed `claude` command. No API key. Requires Anthropic's Claude Code CLI to be \
             installed and signed in.",
            CLAUDE_CODE_DEFAULT_MODEL,
            known_models(),
            CLAUDE_CODE_DOC_URL,
            vec![ConfigKey::new(
                KIND.command_config_key(),
                true,
                false,
                Some(KIND.default_command()),
            )],
        )
        .with_unlisted_models()
        // The picker is the CLI's own list (`model_list`), read through the
        // shared catalog; the list above is the bundled fallback.
        .with_live_model_catalogue()
        // Public, and NOT `runs_locally`. The subprocess is local; the inference
        // is Anthropic's. Getting this wrong would forge a private badge and let
        // the bind gate attach this provider to a session holding clinical data —
        // which a consumer subscription has no BAA to receive. Both values are
        // the trait defaults, restated here so the decision is visible.
        .with_tier(crate::privacy::ProviderTier::Public)
    }

    fn get_name(&self) -> &str {
        &self.name
    }

    fn restore_binding(&self) -> ProviderRestoreBinding {
        ProviderRestoreBinding::ClaudeCode {
            model: super::provider_binding::model_without_restore_marker(self.model.clone()),
            command: AbsoluteCommandPath::from_resolved(self.command.clone()),
        }
    }

    fn get_model_config(&self) -> ModelConfig {
        self.with_claude_window(self.model.clone())
    }

    async fn complete_with_model(
        &self,
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        _tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        // Tools are accepted and not forwarded yet. They cannot simply be dropped
        // once the MCP bridge lands, so this is the one seam that changes then.
        let prompt = transcript::flatten_with_images(messages).ok_or_else(|| {
            ProviderError::RequestFailed(
                "there is no user message for `claude` to answer".to_string(),
            )
        })?;

        // The bridge file must outlive the run, so it is bound here rather than
        // inlined: dropping a `NamedTempFile` deletes it, and a child that started
        // a moment later would find no configuration.
        let bridge_config = bridge_mcp_config()?;
        // Bound here for the same reason, and awaited below while still in scope.
        let system_file = system_prompt_file(&full_system_prompt(system))?;
        let cmd = self.completion_command(
            model_config,
            system,
            bridge_config.as_ref().map(|f| f.path()),
            system_file.as_ref().map(|f| f.path()),
            &prompt,
        );
        let (lines, stderr, status) = self.run(cmd, &prompt).await?;
        let result = self.parse_result_object(&model_config.model_name, &lines, &stderr, status);
        self.turn_binary().after_turn(result.as_ref().map(|_| ()));
        result
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_live_steering(&self) -> bool {
        true
    }

    /// Stream one turn: the answer appears as the model writes it.
    ///
    /// # The three rules this obeys, each learned the hard way
    ///
    /// 1. **The bridge URL is read HERE, at construction — never from a poll.**
    ///    `Agent::reply` runs the call that builds this stream inside
    ///    `ACTIVE_BRIDGE_URL.scope(...)`, and that scope is gone by the time the
    ///    returned stream is polled. `bridge_mcp_config()` reads the URL, so it
    ///    must be called before the stream is returned — as must the spawn, since
    ///    the child needs the file. See `coding_agent::bridge`'s module header.
    /// 2. **The child is owned by a task the stream aborts on drop.** Cancelling
    ///    a turn drops the provider stream rather than unwinding it, and a
    ///    detached `claude` would keep burning the user's own subscription quota
    ///    on an answer nobody will read. `AbortOnDrop` aborts the reader, which
    ///    drops the child, which `kill_on_drop(true)` then reaps.
    /// 3. **The optional turn ceiling lives inside the stream.** A turn has no
    ///    wall clock by default: it ends when the child finishes or the user
    ///    cancels. When an operator sets `BIOROUTER_CODING_AGENT_TURN_TIMEOUT_SECS`
    ///    (`coding_agent::turn_timeout`), the pump races that deadline itself,
    ///    because the blocking path's ceiling wraps `child.wait()` in `run`,
    ///    which this path never calls, and the agent loop's cancellation check
    ///    only fires *between* stream items. Without it here the setting would
    ///    silently not apply to a streamed turn.
    ///
    /// Text and thinking are decoded by the Anthropic decoder the API provider
    /// already uses; `claude_stream` diverts every `tool_use` event away from it
    /// first, because that decoder would otherwise mint unmarked `ToolRequest`s
    /// the agent loop would dispatch — a second execution of a call the child
    /// already ran. See `claude_stream`'s module header.
    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        _tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        self.stream_inner(system, messages, None).await
    }

    async fn stream_with_steering(
        &self,
        system: &str,
        messages: &[Message],
        _tools: &[Tool],
        steering: ProviderSteerReceiver,
    ) -> Result<MessageStream, ProviderError> {
        self.stream_inner(system, messages, Some(steering)).await
    }

    /// The CLI's own list through the shared catalog: live, cached, the
    /// previous sign-in's, or the bundled list, in picker order. Nothing is
    /// sent to a model here. Signed out is not an error (the picker shows the
    /// last signed-in or bundled list with a note); an account Biorouter
    /// refuses to bill (an API key) is.
    ///
    /// Spawns, so it must never be called from `from_env`; see
    /// [`discovery`]'s module header.
    async fn fetch_supported_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        let read = self.read_catalog().await;
        if let Some(refusal) = read.refused() {
            return Err(ProviderError::Authentication(refusal.to_string()));
        }
        Ok(Some(read.ids()))
    }

    async fn model_catalogue(&self) -> Result<Option<CatalogRead>, ProviderError> {
        Ok(Some(self.read_catalog().await))
    }

    /// Ask the CLI's credential store whether this provider can run at all,
    /// uncached: `/config/check_provider` and `biorouter configure` must answer
    /// from the CLI as it is now, not from a list the catalog kept. This is
    /// what `fetch_supported_models` did before the list came from the CLI.
    async fn check_credentials(&self) -> Result<(), ProviderError> {
        let availability = match &self.profile_home {
            Some(home) => {
                discovery::probe_resolved(KIND, Some(self.command.clone()), Some(home)).await
            }
            None => discovery::probe(KIND).await,
        };
        if !availability.auth.is_subscription() {
            return Err(coding_agent::unavailable_error(KIND, &availability));
        }
        Ok(())
    }

    /// The CLI's list, unfiltered. The trait's default keeps only ids the
    /// canonical registry knows, which would drop a model the CLI offers
    /// before Biorouter has heard of it.
    async fn fetch_recommended_models(&self) -> Result<Option<Vec<String>>, ProviderError> {
        self.fetch_supported_models().await
    }
}

#[cfg(test)]
mod bridged_result_tests {
    use super::*;
    use rmcp::model::{CallToolResult, Content};

    const DATE: &str = "Thu Sep 11 01:00:00 PDT 2026";

    fn shell_shaped(output: &str) -> CallToolResult {
        CallToolResult::success(vec![
            Content::text(output).with_audience(vec![Role::Assistant]),
            Content::text(output)
                .with_audience(vec![Role::User])
                .with_priority(0.0),
        ])
    }

    /// Feed one `tool_result` frame through the real handler and return the
    /// `ToolResponse` it stored.
    fn store(
        tool_use_id: &str,
        echo: Value,
        is_error: bool,
        bridge_url: Option<&str>,
    ) -> crate::conversation::message::ToolResponse {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut partial_args = std::collections::HashMap::new();
        assert!(emit_tool_event(
            claude_stream::ToolBlockEvent::Result {
                results: vec![claude_stream::ToolResultBlock {
                    tool_use_id: tool_use_id.to_string(),
                    content: echo,
                    is_error,
                    detail: None,
                }],
            },
            &mut partial_args,
            &tx,
            bridge_url,
        ));
        let Ok(Ok((Some(message), _, _))) = rx.try_recv() else {
            panic!("the handler must emit the response message");
        };
        let MessageContent::ToolResponse(response) = &message.content[0] else {
            panic!("expected a tool response");
        };
        assert_eq!(
            mirror::response_execution(response),
            Some(mirror::Execution::Bridged)
        );
        response.clone()
    }

    /// QA-E F4 through the real handler. Claude Code echoes a shell result with
    /// every annotation gone, so storing the echo made "2 results" of one shell
    /// call and put the output twice into the next turn's prompt. What is stored
    /// is the result the bridge kept for that call — both blocks, audiences
    /// intact: one for the model, one for the card.
    #[test]
    fn a_bridged_result_is_stored_as_the_bridge_recorded_it() {
        let recorded = shell_shaped(DATE);
        let lease = bridge::lease_holding_for_test("toolu_F4", recorded.clone());
        // Claude Code 2.1.266's echo of the view the bridge handed it.
        let echo = serde_json::json!([{ "type": "text", "text": DATE }]);

        let stored = store("toolu_F4", echo, false, Some(lease.url()));

        assert_eq!(stored.tool_result.as_ref().ok(), Some(&recorded));
    }

    /// A child that timed out waiting never saw Biorouter's result, and its
    /// card says what it did see.
    #[test]
    fn a_child_that_timed_out_is_stored_as_it_saw_it() {
        let lease = bridge::lease_holding_for_test("toolu_late", shell_shaped(DATE));
        let echo = serde_json::json!("The operation timed out");

        let stored = store("toolu_late", echo, true, Some(lease.url()));

        let result = stored.tool_result.as_ref().expect("a successful transport");
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.content[0].as_text().map(|t| t.text.as_str()),
            Some("The operation timed out")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::effort::ReasoningEffort;

    #[test]
    fn restore_binding_pins_the_resolved_claude_command() {
        let command = std::env::current_exe().unwrap();
        let provider = ClaudeCodeProvider::from_resolved(
            ModelConfig::new_or_fail("claude-sonnet-4-6"),
            AbsoluteCommandPath::new(command.clone()).unwrap(),
        )
        .unwrap();
        let encoded = serde_json::to_value(provider.restore_binding()).unwrap();
        assert_eq!(encoded["kind"], "claude_code");
        assert_eq!(encoded["command"], serde_json::json!(command));
    }

    /// #110: the bridge config must carry the per-call deadline.
    ///
    /// `timeout` is a **millisecond** field that Claude Code's own help calls a
    /// "hard wall-clock limit per call", and its default abandoned every bridged
    /// call at ~60 s — turning `workspace_watch`'s then advertised 600-second wait,
    /// and any other slow Biorouter tool, into "The operation timed out" instead
    /// of the partial result the handler was about to return.
    ///
    /// Asserted here as well as in the live test, because a live test needs a
    /// signed-in CLI and two minutes of a plan's quota: a dropped field should
    /// fail in `cargo test`, not in a user's session.
    #[tokio::test]
    async fn the_bridge_config_carries_the_per_call_deadline() {
        let written = bridge::ACTIVE_BRIDGE_URL
            .scope(
                Some("http://127.0.0.1:9/tool_bridge/deadbeef".to_string()),
                async {
                    let file = bridge_mcp_config()
                        .expect("the config is written")
                        .expect("a bridge URL is in scope");
                    std::fs::read_to_string(file.path()).expect("the config is readable")
                },
            )
            .await;
        let body: serde_json::Value = serde_json::from_str(&written).expect("valid JSON");
        let server = &body["mcpServers"]["biorouter"];
        assert_eq!(server["url"], "http://127.0.0.1:9/tool_bridge/deadbeef");
        assert_eq!(
            server["timeout"],
            bridge::child_tool_call_timeout().as_millis() as u64,
            "milliseconds — Claude Code's unit, not Codex's seconds"
        );
        // The unit is easy to get wrong in the direction that looks fine: 660
        // would be read as two-thirds of a second and abandon every call
        // instantly, which reads as a broken bridge rather than a wrong number.
        assert!(
            server["timeout"].as_u64().unwrap_or(0) > 1000,
            "a value under a second means the unit was confused: {server}"
        );
    }

    /// No bridge means no config file at all — the child then runs tool-less,
    /// which is the correct degradation for a chat turn.
    #[tokio::test]
    async fn no_bridge_url_writes_no_config() {
        let none = bridge::ACTIVE_BRIDGE_URL
            .scope(None, async { bridge_mcp_config().expect("no error") })
            .await;
        assert!(none.is_none());
    }

    fn provider() -> ClaudeCodeProvider {
        ClaudeCodeProvider {
            command: PathBuf::from("/usr/bin/claude"),
            model: ModelConfig::new("claude-sonnet-4-6").unwrap(),
            profile_home: None,
            name: KIND.provider_id().to_string(),
            list_bound: None,
        }
    }

    /// Issue #109. The provider does not forward `_tools`, but the
    /// provider-driven tool-turn seam supplies the macro dispatcher over its MCP
    /// bridge, so coding-agent-backed knowledge loops are supported.
    #[test]
    fn the_provider_declares_that_it_can_drive_a_biorouter_run_tool_loop() {
        assert!(
            provider().supports_tool_calls(),
            "the provider-driven bridge makes macro tools reachable"
        );
    }

    #[test]
    fn named_claude_uses_the_profile_config_and_scrubs_inherited_auth_overrides() {
        let home = tempfile::tempdir().unwrap();
        let mut provider = provider();
        provider.profile_home = Some(home.path().to_path_buf());
        let command = provider.command_for(&provider.model, "SYS", "json", None, None);
        let envs: std::collections::HashMap<_, _> = command.as_std().get_envs().collect();
        assert_eq!(
            envs.get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")),
            Some(&Some(home.path().as_os_str()))
        );
        for key in [
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
            "CLAUDE_CODE_SESSION_ACCESS_TOKEN",
            "ANTHROPIC_API_KEY_FILE_DESCRIPTOR",
            "ANTHROPIC_API_KEY",
        ] {
            assert_eq!(envs.get(std::ffi::OsStr::new(key)), Some(&None));
        }
    }

    /// The isolation flags are the security boundary, so their presence is pinned
    /// rather than left to review. Without `--setting-sources ""` a `-p` run
    /// executes the working directory's `.claude/settings.json` hooks; without
    /// `--strict-mcp-config` it connects the user's own MCP servers.
    #[test]
    fn the_isolation_flags_are_always_present() {
        let args = provider().base_args(
            &ModelConfig::new("claude-sonnet-4-6").unwrap(),
            "SYS",
            "json",
            None,
            None,
        );

        let i = args
            .iter()
            .position(|a| a == "--setting-sources")
            .expect("--setting-sources is required: without it a -p run executes the cwd's hooks");
        assert_eq!(
            args[i + 1],
            "",
            "--setting-sources must be given an empty value to load no sources"
        );
        assert!(
            args.iter().any(|a| a == "--strict-mcp-config"),
            "--strict-mcp-config is required: without it the child loads the user's own MCP servers"
        );

        let t = args
            .iter()
            .position(|a| a == "--tools")
            .expect("--tools is required so the child's own Read/Edit/Bash stay off");
        assert_eq!(
            args[t + 1],
            "",
            "--tools must be empty to disable all built-ins"
        );
    }

    /// Coding-agent parity, CP-7 (`docs/crew/design/coding-agent-parity.md`): Crew admits a
    /// Claude Code chat as it admits any public model because the child has no tool of its own,
    /// only Biorouter's, through the bridge. These are the flags that argument rests on, with a
    /// bridge offered (the case Crew meets): no built-in tool but the schema loader, no settings
    /// or hooks from the working directory, no MCP server but Biorouter's relay, and never
    /// `--bare`.
    #[test]
    fn crew_relies_on_the_coding_agent_isolation_flags() {
        let bridge = std::path::Path::new("/tmp/bridge.json");
        let args = provider().base_args(
            &ModelConfig::new("claude-sonnet-4-6").unwrap(),
            "SYS",
            "stream-json",
            Some(bridge),
            None,
        );
        let value_of = |flag: &str| {
            args.iter()
                .position(|arg| arg == flag)
                .map(|at| args[at + 1].clone())
                .unwrap_or_else(|| panic!("{flag} is required: {args:?}"))
        };
        assert_eq!(
            value_of("--tools"),
            crate::providers::coding_agent::claude_stream::CHILD_SCHEMA_LOADER,
            "only the schema loader stays on"
        );
        assert_eq!(value_of("--setting-sources"), "");
        assert!(
            args.iter().any(|arg| arg == "--strict-mcp-config"),
            "{args:?}"
        );
        assert_eq!(value_of("--mcp-config"), bridge.display().to_string());
        assert!(!args.iter().any(|arg| arg == "--bare"), "{args:?}");
    }

    /// With a bridge, the child keeps exactly ONE built-in: `ToolSearch`, the
    /// schema loader that lets the CLI defer Biorouter's tool schemas instead
    /// of putting all of them in every request. Nothing else — no Read, Edit,
    /// Bash, Agent — and the env pin that keeps a user's own
    /// `ENABLE_TOOL_SEARCH=false` from re-inflating the prompt rides with it.
    #[test]
    fn a_bridged_child_keeps_only_the_schema_loader() {
        let p = provider();
        let m = ModelConfig::new("claude-sonnet-4-6").unwrap();
        let bridge = std::path::Path::new("/tmp/bridge.json");

        let bridged = p.base_args(&m, "SYS", "stream-json", Some(bridge), None);
        let t = bridged.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(bridged[t + 1], "ToolSearch");
        assert_eq!(bridged[t + 1], claude_stream::CHILD_SCHEMA_LOADER);

        let env_of = |mcp: Option<&std::path::Path>| -> Option<String> {
            p.command_for(&m, "SYS", "stream-json", mcp, None)
                .as_std()
                .get_envs()
                .find(|(key, _)| *key == "ENABLE_TOOL_SEARCH")
                .and_then(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(env_of(Some(bridge)).as_deref(), Some("true"));
        assert_eq!(
            env_of(None),
            None,
            "no bridge, nothing to defer, and the user's environment is left alone"
        );
    }

    /// `--mcp-config` is **variadic**, so nothing that follows it may be a bare
    /// positional: the CLI would swallow it as a second config path and die with
    /// "MCP config file not found: <that argument>". This is not hypothetical — it
    /// is exactly how the live bridge test failed first time.
    ///
    /// Two things keep the provider safe, and both are asserted: the prompt is
    /// never in argv at all (it goes on stdin), and whatever follows `--mcp-config`
    /// is either its own value or another flag.
    #[test]
    fn nothing_positional_can_follow_the_variadic_mcp_config_flag() {
        let p = provider();
        let m = ModelConfig::new("claude-sonnet-4-6").unwrap();
        let path = std::path::Path::new("/tmp/bridge.json");
        let args = p.base_args(&m, "SYS", "json", Some(path), None);

        let i = args
            .iter()
            .position(|a| a == "--mcp-config")
            .expect("the bridge config should be passed");
        assert_eq!(args[i + 1], path.to_string_lossy(), "its value comes first");
        // Everything after the value must be a flag, never a positional.
        for later in &args[i + 2..] {
            assert!(
                later.starts_with("--") || is_flag_value(&args, later),
                "`{later}` follows the variadic --mcp-config and would be eaten as a \
                 second config path"
            );
        }

        // And the prompt is never an argv element in the first place.
        assert!(
            !args.iter().any(|a| a.contains("SYS") && a != "SYS"),
            "the prompt must travel on stdin, not argv"
        );
    }

    /// True when `value` occupies the slot immediately after a `--flag`.
    fn is_flag_value(args: &[String], value: &String) -> bool {
        args.windows(2)
            .any(|w| w[0].starts_with("--") && &w[1] == value)
    }

    /// `--bare` never reads OAuth credentials or the keychain, so passing it would
    /// silently defeat the entire provider.
    #[test]
    fn bare_mode_is_never_requested() {
        let args = provider().base_args(
            &ModelConfig::new("claude-sonnet-4-6").unwrap(),
            "SYS",
            "json",
            None,
            None,
        );
        assert!(
            !args.iter().any(|a| a == "--bare"),
            "--bare never reads OAuth credentials and must not be passed"
        );
    }

    /// ⚠ **Windows caps a command line at 32,767 characters**, and a realistic
    /// system prompt plus the native-tools notice passes that once a normal set
    /// of tools is loaded. The failure is `The filename or extension is too
    /// long. (os error 206)`, which names neither the argument nor the limit.
    ///
    /// Measured on Windows before this: a session with 40 tools loaded failed
    /// every turn that way, *after* resolution past the npm `.cmd` shim had
    /// already raised the ceiling from cmd.exe's ~8,191 to CreateProcess's
    /// 32,767. Raising a ceiling is not the same as removing it.
    #[test]
    fn a_large_system_prompt_travels_in_a_file_rather_than_argv() {
        let big = "x".repeat(SYSTEM_PROMPT_ARGV_LIMIT + 1);
        assert_eq!(
            system_prompt_goes_in_a_file(&big),
            cfg!(windows),
            "only Windows has a command-line cap small enough to matter"
        );
        assert!(
            !system_prompt_goes_in_a_file("SYS"),
            "a small prompt keeps the long-proven inline form, so an older              `claude` without --system-prompt-file still works"
        );
    }

    /// The two transports must configure the child identically.
    ///
    /// ⚠ The notice is appended to the prompt, so a file holding only `system`
    /// would silently drop it — and only on the large-prompt path, which is the
    /// hardest place to notice a missing instruction.
    #[cfg(windows)]
    #[test]
    fn the_file_carries_exactly_what_argv_would_have_carried() {
        let big = "x".repeat(SYSTEM_PROMPT_ARGV_LIMIT + 1);
        let file = system_prompt_file(&full_system_prompt(&big))
            .expect("writable")
            .expect("a large prompt must produce a file");
        let written = std::fs::read_to_string(file.path()).expect("readable");
        assert_eq!(written, full_system_prompt(&big));

        let m = ModelConfig::new("claude-sonnet-4-6").unwrap();
        let args = provider().base_args(&m, &big, "json", None, Some(file.path()));
        let i = args
            .iter()
            .position(|a| a == "--system-prompt-file")
            .expect("the file flag must be used");
        assert_eq!(args[i + 1], file.path().to_string_lossy());
        assert!(
            !args.iter().any(|a| a == "--system-prompt"),
            "the prompt must travel once, not twice"
        );
    }

    /// Biorouter's prompt replaces Claude Code's rather than being appended, which
    /// is both correct and a 16x token saving.
    #[test]
    fn the_system_prompt_replaces_rather_than_appends() {
        let args = provider().base_args(
            &ModelConfig::new("claude-sonnet-4-6").unwrap(),
            "SYS",
            "json",
            None,
            None,
        );
        let i = args.iter().position(|a| a == "--system-prompt").unwrap();
        assert_eq!(args[i + 1], "SYS");
        assert!(!args.iter().any(|a| a == "--append-system-prompt"));
    }

    /// The ladder, as it reaches the CLI. `Deep` climbing to `max` is the point:
    /// the Claude CLI's scale runs `low, medium, high, xhigh, max` (verified
    /// against 2.1.235), so stopping at `high` — where the OpenAI-family formats
    /// stop, because that is the top of *their* scale — would leave the two
    /// strongest rungs unreachable and make "deep" mean less here than it says.
    #[test]
    fn the_effort_ladder_reaches_the_cli() {
        for (effort, expected) in [
            (Some(ReasoningEffort::Quick), "low"),
            (Some(ReasoningEffort::Normal), "high"),
            (Some(ReasoningEffort::Deep), "max"),
            (None, "high"),
        ] {
            let m = ModelConfig::new("claude-sonnet-4-6")
                .unwrap()
                .with_reasoning_effort(effort);
            let args = provider().base_args(&m, "SYS", "json", None, None);
            let i = args
                .iter()
                .position(|a| a == "--effort")
                .unwrap_or_else(|| panic!("{effort:?} must reach the CLI as --effort"));
            assert_eq!(
                args[i + 1],
                expected,
                "{effort:?} maps to --effort {expected}"
            );
        }
    }

    /// An effort level is sent on **every** turn, including the default one — a
    /// deliberate departure from every other provider, where `Normal` is silence.
    ///
    /// Two reasons to assert it rather than leave it implicit. It costs the user
    /// thinking tokens on their own subscription on every turn, so it must not be
    /// able to change by accident. And `Normal` never actually reaches a provider:
    /// `Agent::effort_stamped_provider` returns early when the effort is default,
    /// so the config is not re-stamped and `None` arrives instead — a mapping that
    /// handled only `Some(Normal)` would be dead code and the middle rung would
    /// silently never apply.
    #[test]
    fn the_default_effort_is_high_rather_than_silence() {
        for effort in [None, Some(ReasoningEffort::Normal)] {
            let m = ModelConfig::new("claude-sonnet-4-6")
                .unwrap()
                .with_reasoning_effort(effort);
            let args = provider().base_args(&m, "SYS", "json", None, None);
            let i = args
                .iter()
                .position(|a| a == "--effort")
                .unwrap_or_else(|| panic!("{effort:?} must still send an effort"));
            assert_eq!(args[i + 1], "high", "{effort:?} is Biorouter's normal rung");
        }
    }

    /// `ultra` is not on the Claude CLI's scale at all: it warns and falls back to
    /// the default, which is a silent DOWNGRADE rather than an error. So every
    /// rung this provider can emit must be one the CLI actually knows.
    #[test]
    fn every_rung_we_emit_is_one_the_cli_accepts() {
        const ACCEPTED: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
        for effort in [
            None,
            Some(ReasoningEffort::Quick),
            Some(ReasoningEffort::Normal),
            Some(ReasoningEffort::Deep),
        ] {
            let m = ModelConfig::new("claude-sonnet-4-6")
                .unwrap()
                .with_reasoning_effort(effort);
            let args = provider().base_args(&m, "SYS", "json", None, None);
            let i = args.iter().position(|a| a == "--effort").unwrap();
            assert!(
                ACCEPTED.contains(&args[i + 1].as_str()),
                "{effort:?} emitted `{}`, which the CLI would warn about and ignore",
                args[i + 1]
            );
        }
    }

    /// `--effort <level>` sits after the variadic `--mcp-config`, so it is
    /// subject to the same trap as everything else there: a bare `low` would be
    /// eaten as a second config path. Asserted separately because the invariant
    /// test above builds its args without an effort and so cannot see this.
    #[test]
    fn the_effort_flag_survives_the_variadic_mcp_config_flag() {
        let m = ModelConfig::new("claude-sonnet-4-6")
            .unwrap()
            .with_reasoning_effort(Some(ReasoningEffort::Deep));
        let path = std::path::Path::new("/tmp/bridge.json");
        let args = provider().base_args(&m, "SYS", "json", Some(path), None);

        let i = args.iter().position(|a| a == "--mcp-config").unwrap();
        assert_eq!(args[i + 1], path.to_string_lossy());
        for later in &args[i + 2..] {
            assert!(
                later.starts_with("--") || is_flag_value(&args, later),
                "`{later}` follows the variadic --mcp-config and would be eaten as a \
                 second config path"
            );
        }
    }

    #[test]
    fn the_output_format_is_the_only_axis_that_varies() {
        let p = provider();
        let m = ModelConfig::new("claude-sonnet-4-6").unwrap();
        let json = p.base_args(&m, "SYS", "json", None, None);
        let stream = p.base_args(&m, "SYS", "stream-json", None, None);
        assert_eq!(json.len(), stream.len());
        let differences: Vec<_> = json
            .iter()
            .zip(stream.iter())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(
            differences.len(),
            1,
            "only --output-format's value may differ"
        );
    }

    #[test]
    fn blocking_completion_pairs_compatible_input_and_output_formats() {
        fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
            let index = args
                .iter()
                .position(|arg| arg == flag)
                .unwrap_or_else(|| panic!("missing {flag}"));
            args.get(index + 1).map(String::as_str)
        }

        let provider = provider();
        let model = ModelConfig::new("claude-sonnet-4-6").unwrap();

        let text_prompt = transcript::Prompt::text_only("Name this chat");
        let text_command = provider.completion_command(&model, "SYS", None, None, &text_prompt);
        let text_args: Vec<String> = text_command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(value_after(&text_args, "--output-format"), Some("json"));
        assert!(!text_args.iter().any(|arg| arg == "--input-format"));
        assert_eq!(
            encode_claude_completion_input(&text_prompt).unwrap(),
            b"Name this chat"
        );

        let image_prompt = transcript::Prompt {
            text: "Describe this".to_string(),
            images: vec![transcript::ImageInput {
                data: "cGl4ZWxz".to_string(),
                mime_type: "image/png",
            }],
        };
        let image_command = provider.completion_command(&model, "SYS", None, None, &image_prompt);
        let image_args: Vec<String> = image_command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            value_after(&image_args, "--output-format"),
            Some("stream-json")
        );
        assert_eq!(
            value_after(&image_args, "--input-format"),
            Some("stream-json")
        );
        assert!(image_args.iter().any(|arg| arg == "--verbose"));
        let frame: Value =
            serde_json::from_slice(&encode_claude_completion_input(&image_prompt).unwrap())
                .unwrap();
        assert!(frame["message"]["content"].is_array());
    }

    /// An `apiKeySource` other than "none" means the run would be billed to a
    /// metered account, which is the one outcome this provider exists to prevent.
    #[test]
    fn a_non_subscription_auth_source_is_refused() {
        assert!(ClaudeCodeProvider::assert_subscription_auth(Some("none")).is_ok());
        assert!(ClaudeCodeProvider::assert_subscription_auth(None).is_ok());

        let err = ClaudeCodeProvider::assert_subscription_auth(Some("ANTHROPIC_API_KEY"))
            .expect_err("a key-sourced run must be refused");
        assert!(matches!(err, ProviderError::Authentication(_)));
        assert!(err.to_string().contains("apiKeyHelper"));
    }

    /// Failures must be typed, so the retry layer does not retry a credential
    /// problem or give up on a blip.
    #[test]
    fn error_categories_map_to_typed_errors() {
        for (category, matches_auth) in [
            ("authentication_failed", true),
            ("oauth_org_not_allowed", true),
            ("billing_error", true),
        ] {
            let e = ClaudeCodeProvider::classify(Some(category), "d".into());
            assert_eq!(
                matches!(e, ProviderError::Authentication(_)),
                matches_auth,
                "{category} should be an authentication error"
            );
        }
        assert!(matches!(
            ClaudeCodeProvider::classify(Some("rate_limit"), "d".into()),
            ProviderError::RateLimitExceeded { .. }
        ));
        assert!(matches!(
            ClaudeCodeProvider::classify(Some("overloaded"), "d".into()),
            ProviderError::ServerError(_)
        ));
        assert!(matches!(
            ClaudeCodeProvider::classify(Some("max_output_tokens"), "d".into()),
            ProviderError::ContextLengthExceeded(_)
        ));
        // An unknown category must not be silently treated as success.
        assert!(matches!(
            ClaudeCodeProvider::classify(Some("something_new"), "d".into()),
            ProviderError::RequestFailed(_)
        ));
    }

    /// The four token buckets are disjoint, which is the invariant `Usage`
    /// documents and what makes `billed_total` reconcile with a vendor bill.
    #[test]
    fn usage_buckets_stay_disjoint() {
        let v = serde_json::json!({"usage": {
            "input_tokens": 10,
            "output_tokens": 45,
            "cache_read_input_tokens": 5232,
            "cache_creation_input_tokens": 907
        }});
        let u = claude_stream::terminal_usage(&v, None);
        assert_eq!(u.input_tokens, Some(10));
        assert_eq!(u.output_tokens, Some(45));
        assert_eq!(u.cache_read_input_tokens, Some(5232));
        assert_eq!(u.cache_creation_input_tokens, Some(907));
        // One request (no `num_turns` saying otherwise), so its context is
        // the whole of the turn's usage.
        assert_eq!(u.total_tokens, Some(10 + 45 + 5232 + 907));
    }

    #[test]
    fn absent_usage_is_not_invented() {
        let none = serde_json::json!({});
        assert_eq!(
            claude_stream::terminal_usage(&none, None).input_tokens,
            None
        );
        assert_eq!(
            claude_stream::terminal_usage(&none, None).total_tokens,
            None
        );
    }

    /// The blocking path's gauge is the LAST request, never the turn's sum.
    ///
    /// The `result` frame from the recorded `turn-tools` cell: three requests,
    /// `usage` summed over them, `usage.iterations` naming the last. Read as a
    /// sum, the gauge said 89,409; the context at the end was 30,362.
    #[test]
    fn a_blocking_turn_with_tool_calls_reports_the_last_requests_context() {
        let result = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": false,
            "result": "done", "num_turns": 3,
            "usage": {
                "input_tokens": 6, "cache_creation_input_tokens": 1582,
                "cache_read_input_tokens": 87563, "output_tokens": 258,
                "iterations": [{"input_tokens": 2, "output_tokens": 3,
                    "cache_read_input_tokens": 30013, "cache_creation_input_tokens": 344,
                    "type": "message"}]
            }
        });
        let init = r#"{"type":"system","subtype":"init","apiKeySource":"none"}"#.to_string();
        let (_, usage) = provider()
            .parse_result_object(
                CLAUDE_CODE_DEFAULT_MODEL,
                &[init.clone(), result.to_string()],
                "",
                exit_ok(),
            )
            .expect("a successful result parses");
        assert_eq!(usage.usage.total_tokens, Some(2 + 30013 + 344 + 3));
        assert_eq!(
            usage.usage.billed_total(),
            Some(6 + 1582 + 87563 + 258),
            "what the turn billed is still the sum"
        );

        // Without `iterations` a multi-request sum cannot be split, so the
        // gauge is left for the compaction check to estimate.
        let mut bare = result.clone();
        bare["usage"].as_object_mut().unwrap().remove("iterations");
        let (_, usage) = provider()
            .parse_result_object(
                CLAUDE_CODE_DEFAULT_MODEL,
                &[init, bare.to_string()],
                "",
                exit_ok(),
            )
            .expect("a successful result parses");
        assert_eq!(usage.usage.total_tokens, None);
        assert_eq!(usage.usage.cache_read_input_tokens, Some(87563));
    }

    /// Codex's `a_failed_turn_names_an_unknown_model_and_the_ones_that_exist`,
    /// for the provider that needs it more. `claude` accepts an unrecognized
    /// `--model` with only a warning, so a typo produces a turn that fails with
    /// nothing in it naming the model — and this provider is the only thing in
    /// the stack that knows which names it believes Claude Code offers.
    #[test]
    fn a_failed_turn_names_an_unknown_model_and_the_ones_that_exist() {
        let hint = unknown_model_hint("claude-opus-99", &bundled_catalog());
        assert!(
            hint.contains("claude-opus-99"),
            "the hint must name the model that was asked for: {hint}"
        );
        // ⚠ Assert against the parenthesised catalog only, never the whole hint.
        // The hint embeds the id that was asked for, and a plausible typo shares
        // a prefix with a real id — so a bare `hint.contains("claude-opus")`
        // passes on a hint that lists no models at all. Codex's twin carries the
        // same warning for the same reason.
        let catalog = hint
            .split_once('(')
            .unwrap_or_else(|| panic!("the hint must carry a parenthesised catalog: {hint}"))
            .1;
        for expected in known_models().iter().map(|m| m.name.clone()) {
            assert!(
                catalog.contains(&expected),
                "the fix has to be in the message: {expected} is missing from {hint}"
            );
        }
        assert!(
            hint.contains("claude update"),
            "a model the CLI does not list may be newer than it: {hint}"
        );
    }

    /// The hint names what the CLI listed for this binary, not the bundled
    /// list, and a name the CLI listed (or one of its own names for it) is not
    /// second-guessed even though Biorouter has never heard of it.
    #[test]
    fn the_hint_follows_the_clis_own_list() {
        let mut listed = bundled_catalog();
        listed.push(CatalogModel {
            id: "claude-opus-5-6".into(),
            display_name: Some("Opus".into()),
            aliases: vec!["opus-next".into()],
            cli_default: false,
            upgrade: None,
            default_effort: None,
            efforts: Vec::new(),
        });
        assert_eq!(unknown_model_hint("claude-opus-5-6", &listed), "");
        assert_eq!(unknown_model_hint("opus-next", &listed), "");
        assert_eq!(unknown_model_hint("opus", &listed), "");
        assert_eq!(unknown_model_hint("claude-fable-5-2[1m]", &listed), "");
        let hint = unknown_model_hint("claude-opus-99", &listed);
        assert!(hint.contains("claude-opus-5-6"), "{hint}");
    }

    /// ⚠ And it must stay SILENT for a model that is known, or every unrelated
    /// failure — a rate limit, a dropped connection — gains a paragraph about
    /// model names and sends the reader after the wrong thing.
    #[test]
    fn a_known_model_adds_nothing_to_a_failure() {
        for m in known_models() {
            assert_eq!(
                unknown_model_hint(&m.name, &bundled_catalog()),
                "",
                "{} is a declared model and must not be second-guessed",
                m.name
            );
        }
    }

    /// A legacy id is not advertised but is not a typo either: Anthropic still
    /// serves it and the CLI recognizes it. Its failures must read as they
    /// did while it was listed, and a nonsense id beside it still gets the
    /// hint, so the exemption is the list and not a loosened check.
    #[test]
    fn a_recognized_legacy_model_is_not_called_a_typo() {
        let advertised: Vec<String> = known_models().into_iter().map(|m| m.name).collect();
        for legacy in CLAUDE_CODE_LEGACY_MODELS {
            assert!(
                !advertised.iter().any(|name| name == legacy),
                "{legacy} is advertised, so it does not belong on the legacy list"
            );
            assert_eq!(
                unknown_model_hint(legacy, &bundled_catalog()),
                "",
                "{legacy} is a legacy id Anthropic still serves, not a typo"
            );
        }

        for nonsense in ["claude-opus-99", "claude-sonet-5", "claude-opus-5-"] {
            assert!(
                unknown_model_hint(nonsense, &bundled_catalog()).contains("only a warning"),
                "{nonsense} is not a model and must still get the hint"
            );
        }
    }

    /// The hint reaches the message a user actually sees. An empty answer from
    /// the child is the most anonymous failure this provider has, and it named
    /// nothing at all before.
    #[test]
    fn an_empty_answer_on_an_unknown_model_says_which_model() {
        let lines = vec![
            r#"{"type":"result","subtype":"success","is_error":false,"result":"","usage":{}}"#
                .to_string(),
        ];
        let error = provider()
            .parse_result_object("claude-opus-99", &lines, "", exit_ok())
            .expect_err("an empty answer is a failure");
        let text = error.to_string();
        assert!(text.contains("claude-opus-99"), "{text}");
        assert!(text.contains("only a warning"), "{text}");

        // And a listed model's identical failure is untouched.
        let known = provider()
            .parse_result_object(CLAUDE_CODE_DEFAULT_MODEL, &lines, "", exit_ok())
            .expect_err("an empty answer is a failure")
            .to_string();
        assert!(
            known.ends_with("`claude` returned an empty response"),
            "a known model's failure must read as it always did: {known}"
        );
    }

    /// A real captured `result` frame parses, and the usage row is attributed to
    /// this provider rather than left for the model name to decide.
    #[test]
    fn a_captured_result_frame_parses_and_is_attributed() {
        let lines = vec![
            r#"{"type":"system","subtype":"init","apiKeySource":"none","model":"claude-haiku-4-5-20251001"}"#.to_string(),
            r#"{"type":"result","subtype":"success","is_error":false,"result":"PROOF_OK","usage":{"input_tokens":10,"output_tokens":45,"cache_read_input_tokens":0,"cache_creation_input_tokens":25022}}"#.to_string(),
        ];
        let (message, usage) = provider()
            .parse_result_object("claude-sonnet-4-6", &lines, "", exit_ok())
            .expect("a success frame must parse");

        assert_eq!(message.as_concat_text(), "PROOF_OK");
        assert_eq!(message.role, Role::Assistant);
        assert_eq!(
            usage.provider.as_deref(),
            Some("claude_code"),
            "an unattributed usage row gets a fabricated per-token price"
        );
        assert_eq!(usage.usage.cache_creation_input_tokens, Some(25022));
    }

    /// A run that reports a key source is refused even though the frame says
    /// success — the billing path is wrong, and that is not something to recover
    /// from silently.
    #[test]
    fn a_successful_frame_with_a_key_source_is_still_refused() {
        let lines = vec![
            r#"{"type":"system","subtype":"init","apiKeySource":"ANTHROPIC_API_KEY"}"#.to_string(),
            r#"{"type":"result","subtype":"success","is_error":false,"result":"hi","usage":{}}"#
                .to_string(),
        ];
        let err = provider()
            .parse_result_object("claude-sonnet-4-6", &lines, "", exit_ok())
            .expect_err("a key-sourced run must be refused even on success");
        assert!(matches!(err, ProviderError::Authentication(_)));
    }

    /// When the CLI produces nothing usable, its stderr is what tells the user
    /// why — all four deleted providers discarded it.
    #[test]
    fn stderr_reaches_the_error_when_there_is_no_result() {
        let err = provider()
            .parse_result_object(
                "claude-sonnet-4-6",
                &[],
                "claude: command failed spectacularly",
                exit_ok(),
            )
            .expect_err("no result frame is a failure");
        assert!(
            err.to_string().contains("command failed spectacularly"),
            "the CLI's own diagnostic must survive into the error: {err}"
        );
    }

    /// The label is "Claude Code" and the description names the CLI the user has
    /// to install. Both are pinned because both are decisions.
    ///
    /// The label deviates from Anthropic's branding guidelines knowingly — see
    /// `CodingAgentKind::display_name` for the reasoning. What is asserted here is
    /// only that the two strings stay deliberate: the label is the product name the
    /// maintainer chose, and the description still attributes the dependency to
    /// Anthropic so a reader can tell what to install and whose it is.
    #[test]
    fn the_label_and_the_named_dependency_are_both_deliberate() {
        let m = ClaudeCodeProvider::metadata();
        assert_eq!(m.display_name, "Claude Code");
        assert!(
            m.description.contains("Claude Code CLI"),
            "the description must name the tool the user installs: {}",
            m.description
        );
        assert!(
            m.description.contains("Anthropic"),
            "…and attribute it, so it reads as a dependency rather than as our own product"
        );
    }

    #[test]
    fn metadata_is_public_and_not_locally_computed() {
        let m = ClaudeCodeProvider::metadata();
        assert_eq!(
            m.name, "claude_code",
            "the underscore is what pricing keys on"
        );
        assert_eq!(m.tier, crate::privacy::ProviderTier::Public);
        assert!(
            !m.runs_locally,
            "the subprocess is local but the inference is not"
        );
        // One required key with a default, which is what makes a keyless provider
        // report as configured at all.
        assert_eq!(m.config_keys.len(), 1);
        assert_eq!(m.config_keys[0].name, "CLAUDE_CODE_COMMAND");
        assert!(m.config_keys[0].required);
        assert!(!m.config_keys[0].secret);
        assert_eq!(m.config_keys[0].default.as_deref(), Some("claude"));
        assert!(
            m.known_models
                .iter()
                .all(|model| model.supports_vision == Some(true)),
            "every current Claude model accepts image inputs"
        );
    }

    #[test]
    fn the_provider_reads_the_clis_own_list() {
        let metadata = ClaudeCodeProvider::metadata();
        assert!(
            metadata.live_model_catalogue,
            "the flag is what puts Claude Code on the shared catalog's picker path"
        );
        assert!(metadata.allows_unlisted_models);
    }

    /// The bundled list is the CLI's own answer, in the CLI's order, with
    /// Biorouter's default first. Pinned as an exact list, because the failure
    /// this guards against is an id staying behind after the CLI stops
    /// offering it: a legacy model in the picker is not neutral, and one of the
    /// ids removed earlier (`claude-sonnet-4-6`) was showing a 1,000,000
    /// window for a model the CLI runs at 200,000 on this plan.
    #[test]
    fn the_bundled_list_is_the_clis_list_and_defaults_to_opus_5_5() {
        let m = ClaudeCodeProvider::metadata();
        let advertised: Vec<&str> = m.known_models.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            advertised,
            [
                "claude-opus-5-5",
                "claude-fable-5-2",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
            ],
            "the CLI's own list on 2.1.323 and 2.1.337 (2026-12-05), merged by resolved id"
        );
        assert_eq!(m.default_model, CLAUDE_CODE_DEFAULT_MODEL);
        assert_eq!(m.default_model, "claude-opus-5-5");
        assert_eq!(advertised.first(), Some(&CLAUDE_CODE_DEFAULT_MODEL));

        let bundled = bundled_catalog();
        assert_eq!(
            bundled
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            advertised
        );
        assert!(bundled[0].cli_default);
        assert!(bundled[1..].iter().all(|row| !row.cli_default));
        assert!(bundled[0].answers_to("opus") && bundled[0].answers_to("default"));
        assert!(bundled[1].answers_to("claude-fable-5-2[1m]") && bundled[1].answers_to("fable"));

        // The windows this provider runs each at: 1,000,000 where the CLI
        // runs the plain id at its full window, and Fable's cautious 200,000
        // until a real turn measures it (`CLAUDE_CODE_WINDOWS`).
        let windows: Vec<(&str, usize)> = m
            .known_models
            .iter()
            .map(|model| (model.name.as_str(), model.context_limit))
            .collect();
        assert_eq!(
            windows,
            [
                ("claude-opus-5-5", 1_000_000),
                ("claude-fable-5-2", 200_000),
                ("claude-sonnet-5-5", 1_000_000),
                ("claude-haiku-5-5", 1_000_000),
            ]
        );
        for model in &m.known_models {
            assert_eq!(
                model.context_limit,
                claude_code_context_window(&model.name),
                "{}",
                model.name
            );
            assert_eq!(model.supports_vision, Some(true), "{}", model.name);
        }
    }

    /// Held against the fixtures, so the bundled list cannot drift from what
    /// the CLI answered: the same ids, in the same order, with the same
    /// aliases, signed in and signed out, on both measured versions.
    #[test]
    fn the_bundled_list_is_the_fixtures_resolved_rows() {
        let bundled = bundled_catalog();
        let mut aliases: Vec<Vec<String>> = vec![Vec::new(); bundled.len()];
        for fixture in [
            include_str!(
                "../../tests/fixtures/coding_agent/claude/initialize-2.1.337-signed-in.json"
            ),
            include_str!(
                "../../tests/fixtures/coding_agent/claude/initialize-2.1.337-signed-out.json"
            ),
            include_str!("../../tests/fixtures/coding_agent/claude/list-models-2.1.323.json"),
        ] {
            let body: Value = serde_json::from_str(fixture).unwrap();
            let rows = model_list::catalog_rows(body["models"].as_array().unwrap());
            assert_eq!(
                rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
                bundled
                    .iter()
                    .map(|row| row.id.as_str())
                    .collect::<Vec<_>>()
            );
            for (index, row) in rows.iter().enumerate() {
                assert_eq!(row.display_name, bundled[index].display_name);
                assert_eq!(row.cli_default, bundled[index].cli_default);
                assert_eq!(row.efforts, bundled[index].efforts);
                for alias in &row.aliases {
                    if !aliases[index].contains(alias) {
                        aliases[index].push(alias.clone());
                    }
                }
            }
        }
        for (index, row) in bundled.iter().enumerate() {
            assert_eq!(row.aliases, aliases[index], "{}", row.id);
        }
    }

    /// The three ids the CLI stopped offering keep running: they are legacy
    /// (no hint), they keep their registry windows, and they are Public with
    /// no affiliation like every other id this provider runs.
    #[test]
    fn the_ids_the_cli_dropped_are_legacy_and_keep_their_windows() {
        let p = provider();
        for (id, window) in [
            ("claude-fable-5-1", 1_000_000),
            ("claude-sonnet-5", 1_000_000),
            ("claude-haiku-4-5", 200_000),
        ] {
            assert!(CLAUDE_CODE_LEGACY_MODELS.contains(&id));
            assert_eq!(unknown_model_hint(id, &bundled_catalog()), "", "{id}");
            let config = p.with_claude_window(ModelConfig::new(id).unwrap());
            assert_eq!(config.context_limit, Some(window), "{id}");
        }
        let m = ClaudeCodeProvider::metadata();
        assert_eq!(m.tier, crate::privacy::ProviderTier::Public);
        assert!(p.affiliation().is_none());
    }

    /// The window a turn's model gets: an alias finds its row's id, the
    /// provider's own window for an id comes before its registry row, an id the
    /// registry lacks gets 200,000 (not a family pattern's 1,000,000 or the
    /// global 128,000), a `[1m]` name is sized as written, and a pinned limit
    /// is kept.
    #[test]
    fn the_window_follows_the_row_then_the_registry_then_200k() {
        let p = provider();
        let window = |name: &str| {
            p.with_claude_window(ModelConfig::new(name).unwrap())
                .context_limit
        };
        assert_eq!(window("claude-opus-5-5"), Some(1_000_000));
        assert_eq!(window("opus"), Some(1_000_000));
        assert_eq!(window("default"), Some(1_000_000));
        assert_eq!(window("claude-opus-5-6"), Some(UNLISTED_CONTEXT_WINDOW));
        assert_eq!(window("not-a-model"), Some(UNLISTED_CONTEXT_WINDOW));
        let pinned = ModelConfig::new("claude-opus-5-5")
            .unwrap()
            .with_context_limit(Some(300_000));
        assert_eq!(p.with_claude_window(pinned).context_limit, Some(300_000));
    }

    /// Plain Fable is not given the registry's 1,000,000 until a real turn
    /// measures it: the picker id and the `fable` alias both get 200,000, so
    /// compaction and the gauge can never run past what a plain Fable turn
    /// may get. Only the `[1m]` spelling, which asks the CLI for the larger
    /// window, keeps 1,000,000. `get_model_config` is what a chat reads.
    #[test]
    fn plain_fable_gets_the_cautious_window_until_a_turn_measures_it() {
        let p = provider();
        let window = |name: &str| {
            p.with_claude_window(ModelConfig::new(name).unwrap())
                .context_limit
        };
        assert_eq!(window("claude-fable-5-2"), Some(200_000));
        assert_eq!(window("fable"), Some(200_000));
        assert_eq!(window("claude-fable-5-2[1m]"), Some(1_000_000));
        assert_eq!(
            ModelConfig::registry_context_window("claude-fable-5-2"),
            Some(1_000_000),
            "the registry keeps the Anthropic API's window"
        );

        let fable = ClaudeCodeProvider::for_tests(PathBuf::from("claude"), "claude-fable-5-2");
        assert_eq!(fable.get_model_config().context_limit, Some(200_000));
        let opus = ClaudeCodeProvider::for_tests(PathBuf::from("claude"), "claude-opus-5-5");
        assert_eq!(opus.get_model_config().context_limit, Some(1_000_000));
    }

    /// The two legacy ids the CLI runs at 200,000 unless asked for `[1m]`
    /// (stated by `claude` 2.1.337 on 2026-12-06, and for
    /// `claude-sonnet-4-6` measured with a real turn on 2026-09-08) are sized
    /// that way when typed, not at the registry's 1,000,000.
    #[test]
    fn a_typed_legacy_id_gets_the_window_claude_code_runs_it_at() {
        let p = provider();
        for (name, expected) in [
            ("claude-sonnet-4-6", 200_000),
            ("claude-opus-4-6", 200_000),
            ("claude-sonnet-4-6[1m]", 1_000_000),
            ("claude-opus-4-6[1M]", 1_000_000),
            ("claude-opus-4-7", 1_000_000),
            ("claude-opus-4-5", 200_000),
        ] {
            assert_eq!(
                p.with_claude_window(ModelConfig::new(name).unwrap())
                    .context_limit,
                Some(expected),
                "{name}"
            );
        }
    }

    /// The provider's own windows only ever lower the registry's: an entry at
    /// or above it would let compaction run later than the shared table says,
    /// which no measurement here has shown. Every entry is an id this provider
    /// lists or still runs, and each appears once.
    #[test]
    fn the_providers_own_windows_only_lower_the_registrys() {
        let bundled: Vec<&str> = BUNDLED_MODELS.iter().map(|(id, ..)| *id).collect();
        let mut seen = Vec::new();
        for (id, window) in CLAUDE_CODE_WINDOWS {
            let registry = ModelConfig::registry_context_window(id)
                .unwrap_or_else(|| panic!("{id} has no registry row"));
            assert!(
                *window < registry,
                "{id}: {window} is not below the registry's {registry}"
            );
            assert!(
                bundled.contains(id) || CLAUDE_CODE_LEGACY_MODELS.contains(id),
                "{id} is neither listed nor a legacy id"
            );
            assert!(!seen.contains(id), "{id} appears twice");
            seen.push(*id);
            assert_eq!(claude_code_context_window(id), *window, "{id}");
        }
    }

    #[test]
    fn effort_is_clamped_to_the_rows_levels() {
        let all: Vec<String> = model_list::CLI_EFFORTS
            .iter()
            .map(|l| l.to_string())
            .collect();
        let levels = |list: &[&str]| list.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(clamp_effort("high", &all).as_deref(), Some("high"));
        assert_eq!(clamp_effort("max", &all).as_deref(), Some("max"));
        assert_eq!(clamp_effort("low", &all).as_deref(), Some("low"));
        assert_eq!(
            clamp_effort("max", &[]),
            None,
            "no effort for a row that takes none"
        );
        let short = levels(&["low", "medium", "high"]);
        assert_eq!(clamp_effort("max", &short).as_deref(), Some("high"));
        let upper = levels(&["xhigh", "max"]);
        assert_eq!(clamp_effort("low", &upper).as_deref(), Some("xhigh"));
        assert_eq!(clamp_effort("high", &upper).as_deref(), Some("xhigh"));
        let gap = levels(&["low", "max"]);
        assert_eq!(clamp_effort("high", &gap).as_deref(), Some("low"));
        assert_eq!(clamp_effort("high", &levels(&["turbo"])), None);
    }

    #[test]
    fn multimodal_prompt_uses_claude_stream_json_content_blocks() {
        let prompt = transcript::Prompt {
            text: "describe".to_string(),
            images: vec![transcript::ImageInput {
                data: "cGl4ZWxz".to_string(),
                mime_type: "image/webp",
            }],
        };

        let line = encode_claude_prompt(&prompt).expect("the input frame encodes");
        let frame: Value = serde_json::from_slice(&line).expect("the frame is JSON");
        assert_eq!(frame["type"], "user");
        assert_eq!(frame["message"]["role"], "user");
        assert_eq!(
            frame["message"]["content"][0],
            serde_json::json!({
                "type": "text",
                "text": "describe",
            })
        );
        assert_eq!(
            frame["message"]["content"][1],
            serde_json::json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/webp",
                    "data": "cGl4ZWxz",
                }
            })
        );
    }

    fn exit_ok() -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(0)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(0)
        }
    }
}

/// Phase 1 end-to-end: the streaming path driven by a fake `claude` that replays
/// **recorded vendor frames**.
///
/// This is the only test that exercises the whole chain the user actually sees —
/// argv construction through `command_for`, the spawn, the line router, the
/// reused Anthropic decoder, and the terminal usage — so it is the one that
/// would catch a regression anywhere along it. The frames are the real ones
/// captured in `tests/fixtures/coding_agent/claude/`, not idealised.
/// The pending-argument throttle, tested directly.
///
/// Worth its own test because the failure it prevents is invisible in a small
/// fixture: every recorded tool call has tiny arguments, so an unthrottled
/// implementation looks perfectly fine against the corpus and only misbehaves in
/// production, on the large `text_editor` writes a coding agent actually makes.
#[cfg(test)]
mod pending_args_tests {
    use super::PendingArgs;

    /// A long argument stream must not produce a frame per delta.
    ///
    /// The arithmetic is the point: each notification carries the WHOLE string
    /// accumulated so far, so N frames over an N-chunk argument is quadratic in
    /// bytes. 2000 one-character deltas unthrottled would be 2000 frames and
    /// ~2 MB of snapshots; throttled by size it is ~10 frames.
    #[test]
    fn a_long_argument_stream_is_not_one_frame_per_delta() {
        let mut args = PendingArgs::default();
        let mut frames = 0usize;
        let mut bytes = 0usize;

        for _ in 0..2000 {
            args.text.push('x');
            if let Some(snapshot) = args.take_due_snapshot() {
                frames += 1;
                bytes += snapshot.len();
            }
        }

        assert!(
            frames <= 25,
            "2000 deltas produced {frames} preview frames; the throttle is not \
             working and one tool call becomes hundreds of SSE frames"
        );
        assert!(
            bytes < 100_000,
            "the accumulated snapshots totalled {bytes} bytes for a 2000-byte \
             argument — that is the quadratic blow-up the throttle exists to stop"
        );
    }

    /// Every preview carries the tool's name, not just the first.
    ///
    /// The GUI keys its card on the call id and ignores the name on updates, so
    /// this looks free to omit — and the first implementation did omit it. The
    /// CLI renders each notification as its own line (`[tool] <name> …`), so a
    /// live turn printed three `[tool]  …` lines with a blank where the tool
    /// name belongs. The shared Anthropic decoder repeats the name on every
    /// throttled update; this keeps the two paths rendering identically.
    #[test]
    fn every_preview_carries_the_tool_name() {
        let mut args = PendingArgs {
            name: "developer__shell".to_string(),
            ..PendingArgs::default()
        };
        args.text.push_str("{\"command\":");
        assert!(
            args.take_due_snapshot().is_some(),
            "the first preview fires"
        );
        assert_eq!(
            args.name, "developer__shell",
            "the name must survive to every later preview, or a line-oriented \
             consumer prints a blank where the tool name belongs"
        );
    }

    /// The first delta always previews, so the card fills in immediately rather
    /// than staying empty for the throttle interval.
    #[test]
    fn the_first_delta_always_previews() {
        let mut args = PendingArgs::default();
        args.text.push_str("{\"command\":");
        assert!(
            args.take_due_snapshot().is_some(),
            "the first preview must not wait"
        );
    }

    /// A snapshot is the whole argument so far, not just the new part — the card
    /// renders it as a preview of the arguments, not as a delta to append.
    #[test]
    fn a_snapshot_is_cumulative() {
        let mut args = PendingArgs::default();
        args.text.push_str("abc");
        assert_eq!(args.take_due_snapshot().as_deref(), Some("abc"));

        args.text.push_str(&"d".repeat(super::PENDING_ARGS_CHARS));
        let second = args.take_due_snapshot().expect("size trigger");
        assert!(
            second.starts_with("abc"),
            "the preview must carry everything so far (got {second:.20}…)"
        );
    }
}

#[cfg(all(test, unix))]
mod streaming_tests {
    use super::*;
    use futures::StreamExt;
    use std::os::unix::fs::PermissionsExt;

    /// A written, executable stand-in for a vendor CLI.
    ///
    /// ⚠ **Written with `fs::write` into a directory, never a `NamedTempFile`.**
    /// A `NamedTempFile` holds the file open read-write for as long as it lives,
    /// and Linux refuses to `exec` a file that any process has open for
    /// writing — `ETXTBSY`, surfaced as `Text file busy (os error 26)`. macOS
    /// permits it, so the bug is invisible locally and fails the whole Linux
    /// test job. A short-lived write handle is not safe either, so the file is
    /// written by a child process (see `new`); the `TempDir` is kept only so the
    /// directory outlives the child.
    struct FakeCli {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
    }

    impl FakeCli {
        fn new(body: &str) -> Self {
            use std::io::Write;
            let dir = tempfile::tempdir().expect("temp dir");
            let path = dir.path().join("fake-cli");
            // ⚠ Written by a child `sh`, not by this process. Even `fs::write` holds the
            // file open for writing for a moment, and a test on another thread that forks
            // in that moment gives its child a copy of the descriptor, which lives until
            // that child execs. An `exec` of this file meanwhile fails with `ETXTBSY`
            // (measured on the Linux CI runner, PR #377). A descriptor that only ever
            // existed in another process cannot be inherited here.
            let mut writer = std::process::Command::new("/bin/sh")
                .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
                .arg(&path)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .expect("spawn sh to write the fake CLI");
            writer
                .stdin
                .take()
                .expect("sh's stdin")
                .write_all(body.as_bytes())
                .expect("write the fake CLI");
            assert!(
                writer.wait().expect("wait for sh").success(),
                "sh could not write the fake CLI"
            );
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "the fake CLI is executable");
            Self { _dir: dir, path }
        }

        fn path(&self) -> &std::path::Path {
            &self.path
        }
    }

    /// A stand-in for the `claude` binary that prints one fixture cell and exits.
    ///
    /// It ignores its arguments and its stdin, which is exactly what makes it a
    /// replay: the frames are fixed, so any difference in what the provider
    /// produces is the provider's doing.
    fn fake_claude(cell: &str) -> FakeCli {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/coding_agent/claude")
            .join(format!("{cell}.ndjson"));
        assert!(
            fixture.exists(),
            "missing fixture cell: {}",
            fixture.display()
        );

        FakeCli::new(&format!(
            // `cat` the fixture, then drain stdin so the prompt writer never
            // sees a broken pipe before it finishes.
            "#!/bin/sh\ncat {}\ncat > /dev/null\n",
            fixture.display()
        ))
    }

    fn steerable_claude() -> FakeCli {
        FakeCli::new(
            r#"#!/usr/bin/env python3
import sys, json

def send(obj):
    print(json.dumps(obj), flush=True)

args = sys.argv[1:]
if "--input-format" not in args or args[args.index("--input-format") + 1] != "stream-json":
    sys.exit("stream-json input was not enabled")

initial = json.loads(sys.stdin.readline())
if initial.get("type") != "user" or initial.get("message", {}).get("role") != "user":
    sys.exit("initial input was not a user message")

send({"type":"system","subtype":"init","apiKeySource":"none","session_id":"s"})
send(initial)
send({"type":"stream_event","event":{"type":"message_start",
      "message":{"id":"msg_1","role":"assistant","content":[],
                 "usage":{"input_tokens":1,"output_tokens":1}}}})
send({"type":"stream_event","event":{"type":"content_block_start","index":0,
      "content_block":{"type":"text","text":""}}})
send({"type":"stream_event","event":{"type":"content_block_delta","index":0,
      "delta":{"type":"text_delta","text":"before steering"}}})
send({"type":"stream_event","event":{"type":"content_block_stop","index":0}})
send({"type":"stream_event","event":{"type":"message_delta",
      "delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}})
send({"type":"stream_event","event":{"type":"message_stop"}})

steer = json.loads(sys.stdin.readline())
if steer.get("message", {}).get("content") != "change course":
    sys.exit("steering input was not delivered")

send({"type":"result","subtype":"success","is_error":False,
      "result":"before steering","usage":{"input_tokens":1,"output_tokens":2}})
send({"type":"system","subtype":"init","apiKeySource":"none","session_id":"s"})
send(steer)
send({"type":"stream_event","event":{"type":"message_start",
      "message":{"id":"msg_2","role":"assistant","content":[],
                 "usage":{"input_tokens":3,"output_tokens":1}}}})
send({"type":"stream_event","event":{"type":"content_block_start","index":0,
      "content_block":{"type":"text","text":""}}})
send({"type":"stream_event","event":{"type":"content_block_delta","index":0,
      "delta":{"type":"text_delta","text":"changed course"}}})
send({"type":"stream_event","event":{"type":"content_block_stop","index":0}})
send({"type":"stream_event","event":{"type":"message_delta",
      "delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}})
send({"type":"stream_event","event":{"type":"message_stop"}})
send({"type":"result","subtype":"success","is_error":False,
      "result":"changed course","usage":{"input_tokens":3,"output_tokens":2}})
"#,
        )
    }

    /// D15: the shape `claude` 2.1.266 produces for a steer written while a
    /// TOOL runs (measured 2026-09-14): the steer is replayed beside the tool
    /// result, folded into the running turn, and the CLI emits exactly ONE
    /// `result` — then waits on stdin for more.
    fn folding_claude() -> FakeCli {
        FakeCli::new(
            r#"#!/usr/bin/env python3
import sys, json

def send(obj):
    print(json.dumps(obj), flush=True)

initial = json.loads(sys.stdin.readline())
send({"type":"system","subtype":"init","apiKeySource":"none","session_id":"s"})
send(initial)
send({"type":"stream_event","event":{"type":"message_start",
      "message":{"id":"msg_1","role":"assistant","content":[],
                 "usage":{"input_tokens":1,"output_tokens":1}}}})
send({"type":"stream_event","event":{"type":"content_block_start","index":0,
      "content_block":{"type":"text","text":""}}})
send({"type":"stream_event","event":{"type":"content_block_delta","index":0,
      "delta":{"type":"text_delta","text":"running the tool"}}})
send({"type":"stream_event","event":{"type":"content_block_stop","index":0}})
send({"type":"stream_event","event":{"type":"message_delta",
      "delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":2}}})
send({"type":"stream_event","event":{"type":"message_stop"}})

steer = json.loads(sys.stdin.readline())
# Folded: replayed inside the SAME turn, next to the tool result.
send(steer)
send({"type":"stream_event","event":{"type":"message_start",
      "message":{"id":"msg_2","role":"assistant","content":[],
                 "usage":{"input_tokens":3,"output_tokens":1}}}})
send({"type":"stream_event","event":{"type":"content_block_start","index":0,
      "content_block":{"type":"text","text":""}}})
send({"type":"stream_event","event":{"type":"content_block_delta","index":0,
      "delta":{"type":"text_delta","text":" and the steer"}}})
send({"type":"stream_event","event":{"type":"content_block_stop","index":0}})
send({"type":"stream_event","event":{"type":"message_delta",
      "delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}})
send({"type":"stream_event","event":{"type":"message_stop"}})
send({"type":"result","subtype":"success","is_error":False,
      "result":"done","usage":{"input_tokens":3,"output_tokens":4}})
# Then wait for more input, exactly as the real CLI does.
sys.stdin.readline()
"#,
        )
    }

    #[tokio::test]
    async fn a_steer_folded_into_a_tool_turn_ends_the_stream_at_its_one_result() {
        let script = folding_claude();
        let provider = provider_running(&script);
        let messages = vec![Message::user().with_text("hello")];
        let (steering_tx, steering_rx) = crate::providers::base::provider_steer_channel();
        let stream = provider
            .stream_with_steering("SYS", &messages, &[], steering_rx)
            .await
            .expect("the stream should open");
        let (request, acknowledged) = ProviderSteerRequest::new("also check the logs");
        assert!(steering_tx.send(request).is_ok(), "the turn is running");

        futures::pin_mut!(stream);
        let drained = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            let mut text = String::new();
            while let Some(item) = stream.next().await {
                let (message, _, _) = item.expect("the folded turn finishes cleanly");
                if let Some(message) = message {
                    text.push_str(&message.as_concat_text());
                }
            }
            text
        })
        .await
        .expect("D15: one `result` for a folded steer must end the stream");
        assert!(drained.contains("and the steer"), "{drained}");
        acknowledged
            .await
            .expect("the provider kept the acknowledgement")
            .expect("the folded steer was replayed, which acknowledges it");
    }

    fn provider_running(script: &FakeCli) -> ClaudeCodeProvider {
        ClaudeCodeProvider {
            command: script.path().to_path_buf(),
            model: ModelConfig::new("claude-sonnet-4-6").unwrap(),
            profile_home: None,
            name: KIND.provider_id().to_string(),
            list_bound: None,
        }
    }

    /// Everything the stream produced, flattened for assertions.
    struct Streamed {
        texts: Vec<String>,
        usages: Vec<ProviderUsage>,
        tool_requests: usize,
        /// Requests carrying the provider-executed marker. Anything counted in
        /// `tool_requests` but missing here would be dispatched by the loop.
        marked_requests: Vec<String>,
        /// `(call id, is_error)` for each mirrored response.
        responses: Vec<(String, bool)>,
        pendings: usize,
        pending_names: Vec<String>,
    }

    async fn drive(cell: &str) -> Result<Streamed, ProviderError> {
        let script = fake_claude(cell);
        let provider = provider_running(&script);
        let messages = vec![Message::user().with_text("hello")];

        let stream = provider.stream("SYS", &messages, &[]).await?;
        futures::pin_mut!(stream);

        let mut out = Streamed {
            texts: Vec::new(),
            usages: Vec::new(),
            tool_requests: 0,
            marked_requests: Vec::new(),
            responses: Vec::new(),
            pendings: 0,
            pending_names: Vec::new(),
        };
        while let Some(item) = stream.next().await {
            let (message, usage, pending) = item?;
            if let Some(message) = message {
                for content in &message.content {
                    match content {
                        MessageContent::Text(t) => out.texts.push(t.text.clone()),
                        MessageContent::ToolRequest(r) => {
                            out.tool_requests += 1;
                            if mirror::request_execution(r).is_some() {
                                out.marked_requests.push(r.id.clone());
                            }
                        }
                        MessageContent::ToolResponse(r) => {
                            let is_error = r
                                .tool_result
                                .as_ref()
                                .ok()
                                .and_then(|v| v.is_error)
                                .unwrap_or(false);
                            out.responses.push((r.id.clone(), is_error));
                        }
                        _ => {}
                    }
                }
            }
            if let Some(usage) = usage {
                out.usages.push(usage);
            }
            if let Some(pending) = pending {
                out.pendings += 1;
                if !pending.name.is_empty() {
                    out.pending_names.push(pending.name);
                }
            }
        }
        Ok(out)
    }

    /// Text arrives in pieces, and the pieces are the answer.
    ///
    /// More than one text item is the whole point: one item would mean the
    /// answer still appears all at once, which is the behaviour this phase
    /// exists to remove.
    #[tokio::test]
    async fn a_recorded_text_turn_streams_its_answer_in_parts() {
        let streamed = drive("turn-text").await.expect("stream");

        assert!(
            streamed.texts.len() > 1,
            "the answer must arrive in parts, not as one final blob (got {:?})",
            streamed.texts
        );
        let joined: String = streamed.texts.concat();
        assert!(
            !joined.trim().is_empty(),
            "the streamed parts must reconstruct the answer"
        );
        assert_eq!(
            streamed.tool_requests, 0,
            "a text turn mints no tool requests"
        );
    }

    /// The terminal `result` frame is the authoritative usage, and it must be
    /// attributed to this provider — without the provider field the usage row is
    /// priced by model name and a subscription turn is billed as if it were an
    /// API call.
    #[tokio::test]
    async fn the_terminal_usage_is_attributed_to_the_provider() {
        let streamed = drive("turn-text").await.expect("stream");

        let last = streamed.usages.last().expect("a terminal usage item");
        assert_eq!(
            last.provider.as_deref(),
            Some(KIND.provider_id()),
            "the last usage must carry the provider id, or pricing invents a \
             per-token cost for a run that billed a subscription"
        );
        assert!(
            last.usage.input_tokens.unwrap_or(0) > 0 || last.usage.output_tokens.unwrap_or(0) > 0,
            "the terminal frame carries real token counts"
        );
    }

    /// **The parity contract.** Every tool call the child made appears as a
    /// card, and every one of them is marked as already executed.
    ///
    /// Both halves matter and they pull in opposite directions. Zero cards would
    /// mean the user still cannot see what the agent did — the thing this work
    /// exists to fix. An *unmarked* card would mean the agent loop dispatches the
    /// call a second time, actually re-running it. So the assertion is not
    /// "requests exist" but "requests exist AND every one carries the marker".
    #[tokio::test]
    async fn a_recorded_tool_turn_mirrors_every_call_as_a_marked_card() {
        let streamed = drive("turn-tools").await.expect("stream");

        assert!(
            streamed.tool_requests > 0,
            "the child's tool calls must be visible as cards"
        );
        assert_eq!(
            streamed.marked_requests.len(),
            streamed.tool_requests,
            "every mirrored request must carry the provider-executed marker, or \
             the loop will run the call again (marked: {:?}, total: {})",
            streamed.marked_requests,
            streamed.tool_requests
        );

        // The skeleton card: the name is known at content_block_start, before the
        // arguments have finished arriving.
        assert!(
            streamed.pendings > 0,
            "a pending card must appear as soon as the tool's name is known"
        );
        assert!(
            streamed
                .pending_names
                .iter()
                .all(|n| !n.starts_with("mcp__biorouter__")),
            "the card shows the tool name the user knows, not the child's \
             MCP-namespaced spelling (got {:?})",
            streamed.pending_names
        );

        // Every card resolves: an unpaired request would leave the card spinning
        // for the rest of the session.
        for id in &streamed.marked_requests {
            assert!(
                streamed.responses.iter().any(|(rid, _)| rid == id),
                "request {id} has no matching response; its card would never settle \
                 (responses: {:?})",
                streamed.responses
            );
        }

        assert!(
            !streamed.texts.concat().trim().is_empty(),
            "the turn's prose still streams alongside the cards"
        );
    }

    /// A tool the child ran that FAILED must reach the card as a failure.
    ///
    /// This is the half that a happy-path fixture cannot prove: `is_error` lives
    /// on the `tool_result` block, and losing it would paint a failed call green.
    #[tokio::test]
    async fn a_failed_tool_call_is_mirrored_as_a_failure() {
        let streamed = drive("turn-tool-error").await.expect("stream");

        assert!(
            streamed.tool_requests > 0,
            "the failing call must still be shown"
        );
        assert!(
            streamed.responses.iter().any(|(_, is_error)| *is_error),
            "the failure must survive as is_error on the result, which is what \
             turns the card red (responses: {:?})",
            streamed.responses
        );
    }

    /// A failed turn must surface as an error rather than as an empty success.
    #[tokio::test]
    async fn a_recorded_auth_failure_becomes_an_error() {
        let result = drive("auth-failure").await;
        let err = result.err().expect(
            "an auth failure must fail the stream — the recorded frame carries \
             is_error:true with subtype:\"success\", so classifying on subtype \
             would report this turn as fine",
        );
        let rendered = format!("{err}");
        assert!(
            !rendered.is_empty(),
            "the failure must carry a message the user can act on"
        );
    }

    #[tokio::test]
    async fn a_user_instruction_steers_the_running_claude_turn() {
        let script = steerable_claude();
        let provider = provider_running(&script);
        let messages = vec![Message::user().with_text("hello")];
        let (steering_tx, steering_rx) = crate::providers::base::provider_steer_channel();
        let stream = provider
            .stream_with_steering("SYS", &messages, &[], steering_rx)
            .await
            .expect("the stream should open");

        let (request, acknowledged) = ProviderSteerRequest::new("change course");
        assert!(steering_tx.send(request).is_ok(), "the turn is running");
        acknowledged
            .await
            .expect("the provider kept the acknowledgement")
            .expect("the stream-json pipe accepted the instruction");

        futures::pin_mut!(stream);
        let mut text = String::new();
        let mut usage = None;
        while let Some(item) = stream.next().await {
            let (message, update, _) = item.expect("the steered turn should finish");
            if let Some(message) = message {
                for content in message.content {
                    if let MessageContent::Text(content) = content {
                        text.push_str(&content.text);
                    }
                }
            }
            if update.is_some() {
                usage = update;
            }
        }
        assert_eq!(text, "before steeringchanged course");
        let usage = usage.expect("the steered run should report combined usage");
        assert_eq!(usage.usage.input_tokens, Some(4));
        assert_eq!(usage.usage.output_tokens, Some(4));
        // The context is the steered request's alone (3 in, 2 out), not the two
        // results added together.
        assert_eq!(usage.usage.total_tokens, Some(5));
    }
}

/// Phase 5: cancellation on the streaming path.
///
/// On the blocking path the child is owned by the provider's own future, so a
/// cancelled turn — which **drops** that future rather than unwinding it — drops
/// the child and `kill_on_drop(true)` reaps it. Streaming breaks that chain: the
/// child must be owned by a spawned reader task, and a spawned task outlives the
/// stream feeding from it. `coding_agent::AbortOnDrop` is what restores it.
///
/// A leaked `claude` is not a tidiness problem. It holds the user's own
/// subscription credential and keeps spending their quota on an answer nobody
/// will ever read.
#[cfg(all(test, unix))]
mod cancellation_tests {
    use super::*;
    use futures::StreamExt;
    use std::os::unix::fs::PermissionsExt;

    /// A written, executable stand-in for a vendor CLI.
    ///
    /// ⚠ **Written with `fs::write` into a directory, never a `NamedTempFile`.**
    /// A `NamedTempFile` holds the file open read-write for as long as it lives,
    /// and Linux refuses to `exec` a file that any process has open for
    /// writing — `ETXTBSY`, surfaced as `Text file busy (os error 26)`. macOS
    /// permits it, so the bug is invisible locally and fails the whole Linux
    /// test job. A short-lived write handle is not safe either, so the file is
    /// written by a child process (see `new`); the `TempDir` is kept only so the
    /// directory outlives the child.
    struct FakeCli {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
    }

    impl FakeCli {
        fn new(body: &str) -> Self {
            use std::io::Write;
            let dir = tempfile::tempdir().expect("temp dir");
            let path = dir.path().join("fake-cli");
            // ⚠ Written by a child `sh`, not by this process. Even `fs::write` holds the
            // file open for writing for a moment, and a test on another thread that forks
            // in that moment gives its child a copy of the descriptor, which lives until
            // that child execs. An `exec` of this file meanwhile fails with `ETXTBSY`
            // (measured on the Linux CI runner, PR #377). A descriptor that only ever
            // existed in another process cannot be inherited here.
            let mut writer = std::process::Command::new("/bin/sh")
                .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
                .arg(&path)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .expect("spawn sh to write the fake CLI");
            writer
                .stdin
                .take()
                .expect("sh's stdin")
                .write_all(body.as_bytes())
                .expect("write the fake CLI");
            assert!(
                writer.wait().expect("wait for sh").success(),
                "sh could not write the fake CLI"
            );
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "the fake CLI is executable");
            Self { _dir: dir, path }
        }

        fn path(&self) -> &std::path::Path {
            &self.path
        }
    }

    /// A fake `claude` that streams one text delta and then hangs forever,
    /// writing its own pid where the test can find it.
    ///
    /// Hanging is the point: it stands in for a child still working when the
    /// user hits stop.
    fn hanging_claude(pid_file: &std::path::Path) -> FakeCli {
        let frames = [
            r#"{"type":"system","subtype":"init","apiKeySource":"none","session_id":"s"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":1}}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"working"}}}"#,
        ];

        let mut body = String::from("#!/bin/sh\n");
        body.push_str(&format!("echo $$ > {}\n", pid_file.display()));
        for frame in frames {
            body.push_str(&format!("echo '{frame}'\n"));
        }
        // Never exits on its own.
        body.push_str("while true; do sleep 1; done\n");
        FakeCli::new(&body)
    }

    fn alive(pid: i32) -> bool {
        // Signal 0 tests for existence without delivering anything.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// How long these tests wait for a child process to spawn or to exit.
    ///
    /// ⚠ Deliberately generous, and it used to be `100` — five seconds. Five
    /// seconds is not a process-spawn budget on a CI runner. `test
    /// (macos-latest)` compiles the whole workspace cold on three cores, and
    /// this loop was measured failing on a developer machine at load ~20 with
    /// three worktrees building:
    ///
    /// ```text
    /// dropping_an_unread_stream_reaps_the_child
    ///   panicked at claude_code.rs: "the child should have started and wrote its pid"
    /// ```
    ///
    /// The failure reads as a defect in child reaping and is really the
    /// scheduler not having got round to the child yet. It is also
    /// self-perpetuating: CI saves its Rust cache only on a green run, so one
    /// such red job keeps the next run cold, which makes the next timeout
    /// MORE likely.
    ///
    /// Raising it costs nothing when the child behaves — every loop here exits
    /// the moment it sees what it is waiting for, so the ceiling is only ever
    /// paid by a genuine failure.
    const CHILD_WAIT_TICKS: usize = 1_200; // 60 s at 50 ms per tick

    async fn wait_for_exit(pid: i32) -> bool {
        for _ in 0..CHILD_WAIT_TICKS {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        false
    }

    /// Dropping the stream mid-turn kills the child.
    #[tokio::test]
    async fn dropping_a_live_stream_reaps_the_child() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pid_file = dir.path().join("pid");
        let script = hanging_claude(&pid_file);

        let provider = ClaudeCodeProvider {
            command: script.path().to_path_buf(),
            model: ModelConfig::new("claude-sonnet-4-6").unwrap(),
            profile_home: None,
            name: KIND.provider_id().to_string(),
            list_bound: None,
        };
        let messages = vec![Message::user().with_text("hello")];

        // NOT `pin_mut!`: that shadows the stream with a `Pin<&mut _>`, so a
        // later `drop` would drop the *reference* and leave the stream itself
        // alive until the end of the function — the test would then report a
        // leak that is entirely its own doing. `stream()` already returns a
        // `Pin<Box<_>>`, which is `Unpin`, so it can be polled and dropped
        // directly.
        let mut stream = provider
            .stream("SYS", &messages, &[])
            .await
            .expect("stream");

        // Read until the first text arrives, so the child is definitely running
        // and the turn is definitely mid-flight.
        let mut saw_text = false;
        while let Some(item) = stream.next().await {
            let (message, _, _) = item.expect("no error before the drop");
            if message.is_some_and(|m| {
                m.content
                    .iter()
                    .any(|c| matches!(c, MessageContent::Text(_)))
            }) {
                saw_text = true;
                break;
            }
        }
        assert!(saw_text, "the fake child should have streamed some text");

        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("the child wrote its pid")
            .trim()
            .parse()
            .expect("a numeric pid");
        assert!(alive(pid), "the child is running while the turn is live");

        // The cancellation itself: the consumer lets go of the stream.
        drop(stream);

        assert!(
            wait_for_exit(pid).await,
            "the child survived the stream being dropped — a cancelled turn has \
             leaked a `claude` process that still holds the user's credential and \
             is still spending their quota"
        );
    }

    /// The same guarantee when the stream is never read at all.
    ///
    /// A turn can be cancelled before the first frame arrives, and the reader
    /// task is already running by then — it is spawned inside `stream()`, before
    /// the stream is returned.
    #[tokio::test]
    async fn dropping_an_unread_stream_reaps_the_child() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pid_file = dir.path().join("pid");
        let script = hanging_claude(&pid_file);

        let provider = ClaudeCodeProvider {
            command: script.path().to_path_buf(),
            model: ModelConfig::new("claude-sonnet-4-6").unwrap(),
            profile_home: None,
            name: KIND.provider_id().to_string(),
            list_bound: None,
        };
        let messages = vec![Message::user().with_text("hello")];

        let stream = provider
            .stream("SYS", &messages, &[])
            .await
            .expect("stream");

        // Give the child long enough to start and record its pid.
        let mut pid = None;
        for _ in 0..CHILD_WAIT_TICKS {
            if let Ok(text) = std::fs::read_to_string(&pid_file) {
                if let Ok(parsed) = text.trim().parse::<i32>() {
                    pid = Some(parsed);
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let pid = pid.expect("the child should have started and written its pid");

        drop(stream);

        assert!(
            wait_for_exit(pid).await,
            "a stream dropped before it was ever polled still has to reap its child"
        );
    }
}
